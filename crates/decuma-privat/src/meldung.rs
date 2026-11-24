//! The Einkommensteuererklärung as a Meldung (ADR 0037): the values of the forms, the Meldungsstand
//! and its hash, the Freigabe of a human of the Mandant, the input sheet for Mein ELSTER and the
//! Transferticket. Reuses the tables of Filing 1 (`meldung_freigabe`, `uebermittlung`,
//! `uebermittlung_ergebnis`, `uebermittelt`) with `meldungsart = 'einkommensteuer'`.

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Sprache};
use decuma_core::Uuid;
use decuma_einkommensteuer::formular::{self, Formularwert};
use decuma_einkommensteuer::veranlagung::{Ergebnis, Veranlagungsart};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::*;

pub const MELDUNGSART: &str = "einkommensteuer";

fn conflict(en: impl Into<String>, de: impl Into<String>, next: &str, next_de: &str) -> Error {
    Error::new(Code::Conflict, en).de(de).next(next).next_de(next_de)
}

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
        .next("Read the Meldungen of the Erklärung (erklaerung.lesen).")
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
    let stand = json!({
        "v": 1,
        "meldungsart": MELDUNGSART,
        "formular": { "kennung": "est", "gueltig_ab": format!("{jahr}-01-01") },
        "steuernummer": g.steuernummer,
        "zeitraum": jahr.to_string(),
        "personen": personen,
        "version": 1,
        "werte": w,
    });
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
    pub freigabe_id: Uuid,
    pub hash: String,
    /// gueltig, verbraucht, verfallen.
    pub zustand: String,
    pub am: chrono::DateTime<chrono::Utc>,
    pub personen: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Schaetzung {
    pub festzusetzende_einkommensteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub kirchensteuer: Option<Decimal>,
    pub erstattung: Decimal,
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
    pub uebermittelt: Option<String>,
    pub berechnet: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EstMeldung {
    pub meldung: String,
    pub bezeichnung: String,
    pub jahr: i32,
    pub personen: Vec<String>,
    /// entwurf, freigegeben, uebermittelt.
    pub zustand: String,
    pub werte: Vec<Formularwert>,
    pub stand: Value,
    pub stand_hash: String,
    /// None while an open point withholds the estimate.
    pub schaetzung: Option<Schaetzung>,
    pub offene_punkte: Vec<crate::befehle::Punkt>,
    pub freigabe_fehlt: Option<Schritt>,
    pub freigabe: Option<Freigabe>,
    pub haftung: Option<String>,
    pub anlage_euer: Vec<String>,
    pub abweichungen: Vec<Abweichung>,
    pub weg: String,
    /// After filing: the Transferticket, its day and what happens next, as recorded.
    pub uebermittelt: Option<Vermerkt>,
}

struct Fakten {
    freigabe: Option<(Uuid, Vec<u8>, Value, chrono::DateTime<chrono::Utc>)>,
    /// The Übermittlung, its Meldungsstand, Transferticket and day.
    uebermittelt: Option<(Uuid, Value, Option<String>, Option<NaiveDate>)>,
}

async fn fakten(ctx: &mut Ctx, meldung: &str, jetzt: &[u8]) -> Result<Fakten, Error> {
    let freigabe: Option<(Uuid, Vec<u8>, Value, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "select id, hash, stammdaten, erstellt_am from meldung_freigabe where meldung = $1 order by hash = $2 desc, erstellt_am desc, id desc limit 1",
    )
    .bind(meldung)
    .bind(jetzt)
    .fetch_optional(ctx.db())
    .await?;
    let uebermittelt: Option<(Uuid, Value, Option<String>, Option<NaiveDate>)> = sqlx::query_as(
        "select u.id, u.stand, e.transferticket, e.uebermittelt_am from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
           left join uebermittlung_ergebnis e on e.uebermittlung_id = u.id where t.meldung = $1 and t.version = 1",
    )
    .bind(meldung)
    .fetch_optional(ctx.db())
    .await?;
    Ok(Fakten { freigabe, uebermittelt })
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
    if !s.g.haushalt.ausserhalb.is_empty() {
        let next =
            "In Mein ELSTER fertigstellen oder fachlich klären lassen; die Werte bis hierher stehen im Eingabeblatt";
        return Some((
            schritt(
                "ausserhalb_des_umfangs",
                "Finish the return in Mein ELSTER or have it assessed; the values so far are on the input sheet.",
                next,
                format!("#/steuern/{}/eingabeblatt", s.meldung),
            ),
            conflict(
                "the Erklärung contains a case this product does not compute",
                "Die Erklärung enthält einen Fall, den das Programm nicht rechnet.",
                "Finish the return in Mein ELSTER or have it assessed; the values so far are on the input sheet.",
                next,
            ),
        ));
    }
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
                "Der Mandant hat keine Steuernummer.",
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
    const NAME: &'static str = "est.meldung_lesen";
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
        } else if f.freigabe.as_ref().is_some_and(|x| x.1 == s.hash) {
            "freigegeben"
        } else {
            "entwurf"
        };
        let freigabe = f.freigabe.as_ref().map(|(id, h, st, am)| Freigabe {
            freigabe_id: *id,
            hash: hex::encode(h),
            zustand: if f.uebermittelt.is_some() {
                "verbraucht"
            } else if *h == s.hash {
                "gueltig"
            } else {
                "verfallen"
            }
            .into(),
            am: *am,
            personen: st["personen"]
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
                .any(|o| o.haelt_zurueck() && (s.fuer.is_none() || o.person.is_none() || o.person == s.fuer));
        let schaetzung = (!zurueck).then(|| Schaetzung {
            festzusetzende_einkommensteuer: rechnung.map_or(Decimal::ZERO, |r| r.festzusetzende_einkommensteuer),
            solidaritaetszuschlag: rechnung.map_or(Decimal::ZERO, |r| r.solidaritaetszuschlag),
            kirchensteuer: rechnung.and_then(|r| r.kirchensteuer),
            erstattung: rechnung.map_or(Decimal::ZERO, |r| r.erstattung),
            hinweis: tx(
                sp,
                "Estimate by the formula of the statute; the Finanzamt computes the tax.",
                "Schätzung nach der Formel des Gesetzes; die Steuer rechnet das Finanzamt.",
            ),
        });
        let abweichungen = match &f.uebermittelt {
            Some((_, alt, _, _)) => {
                let alt = alt["werte"].as_object().cloned().unwrap_or_default();
                let neu = s.stand["werte"].as_object().cloned().unwrap_or_default();
                let mut keys: Vec<&String> = alt.keys().chain(neu.keys()).collect();
                keys.sort();
                keys.dedup();
                keys.into_iter()
                    .filter(|k| alt.get(*k) != neu.get(*k))
                    .map(|k| Abweichung {
                        schluessel: k.clone(),
                        uebermittelt: alt.get(k).and_then(|x| x.as_str().map(String::from)),
                        berechnet: neu.get(k).and_then(|x| x.as_str().map(String::from)),
                    })
                    .collect()
            }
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
            uebermittelt: f.uebermittelt.as_ref().map(|(id, _, ticket, am)| Vermerkt {
                uebermittlung_id: *id,
                transferticket: ticket.clone().unwrap_or_default(),
                uebermittelt_am: am.unwrap_or_else(|| ctx.heute()),
                wie_es_weitergeht: wie_es_weitergeht(sp),
            }),
        })
    }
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
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub hash: String,
}

pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "est.freigeben";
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
            return Err(conflict(
                "the values changed since you saw them",
                "Die Werte haben sich geändert, seit du sie gesehen hast.",
                "Read the Meldung again and release again.",
                "Meldung neu ansehen und erneut freigeben",
            ));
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
        let id = Uuid::new_v4();
        let stammdaten = json!({
            "personen": personen,
            "veranlagungsart": s.e.gewaehlt,
            "offene_punkte": erkl.offene_punkte.iter().map(|x| &x.code).collect::<Vec<_>>(),
            "haftung": personen.len() == 2,
        });
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into meldung_freigabe (mandant_id, id, meldung, version, hash, stand, werte, formular, formular_ab,
               stammdaten, ohne_vorgaenge, actor, erstellt_am) values ($1, $2, $3, 1, $4, $5, $6, 'est', $7, $8, '{}', $9, $10)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&s.meldung)
        .bind(&s.hash)
        .bind(&s.stand)
        .bind(sqlx::types::Json(&s.werte))
        .bind(NaiveDate::from_ymd_opt(s.jahr, 1, 1))
        .bind(stammdaten)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        let frist =
            s.e.meldungen
                .iter()
                .find(|m| m.person == s.fuer)
                .and_then(|m| m.pflicht.frist);
        if frist.is_some_and(|f| ctx.heute() >= f) {
            ctx.warn(
                "frist_abgelaufen",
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

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstBlattzeile")]
pub struct Blattzeile {
    pub anlage: String,
    pub person: Option<String>,
    pub objekt: Option<usize>,
    pub zeile: Option<u32>,
    pub bezeichnung: String,
    pub wert: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EstEingabeblatt {
    pub meldung: String,
    pub hash: String,
    pub freigabe_id: Uuid,
    pub veraltet: bool,
    pub zeilen: Vec<Blattzeile>,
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
    "R",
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
    const NAME: &'static str = "est.eingabeblatt";
    const DESCRIPTION: &'static str =
        "The input sheet of the newest Freigabe in the order of the forms, to enter the values by hand in Mein ELSTER.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = MeldungPayload;
    type Output = EstEingabeblatt;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<EstEingabeblatt, Error> {
        let s = stand(ctx, &p.meldung).await?;
        let f = fakten(ctx, &p.meldung, &s.hash).await?;
        let Some((id, h, _, _)) = f.freigabe else {
            return Err(conflict(
                "the Meldung has no Freigabe",
                "Die Meldung ist nicht freigegeben.",
                "Release it first.",
                "erst freigeben",
            ));
        };
        Ok(blatt(&s, id, &h, ctx.sprache))
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Begonnen {
    pub uebermittlung_id: Uuid,
    pub eingabeblatt: EstEingabeblatt,
}

pub struct Uebermitteln;

impl Command for Uebermitteln {
    const NAME: &'static str = "est.uebermitteln";
    const DESCRIPTION: &'static str = "Starts the Übermittlung by hand in Mein ELSTER: returns the input sheet; the Übermittlung waits for the Transferticket.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = MeldungPayload;
    type Output = Begonnen;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<Begonnen, Error> {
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
        let Some((fid, h, st, _)) = f.freigabe.filter(|x| x.1 == s.hash) else {
            return Err(conflict(
                "no valid Freigabe of the current values",
                "Keine gültige Freigabe der aktuellen Werte.",
                "Release again and use the new input sheet.",
                "erneut freigeben, neues Eingabeblatt verwenden",
            ));
        };
        let b = blatt(&s, fid, &h, ctx.sprache);
        let id = Uuid::new_v4();
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into uebermittlung (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, weg, hash, stand,
               stammdaten, protokoll, actor, begonnen_am) values ($1, $2, $3, $4, $5, $6, 1, $7, 'von_hand', $8, $9, $10, $11, $12, $13)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&s.meldung)
        .bind(MELDUNGSART)
        .bind(NaiveDate::from_ymd_opt(s.jahr, 1, 1))
        .bind(NaiveDate::from_ymd_opt(s.jahr, 12, 31))
        .bind(fid)
        .bind(&s.hash)
        .bind(&s.stand)
        .bind(st)
        .bind(sqlx::types::Json(&b))
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Begonnen {
            uebermittlung_id: id,
            eingabeblatt: b,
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
    pub uebermittelt_am: NaiveDate,
    /// What happens next, as the kb states it.
    pub wie_es_weitergeht: String,
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "est.als_uebermittelt_vermerken";
    const DESCRIPTION: &'static str =
        "Records the Transferticket of the Erklärung filed by hand in Mein ELSTER; uses up the Freigabe.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let sp = ctx.sprache;
        let ticket = p.transferticket.trim().to_string();
        if ticket.is_empty() {
            return Err(validation("transferticket is empty", "Das Transferticket fehlt."));
        }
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
        let Some((fid, h, _, _)) = f.freigabe else {
            return Err(conflict(
                "no Freigabe",
                "Keine Freigabe.",
                "Release first.",
                "erst freigeben",
            ));
        };
        if h != s.hash {
            return Err(conflict(
                "a value changed since the Freigabe",
                "Ein Wert hat sich seit der Freigabe geändert.",
                "Release again and use the new input sheet.",
                "erneut freigeben, neues Eingabeblatt verwenden",
            ));
        }
        let u: Option<Uuid> =
            sqlx::query_scalar("select id from uebermittlung where freigabe_id = $1 order by begonnen_am desc limit 1")
                .bind(fid)
                .fetch_optional(ctx.db())
                .await?;
        let Some(u) = u else {
            return Err(conflict(
                "no Übermittlung was started",
                "Keine Übermittlung begonnen.",
                "Open the input sheet.",
                "Eingabeblatt öffnen",
            ));
        };
        let heute = ctx.heute();
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into uebermittlung_ergebnis (mandant_id, uebermittlung_id, ergebnis, transferticket, uebermittelt_am, actor, erfasst_am)
             values ($1, $2, 'angenommen', $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(u)
        .bind(&ticket)
        .bind(heute)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        sqlx::query("insert into uebermittelt (mandant_id, meldung, version, uebermittlung_id) values ($1, $2, 1, $3)")
            .bind(ctx.target.id())
            .bind(&s.meldung)
            .bind(u)
            .execute(ctx.db())
            .await?;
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
    pub zeilen: String,
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FormularOut {
    pub kennung: String,
    pub gueltig_ab: NaiveDate,
    pub nicht_unterstuetzt: Vec<NichtUnterstuetzt>,
}

pub struct FormularEst;

impl Command for FormularEst {
    const NAME: &'static str = "formulardefinition.est";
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
                .collect(),
        })
    }
}
