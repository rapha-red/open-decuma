//! Decuma as its own OAuth 2.1 authorization server for the remote MCP endpoint (ADR 0046):
//! authorization code with PKCE (S256 only), public clients only, refresh tokens rotated.
//! Clients identify by a Client ID Metadata Document (an https URL) or register themselves
//! (RFC 7591). A grant is an API-Schlüssel of the person who consented, for the one Mandant
//! they chose, with the Freigabeklassen they chose: same Freigaberichtlinie, revoked like any
//! key under Konto > Schnittstellen. Codes and tokens are stored as hashes only.

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Scope, Sprache};
use decuma_core::{MandantId, Uuid};
use decuma_mandant::{parse_token, random_secret, sha256, token};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::App;

const CODE_GUELTIG_MINUTEN: i64 = 5;
const ACCESS_GUELTIG_MINUTEN: i64 = 60;
const REFRESH_GUELTIG_TAGE: i64 = 30;

/// The scopes: `lesen` (queries, always granted) and one per Freigabeklasse a connected app may
/// get. Filing never: the Freigabe of a Meldung stays a person's.
pub const SCOPES: &[&str] = &[
    "lesen",
    "ledger_write",
    "money",
    "external_communication",
    "bulk_correction",
    "submission",
    "administration",
];

fn klasse(s: &str) -> Option<Freigabeklasse> {
    serde_json::from_value(json!(s))
        .ok()
        // The Freigabe and deciding for the person are granted by the Inhaber himself, never to an app.
        .filter(|k| !matches!(k, Freigabeklasse::Filing | Freigabeklasse::Decision))
}

pub(crate) fn basis(app: &App) -> String {
    app.exec
        .services
        .get::<decuma_mandant::Einstellungen>()
        .map_or("http://127.0.0.1:8080".into(), |e| e.basis().to_string())
}

/// The address of the MCP endpoint: the `resource` of the tokens (RFC 8707).
pub(crate) fn resource(basis: &str) -> String {
    format!("{basis}/mcp")
}

/// Whether a client means this endpoint: the query of the address it connects with (`?areas=`) is
/// no part of the resource; a fragment never is one (RFC 8707 section 2), and no
/// address holds a control character (a NUL could not be logged).
fn is_resource(r: &str, basis: &str) -> bool {
    !r.contains(|c: char| c == '#' || c.is_control())
        && r.split('?').next().unwrap_or_default().trim_end_matches('/') == resource(basis)
}

// ---------- clients ----------

#[derive(Clone)]
pub struct Klient {
    pub name: String,
    pub redirect_uris: Vec<String>,
}

fn ungueltig(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Validation, en).de(de)
}

