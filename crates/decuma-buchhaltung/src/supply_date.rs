//! The day of the supply when the Beleg names none (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
//! "Tag der Leistung, wenn der Beleg keinen nennt"; § 14 Abs. 4 Satz 1 Nr. 6 UStG, §§ 31 Abs. 4, 33,
//! 34 UStDV, Abschnitte 14.5 Abs. 16 and 15.2a Abs. 1a UStAE). The day decides the period of the
//! Vorsteuer, so it is never set silently: read from the Beleg (a day, a month, or the statement
//! that it equals the invoice date on an invoice that is no E-Rechnung), else asked with the
//! Belegdatum as the proposal the person confirms.

use chrono::{Datelike, NaiveDate};
use decuma_core::Betrag;

use crate::eingang::{Belegart, Feld, Felder};

/// The last day of a calendar month `YYYY-MM` (§ 31 Abs. 4 UStDV: the month as the time of the
/// supply; a span counts with its last day, Abschnitt 14.5 Abs. 16 Nr. 4 UStAE).
pub fn month_end(month: &str) -> Option<NaiveDate> {
    let first = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d").ok()?;
    first.checked_add_months(chrono::Months::new(1))?.pred_opt()
}

/// What the reading found about the time of the supply, applied to a reading without a
/// Leistungsdatum: the month named (`supply_period`) gives its last day; the statement
/// "Leistungsdatum entspricht Rechnungsdatum" gives the Belegdatum, on an invoice that is no
/// E-Rechnung only (an E-Rechnung counts with the date of its structured part, Abschnitt 14.5
/// Abs. 16 Satz 4 UStAE). The day keeps the state of what it rests on.
///
/// A printed period gives its last day, per line and for the Beleg, also over a day read beside it
/// (Nummer 1: the period is recorded, the day is computed from it); one that ends before it begins
/// gives none.
pub fn from_reading(f: &mut Felder, e_invoice: bool) {
    let last = |from: &Option<Feld<NaiveDate>>, to: &Option<Feld<NaiveDate>>| {
        let to = to.as_ref()?;
        let from = from.as_ref();
        (!from.is_some_and(|a| a.wert > to.wert)).then(|| Feld {
            wert: to.wert,
            zustand: from.map_or(to.zustand, |a| a.zustand.max(to.zustand)),
        })
    };
    if let Some(d) = last(&f.supply_from, &f.supply_to) {
        f.leistungsdatum = Some(d);
    }
    for z in &mut f.zeilen {
        if let Some(d) = last(&z.supply_from, &z.supply_to) {
            z.leistungsdatum = Some(d);
        }
    }
    if f.leistungsdatum.is_none() && !f.zeilen.is_empty() && f.zeilen.iter().all(|z| z.leistungsdatum.is_some()) {
        f.leistungsdatum = f
            .zeilen
            .iter()
            .filter_map(|z| z.leistungsdatum.clone())
            .max_by_key(|d| d.wert);
    }
    // The dispatch of goods is the day of their supply (Abschnitt 14.5 Abs. 16 Nr. 2 Satz 2 and 3 UStAE;
    // kb Nummer 1b; catalog re-lesen-019); never a planned one, of the document, with installation.
    if f.leistungsdatum.is_none()
        && !e_invoice
        && f.dispatch
            .as_ref()
            .is_some_and(|d| d.wert == crate::eingang::Dispatch::Goods)
    {
        f.leistungsdatum = f.dispatched_on.clone();
    }
    if f.leistungsdatum.is_some() {
        return;
    }
    let tag = match (&f.supply_period, &f.supply_date_as_invoice_date, &f.belegdatum) {
        (Some(m), _, _) => month_end(&m.wert).map(|d| (d, m.zustand)),
        (None, Some(s), Some(b)) if s.wert && !e_invoice => Some((b.wert, s.zustand.max(b.zustand))),
        _ => None,
    };
    if let Some((wert, zustand)) = tag {
        f.leistungsdatum = Some(Feld { wert, zustand });
    }
}

