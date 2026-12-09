//! The Einkommensteuererklärung as a Meldung (ADR 0037): the values of the forms, the Meldungsstand
//! and its hash, the Freigabe of a human of the Mandant, the input sheet for Mein ELSTER and the
//! Transferticket. Reuses the tables of Filing 1 (`meldung_freigabe`, `uebermittlung`,
//! `uebermittlung_ergebnis`, `uebermittelt`) with `meldungsart = 'einkommensteuer'`.

use chrono::NaiveDate;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::Uuid;
use decuma_einkommensteuer::formular::{self, Formularwert};
use decuma_einkommensteuer::veranlagung::{Ergebnis, Veranlagungsart};
use decuma_meldung::angaben;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::*;

pub const MELDUNGSART: &str = "einkommensteuer";

use decuma_commands::conflict;

/// `est-2025`, `est-2025-a`, `est-2025-b`.
fn name_lesen(m: &str) -> Result<(i32, Option<usize>), Error> {
    let teile: Vec<&str> = m.split('-').collect();
    let jahr = teile.get(1).and_then(|j| j.parse().ok());
    let fuer = match teile.get(2) {
        None => Some(None),
        Some(&"a") => Some(Some(0)),
        Some(&"b") => Some(Some(1)),
        _ => None,
    };
    match (teile.first(), jahr, fuer) {
        (Some(&"est"), Some(j), Some(f)) if teile.len() <= 3 => {
            jahr_angeboten(j)?;
            Ok((j, f))
        }
        _ => Err(validation(
            format!("{m} is no Meldung of an Einkommensteuererklärung (est-<jahr>, est-<jahr>-a, est-<jahr>-b)"),
            format!("{m} ist keine Meldung einer Einkommensteuererklärung (est-<jahr>, est-<jahr>-a, est-<jahr>-b)."),
        )),
    }
}

pub(crate) struct Stand {
    pub meldung: String,
    pub jahr: i32,
    pub fuer: Option<usize>,
    pub g: Geladen,
    pub e: Ergebnis,
    pub werte: Vec<Formularwert>,
    pub stand: Value,
    pub hash: Vec<u8>,
}

