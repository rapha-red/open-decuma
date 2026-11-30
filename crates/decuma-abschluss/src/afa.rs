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
    #[serde(rename = "acquisition_cost", alias = "anschaffungskosten")]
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

// Internal: kb anlagenverzeichnis-und-afa.md, "Nicht selbständig nutzbares Teil"
/// Nachträgliche Anschaffungskosten: from the Wirtschaftsjahr they arise in, as if spent at its
/// beginning (R 7.4 Abs. 9 Satz 3 EStR), the AfA is the book value at the beginning plus the amount
/// over the remaining useful life the person confirmed (H 7.4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Nachtrag {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub restnutzungsdauer: u32,
}

/// The AfA-Plan with a yearly rate of the cost instead of a useful life (`satz` in percent, a
/// building, § 7 Abs. 4 EStG: until the book value is zero) and with nachträgliche
/// Anschaffungskosten. The year of delivery counts its full months as § 7 Abs. 1 Satz 4 EStG.
pub fn plan_voll(
    a: &Linear,
    satz: Option<Betrag>,
    nachtraege: &[Nachtrag],
    wj_monat: u32,
    r: Rundung,
) -> Vec<PlanJahr> {
    if satz.is_none() && nachtraege.is_empty() {
        return plan(a, wj_monat, r);
    }
    let mut out = vec![];
    let mut jahresbetrag = match satz {
        Some(s) => a.anschaffungskosten * s / Betrag::ONE_HUNDRED,
        None if a.jahre > 0 => a.anschaffungskosten / Betrag::from(a.jahre),
        None => return out,
    };
    let mut rest = a.anschaffungskosten;
    let jahr = wj_jahr(a.lieferung, wj_monat);
    let vorher = monat_im_wj(a.lieferung, wj_monat);
    // Years left including the current one; none for a rate (until the book value is zero).
    let mut verbleibend = satz.is_none().then_some(a.jahre + u32::from(vorher > 0));
    let mut betrag = runden(jahresbetrag * Betrag::from(12 - vorher) / Betrag::from(12), r);
    let letzter_nachtrag = nachtraege
        .iter()
        .map(|n| wj_jahr(n.datum, wj_monat))
        .max()
        .unwrap_or(jahr);
    let erstes = jahr;
    // ponytail: at most 200 years, a bound for a rate of 0,5 percent.
    for jahr in erstes..erstes + 200 {
        let neu: Vec<&Nachtrag> = nachtraege
            .iter()
            .filter(|n| wj_jahr(n.datum, wj_monat) == jahr)
            .collect();
        if let Some(n) = neu.last() {
            rest += neu.iter().map(|n| n.betrag).sum::<Betrag>();
            jahresbetrag = rest / Betrag::from(n.restnutzungsdauer.max(1));
            verbleibend = Some(n.restnutzungsdauer.max(1));
            betrag = runden(jahresbetrag, r);
        }
        let afa = if verbleibend == Some(1) { rest } else { betrag.min(rest) };
        rest -= afa;
        out.push(PlanJahr {
            jahr,
            afa,
            buchwert: rest,
        });
        if rest.is_zero() && jahr >= letzter_nachtrag {
            break;
        }
        verbleibend = verbleibend.map(|v| v.saturating_sub(1).max(1));
        betrag = runden(jahresbetrag, r);
    }
    out
}

/// How the Abschreibung of a movable asset is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verfahren {
    /// § 7 Abs. 1 EStG.
    Linear,
    /// In falling yearly amounts (§ 7 Abs. 2 EStG): this percentage of each book value.
    Declining(Betrag),
}

/// One year of the plan of an asset whose price was reduced after the year of its delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReducedYear {
    pub jahr: i32,
    /// The negative addition of the Anlage AVEÜR.
    pub addition: Betrag,
    pub afa: Betrag,
    pub buchwert: Betrag,
    /// The part of the reduction above the book value: profit of the year.
    pub excess: Betrag,
}

