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

/// Tokens of the installation's form (`<prefix>.<uuid>.<uuid>.<64 hex>`): a session, a key, an
/// app's access token, a key of another Mandant, and a made-up one with the key's ids.
const SITZUNG: &str = "ds.00000000-0000-4000-8000-000000000001.00000000-0000-4000-8000-000000000002.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SCHLUESSEL: &str = "dk.00000000-0000-4000-8000-000000000003.00000000-0000-4000-8000-000000000004.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OAUTH: &str = "do.00000000-0000-4000-8000-000000000003.00000000-0000-4000-8000-000000000005.cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const ANDERER: &str = "dk.00000000-0000-4000-8000-000000000006.00000000-0000-4000-8000-000000000007.dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const ERFUNDEN: &str = "dk.00000000-0000-4000-8000-000000000003.00000000-0000-4000-8000-000000000004.eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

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
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap()
    });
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
    let faelle: [(&str, u32, Option<&str>); 9] = [
        ("session.sign_in", 10, None),
        // The code of the step-up is guessed like the sign-in's; it counts per session.
        ("session.confirm_second_factor", 10, Some(SITZUNG)),
        ("account.register", 5, None),
        ("account.forgot_password", 5, None),
        ("access.invite", 10, Some(SITZUNG)),
        ("kontakt.senden", 5, Some(SITZUNG)),
        ("rechnung.abrufen", 600, Some(SCHLUESSEL)),
        // The remote MCP endpoint per token (an app's access token too), the OAuth pages a
        // stranger can call per address; the token endpoint has no limit of its own.
        ("/mcp", 600, Some(OAUTH)),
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
    for name in ["session.sign_in", "account.register", "account.forgot_password"] {
        for _ in 0..50 {
            assert_eq!(s.call(name, "198.51.100.1", None).await.0, 200, "{name}");
        }
    }
    for _ in 0..700 {
        assert_eq!(s.call("beleg.get", "198.51.100.1", Some(SCHLUESSEL)).await.0, 200);
    }
}

/// Limits are configuration: the operator sets one in the open edition, or lifts one in the
/// hosted edition; the wait is told in whole minutes, just under and at the limit differ.
#[tokio::test]
async fn limits_come_from_configuration() {
    let s = start(&[
        ("DECUMA_RATE_SIGN_IN", "2/15"),
        ("DECUMA_EDITION", "gehostet"),
        ("DECUMA_RATE_RESET", "off"),
    ])
    .await;
    assert_eq!(s.call("session.sign_in", "198.51.100.1", None).await.0, 200); // just under
    assert_eq!(s.call("session.sign_in", "198.51.100.1", None).await.0, 200); // at
    s.clock.set(s.clock.now() + chrono::Duration::minutes(5));
    let (status, body, retry) = s.call("session.sign_in", "198.51.100.1", None).await; // over
    assert_eq!((status, retry.as_deref()), (429, Some("600")));
    assert_eq!(body["next_step"], "Versuch es in 10 Minuten noch einmal.");
    for _ in 0..50 {
        assert_eq!(s.call("account.forgot_password", "198.51.100.1", None).await.0, 200);
    }
    assert!(Limits::aus(|k| (k == "DECUMA_RATE_API").then(|| "viele".to_string())).is_err());
}

