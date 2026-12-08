//! The `decuma` binary: `serve`, `dev`, `migrate`, `mcp`, and one subcommand per Command and
//! query of the registry.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use axum::extract::DefaultBodyLimit;
use axum::extract::State;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use decuma_api::{Api, Authenticate};
use decuma_commands::{Actor, Call, DryRunServices, Entry, Executor, Flag, Policy, Registry, Services, Target};
use decuma_core::{AccountId, MandantId, Uuid};
use decuma_core::{Clock, SettableClock};
use decuma_mandant::mandant::ObjekteLoeschen;
use decuma_ports::{
    Lesung, LesungFake, Post, Postausgang, Protokoll, Sammler, Smtp, Uebermittlungsweg, Uebermittlungswege, VonHand,
};
use sqlx::PgPool;

mod bank_logo;
mod dateien;
pub mod einmal;
pub mod export;
mod mcp;
pub mod oauth;
mod ohne_lohn;
pub mod ratenbegrenzung;
pub mod referenzkurse;
mod run;
mod web;
pub use run::{run, seeded_database};

pub use decuma_mandant::Mcp;

/// The flags the open layer declares.
pub const ERIC: Flag = Flag {
    name: "eric",
    description: "Transmission through the official ELSTER library with the Mandant's own certificate.",
};

pub fn declared_flags() -> Vec<Flag> {
    let mut f = vec![ERIC];
    f.extend(decuma_arbeit::flags());
    f
}

/// Every Command and query of the open build.
pub fn entries() -> Vec<Entry> {
    let mut entries = decuma_commands::commands();
    entries.extend(decuma_mandant::commands());
    entries.extend(decuma_belege::commands());
    entries.extend(decuma_regelwerk::commands());
    entries.extend(decuma_buchhaltung::commands());
    entries.extend(decuma_meldung::commands());
    entries.extend(decuma_auswertung::commands());
    entries.extend(decuma_abschluss::commands());
    entries.extend(decuma_erklaerung::commands());
    entries.extend(decuma_privat::commands());
    entries.extend(decuma_lohn::befehle::commands());
    entries.extend(decuma_verwaltung::commands());
    entries.extend(decuma_arbeit::commands());
    entries.push(decuma_commands::entry::<export::Exportieren>());
    entries.push(decuma_commands::entry::<export::BelegeZip>());
    entries.push(decuma_commands::entry::<oauth::Ansehen>());
    entries.push(decuma_commands::entry::<oauth::Zustimmen>());
    entries
}

/// What a build of the binary consists of. The open build is [`Open`]; a build with more crates
/// (the hosted product) implements this trait in its own crate and calls [`run`] from its `main`.
pub trait Build: Send + Sync {
    /// Every Command and query of the build.
    fn entries(&self) -> Vec<Entry>;
    /// The feature flags the build declares.
    fn flags(&self) -> Vec<Flag>;
    /// The migrations of the build, the open ones first (`decuma_store::migrator`).
    fn migrator(&self) -> decuma_store::Migrator;
    /// The installation: the App, and the routes of the build beyond the generated ones (an
    /// inbound webhook; with `dev`, the dev-only inspection of its fakes).
    fn open(
        &self,
        db: PgPool,
        clock: Arc<dyn Clock>,
        registry: Registry,
        ablage: decuma_belege::Ablage,
        dev: bool,
    ) -> Result<(App, Router)>;
    /// Who may register under `serve` when `DECUMA_REGISTRATION` is unset (ADR 0036): closed in
    /// the open build, so that a self-hosted instance takes no stranger; a hosted build that
    /// lets everyone sign up returns `Registrierung::Offen`. `dev` is always open by default.
    fn registrierung(&self) -> decuma_mandant::Registrierung;
    /// How the operator runs a `decuma` subcommand on this build's server, for the one-time link
    /// commands and the texts that name them; the services of `open` carry the same
    /// (`decuma_mandant::ServerCommand`, default: the compose setup of the open build).
    fn server_command(&self) -> decuma_mandant::ServerCommand {
        decuma_mandant::ServerCommand::default()
    }
    /// Background work of the build besides the outbox dispatcher, run while the server runs.
    fn jobs(&self, app: &App) -> Vec<decuma_commands::BoxFuture<'static, ()>> {
        vec![
            takt_job(app.clone()),
            unused_job(app.clone()),
            bank_sync_job(app.clone()),
        ]
    }
    /// Outbox consumers of the build besides the built-in ones (https://decuma.de/en/docs/developers/ports-hooks): run by the same
    /// dispatcher, so each receives every Event at least once and in order per Mandant, with its
    /// own delivery state under its name. None in the open build.
    fn consumers(&self, _app: &App) -> Vec<Arc<dyn decuma_commands::outbox::Consumer>> {
        Vec::new()
    }
}

/// The open build.
pub struct Open;

impl Build for Open {
    fn entries(&self) -> Vec<Entry> {
        entries()
    }
    fn flags(&self) -> Vec<Flag> {
        declared_flags()
    }
    fn migrator(&self) -> decuma_store::Migrator {
        decuma_store::migrator(&[])
    }
    fn registrierung(&self) -> decuma_mandant::Registrierung {
        decuma_mandant::Registrierung::Geschlossen
    }
    fn open(
        &self,
        db: PgPool,
        clock: Arc<dyn Clock>,
        registry: Registry,
        ablage: decuma_belege::Ablage,
        dev: bool,
    ) -> Result<(App, Router)> {
        Ok((App::open(db, clock, registry, ablage, dev)?, Router::new()))
    }
}

/// The registry of a build with the flags of the installation (`DECUMA_FLAGS`).
pub fn registry_of(build: &dyn Build, flags: &str) -> Result<Registry> {
    let declared = build.flags();
    let on = decuma_commands::parse_flags(flags, &declared).map_err(anyhow::Error::msg)?;
    Ok(Registry::new(build.entries(), &declared, &on))
}

/// The registry of the open build with the flags of the installation (`DECUMA_FLAGS`).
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
credentials from DECUMA_API_KEY or the configuration directory (decuma login).

First steps:
  decuma dev --seed muster-gmbh                          a throwaway instance; prints address and api-key
  export DECUMA_URL=<address> DECUMA_API_KEY=<api-key>
  decuma journal.list --per-page 5                     a query
  decuma buchung.post --help                           the payload fields of a Command

The same Commands over REST: POST <address>/v1/commands/<name> or /v1/queries/<name> with the body \
{\"payload\": {...}} and Authorization: Bearer <api-key>; the OpenAPI document is at /v1/openapi.json."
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
        #[arg(long = "storage", env = "DECUMA_STORAGE")]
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
        /// Second-factor codes are also accepted at the real time, for an authenticator app.
        #[arg(long)]
        clock: Option<DateTime<Utc>>,
        /// Replay the seed only up to and including this step (1-based).
        #[arg(long, requires = "seed")]
        until_step: Option<usize>,
        #[arg(long, default_value = "127.0.0.1:0")]
        listen: SocketAddr,
        /// Feature flags that are on, comma-separated.
        #[arg(long, env = "DECUMA_FLAGS", default_value = "")]
        flags: String,
        /// Belegablage (default: a folder in the temporary directory, removed with the database).
        #[arg(long = "storage", env = "DECUMA_STORAGE")]
        ablage: Option<String>,
    },
    /// Sign in and keep the session in the configuration directory, for Account Commands.
    Login {
        #[arg(long)]
        email: String,
        /// Read the password from standard input instead of a prompt.
        #[arg(long)]
        password_stdin: bool,
        /// The code of the second factor, if it is on.
        #[arg(long)]
        code: Option<String>,
        #[arg(long, env = "DECUMA_URL", default_value = "http://127.0.0.1:8080")]
        url: String,
    },
    /// End the stored session and remove it.
    Logout {
        #[arg(long, env = "DECUMA_URL", default_value = "http://127.0.0.1:8080")]
        url: String,
    },
    /// MCP server on standard input and output for the instance at DECUMA_URL, with DECUMA_API_KEY.
    Mcp {
        #[arg(long, env = "DECUMA_URL", default_value = "http://127.0.0.1:8080")]
        url: String,
    },
    /// Download a file of the Mandant to a path: the hash of a stored file (file.store,
    /// beleg.get) or the download_url of an export. Uploads take @PATH in file.store --content.
    #[command(name = "download")]
    DateiLaden {
        /// The SHA-256 of the file, or the download reference (`/v1/files/...`).
        r#ref: String,
        /// Where to write the file.
        #[arg(long = "to")]
        ziel: std::path::PathBuf,
        #[arg(long, env = "DECUMA_URL", default_value = "http://127.0.0.1:8080")]
        url: String,
        #[arg(long, env = "DECUMA_MANDANT", hide_env_values = true)]
        mandant: Option<String>,
    },
    /// Print a one-time link that creates an Account while registration is closed (the first
    /// Inhaber). Only to a terminal: a log must not hold it.
    #[command(name = "setup-link")]
    Einrichtungslink {
        #[arg(long, env = "DECUMA_DATABASE_URL", hide_env_values = true)]
        database_url: String,
        #[arg(long = "storage", env = "DECUMA_STORAGE")]
        ablage: String,
    },
    /// Print a one-time password reset link for an Account, for an installation without SMTP.
    /// Only to a terminal. The second factor and the recovery codes stay.
    #[command(name = "reset-access")]
    ZugangZuruecksetzen {
        email: String,
        #[arg(long, env = "DECUMA_DATABASE_URL", hide_env_values = true)]
        database_url: String,
        #[arg(long = "storage", env = "DECUMA_STORAGE")]
        ablage: String,
    },
    /// Check the rule files (*.toml) of a folder: sources, validity ranges, overlaps. Exit 1 on findings.
    #[command(name = "check-rule-data")]
    RegelwerkPruefen { dir: std::path::PathBuf },
}

