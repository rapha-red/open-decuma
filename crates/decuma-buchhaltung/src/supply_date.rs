//! The day of the supply when the Beleg names none (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
//! "Tag der Leistung, wenn der Beleg keinen nennt"; § 14 Abs. 4 Satz 1 Nr. 6 UStG, §§ 31 Abs. 4, 33,
//! 34 UStDV, Abschnitte 14.5 Abs. 16 and 15.2a Abs. 1a UStAE). The day decides the period of the
//! Vorsteuer, so it is never set silently: read from the Beleg (a day, a month, or the statement
//! that it equals the invoice date on an invoice that is no E-Rechnung), else asked with the
//! Belegdatum as the proposal the person confirms.

use chrono::{Datelike, NaiveDate};
use decuma_core::Betrag;
use serde::{Deserialize, Serialize};

use crate::eingang::{Belegart, Feld, Felder};

// Internal: kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag der Leistung", Nummer 3a
/// What the Beleg prints as the time of the supply: the calendar month (its last day is computed) or days.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SupplyPrecision {
    Month,
    Days,
}

/// Whether the period is exactly one calendar month.
pub fn calendar_month(from: NaiveDate, to: NaiveDate) -> bool {
    from.day() == 1 && month_end(&from.format("%Y-%m").to_string()) == Some(to)
}

/// Whether a printed month `YYYY-MM` and a captured period say the same (Nummer 3a, "Gleich sind" and
/// "Nicht gleich sind"; catalog re-eingang-041): the first to the last day of that month of that year.
pub fn same_month(printed: &str, from: NaiveDate, to: NaiveDate) -> bool {
    calendar_month(from, to) && from.format("%Y-%m").to_string() == printed
}

/// The month number of a `supply_period` printed without its year (`--MM`).
pub fn month_without_year(period: &str) -> Option<u32> {
    period
        .strip_prefix("--")
        .filter(|m| m.len() == 2)?
        .parse()
        .ok()
        .filter(|m| (1..=12).contains(m))
}

/// The proposal for a month without its year (Nummer 3a, "Monat ohne Jahr"; catalog re-eingang-042):
/// the latest such month that does not begin after the Belegdatum, the next one for a Beleg that bills
/// in advance. The year is never completed silently.
pub fn month_proposal(month: u32, belegdatum: NaiveDate, in_advance: bool) -> Option<(NaiveDate, NaiveDate)> {
    let first = NaiveDate::from_ymd_opt(belegdatum.year(), month, 1)?;
    let year = belegdatum.year() - i32::from(first > belegdatum) + i32::from(in_advance);
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    Some((first, month_end(&first.format("%Y-%m").to_string())?))
}

/// The proposal for a reading that names a month without its year and no other time of the supply.
pub fn open_month(f: &Felder) -> Option<(NaiveDate, NaiveDate)> {
    if f.leistungsdatum.is_some() {
        return None;
    }
    let month = month_without_year(&f.supply_period.as_ref()?.wert)?;
    month_proposal(month, f.belegdatum.as_ref()?.wert, planned(f))
}

/// The Beleg bills before the supply (an Anzahlungsrechnung, BT-3 386 included): the period it prints is
/// the planned one, no proof that the supply was made (Nummer 3a, "Monat der Vereinnahmung";
/// Abschnitt 14.8 Abs. 4 Satz 3 UStAE; catalog re-eingang-044).
pub fn planned(f: &Felder) -> bool {
    f.advance_invoice.as_ref().is_some_and(|x| x.wert) || f.invoice_type_code.as_ref().is_some_and(|c| c.wert == "386")
}

/// The time of the supply of a reading in one form: first and last day, a single day as both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupplyTime {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// None: the source does not distinguish (a whole month in BT-73 and BT-74).
    pub precision: Option<SupplyPrecision>,
}

impl SupplyTime {
    /// The last day as the Beleg prints it; none when only its month is printed.
    pub fn printed_last_day(&self) -> Option<NaiveDate> {
        (self.precision != Some(SupplyPrecision::Month)).then_some(self.to)
    }
}

pub fn supply_time(f: &Felder) -> Option<SupplyTime> {
    let day = f.leistungsdatum.as_ref().map(|x| x.wert);
    match (&f.supply_from, &f.supply_to) {
        (Some(a), Some(b)) if a.wert <= b.wert => Some(SupplyTime {
            from: a.wert,
            to: b.wert,
            precision: f.supply_precision.as_ref().map(|x| x.wert),
        }),
        _ => day.map(|d| SupplyTime {
            from: d,
            to: d,
            precision: Some(SupplyPrecision::Days),
        }),
    }
}

