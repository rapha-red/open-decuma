//! Bankzugang (ADR 0058): a consent the account holder gives at the bank for live, read-only
//! access to the accounts of a Mandant, through the consent port (`decuma_ports::bank::Consent`).
//! Each consent is one row of `bank_connection`; a renewal is a new row. Its accounts are bound to
//! Bankkonten by the provider's identification hash; every statement goes the way of
//! `bank_transaction.deliver`. The provider session id is a secret (kind `bank_session` of the
//! secret store); callback code, state and session id never enter a payload that is logged, an
//! Event, a log line or an error text.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind, konflikt, secret_store};
use decuma_core::{Betrag, Uuid};
use decuma_ports::bank::{
    Aspsp, BankConsent, BankInfo, BankTransaction, Consent, ConsentAccount, ConsentError, ConsentSession,
    ConsentStatement, Preparation, PsuHeaders, PsuType, SessionStatus, StartStep, StatementRange,
};
use serde::{Deserialize, Serialize};

use crate::bank::{BankkontoAnlegen, BankkontoNeu, BankumsaetzeEinliefern, bankkonto};
use crate::bank_port::lieferung;
use crate::bank_schedule::{MANUAL_EVERY, due, next_attempt};
use crate::eingang::Leer;
use crate::{internal, not_found, sha256, validation};

/// The kind of the session id in the secret store.
pub const SECRET_KIND: &str = "bank_session";
/// How long a started consent waits for its callback.
const STATE_MINUTES: i64 = 30;
/// "Expiring": this many days before `valid_until`.
const EXPIRING_DAYS: i64 = 14;
/// Later reads start this many days before the last delivered day (ADR 0058, 0060).
const OVERLAP_DAYS: i64 = 7;
/// The longest consent asked for; the provider grants at most what the bank allows.
const VALIDITY_DAYS: i64 = 180;
/// The longest name of the other side (ISO 20022 `Max140Text`) and reference text a fetched line
/// may have. A longer line is neither cut (a bank line stays as the bank wrote it, § 146 Abs. 4 AO)
/// nor left out (the balance would absorb it): the account is not read, and the person is told
/// which line.
const NAME_MAX: usize = 140;
const TEXT_MAX: usize = 1000;

// ---------- rules (pure) ----------

/// Whether an account of a session is bound at all: EUR with an IBAN, never a card or a loan.
pub fn eligible(a: &ConsentAccount) -> bool {
    a.currency == "EUR"
        && a.iban.as_deref().is_some_and(|i| !i.trim().is_empty())
        && !matches!(a.cash_account_type.as_deref(), Some("CARD" | "LOAN"))
}

/// An open Bankkonto as the binding sees it.
#[derive(Clone, Debug)]
pub struct Held {
    pub id: Uuid,
    pub iban: String,
    pub identification_hash: Option<String>,
    /// Bound to another Bankzugang that is active.
    pub bound_elsewhere: bool,
}

/// What happens to one account of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bind {
    /// Bound to this Bankkonto (found by hash, or by IBAN when it has no hash yet).
    Existing(Uuid),
    /// No Bankkonto matches: a new one is opened with the first statement.
    New,
    /// The Bankkonto with this hash has another IBAN: refused, never rebound.
    IbanMismatch(Uuid),
    /// The Bankkonto is bound to another active Bankzugang.
    BoundElsewhere(Uuid),
    /// Not EUR, no IBAN, a card or a loan.
    NotEligible,
}

fn norm(iban: &str) -> String {
    iban.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase()
}

/// The binding of each account (ADR 0058, "Binding"): by identification hash with the IBAN as a
/// check; else by IBAN for a Bankkonto that has no hash yet; else a new Bankkonto.
pub fn binding(accounts: &[ConsentAccount], held: &[Held]) -> Vec<Bind> {
    accounts
        .iter()
        .map(|a| {
            if !eligible(a) {
                return Bind::NotEligible;
            }
            let iban = norm(a.iban.as_deref().unwrap_or_default());
            let k = held
                .iter()
                .find(|k| k.identification_hash.as_deref() == Some(a.identification_hash.as_str()));
            let k = match k {
                Some(k) if norm(&k.iban) != iban => return Bind::IbanMismatch(k.id),
                Some(k) => k,
                None => match held.iter().find(|k| norm(&k.iban) == iban) {
                    // Same IBAN, another hash: the same account read under another identity.
                    Some(k) if k.identification_hash.is_some() => return Bind::IbanMismatch(k.id),
                    Some(k) => k,
                    None => return Bind::New,
                },
            };
            if k.bound_elsewhere {
                Bind::BoundElsewhere(k.id)
            } else {
                Bind::Existing(k.id)
            }
        })
        .collect()
}

/// The days to read (ADR 0058, "Loading"): all history the first time, then from 7 days before
/// the last delivered day to today.
pub fn range(last_delivered: Option<NaiveDate>, today: NaiveDate) -> StatementRange {
    match last_delivered {
        None => StatementRange::Longest,
        Some(d) => StatementRange::Days {
            from: d - Duration::days(OVERLAP_DAYS),
            to: today,
        },
    }
}

/// A statement from the day a Bankkonto opens: lines before it are covered by its opening balance,
/// so they are dropped and the opening balance is walked forward over them.
pub fn from_opening(mut s: ConsentStatement, opened_on: NaiveDate) -> ConsentStatement {
    let (before, keep): (Vec<_>, Vec<_>) = s.transactions.into_iter().partition(|t| t.booking_date < opened_on);
    if let Some(o) = &mut s.opening_balance
        && (!before.is_empty() || o.date < opened_on.pred_opt().unwrap_or(opened_on))
    {
        o.amount += before.iter().map(|t| t.amount).sum::<Betrag>();
        o.date = o.date.max(opened_on.pred_opt().unwrap_or(opened_on));
    }
    s.transactions = keep;
    s
}

/// Whether a fetched line is longer than a read takes (`NAME_MAX`, `TEXT_MAX`).
pub fn too_long(t: &BankTransaction) -> bool {
    let over = |s: &Option<String>, max: usize| s.as_ref().is_some_and(|s| s.chars().count() > max);
    over(&t.name, NAME_MAX) || over(&t.reference_text, TEXT_MAX)
}

/// The refusal of an account read with lines longer than a read takes: names the first by day,
/// counterparty and amount, never its text.
fn lines_too_long(lines: &[&BankTransaction]) -> Error {
    let t = lines[0];
    let name: String = match &t.name {
        Some(n) if n.chars().count() > 40 => format!("{}…", n.chars().take(40).collect::<String>()),
        Some(n) => n.clone(),
        None => "ohne Namen".into(),
    };
    let (n, day, amount) = (lines.len(), t.booking_date, t.amount);
    let welche = if n == 1 {
        "Ein Umsatz vom".to_string()
    } else {
        format!("{n} Umsätze sind länger, der erste vom")
    };
    validation(
        format!(
            "{n} line(s) longer than a bank read takes (name {NAME_MAX}, text {TEXT_MAX} characters), the first of {day} ({name}, {amount}): this account was not read, so that no line is missing"
        ),
        format!(
            "{welche} {} ({name}, {}) ist länger, als der Bankabruf übernimmt: Dieses Konto wurde nicht abgerufen, damit kein Umsatz fehlt.",
            crate::DE.tag(day),
            crate::DE.eur(amount)
        ),
    )
    .next("Check the line at the bank, or import the statement as a file (bank_file.import).")
    .next_de("Prüf den Umsatz bei der Bank oder lade den Kontoauszug als Datei hoch.")
}

