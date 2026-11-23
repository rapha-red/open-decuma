//! The rule data of this block, read from the loaded Regelwerk versions: the Kontenrahmen, the
//! Steuerschlüssel and the Kategorien, typed. The tax arithmetic that the keys need (tax of a
//! line, the day that decides the Meldezeitraum) lives here too.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Kind, Scope};
use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::internal;

/// The rule sets this block uses (`kennung` within their `art`).
pub const KONTENRAHMEN: &str = "skr04";
pub const STEUERSCHLUESSEL: &str = "standard";
pub const KATEGORIEN: &str = "dienstleistung";

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Quelle {
    pub url: String,
    pub abgerufen_am: NaiveDate,
}

/// A loaded version: its range, source and Verifikationsstatus, and its entries.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Version {
    pub kennung: String,
    pub gueltig_ab: NaiveDate,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
    pub verifikation: Value,
    #[serde(skip)]
    pub inhalt: Vec<Value>,
}

impl Version {
    fn eintraege<T: serde::de::DeserializeOwned>(&self) -> Result<Vec<T>, Error> {
        self.inhalt
            .iter()
            .map(|v| serde_json::from_value(v.clone()).map_err(internal))
            .collect()
    }
}

pub(crate) async fn version(ctx: &mut Ctx, art: &str, kennung: &str, datum: NaiveDate) -> Result<Version, Error> {
    let row: Option<(NaiveDate, String, NaiveDate, Value, Value)> = sqlx::query_as(
        "select gueltig_ab, quelle_url, abgerufen_am, verifikation, inhalt from regelwerk_version
         where art = $1 and kennung = $2 and gueltig_ab <= $3 and (gueltig_bis is null or gueltig_bis >= $3)
         order by gueltig_ab desc limit 1",
    )
    .bind(art)
    .bind(kennung)
    .bind(datum)
    .fetch_optional(ctx.db())
    .await?;
    let (gueltig_ab, quelle_url, abgerufen_am, verifikation, inhalt) = row.ok_or_else(|| {
        Error::new(Code::Validation, format!("no {art} {kennung} is valid on {datum}"))
            .de(format!("Für den {datum} gilt kein Regelwerk {art} {kennung}."))
            .next("Choose a date inside the range of the loaded rule data (regelwerk.versionen).")
            .next_de("Wähle ein Datum, für das Regeln geladen sind (regelwerk.versionen).")
    })?;
    Ok(Version {
        kennung: kennung.into(),
        gueltig_ab,
        quelle_url,
        abgerufen_am,
        verifikation,
        inhalt: serde_json::from_value(inhalt).map_err(internal)?,
    })
}

/// The exact version a Kontenplan started from.
pub(crate) async fn version_ab(ctx: &mut Ctx, art: &str, kennung: &str, ab: NaiveDate) -> Result<Version, Error> {
    let v = version(ctx, art, kennung, ab).await?;
    if v.gueltig_ab != ab {
        return Err(internal(format!("{art} {kennung} {ab} is not loaded")));
    }
    Ok(v)
}

/// A Konto of the Kontenrahmen.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KontoRegel {
    #[serde(rename = "schluessel")]
    pub nummer: String,
    pub bezeichnung: String,
    pub klasse: u8,
    pub art: String,
    pub posten: String,
    pub norm: String,
    #[serde(default)]
    pub steuerschluessel: Option<String>,
    /// The number was checked against the publisher's list; false: only its range is documented.
    pub nummer_geprueft: bool,
    #[serde(default)]
    pub quelle: Option<Quelle>,
}

/// A Steuerschlüssel: the treatment a Buchungszeile states.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SchluesselRegel {
    pub schluessel: String,
    pub bezeichnung: String,
    /// ausgang or eingang.
    pub richtung: String,
    /// Percent; none: no tax.
    #[serde(default)]
    pub satz: Option<Betrag>,
    pub behandlung: String,
    /// leistender or empfaenger; none: no tax.
    #[serde(default)]
    pub steuer_schuldet: Option<String>,
    /// The Konto of the tax owed.
    #[serde(default)]
    pub konto_steuer: Option<String>,
    /// The Konto of the Vorsteuer.
    #[serde(default)]
    pub konto_vorsteuer: Option<String>,
    /// leistung, leistung_und_rechnung, rechnung_spaetestens_folgemonat or keine.
    pub meldezeitraum: String,
    pub zusammenfassende_meldung: bool,
    /// Allowed on a Beleg without an invoice under §§ 14, 14a UStG (an Eigenbeleg).
    pub eigenbeleg_zulaessig: bool,
    /// The tax must be declared by a Kleinunternehmer too (§ 18 Abs. 4a UStG).
    pub erklaerung_auch_kleinunternehmer: bool,
    pub norm: String,
    #[serde(default)]
    pub hinweis: Option<String>,
    #[serde(default, skip_serializing)]
    pub quelle: Option<Quelle>,
}

