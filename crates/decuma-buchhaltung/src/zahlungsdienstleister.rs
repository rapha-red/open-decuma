//! Payment providers (Zahlungsdienstleister): master data with a person's answer about the contract,
//! which decides the day a payment through the provider is received under Istversteuerung, the
//! marker of a bank credit as a provider's payout, and the question how the provider's fee is taxed.
//!
//! kb umsatzsteuer/soll-und-istversteuerung.md, "Vereinnahmung über Zahlungsdienstleister und
//! Marktplätze" (Regeln 1 to 8; § 13 Abs. 1 Nr. 1 Buchst. b UStG, Abschnitt 17.1 Abs. 6 Satz 2 UStAE,
//! BFH XI R 15/22): a provider that collects for the Unternehmer: the day the customer's payment
//! arrived there; a bought claim: the day is asked; a platform that is the customer: its payment.
//! Nothing is chosen: the answer assesses a contract, every answer is kept, the newest counts.
//! kb umsatzsteuer/saas-erloese-und-stripe.md, "Ergebnis": the fee of a provider seated in another
//! EU member state is its own Eingangsleistung, tax-free under § 4 Nr. 8 Buchst. d UStG (no entry)
//! or taxable with § 13b Abs. 1 UStG (Kennzahl 46, 47 and 67); the provider's statement decides, and
//! until it is classified it stays open with a Rückfrage (catalog ustva-rc-zahlungsgebuehr-001).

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
    /// Payouts whose payments still count on another day than the contract says.
    pub payouts_to_review: Vec<PayoutToReview>,
    /// The transmitted Voranmeldungen these payouts may have changed; nothing is corrected by itself.
    pub filed_periods: Vec<String>,
    pub created_at: DateTime<Utc>,
}

type Zeile = (Uuid, String, String, Option<String>, DateTime<Utc>);

const SQL: &str = "select id, name, sitz, vereinnahmung, angelegt_am from zahlungsdienstleister";

