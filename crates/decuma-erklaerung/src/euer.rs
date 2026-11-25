//! The Einnahmenüberschussrechnung (Anlage EÜR and Anlage AVEÜR 2026) as a report over the
//! double-entry Journal (kb jahresabschluss/euer-und-anlage-aveuer.md): revenue and expenses count in
//! the year of their payment, partial payments split net amount and tax in proportion, assets count
//! only through Abschreibung, Sofortabzug or Sammelposten, Umsatzsteuer runs through its own lines
//! (17, 18, 58, 59). The ten-day rule is a named rule the person confirms. Lines without a value
//! stay empty, never 0,00.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_abschluss::afa::{self, Linear};
use decuma_buchhaltung::anlage::Rundung;
use decuma_core::Betrag;
use serde::Serialize;

/// A payment that is regularly recurring (Umsatzsteuer payments, rent, subscriptions).
#[derive(Clone, Copy, Debug)]
pub struct Wiederkehrend {
    /// The due date by law (before a shift by § 108 Abs. 3 AO).
    pub faellig: NaiveDate,
    /// The year the payment belongs to economically.
    pub jahr: i32,
}

/// The ten-day window around the turn of the year (H 11 "Allgemeines" EStH: up to ten days).
fn im_fenster(d: NaiveDate, wende: i32) -> bool {
    let a = NaiveDate::from_ymd_opt(wende - 1, 12, 22).unwrap();
    let b = NaiveDate::from_ymd_opt(wende, 1, 10).unwrap();
    d >= a && d <= b
}

/// The year a payment counts in (§ 11 Abs. 1 and 2 EStG) and whether the ten-day rule moved it.
/// A recurring payment made and due within the window counts in the year it belongs to; with a due
/// date moved by a weekend only the day of payment decides, so the statutory date is the test.
pub fn jahr(gezahlt: NaiveDate, w: Option<Wiederkehrend>) -> (i32, bool) {
    if let Some(w) = w {
        let wende = if gezahlt.month() == 12 {
            gezahlt.year() + 1
        } else {
            gezahlt.year()
        };
        if w.jahr != gezahlt.year()
            && (w.jahr == wende || w.jahr == wende - 1)
            && im_fenster(gezahlt, wende)
            && im_fenster(w.faellig, wende)
        {
            return (w.jahr, true);
        }
    }
    (gezahlt.year(), false)
}

/// A direct debit: with a mandate, a covered account and the Voranmeldung filed by the due date the
/// outflow counts on the due date, even when debited later (Anleitung zur Anlage EÜR 2026, Zeile 59).
pub fn abfluss_lastschrift(
    faellig: NaiveDate,
    abgegeben: NaiveDate,
    mandat: bool,
    gedeckt: bool,
    belastet: NaiveDate,
) -> NaiveDate {
    if mandat && gedeckt && abgegeben <= faellig {
        faellig
    } else {
        belastet
    }
}

/// A partial payment of a Rechnung: net amount and tax in proportion of the payment.
pub fn teilen(netto: Betrag, steuer: Betrag, zahlung: Betrag) -> (Betrag, Betrag) {
    let brutto = netto + steuer;
    if brutto.is_zero() {
        return (Betrag::ZERO, Betrag::ZERO);
    }
    let n = (netto * zahlung / brutto).round_dp(2);
    (n, zahlung - n)
}

/// One payment as the report reads it: the line of the net amount (15, 16, 12, 18, 19, 40, ...),
/// the tax and its line (17 for collected Umsatzsteuer, 58 for paid Vorsteuer), the day and the
/// ten-day mark.
#[derive(Clone, Debug)]
pub struct Posten {
    pub zeile: u32,
    pub betrag: Betrag,
    pub steuer: Betrag,
    pub steuerzeile: Option<u32>,
    pub gezahlt: NaiveDate,
    pub wiederkehrend: Option<Wiederkehrend>,
}

