//! Fristen of a Mandant's Meldungen, computed on read from the rule data (`regelwerk/frist-*.toml`,
//! the kennung is the Meldungsart), the master data valid on the date and the instance clock.
//! Nothing is stored and no Event is emitted (ADR 0026).
//!
//! The end of a Frist is `tage_nach_ablauf` days after the last day of the Meldezeitraum, with a
//! Dauerfristverlängerung `monate` later (same day of the month, from the unshifted end), then moved
//! past Saturdays, Sundays and the statewide holidays of the Land of the Finanzamt (§ 108 Abs. 3 AO).
//! kb: umsatzsteuer/voranmeldungszeitraum-und-fristen.md, umsatzsteuer/dauerfristverlaengerung.md,
//! fristen/feiertage-und-fristverschiebung.md.
//!
//! Open points, not built: holidays of single municipalities and one-off holidays by ordinance
//! (not applied, the hint says so; kb: a holiday left out only makes the shown Frist earlier); the
//! place of the Finanzkasse for the payment (the Land of the Finanzamt is used, the hint says so);
//! a switch to quarterly that starts inside a quarter (the period runs to the end of that quarter).

use chrono::{Datelike, Days, Months, NaiveDate, Weekday};
use decuma_commands::{Code, Command, Ctx, Error, Kind, Sprache};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::internal;
use crate::mandant::Voranmeldungszeitraum;

pub const UMSATZSTEUER_VORANMELDUNG: &str = "umsatzsteuer_voranmeldung";

/// The Land of the Finanzamt; its holidays move a Frist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "UPPERCASE")]
pub enum Land {
    Bw,
    By,
    Be,
    Bb,
    Hb,
    Hh,
    He,
    Mv,
    Ni,
    Nw,
    Rp,
    Sl,
    Sn,
    St,
    Sh,
    Th,
}

/// A Meldezeitraum: first and last day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Zeitraum {
    pub von: NaiveDate,
    pub bis: NaiveDate,
}