pub(crate) async fn stand(ctx: &mut Ctx, meldung: &str) -> Result<Stand, Error> {
    natuerlich(ctx).await?;
    let (jahr, fuer) = name_lesen(meldung)?;
    erklaerung_da(ctx, jahr).await?;
    let (g, e, _) = berechnen(ctx, jahr).await?;
    let gibt_es = meldungen(&e, jahr, g.personen.len()).iter().any(|(m, _)| m == meldung);
    if !gibt_es {
        return Err(validation(
            format!("{meldung} does not exist for the chosen Veranlagungsart"),
            format!("{meldung} gibt es bei der gewählten Veranlagungsart nicht."),
        )
        .next("Read the Meldungen of the Erklärung (tax_return.get).")
        .next_de("Meldungen der Erklärung ansehen"));
    }
    let werte = formularwerte(&g, &e, fuer);
    let w: Werte = werte.iter().map(|x| (x.schluessel.clone(), x.wert.clone())).collect();
    let personen: Vec<&str> = match fuer {
        Some(0) => vec!["a"],
        Some(_) => vec!["b"],
        None if g.personen.len() == 2 && e.gewaehlt == Veranlagungsart::Zusammenveranlagung => vec!["a", "b"],
        None => vec!["a"],
    };
    let mut stand = json!({
        "v": 1,
        "meldungsart": MELDUNGSART,
        "formular": { "kennung": "est", "gueltig_ab": format!("{jahr}-01-01") },
        "steuernummer": g.steuernummer,
        "zeitraum": jahr.to_string(),
        "personen": personen,
        "version": 1,
        "werte": w,
    });
    if let Some(d) = declarant(ctx, &g, &personen).await? {
        stand["declarant"] = d;
    }
    // D-425: the own entries as released (kept with the Freigabe), and the topics answered with yes
    // that have none in the household: the data set cannot hold them yet (decuma_meldung::elster_est).
    let eigene: Vec<&str> = werte
        .iter()
        .filter(|w| w.own_entry)
        .map(|w| w.schluessel.as_str())
        .collect();
    if !eigene.is_empty() {
        stand["own_entries"] = json!(eigene);
    }
    let offen: Vec<Value> = e
        .not_computed
        .iter()
        .filter(|n| {
            !g.haushalt.own_entries.iter().any(|o| {
                decuma_einkommensteuer::veranlagung::entry_line(&o.form, &o.line)
                    .is_some_and(|(t, _)| t.topic == n.topic)
            })
        })
        .map(|n| json!({ "form": n.form, "takes_entries": !n.entry_lines.is_empty() }))
        .collect();
    if !offen.is_empty() {
        stand["not_computed"] = json!(offen);
    }
    let hash = decuma_meldung::hash(&stand);
    Ok(Stand {
        meldung: meldung.into(),
        jahr,
        fuer,
        g,
        e,
        werte,
        stand,
        hash,
    })
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstFreigabe")]
pub struct Freigabe {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub hash: String,
    /// gueltig, verbraucht, verfallen.
    #[serde(rename = "state")]
    pub zustand: String,
    pub am: chrono::DateTime<chrono::Utc>,
    #[serde(rename = "persons")]
    pub personen: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Schaetzung {
    /// The forms the estimate leaves out: topics Decuma does not compute yet.
    pub excludes: Vec<String>,
    pub festzusetzende_einkommensteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub kirchensteuer: Option<Decimal>,
    pub erstattung: Decimal,
    #[serde(rename = "notice")]
    pub hinweis: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstMeldungSchritt")]
pub struct Schritt {
    pub code: String,
    pub text: String,
    pub href: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstAbweichung")]
pub struct Abweichung {
    pub schluessel: String,
    #[serde(rename = "transmitted")]
    pub uebermittelt: Option<String>,
    pub berechnet: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EstMeldung {
    pub meldung: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "persons")]
    pub personen: Vec<String>,
    /// entwurf, freigegeben, uebermittelt.
    #[serde(rename = "state")]
    pub zustand: String,
    pub werte: Vec<Formularwert>,
    pub stand: Value,
    pub stand_hash: String,
    /// None while an open point withholds the estimate.
    pub schaetzung: Option<Schaetzung>,
    pub offene_punkte: Vec<crate::befehle::Punkt>,
    #[serde(rename = "release_missing", alias = "freigabe_fehlt")]
    pub freigabe_fehlt: Option<Schritt>,
    #[serde(rename = "release")]
    pub freigabe: Option<Freigabe>,
    pub haftung: Option<String>,
    pub anlage_euer: Vec<String>,
    #[serde(rename = "deviations")]
    pub abweichungen: Vec<Abweichung>,
    pub weg: String,
    /// The ways of this installation: von_hand, and eric where offered; the refusal of eric names
    /// what keeps it from sending (no certificate, a detail the data set lacks).
    pub wege: Vec<decuma_meldung::befehle::Weg>,
    /// The input sheet of this version was opened (the way eric then asks that it was not filed).
    pub begun_by_hand: bool,
    /// After filing: the Transferticket, its day and what happens next, as recorded.
    #[serde(rename = "transmitted")]
    pub uebermittelt: Option<Vermerkt>,
}

struct Fakten {
    freigabe: Option<angaben::Freigabe>,
    /// The Übermittlung with its Meldungsstand, Transferticket and day.
    uebermittelt: Option<angaben::Gesendet>,
}

async fn fakten(ctx: &mut Ctx, meldung: &str, jetzt: &[u8]) -> Result<Fakten, Error> {
    Ok(Fakten {
        freigabe: angaben::freigabe(ctx, meldung, 1, jetzt).await?,
        uebermittelt: angaben::gesendet(ctx, meldung)
            .await?
            .into_iter()
            .find(|g| g.version == 1),
    })
}

fn personen_namen(s: &Stand) -> Vec<String> {
    match s.fuer {
        Some(i) => vec![s.g.personen[i].name.clone()],
        None if s.e.gewaehlt == Veranlagungsart::Zusammenveranlagung => {
            s.g.personen.iter().map(|p| p.name.clone()).collect()
        }
        None => s.g.personen.iter().take(1).map(|p| p.name.clone()).collect(),
    }
}

/// The one thing that keeps the Freigabe from being given, or none.
fn fehlt(s: &Stand, f: &Fakten, sp: Sprache) -> Option<(Schritt, Error)> {
    let href = format!("#/steuern/{}/freigabe", s.meldung);
    let schritt = |code: &str, en: &str, de: &str, href: String| Schritt {
        code: code.into(),
        text: tx(sp, en, de),
        href,
    };
    let diese = s.e.meldungen.iter().find(|m| m.person == s.fuer);
    if let Some(o) = s.e.offen.iter().find(|o| {
        o.sperrt()
            && diese.is_none_or(|m| m.sperrt.contains(&o.code))
            && (s.fuer.is_none() || o.person.is_none() || o.person == s.fuer)
    }) {
        return Some((
            schritt(o.code, o.text_en, o.text, "#/privat/est".into()),
            conflict(
                o.text_en,
                o.text,
                "Change the Angabe in its section.",
                "Angabe im Abschnitt ändern",
            ),
        ));
    }
    let personen: Vec<usize> = match s.fuer {
        Some(i) => vec![i],
        None if s.e.gewaehlt == Veranlagungsart::Zusammenveranlagung => (0..s.g.personen.len()).collect(),
        None => vec![0],
    };
    if personen.iter().any(|i| {
        s.g.personen
            .get(*i)
            .is_none_or(|p| p.stamm.identifikationsnummer.is_none())
    }) {
        return Some((
            schritt(
                "identifikationsnummer_fehlt",
                "Enter the Identifikationsnummer of every Person.",
                "Identifikationsnummer jeder Person eintragen",
                "#/konto/unternehmen/haushalt".into(),
            ),
            conflict(
                "the Identifikationsnummer of a Person is missing",
                "Die Identifikationsnummer einer Person fehlt.",
                "Enter it under Konto > Haushalt.",
                "Identifikationsnummer in Konto > Haushalt eintragen",
            ),
        ));
    }
    let gewinn = s.e.betriebe.iter().any(|b| personen.contains(&b.person));
    if gewinn && s.g.steuernummer.is_none() {
        return Some((
            schritt(
                "steuernummer_fehlt",
                "Enter the Steuernummer.",
                "Steuernummer eintragen",
                "#/konto/unternehmen".into(),
            ),
            conflict(
                "the Mandant has no Steuernummer",
                "Die Steuernummer fehlt.",
                "Enter the Steuernummer in Konto > Unternehmen.",
                "Steuernummer in Konto > Unternehmen eintragen",
            ),
        ));
    }
    if f.uebermittelt.is_some() {
        return Some((
            schritt("bereits_uebermittelt", "Already filed.", "Bereits abgegeben.", href),
            conflict(
                "this Erklärung is already filed",
                "Diese Erklärung ist schon abgegeben.",
                "A corrected Erklärung is filed in Mein ELSTER.",
                "Eine berichtigte Erklärung in Mein ELSTER abgeben",
            ),
        ));
    }
    None
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstMeldungPayload")]
pub struct MeldungPayload {
    pub meldung: String,
}

pub struct MeldungLesen;

impl Command for MeldungLesen {
    const NAME: &'static str = "est.get_filing";
    const DESCRIPTION: &'static str = "The Einkommensteuererklärung as a Meldung: the values of the forms with line and source, the Meldungsstand with its hash, the estimate beside it, the open points, what keeps the Freigabe, and after filing the difference to the filed values.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = MeldungPayload;
    type Output = EstMeldung;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<EstMeldung, Error> {
        let sp = ctx.sprache;
        let s = stand(ctx, &p.meldung).await?;
        let f = fakten(ctx, &p.meldung, &s.hash).await?;
        let erkl = crate::befehle::lesen(ctx, s.jahr).await?;
        let hex_hash = hex::encode(&s.hash);
        let zustand = if f.uebermittelt.is_some() {
            "uebermittelt"
        } else if f.freigabe.as_ref().is_some_and(|x| x.hash == s.hash) {
            "freigegeben"
        } else {
            "entwurf"
        };
        let freigabe = f.freigabe.as_ref().map(|x| Freigabe {
            freigabe_id: x.id,
            hash: hex::encode(&x.hash),
            zustand: if f.uebermittelt.is_some() {
                "verbraucht"
            } else if x.hash == s.hash {
                "gueltig"
            } else {
                "verfallen"
            }
            .into(),
            am: x.am,
            personen: x.stammdaten["personen"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(String::from))
                .collect(),
        });
        let rechnung = match s.fuer {
            Some(i) => s.e.einzeln.get(i),
            None => s.e.gewaehlte(),
        };
        let zurueck =
            s.e.offen
                .iter()
                .any(|o| o.withholds_estimate() && (s.fuer.is_none() || o.person.is_none() || o.person == s.fuer));
        let schaetzung = (!zurueck).then(|| Schaetzung {
            excludes: s.e.not_computed.iter().map(|n| n.form.to_string()).collect(),
            festzusetzende_einkommensteuer: rechnung.map_or(Decimal::ZERO, |r| r.festzusetzende_einkommensteuer),
            solidaritaetszuschlag: rechnung.map_or(Decimal::ZERO, |r| r.solidaritaetszuschlag),
            kirchensteuer: rechnung.and_then(|r| r.kirchensteuer),
            erstattung: rechnung.map_or(Decimal::ZERO, |r| r.erstattung),
            hinweis: match crate::ohne(&s.e, sp) {
                Some(o) => format!(
                    "{o}, {}",
                    tx(
                        sp,
                        "by the formula of the statute; the Finanzamt computes the tax.",
                        "nach der Formel des Gesetzes; die Steuer rechnet das Finanzamt."
                    )
                ),
                None => tx(
                    sp,
                    "Estimate by the formula of the statute; the Finanzamt computes the tax.",
                    "Schätzung nach der Formel des Gesetzes; die Steuer rechnet das Finanzamt.",
                ),
            },
        });
        let abweichungen = match &f.uebermittelt {
            Some(g) => angaben::abweichungen(&g.stand["werte"], &s.stand["werte"])
                .into_iter()
                .map(|(schluessel, uebermittelt, berechnet)| Abweichung {
                    schluessel,
                    uebermittelt,
                    berechnet,
                })
                .collect(),
            None => vec![],
        };
        let freigabe_fehlt = fehlt(&s, &f, sp).map(|x| x.0).or_else(|| {
            (zustand == "entwurf").then(|| Schritt {
                code: "offene_punkte_bestaetigen".into(),
                text: tx(
                    sp,
                    "I have read the open points and release anyway.",
                    "Ich habe die offenen Punkte gelesen und gebe trotzdem frei.",
                ),
                href: format!("#/steuern/{}/freigabe", s.meldung),
            })
        });
        let personen = personen_namen(&s);
        let haftung = (personen.len() == 2).then(|| {
            tx(
                sp,
                "Spouses assessed together both owe the whole tax (§ 44 Abs. 1 AO).",
                "Bei Zusammenveranlagung schuldet jeder von euch die gesamte Steuer (§ 44 Abs. 1 AO).",
            )
        });
        let anlage_euer =
            s.e.betriebe
                .iter()
                .map(|b| {
                    tx(
                        sp,
                        format!("The Anlage EÜR of {} is a filing of its own.", b.bezeichnung),
                        format!("Die Anlage EÜR von {} ist eine eigene Abgabe.", b.bezeichnung),
                    )
                })
                .collect();
        let offene_punkte = erkl.offene_punkte;
        let mut wege = vec![decuma_meldung::eric::way(ctx, &decuma_ports::VonHand).await?];
        wege.extend(decuma_meldung::befehle::wege_der(ctx, MELDUNGSART).await?);
        for w in wege.iter_mut().filter(|w| w.weg == "eric" && w.refusal.is_none()) {
            if let Err(why) = decuma_meldung::elster_est::est(&s.stand, decuma_ports::eric::Mode::Test) {
                w.refusal = Some(sp.pick(&why.en, &why.de).to_string());
            }
        }
        let begun_by_hand = decuma_meldung::eric::begun_by_hand(ctx, &s.meldung, 1).await?;
        Ok(EstMeldung {
            bezeichnung: tx(
                sp,
                format!("Einkommensteuererklärung {}", s.jahr),
                format!("Einkommensteuererklärung {}", s.jahr),
            ),
            meldung: s.meldung.clone(),
            jahr: s.jahr,
            personen,
            zustand: zustand.into(),
            werte: s.werte.clone(),
            stand: s.stand.clone(),
            stand_hash: hex_hash,
            schaetzung,
            offene_punkte,
            freigabe_fehlt,
            freigabe,
            haftung,
            anlage_euer,
            abweichungen,
            weg: tx(sp, "By hand in Mein ELSTER", "Von Hand in Mein ELSTER"),
            wege,
            begun_by_hand,
            uebermittelt: f.uebermittelt.as_ref().map(|g| Vermerkt {
                uebermittlung_id: g.uebermittlung_id,
                transferticket: g.transferticket.clone().unwrap_or_default(),
                uebermittelt_am: g.uebermittelt_am.unwrap_or_else(|| ctx.heute()),
                wie_es_weitergeht: wie_es_weitergeht(sp),
            }),
        })
    }
}

/// The children of the household for the Anlage Kind, in the order of the formular's keys, each with
/// the Kinderbetreuung of the year (all of it: the share of one spouse is the formular value).
fn kinder(g: &Geladen) -> Result<Vec<Value>, Error> {
    let mut out = vec![];
    for s in g.stamm.iter().filter(|s| s.art == "kind") {
        let k: crate::KindStamm = serde_json::from_value(s.werte.clone()).map_err(internal)?;
        let care: Vec<Value> = g
            .angaben
            .iter()
            .filter(|a| a.art == "aufwand")
            .filter_map(|a| serde_json::from_value::<crate::AufwandAngabe>(a.werte.clone()).ok())
            .filter(|a| a.art == v::AufwandArt::Kinderbetreuung && a.kind == Some(s.id))
            .map(|a| json!({ "provider": a.provider, "from": a.from, "to": a.to, "amount": a.betrag }))
            .collect();
        out.push(
            json!({ "first_name": k.name, "birth_date": k.geburtsdatum, "id_number": k.identifikationsnummer,
            "family_benefits_office": k.family_benefits_office, "relation": k.relation, "both_parents": k.zu_beiden,
            "other_parent": k.other_parent, "other_parent_died_on": k.other_parent_died_on,
            "other_parent_unknown": k.other_parent_unknown, "in_household": k.im_haushalt, "lives_abroad": k.lives_abroad,
            "care": care }),
        );
    }
    Ok(out)
}

/// Who declares, for the transmission through ERiC (decuma_meldung::elster_est): the part of the
/// Meldungsstand only that way transmits, so shown and hashed with the values; none where this
/// installation has no such way. What the records do not hold is null; the writer refuses it.
async fn declarant(ctx: &mut Ctx, g: &Geladen, personen: &[&str]) -> Result<Option<Value>, Error> {
    let heute = ctx.heute();
    let Some(mut d) = decuma_meldung::elster::declarant(ctx, g.steuernummer.as_deref(), heute, false).await? else {
        return Ok(None);
    };
    let mut persons = vec![];
    let mut konto = None;
    for k in personen {
        let p = &g.personen[usize::from(*k == "b")];
        let (vorname, nachname, idnr): (String, String, Option<String>) =
            sqlx::query_as("select vorname, nachname, idnr from person where id = $1")
                .bind(p.id)
                .fetch_one(ctx.db())
                .await?;
        let von = |art: &'static str| g.angaben.iter().filter(move |a| a.art == art && a.bezug == Some(p.id));
        let lohn: Vec<Value> = von("lohnsteuerbescheinigung")
            .filter_map(|a| serde_json::from_value::<v::Lohnsteuerbescheinigung>(a.werte.clone()).ok())
            .map(|l| {
                json!({ "gross": l.bruttoarbeitslohn, "wage_tax": l.lohnsteuer, "soli": l.solidaritaetszuschlag,
                    "church_tax": l.kirchensteuer, "tax_class": l.steuerklasse, "factor": l.faktor })
            })
            .collect();
        let arbeit = von("arbeit")
            .filter_map(|a| serde_json::from_value::<Arbeit>(a.werte.clone()).ok())
            .find(|w| w.arbeitstage > 0)
            .unwrap_or_default();
        // The key as entered (11 for keine); without one the writer decides by the Kirchensteuer.
        let religion = p.stamm.religion.clone();
        if konto.is_none()
            && let Some(i) = &p.stamm.iban
        {
            konto = Some((i.clone(), p.stamm.bic.clone()));
        }
        persons.push(
            json!({ "key": k, "id_number": p.stamm.identifikationsnummer.clone().or(idnr), "first_name": vorname,
            "last_name": nachname, "birth_date": p.stamm.geburtsdatum, "religion": religion, "church_member": p.stamm.kirchensteuerpflichtig,
            "workplace": arbeit.workplace, "meeting_point": arbeit.meeting_point, "wage_statements": lohn }),
        );
    }
    d["persons"] = json!(persons);
    d["married_since"] = json!(g.haushalt.ehe.as_ref().map(|e| e.verheiratet_am));
    // The holders: every spouse with that IBAN (the same IBAN on both is their joint account).
    let iban = konto.as_ref().map(|k| k.0.replace(' ', ""));
    let holders: Vec<&str> = g
        .personen
        .iter()
        .zip(["a", "b"])
        .filter(|(p, _)| iban.is_some() && p.stamm.iban.as_ref().map(|i| i.replace(' ', "")) == iban)
        .map(|x| x.1)
        .collect();
    d["iban"] = json!(konto.as_ref().map(|k| &k.0));
    d["bic"] = json!(konto.and_then(|k| k.1));
    d["account_holders"] = json!(holders);
    d["children"] = json!(kinder(g)?);
    Ok(Some(d))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstFreigebenPayload")]
pub struct FreigebenPayload {
    pub meldung: String,
    /// `stand_hash` of the Meldung the person saw.
    pub hash: String,
    /// "Ich habe die offenen Punkte gelesen und gebe trotzdem frei."
    pub offene_punkte_gelesen: bool,
    /// The confirmation for both Personen of a Zusammenveranlagung.
    #[serde(default)]
    pub fuer_beide: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstFreigegeben")]
pub struct Freigegeben {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub hash: String,
}

pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "est.release";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str = "Gives the Freigabe for exactly the values of the Einkommensteuererklärung the person saw (its hash): a human of the Mandant only. For a Zusammenveranlagung one Freigabe confirmed for both Personen.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = FreigebenPayload;
    type Output = Freigegeben;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<Freigegeben, Error> {
        let sp = ctx.sprache;
        let s = stand(ctx, &p.meldung).await?;
        let f = fakten(ctx, &p.meldung, &s.hash).await?;
        if let Some((_, e)) = fehlt(&s, &f, sp) {
            return Err(e);
        }
        if p.hash != hex::encode(&s.hash) {
            return Err(angaben::hash_geaendert());
        }
        if !p.offene_punkte_gelesen {
            return Err(validation(
                "confirm: I have read the open points and release anyway",
                "Bestätige: Ich habe die offenen Punkte gelesen und gebe trotzdem frei.",
            ));
        }
        let personen = personen_namen(&s);
        if personen.len() == 2 && !p.fuer_beide {
            return Err(validation(
                "a joint Erklärung is released for both Personen: confirm fuer_beide",
                "Eine gemeinsame Erklärung wird für beide Personen freigegeben: bestätige für beide.",
            ));
        }
        let erkl = crate::befehle::lesen(ctx, s.jahr).await?;
        let stammdaten = json!({
            "personen": personen,
            "veranlagungsart": s.e.gewaehlt,
            "offene_punkte": erkl.offene_punkte.iter().map(|x| &x.code).collect::<Vec<_>>(),
            "haftung": personen.len() == 2,
            "bescheidvergleich": bescheidvergleich(ctx, &s).await?,
        });
        let id = angaben::freigabe_speichern(
            ctx,
            angaben::NeueFreigabe {
                meldung: &s.meldung,
                version: 1,
                hash: &s.hash,
                stand: &s.stand,
                werte: serde_json::to_value(&s.werte).map_err(internal)?,
                formular: "est",
                formular_ab: NaiveDate::from_ymd_opt(s.jahr, 1, 1).ok_or_else(|| internal("year"))?,
                stammdaten,
            },
        )
        .await?;
        let frist =
            s.e.meldungen
                .iter()
                .find(|m| m.person == s.fuer)
                .and_then(|m| m.pflicht.frist);
        if frist.is_some_and(|f| ctx.heute() >= f) {
            ctx.warn(
                "frist_expired",
                "The deadline has passed; the Finanzamt may set a late filing surcharge (§ 152 AO).",
                "Die Frist ist abgelaufen; das Finanzamt kann einen Verspätungszuschlag festsetzen (§ 152 AO).",
            );
        }
        Ok(Freigegeben {
            freigabe_id: id,
            meldung: s.meldung,
            hash: hex::encode(&s.hash),
        })
    }
}

/// The computation behind the released values, by the lines of the Bescheid comparison (rule data
/// `einkommensteuer bescheidvergleich`): kept with the Freigabe, so the Bescheid is compared with the
/// Erklärung as filed, not as the records stand later.
async fn bescheidvergleich(ctx: &mut Ctx, s: &Stand) -> Result<Value, Error> {
    let Some(r) = (match s.fuer {
        Some(i) => s.e.einzeln.get(i),
        None => s.e.gewaehlte(),
    }) else {
        return Ok(Value::Null);
    };
    let ende = NaiveDate::from_ymd_opt(s.jahr, 12, 31).ok_or_else(|| internal("year"))?;
    let aufrunden = decuma_regelwerk::gueltig_lesen(ctx, MELDUNGSART, "bescheidvergleich", ende)
        .await?
        .and_then(|v| decuma_verwaltung::bescheid::Est::aus(&v.inhalt))
        .ok_or_else(|| internal("rule data einkommensteuer bescheidvergleich"))?
        .zuschlaege_aufrunden;
    let h = &s.g.haushalt;
    Ok(json!({
        "werte": decuma_einkommensteuer::veranlagung::bescheidvergleich(h, r, aufrunden),
        "splitting": r.splitting,
        "land": r.personen.first().and_then(|i| h.personen.get(*i)).and_then(|p| p.land.clone()),
    }))
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstBlattzeile")]
pub struct Blattzeile {
    pub anlage: String,
    pub person: Option<String>,
    pub objekt: Option<usize>,
    pub zeile: Option<u32>,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub wert: String,
}

#[derive(Default, Serialize, schemars::JsonSchema)]
pub struct EstEingabeblatt {
    pub meldung: String,
    pub hash: String,
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    #[serde(rename = "outdated")]
    pub veraltet: bool,
    #[serde(rename = "rows")]
    pub zeilen: Vec<Blattzeile>,
    #[serde(rename = "notices")]
    pub hinweise: Vec<String>,
}

const REIHENFOLGE: &[&str] = &[
    "Hauptvordruck",
    "Sonstiges",
    "N",
    "Vorsorgeaufwand",
    "Sonderausgaben",
    "Außergewöhnliche Belastungen",
    "Haushaltsnahe Aufwendungen",
    "Kind",
    "KAP",
    "R",
    "R-AV/bAV",
    "V",
    "S",
    "G",
];

fn blatt(s: &Stand, freigabe_id: Uuid, freigegeben: &[u8], sp: Sprache) -> EstEingabeblatt {
    let mut werte = s.werte.clone();
    werte.sort_by_key(|w| {
        (
            REIHENFOLGE.iter().position(|a| *a == w.anlage).unwrap_or(99),
            w.person,
            w.objekt,
            w.zeile.unwrap_or(999),
        )
    });
    let mut hinweise = vec![];
    if !s.e.betriebe.is_empty() {
        hinweise.push(tx(
            sp,
            "The Anlage EÜR of each Betrieb is a filing of its own.",
            "Die Anlage EÜR jedes Betriebs ist eine eigene Abgabe.",
        ));
    }
    EstEingabeblatt {
        meldung: s.meldung.clone(),
        hash: hex::encode(freigegeben),
        freigabe_id,
        veraltet: freigegeben != s.hash.as_slice(),
        zeilen: werte
            .into_iter()
            .map(|w| Blattzeile {
                anlage: w.anlage.into(),
                person: w
                    .person
                    .map(|i| s.g.personen.get(i).map_or(String::new(), |p| p.name.clone())),
                objekt: w.objekt.map(|o| o + 1),
                zeile: w.zeile,
                bezeichnung: w.bezeichnung.into(),
                wert: w.wert,
            })
            .collect(),
        hinweise,
    }
}

pub struct Eingabeblatt;

impl Command for Eingabeblatt {
    const NAME: &'static str = "est.input_sheet";
    const DESCRIPTION: &'static str =
        "The input sheet of the newest Freigabe in the order of the forms, to enter the values by hand in Mein ELSTER.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = MeldungPayload;
    type Output = EstEingabeblatt;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<EstEingabeblatt, Error> {
        let s = stand(ctx, &p.meldung).await?;
        let f = fakten(ctx, &p.meldung, &s.hash).await?;
        let Some(x) = f.freigabe else {
            return Err(angaben::nicht_freigegeben());
        };
        Ok(blatt(&s, x.id, &x.hash, ctx.sprache))
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "MeldungBegonnen")]
pub struct Begonnen {
    pub uebermittlung_id: Uuid,
    pub eingabeblatt: EstEingabeblatt,
    /// Way eric: the outcome.
    #[serde(rename = "state", skip_serializing_if = "Option::is_none")]
    pub zustand: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transferticket: Option<String>,
    #[serde(rename = "reason", skip_serializing_if = "Option::is_none")]
    pub grund: Option<String>,
}

fn weg_von_hand() -> String {
    "von_hand".into()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstUebermittelnPayload")]
pub struct UebermittelnPayload {
    pub meldung: String,
    /// von_hand or eric.
    #[serde(default = "weg_von_hand")]
    pub weg: String,
    /// Not filed by hand although its input sheet was opened.
    #[serde(default)]
    pub not_filed_by_hand: bool,
}

fn bereits_abgegeben() -> Error {
    conflict(
        "already filed",
        "Schon abgegeben.",
        "A corrected Erklärung is filed in Mein ELSTER.",
        "Eine berichtigte Erklärung in Mein ELSTER abgeben",
    )
}

fn jahresgrenzen(jahr: i32) -> Result<(NaiveDate, NaiveDate), Error> {
    Ok((
        NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| internal("year"))?,
        NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or_else(|| internal("year"))?,
    ))
}

pub struct Uebermitteln;

impl Command for Uebermitteln {
    const NAME: &'static str = "est.transmit";
    const DESCRIPTION: &'static str = "Starts the Übermittlung of the released Erklärung: von_hand returns the input sheet; eric sends it with the own certificate.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = UebermittelnPayload;
    type Output = Begonnen;
    async fn handle(p: UebermittelnPayload, ctx: &mut Ctx) -> Result<Begonnen, Error> {
        let eric = match p.weg.as_str() {
            "von_hand" => None,
            "eric" => Some(
                decuma_meldung::befehle::wege(ctx)
                    .into_iter()
                    .find(|w| w.name() == "eric" && w.meldungsarten().contains(&MELDUNGSART))
                    .ok_or_else(|| {
                        validation(
                            "this installation transmits no Erklärung directly; the way is von_hand",
                            "Diese Installation übermittelt keine Erklärung direkt; der Weg ist von Hand.",
                        )
                    })?,
            ),
            w => {
                return Err(validation(
                    format!("no way {w} for the Erklärung (von_hand, eric)"),
                    format!("Den Weg {w} gibt es für die Erklärung nicht (von_hand, eric)."),
                ));
            }
        };
        // First, from the stored Freigabe: an accepted attempt not yet recorded is recorded, not sent again.
        if eric.is_some()
            && let Some(done) = decuma_meldung::eric::settle(ctx, MELDUNGSART, &p.meldung).await?
        {
            return Ok(Begonnen {
                uebermittlung_id: done.id,
                eingabeblatt: EstEingabeblatt {
                    meldung: p.meldung.clone(),
                    ..Default::default()
                },
                zustand: Some(done.state.into()),
                transferticket: done.transferticket,
                grund: done.reason,
            });
        }
        let s = stand(ctx, &p.meldung).await?;
        let f = fakten(ctx, &p.meldung, &s.hash).await?;
        if f.uebermittelt.is_some() {
            return Err(bereits_abgegeben());
        }
        let Some(x) = f.freigabe.filter(|x| x.hash == s.hash) else {
            return Err(angaben::keine_gueltige());
        };
        let b = blatt(&s, x.id, &x.hash, ctx.sprache);
        let (von, bis) = jahresgrenzen(s.jahr)?;
        if let Some(weg) = eric {
            decuma_meldung::eric::nothing_open(ctx, MELDUNGSART, &s.meldung, von, bis, None).await?;
            let mode = weg.electronic().ok_or_else(|| internal("eric is electronic"))?;
            let datensatz =
                decuma_meldung::elster_est::est(&x.stand, mode).map_err(decuma_meldung::elster_est::Refusal::error)?;
            let released_by: Value = sqlx::query_scalar("select actor from meldung_freigabe where id = $1")
                .bind(x.id)
                .fetch_one(ctx.db())
                .await?;
            let done = decuma_meldung::eric::transmit(
                ctx,
                weg,
                decuma_meldung::eric::Job {
                    meldung: s.meldung.clone(),
                    meldungsart: MELDUNGSART,
                    von,
                    bis,
                    version: 1,
                    freigabe_id: x.id,
                    released_by,
                    hash: x.hash.clone(),
                    stand: x.stand.clone(),
                    stammdaten: x.stammdaten.clone(),
                    eingabeblatt: serde_json::to_value(&b).map_err(internal)?,
                    datensatz,
                    not_filed_by_hand: p.not_filed_by_hand,
                },
            )
            .await?;
            return Ok(Begonnen {
                uebermittlung_id: done.id,
                eingabeblatt: b,
                zustand: Some(done.state.into()),
                transferticket: done.transferticket,
                grund: done.reason,
            });
        }
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &s.meldung,
                meldungsart: MELDUNGSART,
                von,
                bis,
                version: 1,
                freigabe_id: Some(x.id),
                weg: "von_hand",
                hash: &s.hash,
                stand: &s.stand,
                stammdaten: &x.stammdaten,
                protokoll: Some(serde_json::to_value(&b).map_err(internal)?),
            },
        )
        .await?;
        Ok(Begonnen {
            uebermittlung_id: id,
            eingabeblatt: b,
            zustand: None,
            transferticket: None,
            grund: None,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstFreizeichnungsdokument")]
pub struct Freizeichnung {
    pub meldung: String,
    pub hash: String,
    /// PDF, base64.
    pub pdf: Option<String>,
    pub findings: Vec<String>,
}

/// The Freizeichnungsdokument before sending (ERiC Entwicklerhandbuch 5.1.4.3, preview EBV-9).
pub struct FreizeichnungLesen;

impl Command for FreizeichnungLesen {
    const NAME: &'static str = "est.release_document";
    const DESCRIPTION: &'static str = "Preview of the Freizeichnungsdokument (way eric); nothing is sent.";
    const KIND: Kind = Kind::Query;
    const FLAG: Option<&'static str> = Some("eric");
    type Payload = MeldungPayload;
    type Output = Freizeichnung;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<Freizeichnung, Error> {
        let s = stand(ctx, &p.meldung).await?;
        let installed = ctx.services.get::<decuma_ports::eric::Installed>()?;
        let d = decuma_meldung::elster_est::est(&s.stand, installed.worker.mode())
            .map_err(decuma_meldung::elster_est::Refusal::error)?;
        let a = installed
            .worker
            .call(decuma_ports::eric::Request::Preview {
                datenart: d.datenart,
                xml: d.xml,
            })
            .await;
        if a.outcome == decuma_ports::eric::Outcome::Setup {
            return Err(conflict(
                "the official library does not answer",
                "Die amtliche Bibliothek antwortet nicht.",
                "Try again later.",
                "Später erneut versuchen",
            ));
        }
        Ok(Freizeichnung {
            meldung: s.meldung,
            hash: hex::encode(&s.hash),
            pdf: a.protocol_pdfs.into_iter().next(),
            findings: a.findings.iter().map(|f| format!("{}: {}", f.code, f.text)).collect(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstVermerkenPayload")]
pub struct VermerkenPayload {
    pub meldung: String,
    pub transferticket: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstVermerkt")]
pub struct Vermerkt {
    pub uebermittlung_id: Uuid,
    pub transferticket: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    /// What happens next.
    pub wie_es_weitergeht: String,
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "est.mark_as_transmitted";
    const DESCRIPTION: &'static str =
        "Records the Transferticket of the Erklärung filed by hand in Mein ELSTER; uses up the Freigabe.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let sp = ctx.sprache;
        let ticket = angaben::transferticket(&p.transferticket)?;
        let s = stand(ctx, &p.meldung).await?;
        let f = fakten(ctx, &p.meldung, &s.hash).await?;
        if f.uebermittelt.is_some() {
            return Err(conflict(
                "already filed",
                "Schon abgegeben.",
                "A corrected Erklärung is filed in Mein ELSTER.",
                "Eine berichtigte Erklärung in Mein ELSTER abgeben",
            ));
        }
        let Some(x) = f.freigabe else {
            return Err(conflict(
                "no Freigabe",
                "Keine Freigabe.",
                "Release first.",
                "erst freigeben",
            ));
        };
        if x.hash != s.hash {
            return Err(angaben::verfallen());
        }
        let Some(u) = angaben::begonnene(ctx, x.id).await? else {
            return Err(angaben::nicht_begonnen());
        };
        let heute = ctx.heute();
        angaben::angenommen(ctx, u, &s.meldung, 1, &ticket, heute).await?;
        Ok(Vermerkt {
            uebermittlung_id: u,
            transferticket: ticket,
            uebermittelt_am: heute,
            wie_es_weitergeht: wie_es_weitergeht(sp),
        })
    }
}

fn wie_es_weitergeht(sp: Sprache) -> String {
    tx(
        sp,
        "The Finanzamt computes the tax and sends the Bescheid; a remaining payment is due one month after it is announced (§ 36 Abs. 4 EStG). Keep the Belege; they are handed in only on request.",
        "Das Finanzamt rechnet die Steuer und schickt den Bescheid; eine Abschlusszahlung ist einen Monat nach seiner Bekanntgabe fällig (§ 36 Abs. 4 EStG). Bewahre die Belege auf; sie werden nur auf Anforderung eingereicht.",
    )
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstNichtUnterstuetzt")]
pub struct NichtUnterstuetzt {
    pub anlage: String,
    #[serde(rename = "rows")]
    pub zeilen: String,
    #[serde(rename = "reason")]
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FormularOut {
    pub kennung: String,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub nicht_unterstuetzt: Vec<NichtUnterstuetzt>,
}

pub struct FormularEst;

impl Command for FormularEst {
    const NAME: &'static str = "form_definition.est";
    const DESCRIPTION: &'static str = "The Formulardefinition of the Einkommensteuererklärung of a year with the generated list of forms and lines it does not cover.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    const SCOPE: decuma_commands::Scope = decuma_commands::Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = crate::befehle::Jahr;
    type Output = FormularOut;
    async fn handle(p: crate::befehle::Jahr, _ctx: &mut Ctx) -> Result<FormularOut, Error> {
        jahr_angeboten(p.jahr)?;
        Ok(FormularOut {
            kennung: "est".into(),
            gueltig_ab: NaiveDate::from_ymd_opt(p.jahr, 1, 1).ok_or_else(|| internal("year"))?,
            nicht_unterstuetzt: formular::NICHT_UNTERSTUETZT
                .iter()
                .map(|(a, z, g)| NichtUnterstuetzt {
                    anlage: (*a).into(),
                    zeilen: (*z).into(),
                    grund: (*g).into(),
                })
                // The topics not computed (D-425), from the same list the Erklärung uses.
                .chain(v::NOT_COMPUTED.iter().map(|n| NichtUnterstuetzt {
                    anlage: n.form.into(),
                    zeilen: if n.lines.is_empty() { "alle".into() } else { n.lines.into() },
                    grund: if n.entry_lines.is_empty() {
                        "Not computed; entered in Mein ELSTER".into()
                    } else {
                        let z: Vec<String> = n.entry_lines.iter().map(|l| l.line.to_string()).collect();
                        format!("Not computed; the person enters lines {} herself and they go into the Erklärung as entered", z.join(", "))
                    },
                }))
                .collect(),
        })
    }
}
