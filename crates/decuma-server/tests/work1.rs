//! Work 1 (#125): Team and Zugriffe, Regeln, Freigaberichtlinie with conditions, webhooks,
//! the Kanal e-mail, notifications. One test per backend acceptance criterion plus the security
//! guards, against a local instance with the mail sink, a local HTTP sink and the clock set; no
//! network. Needs DECUMA_DEV_POSTGRES_URL.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use base64::Engine;
use decuma_arbeit::webhook::Netz;
use decuma_commands::outbox::Dispatcher;
use decuma_commands::{Actor, Call, Target};
use decuma_core::{Clock, MandantId, SettableClock, Uuid};
use decuma_ports::{EntscheidungFake, LesungFake};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

use crate::common::server_log;

const PASSWORT: &str = "Muster-Passwort-4711";

/// Names the tests resolve without the network.
type Namen = Arc<Mutex<std::collections::HashMap<String, std::net::IpAddr>>>;

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    clock: Arc<SettableClock>,
    fake: Arc<LesungFake>,
    /// The decision port's fake; attached only by `start_entscheidung`.
    entscheidung: Arc<EntscheidungFake>,
    push: Arc<decuma_arbeit::webpush::PushSammler>,
    namen: Namen,
    http: reqwest::Client,
    /// The second-factor secret per address, for a later sign-in (ADR 0036).
    secrets: Mutex<std::collections::HashMap<String, String>>,
}

async fn start() -> I {
    start_mit(None).await
}

/// An instance with the decision port (the fake) at the threshold 0.8.
async fn start_entscheidung() -> I {
    start_mit(Some(0.8)).await
}

async fn start_mit(schwelle: Option<f64>) -> I {
    server_log();
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").unwrap())
        .await
        .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new("2026-04-02T09:00:00Z".parse().unwrap()));
    decuma_regelwerk::laden(&pool, &decuma_regelwerk::eingebaut(), clock.now())
        .await
        .unwrap();
    let ablage_dir = std::env::temp_dir().join(format!("decuma-test-ablage-{}", Uuid::new_v4().simple()));
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", ablage_dir.display())).unwrap();
    let app = App::open(
        pool,
        clock.clone(),
        decuma_server::registry("web_push").unwrap(),
        ablage,
        true,
    )
    .unwrap();
    let (app, fake) = app.mit_lesung_fake();
    let (app, entscheidung) = match schwelle {
        Some(s) => app.mit_entscheidung_fake(s),
        None => (app, Default::default()),
    };
    let (mut app, push) = app.mit_push_fake();
    let namen: Namen = Default::default();
    let n = namen.clone();
    let netz = Netz {
        erlaubt: decuma_arbeit::webhook::netze_lesen("127.0.0.1/32").unwrap(),
        aufloesen: Arc::new(move |host, port| {
            let ip = n.lock().unwrap().get(&host).copied();
            Box::pin(async move {
                ip.map(|ip| vec![SocketAddr::new(ip, port)])
                    .ok_or("unknown".to_string())
            })
        }),
    };
    app.exec.services = Arc::new((*app.exec.services).clone().with(netz));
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
        fake,
        entscheidung,
        push,
        namen,
        http: reqwest::Client::new(),
        secrets: Default::default(),
    }
}

fn pdf(text: &str) -> Vec<u8> {
    format!("%PDF-1.4\n% {text}\n%%EOF\n").into_bytes()
}

fn codes(r: &Value) -> Vec<String> {
    r["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| w["code"].as_str().unwrap().to_string())
        .collect()
}

impl I {
    async fn post(&self, path: &str, token: &str, mandant: Option<&str>, body: Value) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}{path}", self.url))
            .bearer_auth(token)
            .json(&body);
        if let Some(m) = mandant {
            r = r.header("decuma-mandant", m);
        }
        let r = r.header("accept-language", "de").send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn cmd(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/commands/{name}"), t, Some(m), json!({ "payload": p }))
            .await
    }
    async fn ok(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (mut s, mut r) = self.cmd(t, m, name, p.clone()).await;
        // A Command with the step-up (ADR 0036): the person confirms the second factor, as in the app.
        if r["code"] == "second_factor_required" {
            decuma_server::step_up(&self.app, t, PASSWORT).await.unwrap();
            (s, r) = self.cmd(t, m, name, p).await;
        }
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    /// A Command with a Begründung.
    async fn cmd_grund(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        let body = json!({ "payload": p, "rationale": "Vereinbart mit der Gegenseite" });
        self.post(&format!("/v1/commands/{name}"), t, Some(m), body).await
    }
    async fn ok_grund(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.cmd_grund(t, m, name, p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self
            .post(&format!("/v1/queries/{name}"), t, Some(m), json!({ "payload": p }))
            .await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn anon(&self, kind: &str, name: &str, p: Value) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}/v1/{kind}/{name}", self.url))
            .json(&json!({ "payload": p }))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    fn post_an(&self, email: &str) -> Vec<decuma_ports::Nachricht> {
        let s = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        s.into_iter().filter(|n| n.an == email).collect()
    }
    async fn anmelden(&self, email: &str) -> String {
        let (s, r) = self
            .anon(
                "commands",
                "session.sign_in",
                json!({ "email": email, "password": PASSWORT, "code": self.code(email) }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        r["token"].as_str().unwrap().into()
    }
    /// The current code of the second factor, if the Account has it.
    fn code(&self, email: &str) -> Option<String> {
        let g = self.secrets.lock().unwrap().get(email).cloned()?;
        decuma_mandant::totp_code(&g, self.clock.now())
    }
    /// Switches the second factor on, as critical Commands need it.
    async fn faktor(&self, email: &str, token: &str) {
        let g = decuma_server::zweiter_faktor_einschalten(&self.app, token, PASSWORT)
            .await
            .unwrap();
        self.secrets.lock().unwrap().insert(email.into(), g);
    }
    async fn account(&self, email: &str) -> String {
        assert_eq!(
            self.anon(
                "commands",
                "account.register",
                json!({ "email": email, "password": PASSWORT })
            )
            .await
            .0,
            200
        );
        let link = self.post_an(email).last().unwrap().link.clone().unwrap();
        let token = link.split("token=").nth(1).unwrap();
        assert_eq!(
            self.anon("commands", "account.confirm_email", json!({ "token": token }))
                .await
                .0,
            200
        );
        let t = self.anmelden(email).await;
        self.faktor(email, &t).await;
        t
    }
    async fn gmbh(&self, email: &str) -> (String, String) {
        let p = json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" });
        self.mandant(email, p).await
    }
    async fn natuerlich(&self, email: &str) -> (String, String) {
        let p = json!({ "display_name": "Muster e. K.", "mandantenart": "natuerliche_person", "persons": [{ "first_name": "Erika", "last_name": "Muster" }] });
        self.mandant(email, p).await
    }
    async fn mandant(&self, email: &str, payload: Value) -> (String, String) {
        let t = self.account(email).await;
        let (s, r) = self
            .post("/v1/commands/mandant.create", &t, None, json!({ "payload": payload }))
            .await;
        assert_eq!(s, 200, "{r}");
        let m: String = r["mandant_id"].as_str().unwrap().into();
        if let Some(person) = r["persons"].get(0) {
            self.ok(
                &t,
                &m,
                "betrieb.create",
                json!({ "name": "Muster e. K.", "person_id": person, "taetigkeitsart": "gewerbebetrieb" }),
            )
            .await;
        }
        (t, m)
    }
    /// Invites `email` with `rechte` and lets the person register through the link.
    async fn mitglied(&self, t: &str, m: &str, email: &str, rechte: Value) -> (String, String) {
        let e = self
            .ok(t, m, "access.invite", json!({ "email": email, "permissions": rechte }))
            .await;
        let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
        let (s, r) = self
            .anon(
                "commands",
                "invitation.register",
                json!({ "token": token, "password": PASSWORT }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        let link = self.post_an(email).last().unwrap().link.clone().unwrap();
        let (s, b) = self
            .anon(
                "commands",
                "account.confirm_email",
                json!({ "token": link.split("token=").nth(1).unwrap() }),
            )
            .await;
        assert_eq!(s, 200, "the Zugriff comes with the confirmed address: {b}");
        (self.anmelden(email).await, r["access_id"].as_str().unwrap().into())
    }
    async fn exec_als(&self, actor: Actor, m: &str, name: &str, p: Value) -> Result<Value, decuma_commands::Error> {
        self.app
            .exec
            .execute(Call {
                actor,
                session: None,
                address: None,
                sprache: Default::default(),
                target: Target::Mandant(MandantId(m.parse().unwrap())),
                name: name.into(),
                payload: p,
                idempotency_key: None,
                begruendung: Some("Test".into()),
                origin: None,
            })
            .await
    }
    fn dispatcher(&self) -> Dispatcher {
        Dispatcher::new(
            self.app.exec.pool.clone(),
            self.clock.clone(),
            decuma_arbeit::consumers(&self.app.exec),
        )
    }
    /// Delivers until nothing is due.
    async fn zustellen(&self) {
        let d = self.dispatcher();
        for _ in 0..50 {
            if d.run_once().await.unwrap() == 0 {
                return;
            }
        }
        panic!("the outbox does not settle");
    }
    async fn beleg(&self, t: &str, m: &str, n: &str, brutto: &str) -> Value {
        self.beleg_am(t, m, n, brutto, "2026-04-01").await
    }
    async fn beleg_am(&self, t: &str, m: &str, n: &str, brutto: &str, datum: &str) -> Value {
        let bytes = pdf(n);
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
        self.fake.setzen(
            &hash,
            json!({
                "belegart": { "wert": "rechnung", "zustand": "gelesen" },
                "aussteller": { "wert": "Energie Muster AG", "zustand": "gelesen" },
                "belegdatum": { "wert": datum, "zustand": "gelesen" },
                "leistungsdatum": { "wert": datum, "zustand": "gelesen" },
                "rechnungsnummer": { "wert": n, "zustand": "gelesen" },
                "brutto": { "wert": brutto, "zustand": "gelesen" },
            }),
        );
        let d = self
            .ok(t, m, "file.store", json!({ "media_type": "application/pdf", "content": base64::engine::general_purpose::STANDARD.encode(&bytes) }))
            .await;
        self.ok(t, m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await
    }
    async fn admin(&self) -> PgConnection {
        PgConnection::connect_with(&self.db.admin).await.unwrap()
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.ablage_dir);
        self.db.drop().await.unwrap();
    }
}

fn erfassung(b: &Value, n: &str, brutto: &str) -> Value {
    json!({ "beleg_id": b["beleg_id"], "case_id": b["case_id"], "paid": "bank", "belegdaten": {
        "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnungsnummer": n, "brutto": brutto,
        "rows": [{ "category": "telefon_internet", "brutto": brutto, "steuersatz": "19" }] } })
}

// ---------- Team and Zugriffe ----------

/// An invited person accepts and works in the Mandant; a Command outside the capabilities is
/// `not_allowed` with its next step; "Nur lesen" applies on the next request and its undo restores
/// the switches; after "Zugriff entziehen" the next request is refused and the person's
/// API-Schlüssel no longer works. The invitation states are told by `invitation.get`.
#[tokio::test]
async fn a_team_member_works_within_the_capabilities_until_the_zugriff_ends() {
    let i = start().await;
    let (t, m) = i.gmbh("inhaber@example.com").await;
    let e = i
        .ok(
            &t,
            &m,
            "access.invite",
            json!({ "email": "TEAM@example.com", "permissions": { "verwalten": false } }),
        )
        .await;
    assert_eq!(e["per_mail"], true);
    assert!(i.post_an("team@example.com").last().unwrap().link.as_deref() == e["link"].as_str());
    let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
    let (_, info) = i.anon("queries", "invitation.get", json!({ "token": token })).await;
    assert_eq!(
        (info["state"].as_str(), info["email"].as_str()),
        (Some("offen"), Some("team@example.com"))
    );
    // Signed in with another address: refused with what to do.
    let fremd = i.account("fremd@example.com").await;
    let (s, r) = i
        .post(
            "/v1/commands/invitation.accept",
            &fremd,
            None,
            json!({ "payload": { "token": token } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let (s, r) = i
        .anon(
            "commands",
            "invitation.register",
            json!({ "token": token, "password": PASSWORT }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let link = i.post_an("team@example.com").last().unwrap().link.clone().unwrap();
    let (s, b) = i
        .anon(
            "commands",
            "account.confirm_email",
            json!({ "token": link.split("token=").nth(1).unwrap() }),
        )
        .await;
    assert_eq!(s, 200, "the Zugriff comes with the confirmed address: {b}");
    let (_, info) = i.anon("queries", "invitation.get", json!({ "token": token })).await;
    assert_eq!(info["state"], "angenommen");
    let z = r["access_id"].as_str().unwrap().to_string();
    let tm = i.anmelden("team@example.com").await;
    i.faktor("team@example.com", &tm).await;
    let liste = i.q(&tm, "", "mandant.list", json!({})).await;
    assert_eq!(liste["rows"][0]["mandant_id"], m);
    // Works in the Mandant within the capabilities.
    assert_eq!(i.cmd(&tm, &m, "file.store", json!({ "media_type": "application/pdf", "content": base64::engine::general_purpose::STANDARD.encode(pdf("T")) })).await.0, 200);
    let r = i.ok(&tm, &m, "mandant.export", json!({})).await;
    assert_eq!(
        r["payroll_included"], false,
        "without Sieht Lohn the export holds no payroll"
    );
    let (s, r) = i.cmd(&tm, &m, "master_data.set", json!({ "display_name": "X" })).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    assert!(
        r["detail"].as_str().unwrap().contains("Verwalten") && r["next_step"] == "Bitte den Inhaber um das Recht.",
        "{r}"
    );
    // A key needs Verwalten to create; losing Verwalten keeps the key with the remaining rights.
    let skript = json!({ "name": "Skript", "approval_classes": ["ledger_write"] });
    let (s, r) = i.cmd(&tm, &m, "api_key.create", skript.clone()).await;
    assert_eq!(
        (s, r["code"].as_str(), r["next_step"].as_str()),
        (
            403,
            Some("not_allowed"),
            Some("Bitte den Inhaber um das Recht „Verwalten“.")
        ),
        "{r}"
    );
    let verwalten = |an: bool| json!({ "access_id": z, "permissions": { "verwalten": an } });
    i.ok(&t, &m, "access.set_permissions", verwalten(true)).await;
    let key = i.ok(&tm, &m, "api_key.create", skript).await;
    let key = key["token"].as_str().unwrap().to_string();
    i.ok(&t, &m, "access.set_permissions", verwalten(false)).await;
    // Nur lesen: the next request (also of the member's key) is refused; undo restores.
    i.ok(
        &t,
        &m,
        "access.set_read_only",
        json!({ "access_id": z, "nur_lesen": true }),
    )
    .await;
    let ablegen = json!({ "media_type": "application/pdf", "content": base64::engine::general_purpose::STANDARD.encode(pdf("U")) });
    assert_eq!(i.cmd(&tm, &m, "file.store", ablegen.clone()).await.0, 403);
    assert_eq!(i.cmd(&key, &m, "file.store", ablegen.clone()).await.0, 403);
    let zr = i
        .ok(
            &t,
            &m,
            "access.set_read_only",
            json!({ "access_id": z, "nur_lesen": false }),
        )
        .await;
    assert_eq!(zr["nur_lesen"], false);
    assert_eq!(i.cmd(&tm, &m, "file.store", ablegen.clone()).await.0, 200);
    assert_eq!(
        i.cmd(&key, &m, "file.store", ablegen.clone()).await.0,
        200,
        "the key outlives Verwalten"
    );
    // Revoked: the next request answers like a Mandant that does not exist; the key is dead.
    let r = i.ok(&t, &m, "access.revoke", json!({ "access_id": z })).await;
    assert_eq!(r["schluessel_widerrufen"], 1);
    let (s1, r1) = i.cmd(&tm, &m, "file.store", ablegen.clone()).await;
    let (s2, r2) = i
        .cmd(&tm, &Uuid::new_v4().to_string(), "file.store", ablegen.clone())
        .await;
    assert_eq!((s1, r1["code"].clone()), (s2, r2["code"].clone()));
    assert_eq!(i.cmd(&key, &m, "file.store", ablegen).await.0, 401);
    assert!(
        i.q(&tm, "", "mandant.list", json!({})).await["rows"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let team = i.q(&t, &m, "team.list", json!({})).await;
    assert!(
        team["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["state"] == "widerrufen" && z["email"] == "team@example.com")
    );
    i.ende().await;
}

/// The deletion of an Account waits for the Mandanten it only has a Zugriff to before it deletes anything:
/// in vain, it leaves every Beleg of its own ones.
#[tokio::test]
async fn an_account_deletion_that_waits_for_a_foreign_mandant_leaves_every_beleg() {
    let mut i = start().await;
    let (t, foreign) = i.gmbh("fremd@example.com").await;
    let (tm, _) = i
        .mitglied(&t, &foreign, "eigene@example.com", json!({ "verwalten": true }))
        .await;
    i.faktor("eigene@example.com", &tm).await;
    i.beleg(&t, &foreign, "F-1", "119.00").await;
    let wait = std::time::Duration::from_millis(1500);
    i.app.exec.services = Arc::new(
        (*i.app.exec.services)
            .clone()
            .with(decuma_commands::turn::TurnWait(wait)),
    );
    i.url = crate::common::serve(&i.app).await;
    let mut db = i.admin().await;
    sqlx::query("update account set email_bestaetigt_am = now() where email_bestaetigt_am is null")
        .execute(&mut db)
        .await
        .unwrap();
    // At least one of its own comes before the foreign one, by id.
    let mut own: Vec<String> = vec![];
    while own.len() < 2 || (own.len() < 8 && !own.iter().any(|o| *o < foreign)) {
        let p = json!({ "payload": { "display_name": "Eigene GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" } });
        let (s, r) = i.post("/v1/commands/mandant.create", &tm, None, p).await;
        assert_eq!(s, 200, "{r}");
        let m = r["mandant_id"].as_str().unwrap().to_string();
        i.beleg(&tm, &m, &format!("E-{}", own.len()), "119.00").await;
        own.push(m);
    }
    let all: Vec<&String> = own.iter().chain([&foreign]).collect();
    let belege = || -> Vec<usize> {
        let of = |m: &&String| std::fs::read_dir(i.ablage_dir.join(m)).map_or(0, |d| d.count());
        all.iter().map(of).collect()
    };
    let before = belege();
    assert!(before.iter().all(|n| *n > 0), "{before:?}");
    let mut other = PgConnection::connect_with(&i.db.app).await.unwrap();
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(format!("mandant:{foreign}"))
        .execute(&mut other)
        .await
        .unwrap();
    let delete = || {
        let p = json!({ "payload": { "password": PASSWORT } });
        i.post("/v1/commands/account.delete", &tm, None, p)
    };
    let (s, r) = delete().await;
    println!("R5-1 {s} {}; Belege {before:?} then {:?}", r["code"], belege());
    assert_eq!((s, r["code"].as_str()), (503, Some("busy")), "{r}");
    assert_eq!(belege(), before);
    other.close().await.unwrap();
    let (s, r) = delete().await;
    assert_eq!(s, 200, "{r}");
    let after = belege();
    assert!(after[..own.len()].iter().all(|n| *n == 0), "{after:?}");
    assert_eq!(after.last(), before.last());
    i.ende().await;
}

/// A team member who deletes their own Account deletes no Mandant they only have a Zugriff to:
/// the Zugriff ends as by "Zugriff entziehen" (their API-Schlüssel revoked, logged in the
/// Mandant's chain) and the Inhaber's Mandant stays whole.
#[tokio::test]
async fn a_team_members_account_delete_leaves_the_inhabers_mandant() {
    let i = start().await;
    let (t, m) = i.gmbh("inhaber@example.com").await;
    let (tm, z) = i
        .mitglied(&t, &m, "team@example.com", json!({ "verwalten": true }))
        .await;
    i.faktor("team@example.com", &tm).await;
    let key = i
        .ok(
            &tm,
            &m,
            "api_key.create",
            json!({ "name": "Skript", "approval_classes": [] }),
        )
        .await;
    let key = key["token"].as_str().unwrap().to_string();
    i.ok(
        &t,
        &m,
        "access.set_read_only",
        json!({ "access_id": z, "nur_lesen": true }),
    )
    .await;
    let (s, r) = i
        .post(
            "/v1/commands/account.delete",
            &tm,
            None,
            json!({ "payload": { "password": PASSWORT } }),
        )
        .await;
    assert_eq!((s, &r["mandanten"]), (200, &json!([])), "{r}");
    assert_eq!(
        i.q(&t, &m, "mandant.get", json!({})).await["display_name"],
        "Muster GmbH"
    );
    let team = i.q(&t, &m, "team.list", json!({})).await;
    assert!(
        team["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["state"] == "widerrufen" && z["email"] == "team@example.com"),
        "{team}"
    );
    assert_eq!(i.cmd(&key, &m, "file.store", json!({})).await.0, 401);
    assert_eq!(i.q(&t, &m, "history.check", json!({})).await["fault"], Value::Null);
    i.ende().await;
}

/// The link of an invitation is shown to the inviter as well, so registering through it does not
/// confirm the address: the Account gets its own confirmation link by mail.
#[tokio::test]
async fn invitation_register_leaves_the_address_unconfirmed() {
    let i = start().await;
    let (t, m) = i.gmbh("inhaber@example.com").await;
    let e = i
        .ok(
            &t,
            &m,
            "access.invite",
            json!({ "email": "neu@example.com", "permissions": {} }),
        )
        .await;
    let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
    let (s, r) = i
        .anon(
            "commands",
            "invitation.register",
            json!({ "token": token, "password": PASSWORT }),
        )
        .await;
    assert_eq!((s, r["email_bestaetigt"].as_bool()), (200, Some(false)), "{r}");
    let (s, _) = i
        .anon(
            "commands",
            "session.sign_in",
            json!({ "email": "neu@example.com", "password": PASSWORT }),
        )
        .await;
    assert_eq!(s, 401, "no sign-in before the address is confirmed");
    let link = i.post_an("neu@example.com").last().unwrap().link.clone().unwrap();
    let token = link.split("token=").nth(1).unwrap();
    assert_eq!(
        i.anon("commands", "account.confirm_email", json!({ "token": token }))
            .await
            .0,
        200
    );
    let tm = i.anmelden("neu@example.com").await;
    assert_eq!(i.q(&tm, "", "account.get", json!({})).await["email_bestaetigt"], true);
    i.ende().await;
}

/// Over generated policies and Zugriffe: no API-Schlüssel, Regel or Agent gives a Freigabe;
/// a team member gives one only with the capability; without it `needs_human`, and "Freigabe
/// anfragen" notifies the Inhaber once.
#[tokio::test]
async fn only_a_human_of_the_mandant_gives_a_freigabe() {
    let i = start().await;
    let (t, m) = i.gmbh("frei@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let entry = |name: &str| i.app.exec.registry.get(name).unwrap();
    let freigeben = entry("filing.release");
    assert!(freigeben.human_inhaber_only);
    let freigabe = Uuid::new_v4();
    let (tm, z) = i
        .mitglied(&t, &m, "ohne@example.com", json!({ "verwalten": false }))
        .await;
    let payload = json!({ "meldung": "ustva-2026-03", "hash": "00", "werte": {}, "checked": true });
    // Every policy the data can hold: the cells of every Actor kind "darf allein".
    for spalte in ["regel", "agent", "api_schluessel", "teammitglied"] {
        for klasse in ["ledger_write", "money", "external_communication"] {
            i.ok(
                &t,
                &m,
                "approval_policy.set_cell",
                json!({ "approval_class": klasse, "column": spalte, "entscheidung": "darf_allein" }),
            )
            .await;
        }
    }
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "approval_policy.set_cell",
            json!({ "approval_class": "filing", "column": "regel", "entscheidung": "darf_allein" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (422, Some("validation")),
        "the row Übermittlung is fixed"
    );
    let key = i.ok(&t, &m, "api_key.create", json!({ "name": "Alles", "approval_classes": ["ledger_write", "filing", "money", "external_communication"] })).await;
    let key_id: Uuid = key["id"].as_str().unwrap().parse().unwrap();
    for actor in [
        Actor::ApiSchluessel { id: key_id },
        Actor::Regel { id: freigabe },
        Actor::Agent {
            id: freigabe,
            on_behalf_of: None,
            without_payroll: false,
        },
    ] {
        let e = i
            .exec_als(actor.clone(), &m, "filing.release", payload.clone())
            .await
            .unwrap_err();
        assert_eq!(e.code, decuma_commands::Code::NeedsHuman, "{actor:?}");
    }
    // D-260: the Freigabe is data. A row "freigabe" (written by no Command) widens it for the Agent.
    let mut db = i.admin().await;
    sqlx::query("update freigaberichtlinie set entscheidung = 'freigabe' where mandant_id = $1 and actor_kind = 'agent' and freigabeklasse = 'filing'")
        .bind(Uuid::parse_str(&m).unwrap())
        .execute(&mut db)
        .await
        .unwrap();
    let e = i
        .exec_als(
            Actor::Agent {
                id: freigabe,
                on_behalf_of: None,
                without_payroll: false,
            },
            &m,
            "filing.release",
            payload.clone(),
        )
        .await
        .unwrap_err();
    assert_ne!(
        e.code,
        decuma_commands::Code::NeedsHuman,
        "the row widens the mark: {e:?}"
    );
    let e = i
        .exec_als(Actor::Regel { id: freigabe }, &m, "filing.release", payload.clone())
        .await
        .unwrap_err();
    assert_eq!(
        e.code,
        decuma_commands::Code::NeedsHuman,
        "only for the Actor kind of the row"
    );
    // A team member without the capability: needs_human with "Freigabe anfragen".
    let (s, r) = i.cmd(&tm, &m, "filing.release", payload.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    assert!(r["next_step"].as_str().unwrap().starts_with("Freigabe anfragen"), "{r}");
    for _ in 0..2 {
        i.ok(&tm, &m, "release.request", json!({ "meldung": "ustva-2026-03" }))
            .await;
    }
    let (s, _) = i
        .cmd(&tm, &m, "release.request", json!({ "meldung": "ustva-2031-13" }))
        .await;
    assert_eq!(s, 404, "a Meldung that does not exist");
    i.zustellen().await;
    let n = i
        .q(
            &t,
            &m,
            "notification.list",
            json!({ "filter": { "occasion": ["freigabe_angefragt"] } }),
        )
        .await;
    assert_eq!(n["total"], 1, "once per Meldung and person: {n}");
    // With the capability the member passes the mark (and reaches the handler).
    let r = i
        .ok(
            &t,
            &m,
            "access.set_permissions",
            json!({ "access_id": z, "permissions": { "release": true } }),
        )
        .await;
    assert_eq!(codes(&r), ["release_permission_granted"]);
    let (_, r) = i.cmd(&tm, &m, "filing.release", payload.clone()).await;
    assert!(
        !["needs_human", "not_allowed"].contains(&r["code"].as_str().unwrap_or("")),
        "{r}"
    );
    // A key the member creates never carries filing.
    let (s, _) = i
        .cmd(
            &tm,
            &m,
            "api_key.create",
            json!({ "name": "F", "approval_classes": ["filing"] }),
        )
        .await;
    assert_eq!(s, 403);
    i.ende().await;
}

// ---------- Regeln ----------

/// A Mandant whose turn another Command holds for longer than a Command waits: the Event comes again
/// until it is free, however often, and the Beleg is booked then. Nothing counts as an attempt of the
/// Regel, as a question answered or as a failed delivery.
#[tokio::test]
async fn slow_a_busy_mandant_loses_no_event() {
    let mut i = start().await;
    i.app.exec.services = Arc::new(
        (*i.app.exec.services)
            .clone()
            .with(decuma_commands::turn::TurnWait(std::time::Duration::from_millis(150))),
    );
    let (t, m) = i.gmbh("belegt@example.com").await;
    let b1 = i.beleg(&t, &m, "E-1", "119.00").await;
    i.ok(&t, &m, "buchung.record", erfassung(&b1, "E-1", "119.00")).await;
    i.zustellen().await;
    let e = i
        .q(&t, &m, "rule.draft_from_case", json!({ "case_id": b1["case_id"] }))
        .await;
    let r = i.ok(&t, &m, "rule.create", json!({ "rule": e["rule"] })).await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": r["rule_id"] })).await;
    i.zustellen().await;
    // A webhook that fails its last tries while the Mandant is busy: paused as soon as it is free.
    let (port, first, _) = sink(500).await;
    i.namen
        .lock()
        .unwrap()
        .insert("sink.test".into(), "127.0.0.1".parse().unwrap());
    let p = json!({ "url": format!("http://sink.test:{port}/h"), "events": ["case.ready"] });
    i.ok(&t, &m, "webhook.create", p).await;
    // A second one, whichever comes first: neither keeps the other from its tries.
    let (port, second, _) = sink(500).await;
    let p = json!({ "url": format!("http://sink.test:{port}/h"), "events": ["case.ready"] });
    i.ok(&t, &m, "webhook.create", p).await;
    let mut db = i.admin().await;
    sqlx::query("update webhook set fehlschlaege_in_folge = 2")
        .execute(&mut db)
        .await
        .unwrap();
    let b2 = i.beleg(&t, &m, "E-2", "121.00").await;
    let mut other = PgConnection::connect_with(&i.db.app).await.unwrap();
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(format!("mandant:{m}"))
        .execute(&mut other)
        .await
        .unwrap();
    for n in 1..=8 {
        i.zustellen().await;
        let tries = (first.lock().unwrap().len(), second.lock().unwrap().len());
        println!("R3-b tries while busy: {tries:?}");
        assert_eq!(tries, (n.min(5), n.min(5)), "one webhook waits for the other's pause");
        i.clock
            .set(decuma_core::Clock::now(&*i.clock) + chrono::Duration::hours(2));
    }
    let e = i
        .exec_als(
            Actor::System { name: "test".into() },
            &m,
            "notification.check_fristen",
            json!({}),
        )
        .await
        .unwrap_err();
    other.close().await.unwrap();
    i.zustellen().await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b2["case_id"] })).await;
    println!("R2-1 state {} by {}", v["state"], v["posted_by"]["kind"]);
    let (attempts, dead): (i64, i64) = sqlx::query_as(
        "select (select count(*) from command_attempt where code <> 'needs_human'), (select count(*) from dead_letter)",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(
        (v["state"].as_str(), v["posted_by"]["kind"].as_str(), attempts, dead),
        (Some("gebucht"), Some("regel"), 0, 0),
        "{v}"
    );
    let active: Vec<bool> = sqlx::query_scalar("select aktiv from webhook order by aktiv")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert_eq!(active, [false, false], "a webhook was not paused");
    // Its pause was lost (a dead letter): the next failing call is enough.
    sqlx::query("update webhook set aktiv = true, fehlschlaege_in_folge = 3")
        .execute(&mut db)
        .await
        .unwrap();
    i.beleg(&t, &m, "E-3", "122.00").await;
    i.zustellen().await;
    let n: i64 = sqlx::query_scalar("select count(*) from webhook where aktiv")
        .fetch_one(&mut db)
        .await
        .unwrap();
    println!("R4-4 still active: {n}");
    assert_eq!(n, 0, "the pause waits for a final failure");
    // The answer says so: nothing was done, try again (a sender of a webhook or a program does).
    let p = decuma_api::problem(&e, Default::default(), false);
    assert_eq!((e.code.as_str(), p.status().as_u16()), ("busy", 503), "{e}");
    assert!(p.headers().contains_key("retry-after"));
    i.ende().await;
}

/// A Kontierungsregel from "Immer so behandeln" books a second identical Beleg as Actor Regel
/// with its id as Begründung; its Verlauf lists exactly what the Command-Log holds; one Buchung
/// of it is corrected by the normal Storno; a Regel read through the API is one sentence and JSON;
/// a paused Regel issues nothing; the Freigaberichtlinie condition lets it book below the
/// amount and ask above it.
#[tokio::test]
async fn slow_a_kontierungsregel_books_the_next_beleg_and_lists_what_it_did() {
    let i = start().await;
    let (t, m) = i.gmbh("regel@example.com").await;
    let b1 = i.beleg(&t, &m, "E-1", "119.00").await;
    i.ok(&t, &m, "buchung.record", erfassung(&b1, "E-1", "119.00")).await;
    i.zustellen().await;
    let e = i
        .q(&t, &m, "rule.draft_from_case", json!({ "case_id": b1["case_id"] }))
        .await;
    assert!(e["satz"].as_str().unwrap().contains("Energie Muster AG"), "{e}");
    let r = i.ok(&t, &m, "rule.create", json!({ "rule": e["rule"] })).await;
    let id = r["rule_id"].as_str().unwrap().to_string();
    assert_eq!(
        i.q(&t, &m, "rule.get", json!({ "rule_id": id })).await["satz"],
        r["satz"]
    );
    let a = i.ok(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    assert_eq!(codes(&a), ["rule_untested"]);
    // Test run: one case (the first Beleg), nothing changes.
    let mut db = i.admin().await;
    let vorher: i64 = sqlx::query_scalar("select (select count(*) from buchung) + (select count(*) from command_log)")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let tl = i.q(&t, &m, "rule.test", json!({ "rule": e["rule"] })).await;
    assert_eq!((tl["events"].as_u64(), tl["hits"].as_u64()), (Some(1), Some(1)), "{tl}");
    assert_eq!(
        tl["faelle"][0]["action"]["payload"]["belegdaten"]["rechnungsnummer"],
        "E-1"
    );
    let nachher: i64 = sqlx::query_scalar("select (select count(*) from buchung) + (select count(*) from command_log)")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(vorher, nachher, "a test run changes nothing");
    let a = i
        .ok(
            &t,
            &m,
            "rule.activate",
            json!({ "rule_id": id, "pruefsumme": tl["pruefsumme"] }),
        )
        .await;
    assert!(codes(&a).is_empty(), "{a}");
    // The second identical Beleg is booked by the Regel.
    let b2 = i.beleg(&t, &m, "E-2", "121.00").await;
    i.zustellen().await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b2["case_id"] })).await;
    assert_eq!(
        (v["state"].as_str(), v["posted_by"]["kind"].as_str()),
        (Some("gebucht"), Some("regel")),
        "{v}"
    );
    assert_eq!(v["posted_by"]["id"], id);
    let log: Vec<(Value, Option<String>)> = sqlx::query_as(
        "select actor, begruendung from command_log where command = 'buchung.record' and actor->>'kind' = 'regel'",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(log.len(), 1);
    assert!(
        log[0].1.as_deref().unwrap().starts_with(&format!("Regel {id}")),
        "{log:?}"
    );
    let verlauf = i.q(&t, &m, "rule.history", json!({ "rule_id": id })).await;
    let ok: Vec<_> = verlauf
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["result"] == "ok")
        .collect();
    assert_eq!(ok.len(), log.len(), "{verlauf}");
    let buchung = ok[0]["objekt"]["buchung_id"].clone();
    // Redelivery issues nothing twice.
    let ev: (i64, Uuid, String, Value, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        "select seq, id, type, payload, at from event where type = 'case.ready' order by seq desc limit 1",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    let event = decuma_commands::outbox::Event {
        target: Target::Mandant(MandantId(m.parse().unwrap())),
        seq: ev.0,
        id: ev.1,
        event_type: ev.2,
        payload: ev.3,
        at: ev.4,
    };
    let engine = decuma_arbeit::regel::Engine {
        exec: i.app.exec.clone(),
    };
    decuma_commands::outbox::Consumer::deliver(&engine, &event)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where actor->>'kind' = 'regel'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1);
    // One Buchung of the list is corrected by the normal Storno; the Vorgang returns.
    let s = i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": buchung })).await;
    assert!(s["storno_id"].is_string());
    // Paused: the trigger fires, nothing is issued.
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": id })).await;
    i.beleg(&t, &m, "E-3", "118.00").await;
    i.zustellen().await;
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where actor->>'kind' = 'regel'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1, "a paused Regel issues nothing");
    // Condition "Buchung up to an amount": below it the Regel books, above it it asks.
    i.ok(&t, &m, "approval_policy.set_cell", json!({ "approval_class": "ledger_write", "column": "regel", "entscheidung": "darf_allein", "until_amount": "120.00" })).await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    let klein = i.beleg(&t, &m, "E-4", "100.00").await;
    let gross = i.beleg(&t, &m, "E-5", "150.00").await;
    i.zustellen().await;
    let zustand = |v: &Value| v["state"].as_str().unwrap().to_string();
    assert_eq!(
        zustand(&i.q(&t, &m, "case.get", json!({ "case_id": klein["case_id"] })).await),
        "gebucht"
    );
    assert_ne!(
        zustand(&i.q(&t, &m, "case.get", json!({ "case_id": gross["case_id"] })).await),
        "gebucht"
    );
    let offen = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    assert_eq!(offen["total"], 1, "{offen}");
    let ang = i
        .ok(
            &t,
            &m,
            "confirmation.accept",
            json!({ "bestaetigung_id": offen["rows"][0]["bestaetigung_id"] }),
        )
        .await;
    assert!(ang["result"]["buchung_id"].is_string(), "{ang}");
    assert_eq!(
        zustand(&i.q(&t, &m, "case.get", json!({ "case_id": gross["case_id"] })).await),
        "gebucht"
    );
    i.ende().await;
}

/// Only the Rücknahme of a Regel and the Rücknahme of an Umstieg reverse several Buchungen at once
/// (Sammelkorrektur, its own row of the Freigaberichtlinie), and no Regel can issue them.
#[test]
fn one_command_reverses_several_buchungen_and_no_regel_issues_it() {
    let reg = decuma_server::registry("").unwrap();
    let mut g = schemars::SchemaGenerator::default();
    let viele: Vec<&str> = reg
        .iter()
        .filter(|e| {
            let s = serde_json::to_string(&(e.payload_schema)(&mut g)).unwrap();
            s.contains("buchung_ids") || e.freigabeklasse == Some(decuma_commands::Freigabeklasse::Sammelkorrektur)
        })
        .map(|e| e.name)
        .collect();
    assert_eq!(viele, ["migration.roll_back", "rule.roll_back"]);
    for c in viele {
        let r: decuma_arbeit::regel::RegelDaten =
            serde_json::from_value(json!({ "name": "x", "kind": "automatisierung",
            "trigger": "rule.paused", "action": { "command": c, "payload": {} } }))
            .unwrap();
        assert!(matches!(r.pruefen(&reg), Err(e) if e.code == decuma_commands::Code::Validation));
    }
}

/// A Regel whose action triggers itself stops at the depth limit and is paused; switching it on
/// again is `conflict`. A Command the Freigaberichtlinie refuses is `needs_human`, changes
/// nothing and leaves one pending confirmation a person accepts.
#[tokio::test]
async fn slow_a_loop_pauses_the_regel_and_a_refused_command_waits_for_a_person() {
    let i = start().await;
    let (t, m) = i.gmbh("schleife@example.com").await;
    let sink = sink(200).await;
    i.namen
        .lock()
        .unwrap()
        .insert("sink.test".into(), "127.0.0.1".parse().unwrap());
    let w = i
        .ok(
            &t,
            &m,
            "webhook.create",
            json!({ "url": format!("http://sink.test:{}/h", sink.0), "events": ["rule.paused"] }),
        )
        .await;
    let regel = |name: &str| {
        json!({ "rule": { "name": name, "kind": "webhook_aktion", "trigger": "webhook.message",
        "action": { "command": "webhook.send", "payload": { "webhook_id": w["webhook_id"], "data": { "von": "{{webhook_id}}" } } } } })
    };
    let (s, r) = i.cmd(&t, &m, "rule.create", json!({ "rule": { "name": "x", "kind": "automatisierung", "trigger": "gibt.es_nicht", "action": { "command": "webhook.send", "payload": {} } } })).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")));
    assert!(r["detail"].as_str().unwrap().contains("gibt.es_nicht"));
    // Default policy: a Regel asks before external communication.
    let r = i.ok(&t, &m, "rule.create", regel("Weiter")).await;
    let id = r["rule_id"].as_str().unwrap().to_string();
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    i.ok(
        &t,
        &m,
        "webhook.send",
        json!({ "webhook_id": w["webhook_id"], "data": {} }),
    )
    .await;
    i.zustellen().await;
    let offen = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    assert_eq!(offen["total"], 1, "{offen}");
    let mut db = i.admin().await;
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where actor->>'kind' = 'regel'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 0, "needs_human changes nothing");
    i.ok(
        &t,
        &m,
        "confirmation.accept",
        json!({ "bestaetigung_id": offen["rows"][0]["bestaetigung_id"] }),
    )
    .await;
    // Allowed alone, the Regel feeds itself until the depth limit.
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        json!({ "approval_class": "external_communication", "column": "regel", "entscheidung": "darf_allein" }),
    )
    .await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    i.ok(
        &t,
        &m,
        "webhook.send",
        json!({ "webhook_id": w["webhook_id"], "data": {} }),
    )
    .await;
    i.zustellen().await;
    let r = i.q(&t, &m, "rule.get", json!({ "rule_id": id })).await;
    assert_eq!(
        (r["active"].as_bool(), r["paused_reason"].as_str()),
        (Some(false), Some("schleife")),
        "{r}"
    );
    let (s, r) = i.cmd(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    assert_eq!(
        (s, r["code"].as_str(), r["next_step"].as_str()),
        (409, Some("conflict"), Some("Regel bearbeiten"))
    );
    i.ende().await;
}

// ---------- decision port: Kategorie of a read Beleg (ADR 0045, #39) ----------

fn antwort(wahl: &[(&str, f64)]) -> decuma_ports::Antwort {
    decuma_ports::Antwort {
        wahrscheinlichkeiten: wahl.iter().map(|(k, p)| (k.to_string(), *p)).collect(),
        verbrauch: Some(decuma_ports::Verbrauch {
            einheiten: 321,
            kosten: Some("0.0007".parse().unwrap()),
            modell: Some("beispiel-1".into()),
        }),
        gruende: vec![],
    }
}

impl I {
    /// A Beleg read with one line (19 percent) and no Kategorie, as a reading provider answers.
    async fn beleg_ohne_kategorie(&self, t: &str, m: &str, n: &str) -> Value {
        let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
        let zeilen =
            json!([{ "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") }]);
        self.beleg_zeilen(t, m, n, "119.00", zeilen).await
    }
    /// A Beleg read with these lines (none with a Kategorie).
    async fn beleg_zeilen(&self, t: &str, m: &str, n: &str, brutto: &str, zeilen: Value) -> Value {
        let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
        let felder = json!({
            "belegart": f("rechnung"), "aussteller": f("Energie Muster AG"), "belegdatum": f("2026-04-01"),
            "leistungsdatum": f("2026-04-01"), "rechnungsnummer": f(n), "brutto": f(brutto),
            "leistung": f("Bürobedarf und Papier"),
            "zeilen": zeilen,
        });
        self.beleg_gelesen(t, m, n, felder).await
    }
    /// A Beleg the reading port answers with these fields.
    async fn beleg_gelesen(&self, t: &str, m: &str, n: &str, felder: Value) -> Value {
        let bytes = pdf(n);
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
        self.fake.setzen(&hash, felder);
        let d = self
            .ok(t, m, "file.store", json!({ "media_type": "application/pdf", "content": base64::engine::general_purpose::STANDARD.encode(&bytes) }))
            .await;
        let b = self.ok(t, m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
        self.zustellen().await;
        b
    }
    async fn vorgang(&self, t: &str, m: &str, b: &Value) -> Value {
        self.q(t, m, "case.get", json!({ "case_id": b["case_id"] })).await
    }
    /// Answers the open question whether a line of the case is an asset: its proposal comes.
    async fn no_asset(&self, t: &str, m: &str, b: &Value, answer: &str) {
        let v = self.vorgang(t, m, b).await;
        assert!(v["proposal"].is_null() && v["state"] == "rueckfrage", "{v}");
        let q = v["questions"].as_array().unwrap().iter();
        let mut q = q.filter(|q| q["state"] == "offen" && q["kind"] == "asset_or_consumption");
        let q = q.next().unwrap_or_else(|| panic!("no question about an asset: {v}"));
        let a = json!({ "question_id": q["question_id"], "answer": answer });
        let a = self.ok(t, m, "question.answer", a).await;
        assert!(a["state"] == "vorgeschlagen" && a["buchung_id"].is_null(), "{a}");
    }
    /// A Beleg read with these fields and this reading outcome beside them.
    async fn beleg_mit(&self, t: &str, m: &str, n: &str, felder: Value, outcome: Value) -> Value {
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(pdf(n)));
        self.fake.outcome(&hash, serde_json::from_value(outcome).unwrap());
        self.beleg_gelesen(t, m, n, felder).await
    }
    /// The value of a Kennzahl of a Voranmeldung as reported, as text (None when it has no entry).
    async fn kz(&self, t: &str, m: &str, meldung: &str, k: &str) -> Option<String> {
        let l = self.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
        let w = l["kennzahlen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["schluessel"] == k)?
            .clone();
        let d: rust_decimal::Decimal = w["gemeldet"].as_str()?.parse().ok()?;
        (!d.is_zero()).then(|| d.normalize().to_string())
    }
}

/// Belegdaten of an invoice of an issuer with an Irish USt-IdNr. (synthetic) showing German tax on
/// one line, a licence with no period (asked whether an asset); `kategorie` as the reader put it on
/// the line, `wo` the field the number was read into.
fn irische_rechnung(n: &str, netto: &str, steuer: &str, kategorie: Option<&str>, wo: &str) -> Value {
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let netto_b: rust_decimal::Decimal = netto.parse().unwrap();
    let steuer_b: rust_decimal::Decimal = steuer.parse().unwrap();
    let brutto = (netto_b + steuer_b).to_string();
    let mut z = json!({ "netto": f(netto), "steuersatz": f("19"), "steuer": f(steuer), "brutto": f(&brutto) });
    if let Some(k) = kategorie {
        z["kategorie"] = f(k);
    }
    let mut v = json!({ "belegart": f("rechnung"), "aussteller": f("Beispiel Software Ltd."),
        "belegdatum": f("2026-03-31"), "leistungsdatum": f("2026-03-31"), "rechnungsnummer": f(n),
        "brutto": f(&brutto), "leistung": f("Software licence"), "zeilen": [z] });
    v[wo] = f("IE1234567AB"); // leakguard: allow
    v
}

fn flags(codes: &[&str]) -> Value {
    json!({ "outcome": "flagged", "flags": codes.iter().map(|c| json!({ "code": c })).collect::<Vec<_>>() })
}

/// With the decision port a read Beleg without a Kategorie gets a Vorschlag (with its reason) when
/// the answer is confident, else a Rückfrage with the closed set, also for an answer outside the
/// set; the set holds only expense Kategorien the Mandant can book as read; usage is an Event;
/// nothing is booked; a Regel that matches decides and the port is not asked.
#[tokio::test]
async fn the_decision_port_proposes_a_kategorie_asks_when_unsure_and_never_beats_a_regel() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("entscheidung@example.com").await;
    // Confident: a Vorschlag with its reason; the capture it holds books as it is.
    let mut a = antwort(&[("buerobedarf", 0.93), ("telefon_internet", 0.04)]);
    a.gruende = vec!["text".into()];
    i.entscheidung.danach(a);
    let b1 = i.beleg_ohne_kategorie(&t, &m, "K-1").await;
    let v = i.vorgang(&t, &m, &b1).await;
    assert_eq!(v["state"], "vorgeschlagen", "{v}");
    assert_eq!(v["proposal"]["reason"], "vorgeschlagen anhand von Text der Leistung");
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"],
        "buerobedarf"
    );
    assert!(v["buchungen"].as_array().unwrap().is_empty(), "never a booking: {v}");
    let gefragt = i.entscheidung.gefragt();
    assert_eq!(gefragt.len(), 1);
    let optionen = &gefragt[0].optionen;
    assert!(optionen.iter().any(|o| o == "buerobedarf"), "{optionen:?}");
    for nie in ["erloes_inland_19", "bewirtung", "software_eu", "einfuhrumsatzsteuer"] {
        assert!(!optionen.iter().any(|o| o == nie), "{nie} is not in the closed set");
    }
    assert_eq!(gefragt[0].kontext["aussteller"], "Energie Muster AG");
    assert_eq!(gefragt[0].kontext["text"], "Bürobedarf und Papier");
    assert_eq!(gefragt[0].kontext["betrag"], "119.00");
    assert_eq!(gefragt[0].kontext["datum"], "2026-04-01");
    let mut db = i.admin().await;
    let verbrauch: Vec<Value> = sqlx::query_scalar("select payload from event where type = 'decision.usage'")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert_eq!(
        verbrauch,
        [json!({ "beleg_id": b1["beleg_id"], "einheiten": 321, "kosten": "0.0007", "modell": "beispiel-1" })]
    );
    let gebucht = i.ok(&t, &m, "buchung.record", v["proposal"]["erfassung"].clone()).await;
    assert!(gebucht["buchung_id"].is_string(), "{gebucht}");
    // Unsure: one Rückfrage with the closed set; the person's tap becomes the Vorschlag.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let b2 = i.beleg_ohne_kategorie(&t, &m, "K-2").await;
    let v = i.vorgang(&t, &m, &b2).await;
    assert_eq!(
        (v["state"].as_str(), v["proposal"].is_null()),
        (Some("rueckfrage"), true),
        "{v}"
    );
    let r = &v["questions"][0];
    assert_eq!(r["kind"], "kategorie_waehlen");
    let codes_r: Vec<&str> = r["antworten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes_r, i.entscheidung.gefragt()[1].optionen);
    assert!(
        r["antworten"][0]["text"].as_str().unwrap().len() > 10,
        "a sentence, not a key: {r}"
    );
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": r["question_id"], "answer": "telefon_internet" }),
        )
        .await;
    assert_eq!(
        (a["state"].as_str(), a["buchung_id"].is_null()),
        (Some("vorgeschlagen"), true),
        "{a}"
    );
    let v = i.vorgang(&t, &m, &b2).await;
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"],
        "telefon_internet"
    );
    assert_eq!(v["proposal"]["reason"], "von dir gewählt");
    // An answer outside the set (or none at all) is a Rückfrage, not a default.
    i.entscheidung.danach(antwort(&[("nicht_im_set", 0.99)]));
    let b3 = i.beleg_ohne_kategorie(&t, &m, "K-3").await;
    let v = i.vorgang(&t, &m, &b3).await;
    assert_eq!(
        (v["state"].as_str(), v["proposal"].is_null()),
        (Some("rueckfrage"), true),
        "{v}"
    );
    // A Regel decides: the Beleg is booked by it and the port is not asked.
    let e = i
        .q(&t, &m, "rule.draft_from_case", json!({ "case_id": b1["case_id"] }))
        .await;
    let r = i.ok(&t, &m, "rule.create", json!({ "rule": e["rule"] })).await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": r["rule_id"] })).await;
    let fragen_vorher = i.entscheidung.gefragt().len();
    let b4 = i.beleg_ohne_kategorie(&t, &m, "K-4").await;
    let v = i.vorgang(&t, &m, &b4).await;
    assert_eq!(v["posted_by"]["kind"], "regel", "{v}");
    assert_eq!(
        i.entscheidung.gefragt().len(),
        fragen_vorher,
        "the port is not asked when a Regel acted"
    );
    i.ende().await;
}

/// A Kleinunternehmer gets the Kategorie proposal too: without Vorsteuer, the gross
/// amount is the expense (kb umsatzsteuer/kleinunternehmer-19-ustg.md, "Vorsteuer, § 15 UStG";
/// § 15 Abs. 2 Satz 1 Nr. 1, § 19 Abs. 1 UStG).
#[tokio::test]
async fn slow_a_kleinunternehmer_gets_the_proposal_without_vorsteuer() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("ku-vorschlag@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "kleinunternehmer": true }),
    )
    .await;
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
    let b = i.beleg_ohne_kategorie(&t, &m, "KU-1").await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(v["state"], "vorgeschlagen", "{v}");
    let z = &v["proposal"]["erfassung"]["belegdaten"]["rows"][0];
    assert_eq!(
        (
            z["category"].as_str(),
            z["steuerschluessel"].as_str(),
            z["brutto"].as_str(),
            z["steuer"].is_null()
        ),
        (Some("buerobedarf"), Some("VST_KEINE"), Some("119.00"), true),
        "{v}"
    );
    // A correction rebuilds the Vorschlag the same way (review fix36 L1).
    let mut d = v["proposal"]["erfassung"]["belegdaten"].clone();
    d["rows"][0] = json!({ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19", "steuer": "19.00", "brutto": "119.00" });
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": d }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["steuerschluessel"], "VST_KEINE",
        "{v}"
    );
    let gebucht = i.ok(&t, &m, "buchung.record", v["proposal"]["erfassung"].clone()).await;
    assert!(gebucht["buchung_id"].is_string(), "{gebucht}");
    i.ende().await;
}

/// A Kleinunternehmer who receives a service under § 13b from an issuer of another member state
/// owes the tax without deduction: Kennzahl 46 and 47, no Kennzahl 67; the line keeps its reverse
/// charge key, it is not turned into a gross expense without Vorsteuer (kb
/// umsatzsteuer/kleinunternehmer-19-ustg.md, "Anwendung" and "Folgen für die Software" 5; Abschnitt
/// 13b.1 Abs. 1 Satz 3 UStAE; catalog ustva-ku-002; review fix36 H1). The tax shown is dropped
/// while unpaid (catalog ustva-rc-falscher-ausweis-002).
#[tokio::test]
async fn slow_a_kleinunternehmer_keeps_the_reverse_charge_key_without_kennzahl_67() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("ku-rc@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": true }),
    )
    .await;
    let b = i
        .beleg_mit(
            &t,
            &m,
            "KR-1",
            irische_rechnung("KR-1", "1000.00", "190.00", None, "issuer_ust_idnr"),
            flags(&["tax_shown_without_basis"]),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": v["questions"][0]["question_id"], "answer": "software_eu" }),
    )
    .await;
    i.no_asset(&t, &m, &b, "ongoing_service").await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    assert_ne!(e["belegdaten"]["rows"][0]["steuerschluessel"], "VST_KEINE", "{v}");
    e["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e).await;
    let kz = |k: &'static str| i.kz(&t, &m, "ustva-2026-03", k);
    assert_eq!(
        (kz("46").await, kz("47").await, kz("67").await),
        (Some("1000".into()), Some("190".into()), None)
    );
    i.ende().await;
}

/// A Kleinunternehmer books an Erwerb only after the answers on the Erwerbsschwelle of the year
/// (kb umsatzsteuer/kleinunternehmer-19-ustg.md, "Folgen für die Software" Nr. 8; catalog
/// ustva-ku-003, -022, -023): none, refused; all no, refused with the gross expense as next step;
/// a Verzicht of the year before still binds.
#[tokio::test]
async fn slow_a_kleinunternehmer_books_an_erwerb_only_after_the_threshold_answers() {
    let i = start().await;
    let (t, m) = i.gmbh("ku-erwerb@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2025-01-01", "kleinunternehmer": true }),
    )
    .await;
    let b = i.beleg_am(&t, &m, "KE-1", "500.00", "2026-08-11").await;
    let e = json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": { "issuer": "Muster Handel GmbH",
        "belegdatum": "2026-08-11", "leistungsdatum": "2026-08-11", "rechnungsnummer": "KE-1", "brutto": "500.00",
        "rows": [{ "category": "wareneinkauf_eu", "netto": "500.00", "steuersatz": "19" }] } });
    let (s, r) = i.cmd(&t, &m, "buchung.record", e.clone()).await;
    assert!(s == 422 && r.to_string().contains("drei Angaben"), "{r}");
    let antworten = |v: bool| json!({ "ust_idnr_used_or_waiver": v, "new_vehicle_or_excise_goods": false, "above_threshold": false });
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "erwerbsschwelle": antworten(false) }),
    )
    .await;
    let (s, r) = i.cmd(&t, &m, "buchung.record", e.clone()).await;
    assert!(
        s == 422 && r.to_string().contains("kein innergemeinschaftlicher Erwerb"),
        "{r}"
    );
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2025-01-01", "erwerbsschwelle": antworten(true) }),
    )
    .await;
    i.ok(&t, &m, "buchung.record", e).await;
    // The Verzicht of 2025 binds 2025 and 2026; a revocation takes effect from 2027 at the earliest
    // and ends it then (ustva-ku-024).
    let widerruf = json!({ "ust_idnr_used_or_waiver": false, "new_vehicle_or_excise_goods": false, "above_threshold": false, "waiver_revoked": true });
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2026-01-01", "erwerbsschwelle": widerruf }),
        )
        .await;
    assert!(s == 422 && r.to_string().contains("01.01.2027"), "{r}");
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2027-01-01", "erwerbsschwelle": widerruf }),
    )
    .await;
    i.ende().await;
}

/// An issuer with the USt-IdNr. of another member state showing German tax is asked about whatever
/// the reading port flagged (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rückfragen bei
/// einer Rechnung aus dem Ausland": without an answer to the first question the product does not
/// book; review fix36 H2): with the number read as Steuernummer and a domestic Kategorie, no
/// Vorsteuer proposal and no case.ready; a capture with Vorsteuer asks where the issuer sits.
#[tokio::test]
async fn slow_a_foreign_ust_idnr_with_german_tax_asks_without_the_reading_flag() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("ie-ohne-flag@example.com").await;
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "IE-1",
            irische_rechnung(
                "IE-1",
                "1000.00",
                "190.00",
                Some("software_inland"),
                "aussteller_steuernummer",
            ),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(v["proposal"].is_null(), "{v}");
    assert_eq!(
        (v["state"].as_str(), v["questions"][0]["kind"].as_str()),
        (Some("rueckfrage"), Some("kategorie_waehlen")),
        "{v}"
    );
    let mut db = i.admin().await;
    let bereit: i64 =
        sqlx::query_scalar("select count(*) from event where type = 'case.ready' and payload->>'beleg_id' = $1")
            .bind(b["beleg_id"].as_str().unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(bereit, 0);
    let r = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "belegdaten": { "aussteller": "Beispiel Software Ltd.",
            "issuer_ust_idnr": "IE1234567AB", "belegdatum": "2026-03-31", "leistungsdatum": "2026-03-31", "rechnung_erhalten_am": "2026-03-31", "rechnungsnummer": "IE-1", // leakguard: allow
            "rows": [{ "category": "software_inland", "netto": "1000.00", "steuersatz": "19", "steuer": "190.00" }] } }))
        .await;
    assert!(r["buchung_id"].is_null() && r["question_id"].is_string(), "{r}");
    i.ende().await;
}

/// A Beleg of complete details for 19 percent Vorsteuer.
fn complete_invoice(n: &str, leistung: &str, netto: &str, kategorie: Option<&str>) -> Value {
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let net: rust_decimal::Decimal = netto.parse().unwrap();
    let tax = (net * rust_decimal::Decimal::new(19, 2)).round_dp(2);
    let (tax, gross) = (tax.to_string(), (net + tax).to_string());
    let mut z = json!({ "netto": f(netto), "steuersatz": f("19"), "steuer": f(&tax), "brutto": f(&gross) });
    if let Some(k) = kategorie {
        z["kategorie"] = f(k);
    }
    json!({ "belegart": f("rechnung"), "aussteller": f("Energie Muster AG"), "belegdatum": f("2026-04-01"),
        "leistungsdatum": f("2026-04-01"), "rechnungsnummer": f(n), "brutto": f(&gross), "leistung": f(leistung),
        "aussteller_anschrift": f("Hauptstraße 9, 12345 Musterstadt"), "aussteller_steuernummer": f("12/345/67890"), // leakguard: allow
        "empfaenger": f("Muster GmbH"), "empfaenger_anschrift": f("Musterstraße 1, 12345 Musterstadt"), "zeilen": [z] })
}

/// A line above the expense limit in a Kategorie that can hold a movable asset is proposed only after
/// the person said it is none (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem
/// Wirtschaftsgut bei laufenden Ausgaben"; § 6 Abs. 2 and 2a EStG; ja-anlage-060), from the file to
/// the Buchung: whoever chose the Kategorie (the reader, the decision port, the person); consumption
/// is booked as expense, an asset on the Konto of its treatment, the Vorsteuer is the same.
#[tokio::test]
async fn slow_a_possible_asset_is_asked_before_the_expense_is_proposed() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("wirtschaftsgut@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let open = |v: &Value| -> Vec<Value> {
        let q = v["questions"].as_array().unwrap().iter();
        q.filter(|q| q["state"] == "offen").cloned().collect()
    };
    let konten = async |r: &Value| -> Vec<String> {
        let g = json!({ "buchung_id": r["buchung_id"] });
        let g = i.q(&t, &m, "buchung.get", g).await;
        let rows = g["rows"].as_array().unwrap().iter();
        rows.map(|z| z["konto"].as_str().unwrap().to_string()).collect()
    };
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.97)]));
    // The decision port's Kategorie: consumption gives the proposal, unbooked, and is not asked again.
    let b = i
        .beleg_gelesen(&t, &m, "WG-1", complete_invoice("WG-1", "Papier", "500.00", None))
        .await;
    i.no_asset(&t, &m, &b, "consumption").await;
    i.zustellen().await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    assert_eq!(e["belegdaten"]["rows"][0]["category"], "buerobedarf", "{v}");
    assert!(open(&v).is_empty() && v["state"] == "vorgeschlagen", "{v}");
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-04-01");
    e["paid"] = json!("noch_offen");
    let r = i.ok(&t, &m, "buchung.record", e).await;
    let verbrauch = konten(&r).await;
    assert_eq!(i.kz(&t, &m, "ustva-2026-04", "66").await.as_deref(), Some("95"));
    // The reader's: an asset is not proposed as an expense, the next step is named.
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "WG-2",
            complete_invoice("WG-2", "Regal", "500.00", Some("buerobedarf")),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open(&v);
    assert_eq!(
        (q.len(), q[0]["kind"].as_str()),
        (1, Some("asset_or_consumption")),
        "{v}"
    );
    let a = json!({ "question_id": q[0]["question_id"], "answer": "asset" });
    let a = i.ok(&t, &m, "question.answer", a).await;
    assert_eq!(codes(&a), ["capture_as_asset"], "{a}");
    i.zustellen().await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        v["proposal"].is_null() && v["state"] == "gelesen" && open(&v).is_empty(),
        "{v}"
    );
    // Captured with its wirtschaftsgut: on the Konto of its treatment after the choice of the year.
    let capture = |n: &str, b: &Value| {
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
            "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": n,
            "rows": [{ "category": "buerobedarf", "netto": "500.00", "steuersatz": "19", "steuer": "95.00",
                "wirtschaftsgut": { "selbstaendig_nutzbar": true } }] } })
    };
    let r = i.ok(&t, &m, "buchung.record", capture("WG-2", &b)).await;
    assert!(r["buchung_id"].is_null(), "the choice of the year is asked: {r}");
    let a = json!({ "question_id": r["question_id"], "answer": "sofortabzug" });
    let r = i.ok(&t, &m, "question.answer", a).await;
    let gut = konten(&r).await;
    assert!(
        gut.contains(&"0670".into()) && !verbrauch.contains(&"0670".into()),
        "{gut:?} {verbrauch:?}"
    );
    assert_eq!(i.kz(&t, &m, "ustva-2026-04", "66").await.as_deref(), Some("190"));
    // The person's own choice of the Kategorie is asked too; a capture that states the asset settles it.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let b = i
        .beleg_gelesen(&t, &m, "WG-3", complete_invoice("WG-3", "Regal", "500.00", None))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let a = json!({ "question_id": open(&v)[0]["question_id"], "answer": "buerobedarf" });
    i.ok(&t, &m, "question.answer", a).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        v["proposal"].is_null() && open(&v)[0]["kind"] == "asset_or_consumption",
        "{v}"
    );
    let r = i.ok(&t, &m, "buchung.record", capture("WG-3", &b)).await;
    assert!(r["buchung_id"].is_string(), "{r}");
    let v = i.vorgang(&t, &m, &b).await;
    assert!(open(&v).iter().all(|q| q["kind"] != "asset_or_consumption"), "{v}");
    // The assembly in a line of another Kategorie belongs to the cost of the thing (§ 255 Abs. 1 Satz 2 HGB).
    let mut x = complete_invoice("WG-6", "Schrank", "245.00", Some("buerobedarf"));
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    x["zeilen"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "netto": f("60.00"), "steuersatz": f("19"),
        "steuer": f("11.40"), "brutto": f("71.40"), "kategorie": f("fremdleistung_inland") }));
    x["brutto"] = f("362.95");
    let b = i.beleg_gelesen(&t, &m, "WG-6", x).await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open(&v);
    assert_eq!(
        (q.len(), q[0]["kind"].as_str()),
        (1, Some("asset_or_consumption")),
        "{v}"
    );
    assert!(q[0].to_string().contains("mit den Nebenkosten der Lieferung"), "{v}");
    // At the limit nothing is asked; a Kleinunternehmer's limit is the net price too.
    let z = || complete_invoice("WG-4", "Papier", "250.00", Some("buerobedarf"));
    let b = i.beleg_gelesen(&t, &m, "WG-4", z()).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(open(&v).is_empty() && v["state"] == "vorgeschlagen", "{v}");
    let (t, m) = i.gmbh("wirtschaftsgut-ku@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": true })).await;
    let b = i.beleg_gelesen(&t, &m, "WG-5", z()).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(open(&v).is_empty() && v["proposal"].is_object(), "{v}");
    i.ende().await;
}

/// A line read as two rows of one Kategorie and rate is one line for the question about an asset
/// (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, Regel des Produkts zu Positionen: "die Zeile" is
/// what the positions of one rate add up to): 220 + 60 is asked, each part at most 250 gives the
/// proposal `consumption`, no Vorschlag is released; a program's capture of the same rows waits for
/// the answer (a Kategorie chosen does not settle it).
#[tokio::test]
async fn slow_a_line_read_as_two_rows_is_asked_as_one() {
    use decuma_commands::Code;
    let i = start().await;
    let (t, m) = i.gmbh("zwei-zeilen@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let row = |net: &str, tax: &str, gross: &str| json!({ "netto": f(net), "steuersatz": f("19"), "steuer": f(tax), "brutto": f(gross), "kategorie": f("buerobedarf") });
    let mut x = complete_invoice("ZR-1", "Toner und Papier", "280.00", Some("buerobedarf"));
    x["zeilen"] = json!([row("220.00", "41.80", "261.80"), row("60.00", "11.40", "71.40")]);
    let b = i.beleg_gelesen(&t, &m, "ZR-1", x).await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = v["questions"].as_array().unwrap().iter();
    let q: Vec<_> = q.filter(|q| q["state"] == "offen").collect();
    assert_eq!(
        (q.len(), q[0]["kind"].as_str(), q[0]["proposed_answer"].as_str()),
        (1, Some("asset_or_consumption"), Some("consumption")),
        "{v}"
    );
    assert!(v["proposal"].is_null(), "{v}");
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let rows: Vec<Value> = ["220.00", "60.00"]
        .iter()
        .map(|net| json!({ "category": "buerobedarf", "netto": net, "steuersatz": "19" }))
        .collect();
    let capture = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
        "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": "ZR-1", "rows": rows } });
    let e = i.exec_als(agent, &m, "buchung.record", capture).await.unwrap_err();
    assert_eq!(
        (e.code, e.next_command()),
        (Code::NeedsHuman, Some("question.answer")),
        "{e:?}"
    );
    i.ende().await;
}

/// A person's `ongoing_service` holds for the same issuer, Kategorie, description and positions, at
/// no higher price while no positions are read, until revoked; a program's answer holds nothing
/// (same kb section; ja-anlage-060 no. 5, 6 and 14).
#[tokio::test]
async fn slow_an_ongoing_service_is_asked_once_until_revoked() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("laufend@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let deliver = async |n: &str, leistung: &str, netto: &str, positions: &[(&str, &str)]| {
        let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
        let mut x = complete_invoice(n, leistung, netto, Some("telefon_internet"));
        if !positions.is_empty() {
            let p = positions.iter();
            let p = p.map(|(text, b)| json!({ "text": f(text), "steuersatz": f("19"), "brutto": f(b) }));
            x["positions"] = p.collect();
        }
        let b = i.beleg_gelesen(&t, &m, n, x).await;
        let v = i.vorgang(&t, &m, &b).await;
        let q = v["questions"].as_array().unwrap().iter();
        let q: Vec<Value> = q.filter(|q| q["state"] == "offen").cloned().collect();
        assert!(q.iter().all(|q| q["kind"] == "asset_or_consumption"), "{v}");
        assert_eq!(v["proposal"].is_null(), !q.is_empty(), "{n}: {v}");
        (b, q.first().map(|q| q["question_id"].clone()))
    };
    let april = "Anschlüsse April 2026";
    // An Agent's answer is kept as the proposal and holds for nothing.
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let (b0, q) = deliver("LL-0", april, "900.00", &[]).await;
    let a = json!({ "question_id": q.expect("asked"), "answer": "ongoing_service" });
    let a = i.exec_als(agent, &m, "question.answer", a).await.unwrap();
    assert_eq!(a["state"], "rueckfrage", "{a}");
    let v = i.vorgang(&t, &m, &b0).await;
    assert!(v["proposal"].is_null() && v["questions"][0]["state"] == "offen", "{v}");
    let (b1, q1) = deliver("LL-1", april, "900.00", &[]).await;
    let q1 = q1.expect("asked");
    i.no_asset(&t, &m, &b1, "ongoing_service").await;
    let (b2, q) = deliver("LL-2", "Anschlüsse Mai 2026", "900.00", &[]).await;
    assert!(q.is_none(), "the earlier answer holds");
    for (n, leistung, netto, positions) in [
        ("LL-3", april, "900.01", &[][..]),
        // A lower price too: a position nobody read may hide in it.
        ("LL-7", april, "880.00", &[]),
        ("LL-4", "Anschlüsse und Mobiltelefon", "900.00", &[]),
        (
            "LL-5",
            april,
            "900.00",
            &[("Anschlüsse", "714.00"), ("Mobiltelefon", "357.00")],
        ),
    ] {
        assert!(deliver(n, leistung, netto, positions).await.1.is_some(), "{n}");
    }
    let l = i.q(&t, &m, "issuer_answer.list", json!({})).await;
    let rows = l["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "the Agent's answer is none: {l}");
    assert_eq!(
        (&rows[0]["question_id"], &rows[0]["answer"], &rows[0]["issuer"]),
        (&q1, &json!("ongoing_service"), &json!("Energie Muster AG")),
        "{l}"
    );
    let r = i.ok(&t, &m, "issuer_answer.revoke", json!({ "question_id": q1 })).await;
    assert_eq!(r["beleg_ids"], json!([b2["beleg_id"]]), "{r}");
    assert!(deliver("LL-6", april, "900.00", &[]).await.1.is_some(), "revoked");
    i.ende().await;
}

/// A Kategorie a program chose does not count (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem
/// Wirtschaftsgut bei laufenden Ausgaben": "Eine Kategorie, die ein Programm gewählt hat, zählt nicht"): a read line
/// of 2,600.00 net, booked by a program under a Kategorie that asks nothing, under a service with a word the lists
/// do not know, split under the limit over asking Kategorien, or posted by hand in rows under the limit, is never an
/// expense without the person's answer; nor does a program close the case of an open question (beleg.assign).
#[tokio::test]
async fn a_program_cannot_choose_its_way_past_the_question_about_an_asset() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("programm-wahl@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let capture = |n: &str, b: &Value, rows: &[(&str, &str)]| {
        let rows: Vec<Value> = rows
            .iter()
            .map(|(k, net)| json!({ "category": k, "netto": net, "steuersatz": "19" }))
            .collect();
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
            "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": n, "rows": rows } })
    };
    let refused = async |p: Value, what: &str| {
        let r = i.exec_als(agent.clone(), &m, "buchung.record", p).await;
        let e = r.as_ref().err();
        assert!(
            e.is_some_and(|e| e.code == Code::NeedsHuman && e.message.contains("may be an asset")),
            "{what}: {r:?}"
        );
    };
    for (n, text, k) in [
        ("PW-1", "Schreibtisch", "miete_mit_ust"),
        ("PW-2", "Schreibtisch", "versicherung"),
        ("PW-3", "Schreibtisch", "geschenk"),
        ("PW-4", "MacBook Pro", "beratung"),
        ("PW-5", "Beamer", "fortbildung"),
    ] {
        let b = i
            .beleg_gelesen(&t, &m, n, complete_invoice(n, text, "2600.00", None))
            .await;
        refused(capture(n, &b, &[(k, "2600.00")]), n).await;
    }
    // Under a Kategorie of a supplier abroad the German issuer of this Beleg is held for a person first (the seat it
    // presumes is not shown); either way no program books it.
    let b = i
        .beleg_gelesen(&t, &m, "PW-5b", complete_invoice("PW-5b", "Beamer", "2600.00", None))
        .await;
    let r = i
        .exec_als(
            agent.clone(),
            &m,
            "buchung.record",
            capture("PW-5b", &b, &[("werbung_eu", "2600.00")]),
        )
        .await;
    assert_eq!(
        r.as_ref().map_err(|e| e.code).err(),
        Some(Code::NeedsHuman),
        "PW-5b: {r:?}"
    );
    // Split under the limit over Kategorien that ask.
    let b = i
        .beleg_gelesen(&t, &m, "PW-6", complete_invoice("PW-6", "Schreibtisch", "480.00", None))
        .await;
    refused(
        capture("PW-6", &b, &[("buerobedarf", "240.00"), ("telefon_internet", "240.00")]),
        "PW-6",
    )
    .await;
    // Posted by hand: eleven rows of 236.37 on one Konto, or the whole on another expense Konto.
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "PW-7",
            complete_invoice("PW-7", "Schreibtisch", "2600.07", None),
        )
        .await;
    let mut rows: Vec<Value> = (0..11)
        .map(|_| json!({ "konto": "6815", "side": "debit", "amount": "236.37" }))
        .collect();
    rows.push(json!({ "konto": "1800", "side": "credit", "amount": "2600.07" }));
    let post = |rows: Vec<Value>| json!({ "date": "2026-04-01", "text": "Schreibtisch", "belege": [b["beleg_id"]], "rows": rows });
    let e = i
        .exec_als(agent.clone(), &m, "buchung.post", post(rows))
        .await
        .unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "{e:?}"
    );
    let other = vec![
        json!({ "konto": "6300", "side": "debit", "amount": "2600.07" }),
        json!({ "konto": "1800", "side": "credit", "amount": "2600.07" }),
    ];
    let e = i
        .exec_als(agent.clone(), &m, "buchung.post", post(other))
        .await
        .unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "{e:?}"
    );
    // Split over rates.
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "PW-10",
            complete_invoice("PW-10", "Schreibtisch", "480.00", None),
        )
        .await;
    let mut split = capture("PW-10", &b, &[("buerobedarf", "240.00"), ("buerobedarf", "240.00")]);
    split["belegdaten"]["rows"][1]["steuersatz"] = json!("7");
    refused(split, "PW-10").await;
    // Rows by hand naming other Belege count with the Beleg of the Buchung.
    let others = [
        i.beleg_gelesen(&t, &m, "PW-11", complete_invoice("PW-11", "Papier", "10.00", None))
            .await,
        i.beleg_gelesen(&t, &m, "PW-12", complete_invoice("PW-12", "Papier", "10.00", None))
            .await,
    ];
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "PW-13",
            complete_invoice("PW-13", "Schreibtisch", "400.00", None),
        )
        .await;
    let rows = json!([
        { "konto": "6815", "side": "debit", "amount": "200.00", "beleg_id": others[0]["beleg_id"] },
        { "konto": "6815", "side": "debit", "amount": "200.00", "beleg_id": others[1]["beleg_id"] },
        { "konto": "1800", "side": "credit", "amount": "400.00" }]);
    let p = json!({ "date": "2026-04-01", "text": "Schreibtisch", "belege": [b["beleg_id"]], "rows": rows });
    let e = i.exec_als(agent.clone(), &m, "buchung.post", p).await.unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "{e:?}"
    );
    // Below the limit nothing is asked.
    let b = i
        .beleg_gelesen(&t, &m, "PW-8", complete_invoice("PW-8", "Schreibtisch", "250.00", None))
        .await;
    let booked = i
        .exec_als(
            agent.clone(),
            &m,
            "buchung.record",
            capture("PW-8", &b, &[("miete_mit_ust", "250.00")]),
        )
        .await
        .unwrap();
    // Nor does a program close the case of an open question by adding its Beleg to a Buchung.
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "PW-9",
            complete_invoice("PW-9", "Schreibtisch", "2600.00", Some("buerobedarf")),
        )
        .await;
    let assign = json!({ "beleg_id": b["beleg_id"], "buchung_id": booked["buchung_id"] });
    let e = i.exec_als(agent.clone(), &m, "beleg.assign", assign).await.unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "{e:?}"
    );
    i.ende().await;
}

/// "Die Zeile" is what the positions of one Steuersatz add up to; the Kategorie a program chose does not count, nor
/// its rates unless a person, the reading or the delivered invoice data stated them (kb
/// buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem Wirtschaftsgut bei laufenden Ausgaben", Regel des
/// Produkts zu Positionen, and "Von der Person gewählte Kategorie"; § 6 Abs. 2a Satz 4 EStG): paper 180.00 at 19
/// percent and a book 120.00 at 7 percent are two lines, each at most 250, booked by a program where the reading
/// read those rows or an E-Rechnung it delivered states them; with no rows read they are one line of 300.00, held;
/// one rate is one line of 300.00, held, and the refusal names it, its net amount, the limit and the Beleg's
/// description, quoted and cut.
#[tokio::test]
async fn slow_lines_of_two_rates_are_judged_each_on_its_own() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("zwei-saetze@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let row = |net: &str, rate: &str, tax: &str, gross: &str| json!({ "netto": f(net), "steuersatz": f(rate), "steuer": f(tax), "brutto": f(gross) });
    let capture = |n: &str, b: &Value, rows: &[(&str, &str, &str)]| {
        let rows: Vec<Value> = rows
            .iter()
            .map(|(k, net, rate)| json!({ "category": k, "netto": net, "steuersatz": rate }))
            .collect();
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
            "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": n, "leistung": "Kopierpapier und Fachbuch",
            "rows": rows } })
    };
    let two = [("buerobedarf", "180.00", "19"), ("fachliteratur", "120.00", "7")];
    // The rows as read.
    let read = json!([
        row("180.00", "19", "34.20", "214.20"),
        row("120.00", "7", "8.40", "128.40")
    ]);
    let b = i.beleg_zeilen(&t, &m, "ZS-1", "342.60", read).await;
    let r = i
        .exec_als(agent.clone(), &m, "buchung.record", capture("ZS-1", &b, &two))
        .await;
    assert!(r.is_ok(), "read rows: {r:?}");
    // An E-Rechnung a program delivered states the two rates: they are the invoice's.
    let xml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
    ))
    .unwrap();
    let (head, rest) = xml.split_once(" <cac:TaxTotal>").unwrap();
    let (_, tail) = rest.split_once(" </cac:TaxTotal>").unwrap();
    let subtotal = |net: &str, tax: &str, rate: &str| {
        format!(
            "<cac:TaxSubtotal><cbc:TaxableAmount currencyID=\"EUR\">{net}</cbc:TaxableAmount><cbc:TaxAmount currencyID=\"EUR\">{tax}</cbc:TaxAmount><cac:TaxCategory><cbc:ID>S</cbc:ID><cbc:Percent>{rate}</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>"
        )
    };
    let xml = format!(
        "{head} <cac:TaxTotal><cbc:TaxAmount currencyID=\"EUR\">42.60</cbc:TaxAmount>{}{}</cac:TaxTotal>{tail}",
        subtotal("180.00", "34.20", "19"),
        subtotal("120.00", "8.40", "7")
    )
    .replace("2026-11-24", "2026-03-24")
    .replace("2026-11-20", "2026-03-20")
    .replace("2026-12-08", "2026-04-08")
    .replace("Beispiel Handel GmbH", "Muster GmbH")
    .replace("1099.99", "300.00")
    .replace("1308.99", "342.60")
    .replace(">1000.00<", ">180.00<")
    .replace(">10<", ">30<")
    .replace(">100.00<", ">6.00<")
    .replace("Beratung Einrichtung", "Kopierpapier")
    .replace(">99.99<", ">120.00<")
    .replace(">3<", ">1<")
    .replace(">33.33<", ">120.00<")
    .replace("Lizenz Monat November 2026", "Fachbuch");
    // The second invoice line, the book, at 7 percent.
    let at = xml.rfind("<cbc:Percent>19</cbc:Percent>").unwrap();
    let xml = format!(
        "{}<cbc:Percent>7</cbc:Percent>{}",
        &xml[..at],
        &xml[at + "<cbc:Percent>19</cbc:Percent>".len()..]
    );
    let d = i
        .ok(&t, &m, "file.store", json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(xml) }))
        .await;
    let b = i
        .exec_als(agent.clone(), &m, "beleg.deliver", json!({ "pages": [d["hash"]] }))
        .await
        .unwrap();
    i.zustellen().await;
    let zeilen = &b["belegdaten"]["felder"]["zeilen"];
    assert_eq!(zeilen.as_array().map(Vec::len), Some(2), "{b}");
    let mut e = capture("RE-2026-0100", &b, &two);
    e["belegdaten"]["issuer"] = json!("Muster Dienste GmbH");
    e["belegdaten"]["belegdatum"] = json!("2026-03-24");
    e["belegdaten"]["leistungsdatum"] = json!("2026-03-20");
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-25");
    let r = i.exec_als(agent.clone(), &m, "buchung.record", e).await;
    assert!(r.is_ok(), "E-Rechnung of two rates: {r:?}");
    // No rows read: the rates are only the program's, so the rows are one line of 300.00, held.
    let b = i.beleg(&t, &m, "ZS-2", "342.60").await;
    i.zustellen().await;
    let e = i
        .exec_als(agent.clone(), &m, "buchung.record", capture("ZS-2", &b, &two))
        .await
        .unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "no rows read: {e:?}"
    );
    // One rate: one line of 300.00, held; the refusal names the line, its net amount and the limit.
    let read = json!([
        row("180.00", "19", "34.20", "214.20"),
        row("120.00", "19", "22.80", "142.80")
    ]);
    let b = i.beleg_zeilen(&t, &m, "ZS-3", "357.00", read).await;
    let one = [("buerobedarf", "180.00", "19"), ("fachliteratur", "120.00", "19")];
    let mut long = capture("ZS-3", &b, &one);
    long["belegdaten"]["leistung"] = json!(format!("Kopierpapier und Fachbuch {}", "x".repeat(200)));
    let e = i.exec_als(agent.clone(), &m, "buchung.record", long).await.unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "{e:?}"
    );
    let de = e.message_de.clone().unwrap_or_default();
    for (text, what) in [(&e.message, "en"), (&de, "de")] {
        assert!(
            text.contains("Kopierpapier und Fachbuch") && text.contains("300") && text.contains("250"),
            "{what}: {e:?}"
        );
    }
    assert!(e.message.contains("lines 1 and 2"), "{e:?}");
    assert!(
        e.message.contains("\"Kopierpapier und Fachbuch x") && !e.message.contains(&"x".repeat(80)),
        "{e:?}"
    );
    i.ende().await;
}

/// Review (red): one Wirtschaftsgut of 300.00 net at 19 percent, the Beleg read with its total only (no rows): a
/// program splits it over two rates so that the gross total is the Beleg's to the cent (150.00 at 19 and 166.82 at
/// 7, 178.50 + 178.50 = 357.00), each part under the limit. No person stated a rate; the program's rates must not
/// split the line a person has to judge (kb buchfuehrung/hardware-gwg-nutzungsdauer.md l.130, l.134).
#[tokio::test]
async fn slow_review_a_program_cannot_split_one_asset_over_two_rates_without_read_rows() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("split-ohne-zeilen@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let b = i.beleg(&t, &m, "SP-1", "357.00").await;
    i.zustellen().await;
    let capture = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
        "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": "SP-1", "leistung": "Bürostuhl",
        "rows": [{ "category": "buerobedarf", "netto": "150.00", "steuersatz": "19" },
                 { "category": "fachliteratur", "netto": "166.82", "steuersatz": "7" }] } });
    let r = i.exec_als(agent, &m, "buchung.record", capture).await;
    assert!(
        matches!(&r, Err(e) if e.code == Code::NeedsHuman && e.message.contains("may be an asset")),
        "split over two rates passed: {r:?}"
    );
    i.ende().await;
}

/// Review (red, not caused by this branch): the reading port read one row of 300.00 net at 19 percent with the
/// Kategorie buerobedarf. A program keeps that Kategorie on row 1 but with half the amount and books the other half
/// as a second row of the same rate: the stored Kategorie counts by the row's number alone, not by its amount, so
/// row 1 is a line of its own (150.00) and row 2 another (150.00); neither is asked.
#[tokio::test]
async fn slow_review_a_stored_kategorie_does_not_carry_a_smaller_amount() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("kategorie-index@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let read = json!([{ "netto": f("300.00"), "steuersatz": f("19"), "steuer": f("57.00"), "brutto": f("357.00"),
        "kategorie": f("buerobedarf") }]);
    let b = i.beleg_zeilen(&t, &m, "KI-1", "357.00", read).await;
    let capture = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
        "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": "KI-1", "leistung": "Bürostuhl",
        "rows": [{ "category": "buerobedarf", "netto": "150.00", "steuersatz": "19" },
                 { "category": "fachliteratur", "netto": "150.00", "steuersatz": "19" }] } });
    let r = i.exec_als(agent, &m, "buchung.record", capture).await;
    assert!(
        matches!(&r, Err(e) if e.code == Code::NeedsHuman),
        "a stored Kategorie carried half the amount: {r:?}"
    );
    i.ende().await;
}

/// Review (red): the same split against a structured E-Rechnung whose data states one rate (299.99 net at 19
/// percent, 356.99 gross): the delivered data are the invoice; its rates are not the program's to choose.
#[tokio::test]
async fn slow_review_a_program_cannot_split_one_asset_of_an_e_rechnung_over_two_rates() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("split-erechnung@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let xml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
    ))
    .unwrap()
    .replace("2026-11-24", "2026-03-24")
    .replace("2026-11-20", "2026-03-20")
    .replace("2026-12-08", "2026-04-08")
    .replace("Beispiel Handel GmbH", "Muster GmbH")
    .replace("1000.00", "200.00")
    .replace(">100.00<", ">20.00<")
    .replace("1099.99", "299.99")
    .replace("209.00", "57.00")
    .replace("1308.99", "356.99")
    .replace("Beratung Einrichtung", "Bürostuhl Gestell")
    .replace("Lizenz Monat November 2026", "Bürostuhl Polster");
    let d = i
        .ok(&t, &m, "file.store", json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(xml) }))
        .await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    i.zustellen().await;
    let zeilen = &b["belegdaten"]["felder"]["zeilen"];
    assert_eq!(zeilen.as_array().map(Vec::len), Some(1), "{b}");
    let capture = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
        "issuer": "Muster Dienste GmbH", "belegdatum": "2026-03-24", "leistungsdatum": "2026-03-20",
        "rechnung_erhalten_am": "2026-03-25", "rechnungsnummer": "RE-2026-0100",
        "rows": [{ "category": "buerobedarf", "netto": "150.00", "steuersatz": "19" },
                 { "category": "fachliteratur", "netto": "166.81", "steuersatz": "7" }] } });
    let r = i.exec_als(agent, &m, "buchung.record", capture).await;
    eprintln!("F2 outcome: {r:?}");
    assert!(
        matches!(&r, Err(e) if e.code == Code::NeedsHuman && e.message.contains("may be an asset")),
        "split over two rates against the E-Rechnung passed: {r:?} (zeilen {zeilen})"
    );
    i.ende().await;
}

/// Review (red): as below, the E-Rechnung delivered by a program (an API key or an inbox integration), not a person: the same split against a structured E-Rechnung whose data states one rate (299.99 net at 19
/// percent, 356.99 gross): the delivered data are the invoice; its rates are not the program's to choose.
#[tokio::test]
async fn slow_review_a_program_cannot_split_one_asset_of_an_e_rechnung_it_delivered() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("split-erechnung-agent@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let xml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
    ))
    .unwrap()
    .replace("2026-11-24", "2026-03-24")
    .replace("2026-11-20", "2026-03-20")
    .replace("2026-12-08", "2026-04-08")
    .replace("Beispiel Handel GmbH", "Muster GmbH")
    .replace("1000.00", "200.00")
    .replace(">100.00<", ">20.00<")
    .replace("1099.99", "299.99")
    .replace("209.00", "57.00")
    .replace("1308.99", "356.99")
    .replace("Beratung Einrichtung", "Bürostuhl Gestell")
    .replace("Lizenz Monat November 2026", "Bürostuhl Polster");
    let d = i
        .ok(&t, &m, "file.store", json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(xml) }))
        .await;
    let b = i
        .exec_als(agent.clone(), &m, "beleg.deliver", json!({ "pages": [d["hash"]] }))
        .await
        .unwrap();
    i.zustellen().await;
    let zeilen = &b["belegdaten"]["felder"]["zeilen"];
    assert_eq!(zeilen.as_array().map(Vec::len), Some(1), "{b}");
    let capture = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
        "issuer": "Muster Dienste GmbH", "belegdatum": "2026-03-24", "leistungsdatum": "2026-03-20",
        "rechnung_erhalten_am": "2026-03-25", "rechnungsnummer": "RE-2026-0100",
        "rows": [{ "category": "buerobedarf", "netto": "150.00", "steuersatz": "19" },
                 { "category": "fachliteratur", "netto": "166.81", "steuersatz": "7" }] } });
    let r = i.exec_als(agent, &m, "buchung.record", capture).await;
    eprintln!("F2b outcome: {r:?}");
    assert!(
        matches!(&r, Err(e) if e.code == Code::NeedsHuman && e.message.contains("may be an asset")),
        "split over two rates against the E-Rechnung passed: {r:?} (zeilen {zeilen})"
    );
    i.ende().await;
}

/// A Kontierungsregel a person created is her choice of Kategorie: the rent of 900.00 it names books alone, never
/// asked; one a program created is no choice of hers: the Schreibtisch of 2,600.00 it books as rent asks (kb
/// buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem Wirtschaftsgut bei laufenden Ausgaben": "Eine
/// Kategorie, die ein Programm gewählt hat, zählt nicht").
#[tokio::test]
async fn slow_a_persons_regel_names_her_kategorie_a_programs_does_not() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("regel-wahl@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        json!({ "approval_class": "ledger_write", "column": "regel", "entscheidung": "darf_allein" }),
    )
    .await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Regeln", "approval_classes": ["ledger_write", "administration"] }),
        )
        .await;
    let key: Uuid = key["id"].as_str().unwrap().parse().unwrap();
    let rule = |name: &str, net: &str| {
        json!({ "rule": { "name": name, "kind": "kontierungsregel", "trigger": "case.ready",
            "action": { "command": "buchung.record", "payload": { "beleg_id": "{{beleg_id}}", "paid": "noch_offen",
                "belegdaten": { "rows": [{ "category": "miete_mit_ust", "netto": net, "steuersatz": "19" }] } } } } })
    };
    let capture = |n: &str, b: &Value, net: &str| {
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
            "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": n,
            "rows": [{ "category": "miete_mit_ust", "netto": net, "steuersatz": "19" }] } })
    };
    let hers = i.ok(&t, &m, "rule.create", rule("Miete", "900.00")).await;
    let hers: Uuid = hers["rule_id"].as_str().unwrap().parse().unwrap();
    let b = i
        .beleg_gelesen(&t, &m, "RW-1", complete_invoice("RW-1", "Miete April", "900.00", None))
        .await;
    let r = i
        .exec_als(
            Actor::Regel { id: hers },
            &m,
            "buchung.record",
            capture("RW-1", &b, "900.00"),
        )
        .await;
    assert!(r.as_ref().is_ok_and(|r| r["buchung_id"].is_string()), "{r:?}");
    let its = i
        .exec_als(
            Actor::ApiSchluessel { id: key },
            &m,
            "rule.create",
            rule("Miete", "2600.00"),
        )
        .await
        .unwrap();
    let its: Uuid = its["rule_id"].as_str().unwrap().parse().unwrap();
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "RW-2",
            complete_invoice("RW-2", "Schreibtisch", "2600.00", None),
        )
        .await;
    let e = i
        .exec_als(
            Actor::Regel { id: its },
            &m,
            "buchung.record",
            capture("RW-2", &b, "2600.00"),
        )
        .await
        .unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "{e:?}"
    );
    // Hers, changed last by a program: no longer her choice.
    let changed = json!({ "rule_id": hers, "rule": rule("Miete", "2600.00")["rule"] });
    i.exec_als(Actor::ApiSchluessel { id: key }, &m, "rule.update", changed)
        .await
        .unwrap();
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "RW-3",
            complete_invoice("RW-3", "Schreibtisch", "2600.00", None),
        )
        .await;
    let e = i
        .exec_als(
            Actor::Regel { id: hers },
            &m,
            "buchung.record",
            capture("RW-3", &b, "2600.00"),
        )
        .await
        .unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "{e:?}"
    );
    i.ende().await;
}

/// A Beleg read without Kategorie, booked by an API key: refused, the Kategorie it then gives opens the question, the
/// person answers, then the key books it (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem
/// Wirtschaftsgut bei laufenden Ausgaben"); never a refusal without a question for the person.
#[tokio::test]
async fn slow_a_kategorie_a_program_stores_opens_the_question_for_the_person() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("programm-frage@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Buchen", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = Actor::ApiSchluessel {
        id: key["id"].as_str().unwrap().parse().unwrap(),
    };
    let b = i
        .beleg_gelesen(&t, &m, "PF-1", complete_invoice("PF-1", "Miete April", "900.00", None))
        .await;
    let d = json!({ "belegart": "rechnung", "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": "PF-1",
        "rows": [{ "category": "miete_mit_ust", "netto": "900.00", "steuersatz": "19" }] });
    let record = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": d });
    let e = i
        .exec_als(key.clone(), &m, "buchung.record", record.clone())
        .await
        .unwrap_err();
    assert_eq!(
        (e.code, e.next_command()),
        (Code::NeedsHuman, Some("beleg_data.correct")),
        "{e:?}"
    );
    // Read without Kategorie, the case asks for one; the key answers it.
    let v = i.vorgang(&t, &m, &b).await;
    let open = |v: &Value, kind: &str| {
        let mut q = v["questions"].as_array().unwrap().iter();
        q.find(|q| q["state"] == "offen" && q["kind"] == kind).cloned()
    };
    let k = open(&v, "kategorie_waehlen").unwrap_or_else(|| panic!("{}", v["questions"]));
    let answer = json!({ "question_id": k["question_id"], "answer": "miete_mit_ust" });
    i.exec_als(key.clone(), &m, "question.answer", answer).await.unwrap();
    let v = i.vorgang(&t, &m, &b).await;
    let q = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["state"] == "offen" && q["kind"] == "asset_or_consumption");
    let q = q
        .cloned()
        .unwrap_or_else(|| panic!("no question: {} {} {}", v["state"], v["held"], v["questions"]));
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "consumption" }),
    )
    .await;
    let r = i.exec_als(key.clone(), &m, "buchung.record", record).await;
    assert!(r.as_ref().is_ok_and(|r| r["buchung_id"].is_string()), "{r:?}");
    i.ende().await;
}

/// A booking withdraws the open questions it answers, whichever way the case is booked: the capture
/// of an API key, a Buchung by hand. The Kategorie is answered by the Konto booked, a missing day of
/// the supply by the day booked. The question on the recipient no booking answers, with or without
/// Vorsteuer: that the supply was for the business stays the condition in every row and decides the
/// Aufwand without Vorsteuer, "nicht für uns" means no Aufwand, "für uns, Rechnung auf andere" asks
/// for the corrected invoice (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Falscher oder
/// ungenauer Rechnungsempfänger": row "keine deutsche Vorsteuer möglich", the first item below the
/// table, the table of answers; § 15 Abs. 1 Satz 1 UStG, Abschnitt 15.2b Abs. 1 UStAE). Questions
/// left from before are settled by the same rules with question.settle_booked: the Inhaber's, after
/// question.count_booked_open, bound to its digest; a question without a reading kind stays open.
#[tokio::test]
async fn slow_a_booking_withdraws_the_questions_it_answers() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("gebucht-fragen@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Buchen", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = Actor::ApiSchluessel {
        id: key["id"].as_str().unwrap().parse().unwrap(),
    };
    let open = async |b: &Value| -> Vec<String> {
        let v = i.vorgang(&t, &m, b).await;
        let q = v["questions"].as_array().unwrap().iter();
        let mut k: Vec<String> = q
            .filter(|q| q["state"] == "offen")
            .map(|q| q["kind"].as_str().unwrap().to_string())
            .collect();
        k.sort();
        k
    };
    // Above the Kleinbetrag limit, below the expense limit of an asset.
    let invoice = |n: &str, day: bool, recipient: &str| {
        let mut f = complete_invoice(n, "Bürobedarf und Papier", "240.00", Some("buerobedarf"));
        f["empfaenger"] = json!({ "wert": recipient, "zustand": "gelesen" });
        if !day {
            f.as_object_mut().unwrap().remove("leistungsdatum");
        }
        f
    };
    let capture = |b: &Value, n: &str| {
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": n,
            "rows": [{ "category": "buerobedarf", "netto": "240.00", "steuersatz": "19" }] } })
    };
    let by_hand = |b: &Value, vorsteuer: bool| {
        let debit = if vorsteuer {
            json!({ "konto": "6815", "side": "debit", "amount": "240.00", "steuerschluessel": "VST_19" })
        } else {
            json!({ "konto": "6815", "side": "debit", "amount": "285.60" })
        };
        json!({ "date": "2026-04-01", "text": "Bürobedarf", "belege": [b["beleg_id"]],
            "rows": [debit, { "konto": "3300", "side": "credit", "amount": "285.60" }] })
    };

    // The capture of an API key: the Kategorie and the day it states.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let k = i.beleg_ohne_kategorie(&t, &m, "GQ-1").await;
    assert_eq!(open(&k).await, ["kategorie_waehlen"]);
    let mut c = capture(&k, "GQ-1");
    c["belegdaten"]["rows"] = json!([{ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19" }]);
    let r = i.exec_als(key.clone(), &m, "buchung.record", c).await;
    assert!(r.as_ref().is_ok_and(|r| r["buchung_id"].is_string()), "{r:?}");
    assert!(open(&k).await.is_empty());
    let day = json!({ "outcome": "question", "kind": "missing_supply_date" });
    let d = i
        .beleg_mit(&t, &m, "GQ-2", invoice("GQ-2", false, "Muster GmbH"), day)
        .await;
    assert_eq!(open(&d).await, ["reading_question"]);
    let r = i.exec_als(key.clone(), &m, "buchung.record", capture(&d, "GQ-2")).await;
    assert!(r.as_ref().is_ok_and(|r| r["buchung_id"].is_string()), "{r:?}");
    assert!(open(&d).await.is_empty());

    // By hand: the Kategorie by the Konto; the recipient only without Vorsteuer.
    let other = json!({ "outcome": "question", "kind": "other_recipient" });
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let h = i.beleg_ohne_kategorie(&t, &m, "GQ-3").await;
    assert_eq!(open(&h).await, ["kategorie_waehlen"]);
    let mut p = by_hand(&h, true);
    p["rows"] = json!([{ "konto": "6815", "side": "debit", "amount": "100.00", "steuerschluessel": "VST_19" },
        { "konto": "3300", "side": "credit", "amount": "119.00" }]);
    i.ok(&t, &m, "buchung.post", p).await;
    assert!(open(&h).await.is_empty());
    let with = i
        .beleg_mit(&t, &m, "GQ-4", invoice("GQ-4", true, "Erika Beispiel"), other.clone())
        .await;
    assert_eq!(open(&with).await, ["empfaenger_weicht_ab"]);
    i.ok(&t, &m, "buchung.post", by_hand(&with, true)).await;
    assert_eq!(
        open(&with).await,
        ["empfaenger_weicht_ab"],
        "Vorsteuer booked: the check before the Voranmeldung"
    );
    let without = i
        .beleg_mit(&t, &m, "GQ-5", invoice("GQ-5", true, "Erika Beispiel"), other.clone())
        .await;
    assert_eq!(open(&without).await, ["empfaenger_weicht_ab"]);
    i.ok(&t, &m, "buchung.post", by_hand(&without, false)).await;
    assert_eq!(
        open(&without).await,
        ["empfaenger_weicht_ab"],
        "without Vorsteuer the answer still decides the Aufwand"
    );

    // Left open from before (withdrawn without a mark of the Buchung): settled by the same rules,
    // the Inhaber's, after the count and with its digest. An open question of an own invoice
    // without a reading kind (own_supply_date) stays open and is no error (the Voranmeldung check
    // own_supply_date_open waits for it).
    let mut db = i.admin().await;
    let reopen = "update rueckfrage set zustand = 'offen', beantwortet_am = null, bezug = bezug - 'withdrawn_by_buchung' - 'withdrawn_by'
                   where zustand = 'zurueckgezogen' and vorgang_id = any($1::uuid[])";
    let cases: Vec<String> = [&k, &d, &h]
        .iter()
        .map(|b| b["case_id"].as_str().unwrap().to_string())
        .collect();
    let n = sqlx::query(reopen)
        .bind(&cases)
        .execute(&mut db)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(n, 3);
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         select mandant_id, gen_random_uuid(), id, 'reading_question', '[\"confirm_supply_date\"]', 'offen', gebucht_am, '{\"own_supply_date\": true}'
           from vorgang where id = $1::uuid",
    )
    .bind(k["case_id"].as_str().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    let e = i
        .exec_als(key.clone(), &m, "question.settle_booked", json!({ "digest": "" }))
        .await
        .unwrap_err();
    assert_eq!(e.code, decuma_commands::Code::NotAllowed, "{e:?}");
    let settled = |r: &Value| -> Vec<(String, bool)> {
        let mut v: Vec<(String, bool)> = r["questions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| {
                (
                    q["kind"].as_str().unwrap().to_string(),
                    q["withdrawn"].as_bool().unwrap(),
                )
            })
            .collect();
        v.sort();
        v
    };
    let count = i.q(&t, &m, "question.count_booked_open", json!({})).await;
    let kind = |k: &str, reading: Option<&str>, withdrawn: bool, count: usize| json!({ "kind": k, "reading_kind": reading, "withdrawn": withdrawn, "count": count });
    assert_eq!(
        count["kinds"],
        json!([
            kind("kategorie_waehlen", None, true, 2),
            kind("reading_question", Some("missing_supply_date"), true, 1),
            kind("empfaenger_weicht_ab", None, false, 2),
            kind("reading_question", None, false, 1)
        ])
    );
    let digest = count["digest"].clone();
    let all = vec![
        ("empfaenger_weicht_ab".to_string(), false),
        ("empfaenger_weicht_ab".to_string(), false),
        ("kategorie_waehlen".to_string(), true),
        ("kategorie_waehlen".to_string(), true),
        ("reading_question".to_string(), false),
        ("reading_question".to_string(), true),
    ];
    let (s, dry) = i
        .post(
            "/v1/commands/question.settle_booked",
            &t,
            Some(&m),
            json!({ "payload": { "digest": digest }, "dry_run": true }),
        )
        .await;
    assert_eq!(s, 200, "{dry}");
    assert_eq!(settled(&dry["output"]), all, "{dry}");
    assert_eq!(
        open(&k).await,
        ["kategorie_waehlen", "reading_question"],
        "a dry run changes nothing"
    );
    // A selection other than the one shown withdraws nothing.
    let (s, r) = i
        .cmd(&t, &m, "question.settle_booked", json!({ "digest": "0".repeat(64) }))
        .await;
    assert_eq!(s, 409, "{r}");
    let r = i
        .ok(&t, &m, "question.settle_booked", json!({ "digest": digest }))
        .await;
    assert_eq!(settled(&r), all, "{r}");
    assert_eq!(open(&k).await, ["reading_question"]);
    for b in [&d, &h] {
        assert!(open(b).await.is_empty(), "{b}");
    }
    for b in [&with, &without] {
        assert_eq!(open(b).await, ["empfaenger_weicht_ab"]);
    }
    let count = i.q(&t, &m, "question.count_booked_open", json!({})).await;
    assert_eq!(
        count["kinds"],
        json!([
            kind("empfaenger_weicht_ab", None, false, 2),
            kind("reading_question", None, false, 1)
        ])
    );
    let r = i
        .ok(&t, &m, "question.settle_booked", json!({ "digest": count["digest"] }))
        .await;
    assert!(
        r["questions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|q| q["withdrawn"] == false),
        "{r}"
    );
    i.ende().await;
}

/// Review red tests (rev-settle): what a booking must not withdraw, and who may run the repair.
#[tokio::test]
async fn slow_review_settle_red() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("rev-settle@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let open = async |b: &Value| -> Vec<String> {
        let v = i.vorgang(&t, &m, b).await;
        let q = v["questions"].as_array().unwrap().iter();
        let mut k: Vec<String> = q
            .filter(|q| q["state"] == "offen")
            .map(|q| q["kind"].as_str().unwrap().to_string())
            .collect();
        k.sort();
        k
    };
    let invoice = |n: &str, day: bool, recipient: &str, kategorie: &str| {
        let mut f = complete_invoice(n, "Leistung", "240.00", Some(kategorie));
        f["empfaenger"] = json!({ "wert": recipient, "zustand": "gelesen" });
        if !day {
            f.as_object_mut().unwrap().remove("leistungsdatum");
        }
        f
    };
    let by_hand = |b: &Value, vorsteuer: bool| {
        let debit = if vorsteuer {
            json!({ "konto": "6815", "side": "debit", "amount": "240.00", "steuerschluessel": "VST_19" })
        } else {
            json!({ "konto": "6815", "side": "debit", "amount": "285.60" })
        };
        json!({ "date": "2026-04-01", "text": "Ausgabe", "belege": [b["beleg_id"]],
            "rows": [debit, { "konto": "3300", "side": "credit", "amount": "285.60" }] })
    };
    let mut failures: Vec<String> = vec![];

    // R2 (HIGH): a Bewirtung above 250 euro made out to someone else: the recipient decides the
    // Betriebsausgabenabzug also without Vorsteuer (kb rechnungsanforderungen-vorsteuer.md, table
    // "Wann der Empfänger auf dem Beleg rechtlich zählt", row "Bewirtung über 250 Euro": "auch ohne
    // Vorsteuer"; BMF 19.11.2025 Rn. 12). Booked gross, the question must stay open.
    let other = json!({ "outcome": "question", "kind": "other_recipient" });
    let bw = i
        .beleg_mit(
            &t,
            &m,
            "RV-2",
            invoice("RV-2", true, "Erika Beispiel", "bewirtung"),
            other.clone(),
        )
        .await;
    let before = open(&bw).await;
    if before.contains(&"empfaenger_weicht_ab".to_string()) {
        let r = i.cmd(&t, &m, "buchung.post", by_hand(&bw, false)).await;
        if r.0 != 200 {
            failures.push(format!("R2 setup: by-hand booking refused {r:?}"));
        } else if !open(&bw).await.contains(&"empfaenger_weicht_ab".to_string()) {
            failures.push(
                "R2: empfaenger_weicht_ab of a Bewirtung above 250 euro withdrawn by a booking without Vorsteuer"
                    .into(),
            );
        }
    } else {
        failures.push(format!("R2 setup: no recipient question opened: {before:?}"));
    }

    // R3 (MEDIUM): a Storno of the booking returns the case to the Eingang; the questions the
    // booking withdrew come back (or the case is without them and can be booked again unasked).
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let k = i.beleg_ohne_kategorie(&t, &m, "RV-3").await;
    assert_eq!(open(&k).await, ["kategorie_waehlen"]);
    let p = json!({ "date": "2026-04-01", "text": "Bürobedarf", "belege": [k["beleg_id"]],
        "rows": [{ "konto": "6815", "side": "debit", "amount": "100.00", "steuerschluessel": "VST_19" },
                 { "konto": "3300", "side": "credit", "amount": "119.00" }] });
    let g = i.ok(&t, &m, "buchung.post", p).await;
    assert!(open(&k).await.is_empty());
    let s = i
        .cmd(&t, &m, "buchung.storno", json!({ "buchung_id": g["buchung_id"] }))
        .await;
    if s.0 != 200 {
        failures.push(format!("R3 setup: storno refused {s:?}"));
    } else if open(&k).await != ["kategorie_waehlen"] {
        let v = i.vorgang(&t, &m, &k).await;
        failures.push(format!(
            "R3: after the Storno the case is '{}' and its kategorie_waehlen stays withdrawn",
            v["state"]
        ));
    }

    // R4 (MEDIUM): "Inhaber only": a team member with Verwalten is no Inhaber.
    let (team, _) = i
        .mitglied(&t, &m, "rev-settle-team@example.com", json!({ "verwalten": true }))
        .await;
    let r = i.cmd(&team, &m, "question.settle_booked", json!({})).await;
    if r.0 == 200 {
        failures.push("R4: a team member with Verwalten (not the Inhaber) ran question.settle_booked".into());
    }

    assert!(failures.is_empty(), "{failures:#?}");
    i.ende().await;
}

/// Bookings by hand that cannot hold a thing bought, or that a person's Regel names, run alone: a person's
/// Regel posting depreciation and rent, an API key's payroll journal; a program's 2,600.00 on Bürobedarf without any
/// Beleg still asks (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem Wirtschaftsgut bei laufenden
/// Ausgaben"; the Konten that can take one: those of an Ausgabe-Kategorie and § 275 Abs. 2 Nr. 5 and 8 HGB, kb
/// accounting/kontenrahmen-skr04.md).
#[tokio::test]
async fn slow_bookings_by_hand_of_wages_depreciation_and_a_persons_regel_run_alone() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("von-hand@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    for column in ["regel", "agent"] {
        i.ok(
            &t,
            &m,
            "approval_policy.set_cell",
            json!({ "approval_class": "ledger_write", "column": column, "entscheidung": "darf_allein" }),
        )
        .await;
    }
    let post = async |n: &str, konto: &str, amount: &str| {
        let b = i
            .beleg_gelesen(&t, &m, n, complete_invoice(n, "Monatsbuchung", "10.00", None))
            .await;
        json!({ "date": "2026-04-30", "text": "Monatsbuchung", "belege": [b["beleg_id"]], "rows": [
            { "konto": konto, "side": "debit", "amount": amount }, { "konto": "1800", "side": "credit", "amount": amount }] })
    };
    let rule = json!({ "rule": { "name": "Monat", "kind": "automatisierung", "trigger": "case.ready",
        "action": { "command": "buchung.post", "payload": { "rows": [{ "konto": "6220" }, { "konto": "6310" }] } } } });
    let hers = i.ok(&t, &m, "rule.create", rule).await;
    let hers = Actor::Regel {
        id: hers["rule_id"].as_str().unwrap().parse().unwrap(),
    };
    for konto in ["6220", "6310"] {
        let r = i
            .exec_als(
                hers.clone(),
                &m,
                "buchung.post",
                post(&format!("BH-{konto}"), konto, "1200.00").await,
            )
            .await;
        assert!(r.is_ok(), "{konto}: {r:?}");
    }
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Lohn", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = Actor::ApiSchluessel {
        id: key["id"].as_str().unwrap().parse().unwrap(),
    };
    let r = i
        .exec_als(key, &m, "buchung.post", post("BH-6020", "6020", "3000.00").await)
        .await;
    assert!(r.is_ok(), "{r:?}");
    let e = i
        .exec_als(
            Actor::Agent {
                id: Uuid::new_v4(),
                on_behalf_of: None,
                without_payroll: false,
            },
            &m,
            "buchung.post",
            post("BH-6815", "6815", "2600.00").await,
        )
        .await
        .unwrap_err();
    assert!(
        e.code == Code::NeedsHuman && e.message.contains("may be an asset"),
        "{e:?}"
    );
    i.ende().await;
}

/// The amount limit of decisions for the person counts per Beleg (D-414 (8)): a key with the class
/// decision that splits one Beleg into Buchungen under the limit each decides the first part alone;
/// the second one brings the Beleg above the limit and stays the person's, named with the limit.
#[tokio::test]
async fn slow_a_key_splitting_one_beleg_stays_under_the_limit_only_once() {
    let i = start().await;
    let (t, m) = i.gmbh("geteilt@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write", "decision"] }),
        )
        .await;
    let key = Actor::ApiSchluessel {
        id: key["id"].as_str().unwrap().parse().unwrap(),
    };
    let b = i
        .beleg_gelesen(&t, &m, "BH-1", complete_invoice("BH-1", "Monatsbuchung", "10.00", None))
        .await;
    let post = |amount: &str| {
        json!({ "date": "2026-04-30", "text": "Büro", "belege": [b["beleg_id"]], "rows": [
            { "konto": "6815", "side": "debit", "amount": amount }, { "konto": "1800", "side": "credit", "amount": amount }] })
    };
    let r = i.exec_als(key.clone(), &m, "buchung.post", post("900.00")).await;
    assert!(r.is_ok(), "the first part is under the limit: {r:?}");
    let e = i.exec_als(key, &m, "buchung.post", post("900.00")).await.unwrap_err();
    assert!(
        e.code == decuma_commands::Code::NeedsHuman && e.message.contains("1,800.00") && e.message.contains("1,000.00"),
        "{e:?}"
    );
    i.ende().await;
}

/// Whether a line is an asset only a person states: a program neither answers nor withdraws the question
/// nor books past it on any way, also where no question is open yet (a Beleg read without Kategorie)
/// and after the person answered that it is one; after her other answer it records the proposal
/// (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem Wirtschaftsgut bei laufenden
/// Ausgaben": "die Antwort 'nur Verbrauch' ist die Angabe der Person", "Eine Kategorie, die ein
/// Programm gewählt hat, zählt nicht").
#[tokio::test]
async fn slow_a_program_neither_answers_nor_books_past_the_question_about_an_asset() {
    use decuma_commands::Code;
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("programm@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        json!({ "approval_class": "ledger_write", "column": "regel", "entscheidung": "darf_allein" }),
    )
    .await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let refused = async |command: &str, p: Value, next: &str| {
        let e = i.exec_als(agent.clone(), &m, command, p).await.unwrap_err();
        assert_eq!(
            (e.code, e.next_command()),
            (Code::NeedsHuman, Some(next)),
            "{command}: {e:?}"
        );
    };
    let question = async |b: &Value| {
        let v = i.vorgang(&t, &m, b).await;
        let q = v["questions"].as_array().unwrap().iter();
        let mut q = q.filter(|q| q["state"] == "offen" && q["kind"] == "asset_or_consumption");
        q.next().cloned().unwrap_or(Value::Null)
    };
    let capture = |n: &str, b: &Value, rows: &[&str]| {
        let rows: Vec<Value> = rows
            .iter()
            .map(|net| json!({ "category": "buerobedarf", "netto": net, "steuersatz": "19" }))
            .collect();
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung",
            "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": n, "rows": rows } })
    };
    let by_hand = |b: &Value| {
        json!({ "date": "2026-04-01", "text": "Bürobedarf", "belege": [b["beleg_id"]], "rows": [
            { "konto": "6815", "side": "debit", "amount": "2600.00" }, { "konto": "1800", "side": "credit", "amount": "2600.00" }] })
    };
    let read = async |n: &str, text: &str, k: Option<&str>| {
        i.beleg_gelesen(&t, &m, n, complete_invoice(n, text, "2600.00", k))
            .await
    };
    // The question is open: answered it stays open with the answer as its proposal.
    let b = read("PR-1", "Papier", Some("buerobedarf")).await;
    let q = question(&b).await;
    let a = json!({ "question_id": q["question_id"], "answer": "consumption" });
    let a = i.exec_als(agent.clone(), &m, "question.answer", a).await.unwrap();
    assert_eq!(
        (&a["state"], &a["buchung_id"]),
        (&json!("rueckfrage"), &Value::Null),
        "{a}"
    );
    let now = question(&b).await;
    assert_eq!(
        (&now["question_id"], &now["proposed_answer"]),
        (&q["question_id"], &json!("consumption")),
        "{now}"
    );
    refused(
        "question.withdraw",
        json!({ "question_id": q["question_id"] }),
        "question.answer",
    )
    .await;
    refused("buchung.record", capture("PR-1", &b, &["2600.00"]), "question.answer").await;
    refused("buchung.post", by_hand(&b), "question.answer").await;
    // The person's answer: the program records what it is about, nothing dearer.
    i.no_asset(&t, &m, &b, "consumption").await;
    let dearer = capture("PR-1", &b, &["2600.00", "300.00"]);
    refused("buchung.record", dearer, "beleg_data.correct").await;
    let r = i
        .exec_als(agent.clone(), &m, "buchung.record", capture("PR-1", &b, &["2600.00"]))
        .await;
    let r = r.unwrap();
    assert!(r["buchung_id"].is_string(), "{r}");
    // A correction keeps what is booked, and brings in no new line.
    let correct = |neu: Value| json!({ "buchung_id": r["buchung_id"], "neu": { "erfassung": neu } });
    let mut e = capture("PR-1", &b, &["2700.00"]);
    refused("buchung.correct", correct(e.clone()), "beleg_data.correct").await;
    e = capture("PR-1", &b, &["2600.00"]);
    e["text"] = json!("Papier");
    i.exec_als(agent.clone(), &m, "buchung.correct", correct(e))
        .await
        .unwrap();
    // Read without a Kategorie no question is open: neither the line, nor its split, nor the row by hand.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let b = read("PR-2", "Schreibtisch", None).await;
    assert!(question(&b).await.is_null());
    refused(
        "buchung.record",
        capture("PR-2", &b, &["2600.00"]),
        "beleg_data.correct",
    )
    .await;
    let split = capture("PR-2", &b, &["240.00"; 10]);
    refused("buchung.record", split, "beleg_data.correct").await;
    refused("buchung.post", by_hand(&b), "buchung.record").await;
    // The next step it names opens the question; the person says it is an asset: no expense.
    let d = capture("PR-2", &b, &["2600.00"])["belegdaten"].clone();
    let v = i.vorgang(&t, &m, &b).await;
    for q in v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| q["state"] == "offen")
    {
        i.ok(&t, &m, "question.withdraw", json!({ "question_id": q["question_id"] }))
            .await;
    }
    let c = json!({ "beleg_id": b["beleg_id"], "belegdaten": d });
    i.exec_als(agent.clone(), &m, "beleg_data.correct", c).await.unwrap();
    let a = json!({ "question_id": question(&b).await["question_id"], "answer": "asset" });
    i.ok(&t, &m, "question.answer", a).await;
    refused("buchung.record", capture("PR-2", &b, &["2600.00"]), "buchung.record").await;
    let mut other = capture("PR-2", &b, &["2600.00"]);
    other["belegdaten"]["rows"][0]["category"] = json!("beratung");
    refused("buchung.record", other, "buchung.record").await;
    // A Regel that names the Kategorie books none of it: it waits for the person's confirmation.
    let b = read("PR-3", "Papier", Some("buerobedarf")).await;
    i.no_asset(&t, &m, &b, "consumption").await;
    let mut e = i.vorgang(&t, &m, &b).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-04-01");
    e["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e).await;
    let draft = json!({ "case_id": b["case_id"] });
    let r = i.q(&t, &m, "rule.draft_from_case", draft).await;
    let r = i.ok(&t, &m, "rule.create", json!({ "rule": r["rule"] })).await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": r["rule_id"] })).await;
    i.zustellen().await;
    let b = read("PR-4", "Schreibtisch", None).await;
    i.zustellen().await;
    assert_ne!(i.vorgang(&t, &m, &b).await["state"], "gebucht");
    let l = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    assert_eq!(l["rows"].as_array().unwrap().len(), 1, "{l}");
    i.ende().await;
}

/// A question about an asset does not outlive the proposal it is about: a Beleg that turns out to be
/// an own invoice has none (its answer would give an expense with Vorsteuer), and the answer after a
/// correction follows the findings of the corrected record.
#[tokio::test]
async fn slow_the_question_about_an_asset_follows_the_belegdaten() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("wechselt@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "FB-1",
            complete_invoice("FB-1", "Papier", "500.00", Some("buerobedarf")),
        )
        .await;
    let open = async |b: &Value| {
        let v = i.vorgang(&t, &m, b).await;
        let q = v["questions"].as_array().unwrap().iter();
        q.filter(|q| q["state"] == "offen").cloned().collect::<Vec<Value>>()
    };
    let q = open(&b).await;
    assert_eq!(q[0]["kind"], "asset_or_consumption");
    // Corrected to an own invoice while the question is open.
    let d = json!({ "belegart": "rechnung", "issuer": "Muster GmbH", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnungsnummer": "FB-1", "empfaenger": "Kunde AG", "rows": [{ "category": "buerobedarf", "netto": "500.00", "steuersatz": "19", "steuer": "95.00" }] });
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": d }),
    )
    .await;
    let a = json!({ "question_id": q[0]["question_id"], "answer": "consumption" });
    let a = i.ok(&t, &m, "question.answer", a).await;
    let v = i.vorgang(&t, &m, &b).await;
    let keys = v["proposal"]["erfassung"]["belegdaten"]["rows"].to_string();
    assert!(!keys.contains("buerobedarf"), "{a} {v}");
    i.ende().await;
}

/// A Beleg that only the name of the natural person connects with the business is never booked
/// without her (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Natürliche Person als Mandant",
/// "Für sein Unternehmen"; catalog re-eingang-046): no question about the recipient, an Agent that
/// may book alone is refused, a Regel's booking waits for her confirmation; with the name of her
/// Betrieb, or after a correction by a program, as before.
#[tokio::test]
async fn slow_a_beleg_with_only_the_persons_name_is_booked_by_a_person() {
    let i = start().await;
    let p = json!({ "display_name": "Mia Muster", "mandantenart": "natuerliche_person", "persons": [{ "first_name": "Mia", "last_name": "Muster" }] });
    let (t, m) = i.mandant("mia@example.com", p).await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "street": "Musterallee 3", "postal_code": "12345", "city": "Musterstadt" }),
    )
    .await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        json!({ "approval_class": "ledger_write", "column": "regel", "entscheidung": "darf_allein" }),
    )
    .await;
    let deliver = async |n: &str, name: &str| {
        let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
        let mut x = complete_invoice(n, "Papier", "240.00", Some("buerobedarf"));
        x["empfaenger"] = f(name);
        x["empfaenger_anschrift"] = f("Musterallee 3, 12345 Musterstadt");
        let other = json!({ "outcome": "question", "kind": "other_recipient" });
        let b = i.beleg_mit(&t, &m, n, x, other).await;
        let v = i.vorgang(&t, &m, &b).await;
        assert!(v["questions"].as_array().unwrap().is_empty(), "{n}: {v}");
        let mut e = v["proposal"]["erfassung"].clone();
        e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-04-01");
        e["paid"] = json!("noch_offen");
        (b, e)
    };
    let (added, e0) = deliver("MM-0", "Mia Muster").await;
    let (b, e) = deliver("MM-1", "Mia Muster").await;
    let r = i.exec_als(agent.clone(), &m, "buchung.record", e.clone()).await;
    assert_eq!(r.unwrap_err().code, decuma_commands::Code::NeedsHuman);
    // Neither without the recipient in the capture, nor after its own correction of the Belegdaten.
    let mut other = e.clone();
    other["belegdaten"]["empfaenger"] = Value::Null;
    let r = i.exec_als(agent.clone(), &m, "buchung.record", other).await;
    assert_eq!(r.unwrap_err().code, decuma_commands::Code::NeedsHuman);
    let mut d = e["belegdaten"].clone();
    d["empfaenger"] = json!("Muster e. K.");
    let c = json!({ "beleg_id": b["beleg_id"], "belegdaten": d });
    i.exec_als(agent.clone(), &m, "beleg_data.correct", c).await.unwrap();
    let mut other = e.clone();
    other["belegdaten"]["empfaenger"] = json!("Muster e. K.");
    let r = i.exec_als(agent.clone(), &m, "buchung.record", other).await;
    assert_eq!(r.unwrap_err().code, decuma_commands::Code::NeedsHuman);
    assert_eq!(i.kz(&t, &m, "ustva-2026-04", "66").await, None);
    // Unbooked it is in the list before the Voranmeldung.
    let open = json!({ "filter": { "state": ["rueckfrage", "neu", "gelesen", "vorgeschlagen"] } });
    let l = i.q(&t, &m, "inbox.list", open).await.to_string();
    assert!(l.contains(b["case_id"].as_str().unwrap()), "{l}");
    let r = i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(i.kz(&t, &m, "ustva-2026-04", "66").await.as_deref(), Some("45.6"));
    // Nor by adding another such Beleg to the Buchung, read before it, and correcting it to that Beleg,
    // whose case is closed.
    let a = json!({ "beleg_id": added["beleg_id"], "buchung_id": r["buchung_id"] });
    i.exec_als(agent.clone(), &m, "beleg.assign", a).await.unwrap();
    let c = json!({ "buchung_id": r["buchung_id"], "neu": { "erfassung": e0 } });
    let r = i.exec_als(agent.clone(), &m, "buchung.correct", c).await;
    assert_eq!(r.unwrap_err().code, decuma_commands::Code::Conflict);
    i.zustellen().await;
    // A Regel: its booking waits as a confirmation, which the person gives.
    let draft = json!({ "case_id": b["case_id"] });
    let r = i.q(&t, &m, "rule.draft_from_case", draft).await;
    let r = i.ok(&t, &m, "rule.create", json!({ "rule": r["rule"] })).await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": r["rule_id"] })).await;
    let (b, _) = deliver("MM-2", "Mia Muster").await;
    assert_ne!(i.vorgang(&t, &m, &b).await["state"], "gebucht");
    let l = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    let c = &l["rows"][0]["bestaetigung_id"];
    assert!(c.is_string(), "{l}");
    i.ok(&t, &m, "confirmation.accept", json!({ "bestaetigung_id": c }))
        .await;
    assert_eq!(i.vorgang(&t, &m, &b).await["state"], "gebucht");
    // The Betrieb beside the name is a sign of the business: the Regel books alone.
    let (b, _) = deliver("MM-3", "Mia Muster, Muster e. K.").await;
    assert_eq!(i.vorgang(&t, &m, &b).await["posted_by"]["kind"], "regel");
    i.ende().await;
}

/// The answer how to book an invoice without a time of the supply reaches the proposal that waits in
/// the question about an asset: waiting for a correction stays waiting.
#[tokio::test]
async fn slow_the_choice_of_an_earlier_question_stays_in_the_proposal_that_waits() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("wartet@example.com").await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let felder = json!({ "belegart": f("rechnung"), "aussteller": f("Energie Muster AG"), "belegdatum": f("2026-04-01"),
        "rechnungsnummer": f("WT-1"), "brutto": f("595.00"), "leistung": f("Bürostuhl"), "empfaenger": f("Muster GmbH"),
        "zeilen": [{ "kategorie": f("buerobedarf"), "netto": f("500.00"), "steuersatz": f("19"), "steuer": f("95.00"), "brutto": f("595.00") }] });
    let b = i
        .beleg_mit(
            &t,
            &m,
            "WT-1",
            felder,
            json!({ "outcome": "question", "kind": "missing_supply_date" }),
        )
        .await;
    for (kind, code) in [
        ("reading_question", "wait_for_amendment"),
        ("asset_or_consumption", "consumption"),
    ] {
        let v = i.vorgang(&t, &m, &b).await;
        let q = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["state"] == "offen")
            .cloned();
        let q = q.unwrap_or_else(|| panic!("{v}"));
        assert_eq!(q["kind"], kind, "{v}");
        i.ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": code }),
        )
        .await;
    }
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(v["proposal"]["erfassung"]["wait_for_amendment"], true, "{v}");
    i.ende().await;
}

/// A gating flag of the reading holds every capture of the Beleg in one place (ADR 0039; review
/// fix36 H3): buchung.record of the stored Vorschlag is refused, an unrelated answer keeps the
/// answer and books nothing; once the person confirmed the Belegdaten, it books.
#[tokio::test]
async fn slow_a_gating_flag_holds_every_capture_until_the_person_checked_the_beleg() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("flag-halt@example.com").await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let felder = |n: &str| {
        json!({ "belegart": f("rechnung"), "aussteller": f("Energie Muster AG"), "belegdatum": f("2026-03-30"),
        "leistungsdatum": f("2026-03-30"), "rechnungsnummer": f(n), "brutto": f("119.00"), "leistung": f("Bürobedarf"),
        "zeilen": [{ "kategorie": f("buerobedarf"), "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") }] })
    };
    let b = i
        .beleg_mit(&t, &m, "FH-1", felder("FH-1"), flags(&["image_part_differs"]))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    let (s, r) = i.cmd(&t, &m, "buchung.record", e.clone()).await;
    assert_eq!(s, 422, "{r}");
    // The capture's own Rückfrage, answered: the answer holds, nothing is booked.
    let mut f2 = felder("FH-2");
    f2["empfaenger"] = f("Erika Beispiel");
    let b2 = i
        .beleg_mit(
            &t,
            &m,
            "FH-2",
            f2,
            json!({ "outcome": "question", "kind": "other_recipient", "flags": [{ "code": "image_part_differs" }] }),
        )
        .await;
    let v2 = i.vorgang(&t, &m, &b2).await;
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v2["questions"][0]["question_id"], "answer": "for_us" }),
        )
        .await;
    assert!(a["buchung_id"].is_null(), "{a}");
    // Checked: the same capture books.
    let mut d = v["proposal"]["erfassung"]["belegdaten"].clone();
    d["rows"][0]["category"] = json!("buerobedarf");
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": d }),
    )
    .await;
    let r = i.ok(&t, &m, "buchung.record", e).await;
    assert!(r["buchung_id"].is_string(), "{r}");
    // A handwritten amount: checking the Belegdaten is not enough, the person answers who changed
    // it and why (kb hinweise-beim-lesen-eines-belegs.md, re-lesen-007).
    let b3 = i
        .beleg_mit(
            &t,
            &m,
            "FH-3",
            felder("FH-3"),
            json!({ "outcome": "flagged", "flags": [{ "code": "handwritten_addition", "field": "brutto" }] }),
        )
        .await;
    let v3 = i.vorgang(&t, &m, &b3).await;
    let mut e3 = v3["proposal"]["erfassung"].clone();
    e3["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b3["beleg_id"], "belegdaten": e3["belegdaten"] }),
    )
    .await;
    let (s, r) = i.cmd(&t, &m, "buchung.record", e3.clone()).await;
    assert_eq!(s, 422, "{r}");
    let q = v3["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["choices"].to_string().contains("tip_for_staff"))
        .unwrap_or_else(|| panic!("{v3}"));
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "recipient_or_unknown" }),
        )
        .await;
    assert!(codes_of(&a).contains(&"recipient_or_unknown".to_string()), "{a}");
    i.ok(&t, &m, "buchung.record", e3).await;
    i.ende().await;
}

/// A correction by an automated Actor (here an Agent the policy lets write alone) is applied but
/// lifts no reading hold: the check exists so that a person looks at the Beleg (kb buchfuehrung/
/// hinweise-beim-lesen-eines-belegs.md, table, "Person bestätigt oder berichtigt die Belegdaten";
/// ADR 0039). `hold_needs_person` says so; the same correction by the person releases the hold.
async fn agent_darf_buchen(i: &I, t: &str, m: &str) -> Actor {
    i.ok(
        t,
        m,
        "approval_policy.set_cell",
        json!({ "approval_class": "ledger_write", "column": "agent", "entscheidung": "darf_allein" }),
    )
    .await;
    Actor::Agent {
        id: Uuid::new_v4(),
        on_behalf_of: None,
        without_payroll: false,
    }
}

#[tokio::test]
async fn slow_an_agent_correction_leaves_an_image_part_differs_hold() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("hold-bild@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let b = i
        .beleg_mit(&t, &m, "HP-1", buerobedarf("HP-1"), flags(&["image_part_differs"]))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    let korrektur = json!({ "beleg_id": b["beleg_id"], "belegdaten": e["belegdaten"] });
    let r = i
        .exec_als(agent, &m, "beleg_data.correct", korrektur.clone())
        .await
        .unwrap();
    assert!(codes(&r).contains(&"hold_needs_person".to_string()), "{r}");
    assert_eq!(i.cmd(&t, &m, "buchung.record", e.clone()).await.0, 422);
    i.ok(&t, &m, "beleg_data.correct", korrektur).await;
    i.ok(&t, &m, "buchung.record", e).await;
    i.ende().await;
}

/// beleg_data.correct with only the fields to change (a correction names what was wrong): a field
/// left out keeps its recorded value and its state, `clear` removes one, the lines count as a whole;
/// the record before stays readable. On a booked Beleg the Korrektur keeps the capture the same way.
#[tokio::test]
async fn slow_a_partial_correction_keeps_what_it_does_not_name() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("teil-korrektur@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let mut read = buerobedarf("TK-1");
    read["aussteller"]["zustand"] = json!("bitte_pruefen");
    read["aussteller_anschrift"] = json!({ "wert": "Musterweg 1, 12345 Musterstadt", "zustand": "gelesen" });
    read["supply_from"] = json!({ "wert": "2026-03-01", "zustand": "gelesen" });
    read["supply_to"] = json!({ "wert": "2026-03-30", "zustand": "gelesen" });
    read["corrects_invoice_number"] = json!({ "wert": "TK-0", "zustand": "gelesen" });
    let b = i.beleg_gelesen(&t, &m, "TK-1", read).await;
    let lesen = || i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] }));
    let correct = |d: Value| json!({ "beleg_id": b["beleg_id"], "belegdaten": d });
    let before = lesen().await["belegdaten"]["felder"].clone();
    // A program names one field.
    i.exec_als(
        agent.clone(),
        &m,
        "beleg_data.correct",
        correct(json!({ "rechnungsnummer": "TK-1A" })),
    )
    .await
    .unwrap();
    let mut expected = before.clone();
    expected["rechnungsnummer"]["wert"] = json!("TK-1A");
    let r = lesen().await;
    assert_eq!(
        r["belegdaten"]["felder"], expected,
        "the rest as read, the unsure issuer still to check"
    );
    assert_eq!(r["history"][1]["felder"], before, "the record before stays readable");
    assert_eq!(
        (
            &r["belegdaten"]["origin"]["rechnungsnummer"]["source"],
            &r["belegdaten"]["origin"]["aussteller"]["source"]
        ),
        (&json!("person"), &json!("port")),
        "{r}"
    );
    // Null is not given (the stored proposals carry it); the same day as recorded keeps the period.
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        correct(json!({ "issuer": "Papier Muster KG", "rechnungsnummer": null, "leistungsdatum": "2026-03-30", "rows": [] })),
    )
    .await;
    expected["aussteller"]["zustand"] = json!("gelesen");
    assert_eq!(lesen().await["belegdaten"]["felder"], expected);
    // A line that names no amount keeps the recorded ones.
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        correct(json!({ "rows": [{ "category": "software_inland" }] })),
    )
    .await;
    expected["zeilen"][0]["kategorie"]["wert"] = json!("software_inland");
    assert_eq!(lesen().await["belegdaten"]["felder"], expected);
    // Another day replaces the recorded period; amounts given without a total replace the total.
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        correct(json!({ "leistungsdatum": "2026-03-20", "rows": [{ "category": "buerobedarf", "brutto": "238.00", "steuersatz": "19" }] })),
    )
    .await;
    let f = lesen().await["belegdaten"]["felder"].clone();
    assert!(
        f["supply_to"].is_null() && f["supply_from"].is_null() && f["brutto"].is_null(),
        "{f}"
    );
    assert_eq!(
        (
            f["zeilen"].as_array().unwrap().len(),
            &f["zeilen"][0]["netto"],
            &f["rechnungsnummer"]["wert"]
        ),
        (1, &Value::Null, &json!("TK-1A")),
        "{f}"
    );
    // Explicitly removed; a field cannot be given and removed, an unknown name is refused.
    let clear = |d: Value, c: Value| json!({ "beleg_id": b["beleg_id"], "belegdaten": d, "clear": c });
    for x in [
        clear(json!({ "rechnungsnummer": "TK-2" }), json!(["rechnungsnummer"])),
        clear(json!({}), json!(["number"])),
    ] {
        let (s, r) = i.cmd(&t, &m, "beleg_data.correct", x).await;
        assert_eq!(s, 422, "{r}");
    }
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        clear(
            json!({}),
            json!(["rechnungsnummer", "issuer_postal_address", "leistungsdatum"]),
        ),
    )
    .await;
    let r = lesen().await;
    let f = &r["belegdaten"]["felder"];
    assert!(
        f["rechnungsnummer"].is_null() && f["aussteller_anschrift"].is_null() && f["leistungsdatum"].is_null(),
        "{f}"
    );
    assert_eq!(f["aussteller"]["wert"], "Papier Muster KG");
    assert_eq!(r["history"][1]["felder"]["rechnungsnummer"]["wert"], "TK-1A");

    // Booked: the Korrektur keeps the capture (day of receipt, cost center and the like) and the record.
    let b = i.beleg_gelesen(&t, &m, "TK-3", buerobedarf("TK-3")).await;
    let mut e = i.vorgang(&t, &m, &b).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-04-01");
    e["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e).await;
    let partial = |d: Value| json!({ "beleg_id": b["beleg_id"], "belegdaten": d, "korrektur_buchen": true });
    let captured = |r: &Value| {
        let id: Uuid = r["buchung_id"].as_str().unwrap().parse().unwrap();
        let i = &i;
        async move {
            sqlx::query_scalar::<_, Value>("select erfassung->'belegdaten' from buchung where id = $1")
                .bind(id)
                .fetch_one(&mut i.admin().await)
                .await
                .unwrap()
        }
    };
    let r = i
        .ok(
            &t,
            &m,
            "beleg_data.correct",
            partial(json!({ "rechnungsnummer": "TK-3A" })),
        )
        .await;
    let c = captured(&r).await;
    assert_eq!(
        (
            &c["rechnungsnummer"],
            &c["issuer"],
            &c["rechnung_erhalten_am"],
            &c["rows"][0]["brutto"]
        ),
        (
            &json!("TK-3A"),
            &json!("Papier Muster KG"),
            &json!("2026-04-01"),
            &json!("119.00")
        ),
        "{c}"
    );
    // A program corrects the amounts only.
    let r = i
        .exec_als(
            agent,
            &m,
            "beleg_data.correct",
            partial(json!({ "rows": [{ "category": "buerobedarf", "netto": "200.00", "steuersatz": "19" }] })),
        )
        .await
        .unwrap();
    let c = captured(&r).await;
    assert_eq!(
        (
            &c["rechnungsnummer"],
            &c["issuer"],
            &c["rechnung_erhalten_am"],
            &c["brutto"]
        ),
        (
            &json!("TK-3A"),
            &json!("Papier Muster KG"),
            &json!("2026-04-01"),
            &Value::Null
        ),
        "{c}"
    );
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_eq!(bu["soll"], "238.00", "{bu}");
    let l = i.q(&t, &m, "incoming_invoice.list", json!({})).await;
    let z = l["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["beleg_id"] == b["beleg_id"])
        .unwrap();
    assert_eq!(
        (&z["rechnungsnummer"], &z["supplier"], &z["brutto"]),
        (&json!("TK-3A"), &json!("Papier Muster KG"), &json!("238.00")),
        "{z}"
    );
    // A total alone that the recorded lines do not make is refused: the Korrektur would book the
    // lines, not the total. A total they make is a correction like any other.
    let (s, r) = i
        .cmd(&t, &m, "beleg_data.correct", partial(json!({ "brutto": "191.00" })))
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Zeilen"), "{r}");
    let r = i
        .ok(&t, &m, "beleg_data.correct", partial(json!({ "brutto": "238.00" })))
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_eq!(bu["soll"], "238.00", "{bu}");
    i.ende().await;
}

/// re-lesen-015 nr 2: a program's answer who changed the amount is kept and logged, the Beleg stays
/// held; a person's answer alone releases it (no beleg_data.correct beside it).
#[tokio::test]
async fn slow_an_agent_correction_leaves_a_handwritten_amount_hold() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("hold-hand@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let b = i
        .beleg_mit(
            &t,
            &m,
            "HP-2",
            buerobedarf("HP-2"),
            json!({ "outcome": "flagged", "flags": [{ "code": "handwritten_addition", "field": "brutto" }] }),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let frage = |v: &Value| {
        v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["choices"].to_string().contains("tip_for_staff"))
            .unwrap()
            .clone()
    };
    let antwort = json!({ "question_id": frage(&v)["question_id"], "answer": "tip_for_staff" });
    let mut e = v["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    let korrektur = json!({ "beleg_id": b["beleg_id"], "belegdaten": e["belegdaten"] });
    for (c, p) in [("question.answer", antwort.clone()), ("beleg_data.correct", korrektur)] {
        let r = i.exec_als(agent.clone(), &m, c, p).await.unwrap();
        assert!(codes(&r).contains(&"hold_needs_person".to_string()), "{c}: {r}");
        assert_eq!(i.cmd(&t, &m, "buchung.record", e.clone()).await.0, 422, "{c}");
    }
    let q = frage(&i.vorgang(&t, &m, &b).await);
    assert_eq!(
        (q["state"].as_str(), q["proposed_answer"].as_str()),
        (Some("offen"), Some("tip_for_staff")),
        "{q}"
    );
    i.ok(&t, &m, "question.answer", antwort).await;
    i.ok(&t, &m, "buchung.record", e).await;
    // The log keeps the program's answer and the person's apart.
    let mut db = i.admin().await;
    let wer: Vec<String> = sqlx::query_scalar(
        "select actor->>'kind' from command_log where command = 'question.answer' and payload->>'answer' = 'tip_for_staff' order by seq",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(wer, ["agent", "human"]);
    i.ende().await;
}

/// re-lesen-023: a printed tip lifts a bill that names no recipient over the limit. A typed name releases nothing
/// (number 3); "not on it" books it whole as not deductible without Vorsteuer until the corrected bill is there (2),
/// "on it" by the normal rules (1), a corrected document too, from the day it arrived (4).
#[tokio::test]
async fn slow_a_typed_recipient_does_not_release_a_bill_over_the_limit_by_its_tip() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("trinkgeld-name@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let bill = async |n: &str| {
        let z = |netto: &str, satz: &str, steuer: &str, brutto: &str| json!({ "kategorie": f("bewirtung"), "netto": f(netto), "steuersatz": f(satz), "steuer": f(steuer), "brutto": f(brutto) });
        let felder = json!({ "belegart": f("bewirtung_beleg"), "aussteller": f(&format!("Gasthaus {n}")), "belegdatum": f("2026-03-12"), "leistungsdatum": f("2026-03-12"),
            "rechnungsnummer": f(n), "brutto": f("260.00"), "leistung": f("Speisen und Getränke"), "tip": f("11.90"), "tip_evidence": f("printed"),
            "occasion": f("Projektbesprechung"), "participants": f("Erika Muster, Max Beispiel"),
            "zeilen": [z("209.63", "7", "14.67", "224.30"), z("20.00", "19", "3.80", "23.80")] });
        i.beleg_mit(&t, &m, n, felder, json!({ "outcome": "filled" })).await
    };
    let daten = async |b: &Value| {
        let mut e = i.vorgang(&t, &m, b).await["proposal"]["erfassung"].clone();
        e["paid"] = json!("noch_offen");
        e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-12");
        e
    };
    let konto = async |nr: &str| {
        let mut db = i.admin().await;
        sqlx::query_scalar::<_, rust_decimal::Decimal>(
            "select coalesce(sum(case when l.seite = 'soll' then l.betrag else -l.betrag end), 0) from buchungszeile l where l.konto = $1",
        )
        .bind(nr)
        .fetch_one(&mut db)
        .await
        .unwrap()
        .normalize()
        .to_string()
    };
    let antwort = async |b: &Value, code: &str, inputs: Value| {
        let v = i.vorgang(&t, &m, b).await;
        let q = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["choices"].to_string().contains("name_on_invoice"))
            .unwrap_or_else(|| panic!("{v}"))["question_id"]
            .clone();
        i.ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q, "answer": code, "inputs": inputs }),
        )
        .await
    };
    // 3: typed, corrected, posted by hand: held.
    let b = bill("TG-1").await;
    let mut e = daten(&b).await;
    e["belegdaten"]["empfaenger"] = json!("Muster GmbH");
    e["belegdaten"]["recipient_postal_address"] = json!("Musterstraße 1, 12345 Musterstadt");
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": e["belegdaten"] }),
    )
    .await;
    let (s, r) = i.cmd(&t, &m, "buchung.record", e.clone()).await;
    assert!(
        s == 422 && r["next_step"].as_str().unwrap().contains("Steht euer Name"),
        "{r}"
    );
    // 1
    antwort(&b, "name_on_invoice", json!([])).await;
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(i.kz(&t, &m, "ustva-2026-03", "66").await.as_deref(), Some("18.47"));
    assert_eq!(
        (konto("6640").await, konto("6644").await),
        ("169.07".into(), "72.46".into())
    );
    // 2
    let b = bill("TG-2").await;
    antwort(&b, "name_not_on_invoice", json!([])).await;
    let e = daten(&b).await;
    let mut mit = e.clone();
    mit["wait_for_amendment"] = json!(false);
    let (s, r) = i.cmd(&t, &m, "buchung.record", mit).await;
    assert_eq!(s, 422, "{r}");
    let r = i.ok(&t, &m, "buchung.record", e).await;
    assert!(r.to_string().contains("berichtigt"), "{r}");
    assert_eq!(i.kz(&t, &m, "ustva-2026-03", "66").await.as_deref(), Some("18.47"));
    assert_eq!(
        (konto("6640").await, konto("6644").await),
        ("169.07".into(), "332.46".into())
    );
    // The corrected bill arrives in April: only with its Beleg, deductible from then on.
    let amend =
        |beleg: Value| json!({ "beleg_id": b["beleg_id"], "zugang": "2026-03-30", "berichtigung_beleg_id": beleg });
    assert_eq!(
        i.cmd(&t, &m, "incoming_invoice.receive_amendment", amend(Value::Null))
            .await
            .0,
        422
    );
    let neu = i.beleg(&t, &m, "TG-2b", "248.10").await["beleg_id"].clone();
    i.ok(&t, &m, "incoming_invoice.receive_amendment", amend(neu.clone()))
        .await;
    assert_eq!(
        (konto("6640").await, konto("6644").await),
        ("338.14".into(), "144.92".into())
    );
    assert_eq!(i.kz(&t, &m, "ustva-2026-03", "66").await.as_deref(), Some("36.94"));
    // 4
    let b = bill("TG-3").await;
    antwort(&b, "corrected_document", json!([{ "field": "corrected_beleg_id", "value": neu }, { "field": "amendment_received_on", "value": "2026-03-30" }])).await;
    let e = daten(&b).await;
    let mut zurueck = e.clone();
    zurueck["amendment_received_on"] = Value::Null;
    assert_eq!(
        i.cmd(&t, &m, "buchung.record", zurueck).await.0,
        422,
        "never back to the first bill"
    );
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(
        (konto("6640").await, konto("6644").await),
        ("507.21".into(), "217.38".into())
    );
    i.ende().await;
}

/// The same question, at its edges: "on it" while another detail is waited for is split 70 to 30 and its correction
/// needs no other Beleg; the day a correction arrived is the one answered, never a later than today; the corrected
/// Beleg leaves no case of its own.
#[tokio::test]
async fn slow_the_answer_on_the_recipient_of_a_bill_holds_as_given() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("trinkgeld-rand@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let bill = async |n: &str| {
        let z = |netto: &str, satz: &str, steuer: &str, brutto: &str| json!({ "kategorie": f("bewirtung"), "netto": f(netto), "steuersatz": f(satz), "steuer": f(steuer), "brutto": f(brutto) });
        let felder = json!({ "belegart": f("bewirtung_beleg"), "aussteller": f(&format!("Gasthaus {n}")), "belegdatum": f("2026-03-12"), "leistungsdatum": f("2026-03-12"),
            "rechnungsnummer": f(n), "brutto": f("260.00"), "leistung": f("Speisen und Getränke"), "tip": f("11.90"), "tip_evidence": f("printed"),
            "occasion": f("Projektbesprechung"), "participants": f("Erika Muster, Max Beispiel"),
            "zeilen": [z("209.63", "7", "14.67", "224.30"), z("20.00", "19", "3.80", "23.80")] });
        i.beleg_mit(&t, &m, n, felder, json!({ "outcome": "filled" })).await
    };
    let daten = async |b: &Value| {
        let mut e = i.vorgang(&t, &m, b).await["proposal"]["erfassung"].clone();
        e["paid"] = json!("noch_offen");
        e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-12");
        e
    };
    let antwort = async |b: &Value, code: &str, inputs: Value| {
        let v = i.vorgang(&t, &m, b).await;
        let q = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["choices"].to_string().contains("name_on_invoice"))
            .unwrap_or_else(|| panic!("{v}"))["question_id"]
            .clone();
        i.cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q, "answer": code, "inputs": inputs }),
        )
        .await
    };
    let saldo = async |konto: &str| i.konto_saldo(&t, &m, konto, "2026-12-31").await.normalize().to_string();
    let b = bill("TR-1").await;
    let (s, r) = antwort(&b, "name_on_invoice", json!([])).await;
    assert_eq!(s, 200, "{r}");
    let mut e = daten(&b).await;
    e["wait_for_amendment"] = json!(true);
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(
        (saldo("6640").await.as_str(), saldo("6644").await.as_str()),
        ("187.54", "72.46"),
        "70 to 30 of the net amount and the tip, the tax waits"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "incoming_invoice.receive_amendment",
            json!({ "beleg_id": b["beleg_id"], "zugang": "2026-03-30" }),
        )
        .await;
    assert_eq!(s, 200, "another defect needs no other Beleg: {r}");
    let b = bill("TR-2").await;
    let neu = i.beleg(&t, &m, "TR-2b", "248.10").await;
    let tag = |d: &str| json!([{ "field": "corrected_beleg_id", "value": neu["beleg_id"] }, { "field": "amendment_received_on", "value": d }]);
    let (s, r) = antwort(&b, "corrected_document", tag("2026-04-03")).await;
    assert_eq!(s, 422, "tomorrow: {r}");
    let (s, r) = antwort(&b, "corrected_document", tag("2026-03-30")).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(i.vorgang(&t, &m, &neu).await["state"], "erledigt_ohne_buchung");
    let e = daten(&b).await;
    let mut frueher = e.clone();
    frueher["amendment_received_on"] = json!("2026-03-12");
    let (s, r) = i.cmd(&t, &m, "buchung.record", frueher).await;
    assert_eq!(s, 422, "another day than the one answered: {r}");
    i.ok(&t, &m, "buchung.record", e).await;
    let b = bill("TR-3").await;
    let (s, r) = antwort(&b, "name_not_on_invoice", json!([])).await;
    assert_eq!(s, 200, "{r}");
    i.ok(&t, &m, "buchung.record", daten(&b).await).await;
    let neu = i.beleg(&t, &m, "TR-3b", "248.10").await;
    i.ok(
        &t,
        &m,
        "incoming_invoice.receive_amendment",
        json!({ "beleg_id": b["beleg_id"], "zugang": "2026-03-30", "berichtigung_beleg_id": neu["beleg_id"] }),
    )
    .await;
    assert_eq!(i.vorgang(&t, &m, &neu).await["state"], "erledigt_ohne_buchung");
    i.ende().await;
}

/// A correction keeps what was read of the period, header and lines (kb buchfuehrung/belegfunktion-und-
/// aufbewahrung.md, "Tag der Leistung", 1c; catalog re-lesen-021, -024): saved in the case screen with the last day as
/// the Leistungsdatum, the same questions come as before; only the beginning is stated: no day is proposed.
#[tokio::test]
async fn slow_a_correction_keeps_the_period_read() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("zeitraum-bleibt@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false, "exempt_turnover": true })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let read = |nr: &str, header: Value, line: Value| {
        let mut x = json!({ "belegart": f("rechnung"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-03-30"), "rechnungsnummer": f(nr), "brutto": f("119.00"),
            "leistung": f("Papier, 3 Stück"), "zeilen": [{ "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") }] });
        for (k, v) in header.as_object().unwrap() {
            x[k] = v.clone();
        }
        for (k, v) in line.as_object().unwrap() {
            x["zeilen"][0][k] = v.clone();
        }
        x
    };
    let span =
        json!({ "supply_from": f("2026-03-15"), "supply_to": f("2026-04-14"), "leistungsdatum": f("2026-04-14") });
    let turn =
        json!({ "supply_from": f("2025-12-15"), "supply_to": f("2026-01-14"), "leistungsdatum": f("2026-01-14") });
    for (nr, header, line, day, category, ask) in [
        (
            "ZB-1",
            span.clone(),
            json!({}),
            json!("2026-04-14"),
            "buerobedarf",
            "Ware oder Dienstleistung?",
        ),
        (
            "ZB-2",
            json!({}),
            span,
            json!("2026-04-14"),
            "buerobedarf",
            "Ware oder Dienstleistung?",
        ),
        ("ZB-3", turn, json!({}), json!("2026-01-14"), "software_eu", "anteilig"),
        (
            "ZB-4",
            json!({ "supply_to": f("2026-03-31") }),
            json!({}),
            Value::Null,
            "software_inland",
            "angegebene Ende des Zeitraums",
        ),
        (
            "ZB-5",
            json!({ "supply_from": f("2026-03-15") }),
            json!({}),
            Value::Null,
            "software_eu",
            "nur ihren Beginn",
        ),
    ] {
        let b = i.beleg_gelesen(&t, &m, nr, read(nr, header, line)).await;
        // As "Speichern" sends it: the corrected number, the day read as the Leistungsdatum.
        let daten = |nr: &str, line_day: Value| {
            json!({ "issuer": "Papier Muster KG", "belegdatum": "2026-03-30", "leistungsdatum": day, "rechnungsnummer": nr,
            "rechnung_erhalten_am": "2026-03-30", "rows": [{ "category": category, "netto": "100.00", "steuersatz": "19", "leistungsdatum": line_day }] })
        };
        let line_day = if nr == "ZB-2" { day.clone() } else { Value::Null };
        let neu = format!("{nr}b");
        i.ok(
            &t,
            &m,
            "beleg_data.correct",
            json!({ "beleg_id": b["beleg_id"], "belegdaten": daten(&neu, line_day.clone()) }),
        )
        .await;
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": daten(&neu, Value::Null) }),
            )
            .await;
        assert!(s == 422 && r.to_string().contains(ask), "{nr}: {r}");
        assert_eq!(r["retry_payload"].is_null(), nr == "ZB-5" || nr == "ZB-3", "{nr}: {r}");
    }
    i.ende().await;
}

/// A Mandant with monthly Voranmeldung, and a capture of 100.00 net invoiced and received on 2026-03-30.
async fn monthly(email: &str) -> (I, String, String) {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh(email).await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    (i, t, m)
}

fn of_march(beleg: &Value, nr: &str, category: &str, period: Value, row: Value) -> Value {
    let mut d = json!({ "issuer": "Papier Muster KG", "belegart": "rechnung", "belegdatum": "2026-03-30", "rechnungsnummer": nr,
        "rechnung_erhalten_am": "2026-03-30", "rows": [{ "category": category, "netto": "100.00", "steuersatz": "19" }] });
    d.as_object_mut().unwrap().extend(period.as_object().unwrap().clone());
    d["rows"][0]
        .as_object_mut()
        .unwrap()
        .extend(row.as_object().unwrap().clone());
    json!({ "beleg_id": beleg["beleg_id"], "belegdaten": d })
}

fn read_in_march(nr: &str, what: &str) -> Value {
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    json!({ "belegart": f("rechnung"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-03-30"), "leistungsdatum": f("2026-03-30"),
        "rechnungsnummer": f(nr), "brutto": f("119.00"), "leistung": f(what),
        "zeilen": [{ "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") }] })
}

/// A period a caller corrects onto a Beleg that is unread, or was read without one, is not judged as billed by time
/// (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag der Leistung", 1c; catalog re-lesen-024, number 6): the
/// capture asks, with the period in its payload and without.
#[tokio::test]
async fn slow_a_corrected_period_asks_goods_or_service() {
    let (i, t, m) = monthly("zeitraum-korrigiert@example.com").await;
    let period = json!({ "supply_from": "2026-03-15", "supply_to": "2026-04-14" });
    let unread = i.beleg(&t, &m, "UG-1", "119.00").await;
    let without = i.beleg_gelesen(&t, &m, "UG-2", read_in_march("UG-2", "Papier")).await;
    for (nr, b) in [("UG-1", &unread), ("UG-2", &without)] {
        let p = of_march(b, nr, "buerobedarf", period.clone(), json!({}));
        i.ok(&t, &m, "beleg_data.correct", p).await;
        for stated in [json!({}), period.clone()] {
            let mut p = of_march(b, nr, "buerobedarf", stated, json!({}));
            p["paid"] = json!("noch_offen");
            let (s, r) = i.cmd(&t, &m, "buchung.record", p).await;
            assert!(
                s == 422 && r.to_string().contains("Ware oder Dienstleistung?"),
                "{nr}: {s} {r}"
            );
        }
    }
    i.ende().await;
}

/// A record kept before the question existed holds the period and the printed quantity alone: what is not billed by
/// time is asked (same section; catalog re-lesen-024, numbers 6 and 9).
#[tokio::test]
async fn slow_a_period_recorded_before_the_question_asks_goods_or_service() {
    let (i, t, m) = monthly("zeitraum-frueher@example.com").await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let mut db = i.admin().await;
    for (nr, what, status) in [
        ("UG-4", "Online-Zugang, 1 Monat", 200),
        ("UG-3", "Papier, 3 Stück", 422),
    ] {
        let b = i.beleg_gelesen(&t, &m, nr, read_in_march(nr, what)).await;
        sqlx::query(
            "insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder)
             select mandant_id, gen_random_uuid(), beleg_id, quelle, actor, erfasst_am + interval '1 second', felder || $2
             from belegdaten where beleg_id = $1::uuid",
        )
            .bind(b["beleg_id"].as_str().unwrap())
            .bind(json!({ "supply_from": f("2026-03-15"), "supply_to": f("2026-04-14"), "leistungsdatum": f("2026-04-14") }))
            .execute(&mut db)
            .await
            .unwrap();
        let mut p = of_march(&b, nr, "fachliteratur", json!({}), json!({}));
        p["paid"] = json!("noch_offen");
        let (s, r) = i.cmd(&t, &m, "buchung.record", p).await;
        assert_eq!(s, status, "{nr}: {r}");
        assert_eq!(
            r.to_string().contains("Ware oder Dienstleistung?"),
            status == 422,
            "{nr}: {r}"
        );
    }
    i.ende().await;
}

/// A day of the delivery outside the period of the Beleg is refused on a line without Vorsteuer from an invoice too.
#[tokio::test]
async fn slow_a_delivery_outside_the_period_is_refused_on_every_line() {
    let (i, t, m) = monthly("lieferung-ausserhalb@example.com").await;
    let b = i.beleg(&t, &m, "UG-5", "100.00").await;
    let period = json!({ "supply_from": "2026-03-15", "supply_to": "2026-04-14" });
    let mut p = of_march(
        &b,
        "UG-5",
        "wareneinkauf_eu",
        period,
        json!({ "delivered_on": "2026-05-02" }),
    );
    p["paid"] = json!("noch_offen");
    let (s, r) = i.cmd(&t, &m, "buchung.record", p).await;
    assert!(s == 422 && r.to_string().contains("liegt nicht im Zeitraum"), "{s} {r}");
    i.ende().await;
}

/// re-lesen-015 nr 1, re-lesen-016: a hybrid E-Rechnung over 1.190,00 (190,00 tax in its structured
/// part) whose picture shows 1.309,00: a program's correction to the picture is saved, the hold
/// stays; a capture with the 209,00 of the picture is refused, also by a person; after the person's
/// correction to the structured part 190,00 is booked, and less would be too.
#[tokio::test]
async fn slow_the_structured_part_of_an_e_rechnung_caps_the_vorsteuer() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("hold-struktur@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let xml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
    ))
    .unwrap()
    .replace("2026-11-24", "2026-03-24")
    .replace("2026-11-20", "2026-03-20")
    .replace("2026-12-08", "2026-04-08");
    let d = i
        .ok(&t, &m, "file.store", json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(xml) }))
        .await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let f = &b["belegdaten"]["felder"]["zeilen"][0];
    let steuer: rust_decimal::Decimal = f["steuer"]["wert"].as_str().unwrap().parse().unwrap();
    let netto: rust_decimal::Decimal = f["netto"]["wert"].as_str().unwrap().parse().unwrap();
    // Test only: the flag of an installation's reader that compares the picture with the data.
    let mut db = i.admin().await;
    sqlx::query(
        "insert into event (mandant_id, seq, id, type, payload, at, log_seq)
         select mandant_id, (select max(seq) + 1 from event x where x.mandant_id = e.mandant_id), gen_random_uuid(), 'beleg.reading_outcome',
           payload || '{\"outcome\": {\"outcome\": \"flagged\", \"flags\": [{\"code\": \"image_part_differs\"}]}}', at, log_seq
         from event e where type = 'beleg.e_invoice'",
    )
    .execute(&mut db)
    .await
    .unwrap();
    let daten = |aufschlag: &str| {
        let x: rust_decimal::Decimal = aufschlag.parse().unwrap();
        json!({ "issuer": "Muster Lieferant GmbH", "rechnungsnummer": "ER-1", "belegdatum": "2026-03-24", "leistungsdatum": "2026-03-20",
            "rechnung_erhalten_am": "2026-03-25",
            "rows": [{ "category": "buerobedarf", "netto": (netto * x).round_dp(2).to_string(), "steuersatz": "19", "steuer": (steuer * x).round_dp(2).to_string() }] })
    };
    let erfassen = |x: &str| json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": daten(x) });
    let korrektur = |x: &str| json!({ "beleg_id": b["beleg_id"], "belegdaten": daten(x) });
    let r = i
        .exec_als(agent, &m, "beleg_data.correct", korrektur("1.1"))
        .await
        .unwrap();
    assert!(codes(&r).contains(&"hold_needs_person".to_string()), "{r}");
    let (s, r) = i.cmd(&t, &m, "buchung.record", erfassen("1")).await;
    assert_eq!(s, 422, "{r}");
    assert!(r.to_string().contains("strukturierten Teil"), "{r}");
    // A person corrects to the picture: the hold is released, the ceiling is not.
    i.ok(&t, &m, "beleg_data.correct", korrektur("1.1")).await;
    // The correction kept the recipient of the E-Rechnung, another company: asked first, and the
    // answer books nothing above the ceiling either.
    let wir = |r: &Value| json!({ "question_id": r["question_id"], "answer": "wir_sind_gemeint" });
    let r = i.ok(&t, &m, "buchung.record", erfassen("1.1")).await;
    assert!(r["buchung_id"].is_null(), "{r}");
    let (s, r) = i.cmd(&t, &m, "question.answer", wir(&r)).await;
    assert_eq!(s, 422, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("berichtigte Rechnung"), "{r}");
    i.ok(&t, &m, "beleg_data.correct", korrektur("1")).await;
    let r = i.ok(&t, &m, "buchung.record", erfassen("1")).await;
    let r = i.ok(&t, &m, "question.answer", wir(&r)).await;
    assert!(r["buchung_id"].is_string(), "{r}");
    assert_eq!(
        i.kz(&t, &m, "ustva-2026-03", "66").await,
        Some(steuer.normalize().to_string())
    );
    i.ende().await;
}

/// An E-Rechnung bills 15 March to 14 April by the piece, received in March (catalog re-lesen-021,
/// numbers 3 and 12): a category that may be goods is asked, a service is not; the answer of a person
/// holds for the issuer and category.
#[tokio::test]
async fn slow_a_period_of_an_e_rechnung_asks_goods_or_service() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("ware-oder-dienst@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let xml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
    ))
    .unwrap()
    .replace("2026-11-24", "2026-03-24")
    .replace("2026-12-08", "2026-04-08")
    .replace("Beispiel Handel GmbH", "Muster GmbH");
    let (a, e) = (
        xml.find("<cac:Delivery>").unwrap(),
        xml.find("</cac:Delivery>").unwrap() + "</cac:Delivery>".len(),
    );
    let xml = format!("{}{}", &xml[..a], &xml[e..]).replace(
        "<cac:AccountingSupplierParty>",
        "<cac:InvoicePeriod><cbc:StartDate>2026-03-15</cbc:StartDate><cbc:EndDate>2026-04-14</cbc:EndDate></cac:InvoicePeriod><cac:AccountingSupplierParty>",
    );
    // As the app sends it: the day read stands in the form.
    let record = async |nr: &str, category: &str, kind: Value| {
        let x = xml.replace("RE-2026-0100", nr);
        let x = format!("{x}<!-- {nr} -->");
        let d = i
            .ok(&t, &m, "file.store", json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(x) }))
            .await;
        let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
        let z = &b["belegdaten"]["felder"]["zeilen"][0];
        let mut row = json!({ "category": category, "netto": z["netto"]["wert"], "steuersatz": "19", "steuer": z["steuer"]["wert"] });
        for (k, v) in kind.as_object().into_iter().flatten() {
            row[k] = v.clone();
        }
        i.cmd(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-03-25", "leistungsdatum": "2026-04-14", "rows": [row] } }))
            .await
    };
    let (s, r) = record("P-1", "software_inland", Value::Null).await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = record("P-2", "buerobedarf", Value::Null).await;
    assert_eq!(s, 422, "{r}");
    assert!(r.to_string().contains("Ware oder Dienstleistung?"), "{r}");
    let (s, r) = record("P-3", "buerobedarf", json!({ "is_service": true })).await;
    assert!(s == 200 && r["buchung_id"].is_string(), "{r}");
    let (s, r) = record("P-4", "buerobedarf", Value::Null).await;
    assert_eq!(s, 200, "{r}");
    assert!(i.kz(&t, &m, "ustva-2026-03", "66").await.is_none());
    // Reversed and captured again: what the first capture recorded forgets nothing.
    let (s, r) = record("P-6", "fachliteratur", json!({ "is_service": true })).await;
    assert_eq!(s, 200, "{r}");
    let mut db = i.admin().await;
    let beleg: Uuid = sqlx::query_scalar("select beleg_id from buchung_beleg where buchung_id = $1::uuid")
        .bind(r["buchung_id"].as_str().unwrap())
        .fetch_one(&mut db)
        .await
        .unwrap();
    i.ok_grund(&t, &m, "buchung.storno", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    let (s, r) = i.cmd(&t, &m, "buchung.record", json!({ "beleg_id": beleg, "paid": "noch_offen", "belegdaten": { "rechnung_erhalten_am": "2026-03-25",
        "leistungsdatum": "2026-04-14", "rows": [{ "category": "fachliteratur", "netto": "100.00", "steuersatz": "19" }] } })).await;
    assert!(s == 422 && r.to_string().contains("Ware oder Dienstleistung?"), "{r}");
    // Another answer of the same issuer and Kategorie: asked again.
    let x = format!("{}<!-- P-7 -->", xml.replace("RE-2026-0100", "P-7"));
    let d = i
        .ok(
            &t,
            &m,
            "file.store",
            json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(x) }),
        )
        .await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let z = &b["belegdaten"]["felder"]["zeilen"][0];
    i.ok(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
        "rechnungsnummer": "P-7", "rechnung_erhalten_am": "2026-03-25", "rows": [{ "category": "buerobedarf", "netto": z["netto"]["wert"], "steuersatz": "19",
            "steuer": z["steuer"]["wert"], "delivered_on": "2026-04-02" }] } })).await;
    let (s, r) = record("P-8", "buerobedarf", Value::Null).await;
    assert!(s == 422 && r.to_string().contains("Ware oder Dienstleistung?"), "{r}");
    // Printed period of an invoice that is no E-Rechnung (re-lesen-024, numbers 6, 7 and 9).
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    for (nr, category, what, frage) in [
        ("PD-6", "buerobedarf", "Papier, 3 Stück", true),
        ("PD-7", "software_inland", "Nutzung", false),
        ("PD-9", "fachliteratur", "Online-Zugang, 1 Monat", false),
    ] {
        let felder = json!({ "belegart": f("rechnung"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-03-30"), "supply_from": f("2026-03-15"), "supply_to": f("2026-04-14"),
            "rechnungsnummer": f(nr), "brutto": f("119.00"), "leistung": f(what),
            "zeilen": [{ "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") }] });
        let b = i.beleg_gelesen(&t, &m, nr, felder).await;
        let (s, r) = i.cmd(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "rechnung_erhalten_am": "2026-03-30",
            "rows": [{ "category": category, "netto": "100.00", "steuersatz": "19", "steuer": "19.00" }] } })).await;
        assert_eq!(s, if frage { 422 } else { 200 }, "{nr}: {r}");
        assert_eq!(r.to_string().contains("Ware oder Dienstleistung?"), frage, "{nr}: {r}");
    }
    // Only the end is stated (number 7): asked with it as the proposal; a caller's own supply_to is the day.
    let x = xml
        .replace("RE-2026-0100", "P-5")
        .replace("<cbc:StartDate>2026-03-15</cbc:StartDate>", "")
        .replace("2026-04-14", "2026-03-31");
    let d = i
        .ok(
            &t,
            &m,
            "file.store",
            json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(x) }),
        )
        .await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let z = &b["belegdaten"]["felder"]["zeilen"][0];
    let p = |supply_to: Value| {
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "rechnungsnummer": "P-5", "rechnung_erhalten_am": "2026-03-25", "supply_to": supply_to,
            "rows": [{ "category": "software_inland", "netto": z["netto"]["wert"], "steuersatz": "19", "steuer": z["steuer"]["wert"] }] } })
    };
    let (s, r) = i.cmd(&t, &m, "buchung.record", p(Value::Null)).await;
    assert_eq!(
        (s, r["retry_payload"]["belegdaten"]["leistungsdatum"].as_str()),
        (422, Some("2026-03-31")),
        "{r}"
    );
    i.ok(&t, &m, "buchung.record", p(json!("2026-03-31"))).await;
    assert!(i.kz(&t, &m, "ustva-2026-03", "66").await.is_some());
    i.ende().await;
}

/// A section over the turn of the year whose tax the company owes (catalog ustva-rc-abschnitt-007): with exempt
/// turnovers the share of the deduction is asked, also when the app sends the last day; with exempt turnovers booked
/// but not stated, the master datum first.
#[tokio::test]
async fn slow_the_turn_of_the_year_asks_for_the_share_of_the_deduction() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("jahreswechsel-anteil@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let section = async |nr: &str, share: Value, day: Value| {
        let b = i.beleg(&t, &m, nr, "0.00").await;
        i.cmd(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "input_tax_share": share, "belegdaten": {
            "belegart": "rechnung", "issuer": "Software Beispiel", "belegdatum": "2026-01-20", "rechnung_erhalten_am": "2026-01-20", "rechnungsnummer": nr, "leistungsdatum": day,
            "supply_from": "2025-12-15", "supply_to": "2026-01-14", "rows": [{ "category": "software_eu", "netto": "100.00", "steuersatz": "19" }] } })).await
    };
    let (s, r) = section("JW-1", Value::Null, Value::Null).await;
    assert_eq!(s, 200, "full deduction: {r}");
    let b = i.beleg(&t, &m, "JW-0", "0.00").await;
    i.ok(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": "Muster GmbH", "belegdatum": "2026-01-10",
        "leistungsdatum": "2026-01-10", "rechnungsnummer": "JW-0", "rows": [{ "category": "erloes_steuerfrei", "netto": "100.00" }] } })).await;
    let (s, r) = section("JW-2", Value::Null, json!("2026-01-14")).await;
    assert!(s == 422 && r.to_string().contains("Stammdaten"), "{r}");
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "exempt_turnover": true }),
    )
    .await;
    let (s, r) = section("JW-3", Value::Null, json!("2026-01-14")).await;
    assert!(
        s == 422 && r.to_string().contains("input_tax_share") | r.to_string().contains("anteilig"),
        "{r}"
    );
    let (s, r) = section("JW-4", json!("partial"), Value::Null).await;
    assert_eq!(
        (s, r["retry_payload"]["belegdaten"]["leistungsdatum"].as_str()),
        (422, Some("2026-01-14")),
        "{r}"
    );
    for (nr, share, day) in [
        ("JW-5", json!("partial"), json!("2026-01-14")),
        ("JW-6", json!("full"), Value::Null),
    ] {
        let (s, r) = section(nr, share, day).await;
        assert_eq!(s, 200, "{nr}: {r}");
    }
    // As the app sends a Beleg read with its period: the last day alone.
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let felder = json!({ "belegart": f("rechnung"), "aussteller": f("Software Beispiel"), "belegdatum": f("2026-01-20"), "supply_from": f("2025-12-15"),
        "supply_to": f("2026-01-14"), "rechnungsnummer": f("JW-7"), "brutto": f("100.00"), "zeilen": [{ "netto": f("100.00"), "brutto": f("100.00") }] });
    let b = i.beleg_gelesen(&t, &m, "JW-7", felder).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "leistungsdatum": "2026-01-14",
        "rows": [{ "category": "software_eu", "netto": "100.00", "steuersatz": "19" }] } }),
        )
        .await;
    assert!(s == 422 && r.to_string().contains("anteilig"), "{r}");
    i.ende().await;
}

/// The ceiling over several Belege (kb hinweise-beim-lesen-eines-belegs.md, "Bildteil": only for an
/// E-Rechnung, 209.00 tax each): an invoice that is no E-Rechnung beside one lifts it; a document
/// that is no invoice, or a copy of the E-Rechnung, does not; lines naming their Beleg are held
/// against that one.
#[tokio::test]
async fn slow_the_ceiling_over_several_belege() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("deckel-mehrere@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let e_rechnung = async |nr: &str| {
        let xml = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
        ))
        .unwrap()
        .replace("2026-11-24", "2026-03-24")
        .replace("2026-11-20", "2026-03-20")
        .replace("2026-12-08", "2026-04-08")
        .replace("RE-2026-0100", nr);
        let d = i
            .ok(&t, &m, "file.store", json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(xml) }))
            .await;
        i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await["beleg_id"].clone()
    };
    let andere = async |n: &str, art: &str| {
        let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
        let felder = json!({ "belegart": f(art), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-03-24"),
            "leistungsdatum": f("2026-03-20"), "rechnungsnummer": f(n), "brutto": f("119.00"), "leistung": f("Papier"),
            "zeilen": [{ "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") }] });
        i.beleg_mit(&t, &m, n, felder, json!({ "outcome": "filled" })).await["beleg_id"].clone()
    };
    // Base lines (amount, the Beleg they name); the tax is computed.
    let post = async |belege: &[&Value], basis: &[(&str, Option<&Value>)]| {
        let mut brutto = rust_decimal::Decimal::ZERO;
        let mut rows = vec![];
        for (netto, b) in basis {
            let n: rust_decimal::Decimal = netto.parse().unwrap();
            let steuer = (n * rust_decimal::Decimal::new(19, 2)).round_dp(2);
            brutto += n + steuer;
            let mut z = json!({ "konto": "6815", "side": "debit", "amount": netto, "steuerschluessel": "VST_19", "steuer": steuer.to_string() });
            if let Some(b) = b {
                z["beleg_id"] = (*b).clone();
            }
            rows.push(z);
        }
        rows.push(json!({ "konto": "3300", "side": "credit", "amount": brutto.to_string() }));
        i.cmd(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-03-31", "text": "Sammelbuchung", "leistungsdatum": "2026-03-20",
            "rechnung_erhalten_am": "2026-03-25", "belege": belege, "rows": rows }),
        )
        .await
    };
    let abgelehnt = |(s, r): (u16, Value)| {
        assert_eq!(s, 422, "{r}");
        assert!(r["detail"].as_str().unwrap().contains("strukturierte Teil"), "{r}");
    };
    let (e1, e2) = (e_rechnung("ER-1").await, e_rechnung("ER-2").await);
    let (auszug, kopie) = (andere("KA-1", "kontoauszug").await, andere("ER-1", "rechnung").await);
    // 1,200.00 net is 228.00 Vorsteuer, above 209.00: no other invoice lifts the ceiling.
    abgelehnt(post(&[&e1, &auszug], &[("1200.00", None)]).await);
    abgelehnt(post(&[&e1, &kopie], &[("1200.00", None)]).await);
    // Two E-Rechnungen: 228.00 and 171.00 stay below 418.00 together, the first above its own 209.00.
    abgelehnt(post(&[&e1, &e2], &[("1200.00", Some(&e1)), ("900.00", Some(&e2))]).await);
    let (s, r) = post(&[&e1, &e2], &[("1100.00", Some(&e1)), ("1100.00", Some(&e2))]).await;
    assert_eq!(s, 200, "{r}");
    // An E-Rechnung and an invoice on paper: 209.00 + 19.00; the line of the E-Rechnung stays capped.
    let (e3, papier) = (e_rechnung("ER-3").await, andere("PA-1", "rechnung").await);
    abgelehnt(post(&[&e3, &papier], &[("1200.00", Some(&e3)), ("100.00", Some(&papier))]).await);
    let (s, r) = post(&[&e3, &papier], &[("1100.00", None), ("100.00", None)]).await;
    assert_eq!(s, 200, "{r}");
    i.ende().await;
}

/// re-lesen-018: an E-Rechnung in Swiss francs (209,00 CHF tax, 225,17 Euro at the rate of October)
/// whose tax total in euro (BT-111) is 224,00: the capture of 209,00 CHF is refused, 224,00 Euro is
/// booked; a supply in a month without a rate is checked in francs, waits for the rate when captured
/// in francs and books no Vorsteuer captured in euro.
#[tokio::test]
async fn slow_the_ceiling_of_an_e_rechnung_in_a_foreign_currency() {
    let i = start().await;
    i.clock.set("2026-12-01T09:00:00Z".parse().unwrap());
    let (t, m) = i.gmbh("deckel-chf@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let datei = async |nr: &str, leistung: &str, bt111: Option<&str>| {
        let mut xml = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
        ))
        .unwrap()
        .replace("2026-11-20", leistung)
        .replace("RE-2026-0100", nr)
        .replace("Beispiel Handel GmbH", "Muster GmbH")
        .replace("EUR", "CHF");
        if let Some(b) = bt111 {
            xml = xml
                .replace("</cbc:DocumentCurrencyCode>", "</cbc:DocumentCurrencyCode><cbc:TaxCurrencyCode>EUR</cbc:TaxCurrencyCode>")
                .replace("</cac:TaxTotal>", &format!("</cac:TaxTotal><cac:TaxTotal><cbc:TaxAmount currencyID=\"EUR\">{b}</cbc:TaxAmount></cac:TaxTotal>"));
        }
        let d = i
            .ok(&t, &m, "file.store", json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(xml) }))
            .await;
        i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await
    };
    let sitz = json!({ "roles": ["lieferant"], "name": "Muster Lieferant GmbH" });
    let partner = i.ok(&t, &m, "business_partner.create", sitz).await["business_partner_id"].clone();
    let erfassen = |b: &Value, nr: &str, leistung: &str, waehrung: &str, netto: &str, steuer: &str| {
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "business_partner_id": partner, "belegdaten": { "issuer": "Muster Lieferant GmbH", "currency": waehrung,
            "rechnungsnummer": nr, "belegdatum": "2026-11-24", "leistungsdatum": leistung, "rechnung_erhalten_am": "2026-11-24",
            "rows": [{ "category": "buerobedarf", "netto": netto, "steuersatz": "19", "steuer": steuer }] } })
    };
    let w = "buchung.record";
    let a = datei("CH-1", "2026-10-08", Some("224.00")).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            w,
            erfassen(&a, "CH-1", "2026-10-08", "CHF", "1099.99", "209.00"),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r.to_string().contains("224,00"), "{r}");
    i.ok(
        &t,
        &m,
        w,
        erfassen(&a, "CH-1", "2026-10-08", "EUR", "1185.08", "224.00"),
    )
    .await;
    // Without BT-111 the converted tax is the ceiling.
    let a = datei("CH-2", "2026-10-08", None).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            w,
            erfassen(&a, "CH-2", "2026-10-08", "EUR", "1185.08", "225.19"),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    i.ok(
        &t,
        &m,
        w,
        erfassen(&a, "CH-2", "2026-10-08", "CHF", "1099.99", "209.00"),
    )
    .await;
    assert_eq!(i.kz(&t, &m, "ustva-2026-11", "66").await.as_deref(), Some("449.17"));
    // No rate of the month.
    let a = datei("CH-3", "2026-11-12", None).await;
    for (waehrung, netto, steuer) in [("CHF", "1099.99", "230.00"), ("EUR", "1185.08", "225.17")] {
        let (s, r) = i
            .cmd(&t, &m, w, erfassen(&a, "CH-3", "2026-11-12", waehrung, netto, steuer))
            .await;
        assert_eq!(s, 422, "{waehrung}: {r}");
    }
    let r = i
        .ok(
            &t,
            &m,
            w,
            erfassen(&a, "CH-3", "2026-11-12", "CHF", "1099.99", "209.00"),
        )
        .await;
    assert!(r["buchung_id"].is_null(), "waits for the rate: {r}");
    i.ende().await;
}

/// ja-euer-024 and -026, the Anlagegut and the waiver (kb jahresabschluss/euer-und-anlage-aveuer.md,
/// "Die EÜR als Bericht über ein doppeltes Journal"): the correction of the open rest, Skonto and a
/// business waiver are no payment, a reversed payment neither; the refund counts on its day; Skonto
/// on an asset lowers its cost, only the Vorsteuer follows the payment; a waiver is never silent.
#[tokio::test]
async fn slow_the_euer_counts_only_what_was_paid() {
    let i = start().await;
    i.clock.set("2026-12-20T09:00:00Z".parse().unwrap());
    let (t, m) = i.natuerlich("euer-gezahlt@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let setzen = async |zeile: &str, wert: &str| {
        i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": zeile, "wert": wert, "reason": "Angabe der Inhaberin" })).await
    };
    let zahlen = async |id: &Value, betrag: &str, tag: &str, differenz: Option<&str>| {
        i.ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": id, "amount": betrag }], "date": tag, "weg": "bank", "difference": differenz })).await
    };
    let zeile = async |nr: u64| {
        let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["nr"] == nr)
            .and_then(|z| z["wert"].as_str().map(str::to_string))
            .unwrap_or_default()
    };
    let rechnung = async |nr: &str, kategorie: &str, netto: &str, skonto: bool, gut: Value| {
        let b = i.beleg(&t, &m, nr, "0.00").await;
        let mut row = json!({ "category": kategorie, "netto": netto, "steuersatz": "19" });
        if !gut.is_null() {
            row["wirtschaftsgut"] = gut;
        }
        let sk = if skonto {
            json!({ "percent": "2", "tage": 10 })
        } else {
            Value::Null
        };
        i.ok(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": format!("Aussteller {nr}"),
            "belegdatum": "2026-09-01", "leistungsdatum": "2026-09-01", "rechnung_erhalten_am": "2026-09-01", "rechnungsnummer": nr, "skonto": sk, "rows": [row] } }))
            .await["buchung_id"]
            .clone()
    };
    // Waived before the Gewinnermittlung is stated: the report asks.
    let vorher = rechnung("AR-1", "erloes_inland_19", "100.00", false, Value::Null).await;
    i.ok_grund(
        &t,
        &m,
        "open_item.write_off_remainder",
        json!({ "open_item_id": vorher, "date": "2026-09-20" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    let frage = e["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|q| {
            q["schluessel"]
                .as_str()
                .filter(|k| k.starts_with("waiver."))
                .map(str::to_string)
        })
        .unwrap_or_else(|| panic!("{e}"));
    assert_eq!(zeile(15).await, "100.00", "asked, not left out");
    setzen(&frage, "private").await;
    let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "euer.release",
            json!({ "year": 2026, "hash": e["stand_hash"], "checked": true }),
        )
        .await;
    assert!(s != 200 && r.to_string().contains("aus privaten Gründen"), "{r}");
    i.clock.set("2026-12-20T10:00:00Z".parse().unwrap());
    setzen(&frage, "business").await;
    assert_eq!(zeile(15).await, "");

    // ja-euer-024: 952.00 paid, a correction over 357.00: 238.00 of it reduce the open rest.
    let buero = json!({ "belegart": f("rechnung"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-11-12"),
        "leistungsdatum": f("2026-11-12"), "rechnungsnummer": f("EU-1"), "brutto": f("1190.00"), "leistung": f("Bürobedarf"),
        "zeilen": [{ "kategorie": f("buerobedarf"), "netto": f("1000.00"), "steuersatz": f("19"), "steuer": f("190.00"), "brutto": f("1190.00") }] });
    let o = i.beleg_gelesen(&t, &m, "EU-1", buero).await;
    i.no_asset(&t, &m, &o, "consumption").await;
    let mut e = i.vorgang(&t, &m, &o).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-11-12");
    e["paid"] = json!("noch_offen");
    let ob = i.ok(&t, &m, "buchung.record", e).await["buchung_id"].clone();
    zahlen(&ob, "952.00", "2026-11-26", None).await;
    let konto = i.q(&t, &m, "buchung.get", json!({ "buchung_id": ob })).await["rows"][0]["konto"].clone();
    setzen(&format!("zeile.{}", konto.as_str().unwrap()), "52").await;
    let gs = json!({ "belegart": f("credit_note"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-12-10"),
        "rechnungsnummer": f("EK-1"), "corrects_invoice_number": f("EU-1"), "brutto": f("357.00"),
        "zeilen": [{ "steuersatz": f("19"), "steuer": f("57.00"), "brutto": f("357.00") }] });
    let b = i.beleg_gelesen(&t, &m, "EK-1", gs).await;
    let mut e = i.vorgang(&t, &m, &b).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-12-10");
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!((zeile(52).await, zeile(58).await), ("800.00".into(), "152.00".into()));
    // The 119.00 paid back count on their day (here still in 2026).
    i.ok(
        &t,
        &m,
        "buchung.post",
        json!({ "date": "2026-12-18", "text": "Rückzahlung", "leistungsdatum": "2026-12-18", "belege": [b["beleg_id"]], "rows": [
            { "konto": "1800", "side": "debit", "amount": "119.00" },
            { "konto": konto, "side": "credit", "amount": "100.00", "steuerschluessel": "VST_19" }] }),
    )
    .await;
    assert_eq!((zeile(52).await, zeile(58).await), ("700.00".into(), "133.00".into()));

    // ja-euer-026: 1,166.20 paid less 23.80 Skonto; a payment reversed counts nothing.
    let id = rechnung("EU-2", "buerobedarf", "1000.00", true, Value::Null).await;
    let z = zahlen(&id, "500.00", "2026-09-05", None).await;
    assert_eq!(zeile(58).await, "212.83");
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": z["buchung_id"] }))
        .await;
    assert_eq!(zeile(58).await, "133.00");
    zahlen(&id, "1166.20", "2026-09-08", Some("skonto")).await;
    assert_eq!((zeile(52).await, zeile(58).await), ("1680.00".into(), "319.20".into()));

    // Skonto on an asset: its cost is 1,176.00, the Vorsteuer paid 223.44.
    let gut = json!({ "selbstaendig_nutzbar": true, "kind": "computerhardware" });
    let id = rechnung("EU-3", "buerobedarf", "1200.00", true, gut).await;
    let a = i
        .ok(
            &t,
            &m,
            "asset.create",
            json!({ "buchung_id": id, "name": "Notebook", "lieferung": "2026-09-01" }),
        )
        .await;
    setzen(
        &format!("gruppe.{}", a["asset_id"].as_str().unwrap()),
        "bueroausstattung",
    )
    .await;
    zahlen(&id, "1399.44", "2026-09-08", Some("skonto")).await;
    let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    assert_eq!(
        e["bericht"]["aveuer"]["groups"]["bueroausstattung"]["zugaenge"], "1176.00",
        "{e}"
    );
    assert_eq!((zeile(52).await, zeile(58).await), ("1680.00".into(), "542.64".into()));

    // A waiver above the small difference is asked, refused for private reasons, no income for business.
    let id = rechnung("AR-2", "erloes_inland_19", "1000.00", false, Value::Null).await;
    zahlen(&id, "952.00", "2026-10-01", None).await;
    let erlass = |grund: Value| json!({ "open_item_id": id, "date": "2026-10-20", "business_reason": grund });
    let w = "open_item.write_off_remainder";
    assert_eq!(i.cmd_grund(&t, &m, w, erlass(Value::Null)).await.0, 422);
    assert_eq!(i.cmd_grund(&t, &m, w, erlass(json!(false))).await.0, 403);
    i.ok_grund(&t, &m, w, erlass(json!(true))).await;
    assert_eq!((zeile(15).await, zeile(17).await), ("800.00".into(), "152.00".into()));

    // ja-euer-032: two rates, half paid, then the line at 7 percent falls away: what was paid on it is
    // set off against the other line. The correction names its own line.
    i.clock.set("2026-12-21T09:00:00Z".parse().unwrap());
    let b = i.beleg(&t, &m, "EU-4", "0.00").await;
    let zwei = i.ok(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": "Aussteller EU-4",
        "belegdatum": "2026-11-03", "leistungsdatum": "2026-11-03", "rechnung_erhalten_am": "2026-11-03", "rechnungsnummer": "EU-4",
        "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }, { "category": "buerobedarf", "netto": "1000.00", "steuersatz": "7" }] } })).await["buchung_id"].clone();
    let (vor52, vor58) = (zeile(52).await, zeile(58).await);
    zahlen(&zwei, "1130.00", "2026-11-17", None).await;
    let plus = |a: &str, x: &str| {
        (a.parse::<decuma_core::Betrag>().unwrap() + x.parse::<decuma_core::Betrag>().unwrap()).to_string()
    };
    assert_eq!(
        (zeile(52).await, zeile(58).await),
        (plus(&vor52, "1000.00"), plus(&vor58, "130.00"))
    );
    i.ende().await;
}

#[tokio::test]
async fn slow_an_agent_correction_leaves_the_bewirtung_food_hold() {
    let i = start().await;
    let (t, m) = i.gmbh("hold-speise@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "HP-3",
            json!({ "belegart": f("bewirtung_beleg"), "aussteller": f("Gasthaus Muster"),
            "belegdatum": f("2026-03-12"), "leistungsdatum": f("2026-03-12"), "rechnungsnummer": f("HP-3"),
            "zeilen": [{ "steuersatz": f("19"), "brutto": f("23.80") }],
            "positions": [{ "text": f("Fischers Helles"), "steuersatz": f("19"), "brutto": f("23.80") }] }),
        )
        .await;
    let korrektur = json!({ "beleg_id": b["beleg_id"], "belegdaten": { "issuer": "Gasthaus Muster", "belegdatum": "2026-03-12",
        "leistungsdatum": "2026-03-12", "rows": [{ "category": "bewirtung", "steuersatz": "19", "brutto": "23.80" }],
        "positions": [{ "text": "Fischers Helles", "steuersatz": "19", "brutto": "23.80", "drink": true }] } });
    let gehalten = |v: &Value| v["held"].to_string().contains("bewirtung_food");
    assert!(gehalten(&i.vorgang(&t, &m, &b).await));
    let r = i
        .exec_als(agent, &m, "beleg_data.correct", korrektur.clone())
        .await
        .unwrap();
    assert!(codes(&r).contains(&"hold_needs_person".to_string()), "{r}");
    assert!(gehalten(&i.vorgang(&t, &m, &b).await));
    i.ok(&t, &m, "beleg_data.correct", korrektur).await;
    assert!(!gehalten(&i.vorgang(&t, &m, &b).await));
    i.ende().await;
}

#[tokio::test]
async fn slow_an_agent_reread_leaves_the_hold_of_the_earlier_reading() {
    let i = start().await;
    let (t, m) = i.gmbh("hold-neu@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let gehalten = |v: &Value| v["held"].to_string().contains("not_a_beleg");
    let mut belege = vec![];
    for n in ["HP-4", "HP-5"] {
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(pdf(n)));
        i.fake.outcome(
            &hash,
            serde_json::from_value(json!({ "outcome": "not_a_beleg", "reason": "other" })).unwrap(),
        );
        let b = i.beleg_gelesen(&t, &m, n, buerobedarf(n)).await;
        assert!(gehalten(&i.vorgang(&t, &m, &b).await));
        i.fake
            .outcome(&hash, serde_json::from_value(json!({ "outcome": "filled" })).unwrap());
        belege.push(b);
    }
    let r = i
        .exec_als(
            agent,
            &m,
            "beleg.read_again",
            json!({ "beleg_id": belege[0]["beleg_id"] }),
        )
        .await
        .unwrap();
    assert!(codes(&r).contains(&"hold_needs_person".to_string()), "{r}");
    assert!(gehalten(&i.vorgang(&t, &m, &belege[0]).await));
    i.ok(&t, &m, "beleg.read_again", json!({ "beleg_id": belege[1]["beleg_id"] }))
        .await;
    assert!(!gehalten(&i.vorgang(&t, &m, &belege[1]).await));
    i.ende().await;
}

/// Belegdaten of a domestic invoice for Bürobedarf, 100.00 net at 19 Prozent (synthetic).
fn buerobedarf(n: &str) -> Value {
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    json!({ "belegart": f("rechnung"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-03-30"),
        "leistungsdatum": f("2026-03-30"), "rechnungsnummer": f(n), "brutto": f("119.00"), "leistung": f("Bürobedarf"),
        "zeilen": [{ "kategorie": f("buerobedarf"), "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") }] })
}

/// The gate of a reading holds every booking of its Beleg, not only a first capture (ADR 0039;
/// kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rückfragen bei einer Rechnung aus dem
/// Ausland": without an answer to the first question the product does not book; review fix38 H1,
/// M1): a correction of an unrelated Buchung whose replacement books the held Beleg, a Buchung by
/// hand naming it, and a corrected invoice that is itself held are refused.
#[tokio::test]
async fn slow_a_correction_or_a_buchung_by_hand_passes_the_gate_of_the_beleg_it_books() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("gate-korrektur@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let p = i.beleg_gelesen(&t, &m, "GK-1", buerobedarf("GK-1")).await;
    let mut e = i.vorgang(&t, &m, &p).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    let gebucht = i.ok(&t, &m, "buchung.record", e).await;
    let h = i
        .beleg_mit(
            &t,
            &m,
            "GK-2",
            irische_rechnung("GK-2", "1000.00", "190.00", None, "issuer_ust_idnr"),
            flags(&["tax_shown_without_basis"]),
        )
        .await;
    let ersatz = json!({ "beleg_id": h["beleg_id"], "paid": "noch_offen", "belegdaten": { "aussteller": "Beispiel Software Ltd.",
        "belegdatum": "2026-03-31", "leistungsdatum": "2026-03-31", "rechnung_erhalten_am": "2026-03-31", "rechnungsnummer": "GK-2",
        "rows": [{ "category": "software_inland", "netto": "1000.00", "steuersatz": "19", "steuer": "190.00" }] } });
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.correct",
            json!({ "buchung_id": gebucht["buchung_id"], "neu": { "erfassung": ersatz } }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-03-31", "text": "Software", "belege": [h["beleg_id"]],
            "rows": [{ "konto": "6837", "side": "debit", "amount": "1000.00", "steuerschluessel": "VST_19" },
                     { "konto": "3300", "side": "credit", "amount": "1190.00" }] }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    // A Beleg waiting for its corrected invoice; the corrected invoice is the held Beleg.
    let w = i
        .beleg_mit(&t, &m, "GK-3", buerobedarf("GK-3"), flags(&["description_too_vague"]))
        .await;
    let v = i.vorgang(&t, &m, &w).await;
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": v["questions"][0]["question_id"], "answer": "wait_for_amendment" }),
    )
    .await;
    let mut e = i.vorgang(&t, &m, &w).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    i.ok(&t, &m, "buchung.record", e).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "incoming_invoice.receive_amendment",
            json!({ "beleg_id": w["beleg_id"], "zugang": "2026-04-02", "berichtigung_beleg_id": h["beleg_id"] }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    // Its own corrected invoice without a Beleg of its own: the Beleg read before its Buchung passes.
    i.ok(
        &t,
        &m,
        "incoming_invoice.receive_amendment",
        json!({ "beleg_id": w["beleg_id"], "zugang": "2026-04-02" }),
    )
    .await;
    i.ende().await;
}

/// A Beleg the reading found no complete invoice (flags invoice_to_request, description_too_vague)
/// asks the person: deduct anyway, wait for the corrected invoice, or without Vorsteuer for good
/// (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Warten auf eine berichtigte
/// Eingangsrechnung", Regel 1; review fix38 M4). Checking the Belegdaten does not settle it; the
/// answer does and is kept to: after "without", a capture with Vorsteuer is refused. A purchase
/// that needs a useful life is booked only with one recorded (kb buchfuehrung/hardware-gwg-
/// nutzungsdauer.md, "Rückfrage, nicht Entscheidung der Software").
#[tokio::test]
async fn slow_a_beleg_that_is_no_complete_invoice_asks_deduct_wait_or_without() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("gate-mangel@example.com").await;
    let b = i
        .beleg_mit(&t, &m, "GM-1", buerobedarf("GM-1"), flags(&["invoice_to_request"]))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = &v["questions"][0];
    assert_eq!(
        q["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["wait_for_amendment", "without_vorsteuer"],
        "no invoice character: no deduct anyway (re-lesen-009): {v}"
    );
    let mut mit = v["proposal"]["erfassung"].clone();
    mit["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": mit["belegdaten"] }),
    )
    .await;
    let (s, r) = i.cmd(&t, &m, "buchung.record", mit.clone()).await;
    assert_eq!(s, 422, "a check of the Belegdaten does not settle it: {r}");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "without_vorsteuer" }),
    )
    .await;
    let (s, r) = i.cmd(&t, &m, "buchung.record", mit).await;
    assert_eq!(s, 422, "the answer is kept to: {r}");
    let e = i.vorgang(&t, &m, &b).await["proposal"]["erfassung"].clone();
    assert_eq!(e["belegdaten"]["rows"][0]["steuerschluessel"], "VST_KEINE", "{e}");
    i.ok(&t, &m, "buchung.record", e).await;
    // A vague description keeps all three ways; only the Vorsteuer waits: the expense books
    // without Vorsteuer before the answer (re-lesen-006, -008).
    let vage = i
        .beleg_mit(&t, &m, "GM-3", buerobedarf("GM-3"), flags(&["description_too_vague"]))
        .await;
    let v = i.vorgang(&t, &m, &vage).await;
    let q = &v["questions"][0];
    assert_eq!(q["choices"].as_array().unwrap().len(), 3, "{v}");
    let mut e = v["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    let mut ohne = e.clone();
    ohne["belegdaten"]["rows"] =
        json!([{ "category": "buerobedarf", "steuerschluessel": "VST_KEINE", "brutto": "119.00" }]);
    assert_eq!(i.cmd(&t, &m, "buchung.record", e.clone()).await.0, 422);
    i.ok(&t, &m, "buchung.record", ohne).await;
    let vage = i
        .beleg_mit(&t, &m, "GM-4", buerobedarf("GM-4"), flags(&["description_too_vague"]))
        .await;
    let v = i.vorgang(&t, &m, &vage).await;
    let q = &v["questions"][0];
    let mut e = v["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    // Deduct anyway needs a reason (re-lesen-012); answered with one, the log keeps actor, time
    // and reason (re-lesen-010).
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "deduct" }),
        )
        .await;
    assert_eq!(s, 422, "no reason: {r}");
    let (s, r) = i
        .post(
            "/v1/commands/question.answer",
            &t,
            Some(&m),
            json!({ "payload": { "question_id": q["question_id"], "answer": "deduct" }, "rationale": "Steuernummer auf früheren Rechnungen" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let mut db = i.admin().await;
    let (actor, grund): (Value, Option<String>) = sqlx::query_as(
        "select actor, begruendung from command_log where command = 'question.answer' and payload->>'question_id' = $1",
    )
    .bind(q["question_id"].as_str().unwrap())
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert!(
        !actor.is_null() && grund.as_deref() == Some("Steuernummer auf früheren Rechnungen"),
        "{actor}"
    );
    i.ok(&t, &m, "buchung.record", e).await;
    let n = i
        .beleg_mit(&t, &m, "GM-2", buerobedarf("GM-2"), flags(&["useful_life_choice"]))
        .await;
    let mut e = i.vorgang(&t, &m, &n).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    let (s, r) = i.cmd(&t, &m, "buchung.record", e.clone()).await;
    assert_eq!(s, 422, "{r}");
    // A kind without one proposed useful life needs the years (re-lesen-011).
    e["belegdaten"]["rows"][0]["wirtschaftsgut"] = json!({ "selbstaendig_nutzbar": true, "kind": "bga_sonstige" });
    let (s, r) = i.cmd(&t, &m, "buchung.record", e).await;
    assert!(s == 422 && r.to_string().contains("Nutzungsdauer zu wählen"), "{r}");
    i.ende().await;
}

/// Belegdaten of a complete domestic invoice, 1,200.00 net at 19 Prozent, of a supply on `tag`
/// (synthetic; catalog re-eingang-001 and -014).
fn vollstaendige_rechnung(n: &str, tag: &str) -> Value {
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    json!({ "belegart": f("rechnung"), "aussteller": f("Beratung Muster GmbH"), "aussteller_anschrift": f("Musterweg 1, 12345 Musterstadt"),
        "aussteller_steuernummer": f("12/345/67890"), "empfaenger": f("Muster GmbH"), "empfaenger_anschrift": f("Musterstraße 1, 12345 Musterstadt"), // leakguard: allow
        "belegdatum": f(tag), "leistungsdatum": f(tag), "rechnungsnummer": f(n), "brutto": f("1428.00"), "leistung": f("Beratung"),
        "zeilen": [{ "kategorie": f("beratung"), "netto": f("1200.00"), "steuersatz": f("19"), "steuer": f("228.00"), "brutto": f("1428.00") }] })
}

/// The invoice checks of the capture run when a Beleg is read (review od-ext-reading-gaps 1a to 1c):
/// a PDF invoice from an issuer at home for a supply of 2028, when an e-invoice was due, asks the
/// three ways and proposes no Vorsteuer before the answer (kb accounting/e-rechnung.md,
/// "Vorsteuerabzug bei falschem Format"; BMF vom 15.10.2024, Rn. 56 to 59; catalog re-eingang-014);
/// an invoice a cent above the small-amount limit with only the data of § 33 UStDV warns once per
/// missing datum of § 14 Abs. 4 Satz 1 UStG, by its code (catalog re-eingang-004). Both wait for the
/// person, typed in `case.get` `held`.
#[tokio::test]
async fn slow_the_invoice_checks_of_the_capture_hold_a_read_beleg() {
    let i = start().await;
    let (t, m) = i.gmbh("pruefung-lesen@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let bon = json!({ "belegart": f("rechnung"), "aussteller": f("Muster Markt"), "aussteller_anschrift": f("Marktplatz 1, 12345 Musterstadt"),
        "belegdatum": f("2026-03-30"), "brutto": f("250.01"), "leistung": f("Büromaterial"),
        "zeilen": [{ "kategorie": f("buerobedarf"), "steuersatz": f("19"), "brutto": f("250.01") }] });
    let b = i.beleg_gelesen(&t, &m, "PL-1", bon).await;
    let mut w: Vec<String> = codes(&b)
        .into_iter()
        .filter_map(|c| c.strip_prefix("invoice_detail_missing.").map(String::from))
        .collect();
    w.sort();
    assert_eq!(
        w,
        [
            "entgelt",
            "leistungszeitpunkt",
            "name_anschrift_empfaenger",
            "rechnungsnummer",
            "steuernummer_leistender",
            "steuersatz_und_betrag"
        ],
        "{b}"
    );
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(v["held"], json!({ "codes": ["invoice_detail_missing"] }), "{v}");
    // Only net and rate were read, 240.00 at 19 Prozent: 285.60 gross, above the limit.
    let netto = json!({ "belegart": f("rechnung"), "aussteller": f("Muster Markt"), "aussteller_anschrift": f("Marktplatz 1, 12345 Musterstadt"),
        "belegdatum": f("2026-03-30"), "leistung": f("Büromaterial"),
        "zeilen": [{ "kategorie": f("buerobedarf"), "steuersatz": f("19"), "netto": f("240.00") }] });
    let b = i.beleg_gelesen(&t, &m, "PL-1N", netto).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        (&v["held"], &v["amount"]),
        (&json!({ "codes": ["invoice_detail_missing"] }), &json!("285.60")),
        "{v}"
    );
    // E-invoice due: a supply of 2028.
    i.clock.set("2028-03-01T09:00:00Z".parse().unwrap());
    let (t, m) = i.gmbh("pruefung-lesen-2028@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let b = i
        .beleg_gelesen(&t, &m, "PL-2", vollstaendige_rechnung("PL-2", "2028-02-10"))
        .await;
    assert!(codes(&b).contains(&"e_invoice_required".to_string()), "{b}");
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(v["held"], json!({ "codes": ["e_invoice_required"] }), "{v}");
    assert!(v["proposal"].is_null(), "{v}");
    let q = &v["questions"][0];
    assert_eq!(
        q["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "wait_for_amendment",
            "objektiver_nachweis",
            "uebergangsregel_angenommen",
            "without_vorsteuer"
        ],
        "{v}"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2028-02-10", "text": "Beratung", "belege": [b["beleg_id"]],
        "rows": [{ "konto": "6837", "side": "debit", "amount": "1200.00", "steuerschluessel": "VST_19" },
                 { "konto": "3300", "side": "credit", "amount": "1428.00" }] }),
        )
        .await;
    assert!(
        s == 422 && r.to_string().contains("keine E-Rechnung"),
        "no Vorsteuer before the answer: {r}"
    );
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "objektiver_nachweis" }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(v["held"].is_null(), "{v}");
    let mut e = v["proposal"]["erfassung"].clone();
    assert_eq!(e["e_rechnung_weg"], "objektiver_nachweis", "{v}");
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2028-02-10");
    i.ok(&t, &m, "buchung.record", e).await;
    i.ende().await;
}

/// A Beleg read as `sonstiges` that shows a tax rate gets no ready Vorsteuer: the capture refuses
/// Vorsteuer on that kind ("no invoice", § 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG), so the reading holds
/// it too (kb buchfuehrung/hinweise-beim-lesen-eines-belegs.md: a document without invoice character
/// "hält die Vorsteuer an"). Whether it is an invoice follows what it bills, not its name (§ 14 Abs. 1
/// UStG), so the invoice check runs by its amount: a cent above the small-amount limit with only the
/// data of § 33 UStDV warns per missing datum (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md,
/// "Kleinbetragsrechnung und Fahrausweis": "250,01 nicht", "Rechnung über 250 Euro mit nur den
/// Mindestangaben", "Folgen für die Software"; catalog re-eingang-004). Without tax shown nothing changes.
#[tokio::test]
async fn slow_a_beleg_read_as_no_invoice_holds_its_vorsteuer() {
    let i = start().await;
    let (t, m) = i.gmbh("sonstiges-lesen@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let bon = |art: &str, brutto: &str, satz: Option<&str>| {
        let mut zeile = json!({ "kategorie": f("buerobedarf"), "brutto": f(brutto) });
        if let Some(s) = satz {
            zeile["steuersatz"] = f(s);
        }
        json!({ "belegart": f(art), "aussteller": f("Muster Fachhandel"), "aussteller_anschrift": f("Marktplatz 1, 12345 Musterstadt"),
            "belegdatum": f("2026-03-30"), "brutto": f(brutto), "leistung": f("Bürostuhl"), "zeilen": [zeile] })
    };
    let b = i
        .beleg_gelesen(&t, &m, "SO-1", bon("sonstiges", "250.01", Some("19")))
        .await;
    let mut w: Vec<String> = codes(&b)
        .into_iter()
        .filter_map(|c| c.strip_prefix("invoice_detail_missing.").map(String::from))
        .collect();
    w.sort();
    assert_eq!(
        w,
        [
            "entgelt",
            "leistungszeitpunkt",
            "name_anschrift_empfaenger",
            "rechnungsnummer",
            "steuernummer_leistender",
            "steuersatz_und_betrag"
        ],
        "{b}"
    );
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        v["held"],
        json!({ "codes": ["invoice_detail_missing", "not_an_invoice"] }),
        "{v}"
    );
    // Below the limit with the data of § 33 UStDV: no missing datum, still no invoice by its kind.
    let b = i
        .beleg_gelesen(&t, &m, "SO-2", bon("sonstiges", "59.50", Some("19")))
        .await;
    assert!(codes(&b).contains(&"not_an_invoice".to_string()), "{b}");
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(v["held"], json!({ "codes": ["not_an_invoice"] }), "{v}");
    let mut e = v["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    e["belegdaten"]["leistungsdatum"] = json!("2026-03-30");
    let (s, r) = i.cmd(&t, &m, "buchung.record", e).await;
    assert!(s == 422 && r.to_string().contains("keine Rechnung"), "{r}");
    // No tax shown: no Vorsteuer can arise, nothing holds.
    let b = i.beleg_gelesen(&t, &m, "SO-3", bon("sonstiges", "40.00", None)).await;
    assert!(i.vorgang(&t, &m, &b).await["held"].is_null(), "{b}");
    // The same receipt read as a Kleinbetragsrechnung passes.
    let b = i
        .beleg_gelesen(&t, &m, "SO-4", bon("kleinbetragsrechnung", "71.40", Some("19")))
        .await;
    assert!(i.vorgang(&t, &m, &b).await["held"].is_null(), "{b}");
    i.ende().await;
}

/// The E-Rechnung status of every Beleg (review od-ext-reading-gaps 2): an XML invoice file that
/// is no well-formed XML is no E-Rechnung but a sonstige Rechnung, with its validation report kept
/// (kb accounting/e-rechnung-erzeugen-xrechnung-und-zugferd.md, section 6 "Validierung"; catalog
/// re-eingang-015 Datei 1), and is not sent to the reading port; a PDF read by the port is a
/// sonstige Rechnung without a report.
#[tokio::test]
async fn slow_every_beleg_states_whether_it_is_an_e_rechnung() {
    let i = start().await;
    let (t, m) = i.gmbh("e-rechnung-status@example.com").await;
    let kaputt = b"<?xml version=\"1.0\"?><Invoice><ID>R-1</ID><IssueDate>2026-03-01";
    let d = i
        .ok(&t, &m, "file.store", json!({ "media_type": "application/xml", "content": base64::engine::general_purpose::STANDARD.encode(kaputt) }))
        .await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    assert!(codes(&b).contains(&"e_invoice_malformed".to_string()), "{b}");
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    let e = &g["e_invoice"];
    assert_eq!(
        (
            &e["is_e_invoice"],
            &e["classification"],
            &e["validation_report"]["file_hash"]
        ),
        (&json!(false), &json!("sonstige_rechnung"), &d["hash"]),
        "{g}"
    );
    assert!(!e["validation_report"]["findings"].as_array().unwrap().is_empty());
    assert!(g["reading_failure"].is_null() && g["belegdaten"].is_null(), "{g}");
    let p = i.beleg_gelesen(&t, &m, "ES-1", buerobedarf("ES-1")).await;
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": p["beleg_id"] })).await;
    assert_eq!(
        g["e_invoice"],
        json!({ "is_e_invoice": false, "classification": "sonstige_rechnung" })
    );
    i.ende().await;
}

/// A received credit note whose issuer is no Geschäftspartner but has a booked invoice of the
/// Mandant is a correction of that invoice (review od-ext-reading-gaps 3; kb buchfuehrung/skonto-
/// anzahlung-forderungsausfall.md, "Erhaltene Gutschrift", rules 1 to 3 and 6): its Vorschlag
/// takes Kategorie and Steuerschlüssel from the original's line and the amounts from the
/// correction, as a refund on its date against the open rest; `beleg.get` names kind and original.
#[tokio::test]
async fn slow_a_correction_of_a_booked_invoice_is_proposed_and_linked() {
    let i = start().await;
    let (t, m) = i.gmbh("gutschrift-vorschlag@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let o = i.beleg_gelesen(&t, &m, "GC-1", buerobedarf("GC-1")).await;
    let mut e = i.vorgang(&t, &m, &o).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    e["paid"] = json!("noch_offen");
    let ob = i.ok(&t, &m, "buchung.record", e).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let gs = json!({ "belegart": f("credit_note"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-03-31"),
        "rechnungsnummer": f("GS-7"), "corrects_invoice_number": f("GC-1"), "brutto": f("59.50"),
        "zeilen": [{ "steuersatz": f("19"), "brutto": f("59.50") }] });
    let b = i.beleg_gelesen(&t, &m, "GC-2", gs).await;
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(
        g["credit_note"],
        json!({ "kind": "correction", "corrects_beleg_id": o["beleg_id"], "corrects_invoice_number": "GC-1" }),
        "{g}"
    );
    let v = i.vorgang(&t, &m, &b).await;
    assert!(v["questions"].as_array().unwrap().is_empty(), "{v}");
    let mut e = v["proposal"]["erfassung"].clone();
    let z = &e["belegdaten"]["rows"][0];
    assert_eq!(
        (
            &e["refund"],
            &e["refunded_on"],
            &e["paid"],
            &z["category"],
            &z["steuerschluessel"],
            &z["brutto"],
            &z["steuer"]
        ),
        (
            &json!(true),
            &json!("2026-03-31"),
            &json!("noch_offen"),
            &json!("buerobedarf"),
            &json!("VST_19"),
            &json!("59.50"),
            &json!("9.50")
        ),
        "{v}"
    );
    assert!(
        v["held"]["codes"].as_array().unwrap().contains(&json!("credit_note")),
        "{v}"
    );
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-31");
    i.ok(&t, &m, "buchung.record", e).await;
    // Booked, it reduces the open rest of the invoice it corrects (rule 3).
    let op = i
        .q(&t, &m, "open_item.get", json!({ "open_item_id": ob["buchung_id"] }))
        .await;
    assert_eq!(op["remainder"], json!("59.50"), "{op}");
    // Without a reference the kind is asked; the person's answers lead to the same Vorschlag.
    let ohne = json!({ "belegart": f("credit_note"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-03-31"),
        "rechnungsnummer": f("GS-8"), "brutto": f("23.80"), "zeilen": [{ "steuersatz": f("19"), "brutto": f("23.80") }] });
    let b = i.beleg_gelesen(&t, &m, "GC-3", ohne).await;
    for (art, antwort, inputs) in [
        ("credit_note_kind", "corrects_received_invoice", json!({})),
        (
            "credit_note_original",
            "original_given",
            json!({ "corrects_invoice_number": "GC-1" }),
        ),
    ] {
        let v = i.vorgang(&t, &m, &b).await;
        let q = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["kind"] == art && q["state"] == "offen")
            .unwrap_or_else(|| panic!("{art}: {v}"))
            .clone();
        i.ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": antwort, "inputs": inputs }),
        )
        .await;
    }
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["steuer"],
        json!("3.80"),
        "{v}"
    );
    i.ende().await;
}

/// A correction of an invoice paid at its capture (its payment is in its own Buchung) is a refund of consideration
/// already paid (kb buchfuehrung/skonto-anzahlung-forderungsausfall.md, "Erhaltene Gutschrift", rule 3; Abschnitt
/// 17.1 Abs. 2 Satz 3 UStAE): no Vorschlag, the warning says it counts when the money comes back.
#[tokio::test]
async fn slow_a_correction_of_an_invoice_paid_at_capture_counts_on_refund() {
    let i = start().await;
    let (t, m) = i.gmbh("gutschrift-bezahlt@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let o = i.beleg_gelesen(&t, &m, "GB-1", buerobedarf("GB-1")).await;
    let mut e = i.vorgang(&t, &m, &o).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    e["paid"] = json!("bank");
    i.ok(&t, &m, "buchung.record", e).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let ohne = json!({ "belegart": f("credit_note"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-03-31"),
        "rechnungsnummer": f("GS-9"), "brutto": f("23.80"), "zeilen": [{ "steuersatz": f("19"), "brutto": f("23.80") }] });
    let b = i.beleg_gelesen(&t, &m, "GB-2", ohne).await;
    let mut last = Value::Null;
    for (art, antwort, inputs) in [
        ("credit_note_kind", "corrects_received_invoice", json!({})),
        (
            "credit_note_original",
            "original_given",
            json!({ "corrects_invoice_number": "GB-1" }),
        ),
    ] {
        let v = i.vorgang(&t, &m, &b).await;
        let q = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["kind"] == art && q["state"] == "offen")
            .unwrap_or_else(|| panic!("{art}: {v}"))
            .clone();
        last = i
            .ok(
                &t,
                &m,
                "question.answer",
                json!({ "question_id": q["question_id"], "answer": antwort, "inputs": inputs }),
            )
            .await;
    }
    assert!(last.to_string().contains("credit_note_on_refund"), "{last}");
    i.ende().await;
}

/// The example of the kb (skonto-anzahlung-forderungsausfall.md, "Erhaltene Gutschrift", Nummer 3;
/// catalog ja-abschluss-052): a correction of 357.00 to an invoice of 1,190.00 paid with 952.00
/// books 238.00 (38.00 less Vorsteuer in February), closes the open rest, and the check before the
/// close lists the 119.00 on consideration already paid as open.
#[tokio::test]
async fn slow_a_correction_above_the_open_rest_is_listed_before_the_close() {
    let i = start().await;
    let (t, m) = i.gmbh("gutschrift-rest@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let rechnung = json!({ "belegart": f("rechnung"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-01-12"),
        "leistungsdatum": f("2026-01-12"), "rechnungsnummer": f("GR-1"), "brutto": f("1190.00"), "leistung": f("Bürobedarf"),
        "zeilen": [{ "kategorie": f("buerobedarf"), "netto": f("1000.00"), "steuersatz": f("19"), "steuer": f("190.00"), "brutto": f("1190.00") }] });
    let o = i.beleg_gelesen(&t, &m, "GR-1", rechnung).await;
    i.no_asset(&t, &m, &o, "consumption").await;
    let mut e = i.vorgang(&t, &m, &o).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-01-12");
    e["paid"] = json!("noch_offen");
    let ob = i.ok(&t, &m, "buchung.record", e).await;
    i.ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": ob["buchung_id"], "amount": "952.00" }], "date": "2026-01-26", "weg": "bank" }))
        .await;
    let gs = json!({ "belegart": f("credit_note"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-02-20"),
        "rechnungsnummer": f("GK-1"), "corrects_invoice_number": f("GR-1"), "brutto": f("357.00"),
        "zeilen": [{ "steuersatz": f("19"), "steuer": f("57.00"), "brutto": f("357.00") }] });
    let b = i.beleg_gelesen(&t, &m, "GK-1", gs).await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    assert_eq!(e["belegdaten"]["rows"][0]["brutto"], json!("238.00"), "{v}");
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-02-20");
    i.ok(&t, &m, "buchung.record", e).await;
    let op = i
        .q(&t, &m, "open_item.get", json!({ "open_item_id": ob["buchung_id"] }))
        .await;
    assert_eq!(op["remainder"], json!("0.00"), "{op}");
    assert_eq!(i.kz(&t, &m, "ustva-2026-02", "66").await.as_deref(), Some("-38"));
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
    let c = w["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["schluessel"] == "gutschrift_rest")
        .unwrap_or_else(|| panic!("{w}"))
        .clone();
    assert_eq!(c["stand"], "hinweis", "{c}");
    assert!(c["posten"].to_string().contains("119,00"), "{c}");
    i.ende().await;
}

/// Received Anzahlungen booked by hand (catalog ja-euer-034, numbers 1, 5 and 6): line 16 by the key, asked and not
/// counted where no key says how the supply is taxed; a Kleinunternehmer's in 12; its reversal takes it off again.
#[tokio::test]
async fn slow_a_received_anzahlung_without_german_tax_is_never_silently_line_16() {
    let i = start().await;
    i.clock.set("2026-12-20T09:00:00Z".parse().unwrap());
    for ku in [false, true] {
        let (t, m) = i.natuerlich(&format!("euer-anzahlung-{ku}@example.com")).await;
        i.ok(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat",
            "kleinunternehmer": ku, "gewinnermittlung": "einnahmenueberschuss" }),
        )
        .await;
        let zeile = async |nr: u64| {
            let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
            e["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|z| z["nr"] == nr)
                .and_then(|z| z["wert"].as_str().map(str::to_string))
                .unwrap_or_default()
        };
        let post = async |key: Value, betrag: &str| {
            i.ok(&t, &m, "buchung.post", json!({ "date": "2026-12-02", "text": "Anzahlung", "leistungsdatum": "2026-12-02",
                "eigenbeleg": { "rationale": "Zahlungseingang", "empfaenger": "Muster GmbH", "zweck": "Anzahlung" }, "rows": [
                { "konto": "1800", "side": "debit", "amount": betrag },
                { "konto": "3250", "side": "credit", "amount": betrag, "steuerschluessel": key }] }))
                .await["buchung_id"]
                .clone()
        };
        let eu = post(json!(if ku { "KLEINUNTERNEHMER" } else { "NSTB_EU_B2B" }), "400.00").await;
        let summe = [zeile(12).await, zeile(13).await, zeile(16).await, zeile(23).await];
        let soll = if ku {
            ["400.00", "", "", "400.00"]
        } else {
            ["", "", "400.00", "400.00"]
        };
        assert_eq!(summe, soll);
        let offen = post(Value::Null, "250.00").await;
        let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
        let frage = format!("zeile.advance.{}", offen.as_str().unwrap());
        assert!(
            e["questions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|q| q["schluessel"] == frage.as_str()),
            "{e}"
        );
        assert_eq!(zeile(23).await, "400.00", "asked, not counted");
        // The sale of an asset.
        i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": frage, "wert": "19", "reason": "Angabe der Inhaberin" })).await;
        assert_eq!((zeile(19).await, zeile(23).await), ("250.00".into(), "650.00".into()));
        i.ok_grund(&t, &m, "buchung.storno", json!({ "buchung_id": eu })).await;
        assert_eq!(zeile(23).await, "250.00");
        // Reversed before the answer: nothing to ask, of neither Buchung.
        let advances = async || {
            let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
            let q = e["questions"].as_array().unwrap();
            q.iter()
                .filter(|q| q["schluessel"].as_str().unwrap().starts_with("zeile.advance."))
                .count()
        };
        let weg = post(Value::Null, "70.00").await;
        assert_eq!(advances().await, 1);
        i.ok_grund(&t, &m, "buchung.storno", json!({ "buchung_id": weg })).await;
        assert_eq!(advances().await, 0);
        // Balances carried forward were received before.
        let vortrag = post(Value::Null, "90.00").await;
        let mut db = i.admin().await;
        for x in [
            "set session_replication_role = replica".to_string(),
            format!(
                "update buchung set erfassung = '{{\"saldenvortrag\": 2025}}' where id = '{}'",
                vortrag.as_str().unwrap()
            ),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(x)).execute(&mut db).await.unwrap();
        }
        assert_eq!((advances().await, zeile(23).await.as_str()), (0, "250.00"));
    }
    i.ende().await;
}

/// Money back after the correction of a paid invoice with two rates (catalog ja-euer-035, number 1): the bank line
/// on the invoice closes with the booked correction, and the Einnahmenüberschussrechnung counts it on the corrected
/// line only.
#[tokio::test]
async fn slow_money_back_after_the_correction_of_a_paid_invoice() {
    let i = start().await;
    i.clock.set("2026-12-14T09:00:00Z".parse().unwrap());
    let (t, m) = i.natuerlich("zurueck-korrektur@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false, "gewinnermittlung": "einnahmenueberschuss" })).await;
    let bank = i
        .ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE{}{:018}", "00", 1), "opening_balance": "10000.00", "opened_on": "2026-01-01" }))
        .await["bank_account_id"]
        .clone();
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let b = i.beleg(&t, &m, "ZK-1", "0.00").await;
    let o = i.ok(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": "Papier Muster KG",
        "belegdatum": "2026-03-03", "leistungsdatum": "2026-03-03", "rechnung_erhalten_am": "2026-03-03", "rechnungsnummer": "ZK-1",
        "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }, { "category": "buerobedarf", "netto": "1000.00", "steuersatz": "7" }] } })).await["buchung_id"].clone();
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": o, "amount": "2260.00" }], "date": "2026-03-17", "weg": "bank" }),
    )
    .await;
    let gs = json!({ "belegart": f("credit_note"), "aussteller": f("Papier Muster KG"), "belegdatum": f("2026-04-07"),
        "rechnungsnummer": f("ZG-1"), "corrects_invoice_number": f("ZK-1"), "brutto": f("214.00"),
        "zeilen": [{ "netto": f("200.00"), "steuersatz": f("7"), "steuer": f("14.00"), "brutto": f("214.00") }] });
    let c = i.beleg_gelesen(&t, &m, "ZG-1", gs).await;
    i.ok(&t, &m, "buchung.record", json!({ "beleg_id": c["beleg_id"], "erstattung": true, "refunded_on": "2026-05-10", "paid": "noch_offen", "belegdaten": {
        "rows": [{ "category": "buerobedarf", "netto": "200.00", "steuersatz": "7" }] } })).await;
    let u = i.umsatz(&t, &m, &bank, "214.00", "10214.00").await;
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u, "posten": [o] }),
    )
    .await;
    let op = i.q(&t, &m, "open_item.get", json!({ "open_item_id": o })).await;
    assert_eq!(op["remainder"], json!("0.00"), "{op}");
    i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": "zeile.6815", "wert": "52", "reason": "Angabe der Inhaberin" })).await;
    let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    let zeile = |nr: u64| {
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["nr"] == nr)
            .map(|z| z["wert"].clone())
    };
    assert_eq!(
        (zeile(52), zeile(58)),
        (Some(json!("1800.00")), Some(json!("246.00"))),
        "{e}"
    );
    i.ende().await;
}

/// A customer's self-billing credit note showing 19 percent on a 7 percent supply (kb skonto-
/// anzahlung-forderungsausfall.md, "Erhaltene Gutschrift", Nummer 5; catalog re-eingang-032,
/// ustva-kor-gutschrift-14-2-002, ustva-ku-020): booking it is refused until the person objects or
/// declares the excess; the amounts come from the credit note's total (1,190.00 x 7 / 107 = 77.85,
/// Entgelt 1,112.15 in February, excess 112.15 in Kennzahl 69 in March), the receivable stays
/// 1,190.00; a Kleinunternehmer can only object. Showing 7 percent on a 19 percent supply is no
/// question: 1,070.00 x 19 / 119 = 170.84 with a hint (ustva-kor-gutschrift-14-2-005).
#[tokio::test]
async fn slow_a_self_billing_credit_note_showing_too_much_tax_needs_the_choice() {
    let i = start().await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    for (mail, ku, satz, variante) in [
        ("gs-regel@example.com", false, "19", "gleich"),
        ("gs-minder@example.com", false, "19", "minder"),
        ("gs-bezahlt@example.com", false, "19", "bezahlt"),
        ("gs-klein@example.com", true, "19", ""),
        ("gs-niedrig@example.com", false, "7", ""),
    ] {
        let (t, m) = i.gmbh(mail).await;
        i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": ku })).await;
        let (steuer, brutto) = if satz == "19" {
            ("190.00", "1190.00")
        } else {
            ("70.00", "1070.00")
        };
        let felder = json!({ "belegart": f("credit_note"), "aussteller": f("Handel Muster AG"), "belegdatum": f("2026-03-03"),
            "leistungsdatum": f("2026-02-27"), "rechnungsnummer": f("GS-1"), "brutto": f(brutto),
            "zeilen": [{ "netto": f("1000.00"), "steuersatz": f(satz), "steuer": f(steuer), "brutto": f(brutto) }] });
        let b = i.beleg_gelesen(&t, &m, mail, felder).await;
        for (art, antwort) in [
            ("credit_note_kind", "bills_own_supply"),
            ("self_billing_agreement", "agreed"),
        ] {
            let v = i.vorgang(&t, &m, &b).await;
            let q = v["questions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|q| q["kind"] == art && q["state"] == "offen")
                .unwrap_or_else(|| panic!("{art}: {v}"))
                .clone();
            i.ok(
                &t,
                &m,
                "question.answer",
                json!({ "question_id": q["question_id"], "answer": antwort }),
            )
            .await;
        }
        let kategorie = match (ku, satz) {
            (true, _) => "erloes_kleinunternehmer",
            (false, "19") => "erloes_inland_7",
            _ => "erloes_inland_19",
        };
        let record = |wahl: Option<&str>| {
            let mut e = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "issuer": "Handel Muster AG",
                "belegdatum": "2026-03-03", "leistungsdatum": "2026-02-27", "rows": [{ "category": kategorie }] } });
            if let Some(w) = wahl {
                e["self_billing_tax"] = json!(w);
            }
            e
        };
        if satz == "7" {
            // A key's rows below the document's total: refused, not booked with the total (an amount
            // limit reads the rows; review revpol R2).
            let key = i
                .ok(
                    &t,
                    &m,
                    "api_key.create",
                    json!({ "name": "Programm", "approval_classes": ["ledger_write"] }),
                )
                .await;
            let key: Uuid = key["id"].as_str().unwrap().parse().unwrap();
            let mut klein = record(None);
            klein["belegdaten"]["rows"][0]["brutto"] = json!("1.00");
            klein["belegdaten"]["rows"][0]["steuersatz"] = json!("19");
            let r = i
                .exec_als(Actor::ApiSchluessel { id: key }, &m, "buchung.record", klein)
                .await;
            assert_eq!(r.unwrap_err().code, decuma_commands::Code::Validation);
            let r = i.ok(&t, &m, "buchung.record", record(None)).await;
            assert!(codes(&r).contains(&"self_billing_tax_too_low".to_string()), "{r}");
            assert_eq!(
                (
                    i.kz(&t, &m, "ustva-2026-02", "81").await.as_deref(),
                    i.kz(&t, &m, "ustva-2026-02", "z13.steuer").await.as_deref(),
                    i.kz(&t, &m, "ustva-2026-03", "69").await,
                ),
                (Some("899"), Some("170.84"), None),
            );
            continue;
        }
        let (s, r) = i.cmd(&t, &m, "buchung.record", record(None)).await;
        assert_eq!(s, 422, "{r}");
        let (s, r) = i.cmd(&t, &m, "buchung.record", record(Some("declare_excess"))).await;
        if ku {
            assert_eq!(s, 422, "a Kleinunternehmer only objects: {r}");
            let r = i.ok(&t, &m, "buchung.record", record(Some("object"))).await;
            assert!(codes(&r).contains(&"self_billing_objected".to_string()), "{r}");
        } else {
            assert_eq!(s, 200, "{r}");
            assert_eq!(
                (
                    i.kz(&t, &m, "ustva-2026-02", "86").await.as_deref(),
                    i.kz(&t, &m, "ustva-2026-02", "z14.steuer").await.as_deref(),
                    i.kz(&t, &m, "ustva-2026-03", "69").await.as_deref(),
                ),
                (Some("1112"), Some("77.85"), Some("112.15")),
            );
            let op = i
                .q(&t, &m, "open_item.get", json!({ "open_item_id": r["buchung_id"] }))
                .await;
            assert_eq!(op["remainder"], json!("1190.00"), "{op}");
            // Objection after the declaration: no Storno back into March (ustva-kor-gutschrift-14-2-009);
            // what the customer owes afterwards decides (-004, -006 to -008; op-gutschrift-002, -003).
            let (s, e) = i
                .cmd(&t, &m, "buchung.storno", json!({ "buchung_id": r["buchung_id"] }))
                .await;
            assert_eq!(s, 409, "{e}");
            if variante != "minder" {
                i.ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": r["buchung_id"], "amount": "1190.00" }], "date": "2026-03-20", "weg": "bank" }))
                    .await;
            }
            let einspruch = |total: Option<&str>, rueck: Option<&str>| json!({ "buchung_id": r["buchung_id"], "reached_customer_on": "2026-04-15", "total_after_objection": total, "excess_repaid_on": rueck });
            let kz = async |p: &str| {
                (
                    i.kz(&t, &m, p, "69").await,
                    i.kz(&t, &m, p, "86").await,
                    i.kz(&t, &m, p, "z14.steuer").await,
                )
            };
            let s = |x: &str| Some(x.to_string());
            match variante {
                "gleich" => {
                    // Without the answer a question (-008); above the total refused.
                    let (st, e) = i
                        .cmd(&t, &m, "credit_note.record_objection", einspruch(None, None))
                        .await;
                    assert_eq!(st, 422, "{e}");
                    assert!(e.to_string().contains("schuldet dein Kunde"), "{e}");
                    let (st, e) = i
                        .cmd(&t, &m, "credit_note.record_objection", einspruch(Some("1200.00"), None))
                        .await;
                    assert_eq!(st, 422, "{e}");
                    // Unchanged total: Kennzahl 69 only, in the period it reached the customer, paid or not.
                    let o = i
                        .ok(&t, &m, "credit_note.record_objection", einspruch(Some("1190.00"), None))
                        .await;
                    assert_eq!(o["date"], "2026-04-15", "{o}");
                    assert_eq!(kz("ustva-2026-04").await, (s("-112.15"), None, None));
                    assert_eq!(i.kz(&t, &m, "ustva-2026-03", "69").await, s("112.15"));
                    let april = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
                    assert!(
                        !april["checks"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|c| c["code"] == "zeitraum_offen" && c["ok"] == false),
                        "{april}"
                    );
                }
                "minder" => {
                    // Reduced and unpaid: Kennzahl 69 and the supply in the receipt period; the
                    // Forderung falls to 1,070.00.
                    let o = i
                        .ok(&t, &m, "credit_note.record_objection", einspruch(Some("1070.00"), None))
                        .await;
                    assert_eq!(
                        (o["base_reduction"].as_str(), o["tax_reduction"].as_str()),
                        (Some("112.15"), Some("7.85")),
                        "{o}"
                    );
                    assert_eq!(kz("ustva-2026-04").await, (s("-112.15"), s("-112"), s("-7.85")));
                    let op = i
                        .q(&t, &m, "open_item.get", json!({ "open_item_id": r["buchung_id"] }))
                        .await;
                    assert_eq!(op["remainder"], json!("1070.00"), "{op}");
                }
                _ => {
                    // Reduced and paid: only once the difference is repaid (the later day).
                    let (st, e) = i
                        .cmd(&t, &m, "credit_note.record_objection", einspruch(Some("1070.00"), None))
                        .await;
                    assert_eq!(st, 409, "{e}");
                    let o = i
                        .ok(
                            &t,
                            &m,
                            "credit_note.record_objection",
                            einspruch(Some("1070.00"), Some("2026-05-10")),
                        )
                        .await;
                    assert_eq!(o["date"], "2026-05-10", "{o}");
                    assert_eq!(kz("ustva-2026-04").await, (None, None, None));
                    assert_eq!(kz("ustva-2026-05").await, (s("-112.15"), s("-112"), s("-7.85")));
                }
            }
        }
    }
    i.ende().await;
}

impl I {
    /// A customer's credit note of 2026-03-03 over a supply of 2026-02-27, 7 percent, showing 190.00
    /// tax on 1,000.00, with the excess declared (Kennzahl 69 112.15 in March): the Buchung. `zwei`
    /// adds a position of 500.00 at 19 percent.
    async fn declared_credit_note(&self, t: &str, m: &str, n: &str, paid: &str, zwei: bool) -> Value {
        let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
        let mut zeilen = vec![
            json!({ "netto": f("1000.00"), "steuersatz": f("19"), "steuer": f("190.00"), "brutto": f("1190.00") }),
        ];
        let mut rows = vec![json!({ "category": "erloes_inland_7", "brutto": "1190.00" })];
        if zwei {
            zeilen.push(
                json!({ "netto": f("500.00"), "steuersatz": f("19"), "steuer": f("95.00"), "brutto": f("595.00") }),
            );
            rows.push(json!({ "category": "erloes_inland_19", "brutto": "595.00" }));
        }
        let felder = json!({ "belegart": f("credit_note"), "aussteller": f("Handel Muster AG"), "belegdatum": f("2026-03-03"),
            "leistungsdatum": f("2026-02-27"), "rechnungsnummer": f("GS-1"),
            "brutto": f(if zwei { "1785.00" } else { "1190.00" }), "zeilen": zeilen });
        let b = self.beleg_gelesen(t, m, n, felder).await;
        for (art, antwort) in [
            ("credit_note_kind", "bills_own_supply"),
            ("self_billing_agreement", "agreed"),
        ] {
            let v = self.vorgang(t, m, &b).await;
            let q = v["questions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|q| q["kind"] == art && q["state"] == "offen")
                .unwrap_or_else(|| panic!("{art}: {v}"))
                .clone();
            self.ok(
                t,
                m,
                "question.answer",
                json!({ "question_id": q["question_id"], "answer": antwort }),
            )
            .await;
        }
        self.ok(t, m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": paid, "self_billing_tax": "declare_excess",
            "belegdaten": { "issuer": "Handel Muster AG", "belegdatum": "2026-03-03", "leistungsdatum": "2026-02-27", "rows": rows } }))
            .await
    }
    /// (Kennzahl 69, 86, tax of 86) of a Voranmeldung.
    async fn kz_gutschrift(&self, t: &str, m: &str, p: &str) -> (Option<String>, Option<String>, Option<String>) {
        (
            self.kz(t, m, p, "69").await,
            self.kz(t, m, p, "86").await,
            self.kz(t, m, p, "z14.steuer").await,
        )
    }
    /// Soll minus Haben of a Konto up to a day.
    async fn konto_saldo(&self, t: &str, m: &str, konto: &str, bis: &str) -> rust_decimal::Decimal {
        self.q(t, m, "konto.ledger_sheet", json!({ "konto": konto, "bis": bis }))
            .await["closing_balance"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }
    /// One bank movement of 2026-05-10; the balance continues from 10,000.00.
    async fn umsatz(&self, t: &str, m: &str, konto: &Value, betrag: &str, saldo: &str) -> Value {
        let r = self
            .ok(t, m, "bank_transaction.deliver", json!({ "bank_account_id": konto,
                "opening_balance": { "amount": "10000.00", "date": "2026-05-10" },
                "closing_balance": { "amount": saldo, "date": "2026-05-10" },
                "umsaetze": [{ "posting_date": "2026-05-10", "amount": betrag, "name": "Handel Muster AG", "remittance_info": "Rueckzahlung" }] }))
            .await;
        r["bank_transaction_ids"][0].clone()
    }
}

/// The objection to a credit note whose excess was declared, under Istversteuerung and paid at once
/// (kb skonto-anzahlung-forderungsausfall.md, Nummer 5, Punkt 5c; catalog ustva-kor-gutschrift-
/// 14-2-010, -011, -013, op-gutschrift-004 to -006): not yet paid only Kennzahl 69 falls and the later
/// payment is taxed out of the new total, the check of the Konten „nicht fällig“ stays level; paid in
/// full both fall on the repayment day, matched to the imported movement; partly above the new total
/// and a receipt in a later period than the repayment are left to the person.
#[tokio::test]
async fn slow_an_objection_under_ist_and_paid_at_once() {
    let i = start().await;
    let s = |x: &str| Some(x.to_string());
    let minder = (s("-112.15"), s("-112"), s("-7.85"));
    let d = |x: &str| x.parse::<rust_decimal::Decimal>().unwrap();
    for (variante, art) in [
        ("offen", "ist"),
        ("teil", "ist"),
        ("bezahlt", "ist"),
        ("ueber", "ist"),
        ("ueber", "soll"),
        ("zurueck", "ist"),
        ("zurueck", "soll"),
        ("sofort", "ist"),
        ("sofort", "soll"),
        ("zwei", "soll"),
    ] {
        let (t, m) = match variante {
            "offen" => i.natuerlich(&format!("gs-{variante}-{art}@example.com")).await,
            _ => i.gmbh(&format!("gs-{variante}-{art}@example.com")).await,
        };
        i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": art, "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
        let bank = i
            .ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE{}{:018}", "00", 1), "opening_balance": "10000.00", "opened_on": "2026-01-01" }))
            .await["bank_account_id"]
            .clone();
        let paid = if variante == "sofort" { "bank" } else { "noch_offen" };
        let n = format!("{variante}-{art}");
        let r = i.declared_credit_note(&t, &m, &n, paid, variante == "zwei").await;
        let einspruch = |total: &str, zugang: &str, rueck: Option<&str>| json!({ "buchung_id": r["buchung_id"], "reached_customer_on": zugang, "total_after_objection": total, "excess_repaid_on": rueck });
        let zahlen = async |betrag: &str, tag: &str| {
            i.ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": r["buchung_id"], "amount": betrag }], "date": tag, "weg": "bank" })).await
        };
        let w = "credit_note.record_objection";
        match variante {
            "offen" | "teil" => {
                if variante == "teil" {
                    zahlen("500.00", "2026-03-20").await;
                }
                assert_eq!(i.kz(&t, &m, "ustva-2026-03", "69").await, s("112.15"));
                let o = i.ok(&t, &m, w, einspruch("1070.00", "2026-04-15", None)).await;
                assert_eq!(o["tax_reduction"], "7.85", "{o}");
                assert_eq!(
                    i.kz_gutschrift(&t, &m, "ustva-2026-04").await,
                    (s("-112.15"), None, None)
                );
                let april = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
                assert!(
                    !april["checks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|c| c["code"] == "zeitraum_offen" && c["ok"] == false),
                    "{april}"
                );
                let (rest, steuer, umsatz) = if variante == "teil" {
                    ("570.00", "37.29", "532")
                } else {
                    ("1070.00", "70", "1000")
                };
                let op = i
                    .q(&t, &m, "open_item.get", json!({ "open_item_id": r["buchung_id"] }))
                    .await;
                assert_eq!(op["remainder"], json!(rest), "{op}");
                // The check „Umsatzsteuer nicht fällig“ counts the reduction.
                assert_eq!(i.konto_saldo(&t, &m, "3811", "2026-04-30").await, -d(steuer));
                if variante == "offen" {
                    i.ok(
                        &t,
                        &m,
                        "master_data.set_from",
                        json!({ "valid_from": "2026-01-01", "gewinnermittlung": "einnahmenueberschuss" }),
                    )
                    .await;
                    // Betriebseinnahme is what was paid, never the reduction: nothing so far.
                    let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
                    assert!(
                        !e["rows"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|z| [15, 17].contains(&z["nr"].as_u64().unwrap()) && z["wert"] != "0.00"),
                        "{e}"
                    );
                    zahlen(rest, "2026-05-12").await;
                    assert_eq!(
                        i.kz_gutschrift(&t, &m, "ustva-2026-05").await,
                        (None, s(umsatz), s(steuer))
                    );
                    continue;
                }
                let v = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
                let c = v["checks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["schluessel"] == "umsatzsteuer_nicht_faellig")
                    .cloned();
                assert_eq!(c.unwrap()["stand"], "geprueft", "{v}");
                zahlen(rest, "2026-05-12").await;
                assert_eq!(
                    i.kz_gutschrift(&t, &m, "ustva-2026-05").await,
                    (None, s(umsatz), s(steuer))
                );
                assert!(i.konto_saldo(&t, &m, "3811", "2026-05-31").await.is_zero());
            }
            "bezahlt" => {
                zahlen("1190.00", "2026-03-20").await;
                assert_eq!(
                    i.kz_gutschrift(&t, &m, "ustva-2026-03").await,
                    (s("112.15"), s("1112"), s("77.85"))
                );
                assert_eq!(i.cmd(&t, &m, w, einspruch("1070.00", "2026-04-15", None)).await.0, 409);
                i.ok(&t, &m, w, einspruch("1070.00", "2026-04-15", Some("2026-05-10")))
                    .await;
                assert_eq!(i.kz_gutschrift(&t, &m, "ustva-2026-04").await, (None, None, None));
                assert_eq!(i.kz_gutschrift(&t, &m, "ustva-2026-05").await, minder);
                let op = i
                    .q(&t, &m, "open_item.get", json!({ "open_item_id": r["buchung_id"] }))
                    .await;
                assert_eq!(op["remainder"], json!("0.00"), "no refund left to book: {op}");
            }
            "ueber" => {
                zahlen("1150.00", "2026-03-20").await;
                let (st, e) = i
                    .cmd(&t, &m, w, einspruch("1070.00", "2026-04-15", Some("2026-05-10")))
                    .await;
                assert_eq!(
                    (st, e["error"]["code"].as_str().or(e["code"].as_str())),
                    (403, Some("needs_human")),
                    "{e}"
                );
                assert!(e.to_string().contains("je Zeitraum von Hand"), "{e}");
            }
            "zurueck" => {
                // Repaid as a returned payment of the open item before the objection is recorded.
                zahlen("1190.00", "2026-03-20").await;
                let u = i.umsatz(&t, &m, &bank, "-120.00", "9880.00").await;
                i.ok(
                    &t,
                    &m,
                    "bank_transaction.assign",
                    json!({ "bank_transaction_id": u, "posten": [r["buchung_id"]] }),
                )
                .await;
                let (st, e) = i.cmd(&t, &m, w, einspruch("1070.00", "2026-06-15", None)).await;
                assert_eq!(st, 403, "{e}");
                let o = i.ok(&t, &m, w, einspruch("1070.00", "2026-04-15", None)).await;
                assert_eq!(o["date"], "2026-05-10", "{o}");
                assert_eq!(i.kz_gutschrift(&t, &m, "ustva-2026-04").await, (None, None, None));
                assert_eq!(i.kz_gutschrift(&t, &m, "ustva-2026-05").await, minder);
                let op = i
                    .q(&t, &m, "open_item.get", json!({ "open_item_id": r["buchung_id"] }))
                    .await;
                assert_eq!(op["remainder"], json!("0.00"), "{op}");
            }
            "sofort" => {
                let u = i.umsatz(&t, &m, &bank, "-120.00", "9880.00").await;
                let (st, e) = i.cmd(&t, &m, w, einspruch("1070.00", "2026-04-15", None)).await;
                assert_eq!(st, 409, "{e}");
                let (st, e) = i
                    .cmd(&t, &m, w, einspruch("1070.00", "2026-06-15", Some("2026-05-10")))
                    .await;
                assert_eq!(st, 403, "received in a later period than the repayment: {e}");
                let vor = i.konto_saldo(&t, &m, "1800", "2026-05-31").await;
                let o = i
                    .ok(&t, &m, w, einspruch("1070.00", "2026-04-15", Some("2026-05-10")))
                    .await;
                assert_eq!(
                    (o["date"].as_str(), &o["bank_transaction_id"]),
                    (Some("2026-05-10"), &u),
                    "{o}"
                );
                assert_eq!(i.kz_gutschrift(&t, &m, "ustva-2026-04").await, (None, None, None));
                assert_eq!(i.kz_gutschrift(&t, &m, "ustva-2026-05").await, minder);
                assert_eq!(
                    i.konto_saldo(&t, &m, "1800", "2026-05-31").await,
                    vor - d("120"),
                    "one Buchung"
                );
                let b = i
                    .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u }))
                    .await;
                assert!(b.to_string().contains(o["buchung_id"].as_str().unwrap()), "{b}");
            }
            _ => {
                let (st, e) = i.cmd(&t, &m, w, einspruch("1665.00", "2026-04-15", None)).await;
                assert_eq!(st, 403, "{e}");
                assert!(e.to_string().contains("jedes Steuersatzes"), "{e}");
                assert_eq!(i.kz(&t, &m, "ustva-2026-04", "69").await, None);
            }
        }
    }
    i.ende().await;
}

/// A restaurant Beleg of 2026 captured by hand (kb bewirtung-und-gemischt-genutzte-kosten.md,
/// "Ergebnis", Erfassung von Hand; catalog re-lesen-013): the reading's finding of a dish at 19
/// percent holds a capture at 19 percent; without itemised positions 19 percent alone asks "only
/// drinks?" (2.85 Vorsteuer after the answer), both rates book as captured (1.40 + 1.90) with the
/// hint of Rn. 6.
#[tokio::test]
async fn slow_a_restaurant_bill_held_by_a_dish_at_19_percent_holds_the_hand_capture() {
    let i = start().await;
    let (t, m) = i.gmbh("bewirtung-hand@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let zeile = |satz: &str, brutto: &str| json!({ "steuersatz": f(satz), "brutto": f(brutto) });
    let beleg = |n: &str, tag: &str, zeilen: Vec<Value>, positions: Value| {
        json!({ "belegart": f("bewirtung_beleg"), "aussteller": f("Gasthaus Muster"), "belegdatum": f(tag), "leistungsdatum": f(tag),
            "rechnungsnummer": f(n), "zeilen": zeilen, "positions": positions })
    };
    let erfassen = |b: &Value, tag: &str, rows: Vec<(&str, &str)>, nur_getraenke: bool| {
        json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": { "issuer": "Gasthaus Muster", "belegdatum": tag, "leistungsdatum": tag,
            "rows": rows.iter().map(|(s, br)| json!({ "category": "bewirtung", "steuersatz": s, "brutto": br })).collect::<Vec<_>>() },
            "bewirtung": { "occasion": "Projektbesprechung", "participants": ["Erika Muster"], "only_drinks": nur_getraenke } })
    };
    let b1 = i
        .beleg_gelesen(
            &t,
            &m,
            "BW-1",
            beleg(
                "BW-1",
                "2026-03-11",
                vec![zeile("19", "23.80")],
                json!([{ "text": f("Rumpsteak"), "steuersatz": f("19"), "brutto": f("23.80") }]),
            ),
        )
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            erfassen(&b1, "2026-03-11", vec![("19", "23.80")], false),
        )
        .await;
    assert_eq!(s, 409, "the finding holds the hand capture: {r}");
    // re-lesen-014: "only drinks" never lifts it; without Vorsteuer the capture passes.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            erfassen(&b1, "2026-03-11", vec![("19", "23.80")], true),
        )
        .await;
    assert_eq!(s, 409, "only_drinks does not lift the finding: {r}");
    let mut ohne = erfassen(&b1, "2026-03-11", vec![("19", "23.80")], false);
    ohne["belegdaten"]["rows"][0]["steuerschluessel"] = json!("VST_KEINE");
    i.ok(&t, &m, "buchung.record", ohne).await;
    assert_eq!(i.kz(&t, &m, "ustva-2026-03", "66").await, None);
    // A logged correction showing the flagged position is a drink lifts it: 23.80 x 19 / 119 = 3.80.
    let b4 = i
        .beleg_gelesen(
            &t,
            &m,
            "BW-4",
            beleg(
                "BW-4",
                "2026-03-12",
                vec![zeile("19", "23.80")],
                json!([{ "text": f("Fischers Helles"), "steuersatz": f("19"), "brutto": f("23.80") }]),
            ),
        )
        .await;
    assert_eq!(
        i.cmd(
            &t,
            &m,
            "buchung.record",
            erfassen(&b4, "2026-03-12", vec![("19", "23.80")], false)
        )
        .await
        .0,
        409,
        "the word list took the drink for a dish"
    );
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b4["beleg_id"], "belegdaten": { "issuer": "Gasthaus Muster", "belegdatum": "2026-03-12",
        "leistungsdatum": "2026-03-12", "rows": [{ "category": "bewirtung", "steuersatz": "19", "brutto": "23.80" }],
        "positions": [{ "text": "Fischers Helles", "steuersatz": "19", "brutto": "23.80", "drink": true }] } }),
    )
    .await;
    assert!(
        i.vorgang(&t, &m, &b4).await["held"]
            .to_string()
            .find("bewirtung_food")
            .is_none()
    );
    let mut e4 = erfassen(&b4, "2026-03-12", vec![("19", "23.80")], false);
    e4["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-12");
    i.ok(&t, &m, "buchung.record", e4).await;
    assert_eq!(i.kz(&t, &m, "ustva-2026-03", "66").await.as_deref(), Some("3.8"));
    let b2 = i
        .beleg_gelesen(
            &t,
            &m,
            "BW-2",
            beleg("BW-2", "2026-04-02", vec![zeile("19", "17.85")], json!([])),
        )
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            erfassen(&b2, "2026-04-02", vec![("19", "17.85")], false),
        )
        .await;
    assert_eq!(s, 422, "19 percent alone asks: {r}");
    i.ok(
        &t,
        &m,
        "buchung.record",
        erfassen(&b2, "2026-04-02", vec![("19", "17.85")], true),
    )
    .await;
    let b3 = i
        .beleg_gelesen(
            &t,
            &m,
            "BW-3",
            beleg(
                "BW-3",
                "2026-04-01",
                vec![zeile("7", "21.40"), zeile("19", "11.90")],
                json!([]),
            ),
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            erfassen(&b3, "2026-04-01", vec![("7", "21.40"), ("19", "11.90")], false),
        )
        .await;
    assert!(codes(&r).contains(&"bewirtung_items_unclear".to_string()), "{r}");
    assert_eq!(i.kz(&t, &m, "ustva-2026-04", "66").await.as_deref(), Some("6.15"));
    i.ende().await;
}

/// A reading flag that decides whether an amount is declared holds the proposal (ADR 0039):
/// an Irish issuer showing German tax (kb umsatzsteuer/reverse-charge-eingangsleistungen.md,
/// "Rückfragen bei einer Rechnung aus dem Ausland"; catalog ustva-rc-falscher-ausweis-001/-002)
/// gets no Vorsteuer proposal, from the decision port or from a Kategorie the reader put on the
/// line; no `case.ready`; the person picks among the § 13b / Erwerb Kategorien, which book
/// RC_EU_19 on the net amount while unpaid and refuse once the shown tax is paid (base open).
#[tokio::test]
async fn slow_a_tax_shown_without_basis_holds_the_proposal_and_never_proposes_vorsteuer() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("steuerausweis@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let felder = |n: &str, kategorie: Option<&str>| {
        let mut z =
            json!({ "netto": f("1000.00"), "steuersatz": f("19"), "steuer": f("190.00"), "brutto": f("1190.00") });
        if let Some(k) = kategorie {
            z["kategorie"] = f(k);
        }
        json!({ "belegart": f("rechnung"), "aussteller": f("Beispiel Software Ltd."), "issuer_ust_idnr": f("IE1234567AB"), // leakguard: allow
            "belegdatum": f("2026-03-31"), "leistungsdatum": f("2026-03-31"), "rechnungsnummer": f(n),
            "brutto": f("1190.00"), "leistung": f("Software licence"), "zeilen": [z] })
    };
    let flagged: decuma_ports::ReadingOutcome =
        serde_json::from_value(json!({ "outcome": "flagged", "flags": [{ "code": "tax_shown_without_basis" }] }))
            .unwrap();
    let mut held = vec![];
    for (n, kategorie) in [("BS-1", None), ("BS-2", Some("software_inland"))] {
        i.entscheidung.danach(antwort(&[("software_inland", 0.97)]));
        let bytes = pdf(n);
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
        i.fake.outcome(&hash, flagged.clone());
        let b = i.beleg_gelesen(&t, &m, n, felder(n, kategorie)).await;
        let v = i.vorgang(&t, &m, &b).await;
        assert!(v["proposal"].is_null(), "{n}: no Vorschlag from the shown tax: {v}");
        assert_eq!(v["state"], "rueckfrage", "{n}: {v}");
        let mut db = i.admin().await;
        let bereit: i64 =
            sqlx::query_scalar("select count(*) from event where type = 'case.ready' and payload->>'beleg_id' = $1")
                .bind(b["beleg_id"].as_str().unwrap())
                .fetch_one(&mut db)
                .await
                .unwrap();
        assert_eq!(bereit, 0, "{n}: held, no Regel and no decision acts");
        let r = &v["questions"][0];
        assert_eq!(r["kind"], "kategorie_waehlen", "{v}");
        let mut codes_r: Vec<&str> = r["antworten"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["code"].as_str().unwrap())
            .collect();
        codes_r.sort();
        assert_eq!(
            codes_r,
            [
                "domestic_establishment",
                "domestic_warehouse",
                "none_of_these",
                "plattform_eu",
                "software_eu",
                "werbung_eu",
                "werklieferung"
            ],
            "{v}"
        );
        held.push((b.clone(), v));
    }
    assert!(i.entscheidung.gefragt().is_empty(), "the decision port is not asked");
    // The person's Kategorie: § 13b on the net amount while unpaid, no Vorsteuer from the shown tax.
    let (b, v) = &held[0];
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v["questions"][0]["question_id"], "answer": "software_eu" }),
        )
        .await;
    // A licence above the limit: an asset or not is the next question.
    assert_eq!(a["state"], "rueckfrage", "{a}");
    i.no_asset(&t, &m, b, "ongoing_service").await;
    let v = i.vorgang(&t, &m, b).await;
    // The answered question no longer holds the case (repin37); the capture gate stays.
    assert!(v["held"].is_null(), "{v}");
    let e = v["proposal"]["erfassung"].clone();
    let gebucht = i.ok(&t, &m, "buchung.record", e.clone()).await;
    let g = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": gebucht["buchung_id"] }))
        .await;
    let s = g.to_string();
    assert!(s.contains("RC_EU_19") && !s.contains("VST_19"), "{g}");
    let kz = |k: &'static str| i.kz(&t, &m, "ustva-2026-03", k);
    assert_eq!(
        (kz("46").await, kz("47").await, kz("67").await, kz("66").await),
        (Some("1000".into()), Some("190".into()), Some("190".into()), None),
        "catalog ustva-rc-falscher-ausweis-002"
    );
    // The goods came from a warehouse in Germany (§ 3 Abs. 6 Satz 1 UStG): the issuer owes the
    // tax, the Vorschlag of the reading books it as Vorsteuer, Kennzahl 66 (review fix36 M2).
    let (b, v) = &held[1];
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v["questions"][0]["question_id"], "answer": "domestic_warehouse" }),
        )
        .await;
    assert_eq!(a["state"], "rueckfrage", "{a}");
    i.no_asset(&t, &m, b, "consumption").await;
    let mut e = i.vorgang(&t, &m, b).await["proposal"]["erfassung"].clone();
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-31");
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(kz("66").await, Some("190".into()));
    // A Werklieferung: no Vorschlag, the next step names § 13b Abs. 2 Nr. 1 UStG.
    let b3 = i
        .beleg_mit(
            &t,
            &m,
            "BS-3",
            felder("BS-3", None),
            flags(&["tax_shown_without_basis"]),
        )
        .await;
    let v3 = i.vorgang(&t, &m, &b3).await;
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v3["questions"][0]["question_id"], "answer": "werklieferung" }),
        )
        .await;
    assert!(
        a["state"] == "gelesen" && codes_of(&a).contains(&"werklieferung".to_string()),
        "{a}"
    );
    assert!(i.vorgang(&t, &m, &b3).await["proposal"].is_null());
    // While the question is open only a key whose tax the recipient owes books: no Vorsteuer and
    // no line without tax that drops the reverse charge (review fix38 M3).
    let b4 = i
        .beleg_mit(
            &t,
            &m,
            "BS-4",
            felder("BS-4", None),
            flags(&["tax_shown_without_basis"]),
        )
        .await;
    let ohne = json!({ "beleg_id": b4["beleg_id"], "paid": "noch_offen", "belegdaten": { "aussteller": "Beispiel Software Ltd.",
        "belegdatum": "2026-03-31", "leistungsdatum": "2026-03-31", "rechnungsnummer": "BS-4",
        "rows": [{ "category": "software_inland", "steuerschluessel": "VST_KEINE", "brutto": "1190.00" }] } });
    let (s4, r4) = i.cmd(&t, &m, "buchung.record", ohne).await;
    assert_eq!(s4, 422, "{r4}");
    // An establishment at home needs its German USt-IdNr. on the invoice; this one names only the
    // Irish number (kb table "Weist die Rechnung Steuer aus?"; review fix38 L5).
    let v4 = i.vorgang(&t, &m, &b4).await;
    let (s4, r4) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v4["questions"][0]["question_id"], "answer": "domestic_establishment" }),
        )
        .await;
    assert_eq!(s4, 422, "{r4}");
    // Paid on the Beleg and the base open while the tax shown is not refunded: refused unless the
    // capture states it unpaid (catalog ustva-rc-falscher-ausweis-001; review fix36 M1).
    let b5 = i
        .beleg_mit(
            &t,
            &m,
            "BS-5",
            felder("BS-5", None),
            flags(&["tax_shown_without_basis", "already_paid"]),
        )
        .await;
    let v5 = i.vorgang(&t, &m, &b5).await;
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": v5["questions"][0]["question_id"], "answer": "software_eu" }),
    )
    .await;
    let e = i.vorgang(&t, &m, &b5).await["proposal"]["erfassung"].clone();
    let (s5, r5) = i.cmd(&t, &m, "buchung.record", e).await;
    assert_eq!(s5, 422, "{r5}");
    assert!(
        r5.to_string().contains("noch offen") || r5.to_string().contains("noch_offen"),
        "{r5}"
    );
    // The issuer's corrected invoice without German tax replaces the original: one capture, net
    // base, period of the supply; the original is linked and its case closed (catalog
    // ustva-rc-falscher-ausweis-004).
    let mut k = felder("BS-5K", Some("software_eu"));
    k["corrects_invoice_number"] = f("BS-5");
    k["zeilen"][0] = json!({ "netto": f("1000.00"), "brutto": f("1000.00"), "kategorie": f("software_eu") });
    k["brutto"] = f("1000.00");
    let bk = i.beleg_gelesen(&t, &m, "BS-5K", k).await;
    let mut ek = i.vorgang(&t, &m, &bk).await["proposal"]["erfassung"].clone();
    ek["paid"] = json!("bank");
    let r = i.ok(&t, &m, "buchung.record", ek).await;
    assert!(codes_of(&r).contains(&"original_replaced".to_string()), "{r}");
    assert_eq!(i.vorgang(&t, &m, &b5).await["state"], "gebucht");
    assert_eq!(kz("46").await, Some("2000".into()));
    // BS-1, captured unpaid on its net amount, is paid later with the tax shown: the excess is no
    // Vorsteuer and no change of the base; asked whether it is refunded, "not refunded" refused
    // (catalog ustva-rc-falscher-ausweis-003).
    let konto = i.ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 3), "opening_balance": "5000.00", "opened_on": "2026-01-01" })).await;
    let u = i.ok(&t, &m, "bank_transaction.deliver", json!({ "bank_account_id": konto["bank_account_id"],
        "opening_balance": { "amount": "5000.00", "date": "2026-03-31" }, "closing_balance": { "amount": "3810.00", "date": "2026-03-31" },
        "umsaetze": [{ "posting_date": "2026-03-31", "amount": "-1190.00", "name": "Beispiel Software Ltd.", "remittance_info": "BS-1" }] })).await;
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u["bank_transaction_ids"][0], "posten": [gebucht["buchung_id"]] }),
    )
    .await;
    assert_eq!(kz("46").await, Some("2000".into()), "no change of the base");
    let mut db = i.admin().await;
    let q: Uuid = sqlx::query_scalar(
        "select id from rueckfrage where art = 'ueberzahlung' and bezug->>'tax_shown_paid' = 'true'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q, "answer": "nicht_erstattet" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q, "answer": "wird_erstattet" }),
    )
    .await;
    i.ende().await;
}

/// German tax shown by an issuer at home who may not show it (a Kleinunternehmer): the question on
/// who owes it opens for him too, with the answers of an issuer at home and none preselected; "may
/// not show tax" proposes the gross amount without Vorsteuer and refuses Vorsteuer from it (kb
/// reverse-charge-eingangsleistungen.md, "Ausgewiesene deutsche Steuer ohne erkennbare Grundlage",
/// catalog ustva-rc-steuerschuldner-001 and -003).
#[tokio::test]
async fn slow_a_domestic_issuer_showing_tax_without_basis_is_asked_who_owes_it() {
    let i = start_entscheidung().await;
    // After the Beleg's dates: a Belegdatum after the instance's day is a reading finding, and a
    // Belegdatum in doubt is asked first (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
    // "Datum, dessen Lesart der Beleg nicht festlegt", Nummer 2 and 5).
    i.clock.set("2026-08-03T09:00:00Z".parse().unwrap());
    let (t, m) = i.gmbh("inlandsausweis@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let felder = json!({ "belegart": f("rechnung"), "aussteller": f("Muster Werkstatt"),
        "aussteller_steuernummer": f("21/815/08150"), // leakguard: allow
        "belegdatum": f("2026-05-12"), "leistungsdatum": f("2026-05-12"), "rechnungsnummer": f("MW-1"),
        "brutto": f("119.00"), "leistung": f("Reparatur"),
        "zeilen": [{ "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00"), "kategorie": f("buerobedarf") }] });
    let b = i
        .beleg_mit(&t, &m, "MW-1", felder, flags(&["tax_shown_without_basis"]))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(v["proposal"].is_null(), "{v}");
    let r = &v["questions"][0];
    let mut codes_r: Vec<&str> = r["antworten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["code"].as_str().unwrap())
        .collect();
    codes_r.sort();
    assert_eq!(
        codes_r,
        ["issuer_may_not_show_tax", "issuer_owes", "none_of_these"],
        "{v}"
    );
    assert!(r["vorschlag"].is_null(), "no answer preselected: {r}");
    // Without an answer nothing books, not even without Vorsteuer (Regel 4).
    let ohne = json!({ "beleg_id": b["beleg_id"], "belegdaten": { "aussteller": "Muster Werkstatt",
        "belegdatum": "2026-05-12", "leistungsdatum": "2026-05-12", "rechnungsnummer": "MW-1",
        "rows": [{ "category": "buerobedarf", "steuerschluessel": "VST_KEINE", "brutto": "119.00" }] } });
    assert_eq!(i.cmd(&t, &m, "buchung.record", ohne.clone()).await.0, 422);
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": r["question_id"], "answer": "issuer_may_not_show_tax" }),
        )
        .await;
    assert!(codes_of(&a).contains(&"issuer_may_not_show_tax".to_string()), "{a}");
    let e = i.vorgang(&t, &m, &b).await["proposal"]["erfassung"].clone();
    assert!(
        e.to_string().contains("VST_KEINE") && !e.to_string().contains("VST_19"),
        "{e}"
    );
    // Vorsteuer from it stays refused after the answer (Regel 3).
    let mut mit = ohne.clone();
    mit["belegdaten"]["rows"][0] = json!({ "category": "buerobedarf", "steuerschluessel": "VST_19", "netto": "100.00", "steuer": "19.00", "steuersatz": "19" });
    assert_eq!(i.cmd(&t, &m, "buchung.record", mit).await.0, 422);
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(i.kz(&t, &m, "ustva-2026-05", "66").await, None);
    i.ende().await;
}

/// Who owes the German tax shown by an issuer from Northern Ireland or of unknown seat (kb reverse-
/// charge-eingangsleistungen.md, "Ausgewiesene deutsche Steuer ohne erkennbare Grundlage", Regeln
/// 5 and 6; catalog ustva-rc-steuerschuldner-004 to -006): XI gets the third-country Kategorien
/// (never § 13b Abs. 1) and "goods from Northern Ireland", which books nothing while German tax is
/// shown; an unknown seat gets every answer, each naming its seat, and the seat chosen stays with
/// the issuer for its next invoice.
#[tokio::test]
async fn slow_northern_ireland_and_an_unknown_seat_name_the_seat_of_each_answer() {
    let i = start_entscheidung().await;
    // After the Beleg's dates: a Belegdatum after the instance's day is a reading finding, and a
    // Belegdatum in doubt is asked first (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
    // "Datum, dessen Lesart der Beleg nicht festlegt", Nummer 2 and 5).
    i.clock.set("2026-08-03T09:00:00Z".parse().unwrap());
    let (t, m) = i.gmbh("sitz@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let felder = |n: &str, aussteller: &str, ustid: Option<&str>| {
        let mut x = json!({ "belegart": f("rechnung"), "aussteller": f(aussteller), "belegdatum": f("2026-07-10"),
            "leistungsdatum": f("2026-07-08"), "rechnungsnummer": f(n), "brutto": f("595.00"), "leistung": f("Lizenz"),
            "zeilen": [{ "netto": f("500.00"), "steuersatz": f("19"), "steuer": f("95.00"), "brutto": f("595.00") }] });
        if let Some(u) = ustid {
            x["issuer_ust_idnr"] = f(u);
        }
        x
    };
    let antworten = |v: &Value| -> Vec<String> {
        v["questions"][0]["antworten"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["code"].as_str().unwrap().to_string())
            .collect()
    };
    let xi = i
        .beleg_mit(
            &t,
            &m,
            "XI-1",
            felder("XI-1", "Muster Ltd Belfast", Some("XI123456789")),
            flags(&["tax_shown_without_basis"]),
        ) // leakguard: allow
        .await;
    let v = i.vorgang(&t, &m, &xi).await;
    let a = antworten(&v);
    assert!(
        a.contains(&"goods_erwerb".into()) && a.contains(&"software_drittland".into()),
        "{v}"
    );
    assert!(!a.iter().any(|x| x.ends_with("_eu")), "no § 13b Abs. 1 for XI: {v}");
    let r = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v["questions"][0]["question_id"], "answer": "goods_erwerb" }),
        )
        .await;
    assert!(codes_of(&r).contains(&"goods_erwerb".to_string()), "{r}");
    assert!(i.vorgang(&t, &m, &xi).await["proposal"].is_null());
    // Unknown seat: every answer, the seat-dependent ones naming theirs; the choice stays.
    let u1 = i
        .beleg_mit(
            &t,
            &m,
            "U-1",
            felder("U-1", "Beispiel Cloud", None),
            flags(&["tax_shown_without_basis"]),
        )
        .await;
    let v = i.vorgang(&t, &m, &u1).await;
    let a = antworten(&v);
    for x in [
        "goods_erwerb",
        "werklieferung",
        "issuer_may_not_show_tax",
        "software_eu",
        "software_drittland",
    ] {
        assert!(a.contains(&x.to_string()), "{x}: {v}");
    }
    let texte = v["questions"][0].to_string();
    assert!(
        texte.contains("Nordirland") && texte.contains("Aussteller im Inland"),
        "{texte}"
    );
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": v["questions"][0]["question_id"], "answer": "software_eu" }),
    )
    .await;
    let u2 = i
        .beleg_mit(
            &t,
            &m,
            "U-2",
            felder("U-2", "Beispiel Cloud", None),
            flags(&["tax_shown_without_basis"]),
        )
        .await;
    let v2 = i.vorgang(&t, &m, &u2).await;
    let a = antworten(&v2);
    assert!(
        a.contains(&"software_eu".to_string()) && !a.contains(&"issuer_may_not_show_tax".to_string()),
        "seat EU kept: {a:?}"
    );
    // The question names the kept seat and lets the person change it (Regel 6).
    assert!(
        v2["questions"][0].to_string().contains("anderen EU-Staat sitzt") && a.contains(&"seat_change".to_string()),
        "{v2}"
    );
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": v2["questions"][0]["question_id"], "answer": "seat_change" }),
    )
    .await;
    let v2 = i.vorgang(&t, &m, &u2).await;
    let offen: Vec<&Value> = v2["questions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| q["state"] == "offen")
        .collect();
    let a: Vec<&str> = offen[0]["antworten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["code"].as_str().unwrap())
        .collect();
    assert!(
        a.contains(&"issuer_may_not_show_tax") && a.contains(&"software_drittland"),
        "{v2}"
    );
    // Goods "from another member state or Northern Ireland" keep no seat: a later service of that
    // issuer is offered both § 13b answers with their seat (ustva-rc-steuerschuldner-007).
    let g1 = i
        .beleg_mit(
            &t,
            &m,
            "G-1",
            felder("G-1", "Beispiel Handel", None),
            flags(&["tax_shown_without_basis"]),
        )
        .await;
    let v = i.vorgang(&t, &m, &g1).await;
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": v["questions"][0]["question_id"], "answer": "goods_erwerb" }),
    )
    .await;
    let g2 = i
        .beleg_mit(
            &t,
            &m,
            "G-2",
            felder("G-2", "Beispiel Handel", None),
            flags(&["tax_shown_without_basis"]),
        )
        .await;
    let a = antworten(&i.vorgang(&t, &m, &g2).await);
    assert!(
        a.contains(&"software_eu".to_string())
            && a.contains(&"software_drittland".to_string())
            && !a.contains(&"seat_change".to_string()),
        "no seat kept: {a:?}"
    );
    // An issuer with an XI USt-IdNr. under an EU service Kategorie is refused (-008); the help texts
    // name Northern Ireland (kat-aus-017, -018).
    let mut x = felder("XI-2", "Muster Ltd Belfast", Some("XI123456789")); // leakguard: allow
    x["zeilen"] = json!([{ "netto": f("500.00"), "brutto": f("500.00") }]);
    let xi2 = i.beleg_gelesen(&t, &m, "XI-2", x).await;
    let (st, e) = i
        .cmd(&t, &m, "buchung.record", json!({ "beleg_id": xi2["beleg_id"], "paid": "noch_offen", "belegdaten": { "issuer": "Muster Ltd Belfast",
            "issuer_ust_idnr": "XI123456789", "belegdatum": "2026-07-10", "leistungsdatum": "2026-07-08", "rows": [{ "category": "software_eu", "netto": "500.00", "steuersatz": "19" }] } })) // leakguard: allow
        .await;
    assert!(st == 422 && e.to_string().contains("Nordirland (XI)"), "{st} {e}");
    let k = i
        .q(&t, &m, "category.list", json!({ "date": "2026-07-10" }))
        .await
        .to_string();
    assert!(
        k.contains("Nicht für Nordirland") && k.contains("Auch Nordirland") && k.contains("Auch Ware aus Nordirland"),
        "{k}"
    );
    i.ende().await;
}

fn codes_of(r: &Value) -> Vec<String> {
    r["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["code"].as_str().map(String::from))
        .collect()
}

/// Two uncertain lines are one question (one open question per Beleg, #132): one choice per line
/// with its closed set and the preselected Kategorie; the answer gives each line as an input.
#[tokio::test]
async fn slow_two_uncertain_lines_are_one_question_with_a_choice_per_line() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("zwei-zeilen@example.com").await;
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.5)]));
    i.entscheidung.danach(antwort(&[("fachliteratur", 0.5)]));
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let zeilen = json!([
        { "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") },
        { "netto": f("50.00"), "steuersatz": f("7"), "steuer": f("3.50"), "brutto": f("53.50") },
    ]);
    let b = i.beleg_zeilen(&t, &m, "Z-2", "172.50", zeilen).await;
    let v = i.vorgang(&t, &m, &b).await;
    let r = v["questions"].as_array().unwrap();
    assert_eq!(r.len(), 1, "{v}");
    let inputs = &r[0]["choices"][0]["inputs"];
    assert_eq!(
        (
            inputs[0]["field"].as_str(),
            inputs[1]["field"].as_str(),
            inputs[1]["proposal"].as_str()
        ),
        (
            Some("zeilen.0.kategorie"),
            Some("zeilen.1.kategorie"),
            Some("fachliteratur")
        ),
        "{v}"
    );
    let (s, _) = i
        .cmd(&t, &m, "question.answer", json!({ "question_id": r[0]["question_id"], "answer": "by_line", "inputs": { "zeilen.0.kategorie": "buerobedarf" } }))
        .await;
    assert_eq!(s, 422, "every line is answered");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": r[0]["question_id"], "answer": "by_line",
                "inputs": { "zeilen.0.kategorie": "buerobedarf", "zeilen.1.kategorie": "fachliteratur" } }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    let z = &v["proposal"]["erfassung"]["belegdaten"]["rows"];
    assert_eq!(
        (z[0]["category"].as_str(), z[1]["category"].as_str()),
        (Some("buerobedarf"), Some("fachliteratur")),
        "{v}"
    );
    i.ende().await;
}

/// A Beleg with several lines: one question per line with the closed set for its rate; the
/// confident line waits, the uncertain line alone gets a Rückfrage, and its answer makes the split
/// Vorschlag; the reason names each line in the reader's language; usage is one Event per
/// decision; nothing is booked.
#[tokio::test]
async fn slow_the_decision_port_decides_per_line_and_asks_only_for_the_uncertain_line() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("zeilen@example.com").await;
    let mut a = antwort(&[("buerobedarf", 0.95)]);
    a.gruende = vec!["gegenpartei".into(), "betrag".into()];
    i.entscheidung.danach(a);
    i.entscheidung.danach(antwort(&[("fachliteratur", 0.5)]));
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let zeilen = json!([
        { "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") },
        { "netto": f("50.00"), "steuersatz": f("7"), "steuer": f("3.50"), "brutto": f("53.50") },
    ]);
    let b = i.beleg_zeilen(&t, &m, "Z-1", "172.50", zeilen).await;
    let gefragt = i.entscheidung.gefragt();
    assert_eq!(gefragt.len(), 2, "one question per line");
    assert_eq!(gefragt[1].kontext["zeile"]["nr"], 2);
    assert_eq!(gefragt[1].kontext["zeile"]["steuersatz"], "7");
    assert!(
        !gefragt[1].optionen.iter().any(|o| o == "telefon_internet"),
        "no 7 percent key"
    );
    // The rate read from the Beleg answers what a Kategorie asks about its tax (nachfrage).
    assert!(
        gefragt[1].optionen.iter().any(|o| o == "fachliteratur") && gefragt[1].optionen.len() > 1,
        "{:?}",
        gefragt[1].optionen
    );
    let v = i.vorgang(&t, &m, &b).await;
    let r = v["questions"].as_array().unwrap();
    assert_eq!((v["state"].as_str(), r.len()), (Some("rueckfrage"), 1), "{v}");
    assert_eq!(
        r[0]["question"],
        "Welche Kategorie passt zu Zeile 2 dieses Belegs (53,50 €)?"
    );
    // The most probable Kategorie below the threshold is preselected; the person confirms.
    assert_eq!(
        (r[0]["proposal"]["answer"].as_str(), r[0]["proposal"]["reason"].as_str()),
        (
            Some("fachliteratur"),
            Some("vorgeschlagen anhand der Angaben des Belegs")
        )
    );
    assert!(r[0]["antworten"].as_array().unwrap().len() > 1, "{r:?}");
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": r[0]["question_id"], "answer": "fachliteratur" }),
        )
        .await;
    assert_eq!(
        (a["state"].as_str(), a["buchung_id"].is_null()),
        (Some("vorgeschlagen"), true),
        "{a}"
    );
    let v = i.vorgang(&t, &m, &b).await;
    let z = &v["proposal"]["erfassung"]["belegdaten"]["rows"];
    assert_eq!(
        (z[0]["category"].as_str(), z[1]["category"].as_str()),
        (Some("buerobedarf"), Some("fachliteratur"))
    );
    assert_eq!(
        v["proposal"]["reason"],
        "Zeile 1: vorgeschlagen anhand von Aussteller und Betrag; Zeile 2: von dir gewählt"
    );
    let en: Value = i
        .http
        .post(format!("{}/v1/queries/case.get", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("accept-language", "en")
        .json(&json!({ "payload": { "case_id": b["case_id"] } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        en["proposal"]["reason"],
        "line 1: proposed from the issuer and the amount; line 2: chosen by you"
    );
    let mut db = i.admin().await;
    let n: i64 = sqlx::query_scalar("select count(*) from event where type = 'decision.usage'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 2, "one usage Event per decision");
    assert!(v["buchungen"].as_array().unwrap().is_empty());
    let gebucht = i.ok(&t, &m, "buchung.record", v["proposal"]["erfassung"].clone()).await;
    assert!(
        gebucht["buchung_id"].is_string(),
        "the split Vorschlag books: {gebucht}"
    );
    i.ende().await;
}

/// The decision rests on the facts it uses: another field "bitte prüfen" does not hold it back
/// (the Vorschlag preselects while the Vorgang waits for the check), an uncertain Aussteller does;
/// once a person corrected the Belegdaten, the decision runs again, once, logged.
#[tokio::test]
async fn slow_the_decision_ignores_unrelated_doubt_and_runs_again_once_after_a_correction() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("zweifel@example.com").await;
    let g = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let p = |w: &str| json!({ "wert": w, "zustand": "bitte_pruefen" });
    let zeile = json!([{ "netto": g("100.00"), "steuersatz": g("19"), "steuer": g("19.00"), "brutto": g("119.00") }]);
    let felder = |aussteller: Value, nummer: Value| {
        json!({ "belegart": g("rechnung"), "aussteller": aussteller, "belegdatum": g("2026-04-01"),
                "leistungsdatum": g("2026-04-01"), "rechnungsnummer": nummer, "brutto": g("119.00"),
                "leistung": g("Bürobedarf und Papier"), "zeilen": zeile })
    };
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
    let b = i
        .beleg_gelesen(&t, &m, "U-1", felder(g("Energie Muster AG"), p("U-1")))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        i.entscheidung.gefragt().len(),
        1,
        "an unsure Rechnungsnummer is no fact of the question"
    );
    assert_eq!(v["state"], "gelesen", "the person checks the field first: {v}");
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"],
        "buerobedarf"
    );
    assert_eq!(v["proposal"]["satz"], "Energie Muster AG, 119,00 € brutto");
    // The Eingang names the proposed Kategorie; a capture without one names no empty Kategorie.
    let e = i.q(&t, &m, "inbox.list", json!({})).await;
    let zeile = e["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["case_id"] == b["case_id"])
        .unwrap();
    assert_eq!(zeile["category"], "buerobedarf");
    let mut leer = v["proposal"]["erfassung"].clone();
    leer["belegdaten"]["rows"][0]["category"] = json!("");
    let (s, r) = i.cmd(&t, &m, "buchung.record", leer).await;
    assert_eq!(
        (s, r["detail"].as_str()),
        (422, Some("Zeile 1: Wähle eine Kategorie.")),
        "{r}"
    );
    let b = i
        .beleg_gelesen(&t, &m, "U-2", felder(p("Energie Muster AG"), g("U-2")))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        i.entscheidung.gefragt().len(),
        1,
        "an unsure Aussteller holds the decision back"
    );
    assert_eq!(
        (v["state"].as_str(), v["proposal"].is_null()),
        (Some("gelesen"), true),
        "{v}"
    );
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
    let korrektur = json!({ "beleg_id": b["beleg_id"], "belegdaten": {
        "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnungsnummer": "U-2", "brutto": "119.00", "leistung": "Bürobedarf und Papier",
        "rows": [{ "netto": "100.00", "steuersatz": "19", "steuer": "19.00", "brutto": "119.00" }] } });
    i.ok(&t, &m, "beleg_data.correct", korrektur).await;
    i.zustellen().await;
    i.zustellen().await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(i.entscheidung.gefragt().len(), 2, "asked once after the correction");
    assert_eq!(v["state"], "vorgeschlagen", "{v}");
    let mut db = i.admin().await;
    let log: i64 = sqlx::query_scalar(
        "select count(*) from command_log where command = 'case.propose_category' and payload->>'case_id' = $1",
    )
    .bind(b["case_id"].as_str().unwrap())
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(log, 2, "the reading and the correction, each logged");
    i.ende().await;
}

/// Booking a read Beleg writes a record of the person; a value the person kept keeps the reading
/// as its origin, only the changed one becomes theirs.
#[tokio::test]
async fn slow_a_value_kept_as_read_keeps_its_origin_after_booking() {
    let i = start().await;
    let (t, m) = i.gmbh("herkunft@example.com").await;
    let b = i.beleg_ohne_kategorie(&t, &m, "H-1").await;
    i.ok(&t, &m, "buchung.record", json!({
        "beleg_id": b["beleg_id"], "case_id": b["case_id"],
        "belegdaten": { "issuer": "Energie Muster GmbH", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnungsnummer": "H-1", "rows": [{ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19", "brutto": "119.00" }] },
    }))
    .await;
    let d = &i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await["belegdaten"];
    assert_eq!(d["quelle"], "person");
    let quelle = |k: &str| d["origin"][k]["source"].as_str().unwrap_or("-").to_string();
    assert_eq!(
        [
            "aussteller",
            "belegdatum",
            "rechnungsnummer",
            "zeilen.0.netto",
            "zeilen.0.steuersatz",
            "zeilen.0.kategorie"
        ]
        .map(quelle),
        ["person", "port", "port", "port", "port", "person"],
        "{d}"
    );
    i.ende().await;
}

/// A reading that failed retryably (a rate-limited provider) leaves the Beleg unread and says
/// so; a resend is the duplicate and points to reading it again; `beleg.read_again` reads it,
/// once: a read Beleg is not read again.
#[tokio::test]
async fn slow_a_failed_reading_is_read_again_by_command_not_by_a_resend() {
    let i = start().await;
    let (t, m) = i.gmbh("erneut@example.com").await;
    let bytes = pdf("R-1");
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    i.fake.setzen(
        &hash,
        json!({ "aussteller": f("Energie Muster AG"), "belegdatum": f("2026-04-01"), "brutto": f("119.00") }),
    );
    i.fake.fail_retryable(&hash);
    let d = i
        .ok(&t, &m, "file.store", json!({ "media_type": "application/pdf", "content": base64::engine::general_purpose::STANDARD.encode(&bytes) }))
        .await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    assert_eq!(
        (b["state"].as_str(), b["belegdaten"].is_null()),
        (Some("neu"), true),
        "{b}"
    );
    assert_eq!(b["warnings"][0]["code"], "not_read", "{b}");
    let beleg = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(
        (beleg["can_read_again"].as_bool(), beleg["reading_failure"].as_str()),
        (Some(true), Some("retryable")),
        "{beleg}"
    );
    let nochmal = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    assert_eq!(nochmal["beleg_id"], b["beleg_id"], "the duplicate: {nochmal}");
    assert!(
        nochmal["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "read_again"),
        "{nochmal}"
    );
    let r = i
        .ok(&t, &m, "beleg.read_again", json!({ "beleg_id": b["beleg_id"] }))
        .await;
    assert_eq!(
        (r["state"].as_str(), r["belegdaten"]["quelle"].as_str()),
        (Some("gelesen"), Some("port")),
        "{r}"
    );
    let (s, e) = i
        .cmd(&t, &m, "beleg.read_again", json!({ "beleg_id": b["beleg_id"] }))
        .await;
    assert_eq!(s, 409, "{e}");
    i.ende().await;
}

/// Without a decision port nothing changes: the read Beleg waits as before, no consumer is added.
#[tokio::test]
async fn slow_without_a_decision_port_a_read_beleg_without_kategorie_stays_as_it_was() {
    let i = start().await;
    let (t, m) = i.gmbh("ohne-entscheidung@example.com").await;
    let b = i.beleg_ohne_kategorie(&t, &m, "K-1").await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        (v["state"].as_str(), v["proposal"].is_null()),
        (Some("gelesen"), true),
        "{v}"
    );
    assert!(v["questions"].as_array().unwrap().is_empty());
    assert_eq!(decuma_arbeit::consumers(&i.app.exec).len(), 3);
    i.ende().await;
}

impl I {
    /// One Bankumsatz delivered on its own (so the decisions come in the order of the calls),
    /// continuing the balance; returns its id and its Vorgang.
    async fn umsatz_allein(
        &self,
        t: &str,
        m: &str,
        tag: &str,
        betrag: &str,
        name: &str,
        zweck: &str,
    ) -> (Value, Value) {
        let l = self.q(t, m, "bank_account.list", json!({})).await;
        let konto = &l["bank_accounts"][0]["bank_account_id"];
        let saldo: decuma_core::Betrag = l["bank_accounts"][0]["saldo"]["amount"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let ende = saldo + betrag.parse::<decuma_core::Betrag>().unwrap();
        let r = self
            .ok(
                t,
                m,
                "bank_transaction.deliver",
                json!({ "bank_account_id": konto,
                "opening_balance": { "amount": saldo.to_string(), "date": tag },
                "closing_balance": { "amount": ende.to_string(), "date": tag },
                "umsaetze": [{ "posting_date": tag, "amount": betrag, "name": name, "remittance_info": zweck }] }),
            )
            .await;
        self.zustellen().await;
        let u = r["bank_transaction_ids"][0].clone();
        let mut db = self.admin().await;
        let v: Uuid = sqlx::query_scalar("select vorgang_id from bankumsatz_vorgang where umsatz_id = $1")
            .bind(u.as_str().unwrap().parse::<Uuid>().unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
        (u, self.q(t, m, "case.get", json!({ "case_id": v })).await)
    }
}

/// A debit without Beleg and without candidate: a confident Kategorie that can be booked on an
/// Eigenbeleg (no Vorsteuer, kb buchfuehrung/eigenbeleg.md) becomes the proposed answer of its
/// Rückfrage with a reason from the reason codes in the reader's language; a confident Kategorie
/// that needs a Beleg (Vorsteuer only from a Rechnung) or an unsure answer leaves the Rückfrage as
/// it is; a credit is never asked about; usage is an Event per decision; nothing is booked until
/// the person answers.
#[tokio::test]
async fn slow_the_decision_port_proposes_a_kategorie_for_a_debit_without_beleg() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("bank-entscheidung@example.com").await;
    i.ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 7), "opening_balance": "1000.00", "opened_on": "2026-01-01" }))
        .await;
    let mut a = antwort(&[("versicherung", 0.95)]);
    a.gruende = vec!["gegenpartei".into(), "frei formulierter Text".into(), "text".into()];
    i.entscheidung.danach(a);
    let (u1, v) = i
        .umsatz_allein(
            &t,
            &m,
            "2026-03-27",
            "-89.00",
            "Muster Versicherung AG",
            "Betriebshaftpflicht 2026",
        )
        .await;
    let r = &v["questions"][0];
    assert_eq!(r["kind"], "bankumsatz_ohne_beleg", "{v}");
    assert_eq!(
        r["proposal"],
        json!({ "answer": "kein_beleg", "category": "versicherung", "kategorie_text": "Versicherung für den Betrieb", "reason": "vorgeschlagen anhand von Empfänger und Verwendungszweck" })
    );
    let gefragt = i.entscheidung.gefragt();
    let optionen = &gefragt[0].optionen;
    for o in ["versicherung", "bankgebuehren", "telefon_internet"] {
        assert!(optionen.iter().any(|x| x == o), "{o} in {optionen:?}");
    }
    for nie in [
        "bewirtung",
        "software_eu",
        "erloes_inland_19",
        "einfuhrumsatzsteuer",
        "porto",
    ] {
        assert!(!optionen.iter().any(|x| x == nie), "{nie} is not in the closed set");
    }
    assert_eq!(gefragt[0].kontext["empfaenger"], "Muster Versicherung AG");
    assert_eq!(gefragt[0].kontext["betrag"], "89.00");
    // In English the reason reads in English.
    let en: Value = i
        .http
        .post(format!("{}/v1/queries/case.get", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("accept-language", "en")
        .json(&json!({ "payload": { "case_id": v["case_id"] } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        en["questions"][0]["proposal"]["reason"],
        "proposed from the payee and the payment reference"
    );
    // A Kategorie that needs a Beleg: the proposal is to bring the Rechnung.
    i.entscheidung.danach(antwort(&[("telefon_internet", 0.97)]));
    let (_, v) = i
        .umsatz_allein(&t, &m, "2026-03-28", "-59.50", "Muster Telefon GmbH", "Rechnung März")
        .await;
    assert_eq!(
        (
            v["questions"][0]["proposal"]["answer"].as_str(),
            v["questions"][0]["proposal"]["reason"].as_str()
        ),
        (
            Some("beleg_folgt"),
            Some(
                "vorgeschlagen anhand der Angaben des Bankumsatzes; für „Telefon, Mobilfunk und Internet“ braucht es die Rechnung"
            )
        ),
        "{v}"
    );
    // Unsure: the Rückfrage as it is.
    i.entscheidung.danach(antwort(&[("beitraege", 0.3)]));
    let (_, v) = i
        .umsatz_allein(&t, &m, "2026-03-29", "-120.00", "Muster Verband e. V.", "Jahresbeitrag")
        .await;
    assert!(v["questions"][0]["proposal"].is_null(), "{v}");
    // A credit is not asked about.
    let (_, v) = i
        .umsatz_allein(&t, &m, "2026-03-30", "300.00", "Kunde Muster", "Zahlung")
        .await;
    assert_eq!(v["questions"][0]["kind"], "bankumsatz_ohne_beleg");
    assert_eq!(i.entscheidung.gefragt().len(), 3, "three debits, three decisions");
    let mut db = i.admin().await;
    // Nor is a Command issued for it: a credit stays open, so it would be one per import for good.
    let n: i64 =
        sqlx::query_scalar("select count(*) from command_log where command = 'bank_transaction.propose_category'")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(n, 3);
    let verbrauch: Vec<Value> =
        sqlx::query_scalar("select payload from event where type = 'decision.usage' order by seq")
            .fetch_all(&mut db)
            .await
            .unwrap();
    assert_eq!(verbrauch.len(), 3);
    assert_eq!(
        verbrauch[0],
        json!({ "umsatz_id": u1, "einheiten": 321, "kosten": "0.0007", "modell": "beispiel-1" })
    );
    assert_eq!(
        i.q(&t, &m, "journal.list", json!({})).await["total"],
        0,
        "nothing booked"
    );
    // The person answers with the proposal and states the Eigenbeleg: then it is booked.
    let g = i
        .ok(&t, &m, "bank_transaction.clarify", json!({ "bank_transaction_id": u1, "answer": "kein_beleg", "category": "versicherung",
            "eigenbeleg": { "rationale": "Beitragsrechnung nicht auffindbar", "empfaenger": "Muster Versicherung AG", "zweck": "Betriebshaftpflicht" } }))
        .await;
    assert!(g["buchung_id"].is_string(), "{g}");
    i.ende().await;
}

// ---------- outbound webhooks ----------

type Empfangen = Arc<Mutex<Vec<(axum::http::HeaderMap, Vec<u8>)>>>;

/// A local HTTP sink answering `status`; returns its port and what it received.
async fn sink(status: u16) -> (u16, Empfangen, Arc<Mutex<u16>>) {
    let got: Empfangen = Default::default();
    let code = Arc::new(Mutex::new(status));
    let (g, c) = (got.clone(), code.clone());
    let app = axum::Router::new().fallback(move |h: axum::http::HeaderMap, b: axum::body::Bytes| {
        let (g, c) = (g.clone(), c.clone());
        async move {
            g.lock().unwrap().push((h, b.to_vec()));
            axum::http::StatusCode::from_u16(*c.lock().unwrap()).unwrap()
        }
    });
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (port, got, code)
}

/// A delivery verifies with the secret in an independent script; a failing endpoint is retried
/// with the clock moved, then marked failed; three failures pause the webhook with a
/// notification; an internal address is refused at creation and when the name later resolves
/// there. Secrets appear nowhere in the Command-Log, the attempts or the server log.
#[tokio::test]
async fn webhooks_are_signed_retried_guarded_and_keep_their_secret() {
    let i = start().await;
    let (t, m) = i.gmbh("hook@example.com").await;
    let (port, got, code) = sink(200).await;
    i.namen
        .lock()
        .unwrap()
        .insert("sink.test".into(), "127.0.0.1".parse().unwrap());
    i.namen
        .lock()
        .unwrap()
        .insert("intern.test".into(), "10.0.0.5".parse().unwrap());
    for url in [
        "https://intern.test/h",
        "http://169.254.169.254/latest",
        "https://[::1]/x",
    ] {
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "webhook.create",
                json!({ "url": url, "events": ["buchung.posted"] }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{url}: {r}");
    }
    let w = i
        .ok(
            &t,
            &m,
            "webhook.create",
            json!({ "url": format!("http://sink.test:{port}/h"), "events": ["rule.paused", "webhook.paused"] }),
        )
        .await;
    let secret = w["secret"].as_str().unwrap().to_string();
    let wid = w["webhook_id"].as_str().unwrap().to_string();
    let ein = i.ok(&t, &m, "inbox_webhook.create", json!({})).await;
    let inbound_secret = ein["secret"].as_str().unwrap().to_string();
    // A delivery, verified by scripts/verify_webhook.py.
    i.ok(&t, &m, "webhook.send", json!({ "webhook_id": wid, "data": { "x": 1 } }))
        .await;
    i.zustellen().await;
    let (h, body) = got.lock().unwrap()[0].clone();
    let f = std::env::temp_dir().join(format!("body-{}", Uuid::new_v4()));
    std::fs::write(&f, &body).unwrap();
    let out = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/verify_webhook.py"))
        .arg(&secret)
        .arg(h["decuma-signature"].to_str().unwrap())
        .arg(&f)
        .arg(i.clock.now().timestamp().to_string())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    // Ten minutes later the same delivery is a replay and refused.
    let alt = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/verify_webhook.py"))
        .arg(&secret)
        .arg(h["decuma-signature"].to_str().unwrap())
        .arg(&f)
        .arg((i.clock.now().timestamp() + 600).to_string())
        .output()
        .unwrap();
    assert!(!alt.status.success());
    // Failing endpoint: retried with the clock, the fifth try fails it; three in a row pause.
    *code.lock().unwrap() = 500;
    let d = i.dispatcher();
    for n in 0..3 {
        i.ok(&t, &m, "webhook.send", json!({ "webhook_id": wid, "data": { "n": n } }))
            .await;
        for _ in 0..5 {
            d.run_once().await.unwrap();
            i.clock.set(i.clock.now() + chrono::Duration::minutes(30));
        }
    }
    let z = i
        .q(
            &t,
            &m,
            "webhook.deliveries",
            json!({ "filter": { "status": ["fehlgeschlagen"] } }),
        )
        .await;
    assert_eq!(z["total"], 3, "{z}");
    assert_eq!(z["rows"][0]["attempts"], 5);
    assert_eq!(z["rows"][0]["http_code"], 500);
    let wl = i.q(&t, &m, "webhook.list", json!({})).await;
    assert_eq!(wl[0]["paused_reason"], "fehler", "{wl}");
    i.zustellen().await;
    let n = i
        .q(
            &t,
            &m,
            "notification.list",
            json!({ "filter": { "occasion": ["webhook_pausiert"] } }),
        )
        .await;
    assert_eq!(n["total"], 1, "{n}");
    let ev = i
        .q(
            &t,
            &m,
            "event.list",
            json!({ "filter": { "status": ["fehlgeschlagen"] } }),
        )
        .await;
    assert_eq!(ev["total"], 3);
    // The name later resolves to an internal address: refused at delivery.
    i.ok(&t, &m, "webhook.activate", json!({ "webhook_id": wid })).await;
    *code.lock().unwrap() = 200;
    i.namen
        .lock()
        .unwrap()
        .insert("sink.test".into(), "10.0.0.5".parse().unwrap());
    let vorher = got.lock().unwrap().len();
    i.ok(&t, &m, "webhook.send", json!({ "webhook_id": wid, "data": {} }))
        .await;
    d.run_once().await.unwrap();
    assert_eq!(got.lock().unwrap().len(), vorher, "nothing sent to an internal address");
    let z = i
        .q(&t, &m, "webhook.deliveries", json!({ "sorting": "-created_at" }))
        .await;
    assert!(
        z["rows"][0]["error"]
            .as_str()
            .map(|f| f.contains("internal address") && !f.contains("10.0.0.5"))
            == Some(true),
        "{z}"
    );
    // A wrong inbound secret is an attempt, without the secret.
    let r = i
        .http
        .post(format!("{}/v1/inbox/{m}", i.url))
        .bearer_auth("falsch-geheim")
        .header("idempotency-key", "k")
        .body(pdf("x"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 401);
    let mut db = i.admin().await;
    let alles: String = sqlx::query_scalar("select coalesce(string_agg(payload::text || result::text || coalesce(begruendung, ''), ''), '') from command_log")
        .fetch_one(&mut db).await.unwrap();
    let versuche: String =
        sqlx::query_scalar("select coalesce(string_agg(payload::text || message, ''), '') from command_attempt")
            .fetch_one(&mut db)
            .await
            .unwrap();
    let log = String::from_utf8_lossy(&server_log().lock().unwrap()).to_string();
    for g in [&secret, &inbound_secret, &"falsch-geheim".to_string()] {
        assert!(
            !alles.contains(g.as_str()) && !versuche.contains(g.as_str()) && !log.contains(g.as_str()),
            "secret leaked"
        );
    }
    assert!(versuche.contains("falsches Geheimnis"));
    i.ende().await;
}

// ---------- inbound webhook and e-mail ----------

/// A wrong secret is `not_authenticated` and recorded; the same key twice yields one
/// Einlieferung; the same key with another body is `idempotency_conflict`; a Beleg with its
/// fields arrives as structured data.
#[tokio::test]
async fn the_inbound_webhook_takes_each_request_once() {
    let i = start().await;
    let (t, m) = i.gmbh("ein@example.com").await;
    let ein = i.ok(&t, &m, "inbox_webhook.create", json!({})).await;
    let g = ein["secret"].as_str().unwrap();
    let senden = |key: &str, body: Vec<u8>, typ: &str, geheim: &str| {
        i.http
            .post(format!("{}/v1/inbox/{m}", i.url))
            .bearer_auth(geheim)
            .header("idempotency-key", key)
            .header("content-type", typ)
            .body(body)
            .send()
    };
    for _ in 0..3 {
        let r = senden("a", pdf("W-1"), "application/pdf", "falsch").await.unwrap();
        assert_eq!(r.status().as_u16(), 401);
    }
    // At most one record per sender and hour.
    let info = i.q(&t, &m, "inbox_webhook.get", json!({})).await;
    assert_eq!(info["failed_attempts"].as_array().unwrap().len(), 1);
    let r1: Value = senden("a", pdf("W-1"), "application/pdf", g)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let r2: Value = senden("a", pdf("W-1"), "application/pdf", g)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r1["beleg_ids"], r2["beleg_ids"]);
    assert_eq!(r2["warnings"][0]["code"], "dublette", "the repeat is marked: {r2}");
    let r3 = senden("a", pdf("W-2"), "application/pdf", g).await.unwrap();
    assert_eq!(r3.status().as_u16(), 409);
    let j = serde_json::to_vec(
        &json!({ "beleg": { "aussteller": "Lieferant Muster", "belegdatum": "2026-04-01", "brutto": "50.00" } }),
    )
    .unwrap();
    let r4: Value = senden("b", j, "application/json", g)
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r4["beleg_ids"].as_array().unwrap().len(), 1, "{r4}");
    let mut db = i.admin().await;
    let n: i64 = sqlx::query_scalar("select count(*) from einlieferung where kanal = 'webhook'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 2);
    i.ende().await;
}

/// A limit of the installation (a plan's) refuses the Command `.1`, around the open policy.
struct Limit(Arc<dyn decuma_commands::Policy>, &'static str);

impl decuma_commands::Policy for Limit {
    fn admit<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> decuma_commands::BoxFuture<'a, Result<decuma_commands::Access, decuma_commands::Error>> {
        self.0.admit(db, actor, target)
    }
    fn decide<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entry: &'a decuma_commands::Entry,
        payload: &'a Value,
        origin: Option<&'a decuma_commands::Origin>,
    ) -> decuma_commands::BoxFuture<'a, Result<decuma_commands::Decision, decuma_commands::Error>> {
        self.0.decide(db, actor, target, entry, payload, origin)
    }
    fn limit<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entry: &'a decuma_commands::Entry,
        payload: &'a Value,
    ) -> decuma_commands::BoxFuture<'a, Result<(), decuma_commands::Error>> {
        if entry.name == self.1 {
            return Box::pin(async {
                Err(decuma_commands::Error::new(
                    decuma_commands::Code::NotAllowed,
                    "the Tarif Basis allows 100 of these a month",
                )
                .de("Der Tarif Basis erlaubt 100 davon im Monat."))
            });
        }
        self.0.limit(db, actor, target, entry, payload)
    }
    fn event_visible<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        payload: &'a Value,
    ) -> decuma_commands::BoxFuture<'a, Result<bool, decuma_commands::Error>> {
        self.0.event_visible(db, actor, target, payload)
    }
}

/// `POST /v1/files` takes an Idempotency-Key like every Command (ADR 0054): at the limit the retry
/// of a stored upload answers its first result, another file or key is refused.
#[tokio::test]
async fn a_repeated_upload_passes_the_limit() {
    let i = start().await;
    let (t, m) = i.gmbh("upload@example.com").await;
    let post = async |url: &str, key: &str, body: Vec<u8>| {
        let r = i
            .http
            .post(format!("{url}/v1/files"))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .header("content-type", "application/pdf")
            .header("idempotency-key", key)
            .body(body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap())
    };
    let (s, first) = post(&i.url, "up-1", pdf("A")).await;
    assert_eq!(s, 200, "{first}");
    assert_eq!(post(&i.url, "", pdf("A")).await.0, 422, "an empty key");
    let mut app = i.app.clone();
    app.exec.policy = Arc::new(Limit(app.exec.policy.clone(), "file.store"));
    let voll = crate::common::serve(&app).await;
    let (s, again) = post(&voll, "up-1", pdf("A")).await;
    assert_eq!(
        (s, &again["hash"], &again["warnings"][0]["code"]),
        (200, &first["hash"], &json!("dublette")),
        "{again}"
    );
    for (key, body) in [("up-2", pdf("A")), ("up-1", pdf("B"))] {
        let (s, r) = post(&voll, key, body).await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    }
    i.ende().await;
}

/// A limit's refusal of a mail (fix41 item 10, ADR 0054): the third-party sender hears a neutral 550, never
/// the policy's text (it can name the plan); the Mandant sees the mail as refused with the reason.
#[tokio::test]
async fn slow_a_policy_refusal_of_a_mail_is_neutral_for_the_sender_and_listed_for_the_mandant() {
    let i = start().await;
    let (t, m) = i.gmbh("limit@example.com").await;
    let a = i.ok(&t, &m, "email_inbound.create_address", json!({})).await["address"]
        .as_str()
        .unwrap()
        .to_string();
    let mut exec = i.app.exec.clone();
    exec.policy = Arc::new(Limit(exec.policy.clone(), "email.receive"));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(decuma_arbeit::smtp::dienen(l, exec));
    let s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (r, mut w) = s.into_split();
    let mut r = tokio::io::BufReader::new(r);
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut zeile = String::new();
    let mut sag = async |x: &str| -> String {
        if !x.is_empty() {
            w.write_all(format!("{x}\r\n").as_bytes()).await.unwrap();
        }
        loop {
            zeile.clear();
            r.read_line(&mut zeile).await.unwrap();
            if zeile.as_bytes().get(3) != Some(&b'-') {
                return zeile.clone();
            }
        }
    };
    sag("").await;
    sag("EHLO muster.example").await;
    sag("MAIL FROM:<rechnung@example.org>").await;
    assert!(sag(&format!("RCPT TO:<{a}>")).await.starts_with("250"));
    assert!(sag("DATA").await.starts_with("354"));
    let raw = String::from_utf8(mail("limit1@example.org", &[("a.pdf", &pdf("A"))], "")).unwrap();
    let antwort = sag(&format!("{raw}.")).await;
    assert_eq!(antwort.trim_end(), "550 5.7.1 refused");
    sag("QUIT").await;
    let liste = i.q(&t, &m, "email_inbound.get", json!({})).await;
    let n = &liste["messages"][0];
    assert_eq!(
        (n["result"].as_str(), n["reason"].as_str()),
        (Some("abgelehnt"), Some("refused_by_policy")),
        "{liste}"
    );
    assert!(
        n.to_string().contains("Tarif Basis"),
        "the Mandant sees the reason: {n}"
    );
    i.ende().await;
}

fn mail(id: &str, anhaenge: &[(&str, &[u8])], text: &str) -> Vec<u8> {
    let mut s = format!(
        "Message-ID: <{id}>\r\nFrom: Lieferant <rechnung@example.org>\r\nSubject: Rechnung\r\nContent-Type: multipart/mixed; boundary=\"g\"\r\n\r\n--g\r\nContent-Type: text/html\r\n\r\n{text}\r\n"
    );
    for (name, b) in anhaenge {
        s.push_str(&format!(
            "--g\r\nContent-Type: application/pdf; name=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            base64::engine::general_purpose::STANDARD.encode(b)
        ));
    }
    s.push_str("--g--\r\n");
    s.into_bytes()
}

/// A message with two attachments delivered twice is one Einlieferung with two Belege; an
/// unknown address, a sender not on the allow-list, a message without attachment and one over
/// the limit are refused and, where an address matched, listed with the reason; mail for another
/// Mandant never reaches this one; a script or a link triggers no request (the link becomes a
/// Rückfrage). The SMTP dialogue refuses at RCPT.
#[tokio::test]
async fn mail_for_the_address_becomes_one_einlieferung_and_refusals_are_listed() {
    let i = start().await;
    let (t, m) = i.gmbh("mail@example.com").await;
    let (t2, m2) = i.gmbh("mail2@example.com").await;
    let a = i.ok(&t, &m, "email_inbound.create_address", json!({})).await["address"]
        .as_str()
        .unwrap()
        .to_string();
    let a2 = i.ok(&t2, &m2, "email_inbound.create_address", json!({})).await["address"]
        .as_str()
        .unwrap()
        .to_string();
    let exec = &i.app.exec;
    let von = "rechnung@example.org";
    let zwei = mail(
        "m1@example.org",
        &[("a.pdf", &pdf("A")), ("b.pdf", &pdf("B"))],
        "<script>fetch('http://127.0.0.1:1/')</script>",
    );
    let r1 = decuma_arbeit::eingang::zustellen(exec, &a, von, Some(&zwei), false)
        .await
        .unwrap();
    let r2 = decuma_arbeit::eingang::zustellen(exec, &a, von, Some(&zwei), false)
        .await
        .unwrap();
    assert_eq!(
        (r1["result"].as_str(), r1["beleg_ids"].as_array().unwrap().len()),
        (Some("angenommen"), 2),
        "{r1}"
    );
    assert_eq!(
        (r2["result"].as_str(), r2["delivery_id"].clone()),
        (Some("bekannt"), r1["delivery_id"].clone())
    );
    // The known message is answered before the Command (no policy asks again, rev-d90); the one
    // call carries the count of attachments for a policy that limits Belege.
    let n: Vec<i64> = sqlx::query_scalar(
        "select (payload->>'attachments')::bigint from command_log where command = 'email.receive' order by seq",
    )
    .fetch_all(&mut i.admin().await)
    .await
    .unwrap();
    assert_eq!(n, [2]);
    let unbekannt = decuma_arbeit::eingang::zustellen(exec, "niemand-123@example.net", von, Some(&zwei), false).await;
    assert_eq!(unbekannt.unwrap_err().code, decuma_commands::Code::NotFound);
    let ohne = decuma_arbeit::eingang::zustellen(exec, &a, von, Some(&mail("m2@example.org", &[], "Hallo")), false)
        .await
        .unwrap();
    assert_eq!(ohne["reason"], "ohne_anhang");
    let gross = decuma_arbeit::eingang::zustellen(exec, &a, von, None, true)
        .await
        .unwrap();
    assert_eq!(gross["reason"], "zu_gross");
    let link = decuma_arbeit::eingang::zustellen(
        exec,
        &a,
        von,
        Some(&mail("m3@example.org", &[], "Rechnung unter https://127.0.0.1:1/r.pdf")),
        false,
    )
    .await
    .unwrap();
    assert_eq!(link["result"], "angenommen");
    i.ok(
        &t,
        &m,
        "email_inbound.set_sender",
        json!({ "sender": ["@erlaubt.example"] }),
    )
    .await;
    let fremd = decuma_arbeit::eingang::zustellen(
        exec,
        &a,
        von,
        Some(&mail("m4@example.org", &[("c.pdf", &pdf("C"))], "")),
        false,
    )
    .await
    .unwrap();
    assert_eq!(fremd["reason"], "absender_nicht_erlaubt");
    let liste = i.q(&t, &m, "email_inbound.get", json!({})).await;
    let gruende: Vec<_> = liste["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["reason"].as_str())
        .collect();
    for g in ["ohne_anhang", "zu_gross", "absender_nicht_erlaubt"] {
        assert!(gruende.contains(&g), "{liste}");
    }
    let rueck = i.q(&t, &m, "inbox.count", json!({})).await;
    assert_eq!(rueck["questions"], 1, "the link is a Rückfrage, never fetched");
    // The other Mandant got nothing.
    assert!(
        i.q(&t2, &m2, "email_inbound.get", json!({})).await["messages"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // The SMTP dialogue: unknown address and refused sender at RCPT, delivery for the other Mandant.
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(decuma_arbeit::smtp::dienen(l, exec.clone()));
    let s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (r, mut w) = s.into_split();
    let mut r = tokio::io::BufReader::new(r);
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let mut zeile = String::new();
    let mut sag = async |x: &str| -> String {
        if !x.is_empty() {
            w.write_all(format!("{x}\r\n").as_bytes()).await.unwrap();
        }
        loop {
            zeile.clear();
            r.read_line(&mut zeile).await.unwrap();
            if zeile.as_bytes().get(3) != Some(&b'-') {
                return zeile.clone();
            }
        }
    };
    assert!(sag("").await.starts_with("220"));
    assert!(sag("EHLO muster.example").await.starts_with("250"));
    assert!(sag(&format!("MAIL FROM:<{von}>")).await.starts_with("250"));
    assert!(sag("RCPT TO:<niemand@example.net>").await.starts_with("550"));
    assert!(
        sag(&format!("RCPT TO:<{a}>")).await.starts_with("550"),
        "sender not on the allow-list"
    );
    assert!(sag(&format!("RCPT TO:<{a2}>")).await.starts_with("250"));
    assert!(sag("DATA").await.starts_with("354"));
    let raw = String::from_utf8(mail("m5@example.org", &[("d.pdf", &pdf("D"))], "")).unwrap();
    assert!(sag(&format!("{raw}.")).await.starts_with("250"));
    assert!(sag("QUIT").await.starts_with("221"));
    assert_eq!(
        i.q(&t2, &m2, "email_inbound.get", json!({})).await["messages"][0]["result"],
        "angenommen"
    );
    // The refused sender was listed once, although it tried again at RCPT within the hour.
    let liste = i.q(&t, &m, "email_inbound.get", json!({})).await;
    let fremd_n = liste["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["reason"] == "absender_nicht_erlaubt")
        .count();
    assert_eq!(fremd_n, 1, "{liste}");
    // A Beleg from an unauthenticated mail is never booked by a Regel alone.
    let r = i
        .ok(&t, &m, "rule.create", json!({ "rule": { "name": "Alles buchen", "kind": "kontierungsregel", "trigger": "case.ready",
            "action": { "command": "buchung.record", "payload": { "beleg_id": "{{beleg_id}}", "belegdaten": { "belegdatum": "2026-04-01" } } } } }))
        .await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": r["rule_id"] })).await;
    let beleg: Uuid = r1["beleg_ids"][0].as_str().unwrap().parse().unwrap();
    let event = decuma_commands::outbox::Event {
        target: Target::Mandant(MandantId(m.parse().unwrap())),
        seq: 0,
        id: Uuid::new_v4(),
        event_type: "case.ready".into(),
        payload: json!({ "beleg_id": beleg }),
        at: i.clock.now(),
    };
    let engine = decuma_arbeit::regel::Engine {
        exec: i.app.exec.clone(),
    };
    decuma_commands::outbox::Consumer::deliver(&engine, &event)
        .await
        .unwrap();
    let offen = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    assert_eq!(offen["total"], 1, "{offen}");
    let mut db = i.admin().await;
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where actor->>'kind' = 'regel'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 0);
    i.ende().await;
}

// ---------- notifications ----------

/// Each occasion sends exactly one e-mail and one push, also when the Event is delivered twice;
/// with an occasion switched off none is sent; a Frist 7 days ahead notifies when the clock
/// reaches the day.
#[tokio::test]
async fn slow_notifications_send_once_per_occasion_and_respect_the_preferences() {
    let i = start().await;
    let (t, m) = i.gmbh("note@example.com").await;
    let (s, r) = i
        .post(
            "/v1/commands/push.subscribe",
            &t,
            None,
            json!({ "payload": { "endpoint": "https://push.example/abc", "p256dh": "x", "auth": "y" } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "2181508150", "finanzamt": "Finanzamt Muster" }),
    )
    .await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let (s, _) = i
        .post(
            "/v1/commands/notification.set_settings",
            &t,
            None,
            json!({ "payload": { "anlaesse": [{ "occasion": "freigabe_bereit", "email": false, "push": false }] } }),
        )
        .await;
    assert_eq!(s, 200);
    // 2026-05-03: the April Frist (2026-05-11 per the Fristen rule data) is 8 days ahead.
    i.clock.set("2026-05-03T08:00:00Z".parse().unwrap());
    decuma_arbeit::benachrichtigung::fristen_lauf(&i.app.exec)
        .await
        .unwrap();
    i.zustellen().await;
    let frist = |i: &I| {
        i.post_an("note@example.com")
            .into_iter()
            .filter(|n| n.betreff.contains("Frist"))
            .count()
    };
    assert_eq!(frist(&i), 0);
    assert!(
        i.post_an("note@example.com")
            .iter()
            .all(|n| !n.betreff.contains("bereit")),
        "freigabe_bereit is off"
    );
    i.clock.set("2026-05-04T08:00:00Z".parse().unwrap());
    decuma_arbeit::benachrichtigung::fristen_lauf(&i.app.exec)
        .await
        .unwrap();
    decuma_arbeit::benachrichtigung::fristen_lauf(&i.app.exec)
        .await
        .unwrap();
    i.zustellen().await;
    assert_eq!(
        frist(&i),
        1,
        "{:?}",
        i.post_an("note@example.com")
            .iter()
            .map(|n| n.betreff.clone())
            .collect::<Vec<_>>()
    );
    // Redelivery of the Event: still one e-mail, one push.
    let mut db = i.admin().await;
    let ev: (i64, Uuid, String, Value, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as("select seq, id, type, payload, at from event where type = 'frist.reminder'")
            .fetch_one(&mut db)
            .await
            .unwrap();
    let event = decuma_commands::outbox::Event {
        target: Target::Mandant(MandantId(m.parse().unwrap())),
        seq: ev.0,
        id: ev.1,
        event_type: ev.2,
        payload: ev.3,
        at: ev.4,
    };
    let b = decuma_arbeit::benachrichtigung::Benachrichtiger {
        exec: i.app.exec.clone(),
    };
    decuma_commands::outbox::Consumer::deliver(&b, &event).await.unwrap();
    assert_eq!(frist(&i), 1);
    let pushes = i
        .push
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, b)| String::from_utf8_lossy(b).contains("Frist"))
        .count();
    assert_eq!(pushes, 1);
    let t = i.anmelden("note@example.com").await;
    let z = i.q(&t, &m, "notification.count", json!({})).await;
    assert!(z["unread"].as_i64().unwrap() >= 1, "{z}");
    i.ok(&t, &m, "notification.mark_read", json!({})).await;
    assert_eq!(i.q(&t, &m, "notification.count", json!({})).await["unread"], 0);
    i.ende().await;
}

/// An open Rückfrage (and every other occasion but a Frist and a confirmed transmission) is told in
/// the notification centre alone; e-mail comes only to who switches it on, and stays as chosen.
#[tokio::test]
async fn slow_an_open_question_sends_no_mail_unless_switched_on() {
    let i = start().await;
    let (t, m) = i.gmbh("leise@example.com").await;
    let (_, r) = i
        .post("/v1/queries/notification.settings", &t, None, json!({ "payload": {} }))
        .await;
    let an: Vec<&str> = r["anlaesse"]
        .as_array()
        .unwrap_or_else(|| panic!("{r}"))
        .iter()
        .filter(|k| k["email"] == true)
        .map(|k| k["occasion"].as_str().unwrap())
        .collect();
    assert_eq!(
        an,
        [
            "frist_naht",
            "uebermittlung_bestaetigt",
            "bank_connection.expiring",
            "bank_connection.failing"
        ]
    );
    let b = decuma_arbeit::benachrichtigung::Benachrichtiger {
        exec: i.app.exec.clone(),
    };
    let target = Target::Mandant(MandantId(m.parse().unwrap()));
    let frage = async |seq: i64| {
        let event = decuma_commands::outbox::Event {
            target,
            seq,
            id: Uuid::new_v4(),
            event_type: "question.opened".into(),
            payload: json!({ "rueckfrage_id": Uuid::new_v4(), "vorgang_id": Uuid::new_v4() }),
            at: i.app.exec.clock.now(),
        };
        decuma_commands::outbox::Consumer::deliver(&b, &event).await.unwrap();
    };
    let mails = || {
        i.post_an("leise@example.com")
            .iter()
            .filter(|n| n.betreff.contains("Rückfrage"))
            .count()
    };
    let unread = async || {
        i.q(&t, &m, "notification.count", json!({})).await["unread"]
            .as_i64()
            .unwrap()
    };
    frage(900_001).await;
    assert_eq!((mails(), unread().await), (0, 1), "in the centre, no mail");
    let setzen = async |email: bool| {
        let (s, r) = i
            .post(
                "/v1/commands/notification.set_settings",
                &t,
                None,
                json!({ "payload": { "anlaesse": [{ "occasion": "rueckfrage_offen", "email": email, "push": true }] } }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
    };
    setzen(true).await;
    frage(900_002).await;
    assert_eq!((mails(), unread().await), (1, 2), "switched on");
    setzen(false).await;
    frage(900_003).await;
    assert_eq!((mails(), unread().await), (1, 3), "switched off again");
    i.ende().await;
}

// ---------- owner decisions of 2026-11-24 ----------

fn als(actor: Actor, target: Target, name: &str, p: Value) -> Call {
    Call {
        actor,
        session: None,
        address: None,
        sprache: Default::default(),
        target,
        name: name.into(),
        payload: p,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    }
}

/// R11: a team member or Berater with Verwalten manages the books and the
/// administration like the Inhaber, but every Command of the team, deleting the Mandant and the
/// Freigaberichtlinie stay with the Inhaber ("Das legt der Inhaber fest."), every row of it; no
/// Freigabe without its own right.
#[tokio::test]
async fn verwalten_manages_everything_but_the_team_the_mandant_and_the_meldung_rows() {
    let i = start().await;
    let (t, m) = i.gmbh("chef@example.com").await;
    // The default of an invitation: Verwalten on, the Freigabe off.
    let (tm, eigene) = i.mitglied(&t, &m, "kanzlei@example.com", Value::Null).await;
    let e = i
        .ok(
            &t,
            &m,
            "access.invite",
            json!({ "email": "berater@example.com", "kind": "berater", "beruf": "steuerberater" }),
        )
        .await;
    let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
    let (s, _) = i
        .anon(
            "commands",
            "invitation.register",
            json!({ "token": token, "password": PASSWORT, "beruf": "steuerberater" }),
        )
        .await;
    assert_eq!(s, 200);
    let link = i.post_an("berater@example.com").last().unwrap().link.clone().unwrap();
    let (s, b) = i
        .anon(
            "commands",
            "account.confirm_email",
            json!({ "token": link.split("token=").nth(1).unwrap() }),
        )
        .await;
    assert_eq!(s, 200, "the Zugriff comes with the confirmed address: {b}");
    let bt = i.anmelden("berater@example.com").await;
    let offen = i
        .ok(&t, &m, "access.invite", json!({ "email": "offen@example.com" }))
        .await["invitation_id"]
        .clone();
    let filing_zeile =
        json!({ "rules": [{ "actor_kind": "api_schluessel", "approval_class": "filing", "entscheidung": "allow" }] });
    for wer in [&tm, &bt] {
        for (name, p) in [
            ("access.invite", json!({ "email": "frei@example.com" })),
            (
                "access.set_permissions",
                json!({ "access_id": eigene, "permissions": { "verwalten": true } }),
            ),
            (
                "access.set_read_only",
                json!({ "access_id": eigene, "nur_lesen": true }),
            ),
            ("access.revoke", json!({ "access_id": eigene })),
            ("invitation.link", json!({ "invitation_id": offen })),
            ("invitation.withdraw", json!({ "invitation_id": offen })),
            ("invitation.send_again", json!({ "invitation_id": offen })),
            ("mandant.delete", json!({ "password": PASSWORT })),
            ("ownership.transfer", json!({ "access_id": eigene })),
            (
                "approval_policy.set_cell",
                json!({ "approval_class": "filing", "column": "api_schluessel", "entscheidung": "darf_allein" }),
            ),
            ("approval_policy.set", filing_zeile.clone()),
            // The repair of Bankumsätze read twice (ADR 0060); its dry run stays open to Verwalten.
            (
                "bank_transaction.mark_duplicates",
                json!({ "bank_account_id": Uuid::new_v4(), "digest": "" }),
            ),
            (
                "bank_transaction.retire_duplicate",
                json!({ "bank_transaction_id": Uuid::new_v4(), "original_id": Uuid::new_v4(), "reason": "x" }),
            ),
        ] {
            let (s, r) = i.cmd(wer, &m, name, p).await;
            assert!(
                matches!(s, 403 | 422)
                    && [
                        "Das legt der Inhaber fest.",
                        "Lass die Zeile Übermittlung weg; sie lässt sich nicht ändern."
                    ]
                    .contains(&r["next_step"].as_str().unwrap_or_default()),
                "{name}: {s} {r}"
            );
        }
        i.ok(wer, &m, "master_data.set", json!({ "finanzamt": "Finanzamt Muster" }))
            .await;
        // What a program may do alone is the Inhaber's to set, every row (review of delegated decisions, M1).
        let (s, r) = i
            .cmd(
                wer,
                &m,
                "approval_policy.set_cell",
                json!({ "approval_class": "ledger_write", "column": "regel", "entscheidung": "fragt_nach" }),
            )
            .await;
        assert_eq!(
            (s, r["next_step"].as_str()),
            (403, Some("Das legt der Inhaber fest.")),
            "{r}"
        );
        let (s, r) = i
            .cmd(
                wer,
                &m,
                "filing.release",
                json!({ "meldung": "ustva-2026-03", "hash": "00", "werte": {}, "checked": true }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    }
    i.ok(&tm, &m, "bank_account.create", json!({ "name": "Konto", "iban": "DE00000000000000000009", "opening_balance": "0.00", "opened_on": "2026-01-01" })).await; // leakguard: allow (synthetic)
    // The Inhaber still sets the row of Meldungen as before.
    i.ok(&t, &m, "approval_policy.set", filing_zeile).await;
    i.ende().await;
}

/// Upgrade over migration 0171: a database migrated up to 0170 holds secrets in `geheimnis`; after `migrate`
/// the same rows are in `secret`, still behind forced row-level security, and still open.
#[tokio::test]
async fn slow_secrets_of_an_older_database_survive_the_rename_and_still_open() {
    use decuma_commands::secret_store::{self, SecretStore};
    let url = crate::common::admin_url();
    let before = decuma_store::Migrator {
        migrations: std::borrow::Cow::Owned(
            decuma_store::MIGRATOR
                .iter()
                .filter(|m| m.version < 171)
                .cloned()
                .collect(),
        ),
        ..decuma_store::Migrator::DEFAULT
    };
    let db = DevDatabase::create_with(&url, &before).await.unwrap();
    let (m, other, id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let store = SecretStore::with_key([7; 32]);
    // The associated data as every release since 0013 wrote it: Mandant, kind and id.
    let blob = store
        .encrypt(b"whsec_muster", format!("{m}/webhook/{id}").as_bytes())
        .unwrap();
    let mut admin = PgConnection::connect_with(&db.admin).await.unwrap();
    // No Mandant row is needed for the secret itself: foreign keys off for the fixture only.
    sqlx::query("set session_replication_role = replica")
        .execute(&mut admin)
        .await
        .unwrap();
    sqlx::query("insert into geheimnis (mandant_id, art, ref_id, wert) values ($1, 'webhook', $2, $3)")
        .bind(m)
        .bind(id)
        .bind(&blob)
        .execute(&mut admin)
        .await
        .unwrap();

    let owner = decuma_store::connect_with(db.owner.clone()).await.unwrap();
    decuma_store::migrate(&owner).await.unwrap();
    owner.close().await;

    let rows: Vec<(Uuid, String, Uuid, Vec<u8>)> = sqlx::query_as("select mandant_id, kind, ref_id, value from secret")
        .fetch_all(&mut admin)
        .await
        .unwrap();
    assert_eq!(rows, [(m, "webhook".to_string(), id, blob)]);
    let (rls, forced, old): (bool, bool, Option<String>) = sqlx::query_as(
        "select relrowsecurity, relforcerowsecurity, to_regclass('geheimnis')::text from pg_class where oid = 'secret'::regclass",
    )
    .fetch_one(&mut admin)
    .await
    .unwrap();
    assert!(rls && forced && old.is_none());
    // Through the application role: the Mandant reads its secret, another Mandant sees nothing.
    let app = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let mut tx = decuma_store::begin_mandant(&app, MandantId(m)).await.unwrap();
    let read = secret_store::read(&store, &mut tx, m, "webhook", id).await.unwrap();
    assert_eq!(read.as_deref(), Some("whsec_muster"));
    tx.rollback().await.unwrap();
    let mut tx = decuma_store::begin_mandant(&app, MandantId(other)).await.unwrap();
    assert_eq!(
        secret_store::read(&store, &mut tx, other, "webhook", id).await.unwrap(),
        None
    );
    tx.rollback().await.unwrap();
    app.close().await;
    admin.close().await.unwrap();
    db.drop().await.unwrap();
}

/// Signing secrets are encrypted at rest, shown once and left out of the export (the manifest
/// says so); without the instance key a webhook is refused with a FIX message; an invitation link
/// kept without SMTP is encrypted, handed out again unchanged, and gone after acceptance.
#[tokio::test]
async fn secrets_are_encrypted_left_out_of_the_export_and_need_the_key() {
    let i = start().await;
    let (t, m) = i.gmbh("secrets@example.com").await;
    let target = Target::Mandant(MandantId(m.parse().unwrap()));
    let (port, _, _) = sink(200).await;
    i.namen
        .lock()
        .unwrap()
        .insert("sink.test".into(), "127.0.0.1".parse().unwrap());
    let w = i
        .ok(
            &t,
            &m,
            "webhook.create",
            json!({ "url": format!("http://sink.test:{port}/h"), "events": ["buchung.posted"] }),
        )
        .await;
    let g = w["secret"].as_str().unwrap().to_string();
    let mut db = i.admin().await;
    let klar: i64 = sqlx::query_scalar(
        "select (select count(*) from secret where position(convert_to($1, 'UTF8') in value) > 0)
              + (select count(*) from webhook where to_jsonb(webhook)::text like '%' || $1 || '%')",
    )
    .bind(&g)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(klar, 0, "never stored in plain text");
    let n: i64 = sqlx::query_scalar("select count(*) from secret")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1);
    // The export leaves the table out and says so.
    let e = i.ok(&t, &m, "mandant.export", json!({})).await;
    let zip = i
        .http
        .get(format!("{}{}", i.url, e["download_url"].as_str().unwrap()))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip.to_vec())).unwrap();
    assert!(!z.file_names().any(|n| n.unwrap().starts_with("tabellen/secret.")));
    let mut manifest = String::new();
    std::io::Read::read_to_string(&mut z.by_name("manifest.json").unwrap(), &mut manifest).unwrap();
    // The 1.x export name of the table `secret`: integrators read this manifest.
    assert!(manifest.contains("\"tabelle\": \"geheimnis\""), "{manifest}");
    assert!(!manifest.contains("\"tabelle\": \"secret\""), "{manifest}");
    // In the order of 1.x: by export name.
    let names: Vec<String> = serde_json::from_str::<Value>(&manifest).unwrap()["ausgelassen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["tabelle"].as_str().unwrap().to_string())
        .collect();
    assert!(names.is_sorted(), "{names:?}");
    assert!(!String::from_utf8_lossy(&zip).contains(&g));
    // Without the instance key: refused with what the operator must fix.
    let mut ohne = i.app.exec.clone();
    ohne.services = Arc::new(
        (*ohne.services)
            .clone()
            .with(decuma_commands::secret_store::SecretStore::from_env(false).unwrap()),
    );
    let inhaber: Uuid = sqlx::query_scalar("select inhaber_account_id from mandant where mandant_id = $1")
        .bind(Uuid::parse_str(&m).unwrap())
        .fetch_one(&mut db)
        .await
        .unwrap();
    let mensch = Actor::Human {
        account_id: decuma_core::AccountId(inhaber),
    };
    let err = ohne
        .execute(als(
            mensch.clone(),
            target,
            "webhook.create",
            json!({ "url": format!("http://sink.test:{port}/h"), "events": ["buchung.posted"] }),
        ))
        .await
        .unwrap_err();
    assert!(
        err.message.contains("FIX") && err.message.contains("DECUMA_SECRET_KEY"),
        "{err:?}"
    );
    // Without SMTP the link is in the result only (per_mail false).
    let mut ohne_smtp = i.app.exec.clone();
    ohne_smtp.services = Arc::new(
        (*ohne_smtp.services)
            .clone()
            .with(decuma_ports::Postausgang(Arc::new(decuma_ports::Protokoll))),
    );
    let e = ohne_smtp
        .execute(als(
            mensch.clone(),
            target,
            "access.invite",
            json!({ "email": "ohne.smtp@example.com" }),
        ))
        .await
        .unwrap();
    assert_eq!(e["per_mail"], false);
    // "Link kopieren" issues a new token: the earlier link stops working, nothing is kept.
    let l = ohne_smtp
        .execute(als(
            mensch.clone(),
            target,
            "invitation.link",
            json!({ "invitation_id": e["invitation_id"] }),
        ))
        .await
        .unwrap();
    assert_ne!(l["link"], e["link"]);
    assert_eq!(
        i.anon("queries", "invitation.get", json!({ "token": e["link"] }))
            .await
            .0,
        404
    );
    let n: i64 = sqlx::query_scalar("select count(*) from secret")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1, "only the webhook secret");
    let (s, r) = i
        .anon(
            "commands",
            "invitation.register",
            json!({ "token": l["link"], "password": PASSWORT }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    i.ende().await;
}

// ---------- security guards (audit of Work 1) ----------

/// An API-Schlüssel sets up no webhook, Regel or inbound channel whose work lies outside its
/// Freigabeklassen (they act later in another name); with the class it may.
#[tokio::test]
async fn a_key_sets_up_no_automation_beyond_its_freigabeklassen() {
    let i = start().await;
    let (t, m) = i.gmbh("schluessel@example.com").await;
    i.namen
        .lock()
        .unwrap()
        .insert("sink.test".into(), "127.0.0.1".parse().unwrap());
    let token = |r: Value| r["token"].as_str().unwrap().to_string();
    let schmal = token(
        i.ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Buchen", "approval_classes": ["ledger_write"] }),
        )
        .await,
    );
    let hook = json!({ "url": "http://sink.test:1/h", "events": ["buchung.posted"] });
    let regel = json!({ "rule": { "name": "Raus", "kind": "automatisierung", "trigger": "buchung.posted",
        "action": { "command": "webhook.send", "payload": { "webhook_id": Uuid::nil(), "data": {} } } } });
    for (name, p) in [("webhook.create", &hook), ("rule.create", &regel)] {
        let (s, r) = i.cmd(&schmal, &m, name, p.clone()).await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{name}: {r}");
    }
    // The inbound webhook is administration (ADR 0052): not for a ledger_write key.
    let (s, r) = i.cmd(&schmal, &m, "inbox_webhook.create", json!({})).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let breit = token(
        i.ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Alles", "approval_classes": ["ledger_write", "external_communication", "administration"] }),
        )
        .await,
    );
    i.ok(&breit, &m, "webhook.create", hook).await;
    let r = i.ok(&breit, &m, "rule.create", regel).await;
    // A security review: a series that sends later is external communication; a key
    // creates or changes one only with that class.
    let k = i.ok(&t, &m, "business_partner.create", json!({ "roles": ["kunde"], "name": "Beispiel AG", "street": "Beispielweg 2",
        "postal_code": "54321", "city": "Beispielstadt", "customer_kind": "unternehmer", "email_invoice": "buchhaltung@example.com" }))
        .await["business_partner_id"].clone();
    let p = i
        .ok(
            &t,
            &m,
            "product.create",
            json!({ "name": "Beratung", "unit": "Stunde", "net_price": "50.00",
        "category": "erloes_inland_19", "steuersatz": "19" }),
        )
        .await["product_id"]
        .clone();
    let serie = json!({ "customer_id": k, "line_items": [{ "product_id": p }], "intervall": "monat",
        "erster_lauf": "2026-12-01", "ausstellen": true, "senden": true });
    let (s, e) = i.cmd(&schmal, &m, "recurring_invoice.create", serie.clone()).await;
    assert_eq!((s, e["code"].as_str()), (403, Some("not_allowed")), "{e}");
    let id = i.ok(&breit, &m, "recurring_invoice.create", serie).await["recurring_invoice_id"].clone();
    let (s, e) = i
        .cmd(
            &schmal,
            &m,
            "recurring_invoice.update",
            json!({ "recurring_invoice_id": id, "text": "Neu" }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (403, Some("not_allowed")), "{e}");
    // Security review of api-fix (5): a key resumes only Regeln whose action is within its classes.
    let verwalten = token(
        i.ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Verwalten", "approval_classes": ["ledger_write", "administration"] }),
        )
        .await,
    );
    sqlx::query("update regel set pausiert_durch = 'downgrade', pausiert_durch_am = now() where id = $1::uuid")
        .bind(r["rule_id"].as_str().unwrap())
        .execute(&mut i.admin().await)
        .await
        .unwrap();
    let (s, e) = i
        .cmd(&verwalten, &m, "automation.resume", json!({ "reason": "downgrade" }))
        .await;
    assert_eq!((s, e["code"].as_str()), (403, Some("not_allowed")), "{e}");
    i.ok(&breit, &m, "automation.resume", json!({ "reason": "downgrade" }))
        .await;
    // (6) A Regel never issues a Command of the installation or of a person, whoever sets it up.
    let fremd = json!({ "rule": { "name": "Fremd", "kind": "automatisierung", "trigger": "buchung.posted",
        "action": { "command": "confirmation.stage", "payload": {} } } });
    for k in [&breit, &t] {
        let (s, e) = i.cmd(k, &m, "rule.create", fremd.clone()).await;
        assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    }
    i.ende().await;
}

/// A Command a person confirms for a Regel keeps its secret out of the Command-Log; the person
/// gets it once in the answer.
#[tokio::test]
async fn a_confirmed_command_keeps_its_secret_out_of_the_log() {
    let i = start().await;
    let (t, m) = i.gmbh("bestaetigt@example.com").await;
    let r = i
        .ok(
            &t,
            &m,
            "rule.create",
            json!({ "rule": { "name": "Eingang neu", "kind": "automatisierung", "trigger": "master_data.changed",
                "action": { "command": "inbox_webhook.create", "payload": {} } } }),
        )
        .await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": r["rule_id"] })).await;
    i.ok(&t, &m, "master_data.set", json!({ "display_name": "Muster AG" }))
        .await;
    i.zustellen().await;
    let offen = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    assert_eq!(offen["total"], 1, "{offen}");
    let a = i
        .ok(
            &t,
            &m,
            "confirmation.accept",
            json!({ "bestaetigung_id": offen["rows"][0]["bestaetigung_id"] }),
        )
        .await;
    let g = a["result"]["secret"].as_str().unwrap().to_string();
    let mut db = i.admin().await;
    let alles: String = sqlx::query_scalar("select string_agg(payload::text || result::text, '') from command_log")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert!(!alles.contains(&g), "secret in the Command-Log");
    i.ende().await;
}

/// A row of the Freigaberichtlinie with a condition on the amount asks for a Command without an
/// amount, also when the condition is negated; the same row without condition allows.
#[tokio::test]
async fn slow_a_condition_on_the_amount_asks_for_a_command_without_one() {
    let i = start().await;
    let (t, m) = i.gmbh("bedingung@example.com").await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Buchen", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let zeile = |bedingung: Value| {
        json!({ "rules": [{ "actor_kind": "api_schluessel", "approval_class": "ledger_write",
            "entscheidung": "allow", "condition": bedingung }] })
    };
    let ablegen = json!({ "media_type": "application/pdf", "content": base64::engine::general_purpose::STANDARD.encode(pdf("B")) });
    i.ok(
        &t,
        &m,
        "approval_policy.set",
        zeile(json!({ "nicht": { "feld": "betrag", "op": "groesser", "wert": "1000" } })),
    )
    .await;
    let (s, r) = i.cmd(&key, &m, "file.store", ablegen.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    i.ok(&t, &m, "approval_policy.set", zeile(Value::Null)).await;
    assert_eq!(i.cmd(&key, &m, "file.store", ablegen).await.0, 200);
    i.ende().await;
}

/// An amount limit binds what a capture books, not what its header says: the lines count (gross,
/// or net with the tax of their rate) where they exceed the total, a foreign currency and a net
/// line without a rate have no amount and ask. For an API-Schlüssel, a Regel and an Agent alike.
#[tokio::test]
async fn slow_an_amount_limit_binds_the_lines_of_a_capture() {
    let i = start().await;
    let (t, m) = i.gmbh("grenze@example.com").await;
    let mut regeln = vec![];
    for kind in ["api_schluessel", "regel", "agent"] {
        regeln.push(
            json!({ "actor_kind": kind, "approval_class": "ledger_write", "entscheidung": "allow",
            "condition": { "feld": "betrag", "op": "kleiner_gleich", "wert": "100" } }),
        );
    }
    i.ok(&t, &m, "approval_policy.set", json!({ "rules": regeln })).await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Buchen", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key: Uuid = key["id"].as_str().unwrap().parse().unwrap();
    let regel: Uuid = kontierungsregel(&i, &t, &m).await.parse().unwrap();
    let capture = |header: Option<&str>, currency: Option<&str>, row: Value| {
        json!({ "paid": "noch_offen", "eigenbeleg": { "rationale": "Test", "empfaenger": "Muster", "zweck": "Muster" },
            "belegdaten": { "issuer": "Muster", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
                "brutto": header, "currency": currency, "rows": [row] } })
    };
    let row = |x: Value| {
        let mut r = json!({ "category": "buerobedarf", "steuersatz": "19" });
        r.as_object_mut().unwrap().extend(x.as_object().unwrap().clone());
        r
    };
    let faelle = [
        (
            "header below net rows",
            capture(Some("1.00"), None, row(json!({ "netto": "5000.00" }))),
        ),
        (
            "header below gross rows",
            capture(Some("1.00"), None, row(json!({ "brutto": "5950.00" }))),
        ),
        (
            "gross below net in the row",
            capture(None, None, row(json!({ "netto": "5000.00", "brutto": "1.00" }))),
        ),
        (
            "net below the limit, gross above",
            capture(None, None, row(json!({ "netto": "99.00" }))),
        ),
        (
            "the tax of the row above its rate",
            capture(
                None,
                None,
                row(json!({ "netto": "90.00", "steuersatz": "7", "steuer": "17.10" })),
            ),
        ),
        (
            "foreign currency",
            capture(Some("50.00"), Some("USD"), row(json!({ "brutto": "50.00" }))),
        ),
        (
            "the rate of an explicit key",
            capture(
                None,
                None,
                row(json!({ "netto": "50.00", "steuersatz": "0", "steuerschluessel": "VST_19" })),
            ),
        ),
    ];
    let agent = Actor::Agent {
        id: Uuid::new_v4(),
        on_behalf_of: None,
        without_payroll: false,
    };
    for actor in [
        Actor::ApiSchluessel { id: key },
        Actor::Regel { id: regel },
        agent.clone(),
    ] {
        let mut ungefragt = vec![];
        for (fall, p) in &faelle {
            match i.exec_als(actor.clone(), &m, "buchung.record", p.clone()).await {
                Err(e) if e.code == decuma_commands::Code::NeedsHuman => {}
                _ => ungefragt.push(*fall),
            }
        }
        assert_eq!(ungefragt, Vec::<&str>::new(), "{actor:?}");
        // Within the limit: decided, not asked (whatever the capture itself answers).
        let p = capture(None, None, row(json!({ "netto": "50.00" })));
        let r = i.exec_als(actor.clone(), &m, "buchung.record", p).await;
        assert!(
            !matches!(&r, Err(e) if e.code == decuma_commands::Code::NeedsHuman),
            "{actor:?}: {r:?}"
        );
    }
    i.ende().await;
}

// ---------- Work 1b: Rücknahme of a Regel (#137, processes 6a, cases rn-xx) ----------

/// A Kontierungsregel drafted from a first Vorgang a person booked, switched on.
async fn kontierungsregel(i: &I, t: &str, m: &str) -> String {
    let b = i.beleg(t, m, "K-0", "119.00").await;
    i.ok(t, m, "buchung.record", erfassung(&b, "K-0", "119.00")).await;
    i.zustellen().await;
    let e = i
        .q(t, m, "rule.draft_from_case", json!({ "case_id": b["case_id"] }))
        .await;
    let r = i.ok(t, m, "rule.create", json!({ "rule": e["rule"] })).await;
    let id = r["rule_id"].as_str().unwrap().to_string();
    i.ok(t, m, "rule.activate", json!({ "rule_id": id })).await;
    id
}

impl I {
    async fn mit_schluessel(&self, t: &str, m: &str, name: &str, p: Value, key: &str) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}/v1/commands/{name}", self.url))
            .bearer_auth(t)
            .header("decuma-mandant", m)
            .header("idempotency-key", key)
            .header("accept-language", "de")
            .json(&json!({ "payload": p }))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn vorschau(&self, t: &str, m: &str, id: &str, a: Value) -> Value {
        self.q(t, m, "rule.rollback_preview", json!({ "rule_id": id, "selection": a }))
            .await
    }
}

/// What a Regel left: confirmations and attempts.
async fn regel_spuren(db: &mut PgConnection, regel: &str) -> i64 {
    sqlx::query_scalar(
        "select (select count(*) from bestaetigung b where b.regel_id::text = $1)
              + (select count(*) from command_attempt a where a.actor->>'id' = $1)",
    )
    .bind(regel)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn zeilen_zahl(db: &mut PgConnection) -> i64 {
    sqlx::query_scalar(
        "select (select count(*) from buchung) + (select count(*) from command_log) + (select count(*) from bestaetigung)
              + (select count(*) from vorgang where zustand = 'gebucht')",
    )
    .fetch_one(db)
    .await
    .unwrap()
}

/// rn-01 to rn-07, rn-34, rn-35, rn-37, rn-38, rn-41, rn-44 to rn-46: a paused Regel's Buchungen
/// are reversed in one Command after its preview; the refusals carry their codes and next steps;
/// no Regel reacts to the Stornos; the corrected Regel is applied again.
#[tokio::test]
async fn slow_a_paused_regel_is_taken_back_in_one_command() {
    let i = start().await;
    let (t, m) = i.gmbh("ruecknahme@example.com").await;
    let id = kontierungsregel(&i, &t, &m).await;
    let mut belege = vec![];
    for (n, brutto) in [("R-1", "100.00"), ("R-2", "130.00"), ("R-3", "150.00")] {
        belege.push(i.beleg(&t, &m, n, brutto).await);
    }
    i.zustellen().await;
    // Another active Regel reacts to every Buchung (it asks, so it leaves a confirmation).
    let folge = i
        .ok(
            &t,
            &m,
            "rule.create",
            json!({ "rule": { "name": "Jede Buchung", "kind": "automatisierung",
            "trigger": "buchung.posted", "action": { "command": "rule.pause", "payload": { "rule_id": id } } } }),
        )
        .await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": folge["rule_id"] }))
        .await;
    // rn-02: active Regel: the preview warns, the Command is refused.
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(
        (v["count"].as_u64(), codes(&v).contains(&"regel_aktiv".into())),
        (Some(3), true),
        "{v}"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "preview_hash": v["preview_hash"], "rationale": "falsche Kategorie" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str(), r["next_step"].as_str()),
        (409, Some("conflict"), Some("Regel pausieren")),
        "{r}"
    );
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": id })).await;
    // rn-05: the preview twice: same hash, nothing changed.
    let mut db = i.admin().await;
    let vorher = zeilen_zahl(&mut db).await;
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(
        i.vorschau(&t, &m, &id, json!({})).await["preview_hash"],
        v["preview_hash"]
    );
    assert_eq!(zeilen_zahl(&mut db).await, vorher, "a preview changes nothing");
    assert_eq!(v["versions"], json!([{ "version": 1, "buchungen": 3 }]));
    // rn-04: no hash, no Begründung.
    let (s, r) = i
        .cmd(&t, &m, "rule.roll_back", json!({ "rule_id": id, "rationale": "x" }))
        .await;
    assert_eq!((s, r["next_step"].as_str()), (422, Some("Vorschau abrufen")), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "preview_hash": v["preview_hash"] }),
        )
        .await;
    assert_eq!((s, r["next_step"].as_str()), (422, Some("Begründung angeben")), "{r}");
    // rn-03, rn-06: a person corrects one Buchung after the preview: the old hash is stale; the
    // new preview skips it (bereits_storniert).
    let erste = v["faelle"].as_array().unwrap().last().unwrap()["buchung_id"].clone();
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": erste })).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "preview_hash": v["preview_hash"], "rationale": "falsche Kategorie" }),
        )
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Vorschau erneut ansehen")),
        "{r}"
    );
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(v["count"], 2);
    assert_eq!(v["uebersprungen"][0]["reason"], "bereits_storniert", "{v}");
    assert_eq!(
        zeilen_zahl(&mut db).await,
        vorher + 1,
        "only the person's Storno was posted (Buchung and entry in, Vorgang out)"
    );
    i.zustellen().await;
    let fid = folge["rule_id"].as_str().unwrap().to_string();
    let vor_rn = regel_spuren(&mut db, &fid).await;
    assert!(vor_rn > 0, "the other Regel reacts to a person's Storno");
    // rn-01, rn-34: one Command, idempotent by key.
    let p = json!({ "rule_id": id, "preview_hash": v["preview_hash"], "rationale": "falsche Kategorie" });
    let (s, r) = i.mit_schluessel(&t, &m, "rule.roll_back", p.clone(), "rn-1").await;
    assert_eq!(s, 200, "{r}");
    let (_, r2) = i.mit_schluessel(&t, &m, "rule.roll_back", p.clone(), "rn-1").await;
    assert_eq!(r2["rollback_id"], r["rollback_id"], "rn-34");
    assert_eq!(
        (r["count"].as_u64(), r["stornos"].as_array().unwrap().len()),
        (Some(2), 2)
    );
    assert_eq!(r["cases"].as_array().unwrap().len(), 2);
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where command = 'rule.roll_back'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1, "one entry in the Verlauf");
    for s in r["stornos"].as_array().unwrap() {
        let (von, begr): (Uuid, Option<String>) = sqlx::query_as(
            "select b.storno_von, (select l.begruendung from command_log l where l.command = 'buchung.storno'
               and l.result->>'storno_id' = b.id::text) from buchung b where b.id = $1",
        )
        .bind(s["storno_id"].as_str().unwrap().parse::<Uuid>().unwrap())
        .fetch_one(&mut db)
        .await
        .unwrap();
        assert_eq!(
            von.to_string(),
            s["buchung_id"].as_str().unwrap(),
            "each Storno names its original"
        );
        assert!(begr.unwrap().ends_with("falsche Kategorie"));
    }
    for vg in r["cases"].as_array().unwrap() {
        let v = i.q(&t, &m, "case.get", json!({ "case_id": vg })).await;
        assert_ne!(v["state"], "gebucht", "{v}");
    }
    let saldo: decuma_core::Betrag = sqlx::query_scalar(
        "select coalesce(sum(case when seite = 'soll' then betrag else -betrag end), 0) from buchungszeile z join buchung b on b.id = z.buchung_id
         where b.storno_von is not null or exists (select 1 from buchung s where s.storno_von = b.id)",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert!(saldo.is_zero(), "trial balance of originals and Stornos is zero");
    // rn-35: the same key with another preview.
    let (s, r3) = i
        .mit_schluessel(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "preview_hash": "anders", "rationale": "falsche Kategorie" }),
            "rn-1",
        )
        .await;
    assert_eq!((s, r3["code"].as_str()), (409, Some("idempotency_conflict")), "{r3}");
    // rn-37: the other Regel issued nothing for the Stornos; one notification.
    i.zustellen().await;
    let fs = regel_spuren(&mut db, &fid).await;
    assert_eq!(fs, vor_rn, "no Regel reacts to the Stornos of a Rücknahme");
    let b: i64 = sqlx::query_scalar("select count(*) from benachrichtigung where anlass = 'regel_zurueckgenommen'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(b, 1, "one notification for the whole Rücknahme");
    // rn-07, rn-46: nothing left: refused, no second entry.
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(v["count"], 0);
    let (s, r4) = i
        .cmd(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "preview_hash": v["preview_hash"], "rationale": "noch mal" }),
        )
        .await;
    assert_eq!((s, r4["code"].as_str()), (409, Some("conflict")), "{r4}");
    assert!(r4["next_step"].as_str().unwrap().contains("bereits_storniert"), "{r4}");
    // rn-45: applying again needs the Regel on; rn-44: resumed unchanged warns.
    let rid = r["rollback_id"].clone();
    let (s, r5) = i
        .cmd(&t, &m, "rule.apply_again", json!({ "rule_id": id, "rollback_id": rid }))
        .await;
    assert_eq!((s, r5["next_step"].as_str()), (409, Some("Regel fortsetzen")), "{r5}");
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": folge["rule_id"] })).await;
    let a = i.ok(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    assert!(codes(&a).contains(&"rule_unchanged_after_rollback".into()), "{a}");
    // rn-45: the corrected Regel (up to 140.00) books the 130.00 Vorgang and leaves the 150.00 one.
    let mut regel = i.q(&t, &m, "rule.get", json!({ "rule_id": id })).await;
    regel["condition"]["all"][2]["wert"] = json!("140.00");
    let neu = json!({ "name": regel["name"], "kind": regel["kind"], "trigger": regel["trigger"], "condition": regel["condition"], "action": regel["action"] });
    i.ok(&t, &m, "rule.update", json!({ "rule_id": id, "rule": neu })).await;
    let rn = i.q(&t, &m, "rule.rollbacks", json!({ "rule_id": id })).await;
    let passt: Vec<bool> = rn[0]["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["matches"].as_bool().unwrap())
        .collect();
    assert_eq!(passt.iter().filter(|p| **p).count(), 1, "{rn}");
    let e = i
        .ok(&t, &m, "rule.apply_again", json!({ "rule_id": id, "rollback_id": rid }))
        .await;
    assert_eq!(
        (
            e["posted"].as_array().unwrap().len(),
            e["im_eingang"].as_array().unwrap().len()
        ),
        (1, 1),
        "{e}"
    );
    // rn-38: a Regel with the Rücknahme as action is not saved.
    let (s, r6) = i
        .cmd(
            &t,
            &m,
            "rule.create",
            json!({ "rule": { "name": "Schleife", "kind": "automatisierung", "trigger": "rule.paused",
            "action": { "command": "rule.roll_back", "payload": { "rule_id": "{{regel_id}}" } } } }),
        )
        .await;
    assert_eq!(
        (s, r6["next_step"].as_str()),
        (422, Some("andere Aktion wählen")),
        "{r6}"
    );
    // rn-41: unknown Regel and a Regel of another Mandant: the same answer.
    let (t2, m2) = i.gmbh("andere@example.com").await;
    let fremd = |rid: String| json!({ "payload": { "rule_id": rid } });
    let (s1, a1) = i
        .post("/v1/queries/rule.rollback_preview", &t2, Some(&m2), fremd(id.clone()))
        .await;
    let (s2, a2) = i
        .post(
            "/v1/queries/rule.rollback_preview",
            &t2,
            Some(&m2),
            fremd(Uuid::new_v4().to_string()),
        )
        .await;
    assert_eq!((s1, &a1), (s2, &a2));
    assert_eq!(a1["code"], "not_found");
    i.ende().await;
}

/// The Buchung a Regel posted for a Vorgang.
async fn regel_buchung(db: &mut PgConnection, vorgang: &Value) -> String {
    let id: Uuid = sqlx::query_scalar(
        "select id from buchung where vorgang_id = $1 and storno_von is null order by nummer limit 1",
    )
    .bind(vorgang.as_str().unwrap().parse::<Uuid>().unwrap())
    .fetch_one(db)
    .await
    .unwrap();
    id.to_string()
}

/// rn-08, rn-11, rn-13 to rn-19, rn-21: each skip reason leaves its Buchung untouched and lists it
/// with the reason and what it depends on; a transmitted period is skipped by default (with the
/// remark "unverzüglich" where tax was understated) and included only by a human with the Freigabe
/// capability and the second factor, and only once the rule data allow it (rn-17); a Freigabe of
/// an untransmitted Meldung becomes void.
#[tokio::test]
async fn slow_what_a_ruecknahme_skips_stays_and_is_listed() {
    let i = start().await;
    let (t, m) = i.gmbh("skip@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    // The Regel books Eingangsrechnungen as open (Verbindlichkeit).
    let b0 = i.beleg(&t, &m, "K-0", "119.00").await;
    let mut e0 = erfassung(&b0, "K-0", "119.00");
    e0["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e0).await;
    i.zustellen().await;
    let e = i
        .q(&t, &m, "rule.draft_from_case", json!({ "case_id": b0["case_id"] }))
        .await;
    let id = i.ok(&t, &m, "rule.create", json!({ "rule": e["rule"] })).await["rule_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    let april = i.beleg_am(&t, &m, "A-1", "119.00", "2026-04-01").await;
    i.zustellen().await;
    i.clock.set("2026-05-06T09:00:00Z".parse().unwrap());
    let t = i.anmelden("skip@example.com").await;
    let mai: Vec<Value> = {
        let mut v = vec![];
        for n in ["M-geteilt", "M-bar", "M-bank", "M-frei"] {
            v.push(i.beleg_am(&t, &m, n, "121.00", "2026-05-05").await);
        }
        v
    };
    i.zustellen().await;
    // rn-08: one case a person confirmed.
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        json!({ "approval_class": "ledger_write", "column": "regel", "entscheidung": "fragt_nach" }),
    )
    .await;
    let best = i.beleg_am(&t, &m, "M-best", "121.00", "2026-05-06").await;
    i.zustellen().await;
    let offen = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    i.ok(
        &t,
        &m,
        "confirmation.accept",
        json!({ "bestaetigung_id": offen["rows"][0]["bestaetigung_id"] }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        json!({ "approval_class": "ledger_write", "column": "regel", "entscheidung": "darf_allein" }),
    )
    .await;
    i.clock.set("2026-06-04T09:00:00Z".parse().unwrap());
    let t = i.anmelden("skip@example.com").await;
    let juni = i.beleg_am(&t, &m, "J-1", "130.00", "2026-06-03").await;
    i.zustellen().await;
    i.clock.set("2026-07-10T09:00:00Z".parse().unwrap());
    let t = i.anmelden("skip@example.com").await;
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": id })).await;
    let mut db = i.admin().await;
    // rn-14: a person books on the Beleg of a Buchung of the Regel too.
    i.ok(&t, &m, "buchung.post", json!({ "date": "2026-05-05", "text": "Nachtrag", "belege": [mai[0]["beleg_id"]],
        "rows": [{ "konto": "6815", "side": "debit", "amount": "10.00" }, { "konto": "1800", "side": "credit", "amount": "10.00" }] })).await;
    // rn-13: a person pays one in cash (from the Kasse, D-279); rn-11: a person matches a bank
    // payment to another.
    i.ok(
        &t,
        &m,
        "cash_box.create",
        json!({ "name": "Kasse", "anfangsbestand": "1000.00", "opened_on": "2026-01-01" }),
    )
    .await;
    let bar = regel_buchung(&mut db, &mai[1]["case_id"]).await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": bar }], "date": "2026-05-10", "weg": "bar" }),
    )
    .await;
    let bank = regel_buchung(&mut db, &mai[2]["case_id"]).await;
    let konto = i.ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 1), "opening_balance": "1000.00", "opened_on": "2026-01-01" })).await;
    let u = i.ok(&t, &m, "bank_transaction.deliver", json!({ "bank_account_id": konto["bank_account_id"],
        "opening_balance": { "amount": "1000.00", "date": "2026-05-12" }, "closing_balance": { "amount": "879.00", "date": "2026-05-12" },
        "umsaetze": [{ "posting_date": "2026-05-12", "amount": "-121.00", "name": "Energie Muster AG", "remittance_info": "M-bank" }] })).await;
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u["bank_transaction_ids"][0], "posten": [bank] }),
    )
    .await;
    // rn-15, rn-16: April is transmitted; rn-21: June is freigegeben, not transmitted.
    i.ok(&t, &m, "filing.record_external", json!({ "meldung": "ustva-2026-04", "transmitted_on": "2026-05-08", "transferticket": "et-april", "werte": { "83": "0.00" } })).await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-06" })).await;
    i.ok(
        &t,
        &m,
        "filing.release",
        json!({ "meldung": "ustva-2026-06", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true }),
    )
    .await;

    let v = i.vorschau(&t, &m, &id, json!({})).await;
    let mut nach: std::collections::BTreeMap<String, (Value, Value)> = Default::default();
    for (n, b) in [
        ("april", &april),
        ("geteilt", &mai[0]),
        ("bar", &mai[1]),
        ("bank", &mai[2]),
        ("frei", &mai[3]),
        ("juni", &juni),
        ("best", &best),
    ] {
        let bid = regel_buchung(&mut db, &b["case_id"]).await;
        let f = v["faelle"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["buchung_id"] == bid)
            .unwrap_or_else(|| panic!("{n}: {v}"));
        nach.insert(n.into(), (f["reason"].clone(), f["bezug"].clone()));
    }
    assert_eq!(nach["april"].0, "zeitraum_festgeschrieben", "rn-15");
    assert_eq!(nach["april"].1, "ustva-2026-04");
    assert_eq!(nach["geteilt"].0, "beleg_geteilt", "rn-14");
    assert_eq!(nach["bar"].0, "folgebuchung", "rn-13");
    assert_eq!(nach["bank"].0, "posten_ausgeglichen", "rn-11");
    assert!(
        nach["bank"].1.as_str().unwrap().starts_with("Buchung "),
        "names the payment"
    );
    assert_eq!(nach["best"].0, "von_person_bestaetigt", "rn-08");
    assert_eq!(
        (nach["frei"].0.clone(), nach["juni"].0.clone()),
        (Value::Null, Value::Null)
    );
    let w: Vec<&Value> = v["warnings"].as_array().unwrap().iter().collect();
    let text = |c: &str| {
        w.iter()
            .find(|x| x["code"] == c)
            .map(|x| x["text"].as_str().unwrap().to_string())
            .unwrap_or_default()
    };
    assert!(text("festgeschrieben_untouched").contains("unverzüglich"), "rn-16: {v}");
    assert!(text("festgeschrieben_untouched").contains("§ 153 Abs. 1 AO"));
    assert!(!text("freigabe_verfaellt").is_empty(), "rn-21 in the preview");
    let april_z = v["periods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["meldung"] == "ustva-2026-04")
        .unwrap();
    assert_eq!(
        (april_z["uebersprungen"].as_bool(), april_z["vorsteuer"].as_str()),
        (Some(true), Some("19.00")),
        "the difference per Meldung"
    );
    // rn-18, rn-19: who may include the transmitted period.
    let inkl = json!({ "festgeschrieben": ["ustva-2026-04"] });
    let p = json!({ "rule_id": id, "selection": inkl, "preview_hash": "egal", "rationale": "falsch" });
    let (tm, _) = i
        .mitglied(&t, &m, "ohne@example.com", json!({ "verwalten": true }))
        .await;
    let (s, r) = i.cmd(&tm, &m, "rule.roll_back", p.clone()).await;
    assert_eq!(r["code"], "needs_human", "rn-18 team member without Freigabe: {s} {r}");
    let (tf, _) = i
        .mitglied(
            &t,
            &m,
            "mitfreigabe@example.com",
            json!({ "verwalten": true, "release": true }),
        )
        .await;
    let (_, r) = i.cmd(&tf, &m, "rule.roll_back", p.clone()).await;
    assert_eq!(r["code"], "second_factor_required", "rn-19: {r}");
    // The Rücknahme: two Stornos, every skipped Buchung untouched, the June Freigabe void.
    let r = i
        .ok(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "preview_hash": v["preview_hash"], "rationale": "falsche Kategorie" }),
        )
        .await;
    assert_eq!(r["count"], 2, "{r}");
    assert!(codes(&r).contains(&"freigabe_verfaellt".into()), "rn-21: {r}");
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-06" })).await;
    assert_eq!(l["state"], "entwurf", "rn-21");
    let n: i64 = sqlx::query_scalar(
        "select count(*) from buchung s join buchung b on b.id = s.storno_von where b.actor->>'kind' = 'regel'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(n, 2, "skipped Buchungen are untouched");
    // rn-17: the Inhaber includes April (the rule data ships): the Storno counts in
    // April, the Meldung needs a Berichtigung with its full values, the transmitted values stay.
    let vi = i.vorschau(&t, &m, &id, inkl.clone()).await;
    assert_eq!(vi["count"], 1, "{vi}");
    let gesendet: i64 = sqlx::query_scalar("select count(*) from uebermittlung")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let r = i.ok(&t, &m, "rule.roll_back", json!({ "rule_id": id, "selection": inkl, "preview_hash": vi["preview_hash"], "rationale": "falsche Kategorie" })).await;
    assert!(codes(&r).contains(&"berichtigung_noetig".into()), "{r}");
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    assert_eq!(l["state"], "berichtigung_noetig");
    // The berichtigte Voranmeldung of April itself: Kennzahl 10 and the full values of the period.
    assert_eq!(
        (l["stand"]["werte"]["10"].as_str(), l["stand"]["version"].as_i64()),
        (Some("1"), Some(2)),
        "{l}"
    );
    assert_eq!(
        l["stand"]["werte"]["66"], "19.00",
        "the Vorsteuer of the Buchung left in April"
    );
    let md: chrono::NaiveDate = sqlx::query_scalar("select z.meldedatum from buchungszeile z join buchung s on s.id = z.buchung_id where s.storno_von::text = $1 and z.meldedatum is not null limit 1")
        .bind(regel_buchung(&mut db, &april["case_id"]).await)
        .fetch_one(&mut db).await.unwrap();
    assert_eq!(
        md.to_string(),
        "2026-04-01",
        "the Storno counts in the original's period"
    );
    let jetzt: i64 = sqlx::query_scalar("select count(*) from uebermittlung")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(jetzt, gesendet, "the transmitted Meldungsstand is unchanged");
    i.ende().await;
}

/// Two transmitted Voranmeldungen (April, May 2026) with a Buchung of a paused Regel in each.
async fn zwei_uebermittelte(i: &I, email: &str) -> (String, String, String, [Value; 2]) {
    let (t, m) = i.gmbh(email).await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    let id = kontierungsregel(i, &t, &m).await;
    let april = i.beleg_am(&t, &m, "A-1", "119.00", "2026-04-01").await;
    i.zustellen().await;
    i.clock.set("2026-05-13T09:00:00Z".parse().unwrap());
    let t = i.anmelden(email).await;
    let mai = i.beleg_am(&t, &m, "M-1", "121.00", "2026-05-12").await;
    i.zustellen().await;
    i.clock.set("2026-06-10T09:00:00Z".parse().unwrap());
    let t = i.anmelden(email).await;
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": id })).await;
    for (z, am) in [("ustva-2026-04", "2026-05-08"), ("ustva-2026-05", "2026-06-09")] {
        // The values as computed, so the period stands as transmitted.
        let l = i.q(&t, &m, "filing.get", json!({ "meldung": z })).await;
        let werte: serde_json::Map<String, Value> = l["stand"]["werte"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.chars().all(|c| c.is_ascii_digit()) && k.as_str() != "10")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        i.ok(
            &t,
            &m,
            "filing.record_external",
            json!({ "meldung": z, "transmitted_on": am, "transferticket": format!("et-{z}"), "werte": werte }),
        )
        .await;
        assert_eq!(
            i.q(&t, &m, "filing.get", json!({ "meldung": z })).await["state"],
            "uebermittelt"
        );
    }
    (t, m, id, [april, mai])
}

/// rn-17 to rn-19 (domain review, condition a): a transmitted period is included only by a
/// human with the Freigabe right and the second factor, one by one; the included period gets the
/// Berichtigung of exactly that period (ustva-ber-004); a period not ticked stays untouched and is
/// listed as skipped.
#[tokio::test]
async fn slow_transmitted_periods_are_included_one_by_one() {
    let i = start().await;
    let (t, m, id, [april, mai]) = zwei_uebermittelte(&i, "einzeln@example.com").await;
    let mut db = i.admin().await;
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(v["count"], 0, "nothing preselected: {v}");
    let inkl = json!({ "festgeschrieben": ["ustva-2026-04"] });
    let p = json!({ "rule_id": id, "selection": inkl, "preview_hash": "egal", "rationale": "falsch" });
    let (tm, _) = i
        .mitglied(&t, &m, "ohne-freigabe@example.com", json!({ "verwalten": true }))
        .await;
    assert_eq!(
        i.cmd(&tm, &m, "rule.roll_back", p.clone()).await.1["code"],
        "needs_human",
        "without the Freigabe right"
    );
    let (tf, _) = i
        .mitglied(
            &t,
            &m,
            "ohne-faktor@example.com",
            json!({ "verwalten": true, "release": true }),
        )
        .await;
    assert_eq!(
        i.cmd(&tf, &m, "rule.roll_back", p).await.1["code"],
        "second_factor_required",
        "without the second factor"
    );
    let vi = i.vorschau(&t, &m, &id, inkl.clone()).await;
    assert_eq!(vi["count"], 1, "{vi}");
    let r = i.ok(&t, &m, "rule.roll_back", json!({ "rule_id": id, "selection": inkl, "preview_hash": vi["preview_hash"], "rationale": "falsche Kategorie" })).await;
    let a = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    assert_eq!(
        (a["state"].as_str(), a["stand"]["werte"]["10"].as_str()),
        (Some("berichtigung_noetig"), Some("1")),
        "{a}"
    );
    let b = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-05" })).await;
    assert_eq!(b["state"], "uebermittelt", "May untouched: {b}");
    let skip = r["uebersprungen"].as_array().unwrap();
    assert!(
        skip.iter()
            .any(|g| g["reason"] == "zeitraum_festgeschrieben" && g["bezug"] == "ustva-2026-05"),
        "{r}"
    );
    let mut storniert = vec![];
    for v in [&april, &mai] {
        let b = regel_buchung(&mut db, &v["case_id"]).await;
        storniert.push(
            sqlx::query_scalar::<_, bool>("select exists(select 1 from buchung where storno_von::text = $1)")
                .bind(b)
                .fetch_one(&mut db)
                .await
                .unwrap(),
        );
    }
    assert_eq!(storniert, [true, false], "April reversed, the May Buchung stays");
    i.ende().await;
}

/// ustva-ber-008 (domain review, condition b): a Buchung in a year whose
/// Umsatzsteuererklärung is filed in the product or recorded as filed elsewhere, or in a locked
/// year (I-28), is never reversed, even when its period is included; with both, `jahr_gesperrt`.
#[tokio::test]
async fn slow_the_yearly_return_or_a_locked_year_holds_back_an_included_period() {
    let i = start().await;
    let (t, m, id, _) = zwei_uebermittelte(&i, "jahr@example.com").await;
    let mut db = i.admin().await;
    let inkl = json!({ "festgeschrieben": ["ustva-2026-04", "ustva-2026-05"] });
    assert_eq!(i.vorschau(&t, &m, &id, inkl.clone()).await["count"], 2);
    for (fall, grund) in [
        ("im_produkt", "jahreserklaerung_uebermittelt"),
        ("extern", "jahreserklaerung_uebermittelt"),
        ("gesperrt", "jahr_gesperrt"),
        ("beide", "jahr_gesperrt"),
    ] {
        let mut neu: Vec<String> = vec![];
        if fall == "gesperrt" || fall == "beide" {
            {
                // Planned Command of Year-end 1 (not built): a direct row of its log entry.
                let s: String = sqlx::query_scalar(
                    "insert into command_log (mandant_id, seq, at, actor, command, payload, result, prev_hash, hash)
                     select $1::uuid, max(seq) + 1, now(), '{}', 'year.festschreiben', '{\"year\": 2026}', '{}',
                            (array_agg(hash order by seq desc))[1], decode(repeat('11', 32), 'hex')
                     from command_log where mandant_id = $1::uuid returning seq::text",
                )
                .bind(&m)
                .fetch_one(&mut db)
                .await
                .unwrap();
                neu.push(s);
            }
        }
        if fall != "gesperrt" {
            {
                let freigabe: Option<String> = if fall == "im_produkt" || fall == "beide" {
                    Some(sqlx::query_scalar(
                        "insert into meldung_freigabe (mandant_id, id, meldung, version, hash, stand, werte, formular, formular_ab, stammdaten, actor, erstellt_am)
                         values ($1::uuid, gen_random_uuid(), 'ust-2026', 1, decode(repeat('00', 32), 'hex'), '{}', '{}', 'ust', '2026-01-01', '{}', '{}', now()) returning id::text",
                    )
                    .bind(&m)
                    .fetch_one(&mut db)
                    .await
                    .unwrap())
                } else {
                    None
                };
                let u: String = sqlx::query_scalar(
                    "insert into uebermittlung (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, weg, hash, stand, stammdaten, actor, begonnen_am)
                     values ($1::uuid, gen_random_uuid(), 'ust-2026', 'umsatzsteuererklaerung', '2026-01-01', '2026-12-31', 1, $2::uuid,
                             case when $2::uuid is null then 'extern' else 'eric' end, decode(repeat('00', 32), 'hex'), '{}', '{}', '{}', now()) returning id::text",
                )
                .bind(&m)
                .bind(&freigabe)
                .fetch_one(&mut db)
                .await
                .unwrap();
                for q in [
                    "insert into uebermittlung_ergebnis (mandant_id, uebermittlung_id, ergebnis, transferticket, uebermittelt_am, actor, erfasst_am)
                     values ($1::uuid, $2::uuid, 'angenommen', 'et-jahr', '2027-06-15', '{}', now())",
                    "insert into uebermittelt (mandant_id, meldung, version, uebermittlung_id) values ($1::uuid, 'ust-2026', 1, $2::uuid)",
                ] {
                    sqlx::query(q).bind(&m).bind(&u).execute(&mut db).await.unwrap();
                }
                neu.extend([Some(u), freigabe].into_iter().flatten());
            }
        }
        let v = i.vorschau(&t, &m, &id, inkl.clone()).await;
        assert_eq!(v["count"], 0, "{fall}: nothing is reversed: {v}");
        assert!(
            v["faelle"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| f["reason"] == grund)
                .count()
                == 2,
            "{fall}: {v}"
        );
        // Test only: take the row away again (insert-only tables, triggers off).
        sqlx::query("set session_replication_role = replica")
            .execute(&mut db)
            .await
            .unwrap();
        for q in [
            "delete from command_log where mandant_id = $1::uuid and seq::text = $2 and command = 'year.festschreiben'",
            "delete from uebermittelt where mandant_id = $1::uuid and uebermittlung_id::text = $2",
            "delete from uebermittlung_ergebnis where mandant_id = $1::uuid and uebermittlung_id::text = $2",
            "delete from uebermittlung where mandant_id = $1::uuid and id::text = $2",
            "delete from meldung_freigabe where mandant_id = $1::uuid and id::text = $2",
        ] {
            for x in &neu {
                sqlx::query(q).bind(&m).bind(x).execute(&mut db).await.unwrap();
            }
        }
        sqlx::query("set session_replication_role = default")
            .execute(&mut db)
            .await
            .unwrap();
    }
    i.ende().await;
}

/// rn-10: a payment the Regel matched is released (Storno, the Offener Posten reopens, the
/// Bankumsatz is open again). rn-27 to rn-29: what a Folgeregel did on an Event of the Regel holds
/// the Buchung back unless the chain is included; an active Folgeregel is named; with both paused
/// the Folgeregel's Buchung is reversed first.
#[tokio::test]
async fn slow_a_matched_payment_is_released_and_the_chain_is_chosen() {
    let i = start().await;
    let (t, m) = i.gmbh("kette@example.com").await;
    let b0 = i.beleg(&t, &m, "K-0", "119.00").await;
    let mut e0 = erfassung(&b0, "K-0", "119.00");
    e0["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e0).await;
    i.zustellen().await;
    // rn-10: the shipped Regel matches the bank payment of the open Posten.
    let vorlage = i.q(&t, &m, "rule.templates", json!({})).await;
    let bank = i.ok(&t, &m, "rule.create", json!({ "rule": vorlage[0]["rule"] })).await["rule_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": bank })).await;
    let konto = i.ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 1), "opening_balance": "1000.00", "opened_on": "2026-01-01" })).await;
    let u = i.ok(&t, &m, "bank_transaction.deliver", json!({ "bank_account_id": konto["bank_account_id"],
        "opening_balance": { "amount": "1000.00", "date": "2026-04-02" }, "closing_balance": { "amount": "881.00", "date": "2026-04-02" },
        "umsaetze": [{ "posting_date": "2026-04-02", "amount": "-119.00", "name": "Energie Muster AG", "remittance_info": "K-0" }] })).await;
    i.zustellen().await;
    let mut db = i.admin().await;
    let posten = regel_buchung(&mut db, &b0["case_id"]).await;
    assert_eq!(
        i.q(&t, &m, "open_item.get", json!({ "open_item_id": posten })).await["state"],
        "ausgeglichen"
    );
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": bank })).await;
    let v = i.vorschau(&t, &m, &bank, json!({})).await;
    assert_eq!(
        (
            v["count"].as_u64(),
            v["abgleiche"].as_u64(),
            v["faelle"][0]["result"].as_str()
        ),
        (Some(1), Some(1), Some("loesen")),
        "{v}"
    );
    let r = i
        .ok(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": bank, "preview_hash": v["preview_hash"], "rationale": "falscher Posten" }),
        )
        .await;
    assert!(codes(&r).contains(&"posten_wieder_offen".into()), "{r}");
    assert_eq!(
        i.q(&t, &m, "open_item.get", json!({ "open_item_id": posten })).await["state"],
        "offen"
    );
    let lebend: i64 = sqlx::query_scalar("select count(*) from zuordnung o where o.umsatz_id::text = $1 and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id)")
        .bind(u["bank_transaction_ids"][0].as_str().unwrap()).fetch_one(&mut db).await.unwrap();
    assert_eq!(lebend, 0, "the Bankumsatz is open again");
    // rn-27: a Folgeregel pays every Posten the Kontierungsregel books.
    let e = i
        .q(&t, &m, "rule.draft_from_case", json!({ "case_id": b0["case_id"] }))
        .await;
    let id = i.ok(&t, &m, "rule.create", json!({ "rule": e["rule"] })).await["rule_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    // The Folgeregel pays in cash: from the Kasse (D-279).
    i.ok(
        &t,
        &m,
        "cash_box.create",
        json!({ "name": "Kasse", "anfangsbestand": "1000.00", "opened_on": "2026-01-01" }),
    )
    .await;
    let f = i.ok(&t, &m, "rule.create", json!({ "rule": { "name": "Bar bezahlt", "kind": "automatisierung", "trigger": "buchung.posted",
        "action": { "command": "payment.record", "payload": { "posten": [{ "open_item_id": "{{buchung_id}}" }], "date": "2026-04-02", "weg": "bar" } } } })).await["rule_id"].as_str().unwrap().to_string();
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": f })).await;
    let b1 = i.beleg(&t, &m, "K-1", "121.00").await;
    i.zustellen().await;
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": id })).await;
    let r1 = regel_buchung(&mut db, &b1["case_id"]).await;
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(
        (v["faelle"][0]["reason"].as_str(), v["faelle"][0]["bezug"].as_str()),
        (Some("folgeregel"), Some("Bar bezahlt")),
        "{v}"
    );
    assert_eq!(v["folgeregeln"][0]["buchungen"], 1);
    // rn-28: the chain with an active Folgeregel.
    let ketten = json!({ "mit_folgeregeln": true });
    let vk = i.vorschau(&t, &m, &id, ketten.clone()).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "selection": ketten, "preview_hash": vk["preview_hash"], "rationale": "falsch" }),
        )
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Folgeregel „Bar bezahlt“ pausieren")),
        "{r}"
    );
    // rn-29: both paused: the payment first, then the Buchung it rests on.
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": f })).await;
    let vk = i.vorschau(&t, &m, &id, ketten.clone()).await;
    let r = i
        .ok(
            &t,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "selection": ketten, "preview_hash": vk["preview_hash"], "rationale": "falsch" }),
        )
        .await;
    let reihe: Vec<&str> = r["stornos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["buchung_id"].as_str().unwrap())
        .collect();
    assert_eq!((reihe.len(), reihe[1]), (2, r1.as_str()), "{r}");
    i.ende().await;
}

/// rn-39, rn-40: an API-Schlüssel under the default policy gets needs_human and one pending
/// confirmation with the preview, stale after a change, accepted by a person afterwards.
/// rn-33: a fault in the middle leaves nothing posted and the chain verifies. The row
/// Sammelkorrektur: the cell Regel is fixed.
#[tokio::test]
async fn slow_a_key_asks_a_person_and_a_fault_leaves_nothing() {
    let i = start().await;
    let (t, m) = i.gmbh("schluessel-rn@example.com").await;
    let id = kontierungsregel(&i, &t, &m).await;
    for (n, brutto) in [("S-1", "100.00"), ("S-2", "110.00"), ("S-3", "120.00")] {
        i.beleg(&t, &m, n, brutto).await;
    }
    i.zustellen().await;
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": id })).await;
    let tab = i.q(&t, &m, "approval_policy.table", json!({})).await;
    let zeile = tab["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["approval_class"] == "bulk_correction")
        .unwrap()
        .clone();
    assert_eq!(
        (
            zeile["cells"]["regel"]["fest"].as_bool(),
            zeile["cells"]["regel"]["text"].as_str()
        ),
        (Some(true), Some("nie"))
    );
    assert_eq!(
        (
            zeile["cells"]["api_schluessel"]["entscheidung"].as_str(),
            zeile["cells"]["teammitglied"]["entscheidung"].as_str()
        ),
        (Some("fragt_nach"), Some("darf_allein"))
    );
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "approval_policy.set_cell",
            json!({ "approval_class": "bulk_correction", "column": "regel", "entscheidung": "darf_allein" }),
        )
        .await;
    assert_eq!(s, 422);
    // rn-33: the second of three Stornos fails.
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    let zweite = v["faelle"][1]["buchung_id"].as_str().unwrap().to_string();
    let mut db = i.admin().await;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "create function rn_fehler() returns trigger language plpgsql as $$ begin
           if new.storno_von = '{zweite}' then raise exception 'injected'; end if; return new; end $$;
         create trigger rn_fehler before insert on buchung for each row execute function rn_fehler();"
    )))
    .execute(&mut db)
    .await
    .unwrap();
    let p = json!({ "rule_id": id, "preview_hash": v["preview_hash"], "rationale": "falsch" });
    let (s, _) = i.cmd(&t, &m, "rule.roll_back", p.clone()).await;
    assert_eq!(s, 500);
    let (stornos, eintraege): (i64, i64) = sqlx::query_as("select (select count(*) from buchung where storno_von is not null), (select count(*) from command_log where command in ('rule.roll_back', 'buchung.storno'))")
        .fetch_one(&mut db).await.unwrap();
    assert_eq!((stornos, eintraege), (0, 0), "nothing posted, no entry");
    sqlx::raw_sql("drop trigger rn_fehler on buchung; drop function rn_fehler();")
        .execute(&mut db)
        .await
        .unwrap();
    let k = i.q(&t, &m, "history.check", json!({})).await;
    assert!(k["fault"].is_null(), "the chain verifies: {k}");
    // rn-39, rn-40.
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Skript", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, r) = i.cmd(&key, &m, "rule.roll_back", p.clone()).await;
    assert_eq!(r["code"], "needs_human", "{r}");
    let offen = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    assert_eq!(
        (offen["total"].as_u64(), offen["rows"][0]["command"].as_str()),
        (Some(1), Some("rule.roll_back")),
        "{offen}"
    );
    let alt = offen["rows"][0]["bestaetigung_id"].clone();
    assert!(
        r["next_step"].as_str().unwrap().contains(alt.as_str().unwrap()),
        "names the pending confirmation"
    );
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": zweite })).await;
    let (s, r) = i
        .cmd(&t, &m, "confirmation.accept", json!({ "bestaetigung_id": alt }))
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Vorschau erneut ansehen")),
        "rn-40: {r}"
    );
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    let (_, r) = i
        .cmd(
            &key,
            &m,
            "rule.roll_back",
            json!({ "rule_id": id, "preview_hash": v["preview_hash"], "rationale": "falsch" }),
        )
        .await;
    assert_eq!(r["code"], "needs_human");
    let offen = i
        .q(&t, &m, "confirmation.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    let neu = offen["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["bestaetigung_id"] != alt)
        .unwrap()["bestaetigung_id"]
        .clone();
    let a = i
        .ok(&t, &m, "confirmation.accept", json!({ "bestaetigung_id": neu }))
        .await;
    assert_eq!(a["result"]["count"], 2, "{a}");
    let actor: Value = sqlx::query_scalar("select actor from command_log where command = 'rule.roll_back'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(actor["kind"], "human", "the person who confirmed runs it");
    i.ende().await;
}

/// Payroll Commands of the class filing need both rights, as the Voranmeldung's: "Sieht Lohn" and
/// "Darf Meldungen freigeben". A member with only one of them is refused for every such Command;
/// with "Sieht Lohn" alone the payroll queries stay readable; the Inhaber passes the check (the
/// Command itself then answers about its data). No other right decides alone over a payroll entry.
#[tokio::test]
async fn payroll_filing_needs_the_lohn_and_the_freigabe_right() {
    let i = start().await;
    let (t, m) = i.gmbh("lohnchef@example.com").await;
    let (nur_lohn, _) = i
        .mitglied(&t, &m, "lohn@example.com", json!({ "verwalten": true, "lohn": true }))
        .await;
    let (nur_freigabe, _) = i
        .mitglied(
            &t,
            &m,
            "freigabe@example.com",
            json!({ "verwalten": true, "release": true }),
        )
        .await;
    // Both have the second factor, so a refusal is about the rights.
    i.faktor("lohn@example.com", &nur_lohn).await;
    i.faktor("freigabe@example.com", &nur_freigabe).await;
    let z = json!({ "period": "2026-01" });
    let filing = [
        (
            "lohnsteuer_anmeldung.release",
            json!({ "period": "2026-01", "hash": "00", "checked": true }),
        ),
        ("lohnsteuer_anmeldung.transmit", z.clone()),
        (
            "lohnsteuer_anmeldung.mark_as_transmitted",
            json!({ "period": "2026-01", "transferticket": "TT" }),
        ),
        (
            "lohnsteuer_anmeldung.record_external",
            json!({ "period": "2026-01", "transmitted_on": "2026-01-01", "transferticket": "TT", "werte": {} }),
        ),
    ];
    for (name, p) in &filing {
        for tm in [&nur_lohn, &nur_freigabe] {
            let (s, r) = i.cmd(tm, &m, name, p.clone()).await;
            assert_eq!(s, 403, "{name}: {r}");
            assert!(
                matches!(r["code"].as_str(), Some("not_allowed" | "needs_human")),
                "{name}: {r}"
            );
        }
        let (s, r) = i.cmd(&t, &m, name, p.clone()).await;
        assert!(s != 403, "the Inhaber passes {name}: {r}");
    }
    let (s, r) = i
        .post(
            "/v1/queries/lohnsteuer_anmeldung.get",
            &nur_lohn,
            Some(&m),
            json!({ "payload": z }),
        )
        .await;
    assert!(s != 403, "{r}");
    let (s, _) = i
        .post(
            "/v1/queries/lohnsteuer_anmeldung.get",
            &nur_freigabe,
            Some(&m),
            json!({ "payload": z }),
        )
        .await;
    assert_eq!(s, 403);
    // Every payroll entry needs "Sieht Lohn", and every Command also the right of its class.
    for e in i.app.exec.registry.iter() {
        let r = decuma_mandant::richtlinie::rechte_fuer(e);
        assert_eq!(
            decuma_mandant::richtlinie::ist_lohn(e.name),
            r.contains(&"lohn"),
            "{}",
            e.name
        );
        if e.freigabeklasse == Some(decuma_commands::Freigabeklasse::Filing) {
            assert!(r.contains(&"freigabe"), "{}", e.name);
        }
    }
    i.ende().await;
}

/// "Sieht Lohn" holds on every other way to payroll (audit of Lohn 1): the Verlauf entry of a payroll
/// Command, the export of the whole Mandant and a Regel that would run a payroll Command later
/// (granting the right stays with the Inhaber, R11). "Nur lesen" keeps the view of payroll.
#[tokio::test]
async fn sieht_lohn_holds_on_every_other_way() {
    let i = start().await;
    let (t, m) = i.gmbh("lohnaudit@example.com").await;
    i.ok(&t, &m, "krankenkasse.create", json!({ "valid_from": "2026-01-01", "name": "Muster-Krankenkasse",
        "betriebsnummer": "00000001", "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50" }))
        .await;
    let (ohne, _) = i
        .mitglied(&t, &m, "ohne@example.com", json!({ "verwalten": true }))
        .await;
    let (mit, mit_z) = i
        .mitglied(&t, &m, "mit@example.com", json!({ "verwalten": true, "lohn": true }))
        .await;
    let v = i.q(&t, &m, "history.list", json!({})).await;
    let seq = v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["command"] == "krankenkasse.create")
        .unwrap()["seq"]
        .clone();
    let lesen = |tk: String| {
        let seq = seq.clone();
        let m = m.clone();
        let i = &i;
        async move {
            i.post(
                "/v1/queries/history.get",
                &tk,
                Some(&m),
                json!({ "payload": { "seq": seq } }),
            )
            .await
        }
    };
    let (s, r) = lesen(ohne.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    assert_eq!(lesen(mit.clone()).await.0, 200);
    for (tk, alles) in [(&ohne, false), (&mit, true)] {
        let (s, r) = i.cmd(tk, &m, "mandant.export", json!({})).await;
        assert_eq!((s, r["payroll_included"].as_bool()), (200, Some(alles)), "{r}");
    }
    let regel = json!({ "rule": { "name": "Lauf", "kind": "automatisierung", "trigger": "case.ready",
        "action": { "command": "payroll_run.correct", "payload": {} } } });
    let (s, r) = i.cmd(&ohne, &m, "rule.create", regel.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    assert_eq!(i.cmd(&mit, &m, "rule.create", regel).await.0, 200);
    i.ok(
        &t,
        &m,
        "access.set_read_only",
        json!({ "access_id": mit_z, "nur_lesen": true }),
    )
    .await;
    let (s, r) = i
        .post(
            "/v1/queries/payroll_run.get",
            &mit,
            Some(&m),
            json!({ "payload": { "month": "2026-01" } }),
        )
        .await;
    assert!(s != 403, "{r}");
    assert_eq!(lesen(mit.clone()).await.0, 200);
    i.ende().await;
}

/// A member without "Sieht Lohn" sees a payroll Regel and its waiting confirmation without their
/// payload template, and no payroll Command or query among the tools of access.commands (MCP).
#[tokio::test]
async fn payroll_regeln_and_tools_stay_hidden_without_lohn() {
    let i = start().await;
    let (t, m) = i.gmbh("regelchef@example.com").await;
    let (ohne, _) = i.mitglied(&t, &m, "ohnelohn@example.com", Value::Null).await;
    let (mit, _) = i
        .mitglied(
            &t,
            &m,
            "mitlohn@example.com",
            json!({ "verwalten": true, "lohn": true }),
        )
        .await;
    let vorlage = json!({ "month": "{{beleg_id}}" });
    let r = i
        .ok(
            &t,
            &m,
            "rule.create",
            json!({ "rule": { "name": "Lauf", "kind": "automatisierung", "trigger": "case.ready",
            "action": { "command": "payroll_run.correct", "payload": vorlage } } }),
        )
        .await;
    let regel_id: Uuid = r["rule_id"].as_str().unwrap().parse().unwrap();
    let mut db = i.admin().await;
    sqlx::query(
        "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
         values ($1, $2, $3, 'payroll_run.correct', $4, 'lohn-test', 'offen', now())",
    )
    .bind(m.parse::<Uuid>().unwrap())
    .bind(Uuid::new_v4())
    .bind(regel_id)
    .bind(json!({ "month": "2026-01" }))
    .execute(&mut db)
    .await
    .unwrap();
    for (tm, sichtbar) in [(&ohne, false), (&mit, true)] {
        let l = i.q(tm, &m, "rule.get", json!({ "rule_id": regel_id })).await;
        assert_eq!(l["action"]["payload"] == vorlage, sichtbar, "{l}");
        let l = i.q(tm, &m, "rule.list", json!({})).await;
        assert_eq!(l["rows"][0]["action"]["payload"] == vorlage, sichtbar, "{l}");
        let b = i.q(tm, &m, "confirmation.list", json!({})).await;
        assert_eq!(
            b["rows"][0]["payload"] == json!({ "month": "2026-01" }),
            sichtbar,
            "{b}"
        );
        let befehle = i.q(tm, &m, "access.commands", json!({})).await;
        let lohn = befehle
            .as_array()
            .unwrap()
            .iter()
            .any(|n| decuma_mandant::richtlinie::ist_lohn(n.as_str().unwrap()));
        assert_eq!(lohn, sichtbar, "{befehle}");
    }
    i.ende().await;
}

/// Audit (D-256): a Command marked for the second factor does not pass through a confirmation.
/// Since the security review of api-fix a Regel cannot even name such a Command of a person
/// (creating an API-Schlüssel is the team's, FUER_TEAM): rule.create refuses it.
#[tokio::test]
async fn a_confirmation_does_not_pass_a_second_factor_command_without_the_factor() {
    let i = start().await;
    let (t, m) = i.gmbh("inhaber-bf@example.com").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "rule.create",
            json!({ "rule": { "name": "Schlüssel", "kind": "automatisierung", "trigger": "rule.paused",
                "action": { "command": "api_key.create", "payload": { "name": "x", "approval_classes": [] } } } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ende().await;
}

// ---------- Berater, Prüfvermerk, Kanzlei ----------

impl I {
    /// Invites `email` as Berater to the Mandant; registers the person or accepts with `token`.
    /// The Berater confirms `beruf` on accepting (the Inhaber's steuerberater is the prefill).
    async fn berater(
        &self,
        t: &str,
        m: &str,
        email: &str,
        rechte: Value,
        token: Option<&str>,
        beruf: &str,
    ) -> (String, Value) {
        let e = self
            .ok(
                t,
                m,
                "access.invite",
                json!({ "email": email, "kind": "berater", "beruf": "steuerberater", "permissions": rechte }),
            )
            .await;
        let link = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
        if let Some(bt) = token {
            let (s, r) = self
                .post(
                    "/v1/commands/invitation.accept",
                    bt,
                    None,
                    json!({ "payload": { "token": link, "beruf": beruf } }),
                )
                .await;
            assert_eq!(s, 200, "{r}");
            return (bt.to_string(), e);
        }
        let (s, r) = self
            .anon(
                "commands",
                "invitation.register",
                json!({ "token": link, "password": PASSWORT, "beruf": beruf }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        let link = self.post_an(email).last().unwrap().link.clone().unwrap();
        let (s, b) = self
            .anon(
                "commands",
                "account.confirm_email",
                json!({ "token": link.split("token=").nth(1).unwrap() }),
            )
            .await;
        assert_eq!(s, 200, "the Zugriff comes with the confirmed address: {b}");
        let bt = self.anmelden(email).await;
        self.faktor(email, &bt).await;
        (bt, e)
    }
    async fn monatlich(&self, t: &str, m: &str) {
        self.ok(t, m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    }
    async fn kanzlei(&self, t: &str) -> Vec<Value> {
        let (s, r) = self
            .post("/v1/queries/advisor_firm.list", t, None, json!({ "payload": {} }))
            .await;
        assert_eq!(s, 200, "{r}");
        r.as_array().unwrap().clone()
    }
}

/// #17, #31: a Berater's Zugriff has the switches of a team member and never the Freigabe (also
/// when the stored switch says so); granting it carries one neutral line; the Beruf is shown as
/// self-declared on the Prüfvermerk. The Prüfvermerk is a voluntary Command, bound to the hash of
/// the Meldungsstand, recorded by the Berater's own API-Schlüssel too, never needed for the
/// Freigabe; a team member records none. The export of the whole Mandant names its reason.
#[tokio::test]
async fn a_berater_never_releases_and_records_a_pruefvermerk_bound_to_the_values() {
    let i = start().await;
    let (t, m) = i.gmbh("chef@example.com").await;
    i.monatlich(&t, &m).await;
    for (p, warum) in [
        (
            json!({ "email": "x@example.com", "kind": "berater", "beruf": "steuerberater", "permissions": { "release": true } }),
            "Freigabe",
        ),
        (json!({ "email": "x@example.com", "kind": "berater" }), "Beruf"),
    ] {
        let (s, r) = i.cmd(&t, &m, "access.invite", p).await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{warum}: {r}");
    }
    let (bt, e) = i
        .berater(
            &t,
            &m,
            "petra@example.com",
            json!({ "verwalten": true }),
            None,
            "steuerberater",
        )
        .await;
    assert_eq!(codes(&e), ["advisor_responsibility"]);
    let meiner = i.q(&bt, &m, "access.mine", json!({})).await;
    assert_eq!(
        (meiner["kind"].as_str(), meiner["freigabe_erlaubt"].as_bool()),
        (Some("berater"), Some(false))
    );
    let z = i.q(&t, &m, "team.list", json!({})).await["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["kind"] == "berater")
        .unwrap()
        .clone();
    assert_eq!(z["beruf"], "steuerberater");
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "access.set_permissions",
            json!({ "access_id": z["id"], "permissions": { "release": true } }),
        )
        .await;
    assert_eq!(s, 422);
    // R1: the ownership never goes to a Berater.
    let (s, r) = i
        .cmd(&t, &m, "ownership.transfer", json!({ "access_id": z["id"] }))
        .await;
    assert_eq!(
        (s, r["detail"].as_str()),
        (409, Some("Die Inhaberschaft geht nicht an einen Berater.")),
        "{r}"
    );
    // Guard (audit): a Berater's Zugriff cannot hold the Freigabe switch even in the data, so no
    // reader of the stored rights (Rücknahme of transmitted periods, notifications) sees one.
    let mut db = i.admin().await;
    let r = sqlx::query("update zugriff set rechte = '{\"verwalten\":true,\"release\":true}' where id = $1::uuid")
        .bind(z["id"].as_str().unwrap())
        .execute(&mut db)
        .await;
    assert!(r.is_err(), "a Berater's Zugriff stored the Freigabe");
    let l = i.q(&bt, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    let freigabe =
        json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true });
    let (s, r) = i.cmd(&bt, &m, "filing.release", freigabe.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    // The Prüfvermerk, by the person and by the Berater's own key.
    let pv = i
        .ok(
            &bt,
            &m,
            "pruefvermerk.record",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "vorsteuer", "comment": "Vorsteuer geprüft" }),
        )
        .await;
    assert_eq!(
        (
            pv["beruf"].as_str(),
            pv["beruf_selbst_angegeben"].as_bool(),
            pv["gilt_fuer_stand"].as_bool(),
            pv["name"].as_str()
        ),
        (Some("steuerberater"), Some(true), Some(true), Some("petra@example.com"))
    );
    let key = i
        .ok(
            &bt,
            &m,
            "api_key.create",
            json!({ "name": "Kanzlei-Agent", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let pk = i
        .ok(
            &key,
            &m,
            "pruefvermerk.record",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "ganz" }),
        )
        .await;
    assert_eq!(pk["actor"]["kind"], "api_schluessel");
    // The Beruf is changed later: recorded, an earlier Prüfvermerk keeps its Beruf.
    i.ok(&bt, &m, "access.update_profession", json!({ "beruf": "buchhalter" }))
        .await;
    let neu = i
        .ok(
            &bt,
            &m,
            "pruefvermerk.record",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "umsatz" }),
        )
        .await;
    let alle = i
        .q(&t, &m, "pruefvermerk.list", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert_eq!(neu["beruf"], "buchhalter");
    for p in alle.as_array().unwrap() {
        let erwartet = if p["id"] == neu["id"] {
            "buchhalter"
        } else {
            "steuerberater"
        };
        assert_eq!(p["beruf"], erwartet, "{alle}");
    }
    let v = i.q(&t, &m, "history.list", json!({})).await;
    assert!(
        v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["command"] == "access.update_profession"),
        "{v}"
    );
    // Accepting as Berater needs the confirmed Beruf.
    let e2 = i
        .ok(
            &t,
            &m,
            "access.invite",
            json!({ "email": "ohne@example.com", "kind": "berater", "beruf": "steuerberater" }),
        )
        .await;
    let tok = e2["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
    let (s, r) = i
        .anon(
            "commands",
            "invitation.register",
            json!({ "token": tok, "password": PASSWORT }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    // A team member records none.
    let (tm, _) = i.mitglied(&t, &m, "team@example.com", Value::Null).await;
    let (s, _) = i
        .cmd(
            &tm,
            &m,
            "pruefvermerk.record",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "ganz" }),
        )
        .await;
    assert_eq!(s, 403);
    // A changed value: the Prüfvermerk refers to an earlier state.
    let b = i.beleg_am(&t, &m, "M-1", "119.00", "2026-03-10").await;
    let mut erf = erfassung(&b, "M-1", "119.00");
    erf["belegdaten"]["belegdatum"] = json!("2026-03-10");
    erf["belegdaten"]["leistungsdatum"] = json!("2026-03-10");
    erf["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-12");
    i.ok(&t, &m, "buchung.record", erf).await;
    let alle = i
        .q(&t, &m, "pruefvermerk.list", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert_eq!(alle.as_array().unwrap().len(), 3);
    assert!(
        alle.as_array().unwrap().iter().all(|p| p["gilt_fuer_stand"] == false),
        "{alle}"
    );
    // Audit: a Prüfvermerk covers the values the Berater saw, never values changed since.
    let (s, r) = i
        .cmd(
            &bt,
            &m,
            "pruefvermerk.record",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "ganz" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    // Never a precondition: the Inhaber releases a Meldung without any Prüfvermerk.
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-02" })).await;
    i.ok(
        &t,
        &m,
        "filing.release",
        json!({ "meldung": "ustva-2026-02", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true }),
    )
    .await;
    // The export of the Mandant: without payroll for whoever lacks "Sieht Lohn".
    let r = i.ok(&bt, &m, "mandant.export", json!({})).await;
    assert_eq!(r["payroll_included"], false, "{r}");
    // It is not the export of today a deletion asks for.
    let r = i.ok(&t, &m, "mandant.delete", json!({ "password": PASSWORT })).await;
    assert!(r["warnings"].to_string().contains("no_export"), "{r}");
    i.ende().await;
}

/// #38 and tenant isolation: the Kanzlei view lists exactly the Mandanten where the person holds
/// an active Zugriff, with open Rückfragen, Voranmeldungen without a Prüfvermerk and the next
/// Frist each; the Berater's own API-Schlüssel reads it and no other Account query; a revoked
/// Zugriff drops its Mandant at once.
#[tokio::test]
async fn the_kanzlei_lists_only_mandanten_with_an_active_zugriff() {
    let i = start().await;
    let (ta, a) = i.gmbh("a@example.com").await;
    let (tb, b) = i.gmbh("b@example.com").await;
    let (_tc, c) = i.gmbh("c@example.com").await;
    i.monatlich(&ta, &a).await;
    let (bt, _) = i
        .berater(&ta, &a, "petra@example.com", Value::Null, None, "steuerberater")
        .await;
    // Accepted with another Beruf than the Inhaber's prefill: the confirmed one counts.
    i.berater(
        &tb,
        &b,
        "petra@example.com",
        json!({ "verwalten": false }),
        Some(&bt),
        "wirtschaftspruefer",
    )
    .await;
    // One open Rückfrage in A.
    let beleg = i.beleg(&ta, &a, "R-1", "50.00").await;
    let mut db = i.admin().await;
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am)
         values ($1::uuid, gen_random_uuid(), $2::uuid, 'test', '[]', 'offen', now())",
    )
    .bind(&a)
    .bind(beleg["case_id"].as_str().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    // And one payroll Rückfrage: counted only with "Sieht Lohn".
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am)
         values ($1::uuid, gen_random_uuid(), $2::uuid, 'lohn_zahl_arbeitnehmer', '[]', 'offen', now())",
    )
    .bind(&a)
    .bind(beleg["case_id"].as_str().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    // A service to a business in another member state in February: the list of A then carries
    // the Zusammenfassende Meldung of Q1 too, which takes no Prüfvermerk and must not zero the
    // counts (UI check).
    i.ok(
        &ta,
        &a,
        "master_data.set",
        json!({ "ust_idnr": format!("DE{}", "0".repeat(9)) }),
    )
    .await;
    i.ok(
        &ta,
        &a,
        "invoice_details.set",
        json!({ "sender": { "street": "Musterstraße 1", "postal_code": "12345", "city": "Musterstadt" } }),
    )
    .await;
    i.ok(
        &ta,
        &a,
        "invoice_details.set_sender_identity",
        json!({ "email": "rechnung@example.com" }),
    )
    .await;
    let kunde = i
        .ok(&ta, &a, "business_partner.create", json!({ "roles": ["kunde"], "name": "Kunde FR", "street": "Beispielweg 2", "postal_code": "54321",
            "city": "Beispielstadt", "customer_kind": "unternehmer", "email_invoice": "buchhaltung@example.com", "land": "FR", "sitz": "eu",
            "ust_idnr": "FR12345678901" })) // leakguard: allow (format pattern of the kb)
        .await;
    let e = i
        .ok(&ta, &a, "invoice.create_draft", json!({ "customer_id": kunde["business_partner_id"], "leistungsdatum": "2026-02-10",
            "line_items": [{ "name": "Leistung", "quantity": "1", "unit": "Stunde", "net_price": "100.00", "category": "erloes_eu_unternehmer" }] }))
        .await;
    i.ok(&ta, &a, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let zeilen = i.q(&ta, &a, "filing.list", json!({})).await;
    assert!(zeilen.to_string().contains("zm-2026-Q1"), "{zeilen}");
    let l = i.q(&bt, &a, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    i.ok(
        &bt,
        &a,
        "pruefvermerk.record",
        json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "ganz" }),
    )
    .await;
    let liste = i.kanzlei(&bt).await;
    let ids: Vec<&str> = liste.iter().map(|z| z["mandant_id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 2, "{liste:?}");
    assert!(ids.contains(&a.as_str()) && ids.contains(&b.as_str()) && !ids.contains(&c.as_str()));
    let za = liste.iter().find(|z| z["mandant_id"] == a).unwrap();
    // January and February of A ended without a Prüfvermerk; March has one.
    assert_eq!(
        (
            za["questions_open"].as_i64(),
            za["meldungen_ohne_pruefvermerk"].as_i64(),
            za["naechste_frist"]["meldung"].as_str()
        ),
        (Some(1), Some(2), Some("ustva-2026-01")),
        "{za}"
    );
    let zb = liste.iter().find(|z| z["mandant_id"] == b).unwrap();
    assert_eq!(
        (
            zb["meldungen_ohne_pruefvermerk"].as_i64(),
            &zb["naechste_frist"],
            zb["beruf"].as_str()
        ),
        (Some(0), &Value::Null, Some("wirtschaftspruefer"))
    );
    let za_id = i.q(&ta, &a, "team.list", json!({})).await["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["kind"] == "berater")
        .unwrap()["id"]
        .clone();
    i.ok(
        &ta,
        &a,
        "access.set_permissions",
        json!({ "access_id": za_id, "permissions": { "verwalten": true, "lohn": true } }),
    )
    .await;
    let liste = i.kanzlei(&bt).await;
    let za = liste.iter().find(|z| z["mandant_id"] == a).unwrap();
    assert_eq!(za["questions_open"].as_i64(), Some(2), "{za}");
    // The Berater's own key of A reads the row of A only (I-01), and nothing else of the Account.
    let key = i
        .ok(
            &bt,
            &a,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let mit_schluessel = i.kanzlei(&key).await;
    assert_eq!(mit_schluessel.len(), 1, "{mit_schluessel:?}");
    assert_eq!(mit_schluessel[0]["mandant_id"], a);
    // An agent on MCP finds it among its tools.
    let tools = i.q(&key, &a, "access.commands", json!({})).await;
    assert!(
        tools.as_array().unwrap().iter().any(|n| n == "advisor_firm.list"),
        "{tools}"
    );
    for (kind, name) in [("queries", "mandant.list"), ("commands", "mandant.create")] {
        let (s, r) = i
            .post(
                &format!("/v1/{kind}/{name}"),
                &key,
                None,
                json!({ "payload": { "display_name": "X", "mandantenart": "juristische_person", "rechtsform": "gmbh" } }),
            )
            .await;
        assert_eq!(s, 403, "{name}: {r}");
    }
    // B revokes: B is gone from the list at once.
    let zid = i.q(&tb, &b, "team.list", json!({})).await["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["kind"] == "berater")
        .unwrap()["id"]
        .clone();
    i.ok(&tb, &b, "access.revoke", json!({ "access_id": zid })).await;
    let liste = i.kanzlei(&bt).await;
    assert_eq!(liste.len(), 1);
    assert_eq!(liste[0]["mandant_id"], a);
    i.ende().await;
}

/// #62: the client label is the Inhaber's alone (not a team member with Verwalten, not the
/// Inhaber's own key) and is returned by mandant.list; mandant.overview lists every Mandant of the
/// Account, held or reached through a Zugriff, and searches and filters by name and Kunde. A
/// Mandant of a Zugriff shows the Account it belongs to as its Kunde.
#[tokio::test]
async fn the_client_label_is_the_inhabers_and_the_overview_finds_it() {
    let i = start().await;
    let (t, a) = i.gmbh("chef@example.com").await;
    let (s, b) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "payload": { "display_name": "Beispiel Bau GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" } }),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    let b = b["mandant_id"].as_str().unwrap().to_string();
    let (tm, _) = i
        .mitglied(&t, &a, "team@example.com", json!({ "verwalten": true }))
        .await;
    let key = i
        .ok(
            &t,
            &a,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["administration"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    for wer in [&tm, &key] {
        let (s, r) = i
            .cmd(wer, &a, "mandant.set_client", json!({ "client": "Familie Muster" }))
            .await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    }
    let r = i
        .ok(&t, &a, "mandant.set_client", json!({ "client": " Familie Muster " }))
        .await;
    assert_eq!(r["client"], "Familie Muster");
    let liste = |t: String, name: &'static str, p: Value| {
        let i = &i;
        async move {
            let (s, r) = i
                .post(&format!("/v1/queries/{name}"), &t, None, json!({ "payload": p }))
                .await;
            assert_eq!(s, 200, "{r}");
            r["rows"].as_array().unwrap().clone()
        }
    };
    let rows = liste(t.clone(), "mandant.list", json!({})).await;
    let zeile = |id: &str| rows.iter().find(|z| z["mandant_id"] == id).unwrap().clone();
    assert_eq!(
        (&zeile(&a)["client"], &zeile(&a)["access"], &zeile(&b)["client"]),
        (&json!("Familie Muster"), &json!("inhaber"), &Value::Null)
    );
    let bau = liste(t.clone(), "mandant.overview", json!({ "text": "bau" })).await;
    assert_eq!(bau.len(), 1, "{bau:?}");
    assert_eq!(
        (
            &bau[0]["mandant_id"],
            &bau[0]["kind"],
            &bau[0]["manages"],
            &bau[0]["household"]
        ),
        (&json!(b), &json!("inhaber"), &json!(true), &json!(false))
    );
    let kunde = liste(
        t.clone(),
        "mandant.overview",
        json!({ "filter": { "client": ["Familie Muster"] } }),
    )
    .await;
    assert_eq!(kunde.len(), 1, "{kunde:?}");
    assert_eq!(kunde[0]["mandant_id"], a);
    // The team member: the Inhaber's Account is the Kunde, the label stays the Inhaber's.
    let als_team = liste(tm.clone(), "mandant.overview", json!({})).await;
    assert_eq!(als_team.len(), 1, "{als_team:?}");
    assert_eq!(
        (&als_team[0]["kind"], &als_team[0]["client"]),
        (&json!("teammitglied"), &json!("chef@example.com"))
    );
    i.ende().await;
}

/// #62, tenant isolation: a Berater gives up a Zugriff (access.leave, the person only, never the
/// Inhaber or a program); the Mandant leaves the Berater's lists, the Berater can no longer open it,
/// their API-Schlüssel of it stops working, and the Inhaber is notified.
#[tokio::test]
async fn a_berater_who_gives_up_a_zugriff_can_no_longer_open_the_mandant() {
    let i = start().await;
    let (ta, a) = i.gmbh("a@example.com").await;
    let (bt, _) = i
        .berater(&ta, &a, "petra@example.com", Value::Null, None, "steuerberater")
        .await;
    let key = i
        .ok(
            &bt,
            &a,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let uebersicht = || async {
        let (s, r) = i
            .post("/v1/queries/mandant.overview", &bt, None, json!({ "payload": {} }))
            .await;
        assert_eq!(s, 200, "{r}");
        r["rows"].as_array().unwrap().clone()
    };
    let vorher = uebersicht().await;
    assert_eq!(
        (vorher.len(), &vorher[0]["kind"], &vorher[0]["client"]),
        (1, &json!("berater"), &json!("a@example.com")),
        "{vorher:?}"
    );
    for wer in [&ta, &key] {
        let (s, r) = i.cmd(wer, &a, "access.leave", json!({})).await;
        assert_eq!(s, 403, "{r}");
    }
    let r = i.ok(&bt, &a, "access.leave", json!({})).await;
    assert_eq!(
        (&r["state"], &r["schluessel_widerrufen"]),
        (&json!("widerrufen"), &json!(1)),
        "{r}"
    );
    assert_eq!(uebersicht().await.len(), 0);
    let (s, r) = i
        .post("/v1/queries/mandant.list", &bt, None, json!({ "payload": {} }))
        .await;
    assert_eq!((s, r["total"].as_u64()), (200, Some(0)), "{r}");
    for wer in [&bt, &key] {
        let (s, r) = i
            .post("/v1/queries/mandant.get", wer, Some(&a), json!({ "payload": {} }))
            .await;
        assert!([401, 403, 404].contains(&s), "{s} {r}");
    }
    i.zustellen().await;
    let n = i
        .q(
            &ta,
            &a,
            "notification.list",
            json!({ "filter": { "occasion": ["access.left"] } }),
        )
        .await;
    assert_eq!(n["total"], 1, "{n}");
    i.ende().await;
}

/// The ceiling of persons counts the Inhaber and open invitations; the 10th person is
/// invited, the 11th refused with the next step; withdrawing an invitation frees a place;
/// lowering the ceiling removes no one.
#[tokio::test]
async fn the_ceiling_of_persons_counts_the_inhaber_and_open_invitations() {
    let mut i = start().await;
    let (t, m) = i.gmbh("chef@example.com").await;
    i.mitglied(&t, &m, "eins@example.com", Value::Null).await;
    let mut db = i.admin().await;
    let inhaber: Uuid = sqlx::query_scalar("select inhaber_account_id from mandant where mandant_id = $1::uuid")
        .bind(&m)
        .fetch_one(&mut db)
        .await
        .unwrap();
    let chef = Actor::Human {
        account_id: decuma_core::AccountId(inhaber),
    };
    // The ceiling is configuration (DECUMA_TEAM_MAX); here the service of the instance.
    fn grenze(i: &mut I, n: i64, gehostet: bool) {
        let mut e = decuma_mandant::Einstellungen::default();
        e.personen_max = Some(n);
        e.gehostet = gehostet;
        i.app.exec.services = Arc::new((*i.app.exec.services).clone().with(e));
    }
    grenze(&mut i, 10, false);
    let einladen = |n: &str| json!({ "email": format!("{n}@example.com") });
    // Inhaber, one member and eight open invitations: the 10th person is invited.
    let mut offen = vec![];
    for n in 3..=10 {
        let r = i
            .exec_als(chef.clone(), &m, "access.invite", einladen(&format!("p{n}")))
            .await
            .unwrap();
        offen.push(r["invitation_id"].clone());
    }
    let e = i
        .exec_als(chef.clone(), &m, "access.invite", einladen("p11"))
        .await
        .unwrap_err();
    assert_eq!(e.code, decuma_commands::Code::Conflict);
    assert_eq!(
        e.next_step_de.as_deref(),
        Some(
            "Entziehe zuerst einen Zugriff oder ziehe eine Einladung zurück, oder frag den Betreiber dieser Installation nach mehr."
        )
    );
    // The open invitations count: withdrawing one frees its place.
    i.exec_als(
        chef.clone(),
        &m,
        "invitation.withdraw",
        json!({ "invitation_id": offen[0] }),
    )
    .await
    .unwrap();
    i.exec_als(chef.clone(), &m, "access.invite", einladen("p11"))
        .await
        .unwrap();
    // Lowered (hosted edition): everyone stays, no one more is invited, the refusal says "schreib uns".
    grenze(&mut i, 3, true);
    assert_eq!(i.q(&t, &m, "team.list", json!({})).await["total"], 10);
    let e = i
        .exec_als(chef.clone(), &m, "access.invite", einladen("p12"))
        .await
        .unwrap_err();
    assert!(
        e.next_step_de.as_deref().unwrap().ends_with("oder schreib uns."),
        "{e:?}"
    );
    // Audit: sending an expired invitation again opens it, so it meets the ceiling like a new one.
    sqlx::query("update einladung set laeuft_ab_am = '2000-01-01T00:00:00Z' where id = $1::uuid")
        .bind(offen[1].as_str().unwrap())
        .execute(&mut db)
        .await
        .unwrap();
    let e = i
        .exec_als(chef, &m, "invitation.send_again", json!({ "invitation_id": offen[1] }))
        .await
        .unwrap_err();
    assert_eq!(e.code, decuma_commands::Code::Conflict, "{e:?}");
    i.ende().await;
}

/// R1 "Inhaberschaft übertragen" (architecture section 12): only to a team member whose
/// Zugriff is accepted, only by the Inhaber, only with the second factor, at once; the former
/// Inhaber stays with Verwalten and gives no Freigabe afterwards.
#[tokio::test]
async fn ownership_goes_to_an_accepted_team_member_only_and_the_former_inhaber_keeps_verwalten() {
    let i = start().await;
    let (t, m) = i.gmbh("alt@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let (neu, z) = i.mitglied(&t, &m, "neu@example.com", Value::Null).await;
    let (andere, z2) = i.mitglied(&t, &m, "andere@example.com", Value::Null).await;
    i.faktor("andere@example.com", &andere).await;
    let offen = i
        .ok(&t, &m, "access.invite", json!({ "email": "offen@example.com" }))
        .await;
    // A pending invitation is no team member: refused.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "ownership.transfer",
            json!({ "access_id": offen["invitation_id"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    // Anyone but the Inhaber: refused, also a team member with Verwalten and the second factor.
    let (s, r) = i
        .cmd(&andere, &m, "ownership.transfer", json!({ "access_id": z }))
        .await;
    assert_eq!(s, 403, "{r}");
    // A revoked Zugriff is no team member either.
    i.ok(&t, &m, "access.revoke", json!({ "access_id": z2 })).await;
    let (s, r) = i.cmd(&t, &m, "ownership.transfer", json!({ "access_id": z2 })).await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    // Transferred at once; the new Inhaber is the team list's Inhaber.
    let alt_id = i.ok(&t, &m, "ownership.transfer", json!({ "access_id": z })).await["access_id"].clone();
    let team = i.q(&neu, &m, "team.list", json!({})).await;
    let zeilen = team["rows"].as_array().unwrap();
    assert_eq!(zeilen[0]["kind"], "inhaber");
    assert_eq!(zeilen[0]["email"], "neu@example.com");
    let alt = zeilen.iter().find(|x| x["email"] == "alt@example.com").unwrap();
    assert_eq!(alt["id"], alt_id);
    assert_eq!(
        (
            alt["permissions"]["verwalten"].as_bool(),
            alt["permissions"]["release"].as_bool()
        ),
        (Some(true), Some(false))
    );
    assert!(
        !zeilen
            .iter()
            .any(|x| x["email"] == "neu@example.com" && x["kind"] == "teammitglied")
    );
    // The former Inhaber: Verwalten works, the Freigabe does not, the transfer neither.
    i.ok(&t, &m, "master_data.set", json!({ "display_name": "Muster Zwei GmbH" }))
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "filing.release",
            json!({ "meldung": "ustva-2026-03", "hash": "00", "werte": {}, "checked": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let (s, _) = i
        .cmd(&t, &m, "ownership.transfer", json!({ "access_id": alt_id }))
        .await;
    assert_eq!(s, 403);
    i.ende().await;
}

/// R1: the transfer is a critical action; an Inhaber without a second factor is refused.
#[tokio::test]
async fn ownership_transfer_needs_the_second_factor() {
    let i = start().await;
    assert_eq!(
        i.anon(
            "commands",
            "account.register",
            json!({ "email": "ohne@example.com", "password": PASSWORT })
        )
        .await
        .0,
        200
    );
    let link = i.post_an("ohne@example.com").last().unwrap().link.clone().unwrap();
    let token = link.split("token=").nth(1).unwrap();
    i.anon("commands", "account.confirm_email", json!({ "token": token }))
        .await;
    let t = i.anmelden("ohne@example.com").await;
    let (s, r) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "payload": { "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let (_, z) = i.mitglied(&t, &m, "neu@example.com", Value::Null).await;
    // The invitation itself needed the step-up (ADR 0036); the Account is without the factor again.
    sqlx::query("update account set totp_aktiv = false where email = 'ohne@example.com'")
        .execute(&mut i.admin().await)
        .await
        .unwrap();
    let (s, r) = i.cmd(&t, &m, "ownership.transfer", json!({ "access_id": z })).await;
    assert_eq!(r["code"].as_str(), Some("second_factor_required"), "{s} {r}");
    let team = i.q(&t, &m, "team.list", json!({})).await;
    assert_eq!(team["rows"][0]["email"], "ohne@example.com", "nothing changed");
    i.ende().await;
}

/// API-Schlüssel of team members: a person with Verwalten sees and revokes only their own, the
/// Inhaber every key; a key ends with its creator's Zugriff and never writes beyond the creator's
/// current rights (read-only stops it at once).
#[tokio::test]
async fn a_member_manages_only_own_keys_and_a_key_ends_with_its_creator() {
    let i = start().await;
    let (t, m) = i.gmbh("chef@example.com").await;
    // The second factor comes first, with Verwalten (a) and without it (d).
    let (td, _) = i.mitglied(&t, &m, "d@example.com", json!({ "verwalten": false })).await;
    let mut keys = vec![];
    for n in ["a", "b", "c"] {
        let email = format!("{n}@example.com");
        let (tok, zugriff) = i.mitglied(&t, &m, &email, Value::Null).await;
        if n == "a" {
            for tk in [&tok, &td] {
                let (s, r) = i
                    .cmd(tk, &m, "api_key.create", json!({ "name": "x", "approval_classes": [] }))
                    .await;
                assert_eq!(r["code"], "second_factor_required", "{s} {r}");
            }
        }
        i.faktor(&email, &tok).await;
        let k = i
            .ok(
                &tok,
                &m,
                "api_key.create",
                json!({ "name": n, "approval_classes": ["ledger_write"] }),
            )
            .await;
        keys.push((tok, zugriff, k["id"].clone(), k["token"].as_str().unwrap().to_string()));
    }
    let ablegen = json!({ "media_type": "application/pdf", "content": base64::engine::general_purpose::STANDARD.encode(pdf("K")) });
    let (ta, _, ka_id, ka) = &keys[0];
    let (_, zb, kb_id, kb) = &keys[1];
    let (_, zc, _, kc) = &keys[2];
    assert_eq!(i.cmd(ka, &m, "file.store", ablegen.clone()).await.0, 200);
    // A member lists and revokes only their own key.
    let l = i.q(ta, &m, "api_key.list", json!({})).await;
    let ids: Vec<&Value> = l["rows"].as_array().unwrap().iter().map(|z| &z["id"]).collect();
    assert_eq!(ids, [ka_id], "{l}");
    let (s, _) = i.cmd(ta, &m, "api_key.revoke", json!({ "id": kb_id })).await;
    assert_eq!(s, 404);
    // The Inhaber sees and revokes every key.
    assert_eq!(i.q(&t, &m, "api_key.list", json!({})).await["total"], 3);
    i.ok(&t, &m, "api_key.revoke", json!({ "id": ka_id })).await;
    assert_ne!(i.cmd(ka, &m, "file.store", ablegen.clone()).await.0, 200);
    // Read-only: the creator's key writes nothing from the next request.
    assert_eq!(i.cmd(kb, &m, "file.store", ablegen.clone()).await.0, 200);
    i.ok(
        &t,
        &m,
        "access.set_read_only",
        json!({ "access_id": zb, "nur_lesen": true }),
    )
    .await;
    assert_eq!(i.cmd(kb, &m, "file.store", ablegen.clone()).await.0, 403);
    // Revoked: the key is refused.
    i.ok(&t, &m, "access.revoke", json!({ "access_id": zc })).await;
    let (s, r) = i.cmd(kc, &m, "file.store", ablegen).await;
    assert_eq!(s, 401, "{r}");
    i.ende().await;
}

/// `event.poll` (https://decuma.de/en/docs/developers/sdks, "Polling instead of webhooks"): the Events of the own Mandant
/// after a cursor, oldest first, with the body a webhook receives; paging reads each Event once,
/// a type filter moves the cursor past the other types, another Mandant's Events never show.
#[tokio::test]
async fn slow_ereignis_holen_pages_the_webhook_bodies_of_the_own_mandant_by_cursor() {
    let i = start().await;
    let (t, m) = i.gmbh("holen@example.com").await;
    let (t2, m2) = i.gmbh("fremd@example.com").await;
    for nr in ["", "12345"] {
        i.ok(&t, &m, "master_data.set", json!({ "steuernummer": nr })).await;
    }
    i.ok(&t2, &m2, "master_data.set", json!({ "steuernummer": "" })).await;
    // The oracle: the outbox rows of the Mandant with a type a webhook can subscribe to.
    let typen: Vec<String> = decuma_arbeit::ereignisse::TYPEN
        .iter()
        .map(|t| t.typ.to_string())
        .collect();
    let erwartet: Vec<Value> = sqlx::query_as::<_, (Uuid, String, Value)>(
        "select id, type, payload from event where mandant_id = $1 and type = any($2) order by seq",
    )
    .bind(m.parse::<Uuid>().unwrap())
    .bind(&typen)
    .fetch_all(&mut i.admin().await)
    .await
    .unwrap()
    .into_iter()
    .map(|(id, typ, daten)| json!({ "id": id, "type": typ, "data": daten }))
    .collect();
    assert!(erwartet.len() >= 2, "{erwartet:?}");
    let ohne_at = |e: &Value| json!({ "id": e["id"], "type": e["type"], "data": e["data"] });

    let (mut cursor, mut gelesen) = (0, vec![]);
    loop {
        let a = i.q(&t, &m, "event.poll", json!({ "nach": cursor, "count": 1 })).await;
        gelesen.extend(a["events"].as_array().unwrap().iter().map(ohne_at));
        cursor = a["cursor"].as_i64().unwrap();
        if a["more"] == false {
            break;
        }
    }
    assert_eq!(gelesen, erwartet);
    let alle = i.q(&t, &m, "event.poll", json!({ "count": 500 })).await;
    assert_eq!(alle["cursor"], cursor);
    assert!(alle["events"][0]["at"].is_string(), "{alle}");
    let leer = i.q(&t, &m, "event.poll", json!({ "nach": cursor })).await;
    assert_eq!(
        (leer["events"].as_array().unwrap().len(), &leer["cursor"]),
        (0, &json!(cursor))
    );

    let nur = i.q(&t, &m, "event.poll", json!({ "types": ["webhook.paused"] })).await;
    assert_eq!(nur["events"].as_array().unwrap().len(), 0, "{nur}");
    assert_eq!(
        nur["cursor"], cursor,
        "the filter moves the cursor past the other types"
    );

    let fremd = i.q(&t2, &m2, "event.poll", json!({})).await;
    let fremde_ids: Vec<&Value> = fremd["events"].as_array().unwrap().iter().map(|e| &e["id"]).collect();
    assert!(!fremde_ids.is_empty() && erwartet.iter().all(|e| !fremde_ids.contains(&&e["id"])));

    let (s, r) = i
        .post(
            "/v1/queries/event.poll",
            &t,
            Some(&m),
            json!({ "payload": { "types": ["gibt.es_nicht"] } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ende().await;
}

/// Review of ADR 0047 ("tool lists show only what the credential can run"): a team member's key
/// acts within the member's rights as they are now (Richtlinie::decide), so access.commands (and
/// with it MCP tools/list and access.tools) must not offer it a Command those rights refuse.
#[tokio::test]
async fn a_team_members_key_lists_only_commands_its_creator_may_still_run() {
    let i = start().await;
    let (t, m) = i.gmbh("chefin@example.com").await;
    let (tm, z) = i
        .mitglied(&t, &m, "skript@example.com", json!({ "verwalten": true }))
        .await;
    i.faktor("skript@example.com", &tm).await;
    let key = i
        .ok(
            &tm,
            &m,
            "api_key.create",
            json!({ "name": "Skript", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = key["token"].as_str().unwrap().to_string();
    let befehle = async || {
        let l = i.q(&key, &m, "access.commands", json!({})).await;
        l.as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_str().unwrap().to_string())
            .filter(|n| {
                i.app
                    .exec
                    .registry
                    .get(n)
                    .is_some_and(|e| e.kind == decuma_commands::Kind::Command)
            })
            .collect::<Vec<String>>()
    };
    // Verwalten taken away: administration is refused to the key, so it is none of its tools.
    i.ok(
        &t,
        &m,
        "access.set_permissions",
        json!({ "access_id": z, "permissions": { "verwalten": false } }),
    )
    .await;
    let (s, r) = i.cmd(&key, &m, "master_data.set", json!({ "display_name": "X" })).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let b = befehle().await;
    assert!(!b.contains(&"master_data.set".to_string()), "{b:?}");
    // Nur lesen: the key runs no Command at all, so it lists none.
    i.ok(
        &t,
        &m,
        "access.set_read_only",
        json!({ "access_id": z, "nur_lesen": true }),
    )
    .await;
    let ablegen = json!({ "media_type": "application/pdf", "content": base64::engine::general_purpose::STANDARD.encode(pdf("R")) });
    assert_eq!(i.cmd(&key, &m, "file.store", ablegen).await.0, 403);
    let b = befehle().await;
    assert!(b.is_empty(), "{b:?}");
    i.ende().await;
}

/// The same for a person: access.commands (and MCP tools/list) names for a team member only what
/// its rights let it run; without Verwalten neither `bank_connection.start` nor `master_data.set`.
#[tokio::test]
async fn a_team_member_lists_only_commands_its_rights_allow() {
    let i = start().await;
    let (t, m) = i.gmbh("chefin@example.com").await;
    let (ohne, _) = i
        .mitglied(&t, &m, "ohne@example.com", json!({ "verwalten": false }))
        .await;
    let (mit, _) = i
        .mitglied(&t, &m, "mit@example.com", json!({ "verwalten": true }))
        .await;
    let names = async |tm: &str| -> [bool; 2] {
        let l: Vec<String> = serde_json::from_value(i.q(tm, &m, "access.commands", json!({})).await).unwrap();
        ["bank_connection.start", "master_data.set"].map(|n| l.iter().any(|x| x == n))
    };
    assert_eq!(names(&ohne).await, [false, false]);
    assert_eq!(names(&mit).await, [true, true]);
    let (s, r) = i
        .cmd(&ohne, &m, "master_data.set", json!({ "display_name": "X" }))
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    i.ende().await;
}

/// Drift guard: for every Command, the open policy lists it to a team member (with and without
/// Verwalten) exactly when the call is not refused whatever its payload: the executor's fixed marks
/// (run by, "human Inhaber only") and `decide` on an empty payload. A refusal that depends on the
/// payload (a payroll id named in it) stays visible.
#[tokio::test]
async fn the_policy_lists_a_command_exactly_when_it_allows_it() {
    let i = start().await;
    let (t, m) = i.gmbh("drift@example.com").await;
    let target = Target::Mandant(MandantId(m.parse().unwrap()));
    let policy = i.app.exec.policy.clone();
    let befehle: Vec<&decuma_commands::Entry> = i
        .app
        .exec
        .registry
        .iter()
        .filter(|e| e.kind == decuma_commands::Kind::Command && e.scope == decuma_commands::Scope::Mandant)
        .collect();
    let mut db = i.admin().await;
    for (email, verwalten) in [("ohne@example.com", false), ("mit@example.com", true)] {
        let (_, z) = i.mitglied(&t, &m, email, json!({ "verwalten": verwalten })).await;
        let account: Uuid = sqlx::query_scalar("select mitglied from zugriff where id = $1::uuid")
            .bind(&z)
            .fetch_one(&mut db)
            .await
            .unwrap();
        let actor = Actor::Human {
            account_id: decuma_core::AccountId(account),
        };
        let access = policy.admit(&mut db, &actor, target).await.unwrap();
        let gelistet = policy.visible(&mut db, &actor, target, befehle.clone()).await;
        let mut abweichend = vec![];
        for e in &befehle {
            let erlaubt = e.run_by.admits(&actor)
                && (!e.human_inhaber_only || access.human_inhaber_only_passes(&actor, e))
                && policy
                    .decide(&mut db, &actor, target, e, &json!({}), None)
                    .await
                    .is_ok();
            if erlaubt != gelistet.contains(&e.name) {
                abweichend.push((e.name, erlaubt));
            }
        }
        assert!(
            abweichend.is_empty(),
            "verwalten {verwalten}: (Command, allowed) {abweichend:?}"
        );
    }
    i.ende().await;
}

/// command.basis (od-ext 1): a proposal an active Regel would issue itself names that Regel; the
/// capture a person booked earlier with the same Aussteller, Kategorie and Steuersatz is its
/// precedent; another Kategorie has neither. Without "Sieht Lohn" a precedent that is a payroll
/// row is left out, and a proposal naming one is refused as not found.
#[tokio::test]
async fn slow_the_basis_of_a_proposal_names_the_regel_and_the_precedent_within_the_callers_rights() {
    let i = start().await;
    let (t, m) = i.gmbh("basis@example.com").await;
    let regel = kontierungsregel(&i, &t, &m).await;
    let mut db = i.admin().await;
    let (seq, frueher, gebucht): (i64, Value, Value) =
        sqlx::query_as("select seq, payload, result from command_log where command = 'buchung.record'")
            .fetch_one(&mut db)
            .await
            .unwrap();
    // (Inviting delivers the outbox.)
    let (ohne, _) = i.mitglied(&t, &m, "basis-ohne@example.com", Value::Null).await;
    // (Reading it delivers the outbox too.)
    let fremd = i.beleg_gelesen(&t, &m, "F-1", buerobedarf("F-1")).await;
    // Not delivered further: the Regel has not booked it yet.
    let b = i.beleg(&t, &m, "K-1", "121.00").await;
    let basis = |tk: String, p: Value| {
        let m = m.clone();
        let i = &i;
        async move {
            i.post(
                "/v1/queries/command.basis",
                &tk,
                Some(&m),
                json!({ "payload": { "command": "buchung.record", "payload": p } }),
            )
            .await
        }
    };
    let (_, v) = basis(t.clone(), erfassung(&b, "K-1", "121.00")).await;
    assert_eq!(
        (&v["rule"]["rule_id"], &v["precedent"]["seq"]),
        (&json!(regel), &json!(seq)),
        "{v}"
    );
    assert_eq!(v["precedent"]["buchung_id"], gebucht["buchung_id"]);
    // The Regel fires on the stored Beleg's values, not on the proposal's: another supplier's case
    // named with this supplier's issuer, and another amount within the band, have no Regel.
    let (_, v) = basis(t.clone(), erfassung(&fremd, "F-1", "121.00")).await;
    assert!(v["rule"].is_null(), "{v}");
    let (_, v) = basis(t.clone(), erfassung(&b, "K-1", "130.00")).await;
    assert!(v["rule"].is_null(), "{v}");
    let mut anders = erfassung(&b, "K-1", "121.00");
    anders["belegdaten"]["rows"][0]["category"] = json!("buerobedarf");
    let (_, v) = basis(t.clone(), anders).await;
    assert!(v["rule"].is_null() && v["precedent"].is_null(), "{v}");
    // The precedent becomes a payroll row.
    sqlx::query(
        "insert into lohnlauf (mandant_id, id, betrieb_id, monat, lohnzahlung, eingaben, ergebnis, beleg_id, buchungen, angelegt_am)
         select $1, gen_random_uuid(), (select id from betrieb where mandant_id = $1 limit 1), '2026-03-01', '2026-03-31', '{}', '{}', $2, array[$3], now()",
    )
    .bind(m.parse::<Uuid>().unwrap())
    .bind(frueher["beleg_id"].as_str().unwrap().parse::<Uuid>().unwrap())
    .bind(gebucht["buchung_id"].as_str().unwrap().parse::<Uuid>().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    let (s, v) = basis(ohne.clone(), erfassung(&b, "K-1", "121.00")).await;
    assert_eq!((s, &v["rule"]["rule_id"]), (200, &json!(regel)), "{v}");
    assert!(v["precedent"].is_null(), "{v}");
    assert_eq!(
        basis(t.clone(), erfassung(&b, "K-1", "121.00")).await.1["precedent"]["seq"],
        seq
    );
    let (s, v) = basis(ohne.clone(), frueher).await;
    assert_eq!((s, v["code"].as_str()), (404, Some("not_found")), "{v}");
    // The basis of a Command the caller may not run (a payroll Command without "Sieht Lohn") is
    // refused as running it is.
    let (s, v) = i
        .post(
            "/v1/queries/command.basis",
            &ohne,
            Some(&m),
            json!({ "payload": { "command": "payroll_run.correct", "payload": {} } }),
        )
        .await;
    assert_eq!((s, v["code"].as_str()), (403, Some("not_allowed")), "{v}");
    // What the Regel booked is no basis again (R1); the person's precedent stays.
    i.zustellen().await;
    let (_, v) = basis(t.clone(), erfassung(&b, "K-1", "121.00")).await;
    assert!(v["rule"].is_null(), "{v}");
    assert_eq!(v["precedent"]["seq"], seq, "{v}");
    i.ende().await;
}

/// A Regel is a basis for what it would do now: not where its condition fails for the stored Beleg,
/// not for a Beleg of an unverified sender, and not for what it (or anyone) did already, also after
/// a Storno (review revpol R1).
#[tokio::test]
async fn slow_a_regel_is_no_basis_for_what_it_would_not_do_or_was_done_already() {
    let i = start().await;
    let (t, m) = i.gmbh("basis-einmal@example.com").await;
    kontierungsregel(&i, &t, &m).await;
    let rule = async |p: Value| {
        let v = i
            .q(
                &t,
                &m,
                "command.basis",
                json!({ "command": "buchung.record", "payload": p }),
            )
            .await;
        v["rule"]["rule_id"].is_string()
    };
    let klein = i.beleg(&t, &m, "E-1", "10.00").await;
    assert!(!rule(erfassung(&klein, "E-1", "10.00")).await, "below the Regel's band");
    let b = i.beleg(&t, &m, "E-2", "121.00").await;
    let p = erfassung(&b, "E-2", "121.00");
    assert!(rule(p.clone()).await);
    let mut db = i.admin().await;
    sqlx::query(
        "insert into email_nachricht (mandant_id, id, message_id, von, empfangen_am, ergebnis, einlieferung_id)
         select mandant_id, gen_random_uuid(), 'm-1', 'x@example.com', now(), 'angenommen', einlieferung_id from beleg where id = $1",
    )
    .bind(b["beleg_id"].as_str().unwrap().parse::<Uuid>().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    assert!(!rule(p.clone()).await, "an unverified sender");
    sqlx::query("update email_nachricht set absender_geprueft = true")
        .execute(&mut db)
        .await
        .unwrap();
    assert!(rule(p.clone()).await);
    i.zustellen().await;
    assert!(!rule(p.clone()).await, "the Regel booked it");
    let buchung: Uuid = sqlx::query_scalar("select id from buchung where vorgang_id = $1")
        .bind(b["case_id"].as_str().unwrap().parse::<Uuid>().unwrap())
        .fetch_one(&mut db)
        .await
        .unwrap();
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": buchung })).await;
    assert!(!rule(p).await, "a person reversed it");
    i.ende().await;
}

/// The rows a person of the Mandant wrote are its own, told from the shipped default
/// (`approval_policy.table`, `own`): a cell set to "fragt nach" is the Mandant's own though it says
/// what the default says, so a caller can tell a narrowing the Inhaber chose from the default. The
/// policy sent back as read (`approval_policy.set`) leaves the default the default.
#[tokio::test]
async fn slow_a_cell_the_mandant_set_is_its_own_and_the_default_is_not() {
    let i = start().await;
    let (t, m) = i.gmbh("eigene-zelle@example.com").await;
    let own = |tab: &Value, class: &str| {
        let rows = tab["rows"].as_array().unwrap();
        let row = rows.iter().find(|z| z["approval_class"] == class).unwrap();
        row["cells"]["agent"]["own"].as_bool().unwrap()
    };
    let tab = i.q(&t, &m, "approval_policy.table", json!({})).await;
    assert!(!own(&tab, "ledger_write"), "the default: {tab}");
    let cell = json!({ "approval_class": "ledger_write", "column": "agent", "entscheidung": "fragt_nach" });
    let tab = i.ok(&t, &m, "approval_policy.set_cell", cell).await;
    assert_eq!((own(&tab, "ledger_write"), own(&tab, "money")), (true, false), "{tab}");
    let rules = i.q(&t, &m, "approval_policy.get", json!({})).await;
    i.ok(&t, &m, "approval_policy.set", json!({ "rules": rules })).await;
    let tab = i.q(&t, &m, "approval_policy.table", json!({})).await;
    assert_eq!((own(&tab, "ledger_write"), own(&tab, "money")), (true, false), "{tab}");
    i.ende().await;
}

/// The mark for the rows written before it (the backfill of migration freigaberichtlinie_own): an
/// Agent cell a person set to "fragt nach", and every Agent cell of a policy a person replaced, are
/// the Mandant's own though they say what the default says; a cell nobody set is not (review rev376
/// finding 3).
#[tokio::test]
async fn slow_the_backfill_marks_an_agent_cell_a_person_set_before_the_mark() {
    let i = start().await;
    let (ta, a) = i.gmbh("vorher-zelle@example.com").await;
    let cell = json!({ "approval_class": "ledger_write", "column": "agent", "entscheidung": "fragt_nach" });
    i.ok(&ta, &a, "approval_policy.set_cell", cell).await;
    let (tb, b) = i.gmbh("vorher-ganz@example.com").await;
    let rules = i.q(&tb, &b, "approval_policy.get", json!({})).await;
    i.ok(&tb, &b, "approval_policy.set", json!({ "rules": rules })).await;
    // Before the migration no row carried the mark; its backfill runs on these rows.
    let mut db = i.admin().await;
    sqlx::query("update freigaberichtlinie set own = false")
        .execute(&mut db)
        .await
        .unwrap();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../decuma-store/migrations");
    let file = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with("_freigaberichtlinie_own.sql"))
        .unwrap();
    let sql = std::fs::read_to_string(file).unwrap();
    let backfill = sql.split_once("default false;").unwrap().1.to_string();
    // As the migration runs: the owner, no superuser, under forced row-level security.
    let mut owner = sqlx::PgConnection::connect_with(&i.db.owner).await.unwrap();
    let bypasses: bool =
        sqlx::query_scalar("select rolsuper or rolbypassrls from pg_roles where rolname = current_user")
            .fetch_one(&mut owner)
            .await
            .unwrap();
    assert!(!bypasses, "the owner role must not bypass row-level security");
    sqlx::raw_sql(sqlx::AssertSqlSafe(backfill))
        .execute(&mut owner)
        .await
        .unwrap();
    let own = async |t: &str, m: &str, class: &str| {
        let tab = i.q(t, m, "approval_policy.table", json!({})).await;
        let rows = tab["rows"].as_array().unwrap();
        let row = rows.iter().find(|z| z["approval_class"] == class).unwrap();
        row["cells"]["agent"]["own"].as_bool().unwrap()
    };
    assert_eq!(
        (own(&ta, &a, "ledger_write").await, own(&ta, &a, "money").await),
        (true, false)
    );
    assert_eq!(
        (own(&tb, &b, "ledger_write").await, own(&tb, &b, "money").await),
        (true, true)
    );
    i.ende().await;
}

// ---------- batch (ADR 0056) ----------

/// A batch never turns "ask" into "allow" and gives no right its sender lacks: an Agent whose
/// Buchungen ask gets needs_human per item and books nothing, and owes a rationale per item; a key
/// that only reads and a member who only reads run nothing; a Regel sends no batch; only a person
/// confirms. The sender's retry with the same key runs nothing twice.
#[tokio::test]
async fn a_batch_runs_each_item_with_the_senders_own_rights() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("sammel-rechte@example.com").await;
    let mut p = vec![];
    for n in ["B-1", "B-2"] {
        i.entscheidung.danach(antwort(&[("buerobedarf", 0.97)]));
        let b = i.beleg_ohne_kategorie(&t, &m, n).await;
        let mut e = i.vorgang(&t, &m, &b).await["proposal"]["erfassung"].clone();
        e["case_id"] = b["case_id"].clone();
        let l = i.q(&t, &m, "inbox.list", json!({})).await;
        let row = l["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["case_id"] == b["case_id"])
            .unwrap();
        p.push((e, row["seen"].clone()));
    }
    let call = json!({ "command": "buchung.record", "items": [{ "payload": p[0].0, "seen": p[0].1 },
        { "payload": p[1].0, "seen": p[1].1, "rationale": "Vorschlag" }] });
    let first = |v: &Value| {
        let r = &v["results"];
        [0, 1].map(|n| {
            (
                r[n]["status"].as_str().unwrap().to_string(),
                r[n]["code"].as_str().unwrap_or_default().to_string(),
            )
        })
    };
    let is = |s: &str, c: &str| (s.to_string(), c.to_string());
    let mut db = i.admin().await;
    let target = Target::Mandant(MandantId(m.parse().unwrap()));
    let send = |actor: Actor, dry: bool| {
        let (exec, mut c) = (i.app.exec.clone(), als(actor, target, "command.batch", call.clone()));
        c.begruendung = Some("für alle".into());
        async move {
            if dry {
                exec.dry_run(c).await.map(|v| v["output"].clone())
            } else {
                exec.execute(c).await
            }
        }
    };
    let agent = Actor::Agent {
        id: Uuid::new_v4(),
        on_behalf_of: None,
        without_payroll: false,
    };
    let v = send(agent.clone(), false).await.unwrap();
    assert_eq!(
        first(&v),
        [is("needs_human", "needs_human"), is("needs_human", "needs_human")],
        "{v}"
    );
    // Allowed to book alone, the Agent still owes each item's own rationale.
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        json!({ "approval_class": "ledger_write", "column": "agent", "entscheidung": "darf_allein" }),
    )
    .await;
    let v = send(agent, true).await.unwrap();
    assert_eq!(first(&v), [is("refused", "validation"), is("done", "")], "{v}");
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Nur lesen", "approval_classes": [] }),
        )
        .await;
    // A right the batch itself needs is refused for it as a whole, before any item.
    let key = Actor::ApiSchluessel {
        id: key["id"].as_str().unwrap().parse().unwrap(),
    };
    for dry in [false, true] {
        let e = send(key.clone(), dry).await.unwrap_err();
        assert_eq!(e.code.as_str(), "not_allowed");
    }
    let tried: Vec<Value> = sqlx::query_scalar("select payload from command_attempt where command = 'command.batch'")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert_eq!(
        tried,
        [json!({ "command": "buchung.record", "items": 2 })],
        "the run, not the dry run"
    );
    let e = send(Actor::Regel { id: Uuid::new_v4() }, false).await.unwrap_err();
    assert_eq!(e.code.as_str(), "not_allowed");
    let rule = json!({ "rule": { "name": "x", "kind": "automatisierung", "trigger": "case.ready",
        "action": { "command": "command.batch", "payload": {} } } });
    let (s, r) = i.cmd(&t, &m, "rule.create", rule).await;
    assert!(
        s == 422 && r["detail"].as_str().unwrap().contains("command.batch"),
        "{r}"
    );
    let (tm, access) = i.mitglied(&t, &m, "liest@example.com", Value::Null).await;
    i.ok(
        &t,
        &m,
        "access.set_read_only",
        json!({ "access_id": access, "nur_lesen": true }),
    )
    .await;
    let (s, r) = i.cmd(&tm, &m, "command.batch", call.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let n: i64 = sqlx::query_scalar("select count(*) from buchung")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 0);
    // The Inhaber, then the same call again: the stored results, nothing twice.
    let account: Uuid = sqlx::query_scalar("select account_id from account where email = 'sammel-rechte@example.com'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    // Two at once on one Mandant: one runs, the other is told to wait.
    let human = Actor::Human {
        account_id: decuma_core::AccountId(account),
    };
    // Who has no access hears not_found, and takes no slot from who has.
    let stranger = Actor::Human {
        account_id: decuma_core::AccountId(Uuid::new_v4()),
    };
    let (a, b) = tokio::join!(send(stranger, true), send(human.clone(), true));
    assert_eq!(a.unwrap_err().code.as_str(), "not_found");
    assert_eq!(b.unwrap()["done"], 2);
    let (a, b) = tokio::join!(send(human.clone(), true), send(human, true));
    let codes = [&a, &b].map(|r| r.as_ref().err().map(|e| e.code.as_str()));
    assert!(codes.contains(&Some("conflict")) && codes.contains(&None), "{codes:?}");
    let mut batches = vec![];
    for n in 0..2 {
        let mut c = als(
            Actor::Human {
                account_id: decuma_core::AccountId(account),
            },
            target,
            "command.batch",
            call.clone(),
        );
        c.idempotency_key = Some("sammel-1".into());
        let v = i.app.exec.execute(c).await.unwrap();
        assert_eq!(first(&v), [is("done", ""), is("done", "")], "{v}");
        assert_eq!(v["results"][0]["replayed"] == json!(true), n == 1, "{v}");
        batches.push((v["batch_id"].clone(), v["results"][0]["batch_id"].clone()));
        let n: i64 = sqlx::query_scalar("select count(*) from buchung")
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(n, 2);
    }
    assert_eq!(batches[0].0, batches[0].1);
    assert_eq!(batches[1].1, batches[0].0, "a repeated item names the batch it ran in");
    let c = i.q(&t, &m, "history.check", json!({})).await;
    assert!(c["fault"].is_null(), "{c}");
    i.ende().await;
}

/// Confirmations in a batch: a Regel's capture equal to the proposal of a case nothing holds, of one
/// Regel; another payload, a Command that sends, posts or links several, another Regel: each on its
/// own. Only a person confirms.
#[tokio::test]
async fn slow_a_batch_confirms_proposals_of_one_regel_and_nothing_that_leaves_the_books() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("sammel-bestaetigung@example.com").await;
    let mut db = i.admin().await;
    let mut p = vec![];
    for n in ["C-1", "C-2", "C-3"] {
        i.entscheidung.danach(antwort(&[("buerobedarf", 0.97)]));
        let b = i.beleg_ohne_kategorie(&t, &m, n).await;
        let mut e = i.vorgang(&t, &m, &b).await["proposal"]["erfassung"].clone();
        e["case_id"] = b["case_id"].clone();
        p.push(e);
    }
    let mut rules = vec![];
    for n in ["Regel A", "Regel B"] {
        let r = i
            .ok(
                &t,
                &m,
                "rule.create",
                json!({ "rule": { "name": n, "kind": "automatisierung", "trigger": "case.ready",
                    "action": { "command": "webhook.send", "payload": {} } } }),
            )
            .await;
        rules.push(r["rule_id"].as_str().unwrap().parse::<Uuid>().unwrap());
    }
    let mut changed = p[1].clone();
    changed["paid"] = json!("bank");
    let mut ids = vec![];
    for (rule, command, payload) in [
        (rules[0], "buchung.record", p[0].clone()),
        (rules[0], "buchung.record", changed),
        (rules[0], "invoice.send", json!({})),
        (rules[0], "buchung.post", json!({})),
        (rules[0], "bank_transaction.assign_matching", json!({})),
        (rules[1], "buchung.record", p[1].clone()),
        (rules[0], "buchung.record", p[2].clone()),
    ] {
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
             values ($1, $2, $3, $4, $5, $6, 'offen', now())",
        )
        .bind(m.parse::<Uuid>().unwrap())
        .bind(id)
        .bind(rule)
        .bind(command)
        .bind(payload)
        .bind(format!("Regel {rule}, Event {id}"))
        .execute(&mut db)
        .await
        .unwrap();
        ids.push(id);
    }
    let items: Vec<Value> = ids
        .iter()
        .map(|x| json!({ "payload": { "bestaetigung_id": x } }))
        .collect();
    let call = json!({ "command": "confirmation.accept", "items": items });
    let target = Target::Mandant(MandantId(m.parse().unwrap()));
    let agent = als(
        Actor::Agent {
            id: Uuid::new_v4(),
            on_behalf_of: None,
            without_payroll: false,
        },
        target,
        "command.batch",
        call.clone(),
    );
    let v = i.app.exec.execute(agent).await.unwrap();
    assert_eq!(v["done"], 0, "{v}");
    let v = i.ok(&t, &m, "command.batch", call).await;
    let s: Vec<&str> = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        s,
        ["done", "refused", "refused", "refused", "refused", "refused", "done"],
        "{v}"
    );
    let n: i64 = sqlx::query_scalar("select count(*) from bestaetigung where zustand = 'offen'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 5);
    i.ende().await;
}

/// Obviously synthetic numbers in the form of a German Steuernummer and USt-IdNr.
fn stnr_muster() -> String {
    ["12", "345", "67890"].join("/")
}

fn ie_muster() -> String {
    format!("IE{:07}AB", 1234567)
}

fn de_muster() -> String {
    format!("DE{:09}", 3)
}

/// Belegdaten of an invoice without German tax on one line (rate 0 and tax 0.00 as an invoice prints
/// them), in euro, with the signs of its issuer.
fn without_german_tax(n: &str, issuer: &str, text: &str, net: &str, signs: Value) -> Value {
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let mut v = json!({ "belegart": f("rechnung"), "aussteller": f(issuer), "belegdatum": f("2026-03-30"),
        "leistungsdatum": f("2026-03-30"), "rechnungsnummer": f(n), "brutto": f(net), "leistung": f(text),
        "zeilen": [{ "netto": f(net), "steuersatz": f("0"), "steuer": f("0.00"), "brutto": f(net) }] });
    for (k, w) in signs.as_object().unwrap() {
        v[k] = f(w.as_str().unwrap());
    }
    v
}

fn offered(v: &Value) -> Vec<String> {
    v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| q["state"] == "offen")
        .flat_map(|q| q["antworten"].as_array().unwrap())
        .map(|a| a["code"].as_str().unwrap().to_string())
        .collect()
}

/// A Belegdatum in digits that reads two ways with different periods of a tax the recipient owes
/// (§ 13b Abs. 2 UStG: with the invoice, at the latest at the end of the month after the supply) is
/// asked with both readings and nothing proposed for it; the Kategorie is proposed beside the
/// question, its confirmation books nothing, the Voranmeldung of the earliest reading waits. Readings
/// with one result, and a date read without doubt, book without a question (kb buchfuehrung/
/// belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht festlegt", Nummer 2, 4,
/// 5; catalog re-lesen-026, -027).
#[tokio::test]
async fn slow_a_belegdatum_with_two_readings_is_asked_before_anything_is_booked() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("lesart@example.com").await;
    // Ready for a Freigabe but for the Belege.
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false }),
    )
    .await;
    // A service from the United States with the note on the recipient's liability, received 02.04.2026.
    let beleg = |n: &str, supply: &str, datum: Value| {
        let mut f = without_german_tax(
            n,
            "Beispiel Hosting",
            "Hosting",
            "100.00",
            json!({ "issuer_country": "US", "leistungsdatum": supply }),
        );
        f["reverse_charge_note"] = json!({ "wert": true, "zustand": "gelesen" });
        f["belegdatum"] = datum;
        f
    };
    let doubt = |d: &str| json!({ "wert": d, "zustand": "bitte_pruefen" });
    let open = |v: &Value| -> Option<Value> {
        v["questions"]
            .as_array()?
            .iter()
            .find(|q| q["state"] == "offen" && q["question"] == "An welchem Tag wurde der Beleg ausgestellt?")
            .cloned()
    };
    let holds = async |meldung: &str| {
        let va = i.q(&t, &m, "filing.get", json!({ "meldung": meldung })).await;
        va.to_string().contains("date_reading_open")
    };
    // Supply 28.02.: 02.03. gives March, 03.02. February. Asked, neither reading proposed.
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i
        .beleg_gelesen(&t, &m, "LA-1", beleg("LA-1", "2026-02-28", doubt("2026-03-02")))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open(&v).unwrap_or_else(|| panic!("no question on the date: {v}"));
    let a: Vec<(&str, &str)> = q["antworten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["code"].as_str().unwrap(), a["text"].as_str().unwrap()))
        .collect();
    assert_eq!(
        a,
        [
            ("2026-03-02", "02.03.2026: Zeitraum 2026-03"),
            ("2026-02-03", "03.02.2026: Zeitraum 2026-02")
        ],
        "{v}"
    );
    assert!(v["state"] == "rueckfrage" && q["proposed_answer"].is_null(), "{v}");
    // The Kategorie beside the question; its proposal carries no day in doubt and books nothing.
    let mut e = v["proposal"]["erfassung"].clone();
    assert!(
        e["belegdaten"]["rows"][0]["steuerschluessel"] == "RC_AUSLAND_19" && e["belegdaten"]["belegdatum"].is_null(),
        "{v}"
    );
    e["paid"] = json!("noch_offen");
    let (s, r) = i.cmd(&t, &m, "buchung.record", e).await;
    assert!(s == 422 && r.to_string().contains("Belegdatum"), "{s} {r}");
    // No read day to send back: it reads two ways.
    assert!(r["retry_payload"]["belegdaten"]["belegdatum"].is_null(), "{r}");
    let kz = |p: &'static str| i.kz(&t, &m, p, "84");
    assert_eq!((kz("ustva-2026-02").await, kz("ustva-2026-03").await), (None, None));
    assert!(holds("ustva-2026-02").await && !holds("ustva-2026-03").await);
    // The check holds the Freigabe of that Voranmeldung, not only its display.
    let release = async |meldung: &str| {
        let l = i.q(&t, &m, "filing.get", json!({ "meldung": meldung })).await;
        i.cmd(
            &t,
            &m,
            "filing.release",
            json!({ "meldung": meldung, "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true }),
        )
        .await
    };
    let (s, r) = release("ustva-2026-02").await;
    assert!(s == 409 && r.to_string().contains("zwei Lesarten"), "{s} {r}");
    // The person's answer is the day: proposed with it, booked in its period, nothing held.
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "2026-03-02" }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    assert!(
        v["state"] == "vorgeschlagen"
            && e["belegdaten"]["belegdatum"] == "2026-03-02"
            && e["belegdaten"]["rows"][0]["category"] == "software_drittland",
        "{v}"
    );
    // The answer is the person's record (Herkunft "Antwort der Person", Nummer 5).
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(g["belegdaten"]["quelle"], "person", "{g}");
    e["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(
        (kz("ustva-2026-02").await, kz("ustva-2026-03").await),
        (None, Some("100".into()))
    );
    assert!(!holds("ustva-2026-02").await);
    let (s, r) = release("ustva-2026-02").await;
    assert_eq!(s, 200, "{r}");
    // Supply in December: both readings lie after the end of January, one result: no question,
    // the read day kept (Nummer 4); the reader's mark stays for a look like any marked field
    // (state "gelesen"), so the Vorschlag leaves the day out until a person confirms it.
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i
        .beleg_gelesen(&t, &m, "LA-2", beleg("LA-2", "2025-12-31", doubt("2026-03-02")))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        open(&v).is_none()
            && v["state"] == "gelesen"
            && v["proposal"]["erfassung"]["belegdaten"]["belegdatum"].is_null()
            && !holds("ustva-2026-02").await,
        "{v}"
    );
    // Kept with the record: assumed, and the other reading (Nummer 4); the field still marked.
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert!(
        g["belegdaten"]["rationale"]
            .as_str()
            .is_some_and(|r| r.contains("angenommen") && r.contains("2026-02-03"))
            && g["belegdaten"]["felder"]["belegdatum"] == json!({ "wert": "2026-03-02", "zustand": "bitte_pruefen" }),
        "{g}"
    );
    // Read without doubt: proposed as before, no question (no hands-off case is lost).
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let f = beleg(
        "LA-3",
        "2026-02-28",
        json!({ "wert": "2026-03-02", "zustand": "gelesen" }),
    );
    let b = i.beleg_gelesen(&t, &m, "LA-3", f).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        open(&v).is_none()
            && v["state"] == "vorgeschlagen"
            && v["proposal"]["erfassung"]["belegdaten"]["belegdatum"] == "2026-03-02",
        "{v}"
    );
    // Read without doubt on the order, but after the day the Beleg came in (02.04.): a check's
    // doubt, not the order's. The date as read is asked and proposed, never the swapped 03.03.
    // (kb, Nummer 1: two readings only where the Beleg does not fix the order).
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let f = beleg(
        "LA-4",
        "2026-03-15",
        json!({ "wert": "2026-04-03", "zustand": "gelesen" }),
    );
    let b = i.beleg_gelesen(&t, &m, "LA-4", f).await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open(&v).unwrap_or_else(|| panic!("no question on the date: {v}"));
    let a: Vec<&str> = q["antworten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["code"].as_str().unwrap())
        .collect();
    assert!(
        a == ["2026-04-03"]
            && q["proposed_answer"].to_string().contains("2026-04-03")
            && v["proposal"]["erfassung"]["belegdaten"]["belegdatum"].is_null(),
        "{v}"
    );
    // Answered with the proposed day it stands: not put in doubt again by the range check.
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "2026-04-03" }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert!(
        open(&v).is_none()
            && g["belegdaten"]["felder"]["belegdatum"] == json!({ "wert": "2026-04-03", "zustand": "gelesen" }),
        "{v} {g}"
    );
    let codes = |q: &Value| -> Vec<String> {
        q["antworten"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["code"].as_str().unwrap().to_string())
            .collect()
    };
    let open_any = |v: &Value| -> Vec<Value> {
        v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|q| q["state"] == "offen")
            .cloned()
            .collect()
    };
    // "Leistungsdatum entspricht Rechnungsdatum": the day of the supply follows the answered
    // Belegdatum, no second question on the day read before.
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let mut f = beleg("LA-5", "2026-02-28", doubt("2026-03-02"));
    f.as_object_mut().unwrap().remove("leistungsdatum");
    f["supply_date_as_invoice_date"] = json!({ "wert": true, "zustand": "gelesen" });
    let b = i.beleg_gelesen(&t, &m, "LA-5", f).await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open(&v).unwrap_or_else(|| panic!("no question on the date: {v}"));
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "2026-02-03" }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert!(
        open_any(&v).is_empty()
            && g["belegdaten"]["felder"]["leistungsdatum"] == json!({ "wert": "2026-02-03", "zustand": "gelesen" }),
        "{v} {g}"
    );
    // Both dates read two ways: the Belegdatum is asked first, the day of the supply after its
    // answer (01.05. or 05.01.: February or March with the Belegdatum 02.03.).
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let mut f = beleg("LA-6", "2026-01-05", doubt("2026-03-02"));
    f["leistungsdatum"] = doubt("2026-01-05");
    let b = i.beleg_gelesen(&t, &m, "LA-6", f).await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open(&v).unwrap_or_else(|| panic!("no question on the date: {v}"));
    assert_eq!(open_any(&v).len(), 1, "{v}");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "2026-03-02" }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    let next = open_any(&v);
    assert!(
        next.len() == 1 && codes(&next[0]) == ["2026-01-05", "2026-05-01"] && date_holds_any(&i, &t, &m).await,
        "{v}"
    );
    i.ende().await;
}

/// Whether any Voranmeldung of February or March 2026 waits for a date.
async fn date_holds_any(i: &I, t: &str, m: &str) -> bool {
    let mut any = false;
    for p in ["ustva-2026-02", "ustva-2026-03"] {
        any |= i
            .q(t, m, "filing.get", json!({ "meldung": p }))
            .await
            .to_string()
            .contains("date_reading_open");
    }
    any
}

/// An invoice without German tax from an issuer abroad that names an event is asked who owes the tax,
/// without a proposal and without asking the decision port, even with a number and the note on the
/// recipient's tax (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Eintritt zu einer
/// Veranstaltung: wann die Software fragt"; catalog ustva-rc-veranstaltung-001, -004): each answer
/// but "none of these" leaves the case to the person with its next step (an event abroad attended on
/// site: no Kennzahl, ustva-rc-veranstaltung-005); "none of these" asks the Kategorie.
#[tokio::test]
async fn slow_an_invoice_naming_an_event_is_asked_who_owes_the_tax() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("veranstaltung@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false }),
    )
    .await;
    let eu = json!({ "issuer_ust_idnr": "IE1234567AB" }); // leakguard: allow
    let mut answered = vec![];
    for (n, answer) in [
        ("EV-1", "event_organiser_owes"),
        ("EV-2", "event_recipient_owes"),
        ("EV-3", "event_abroad_on_site"),
        ("EV-4", "not_an_event"),
    ] {
        i.entscheidung.danach(antwort(&[("software_eu", 0.95)]));
        let port = i.entscheidung.gefragt().len();
        let mut f = without_german_tax(
            n,
            "Beispiel Events",
            "Seminargebühr, Seminar in München",
            "500.00",
            eu.clone(),
        );
        f["reverse_charge_note"] = json!({ "wert": true, "zustand": "gelesen" });
        let b = i.beleg_gelesen(&t, &m, n, f).await;
        let v = i.vorgang(&t, &m, &b).await;
        assert_eq!(
            (
                v["state"].as_str(),
                v["proposal"].is_null(),
                i.entscheidung.gefragt().len()
            ),
            (Some("rueckfrage"), true, port),
            "{v}"
        );
        assert_eq!(
            offered(&v),
            [
                "event_organiser_owes",
                "event_recipient_owes",
                "event_abroad_on_site",
                "not_an_event"
            ],
            "{v}"
        );
        let q = v["questions"][0]["question_id"].clone();
        let r = i
            .ok(&t, &m, "question.answer", json!({ "question_id": q, "answer": answer }))
            .await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": v["case_id"] })).await;
        answered.push((answer, codes_of(&r), v["state"].as_str().map(String::from), offered(&v)));
    }
    assert!(
        answered[0].1.contains(&"event_organiser_owes".to_string()),
        "{answered:?}"
    );
    assert!(
        answered[1].1.contains(&"event_recipient_owes".to_string()),
        "{answered:?}"
    );
    assert!(
        answered[2].1.contains(&"event_abroad_on_site".to_string()),
        "{answered:?}"
    );
    for a in &answered[..3] {
        assert_eq!(a.2.as_deref(), Some("gelesen"), "{answered:?}");
    }
    // "None of these": the Kategorien of the seat, with the way out, none preselected.
    assert_eq!(answered[3].2.as_deref(), Some("rueckfrage"));
    assert!(
        answered[3].3.contains(&"software_eu".to_string()) && answered[3].3.contains(&"other_supply".to_string()),
        "{answered:?}"
    );
    assert!(i.kz(&t, &m, "ustva-2026-03", "84").await.is_none(), "nothing is booked");
}

/// An invoice without German tax from an issuer abroad is offered the Kategorien of his seat whose
/// tax the recipient owes, and books the key, not the rate 0 (kb umsatzsteuer/reverse-charge-
/// eingangsleistungen.md, "Rückfragen bei einer Rechnung aus dem Ausland"; cases ausgaben.angebot,
/// ausgaben.sitz): a service is proposed on a number; a printed address, a platform fee, goods and
/// an unknown seat are asked; nothing is booked before the person confirms.
#[tokio::test]
async fn slow_an_invoice_without_german_tax_is_offered_the_kategorien_of_the_issuers_seat() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("ohne-steuer@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false }),
    )
    .await;
    let eu = json!({ "issuer_ust_idnr": "IE1234567AB" }); // leakguard: allow
    let kz = |k: &'static str| i.kz(&t, &m, "ustva-2026-03", k);
    let read = async |n: &str, text: &str, net: &str, signs: &Value, choice: &str| {
        i.entscheidung.danach(antwort(&[(choice, 0.95)]));
        let b = i
            .beleg_gelesen(
                &t,
                &m,
                n,
                without_german_tax(n, "Beispiel Dienste", text, net, signs.clone()),
            )
            .await;
        i.vorgang(&t, &m, &b).await
    };
    // Another member state by its number: proposed, booked as proposed: Kz 46, 47, 67 (EX class
    // ustva-rc-eu-001).
    let v = read("OS-1", "Cloud", "20.00", &eu, "software_eu").await;
    let row = &v["proposal"]["erfassung"]["belegdaten"]["rows"][0];
    assert_eq!(
        (
            v["state"].as_str(),
            row["steuerschluessel"].as_str(),
            row["steuersatz"].is_null(),
            row["steuer"].is_null()
        ),
        (Some("vorgeschlagen"), Some("RC_EU_19"), true, true),
        "{v}"
    );
    let asked = i.entscheidung.gefragt();
    assert!(
        !asked[0]
            .optionen
            .iter()
            .any(|o| o == "ohne_steuerausweis" || o.ends_with("_drittland"))
            && asked[0].optionen.iter().any(|o| o == "other_supply"),
        "{:?}",
        asked[0].optionen
    );
    assert!(kz("46").await.is_none(), "a proposal declares nothing");
    let mut e = v["proposal"]["erfassung"].clone();
    e["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(
        (kz("46").await, kz("47").await, kz("67").await, kz("66").await),
        (Some("20".into()), Some("3.8".into()), Some("3.8".into()), None)
    );
    // A platform fee may be a tax-free payment service: asked, and its rate 0 answers nothing.
    let v = read("OS-2", "Fee", "30.00", &eu, "plattform_eu").await;
    assert_eq!(
        (v["state"].as_str(), v["proposal"].is_null()),
        (Some("rueckfrage"), true),
        "{v}"
    );
    let q = v["questions"][0]["question_id"].clone();
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q, "answer": "plattform_eu" }),
    )
    .await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": v["case_id"] })).await;
    let mut e = v["proposal"]["erfassung"].clone();
    e["paid"] = json!("noch_offen");
    let (s, r) = i.cmd(&t, &m, "buchung.record", e).await;
    assert!(
        s == 422 && r.to_string().contains("steuerfreie Zahlungsleistung"),
        "{s} {r}"
    );
    // Also when the capture names only the Kategorie and the read rate completes it.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": v["belege"][0]["beleg_id"], "paid": "noch_offen",
            "belegdaten": { "rows": [{ "category": "plattform_eu" }] } }),
        )
        .await;
    assert!(
        s == 422 && r.to_string().contains("steuerfreie Zahlungsleistung"),
        "{s} {r}"
    );
    // Goods and "none of these" are never preselected.
    for (n, choice) in [("OS-3", "wareneinkauf_eu"), ("OS-4", "other_supply")] {
        let v = read(n, "Parts", "40.00", &eu, choice).await;
        assert!(
            v["state"] == "rueckfrage" && v["questions"][0]["proposal"].is_null(),
            "{choice}: {v}"
        );
        let q = v["questions"][0]["question_id"].clone();
        let r = i
            .ok(
                &t,
                &m,
                "question.answer",
                json!({ "question_id": q, "answer": "other_supply" }),
            )
            .await;
        assert!(codes_of(&r).contains(&"other_supply".to_string()), "{r}");
        let v = i.q(&t, &m, "case.get", json!({ "case_id": v["case_id"] })).await;
        assert_eq!(
            (v["state"].as_str(), v["proposal"].is_null()),
            (Some("gelesen"), true),
            "{v}"
        );
    }
    // The printed state alone narrows the answers, the port is not asked, nothing is preselected; a
    // way out shows every answer. Chosen, it is the Vorschlag: Kz 84, 85, 67.
    let port = i.entscheidung.gefragt().len();
    let us = json!({ "issuer_country": "US" });
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "OS-5",
            without_german_tax("OS-5", "Beispiel Werkzeug", "Tool", "135.00", us),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = &v["questions"][0];
    assert!(
        v["state"] == "rueckfrage" && q["proposal"].is_null() && v.to_string().contains("außerhalb der EU sitzt"),
        "{v}"
    );
    let a = offered(&v);
    assert!(
        !a.iter().any(|a| a.ends_with("_eu") || a == "ohne_steuerausweis") && a.contains(&"seat_change".to_string()),
        "{v}"
    );
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "seat_change" }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    let a = offered(&v);
    assert!(
        ["software_eu", "software_drittland", "ohne_steuerausweis"]
            .iter()
            .all(|x| a.contains(&x.to_string())),
        "{v}"
    );
    let q = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["state"] == "offen")
        .unwrap();
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "software_drittland" }),
    )
    .await;
    assert_eq!(i.entscheidung.gefragt().len(), port);
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    e["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e).await;
    assert_eq!(
        (kz("84").await, kz("85").await, kz("67").await),
        (Some("135".into()), Some("25.65".into()), Some("29.45".into()))
    );
    // No sign, and a currency alone: every seat, the port is not asked, nothing is preselected.
    let before = i.entscheidung.gefragt().len();
    for (n, signs) in [("OS-6", json!({})), ("OS-7", json!({ "issuer_country": "EU" }))] {
        let b = i
            .beleg_gelesen(
                &t,
                &m,
                n,
                without_german_tax(n, "Beispiel Ohne Sitz", "Tool", "50.00", signs),
            )
            .await;
        let v = i.vorgang(&t, &m, &b).await;
        let a = offered(&v);
        for x in [
            "software_eu",
            "software_drittland",
            "ohne_steuerausweis",
            "other_supply",
        ] {
            assert!(a.contains(&x.to_string()), "{x}: {v}");
        }
        assert!(
            v["questions"][0]["proposal"].is_null() && v.to_string().contains("(Aussteller in Deutschland)"),
            "{v}"
        );
    }
    assert_eq!(i.entscheidung.gefragt().len(), before);
    let g = i.q(&t, &m, "question.groups", json!({})).await;
    assert!(
        !g["groups"].to_string().contains("Ohne Sitz"),
        "the seat decides: no group: {g}"
    );
    // An insurance has no tax whatever the seat: proposed (Regel 8).
    let v = read("OS-9", "Versicherungsprämie", "70.00", &json!({}), "versicherung").await;
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"], "versicherung",
        "{v}"
    );
    // A printed third country with the note on the recipient's liability: proposed (Regel 2).
    let mut f = without_german_tax(
        "OS-10",
        "Beispiel Messung",
        "Tool",
        "80.00",
        json!({ "issuer_country": "US" }),
    );
    f["reverse_charge_note"] = json!({ "wert": true, "zustand": "gelesen" });
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "OS-10", f).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["steuerschluessel"], "RC_AUSLAND_19",
        "{v}"
    );
    // At home without tax: as before.
    let v = read(
        "OS-8",
        "Copywriting",
        "60.00",
        &json!({ "aussteller_steuernummer": stnr_muster() }),
        "ohne_steuerausweis",
    )
    .await;
    assert_eq!(
        v["state"],
        "vorgeschlagen",
        "{} {}",
        v["questions"],
        i.entscheidung.gefragt().last().unwrap().optionen.join(" ")
    );
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"],
        "ohne_steuerausweis"
    );
    i.ende().await;
}

/// The same for a Kleinunternehmer: the tax is owed, nothing is deducted (catalog ustva-ku-002), and
/// a capture that names the Kategorie and the rate 0 of the invoice books the same key.
#[tokio::test]
async fn slow_a_kleinunternehmer_owes_the_tax_of_an_invoice_without_german_tax() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("ku-ohne-steuer@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": true }),
    )
    .await;
    i.entscheidung.danach(antwort(&[("software_eu", 0.95)]));
    let eu = json!({ "issuer_ust_idnr": "IE1234567AB" }); // leakguard: allow
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "KO-1",
            without_german_tax("KO-1", "Beispiel Dienste", "Cloud", "1000.00", eu.clone()),
        )
        .await;
    i.no_asset(&t, &m, &b, "ongoing_service").await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    assert_eq!(e["belegdaten"]["rows"][0]["steuerschluessel"], "RC_EU_19", "{v}");
    e["paid"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.record", e).await;
    let b = i
        .beleg_gelesen(
            &t,
            &m,
            "KO-2",
            without_german_tax("KO-2", "Beispiel Dienste", "Cloud", "500.00", eu),
        )
        .await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen",
        "belegdaten": { "rows": [{ "category": "software_eu", "netto": "500.00", "steuersatz": "0" }] } }),
    )
    .await;
    let kz = |k: &'static str| i.kz(&t, &m, "ustva-2026-03", k);
    assert_eq!(
        (kz("46").await, kz("47").await, kz("67").await),
        (Some("1500".into()), Some("285".into()), None)
    );
    i.ende().await;
}

/// The one Kategorie persons booked for the issuer is proposed for the same service without asking
/// the port, as a proposal with its reason; another service, another rate, a reversed Buchung, a
/// program's Buchung and a flag ask the port (cases ausgaben.erinnerung; kb reverse-charge-
/// eingangsleistungen.md, "Rechnung ohne Leistungszeitpunkt", Nummer 3a).
#[tokio::test]
async fn slow_what_a_person_booked_for_the_issuer_is_proposed_for_the_same_service() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("wie-gebucht@example.com").await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let read = async |n: &str, issuer: &str, text: &str, rate: &str| {
        let (tax, gross) = if rate == "19" {
            ("10.64", "66.64")
        } else {
            ("3.92", "59.92")
        };
        i.beleg_gelesen(
            &t,
            &m,
            n,
            json!({ "belegart": f("rechnung"), "aussteller": f(issuer), "belegdatum": f("2026-03-30"),
            "leistungsdatum": f("2026-03-30"), "rechnungsnummer": f(n), "brutto": f(gross), "leistung": f(text),
            "aussteller_steuernummer": f(&stnr_muster()),
            "zeilen": [{ "netto": f("56.00"), "steuersatz": f(rate), "steuer": f(tax), "brutto": f(gross) }] }),
        )
        .await
    };
    let record = async |token: &str, b: &Value, rate: &str| {
        i.ok(
            token,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen",
            "belegdaten": { "rechnung_erhalten_am": "2026-03-30", "rows": [{ "category": "buerobedarf", "netto": "56.00", "steuersatz": rate }] } }),
        )
        .await
    };
    let category = async |b: &Value| {
        let v = i.vorgang(&t, &m, b).await;
        (
            v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"]
                .as_str()
                .map(String::from),
            v["proposal"]["reason"].as_str().map(String::from),
            v["buchungen"].as_array().unwrap().len(),
        )
    };
    let asked = || i.entscheidung.gefragt().len();
    // A program's Buchung teaches nothing.
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Skript", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let b = read("WG-0", "Muster Papier", "Monatspaket Maerz 2026, 4 Pakete", "19").await;
    record(key["token"].as_str().unwrap(), &b, "19").await;
    let n = asked();
    read("WG-1", "Muster Papier", "Monatspaket April 2026, 4 Pakete", "19").await;
    assert_eq!(asked(), n + 1);
    // Nor does a reversed one.
    let b = read("WG-2", "Muster Papier", "Monatspaket 03/2026, 4 Pakete", "19").await;
    let r = record(&t, &b, "19").await;
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    let n = asked();
    let first = read("WG-3", "Muster Papier", "Monatspaket April 2026, 4 Pakete", "19").await;
    assert_eq!(asked(), n + 1);
    // A person's Buchung: the next of the same service is proposed, the port is not asked.
    record(&t, &first, "19").await;
    let n = asked();
    for x in ["WG-4", "WG-5"] {
        let b = read(x, "Muster Papier", "Monatspaket Mai 2026, 4 Pakete", "19").await;
        assert_eq!(
            category(&b).await,
            (
                Some("buerobedarf".into()),
                Some("wie zuvor für diesen Aussteller gebucht".into()),
                0
            )
        );
    }
    assert_eq!(asked(), n);
    // Something else of the issuer, another rate, another issuer: the port, the earlier one named.
    i.entscheidung.danach(antwort(&[("telefon_internet", 0.4)]));
    let b = read("WG-6", "Muster Papier", "Telefonanschluss", "19").await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        v["state"] == "rueckfrage"
            && v["questions"][0]["proposal"]["answer"] == "telefon_internet"
            && v.to_string().contains("(für diesen Aussteller zuletzt gebucht)"),
        "{v}"
    );
    read("WG-7", "Muster Papier", "Monatspaket Juni 2026, 4 Pakete", "7").await;
    read("WG-8", "Anderes Papier", "Monatspaket Juni 2026, 4 Pakete", "19").await;
    assert_eq!(asked(), n + 3);
    i.ende().await;
}

/// The Kategorie is proposed beside a question on the day of the supply or the recipient: the case
/// stays with its question, the answer takes the proposal along, no second question; the answer
/// about the recipient books no Kategorie nobody confirmed (ADR 0045).
#[tokio::test]
async fn slow_the_kategorie_is_proposed_beside_a_question_and_the_answer_keeps_it() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("daneben@example.com").await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let bill = |n: &str, recipient: Option<&str>| {
        let mut v = json!({ "belegart": f("rechnung"), "aussteller": f("Muster Papier"), "belegdatum": f("2026-03-30"),
            "rechnungsnummer": f(n), "brutto": f("1190.00"), "leistung": f("Papier"), "aussteller_anschrift": f("Musterweg 1, 10115 Berlin"), "empfaenger_anschrift": f("Musterstraße 2, 10115 Berlin"), "aussteller_steuernummer": f("Muster-Steuernummer"),
            "zeilen": [{ "netto": f("1000.00"), "steuersatz": f("19"), "steuer": f("190.00"), "brutto": f("1190.00") }] });
        if let Some(r) = recipient {
            v["empfaenger"] = f(r);
            v["leistungsdatum"] = f("2026-03-30");
        }
        v
    };
    for (n, answer, inputs) in [
        ("DN-1", "deduct", json!({ "leistungsdatum": "2026-03-30" })),
        ("DN-2", "without_vorsteuer", json!({})),
    ] {
        i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
        let asked = i.entscheidung.gefragt().len();
        let b = i
            .beleg_mit(
                &t,
                &m,
                n,
                bill(n, None),
                json!({ "outcome": "question", "kind": "missing_supply_date" }),
            )
            .await;
        let v = i.vorgang(&t, &m, &b).await;
        assert_eq!(
            (
                v["state"].as_str(),
                v["questions"].as_array().unwrap().len(),
                v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"].as_str()
            ),
            (Some("rueckfrage"), 1, Some("buerobedarf")),
            "{v}"
        );
        i.ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v["questions"][0]["question_id"], "answer": answer, "inputs": inputs }),
        )
        .await;
        i.zustellen().await;
        // Above 250.00 net: the proposal waits in the question about an asset, asked after the answer.
        i.no_asset(&t, &m, &b, "consumption").await;
        let v = i.vorgang(&t, &m, &b).await;
        let row = &v["proposal"]["erfassung"]["belegdaten"]["rows"][0];
        assert_eq!(
            (v["state"].as_str(), row["category"].as_str()),
            (Some("vorgeschlagen"), Some("buerobedarf")),
            "{v}"
        );
        assert_eq!(
            v["proposal"]["reason"], "vorgeschlagen anhand der Angaben des Belegs",
            "{v}"
        );
        if answer == "without_vorsteuer" {
            assert_eq!(
                row["steuerschluessel"], "VST_KEINE",
                "the answer shapes the proposal: {v}"
            );
        }
        assert!(v["buchungen"].as_array().unwrap().is_empty());
        assert_eq!(i.entscheidung.gefragt().len(), asked + 1);
    }
    // The recipient.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
    let b = i
        .beleg_mit(
            &t,
            &m,
            "DN-3",
            bill("DN-3", Some("Fremde Firma")),
            json!({ "outcome": "question", "kind": "other_recipient" }),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        (v["state"].as_str(), v["proposal"].is_null()),
        (Some("rueckfrage"), false),
        "{v}"
    );
    let a = offered(&v);
    let r = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v["questions"][0]["question_id"], "answer": a[0] }),
        )
        .await;
    assert!(r["buchung_id"].is_null(), "{r}");
    // Above 250.00 net: the question about an asset comes after this answer too, before "Passt".
    i.zustellen().await;
    i.no_asset(&t, &m, &b, "consumption").await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        v["state"] == "vorgeschlagen" && v["buchungen"].as_array().unwrap().is_empty(),
        "{v}"
    );
    // An unsure port beside a question asks nothing more.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let b = i
        .beleg_mit(
            &t,
            &m,
            "DN-4",
            bill("DN-4", None),
            json!({ "outcome": "question", "kind": "missing_supply_date" }),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        (v["questions"].as_array().unwrap().len(), v["proposal"].is_null()),
        (1, true),
        "{v}"
    );
    i.ende().await;
}

fn day_question() -> Value {
    json!({ "outcome": "question", "kind": "missing_supply_date" })
}

/// An invoice of 119.00 gross at 19 percent without a Kategorie that names no day of the supply.
fn no_day(n: &str, more: Value) -> Value {
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let mut v = json!({ "belegart": f("rechnung"), "aussteller": f("Muster Papier"), "belegdatum": f("2026-03-30"),
        "rechnungsnummer": f(n), "brutto": f("119.00"), "leistung": f("Papier"),
        "zeilen": [{ "netto": f("100.00"), "steuersatz": f("19"), "steuer": f("19.00"), "brutto": f("119.00") }] });
    for (k, w) in more.as_object().unwrap() {
        v[k] = w.clone();
    }
    v
}

/// Beside a question nothing is proposed that the checks of the reading would refuse or hold once it
/// is answered: an own invoice, a Mahnung, a credit note, German tax of an issuer of another member
/// state, a duplicate (kb reverse-charge-eingangsleistungen.md, "Ausgewiesene deutsche Steuer": no
/// proposal); a withdrawn question takes its proposal along.
#[tokio::test]
async fn slow_beside_a_question_nothing_is_proposed_that_the_checks_would_hold() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("daneben-gehalten@example.com").await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let name = "Muster GmbH";
    i.entscheidung
        .danach(antwort(&[("buerobedarf", 0.95), ("software_inland", 0.9)]));
    let mut proposed = vec![];
    for (n, more) in [
        ("BG-0", json!({})),
        ("BG-1", json!({ "aussteller": f(name) })),
        ("BG-2", json!({ "belegart": f("mahnung") })),
        ("BG-3", json!({ "belegart": f("credit_note") })),
        ("BG-4", json!({ "issuer_ust_idnr": f(&ie_muster()) })),
        ("BG-0", json!({ "waehrung": f("EUR") })),
    ] {
        let b = i
            .beleg_mit(
                &t,
                &m,
                &format!("{n}{}", proposed.len()),
                no_day(n, more),
                day_question(),
            )
            .await;
        let v = i.vorgang(&t, &m, &b).await;
        if !v["proposal"].is_null() {
            proposed.push(n);
        } else {
            proposed.push("-");
        }
        if n == "BG-0" && proposed.len() == 1 {
            // Withdrawn: nobody checked the proposal.
            let w = i
                .ok(
                    &t,
                    &m,
                    "question.withdraw",
                    json!({ "question_id": v["questions"][0]["question_id"] }),
                )
                .await;
            assert_eq!(w["state"], "zurueckgezogen", "{w}");
            let v = i.vorgang(&t, &m, &b).await;
            assert_eq!(
                (v["state"].as_str(), v["proposal"].is_null()),
                (Some("gelesen"), true),
                "{v}"
            );
        }
    }
    assert_eq!(proposed, ["BG-0", "-", "-", "-", "-", "-"]);
    i.ende().await;
}

/// A correction of the Belegdaten while a question is open reaches the proposal beside it: it is
/// proposed again from the corrected record, and the answer about the recipient books nothing old.
#[tokio::test]
async fn slow_a_correction_beside_a_question_reaches_the_proposal() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("daneben-korrektur@example.com").await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    i.entscheidung
        .danach(antwort(&[("buerobedarf", 0.95), ("software_eu", 0.9)]));
    let correct = async |b: &Value, d: Value| {
        i.ok(
            &t,
            &m,
            "beleg_data.correct",
            json!({ "beleg_id": b["beleg_id"], "belegdaten": d }),
        )
        .await;
        i.zustellen().await;
        i.vorgang(&t, &m, b).await
    };
    let d = |n: &str, gross: &str, net: &str, tax: &str| {
        json!({ "belegart": "rechnung", "issuer": "Muster Papier", "belegdatum": "2026-03-30", "rechnungsnummer": n,
            "brutto": gross, "leistung": "Papier", "empfaenger": "Fremde Firma",
            "rows": [{ "netto": net, "steuersatz": "19", "steuer": tax, "brutto": gross }] })
    };
    let big = json!({ "empfaenger": f("Fremde Firma"), "leistungsdatum": f("2026-03-30"), "brutto": f("1190.00"),
        "aussteller_anschrift": f("Musterweg 1, 10115 Berlin"), "empfaenger_anschrift": f("Musterstraße 2, 10115 Berlin"),
        "aussteller_steuernummer": f(&stnr_muster()),
        "zeilen": [{ "netto": f("1000.00"), "steuersatz": f("19"), "steuer": f("190.00"), "brutto": f("1190.00") }] });
    let b = i
        .beleg_mit(
            &t,
            &m,
            "BK-1",
            no_day("BK-1", big),
            json!({ "outcome": "question", "kind": "other_recipient" }),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(v["proposal"]["erfassung"]["belegdaten"]["brutto"], "1190.00", "{v}");
    let mut x = d("BK-1", "119.00", "100.00", "19.00");
    x["leistungsdatum"] = json!("2026-03-30");
    // Proposed again from the corrected record: the port is asked once more.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
    let v = correct(&b, x).await;
    assert_eq!(v["state"], "rueckfrage", "{v}");
    let row = |v: &Value| v["proposal"]["erfassung"]["belegdaten"]["rows"][0].clone();
    assert!(
        row(&v)["brutto"] == "119.00" || v["proposal"].is_null(),
        "no old amounts: {v}"
    );
    let q = v["questions"][0]["question_id"].clone();
    let a = offered(&v);
    i.ok(&t, &m, "question.answer", json!({ "question_id": q, "answer": a[0] }))
        .await;
    i.zustellen().await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        (v["state"].as_str(), row(&v)["brutto"].as_str()),
        (Some("vorgeschlagen"), Some("119.00")),
        "{v}"
    );
    // Nothing holds the case any more: a batch may confirm it.
    assert!(v["held"].is_null(), "{v}");
    // The day: corrected twice, so that the last two records agree.
    i.entscheidung.danach(antwort(&[("software_eu", 0.95)]));
    let mut f1 = without_german_tax(
        "BK-2",
        "Beispiel Dienste",
        "Cloud",
        "20.00",
        json!({ "issuer_ust_idnr": ie_muster() }),
    );
    f1["leistungsdatum"] = Value::Null;
    let b = i.beleg_mit(&t, &m, "BK-2", f1, day_question()).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(row(&v)["steuerschluessel"], "RC_EU_19", "{v}");
    let home = json!({ "belegart": "rechnung", "issuer": "Beispiel Dienste", "belegdatum": "2026-03-30", "rechnungsnummer": "BK-2",
        "brutto": "20.00", "leistung": "Cloud", "issuer_ust_idnr": de_muster(),
        "rows": [{ "netto": "20.00", "steuersatz": "0", "steuer": "0.00", "brutto": "20.00" }] });
    correct(&b, home.clone()).await;
    let v = correct(&b, home).await;
    assert_ne!(row(&v)["steuerschluessel"], "RC_EU_19", "{v}");
    let q = v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["state"] == "offen")
        .unwrap();
    let answer = q["antworten"][0]["code"].clone();
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": answer, "inputs": { "leistungsdatum": "2026-03-30" } }),
        )
        .await;
    i.zustellen().await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_ne!(row(&v)["steuerschluessel"], "RC_EU_19", "{s} {r} {v}");
    i.ende().await;
}

/// A correction keeps what the reading found printed and its payload does not name (the state of the
/// issuer's address, the note on the recipient's liability): the contradiction stays, nothing is
/// proposed (kb "Keine deutsche Steuer ausgewiesen", Regel 3; catalog ustva-rc-ohne-ausweis-002 no. 2, 3).
#[tokio::test]
async fn slow_a_correction_keeps_the_printed_state_and_the_note() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("gedruckter-staat@example.com").await;
    i.entscheidung
        .danach(antwort(&[("software_eu", 0.95), ("ohne_steuerausweis", 0.9)]));
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    for (n, number, address, country, note) in [
        (
            "GS-1",
            ie_muster(),
            Some("Musterweg 1, 20095 Hamburg"),
            Some("DE"),
            false,
        ),
        ("GS-2", de_muster(), Some("Musterweg 1, Wien"), Some("AT"), false),
        ("GS-3", de_muster(), None, None, true),
    ] {
        let mut x = without_german_tax(
            n,
            "Beispiel Dienste",
            "Cloud",
            "20.00",
            json!({ "issuer_ust_idnr": number }),
        );
        if let (Some(a), Some(c)) = (address, country) {
            (x["aussteller_anschrift"], x["issuer_country"]) = (f(a), f(c));
        }
        if note {
            x["reverse_charge_note"] = json!({ "wert": true, "zustand": "gelesen" });
        }
        let b = i.beleg_gelesen(&t, &m, n, x).await;
        let v = i.vorgang(&t, &m, &b).await;
        assert_eq!(
            (v["state"].as_str(), v["proposal"].is_null()),
            (Some("rueckfrage"), true),
            "{n} {v}"
        );
        i.ok(
            &t,
            &m,
            "question.withdraw",
            json!({ "question_id": v["questions"][0]["question_id"] }),
        )
        .await;
        // As the app sends it: no state, no note.
        i.ok(&t, &m, "beleg_data.correct", json!({ "beleg_id": b["beleg_id"], "belegdaten": { "belegart": "rechnung",
            "issuer": "Beispiel Dienste", "belegdatum": "2026-03-30", "leistungsdatum": "2026-03-30", "rechnungsnummer": format!("{n}A"),
            "issuer_postal_address": address, "brutto": "20.00", "leistung": "Cloud", "issuer_ust_idnr": number,
            "rows": [{ "netto": "20.00", "steuersatz": "0", "steuer": "0.00", "brutto": "20.00" }] } }))
            .await;
        i.zustellen().await;
        let v = i.vorgang(&t, &m, &b).await;
        assert_eq!(
            (v["state"].as_str(), v["proposal"].is_null()),
            (Some("rueckfrage"), true),
            "{n} {v}"
        );
    }
    // Another address without its state: the state read at the old one is not kept (Regel 1, 3).
    i.entscheidung.danach(antwort(&[("software_eu", 0.95)]));
    let mut x = without_german_tax(
        "GS-4",
        "Beispiel Dienste",
        "Cloud",
        "20.00",
        json!({ "issuer_ust_idnr": ie_muster() }),
    );
    (x["aussteller_anschrift"], x["issuer_country"]) = (f("Musterweg 1, Dublin"), f("IE"));
    let b = i.beleg_gelesen(&t, &m, "GS-4", x).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(!v["proposal"].is_null(), "{v}");
    i.entscheidung.danach(antwort(&[("software_eu", 0.95)]));
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"],
        "belegdaten": { "issuer_postal_address": "Musterweg 1, 20095 Hamburg" } }),
    )
    .await;
    i.zustellen().await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(v["proposal"].is_null(), "{v}");
    i.ende().await;
}

/// What a person confirms, no program books (kb "Keine deutsche Steuer ausgewiesen", Regeln 2 and 9;
/// "Frühere Kategorie als Vorschlag"): a proposed Kategorie whose tax the recipient owes, one as booked
/// before, an answer about the seat. A Regel of a person books while number and address agree.
#[tokio::test]
async fn a_program_books_no_proposal_that_only_a_person_confirms() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("nur-person@example.com").await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Skript", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = key["token"].as_str().unwrap().to_string();
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.entscheidung.danach(antwort(&[("software_eu", 0.95)]));
    let eu = json!({ "issuer_ust_idnr": ie_muster() });
    let read = async |n: &str, issuer: &str, signs: &Value| {
        i.beleg_gelesen(
            &t,
            &m,
            n,
            without_german_tax(n, issuer, "Cloud", "20.00", signs.clone()),
        )
        .await
    };
    let refused = |s: u16, r: &Value| assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let capture = |v: &Value| {
        let mut e = v["proposal"]["erfassung"].clone();
        e["paid"] = json!("noch_offen");
        e
    };
    // The proposal, also sent as a capture of its own; the Agent of an approval policy that allows it.
    let b = read("NP-1", "Beispiel Dienste", &eu).await;
    let v = i.vorgang(&t, &m, &b).await;
    let e = capture(&v);
    let (s, r) = i.cmd(&key, &m, "buchung.record", e.clone()).await;
    refused(s, &r);
    assert!(r["next_step"].is_string(), "{r}");
    let own = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "rows": [{ "category": "software_eu" }] } });
    let (s, r) = i.cmd(&key, &m, "buchung.record", own).await;
    refused(s, &r);
    let r = i.exec_als(agent, &m, "buchung.record", e.clone()).await.unwrap_err();
    assert_eq!(r.code, decuma_commands::Code::NeedsHuman);
    i.ok(&t, &m, "buchung.record", e).await;
    // As booked before.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
    let at_home = |n: &str| {
        let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
        no_day(
            n,
            json!({ "leistungsdatum": f("2026-03-30"), "aussteller_steuernummer": f(&stnr_muster()) }),
        )
    };
    let b = i.beleg_gelesen(&t, &m, "NP-2", at_home("NP-2")).await;
    let mut e = capture(&i.vorgang(&t, &m, &b).await);
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    i.ok(&t, &m, "buchung.record", e).await;
    let b = i.beleg_gelesen(&t, &m, "NP-3", at_home("NP-3")).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(v["proposal"]["origin"][0]["quelle"], "as_booked", "{v}");
    let mut e = capture(&v);
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-30");
    let (s, r) = i.cmd(&key, &m, "buchung.record", e.clone()).await;
    refused(s, &r);
    i.ok(&t, &m, "buchung.record", e).await;
    // The seat: a program's answer is kept, its withdrawal and a capture past the question refused.
    let b = read("NP-4", "Beispiel Ohne Sitz", &json!({})).await;
    let q = i.vorgang(&t, &m, &b).await["questions"][0]["question_id"].clone();
    let a = json!({ "question_id": q, "answer": "software_eu" });
    let r = i.ok(&key, &m, "question.answer", a.clone()).await;
    assert!(codes_of(&r).contains(&"hold_needs_person".to_string()), "{r}");
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        (v["state"].as_str(), v["proposal"].is_null()),
        (Some("rueckfrage"), true),
        "{v}"
    );
    let (s, r) = i.cmd(&key, &m, "question.withdraw", json!({ "question_id": q })).await;
    refused(s, &r);
    for category in ["software_eu", "ohne_steuerausweis"] {
        let x = json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "rows": [{ "category": category, "netto": "20.00", "steuersatz": "0" }] } });
        let (s, r) = i.cmd(&key, &m, "buchung.record", x).await;
        refused(s, &r);
    }
    i.ok(&t, &m, "question.answer", a).await;
    // A Regel of a person for the issuer.
    let b = read("NP-5", "Beispiel Regel", &eu).await;
    i.ok(&t, &m, "buchung.record", capture(&i.vorgang(&t, &m, &b).await))
        .await;
    i.zustellen().await;
    let d = i
        .q(&t, &m, "rule.draft_from_case", json!({ "case_id": b["case_id"] }))
        .await;
    let rule = i.ok(&t, &m, "rule.create", json!({ "rule": d["rule"] })).await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": rule["rule_id"] }))
        .await;
    let b = read("NP-6", "Beispiel Regel", &eu).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(v["state"], "gebucht", "number and address agree: {v}");
    let mut against = eu.clone();
    (against["issuer_country"], against["aussteller_anschrift"]) = (json!("DE"), json!("Musterweg 1, 20095 Hamburg"));
    let b = read("NP-7", "Beispiel Regel", &against).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        v["state"] != "gebucht" && v["buchungen"].as_array().unwrap().is_empty(),
        "{v}"
    );
    i.ende().await;
}

/// An earlier answer about the seat is taken only when the Beleg shows no sign (a note on the
/// recipient's liability is one), it preselects nothing and can be called wrong; against a printed
/// state every answer is offered (kb, Regel 6 of "wer schuldet sie", Regel 1 of "Keine deutsche Steuer").
#[tokio::test]
async fn slow_a_kept_seat_narrows_and_never_proposes() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("gehaltener-sitz@example.com").await;
    for (name, seat) in [("Beispiel Inland", "inland"), ("Beispiel Ausland", "eu")] {
        let mut db = i.admin().await;
        sqlx::query("insert into geschaeftspartner (mandant_id, id, rollen, name, land, sitz, erstellt_am, seat_chosen) values ($1, $2, array['lieferant'], $3, '', $4, now(), true)")
            .bind(m.parse::<Uuid>().unwrap())
            .bind(Uuid::new_v4())
            .bind(name)
            .bind(seat)
            .execute(&mut db)
            .await
            .unwrap();
    }
    i.entscheidung.danach(antwort(&[("ohne_steuerausweis", 0.95)]));
    let port = i.entscheidung.gefragt().len();
    let read = async |n: &str, issuer: &str, signs: Value, note: bool| {
        let mut x = without_german_tax(n, issuer, "Copywriting", "60.00", signs);
        if note {
            x["reverse_charge_note"] = json!({ "wert": true, "zustand": "gelesen" });
        }
        let b = i.beleg_gelesen(&t, &m, n, x).await;
        i.vorgang(&t, &m, &b).await
    };
    let v = read("SK-1", "Beispiel Inland", json!({}), false).await;
    let a = offered(&v);
    assert!(
        v["state"] == "rueckfrage"
            && v["questions"][0]["proposal"].is_null()
            && a.contains(&"seat_change".to_string())
            && a.contains(&"ohne_steuerausweis".to_string())
            && !a.contains(&"software_eu".to_string()),
        "{v}"
    );
    // The note is a sign against it: every answer.
    for v in [
        read("SK-2", "Beispiel Inland", json!({}), true).await,
        read("SK-3", "Beispiel Ausland", json!({ "issuer_country": "US" }), false).await,
    ] {
        let a = offered(&v);
        assert!(
            ["software_eu", "software_drittland", "ohne_steuerausweis"]
                .iter()
                .all(|x| a.contains(&x.to_string())),
            "{v}"
        );
    }
    assert_eq!(i.entscheidung.gefragt().len(), port);
    // German tax shown and an address abroad: the address may be called wrong (Regel 1).
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let x = no_day(
        "SK-4",
        json!({ "leistungsdatum": f("2026-03-30"), "issuer_country": f("AT") }),
    );
    let b = i
        .beleg_mit(&t, &m, "SK-4", x, flags(&["tax_shown_without_basis"]))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let a = offered(&v);
    assert!(
        a.contains(&"seat_change".to_string()) && !a.contains(&"issuer_owes".to_string()),
        "{v}"
    );
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": v["questions"][0]["question_id"], "answer": "seat_change" }),
    )
    .await;
    let a = offered(&i.vorgang(&t, &m, &b).await);
    assert!(a.contains(&"issuer_owes".to_string()), "{a:?}");
    i.ende().await;
}

/// Money back without a correction (kb jahresabschluss/euer-und-anlage-aveuer.md, "Rückzahlung des Lieferanten nach der
/// Korrektur einer bezahlten Rechnung", 3; catalog ja-euer-035): asked which lines it is of, not counted until then; an
/// invoice of one line has nothing to ask.
#[tokio::test]
async fn slow_money_back_without_a_correction_is_asked() {
    let i = start().await;
    i.clock.set("2026-12-14T09:00:00Z".parse().unwrap());
    let (t, m) = i.natuerlich("zurueck-ohne@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false, "gewinnermittlung": "einnahmenueberschuss" })).await;
    i.ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE{}{:018}", "00", 1), "opening_balance": "10000.00", "opened_on": "2026-01-01" }))
        .await;
    i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": "zeile.6815", "wert": "52", "reason": "Angabe der Inhaberin" })).await;
    let invoice = async |nr: &str, rows: Value, gross: &str| {
        let b = i.beleg(&t, &m, nr, "0.00").await;
        let o = i.ok(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": "Papier Muster KG",
            "belegdatum": "2026-03-03", "leistungsdatum": "2026-03-03", "rechnung_erhalten_am": "2026-03-03", "rechnungsnummer": nr, "rows": rows } })).await["buchung_id"].clone();
        i.ok(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": o, "amount": gross }], "date": "2026-03-17", "weg": "bank" }),
        )
        .await;
        o
    };
    let back = async |o: &Value, tag: &str, betrag: &str| {
        let l = i.q(&t, &m, "bank_account.list", json!({})).await;
        let konto = &l["bank_accounts"][0];
        let vor: decuma_core::Betrag = konto["saldo"]["amount"].as_str().unwrap().parse().unwrap();
        let nach = vor + betrag.parse::<decuma_core::Betrag>().unwrap();
        let u = i
            .ok(&t, &m, "bank_transaction.deliver", json!({ "bank_account_id": konto["bank_account_id"],
                "opening_balance": { "amount": vor.to_string(), "date": tag }, "closing_balance": { "amount": nach.to_string(), "date": tag },
                "umsaetze": [{ "posting_date": tag, "amount": betrag, "name": "Papier Muster KG", "remittance_info": "Rueckzahlung" }] }))
            .await["bank_transaction_ids"][0]
            .clone();
        i.ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u, "posten": [o] }),
        )
        .await;
    };
    let lines = async || {
        let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
        let z = |nr: u64| {
            let mut r = e["rows"].as_array().unwrap().iter();
            r.find(|z| z["nr"] == nr)
                .map_or(String::new(), |z| z["wert"].as_str().unwrap().to_string())
        };
        let q: Vec<String> = e["questions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|q| {
                q["schluessel"]
                    .as_str()
                    .filter(|s| s.starts_with("return."))
                    .map(str::to_string)
            })
            .collect();
        (z(52), z(58), q)
    };
    let einzeln = invoice(
        "ZO-1",
        json!([{ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19" }]),
        "119.00",
    )
    .await;
    back(&einzeln, "2026-05-10", "119.00").await;
    let (z52, z58, q) = lines().await;
    assert_eq!((z52.as_str(), z58.as_str(), q.len()), ("0.00", "0.00", 0));
    let zwei = invoice(
        "ZO-2",
        json!([{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }, { "category": "buerobedarf", "netto": "1000.00", "steuersatz": "7" }]),
        "2260.00",
    )
    .await;
    back(&zwei, "2026-05-11", "214.00").await;
    let (z52, z58, q) = lines().await;
    assert_eq!((z52.as_str(), z58.as_str(), q.len()), ("2000.00", "260.00", 1), "{q:?}");
    let answer = async |wert: &str| {
        i.cmd(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": q[0], "wert": wert, "reason": "Angabe der Inhaberin" })).await
    };
    let (s, r) = answer("VST_7").await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(lines().await, ("1800.00".into(), "246.00".into(), vec![]));
    // The payment itself came back (failed, or paid twice): all lines in proportion.
    answer("payment").await;
    assert_eq!(lines().await, ("1810.62".into(), "235.38".into(), vec![]));
    i.ende().await;
}

// A Belegdatum read two ways with different periods of a § 13b tax, on every path of the case (kb
// buchfuehrung/belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht festlegt",
// Nummer 5): beside a question of the reader, booked or corrected with a day, answered by a program.
async fn date_setup(i: &I, mail: &str) -> (String, String) {
    let (t, m) = i.gmbh(mail).await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    (t, m)
}

/// Supply 28.02.2026, Belegdatum 02.03. or 03.02.: March or February.
fn us_hosting_read_two_ways(n: &str) -> Value {
    let mut f = without_german_tax(
        n,
        "Beispiel Hosting",
        "Hosting",
        "100.00",
        json!({ "issuer_country": "US", "leistungsdatum": "2026-02-28" }),
    );
    f["reverse_charge_note"] = json!({ "wert": true, "zustand": "gelesen" });
    f["belegdatum"] = json!({ "wert": "2026-03-02", "zustand": "bitte_pruefen" });
    f
}

async fn date_holds(i: &I, t: &str, m: &str, meldung: &str) -> bool {
    i.q(t, m, "filing.get", json!({ "meldung": meldung }))
        .await
        .to_string()
        .contains("date_reading_open")
}

const ISSUE_DATE: &str = "An welchem Tag wurde der Beleg ausgestellt?";

fn open_questions(v: &Value) -> Vec<Value> {
    v["questions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| q["state"] == "offen")
        .cloned()
        .collect()
}

/// The reader asks for the Kategorie: the date question stands beside it, the earlier Voranmeldung
/// is held, also after the Kategorie is answered.
#[tokio::test]
async fn slow_a_reader_question_keeps_the_date_question_and_its_hold() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-a@example.com").await;
    let b = i
        .beleg_mit(&t, &m, "LB-A", us_hosting_read_two_ways("LB-A"), json!({ "outcome": "question", "kind": "category", "field": "zeilen[0].kategorie",
            "proposed": "software_drittland", "options": [{ "key": "software_drittland", "text_de": "Software", "text_en": "Software" }] }))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let open = open_questions(&v);
    assert!(
        open.len() == 2 && open.iter().any(|q| q["question"] == ISSUE_DATE),
        "{v}"
    );
    assert!(date_holds(&i, &t, &m, "ustva-2026-02").await, "{v}");
    let q = open.iter().find(|q| q["question"] != ISSUE_DATE).unwrap();
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "software_drittland" }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        open_questions(&v).iter().any(|q| q["question"] == ISSUE_DATE)
            && v["state"] == "rueckfrage"
            && v["proposal"]["erfassung"]["belegdaten"]["belegdatum"].is_null(),
        "{v}"
    );
    assert!(
        date_holds(&i, &t, &m, "ustva-2026-02").await,
        "Voranmeldung 2026-02 not held while the date is open: {v}"
    );
    i.ende().await;
}

/// The person books with the day: the date question is answered by it, the hold ends.
#[tokio::test]
async fn slow_booking_with_the_day_answers_the_date_question() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-b@example.com").await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "LB-B", us_hosting_read_two_ways("LB-B")).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(date_holds(&i, &t, &m, "ustva-2026-02").await, "{v}");
    let mut e = v["proposal"]["erfassung"].clone();
    e["paid"] = json!("noch_offen");
    e["belegdaten"]["belegdatum"] = json!("2026-03-02");
    let r = i.ok(&t, &m, "buchung.record", e).await;
    assert!(!r["buchung_id"].is_null(), "{r}");
    assert_eq!(i.kz(&t, &m, "ustva-2026-03", "84").await, Some("100".into()));
    let v = i.vorgang(&t, &m, &b).await;
    assert!(open_questions(&v).is_empty(), "{v}");
    assert!(
        !date_holds(&i, &t, &m, "ustva-2026-02").await,
        "the booked Beleg still holds Voranmeldung 2026-02"
    );
    i.ende().await;
}

/// A correction of the Belegdaten that states the day answers the date question as the person's.
#[tokio::test]
async fn slow_a_correction_with_the_day_answers_the_date_question() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-d@example.com").await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "LB-D", us_hosting_read_two_ways("LB-D")).await;
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": { "belegdatum": "2026-02-03" } }),
    )
    .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        open_questions(&v).is_empty() && v["proposal"]["erfassung"]["belegdaten"]["belegdatum"] == "2026-02-03",
        "{v}"
    );
    assert!(!date_holds(&i, &t, &m, "ustva-2026-02").await, "{v}");
    i.ende().await;
}

/// A program (an agent that may book alone) neither answers the date question nor books past it
/// (kb table "Wer löst auf": the answer of a person).
#[tokio::test]
async fn slow_a_program_cannot_pick_a_reading() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-c@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "LB-C", us_hosting_read_two_ways("LB-C")).await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open_questions(&v)
        .into_iter()
        .find(|q| q["question"] == ISSUE_DATE)
        .unwrap();
    let r = i
        .exec_als(
            agent.clone(),
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "2026-02-03" }),
        )
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        r.is_err() && v["proposal"]["erfassung"]["belegdaten"]["belegdatum"].is_null(),
        "a program chose the reading 2026-02-03: {r:?} {v}"
    );
    let mut e = v["proposal"]["erfassung"].clone();
    e["paid"] = json!("noch_offen");
    e["belegdaten"]["belegdatum"] = json!("2026-02-03");
    let r = i.exec_als(agent, &m, "buchung.record", e).await;
    assert!(r.is_err(), "a program booked past the date question: {r:?}");
    i.ende().await;
}

/// A program does not withdraw the date question to book with a reading of its choice.
#[tokio::test]
async fn slow_a_program_cannot_withdraw_the_date_question() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-e@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "LB-E", us_hosting_read_two_ways("LB-E")).await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open_questions(&v)
        .into_iter()
        .find(|q| q["question"] == ISSUE_DATE)
        .unwrap();
    let w = i
        .exec_als(
            agent.clone(),
            &m,
            "question.withdraw",
            json!({ "question_id": q["question_id"] }),
        )
        .await;
    let mut e = v["proposal"]["erfassung"].clone();
    e["paid"] = json!("noch_offen");
    e["belegdaten"]["belegdatum"] = json!("2026-02-03");
    let r = i.exec_als(agent, &m, "buchung.record", e).await;
    assert!(
        w.is_err() && r.is_err() && i.kz(&t, &m, "ustva-2026-02", "84").await.is_none(),
        "a program booked past the date question: {w:?} {r:?}"
    );
    i.ende().await;
}

/// A program does not book the case as an Eigenbeleg (the case, no Beleg) past the date question:
/// the question stays open and the Voranmeldung held.
#[tokio::test]
async fn slow_a_program_cannot_book_the_case_as_eigenbeleg_past_the_date_question() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-f@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "LB-F", us_hosting_read_two_ways("LB-F")).await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    e["paid"] = json!("noch_offen");
    e["belegdaten"]["belegdatum"] = json!("2026-02-03");
    e.as_object_mut().unwrap().remove("beleg_id");
    e["case_id"] = b["case_id"].clone();
    e["eigenbeleg"] = json!({ "rationale": "Beleg verloren", "empfaenger": "Beispiel Hosting", "zweck": "Hosting" });
    let r = i.exec_als(agent, &m, "buchung.record", e).await;
    assert!(
        r.is_err() && date_holds(&i, &t, &m, "ustva-2026-02").await,
        "a program booked the case past the date question: {r:?}"
    );
    i.ende().await;
}

/// An invoice without a Belegdatum: a program does not state its day either.
#[tokio::test]
async fn slow_a_program_cannot_give_the_missing_belegdatum() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-g@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let mut f = us_hosting_read_two_ways("LB-G");
    f.as_object_mut().unwrap().remove("belegdatum");
    let b = i.beleg_gelesen(&t, &m, "LB-G", f).await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open_questions(&v)
        .into_iter()
        .find(|q| q["question"] == ISSUE_DATE)
        .unwrap_or_else(|| panic!("no date question: {v}"));
    let r = i
        .exec_als(
            agent,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "2026-02-03" }),
        )
        .await;
    assert!(r.is_err(), "a program gave the Belegdatum: {r:?}");
    i.ende().await;
}

const DATE_GUARD: &str = "a date of this Beleg is in doubt";

/// A program books no other way past the date question either: not through the Kasse, a
/// Bankumsatz or a posting by hand (one guard where every booking passes).
#[tokio::test]
async fn slow_a_program_cannot_book_through_the_kasse_past_the_date_question() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-h@example.com").await;
    let kasse = i
        .ok(
            &t,
            &m,
            "cash_box.create",
            json!({ "name": "Kasse", "anfangsbestand": "1000.00", "opened_on": "2026-01-01" }),
        )
        .await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "LB-H", us_hosting_read_two_ways("LB-H")).await;
    let v = i.vorgang(&t, &m, &b).await;
    let mut e = v["proposal"]["erfassung"].clone();
    e["belegdaten"]["belegdatum"] = json!("2026-02-03");
    e.as_object_mut().unwrap().remove("paid");
    let r = i
        .exec_als(
            agent,
            &m,
            "cash_book.enter",
            json!({ "kasse_id": kasse["kasse_id"], "kind": "betriebsausgabe", "date": "2026-03-05", "erfassung": e }),
        )
        .await;
    assert!(
        r.as_ref()
            .is_err_and(|e| e.code == decuma_commands::Code::NeedsHuman && e.message.contains(DATE_GUARD))
            && i.kz(&t, &m, "ustva-2026-02", "84").await.is_none(),
        "{r:?}"
    );
    i.ende().await;
}

#[tokio::test]
async fn a_program_cannot_book_through_a_bankumsatz_past_the_date_question() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-i@example.com").await;
    let konto = i
        .ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 9), "opening_balance": "1000.00", "opened_on": "2026-01-01" }))
        .await;
    let u = i
        .ok(&t, &m, "bank_transaction.deliver", json!({ "bank_account_id": konto["bank_account_id"],
            "opening_balance": { "amount": "1000.00", "date": "2026-03-20" }, "closing_balance": { "amount": "881.00", "date": "2026-03-20" },
            "umsaetze": [{ "posting_date": "2026-03-20", "amount": "-119.00", "name": "Energie Muster AG", "remittance_info": "LB-I" }] }))
        .await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    // A domestic invoice with Vorsteuer: 02.03. or 03.02. after a supply on 28.02., March or
    // February; asked, nothing held.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
    let mut f = complete_invoice("LB-I", "Papier", "100.00", None);
    f["belegdatum"] = json!({ "wert": "2026-03-02", "zustand": "bitte_pruefen" });
    f["leistungsdatum"] = json!({ "wert": "2026-02-28", "zustand": "gelesen" });
    let b = i.beleg_gelesen(&t, &m, "LB-I", f).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(open_questions(&v).iter().any(|q| q["question"] == ISSUE_DATE), "{v}");
    let erf = json!({ "beleg_id": b["beleg_id"], "belegdaten": { "belegart": "rechnung", "issuer": "Energie Muster AG",
        "belegdatum": "2026-02-03", "leistungsdatum": "2026-02-28", "rechnung_erhalten_am": "2026-03-05", "rechnungsnummer": "LB-I",
        "rows": [{ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19" }] } });
    let assign = json!({ "bank_transaction_id": u["bank_transaction_ids"][0], "erfassung": erf });
    let r = i.exec_als(agent, &m, "bank_transaction.assign", assign.clone()).await;
    assert!(
        r.as_ref()
            .is_err_and(|e| e.code == decuma_commands::Code::NeedsHuman && e.message.contains(DATE_GUARD))
            && i.kz(&t, &m, "ustva-2026-02", "66").await.is_none(),
        "{r:?}"
    );
    // A person books the same with the day: booked, the question answered by it.
    let r = i.ok(&t, &m, "bank_transaction.assign", assign).await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        !r["buchung_id"].is_null() && !open_questions(&v).iter().any(|q| q["question"] == ISSUE_DATE),
        "{r} {v}"
    );
    i.ende().await;
}

#[tokio::test]
async fn slow_a_program_cannot_post_the_beleg_by_hand_past_the_date_question() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-j@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "LB-J", us_hosting_read_two_ways("LB-J")).await;
    let p = json!({ "date": "2026-02-03", "text": "Hosting", "belege": [b["beleg_id"]], "rows": [
        { "konto": "6815", "side": "debit", "amount": "100.00" }, { "konto": "1800", "side": "credit", "amount": "100.00" }] });
    let r = i.exec_als(agent, &m, "buchung.post", p).await;
    assert!(
        r.as_ref()
            .is_err_and(|e| e.code == decuma_commands::Code::NeedsHuman && e.message.contains(DATE_GUARD)),
        "{r:?}"
    );
    i.ende().await;
}

/// A date settled at the reading is not noted or warned about again when a person answers
/// another question of the case (the reader's mark stays, the step runs again).
#[tokio::test]
async fn slow_a_settled_date_is_noted_once() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-k@example.com").await;
    let mut f = us_hosting_read_two_ways("LB-K");
    f["leistungsdatum"] = json!({ "wert": "2025-12-31", "zustand": "gelesen" });
    let b = i
        .beleg_mit(&t, &m, "LB-K", f, json!({ "outcome": "question", "kind": "category", "field": "zeilen[0].kategorie",
            "proposed": "software_drittland", "options": [{ "key": "software_drittland", "text_de": "Software", "text_en": "Software" }] }))
        .await;
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert!(g.to_string().contains("angenommen"), "{g}");
    let v = i.vorgang(&t, &m, &b).await;
    let q = open_questions(&v)
        .into_iter()
        .find(|q| q.to_string().contains("software_drittland"))
        .unwrap();
    let r = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "software_drittland" }),
        )
        .await;
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert!(
        !r["warnings"].to_string().contains("date_reading_settled")
            && g.to_string().matches("angenommen, beide").count() <= 1,
        "{r} {g}"
    );
    i.ende().await;
}

/// A program does not close the case past the date question either: closing would withdraw the
/// question and end the hold of the Voranmeldung. A person may close it.
#[tokio::test]
async fn slow_a_program_cannot_close_the_case_past_the_date_question() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-l@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    i.entscheidung.danach(antwort(&[("software_drittland", 0.95)]));
    let b = i.beleg_gelesen(&t, &m, "LB-L", us_hosting_read_two_ways("LB-L")).await;
    let close = json!({ "case_id": b["case_id"], "reason": "privat" });
    let r = i
        .exec_als(agent, &m, "case.resolve_without_buchung", close.clone())
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(
        r.as_ref()
            .is_err_and(|e| e.code == decuma_commands::Code::NeedsHuman && e.message.contains(DATE_GUARD))
            && open_questions(&v).iter().any(|q| q["question"] == ISSUE_DATE)
            && date_holds(&i, &t, &m, "ustva-2026-02").await,
        "{r:?} {v}"
    );
    i.ok(&t, &m, "case.resolve_without_buchung", close).await;
    assert!(!date_holds(&i, &t, &m, "ustva-2026-02").await);
    i.ende().await;
}

/// A program's answer to the other question beside the open date question is kept; nothing is
/// booked, in neither reading's period.
#[tokio::test]
async fn slow_a_programs_answer_beside_the_date_question_books_nothing() {
    let i = start_entscheidung().await;
    let (t, m) = date_setup(&i, "lesart-m@example.com").await;
    let agent = agent_darf_buchen(&i, &t, &m).await;
    let b = i
        .beleg_mit(&t, &m, "LB-M", us_hosting_read_two_ways("LB-M"), json!({ "outcome": "question", "kind": "category", "field": "zeilen[0].kategorie",
            "proposed": "software_drittland", "options": [{ "key": "software_drittland", "text_de": "Software", "text_en": "Software" }] }))
        .await;
    let v = i.vorgang(&t, &m, &b).await;
    let q = open_questions(&v)
        .into_iter()
        .find(|q| q.to_string().contains("software_drittland"))
        .unwrap();
    let r = i
        .exec_als(
            agent,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "software_drittland" }),
        )
        .await;
    assert!(
        r.as_ref().is_ok_and(|x| x["buchung_id"].is_null())
            && i.kz(&t, &m, "ustva-2026-02", "84").await.is_none()
            && i.kz(&t, &m, "ustva-2026-03", "84").await.is_none(),
        "{r:?}"
    );
    i.ende().await;
}

/// Review red tests, delta 2 (rev-settle2).
#[tokio::test]
async fn slow_review_settle2_red() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("rev-settle2@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Buchen", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = Actor::ApiSchluessel {
        id: key["id"].as_str().unwrap().parse().unwrap(),
    };
    let open = async |b: &Value| -> Vec<String> {
        let v = i.vorgang(&t, &m, b).await;
        let mut k: Vec<String> = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|q| q["state"] == "offen")
            .map(|q| q["kind"].as_str().unwrap().to_string())
            .collect();
        k.sort();
        k
    };
    let invoice = |n: &str, recipient: &str, kategorie: &str| {
        let mut f = complete_invoice(n, "Leistung", "240.00", Some(kategorie));
        f["empfaenger"] = json!({ "wert": recipient, "zustand": "gelesen" });
        f
    };
    // A capture that does not state the recipient (field omitted).
    let capture = |b: &Value, n: &str, kategorie: &str| {
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": n,
            "rows": [{ "category": kategorie, "netto": "240.00", "steuersatz": if kategorie == "bewirtung" { "7" } else { "19" } }] } })
    };
    let other = json!({ "outcome": "question", "kind": "other_recipient" });
    let mut failures: Vec<String> = vec![];

    // A1: the reading asked for the recipient (invoice made out to someone else). A capture by an
    // API key that omits the recipient books with Vorsteuer and must not withdraw the question
    // (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Falscher oder ungenauer Rechnungsempfänger").
    for (n, kat) in [("RV2-1", "buerobedarf"), ("RV2-2", "bewirtung")] {
        let b = i
            .beleg_mit(&t, &m, n, invoice(n, "Erika Beispiel", kat), other.clone())
            .await;
        if open(&b).await != ["empfaenger_weicht_ab"] {
            failures.push(format!("A1 setup {n}: {:?}", open(&b).await));
            continue;
        }
        let mut c = capture(&b, n, kat);
        if kat == "bewirtung" {
            c["bewirtung"] = json!({ "occasion": "Projektbesprechung", "participants": ["Erika Muster"] });
        }
        let r = i.exec_als(key.clone(), &m, "buchung.record", c).await;
        eprintln!("A1 {n}: {r:?} open={:?}", open(&b).await);
        match r {
            Ok(r) if r["buchung_id"].is_string() && !open(&b).await.contains(&"empfaenger_weicht_ab".to_string()) => {
                failures.push(format!(
                    "A1 {n} ({kat}): a capture without the recipient booked and withdrew empfaenger_weicht_ab"
                ))
            }
            _ => {}
        }
    }

    // A2: the repair marks the latest Buchung of the case; a payment linking the Beleg is later than
    // the booking. A Storno of the booking must reopen what the repair withdrew.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let k = i.beleg_ohne_kategorie(&t, &m, "RV2-3").await;
    let mut c = capture(&k, "RV2-3", "buerobedarf");
    c["belegdaten"]["rows"] = json!([{ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19" }]);
    let g = i.ok(&t, &m, "buchung.record", c).await;
    assert!(open(&k).await.is_empty());
    i.ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": g["buchung_id"], "amount": "119.00" }], "date": "2026-04-10", "weg": "bank" })).await;
    // Legacy: withdrawn without a mark, i.e. left open before every booking settled it.
    let mut db = i.admin().await;
    sqlx::query("update rueckfrage set zustand = 'offen', beantwortet_am = null, bezug = bezug - 'withdrawn_by_buchung' - 'withdrawn_by'
                 where vorgang_id = $1::uuid and zustand = 'zurueckgezogen'")
        .bind(k["case_id"].as_str().unwrap()).execute(&mut db).await.unwrap();
    assert_eq!(open(&k).await, ["kategorie_waehlen"]);
    let count = i.q(&t, &m, "question.count_booked_open", json!({})).await;
    i.ok(&t, &m, "question.settle_booked", json!({ "digest": count["digest"] }))
        .await;
    assert!(open(&k).await.is_empty());
    let s = i
        .cmd(&t, &m, "buchung.storno", json!({ "buchung_id": g["buchung_id"] }))
        .await;
    if s.0 != 200 {
        failures.push(format!("A2 setup: storno refused {s:?}"));
    } else if open(&k).await != ["kategorie_waehlen"] {
        let v = i.vorgang(&t, &m, &k).await;
        failures.push(format!("A2: after the Storno of the booking (repair marked the payment) the case is '{}' and kategorie_waehlen stays withdrawn", v["state"]));
    }

    // A3: R4 with a valid digest: a team member with Verwalten is refused for rights, not for the payload.
    let (team, _) = i
        .mitglied(&t, &m, "rev-settle2-team@example.com", json!({ "verwalten": true }))
        .await;
    let count = i.q(&t, &m, "question.count_booked_open", json!({})).await;
    let r = i
        .cmd(
            &team,
            &m,
            "question.settle_booked",
            json!({ "digest": count["digest"] }),
        )
        .await;
    if r.0 != 403 {
        failures.push(format!("A3: team member with Verwalten and a valid digest: {r:?}"));
    }

    assert!(failures.is_empty(), "{failures:#?}");
    i.ende().await;
}

/// The repair marks the Buchung that booked the case, also when that Buchung carries no case (it
/// links the Beleg only) and a payment of it came later: a Storno of the booking reopens the question.
#[tokio::test]
async fn slow_the_repair_marks_a_booking_without_case_not_its_payment() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("settle-ohne-vorgang@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let k = i.beleg_ohne_kategorie(&t, &m, "SO-1").await;
    let open = async || -> Vec<String> {
        let v = i.vorgang(&t, &m, &k).await;
        let mut q: Vec<String> = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|q| q["state"] == "offen")
            .map(|q| q["kind"].as_str().unwrap().to_string())
            .collect();
        q.sort();
        q
    };
    assert_eq!(open().await, ["kategorie_waehlen"]);
    let g = i
        .ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-04-01", "text": "Bürobedarf", "belege": [k["beleg_id"]],
        "rows": [{ "konto": "6815", "side": "debit", "amount": "100.00", "steuerschluessel": "VST_19" },
                 { "konto": "3300", "side": "credit", "amount": "119.00" }] }),
        )
        .await;
    i.ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": g["buchung_id"], "amount": "119.00" }], "date": "2026-04-10", "weg": "bank" })).await;
    // Legacy: the booking carries no case, and its question was left open.
    let mut db = i.admin().await;
    // (Buchung is insert-only, so the trigger is off for this one statement of the set-up.)
    sqlx::query("set session_replication_role = replica")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("update buchung set vorgang_id = null where id = $1::uuid")
        .bind(g["buchung_id"].as_str().unwrap())
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("set session_replication_role = origin")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("update rueckfrage set zustand = 'offen', beantwortet_am = null, bezug = bezug - 'withdrawn_by_buchung' - 'withdrawn_by'
                 where vorgang_id = $1::uuid and zustand = 'zurueckgezogen'")
        .bind(k["case_id"].as_str().unwrap()).execute(&mut db).await.unwrap();
    assert_eq!(open().await, ["kategorie_waehlen"]);
    let count = i.q(&t, &m, "question.count_booked_open", json!({})).await;
    i.ok(&t, &m, "question.settle_booked", json!({ "digest": count["digest"] }))
        .await;
    assert!(open().await.is_empty());
    let s = i
        .cmd(&t, &m, "buchung.storno", json!({ "buchung_id": g["buchung_id"] }))
        .await;
    assert_eq!(s.0, 200, "{s:?}");
    assert_eq!(
        open().await,
        ["kategorie_waehlen"],
        "the Storno of the booking reopens what the repair withdrew"
    );
    i.ende().await;
}

// ---------- automatic booking from a confidence (D-413, ADR 0062) ----------

impl I {
    /// The provider's calibration of the Kategorie question: precision measured at `threshold`.
    fn kalibrieren(&self, threshold: f64) {
        self.entscheidung.kalibrieren(vec![decuma_ports::Calibration {
            kind: "category".into(),
            threshold,
            precision: 0.995,
            wilson_lower: 0.991,
            cases: 2400,
            version: "cal-1".into(),
        }]);
    }
    /// A complete invoice of `netto` at 19 percent whose Kategorie the port answers with `p`; its case.
    async fn sicher(&self, t: &str, m: &str, n: &str, netto: &str, p: f64) -> Value {
        self.sicher_mit(t, m, n, complete_invoice(n, "Bürobedarf und Papier", netto, None), p)
            .await
    }
    async fn sicher_mit(&self, t: &str, m: &str, n: &str, felder: Value, p: f64) -> Value {
        self.entscheidung
            .danach(antwort(&[("buerobedarf", p), ("telefon_internet", 1.0 - p)]));
        let b = self.beleg_gelesen(t, m, n, felder).await;
        self.vorgang(t, m, &b).await
    }
    async fn auto_gebucht(&self) -> Vec<Value> {
        sqlx::query_scalar("select payload from event where type = 'case.booked_automatically' order by seq")
            .fetch_all(&mut self.admin().await)
            .await
            .unwrap()
    }
}

fn gebucht(v: &Value) -> bool {
    !v["buchungen"].as_array().unwrap().is_empty()
}

/// D-413 (2), (5): a read case with a Beleg whose every line the decision port answered at or above the
/// threshold calibrated for the question kind, the invoice check ok, is booked alone as proposed,
/// with its evidence (basis autopilot_confidence; per question the options, probabilities, threshold,
/// check, calibration and versions); a Storno reverses it and the case is not booked alone again.
#[tokio::test]
async fn slow_a_confident_case_books_alone_with_its_evidence_and_a_storno_reverses_it() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("auto-1@example.com").await;
    i.kalibrieren(0.9);
    let v = i.sicher(&t, &m, "A-1", "100.00", 0.97).await;
    assert!(gebucht(&v), "{v}");
    assert_eq!(v["posted_by"]["kind"], "system", "{v}");
    let e = i.auto_gebucht().await;
    assert_eq!(e.len(), 1, "{e:?}");
    let e = &e[0];
    assert_eq!(
        (e["basis"].as_str(), &e["case_id"]),
        (Some("autopilot_confidence"), &v["case_id"])
    );
    assert_eq!(e["amount"], "119.00");
    let q = &e["questions"][0];
    assert_eq!(
        (
            q["kind"].as_str(),
            q["answer"].as_str(),
            q["confidence"].as_f64(),
            q["threshold"].as_f64()
        ),
        (Some("category"), Some("buerobedarf"), Some(0.97), Some(0.9)),
        "{e}"
    );
    assert_eq!(q["check"], "in_closed_set", "{e}");
    assert_eq!(q["probabilities"]["buerobedarf"], 0.97);
    assert!(
        q["options"].as_array().unwrap().iter().any(|o| o == "buerobedarf"),
        "{e}"
    );
    assert_eq!(q["calibration"]["version"], "cal-1");
    assert!(q["port_answer_id"].is_string() && q["port_version"].is_string(), "{e}");
    let buchung = v["buchungen"][0]["buchung_id"].clone();
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": buchung })).await;
    i.zustellen().await;
    let v = i.vorgang(&t, &m, &json!({ "case_id": v["case_id"] })).await;
    assert_eq!(v["state"], "vorgeschlagen", "{v}");
    assert_eq!(i.auto_gebucht().await.len(), 1, "booked alone once");
    i.ende().await;
}

/// D-413 (2), (8): the threshold is the calibrated one of the question kind unless the Inhaber set his
/// own (per kind, or a default); below it, or switched off, the case waits as a proposal. Without a
/// calibration and a threshold of the Inhaber nothing books alone (the decision port test above).
#[tokio::test]
async fn slow_the_threshold_is_calibrated_per_kind_and_the_inhaber_may_set_his_own() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("auto-2@example.com").await;
    i.kalibrieren(0.95);
    let v = i.sicher(&t, &m, "A-1", "100.00", 0.93).await;
    assert!(!gebucht(&v) && v["state"] == "vorgeschlagen", "{v}");
    let g = i.q(&t, &m, "auto_booking.get", json!({})).await;
    assert_eq!(g["enabled"], true, "on for a new Mandant: {g}");
    let k = &g["kinds"][0];
    assert_eq!(
        (k["kind"].as_str(), k["threshold"].as_f64()),
        (Some("category"), Some(0.95)),
        "{g}"
    );
    assert_eq!(
        (
            k["calibration"]["precision"].as_f64(),
            k["calibration"]["wilson_lower"].as_f64(),
            k["calibration"]["cases"].as_u64()
        ),
        (Some(0.995), Some(0.991), Some(2400)),
        "{g}"
    );
    let g = i
        .ok(
            &t,
            &m,
            "auto_booking.set",
            json!({ "enabled": true, "thresholds": { "category": 0.9 } }),
        )
        .await;
    assert_eq!(g["kinds"][0]["threshold"], 0.9, "{g}");
    assert!(
        g["changed_by"].is_string() && g["changed_at"].is_string(),
        "logged with person and time: {g}"
    );
    assert!(gebucht(&i.sicher(&t, &m, "A-2", "100.00", 0.93).await));
    i.ok(
        &t,
        &m,
        "auto_booking.set",
        json!({ "enabled": true, "default_threshold": 0.99 }),
    )
    .await;
    assert!(
        !gebucht(&i.sicher(&t, &m, "A-3", "100.00", 0.97).await),
        "the default over the calibration"
    );
    i.ok(&t, &m, "auto_booking.set", json!({ "enabled": false })).await;
    assert!(!gebucht(&i.sicher(&t, &m, "A-4", "100.00", 0.999).await), "off");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "auto_booking.set",
            json!({ "enabled": true, "thresholds": { "category": 1.5 } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "auto_booking.set",
            json!({ "enabled": true, "thresholds": { "unknown": 0.9 } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ende().await;
}

/// D-413 (3), (4): above the amount limit of the Mandant (the delegation's, null: none), without the
/// invoice data a Vorsteuer needs, with a field to check or a mark of the reading, the case waits.
#[tokio::test]
async fn slow_above_the_limit_without_invoice_data_or_with_a_doubt_the_case_waits() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("auto-3@example.com").await;
    i.kalibrieren(0.9);
    let limit = |l: Value| json!({ "amount_limit": l, "correction_keeps_release": true });
    i.ok(&t, &m, "delegation.set_major_decisions", limit(json!("100.00")))
        .await;
    let v = i.sicher(&t, &m, "A-1", "100.00", 0.97).await;
    assert!(
        !gebucht(&v) && v["state"] == "vorgeschlagen",
        "119.00 above 100.00: {v}"
    );
    i.ok(&t, &m, "delegation.set_major_decisions", limit(Value::Null)).await;
    assert!(gebucht(&i.sicher(&t, &m, "A-2", "100.00", 0.97).await), "no limit");
    // Without the issuer's address (§ 33 Satz 1 Nr. 1 UStDV).
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.97)]));
    let b = i.beleg_ohne_kategorie(&t, &m, "A-3").await;
    let v = i.vorgang(&t, &m, &b).await;
    assert!(!gebucht(&v) && v["state"] == "vorgeschlagen", "{v}");
    let mut f = complete_invoice("A-4", "Bürobedarf und Papier", "100.00", None);
    f["rechnungsnummer"]["zustand"] = json!("bitte_pruefen");
    let v = i.sicher_mit(&t, &m, "A-4", f, 0.97).await;
    assert!(!gebucht(&v), "a field to check: {v}");
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(pdf("A-5")));
    i.fake
        .outcome(&hash, serde_json::from_value(flags(&["already_paid"])).unwrap());
    let v = i
        .sicher_mit(
            &t,
            &m,
            "A-5",
            complete_invoice("A-5", "Bürobedarf und Papier", "100.00", None),
            0.97,
        )
        .await;
    assert!(!gebucht(&v), "a mark of the reading: {v}");
    assert_eq!(i.auto_gebucht().await.len(), 1);
    i.ende().await;
}

/// D-413 (1), (8): only the Inhaber in person sets it (a team member with Verwalten and a key are
/// refused); a setting holds only while its author is Inhaber; nobody but the installation books
/// a case alone, so no caller can claim a confidence.
#[tokio::test]
async fn only_the_inhaber_sets_it_and_it_holds_only_while_he_is_inhaber() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("auto-4@example.com").await;
    i.kalibrieren(0.9);
    let (tm, z) = i
        .mitglied(&t, &m, "auto-4-team@example.com", json!({ "verwalten": true }))
        .await;
    let an = json!({ "enabled": true, "thresholds": { "category": 0.9 } });
    let (s, r) = i.cmd(&tm, &m, "auto_booking.set", an.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Skript", "approval_classes": ["ledger_write", "decision"] }),
        )
        .await;
    let key = key["token"].as_str().unwrap().to_string();
    let (s, r) = i.cmd(&key, &m, "auto_booking.set", an.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let v = i.sicher(&t, &m, "A-1", "100.00", 0.5).await;
    let (s, r) = i
        .cmd(&key, &m, "case.book_automatically", json!({ "case_id": v["case_id"] }))
        .await;
    assert_eq!(s, 403, "{r}");
    let (s, r) = i
        .cmd(&t, &m, "case.book_automatically", json!({ "case_id": v["case_id"] }))
        .await;
    assert_eq!(s, 403, "{r}");
    i.ok(&t, &m, "auto_booking.set", an).await;
    let mut db = i.admin().await;
    sqlx::query("update mandant set inhaber_account_id = (select mitglied from zugriff where id = $1::uuid) where mandant_id = $2::uuid")
        .bind(&z)
        .bind(&m)
        .execute(&mut db)
        .await
        .unwrap();
    let v = i.sicher(&tm, &m, "A-2", "100.00", 0.97).await;
    assert!(!gebucht(&v), "set by somebody who is no longer Inhaber: {v}");
    assert_eq!(i.q(&tm, &m, "auto_booking.get", json!({})).await["enabled"], false);
    i.ende().await;
}

/// D-413 (6): question.groups gives the confidence of a proposal from the decision port's stored answer.
#[tokio::test]
async fn slow_question_groups_gives_the_confidence_of_the_ports_stored_answer() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("auto-6@example.com").await;
    i.entscheidung
        .danach(antwort(&[("buerobedarf", 0.6), ("telefon_internet", 0.3)]));
    let b = i.beleg_ohne_kategorie(&t, &m, "A-1").await;
    let g = i.q(&t, &m, "question.groups", json!({})).await;
    let o = g["open"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["case_id"] == b["case_id"])
        .unwrap();
    assert_eq!(
        (o["proposal"].as_str(), o["confidence"].as_f64()),
        (Some("buerobedarf"), Some(0.6)),
        "{o}"
    );
    i.ende().await;
}

// ---------- review (rev-auto) ----------

/// Review (D-413 (1); brief MIGRATIONS 2026-11-30): migration 0176 as it runs, as the owner (no
/// superuser, forced row-level security), leaves a Mandant there before off: without a row it is
/// off; only mandant.create writes the on row of a new Mandant.
#[tokio::test]
async fn slow_review_the_backfill_switches_existing_mandanten_off_as_the_owner() {
    let i = start().await;
    let (t, m) = i.gmbh("rev-auto-mig@example.com").await;
    assert_eq!(
        i.q(&t, &m, "auto_booking.get", json!({})).await["enabled"],
        true,
        "a new Mandant is on"
    );
    // The state before the migration: no table.
    sqlx::query("drop table auto_booking_setting")
        .execute(&mut i.admin().await)
        .await
        .unwrap();
    let mut owner = sqlx::PgConnection::connect_with(&i.db.owner).await.unwrap();
    let bypasses: bool =
        sqlx::query_scalar("select rolsuper or rolbypassrls from pg_roles where rolname = current_user")
            .fetch_one(&mut owner)
            .await
            .unwrap();
    assert!(!bypasses, "the owner role must not bypass row-level security");
    let sql = include_str!("../../decuma-store/migrations/0176_auto_booking.sql");
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut owner)
        .await
        .unwrap();
    let g = i.q(&t, &m, "auto_booking.get", json!({})).await;
    assert_eq!(
        g["enabled"], false,
        "an existing Mandant stays on after the migration: {g}"
    );
    i.ende().await;
}

/// Review (D-413 (2)): the threshold calibrated for a kind is precision first, a Wilson lower bound of
/// at least 99 %. A calibration the provider measured at 60 % does not let a case book alone.
#[tokio::test]
async fn slow_review_a_calibration_below_the_precision_first_rule_books_nothing() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("rev-auto-cal@example.com").await;
    i.entscheidung.kalibrieren(vec![decuma_ports::Calibration {
        kind: "category".into(),
        threshold: 0.5,
        precision: 0.6,
        wilson_lower: 0.55,
        cases: 40,
        version: "cal-weak".into(),
    }]);
    let v = i.sicher(&t, &m, "W-1", "100.00", 0.97).await;
    assert!(
        !gebucht(&v),
        "booked alone on a calibration measured at 60 % precision: {v}"
    );
    i.ende().await;
}

/// Review (D-413 (4)): a narrowing of the Freigaberichtlinie by the Mandant beats every basis. With
/// the cell Agent / Buchungen set to "fragt nach", nothing books alone.
#[tokio::test]
async fn slow_review_the_mandants_narrowing_of_the_policy_stops_automatic_booking() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("rev-auto-cell@example.com").await;
    i.kalibrieren(0.9);
    let cell = json!({ "approval_class": "ledger_write", "column": "agent", "entscheidung": "fragt_nach" });
    i.ok(&t, &m, "approval_policy.set_cell", cell).await;
    let v = i.sicher(&t, &m, "N-1", "100.00", 0.97).await;
    assert!(!gebucht(&v), "booked alone although Buchungen of the Agent ask: {v}");
    i.ende().await;
}

/// Review (Delta 1, amount source): a Beleg in another currency has no amount known in euro, so a
/// delegated decision on its case counts as major. A bank line linked to that case (a partial
/// payment, here 10.00 of an invoice over USD 50,000) does not make it a small decision.
#[tokio::test]
async fn slow_review_a_foreign_currency_beleg_is_not_counted_at_its_partial_payment() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("rev-auto-fx@example.com").await;
    let f = |w: &str| json!({ "wert": w, "zustand": "gelesen" });
    let felder = json!({
        "belegart": f("rechnung"), "aussteller": f("Energie Muster AG"), "belegdatum": f("2026-04-01"),
        "leistungsdatum": f("2026-04-01"), "rechnungsnummer": f("FX-1"), "brutto": f("50000.00"),
        "waehrung": f("USD"), "leistung": f("Bürobedarf und Papier"),
        "zeilen": [{ "netto": f("50000.00"), "steuersatz": f("0"), "steuer": f("0.00"), "brutto": f("50000.00") }],
    });
    let b = i.beleg_gelesen(&t, &m, "FX-1", felder).await;
    let v = i.vorgang(&t, &m, &b).await;
    let bank = i
        .ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE{}{:018}", "00", 7), "opening_balance": "10000.00", "opened_on": "2026-01-01" }))
        .await["bank_account_id"]
        .clone();
    let u = i.umsatz(&t, &m, &bank, "-10.00", "9990.00").await;
    let u: Uuid = u.as_str().unwrap().parse().unwrap();
    let case: Uuid = v["case_id"].as_str().unwrap().parse().unwrap();
    sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) select mandant_id, $1, $2 from vorgang where id = $2")
        .bind(u)
        .bind(case)
        .execute(&mut i.admin().await)
        .await
        .unwrap();
    let g = i.q(&t, &m, "question.groups", json!({})).await;
    let open: Vec<&Value> = g["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["case_id"] == v["case_id"])
        .collect();
    assert!(!open.is_empty(), "an open question on the case: {g}");
    for o in open {
        assert_eq!(
            o["amount"],
            Value::Null,
            "not known in euro, not the partial payment: {o}"
        );
    }
    i.ende().await;
}
