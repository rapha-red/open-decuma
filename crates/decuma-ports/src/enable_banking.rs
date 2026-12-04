//! Enable Banking provider of the consent port (ADR 0058, ADR 0059): account information only,
//! from the documented API (https://enablebanking.com/docs/api/reference/, retrieved 2026-12-02).
//! The operator brings their own application: `DECUMA_BANK_EB_APP_ID` and the path of its private
//! key in `DECUMA_BANK_EB_KEY_FILE` (PEM, PKCS#8 or PKCS#1). Every request carries a JWT RS256
//! signed with that key.
//!
//! Read-only by construction: a request can only be built from [`Call`], whose routes are the
//! account-information endpoints; no payment endpoint exists here. Session ids, the callback code
//! and state, the key and continuation keys never appear in an error: a provider error is reduced
//! to its HTTP status and error code.
//!
//! The mapping (spec "Mapping of the provider record") is generic: every field the reference marks
//! optional may be missing, and nothing branches on a bank.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::{DateTime, NaiveDate, Utc};
use reqwest::Method;
use rust_decimal::Decimal;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::BoxFuture;
use crate::bank::{
    Aspsp, BankBalance, BankConsent, BankInfo, BankTransaction, ConsentAccount, ConsentError, ConsentSession,
    ConsentStatement, PsuHeaders, PsuType, SessionStatus, StatementRange,
};

const API: &str = "https://api.enablebanking.com";
/// Lifetime of a request token; the API accepts at most 24 hours.
const TOKEN_SECONDS: i64 = 3600;
/// A bank that never ends its paging is an error, not a loop.
const MAX_PAGES: usize = 1000;
/// The largest answer read, per request (a page of lines).
const MAX_BODY: usize = 8 << 20;
/// The most lines one statement read takes. A read is one range whose balance is walked over all
/// its lines, so it cannot stop half-way and continue later: beyond this it is an error, logged.
const MAX_LINES: usize = 50_000;
/// The longest name of the other side (ISO 20022 `Max140Text`) and reference text (joined lines) a
/// line may have. A longer one is refused and counted, never cut: a bank line is kept as the bank
/// wrote it (GoBD, Unveränderbarkeit).
const NAME_MAX: usize = 140;
const TEXT_MAX: usize = 1000;

/// The clock of the provider (token times, consent end, today); injected in tests.
pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// An error of this provider's own (no provider answer behind it).
fn fail(code: &str) -> ConsentError {
    ConsentError::new(code)
}

/// A bank as `GET /aspsps` lists it (`ASPSPData`), for the bank picker and the consent length.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AspspData {
    pub name: String,
    pub country: String,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub psu_types: Option<Vec<String>>,
    /// Seconds a consent may last at most.
    #[serde(default)]
    pub maximum_consent_validity: Option<i64>,
    #[serde(default)]
    pub required_psu_headers: Option<Vec<String>>,
    #[serde(default)]
    pub beta: Option<bool>,
}

/// The booked lines of one account, the balances walked from the booked balance (none when the
/// bank gave no `CLBD` or `ITBD`), and the lines refused, counted.
#[derive(Clone, Debug, Default, PartialEq)]
struct Statement {
    transactions: Vec<BankTransaction>,
    opening_balance: Option<BankBalance>,
    closing_balance: Option<BankBalance>,
    /// Booked lines without booking, value and transaction date.
    refused_no_date: usize,
    /// Booked lines in another currency than the account's.
    refused_currency: usize,
    /// Booked lines without amount or credit/debit indicator.
    refused_incomplete: usize,
    /// Booked lines whose name or text is longer than `NAME_MAX`, `TEXT_MAX`.
    refused_too_long: usize,
}

