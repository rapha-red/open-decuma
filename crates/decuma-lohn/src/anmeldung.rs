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
use decuma_meldung::befehle::Steuerzahlung;
use decuma_meldung::{eur, tx};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::befehle::{
    Anmeldungszeitraum, Einstellungen, aktiver_lauf, betrieb, internal, konten, monat_parse, monatsende,
};
use crate::monat::Funktion;

pub const MELDUNGSART: &str = "lohnsteuer_anmeldung";
const FORMULAR: &str = "lsta";

fn conflict(en: impl Into<String>, de: impl Into<String>, next: &str, next_de: &str) -> Error {
    Error::new(Code::Conflict, en).de(de).next(next).next_de(next_de)
}

fn validation(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Validation, en).de(de)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZeitraumPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// The Anmeldungszeitraum: `YYYY-MM` (month), `YYYY-Qn` (quarter) or `YYYY` (calendar year).
    #[serde(alias = "monat")]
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
pub struct Herkunft {
    pub monat: String,
    pub personalnummer: u32,
    pub betrag: Decimal,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Kennzahl {
    pub kz: String,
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
    stand: Value,
    hash: Vec<u8>,
    f: Fakten,
    journal_stimmt: bool,
    frist: Option<Frist>,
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
            .next("Confirm the Anmeldungszeitraum (monat, vierteljahr or jahr) with lohn.einstellungen_setzen.")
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
        let (_, ergebnis, buchungen) = aktiver_lauf(ctx, b, m).await?.ok_or_else(|| {
            let monat = m.format("%Y-%m");
            Error::new(Code::NotFound, format!("{monat} has no settled run"))
                .de(format!("{monat} ist nicht abgerechnet."))
                .next("Settle the month first (lohnlauf.abrechnen).")
                .next_de("Zuerst den Monat abrechnen")
        })?;
        laeufe.push((m.format("%Y-%m").to_string(), ergebnis, buchungen));
    }
    // Kennzahl 86 of a period of several months: computed only while every month counts the same
    // persons. How the number is counted when it changes within the period the kb does not state
    // (lohn/lohnsteuer-anmeldung-und-bescheinigungen.md, Hinweis 11 quoted for one month only); it
    // decides a value of the form, so it is gated (ADR 0039).
    let personen = |l: &Value| -> BTreeSet<u64> {
        l["abrechnungen"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["nr"].as_u64())
            .collect()
    };
    if laeufe.windows(2).any(|w| personen(&w[0].1) != personen(&w[1].1)) {
        return Err(validation(
            "the Arbeitnehmer change within this Anmeldungszeitraum; such an Anmeldung is not supported yet",
            "Die Arbeitnehmer wechseln innerhalb dieses Anmeldungszeitraums; eine solche Anmeldung wird noch nicht unterstützt.",
        )
        .next("File this Anmeldung in Mein ELSTER directly.")
        .next_de("Diese Anmeldung direkt in Mein ELSTER abgeben"));
    }
    let mut summen: BTreeMap<String, Decimal> = BTreeMap::new();
    for (_, l, _) in &laeufe {
        let kz: Vec<(String, Decimal)> = serde_json::from_value(l["lohnsteuer_anmeldung"].clone()).map_err(internal)?;
        for (k, w) in kz {
            *summen.entry(k).or_default() += w;
        }
    }
    if let (Some(n), Some((_, l, _))) = (summen.get_mut("86"), laeufe.last()) {
        *n = Decimal::from(personen(l).len());
    }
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
                "86" => laeufe.last().map_or(vec![], |(monat, l, _)| {
                    personen(l)
                        .into_iter()
                        .map(|nr| Herkunft {
                            monat: monat.clone(),
                            personalnummer: nr as u32,
                            betrag: Decimal::ONE,
                        })
                        .collect()
                }),
                _ => vec![],
            };
            Some(Kennzahl {
                kz: f.schluessel.clone(),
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
    let meldung = meldung_name(&p, b);
    let gesendet = angaben::gesendet(ctx, &meldung).await?;
    let version = angaben::version(&gesendet, &json!(werte));
    // A Berichtigung sends every value again with Kennzahl 10 (kb, Hinweis 13).
    if version > 1 {
        werte.insert("10".into(), "1".into());
    }
    let steuernummer: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_optional(ctx.db())
        .await?
        .flatten();
    let steuernummer = steuernummer.filter(|s| !s.trim().is_empty());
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
    let plan = journal::plan(ctx, b, p.bis, false).await?;
    let konto = konten(&w, &plan, &[Funktion::VerbindlichkeitenLohnsteuer])?.remove(0).1;
    let buchungen: Vec<Uuid> = laeufe.iter().flat_map(|l| l.2.clone()).collect();
    let gebucht: Option<Decimal> = sqlx::query_scalar(
        "select sum(betrag) from buchungszeile where buchung_id = any($1) and konto = $2 and seite = 'haben'",
    )
    .bind(&buchungen)
    .bind(&konto)
    .fetch_one(ctx.db())
    .await?;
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
        stand,
        hash,
        f,
        journal_stimmt: gebucht.unwrap_or_default() == gesamt,
        frist,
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
                "Der Mandant hat keine Steuernummer; ohne sie gibt es keine Freigabe.",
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
                "Correct the run of the month (lohnlauf.korrigieren) and settle it again.",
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
    pub freigabe_id: Uuid,
    pub version: i32,
    pub hash: String,
    /// gueltig, verbraucht, verfallen.
    pub zustand: String,
    pub am: chrono::DateTime<chrono::Utc>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaAbweichung")]
pub struct Abweichung {
    pub kennzahl: String,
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
    pub uebermittelt_am: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaNichtUnterstuetzt")]
pub struct NichtUnterstuetzt {
    pub kennzahl: String,
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Anmeldung {
    pub meldung: String,
    /// The Anmeldungszeitraum: `YYYY-MM`, `YYYY-Qn` or `YYYY`.
    pub zeitraum: String,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// 1, then one more per Berichtigung.
    pub version: i32,
    /// entwurf, freigegeben, uebermittelt, berichtigung_noetig.
    pub zustand: String,
    pub kennzahlen: Vec<Kennzahl>,
    /// The Meldungsstand the Freigabe binds (docs/meldungsstand-format.md).
    pub stand: Value,
    pub stand_hash: String,
    /// Last day for filing and payment (Fristen engine); none where no Fristen rule data cover it.
    pub frist: Option<NaiveDate>,
    pub zahlung_bis: Option<NaiveDate>,
    /// Gesamtbetrag against what the runs posted to the liability Konto of the Lohnsteuer; a
    /// difference blocks the Freigabe.
    pub journal_stimmt: bool,
    pub freigabe: Option<FreigabeInfo>,
    /// What keeps the Freigabe, or none.
    pub freigabe_fehlt: Option<Schritt>,
    /// After an Übermittlung: the Kennzahlen whose computed value differs from the transmitted one.
    pub abweichungen: Vec<Abweichung>,
    pub uebermittelt: Vec<Gesendet>,
    pub naechster_schritt: Schritt,
    /// The Kennzahlen of the form this product leaves empty.
    pub nicht_unterstuetzt: Vec<NichtUnterstuetzt>,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "lohnsteuer_anmeldung.lesen";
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
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LstaFreigebenPayload")]
pub struct FreigebenPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub zeitraum: String,
    /// `stand_hash` of the Anmeldung the person saw.
    pub hash: String,
    /// "Ich habe die Werte geprüft".
    pub geprueft: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaFreigegeben")]
pub struct Freigegeben {
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub version: i32,
    pub hash: String,
}

pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "lohnsteuer_anmeldung.freigeben";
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
                stammdaten: json!({ "betrieb_id": s.betrieb, "anmeldungszeitraum": s.p.art }),
            },
        )
        .await?;
        // A Berichtigung has no Frist of its own (as for the Voranmeldung).
        if let Some(f) = &s.frist
            && s.f.gesendet.is_empty()
            && f.lage != Lage::Offen
        {
            let folge = f.folge.clone().unwrap_or_default();
            ctx.warn("frist_abgelaufen", &folge, &folge);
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
    pub bezeichnung: String,
    pub wert: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct LstaEingabeblatt {
    pub meldung: String,
    pub version: i32,
    pub hash: String,
    pub freigabe_id: Uuid,
    /// A value changed since the Freigabe: the sheet is outdated.
    pub veraltet: bool,
    /// Head of the form (Steuernummer, Anmeldungszeitraum), then the Kennzahlen in its order.
    pub zeilen: Vec<Blattzeile>,
}

/// The input sheet of a Freigabe: the values it released, in the order of the form.
fn blatt(s: &Stand, f: &angaben::Freigabe) -> LstaEingabeblatt {
    let w = &f.stand["werte"];
    let mut zeilen = vec![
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
    ];
    zeilen.extend(s.def.felder().filter_map(|e| {
        Some(Blattzeile {
            zeile: e.zeile,
            kennzahl: Some(e.schluessel.clone()),
            bezeichnung: e.bezeichnung.clone().unwrap_or_default(),
            wert: w[&e.schluessel].as_str()?.into(),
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
    const NAME: &'static str = "lohnsteuer_anmeldung.eingabeblatt";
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
    const NAME: &'static str = "lohnsteuer_anmeldung.uebermitteln";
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
    pub zeitraum: String,
    pub transferticket: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LstaVermerkt")]
pub struct Vermerkt {
    pub uebermittlung_id: Uuid,
    pub version: i32,
    pub transferticket: String,
    pub uebermittelt_am: NaiveDate,
    /// The amount to pay with its day.
    pub naechster_schritt: Schritt,
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "lohnsteuer_anmeldung.als_uebermittelt_vermerken";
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
    pub zeitraum: String,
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
    pub abweichungen: Vec<Abweichung>,
}

pub struct ExternErfassen;

impl Command for ExternErfassen {
    const NAME: &'static str = "lohnsteuer_anmeldung.extern_erfassen";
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
                "extern_weicht_ab",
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

/// The Lohnsteuer to pay (Kennzahl 83 above zero) whose payment day falls from `von` to `bis`: the
/// Anmeldungen of a Betrieb for every period with settled runs. Read by Liquidität beside the
/// Voranmeldungen.
pub async fn steuerzahlungen(
    ctx: &mut Ctx,
    betrieb: Uuid,
    von: NaiveDate,
    bis: NaiveDate,
) -> Result<Vec<Steuerzahlung>, Error> {
    let laeufe: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
        "select distinct l.betrieb_id, l.monat from lohnlauf l where l.betrieb_id = $1
           and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id) order by 1, 2",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?;
    let mut perioden: Vec<(Uuid, String)> = vec![];
    for (b, m) in laeufe {
        let Some(art) = einstellungen(ctx, b, monatsende(m))
            .await?
            .and_then(|e| e.anmeldungszeitraum)
        else {
            continue;
        };
        let k = (b, Periode::von_monat(art, m));
        if !perioden.contains(&k) {
            perioden.push(k);
        }
    }
    let mut out = vec![];
    for (b, z) in perioden {
        // A period that cannot be computed yet (a month not settled) owes nothing known yet.
        let Ok(s) = stand(ctx, Some(b), &z).await else {
            continue;
        };
        let betrag = s.betrag();
        if let Some(tag) = s.frist.as_ref().and_then(|f| f.zahlung_bis)
            && betrag > Decimal::ZERO
            && tag >= von
            && tag <= bis
        {
            out.push(Steuerzahlung {
                meldung: s.meldung.clone(),
                bezeichnung: format!("Lohnsteuer-Anmeldung {z}"),
                faellig_am: tag,
                betrag,
                bezahlt: false,
            });
        }
    }
    Ok(out)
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
