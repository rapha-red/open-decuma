//! The Lohnsteuer-Anmeldung as a Meldung (ADR 0037, ADR 0040 Nr. 9): per Betrieb and
//! Anmeldungszeitraum the Kennzahlen of the settled Abrechnungen of its months, the Meldungsstand
//! and its hash, the Freigabe of a human of the Mandant, the input sheet in the order of the form
//! (`regelwerk/formulardefinition-lsta-*.toml`), the Übermittlung by hand with its Transferticket,
//! a Meldung filed elsewhere and the Berichtigung. Freigabe and Übermittlung are the shared part
//! of `decuma_meldung::angaben` on the tables of Filing 1 with `meldungsart = 'lohnsteuer_anmeldung'`.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, Months, NaiveDate};
use decuma_buchhaltung::{journal, regeln};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::Uuid;
use decuma_mandant::fristen::{self, Frist, Lage};
use decuma_meldung::angaben::{self, Fakten};
use decuma_meldung::{eur, tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::befehle::{
    Anmeldungszeitraum, Einstellungen, aktiver_lauf, betrieb, internal, konten, monat_parse, monatsende,
};
use crate::monat::Funktion;

pub const MELDUNGSART: &str = "lohnsteuer_anmeldung";
pub const FORMULAR: &str = "lsta";

use decuma_commands::conflict;

use decuma_commands::validation;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZeitraumPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// The Anmeldungszeitraum: `YYYY-MM` (month), `YYYY-Qn` (quarter) or `YYYY` (calendar year).
    #[serde(alias = "month")]
    #[serde(rename = "period")]
    pub zeitraum: String,
}

/// One Anmeldungszeitraum.
struct Periode {
    art: Anmeldungszeitraum,
    von: NaiveDate,
    bis: NaiveDate,
    kennung: String,
}

impl Periode {
    fn lesen(s: &str) -> Result<Self, Error> {
        let falsch = || {
            validation(
                format!("{s} is no Anmeldungszeitraum (YYYY-MM, YYYY-Qn or YYYY)"),
                format!("{s} ist kein Anmeldungszeitraum (JJJJ-MM, JJJJ-Qn oder JJJJ)."),
            )
        };
        let (art, von, monate) = match s.split_once('-') {
            None => (
                Anmeldungszeitraum::Jahr,
                s.parse().ok().and_then(|j| NaiveDate::from_ymd_opt(j, 1, 1)),
                12,
            ),
            Some((j, q)) if q.starts_with('Q') => (
                Anmeldungszeitraum::Vierteljahr,
                match (j.parse().ok(), q[1..].parse::<u32>().ok()) {
                    (Some(j), Some(q @ 1..=4)) => NaiveDate::from_ymd_opt(j, q * 3 - 2, 1),
                    _ => None,
                },
                3,
            ),
            Some(_) => (Anmeldungszeitraum::Monat, monat_parse(s).ok(), 1),
        };
        let von = von.ok_or_else(falsch)?;
        Ok(Self {
            art,
            von,
            bis: (von + Months::new(monate)).pred_opt().ok_or_else(falsch)?,
            kennung: s.into(),
        })
    }
    fn monate(&self) -> Vec<NaiveDate> {
        (0..)
            .map(|i| self.von + Months::new(i))
            .take_while(|m| *m <= self.bis)
            .collect()
    }
    /// The period of this kind that contains a month.
    fn von_monat(art: Anmeldungszeitraum, m: NaiveDate) -> String {
        match art {
            Anmeldungszeitraum::Monat => m.format("%Y-%m").to_string(),
            Anmeldungszeitraum::Vierteljahr => format!("{}-Q{}", m.year(), m.month0() / 3 + 1),
            Anmeldungszeitraum::Jahr => m.year().to_string(),
        }
    }
}

/// The Formulardefinition of the form year: its fields in the order of the form, the code of the
/// Anmeldungszeitraum, the Kennzahlen left empty.
#[derive(Deserialize)]
struct Eintrag {
    schluessel: String,
    typ: String,
    #[serde(default)]
    zeile: Option<u32>,
    #[serde(default)]
    bezeichnung: Option<String>,
    #[serde(default)]
    grund: Option<String>,
    #[serde(default)]
    monat: Option<String>,
    #[serde(default)]
    vierteljahr: Option<String>,
    #[serde(default)]
    jahr: Option<String>,
}

struct Formular {
    gueltig_ab: NaiveDate,
    eintraege: Vec<Eintrag>,
}

impl Formular {
    fn felder(&self) -> impl Iterator<Item = &Eintrag> {
        self.eintraege.iter().filter(|e| e.typ == "feld")
    }
    fn code(&self, p: &Periode) -> String {
        let z = self.eintraege.iter().find(|e| e.typ == "zeitraum");
        let muster = z.and_then(|z| match p.art {
            Anmeldungszeitraum::Monat => z.monat.clone(),
            Anmeldungszeitraum::Vierteljahr => z.vierteljahr.clone(),
            Anmeldungszeitraum::Jahr => z.jahr.clone(),
        });
        muster
            .unwrap_or_default()
            .replace("{mm}", &format!("{:02}", p.von.month()))
            .replace("{q}", &(p.von.month0() / 3 + 1).to_string())
    }
}

async fn formular(ctx: &mut Ctx, tag: NaiveDate) -> Result<Formular, Error> {
    let v = regeln::version(ctx, "formulardefinition", FORMULAR, tag)
        .await
        .map_err(|_| {
            validation(
                format!("no Formulardefinition of the Lohnsteuer-Anmeldung is loaded for {tag}"),
                format!("Für den {tag} ist keine Formulardefinition der Lohnsteuer-Anmeldung geladen."),
            )
            .next("The form of that year is not in the Regelwerk yet; file this Anmeldung in Mein ELSTER directly.")
            .next_de("Regelwerk aktualisieren oder diese Anmeldung direkt in Mein ELSTER abgeben")
        })?;
    Ok(Formular {
        gueltig_ab: v.gueltig_ab,
        eintraege: v.eintraege()?,
    })
}