pub const BUILTINS: &[&str] = &[
    "serve",
    "migrate",
    "dev",
    "mcp",
    "login",
    "logout",
    "download",
    "setup-link",
    "reset-access",
    "check-rule-data",
];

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

/// A provider of the consent port keeps its sessions in the secret store: without the key the
/// start stops, instead of the first person who connects a bank being refused.
fn consent_needs_key(services: &Services) -> Result<()> {
    let key = services
        .get::<decuma_commands::secret_store::SecretStore>()
        .is_ok_and(|s| s.has_key());
    if services.get::<decuma_ports::bank::Consent>().is_ok() && !key {
        bail!(
            "DECUMA_BANK_CONSENT is set but DECUMA_SECRET_KEY is not: the bank sessions are stored with it. FIX: set DECUMA_SECRET_KEY (32 random bytes, base64url) and restart; https://decuma.de/en/docs/self-hosting"
        );
    }
    Ok(())
}

/// The services of a dry run (`dry_run: true`), failing closed: only the services listed here,
/// known to have no outside effect (settings, the clock zone, the Belegablage, whose writes skip a
/// dry run), stay; mail is accepted and not sent; a transmission is handed over as by hand and not
/// sent. Every other service is absent (the reading, decision, Hinweis, bank, USt-IdNr. and push
/// ports, deleting objects, a service an embedding build adds), so a handler answers as without it.
pub fn dry_run_services(s: &Services) -> Services {
    struct Ungesendet(bool);
    impl Post for Ungesendet {
        fn zustellt(&self) -> bool {
            self.0
        }
        fn senden<'a>(&'a self, _: &'a decuma_ports::Nachricht) -> decuma_ports::BoxFuture<'a, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }
    struct NichtGesendet(Arc<dyn Uebermittlungsweg>);
    impl Uebermittlungsweg for NichtGesendet {
        fn name(&self) -> &'static str {
            self.0.name()
        }
        fn bezeichnung(&self) -> &'static str {
            self.0.bezeichnung()
        }
        fn meldungsarten(&self) -> &'static [&'static str] {
            self.0.meldungsarten()
        }
        fn electronic(&self) -> Option<decuma_ports::eric::Mode> {
            self.0.electronic()
        }
        fn pruefen<'a>(&'a self, a: decuma_ports::Auftrag<'a>) -> decuma_ports::BoxFuture<'a, Result<(), String>> {
            self.0.pruefen(a)
        }
        fn senden<'a>(&'a self, a: decuma_ports::Auftrag<'a>) -> decuma_ports::BoxFuture<'a, decuma_ports::Sendung> {
            Box::pin(async move {
                decuma_ports::Sendung::Begonnen {
                    protokoll: a.eingabeblatt.clone(),
                }
            })
        }
    }
    let mut d = Services::default()
        .copy::<decuma_commands::zeitzone::Zeitzone>(s)
        .copy::<decuma_buchhaltung::Grenzen>(s)
        .copy::<decuma_arbeit::webhook::Netz>(s)
        .copy::<decuma_arbeit::eingang::EmailEmpfang>(s)
        .copy::<decuma_commands::secret_store::SecretStore>(s)
        .copy::<decuma_abschluss::VortragAusErklaerung>(s)
        .copy::<decuma_belege::Ablage>(s)
        .copy::<decuma_mandant::Einstellungen>(s)
        .copy::<Mcp>(s)
        .copy::<decuma_mandant::TotpEchtzeit>(s)
        .copy::<decuma_mandant::fristen::WeitereFristen>(s)
        .copy::<decuma_mandant::fristen::Fristanpassungen>(s)
        .copy::<decuma_mandant::Registrierung>(s)
        .copy::<Version>(s)
        .copy::<decuma_ports::eric::Installed>(s);
    if let Ok(p) = s.get::<Postausgang>() {
        d = d.with(Postausgang(Arc::new(Ungesendet(p.0.zustellt()))));
    }
    if let Ok(w) = s.get::<Uebermittlungswege>() {
        let wege =
            w.0.iter()
                .map(|w| Arc::new(NichtGesendet(w.clone())) as Arc<dyn Uebermittlungsweg>);
        d = d.with(Uebermittlungswege(wege.collect()));
    }
    d
}

/// The services with the way `eric` on this worker.
fn with_eric(services: Services, worker: Arc<dyn decuma_ports::eric::Eric>) -> Services {
    let mut wege = services
        .get::<Uebermittlungswege>()
        .map(|w| w.0.clone())
        .unwrap_or_default();
    wege.push(Arc::new(decuma_ports::eric::Way(worker.clone())));
    // The journal of a deleted Mandant goes with its Belege.
    let (objekte, journal) = (services.get::<ObjekteLoeschen>().ok(), worker.clone());
    let objekte = ObjekteLoeschen(Arc::new(move |m| {
        let (objekte, journal) = (objekte.clone(), journal.journal());
        Box::pin(async move {
            if let Some(o) = objekte {
                (o.0)(m).await?;
            }
            match journal.map_or(Ok(()), |j| j.remove(&m.to_string())) {
                Ok(()) => Ok(()),
                Err(e) => Err(decuma_commands::Error::new(
                    decuma_commands::Code::Internal,
                    format!("journal of transmissions: {e}"),
                )),
            }
        })
    }));
    services
        .with(Uebermittlungswege(wege))
        .with(objekte)
        .with(decuma_ports::eric::Installed::new(worker))
}

#[derive(Clone)]
pub struct App {
    pub exec: Executor,
    pub auth: Arc<dyn Authenticate>,
}

impl App {
    pub fn with(
        db: PgPool,
        clock: Arc<dyn Clock>,
        registry: Registry,
        auth: Arc<dyn Authenticate>,
        policy: Arc<dyn Policy>,
        services: Services,
    ) -> Self {
        // The dry run's ports, unless the installation brought its own (https://decuma.de/en/docs/developers/ports-hooks).
        let services = match services.get::<DryRunServices>() {
            Ok(_) => services,
            Err(_) => services.with(DryRunServices(dry_run_services)),
        };
        let exec = Executor {
            registry: Arc::new(registry),
            pool: db,
            clock,
            policy,
            services: Arc::new(services),
        };
        Self { exec, auth }
    }