impl Zeitraum {
    /// `2026-12` for a month, `2026-Q4` for a quarter.
    pub fn kennung(&self) -> String {
        if self.von.month() == self.bis.month() {
            format!("{}-{:02}", self.von.year(), self.von.month())
        } else {
            format!("{}-Q{}", self.bis.year(), (self.bis.month() - 1) / 3 + 1)
        }
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct ZeitraumInfo {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub kennung: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Verschiebung {
    /// The day the end moved past.
    pub datum: NaiveDate,
    /// sonnabend, sonntag or feiertag.
    pub grund: String,
    pub feiertag: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feiertagspruefung {
    /// The statewide holidays of the Land of the Finanzamt were applied.
    Landesfeiertage,
    /// Only Saturday and Sunday moved the end: no Land, or no holiday data for the date.
    OhneFeiertagspruefung,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Lage {
    Offen,
    Heute,
    Abgelaufen,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Frist {
    pub meldungsart: String,
    pub zeitraum: ZeitraumInfo,
    pub dauerfristverlaengerung: bool,
    /// Last day for filing, after the shift.
    pub abgabe_bis: NaiveDate,
    /// Last day for payment, after the shift.
    pub zahlung_bis: NaiveDate,
    /// The days the end of the filing Frist moved past.
    pub verschoben: Vec<Verschiebung>,
    pub feiertagspruefung: Feiertagspruefung,
    /// Tooltip of the mark: what was and was not checked, in the caller's language.
    pub hinweis: String,
    pub lage: Lage,
    /// Days from today to `abgabe_bis`, negative when passed.
    pub tage: i64,
    /// The consequence when the Frist is today or passed, in the caller's language.
    pub folge: Option<String>,
    pub norm: String,
    pub quelle_url: String,
}

/// One entry of the Fristen or holiday rule data (one shape for both files).
#[derive(Deserialize, Default)]
pub struct Eintrag {
    pub schluessel: String,
    #[serde(default)]
    pub tage_nach_ablauf: Option<u64>,
    #[serde(default)]
    pub monate: Option<u32>,
    #[serde(default)]
    pub norm: Option<String>,
    #[serde(default)]
    pub de: Option<String>,
    #[serde(default)]
    pub en: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tage: Vec<Tag>,
    #[serde(default)]
    pub nicht_geprueft: Vec<String>,
}

#[derive(Deserialize)]
pub struct Tag {
    pub datum: NaiveDate,
    pub name: String,
}

/// The Fristen rule data of one Meldungsart, as loaded.
pub struct Regel {
    pub quelle_url: String,
    pub eintraege: Vec<Eintrag>,
}

/// The holiday rule data, as loaded: its range and entries (per Land, plus `bund`).
pub struct Kalender {
    pub ab: NaiveDate,
    pub bis: NaiveDate,
    pub eintraege: Vec<Eintrag>,
}

fn eintrag<'a>(e: &'a [Eintrag], s: &str) -> Result<&'a Eintrag, Error> {
    e.iter()
        .find(|e| e.schluessel == s)
        .ok_or_else(|| Error::new(Code::Internal, format!("the Fristen rule data lack the entry {s}")))
}

fn land_code(l: Land) -> String {
    serde_json::to_value(l)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

impl Kalender {
    fn deckt(&self, d: NaiveDate) -> bool {
        self.ab <= d && d <= self.bis
    }
    fn feiertag(&self, land: &str, d: NaiveDate) -> Option<&str> {
        self.eintraege
            .iter()
            .filter(|e| e.schluessel == "bund" || e.schluessel == land)
            .flat_map(|e| &e.tage)
            .find(|t| t.datum == d)
            .map(|t| t.name.as_str())
    }
}

/// Moves `d` past Saturdays, Sundays and the holidays of `land` (none: weekends only).
pub fn verschieben(mut d: NaiveDate, kalender: Option<(&Kalender, Land)>) -> (NaiveDate, Vec<Verschiebung>) {
    let mut v = Vec::new();
    loop {
        let (grund, feiertag) = match d.weekday() {
            Weekday::Sat => ("sonnabend", None),
            Weekday::Sun => ("sonntag", None),
            _ => match kalender.and_then(|(k, l)| k.feiertag(&land_code(l), d)) {
                Some(n) => ("feiertag", Some(n.to_string())),
                None => return (d, v),
            },
        };
        v.push(Verschiebung {
            datum: d,
            grund: grund.into(),
            feiertag,
        });
        d = d + Days::new(1);
    }
}

/// The Frist of one Meldezeitraum from rule data and master data; pure, for the query, the engine
/// and the golden tests.
#[allow(clippy::too_many_arguments)]
pub fn berechnen(
    meldungsart: &str,
    zeitraum: Zeitraum,
    regel: &Regel,
    kalender: &[Kalender],
    land: Option<Land>,
    dauerfristverlaengerung: bool,
    heute: NaiveDate,
    s: Sprache,
) -> Result<Frist, Error> {
    let e = &regel.eintraege;
    let dfv = eintrag(e, "dauerfristverlaengerung")?;
    let roh = |schluessel: &str| -> Result<NaiveDate, Error> {
        let tage = eintrag(e, schluessel)?.tage_nach_ablauf.unwrap_or_default();
        let d = zeitraum.bis + Days::new(tage);
        Ok(if dauerfristverlaengerung {
            d + Months::new(dfv.monate.unwrap_or_default())
        } else {
            d
        })
    };
    let (abgabe_roh, zahlung_roh) = (roh("abgabe")?, roh("zahlung")?);
    // Holidays count only where the Land is known and the holiday data cover the days.
    let kal = kalender
        .iter()
        .find(|k| k.deckt(abgabe_roh) && k.deckt(zahlung_roh))
        .zip(land);
    let (abgabe_bis, verschoben) = verschieben(abgabe_roh, kal);
    let (zahlung_bis, _) = verschieben(zahlung_roh, kal);
    let kal = kal.filter(|(k, _)| k.deckt(abgabe_bis) && k.deckt(zahlung_bis));
    let (feiertagspruefung, hinweis) = match kal {
        Some((k, l)) => {
            let land = k.eintraege.iter().find(|e| e.schluessel == land_code(l));
            let name = land.and_then(|e| e.name.clone()).unwrap_or_else(|| land_code(l));
            let ohne = land.map(|e| e.nicht_geprueft.join("; ")).unwrap_or_default();
            let ohne = if ohne.is_empty() { String::new() } else { format!("; {ohne}") };
            (
                Feiertagspruefung::Landesfeiertage,
                s.pick(
                    &format!("Statewide public holidays of {name} checked. Not checked: one-off holidays by ordinance{ohne}. For the payment the place of the Finanzkasse counts; the Land of the Finanzamt is used. A holiday not checked can only make the real Frist later than shown."),
                    &format!("Gesetzliche Feiertage in {name} geprüft. Nicht geprüft: einmalige Feiertage durch Rechtsverordnung{ohne}. Für die Zahlung zählt der Ort der Finanzkasse; gerechnet ist mit dem Land des Finanzamts. Ein nicht geprüfter Feiertag kann die tatsächliche Frist nur später machen als angezeigt."),
                )
                .to_string(),
            )
        }
        None if land.is_none() => (
            Feiertagspruefung::OhneFeiertagspruefung,
            s.pick(
                "Without holiday check: the Land of the Finanzamt is missing, so only Saturday and Sunday move the Frist. Enter the Land under Steuern > Einstellungen.",
                "Ohne Feiertagsprüfung: Das Land des Finanzamts fehlt, deshalb verschieben nur Sonnabend und Sonntag die Frist. Trag das Land unter Steuern > Einstellungen ein.",
            )
            .to_string(),
        ),
        None => (
            Feiertagspruefung::OhneFeiertagspruefung,
            s.pick(
                &format!("Without holiday check: no public holidays are on record for {}, so only Saturday and Sunday move the Frist.", abgabe_roh.year()),
                &format!("Ohne Feiertagsprüfung: Für {} sind keine Feiertage hinterlegt, deshalb verschieben nur Sonnabend und Sonntag die Frist.", abgabe_roh.year()),
            )
            .to_string(),
        ),
    };
    let lage = match heute.cmp(&abgabe_bis) {
        std::cmp::Ordering::Less => Lage::Offen,
        std::cmp::Ordering::Equal => Lage::Heute,
        std::cmp::Ordering::Greater => Lage::Abgelaufen,
    };
    let folge = match lage {
        Lage::Offen => None,
        Lage::Heute => Some(eintrag(e, "folge_heute")?),
        Lage::Abgelaufen => Some(eintrag(e, "folge_abgelaufen")?),
    }
    .map(|f| {
        s.pick(f.en.as_deref().unwrap_or_default(), f.de.as_deref().unwrap_or_default())
            .to_string()
    });
    let mut norm: Vec<&str> = ["abgabe", "zahlung"]
        .iter()
        .filter_map(|k| e.iter().find(|x| x.schluessel == *k)?.norm.as_deref())
        .collect();
    if dauerfristverlaengerung {
        norm.extend(dfv.norm.as_deref());
    }
    norm.extend(
        e.iter()
            .find(|x| x.schluessel == "verschiebung")
            .and_then(|x| x.norm.as_deref()),
    );
    Ok(Frist {
        meldungsart: meldungsart.into(),
        zeitraum: ZeitraumInfo {
            von: zeitraum.von,
            bis: zeitraum.bis,
            kennung: zeitraum.kennung(),
        },
        dauerfristverlaengerung,
        abgabe_bis,
        zahlung_bis,
        verschoben,
        feiertagspruefung,
        hinweis,
        lage,
        tage: (abgabe_bis - heute).num_days(),
        folge,
        norm: norm.join(", "),
        quelle_url: regel.quelle_url.clone(),
    })
}

fn monatsende(d: NaiveDate) -> NaiveDate {
    (d.with_day(1).unwrap() + Months::new(1)).pred_opt().unwrap()
}

/// The Voranmeldungszeiträume that begin in `jahr`, each by the value valid on its first day, or
/// on the last day of its first month when the value starts inside that month (a business that
/// began then). A quarter whose earlier months have no period of their own is the whole calendar
/// quarter (D-274: a quarterly period stated in November is the fourth quarter, not December).
/// `befreit` and months without a value yield none.
pub fn zeitraeume(jahr: i32, am: impl Fn(NaiveDate) -> Option<Voranmeldungszeitraum>) -> Vec<Zeitraum> {
    let mut out: Vec<Zeitraum> = Vec::new();
    let mut m = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap();
    while m.year() == jahr {
        let (von, bis) = match am(m).or_else(|| am(monatsende(m))) {
            Some(Voranmeldungszeitraum::Monat) => (m, monatsende(m)),
            // ponytail: a switch inside a quarter runs to the quarter's end; the kb does not cover it.
            Some(Voranmeldungszeitraum::Quartal) => {
                let anfang = NaiveDate::from_ymd_opt(jahr, (m.month() - 1) / 3 * 3 + 1, 1).unwrap();
                let frei = out.last().is_none_or(|z| z.bis < anfang);
                (if frei { anfang } else { m }, monatsende(anfang + Months::new(2)))
            }
            _ => {
                m = m + Months::new(1);
                continue;
            }
        };
        out.push(Zeitraum { von, bis });
        m = bis + Days::new(1);
    }
    out
}

/// The master data with a valid-from date of the Mandant.
struct Verlauf(Vec<(String, NaiveDate, Value)>);

impl Verlauf {
    async fn laden(ctx: &mut Ctx) -> Result<Self, Error> {
        Ok(Self(
            sqlx::query_as("select feld, gueltig_ab, wert from stammdaten_verlauf order by gueltig_ab desc")
                .fetch_all(ctx.db())
                .await?,
        ))
    }
    fn am<T: serde::de::DeserializeOwned>(&self, feld: &str, d: NaiveDate) -> Option<T> {
        self.0
            .iter()
            .find(|(f, ab, _)| f == feld && *ab <= d)
            .and_then(|(_, _, w)| serde_json::from_value(w.clone()).ok())
    }
}

async fn regel(ctx: &mut Ctx, meldungsart: &str, d: NaiveDate) -> Result<Regel, Error> {
    let (quelle_url, inhalt): (String, Value) = sqlx::query_as(
        "select quelle_url, inhalt from regelwerk_version where art = 'frist' and kennung = $1
           and gueltig_ab <= $2 and (gueltig_bis is null or gueltig_bis >= $2) order by gueltig_ab desc limit 1",
    )
    .bind(meldungsart)
    .bind(d)
    .fetch_optional(ctx.db())
    .await?
    .ok_or_else(|| {
        Error::new(
            Code::NotFound,
            format!("no Fristen rule data of {meldungsart} for a period ending {d}"),
        )
        .de(format!(
            "Keine Fristenregel für {meldungsart} und einen Zeitraum bis {d}."
        ))
        .next("Fristen exist from 2026; take the Frist from the official tax calendar.")
        .next_de("Fristen gibt es ab 2026; entnimm die Frist dem Steuerkalender der Verwaltung.")
    })?;
    Ok(Regel {
        quelle_url,
        eintraege: serde_json::from_value(inhalt).map_err(internal)?,
    })
}

async fn kalender(ctx: &mut Ctx) -> Result<Vec<Kalender>, Error> {
    let rows: Vec<(NaiveDate, Option<NaiveDate>, Value)> = sqlx::query_as(
        "select gueltig_ab, gueltig_bis, inhalt from regelwerk_version where art = 'frist' and kennung = 'feiertage'",
    )
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|(ab, bis, inhalt)| {
            Ok(Kalender {
                ab,
                bis: bis.unwrap_or(NaiveDate::MAX),
                eintraege: serde_json::from_value(inhalt).map_err(internal)?,
            })
        })
        .collect()
}

async fn mit_daten(
    ctx: &mut Ctx,
    verlauf: &Verlauf,
    kalender: &[Kalender],
    meldungsart: &str,
    zeitraum: Zeitraum,
) -> Result<Frist, Error> {
    let regel = regel(ctx, meldungsart, zeitraum.bis).await?;
    let dfv = verlauf.am("dauerfristverlaengerung", zeitraum.von).unwrap_or(false);
    let land = verlauf.am("finanzamt_land", zeitraum.bis);
    berechnen(
        meldungsart,
        zeitraum,
        &regel,
        kalender,
        land,
        dfv,
        ctx.heute(),
        ctx.sprache,
    )
}

/// The Frist of one Meldung of the Mandant in `ctx` (for the Meldung engine, e.g. the warning
/// `frist_abgelaufen` with `folge`).
pub async fn frist_der_meldung(ctx: &mut Ctx, meldungsart: &str, zeitraum: Zeitraum) -> Result<Frist, Error> {
    let verlauf = Verlauf::laden(ctx).await?;
    let kalender = kalender(ctx).await?;
    mit_daten(ctx, &verlauf, &kalender, meldungsart, zeitraum).await
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListePayload {
    /// Default: the year of today.
    #[serde(default)]
    pub jahr: Option<i32>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FristenListe {
    pub jahr: i32,
    pub fristen: Vec<Frist>,
}

/// Lines of a key a Kleinunternehmer declares too (reverse charge, Erwerb) in the period.
async fn meldet_trotzdem(ctx: &mut Ctx, z: Zeitraum) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from buchungszeile l where l.meldedatum between $1 and $2
           and l.steuerschluessel in (
             select e->>'schluessel' from regelwerk_version r, jsonb_array_elements(r.inhalt) e
             where r.art = 'steuerschluessel' and (e->>'erklaerung_auch_kleinunternehmer')::boolean))",
    )
    .bind(z.von)
    .bind(z.bis)
    .fetch_one(ctx.db())
    .await?)
}

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "fristen.liste";
    const DESCRIPTION: &'static str = "The Fristen of the Umsatzsteuer-Voranmeldung for the periods of a year, computed from rule data, master data and today.";
    const KIND: Kind = Kind::Query;
    type Payload = ListePayload;
    type Output = FristenListe;
    async fn handle(p: ListePayload, ctx: &mut Ctx) -> Result<FristenListe, Error> {
        let jahr = p.jahr.unwrap_or(ctx.heute().year());
        if !(2000..=2100).contains(&jahr) {
            return Err(Error::new(Code::Validation, "jahr is a year").de("jahr ist ein Jahr."));
        }
        let verlauf = Verlauf::laden(ctx).await?;
        let kalender = kalender(ctx).await?;
        let mut fristen = Vec::new();
        for z in zeitraeume(jahr, |d| verlauf.am("voranmeldungszeitraum", d)) {
            // A Kleinunternehmer has no Voranmeldung and no Frist for it, except a period with tax
            // he declares too (§ 19 Abs. 1 Satz 2, § 18 Abs. 4a UStG; kb kleinunternehmer-19-ustg.md).
            if verlauf.am::<bool>("kleinunternehmer", z.von) == Some(true)
                && verlauf.am::<bool>("kleinunternehmer", z.bis) == Some(true)
                && !meldet_trotzdem(ctx, z).await?
            {
                continue;
            }
            fristen.push(mit_daten(ctx, &verlauf, &kalender, UMSATZSTEUER_VORANMELDUNG, z).await?);
        }
        Ok(FristenListe { jahr, fristen })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn daten() -> (Regel, Kalender) {
        let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
        let get = |k: &str| alle.iter().find(|v| v.1 == k).expect(k).clone();
        let r = get(UMSATZSTEUER_VORANMELDUNG);
        let f = get("feiertage");
        (
            Regel {
                quelle_url: String::new(),
                eintraege: serde_json::from_value(r.3).unwrap(),
            },
            Kalender {
                ab: f.2,
                bis: d("2027-12-31"),
                eintraege: serde_json::from_value(f.3).unwrap(),
            },
        )
    }

    fn monat(j: i32, m: u32) -> Zeitraum {
        let von = NaiveDate::from_ymd_opt(j, m, 1).unwrap();
        Zeitraum {
            von,
            bis: monatsende(von),
        }
    }

    fn quartal(j: i32, q: u32) -> Zeitraum {
        let von = NaiveDate::from_ymd_opt(j, q * 3 - 2, 1).unwrap();
        Zeitraum {
            von,
            bis: monatsende(NaiveDate::from_ymd_opt(j, q * 3, 1).unwrap()),
        }
    }

    /// kb fristen/feiertage-und-fristverschiebung.md, table "Anwendung": every Voranmeldung of
    /// 2026 and 2027, without and with Dauerfristverlängerung, for any Finanzamt.
    const ANWENDUNG: [(&str, &str, &str); 24] = [
        ("2026-01", "2026-02-10", "2026-03-10"),
        ("2026-02", "2026-03-10", "2026-04-10"),
        ("2026-03", "2026-04-10", "2026-05-11"),
        ("2026-04", "2026-05-11", "2026-06-10"),
        ("2026-05", "2026-06-10", "2026-07-10"),
        ("2026-06", "2026-07-10", "2026-08-10"),
        ("2026-07", "2026-08-10", "2026-09-10"),
        ("2026-08", "2026-09-10", "2026-10-12"),
        ("2026-09", "2026-10-12", "2026-11-10"),
        ("2026-10", "2026-11-10", "2026-12-10"),
        ("2026-11", "2026-12-10", "2027-01-11"),
        ("2026-12", "2027-01-11", "2027-02-10"),
        ("2027-01", "2027-02-10", "2027-03-10"),
        ("2027-02", "2027-03-10", "2027-04-12"),
        ("2027-03", "2027-04-12", "2027-05-10"),
        ("2027-04", "2027-05-10", "2027-06-10"),
        ("2027-05", "2027-06-10", "2027-07-12"),
        ("2027-06", "2027-07-12", "2027-08-10"),
        ("2027-07", "2027-08-10", "2027-09-10"),
        ("2027-08", "2027-09-10", "2027-10-11"),
        ("2027-09", "2027-10-11", "2027-11-10"),
        ("2027-10", "2027-11-10", "2027-12-10"),
        ("2027-11", "2027-12-10", "2028-01-10"),
        ("2027-12", "2028-01-10", "2028-02-10"),
    ];

    #[test]
    fn golden_monthly_and_quarterly_with_and_without_dfv_for_every_land() {
        let (r, k) = daten();
        let heute = d("2026-01-01");
        let laender: Vec<Land> = k
            .eintraege
            .iter()
            .filter(|e| e.schluessel != "bund")
            .map(|e| serde_json::from_value(Value::String(e.schluessel.clone())).unwrap())
            .collect();
        assert_eq!(laender.len(), 16);
        for (zr, ohne, mit) in ANWENDUNG {
            let (j, m) = (zr[..4].parse().unwrap(), zr[5..].parse().unwrap());
            let mut zeitraeume = vec![monat(j, m)];
            if m % 3 == 0 {
                zeitraeume.push(quartal(j, m / 3));
            }
            for z in zeitraeume {
                for &land in &laender {
                    for (dfv, soll) in [(false, ohne), (true, mit)] {
                        let f = berechnen(
                            "x",
                            z,
                            &r,
                            std::slice::from_ref(&k),
                            Some(land),
                            dfv,
                            heute,
                            Sprache::De,
                        )
                        .unwrap();
                        assert_eq!(
                            (f.abgabe_bis, f.zahlung_bis),
                            (d(soll), d(soll)),
                            "{zr} {land:?} dfv {dfv}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn saturday_sunday_and_holiday_shift() {
        let (r, k) = daten();
        let heute = d("2026-01-01");
        // Q3 2026: the 10th is a Saturday (kb voranmeldungszeitraum-und-fristen.md, Fristen Q3 and Q4).
        let f = berechnen(
            "x",
            quartal(2026, 3),
            &r,
            std::slice::from_ref(&k),
            Some(Land::Hh),
            false,
            heute,
            Sprache::De,
        )
        .unwrap();
        assert_eq!(f.abgabe_bis, d("2026-10-12"));
        assert_eq!(
            f.verschoben.iter().map(|v| v.grund.as_str()).collect::<Vec<_>>(),
            ["sonnabend", "sonntag"]
        );
        // Q4 2026: the 10th is a Sunday.
        let f = berechnen(
            "x",
            quartal(2026, 4),
            &r,
            std::slice::from_ref(&k),
            Some(Land::Hh),
            false,
            heute,
            Sprache::De,
        )
        .unwrap();
        assert_eq!((f.abgabe_bis, f.verschoben.len()), (d("2027-01-11"), 1));
        // kb examples "Beispiele, in denen ein Feiertag verschiebt".
        let (t, v) = verschieben(d("2026-05-25"), Some((&k, Land::Nw)));
        assert_eq!((t, v[0].feiertag.as_deref()), (d("2026-05-26"), Some("Pfingstmontag")));
        assert_eq!(verschieben(d("2027-10-31"), Some((&k, Land::Hh))).0, d("2027-11-01"));
        assert_eq!(verschieben(d("2027-10-31"), Some((&k, Land::By))).0, d("2027-11-02"));
        // A holiday only in parts of a Land is not applied: Fronleichnam 2027 in Sachsen.
        assert_eq!(verschieben(d("2027-05-27"), Some((&k, Land::Sn))).0, d("2027-05-27"));
        assert_eq!(verschieben(d("2027-05-27"), Some((&k, Land::Nw))).0, d("2027-05-28"));
    }

    #[test]
    fn without_land_or_holiday_data_the_frist_is_marked() {
        let (r, k) = daten();
        let heute = d("2026-01-01");
        let f = berechnen(
            "x",
            monat(2026, 1),
            &r,
            std::slice::from_ref(&k),
            None,
            false,
            heute,
            Sprache::De,
        )
        .unwrap();
        assert_eq!(f.feiertagspruefung, Feiertagspruefung::OhneFeiertagspruefung);
        assert!(f.hinweis.contains("Land des Finanzamts fehlt"), "{}", f.hinweis);
        let f = berechnen(
            "x",
            monat(2026, 1),
            &r,
            std::slice::from_ref(&k),
            Some(Land::Sn),
            false,
            heute,
            Sprache::De,
        )
        .unwrap();
        assert_eq!(f.feiertagspruefung, Feiertagspruefung::Landesfeiertage);
        assert!(f.hinweis.contains("Fronleichnam"), "{}", f.hinweis);
        // November 2027 with DFV ends in 2028, beyond the holiday data.
        let f = berechnen(
            "x",
            monat(2027, 11),
            &r,
            std::slice::from_ref(&k),
            Some(Land::Sn),
            true,
            heute,
            Sprache::De,
        )
        .unwrap();
        assert_eq!(
            (f.abgabe_bis, f.feiertagspruefung),
            (d("2028-01-10"), Feiertagspruefung::OhneFeiertagspruefung)
        );
    }

    /// kb umsatzsteuer/dauerfristverlaengerung.md, Abwandlung der Muster GmbH, Schritt 3, and the
    /// Verzicht after June 2027: June with, July without the extension, both on 10.08.2027.
    #[test]
    fn golden_dfv_example_of_the_kb() {
        let (r, k) = daten();
        let f = |z, dfv| {
            berechnen(
                "x",
                z,
                &r,
                std::slice::from_ref(&k),
                Some(Land::Be),
                dfv,
                d("2026-01-01"),
                Sprache::De,
            )
            .unwrap()
            .abgabe_bis
        };
        assert_eq!(f(monat(2026, 12), false), d("2027-01-11"));
        assert_eq!(f(monat(2027, 1), true), d("2027-03-10"));
        assert_eq!(f(monat(2027, 2), true), d("2027-04-12"));
        assert_eq!(f(monat(2027, 11), true), d("2028-01-10"));
        assert_eq!(f(monat(2027, 12), true), d("2028-02-10"));
        assert_eq!(f(monat(2027, 6), true), d("2027-08-10"));
        assert_eq!(f(monat(2027, 7), false), d("2027-08-10"));
    }

    #[test]
    fn today_and_passed_carry_the_consequence() {
        let (r, k) = daten();
        let f = |heute| {
            berechnen(
                "x",
                monat(2026, 1),
                &r,
                std::slice::from_ref(&k),
                Some(Land::He),
                false,
                d(heute),
                Sprache::De,
            )
            .unwrap()
        };
        assert_eq!((f("2026-02-09").lage, f("2026-02-09").folge), (Lage::Offen, None));
        assert_eq!(f("2026-02-10").lage, Lage::Heute);
        assert!(f("2026-02-10").folge.unwrap().starts_with("Heute endet"));
        let a = f("2026-02-11");
        assert_eq!((a.lage, a.tage), (Lage::Abgelaufen, -1));
        assert!(a.folge.unwrap().contains("sofort"));
    }

    #[test]
    fn periods_follow_the_voranmeldungszeitraum_valid_on_their_first_day() {
        let quartal_ab_juli = |t: NaiveDate| {
            Some(if t < d("2026-07-01") {
                Voranmeldungszeitraum::Monat
            } else {
                Voranmeldungszeitraum::Quartal
            })
        };
        let z: Vec<String> = zeitraeume(2026, quartal_ab_juli)
            .iter()
            .map(Zeitraum::kennung)
            .collect();
        assert_eq!(
            z,
            [
                "2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06", "2026-Q3", "2026-Q4"
            ]
        );
        assert!(zeitraeume(2026, |_| Some(Voranmeldungszeitraum::Befreit)).is_empty());
    }

    #[test]
    fn a_quarterly_period_stated_inside_a_quarter_is_the_whole_quarter() {
        // D-274: "Jedes Quartal" answered on 24 November 2026 gave "Voranmeldung Dezember 2026".
        let ab = |von: &'static str, v: Voranmeldungszeitraum| move |t: NaiveDate| (t >= d(von)).then_some(v);
        let k = |z: Vec<Zeitraum>| z.iter().map(Zeitraum::kennung).collect::<Vec<_>>();
        assert_eq!(
            k(zeitraeume(2026, ab("2026-11-24", Voranmeldungszeitraum::Quartal))),
            ["2026-Q4"]
        );
        assert_eq!(
            k(zeitraeume(2026, ab("2026-01-01", Voranmeldungszeitraum::Quartal))),
            ["2026-Q1", "2026-Q2", "2026-Q3", "2026-Q4"]
        );
        // A monthly period that begins inside a month includes that month.
        assert_eq!(
            k(zeitraeume(2026, ab("2026-11-24", Voranmeldungszeitraum::Monat))),
            ["2026-11", "2026-12"]
        );
    }
}
