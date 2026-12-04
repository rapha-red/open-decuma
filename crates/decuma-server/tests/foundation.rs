//! Foundation 1: local instances, clock, isolation and immutability, deletion.
//! Needs DECUMA_DEV_POSTGRES_URL (superuser of a local PostgreSQL); no network.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::Arc;

use decuma_core::SettableClock;
use decuma_server::App;
use decuma_store::{DevDatabase, TABLES_TOML, isolation};
use sqlx::{Connection, Executor, PgConnection};

const MUSTER: &str = "00000000-0000-4000-8000-000000000001";

fn admin_url() -> String {
    std::env::var("DECUMA_DEV_POSTGRES_URL")
        .expect("set DECUMA_DEV_POSTGRES_URL to a superuser URL of a local PostgreSQL")
}

fn ablage() -> decuma_belege::Ablage {
    let dir = std::env::temp_dir().join(format!("decuma-test-ablage-{}", decuma_core::Uuid::new_v4().simple()));
    decuma_belege::Ablage::new(&format!("file:{}", dir.display())).unwrap()
}

async fn seeded() -> DevDatabase {
    let (db, dir, vars) =
        decuma_server::seeded_database(&admin_url(), "muster-gmbh", "2026-01-01T00:00:00Z".parse().unwrap())
            .await
            .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new("2026-01-10T09:00:00Z".parse().unwrap()));
    let app = App::open(
        pool.clone(),
        clock,
        decuma_server::registry("").unwrap(),
        decuma_belege::Ablage::new(&format!("file:{}", dir.display())).unwrap(),
        true,
    )
    .unwrap();
    // A download reference, so the isolation suite probes datei_ref with a row.
    app.exec
        .execute(decuma_commands::Call {
            actor: decuma_commands::Actor::Human {
                account_id: decuma_core::AccountId(vars["account"].parse().unwrap()),
            },
            session: None,
            address: None,
            sprache: Default::default(),
            target: decuma_commands::Target::Mandant(decuma_core::MandantId(vars["mandant"].parse().unwrap())),
            name: "mandant.export".into(),
            payload: serde_json::json!({}),
            idempotency_key: None,
            begruendung: None,
            origin: None,
        })
        .await
        .unwrap();
    pool.close().await;
    // A question to a model port, which the seed does not ask.
    let mut c = PgConnection::connect_with(&db.admin).await.unwrap();
    sqlx::query(
        "insert into port_answer (mandant_id, id, kind, key, question, asked_at, claimed_until)
         values ($1::uuid, gen_random_uuid(), 'reading', '\\x01', '{}', now(), now())",
    )
    .bind(&vars["mandant"])
    .execute(&mut c)
    .await
    .unwrap();
    db
}

async fn findings_after(db: &DevDatabase, ddl: &str) -> Vec<String> {
    let mut conn = PgConnection::connect_with(&db.admin).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(ddl.to_string()))
        .execute(&mut *tx)
        .await
        .unwrap();
    let f = isolation::findings(&mut tx, TABLES_TOML).await.unwrap();
    tx.rollback().await.unwrap();
    f
}