/// The only requests the provider can make: account information. Payment endpoints do not exist
/// here (guarded by a test).
#[derive(Clone, Copy, Debug)]
enum Call<'a> {
    ListAspsps,
    StartAuth,
    CreateSession,
    GetSession(&'a str),
    DeleteSession(&'a str),
    AccountDetails(&'a str),
    Balances(&'a str),
    Transactions(&'a str),
}

impl Call<'_> {
    fn route(&self) -> Result<(Method, String), ConsentError> {
        // An id goes into the path: letters, digits and hyphens only, nothing to escape.
        fn id(s: &str) -> Result<&str, ConsentError> {
            if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                Ok(s)
            } else {
                Err(fail("INVALID_ID"))
            }
        }
        Ok(match *self {
            Call::ListAspsps => (Method::GET, "/aspsps".into()),
            Call::StartAuth => (Method::POST, "/auth".into()),
            Call::CreateSession => (Method::POST, "/sessions".into()),
            Call::GetSession(s) => (Method::GET, format!("/sessions/{}", id(s)?)),
            Call::DeleteSession(s) => (Method::DELETE, format!("/sessions/{}", id(s)?)),
            Call::AccountDetails(a) => (Method::GET, format!("/accounts/{}/details", id(a)?)),
            Call::Balances(a) => (Method::GET, format!("/accounts/{}/balances", id(a)?)),
            Call::Transactions(a) => (Method::GET, format!("/accounts/{}/transactions", id(a)?)),
        })
    }
}

/// The bank list of one country and PSU type, with the day it was read.
type DayList = (NaiveDate, Vec<AspspData>);

/// The Enable Banking provider of one installation.
pub struct EnableBanking {
    base: String,
    app_id: String,
    key: RsaKeyPair,
    http: reqwest::Client,
    clock: Clock,
    /// The bank list per country and PSU type, read once a day.
    aspsps: Mutex<HashMap<(String, String), DayList>>,
}

impl EnableBanking {
    /// From `DECUMA_BANK_EB_APP_ID` and `DECUMA_BANK_EB_KEY_FILE`, with the installation's clock.
    /// The key file's content never appears in an error.
    pub fn from_vars(var: impl Fn(&str) -> Option<String>, clock: Clock) -> Result<Self, String> {
        let app_id = var("DECUMA_BANK_EB_APP_ID")
            .filter(|s| !s.trim().is_empty())
            .ok_or("DECUMA_BANK_EB_APP_ID is required")?;
        let file = var("DECUMA_BANK_EB_KEY_FILE").ok_or("DECUMA_BANK_EB_KEY_FILE is required")?;
        // Readable by the server's user and its group at most, writable by the owner only.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file)
                .map_err(|e| format!("DECUMA_BANK_EB_KEY_FILE {file:?} not readable: {}", e.kind()))?
                .permissions()
                .mode()
                & 0o777;
            if mode & 0o026 != 0 {
                return Err(format!(
                    "DECUMA_BANK_EB_KEY_FILE {file:?} has mode {mode:o}: others can read it, or the group or others can write it; FIX: chmod 600 (or 640 for the server's group)"
                ));
            }
        }
        let pem = std::fs::read_to_string(&file)
            .map_err(|e| format!("DECUMA_BANK_EB_KEY_FILE {file:?} not readable: {}", e.kind()))?;
        let key =
            rsa_key(&pem).ok_or_else(|| format!("DECUMA_BANK_EB_KEY_FILE {file:?} holds no RSA private key (PEM)"))?;
        Ok(Self {
            base: API.into(),
            app_id: app_id.trim().into(),
            key,
            // No redirects: every request goes to the route built here and nowhere else. A proxy
            // from the environment (HTTPS_PROXY) is honoured.
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| "no HTTP client")?,
            clock,
            aspsps: Mutex::default(),
        })
    }

    fn today(&self) -> NaiveDate {
        (self.clock)().date_naive()
    }

    /// The request token: JWT RS256, `kid` the application id, valid for an hour.
    fn token(&self) -> Result<String, ConsentError> {
        let now = (self.clock)().timestamp();
        let part = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
        let input = format!(
            "{}.{}",
            part(json!({ "typ": "JWT", "alg": "RS256", "kid": self.app_id })),
            part(
                json!({ "iss": "enablebanking.com", "aud": "api.enablebanking.com", "iat": now, "exp": now + TOKEN_SECONDS })
            ),
        );
        let mut sig = vec![0; self.key.public_modulus_len()];
        self.key
            .sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), input.as_bytes(), &mut sig)
            .map_err(|_| fail("KEY_CANNOT_SIGN"))?;
        Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(sig)))
    }

    async fn call(
        &self,
        call: Call<'_>,
        query: &[(&str, String)],
        body: Option<Value>,
        headers: &[(String, String)],
    ) -> Result<Value, ConsentError> {
        let (method, path) = call.route()?;
        let mut url = reqwest::Url::parse(&format!("{}{path}", self.base)).map_err(|_| fail("INVALID_API_ADDRESS"))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut r = self
            .http
            .request(method, url)
            .bearer_auth(self.token()?)
            .timeout(Duration::from_secs(90));
        if let Some(b) = body {
            r = r.json(&b);
        }
        for (k, v) in headers {
            r = r.header(k.as_str(), v.as_str());
        }
        // No transport error text: it can name the URL, and the path can hold a session id.
        let unreachable = |e: reqwest::Error| fail(if e.is_timeout() { "TIMEOUT" } else { "UNREACHABLE" });
        let mut r = r.send().await.map_err(unreachable)?;
        let status = r.status();
        let mut bytes = vec![];
        while let Some(c) = r.chunk().await.map_err(unreachable)? {
            if bytes.len() + c.len() > MAX_BODY {
                return Err(fail("ANSWER_TOO_LARGE"));
            }
            bytes.extend_from_slice(&c);
        }
        if !status.is_success() {
            // `ErrorResponse {message, code, error, detail}`: only `error`, and only when it reads
            // like an error code; message and detail can echo request data.
            let code = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| v.get("error")?.as_str().map(String::from))
                .filter(|c| !c.is_empty() && c.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
                .unwrap_or_else(|| "HTTP_ERROR".into());
            return Err(ConsentError {
                rate_limited: status.as_u16() == 429 || code == "ASPSP_RATE_LIMIT_EXCEEDED",
                code,
                http_status: Some(status.as_u16()),
            });
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|_| fail("INVALID_ANSWER"))
    }

    async fn get<T: DeserializeOwned>(
        &self,
        call: Call<'_>,
        query: &[(&str, String)],
        headers: &[(String, String)],
    ) -> Result<T, ConsentError> {
        parse(self.call(call, query, None, headers).await?)
    }

    /// The banks of a country, optionally for one PSU type; read once a day (the bank picker).
    pub async fn aspsps(&self, country: &str, psu_type: Option<PsuType>) -> Result<Vec<AspspData>, ConsentError> {
        let key = (
            country.to_string(),
            psu_type.map(PsuType::as_str).unwrap_or_default().to_string(),
        );
        let today = self.today();
        if let Some((_, list)) = self
            .aspsps
            .lock()
            .expect("aspsp cache")
            .get(&key)
            .filter(|(day, _)| *day == today)
        {
            return Ok(list.clone());
        }
        #[derive(Deserialize)]
        struct List {
            aspsps: Vec<AspspData>,
        }
        let mut q = vec![("country", country.to_string())];
        if let Some(p) = psu_type {
            q.push(("psu_type", p.as_str().to_string()));
        }
        let list = self.get::<List>(Call::ListAspsps, &q, &[]).await?.aspsps;
        self.aspsps
            .lock()
            .expect("aspsp cache")
            .insert(key, (today, list.clone()));
        Ok(list)
    }

    async fn aspsp(&self, name: &str, country: &str) -> Result<AspspData, ConsentError> {
        self.aspsps(country, None)
            .await?
            .into_iter()
            .find(|a| a.name == name)
            .ok_or_else(|| fail("ASPSP_NOT_FOUND"))
    }

    /// An account by its uid in the session (`GET /accounts/{uid}/details`).
    async fn account(&self, uid: &str) -> Result<ConsentAccount, ConsentError> {
        let a: AccountResource = self.get(Call::AccountDetails(uid), &[], &[]).await?;
        consent_account(a, uid).ok_or_else(|| fail("ACCOUNT_WITHOUT_IDENTIFICATION_HASH"))
    }

    /// Every page of the range; a wrong continuation key restarts the range once.
    async fn transactions(
        &self,
        uid: &str,
        query: &[(&str, String)],
        headers: &[(String, String)],
    ) -> Result<Vec<EbTransaction>, ConsentError> {
        #[derive(Deserialize)]
        struct Page {
            #[serde(default)]
            transactions: Vec<EbTransaction>,
            #[serde(default)]
            continuation_key: Option<String>,
        }
        let mut restarted = false;
        'range: loop {
            let (mut got, mut key) = (vec![], None::<String>);
            for _ in 0..MAX_PAGES {
                let mut q = query.to_vec();
                if let Some(k) = &key {
                    q.push(("continuation_key", k.clone()));
                }
                let page: Page = match self.get(Call::Transactions(uid), &q, headers).await {
                    Err(e) if e.code == "WRONG_CONTINUATION_KEY" && !restarted => {
                        restarted = true;
                        continue 'range;
                    }
                    r => r?,
                };
                got.extend(page.transactions);
                if got.len() > MAX_LINES {
                    tracing::warn!(
                        lines = got.len(),
                        "Enable Banking statement read stopped: more lines than one read takes"
                    );
                    return Err(fail("TOO_MANY_LINES"));
                }
                match page.continuation_key.filter(|k| !k.is_empty()) {
                    Some(k) => key = Some(k),
                    None => return Ok(got),
                }
            }
            return Err(fail("TOO_MANY_PAGES"));
        }
    }
}

impl BankConsent for EnableBanking {
    fn provider(&self) -> &str {
        "enable_banking"
    }

