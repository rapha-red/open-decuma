//! Rate limiting: one mechanism in front of the whole router. Which calls count, and how many
//! per window, is configuration (`DECUMA_RATE_<KLASSE>=N/MINUTES` or `off`). The open edition
//! sets no limit unless the operator does; the hosted edition (`DECUMA_EDITION=gehostet`) has the
//! defaults below for every class the operator leaves unset.
//!
//! ponytail: counters live in this process (one server), fixed windows. A second process or a
//! smoother window means a shared store or a sliding log; neither is needed for one server.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use decuma_commands::{Code, Error, Sprache};
use decuma_core::Clock;

/// A path class that is limited.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Klasse {
    /// Sign-in: per source address.
    Anmeldung,
    /// Registration: per source address.
    Registrierung,
    /// Password reset (link request and new password): per source address.
    Reset,
    /// Commands that send e-mail: per signed-in caller, else per source address.
    Mail,
    /// Contact and Done-for-you requests: per signed-in caller, else per source address.
    Kontakt,
    /// Calls with an API-Schlüssel, and the remote MCP endpoint: per key or token.
    Api,
    /// The OAuth pages a stranger can call (authorize, client registration): per source address.
    Oauth,
}

impl Klasse {
    const ALLE: [Klasse; 7] = [
        Klasse::Anmeldung,
        Klasse::Registrierung,
        Klasse::Reset,
        Klasse::Mail,
        Klasse::Kontakt,
        Klasse::Api,
        Klasse::Oauth,
    ];

    fn env(self) -> &'static str {
        match self {
            Klasse::Anmeldung => "DECUMA_RATE_ANMELDUNG",
            Klasse::Registrierung => "DECUMA_RATE_REGISTRIERUNG",
            Klasse::Reset => "DECUMA_RATE_RESET",
            Klasse::Mail => "DECUMA_RATE_MAIL",
            Klasse::Kontakt => "DECUMA_RATE_KONTAKT",
            Klasse::Api => "DECUMA_RATE_API",
            Klasse::Oauth => "DECUMA_RATE_OAUTH",
        }
    }

    /// The limit of the hosted edition when the operator sets none.
    fn gehostet(self) -> Limit {
        let (max, minuten) = match self {
            Klasse::Anmeldung => (10, 15),
            Klasse::Registrierung => (5, 60),
            Klasse::Reset => (5, 60),
            Klasse::Mail => (10, 60),
            Klasse::Kontakt => (5, 60),
            Klasse::Api => (600, 1),
            Klasse::Oauth => (20, 15),
        };
        Limit { max, minuten }
    }

    /// Whether a signed-in caller has a counter of their own (session or key), apart from the address.
    fn je_zugang(self) -> bool {
        matches!(self, Klasse::Mail | Klasse::Kontakt | Klasse::Api)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub max: u32,
    pub minuten: i64,
}

/// The limits in force; a class without an entry is unlimited.
#[derive(Clone, Debug, Default)]
pub struct Limits(HashMap<Klasse, Limit>);

impl Limits {
    pub fn aus_umgebung() -> Result<Self, String> {
        Self::aus(|k| std::env::var(k).ok())
    }

    pub fn aus(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let gehostet = get("DECUMA_EDITION").as_deref() == Some("gehostet");
        let mut m = HashMap::new();
        for k in Klasse::ALLE {
            let limit = match get(k.env()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
                None => gehostet.then(|| k.gehostet()),
                Some(v) if v == "off" => None,
                Some(v) => Some(
                    v.split_once('/')
                        .and_then(|(n, m)| {
                            Some(Limit {
                                max: n.parse().ok()?,
                                minuten: m.parse().ok()?,
                            })
                        })
                        .filter(|l| l.max > 0 && l.minuten > 0)
                        .ok_or(format!("{}: {v:?} is N/MINUTES (like 10/15) or off", k.env()))?,
                ),
            };
            m.extend(limit.map(|l| (k, l)));
        }
        Ok(Self(m))
    }

    pub fn setzen(&mut self, k: Klasse, l: Limit) {
        self.0.insert(k, l);
    }
}

/// Per class and caller: the start of the window and the calls inside it.
type Zaehler = HashMap<(Klasse, String), (DateTime<Utc>, u32)>;

/// Counters per class and caller: the start of the window and the calls inside it.
pub struct Begrenzer {
    limits: Limits,
    clock: Arc<dyn Clock>,
    zaehler: Mutex<Zaehler>,
    hash: RandomState,
}

/// Entries kept before expired ones are swept, and before the table is dropped.
const MAX_EINTRAEGE: usize = 50_000;

