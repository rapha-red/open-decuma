//! Payment providers (Zahlungsdienstleister): master data with a person's answer about the contract,
//! which decides the day a payment through the provider is received, the marker of a bank credit as a
//! provider's payout, and the question how the provider's fee is taxed.
//!
//! kb umsatzsteuer/soll-und-istversteuerung.md, "Vereinnahmung über Zahlungsdienstleister und
//! Marktplätze" (Regeln 1 to 8; § 13 Abs. 1 Nr. 1 Buchst. b UStG, Abschnitt 17.1 Abs. 6 Satz 2 UStAE,
//! BFH XI R 15/22): a provider that collects for the Unternehmer: the day the customer's payment
//! arrived there; a bought claim: the day is asked; a platform that is the customer: its payment.
//! Nothing is chosen: the answer assesses a contract, every answer is kept, the newest counts.
//! The day matters for a supply under Istversteuerung, and under Sollversteuerung for a payment before the
//! supply or beyond it (Regeln 11 and 12; § 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG): it is asked when the
//! possible days lead to different Voranmeldungszeiträume. A claim sold to a buyer who bears the risk: the
//! customer's payment to the buyer, under Istversteuerung also for a supply made (Regel 3; BFH V R 15/09).
//! kb umsatzsteuer/saas-erloese-und-stripe.md, "Ergebnis": the fee of a provider seated in another
//! EU member state is its own Eingangsleistung, tax-free under § 4 Nr. 8 Buchst. d UStG (no entry)
//! or taxable with § 13b Abs. 1 UStG (Kennzahl 46, 47 and 67); the provider's statement decides, and
//! until it is classified it stays open with a Rückfrage (catalog ustva-rc-zahlungsgebuehr-001).

use std::collections::HashMap;

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::eingang::{self, Leer};
use crate::journal::{self, Basis, Neu, Seite};
use crate::regeln::{self, Tage};
use crate::{DE, betrieb, not_found, validation};

/// Rückfrage: what the contract with a provider says (answers: [`ProviderContract`]).
pub const CONTRACT_QUESTION: &str = "payment_provider_contract";
/// Rückfrage: whether customers ever pay through a provider before the supply (Sollversteuerung, Regel 11).
pub const BEFORE_SUPPLY_QUESTION: &str = "payment_before_supply";
/// Rückfrage: how the fee of a provider in another EU member state is taxed.
pub const GEBUEHR_RUECKFRAGE: &str = "provider_fee";

/// A fee of a payment provider, a platform or intermediary, or a bank at 7 percent is refused
/// (catalog ustva-rc-satz-002, ustva-rc-satz-003; kb accounting/umsatzsteuer-faelle.md,
/// "Zahlungsstrom über einen Zahlungsdienstleister", Steuersatz der Gebühr): § 12 Abs. 2 UStG reduces
/// no payment, billing, fraud detection or intermediary service (Nr. 11 only the letting itself), so
/// the tax, also the one owed under § 13b, is 19 percent (§ 12 Abs. 1 UStG) or the service is
/// tax-free, never 7. The Kategorie says what the fee is (`payment_or_platform_fee` of the rule
/// data), not the provider. Line `n` of a capture with the rate `satz` or the key `schluessel` the
/// person stated.
pub fn gebuehr_satz_pruefen(
    n: usize,
    gebuehr: bool,
    satz: Option<Betrag>,
    schluessel: Option<&str>,
) -> Result<(), Error> {
    let sieben = satz == Some(Betrag::from(7)) || schluessel.is_some_and(|s| s.ends_with("_7"));
    if !(gebuehr && sieben) {
        return Ok(());
    }
    Err(validation(
        format!("line {n}: a fee of a payment provider, a platform or intermediary, or a bank is never taxed at 7 percent, also not when you owe the tax (§ 13b UStG): § 12 Abs. 2 UStG reduces no payment, billing, fraud detection or intermediary service"),
        format!("Zeile {n}: Eine Gebühr eines Zahlungsdienstleisters, einer Plattform oder eines Vermittlers oder einer Bank hat nie 7 Prozent, auch nicht, wenn du die Steuer schuldest (§ 13b UStG): § 12 Abs. 2 UStG ermäßigt keine Zahlungs-, Abrechnungs-, Betrugserkennungs- oder Vermittlungsleistung."),
    )
    .next("Check on the provider's statement what the service is: a taxable service with 19 percent, or a tax-free payment service (rate 0); then record the line with that rate and keep the statement as the Beleg.")
    .next_de("Prüfe auf der Abrechnung des Anbieters, welche Leistung es ist: steuerpflichtig mit 19 Prozent oder steuerfreie Zahlungsleistung (Satz 0); erfasse die Zeile dann mit diesem Satz und lege die Abrechnung als Beleg ab."))
}

/// What the contract with a payment provider says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderContract {
    /// The provider collects the payments for the Unternehmer.
    Collects,
    /// The provider buys the claims (factoring).
    BuysClaim,
    /// The platform is the customer itself (buys in its own name).
    PlatformIsCustomer,
}

impl ProviderContract {
    const ANSWERS: [&'static str; 3] = ["collects", "buys_claim", "platform_is_customer"];
    fn as_str(self) -> &'static str {
        Self::ANSWERS[self as usize]
    }
    fn aus(s: &str) -> Option<Self> {
        serde_json::from_value(json!(s)).ok()
    }
}

/// What persons said about a provider, the newest of each.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Terms {
    pub contract: Option<ProviderContract>,
    /// Customers never pay there before the supply (Regel 11).
    pub never_before_supply: Option<bool>,
    /// The first day of the connection to the provider: no payment there before it (Regel 9).
    pub connected_since: Option<NaiveDate>,
    /// A buyer of claims bears the risk of default (Abschnitt 13.1 Abs. 4 and 5 UStAE).
    pub buyer_bears_risk: Option<bool>,
    /// Every supply performed under Istversteuerung up to this day is recorded (Regel 11).
    pub ist_recorded_until: Option<NaiveDate>,
}

/// A supply a payment is for: a line of a Posten with own tax.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Supply {
    /// The day it was performed; none for an Anzahlung requested.
    pub day: Option<NaiveDate>,
    /// The tax arises with the receipt whenever it is: Istversteuerung on the day of the supply, an
    /// Anzahlung requested, an excess over the gross.
    pub on_receipt: bool,
    /// The last day before the supply on which the Mandant was a Kleinunternehmer.
    pub ku_until: Option<NaiveDate>,
}

/// Days from and to; none: without a bound.
pub type Days = (Option<NaiveDate>, Option<NaiveDate>);

/// The Voranmeldungszeitraum that holds a day.
pub type PeriodOf<'a> = &'a dyn Fn(NaiveDate) -> (NaiveDate, NaiveDate);

/// As what a payment counts: as turnover, as Nachsteuer (Kennzahl 65), or in a period asked for an advance received
/// as a Kleinunternehmer (kb kleinunternehmer-19-ustg.md, "Anzahlung vor dem Übergang zur Regelbesteuerung", Nr. 4).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Landing {
    Turnover,
    Nachsteuer,
    Asked,
}

impl Supply {
    /// The day whose period a payment on `t` counts in (Regeln 11 and 12): its own day when the tax arises
    /// with the receipt or the payment comes before the supply, else the day of the supply; received as a
    /// Kleinunternehmer before it, the day of the supply.
    pub fn counts(&self, t: NaiveDate) -> NaiveDate {
        match self.day {
            Some(d) if self.ku_until.is_some_and(|u| t <= u) || !self.on_receipt && t >= d => d,
            _ => t,
        }
    }
    fn landing(&self, t: NaiveDate) -> Landing {
        match self.day.filter(|_| self.ku_until.is_some_and(|u| t <= u)) {
            Some(d) if t.year() < d.year() => Landing::Nachsteuer,
            Some(_) if self.on_receipt => Landing::Asked,
            _ => Landing::Turnover,
        }
    }
    fn lands(&self, t: NaiveDate, period: PeriodOf) -> ((NaiveDate, NaiveDate), Landing) {
        (period(self.counts(t)), self.landing(t))
    }
    /// The days the possible days of the payment count with, and as what.
    pub fn led(&self, (from, to): Days) -> Vec<(Days, Landing)> {
        let mut out = vec![];
        let mut from = from;
        if let (Some(day), Some(until)) = (self.day, self.ku_until) {
            // Under § 19: the earlier calendar years, and the year of the supply.
            let year = NaiveDate::from_ymd_opt(day.year(), 1, 1).unwrap_or(day);
            for (first, last) in [(None, year.pred_opt().map(|x| x.min(until))), (Some(year), Some(until))] {
                let (first, last) = (first.max(from), last.into_iter().chain(to).min());
                if let Some(last) = last.filter(|l| first.is_none_or(|f| f <= *l)) {
                    out.push(((Some(day), Some(day)), self.landing(last)));
                }
            }
            if to.is_some_and(|t| t <= until) {
                return out;
            }
            from = from.max(until.succ_opt());
        }
        let to = match to {
            Some(t) => Some(self.counts(t)),
            None => self.day.filter(|_| !self.on_receipt),
        };
        out.push(((from.map(|t| self.counts(t)), to), Landing::Turnover));
        out
    }
}

fn one_period(parts: &[(Days, Landing)], period: PeriodOf) -> bool {
    let to = |((from, to), l): &(Days, Landing)| match (from, to) {
        (Some(a), Some(b)) if period(*a) == period(*b) => Some((period(*a), *l)),
        _ => None,
    };
    let first = parts.first().and_then(to);
    first.is_some() && parts.iter().all(|p| to(p) == first)
}

impl Terms {
    /// The first possible day of a payment for a payout: the start of the connection, or the day of a
    /// supply no customer pays before. A payout credited before the supply contradicts the statement or is
    /// an advance of the provider: it says nothing about that one (Regel 11).
    fn earliest(&self, d: &PayoutDays, s: &Supply) -> Option<NaiveDate> {
        let since = self.connected_since.map(|x| x.min(d.credit));
        let supply = s
            .day
            .filter(|x| self.never_before_supply == Some(true) && d.credit >= *x);
        let unpaid = d.not_paid_until.and_then(|x| x.succ_opt());
        since.max(supply).max(unpaid)
    }
    /// The claim was sold to a buyer who bears the risk: the customer's payment to the buyer is the receipt, never
    /// the purchase price (Regel 3; BFH V R 15/09, V B 123/09, Abschnitt 13.1 Abs. 4 and 5 UStAE). For a supply
    /// made under Sollversteuerung it decides nothing ([`Supply::counts`]).
    fn sold(&self) -> bool {
        self.contract == Some(ProviderContract::BuysClaim) && self.buyer_bears_risk == Some(true)
    }
    /// The possible days of receipt of a payment for the supply, without a stated day (Regeln 3, 4, 9 to 12).
    pub fn possible(&self, d: &PayoutDays, s: &Supply) -> Days {
        use ProviderContract::*;
        let first = self.earliest(d, s);
        match (self.contract, d.customer_paid_on) {
            (Some(PlatformIsCustomer), _) => (Some(d.credit), Some(d.credit)),
            (Some(Collects), Some(p)) if p <= d.credit => (Some(p), Some(p)),
            (_, Some(p)) if self.sold() => (Some(p), Some(p)),
            (_, Some(p)) => (Some(p.min(d.credit)), Some(p.max(d.credit))),
            (_, None) if self.sold() => (first, s.day.filter(|_| !s.on_receipt)),
            (_, None) if d.advance.is_some() => (Some(d.credit), d.advance.and_then(|a| a.customer_paid_on)),
            (Some(BuysClaim), None) => (first, None),
            (_, None) => (first, Some(d.credit)),
        }
    }
    /// The possible days lead each supply to one period: the day is not asked.
    pub fn settled(&self, d: &PayoutDays, supplies: &[Supply], period: PeriodOf) -> bool {
        supplies.iter().all(|s| one_period(&s.led(self.possible(d, s)), period))
    }
    /// The days a payout not linked may have been paid on; none: it holds no period. `receipt`: it may pay a
    /// supply under Istversteuerung, which the statement never releases (Regel 11, catalog ustva-ist-017).
    pub fn unlinked(&self, credit: NaiveDate, receipt: bool) -> Option<Days> {
        let released = self.contract == Some(ProviderContract::PlatformIsCustomer)
            || self.never_before_supply == Some(true) && !receipt;
        (!released).then_some((self.connected_since.map(|x| x.min(credit)), Some(credit)))
    }
}

/// Where the provider is seated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Seat {
    Inland,
    /// Another member state of the EU.
    Eu,
    Drittland,
}

