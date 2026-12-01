//! The Einnahmenüberschussrechnung (Anlage EÜR and Anlage AVEÜR, 2025 and 2026) as a report over the
//! double-entry Journal (kb jahresabschluss/euer-und-anlage-aveuer.md): revenue and expenses count in
//! the year of their payment, partial payments split net amount and tax in proportion, assets count
//! only through Abschreibung, Sofortabzug or Sammelposten, Umsatzsteuer runs through its own lines
//! (2026: 17, 18, 58, 59). The ten-day rule is a named rule the person confirms. Lines without a value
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

/// What settled (a part of) an open item (kb, "Was einen offenen Posten ausgleicht, ohne dass etwas
/// geleistet wird, ist keine Zahlung"; § 11 Abs. 1 Satz 1, Abs. 2 Satz 1 EStG).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settlement {
    /// Money, or the Aufrechnung with a due claim (H 11 "Aufrechnung" EStH): the whole amount.
    Paid,
    /// A correction of the open rest of the same invoice, a business waiver, an objection: nothing.
    Reduction,
    /// A payment less Skonto: only the money.
    Discount { money: Betrag },
}

/// The part of `amount` settled that was paid.
pub fn paid(amount: Betrag, how: Settlement) -> Betrag {
    match how {
        Settlement::Paid => amount,
        Settlement::Reduction => Betrag::ZERO,
        Settlement::Discount { money } => money,
    }
}

/// The treatment of a received Anzahlung (kb, "Erhaltene Anzahlung ohne deutsche Umsatzsteuer").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advance {
    /// Taxed at home.
    Taxed,
    /// § 4 exempt, 0 percent, or the recipient owes the tax.
    Untaxed,
    /// The place of the supply lies abroad.
    NotTaxable,
    /// § 19 UStG.
    SmallBusiness,
    /// Whether German tax arises is not settled, or the line depends on more than the key says.
    Open,
}

/// The line (2026) a received Anzahlung counts in when received; none: it is asked, never silently line 16. 13 is
/// the "davon" of 12 (`berechnen`). A Kleinunternehmer's exempt or taxed turnover is asked: whether it stands in
/// line 13 too (§ 19 Abs. 2 UStG) depends on more than the key.
pub fn advance_line(a: Advance, small_business: bool) -> Option<u32> {
    match (a, small_business) {
        (Advance::SmallBusiness, _) => Some(12),
        (Advance::NotTaxable, true) => Some(13),
        (Advance::Taxed, false) => Some(15),
        (Advance::Untaxed | Advance::NotTaxable, false) => Some(16),
        _ => None,
    }
}

/// What happened to an invoice of several lines on a day (the sides as for one's own debt; a claim
/// alike).
#[derive(Clone, Debug)]
pub enum Event {
    /// Money, or an Aufrechnung; negative: money back.
    Paid(Betrag),
    /// No payment: what each line no longer owes (as many as lines).
    Reduced(Vec<Betrag>),
    /// No payment and no line named: in proportion of what is open.
    ReducedAll(Betrag),
    /// Money back no correction shares out, as the person said: of one line, or (None) of every line in proportion
    /// of what was paid.
    Back(Betrag, Option<usize>),
}

/// `amount` over `weights`, the last line with a weight takes the rest of the rounding.
pub fn proportional(amount: Betrag, weights: &[Betrag]) -> Vec<Betrag> {
    let sum: Betrag = weights.iter().copied().sum();
    let mut out = vec![Betrag::ZERO; weights.len()];
    let Some(last) = weights.iter().rposition(|w| !w.is_zero()).filter(|_| !sum.is_zero()) else {
        return out;
    };
    let mut rest = amount;
    for (i, w) in weights.iter().enumerate().take(last) {
        out[i] = (amount * w / sum).round_dp(2);
        rest -= out[i];
    }
    out[last] = rest;
    out
}

