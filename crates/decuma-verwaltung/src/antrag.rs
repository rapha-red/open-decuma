//! The Anträge filed by hand in Mein ELSTER besides the Dauerfristverlängerung (Verwaltung 1,
//! block 4; kb verwaltung/antraege-ueber-elster.md): Fristverlängerung, Anpassung der
//! Vorauszahlungen, Änderung der Bankverbindung, Änderung der Adresse, Sonstige Nachricht. Each is
//! an Einreichung prepared from the master data with the form name of the catalogue (rule data
//! `verwaltung antraege`), released and filed with the Commands of the Einreichung. Effect only on
//! "bewilligt": a granted Fristverlängerung moves exactly the Frist it names in `frist.list`;
//! an Anpassung changes nothing until the new Vorauszahlungsbescheid is confirmed.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen;
use decuma_mandant::sitzverlegung::{self as sv, Sitzverlegung};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::einreichung::{self, Inhalt};
use crate::zahlung::{self, Werte};
use crate::{internal, validation};

async fn werte(ctx: &mut Ctx, kennung: &str, tag: NaiveDate) -> Result<Werte, Error> {
    let v: Option<Value> = sqlx::query_scalar(
        "select inhalt from regelwerk_version where art = 'verwaltung' and kennung = $1 and gueltig_ab <= $2
           and (gueltig_bis is null or gueltig_bis >= $2) order by gueltig_ab desc limit 1",
    )
    .bind(kennung)
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    v.map(|v| Werte::aus(&v)).ok_or_else(|| {
        validation(
            format!("no rule data verwaltung {kennung} for {tag}"),
            "Für diesen Tag sind keine Regeldaten geladen.",
        )
    })
}

fn de(b: Betrag) -> String {
    Sprache::De.eur(b)
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "formular", rename_all = "snake_case", deny_unknown_fields)]
pub enum Antrag {
    /// Antrag auf Fristverlängerung for a Steuererklärung (§ 109 Abs. 1 AO).
    Fristverlaengerung {
        steuerart: String,
        #[serde(rename = "year")]
        jahr: i32,
        /// The day wished.
        bis: NaiveDate,
        /// The Frist of `frist.list` it is for (meldungsart and the kennung of its period); a
        /// granted day moves exactly that one.
        #[serde(default)]
        meldungsart: Option<String>,
        #[serde(default)]
        kennung: Option<String>,
        #[serde(default)]
        #[serde(rename = "rationale")]
        begruendung: String,
    },
    /// Antrag auf Anpassung von Vorauszahlungen: the expected income or tax of the year.
    VorauszahlungAnpassen {
        /// koerperschaftsteuer or gewerbesteuer.
        steuerart: String,
        #[serde(rename = "year")]
        jahr: i32,
        #[serde(default)]
        einkommen: Option<Betrag>,
        #[serde(default)]
        steuer: Option<Betrag>,
        #[serde(default)]
        #[serde(rename = "rationale")]
        begruendung: String,
    },
    /// Änderung der Bankverbindung: IBAN and account holder of a Bankkonto.
    Bankverbindung {
        #[serde(rename = "bank_account_id")]
        bankkonto_id: Uuid,
    },
    /// Änderung der Adresse with the day it applies from. With `sitzverlegung` the notice of § 137 AO
    /// drafted from the move recorded in the master data (master_data.set, sitzverlegung); its days
    /// replace `event_on`.
    Adresse {
        #[serde(rename = "postal_address")]
        anschrift: String,
        #[serde(default)]
        #[serde(rename = "event_on")]
        ereignis_am: Option<NaiveDate>,
        #[serde(default)]
        sitzverlegung: bool,
    },
    /// Sonstige Nachricht an das Finanzamt: subject and free text.
    SonstigeNachricht {
        #[serde(rename = "subject")]
        betreff: String,
        text: String,
    },
}

