//! The REST API, generated from the registry: `POST /v1/commands/{name}` and
//! `POST /v1/queries/{name}`, the OpenAPI 3.1 document at `GET /v1/openapi.json`, and one error
//! format (problem details) with stable codes. There is no route per Command.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use decuma_commands::{Actor, BoxFuture, Call, Code, Entry, Error, Executor, Kind, Registry, Scope, Target};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Header carrying the idempotency key of a Command.
pub const IDEMPOTENCY_KEY: &str = "idempotency-key";
/// Header naming the Mandant a session acts on (an API-Schlüssel is bound to its own).
pub const MANDANT_HEADER: &str = "decuma-mandant";

/// Who calls, on what, with which session, from where.
pub struct Caller {
    pub actor: Actor,
    pub target: Target,
    pub session: Option<decuma_core::Uuid>,
    pub address: Option<String>,
}

/// Turns a request into a [`Caller`]: sessions and API-Schlüssel in the binary, a test hook in tests.
pub trait Authenticate: Send + Sync {
    fn authenticate<'a>(&'a self, headers: &'a HeaderMap, entry: &'a Entry) -> BoxFuture<'a, Result<Caller, Error>>;
}

/// Accepts nobody: every call that needs credentials is answered `not_authenticated`.
pub struct Nobody;

impl Authenticate for Nobody {
    fn authenticate<'a>(&'a self, _: &'a HeaderMap, _: &'a Entry) -> BoxFuture<'a, Result<Caller, Error>> {
        Box::pin(async { Err(Error::new(Code::NotAuthenticated, "no credentials")) })
    }
}

#[derive(Clone)]
pub struct Api {
    pub exec: Executor,
    pub auth: Arc<dyn Authenticate>,
}

pub fn router(api: Api) -> Router {
    Router::new()
        .route("/v1/commands/{name}", post(command))
        .route("/v1/queries/{name}", post(query))
        .route("/v1/openapi.json", get(openapi_route))
        .with_state(api)
}

/// The request body of every Command and query.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    #[serde(default = "empty")]
    payload: Value,
    #[serde(default)]
    begruendung: Option<String>,
}

fn empty() -> Value {
    json!({})
}

pub fn status(code: Code) -> StatusCode {
    match code {
        Code::Validation => StatusCode::UNPROCESSABLE_ENTITY,
        Code::NotAuthenticated => StatusCode::UNAUTHORIZED,
        // Nothing was executed; the code tells a refusal from a confirmation a human can give.
        Code::NotAllowed | Code::NeedsHuman => StatusCode::FORBIDDEN,
        Code::UnknownCommand | Code::NotFound => StatusCode::NOT_FOUND,
        Code::IdempotencyConflict | Code::Conflict => StatusCode::CONFLICT,
        Code::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

/// RFC 9457 problem details with the stable code.
pub fn problem(e: &Error) -> Response {
    let s = status(e.code);
    let body = json!({
        "type": format!("urn:decuma:problem:{}", e.code.as_str()),
        "title": e.code.as_str().replace('_', " "),
        "status": s.as_u16(),
        "code": e.code.as_str(),
        "detail": e.message,
        "next_step": e.next_step(),
    });
    (
        s,
        [(header::CONTENT_TYPE, "application/problem+json")],
        body.to_string(),
    )
        .into_response()
}

async fn command(State(api): State<Api>, Path(name): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    handle(api, Kind::Command, name, headers, body).await
}

async fn query(State(api): State<Api>, Path(name): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    handle(api, Kind::Query, name, headers, body).await
}

async fn handle(api: Api, kind: Kind, name: String, headers: HeaderMap, body: Bytes) -> Response {
    match call(&api, kind, name, &headers, &body).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => problem(&e),
    }
}

async fn call(api: &Api, kind: Kind, name: String, headers: &HeaderMap, body: &[u8]) -> Result<Value, Error> {
    let entry = api
        .exec
        .registry
        .get(&name)
        .filter(|e| e.kind == kind)
        .ok_or_else(|| Error::new(Code::UnknownCommand, format!("unknown: {name}")))?;
    let envelope: Envelope = if body.is_empty() {
        Envelope {
            payload: empty(),
            begruendung: None,
        }
    } else {
        serde_json::from_slice(body).map_err(|e| Error::new(Code::Validation, format!("request body: {e}")))?
    };
    let caller = if entry.scope == Scope::Installation {
        Caller {
            actor: Actor::Anonymous,
            target: Target::Installation,
            session: None,
            address: None,
        }
    } else {
        api.auth.authenticate(headers, entry).await?
    };
    let idempotency_key = headers
        .get(IDEMPOTENCY_KEY)
        .map(|v| v.to_str().map(str::to_string))
        .transpose()
        .map_err(|_| Error::new(Code::Validation, "idempotency key is not visible ASCII"))?;
    let call = Call {
        actor: caller.actor,
        session: caller.session,
        address: caller.address,
        target: caller.target,
        name,
        payload: envelope.payload,
        idempotency_key,
        begruendung: envelope.begruendung,
    };
    match kind {
        Kind::Command => api.exec.execute(call).await,
        Kind::Query => api.exec.query(call).await,
    }
}

async fn openapi_route(State(api): State<Api>) -> Json<Value> {
    Json(openapi(&api.exec.registry))
}

pub fn path(e: &Entry) -> String {
    match e.kind {
        Kind::Command => format!("/v1/commands/{}", e.name),
        Kind::Query => format!("/v1/queries/{}", e.name),
    }
}

/// The OpenAPI 3.1 document of a registry. Deterministic, so that the committed copy can be compared.
pub fn openapi(registry: &Registry) -> Value {
    let mut g = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.definitions_path = "/components/schemas".into())
        .into_generator();
    let mut paths = Map::new();
    for e in registry.iter() {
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
            json!([{}, { "bearer": [] }])
        } else {
            json!([{ "bearer": [] }])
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
                "freigabeklasse": e.freigabeklasse,
                "idempotent": e.idempotent,
                "humanInhaberOnly": e.human_inhaber_only,
                "flag": e.flag,
            },
            "requestBody": { "required": false, "content": { "application/json": { "schema": {
                "type": "object", "additionalProperties": false,
                "properties": { "payload": payload, "begruendung": { "type": "string", "description": "Why the Actor issues this; stored in the Command-Log." } }
            } } } },
            "responses": {
                "200": { "description": "Result", "content": { "application/json": { "schema": output } } },
                "default": { "description": "Problem", "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } }
            }
        });
        paths.insert(path(e), json!({ "post": op }));
    }
    let mut schemas = g.take_definitions(true);
    schemas.insert(
        "Problem".into(),
        json!({
            "type": "object",
            "required": ["type", "title", "status", "code"],
            "properties": {
                "type": { "type": "string" }, "title": { "type": "string" }, "status": { "type": "integer" },
                "code": { "type": "string", "enum": ["validation", "not_authenticated", "not_allowed", "needs_human", "unknown_command", "idempotency_conflict", "not_found", "conflict", "internal"] },
                "detail": { "type": "string", "description": "What is wrong." },
                "next_step": { "type": "string", "description": "What to do next." }
            }
        }),
    );
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Decuma API",
            "version": env!("CARGO_PKG_VERSION"),
            "license": { "name": "Apache-2.0", "identifier": "Apache-2.0" },
            "description": "Generated from the command registry. Every change of state is a Command; queries read. Errors are problem details with a stable code."
        },
        "paths": paths,
        "components": {
            "schemas": schemas,
            "securitySchemes": { "bearer": { "type": "http", "scheme": "bearer", "description": "A session token or an API-Schlüssel." } }
        }
    })
}