/// Whether the category alone says that the period bills a service, which counts with its last day
/// (kb Nummer 1c, "Ware oder sonstige Leistung": software, telephone, rent, advice, advertising).
pub fn service_category(category: &str) -> bool {
    [
        "software",
        "telefon",
        "miete",
        "beratung",
        "buchfuehrung",
        "jahresabschluss",
        "steuerberatung",
        "rechtsberatung",
        "plattform",
        "vermittlung",
        "zahlungsentgelt",
        "hosting",
        "domain",
        "fortbildung",
        "porto",
        "versand",
        "versicherung",
        "bankgebuehren",
        "werbung",
        // Energy and water count with the last day of the reading period, whatever the unit (number 2).
        "strom",
        "gas",
        "waerme",
        "kaelte",
        "wasser",
    ]
    .iter()
    .any(|p| category.starts_with(p))
}

/// Whether a printed quantity is billed by time or the kilowatt hour ("3 Monate", "12,5 Std."): a service, or energy
/// (kb Nummer 1c, "Andere Rechnungen mit gedrucktem Zeitraum": the printed unit instead of BT-130).
pub fn time_unit(text: &str) -> bool {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || "()x×;/".contains(c))
        .map(|w| w.trim_matches(|c: char| ".,:".contains(c)).to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let quantity = |w: &str| {
        w.starts_with(|c: char| c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_digit() || ",.".contains(c))
    };
    words.windows(2).any(|w| {
        quantity(&w[0])
            && matches!(
                w[1].as_str(),
                "stunde"
                    | "stunden"
                    | "std"
                    | "tag"
                    | "tage"
                    | "woche"
                    | "wochen"
                    | "monat"
                    | "monate"
                    | "jahr"
                    | "jahre"
                    | "kwh"
            )
    })
}

/// Whether a reading with a printed period leaves open if it bills goods: not billed by time.
pub fn goods_open(f: &Felder) -> bool {
    let period = |a: &Option<Feld<NaiveDate>>, b: &Option<Feld<NaiveDate>>| a.is_some() && b.is_some();
    let printed = period(&f.supply_from, &f.supply_to) || f.zeilen.iter().any(|z| period(&z.supply_from, &z.supply_to));
    let by_time = match f.positions.is_empty() {
        false => f.positions.iter().all(|p| time_unit(&p.text.wert)),
        true => f.leistung.as_ref().is_some_and(|l| time_unit(&l.wert)),
    };
    printed && !by_time
}

/// The question for the day of the supply of a Beleg that names none: the Belegdatum as the
/// proposal. `only_same_month`: an invoice above the small-amount limit (it lacks a required
/// detail), where the proposal holds only when the supply was in the month of the invoice
/// (Abschnitt 15.2a Abs. 1a Satz 8 UStAE); a Kleinbetragsrechnung or a Fahrausweis need not name
/// the day (§§ 33, 34 UStDV).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Question {
    pub proposal: NaiveDate,
    pub only_same_month: bool,
    /// The proposal is the stated end of a period, not the Belegdatum.
    pub period_end: bool,
    /// Only the beginning of a period is stated: nothing is proposed (kb Nummer 1c).
    pub open: bool,
}

/// `grenze`: the limit of a small-amount invoice on that day (rechnungspruefung::kleinbetrag_grenze).
pub fn question(belegdatum: NaiveDate, belegart: Option<Belegart>, brutto: Option<Betrag>, grenze: Betrag) -> Question {
    let klein = matches!(belegart, Some(Belegart::Kleinbetragsrechnung | Belegart::Fahrausweis))
        || brutto.is_some_and(|b| b <= grenze);
    Question {
        proposal: belegdatum,
        only_same_month: !klein,
        period_end: false,
        open: false,
    }
}

