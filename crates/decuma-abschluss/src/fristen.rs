//! Dates of the year-end and retention periods (kb jahresabschluss/bestandteile-und-fristen.md,
//! "Ablauf und Zuständigkeit"; jahreswechsel-eroeffnung-und-festschreibung.md, "Aufbewahrung";
//! buchfuehrung/belegfunktion-und-aufbewahrung.md, "Aufbewahrungsfristen"). Pure.

use chrono::{Datelike, Duration, NaiveDate};
use serde::Serialize;

use crate::groesse::Klasse;
use crate::regeln::Regeln;

/// The last day of the month `monate` months after the Stichtag ("Ablauf der ersten n Monate des
/// Geschäftsjahrs" that follows it). Not moved on a weekend: the earlier, unshifted day.
pub fn nach_monaten(stichtag: NaiveDate, monate: u32) -> NaiveDate {
    let m = stichtag.year() * 12 + stichtag.month0() as i32 + monate as i32 + 1;
    NaiveDate::from_ymd_opt(m / 12, (m % 12) as u32 + 1, 1).expect("date") - Duration::days(1)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Termine {
    /// The regular date (three months).
    pub aufstellung: NaiveDate,
    /// The latest date of a small or Kleinst company (six months); None above.
    pub aufstellung_spaetestens: Option<NaiveDate>,
    pub feststellung: NaiveDate,
    pub offenlegung: NaiveDate,
    /// The dates of HGB and GmbHG are not moved past a weekend or holiday (a neutral flag, no text).
    pub verschiebung_nicht_angewandt: bool,
}

pub fn termine(r: &Regeln, stichtag: NaiveDate, klasse: Klasse, kapitalmarktorientiert: bool) -> Option<Termine> {
    let klein = klasse <= Klasse::Klein;
    Some(Termine {
        aufstellung: nach_monaten(stichtag, r.monate("aufstellung")?),
        aufstellung_spaetestens: if klein {
            Some(nach_monaten(stichtag, r.monate("aufstellung_klein")?))
        } else {
            None
        },
        feststellung: nach_monaten(
            stichtag,
            r.monate(if klein { "feststellung_klein" } else { "feststellung" })?,
        ),
        offenlegung: nach_monaten(
            stichtag,
            r.monate(if kapitalmarktorientiert {
                "offenlegung_kapitalmarkt"
            } else {
                "offenlegung"
            })?,
        ),
        verschiebung_nicht_angewandt: true,
    })
}

/// The retention of one kind of record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Aufbewahrung {
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "years")]
    pub jahre: Option<i32>,
    /// End of the calendar year of the starting event.
    pub fristbeginn: NaiveDate,
    /// Kept at least until this day; the tax period runs on while the records matter for a tax
    /// whose Festsetzungsfrist is open (§ 147 Abs. 3 Satz 5 AO).
    pub bis: NaiveDate,
    pub norm: String,
}

fn jahresende(j: i32) -> NaiveDate {
    NaiveDate::from_ymd_opt(j, 12, 31).expect("date")
}

/// `art` one of buecher, belege, belege_kreditinstitut, rechnungen, briefe, jahresabschluss,
/// lieferscheine; `ereignis` the day that starts the period (the last Buchung, the day a Beleg
/// arose, the issue of an invoice, the receipt of the invoice for a Lieferschein). For the
/// Jahresabschluss the Aufstellung starts the tax period and the Feststellung the commercial one
/// (`zweites`); the later end applies.
pub fn aufbewahrung(r: &Regeln, art: &str, ereignis: NaiveDate, zweites: Option<NaiveDate>) -> Option<Aufbewahrung> {
    let (jahre, beginn, norm) = r.aufbewahrung(art)?;
    let start = match (beginn.as_str(), zweites) {
        ("aufstellung_und_feststellung", Some(f)) => ereignis.max(f),
        _ => ereignis,
    };
    let (fristbeginn, bis) = match jahre {
        Some(j) => (jahresende(start.year()), jahresende(start.year() + j)),
        // Lieferscheine that are no Buchungsbeleg: until the invoice arrives or is sent.
        None => (start, start),
    };
    Some(Aufbewahrung {
        art: art.into(),
        jahre,
        fristbeginn,
        bis,
        norm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_after_the_stichtag() {
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        assert_eq!(nach_monaten(d("2026-12-31"), 3), d("2027-03-31"));
        assert_eq!(nach_monaten(d("2026-12-31"), 11), d("2027-11-30"));
        assert_eq!(nach_monaten(d("2026-09-30"), 3), d("2026-12-31"));
        assert_eq!(nach_monaten(d("2027-12-31"), 12), d("2028-12-31"));
        assert_eq!(nach_monaten(d("2026-12-31"), 2), d("2027-02-28"));
    }
}