impl Seat {
    fn as_str(self) -> &'static str {
        match self {
            Seat::Inland => "inland",
            Seat::Eu => "eu",
            Seat::Drittland => "drittland",
        }
    }
}

/// An answer about the contract.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct ContractAnswer {
    pub contract: ProviderContract,
    pub answered_at: DateTime<Utc>,
}

/// A payout linked to its payments on the day it was credited, while the contract counts another
/// day (or is open): the day of each payment is taken from the provider's report.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct PayoutToReview {
    pub bank_transaction_id: Uuid,
    /// The day it counted as received so far.
    pub counted_on: NaiveDate,
    pub amount: Betrag,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct PaymentProvider {
    pub payment_provider_id: Uuid,
    pub name: String,
    pub seat: Seat,
    /// Null until a person answered (payment_provider.set_contract or the Rückfrage).
    pub contract: Option<ProviderContract>,
    /// Every answer, the newest last.
    pub contract_answers: Vec<ContractAnswer>,
    /// Customers never pay through it before the supply; null: not answered.
    pub never_before_supply: Option<bool>,
    /// The first day of the connection: no customer paid through it before.
    pub connected_since: Option<NaiveDate>,
    /// buys_claim: the buyer bears the risk of default.
    pub buyer_bears_risk: Option<bool>,
    /// Every supply performed under Istversteuerung up to this day is recorded, as a person confirmed.
    pub ist_supplies_recorded_until: Option<NaiveDate>,
    /// Payouts whose payments still count on another day than the contract says.
    pub payouts_to_review: Vec<PayoutToReview>,
    /// The transmitted Voranmeldungen these payouts may have changed; nothing is corrected by itself.
    pub filed_periods: Vec<String>,
    pub created_at: DateTime<Utc>,
}

impl PaymentProvider {
    pub(crate) fn terms(&self) -> Terms {
        Terms {
            contract: self.contract,
            never_before_supply: self.never_before_supply,
            connected_since: self.connected_since,
            buyer_bears_risk: self.buyer_bears_risk,
            ist_recorded_until: self.ist_supplies_recorded_until,
        }
    }
}

type Line = (Uuid, String, String, Option<String>, DateTime<Utc>);

const SQL: &str = "select id, name, sitz, vereinnahmung, angelegt_am from zahlungsdienstleister";

async fn aus_zeile(ctx: &mut Ctx, z: Line) -> Result<PaymentProvider, Error> {
    let answers: Vec<(String, DateTime<Utc>)> = sqlx::query_as(
        "select contract, answered_at from zahlungsdienstleister_vertrag where zahlungsdienstleister_id = $1 order by nr",
    )
    .bind(z.0)
    .fetch_all(ctx.db())
    .await?;
    let contract_answers: Vec<ContractAnswer> = answers
        .into_iter()
        .filter_map(|(c, answered_at)| {
            ProviderContract::aus(&c).map(|contract| ContractAnswer { contract, answered_at })
        })
        .collect();
    // An answer "customer_payment" recorded before the contract question is the day of a provider
    // that collects; "available_balance" and "bank_credit" are asked again (Regel 8).
    let contract = contract_answers
        .last()
        .map(|a| a.contract)
        .or((z.3.as_deref() == Some("customer_payment")).then_some(ProviderContract::Collects));
    type Facts = (Option<bool>, Option<NaiveDate>, Option<bool>, Option<NaiveDate>);
    let (never_before_supply, connected_since, buyer_bears_risk, ist_supplies_recorded_until): Facts = sqlx::query_as(
        "select never_before_supply, connected_since, buyer_bears_risk, ist_supplies_recorded_until from provider_facts
         where zahlungsdienstleister_id = $1 order by nr desc limit 1",
    )
    .bind(z.0)
    .fetch_optional(ctx.db())
    .await?
    .unwrap_or_default();
    let mut p = PaymentProvider {
        payment_provider_id: z.0,
        name: z.1,
        seat: serde_json::from_value(json!(z.2)).unwrap_or(Seat::Inland),
        contract,
        contract_answers,
        never_before_supply,
        connected_since,
        buyer_bears_risk,
        ist_supplies_recorded_until,
        payouts_to_review: vec![],
        filed_periods: vec![],
        created_at: z.4,
    };
    for o in unsettled(ctx, Some(p.payment_provider_id)).await? {
        if let Some(amount) = o.linked.filter(|_| !o.statement_open) {
            p.payouts_to_review.push(PayoutToReview {
                bank_transaction_id: o.umsatz_id,
                counted_on: o.credit,
                amount,
            });
        }
    }
    // No source bounds how long a provider holds a payment: every transmitted period up to the credit.
    if let Some(last) = p.payouts_to_review.iter().map(|x| x.counted_on).max() {
        p.filed_periods = sqlx::query_scalar(
            "select u.meldung from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
             where u.meldungsart = 'umsatzsteuer_voranmeldung' and u.von <= $1 group by u.meldung, u.von order by u.von",
        )
        .bind(last)
        .fetch_all(ctx.db())
        .await?;
    }
    Ok(p)
}

pub(crate) async fn lesen(ctx: &mut Ctx, id: Uuid) -> Result<PaymentProvider, Error> {
    let z: Option<Line> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SQL} where id = $1")))
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    match z {
        Some(z) => aus_zeile(ctx, z).await,
        None => Err(not_found("payment provider", "Dieser Zahlungsdienstleister")),
    }
}

/// The provider whose payout a Bankumsatz is, if it is marked as one.
pub(crate) async fn der_auszahlung(ctx: &mut Ctx, umsatz: Uuid) -> Result<Option<PaymentProvider>, Error> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "select coalesce(m.zahlungsdienstleister_id, a.zahlungsdienstleister_id) from auszahlung a
         left join lateral (select * from payout_mark x where x.umsatz_id = a.umsatz_id order by x.nr desc limit 1) m on true
         where a.umsatz_id = $1 and coalesce(m.marked, true)",
    )
    .bind(umsatz)
    .fetch_optional(ctx.db())
    .await?;
    match id {
        Some(id) => Ok(Some(lesen(ctx, id).await?)),
        None => Ok(None),
    }
}

/// The item of a confirmation of a provider's payments: what it releases, the revenue of the
/// period received through the provider (its payments recorded at a provider, its payouts credited
/// in the period and not linked). Payouts credited later do not reduce it. Nothing found while
/// the period still waits for the confirmation is not known (fail closed: a major decision).
async fn released_by_confirmation(ctx: &mut Ctx, p: &ConfirmPaymentsPayload) -> Result<(), Error> {
    // ponytail: a payment recorded at a provider names no provider, so every provider's payments of
    // the period count; a column on zahlung if a Mandant uses several providers.
    let sum: Betrag = sqlx::query_scalar(
        "select coalesce((select sum(abs(z.betrag)) from zahlung z where z.weg = 'payment_provider' and z.datum between $2 and $3
                            and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)), 0)
              + coalesce((select sum(abs(u.betrag)) from auszahlung a join bankumsatz u on u.id = a.umsatz_id
                            left join lateral (select * from payout_mark x where x.umsatz_id = a.umsatz_id order by x.nr desc limit 1) m on true
                           where coalesce(m.zahlungsdienstleister_id, a.zahlungsdienstleister_id) = $1 and coalesce(m.marked, true)
                             and u.buchungstag between $2 and $3
                             and not exists (select 1 from zuordnung o where o.umsatz_id = u.id
                                               and not exists (select 1 from zuordnung_loesung l where l.zuordnung_id = o.id))), 0)",
    )
    .bind(p.payment_provider_id)
    .bind(p.first_day)
    .bind(p.last_day)
    .fetch_one(ctx.db())
    .await?;
    let waits = payments_complete(ctx, p.first_day, p.last_day)
        .await?
        .iter()
        .any(|(id, _, done)| *id == p.payment_provider_id && !done);
    let amount = if sum.is_zero() && waits { None } else { Some(sum) };
    ctx.decision_item(format!("payments {} to {}", p.first_day, p.last_day), amount);
    Ok(())
}

/// The item of a decision about a payout: its amount, named by id (it may be a payroll line).
async fn payout_item(ctx: &mut Ctx, umsatz: Uuid) -> Result<(), Error> {
    let amount: Option<Betrag> = sqlx::query_scalar("select betrag from bankumsatz where id = $1")
        .bind(umsatz)
        .fetch_optional(ctx.db())
        .await?;
    ctx.decision_item(format!("Bankumsatz {umsatz}"), amount);
    Ok(())
}

/// A payout whose payments may count in another period than they do.
pub struct Unsettled {
    pub umsatz_id: Uuid,
    pub credit: NaiveDate,
    /// The amount, when it is linked; none while it is not.
    pub linked: Option<Betrag>,
    /// The contract is answered; only the day is missing.
    pub contract_known: bool,
    /// The statement whether customers ever pay before the supply is not given and would settle it.
    pub statement_open: bool,
    /// The days its payments may count with.
    pub days: Vec<Days>,
    pub advance: Option<Advance>,
    /// A person stated that the customers have not paid up to this day (a sold claim, Regel 3).
    pub not_paid_until: Option<NaiveDate>,
    /// Only the confirmation is missing that every supply under Istversteuerung up to this day is recorded.
    pub ist_unconfirmed: Option<NaiveDate>,
    pub payment_provider_id: Uuid,
    pub provider_name: String,
}

/// A payout credited before its customer payments arrived at the provider (or that may be: a bought
/// claim), with the day they arrived, when known.
#[derive(Clone, Copy, Debug)]
pub struct Advance {
    pub customer_paid_on: Option<NaiveDate>,
}

impl Unsettled {
    /// Whether a period not transmitted yet waits for this payout (kb soll-und-istversteuerung.md,
    /// "Vereinnahmung über Zahlungsdienstleister und Marktplätze", Regeln 4, 9 to 12: product rules;
    /// a transmitted period is never blocked, Regel 7 corrects it). `complete`: the provider's report
    /// of the whole period is recorded, or a person confirmed it.
    pub fn holds(&self, von: NaiveDate, bis: NaiveDate, complete: bool) -> bool {
        if self.not_paid_until.is_some_and(|d| bis <= d) {
            return false;
        }
        if let Some(a) = self.advance
            && bis >= self.credit
            && a.customer_paid_on.is_none_or(|d| von <= d)
        {
            return true;
        }
        let within = self
            .days
            .iter()
            .any(|(from, to)| from.is_none_or(|d| d <= bis) && to.is_none_or(|d| von <= d));
        // A payout linked on the day of its credit is assigned: no report settles its day (Regel 9).
        within && !(complete && self.contract_known && self.linked.is_none())
    }
}

/// The master data that decide the period of a payment, read once.
struct Tax {
    stand: Vec<(String, NaiveDate, serde_json::Value)>,
    /// Keys with own tax per version of the rule data; whether an earlier payment moves it.
    keys: HashMap<NaiveDate, HashMap<String, bool>>,
    /// An open Posten over a supply under Istversteuerung; none: not read yet.
    ist_open: Option<bool>,
}

/// Whether a credit not linked may pay a supply under Istversteuerung.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Receipt {
    No,
    Yes,
    /// Only because no person confirmed that every such supply up to the day is recorded.
    Unconfirmed(NaiveDate),
}

/// Whether a credit not linked may pay a supply under Istversteuerung (Regel 11, catalog ustva-ist-019): under
/// Istversteuerung (`last`, the last day under it, is the credit), while the period of that day is not filed, with an
/// `open` Posten dated under it (its tax counts on payment, whatever is filed: a filed period is corrected, Regel 7),
/// and until a person confirmed that every supply of that time is recorded. Never under Istversteuerung: no.
pub fn may_pay_ist(
    last: Option<NaiveDate>,
    credit: NaiveDate,
    filed: bool,
    open: bool,
    confirmed: Option<NaiveDate>,
) -> Receipt {
    match last {
        None => Receipt::No,
        Some(d) if d == credit || !filed || open => Receipt::Yes,
        Some(d) if confirmed.is_some_and(|c| c >= d) => Receipt::No,
        Some(d) => Receipt::Unconfirmed(d),
    }
}

