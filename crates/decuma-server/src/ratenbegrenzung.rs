//! Rate limiting: one mechanism in front of the whole router. Which calls count, and how many
//! per window, is configuration (`DECUMA_RATE_<KLASSE>=N/MINUTES` or `off`). The open edition
//! sets no limit unless the operator does; the hosted edition (`DECUMA_EDITION=gehostet`) has the
//! defaults below for every class the operator leaves unset.
//!
//! ponytail: counters live in this process (one server), fixed windows. A second process or a
//! smoother window means a shared store or a sliding log; neither is needed for one server.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::net::{IpAddr, SocketAddr};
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
    /// Commands that send e-mail: per signed-in caller, else per source address; a public one
    /// (`account.request_email_confirmation`) always per source address.
    Mail,
    /// Contact requests (public Commands): per source address.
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
            Klasse::Anmeldung => "DECUMA_RATE_SIGN_IN",
            Klasse::Registrierung => "DECUMA_RATE_REGISTRATION",
            Klasse::Reset => "DECUMA_RATE_RESET",
            Klasse::Mail => "DECUMA_RATE_MAIL",
            Klasse::Kontakt => "DECUMA_RATE_CONTACT",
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
        matches!(self, Klasse::Mail | Klasse::Api)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub max: u32,
    pub minuten: i64,
}

/// The limits in force (a class without an entry is unlimited), and the proxies whose
/// `X-Forwarded-For` names the caller (`DECUMA_TRUSTED_PROXIES`, CIDRs; loopback always).
#[derive(Clone, Debug, Default)]
pub struct Limits(HashMap<Klasse, Limit>, Vec<(IpAddr, u8)>);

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
        let proxies = decuma_arbeit::webhook::netze_lesen(&get("DECUMA_TRUSTED_PROXIES").unwrap_or_default())
            .map_err(|e| e.replace("DECUMA_WEBHOOK_ALLOWED_NETWORKS", "DECUMA_TRUSTED_PROXIES"))?;
        Ok(Self(m, proxies))
    }

    pub fn setzen(&mut self, k: Klasse, l: Limit) {
        self.0.insert(k, l);
    }
}

/// The caller's address: the peer, or, when the peer is loopback or a trusted proxy, the last
/// entry of `X-Forwarded-For` (the one that proxy added; earlier entries are the caller's own
/// words). None without connection information.
/// ponytail: one proxy hop; a chain of proxies would walk back while the hop is trusted.
pub fn adresse(peer: Option<IpAddr>, xff: Option<&str>, proxies: &[(IpAddr, u8)]) -> Option<IpAddr> {
    let peer = peer?;
    let vertraut = peer.is_loopback() || proxies.iter().any(|n| decuma_arbeit::webhook::im_netz(peer, *n));
    let letzter = xff
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse().ok());
    Some(if vertraut { letzter.unwrap_or(peer) } else { peer })
}

/// Per class and caller: the start of the window and the calls inside it.
type Zaehler = HashMap<Klasse, HashMap<String, (DateTime<Utc>, u32)>>;

/// Counters per class and caller: the start of the window and the calls inside it.
pub struct Begrenzer {
    limits: Limits,
    clock: Arc<dyn Clock>,
    zaehler: Mutex<Zaehler>,
    hash: RandomState,
}

/// Callers kept per class: beyond, expired ones go, then the oldest tenth of the class.
const MAX_EINTRAEGE: usize = 50_000;

