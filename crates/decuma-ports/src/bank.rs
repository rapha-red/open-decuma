//! The bank port (ADR 0051): the accounts a bank connection offers and a statement of one account
//! for a range of days, as typed records. A statement goes through the path of
//! `bank_transaction.deliver` (known lines, balance continuity, kept as a Beleg); the port never
//! books. Providers: the fake of `decuma dev` and the tests, and the generic HTTP provider
//! ([`HttpBank`]) for a service the operator runs. No bank protocol is built in.
//!
//! Next to it the consent port (ADR 0058, [`BankConsent`]): live read access per Mandant through a
//! consent the account holder gives at the bank, with its fake ([`ConsentFake`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::BoxFuture;

/// One account the bank connection offers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BankAccountInfo {
    pub iban: String,
    #[serde(default)]
    pub name: Option<String>,
    /// ISO 4217; the import reads EUR accounts only.
    pub currency: String,
}

/// A balance on a day, as the bank states it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BankBalance {
    pub date: NaiveDate,
    pub amount: Decimal,
}

/// One booked line of a statement.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BankTransaction {
    pub booking_date: NaiveDate,
    #[serde(default)]
    pub value_date: Option<NaiveDate>,
    /// Credit positive, debit negative, at most two decimals.
    pub amount: Decimal,
    /// Name of the other side.
    #[serde(default)]
    pub name: Option<String>,
    /// IBAN of the other side.
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub reference_text: Option<String>,
    #[serde(default)]
    pub bank_reference: Option<String>,
    #[serde(default)]
    pub end_to_end_reference: Option<String>,
    /// A returned payment: the reason the bank gives (such as a SEPA reason code).
    #[serde(default)]
    pub return_reason: Option<String>,
}

/// The booked lines of one account between two balances.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BankStatement {
    /// ISO 4217 of every amount.
    pub currency: String,
    pub opening_balance: BankBalance,
    pub closing_balance: BankBalance,
    pub transactions: Vec<BankTransaction>,
}

/// The bank port. `Err` is a provider that did not answer or refused, in its own words.
pub trait BankData: Send + Sync {
    fn accounts<'a>(&'a self) -> BoxFuture<'a, Result<Vec<BankAccountInfo>, String>>;
    /// The booked lines of the account `iban` from `from` to `to` (both inclusive), with the
    /// balance before the first and after the last day.
    fn statement<'a>(
        &'a self,
        iban: &'a str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> BoxFuture<'a, Result<BankStatement, String>>;
}

/// The bank port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Bank(pub Arc<dyn BankData>);

/// The fake of `decuma dev` and the tests: offers the accounts set and answers each IBAN with the
/// statement set for it (whatever the range), else refuses (`PUT /dev/bank`).
#[derive(Default)]
pub struct BankFake {
    accounts: Mutex<Vec<BankAccountInfo>>,
    statements: Mutex<HashMap<String, BankStatement>>,
}

impl BankFake {
    pub fn set(&self, account: BankAccountInfo, statement: Option<BankStatement>) {
        if let Some(s) = statement {
            self.statements
                .lock()
                .expect("fake lock")
                .insert(account.iban.clone(), s);
        }
        let mut a = self.accounts.lock().expect("fake lock");
        a.retain(|x| x.iban != account.iban);
        a.push(account);
    }
}

impl BankData for BankFake {
    fn accounts<'a>(&'a self) -> BoxFuture<'a, Result<Vec<BankAccountInfo>, String>> {
        let a = self.accounts.lock().expect("fake lock").clone();
        Box::pin(async move { Ok(a) })
    }
    fn statement<'a>(
        &'a self,
        iban: &'a str,
        _: NaiveDate,
        _: NaiveDate,
    ) -> BoxFuture<'a, Result<BankStatement, String>> {
        let s = self.statements.lock().expect("fake lock").get(iban).cloned();
        Box::pin(async move { s.ok_or_else(|| format!("no statement for {iban} (fake)")) })
    }
}

