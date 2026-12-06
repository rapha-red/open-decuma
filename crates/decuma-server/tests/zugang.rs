//! Foundation 4: Accounts and sessions, Mandant and master data, API-Schlüssel, Freigaberichtlinie,
//! deletion. Against a local instance through REST, CLI or MCP. Needs DECUMA_DEV_POSTGRES_URL.

use std::io::Write as _;
use std::sync::Arc;

use decuma_cli::Client;
use decuma_commands::{Actor, Call, Code, Command, Ctx, Entry, Error, Freigabeklasse, Registry, Target, entry};
use decuma_core::{AccountId, Clock, MandantId, SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

use crate::common::server_log;

const PASSWORT: &str = "Muster-Passwort-4711";

// ---------- sample Commands ----------

#[derive(Deserialize, schemars::JsonSchema)]
struct Leer {}

macro_rules! sample {
    ($t:ident, $name:literal, $klasse:expr, $inhaber:expr) => {
        struct $t;
        impl Command for $t {
            const NAME: &'static str = $name;
            const DESCRIPTION: &'static str = "Sample.";
            const FREIGABEKLASSE: Option<Freigabeklasse> = Some($klasse);
            const HUMAN_INHABER_ONLY: bool = $inhaber;
            type Payload = Leer;
            type Output = Value;
            async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
                Ok(json!({ "ok": true }))
            }
        }
    };
}

sample!(Buchen, "beispiel.buchen", Freigabeklasse::LedgerWrite, false);
sample!(Zahlen, "beispiel.zahlen", Freigabeklasse::Money, false);
sample!(Freigeben, "beispiel.freigeben", Freigabeklasse::Filing, true);

/// Administration (master data; ADR 0052).
struct Verwalten;
impl Command for Verwalten {
    const NAME: &'static str = "beispiel.verwalten";
    const DESCRIPTION: &'static str = "Sample administration.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({ "ok": true }))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PartnerRef {
    business_partner_id: Uuid,
}