/// Only the beginning of the supply is stated: asked without a proposal.
pub fn only_beginning(n: usize, bezeichnung: &str) -> decuma_commands::Error {
    crate::validation(
        format!("line {n}: the Beleg names only the beginning of the supply; its end decides the period for {bezeichnung}"),
        format!("Zeile {n}: Der Beleg nennt keinen Tag der Leistung, nur ihren Beginn; das Ende bestimmt den Zeitraum für „{bezeichnung}“."),
    )
    .next("Enter the last day of the supply as leistungsdatum.")
    .next_de("Trag den letzten Tag der Leistung ein.")
}

impl Question {
    /// The refusal that asks; nothing of the Vorsteuer is booked until the person answers.
    pub fn error(&self, n: usize, bezeichnung: &str) -> decuma_commands::Error {
        let (p, p_de) = (self.proposal, crate::DE.tag(self.proposal));
        if self.open {
            return only_beginning(n, bezeichnung);
        }
        let (what, what_de) = if self.period_end {
            ("the end of the period stated", "das angegebene Ende des Zeitraums")
        } else {
            ("the invoice date", "das Belegdatum")
        };
        let (nur, nur_de) = if self.only_same_month && !self.period_end {
            (
                "; it holds only when the supply was made in that month",
                "; er gilt nur, wenn die Leistung in diesem Monat erbracht wurde",
            )
        } else {
            ("", "")
        };
        crate::validation(
            format!("line {n}: the Beleg names no day of the supply; it decides the period of „{bezeichnung}“"),
            format!("Zeile {n}: Der Beleg nennt keinen Tag der Leistung; er bestimmt den Zeitraum für „{bezeichnung}“."),
        )
        .next(format!(
            "Proposal: {p}, {what}{nur}. Confirm it as leistungsdatum (retry_payload; several Belege at once: invoice_receipt.confirm with supply_date), or enter the day of the supply."
        ))
        .next_de(format!(
            "Vorschlag: {p_de}, {what_de}{nur_de}. Bestätige ihn als Leistungsdatum (mehrere Belege auf einmal: Rechnungseingang bestätigen) oder trag den Tag der Leistung ein."
        ))
        .retry(serde_json::json!({ "belegdaten": { "leistungsdatum": p } }))
    }
}

/// What a person said about Belege of an issuer that name no time of the supply and whose tax the
/// recipient owes (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rechnung ohne
/// Leistungszeitpunkt" and "Guthaben und Gutschein"; § 3 Abs. 13 to 15, § 13b Abs. 1, 2, 4 UStG).
/// It holds for the issuer's later Belege of that kind until a person revokes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssuerAnswer {
    /// Paid in advance or supplied in the month of the invoice, so not before the month preceding it.
    SuppliedInInvoiceMonth,
    /// Credit for the issuer's own services at one rate, not refundable at any time: the purchase
    /// is taxed, its use is not.
    PrepaidOwnServices,
    /// Credit usable for other providers, rates or goods, or refundable at any time: nothing at the
    /// purchase; the use is the supply, its overview the Beleg.
    PrepaidOther,
}

impl IssuerAnswer {
    pub const ALL: [IssuerAnswer; 3] = [
        Self::SuppliedInInvoiceMonth,
        Self::PrepaidOwnServices,
        Self::PrepaidOther,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::SuppliedInInvoiceMonth => "supplied_in_invoice_month",
            Self::PrepaidOwnServices => "prepaid_own_services",
            Self::PrepaidOther => "prepaid_other",
        }
    }

    pub fn of(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.code() == code)
    }

    /// The day of the supply as recorded; none: the Beleg itself is no supply, or the day of the
    /// credit is not known (it then counts with its month, [`credit_counts_with`]).
    pub fn day(self, invoice: NaiveDate, credited: Option<NaiveDate>) -> Option<NaiveDate> {
        match self {
            Self::SuppliedInInvoiceMonth => Some(invoice),
            Self::PrepaidOwnServices => credited,
            Self::PrepaidOther => None,
        }
    }

    /// Whether buying the credit is the supply.
    pub fn credit(self) -> bool {
        self == Self::PrepaidOwnServices
    }
}