/// The generic HTTP provider: a service the operator runs in front of their bank (https://decuma.de/en/docs/developers/ports-hooks).
/// `GET {url}/accounts` answers `{accounts: [BankAccountInfo]}`; `GET
/// {url}/accounts/{iban}/statement?from=YYYY-MM-DD&to=YYYY-MM-DD` answers a `BankStatement`.
/// Configured by `DECUMA_BANK_URL` and `DECUMA_BANK_API_KEY` (optional, sent as bearer token).
pub struct HttpBank {
    url: String,
    key: Option<String>,
    http: reqwest::Client,
}

impl HttpBank {
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let url = var("DECUMA_BANK_URL").ok_or("DECUMA_BANK_URL is required")?;
        match reqwest::Url::parse(&url) {
            Ok(u) if matches!(u.scheme(), "http" | "https") => {}
            _ => return Err(format!("DECUMA_BANK_URL: {url:?} is no http(s) address")),
        }
        Ok(Self {
            url: url.trim_end_matches('/').to_string(),
            key: var("DECUMA_BANK_API_KEY"),
            http: reqwest::Client::new(),
        })
    }

    async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, String> {
        let mut r = self
            .http
            .get(format!("{}{path}", self.url))
            .timeout(Duration::from_secs(60));
        if let Some(k) = &self.key {
            r = r.bearer_auth(k);
        }
        let r = r.send().await.map_err(|e| format!("bank service unreachable: {e}"))?;
        let status = r.status();
        if !status.is_success() {
            return Err(format!("bank service answered {status}"));
        }
        r.json()
            .await
            .map_err(|e| format!("bank service answered no valid record: {e}"))
    }
}

impl BankData for HttpBank {
    fn accounts<'a>(&'a self) -> BoxFuture<'a, Result<Vec<BankAccountInfo>, String>> {
        #[derive(Deserialize)]
        struct Accounts {
            accounts: Vec<BankAccountInfo>,
        }
        Box::pin(async move { Ok(self.get::<Accounts>("/accounts").await?.accounts) })
    }
    fn statement<'a>(
        &'a self,
        iban: &'a str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> BoxFuture<'a, Result<BankStatement, String>> {
        Box::pin(async move {
            // An IBAN is letters and digits only: nothing to escape in the path.
            if !iban.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(format!("{iban:?} is no IBAN"));
            }
            self.get(&format!("/accounts/{iban}/statement?from={from}&to={to}"))
                .await
        })
    }
}

// ---------- Consent port (ADR 0058) ----------

/// Whether the account holder is a business or a person, as the provider asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum PsuType {
    Business,
    Personal,
}

impl PsuType {
    pub fn as_str(self) -> &'static str {
        match self {
            PsuType::Business => "business",
            PsuType::Personal => "personal",
        }
    }
}

/// The bank (ASPSP) as the provider names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aspsp {
    pub name: String,
    /// ISO 3166-1 alpha-2.
    pub country: String,
}

/// A bank the account holder can choose in the bank picker, as the provider lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BankInfo {
    /// The bank name `bank_connection.start` takes as `aspsp_name`.
    pub name: String,
    /// ISO 3166-1 alpha-2.
    pub country: String,
    /// Address of the bank's logo at the provider, when it gives one.
    #[serde(default)]
    pub logo: Option<String>,
}

/// One account a consent session offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsentAccount {
    /// The provider's identity of the account, stable across sessions: the binding key.
    pub identification_hash: String,
    /// The id of the account inside this session (for `statement`); never stored as identity.
    pub uid: String,
    #[serde(default)]
    pub iban: Option<String>,
    /// ISO 4217.
    pub currency: String,
    #[serde(default)]
    pub name: Option<String>,
    /// As the provider states it (such as `CACC`, `CARD`, `LOAN`); cards and loans are never bound.
    #[serde(default)]
    pub cash_account_type: Option<String>,
}

