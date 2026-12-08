//! The REST API, generated from the registry: `POST /v1/commands/{name}` and
//! `POST /v1/queries/{name}`, the OpenAPI 3.1 document at `GET /v1/openapi.json`, and one error
//! format (problem details) with stable codes. There is no route per Command.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use decuma_commands::{Actor, BoxFuture, Call, Code, Entry, Error, Executor, Kind, Registry, Scope, Sprache, Target};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Header carrying the idempotency key of a Command.
pub const IDEMPOTENCY_KEY: &str = "idempotency-key";
/// Header naming the Mandant a session acts on (an API-Schlüssel is bound to its own).
pub const MANDANT_HEADER: &str = "decuma-mandant";
/// Header the web app sends with every request; the session cookie counts only with it, so a
/// foreign page cannot make the browser send a Command with the cookie (CSRF).
pub const CLIENT_HEADER: &str = "x-decuma-client";
/// The session cookie of the web app.
pub const SESSION_COOKIE: &str = "decuma_sitzung";

/// Whether the request comes from the web app (`X-Decuma-Client: web`).
pub fn is_web(headers: &HeaderMap) -> bool {
    headers.get(CLIENT_HEADER).is_some_and(|v| v == "web")
}

/// The session cookie, if the request comes from the web app.
pub fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    if !is_web(headers) {
        return None;
    }
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(SESSION_COOKIE)?.strip_prefix('='))
}

/// The language the request asks for with `Accept-Language`.
pub fn accept_language(headers: &HeaderMap) -> Option<Sprache> {
    headers
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .and_then(Sprache::from_accept_language)
}

/// Who calls, on what, with which session, from where, in which stored language.
pub struct Caller {
    pub actor: Actor,
    pub target: Target,
    pub session: Option<decuma_core::Uuid>,
    pub address: Option<String>,
    /// The language stored for the Account, used when the request names none.
    pub sprache: Option<Sprache>,
}

/// Turns a request into a [`Caller`] for a call in `scope`: sessions and API-Schlüssel in the
/// binary, a test hook in tests. `public` admits a call without credentials.
pub trait Authenticate: Send + Sync {
    fn authenticate<'a>(
        &'a self,
        headers: &'a HeaderMap,
        scope: Scope,
        public: bool,
    ) -> BoxFuture<'a, Result<Caller, Error>>;
}

/// Accepts nobody: every call that needs credentials is answered `not_authenticated`.
pub struct Nobody;

impl Authenticate for Nobody {
    fn authenticate<'a>(&'a self, _: &'a HeaderMap, _: Scope, _: bool) -> BoxFuture<'a, Result<Caller, Error>> {
        Box::pin(async {
            Err(Error::new(Code::NotAuthenticated, "no credentials")
                .de("Melde dich an oder gib einen API-Schlüssel an."))
        })
    }
}

#[derive(Clone)]
pub struct Api {
    pub exec: Executor,
    pub auth: Arc<dyn Authenticate>,
    /// The `Secure` attribute of the session cookie; off only under `decuma dev`, which serves
    /// plain http on 127.0.0.1.
    pub secure_cookie: bool,
}

/// The body limit of Commands and queries: a file of 25 MB as base64 with room to spare.
pub const BODY_LIMIT: usize = 40 * 1024 * 1024;

pub fn router(api: Api) -> Router {
    Router::new()
        .route("/v1/commands/{name}", post(command).fallback(nur_post))
        .route("/v1/queries/{name}", post(query).fallback(nur_post))
        .route("/v1/openapi.json", get(openapi_route))
        // A file sent base64 inside a Command (file.store from CLI, MCP or an agent).
        .layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(api)
}

/// The request body of every Command and query.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    #[serde(default = "empty")]
    payload: Value,
    #[serde(default)]
    #[serde(rename = "rationale")]
    begruendung: Option<String>,
    #[serde(default)]
    origin: Option<decuma_commands::Origin>,
    /// A Command only: run it as a dry run ([`decuma_commands::Executor::dry_run`]).
    #[serde(default)]
    dry_run: bool,
}