    /// The installation as the binary runs it: sessions and API-Schlüssel, the Freigaberichtlinie,
    /// the Belegablage, the settings of Accounts and the mail port. With `dev` mail goes to the
    /// sink (`GET /dev/post`) and the links point to the instance's own address.
    pub fn open(
        db: PgPool,
        clock: Arc<dyn Clock>,
        registry: Registry,
        ablage: decuma_belege::Ablage,
        dev: bool,
    ) -> Result<Self> {
        let auth = Arc::new(decuma_mandant::Zugang {
            pool: db.clone(),
            clock: clock.clone(),
        });
        let ablage = Arc::new(ablage);
        let fuer_loeschen = ablage.clone();
        let objekte = ObjekteLoeschen(Arc::new(move |m| {
            let a = fuer_loeschen.clone();
            Box::pin(async move { a.mandant_loeschen(m).await })
        }));
        let aus_umgebung = decuma_mandant::Einstellungen::from_env().map_err(anyhow::Error::msg)?;
        let einstellungen = if dev {
            // The links point to the dev instance itself, whatever DECUMA_PUBLIC_URL says.
            let mut e = decuma_mandant::Einstellungen::default();
            e.links = aus_umgebung.links;
            e.personen_max = aus_umgebung.personen_max;
            e.gehostet = aus_umgebung.gehostet;
            e.rechtstexte = aus_umgebung.rechtstexte;
            e
        } else {
            aus_umgebung
        };
        let zeitzone = decuma_commands::zeitzone::Zeitzone::from_env().map_err(anyhow::Error::msg)?;
        let grenzen = decuma_buchhaltung::Grenzen::from_env().map_err(anyhow::Error::msg)?;
        let netz = decuma_arbeit::webhook::Netz::from_env().map_err(anyhow::Error::msg)?;
        let mut email = decuma_arbeit::eingang::EmailEmpfang::from_env().map_err(anyhow::Error::msg)?;
        if dev && email.domain.is_none() {
            email.domain = Some("example.net".into());
        }
        let services = Services::default()
            .with(zeitzone)
            .with(grenzen)
            .with(netz)
            .with(email)
            .with(decuma_commands::secret_store::SecretStore::from_env(dev).map_err(anyhow::Error::msg)?)
            .with(objekte)
            .with(decuma_commands::ask::Limit::from_env().map_err(anyhow::Error::msg)?)
            .with(decuma_abschluss::VortragAusErklaerung(
                decuma_erklaerung::ertrag_befehle::vortrag_aus_erklaerung,
            ))
            .with_arc(ablage);
        let richtlinie = decuma_mandant::Richtlinie {
            rechtstexte: einstellungen.rechtstexte.clone(),
        };
        let mut services = services
            .with(einstellungen)
            .with(Mcp::from_env().map_err(anyhow::Error::msg)?);
        if dev {
            // A frozen dev clock (`decuma dev --clock`) must not lock out an authenticator app.
            services = services.with(decuma_mandant::TotpEchtzeit(Arc::new(SystemClock)));
        }
        let post: Arc<dyn Post> = if dev {
            let sammler = Arc::new(Sammler::default());
            services = services.with_arc(sammler.clone());
            sammler
        } else if let Some(smtp) = Smtp::from_env().map_err(anyhow::Error::msg)? {
            Arc::new(smtp)
        } else {
            tracing::warn!(
                "no SMTP server configured (DECUMA_SMTP_HOST): confirmation and reset links are written to this log"
            );
            Arc::new(Protokoll)
        };
        // The official eVATR interface only when configured (off by default), the fake in dev.
        if let Ok(url) = std::env::var("DECUMA_EVATR_URL") {
            services = services.with(decuma_ports::UstIdPruefung(Arc::new(Evatr { url }), "bzst"));
        } else if dev {
            services = services.with(decuma_ports::UstIdPruefung(Arc::new(decuma_ports::UstIdFake), "fake"));
        }
        let services = services
            .with(Postausgang(post))
            .with(Uebermittlungswege(vec![Arc::new(VonHand)]))
            .with(decuma_mandant::fristen::WeitereFristen(weitere_fristen))
            .with(decuma_mandant::fristen::Fristanpassungen(fristanpassungen));
        // The model ports (ADR 0045, 0049): the open build ships no provider. An embedding build
        // registers its own (https://decuma.de/en/docs/developers/ports-hooks); `decuma dev` offers the fakes with DECUMA_READING=fake
        // and DECUMA_DECISION=fake. Without a provider a Beleg is stored unread and no decision
        // is asked.
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let services = match (std::env::var("DECUMA_READING").unwrap_or_default().as_str(), dev) {
            ("", _) => services,
            ("fake", true) => {
                let fake = Arc::new(LesungFake::default());
                services.with(Lesung(fake.clone())).with_arc(fake)
            }
            (other, _) => bail!(
                "DECUMA_READING={other:?}: this build has no reading provider; the fake runs only under decuma dev (https://decuma.de/en/docs/developers/ports-hooks)"
            ),
        };
        let services = match std::env::var("DECUMA_DECISION").unwrap_or_default().as_str() {
            "" => services,
            // The fake under `decuma dev` answers what PUT /dev/entscheidung queued, else nothing.
            "fake" if dev => {
                let schwelle = env("DECUMA_DECISION_THRESHOLD")
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| (0.0..=1.0).contains(v))
                    .ok_or_else(|| anyhow::anyhow!("DECUMA_DECISION=fake needs DECUMA_DECISION_THRESHOLD (0 to 1)"))?;
                let fake = Arc::new(decuma_ports::EntscheidungFake::default());
                services
                    .with(decuma_ports::Entscheidung {
                        port: fake.clone(),
                        schwelle,
                    })
                    .with_arc(fake)
            }
            other => bail!(
                "DECUMA_DECISION={other:?}: this build has no decision provider; the fake runs only under decuma dev (https://decuma.de/en/docs/developers/ports-hooks)"
            ),
        };
        // The bank port (ADR 0051), off by default: `http` is the generic provider for a service the
        // operator runs (DECUMA_BANK_URL, DECUMA_BANK_API_KEY); `decuma dev` offers the fake with
        // DECUMA_BANK=fake (PUT /dev/bank). Without one, lines come by file or delivery.
        let services = match (std::env::var("DECUMA_BANK").unwrap_or_default().as_str(), dev) {
            ("", _) => services,
            ("http", _) => services.with(decuma_ports::bank::Bank(Arc::new(
                decuma_ports::bank::HttpBank::from_vars(env).map_err(anyhow::Error::msg)?,
            ))),
            ("fake", true) => {
                let fake = Arc::new(decuma_ports::bank::BankFake::default());
                services.with(decuma_ports::bank::Bank(fake.clone())).with_arc(fake)
            }
            (other, _) => {
                bail!("DECUMA_BANK={other:?}: this build has no such bank provider (http, or fake under decuma dev)")
            }
        };
        // The consent port (ADR 0058): live bank access per Mandant through a provider; `decuma dev`
        // offers the fake with DECUMA_BANK_CONSENT=fake (PUT /dev/bank_consent); `enable_banking` is the open
        // provider (DECUMA_BANK_EB_APP_ID, DECUMA_BANK_EB_KEY_FILE).
        let services = match (std::env::var("DECUMA_BANK_CONSENT").unwrap_or_default().as_str(), dev) {
            ("", _) => services,
            // Enable Banking with the operator's own application (ADR 0059).
            ("enable_banking", _) => {
                let clock = clock.clone();
                let eb = decuma_ports::enable_banking::EnableBanking::from_vars(env, Arc::new(move || clock.now()))
                    .map_err(anyhow::Error::msg)?;
                services.with(decuma_ports::bank::Consent(Arc::new(eb)))
            }
            ("fake", true) => {
                let fake = Arc::new(decuma_ports::bank::ConsentFake::default());
                services.with(decuma_ports::bank::Consent(fake.clone())).with_arc(fake)
            }
            (other, _) => bail!(
                "DECUMA_BANK_CONSENT={other:?}: this build has no such provider of the consent port (enable_banking, or fake under decuma dev)"
            ),
        };
        consent_needs_key(&services)?;
        // DECUMA_BANK_SYNC is checked here, so a value the job would not understand stops the start.
        bank_sync_on()?;
        // The port for Hinweise from a reading (Privat 1): no provider in the open build; `decuma
        // dev` offers the fake with DECUMA_NOTICE_SOURCE=fake. Without one only rule Hinweise exist.
        let services = match (std::env::var("DECUMA_NOTICE_SOURCE").unwrap_or_default().as_str(), dev) {
            ("", _) => services,
            ("fake", true) => {
                let fake = Arc::new(decuma_ports::HinweisquelleFake::default());
                services.with(decuma_ports::Hinweisquelle(fake.clone())).with_arc(fake)
            }
            (other, _) => bail!(
                "DECUMA_NOTICE_SOURCE={other:?}: this build has no such Hinweis provider; the fake runs only under decuma dev"
            ),
        };
        // The reading port for Bescheide (#58): no provider in the open build; `decuma dev` offers the
        // fake with DECUMA_BESCHEID_READING=fake. Without one the values of a Bescheid are typed.
        let services = match (
            std::env::var("DECUMA_BESCHEID_READING").unwrap_or_default().as_str(),
            dev,
        ) {
            ("", _) => services,
            ("fake", true) => {
                let fake = Arc::new(decuma_ports::bescheid::BescheidReaderFake::default());
                services
                    .with(decuma_ports::bescheid::BescheidReader(fake.clone()))
                    .with_arc(fake)
            }
            (other, _) => bail!(
                "DECUMA_BESCHEID_READING={other:?}: this build has no Bescheid reader; the fake runs only under decuma dev"
            ),
        };
        // ERiC with the Mandant's own certificate (ADR 0055): only with the flag eric; `decuma dev`
        // has the fake and never the library.
        let eric_an = registry.flags().iter().any(|(f, on)| f.name == "eric" && *on);
        let services = match (eric_an, dev) {
            (false, _) => services,
            (true, true) => {
                let fake = Arc::new(decuma_ports::eric::Fake::default());
                with_eric(services, fake.clone()).with_arc(fake)
            }
            (true, false) => with_eric(
                services,
                Arc::new(decuma_ports::eric::Worker::from_vars(env).map_err(anyhow::Error::msg)?),
            ),
        };
        // Web push needs the browser vendor's push service: only with the flag web_push.
        let push_an = registry.flags().iter().any(|(f, on)| f.name == "web_push" && *on);
        let services = match (push_an, dev) {
            (false, _) => services,
            (true, true) => services.with(decuma_arbeit::webpush::PushDienst(Arc::new(
                decuma_arbeit::webpush::PushSammler::default(),
            ))),
            (true, false) => {
                let netz = services
                    .get::<decuma_arbeit::webhook::Netz>()
                    .map_err(|e| anyhow::anyhow!(e.message))?;
                let w = decuma_arbeit::webpush::WebPush::from_env(netz, clock.clone()).map_err(anyhow::Error::msg)?;
                services.with(decuma_arbeit::webpush::PushDienst(Arc::new(w)))
            }
        };
        Ok(Self::with(db, clock, registry, auth, Arc::new(richtlinie), services))
    }

    /// The installation with the OCR fake as its reading port (tests; `decuma dev` with
    /// DECUMA_READING=fake).
    pub fn mit_lesung_fake(mut self) -> (Self, Arc<LesungFake>) {
        let fake = Arc::new(LesungFake::default());
        let services = (*self.exec.services)
            .clone()
            .with(Lesung(fake.clone()))
            .with_arc(fake.clone());
        self.exec.services = Arc::new(services);
        (self, fake)
    }

    /// The installation with the bank fake as its bank port (tests; `decuma dev` with DECUMA_BANK=fake).
    pub fn mit_bank_fake(mut self) -> (Self, Arc<decuma_ports::bank::BankFake>) {
        let fake = Arc::new(decuma_ports::bank::BankFake::default());
        let services = (*self.exec.services)
            .clone()
            .with(decuma_ports::bank::Bank(fake.clone()))
            .with_arc(fake.clone());
        self.exec.services = Arc::new(services);
        (self, fake)
    }

    /// The installation with the consent fake as its consent port (tests; `decuma dev` with
    /// DECUMA_BANK_CONSENT=fake).
    pub fn mit_consent_fake(mut self) -> (Self, Arc<decuma_ports::bank::ConsentFake>) {
        let fake = Arc::new(decuma_ports::bank::ConsentFake::default());
        let services = (*self.exec.services)
            .clone()
            .with(decuma_ports::bank::Consent(fake.clone()))
            .with_arc(fake.clone());
        self.exec.services = Arc::new(services);
        (self, fake)
    }

    /// The installation with the decision fake as its decision port, at `schwelle` (tests).
    pub fn mit_entscheidung_fake(mut self, schwelle: f64) -> (Self, Arc<decuma_ports::EntscheidungFake>) {
        let fake = Arc::new(decuma_ports::EntscheidungFake::default());
        let services = (*self.exec.services).clone().with(decuma_ports::Entscheidung {
            port: fake.clone(),
            schwelle,
        });
        self.exec.services = Arc::new(services);
        (self, fake)
    }

    /// The installation with the fake as its port for Hinweise from a reading (tests).
    pub fn mit_hinweisquelle_fake(mut self) -> (Self, Arc<decuma_ports::HinweisquelleFake>) {
        let fake = Arc::new(decuma_ports::HinweisquelleFake::default());
        let services = (*self.exec.services)
            .clone()
            .with(decuma_ports::Hinweisquelle(fake.clone()))
            .with_arc(fake.clone());
        self.exec.services = Arc::new(services);
        (self, fake)
    }

    /// The installation with the fake as its Bescheid reader (tests).
    pub fn mit_bescheid_reader_fake(mut self) -> (Self, Arc<decuma_ports::bescheid::BescheidReaderFake>) {
        let fake = Arc::new(decuma_ports::bescheid::BescheidReaderFake::default());
        let services = (*self.exec.services)
            .clone()
            .with(decuma_ports::bescheid::BescheidReader(fake.clone()))
            .with_arc(fake.clone());
        self.exec.services = Arc::new(services);
        (self, fake)
    }

    /// The installation with the collecting fake as its push port (tests).
    pub fn mit_push_fake(mut self) -> (Self, Arc<decuma_arbeit::webpush::PushSammler>) {
        let fake = Arc::new(decuma_arbeit::webpush::PushSammler::default());
        let services = (*self.exec.services)
            .clone()
            .with(decuma_arbeit::webpush::PushDienst(fake.clone()));
        self.exec.services = Arc::new(services);
        (self, fake)
    }

    /// The installation with one more way of transmission (the scripted way of the tests).
    pub fn mit_weg(mut self, weg: Arc<dyn Uebermittlungsweg>) -> Self {
        let mut wege = self
            .exec
            .services
            .get::<Uebermittlungswege>()
            .map(|w| w.0.clone())
            .unwrap_or_default();
        wege.push(weg);
        self.exec.services = Arc::new((*self.exec.services).clone().with(Uebermittlungswege(wege)));
        self
    }

    /// The installation with the fake as its ERiC worker (tests; the flag is the registry's).
    pub fn mit_eric_fake(self) -> (Self, Arc<decuma_ports::eric::Fake>) {
        let fake = Arc::new(decuma_ports::eric::Fake::default());
        let mut app = self.mit_eric(fake.clone());
        app.exec.services = Arc::new((*app.exec.services).clone().with_arc(fake.clone()));
        (app, fake)
    }

    /// The installation with this ERiC worker as its way (the drills with the official library).
    pub fn mit_eric(mut self, worker: Arc<dyn decuma_ports::eric::Eric>) -> Self {
        self.exec.services = Arc::new(with_eric((*self.exec.services).clone(), worker));
        self
    }

    /// The installation with the remote MCP endpoint switched as given.
    pub fn mit_mcp(mut self, m: Mcp) -> Self {
        self.exec.services = Arc::new((*self.exec.services).clone().with(m));
        self
    }

    /// The installation with the version `/health` shows (unset: no schema).
    pub fn mit_version(mut self, v: Version) -> Self {
        self.exec.services = Arc::new((*self.exec.services).clone().with(v));
        self
    }

    /// The installation with its registration policy (unset: open).
    pub fn mit_registrierung(mut self, r: decuma_mandant::Registrierung) -> Self {
        self.exec.services = Arc::new((*self.exec.services).clone().with(r));
        self
    }

    /// The address the links in mail point to, unless `DECUMA_PUBLIC_URL` set one.
    pub fn listening_on(&self, addr: SocketAddr) {
        if let Ok(e) = self.exec.services.get::<decuma_mandant::Einstellungen>() {
            e.basis_setzen(&format!("http://{addr}"));
        }
    }
}

