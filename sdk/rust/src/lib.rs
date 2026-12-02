// SPDX-License-Identifier: Apache-2.0
//! Client for the Decuma API: every change of state is a Command (`POST /v1/commands/<name>`),
//! every read a query (`POST /v1/queries/<name>`). The typed methods and types in [`types`] are
//! generated from the OpenAPI document (`sdk/generate.py`); this file is the hand-written core.
//!
//! ```no_run
//! # async fn f() -> Result<(), decuma_sdk::Error> {
//! use decuma_sdk::{Client, types};
//! let anon = Client::new("http://127.0.0.1:8080");
//! let s = anon
//!     .session_sign_in(
//!         &types::AnmeldenPayload { email: "erika.muster@example.com".into(), password: "...".into(), code: None },
//!         &Default::default(),
//!     )
//!     .await?;
//! let client = anon.token(s.value.token);
//! let mandanten = client.mandant_list(&Default::default()).await?;
//! # Ok(()) }
//! ```
//!
//! A harness reads `DECUMA_URL` and `DECUMA_API_KEY` with [`Client::from_env`].

pub mod types;

use hmac::{KeyInit, Mac};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The version of the OpenAPI document this SDK was generated from.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A connection to one instance, with optional credentials and Mandant. Cheap to clone.
#[derive(Clone)]
pub struct Client {
    url: String,
    token: Option<String>,
    mandant: Option<uuid::Uuid>,
    language: Option<String>,
    http: reqwest::Client,
}

/// Options of a Command call.
#[derive(Debug, Clone, Default)]
pub struct Opts {
    /// A repeated key returns the first result without running the Command again.
    pub idempotency_key: Option<String>,
    /// Why the Actor issues this; stored in the Command-Log.
    pub rationale: Option<String>,
    /// What the call comes from beyond the credential, `{kind, id, display_name}`; shown in the Verlauf.
    pub origin: Option<Value>,
}

/// The result of a Command or query with the warnings it carried. A result with a `warnings`
/// field of its own keeps it; a result that is not an object arrives as `{result, warnings}`.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome<R> {
    pub value: R,
    pub warnings: Vec<Warning>,
}

/// Reads the result through the outcome: `client.mandant_list(..).await?.rows`.
impl<R> std::ops::Deref for Outcome<R> {
    type Target = R;
    fn deref(&self) -> &R {
        &self.value
    }
}

impl<'de, R: DeserializeOwned> Deserialize<'de> for Outcome<R> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let mut v = serde_json::Value::deserialize(d)?;
        let warnings = match v.get("warnings") {
            Some(w) => serde_json::from_value(w.clone()).map_err(D::Error::custom)?,
            None => Vec::new(),
        };
        if let Some(m) = v.as_object()
            && m.len() == 2
            && m.contains_key("result")
            && m.contains_key("warnings")
        {
            v = m["result"].clone();
        }
        let value = serde_json::from_value(v).map_err(D::Error::custom)?;
        Ok(Self { value, warnings })
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Warning {
    pub code: String,
    pub text: String,
    /// The Command or query the text names, whatever its language.
    #[serde(default)]
    pub next_command: Option<String>,
}

/// A refusal of the instance (RFC 9457 problem details) with its stable code. Nothing was
/// executed. `code` stays a string so that a code added to the instance later still arrives.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Problem {
    pub code: String,
    pub status: u16,
    #[serde(default)]
    pub title: String,
    pub detail: Option<String>,
    pub next_step: Option<String>,
}

impl Problem {
    /// A human must give or confirm this (code `needs_human`): stop and hand over, do not retry.
    pub fn needs_human(&self) -> bool {
        self.code == "needs_human"
    }
}

/// A stored file: its SHA-256 (hex), size and media type.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Uploaded {
    pub hash: String,
    pub size: u64,
    pub media_type: String,
}

#[derive(Debug)]
pub enum Error {
    /// The instance refused the call.
    Problem(Problem),
    /// The instance could not be reached or its answer not read.
    Transport(reqwest::Error),
    /// A file could not be read before anything was sent.
    Local(String),
}

impl Error {
    /// The refusal, when the instance refused (not when it could not be reached).
    pub fn problem(&self) -> Option<&Problem> {
        match self {
            Error::Problem(p) => Some(p),
            _ => None,
        }
    }