fn empty() -> Value {
    json!({})
}

pub fn status(code: Code) -> StatusCode {
    match code {
        Code::Validation => StatusCode::UNPROCESSABLE_ENTITY,
        Code::NotAuthenticated => StatusCode::UNAUTHORIZED,
        // Nothing was executed; the code tells a refusal from a confirmation a human can give.
        Code::NotAllowed | Code::NeedsHuman | Code::SecondFactorRequired => StatusCode::FORBIDDEN,
        Code::UnknownCommand | Code::NotFound => StatusCode::NOT_FOUND,
        Code::IdempotencyConflict | Code::Conflict => StatusCode::CONFLICT,
        // Senders of webhooks and programs try again by themselves.
        Code::Busy => StatusCode::SERVICE_UNAVAILABLE,
        Code::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// RFC 9457 problem details with the stable code, in the caller's language; plain words for a
/// person in the web app (`web`, [`Error::texte`]).
pub fn problem(e: &Error, sprache: Sprache, web: bool) -> Response {
    let s = status(e.code);
    let (detail, next_step) = e.texte(sprache, web);
    let body = json!({
        "type": format!("urn:decuma:problem:{}", e.code.as_str()),
        "title": e.code.as_str().replace('_', " "),
        "status": s.as_u16(),
        "code": e.code.as_str(),
        "detail": detail,
        "next_step": next_step,
        "next_command": e.next_command(),
        "retry_payload": e.retry_payload,
    });
    let mut r = (
        s,
        [(header::CONTENT_TYPE, "application/problem+json")],
        body.to_string(),
    )
        .into_response();
    if e.code == Code::Busy {
        r.headers_mut()
            .insert(header::RETRY_AFTER, header::HeaderValue::from_static("60"));
    }
    r
}

/// Another method than POST on a Command or query.
async fn nur_post(Path(name): Path<String>, headers: HeaderMap) -> Response {
    let e = Error::new(Code::Validation, format!("{name} is called with POST, not with another method"))
        .de(format!("{name} wird mit POST aufgerufen, nicht mit einer anderen Methode."))
        .next("POST a JSON body {\"payload\": {...}} (or no body) with Authorization: Bearer <token> to this path; the operations are listed in /v1/openapi.json.")
        .next_de("Sende per POST einen JSON-Body {\"payload\": {...}} (oder keinen) mit Authorization: Bearer <Token> an diesen Pfad; die Operationen stehen in /v1/openapi.json.");
    let (detail, next_step) = e.texte(accept_language(&headers).unwrap_or_default(), is_web(&headers));
    let body = json!({
        "type": "urn:decuma:problem:validation", "title": "validation", "status": 405, "code": "validation",
        "detail": detail, "next_step": next_step, "next_command": null,
    });
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [
            (header::CONTENT_TYPE, "application/problem+json"),
            (header::ALLOW, "POST"),
        ],
        body.to_string(),
    )
        .into_response()
}

/// A name that does not exist as this kind: the other kind's path when it exists there,
/// otherwise the names of the same area; never a hidden entry.
fn unbekannt(api: &Api, kind: Kind, name: &str) -> Error {
    let registry = &api.exec.registry;
    let hidden = hidden(api);
    let versteckt = |n: &str| hidden.as_ref().is_some_and(|h| h.0.hides(n));
    if let Some(other) = registry.get(name).filter(|_| !versteckt(name)) {
        let (art, art_de) = match other.kind {
            Kind::Command => ("a Command", "ein Command"),
            Kind::Query => ("a query", "eine Abfrage"),
        };
        return Error::new(Code::UnknownCommand, format!("{name} is {art}: POST {}", path(other)))
            .de(format!("{name} ist {art_de}: POST {}", path(other)))
            .next(format!("Call POST {}.", path(other)))
            .next_de(format!("Rufe POST {} auf.", path(other)));
    }
    let bereich = name.split('.').next().unwrap_or(name);
    let aehnlich: Vec<&str> = registry
        .iter()
        .filter(|e| e.kind == kind && e.name.split('.').next() == Some(bereich) && !versteckt(e.name))
        .map(|e| e.name)
        .take(12)
        .collect();
    let e =
        Error::new(Code::UnknownCommand, format!("unknown: {name}")).de(format!("Diesen Befehl gibt es nicht: {name}"));
    if aehnlich.is_empty() {
        return e;
    }
    let liste = aehnlich.join(", ");
    e.next(format!(
        "Did you mean one of {liste}? Everything is listed in /v1/openapi.json."
    ))
    .next_de(format!("Meintest du {liste}? Alles steht in /v1/openapi.json."))
}

async fn command(State(api): State<Api>, Path(name): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    handle(api, Kind::Command, name, headers, body).await
}

async fn query(State(api): State<Api>, Path(name): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    handle(api, Kind::Query, name, headers, body).await
}

/// Commands after which the session of a browser is gone: the cookie is cleared.
const ENDS_SESSION: &[&str] = &[
    "session.sign_out",
    "session.end_all",
    "account.delete",
    "account.reset_password",
];

/// SameSite=Lax, not Strict: some browsers withhold a Strict cookie from every request of a page
/// they did not open by a direct navigation (a restored tab, the return from a bank), and the app
/// would read that as signed out. Lax admits no foreign request either: the cookie counts only
/// with `X-Decuma-Client`, which no foreign page can set (no CORS).
fn cookie(api: &Api, value: &str, max_age: i64) -> HeaderValue {
    let secure = if api.secure_cookie { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={value}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}{secure}"
    ))
    .expect("cookie is visible ASCII")
}