#[tokio::test]
async fn isolation_suite_passes_on_the_seeded_schema_and_catches_each_violation() {
    let db = seeded().await;
    assert_eq!(findings_after(&db, "select 1").await, Vec::<String>::new());

    // An Account-scoped table with a row passes; a Mandant table without a seeded row does not.
    let f = findings_after(
        &db,
        "create table probe_account (account_id uuid not null, x int);
         select decuma_account_table('probe_account');
         insert into probe_account values (gen_random_uuid(), 1);
         create table probe_empty (mandant_id uuid not null references mandant);
         select decuma_mandant_table('probe_empty');",
    )
    .await;
    assert_eq!(f, ["probe_empty: no seeded row and not listed under not_seeded"]);

    let f = findings_after(&db, "create table rogue (x int)").await;
    assert_eq!(
        f,
        ["rogue: neither a Mandant table nor an Account-scoped table nor on the allowlist"]
    );

    let f = findings_after(&db, "grant update on tombstone to decuma_app").await;
    assert_eq!(
        f,
        ["tombstone: insert-only, but decuma_app may update, delete or truncate"]
    );

    // A global table with a policy must have row-level security enabled and forced.
    let f = findings_after(&db, "alter table port_usage no force row level security").await;
    assert_eq!(f, ["port_usage: row-level security enabled but not forced"]);
    let f = findings_after(&db, "alter table port_usage disable row level security").await;
    assert_eq!(f, ["port_usage: has a policy but row-level security is disabled"]);

    // A widened policy is caught by the structure check and by the probes with real rows.
    let f = findings_after(&db, "create policy wide on mandant using (true) with check (true)").await;
    assert!(
        f.contains(&"mandant: policies are not exactly the standard mandant_isolation policy".into()),
        "{f:?}"
    );
    assert!(
        f.contains(&"mandant: a second mandant_id reads 1 rows of the first".into()),
        "{f:?}"
    );
    assert!(
        f.iter()
            .any(|x| x.starts_with("mandant: insert for the first mandant_id refused for another reason")),
        "{f:?}"
    );
    db.drop().await.unwrap();
}

#[tokio::test]
async fn deletion_procedure_removes_one_mandant_and_nothing_else() {
    let db = DevDatabase::create(&admin_url()).await.unwrap();
    let other = "00000000-0000-4000-8000-000000000002";
    let account = "00000000-0000-4000-8000-0000000000a1";
    let mut admin = PgConnection::connect_with(&db.admin).await.unwrap();
    // An insert-only Mandant table below mandant, and an Account-scoped table, as later tickets add them.
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "set role decuma_owner;
             create table probe_journal (id serial, mandant_id uuid not null references mandant, betrag numeric not null);
             select decuma_mandant_table('probe_journal');
             select decuma_insert_only('probe_journal');
             create table probe_session (account_id uuid not null);
             select decuma_account_table('probe_session');
             reset role;
             insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart)
               values ('{MUSTER}', 'Muster GmbH', now(), 'juristische_person'), ('{other}', 'Beispiel KG', now(), 'personengesellschaft');
             insert into probe_journal (mandant_id, betrag) values ('{MUSTER}', 100.00), ('{MUSTER}', 200.00), ('{other}', 300.00);
             insert into probe_session values ('{account}'), (gen_random_uuid());"
        )))
        .await
        .unwrap();

    let mut app = PgConnection::connect_with(&db.app).await.unwrap();
    // A direct delete is refused, whatever the session sets.
    for set in [
        format!("select set_config('decuma.mandant_id', '{MUSTER}', false)"),
        "select set_config('decuma.deletion', 'on', false)".into(),
        "select set_config('role', 'decuma_deletion', false)".into(),
    ] {
        let _ = app.execute(sqlx::AssertSqlSafe(set)).await;
        let err = app.execute("delete from probe_journal").await.unwrap_err();
        assert_eq!(
            err.as_database_error().unwrap().code().as_deref(),
            Some("42501"),
            "{err}"
        );
    }
    // The owner has the table right, the trigger still refuses.
    let err = admin
        .execute(sqlx::AssertSqlSafe(format!(
            "set role decuma_owner; select set_config('decuma.mandant_id', '{MUSTER}', false); delete from probe_journal"
        )))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("insert-only"), "{err}");
    admin.execute("reset role").await.unwrap();

    // Refused for a Mandant other than the one set for the transaction.
    let mut tx = app.begin().await.unwrap();
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(other)
        .execute(&mut *tx)
        .await
        .unwrap();
    let err = sqlx::query("select decuma_delete('mandant', $1::uuid, 'test', now())")
        .bind(MUSTER)
        .execute(&mut *tx)
        .await;
    assert!(err.is_err());
    tx.rollback().await.unwrap();

    let mut tx = app.begin().await.unwrap();
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(MUSTER)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("select decuma_delete('mandant', $1::uuid, 'Account test', '2026-05-01T00:00:00Z')")
        .bind(MUSTER)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut tx = app.begin().await.unwrap();
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(account)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("select decuma_delete('account', $1::uuid, 'Account test', '2026-05-01T00:00:00Z')")
        .bind(account)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let count = |sql: &'static str| sqlx::query_scalar::<_, i64>(sql);
    assert_eq!(
        count("select count(*) from mandant")
            .fetch_one(&mut admin)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        count("select count(*) from probe_journal")
            .fetch_one(&mut admin)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        count("select count(*) from probe_session")
            .fetch_one(&mut admin)
            .await
            .unwrap(),
        1
    );
    let (scope, counts): (String, serde_json::Value) =
        sqlx::query_as("select scope, row_counts from tombstone where subject_id = $1::uuid")
            .bind(MUSTER)
            .fetch_one(&mut admin)
            .await
            .unwrap();
    assert_eq!(scope, "mandant");
    // Every table with mandant_id is counted; the nonzero ones are what this Mandant had.
    let mut deleted = counts.as_object().unwrap().clone();
    deleted.retain(|_, n| n.as_i64() != Some(0));
    assert_eq!(
        serde_json::Value::Object(deleted),
        serde_json::json!({"mandant": 1, "probe_journal": 2})
    );
    db.drop().await.unwrap();
}