/// What a stored period says about the supply: one day, a section, or a calendar month that leaves
/// open which of both (Nummer 3a, "Wirkung des Monatsletzten").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Day,
    Section,
    Month,
}

/// `whole_month`: a person's answer; another day than the last one answers it too.
pub fn span(
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    day: Option<NaiveDate>,
    precision: Option<SupplyPrecision>,
    whole_month: Option<bool>,
) -> Span {
    let (Some(a), Some(b)) = (from, to) else {
        return if from.is_some() { Span::Section } else { Span::Day };
    };
    if a == b {
        return Span::Day;
    }
    if !calendar_month(a, b) || precision == Some(SupplyPrecision::Days) {
        return Span::Section;
    }
    match whole_month {
        Some(true) => Span::Section,
        Some(false) => Span::Day,
        None if day.is_some_and(|d| d != b) => Span::Day,
        None => Span::Month,
    }
}

/// [`span`] of stored Belegdaten.
pub(crate) fn stored_span(felder: &serde_json::Value) -> Span {
    let day = |f: &str| felder[f]["wert"].as_str().and_then(|d| d.parse().ok());
    span(
        day("supply_from"),
        day("supply_to"),
        day("leistungsdatum"),
        serde_json::from_value(felder["supply_precision"]["wert"].clone()).ok(),
        felder["whole_month"]["wert"].as_bool(),
    )
}

/// A payment in the printed month of a supply whose tax the recipient owes (Kennzahl 84/85 and 73/74).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonthPayment {
    /// Every day of the month gives the same period.
    Same,
    /// The period of the payment, the earliest one, shown as an assumption: the tax is deducted in full
    /// in the same period, so nothing to pay depends on it.
    Assumed,
    /// The day is asked, the period of the payment is the proposal.
    Ask,
}

/// Nummer 3a, "Wirkung des Monatsletzten" (§ 13b Abs. 2, Abs. 4 Satz 2 UStG; catalog ustva-rc-monat-001 to
/// -003): `last` is the last day of the month, `meldedatum` the deciding day of the line (the invoice, at
/// the latest the end of the following month), `same_period` whether the payment lies in its
/// Voranmeldungszeitraum.
pub fn month_payment(
    regel: &crate::regeln::SchluesselRegel,
    span: Span,
    last: Option<NaiveDate>,
    paid: NaiveDate,
    meldedatum: NaiveDate,
    same_period: bool,
    full_deduction: bool,
) -> MonthPayment {
    let month = |d: NaiveDate| (d.year(), d.month());
    let open = span == Span::Month
        && regel.richtung == "eingang"
        && regel.steuer_schuldet.as_deref() == Some("empfaenger")
        && regel.anzahlung_bei_zahlung
        && regel.meldezeitraum == "rechnung_spaetestens_folgemonat"
        && last.is_some_and(|l| month(l) == month(paid))
        && paid < meldedatum
        && !same_period;
    match (open, full_deduction) {
        (false, _) => MonthPayment::Same,
        (true, true) => MonthPayment::Assumed,
        (true, false) => MonthPayment::Ask,
    }
}

/// Whether something that hangs on the day of the supply changes inside the month (Nummer 3a, "Wechsel im
/// Monat"; catalog re-eingang-043): `changes` are the first days of the new state. A change on the first
/// of the month does not split it.
pub fn month_split(from: NaiveDate, to: NaiveDate, changes: &[NaiveDate]) -> bool {
    changes.iter().any(|d| from < *d && *d <= to)
}

/// [`month_split`] by what the books record with a day: the Kleinunternehmer status, the Organkreis, and
/// the rate of the Steuerschlüssel used.
// ponytail: the seat of the issuer, the certificate of § 13b Abs. 5 UStG, a daily rate and a
// Wirtschaftsjahr that ends inside a month have no dated record; add them here once they have.
pub(crate) async fn changes_inside(
    ctx: &mut decuma_commands::Ctx,
    from: NaiveDate,
    to: NaiveDate,
    keys: &[String],
) -> Result<bool, decuma_commands::Error> {
    let organkreis: Vec<(Option<NaiveDate>, Option<NaiveDate>)> =
        sqlx::query_as("select ab, bis from organkreis_antwort where antwort = 'ja'")
            .fetch_all(ctx.db())
            .await?;
    let days: Vec<NaiveDate> = organkreis
        .into_iter()
        .flat_map(|(ab, bis)| [ab, bis.and_then(|b| b.succ_opt())])
        .flatten()
        .collect();
    if month_split(from, to, &days)
        || crate::regeln::status(ctx, from).await?.kleinunternehmer
            != crate::regeln::status(ctx, to).await?.kleinunternehmer
    {
        return Ok(true);
    }
    let (_, first) = crate::regeln::schluessel(ctx, from).await?;
    let (_, last) = crate::regeln::schluessel(ctx, to).await?;
    let rate = |r: &[crate::regeln::SchluesselRegel], k: &str| r.iter().find(|x| x.schluessel == k).map(|x| x.satz);
    Ok(keys.iter().any(|k| rate(&first, k) != rate(&last, k)))
}