impl Tax {
    async fn load(ctx: &mut Ctx) -> Result<Tax, Error> {
        let stand = sqlx::query_as(
            "select feld, gueltig_ab, wert from stammdaten_stand
             where feld in ('besteuerungsart', 'kleinunternehmer', 'voranmeldungszeitraum') order by gueltig_ab desc",
        )
        .fetch_all(ctx.db())
        .await?;
        Ok(Tax {
            stand,
            keys: HashMap::new(),
            ist_open: None,
        })
    }
    fn at(&self, field: &str, day: NaiveDate) -> Option<&serde_json::Value> {
        self.stand
            .iter()
            .find(|(f, ab, _)| f == field && *ab <= day)
            .map(|(_, _, w)| w)
    }
    /// The last day before `day` on which the Mandant was a Kleinunternehmer.
    fn ku_until(&self, day: NaiveDate) -> Option<NaiveDate> {
        let before = |ab: &NaiveDate| ab.pred_opt().is_some_and(|d| self.exempt(d));
        let changes = self
            .stand
            .iter()
            .filter(|(f, ab, _)| f == "kleinunternehmer" && *ab <= day);
        changes
            .map(|(_, ab, _)| *ab)
            .find(|ab| before(ab) && !self.exempt(*ab))
            .and_then(|ab| ab.pred_opt())
    }
    fn exempt(&self, day: NaiveDate) -> bool {
        self.at("kleinunternehmer", day).and_then(|v| v.as_bool()) == Some(true)
    }
    /// Istversteuerung of a Mandant that is no Kleinunternehmer on that day.
    fn ist(&self, day: NaiveDate) -> bool {
        self.at("besteuerungsart", day).and_then(|v| v.as_str()) == Some("ist") && !self.exempt(day)
    }
    /// The last day under Istversteuerung up to `credit` (a change of the Besteuerungsart before it; no fixed
    /// distance, kb Regel 9); none: never.
    fn last_ist(&self, credit: NaiveDate) -> Option<NaiveDate> {
        let changes = self
            .stand
            .iter()
            .filter(|(f, ab, _)| f != "voranmeldungszeitraum" && *ab <= credit);
        std::iter::once(credit)
            .chain(changes.filter_map(|(_, ab, _)| ab.pred_opt()))
            .find(|d| self.ist(*d))
    }
    /// The Voranmeldungszeitraum that holds `day`; without one the calendar year.
    fn period(&self, day: NaiveDate) -> (NaiveDate, NaiveDate) {
        let vaz = |d: NaiveDate| {
            self.at("voranmeldungszeitraum", d)
                .and_then(|w| serde_json::from_value(w.clone()).ok())
        };
        let year = |m, d| NaiveDate::from_ymd_opt(day.year(), m, d).unwrap_or(day);
        decuma_mandant::fristen::zeitraeume(day.year(), vaz)
            .into_iter()
            .find(|z| z.von <= day && day <= z.bis)
            .map_or((year(1, 1), year(12, 31)), |z| (z.von, z.bis))
    }
    /// The supplies of Posten or Buchungen: each line with own tax on its own day, also one whose header names
    /// another; without such a line, the header under Istversteuerung. An Anzahlungsrechnung with tax counts
    /// with its receipt.
    async fn supplies(&mut self, ctx: &mut Ctx, ids: &[Uuid]) -> Result<HashMap<Uuid, Vec<Supply>>, Error> {
        let lines: Vec<(Uuid, NaiveDate, String, NaiveDate)> = sqlx::query_as(
            "select distinct buchung_id, coalesce(leistung_meldedatum, meldedatum), steuerschluessel, steuerschluessel_ab
             from buchungszeile where buchung_id = any($1) and steuerschluessel is not null and steuerschluessel_ab is not null
               and coalesce(leistung_meldedatum, meldedatum) is not null and rolle in ('basis', 'steuer')",
        )
        .bind(ids)
        .fetch_all(ctx.db())
        .await?;
        let mut out: HashMap<Uuid, Vec<Supply>> = HashMap::new();
        for (id, day, key, ab) in lines {
            if let std::collections::hash_map::Entry::Vacant(e) = self.keys.entry(ab) {
                let (_, rules) = regeln::schluessel(ctx, ab).await?;
                let own = rules.into_iter().filter(|r| r.eigene_steuer());
                e.insert(own.map(|r| (r.schluessel, r.anzahlung_bei_zahlung)).collect());
            }
            let on_receipt = self.ist(day);
            if let Some(advance) = self.keys[&ab].get(&key)
                && (on_receipt || *advance && !self.exempt(day))
            {
                out.entry(id).or_default().push(Supply {
                    day: Some(day),
                    on_receipt,
                    ku_until: self.ku_until(day),
                });
            }
        }
        let headers: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
            "select b.id, coalesce((select (d.felder->'leistungsdatum'->>'wert')::date from buchung_beleg g join belegdaten d on d.beleg_id = g.beleg_id
               where g.buchung_id = b.id order by d.nr desc limit 1), b.datum) from buchung b where b.id = any($1)",
        )
        .bind(ids)
        .fetch_all(ctx.db())
        .await?;
        for (id, day) in headers {
            if self.ist(day) {
                out.entry(id).or_insert_with(|| {
                    vec![Supply {
                        day: Some(day),
                        on_receipt: true,
                        ku_until: None,
                    }]
                });
            }
        }
        let requested: Vec<(Uuid, serde_json::Value)> =
            sqlx::query_as("select id, positionen from rechnung where id = any($1) and art = 'anzahlung'")
                .bind(ids)
                .fetch_all(ctx.db())
                .await?;
        for (id, positions) in requested {
            let positions: Vec<crate::rechnung::Position> =
                serde_json::from_value(positions).map_err(crate::internal)?;
            if !crate::rechnung::summen(&positions).steuer.is_empty() {
                out.insert(
                    id,
                    vec![Supply {
                        day: None,
                        on_receipt: true,
                        ku_until: None,
                    }],
                );
            }
        }
        Ok(out)
    }
}

/// Whether the period has a day under Istversteuerung of a Mandant that is no Kleinunternehmer.
pub async fn ist_in(ctx: &mut Ctx, von: NaiveDate, bis: NaiveDate) -> Result<bool, Error> {
    let tax = Tax::load(ctx).await?;
    Ok(tax.ist(von) || tax.ist(bis))
}

/// Whether own turnover of the period is taxed: the Mandant is no Kleinunternehmer on a day of it.
pub async fn taxed_in(ctx: &mut Ctx, von: NaiveDate, bis: NaiveDate) -> Result<bool, Error> {
    let tax = Tax::load(ctx).await?;
    Ok(!tax.exempt(von) || !tax.exempt(bis))
}

/// [`may_pay_ist`] of a credit; a period before these books begin counts as filed.
async fn needs_day(
    ctx: &mut Ctx,
    tax: &mut Tax,
    credit: NaiveDate,
    confirmed: Option<NaiveDate>,
) -> Result<Receipt, Error> {
    let Some(last) = tax.last_ist(credit) else {
        return Ok(Receipt::No);
    };
    let (von, bis) = tax.period(last);
    let first: Option<NaiveDate> = sqlx::query_scalar("select min(datum) from buchung")
        .fetch_one(ctx.db())
        .await?;
    let filed = first.is_some_and(|d| d > bis) || filed(ctx, von, bis).await?;
    if last != credit && filed && tax.ist_open.is_none() {
        let open: Vec<Uuid> = crate::zahlung::alle(ctx, NaiveDate::MAX, None)
            .await?
            .into_iter()
            .filter(|p| p.art == crate::zahlung::Art::Forderung && p.rest > Betrag::ZERO)
            .map(|p| p.posten_id)
            .collect();
        let supplies = tax.supplies(ctx, &open).await?;
        tax.ist_open = Some(supplies.values().flatten().any(|s| s.on_receipt));
    }
    let open = tax.ist_open == Some(true);
    Ok(may_pay_ist(Some(last), credit, filed, open, confirmed))
}

/// The payouts without a settled day (Regeln 4, 9 to 12): not linked, or linked on a day that may lead to
/// another period by the newest answers. A link of the time before the contract question to a payment
/// recorded by hand is settled for the day of the customer's payment only.
pub async fn unsettled(ctx: &mut Ctx, provider: Option<Uuid>) -> Result<Vec<Unsettled>, Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        credit: NaiveDate,
        betrag: Betrag,
        name: String,
        provider: Uuid,
        contract: Option<String>,
        old_day: Option<String>,
        never_before_supply: Option<bool>,
        connected_since: Option<NaiveDate>,
        buyer_bears_risk: Option<bool>,
        ist_recorded_until: Option<NaiveDate>,
        not_paid_until: Option<NaiveDate>,
        advance: bool,
        advance_paid_on: Option<NaiveDate>,
        basis: Option<String>,
        basis_paid_on: Option<NaiveDate>,
        basis_stated: Option<NaiveDate>,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "select u.id, u.buchungstag as credit, u.betrag, p.name, p.id as provider, p.vereinnahmung as old_day,
           coalesce((select v.contract from zahlungsdienstleister_vertrag v where v.zahlungsdienstleister_id = p.id order by v.nr desc limit 1),
             case when p.vereinnahmung = 'customer_payment' then 'collects' end) as contract,
           f.never_before_supply, f.connected_since, f.buyer_bears_risk, f.ist_supplies_recorded_until as ist_recorded_until,
           (select x.until from payout_not_paid x where x.umsatz_id = u.id order by x.nr desc limit 1) as not_paid_until,
           coalesce(not v.taken_back, false) as advance, v.customer_paid_on as advance_paid_on,
           k.contract as basis, k.customer_paid_on as basis_paid_on, k.stated as basis_stated
         from auszahlung a join bankumsatz u on u.id = a.umsatz_id
         left join lateral (select * from payout_mark x where x.umsatz_id = u.id order by x.nr desc limit 1) m on true
         join zahlungsdienstleister p on p.id = coalesce(m.zahlungsdienstleister_id, a.zahlungsdienstleister_id)
         left join lateral (select * from provider_facts x where x.zahlungsdienstleister_id = p.id order by x.nr desc limit 1) f on true
         left join lateral (select * from payout_advance x where x.umsatz_id = u.id order by x.nr desc limit 1) v on true
         left join lateral (select x.contract, x.customer_paid_on, x.stated from payout_basis x where x.umsatz_id = u.id order by x.nr desc limit 1) k on true
         where ($1::uuid is null or p.id = $1)
           and coalesce(m.marked, true)
         order by u.buchungstag, u.id",
    )
    .bind(provider)
    .fetch_all(ctx.db())
    .await?;
    /// One payment a payout carries: the Posten (else the Buchung itself), the day it counts, at the provider.
    #[derive(sqlx::FromRow)]
    struct Link {
        umsatz_id: Uuid,
        by_hand: bool,
        posten: Option<Uuid>,
        buchung: Uuid,
        day: Option<NaiveDate>,
        at_provider: bool,
        /// The payment Buchung carries tax of its own day.
        taxed: bool,
    }
    let credits: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let links: Vec<Link> = sqlx::query_as(
        "select o.umsatz_id, not o.eigene_buchung as by_hand, z.posten_id as posten, o.buchung_id as buchung, z.datum as day,
           coalesce(z.weg = 'payment_provider', false) as at_provider,
           coalesce(z.posten_id <> z.buchung_id, false) and exists(select 1 from buchungszeile l
             where l.buchung_id = o.buchung_id and l.steuerschluessel is not null) as taxed
         from zuordnung o left join zahlung z on z.buchung_id = o.buchung_id
         where o.umsatz_id = any($1)
           and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id)
           and not exists (select 1 from buchung s where s.storno_von = o.buchung_id)",
    )
    .bind(&credits)
    .fetch_all(ctx.db())
    .await?;
    let mut tax = Tax::load(ctx).await?;
    let mut ids: Vec<Uuid> = links.iter().map(|l| l.posten.unwrap_or(l.buchung)).collect();
    ids.sort_unstable();
    ids.dedup();
    let supplies = tax.supplies(ctx, &ids).await?;
    let mut of: HashMap<Uuid, Vec<Link>> = HashMap::new();
    for l in links {
        of.entry(l.umsatz_id).or_default().push(l);
    }
    let mut out = vec![];
    for r in rows {
        let contract = r.contract.as_deref().and_then(ProviderContract::aus);
        let terms = Terms {
            contract,
            never_before_supply: r.never_before_supply,
            connected_since: r.connected_since,
            buyer_bears_risk: r.buyer_bears_risk,
            ist_recorded_until: r.ist_recorded_until,
        };
        // The same, had the person stated that customers never pay before the supply.
        let stated = Terms {
            never_before_supply: Some(true),
            ..terms
        };
        let platform = contract == Some(ProviderContract::PlatformIsCustomer);
        let flagged = r.advance.then_some(Advance {
            customer_paid_on: r.advance_paid_on,
        });
        let links = of.remove(&r.id).unwrap_or_default();
        let mut open = Unsettled {
            umsatz_id: r.id,
            credit: r.credit,
            linked: (!links.is_empty()).then_some(r.betrag),
            contract_known: contract.is_some(),
            statement_open: false,
            days: vec![],
            advance: None,
            not_paid_until: r.not_paid_until,
            ist_unconfirmed: None,
            payment_provider_id: r.provider,
            provider_name: r.name.clone(),
        };
        if links.is_empty() {
            if platform || tax.exempt(r.credit) && tax.last_ist(r.credit).is_none() {
                continue;
            }
            let needs = needs_day(ctx, &mut tax, r.credit, terms.ist_recorded_until).await?;
            let receipt = needs != Receipt::No;
            open.days.extend(terms.unlinked(r.credit, receipt));
            if let Receipt::Unconfirmed(d) = needs
                && terms.unlinked(r.credit, false).is_none()
            {
                open.ist_unconfirmed = Some(d);
            }
            // The customer's payment for a bought claim may come after its price (Regel 3).
            let bought = contract == Some(ProviderContract::BuysClaim) && !open.days.is_empty();
            open.advance = flagged.or(bought.then_some(Advance { customer_paid_on: None }));
            open.statement_open = terms.never_before_supply.is_none()
                && flagged.is_none()
                && stated.unlinked(r.credit, receipt).is_none();
            if !open.days.is_empty() || open.advance.is_some() {
                out.push(open);
            }
            continue;
        }
        let old = r.old_day.as_deref() == Some("customer_payment");
        if links.iter().all(|l| !l.at_provider) && (platform || old && links.iter().all(|l| l.by_hand)) {
            continue;
        }
        let period = |d: NaiveDate| tax.period(d);
        let mut settled_if_stated = true;
        // Beside payments of Posten the Buchung of the payout itself carries no supply.
        let paying = links.iter().any(|l| l.posten.is_some());
        for l in links.iter().filter(|l| l.posten.is_some() || !paying) {
            let day = l.day.filter(|_| l.at_provider).unwrap_or(r.credit);
            let mut of_link = supplies
                .get(&l.posten.unwrap_or(l.buchung))
                .cloned()
                .unwrap_or_default();
            if of_link.is_empty() && !paying && tax.ist(r.credit) {
                of_link.push(Supply {
                    day: None,
                    on_receipt: true,
                    ku_until: None,
                });
            }
            // Tax of its own day on a payment after a supply under Soll: an excess, which counts on the day.
            let excess: Vec<Supply> = of_link
                .iter()
                .filter(|s| l.taxed && !s.on_receipt && s.day.is_some_and(|d| day >= d))
                .map(|s| Supply { on_receipt: true, ..*s })
                .collect();
            of_link.extend(excess);
            let d = PayoutDays {
                credit: r.credit,
                // A day linked from the report, or the payment recorded there; none for a stated day.
                customer_paid_on: r
                    .basis_paid_on
                    .or(l.day.filter(|_| l.at_provider && r.basis_stated.is_none())),
                // A stated day assesses the contract of its time.
                stated: r.basis_stated.filter(|_| l.at_provider && r.basis == r.contract),
                advance: flagged.filter(|_| !l.at_provider),
                not_paid_until: r.not_paid_until,
            };
            let same = |t: &Terms| {
                receipt_day(&r.name, t, &of_link, d, &period)
                    .is_ok_and(|x| of_link.iter().all(|s| s.lands(x, &period) == s.lands(day, &period)))
            };
            if same(&terms) {
                continue;
            }
            settled_if_stated &= same(&stated);
            for s in &of_link {
                let at = s.counts(day);
                let led = s.led(terms.possible(&d, s)).into_iter();
                open.days
                    .extend(led.map(|((from, to), _)| (from.map(|x| x.min(at)), to.map(|x| x.max(at)))));
            }
        }
        if !open.days.is_empty() {
            open.statement_open = terms.never_before_supply.is_none() && settled_if_stated;
            out.push(open);
        }
    }
    Ok(out)
}