/// A SECURITY DEFINER function resolves its relations in the schema, never in the caller's
/// temporary tables of the same name.
#[tokio::test]
async fn security_definer_functions_ignore_temporary_tables_of_the_caller() {
    let db = DevDatabase::create(&admin_url()).await.unwrap();
    let mut admin = PgConnection::connect_with(&db.admin).await.unwrap();
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart)
               values ('{MUSTER}', 'Muster GmbH', now(), 'juristische_person');
             insert into pending_event (scope, id) values ('mandant', '{MUSTER}');"
        )))
        .await
        .unwrap();

    let mut app = PgConnection::connect_with(&db.app).await.unwrap();
    app.execute(
        "create temp table mandant_verzeichnis (id uuid);
         create temp table pending_event (scope text, id uuid);
         create temp table tombstone (id uuid default gen_random_uuid(), scope text, subject_id uuid,
           deleted_at timestamptz, actor text, row_counts jsonb, last_chain_hash bytea);
         grant all on mandant_verzeichnis, pending_event, tombstone to public;",
    )
    .await
    .unwrap();
    let mut tx = app.begin().await.unwrap();
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(MUSTER)
        .execute(&mut *tx)
        .await
        .unwrap();
    // The deletion runs decuma_delete and, through the trigger on mandant, decuma_mandant_verzeichnis.
    sqlx::query("select decuma_delete('mandant', $1::uuid, 'test', '2026-05-01T00:00:00Z')")
        .bind(MUSTER)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let left: (i64, i64, i64) = sqlx::query_as(
        "select (select count(*) from public.mandant_verzeichnis where id = $1::uuid),
                (select count(*) from public.pending_event where id = $1::uuid),
                (select count(*) from public.tombstone where subject_id = $1::uuid)",
    )
    .bind(MUSTER)
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(left, (0, 0, 1), "verzeichnis, pending, tombstone");
    db.drop().await.unwrap();
}