/// One Abrechnung behind a Kennzahl.
#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AnmeldungHerkunft")]
pub struct Herkunft {
    #[serde(rename = "month")]
    pub monat: String,
    pub personalnummer: u32,
    #[serde(rename = "amount")]
    pub betrag: Decimal,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AnmeldungKennzahl")]
pub struct Kennzahl {
    pub kz: String,
    /// The line and the official wording of the form.
    pub zeile: Option<u32>,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub wert: Decimal,
    /// The Abrechnungen behind it (the persons for Kennzahl 86).
    pub abrechnungen: Vec<Herkunft>,
}

/// Everything known about one Lohnsteuer-Anmeldung now.
struct Stand {
    meldung: String,
    p: Periode,
    betrieb: Uuid,
    def: Formular,
    kennzahlen: Vec<Kennzahl>,
    steuernummer: Option<String>,
    finanzamt: Option<String>,
    stand: Value,
    hash: Vec<u8>,
    f: Fakten,
    journal_stimmt: bool,
    frist: Option<Frist>,
    zahl: Kz86,
    notes: Vec<crate::lohnsteuer::Note>,
}

/// Kennzahl 86 of a period from the persons with wages settled in each month (months without
/// wages left out): determined while every such month counts the same persons; otherwise the
/// number of distinct persons is a proposal the person confirms or corrects once before the
/// Freigabe (owner decision 2026-11-24, kb d5231bb: the form names no reference day or period).
#[derive(Debug, PartialEq)]
pub enum Zahl {
    Bestimmt(u32),
    Vorschlag(u32),
}

pub fn zahl_der_arbeitnehmer(monate: &[BTreeSet<u32>]) -> Zahl {
    let alle: BTreeSet<u32> = monate.iter().flatten().copied().collect();
    if monate.windows(2).all(|w| w[0] == w[1]) {
        Zahl::Bestimmt(alle.len() as u32)
    } else {
        Zahl::Vorschlag(alle.len() as u32)
    }
}

struct Kz86 {
    anzahl: u32,
    rueckfrage: Option<Rueckfrage>,
}

/// The Rückfrage on Kennzahl 86 of a period whose staff changed.
#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaRueckfrageKz86")]
pub struct Rueckfrage {
    /// The number of distinct persons with wages settled in the period.
    #[serde(rename = "proposal")]
    pub vorschlag: u32,
    /// The number the person confirmed, while it answers this proposal.
    pub bestaetigt: Option<u32>,
    /// The three possible counts the person chooses from (the form names no reference day): the
    /// Arbeitnehmer at the end of the period, everyone employed in it, everyone paid in it.
    #[serde(rename = "at_end")]
    pub am_ende: u32,
    pub beschaeftigt: u32,
    pub mit_lohn: u32,
}

impl Stand {
    fn werte(&self) -> &Value {
        &self.stand["werte"]
    }
    fn zustand(&self) -> &'static str {
        if self.f.bereits_uebermittelt() {
            "uebermittelt"
        } else if self.f.gueltige(&self.hash).is_some() {
            "freigegeben"
        } else if !self.f.gesendet.is_empty() {
            "berichtigung_noetig"
        } else {
            "entwurf"
        }
    }
    /// Kennzahl 83 as transmitted, or as computed before the Übermittlung.
    fn betrag(&self) -> Decimal {
        let w = match self.f.gesendet.last() {
            Some(g) if self.f.bereits_uebermittelt() => &g.stand["werte"],
            _ => self.werte(),
        };
        w["83"].as_str().and_then(|x| x.parse().ok()).unwrap_or_default()
    }
}

fn betrag_text(d: Decimal) -> String {
    let mut d = d.round_dp(2);
    d.rescale(2);
    d.to_string()
}

async fn einstellungen(ctx: &mut Ctx, betrieb: Uuid, tag: NaiveDate) -> Result<Option<Einstellungen>, Error> {
    let e: Option<Value> = sqlx::query_scalar(
        "select daten from lohn_einstellung where betrieb_id = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
    )
    .bind(betrieb)
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    Ok(e.and_then(|e| serde_json::from_value(e).ok()))
}

fn meldung_name(p: &Periode, betrieb: Uuid) -> String {
    format!("lsta-{}-{betrieb}", p.kennung)
}