/// An asset of the Anlagenverzeichnis as the Anlage AVEÜR groups it.
#[derive(Clone, Debug)]
pub struct Anlagegut {
    pub linear: Linear,
    /// The group of the Anlage AVEÜR (kfz, bueroausstattung, andere, immateriell): master data the
    /// person chooses where the Anleitung does not assign it. None: asked.
    pub gruppe: Option<String>,
    /// Movable (lines 40 to 63) or intangible (34 to 39).
    pub beweglich: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Gruppe {
    pub buchwert_beginn: Betrag,
    pub zugaenge: Betrag,
    pub afa: Betrag,
    pub abgaenge: Betrag,
    pub buchwert_ende: Betrag,
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Aveuer {
    /// By group; an asset without a group stands under "offen" and is a Rückfrage.
    pub gruppen: BTreeMap<String, Gruppe>,
    /// Line 63 (movable) and 37 (intangible): the sums of the Abschreibung, independent of the group.
    pub zeile_63: Betrag,
    pub zeile_37: Betrag,
}

/// The Anlage AVEÜR of `jahr` from the Anlagenverzeichnis (GWG are not entered).
pub fn aveuer(jahr: i32, anlagen: &[Anlagegut], r: Rundung) -> Aveuer {
    let mut a = Aveuer::default();
    for g in anlagen {
        let plan = afa::plan(&g.linear, 1, r);
        let x = afa::im_jahr(&plan, jahr);
        let beginn = if g.linear.lieferung.year() < jahr {
            afa::buchwert(&g.linear, &plan, jahr - 1)
        } else {
            Betrag::ZERO
        };
        let zugang = if g.linear.lieferung.year() == jahr {
            g.linear.anschaffungskosten
        } else {
            Betrag::ZERO
        };
        let e = a
            .gruppen
            .entry(g.gruppe.clone().unwrap_or_else(|| "offen".into()))
            .or_default();
        e.buchwert_beginn += beginn;
        e.zugaenge += zugang;
        e.afa += x;
        e.buchwert_ende += beginn + zugang - x;
        if g.beweglich {
            a.zeile_63 += x;
        } else {
            a.zeile_37 += x;
        }
    }
    a
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Ergebnis {
    /// Line to amount; lines without a value are absent.
    pub zeilen: BTreeMap<u32, Betrag>,
    /// Payments the ten-day rule moved into this year or out of it: (day, amount, year proposed).
    pub zehn_tage: Vec<(NaiveDate, Betrag, i32)>,
    /// Collected Umsatzsteuer and refunds minus Vorsteuer and payments to the Finanzamt.
    pub umsatzsteuer_effekt: Betrag,
    /// Payments of the year on a Konto without a line (a loan, a transfer): asked, never counted.
    pub offen: Vec<(NaiveDate, Betrag)>,
}

/// Lines 23 (income), 76 (expenses) and 98 (profit; the adjustments of lines 77 to 97 are not
/// offered). The income lines are 12 to 22, the expenses 24 to 75.
pub fn berechnen(jahr: i32, posten: &[Posten], weitere: &[(u32, Betrag)]) -> Ergebnis {
    let mut e = Ergebnis::default();
    let mut zeilen: BTreeMap<u32, Betrag> = BTreeMap::new();
    let mut add = |z: u32, b: Betrag| {
        if !b.is_zero() {
            *zeilen.entry(z).or_default() += b;
        }
    };
    let mut zehn = vec![];
    for p in posten {
        let (j, regel) = jahr_von(p);
        if regel {
            zehn.push((p.gezahlt, p.betrag + p.steuer, j));
        }
        if j != jahr {
            continue;
        }
        if p.zeile == 0 {
            e.offen.push((p.gezahlt, p.betrag));
            continue;
        }
        add(p.zeile, p.betrag);
        if let Some(z) = p.steuerzeile {
            add(z, p.steuer);
        }
    }
    for (z, b) in weitere {
        add(*z, *b);
    }
    e.zehn_tage = zehn;
    e.zeilen = zeilen;
    let summe = |r: std::ops::RangeInclusive<u32>| e.zeilen.range(r).map(|(_, b)| *b).sum::<Betrag>();
    let einnahmen = summe(12..=22);
    let ausgaben = summe(24..=75);
    let g = |z| e.zeilen.get(&z).copied().unwrap_or_default();
    e.umsatzsteuer_effekt = g(17) + g(18) - g(58) - g(59);
    e.zeilen.insert(23, einnahmen);
    e.zeilen.insert(76, ausgaben);
    e.zeilen.insert(98, einnahmen - ausgaben);
    e
}

fn jahr_von(p: &Posten) -> (i32, bool) {
    jahr(p.gezahlt, p.wiederkehrend)
}

/// § 241a HGB: a sole trader is exempt when at two consecutive Stichtage turnover and profit are
/// each not above the limits (a new business: the first Stichtag).
pub fn befreit_241a(stichtage: &[(Betrag, Betrag)], umsatz: Betrag, ueberschuss: Betrag) -> bool {
    stichtage.iter().all(|(u, j)| *u <= umsatz && *j <= ueberschuss)
}

/// An asset sold: the proceeds in line 19 when received, the remaining book value in line 39, not
/// for an asset of a Sammelposten (Anleitung zur Anlage EÜR 2026, Zeilen 19 und 39).
pub fn abgang(erloes: Betrag, restbuchwert: Betrag, sammelposten: bool) -> Vec<(u32, Betrag)> {
    let mut v = vec![(19, erloes)];
    if !sammelposten {
        v.push((39, restbuchwert));
    }
    v
}

/// Who may use the Einnahmenüberschussrechnung for `jahr` (§ 4 Abs. 3 Satz 1 EStG, §§ 140, 141 AO):
/// never a Kapitalgesellschaft; a Freiberufler without a size limit; a Gewerbetreibender without
/// Kaufmannseigenschaft until the Wirtschaftsjahr after the notice of the authority.
pub fn zulaessig(kapitalgesellschaft: bool, freiberuflich: bool, mitteilung: Option<NaiveDate>, jahr: i32) -> bool {
    if kapitalgesellschaft {
        return false;
    }
    freiberuflich || mitteilung.is_none_or(|m| jahr <= m.year())
}