/// Routes of `decuma serve`: health, and the REST API generated from the registry.
pub fn router(app: App) -> Router {
    routes(
        app,
        Routing {
            secure_cookie: true,
            dev: false,
        },
    )
}

/// The routes exactly as `decuma serve` builds them for its public address.
pub fn serve_router(app: App, public_url: &str) -> Router {
    routes(
        app,
        Routing {
            // Plain http (this machine, the home network) cannot carry a Secure cookie.
            secure_cookie: !public_url.trim().starts_with("http://"),
            dev: false,
        },
    )
}

/// How the routes are built; named fields, so that the two cannot be swapped.
struct Routing {
    /// The session cookie carries `Secure`.
    secure_cookie: bool,
    /// The routes of `decuma dev`: the bank logo route fetches the fake's local addresses too.
    dev: bool,
}

fn routes(app: App, Routing { secure_cookie, dev }: Routing) -> Router {
    // The body limit of the upload route lies 1 MB above the file limit, so that the Command
    // refuses an oversized file with its own `detail`; a far larger body is cut off by axum.
    let upload_limit = app
        .exec
        .services
        .get::<decuma_buchhaltung::Grenzen>()
        .map_or(25 * 1024 * 1024, |g| g.max_bytes)
        + 1024 * 1024;
    let api = decuma_api::router(Api {
        exec: app.exec.clone(),
        auth: app.auth.clone(),
        secure_cookie,
    });
    Router::new()
        .route("/health", get(health))
        .route(
            "/v1/files",
            post(dateien::hochladen).layer(DefaultBodyLimit::max(upload_limit)),
        )
        .route("/v1/files/{ref}", get(export::laden))
        .route(
            "/v1/bank_logo",
            if dev {
                get(bank_logo::laden_dev)
            } else {
                get(bank_logo::laden)
            },
        )
        .route(
            "/v1/inbox/{mandant}",
            post(eingang_webhook).layer(DefaultBodyLimit::max(upload_limit)),
        )
        .with_state(app.clone())
        .merge(api)
        .merge(match app.exec.services.get::<Mcp>().map(|m| *m) {
            Ok(m) if m != Mcp::Aus => mcp::routes(app, m),
            _ => Router::new(),
        })
        .fallback(web::datei)
}

/// Puts a panic catcher around every route of `router` (#233): a handler that panics answers the
/// neutral internal-error problem in the caller's language, the route goes to the log, and the
/// server keeps serving.
pub fn panik_abfangen(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(abfangen))
}

async fn abfangen(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    use futures_util::FutureExt;
    let route = format!("{} {}", req.method(), req.uri().path());
    let sprache = decuma_api::accept_language(req.headers()).unwrap_or_default();
    let web = decuma_api::is_web(req.headers());
    match std::panic::AssertUnwindSafe(next.run(req)).catch_unwind().await {
        Ok(r) => r,
        // texte() logs the message with the route; the caller reads only the neutral text.
        Err(_) => decuma_api::problem(
            &decuma_commands::Error::new(decuma_commands::Code::Internal, format!("handler panicked: {route}")),
            sprache,
            web,
        ),
    }
}

/// Routes of `decuma dev`: the served routes plus the dev-only ones. The session cookie lacks
/// `Secure` here, because the instance serves plain http on 127.0.0.1.
pub fn dev_router(app: App, clock: Arc<SettableClock>) -> Router {
    let mut dev = Router::new().route("/dev/clock", put(set_clock)).with_state(clock);
    dev = dev.merge(
        Router::new()
            .route(
                "/dev/email",
                post(dev_email).layer(DefaultBodyLimit::max(64 * 1024 * 1024)),
            )
            .with_state(app.clone()),
    );
    if let Ok(sammler) = app.exec.services.get::<Sammler>() {
        dev = dev.merge(
            Router::new()
                .route("/dev/post", get(post_liste))
                .route("/dev/post/abweisen", put(post_abweisen))
                .with_state(sammler),
        );
    }
    dev = dev.merge(
        Router::new()
            .route("/dev/takt", post(takt_route))
            .with_state(app.clone()),
    );
    if let Ok(fake) = app.exec.services.get::<LesungFake>() {
        dev = dev.merge(
            Router::new()
                .route("/dev/lesung", get(dateien::lesung_liste))
                .route("/dev/lesung/{hash}", put(dateien::lesung_setzen))
                .with_state(fake),
        );
    }
    if let Ok(fake) = app.exec.services.get::<decuma_ports::EntscheidungFake>() {
        dev = dev.merge(
            Router::new()
                .route("/dev/entscheidung", put(dateien::entscheidung_setzen))
                .with_state(fake),
        );
    }
    if let Ok(fake) = app.exec.services.get::<decuma_ports::bank::BankFake>() {
        dev = dev.merge(
            Router::new()
                .route("/dev/bank", put(dateien::bank_setzen))
                .with_state(fake),
        );
    }
    if let Ok(fake) = app.exec.services.get::<decuma_ports::bank::ConsentFake>() {
        dev = dev.merge(
            Router::new()
                .route("/dev/bank_consent", put(dateien::bank_consent_setzen))
                .route("/dev/bank_consent/logo", put(dateien::bank_logo_setzen))
                .route("/dev/bank_consent/prepare", put(dateien::bank_prepare_setzen))
                .route("/dev/bank_consent/page", get(dateien::bank_prepare_seite))
                .with_state(fake),
        );
    }
    if let Ok(fake) = app.exec.services.get::<decuma_ports::HinweisquelleFake>() {
        dev = dev.merge(
            Router::new()
                .route("/dev/hinweisquelle/{hash}", put(dateien::hinweisquelle_setzen))
                .with_state(fake),
        );
    }
    if let Ok(fake) = app.exec.services.get::<decuma_ports::bescheid::BescheidReaderFake>() {
        dev = dev.merge(
            Router::new()
                .route("/dev/bescheid_reading/{hash}", put(dateien::bescheid_reading_set))
                .with_state(fake),
        );
    }
    let einrichtung = Router::new()
        .route("/dev/einrichtungslink", post(einrichtungslink))
        .with_state(app.clone());
    routes(
        app,
        Routing {
            secure_cookie: false,
            dev: true,
        },
    )
    .merge(dev)
    .merge(einrichtung)
}