async fn stand(ctx: &mut Ctx, betrieb_id: Option<Uuid>, zeitraum: &str) -> Result<Stand, Error> {
    let b = betrieb(ctx, betrieb_id).await?;
    let p = Periode::lesen(zeitraum)?;
    let e = einstellungen(ctx, b, p.bis).await?;
    match e.as_ref().and_then(|e| e.anmeldungszeitraum) {
        None => {
            return Err(Error::new(
                Code::Validation,
                "The Lohnsteuer-Anmeldungszeitraum of the Betrieb is not set; it decides which months one Anmeldung covers.",
            )
            .de("Der Lohnsteuer-Anmeldungszeitraum des Betriebs ist nicht gesetzt; er entscheidet, welche Monate eine Anmeldung umfasst.")
            .next("Confirm the Anmeldungszeitraum (monat, vierteljahr or jahr) with payroll.set_settings.")
            .next_de("Anmeldungszeitraum bestätigen (Monat, Vierteljahr oder Jahr)"));
        }
        Some(a) if a != p.art => {
            let soll = Periode::von_monat(a, p.von);
            return Err(validation(
                format!("the Anmeldungszeitraum of the Betrieb is {a:?}; the Anmeldung for this period is {soll}"),
                format!(
                    "Der Anmeldungszeitraum des Betriebs ist {a:?}; die Anmeldung für diesen Zeitraum heißt {soll}."
                ),
            )
            .next(format!("Read the Anmeldung {soll}."))
            .next_de(format!("Anmeldung {soll} ansehen")));
        }
        Some(_) => {}
    }
    let def = formular(ctx, p.von).await?;
    // The settled runs of every month of the period.
    let mut laeufe = vec![];
    for m in p.monate() {
        let monat = m.format("%Y-%m").to_string();
        match aktiver_lauf(ctx, b, m).await? {
            Some((_, ergebnis, buchungen)) => laeufe.push((monat, ergebnis, buchungen)),
            // A month in which nobody was employed has no wages and adds nothing (owner decision
            // 2026-11-24); it does not count as a change of the Arbeitnehmer below.
            None if crate::befehle::niemand_beschaeftigt(ctx, b, &monat).await => {}
            None => {
                return Err(Error::new(Code::NotFound, format!("{monat} has no settled run"))
                    .de(format!("{} ist nicht abgerechnet.", Sprache::De.monat(m)))
                    .next("Settle the month first (payroll_run.finalize).")
                    .next_de("Zuerst den Monat abrechnen"));
            }
        }
    }
    let personen = |l: &Value| -> BTreeSet<u32> {
        l["abrechnungen"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["nr"].as_u64().map(|n| n as u32))
            .collect()
    };
    let meldung = meldung_name(&p, b);
    // The notes of its Abrechnungen, once each (a Lohnsteuer computed under a transition rule).
    let mut notes: Vec<crate::lohnsteuer::Note> = vec![];
    for n in laeufe
        .iter()
        .flat_map(|l| l.1["abrechnungen"].as_array().cloned().unwrap_or_default())
        .filter_map(|a| serde_json::from_value::<Vec<crate::lohnsteuer::Note>>(a["notes"].clone()).ok())
        .flatten()
    {
        if !notes.contains(&n) {
            notes.push(n);
        }
    }
    let zahl = match zahl_der_arbeitnehmer(&laeufe.iter().map(|l| personen(&l.1)).collect::<Vec<_>>()) {
        Zahl::Bestimmt(n) => Kz86 {
            anzahl: n,
            rueckfrage: None,
        },
        Zahl::Vorschlag(v) => {
            let bestaetigt: Option<i32> = sqlx::query_scalar(
                "select anzahl from lsta_zahl_arbeitnehmer where meldung = $1 and vorschlag = $2
                  order by nr desc limit 1",
            )
            .bind(&meldung)
            .bind(v as i32)
            .fetch_optional(ctx.db())
            .await?;
            let letzter = p.monate().last().map(|m| m.format("%Y-%m").to_string());
            let am_ende = laeufe
                .iter()
                .find(|l| Some(&l.0) == letzter.as_ref())
                .map_or(0, |l| personen(&l.1).len() as u32);
            let mit_lohn = laeufe
                .iter()
                .flat_map(|l| l.1["abrechnungen"].as_array().cloned().unwrap_or_default())
                .filter(|a| {
                    a["brutto"]
                        .as_str()
                        .and_then(|x| x.parse::<Decimal>().ok())
                        .unwrap_or_default()
                        > Decimal::ZERO
                })
                .filter_map(|a| a["nr"].as_u64())
                .collect::<BTreeSet<_>>()
                .len() as u32;
            Kz86 {
                anzahl: bestaetigt.map_or(v, |n| n as u32),
                rueckfrage: Some(Rueckfrage {
                    vorschlag: v,
                    bestaetigt: bestaetigt.map(|n| n as u32),
                    am_ende,
                    beschaeftigt: v,
                    mit_lohn,
                }),
            }
        }
    };
    // Every Kennzahl the product fills, zero without wages (a Meldung with zeros, #133).
    let mut summen: BTreeMap<String, Decimal> = def
        .felder()
        .filter(|f| f.schluessel != "10")
        .map(|f| (f.schluessel.clone(), Decimal::ZERO))
        .collect();
    for (_, l, _) in &laeufe {
        let kz: Vec<(String, Decimal)> = serde_json::from_value(l["lohnsteuer_anmeldung"].clone()).map_err(internal)?;
        for (k, w) in kz {
            *summen.entry(k).or_default() += w;
        }
    }
    summen.insert("86".into(), Decimal::from(zahl.anzahl));
    let herkunft = |feld: &str, konfession: Option<&str>| -> Vec<Herkunft> {
        laeufe
            .iter()
            .flat_map(|(monat, l, _)| {
                l["abrechnungen"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|a| konfession.is_none_or(|k| a["konfession"] == k))
                    .map(|a| Herkunft {
                        monat: monat.clone(),
                        personalnummer: a["nr"].as_u64().unwrap_or(0) as u32,
                        betrag: a[feld].as_str().and_then(|x| x.parse().ok()).unwrap_or_default(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    let kennzahlen: Vec<Kennzahl> = def
        .felder()
        .filter_map(|f| {
            let wert = *summen.get(&f.schluessel)?;
            let abrechnungen = match f.schluessel.as_str() {
                "42" | "48" => herkunft("lohnsteuer", None),
                "49" => herkunft("solidaritaetszuschlag", None),
                "61" => herkunft("kirchensteuer", Some("ev")),
                "62" => herkunft("kirchensteuer", Some("rk")),
                // Every person with wages settled in the period, at the last month with wages.
                "86" => {
                    let mut letzte: BTreeMap<u32, String> = BTreeMap::new();
                    for (monat, l, _) in &laeufe {
                        for nr in personen(l) {
                            letzte.insert(nr, monat.clone());
                        }
                    }
                    letzte
                        .into_iter()
                        .map(|(nr, monat)| Herkunft {
                            monat,
                            personalnummer: nr,
                            betrag: Decimal::ONE,
                        })
                        .collect()
                }
                _ => vec![],
            };
            Some(Kennzahl {
                kz: f.schluessel.clone(),
                zeile: f.zeile,
                bezeichnung: f.bezeichnung.clone().unwrap_or_default(),
                wert,
                abrechnungen,
            })
        })
        .collect();
    let mut werte: BTreeMap<String, String> = kennzahlen
        .iter()
        .map(|k| {
            let w = if k.kz == "86" {
                k.wert.normalize().to_string()
            } else {
                betrag_text(k.wert)
            };
            (k.kz.clone(), w)
        })
        .collect();
    let gesendet = angaben::gesendet(ctx, &meldung).await?;
    let version = angaben::version(&gesendet, &json!(werte));
    // A Berichtigung sends every value again with Kennzahl 10 (kb, Hinweis 13).
    if version > 1 {
        werte.insert("10".into(), "1".into());
    }
    // The Steuernummer of the lohnsteuerliche Betriebsstätte, by default the Mandant's.
    let mandant: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_optional(ctx.db())
        .await?
        .flatten();
    let leer = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let steuernummer = leer(e.as_ref().and_then(|e| e.lohnsteuer_steuernummer.clone())).or(leer(mandant));
    let finanzamt = leer(e.as_ref().and_then(|e| e.lohnsteuer_finanzamt.clone()));
    // One Anmeldung goes to one Finanzamt: a change of the Betriebsstätte inside the period would
    // merge two into one (domain review answer 2026-11-24, kb lsta "Folgen für die Software").
    let im_zeitraum: Vec<Value> = sqlx::query_scalar(
        "select daten from lohn_einstellung where betrieb_id = $1 and gueltig_ab > $2 and gueltig_ab <= $3",
    )
    .bind(b)
    .bind(p.von)
    .bind(p.bis)
    .fetch_all(ctx.db())
    .await?;
    let am_beginn = einstellungen(ctx, b, p.von).await?;
    let stelle = |e: &Einstellungen| {
        (
            leer(e.lohnsteuer_finanzamt.clone()),
            leer(e.lohnsteuer_steuernummer.clone()),
        )
    };
    let stellen: BTreeSet<_> = im_zeitraum
        .iter()
        .filter_map(|v| serde_json::from_value::<Einstellungen>(v.clone()).ok())
        .chain(am_beginn)
        .map(|e| stelle(&e))
        .collect();
    if stellen.len() > 1 {
        return Err(validation(
            "Finanzamt or Steuernummer of the Betriebsstätte change within this period; one Anmeldung goes to exactly one Finanzamt",
            "Finanzamt oder Steuernummer der Betriebsstätte wechseln in diesem Zeitraum; eine Anmeldung geht an genau ein Finanzamt.",
        )
        .next("Let the new Finanzamt and Steuernummer apply from the start of an Anmeldungszeitraum.")
        .next_de("Neues Finanzamt und Steuernummer ab Beginn eines Anmeldungszeitraums eintragen"));
    }
    let stand = json!({
        "v": 1,
        "meldungsart": MELDUNGSART,
        "formular": { "kennung": FORMULAR, "gueltig_ab": def.gueltig_ab },
        "steuernummer": steuernummer,
        "betrieb": b,
        "zeitraum": p.kennung,
        "version": version,
        "werte": werte,
    });
    let hash = decuma_meldung::hash(&stand);
    let f = Fakten::laden(ctx, &meldung, gesendet, version, &hash).await?;
    // The Gesamtbetrag against what the runs posted to the liability Konto of the Lohnsteuer.
    let w = crate::befehle::werte(ctx, p.bis).await?;
    let buchungen: Vec<Uuid> = laeufe.iter().flat_map(|l| l.2.clone()).collect();
    let gebucht: Option<Decimal> = if buchungen.is_empty() {
        None
    } else {
        let plan = journal::plan(ctx, b, p.bis, false).await?;
        let konto = konten(&w, &plan, &[Funktion::VerbindlichkeitenLohnsteuer])?.remove(0).1;
        sqlx::query_scalar(
            "select sum(betrag) from buchungszeile where buchung_id = any($1) and konto = $2 and seite = 'haben'",
        )
        .bind(&buchungen)
        .bind(&konto)
        .fetch_one(ctx.db())
        .await?
    };
    let gesamt = summen.get("83").copied().unwrap_or_default();
    let land = e.and_then(|e| serde_json::from_value(Value::String(e.land)).ok());
    let frist = fristen::frist_mit_land(ctx, MELDUNGSART, fristen::Zeitraum { von: p.von, bis: p.bis }, land)
        .await
        .ok();
    Ok(Stand {
        meldung,
        p,
        betrieb: b,
        def,
        kennzahlen,
        steuernummer,
        finanzamt,
        stand,
        hash,
        f,
        journal_stimmt: gebucht.unwrap_or_default() == gesamt,
        frist,
        zahl,
        notes,
    })
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaSchritt")]
pub struct Schritt {
    pub code: String,
    pub text: String,
}

fn schritt(code: &str, sp: Sprache, en: impl Into<String>, de: impl Into<String>) -> Schritt {
    Schritt {
        code: code.into(),
        text: tx(sp, en, de),
    }
}

/// The one thing that keeps the Freigabe from being given, or none.
fn fehlt(s: &Stand, sp: Sprache) -> Option<(Schritt, Error)> {
    if s.f.bereits_uebermittelt() {
        return Some((
            schritt(
                "bereits_uebermittelt",
                sp,
                "Already transmitted.",
                "Bereits übermittelt.",
            ),
            conflict(
                "this Anmeldung is already transmitted; only a Berichtigung follows",
                "Diese Anmeldung ist schon übermittelt; es folgt nur eine Berichtigung.",
                "A Berichtigung follows when a Lohnlauf of the period is corrected.",
                "Eine Berichtigung folgt, wenn ein Lohnlauf des Zeitraums korrigiert wird",
            ),
        ));
    }
    if let Some(r) = s.zahl.rueckfrage.as_ref().filter(|r| r.bestaetigt.is_none()) {
        let (en, de) = (
            format!(
                "The Arbeitnehmer changed within the period: confirm or correct the number of Arbeitnehmer (proposal: {}).",
                r.vorschlag
            ),
            format!(
                "Die Arbeitnehmer haben im Zeitraum gewechselt: Zahl der Arbeitnehmer bestätigen oder korrigieren (Vorschlag: {}).",
                r.vorschlag
            ),
        );
        return Some((
            schritt("zahl_arbeitnehmer_bestaetigen", sp, en.clone(), de.clone()),
            conflict(
                en,
                de,
                "Confirm it with lohnsteuer_anmeldung.confirm_employee_count.",
                "Zahl der Arbeitnehmer bestätigen",
            ),
        ));
    }
    if s.steuernummer.is_none() {
        return Some((
            schritt(
                "steuernummer_fehlt",
                sp,
                "Enter the Steuernummer.",
                "Steuernummer eintragen",
            ),
            conflict(
                "the Mandant has no Steuernummer; an Anmeldung cannot be released without it",
                "Die Steuernummer fehlt; ohne sie gibt es keine Freigabe.",
                "Enter the Steuernummer in Konto > Unternehmen.",
                "Steuernummer in Konto > Unternehmen eintragen",
            ),
        ));
    }
    if !s.journal_stimmt {
        return Some((
            schritt(
                "journal_weicht_ab",
                sp,
                "The Gesamtbetrag differs from the Lohnsteuer posted in the Journal.",
                "Der Gesamtbetrag weicht von der im Journal gebuchten Lohnsteuer ab.",
            ),
            conflict(
                "the Gesamtbetrag (Kennzahl 83) differs from what the runs posted to the liability Konto of the Lohnsteuer",
                "Der Gesamtbetrag (Kennzahl 83) weicht von dem ab, was die Lohnläufe auf das Verbindlichkeitskonto der Lohnsteuer gebucht haben.",
                "Correct the run of the month (payroll_run.correct) and settle it again.",
                "Lauf korrigieren",
            ),
        ));
    }
    None
}

fn naechster_schritt(s: &Stand, sp: Sprache) -> Schritt {
    match s.zustand() {
        "uebermittelt" => {
            let b = s.betrag();
            match s.frist.as_ref().and_then(|f| f.zahlung_bis) {
                Some(tag) if b > Decimal::ZERO => schritt(
                    "zahlen",
                    sp,
                    format!("Pay {} to the Finanzamt by {tag}.", eur(b, sp)),
                    format!("{} bis {} an das Finanzamt zahlen.", eur(b, sp), tag.format("%d.%m.%Y")),
                ),
                _ => schritt("keiner", sp, "Nothing to pay.", "Nichts zu zahlen."),
            }
        }
        "freigegeben" => schritt(
            "uebermitteln",
            sp,
            "Open the input sheet and enter the values in Mein ELSTER.",
            "Eingabeblatt öffnen und die Werte in Mein ELSTER eintragen",
        ),
        z => fehlt(s, sp).map(|x| x.0).unwrap_or_else(|| {
            if z == "berichtigung_noetig" {
                schritt(
                    "berichtigung",
                    sp,
                    "A value changed after the Übermittlung: check and release the Berichtigung.",
                    "Ein Wert hat sich nach der Übermittlung geändert: Berichtigung prüfen und freigeben",
                )
            } else {
                schritt(
                    "freigeben",
                    sp,
                    "Check the values and release.",
                    "Werte prüfen und freigeben",
                )
            }
        }),
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaFreigabe")]
pub struct FreigabeInfo {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub version: i32,
    pub hash: String,
    /// gueltig, verbraucht, verfallen.
    #[serde(rename = "state")]
    pub zustand: String,
    pub am: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaAbweichung")]
pub struct Abweichung {
    pub kennzahl: String,
    #[serde(rename = "transmitted")]
    pub uebermittelt: Option<String>,
    pub berechnet: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaVersion")]
pub struct Gesendet {
    pub version: i32,
    /// von_hand or extern.
    pub weg: String,
    pub transferticket: Option<String>,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaNichtUnterstuetzt")]
pub struct NichtUnterstuetzt {
    pub kennzahl: String,
    #[serde(rename = "reason")]
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Anmeldung")]
pub struct Anmeldung {
    pub meldung: String,
    /// The Anmeldungszeitraum: `YYYY-MM`, `YYYY-Qn` or `YYYY`.
    #[serde(rename = "period")]
    pub zeitraum: String,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// 1, then one more per Berichtigung.
    pub version: i32,
    /// entwurf, freigegeben, uebermittelt, berichtigung_noetig.
    #[serde(rename = "state")]
    pub zustand: String,
    pub kennzahlen: Vec<Kennzahl>,
    // Internal: https://decuma.de/en/docs/developers/architecture#meldungsstand-format-version-1
    /// The Meldungsstand the Freigabe binds.
    pub stand: Value,
    pub stand_hash: String,
    /// Last day for filing and payment (Fristen engine); none where no Fristen rule data cover it.
    pub frist: Option<NaiveDate>,
    #[serde(rename = "payment_until")]
    pub zahlung_bis: Option<NaiveDate>,
    /// Gesamtbetrag against what the runs posted to the liability Konto of the Lohnsteuer; a
    /// difference blocks the Freigabe.
    pub journal_stimmt: bool,
    /// Kennzahl 86 of a period whose staff changed: the proposal and the confirmed number.
    pub rueckfrage_zahl_arbeitnehmer: Option<Rueckfrage>,
    #[serde(rename = "release")]
    pub freigabe: Option<FreigabeInfo>,
    /// What keeps the Freigabe, or none.
    #[serde(rename = "release_missing", alias = "freigabe_fehlt")]
    pub freigabe_fehlt: Option<Schritt>,
    /// After an Übermittlung: the Kennzahlen whose computed value differs from the transmitted one.
    #[serde(rename = "deviations")]
    pub abweichungen: Vec<Abweichung>,
    #[serde(rename = "transmitted")]
    pub uebermittelt: Vec<Gesendet>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
    /// The Kennzahlen of the form this product leaves empty.
    pub nicht_unterstuetzt: Vec<NichtUnterstuetzt>,
    /// Notes of the Abrechnungen behind it, once each: a Lohnsteuer computed under a transition
    /// rule, to be corrected under § 41c EStG.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<crate::lohnsteuer::Note>,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "lohnsteuer_anmeldung.get";
    const DESCRIPTION: &'static str = "The Lohnsteuer-Anmeldung of an Anmeldungszeitraum (month, quarter or year) as a Meldung: the Kennzahlen from the settled Abrechnungen of its months, each with the Abrechnungen behind it, the Meldungsstand and its hash, the Frist, the check against the Journal, the Freigabe, and after the Übermittlung the difference to the transmitted values and the amount to pay.";
    const KIND: Kind = Kind::Query;
    type Payload = ZeitraumPayload;
    type Output = Anmeldung;
    async fn handle(p: ZeitraumPayload, ctx: &mut Ctx) -> Result<Anmeldung, Error> {
        let sp = ctx.sprache;
        let s = stand(ctx, p.betrieb_id, &p.zeitraum).await?;
        let abweichungen = match s.f.gesendet.last() {
            Some(g) if !s.f.bereits_uebermittelt() => angaben::abweichungen(&g.stand["werte"], s.werte())
                .into_iter()
                .filter(|(k, _, _)| k != "10")
                .map(|(kennzahl, uebermittelt, berechnet)| Abweichung {
                    kennzahl,
                    uebermittelt,
                    berechnet,
                })
                .collect(),
            _ => vec![],
        };
        Ok(Anmeldung {
            meldung: s.meldung.clone(),
            zeitraum: s.p.kennung.clone(),
            von: s.p.von,
            bis: s.p.bis,
            version: s.f.version,
            zustand: s.zustand().into(),
            kennzahlen: s.kennzahlen.clone(),
            stand: s.stand.clone(),
            stand_hash: hex::encode(&s.hash),
            frist: s.frist.as_ref().map(|f| f.abgabe_bis),
            zahlung_bis: s.frist.as_ref().and_then(|f| f.zahlung_bis),
            journal_stimmt: s.journal_stimmt,
            rueckfrage_zahl_arbeitnehmer: s.zahl.rueckfrage.clone(),
            freigabe: s.f.freigabe.as_ref().map(|x| FreigabeInfo {
                freigabe_id: x.id,
                version: x.version,
                hash: hex::encode(&x.hash),
                zustand: s.f.freigabe_zustand(&s.hash).unwrap_or_default().into(),
                am: x.am,
            }),
            freigabe_fehlt: fehlt(&s, sp).map(|x| x.0),
            abweichungen,
            uebermittelt: s
                .f
                .gesendet
                .iter()
                .map(|g| Gesendet {
                    version: g.version,
                    weg: g.weg.clone(),
                    transferticket: g.transferticket.clone(),
                    uebermittelt_am: g.uebermittelt_am,
                })
                .collect(),
            naechster_schritt: naechster_schritt(&s, sp),
            nicht_unterstuetzt: s
                .def
                .eintraege
                .iter()
                .filter(|e| e.typ == "nicht_unterstuetzt")
                .map(|e| NichtUnterstuetzt {
                    kennzahl: e.schluessel.clone(),
                    grund: e.grund.clone().unwrap_or_default(),
                })
                .collect(),
            notes: s.notes.clone(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LstaZahlPayload")]
pub struct ZahlPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "period")]
    pub zeitraum: String,
    /// The number of Arbeitnehmer of the period as the person confirms or corrects it.
    #[serde(rename = "count")]
    pub anzahl: u32,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaZahlBestaetigt")]
pub struct ZahlBestaetigt {
    pub meldung: String,
    #[serde(rename = "proposal")]
    pub vorschlag: u32,
    #[serde(rename = "count")]
    pub anzahl: u32,
}

pub struct ZahlBestaetigen;

impl Command for ZahlBestaetigen {
    const NAME: &'static str = "lohnsteuer_anmeldung.confirm_employee_count";
    const DESCRIPTION: &'static str = "Answers the question on Kennzahl 86 of an Anmeldungszeitraum whose staff changed: confirms the proposal or corrects it. The number becomes part of the Meldungsstand; a later change of the settled persons asks again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZahlPayload;
    type Output = ZahlBestaetigt;
    async fn handle(p: ZahlPayload, ctx: &mut Ctx) -> Result<ZahlBestaetigt, Error> {
        let s = stand(ctx, p.betrieb_id, &p.zeitraum).await?;
        let Some(r) = s.zahl.rueckfrage else {
            return Err(validation(
                "the number of Arbeitnehmer of this period follows from the Abrechnungen; there is nothing to confirm",
                "Die Zahl der Arbeitnehmer dieses Zeitraums ergibt sich aus den Abrechnungen; es gibt nichts zu bestätigen.",
            ));
        };
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        // A change would let a valid Freigabe lapse: only a person who may give one makes it.
        if s.f.gueltige(&s.hash).is_some() && !decuma_mandant::richtlinie::darf_freigeben(ctx).await? {
            return Err(Error::new(
                Code::NeedsHuman,
                "the Anmeldung is released; only a person who may give the Freigabe changes the number of Arbeitnehmer",
            )
            .de("Die Anmeldung ist freigegeben; die Zahl der Arbeitnehmer ändert nur, wer freigeben darf.")
            .next("Ask the person who released it.")
            .next_de("Die Person fragen, die freigegeben hat"));
        }
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into lsta_zahl_arbeitnehmer (mandant_id, id, meldung, vorschlag, anzahl, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(&s.meldung)
        .bind(r.vorschlag as i32)
        .bind(p.anzahl as i32)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(ZahlBestaetigt {
            meldung: s.meldung,
            vorschlag: r.vorschlag,
            anzahl: p.anzahl,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LstaFreigebenPayload")]
pub struct FreigebenPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "period")]
    pub zeitraum: String,
    /// `stand_hash` of the Anmeldung the person saw.
    pub hash: String,
    /// "Ich habe die Werte geprüft".
    #[serde(rename = "checked")]
    pub geprueft: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaFreigegeben")]
pub struct Freigegeben {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub version: i32,
    pub hash: String,
}

pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "lohnsteuer_anmeldung.release";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str = "Gives the Freigabe for exactly the values of the Lohnsteuer-Anmeldung the person saw (its hash): a human of the Mandant only, for one Übermittlung. A correction of a Lohnlauf that changes a value lets it lapse.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = FreigebenPayload;
    type Output = Freigegeben;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<Freigegeben, Error> {
        let s = stand(ctx, p.betrieb_id, &p.zeitraum).await?;
        if let Some((_, e)) = fehlt(&s, ctx.sprache) {
            return Err(e);
        }
        if p.hash != hex::encode(&s.hash) {
            return Err(angaben::hash_geaendert());
        }
        if !p.geprueft {
            return Err(validation(
                "confirm that you checked the values (geprueft: true)",
                "Bestätige, dass du die Werte geprüft hast.",
            ));
        }
        let id = angaben::freigabe_speichern(
            ctx,
            angaben::NeueFreigabe {
                meldung: &s.meldung,
                version: s.f.version,
                hash: &s.hash,
                stand: &s.stand,
                werte: serde_json::to_value(&s.kennzahlen).map_err(internal)?,
                formular: FORMULAR,
                formular_ab: s.def.gueltig_ab,
                stammdaten: json!({ "betrieb_id": s.betrieb, "anmeldungszeitraum": s.p.art, "finanzamt": s.finanzamt }),
            },
        )
        .await?;
        // A Berichtigung has no Frist of its own (as for the Voranmeldung).
        if let Some(f) = &s.frist
            && s.f.gesendet.is_empty()
            && f.lage != Lage::Offen
        {
            let folge = f.folge.clone().unwrap_or_default();
            ctx.warn("frist_expired", &folge, &folge);
        }
        Ok(Freigegeben {
            freigabe_id: id,
            meldung: s.meldung,
            version: s.f.version,
            hash: p.hash,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaBlattzeile")]
pub struct Blattzeile {
    pub zeile: Option<u32>,
    pub kennzahl: Option<String>,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub wert: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct LstaEingabeblatt {
    pub meldung: String,
    pub version: i32,
    pub hash: String,
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    /// A value changed since the Freigabe: the sheet is outdated.
    #[serde(rename = "outdated")]
    pub veraltet: bool,
    /// Head of the form (Steuernummer, Anmeldungszeitraum), then the Kennzahlen in its order.
    #[serde(rename = "rows")]
    pub zeilen: Vec<Blattzeile>,
}

/// The input sheet of a Freigabe: the values it released, in the order of the form.
fn blatt(s: &Stand, f: &angaben::Freigabe) -> LstaEingabeblatt {
    let w = &f.stand["werte"];
    let kopf = |bezeichnung: &str, wert: String| Blattzeile {
        zeile: None,
        kennzahl: None,
        bezeichnung: bezeichnung.into(),
        wert,
    };
    let mut zeilen: Vec<Blattzeile> = f.stammdaten["finanzamt"]
        .as_str()
        .map(|fa| kopf("Finanzamt", fa.into()))
        .into_iter()
        .collect();
    zeilen.extend([
        Blattzeile {
            zeile: None,
            kennzahl: None,
            bezeichnung: "Steuernummer".into(),
            wert: f.stand["steuernummer"].as_str().unwrap_or_default().into(),
        },
        Blattzeile {
            zeile: None,
            kennzahl: None,
            bezeichnung: "Anmeldungszeitraum".into(),
            wert: s.def.code(&s.p),
        },
    ]);
    zeilen.extend(s.def.felder().filter_map(|e| {
        Some(Blattzeile {
            zeile: e.zeile,
            kennzahl: Some(e.schluessel.clone()),
            bezeichnung: e.bezeichnung.clone().unwrap_or_default(),
            // As the form takes it: a decimal comma, like the Voranmeldung's sheet.
            wert: w[&e.schluessel].as_str()?.replace('.', ","),
        })
    }));
    LstaEingabeblatt {
        meldung: s.meldung.clone(),
        version: f.version,
        hash: hex::encode(&f.hash),
        freigabe_id: f.id,
        veraltet: f.hash != s.hash,
        zeilen,
    }
}

pub struct Eingabeblatt;

impl Command for Eingabeblatt {
    const NAME: &'static str = "lohnsteuer_anmeldung.input_sheet";
    const DESCRIPTION: &'static str = "The input sheet of the newest Freigabe of the Lohnsteuer-Anmeldung in the order of the form, to enter the values by hand in Mein ELSTER.";
    const KIND: Kind = Kind::Query;
    type Payload = ZeitraumPayload;
    type Output = LstaEingabeblatt;
    async fn handle(p: ZeitraumPayload, ctx: &mut Ctx) -> Result<LstaEingabeblatt, Error> {
        let s = stand(ctx, p.betrieb_id, &p.zeitraum).await?;
        let f = s.f.freigabe.as_ref().ok_or_else(angaben::nicht_freigegeben)?;
        Ok(blatt(&s, f))
    }
}

fn schon_uebermittelt() -> Error {
    conflict(
        "this version of the Anmeldung is already transmitted; only a Berichtigung follows",
        "Diese Version der Anmeldung ist schon übermittelt; es folgt nur eine Berichtigung.",
        "A Berichtigung follows when a Lohnlauf of the period is corrected.",
        "Eine Berichtigung folgt, wenn ein Lohnlauf des Zeitraums korrigiert wird",
    )
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaBegonnen")]
pub struct Begonnen {
    pub uebermittlung_id: Uuid,
    pub eingabeblatt: LstaEingabeblatt,
}

pub struct Uebermitteln;

impl Command for Uebermitteln {
    const NAME: &'static str = "lohnsteuer_anmeldung.transmit";
    const DESCRIPTION: &'static str = "Starts the Übermittlung of the Lohnsteuer-Anmeldung by hand in Mein ELSTER: returns the input sheet of the valid Freigabe; the Übermittlung waits for the Transferticket.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ZeitraumPayload;
    type Output = Begonnen;
    async fn handle(p: ZeitraumPayload, ctx: &mut Ctx) -> Result<Begonnen, Error> {
        let s = stand(ctx, p.betrieb_id, &p.zeitraum).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        let f = s.f.gueltige(&s.hash).ok_or_else(angaben::keine_gueltige)?;
        let b = blatt(&s, f);
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &s.meldung,
                meldungsart: MELDUNGSART,
                von: s.p.von,
                bis: s.p.bis,
                version: s.f.version,
                freigabe_id: Some(f.id),
                weg: "von_hand",
                hash: &s.hash,
                stand: &s.stand,
                stammdaten: &f.stammdaten,
                protokoll: Some(serde_json::to_value(&b).map_err(internal)?),
            },
        )
        .await?;
        Ok(Begonnen {
            uebermittlung_id: id,
            eingabeblatt: b,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LstaVermerkenPayload")]
pub struct VermerkenPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "period")]
    pub zeitraum: String,
    pub transferticket: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaVermerkt")]
pub struct Vermerkt {
    pub uebermittlung_id: Uuid,
    pub version: i32,
    pub transferticket: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    /// The amount to pay with its day.
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "lohnsteuer_anmeldung.mark_as_transmitted";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Records the Transferticket of the Lohnsteuer-Anmeldung typed into Mein ELSTER: the version is transmitted and its Freigabe used up. Refused when a value changed since the Freigabe.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        let s = stand(ctx, p.betrieb_id, &p.zeitraum).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        let f = s.f.freigabe.as_ref().ok_or_else(angaben::nicht_freigegeben)?;
        if s.f.gueltige(&s.hash).is_none() {
            return Err(angaben::verfallen());
        }
        let u = angaben::begonnene(ctx, f.id)
            .await?
            .ok_or_else(angaben::nicht_begonnen)?;
        let heute = ctx.heute();
        angaben::angenommen(ctx, u, &s.meldung, s.f.version, &ticket, heute).await?;
        let s = stand(ctx, p.betrieb_id, &p.zeitraum).await?;
        Ok(Vermerkt {
            uebermittlung_id: u,
            version: s.f.version,
            transferticket: ticket,
            uebermittelt_am: heute,
            naechster_schritt: naechster_schritt(&s, ctx.sprache),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LstaExternPayload")]
pub struct ExternPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "period")]
    pub zeitraum: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub transferticket: String,
    /// Kennzahl to value as transmitted (euro with cent; Kennzahl 86 a whole number).
    pub werte: BTreeMap<String, String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaExtern")]
pub struct Extern {
    pub meldung: String,
    pub version: i32,
    pub uebermittlung_id: Uuid,
    #[serde(rename = "deviations")]
    pub abweichungen: Vec<Abweichung>,
}

pub struct ExternErfassen;

impl Command for ExternErfassen {
    const NAME: &'static str = "lohnsteuer_anmeldung.record_external";
    const DESCRIPTION: &'static str = "Records a Lohnsteuer-Anmeldung filed outside the product (extern abgegeben): date, Transferticket and the transmitted Kennzahlen. The values are a record and never used as computed values; a difference returns the warning extern_weicht_ab.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ExternPayload;
    type Output = Extern;
    async fn handle(p: ExternPayload, ctx: &mut Ctx) -> Result<Extern, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        if p.uebermittelt_am > ctx.heute() {
            return Err(validation(
                format!("uebermittelt_am {} lies in the future", p.uebermittelt_am),
                format!(
                    "Das Übermittlungsdatum {} liegt in der Zukunft.",
                    p.uebermittelt_am.format("%d.%m.%Y")
                ),
            )
            .next("Enter the date of the transmission as the portal's confirmation shows it.")
            .next_de("Trag das Datum der Übermittlung ein, wie es die Bestätigung des Portals zeigt."));
        }
        let s = stand(ctx, p.betrieb_id, &p.zeitraum).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        let mut werte = BTreeMap::new();
        for (kz, wert) in &p.werte {
            if !s.def.felder().any(|f| &f.schluessel == kz) {
                return Err(validation(
                    format!("Kennzahl {kz} is not a field of the Lohnsteuer-Anmeldung this product fills"),
                    format!("Kennzahl {kz} ist kein Feld der Lohnsteuer-Anmeldung, das das Programm füllt."),
                ));
            }
            let b: Decimal = wert
                .trim()
                .parse()
                .ok()
                .filter(|b: &Decimal| {
                    if kz == "86" || kz == "10" {
                        b.fract().is_zero()
                    } else {
                        b.scale() <= 2
                    }
                })
                .ok_or_else(|| {
                    validation(
                        format!("Kennzahl {kz}: {wert} is not a value of this field"),
                        format!("Kennzahl {kz}: {wert} passt nicht."),
                    )
                })?;
            let roh = if kz == "86" || kz == "10" {
                b.normalize().to_string()
            } else {
                betrag_text(b)
            };
            werte.insert(kz.clone(), roh);
        }
        let mut stand_ext = s.stand.clone();
        stand_ext["werte"] = json!(werte);
        let h = decuma_meldung::hash(&stand_ext);
        let stammdaten = json!({ "betrieb_id": s.betrieb, "anmeldungszeitraum": s.p.art });
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &s.meldung,
                meldungsart: MELDUNGSART,
                von: s.p.von,
                bis: s.p.bis,
                version: s.f.version,
                freigabe_id: None,
                weg: "extern",
                hash: &h,
                stand: &stand_ext,
                stammdaten: &stammdaten,
                protokoll: None,
            },
        )
        .await?;
        angaben::angenommen(ctx, id, &s.meldung, s.f.version, &ticket, p.uebermittelt_am).await?;
        let abweichungen: Vec<Abweichung> = angaben::abweichungen(&stand_ext["werte"], s.werte())
            .into_iter()
            .map(|(kennzahl, uebermittelt, berechnet)| Abweichung {
                kennzahl,
                uebermittelt,
                berechnet,
            })
            .collect();
        if !abweichungen.is_empty() {
            let kz = abweichungen
                .iter()
                .map(|a| format!("Kennzahl {}", a.kennzahl))
                .collect::<Vec<_>>()
                .join(", ");
            ctx.warn(
                "external_differs",
                &format!("The transmitted values differ from the Abrechnungen in {kz}; check whether a Berichtigung is due."),
                &format!("Die übermittelten Werte weichen von den Abrechnungen ab: {kz}. Prüfe, ob eine Berichtigung nötig ist."),
            );
        }
        Ok(Extern {
            meldung: s.meldung,
            version: s.f.version,
            uebermittlung_id: id,
            abweichungen,
        })
    }
}

/// Whether the Lohnsteuer-Anmeldung covering a month of a Betrieb was transmitted.
pub(crate) async fn gemeldet(ctx: &mut Ctx, betrieb: Uuid, monat: NaiveDate) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
           where u.meldungsart = $1 and u.meldung like '%' || $2 and $3 between u.von and u.bis)",
    )
    .bind(MELDUNGSART)
    .bind(betrieb.to_string())
    .bind(monat)
    .fetch_one(ctx.db())
    .await?)
}

/// The Anmeldungszeiträume of a Betrieb that hold a settled run, oldest first.
async fn perioden(ctx: &mut Ctx, betrieb: Uuid) -> Result<Vec<String>, Error> {
    let monate: Vec<NaiveDate> = sqlx::query_scalar(
        "select distinct l.monat from lohnlauf l where l.betrieb_id = $1
           and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id) order by 1",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?;
    let mut out: Vec<String> = vec![];
    for m in monate {
        if let Some(art) = einstellungen(ctx, betrieb, monatsende(m))
            .await?
            .and_then(|e| e.anmeldungszeitraum)
        {
            let z = Periode::von_monat(art, m);
            if !out.contains(&z) {
                out.push(z);
            }
        }
    }
    Ok(out)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LstaListePayload")]
pub struct ListePayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaZeile")]
pub struct Line {
    pub meldung: Option<String>,
    #[serde(rename = "period")]
    pub zeitraum: String,
    /// entwurf, freigegeben, uebermittelt, berichtigung_noetig; `offen` while the Anmeldung
    /// cannot be computed (the next step says why).
    #[serde(rename = "state")]
    pub zustand: String,
    pub version: Option<i32>,
    /// Kennzahl 83 (as transmitted once transmitted).
    #[serde(rename = "amount")]
    pub betrag: Option<Decimal>,
    pub frist: Option<NaiveDate>,
    #[serde(rename = "payment_until")]
    pub zahlung_bis: Option<NaiveDate>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaListe")]
pub struct Liste {
    /// Newest period first.
    #[serde(rename = "rows")]
    pub zeilen: Vec<Line>,
}

pub struct ListeLesen;

impl Command for ListeLesen {
    const NAME: &'static str = "lohnsteuer_anmeldung.list";
    const DESCRIPTION: &'static str = "Every Lohnsteuer-Anmeldung of a Betrieb, one per Anmeldungszeitraum with a settled run, newest first: state, version, Kennzahl 83, Frist and the next step.";
    const KIND: Kind = Kind::Query;
    type Payload = ListePayload;
    type Output = Liste;
    async fn handle(p: ListePayload, ctx: &mut Ctx) -> Result<Liste, Error> {
        let sp = ctx.sprache;
        let b = betrieb(ctx, p.betrieb_id).await?;
        let mut zeilen = vec![];
        for z in perioden(ctx, b).await?.into_iter().rev() {
            zeilen.push(match stand(ctx, Some(b), &z).await {
                Ok(s) => Line {
                    meldung: Some(s.meldung.clone()),
                    zeitraum: z,
                    zustand: s.zustand().into(),
                    version: Some(s.f.version),
                    betrag: Some(s.betrag()),
                    frist: s.frist.as_ref().map(|f| f.abgabe_bis),
                    zahlung_bis: s.frist.as_ref().and_then(|f| f.zahlung_bis),
                    naechster_schritt: naechster_schritt(&s, sp),
                },
                Err(e) => Line {
                    meldung: None,
                    zeitraum: z,
                    zustand: "offen".into(),
                    version: None,
                    betrag: None,
                    frist: None,
                    zahlung_bis: None,
                    naechster_schritt: Schritt {
                        code: "offen".into(),
                        text: match sp {
                            Sprache::De => e.next_step_de.or(e.message_de).unwrap_or(e.message),
                            Sprache::En => e.next_step.unwrap_or(e.message),
                        },
                    },
                },
            });
        }
        Ok(Liste { zeilen })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perioden() {
        let q = Periode::lesen("2026-Q2").unwrap();
        assert_eq!(
            (q.von, q.bis, q.monate().len()),
            (
                NaiveDate::from_ymd_opt(2026, 4, 1).unwrap(),
                NaiveDate::from_ymd_opt(2026, 6, 30).unwrap(),
                3
            )
        );
        let j = Periode::lesen("2026").unwrap();
        assert_eq!(
            (j.bis, j.monate().len()),
            (NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(), 12)
        );
        assert_eq!(
            Periode::lesen("2026-02").unwrap().bis,
            NaiveDate::from_ymd_opt(2026, 2, 28).unwrap()
        );
        assert!(Periode::lesen("2026-Q5").is_err());
        assert_eq!(
            Periode::von_monat(
                Anmeldungszeitraum::Vierteljahr,
                NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()
            ),
            "2026-Q4"
        );
    }
}