/// The day credit counts with for the period and the rate month: the last day of the month it was
/// credited in (`credited`, else the invoice date). A payment in that month then counts as one before
/// the supply and the invoice up to the following month, which gives the earlier of both
/// (ustva-rc-guthaben-001, -004). Only computed, never recorded or shown as the day of the supply: the
/// day itself decides the deduction when the taxation changes inside the month (kb umsatzsteuer/
/// reverse-charge-eingangsleistungen.md, "Guthaben und Gutschein", Tag der Gutschrift; § 16 Abs. 6
/// Satz 1 UStG, Abschnitt 15.1 Abs. 5 Satz 1 Nr. 4 UStAE; ustva-rc-guthaben-005).
pub fn credit_counts_with(day: NaiveDate) -> NaiveDate {
    month_end(&day.format("%Y-%m").to_string()).unwrap_or(day)
}

/// The day stored Belegdaten of credit count with; none: no credit.
pub(crate) fn credit_day(felder: &serde_json::Value) -> Option<NaiveDate> {
    let day = |f: &str| felder[f]["wert"].as_str().and_then(|d| d.parse().ok());
    (felder["prepaid_credit"]["wert"] == serde_json::json!(true))
        .then(|| day("leistungsdatum").or(day("belegdatum")))
        .flatten()
        .map(credit_counts_with)
}

/// What an answer for an issuer holds for (kb, "Rechnung ohne Leistungszeitpunkt", Nummer 3a).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IssuerFacts {
    pub ust_idnr: Option<String>,
    pub name: Option<String>,
    pub seat: String,
    /// Kennzahl 46/47 or 84/85, as the Steuerschlüssel of the Kategorie say (else the seat).
    pub treatment: String,
    pub categories: Vec<String>,
}

impl IssuerFacts {
    /// The same USt-IdNr., else the same name and seat; another USt-IdNr. is another issuer.
    fn same_issuer(&self, o: &IssuerFacts) -> bool {
        match (&self.ust_idnr, &o.ust_idnr) {
            (Some(a), Some(b)) => a == b,
            _ => self.name.is_some() && self.name == o.name && self.seat == o.seat,
        }
    }
}

impl IssuerFacts {
    pub(crate) fn same_matter(&self, o: &IssuerFacts) -> bool {
        self.same_issuer(o) && self.categories == o.categories && self.treatment == o.treatment
    }
}

/// The answer that holds for a later Beleg without a question: of a person (only those stand), for the
/// same issuer, treatment and Kategorie, all standing answers for issuer and Kategorie the same, and
/// with a full Vorsteuerabzug; without one it is the proposal only (catalog
/// ustva-rc-ohne-zeitpunkt-004).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remembered {
    Holds(IssuerAnswer),
    Proposal(IssuerAnswer),
    Ask,
}

pub fn remembered(standing: &[(IssuerFacts, IssuerAnswer)], f: &IssuerFacts, full_deduction: bool) -> Remembered {
    let of: Vec<_> = standing
        .iter()
        .filter(|(s, _)| !f.categories.is_empty() && s.same_issuer(f) && s.categories == f.categories)
        .collect();
    let Some((_, a)) = of.iter().find(|(s, _)| s.same_matter(f)) else {
        return Remembered::Ask;
    };
    if of.iter().any(|(_, x)| x != a) {
        return Remembered::Ask;
    }
    if full_deduction {
        Remembered::Holds(*a)
    } else {
        Remembered::Proposal(*a)
    }
}