async fn handle(api: Api, kind: Kind, name: String, headers: HeaderMap, body: Bytes) -> Response {
    let (result, sprache) = call(&api, kind, &name, &headers, &body).await;
    let mut v = match result {
        Ok(v) => v,
        Err(e) => return problem(&e, sprache, is_web(&headers)),
    };
    let mut set_cookie = None;
    if kind == Kind::Command && is_web(&headers) {
        if name == "session.sign_in"
            && let Some(Value::String(token)) = v.as_object_mut().and_then(|m| m.remove("token"))
        {
            // The browser keeps the token where scripts cannot read it, as long as the session can
            // live at most; the server ends it earlier when it is not used.
            let bis = v["ends_at_latest"]
                .as_str()
                .and_then(|t| t.parse::<chrono::DateTime<chrono::Utc>>().ok());
            let max_age = bis.map_or(0, |b| (b - api.exec.clock.now()).num_seconds().max(0));
            set_cookie = Some(cookie(&api, &token, max_age));
        } else if ENDS_SESSION.contains(&name.as_str()) {
            set_cookie = Some(cookie(&api, "", 0));
        }
    }
    let mut response = Json(v).into_response();
    if let Some(c) = set_cookie {
        response.headers_mut().insert(header::SET_COOKIE, c);
    }
    response
}