/// A session opened by `complete`. `session_id` is a secret: it goes to the secret store only, and
/// `Debug` prints it as `***`.
#[derive(Clone, PartialEq, Eq)]
pub struct ConsentSession {
    pub session_id: String,
    pub accounts: Vec<ConsentAccount>,
    /// The end of the consent as granted.
    pub valid_until: DateTime<Utc>,
}

impl std::fmt::Debug for ConsentSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsentSession")
            .field("session_id", &"***")
            .field("accounts", &self.accounts)
            .field("valid_until", &self.valid_until)
            .finish()
    }
}

/// The booked lines of one account as the consent port reads them. A bank that states no
/// balance gives none (the lines are then delivered without a balance check); lines the provider
/// could not take over (no booking day, another currency, incomplete) are counted, not passed on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConsentStatement {
    /// ISO 4217 of every amount.
    pub currency: String,
    pub opening_balance: Option<BankBalance>,
    pub closing_balance: Option<BankBalance>,
    pub transactions: Vec<BankTransaction>,
    /// Lines the provider left out because it could not read them.
    pub rows_refused: usize,
}

/// What the URL of `start` opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartStep {
    /// The consent at the bank; the bank sends the account holder back to the redirect URL.
    #[default]
    Consent,
    /// A step at the provider's own site that prepares the consent and does not come back to the
    /// installation; once it is done (as the provider tells), a start with the same choice answers
    /// the consent.
    Prepare,
}

/// Whether the preparing step of a start is done, as the provider tells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Preparation {
    /// Done: a start with the same choice answers the consent.
    Ready,
    /// Not yet, or the provider cannot tell right now. Never "done" by itself.
    Pending,
    /// The provider cannot tell (the default): the account holder says when it is done.
    #[default]
    Unknown,
}

/// The answer of `start`: the URL the account holder opens and what it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentStart {
    pub url: String,
    pub step: StartStep,
}

impl From<String> for ConsentStart {
    /// The consent at the bank.
    fn from(url: String) -> Self {
        Self {
            url,
            step: StartStep::Consent,
        }
    }
}

/// The days a statement covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatementRange {
    /// All history the provider gives (the first read of an account).
    Longest,
    /// Booking days from `from` to `to`, both inclusive.
    Days { from: NaiveDate, to: NaiveDate },
}

/// The status of a session at the provider, read after a failed read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionStatus {
    Active,
    Expired,
    /// Closed or invalid: counts as expired.
    Closed,
    /// Revoked by the account holder at the bank.
    Revoked,
}

/// Headers about the person in front of the screen, sent only on a read a person started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PsuHeaders(pub Vec<(String, String)>);

/// A refusal or failure of the provider, reduced to its code and HTTP status: never a response
/// body, a session id, a code or a token (they would reach logs and error texts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsentError {
    pub code: String,
    pub http_status: Option<u16>,
    /// The provider or the bank limits the number of reads: try again hours later.
    pub rate_limited: bool,
}

impl ConsentError {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            http_status: None,
            rate_limited: false,
        }
    }
}

impl std::fmt::Display for ConsentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.http_status {
            Some(s) => write!(f, "{} (HTTP {s})", self.code),
            None => write!(f, "{}", self.code),
        }
    }
}