impl SchluesselRegel {
    /// Vorsteuer is part of the treatment.
    pub fn vorsteuer(&self) -> bool {
        self.konto_vorsteuer.is_some()
    }
}

/// A Kategorie: the sentence a user sees, standing for a Konto and a Steuerschlüssel per rate.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KategorieRegel {
    pub schluessel: String,
    pub satz: String,
    /// ausgabe or einnahme.
    pub richtung: String,
    pub konto: String,
    /// Rate ("19", "7", "0" without tax) to Steuerschlüssel.
    pub steuerschluessel: BTreeMap<String, String>,
    /// The knowledge base document the tax treatment rests on.
    pub kb: String,
    #[serde(default, skip_serializing)]
    pub quelle: Option<Quelle>,
}

/// The keys valid on a day.
pub(crate) async fn schluessel(ctx: &mut Ctx, datum: NaiveDate) -> Result<(Version, Vec<SchluesselRegel>), Error> {
    let v = version(ctx, "steuerschluessel", STEUERSCHLUESSEL, datum).await?;
    let e = v.eintraege()?;
    Ok((v, e))
}

pub(crate) async fn kategorien(ctx: &mut Ctx, datum: NaiveDate) -> Result<(Version, Vec<KategorieRegel>), Error> {
    let v = version(ctx, "kategorie", KATEGORIEN, datum).await?;
    let e = v.eintraege()?;
    Ok((v, e))
}

pub(crate) fn konten(v: &Version) -> Result<Vec<KontoRegel>, Error> {
    v.eintraege()
}

/// The rate as a Kategorie names it: "19", "7", "0".
pub fn satz_text(satz: Option<Betrag>) -> String {
    satz.map(|s| s.normalize().to_string()).unwrap_or_else(|| "0".into())
}

