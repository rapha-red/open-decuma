//! PostgreSQL access: roles, migrations, the per-transaction Mandant and Account settings
//! for row-level security, throwaway databases for local instances, and the isolation suite.

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use anyhow::{Context, Result};
use decuma_core::{AccountId, MandantId};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::{Connection, Executor, PgConnection, Postgres, Transaction};

pub mod isolation;

/// Owns the schema and runs the migrations.
pub const OWNER_ROLE: &str = "decuma_owner";
/// The role the server connects with: owns nothing, no superuser, no BYPASSRLS.
pub const APP_ROLE: &str = "decuma_app";
/// Owns the deletion procedure; the only role the insert-only trigger lets delete.
pub const DELETION_ROLE: &str = "decuma_deletion";

/// The table classification of the open layer, read by the isolation suite.
pub const TABLES_TOML: &str = include_str!("../tables.toml");

/// The Mandant tables the export leaves out (section `not_exported` of `tables.toml`).
pub fn not_exported() -> Vec<String> {
    let t: toml::Table = TABLES_TOML.parse().expect("tables.toml parses");
    t.get("not_exported")
        .and_then(|v| v.as_table())
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default()
}

/// The Mandant tables the export leaves out, with the reason (for the manifest).
pub fn not_exported_reasons() -> Vec<(String, String)> {
    let t: toml::Table = TABLES_TOML.parse().expect("tables.toml parses");
    t.get("not_exported")
        .and_then(|v| v.as_table())
        .map(|t| {
            t.iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// The classes of the export for a person without "Sieht Lohn" (sections `payroll` and
/// `without_payroll_rows` of `tables.toml`): the payroll tables with what they hold, and the tables
/// exported without the rows that name payroll.
pub fn payroll_classes() -> (BTreeMap<String, String>, BTreeSet<String>) {
    let t: toml::Table = TABLES_TOML.parse().expect("tables.toml parses");
    let lohn = t["payroll"].as_table().expect("a table of reasons");
    let zeilen = t["without_payroll_rows"]["tables"]
        .as_array()
        .expect("a list of tables");
    (
        lohn.iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string()))
            .collect(),
        zeilen.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
    )
}

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!();

/// Creates the three roles if absent. Needs a superuser (or CREATEROLE) connection.
/// Run once per PostgreSQL cluster; `decuma dev` does it with the role names as passwords.
pub async fn bootstrap_roles(admin: &mut PgConnection, owner_password: &str, app_password: &str) -> Result<()> {
    for (role, attrs, password) in [
        (OWNER_ROLE, "login", Some(owner_password)),
        (APP_ROLE, "login nosuperuser nobypassrls", Some(app_password)),
        (DELETION_ROLE, "nologin nosuperuser nobypassrls", None),
    ] {
        let exists: bool = sqlx::query_scalar("select exists(select 1 from pg_roles where rolname = $1)")
            .bind(role)
            .fetch_one(&mut *admin)
            .await?;
        if exists {
            continue;
        }
        let sql: String =
            sqlx::query_scalar("select format('create role %I %s password %L', $1::text, $2::text, $3::text)")
                .bind(role)
                .bind(attrs)
                .bind(password)
                .fetch_one(&mut *admin)
                .await?;
        admin.execute(sqlx::AssertSqlSafe(sql)).await?;
    }
    admin
        .execute(sqlx::AssertSqlSafe(format!("grant {DELETION_ROLE} to {OWNER_ROLE}")))
        .await?;
    Ok(())
}

pub use sqlx::migrate::Migrator;

/// The open migrations followed by those of further crates of a build (version numbers that do
/// not collide, the hosted ones from 1001 on), as one migrator.
/// ponytail: builds the migrator through sqlx's semver-exempt public fields; pinned by Cargo.lock.
pub fn migrator(extra: &[&Migrator]) -> Migrator {
    let mut all: Vec<_> = MIGRATOR.migrations.iter().cloned().collect();
    for m in extra {
        all.extend(m.migrations.iter().cloned());
    }
    all.sort_by_key(|m| m.version);
    Migrator {
        migrations: std::borrow::Cow::Owned(all),
        ..Migrator::DEFAULT
    }
}

/// Runs the open migrations; the connection must be the owner role.
pub async fn migrate(owner: &PgPool) -> Result<()> {
    migrate_with(owner, &MIGRATOR).await
}

pub async fn migrate_with(owner: &PgPool, migrator: &Migrator) -> Result<()> {
    migrator.run(owner).await.context("migration failed")
}

pub async fn connect(url: &str) -> Result<PgPool> {
    connect_with(PgConnectOptions::from_str(url)?).await
}

/// The pool of `serve` (and the operator's commands on the server): refused when its role can read
/// past row-level security, since many reads rely on it alone to keep the Mandanten apart. A
/// superuser, BYPASSRLS (also of a role it can become), or the owner of a table (who can switch its
/// policies off) is refused with the reason and the next step; `migrate` connects as the owner with
/// [`connect`].
pub async fn connect_app(url: &str) -> Result<PgPool> {
    let pool = connect(url).await?;
    let (role, superuser, bypass, owns): (String, bool, bool, Option<String>) = sqlx::query_as(
        "select current_user::text,
           exists(select 1 from pg_roles r where r.rolsuper and pg_has_role(current_user, r.oid, 'MEMBER')),
           exists(select 1 from pg_roles r where r.rolbypassrls and pg_has_role(current_user, r.oid, 'MEMBER')),
           (select c.relname::text from pg_class c where c.relkind in ('r', 'p')
              and c.relnamespace not in ('pg_catalog'::regnamespace, 'information_schema'::regnamespace)
              and pg_has_role(current_user, c.relowner, 'MEMBER') order by 1 limit 1)",
    )
    .fetch_one(&pool)
    .await?;
    let why = if superuser {
        "is a superuser".to_string()
    } else if bypass {
        "has BYPASSRLS".to_string()
    } else if let Some(t) = owns {
        format!("owns the table {t}")
    } else {
        return Ok(pool);
    };
    pool.close().await;
    anyhow::bail!(
        "refusing to start: the database role {role} {why}, so row-level security would not keep the Mandanten apart; \
         next: set DECUMA_DATABASE_URL to the application role {APP_ROLE} (no superuser, no BYPASSRLS, owns no table; \
         https://decuma.de/en/docs/self-hosting); migrate keeps running as the owner"
    )
}

/// The pool of the installation. JIT compilation is off: the statements of the books (a few
/// thousand rows each) took most of their time compiling (1.0 s of 1.1 s for the balances of
/// 10,000 Buchungen, #226).
pub async fn connect_with(options: PgConnectOptions) -> Result<PgPool> {
    let options = options.options([("jit", "off")]);
    Ok(PgPoolOptions::new().max_connections(10).connect_with(options).await?)
}

/// A transaction acting for one Mandant: row-level security shows and accepts only its rows.
pub async fn begin_mandant(pool: &PgPool, mandant: MandantId) -> Result<Transaction<'static, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(mandant.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// [`begin_mandant`] for a long read: one snapshot, so rows written meanwhile are in none of its
/// reads, and read only. It is the read of the exports: the data access holds every row unfiltered
/// (GoBD Rz. 108, 173), so a Bankumsatz marked as read twice stays in it, its mark beside it
/// (`decuma.with_marked`, migration `bankumsatz_duplicate`).
pub async fn begin_mandant_snapshot(pool: &PgPool, mandant: MandantId) -> Result<Transaction<'static, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query("set transaction isolation level repeatable read, read only")
        .execute(&mut *tx)
        .await?;
    sqlx::query("select set_config('decuma.with_marked', 'on', true)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(mandant.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// A transaction acting for one Account (Account-scoped tables).
pub async fn begin_account(pool: &PgPool, account: AccountId) -> Result<Transaction<'static, Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(account.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// A database created on a local PostgreSQL for one instance or one test, dropped by [`DevDatabase::drop`].
pub struct DevDatabase {
    pub name: String,
    pub admin: PgConnectOptions,
    pub owner: PgConnectOptions,
    pub app: PgConnectOptions,
}

/// Drops what tests left behind (a panic or a killed run skips [`DevDatabase::drop`]): every
/// `decuma_dev_` database and seeded template older than six hours and every migration template older
/// than seven days that nobody is connected to. A database kept with `decuma dev --keep` is renamed and never swept.
async fn sweep(conn: &mut PgConnection) -> Result<()> {
    // missing_ok: a database being created or dropped right now has no PG_VERSION yet or any more.
    let old: Vec<String> = sqlx::query_scalar(
        "select d.datname from pg_database d
         where (((d.datname like 'decuma\\_dev\\_%' or d.datname like 'decuma\\_seed\\_%') and (pg_stat_file('base/' || d.oid || '/PG_VERSION', true)).modification < now() - interval '6 hours')
             or (d.datname like 'decuma\\_tpl\\_%' and (pg_stat_file('base/' || d.oid || '/PG_VERSION', true)).modification < now() - interval '7 days'))
           and not exists (select 1 from pg_stat_activity a where a.datid = d.oid)",
    )
    .fetch_all(&mut *conn)
    .await?;
    for name in old {
        // Without force: one somebody connected to since the query stays.
        let _ = conn
            .execute(sqlx::AssertSqlSafe(format!("drop database if exists {name}")))
            .await;
    }
    Ok(())
}

/// The migrated template database of `migrator`, built once per set of migrations (name from their
/// versions and checksums). A new database is a copy of it, about ten times faster than migrating
/// each one. Called under the advisory lock of [`DevDatabase::create_with`].
async fn template(conn: &mut PgConnection, admin: &PgConnectOptions, migrator: &Migrator) -> Result<String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    for m in migrator.migrations.iter() {
        m.version.hash(&mut h);
        m.checksum.hash(&mut h);
    }
    let name = format!("decuma_tpl_{:016x}", h.finish());
    let exists: bool = sqlx::query_scalar("select exists (select 1 from pg_database where datname = $1)")
        .bind(&name)
        .fetch_one(&mut *conn)
        .await?;
    if exists {
        return Ok(name);
    }
    // Built under another name and renamed when complete, so a failed build never becomes a template.
    let wip = format!("{name}_bau");
    conn.execute(sqlx::AssertSqlSafe(format!(
        "drop database if exists {wip} with (force)"
    )))
    .await?;
    conn.execute(sqlx::AssertSqlSafe(format!("create database {wip} owner {OWNER_ROLE}")))
        .await?;
    let owner = connect_with(admin.clone().username(OWNER_ROLE).password(OWNER_ROLE).database(&wip)).await?;
    let migrated = migrate_with(&owner, migrator).await;
    owner.close().await;
    if let Err(e) = migrated {
        conn.execute(sqlx::AssertSqlSafe(format!("drop database if exists {wip}")))
            .await?;
        return Err(e);
    }
    conn.execute(sqlx::AssertSqlSafe(format!("alter database {wip} rename to {name}")))
        .await?;
    Ok(name)
}

impl DevDatabase {
    /// Creates the roles if absent, a database with a fresh name, and migrates it.
    /// `admin_url` is a superuser connection to the local PostgreSQL.
    pub async fn create(admin_url: &str) -> Result<Self> {
        Self::create_with(admin_url, &MIGRATOR).await
    }

    /// Like [`DevDatabase::create`] with the migrations of a build.
    pub async fn create_with(admin_url: &str, migrator: &Migrator) -> Result<Self> {
        let admin = PgConnectOptions::from_str(admin_url).context("DECUMA_DEV_POSTGRES_URL is not a valid URL")?;
        let mut conn = PgConnection::connect_with(&admin)
            .await
            .context("cannot reach the local PostgreSQL")?;
        // Two instances starting at once race on CREATE ROLE; the advisory lock serialises them.
        conn.execute("select pg_advisory_lock(4242)").await?;
        let template = match bootstrap_roles(&mut conn, OWNER_ROLE, APP_ROLE).await {
            Ok(()) => match sweep(&mut conn).await {
                Ok(()) => template(&mut conn, &admin, migrator).await,
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        };
        conn.execute("select pg_advisory_unlock(4242)").await?;
        let template = template?;
        conn.close().await?;
        Self::copy_of(admin_url, &template, migrator).await
    }

    /// A new database copied from `template` (see [`DevDatabase::create_with`] and
    /// [`DevDatabase::into_template`]), checked against `migrator`.
    pub async fn copy_of(admin_url: &str, template: &str, migrator: &Migrator) -> Result<Self> {
        let admin = PgConnectOptions::from_str(admin_url).context("DECUMA_DEV_POSTGRES_URL is not a valid URL")?;
        let mut conn = PgConnection::connect_with(&admin).await?;
        let name = format!("decuma_dev_{}", decuma_core::Uuid::new_v4().simple());
        conn.execute(sqlx::AssertSqlSafe(format!(
            "create database {name} template {template} owner {OWNER_ROLE}"
        )))
        .await?;
        conn.close().await?;
        let db = Self {
            owner: admin.clone().username(OWNER_ROLE).password(OWNER_ROLE).database(&name),
            app: admin.clone().username(APP_ROLE).password(APP_ROLE).database(&name),
            admin: admin.database(&name),
            name,
        };
        // A no-op on the copy; still checks the checksums of the applied migrations.
        let owner = connect_with(db.owner.clone()).await?;
        migrate_with(&owner, migrator).await?;
        owner.close().await;
        Ok(db)
    }

    /// Turns this database into the template `name` for [`DevDatabase::copy_of`]: ends the sessions
    /// still connected to it and renames it.
    pub async fn into_template(self, name: &str) -> Result<()> {
        let mut conn = PgConnection::connect_with(&self.admin.clone().database("postgres")).await?;
        sqlx::query("select pg_terminate_backend(pid) from pg_stat_activity where datname = $1")
            .bind(&self.name)
            .execute(&mut conn)
            .await?;
        conn.execute(sqlx::AssertSqlSafe(format!(
            "alter database {} rename to {name}",
            self.name
        )))
        .await?;
        Ok(())
    }

    /// Renames the database so that it is never swept; returns the new name.
    pub async fn keep(&self) -> Result<String> {
        let kept = self.name.replacen("decuma_dev_", "decuma_kept_", 1);
        let mut conn = PgConnection::connect_with(&self.admin.clone().database("postgres")).await?;
        conn.execute(sqlx::AssertSqlSafe(format!(
            "alter database {} rename to {kept}",
            self.name
        )))
        .await?;
        Ok(kept)
    }

    pub async fn drop(self) -> Result<()> {
        let mut conn = PgConnection::connect_with(&self.admin.clone().database("postgres")).await?;
        // A pool of a server task still running may connect again while (force) ends its sessions
        // ("is being accessed by other users"): a few tries (a flake of the server tests under load).
        let sql = format!("drop database if exists {} with (force)", self.name);
        for i in 1.. {
            match conn.execute(sqlx::AssertSqlSafe(sql.clone())).await {
                Ok(_) => break,
                Err(_) if i < 5 => tokio::time::sleep(std::time::Duration::from_millis(200 * i)).await,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}
