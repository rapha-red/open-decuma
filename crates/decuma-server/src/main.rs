use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Result;
use clap::FromArgMatches;
use decuma_cli::Client;
use decuma_core::{Clock, SettableClock};
use decuma_server::{App, BUILTINS, Builtin, Cli, SystemClock};

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    match run().await {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// The registry as the instance at `url` has it: its flags, or none when it is unreachable.
async fn remote_registry(url: &str) -> decuma_commands::Registry {
    let on = Client::new(url, None, None).flags_on().await;
    let on: Vec<&str> = on.iter().map(String::as_str).collect();
    let declared = decuma_server::declared_flags();
    let on: Vec<&str> = declared.iter().map(|f| f.name).filter(|n| on.contains(n)).collect();
    decuma_commands::Registry::new(decuma_server::entries(), &declared, &on)
}

async fn run() -> Result<u8> {
    let first = std::env::args().nth(1).unwrap_or_default();
    let url = std::env::var("DECUMA_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
    let registry = if BUILTINS.contains(&first.as_str()) {
        decuma_server::registry("")?
    } else {
        remote_registry(&url).await
    };
    let matches = decuma_server::cli(&registry).get_matches();
    let (name, sub) = matches.subcommand().expect("a subcommand is required");
    if !BUILTINS.contains(&name) {
        return Ok(decuma_cli::run(&registry, name, sub, Client::token_from_env_or_config()).await);
    }
    match Cli::from_arg_matches(&matches)?.command {
        Builtin::Serve {
            database_url,
            listen,
            flags,
        } => {
            let app = App::new(
                decuma_store::connect(&database_url).await?,
                Arc::new(SystemClock),
                decuma_server::registry(&flags)?,
                Arc::new(decuma_api::Nobody),
            );
            let router = decuma_server::router(app.clone());
            decuma_server::serve(app, router, listen, |a| tracing::info!("listening on http://{a}")).await?;
        }
        Builtin::Migrate { owner_database_url } => {
            let pool = decuma_store::connect(&owner_database_url).await?;
            decuma_store::migrate(&pool).await?;
            println!("migrated");
        }
        Builtin::Dev {
            postgres_url,
            keep,
            seed,
            clock,
            listen,
            flags,
        } => {
            let registry = decuma_server::registry(&flags)?;
            let db = decuma_store::DevDatabase::create(&postgres_url).await?;
            let result = async {
                let pool = decuma_store::connect_with(db.app.clone()).await?;
                if let Some(name) = &seed {
                    decuma_server::seed(&pool, name).await?;
                }
                let clock = Arc::new(SettableClock::new(clock.unwrap_or_else(|| SystemClock.now())));
                let app = App::new(pool.clone(), clock.clone(), registry, Arc::new(decuma_api::Nobody));
                let name = db.name.clone();
                let router = decuma_server::dev_router(app.clone(), clock);
                decuma_server::serve(app, router, listen, |a| {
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
            result?;
        }
        Builtin::Mcp { url } => {
            let client = Client::new(&url, Client::token_from_env_or_config(), None);
            let registry = remote_registry(&url).await;
            let stdin = tokio::io::BufReader::new(tokio::io::stdin());
            decuma_mcp::serve(&registry, &client, stdin, tokio::io::stdout()).await?;
        }
    }
    Ok(0)
}
