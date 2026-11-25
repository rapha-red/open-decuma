//! Rate limits: one test per limited path class, the open edition unlimited by default, and the
//! guards that a stranger cannot use up someone else's budget. No database: the limiter sits in
//! front of the routes, so a stub route stands in for the Commands.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::routing::post;
use decuma_core::{Clock, SettableClock};
use decuma_server::ratenbegrenzung::{Begrenzer, Limits, begrenzen};
use serde_json::Value;

struct S {
    url: String,
    clock: Arc<SettableClock>,
    http: reqwest::Client,
}

async fn start(env: &[(&str, &str)]) -> S {
    let env: HashMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let limits = Limits::aus(|k| env.get(k).cloned()).unwrap();
    let clock = Arc::new(SettableClock::new("2026-03-02T09:00:00Z".parse().unwrap()));
    let router = begrenzen(
        Router::new()
            .route("/v1/commands/{name}", post(|| async { "ok" }))
            .route("/mcp", post(|| async { "ok" }))
            .route("/oauth/authorize", axum::routing::get(|| async { "ok" }))
            .route("/oauth/{name}", post(|| async { "ok" })),
        Begrenzer::neu(limits, clock.clone()),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    S {
        url,
        clock,
        http: reqwest::Client::new(),
    }
}

impl S {
    /// One call: status and body; `von` is the address a proxy names, `token` the bearer.
    async fn call(&self, name: &str, von: &str, token: Option<&str>) -> (u16, Value, Option<String>) {
        let url = if name.starts_with('/') {
            format!("{}{name}", self.url)
        } else {
            format!("{}/v1/commands/{name}", self.url)
        };
        let get = name == "/oauth/authorize";
        let mut r = if get { self.http.get(url) } else { self.http.post(url) }
            .header("x-forwarded-for", von)
            .header("accept-language", "de");
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let r = r.send().await.unwrap();
        let status = r.status().as_u16();
        let retry = r.headers().get("retry-after").map(|v| v.to_str().unwrap().to_string());
        let text = r.text().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
            retry,
        )
    }
}

/// Every path class of the hosted defaults: `n` calls pass, the next one is refused with the
/// neutral German refusal, the wait and 429; after the window it passes again.
#[tokio::test]
async fn every_class_is_limited_in_the_hosted_edition() {
    let s = start(&[("DECUMA_EDITION", "gehostet")]).await;
    let faelle: [(&str, u32, Option<&str>); 8] = [
        ("sitzung.anmelden", 10, None),
        ("account.registrieren", 5, None),
        ("account.passwort_vergessen", 5, None),
        ("zugriff.einladen", 10, Some("ds.a.b.c")),
        ("kontakt.senden", 5, Some("ds.a.b.c")),
        ("rechnung.abrufen", 600, Some("dk.m.k.geheim")),
        // The remote MCP endpoint per token (an app's access token too), the OAuth pages a
        // stranger can call per address; the token endpoint has no limit of its own.
        ("/mcp", 600, Some("do.m.t.geheim")),
        ("/oauth/register", 20, None),
    ];
    for (name, n, token) in faelle {
        for i in 0..n {
            assert_eq!(
                s.call(name, "198.51.100.1", token).await.0,
                200,
                "{name} call {}",
                i + 1
            );
        }
        let (status, body, retry) = s.call(name, "198.51.100.1", token).await;
        assert_eq!(status, 429, "{name}");
        assert_eq!(body["code"], "not_allowed");
        assert_eq!(body["detail"], "Zu viele Versuche.");
        let next = body["next_step"].as_str().unwrap();
        assert!(
            next.starts_with("Versuch es in ") && next.ends_with(" noch einmal."),
            "{next}"
        );
        assert!(retry.unwrap().parse::<u32>().unwrap() >= 1);
    }
    // The window passes: the counters start over.
    s.clock.set(s.clock.now() + chrono::Duration::hours(1));
    for (name, _, token) in faelle {
        assert_eq!(
            s.call(name, "198.51.100.1", token).await.0,
            200,
            "{name} after the window"
        );
    }
}