    /// The instance answered `needs_human`.
    pub fn needs_human(&self) -> bool {
        self.problem().is_some_and(Problem::needs_human)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Problem(p) => {
                write!(f, "{}: {}", p.code, p.detail.as_deref().unwrap_or(&p.title))?;
                match &p.next_step {
                    Some(n) => write!(f, " Next: {n}"),
                    None => Ok(()),
                }
            }
            Error::Transport(e) => write!(f, "transport: {e}"),
            Error::Local(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        Error::Transport(e)
    }
}

impl Client {
    pub fn new(url: &str) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            token: None,
            mandant: None,
            language: None,
            http: http(std::time::Duration::from_secs(30)),
        }
    }

    /// `DECUMA_URL` (default http://127.0.0.1:8080) and `DECUMA_API_KEY`, as the CLI reads them.
    pub fn from_env() -> Self {
        let url = std::env::var("DECUMA_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
        match std::env::var("DECUMA_API_KEY") {
            Ok(key) => Self::new(&url).token(key),
            Err(_) => Self::new(&url),
        }
    }

    /// Signs a person in (`session.sign_in`) and returns the client with the session token;
    /// `code` is the second factor.
    pub async fn sign_in(self, email: &str, password: &str, code: Option<&str>) -> Result<Self, Error> {
        let payload = types::AnmeldenPayload {
            email: email.into(),
            password: password.into(),
            code: code.map(Into::into),
        };
        let sitzung = self.session_sign_in(&payload, &Opts::default()).await?;
        Ok(self.token(sitzung.value.token))
    }

    /// How long a call may take before it is given up (default 30 seconds).
    pub fn timeout(mut self, timeout: std::time::Duration) -> Self {
        self.http = http(timeout);
        self
    }

    /// A session token or an API-Schlüssel, sent as `Authorization: Bearer`.
    pub fn token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    /// The Mandant a session acts on (`Decuma-Mandant`); an API-Schlüssel is bound to its own.
    pub fn mandant(mut self, id: uuid::Uuid) -> Self {
        self.mandant = Some(id);
        self
    }

    /// `de` or `en`: the language of `detail`, `next_step` and warnings.
    pub fn language(mut self, language: impl Into<String>) -> Self {
        self.language = Some(language.into());
        self
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, format!("{}{path}", self.url));
        if let Some(t) = &self.token {
            r = r.bearer_auth(t);
        }
        if let Some(m) = &self.mandant {
            r = r.header("Decuma-Mandant", m.to_string());
        }
        if let Some(s) = &self.language {
            r = r.header("Accept-Language", s);
        }
        r
    }

    async fn send(r: reqwest::RequestBuilder) -> Result<reqwest::Response, Error> {
        let res = r.send().await?;
        if res.status().is_success() {
            return Ok(res);
        }
        let status = res.status().as_u16();
        let text = res.text().await?;
        Err(Error::Problem(serde_json::from_str(&text).unwrap_or(Problem {
            code: "internal".into(),
            status,
            title: text,
            detail: None,
            next_step: None,
        })))
    }

    fn command_request<P: Serialize>(
        &self,
        name: &str,
        payload: &P,
        opts: &Opts,
        dry_run: bool,
    ) -> reqwest::RequestBuilder {
        let mut body = json!({ "payload": payload });
        if let Some(b) = &opts.rationale {
            body["rationale"] = json!(b);
        }
        if let Some(o) = &opts.origin {
            body["origin"] = o.clone();
        }
        if dry_run {
            body["dry_run"] = json!(true);
        }
        let mut r = self
            .request(reqwest::Method::POST, &format!("/v1/commands/{name}"))
            .json(&body);
        if let Some(k) = &opts.idempotency_key {
            r = r.header("Idempotency-Key", k);
        }
        r
    }

    /// Any Command by name; the generated methods call this.
    pub async fn command<P: Serialize, R: DeserializeOwned>(
        &self,
        name: &str,
        payload: &P,
        opts: &Opts,
    ) -> Result<Outcome<R>, Error> {
        Ok(Self::send(self.command_request(name, payload, opts, false))
            .await?
            .json()
            .await?)
    }

    /// The dry run of a Command (https://decuma.de/en/docs/developers/sdks): its checks and its handler, rolled back; `output` is
    /// what executing would return, `result` `Abgelehnt` with `code` and `next_step` a refusal.
    pub async fn dry_run<P: Serialize>(
        &self,
        name: &str,
        payload: &P,
        opts: &Opts,
    ) -> Result<types::BefehlPruefung, Error> {
        Ok(Self::send(self.command_request(name, payload, opts, true))
            .await?
            .json()
            .await?)
    }

    /// Any query by name; the generated methods call this.
    pub async fn query<P: Serialize, R: DeserializeOwned>(&self, name: &str, payload: &P) -> Result<Outcome<R>, Error> {
        let r = self
            .request(reqwest::Method::POST, &format!("/v1/queries/{name}"))
            .json(&json!({ "payload": payload }));
        Ok(Self::send(r).await?.json().await?)
    }

    /// Every row of a list query, page after page. `params` is the `Listenabfrage` (its `page` is
    /// ignored); `R` is the row type, for example `types::Buchung`.
    pub async fn rows<P: Serialize, R: DeserializeOwned>(&self, name: &str, params: &P) -> Result<Vec<R>, Error> {
        #[derive(Deserialize)]
        struct Seite<R> {
            rows: Vec<R>,
            total: usize,
        }
        let mut q = serde_json::to_value(params).expect("a Listenabfrage is JSON");
        q["per_page"] = q
            .get("per_page")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or(json!(500));
        let mut alle = Vec::new();
        for seite in 1.. {
            q["page"] = json!(seite);
            let s: Seite<R> = self.query(name, &q).await?.value;
            let leer = s.rows.is_empty();
            alle.extend(s.rows);
            if leer || alle.len() >= s.total {
                break;
            }
        }
        Ok(alle)
    }

    /// `upload` for a file on disk; the media type follows the extension unless given.
    pub async fn upload_path(
        &self,
        path: impl AsRef<std::path::Path>,
        media_type: Option<&str>,
    ) -> Result<Uploaded, Error> {
        let path = path.as_ref();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let typ = media_type.or(match ext.as_str() {
            "pdf" => Some("application/pdf"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "png" => Some("image/png"),
            "webp" => Some("image/webp"),
            "heic" => Some("image/heic"),
            "xml" => Some("application/xml"),
            _ => None,
        });
        // ponytail: blocking read, a Beleg is at most 25 MB; tokio::fs when the SDK depends on tokio.
        match (typ, std::fs::read(path)) {
            (Some(typ), Ok(content)) => self.upload(content, typ).await,
            (None, _) => Err(Error::Local(format!(
                "{}: no media type known; pass media_type",
                path.display()
            ))),
            (_, Err(e)) => Err(Error::Local(format!("{}: {e}", path.display()))),
        }
    }

    /// Stores one file unchanged in the Belegablage; returns its SHA-256 (`hash`) for beleg.deliver.
    pub async fn upload(&self, content: Vec<u8>, media_type: &str) -> Result<Uploaded, Error> {
        let r = self
            .request(reqwest::Method::POST, "/v1/files")
            .header("Content-Type", media_type)
            .body(content);
        Ok(Self::send(r).await?.json().await?)
    }

    /// A file of the instance (an export) by the reference a Command returned.
    pub async fn file(&self, reference: &str) -> Result<Vec<u8>, Error> {
        let r = self.request(reqwest::Method::GET, &format!("/v1/files/{reference}"));
        Ok(Self::send(r).await?.bytes().await?.to_vec())
    }
}

