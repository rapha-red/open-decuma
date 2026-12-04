//! The command line of the binary, shared by every build.

use std::io::IsTerminal;
use std::sync::Arc;

use anyhow::Result;
use clap::FromArgMatches;
use decuma_belege::Ablage;
use decuma_cli::Client;
use decuma_core::{AccountId, Clock, SettableClock, Uuid};

use crate::{BUILTINS, Build, Builtin, Cli, SystemClock, cli, dev_router, registry_of, serve};

/// The registry as the instance at `url` has it: its flags, or none when it is unreachable.
async fn remote_registry(build: &dyn Build, url: &str) -> decuma_commands::Registry {
    let on = Client::new(url, None, None).flags_on().await;
    let on: Vec<&str> = on.iter().map(String::as_str).collect();
    let declared = build.flags();
    let on: Vec<&str> = declared.iter().map(|f| f.name).filter(|n| on.contains(n)).collect();
    decuma_commands::Registry::new(build.entries(), &declared, &on)
}

/// The whole `decuma` binary for a build: the open one, or one with more crates.
pub async fn run(build: &dyn Build) -> Result<u8> {
    let first = std::env::args().nth(1).unwrap_or_default();
    let url = std::env::var("DECUMA_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into());
    let registry = if BUILTINS.contains(&first.as_str()) {
        registry_of(build, "")?
    } else {
        remote_registry(build, &url).await
    };
    let matches = cli(&registry).get_matches();
    let (name, sub) = matches.subcommand().expect("a subcommand is required");
    if !BUILTINS.contains(&name) {
        return Ok(decuma_cli::run(&registry, name, sub, Client::token_from_env_or_config()).await);
    }
    match Cli::from_arg_matches(&matches)?.command {
        Builtin::Serve {
            database_url,
            listen,
            flags,
            ablage,
        } => {
            let public_url = std::env::var("DECUMA_PUBLIC_URL").unwrap_or_default();
            if !public_url.trim().is_empty()
                && let Err(fix) = crate::einmal::adresse_pruefen(&public_url)
            {
                eprintln!("{fix}");
                return Ok(1);
            }
            let limits = crate::ratenbegrenzung::Limits::aus_umgebung().map_err(anyhow::Error::msg)?;
            let registrierung =
                decuma_mandant::Registrierung::from_env(build.registrierung()).map_err(anyhow::Error::msg)?;
            let pool = decuma_store::connect_app(&database_url).await?;
            decuma_regelwerk::laden(&pool, &decuma_regelwerk::eingebaut(), SystemClock.now()).await?;
            let (app, extra) = build.open(
                pool,
                Arc::new(SystemClock),
                registry_of(build, &flags)?,
                Ablage::new(&ablage)?,
                false,
            )?;
            let app = app
                .mit_registrierung(registrierung)
                .mit_version(crate::Version::of(&build.migrator()));
            // Plain http (this machine, the home network) cannot carry a Secure cookie.
            let router = crate::routes(app.clone(), !public_url.trim().starts_with("http://")).merge(extra);
            let router = crate::ratenbegrenzung::begrenzen(
                router,
                crate::ratenbegrenzung::Begrenzer::neu(limits, Arc::new(SystemClock)),
            );
            let router = crate::panik_abfangen(router);
            wissen_laden(&app).await?;
            let mut jobs = build.jobs(&app);
            if let Some(url) = crate::referenzkurse::adresse(std::env::var("DECUMA_EXCHANGE_RATES_URL").ok(), true) {
                jobs.push(crate::referenzkurse::job(app.clone(), url));
            }
            let links = app.clone();
            let consumers = build.consumers(&app);
            serve(app, router, jobs, consumers, listen, move |a| {
                tracing::info!("listening on http://{a}");
                links.listening_on(a);
            })
            .await?;
        }
        Builtin::Migrate { owner_database_url } => {
            let pool = decuma_store::connect(&owner_database_url).await?;
            decuma_store::migrate_with(&pool, &build.migrator()).await?;
            let doppelt = decuma_buchhaltung::bank::recompute_line_ids(&pool).await.map_err(|e| {
                anyhow::anyhow!("recomputing the identity of Bankumsätze failed, nothing of this Mandant changed: {e}")
            })?;
            if doppelt > 0 {
                eprintln!("{doppelt} Bankumsätze may have been read twice: each has a Rückfrage bankumsatz_doppelt");
            }
            println!("migrated");
            if std::env::var("DECUMA_RULE_DATA_REPLACE").is_ok_and(|v| v == "1") {
                eprintln!(
                    "WARNING: DECUMA_RULE_DATA_REPLACE=1: built-in Regelwerk versions whose content changed are replaced \
                     (pre-release upgrade, https://decuma.de/en/docs/self-hosting). Remove the setting after this run."
                );
                for v in decuma_regelwerk::ersetzen(&pool, &decuma_regelwerk::eingebaut(), SystemClock.now()).await? {
                    eprintln!("WARNING: Regelwerk version replaced: {v}");
                }
            }
        }
        Builtin::Dev {
            postgres_url,
            keep,
            seed,
            clock,
            until_step,
            listen,
            flags,
            ablage,
        } => {
            let registry = registry_of(build, &flags)?;
            let limits = crate::ratenbegrenzung::Limits::aus_umgebung().map_err(anyhow::Error::msg)?;
            let migrator = build.migrator();
            let seeded = match (&seed, &ablage, clock) {
                (Some(name), None, Some(at)) => {
                    Some(seeded_template(build, &postgres_url, &migrator, &flags, name, until_step, at).await?)
                }
                _ => None,
            };
            let db = match &seeded {
                Some(t) => decuma_store::DevDatabase::copy_of(&postgres_url, t, &migrator).await?,
                None => decuma_store::DevDatabase::create_with(&postgres_url, &migrator).await?,
            };
            let ablage_dir = std::env::temp_dir().join(&db.name);
            if let Some(t) = &seeded {
                copy_dir(&std::env::temp_dir().join(t), &ablage_dir)?;
            }
            let ablage = ablage.unwrap_or_else(|| format!("file:{}", ablage_dir.display()));
            let result = async {
                let pool = decuma_store::connect_with(db.app.clone()).await?;
                let clock = Arc::new(SettableClock::new(clock.unwrap_or_else(|| SystemClock.now())));
                decuma_regelwerk::laden(&pool, &decuma_regelwerk::eingebaut(), clock.now()).await?;
                let (app, extra) = build.open(pool.clone(), clock.clone(), registry, Ablage::new(&ablage)?, true)?;
                // `decuma dev` (127.0.0.1, throwaway) answers /mcp with an API-Schlüssel unless DECUMA_MCP is set.
            let app = if std::env::var_os("DECUMA_MCP").is_none() {
                app.mit_mcp(decuma_mandant::Mcp::An)
            } else {
                app
            };
            let app = app.mit_registrierung(
                    decuma_mandant::Registrierung::from_env(decuma_mandant::Registrierung::Offen)
                        .map_err(anyhow::Error::msg)?,
                );
                let mut api_key = None;
                if let Some(name) = &seed {
                    if seeded.is_none() {
                        let vars = crate::seed_until(&app, name, until_step).await?;
                        // A throwaway database with synthetic data: the key of the seed (Freigabeklasse
                        // ledger_write) is printed so that an SDK example or a script can use it. A seed
                        // copied from a template (with --clock) prints none.
                        if let Some(key) = vars.get("api_schluessel") {
                            println!("api-key {key}");
                            api_key = Some(key.to_string());
                        }
                    }
                    let (email, passwort) = crate::seed_zugang(name)?;
                    println!("seed {name}: sign in as {email} with password {passwort}");
                }
                let name = db.name.clone();
                let router = dev_router(app.clone(), clock.clone()).merge(extra);
                let router =
                    crate::ratenbegrenzung::begrenzen(router, crate::ratenbegrenzung::Begrenzer::neu(limits, clock));
                let router = crate::panik_abfangen(router);
                wissen_laden(&app).await?;
                let mut jobs = build.jobs(&app);
                if let Some(url) = crate::referenzkurse::adresse(std::env::var("DECUMA_EXCHANGE_RATES_URL").ok(), false)
                {
                    jobs.push(crate::referenzkurse::job(app.clone(), url));
                }
                let links = app.clone();
                let consumers = build.consumers(&app);
                serve(app, router, jobs, consumers, listen, move |a| {
                    links.listening_on(a);
                    // Before "database": a reader that stops at that line must not break the pipe.
                    if let Some(key) = &api_key {
                        println!(
                            "first call: curl -s -X POST http://{a}/v1/queries/journal.list -H 'Authorization: Bearer {key}' -H 'Content-Type: application/json' -d '{{\"payload\": {{\"pro_seite\": 5}}}}'"
                        );
                    }
                    println!("address http://{a}");
                    println!("database {name}");
                })
                .await?;
                pool.close().await;
                anyhow::Ok(())
            }
            .await;
            if keep {
                let name = db.keep().await.unwrap_or_else(|_| db.name.clone());
                eprintln!("kept database {name} and Belegablage {ablage}");
            } else {
                db.drop().await?;
                let _ = std::fs::remove_dir_all(&ablage_dir);
            }
            result?;
        }
        Builtin::Login {
            email,
            password_stdin,
            code,
            url,
        } => {
            let password = decuma_cli::read_password(password_stdin)?;
            match decuma_cli::login(&url, &email, &password, code).await {
                Ok(account) => println!("signed in, Account {account}"),
                Err(p) => {
                    eprintln!("{}: {}", p.code.replace('_', " "), p.detail);
                    if let Some(next) = p.body["next_step"].as_str() {
                        eprintln!("next: {next}");
                    }
                    return Ok(decuma_cli::exit_code(&p.code));
                }
            }
        }
        Builtin::Logout { url } => {
            if let Err(p) = decuma_cli::logout(&url).await {
                eprintln!("{}: {}", p.code.replace('_', " "), p.detail);
                return Ok(decuma_cli::exit_code(&p.code));
            }
            println!("signed out");
        }
        Builtin::DateiLaden {
            r#ref,
            ziel,
            url,
            mandant,
        } => {
            let mut client = Client::new(&url, Client::token_from_env_or_config(), mandant);
            client.sprache = decuma_cli::sprache_aus_lang();
            match client.herunterladen(&r#ref, &ziel).await {
                Ok(n) => println!("{n} bytes to {}", ziel.display()),
                Err(p) => {
                    eprintln!("{}: {}", p.code.replace('_', " "), p.detail);
                    if let Some(next) = p.body["next_step"].as_str() {
                        eprintln!("next: {next}");
                    }
                    return Ok(decuma_cli::exit_code(&p.code));
                }
            }
        }
        Builtin::Mcp { url } => {
            let mut client = Client::new(&url, Client::token_from_env_or_config(), None);
            // An agent reads English unless DECUMA_LANG says otherwise.
            client.sprache = std::env::var("DECUMA_LANG")
                .ok()
                .as_deref()
                .and_then(decuma_commands::Sprache::from_tag)
                .or(Some(decuma_commands::Sprache::En));
            let registry = remote_registry(build, &url).await;
            let stdin = tokio::io::BufReader::new(tokio::io::stdin());
            decuma_mcp::serve(&registry, &client, stdin, tokio::io::stdout()).await?;
        }
        Builtin::Einrichtungslink { database_url, ablage } => {
            let befehl = build.server_command().line("setup-link");
            let befehl = befehl.as_str();
            let aus = crate::einmal::nur_ins_terminal(std::io::stdout().is_terminal(), befehl, async || {
                let l = system_call(build, &database_url, &ablage, "installation.generate_setup_code", serde_json::json!({})).await?;
                Ok(format!(
                    "Einrichtungscode   {}   works once, until {}\nLink               {}\nOpen the link in your browser to create the first account. Anyone who has it can use it, once.\nTo make another: {befehl}",
                    l["code"].as_str().unwrap_or_default(),
                    bis(&l),
                    l["link"].as_str().unwrap_or_default(),
                ))
            })
            .await?;
            return Ok(ausgeben(aus));
        }
        Builtin::ZugangZuruecksetzen {
            email,
            database_url,
            ablage,
        } => {
            let befehl = build.server_command().line(&format!("reset-access {email}"));
            let aus = crate::einmal::nur_ins_terminal(std::io::stdout().is_terminal(), &befehl, async || {
                let l = system_call(build, &database_url, &ablage, "account.reset_access", serde_json::json!({ "email": email })).await?;
                Ok(format!(
                    "Password reset for {email}   works once, until {}\nLink   {}\nOpen the link to set a new password; every session of the account ends. The second factor and the recovery codes stay as they are. Anyone who has the link can use it, once.",
                    bis(&l),
                    l["link"].as_str().unwrap_or_default(),
                ))
            })
            .await?;
            return Ok(ausgeben(aus));
        }
        Builtin::RegelwerkPruefen { dir } => {
            let findings = decuma_regelwerk::pruefen(&decuma_regelwerk::verzeichnis(&dir)?);
            for f in &findings {
                println!("{f}");
            }
            if !findings.is_empty() {
                return Ok(1);
            }
            println!("{}: no findings", dir.display());
        }
    }
    Ok(0)
}

/// A throwaway database with the seed `name` replayed at `at` (the open build, no flags), copied from
/// the seeded template; its own copy of the template's Belegablage; the seed variables. For tests:
/// seeding takes about 30 s, a copy about 1 s.
pub async fn seeded_database(
    url: &str,
    name: &str,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<(
    decuma_store::DevDatabase,
    std::path::PathBuf,
    std::collections::BTreeMap<String, String>,
)> {
    let migrator = crate::Open.migrator();
    let template = seeded_template(&crate::Open, url, &migrator, "", name, None, at).await?;
    let db = decuma_store::DevDatabase::copy_of(url, &template, &migrator).await?;
    let ablage = std::env::temp_dir().join(&db.name);
    copy_dir(&std::env::temp_dir().join(&template), &ablage)?;
    let vars = std::fs::read(std::env::temp_dir().join(format!("{template}.json")))?;
    Ok((db, ablage, serde_json::from_slice(&vars)?))
}

/// `decuma dev --seed <name> --clock <at>` and [`seeded_database`] start from a copy of a seeded
/// template, one per seed, clock, flags and DECUMA_ setting, and per binary, or per run under
/// cargo nextest (NEXTEST_RUN_ID: every test binary of one run shares it). Its Belegablage is the
/// folder of the same name in the temporary directory, its seed variables the `.json` file beside.
async fn seeded_template(
    build: &dyn Build,
    url: &str,
    migrator: &decuma_store::Migrator,
    flags: &str,
    name: &str,
    until: Option<usize>,
    at: chrono::DateTime<chrono::Utc>,
) -> Result<String> {
    use sqlx::Connection;
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    match std::env::var("NEXTEST_RUN_ID") {
        Ok(run) => run.hash(&mut h),
        Err(_) => {
            let exe = std::fs::metadata(std::env::current_exe()?)?;
            (exe.len(), exe.modified()?).hash(&mut h);
        }
    }
    (name, flags, until, at).hash(&mut h);
    let mut env: Vec<_> = std::env::vars()
        .filter(|(k, _)| k.starts_with("DECUMA_") && k != "DECUMA_DEV_POSTGRES_URL")
        .collect();
    env.sort();
    env.hash(&mut h);
    let key = h.finish();
    let template = format!("decuma_seed_{key:016x}");
    let dir = std::env::temp_dir().join(&template);
    let vars = std::env::temp_dir().join(format!("{template}.json"));
    let mut conn = sqlx::PgConnection::connect(url).await?;
    // Workers starting at once build it once.
    sqlx::query("select pg_advisory_lock($1)")
        .bind(key as i64)
        .execute(&mut conn)
        .await?;
    let built = async {
        let exists: bool = sqlx::query_scalar("select exists (select 1 from pg_database where datname = $1)")
            .bind(&template)
            .fetch_one(&mut conn)
            .await?;
        if exists && dir.is_dir() && vars.is_file() {
            return Ok(());
        }
        sqlx::query(sqlx::AssertSqlSafe(format!("drop database if exists {template}")))
            .execute(&mut conn)
            .await?;
        let _ = std::fs::remove_dir_all(&dir);
        let db = decuma_store::DevDatabase::create_with(url, migrator).await?;
        let seeded = async {
            let pool = decuma_store::connect_with(db.app.clone()).await?;
            decuma_regelwerk::laden(&pool, &decuma_regelwerk::eingebaut(), at).await?;
            let ablage = Ablage::new(&format!("file:{}", dir.display()))?;
            let (app, _) = build.open(
                pool.clone(),
                Arc::new(SettableClock::new(at)),
                registry_of(build, flags)?,
                ablage,
                true,
            )?;
            let v = crate::seed_until(&app, name, until).await?;
            std::fs::write(&vars, serde_json::to_vec(&v)?)?;
            pool.close().await;
            anyhow::Ok(())
        }
        .await;
        match seeded {
            Ok(()) => db.into_template(&template).await,
            Err(e) => {
                db.drop().await?;
                Err(e)
            }
        }
    }
    .await;
    sqlx::query("select pg_advisory_unlock($1)")
        .bind(key as i64)
        .execute(&mut conn)
        .await?;
    built.map(|()| template)
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()))?;
        } else {
            std::fs::copy(e.path(), to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// Executes one Command as the installation itself, against the database of `serve`.
async fn system_call(
    build: &dyn Build,
    database_url: &str,
    ablage: &str,
    name: &str,
    payload: serde_json::Value,
) -> Result<serde_json::Value> {
    let pool = decuma_store::connect_app(database_url).await?;
    let (app, _) = build.open(
        pool,
        Arc::new(SystemClock),
        registry_of(build, "")?,
        Ablage::new(ablage)?,
        false,
    )?;
    let call = decuma_commands::Call {
        actor: decuma_commands::Actor::System { name: "server".into() },
        session: None,
        address: None,
        sprache: Default::default(),
        target: decuma_commands::Target::Account(AccountId(Uuid::nil())),
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: Some("Command of the operator on the server".into()),
        origin: None,
    };
    app.exec
        .execute(call)
        .await
        .map_err(|e| anyhow::anyhow!("{}: {}", e.code.as_str(), e.message))
}

/// The expiry of a one-time link in the installation's time zone.
fn bis(l: &serde_json::Value) -> String {
    let Some(t) = l["valid_until"]
        .as_str()
        .and_then(|s| s.parse::<chrono::DateTime<chrono::Utc>>().ok())
    else {
        return String::new();
    };
    match decuma_commands::zeitzone::Zeitzone::from_env() {
        Ok(z) => format!("{} ({})", t.with_timezone(&z.0).format("%H:%M"), z.0),
        Err(_) => format!("{} UTC", t.format("%H:%M")),
    }
}

fn ausgeben(aus: Result<String, String>) -> u8 {
    match aus {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(text) => {
            eprintln!("{text}");
            1
        }
    }
}

/// Wissen of the search: the published knowledge base in `DECUMA_KNOWLEDGE_DIR` (Markdown), linked
/// under `DECUMA_KNOWLEDGE_URL`; without the directory the index is empty.
async fn wissen_laden(app: &crate::App) -> anyhow::Result<()> {
    let dir = std::env::var("DECUMA_KNOWLEDGE_DIR")
        .ok()
        .filter(|d| !d.trim().is_empty());
    let url = std::env::var("DECUMA_KNOWLEDGE_URL").unwrap_or_default();
    let n = decuma_auswertung::wissen::laden(&app.exec.pool, dir.as_deref().map(std::path::Path::new), &url)
        .await
        .map_err(|e| anyhow::anyhow!("DECUMA_KNOWLEDGE_DIR: {e}"))?;
    tracing::info!(sections = n, "knowledge index built");
    Ok(())
}