impl Begrenzer {
    pub fn neu(limits: Limits, clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self {
            limits,
            clock,
            zaehler: Mutex::default(),
            hash: RandomState::new(),
        })
    }

    /// Counts one call; `Err(seconds)` when the caller must wait that long.
    fn zaehlen(&self, k: Klasse, wer: &str) -> Result<(), i64> {
        let Some(l) = self.limits.0.get(&k) else { return Ok(()) };
        let jetzt = self.clock.now();
        let fenster = Duration::minutes(l.minuten);
        let mut z = self.zaehler.lock().unwrap();
        if z.len() > MAX_EINTRAEGE {
            let laengste = Duration::minutes(self.limits.0.values().map(|l| l.minuten).max().unwrap_or(0));
            z.retain(|_, (a, _)| *a + laengste > jetzt);
            // Only a flood of made-up callers gets here; forgetting beats locking real ones out.
            if z.len() > MAX_EINTRAEGE {
                z.clear();
            }
        }
        let e = z.entry((k, wer.to_string())).or_insert((jetzt, 0));
        if e.0 + fenster <= jetzt {
            *e = (jetzt, 0);
        }
        if e.1 >= l.max {
            return Err((e.0 + fenster - jetzt).num_seconds().max(1));
        }
        e.1 += 1;
        Ok(())
    }

    /// The classes a call falls in, with the counter each uses.
    fn zuordnen(&self, req: &Request) -> Vec<(Klasse, String)> {
        let pfad = req.uri().path();
        let bearer = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim);
        // The whole token, not its Mandant or Account part: whoever invents a token counts for
        // themselves and cannot use up the budget of the real one.
        let zugang = bearer.map(|t| format!("z:{:x}", self.hash.hash_one(t)));
        let adresse = || {
            let xff = req
                .headers()
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(|v| v.trim().to_string());
            let peer = req
                .extensions()
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0.ip().to_string());
            format!("a:{}", xff.or(peer).unwrap_or_default())
        };
        let mut v = vec![];
        if let Some(name) = pfad.strip_prefix("/v1/commands/") {
            let k = match name {
                "sitzung.anmelden" | "account.passwort_mit_wiederherstellungscode" => Some(Klasse::Anmeldung),
                "account.registrieren" => Some(Klasse::Registrierung),
                "account.passwort_vergessen" | "account.passwort_zuruecksetzen" => Some(Klasse::Reset),
                "account.email_bestaetigung_anfordern" | "zugriff.einladen" | "rechnung.senden" | "mahnung.senden" => {
                    Some(Klasse::Mail)
                }
                n if n.starts_with("kontakt.") || n.starts_with("done_for_you.") => Some(Klasse::Kontakt),
                _ => None,
            };
            if let Some(k) = k {
                let wer = if k.je_zugang() { zugang.clone() } else { None };
                v.push((k, wer.unwrap_or_else(adresse)));
            }
        }
        if matches!(pfad, "/oauth/authorize" | "/oauth/register") {
            v.push((Klasse::Oauth, adresse()));
        }
        if let Some(t) = bearer.filter(|t| (t.starts_with("dk.") && pfad.starts_with("/v1/")) || pfad == "/mcp") {
            v.push((Klasse::Api, format!("z:{:x}", self.hash.hash_one(t))));
        }
        v
    }
}

/// The refusal: `not_allowed` with the wait, HTTP 429 and `Retry-After`.
fn verweigert(sekunden: i64, sprache: Sprache) -> Response {
    let n = (sekunden + 59) / 60;
    let e = Error::new(Code::NotAllowed, "too many attempts")
        .de("Zu viele Versuche.")
        .next(format!("Try again in {n} minute{}.", if n == 1 { "" } else { "s" }))
        .next_de(format!(
            "Versuch es in {n} {} noch einmal.",
            if n == 1 { "Minute" } else { "Minuten" }
        ));
    let body = serde_json::json!({
        "type": "urn:decuma:problem:not_allowed",
        "title": "not allowed",
        "status": 429,
        "code": "not_allowed",
        "detail": e.detail(sprache),
        "next_step": e.next_step(sprache),
    });
    (
        StatusCode::TOO_MANY_REQUESTS,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/problem+json"),
            ),
            (header::RETRY_AFTER, HeaderValue::from(sekunden.max(1) as u64)),
        ],
        body.to_string(),
    )
        .into_response()
}

async fn pruefen(State(b): State<Arc<Begrenzer>>, req: Request, next: Next) -> Response {
    for (k, wer) in b.zuordnen(&req) {
        if let Err(s) = b.zaehlen(k, &wer) {
            let sprache = decuma_api::accept_language(req.headers()).unwrap_or_default();
            return verweigert(s, sprache);
        }
    }
    next.run(req).await
}

/// Puts the limiter in front of every route of `router`, the ones a build adds included.
pub fn begrenzen(router: Router, b: Arc<Begrenzer>) -> Router {
    router.layer(middleware::from_fn_with_state(b, pruefen))
}