/// Runs the call; returns its result and the language to answer in.
async fn call(api: &Api, kind: Kind, name: &str, headers: &HeaderMap, body: &[u8]) -> (Result<Value, Error>, Sprache) {
    let asked = accept_language(headers);
    let mut sprache = asked.unwrap_or_default();
    let result = async {
        let entry = api
            .exec
            .registry
            .get(name)
            .filter(|e| e.kind == kind)
            .ok_or_else(|| unbekannt(api, kind, name))?;
        // A hidden entry exists only for the callers its hook admits: to anyone else, signed out
        // included, it answers as an unknown name, before its body is read.
        let vorab = match hidden(api) {
            Some(h) if h.0.hides(name) => match api.auth.authenticate(headers, entry.scope, entry.public).await {
                Ok(c) if h.0.admits(&api.exec.pool, &c.actor).await => Some(c),
                _ => return Err(unbekannt(api, kind, name)),
            },
            _ => None,
        };
        let envelope: Envelope = if body.is_empty() {
            Envelope {
                payload: empty(),
                begruendung: None,
                origin: None,
                dry_run: false,
            }
        } else {
            serde_json::from_slice(body).map_err(|e| {
                let unknown = e.to_string().contains("unknown field");
                let e = decuma_commands::aus_serde(e);
                if !unknown {
                    return e;
                }
                // The most common first mistake: the payload's fields at the top of the body.
                e.next(format!(
                    "The body is {{\"payload\": {{...}}, \"rationale\": \"...\"}}: put the fields of {name} under \"payload\"."
                ))
                .next_de(format!(
                    "Der Body ist {{\"payload\": {{...}}, \"rationale\": \"...\"}}: die Felder von {name} gehören unter \"payload\"."
                ))
            })?
        };
        let caller = if let Some(c) = vorab {
            c
        } else if entry.scope == Scope::Installation {
            Caller {
                actor: Actor::Anonymous,
                target: Target::Installation,
                session: None,
                address: None,
                sprache: None,
            }
        } else {
            api.auth.authenticate(headers, entry.scope, entry.public).await?
        };
        sprache = asked.or(caller.sprache).unwrap_or_default();
        let idempotency_key = headers.get(IDEMPOTENCY_KEY).map(idempotency_key).transpose()?;
        let call = Call {
            actor: caller.actor,
            session: caller.session,
            address: caller.address,
            sprache,
            target: caller.target,
            name: name.to_string(),
            payload: envelope.payload,
            idempotency_key,
            begruendung: envelope.begruendung,
            origin: envelope.origin,
        };
        match kind {
            Kind::Command if envelope.dry_run => api.exec.dry_run(call).await,
            Kind::Command => api.exec.execute(call).await,
            Kind::Query if envelope.dry_run => Err(Error::new(Code::Validation, "a query has no dry run: it changes nothing")
                .de("Eine Abfrage hat keinen Probelauf: sie ändert nichts.")
                .next("Send the query without dry_run.")
                .next_de("Sende die Abfrage ohne dry_run.")),
            Kind::Query => api.exec.query(call).await,
        }
    }
    .await;
    (result, sprache)
}

/// The Idempotency-Key header: 1 to 255 visible ASCII characters (https://decuma.de/en/docs/developers/sdks, Idempotency).
pub fn idempotency_key(v: &HeaderValue) -> Result<String, Error> {
    idempotency_key_text(&String::from_utf8_lossy(v.as_bytes()))
}

/// [`idempotency_key`] of a key given as text (the MCP argument `idempotency_key`), by the same rule.
pub fn idempotency_key_text(k: &str) -> Result<String, Error> {
    // What a header value reads as text (HeaderValue::to_str): visible ASCII, space and tab.
    let visible = k.bytes().all(|b| b == b'\t' || (b' '..=b'~').contains(&b));
    let (en, de) = match visible.then_some(k) {
        None => (
            "the Idempotency-Key header holds characters other than visible ASCII".to_string(),
            "Der Header Idempotency-Key enthält andere Zeichen als sichtbare ASCII-Zeichen.".to_string(),
        ),
        Some(k) if k.trim().is_empty() => (
            "the Idempotency-Key header is empty".into(),
            "Der Header Idempotency-Key ist leer.".into(),
        ),
        Some(k) if k.len() > 255 => (
            format!("the Idempotency-Key header has {} characters; at most 255", k.len()),
            format!("Der Header Idempotency-Key hat {} Zeichen; höchstens 255.", k.len()),
        ),
        Some(k) => return Ok(k.to_string()),
    };
    Err(Error::new(Code::Validation, en)
        .de(de)
        .next("Send an Idempotency-Key of 1 to 255 visible ASCII characters, such as a UUID or an id of the work (a Beleg hash, a bank transaction id).")
        .next_de("Sende einen Idempotency-Key aus 1 bis 255 sichtbaren ASCII-Zeichen, etwa eine UUID oder eine Id der Arbeit (Hash eines Belegs, Id eines Bankumsatzes)."))
}

async fn openapi_route(State(api): State<Api>) -> Json<Value> {
    let hidden = hidden(&api);
    Json(openapi_without(&api.exec.registry, |name| {
        hidden.as_ref().is_some_and(|h| h.0.hides(name))
    }))
}