/// The consent port: live read access to the accounts of one Mandant, granted by the account
/// holder at the bank for a limited time. Read only: no implementation calls a payment endpoint.
/// A provider is wrapped by another implementation that delegates (steps before `start` or after
/// `revoke`); that is the extension point.
pub trait BankConsent: Send + Sync {
    /// The provider key stored with each Bankzugang.
    fn provider(&self) -> &str;
    /// The banks of a country the account holder can choose (the bank picker), for one PSU type
    /// when given. A provider may cache the list (Enable Banking reads it once a day).
    fn banks<'a>(
        &'a self,
        country: &'a str,
        psu_type: Option<PsuType>,
    ) -> BoxFuture<'a, Result<Vec<BankInfo>, ConsentError>>;
    /// Opens a consent at the bank; the URL the account holder opens. The bank sends them back to
    /// `redirect_url` with `state` and a `code` (or an `error`). `valid_until` is the longest
    /// validity asked for; the provider grants at most what the bank allows. A provider that needs a
    /// step at its own site before the consent answers that step with [`StartStep::Prepare`].
    fn start<'a>(
        &'a self,
        aspsp: &'a Aspsp,
        psu_type: PsuType,
        redirect_url: &'a str,
        valid_until: DateTime<Utc>,
        state: &'a str,
    ) -> BoxFuture<'a, Result<ConsentStart, ConsentError>>;
    /// Whether the preparing step a start for this bank answered ([`StartStep::Prepare`]) is done;
    /// [`Preparation::Unknown`] by default. A wrapper that knows more (who started it) answers in
    /// its own Command instead.
    fn prepared<'a>(&'a self, aspsp: &'a Aspsp, psu_type: PsuType) -> BoxFuture<'a, Preparation> {
        let _ = (aspsp, psu_type);
        Box::pin(async { Preparation::Unknown })
    }
    /// Exchanges the callback code for a session.
    fn complete<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<ConsentSession, ConsentError>>;
    fn accounts<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<Vec<ConsentAccount>, ConsentError>>;
    /// The booked lines of one account (`uid` of this session) with the balances around them.
    fn statement<'a>(
        &'a self,
        session_id: &'a str,
        account_uid: &'a str,
        range: StatementRange,
        psu: Option<&'a PsuHeaders>,
    ) -> BoxFuture<'a, Result<ConsentStatement, ConsentError>>;
    fn status<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<SessionStatus, ConsentError>>;
    /// Ends the session at the provider.
    fn revoke<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<(), ConsentError>>;
}

/// The consent port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Consent(pub Arc<dyn BankConsent>);

/// One account of the consent fake: what a session offers, its booked lines and the balance
/// before the first of them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FakeAccount {
    pub account: ConsentAccount,
    pub opening_balance: BankBalance,
    #[serde(default)]
    pub transactions: Vec<BankTransaction>,
    /// The bank states no balance: statements come without one.
    #[serde(default)]
    pub without_balance: bool,
    /// Lines the provider could not read, counted on each statement.
    #[serde(default)]
    pub rows_refused: usize,
}

#[derive(Default)]
struct FakeState {
    accounts: Vec<FakeAccount>,
    sessions: HashMap<String, SessionStatus>,
    issued: u32,
    /// The next call of `statement` and `accounts` fails with this code.
    failing: Option<String>,
    reads: Vec<StatementRange>,
    /// Logo addresses by bank name.
    logos: HashMap<String, String>,
    /// How many of the next starts answer a preparing step.
    prepare: u32,
    /// What `prepared` answers.
    prepared: Preparation,
}

/// The fake of `decuma dev` and the tests (`PUT /dev/bank_consent`): `start` answers the redirect
/// URL itself with `state` and a fake `code`, so the flow runs without a bank; every session offers
/// the accounts set; a statement holds the lines set within its range.
#[derive(Default)]
pub struct ConsentFake(Mutex<FakeState>);

