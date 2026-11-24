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
//!     .sitzung_anmelden(
//!         &types::AnmeldenPayload { email: "erika.muster@example.com".into(), passwort: "...".into(), code: None },
//!         &Default::default(),
//!     )
//!     .await?;
//! let client = anon.token(s.wert.token);
//! let mandanten = client.mandant_liste(&Default::default()).await?;
//! # Ok(()) }
//! ```

pub mod types;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The version of the OpenAPI document this SDK was generated from.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A connection to one instance, with optional credentials and Mandant. Cheap to clone.
#[derive(Clone)]
pub struct Client {
    url: String,
    token: Option<String>,
    mandant: Option<uuid::Uuid>,
    sprache: Option<String>,
    http: reqwest::Client,
}

/// Options of a Command call.
#[derive(Debug, Clone, Default)]
pub struct Opts {
    /// A repeated key returns the first result without running the Command again.
    pub idempotency_key: Option<String>,
    /// Why the Actor issues this; stored in the Command-Log.
    pub begruendung: Option<String>,
}

/// The result of a Command with the warnings it carried.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Ergebnis<R> {
    #[serde(flatten)]
    pub wert: R,
    #[serde(default)]
    pub warnungen: Vec<Warnung>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Warnung {
    pub code: String,
    pub text: String,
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

/// A stored file: its SHA-256 (hex), size and media type.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Hochgeladen {
    pub hash: String,
    pub groesse: u64,
    pub medientyp: String,
}

#[derive(Debug)]
pub enum Error {
    /// The instance refused the call.
    Problem(Problem),
    /// The instance could not be reached or its answer not read.
    Transport(reqwest::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Problem(p) => write!(f, "{}: {}", p.code, p.detail.as_deref().unwrap_or(&p.title)),
            Error::Transport(e) => write!(f, "transport: {e}"),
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
            sprache: None,
            http: reqwest::Client::new(),
        }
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
    pub fn sprache(mut self, sprache: impl Into<String>) -> Self {
        self.sprache = Some(sprache.into());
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
        if let Some(s) = &self.sprache {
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

    /// Any Command by name; the generated methods call this.
    pub async fn command<P: Serialize, R: DeserializeOwned>(
        &self,
        name: &str,
        payload: &P,
        opts: &Opts,
    ) -> Result<Ergebnis<R>, Error> {
        let mut body = json!({ "payload": payload });
        if let Some(b) = &opts.begruendung {
            body["begruendung"] = json!(b);
        }
        let mut r = self
            .request(reqwest::Method::POST, &format!("/v1/commands/{name}"))
            .json(&body);
        if let Some(k) = &opts.idempotency_key {
            r = r.header("Idempotency-Key", k);
        }
        Ok(Self::send(r).await?.json().await?)
    }

    /// Any query by name; the generated methods call this.
    pub async fn query<P: Serialize, R: DeserializeOwned>(&self, name: &str, payload: &P) -> Result<R, Error> {
        let r = self
            .request(reqwest::Method::POST, &format!("/v1/queries/{name}"))
            .json(&json!({ "payload": payload }));
        Ok(Self::send(r).await?.json().await?)
    }

    /// Stores one file unchanged in the Belegablage; returns its SHA-256 (`hash`) for beleg.einliefern.
    pub async fn hochladen(&self, inhalt: Vec<u8>, medientyp: &str) -> Result<Hochgeladen, Error> {
        let r = self
            .request(reqwest::Method::POST, "/v1/dateien")
            .header("Content-Type", medientyp)
            .body(inhalt);
        Ok(Self::send(r).await?.json().await?)
    }

    /// A file of the instance (an export) by the reference a Command returned.
    pub async fn datei(&self, reference: &str) -> Result<Vec<u8>, Error> {
        let r = self.request(reqwest::Method::GET, &format!("/v1/dateien/{reference}"));
        Ok(Self::send(r).await?.bytes().await?.to_vec())
    }
}