    /// `GET /aspsps` (cached for the day), without the fields the picker does not show.
    fn banks<'a>(
        &'a self,
        country: &'a str,
        psu_type: Option<PsuType>,
    ) -> BoxFuture<'a, Result<Vec<BankInfo>, ConsentError>> {
        Box::pin(async move {
            Ok(self
                .aspsps(country, psu_type)
                .await?
                .into_iter()
                .map(|a| BankInfo {
                    name: a.name,
                    country: a.country,
                    logo: a.logo,
                })
                .collect())
        })
    }

    /// The consent lasts as asked, but never longer than the bank allows
    /// (`maximum_consent_validity`); with `transactions_extended_history` the bank may ask once for
    /// the history beyond 90 days.
    fn start<'a>(
        &'a self,
        aspsp: &'a Aspsp,
        psu_type: PsuType,
        redirect_url: &'a str,
        valid_until: DateTime<Utc>,
        state: &'a str,
    ) -> BoxFuture<'a, Result<String, ConsentError>> {
        Box::pin(async move {
            let bank = self.aspsp(&aspsp.name, &aspsp.country).await?;
            let seconds = bank
                .maximum_consent_validity
                .filter(|s| *s > 0)
                .ok_or_else(|| fail("NO_MAXIMUM_CONSENT_VALIDITY"))?;
            let valid_until = valid_until.min((self.clock)() + chrono::Duration::seconds(seconds));
            let body = json!({
                "access": {
                    "valid_until": valid_until.to_rfc3339(),
                    "transactions_extended_history": true,
                },
                "aspsp": { "name": aspsp.name, "country": aspsp.country },
                "state": state,
                "redirect_url": redirect_url,
                "psu_type": psu_type.as_str(),
            });
            #[derive(Deserialize)]
            struct Started {
                url: String,
            }
            let url = parse::<Started>(self.call(Call::StartAuth, &[], Some(body), &[]).await?)?.url;
            // The browser opens it: only a bank page over https.
            match reqwest::Url::parse(&url) {
                Ok(u) if u.scheme() == "https" && u.host().is_some() => Ok(url),
                _ => Err(fail("INVALID_AUTH_URL")),
            }
        })
    }

    /// Accounts without uid or identification hash cannot be read or bound; they are left out.
    fn complete<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<ConsentSession, ConsentError>> {
        Box::pin(async move {
            #[derive(Deserialize)]
            struct Created {
                session_id: String,
                #[serde(default)]
                accounts: Vec<AccountResource>,
                access: Access,
            }
            let c: Created = parse(
                self.call(Call::CreateSession, &[], Some(json!({ "code": code })), &[])
                    .await?,
            )?;
            Ok(ConsentSession {
                session_id: c.session_id,
                accounts: c
                    .accounts
                    .into_iter()
                    .filter_map(|a| {
                        let uid = a.uid.clone()?;
                        consent_account(a, &uid)
                    })
                    .collect(),
                valid_until: c.access.valid_until,
            })
        })
    }

    fn accounts<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<Vec<ConsentAccount>, ConsentError>> {
        Box::pin(async move {
            let s: SessionResponse = self.get(Call::GetSession(session_id), &[], &[]).await?;
            let mut out = vec![];
            for uid in &s.accounts {
                let a: AccountResource = self.get(Call::AccountDetails(uid), &[], &[]).await?;
                out.extend(consent_account(a, uid));
            }
            Ok(out)
        })
    }

    /// `psu`: the headers of the person who started the read (none for an unattended read); sent
    /// only when they cover every header the bank requires, else none (the provider refuses a
    /// partial set). Without a booked balance (`CLBD`, `ITBD`) the statement has no balances; refused
    /// lines are counted in `rows_refused`.
    fn statement<'a>(
        &'a self,
        session_id: &'a str,
        account_uid: &'a str,
        range: StatementRange,
        psu: Option<&'a PsuHeaders>,
    ) -> BoxFuture<'a, Result<ConsentStatement, ConsentError>> {
        Box::pin(async move {
            let headers = match psu {
                Some(given) if !given.0.is_empty() => {
                    let s: SessionResponse = self.get(Call::GetSession(session_id), &[], &[]).await?;
                    let a = s.aspsp.ok_or_else(|| fail("SESSION_WITHOUT_ASPSP"))?;
                    let bank = self.aspsp(&a.name, &a.country).await?;
                    psu_headers(&bank.required_psu_headers.unwrap_or_default(), &given.0)
                }
                _ => vec![],
            };
            let account = self.account(account_uid).await?;
            // Balance first: a line booked between the two reads is then after the balance's day.
            #[derive(Deserialize)]
            struct Balances {
                #[serde(default)]
                balances: Vec<BalanceResource>,
            }
            let b: Balances = self.get(Call::Balances(account_uid), &[], &headers).await?;
            let booked = booked_balance(&b.balances, &account.currency, self.today());
            let query = match range {
                StatementRange::Longest => vec![("strategy", "longest".to_string())],
                StatementRange::Days { from, to } => vec![
                    ("strategy", "default".to_string()),
                    ("date_from", from.to_string()),
                    ("date_to", to.to_string()),
                ],
            };
            let lines = self.transactions(account_uid, &query, &headers).await?;
            let s = statement(
                lines,
                booked,
                range,
                self.today(),
                account.iban.as_deref(),
                &account.currency,
            );
            tracing::info!(
                lines = s.transactions.len(),
                refused_no_date = s.refused_no_date,
                refused_currency = s.refused_currency,
                refused_incomplete = s.refused_incomplete,
                refused_too_long = s.refused_too_long,
                "Enable Banking statement read"
            );
            Ok(ConsentStatement {
                currency: account.currency,
                opening_balance: s.opening_balance,
                closing_balance: s.closing_balance,
                rows_refused: s.refused_no_date + s.refused_currency + s.refused_incomplete + s.refused_too_long,
                transactions: s.transactions,
            })
        })
    }

    /// `AUTHORIZED` active, `EXPIRED` expired, `CLOSED` and `INVALID` closed, `REVOKED` revoked; the
    /// same when the provider refuses the read with `EXPIRED_SESSION`, `CLOSED_SESSION` or
    /// `REVOKED_SESSION`. Any other status (a consent not finished) is an error, so the read that
    /// led here stays transient.
    fn status<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<SessionStatus, ConsentError>> {
        Box::pin(async move {
            let status = match self
                .get::<SessionResponse>(Call::GetSession(session_id), &[], &[])
                .await
            {
                Ok(s) => s.status,
                Err(e) => Some(e.code.trim_end_matches("_SESSION").to_string())
                    .filter(|c| ["EXPIRED", "CLOSED", "REVOKED"].contains(&c.as_str()))
                    .ok_or(e)
                    .map(Some)?,
            };
            match status.as_deref() {
                Some("AUTHORIZED") => Ok(SessionStatus::Active),
                Some("EXPIRED") => Ok(SessionStatus::Expired),
                Some("CLOSED" | "INVALID") => Ok(SessionStatus::Closed),
                Some("REVOKED") => Ok(SessionStatus::Revoked),
                _ => Err(fail("SESSION_NOT_AUTHORIZED")),
            }
        })
    }

    fn revoke<'a>(&'a self, session_id: &'a str) -> BoxFuture<'a, Result<(), ConsentError>> {
        Box::pin(async move {
            self.call(Call::DeleteSession(session_id), &[], None, &[])
                .await
                .map(|_| ())
        })
    }
}

fn parse<T: DeserializeOwned>(v: Value) -> Result<T, ConsentError> {
    serde_json::from_value(v).map_err(|_| fail("INVALID_ANSWER"))
}

/// The private key from PEM: PKCS#8 (`PRIVATE KEY`) or PKCS#1 (`RSA PRIVATE KEY`).
fn rsa_key(pem: &str) -> Option<RsaKeyPair> {
    let begin = pem.find("-----BEGIN ")?;
    let rest = &pem[begin..];
    let header_end = rest.find('\n')?;
    let header = &rest[..header_end];
    let body = &rest[header_end..rest.find("-----END ")?];
    let der = STANDARD
        .decode(body.chars().filter(|c| !c.is_whitespace()).collect::<String>())
        .ok()?;
    if header.contains("RSA PRIVATE KEY") {
        RsaKeyPair::from_der(&der).ok()
    } else {
        RsaKeyPair::from_pkcs8(&der).ok()
    }
}