/// Records what a link of a payout rests on.
pub(crate) async fn basis(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    umsatz: Uuid,
    customer_paid_on: Option<NaiveDate>,
    stated: Option<NaiveDate>,
) -> Result<(), Error> {
    sqlx::query(
        "insert into payout_basis (mandant_id, id, umsatz_id, contract, customer_paid_on, stated, recorded_at)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(umsatz)
    .bind(p.contract.map(ProviderContract::as_str))
    .bind(customer_paid_on)
    .bind(stated)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// A marked payout is linked with the day of its payments (posten with customer_paid_on, or
/// provider_payments) when that day decides a period; a payment recorded by bank, a capture or "kein Beleg"
/// count on the day of the credit. `paid`: the Buchungen it pays that way, each with its lines; none known
/// yet: only whether it may pay a supply under Istversteuerung.
pub(crate) async fn refuse_credit_day(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    credit: NaiveDate,
    paid: &[Uuid],
) -> Result<(), Error> {
    if p.contract == Some(ProviderContract::PlatformIsCustomer) {
        return Ok(());
    }
    let mut tax = Tax::load(ctx).await?;
    let supplies: Vec<Supply> = tax.supplies(ctx, paid).await?.into_values().flatten().collect();
    let d = PayoutDays {
        credit,
        customer_paid_on: None,
        stated: None,
        advance: None,
        not_paid_until: None,
    };
    let needs = needs_day(ctx, &mut tax, credit, p.ist_supplies_recorded_until).await?;
    if p.terms().settled(&d, &supplies, &|d| tax.period(d)) && needs == Receipt::No {
        return Ok(());
    }
    let mut e = validation(
        format!("this credit is a payout of {}: its payments count on the day they arrived there, which this way does not take", p.name),
        format!("Diese Gutschrift ist eine Auszahlung von {}: Die Zahlungen zählen an dem Tag, an dem sie dort eingegangen sind; auf diesem Weg lässt er sich nicht angeben.", p.name),
    )
    .next("Capture the invoice as noch_offen, then link the payout to its Posten with customer_paid_on, or record each payment (payment.record, weg payment_provider) and link with provider_payments. Not a payout: a person unmarks it (bank_transaction.unmark_payout).")
    .next_de("Erfasse die Rechnung als noch offen und ordne die Auszahlung dann ihrem Posten mit dem Tag aus dem Bericht zu. Ist es keine Auszahlung, nimm die Markierung zurück.");
    if p.never_before_supply.is_none() {
        e = e
            .next("Capture the invoice as noch_offen, then link the payout to its Posten with customer_paid_on; or a person states that customers never pay there before the supply (payment_provider.set_facts, never_before_supply). Not a payout: a person unmarks it (bank_transaction.unmark_payout).")
            .next_de("Gib an, ob deine Kunden dort je vor der Leistung zahlen. Oder erfasse die Rechnung als noch offen und ordne die Auszahlung ihrem Posten mit dem Tag aus dem Bericht zu. Ist es keine Auszahlung, nimm die Markierung zurück.");
    }
    Err(e)
}

/// Whether a payout not linked yet needs the day of its payments before the Posten are known.
pub(crate) async fn day_may_matter(ctx: &mut Ctx, p: &PaymentProvider, credit: NaiveDate) -> Result<bool, Error> {
    let mut tax = Tax::load(ctx).await?;
    if tax.exempt(credit) && tax.last_ist(credit).is_none() {
        return Ok(false);
    }
    let receipt = needs_day(ctx, &mut tax, credit, p.ist_supplies_recorded_until).await? != Receipt::No;
    Ok(p.terms().unlinked(credit, receipt).is_some())
}

/// The providers that collect or whose contract is open, and whether their customer payments from
/// `von` to `bis` are confirmed as recorded.
pub async fn payments_complete(
    ctx: &mut Ctx,
    von: NaiveDate,
    bis: NaiveDate,
) -> Result<Vec<(Uuid, String, bool)>, Error> {
    Ok(sqlx::query_as(
        "select p.id, p.name, coalesce((select k.complete and k.von <= $1 and k.bis >= $2 from provider_payments_confirmed k
             where k.zahlungsdienstleister_id = p.id and k.von <= $2 and k.bis >= $1 order by k.nr desc limit 1), false)
         from zahlungsdienstleister p
         where (select v.contract from zahlungsdienstleister_vertrag v where v.zahlungsdienstleister_id = p.id order by v.nr desc limit 1)
           is distinct from 'platform_is_customer'
         order by p.name, p.id",
    )
    .bind(von)
    .bind(bis)
    .fetch_all(ctx.db())
    .await?)
}

/// Whether the Voranmeldung of the period was transmitted (or recorded as filed elsewhere).
pub async fn filed(ctx: &mut Ctx, von: NaiveDate, bis: NaiveDate) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
         where u.meldungsart = 'umsatzsteuer_voranmeldung' and u.von = $1 and u.bis = $2)",
    )
    .bind(von)
    .bind(bis)
    .fetch_one(ctx.db())
    .await?)
}

/// Whether both days lie in one Voranmeldungszeitraum.
pub(crate) async fn same_period(ctx: &mut Ctx, a: NaiveDate, b: NaiveDate) -> Result<bool, Error> {
    let tax = Tax::load(ctx).await?;
    Ok(tax.period(a) == tax.period(b))
}

/// The days known of a payout: its credit, the day the customer's payment arrived at the provider
/// by its report, the day a person stated, and that it was paid out before the customer paid.
#[derive(Clone, Copy)]
pub struct PayoutDays {
    pub credit: NaiveDate,
    pub customer_paid_on: Option<NaiveDate>,
    pub stated: Option<NaiveDate>,
    pub advance: Option<Advance>,
    /// A person stated that the customers have not paid up to this day.
    pub not_paid_until: Option<NaiveDate>,
}