/// The Kategorie of a Beleg that names none, by what persons booked for the issuer: the one Kategorie
/// of all of them (kb, "Rechnung ohne Leistungszeitpunkt", Nummer 3a; ustva-rc-ohne-zeitpunkt-005).
pub fn category_by_booking(booked: &[&str]) -> Option<String> {
    let (first, rest) = booked.split_first()?;
    rest.iter().all(|k| k == first).then(|| first.to_string())
}

/// Goods or a service, per line of an invoice whose supply is a period (kb buchfuehrung/
/// belegfunktion-und-aufbewahrung.md, "Tag der Leistung", Nummer 1c, "Ware oder sonstige Leistung"):
/// the Kategorie, then electricity by its unit, then a unit of time (BT-130); else open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupplyKind {
    /// Counts with the last day of the period (a service, or the reading period of a utility).
    LastDay,
    Goods,
    Open,
}

// ponytail: the units of the whole E-Rechnung; the lines here are its tax breakdown, so mixed units are open.
pub fn supply_kind(category: Option<&str>, units: &[String]) -> SupplyKind {
    let all = |list: &[&str]| !units.is_empty() && units.iter().all(|u| list.contains(&u.as_str()));
    match category {
        Some(k) if service_category(k) => SupplyKind::LastDay,
        Some("wareneinkauf_eu") => SupplyKind::Goods,
        _ if all(&["KWH", "kWh"])
            || all(&[
                "HUR", "DAY", "WEE", "MON", "ANN", "Stunde", "Tag", "Woche", "Monat", "Jahr",
            ]) =>
        {
            SupplyKind::LastDay
        }
        _ => SupplyKind::Open,
    }
}

/// The period of a supply, when its Vorsteuer was possessed and, paid in full, when paid.
#[derive(Clone, Copy, Debug)]
pub struct SupplyPeriod {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub held: NaiveDate,
    pub paid: Option<NaiveDate>,
}

impl SupplyPeriod {
    /// The day that decides the Vorsteuer of a supply on `day` (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 2 and 3
    /// UStG): supply and invoice, or payment and invoice before it.
    pub fn vorsteuer(&self, day: NaiveDate) -> NaiveDate {
        self.paid.map_or(day, |p| day.min(p)).max(self.held)
    }

    /// Goods, or a kind that is open, are asked only when the possible days lie in different
    /// Voranmeldungszeiträume of the Vorsteuer (`same`); never because a boundary is crossed alone.
    pub fn asks(&self, kind: SupplyKind, same: bool) -> bool {
        kind != SupplyKind::LastDay && !same
    }
}

/// Whether a payment comes before a supply that ends on `to` (kb umsatzsteuer/reverse-charge-
/// eingangsleistungen.md, "Zahlung ohne Rechnung und ihre Erstattung"; § 13b Abs. 4 Satz 2 UStG).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaidBefore {
    Yes,
    No,
    /// On the last day, and a section or one day is not said: taken as before, the earliest period;
    /// asked without a full Vorsteuerabzug.
    LastDayOpen,
}

pub fn paid_before_supply(from: Option<NaiveDate>, to: NaiveDate, paid: NaiveDate) -> PaidBefore {
    match (paid.cmp(&to), from) {
        (std::cmp::Ordering::Less, _) => PaidBefore::Yes,
        (std::cmp::Ordering::Greater, _) => PaidBefore::No,
        (_, Some(f)) if f == to => PaidBefore::No,
        (_, Some(_)) => PaidBefore::Yes,
        (_, None) => PaidBefore::LastDayOpen,
    }
}

/// Paid before a supply that falls in a later month (a ticket bought ahead, a receipt paid before
/// the pick-up): whether the Vorsteuer counts with payment and Beleg or with the supply is open at
/// the source, so the person chooses (kb rule 6; never decided by the product).
pub fn prepaid_open(supply: NaiveDate, payment: NaiveDate) -> bool {
    (payment.year(), payment.month()) < (supply.year(), supply.month())
}