/// The plan of calendar years with reductions of the price, each counted as at the beginning of the
/// year it arises in, earlier years untouched (kb jahresabschluss/euer-und-anlage-aveuer.md, "Minderung
/// des Preises eines Anlageguts"; R 7.3 Abs. 4 Satz 2, R 7.4 Abs. 9 Satz 3 EStR by analogy): linear, the
/// book value left over the months of useful life left; declining, the same percentage of it.
pub fn plan_reduced(
    a: &Linear,
    v: Verfahren,
    reductions: &[(i32, Betrag)],
    bis: i32,
    r: Rundung,
) -> Vec<ReducedYear> {
    let mut out: Vec<ReducedYear> = vec![];
    if a.jahre == 0 {
        return out;
    }
    let erstes = a.lieferung.year();
    let vorher = monat_im_wj(a.lieferung, 1);
    let mut rest = a.anschaffungskosten;
    let mut monate = a.jahre * 12;
    let mut jahresbetrag = a.anschaffungskosten / Betrag::from(a.jahre);
    for jahr in erstes..=bis {
        let m: Betrag = reductions.iter().filter(|x| x.0 == jahr).map(|x| x.1).sum();
        let addition = m.min(rest);
        rest -= addition;
        let zwoelf = if jahr == erstes { 12 - vorher } else { 12 };
        if !m.is_zero() && monate > 0 {
            jahresbetrag = rest / Betrag::from(monate) * Betrag::from(12);
        }
        let jahres = match v {
            Verfahren::Linear => jahresbetrag,
            Verfahren::Declining(p) => rest * p / Betrag::ONE_HUNDRED,
        };
        let afa = if (a.voll_im_ersten_jahr && a.jahre == 1) || (monate <= zwoelf && v == Verfahren::Linear) {
            rest
        } else {
            runden(jahres * Betrag::from(zwoelf) / Betrag::from(12), r).min(rest)
        };
        rest -= afa;
        monate = monate.saturating_sub(zwoelf);
        out.push(ReducedYear {
            jahr,
            addition: -addition,
            afa,
            buchwert: rest,
            excess: m - addition,
        });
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
/// (R 7.4 Abs. 8 Satz 1 EStR: only the share of the year up to the Abgang; for buildings as well).
/// The share is taken of the year's full amount by the plan: the cost over the useful life, a
/// building's rate of its cost (§ 7 Abs. 4 EStG), or after nachträgliche Anschaffungskosten the book
/// value at the beginning of their year with them over the remaining useful life (R 7.4 Abs. 9 EStR).
pub fn bis_abgang(
    a: &Linear,
    satz: Option<Betrag>,
    nachtraege: &[Nachtrag],
    wj_monat: u32,
    r: Rundung,
    abgang: NaiveDate,
    z: Zeitanteil,
) -> (Betrag, Betrag) {
    let p = plan_voll(a, satz, nachtraege, wj_monat, r);
    let jahr = wj_jahr(abgang, wj_monat);
    let ak_bis = |j: i32| {
        a.anschaffungskosten
            + nachtraege
                .iter()
                .filter(|n| wj_jahr(n.datum, wj_monat) <= j)
                .map(|n| n.betrag)
                .sum::<Betrag>()
    };
    let afa_vor = |j: i32| p.iter().filter(|x| x.jahr < j).map(|x| x.afa).sum::<Betrag>();
    // Nachträgliche Anschaffungskosten of the year count as spent at its beginning.
    let vorher = ak_bis(jahr) - afa_vor(jahr);
    if vorher <= Betrag::ZERO || abgang < a.lieferung {
        return (Betrag::ZERO, vorher.max(Betrag::ZERO));
    }
    let letzter = nachtraege
        .iter()
        .filter(|n| wj_jahr(n.datum, wj_monat) <= jahr)
        .max_by_key(|n| (wj_jahr(n.datum, wj_monat), n.datum));
    let jahresbetrag = match letzter {
        Some(n) => {
            let nj = wj_jahr(n.datum, wj_monat);
            (ak_bis(nj) - afa_vor(nj)) / Betrag::from(n.restnutzungsdauer.max(1))
        }
        None => match satz {
            Some(s) => a.anschaffungskosten * s / Betrag::ONE_HUNDRED,
            None => a.anschaffungskosten / Betrag::from(a.jahre.max(1)),
        },
    };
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
    pub schluessel: String,
    #[serde(default)]
    pub bezeichnung: Option<String>,
    pub jahre: u32,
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

    /// ja-anlage-052 and -054: nachträgliche Anschaffungskosten over the remaining life, a building
    /// at 3 percent from the month of acquisition.
    #[test]
    fn subsequent_cost_and_building_rate() {
        let m = Linear {
            anschaffungskosten: Betrag::from(12000),
            lieferung: d("2025-01-10"),
            jahre: 6,
            voll_im_ersten_jahr: false,
        };
        let n = [Nachtrag {
            datum: d("2026-06-12"),
            betrag: Betrag::from(1000),
            restnutzungsdauer: 5,
        }];
        let p = plan_voll(&m, None, &n, 1, Rundung::Kaufmaennisch);
        assert_eq!((p[1].afa, p[1].buchwert), (Betrag::from(2200), Betrag::from(8800)));
        assert_eq!(p.iter().map(|j| j.afa).sum::<Betrag>(), Betrag::from(13000));
        let g = Linear {
            anschaffungskosten: Betrag::from(300000),
            lieferung: d("2026-09-15"),
            jahre: 0,
            voll_im_ersten_jahr: false,
        };
        let p = plan_voll(&g, Some(Betrag::from(3)), &[], 1, Rundung::Kaufmaennisch);
        assert_eq!((p[0].afa, p[1].afa), (Betrag::from(3000), Betrag::from(9000)));
        assert_eq!(p.iter().map(|j| j.afa).sum::<Betrag>(), Betrag::from(300000));
    }

    /// Books 7, own derivation (no catalog case yet): the Abgang of a building takes the share of
    /// its yearly rate (R 7.4 Abs. 8 EStR, for buildings too), an asset with nachträgliche
    /// Anschaffungskosten the share of the year's amount after them (R 7.4 Abs. 9 EStR); AfA and
    /// book value left are the book value at the beginning of the year.
    #[test]
    fn abgang_of_a_building_and_after_subsequent_cost() {
        let g = Linear {
            anschaffungskosten: Betrag::from(300000),
            lieferung: d("2026-09-15"),
            jahre: 0,
            voll_im_ersten_jahr: false,
        };
        let drei = Some(Betrag::from(3));
        // 2026: 3000, 2027: 9000; on 20 June 2028 five or six twelfths of 9000.
        let (x, rest) = bis_abgang(
            &g,
            drei,
            &[],
            1,
            Rundung::Kaufmaennisch,
            d("2028-06-20"),
            Zeitanteil::MonateOhneAbgangsmonat,
        );
        assert_eq!((x, rest), (Betrag::from(3750), Betrag::from(284250)));
        let (x, _) = bis_abgang(
            &g,
            drei,
            &[],
            1,
            Rundung::Kaufmaennisch,
            d("2028-06-20"),
            Zeitanteil::MonateMitAbgangsmonat,
        );
        assert_eq!(x, Betrag::from(4500));
        let m = Linear {
            anschaffungskosten: Betrag::from(12000),
            lieferung: d("2025-01-10"),
            jahre: 6,
            voll_im_ersten_jahr: false,
        };
        let n = [Nachtrag {
            datum: d("2026-06-12"),
            betrag: Betrag::from(1000),
            restnutzungsdauer: 5,
        }];
        // 2025: 2000; 2026: (10000 + 1000) / 5 = 2200; Abgang 31 March 2027, two twelfths of 2200.
        let (x, rest) = bis_abgang(
            &m,
            None,
            &n,
            1,
            Rundung::Kaufmaennisch,
            d("2027-03-31"),
            Zeitanteil::MonateOhneAbgangsmonat,
        );
        assert_eq!((x, rest), (Betrag::new(36667, 2), Betrag::new(843333, 2)));
        // In the year of the Nachtrag it counts from the beginning of the year.
        let (x, rest) = bis_abgang(
            &m,
            None,
            &n,
            1,
            Rundung::Kaufmaennisch,
            d("2026-06-30"),
            Zeitanteil::MonateMitAbgangsmonat,
        );
        assert_eq!((x, rest), (Betrag::from(1100), Betrag::from(9900)));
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