/// Whether a bearer has the form of a token of this installation
/// (`<prefix>.<uuid>.<uuid>.<64 hex>`); only such a token gets a counter of its own.
fn token_form(t: &str) -> bool {
    ["ds", "dk", "do", "dr"]
        .iter()
        .find_map(|p| decuma_mandant::parse_token(t, p))
        .is_some_and(|(_, _, s)| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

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
        let mut alle = self.zaehler.lock().unwrap();
        let z = alle.entry(k).or_default();
        if z.len() >= MAX_EINTRAEGE && !z.contains_key(wer) {
            z.retain(|_, (a, _)| *a + fenster > jetzt);
            // Only a flood of new callers in this class gets here: its oldest tenth goes, the
            // other classes and the newer callers keep their counts.
            // ponytail: O(n) once per tenth of the table; a time-ordered index if floods are common.
            if z.len() >= MAX_EINTRAEGE {
                let mut aelteste: Vec<(DateTime<Utc>, String)> = z.iter().map(|(w, (a, _))| (*a, w.clone())).collect();
                let n = aelteste.len() / 10;
                aelteste.select_nth_unstable(n);
                for (_, w) in &aelteste[..n] {
                    z.remove(w);
                }
            }
        }
        let e = z.entry(wer.to_string()).or_insert((jetzt, 0));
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
        // themselves and cannot use up the budget of the real one. A bearer of another form
        // counts for its address.
        let zugang = bearer
            .filter(|t| token_form(t))
            .map(|t| format!("z:{:x}", self.hash.hash_one(t)));
        // `pruefen` has put the resolved address there.
        let adresse = || {
            let a = req.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok());
            format!("a:{}", a.unwrap_or_default())
        };
        let mut v = vec![];
        if let Some(name) = pfad.strip_prefix("/v1/commands/") {
            let k = match name {
                "session.sign_in" | "account.reset_password_with_recovery_code" | "session.confirm_second_factor" => {
                    Some(Klasse::Anmeldung)
                }
                "account.register" => Some(Klasse::Registrierung),
                "account.forgot_password" | "account.reset_password" => Some(Klasse::Reset),
                "account.request_email_confirmation" | "access.invite" | "invoice.send" | "dunning_notice.send" => {
                    Some(Klasse::Mail)
                }
                n if n.starts_with("kontakt.") || n.starts_with("done_for_you.") => Some(Klasse::Kontakt),
                _ => None,
            };
            if let Some(k) = k {
                let oeffentlich = name == "account.request_email_confirmation";
                // The step-up's code is guessed by whoever holds the session: it counts per session.
                let je_zugang = k.je_zugang() || name == "session.confirm_second_factor";
                let wer = if je_zugang && !oeffentlich {
                    zugang.clone()
                } else {
                    None
                };
                v.push((k, wer.unwrap_or_else(adresse)));
            }
        }
        if matches!(pfad, "/oauth/authorize" | "/oauth/register") {
            v.push((Klasse::Oauth, adresse()));
        }
        if let Some(t) = bearer.filter(|t| (t.starts_with("dk.") && pfad.starts_with("/v1/")) || pfad == "/mcp") {
            let wer = if token_form(t) {
                format!("z:{:x}", self.hash.hash_one(t))
            } else {
                adresse()
            };
            v.push((Klasse::Api, wer));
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

async fn pruefen(State(b): State<Arc<Begrenzer>>, mut req: Request, next: Next) -> Response {
    // Every later reader (the limiter, the sign-in throttle of auth) sees only the resolved address.
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    // Every line of the header, in order, as one list (RFC 9110 section 5.3): a proxy that adds a
    // line of its own instead of appending puts the hop it saw last.
    let xff = {
        let lines: Vec<&str> = req
            .headers()
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        (!lines.is_empty()).then(|| lines.join(", "))
    };
    let a = adresse(peer, xff.as_deref(), &b.limits.1);
    req.headers_mut().remove("x-forwarded-for");
    if let Some(v) = a.and_then(|a| HeaderValue::from_str(&a.to_string()).ok()) {
        req.headers_mut().insert("x-forwarded-for", v);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// X-Forwarded-For counts only from loopback or a configured proxy, and then its last hop.
    #[test]
    fn forwarded_for_only_from_a_trusted_proxy() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let proxy = [(ip("10.0.0.2"), 32)];
        let von = |peer: &str, xff: &str| adresse(Some(ip(peer)), Some(xff), &proxy).unwrap().to_string();
        assert_eq!(von("203.0.113.5", "198.51.100.1"), "203.0.113.5");
        assert_eq!(von("127.0.0.1", "6.6.6.6, 198.51.100.1"), "198.51.100.1");
        assert_eq!(von("10.0.0.2", "6.6.6.6, 198.51.100.1"), "198.51.100.1");
        assert_eq!(von("10.0.0.3", "198.51.100.1"), "10.0.0.3");
        assert_eq!(von("127.0.0.1", "kein-ip"), "127.0.0.1");
        assert_eq!(adresse(None, Some("198.51.100.1"), &proxy), None);
    }

    /// A flood of made-up callers in one class never frees a caller refused in another.
    #[test]
    fn a_flood_never_frees_a_refused_caller() {
        let mut l = Limits::default();
        l.setzen(Klasse::Anmeldung, Limit { max: 1, minuten: 15 });
        l.setzen(Klasse::Api, Limit { max: 600, minuten: 1 });
        let clock = Arc::new(decuma_core::SettableClock::new("2026-03-02T09:00:00Z".parse().unwrap()));
        let b = Begrenzer::neu(l, clock);
        assert!(b.zaehlen(Klasse::Anmeldung, "a:203.0.113.9").is_ok());
        assert!(b.zaehlen(Klasse::Anmeldung, "a:203.0.113.9").is_err());
        for n in 0..=MAX_EINTRAEGE {
            assert!(b.zaehlen(Klasse::Api, &format!("z:{n}")).is_ok());
        }
        assert!(b.zaehlen(Klasse::Anmeldung, "a:203.0.113.9").is_err());
    }
}