/// Whether Vorsteuer can arise from the Beleg (kb rule 4, second paragraph): not for a
/// Kleinunternehmer (no Vorsteuerabzug, `VST_KEINE`), nor when no line shows a positive rate or a
/// tax (an air ticket without the general rate, § 35 Abs. 2 Satz 4 UStDV; a small-amount invoice
/// with a note on an exemption, § 33 Satz 1 Nr. 4 UStDV). Without possible Vorsteuer the day of the
/// supply decides no period of the Voranmeldung, so nothing is asked for it.
pub fn vorsteuer_possible(f: &Felder, kleinunternehmer: bool) -> bool {
    let positiv = |x: &Option<Feld<Betrag>>| x.as_ref().is_some_and(|x| x.wert > Betrag::ZERO);
    !kleinunternehmer && f.zeilen.iter().any(|z| positiv(&z.steuersatz) || positiv(&z.steuer))
}

/// The list of the check before the close of a year (kb "Belege ohne Buchung am Jahresende",
/// number 6; rule 4, Bilanzierung): a Beleg dated in the year, without a recorded day of the
/// supply, from which no Vorsteuer can arise, with the Belegdatum as the proposal. An
/// Einnahmenüberschussrechnung has no such list (§ 11 Abs. 2 Satz 1 EStG: the day of payment).
pub fn year_end_list<K: Clone>(
    belege: &[(K, NaiveDate, Option<NaiveDate>, bool)],
    beginn: NaiveDate,
    stichtag: NaiveDate,
    bilanzierung: bool,
) -> Vec<(K, NaiveDate)> {
    if !bilanzierung {
        return vec![];
    }
    belege
        .iter()
        .filter(|(_, datum, leistung, vorsteuer)| {
            (beginn..=stichtag).contains(datum) && leistung.is_none() && !vorsteuer
        })
        .map(|(k, datum, _, _)| (k.clone(), *datum))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eingang::Zustand;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }
    fn g<T>(wert: T) -> Option<Feld<T>> {
        Some(Feld {
            wert,
            zustand: Zustand::Gelesen,
        })
    }

    #[test]
    fn the_day_from_what_the_beleg_says() {
        let mut f = Felder {
            belegdatum: g(d("2026-03-10")),
            supply_date_as_invoice_date: g(true),
            ..Default::default()
        };
        let mut e = f.clone();
        from_reading(&mut f, false);
        from_reading(&mut e, true);
        assert_eq!(
            (f.leistungsdatum.map(|x| x.wert), e.leistungsdatum),
            (Some(d("2026-03-10")), None)
        );
        let mut m = Felder {
            belegdatum: g(d("2026-04-02")),
            supply_period: g("2026-03".into()),
            ..Default::default()
        };
        from_reading(&mut m, false);
        assert_eq!(m.leistungsdatum.map(|x| x.wert), Some(d("2026-03-31")));
        let mut s = Felder {
            leistungsdatum: g(d("2026-03-15")),
            supply_from: g(d("2026-03-15")),
            supply_to: g(d("2026-04-14")),
            zeilen: vec![
                Default::default(),
                crate::eingang::ZeileFelder {
                    supply_to: g(d("2026-03-31")),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        from_reading(&mut s, false);
        assert_eq!(
            (
                s.leistungsdatum.map(|x| x.wert),
                s.zeilen[0].leistungsdatum.clone(),
                s.zeilen[1].leistungsdatum.clone().map(|x| x.wert)
            ),
            (Some(d("2026-04-14")), None, Some(d("2026-03-31")))
        );
        assert!(
            time_unit("Wartung, 3 Monate") && time_unit("12,5 Std. Beratung") && !time_unit("Büromaterial, 3 Stück")
        );
        assert!(!time_unit("Monatskalender 2026"));
        assert!(service_category("software_inland") && !service_category("buerobedarf"));
        assert!(prepaid_open(d("2026-04-02"), d("2026-03-28")) && !prepaid_open(d("2026-03-30"), d("2026-03-28")));
    }
}
