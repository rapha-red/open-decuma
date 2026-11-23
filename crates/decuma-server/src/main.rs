use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;
use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand};
use decuma_core::{Clock, SettableClock};
use decuma_server::{App, SystemClock};

#[derive(Parser)]
#[command(
    name = "decuma",
    version,
    about = "OpenDecuma: bookkeeping and filings, operable by humans and agents"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server against a migrated database, as the application role.
    Serve {
        #[arg(long, env = "DECUMA_DATABASE_URL", hide_env_values = true)]
        database_url: String,
        #[arg(long, env = "DECUMA_LISTEN", default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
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
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    match Cli::parse().command {
        Command::Serve {
            database_url,
            listen,
        } => {
            let app = App {
                db: decuma_store::connect(&database_url).await?,
                clock: Arc::new(SystemClock),
            };
            decuma_server::serve(decuma_server::router(app), listen, |a| {
                tracing::info!("listening on http://{a}")
            })
            .await
        }
        Command::Migrate { owner_database_url } => {
            let pool = decuma_store::connect(&owner_database_url).await?;
            decuma_store::migrate(&pool).await?;
            println!("migrated");
            Ok(())
        }
        Command::Dev {
            postgres_url,
            keep,
            seed,
            clock,
            listen,
        } => {
            let db = decuma_store::DevDatabase::create(&postgres_url).await?;
            let result = async {
                let pool = decuma_store::connect_with(db.app.clone()).await?;
                if let Some(name) = &seed {
                    decuma_server::seed(&pool, name).await?;
                }
                let clock = Arc::new(SettableClock::new(
                    clock.unwrap_or_else(|| SystemClock.now()),
                ));
                let app = App {
                    db: pool.clone(),
                    clock: clock.clone(),
                };
                let name = db.name.clone();
                decuma_server::serve(decuma_server::dev_router(app, clock), listen, |a| {
                    println!("address http://{a}");
                    println!("database {name}");
                })
                .await?;
                pool.close().await;
                anyhow::Ok(())
            }
            .await;
            if keep {
                eprintln!("kept database {}", db.name);
            } else {
                db.drop().await?;
            }
            result
        }
    }
}