/// The refusal that asks for the day when only the month is printed.
pub(crate) fn day_of_month_error(from: NaiveDate) -> decuma_commands::Error {
    let (month, month_de) = (from.format("%Y-%m"), crate::DE.monat(from));
    crate::validation(
        format!("the Beleg names the month {month} as the time of the supply, and something that hangs on the day changes within it"),
        format!("Der Beleg nennt als Leistungszeitpunkt den Monat {month_de}, und innerhalb dieses Monats ändert sich etwas, das vom Tag abhängt."),
    )
    .next("Give the day of the supply as leistungsdatum (with whole_month false when it was the last day), or whole_month true when the supply covers the whole month.")
    .next_de("Gib den Tag der Leistung an; bei einer Leistung für den ganzen Monat (Miete, Abo, Wartung) bestätige das.")
}

/// The question for a month the Beleg names without its year.
pub(crate) fn open_month_error(n: usize, from: NaiveDate, to: NaiveDate) -> decuma_commands::Error {
    let (month, month_de) = (from.format("%Y-%m"), crate::DE.monat(from));
    crate::validation(
        format!("line {n}: the Beleg names the month of the supply without its year; the year decides the period"),
        format!("Zeile {n}: Der Beleg nennt den Monat der Leistung ohne Jahr; das Jahr bestimmt den Zeitraum."),
    )
    .next(format!("Proposal: {month}. Confirm it (retry_payload), or give the period (supply_from, supply_to) or the day of the supply (leistungsdatum)."))
    .next_de(format!("Vorschlag: {month_de}. Bestätige ihn, oder trag den Tag oder den Zeitraum der Leistung ein."))
    .retry(serde_json::json!({ "belegdaten": { "supply_from": from, "supply_to": to, "supply_precision": "month" } }))
}

/// The assumption shown at the payment and at the Beleg ([`MonthPayment::Assumed`]).
pub(crate) fn assumed_period_text(paid: NaiveDate) -> (String, String) {
    (
        format!(
            "The Beleg names only the month of the supply. The tax you owe on what was paid on {paid} is declared in the period of this payment (assumption); it is deducted in the same period. If the supply was made before the payment, give its day at the Beleg."
        ),
        format!(
            "Der Beleg nennt nur den Monat der Leistung. Die Steuer, die du auf die Zahlung vom {} schuldest, steht im Zeitraum dieser Zahlung (Annahme); sie wird im selben Zeitraum abgezogen. Lag die Leistung vor der Zahlung, trag ihren Tag am Beleg ein.",
            crate::DE.tag(paid)
        ),
    )
}