/// What was paid per line at each event, gross (kb, "Rechnung mit mehreren Steuersätzen"): a payment
/// is split over the lines as they are open on its day and never split again; a correction first lowers
/// the open rest of its own line; money back before a correction is of its lines, in proportion of what
/// they were corrected by (ja-euer-035); what exceeds the open rest is set off against the open rest of the other lines
/// (money back of the one, payment of the other), as far as they are open.
pub fn settle(gross: &[Betrag], events: &[Event]) -> Vec<Vec<Betrag>> {
    let mut open = gross.to_vec();
    let mut paid = vec![Betrag::ZERO; gross.len()];
    let mut out = vec![];
    for (nr, e) in events.iter().enumerate() {
        let mut now = vec![Betrag::ZERO; gross.len()];
        match e {
            Event::Paid(b) => {
                let sum: Betrag = open.iter().copied().sum();
                if *b < Betrag::ZERO {
                    let corrected = events[nr..].iter().find_map(|x| match x {
                        Event::Reduced(je) => Some(je.iter().zip(&paid).map(|(c, p)| *c.min(p)).collect::<Vec<_>>()),
                        _ => None,
                    });
                    let corrected = corrected.filter(|c| c.iter().any(|x| !x.is_zero()));
                    now = match &corrected {
                        Some(c) if c.iter().copied().sum::<Betrag>() >= -*b => proportional(*b, c),
                        // More than corrected: the corrected lines whole, the rest by what is paid (asked).
                        Some(c) => {
                            let rest: Vec<Betrag> = paid.iter().zip(c).map(|(p, c)| p - c).collect();
                            let over = proportional(*b + c.iter().copied().sum::<Betrag>(), &rest);
                            over.iter().zip(c).map(|(o, c)| o - c).collect()
                        }
                        None if paid.iter().all(Betrag::is_zero) => proportional(*b, gross),
                        None => proportional(*b, &paid),
                    };
                } else if *b > sum {
                    // Overpaid: the excess in proportion of the invoice.
                    now = open.clone();
                    for (n, x) in now.iter_mut().zip(proportional(*b - sum, gross)) {
                        *n += x;
                    }
                } else {
                    now = proportional(*b, &open);
                }
                for (i, x) in now.iter().enumerate() {
                    open[i] = (open[i] - *x).max(Betrag::ZERO);
                }
            }
            Event::Back(b, line) => match line {
                Some(i) => now[*i] = -*b,
                None => now = proportional(-*b, if paid.iter().all(Betrag::is_zero) { gross } else { &paid }),
            },
            Event::ReducedAll(b) => {
                let less = proportional(*b, &open);
                for (o, x) in open.iter_mut().zip(less) {
                    *o = (*o - x).max(Betrag::ZERO);
                }
            }
            Event::Reduced(je) => {
                for (i, b) in je.iter().enumerate() {
                    let own = (*b).min(open[i]);
                    open[i] -= own;
                    let others: Vec<Betrag> = open
                        .iter()
                        .enumerate()
                        .map(|(j, o)| if i == j { Betrag::ZERO } else { *o })
                        .collect();
                    let excess = (*b - own).min(others.iter().copied().sum()).min(paid[i]);
                    for (j, x) in proportional(excess, &others).into_iter().enumerate() {
                        now[j] += x;
                        open[j] -= x;
                    }
                    now[i] -= excess;
                }
            }
        }
        for (p, x) in paid.iter_mut().zip(&now) {
            *p += *x;
        }
        out.push(now);
    }
    out
}