/// All the headers the bank requires, from what the user's request gave, or none.
fn psu_headers(required: &[String], given: &[(String, String)]) -> Vec<(String, String)> {
    let find = |name: &str| {
        given
            .iter()
            .find(|(k, v)| k.eq_ignore_ascii_case(name) && !v.is_empty())
            .map(|(_, v)| (name.to_string(), v.clone()))
    };
    required
        .iter()
        .map(|r| find(r))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

// ------------------------------------------------------------------- provider records

#[derive(Deserialize)]
struct Access {
    valid_until: DateTime<Utc>,
}

#[derive(Deserialize)]
struct AspspRef {
    name: String,
    country: String,
}

#[derive(Deserialize)]
struct SessionResponse {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    accounts: Vec<String>,
    #[serde(default)]
    aspsp: Option<AspspRef>,
}

#[derive(Default, Deserialize)]
struct AccountId {
    #[serde(default)]
    iban: Option<String>,
}

#[derive(Deserialize)]
struct AccountResource {
    #[serde(default)]
    uid: Option<String>,
    #[serde(default)]
    identification_hash: Option<String>,
    #[serde(default)]
    account_id: Option<AccountId>,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    product: Option<String>,
    #[serde(default)]
    cash_account_type: Option<String>,
}

/// The account with the uid it has in this session; none without an identification hash (it could
/// never be bound).
fn consent_account(a: AccountResource, uid: &str) -> Option<ConsentAccount> {
    Some(ConsentAccount {
        identification_hash: a.identification_hash.filter(|h| !h.is_empty())?,
        uid: uid.to_string(),
        iban: a.account_id.unwrap_or_default().iban.map(|i| normalise_iban(&i)),
        currency: a.currency.unwrap_or_default(),
        name: a.name.or(a.product),
        cash_account_type: a.cash_account_type,
    })
}

#[derive(Clone, Deserialize)]
struct AmountType {
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    amount: Option<String>,
}

#[derive(Deserialize)]
struct BalanceResource {
    #[serde(default)]
    balance_amount: Option<AmountType>,
    #[serde(default)]
    balance_type: Option<String>,
    #[serde(default)]
    reference_date: Option<NaiveDate>,
}

#[derive(Default, Deserialize)]
struct Party {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Default, Deserialize)]
struct EbTransaction {
    #[serde(default)]
    entry_reference: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    credit_debit_indicator: Option<String>,
    #[serde(default)]
    transaction_amount: Option<AmountType>,
    #[serde(default)]
    booking_date: Option<NaiveDate>,
    #[serde(default)]
    value_date: Option<NaiveDate>,
    #[serde(default)]
    transaction_date: Option<NaiveDate>,
    #[serde(default)]
    debtor: Option<Party>,
    #[serde(default)]
    debtor_account: Option<AccountId>,
    #[serde(default)]
    creditor: Option<Party>,
    #[serde(default)]
    creditor_account: Option<AccountId>,
    #[serde(default)]
    remittance_information: Option<Vec<String>>,
    #[serde(default)]
    reference_number: Option<String>,
    // `transaction_id` is not read: it "may change if the list of transactions is retrieved again".
}

// ------------------------------------------------------------------- mapping (pure)

/// What one provider line becomes.
#[derive(Debug, PartialEq)]
enum Line {
    Booked(BankTransaction),
    /// Not `BOOK`: pending lines change, they are skipped.
    NotBooked,
    NoDate,
    OtherCurrency,
    Incomplete,
    /// A name or text longer than `NAME_MAX`, `TEXT_MAX`.
    TooLong,
}

fn normalise_iban(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase()
}

fn amount(a: &AmountType) -> Option<Decimal> {
    a.amount.as_deref()?.trim().parse::<Decimal>().ok()
}

/// The end-to-end reference of a SEPA structured purpose (`EREF+...`), up to the next blank or tag.
fn eref(text: &str) -> Option<String> {
    let start = text.find("EREF+")? + 5;
    let value: String = text[start..]
        .split(|c: char| c.is_whitespace())
        .next()
        .unwrap_or_default()
        .to_string();
    (!value.is_empty() && value != "NOTPROVIDED").then_some(value)
}

fn map_line(t: &EbTransaction, own_iban: Option<&str>, currency: &str) -> Line {
    if t.status.as_deref() != Some("BOOK") {
        return Line::NotBooked;
    }
    let Some(booking_date) = t.booking_date.or(t.value_date).or(t.transaction_date) else {
        return Line::NoDate;
    };
    let credit = match t.credit_debit_indicator.as_deref() {
        Some("CRDT") => true,
        Some("DBIT") => false,
        _ => return Line::Incomplete,
    };
    let Some(money) = &t.transaction_amount else {
        return Line::Incomplete;
    };
    match money.currency.as_deref() {
        Some(c) if c == currency => {}
        Some(_) => return Line::OtherCurrency,
        None => return Line::Incomplete,
    }
    let Some(abs) = amount(money).map(|a| a.abs()) else {
        return Line::Incomplete;
    };
    let (party, account) = if credit {
        (&t.debtor, &t.debtor_account)
    } else {
        (&t.creditor, &t.creditor_account)
    };
    let own = own_iban.map(normalise_iban);
    let iban = account
        .as_ref()
        .and_then(|a| a.iban.as_deref())
        .map(normalise_iban)
        .filter(|i| !i.is_empty() && Some(i) != own.as_ref());
    let mut text = t.remittance_information.clone().unwrap_or_default().join("\n");
    if let Some(r) = t
        .reference_number
        .as_deref()
        .filter(|r| !r.is_empty() && !text.contains(r))
    {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(r);
    }
    let name = party.as_ref().and_then(|p| p.name.clone()).filter(|n| !n.is_empty());
    if name.as_ref().is_some_and(|n| n.chars().count() > NAME_MAX) || text.chars().count() > TEXT_MAX {
        return Line::TooLong;
    }
    Line::Booked(BankTransaction {
        booking_date,
        value_date: t.value_date,
        amount: if credit { abs } else { -abs },
        name,
        iban,
        end_to_end_reference: eref(&text),
        reference_text: (!text.is_empty()).then_some(text),
        bank_reference: t.entry_reference.clone().filter(|r| !r.is_empty()),
        return_reason: None,
    })
}

/// The booked balance: `CLBD`, else `ITBD`, in the account's currency; never a balance with pending
/// or available amounts (`XPCD`, `CLAV`, `ITAV`, ...). The day defaults to today.
fn booked_balance(balances: &[BalanceResource], currency: &str, today: NaiveDate) -> Option<(NaiveDate, Decimal)> {
    ["CLBD", "ITBD"].iter().find_map(|kind| {
        balances.iter().find_map(|b| {
            let m = b.balance_amount.as_ref()?;
            if b.balance_type.as_deref() != Some(*kind) || m.currency.as_deref() != Some(currency) {
                return None;
            }
            // A closing balance is the end of an earlier day: without its date it cannot be placed.
            // An interim balance without a date is the balance now.
            let day = match *kind {
                "CLBD" => b.reference_date?,
                _ => b.reference_date.unwrap_or(today),
            };
            amount(m).map(|a| (day, a))
        })
    })
}