/// The day the payments of a payout for these supplies count as received (Regeln 1 to 4, 11 and 12;
/// catalogs ustva-ist-011, -013, -015, -017, ustva-soll-anzahlung-003, -004). Days that lead each supply to
/// one Voranmeldungszeitraum: nothing is asked. Else a provider that collects: the arrival (an earlier payout
/// is an advance: asked); a bought claim, the day a person states, of a buyer who bears the risk the customer's
/// payment to it; a platform that is the customer, its payment (a credit for use or a
/// set-off, stated); the contract open, refused.
pub fn receipt_day(
    provider: &str,
    terms: &Terms,
    supplies: &[Supply],
    d: PayoutDays,
    period: PeriodOf,
) -> Result<NaiveDate, Error> {
    use ProviderContract::*;
    let ask_day = |en: &str, de: String| {
        Err(validation(en, de)
            .next("Take the day from the contract and the provider's statement; a person gives it as receipt_day (bank_transaction.assign).")
            .next_de("Nimm den Tag aus dem Vertrag und der Abrechnung und gib ihn an."))
    };
    let outside = || {
        Err(validation(
            "the stated day lies after the payout and the customer's payment",
            "Der angegebene Tag liegt nach der Auszahlung und der Zahlung des Kunden.",
        )
        .next("Give a day no later than the payout (bought claim, advance: no later than the customer's payment, with customer_paid_on).")
        .next_de("Gib einen Tag an, der nicht nach der Auszahlung oder der Zahlung des Kunden liegt."))
    };
    let between = |day: NaiveDate, last: NaiveDate| if day <= last { Ok(day) } else { outside() };
    // Without the report the statement settles a payout not credited before a supply.
    let (hint_en, hint_de) = if terms.never_before_supply.is_none()
        && supplies
            .iter()
            .all(|s| !s.on_receipt && s.day.is_some_and(|x| d.credit >= x))
    {
        (
            " Or a person states that customers never pay there before the supply (payment_provider.set_facts, never_before_supply).",
            " Oder sag, dass deine Kunden dort nie vor der Leistung zahlen.",
        )
    } else {
        ("", "")
    };
    match (terms.contract, d.customer_paid_on) {
        (Some(PlatformIsCustomer), _) => between(d.stated.unwrap_or(d.credit), d.credit),
        (_, paid) if terms.settled(&d, supplies, period) => Ok(paid.unwrap_or(d.credit)),
        (Some(Collects), Some(paid)) => match d.stated {
            Some(day) if (d.credit..=paid).contains(&day) => Ok(day),
            Some(_) => outside(),
            None => ask_day(
                "the payout was credited in an earlier Voranmeldungszeitraum than the customer's payment arrived at the provider (an advance): state the day of receipt",
                format!("Die Auszahlung von {provider} kam in einem früheren Voranmeldungszeitraum als die Zahlung des Kunden beim Anbieter (Vorschuss). Gib den Tag der Vereinnahmung an."),
            ),
        },
        (Some(BuysClaim), paid) if !terms.sold() => match d.stated {
            Some(day) => between(day, paid.map_or(d.credit, |p| p.max(d.credit))),
            None => ask_day(
                "the provider buys the claim; the purchase price and the customer's payment lie in different Voranmeldungszeiträume: state the day of receipt",
                format!("{provider} kauft deine Forderungen. Liegen Kaufpreis und Zahlung des Kunden in verschiedenen Voranmeldungszeiträumen, gib den Tag der Vereinnahmung an. Trägt der Käufer das Ausfallrisiko, zählt die Zahlung des Kunden an ihn; halte das beim Anbieter fest."),
            ),
        },
        (None, _) => Err(validation(
            format!("what the contract with {provider} says is not answered yet; it decides the period of the payment"),
            format!("Was der Vertrag mit {provider} sagt, ist noch nicht beantwortet. Davon hängt der Zeitraum der Zahlung ab."),
        )
        .next(format!("A person answers the question about the contract (payment_provider.set_contract or question.answer): collects (the usual case: the day the customer's payment arrives at the provider), buys_claim or platform_is_customer.{hint_en}"))
        .next_de(format!("Beantworte die Frage zum Vertrag. Zieht der Anbieter für dich ein (Regelfall), zählt der Tag, an dem die Zahlung des Kunden bei ihm eingeht.{hint_de}"))),
        (Some(BuysClaim), _) => Err(validation(
            format!("the payment counts on the day the customer paid {provider}, which bought the claim; the purchase price does not carry that day"),
            format!("Die Zahlung zählt an dem Tag, an dem dein Kunde an {provider} gezahlt hat. Der Kaufpreis nennt ihn nicht."),
        )
        .next(format!("Ask the buyer and give customer_paid_on with the link. The customer has not paid yet: a person states it (bank_transaction.set_not_paid_until).{hint_en}"))
        .next_de(format!("Frag den Käufer und gib den Tag an; lässt er sich nicht klären, nach bestem Wissen. Hat der Kunde noch nicht gezahlt, gib an, bis wann nicht.{hint_de}"))),
        _ => Err(validation(
            format!("the payment counts on the day it arrived at {provider}; the bank credit does not carry that day"),
            format!("Die Zahlung zählt an dem Tag, an dem sie bei {provider} eingegangen ist. Die Gutschrift nennt ihn nicht."),
        )
        .next(format!("Give customer_paid_on, the day of the provider's report, with the link; payments of several days: record each one (payment.record, weg payment_provider), then link the payout to them (bank_transaction.assign with provider_payments).{hint_en}"))
        .next_de(format!("Gib den Tag aus dem Bericht des Anbieters an; lässt er sich nicht klären, nach bestem Wissen. Enthält die Auszahlung Zahlungen mehrerer Tage, erfasse jede mit ihrem Tag und ordne die Auszahlung ihnen zu.{hint_de}"))),
    }
}

/// The day up to which, as a person stated last, the customers of a payout have not paid.
pub(crate) async fn not_paid_until(ctx: &mut Ctx, umsatz: Uuid) -> Result<Option<NaiveDate>, Error> {
    Ok(
        sqlx::query_scalar("select until from payout_not_paid where umsatz_id = $1 order by nr desc limit 1")
            .bind(umsatz)
            .fetch_optional(ctx.db())
            .await?
            .flatten(),
    )
}

/// [`receipt_day`] of a marked payout; a stated day only from a person. `posten`: those it is linked to.
/// `excess`: it pays more than is open, which counts on the day of the payment.
pub(crate) async fn payout_day(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    u: (Uuid, NaiveDate),
    customer_paid_on: Option<NaiveDate>,
    stated: Option<NaiveDate>,
    posten: &[Uuid],
    excess: bool,
) -> Result<NaiveDate, Error> {
    if stated.is_some() && !person(ctx) {
        return Err(person_only(
            "stating the day a payment through a provider was received",
            "Den Tag der Vereinnahmung einer Zahlung über einen Zahlungsdienstleister gibt",
        ));
    }
    let heute = ctx.heute();
    if customer_paid_on.into_iter().chain(stated).any(|d| d > heute) {
        return Err(validation(
            "the day lies in the future",
            "Der Tag liegt in der Zukunft.",
        ));
    }
    let mut tax = Tax::load(ctx).await?;
    let mut supplies: Vec<Supply> = tax.supplies(ctx, posten).await?.into_values().flatten().collect();
    if excess {
        supplies.extend(supplies.clone().into_iter().map(|s| Supply { on_receipt: true, ..s }));
    }
    let advance: Option<(bool, Option<NaiveDate>)> = sqlx::query_as(
        "select taken_back, customer_paid_on from payout_advance where umsatz_id = $1 order by nr desc limit 1",
    )
    .bind(u.0)
    .fetch_optional(ctx.db())
    .await?;
    receipt_day(
        &p.name,
        &p.terms(),
        &supplies,
        PayoutDays {
            credit: u.1,
            customer_paid_on,
            stated,
            advance: advance.filter(|a| !a.0).map(|a| Advance { customer_paid_on: a.1 }),
            not_paid_until: not_paid_until(ctx, u.0).await?,
        },
        &|d| tax.period(d),
    )
}

fn person(ctx: &Ctx) -> bool {
    ctx.decides_as_person()
}

/// Why no program answers, over any of the ways to it.
const ASSESSMENT: (&str, &str) = (
    "the answer assesses a contract and decides the period of many payments",
    "die Antwort würdigt einen Vertrag und bestimmt den Zeitraum vieler Zahlungen.",
);

/// The same for what customers do.
const FACTS: (&str, &str) = (
    "the statement decides the period of many payments",
    "die Angabe bestimmt den Zeitraum vieler Zahlungen.",
);

fn person_only(en: &str, de: &str) -> Error {
    Error::new(
        Code::NeedsHuman,
        format!("{en} needs a person of the Mandant: {}", ASSESSMENT.0),
    )
    .de(format!("{de} ein Mensch des Mandanten an: {}", ASSESSMENT.1))
    .next("A person answers in the app; a program leaves it out.")
    .next_de("Ein Mensch beantwortet das in der App.")
}

/// Records an answer about the contract, settles the open Rückfragen asking for it, and names the
/// payments and the transmitted Voranmeldungen it concerns. Nothing is recomputed.
async fn set_contract(ctx: &mut Ctx, id: Uuid, c: ProviderContract) -> Result<PaymentProvider, Error> {
    let p = lesen(ctx, id).await?;
    // One rule on every way to it (the Command, the answer to its question).
    ctx.decision_as(SetContract::NAME);
    if !person(ctx) {
        return Err(person_only(
            "answering what the contract with a payment provider says",
            "Was der Vertrag mit einem Zahlungsdienstleister sagt, gibt",
        ));
    }
    let offen: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "select id, vorgang_id from rueckfrage where art = $1 and zustand = 'offen' and bezug->>'payment_provider_id' = $2",
    )
    .bind(CONTRACT_QUESTION)
    .bind(id.to_string())
    .fetch_all(ctx.db())
    .await?;
    if p.contract_answers.last().is_none_or(|a| a.contract != c) {
        sqlx::query(
            "insert into zahlungsdienstleister_vertrag (mandant_id, id, zahlungsdienstleister_id, nr, contract, answered_at, actor)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(id)
        .bind(p.contract_answers.len() as i32 + 1)
        .bind(c.as_str())
        .bind(ctx.now)
        .bind(crate::actor_json(ctx)?)
        .execute(ctx.db())
        .await?;
    }
    for (r, v) in offen {
        sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
            .bind(r)
            .bind(c.as_str())
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        eingang::erledigen(ctx, v, "rueckfrage_beantwortet", None).await?;
    }
    let p = lesen(ctx, id).await?;
    name_reviews(ctx, &p);
    Ok(p)
}

/// Names the links a changed answer concerns and the transmitted Voranmeldungen (Regel 7).
fn name_reviews(ctx: &mut Ctx, p: &PaymentProvider) {
    if !p.payouts_to_review.is_empty() {
        let n = p.payouts_to_review.len();
        let (en, de) = if p.filed_periods.is_empty() {
            (String::new(), String::new())
        } else {
            (
                format!(
                    " Transmitted Voranmeldungen to check: {}. Whether one was incorrect you assess; an incorrect one is corrected without delay (§ 153 Abs. 1 AO), and you release the correction.",
                    p.filed_periods.join(", ")
                ),
                format!(
                    " Prüfe diese übermittelten Voranmeldungen: {}. Ob eine unrichtig war, beurteilst du; eine unrichtige ist unverzüglich richtigzustellen (§ 153 Abs. 1 AO), und du gibst die Berichtigung frei.",
                    p.filed_periods.join(", ")
                ),
            )
        };
        ctx.warn(
            "payouts_to_review",
            &format!("{n} payouts of {} count on the day of the credit so far (payouts_to_review). End each link (bank_transaction.unassign) and link it again with customer_paid_on from the report.{en}", p.name),
            &format!("{n} Auszahlungen von {} zählen bisher am Tag der Gutschrift. Löse ihre Zuordnung und ordne sie mit dem Tag aus dem Bericht neu zu.{de}", p.name),
        );
    }
}

/// The answer to the Rückfrage [`CONTRACT_QUESTION`].
pub(crate) async fn answer_contract(ctx: &mut Ctx, rueckfrage: Uuid, antwort: &str) -> Result<(), Error> {
    let id: Option<Uuid> =
        sqlx::query_scalar("select (bezug->>'payment_provider_id')::uuid from rueckfrage where id = $1")
            .bind(rueckfrage)
            .fetch_one(ctx.db())
            .await?;
    let c = ProviderContract::aus(antwort).ok_or_else(|| validation("no contract", "Keine Antwort zum Vertrag."))?;
    set_contract(ctx, id.ok_or_else(|| crate::internal("provider"))?, c).await?;
    Ok(())
}

/// What a person says about a provider; fields left out stay as they were.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FactsPayload {
    pub payment_provider_id: Uuid,
    /// true: customers never pay through it before the supply. false takes that back.
    #[serde(default)]
    pub never_before_supply: Option<bool>,
    /// The first day of the connection: no customer paid through it before.
    #[serde(default)]
    pub connected_since: Option<NaiveDate>,
    /// buys_claim: the contract says that the buyer bears the risk of default.
    #[serde(default)]
    pub buyer_bears_risk: Option<bool>,
    /// true, after the change to Sollversteuerung: every supply performed under Istversteuerung is recorded.
    #[serde(default)]
    pub ist_supplies_recorded: Option<bool>,
    /// Facts given by mistake, taken back.
    #[serde(default)]
    pub clear: Vec<ProviderFact>,
}

/// A fact of [`FactsPayload`] that is taken back; a payment before the supply is taken back with false.
#[derive(Clone, Copy, PartialEq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFact {
    ConnectedSince,
    BuyerBearsRisk,
    IstSuppliesRecorded,
}