/// `decuma setup-link` of a dev instance, for the browser tests of the first access.
async fn einrichtungslink(State(app): State<App>) -> Result<Json<serde_json::Value>, String> {
    let call = Call {
        actor: Actor::System { name: "dev".into() },
        session: None,
        address: None,
        sprache: Default::default(),
        target: Target::Account(AccountId(Uuid::nil())),
        name: "installation.generate_setup_code".into(),
        payload: serde_json::json!({}),
        idempotency_key: None,
        begruendung: None,
        origin: None,
    };
    app.exec.execute(call).await.map(Json).map_err(|e| e.to_string())
}

async fn eingang_webhook(
    State(app): State<App>,
    axum::extract::Path(mandant): axum::extract::Path<String>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    decuma_arbeit::eingang::route(&app.exec, &mandant, &headers, body).await
}

#[derive(serde::Deserialize)]
struct DevEmail {
    an: String,
    von: String,
}

/// `POST /dev/email?an=..&von=..`: delivers the raw message in the body as the receiver would.
async fn dev_email(
    State(app): State<App>,
    axum::extract::Query(q): axum::extract::Query<DevEmail>,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let max = app
        .exec
        .services
        .get::<decuma_arbeit::eingang::EmailEmpfang>()
        .map_or(0, |e| e.max_bytes);
    let zu_gross = body.len() > max;
    let raw = (!zu_gross).then_some(&body[..]);
    let erlaubt = decuma_arbeit::eingang::absender_erlaubt(&app.exec, &q.an, &q.von).await;
    let raw = if matches!(erlaubt, Ok(Some(false))) { None } else { raw };
    match decuma_arbeit::eingang::zustellen(&app.exec, &q.an, &q.von, raw, zu_gross).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => decuma_api::problem(&e, Default::default(), false),
    }
}

#[derive(serde::Deserialize)]
struct Abweisen {
    an: String,
}

async fn post_abweisen(State(sammler): State<Arc<Sammler>>, Json(b): Json<Abweisen>) -> Json<serde_json::Value> {
    sammler.abweisen(&b.an);
    Json(serde_json::json!({ "an": b.an }))
}

async fn takt_route(State(app): State<App>) -> Json<serde_json::Value> {
    Json(takt(&app).await)
}

/// A step of the clock that is not due again by itself (issue, send after the run): a busy Mandant is
/// waited for, ten minutes at most (a transmission takes five).
async fn patient(app: &App, c: Call) -> Result<serde_json::Value, decuma_commands::Error> {
    for _ in 0..20 {
        match app.exec.execute(c.clone()).await {
            Err(e) if e.code == decuma_commands::Code::Busy => continue,
            r => return r,
        }
    }
    app.exec.execute(c).await
}

/// The visits of the instance clock under way.
struct Visits {
    running: tokio::task::JoinSet<(u32, u32)>,
    of: std::collections::HashMap<Uuid, tokio::task::AbortHandle>,
    places: Arc<tokio::sync::Semaphore>,
}

/// Visits at once: each may use connections of the pool, which the API shares.
// ponytail: so many Mandanten that stay busy hold up the others for ten minutes at most.
const VISITS: usize = 3;

impl Visits {
    fn new() -> Self {
        Visits {
            running: Default::default(),
            of: Default::default(),
            places: Arc::new(tokio::sync::Semaphore::new(VISITS)),
        }
    }

    /// Begins a visit of every Mandant that is not at its last one still, so a busy one keeps only its
    /// own due work waiting.
    async fn start(&mut self, app: &App) {
        oauth::klienten_aufraeumen(app).await;
        while self.running.try_join_next().is_some() {}
        self.of.retain(|_, t| !t.is_finished());
        let ids: Vec<Uuid> = sqlx::query_scalar("select id from takt")
            .fetch_all(&app.exec.pool)
            .await
            .unwrap_or_default();
        for m in ids {
            if self.of.contains_key(&m) {
                continue;
            }
            let (app, places) = (app.clone(), self.places.clone());
            let visit = self.running.spawn(async move {
                let _place = places.acquire_owned().await;
                visit(&app, m).await
            });
            self.of.insert(m, visit);
        }
    }
}

/// Runs the instance clock's work once for every Mandant it visits (ADR 0029): each due run of a
/// series as `recurring_invoice.execute` by the System named after the series, then issuing and sending
/// as the series' Regel where the series asks for it (the Freigaberichtlinie decides); each due date
/// of a recurring expense as `recurring_expense.execute` by the System named after it; and the
/// automatic Mahnungen as the System named `mahnwesen`. A refusal is logged as an attempt and
/// skipped; the clock never retries in a loop. It also removes apps that registered for OAuth
/// and never connected.
pub async fn takt(app: &App) -> serde_json::Value {
    let mut visits = Visits::new();
    visits.start(app).await;
    let (mut laeufe, mut mahnungen) = (0, 0);
    while let Some(done) = visits.running.join_next().await {
        let (l, m) = done.unwrap_or_default();
        laeufe += l;
        mahnungen += m;
    }
    serde_json::json!({ "laeufe": laeufe, "mahnungen": mahnungen })
}

/// The runs and Mahnungen of one Mandant.
async fn visit(app: &App, m: Uuid) -> (u32, u32) {
    let (mut laeufe, mut mahnungen) = (0, 0);
    let call = |actor: Actor, m: Uuid, name: &str, payload: serde_json::Value| Call {
        actor,
        session: None,
        address: None,
        sprache: Default::default(),
        target: Target::Mandant(MandantId(m)),
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    };
    let system = |name: &str| Actor::System { name: name.into() };
    let Ok(f) = app
        .exec
        .query(call(system("takt"), m, "schedule.due", serde_json::json!({})))
        .await
    else {
        return (0, 0);
    };
    for l in f["laeufe"].as_array().into_iter().flatten() {
        let serie = l["recurring_invoice_id"].as_str().unwrap_or_default().to_string();
        let p = serde_json::json!({ "recurring_invoice_id": serie, "date": l["date"] });
        let Ok(r) = app
            .exec
            .execute(call(
                system(&format!("serie:{serie}")),
                m,
                "recurring_invoice.execute",
                p,
            ))
            .await
        else {
            continue;
        };
        laeufe += 1;
        let (Some(rechnung), Ok(regel)) = (r["invoice_id"].as_str(), serie.parse::<Uuid>()) else {
            continue;
        };
        if l["ausstellen"] == true {
            let step = |name| {
                let p = serde_json::json!({ "invoice_id": rechnung });
                patient(app, call(Actor::Regel { id: regel }, m, name, p))
            };
            if step("invoice.issue").await.is_ok() && l["senden"] == true {
                let _ = step("invoice.send").await;
            }
        }
    }
    // Each due date of a recurring expense as `recurring_expense.execute` by the System named
    // after it: the expected expense, never a Buchung.
    for l in f["recurring_expense"].as_array().into_iter().flatten() {
        let id = l["recurring_expense_id"].as_str().unwrap_or_default().to_string();
        let p = serde_json::json!({ "recurring_expense_id": id, "termin": l["termin"] });
        if app
            .exec
            .execute(call(
                system(&format!("fixkosten:{id}")),
                m,
                "recurring_expense.execute",
                p,
            ))
            .await
            .is_ok()
        {
            laeufe += 1;
        }
    }
    for r in f["mahnungen"].as_array().into_iter().flatten() {
        let Ok(neu) = app
            .exec
            .execute(call(
                system("mahnwesen"),
                m,
                "dunning_notice.create",
                serde_json::json!({ "invoice_id": r }),
            ))
            .await
        else {
            continue;
        };
        mahnungen += 1;
        // Sent as a Regel, like a recurring invoice: the Freigaberichtlinie decides (shipped:
        // external_communication asks), never the installation's own right.
        if f["mahnungen_senden"] == true
            && let Some(id) = neu["mahnung_id"].as_str().and_then(|x| x.parse::<Uuid>().ok())
        {
            let p = serde_json::json!({ "mahnung_id": neu["mahnung_id"] });
            let _ = patient(app, call(Actor::Regel { id }, m, "dunning_notice.send", p)).await;
        }
    }
    (laeufe, mahnungen)
}