/// Money back that no correction shares out: the correction names no line, or less than came back (kb,
/// "Rückzahlung des Lieferanten", 3 and 4), or no correction at all: asked, per event with the amount that is open. A
/// returned payment (Rücklastschrift) is no money back; the caller leaves it out.
pub fn return_open(events: &[Event]) -> Vec<(usize, Betrag)> {
    let Some(first) = events
        .iter()
        .position(|e| matches!(e, Event::Paid(b) if *b < Betrag::ZERO))
    else {
        return vec![];
    };
    let (mut lines, mut whole) = (Betrag::ZERO, false);
    for e in &events[first..] {
        match e {
            Event::Reduced(je) => lines += je.iter().copied().sum::<Betrag>(),
            Event::ReducedAll(_) => whole = true,
            Event::Paid(_) | Event::Back(..) => {}
        }
    }
    let mut cover = if whole { Betrag::ZERO } else { lines };
    let mut open = vec![];
    for (i, e) in events.iter().enumerate() {
        if let Event::Paid(b) = e
            && *b < Betrag::ZERO
        {
            let covered = cover.min(-*b);
            cover -= covered;
            if -*b > covered {
                open.push((i, -*b - covered));
            }
        }
    }
    open
}

/// The counter Konto of a taken-over settlement row (kb, "Aus einem übernommenen Journal").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    /// Bank, Kasse, Geldtransit, a payment provider's or a private Konto.
    Money,
    /// Aufwand or Wareneingang.
    Expense,
    /// Forderungsverlust.
    BadDebt,
    InputTax,
    OutputTax,
    Revenue,
    /// Erlösschmälerung or Skonto granted.
    RevenueReduction,
    /// Debitor against Kreditor.
    OtherParty,
    FixedAsset,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Imported {
    Payment,
    /// No payment.
    Reduction,
    /// The cost of an asset is lowered, no payment.
    CostReduction,
    /// Counts as a payment.
    SetOff,
    /// The person is asked.
    Ask,
}

/// The kind of a taken-over settlement of a Kreditor (else of a Debitor) from its counter Konto.
pub fn imported_settlement(kreditor: bool, c: Counter) -> Imported {
    match (kreditor, c) {
        (_, Counter::Money) => Imported::Payment,
        (_, Counter::OtherParty) => Imported::SetOff,
        (true, Counter::Expense | Counter::InputTax) => Imported::Reduction,
        (true, Counter::FixedAsset) => Imported::CostReduction,
        (true, Counter::Revenue) => Imported::SetOff,
        (false, Counter::RevenueReduction | Counter::BadDebt | Counter::OutputTax) => Imported::Reduction,
        (false, Counter::Expense) => Imported::SetOff,
        _ => Imported::Ask,
    }
}