async fn aus_zeile(ctx: &mut Ctx, z: Zeile) -> Result<PaymentProvider, Error> {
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
    let mut p = PaymentProvider {
        payment_provider_id: z.0,
        name: z.1,
        seat: serde_json::from_value(json!(z.2)).unwrap_or(Seat::Inland),
        contract,
        contract_answers,
        payouts_to_review: vec![],
        filed_periods: vec![],
        created_at: z.4,
    };
    for o in unsettled(ctx, Some(p.payment_provider_id)).await? {
        if let Some(amount) = o.linked {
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
    let z: Option<Zeile> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SQL} where id = $1")))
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

/// A payout under Istversteuerung whose payments have no settled day of receipt.
pub struct Unsettled {
    pub umsatz_id: Uuid,
    pub credit: NaiveDate,
    /// The amount, when it is linked on the day of the credit; none while it is not linked.
    pub linked: Option<Betrag>,
    /// The contract is answered; only the day is missing.
    pub contract_known: bool,
    /// The earliest known day of the linked Posten (supply or invoice): no customer paid before it.
    pub earliest: Option<NaiveDate>,
    pub advance: Option<Advance>,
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
    /// "Vereinnahmung über Zahlungsdienstleister und Marktplätze", Regeln 4, 9 and 10: product rules;
    /// a transmitted period is never blocked, Regel 7 corrects it). `complete`: the provider's report
    /// of the whole period is recorded, or a person confirmed it.
    pub fn holds(&self, von: NaiveDate, bis: NaiveDate, complete: bool) -> bool {
        if let Some(a) = self.advance
            && bis >= self.credit
            && a.customer_paid_on.is_none_or(|d| von <= d)
        {
            return true;
        }
        let back = von <= self.credit && self.earliest.is_none_or(|e| bis >= e);
        // A payout linked on the day of its credit is assigned: no report settles its day (Regel 9).
        back && !(complete && self.contract_known && self.linked.is_none())
    }
}

/// Istversteuerung of a Mandant that is no Kleinunternehmer on that day.
async fn ist(ctx: &mut Ctx, tag: NaiveDate) -> Result<bool, Error> {
    let s = regeln::status(ctx, tag).await?;
    Ok(s.ist && !s.kleinunternehmer)
}

/// Whether the period has a day under Istversteuerung of a Mandant that is no Kleinunternehmer.
pub async fn ist_in(ctx: &mut Ctx, von: NaiveDate, bis: NaiveDate) -> Result<bool, Error> {
    Ok(ist(ctx, von).await? || ist(ctx, bis).await?)
}

/// The last day under Istversteuerung up to `credit` (a change of the Besteuerungsart before it; no fixed
/// distance, kb Regel 9); none: never.
async fn last_ist(ctx: &mut Ctx, credit: NaiveDate) -> Result<Option<NaiveDate>, Error> {
    if ist(ctx, credit).await? {
        return Ok(Some(credit));
    }
    let changes: Vec<NaiveDate> = sqlx::query_scalar(
        "select distinct gueltig_ab from stammdaten_stand
         where feld in ('besteuerungsart', 'kleinunternehmer') and gueltig_ab <= $1 order by 1 desc",
    )
    .bind(credit)
    .fetch_all(ctx.db())
    .await?;
    for last in changes.into_iter().filter_map(|d| d.pred_opt()) {
        if ist(ctx, last).await? {
            return Ok(Some(last));
        }
    }
    Ok(None)
}

/// Whether the payments of a credit not linked may need their day: under Istversteuerung, while the period
/// of the last such day is not filed, or with an open Posten dated under it (its tax counts on payment,
/// whatever is filed: a filed period is corrected, Regel 7).
async fn needs_day(ctx: &mut Ctx, credit: NaiveDate) -> Result<bool, Error> {
    let Some(last) = last_ist(ctx, credit).await? else {
        return Ok(false);
    };
    if last == credit {
        return Ok(true);
    }
    match period(ctx, last).await? {
        Some((von, bis)) if filed(ctx, von, bis).await? => {}
        _ => return Ok(true),
    }
    for p in crate::zahlung::alle(ctx, credit, None).await? {
        if p.art == crate::zahlung::Art::Forderung
            && p.rest > Betrag::ZERO
            && ist(ctx, p.leistungsdatum.unwrap_or(p.datum)).await?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the link of a credit to these Posten needs the day of receipt: the credit is under
/// Istversteuerung, or one of them is dated under it. What is filed does not matter here.
async fn link_needs_day(ctx: &mut Ctx, credit: NaiveDate, posten: &[Uuid]) -> Result<bool, Error> {
    if ist(ctx, credit).await? {
        return Ok(true);
    }
    for id in posten {
        let p = crate::zahlung::einer(ctx, *id).await?;
        if ist(ctx, p.leistungsdatum.unwrap_or(p.datum)).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The payouts without a settled day (Regel 4): not linked, or linked on a day the contract does not
/// count by the newest answer. A link of the time before the contract question to a payment recorded by
/// hand is settled for the day of the customer's payment only.
pub async fn unsettled(ctx: &mut Ctx, provider: Option<Uuid>) -> Result<Vec<Unsettled>, Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        credit: NaiveDate,
        betrag: Betrag,
        name: String,
        provider: Uuid,
        contract: Option<String>,
        links: i64,
        by_hand: bool,
        old_day: Option<String>,
        days: Vec<NaiveDate>,
        posten_days: Vec<NaiveDate>,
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
           l.links, l.by_hand, l.days, l.posten_days, v.umsatz_id is not null as advance, v.customer_paid_on as advance_paid_on,
           k.contract as basis, k.customer_paid_on as basis_paid_on, k.stated as basis_stated
         from auszahlung a join bankumsatz u on u.id = a.umsatz_id
         left join lateral (select * from payout_mark x where x.umsatz_id = u.id order by x.nr desc limit 1) m on true
         join zahlungsdienstleister p on p.id = coalesce(m.zahlungsdienstleister_id, a.zahlungsdienstleister_id)
         left join lateral (select x.umsatz_id, x.customer_paid_on from payout_advance x where x.umsatz_id = u.id order by x.nr desc limit 1) v on true
         left join lateral (select x.contract, x.customer_paid_on, x.stated from payout_basis x where x.umsatz_id = u.id order by x.nr desc limit 1) k on true
         cross join lateral (select count(*) as links,
             coalesce(bool_and(not o.eigene_buchung), false) as by_hand,
             coalesce(array_agg(z.datum) filter (where z.weg = 'payment_provider'), '{}') as days,
             coalesce(array_agg(coalesce((select (d.felder->'leistungsdatum'->>'wert')::date from buchung_beleg g join belegdaten d on d.beleg_id = g.beleg_id
               where g.buchung_id = z.posten_id order by d.nr desc limit 1), (select b.datum from buchung b where b.id = z.posten_id)))
               filter (where z.posten_id is not null), '{}') as posten_days
           from zuordnung o left join zahlung z on z.buchung_id = o.buchung_id
           where o.umsatz_id = u.id
             and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id)
             and not exists (select 1 from buchung s where s.storno_von = o.buchung_id)) l
         where ($1::uuid is null or p.id = $1)
           and coalesce(m.marked, true)
         order by u.buchungstag, u.id",
    )
    .bind(provider)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for r in rows {
        // Not linked: the hold, which the Meldung applies to its unfiled periods under Istversteuerung.
        // Linked: by the credit and the days of its Posten.
        let mut relevant = match r.links > 0 {
            false => last_ist(ctx, r.credit).await?.is_some(),
            true => ist(ctx, r.credit).await?,
        };
        for day in &r.posten_days {
            relevant = relevant || ist(ctx, *day).await?;
        }
        if !relevant {
            continue;
        }
        let contract = r.contract.as_deref().and_then(ProviderContract::aus);
        let platform = contract == Some(ProviderContract::PlatformIsCustomer);
        let mut settled = match (r.links > 0, r.days.is_empty()) {
            (false, _) => platform,
            (true, true) => platform || r.by_hand && r.old_day.as_deref() == Some("customer_payment"),
            (true, false) => true,
        };
        // Linked with days: each is the one the newest answer gives.
        for day in &r.days {
            let customer_paid_on = r.basis_paid_on.or(r.basis_stated.is_none().then_some(*day));
            let same = match customer_paid_on {
                Some(d) => same_period(ctx, r.credit, d).await?,
                None => false,
            };
            let days = PayoutDays {
                credit: r.credit,
                customer_paid_on,
                // A stated day assesses the contract of its time.
                stated: r.basis_stated.filter(|_| r.basis == r.contract),
                same_period: same,
            };
            settled &= receipt_day(&r.name, contract, true, days).is_ok_and(|d| d == *day);
        }
        if !settled {
            out.push(Unsettled {
                umsatz_id: r.id,
                credit: r.credit,
                linked: (r.links > 0).then_some(r.betrag),
                contract_known: contract.is_some(),
                // No day of an order is recorded, and a customer may pay with the order (Regel 9).
                earliest: None,
                // The customer's payment for a bought claim may come after its price (Regel 3).
                advance: (r.advance || contract == Some(ProviderContract::BuysClaim)).then_some(Advance {
                    customer_paid_on: r.advance_paid_on,
                }),
                payment_provider_id: r.provider,
                provider_name: r.name.clone(),
            });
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

/// Under Istversteuerung a marked payout is linked with the day of its payments (posten with
/// customer_paid_on, or provider_payments), never by a payment recorded by bank, a capture or "kein Beleg":
/// those count on the day of the credit. A platform that is the customer pays with the credit.
/// `days`: those of the supplies it would pay.
pub(crate) async fn refuse_credit_day(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    credit: NaiveDate,
    days: &[NaiveDate],
) -> Result<(), Error> {
    if p.contract == Some(ProviderContract::PlatformIsCustomer) {
        return Ok(());
    }
    let mut needed = needs_day(ctx, credit).await?;
    for day in days {
        needed = needed || ist(ctx, *day).await?;
    }
    if !needed {
        return Ok(());
    }
    Err(validation(
        format!("this credit is a payout of {}: its payments count on the day they arrived there, which this way does not take", p.name),
        format!("Diese Gutschrift ist eine Auszahlung von {}: Die Zahlungen zählen an dem Tag, an dem sie dort eingegangen sind; auf diesem Weg lässt er sich nicht angeben.", p.name),
    )
    .next("Capture the invoice as noch_offen, then link the payout to its Posten with customer_paid_on, or record each payment (payment.record, weg payment_provider) and link with provider_payments. Not a payout: a person unmarks it (bank_transaction.unmark_payout).")
    .next_de("Erfasse die Rechnung als noch offen und ordne die Auszahlung dann ihrem Posten mit dem Tag aus dem Bericht zu. Ist es keine Auszahlung, nimm die Markierung zurück."))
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

/// The Voranmeldungszeitraum that holds `tag`; none without one (then the calendar year compares).
async fn period(ctx: &mut Ctx, tag: NaiveDate) -> Result<Option<(NaiveDate, NaiveDate)>, Error> {
    let rows: Vec<(NaiveDate, serde_json::Value)> = sqlx::query_as(
        "select gueltig_ab, wert from stammdaten_stand where feld = 'voranmeldungszeitraum' order by gueltig_ab desc",
    )
    .fetch_all(ctx.db())
    .await?;
    let vaz = |d: NaiveDate| {
        rows.iter()
            .find(|(ab, _)| *ab <= d)
            .and_then(|(_, w)| serde_json::from_value(w.clone()).ok())
    };
    Ok(decuma_mandant::fristen::zeitraeume(tag.year(), vaz)
        .into_iter()
        .find(|z| z.von <= tag && tag <= z.bis)
        .map(|z| (z.von, z.bis)))
}

/// Whether both days lie in one Voranmeldungszeitraum.
pub(crate) async fn same_period(ctx: &mut Ctx, a: NaiveDate, b: NaiveDate) -> Result<bool, Error> {
    Ok(match period(ctx, a).await? {
        Some((von, bis)) => von <= b && b <= bis,
        None => a.year() == b.year(),
    })
}

/// The days known of a payout: its credit, the day the customer's payment arrived at the provider
/// by its report, and the day a person stated.
#[derive(Clone, Copy)]
pub struct PayoutDays {
    pub credit: NaiveDate,
    pub customer_paid_on: Option<NaiveDate>,
    pub stated: Option<NaiveDate>,
    /// Both the arrival and the credit lie in one Voranmeldungszeitraum.
    pub same_period: bool,
}

/// The day the payments of a payout count as received (Regeln 1 to 4; catalogs ustva-ist-011, -013,
/// -015). Under Sollversteuerung the arrival by the report, else the credit. Under Istversteuerung:
/// arrival and credit in one Voranmeldungszeitraum, nothing is asked; a provider that collects, the
/// arrival (an earlier payout is an advance: asked); a bought claim, the day a person states; a
/// platform that is the customer, its payment (a credit for use or a set-off, stated); the contract
/// open, refused.
pub fn receipt_day(
    provider: &str,
    contract: Option<ProviderContract>,
    ist: bool,
    d: PayoutDays,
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
    match (contract, d.customer_paid_on) {
        _ if !ist => Ok(d.customer_paid_on.unwrap_or(d.credit)),
        (Some(PlatformIsCustomer), _) => between(d.stated.unwrap_or(d.credit), d.credit),
        (_, Some(paid)) if d.same_period => Ok(paid),
        (Some(Collects), Some(paid)) if paid <= d.credit => Ok(paid),
        (Some(Collects), Some(paid)) => match d.stated {
            Some(day) if (d.credit..=paid).contains(&day) => Ok(day),
            Some(_) => outside(),
            None => ask_day(
                "the payout was credited in an earlier Voranmeldungszeitraum than the customer's payment arrived at the provider (an advance): state the day of receipt",
                format!("Die Auszahlung von {provider} kam in einem früheren Voranmeldungszeitraum als die Zahlung des Kunden beim Anbieter (Vorschuss). Gib den Tag der Vereinnahmung an."),
            ),
        },
        (Some(Collects), None) => Err(validation(
            format!("the payment counts on the day it arrived at {provider}; the bank credit does not carry that day"),
            format!("Die Zahlung zählt an dem Tag, an dem sie bei {provider} eingegangen ist. Die Gutschrift nennt ihn nicht."),
        )
        .next("Give customer_paid_on, the day of the provider's report, with the link; payments of several days: record each one (payment.record, weg payment_provider), then link the payout to them (bank_transaction.assign with provider_payments).")
        .next_de("Gib den Tag aus dem Bericht des Anbieters an. Enthält die Auszahlung Zahlungen mehrerer Tage, erfasse jede mit ihrem Tag und ordne die Auszahlung ihnen zu.")),
        (Some(BuysClaim), paid) => match d.stated {
            Some(day) => between(day, paid.map_or(d.credit, |p| p.max(d.credit))),
            None => ask_day(
                "the provider buys the claim; the purchase price and the customer's payment lie in different Voranmeldungszeiträume: state the day of receipt",
                format!("{provider} kauft deine Forderungen. Liegen Kaufpreis und Zahlung des Kunden in verschiedenen Voranmeldungszeiträumen, gib den Tag der Vereinnahmung an. Für noch nicht erbrachte Leistungen nennt Abschnitt 13.1 Abs. 4 und 5 UStAE die Zahlung des Kunden."),
            ),
        },
        (None, _) => Err(validation(
            format!("what the contract with {provider} says is not answered yet; it decides the period of the payment"),
            format!("Was der Vertrag mit {provider} sagt, ist noch nicht beantwortet. Davon hängt der Zeitraum der Zahlung ab."),
        )
        .next("A person answers the question about the contract (payment_provider.set_contract or question.answer): collects (the usual case: the day the customer's payment arrives at the provider), buys_claim or platform_is_customer.")
        .next_de("Beantworte die Frage zum Vertrag. Zieht der Anbieter für dich ein (Regelfall), zählt der Tag, an dem die Zahlung des Kunden bei ihm eingeht.")),
    }
}

/// [`receipt_day`] of a marked payout; a stated day only from a person. `posten`: those it is linked to.
pub(crate) async fn payout_day(
    ctx: &mut Ctx,
    p: &PaymentProvider,
    credit: NaiveDate,
    customer_paid_on: Option<NaiveDate>,
    stated: Option<NaiveDate>,
    posten: Option<&[Uuid]>,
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
    let ist = match posten {
        Some(ids) => link_needs_day(ctx, credit, ids).await?,
        None => needs_day(ctx, credit).await?,
    } || match customer_paid_on {
        Some(d) => self::ist(ctx, d).await?,
        None => false,
    };
    let same_period = match customer_paid_on {
        Some(d) => same_period(ctx, credit, d).await?,
        None => false,
    };
    receipt_day(
        &p.name,
        p.contract,
        ist,
        PayoutDays {
            credit,
            customer_paid_on,
            stated,
            same_period,
        },
    )
}

fn person(ctx: &Ctx) -> bool {
    matches!(ctx.actor, decuma_commands::Actor::Human { .. })
}

/// Why no program answers, over any of the ways to it.
const ASSESSMENT: (&str, &str) = (
    "the answer assesses a contract and decides the period of many payments",
    "die Antwort würdigt einen Vertrag und bestimmt den Zeitraum vieler Zahlungen.",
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
    Ok(p)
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

/// The Geldtransit Konto: the customer's payment is at the provider until the payout.
async fn transit(ctx: &mut Ctx, tag: NaiveDate) -> Result<String, Error> {
    crate::zahlung::regel_konto(ctx, tag, "1460").await
}

/// The Konto of a payment recorded by hand on the day it arrived at the provider. Under
/// Istversteuerung only with a provider that collects: else the payout carries the day.
pub(crate) async fn payment_konto(ctx: &mut Ctx, id: Option<Uuid>, tag: NaiveDate) -> Result<String, Error> {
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
    if ist(ctx, tag).await? && p.contract != Some(ProviderContract::Collects) {
        return Err(validation(
            format!("a payment is recorded on the day it arrived at {} only when the provider collects for you", p.name),
            format!("Den Tag des Eingangs bei {} erfasst du nur, wenn der Anbieter für dich einzieht.", p.name),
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
    credit: NaiveDate,
    customer_paid_on: Option<NaiveDate>,
    stated: Option<NaiveDate>,
    posten: &[Uuid],
) -> Result<Option<(String, NaiveDate)>, Error> {
    let tag = payout_day(ctx, p, credit, customer_paid_on, stated, Some(posten)).await?;
    if tag == credit && customer_paid_on.is_none() && stated.is_none() {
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
    extra: Vec<journal::Zeile>,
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
    credit: NaiveDate,
    ids: &[Uuid],
) -> Result<Betrag, Error> {
    let rows: Vec<(Uuid, NaiveDate, Betrag)> = sqlx::query_as(
        "select z.buchung_id, min(z.datum), sum(z.betrag) from zahlung z where z.buchung_id = any($1) and z.weg = 'payment_provider'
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
    for (_, tag, _) in &rows {
        let day = payout_day(ctx, p, credit, Some(*tag), None, None).await?;
        if !same_period(ctx, day, *tag).await? {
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
    zeilen.push(journal::Zeile {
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
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(ASSESSMENT);
    const DESCRIPTION: &'static str = "Answer what the contract with a payment provider says; it decides the day a payment through it is received under Istversteuerung. collects (the usual case): the day the customer's payment arrived at the provider by its report, for a direct debit or transfer the arrival, not the order. buys_claim: the day is asked per payout. platform_is_customer: its payment to you. Can be changed; every answer is kept. Nothing is recomputed: the result names the payouts to review and the transmitted Voranmeldungen they concern. Run by a person only: it assesses a contract.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ContractPayload;
    type Output = PaymentProvider;
    async fn handle(p: ContractPayload, ctx: &mut Ctx) -> Result<PaymentProvider, Error> {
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
        let z: Vec<Zeile> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SQL} order by name, id")))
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
    /// The Rückfrage about the contract (Istversteuerung, not answered yet).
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
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "without the mark the credit counts on its own day",
        "ohne die Markierung zählt die Gutschrift an ihrem eigenen Tag.",
    ));
    const DESCRIPTION: &'static str = "Take back the mark of a bank credit as a payment provider's payout (it is none), while it is not linked. It can be marked again. Run by a person only.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = UnmarkPayload;
    type Output = PayoutUnmarked;
    async fn handle(p: UnmarkPayload, ctx: &mut Ctx) -> Result<PayoutUnmarked, Error> {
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

pub struct ConfirmPayments;

impl Command for ConfirmPayments {
    const NAME: &'static str = "payment_provider.confirm_payments";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "the statement that a period is complete decides what is declared in it",
        "die Angabe, dass ein Zeitraum vollständig ist, bestimmt, was darin gemeldet wird.",
    ));
    const DESCRIPTION: &'static str = "State that every customer payment through a provider from one day to another is recorded, by the provider's report of the period (payments per day, not only payouts). Under Istversteuerung each Voranmeldung of a Mandant with a payment provider asks for it; with it a payout not assigned yet no longer holds the period. Run by a person only.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ConfirmPaymentsPayload;
    type Output = PaymentsConfirmed;
    async fn handle(p: ConfirmPaymentsPayload, ctx: &mut Ctx) -> Result<PaymentsConfirmed, Error> {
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
    const DESCRIPTION: &'static str = "Mark a bank credit not linked yet as the payout of a payment provider. Under Istversteuerung a question asks once per provider what the contract says, and the Voranmeldungen the payout may concern wait for the answer and the day. Linking the payout to its Posten (bank_transaction.assign) takes the day of the report and the provider's fee as difference bankgebuehr; the fee of a provider in another EU member state then asks how it is taxed.";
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
            sqlx::query("insert into payout_advance (mandant_id, id, umsatz_id, customer_paid_on, recorded_at) values ($1, $2, $3, $4, $5)")
                .bind(ctx.target.id())
                .bind(Uuid::new_v4())
                .bind(u.umsatz_id)
                .bind(a.customer_paid_on)
                .bind(ctx.now)
                .execute(ctx.db())
                .await?;
        }
        let ist = needs_day(ctx, u.buchungstag).await?;
        let question: Option<Uuid> = sqlx::query_scalar(
            "select id from rueckfrage where art = $1 and zustand = 'offen' and bezug->>'payment_provider_id' = $2 limit 1",
        )
        .bind(CONTRACT_QUESTION)
        .bind(pr.payment_provider_id.to_string())
        .fetch_optional(ctx.db())
        .await?;
        let mut question_id = question.filter(|_| ist && pr.contract.is_none());
        if ist && pr.contract.is_none() && question.is_none() {
            let b = betrieb(ctx, None).await?;
            let v = eingang::vorgang_anlegen(ctx, b).await?;
            let n = &pr.name;
            question_id = Some(
                eingang::rueckfrage_anlegen(
                    ctx,
                    v,
                    CONTRACT_QUESTION,
                    &ProviderContract::ANSWERS,
                    json!({
                        "umsatz_id": u.umsatz_id,
                        "payment_provider_id": pr.payment_provider_id,
                        "proposed": ProviderContract::Collects,
                        "zeile": format!("Vertrag mit {n}"),
                        "frage_de": format!("Zieht {n} die Zahlungen deiner Kunden für dich ein, kauft {n} deine Forderungen, oder ist {n} selbst dein Kunde? Das steht in deinem Vertrag."),
                        "frage_en": format!("Does {n} collect your customers' payments for you, buy your claims, or is it your customer itself? Your contract says which."),
                        "antwort_texte_de": { "collects": "Zieht für mich ein", "buys_claim": "Kauft meine Forderungen", "platform_is_customer": "Ist selbst mein Kunde" },
                        "antwort_texte_en": { "collects": "Collects for me", "buys_claim": "Buys my claims", "platform_is_customer": "Is my customer itself" },
                    }),
                )
                .await?,
            );
            sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
                .bind(ctx.target.id())
                .bind(u.umsatz_id)
                .bind(v)
                .execute(ctx.db())
                .await?;
        }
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

    /// Regeln 9 and 10 (catalog ustva-ist-016): which periods not transmitted yet wait.
    #[test]
    fn how_far_an_open_payout_holds_the_periods() {
        let t = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let o = |credit, earliest, advance: Option<Advance>| Unsettled {
            umsatz_id: Uuid::nil(),
            credit,
            linked: None,
            contract_known: advance.is_none(),
            earliest,
            advance,
            payment_provider_id: Uuid::nil(),
            provider_name: "P".into(),
        };
        let waits = |o: &Unsettled, reports: &[u32], filed: &[u32], until: u32| -> Vec<u32> {
            (1..=until)
                .filter(|m| !filed.contains(m))
                .filter(|m| {
                    let von = t(*m, 1);
                    let bis = crate::supply_date::credit_counts_with(von);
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
        let mut on_credit = o(t(4, 2), None, None);
        on_credit.linked = Some(Betrag::ONE);
        on_credit.earliest = Some(t(2, 20));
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

    #[test]
    fn the_contract_decides_the_receipt_day_under_ist() {
        let t = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let days = |paid: Option<NaiveDate>, stated: Option<NaiveDate>| PayoutDays {
            credit: t(4, 2),
            customer_paid_on: paid,
            stated,
            same_period: paid.is_some_and(|p| p.format("%m").to_string() == "04"),
        };
        use ProviderContract::*;
        let r = |c, ist, paid, stated| receipt_day("P", c, ist, days(paid, stated)).ok();
        assert_eq!(r(None, false, None, None), Some(t(4, 2)));
        assert_eq!(r(None, true, Some(t(3, 31)), None), None);
        assert_eq!(r(None, true, Some(t(4, 1)), None), Some(t(4, 1)));
        assert_eq!(r(Some(Collects), true, None, None), None);
        assert_eq!(r(Some(Collects), true, Some(t(3, 31)), None), Some(t(3, 31)));
        // An advance: paid out in an earlier period than the arrival.
        assert_eq!(r(Some(Collects), true, Some(t(5, 4)), None), None);
        assert_eq!(r(Some(BuysClaim), true, Some(t(3, 31)), None), None);
        assert_eq!(r(Some(BuysClaim), true, Some(t(3, 31)), Some(t(3, 31))), Some(t(3, 31)));
        assert_eq!(r(Some(PlatformIsCustomer), true, None, None), Some(t(4, 2)));
        assert_eq!(r(Some(PlatformIsCustomer), true, None, Some(t(3, 30))), Some(t(3, 30)));
        // A stated day lies between the possible days.
        assert_eq!(r(Some(PlatformIsCustomer), true, None, Some(t(4, 9))), None);
        assert_eq!(r(Some(BuysClaim), true, None, Some(t(7, 1))), None);
        assert_eq!(r(Some(BuysClaim), true, Some(t(3, 31)), Some(t(5, 1))), None);
        assert_eq!(r(Some(BuysClaim), true, Some(t(5, 4)), Some(t(5, 4))), Some(t(5, 4)));
        assert_eq!(r(Some(Collects), true, Some(t(5, 4)), Some(t(6, 1))), None);
        assert_eq!(r(Some(Collects), true, Some(t(5, 4)), Some(t(5, 4))), Some(t(5, 4)));
        // A refusal says what to give, no legal open point.
        for c in [None, Some(Collects), Some(BuysClaim)] {
            for paid in [None, Some(t(5, 4))] {
                if let Err(e) = receipt_day("P", c, true, days(paid, None)) {
                    assert!(
                        !format!("{e:?}").contains("steht nicht fest") && !format!("{e:?}").contains("not determined")
                    );
                }
            }
        }
    }
}