/// Runs the bank details Command inside itself with an origin text, as a confirmed Regel or a
/// Rücknahme rerun does (`Ctx::ausfuehren` with the origin as Begründung of the inner entry).
struct BestaetigtAusfuehren;
impl Command for BestaetigtAusfuehren {
    const NAME: &'static str = "beispiel.bestaetigt_ausfuehren";
    const DESCRIPTION: &'static str = "Sample inner run with an origin.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    type Payload = PartnerRef;
    type Output = Value;
    async fn handle(p: PartnerRef, ctx: &mut Ctx) -> Result<Value, Error> {
        ctx.ausfuehren(
            "business_partner.set_bank_details",
            json!({ "business_partner_id": p.business_partner_id, "iban": "DE89370400440532013000" }), // leakguard: allow
            Some("Regel Muster; bestätigt"),
        )
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Datei {
    #[serde(rename = "content")]
    inhalt: String,
}

/// Stands in for the upload Command of the Eingang ticket.
struct BelegAblegen;
impl Command for BelegAblegen {
    const NAME: &'static str = "beispiel.beleg_ablegen";
    const DESCRIPTION: &'static str = "Sample upload.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Datei;
    type Output = Value;
    async fn handle(p: Datei, ctx: &mut Ctx) -> Result<Value, Error> {
        let ablage = ctx.services.get::<decuma_belege::Ablage>()?;
        let hash = ablage.ablegen(ctx, p.inhalt.into_bytes(), "text/plain").await?;
        Ok(json!({ "hash": hex::encode(hash) }))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Inhaber {
    account: Uuid,
}

/// Stands in for a maintenance of the host that deletes a Mandant, without a person.
struct MandantLoeschen;
impl Command for MandantLoeschen {
    const NAME: &'static str = "beispiel.mandant_loeschen";
    const DESCRIPTION: &'static str = "Sample deletion by the installation.";
    type Payload = Inhaber;
    type Output = Value;
    async fn handle(p: Inhaber, ctx: &mut Ctx) -> Result<Value, Error> {
        let (m, a) = (MandantId(ctx.target.id()), AccountId(p.account));
        Ok(json!({ "tombstone": decuma_mandant::mandant::loeschen(ctx, m, a).await? }))
    }
}

fn registry() -> Registry {
    let mut e: Vec<Entry> = decuma_server::entries();
    e.extend([
        entry::<Buchen>(),
        entry::<Zahlen>(),
        entry::<Freigeben>(),
        entry::<Verwalten>(),
        entry::<BelegAblegen>(),
        entry::<BestaetigtAusfuehren>(),
        entry::<MandantLoeschen>(),
    ]);
    Registry::new(e, &decuma_server::declared_flags(), &[])
}

// ---------- harness ----------

fn admin_url() -> String {
    std::env::var("DECUMA_DEV_POSTGRES_URL").expect("DECUMA_DEV_POSTGRES_URL")
}

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    clock: Arc<SettableClock>,
    http: reqwest::Client,
}

async fn start() -> I {
    start_mit(decuma_mandant::Registrierung::Offen).await
}

async fn start_mit(registrierung: decuma_mandant::Registrierung) -> I {
    start_voll(registrierung, false).await
}

async fn start_voll(registrierung: decuma_mandant::Registrierung, gehostet: bool) -> I {
    start_seed(registrierung, gehostet, None).await
}
/// On a copy of the seeded template of `seed`, or on an empty database.
async fn start_seed(registrierung: decuma_mandant::Registrierung, gehostet: bool, seed: Option<&str>) -> I {
    server_log();
    let (db, ablage_dir) = match seed {
        Some(name) => {
            let (db, dir, _) =
                decuma_server::seeded_database(&admin_url(), name, "2026-01-01T00:00:00Z".parse().unwrap())
                    .await
                    .unwrap();
            (db, dir)
        }
        None => (
            DevDatabase::create(&admin_url()).await.unwrap(),
            std::env::temp_dir().join(format!("decuma-test-ablage-{}", Uuid::new_v4().simple())),
        ),
    };
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new("2026-03-02T09:00:00Z".parse().unwrap()));
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", ablage_dir.display())).unwrap();
    let mut app = App::open(pool, clock.clone(), registry(), ablage, true)
        .unwrap()
        .mit_registrierung(registrierung);
    if gehostet {
        let mut e = decuma_mandant::Einstellungen::default();
        e.gehostet = true;
        app.exec.services = Arc::new((*app.exec.services).clone().with(e));
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = decuma_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    I {
        ablage_dir,
        db,
        url,
        app,
        clock,
        http: reqwest::Client::new(),
    }
}

impl I {
    async fn call(
        &self,
        kind: &str,
        name: &str,
        token: Option<&str>,
        mandant: Option<&str>,
        payload: Value,
    ) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}/v1/{kind}/{name}", self.url))
            .json(&json!({ "payload": payload }));
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        if let Some(m) = mandant {
            r = r.header("decuma-mandant", m);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn cmd(&self, name: &str, token: Option<&str>, mandant: Option<&str>, payload: Value) -> (u16, Value) {
        self.call("commands", name, token, mandant, payload).await
    }
    async fn query(&self, name: &str, token: Option<&str>, mandant: Option<&str>, payload: Value) -> (u16, Value) {
        self.call("queries", name, token, mandant, payload).await
    }
    /// Registers and signs in; returns (account id, session token).
    async fn account(&self, email: &str) -> (String, String) {
        self.account_mit(email, json!({ "email": email, "password": PASSWORT }))
            .await
    }
    /// Registers with this payload, confirms the address, signs in.
    async fn account_mit(&self, email: &str, registrierung: Value) -> (String, String) {
        let (s, r) = self.cmd("account.register", None, None, registrierung).await;
        assert_eq!(s, 200, "{r}");
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        let token = link.split("token=").nth(1).unwrap();
        let (s, r) = self
            .cmd("account.confirm_email", None, None, json!({ "token": token }))
            .await;
        assert_eq!(s, 200, "{r}");
        let (s, r) = self
            .cmd(
                "session.sign_in",
                None,
                None,
                json!({ "email": email, "password": PASSWORT }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        (
            r["account_id"].as_str().unwrap().into(),
            r["token"].as_str().unwrap().into(),
        )
    }
    async fn mandant(&self, token: &str, payload: Value) -> String {
        let (s, r) = self.cmd("mandant.create", Some(token), None, payload).await;
        assert_eq!(s, 200, "{r}");
        r["mandant_id"].as_str().unwrap().into()
    }
    async fn gmbh(&self, token: &str, name: &str) -> String {
        self.mandant(
            token,
            json!({ "display_name": name, "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
        )
        .await
    }
    async fn key(&self, token: &str, mandant: &str, klassen: Value, bis: Option<&str>) -> (String, String) {
        // On from an earlier key of the same Account: set-up refuses while the factor is on.
        if let Err(e) = decuma_server::zweiter_faktor_einschalten(&self.app, token, PASSWORT).await {
            assert!(e.to_string().contains("is on already"), "{e}");
        }
        let (s, r) = self
            .cmd(
                "api_key.create",
                Some(token),
                Some(mandant),
                json!({ "name": "Skript", "approval_classes": klassen, "valid_until": bis }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        (r["id"].as_str().unwrap().into(), r["token"].as_str().unwrap().into())
    }
    async fn admin(&self) -> PgConnection {
        PgConnection::connect_with(&self.db.admin).await.unwrap()
    }
}

fn secret_of(token: &str) -> &str {
    token.rsplit('.').next().unwrap()
}

// ---------- tests ----------

#[tokio::test]
async fn rest_path_from_registration_to_a_key_query_leaves_no_secret_anywhere() {
    let i = start().await;
    // Password rule: at least 12 characters and one special character; the refusal says what to do.
    for weak in ["kurz-1", "langesPasswortOhne1"] {
        let (s, r) = i
            .cmd(
                "account.register",
                None,
                None,
                json!({ "email": "inhaber@example.com", "password": weak }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")));
        assert!(r["next_step"].as_str().unwrap().contains("12 characters"), "{r}");
    }
    let (_, session) = i.account("inhaber@example.com").await;
    let m = i.gmbh(&session, "Muster GmbH").await;
    let (s, r) = i
        .cmd(
            "master_data.set",
            Some(&session),
            Some(&m),
            json!({ "finanzamt": "Finanzamt Musterstadt" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let (_, key) = i.key(&session, &m, json!(["ledger_write"]), None).await;
    let (s, r) = i.query("mandant.get", Some(&key), None, json!({})).await;
    assert_eq!((s, r["finanzamt"].as_str()), (200, Some("Finanzamt Musterstadt")));
    // A failed sign-in and a refused key call also pass through the logs.
    i.cmd(
        "session.sign_in",
        None,
        None,
        json!({ "email": "inhaber@example.com", "password": "falsch-falsch-falsch" }),
    )
    .await;
    i.cmd("beispiel.zahlen", Some(&key), None, json!({})).await;

    let mut admin = i.admin().await;
    let stored: String = sqlx::query_scalar(
        "select concat((select string_agg(x::text, '') from command_log x), (select string_agg(x::text, '') from account_command_log x),
                       (select string_agg(x::text, '') from command_attempt x), (select string_agg(x::text, '') from account_command_attempt x))",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    let log = String::from_utf8_lossy(&server_log().lock().unwrap()).to_string();
    assert!(stored.contains("[secret]") && log.contains("session.sign_in"));
    for secret in [PASSWORT, secret_of(&session), secret_of(&key), "falsch-falsch-falsch"] {
        assert!(!stored.contains(secret), "a secret is in the database logs");
        assert!(!log.contains(secret), "a secret is in the server log");
    }
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn cli_path_from_registration_to_a_key_query() {
    let db = DevDatabase::create(&admin_url()).await.unwrap();
    drop(db); // only to make sure the roles exist; the instance creates its own database
    let mut dev = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args(["dev"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Stops the instance also when an assertion fails before the end of the test.
    struct Stoppen(u32);
    impl Drop for Stoppen {
        fn drop(&mut self) {
            let _ = std::process::Command::new("kill")
                .args(["-INT", &self.0.to_string()])
                .status();
        }
    }
    let _stoppen = Stoppen(dev.id());
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(dev.stdout.take().unwrap()));
    let url = lines
        .find_map(|l| l.ok()?.strip_prefix("address ").map(String::from))
        .unwrap();
    let home = std::env::temp_dir().join(format!("decuma-cli-test-{}", Uuid::new_v4().simple()));
    let run = |args: &[&str], stdin: Option<&str>, key: Option<&str>| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"));
        c.args(args)
            .env("DECUMA_URL", &url)
            .env("XDG_CONFIG_HOME", &home)
            .env_remove("DECUMA_API_KEY")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        if let Some(k) = key {
            c.env("DECUMA_API_KEY", k);
        }
        let mut child = c.spawn().unwrap();
        if let Some(s) = stdin {
            child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "decuma {args:?} failed: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let json = |s: String| serde_json::from_str::<Value>(&s).unwrap();
    run(
        &[
            "account.register",
            "--email",
            "cli@example.com",
            "--password",
            PASSWORT,
            "--output",
            "json",
        ],
        None,
        None,
    );
    // Unconfirmed: no sign-in, refused as a wrong password with the next step.
    let mut login = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"));
    login
        .args(["login", "--email", "cli@example.com", "--password-stdin"])
        .env("DECUMA_URL", &url)
        .env("XDG_CONFIG_HOME", &home)
        .env_remove("DECUMA_API_KEY")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = login.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{PASSWORT}\n").as_bytes())
        .unwrap();
    let refused = child.wait_with_output().unwrap();
    assert!(!refused.status.success());
    let out = String::from_utf8_lossy(&refused.stderr).to_string() + &String::from_utf8_lossy(&refused.stdout);
    assert!(out.contains("first confirm your address"), "{out}");
    // The confirmation link from the mail sink of the dev instance.
    let post: Value = reqwest::get(format!("{url}/dev/post"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let link = post[0]["link"].as_str().unwrap();
    assert!(
        link.starts_with(&format!("{url}/#/registrieren/bestaetigen?token=")),
        "{link}"
    );
    run(
        &[
            "account.confirm_email",
            "--token",
            link.split("token=").nth(1).unwrap(),
            "--output",
            "json",
        ],
        None,
        None,
    );
    run(
        &["login", "--email", "cli@example.com", "--password-stdin"],
        Some(&format!("{PASSWORT}\n")),
        None,
    );
    let m = json(run(
        &[
            "mandant.create",
            "--display-name",
            "Beispiel UG",
            "--mandantenart",
            "juristische_person",
            "--rechtsform",
            "gmbh",
            "--output",
            "json",
        ],
        None,
        None,
    ))["mandant_id"]
        .as_str()
        .unwrap()
        .to_string();
    run(
        &[
            "master_data.set",
            "--mandant",
            &m,
            "--finanzamt",
            "Finanzamt Beispielstadt",
            "--output",
            "json",
        ],
        None,
        None,
    );
    // A new API-Schlüssel needs the second factor (ADR 0036): switched on through the CLI too, with
    // the code at the instance time (it stands still under `decuma dev`).
    let f = json(run(
        &[
            "account.second_factor.set_up",
            "--password",
            PASSWORT,
            "--output",
            "json",
        ],
        None,
        None,
    ));
    let health: Value = reqwest::get(format!("{url}/health"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jetzt = health["time"].as_str().unwrap().parse().unwrap();
    let code = decuma_mandant::totp_code(f["secret"].as_str().unwrap(), jetzt).unwrap();
    run(
        &["account.second_factor.confirm", "--code", &code, "--output", "json"],
        None,
        None,
    );
    let key = json(run(
        &[
            "api_key.create",
            "--mandant",
            &m,
            "--name",
            "Agent",
            "--approval-classes",
            r#"["ledger_write"]"#,
            "--output",
            "json",
        ],
        None,
        None,
    ))["token"]
        .as_str()
        .unwrap()
        .to_string();
    let read = json(run(&["mandant.get", "--output", "json"], None, Some(&key)));
    assert_eq!(read["finanzamt"], "Finanzamt Beispielstadt");
    run(&["logout"], None, None);
    assert!(!home.join("decuma/session").exists());
    std::process::Command::new("kill")
        .args(["-INT", &dev.id().to_string()])
        .status()
        .unwrap();
    assert!(dev.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn session_is_refused_after_sign_out_and_after_expiry() {
    let i = start().await;
    let (_, a) = i.account("sitzung@example.com").await;
    assert_eq!(i.query("mandant.list", Some(&a), None, json!({})).await.0, 200);
    assert_eq!(i.cmd("session.sign_out", Some(&a), None, json!({})).await.0, 200);
    let (s, r) = i.query("mandant.list", Some(&a), None, json!({})).await;
    assert_eq!((s, r["code"].as_str()), (401, Some("not_authenticated")));

    let (s, r) = i
        .cmd(
            "session.sign_in",
            None,
            None,
            json!({ "email": "sitzung@example.com", "password": PASSWORT }),
        )
        .await;
    assert_eq!(s, 200);
    let b = r["token"].as_str().unwrap().to_string();
    assert_eq!(i.query("mandant.list", Some(&b), None, json!({})).await.0, 200);
    i.clock
        .set(i.clock.now() + SESSION_IDLE_LIMIT + chrono::Duration::seconds(1));
    assert_eq!(i.query("mandant.list", Some(&b), None, json!({})).await.0, 401);
    i.db.drop().await.unwrap();
}

use decuma_mandant::account::{SESSION_ABSOLUTE_LIMIT, SESSION_IDLE_LIMIT, SESSION_RENEWAL_INTERVAL};

/// When the session `token` now expires if unused (the row's end).
async fn session_end(i: &I, token: &str) -> chrono::DateTime<chrono::Utc> {
    let id: Uuid = token.split('.').nth(2).unwrap().parse().unwrap();
    sqlx::query_scalar("select laeuft_ab_am from sitzung where id = $1")
        .bind(id)
        .fetch_one(&mut i.admin().await)
        .await
        .unwrap()
}

/// A session slides: each use extends it to 30 days from that use, so a person who comes back
/// within 30 days stays signed in; 30 days without use end it.
#[tokio::test]
async fn a_session_slides_with_use_and_ends_after_30_days_idle() {
    let i = start().await;
    let (_, t) = i.account("gleiten@example.com").await;
    let tag = chrono::Duration::days(1);
    for _ in 0..2 {
        i.clock.set(i.clock.now() + SESSION_IDLE_LIMIT - tag);
        assert_eq!(
            i.query("account.get", Some(&t), None, json!({})).await.0,
            200,
            "used within 30 days"
        );
    }
    i.clock
        .set(i.clock.now() + SESSION_IDLE_LIMIT + chrono::Duration::seconds(1));
    assert_eq!(
        i.query("account.get", Some(&t), None, json!({})).await.0,
        401,
        "30 days idle"
    );
    i.db.drop().await.unwrap();
}

/// However often it is used, a session ends 90 days after the sign-in.
#[tokio::test]
async fn a_session_ends_90_days_after_sign_in_however_often_used() {
    let i = start().await;
    let anfang = i.clock.now();
    let (_, t) = i.account("absolut@example.com").await;
    while i.clock.now() + chrono::Duration::days(10) < anfang + SESSION_ABSOLUTE_LIMIT {
        i.clock.set(i.clock.now() + chrono::Duration::days(10));
        assert_eq!(i.query("account.get", Some(&t), None, json!({})).await.0, 200);
    }
    assert!(session_end(&i, &t).await <= anfang + SESSION_ABSOLUTE_LIMIT);
    i.clock
        .set(anfang + SESSION_ABSOLUTE_LIMIT + chrono::Duration::seconds(1));
    assert_eq!(
        i.query("account.get", Some(&t), None, json!({})).await.0,
        401,
        "used a day ago, still ended"
    );
    i.db.drop().await.unwrap();
}

/// A use writes the extension at most once an hour, not on every request.
#[tokio::test]
async fn the_extension_is_written_at_most_once_an_hour() {
    let i = start().await;
    let (_, t) = i.account("drossel@example.com").await;
    let ende = session_end(&i, &t).await;
    i.clock
        .set(i.clock.now() + SESSION_RENEWAL_INTERVAL - chrono::Duration::minutes(1));
    assert_eq!(i.query("account.get", Some(&t), None, json!({})).await.0, 200);
    assert_eq!(session_end(&i, &t).await, ende, "within the hour: no write");
    i.clock.set(i.clock.now() + chrono::Duration::minutes(2));
    assert_eq!(i.query("account.get", Some(&t), None, json!({})).await.0, 200);
    assert_eq!(
        session_end(&i, &t).await,
        i.clock.now() + SESSION_IDLE_LIMIT,
        "after it: extended"
    );
    i.db.drop().await.unwrap();
}

/// Switching the second factor off (its reset) ends every other session of the Account, as a
/// password change does; the one that did it stays.
#[tokio::test]
async fn switching_the_second_factor_off_ends_the_other_sessions() {
    let i = start().await;
    let (_, t) = i.account("aus@example.com").await;
    let g = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let code = decuma_mandant::totp_code(&g, i.clock.now()).unwrap();
    let anmelden = json!({ "email": "aus@example.com", "password": PASSWORT, "code": code });
    let (_, r) = i.cmd("session.sign_in", None, None, anmelden).await;
    let andere = r["token"].as_str().unwrap().to_string();
    let (s, r) = i
        .cmd(
            "account.second_factor.disable",
            Some(&t),
            None,
            json!({ "password": PASSWORT }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(i.query("account.get", Some(&andere), None, json!({})).await.0, 401);
    assert_eq!(i.query("account.get", Some(&t), None, json!({})).await.0, 200);
    i.db.drop().await.unwrap();
}

/// Step-up: a marked Command needs a code of the second factor confirmed in this session within
/// the last 15 minutes (`STEP_UP_VALIDITY`), however young the session; confirming a code with
/// `session.confirm_second_factor` opens it again. A wrong code is refused without signing out.
#[tokio::test]
async fn a_marked_command_needs_a_fresh_code_and_confirming_one_opens_it() {
    let i = start().await;
    let (_, t) = i.account("frisch@example.com").await;
    let g = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    i.clock.set(i.clock.now() + chrono::Duration::minutes(16));
    let neu = json!({ "password": PASSWORT, "new_password": "Anderes-Passwort-0815" });
    let (s, r) = i.cmd("account.update_password", Some(&t), None, neu.clone()).await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("second_factor_required")),
        "16 minutes after the code: {r}"
    );
    let (s, r) = i
        .cmd(
            "session.confirm_second_factor",
            Some(&t),
            None,
            json!({ "code": "000000" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "a wrong code: {r}");
    let code = decuma_mandant::totp_code(&g, i.clock.now()).unwrap();
    let (s, r) = i
        .cmd("session.confirm_second_factor", Some(&t), None, json!({ "code": code }))
        .await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = i.cmd("account.update_password", Some(&t), None, neu).await;
    assert_eq!(s, 200, "a fresh code: {r}");
    i.db.drop().await.unwrap();
}

/// The Bankzugang, the rights of the team and the Einreichung need the fresh second factor in a
/// person's session too; an API-Schlüssel keeps its own rules (no step-up for programs).
#[tokio::test]
async fn bankzugang_rights_and_einreichung_need_a_fresh_code_in_a_session() {
    let i = start().await;
    let (_, t) = i.account("stufe@example.com").await;
    let m = i.gmbh(&t, "Stufe GmbH").await;
    let (_, key) = i.key(&t, &m, json!(["administration", "money"]), None).await;
    i.clock.set(i.clock.now() + chrono::Duration::minutes(16));
    for name in [
        "bank_connection.start",
        "bank_connection.complete",
        "access.invite",
        "access.set_permissions",
        "access.revoke",
        "submission.release",
    ] {
        let (s, r) = i.cmd(name, Some(&t), Some(&m), json!({})).await;
        assert_eq!(
            (s, r["code"].as_str()),
            (403, Some("second_factor_required")),
            "{name}: {r}"
        );
        let (_, r) = i.cmd(name, Some(&key), Some(&m), json!({})).await;
        assert_ne!(
            r["code"].as_str(),
            Some("second_factor_required"),
            "{name} by a key: {r}"
        );
    }
    i.db.drop().await.unwrap();
}

use decuma_mandant::account::{CODE_FAILURES_PER_ACCOUNT, FAILURES_PER_ACCOUNT, FAILURES_PER_SOURCE, FEHLER_FENSTER};

/// session.sign_in from a source address. The test server has no limiter layer, so the header
/// stands for the address the limiter resolves behind a trusted proxy.
async fn sign_in_from(i: &I, source: &str, payload: &Value) -> (u16, Value) {
    let (s, _, r) = raw(
        i,
        "/v1/commands/session.sign_in",
        &[("x-forwarded-for", source)],
        payload.clone(),
    )
    .await;
    (s, r)
}

/// Failures from `sources` sources (198.51.100.<n>), each up to its own limit; returns how many.
async fn guess_from_many(i: &I, email: &str, sources: std::ops::Range<i64>) -> i64 {
    let falsch = json!({ "email": email, "password": "nicht-das-passwort" });
    for n in sources.clone() {
        for _ in 0..FAILURES_PER_SOURCE {
            assert_eq!(sign_in_from(i, &format!("198.51.100.{n}"), &falsch).await.0, 401);
        }
    }
    (sources.end - sources.start) * FAILURES_PER_SOURCE
}

const HOME: &str = "203.0.113.10";

/// Security review: failed sign-ins from one source do not lock the owner out at another.
#[tokio::test]
async fn an_attacker_source_cannot_lock_the_owner_out_elsewhere() {
    let i = start().await;
    i.account("drossel@example.com").await;
    guess_from_many(&i, "drossel@example.com", 0..1).await;
    let richtig = json!({ "email": "drossel@example.com", "password": PASSWORT });
    let (s, r) = sign_in_from(&i, HOME, &richtig).await;
    assert_eq!(s, 200, "{r}");
    i.db.drop().await.unwrap();
}

/// Security review: one source guesses at most FAILURES_PER_SOURCE passwords per window; spread over
/// sources, at most FAILURES_PER_ACCOUNT per hour, after which only a source the Account had a
/// session from is let in.
#[tokio::test]
async fn guessing_stays_bounded_from_one_source_and_across_sources() {
    let i = start().await;
    i.account("raten@example.com").await;
    let richtig = json!({ "email": "raten@example.com", "password": PASSWORT });
    assert_eq!(sign_in_from(&i, HOME, &richtig).await.0, 200);
    guess_from_many(&i, "raten@example.com", 0..1).await;
    let (s, r) = sign_in_from(&i, "198.51.100.0", &richtig).await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("not_allowed")),
        "the guessing source is refused before any check: {r}"
    );
    let n = guess_from_many(&i, "raten@example.com", 1..FAILURES_PER_ACCOUNT / FAILURES_PER_SOURCE).await;
    assert_eq!(n + FAILURES_PER_SOURCE, FAILURES_PER_ACCOUNT);
    // Above the ceiling a new source gets no session even with the right password, and its answer
    // is the one of an address without an Account.
    let (s, r) = sign_in_from(&i, "192.0.2.200", &richtig).await;
    let (s2, r2) = sign_in_from(
        &i,
        "192.0.2.201",
        &json!({ "email": "niemand@example.com", "password": PASSWORT }),
    )
    .await;
    assert_eq!((s, r), (s2, r2), "a new source above the ceiling");
    let (s, r) = sign_in_from(&i, HOME, &richtig).await;
    assert_eq!(s, 200, "the owner's own source: {r}");
    i.db.drop().await.unwrap();
}

/// Security review: above the ceiling the owner still gets in from a new device: with the second
/// factor directly, without it through a reset by mail (the device that completes it counts as
/// the owner's), while the flood goes on.
#[tokio::test]
async fn the_owner_gets_in_from_a_new_source_above_the_ceiling() {
    let i = start().await;
    i.account("neu-geraet@example.com").await;
    let n = FAILURES_PER_ACCOUNT / FAILURES_PER_SOURCE;
    guess_from_many(&i, "neu-geraet@example.com", 0..n).await;
    let geraet = "192.0.2.77";
    let (s, _) = sign_in_from(
        &i,
        geraet,
        &json!({ "email": "neu-geraet@example.com", "password": PASSWORT }),
    )
    .await;
    assert_eq!(s, 401);
    let (s, _) = i
        .cmd(
            "account.forgot_password",
            None,
            None,
            json!({ "email": "neu-geraet@example.com" }),
        )
        .await;
    assert_eq!(s, 200);
    let link = post(&i)
        .into_iter()
        .rev()
        .find(|n| n.an == "neu-geraet@example.com")
        .unwrap();
    let (s, _, r) = raw(
        &i,
        "/v1/commands/account.reset_password",
        &[("x-forwarded-for", geraet)],
        json!({ "token": token_of(&link), "new_password": "Neues-Passwort-0815" }),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    // The flood refills the ceiling before the owner signs in.
    let mut more = 0;
    for m in 0..n {
        let falsch = json!({ "email": "neu-geraet@example.com", "password": "nicht-das-passwort" });
        for _ in 0..FAILURES_PER_SOURCE {
            more += i64::from(sign_in_from(&i, &format!("198.51.101.{m}"), &falsch).await.0 == 401);
        }
    }
    assert_eq!(more, FAILURES_PER_ACCOUNT);
    let neu = json!({ "email": "neu-geraet@example.com", "password": "Neues-Passwort-0815" });
    let (s, r) = sign_in_from(&i, geraet, &neu).await;
    assert_eq!(s, 200, "{r}");

    let (_, t) = i.account("neu-faktor@example.com").await;
    let secret = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    guess_from_many(&i, "neu-faktor@example.com", 0..n).await;
    let mit_code = json!({ "email": "neu-faktor@example.com", "password": PASSWORT,
        "code": decuma_mandant::totp_code(&secret, i.clock.now()).unwrap() });
    let (s, r) = sign_in_from(&i, "192.0.2.78", &mit_code).await;
    assert_eq!(s, 200, "with the second factor: {r}");
    i.db.drop().await.unwrap();
}

/// Security review: above the ceiling a new source learns nothing about the password of an Account
/// with the second factor either: without the code, or with a wrong one, it gets the answer of a
/// wrong password.
#[tokio::test]
async fn above_the_ceiling_a_new_source_learns_nothing_with_the_second_factor() {
    let i = start().await;
    let (_, t) = i.account("orakel@example.com").await;
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    guess_from_many(&i, "orakel@example.com", 0..FAILURES_PER_ACCOUNT / FAILURES_PER_SOURCE).await;
    let anmelden = |n: u8, p: Value| {
        let i = &i;
        async move { sign_in_from(i, &format!("192.0.2.{n}"), &p).await }
    };
    let falsch = anmelden(
        1,
        json!({ "email": "orakel@example.com", "password": "nicht-das-passwort" }),
    )
    .await;
    let ohne_code = anmelden(2, json!({ "email": "orakel@example.com", "password": PASSWORT })).await;
    let code_falsch = anmelden(
        3,
        json!({ "email": "orakel@example.com", "password": PASSWORT, "code": "000000" }),
    )
    .await;
    assert_eq!(falsch.0, 401);
    assert_eq!(ohne_code, falsch, "right password without the code");
    assert_eq!(code_falsch, falsch, "right password with a wrong code");
    i.db.drop().await.unwrap();
}

/// Security review: wrong codes of the second factor are bounded per Account across sources:
/// after CODE_FAILURES_PER_ACCOUNT in an hour a new source gets in only through a reset by mail.
#[tokio::test]
async fn wrong_codes_are_bounded_across_sources() {
    let i = start().await;
    let (_, t) = i.account("codes@example.com").await;
    let secret = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let mit = |code: &str| json!({ "email": "codes@example.com", "password": PASSWORT, "code": code });
    for n in 0..CODE_FAILURES_PER_ACCOUNT {
        let (s, _) = sign_in_from(&i, &format!("198.51.102.{n}"), &mit("000000")).await;
        assert_eq!(s, 401);
    }
    let richtig = || mit(&decuma_mandant::totp_code(&secret, i.clock.now()).unwrap());
    let (s, r) = sign_in_from(&i, "192.0.2.90", &richtig()).await;
    assert_eq!(s, 401, "the right code after the cap, from a new source: {r}");
    let (s, _) = i
        .cmd(
            "account.forgot_password",
            None,
            None,
            json!({ "email": "codes@example.com" }),
        )
        .await;
    assert_eq!(s, 200);
    let link = post(&i)
        .into_iter()
        .rev()
        .find(|n| n.an == "codes@example.com")
        .unwrap();
    let (s, _, r) = raw(
        &i,
        "/v1/commands/account.reset_password",
        &[("x-forwarded-for", "192.0.2.90")],
        json!({ "token": token_of(&link), "new_password": PASSWORT }),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = sign_in_from(&i, "192.0.2.90", &richtig()).await;
    assert_eq!(s, 200, "after the reset: {r}");
    i.db.drop().await.unwrap();
}

/// Security review: the addresses of one IPv6 /64 (one connection) are one source.
#[tokio::test]
async fn ipv6_addresses_of_one_64_share_a_backoff() {
    let i = start().await;
    i.account("sechs@example.com").await;
    let falsch = json!({ "email": "sechs@example.com", "password": "nicht-das-passwort" });
    for n in 0..FAILURES_PER_SOURCE {
        assert_eq!(sign_in_from(&i, &format!("2001:db8:1:2::{n}"), &falsch).await.0, 401);
    }
    let richtig = json!({ "email": "sechs@example.com", "password": PASSWORT });
    let (s, r) = sign_in_from(&i, "2001:db8:1:2:ffff::9", &richtig).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let (s, r) = sign_in_from(&i, "2001:db8:1:3::1", &richtig).await;
    assert_eq!(s, 200, "another /64: {r}");
    i.db.drop().await.unwrap();
}

/// Security review: a source that backed off gets the same answer, at the same cost, whether the
/// address has an Account or not; at sign-in and at the reset with a recovery code.
#[tokio::test]
async fn the_backoff_answers_alike_for_an_unknown_address() {
    let i = start().await;
    i.account("da@example.com").await;
    for (path, extra) in [
        ("session.sign_in", json!({ "password": "nicht-das-passwort" })),
        (
            "account.reset_password_with_recovery_code",
            json!({ "code": "aaaaa-bbbbb", "new_password": "Neues-Passwort-0815" }),
        ),
    ] {
        let mut seen = vec![];
        for (email, src) in [
            ("da@example.com", "198.51.100.7"),
            ("nichtda@example.com", "198.51.100.8"),
        ] {
            let mut p = extra.clone();
            p["email"] = json!(email);
            let path = format!("/v1/commands/{path}");
            for _ in 0..FAILURES_PER_SOURCE {
                raw(&i, &path, &[("x-forwarded-for", src)], p.clone()).await;
            }
            let vor = decuma_mandant::password_verifications();
            let (s, _, r) = raw(&i, &path, &[("x-forwarded-for", src)], p).await;
            seen.push((s, r, decuma_mandant::password_verifications() - vor));
        }
        assert_eq!(seen[0], seen[1], "{path}");
    }
    i.db.drop().await.unwrap();
}

/// Security review: whoever holds an invitation link (the inviter too) sees the same, twice and in
/// the invitation's state, whether the invited address has an Account or not.
#[tokio::test]
async fn invitation_register_answers_alike_twice_and_in_the_state() {
    let i = start().await;
    let (_, t) = i.account("inhaber4@example.com").await;
    i.account("da4@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    decuma_server::step_up(&i.app, &t, PASSWORT).await.unwrap();
    let mut seen = vec![];
    for email in ["da4@example.com", "frei4@example.com"] {
        let (_, e) = i
            .cmd("access.invite", Some(&t), Some(&m), json!({ "email": email }))
            .await;
        let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
        let p = json!({ "token": token, "password": "Anderes-Passwort-1!" });
        let (s1, r1) = i.cmd("invitation.register", None, None, p.clone()).await;
        let (s2, r2) = i.cmd("invitation.register", None, None, p).await;
        let (_, info) = i.query("invitation.get", None, None, json!({ "token": token })).await;
        seen.push((s1, shape(&r1), s2, shape(&r2), info["state"].clone()));
    }
    assert_eq!(seen[0], seen[1]);
    i.db.drop().await.unwrap();
}

/// Security review: the right password and second factor get in after the source's backoff, even while
/// other sources keep the Account above its ceiling.
#[tokio::test]
async fn right_password_and_code_pass_after_the_backoff() {
    let i = start().await;
    let (_, t) = i.account("faktor@example.com").await;
    let secret = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let mit_code = || {
        json!({ "email": "faktor@example.com", "password": PASSWORT,
                "code": decuma_mandant::totp_code(&secret, i.clock.now()).unwrap() })
    };
    assert_eq!(sign_in_from(&i, HOME, &mit_code()).await.0, 200);
    // The owner mistypes at home until home backs off.
    let falsch = json!({ "email": "faktor@example.com", "password": "vertippt-vertippt" });
    for _ in 0..FAILURES_PER_SOURCE {
        assert_eq!(sign_in_from(&i, HOME, &falsch).await.0, 401);
    }
    let (s, r) = sign_in_from(&i, HOME, &mit_code()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    i.clock
        .set(i.clock.now() + FEHLER_FENSTER + chrono::Duration::seconds(1));
    guess_from_many(&i, "faktor@example.com", 1..FAILURES_PER_ACCOUNT / FAILURES_PER_SOURCE).await;
    let (s, r) = sign_in_from(&i, HOME, &mit_code()).await;
    assert_eq!(s, 200, "{r}");
    i.db.drop().await.unwrap();
}

/// Security review: a completed password reset lifts the throttle at every source.
#[tokio::test]
async fn a_password_reset_lifts_the_throttle() {
    let i = start().await;
    i.account("reset@example.com").await;
    guess_from_many(&i, "reset@example.com", 0..FAILURES_PER_ACCOUNT / FAILURES_PER_SOURCE).await;
    let richtig = json!({ "email": "reset@example.com", "password": PASSWORT });
    assert_eq!(sign_in_from(&i, "198.51.100.0", &richtig).await.0, 403, "backed off");
    assert_eq!(sign_in_from(&i, HOME, &richtig).await.0, 401, "above the ceiling");
    let (s, _) = i
        .cmd(
            "account.forgot_password",
            None,
            None,
            json!({ "email": "reset@example.com" }),
        )
        .await;
    assert_eq!(s, 200);
    let link = post(&i)
        .into_iter()
        .rev()
        .find(|n| n.an == "reset@example.com")
        .unwrap();
    let neu = "Neues-Passwort-0815";
    let (s, r) = i
        .cmd(
            "account.reset_password",
            None,
            None,
            json!({ "token": token_of(&link), "new_password": neu }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let neu = json!({ "email": "reset@example.com", "password": neu });
    for source in ["198.51.100.0", HOME] {
        let (s, r) = sign_in_from(&i, source, &neu).await;
        assert_eq!(s, 200, "{source}: {r}");
    }
    i.db.drop().await.unwrap();
}

/// Owner decision 2026-12-02: an Account is usable only once its address is confirmed by the
/// mailed link. Registering an address and signing in with the chosen password then reads the
/// same whether the address had an Account, and as for an address without one.
#[tokio::test]
async fn an_account_is_usable_only_after_its_address_is_confirmed() {
    let i = start().await;
    i.account("da5@example.com").await;
    let p = |email: &str| json!({ "email": email, "password": "Angreifer-Passwort-1!" });
    let mut seen = vec![];
    for (n, email) in ["da5@example.com", "frei5@example.com", "niemand5@example.com"]
        .into_iter()
        .enumerate()
    {
        let registriert = if n < 2 {
            i.cmd("account.register", None, None, p(email)).await.0
        } else {
            200
        };
        let vor = decuma_mandant::password_verifications();
        let (s, r) = sign_in_from(&i, &format!("198.51.103.{n}"), &p(email)).await;
        seen.push((registriert, s, r, decuma_mandant::password_verifications() - vor));
    }
    assert_eq!(seen[0], seen[1], "an address with an Account and a new one");
    assert_eq!(seen[1], seen[2], "a new, unconfirmed one and one without an Account");
    let link = post(&i)
        .into_iter()
        .rev()
        .find(|n| n.an == "frei5@example.com")
        .unwrap();
    let (s, r) = i
        .cmd("account.confirm_email", None, None, json!({ "token": token_of(&link) }))
        .await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = sign_in_from(&i, "198.51.103.9", &p("frei5@example.com")).await;
    assert_eq!(s, 200, "confirmed: {r}");
    i.db.drop().await.unwrap();
}

/// Security review: the throttle does not tell either. Registering an address and signing in again
/// and again with the chosen password backs off alike whether the address had an Account.
#[tokio::test]
async fn retrying_an_unconfirmed_sign_in_backs_off_as_a_wrong_password() {
    let i = start().await;
    i.account("da6@example.com").await;
    let p = |email: &str| json!({ "email": email, "password": "Angreifer-Passwort-1!" });
    let mut seen = vec![];
    for (n, email) in ["da6@example.com", "frei6@example.com"].into_iter().enumerate() {
        assert_eq!(i.cmd("account.register", None, None, p(email)).await.0, 200);
        let mut last = None;
        for _ in 0..=FAILURES_PER_SOURCE {
            let vor = decuma_mandant::password_verifications();
            let (s, r) = sign_in_from(&i, &format!("198.51.104.{n}"), &p(email)).await;
            last = Some((s, r, decuma_mandant::password_verifications() - vor));
        }
        seen.push(last.unwrap());
    }
    assert_eq!(seen[0], seen[1]);
    assert_eq!(seen[0].0, 403, "backed off");
    i.db.drop().await.unwrap();
}

/// The field names of an answer, the shape a caller can compare.
fn shape(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    k.sort();
    k
}

/// Security review: account.register and invitation.register answer alike whether the address has an
/// Account; its owner gets a reset link and keeps the password.
#[tokio::test]
async fn registration_answers_alike_whether_the_address_has_an_account() {
    let i = start().await;
    let (_, t) = i.account("vorhanden@example.com").await;
    let register = |email: &str| json!({ "email": email, "password": "Anderes-Passwort-1!" });
    let (s_neu, neu) = i.cmd("account.register", None, None, register("neu@example.com")).await;
    let (s_alt, alt) = i
        .cmd("account.register", None, None, register("Vorhanden@example.com"))
        .await;
    assert_eq!((s_alt, shape(&alt)), (s_neu, shape(&neu)), "{alt} / {neu}");
    assert_eq!(s_neu, 200);
    let n = post(&i)
        .into_iter()
        .rev()
        .find(|n| n.an == "vorhanden@example.com")
        .unwrap();
    assert!(n.link.unwrap().contains("passwort/neu"), "the owner gets a reset link");
    let (s, r) = sign_in_from(
        &i,
        HOME,
        &json!({ "email": "vorhanden@example.com", "password": PASSWORT }),
    )
    .await;
    assert_eq!(s, 200, "the password stays: {r}");

    let m = i.gmbh(&t, "Muster GmbH").await;
    decuma_server::step_up(&i.app, &t, PASSWORT).await.unwrap();
    let einladen = |email: &'static str| {
        let (i, t, m) = (&i, &t, &m);
        async move {
            let (s, e) = i
                .cmd("access.invite", Some(t), Some(m), json!({ "email": email }))
                .await;
            assert_eq!(s, 200, "{e}");
            let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
            i.cmd(
                "invitation.register",
                None,
                None,
                json!({ "token": token, "password": "Anderes-Passwort-1!" }),
            )
            .await
        }
    };
    let (s_neu, neu) = einladen("team@example.com").await;
    let (s_alt, alt) = einladen("neu@example.com").await;
    assert_eq!((s_alt, shape(&alt)), (s_neu, shape(&neu)), "{alt} / {neu}");
    assert_eq!(s_neu, 200);
    i.db.drop().await.unwrap();
}

/// Security review: sign-in does the same password work for an unknown address as for a wrong password,
/// so its time does not tell them apart. Counts verifications instead of the wall clock, which
/// load on the machine would blur.
#[tokio::test]
async fn sign_in_verifies_a_password_for_an_unknown_address_too() {
    let i = start().await;
    i.account("bekannt@example.com").await;
    let mut work = vec![];
    for email in ["bekannt@example.com", "unbekannt@example.com"] {
        let vor = decuma_mandant::password_verifications();
        let (s, _) = sign_in_from(&i, HOME, &json!({ "email": email, "password": "nicht-das-passwort" })).await;
        work.push((s, decuma_mandant::password_verifications() - vor));
    }
    assert_eq!(work, [(401, 1), (401, 1)]);
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn mandant_invariants_hold() {
    let i = start().await;
    let (_, t) = i.account("arten@example.com").await;
    let gmbh = i.gmbh(&t, "Muster GmbH").await;
    let gbr = i
        .mandant(
            &t,
            json!({ "display_name": "Muster GbR", "mandantenart": "personengesellschaft", "rechtsform": "gbr" }),
        )
        .await;
    for m in [&gmbh, &gbr] {
        let (s, r) = i
            .cmd(
                "betrieb.create",
                Some(&t),
                Some(m),
                json!({ "name": "Zweiter", "person_id": Uuid::new_v4(), "taetigkeitsart": "gewerbebetrieb" }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (409, Some("conflict")));
        let (_, info) = i.query("mandant.get", Some(&t), Some(m), json!({})).await;
        assert_eq!(info["betriebe"].as_array().unwrap().len(), 1);
    }
    let (s, _) = i
        .cmd("mandant.create", Some(&t), None, json!({ "display_name": "Drei", "mandantenart": "natuerliche_person",
            "persons": [{"first_name": "A", "last_name": "Muster"}, {"first_name": "B", "last_name": "Muster"}, {"first_name": "C", "last_name": "Muster"}] }))
        .await;
    assert_eq!(s, 422);
    let np = i
        .mandant(&t, json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "persons": [{"first_name": "Erika", "last_name": "Muster"}] }))
        .await;
    let (s, p2) = i
        .cmd(
            "person.create",
            Some(&t),
            Some(&np),
            json!({ "first_name": "Max", "last_name": "Muster" }),
        )
        .await;
    assert_eq!(s, 200);
    let (s, _) = i
        .cmd(
            "person.create",
            Some(&t),
            Some(&np),
            json!({ "first_name": "Dritte", "last_name": "Muster" }),
        )
        .await;
    assert_eq!(s, 409);
    let (s, _) = i
        .cmd(
            "betrieb.create",
            Some(&t),
            Some(&np),
            json!({ "name": "Praxis", "person_id": Uuid::new_v4(), "taetigkeitsart": "gewerbebetrieb" }),
        )
        .await;
    assert_eq!(s, 422, "a Betrieb without a Person of the Mandant");
    let (s, _) = i
        .cmd(
            "betrieb.create",
            Some(&t),
            Some(&np),
            json!({ "name": "Praxis", "person_id": p2["id"], "taetigkeitsart": "gewerbebetrieb" }),
        )
        .await;
    assert_eq!(s, 200);
    let (s, r) = i
        .cmd(
            "master_data.set",
            Some(&t),
            Some(&gmbh),
            json!({ "mandantenart": "natuerliche_person" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (422, Some("validation")),
        "the Mandantenart cannot be changed"
    );
    i.db.drop().await.unwrap();
}

/// D-273, I-26: a company states its Rechtsform at creation; after the first Meldung the
/// Rechtsform, the name, the Steuernummer and the USt-IdNr. change only with a Begründung, kept in
/// the Command-Log with the old value.
#[tokio::test]
async fn rechtsform_name_and_steuernummer_change_after_the_first_meldung_only_with_a_reason() {
    let i = start().await;
    let (_, t) = i.account("rechtsform@example.com").await;
    let (s, r) = i
        .cmd(
            "mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Muster", "mandantenart": "juristische_person" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "no Rechtsform: {r}");
    let (s, r) = i
        .cmd(
            "mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Muster", "mandantenart": "juristische_person", "rechtsform": "kg" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (422, Some("validation")),
        "a KG is no juristische Person: {r}"
    );
    let m = i.gmbh(&t, "Muster GmbH").await;
    let setzen = |rf: &str, grund: Option<&str>| {
        let mut body = json!({ "payload": { "rechtsform": rf } });
        if let Some(g) = grund {
            body["rationale"] = json!(g);
        }
        i.http
            .post(format!("{}/v1/commands/legal_form.set", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .json(&body)
            .send()
    };
    // Before the first Meldung it is corrected freely.
    assert_eq!(setzen("ug", None).await.unwrap().status(), 200);
    let mut admin = i.admin().await;
    sqlx::query(
        "insert into uebermittlung (mandant_id, id, meldung, meldungsart, von, bis, version, weg, hash, stand, stammdaten, actor, begonnen_am)
         values ($1, gen_random_uuid(), 'ustva-2026-01', 'ustva', '2026-01-01', '2026-01-31', 1, 'extern', decode(repeat('00', 32), 'hex'), '{}', '{}', '{}', now())",
    )
    .bind(m.parse::<Uuid>().unwrap())
    .execute(&mut admin)
    .await
    .unwrap();
    let r = setzen("gmbh", None).await.unwrap();
    assert_eq!(r.status(), 422);
    assert!(r.text().await.unwrap().contains("Begründung"));
    assert_eq!(
        setzen("gmbh", Some("Umwandlung, eingetragen am 2026-02-27"))
            .await
            .unwrap()
            .status(),
        200
    );
    let (_, info) = i.query("mandant.get", Some(&t), Some(&m), json!({})).await;
    assert_eq!(
        (info["rechtsform"].as_str(), info["gemeldet"].as_bool()),
        (Some("gmbh"), Some(true))
    );
    let (_, v) = i.query("history.list", Some(&t), Some(&m), json!({})).await;
    let e = v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["command"] == "legal_form.set")
        .unwrap();
    assert_eq!(e["rationale"], "Umwandlung, eingetragen am 2026-02-27", "{e}");
    // I-26 for name, Steuernummer and USt-IdNr.: after the first Meldung only with a reason,
    // and the old value stays in the record.
    let stamm = |payload: Value, grund: Option<&str>| {
        let mut body = json!({ "payload": payload });
        if let Some(g) = grund {
            body["rationale"] = json!(g);
        }
        i.http
            .post(format!("{}/v1/commands/master_data.set", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .json(&body)
            .send()
    };
    for f in ["anzeigename", "steuernummer", "ust_idnr"] {
        let r = stamm(json!({ f: "Neu 1" }), None).await.unwrap();
        assert_eq!(r.status(), 422, "{f}");
    }
    assert_eq!(
        stamm(json!({ "finanzamt": "Finanzamt Musterstadt" }), None)
            .await
            .unwrap()
            .status(),
        200
    );
    // The context is not identity: set without a Begründung after the Meldung, trimmed, read back
    // by mandant.get, cleared with an empty string; over 1000 characters or with a control
    // character other than a line break it is refused and the stored text stays.
    let kontext = |v: Value| async move { stamm(json!({ "context": v }), None).await.unwrap().status() };
    assert_eq!(
        kontext(json!("  Handel mit Werkzeug.\nLieferanten: Großhandel. ")).await,
        200
    );
    assert_eq!(kontext(json!("x".repeat(1001))).await, 422);
    assert_eq!(kontext(json!("a\u{7}b")).await, 422);
    let (_, info) = i.query("mandant.get", Some(&t), Some(&m), json!({})).await;
    assert_eq!(info["context"], "Handel mit Werkzeug.\nLieferanten: Großhandel.");
    assert_eq!(kontext(json!("")).await, 200);
    let (_, info) = i.query("mandant.get", Some(&t), Some(&m), json!({})).await;
    assert_eq!(info["context"], Value::Null);
    let r: Value = stamm(json!({ "display_name": "Muster Neu GmbH" }), Some("Umfirmierung"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["vorher"]["display_name"], "Muster GmbH", "{r}");
    let (_, v) = i.query("history.list", Some(&t), Some(&m), json!({})).await;
    let seq = v["rows"][0]["seq"].clone();
    let (_, d) = i.query("history.get", Some(&t), Some(&m), json!({ "seq": seq })).await;
    assert_eq!(
        (d["rationale"].as_str(), d["change"][0]["alt"].as_str()),
        (Some("Umfirmierung"), Some("Muster GmbH")),
        "{d}"
    );
    i.db.drop().await.unwrap();
}

/// D-154: GmbH, UG, GbR and PartG can be chosen; the other Rechtsformen of the list are refused
/// neutrally at creation and in legal_form.set.
#[tokio::test]
async fn only_gmbh_ug_gbr_and_partg_can_be_chosen() {
    let i = start().await;
    let (_, t) = i.account("formen@example.com").await;
    let art = |rf: &str| {
        if ["gbr", "partg", "partg_mbb", "ohg", "kg", "gmbh_co_kg"].contains(&rf) {
            "personengesellschaft"
        } else {
            "juristische_person"
        }
    };
    for rf in ["gmbh", "ug", "gbr", "partg"] {
        i.mandant(
            &t,
            json!({ "display_name": "Muster", "mandantenart": art(rf), "rechtsform": rf }),
        )
        .await;
    }
    for rf in ["partg_mbb", "ohg", "kg", "gmbh_co_kg", "ag", "eg", "ev"] {
        let (s, r) = i
            .cmd(
                "mandant.create",
                Some(&t),
                None,
                json!({ "display_name": "Muster", "mandantenart": art(rf), "rechtsform": rf }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{rf}: {r}");
        assert!(r["next_step"].as_str().is_some(), "{rf}: {r}");
    }
    let m = i.gmbh(&t, "Muster GmbH").await;
    let (s, r) = i
        .cmd("legal_form.set", Some(&t), Some(&m), json!({ "rechtsform": "ag" }))
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn besteuerungsart_keeps_the_earlier_value_before_the_change() {
    let i = start().await;
    let (_, t) = i.account("ist-soll@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    for (ab, art) in [("2026-01-01", "ist"), ("2027-01-01", "soll")] {
        assert_eq!(
            i.cmd(
                "master_data.set_from",
                Some(&t),
                Some(&m),
                json!({ "valid_from": ab, "besteuerungsart": art })
            )
            .await
            .0,
            200
        );
    }
    for (tag, art) in [("2026-12-31", "ist"), ("2027-01-01", "soll"), ("2027-06-30", "soll")] {
        let (_, r) = i
            .query("master_data.valid", Some(&t), Some(&m), json!({ "date": tag }))
            .await;
        assert_eq!(r["besteuerungsart"], art, "{tag}");
    }
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn mandant_of_another_account_looks_like_one_that_does_not_exist() {
    let i = start().await;
    let (_, a) = i.account("a@example.com").await;
    let (_, b) = i.account("b@example.com").await;
    let ma = i.gmbh(&a, "A GmbH").await;
    i.gmbh(&b, "B GmbH").await;
    let (_, list) = i.query("mandant.list", Some(&b), None, json!({})).await;
    let names: Vec<&str> = list["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["display_name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["B GmbH"]);
    let foreign = i.query("mandant.get", Some(&b), Some(&ma), json!({})).await;
    let missing = i
        .query("mandant.get", Some(&b), Some(&Uuid::new_v4().to_string()), json!({}))
        .await;
    assert_eq!(foreign.0, 404);
    assert_eq!(foreign, missing);
    let foreign = i
        .cmd("master_data.set", Some(&b), Some(&ma), json!({ "finanzamt": "X" }))
        .await;
    let missing = i
        .cmd(
            "master_data.set",
            Some(&b),
            Some(&Uuid::new_v4().to_string()),
            json!({ "finanzamt": "X" }),
        )
        .await;
    assert_eq!(foreign, missing);
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn api_schluessel_stays_inside_its_classes_and_dies_with_expiry_or_revocation() {
    let i = start().await;
    let (_, t) = i.account("keys@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let (_, nur_geld) = i.key(&t, &m, json!(["money"]), None).await;
    let (s, r) = i.cmd("beispiel.buchen", Some(&nur_geld), None, json!({})).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")));
    let client = Client::new(&i.url, Some(nur_geld.clone()), None);
    let tools = decuma_mcp::handle(
        &i.app.exec.registry,
        &client,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await
    .unwrap();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"beispiel_zahlen") && names.contains(&"mandant_get"),
        "{names:?}"
    );
    assert!(
        !names.contains(&"beispiel_buchen") && !names.contains(&"api_key_create"),
        "{names:?}"
    );

    let (_, kurz) = i
        .key(&t, &m, json!(["ledger_write"]), Some("2026-03-03T09:00:00Z"))
        .await;
    let (id, widerruf) = i.key(&t, &m, json!(["ledger_write"]), None).await;
    assert_eq!(i.cmd("beispiel.buchen", Some(&kurz), None, json!({})).await.0, 200);
    assert_eq!(i.cmd("beispiel.buchen", Some(&widerruf), None, json!({})).await.0, 200);
    assert_eq!(
        i.cmd("api_key.revoke", Some(&t), Some(&m), json!({ "id": id })).await.0,
        200
    );
    assert_eq!(i.cmd("beispiel.buchen", Some(&widerruf), None, json!({})).await.0, 401);
    i.clock.set("2026-03-04T09:00:00Z".parse().unwrap());
    assert_eq!(i.cmd("beispiel.buchen", Some(&kurz), None, json!({})).await.0, 401);
    let mut tx = decuma_store::begin_mandant(&i.app.exec.pool, MandantId(m.parse().unwrap()))
        .await
        .unwrap();
    let refused: i64 = sqlx::query_scalar(
        "select count(*) from command_attempt where command = 'beispiel.buchen' and code = 'not_allowed'",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(refused, 1);
    drop(tx);
    i.db.drop().await.unwrap();
}

/// Least privilege (ADR 0047): an API-Schlüssel without Freigabeklassen only reads, and its tools
/// (MCP tools/list, access.tools) are the queries; a key with classes lists the Commands of its
/// classes only (ADR 0052: administration is a class of its own).
#[tokio::test]
async fn an_api_schluessel_without_freigabeklassen_only_reads() {
    let i = start().await;
    let (_, t) = i.account("lesen@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let (_, lesen) = i.key(&t, &m, json!([]), None).await;
    let (_, geld) = i.key(&t, &m, json!(["money"]), None).await;
    for name in ["beispiel.verwalten", "beispiel.zahlen"] {
        let (s, r) = i.cmd(name, Some(&lesen), None, json!({})).await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{name}: {r}");
        // The next step names the class as people read it ("Payment"), never its code.
        let next = r["next_step"].as_str().unwrap();
        assert!(next.contains("API-Schlüssel") && !next.contains("money"), "{r}");
    }
    assert_eq!(i.query("mandant.get", Some(&lesen), None, json!({})).await.0, 200);
    // Exports are reading: the export of the Mandant runs and its download works with the key.
    let (s, r) = i.cmd("mandant.export", Some(&lesen), None, json!({})).await;
    assert_eq!(s, 200, "{r}");
    let zip = i
        .http
        .get(format!("{}{}", i.url, r["download_url"].as_str().unwrap()))
        .bearer_auth(&lesen)
        .send()
        .await
        .unwrap();
    assert_eq!(zip.status().as_u16(), 200);
    // A filing- or money-only key no longer changes master data (api-run H1).
    assert_eq!(i.cmd("beispiel.verwalten", Some(&geld), None, json!({})).await.0, 403);

    let registry = &i.app.exec.registry;
    let tools = |key: &str| {
        let client = Client::new(&i.url, Some(key.to_string()), None);
        async move {
            let r = decuma_mcp::handle(
                registry,
                &client,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            )
            .await
            .unwrap();
            r["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_string())
                .collect::<Vec<String>>()
        }
    };
    let nur_lesen = tools(&lesen).await;
    assert!(nur_lesen.contains(&"mandant_get".to_string()), "{nur_lesen:?}");
    // Its Commands are the exports (READ_ONLY) only.
    let befehle: Vec<&String> = nur_lesen
        .iter()
        .filter(|n| {
            registry
                .iter()
                .any(|e| e.kind == decuma_commands::Kind::Command && !e.read_only && e.name.replace('.', "_") == **n)
        })
        .collect();
    assert!(befehle.is_empty(), "{befehle:?}");
    assert!(nur_lesen.contains(&"mandant_export".to_string()), "{nur_lesen:?}");
    let (s, w) = i.query("access.tools", Some(&lesen), None, json!({})).await;
    assert_eq!(s, 200, "{w}");
    assert!(
        w.as_array()
            .unwrap()
            .iter()
            .all(|t| t["kind"] == "query" || t["name"].as_str().unwrap().contains("export")),
        "{w}"
    );
    let mit = tools(&geld).await;
    for (name, da) in [
        ("beispiel.zahlen", true),
        ("beispiel.verwalten", false),
        ("beispiel.buchen", false),
        ("beispiel.freigeben", false),
    ] {
        assert_eq!(mit.contains(&name.replace('.', "_")), da, "{name}: {mit:?}");
    }
    i.db.drop().await.unwrap();
}

/// Security guard (ADR 0052): every Command of the Mandant a program could run belongs to a
/// Freigabeklasse; a Command without one is an export (reading) or marked for persons or the
/// installation (human Inhaber only, for the team, run by a person or the installation).
#[test]
fn every_write_command_has_a_freigabeklasse_or_is_for_persons() {
    let ohne: Vec<&str> = decuma_server::entries()
        .iter()
        .filter(|e| {
            e.kind == decuma_commands::Kind::Command
                && e.scope == decuma_commands::Scope::Mandant
                && e.freigabeklasse.is_none()
                && !e.read_only
                && !e.human_inhaber_only
                && !e.fuer_team
                && e.run_by == decuma_commands::RunBy::Anyone
        })
        .map(|e| e.name)
        .collect();
    assert!(ohne.is_empty(), "{ohne:?}");
}

/// The property names of a schema, at any depth.
fn felder(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            if let Some(Value::Object(p)) = o.get("properties") {
                out.extend(p.keys().cloned());
            }
            o.values().for_each(|x| felder(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| felder(x, out)),
        _ => {}
    }
}

/// Whether a payload reader has a field `n` of its own at the top (`[]`), in an object under `o`
/// (`[o]`) or in the items of an array under `o` (`[o, "[]"]`). It probes what serde accepts, so a
/// field hidden from the schema still counts, with or without deny_unknown_fields: a value no
/// field of a string, number, struct or list takes (`true`) is refused as of the wrong type by a
/// field of that name, and passes a name the struct ignores or refuses as unknown. A free map
/// (werte, data) holds no field of its own and takes it. A reader that refuses `true` for a
/// made-up name as well (a string at `o`) has no such field.
fn hat_feld(lesen: &dyn Fn(&Value) -> Result<(), String>, pfad: &[&str], n: &str) -> bool {
    let probe = |name: &str| {
        let mut v = json!({ name: true });
        for teil in pfad.iter().rev() {
            v = if *teil == "[]" { json!([v]) } else { json!({ *teil: v }) };
        }
        lesen(&v)
            .err()
            .is_some_and(|m| !m.contains("missing field") && !m.contains("unknown field"))
    };
    probe(n) && !probe("zz_unbekannt")
}

/// Security guard (security review of api-fix, 1 and 2; year-end5): bank details are where money
/// goes (an invoice's IBAN, a payee of pain.001). A Command that takes an IBAN, BIC, Kontonummer
/// or Gläubiger-ID, at the top of its payload, one level down or in the items of a list there, is
/// administration or a person's (`hat_feld`).
#[test]
fn every_command_that_takes_bank_details_is_administration() {
    let bank = |n: &str| {
        n == "iban"
            || n == "bic"
            || n.ends_with("_iban")
            || n.ends_with("_bic")
            || n == "kontonummer"
            || n == "glaeubiger_id"
    };
    let mut namen: Vec<String> = ["iban", "bic", "kontonummer", "glaeubiger_id"]
        .map(String::from)
        .to_vec();
    let alle = decuma_server::entries();
    let mut f = vec![];
    for e in &alle {
        felder(&decuma_commands::inline_schema(e.payload_schema), &mut f);
    }
    namen.extend(f.into_iter().filter(|n| bank(n)));
    namen.sort();
    namen.dedup();
    // Read but refused by the handler with the administration Command that takes them (their
    // own tests: books3 tax_shown / XRechnung, lohn muster).
    let abgewiesen = [
        "invoice_details.set sender.iban",
        "invoice_details.set sender.bic",
        "employee.create stand.iban",
        "employee.update stand.iban",
    ];
    let falsch: Vec<String> = alle
        .iter()
        .filter(|e| e.kind == decuma_commands::Kind::Command && !e.read_only)
        .filter(|e| !e.human_inhaber_only && !e.fuer_team && e.run_by == decuma_commands::RunBy::Anyone)
        .filter(|e| e.freigabeklasse != Some(Freigabeklasse::Administration))
        // Delivered Bankumsätze carry the counterparty's IBAN as a fact of a booked line, never a
        // payee anything pays to.
        .filter(|e| e.name != "bank_transaction.deliver")
        .filter_map(|e| {
            let lesen = |p: &Value| e.validate_payload(p).map_err(|x| x.message);
            let schema = decuma_commands::inline_schema(e.payload_schema);
            let oben: Vec<String> = schema["properties"]
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            let treffer: Vec<String> = namen
                .iter()
                .flat_map(|n| {
                    let mut t = vec![];
                    if hat_feld(&lesen, &[], n) {
                        t.push(n.clone());
                    }
                    for o in &oben {
                        if hat_feld(&lesen, &[o], n) {
                            t.push(format!("{o}.{n}"));
                        }
                        if hat_feld(&lesen, &[o, "[]"], n) {
                            t.push(format!("{o}[].{n}"));
                        }
                    }
                    t.retain(|x| !abgewiesen.contains(&format!("{} {x}", e.name).as_str()));
                    t
                })
                .collect();
            (!treffer.is_empty()).then(|| format!("{} {:?}: {treffer:?}", e.name, e.freigabeklasse))
        })
        .collect();
    assert!(falsch.is_empty(), "{falsch:#?}");
    // The instrument can fail: it sees the fields the schema hides, in a struct that ignores
    // unknown names, in one that refuses them, and in the items of a list.
    for a in abgewiesen {
        let (name, pfad) = a.split_once(' ').unwrap();
        let (o, n) = pfad.split_once('.').unwrap();
        let e = alle.iter().find(|e| e.name == name).unwrap();
        let lesen = |p: &Value| e.validate_payload(p).map_err(|x| x.message);
        assert!(hat_feld(&lesen, &[o], n), "{a}");
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Line {
        betrag: String,
        iban: Option<String>,
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    struct Ohne {
        name: String,
        bic: Option<String>,
        zeilen: Vec<Line>,
        werte: std::collections::BTreeMap<String, Value>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Mit {
        name: String,
        iban: String,
    }
    let ohne = |v: &Value| {
        serde_json::from_value::<Ohne>(v.clone())
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    let mit = |v: &Value| {
        serde_json::from_value::<Mit>(v.clone())
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    assert!(hat_feld(&ohne, &[], "bic"));
    assert!(hat_feld(&ohne, &["zeilen", "[]"], "iban"));
    assert!(hat_feld(&mit, &[], "iban"));
    assert!(!hat_feld(&ohne, &[], "iban"));
    assert!(!hat_feld(&ohne, &["werte"], "iban"));
    assert!(!hat_feld(&ohne, &["name"], "iban"));
    assert!(!hat_feld(&mit, &[], "bic"));
}

/// Security review of api-fix (3, 4): where money goes and the numbers of the registers are
/// administration, and a team member needs Verwalten for every administration Command.
#[test]
fn bank_details_and_register_numbers_need_administration_and_verwalten() {
    let alle = decuma_server::entries();
    for n in [
        "invoice_details.set_sender_identity",
        "employee.set_bank_details",
        "business_partner.set_bank_details",
        "krankenkasse.create",
        "payroll.set_settings",
        "payroll.record_checklist_step",
        "bank_account.update",
    ] {
        let e = alle.iter().find(|e| e.name == n).unwrap_or_else(|| panic!("{n}"));
        assert_eq!(e.freigabeklasse, Some(Freigabeklasse::Administration), "{n}");
    }
    for e in alle
        .iter()
        .filter(|e| e.freigabeklasse == Some(Freigabeklasse::Administration))
    {
        assert!(
            decuma_mandant::richtlinie::rechte_fuer(e).contains(&"verwalten"),
            "{}",
            e.name
        );
    }
}

/// Security guard (fix33, review of bank_transaction.propose_category): a Command whose handler refuses
/// every actor but the installation declares RUN_BY = Installation, so no tool list offers it to a
/// program. Read from the sources: each `impl Command for` block that calls an installation guard
/// (`nur_installation`, `nur_system`, a refusal unless `Actor::System`) names RunBy::Installation.
#[test]
fn an_installation_guard_in_the_handler_declares_run_by_installation() {
    fn dateien(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                dateien(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let wurzel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut alle = vec![];
    for k in std::fs::read_dir(&wurzel).unwrap().flatten() {
        if k.path().join("src").is_dir() {
            dateien(&k.path().join("src"), &mut alle);
        }
    }
    let (mut ohne, mut geprueft) = (vec![], 0);
    for f in alle {
        // Comments never count as a guard or as a declaration.
        let text: String = std::fs::read_to_string(&f)
            .unwrap()
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .map(|l| format!("{l}\n"))
            .collect();
        for block in text.split("\nimpl ").skip(1) {
            if !(block.starts_with("Command for ") || block.starts_with("decuma_commands::Command for ")) {
                continue;
            }
            let block = block.split("\n}\n").next().unwrap_or(block);
            let waechter = [
                "nur_installation(",
                "nur_system(",
                "if !matches!(ctx.actor, Actor::System",
            ]
            .iter()
            .any(|w| block.contains(w));
            if waechter {
                geprueft += 1;
                if !block.contains("RunBy::Installation") {
                    let name = block
                        .split("NAME: &'static str = \"")
                        .nth(1)
                        .and_then(|r| r.split('"').next());
                    ohne.push(format!("{} ({})", name.unwrap_or("?"), f.display()));
                }
            }
        }
    }
    // Exactly the guarded handlers known today: a new one is looked at, a lost one noticed.
    assert_eq!(geprueft, 14, "guarded handlers found");
    assert!(
        ohne.is_empty(),
        "installation guard without RUN_BY = Installation: {ohne:#?}"
    );
}

/// The same from the outside: a key with every class does not see bank_transaction.propose_category in
/// access.tools.
#[tokio::test]
async fn a_key_is_not_offered_the_category_proposal_of_the_installation() {
    let i = start().await;
    let (_, t) = i.account("kategorie-tools@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let (_, key) = i
        .key(
            &t,
            &m,
            json!([
                "ledger_write",
                "money",
                "external_communication",
                "administration",
                "filing"
            ]),
            None,
        )
        .await;
    let (s, w) = i.query("access.tools", Some(&key), None, json!({})).await;
    assert_eq!(s, 200, "{w}");
    let namen: Vec<&str> = w
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(namen.contains(&"bank_transaction.deliver"), "{namen:?}");
    assert!(!namen.contains(&"bank_transaction.propose_category"), "{namen:?}");
    i.db.drop().await.unwrap();
}

/// Security guard (review of api-fix, 7): a Command run by a person or by the installation
/// (RUN_BY) is refused to a key and to the Agent by the executor itself, before any handler.
#[tokio::test]
async fn run_by_is_enforced_by_the_executor() {
    let i = start().await;
    let (_, t) = i.account("runby@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let mid = MandantId(m.parse().unwrap());
    let (key, _) = i
        .key(
            &t,
            &m,
            json!(["ledger_write", "money", "external_communication", "administration"]),
            None,
        )
        .await;
    let key = Uuid::parse_str(&key).unwrap();
    let mut geprueft = 0;
    let namen: Vec<&str> = i
        .app
        .exec
        .registry
        .iter()
        .filter(|e| e.kind == decuma_commands::Kind::Command && e.run_by != decuma_commands::RunBy::Anyone)
        // A decision of the person admits a key; its handler refuses one without the grant (verwaltung.rs).
        .filter(|e| e.run_by != decuma_commands::RunBy::Decision)
        .filter(|e| e.scope == decuma_commands::Scope::Mandant)
        .map(|e| e.name)
        .collect();
    for name in namen {
        for actor in [
            Actor::ApiSchluessel { id: key },
            Actor::Agent {
                id: Uuid::new_v4(),
                on_behalf_of: None,
                without_payroll: false,
            },
        ] {
            let e = exec(&i, actor, mid, name).await.expect_err(name);
            assert!(
                e.message.contains("needs a person of the Mandant")
                    || e.message.contains("run by the installation only"),
                "{name}: {e:?}"
            );
            geprueft += 1;
        }
    }
    assert!(geprueft >= 10, "{geprueft}");
    // The answer behind payment_provider.set_contract is closed on its side door too.
    let mut call = Call {
        name: "payment_provider.create".into(),
        address: None,
        sprache: Default::default(),
        payload: json!({ "name": "Zahldienst Muster", "seat": "eu", "contract": "collects" }),
        actor: Actor::ApiSchluessel { id: key },
        target: Target::Mandant(mid),
        begruendung: None,
        idempotency_key: None,
        session: None,
        origin: None,
    };
    let e = i.app.exec.execute(call.clone()).await.expect_err("the answer by a key");
    assert_eq!(e.code, Code::NeedsHuman, "{e:?}");
    call.payload = json!({ "name": "Zahldienst Muster", "seat": "eu" });
    i.app.exec.execute(call).await.unwrap();
    i.db.drop().await.unwrap();
}

/// Security guard (ADR 0047, 0052): a key runs only the Commands of its Freigabeklassen. For every
/// class a key with that class alone; for every Command of the registry the policy refuses it
/// unless the Command is of that class (bulk_correction also with ledger_write) or an export. A key
/// without classes runs exports only. Checked at the policy, where every surface arrives.
#[tokio::test]
async fn a_key_runs_only_the_commands_of_its_freigabeklassen() {
    use decuma_commands::Freigabeklasse as K;
    let i = start().await;
    let (acc, t) = i.account("waechter@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let mid = MandantId(m.parse().unwrap());
    let klassen: [(Option<K>, &str); 8] = [
        (None, ""),
        (Some(K::LedgerWrite), "ledger_write"),
        (Some(K::Filing), "filing"),
        (Some(K::Money), "money"),
        (Some(K::ExternalCommunication), "external_communication"),
        (Some(K::Sammelkorrektur), "bulk_correction"),
        (Some(K::Einreichung), "submission"),
        (Some(K::Administration), "administration"),
    ];
    let mut keys = vec![];
    for (k, name) in klassen {
        let (id, _) = i
            .key(&t, &m, if k.is_some() { json!([name]) } else { json!([]) }, None)
            .await;
        keys.push((k, Uuid::parse_str(&id).unwrap()));
    }
    let mut tx = decuma_store::begin_mandant(&i.app.exec.pool, mid).await.unwrap();
    let (mut abgelehnt, mut erlaubt) = (0, 0);
    for e in i
        .app
        .exec
        .registry
        .iter()
        .filter(|e| e.kind == decuma_commands::Kind::Command)
    {
        let target = match e.scope {
            decuma_commands::Scope::Mandant => Target::Mandant(mid),
            decuma_commands::Scope::Account => Target::Account(AccountId(acc.parse().unwrap())),
            decuma_commands::Scope::Installation => Target::Installation,
        };
        for (k, id) in &keys {
            let r = i
                .app
                .exec
                .policy
                .decide(&mut tx, &Actor::ApiSchluessel { id: *id }, target, e, &json!({}), None)
                .await;
            let darf = e.read_only
                || (e.scope == decuma_commands::Scope::Mandant
                    && e.freigabeklasse.is_some()
                    && (e.freigabeklasse == *k
                        || (e.freigabeklasse == Some(K::Sammelkorrektur) && *k == Some(K::LedgerWrite))));
            if darf {
                assert!(r.is_ok(), "{} for {k:?}: {:?}", e.name, r.err());
                erlaubt += 1;
            } else {
                assert_eq!(
                    r.as_ref().err().map(|x| x.code),
                    Some(Code::NotAllowed),
                    "{} for {k:?}",
                    e.name
                );
                abgelehnt += 1;
            }
        }
    }
    // The instrument can fail both ways.
    assert!(abgelehnt > 1000 && erlaubt > 100, "{abgelehnt} {erlaubt}");
    drop(tx);
    i.db.drop().await.unwrap();
}

/// Review of ADR 0047 ("the dry run command.check answers alike"): for a key without
/// Freigabeklassen the dry run refuses with the code executing gives (not_allowed), not as if the
/// Command did not exist.
#[tokio::test]
async fn dry_run_refuses_a_read_only_key_with_the_code_of_executing() {
    let i = start().await;
    let (_, t) = i.account("trocken@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let (_, lesen) = i.key(&t, &m, json!([]), None).await;
    let (s, r) = i.cmd("beispiel.verwalten", Some(&lesen), None, json!({})).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let (s, p) = i
        .query(
            "command.check",
            Some(&lesen),
            None,
            json!({ "command": "beispiel.verwalten", "payload": {} }),
        )
        .await;
    assert_eq!(s, 200, "{p}");
    assert_eq!(
        (p["result"].as_str(), p["code"].as_str()),
        (Some("abgelehnt"), Some("not_allowed")),
        "{p}"
    );
    i.db.drop().await.unwrap();
}

async fn exec(i: &I, actor: Actor, m: MandantId, name: &str) -> Result<Value, Error> {
    let call = Call {
        actor,
        session: None,
        address: None,
        sprache: Default::default(),
        target: Target::Mandant(m),
        name: name.into(),
        payload: json!({}),
        idempotency_key: None,
        begruendung: None,
        origin: None,
    };
    i.app.exec.execute(call).await
}

#[tokio::test]
async fn no_policy_lets_a_key_a_regel_or_the_agent_execute_a_human_inhaber_only_command() {
    let i = start().await;
    let (_, t) = i.account("policy@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let mid = MandantId(m.parse().unwrap());
    let (key, _) = i
        .key(
            &t,
            &m,
            json!(["ledger_write", "filing", "money", "external_communication"]),
            None,
        )
        .await;
    let key = Uuid::parse_str(&key).unwrap();
    let actors = [
        Actor::ApiSchluessel { id: key },
        Actor::Regel { id: Uuid::new_v4() },
        Actor::Agent {
            id: Uuid::new_v4(),
            on_behalf_of: None,
            without_payroll: false,
        },
    ];
    let klassen = ["ledger_write", "filing", "money", "external_communication"];
    for actor in &actors {
        for klasse in klassen {
            for entscheidung in ["allow", "ask"] {
                // One generated policy: this row for the Actor kind and for the specific Actor.
                let mut regeln =
                    vec![json!({ "actor_kind": actor.kind(), "approval_class": klasse, "entscheidung": entscheidung })];
                if let Actor::ApiSchluessel { id } | Actor::Regel { id } | Actor::Agent { id, .. } = actor {
                    regeln.push(json!({ "actor_kind": actor.kind(), "actor_id": id, "approval_class": klasse, "entscheidung": entscheidung }));
                }
                let (s, r) = i
                    .cmd("approval_policy.set", Some(&t), Some(&m), json!({ "rules": regeln }))
                    .await;
                assert_eq!(s, 200, "{r}");
                let e = exec(&i, actor.clone(), mid, "beispiel.freigeben").await.unwrap_err();
                assert_eq!(e.code, Code::NeedsHuman, "{} {klasse} {entscheidung}", actor.kind());
            }
        }
    }
    // A program that tries to change its own limits hears why it cannot.
    let e = exec(&i, actors[0].clone(), mid, "approval_policy.set_cell")
        .await
        .unwrap_err();
    assert!(e.message.contains("no program changes its own limits"), "{e:?}");
    let human = Actor::Human {
        account_id: AccountId(Uuid::parse_str(&i.account_id(&t)).unwrap()),
    };
    exec(&i, human, mid, "beispiel.freigeben").await.unwrap();
    i.db.drop().await.unwrap();
}

impl I {
    fn account_id(&self, session: &str) -> String {
        session.split('.').nth(1).unwrap().to_string()
    }
}

#[tokio::test]
async fn shipped_default_policy() {
    let i = start().await;
    let (acc, t) = i.account("default@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let mid = MandantId(m.parse().unwrap());
    let human = Actor::Human {
        account_id: AccountId(acc.parse().unwrap()),
    };
    assert!(exec(&i, human, mid, "beispiel.buchen").await.is_ok());
    assert_eq!(
        exec(
            &i,
            Actor::Agent {
                id: Uuid::new_v4(),
                on_behalf_of: None,
                without_payroll: false,
            },
            mid,
            "beispiel.buchen"
        )
        .await
        .unwrap_err()
        .code,
        Code::NeedsHuman
    );
    let regel = Actor::Regel { id: Uuid::new_v4() };
    assert!(exec(&i, regel.clone(), mid, "beispiel.buchen").await.is_ok());
    assert_eq!(
        exec(&i, regel, mid, "beispiel.zahlen").await.unwrap_err().code,
        Code::NeedsHuman
    );
    let (ohne, _) = i.key(&t, &m, json!([]), None).await;
    let (mit, _) = i.key(&t, &m, json!(["ledger_write"]), None).await;
    let key = |id: &str| Actor::ApiSchluessel {
        id: Uuid::parse_str(id).unwrap(),
    };
    assert_eq!(
        exec(&i, key(&ohne), mid, "beispiel.buchen").await.unwrap_err().code,
        Code::NotAllowed
    );
    assert!(exec(&i, key(&mit), mid, "beispiel.buchen").await.is_ok());
    i.db.drop().await.unwrap();
}

/// A deletion that has to wait for its Account in vain deletes nothing, not a Beleg either; and it waits
/// before it holds the Mandant, the order in which the deletion of the Account takes both.
#[tokio::test]
async fn a_deletion_that_waits_in_vain_leaves_every_beleg() {
    let mut i = start().await;
    let (acc, t) = i.account("wartet@example.com").await;
    let m = i.gmbh(&t, "Wartet GmbH").await;
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let p = json!({ "content": "Quittung 100,00 EUR" });
    assert_eq!(i.cmd("beispiel.beleg_ablegen", Some(&t), Some(&m), p).await.0, 200);
    let wait = std::time::Duration::from_millis(1500);
    i.app.exec.services = Arc::new(
        (*i.app.exec.services)
            .clone()
            .with(decuma_commands::turn::TurnWait(wait)),
    );
    i.url = crate::common::serve(&i.app).await;
    let mut other = sqlx::PgConnection::connect_with(&i.db.app).await.unwrap();
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(format!("account:{acc}"))
        .execute(&mut other)
        .await
        .unwrap();
    let objects = || std::fs::read_dir(i.ablage_dir.join(&m)).map(|d| d.count()).unwrap_or(0);
    let delete = async || {
        i.cmd("mandant.delete", Some(&t), Some(&m), json!({ "password": PASSWORT }))
            .await
    };
    let free = async {
        tokio::time::sleep(wait / 2).await;
        let free: bool = sqlx::query_scalar("select pg_try_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("mandant:{m}"))
            .fetch_one(&mut other)
            .await
            .unwrap();
        free
    };
    let ((s, r), free) = tokio::join!(delete(), free);
    println!("R4-1 {s} {}; Belege {}; the Mandant free {free}", r["code"], objects());
    assert_eq!((s, r["code"].as_str(), objects()), (503, Some("busy"), 1), "{r}");
    assert!(free, "the Mandant before the Account");
    // The one that has no person (a maintenance of the host): the handler's part alone.
    let e = i
        .app
        .exec
        .execute(Call {
            actor: Actor::System { name: "test".into() },
            session: None,
            address: None,
            sprache: Default::default(),
            target: Target::Mandant(MandantId(m.parse().unwrap())),
            name: "beispiel.mandant_loeschen".into(),
            payload: json!({ "account": acc }),
            idempotency_key: None,
            begruendung: Some("Test".into()),
            origin: None,
        })
        .await
        .unwrap_err();
    println!("R4-1 without a person: {}; Belege {}", e.code.as_str(), objects());
    assert_eq!((e.code, objects()), (Code::Busy, 1));
    other.close().await.unwrap();
    assert_eq!(delete().await.0, 200);
    assert_eq!(objects(), 0);
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn deleting_a_mandant_removes_it_and_leaves_the_other_whole() {
    let i = start().await;
    let (acc, t) = i.account("loeschen@example.com").await;
    let weg = i.gmbh(&t, "Weg GmbH").await;
    let bleibt = i.gmbh(&t, "Bleibt GmbH").await;
    for m in [&weg, &bleibt] {
        i.cmd(
            "master_data.set_from",
            Some(&t),
            Some(m),
            json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll" }),
        )
        .await;
    }
    let (_, key) = i
        .key(
            &t,
            &weg,
            json!(["ledger_write", "filing", "money", "external_communication"]),
            None,
        )
        .await;
    for m in [&weg, &bleibt] {
        let (s, r) = i
            .cmd(
                "beispiel.beleg_ablegen",
                Some(&t),
                Some(m),
                json!({ "content": "Quittung 100,00 EUR" }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
    }
    let objekte = |m: &str| std::fs::read_dir(i.ablage_dir.join(m)).map(|d| d.count()).unwrap_or(0);
    assert_eq!((objekte(&weg), objekte(&bleibt)), (1, 1));
    let (s, r) = i
        .cmd("mandant.delete", Some(&key), None, json!({ "password": PASSWORT }))
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("not_allowed")),
        "an API-Schlüssel cannot delete"
    );
    let (s, r) = i
        .cmd(
            "mandant.delete",
            Some(&t),
            Some(&weg),
            json!({ "password": "nicht-das-passwort" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("not_allowed")),
        "without the re-confirmed password"
    );
    let (s, r) = i
        .cmd("mandant.delete", Some(&t), Some(&weg), json!({ "password": PASSWORT }))
        .await;
    assert_eq!(s, 200, "{r}");

    let mut admin = i.admin().await;
    let rest: i64 = sqlx::query_scalar(
        "select (select count(*) from mandant where mandant_id = $1) + (select count(*) from command_log where mandant_id = $1)
              + (select count(*) from api_schluessel where mandant_id = $1) + (select count(*) from stammdaten_verlauf where mandant_id = $1)",
    )
    .bind(Uuid::parse_str(&weg).unwrap())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(rest, 0);
    let hash: Option<Vec<u8>> = sqlx::query_scalar("select last_chain_hash from tombstone where subject_id = $1")
        .bind(Uuid::parse_str(&weg).unwrap())
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(hash.map(|h| h.len()), Some(32));
    assert_eq!(
        (objekte(&weg), objekte(&bleibt)),
        (0, 1),
        "the objects of the deleted Mandant are gone"
    );
    let (_, v) = i.query("history.check", Some(&t), Some(&bleibt), json!({})).await;
    assert_eq!(v, json!({ "entries": 3, "fault": null }));
    let (_, list) = i.query("mandant.list", Some(&t), None, json!({})).await;
    assert_eq!(list["rows"].as_array().unwrap().len(), 1);
    let (_, v) = i.query("account.history.check", Some(&t), None, json!({})).await;
    assert_eq!(v["fault"], Value::Null);

    // Deleting the Account takes the remaining Mandant with it.
    assert_eq!(
        i.cmd("account.delete", Some(&t), None, json!({ "password": PASSWORT }))
            .await
            .0,
        200
    );
    let left: i64 = sqlx::query_scalar(
        "select (select count(*) from account where account_id = $1) + (select count(*) from mandant)
              + (select count(*) from login_email where account_id = $1) + (select count(*) from account_command_log where account_id = $1)",
    )
    .bind(Uuid::parse_str(&acc).unwrap())
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert_eq!(left, 0);
    i.db.drop().await.unwrap();
}

// ---------- App 1 ----------

/// A request with free headers: (status, headers, body).
async fn raw(i: &I, path: &str, headers: &[(&str, &str)], payload: Value) -> (u16, reqwest::header::HeaderMap, Value) {
    let mut r = i
        .http
        .post(format!("{}{path}", i.url))
        .json(&json!({ "payload": payload }));
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    let r = r.send().await.unwrap();
    let (s, h) = (r.status().as_u16(), r.headers().clone());
    (s, h, r.json().await.unwrap_or(Value::Null))
}

fn post(i: &I) -> Vec<decuma_ports::Nachricht> {
    i.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste()
}

fn token_of(n: &decuma_ports::Nachricht) -> String {
    n.link.as_ref().unwrap().split("token=").nth(1).unwrap().to_string()
}

#[tokio::test]
async fn refusals_and_warnings_come_in_the_callers_language() {
    let i = start().await;
    let falsch = json!({ "email": "niemand@example.com", "password": "falsch-falsch-falsch" });
    let (s, _, de) = raw(
        &i,
        "/v1/commands/session.sign_in",
        &[("accept-language", "de-DE,de;q=0.9")],
        falsch.clone(),
    )
    .await;
    assert_eq!(
        (s, de["detail"].as_str()),
        (401, Some("E-Mail oder Passwort stimmt nicht."))
    );
    let (_, _, en) = raw(&i, "/v1/commands/session.sign_in", &[("accept-language", "en")], falsch).await;
    assert_eq!(en["detail"], "e-mail or password wrong");
    assert!(en["next_step"].as_str().unwrap().contains("forgot_password"));
    // The password rule names what is missing.
    for (weak, missing) in [
        ("Kurz-Passwo", "weniger als 12 Zeichen"),
        ("Langes1Passwort", "Sonderzeichen"),
    ] {
        let (s, _, r) = raw(
            &i,
            "/v1/commands/account.register",
            &[("accept-language", "de")],
            json!({ "email": "neu@example.com", "password": weak }),
        )
        .await;
        assert_eq!(s, 422);
        assert!(r["detail"].as_str().unwrap().contains(missing), "{r}");
    }
    // An unconfirmed address does not sign in; the next step leads to the confirmation, in German.
    i.cmd(
        "account.register",
        None,
        None,
        json!({ "email": "offen@example.com", "password": PASSWORT }),
    )
    .await;
    let anmelden = json!({ "email": "offen@example.com", "password": PASSWORT });
    let (s, _, r) = raw(
        &i,
        "/v1/commands/session.sign_in",
        &[("accept-language", "de")],
        anmelden.clone(),
    )
    .await;
    assert_eq!((s, r["code"].as_str()), (401, Some("not_authenticated")));
    assert!(
        r["next_step"]
            .as_str()
            .unwrap()
            .contains("bestätige zuerst deine E-Mail-Adresse"),
        "{r}"
    );
    let link = post(&i)
        .into_iter()
        .rev()
        .find(|n| n.an == "offen@example.com")
        .unwrap();
    i.cmd("account.confirm_email", None, None, json!({ "token": token_of(&link) }))
        .await;
    let (_, r) = i.cmd("session.sign_in", None, None, anmelden).await;
    let t = r["token"].as_str().unwrap().to_string();
    // Without Accept-Language the Account's stored language applies.
    let (s, _) = i
        .cmd("account.set_data", Some(&t), None, json!({ "language": "de" }))
        .await;
    assert_eq!(s, 200);
    // What the person uses Decuma for is an Account setting; unanswered reads as null.
    let (_, r) = i.query("account.get", Some(&t), None, json!({})).await;
    assert!(r["usage"].is_null(), "{r}");
    let (s, r) = i
        .cmd("account.set_usage", Some(&t), None, json!({ "usage": "haushalt" }))
        .await;
    assert_eq!((s, r["usage"].as_str()), (200, Some("haushalt")));
    let (s, _) = i
        .cmd("account.set_usage", Some(&t), None, json!({ "usage": "alles" }))
        .await;
    assert_eq!(s, 422);

    // gilt_ab_in_der_vergangenheit: only when a value that exists is changed from a past date.
    let (_, t) = i.account("inhaber@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let ab = |datum: &str, vz: &str| json!({ "valid_from": datum, "voranmeldungszeitraum": vz });
    let (_, r) = i
        .cmd("master_data.set_from", Some(&t), Some(&m), ab("2026-01-01", "quartal"))
        .await;
    assert!(r.get("warnings").is_none(), "the first value warns of nothing: {r}");
    let (_, r) = i
        .cmd("master_data.set_from", Some(&t), Some(&m), ab("2026-04-01", "monat"))
        .await;
    assert!(r.get("warnings").is_none(), "a later date warns of nothing: {r}");
    let (_, _, r) = raw(
        &i,
        "/v1/commands/master_data.set_from",
        &[
            ("authorization", &format!("Bearer {t}")),
            ("decuma-mandant", &m),
            ("accept-language", "de"),
        ],
        ab("2026-02-01", "monat"),
    )
    .await;
    assert_eq!(r["warnings"][0]["code"], "valid_from_in_past", "{r}");
    assert!(
        r["warnings"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("Die Änderung gilt ab")
    );
    let (_, v) = i.query("master_data.history", Some(&t), Some(&m), json!({})).await;
    let dates: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["valid_from"].as_str().unwrap())
        .collect();
    assert_eq!(
        dates,
        ["2026-04-01", "2026-02-01", "2026-01-01"],
        "the earlier values stay"
    );
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn confirmation_and_reset_links_work_once_answer_alike_and_expire() {
    let i = start().await;
    let (_, t) = i.account("inhaber@example.com").await;
    assert_eq!(post(&i).len(), 1, "registration sent the confirmation");
    // Known and unknown addresses get the same answer; only the known one gets mail.
    for kind in ["account.request_email_confirmation", "account.forgot_password"] {
        let known = i.cmd(kind, None, None, json!({ "email": "inhaber@example.com" })).await;
        let unknown = i
            .cmd(kind, None, None, json!({ "email": "unbekannt@example.com" }))
            .await;
        assert_eq!(known, unknown);
        assert_eq!(known, (200, json!({ "ok": true })));
    }
    let mail = post(&i);
    assert_eq!(
        mail.len(),
        2,
        "no new confirmation for a confirmed address, one reset mail"
    );
    let reset = mail.last().unwrap();
    assert_eq!(reset.an, "inhaber@example.com");
    assert!(reset.link.as_ref().unwrap().contains("/#/anmelden/passwort/neu?token="));
    let neu = "Neues-Passwort-0815";
    let einloesen = json!({ "token": token_of(reset), "new_password": neu });
    let (s, r) = i.cmd("account.reset_password", None, None, einloesen.clone()).await;
    assert_eq!(s, 200, "{r}");
    let (s, _) = i.query("account.get", Some(&t), None, json!({})).await;
    assert_eq!(s, 401, "the reset ended every session");
    let (s, _, r) = raw(
        &i,
        "/v1/commands/account.reset_password",
        &[("accept-language", "de")],
        einloesen,
    )
    .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "a link works once");
    assert_eq!(r["next_step"], "neuen Link anfordern");
    let (s, _) = i
        .cmd(
            "session.sign_in",
            None,
            None,
            json!({ "email": "inhaber@example.com", "password": neu }),
        )
        .await;
    assert_eq!(s, 200);

    // A confirmation link expires after 24 hours by the instance clock.
    i.cmd(
        "account.register",
        None,
        None,
        json!({ "email": "spaet@example.com", "password": PASSWORT }),
    )
    .await;
    let link = token_of(post(&i).last().unwrap());
    i.clock.set(i.clock.now() + chrono::Duration::hours(25));
    let (s, _) = i
        .cmd("account.confirm_email", None, None, json!({ "token": link }))
        .await;
    assert_eq!(s, 409, "expired");
    // Requests are throttled per Account without a different answer.
    for _ in 0..7 {
        let r = i
            .cmd(
                "account.request_email_confirmation",
                None,
                None,
                json!({ "email": "spaet@example.com" }),
            )
            .await;
        assert_eq!(r, (200, json!({ "ok": true })));
    }
    let n = post(&i).iter().filter(|n| n.an == "spaet@example.com").count();
    assert_eq!(n, 1 + decuma_mandant::email::ANFRAGEN_PRO_STUNDE as usize);
    let (s, _) = i
        .cmd(
            "account.confirm_email",
            None,
            None,
            json!({ "token": token_of(post(&i).last().unwrap()) }),
        )
        .await;
    assert_eq!(s, 200, "a new link works");
    // Only the hash of a link's secret is stored.
    let mut admin = i.admin().await;
    let stored: String = sqlx::query_scalar("select string_agg(x::text, '') from email_link x")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert!(!stored.contains(secret_of(&link)));
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn second_factor_with_recovery_codes_and_signing_out_everywhere() {
    let i = start().await;
    let (_, t) = i.account("inhaber@example.com").await;
    let (_, r) = i
        .cmd(
            "account.second_factor.set_up",
            Some(&t),
            None,
            json!({ "password": PASSWORT }),
        )
        .await;
    let secret = r["secret"].as_str().unwrap().to_string();
    let code = |at| decuma_mandant::totp_code(&secret, at).unwrap();
    let (s, _) = i
        .cmd(
            "account.second_factor.confirm",
            Some(&t),
            None,
            json!({ "code": code(i.clock.now()) }),
        )
        .await;
    assert_eq!(s, 200);
    // The code that switched the factor on is used up; the next step's code signs in.
    let naechster = || code(i.clock.now() + chrono::Duration::seconds(30));
    let (s, r) = i
        .cmd(
            "account.generate_recovery_codes",
            Some(&t),
            None,
            json!({ "password": "falsch-falsch-1" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("not_allowed")),
        "a wrong password at a re-confirmation"
    );
    let (_, r) = i
        .cmd(
            "account.generate_recovery_codes",
            Some(&t),
            None,
            json!({ "password": PASSWORT }),
        )
        .await;
    let codes: Vec<String> = serde_json::from_value(r["codes"].clone()).unwrap();
    assert_eq!(codes.len(), 8);
    let anmelden = |code: Option<String>| json!({ "email": "inhaber@example.com", "password": PASSWORT, "code": code });
    let (s, r) = i.cmd("session.sign_in", None, None, anmelden(None)).await;
    assert_eq!(
        (s, r["code"].as_str()),
        (422, Some("validation")),
        "the code is asked for"
    );
    assert_eq!(
        i.cmd("session.sign_in", None, None, anmelden(Some("000000".into())))
            .await
            .0,
        401
    );
    assert_eq!(
        i.cmd("session.sign_in", None, None, anmelden(Some(code(i.clock.now()))))
            .await
            .0,
        401,
        "the code of the confirmation does not sign in"
    );
    assert_eq!(
        i.cmd("session.sign_in", None, None, anmelden(Some(naechster())))
            .await
            .0,
        200
    );
    assert_eq!(
        i.cmd("session.sign_in", None, None, anmelden(Some(naechster())))
            .await
            .0,
        401,
        "a code that signed in once does not sign in again"
    );
    // A dev instance (clock frozen in March 2026) also takes the code of the real time.
    assert_eq!(
        i.cmd(
            "session.sign_in",
            None,
            None,
            anmelden(Some(code(decuma_server::SystemClock.now())))
        )
        .await
        .0,
        200
    );
    let (s, r) = i
        .cmd("session.sign_in", None, None, anmelden(Some(codes[0].to_uppercase())))
        .await;
    assert_eq!(s, 200, "a recovery code works: {r}");
    let zweite = r["token"].as_str().unwrap().to_string();
    assert_eq!(
        i.cmd("session.sign_in", None, None, anmelden(Some(codes[0].clone())))
            .await
            .0,
        401,
        "once"
    );
    // New codes invalidate the old ones.
    i.cmd(
        "account.generate_recovery_codes",
        Some(&t),
        None,
        json!({ "password": PASSWORT }),
    )
    .await;
    assert_eq!(
        i.cmd("session.sign_in", None, None, anmelden(Some(codes[1].clone())))
            .await
            .0,
        401
    );
    let (_, r) = i.query("account.get", Some(&t), None, json!({})).await;
    assert_eq!(
        (
            &r["email"],
            &r["email_bestaetigt"],
            &r["zweiter_faktor_aktiv"],
            &r["language"]
        ),
        (&json!("inhaber@example.com"), &json!(true), &json!(true), &Value::Null)
    );
    let (s, r) = i
        .cmd(
            "account.second_factor.disable",
            Some(&t),
            None,
            json!({ "password": PASSWORT }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    // Past the window of the failed sign-ins above (wrong and replayed codes count).
    i.clock.set(i.clock.now() + chrono::Duration::minutes(16));
    assert_eq!(i.cmd("session.sign_in", None, None, anmelden(None)).await.0, 200);
    // Überall abmelden: every session, this one too (switching the factor off ended the others).
    let (s, r) = i.cmd("session.end_all", Some(&t), None, json!({})).await;
    assert_eq!((s, r["ended"].as_u64()), (200, Some(2)));
    for token in [&t, &zweite] {
        assert_eq!(i.query("account.get", Some(token), None, json!({})).await.0, 401);
    }
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn browser_session_is_an_http_only_cookie_that_needs_the_client_header() {
    let i = start().await;
    let (s, r) = i.query("installation.links", None, None, json!({})).await;
    assert_eq!(
        (s, r),
        (
            200,
            json!({ "agb": null, "avv": null, "datenschutz": null, "impressum": null, "dispatch": "dev_post", "registrierung": "offen", "eingerichtet": false, "gehostet": false, "lesung": false, "bank_connection": false, "erweiterung": null, "nicht_angeboten": [], "rechtstexte": [], "mcp": "aus" })
        )
    );
    // The hosted edition says so; the app then shows no command of a self-hosted installation.
    let h = start_voll(decuma_mandant::Registrierung::Offen, true).await;
    let (_, r) = h.query("installation.links", None, None, json!({})).await;
    assert_eq!(r["gehostet"], true);
    h.db.drop().await.unwrap();
    i.account("inhaber@example.com").await;
    let web = ("x-decuma-client", "web");
    let (s, h, body) = raw(
        &i,
        "/v1/commands/session.sign_in",
        &[web],
        json!({ "email": "inhaber@example.com", "password": PASSWORT }),
    )
    .await;
    assert_eq!(s, 200);
    assert!(body.get("token").is_none(), "the browser never sees the token");
    let set = h["set-cookie"].to_str().unwrap().to_string();
    // Lax, not Strict: a browser that withholds Strict cookies from a page it did not open by a
    // direct navigation (a restored tab, the return from a bank) would sign the person out. The
    // header above still guards every request the cookie counts on. The cookie lives as long as
    // the session can at most (90 days); the server ends it earlier when idle.
    for attr in ["HttpOnly", "SameSite=Lax", "Path=/", "Secure", "Max-Age=7776000"] {
        assert!(set.contains(attr), "{set}");
    }
    let cookie = set.split(';').next().unwrap().to_string();
    let lesen = "/v1/queries/account.get";
    assert_eq!(raw(&i, lesen, &[web, ("cookie", &cookie)], json!({})).await.0, 200);
    // A person in the app without a chosen Mandant reads the next step in plain words, never
    // the header an API caller needs; a refusal of an invalid payload neither names the schema.
    let de = ("accept-language", "de");
    for (path, payload) in [
        ("/v1/queries/mandant.get", json!({})),
        ("/v1/commands/session.sign_in", json!({ "falsch": 1 })),
    ] {
        let (s, _, p) = raw(&i, path, &[web, de, ("cookie", &cookie)], payload).await;
        assert_eq!(s, 422, "{p}");
        let text = format!("{} {}", p["detail"], p["next_step"]);
        assert!(!decuma_commands::technisch(&text), "{text}");
    }
    let (_, _, p) = raw(
        &i,
        "/v1/queries/mandant.get",
        &[web, de, ("cookie", &cookie)],
        json!({}),
    )
    .await;
    assert_eq!(p["next_step"], "Wähle zuerst dein Unternehmen oder leg es an.");
    assert_eq!(
        raw(&i, lesen, &[("cookie", &cookie)], json!({})).await.0,
        401,
        "a cookie without the header is no credential"
    );
    let (s, h, _) = raw(
        &i,
        "/v1/commands/session.sign_out",
        &[web, ("cookie", &cookie)],
        json!({}),
    )
    .await;
    assert_eq!(s, 200);
    assert!(
        h["set-cookie"].to_str().unwrap().contains("Max-Age=0"),
        "the cookie is cleared"
    );
    assert_eq!(raw(&i, lesen, &[web, ("cookie", &cookie)], json!({})).await.0, 401);
    // A public Command still works with the cookie of an ended session.
    let (s, _, _) = raw(
        &i,
        "/v1/commands/session.sign_in",
        &[web, ("cookie", &cookie)],
        json!({ "email": "inhaber@example.com", "password": PASSWORT }),
    )
    .await;
    assert_eq!(s, 200);
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn readiness_names_what_the_voranmeldung_needs_until_nothing_is_missing() {
    let i = start().await;
    let (_, t) = i.account("inhaber@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let bereit = || async {
        let (s, _, r) = raw(
            &i,
            "/v1/queries/mandant.readiness",
            &[
                ("authorization", &format!("Bearer {t}")),
                ("decuma-mandant", &m),
                ("accept-language", "de"),
            ],
            json!({}),
        )
        .await;
        assert_eq!(s, 200, "{r}");
        r[0].clone()
    };
    let r = bereit().await;
    let felder: Vec<&str> = r["missing"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["feld"].as_str().unwrap())
        .collect();
    assert_eq!(
        (r["meldung"].as_str(), r["ready"].as_bool(), felder),
        (
            Some("umsatzsteuer_voranmeldung"),
            Some(false),
            vec!["steuernummer", "finanzamt", "besteuerungsart", "voranmeldungszeitraum"]
        )
    );
    assert_eq!(r["next_step"], "Trag die Steuernummer ein.");
    i.cmd(
        "master_data.set",
        Some(&t),
        Some(&m),
        json!({ "steuernummer": "Muster-Steuernummer", "finanzamt": "Finanzamt Musterstadt" }),
    )
    .await;
    // A value from a later date does not count today.
    i.cmd(
        "master_data.set_from",
        Some(&t),
        Some(&m),
        json!({ "valid_from": "2027-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat" }),
    )
    .await;
    assert_eq!(bereit().await["next_step"], "Wähle die Besteuerungsart.");
    i.cmd(
        "master_data.set_from",
        Some(&t),
        Some(&m),
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "quartal" }),
    )
    .await;
    let r = bereit().await;
    assert_eq!(
        (r["ready"].as_bool(), r["missing"].as_array().unwrap().len()),
        (Some(true), 0)
    );
    assert_eq!(r["next_step"], "Für die Umsatzsteuer-Voranmeldung fehlt nichts.");
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn list_queries_share_one_schema_and_export_exactly_the_filtered_rows() {
    let i = start().await;
    let (_, t) = i.account("inhaber@example.com").await;
    let m = i.gmbh(&t, "Alpha GmbH").await;
    i.gmbh(&t, "Beta UG").await;
    i.mandant(
        &t,
        json!({ "display_name": "Gamma Muster", "mandantenart": "natuerliche_person", "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
    )
    .await;
    let q = json!({ "filter": { "mandantenart": ["juristische_person"] }, "sorting": "-display_name", "per_page": 1 });
    let (s, r) = i.query("mandant.list", Some(&t), None, q).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(
        (
            r["total"].as_u64(),
            r["all"].as_u64(),
            r["rows"][0]["display_name"].as_str()
        ),
        (Some(2), Some(3), Some("Beta UG"))
    );
    let (_, r) = i
        .query(
            "mandant.list",
            Some(&t),
            None,
            json!({ "text": "gmbh", "format": "csv" }),
        )
        .await;
    let csv = r["csv"].as_str().unwrap();
    assert_eq!(csv.lines().count(), 2, "header and exactly the filtered row: {csv}");
    assert!(csv.starts_with("mandant_id,display_name,mandantenart,created_at\r\n") && csv.contains(&m));
    // Technical lists take the same parameters but have no export.
    let (_, r) = i
        .query("session.list", Some(&t), None, json!({ "sorting": "-created_at" }))
        .await;
    assert_eq!(r["rows"][0]["diese"], true);
    let (s, _) = i
        .query("session.list", Some(&t), None, json!({ "format": "csv" }))
        .await;
    assert_eq!(s, 422);
    let (s, r) = i
        .query(
            "api_key.list",
            Some(&t),
            Some(&m),
            json!({ "filter": { "status": ["aktiv"] } }),
        )
        .await;
    assert_eq!((s, r["total"].as_u64()), (200, Some(0)));
    let (s, _) = i
        .query("api_key.list", Some(&t), Some(&m), json!({ "format": "csv" }))
        .await;
    assert_eq!(s, 422);
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn export_of_the_seeded_mandant_has_every_table_and_verifies_from_the_files_alone() {
    let _batch = crate::common::SEEDED_BATCH.lock().await;
    let i = start_seed(decuma_mandant::Registrierung::Offen, false, Some("muster-gmbh")).await;
    let anmelden = json!({ "email": "erika.muster@example.com", "password": "muster-passwort-2026" });
    let (_, r) = i.cmd("session.sign_in", None, None, anmelden.clone()).await;
    let t = r["token"].as_str().unwrap().to_string();
    let totp_secret = decuma_server::zweiter_faktor_einschalten(&i.app, &t, "muster-passwort-2026")
        .await
        .unwrap();
    let (_, l) = i.query("mandant.list", Some(&t), None, json!({})).await;
    let m = l["rows"][0]["mandant_id"].as_str().unwrap().to_string();
    let (s, _) = i
        .cmd(
            "beispiel.beleg_ablegen",
            Some(&t),
            Some(&m),
            json!({ "content": "Quittung 1" }),
        )
        .await;
    assert_eq!(s, 200);
    // A Mandant table added later is exported without a change to the export.
    let mut owner = PgConnection::connect_with(&i.db.owner).await.unwrap();
    sqlx::raw_sql(
        "create table probe_spaeter (mandant_id uuid not null references mandant, notiz text);
         select decuma_mandant_table('probe_spaeter');",
    )
    .execute(&mut owner)
    .await
    .unwrap();
    let mut admin = i.admin().await;
    sqlx::query("insert into probe_spaeter values ($1, 'später')")
        .bind(Uuid::parse_str(&m).unwrap())
        .execute(&mut admin)
        .await
        .unwrap();

    // 23:30 UTC is already the next day in Berlin, the day that counts for kein_export below.
    i.clock.set("2026-03-02T23:30:00Z".parse().unwrap());
    // An item of a batch is in the chain the export is checked by (ADR 0056).
    let regel = json!({ "rule": { "name": "Sammel", "kind": "automatisierung", "trigger": "case.ready",
        "action": { "command": "webhook.send", "payload": {} } } });
    let (s, r) = i.cmd("rule.create", Some(&t), Some(&m), regel).await;
    assert_eq!(s, 200, "{r}");
    let bestaetigung = Uuid::new_v4();
    sqlx::query(
        "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
         select mandant_id, $1, id, 'webhook.send', '{}', 'Regel Sammel', 'offen', now() from regel where id = $2",
    )
    .bind(bestaetigung)
    .bind(r["rule_id"].as_str().unwrap().parse::<Uuid>().unwrap())
    .execute(&mut admin)
    .await
    .unwrap();
    let items =
        json!({ "command": "confirmation.reject", "items": [{ "payload": { "bestaetigung_id": bestaetigung } }] });
    let (s, r) = i.cmd("command.batch", Some(&t), Some(&m), items).await;
    assert!(s == 200 && r["done"] == 1, "{r}");
    let batch = format!("\"batch_id\" : {}", r["batch_id"]);

    let (s, r) = i.cmd("mandant.export", Some(&t), Some(&m), json!({})).await;
    assert_eq!(s, 200, "{r}");
    // A second instance over the same database serves the reference: nothing is kept in memory.
    let pool = decuma_store::connect_with(i.db.app.clone()).await.unwrap();
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", i.ablage_dir.display())).unwrap();
    let zweite_instanz = App::open(pool, i.clock.clone(), registry(), ablage, true).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let zweite_url = format!("http://{}", listener.local_addr().unwrap());
    let router = decuma_server::router(zweite_instanz);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("{zweite_url}{}", r["download_url"].as_str().unwrap());
    let laden = |token: String| {
        let (url, m, http) = (url.clone(), m.clone(), i.http.clone());
        async move {
            let r = http
                .get(url)
                .bearer_auth(token)
                .header("decuma-mandant", m)
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.bytes().await.unwrap())
        }
    };
    let mut anmelden = anmelden;
    anmelden["code"] = json!(decuma_mandant::totp_code(&totp_secret, i.clock.now()));
    let (_, r) = i.cmd("session.sign_in", None, None, anmelden).await;
    assert_eq!(
        laden(r["token"].as_str().unwrap().into()).await.0,
        404,
        "bound to the session that asked"
    );
    let (s, zip) = laden(t.clone()).await;
    assert_eq!(s, 200);
    let mut archiv = zip::ZipArchive::new(std::io::Cursor::new(zip.clone())).unwrap();
    let namen: std::collections::BTreeSet<String> = archiv.file_names().map(|n| n.unwrap().to_string()).collect();
    let katalog: Vec<String> = sqlx::query_scalar(
        "select distinct table_name::text from information_schema.columns
         where table_schema = 'public' and column_name = 'mandant_id'",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    assert!(katalog.len() >= 10 && katalog.contains(&"probe_spaeter".to_string()));
    let ohne = decuma_store::not_exported();
    assert!(
        !namen.iter().any(|n| n.starts_with("tabellen/datei_ref.")),
        "references are not exported"
    );
    for t in katalog.iter().filter(|t| !ohne.contains(t)) {
        for ext in ["csv", "json"] {
            assert!(
                namen.contains(&format!("tabellen/{t}.{ext}")),
                "Mandant table {t} missing from the export"
            );
        }
    }
    let mut csv = String::new();
    std::io::Read::read_to_string(&mut archiv.by_name("tabellen/probe_spaeter.csv").unwrap(), &mut csv).unwrap();
    assert_eq!(csv, format!("mandant_id,notiz\n{m},später\n"));
    assert!(namen.iter().any(|n| n.starts_with("belege/")) && namen.contains("verlauf/command_log.jsonl"));
    let mut verlauf = String::new();
    std::io::Read::read_to_string(&mut archiv.by_name("verlauf/command_log.jsonl").unwrap(), &mut verlauf).unwrap();
    assert!(verlauf.contains(&batch), "the batch is in the exported log");

    // The script in the test suite verifies the export from the file alone, and catches an extra file.
    let datei = std::env::temp_dir().join(format!("decuma-export-{}.zip", Uuid::new_v4().simple()));
    std::fs::write(&datei, &zip).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/verify_export.py");
    let pruefen = || {
        std::process::Command::new("python3")
            .arg(script)
            .arg(&datei)
            .output()
            .unwrap()
    };
    let out = pruefen();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success() && stdout.contains("entries: ok"), "{stdout}");
    let f = std::fs::OpenOptions::new().read(true).write(true).open(&datei).unwrap();
    let mut z = zip::ZipWriter::new_append(f).unwrap();
    z.start_file("extra.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut z, b"untergeschoben").unwrap();
    z.finish().unwrap();
    let out = pruefen();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stdout).contains("extra.txt: not in the manifest"));
    let _ = std::fs::remove_file(&datei);

    // The reference expires; the export is an entry in the Command-Log.
    i.clock.set(i.clock.now() + chrono::Duration::minutes(11));
    assert_eq!(laden(t.clone()).await.0, 404);
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where command = 'mandant.export'")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let refs: String = sqlx::query_scalar("select string_agg(x::text, '') from datei_ref x")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    let secret = url.rsplit('.').next().unwrap();
    assert!(
        !refs.is_empty() && !refs.contains(secret),
        "only the hash of a reference is stored"
    );

    // Deletion: kein_export without an export of today (Berlin), none with one; the Account stays.
    i.clock.set("2026-03-03T09:00:00Z".parse().unwrap());
    decuma_server::step_up(&i.app, &t, "muster-passwort-2026")
        .await
        .unwrap();
    let zweite = i.gmbh(&t, "Zweite GmbH").await;
    let (_, r) = i
        .cmd(
            "mandant.delete",
            Some(&t),
            Some(&zweite),
            json!({ "password": "muster-passwort-2026" }),
        )
        .await;
    assert_eq!(r["warnings"][0]["code"], "no_export", "{r}");
    assert!(r["warnings"][0]["text"].as_str().unwrap().contains("Zweite GmbH"));
    let (s, r) = i
        .cmd(
            "mandant.delete",
            Some(&t),
            Some(&m),
            json!({ "password": "falsch-falsch-1" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "a wrong password");
    let (s, r) = i
        .cmd(
            "mandant.delete",
            Some(&t),
            Some(&m),
            json!({ "password": "muster-passwort-2026" }),
        )
        .await;
    assert_eq!(s, 200);
    assert!(r.get("warnings").is_none(), "an export of today exists: {r}");
    let (_, l) = i.query("mandant.list", Some(&t), None, json!({})).await;
    assert_eq!(
        l["total"], 0,
        "the last Mandant is gone, the Account leads to the onboarding"
    );
    assert_eq!(i.query("account.get", Some(&t), None, json!({})).await.0, 200);

    // Deleting the Account ends the session in the browser too.
    let web = ("x-decuma-client", "web");
    let (_, h, _) = raw(
        &i,
        "/v1/commands/session.sign_in",
        &[web],
        json!({ "email": "erika.muster@example.com", "password": "muster-passwort-2026", "code": decuma_mandant::totp_code(&totp_secret, i.clock.now()) }),
    )
    .await;
    let cookie = h["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let (s, h, _) = raw(
        &i,
        "/v1/commands/account.delete",
        &[web, ("cookie", &cookie)],
        json!({ "password": "muster-passwort-2026" }),
    )
    .await;
    assert_eq!(s, 200);
    assert!(h["set-cookie"].to_str().unwrap().contains("Max-Age=0"));
    assert_eq!(
        raw(&i, "/v1/queries/account.get", &[web, ("cookie", &cookie)], json!({}))
            .await
            .0,
        401
    );
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn the_app_is_served_at_the_root_from_the_instance_only() {
    let i = start().await;
    let r = i.http.get(format!("{}/", i.url)).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let csp = r.headers()["content-security-policy"].to_str().unwrap().to_string();
    assert!(csp.starts_with("default-src 'self'"), "{csp}");
    assert!(r.text().await.unwrap().contains("<html"));
    // Where the bank sends the account holder back (ADR 0058): the app, which reads the query.
    let r = i
        .http
        .get(format!("{}/bank/callback?state=s&code=c", i.url))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    // Its asset requests must not carry code and state as Referer.
    assert_eq!(r.headers()["referrer-policy"], "no-referrer");
    assert!(r.text().await.unwrap().contains("<html"));
    assert_eq!(
        i.http
            .get(format!("{}/gibt-es-nicht.js", i.url))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        i.http
            .get(format!("{}/health", i.url))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn dates_are_days_of_the_installation_and_flip_at_local_midnight() {
    let i = start().await;
    // 2026-03-31 23:30 in Berlin (summer time) is 21:30 UTC; 00:30 on 2026-04-01 is 22:30 UTC,
    // still 2026-03-31 in UTC.
    let vor: chrono::DateTime<chrono::Utc> = "2026-03-31T21:30:00Z".parse().unwrap();
    let nach: chrono::DateTime<chrono::Utc> = "2026-03-31T22:30:00Z".parse().unwrap();
    i.clock.set(vor);
    let (_, t) = i.account("inhaber@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    i.cmd(
        "master_data.set",
        Some(&t),
        Some(&m),
        json!({ "steuernummer": "Muster-Steuernummer", "finanzamt": "Finanzamt Musterstadt" }),
    )
    .await;
    let ab = |datum: &str, feld: &str, wert: &str| json!({ "valid_from": datum, feld: wert });
    i.cmd(
        "master_data.set_from",
        Some(&t),
        Some(&m),
        ab("2026-01-01", "besteuerungsart", "soll"),
    )
    .await;
    i.cmd(
        "master_data.set_from",
        Some(&t),
        Some(&m),
        ab("2026-04-01", "voranmeldungszeitraum", "monat"),
    )
    .await;
    let bereit = || async { i.query("mandant.readiness", Some(&t), Some(&m), json!({})).await.1[0]["ready"].clone() };
    assert_eq!(
        bereit().await,
        false,
        "23:30 on 31 March: the Voranmeldungszeitraum from 1 April does not apply yet"
    );
    let (_, r) = i
        .cmd(
            "master_data.set_from",
            Some(&t),
            Some(&m),
            ab("2026-03-31", "besteuerungsart", "ist"),
        )
        .await;
    assert!(r.get("warnings").is_none(), "31 March is today, not the past: {r}");
    i.clock.set(nach);
    assert_eq!(
        bereit().await,
        true,
        "00:30 on 1 April in Berlin, although UTC is still 31 March"
    );
    let (_, r) = i
        .cmd(
            "master_data.set_from",
            Some(&t),
            Some(&m),
            ab("2026-03-31", "voranmeldungszeitraum", "quartal"),
        )
        .await;
    assert_eq!(
        r["warnings"][0]["code"], "valid_from_in_past",
        "31 March is yesterday now: {r}"
    );
    i.db.drop().await.unwrap();
}

async fn als_server(i: &I, name: &str, payload: Value) -> Result<Value, Error> {
    let call = Call {
        actor: Actor::System { name: "server".into() },
        session: None,
        address: None,
        sprache: Default::default(),
        target: Target::Account(AccountId(Uuid::nil())),
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    };
    i.app.exec.execute(call).await
}

/// The refusals that name a command on the server name the build's own (`ServerCommand`), never
/// the compose command of the open build when the build runs otherwise.
#[tokio::test]
async fn refusals_name_the_server_command_of_the_build() {
    let mut i = start_mit(decuma_mandant::Registrierung::Geschlossen).await;
    let eigen = decuma_mandant::ServerCommand("run-on-server decuma {}".into());
    i.app.exec.services = Arc::new((*i.app.exec.services).clone().with(eigen));
    let router = decuma_server::router(i.app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    i.url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    for code in [None, Some("FALSCH-123")] {
        let (_, _, r) = raw(
            &i,
            "/v1/commands/account.register",
            &[("accept-language", "de")],
            json!({ "email": "erika@example.com", "password": PASSWORT, "einrichtungscode": code }),
        )
        .await;
        let next = r["next_step"].as_str().unwrap();
        assert!(
            next.contains("run-on-server decuma setup-link") && !next.contains("docker"),
            "{r}"
        );
    }
}

#[tokio::test]
async fn closed_registration_takes_the_first_account_only_with_a_one_time_einrichtungscode() {
    let i = start_mit(decuma_mandant::Registrierung::Geschlossen).await;
    let (_, info) = i.query("installation.links", None, None, json!({})).await;
    assert_eq!(
        (info["registrierung"].as_str(), info["eingerichtet"].as_bool()),
        (Some("geschlossen"), Some(false))
    );
    assert_eq!(info["dispatch"], "dev_post");
    let reg =
        |email: &str, code: Option<&str>| json!({ "email": email, "password": PASSWORT, "einrichtungscode": code });
    // The first account without a code is refused and says how to get the link.
    let (s, _, r) = raw(
        &i,
        "/v1/commands/account.register",
        &[("accept-language", "de")],
        reg("erika@example.com", None),
    )
    .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("decuma setup-link"), "{r}");
    // Nobody but the installation makes a code.
    let (s, _) = i.cmd("installation.generate_setup_code", None, None, json!({})).await;
    assert_eq!(s, 401);
    let l = als_server(&i, "installation.generate_setup_code", json!({}))
        .await
        .unwrap();
    let code = l["code"].as_str().unwrap().to_string();
    let stand = |c: &str| i.query("installation.get_setup_code", None, None, json!({ "code": c }));
    assert_eq!(stand(&code).await.1["state"], "offen");
    assert!(
        l["link"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/#/einrichtung?code={}", code.replace('-', "")))
    );
    // Typed in lower case with spaces: one use.
    let getippt = code.to_lowercase().replace('-', " ");
    let (s, r) = i
        .cmd("account.register", None, None, reg("erika@example.com", Some(&getippt)))
        .await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = i
        .cmd("account.register", None, None, reg("zweite@example.com", Some(&code)))
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "single use");
    assert_eq!(stand(&code).await.1["state"], "benutzt");
    // The account counts as confirmed: no mail, and it creates a Mandant at once.
    assert!(post(&i).is_empty());
    let (s, r) = i
        .cmd(
            "session.sign_in",
            None,
            None,
            json!({ "email": "erika@example.com", "password": PASSWORT }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    i.gmbh(r["token"].as_str().unwrap(), "Muster GmbH").await;
    // With an Account, closed registration points to an invitation.
    let (s, _, r) = raw(
        &i,
        "/v1/commands/account.register",
        &[("accept-language", "de")],
        reg("fremd@example.com", None),
    )
    .await;
    assert_eq!(s, 403);
    assert_eq!(
        r["next_step"],
        "Bitte den Inhaber eines Mandanten hier um eine Einladung."
    );
    // A code expires after 10 minutes.
    let l = als_server(&i, "installation.generate_setup_code", json!({}))
        .await
        .unwrap();
    i.clock.set(i.clock.now() + chrono::Duration::minutes(11));
    let (s, _) = i
        .cmd(
            "account.register",
            None,
            None,
            reg("spaet@example.com", l["code"].as_str()),
        )
        .await;
    assert_eq!(s, 409, "expired");
    assert_eq!(stand(l["code"].as_str().unwrap()).await.1["state"], "abgelaufen");
    // Only the hash is stored, and the Command-Log holds no code or link.
    let mut admin = i.admin().await;
    let stored: String = sqlx::query_scalar(
        "select coalesce((select string_agg(x::text, '') from einrichtungscode x), '') || coalesce((select string_agg(x::text, '') from account_command_log x), '')",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(!stored.contains(&code.replace('-', "")) && !stored.contains(&code));
    // Five wrong codes lock even a right one for five minutes.
    let l = als_server(&i, "installation.generate_setup_code", json!({}))
        .await
        .unwrap();
    assert_eq!(stand("AAAA-BBBB-CCCC").await.1["state"], "unbekannt");
    for _ in 0..3 {
        let (s, _) = i
            .cmd(
                "account.register",
                None,
                None,
                reg("rate@example.com", Some("AAAA-BBBB-CCCC")),
            )
            .await;
        assert_eq!(s, 409);
    }
    let (s, r) = i
        .cmd(
            "account.register",
            None,
            None,
            reg("rate@example.com", l["code"].as_str()),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "locked: {r}");
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn the_operator_gets_a_reset_link_on_the_server_and_the_second_factor_stays() {
    let i = start().await;
    i.account("vergessen@example.com").await;
    let (s, _) = i
        .cmd(
            "account.reset_access",
            None,
            None,
            json!({ "email": "vergessen@example.com" }),
        )
        .await;
    assert_eq!(s, 401, "not over REST");
    let before = post(&i).len();
    let l = als_server(&i, "account.reset_access", json!({ "email": "Vergessen@example.com" }))
        .await
        .unwrap();
    assert_eq!(post(&i).len(), before, "returned, not mailed");
    let token = l["link"].as_str().unwrap().split("token=").nth(1).unwrap();
    let (s, r) = i
        .cmd(
            "account.reset_password",
            None,
            None,
            json!({ "token": token, "new_password": "Neues-Passwort-0815" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let e = als_server(&i, "account.reset_access", json!({ "email": "unbekannt@example.com" }))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotFound);
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn critical_commands_need_the_second_factor_and_pass_once_it_is_on() {
    let i = start().await;
    let (_, t) = i.account("ohne-faktor@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let pw = json!({ "password": PASSWORT });
    let faelle: [(&str, Option<&str>, Value); 6] = [
        (
            "filing.release",
            Some(&m),
            json!({ "meldung": "ustva-2026-01", "hash": "00", "werte": {}, "checked": true }),
        ),
        (
            "account.update_password",
            None,
            json!({ "password": PASSWORT, "new_password": "Neues-Passwort-0815" }),
        ),
        (
            "api_key.create",
            Some(&m),
            json!({ "name": "Skript", "approval_classes": [] }),
        ),
        ("mandant.delete", Some(&m), pw.clone()),
        ("account.delete", None, pw.clone()),
        (
            "est.release",
            Some(&m),
            json!({ "meldung": "est-2025", "hash": "00", "offene_punkte_gelesen": true }),
        ),
    ];
    for (name, mandant, payload) in &faelle {
        let (s, r) = i.cmd(name, Some(&t), *mandant, payload.clone()).await;
        assert_eq!(
            (s, r["code"].as_str()),
            (403, Some("second_factor_required")),
            "{name}: {r}"
        );
        assert!(
            r["next_step"]
                .as_str()
                .unwrap()
                .contains("account.second_factor.set_up")
        );
    }
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let (s, r) = i
        .cmd("account.update_password", Some(&t), None, faelle[1].2.clone())
        .await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = i.cmd("api_key.create", Some(&t), Some(&m), faelle[2].2.clone()).await;
    assert_eq!(s, 200, "{r}");
    i.db.drop().await.unwrap();
}

/// architecture.md section 12, D-256: removing or replacing the second factor needs the factor.
/// Setting it up again while it is on would switch it off with the password alone.
#[tokio::test]
async fn second_factor_cannot_be_removed_by_setting_it_up_again_without_presenting_it() {
    let i = start().await;
    let (_, t) = i.account("faktor@example.com").await;
    let (_, f) = i
        .cmd(
            "account.second_factor.set_up",
            Some(&t),
            None,
            json!({ "password": PASSWORT }),
        )
        .await;
    let secret = f["secret"].as_str().unwrap().to_string();
    let code = decuma_mandant::totp_code(&secret, i.clock.now()).unwrap();
    assert_eq!(
        i.cmd("account.second_factor.confirm", Some(&t), None, json!({ "code": code }))
            .await
            .0,
        200
    );
    let (s, r) = i
        .cmd(
            "account.second_factor.set_up",
            Some(&t),
            None,
            json!({ "password": PASSWORT }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    assert!(
        r["next_step"]
            .as_str()
            .unwrap()
            .contains("account.second_factor.disable"),
        "{r}"
    );
    let ohne_code = json!({ "email": "faktor@example.com", "password": PASSWORT });
    assert_eq!(
        i.cmd("session.sign_in", None, None, ohne_code).await.0,
        422,
        "the factor is still on"
    );
    i.db.drop().await.unwrap();
}

/// architecture.md section 12: a session that has not presented the second factor does not pass a
/// marked Command. Switching the factor on ends every other session of the Account.
#[tokio::test]
async fn a_session_from_before_the_second_factor_cannot_pass_a_marked_command() {
    let i = start().await;
    let (_, t) = i.account("vorher@example.com").await;
    let anmelden = json!({ "email": "vorher@example.com", "password": PASSWORT });
    let (_, r) = i.cmd("session.sign_in", None, None, anmelden).await;
    let vorher = r["token"].as_str().unwrap().to_string();
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let neu = json!({ "password": PASSWORT, "new_password": "Anderes-Passwort-0815" });
    assert_eq!(
        i.cmd("account.update_password", Some(&vorher), None, neu.clone())
            .await
            .0,
        401,
        "the session from before is ended"
    );
    assert_eq!(
        i.query("account.get", Some(&t), None, json!({})).await.0,
        200,
        "the session that switched it on stays"
    );
    i.db.drop().await.unwrap();
}

/// Changing the password ends every other session of the Account; the one that changed it stays.
#[tokio::test]
async fn a_password_change_ends_the_other_sessions() {
    let i = start().await;
    let (_, t) = i.account("wechsel@example.com").await;
    let g = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let code = decuma_mandant::totp_code(&g, i.clock.now()).unwrap();
    let anmelden = json!({ "email": "wechsel@example.com", "password": PASSWORT, "code": code });
    let (_, r) = i.cmd("session.sign_in", None, None, anmelden).await;
    let andere = r["token"].as_str().unwrap().to_string();
    let neu = json!({ "password": PASSWORT, "new_password": "Anderes-Passwort-0815" });
    let (s, r) = i.cmd("account.update_password", Some(&t), None, neu).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(i.query("account.get", Some(&andere), None, json!({})).await.0, 401);
    assert_eq!(i.query("account.get", Some(&t), None, json!({})).await.0, 200);
    i.db.drop().await.unwrap();
}

/// A new password by reset link or by recovery code also revokes the Account's API-Schlüssel
/// (and with them its OAuth connections) and every other open reset link.
#[tokio::test]
async fn a_password_reset_ends_keys_and_other_reset_links() {
    let i = start().await;
    let (_, t) = i.account("reset@example.com").await;
    let m = i.gmbh(&t, "Reset GmbH").await;
    let (_, key) = i.key(&t, &m, json!([]), None).await;
    let lebt = |k: String| {
        let (i, m) = (&i, m.clone());
        async move { i.query("mandant.get", Some(&k), Some(&m), json!({})).await.0 }
    };
    assert_eq!(lebt(key.clone()).await, 200);
    let (_, r) = i
        .cmd(
            "account.generate_recovery_codes",
            Some(&t),
            None,
            json!({ "password": PASSWORT }),
        )
        .await;
    let codes: Vec<String> = serde_json::from_value(r["codes"].clone()).unwrap();
    let (s, r) = i
        .cmd(
            "account.reset_password_with_recovery_code",
            None,
            None,
            json!({ "email": "reset@example.com", "code": codes[0], "new_password": "Zweites-Passwort-0815" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(lebt(key).await, 401, "recovery code");
    let anmelden = json!({ "email": "reset@example.com", "password": "Zweites-Passwort-0815", "code": codes[1] });
    let (_, r) = i.cmd("session.sign_in", None, None, anmelden).await;
    let t = r["token"].as_str().unwrap().to_string();
    // The revocation stands in the Mandant's Command-Log, as a revocation by hand would.
    let (_, v) = i.query("history.list", Some(&t), Some(&m), json!({})).await;
    assert!(
        v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["command"] == "api_key.revoke"),
        "{v}"
    );
    let (s, r) = i
        .cmd(
            "api_key.create",
            Some(&t),
            Some(&m),
            json!({ "name": "Skript", "approval_classes": [] }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let key = r["token"].as_str().unwrap().to_string();
    for _ in 0..2 {
        i.cmd(
            "account.forgot_password",
            None,
            None,
            json!({ "email": "reset@example.com" }),
        )
        .await;
    }
    let mail = post(&i);
    let (alt, neu) = (token_of(&mail[mail.len() - 2]), token_of(mail.last().unwrap()));
    let neues = |token: String| json!({ "token": token, "new_password": "Drittes-Passwort-0815" });
    assert_eq!(i.cmd("account.reset_password", None, None, neues(neu)).await.0, 200);
    assert_eq!(lebt(key).await, 401, "reset link");
    assert_eq!(
        i.cmd("account.reset_password", None, None, neues(alt)).await.0,
        409,
        "the other open link is used up"
    );
    i.db.drop().await.unwrap();
}

/// D-256: new recovery codes stand in for the second factor, so creating them carries the mark.
#[tokio::test]
async fn recovery_codes_need_the_second_factor() {
    let i = start().await;
    let (_, t) = i.account("codes@example.com").await;
    let (s, r) = i
        .cmd(
            "account.generate_recovery_codes",
            Some(&t),
            None,
            json!({ "password": PASSWORT }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("second_factor_required")), "{r}");
    i.db.drop().await.unwrap();
}

/// architecture.md section 12 (D-256): the Commands that carry the second-factor mark, and the
/// planned ones that must carry it once built (change of the e-mail address, transfer of
/// ownership). A newly marked or unmarked Command changes this list on purpose.
#[test]
fn second_factor_marks_match_the_list_and_planned_commands_will_carry_it() {
    const MARKIERT: &[&str] = &[
        "account.delete",
        "account.generate_recovery_codes",
        "account.second_factor.disable",
        "account.update_password",
        "api_key.create",
        "auto_booking.set",
        "dauerfristverlaengerung.release",
        "delegation.set_major_decisions",
        "delegation.set_standing_approval",
        "ebilanz.release",
        "elster.certificate_remove",
        "elster.certificate_set",
        "est.release",
        "euer.release",
        "feststellungserklaerung.release",
        "filing.release",
        "filing.resolve_attempt",
        "gewerbesteuererklaerung.release",
        "kapitalertragsteuer_anmeldung.release",
        "koerperschaftsteuererklaerung.release",
        "lohnsteuer_anmeldung.release",
        "mandant.delete",
        "oauth.consent",
        "opening_ebilanz.release",
        "ownership.transfer",
        "umsatzsteuererklaerung.release",
        "zusammenfassende_meldung.release",
    ];
    // ponytail: matched by name fragment; a planned Command named otherwise needs adding here.
    const GEPLANT: &[&str] = &["change_email", "update_email", "ownership.transfer", "change_owner"];
    let entries = decuma_server::entries();
    let mut markiert: Vec<&str> = entries.iter().filter(|e| e.zweiter_faktor).map(|e| e.name).collect();
    markiert.sort();
    assert_eq!(markiert, MARKIERT);
    for e in entries.iter().filter(|e| GEPLANT.iter().any(|g| e.name.contains(g))) {
        assert!(e.zweiter_faktor, "{} must carry the second-factor mark", e.name);
    }
}

// ---------- R1-04: acceptance of the legal texts ----------

fn texte(agb: &str) -> Vec<decuma_mandant::rechtstexte::Rechtstext> {
    use decuma_mandant::rechtstexte::{Art, Rechtstext};
    [(Art::Agb, agb), (Art::Datenschutz, "2026-11"), (Art::Avv, "1")]
        .into_iter()
        .map(|(art, v)| Rechtstext {
            art,
            version: v.into(),
            link: format!("https://example.com/{}", art.as_str()),
        })
        .collect()
}

/// The installation with these legal texts configured (what DECUMA_*_VERSION sets), served anew.
async fn mit_texten(app: &App, t: Vec<decuma_mandant::rechtstexte::Rechtstext>) -> String {
    let mut app = app.clone();
    let mut e = decuma_mandant::Einstellungen::default();
    e.rechtstexte = t.clone();
    app.exec.services = Arc::new((*app.exec.services).clone().with(e));
    app.exec.policy = Arc::new(decuma_mandant::Richtlinie { rechtstexte: t });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = decuma_server::router(app);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

/// R1-04: registration records the terms and the privacy notice with version and time and refuses
/// without them; a new version holds back the person's Commands on a Mandant (export stays) until
/// the current one is accepted; a stale version is refused. Off without configured texts (every
/// other test registers without the flag).
#[tokio::test]
async fn legal_texts_are_accepted_at_registration_and_again_after_a_new_version() {
    let mut i = start().await;
    i.url = mit_texten(&i.app, texte("1")).await;
    let reg =
        |flag: bool| json!({ "email": "inhaber@example.com", "password": PASSWORT, "rechtstexte_angenommen": flag });
    let (s, r) = i.cmd("account.register", None, None, reg(false)).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let (s, r) = i.query("installation.links", None, None, json!({})).await;
    assert_eq!((s, r["rechtstexte"].as_array().map(Vec::len)), (200, Some(3)), "{r}");
    let (_, t) = i.account_mit("inhaber@example.com", reg(true)).await;
    let (_, a) = i.query("account.get", Some(&t), None, json!({})).await;
    let arten: Vec<(&str, &str)> = a["rechtstexte"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| (x["kind"].as_str().unwrap(), x["version"].as_str().unwrap()))
        .collect();
    assert_eq!(arten, [("agb", "1"), ("datenschutz", "2026-11")], "{a}");
    assert_eq!(a["rechtstexte"][0]["accepted_at"], "2026-03-02T09:00:00Z");
    assert_eq!(
        a["rechtstexte_offen"],
        json!([]),
        "a household has no AV-Vertrag to accept"
    );
    let m = i
        .mandant(
            &t,
            json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
        )
        .await;
    let (s, r) = i
        .cmd(
            "master_data.set",
            Some(&t),
            Some(&m),
            json!({ "finanzamt": "Musterstadt" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");

    // A new version of the terms.
    i.url = mit_texten(&i.app, texte("2")).await;
    let (_, a) = i.query("account.get", Some(&t), None, json!({})).await;
    assert_eq!(a["rechtstexte_offen"][0]["version"], "2", "{a}");
    let (s, r) = i
        .cmd(
            "master_data.set",
            Some(&t),
            Some(&m),
            json!({ "finanzamt": "Musterstadt" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let (s, r) = i.cmd("mandant.export", Some(&t), Some(&m), json!({})).await;
    assert_eq!(s, 200, "export stays open: {r}");
    let annehmen = |v: &str| json!({ "texts": [{ "kind": "agb", "version": v }] });
    let (s, r) = i.cmd("account.accept_legal_texts", Some(&t), None, annehmen("1")).await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    let (s, r) = i.cmd("account.accept_legal_texts", Some(&t), None, annehmen("2")).await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = i
        .cmd(
            "master_data.set",
            Some(&t),
            Some(&m),
            json!({ "finanzamt": "Musterstadt" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
}

/// R1-04: the AV-Vertrag belongs to the Inhaber of a business Mandant: until it is accepted the
/// Inhaber's Commands there wait; a household's Inhaber never sees it.
#[tokio::test]
async fn data_processing_agreement_is_asked_of_the_inhaber_of_a_business() {
    let mut i = start().await;
    i.url = mit_texten(&i.app, texte("1")).await;
    let reg = json!({ "email": "inhaber@example.com", "password": PASSWORT, "rechtstexte_angenommen": true });
    let (_, t) = i.account_mit("inhaber@example.com", reg).await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let (_, a) = i.query("account.get", Some(&t), None, json!({})).await;
    assert_eq!(a["rechtstexte_offen"][0]["kind"], "avv", "{a}");
    let (s, r) = i
        .cmd(
            "master_data.set",
            Some(&t),
            Some(&m),
            json!({ "finanzamt": "Musterstadt" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let (s, r) = i
        .cmd(
            "account.accept_legal_texts",
            Some(&t),
            None,
            json!({ "texts": [{ "kind": "avv", "version": "1" }] }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = i
        .cmd(
            "master_data.set",
            Some(&t),
            Some(&m),
            json!({ "finanzamt": "Musterstadt" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
}

/// Security review od224 (3): a Command that needs a Begründung, run inside another one with an
/// origin text (a Regel confirmed, a Rücknahme rerun), does not take the origin as its Begründung.
#[tokio::test]
async fn an_origin_text_is_no_begruendung_of_an_inner_command() {
    let i = start().await;
    let (_, t) = i.account("origin@example.com").await;
    let m = i.gmbh(&t, "Muster GmbH").await;
    let (s, r) = i
        .cmd(
            "business_partner.create",
            Some(&t),
            Some(&m),
            json!({ "roles": ["lieferant"], "name": "Muster Papier GmbH" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = i
        .cmd(
            "beispiel.bestaetigt_ausfuehren",
            Some(&t),
            Some(&m),
            json!({ "business_partner_id": r["business_partner_id"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.db.drop().await.unwrap();
}

/// REVIEW (red): the step-up is "the Account has the factor on", never a fresh code. A session
/// kept alive 85 days after its last code creates an API-Schlüssel without presenting the factor.
#[tokio::test]
async fn review_an_85_day_old_session_creates_a_key_without_a_fresh_second_factor() {
    let i = start().await;
    let (_, t) = i.account("stale@example.com").await;
    let m = i.gmbh(&t, "Stale GmbH").await;
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    for _ in 0..4 {
        i.clock.set(i.clock.now() + chrono::Duration::days(21));
        assert_eq!(i.query("account.get", Some(&t), None, json!({})).await.0, 200);
    }
    let (s, r) = i
        .cmd(
            "api_key.create",
            Some(&t),
            Some(&m),
            json!({ "name": "Skript", "approval_classes": [] }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("second_factor_required")),
        "84 days without a code, still: {s} {r}"
    );
    i.db.drop().await.unwrap();
}

/// REVIEW (red): `session.confirm_second_factor` from an address the Account already had a session
/// from (the hijacked browser, the same office) is never closed: `above_ceiling(..).1` is false for
/// a known source, and the route has no limiter class and no `vorpruefen`. 30 wrong codes in a row
/// are all answered "wrong code", none "too many".
#[tokio::test]
async fn review_confirm_second_factor_is_not_closed_from_a_known_source() {
    let i = start().await;
    let (_, t) = i.account("brute@example.com").await;
    let g = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let quelle = "192.0.2.77";
    let code = decuma_mandant::totp_code(&g, i.clock.now()).unwrap();
    let anmelden = json!({ "email": "brute@example.com", "password": PASSWORT, "code": code });
    let (s, r) = sign_in_from(&i, quelle, &anmelden).await;
    assert_eq!(s, 200, "{r}");
    let s2 = r["token"].as_str().unwrap().to_string();
    let bearer = format!("Bearer {s2}");
    let gueltig: Vec<String> = [-60i64, -30, 0, 30, 60]
        .iter()
        .map(|d| decuma_mandant::totp_code(&g, i.clock.now() + chrono::Duration::seconds(*d)).unwrap())
        .collect();
    let mut codes = (0..).map(|n| format!("{n:06}")).filter(|c| !gueltig.contains(c));
    let mut antworten = vec![];
    for _ in 0..(3 * decuma_mandant::account::CODE_FAILURES_PER_ACCOUNT) {
        let (s, _, r) = raw(
            &i,
            "/v1/commands/session.confirm_second_factor",
            &[("x-forwarded-for", quelle), ("authorization", bearer.as_str())],
            json!({ "code": codes.next().unwrap() }),
        )
        .await;
        antworten.push((s, r["code"].as_str().unwrap_or_default().to_string()));
    }
    assert!(
        antworten.iter().any(|(_, c)| c == "not_allowed"),
        "never closed: {:?}",
        &antworten[antworten.len() - 3..]
    );
    // Closed after CODE_FAILURES_PER_ACCOUNT wrong codes, whatever the source, for the hour: a
    // right code is refused too, the refusal names the wait, and the session stays.
    let zehn = decuma_mandant::account::CODE_FAILURES_PER_ACCOUNT as usize;
    assert!(antworten[..zehn].iter().all(|(s, _)| *s == 422), "{antworten:?}");
    assert!(
        antworten[zehn..]
            .iter()
            .all(|(s, c)| (*s, c.as_str()) == (403, "not_allowed")),
        "{antworten:?}"
    );
    i.clock.set(i.clock.now() + chrono::Duration::minutes(2));
    let richtig = decuma_mandant::totp_code(&g, i.clock.now()).unwrap();
    let (s, _, r) = raw(
        &i,
        "/v1/commands/session.confirm_second_factor",
        &[("authorization", bearer.as_str())],
        json!({ "code": richtig }),
    )
    .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("not_allowed")),
        "a right code in the lock: {r}"
    );
    assert!(r["next_step"].as_str().unwrap().contains("hour"), "{r}");
    let (s, _, r) = raw(
        &i,
        "/v1/queries/account.get",
        &[("authorization", bearer.as_str())],
        json!({}),
    )
    .await;
    assert_eq!(s, 200, "the lock signs nobody out: {r}");
    // The sign-in's own code step is closed the same way, from a source the Account knows too.
    let (s, r) = sign_in_from(
        &i,
        quelle,
        &json!({ "email": "brute@example.com", "password": PASSWORT, "code": richtig }),
    )
    .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("not_allowed")),
        "sign-in in the lock: {r}"
    );
    i.db.drop().await.unwrap();
}

/// Wrong 6-digit codes: none valid within ±2 steps of now.
fn review_wrong_codes(g: &str, now: chrono::DateTime<chrono::Utc>) -> impl Iterator<Item = String> {
    let gueltig: Vec<String> = [-60i64, -30, 0, 30, 60]
        .iter()
        .map(|d| decuma_mandant::totp_code(g, now + chrono::Duration::seconds(*d)).unwrap())
        .collect();
    (0..).map(|n| format!("{n:06}")).filter(move |c| !gueltig.contains(c))
}

/// REVIEW 3 (red): `account.second_factor.confirm` does not check that the factor is off. With the
/// factor on it checks a code against the live secret with no count, no lock and no limiter class,
/// so a session holder guesses there without limit.
#[tokio::test]
async fn review3_second_factor_confirm_is_an_unbounded_code_oracle() {
    let i = start().await;
    let (_, t) = i.account("orakel@example.com").await;
    let g = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let mut codes = review_wrong_codes(&g, i.clock.now());
    let mut antworten = vec![];
    for _ in 0..(3 * CODE_FAILURES_PER_ACCOUNT) {
        let (s, r) = i
            .cmd(
                "account.second_factor.confirm",
                Some(&t),
                None,
                json!({ "code": codes.next().unwrap() }),
            )
            .await;
        antworten.push((s, r["code"].as_str().unwrap_or_default().to_string()));
    }
    assert!(
        antworten.iter().any(|(s, c)| *s == 409 || c == "not_allowed"),
        "never refused as on or locked: {:?}",
        &antworten[antworten.len() - 3..]
    );
    i.db.drop().await.unwrap();
}

/// REVIEW 3 (red): during the code lock, a right code through `account.second_factor.confirm`
/// still opens the step-up of the session (it sets `second_factor_at`): the lock is bypassed.
#[tokio::test]
async fn review3_the_code_lock_is_bypassed_through_second_factor_confirm() {
    let i = start().await;
    let (_, t) = i.account("umweg@example.com").await;
    let g = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    i.clock.set(i.clock.now() + chrono::Duration::minutes(16));
    let mut codes = review_wrong_codes(&g, i.clock.now());
    for _ in 0..CODE_FAILURES_PER_ACCOUNT {
        let (s, r) = i
            .cmd(
                "session.confirm_second_factor",
                Some(&t),
                None,
                json!({ "code": codes.next().unwrap() }),
            )
            .await;
        assert_eq!(s, 422, "{r}");
    }
    let richtig = decuma_mandant::totp_code(&g, i.clock.now()).unwrap();
    let (s, r) = i
        .cmd(
            "session.confirm_second_factor",
            Some(&t),
            None,
            json!({ "code": richtig }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "locked: {r}");
    let (s, r) = i
        .cmd(
            "account.second_factor.confirm",
            Some(&t),
            None,
            json!({ "code": richtig }),
        )
        .await;
    let neu = json!({ "password": PASSWORT, "new_password": "Anderes-Passwort-0815" });
    let (s2, r2) = i.cmd("account.update_password", Some(&t), None, neu).await;
    assert_eq!(
        (s2, r2["code"].as_str()),
        (403, Some("second_factor_required")),
        "step-up opened in the lock via account.second_factor.confirm ({s} {r})"
    );
    i.db.drop().await.unwrap();
}

/// REVIEW 3 (red): the count is read before the code is checked and written after, with no lock:
/// concurrent wrong codes all get checked, so a burst exceeds `CODE_FAILURES_PER_ACCOUNT`.
#[tokio::test]
async fn review3_concurrent_wrong_codes_exceed_the_limit() {
    let i = start().await;
    let (_, t) = i.account("rennen@example.com").await;
    let g = decuma_server::zweiter_faktor_einschalten(&i.app, &t, PASSWORT)
        .await
        .unwrap();
    let codes: Vec<String> = review_wrong_codes(&g, i.clock.now()).take(40).collect();
    let antworten = futures_util::future::join_all(
        codes
            .iter()
            .map(|c| i.cmd("session.confirm_second_factor", Some(&t), None, json!({ "code": c }))),
    )
    .await;
    let geprueft = antworten.iter().filter(|(s, _)| *s == 422).count();
    assert!(
        geprueft as i64 <= CODE_FAILURES_PER_ACCOUNT,
        "{geprueft} of 40 concurrent codes checked"
    );
    i.db.drop().await.unwrap();
}