/// A payment in another euro amount than the item was booked with (a foreign currency): the declared
/// tax stays, the rest of the money is the Entgelt (kb, "Kursdifferenz").
pub fn at_paid_euro(tax: Betrag, money: Betrag) -> (Betrag, Betrag) {
    (money - tax, tax)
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
    /// Reductions of the price after the year of delivery: (year, amount).
    pub reductions: Vec<(i32, Betrag)>,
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
    #[serde(rename = "groups")]
    pub gruppen: BTreeMap<String, Gruppe>,
    /// Line 63 (movable) and 37 (intangible): the sums of the Abschreibung, independent of the group.
    pub zeile_63: Betrag,
    pub zeile_37: Betrag,
    /// Reductions above the book value of their asset: profit of the year.
    #[serde(skip)]
    pub excess: Betrag,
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
        let (beginn, zugang, x) = if g.reductions.iter().any(|m| m.0 <= jahr) {
            let p = afa::plan_reduced(&g.linear, afa::Verfahren::Linear, &g.reductions, jahr, r);
            let vor = p
                .iter()
                .find(|y| y.jahr == jahr - 1)
                .map_or(Betrag::ZERO, |y| y.buchwert);
            match p.last() {
                Some(y) => {
                    a.excess += y.excess;
                    (vor, y.addition, y.afa)
                }
                None => (beginn, zugang, x),
            }
        } else {
            (beginn, zugang, x)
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
    #[serde(rename = "rows")]
    pub zeilen: BTreeMap<u32, Betrag>,
    /// Payments the ten-day rule moved into this year or out of it: (day, amount, year proposed).
    pub zehn_tage: Vec<(NaiveDate, Betrag, i32)>,
    /// Collected Umsatzsteuer and refunds minus Vorsteuer and payments to the Finanzamt.
    pub umsatzsteuer_effekt: Betrag,
    /// Payments of the year on a Konto without a line (a loan, a transfer): asked, never counted.
    pub offen: Vec<(NaiveDate, Betrag)>,
    /// The column "nicht abziehbar" of Zeilen 63 to 68; it does not reduce the profit.
    #[serde(rename = "not_deductible")]
    pub nicht_abziehbar: BTreeMap<u32, Betrag>,
}

/// The lines of the Anlage EÜR of one year the report adds up, and those of the Umsatzsteuer: the
/// numbering changes from year to year (rule data `abschluss euer`, entries `formular`, `steuer`
/// and `finanzamt`; kb jahresabschluss/euer-und-anlage-aveuer.md).
#[derive(Clone, Debug)]
pub struct Formular {
    /// First and last income line, and their sum.
    pub einnahmen: (u32, u32),
    pub summe_einnahmen: u32,
    /// First and last expense line, and their sum.
    pub ausgaben: (u32, u32),
    pub summe_ausgaben: u32,
    /// The line of the profit (the adjustments between the sums and it are not offered).
    pub gewinn: u32,
    /// Collected Umsatzsteuer, refunded by the Finanzamt, paid Vorsteuer, paid to the Finanzamt.
    pub umsatzsteuer: [u32; 4],
    /// Ranges (first, last, offset): the line of the Anlage EÜR 2026 with the same label.
    pub zeilen_2026: Vec<(u32, u32, i64)>,
}

impl Formular {
    pub fn aus(e: &[serde_json::Value]) -> Option<Self> {
        let typ = |t: &str| e.iter().find(|x| x["typ"] == t);
        let n = |x: &serde_json::Value| x.as_u64().map(|v| v as u32);
        let paar = |x: &serde_json::Value| Some((n(&x[0])?, n(&x[1])?));
        let (f, st, fa) = (typ("formular")?, typ("steuer")?, typ("finanzamt")?);
        Some(Formular {
            einnahmen: paar(&f["einnahmen"])?,
            summe_einnahmen: n(&f["summe_einnahmen"])?,
            ausgaben: paar(&f["ausgaben"])?,
            summe_ausgaben: n(&f["summe_ausgaben"])?,
            gewinn: n(&f["gewinn"])?,
            umsatzsteuer: [
                n(&st["steuer"])?,
                n(&fa["zufluss"])?,
                n(&st["vorsteuer"])?,
                n(&fa["abfluss"])?,
            ],
            zeilen_2026: f["zeilen_2026"]
                .as_array()?
                .iter()
                .map(|r| Some((n(&r[0])?, n(&r[1])?, r[2].as_i64()?)))
                .collect::<Option<_>>()?,
        })
    }

    /// The line of this year with the label of line `z26` of the Anlage EÜR 2026 (inverse of
    /// `zeile_2026`; a 2026 line without counterpart keeps its number).
    pub fn zeile(&self, z26: u32) -> u32 {
        self.zeilen_2026
            .iter()
            .find(|r| (i64::from(r.0) + r.2..=i64::from(r.1) + r.2).contains(&i64::from(z26)))
            .map_or(z26, |r| (i64::from(z26) - r.2) as u32)
    }

    /// The line of the Anlage EÜR 2026 with the label of line `z` of this year.
    pub fn zeile_2026(&self, z: u32) -> u32 {
        self.zeilen_2026
            .iter()
            .find(|r| (r.0..=r.1).contains(&z))
            .map_or(z, |r| (i64::from(z) + r.2) as u32)
    }
}

/// The sums of income, expenses and the profit in the lines of `f`.
pub fn berechnen(jahr: i32, f: &Formular, posten: &[Posten], weitere: &[(u32, Betrag)]) -> Ergebnis {
    let mut e = Ergebnis::default();
    // Line 13 (2026): what of line 12 is not taxable, named only, never added again.
    let davon = f.zeile(13);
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
        if p.zeile == davon {
            add(f.zeile(12), p.betrag);
        }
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
    let einnahmen = summe(f.einnahmen.0..=f.einnahmen.1) - e.zeilen.get(&davon).copied().unwrap_or_default();
    // Zeile 73 (2026) is deducted from the expenses (Anleitung zur Anlage EÜR 2026, Zeilen 69 bis 74).
    let g73 = e.zeilen.get(&f.zeile(73)).copied().unwrap_or_default();
    let ausgaben = summe(f.ausgaben.0..=f.ausgaben.1) - g73 - g73;
    let g = |z| e.zeilen.get(&z).copied().unwrap_or_default();
    let [st, er, vst, fa] = f.umsatzsteuer;
    e.umsatzsteuer_effekt = g(st) + g(er) - g(vst) - g(fa);
    e.zeilen.insert(f.summe_einnahmen, einnahmen);
    e.zeilen.insert(f.summe_ausgaben, ausgaben);
    e.zeilen.insert(f.gewinn, einnahmen - ausgaben);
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

/// A limit of § 141 Abs. 1 Satz 1 Nr. 1 or 4 AO a Betrieb exceeds.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ueberschritten {
    /// `gesamtumsatz` or `gewinn`.
    pub groesse: &'static str,
    pub betrag: Betrag,
    pub grenze: Betrag,
}

/// The limits of § 141 Abs. 1 Satz 1 AO from the rule data (`grenze buchfuehrungspflicht`).
#[derive(Clone, Copy, Debug)]
pub struct Grenzen141 {
    pub gesamtumsatz: Betrag,
    pub gewinn: Betrag,
}

impl Grenzen141 {
    pub fn aus(e: &[serde_json::Value]) -> Option<Self> {
        let b = |k: &str| {
            e.iter().find(|x| x["schluessel"] == k)?["betrag"]
                .as_str()?
                .parse()
                .ok()
        };
        Some(Grenzen141 {
            gesamtumsatz: b("gesamtumsatz")?,
            gewinn: b("gewinn")?,
        })
    }
}

/// The warning `buchfuehrungsgrenze_ueberschritten` of one Betrieb and year (kb
/// jahresabschluss/euer-und-anlage-aveuer.md, "Hinweis, wenn eine Grenze des § 141 AO überschritten
/// ist", Regeln 1 und 2): the Gesamtumsatz of the calendar year (vereinnahmte Entgelte without
/// Umsatzsteuer, § 19 Abs. 2 Satz 1 UStG; never the Betriebseinnahmen of the Anlage EÜR) and the
/// profit of the EÜR plus erhöhte Absetzungen and Sonderabschreibungen (§ 7a Abs. 6 EStG), each
/// against its limit, "mehr als". Never for selbständige Arbeit (AEAO zu § 141); a Gewerbebetrieb or
/// a Betrieb without a recorded Einkunftsart is compared. It decides no amount and blocks nothing.
pub fn buchfuehrungsgrenze(
    freiberuflich: bool,
    gesamtumsatz: Betrag,
    gewinn: Betrag,
    sonderabschreibungen: Betrag,
    g: Grenzen141,
) -> Vec<Ueberschritten> {
    if freiberuflich {
        return vec![];
    }
    let gewinn = gewinn + sonderabschreibungen;
    [
        ("gesamtumsatz", gesamtumsatz, g.gesamtumsatz),
        ("gewinn", gewinn, g.gewinn),
    ]
    .into_iter()
    .filter(|(_, b, grenze)| b > grenze)
    .map(|(groesse, betrag, grenze)| Ueberschritten {
        groesse,
        betrag,
        grenze,
    })
    .collect()
}

/// The neutral wording of the warning (Regel 3), English and German.
pub fn buchfuehrungsgrenze_text(jahr: i32, u: &[Ueberschritten]) -> Option<(String, String)> {
    use decuma_commands::Sprache::{De, En};
    if u.is_empty() {
        return None;
    }
    let euro = |b: Betrag| De.eur(b).trim_end_matches(" €").to_string() + " Euro";
    let mut en = String::new();
    let mut de = String::new();
    for x in u {
        let (was_en, was_de) = if x.groesse == "gewinn" {
            ("profit", "Gewinn")
        } else {
            ("Gesamtumsatz", "Gesamtumsatz")
        };
        en += &format!(
            "The {was_en} of this Betrieb in {jahr} is {} and so above {}. ",
            En.eur(x.betrag),
            En.eur(x.grenze)
        );
        de += &format!(
            "Der {was_de} dieses Betriebs liegt {jahr} bei {} und damit über {}. ",
            euro(x.betrag),
            euro(x.grenze).replace(",00 Euro", " Euro")
        );
    }
    en += "For a Gewerbebetrieb the Finanzamt may therefore require you to keep books and prepare annual accounts, from the Wirtschaftsjahr after its notice. Merchants (Kaufleute) have limits of their own under the Handelsgesetzbuch. If you received a notice of the Finanzamt, enter the date it was announced.";
    de += "Bei einem Gewerbebetrieb kann das Finanzamt deshalb verlangen, dass du Bücher führst und Abschlüsse machst, ab dem Wirtschaftsjahr nach seiner Mitteilung. Für Kaufleute gelten eigene Grenzen nach dem Handelsgesetzbuch. Hast du eine Mitteilung des Finanzamts erhalten, trag das Datum ihrer Bekanntgabe ein.";
    Some((en, de))
}

/// Money back after a correction of a paid invoice (kb jahresabschluss/euer-und-anlage-aveuer.md, "Rückzahlung des
/// Lieferanten nach der Korrektur einer bezahlten Rechnung", 1 and 2): the corrected lines only.
#[test]
fn money_back_is_of_the_corrected_lines() {
    let x = |t: &str| -> Betrag { t.parse().unwrap() };
    for (je, back, soll) in [
        (["0.00", "214.00"], "214.00", ["0.00", "-214.00"]),
        (["59.50", "53.50"], "113.00", ["-59.50", "-53.50"]),
    ] {
        let paid = settle(
            &[x("1190.00"), x("1070.00")],
            &[
                Event::Paid(x("2260.00")),
                Event::Paid(-x(back)),
                Event::Reduced(je.map(x).to_vec()),
            ],
        );
        assert_eq!(paid[1], soll.map(x));
        assert!(return_open(&[Event::Paid(-x(back)), Event::Reduced(je.map(x).to_vec())]).is_empty());
        assert!(paid[2].iter().copied().sum::<Betrag>().is_zero(), "{paid:?}");
    }
    // Without lines, or more than corrected: asked; sent back without a correction: not.
    let back = || Event::Paid(x("-224.00"));
    let all = vec![(0, x("224.00"))];
    assert_eq!(return_open(&[back(), Event::ReducedAll(x("224.00"))]), all);
    assert_eq!(
        return_open(&[back(), Event::Reduced(vec![x("0.00"), x("214.00")])]),
        vec![(0, x("10.00"))],
        "only what exceeds the correction"
    );
    assert_eq!(return_open(&[back()]), all, "without a correction");
    // As answered: of one line, or of the payment as a whole.
    for (line, soll) in [(Some(1), ["0.00", "-214.00"]), (None, ["-112.68", "-101.32"])] {
        let paid = settle(
            &[x("1190.00"), x("1070.00")],
            &[Event::Paid(x("2260.00")), Event::Back(x("214.00"), line)],
        );
        assert_eq!(paid[1], soll.map(x));
    }
}
