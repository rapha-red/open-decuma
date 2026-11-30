//! Payment providers (Zahlungsdienstleister, ustva9): master data with one method per provider for
//! the day a payment through it counts as received under Istversteuerung, the marker of a bank
//! credit as a provider's payout, and the question how the provider's fee is taxed.
//!
//! kb umsatzsteuer/soll-und-istversteuerung.md, "Vereinnahmung über Zahlungsdienstleister und
//! Marktplätze": which of the three days (the customer's payment to the provider, the available
//! balance there, the credit of the payout to the Bankkonto) is the receipt no source decides; the
//! product asks once per provider, stores the answer with its date and applies it uniformly.
//! kb umsatzsteuer/saas-erloese-und-stripe.md, "Ergebnis": the fee of a provider seated in another
//! EU member state is its own Eingangsleistung, tax-free under § 4 Nr. 8 Buchst. d UStG (no entry)
//! or taxable with § 13b Abs. 1 UStG (Kennzahl 46, 47 and 67); the provider's statement decides, and
//! until it is classified it stays open with a Rückfrage (catalog ustva-rc-zahlungsgebuehr-001).

use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::eingang::{self, Leer};
use crate::journal::{self, Basis, Neu, Seite};
use crate::regeln::{self, Tage};
use crate::{DE, betrieb, not_found, validation};

/// Rückfrage: which day counts as receipt for payouts of a provider (answers: the methods).
pub const METHODE_RUECKFRAGE: &str = "payout_receipt_method";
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptMethod {
    /// The day the customer paid the provider.
    CustomerPayment,
    /// The day the amount became available in the balance at the provider.
    AvailableBalance,
    /// The day the payout is credited to the Bankkonto.
    BankCredit,
}

impl ReceiptMethod {
    fn as_str(self) -> &'static str {
        match self {
            ReceiptMethod::CustomerPayment => "customer_payment",
            ReceiptMethod::AvailableBalance => "available_balance",
            ReceiptMethod::BankCredit => "bank_credit",
        }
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

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct PaymentProvider {
    pub payment_provider_id: Uuid,
    pub name: String,
    pub seat: Seat,
    /// Null until chosen (payment_provider.set_receipt_method or the Rückfrage).
    pub receipt_method: Option<ReceiptMethod>,
    pub receipt_method_since: Option<NaiveDate>,
    pub created_at: DateTime<Utc>,
}

type Zeile = (Uuid, String, String, Option<String>, Option<NaiveDate>, DateTime<Utc>);

fn aus_zeile(z: Zeile) -> PaymentProvider {
    PaymentProvider {
        payment_provider_id: z.0,
        name: z.1,
        seat: serde_json::from_value(json!(z.2)).unwrap_or(Seat::Inland),
        receipt_method: z.3.as_deref().and_then(ReceiptMethod::aus),
        receipt_method_since: z.4,
        created_at: z.5,
    }
}

const SQL: &str = "select id, name, sitz, vereinnahmung, vereinnahmung_seit, angelegt_am from zahlungsdienstleister";

pub(crate) async fn lesen(ctx: &mut Ctx, id: Uuid) -> Result<PaymentProvider, Error> {
    let z: Option<Zeile> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SQL} where id = $1")))
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    z.map(aus_zeile)
        .ok_or_else(|| not_found("payment provider", "Dieser Zahlungsdienstleister"))
}

/// The provider whose payout a Bankumsatz is, if it is marked as one.
pub(crate) async fn der_auszahlung(ctx: &mut Ctx, umsatz: Uuid) -> Result<Option<PaymentProvider>, Error> {
    let id: Option<Uuid> = sqlx::query_scalar("select zahlungsdienstleister_id from auszahlung where umsatz_id = $1")
        .bind(umsatz)
        .fetch_optional(ctx.db())
        .await?;
    match id {
        Some(id) => Ok(Some(lesen(ctx, id).await?)),
        None => Ok(None),
    }
}