async fn set_facts(ctx: &mut Ctx, x: FactsPayload) -> Result<PaymentProvider, Error> {
    let p = lesen(ctx, x.payment_provider_id).await?;
    ctx.decision_as(SetFacts::NAME);
    if !person(ctx) {
        return Err(person_only(
            "saying when customers pay through a payment provider",
            "Wann Kunden über einen Zahlungsdienstleister zahlen, gibt",
        ));
    }
    if x.connected_since.is_some_and(|d| d > ctx.heute()) {
        return Err(validation(
            "the day lies in the future",
            "Der Tag liegt in der Zukunft.",
        ));
    }
    let never = x.never_before_supply.or(p.never_before_supply);
    let keep = |f: ProviderFact| !x.clear.contains(&f);
    let ist_recorded = match x.ist_supplies_recorded {
        Some(true) => {
            let heute = ctx.heute();
            match Tax::load(ctx).await?.last_ist(heute) {
                Some(last) if last < heute => Some(last),
                last => {
                    let (en, de) = if last.is_some() {
                        (
                            "Istversteuerung applies: there is nothing to confirm before a change to Sollversteuerung",
                            "Die Istversteuerung gilt noch: Zu bestätigen ist erst nach einem Wechsel zur Sollversteuerung etwas.",
                        )
                    } else {
                        (
                            "Istversteuerung never applied: there is nothing to confirm",
                            "Die Istversteuerung galt nie: Es gibt nichts zu bestätigen.",
                        )
                    };
                    return Err(validation(en, de)
                        .next("Leave ist_supplies_recorded out.")
                        .next_de("Lass die Angabe weg."));
                }
            }
        }
        Some(false) => None,
        None => p
            .ist_supplies_recorded_until
            .filter(|_| keep(ProviderFact::IstSuppliesRecorded)),
    };
    sqlx::query(
        "insert into provider_facts (mandant_id, id, zahlungsdienstleister_id, never_before_supply, connected_since, buyer_bears_risk, recorded_at, actor, ist_supplies_recorded_until)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(x.payment_provider_id)
    .bind(never)
    .bind(x.connected_since.or(p.connected_since.filter(|_| keep(ProviderFact::ConnectedSince))))
    .bind(x.buyer_bears_risk.or(p.buyer_bears_risk.filter(|_| keep(ProviderFact::BuyerBearsRisk))))
    .bind(ctx.now)
    .bind(crate::actor_json(ctx)?)
    .bind(ist_recorded)
    .execute(ctx.db())
    .await?;
    if let Some(never) = x.never_before_supply {
        let open: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "select id, vorgang_id from rueckfrage where art = $1 and zustand = 'offen' and bezug->>'payment_provider_id' = $2",
        )
        .bind(BEFORE_SUPPLY_QUESTION)
        .bind(x.payment_provider_id.to_string())
        .fetch_all(ctx.db())
        .await?;
        for (r, v) in open {
            sqlx::query(
                "update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1",
            )
            .bind(r)
            .bind(if never { "never" } else { "possible" })
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
            eingang::erledigen(ctx, v, "rueckfrage_beantwortet", None).await?;
        }
        // Payments before the supply happen: which day counts depends on the contract.
        let credit: Option<Uuid> = sqlx::query_scalar(
            "select a.umsatz_id from auszahlung a join bankumsatz u on u.id = a.umsatz_id
             left join lateral (select * from payout_mark x where x.umsatz_id = u.id order by x.nr desc limit 1) m on true
             where coalesce(m.zahlungsdienstleister_id, a.zahlungsdienstleister_id) = $1 and coalesce(m.marked, true)
             order by u.buchungstag desc limit 1",
        )
        .bind(x.payment_provider_id)
        .fetch_optional(ctx.db())
        .await?;
        if let (false, None, Some(u)) = (never, p.contract, credit) {
            ask_contract(ctx, &p, u).await?;
        }
    }
    let p = lesen(ctx, x.payment_provider_id).await?;
    name_reviews(ctx, &p);
    Ok(p)
}

/// The answer to the Rückfrage [`BEFORE_SUPPLY_QUESTION`].
pub(crate) async fn answer_before_supply(ctx: &mut Ctx, rueckfrage: Uuid, antwort: &str) -> Result<(), Error> {
    let id: Option<Uuid> =
        sqlx::query_scalar("select (bezug->>'payment_provider_id')::uuid from rueckfrage where id = $1")
            .bind(rueckfrage)
            .fetch_one(ctx.db())
            .await?;
    let facts = FactsPayload {
        payment_provider_id: id.ok_or_else(|| crate::internal("provider"))?,
        never_before_supply: Some(antwort == "never"),
        connected_since: None,
        buyer_bears_risk: None,
        ist_supplies_recorded: None,
        clear: vec![],
    };
    set_facts(ctx, facts).await?;
    Ok(())
}

/// The Rückfrage of this kind about the provider: the open one, else a new one at the Bankumsatz.
async fn ask(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    umsatz: Uuid,
    art: &str,
    answers: &[&str],
    mut bezug: serde_json::Value,
) -> Result<Uuid, Error> {
    let open: Option<Uuid> = sqlx::query_scalar(
        "select id from rueckfrage where art = $1 and zustand = 'offen' and bezug->>'payment_provider_id' = $2 limit 1",
    )
    .bind(art)
    .bind(p.payment_provider_id.to_string())
    .fetch_optional(ctx.db())
    .await?;
    if let Some(id) = open {
        return Ok(id);
    }
    bezug["umsatz_id"] = json!(umsatz);
    bezug["payment_provider_id"] = json!(p.payment_provider_id);
    let b = betrieb(ctx, None).await?;
    let v = eingang::vorgang_anlegen(ctx, b).await?;
    let id = eingang::rueckfrage_anlegen(ctx, v, art, answers, bezug).await?;
    sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
        .bind(ctx.target.id())
        .bind(umsatz)
        .bind(v)
        .execute(ctx.db())
        .await?;
    Ok(id)
}

async fn ask_contract(ctx: &mut Ctx, p: &PaymentProvider, umsatz: Uuid) -> Result<Uuid, Error> {
    let n = &p.name;
    let bezug = json!({
        "proposed": ProviderContract::Collects,
        "zeile": format!("Vertrag mit {n}"),
        "frage_de": format!("Zieht {n} die Zahlungen deiner Kunden für dich ein, kauft {n} deine Forderungen, oder ist {n} selbst dein Kunde? Das steht in deinem Vertrag."),
        "frage_en": format!("Does {n} collect your customers' payments for you, buy your claims, or is it your customer itself? Your contract says which."),
        "antwort_texte_de": { "collects": "Zieht für mich ein", "buys_claim": "Kauft meine Forderungen", "platform_is_customer": "Ist selbst mein Kunde" },
        "antwort_texte_en": { "collects": "Collects for me", "buys_claim": "Buys my claims", "platform_is_customer": "Is my customer itself" },
    });
    ask(ctx, p, umsatz, CONTRACT_QUESTION, &ProviderContract::ANSWERS, bezug).await
}

// Keep the texts in step with migration 0157.
async fn ask_before_supply(ctx: &mut Ctx, p: &PaymentProvider, umsatz: Uuid) -> Result<Uuid, Error> {
    let n = &p.name;
    let bezug = json!({
        "zeile": format!("Zahlungen vor der Leistung über {n}"),
        "frage_de": format!("Zahlen Kunden über {n} manchmal, bevor du geleistet hast (Vorkasse, Anzahlung, im Voraus bezahltes Abo)? Solche Zahlungen zählen an dem Tag, an dem sie bei {n} eingehen, nicht am Tag der Auszahlung. Antworte vor der nächsten Voranmeldung."),
        "frage_en": format!("Do customers sometimes pay through {n} before you have supplied (prepayment, deposit, a subscription paid in advance)? Such payments count on the day they arrive at {n}, not on the day of the payout. Answer before the next Voranmeldung."),
        "antwort_texte_de": { "never": "Nein, nie vor der Leistung", "possible": "Ja, das kommt vor" },
        "antwort_texte_en": { "never": "No, never before the supply", "possible": "Yes, that happens" },
    });
    ask(ctx, p, umsatz, BEFORE_SUPPLY_QUESTION, &["never", "possible"], bezug).await
}

/// The Geldtransit Konto: the customer's payment is at the provider until the payout.
async fn transit(ctx: &mut Ctx, tag: NaiveDate) -> Result<String, Error> {
    crate::zahlung::regel_konto(ctx, tag, "1460").await
}

/// The Konto of a payment recorded by hand on the day it arrived at the provider. When that day decides a
/// period (Istversteuerung, or before the supply) only with a provider that collects or a buyer of claims who bears
/// the risk: else the payout carries the day.
pub(crate) async fn payment_konto(
    ctx: &mut Ctx,
    id: Option<Uuid>,
    tag: NaiveDate,
    posten: &[Uuid],
) -> Result<String, Error> {
    let p = match id {
        Some(id) => lesen(ctx, id).await?,
        None => {
            return Err(validation(
                "weg payment_provider needs payment_provider_id",
                "Nenne den Zahlungsdienstleister.",
            ));
        }
    };
    if tag > ctx.heute() {
        return Err(validation(
            "the day lies in the future",
            "Der Tag liegt in der Zukunft.",
        ));
    }
    let supplies = Tax::load(ctx).await?.supplies(ctx, posten).await?;
    let decides = |s: &Supply| s.on_receipt || s.day.is_some_and(|d| tag < d);
    let counts = p.contract == Some(ProviderContract::Collects) || p.terms().sold();
    if supplies.values().flatten().any(decides) && !counts {
        return Err(validation(
            format!("a payment is recorded on the day it arrived at {} only when the provider collects for you, or bought the claim and bears the risk", p.name),
            format!("Den Tag des Eingangs bei {} erfasst du nur, wenn der Anbieter für dich einzieht oder die Forderung mit dem Ausfallrisiko gekauft hat.", p.name),
        )
        .next("Answer the question about the contract (payment_provider.set_contract), or link the payout itself (bank_transaction.assign).")
        .next_de("Beantworte die Frage zum Vertrag, oder ordne die Auszahlung selbst zu."));
    }
    transit(ctx, tag).await
}

/// The Konto and the day of the payments of a payout, when they are booked apart from its credit.
pub(crate) async fn apart(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    u: (Uuid, NaiveDate),
    customer_paid_on: Option<NaiveDate>,
    stated: Option<NaiveDate>,
    posten: &[Uuid],
    excess: bool,
) -> Result<Option<(String, NaiveDate)>, Error> {
    let tag = payout_day(ctx, p, u, customer_paid_on, stated, posten, excess).await?;
    if tag == u.1 && customer_paid_on.is_none() && stated.is_none() {
        return Ok(None);
    }
    Ok(Some((transit(ctx, tag).await?, tag)))
}

/// Books the payout: the credit and what the provider kept (`extra`) against the Geldtransit Konto.
pub(crate) async fn book_payout(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    u: &crate::bank::Bankumsatz,
    konto: &str,
    gesamt: Betrag,
    extra: Vec<journal::Line>,
) -> Result<Uuid, Error> {
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, u.buchungstag, true).await?;
    let mut zeilen = vec![crate::ausfall::geld(konto, Seite::Soll, u.betrag)];
    zeilen.extend(extra);
    let transit = transit(ctx, u.buchungstag).await?;
    zeilen.push(crate::ausfall::geld(&transit, Seite::Haben, gesamt));
    Ok(journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum: u.buchungstag,
            text: format!("Auszahlung {}", p.name),
            zeilen,
            belege: vec![u.beleg_id],
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?
    .0)
}

/// The payments recorded at the provider (weg payment_provider) that a payout carries: each once,
/// on a day the contract counts. Their sum.
pub(crate) async fn recorded_payments(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    u: (Uuid, NaiveDate),
    ids: &[Uuid],
) -> Result<Betrag, Error> {
    let rows: Vec<(Uuid, NaiveDate, Betrag, Vec<Uuid>)> = sqlx::query_as(
        "select z.buchung_id, min(z.datum), sum(z.betrag), array_agg(z.posten_id) from zahlung z where z.buchung_id = any($1) and z.weg = 'payment_provider'
           and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)
           and not exists (select 1 from zuordnung o where o.buchung_id = z.buchung_id
             and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id))
         group by z.buchung_id",
    )
    .bind(ids)
    .fetch_all(ctx.db())
    .await?;
    if rows.is_empty() || rows.len() != ids.len() {
        return Err(validation(
            "provider_payments names payments recorded at the provider (payment.record, weg payment_provider), each once, not reversed and not paid out yet",
            "Nenne Zahlungen, die beim Zahlungsdienstleister erfasst sind: jede einmal, nicht storniert und noch nicht ausgezahlt.",
        ));
    }
    for (_, tag, _, posten) in &rows {
        let day = payout_day(ctx, p, u, Some(*tag), None, posten, false).await?;
        let mut tax = Tax::load(ctx).await?;
        let supplies: Vec<Supply> = tax.supplies(ctx, posten).await?.into_values().flatten().collect();
        if supplies
            .iter()
            .any(|s| s.lands(day, &|d| tax.period(d)) != s.lands(*tag, &|d| tax.period(d)))
        {
            return Err(validation(
                format!("a payment of {tag} counts on {day} by the contract with {}", p.name),
                format!(
                    "Eine Zahlung vom {} zählt nach dem Vertrag mit {} am {}.",
                    DE.tag(*tag),
                    p.name,
                    DE.tag(day)
                ),
            )
            .next("Reverse the payment (buchung.storno) and link the payout to its Posten (bank_transaction.assign).")
            .next_de("Storniere die Zahlung und ordne die Auszahlung ihrem Posten zu."));
        }
    }
    Ok(rows.iter().map(|r| r.2).sum())
}