/// Every SECURITY DEFINER function sets a search_path that ends in pg_temp.
#[tokio::test]
async fn security_definer_functions_search_pg_temp_last() {
    let db = DevDatabase::create(&admin_url()).await.unwrap();
    let mut admin = PgConnection::connect_with(&db.admin).await.unwrap();
    let offending: Vec<String> = sqlx::query_scalar(
        "select p.oid::regprocedure::text from pg_proc p
         where p.prosecdef
           and p.pronamespace not in ('pg_catalog'::regnamespace, 'information_schema'::regnamespace)
           and not exists (select 1 from unnest(p.proconfig) c
             where c like 'search_path=%' and trim(regexp_replace(c, '^.*[,=]', '')) = 'pg_temp')
         order by 1",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert_eq!(offending, Vec::<String>::new());
    db.drop().await.unwrap();
}

#[tokio::test]
async fn health_shows_the_newest_migration_of_the_build() {
    let db = DevDatabase::create(&admin_url()).await.unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new("2026-01-10T09:00:00Z".parse().unwrap()));
    let app = App::open(pool, clock, decuma_server::registry("").unwrap(), ablage(), true)
        .unwrap()
        .mit_version(decuma_server::Version::of(&decuma_store::migrator(&[])));
    let base = spawn(decuma_server::router(app)).await;
    let v: serde_json::Value = reqwest::get(format!("{base}/health"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let newest = decuma_store::migrator(&[])
        .migrations
        .iter()
        .map(|m| m.version)
        .max()
        .unwrap();
    assert_eq!(v["version"]["schema"], serde_json::json!(newest));
    assert!(newest >= 50);
    db.drop().await.unwrap();
}

#[tokio::test]
async fn clock_moves_on_dev_and_serve_has_no_dev_routes() {
    let db = DevDatabase::create(&admin_url()).await.unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new("2026-01-10T09:00:00Z".parse().unwrap()));
    let app = App::open(
        pool.clone(),
        clock.clone(),
        decuma_server::registry("").unwrap(),
        ablage(),
        true,
    )
    .unwrap();
    let base = spawn(decuma_server::dev_router(app.clone(), clock)).await;
    let http = reqwest::Client::new();
    let time = |b: String| {
        let http = http.clone();
        async move {
            let v: serde_json::Value = http
                .get(format!("{b}/health"))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            v["time"].as_str().unwrap().to_string()
        }
    };
    assert_eq!(time(base.clone()).await, "2026-01-10T09:00:00Z");
    let r = http
        .put(format!("{base}/dev/clock"))
        .json(&serde_json::json!({"time": "2026-02-10T09:00:00Z"}))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    assert_eq!(time(base).await, "2026-02-10T09:00:00Z");

    let served = spawn(decuma_server::router(app)).await;
    let r = http
        .put(format!("{served}/dev/clock"))
        .json(&serde_json::json!({"time": "2026-02-10T09:00:00Z"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    pool.close().await;
    db.drop().await.unwrap();
}

async fn spawn(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

/// Starts `decuma dev` (no seed: isolation and the drop on exit need none) and returns the child with its database name.
fn start_dev() -> (std::process::Child, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args(["dev"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut db = None;
    for line in lines.by_ref() {
        let line = line.unwrap();
        if let Some(name) = line.strip_prefix("database ") {
            db = Some(name.to_string());
            break;
        }
    }
    (child, db.expect("decuma dev printed no database"))
}

#[tokio::test]
async fn two_instances_run_side_by_side_and_drop_their_database_on_exit() {
    let (mut a, db_a) = start_dev();
    let (mut b, db_b) = start_dev();
    assert_ne!(db_a, db_b);
    let url = |db: &str| {
        let mut u = admin_url();
        u.truncate(u.rfind('/').unwrap());
        format!("{u}/{db}")
    };
    let mut conn_a = PgConnection::connect(&url(&db_a)).await.unwrap();
    conn_a
        .execute("insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart) values (gen_random_uuid(), 'Nur in A GmbH', now(), 'juristische_person')")
        .await
        .unwrap();
    conn_a.close().await.unwrap();
    let mut conn_b = PgConnection::connect(&url(&db_b)).await.unwrap();
    let n: i64 = sqlx::query_scalar("select count(*) from mandant where anzeigename = 'Nur in A GmbH'")
        .fetch_one(&mut conn_b)
        .await
        .unwrap();
    assert_eq!(n, 0);
    conn_b.close().await.unwrap();

    for child in [&mut a, &mut b] {
        Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(child.wait().unwrap().success());
    }
    let mut admin = PgConnection::connect(&admin_url()).await.unwrap();
    let left: i64 = sqlx::query_scalar("select count(*) from pg_database where datname = any($1)")
        .bind(vec![db_a, db_b])
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// A handler that panics answers the neutral internal error in the caller's language, and the
/// server keeps serving (#233).
#[tokio::test]
async fn a_panicking_handler_answers_a_neutral_500_and_the_server_keeps_serving() {
    use axum::routing::get;
    let router = decuma_server::panik_abfangen(
        axum::Router::new()
            .route(
                "/boom",
                get(|| async {
                    if true {
                        panic!("byte index 1 is not a char boundary")
                    }
                }),
            )
            .route("/ok", get(|| async { "ok" })),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let http = reqwest::Client::new();
    for (sprache, text) in [
        ("de", "Bei uns ist etwas schiefgelaufen."),
        ("en", "Something went wrong on our side."),
    ] {
        let r = http
            .get(format!("{url}/boom"))
            .header("accept-language", sprache)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 500);
        let body = r.text().await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            (v["code"].as_str(), v["detail"].as_str()),
            (Some("internal"), Some(text)),
            "{v}"
        );
        assert!(!body.contains("char boundary") && !body.contains("/boom"), "{body}");
    }
    assert_eq!(
        http.get(format!("{url}/ok"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "ok"
    );
}

/// What `decuma serve` did within 60 s: started listening, or exited with this stderr.
fn serve_as(url: &str) -> Result<(), String> {
    let storage = std::env::temp_dir().join(format!("decuma-serve-{}", decuma_core::Uuid::new_v4().simple()));
    let mut child = Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args(["serve", "--listen", "127.0.0.1:0"])
        .env("DECUMA_DATABASE_URL", url)
        .env("DECUMA_STORAGE", format!("file:{}", storage.display()))
        .env_remove("DECUMA_PUBLIC_URL")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let mut out = String::new();
    let started = loop {
        match rx.recv_timeout(std::time::Duration::from_secs(60)) {
            Ok(l) if l.contains("listening on") => break true,
            Ok(l) => out.push_str(&format!("{l}\n")),
            Err(_) => break false, // exited (stderr closed) or hung
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(storage);
    if started { Ok(()) } else { Err(out) }
}

/// rev91a M1: `serve` refuses a database role that row-level security does not bind (superuser,
/// BYPASSRLS, owner of a table it serves), with the next step; the application role starts.
#[tokio::test]
async fn serve_refuses_a_role_that_bypasses_row_level_security() {
    let db = DevDatabase::create(&admin_url()).await.unwrap();
    let admin = admin_url();
    let host = &admin[admin.find('@').unwrap() + 1..admin.rfind('/').unwrap()];
    let url = |role: &str| format!("postgres://{role}:{role}@{host}/{}", db.name);
    let mut conn = PgConnection::connect_with(&db.admin).await.unwrap();
    conn.execute(
        "do $$ begin if not exists (select 1 from pg_roles where rolname = 'decuma_test_bypassrls') then
           create role decuma_test_bypassrls login nosuperuser bypassrls password 'decuma_test_bypassrls'; end if; end $$",
    )
    .await
    .unwrap();
    conn.close().await.unwrap();
    let superuser = format!("{}/{}", &admin[..admin.rfind('/').unwrap()], db.name);
    for (wer, u) in [
        ("superuser", superuser),
        ("bypassrls", url("decuma_test_bypassrls")),
        ("owner", url(decuma_store::OWNER_ROLE)),
    ] {
        let e = serve_as(&u).expect_err(&format!("serve started as {wer}"));
        assert!(
            e.contains("row-level security") && e.contains("next: set DECUMA_DATABASE_URL"),
            "{wer}: {e}"
        );
    }
    serve_as(&url(decuma_store::APP_ROLE)).unwrap();
    db.drop().await.unwrap();
}
