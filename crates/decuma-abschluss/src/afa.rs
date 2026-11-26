//! Absetzung für Abnutzung of one Anlage (kb jahresabschluss/anlagenverzeichnis-und-afa.md, "Lineare
//! AfA", "Abgang eines Anlageguts", "Folgen für die Software"): linear over the useful life, the
//! year of delivery reduced by a twelfth per full month before the month of delivery (§ 7 Abs. 1
//! Satz 4 EStG), the last year the rest, so that the sum equals the Anschaffungskosten to the cent.
//! Pure and repeatable; nothing here reads the database.

use chrono::{Datelike, Duration, NaiveDate};
use decuma_buchhaltung::anlage::Rundung;
use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

/// The Wirtschaftsjahr that holds a day, named by the year of its Stichtag (`wj_monat`: the month
/// the Wirtschaftsjahr begins with, 1 for the calendar year).
pub fn wj_jahr(d: NaiveDate, wj_monat: u32) -> i32 {
    if wj_monat == 1 || d.month() < wj_monat {
        d.year()
    } else {
        d.year() + 1
    }
}

/// The Stichtag (last day) of the Wirtschaftsjahr `jahr`.
pub fn stichtag(jahr: i32, wj_monat: u32) -> NaiveDate {
    if wj_monat == 1 {
        NaiveDate::from_ymd_opt(jahr, 12, 31).expect("date")
    } else {
        NaiveDate::from_ymd_opt(jahr, wj_monat, 1).expect("date") - Duration::days(1)
    }
}

/// The first day of the Wirtschaftsjahr `jahr`.
pub fn beginn(jahr: i32, wj_monat: u32) -> NaiveDate {
    stichtag(jahr - 1, wj_monat) + Duration::days(1)
}

/// Rounds to the cent by the setting of the rule data.
pub fn runden(b: Betrag, r: Rundung) -> Betrag {
    b.round_dp_with_strategy(
        2,
        match r {
            Rundung::Kaufmaennisch => RoundingStrategy::MidpointAwayFromZero,
            Rundung::Abgeschnitten => RoundingStrategy::ToZero,
        },
    )
}

/// The month of `d` counted from the start of its Wirtschaftsjahr, 0 for its first month.
fn monat_im_wj(d: NaiveDate, wj_monat: u32) -> u32 {
    (d.month() + 12 - wj_monat) % 12
}

/// A linear Abschreibung.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Linear {
    /// Without the deductible Vorsteuer (§ 9b Abs. 1 EStG).
    pub anschaffungskosten: Betrag,
    /// The day of delivery decides, not the day of the invoice or the payment (R 7.4 Abs. 1 EStR).
    pub lieferung: NaiveDate,
    #[serde(rename = "years")]
    pub jahre: u32,
    /// Only with a useful life of one year (Computerhardware and Software): the whole amount in the
    /// year of delivery, which the letter of 22.02.2022 tolerates (Rz. 1.4). Off by default.
    #[serde(default)]
    pub voll_im_ersten_jahr: bool,
}

/// One year of the AfA-Plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct PlanJahr {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub afa: Betrag,
    /// At the Stichtag of the year.
    pub buchwert: Betrag,
}

/// The AfA-Plan: every Wirtschaftsjahr from the delivery until the book value is zero.
pub fn plan(a: &Linear, wj_monat: u32, r: Rundung) -> Vec<PlanJahr> {
    let mut out = vec![];
    if a.jahre == 0 || a.anschaffungskosten <= Betrag::ZERO {
        return out;
    }
    let jahresbetrag = a.anschaffungskosten / Betrag::from(a.jahre);
    let mut rest = a.anschaffungskosten;
    let mut jahr = wj_jahr(a.lieferung, wj_monat);
    let vorher = monat_im_wj(a.lieferung, wj_monat);
    let voll = a.voll_im_ersten_jahr && a.jahre == 1;
    let (erste, jahre) = if voll || vorher == 0 {
        (jahresbetrag, a.jahre)
    } else {
        (jahresbetrag * Betrag::from(12 - vorher) / Betrag::from(12), a.jahre + 1)
    };
    let mut betrag = runden(erste, r);
    #[allow(clippy::explicit_counter_loop)]
    for i in 0..jahre {
        // The last year of the plan takes the rest.
        let afa = if i + 1 == jahre { rest } else { betrag.min(rest) };
        rest -= afa;
        out.push(PlanJahr {
            jahr,
            afa,
            buchwert: rest,
        });
        jahr += 1;
        betrag = runden(jahresbetrag, r);
    }
    out
}

/// The Abschreibung of a year by the plan, zero outside it.
pub fn im_jahr(plan: &[PlanJahr], jahr: i32) -> Betrag {
    plan.iter().find(|p| p.jahr == jahr).map_or(Betrag::ZERO, |p| p.afa)
}

/// The book value at the Stichtag of `jahr` (the cost before the delivery year).
pub fn buchwert(a: &Linear, plan: &[PlanJahr], jahr: i32) -> Betrag {
    a.anschaffungskosten - plan.iter().filter(|p| p.jahr <= jahr).map(|p| p.afa).sum::<Betrag>()
}