/// The installation's hook of hidden entries, if it has one.
fn hidden(api: &Api) -> Option<Arc<decuma_commands::HiddenEntries>> {
    api.exec.services.get::<decuma_commands::HiddenEntries>().ok()
}

/// The fields of a request body; a Command a signed-in caller sends also takes `dry_run`.
fn body_properties(e: &Entry, payload: Value, origin: &Value) -> Value {
    let mut p = json!({ "payload": payload, "rationale": { "type": "string", "description": "Why the Actor issues this; stored in the Command-Log." }, "origin": origin });
    if e.kind == Kind::Command && e.scope != Scope::Installation && !e.public {
        p["dry_run"] = json!({ "type": "boolean", "default": false,
            "description": "Dry run: the checks of executing, then the handler in a transaction that is always rolled back; nothing is logged, sent or kept. The answer is then a BefehlPruefung (as command.check) with the handler's result as `output`, not the result below." });
    }
    p
}

pub fn path(e: &Entry) -> String {
    match e.kind {
        Kind::Command => format!("/v1/commands/{}", e.name),
        Kind::Query => format!("/v1/queries/{}", e.name),
    }
}

/// The OpenAPI 3.1 document of a registry. Deterministic, so that the committed copy can be compared.
pub fn openapi(registry: &Registry) -> Value {
    openapi_without(registry, |_| false)
}