impl ConsentFake {
    /// Offers this account (replacing one with the same identification hash).
    pub fn set(&self, a: FakeAccount) {
        let mut s = self.0.lock().expect("fake lock");
        s.accounts
            .retain(|x| x.account.identification_hash != a.account.identification_hash);
        s.accounts.push(a);
    }
    /// Drops an account from every session (closed at the bank).
    pub fn remove(&self, identification_hash: &str) {
        let mut s = self.0.lock().expect("fake lock");
        s.accounts
            .retain(|x| x.account.identification_hash != identification_hash);
    }
    /// The status every session reports from now on (`Revoked`: revoked at the bank).
    pub fn set_status(&self, status: SessionStatus) {
        let mut s = self.0.lock().expect("fake lock");
        for v in s.sessions.values_mut() {
            *v = status;
        }
    }
    /// The next read fails with `code` (a transient error unless the status says otherwise).
    pub fn fail_next(&self, code: &str) {
        self.0.lock().expect("fake lock").failing = Some(code.into());
    }
    /// The session ids issued and their status: the tests look for them where no secret may be.
    pub fn sessions(&self) -> Vec<(String, SessionStatus)> {
        let s = self.0.lock().expect("fake lock");
        let mut v: Vec<_> = s.sessions.iter().map(|(k, v)| (k.clone(), *v)).collect();
        v.sort();
        v
    }
    /// The bank `name` lists this logo address from now on.
    pub fn set_logo(&self, name: &str, url: &str) {
        self.0.lock().expect("fake lock").logos.insert(name.into(), url.into());
    }
    /// The next `n` starts answer a preparing step (a page of the installation itself,
    /// `/dev/bank_consent/page`) instead of the consent.
    pub fn prepare_next(&self, n: u32) {
        self.0.lock().expect("fake lock").prepare = n;
    }
    /// What `prepared` answers from now on (at first `Unknown`).
    pub fn set_prepared(&self, p: Preparation) {
        self.0.lock().expect("fake lock").prepared = p;
    }
    /// The ranges read so far.
    pub fn reads(&self) -> Vec<StatementRange> {
        self.0.lock().expect("fake lock").reads.clone()
    }
    fn session(&self, id: &str) -> Result<(), ConsentError> {
        match self.0.lock().expect("fake lock").sessions.get(id) {
            Some(SessionStatus::Active) => Ok(()),
            Some(_) => Err(ConsentError {
                code: "SESSION_NOT_AUTHORIZED".into(),
                http_status: Some(401),
                rate_limited: false,
            }),
            None => Err(ConsentError::new("UNKNOWN_SESSION")),
        }
    }
    fn failing(&self) -> Result<(), ConsentError> {
        match self.0.lock().expect("fake lock").failing.take() {
            Some(code) => Err(ConsentError {
                code,
                http_status: Some(503),
                rate_limited: false,
            }),
            None => Ok(()),
        }
    }
}

/// The synthetic banks of the fake: (name, country, PSU types).
const FAKE_BANKS: &[(&str, &str, &[PsuType])] = &[
    ("Beispielbank", "DE", &[PsuType::Business, PsuType::Personal]),
    ("Musterbank", "DE", &[PsuType::Business, PsuType::Personal]),
    ("Geschäftsbank Muster", "DE", &[PsuType::Business]),
    ("Privatbank Beispiel", "DE", &[PsuType::Personal]),
    ("Banque Exemple", "FR", &[PsuType::Business, PsuType::Personal]),
];