/// After a fee of a provider in another EU member state is booked as a cost without tax: the
/// Rückfrage how it is taxed, which blocks Kennzahl 46, 47 and 67 of the period of the credit.
pub(crate) async fn gebuehr_fragen(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    umsatz: Uuid,
    tag: NaiveDate,
    gebuehr: Betrag,
) -> Result<(), Error> {
    if p.seat != Seat::Eu {
        return Ok(());
    }
    let b = betrieb(ctx, None).await?;
    let v = eingang::vorgang_anlegen(ctx, b).await?;
    eingang::rueckfrage_anlegen(
        ctx,
        v,
        GEBUEHR_RUECKFRAGE,
        &["tax_free", "reverse_charge"],
        json!({
            "umsatz_id": umsatz,
            "payment_provider_id": p.payment_provider_id,
            "betrag": gebuehr.to_string(),
            "datum": tag.to_string(),
            "zeile": format!("Entgelt von {} {} vom {}", p.name, DE.eur(gebuehr), DE.tag(tag)),
            "frage_de": format!("{} hat {} Entgelt einbehalten. Was sagt die Abrechnung: steuerfrei als Zahlungsverkehr (§ 4 Nr. 8 Buchst. d UStG) oder steuerpflichtig, Steuer schuldest du (§ 13b UStG)?", p.name, DE.eur(gebuehr)),
            "frage_en": format!("{} kept a fee of {gebuehr}. What does the statement say: tax-free payment service (§ 4 Nr. 8 Buchst. d UStG) or taxable with the tax owed by you (§ 13b UStG)?", p.name),
        }),
    )
    .await?;
    sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
        .bind(ctx.target.id())
        .bind(umsatz)
        .bind(v)
        .execute(ctx.db())
        .await?;
    Ok(())
}

/// The answer to `provider_fee`: tax-free needs no entry; taxable moves the fee from the Nebenkosten
/// des Geldverkehrs to the Konto of services from the EU with § 13b UStG (kb accounting/konten-je-
/// funktion-skr03-skr04.md: SKR04 5923 instead of 6855; kb accounting/umsatzsteuer-faelle.md E6b:
/// 19 %, Kennzahl 46, 47 and 67) on the day of the credit.
pub(crate) async fn gebuehr_beantworten(ctx: &mut Ctx, rueckfrage: Uuid, antwort: &str) -> Result<Option<Uuid>, Error> {
    if antwort != "reverse_charge" {
        return Ok(None);
    }
    let (umsatz, betrag, tag): (Option<Uuid>, Option<Betrag>, Option<NaiveDate>) = sqlx::query_as(
        "select (bezug->>'umsatz_id')::uuid, (bezug->>'betrag')::numeric, (bezug->>'datum')::date from rueckfrage where id = $1",
    )
    .bind(rueckfrage)
    .fetch_one(ctx.db())
    .await?;
    let (Some(umsatz), Some(betrag), Some(tag)) = (umsatz, betrag, tag) else {
        return Err(crate::internal("provider_fee"));
    };
    let beleg: Uuid = sqlx::query_scalar("select beleg_id from bankumsatz where id = $1")
        .bind(umsatz)
        .fetch_one(ctx.db())
        .await?;
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, tag, true).await?;
    let mut zeilen = journal::ableiten(
        &plan,
        &Basis {
            konto: plan.konto_der_regel("5923")?,
            seite: Seite::Soll,
            betrag,
            ist_brutto: false,
            steuer: None,
            schluessel: "RC_EU_19".into(),
            vorsteuer_abziehbar: true,
            kostenstelle_id: None,
        },
        &Tage {
            leistung: Some(tag),
            ..Default::default()
        },
    )?
    .zeilen;
    zeilen.push(journal::Line {
        konto: plan.konto_der_regel("6855")?,
        seite: Seite::Haben,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    });
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum: tag,
            text: "Entgelt des Zahlungsdienstleisters, Steuer nach § 13b UStG".into(),
            zeilen,
            belege: vec![beleg],
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    Ok(Some(id))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProviderNew {
    pub name: String,
    pub seat: Seat,
    #[serde(default)]
    pub contract: Option<ProviderContract>,
}

pub struct Create;

