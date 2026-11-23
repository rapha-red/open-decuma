//! The `decuma` binary: `serve`, `dev` and `migrate`.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use axum::extract::State;
use axum::routing::{get, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use decuma_core::{Clock, SettableClock};
use sqlx::PgPool;

/// The real clock. The only place that reads the system time.
pub struct SystemClock;

impl Clock for SystemClock {
    #[allow(clippy::disallowed_methods)]
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

#[derive(Clone)]
pub struct App {
    pub db: PgPool,
    pub clock: Arc<dyn Clock>,
}

/// Routes of `decuma serve`.
pub fn router(app: App) -> Router {
    Router::new().route("/health", get(health)).with_state(app)
}

/// Routes of `decuma dev`: the served routes plus the dev-only ones.
pub fn dev_router(app: App, clock: Arc<SettableClock>) -> Router {
    router(app).merge(
        Router::new()
            .route("/dev/clock", put(set_clock))
            .with_state(clock),
    )
}

async fn health(State(app): State<App>) -> Json<serde_json::Value> {
    let db = sqlx::query("select 1").execute(&app.db).await.is_ok();
    Json(
        serde_json::json!({ "status": if db { "ok" } else { "database unreachable" }, "time": app.clock.now() }),
    )
}

#[derive(serde::Deserialize)]
struct ClockBody {
    time: DateTime<Utc>,
}

async fn set_clock(
    State(clock): State<Arc<SettableClock>>,
    Json(body): Json<ClockBody>,
) -> Json<serde_json::Value> {
    clock.set(body.time);
    Json(serde_json::json!({ "time": clock.now() }))
}

/// Loads a named seed into a fresh database, as the application role.
pub async fn seed(db: &PgPool, name: &str) -> Result<()> {
    let sql = match name {
        "muster-gmbh" => include_str!("../../../tests/fixtures/seeds/muster-gmbh.sql"),
        other => bail!("unknown seed {other}; known: muster-gmbh"),
    };
    let mut tx = db.begin().await?;
    sqlx::raw_sql(sql).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn serve(
    router: Router,
    listen: SocketAddr,
    ready: impl FnOnce(SocketAddr),
) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    ready(listener.local_addr()?);
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    let term = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("signal handler")
            .recv()
            .await
    };
    tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term => {} }
}