/// Tax of a net amount to the cent, rounded half away from zero (kaufmännisch).
pub fn steuer_aus_netto(netto: Betrag, satz: Betrag) -> Betrag {
    (netto * satz / Betrag::ONE_HUNDRED).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// Tax contained in a gross amount to the cent, rounded half away from zero.
pub fn steuer_aus_brutto(brutto: Betrag, satz: Betrag) -> Betrag {
    (brutto * satz / (Betrag::ONE_HUNDRED + satz)).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

fn monatsende_danach(tag: NaiveDate) -> NaiveDate {
    let (j, m) = if tag.month() >= 11 {
        (tag.year() + 1, tag.month() - 10)
    } else {
        (tag.year(), tag.month() + 2)
    };
    NaiveDate::from_ymd_opt(j, m, 1)
        .expect("first of a month")
        .pred_opt()
        .expect("a day before")
}

/// The day that decides the Meldezeitraum of a line, by the rule of its key, from the Belegdaten:
/// the Leistungsdatum (Ablauf des Zeitraums der Leistung), the later of Leistung and Rechnung
/// (Vorsteuer: Leistung ausgeführt and Rechnung im Besitz), or the Rechnung at the latest the end
/// of the month after the Leistung. The Buchung date never decides. Err names the missing date.
pub fn meldedatum(
    regel: &SchluesselRegel,
    leistung: Option<NaiveDate>,
    beleg: Option<NaiveDate>,
) -> Result<Option<NaiveDate>, &'static str> {
    match regel.meldezeitraum.as_str() {
        "keine" => Ok(None),
        "leistung" => leistung.map(Some).ok_or("leistungsdatum"),
        "leistung_und_rechnung" => {
            let l = leistung.ok_or("leistungsdatum")?;
            let b = beleg.ok_or("belegdatum")?;
            Ok(Some(l.max(b)))
        }
        "rechnung_spaetestens_folgemonat" => {
            let ende = monatsende_danach(leistung.ok_or("leistungsdatum")?);
            Ok(Some(beleg.map_or(ende, |b| b.min(ende))))
        }
        _ => Err("meldezeitraum"),
    }
}

/// A Steuerschlüssel as the queries show it, with its source.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Steuerschluessel {
    #[serde(flatten)]
    pub regel: SchluesselRegel,
    pub vorsteuer: bool,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kategorie {
    #[serde(flatten)]
    pub regel: KategorieRegel,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gueltig<T> {
    pub version: Version,
    pub eintraege: Vec<T>,
}

fn quelle(eigene: &Option<Quelle>, v: &Version) -> (String, NaiveDate) {
    eigene.as_ref().map_or((v.quelle_url.clone(), v.abgerufen_am), |q| {
        (q.url.clone(), q.abgerufen_am)
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatumPayload {
    pub datum: NaiveDate,
}

/// Query: the Steuerschlüssel valid on a day, with label and source.
pub struct SteuerschluesselGueltig;

impl Command for SteuerschluesselGueltig {
    const NAME: &'static str = "steuerschluessel.gueltig";
    const DESCRIPTION: &'static str =
        "The Steuerschlüssel valid on a day: treatment, rate, Meldezeitraum rule, tax Konten and source.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = DatumPayload;
    type Output = Gueltig<Steuerschluessel>;
    async fn handle(p: DatumPayload, ctx: &mut Ctx) -> Result<Gueltig<Steuerschluessel>, Error> {
        let (version, regeln) = schluessel(ctx, p.datum).await?;
        let eintraege = regeln
            .into_iter()
            .map(|r| {
                let (quelle_url, abgerufen_am) = quelle(&r.quelle, &version);
                Steuerschluessel {
                    vorsteuer: r.vorsteuer(),
                    regel: r,
                    quelle_url,
                    abgerufen_am,
                }
            })
            .collect();
        Ok(Gueltig { version, eintraege })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KategorienPayload {
    pub datum: NaiveDate,
    /// ausgabe or einnahme; none: both.
    #[serde(default)]
    pub richtung: Option<String>,
}

/// Query: the Kategorien valid on a day.
pub struct KategorieListe;

impl Command for KategorieListe {
    const NAME: &'static str = "kategorie.liste";
    const DESCRIPTION: &'static str = "The Kategorien valid on a day: the sentence a user sees, its Konto and Steuerschlüssel per rate, and the knowledge it rests on.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = KategorienPayload;
    type Output = Gueltig<Kategorie>;
    async fn handle(p: KategorienPayload, ctx: &mut Ctx) -> Result<Gueltig<Kategorie>, Error> {
        let (version, regeln) = kategorien(ctx, p.datum).await?;
        let eintraege = regeln
            .into_iter()
            .filter(|k| p.richtung.as_ref().is_none_or(|r| *r == k.richtung))
            .map(|r| {
                let (quelle_url, abgerufen_am) = quelle(&r.quelle, &version);
                Kategorie {
                    regel: r,
                    quelle_url,
                    abgerufen_am,
                }
            })
            .collect();
        Ok(Gueltig { version, eintraege })
    }
}

pub(crate) fn quelle_konto(k: &KontoRegel, v: &Version) -> (String, NaiveDate) {
    quelle(&k.quelle, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regel(meldezeitraum: &str) -> SchluesselRegel {
        SchluesselRegel {
            schluessel: "X".into(),
            bezeichnung: String::new(),
            richtung: "eingang".into(),
            satz: None,
            behandlung: String::new(),
            steuer_schuldet: None,
            konto_steuer: None,
            konto_vorsteuer: None,
            meldezeitraum: meldezeitraum.into(),
            zusammenfassende_meldung: false,
            eigenbeleg_zulaessig: true,
            erklaerung_auch_kleinunternehmer: false,
            norm: String::new(),
            hinweis: None,
            quelle: None,
        }
    }

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    /// The deciding day of each rule, and tax to the cent rounded half away from zero.
    #[test]
    fn meldedatum_and_tax_follow_the_rule_of_the_key() {
        let r = regel("rechnung_spaetestens_folgemonat");
        assert_eq!(meldedatum(&r, Some(d("2026-01-20")), None), Ok(Some(d("2026-02-28"))));
        assert_eq!(
            meldedatum(&r, Some(d("2026-12-05")), Some(d("2027-03-01"))),
            Ok(Some(d("2027-01-31")))
        );
        assert_eq!(
            meldedatum(&r, Some(d("2026-01-20")), Some(d("2026-01-25"))),
            Ok(Some(d("2026-01-25")))
        );
        let r = regel("leistung_und_rechnung");
        assert_eq!(
            meldedatum(&r, Some(d("2026-03-31")), Some(d("2026-04-02"))),
            Ok(Some(d("2026-04-02")))
        );
        assert_eq!(meldedatum(&r, None, Some(d("2026-04-02"))), Err("leistungsdatum"));
        assert_eq!(meldedatum(&regel("keine"), None, None), Ok(None));
        let b = |s: &str| s.parse::<Betrag>().unwrap();
        assert_eq!(steuer_aus_netto(b("10.05"), b("19")), b("1.91"), "1.9095 rounds up");
        assert_eq!(
            steuer_aus_netto(b("0.50"), b("7")),
            b("0.04"),
            "0.035 rounds away from zero"
        );
        assert_eq!(steuer_aus_brutto(b("119.00"), b("19")), b("19.00"));
        assert_eq!(satz_text(Some(b("19.00"))), "19");
    }
}