/// The day a payout of `provider` credited on `credit` counts as the receipt of the payments it
/// carries. Under Sollversteuerung the receipt decides no period of an own turnover: the credit.
/// Under Istversteuerung without a method: refused, the person chooses it once (D-262: it decides
/// the period). With the customer's payment or the available balance the day comes from the
/// provider's report, which the bank credit does not carry: refused with the way to record it.
pub fn receipt_day(
    provider: &str,
    method: Option<ReceiptMethod>,
    ist: bool,
    credit: NaiveDate,
) -> Result<NaiveDate, Error> {
    match (ist, method) {
        (false, _) | (true, Some(ReceiptMethod::BankCredit)) => Ok(credit),
        (true, None) => Err(validation(
            format!("which day counts as the receipt of a payment through {provider} under Istversteuerung is not chosen yet: the customer's payment, the available balance or the bank credit"),
            format!("Welcher Tag bei Istversteuerung als Vereinnahmung einer Zahlung über {provider} gilt, ist noch nicht festgelegt: die Zahlung des Kunden, das verfügbare Guthaben oder die Gutschrift auf dem Bankkonto."),
        )
        .next("That depends on your case. Decuma does not decide it. A person chooses the method once for this provider in the app (payment_provider.set_receipt_method, or the Rückfrage); it applies to every payout of the provider.")
        .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Lege die Methode einmal für diesen Zahlungsdienstleister fest; sie gilt für jede seiner Auszahlungen.")),
        (true, Some(m)) => Err(validation(
            format!("with the method {} the day of receipt comes from the report of {provider}, not from the bank credit", m.as_str()),
            format!("Mit dieser Methode kommt der Tag der Vereinnahmung aus dem Bericht von {provider}, nicht aus der Gutschrift auf dem Bankkonto."),
        )
        .next("Record each payment with its day from the report (payment.record, weg bank), then link the bank credit to that payment (bank_transaction.assign with zahlung_buchung_id).")
        .next_de("Trag jede Zahlung mit ihrem Tag aus dem Bericht ein und ordne dann die Gutschrift dieser Zahlung zu.")),
    }
}

/// Why no program chooses the method, over any of the ways to it.
const ELECTION: (&str, &str) = (
    "the method is chosen once for every payout of the provider and is not taken back",
    "die Methode gilt für jede Auszahlung des Zahlungsdienstleisters und wird nicht zurückgenommen.",
);

/// Sets the method of a provider once (one method per provider, applied uniformly) and settles
/// every open Rückfrage asking for it.
async fn methode_setzen(ctx: &mut Ctx, id: Uuid, m: ReceiptMethod) -> Result<PaymentProvider, Error> {
    let p = lesen(ctx, id).await?;
    match p.receipt_method {
        Some(alt) if alt == m => return Ok(p),
        Some(_) => {
            return Err(Error::new(Code::Conflict, format!("the receipt method of {} is chosen already; it applies to every payout", p.name))
                .de(format!("Die Methode für {} ist schon festgelegt; sie gilt für jede Auszahlung.", p.name))
                .next("A change of the method is not taken here; that depends on your case. Decuma does not decide it.")
                .next_de("Eine Änderung der Methode wird hier nicht übernommen; das hängt von deinem Fall ab. Decuma entscheidet das nicht."));
        }
        None => {}
    }
    if !matches!(ctx.actor, decuma_commands::Actor::Human { .. }) {
        return Err(Error::new(
            Code::NeedsHuman,
            format!(
                "choosing the receipt method needs a person of the Mandant: {}",
                ELECTION.0
            ),
        )
        .de(format!(
            "Die Methode der Vereinnahmung wählt ein Mensch des Mandanten: {}",
            ELECTION.1
        ))
        .next("A person chooses it in the app; create the provider without receipt_method.")
        .next_de("Ein Mensch wählt sie in der App; leg den Zahlungsdienstleister ohne Methode an."));
    }
    sqlx::query("update zahlungsdienstleister set vereinnahmung = $2, vereinnahmung_seit = $3 where id = $1")
        .bind(id)
        .bind(m.as_str())
        .bind(ctx.heute())
        .execute(ctx.db())
        .await?;
    let offen: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "select id, vorgang_id from rueckfrage where art = $1 and zustand = 'offen' and bezug->>'payment_provider_id' = $2",
    )
    .bind(METHODE_RUECKFRAGE)
    .bind(id.to_string())
    .fetch_all(ctx.db())
    .await?;
    for (r, v) in offen {
        sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
            .bind(r)
            .bind(m.as_str())
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        eingang::erledigen(ctx, v, "rueckfrage_beantwortet", None).await?;
    }
    lesen(ctx, id).await
}

/// The answer to the Rückfrage `payout_receipt_method`.
pub(crate) async fn methode_beantworten(ctx: &mut Ctx, rueckfrage: Uuid, antwort: &str) -> Result<(), Error> {
    let id: Option<Uuid> =
        sqlx::query_scalar("select (bezug->>'payment_provider_id')::uuid from rueckfrage where id = $1")
            .bind(rueckfrage)
            .fetch_one(ctx.db())
            .await?;
    let m = ReceiptMethod::aus(antwort).ok_or_else(|| validation("no method", "Keine Methode."))?;
    methode_setzen(ctx, id.ok_or_else(|| crate::internal("provider"))?, m).await?;
    Ok(())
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
    pub receipt_method: Option<ReceiptMethod>,
}

pub struct Create;