/// The client of a `client_id`: its Client ID Metadata Document (an URL, fetched through the
/// outbound check of webhooks: public addresses only, no redirects, 5 s, 64 KB; kept for
/// `DOKUMENT_MINUTEN`), else a row of `oauth_client`.
pub async fn klient(
    db: &mut PgConnection,
    netz: &decuma_arbeit::webhook::Netz,
    client_id: &str,
    now: DateTime<Utc>,
) -> Result<Klient, Error> {
    if client_id.starts_with("https://") || client_id.starts_with("http://") {
        return metadokument(netz, client_id, now).await;
    }
    let id: Uuid = client_id
        .parse()
        .map_err(|_| ungueltig("unknown client_id", "Unbekannte client_id."))?;
    let row: Option<(String, Vec<String>)> =
        sqlx::query_as("select client_name, redirect_uris from oauth_client where client_id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?;
    let (name, redirect_uris) = row.ok_or_else(|| ungueltig("unknown client_id", "Unbekannte client_id."))?;
    Ok(Klient { name, redirect_uris })
}

/// How long a fetched Client ID Metadata Document is used without fetching it again.
const DOKUMENT_MINUTEN: i64 = 10;

type Dokumente = std::sync::Mutex<HashMap<String, (DateTime<Utc>, Klient)>>;

/// Fetched documents by URL, so that one connection (authorize, consent screen, consent) fetches
/// once and nobody makes this server fetch a page on every call.
// ponytail: per process and never larger than 1000 entries (cleared then); a shared cache only
// with more than one server.
static DOKUMENTE: std::sync::LazyLock<Dokumente> = std::sync::LazyLock::new(Default::default);

async fn metadokument(
    netz: &decuma_arbeit::webhook::Netz,
    client_id: &str,
    now: DateTime<Utc>,
) -> Result<Klient, Error> {
    if let Some((bis, k)) = DOKUMENTE.lock().unwrap().get(client_id)
        && *bis > now
    {
        return Ok(k.clone());
    }
    // The reason stays in the log: it would tell a caller about this server's network.
    let k = dokument_laden(netz, client_id).await.map_err(|e| {
        tracing::warn!(client_id, error = %e, "client metadata document");
        ungueltig(
            "the app's client metadata could not be loaded or are invalid",
            "Die Angaben der App (client_id) lassen sich nicht laden oder sind ungültig.",
        )
    })?;
    let mut d = DOKUMENTE.lock().unwrap();
    if d.len() >= 1000 {
        d.clear();
    }
    d.insert(
        client_id.to_string(),
        (now + Duration::minutes(DOKUMENT_MINUTEN), k.clone()),
    );
    Ok(k)
}

async fn dokument_laden(netz: &decuma_arbeit::webhook::Netz, client_id: &str) -> Result<Klient, String> {
    let (u, addr) = decuma_arbeit::webhook::ziel(netz, client_id)
        .await
        .map_err(|e| e.message)?;
    if u.path() == "/" || u.fragment().is_some() {
        return Err("a client_id URL needs a path and no fragment".into());
    }
    let host = u.host_str().unwrap_or_default().to_string();
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5))
        .resolve(&host, addr)
        .build()
        .map_err(|e| e.to_string())?;
    let mut res = http
        .get(u)
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("HTTP {}", res.status().as_u16()));
    }
    let mut body = Vec::new();
    while let Some(c) = res.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&c);
        if body.len() > 64 * 1024 {
            return Err("larger than 64 KB".into());
        }
    }
    let doc: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    if doc["client_id"].as_str() != Some(client_id) {
        return Err("client_id differs from the document's URL".into());
    }
    // Public clients only: this server keeps no client keys.
    if doc["token_endpoint_auth_method"].as_str().is_some_and(|m| m != "none") {
        return Err("only token_endpoint_auth_method none is supported".into());
    }
    let redirect_uris: Vec<String> = doc["redirect_uris"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default();
    if redirect_uris.is_empty() || !redirect_uris.iter().all(|u| redirect_erlaubt(u)) {
        return Err("redirect_uris must be https or http on a loopback address".into());
    }
    let name = doc["client_name"]
        .as_str()
        .map_or(host, |n| n.chars().take(100).collect());
    Ok(Klient { name, redirect_uris })
}

/// A redirect address a client may name: https, or http on a loopback address; no fragment, at
/// most 2000 characters. The same rule for registered clients and metadata documents.
fn redirect_erlaubt(u: &str) -> bool {
    u.len() <= 2000
        && reqwest::Url::parse(u).is_ok_and(|x| (x.scheme() == "https" || loopback(&x)) && x.fragment().is_none())
}