impl Command for Create {
    const NAME: &'static str = "payment_provider.create";
    const DESCRIPTION: &'static str = "Create a payment provider (Zahlungsdienstleister) whose payouts reach a Bankkonto: name, seat (inland, eu, drittland) and optionally what the contract says (contract: collects, buys_claim, platform_is_customer), by a person only: a program leaves it out.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ProviderNew;
    type Output = PaymentProvider;
    async fn handle(p: ProviderNew, ctx: &mut Ctx) -> Result<PaymentProvider, Error> {
        let name = p.name.trim().to_string();
        if name.is_empty() {
            return Err(validation(
                "a payment provider needs a name",
                "Ein Zahlungsdienstleister braucht einen Namen.",
            ));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into zahlungsdienstleister (mandant_id, id, name, sitz, angelegt_am) values ($1, $2, $3, $4, $5)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&name)
        .bind(p.seat.as_str())
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        match p.contract {
            Some(c) => set_contract(ctx, id, c).await,
            None => lesen(ctx, id).await,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContractPayload {
    pub payment_provider_id: Uuid,
    pub contract: ProviderContract,
}

pub struct SetContract;

impl Command for SetContract {
    const NAME: &'static str = "payment_provider.set_contract";
    // It decides the period of many payments, once per provider: a major decision unless the
    // Inhaber takes it off the list.
    const DECISION_AMOUNT: decuma_commands::DecisionAmount = decuma_commands::DecisionAmount::Major;
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(ASSESSMENT);
    const DESCRIPTION: &'static str = "Answer what the contract with a payment provider says; it decides the day a payment through it is received (Istversteuerung, and payments before the supply). collects (the usual case): the day the customer's payment arrived at the provider by its report, for a direct debit or transfer the arrival, not the order. buys_claim: the day is asked per payout. platform_is_customer: its payment to you. Can be changed; every answer is kept. Nothing is recomputed: the result names the payouts to review and the transmitted Voranmeldungen they concern. A decision of the person: it assesses a contract: run by a person, or by an API-Schlüssel the Inhaber granted the class decision.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ContractPayload;
    type Output = PaymentProvider;
    async fn handle(p: ContractPayload, ctx: &mut Ctx) -> Result<PaymentProvider, Error> {
        ctx.require_person_decision(Self::NAME)?;
        set_contract(ctx, p.payment_provider_id, p.contract).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ProviderList {
    pub rows: Vec<PaymentProvider>,
}

pub struct List;

impl Command for List {
    const NAME: &'static str = "payment_provider.list";
    const DESCRIPTION: &'static str =
        "The payment providers of the Mandant with seat, what the contract says, and the payouts to review, by name.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = ProviderList;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<ProviderList, Error> {
        let z: Vec<Line> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SQL} order by name, id")))
            .fetch_all(ctx.db())
            .await?;
        let mut rows = vec![];
        for z in z {
            rows.push(aus_zeile(ctx, z).await?);
        }
        Ok(ProviderList { rows })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkPayoutPayload {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    pub payment_provider_id: Uuid,
    /// The payout is an advance: credited before the customers' payments arrived at the provider.
    #[serde(default)]
    pub advance: Option<AdvanceInput>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdvanceInput {
    /// The day they arrived, when known.
    #[serde(default)]
    pub customer_paid_on: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PayoutMarked {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    pub payment_provider_id: Uuid,
    /// The Rückfrage that decides its day, not answered yet: about the contract, or under Sollversteuerung
    /// whether customers pay through the provider before the supply.
    pub question_id: Option<Uuid>,
}

async fn mark(ctx: &mut Ctx, umsatz: Uuid, provider: Uuid, marked: bool) -> Result<(), Error> {
    sqlx::query("insert into payout_mark (mandant_id, id, umsatz_id, zahlungsdienstleister_id, marked, recorded_at, actor) values ($1, $2, $3, $4, $5, $6, $7)")
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(umsatz)
        .bind(provider)
        .bind(marked)
        .bind(ctx.now)
        .bind(crate::actor_json(ctx)?)
        .execute(ctx.db())
        .await?;
    Ok(())
}

async fn advance(
    ctx: &mut Ctx,
    umsatz: Uuid,
    customer_paid_on: Option<NaiveDate>,
    taken_back: bool,
) -> Result<(), Error> {
    sqlx::query("insert into payout_advance (mandant_id, id, umsatz_id, customer_paid_on, recorded_at, taken_back) values ($1, $2, $3, $4, $5, $6)")
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(umsatz)
        .bind(customer_paid_on)
        .bind(ctx.now)
        .bind(taken_back)
        .execute(ctx.db())
        .await?;
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnmarkPayload {
    pub bank_transaction_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PayoutUnmarked {
    pub bank_transaction_id: Uuid,
}

pub struct UnmarkPayout;

impl Command for UnmarkPayout {
    const NAME: &'static str = "bank_transaction.unmark_payout";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "without the mark the credit counts on its own day",
        "ohne die Markierung zählt die Gutschrift an ihrem eigenen Tag.",
    ));
    const DESCRIPTION: &'static str = "Take back the mark of a bank credit as a payment provider's payout (it is none), while it is not linked. It can be marked again. A decision of the person: run by a person, or by an API-Schlüssel the Inhaber granted the class decision.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = UnmarkPayload;
    type Output = PayoutUnmarked;
    async fn handle(p: UnmarkPayload, ctx: &mut Ctx) -> Result<PayoutUnmarked, Error> {
        payout_item(ctx, p.bank_transaction_id).await?;
        ctx.require_person_decision(Self::NAME)?;
        let Some(pr) = der_auszahlung(ctx, p.bank_transaction_id).await? else {
            return Err(not_found("payout", "Diese Auszahlung"));
        };
        let l = crate::abgleich::lage(ctx).await?;
        if !l.zugeordnet(p.bank_transaction_id).is_zero() {
            return Err(validation(
                "this Bankumsatz is linked; undo that link first",
                "Dieser Bankumsatz ist zugeordnet; löse die Zuordnung zuerst.",
            )
            .next("bank_transaction.unassign")
            .next_de("Zuordnung lösen"));
        }
        mark(ctx, p.bank_transaction_id, pr.payment_provider_id, false).await?;
        // An advance recorded with the mark goes with it.
        advance(ctx, p.bank_transaction_id, None, true).await?;
        Ok(PayoutUnmarked {
            bank_transaction_id: p.bank_transaction_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfirmPaymentsPayload {
    pub payment_provider_id: Uuid,
    /// The first and the last day of the period (a Voranmeldungszeitraum or several).
    pub first_day: NaiveDate,
    pub last_day: NaiveDate,
    /// false takes an earlier statement about these days back; default true.
    #[serde(default)]
    pub complete: Option<bool>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PaymentsConfirmed {
    pub complete: bool,
    pub payment_provider_id: Uuid,
    pub first_day: NaiveDate,
    pub last_day: NaiveDate,
    pub confirmed_at: DateTime<Utc>,
}

pub struct SetFacts;

impl Command for SetFacts {
    const NAME: &'static str = "payment_provider.set_facts";
    // It decides the period of many payments, once per provider: a major decision unless the
    // Inhaber takes it off the list.
    const DECISION_AMOUNT: decuma_commands::DecisionAmount = decuma_commands::DecisionAmount::Major;
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(FACTS);
    const DESCRIPTION: &'static str = "State facts about a payment provider that bound the day of a payment: never_before_supply (customers never pay through it before the supply: under Sollversteuerung nothing is asked, except a payout credited before its supply or one that may pay a supply under Istversteuerung), connected_since, buyer_bears_risk (buys_claim: the customer's payment to the buyer counts), ist_supplies_recorded (after Istversteuerung: every supply of that time is recorded; until then a payout not linked holds). clear takes facts back. Can be changed; every statement is kept, and the result names the payouts to review. A decision of the person: run by a person, or by an API-Schlüssel the Inhaber granted the class decision.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = FactsPayload;
    type Output = PaymentProvider;
    async fn handle(p: FactsPayload, ctx: &mut Ctx) -> Result<PaymentProvider, Error> {
        ctx.require_person_decision(Self::NAME)?;
        set_facts(ctx, p).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotPaidPayload {
    pub bank_transaction_id: Uuid,
    /// The last day up to which the customers have not paid; null takes an earlier statement back.
    pub until: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct NotPaid {
    pub bank_transaction_id: Uuid,
    pub until: Option<NaiveDate>,
}

pub struct SetNotPaidUntil;

impl Command for SetNotPaidUntil {
    const NAME: &'static str = "bank_transaction.set_not_paid_until";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(FACTS);
    const DESCRIPTION: &'static str = "State that the customers whose sold claims a payout paid (contract buys_claim) have not paid the buyer up to a day: the Voranmeldungen up to that day no longer wait for this payout. until null takes it back. A decision of the person: run by a person, or by an API-Schlüssel the Inhaber granted the class decision.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = NotPaidPayload;
    type Output = NotPaid;
    async fn handle(p: NotPaidPayload, ctx: &mut Ctx) -> Result<NotPaid, Error> {
        payout_item(ctx, p.bank_transaction_id).await?;
        ctx.require_person_decision(Self::NAME)?;
        let Some(pr) = der_auszahlung(ctx, p.bank_transaction_id).await? else {
            return Err(not_found("payout", "Diese Auszahlung"));
        };
        if p.until.is_some() && pr.contract != Some(ProviderContract::BuysClaim) {
            return Err(validation(
                "only the customer of a sold claim may pay after the payout",
                "Nur der Kunde einer verkauften Forderung kann nach der Auszahlung zahlen.",
            )
            .next("Answer what the contract says (payment_provider.set_contract).")
            .next_de("Beantworte die Frage zum Vertrag."));
        }
        if p.until.is_some_and(|d| d > ctx.heute()) {
            return Err(validation(
                "the day lies in the future",
                "Der Tag liegt in der Zukunft.",
            ));
        }
        sqlx::query("insert into payout_not_paid (mandant_id, id, umsatz_id, until, recorded_at, actor) values ($1, $2, $3, $4, $5, $6)")
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(p.bank_transaction_id)
            .bind(p.until)
            .bind(ctx.now)
            .bind(crate::actor_json(ctx)?)
            .execute(ctx.db())
            .await?;
        Ok(NotPaid {
            bank_transaction_id: p.bank_transaction_id,
            until: p.until,
        })
    }
}

pub struct ConfirmPayments;

impl Command for ConfirmPayments {
    const NAME: &'static str = "payment_provider.confirm_payments";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "the statement that a period is complete decides what is declared in it",
        "die Angabe, dass ein Zeitraum vollständig ist, bestimmt, was darin gemeldet wird.",
    ));
    const DESCRIPTION: &'static str = "State that every customer payment through a provider from one day to another is recorded, by the provider's report of the period (payments per day, not only payouts). Under Istversteuerung each Voranmeldung of a Mandant with a payment provider asks for it; with it a payout not assigned yet no longer holds the period. A decision of the person: run by a person, or by an API-Schlüssel the Inhaber granted the class decision.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ConfirmPaymentsPayload;
    type Output = PaymentsConfirmed;
    async fn handle(p: ConfirmPaymentsPayload, ctx: &mut Ctx) -> Result<PaymentsConfirmed, Error> {
        released_by_confirmation(ctx, &p).await?;
        ctx.require_person_decision(Self::NAME)?;
        lesen(ctx, p.payment_provider_id).await?;
        if p.last_day < p.first_day || p.last_day >= ctx.heute() {
            return Err(validation(
                "the period must be over: give its first and last day, the last one before today",
                "Der Zeitraum muss abgelaufen sein: Gib seinen ersten und letzten Tag an.",
            ));
        }
        sqlx::query(
            "insert into provider_payments_confirmed (mandant_id, id, zahlungsdienstleister_id, von, bis, confirmed_at, actor, complete)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.payment_provider_id)
        .bind(p.first_day)
        .bind(p.last_day)
        .bind(ctx.now)
        .bind(crate::actor_json(ctx)?)
        .bind(p.complete.unwrap_or(true))
        .execute(ctx.db())
        .await?;
        Ok(PaymentsConfirmed {
            complete: p.complete.unwrap_or(true),
            payment_provider_id: p.payment_provider_id,
            first_day: p.first_day,
            last_day: p.last_day,
            confirmed_at: ctx.now,
        })
    }
}

pub struct MarkPayout;

impl Command for MarkPayout {
    const NAME: &'static str = "bank_transaction.mark_payout";
    const DESCRIPTION: &'static str = "Mark a bank credit not linked yet as the payout of a payment provider. A question asks once per provider: under Istversteuerung what the contract says, under Sollversteuerung whether customers pay there before the supply; the Voranmeldungen the payout may concern wait for the answer or the day. Linking the payout to its Posten (bank_transaction.assign) takes the day of the report and the provider's fee as difference bankgebuehr; the fee of a provider in another EU member state then asks how it is taxed.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MarkPayoutPayload;
    type Output = PayoutMarked;
    async fn handle(p: MarkPayoutPayload, ctx: &mut Ctx) -> Result<PayoutMarked, Error> {
        let pr = lesen(ctx, p.payment_provider_id).await?;
        let l = crate::abgleich::lage(ctx).await?;
        let u = l.umsatz(p.umsatz_id)?.clone();
        if u.betrag <= Betrag::ZERO {
            return Err(validation(
                "a payout is a credit",
                "Eine Auszahlung ist eine Gutschrift.",
            ));
        }
        if !l.zugeordnet(u.umsatz_id).is_zero() {
            return Err(validation(
                "this Bankumsatz is linked already; undo that link first",
                "Dieser Bankumsatz ist schon zugeordnet; löse die Zuordnung zuerst.",
            ));
        }
        if let Some(a) = der_auszahlung(ctx, u.umsatz_id).await? {
            if a.payment_provider_id != pr.payment_provider_id {
                return Err(validation(
                    format!("this Bankumsatz is marked as a payout of {} already", a.name),
                    format!("Dieser Bankumsatz ist schon als Auszahlung von {} markiert.", a.name),
                ));
            }
        } else if sqlx::query_scalar::<_, bool>("select exists(select 1 from auszahlung where umsatz_id = $1)")
            .bind(u.umsatz_id)
            .fetch_one(ctx.db())
            .await?
        {
            // Unmarked before: the newest mark decides, also of another provider.
            mark(ctx, u.umsatz_id, pr.payment_provider_id, true).await?;
        } else {
            sqlx::query("insert into auszahlung (mandant_id, id, umsatz_id, zahlungsdienstleister_id, erfasst_am) values ($1, $2, $3, $4, $5)")
                .bind(ctx.target.id())
                .bind(Uuid::new_v4())
                .bind(u.umsatz_id)
                .bind(pr.payment_provider_id)
                .bind(ctx.now)
                .execute(ctx.db())
                .await?;
        }
        if let Some(a) = &p.advance {
            advance(ctx, u.umsatz_id, a.customer_paid_on, false).await?;
        }
        let pr = lesen(ctx, p.payment_provider_id).await?;
        let mut tax = Tax::load(ctx).await?;
        let needs = needs_day(ctx, &mut tax, u.buchungstag, pr.ist_supplies_recorded_until).await?;
        let receipt = needs == Receipt::Yes;
        let question_id = if pr.contract.is_none() && receipt {
            Some(ask_contract(ctx, &pr, u.umsatz_id).await?)
        } else if tax.exempt(u.buchungstag) || pr.terms().unlinked(u.buchungstag, needs != Receipt::No).is_none() {
            None
        } else if !receipt && pr.never_before_supply.is_none() {
            Some(ask_before_supply(ctx, &pr, u.umsatz_id).await?)
        } else if pr.contract.is_none() {
            Some(ask_contract(ctx, &pr, u.umsatz_id).await?)
        } else {
            None
        };
        Ok(PayoutMarked {
            umsatz_id: u.umsatz_id,
            payment_provider_id: pr.payment_provider_id,
            question_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, d).unwrap()
    }
    fn month(d: NaiveDate) -> (NaiveDate, NaiveDate) {
        let von = d.with_day(1).unwrap();
        (von, crate::supply_date::credit_counts_with(von))
    }

    /// Regeln 9 and 10 (catalog ustva-ist-016): which periods not transmitted yet wait.
    #[test]
    fn how_far_an_open_payout_holds_the_periods() {
        let o = |credit, earliest, advance: Option<Advance>| Unsettled {
            umsatz_id: Uuid::nil(),
            credit,
            linked: None,
            contract_known: advance.is_none(),
            statement_open: false,
            days: vec![(earliest, Some(credit))],
            advance,
            not_paid_until: None,
            ist_unconfirmed: None,
            payment_provider_id: Uuid::nil(),
            provider_name: "P".into(),
        };
        let waits = |o: &Unsettled, reports: &[u32], filed: &[u32], until: u32| -> Vec<u32> {
            (1..=until)
                .filter(|m| !filed.contains(m))
                .filter(|m| {
                    let (von, bis) = month(t(*m, 1));
                    o.holds(von, bis, reports.contains(m))
                })
                .collect()
        };
        let p = o(t(4, 2), Some(t(2, 20)), None);
        assert_eq!(waits(&p, &[], &[1], 6), [2, 3, 4]);
        assert_eq!(waits(&p, &[2], &[1], 6), [3, 4]);
        assert!(waits(&p, &[2, 3, 4], &[1], 6).is_empty());
        assert_eq!(waits(&p, &[], &[1, 2], 6), [3, 4]);
        // Linked on the day of its credit: the confirmation of the period does not settle its day.
        let mut on_credit = o(t(4, 2), Some(t(2, 20)), None);
        on_credit.linked = Some(Betrag::ONE);
        assert_eq!(waits(&on_credit, &[2, 3, 4], &[1], 6), [2, 3, 4]);
        let known = o(
            t(4, 28),
            None,
            Some(Advance {
                customer_paid_on: Some(t(6, 5)),
            }),
        );
        assert_eq!(waits(&known, &[], &[1, 2, 3], 8), [4, 5, 6]);
        let unknown = o(t(4, 28), None, Some(Advance { customer_paid_on: None }));
        assert_eq!(waits(&unknown, &[], &[1, 2, 3], 6), [4, 5, 6]);
    }

    /// The rows of the catalogs are run by the case runner (ustva-soll-anzahlung-004, ustva-ist-017); here the
    /// Istversteuerung and the refusals.
    #[test]
    fn the_contract_decides_the_receipt_day() {
        use ProviderContract::*;
        let supply = |on_receipt| Supply {
            day: Some(t(3, 10)),
            on_receipt,
            ku_until: None,
        };
        let r = |c, ist, paid, stated| {
            let terms = Terms {
                contract: c,
                ..Default::default()
            };
            let d = PayoutDays {
                credit: t(4, 2),
                customer_paid_on: paid,
                stated,
                advance: None,
                not_paid_until: None,
            };
            receipt_day("P", &terms, &[supply(ist)], d, &month)
        };
        let ok = |c, paid, stated| r(c, true, paid, stated).ok();
        // Under Soll after the supply the day decides nothing; without a bound it may come before.
        assert_eq!(r(None, false, Some(t(3, 31)), None).ok(), Some(t(3, 31)));
        assert!(r(Some(Collects), false, None, None).is_err());
        assert_eq!(ok(None, Some(t(3, 31)), None), None);
        assert_eq!(ok(None, Some(t(4, 1)), None), Some(t(4, 1)));
        assert_eq!(ok(Some(Collects), None, None), None);
        assert_eq!(ok(Some(Collects), Some(t(3, 31)), None), Some(t(3, 31)));
        // An advance: paid out in an earlier period than the arrival.
        assert_eq!(ok(Some(Collects), Some(t(5, 4)), None), None);
        assert_eq!(ok(Some(BuysClaim), Some(t(3, 31)), None), None);
        assert_eq!(ok(Some(BuysClaim), Some(t(3, 31)), Some(t(3, 31))), Some(t(3, 31)));
        assert_eq!(ok(Some(PlatformIsCustomer), None, None), Some(t(4, 2)));
        assert_eq!(ok(Some(PlatformIsCustomer), None, Some(t(3, 30))), Some(t(3, 30)));
        // A stated day lies between the possible days.
        assert_eq!(ok(Some(PlatformIsCustomer), None, Some(t(4, 9))), None);
        assert_eq!(ok(Some(BuysClaim), None, Some(t(7, 1))), None);
        assert_eq!(ok(Some(BuysClaim), Some(t(3, 31)), Some(t(5, 1))), None);
        assert_eq!(ok(Some(BuysClaim), Some(t(5, 4)), Some(t(5, 4))), Some(t(5, 4)));
        assert_eq!(ok(Some(Collects), Some(t(5, 4)), Some(t(6, 1))), None);
        assert_eq!(ok(Some(Collects), Some(t(5, 4)), Some(t(5, 4))), Some(t(5, 4)));
        // A refusal says what to give, no legal open point.
        for c in [None, Some(Collects), Some(BuysClaim)] {
            for paid in [None, Some(t(5, 4))] {
                if let Err(e) = r(c, true, paid, None) {
                    assert!(
                        !format!("{e:?}").contains("steht nicht fest") && !format!("{e:?}").contains("not determined")
                    );
                }
            }
        }
    }
}