/// The question a payment in the printed month raises without a full deduction ([`MonthPayment::Ask`]).
pub(crate) fn month_payment_error(paid: NaiveDate, last: NaiveDate) -> decuma_commands::Error {
    let (month, month_de) = (last.format("%Y-%m"), crate::DE.monat(last));
    crate::validation(
        format!("paid on {paid}; the Beleg names only the month {month}, and you do not deduct the tax you owe in full: whether the supply was made after this payment decides its period (§ 13b Abs. 4 Satz 2 UStG)"),
        format!("Bezahlt am {}; der Beleg nennt nur den Monat {month_de}, und du ziehst die geschuldete Steuer nicht voll ab: Ob die Leistung nach dieser Zahlung erbracht wurde, bestimmt ihren Zeitraum (§ 13b Abs. 4 Satz 2 UStG).", crate::DE.tag(paid)),
    )
    .next(format!("Proposal: the period of the payment ({}). Give the time of the supply with whole_month true when it covers the whole month, else its day as leistungsdatum (and whole_month false when that is the last day): in the capture itself while it is not booked (buchung.record), else by beleg_data.correct with korrektur_buchen and then recording the payment again.", paid.format("%Y-%m")))
    .next_de(format!("Vorschlag: der Zeitraum der Zahlung ({}). Gib am Beleg an, ob die Leistung den ganzen Monat betrifft, oder den Tag der Leistung, und ordne die Zahlung danach erneut zu.", crate::DE.monat(paid)))
}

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
///
/// A printed month fills the period with its first and last day and keeps the precision `month`
/// (Nummer 3a); printed days are never turned into a month. A month without its year stays open
/// ([`open_month`]).
pub fn from_reading(f: &mut Felder, e_invoice: bool) {
    f.whole_month = None;
    if let Some(m) = f.supply_period.clone()
        && let Some(last) = month_end(&m.wert)
        && f.leistungsdatum.as_ref().is_none_or(|d| d.wert == last)
        && match (&f.supply_from, &f.supply_to) {
            (None, None) => {
                f.zeilen.is_empty()
                    || f.zeilen
                        .iter()
                        .any(|z| z.leistungsdatum.is_none() && z.supply_to.is_none())
            }
            (Some(a), Some(b)) => same_month(&m.wert, a.wert, b.wert),
            _ => false,
        }
    {
        let day = |wert| {
            Some(Feld {
                wert,
                zustand: m.zustand,
            })
        };
        f.supply_from = day(last.with_day(1).unwrap_or(last));
        f.supply_to = day(last);
        f.supply_precision.get_or_insert(Feld {
            wert: SupplyPrecision::Month,
            zustand: m.zustand,
        });
    }
    if f.supply_precision.is_none()
        && let (Some(a), Some(b)) = (&f.supply_from, &f.supply_to)
        && !calendar_month(a.wert, b.wert)
    {
        f.supply_precision = Some(Feld {
            wert: SupplyPrecision::Days,
            zustand: a.zustand.max(b.zustand),
        });
    }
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
/// (kb Nummer 1c, "Ware oder sonstige Leistung": software, telephone, rent, advice, advertising;
/// carriage and lodging of a trip, kb einkommensteuer/reisekosten-als-betriebsausgabe.md).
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
        "reise",
        "hotel",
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

/// Whether a record says that its period is billed by time or the kilowatt hour: by the units of an E-Rechnung, else by
/// what is printed. A record that says nothing of it does not.
pub fn billed_by_time(f: &Felder) -> bool {
    match f.units.as_deref() {
        Some(u) if !u.is_empty() => supply_kind(None, u) == SupplyKind::LastDay,
        _ if !f.positions.is_empty() => f.positions.iter().all(|p| time_unit(&p.text.wert)),
        _ => f.leistung.as_ref().is_some_and(|l| time_unit(&l.wert)),
    }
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

    /// Nummer 3a: what a stored period leaves open, and the changes that split a month
    /// (re-eingang-043, numbers 1, 3, 4, 5, 9 and 10).
    #[test]
    fn a_printed_month_is_open_until_the_day_or_the_whole_month_is_said() {
        use SupplyPrecision::*;
        let (a, b) = (d("2026-06-01"), d("2026-06-30"));
        let s = |day: &str, p, w| span(Some(a), Some(b), Some(d(day)), p, w);
        assert_eq!(s("2026-06-30", Some(Month), None), Span::Month);
        assert_eq!(s("2026-06-30", None, None), Span::Month);
        assert_eq!(s("2026-06-30", Some(Days), None), Span::Section);
        assert_eq!(s("2026-06-30", Some(Month), Some(true)), Span::Section);
        assert_eq!(s("2026-06-30", Some(Month), Some(false)), Span::Day);
        assert_eq!(s("2026-06-05", Some(Month), None), Span::Day);
        assert_eq!(
            span(Some(a), Some(d("2026-06-29")), None, Some(Month), None),
            Span::Section
        );
        assert!(month_split(a, b, &[d("2026-06-15")]) && month_split(a, b, &[b]));
        assert!(!month_split(a, b, &[a, d("2026-07-01")]));
        // Printed days stay days, a contradicting month does not win.
        let mut f = Felder {
            supply_period: g("2026-06".into()),
            supply_from: g(a),
            supply_to: g(d("2026-06-29")),
            whole_month: g(true),
            ..Default::default()
        };
        from_reading(&mut f, false);
        assert_eq!(
            (
                f.supply_to.map(|x| x.wert),
                f.supply_precision.map(|x| x.wert),
                f.whole_month
            ),
            (Some(d("2026-06-29")), Some(Days), None)
        );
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
        assert!(
            service_category("software_inland")
                && service_category("hotel_uebernachtung")
                && !service_category("buerobedarf")
        );
        assert!(prepaid_open(d("2026-04-02"), d("2026-03-28")) && !prepaid_open(d("2026-03-30"), d("2026-03-28")));
    }
}