/// The instance clock: `takt` once a minute.
fn takt_job(app: App) -> decuma_commands::BoxFuture<'static, ()> {
    Box::pin(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(60));
        let mut visits = Visits::new();
        loop {
            t.tick().await;
            visits.start(&app).await;
        }
    })
}

/// The unattended reads of the Bankzugänge (ADR 0058): a round every five minutes; one process of
/// the installation reads at a time (advisory lock), the scheduler decides what is due.
/// `DECUMA_BANK_SYNC=off` switches it off (manual reads stay). Runs under `serve` and `decuma dev`.
/// A build that overrides [`Build::jobs`] adds this job to keep the same reads and the same switch.
pub fn bank_sync_job(app: App) -> decuma_commands::BoxFuture<'static, ()> {
    Box::pin(async move {
        if !bank_sync_on().unwrap_or(false) {
            tracing::info!("unattended bank reads are off (DECUMA_BANK_SYNC)");
            return;
        }
        let mut t = tokio::time::interval(std::time::Duration::from_secs(300));
        loop {
            t.tick().await;
            if let Err(e) = decuma_buchhaltung::bank_schedule::round(&app.exec).await {
                tracing::error!(code = e.code.as_str(), "the round of bank reads failed: {}", e.message);
            }
        }
    })
}

/// `DECUMA_BANK_SYNC`: unset, `on`, `true` or `1` reads; `off`, `false` or `0` does not (any case);
/// anything else is an error, which the start of `serve` and `decuma dev` refuses. Public for a build
/// that runs [`decuma_buchhaltung::bank_schedule::round`] in a job of its own (its own health
/// reporting per round) instead of [`bank_sync_job`]: it honours the same switch, as
/// `bank_sync_on().unwrap_or(false)` there does.
pub fn bank_sync_on() -> Result<bool> {
    bank_sync_from(std::env::var("DECUMA_BANK_SYNC").ok().as_deref())
}

fn bank_sync_from(v: Option<&str>) -> Result<bool> {
    let v = v.unwrap_or_default();
    match v.trim().to_ascii_lowercase().as_str() {
        "" | "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        _ => bail!("DECUMA_BANK_SYNC={v:?}: use off (or false, 0) to stop the unattended bank reads; unset reads"),
    }
}

fn unused_job(app: App) -> decuma_commands::BoxFuture<'static, ()> {
    Box::pin(async move {
        let mut t = tokio::time::interval(std::time::Duration::from_secs(600));
        loop {
            t.tick().await;
            if let Err(e) = drop_unused(&app.exec).await {
                tracing::error!("answers nobody used are not dropped: {}", e.message);
            }
        }
    })
}

/// Drops the answers of model ports no Command used in time (`Executor::drop_unused`), of every
/// Mandant; one that fails does not keep the others. Returns how many had consumed something.
// ponytail: one transaction per Mandant each time; an index table if the Mandanten are many.
pub async fn drop_unused(exec: &decuma_commands::Executor) -> Result<usize, decuma_commands::Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select id from mandant_verzeichnis")
        .fetch_all(&exec.pool)
        .await?;
    let mut n = 0;
    for m in ids {
        match exec.drop_unused(Target::Mandant(MandantId(m))).await {
            Ok(k) => n += k,
            Err(e) => tracing::error!(mandant = %m, "answers nobody used are not dropped: {}", e.message),
        }
    }
    Ok(n)
}

async fn post_liste(State(sammler): State<Arc<Sammler>>) -> Json<Vec<decuma_ports::Nachricht>> {
    Json(sammler.liste())
}

/// The deployed version that `/health` shows (decuma #57): the commits a release script compiled
/// in (`DECUMA_COMMIT` of the build's own repository, `DECUMA_OPEN_COMMIT` of open-decuma; absent in
/// other builds) and the newest migration of the build, which `migrate` applied before `serve`.
#[derive(Clone, Copy, Default)]
pub struct Version {
    pub schema: Option<i64>,
}

impl Version {
    pub fn of(m: &decuma_store::Migrator) -> Self {
        Version {
            schema: m.migrations.iter().map(|m| m.version).max(),
        }
    }
}

async fn health(State(app): State<App>) -> Json<serde_json::Value> {
    let db = sqlx::query("select 1").execute(&app.exec.pool).await.is_ok();
    let time = app.exec.clock.now();
    // Today as the commands see it (ctx.heute): the instance clock in the installation's time
    // zone, so the app never takes the year or a default date from the browser.
    let zeitzone = app
        .exec
        .services
        .get::<decuma_commands::zeitzone::Zeitzone>()
        .map(|z| *z)
        .unwrap_or_default();
    Json(
        serde_json::json!({ "status": if db { "ok" } else { "database unreachable" }, "time": time, "today": zeitzone.tag(time),
            "version": { "commit": option_env!("DECUMA_COMMIT"), "open_decuma": option_env!("DECUMA_OPEN_COMMIT"),
                         "schema": app.exec.services.get::<Version>().map(|v| v.schema).unwrap_or_default() } }),
    )
}

#[derive(serde::Deserialize)]
struct ClockBody {
    time: DateTime<Utc>,
}

async fn set_clock(State(clock): State<Arc<SettableClock>>, Json(body): Json<ClockBody>) -> Json<serde_json::Value> {
    clock.set(body.time);
    Json(serde_json::json!({ "time": clock.now() }))
}

#[derive(serde::Deserialize)]
struct Seed {
    #[serde(rename = "time")]
    zeit: DateTime<Utc>,
    #[serde(rename = "steps")]
    schritte: Vec<Schritt>,
}

#[derive(serde::Deserialize)]
struct Schritt {
    command: String,
    payload: serde_json::Value,
    /// The instance time from this step on.
    #[serde(default)]
    #[serde(rename = "time")]
    zeit: Option<DateTime<Utc>>,
    /// Variable holding the Account the step acts as; none means anonymous, `system` the
    /// installation itself.
    #[serde(default)]
    als: Option<String>,
    /// Variable holding the Mandant the step acts on; none means the Account.
    #[serde(default)]
    auf: Option<String>,
    /// Variable holding the Account a step of the installation acts on.
    #[serde(default)]
    konto: Option<String>,
    /// Result fields to keep as variables: name -> field. A string `"$name"` anywhere in a later
    /// payload is replaced by the variable.
    #[serde(default)]
    merke: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    #[serde(rename = "rationale")]
    begruendung: Option<String>,
    /// The step is a query (its result only feeds `merke`).
    #[serde(default)]
    abfrage: bool,
    /// The step must be refused (a scenario checks the refusal's wording).
    #[serde(default)]
    abgelehnt: bool,
    /// After the step the outbox is delivered (the Regel engine, webhooks, notifications), as
    /// the server would.
    #[serde(default)]
    zustellen: bool,
}

fn einsetzen(v: &mut serde_json::Value, vars: &std::collections::BTreeMap<String, serde_json::Value>) -> Result<()> {
    match v {
        serde_json::Value::String(s) if s.starts_with('$') => {
            *v = vars
                .get(&s[1..])
                .cloned()
                .with_context(|| format!("seed variable {s} not set"))?;
        }
        // A variable inside a text (`gruppe.$anlage`): replaced by its value.
        serde_json::Value::String(s) if s.contains('$') => {
            let (vor, name) = s.split_once('$').unwrap_or_default();
            let w = vars
                .get(name)
                .and_then(|x| x.as_str())
                .with_context(|| format!("seed variable ${name} not set"))?;
            *v = serde_json::Value::String(format!("{vor}{w}"));
        }
        serde_json::Value::Array(a) => a.iter_mut().try_for_each(|x| einsetzen(x, vars))?,
        serde_json::Value::Object(o) => o.values_mut().try_for_each(|x| einsetzen(x, vars))?,
        _ => {}
    }
    Ok(())
}

/// Replays a named seed as Commands at its fixed clock (moved by steps that name a `zeit`), so
/// that the Command-Log of the seeded Mandant is complete. Returns the variables it kept.
fn seed_text(name: &str) -> Result<&'static str> {
    Ok(match name {
        "muster-gmbh" => include_str!("../../../tests/fixtures/seeds/muster-gmbh.json"),
        "muster-haushalt" => include_str!("../../../tests/fixtures/seeds/muster-haushalt.json"),
        "muster-gmbh-jahresabschluss" => include_str!("../../../tests/fixtures/seeds/muster-gmbh-jahresabschluss.json"),
        "muster-freiberuflerin" => include_str!("../../../tests/fixtures/seeds/muster-freiberuflerin.json"),
        "muster-gmbh-verwaltung" => include_str!("../../../tests/fixtures/seeds/muster-gmbh-verwaltung.json"),
        "muster-gmbh-lohn" => include_str!("../../../tests/fixtures/seeds/muster-gmbh-lohn.json"),
        other => bail!("unknown seed {other}; known: {}", SEEDS.join(", ")),
    })
}

/// The names of every seed `seed` loads; each is loaded by at least one integration test
/// (`Some("<seed>")` in crates/decuma-server/tests, a copy of its seeded template).
pub const SEEDS: [&str; 6] = [
    "muster-gmbh",
    "muster-haushalt",
    "muster-gmbh-jahresabschluss",
    "muster-freiberuflerin",
    "muster-gmbh-verwaltung",
    "muster-gmbh-lohn",
];

