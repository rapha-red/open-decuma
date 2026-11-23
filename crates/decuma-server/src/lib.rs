//! The `decuma` binary: `serve`, `dev`, `migrate`, `mcp`, and one subcommand per Command and
//! query of the registry.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use axum::extract::State;
use axum::routing::{get, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use decuma_api::{Api, Authenticate};
use decuma_commands::{Entry, Executor, Flag, HumansOnly, Registry};
use decuma_core::{Clock, SettableClock};
use sqlx::PgPool;

/// The flags the open layer declares.
pub const ERIC: Flag = Flag {
    name: "eric",
    description: "Transmission through the official ELSTER library with the Mandant's own certificate.",
};

pub fn declared_flags() -> Vec<Flag> {
    vec![ERIC]
}

/// Every Command and query of the open build.
pub fn entries() -> Vec<Entry> {
    let mut entries = decuma_commands::commands();
    entries.extend(decuma_belege::commands());
    entries.extend(decuma_regelwerk::commands());
    entries
}

/// The registry of this build with the flags of the installation (`DECUMA_FLAGS`).
pub fn registry(flags: &str) -> Result<Registry> {
    let declared = declared_flags();
    let on = decuma_commands::parse_flags(flags, &declared).map_err(anyhow::Error::msg)?;
    Ok(Registry::new(entries(), &declared, &on))
}

#[derive(clap::Parser)]
#[command(
    name = "decuma",
    version,
    about = "OpenDecuma: bookkeeping and filings, operable by humans and agents",
    after_help = "Every other subcommand is a Command or query of the instance at DECUMA_URL; \
credentials from DECUMA_API_KEY or the configuration directory."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Builtin,
}

#[derive(clap::Subcommand)]
pub enum Builtin {
    /// Run the server against a migrated database, as the application role.
    Serve {
        #[arg(long, env = "DECUMA_DATABASE_URL", hide_env_values = true)]
        database_url: String,
        #[arg(long, env = "DECUMA_LISTEN", default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        /// Feature flags that are on, comma-separated.
        #[arg(long, env = "DECUMA_FLAGS", default_value = "")]
        flags: String,
        /// Belegablage: file:/absolute/path or s3://bucket (endpoint, region, credentials and
        /// AWS_VIRTUAL_HOSTED_STYLE_REQUEST from the AWS_* variables).
        #[arg(long, env = "DECUMA_ABLAGE")]
        ablage: String,
    },
    /// Apply the migrations, as the owner role.
    Migrate {
        #[arg(long, env = "DECUMA_OWNER_DATABASE_URL", hide_env_values = true)]
        owner_database_url: String,
    },
    /// Start a throwaway local instance: own database, migrated, on a free port.
    Dev {
        /// Superuser connection to a local PostgreSQL.
        #[arg(long, env = "DECUMA_DEV_POSTGRES_URL", hide_env_values = true)]
        postgres_url: String,
        /// Keep the database on exit.
        #[arg(long)]
        keep: bool,
        /// Load a named seed (muster-gmbh).
        #[arg(long)]
        seed: Option<String>,
        /// The instance time (RFC 3339); it stands still until moved through PUT /dev/clock.
        #[arg(long)]
        clock: Option<DateTime<Utc>>,
        #[arg(long, default_value = "127.0.0.1:0")]
        listen: SocketAddr,
        /// Feature flags that are on, comma-separated.
        #[arg(long, env = "DECUMA_FLAGS", default_value = "")]
        flags: String,
        /// Belegablage (default: a folder in the temporary directory, removed with the database).
        #[arg(long, env = "DECUMA_ABLAGE")]
        ablage: Option<String>,
    },
    /// MCP server on standard input and output for the instance at DECUMA_URL, with DECUMA_API_KEY.
    Mcp {
        #[arg(long, env = "DECUMA_URL", default_value = "http://127.0.0.1:8080")]
        url: String,
    },
    /// Check the rule files (*.toml) of a folder: sources, validity ranges, overlaps. Exit 1 on findings.
    RegelwerkPruefen { dir: std::path::PathBuf },
}

pub const BUILTINS: &[&str] = &["serve", "migrate", "dev", "mcp", "regelwerk-pruefen"];

/// The whole command line: the built-in subcommands and one per Command and query.
pub fn cli(registry: &Registry) -> clap::Command {
    use clap::CommandFactory;
    Cli::command().subcommands(decuma_cli::subcommands(registry))
}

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
    pub exec: Executor,
    pub auth: Arc<dyn Authenticate>,
}

impl App {
    pub fn new(db: PgPool, clock: Arc<dyn Clock>, registry: Registry, auth: Arc<dyn Authenticate>) -> Self {
        let exec = Executor {
            registry: Arc::new(registry),
            pool: db,
            clock,
            policy: Arc::new(HumansOnly),
            services: Default::default(),
        };
        Self { exec, auth }
    }
}

/// Routes of `decuma serve`: health, and the REST API generated from the registry.
pub fn router(app: App) -> Router {
    let api = decuma_api::router(Api {
        exec: app.exec.clone(),
        auth: app.auth.clone(),
    });
    Router::new().route("/health", get(health)).with_state(app).merge(api)
}

/// Routes of `decuma dev`: the served routes plus the dev-only ones.
pub fn dev_router(app: App, clock: Arc<SettableClock>) -> Router {
    router(app).merge(Router::new().route("/dev/clock", put(set_clock)).with_state(clock))
}

async fn health(State(app): State<App>) -> Json<serde_json::Value> {
    let db = sqlx::query("select 1").execute(&app.exec.pool).await.is_ok();
    Json(serde_json::json!({ "status": if db { "ok" } else { "database unreachable" }, "time": app.exec.clock.now() }))
}

#[derive(serde::Deserialize)]
struct ClockBody {
    time: DateTime<Utc>,
}

async fn set_clock(State(clock): State<Arc<SettableClock>>, Json(body): Json<ClockBody>) -> Json<serde_json::Value> {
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

/// Serves the router and runs the outbox dispatcher until SIGINT or SIGTERM.
pub async fn serve(app: App, router: Router, listen: SocketAddr, ready: impl FnOnce(SocketAddr)) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    ready(listener.local_addr()?);
    // ponytail: no consumers yet; the Regel engine, webhooks and notifications register here.
    let dispatcher = decuma_commands::outbox::Dispatcher::new(app.exec.pool.clone(), app.exec.clock.clone(), vec![]);
    let worker = tokio::spawn(dispatcher.run(std::time::Duration::from_millis(500)));
    let served = axum::serve(listener, router).with_graceful_shutdown(shutdown()).await;
    worker.abort();
    Ok(served?)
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