/// The state token: `<Mandant>.<Bankzugang>.<secret>`; the Mandant and the Bankzugang tell the app
/// where to send the callback, the secret makes it unguessable. Only its SHA-256 is stored.
fn token(mandant: Uuid, id: Uuid) -> String {
    format!("{mandant}.{id}.{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn parse_token(s: &str) -> Option<(Uuid, Uuid)> {
    let mut p = s.splitn(3, '.');
    let m = p.next()?.parse().ok()?;
    let id = p.next()?.parse().ok()?;
    p.next().filter(|x| x.len() >= 32)?;
    Some((m, id))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------- port, secret, rows ----------

fn port(ctx: &Ctx) -> Result<std::sync::Arc<dyn BankConsent>, Error> {
    ctx.services.get::<Consent>().map(|c| c.0.clone()).map_err(|_| {
        Error::new(Code::NotAllowed, "this installation has no provider for live bank access")
            .de("Diese Installation hat keinen Anbieter für den Bankabruf.")
            .next("Import a statement file (bank_file.import) or deliver the lines (bank_transaction.deliver); the operator can configure a provider (docs/ports.md).")
            .next_de("Lade einen Kontoauszug als Datei hoch; der Betreiber kann einen Anbieter einrichten.")
    })
}

/// A provider failure in words a caller reads: the code only, never what the provider sent.
fn provider_error(e: &ConsentError) -> Error {
    Error::new(Code::Conflict, format!("the bank access provider refused: {}", e.code))
        .de("Der Anbieter des Bankzugangs hat abgelehnt.")
        .next("Try again later, or import the statement file (bank_file.import).")
        .next_de("Versuch es später noch einmal oder lade den Kontoauszug als Datei hoch.")
}

/// What may be stored of a provider error: its code and status, at most 200 characters.
fn redacted(e: &ConsentError) -> String {
    e.to_string().chars().take(200).collect()
}

async fn session(ctx: &mut Ctx, id: Uuid) -> Result<String, Error> {
    secret_store::read_ctx(ctx, SECRET_KIND, id)
        .await?
        .ok_or_else(|| internal("an active Bankzugang without its session"))
}

struct Row {
    id: Uuid,
    state: String,
    valid_until: Option<DateTime<Utc>>,
    renews: Option<Uuid>,
    state_token_hash: Option<Vec<u8>>,
    state_expires_at: Option<DateTime<Utc>>,
}

type RowTuple = (
    Uuid,
    String,
    Option<DateTime<Utc>>,
    Option<Uuid>,
    Option<Vec<u8>>,
    Option<DateTime<Utc>>,
);

async fn row(ctx: &mut Ctx, id: Uuid) -> Result<Option<Row>, Error> {
    let r: Option<RowTuple> = sqlx::query_as(
        "select id, state, valid_until, renews, state_token_hash, state_expires_at from bank_connection where id = $1 for update",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    Ok(r.map(
        |(id, state, valid_until, renews, state_token_hash, state_expires_at)| Row {
            id,
            state,
            valid_until,
            renews,
            state_token_hash,
            state_expires_at,
        },
    ))
}

/// A start whose 30 minutes have passed without the callback.
fn timed_out(row: &Row, now: DateTime<Utc>) -> bool {
    row.state_expires_at.is_none_or(|e| now > e)
}

/// The row, locked: one sync, complete or revoke of a Bankzugang at a time; the later one sees
/// what the earlier one wrote (a revoke before a sync wins).
async fn locked(ctx: &mut Ctx, id: Uuid) -> Result<Row, Error> {
    row(ctx, id)
        .await?
        .ok_or_else(|| not_found("Bankzugang", "Diesen Bankzugang"))
}

async fn end(ctx: &mut Ctx, id: Uuid, state: &str, reason: &str) -> Result<(), Error> {
    sqlx::query(
        "update bank_connection set state = $2, end_reason = $3, ended_at = $4, state_token_hash = null where id = $1",
    )
    .bind(id)
    .bind(state)
    .bind(reason)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    ctx.emit(
        "bank_connection.ended",
        serde_json::json!({ "bank_connection_id": id, "state": state, "end_reason": reason }),
    );
    Ok(())
}

/// Ends the session at the provider and forgets it. The provider is tried up to three times; one
/// that still fails keeps the secret, so that the deletion of the Mandant tries once more, and is
/// named in a warning (the consent ends at the bank on its own). A session the instance key no
/// longer opens is forgotten (`read_or_forget`): it lapses at the bank.
async fn close_session(ctx: &mut Ctx, consent: &dyn BankConsent, id: Uuid) -> Result<(), Error> {
    let Some(s) = secret_store::read_or_forget_ctx(ctx, SECRET_KIND, id).await? else {
        return Ok(());
    };
    if ctx.dry_run {
        return Ok(());
    }
    let mut result = consent.revoke(&s).await;
    for _ in 0..2 {
        match &result {
            Err(e) if !e.rate_limited => result = consent.revoke(&s).await,
            _ => break,
        }
    }
    match result {
        Ok(()) => secret_store::delete(ctx.db(), SECRET_KIND, id).await,
        Err(e) => {
            tracing::warn!(bank_connection = %id, code = %e.code, "bank session not revoked at the provider");
            sqlx::query("update bank_connection set last_error = $2 where id = $1")
                .bind(id)
                .bind(redacted(&e))
                .execute(ctx.db())
                .await?;
            ctx.warn(
                "bank_session_not_revoked",
                "The provider was not reached: the access is ended here, the consent ends at the bank when it expires. You can also withdraw it in your online banking.",
                "Der Anbieter war nicht erreichbar: Der Zugang ist hier beendet, die Einwilligung endet bei der Bank mit ihrem Ablauf. Du kannst sie auch in deinem Online-Banking widerrufen.",
            );
            Ok(())
        }
    }
}

/// The first day whose Bankumsätze open a Vorgang: the first day of the Mandant's first period in
/// the installation (the earlier of the start of the year it was created and its first Buchung);
/// the loader raises it to the Bankkonto's opening day.
/// ponytail: calendar year; the Wirtschaftsjahr once the Mandant's first one is recorded here.
async fn bookkeeping_start(ctx: &mut Ctx) -> Result<NaiveDate, Error> {
    Ok(sqlx::query_scalar(
        "select least(date_trunc('year', erstellt_am)::date, (select min(datum) from buchung))
         from mandant",
    )
    .fetch_one(ctx.db())
    .await?)
}

// ---------- sync ----------

/// One account of a session after a sync.
#[derive(Serialize, schemars::JsonSchema)]
pub struct AccountSync {
    pub iban: Option<String>,
    pub name: Option<String>,
    pub bank_account_id: Option<Uuid>,
    /// `loaded`, `not_eligible` (not EUR, no IBAN, card or loan), `iban_mismatch`,
    /// `bound_elsewhere` (another active Bankzugang holds the Bankkonto) or `refused` (the
    /// delivery was refused, `message` says why).
    pub outcome: String,
    pub rows_new: usize,
    pub rows_known: usize,
    /// Of `rows_known`: fetched lines paired with a line held from a file.
    pub rows_paired: usize,
    /// Of `rows_new`: lines before the bookkeeping start, stored for reference, no Vorgang.
    pub rows_before_start: usize,
    /// Lines the provider could not read (no booking day, another currency, incomplete): not
    /// delivered.
    pub rows_refused: usize,
    /// The bank stated no balance: the lines were delivered without a balance check (warning
    /// `saldo_nicht_geprueft` on the Bankkonto).
    pub without_balance: bool,
    pub message: Option<String>,
}

/// The result of a sync.
#[derive(Serialize, schemars::JsonSchema)]
pub struct SyncResult {
    pub bank_connection_id: Uuid,
    /// The state after the sync (a sync that finds the consent ended ends the Bankzugang).
    pub state: String,
    pub accounts: Vec<AccountSync>,
    /// Bankkonten the session no longer offers: unbound, their history stays.
    pub unbound: Vec<Uuid>,
}

fn account_sync(a: &ConsentAccount, outcome: &str) -> AccountSync {
    AccountSync {
        iban: a.iban.clone(),
        name: a.name.clone(),
        bank_account_id: None,
        outcome: outcome.into(),
        rows_new: 0,
        rows_known: 0,
        rows_paired: 0,
        rows_before_start: 0,
        rows_refused: 0,
        without_balance: false,
        message: None,
    }
}

/// A failed read: the session status decides (ADR 0058, "States"); transient errors change only
/// the health fields.
async fn read_failed(
    ctx: &mut Ctx,
    consent: &dyn BankConsent,
    id: Uuid,
    s: &str,
    e: &ConsentError,
) -> Result<String, Error> {
    let status = consent.status(s).await;
    match status {
        Ok(SessionStatus::Expired | SessionStatus::Closed) => {
            // The session is dead at the bank: nothing to withdraw, only to forget.
            secret_store::delete(ctx.db(), SECRET_KIND, id).await?;
            end(ctx, id, "expired", "expired").await?;
            ctx.warn(
                "bank_connection_expired",
                "The consent at the bank has ended. Renew it: bank_connection.start with renews.",
                "Die Einwilligung bei der Bank ist abgelaufen. Verbinde die Bank neu.",
            );
            Ok("expired".into())
        }
        Ok(SessionStatus::Revoked) => {
            secret_store::delete(ctx.db(), SECRET_KIND, id).await?;
            end(ctx, id, "revoked", "revoked_at_bank").await?;
            ctx.warn(
                "bank_connection_revoked_at_bank",
                "The consent was withdrawn at the bank. Connect again to read further: bank_connection.start with renews.",
                "Die Einwilligung wurde bei der Bank widerrufen. Verbinde die Bank neu, um weiter abzurufen.",
            );
            Ok("revoked".into())
        }
        _ => {
            let failures: i32 = sqlx::query_scalar(
                "update bank_connection set failure_count = failure_count + 1, last_error = $2,
                   failing_since = coalesce(failing_since, $3) where id = $1 returning failure_count",
            )
            .bind(id)
            .bind(redacted(e))
            .bind(ctx.now)
            .fetch_one(ctx.db())
            .await?;
            sqlx::query("update bank_connection set next_attempt_at = $2 where id = $1")
                .bind(id)
                .bind(next_attempt(ctx.now, failures, e.rate_limited))
                .execute(ctx.db())
                .await?;
            // A failure the session status cannot classify is taken as transient once; when it
            // repeats, the operator is told (the backoff keeps it to a few attempts a day).
            if status.is_err() && failures >= 2 {
                tracing::error!(bank_connection = %id, code = %e.code, failures, "bank reads keep failing and the provider gives no session status");
            }
            ctx.warn(
                "bank_read_failed",
                &format!(
                    "The bank could not be read ({}); nothing changed. Try again later.",
                    e.code
                ),
                "Die Bank konnte nicht abgerufen werden; nichts wurde geändert. Versuch es später noch einmal.",
            );
            Ok("active".into())
        }
    }
}

/// Binds the accounts of the session and loads each bound Bankkonto. Each account in a savepoint:
/// a refused delivery leaves the others and the Bankzugang as they are. A crash mid-way is safe to
/// rerun (known lines are skipped).
async fn sync(
    ctx: &mut Ctx,
    consent: &dyn BankConsent,
    id: Uuid,
    s: &str,
    accounts: Option<Vec<ConsentAccount>>,
    psu: Option<&PsuHeaders>,
) -> Result<SyncResult, Error> {
    let mark = ctx.event_count();
    sqlx::query("update bank_connection set last_attempt_at = $2 where id = $1")
        .bind(id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    let accounts = match accounts {
        Some(a) => a,
        None => match consent.accounts(s).await {
            Ok(a) => a,
            Err(e) => {
                let state = read_failed(ctx, consent, id, s, &e).await?;
                return Ok(SyncResult {
                    bank_connection_id: id,
                    state,
                    accounts: vec![],
                    unbound: vec![],
                });
            }
        },
    };
    let held: Vec<(Uuid, String, Option<String>, bool)> = sqlx::query_as(
        "select k.id, k.iban, k.identification_hash,
                coalesce(c.state = 'active' and c.id <> $1, false)
         from bankkonto k left join bank_connection c on c.id = k.bank_connection_id
         where k.geschlossen_am is null",
    )
    .bind(id)
    .fetch_all(ctx.db())
    .await?;
    let held: Vec<Held> = held
        .into_iter()
        .map(|(id, iban, identification_hash, bound_elsewhere)| Held {
            id,
            iban,
            identification_hash,
            bound_elsewhere,
        })
        .collect();
    let plan = binding(&accounts, &held);
    let start = bookkeeping_start(ctx).await?;
    let today = ctx.heute();
    let mut out = vec![];
    let mut bound = vec![];
    for (a, b) in accounts.iter().zip(plan) {
        let mut r = account_sync(a, "loaded");
        let k = match b {
            Bind::NotEligible => {
                out.push(account_sync(a, "not_eligible"));
                continue;
            }
            Bind::IbanMismatch(k) | Bind::BoundElsewhere(k) => {
                // Still offered: not read, but not unbound either (only this Bankzugang's rows are).
                bound.push(k);
                let mismatch = matches!(b, Bind::IbanMismatch(_));
                let mut r = account_sync(a, if mismatch { "iban_mismatch" } else { "bound_elsewhere" });
                r.bank_account_id = Some(k);
                if mismatch {
                    ctx.warn(
                        "bank_account_iban_mismatch",
                        "The bank reports another IBAN for an account bound before: it is not bound and not read. Check the Bankkonto (bank_account.list).",
                        "Die Bank meldet für ein schon verbundenes Konto eine andere IBAN: Es wird nicht verbunden und nicht abgerufen. Prüfe das Bankkonto.",
                    );
                } else {
                    ctx.warn(
                        "bank_account_bound_elsewhere",
                        "A Bankkonto is read through another active Bankzugang already; this one does not read it.",
                        "Ein Bankkonto wird schon über einen anderen aktiven Bankzugang abgerufen; dieser ruft es nicht ab.",
                    );
                }
                out.push(r);
                continue;
            }
            Bind::Existing(k) => Some(k),
            Bind::New => None,
        };
        sqlx::query("savepoint bank_account").execute(ctx.db()).await?;
        let events = ctx.event_count();
        match load(ctx, consent, id, s, a, k, start, today, psu, &mut r).await {
            Ok(k) => {
                sqlx::query("release savepoint bank_account").execute(ctx.db()).await?;
                bound.push(k);
                out.push(r);
            }
            Err(Failure::Provider(e)) => {
                sqlx::query("rollback to savepoint bank_account")
                    .execute(ctx.db())
                    .await?;
                ctx.truncate_events(events);
                let state = read_failed(ctx, consent, id, s, &e).await?;
                ctx.annotate_events_since(mark, "question.opened", "fetched", true.into());
                return Ok(SyncResult {
                    bank_connection_id: id,
                    state,
                    accounts: out,
                    unbound: vec![],
                });
            }
            Err(Failure::Refused(e)) => {
                sqlx::query("rollback to savepoint bank_account")
                    .execute(ctx.db())
                    .await?;
                ctx.truncate_events(events);
                // Still offered: it keeps its binding and is read again next time.
                bound.extend(k);
                r.outcome = "refused".into();
                r.bank_account_id = k;
                r.message = Some(e.detail(ctx.sprache).to_string());
                out.push(r);
            }
        }
    }
    // A Bankkonto the session no longer offers is unbound; its history stays.
    let unbound: Vec<Uuid> = sqlx::query_scalar(
        "update bankkonto set bank_connection_id = null, geaendert_am = $3
         where bank_connection_id = $1 and not (id = any($2)) returning id",
    )
    .bind(id)
    .bind(&bound)
    .bind(ctx.now)
    .fetch_all(ctx.db())
    .await?;
    let refused = out.iter().any(|r| r.outcome == "refused");
    sqlx::query(
        "update bank_connection set last_success_at = $2, failure_count = 0, failing_since = null, last_error = $3,
           next_attempt_at = $4 where id = $1",
    )
    .bind(id)
    .bind(ctx.now)
    .bind(refused.then_some("a delivery was refused"))
    .bind(next_attempt(ctx.now, 0, false))
    .execute(ctx.db())
    .await?;
    // Fetched Bankumsätze notify nobody: their Rückfragen wait in the Eingang (ADR 0058).
    ctx.annotate_events_since(mark, "question.opened", "fetched", true.into());
    Ok(SyncResult {
        bank_connection_id: id,
        state: "active".into(),
        accounts: out,
        unbound,
    })
}

enum Failure {
    Provider(ConsentError),
    Refused(Error),
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Failure::Refused(e)
    }
}

/// Reads one account and delivers it; opens its Bankkonto with the first statement when none
/// matches. Returns the Bankkonto.
#[allow(clippy::too_many_arguments)]
async fn load(
    ctx: &mut Ctx,
    consent: &dyn BankConsent,
    id: Uuid,
    s: &str,
    a: &ConsentAccount,
    k: Option<Uuid>,
    start: NaiveDate,
    today: NaiveDate,
    psu: Option<&PsuHeaders>,
    r: &mut AccountSync,
) -> Result<Uuid, Failure> {
    let last: Option<NaiveDate> = match k {
        Some(k) => sqlx::query_scalar("select last_delivered_day from bankkonto where id = $1")
            .bind(k)
            .fetch_one(ctx.db())
            .await
            .map_err(Error::from)?,
        None => None,
    };
    let st = consent
        .statement(s, &a.uid, range(last, today), psu)
        .await
        .map_err(Failure::Provider)?;
    if st.currency != "EUR" {
        return Err(Failure::Refused(validation(
            format!("the bank answers in {}; only EUR accounts are read", st.currency),
            format!(
                "Die Bank liefert Beträge in {}; abgerufen werden nur Konten in EUR.",
                st.currency
            ),
        )));
    }
    let long: Vec<&BankTransaction> = st.transactions.iter().filter(|t| too_long(t)).collect();
    if !long.is_empty() {
        return Err(Failure::Refused(lines_too_long(&long)));
    }
    let k = match k {
        Some(k) => k,
        None => {
            let iban = a.iban.clone().unwrap_or_default();
            let name = a.name.clone().unwrap_or_else(|| {
                let n = norm(&iban);
                format!("Konto …{}", &n[n.len().saturating_sub(4)..])
            });
            let Some(opening) = st.opening_balance.clone() else {
                return Err(Failure::Refused(
                    validation(
                        "the bank states no balance, so no Bankkonto can be opened from it",
                        "Die Bank nennt keinen Saldo; daraus lässt sich kein Bankkonto anlegen.",
                    )
                    .next("Create the Bankkonto with its IBAN and opening balance (bank_account.create), then sync again.")
                    .next_de("Lege das Bankkonto mit IBAN und Anfangssaldo an und ruf danach erneut ab."),
                ));
            };
            let opened_on = opening.date.succ_opt().unwrap_or(opening.date);
            BankkontoAnlegen::handle(
                BankkontoNeu {
                    betrieb_id: None,
                    name,
                    iban,
                    konto: None,
                    anfangssaldo: opening.amount,
                    eroeffnet_am: opened_on,
                    waehrung: None,
                    anfangssaldo_eur: None,
                },
                ctx,
            )
            .await?
            .bankkonto_id
        }
    };
    let updated = sqlx::query(
        "update bankkonto set bank_connection_id = $2, identification_hash = $3, geaendert_am = $4 where id = $1",
    )
    .bind(k)
    .bind(id)
    .bind(&a.identification_hash)
    .bind(ctx.now)
    .execute(ctx.db())
    .await;
    updated.map_err(Error::from)?;
    let konto = bankkonto(ctx, k).await?;
    let st = from_opening(st, konto.eroeffnet_am);
    // The sync position: the closing balance's day, else the last line read.
    let closing = st
        .closing_balance
        .as_ref()
        .map(|b| b.date)
        .or(st.transactions.iter().map(|t| t.booking_date).max());
    // Lines before the bookkeeping start, or before the Bankkonto opened, are stored without a Vorgang.
    let start = start.max(konto.eroeffnet_am);
    r.rows_refused = st.rows_refused;
    r.without_balance = st.opening_balance.is_none() || st.closing_balance.is_none();
    let balances = st.opening_balance.zip(st.closing_balance);
    let i = BankumsaetzeEinliefern::handle(lieferung(k, balances, st.transactions, Some(start)), ctx).await?;
    sqlx::query("update bankkonto set last_delivered_day = greatest(last_delivered_day, $2) where id = $1")
        .bind(k)
        .bind(closing)
        .execute(ctx.db())
        .await
        .map_err(Error::from)?;
    r.bank_account_id = Some(k);
    // Of the new lines, those before the start: the counts neu, bekannt and vor Buchhaltungsbeginn
    // the app shows are rows_new - rows_before_start, rows_known and rows_before_start.
    let vorher: i64 = sqlx::query_scalar("select count(*) from bankumsatz where id = any($1) and buchungstag < $2")
        .bind(&i.umsatz_ids)
        .bind(start)
        .fetch_one(ctx.db())
        .await
        .map_err(Error::from)?;
    r.rows_before_start = usize::try_from(vorher).unwrap_or_default();
    r.rows_new = i.zeilen_neu;
    r.rows_known = i.zeilen_bekannt;
    r.rows_paired = i.zeilen_gepaart;
    Ok(k)
}

/// The caller's headers for the bank on a read a person started (the address it came from).
fn psu(ctx: &Ctx) -> Option<PsuHeaders> {
    match (&ctx.actor, &ctx.address) {
        (Actor::Human { .. }, Some(a)) => Some(PsuHeaders(vec![("PSU-IP-Address".into(), a.clone())])),
        _ => None,
    }
}

// ---------- Commands ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Start {
    /// The bank as the provider names it.
    pub aspsp_name: String,
    /// ISO 3166-1 alpha-2, such as DE.
    pub aspsp_country: String,
    pub psu_type: PsuType,
    /// The Bankzugang this one renews (in any state); it is superseded when this one completes.
    #[serde(default)]
    pub renews: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Started {
    pub bank_connection_id: Uuid,
    /// Open it to confirm at the bank; the bank sends you back to complete it. Not written to the
    /// Command-Log (it carries the state). Empty in a dry run (no provider is asked).
    pub url: String,
    pub state_expires_at: DateTime<Utc>,
    /// `consent`: `url` is the consent at the bank, which sends the account holder back. `prepare`:
    /// `url` is a step at the provider's own site that prepares it and does not come back; once
    /// bank_connection.preparation reads ready, start again with the same choice (this Bankzugang is
    /// left to expire).
    pub step: StartStep,
}

pub struct BankConnectionStart;

impl Command for BankConnectionStart {
    const NAME: &'static str = "bank_connection.start";
    const STEP_UP: bool = true;
    const DESCRIPTION: &'static str = "Start a Bankzugang: read-only access to the accounts at a bank, which the account holder confirms at the bank within 30 minutes by opening the returned url. With renews: a new consent for an earlier Bankzugang. Then bank_connection.list.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    const SECRET: &'static [&'static str] = &["url"];
    type Payload = Start;
    type Output = Started;
    async fn handle(p: Start, ctx: &mut Ctx) -> Result<Started, Error> {
        let consent = port(ctx)?;
        secret_store::check(ctx)?;
        let country = p.aspsp_country.trim().to_uppercase();
        if p.aspsp_name.trim().is_empty() || country.len() != 2 || !country.chars().all(|c| c.is_ascii_uppercase()) {
            return Err(validation(
                "name the bank (aspsp_name) and its country as two letters (aspsp_country, such as DE)",
                "Nenne die Bank und ihr Land mit zwei Buchstaben, etwa DE.",
            ));
        }
        if let Some(r) = p.renews {
            let da: bool = sqlx::query_scalar("select exists(select 1 from bank_connection where id = $1)")
                .bind(r)
                .fetch_one(ctx.db())
                .await?;
            if !da {
                return Err(not_found("Bankzugang", "Den Bankzugang, der erneuert werden soll,"));
            }
        }
        let id = Uuid::new_v4();
        let state = token(ctx.target.id(), id);
        let expires = ctx.now + Duration::minutes(STATE_MINUTES);
        // A dry run asks no provider: the consent it would start is not started.
        if ctx.dry_run {
            return Ok(Started {
                bank_connection_id: id,
                url: String::new(),
                state_expires_at: expires,
                step: StartStep::Consent,
            });
        }
        let basis = ctx
            .services
            .get::<decuma_mandant::Einstellungen>()
            .map(|e| e.basis().to_string())
            .unwrap_or_default();
        let aspsp = Aspsp {
            name: p.aspsp_name.trim().into(),
            country,
        };
        let started = consent
            .start(
                &aspsp,
                p.psu_type,
                &format!("{basis}/bank/callback"),
                ctx.now + Duration::days(VALIDITY_DAYS),
                &state,
            )
            .await
            .map_err(|e| provider_error(&e))?;
        sqlx::query(
            "insert into bank_connection (mandant_id, id, provider, aspsp_name, aspsp_country, psu_type, state, renews,
               state_token_hash, state_expires_at, created_at, actor)
             values ($1, $2, $3, $4, $5, $6, 'pending', $7, $8, $9, $10, $11)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(consent.provider())
        .bind(&aspsp.name)
        .bind(&aspsp.country)
        .bind(p.psu_type.as_str())
        .bind(p.renews)
        .bind(sha256(state.as_bytes()))
        .bind(expires)
        .bind(ctx.now)
        .bind(crate::actor_json(ctx)?)
        .execute(ctx.db())
        .await?;
        Ok(Started {
            bank_connection_id: id,
            url: started.url,
            state_expires_at: expires,
            step: started.step,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Complete {
    /// The state the bank sent back. Not written to the Command-Log.
    pub state: String,
    /// The code the bank sent back. Not written to the Command-Log (its SHA-256 is).
    #[serde(default)]
    pub code: Option<String>,
    /// The error the bank sent back instead of a code (such as the account holder cancelling).
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Completed {
    pub bank_connection_id: Uuid,
    /// `active`, or `failed` with `end_reason`.
    pub state: String,
    pub end_reason: Option<String>,
    pub valid_until: Option<DateTime<Utc>>,
    /// SHA-256 of the code, hex: what the Command-Log keeps of it.
    pub code_sha256: Option<String>,
    /// The first sync.
    pub sync: Option<SyncResult>,
}

/// A callback that set nothing up: the Bankzugang ends `failed` with the reason.
async fn failed(ctx: &mut Ctx, id: Uuid, reason: String, code_sha256: Option<String>) -> Result<Completed, Error> {
    end(ctx, id, "failed", &reason).await?;
    ctx.warn(
        "bank_connection_failed",
        &format!("The bank access was not set up ({reason}). Start it again: bank_connection.start."),
        "Der Bankzugang wurde nicht eingerichtet. Verbinde die Bank bitte erneut.",
    );
    Ok(Completed {
        bank_connection_id: id,
        state: "failed".into(),
        end_reason: Some(reason),
        valid_until: None,
        code_sha256,
        sync: None,
    })
}

/// A callback of a Bankzugang that another person, or the same person for another Mandant, started.
fn elsewhere() -> Error {
    konflikt(
        "this bank access was started by another person or for another Mandant",
        "Diesen Bankzugang hat jemand anderes oder ein anderer Mandant begonnen.",
    )
    .next("Complete it as the person who started it, on its Mandant, or start again (bank_connection.start).")
    .next_de("Bitte dort abschließen oder neu verbinden.")
}

/// The Account a call acts for: a person's own, an Agent's `on_behalf_of`, the creator of an
/// API-Schlüssel; none for anyone else.
async fn account_of(ctx: &mut Ctx, actor: Option<Actor>) -> Result<Option<Uuid>, Error> {
    Ok(match actor {
        Some(Actor::Human { account_id }) => Some(account_id.0),
        Some(Actor::Agent { on_behalf_of, .. }) => on_behalf_of.map(|a| a.0),
        Some(Actor::ApiSchluessel { id }) => {
            sqlx::query_scalar::<_, Option<Uuid>>("select erstellt_von from api_schluessel where id = $1")
                .bind(id)
                .fetch_optional(ctx.db())
                .await?
                .flatten()
        }
        _ => None,
    })
}

pub struct BankConnectionComplete;

impl Command for BankConnectionComplete {
    const NAME: &'static str = "bank_connection.complete";
    const STEP_UP: bool = true;
    const DESCRIPTION: &'static str = "Complete a Bankzugang with what the bank sent back (state and code, or error): binds the accounts to Bankkonten and reads them the first time. The callback of the person who started it (for an Agent, the person it acts for; for an API-Schlüssel, its creator), on the Mandant it was started for; the state is single use and expires after 30 minutes.";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "the bank sends the person who confirmed there back to the installation",
        "die Bank schickt den Menschen, der dort bestätigt hat, zur Installation zurück",
    ));
    const SECRET: &'static [&'static str] = &["state", "code"];
    const BOOKS_BELEGE: bool = true;
    type Payload = Complete;
    type Output = Completed;
    async fn handle(p: Complete, ctx: &mut Ctx) -> Result<Completed, Error> {
        let used = || {
            konflikt(
                "this link of the bank is used or unknown",
                "Dieser Rücksprung der Bank ist schon verwendet oder unbekannt.",
            )
            .next("Start the connection again (bank_connection.start).")
            .next_de("Verbinde die Bank noch einmal.")
        };
        let id = match parse_token(&p.state) {
            Some((m, id)) if m == ctx.target.id() => id,
            Some(_) => return Err(elsewhere()),
            None => return Err(used()),
        };
        let row = row(ctx, id).await?.ok_or_else(used)?;
        // Single use: only a pending row with this hash; the hash is cleared below in every case.
        if row.state != "pending" || row.state_token_hash.as_deref() != Some(sha256(p.state.as_bytes()).as_slice()) {
            return Err(used());
        }
        // Only the person who started it completes it; refused before anything is used up, so
        // that person still can.
        let starter: serde_json::Value = sqlx::query_scalar("select actor from bank_connection where id = $1")
            .bind(id)
            .fetch_one(ctx.db())
            .await?;
        let starter = account_of(ctx, serde_json::from_value(starter).ok()).await?;
        if starter.is_none() || !matches!(&ctx.actor, Actor::Human { account_id } if Some(account_id.0) == starter) {
            return Err(elsewhere());
        }
        let code_sha256 = p.code.as_deref().map(|c| hex(&sha256(c.as_bytes())));
        if timed_out(&row, ctx.now) {
            return failed(ctx, id, "timeout".into(), code_sha256).await;
        }
        let code = match (p.code.as_deref(), p.error.as_deref()) {
            (_, Some(e)) => {
                // The bank's word, reduced to a code: letters, digits and _ only.
                let e: String = e
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .take(64)
                    .collect();
                return failed(ctx, id, format!("cancelled_at_bank: {e}"), code_sha256).await;
            }
            (Some(c), None) if !c.is_empty() => c,
            _ => {
                return Err(validation(
                    "give the code or the error the bank sent back",
                    "Gib den Code oder den Fehler an, den die Bank zurückgegeben hat.",
                ));
            }
        };
        let consent = port(ctx)?;
        // Before the exchange: a session is never opened that could not be kept.
        secret_store::check(ctx)?;
        let session = match consent.complete(code).await {
            Ok(s) => s,
            Err(e) => {
                tracing::info!(bank_connection = %id, code = %e.code, "bank consent not completed");
                return failed(ctx, id, format!("authorization_failed: {}", e.code), code_sha256).await;
            }
        };
        let session_id = session.session_id.clone();
        let out = activate(ctx, &*consent, id, row.renews, session, code_sha256).await;
        if out.is_err() {
            // The transaction rolls back: no record of the session is left, so it is ended now.
            if let Err(e) = consent.revoke(&session_id).await {
                tracing::warn!(bank_connection = %id, code = %e.code, "bank session not revoked after a failed completion");
            }
        }
        out
    }
}

/// Keeps the session, activates the Bankzugang and reads it.
async fn activate(
    ctx: &mut Ctx,
    consent: &dyn BankConsent,
    id: Uuid,
    renews: Option<Uuid>,
    session: ConsentSession,
    code_sha256: Option<String>,
) -> Result<Completed, Error> {
    secret_store::store(ctx, SECRET_KIND, id, &session.session_id).await?;
    let valid_until = session.valid_until.min(ctx.now + Duration::days(VALIDITY_DAYS));
    sqlx::query(
        "update bank_connection set state = 'active', valid_until = $2, completed_at = $3, state_token_hash = null,
               state_expires_at = null where id = $1",
    )
    .bind(id)
    .bind(valid_until)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    // A renewal supersedes the earlier Bankzugang and ends its session.
    if let Some(old) = renews {
        let o = locked(ctx, old).await?;
        if o.state == "active" {
            end(ctx, old, "superseded", "superseded").await?;
        }
        close_session(ctx, consent, old).await?;
    }
    ctx.emit(
        "bank_connection.activated",
        serde_json::json!({ "bank_connection_id": id, "valid_until": valid_until, "renews": renews }),
    );
    let headers = psu(ctx);
    let s = sync(
        ctx,
        consent,
        id,
        &session.session_id,
        Some(session.accounts),
        headers.as_ref(),
    )
    .await?;
    // A double start: every account is read through another Bankzugang already.
    let mut state = s.state.clone();
    if !s.accounts.is_empty()
        && s.accounts
            .iter()
            .all(|a| matches!(a.outcome.as_str(), "bound_elsewhere" | "not_eligible"))
        && s.accounts.iter().any(|a| a.outcome == "bound_elsewhere")
    {
        end(ctx, id, "failed", "already_connected").await?;
        close_session(ctx, consent, id).await?;
        state = "failed".into();
    }
    let end_reason: Option<String> = sqlx::query_scalar("select end_reason from bank_connection where id = $1")
        .bind(id)
        .fetch_one(ctx.db())
        .await?;
    Ok(Completed {
        bank_connection_id: id,
        state,
        end_reason,
        valid_until: Some(valid_until),
        code_sha256,
        sync: Some(s),
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BankConnectionId {
    pub id: Uuid,
}

pub struct BankConnectionSync;

impl Command for BankConnectionSync {
    const NAME: &'static str = "bank_connection.sync";
    const DESCRIPTION: &'static str = "Read the accounts of an active Bankzugang now: new lines from 7 days before the last delivered day, all history the first time; delivered like bank_transaction.deliver (known lines skipped). Fetched lines notify nobody.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    const BOOKS_BELEGE: bool = true;
    type Payload = BankConnectionId;
    type Output = SyncResult;
    async fn handle(p: BankConnectionId, ctx: &mut Ctx) -> Result<SyncResult, Error> {
        // The runner ends a consent past `valid_until` without the provider when the installation's
        // policy refuses its reads (`bank_schedule`); everyone else needs the provider first.
        let runner = matches!(&ctx.actor, Actor::System { name } if name == crate::bank_schedule::RUNNER);
        let consent = match port(ctx) {
            Ok(c) => Some(c),
            Err(_) if runner => None,
            Err(e) => return Err(e),
        };
        let row = locked(ctx, p.id).await?;
        // A start the account holder abandoned at the bank: the runner ends it as
        // `bank_connection.complete` ends a callback after the 30 minutes.
        if runner && row.state == "pending" && timed_out(&row, ctx.now) {
            failed(ctx, row.id, "timeout".into(), None).await?;
            return Ok(SyncResult {
                bank_connection_id: row.id,
                state: "failed".into(),
                accounts: vec![],
                unbound: vec![],
            });
        }
        if row.state != "active" {
            return Err(konflikt(
                format!("this Bankzugang is {}, not active", row.state),
                "Dieser Bankzugang ist nicht aktiv.",
            )
            .next("Connect the bank again (bank_connection.start with renews).")
            .next_de("Verbinde die Bank neu."));
        }
        if row.valid_until.is_some_and(|v| ctx.now >= v) {
            end(ctx, row.id, "expired", "expired").await?;
            match &consent {
                Some(c) => close_session(ctx, &**c, row.id).await?,
                // The consent has ended at the bank: nothing to withdraw, only to forget.
                None => secret_store::delete(ctx.db(), SECRET_KIND, row.id).await?,
            }
            ctx.warn(
                "bank_connection_expired",
                "The consent at the bank has ended. Renew it: bank_connection.start with renews.",
                "Die Einwilligung bei der Bank ist abgelaufen. Verbinde die Bank neu.",
            );
            return Ok(SyncResult {
                bank_connection_id: row.id,
                state: "expired".into(),
                accounts: vec![],
                unbound: vec![],
            });
        }
        // Without the provider nothing goes further than the expiry above.
        let consent = match consent {
            Some(c) => c,
            None => port(ctx)?,
        };
        let health = crate::bank_schedule::health(ctx.db(), row.id).await?;
        if matches!(ctx.actor, Actor::System { .. }) {
            // The runner of the installation: due once more under the row lock, so a read a
            // person started meanwhile is not repeated.
            if !due(&health, ctx.now).sync {
                return Ok(SyncResult {
                    bank_connection_id: row.id,
                    state: row.state,
                    accounts: vec![],
                    unbound: vec![],
                });
            }
        } else if let Some(wait) = health
            .last_attempt_at
            .map(|a| a + MANUAL_EVERY - ctx.now)
            .filter(|w| *w > Duration::zero())
        {
            let min = (wait.num_seconds() + 59) / 60;
            return Err(konflikt(
                format!(
                    "this Bankzugang was read less than 5 minutes ago; wait {min} min ({} s)",
                    wait.num_seconds()
                ),
                format!("Dieser Bankzugang wurde vor weniger als 5 Minuten abgerufen; warte noch {min} Min."),
            )
            .next(format!(
                "Call bank_connection.sync again in {min} min; the lines read so far are in bank_transaction.list."
            ))
            .next_de(format!(
                "Ruf in {min} Min. erneut ab; die bisher abgerufenen Umsätze siehst du schon jetzt."
            )));
        }
        let s = session(ctx, row.id).await?;
        let headers = psu(ctx);
        let r = sync(ctx, &*consent, row.id, &s, None, headers.as_ref()).await?;
        if r.state == "active" {
            remind(ctx, row.id).await?;
        }
        Ok(r)
    }
}

/// Emits the reminders that are due after a read and not emitted yet: `bank_connection.expiring`
/// 14 and 7 days before `valid_until`, `bank_connection.failing` after three failed days; each
/// once (the Event table is the memory). The notification centre tells the persons with the
/// right to manage the Mandant; agents read the Events.
async fn remind(ctx: &mut Ctx, id: Uuid) -> Result<(), Error> {
    let health = crate::bank_schedule::health(ctx.db(), id).await?;
    let aspsp: String = sqlx::query_scalar("select aspsp_name from bank_connection where id = $1")
        .bind(id)
        .fetch_one(ctx.db())
        .await?;
    let d = due(&health, ctx.now);
    let last_day = health.valid_until.map(|v| ctx.zeitzone().tag(v));
    for (t, p) in crate::bank_schedule::events(id, &aspsp, last_day, &d) {
        let told: bool = sqlx::query_scalar("select exists(select 1 from event where type = $1 and payload @> $2)")
            .bind(t)
            .bind(&p)
            .fetch_one(ctx.db())
            .await?;
        if !told {
            ctx.emit(t, p);
        }
    }
    Ok(())
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Revoked {
    pub bank_connection_id: Uuid,
    pub state: String,
}

pub struct BankConnectionRevoke;

impl Command for BankConnectionRevoke {
    const NAME: &'static str = "bank_connection.revoke";
    const DESCRIPTION: &'static str = "End a Bankzugang: nothing is read any more, then the consent is withdrawn at the provider. Bankkonten and their lines stay.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    const ANHALTEN: bool = true;
    type Payload = BankConnectionId;
    type Output = Revoked;
    async fn handle(p: BankConnectionId, ctx: &mut Ctx) -> Result<Revoked, Error> {
        let row = locked(ctx, p.id).await?;
        if !matches!(row.state.as_str(), "pending" | "active") {
            return Err(konflikt(
                format!("this Bankzugang has ended already ({})", row.state),
                "Dieser Bankzugang ist schon beendet.",
            ));
        }
        // State first: from here no sync reads; then the provider.
        end(ctx, row.id, "revoked", "revoked_by_user").await?;
        if let Ok(consent) = port(ctx) {
            close_session(ctx, &*consent, row.id).await?;
        }
        Ok(Revoked {
            bank_connection_id: row.id,
            state: "revoked".into(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreparationOf {
    /// The pending Bankzugang whose start answered `step: prepare`.
    pub id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PreparationState {
    /// `ready`: the preparing step is done, start again with the same choice for the consent;
    /// `pending`: not yet; `unknown`: the provider cannot tell, the account holder says when.
    pub state: Preparation,
}

pub struct BankConnectionPreparation;

impl Command for BankConnectionPreparation {
    const NAME: &'static str = "bank_connection.preparation";
    const DESCRIPTION: &'static str = "Whether the preparing step that bank_connection.start answered with step prepare is done for this pending Bankzugang: ready (start again with the same choice for the consent), pending, or unknown (the provider cannot tell). Only the person who started it, on its Mandant.";
    const KIND: Kind = Kind::Query;
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "it follows a step the account holder does in a browser; a program starts again once the account holder says the step is done",
        "Es verfolgt einen Schritt, den der Kontoinhaber im Browser erledigt; ein Programm startet noch einmal, sobald der Kontoinhaber sagt, dass er erledigt ist.",
    ));
    type Payload = PreparationOf;
    type Output = PreparationState;
    async fn handle(p: PreparationOf, ctx: &mut Ctx) -> Result<PreparationState, Error> {
        let consent = port(ctx)?;
        // The person who started it, on this Mandant, while it is pending; anything else: not found.
        let bank: Option<(String, String, String)> = sqlx::query_as(
            "select aspsp_name, aspsp_country, psu_type from bank_connection
              where id = $1 and mandant_id = $2 and actor = $3 and state = 'pending'",
        )
        .bind(p.id)
        .bind(ctx.target.id())
        .bind(crate::actor_json(ctx)?)
        .fetch_optional(ctx.db())
        .await?;
        let Some((name, country, psu)) = bank else {
            return Err(not_found("pending Bankzugang", "Den wartenden Bankzugang"));
        };
        let psu = if psu == PsuType::Personal.as_str() {
            PsuType::Personal
        } else {
            PsuType::Business
        };
        Ok(PreparationState {
            state: consent.prepared(&Aspsp { name, country }, psu).await,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Banks {
    /// ISO 3166-1 alpha-2, such as DE.
    pub country: String,
    /// Only the banks for this kind of account holder.
    #[serde(default)]
    pub psu_type: Option<PsuType>,
}

pub struct BankConnectionBanks;

impl Command for BankConnectionBanks {
    const NAME: &'static str = "bank_connection.banks";
    const DESCRIPTION: &'static str = "The banks of a country a Bankzugang can be started with (the bank picker), optionally only those for business or personal accounts, by name: the name bank_connection.start takes, and the logo when the provider gives one.";
    const KIND: Kind = Kind::Query;
    type Payload = Banks;
    type Output = Vec<BankInfo>;
    async fn handle(p: Banks, ctx: &mut Ctx) -> Result<Vec<BankInfo>, Error> {
        let consent = port(ctx)?;
        let country = p.country.trim().to_uppercase();
        if country.len() != 2 || !country.chars().all(|c| c.is_ascii_uppercase()) {
            return Err(validation(
                "name the country as two letters (country, such as DE)",
                "Nenne das Land mit zwei Buchstaben, etwa DE.",
            ));
        }
        let mut list = consent
            .banks(&country, p.psu_type)
            .await
            .map_err(|e| provider_error(&e))?;
        list.sort_by_key(|b| b.name.to_lowercase());
        Ok(list)
    }
}

/// A Bankkonto read through a Bankzugang.
#[derive(Serialize, schemars::JsonSchema)]
pub struct BoundAccount {
    pub bank_account_id: Uuid,
    pub name: String,
    pub iban: String,
    pub last_delivered_day: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BankConnection {
    pub bank_connection_id: Uuid,
    pub provider: String,
    pub aspsp_name: String,
    pub aspsp_country: String,
    pub psu_type: String,
    /// `pending`, `active`, `expired`, `revoked`, `superseded` or `failed`.
    pub state: String,
    /// The state as shown: `expiring` for an active one within 14 days of `valid_until`,
    /// `expired` once it has passed; else `state`.
    pub status: String,
    pub valid_until: Option<DateTime<Utc>>,
    pub renews: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub end_reason: Option<String>,
    pub last_attempt_at: Option<DateTime<Utc>>,
    pub last_success_at: Option<DateTime<Utc>>,
    pub failure_count: i32,
    pub next_attempt_at: Option<DateTime<Utc>>,
    /// The provider's error code of the last failed read.
    pub last_error: Option<String>,
    pub bank_accounts: Vec<BoundAccount>,
}

/// The status shown (ADR 0058: "expiring" is derived, not stored).
pub fn status(state: &str, valid_until: Option<DateTime<Utc>>, now: DateTime<Utc>) -> &str {
    match (state, valid_until) {
        ("active", Some(v)) if now >= v => "expired",
        ("active", Some(v)) if now >= v - Duration::days(EXPIRING_DAYS) => "expiring",
        _ => state,
    }
}

type ListRow = (
    Uuid,
    String,
    String,
    String,
    String,
    String,
    Option<DateTime<Utc>>,
    Option<Uuid>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<String>,
);
type Health = (
    Uuid,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    i32,
    Option<DateTime<Utc>>,
    Option<String>,
);

pub struct BankConnectionList;

impl Command for BankConnectionList {
    const NAME: &'static str = "bank_connection.list";
    const DESCRIPTION: &'static str = "Every Bankzugang of the Mandant, newest first, with its status (active, expiring, expired, revoked, superseded, failed, pending), its health and its Bankkonten.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<BankConnection>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<BankConnection>, Error> {
        let rows: Vec<ListRow> = sqlx::query_as(
            "select id, provider, aspsp_name, aspsp_country, psu_type, state, valid_until, renews, created_at, completed_at,
               ended_at, end_reason
             from bank_connection order by created_at desc, id",
        )
        .fetch_all(ctx.db())
        .await?;
        let health: Vec<Health> = sqlx::query_as(
            "select id, last_attempt_at, last_success_at, failure_count, next_attempt_at, last_error from bank_connection",
        )
        .fetch_all(ctx.db())
        .await?;
        let konten: Vec<(Uuid, Uuid, String, String, Option<NaiveDate>)> = sqlx::query_as(
            "select bank_connection_id, id, name, iban, last_delivered_day from bankkonto
             where bank_connection_id is not null order by name, id",
        )
        .fetch_all(ctx.db())
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let h = health
                    .iter()
                    .find(|h| h.0 == r.0)
                    .cloned()
                    .unwrap_or((r.0, None, None, 0, None, None));
                BankConnection {
                    status: status(&r.5, r.6, ctx.now).into(),
                    bank_accounts: konten
                        .iter()
                        .filter(|k| k.0 == r.0)
                        .map(|k| BoundAccount {
                            bank_account_id: k.1,
                            name: k.2.clone(),
                            iban: k.3.clone(),
                            last_delivered_day: k.4,
                        })
                        .collect(),
                    bank_connection_id: r.0,
                    provider: r.1,
                    aspsp_name: r.2,
                    aspsp_country: r.3,
                    psu_type: r.4,
                    state: r.5,
                    valid_until: r.6,
                    renews: r.7,
                    created_at: r.8,
                    completed_at: r.9,
                    ended_at: r.10,
                    end_reason: r.11,
                    last_attempt_at: h.1,
                    last_success_at: h.2,
                    failure_count: h.3,
                    next_attempt_at: h.4,
                    last_error: h.5,
                }
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    //! The binding and loading rules of ADR 0058, one case each.
    use super::*;
    use decuma_ports::bank::{BankBalance, BankTransaction};

    fn konto(hash: &str, iban: Option<&str>, currency: &str, typ: Option<&str>) -> ConsentAccount {
        ConsentAccount {
            identification_hash: hash.into(),
            uid: format!("uid-{hash}"),
            iban: iban.map(Into::into),
            currency: currency.into(),
            name: None,
            cash_account_type: typ.map(Into::into),
        }
    }
    fn held(hash: Option<&str>, iban: &str, elsewhere: bool) -> Held {
        Held {
            id: Uuid::from_u128(iban.len() as u128 + hash.map_or(0, |h| h.len() as u128) * 100),
            iban: iban.into(),
            identification_hash: hash.map(Into::into),
            bound_elsewhere: elsewhere,
        }
    }
    /// An obviously invented IBAN (check digits 00), built at runtime.
    fn iban(n: u32) -> String {
        format!("DE{}{n:018}", "00")
    }

    /// ADR 0058, Binding: only EUR accounts with an IBAN are bound; cards and loans never.
    #[test]
    fn only_eur_accounts_with_an_iban_are_bound_never_cards_or_loans() {
        let accounts = [
            konto("h1", Some(&*iban(1)), "EUR", Some("CACC")),
            konto("h2", Some(&*iban(2)), "USD", None),
            konto("h3", None, "EUR", None),
            konto("h4", Some(&*iban(2)), "EUR", Some("CARD")),
            konto("h5", Some(&*iban(2)), "EUR", Some("LOAN")),
        ];
        assert_eq!(
            binding(&accounts, &[]),
            vec![
                Bind::New,
                Bind::NotEligible,
                Bind::NotEligible,
                Bind::NotEligible,
                Bind::NotEligible
            ]
        );
    }

    /// ADR 0058, Binding: by the account hash with the IBAN as a check; an IBAN mismatch for a known
    /// hash is refused, never rebound; a Bankkonto without a hash is found by its IBAN.
    #[test]
    fn binding_is_by_hash_checked_by_iban_and_a_mismatch_is_refused() {
        let by_hash = held(Some("h1"), &iban(1), false);
        assert_eq!(
            binding(
                &[konto("h1", Some(&*iban(1)), "EUR", None)],
                std::slice::from_ref(&by_hash)
            ),
            vec![Bind::Existing(by_hash.id)]
        );
        assert_eq!(
            binding(
                &[konto("h1", Some(&*iban(2)), "EUR", None)],
                std::slice::from_ref(&by_hash)
            ),
            vec![Bind::IbanMismatch(by_hash.id)]
        );
        let spaced = iban(1)
            .chars()
            .collect::<Vec<_>>()
            .chunks(4)
            .map(|c| c.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join(" ");
        let by_iban = held(None, &spaced, false);
        assert_eq!(
            binding(
                &[konto("h9", Some(&*iban(1)), "EUR", None)],
                std::slice::from_ref(&by_iban)
            ),
            vec![Bind::Existing(by_iban.id)]
        );
        assert_eq!(
            binding(
                &[konto("h9", Some(&*iban(1)), "EUR", None)],
                std::slice::from_ref(&by_hash)
            ),
            vec![Bind::IbanMismatch(by_hash.id)]
        );
    }

    /// ADR 0058, Binding: one active Bankzugang per Bankkonto.
    #[test]
    fn a_bankkonto_of_another_active_bankzugang_is_not_bound() {
        let k = held(Some("h1"), &iban(1), true);
        assert_eq!(
            binding(&[konto("h1", Some(&*iban(1)), "EUR", None)], std::slice::from_ref(&k)),
            vec![Bind::BoundElsewhere(k.id)]
        );
    }

    /// ADR 0058, Loading: the first read takes all history, later reads start 7 days before the last
    /// delivered day and end today.
    #[test]
    fn the_first_read_is_all_history_later_ones_from_the_last_day_minus_seven() {
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        assert_eq!(range(None, d("2026-02-02")), StatementRange::Longest);
        assert_eq!(
            range(Some(d("2026-01-31")), d("2026-02-02")),
            StatementRange::Days {
                from: d("2026-01-24"),
                to: d("2026-02-02")
            }
        );
    }

    /// ADR 0058, Loading: lines before the day a known Bankkonto opens are covered by its opening
    /// balance; the statement starts on that day with the balance walked forward.
    #[test]
    fn a_statement_starts_on_the_opening_day_of_its_bankkonto() {
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        let t = |day: &str, amount: i64| BankTransaction {
            booking_date: d(day),
            amount: Betrag::new(amount, 0),
            ..Default::default()
        };
        let s = ConsentStatement {
            currency: "EUR".into(),
            opening_balance: Some(BankBalance {
                date: d("2025-12-31"),
                amount: Betrag::new(100, 0),
            }),
            closing_balance: Some(BankBalance {
                date: d("2026-01-20"),
                amount: Betrag::new(130, 0),
            }),
            transactions: vec![t("2026-01-05", 10), t("2026-01-15", 20)],
            rows_refused: 0,
        };
        let s = from_opening(s, d("2026-01-10"));
        assert_eq!(s.transactions.len(), 1);
        let o = s.opening_balance.unwrap();
        assert_eq!((o.date, o.amount), (d("2026-01-09"), Betrag::new(110, 0)));
    }

    /// A fetched line takes a name of up to 140 and a text of up to 1,000 characters.
    #[test]
    fn a_line_is_too_long_past_140_characters_of_name_or_1000_of_text() {
        let t = |name: usize, text: usize| BankTransaction {
            name: Some("N".repeat(name)),
            reference_text: Some("T".repeat(text)),
            ..Default::default()
        };
        assert_eq!(
            [t(140, 1000), t(141, 10), t(10, 1001)].map(|x| too_long(&x)),
            [false, true, true]
        );
    }

    #[test]
    fn a_state_token_names_its_mandant_and_bankzugang() {
        let (m, id) = (Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(parse_token(&token(m, id)), Some((m, id)));
        assert_eq!(parse_token(&format!("{m}.{id}.short")), None);
    }

    /// ADR 0058, States: "expiring" is derived from valid_until (14 days).
    #[test]
    fn expiring_is_derived_fourteen_days_before_valid_until() {
        let v: DateTime<Utc> = "2026-06-30T00:00:00Z".parse().unwrap();
        let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
        assert_eq!(status("active", Some(v), at("2026-06-15T23:59:59Z")), "active");
        assert_eq!(status("active", Some(v), at("2026-06-16T00:00:00Z")), "expiring");
        assert_eq!(status("active", Some(v), at("2026-06-30T00:00:00Z")), "expired");
        assert_eq!(status("revoked", Some(v), at("2026-06-16T00:00:00Z")), "revoked");
    }
}