impl Command for Create {
    const NAME: &'static str = "payment_provider.create";
    const DESCRIPTION: &'static str = "Create a payment provider (Zahlungsdienstleister) whose payouts reach a Bankkonto: name, seat (inland, eu, drittland) and optionally the method that decides the day of receipt under Istversteuerung (customer_payment, available_balance, bank_credit), chosen once per provider, by a person only: a program leaves receipt_method out.";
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
        match p.receipt_method {
            Some(m) => methode_setzen(ctx, id, m).await,
            None => lesen(ctx, id).await,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MethodPayload {
    pub payment_provider_id: Uuid,
    pub receipt_method: ReceiptMethod,
}

pub struct SetReceiptMethod;

impl Command for SetReceiptMethod {
    const NAME: &'static str = "payment_provider.set_receipt_method";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(ELECTION);
    const DESCRIPTION: &'static str = "Choose, once per payment provider, which day counts as the receipt of a payment through it under Istversteuerung: customer_payment, available_balance or bank_credit. Stored with the date, applied to every payout; open questions for it are settled. A different method later is refused. In time order the customer's payment comes first and the bank credit last. Run by a person only: the choice is made once for every payout and is not taken back.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MethodPayload;
    type Output = PaymentProvider;
    async fn handle(p: MethodPayload, ctx: &mut Ctx) -> Result<PaymentProvider, Error> {
        methode_setzen(ctx, p.payment_provider_id, p.receipt_method).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ProviderList {
    pub rows: Vec<PaymentProvider>,
}

pub struct List;

impl Command for List {
    const NAME: &'static str = "payment_provider.list";
    const DESCRIPTION: &'static str = "The payment providers of the Mandant with seat and receipt method, by name.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = ProviderList;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<ProviderList, Error> {
        let z: Vec<Zeile> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SQL} order by name, id")))
            .fetch_all(ctx.db())
            .await?;
        Ok(ProviderList {
            rows: z.into_iter().map(aus_zeile).collect(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkPayoutPayload {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    pub payment_provider_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PayoutMarked {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    pub payment_provider_id: Uuid,
    /// The Rückfrage for the receipt method (Istversteuerung, no method chosen yet).
    pub question_id: Option<Uuid>,
}

pub struct MarkPayout;

impl Command for MarkPayout {
    const NAME: &'static str = "bank_transaction.mark_payout";
    const DESCRIPTION: &'static str = "Mark a bank credit not linked yet as the payout of a payment provider. Under Istversteuerung without a receipt method for the provider a question asks for it, and the Voranmeldung of the credit's period waits for the answer. Linking the payout to its Posten (bank_transaction.assign) takes the provider's fee as difference bankgebuehr; the fee of a provider in another EU member state then asks how it is taxed.";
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
        let ist = regeln::status(ctx, u.buchungstag).await?.ist;
        let offen: bool = sqlx::query_scalar(
            "select exists(select 1 from rueckfrage where art = $1 and zustand = 'offen' and bezug->>'umsatz_id' = $2)",
        )
        .bind(METHODE_RUECKFRAGE)
        .bind(u.umsatz_id.to_string())
        .fetch_one(ctx.db())
        .await?;
        let mut question_id = None;
        if ist && pr.receipt_method.is_none() && !offen {
            let b = betrieb(ctx, None).await?;
            let v = eingang::vorgang_anlegen(ctx, b).await?;
            question_id = Some(
                eingang::rueckfrage_anlegen(
                    ctx,
                    v,
                    METHODE_RUECKFRAGE,
                    &["customer_payment", "available_balance", "bank_credit"],
                    json!({
                        "umsatz_id": u.umsatz_id,
                        "payment_provider_id": pr.payment_provider_id,
                        "betrag": u.betrag.to_string(),
                        "zeile": format!("Auszahlung von {} {} vom {}", pr.name, DE.eur(u.betrag), DE.tag(u.buchungstag)),
                        "frage_de": format!("Welcher Tag gilt bei Zahlungen über {} als Vereinnahmung? Das hängt von deinem Fall ab; die Wahl gilt für jede Auszahlung von {}. Zeitlich liegt die Zahlung des Kunden zuerst, die Gutschrift auf dem Bankkonto zuletzt.", pr.name, pr.name),
                        "frage_en": format!("Which day counts as the receipt of payments through {}? That depends on your case; the choice applies to every payout of {}. In time order the customer's payment comes first and the bank credit last.", pr.name, pr.name),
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

    #[test]
    fn receipt_day_needs_a_method_under_ist() {
        let d = NaiveDate::from_ymd_opt(2026, 4, 2).unwrap();
        assert_eq!(receipt_day("P", None, false, d).unwrap(), d);
        assert!(receipt_day("P", None, true, d).is_err());
        assert_eq!(receipt_day("P", Some(ReceiptMethod::BankCredit), true, d).unwrap(), d);
        assert!(receipt_day("P", Some(ReceiptMethod::CustomerPayment), true, d).is_err());
    }
}