/// The OpenAPI document without the entries `skip` names (hidden ones).
fn openapi_without(registry: &Registry, skip: impl Fn(&str) -> bool) -> Value {
    let mut g = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.definitions_path = "/components/schemas".into())
        .into_generator();
    let mut paths = Map::new();
    let origin = g.subschema_for::<decuma_commands::Origin>().to_value();
    for e in registry.iter().filter(|e| !skip(e.name)) {
        let payload = (e.payload_schema)(&mut g);
        let output = (e.output_schema)(&mut g);
        let mut parameters = vec![];
        if e.idempotent {
            parameters.push(json!({
                "name": "Idempotency-Key", "in": "header", "required": false, "schema": { "type": "string" },
                "description": "A repeated key returns the first result without running the Command again."
            }));
        }
        if e.scope == Scope::Mandant {
            parameters.push(json!({
                "name": "Decuma-Mandant", "in": "header", "required": false, "schema": { "type": "string", "format": "uuid" },
                "description": "The Mandant a session acts on; an API-Schlüssel is bound to its own."
            }));
        }
        let security = if e.scope == Scope::Installation || e.public {
            json!([{}, { "bearer": [] }, { "cookie": [] }])
        } else {
            json!([{ "bearer": [] }, { "cookie": [] }])
        };
        let op = json!({
            "operationId": e.name,
            "summary": e.description,
            "tags": [e.name.split('.').next().unwrap_or(e.name)],
            "security": security,
            "parameters": parameters,
            "x-decuma": {
                "kind": e.kind,
                "scope": e.scope,
                "approvalClass": e.freigabeklasse,
                "idempotent": e.idempotent,
                "humanOwnerOnly": e.human_inhaber_only,
                "secondFactor": e.zweiter_faktor || e.step_up,
                "flag": e.flag,
            },
            "requestBody": { "required": false, "content": { "application/json": { "schema": {
                "type": "object", "additionalProperties": false,
                "properties": body_properties(e, payload.to_value(), &origin)
            } } } },
            "responses": {
                "200": { "description": "Result", "content": { "application/json": { "schema": output } } },
                "default": { "description": "Problem", "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } }
            }
        });
        paths.insert(path(e), json!({ "post": op }));
    }
    let mandant_header = json!({ "name": "Decuma-Mandant", "in": "header", "required": false, "schema": { "type": "string", "format": "uuid" },
        "description": "The Mandant a session acts on; an API-Schlüssel is bound to its own." });
    paths.insert(
        "/v1/files".into(),
        json!({ "post": {
            "operationId": "dateien.hochladen",
            "summary": "Store one file unchanged in the Belegablage, the raw bytes as the body and its media type as Content-Type (runs and logs file.store). Returns its SHA-256 for beleg.deliver. CLI: decuma file.store --media-type application/pdf --content @rechnung.pdf",
            "tags": ["dateien"],
            "security": [{ "bearer": [] }, { "cookie": [] }],
            "parameters": [
                { "name": "Idempotency-Key", "in": "header", "required": false, "schema": { "type": "string" },
                  "description": "A repeated key returns the first result without running the Command again." },
                mandant_header
            ],
            "requestBody": { "required": true, "content": { "*/*": { "schema": { "type": "string", "contentMediaType": "application/octet-stream" } } } },
            "responses": {
                "200": { "description": "Stored", "content": { "application/json": { "schema": { "type": "object", "required": ["hash", "size", "media_type"], "properties": { "hash": { "type": "string", "description": "SHA-256 of the content, hex: the page reference of beleg.deliver." }, "size": { "type": "integer" }, "media_type": { "type": "string" } } } } } },
                "default": { "description": "Problem", "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } }
            }
        } }),
    );
    paths.insert(
        "/v1/files/{ref}".into(),
        json!({ "get": {
            "operationId": "dateien.laden",
            "summary": "Download a stored file of the Mandant by its SHA-256 (verified against it), or a file reference returned by a Command (the export of a Mandant; valid for a short time and only for the session or API-Schlüssel that asked for it). CLI: decuma download <ref> --to <path>",
            "tags": ["files"],
            "security": [{ "bearer": [] }, { "cookie": [] }],
            "parameters": [
                { "name": "ref", "in": "path", "required": true, "schema": { "type": "string" } },
                mandant_header
            ],
            "responses": {
                "200": { "description": "The file, streamed", "content": { "application/octet-stream": { "schema": { "type": "string", "contentMediaType": "application/octet-stream" } } } },
                "default": { "description": "Problem", "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } }
            }
        } }),
    );
    let mut schemas = g.take_definitions(true);
    // The refusal schema of every route: a type of the registry with the same name would be replaced
    // silently (train34); a programming error of the build, caught by the surfaces suite.
    assert!(
        !schemas.contains_key("Problem"),
        "a type of the registry is named Problem, the refusal schema of every route: name it with #[schemars(rename = \"..\")]"
    );
    schemas.insert(
        "Problem".into(),
        json!({
            "type": "object",
            "required": ["type", "title", "status", "code"],
            "properties": {
                "type": { "type": "string" }, "title": { "type": "string" }, "status": { "type": "integer" },
                "code": { "type": "string", "enum": ["validation", "not_authenticated", "not_allowed", "needs_human", "second_factor_required", "unknown_command", "idempotency_conflict", "not_found", "conflict", "busy", "internal"] },
                "detail": { "type": "string", "description": "What is wrong." },
                "next_step": { "type": "string", "description": "What to do next." },
                "next_command": { "type": ["string", "null"], "description": "The Command the next step names, whatever the language of next_step." },
                "retry_payload": { "type": ["object", "null"], "description": "Fields that complete the refused call when the refusal carries a proposal: merged into its payload, the same call goes through." }
            }
        }),
    );
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Decuma API",
            "version": env!("CARGO_PKG_VERSION"),
            "license": { "name": "Apache-2.0", "identifier": "Apache-2.0" },
            "description": "Generated from the command registry. Every change of state is a Command; queries read. Errors are problem details with a stable code. Accept-Language (de or en) chooses the language of detail, next_step and warnings."
        },
        "paths": paths,
        "components": {
            "schemas": schemas,
            "securitySchemes": {
                "bearer": { "type": "http", "scheme": "bearer", "description": "A session token or an API-Schlüssel." },
                "cookie": { "type": "apiKey", "in": "cookie", "name": SESSION_COOKIE, "description": "The session of the web app, set by session.sign_in with the header X-Decuma-Client: web; counts only on requests that carry that header." }
            }
        }
    })
}