fn loopback(u: &reqwest::Url) -> bool {
    u.scheme() == "http" && matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

/// Exact match; a loopback redirect of a native app matches on any port (RFC 8252 section 7.3).
pub fn redirect_passt(registriert: &[String], gegeben: &str) -> bool {
    let Ok(g) = reqwest::Url::parse(gegeben) else {
        return false;
    };
    registriert.iter().any(|r| {
        r == gegeben
            || reqwest::Url::parse(r).is_ok_and(|r| {
                loopback(&r)
                    && loopback(&g)
                    && r.host_str() == g.host_str()
                    && r.path() == g.path()
                    && r.query() == g.query()
            })
    })
}

// ---------- the authorization request ----------

/// The parameters of an authorization request, as the client sent them to /oauth/authorize.
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Anfrage {
    pub client_id: String,
    pub redirect_uri: String,
    #[serde(default)]
    pub response_type: Option<String>,
    #[serde(default)]
    pub code_challenge: Option<String>,
    #[serde(default)]
    pub code_challenge_method: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub resource: Option<String>,
}

/// The redirect back to the client with these query parameters (and `state` and `iss`).
fn zurueck(a: &Anfrage, iss: &str, params: &[(&str, &str)]) -> String {
    let mut u = reqwest::Url::parse(&a.redirect_uri).expect("checked before");
    {
        let mut q = u.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
        if let Some(s) = &a.state {
            q.append_pair("state", s);
        }
        q.append_pair("iss", iss);
    }
    u.to_string()
}

/// The Freigabeklassen the request asks for: those named in `scope`, all when it names none.
fn angefragt(a: &Anfrage) -> Vec<Freigabeklasse> {
    a.scope
        .as_deref()
        .unwrap_or(&SCOPES.join(" "))
        .split_whitespace()
        .filter_map(klasse)
        .collect()
}

/// Whether OAuth is on; refuses otherwise.
fn an(ctx: &Ctx) -> Result<(), Error> {
    match ctx.services.get::<crate::Mcp>().map(|m| *m) {
        Ok(crate::Mcp::Oauth) => Ok(()),
        _ => Err(
            Error::new(Code::NotFound, "this installation connects no apps over OAuth")
                .de("Diese Installation verbindet keine Apps über OAuth."),
        ),
    }
}

/// Checks the client, its redirect address and the request. An error is never sent to the
/// redirect address: anyone can register one, so that would make this an open redirector
/// (RFC 9700 section 4.11.2).
async fn pruefen(
    db: &mut PgConnection,
    netz: &decuma_arbeit::webhook::Netz,
    basis: &str,
    a: &Anfrage,
    now: DateTime<Utc>,
) -> Result<Klient, Error> {
    let k = klient(db, netz, &a.client_id, now).await?;
    if !redirect_passt(&k.redirect_uris, &a.redirect_uri) {
        return Err(ungueltig(
            "redirect_uri is not registered for this client",
            "Die redirect_uri ist für diese App nicht hinterlegt.",
        ));
    }
    if a.response_type.as_deref() != Some("code") {
        return Err(ungueltig("response_type must be code", "response_type muss code sein."));
    }
    if a.code_challenge.as_deref().is_none_or(|c| c.len() < 43) || a.code_challenge_method.as_deref() != Some("S256") {
        return Err(ungueltig(
            "PKCE with code_challenge_method S256 is required",
            "PKCE mit S256 ist Pflicht.",
        ));
    }
    if a.resource.as_deref().is_some_and(|r| !is_resource(r, basis)) {
        return Err(ungueltig("unknown resource", "Unbekannte resource."));
    }
    Ok(k)
}

fn netz(ctx: &Ctx) -> Result<std::sync::Arc<decuma_arbeit::webhook::Netz>, Error> {
    ctx.services.get::<decuma_arbeit::webhook::Netz>()
}

fn basis_ctx(ctx: &Ctx) -> Result<String, Error> {
    Ok(ctx.services.get::<decuma_mandant::Einstellungen>()?.basis().to_string())
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AnfrageInfo {
    pub client_name: String,
    pub client_id: String,
    /// The host the app's Client ID Metadata Document came from, which vouches for the name; null
    /// for an app that registered itself, whose name nobody vouches for.
    pub client_host: Option<String>,
    /// The host the browser returns to after consent.
    pub redirect_host: String,
    /// Only a program on this computer receives the answer (loopback): any local program could.
    pub nur_lokal: bool,
    /// The Freigabeklassen the app asks for; reading is always included.
    #[serde(rename = "requested")]
    pub angefragt: Vec<Freigabeklasse>,
    /// Where the browser goes when the person declines.
    pub ablehnen: String,
}

/// Query: what an app asks for, for the consent screen.
pub struct Ansehen;

impl Command for Ansehen {
    const NAME: &'static str = "oauth.request";
    const DESCRIPTION: &'static str =
        "Check an app's request to connect over OAuth and say who asks for what (the consent screen).";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    type Payload = Anfrage;
    type Output = AnfrageInfo;
    async fn handle(a: Anfrage, ctx: &mut Ctx) -> Result<AnfrageInfo, Error> {
        an(ctx)?;
        let (netz, basis, now) = (netz(ctx)?, basis_ctx(ctx)?, ctx.now);
        let k = pruefen(ctx.db(), &netz, &basis, &a, now).await?;
        let u = reqwest::Url::parse(&a.redirect_uri).expect("checked");
        Ok(AnfrageInfo {
            client_name: k.name,
            client_host: reqwest::Url::parse(&a.client_id)
                .ok()
                .and_then(|u| u.host_str().map(String::from)),
            client_id: a.client_id.clone(),
            redirect_host: u.host_str().unwrap_or_default().into(),
            nur_lokal: loopback(&u),
            angefragt: angefragt(&a),
            ablehnen: zurueck(&a, &basis, &[("error", "access_denied")]),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZustimmenPayload {
    pub anfrage: Anfrage,
    /// What the app may do on its own on this Mandant; reading is always included.
    #[serde(rename = "approval_classes")]
    pub freigabeklassen: Vec<Freigabeklasse>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Weiterleitung {
    /// The address the browser goes to: the app's redirect with the authorization code.
    pub weiterleitung: String,
}

/// Command: a person connects an app to this Mandant. Critical like creating an API-Schlüssel
/// (second factor, a person only, within the person's capabilities).
pub struct Zustimmen;

impl Command for Zustimmen {
    const NAME: &'static str = "oauth.consent";
    const DESCRIPTION: &'static str = "Connect an app to this Mandant over OAuth with the chosen Freigabeklassen; it acts as an API-Schlüssel of yours.";
    const FUER_TEAM: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const SECRET: &'static [&'static str] = &["weiterleitung"];
    type Payload = ZustimmenPayload;
    type Output = Weiterleitung;
    async fn handle(p: ZustimmenPayload, ctx: &mut Ctx) -> Result<Weiterleitung, Error> {
        an(ctx)?;
        let (netz, basis, now) = (netz(ctx)?, basis_ctx(ctx)?, ctx.now);
        let a = p.anfrage;
        let k = pruefen(ctx.db(), &netz, &basis, &a, now).await?;
        let erlaubt = angefragt(&a);
        if let Some(x) = p.freigabeklassen.iter().find(|k| !erlaubt.contains(k)) {
            return Err(Error::new(
                Code::Validation,
                format!("the app did not ask for \"{}\"", x.bezeichnung(Sprache::En)),
            )
            .de(format!("Die App hat „{}“ nicht angefragt.", x.bezeichnung(Sprache::De))));
        }
        let (schluessel, _) = decuma_mandant::schluessel::anlegen(
            &decuma_mandant::schluessel::AnlegenPayload {
                bezeichnung: k.name,
                freigabeklassen: p.freigabeklassen,
                gueltig_bis: None,
            },
            Some(&a.client_id),
            ctx,
        )
        .await?;
        sqlx::query("update oauth_client set verbunden_am = $2 where client_id::text = $1 and verbunden_am is null")
            .bind(&a.client_id)
            .bind(now)
            .execute(ctx.db())
            .await?;
        abgelaufene_loeschen(ctx.db(), now).await?;
        let mandant = ctx.target.id();
        let (id, secret) = (Uuid::new_v4(), random_secret());
        sqlx::query(
            "insert into oauth_token (mandant_id, id, schluessel_id, art, token_hash, client_id, laeuft_ab_am,
                                      redirect_uri, code_challenge, resource)
             values ($1, $2, $3, 'code', $4, $5, $6, $7, $8, $9)",
        )
        .bind(mandant)
        .bind(id)
        .bind(schluessel)
        .bind(sha256(secret.as_bytes()))
        .bind(&a.client_id)
        .bind(ctx.now + Duration::minutes(CODE_GUELTIG_MINUTEN))
        .bind(&a.redirect_uri)
        .bind(&a.code_challenge)
        // The checked address, never the caller's text.
        .bind(a.resource.as_ref().map(|_| resource(&basis)))
        .execute(ctx.db())
        .await?;
        let code = token("dc", mandant, id, &secret);
        Ok(Weiterleitung {
            weiterleitung: zurueck(&a, &basis, &[("code", &code)]),
        })
    }
}

// ---------- HTTP endpoints ----------

pub(crate) fn routes(app: App) -> Router {
    Router::new()
        .route("/.well-known/oauth-authorization-server", get(metadaten))
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/token", post(token_route))
        .route("/oauth/register", post(register))
        .route("/oauth/revoke", post(revoke))
        .with_state(app)
}

/// RFC 9728: the MCP endpoint names this installation as its authorization server.
pub(crate) fn resource_metadaten(basis: &str) -> Value {
    json!({
        "resource": resource(basis),
        "authorization_servers": [basis],
        "scopes_supported": SCOPES,
        "bearer_methods_supported": ["header"],
        "resource_name": "Decuma",
    })
}

async fn metadaten(State(app): State<App>) -> Json<Value> {
    let b = basis(&app);
    Json(json!({
        "issuer": b,
        "authorization_endpoint": format!("{b}/oauth/authorize"),
        "token_endpoint": format!("{b}/oauth/token"),
        "registration_endpoint": format!("{b}/oauth/register"),
        "revocation_endpoint": format!("{b}/oauth/revoke"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": SCOPES,
        "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    }))
}

fn text(status: StatusCode, t: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        t.to_string(),
    )
        .into_response()
}

fn netz_app(app: &App) -> std::sync::Arc<decuma_arbeit::webhook::Netz> {
    app.exec
        .services
        .get::<decuma_arbeit::webhook::Netz>()
        .unwrap_or_default()
}

/// Checks the request and hands it to the consent screen of the app (sign-in with the second
/// factor first, as everywhere). Every error stays on this page.
async fn authorize(State(app): State<App>, Query(q): Query<HashMap<String, String>>) -> Response {
    let a: Anfrage = match serde_json::from_value(json!(q)) {
        Ok(a) => a,
        Err(e) => return text(StatusCode::BAD_REQUEST, &format!("invalid request: {e}")),
    };
    let b = basis(&app);
    let mut db = match app.exec.pool.acquire().await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "oauth authorize");
            return text(StatusCode::INTERNAL_SERVER_ERROR, "server error");
        }
    };
    if let Err(e) = pruefen(&mut db, &netz_app(&app), &b, &a, app.exec.clock.now()).await {
        return text(StatusCode::BAD_REQUEST, e.texte(decuma_commands::Sprache::En, false).0);
    }
    let query = serde_urlencoded(&a);
    (
        StatusCode::FOUND,
        [(header::LOCATION, format!("{b}/#/verbinden?{query}"))],
    )
        .into_response()
}

fn serde_urlencoded(a: &Anfrage) -> String {
    let mut u = reqwest::Url::parse("http://x/").expect("static");
    {
        let mut q = u.query_pairs_mut();
        if let Value::Object(m) = json!(a) {
            for (k, v) in m {
                if let Some(v) = v.as_str() {
                    q.append_pair(&k, v);
                }
            }
        }
    }
    u.query().unwrap_or_default().to_string()
}

fn oauth_fehler(status: StatusCode, error: &str, beschreibung: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": error, "error_description": beschreibung })),
    )
        .into_response()
}

fn grant_fehler(beschreibung: &str) -> Response {
    oauth_fehler(StatusCode::BAD_REQUEST, "invalid_grant", beschreibung)
}

/// PKCE S256 (RFC 7636 section 4.6).
pub fn pkce_passt(verifier: &str, challenge: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha256(verifier.as_bytes())) == challenge
}

type TokenZeile = (
    Uuid,
    String,
    Vec<u8>,
    String,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
);

async fn token_route(State(app): State<App>, Form(f): Form<HashMap<String, String>>) -> Response {
    let g = |k: &str| f.get(k).map(String::as_str).unwrap_or_default();
    let (prefix, art) = match g("grant_type") {
        "authorization_code" => ("dc", "code"),
        "refresh_token" => ("dr", "refresh"),
        _ => {
            return oauth_fehler(
                StatusCode::BAD_REQUEST,
                "unsupported_grant_type",
                "authorization_code or refresh_token",
            );
        }
    };
    let wert = if art == "code" { g("code") } else { g("refresh_token") };
    let Some((mandant, id, secret)) = parse_token(wert, prefix) else {
        return grant_fehler("unknown code or token");
    };
    let now = app.exec.clock.now();
    let result: Result<Response, Error> = async {
        let mut tx = decuma_store::begin_mandant(&app.exec.pool, MandantId(mandant))
            .await
            .map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        let row: Option<TokenZeile> = sqlx::query_as(
            "select t.schluessel_id, t.art, t.token_hash, t.client_id, t.laeuft_ab_am, t.verbraucht_am,
                    t.redirect_uri, t.code_challenge, t.resource, k.widerrufen_am is null
             from oauth_token t join api_schluessel k on k.id = t.schluessel_id where t.id = $1 for update of t",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((schluessel, row_art, hash, client_id, bis, verbraucht, redirect_uri, challenge, _, aktiv)) = row
        else {
            return Ok(grant_fehler("unknown code or token"));
        };
        if row_art != art || hash != sha256(secret.as_bytes()) {
            return Ok(grant_fehler("unknown code or token"));
        }
        if verbraucht.is_some() {
            // A code or refresh token used twice: someone else holds it. The grant ends.
            widerrufen(&mut tx, schluessel, now).await?;
            tx.commit().await?;
            return Ok(grant_fehler("already used; the connection is revoked"));
        }
        if !aktiv || bis <= now {
            return Ok(grant_fehler("expired or revoked"));
        }
        if g("client_id") != client_id {
            return Ok(grant_fehler("client_id does not match"));
        }
        if art == "code" {
            if Some(g("redirect_uri")) != redirect_uri.as_deref() {
                return Ok(grant_fehler("redirect_uri does not match"));
            }
            if !pkce_passt(g("code_verifier"), challenge.as_deref().unwrap_or_default()) {
                return Ok(grant_fehler("code_verifier does not match"));
            }
            if f.get("resource").is_some_and(|r| !is_resource(r, &basis(&app))) {
                return Ok(oauth_fehler(
                    StatusCode::BAD_REQUEST,
                    "invalid_target",
                    "unknown resource",
                ));
            }
        }
        sqlx::query("update oauth_token set verbraucht_am = $2 where id = $1")
            .bind(id)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        abgelaufene_loeschen(&mut tx, now).await?;
        let neu = |art: &'static str, bis: DateTime<Utc>| {
            let (id, secret) = (Uuid::new_v4(), random_secret());
            (art, id, secret, bis)
        };
        let access = neu("access", now + Duration::minutes(ACCESS_GUELTIG_MINUTEN));
        let refresh = neu("refresh", now + Duration::days(REFRESH_GUELTIG_TAGE));
        for (art, tid, secret, bis) in [&access, &refresh] {
            sqlx::query(
                "insert into oauth_token (mandant_id, id, schluessel_id, art, token_hash, client_id, laeuft_ab_am)
                 values ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind(mandant)
            .bind(tid)
            .bind(schluessel)
            .bind(art)
            .bind(sha256(secret.as_bytes()))
            .bind(&client_id)
            .bind(bis)
            .execute(&mut *tx)
            .await?;
        }
        let klassen: Vec<String> =
            sqlx::query_scalar("select unnest(freigabeklassen) from api_schluessel where id = $1")
                .bind(schluessel)
                .fetch_all(&mut *tx)
                .await?;
        tx.commit().await?;
        let scope = std::iter::once("lesen".to_string())
            .chain(klassen)
            .collect::<Vec<_>>()
            .join(" ");
        Ok((
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "access_token": token("do", mandant, access.1, &access.2),
                "token_type": "Bearer",
                "expires_in": ACCESS_GUELTIG_MINUTEN * 60,
                "refresh_token": token("dr", mandant, refresh.1, &refresh.2),
                "scope": scope,
            })),
        )
            .into_response())
    }
    .await;
    result.unwrap_or_else(|e| {
        tracing::error!(error = %e.message, "oauth token");
        oauth_fehler(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "")
    })
}

/// Expired codes and tokens of the Mandant go whenever it issues new ones (like download
/// references). A used code or refresh token stays until it expires, so a second use is caught.
// ponytail: swept per Mandant on issue; a Mandant that never issues again keeps its last rows.
// A sweep over all Mandanten only if that ever matters.
async fn abgelaufene_loeschen(db: &mut PgConnection, now: DateTime<Utc>) -> Result<(), sqlx::Error> {
    sqlx::query("delete from oauth_token where laeuft_ab_am <= $1")
        .bind(now)
        .execute(db)
        .await
        .map(|_| ())
}

/// Programs that registered themselves and never connected go a day later (anyone may register).
/// Part of the instance clock (`takt`).
pub(crate) async fn klienten_aufraeumen(app: &App) {
    let r = sqlx::query("delete from oauth_client where verbunden_am is null and erstellt_am <= $1")
        .bind(app.exec.clock.now() - Duration::days(1))
        .execute(&app.exec.pool)
        .await;
    if let Err(e) = r {
        tracing::error!(error = %e, "oauth client sweep");
    }
}

async fn widerrufen(db: &mut PgConnection, schluessel: Uuid, now: DateTime<Utc>) -> Result<(), sqlx::Error> {
    sqlx::query("update api_schluessel set widerrufen_am = $2 where id = $1 and widerrufen_am is null")
        .bind(schluessel)
        .bind(now)
        .execute(db)
        .await
        .map(|_| ())
}

/// RFC 7009: revoking an access or refresh token ends the whole connection. Always 200.
async fn revoke(State(app): State<App>, Form(f): Form<HashMap<String, String>>) -> Response {
    let t = f.get("token").map(String::as_str).unwrap_or_default();
    if let Some((mandant, id, secret)) = parse_token(t, "do").or_else(|| parse_token(t, "dr")) {
        let r: Result<(), Error> = async {
            let mut tx = decuma_store::begin_mandant(&app.exec.pool, MandantId(mandant))
                .await
                .map_err(|e| Error::new(Code::Internal, e.to_string()))?;
            let k: Option<Uuid> =
                sqlx::query_scalar("select schluessel_id from oauth_token where id = $1 and token_hash = $2")
                    .bind(id)
                    .bind(sha256(secret.as_bytes()))
                    .fetch_optional(&mut *tx)
                    .await?;
            if let Some(k) = k {
                widerrufen(&mut tx, k, app.exec.clock.now()).await?;
            }
            tx.commit().await?;
            Ok(())
        }
        .await;
        if let Err(e) = r {
            tracing::error!(error = %e.message, "oauth revoke");
        }
    }
    StatusCode::OK.into_response()
}

/// RFC 7591, for clients without a Client ID Metadata Document. Public clients only; redirect
/// addresses must be https or a loopback address.
async fn register(State(app): State<App>, Json(b): Json<Value>) -> Response {
    let fehler = |t: &str| oauth_fehler(StatusCode::BAD_REQUEST, "invalid_client_metadata", t);
    let uris: Vec<String> = b["redirect_uris"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
        .unwrap_or_default();
    if uris.is_empty() || uris.len() > 10 {
        return oauth_fehler(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "one to ten redirect_uris",
        );
    }
    for u in &uris {
        if !redirect_erlaubt(u) {
            return oauth_fehler(
                StatusCode::BAD_REQUEST,
                "invalid_redirect_uri",
                "redirect_uris must be https or http on a loopback address, at most 2000 characters",
            );
        }
    }
    if b["token_endpoint_auth_method"].as_str().is_some_and(|m| m != "none") {
        return fehler("only token_endpoint_auth_method none (public clients)");
    }
    let name: String = b["client_name"].as_str().unwrap_or("App").chars().take(100).collect();
    let id = Uuid::new_v4();
    let now = app.exec.clock.now();
    let r = sqlx::query(
        "insert into oauth_client (client_id, client_name, redirect_uris, erstellt_am) values ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(&name)
    .bind(&uris)
    .bind(now)
    .execute(&app.exec.pool)
    .await;
    if let Err(e) = r {
        tracing::error!(error = %e, "oauth register");
        return oauth_fehler(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "");
    }
    (
        StatusCode::CREATED,
        Json(json!({
            "client_id": id.to_string(),
            "client_id_issued_at": now.timestamp(),
            "client_name": name,
            "redirect_uris": uris,
            "token_endpoint_auth_method": "none",
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The resource is this endpoint, byte for byte, but for a trailing slash and the query.
    #[test]
    fn a_resource_is_the_endpoint_of_this_installation() {
        let is = |r: &str| is_resource(r, "https://x.example");
        for r in ["", "/", "?areas=bank", "/?areas=bank", "?@evil/mcp", "??a", "?%00"] {
            assert!(is(&format!("https://x.example/mcp{r}")), "{r}");
        }
        for r in [
            "",
            "https://evil.example/mcp",
            "https://evil.example/mcp?areas=bank",
            "https://evil.example/?https://x.example/mcp",
            "https://x.example.evil.example/mcp",
            "https://x.example@evil/mcp",
            "https://x.example:444/mcp",
            "http://x.example/mcp",
            "https://X.example/mcp",
            "https://x.example/mcp@evil",
            "https://x.example/mcp2",
            "https://x.example/other/mcp",
            "https://x.example?/mcp",
            "https://x.example/mcp%3Fareas=bank",
            "https://x.example/mcp#f",
            "https://x.example/mcp?areas=bank#f",
            "https://x.example/mcp?\0",
        ] {
            assert!(!is(r), "{r}");
        }
    }

    #[test]
    fn redirect_matches_exactly_or_on_any_loopback_port() {
        let r = vec![
            "https://app.example/cb".to_string(),
            "http://127.0.0.1/callback".to_string(),
        ];
        assert!(redirect_passt(&r, "https://app.example/cb"));
        assert!(!redirect_passt(&r, "https://app.example/cb/"));
        assert!(!redirect_passt(&r, "https://app.example/cb?x=1"));
        assert!(redirect_passt(&r, "http://127.0.0.1:53111/callback"));
        assert!(!redirect_passt(&r, "http://127.0.0.1:53111/other"));
        assert!(!redirect_passt(&r, "http://localhost:53111/callback"));
        assert!(!redirect_passt(&r, "https://evil.example/cb"));
    }
}