/// E-mail and password of the first person a seed registers: what `decuma dev` prints to sign in with.
pub fn seed_zugang(name: &str) -> Result<(String, String)> {
    let seed: Seed = serde_json::from_str(seed_text(name)?)?;
    let p = seed
        .schritte
        .iter()
        .find(|s| s.command == "account.register")
        .map(|s| &s.payload)
        .with_context(|| format!("seed {name} registers no person"))?;
    let feld = |k: &str| {
        p[k].as_str()
            .map(String::from)
            .with_context(|| format!("seed {name}: no {k}"))
    };
    Ok((feld("email")?, feld("password")?))
}

pub async fn seed(app: &App, name: &str) -> Result<std::collections::BTreeMap<String, String>> {
    seed_until(app, name, None).await
}

/// The seed replayed up to and including step `until` (1-based, `decuma dev --until-step`), all
/// steps without it.
pub async fn seed_until(
    app: &App,
    name: &str,
    until: Option<usize>,
) -> Result<std::collections::BTreeMap<String, String>> {
    let text = seed_text(name)?;
    let mut a = Abspielen::neu(app, name, text, Default::default()).await?;
    if let Some(n) = until {
        a.bis(n)?;
    }
    while a.schritt().await?.is_some() {}
    Ok(a.variablen())
}

/// A seed replayed step by step (the scenario runner checks between steps).
pub struct Abspielen {
    name: String,
    exec: Executor,
    pub clock: Arc<SettableClock>,
    dispatcher: decuma_commands::outbox::Dispatcher,
    vars: std::collections::BTreeMap<String, serde_json::Value>,
    schritte: std::collections::VecDeque<Schritt>,
    gesamt: usize,
    sprache: decuma_commands::Sprache,
}

impl Abspielen {
    pub async fn neu(app: &App, name: &str, text: &str, sprache: decuma_commands::Sprache) -> Result<Self> {
        let seed: Seed = serde_json::from_str(text)?;
        // The seed books against the rule data of this build; loading is idempotent.
        decuma_regelwerk::laden(&app.exec.pool, &decuma_regelwerk::eingebaut(), seed.zeit).await?;
        let mut exec = app.exec.clone();
        // The seed is the installation: it registers its persons whatever the policy says.
        exec.services = Arc::new((*exec.services).clone().with(decuma_mandant::Registrierung::Offen));
        let clock = Arc::new(SettableClock::new(seed.zeit));
        exec.clock = clock.clone();
        // Webhook targets of the seed resolve to a closed local port: deliveries fail without the
        // network, the same every time.
        let netz = decuma_arbeit::webhook::Netz {
            erlaubt: decuma_arbeit::webhook::netze_lesen("127.0.0.1/32").map_err(anyhow::Error::msg)?,
            aufloesen: Arc::new(|_, port| {
                Box::pin(async move { Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))]) })
            }),
        };
        exec.services = Arc::new((*exec.services).clone().with(netz));
        let dispatcher =
            decuma_commands::outbox::Dispatcher::new(exec.pool.clone(), clock.clone(), decuma_arbeit::consumers(&exec));
        Ok(Self {
            name: name.into(),
            exec,
            clock,
            dispatcher,
            vars: Default::default(),
            gesamt: seed.schritte.len(),
            schritte: seed.schritte.into(),
            sprache,
        })
    }

    /// Continues from a database the seed was already replayed into (a copy of its seeded
    /// template): the variables it kept.
    pub fn mit_variablen(mut self, vars: &std::collections::BTreeMap<String, String>) -> Self {
        self.schritte.clear();
        self.vars.extend(
            vars.iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone()))),
        );
        self
    }

    /// Keeps the first `n` steps only (1-based, `--until-step`); refused past the last step.
    pub fn bis(&mut self, n: usize) -> Result<()> {
        if n == 0 || n > self.gesamt {
            bail!(
                "--until-step {n}: the seed {} has steps 1 to {}",
                self.name,
                self.gesamt
            );
        }
        self.schritte.truncate(n);
        Ok(())
    }

    /// The variables kept so far (strings only).
    pub fn variablen(&self) -> std::collections::BTreeMap<String, String> {
        self.vars
            .iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect()
    }

    fn id(&self, n: &str) -> Result<Uuid> {
        self.vars
            .get(n)
            .and_then(|v| v.as_str())
            .and_then(|v| v.parse().ok())
            .with_context(|| format!("seed variable {n} not set"))
    }

    /// A call as the Account of variable `als` on the Mandant of variable `auf`.
    fn call(
        &self,
        als: Option<&str>,
        auf: Option<&str>,
        konto: Option<&str>,
        name: &str,
        payload: serde_json::Value,
        begruendung: Option<String>,
    ) -> Result<Call> {
        let actor = match als {
            Some("system") => Actor::System { name: "seed".into() },
            Some(n) => Actor::Human {
                account_id: AccountId(self.id(n)?),
            },
            None => Actor::Anonymous,
        };
        let target = match (auf, konto, &actor) {
            (Some(n), _, _) => Target::Mandant(MandantId(self.id(n)?)),
            (None, Some(n), _) => Target::Account(AccountId(self.id(n)?)),
            (None, None, Actor::Human { account_id }) => Target::Account(*account_id),
            (None, None, _) => Target::Account(AccountId(Uuid::nil())),
        };
        Ok(Call {
            actor,
            session: None,
            address: None,
            sprache: self.sprache,
            target,
            name: name.into(),
            payload,
            idempotency_key: None,
            begruendung: Some(begruendung.unwrap_or_else(|| format!("Seed {}", self.name))),
            origin: None,
        })
    }

    /// A query as `als` on `auf` at the current clock.
    pub async fn abfrage(
        &self,
        als: &str,
        auf: &str,
        name: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, decuma_commands::Error> {
        let call = self
            .call(Some(als), Some(auf), None, name, payload, None)
            .map_err(|e| decuma_commands::Error::new(decuma_commands::Code::Validation, e.to_string()))?;
        self.exec.query(call).await
    }

    /// Runs the next step: None at the end, else the step's index, Command and result (a refusal
    /// is an error of the step).
    pub async fn schritt(&mut self) -> Result<Option<(usize, String, serde_json::Value)>> {
        let Some(mut s) = self.schritte.pop_front() else {
            return Ok(None);
        };
        if let Some(z) = s.zeit {
            self.clock.set(z);
        }
        einsetzen(&mut s.payload, &self.vars)?;
        let call = self.call(
            s.als.as_deref(),
            s.auf.as_deref(),
            s.konto.as_deref(),
            &s.command,
            s.payload,
            s.begruendung,
        )?;
        let out = if s.abfrage {
            self.exec.query(call).await
        } else {
            self.exec.execute(call).await
        };
        // A step meant to be refused yields the refusal as the caller reads it.
        let out = match (out, s.abgelehnt) {
            (Err(e), true) => {
                serde_json::json!({ "code": e.code.as_str(), "detail": e.detail(self.sprache), "next_step": e.next_step(self.sprache) })
            }
            (Ok(r), true) => bail!("seed step {} was not refused: {r}", s.command),
            (r, false) => r.with_context(|| format!("seed step {}", s.command))?,
        };
        if s.zustellen {
            while self
                .dispatcher
                .run_once()
                .await
                .map_err(|e| anyhow::anyhow!(e.message))?
                > 0
            {}
        }
        for (var_name, field) in s.merke {
            let v = out
                .pointer(&format!("/{}", field.replace('.', "/")))
                .map(|v| match v.as_i64() {
                    Some(n) => serde_json::Value::String(n.to_string()),
                    None => v.clone(),
                })
                .with_context(|| format!("seed: no {field} in the result of {}", s.command))?;
            self.vars.insert(var_name, v);
        }
        Ok(Some((self.gesamt - self.schritte.len() - 1, s.command, out)))
    }
}

/// Serves the router and runs the outbox dispatcher, with the built-in consumers and then
/// `consumers` (`Build::consumers`), until SIGINT or SIGTERM.
pub async fn serve(
    app: App,
    router: Router,
    jobs: Vec<decuma_commands::BoxFuture<'static, ()>>,
    consumers: Vec<Arc<dyn decuma_commands::outbox::Consumer>>,
    listen: SocketAddr,
    ready: impl FnOnce(SocketAddr),
) -> Result<()> {
    let mut all = decuma_arbeit::consumers(&app.exec);
    all.extend(consumers);
    // The delivery state is kept per name: two consumers under one name would skip each other's Events.
    let mut names: Vec<_> = all.iter().map(|c| c.name()).collect();
    names.sort_unstable();
    if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
        bail!("two outbox consumers are named {}", w[0]);
    }
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    ready(listener.local_addr()?);
    let dispatcher = decuma_commands::outbox::Dispatcher::new(app.exec.pool.clone(), app.exec.clock.clone(), all);
    let worker = tokio::spawn(dispatcher.run(std::time::Duration::from_millis(500)));
    let mut jobs: Vec<_> = jobs.into_iter().map(tokio::spawn).collect();
    jobs.push(tokio::spawn(decuma_arbeit::benachrichtigung::fristen_job(
        app.exec.clone(),
    )));
    if let Some(addr) = std::env::var("DECUMA_EMAIL_INBOUND")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        let smtp = tokio::net::TcpListener::bind(addr.trim())
            .await
            .with_context(|| format!("DECUMA_EMAIL_INBOUND: cannot listen on {addr}"))?;
        tracing::info!(%addr, "e-mail receiver listening");
        jobs.push(tokio::spawn(decuma_arbeit::smtp::dienen(smtp, app.exec.clone())));
    }
    // The peer address counts for the rate limits when no proxy names the caller.
    let served = axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown())
        .await;
    // A transmission whose caller hung up still runs here; its answer is worth the wait (ADR 0055).
    if let Ok(eric) = app.exec.services.get::<decuma_ports::eric::Installed>()
        && !eric.drain(std::time::Duration::from_secs(300)).await
    {
        tracing::error!(
            "a transmission to ELSTER did not end before the stop; its outcome is unknown until a person resolves it"
        );
    }
    worker.abort();
    jobs.iter().for_each(|j| j.abort());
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