impl BankConsent for ConsentFake {
    fn provider(&self) -> &str {
        "fake"
    }
    fn banks<'a>(
        &'a self,
        country: &'a str,
        psu_type: Option<PsuType>,
    ) -> BoxFuture<'a, Result<Vec<BankInfo>, ConsentError>> {
        let logos = self.0.lock().expect("fake lock").logos.clone();
        let list = FAKE_BANKS
            .iter()
            .filter(|(_, c, types)| *c == country && psu_type.is_none_or(|p| types.contains(&p)))
            .map(|(name, c, _)| BankInfo {
                name: (*name).into(),
                country: (*c).into(),
                logo: logos.get(*name).cloned(),
            })
            .collect();
        Box::pin(async move { Ok(list) })
    }
    fn start<'a>(
        &'a self,
        _: &'a Aspsp,
        _: PsuType,
        redirect_url: &'a str,
        _: DateTime<Utc>,
        state: &'a str,
    ) -> BoxFuture<'a, Result<ConsentStart, ConsentError>> {
        let (n, prepare) = {
            let mut s = self.0.lock().expect("fake lock");
            s.issued += 1;
            let prepare = s.prepare > 0;
            s.prepare = s.prepare.saturating_sub(1);
            (s.issued, prepare)
        };
        Box::pin(async move {
            Ok(if prepare {
                // A page of the installation itself, so the flow runs without a provider.
                let base = redirect_url.trim_end_matches("/bank/callback");
                ConsentStart {
                    url: format!("{base}/dev/bank_consent/page#prepare-{n}"),
                    step: StartStep::Prepare,
                }
            } else {
                format!("{redirect_url}?state={state}&code=fake-code-{n}").into()
            })
        })
    }
    fn prepared<'a>(&'a self, _: &'a Aspsp, _: PsuType) -> BoxFuture<'a, Preparation> {
        let p = self.0.lock().expect("fake lock").prepared;
        Box::pin(async move { p })
    }
    fn complete<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<ConsentSession, ConsentError>> {
        Box::pin(async move {
            let Some(n) = code.strip_prefix("fake-code-") else {
                return Err(ConsentError {
                    code: "AUTHORIZATION_CODE_INVALID".into(),
                    http_status: Some(422),
                    rate_limited: false,
                });
            };
            let mut s = self.0.lock().expect("fake lock");
            let id = format!("fake-session-{n}-{}", s.sessions.len() + 1);
            s.sessions.insert(id.clone(), SessionStatus::Active);
            Ok(ConsentSession {
                session_id: id,
                accounts: s.accounts.iter().map(|a| a.account.clone()).collect(),
                // A fixed end far ahead: the fake knows no clock (the Command caps it).
                valid_until: DateTime::<Utc>::MAX_UTC,
            })
        })
    }
    fn accounts<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<Vec<ConsentAccount>, ConsentError>> {
        Box::pin(async move {
            self.session(session_id)?;
            self.failing()?;
            let s = self.0.lock().expect("fake lock");
            Ok(s.accounts.iter().map(|a| a.account.clone()).collect())
        })
    }
    fn statement<'a>(
        &'a self,
        session_id: &'a str,
        account_uid: &'a str,
        range: StatementRange,
        _: Option<&'a PsuHeaders>,
    ) -> BoxFuture<'a, Result<ConsentStatement, ConsentError>> {
        Box::pin(async move {
            self.session(session_id)?;
            self.failing()?;
            let mut s = self.0.lock().expect("fake lock");
            s.reads.push(range);
            let a = s
                .accounts
                .iter()
                .find(|a| a.account.uid == account_uid)
                .cloned()
                .ok_or_else(|| ConsentError::new("ACCOUNT_NOT_FOUND"))?;
            let last = a
                .transactions
                .iter()
                .map(|t| t.booking_date)
                .max()
                .unwrap_or(a.opening_balance.date);
            let (from, to) = match range {
                StatementRange::Longest => (
                    a.opening_balance.date.succ_opt().unwrap_or(a.opening_balance.date),
                    last,
                ),
                StatementRange::Days { from, to } => (from, to),
            };
            let before: Decimal = a
                .transactions
                .iter()
                .filter(|t| t.booking_date < from)
                .map(|t| t.amount)
                .sum();
            let lines: Vec<BankTransaction> = a
                .transactions
                .iter()
                .filter(|t| t.booking_date >= from && t.booking_date <= to)
                .cloned()
                .collect();
            let opening = a.opening_balance.amount + before;
            let closing = opening + lines.iter().map(|t| t.amount).sum::<Decimal>();
            let balance = |b| (!a.without_balance).then_some(b);
            Ok(ConsentStatement {
                currency: a.account.currency.clone(),
                opening_balance: balance(BankBalance {
                    date: from.pred_opt().unwrap_or(from),
                    amount: opening,
                }),
                closing_balance: balance(BankBalance {
                    date: to,
                    amount: closing,
                }),
                transactions: lines,
                rows_refused: a.rows_refused,
            })
        })
    }
    fn status<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<SessionStatus, ConsentError>> {
        let s = self.0.lock().expect("fake lock").sessions.get(session_id).copied();
        Box::pin(async move { s.ok_or_else(|| ConsentError::new("UNKNOWN_SESSION")) })
    }
    fn revoke<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<(), ConsentError>> {
        Box::pin(async move {
            let mut s = self.0.lock().expect("fake lock");
            match s.sessions.get_mut(session_id) {
                Some(v) => {
                    *v = SessionStatus::Closed;
                    Ok(())
                }
                None => Err(ConsentError::new("UNKNOWN_SESSION")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A local service answering each request by its path (`None`: 503); hands back the request heads.
    async fn service(
        answer: fn(&str) -> Option<serde_json::Value>,
        requests: usize,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/bank/", l.local_addr().unwrap());
        let h = tokio::spawn(async move {
            let mut heads = vec![];
            for _ in 0..requests {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = Vec::new();
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut b = [0u8; 4096];
                    let n = s.read(&mut b).await.unwrap();
                    buf.extend_from_slice(&b[..n]);
                }
                let head = String::from_utf8_lossy(&buf).to_lowercase();
                let path = head.split(' ').nth(1).unwrap_or_default().to_string();
                let (status, text) = match answer(&path) {
                    Some(v) => ("200 OK", v.to_string()),
                    None => ("503 Service Unavailable", "{}".to_string()),
                };
                let r = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                );
                s.write_all(r.as_bytes()).await.unwrap();
                heads.push(head);
            }
            heads
        });
        (url, h)
    }

    /// An obviously invented IBAN (check digits 00), built at runtime.
    fn iban() -> String {
        format!("DE{}{:018}", "00", 1)
    }

    #[tokio::test]
    async fn the_http_provider_reads_accounts_and_a_statement_and_names_a_failing_service() {
        let (url, h) = service(
            |path| match path {
                "/bank/accounts" => Some(json!({ "accounts": [{ "iban": iban(), "currency": "EUR", "extra": 1 }] })),
                p if p.starts_with("/bank/accounts/de00") => Some(json!({
                    "currency": "EUR",
                    "opening_balance": { "date": "2026-01-15", "amount": "100.00" },
                    "closing_balance": { "date": "2026-01-16", "amount": "80.50" },
                    "transactions": [{ "booking_date": "2026-01-16", "amount": "-19.50", "reference_text": "Gebühr" }],
                })),
                _ => None,
            },
            3,
        )
        .await;
        let var = move |k: &str| match k {
            "DECUMA_BANK_URL" => Some(url.clone()),
            "DECUMA_BANK_API_KEY" => Some("geheim".into()),
            _ => None,
        };
        let p = HttpBank::from_vars(var).unwrap();
        let a = p.accounts().await.unwrap();
        assert_eq!((a[0].iban.as_str(), a[0].name.as_deref()), (iban().as_str(), None));
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        let s = p.statement(&a[0].iban, d("2026-01-16"), d("2026-01-16")).await.unwrap();
        assert_eq!(s.transactions[0].amount, Decimal::new(-1950, 2));
        assert_eq!(s.closing_balance.amount, Decimal::new(8050, 2));
        let e = p.statement("DE99", d("2026-01-16"), d("2026-01-16")).await.unwrap_err();
        assert!(e.contains("503"), "{e}");
        let heads = h.await.unwrap();
        assert!(
            heads.iter().all(|h| h.contains("authorization: bearer geheim")),
            "{heads:?}"
        );
        assert!(heads[1].contains("from=2026-01-16&to=2026-01-16"), "{}", heads[1]);
        assert!(HttpBank::from_vars(|_| None).is_err(), "URL required");
        assert!(HttpBank::from_vars(|_| Some("ftp://x".into())).is_err());
    }
}
