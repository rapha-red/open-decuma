//! The remote MCP endpoint `/mcp`: MCP over Streamable HTTP (revision 2026-07-28, and the
//! handshake revisions for older clients), without sessions. The same tools as `decuma mcp`
//! (crate decuma-mcp), executed in process with the caller's API-Schlüssel or the access token of
//! an app connected over OAuth; every call goes through the executor like a REST call.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use decuma_cli::Problem;
use decuma_commands::area::Area;
use decuma_commands::{BoxFuture, Call, Error, Kind, Sprache, Target};
use decuma_mcp::fehler;
use serde_json::{Value, json};

use crate::{App, Mcp, oauth};

pub(crate) fn routes(app: App, mcp: Mcp) -> Router {
    let mut r = Router::new().route(
        "/mcp",
        post(endpunkt)
            .get(nicht_erlaubt)
            .delete(nicht_erlaubt)
            .layer(DefaultBodyLimit::max(decuma_api::BODY_LIMIT)),
    );
    if mcp == Mcp::Oauth {
        r = r
            .route("/.well-known/oauth-protected-resource", get(resource_metadaten))
            .route("/.well-known/oauth-protected-resource/mcp", get(resource_metadaten));
    }
    let r = r.with_state(app.clone());
    if mcp == Mcp::Oauth {
        r.merge(oauth::routes(app))
    } else {
        r
    }
}

/// No stream to open and no session to end (revision 2026-07-28).
async fn nicht_erlaubt() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response()
}

async fn resource_metadaten(State(app): State<App>) -> Json<Value> {
    Json(oauth::resource_metadaten(&oauth::basis(&app)))
}

fn zugang(app: &App) -> decuma_mandant::Zugang {
    decuma_mandant::Zugang {
        pool: app.exec.pool.clone(),
        clock: app.exec.clock.clone(),
    }
}

fn rpc_fehler(status: StatusCode, id: &Value, code: i64, message: &str) -> Response {
    (
        status,
        Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })),
    )
        .into_response()
}

/// `Mcp-Name` may carry `=?base64?…?=`.
fn dekodiert(v: &str) -> Option<String> {
    match v.strip_prefix("=?base64?").and_then(|x| x.strip_suffix("?=")) {
        Some(b) => String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b).ok()?).ok(),
        None => Some(v.to_string()),
    }
}

async fn endpunkt(
    State(app): State<App>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let basis = oauth::basis(&app);
    // DNS rebinding: a browser page of another origin is refused.
    if let Some(o) = headers.get(header::ORIGIN)
        && reqwest::Url::parse(&basis)
            .ok()
            .map(|u| u.origin().ascii_serialization())
            .as_deref()
            != o.to_str().ok()
    {
        return rpc_fehler(
            StatusCode::FORBIDDEN,
            &Value::Null,
            fehler::INVALID_REQUEST,
            "origin not allowed",
        );
    }
    let oauth_an = app.exec.services.get::<Mcp>().is_ok_and(|m| *m == Mcp::Oauth);
    if let Err(e) = zugang(&app).mcp(&headers, decuma_commands::Scope::Mandant).await {
        let challenge = if oauth_an {
            format!(r#"Bearer resource_metadata="{basis}/.well-known/oauth-protected-resource/mcp""#)
        } else {
            r#"Bearer realm="decuma""#.to_string()
        };
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, HeaderValue::from_str(&challenge).expect("ascii"))],
            Json(json!({ "code": e.code.as_str(), "detail": e.detail(Sprache::En), "next_step": e.next_step(Sprache::En) })),
        )
            .into_response();
    }
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return rpc_fehler(StatusCode::BAD_REQUEST, &Value::Null, fehler::PARSE, &e.to_string()),
    };
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    if !msg.is_object() || msg.get("method").is_none() {
        return rpc_fehler(
            StatusCode::BAD_REQUEST,
            &id,
            fehler::INVALID_REQUEST,
            "one JSON-RPC request or notification per POST",
        );
    }
    // The areas the client chose for its tool list (`/mcp?areas=books,bank`).
    let areas = query.iter().filter(|(k, _)| k == "areas").map(|(_, v)| v.as_str());
    let areas = match Area::read(&areas.collect::<Vec<_>>().join(",")) {
        Ok(a) => a,
        Err(unknown) => {
            let message = format!("unknown area {unknown}; areas takes a comma list of {}", Area::names());
            return rpc_fehler(StatusCode::BAD_REQUEST, &id, fehler::INVALID_PARAMS, &message);
        }
    };
    let modern = decuma_mcp::version(&msg).map(String::from);
    if let Some(v) = &modern {
        // The mirrored headers must say what the body says.
        let h = |n: &str| headers.get(n).and_then(|x| x.to_str().ok());
        let name = msg["params"]["name"].as_str();
        let falsch = if h("mcp-protocol-version") != Some(v.as_str()) {
            Some("MCP-Protocol-Version")
        } else if h("mcp-method") != msg["method"].as_str() {
            Some("Mcp-Method")
        } else if msg["method"] == "tools/call" && h("mcp-name").and_then(dekodiert).as_deref() != name {
            Some("Mcp-Name")
        } else {
            None
        };
        if let Some(f) = falsch {
            return rpc_fehler(
                StatusCode::BAD_REQUEST,
                &id,
                fehler::HEADER_MISMATCH,
                &format!("Header mismatch: {f} is missing or differs from the body"),
            );
        }
    }
    let sprache = decuma_api::accept_language(&headers).unwrap_or(Sprache::En);
    let ruf = InProzess {
        app: &app,
        headers: &headers,
        sprache,
    };
    let Some(antwort) = decuma_mcp::handle_in(&app.exec.registry, &ruf, &msg, &areas).await else {
        return StatusCode::ACCEPTED.into_response();
    };
    let status = match antwort["error"]["code"].as_i64() {
        Some(fehler::UNSUPPORTED_VERSION | fehler::HEADER_MISMATCH) => StatusCode::BAD_REQUEST,
        Some(fehler::INVALID_PARAMS) if modern.is_some() => StatusCode::BAD_REQUEST,
        Some(fehler::METHOD_NOT_FOUND) if modern.is_some() => StatusCode::NOT_FOUND,
        _ => StatusCode::OK,
    };
    (status, Json(antwort)).into_response()
}