impl Antrag {
    fn formular(&self) -> &'static str {
        match self {
            Antrag::Fristverlaengerung { .. } => "fristverlaengerung",
            Antrag::VorauszahlungAnpassen { .. } => "vorauszahlung_anpassen",
            Antrag::Bankverbindung { .. } => "bankverbindung",
            Antrag::Adresse { .. } => "adresse",
            Antrag::SonstigeNachricht { .. } => "sonstige_nachricht",
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vorbereitet {
    pub einreichung: einreichung::Einreichung,
    /// The form as the portal lists it, with the day the name was read.
    pub formularname: String,
    pub abgerufen_am: String,
    /// What the person should know: what the form does not do, what to check.
    #[serde(rename = "notices")]
    pub hinweise: Vec<String>,
}

fn steuer_name(s: &str) -> &str {
    match s {
        "koerperschaftsteuer" => "Körperschaftsteuer",
        "gewerbesteuer" => "Gewerbesteuer",
        "umsatzsteuer" => "Umsatzsteuer",
        "einkommensteuer" => "Einkommensteuer",
        x => x,
    }
}

/// The Anpassung of the Körperschaftsteuer-Vorauszahlungen (kb, "Anwendung"): the expected tax of
/// the year less what the Termine already paid, spread over the Termine still to come.
pub struct Anpassung {
    pub jahressteuer: Betrag,
    pub je_termin_hochgerechnet: zahlung::Vorauszahlung,
    pub gezahlt: Betrag,
    /// (Termin, Körperschaftsteuer, Solidaritätszuschlag) asked for.
    pub beantragt: Vec<(NaiveDate, Betrag, Betrag)>,
}

pub fn anpassung(w: &Werte, jahressteuer: Betrag, gezahlt: Betrag, offen: &[NaiveDate]) -> Anpassung {
    let rest = (jahressteuer - gezahlt).max(Betrag::ZERO);
    let n = Betrag::from(offen.len().max(1) as i64);
    let je = (rest / n).trunc();
    let soli = zahlung::cent_ab(je * w.betrag("solidaritaetszuschlag_satz") / Betrag::from(100));
    Anpassung {
        jahressteuer,
        je_termin_hochgerechnet: zahlung::vorauszahlung_kst(w, jahressteuer),
        gezahlt,
        beantragt: offen.iter().map(|t| (*t, je, soli)).collect(),
    }
}

pub(crate) async fn kst_satz(ctx: &mut Ctx, jahr: i32) -> Result<Betrag, Error> {
    let tag = NaiveDate::from_ymd_opt(jahr, 12, 31)
        .ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    let v: Option<Value> = sqlx::query_scalar(
        "select e from regelwerk_version r, jsonb_array_elements(r.inhalt) e
          where r.art = 'abschluss' and e->>'schluessel' = 'koerperschaftsteuer' and r.gueltig_ab <= $1
          order by r.gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    v.and_then(|e| e["prozent"].as_str()?.parse().ok()).ok_or_else(|| {
        validation(
            "no rate of the Körperschaftsteuer is loaded for this year",
            "Für dieses Jahr ist kein Satz der Körperschaftsteuer geladen.",
        )
        .next("Give the expected tax instead of the income (steuer).")
        .next_de("Statt des Einkommens die erwartete Steuer angeben")
    })
}

async fn vorbereiten(ctx: &mut Ctx, a: Antrag) -> Result<Vorbereitet, Error> {
    let heute = ctx.heute();
    let katalog = werte(ctx, "antraege", heute).await?;
    let formular = a.formular();
    let formularname = katalog.text(formular);
    let stnr: String = sqlx::query_scalar::<_, Option<String>>("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?
        .unwrap_or_default();
    let firma: String = sqlx::query_scalar("select anzeigename from mandant")
        .fetch_one(ctx.db())
        .await?;
    let sp = ctx.sprache;
    let mut felder = vec![
        ("Steuernummer".to_string(), stnr.clone()),
        ("Name".to_string(), firma.clone()),
    ];
    let mut hinweise = vec![];
    let mut bezug = json!({});
    let text;
    match &a {
        Antrag::Fristverlaengerung {
            steuerart,
            jahr,
            bis,
            meldungsart,
            kennung,
            begruendung,
        } => {
            if meldungsart.as_deref() == Some(fristen::UMSATZSTEUER_VORANMELDUNG) {
                return Err(validation(
                    "the Frist of a Voranmeldung is a statutory payment and filing day; it is not extended by this Antrag",
                    "Die Frist einer Voranmeldung verlängert dieser Antrag nicht.",
                )
                .next("Use the Dauerfristverlängerung, or ask for a Stundung of the payment.")
                .next_de("Dauerfristverlängerung nutzen oder Stundung der Zahlung beantragen"));
            }
            felder.push(("Steuerart".into(), steuer_name(steuerart).into()));
            felder.push(("Jahr".into(), jahr.to_string()));
            felder.push(("Verlängerung bis".into(), Sprache::De.tag(*bis)));
            text = if begruendung.trim().is_empty() {
                format!(
                    "Für die {} {jahr} beantrage ich die Verlängerung der Abgabefrist bis zum {}. Begründung: ",
                    steuer_name(steuerart),
                    Sprache::De.tag(*bis)
                )
            } else {
                format!(
                    "Für die {} {jahr} beantrage ich die Verlängerung der Abgabefrist bis zum {}. Begründung: {}",
                    steuer_name(steuerart),
                    Sprache::De.tag(*bis),
                    begruendung.trim()
                )
            };
            bezug = json!({ "meldungsart": meldungsart, "kennung": kennung, "steuerart": steuerart, "jahr": jahr });
            hinweise.push(sp.pick(
                "The Antrag alone extends nothing: the Frist moves only when the Finanzamt grants it. Payment days (Vorauszahlungen, Voranmeldungen) are not extended this way; for them there are the Dauerfristverlängerung and the Stundung.",
                "Der Antrag allein verlängert nichts: Die Frist verschiebt sich erst, wenn das Finanzamt bewilligt. Zahlungstermine (Vorauszahlungen, Voranmeldungen) verlängert er nicht; dafür gibt es die Dauerfristverlängerung und die Stundung.",
            ).to_string());
            hinweise.push(
                sp.pick(
                    "The reason and the day you ask for depend on your case.",
                    "Begründung und gewünschter Tag hängen von deinem Fall ab.",
                )
                .to_string(),
            );
        }
        Antrag::VorauszahlungAnpassen {
            steuerart,
            jahr,
            einkommen,
            steuer,
            begruendung,
        } => {
            let w = werte(ctx, "zahlungen", NaiveDate::from_ymd_opt(*jahr, 1, 1).unwrap_or(heute)).await?;
            let jahressteuer = match (steuer, einkommen) {
                (Some(s), _) => *s,
                (None, Some(e)) if steuerart == "koerperschaftsteuer" => {
                    let satz = kst_satz(ctx, *jahr).await?;
                    (*e * satz / Betrag::from(100)).round_dp(2)
                }
                _ => {
                    return Err(validation(
                        "give the expected tax of the year (steuer), or for the Körperschaftsteuer the expected income",
                        "Gib die erwartete Steuer des Jahres an, bei der Körperschaftsteuer auch das erwartete Einkommen.",
                    ));
                }
            };
            felder.push(("Steuerart".into(), steuer_name(steuerart).into()));
            felder.push(("Jahr".into(), jahr.to_string()));
            if let Some(e) = einkommen {
                felder.push(("Voraussichtliches zu versteuerndes Einkommen".into(), de(*e)));
            }
            felder.push(("Voraussichtliche Jahressteuer".into(), de(jahressteuer)));
            // Paid so far and the Termine still to come, from the payment plan.
            let plan = crate::zahlungsplan::plan_lesen(ctx, *jahr).await?;
            let zeilen: Vec<_> = plan
                .zeilen
                .iter()
                .filter(|z| z.art == "vorauszahlung" && z.steuerart == *steuerart)
                .collect();
            let gezahlt: Betrag = zeilen
                .iter()
                .filter(|z| z.zustand == "bezahlt")
                .filter_map(|z| z.betrag.map(|b| b - z.solidaritaetszuschlag.unwrap_or_default()))
                .sum();
            let offen: Vec<NaiveDate> = zeilen
                .iter()
                .filter(|z| z.zustand == "offen")
                .filter_map(|z| z.gesetzlicher_tag)
                .collect();
            let x = anpassung(&w, jahressteuer, gezahlt, &offen);
            if steuerart == "koerperschaftsteuer" {
                felder.push((
                    "Hochgerechnet je Termin".into(),
                    format!(
                        "{} Körperschaftsteuer, {} Solidaritätszuschlag",
                        de(x.je_termin_hochgerechnet.koerperschaftsteuer),
                        de(x.je_termin_hochgerechnet.solidaritaetszuschlag)
                    ),
                ));
            }
            felder.push(("Bereits gezahlt".into(), de(x.gezahlt)));
            for (t, b, s) in &x.beantragt {
                let v = if steuerart == "koerperschaftsteuer" {
                    format!("{} (Solidaritätszuschlag {})", de(*b), de(*s))
                } else {
                    de(*b)
                };
                felder.push((format!("Beantragt zum {}", Sprache::De.tag(*t)), v));
            }
            text = format!(
                "Ich beantrage, die Vorauszahlungen zur {} {jahr} an die voraussichtliche Jahressteuer von {} anzupassen. Begründung: {}",
                steuer_name(steuerart),
                de(jahressteuer),
                begruendung.trim()
            );
            bezug = json!({ "steuerart": steuerart, "jahr": jahr });
            hinweise.push(sp.pick(
                "Until the new Vorauszahlungsbescheid is recorded and confirmed, the old amounts stay due in the payment plan.",
                "Bis der neue Vorauszahlungsbescheid erfasst und bestätigt ist, bleiben die alten Beträge im Zahlungsplan fällig.",
            ).to_string());
            hinweise.push(
                sp.pick(
                    "The forecast behind the figures depends on your case; confirm it before you release.",
                    "Die Prognose hinter den Zahlen hängt von deinem Fall ab; bestätige sie vor der Freigabe.",
                )
                .to_string(),
            );
            if steuerart == "gewerbesteuer" {
                hinweise.push(
                    sp.pick(
                        "The Vorauszahlungen of the Gewerbesteuer are set by the Gemeinde.",
                        "Die Vorauszahlungen der Gewerbesteuer setzt die Gemeinde fest.",
                    )
                    .to_string(),
                );
            }
        }
        Antrag::Bankverbindung { bankkonto_id } => {
            let iban: Option<String> = sqlx::query_scalar("select iban from bankkonto where id = $1")
                .bind(bankkonto_id)
                .fetch_optional(ctx.db())
                .await?;
            let iban = iban.ok_or_else(|| {
                decuma_commands::Error::new(decuma_commands::Code::NotFound, "no such Bankkonto")
                    .de("Dieses Bankkonto gibt es nicht.")
            })?;
            felder.push(("IBAN".into(), iban));
            felder.push(("Kontoinhaber".into(), firma.clone()));
            text = "Bitte führen Sie für Erstattungen künftig die oben genannte Bankverbindung.".into();
            bezug = json!({ "bankkonto_id": bankkonto_id });
            hinweise.push(sp.pick(
                "This form gives no SEPA-Lastschriftmandat: give the mandate to the Finanzamt separately, and to the Gemeinde for the Gewerbesteuer.",
                "Dieses Formular erteilt kein SEPA-Lastschriftmandat: Das Mandat gibst du dem Finanzamt gesondert, für die Gewerbesteuer auch der Gemeinde.",
            ).to_string());
        }
        Antrag::Adresse {
            anschrift,
            ereignis_am,
            sitzverlegung: false,
        } => {
            let ab = ereignis_am.ok_or_else(|| {
                validation(
                    "give the day the Anschrift applies from (event_on)",
                    "Gib an, ab wann die Anschrift gilt.",
                )
            })?;
            felder.push(("Neue Anschrift".into(), anschrift.clone()));
            felder.push(("Gültig ab".into(), Sprache::De.tag(ab)));
            text = format!("Unsere Anschrift lautet ab dem {}: {anschrift}.", Sprache::De.tag(ab));
            bezug = json!({ "ereignis_am": ab, "sitzverlegung": false });
        }
        Antrag::Adresse { anschrift, .. } => {
            let (v, fr) = verlegung(ctx).await?.ok_or_else(|| {
                validation(
                    "record the days of the move first (master_data.set, sitzverlegung)",
                    "Gib zuerst die Tage der Verlegung an.",
                )
                .next("Give the day the management moved or the day the new seat was entered (master_data.set, sitzverlegung).")
                .next_de("Tag der Verlegung der Geschäftsleitung oder der Eintragung des Sitzes angeben")
            })?;
            let a = Anzeige::aus(&v, &firma, anschrift);
            // What has happened by today is reported; a later day is announced and reported on its own.
            let gemeldet: Vec<&str> = fr
                .iter()
                .filter(|f| f.am <= heute)
                .flat_map(|f| f.ereignis.teile().iter().copied())
                .collect();
            felder = vec![
                ("Steuernummer".into(), a.steuernummer.clone()),
                ("Name".into(), firma.clone()),
                ("Neue Anschrift".into(), anschrift.clone()),
            ];
            if let Some(f) = fr.first() {
                felder.push(("Gültig ab".into(), Sprache::De.tag(f.am)));
            }
            felder.push(("Empfänger".into(), a.empfaenger()));
            felder.push(("Zuständig danach".into(), a.zustaendig_danach()));
            text = a.text();
            bezug = json!({ "sitzverlegung": true, "gemeldet": gemeldet });
            for f in &fr {
                hinweise.push(format!(
                    "{}: {} {}, {} {}.",
                    f.ereignis.name(),
                    sp.pick("notice by", "Anzeige bis"),
                    sp.tag(f.bis),
                    sp.pick("one month after", "einen Monat nach dem"),
                    sp.tag(f.am)
                ));
            }
            hinweise.push(
                sp.pick(
                    "The Gemeinde: register the move of the business with the authority of the new place (§ 14 Abs. 1 GewO); it informs the former one.",
                    "Gemeinde: Die Verlegung des Betriebs meldest du bei der Gewerbebehörde des neuen Orts an (§ 14 Abs. 1 GewO); sie unterrichtet die bisherige.",
                )
                .to_string(),
            );
        }
        Antrag::SonstigeNachricht { betreff, text: t } => {
            if betreff.trim().is_empty() || t.trim().is_empty() {
                return Err(validation("give subject and text", "Gib Betreff und Text an."));
            }
            felder.push(("Betreff".into(), betreff.clone()));
            text = t.clone();
            hinweise.push(sp.pick(
                "Do not use it where a form fits: Änderung der Adresse, Änderung der Bankverbindung, Antrag auf Anpassung von Vorauszahlungen, Antrag auf Fristverlängerung, Belegnachreichung, Einspruch.",
                "Nicht verwenden, wenn ein Formular passt: Änderung der Adresse, Änderung der Bankverbindung, Antrag auf Anpassung von Vorauszahlungen, Antrag auf Fristverlängerung, Belegnachreichung, Einspruch.",
            ).to_string());
        }
    }
    let inhalt = Inhalt {
        felder,
        text,
        anlagen: vec![],
    };
    bezug["antrag"] = serde_json::to_value(&a).map_err(internal)?;
    let id = einreichung::anlegen(ctx, "antrag", formular, bezug, &inhalt).await?;
    crate::formularname_alt(ctx, &formularname, &quelle_tag(&katalog, formular));
    Ok(Vorbereitet {
        einreichung: einreichung::laden(ctx, id).await?,
        formularname,
        abgerufen_am: quelle_tag(&katalog, formular),
        hinweise,
    })
}

fn quelle_tag(w: &Werte, k: &str) -> String {
    w.abgerufen(k).unwrap_or_default()
}

pub struct Vorbereiten;

impl Command for Vorbereiten {
    const NAME: &'static str = "antrag.prepare";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Prepares an Antrag of Mein ELSTER as an Einreichung (formular fristverlaengerung, vorauszahlung_anpassen, bankverbindung, adresse or sonstige_nachricht): the data as a list from the master data, the text to copy, the form name of the catalogue with the day it was read, and what to know. Released and filed with the Commands of the Einreichung.";
    type Payload = Antrag;
    type Output = Vorbereitet;
    async fn handle(a: Antrag, ctx: &mut Ctx) -> Result<Vorbereitet, Error> {
        vorbereiten(ctx, a).await
    }
}

// ---------- effects in frist.list ----------

/// The granted Fristverlängerungen: each moves the Frist it names.
pub async fn fristanpassungen(ctx: &mut Ctx) -> Result<Vec<fristen::Fristanpassung>, Error> {
    let rows: Vec<(Uuid, Value, Value)> = sqlx::query_as(
        "select e.id, e.bezug, s.daten from einreichung e join einreichung_schritt s on s.einreichung_id = e.id
          where e.formular = 'fristverlaengerung' and s.art = 'antwort' and s.daten->>'ergebnis' = 'bewilligt'",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, b, d)| {
            Some(fristen::Fristanpassung {
                meldungsart: b["meldungsart"].as_str()?.into(),
                kennung: b["kennung"].as_str()?.into(),
                bis: d["gewaehrter_tag"].as_str()?.parse().ok()?,
                antrag_id: id,
            })
        })
        .collect())
}

/// The move recorded in the master data (the newest record, completed per call) and its Fristen,
/// moved past weekends only: never later than the day with the holidays.
async fn verlegung(ctx: &mut Ctx) -> Result<Option<(Value, Vec<sv::Frist>)>, Error> {
    let v: Option<Value> = sqlx::query_scalar(
        "select wert from pflicht_angabe where schluessel = 'sitzverlegung' order by nr desc limit 1",
    )
    .fetch_optional(ctx.db())
    .await?
    .flatten();
    let Some(mut v) = v else { return Ok(None) };
    let tage: Sitzverlegung = serde_json::from_value(json!({
        "beschlossen_am": v.get("beschlossen_am"),
        "geschaeftsleitung_verlegt_am": v.get("geschaeftsleitung_verlegt_am"),
        "sitz_eingetragen_am": v.get("sitz_eingetragen_am"),
    }))
    .map_err(internal)?;
    let Ok(fr) = sv::fristen(&tage, |d| fristen::verschieben(d, None).0) else {
        return Ok(None);
    };
    let (gericht, nummer): (Option<String>, Option<String>) =
        sqlx::query_as("select registergericht, registernummer from mandant")
            .fetch_one(ctx.db())
            .await?;
    v["registergericht"] = json!(gericht);
    v["registernummer"] = json!(nummer);
    v["zustaendigkeitswechsel"] = json!(sv::zustaendigkeitswechsel(&tage));
    Ok(Some((v, fr)))
}

/// The notice of § 137 AO (kb verwaltung/antraege-ueber-elster.md, "Inhalt": our template): company,
/// former Steuernummer, former and new Anschrift of the management with the day it moved, former and
/// new seat with the day of the entry, a pending entry with the day of the resolution.
pub struct Anzeige {
    firma: String,
    pub steuernummer: String,
    v: Value,
    neue_anschrift: String,
}

impl Anzeige {
    pub fn aus(v: &Value, firma: &str, neue_anschrift: &str) -> Anzeige {
        Anzeige {
            firma: firma.into(),
            steuernummer: v["bisherige_steuernummer"].as_str().unwrap_or_default().into(),
            v: v.clone(),
            neue_anschrift: neue_anschrift.into(),
        }
    }
    fn s(&self, k: &str) -> Option<&str> {
        self.v[k].as_str().filter(|x| !x.trim().is_empty())
    }
    fn tag(&self, k: &str) -> Option<String> {
        self.s(k)?.parse::<NaiveDate>().ok().map(|d| Sprache::De.tag(d))
    }
    pub fn empfaenger(&self) -> String {
        format!(
            "{}, bisher zuständig, unter der bisherigen Steuernummer {}",
            self.s("bisheriges_finanzamt")
                .unwrap_or("Das bisher zuständige Finanzamt"),
            self.steuernummer
        )
    }
    pub fn zustaendig_danach(&self) -> String {
        if self.v["zustaendigkeitswechsel"] == true {
            format!(
                "{}, sobald eines der beiden Finanzämter von der Verlegung erfährt (§ 26 Satz 1, § 20 Abs. 1 AO); es teilt die neue Steuernummer mit.",
                self.s("neues_finanzamt")
                    .unwrap_or("Das Finanzamt am Ort der neuen Geschäftsleitung")
            )
        } else {
            "Das bisherige Finanzamt bleibt zuständig: Die Geschäftsleitung bleibt am bisherigen Ort (§ 20 Abs. 1 AO)."
                .into()
        }
    }
    pub fn text(&self) -> String {
        let mut t = format!(
            "Anzeige nach § 137 AO der {}, Steuernummer {}.",
            self.firma, self.steuernummer
        );
        if let Some(am) = self.tag("geschaeftsleitung_verlegt_am") {
            t += &match self.s("bisherige_anschrift") {
                Some(alt) => format!(
                    " Die Geschäftsleitung ist am {am} von {alt} nach {} verlegt worden.",
                    self.neue_anschrift
                ),
                None => format!(
                    " Die Geschäftsleitung ist am {am} nach {} verlegt worden.",
                    self.neue_anschrift
                ),
            };
        }
        let nach = self.s("neuer_sitz").map(|x| format!(" nach {x}")).unwrap_or_default();
        let von = self
            .s("bisheriger_sitz")
            .map(|x| format!(" von {x}"))
            .unwrap_or_default();
        if let Some(am) = self.tag("sitz_eingetragen_am") {
            let register = [self.s("registergericht"), self.s("registernummer")]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ");
            let register = if register.is_empty() {
                String::new()
            } else {
                format!(" ({register})")
            };
            t += &format!(
                " Der Sitz der Gesellschaft ist{von}{nach} verlegt worden; die Eintragung im Handelsregister{register} erfolgte am {am}."
            );
        } else if let Some(am) = self.tag("beschlossen_am") {
            t += &format!(
                " Die Gesellschafter haben am {am} die Verlegung des Sitzes{von}{nach} beschlossen; die Eintragung im Handelsregister folgt, ihr Tag wird nachgemeldet."
            );
        }
        t
    }
}

/// The one-month Fristen of § 137 AO for a move of seat or management, one per event day, until a
/// filed Änderung der Adresse reports the event; a prepared one carries it. The earlier Frist says
/// that one notice may name both moves.
pub async fn fristen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<fristen::Frist>, Error> {
    let Some((_, fr)) = verlegung(ctx).await? else {
        return Ok(vec![]);
    };
    let antraege: Vec<(Uuid, Value)> = sqlx::query_as(
        "select id, bezug from einreichung where formular = 'adresse' and (bezug->>'sitzverlegung')::boolean order by erstellt_am",
    )
    .fetch_all(ctx.db())
    .await?;
    let mut je = vec![];
    for (id, b) in antraege {
        let e = einreichung::laden(ctx, id).await?;
        je.push((id, e.eingereicht_am.is_some(), b));
    }
    let meldet = |b: &Value, f: &sv::Frist| {
        f.ereignis
            .teile()
            .iter()
            .all(|t| b["gemeldet"].as_array().is_some_and(|a| a.iter().any(|x| x == t)))
    };
    let heute = ctx.heute();
    let sp = ctx.sprache;
    let mut out = vec![];
    for (n, f) in fr.iter().enumerate() {
        if f.bis.year() != jahr || je.iter().any(|(_, eingereicht, b)| *eingereicht && meldet(b, f)) {
            continue;
        }
        let antrag_id = je.iter().find(|(_, _, b)| meldet(b, f)).map(|x| x.0);
        let hinweis = if n == 0 && fr.len() > 1 {
            sp.pick(
                "One notice by this day may name both moves (a pending entry as announced); the entry is then reported with its day.",
                "Eine Anzeige bis zu diesem Tag kann beide Verlegungen nennen, die Eintragung als bevorstehend; die Eintragung meldest du dann mit ihrem Tag nach.",
            )
        } else {
            sp.pick("Prepare the Änderung der Adresse.", "Änderung der Adresse vorbereiten")
        };
        out.push(fristen::Frist {
            meldungsart: "adresse".into(),
            zeitraum: fristen::ZeitraumInfo {
                von: f.am,
                bis: f.bis,
                kennung: format!("Anzeige der {}", f.ereignis.name()),
            },
            dauerfristverlaengerung: false,
            abgabe_bis: f.bis,
            zahlung_bis: None,
            schonfrist_bis: None,
            verschoben: vec![],
            feiertagspruefung: fristen::Feiertagspruefung::OhneFeiertagspruefung,
            hinweis: hinweis.into(),
            lage: fristen::lage_am(heute, f.bis),
            tage: (f.bis - heute).num_days(),
            folge: None,
            folge_ohne_zahllast: None,
            norm: "§ 137 AO".into(),
            quelle_url: "https://www.gesetze-im-internet.de/ao_1977/__137.html".into(),
            antrag_id,
            bescheid_id: None,
        });
    }
    Ok(out)
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct Katalogeintrag {
    pub formular: String,
    pub name: String,
    pub norm: String,
    pub abgerufen_am: String,
}

pub struct Katalog;

impl Command for Katalog {
    const NAME: &'static str = "antrag.catalog";
    const DESCRIPTION: &'static str = "The forms of Mein ELSTER this product prepares, with the exact name as the portal lists it, the norm and the day the name was read.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Katalogeintrag>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Katalogeintrag>, Error> {
        let heute = ctx.heute();
        let w = werte(ctx, "antraege", heute).await?;
        Ok([
            "fristverlaengerung",
            "vorauszahlung_anpassen",
            "bankverbindung",
            "adresse",
            "sonstige_nachricht",
        ]
        .into_iter()
        .map(|f| Katalogeintrag {
            formular: f.into(),
            name: w.text(f),
            norm: w.norm(f).0,
            abgerufen_am: quelle_tag(&w, f),
        })
        .collect())
    }
}