/// Counters are per caller: another address, another Mandant's key, and a stranger who invents
/// a token or sends from a loud address cannot use up the budget of someone else.
#[tokio::test]
async fn a_stranger_cannot_lock_anyone_out() {
    let s = start(&[("DECUMA_EDITION", "gehostet")]).await;
    for _ in 0..10 {
        s.call("session.sign_in", "203.0.113.9", None).await;
    }
    assert_eq!(s.call("session.sign_in", "203.0.113.9", None).await.0, 429);
    // The Account is signed in from its own address: the sign-in count never names the e-mail.
    assert_eq!(s.call("session.sign_in", "198.51.100.1", None).await.0, 200);
    // Two Mandanten, two keys, two counters; a made-up token with the same ids has its own.
    for _ in 0..600 {
        s.call("beleg.get", "198.51.100.1", Some(SCHLUESSEL)).await;
    }
    assert_eq!(s.call("beleg.get", "198.51.100.1", Some(SCHLUESSEL)).await.0, 429);
    assert_eq!(s.call("beleg.get", "198.51.100.1", Some(ANDERER)).await.0, 200);
    assert_eq!(s.call("beleg.get", "203.0.113.9", Some(ERFUNDEN)).await.0, 200);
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

/// A bearer that is not of the installation's token form counts for its address: made-up
/// strings neither get a counter each nor escape the limit.
#[tokio::test]
async fn a_malformed_token_counts_for_its_address() {
    let s = start(&[("DECUMA_RATE_API", "2/60")]).await;
    assert_eq!(s.call("/mcp", "203.0.113.9", Some("erfunden-1")).await.0, 200);
    assert_eq!(s.call("/mcp", "203.0.113.9", Some("erfunden-2")).await.0, 200);
    assert_eq!(s.call("/mcp", "203.0.113.9", Some("erfunden-3")).await.0, 429);
    assert_eq!(s.call("/mcp", "203.0.113.9", Some(OAUTH)).await.0, 200);
}

/// A public Command counts for its address whatever token comes with it: a well-formed but
/// unchecked token gets no budget of its own. A signed-in Command counts per token.
#[tokio::test]
async fn public_commands_count_by_address_whatever_the_token() {
    let limits = [("DECUMA_RATE_MAIL", "1/60"), ("DECUMA_RATE_CONTACT", "1/60")];
    for name in [
        "account.request_email_confirmation",
        "kontakt.senden",
        "done_for_you.request",
    ] {
        let s = start(&limits).await;
        assert_eq!(s.call(name, "203.0.113.9", Some(SITZUNG)).await.0, 200, "{name}");
        assert_eq!(s.call(name, "203.0.113.9", Some(ANDERER)).await.0, 429, "{name}");
    }
    let s = start(&limits).await;
    assert_eq!(s.call("access.invite", "203.0.113.9", Some(SITZUNG)).await.0, 200);
    assert_eq!(s.call("access.invite", "203.0.113.9", Some(ANDERER)).await.0, 200);
}

/// The address is the last hop the proxy in front (here on this machine) added, never an
/// earlier entry the caller wrote itself.
#[tokio::test]
async fn the_address_is_the_last_hop_of_the_proxy() {
    let s = start(&[("DECUMA_RATE_SIGN_IN", "1/15")]).await;
    assert_eq!(s.call("session.sign_in", "6.6.6.6, 198.51.100.1", None).await.0, 200);
    assert_eq!(s.call("session.sign_in", "7.7.7.7, 198.51.100.1", None).await.0, 429);
    assert_eq!(
        s.call("session.sign_in", "198.51.100.1, 203.0.113.9", None).await.0,
        200
    );
}

/// Security review: a proxy that adds its own X-Forwarded-For line (rather than appending to the
/// client's) names the caller in the last line: the source is the last hop over all lines.
#[tokio::test]
async fn the_last_hop_counts_over_every_forwarded_for_line() {
    let router = begrenzen(
        Router::new().route(
            "/v1/commands/{name}",
            post(|h: axum::http::HeaderMap| async move {
                h.get("x-forwarded-for")
                    .map(|v| v.to_str().unwrap().to_string())
                    .unwrap_or_default()
            }),
        ),
        Begrenzer::neu(
            Limits::default(),
            Arc::new(SettableClock::new("2026-03-02T09:00:00Z".parse().unwrap())),
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap()
    });
    let seen = reqwest::Client::new()
        .post(format!("{url}/v1/commands/session.sign_in"))
        .header("x-forwarded-for", "203.0.113.9")
        .header("x-forwarded-for", "198.51.100.1")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(seen, "198.51.100.1");
}