/// How the share of the year of an Abgang is counted (rule data `abgang_zeitanteil`, a parameter;
/// the person confirms the amount).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Zeitanteil {
    MonateMitAbgangsmonat,
    MonateOhneAbgangsmonat,
    Tage,
}

impl Zeitanteil {
    pub fn aus(s: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(s.into())).ok()
    }
}

/// The Abschreibung of the year of an Abgang on `abgang` and the book value left at that day
/// (R 7.4 Abs. 8 Satz 1 EStR: only the share of the year up to the Abgang).
pub fn bis_abgang(a: &Linear, wj_monat: u32, r: Rundung, abgang: NaiveDate, z: Zeitanteil) -> (Betrag, Betrag) {
    let p = plan(a, wj_monat, r);
    let jahr = wj_jahr(abgang, wj_monat);
    let vorher = buchwert(a, &p, jahr - 1).min(a.anschaffungskosten);
    if vorher.is_zero() || abgang < a.lieferung {
        return (Betrag::ZERO, vorher);
    }
    let jahresbetrag = a.anschaffungskosten / Betrag::from(a.jahre.max(1));
    let ab = beginn(jahr, wj_monat).max(a.lieferung);
    let anteil = match z {
        Zeitanteil::Tage => {
            let tage = (stichtag(jahr, wj_monat) - beginn(jahr, wj_monat)).num_days() + 1;
            Betrag::from((abgang - ab).num_days() + 1) / Betrag::from(tage)
        }
        _ => {
            let von = if ab == a.lieferung {
                monat_im_wj(a.lieferung, wj_monat)
            } else {
                0
            };
            let bis = monat_im_wj(abgang, wj_monat) + u32::from(z == Zeitanteil::MonateMitAbgangsmonat);
            Betrag::from(bis.saturating_sub(von)) / Betrag::from(12)
        }
    };
    let afa = runden(jahresbetrag * anteil, r).min(vorher);
    (afa, vorher - afa)
}

/// A useful life proposed by the rule data `abschluss` `nutzungsdauer`.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Vorschlag {
    #[serde(rename = "key")]
    pub schluessel: String,
    #[serde(default)]
    #[serde(rename = "name")]
    pub bezeichnung: Option<String>,
    #[serde(rename = "years")]
    pub jahre: u32,
    #[serde(rename = "origin")]
    pub herkunft: String,
    pub fundstelle: String,
    #[serde(default)]
    pub voll_im_ersten_jahr_zulaessig: bool,
}

/// Where a useful life comes from (kept with its reason).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AfaHerkunft")]
#[serde(rename_all = "snake_case")]
pub enum Herkunft {
    /// A position of the AfA-Tabelle AV.
    Tabelle,
    /// The letter of 22.02.2022 on Computerhardware and Software.
    BmfComputer,
    /// The person's own estimate, with a reason.
    EigeneSchaetzung,
}

impl Herkunft {
    pub fn von(v: &Vorschlag) -> Self {
        if v.herkunft.starts_with("BMF") {
            Herkunft::BmfComputer
        } else {
            Herkunft::Tabelle
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    /// Property: for any cost, month and useful life the plan sums to the cost to the cent and
    /// ends at zero (kb "Folgen für die Software"). A small deterministic generator, no dependency.
    #[test]
    fn the_plan_sums_to_the_cost() {
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..2000 {
            let ak = Betrag::new((next() % 5_000_000) as i64 + 1, 2);
            let monat = (next() % 12) as u32 + 1;
            let wj = (next() % 12) as u32 + 1;
            let jahre = (next() % 20) as u32 + 1;
            for r in [Rundung::Kaufmaennisch, Rundung::Abgeschnitten] {
                let a = Linear {
                    anschaffungskosten: ak,
                    lieferung: NaiveDate::from_ymd_opt(2026, monat, 15).unwrap(),
                    jahre,
                    voll_im_ersten_jahr: false,
                };
                let p = plan(&a, wj, r);
                assert_eq!(p.iter().map(|j| j.afa).sum::<Betrag>(), ak, "{a:?}");
                assert_eq!(p.last().unwrap().buchwert, Betrag::ZERO);
                assert!(p.len() as u32 == jahre || p.len() as u32 == jahre + 1, "{a:?} {p:?}");
            }
        }
    }

    #[test]
    fn a_fiscal_year_counts_its_own_months() {
        // Wirtschaftsjahr from October: a delivery in December is the third month, ten twelfths.
        let a = Linear {
            anschaffungskosten: Betrag::from(1200),
            lieferung: d("2026-12-01"),
            jahre: 1,
            voll_im_ersten_jahr: false,
        };
        let p = plan(&a, 10, Rundung::Kaufmaennisch);
        assert_eq!((p[0].jahr, p[0].afa), (2027, Betrag::from(1000)));
        assert_eq!(stichtag(2027, 10), d("2027-09-30"));
        assert_eq!(beginn(2027, 10), d("2026-10-01"));
    }
}