/// Switches the second factor on for the Account of a session token, as that person would with
/// their authenticator app (tests and scripted set-ups of critical Commands, ADR 0036). Returns
/// the base32 secret.
pub async fn zweiter_faktor_einschalten(app: &App, token: &str, passwort: &str) -> Result<String> {
    let account: Uuid = token.split('.').nth(1).context("no session token")?.parse()?;
    let sitzung: Uuid = token.split('.').nth(2).context("no session token")?.parse()?;
    let call = |name: &str, payload: serde_json::Value| Call {
        actor: Actor::Human {
            account_id: AccountId(account),
        },
        // The session of the token stays; the confirmation ends every other one.
        session: Some(sitzung),
        address: None,
        sprache: Default::default(),
        target: Target::Account(AccountId(account)),
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    };
    let f = app
        .exec
        .execute(call(
            "account.second_factor.set_up",
            serde_json::json!({ "password": passwort }),
        ))
        .await?;
    let secret = f["secret"].as_str().context("no secret")?.to_string();
    // The step before: a code is used once, so a sign-in at the instance time stays possible.
    let code =
        decuma_mandant::totp_code(&secret, app.exec.clock.now() - chrono::Duration::seconds(30)).context("secret")?;
    app.exec
        .execute(call(
            "account.second_factor.confirm",
            serde_json::json!({ "code": code }),
        ))
        .await?;
    Ok(secret)
}

/// The step-up of a person's session as the app does it (ADR 0036), for tests and scripted
/// set-ups: switches the second factor on if it is off, else records what
/// `session.confirm_second_factor` records after a right code. Marked Commands of the session of
/// `token` then pass for `decuma_commands::STEP_UP_VALIDITY` from the instance time.
pub async fn step_up(app: &App, token: &str, passwort: &str) -> Result<()> {
    let account: Uuid = token.split('.').nth(1).context("no session token")?.parse()?;
    let sitzung: Uuid = token.split('.').nth(2).context("no session token")?.parse()?;
    let mut tx = decuma_store::begin_account(&app.exec.pool, AccountId(account)).await?;
    let an: bool = sqlx::query_scalar("select totp_aktiv from account where account_id = $1")
        .bind(account)
        .fetch_one(&mut *tx)
        .await?;
    if !an {
        drop(tx);
        // Switching it on confirms a code in this session.
        return zweiter_faktor_einschalten(app, token, passwort).await.map(|_| ());
    }
    sqlx::query("update sitzung set second_factor_at = $2 where id = $1")
        .bind(sitzung)
        .bind(app.exec.clock.now())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// The confirmation interface of the BZSt (eVATR, kb umsatzsteuer/ust-idnr-pruefung.md): POST of the
/// query as JSON, the answer's record returned unchanged whatever the HTTP code (its `status`
/// decides). Configured with DECUMA_EVATR_URL (for example
/// https://api.evatr.vies.bzst.de/app/v1/abfrage); no automatic retry (the BZSt asks for none).
struct Evatr {
    url: String,
}

impl decuma_ports::UstId for Evatr {
    fn abfragen<'a>(
        &'a self,
        a: &'a decuma_ports::Bestaetigungsanfrage,
    ) -> decuma_ports::BoxFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async move {
            let r = reqwest::Client::new()
                .post(&self.url)
                .timeout(std::time::Duration::from_secs(30))
                .json(a)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            r.json::<serde_json::Value>().await.map_err(|e| e.to_string())
        })
    }
}

/// Granted Fristverlängerungen (Verwaltung 1b) move the Frist they name.
fn fristanpassungen(
    ctx: &mut decuma_commands::Ctx,
) -> decuma_commands::BoxFuture<'_, Result<Vec<decuma_mandant::fristen::Fristanpassung>, decuma_commands::Error>> {
    Box::pin(decuma_verwaltung::antrag::fristanpassungen(ctx))
}

/// The Fristen of crates the Fristen part cannot depend on: the Einkommensteuererklärung, the
/// Zusammenfassende Meldung, the Einspruchsfristen of open Bescheide, Feststellung, Offenlegung and the further duties (Verwaltung 1).
fn weitere_fristen(
    ctx: &mut decuma_commands::Ctx,
    jahr: i32,
) -> decuma_commands::BoxFuture<'_, Result<Vec<decuma_mandant::fristen::Frist>, decuma_commands::Error>> {
    Box::pin(async move {
        let mut v = decuma_privat::weitere_fristen(ctx, jahr).await?;
        v.extend(decuma_meldung::zm::fristen(ctx, jahr).await?);
        v.extend(decuma_verwaltung::bescheide::fristen(ctx, jahr).await?);
        v.extend(decuma_verwaltung::kalender::fristen(ctx, jahr).await?);
        v.extend(decuma_verwaltung::antrag::fristen(ctx, jahr).await?);
        v.extend(decuma_verwaltung::androhung::fristen(ctx, jahr).await?);
        v.extend(decuma_verwaltung::zahlungsplan::fristen(ctx, jahr).await?);
        // No returns for a year that ended before the first Geschäftsjahr began.
        if let Some(st) = chrono::NaiveDate::from_ymd_opt(jahr, 12, 31)
            && decuma_verwaltung::kalender::jahrespflichten(ctx, st).await?
        {
            v.extend(decuma_erklaerung::fristen::jahreserklaerungen(ctx, jahr).await?);
        }
        // Payroll is a right of its own (Work 1): a member without it sees no payroll Fristen.
        if decuma_mandant::richtlinie::sieht_lohn(ctx).await? {
            v.extend(decuma_lohn::fristen::fristen(ctx, jahr).await?);
        }
        Ok(v)
    })
}

#[test]
fn dev_prints_the_account_of_its_own_seed() {
    assert_eq!(seed_zugang("muster-gmbh").unwrap().0, "erika.muster@example.com");
    assert_eq!(seed_zugang("muster-haushalt").unwrap().0, "max.mustermann@example.com");
}

#[cfg(test)]
mod bank_sync_tests {
    /// `DECUMA_BANK_SYNC`: unset or on reads, the off values do not, anything else is refused.
    #[test]
    fn bank_sync_is_off_only_when_switched_off_and_refuses_other_values() {
        for v in [None, Some(""), Some("on"), Some("TRUE"), Some("1")] {
            assert!(super::bank_sync_from(v).unwrap(), "{v:?}");
        }
        for v in ["off", "OFF", " false", "0"] {
            assert!(!super::bank_sync_from(Some(v)).unwrap(), "{v}");
        }
        assert!(super::bank_sync_from(Some("sometimes")).is_err());
    }
}

#[cfg(test)]
mod dry_run_tests {
    use super::*;

    /// Fails closed: a service the dry run does not know is not there, a known one stays.
    #[test]
    fn dry_run_keeps_only_the_services_it_knows() {
        struct Unbekannt;
        let s = Services::default()
            .with(Unbekannt)
            .with(decuma_mandant::Registrierung::Offen);
        let d = dry_run_services(&s);
        assert!(d.get::<Unbekannt>().is_err());
        assert!(d.get::<decuma_mandant::Registrierung>().is_ok());
    }

    /// A consent provider keeps its sessions in the secret store: without the key the server does
    /// not start, instead of refusing the first person who connects a bank.
    #[test]
    fn a_consent_provider_without_the_secret_key_stops_the_start() {
        let consent = decuma_ports::bank::Consent(Arc::new(decuma_ports::bank::ConsentFake::default()));
        let key = decuma_commands::secret_store::SecretStore::with_key([1; 32]);
        assert!(consent_needs_key(&Services::default().with(consent.clone())).is_err());
        assert!(consent_needs_key(&Services::default().with(consent).with(key)).is_ok());
        assert!(consent_needs_key(&Services::default()).is_ok());
    }
}

#[cfg(test)]
mod seed_tests {
    /// Every file of tests/fixtures/seeds is a seed `decuma dev --seed` knows, registers a person to
    /// sign in with, and is loaded by an integration test (a seed nobody loads breaks unseen).
    #[test]
    fn every_seed_file_is_known_and_loaded_by_a_test() {
        let wurzel = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let tests: String = std::fs::read_dir(wurzel.join("tests"))
            .unwrap()
            .filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok())
            .collect();
        let mut dateien: Vec<String> = std::fs::read_dir(wurzel.join("../../tests/fixtures/seeds"))
            .unwrap()
            .map(|e| e.unwrap().path().file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        dateien.sort();
        let mut bekannt = super::SEEDS.map(String::from).to_vec();
        bekannt.sort();
        assert_eq!(dateien, bekannt);
        for s in super::SEEDS {
            super::seed_zugang(s).unwrap();
            assert!(tests.contains(&format!("Some(\"{s}\")")), "no test loads the seed {s}");
        }
    }
}