fn http(timeout: std::time::Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .expect("a client with a timeout")
}

/// One delivery to a webhook, as [`verify_webhook`] returns it. `typ` stays a string so that an
/// Event type of a newer instance still arrives.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Event {
    pub id: uuid::Uuid,
    #[serde(rename = "type")]
    pub r#type: String,
    pub at: chrono::DateTime<chrono::Utc>,
    pub data: serde_json::Value,
}

/// Why a delivery is not accepted.
#[derive(Debug, PartialEq, Eq)]
pub struct WebhookError(pub &'static str);

impl std::fmt::Display for WebhookError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for WebhookError {}

/// Checks one webhook delivery. `signature` is the header `Decuma-Signatur`
/// (`t=<unix seconds>,v1=<hex HMAC-SHA256>`), `body` the raw bytes as received, `now` the clock in
/// unix seconds. A wrong signature or a delivery more than 5 minutes from `now` (replay) is refused.
pub fn verify_webhook(secret: &str, signature: &str, body: &[u8], now: i64) -> Result<Event, WebhookError> {
    let teile: std::collections::HashMap<&str, &str> = signature.split(',').filter_map(|p| p.split_once('=')).collect();
    let t: i64 = teile
        .get("t")
        .and_then(|t| t.parse().ok())
        .ok_or(WebhookError("signature header unreadable"))?;
    let v1 = teile
        .get("v1")
        .and_then(|v| hex::decode(v).ok())
        .ok_or(WebhookError("signature header unreadable"))?;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(format!("{t}.").as_bytes());
    mac.update(body);
    mac.verify_slice(&v1).map_err(|_| WebhookError("signature mismatch"))?;
    if (now - t).abs() > 300 {
        return Err(WebhookError("delivery outside the time tolerance"));
    }
    serde_json::from_slice(body).map_err(|_| WebhookError("body is no Event"))
}