/// A tool call through the executor, as the caller of this request.
struct InProzess<'a> {
    app: &'a App,
    headers: &'a HeaderMap,
    sprache: Sprache,
}

impl decuma_mcp::Ruf for InProzess<'_> {
    fn rufen<'a>(
        &'a self,
        kind: Kind,
        name: &'a str,
        payload: Value,
        begruendung: Option<String>,
        idempotency_key: Option<String>,
        origin: Option<Value>,
        dry_run: bool,
    ) -> BoxFuture<'a, Result<Value, Problem>> {
        Box::pin(async move {
            let s = self.sprache;
            let problem = |e: Error| {
                let (detail, next_step) = e.texte(s, false);
                Problem {
                    code: e.code.as_str().into(),
                    detail: detail.into(),
                    // As REST: the Command the next step names (api-run M2: /mcp dropped it).
                    body: json!({ "code": e.code.as_str(), "detail": detail, "next_step": next_step, "next_command": e.next_command(), "retry_payload": e.retry_payload }),
                }
            };
            let scope = self
                .app
                .exec
                .registry
                .get(name)
                .map_or(decuma_commands::Scope::Mandant, |e| e.scope);
            // An installation query runs as over REST (anonymous, public data), but here only for a
            // valid credential of a program.
            let installation = scope == decuma_commands::Scope::Installation;
            let scope = if installation {
                decuma_commands::Scope::Mandant
            } else {
                scope
            };
            let origin = origin
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| problem(decuma_commands::aus_serde(e)))?;
            let idempotency_key = idempotency_key
                .as_deref()
                .map(decuma_api::idempotency_key_text)
                .transpose()
                .map_err(problem)?;
            let caller = zugang(self.app).mcp(self.headers, scope).await.map_err(problem)?;
            let call = Call {
                actor: if installation {
                    decuma_commands::Actor::Anonymous
                } else {
                    caller.actor
                },
                session: None,
                address: caller.address,
                sprache: s,
                target: if installation {
                    Target::Installation
                } else {
                    caller.target
                },
                name: name.into(),
                payload,
                idempotency_key,
                begruendung,
                origin,
            };
            match kind {
                Kind::Command if dry_run => self.app.exec.dry_run(call).await,
                Kind::Command => self.app.exec.execute(call).await,
                Kind::Query => self.app.exec.query(call).await,
            }
            .map_err(problem)
        })
    }
    fn hides<'a>(&'a self, name: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let Ok(h) = self.app.exec.services.get::<decuma_commands::HiddenEntries>() else {
                return false;
            };
            if !h.0.hides(name) {
                return false;
            }
            match zugang(self.app)
                .mcp(self.headers, decuma_commands::Scope::Mandant)
                .await
            {
                Ok(c) => !h.0.admits(&self.app.exec.pool, &c.actor).await,
                Err(_) => true,
            }
        })
    }
}
