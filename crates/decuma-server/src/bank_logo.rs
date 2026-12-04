//! `GET /v1/bank_logo?country=DE&name=<bank>`: the logo of a bank of the bank picker, copied from
//! the provider and served from this origin, so the browser never contacts a third party and the
//! CSP stays `img-src 'self'`. The address is taken only from the bank list of the consent port,
//! never from the request; the route runs the query `bank_connection.banks`, so it is open to
//! exactly the callers that query is. A session names its Mandant in the header or, for an `<img>`
//! that sends no header, as `mandant` in the query.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use decuma_commands::{Call, Code, Error, Scope};
use serde::Deserialize;

use crate::App;

/// The largest logo copied.
const MAX_BYTES: usize = 256 * 1024;
/// The image types copied; anything else is refused.
const TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp", "image/svg+xml"];
/// The most bytes the cache holds in all.
const CACHE_BYTES: usize = 16 * 1024 * 1024;

/// Copies by logo address: when copied, media type, bytes.
type Kopie = (DateTime<Utc>, &'static str, Bytes);
// ponytail: one process-wide map of at most 16 MiB, cleared whole when the next copy would exceed it
// (an LRU when that churns); a failed fetch is not remembered and is tried again on the next request.
static CACHE: LazyLock<Mutex<HashMap<String, Kopie>>> = LazyLock::new(Default::default);

static HTTP: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("http client")
});

#[derive(Deserialize)]
pub struct Params {
    country: String,
    name: String,
    #[serde(default)]
    mandant: Option<String>,
}

pub async fn laden(State(app): State<App>, Query(p): Query<Params>, mut headers: HeaderMap) -> Response {
    let sprache = decuma_api::accept_language(&headers).unwrap_or_default();
    let web = decuma_api::is_web(&headers);
    if let Some(m) = p.mandant.as_deref().and_then(|m| HeaderValue::from_str(m).ok()) {
        headers.entry("decuma-mandant").or_insert(m);
    }
    match logo(&app, &p, &headers).await {
        Ok((typ, inhalt)) => (
            [
                (header::CONTENT_TYPE, typ),
                (header::CACHE_CONTROL, "public, max-age=86400"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                // An SVG opened on its own runs nothing.
                (
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'none'; style-src 'unsafe-inline'",
                ),
            ],
            inhalt,
        )
            .into_response(),
        Err(e) => decuma_api::problem(&e, sprache, web),
    }
}

async fn logo(app: &App, p: &Params, headers: &HeaderMap) -> Result<(&'static str, Bytes), Error> {
    let caller = app.auth.authenticate(headers, Scope::Mandant, false).await?;
    let call = Call {
        actor: caller.actor,
        session: caller.session,
        address: caller.address,
        sprache: decuma_api::accept_language(headers)
            .or(caller.sprache)
            .unwrap_or_default(),
        target: caller.target,
        name: "bank_connection.banks".into(),
        payload: serde_json::json!({ "country": p.country }),
        idempotency_key: None,
        begruendung: None,
        origin: None,
    };
    let banks = app.exec.query(call).await?;
    let url = banks
        .as_array()
        .into_iter()
        .flatten()
        .find(|b| b["name"] == p.name.as_str())
        .and_then(|b| b["logo"].as_str())
        .ok_or_else(keins)?
        .to_string();
    let now = app.exec.clock.now();
    if let Some((am, typ, inhalt)) = CACHE.lock().expect("logo cache").get(&url)
        && now - *am < chrono::Duration::days(1)
    {
        return Ok((typ, inhalt.clone()));
    }
    let (typ, inhalt) = holen(&url).await.map_err(|e| {
        tracing::info!(error = e, "bank logo not copied");
        keins()
    })?;
    let mut cache = CACHE.lock().expect("logo cache");
    cache.remove(&url);
    if cache.values().map(|k| k.2.len()).sum::<usize>() + inhalt.len() > CACHE_BYTES {
        cache.clear();
    }
    cache.insert(url, (now, typ, inhalt.clone()));
    Ok((typ, inhalt))
}

/// The image at `url`, if it is one of [`TYPES`] and at most [`MAX_BYTES`].
async fn holen(url: &str) -> Result<(&'static str, Bytes), &'static str> {
    let mut r = HTTP.get(url).send().await.map_err(|_| "unreachable")?;
    if !r.status().is_success() {
        return Err("status");
    }
    let typ = r
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase())
        .and_then(|v| TYPES.iter().find(|t| **t == v))
        .ok_or("no image")?;
    let mut inhalt = Vec::new();
    while let Some(c) = r.chunk().await.map_err(|_| "unreachable")? {
        if inhalt.len() + c.len() > MAX_BYTES {
            return Err("too large");
        }
        inhalt.extend_from_slice(&c);
    }
    Ok((typ, inhalt.into()))
}

fn keins() -> Error {
    Error::new(Code::NotFound, "this bank has no logo here")
        .de("Für diese Bank gibt es hier kein Logo.")
        .next("Name a bank as bank_connection.banks lists it (country and name).")
        .next_de("Nenne eine Bank so, wie bank_connection.banks sie aufführt (Land und Name).")
}