/// Maps the lines and walks the booked balance to the range: the closing balance on the range's
/// last day is the booked balance plus the lines booked after its day; the opening balance on the
/// day before the first is the closing balance minus every line of the range. A balance dated
/// outside the range (from the day before its first day to its last day) cannot be walked with the
/// lines read, so there is no balance.
fn statement(
    lines: Vec<EbTransaction>,
    booked: Option<(NaiveDate, Decimal)>,
    range: StatementRange,
    today: NaiveDate,
    own_iban: Option<&str>,
    currency: &str,
) -> Statement {
    let mut s = Statement::default();
    for t in &lines {
        match map_line(t, own_iban, currency) {
            Line::Booked(b) => s.transactions.push(b),
            Line::NotBooked => {}
            Line::NoDate => s.refused_no_date += 1,
            Line::OtherCurrency => s.refused_currency += 1,
            Line::Incomplete => s.refused_incomplete += 1,
            Line::TooLong => s.refused_too_long += 1,
        }
    }
    let (from, to) = match range {
        StatementRange::Longest => (
            s.transactions.iter().map(|t| t.booking_date).min().unwrap_or(today),
            today,
        ),
        StatementRange::Days { from, to } => (from, to),
    };
    s.transactions.retain(|t| (from..=to).contains(&t.booking_date));
    s.transactions.sort_by_key(|t| t.booking_date);
    let before_first = from.pred_opt().unwrap_or(from);
    if let Some((day, amount)) = booked.filter(|(day, _)| (before_first..=to).contains(day)) {
        let after: Decimal = s
            .transactions
            .iter()
            .filter(|t| t.booking_date > day)
            .map(|t| t.amount)
            .sum();
        let all: Decimal = s.transactions.iter().map(|t| t.amount).sum();
        let closing = amount + after;
        s.closing_balance = Some(BankBalance {
            date: to,
            amount: closing,
        });
        s.opening_balance = Some(BankBalance {
            date: before_first,
            amount: closing - all,
        });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::encoding::AsDer;
    use aws_lc_rs::rsa::{KeyPair, KeySize};
    use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Synthetic recorded answers (tests/fixtures/bank/enable-banking/records.json).
    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../../tests/fixtures/bank/enable-banking/records.json")).unwrap()
    }

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn dec(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    /// The fake account's IBAN (check digits 00), built at runtime.
    fn own() -> String {
        format!("DE00{}{:015}", "100", 1)
    }

    fn giro() -> ConsentAccount {
        ConsentAccount {
            uid: "acc-1".into(),
            identification_hash: "hash-giro".into(),
            iban: Some(own()),
            currency: "EUR".into(),
            name: None,
            cash_account_type: Some("CACC".into()),
        }
    }

    /// Every fixture line by its entry reference (the last one has none: key "").
    fn lines() -> HashMap<String, Line> {
        let f = fixture();
        let list: Vec<EbTransaction> = serde_json::from_value(f["transactions"]["transactions"].clone()).unwrap();
        list.iter()
            .map(|t| {
                (
                    t.entry_reference.clone().unwrap_or_default(),
                    map_line(t, Some(&own()), "EUR"),
                )
            })
            .collect()
    }

    fn booked(r: &str) -> BankTransaction {
        match lines().remove(r).unwrap() {
            Line::Booked(b) => b,
            other => panic!("{r}: {other:?}"),
        }
    }

    // Spec "Mapping of the provider record", one case per rule.

    #[test]
    fn only_booked_lines_are_read() {
        assert_eq!(lines()["pending"], Line::NotBooked);
    }

    #[test]
    fn booking_date_falls_back_to_value_date_then_transaction_date_and_none_is_refused() {
        assert_eq!(booked("credit").booking_date, d("2026-11-20"));
        assert_eq!(booked("credit").value_date, Some(d("2026-11-21")));
        assert_eq!(booked("value-date-only").booking_date, d("2026-11-27"));
        assert_eq!(booked("transaction-date-only").booking_date, d("2026-11-28"));
        assert_eq!(booked("transaction-date-only").value_date, None);
        assert_eq!(lines()["no-date"], Line::NoDate);
    }

    #[test]
    fn amount_is_the_decimal_string_signed_by_the_credit_debit_indicator() {
        assert_eq!(booked("credit").amount, dec("1000.10"));
        assert_eq!(booked("debit").amount, dec("-200.00"));
    }

    #[test]
    fn a_line_in_another_currency_is_refused() {
        assert_eq!(lines()["usd"], Line::OtherCurrency);
    }

    #[test]
    fn the_other_side_is_the_debtor_of_a_credit_and_the_creditor_of_a_debit() {
        let c = booked("credit");
        assert_eq!(c.name.as_deref(), Some("Muster Kunde GmbH"));
        assert_eq!(c.iban, Some(format!("DE00{}{:015}", "200", 1)));
        let b = booked("debit");
        assert_eq!(b.name.as_deref(), Some("Muster Lieferant AG"));
        assert_eq!(b.iban, Some(format!("DE00{}{:015}", "300", 1)));
    }

    #[test]
    fn the_own_iban_is_not_the_other_side() {
        let t = booked("own-iban");
        assert_eq!((t.name.as_deref(), t.iban), (Some("Umbuchung"), None));
    }

    #[test]
    fn reference_text_joins_the_remittance_lines_and_adds_a_reference_number_not_yet_in_it() {
        assert_eq!(
            booked("credit").reference_text.as_deref(),
            Some("EREF+RE-2026-1 SVWZ+Rechnung\nRE-2026-1\nRF00 1")
        );
        // "Miete" is in the text already.
        assert_eq!(booked("debit").reference_text.as_deref(), Some("Miete November"));
    }

    #[test]
    fn entry_reference_is_the_bank_reference_and_the_transaction_id_is_never_used() {
        let t = booked("credit");
        assert_eq!(t.bank_reference.as_deref(), Some("credit"));
        assert!(!format!("{t:?}").contains("tid-changes"));
    }

    #[test]
    fn the_end_to_end_reference_is_read_from_an_eref_tag() {
        assert_eq!(booked("credit").end_to_end_reference.as_deref(), Some("RE-2026-1"));
        assert_eq!(booked("debit").end_to_end_reference, None);
        assert_eq!(eref("EREF+NOTPROVIDED"), None);
    }

    #[test]
    fn a_line_with_only_the_required_fields_is_read() {
        let t = booked("");
        assert_eq!(
            t,
            BankTransaction {
                booking_date: d("2026-11-30"),
                amount: dec("100.00"),
                ..Default::default()
            }
        );
    }

    #[test]
    fn the_booked_balance_is_clbd_else_itbd_never_one_with_pending_amounts() {
        let all: Vec<BalanceResource> = serde_json::from_value(fixture()["balances"]["balances"].clone()).unwrap();
        assert_eq!(
            booked_balance(&all, "EUR", d("2026-12-02")),
            Some((d("2026-12-01"), dec("8000.00")))
        );
        let no_clbd: Vec<BalanceResource> = serde_json::from_value(
            fixture()["balances"]["balances"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|b| b["balance_type"] != "CLBD")
                .cloned()
                .collect(),
        )
        .unwrap();
        assert_eq!(
            booked_balance(&no_clbd, "EUR", d("2026-12-02")),
            Some((d("2026-12-02"), dec("7000.00")))
        );
        let pending_only: Vec<BalanceResource> = serde_json::from_value(
            fixture()["balances"]["balances"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|b| !matches!(b["balance_type"].as_str(), Some("CLBD" | "ITBD")))
                .cloned()
                .collect(),
        )
        .unwrap();
        assert_eq!(booked_balance(&pending_only, "EUR", d("2026-12-02")), None);
    }

    #[test]
    fn balances_are_walked_from_the_booked_balance_to_the_range() {
        let t = |day: &str, a: &str| EbTransaction {
            status: Some("BOOK".into()),
            credit_debit_indicator: Some("CRDT".into()),
            transaction_amount: Some(AmountType {
                currency: Some("EUR".into()),
                amount: Some(a.into()),
            }),
            booking_date: Some(d(day)),
            ..Default::default()
        };
        let lines = || {
            vec![
                t("2026-11-30", "100.00"),
                t("2026-12-02", "10.00"),
                t("2026-11-10", "5.00"),
            ]
        };
        let range = StatementRange::Days {
            from: d("2026-11-25"),
            to: d("2026-12-02"),
        };
        // 8000 booked at the end of 1 Dec; 10 booked on 2 Dec; the line of 10 Nov is outside.
        let s = statement(
            lines(),
            Some((d("2026-12-01"), dec("8000.00"))),
            range,
            d("2026-12-02"),
            Some(&own()),
            "EUR",
        );
        assert_eq!(s.transactions.len(), 2);
        assert_eq!(
            s.closing_balance,
            Some(BankBalance {
                date: d("2026-12-02"),
                amount: dec("8010.00")
            })
        );
        assert_eq!(
            s.opening_balance,
            Some(BankBalance {
                date: d("2026-11-24"),
                amount: dec("7900.00")
            })
        );
        // The first sync starts at the earliest line.
        let s = statement(
            lines(),
            Some((d("2026-12-02"), dec("8010.00"))),
            StatementRange::Longest,
            d("2026-12-02"),
            Some(&own()),
            "EUR",
        );
        assert_eq!(
            s.opening_balance,
            Some(BankBalance {
                date: d("2026-11-09"),
                amount: dec("7895.00")
            })
        );
        // No booked balance, or one after the range: no balance.
        assert_eq!(
            statement(lines(), None, range, d("2026-12-02"), Some(&own()), "EUR").closing_balance,
            None
        );
        let early = StatementRange::Days {
            from: d("2026-11-01"),
            to: d("2026-11-30"),
        };
        let s = statement(
            lines(),
            Some((d("2026-12-01"), dec("1.00"))),
            early,
            d("2026-12-02"),
            Some(&own()),
            "EUR",
        );
        assert_eq!((s.opening_balance, s.closing_balance), (None, None));
        // One before the range: the lines between it and the range were not read.
        let s = statement(
            lines(),
            Some((d("2026-11-01"), dec("1.00"))),
            range,
            d("2026-12-02"),
            Some(&own()),
            "EUR",
        );
        assert_eq!((s.opening_balance, s.closing_balance), (None, None));
    }

    #[test]
    fn psu_headers_are_all_the_bank_requires_or_none() {
        let req = vec!["Psu-Ip-Address".to_string(), "Psu-User-Agent".to_string()];
        let mut given = vec![("psu-ip-address".to_string(), "192.0.2.1".to_string())];
        assert!(psu_headers(&req, &given).is_empty(), "partial set: none");
        given.push(("PSU-USER-AGENT".into(), "Browser".into()));
        given.push(("Psu-Referer".into(), "x".into()));
        assert_eq!(psu_headers(&req, &given).len(), 2);
        assert!(psu_headers(&[], &given).is_empty());
    }

    // Read-only guard (ADR 0059): no request path outside the account-information endpoints.
    #[test]
    fn no_request_outside_the_account_information_endpoints_can_be_built() {
        fn every(c: Call<'_>) -> Call<'_> {
            // A new variant fails to compile here until it is added to the list below.
            match c {
                Call::ListAspsps
                | Call::StartAuth
                | Call::CreateSession
                | Call::GetSession(_)
                | Call::DeleteSession(_)
                | Call::AccountDetails(_)
                | Call::Balances(_)
                | Call::Transactions(_) => c,
            }
        }
        let all = [
            Call::ListAspsps,
            Call::StartAuth,
            Call::CreateSession,
            Call::GetSession("s"),
            Call::DeleteSession("s"),
            Call::AccountDetails("a"),
            Call::Balances("a"),
            Call::Transactions("a"),
        ];
        assert_eq!(all.len(), 8);
        for c in all.map(every) {
            let (method, path) = c.route().unwrap();
            assert!(!path.to_lowercase().contains("payment"), "{path}");
            let allowed = match method {
                Method::GET => {
                    path == "/aspsps"
                        || path.starts_with("/sessions/")
                        || ["/details", "/balances", "/transactions"]
                            .iter()
                            .any(|e| path.starts_with("/accounts/") && path.ends_with(e))
                }
                Method::POST => path == "/auth" || path == "/sessions",
                Method::DELETE => path.starts_with("/sessions/"),
                _ => false,
            };
            assert!(allowed, "{method} {path}");
        }
        // An id cannot steer the path elsewhere.
        assert!(Call::Balances("../payments").route().is_err());
        assert!(Call::GetSession("a/../../payments").route().is_err());
    }

    // ---------------------------------------------------------------- with a local service

    struct Seen {
        method: String,
        target: String,
        head: String,
        body: String,
    }

    /// A local service answering each request by `answer(method, target)` (status, body); hands
    /// back every request it saw.
    async fn service(
        answer: impl Fn(&str, &str) -> (u16, Value) + Send + Sync + 'static,
    ) -> (String, Arc<Mutex<Vec<Seen>>>, tokio::task::JoinHandle<()>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(vec![]));
        let log = seen.clone();
        let h = tokio::spawn(async move {
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let mut buf = Vec::new();
                let end = loop {
                    let mut b = [0u8; 8192];
                    let n = s.read(&mut b).await.unwrap();
                    buf.extend_from_slice(&b[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                while buf.len() < end + len {
                    let mut b = [0u8; 8192];
                    let n = s.read(&mut b).await.unwrap();
                    buf.extend_from_slice(&b[..n]);
                }
                let mut first = head.split(' ');
                let (method, target) = (first.next().unwrap().to_string(), first.next().unwrap().to_string());
                let (status, v) = answer(&method, &target);
                let text = v.to_string();
                let r = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                );
                s.write_all(r.as_bytes()).await.unwrap();
                log.lock().unwrap().push(Seen {
                    method,
                    target,
                    body: String::from_utf8_lossy(&buf[end..end + len]).to_string(),
                    head,
                });
            }
        });
        (url, seen, h)
    }

    /// A provider with a fresh key (generated, never stored in the repository) and a fixed clock.
    fn provider(url: &str) -> (EnableBanking, KeyPair) {
        let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let file = key_file(&key, 0o600);
        let p = from_file(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let p = EnableBanking { base: url.into(), ..p };
        (p, key)
    }

    /// The key as a PEM file with this mode (Unix), in the temporary directory.
    fn key_file(key: &KeyPair, mode: u32) -> std::path::PathBuf {
        let der = AsDer::<aws_lc_rs::encoding::Pkcs8V1Der>::as_der(key).unwrap();
        let pem = format!(
            "-----BEGIN {k}-----\n{}\n-----END {k}-----\n",
            STANDARD.encode(der.as_ref()),
            k = "PRIVATE KEY"
        );
        let file = std::env::temp_dir().join(format!("eb-test-{}-{}.txt", std::process::id(), rand_suffix()));
        std::fs::write(&file, pem).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = mode;
        file
    }

    fn from_file(file: &std::path::Path) -> Result<EnableBanking, String> {
        EnableBanking::from_vars(
            |k| match k {
                "DECUMA_BANK_EB_APP_ID" => Some("app-1".into()),
                "DECUMA_BANK_EB_KEY_FILE" => Some(file.display().to_string()),
                _ => None,
            },
            clock(),
        )
    }

    fn clock() -> Clock {
        Arc::new(|| "2026-12-02T10:00:00Z".parse().unwrap())
    }

    fn rand_suffix() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        N.fetch_add(1, Ordering::Relaxed)
    }

    #[tokio::test]
    async fn requests_are_signed_with_the_application_key() {
        let (url, seen, h) = service(|_, _| (200, fixture()["aspsps"].clone())).await;
        let (p, key) = provider(&url);
        p.aspsps("DE", None).await.unwrap();
        let head = seen.lock().unwrap()[0].head.clone();
        h.abort();
        let token = head
            .lines()
            .find_map(|l| l.strip_prefix("authorization: Bearer "))
            .unwrap_or_else(|| panic!("no bearer token: {head}"));
        let parts: Vec<&str> = token.split('.').collect();
        let json = |s: &str| serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(s).unwrap()).unwrap();
        assert_eq!(json(parts[0]), json!({ "typ": "JWT", "alg": "RS256", "kid": "app-1" }));
        let c = json(parts[1]);
        assert_eq!(
            (c["iss"].as_str(), c["aud"].as_str()),
            (Some("enablebanking.com"), Some("api.enablebanking.com"))
        );
        let iat = "2026-12-02T10:00:00Z".parse::<DateTime<Utc>>().unwrap().timestamp();
        assert_eq!(c["iat"], iat);
        assert!(c["exp"].as_i64().unwrap() - iat <= 24 * 3600);
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref())
            .verify(
                format!("{}.{}", parts[0], parts[1]).as_bytes(),
                &URL_SAFE_NO_PAD.decode(parts[2]).unwrap(),
            )
            .expect("signature verifies");
        assert!(EnableBanking::from_vars(|_| None, clock()).is_err());
    }

    fn musterbank() -> Aspsp {
        Aspsp {
            name: "Musterbank".into(),
            country: "DE".into(),
        }
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[tokio::test]
    async fn start_asks_for_the_consent_asked_never_longer_than_the_bank_allows_with_extended_history() {
        let (url, seen, h) = service(|m, t| match (m, t) {
            ("GET", t) if t.starts_with("/aspsps?country=DE") => (200, fixture()["aspsps"].clone()),
            ("POST", "/auth") => (
                200,
                json!({ "url": "https://bank.example.com/consent", "authorization_id": "a-1", "psu_id_hash": "h" }),
            ),
            _ => (404, json!({})),
        })
        .await;
        let (p, _) = provider(&url);
        let cb = "https://decuma.example.com/cb";
        let u = p
            .start(&musterbank(), PsuType::Business, cb, at("2027-12-02T10:00:00Z"), "st-1")
            .await
            .unwrap();
        assert_eq!(u, "https://bank.example.com/consent");
        p.start(&musterbank(), PsuType::Business, cb, at("2027-01-01T00:00:00Z"), "st-2")
            .await
            .unwrap();
        // The bank list is read once a day.
        p.aspsps("DE", None).await.unwrap();
        let seen = seen.lock().unwrap();
        h.abort();
        assert_eq!(seen.len(), 3);
        let body: Value = serde_json::from_str(&seen[1].body).unwrap();
        // A year asked, 15552000 s (180 days) allowed by the bank.
        assert_eq!(
            body["access"],
            json!({ "valid_until": "2027-05-31T10:00:00+00:00", "transactions_extended_history": true })
        );
        assert_eq!(body["aspsp"], json!({ "name": "Musterbank", "country": "DE" }));
        assert_eq!(
            (body["state"].as_str(), body["psu_type"].as_str()),
            (Some("st-1"), Some("business"))
        );
        let shorter: Value = serde_json::from_str(&seen[2].body).unwrap();
        assert_eq!(shorter["access"]["valid_until"], "2027-01-01T00:00:00+00:00");
    }

    #[tokio::test]
    async fn complete_status_and_revoke_follow_the_session() {
        let status = Arc::new(Mutex::new("AUTHORIZED"));
        let st = status.clone();
        let (url, seen, h) = service(move |m, t| match (m, t) {
            ("POST", "/sessions") => (200, fixture()["session"].clone()),
            ("GET", "/sessions/sess-1") => match *st.lock().unwrap() {
                code if code.contains('_') && code != "PENDING_AUTHORIZATION" => (400, json!({ "message": "x", "error": code })),
                status => (200, json!({ "status": status, "accounts": ["acc-1"], "aspsp": { "name": "Musterbank", "country": "DE" } })),
            },
            ("GET", "/accounts/acc-1/details") => (200, fixture()["session"]["accounts"][0].clone()),
            ("DELETE", "/sessions/sess-1") => (200, json!({})),
            _ => (404, json!({})),
        })
        .await;
        let (p, _) = provider(&url);
        let s = p.complete("code-1").await.unwrap();
        assert_eq!((s.session_id.as_str(), s.accounts.len()), ("sess-1", 5));
        assert_eq!(s.valid_until, at("2027-05-31T00:00:00Z"));
        let giro = ConsentAccount {
            name: Some("Geschäftskonto".into()),
            ..giro()
        };
        assert_eq!(s.accounts[0], giro);
        assert_eq!(p.accounts("sess-1").await.unwrap(), vec![giro]);
        for (provider_status, state) in [
            ("AUTHORIZED", Some(SessionStatus::Active)),
            ("EXPIRED", Some(SessionStatus::Expired)),
            ("CLOSED", Some(SessionStatus::Closed)),
            ("INVALID", Some(SessionStatus::Closed)),
            ("REVOKED", Some(SessionStatus::Revoked)),
            ("PENDING_AUTHORIZATION", None),
            // The provider refusing the read names the end of the session.
            ("EXPIRED_SESSION", Some(SessionStatus::Expired)),
            ("CLOSED_SESSION", Some(SessionStatus::Closed)),
            ("REVOKED_SESSION", Some(SessionStatus::Revoked)),
            ("ASPSP_ERROR", None),
        ] {
            *status.lock().unwrap() = provider_status;
            assert_eq!(p.status("sess-1").await.ok(), state, "{provider_status}");
        }
        p.revoke("sess-1").await.unwrap();
        let seen = seen.lock().unwrap();
        h.abort();
        assert_eq!(
            serde_json::from_str::<Value>(&seen[0].body).unwrap(),
            json!({ "code": "code-1" })
        );
        assert_eq!(seen.last().unwrap().method, "DELETE");
    }

    /// Answers the account details and balances of `acc-1` from the fixture.
    fn with_account(target: &str) -> Option<(u16, Value)> {
        match target {
            "/accounts/acc-1/details" => Some((200, fixture()["session"]["accounts"][0].clone())),
            "/accounts/acc-1/balances" => Some((200, fixture()["balances"].clone())),
            _ => None,
        }
    }

    #[tokio::test]
    async fn statement_pages_until_the_key_is_null_and_restarts_once_on_a_wrong_key() {
        let calls = Arc::new(Mutex::new(0));
        let n = calls.clone();
        let (url, seen, h) = service(move |_, t| {
            if let Some(a) = with_account(t) {
                return a;
            }
            let mut n = n.lock().unwrap();
            *n += 1;
            let page = |key: Value| {
                let mut p = fixture()["transactions"].clone();
                p["continuation_key"] = key;
                p
            };
            match *n {
                // Page 1, then a wrong key: the range starts again; page 1, page 2, end.
                // From 10 on every page is refused.
                1 | 3 => (200, page(json!("k-2"))),
                2 | 10.. => (
                    400,
                    json!({ "message": "key k-2 of session sess-1", "error": "WRONG_CONTINUATION_KEY", "code": 400 }),
                ),
                _ => (200, page(Value::Null)),
            }
        })
        .await;
        let (p, _) = provider(&url);
        let s = p
            .statement("sess-1", "acc-1", StatementRange::Longest, None)
            .await
            .unwrap();
        // Two pages of the fixture, 6 booked lines each.
        assert_eq!((s.currency.as_str(), s.transactions.len()), ("EUR", 12));
        assert_eq!(s.closing_balance.unwrap().date, d("2026-12-02"));
        // Per page one line without date and one in USD.
        assert_eq!(s.rows_refused, 4);
        {
            let seen = seen.lock().unwrap();
            let tx: Vec<&str> = seen
                .iter()
                .map(|s| s.target.as_str())
                .filter(|t| t.contains("/transactions"))
                .collect();
            assert_eq!(
                tx,
                [
                    "/accounts/acc-1/transactions?strategy=longest",
                    "/accounts/acc-1/transactions?strategy=longest&continuation_key=k-2",
                    "/accounts/acc-1/transactions?strategy=longest",
                    "/accounts/acc-1/transactions?strategy=longest&continuation_key=k-2",
                ]
            );
            assert!(
                seen.iter().all(|s| !s.head.to_lowercase().contains("psu-")),
                "unattended: no PSU headers"
            );
        }
        *calls.lock().unwrap() = 9;
        // A second wrong key in the same read is an error, reduced to status and code.
        let e = p
            .statement("sess-1", "acc-1", StatementRange::Longest, None)
            .await
            .unwrap_err();
        assert_eq!(
            (e.code.as_str(), e.http_status, e.rate_limited),
            ("WRONG_CONTINUATION_KEY", Some(400), false)
        );
        h.abort();
    }

    #[tokio::test]
    async fn a_later_sync_reads_its_days_and_a_user_triggered_one_sends_the_psu_headers() {
        let (url, seen, h) = service(|_, t| match t {
            "/sessions/sess-1" => (200, json!({ "status": "AUTHORIZED", "accounts": ["acc-1"], "aspsp": { "name": "Musterbank", "country": "DE" } })),
            t if t.starts_with("/aspsps") => (200, fixture()["aspsps"].clone()),
            t => with_account(t).unwrap_or_else(|| (200, fixture()["transactions"].clone())),
        })
        .await;
        let (p, _) = provider(&url);
        let range = StatementRange::Days {
            from: d("2026-11-25"),
            to: d("2026-12-02"),
        };
        let psu = PsuHeaders(vec![
            ("Psu-Ip-Address".to_string(), "192.0.2.1".to_string()),
            ("Psu-User-Agent".to_string(), "Browser".to_string()),
        ]);
        let s = p.statement("sess-1", "acc-1", range, Some(&psu)).await.unwrap();
        assert!(s.transactions.iter().all(|t| t.booking_date >= d("2026-11-25")));
        let seen = seen.lock().unwrap();
        h.abort();
        let tx = seen.iter().find(|s| s.target.contains("/transactions")).unwrap();
        assert_eq!(
            tx.target,
            "/accounts/acc-1/transactions?strategy=default&date_from=2026-11-25&date_to=2026-12-02"
        );
        assert!(
            tx.head.contains("psu-ip-address: 192.0.2.1") && tx.head.contains("psu-user-agent: Browser"),
            "{}",
            tx.head
        );
    }

    #[tokio::test]
    async fn an_error_names_status_and_code_but_never_a_secret() {
        let (url, _, h) = service(|_, _| {
            (429, json!({ "message": "session sess-1 code code-1 state st-1", "error": "ASPSP_RATE_LIMIT_EXCEEDED", "detail": { "session": "sess-1" } }))
        })
        .await;
        let (p, _) = provider(&url);
        let e = p.status("sess-1").await.unwrap_err();
        assert!(e.rate_limited);
        let e2 = p.complete("code-1").await.unwrap_err();
        h.abort();
        for e in [e, e2] {
            let text = format!("{e} {e:?}");
            assert_eq!(text.matches("ASPSP_RATE_LIMIT_EXCEEDED").count(), 2, "{text}");
            for secret in ["sess-1", "code-1", "st-1", "app-1"] {
                assert!(!text.contains(secret), "{text}");
            }
        }
        // Unreachable: the URL with the session id is not in the error.
        let (p, _) = provider("http://127.0.0.1:9");
        let e = p.status("sess-1").await.unwrap_err();
        assert_eq!(e, ConsentError::new("UNREACHABLE"));
    }

    /// A CLBD without reference_date is the balance at the end of an earlier day, not today; walked
    /// as today, the lines of today would be missing from the closing balance (review of eb39).
    #[test]
    fn a_clbd_without_reference_date_is_not_walked_as_today() {
        let b: Vec<BalanceResource> = serde_json::from_value(json!([
            { "balance_type": "CLBD", "balance_amount": { "currency": "EUR", "amount": "8000.00" } }
        ]))
        .unwrap();
        let t = |day: &str, a: &str| EbTransaction {
            status: Some("BOOK".into()),
            credit_debit_indicator: Some("CRDT".into()),
            transaction_amount: Some(AmountType {
                currency: Some("EUR".into()),
                amount: Some(a.into()),
            }),
            booking_date: Some(d(day)),
            ..Default::default()
        };
        let range = StatementRange::Days {
            from: d("2026-11-25"),
            to: d("2026-12-02"),
        };
        // 8000 at the end of 1 Dec (it holds the 100 of 1 Dec); 10 booked today, 2 Dec.
        let s = statement(
            vec![t("2026-12-01", "100.00"), t("2026-12-02", "10.00")],
            booked_balance(&b, "EUR", d("2026-12-02")),
            range,
            d("2026-12-02"),
            Some(&own()),
            "EUR",
        );
        let ok = s.closing_balance.as_ref().is_none_or(|c| c.amount == dec("8010.00"));
        assert!(ok, "closing walked from a CLBD read as today: {:?}", s.closing_balance);
    }

    /// The key file: refused when others can read it or anyone but its owner can write it; the
    /// error names the path and the mode, never the content.
    #[cfg(unix)]
    #[test]
    fn a_key_file_others_can_read_or_write_is_refused() {
        let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
        for (mode, ok) in [(0o644, false), (0o660, false), (0o640, true), (0o600, true)] {
            let file = key_file(&key, mode);
            let r = from_file(&file);
            std::fs::remove_file(&file).unwrap();
            match r {
                Ok(_) => assert!(ok, "{mode:o} accepted"),
                Err(e) => {
                    assert!(!ok, "{mode:o} refused: {e}");
                    assert!(
                        e.contains(&file.display().to_string()) && e.contains(&format!("{mode:o}")),
                        "{e}"
                    );
                    assert!(!e.contains("BEGIN"), "{e}");
                }
            }
        }
    }

    /// The bank's address from `POST /auth` is opened by the browser: only an https address.
    #[tokio::test]
    async fn a_start_answer_that_is_no_https_address_is_an_error() {
        for answer in [
            "javascript:alert(1)",
            "http://bank.example.com/consent",
            "data:text/html,x",
        ] {
            let (url, _, h) = service(move |m, t| match (m, t) {
                ("GET", t) if t.starts_with("/aspsps") => (200, fixture()["aspsps"].clone()),
                _ => (200, json!({ "url": answer })),
            })
            .await;
            let (p, _) = provider(&url);
            let e = p
                .start(
                    &musterbank(),
                    PsuType::Business,
                    "https://decuma.example.com/cb",
                    at("2027-01-01T00:00:00Z"),
                    "st-1",
                )
                .await
                .unwrap_err();
            h.abort();
            assert_eq!(e.code, "INVALID_AUTH_URL", "{answer}");
        }
    }

    /// An answer larger than 8 MiB is an error, not a read without end.
    #[tokio::test]
    async fn an_oversized_answer_is_an_error() {
        let (url, _, h) = service(|_, _| (200, json!({ "aspsps": [], "pad": "x".repeat(8 << 20) }))).await;
        let (p, _) = provider(&url);
        let e = p.aspsps("DE", None).await.unwrap_err();
        h.abort();
        assert_eq!(e.code, "ANSWER_TOO_LARGE");
    }

    /// A line whose name or text is longer than the limit is refused and counted, never cut: the
    /// text of a bank line is kept as the bank wrote it.
    #[test]
    fn a_line_with_an_overlong_name_or_text_is_refused_never_cut() {
        let t = |name: usize, text: usize| EbTransaction {
            status: Some("BOOK".into()),
            credit_debit_indicator: Some("CRDT".into()),
            transaction_amount: Some(AmountType {
                currency: Some("EUR".into()),
                amount: Some("1.00".into()),
            }),
            booking_date: Some(d("2026-12-01")),
            debtor: Some(Party {
                name: Some("N".repeat(name)),
            }),
            remittance_information: Some(vec!["T".repeat(text)]),
            ..Default::default()
        };
        let s = statement(
            vec![t(140, 1000), t(141, 10), t(10, 1001)],
            None,
            StatementRange::Longest,
            d("2026-12-02"),
            None,
            "EUR",
        );
        assert_eq!((s.transactions.len(), s.refused_too_long), (1, 2));
        assert_eq!(
            s.transactions[0].reference_text.as_deref().map(|x| x.chars().count()),
            Some(1000)
        );
    }
}
