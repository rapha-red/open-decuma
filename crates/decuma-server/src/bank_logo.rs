//! `GET /v1/bank_logo?country=DE&name=<bank>[&psu_type=business]`: the logo of a bank of the bank
//! picker, copied from the provider and served from this origin, so the browser never contacts a
//! third party and the CSP stays `img-src 'self' data: blob:`. The address is taken only from the
//! bank list of the consent port, never from the request; the route runs the query
//! `bank_connection.banks` with the caller's credentials, so it is open to exactly the callers that
//! query is (a session names its Mandant in the header, as on every call; the app fetches the logo).
//! Only https to a public address, no redirect, an image of at most 256 KiB; the fake of the tests
//! and of `decuma dev` may list local addresses.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use decuma_commands::{Call, Code, Error, Scope};
use serde::Deserialize;
use tokio::sync::Semaphore;

use crate::App;

/// The largest logo copied.
const MAX_BYTES: usize = 256 * 1024;
/// The image types copied; anything else is refused.
const TYPES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp", "image/svg+xml"];
/// The most bytes the cache holds in all.
const CACHE_BYTES: usize = 16 * 1024 * 1024;

/// Copies by logo address: when tried, and the media type and bytes, or none when the try failed.
type Kopie = (DateTime<Utc>, Option<(&'static str, Bytes)>);
// ponytail: one process-wide map of at most 16 MiB, cleared whole when the next copy would exceed it
// (an LRU when that churns).
static CACHE: LazyLock<Mutex<HashMap<String, Kopie>>> = LazyLock::new(Default::default);
/// Each request holds a database connection while the banks query may read the provider's list:
/// at most two at once, so a page of logos never drains the pool.
static GLEICHZEITIG: Semaphore = Semaphore::const_new(2);

#[derive(Deserialize)]
pub struct Params {
    country: String,
    name: String,
    /// As the picker asked the banks query, so that the provider's list is read from its cache.
    #[serde(default)]
    psu_type: Option<String>,
}

pub async fn laden(State(app): State<App>, Query(p): Query<Params>, headers: HeaderMap) -> Response {
    let sprache = decuma_api::accept_language(&headers).unwrap_or_default();
    match logo(&app, &p, &headers).await {
        Ok((typ, inhalt)) => (
            [
                (header::CONTENT_TYPE, typ),
                (header::CACHE_CONTROL, "private, max-age=86400"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                // An SVG opened on its own runs nothing and submits nothing.
                (
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'none'; style-src 'unsafe-inline'; sandbox",
                ),
            ],
            inhalt,
        )
            .into_response(),
        Err(e) => decuma_api::problem(&e, sprache, decuma_api::is_web(&headers)),
    }
}

async fn logo(app: &App, p: &Params, headers: &HeaderMap) -> Result<(&'static str, Bytes), Error> {
    let caller = app.auth.authenticate(headers, Scope::Mandant, false).await?;
    let _slot = GLEICHZEITIG
        .acquire()
        .await
        .map_err(|e| Error::new(Code::Internal, e.to_string()))?;
    let call = Call {
        actor: caller.actor,
        session: caller.session,
        address: caller.address,
        sprache: decuma_api::accept_language(headers)
            .or(caller.sprache)
            .unwrap_or_default(),
        target: caller.target,
        name: "bank_connection.banks".into(),
        payload: serde_json::json!({ "country": p.country, "psu_type": p.psu_type }),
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
    if let Some((am, kopie)) = CACHE.lock().expect("logo cache").get(&url) {
        // A copy is kept for a day, a failed try for an hour.
        let gilt = if kopie.is_some() {
            chrono::Duration::days(1)
        } else {
            chrono::Duration::hours(1)
        };
        if now - *am < gilt {
            return kopie.clone().ok_or_else(keins);
        }
    }
    let lokal = app
        .exec
        .services
        .get::<decuma_ports::bank::Consent>()
        .is_ok_and(|c| c.0.provider() == "fake");
    let kopie = holen(&url, lokal)
        .await
        .map_err(|e| tracing::info!(error = e, "bank logo not copied"))
        .ok();
    let mut cache = CACHE.lock().expect("logo cache");
    cache.remove(&url);
    let belegt: usize = cache.values().filter_map(|k| k.1.as_ref()).map(|k| k.1.len()).sum();
    if belegt + kopie.as_ref().map_or(0, |k| k.1.len()) > CACHE_BYTES {
        cache.clear();
    }
    cache.insert(url, (now, kopie.clone()));
    kopie.ok_or_else(keins)
}

/// The image at `url`, if it is one of [`TYPES`] and at most [`MAX_BYTES`]; unless `lokal`, only
/// over https from a public address, and the connection goes to the address checked.
async fn holen(url: &str, lokal: bool) -> Result<(&'static str, Bytes), &'static str> {
    let url = reqwest::Url::parse(url).map_err(|_| "no address")?;
    let mut client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none());
    if !lokal {
        if url.scheme() != "https" {
            return Err("not https");
        }
        let port = url.port_or_known_default().ok_or("no address")?;
        let host = url.host_str().ok_or("no address")?;
        let addrs: Vec<SocketAddr> = match host.trim_matches(['[', ']']).parse::<IpAddr>() {
            Ok(ip) => vec![SocketAddr::new(ip, port)],
            Err(_) => {
                let a: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
                    .await
                    .map_err(|_| "unresolved")?
                    .collect();
                client = client.resolve_to_addrs(host, &a);
                a
            }
        };
        if addrs.is_empty() || !addrs.iter().all(|a| oeffentlich(a.ip())) {
            return Err("not a public address");
        }
    }
    let client = client.build().map_err(|_| "client")?;
    let mut r = client.get(url).send().await.map_err(|_| "unreachable")?;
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

/// Whether an address is reachable on the public internet: not loopback, private, link-local,
/// shared, documentation, multicast or unspecified.
fn oeffentlich(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let [o1, o2, ..] = a.octets();
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_documentation()
                || a.is_multicast()
                || o1 == 0
                || (o1 == 100 && o2 & 0xc0 == 64))
        }
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => oeffentlich(v4.into()),
            None => {
                !(a.is_loopback()
                    || a.is_unspecified()
                    || a.is_multicast()
                    || a.is_unique_local()
                    || a.is_unicast_link_local())
            }
        },
    }
}

fn keins() -> Error {
    Error::new(Code::NotFound, "this bank has no logo here")
        .de("Für diese Bank gibt es hier kein Logo.")
        .next("Name a bank as bank_connection.banks lists it (country and name).")
        .next_de("Nenne eine Bank so, wie bank_connection.banks sie aufführt (Land und Name).")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real provider's logo comes only over https from a public address (no network needed to refuse).
    #[tokio::test]
    async fn only_https_to_a_public_address() {
        assert_eq!(
            holen("http://logos.example/a.png", false).await.err(),
            Some("not https")
        );
        for u in [
            "https://127.0.0.1/a.png",
            "https://10.0.0.1/a.png",
            "https://169.254.169.254/a.png",
            "https://[::1]/a.png",
            "https://[fd00::1]/a.png",
            "https://[::ffff:192.168.0.1]/a.png",
        ] {
            assert_eq!(holen(u, false).await.err(), Some("not a public address"), "{u}");
        }
        assert!(oeffentlich("93.184.215.14".parse().unwrap()));
        assert!(!oeffentlich("100.64.0.1".parse().unwrap()));
    }
}