/// Without any setting the open edition counts nothing, however often a path is called.
#[tokio::test]
async fn the_open_edition_is_unlimited_by_default() {
    let s = start(&[]).await;
    for name in ["sitzung.anmelden", "account.registrieren", "account.passwort_vergessen"] {
        for _ in 0..50 {
            assert_eq!(s.call(name, "198.51.100.1", None).await.0, 200, "{name}");
        }
    }
    for _ in 0..700 {
        assert_eq!(
            s.call("beleg.lesen", "198.51.100.1", Some("dk.m.k.geheim")).await.0,
            200
        );
    }
}

/// Limits are configuration: the operator sets one in the open edition, or lifts one in the
/// hosted edition; the wait is told in whole minutes, just under and at the limit differ.
#[tokio::test]
async fn limits_come_from_configuration() {
    let s = start(&[
        ("DECUMA_RATE_ANMELDUNG", "2/15"),
        ("DECUMA_EDITION", "gehostet"),
        ("DECUMA_RATE_RESET", "off"),
    ])
    .await;
    assert_eq!(s.call("sitzung.anmelden", "198.51.100.1", None).await.0, 200); // just under
    assert_eq!(s.call("sitzung.anmelden", "198.51.100.1", None).await.0, 200); // at
    s.clock.set(s.clock.now() + chrono::Duration::minutes(5));
    let (status, body, retry) = s.call("sitzung.anmelden", "198.51.100.1", None).await; // over
    assert_eq!((status, retry.as_deref()), (429, Some("600")));
    assert_eq!(body["next_step"], "Versuch es in 10 Minuten noch einmal.");
    for _ in 0..50 {
        assert_eq!(s.call("account.passwort_vergessen", "198.51.100.1", None).await.0, 200);
    }
    assert!(Limits::aus(|k| (k == "DECUMA_RATE_API").then(|| "viele".to_string())).is_err());
}

/// Counters are per caller: another address, another Mandant's key, and a stranger who invents
/// a token or sends from a loud address cannot use up the budget of someone else.
#[tokio::test]
async fn a_stranger_cannot_lock_anyone_out() {
    let s = start(&[("DECUMA_EDITION", "gehostet")]).await;
    for _ in 0..10 {
        s.call("sitzung.anmelden", "203.0.113.9", None).await;
    }
    assert_eq!(s.call("sitzung.anmelden", "203.0.113.9", None).await.0, 429);
    // The Account is signed in from its own address: the sign-in count never names the e-mail.
    assert_eq!(s.call("sitzung.anmelden", "198.51.100.1", None).await.0, 200);
    // Two Mandanten, two keys, two counters; a made-up token with the same ids has its own.
    for _ in 0..600 {
        s.call("beleg.lesen", "198.51.100.1", Some("dk.m1.k1.geheim")).await;
    }
    assert_eq!(
        s.call("beleg.lesen", "198.51.100.1", Some("dk.m1.k1.geheim")).await.0,
        429
    );
    assert_eq!(
        s.call("beleg.lesen", "198.51.100.1", Some("dk.m2.k2.anders")).await.0,
        200
    );
    assert_eq!(
        s.call("beleg.lesen", "203.0.113.9", Some("dk.m1.k1.erfunden")).await.0,
        200
    );
}

/// Authorizing and registering share the address counter of class OAuth; the token endpoint,
/// which a connected app calls on every refresh, is not limited.
#[tokio::test]
async fn oauth_pages_count_per_address_the_token_endpoint_never() {
    let s = start(&[("DECUMA_RATE_OAUTH", "2/15")]).await;
    assert_eq!(s.call("/oauth/register", "198.51.100.1", None).await.0, 200);
    assert_eq!(s.call("/oauth/authorize", "198.51.100.1", None).await.0, 200);
    assert_eq!(s.call("/oauth/authorize", "198.51.100.1", None).await.0, 429);
    assert_eq!(s.call("/oauth/authorize", "203.0.113.9", None).await.0, 200);
    for _ in 0..10 {
        assert_eq!(s.call("/oauth/token", "198.51.100.1", None).await.0, 200);
    }
}
