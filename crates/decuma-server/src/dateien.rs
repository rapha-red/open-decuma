//! The file routes of a Beleg: `POST /v1/files` stores the raw bytes of one file through the
//! Command `file.store` (so the upload is logged like any Command), `GET /v1/files/{hash}`
//! serves a stored file of the Mandant with its hash verified. The one documented exception to
//! "every route comes from the registry" (ADR 0024): a multipart or base64 body would make the
//! browser and every client encode what is already bytes.

use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use decuma_commands::{Call, Code, Error, Scope, Target};
use decuma_ports::LesungFake;

use crate::App;

fn sprache(headers: &HeaderMap) -> decuma_commands::Sprache {
    decuma_api::accept_language(headers).unwrap_or_default()
}

/// `POST /v1/files`: one file as the body, its media type as `Content-Type`.
pub async fn hochladen(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Response {
    let caller = match app.auth.authenticate(&headers, Scope::Mandant, false).await {
        Ok(c) => c,
        Err(e) => return decuma_api::problem(&e, sprache(&headers), decuma_api::is_web(&headers)),
    };
    let sprache = decuma_api::accept_language(&headers)
        .or(caller.sprache)
        .unwrap_or_default();
    let medientyp = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or_default().trim().to_ascii_lowercase())
        .unwrap_or_default();
    let call = Call {
        actor: caller.actor,
        session: caller.session,
        address: caller.address,
        sprache,
        target: caller.target,
        name: "file.store".into(),
        payload: serde_json::json!({
            "media_type": medientyp,
            "content": base64::engine::general_purpose::STANDARD.encode(&body),
        }),
        idempotency_key: None,
        begruendung: None,
    };
    match app.exec.execute(call).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => decuma_api::problem(&e, sprache, decuma_api::is_web(&headers)),
    }
}

/// `GET /v1/files/{hash}`: a stored file of the Mandant, verified against its hash.
pub async fn laden(app: &App, hash: &str, headers: &HeaderMap) -> Response {
    let caller = match app.auth.authenticate(headers, Scope::Mandant, false).await {
        Ok(c) => c,
        Err(e) => return decuma_api::problem(&e, sprache(headers), decuma_api::is_web(headers)),
    };
    let sprache = decuma_api::accept_language(headers)
        .or(caller.sprache)
        .unwrap_or_default();
    let Target::Mandant(mandant) = caller.target else {
        return decuma_api::problem(
            &Error::new(Code::NotFound, "no such file").de("Diese Datei gibt es nicht."),
            sprache,
            decuma_api::is_web(headers),
        );
    };
    let Some(h) = hex::decode(hash).ok().and_then(|b| <[u8; 32]>::try_from(b).ok()) else {
        return decuma_api::problem(
            &Error::new(Code::NotFound, "no such file").de("Diese Datei gibt es nicht."),
            sprache,
            decuma_api::is_web(headers),
        );
    };
    let ablage = match app.exec.services.get::<decuma_belege::Ablage>() {
        Ok(a) => a,
        Err(e) => return decuma_api::problem(&e, sprache, decuma_api::is_web(headers)),
    };
    let gelesen = async {
        let mut db = decuma_store::begin_mandant(&app.exec.pool, mandant)
            .await
            .map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        let r = ablage.lesen(&mut db, mandant, &h).await;
        db.rollback().await?;
        r
    }
    .await;
    match gelesen {
        Ok((datei, inhalt)) => (
            [
                (header::CONTENT_TYPE, datei.medientyp),
                (header::CONTENT_DISPOSITION, format!("inline; filename=\"{hash}\"")),
                (header::CACHE_CONTROL, "private, max-age=31536000, immutable".into()),
            ],
            inhalt,
        )
            .into_response(),
        Err(e) => {
            let e = if e.code == Code::NotFound {
                e.de("Diese Datei gibt es nicht.")
                    .next_de("Prüfe den Hash; er steht in den Seiten des Belegs.")
            } else {
                e
            };
            decuma_api::problem(&e, sprache, decuma_api::is_web(headers))
        }
    }
}

/// `PUT /dev/lesung/{hash}`: what the OCR fake answers for a Beleg whose first page has the hash
/// (`{felder}`); with `"fail": "retryable"` the first reading fails as a rate-limited provider does.
pub async fn lesung_setzen(
    State(fake): State<Arc<LesungFake>>,
    Path(hash): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Json<serde_json::Value> {
    fake.setzen(&hash, body["felder"].clone());
    if body["fail"] == "retryable" {
        fake.fail_retryable(&hash);
    }
    Json(serde_json::json!({ "hash": hash }))
}

/// `PUT /dev/entscheidung`: the answer of the decision fake to the next question, queued
/// (`{wahrscheinlichkeiten: {option: p}, gruende: [code]}`).
pub async fn entscheidung_setzen(
    State(fake): State<Arc<decuma_ports::EntscheidungFake>>,
    Json(body): Json<decuma_ports::Antwort>,
) -> Json<serde_json::Value> {
    fake.danach(body);
    Json(serde_json::json!({}))
}

/// `PUT /dev/bank`: an account the bank fake offers, with the statement it answers for it,
/// `{account: BankAccountInfo, statement?: BankStatement}` (docs/ports.md).
pub async fn bank_setzen(
    State(fake): State<Arc<decuma_ports::bank::BankFake>>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let falsch = |e: serde_json::Error| (axum::http::StatusCode::UNPROCESSABLE_ENTITY, e.to_string());
    let account = serde_json::from_value(body["account"].clone()).map_err(falsch)?;
    let statement = serde_json::from_value(body["statement"].clone()).map_err(falsch)?;
    fake.set(account, statement);
    Ok(Json(serde_json::json!({})))
}

/// `GET /dev/lesung`: the readings the fake gave.
pub async fn lesung_liste(State(fake): State<Arc<LesungFake>>) -> Json<Vec<serde_json::Value>> {
    Json(fake.gelesen())
}

/// `PUT /dev/hinweisquelle/{hash}`: the Hinweise the fake proposes for a Beleg whose first page has
/// the hash, `{hinweise: [{titel, norm, vorschlag}]}`.
pub async fn hinweisquelle_setzen(
    State(fake): State<Arc<decuma_ports::HinweisquelleFake>>,
    Path(hash): Path<String>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let h = serde_json::from_value(body["notices"].clone())
        .map_err(|e| (axum::http::StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    fake.setzen(&hash, h);
    Ok(Json(serde_json::json!({ "hash": hash })))
}
