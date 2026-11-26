//! Work 1 (#125): Team and Zugriffe, Regeln, Freigaberichtlinie with conditions, webhooks,
//! the Kanal e-mail, notifications. One test per backend acceptance criterion plus the security
//! guards, against a local instance with the mail sink, a local HTTP sink and the clock set; no
//! network. Needs DECUMA_DEV_POSTGRES_URL.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};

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

const PASSWORT: &str = "Muster-Passwort-4711";

static LOG: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();

struct Buf(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn server_log() -> Arc<Mutex<Vec<u8>>> {
    LOG.get_or_init(|| {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let b = buf.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || Buf(b.clone()))
            .init();
        buf
    })
    .clone()
}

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
    geheimnisse: Mutex<std::collections::HashMap<String, String>>,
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
        geheimnisse: Default::default(),
    }
}

fn pdf(text: &str) -> Vec<u8> {
    format!("%PDF-1.4\n% {text}\n%%EOF\n").into_bytes()
}

fn codes(r: &Value) -> Vec<String> {
    r["warnungen"]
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
        let (s, r) = self.cmd(t, m, name, p).await;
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
                "sitzung.anmelden",
                json!({ "email": email, "passwort": PASSWORT, "code": self.code(email) }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        r["token"].as_str().unwrap().into()
    }
    /// The current code of the second factor, if the Account has it.
    fn code(&self, email: &str) -> Option<String> {
        let g = self.geheimnisse.lock().unwrap().get(email).cloned()?;
        decuma_mandant::totp_code(&g, self.clock.now())
    }
    /// Switches the second factor on, as critical Commands need it.
    async fn faktor(&self, email: &str, token: &str) {
        let g = decuma_server::zweiter_faktor_einschalten(&self.app, token, PASSWORT)
            .await
            .unwrap();
        self.geheimnisse.lock().unwrap().insert(email.into(), g);
    }
    async fn account(&self, email: &str) -> String {
        assert_eq!(
            self.anon(
                "commands",
                "account.registrieren",
                json!({ "email": email, "passwort": PASSWORT })
            )
            .await
            .0,
            200
        );
        let link = self.post_an(email).last().unwrap().link.clone().unwrap();
        let token = link.split("token=").nth(1).unwrap();
        assert_eq!(
            self.anon("commands", "account.email_bestaetigen", json!({ "token": token }))
                .await
                .0,
            200
        );
        let t = self.anmelden(email).await;
        self.faktor(email, &t).await;
        t
    }
    async fn gmbh(&self, email: &str) -> (String, String) {
        let t = self.account(email).await;
        let (s, r) = self
            .post(
                "/v1/commands/mandant.anlegen",
                &t,
                None,
                json!({ "payload": { "anzeigename": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" } }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        (t, r["mandant_id"].as_str().unwrap().into())
    }
    /// Invites `email` with `rechte` and lets the person register through the link.
    async fn mitglied(&self, t: &str, m: &str, email: &str, rechte: Value) -> (String, String) {
        let e = self
            .ok(t, m, "zugriff.einladen", json!({ "email": email, "rechte": rechte }))
            .await;
        let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
        let (s, r) = self
            .anon(
                "commands",
                "einladung.registrieren",
                json!({ "token": token, "passwort": PASSWORT }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        (self.anmelden(email).await, r["zugriff_id"].as_str().unwrap().into())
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
            .ok(t, m, "datei.ablegen", json!({ "medientyp": "application/pdf", "inhalt": base64::engine::general_purpose::STANDARD.encode(&bytes) }))
            .await;
        self.ok(t, m, "beleg.einliefern", json!({ "seiten": [d["hash"]] }))
            .await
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
    json!({ "beleg_id": b["beleg_id"], "vorgang_id": b["vorgang_id"], "bezahlt": "bank", "belegdaten": {
        "aussteller": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnungsnummer": n, "brutto": brutto,
        "zeilen": [{ "kategorie": "telefon_internet", "brutto": brutto, "steuersatz": "19" }] } })
}

// ---------- Team and Zugriffe ----------

/// An invited person accepts and works in the Mandant; a Command outside the capabilities is
/// `not_allowed` with its next step; "Nur lesen" applies on the next request and its undo restores
/// the switches; after "Zugriff entziehen" the next request is refused and the person's
/// API-Schlüssel no longer works. The invitation states are told by `einladung.lesen`.
#[tokio::test]
async fn a_team_member_works_within_the_capabilities_until_the_zugriff_ends() {
    let i = start().await;
    let (t, m) = i.gmbh("inhaber@example.com").await;
    let e = i
        .ok(
            &t,
            &m,
            "zugriff.einladen",
            json!({ "email": "TEAM@example.com", "rechte": { "verwalten": false } }),
        )
        .await;
    assert_eq!(e["per_mail"], true);
    assert!(i.post_an("team@example.com").last().unwrap().link.as_deref() == e["link"].as_str());
    let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
    let (_, info) = i.anon("queries", "einladung.lesen", json!({ "token": token })).await;
    assert_eq!(
        (info["zustand"].as_str(), info["email"].as_str()),
        (Some("offen"), Some("team@example.com"))
    );
    // Signed in with another address: refused with what to do.
    let fremd = i.account("fremd@example.com").await;
    let (s, r) = i
        .post(
            "/v1/commands/einladung.annehmen",
            &fremd,
            None,
            json!({ "payload": { "token": token } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let (s, r) = i
        .anon(
            "commands",
            "einladung.registrieren",
            json!({ "token": token, "passwort": PASSWORT }),
        )
        .await;
    assert_eq!((s, r["email_bestaetigt"].as_bool()), (200, Some(true)), "{r}");
    let (_, info) = i.anon("queries", "einladung.lesen", json!({ "token": token })).await;
    assert_eq!(info["zustand"], "angenommen");
    let z = r["zugriff_id"].as_str().unwrap().to_string();
    let tm = i.anmelden("team@example.com").await;
    i.faktor("team@example.com", &tm).await;
    let liste = i.q(&tm, "", "mandant.liste", json!({})).await;
    assert_eq!(liste["zeilen"][0]["mandant_id"], m);
    // Works in the Mandant within the capabilities.
    assert_eq!(i.cmd(&tm, &m, "datei.ablegen", json!({ "medientyp": "application/pdf", "inhalt": base64::engine::general_purpose::STANDARD.encode(pdf("T")) })).await.0, 200);
    assert_eq!(
        i.cmd(&tm, &m, "mandant.exportieren", json!({})).await.0,
        403,
        "the export of the whole Mandant holds payroll"
    );
    let (s, r) = i.cmd(&tm, &m, "stammdaten.setzen", json!({ "anzeigename": "X" })).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    assert!(
        r["detail"].as_str().unwrap().contains("Verwalten") && r["next_step"] == "Bitte den Inhaber um das Recht.",
        "{r}"
    );
    // A key needs Verwalten to create; losing Verwalten keeps the key with the remaining rights.
    let skript = json!({ "bezeichnung": "Skript", "freigabeklassen": ["ledger_write"] });
    let (s, r) = i.cmd(&tm, &m, "api_schluessel.anlegen", skript.clone()).await;
    assert_eq!(
        (s, r["code"].as_str(), r["next_step"].as_str()),
        (
            403,
            Some("not_allowed"),
            Some("Bitte den Inhaber um das Recht „Verwalten“.")
        ),
        "{r}"
    );
    let verwalten = |an: bool| json!({ "zugriff_id": z, "rechte": { "verwalten": an } });
    i.ok(&t, &m, "zugriff.rechte_setzen", verwalten(true)).await;
    let key = i.ok(&tm, &m, "api_schluessel.anlegen", skript).await;
    let key = key["token"].as_str().unwrap().to_string();
    i.ok(&t, &m, "zugriff.rechte_setzen", verwalten(false)).await;
    // Nur lesen: the next request (also of the member's key) is refused; undo restores.
    i.ok(
        &t,
        &m,
        "zugriff.nur_lesen",
        json!({ "zugriff_id": z, "nur_lesen": true }),
    )
    .await;
    let ablegen =
        json!({ "medientyp": "application/pdf", "inhalt": base64::engine::general_purpose::STANDARD.encode(pdf("U")) });
    assert_eq!(i.cmd(&tm, &m, "datei.ablegen", ablegen.clone()).await.0, 403);
    assert_eq!(i.cmd(&key, &m, "datei.ablegen", ablegen.clone()).await.0, 403);
    let zr = i
        .ok(
            &t,
            &m,
            "zugriff.nur_lesen",
            json!({ "zugriff_id": z, "nur_lesen": false }),
        )
        .await;
    assert_eq!(zr["nur_lesen"], false);
    assert_eq!(i.cmd(&tm, &m, "datei.ablegen", ablegen.clone()).await.0, 200);
    assert_eq!(
        i.cmd(&key, &m, "datei.ablegen", ablegen.clone()).await.0,
        200,
        "the key outlives Verwalten"
    );
    // Revoked: the next request answers like a Mandant that does not exist; the key is dead.
    let r = i.ok(&t, &m, "zugriff.entziehen", json!({ "zugriff_id": z })).await;
    assert_eq!(r["schluessel_widerrufen"], 1);
    let (s1, r1) = i.cmd(&tm, &m, "datei.ablegen", ablegen.clone()).await;
    let (s2, r2) = i
        .cmd(&tm, &Uuid::new_v4().to_string(), "datei.ablegen", ablegen.clone())
        .await;
    assert_eq!((s1, r1["code"].clone()), (s2, r2["code"].clone()));
    assert_eq!(i.cmd(&key, &m, "datei.ablegen", ablegen).await.0, 401);
    assert!(
        i.q(&tm, "", "mandant.liste", json!({})).await["zeilen"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let team = i.q(&t, &m, "team.liste", json!({})).await;
    assert!(
        team["zeilen"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["zustand"] == "widerrufen" && z["email"] == "team@example.com")
    );
    i.ende().await;
}

/// Over generated policies and Zugriffe: no API-Schlüssel, Regel or Agent gives a Freigabe;
/// a team member gives one only with the capability; without it `needs_human`, and "Freigabe
/// anfragen" notifies the Inhaber once.
#[tokio::test]
async fn only_a_human_of_the_mandant_gives_a_freigabe() {
    let i = start().await;
    let (t, m) = i.gmbh("frei@example.com").await;
    i.ok(&t, &m, "stammdaten.ab_setzen", json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let entry = |name: &str| i.app.exec.registry.get(name).unwrap();
    let freigeben = entry("meldung.freigeben");
    assert!(freigeben.human_inhaber_only);
    let freigabe = Uuid::new_v4();
    let (tm, z) = i
        .mitglied(&t, &m, "ohne@example.com", json!({ "verwalten": false }))
        .await;
    let payload = json!({ "meldung": "ustva-2026-03", "hash": "00", "werte": {}, "geprueft": true });
    // Every policy the data can hold: the cells of every Actor kind "darf allein".
    for spalte in ["regel", "agent", "api_schluessel", "teammitglied"] {
        for klasse in ["ledger_write", "money", "external_communication"] {
            i.ok(
                &t,
                &m,
                "freigaberichtlinie.zelle_setzen",
                json!({ "freigabeklasse": klasse, "spalte": spalte, "entscheidung": "darf_allein" }),
            )
            .await;
        }
    }
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "freigaberichtlinie.zelle_setzen",
            json!({ "freigabeklasse": "filing", "spalte": "regel", "entscheidung": "darf_allein" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (422, Some("validation")),
        "the row Übermittlung is fixed"
    );
    let key = i.ok(&t, &m, "api_schluessel.anlegen", json!({ "bezeichnung": "Alles", "freigabeklassen": ["ledger_write", "filing", "money", "external_communication"] })).await;
    let key_id: Uuid = key["id"].as_str().unwrap().parse().unwrap();
    for actor in [
        Actor::ApiSchluessel { id: key_id },
        Actor::Regel { id: freigabe },
        Actor::Agent { id: freigabe },
    ] {
        let e = i
            .exec_als(actor.clone(), &m, "meldung.freigeben", payload.clone())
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
        .exec_als(Actor::Agent { id: freigabe }, &m, "meldung.freigeben", payload.clone())
        .await
        .unwrap_err();
    assert_ne!(
        e.code,
        decuma_commands::Code::NeedsHuman,
        "the row widens the mark: {e:?}"
    );
    let e = i
        .exec_als(Actor::Regel { id: freigabe }, &m, "meldung.freigeben", payload.clone())
        .await
        .unwrap_err();
    assert_eq!(
        e.code,
        decuma_commands::Code::NeedsHuman,
        "only for the Actor kind of the row"
    );
    // A team member without the capability: needs_human with "Freigabe anfragen".
    let (s, r) = i.cmd(&tm, &m, "meldung.freigeben", payload.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    assert!(r["next_step"].as_str().unwrap().starts_with("Freigabe anfragen"), "{r}");
    for _ in 0..2 {
        i.ok(&tm, &m, "freigabe.anfragen", json!({ "meldung": "ustva-2026-03" }))
            .await;
    }
    let (s, _) = i
        .cmd(&tm, &m, "freigabe.anfragen", json!({ "meldung": "ustva-2031-13" }))
        .await;
    assert_eq!(s, 404, "a Meldung that does not exist");
    i.zustellen().await;
    let an_inhaber: Vec<_> = i
        .post_an("frei@example.com")
        .into_iter()
        .filter(|n| n.betreff.contains("Freigabe"))
        .collect();
    assert_eq!(an_inhaber.len(), 1, "once per Meldung and person");
    // With the capability the member passes the mark (and reaches the handler).
    let r = i
        .ok(
            &t,
            &m,
            "zugriff.rechte_setzen",
            json!({ "zugriff_id": z, "rechte": { "freigabe": true } }),
        )
        .await;
    assert_eq!(codes(&r), ["recht_freigabe_erteilt"]);
    let (_, r) = i.cmd(&tm, &m, "meldung.freigeben", payload.clone()).await;
    assert!(
        !["needs_human", "not_allowed"].contains(&r["code"].as_str().unwrap_or("")),
        "{r}"
    );
    // A key the member creates never carries filing.
    let (s, _) = i
        .cmd(
            &tm,
            &m,
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "F", "freigabeklassen": ["filing"] }),
        )
        .await;
    assert_eq!(s, 403);
    i.ende().await;
}

// ---------- Regeln ----------

/// A Kontierungsregel from "Immer so behandeln" books a second identical Beleg as Actor Regel
/// with its id as Begründung; its Verlauf lists exactly what the Command-Log holds; one Buchung
/// of it is corrected by the normal Storno; a Regel read through the API is one sentence and JSON;
/// a paused Regel issues nothing; the Freigaberichtlinie condition lets it book below the
/// amount and ask above it.
#[tokio::test]
async fn a_kontierungsregel_books_the_next_beleg_and_lists_what_it_did() {
    let i = start().await;
    let (t, m) = i.gmbh("regel@example.com").await;
    let b1 = i.beleg(&t, &m, "E-1", "119.00").await;
    i.ok(&t, &m, "buchung.erfassen", erfassung(&b1, "E-1", "119.00")).await;
    i.zustellen().await;
    let e = i
        .q(
            &t,
            &m,
            "regel.entwurf_aus_vorgang",
            json!({ "vorgang_id": b1["vorgang_id"] }),
        )
        .await;
    assert!(e["satz"].as_str().unwrap().contains("Energie Muster AG"), "{e}");
    let r = i.ok(&t, &m, "regel.anlegen", json!({ "regel": e["regel"] })).await;
    let id = r["regel_id"].as_str().unwrap().to_string();
    assert_eq!(
        i.q(&t, &m, "regel.lesen", json!({ "regel_id": id })).await["satz"],
        r["satz"]
    );
    let a = i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": id })).await;
    assert_eq!(codes(&a), ["regel_ungetestet"]);
    // Test run: one case (the first Beleg), nothing changes.
    let mut db = i.admin().await;
    let vorher: i64 = sqlx::query_scalar("select (select count(*) from buchung) + (select count(*) from command_log)")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let tl = i.q(&t, &m, "regel.testen", json!({ "regel": e["regel"] })).await;
    assert_eq!(
        (tl["ereignisse"].as_u64(), tl["treffer"].as_u64()),
        (Some(1), Some(1)),
        "{tl}"
    );
    assert_eq!(
        tl["faelle"][0]["aktion"]["payload"]["belegdaten"]["rechnungsnummer"],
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
            "regel.aktivieren",
            json!({ "regel_id": id, "pruefsumme": tl["pruefsumme"] }),
        )
        .await;
    assert!(codes(&a).is_empty(), "{a}");
    // The second identical Beleg is booked by the Regel.
    let b2 = i.beleg(&t, &m, "E-2", "121.00").await;
    i.zustellen().await;
    let v = i
        .q(&t, &m, "vorgang.lesen", json!({ "vorgang_id": b2["vorgang_id"] }))
        .await;
    assert_eq!(
        (v["zustand"].as_str(), v["gebucht_von"]["kind"].as_str()),
        (Some("gebucht"), Some("regel")),
        "{v}"
    );
    assert_eq!(v["gebucht_von"]["id"], id);
    let log: Vec<(Value, Option<String>)> = sqlx::query_as(
        "select actor, begruendung from command_log where command = 'buchung.erfassen' and actor->>'kind' = 'regel'",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    assert_eq!(log.len(), 1);
    assert!(
        log[0].1.as_deref().unwrap().starts_with(&format!("Regel {id}")),
        "{log:?}"
    );
    let verlauf = i.q(&t, &m, "regel.verlauf", json!({ "regel_id": id })).await;
    let ok: Vec<_> = verlauf
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["ergebnis"] == "ok")
        .collect();
    assert_eq!(ok.len(), log.len(), "{verlauf}");
    let buchung = ok[0]["objekt"]["buchung_id"].clone();
    // Redelivery issues nothing twice.
    let ev: (i64, Uuid, String, Value, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        "select seq, id, type, payload, at from event where type = 'vorgang.bereit' order by seq desc limit 1",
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
    let s = i
        .ok(&t, &m, "buchung.stornieren", json!({ "buchung_id": buchung }))
        .await;
    assert!(s["storno_id"].is_string());
    // Paused: the trigger fires, nothing is issued.
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": id })).await;
    i.beleg(&t, &m, "E-3", "118.00").await;
    i.zustellen().await;
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where actor->>'kind' = 'regel'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1, "a paused Regel issues nothing");
    // Condition "Buchung up to an amount": below it the Regel books, above it it asks.
    i.ok(&t, &m, "freigaberichtlinie.zelle_setzen", json!({ "freigabeklasse": "ledger_write", "spalte": "regel", "entscheidung": "darf_allein", "bis_betrag": "120.00" })).await;
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": id })).await;
    let klein = i.beleg(&t, &m, "E-4", "100.00").await;
    let gross = i.beleg(&t, &m, "E-5", "150.00").await;
    i.zustellen().await;
    let zustand = |v: &Value| v["zustand"].as_str().unwrap().to_string();
    assert_eq!(
        zustand(
            &i.q(&t, &m, "vorgang.lesen", json!({ "vorgang_id": klein["vorgang_id"] }))
                .await
        ),
        "gebucht"
    );
    assert_ne!(
        zustand(
            &i.q(&t, &m, "vorgang.lesen", json!({ "vorgang_id": gross["vorgang_id"] }))
                .await
        ),
        "gebucht"
    );
    let offen = i
        .q(
            &t,
            &m,
            "bestaetigung.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    assert_eq!(offen["gesamt"], 1, "{offen}");
    let ang = i
        .ok(
            &t,
            &m,
            "bestaetigung.annehmen",
            json!({ "bestaetigung_id": offen["zeilen"][0]["bestaetigung_id"] }),
        )
        .await;
    assert!(ang["ergebnis"]["buchung_id"].is_string(), "{ang}");
    assert_eq!(
        zustand(
            &i.q(&t, &m, "vorgang.lesen", json!({ "vorgang_id": gross["vorgang_id"] }))
                .await
        ),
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
    assert_eq!(viele, ["regel.zuruecknehmen", "umstieg.zuruecknehmen"]);
    for c in viele {
        let r: decuma_arbeit::regel::RegelDaten =
            serde_json::from_value(json!({ "name": "x", "art": "automatisierung",
            "ausloeser": "regel.pausiert", "aktion": { "command": c, "payload": {} } }))
            .unwrap();
        assert!(matches!(r.pruefen(&reg), Err(e) if e.code == decuma_commands::Code::Validation));
    }
}

/// A Regel whose action triggers itself stops at the depth limit and is paused; switching it on
/// again is `conflict`. A Command the Freigaberichtlinie refuses is `needs_human`, changes
/// nothing and leaves one pending confirmation a person accepts.
#[tokio::test]
async fn a_loop_pauses_the_regel_and_a_refused_command_waits_for_a_person() {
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
            "webhook.anlegen",
            json!({ "url": format!("http://sink.test:{}/h", sink.0), "ereignisse": ["regel.pausiert"] }),
        )
        .await;
    let regel = |name: &str| {
        json!({ "regel": { "name": name, "art": "webhook_aktion", "ausloeser": "webhook.nachricht",
        "aktion": { "command": "webhook.senden", "payload": { "webhook_id": w["webhook_id"], "daten": { "von": "{{webhook_id}}" } } } } })
    };
    let (s, r) = i.cmd(&t, &m, "regel.anlegen", json!({ "regel": { "name": "x", "art": "automatisierung", "ausloeser": "gibt.es_nicht", "aktion": { "command": "webhook.senden", "payload": {} } } })).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")));
    assert!(r["detail"].as_str().unwrap().contains("gibt.es_nicht"));
    // Default policy: a Regel asks before external communication.
    let r = i.ok(&t, &m, "regel.anlegen", regel("Weiter")).await;
    let id = r["regel_id"].as_str().unwrap().to_string();
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": id })).await;
    i.ok(
        &t,
        &m,
        "webhook.senden",
        json!({ "webhook_id": w["webhook_id"], "daten": {} }),
    )
    .await;
    i.zustellen().await;
    let offen = i
        .q(
            &t,
            &m,
            "bestaetigung.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    assert_eq!(offen["gesamt"], 1, "{offen}");
    let mut db = i.admin().await;
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where actor->>'kind' = 'regel'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 0, "needs_human changes nothing");
    i.ok(
        &t,
        &m,
        "bestaetigung.annehmen",
        json!({ "bestaetigung_id": offen["zeilen"][0]["bestaetigung_id"] }),
    )
    .await;
    // Allowed alone, the Regel feeds itself until the depth limit.
    i.ok(
        &t,
        &m,
        "freigaberichtlinie.zelle_setzen",
        json!({ "freigabeklasse": "external_communication", "spalte": "regel", "entscheidung": "darf_allein" }),
    )
    .await;
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": id })).await;
    i.ok(
        &t,
        &m,
        "webhook.senden",
        json!({ "webhook_id": w["webhook_id"], "daten": {} }),
    )
    .await;
    i.zustellen().await;
    let r = i.q(&t, &m, "regel.lesen", json!({ "regel_id": id })).await;
    assert_eq!(
        (r["aktiv"].as_bool(), r["pausiert_grund"].as_str()),
        (Some(false), Some("schleife")),
        "{r}"
    );
    let (s, r) = i.cmd(&t, &m, "regel.aktivieren", json!({ "regel_id": id })).await;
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
            .ok(t, m, "datei.ablegen", json!({ "medientyp": "application/pdf", "inhalt": base64::engine::general_purpose::STANDARD.encode(&bytes) }))
            .await;
        let b = self
            .ok(t, m, "beleg.einliefern", json!({ "seiten": [d["hash"]] }))
            .await;
        self.zustellen().await;
        b
    }
    async fn vorgang(&self, t: &str, m: &str, b: &Value) -> Value {
        self.q(t, m, "vorgang.lesen", json!({ "vorgang_id": b["vorgang_id"] }))
            .await
    }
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
    assert_eq!(v["zustand"], "vorgeschlagen", "{v}");
    assert_eq!(v["vorschlag"]["grund"], "vorgeschlagen anhand von Text der Leistung");
    assert_eq!(
        v["vorschlag"]["erfassung"]["belegdaten"]["zeilen"][0]["kategorie"],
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
    let verbrauch: Vec<Value> = sqlx::query_scalar("select payload from event where type = 'entscheidung.verbrauch'")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert_eq!(
        verbrauch,
        [json!({ "beleg_id": b1["beleg_id"], "einheiten": 321, "kosten": "0.0007", "modell": "beispiel-1" })]
    );
    let gebucht = i
        .ok(&t, &m, "buchung.erfassen", v["vorschlag"]["erfassung"].clone())
        .await;
    assert!(gebucht["buchung_id"].is_string(), "{gebucht}");
    // Unsure: one Rückfrage with the closed set; the person's tap becomes the Vorschlag.
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.4)]));
    let b2 = i.beleg_ohne_kategorie(&t, &m, "K-2").await;
    let v = i.vorgang(&t, &m, &b2).await;
    assert_eq!(
        (v["zustand"].as_str(), v["vorschlag"].is_null()),
        (Some("rueckfrage"), true),
        "{v}"
    );
    let r = &v["rueckfragen"][0];
    assert_eq!(r["art"], "kategorie_waehlen");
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
            "rueckfrage.beantworten",
            json!({ "rueckfrage_id": r["rueckfrage_id"], "antwort": "telefon_internet" }),
        )
        .await;
    assert_eq!(
        (a["zustand"].as_str(), a["buchung_id"].is_null()),
        (Some("vorgeschlagen"), true),
        "{a}"
    );
    let v = i.vorgang(&t, &m, &b2).await;
    assert_eq!(
        v["vorschlag"]["erfassung"]["belegdaten"]["zeilen"][0]["kategorie"],
        "telefon_internet"
    );
    assert_eq!(v["vorschlag"]["grund"], "von dir gewählt");
    // An answer outside the set (or none at all) is a Rückfrage, not a default.
    i.entscheidung.danach(antwort(&[("nicht_im_set", 0.99)]));
    let b3 = i.beleg_ohne_kategorie(&t, &m, "K-3").await;
    let v = i.vorgang(&t, &m, &b3).await;
    assert_eq!(
        (v["zustand"].as_str(), v["vorschlag"].is_null()),
        (Some("rueckfrage"), true),
        "{v}"
    );
    // A Regel decides: the Beleg is booked by it and the port is not asked.
    let e = i
        .q(
            &t,
            &m,
            "regel.entwurf_aus_vorgang",
            json!({ "vorgang_id": b1["vorgang_id"] }),
        )
        .await;
    let r = i.ok(&t, &m, "regel.anlegen", json!({ "regel": e["regel"] })).await;
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": r["regel_id"] }))
        .await;
    let fragen_vorher = i.entscheidung.gefragt().len();
    let b4 = i.beleg_ohne_kategorie(&t, &m, "K-4").await;
    let v = i.vorgang(&t, &m, &b4).await;
    assert_eq!(v["gebucht_von"]["kind"], "regel", "{v}");
    assert_eq!(
        i.entscheidung.gefragt().len(),
        fragen_vorher,
        "the port is not asked when a Regel acted"
    );
    i.ende().await;
}

/// A Beleg with several lines: one question per line with the closed set for its rate; the
/// confident line waits, the uncertain line alone gets a Rückfrage, and its answer makes the split
/// Vorschlag; the reason names each line in the reader's language; usage is one Event per
/// decision; nothing is booked.
#[tokio::test]
async fn the_decision_port_decides_per_line_and_asks_only_for_the_uncertain_line() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("zeilen@example.com").await;
    let mut a = antwort(&[("buerobedarf", 0.95)]);
    a.gruende = vec!["gegenpartei".into(), "betrag".into()];
    i.entscheidung.danach(a);
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.5)]));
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
    let v = i.vorgang(&t, &m, &b).await;
    let r = v["rueckfragen"].as_array().unwrap();
    assert_eq!((v["zustand"].as_str(), r.len()), (Some("rueckfrage"), 1), "{v}");
    assert_eq!(
        r[0]["frage"],
        "Welche Kategorie passt zu Zeile 2 dieses Belegs (53,50 €)?"
    );
    // The most probable Kategorie below the threshold is preselected; the person confirms.
    assert_eq!(
        (
            r[0]["vorschlag"]["antwort"].as_str(),
            r[0]["vorschlag"]["grund"].as_str()
        ),
        (Some("buerobedarf"), Some("vorgeschlagen anhand der Angaben des Belegs"))
    );
    let a = i
        .ok(
            &t,
            &m,
            "rueckfrage.beantworten",
            json!({ "rueckfrage_id": r[0]["rueckfrage_id"], "antwort": "buerobedarf" }),
        )
        .await;
    assert_eq!(
        (a["zustand"].as_str(), a["buchung_id"].is_null()),
        (Some("vorgeschlagen"), true),
        "{a}"
    );
    let v = i.vorgang(&t, &m, &b).await;
    let z = &v["vorschlag"]["erfassung"]["belegdaten"]["zeilen"];
    assert_eq!(
        (z[0]["kategorie"].as_str(), z[1]["kategorie"].as_str()),
        (Some("buerobedarf"), Some("buerobedarf"))
    );
    assert_eq!(
        v["vorschlag"]["grund"],
        "Zeile 1: vorgeschlagen anhand von Aussteller und Betrag; Zeile 2: von dir gewählt"
    );
    let en: Value = i
        .http
        .post(format!("{}/v1/queries/vorgang.lesen", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("accept-language", "en")
        .json(&json!({ "payload": { "vorgang_id": b["vorgang_id"] } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        en["vorschlag"]["grund"],
        "line 1: proposed from the issuer and the amount; line 2: chosen by you"
    );
    let mut db = i.admin().await;
    let n: i64 = sqlx::query_scalar("select count(*) from event where type = 'entscheidung.verbrauch'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 2, "one usage Event per decision");
    assert!(v["buchungen"].as_array().unwrap().is_empty());
    i.ende().await;
}

/// The decision rests on the facts it uses: another field "bitte prüfen" does not hold it back
/// (the Vorschlag preselects while the Vorgang waits for the check), an uncertain Aussteller does;
/// once a person corrected the Belegdaten, the decision runs again, once, logged.
#[tokio::test]
async fn the_decision_ignores_unrelated_doubt_and_runs_again_once_after_a_correction() {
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
    assert_eq!(v["zustand"], "gelesen", "the person checks the field first: {v}");
    assert_eq!(
        v["vorschlag"]["erfassung"]["belegdaten"]["zeilen"][0]["kategorie"],
        "buerobedarf"
    );
    assert_eq!(v["vorschlag"]["satz"], "Energie Muster AG, 119,00 € brutto");
    // The Eingang names the proposed Kategorie; a capture without one names no empty Kategorie.
    let e = i.q(&t, &m, "eingang.liste", json!({})).await;
    let zeile = e["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["vorgang_id"] == b["vorgang_id"])
        .unwrap();
    assert_eq!(zeile["kategorie"], "buerobedarf");
    let mut leer = v["vorschlag"]["erfassung"].clone();
    leer["belegdaten"]["zeilen"][0]["kategorie"] = json!("");
    let (s, r) = i.cmd(&t, &m, "buchung.erfassen", leer).await;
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
        (v["zustand"].as_str(), v["vorschlag"].is_null()),
        (Some("gelesen"), true),
        "{v}"
    );
    i.entscheidung.danach(antwort(&[("buerobedarf", 0.95)]));
    let korrektur = json!({ "beleg_id": b["beleg_id"], "belegdaten": {
        "aussteller": "Energie Muster AG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
        "rechnungsnummer": "U-2", "brutto": "119.00", "leistung": "Bürobedarf und Papier",
        "zeilen": [{ "netto": "100.00", "steuersatz": "19", "steuer": "19.00", "brutto": "119.00" }] } });
    i.ok(&t, &m, "belegdaten.korrigieren", korrektur).await;
    i.zustellen().await;
    i.zustellen().await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(i.entscheidung.gefragt().len(), 2, "asked once after the correction");
    assert_eq!(v["zustand"], "vorgeschlagen", "{v}");
    let mut db = i.admin().await;
    let log: i64 = sqlx::query_scalar(
        "select count(*) from command_log where command = 'vorgang.kategorie_vorschlagen' and payload->>'vorgang_id' = $1",
    )
    .bind(b["vorgang_id"].as_str().unwrap())
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(log, 2, "the reading and the correction, each logged");
    i.ende().await;
}

/// Booking a read Beleg writes a record of the person; a value the person kept keeps the reading
/// as its origin, only the changed one becomes theirs.
#[tokio::test]
async fn a_value_kept_as_read_keeps_its_origin_after_booking() {
    let i = start().await;
    let (t, m) = i.gmbh("herkunft@example.com").await;
    let b = i.beleg_ohne_kategorie(&t, &m, "H-1").await;
    i.ok(&t, &m, "buchung.erfassen", json!({
        "beleg_id": b["beleg_id"], "vorgang_id": b["vorgang_id"],
        "belegdaten": { "aussteller": "Energie Muster GmbH", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnungsnummer": "H-1", "zeilen": [{ "kategorie": "buerobedarf", "netto": "100.00", "steuersatz": "19", "brutto": "119.00" }] },
    }))
    .await;
    let d = &i.q(&t, &m, "beleg.lesen", json!({ "beleg_id": b["beleg_id"] })).await["belegdaten"];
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
async fn a_failed_reading_is_read_again_by_command_not_by_a_resend() {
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
        .ok(&t, &m, "datei.ablegen", json!({ "medientyp": "application/pdf", "inhalt": base64::engine::general_purpose::STANDARD.encode(&bytes) }))
        .await;
    let b = i.ok(&t, &m, "beleg.einliefern", json!({ "seiten": [d["hash"]] })).await;
    assert_eq!(
        (b["zustand"].as_str(), b["belegdaten"].is_null()),
        (Some("neu"), true),
        "{b}"
    );
    assert_eq!(b["warnungen"][0]["code"], "nicht_gelesen", "{b}");
    let beleg = i.q(&t, &m, "beleg.lesen", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(
        (beleg["can_read_again"].as_bool(), beleg["reading_failure"].as_str()),
        (Some(true), Some("retryable")),
        "{beleg}"
    );
    let nochmal = i.ok(&t, &m, "beleg.einliefern", json!({ "seiten": [d["hash"]] })).await;
    assert_eq!(nochmal["beleg_id"], b["beleg_id"], "the duplicate: {nochmal}");
    assert!(
        nochmal["warnungen"]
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
        (r["zustand"].as_str(), r["belegdaten"]["quelle"].as_str()),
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
async fn without_a_decision_port_a_read_beleg_without_kategorie_stays_as_it_was() {
    let i = start().await;
    let (t, m) = i.gmbh("ohne-entscheidung@example.com").await;
    let b = i.beleg_ohne_kategorie(&t, &m, "K-1").await;
    let v = i.vorgang(&t, &m, &b).await;
    assert_eq!(
        (v["zustand"].as_str(), v["vorschlag"].is_null()),
        (Some("gelesen"), true),
        "{v}"
    );
    assert!(v["rueckfragen"].as_array().unwrap().is_empty());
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
        let l = self.q(t, m, "bankkonto.liste", json!({})).await;
        let konto = &l["bankkonten"][0]["bankkonto_id"];
        let saldo: decuma_core::Betrag = l["bankkonten"][0]["saldo"]["betrag"].as_str().unwrap().parse().unwrap();
        let ende = saldo + betrag.parse::<decuma_core::Betrag>().unwrap();
        let r = self
            .ok(
                t,
                m,
                "bankumsaetze.einliefern",
                json!({ "bankkonto_id": konto,
                "anfangssaldo": { "betrag": saldo.to_string(), "datum": tag },
                "endsaldo": { "betrag": ende.to_string(), "datum": tag },
                "umsaetze": [{ "buchungstag": tag, "betrag": betrag, "name": name, "verwendungszweck": zweck }] }),
            )
            .await;
        self.zustellen().await;
        let u = r["umsatz_ids"][0].clone();
        let mut db = self.admin().await;
        let v: Uuid = sqlx::query_scalar("select vorgang_id from bankumsatz_vorgang where umsatz_id = $1")
            .bind(u.as_str().unwrap().parse::<Uuid>().unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
        (u, self.q(t, m, "vorgang.lesen", json!({ "vorgang_id": v })).await)
    }
}

/// A debit without Beleg and without candidate: a confident Kategorie that can be booked on an
/// Eigenbeleg (no Vorsteuer, kb buchfuehrung/eigenbeleg.md) becomes the proposed answer of its
/// Rückfrage with a reason from the reason codes in the reader's language; a confident Kategorie
/// that needs a Beleg (Vorsteuer only from a Rechnung) or an unsure answer leaves the Rückfrage as
/// it is; a credit is never asked about; usage is an Event per decision; nothing is booked until
/// the person answers.
#[tokio::test]
async fn the_decision_port_proposes_a_kategorie_for_a_debit_without_beleg() {
    let i = start_entscheidung().await;
    let (t, m) = i.gmbh("bank-entscheidung@example.com").await;
    i.ok(&t, &m, "bankkonto.anlegen", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 7), "anfangssaldo": "1000.00", "eroeffnet_am": "2026-01-01" }))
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
    let r = &v["rueckfragen"][0];
    assert_eq!(r["art"], "bankumsatz_ohne_beleg", "{v}");
    assert_eq!(
        r["vorschlag"],
        json!({ "antwort": "kein_beleg", "kategorie": "versicherung", "kategorie_text": "Versicherung für den Betrieb", "grund": "vorgeschlagen anhand von Empfänger und Verwendungszweck" })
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
        .post(format!("{}/v1/queries/vorgang.lesen", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("accept-language", "en")
        .json(&json!({ "payload": { "vorgang_id": v["vorgang_id"] } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        en["rueckfragen"][0]["vorschlag"]["grund"],
        "proposed from the payee and the payment reference"
    );
    // A Kategorie that needs a Beleg: the proposal is to bring the Rechnung.
    i.entscheidung.danach(antwort(&[("telefon_internet", 0.97)]));
    let (_, v) = i
        .umsatz_allein(&t, &m, "2026-03-28", "-59.50", "Muster Telefon GmbH", "Rechnung März")
        .await;
    assert_eq!(
        (
            v["rueckfragen"][0]["vorschlag"]["antwort"].as_str(),
            v["rueckfragen"][0]["vorschlag"]["grund"].as_str()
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
    assert!(v["rueckfragen"][0]["vorschlag"].is_null(), "{v}");
    // A credit is not asked about.
    let (_, v) = i
        .umsatz_allein(&t, &m, "2026-03-30", "300.00", "Kunde Muster", "Zahlung")
        .await;
    assert_eq!(v["rueckfragen"][0]["art"], "bankumsatz_ohne_beleg");
    assert_eq!(i.entscheidung.gefragt().len(), 3, "three debits, three decisions");
    let mut db = i.admin().await;
    let verbrauch: Vec<Value> =
        sqlx::query_scalar("select payload from event where type = 'entscheidung.verbrauch' order by seq")
            .fetch_all(&mut db)
            .await
            .unwrap();
    assert_eq!(verbrauch.len(), 3);
    assert_eq!(
        verbrauch[0],
        json!({ "umsatz_id": u1, "einheiten": 321, "kosten": "0.0007", "modell": "beispiel-1" })
    );
    assert_eq!(
        i.q(&t, &m, "journal.liste", json!({})).await["gesamt"],
        0,
        "nothing booked"
    );
    // The person answers with the proposal and states the Eigenbeleg: then it is booked.
    let g = i
        .ok(&t, &m, "bankumsatz.klaeren", json!({ "umsatz_id": u1, "antwort": "kein_beleg", "kategorie": "versicherung",
            "eigenbeleg": { "begruendung": "Beitragsrechnung nicht auffindbar", "empfaenger": "Muster Versicherung AG", "zweck": "Betriebshaftpflicht" } }))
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
                "webhook.anlegen",
                json!({ "url": url, "ereignisse": ["buchung.gebucht"] }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{url}: {r}");
    }
    let w = i.ok(&t, &m, "webhook.anlegen", json!({ "url": format!("http://sink.test:{port}/h"), "ereignisse": ["regel.pausiert", "webhook.pausiert"] })).await;
    let geheimnis = w["geheimnis"].as_str().unwrap().to_string();
    let wid = w["webhook_id"].as_str().unwrap().to_string();
    let ein = i.ok(&t, &m, "eingang_webhook.anlegen", json!({})).await;
    let ein_geheimnis = ein["geheimnis"].as_str().unwrap().to_string();
    // A delivery, verified by scripts/verify_webhook.py.
    i.ok(
        &t,
        &m,
        "webhook.senden",
        json!({ "webhook_id": wid, "daten": { "x": 1 } }),
    )
    .await;
    i.zustellen().await;
    let (h, body) = got.lock().unwrap()[0].clone();
    let f = std::env::temp_dir().join(format!("body-{}", Uuid::new_v4()));
    std::fs::write(&f, &body).unwrap();
    let out = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/verify_webhook.py"))
        .arg(&geheimnis)
        .arg(h["decuma-signatur"].to_str().unwrap())
        .arg(&f)
        .arg(i.clock.now().timestamp().to_string())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    // Ten minutes later the same delivery is a replay and refused.
    let alt = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/verify_webhook.py"))
        .arg(&geheimnis)
        .arg(h["decuma-signatur"].to_str().unwrap())
        .arg(&f)
        .arg((i.clock.now().timestamp() + 600).to_string())
        .output()
        .unwrap();
    assert!(!alt.status.success());
    // Failing endpoint: retried with the clock, the fifth try fails it; three in a row pause.
    *code.lock().unwrap() = 500;
    let d = i.dispatcher();
    for n in 0..3 {
        i.ok(
            &t,
            &m,
            "webhook.senden",
            json!({ "webhook_id": wid, "daten": { "n": n } }),
        )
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
            "webhook.zustellungen",
            json!({ "filter": { "status": ["fehlgeschlagen"] } }),
        )
        .await;
    assert_eq!(z["gesamt"], 3, "{z}");
    assert_eq!(z["zeilen"][0]["versuche"], 5);
    assert_eq!(z["zeilen"][0]["http_code"], 500);
    let wl = i.q(&t, &m, "webhook.liste", json!({})).await;
    assert_eq!(wl[0]["pausiert_grund"], "fehler", "{wl}");
    i.zustellen().await;
    assert!(
        i.post_an("hook@example.com")
            .iter()
            .any(|n| n.betreff.contains("pausiert"))
    );
    let ev = i
        .q(
            &t,
            &m,
            "ereignis.liste",
            json!({ "filter": { "status": ["fehlgeschlagen"] } }),
        )
        .await;
    assert_eq!(ev["gesamt"], 3);
    // The name later resolves to an internal address: refused at delivery.
    i.ok(&t, &m, "webhook.aktivieren", json!({ "webhook_id": wid })).await;
    *code.lock().unwrap() = 200;
    i.namen
        .lock()
        .unwrap()
        .insert("sink.test".into(), "10.0.0.5".parse().unwrap());
    let vorher = got.lock().unwrap().len();
    i.ok(&t, &m, "webhook.senden", json!({ "webhook_id": wid, "daten": {} }))
        .await;
    d.run_once().await.unwrap();
    assert_eq!(got.lock().unwrap().len(), vorher, "nothing sent to an internal address");
    let z = i
        .q(&t, &m, "webhook.zustellungen", json!({ "sortierung": "-erstellt_am" }))
        .await;
    assert!(
        z["zeilen"][0]["fehler"]
            .as_str()
            .map(|f| f.contains("internal address") && !f.contains("10.0.0.5"))
            == Some(true),
        "{z}"
    );
    // A wrong inbound secret is an attempt, without the secret.
    let r = i
        .http
        .post(format!("{}/v1/eingang/{m}", i.url))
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
    for g in [&geheimnis, &ein_geheimnis, &"falsch-geheim".to_string()] {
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
    let ein = i.ok(&t, &m, "eingang_webhook.anlegen", json!({})).await;
    let g = ein["geheimnis"].as_str().unwrap();
    let senden = |key: &str, body: Vec<u8>, typ: &str, geheim: &str| {
        i.http
            .post(format!("{}/v1/eingang/{m}", i.url))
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
    let info = i.q(&t, &m, "eingang_webhook.lesen", json!({})).await;
    assert_eq!(info["fehlversuche"].as_array().unwrap().len(), 1);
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
    assert_eq!(r2["warnungen"][0]["code"], "dublette", "the repeat is marked: {r2}");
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
    let a = i.ok(&t, &m, "email_empfang.adresse_anlegen", json!({})).await["adresse"]
        .as_str()
        .unwrap()
        .to_string();
    let a2 = i.ok(&t2, &m2, "email_empfang.adresse_anlegen", json!({})).await["adresse"]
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
        (r1["ergebnis"].as_str(), r1["beleg_ids"].as_array().unwrap().len()),
        (Some("angenommen"), 2),
        "{r1}"
    );
    assert_eq!(
        (r2["ergebnis"].as_str(), r2["einlieferung_id"].clone()),
        (Some("bekannt"), r1["einlieferung_id"].clone())
    );
    let unbekannt = decuma_arbeit::eingang::zustellen(exec, "niemand-123@example.net", von, Some(&zwei), false).await;
    assert_eq!(unbekannt.unwrap_err().code, decuma_commands::Code::NotFound);
    let ohne = decuma_arbeit::eingang::zustellen(exec, &a, von, Some(&mail("m2@example.org", &[], "Hallo")), false)
        .await
        .unwrap();
    assert_eq!(ohne["grund"], "ohne_anhang");
    let gross = decuma_arbeit::eingang::zustellen(exec, &a, von, None, true)
        .await
        .unwrap();
    assert_eq!(gross["grund"], "zu_gross");
    let link = decuma_arbeit::eingang::zustellen(
        exec,
        &a,
        von,
        Some(&mail("m3@example.org", &[], "Rechnung unter https://127.0.0.1:1/r.pdf")),
        false,
    )
    .await
    .unwrap();
    assert_eq!(link["ergebnis"], "angenommen");
    i.ok(
        &t,
        &m,
        "email_empfang.absender_setzen",
        json!({ "absender": ["@erlaubt.example"] }),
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
    assert_eq!(fremd["grund"], "absender_nicht_erlaubt");
    let liste = i.q(&t, &m, "email_empfang.lesen", json!({})).await;
    let gruende: Vec<_> = liste["nachrichten"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["grund"].as_str())
        .collect();
    for g in ["ohne_anhang", "zu_gross", "absender_nicht_erlaubt"] {
        assert!(gruende.contains(&g), "{liste}");
    }
    let rueck = i.q(&t, &m, "eingang.zaehler", json!({})).await;
    assert_eq!(rueck["rueckfragen"], 1, "the link is a Rückfrage, never fetched");
    // The other Mandant got nothing.
    assert!(
        i.q(&t2, &m2, "email_empfang.lesen", json!({})).await["nachrichten"]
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
        i.q(&t2, &m2, "email_empfang.lesen", json!({})).await["nachrichten"][0]["ergebnis"],
        "angenommen"
    );
    // The refused sender was listed once, although it tried again at RCPT within the hour.
    let liste = i.q(&t, &m, "email_empfang.lesen", json!({})).await;
    let fremd_n = liste["nachrichten"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["grund"] == "absender_nicht_erlaubt")
        .count();
    assert_eq!(fremd_n, 1, "{liste}");
    // A Beleg from an unauthenticated mail is never booked by a Regel alone.
    let r = i
        .ok(&t, &m, "regel.anlegen", json!({ "regel": { "name": "Alles buchen", "art": "kontierungsregel", "ausloeser": "vorgang.bereit",
            "aktion": { "command": "buchung.erfassen", "payload": { "beleg_id": "{{beleg_id}}", "belegdaten": { "belegdatum": "2026-04-01" } } } } }))
        .await;
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": r["regel_id"] }))
        .await;
    let beleg: Uuid = r1["beleg_ids"][0].as_str().unwrap().parse().unwrap();
    let event = decuma_commands::outbox::Event {
        target: Target::Mandant(MandantId(m.parse().unwrap())),
        seq: 0,
        id: Uuid::new_v4(),
        event_type: "vorgang.bereit".into(),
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
        .q(
            &t,
            &m,
            "bestaetigung.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    assert_eq!(offen["gesamt"], 1, "{offen}");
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
async fn notifications_send_once_per_occasion_and_respect_the_preferences() {
    let i = start().await;
    let (t, m) = i.gmbh("note@example.com").await;
    let (s, r) = i
        .post(
            "/v1/commands/push.abonnieren",
            &t,
            None,
            json!({ "payload": { "endpoint": "https://push.example/abc", "p256dh": "x", "auth": "y" } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    i.ok(
        &t,
        &m,
        "stammdaten.setzen",
        json!({ "steuernummer": "2181508150", "finanzamt": "Finanzamt Muster" }),
    )
    .await;
    i.ok(&t, &m, "stammdaten.ab_setzen", json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let (s, _) = i
        .post(
            "/v1/commands/benachrichtigung.einstellungen_setzen",
            &t,
            None,
            json!({ "payload": { "anlaesse": [{ "anlass": "freigabe_bereit", "email": false, "push": false }] } }),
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
    assert_eq!(frist(&i), 1);
    // Redelivery of the Event: still one e-mail, one push.
    let mut db = i.admin().await;
    let ev: (i64, Uuid, String, Value, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as("select seq, id, type, payload, at from event where type = 'frist.erinnerung'")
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
    let z = i.q(&t, &m, "benachrichtigung.zaehler", json!({})).await;
    assert!(z["ungelesen"].as_i64().unwrap() >= 1, "{z}");
    i.ok(&t, &m, "benachrichtigung.gelesen", json!({})).await;
    assert_eq!(i.q(&t, &m, "benachrichtigung.zaehler", json!({})).await["ungelesen"], 0);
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
    }
}

/// R11 (D-267, D-282): a team member or Berater with Verwalten manages the books and the
/// administration like the Inhaber, but every Command of the team, deleting the Mandant and the
/// rows of Meldungen in the Freigaberichtlinie stay with the Inhaber ("Das legt der Inhaber
/// fest."); the row Buchung can be changed; no Freigabe without its own right.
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
            "zugriff.einladen",
            json!({ "email": "berater@example.com", "art": "berater", "beruf": "steuerberater" }),
        )
        .await;
    let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
    let (s, _) = i
        .anon(
            "commands",
            "einladung.registrieren",
            json!({ "token": token, "passwort": PASSWORT, "beruf": "steuerberater" }),
        )
        .await;
    assert_eq!(s, 200);
    let bt = i.anmelden("berater@example.com").await;
    let offen = i
        .ok(&t, &m, "zugriff.einladen", json!({ "email": "offen@example.com" }))
        .await["einladung_id"]
        .clone();
    let filing_zeile =
        json!({ "regeln": [{ "actor_kind": "api_schluessel", "freigabeklasse": "filing", "entscheidung": "allow" }] });
    for wer in [&tm, &bt] {
        for (name, p) in [
            ("zugriff.einladen", json!({ "email": "frei@example.com" })),
            (
                "zugriff.rechte_setzen",
                json!({ "zugriff_id": eigene, "rechte": { "verwalten": true } }),
            ),
            ("zugriff.nur_lesen", json!({ "zugriff_id": eigene, "nur_lesen": true })),
            ("zugriff.entziehen", json!({ "zugriff_id": eigene })),
            ("einladung.link", json!({ "einladung_id": offen })),
            ("einladung.zurueckziehen", json!({ "einladung_id": offen })),
            ("einladung.erneut_senden", json!({ "einladung_id": offen })),
            ("mandant.loeschen", json!({ "passwort": PASSWORT })),
            ("inhaberschaft.uebertragen", json!({ "zugriff_id": eigene })),
            (
                "freigaberichtlinie.zelle_setzen",
                json!({ "freigabeklasse": "filing", "spalte": "api_schluessel", "entscheidung": "darf_allein" }),
            ),
            ("freigaberichtlinie.setzen", filing_zeile.clone()),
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
        i.ok(wer, &m, "stammdaten.setzen", json!({ "finanzamt": "Finanzamt Muster" }))
            .await;
        i.ok(
            wer,
            &m,
            "freigaberichtlinie.zelle_setzen",
            json!({ "freigabeklasse": "ledger_write", "spalte": "regel", "entscheidung": "fragt_nach" }),
        )
        .await;
        let (s, r) = i
            .cmd(
                wer,
                &m,
                "meldung.freigeben",
                json!({ "meldung": "ustva-2026-03", "hash": "00", "werte": {}, "geprueft": true }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    }
    i.ok(&tm, &m, "bankkonto.anlegen", json!({ "name": "Konto", "iban": "DE00000000000000000009", "anfangssaldo": "0.00", "eroeffnet_am": "2026-01-01" })).await; // leakguard: allow (synthetic)
    // The Inhaber still sets the row of Meldungen as before.
    i.ok(&t, &m, "freigaberichtlinie.setzen", filing_zeile).await;
    i.ende().await;
}

/// Signing secrets are encrypted at rest, shown once and left out of the export (the manifest
/// says so); without the instance key a webhook is refused with a FIX message; an invitation link
/// kept without SMTP is encrypted, handed out again unchanged, and gone after acceptance.
#[tokio::test]
async fn secrets_are_encrypted_left_out_of_the_export_and_need_the_key() {
    let i = start().await;
    let (t, m) = i.gmbh("tresor@example.com").await;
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
            "webhook.anlegen",
            json!({ "url": format!("http://sink.test:{port}/h"), "ereignisse": ["buchung.gebucht"] }),
        )
        .await;
    let g = w["geheimnis"].as_str().unwrap().to_string();
    let mut db = i.admin().await;
    let klar: i64 = sqlx::query_scalar(
        "select (select count(*) from geheimnis where position(convert_to($1, 'UTF8') in wert) > 0)
              + (select count(*) from webhook where to_jsonb(webhook)::text like '%' || $1 || '%')",
    )
    .bind(&g)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(klar, 0, "never stored in plain text");
    let n: i64 = sqlx::query_scalar("select count(*) from geheimnis")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1);
    // The export leaves the table out and says so.
    let e = i.ok(&t, &m, "mandant.exportieren", json!({})).await;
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
    assert!(!z.file_names().any(|n| n.unwrap().starts_with("tabellen/geheimnis.")));
    let mut manifest = String::new();
    std::io::Read::read_to_string(&mut z.by_name("manifest.json").unwrap(), &mut manifest).unwrap();
    assert!(manifest.contains("\"tabelle\": \"geheimnis\""), "{manifest}");
    assert!(!String::from_utf8_lossy(&zip).contains(&g));
    // Without the instance key: refused with what the operator must fix.
    let mut ohne = i.app.exec.clone();
    ohne.services = Arc::new(
        (*ohne.services)
            .clone()
            .with(decuma_commands::tresor::Tresor::from_env(false).unwrap()),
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
            "webhook.anlegen",
            json!({ "url": format!("http://sink.test:{port}/h"), "ereignisse": ["buchung.gebucht"] }),
        ))
        .await
        .unwrap_err();
    assert!(
        err.message.contains("FIX") && err.message.contains("DECUMA_GEHEIMNIS_SCHLUESSEL"),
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
            "zugriff.einladen",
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
            "einladung.link",
            json!({ "einladung_id": e["einladung_id"] }),
        ))
        .await
        .unwrap();
    assert_ne!(l["link"], e["link"]);
    assert_eq!(
        i.anon("queries", "einladung.lesen", json!({ "token": e["link"] }))
            .await
            .0,
        404
    );
    let n: i64 = sqlx::query_scalar("select count(*) from geheimnis")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1, "only the webhook secret");
    let (s, r) = i
        .anon(
            "commands",
            "einladung.registrieren",
            json!({ "token": l["link"], "passwort": PASSWORT }),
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
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Buchen", "freigabeklassen": ["ledger_write"] }),
        )
        .await,
    );
    let hook = json!({ "url": "http://sink.test:1/h", "ereignisse": ["buchung.gebucht"] });
    let regel = json!({ "regel": { "name": "Raus", "art": "automatisierung", "ausloeser": "buchung.gebucht",
        "aktion": { "command": "webhook.senden", "payload": { "webhook_id": Uuid::nil(), "daten": {} } } } });
    for (name, p) in [("webhook.anlegen", &hook), ("regel.anlegen", &regel)] {
        let (s, r) = i.cmd(&schmal, &m, name, p.clone()).await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{name}: {r}");
    }
    let (s, r) = i.cmd(&schmal, &m, "eingang_webhook.anlegen", json!({})).await;
    assert_eq!(s, 200, "within ledger_write: {r}");
    let breit = token(
        i.ok(
            &t,
            &m,
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Alles", "freigabeklassen": ["ledger_write", "external_communication"] }),
        )
        .await,
    );
    i.ok(&breit, &m, "webhook.anlegen", hook).await;
    i.ok(&breit, &m, "regel.anlegen", regel).await;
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
            "regel.anlegen",
            json!({ "regel": { "name": "Eingang neu", "art": "automatisierung", "ausloeser": "stammdaten.geaendert",
                "aktion": { "command": "eingang_webhook.anlegen", "payload": {} } } }),
        )
        .await;
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": r["regel_id"] }))
        .await;
    i.ok(&t, &m, "stammdaten.setzen", json!({ "anzeigename": "Muster AG" }))
        .await;
    i.zustellen().await;
    let offen = i
        .q(
            &t,
            &m,
            "bestaetigung.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    assert_eq!(offen["gesamt"], 1, "{offen}");
    let a = i
        .ok(
            &t,
            &m,
            "bestaetigung.annehmen",
            json!({ "bestaetigung_id": offen["zeilen"][0]["bestaetigung_id"] }),
        )
        .await;
    let g = a["ergebnis"]["geheimnis"].as_str().unwrap().to_string();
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
async fn a_condition_on_the_amount_asks_for_a_command_without_one() {
    let i = start().await;
    let (t, m) = i.gmbh("bedingung@example.com").await;
    let key = i
        .ok(
            &t,
            &m,
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Buchen", "freigabeklassen": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let zeile = |bedingung: Value| {
        json!({ "regeln": [{ "actor_kind": "api_schluessel", "freigabeklasse": "ledger_write",
            "entscheidung": "allow", "bedingung": bedingung }] })
    };
    let ablegen =
        json!({ "medientyp": "application/pdf", "inhalt": base64::engine::general_purpose::STANDARD.encode(pdf("B")) });
    i.ok(
        &t,
        &m,
        "freigaberichtlinie.setzen",
        zeile(json!({ "nicht": { "feld": "betrag", "op": "groesser", "wert": "1000" } })),
    )
    .await;
    let (s, r) = i.cmd(&key, &m, "datei.ablegen", ablegen.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    i.ok(&t, &m, "freigaberichtlinie.setzen", zeile(Value::Null)).await;
    assert_eq!(i.cmd(&key, &m, "datei.ablegen", ablegen).await.0, 200);
    i.ende().await;
}

// ---------- Work 1b: Rücknahme of a Regel (#137, processes 6a, cases rn-xx) ----------

/// A Kontierungsregel drafted from a first Vorgang a person booked, switched on.
async fn kontierungsregel(i: &I, t: &str, m: &str) -> String {
    let b = i.beleg(t, m, "K-0", "119.00").await;
    i.ok(t, m, "buchung.erfassen", erfassung(&b, "K-0", "119.00")).await;
    i.zustellen().await;
    let e = i
        .q(
            t,
            m,
            "regel.entwurf_aus_vorgang",
            json!({ "vorgang_id": b["vorgang_id"] }),
        )
        .await;
    let r = i.ok(t, m, "regel.anlegen", json!({ "regel": e["regel"] })).await;
    let id = r["regel_id"].as_str().unwrap().to_string();
    i.ok(t, m, "regel.aktivieren", json!({ "regel_id": id })).await;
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
        self.q(
            t,
            m,
            "regel.ruecknahme_vorschau",
            json!({ "regel_id": id, "auswahl": a }),
        )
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
async fn a_paused_regel_is_taken_back_in_one_command() {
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
        .ok(&t, &m, "regel.anlegen", json!({ "regel": { "name": "Jede Buchung", "art": "automatisierung",
            "ausloeser": "buchung.gebucht", "aktion": { "command": "regel.pausieren", "payload": { "regel_id": id } } } }))
        .await;
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": folge["regel_id"] }))
        .await;
    // rn-02: active Regel: the preview warns, the Command is refused.
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(
        (v["anzahl"].as_u64(), codes(&v).contains(&"regel_aktiv".into())),
        (Some(3), true),
        "{v}"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "vorschau_hash": v["vorschau_hash"], "begruendung": "falsche Kategorie" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str(), r["next_step"].as_str()),
        (409, Some("conflict"), Some("Regel pausieren")),
        "{r}"
    );
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": id })).await;
    // rn-05: the preview twice: same hash, nothing changed.
    let mut db = i.admin().await;
    let vorher = zeilen_zahl(&mut db).await;
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(
        i.vorschau(&t, &m, &id, json!({})).await["vorschau_hash"],
        v["vorschau_hash"]
    );
    assert_eq!(zeilen_zahl(&mut db).await, vorher, "a preview changes nothing");
    assert_eq!(v["versionen"], json!([{ "version": 1, "buchungen": 3 }]));
    // rn-04: no hash, no Begründung.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "begruendung": "x" }),
        )
        .await;
    assert_eq!((s, r["next_step"].as_str()), (422, Some("Vorschau abrufen")), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "vorschau_hash": v["vorschau_hash"] }),
        )
        .await;
    assert_eq!((s, r["next_step"].as_str()), (422, Some("Begründung angeben")), "{r}");
    // rn-03, rn-06: a person corrects one Buchung after the preview: the old hash is stale; the
    // new preview skips it (bereits_storniert).
    let erste = v["faelle"].as_array().unwrap().last().unwrap()["buchung_id"].clone();
    i.ok(&t, &m, "buchung.stornieren", json!({ "buchung_id": erste })).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "vorschau_hash": v["vorschau_hash"], "begruendung": "falsche Kategorie" }),
        )
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Vorschau erneut ansehen")),
        "{r}"
    );
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(v["anzahl"], 2);
    assert_eq!(v["uebersprungen"][0]["grund"], "bereits_storniert", "{v}");
    assert_eq!(
        zeilen_zahl(&mut db).await,
        vorher + 1,
        "only the person's Storno was posted (Buchung and entry in, Vorgang out)"
    );
    i.zustellen().await;
    let fid = folge["regel_id"].as_str().unwrap().to_string();
    let vor_rn = regel_spuren(&mut db, &fid).await;
    assert!(vor_rn > 0, "the other Regel reacts to a person's Storno");
    // rn-01, rn-34: one Command, idempotent by key.
    let p = json!({ "regel_id": id, "vorschau_hash": v["vorschau_hash"], "begruendung": "falsche Kategorie" });
    let (s, r) = i.mit_schluessel(&t, &m, "regel.zuruecknehmen", p.clone(), "rn-1").await;
    assert_eq!(s, 200, "{r}");
    let (_, r2) = i.mit_schluessel(&t, &m, "regel.zuruecknehmen", p.clone(), "rn-1").await;
    assert_eq!(r2["ruecknahme_id"], r["ruecknahme_id"], "rn-34");
    assert_eq!(
        (r["anzahl"].as_u64(), r["stornos"].as_array().unwrap().len()),
        (Some(2), 2)
    );
    assert_eq!(r["vorgaenge"].as_array().unwrap().len(), 2);
    let n: i64 = sqlx::query_scalar("select count(*) from command_log where command = 'regel.zuruecknehmen'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 1, "one entry in the Verlauf");
    for s in r["stornos"].as_array().unwrap() {
        let (von, begr): (Uuid, Option<String>) = sqlx::query_as(
            "select b.storno_von, (select l.begruendung from command_log l where l.command = 'buchung.stornieren'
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
    for vg in r["vorgaenge"].as_array().unwrap() {
        let v = i.q(&t, &m, "vorgang.lesen", json!({ "vorgang_id": vg })).await;
        assert_ne!(v["zustand"], "gebucht", "{v}");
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
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "vorschau_hash": "anders", "begruendung": "falsche Kategorie" }),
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
    assert_eq!(v["anzahl"], 0);
    let (s, r4) = i
        .cmd(
            &t,
            &m,
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "vorschau_hash": v["vorschau_hash"], "begruendung": "noch mal" }),
        )
        .await;
    assert_eq!((s, r4["code"].as_str()), (409, Some("conflict")), "{r4}");
    assert!(r4["next_step"].as_str().unwrap().contains("bereits_storniert"), "{r4}");
    // rn-45: applying again needs the Regel on; rn-44: resumed unchanged warns.
    let rid = r["ruecknahme_id"].clone();
    let (s, r5) = i
        .cmd(
            &t,
            &m,
            "regel.erneut_anwenden",
            json!({ "regel_id": id, "ruecknahme_id": rid }),
        )
        .await;
    assert_eq!((s, r5["next_step"].as_str()), (409, Some("Regel fortsetzen")), "{r5}");
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": folge["regel_id"] }))
        .await;
    let a = i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": id })).await;
    assert!(codes(&a).contains(&"regel_unveraendert_nach_ruecknahme".into()), "{a}");
    // rn-45: the corrected Regel (up to 140.00) books the 130.00 Vorgang and leaves the 150.00 one.
    let mut regel = i.q(&t, &m, "regel.lesen", json!({ "regel_id": id })).await;
    regel["bedingung"]["alle"][2]["wert"] = json!("140.00");
    let neu = json!({ "name": regel["name"], "art": regel["art"], "ausloeser": regel["ausloeser"], "bedingung": regel["bedingung"], "aktion": regel["aktion"] });
    i.ok(&t, &m, "regel.aendern", json!({ "regel_id": id, "regel": neu }))
        .await;
    let rn = i.q(&t, &m, "regel.ruecknahmen", json!({ "regel_id": id })).await;
    let passt: Vec<bool> = rn[0]["vorgaenge"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["passt"].as_bool().unwrap())
        .collect();
    assert_eq!(passt.iter().filter(|p| **p).count(), 1, "{rn}");
    let e = i
        .ok(
            &t,
            &m,
            "regel.erneut_anwenden",
            json!({ "regel_id": id, "ruecknahme_id": rid }),
        )
        .await;
    assert_eq!(
        (
            e["gebucht"].as_array().unwrap().len(),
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
            "regel.anlegen",
            json!({ "regel": { "name": "Schleife", "art": "automatisierung", "ausloeser": "regel.pausiert",
            "aktion": { "command": "regel.zuruecknehmen", "payload": { "regel_id": "{{regel_id}}" } } } }),
        )
        .await;
    assert_eq!(
        (s, r6["next_step"].as_str()),
        (422, Some("andere Aktion wählen")),
        "{r6}"
    );
    // rn-41: unknown Regel and a Regel of another Mandant: the same answer.
    let (t2, m2) = i.gmbh("andere@example.com").await;
    let fremd = |rid: String| json!({ "payload": { "regel_id": rid } });
    let (s1, a1) = i
        .post(
            "/v1/queries/regel.ruecknahme_vorschau",
            &t2,
            Some(&m2),
            fremd(id.clone()),
        )
        .await;
    let (s2, a2) = i
        .post(
            "/v1/queries/regel.ruecknahme_vorschau",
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
async fn what_a_ruecknahme_skips_stays_and_is_listed() {
    let i = start().await;
    let (t, m) = i.gmbh("skip@example.com").await;
    i.ok(
        &t,
        &m,
        "stammdaten.setzen",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    i.ok(&t, &m, "stammdaten.ab_setzen", json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    i.ok(&t, &m, "organkreis.beantworten", json!({ "antwort": "nein" }))
        .await;
    // The Regel books Eingangsrechnungen as open (Verbindlichkeit).
    let b0 = i.beleg(&t, &m, "K-0", "119.00").await;
    let mut e0 = erfassung(&b0, "K-0", "119.00");
    e0["bezahlt"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.erfassen", e0).await;
    i.zustellen().await;
    let e = i
        .q(
            &t,
            &m,
            "regel.entwurf_aus_vorgang",
            json!({ "vorgang_id": b0["vorgang_id"] }),
        )
        .await;
    let id = i.ok(&t, &m, "regel.anlegen", json!({ "regel": e["regel"] })).await["regel_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": id })).await;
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
        "freigaberichtlinie.zelle_setzen",
        json!({ "freigabeklasse": "ledger_write", "spalte": "regel", "entscheidung": "fragt_nach" }),
    )
    .await;
    let best = i.beleg_am(&t, &m, "M-best", "121.00", "2026-05-06").await;
    i.zustellen().await;
    let offen = i
        .q(
            &t,
            &m,
            "bestaetigung.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "bestaetigung.annehmen",
        json!({ "bestaetigung_id": offen["zeilen"][0]["bestaetigung_id"] }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "freigaberichtlinie.zelle_setzen",
        json!({ "freigabeklasse": "ledger_write", "spalte": "regel", "entscheidung": "darf_allein" }),
    )
    .await;
    i.clock.set("2026-06-04T09:00:00Z".parse().unwrap());
    let t = i.anmelden("skip@example.com").await;
    let juni = i.beleg_am(&t, &m, "J-1", "130.00", "2026-06-03").await;
    i.zustellen().await;
    i.clock.set("2026-07-10T09:00:00Z".parse().unwrap());
    let t = i.anmelden("skip@example.com").await;
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": id })).await;
    let mut db = i.admin().await;
    // rn-14: a person books on the Beleg of a Buchung of the Regel too.
    i.ok(&t, &m, "buchung.buchen", json!({ "datum": "2026-05-05", "text": "Nachtrag", "belege": [mai[0]["beleg_id"]],
        "zeilen": [{ "konto": "6815", "seite": "soll", "betrag": "10.00" }, { "konto": "1800", "seite": "haben", "betrag": "10.00" }] })).await;
    // rn-13: a person pays one in cash (from the Kasse, D-279); rn-11: a person matches a bank
    // payment to another.
    i.ok(
        &t,
        &m,
        "kasse.anlegen",
        json!({ "name": "Kasse", "anfangsbestand": "1000.00", "eroeffnet_am": "2026-01-01" }),
    )
    .await;
    let bar = regel_buchung(&mut db, &mai[1]["vorgang_id"]).await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": bar }], "datum": "2026-05-10", "weg": "bar" }),
    )
    .await;
    let bank = regel_buchung(&mut db, &mai[2]["vorgang_id"]).await;
    let konto = i.ok(&t, &m, "bankkonto.anlegen", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 1), "anfangssaldo": "1000.00", "eroeffnet_am": "2026-01-01" })).await;
    let u = i.ok(&t, &m, "bankumsaetze.einliefern", json!({ "bankkonto_id": konto["bankkonto_id"],
        "anfangssaldo": { "betrag": "1000.00", "datum": "2026-05-12" }, "endsaldo": { "betrag": "879.00", "datum": "2026-05-12" },
        "umsaetze": [{ "buchungstag": "2026-05-12", "betrag": "-121.00", "name": "Energie Muster AG", "verwendungszweck": "M-bank" }] })).await;
    i.ok(
        &t,
        &m,
        "bankumsatz.zuordnen",
        json!({ "umsatz_id": u["umsatz_ids"][0], "posten": [bank] }),
    )
    .await;
    // rn-15, rn-16: April is transmitted; rn-21: June is freigegeben, not transmitted.
    i.ok(&t, &m, "meldung.extern_erfassen", json!({ "meldung": "ustva-2026-04", "uebermittelt_am": "2026-05-08", "transferticket": "et-april", "werte": { "83": "0.00" } })).await;
    let l = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-06" }))
        .await;
    i.ok(
        &t,
        &m,
        "meldung.freigeben",
        json!({ "meldung": "ustva-2026-06", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "geprueft": true }),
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
        let bid = regel_buchung(&mut db, &b["vorgang_id"]).await;
        let f = v["faelle"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["buchung_id"] == bid)
            .unwrap_or_else(|| panic!("{n}: {v}"));
        nach.insert(n.into(), (f["grund"].clone(), f["bezug"].clone()));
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
    let w: Vec<&Value> = v["warnungen"].as_array().unwrap().iter().collect();
    let text = |c: &str| {
        w.iter()
            .find(|x| x["code"] == c)
            .map(|x| x["text"].as_str().unwrap().to_string())
            .unwrap_or_default()
    };
    assert!(
        text("festgeschrieben_unberuehrt").contains("unverzüglich"),
        "rn-16: {v}"
    );
    assert!(text("festgeschrieben_unberuehrt").contains("§ 153 Abs. 1 AO"));
    assert!(!text("freigabe_verfaellt").is_empty(), "rn-21 in the preview");
    let april_z = v["zeitraeume"]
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
    let p = json!({ "regel_id": id, "auswahl": inkl, "vorschau_hash": "egal", "begruendung": "falsch" });
    let (tm, _) = i
        .mitglied(&t, &m, "ohne@example.com", json!({ "verwalten": true }))
        .await;
    let (s, r) = i.cmd(&tm, &m, "regel.zuruecknehmen", p.clone()).await;
    assert_eq!(r["code"], "needs_human", "rn-18 team member without Freigabe: {s} {r}");
    let (tf, _) = i
        .mitglied(
            &t,
            &m,
            "mitfreigabe@example.com",
            json!({ "verwalten": true, "freigabe": true }),
        )
        .await;
    let (_, r) = i.cmd(&tf, &m, "regel.zuruecknehmen", p.clone()).await;
    assert_eq!(r["code"], "second_factor_required", "rn-19: {r}");
    // The Rücknahme: two Stornos, every skipped Buchung untouched, the June Freigabe void.
    let r = i
        .ok(
            &t,
            &m,
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "vorschau_hash": v["vorschau_hash"], "begruendung": "falsche Kategorie" }),
        )
        .await;
    assert_eq!(r["anzahl"], 2, "{r}");
    assert!(codes(&r).contains(&"freigabe_verfaellt".into()), "rn-21: {r}");
    let l = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-06" }))
        .await;
    assert_eq!(l["zustand"], "entwurf", "rn-21");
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
    assert_eq!(vi["anzahl"], 1, "{vi}");
    let gesendet: i64 = sqlx::query_scalar("select count(*) from uebermittlung")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let r = i.ok(&t, &m, "regel.zuruecknehmen", json!({ "regel_id": id, "auswahl": inkl, "vorschau_hash": vi["vorschau_hash"], "begruendung": "falsche Kategorie" })).await;
    assert!(codes(&r).contains(&"berichtigung_noetig".into()), "{r}");
    let l = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-04" }))
        .await;
    assert_eq!(l["zustand"], "berichtigung_noetig");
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
        .bind(regel_buchung(&mut db, &april["vorgang_id"]).await)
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
        "stammdaten.setzen",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    i.ok(&t, &m, "stammdaten.ab_setzen", json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    i.ok(&t, &m, "organkreis.beantworten", json!({ "antwort": "nein" }))
        .await;
    let id = kontierungsregel(i, &t, &m).await;
    let april = i.beleg_am(&t, &m, "A-1", "119.00", "2026-04-01").await;
    i.zustellen().await;
    i.clock.set("2026-05-13T09:00:00Z".parse().unwrap());
    let t = i.anmelden(email).await;
    let mai = i.beleg_am(&t, &m, "M-1", "121.00", "2026-05-12").await;
    i.zustellen().await;
    i.clock.set("2026-06-10T09:00:00Z".parse().unwrap());
    let t = i.anmelden(email).await;
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": id })).await;
    for (z, am) in [("ustva-2026-04", "2026-05-08"), ("ustva-2026-05", "2026-06-09")] {
        // The values as computed, so the period stands as transmitted.
        let l = i.q(&t, &m, "meldung.lesen", json!({ "meldung": z })).await;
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
            "meldung.extern_erfassen",
            json!({ "meldung": z, "uebermittelt_am": am, "transferticket": format!("et-{z}"), "werte": werte }),
        )
        .await;
        assert_eq!(
            i.q(&t, &m, "meldung.lesen", json!({ "meldung": z })).await["zustand"],
            "uebermittelt"
        );
    }
    (t, m, id, [april, mai])
}

/// rn-17 to rn-19 (requirements session, condition a): a transmitted period is included only by a
/// human with the Freigabe right and the second factor, one by one; the included period gets the
/// Berichtigung of exactly that period (ustva-ber-004); a period not ticked stays untouched and is
/// listed as skipped.
#[tokio::test]
async fn transmitted_periods_are_included_one_by_one() {
    let i = start().await;
    let (t, m, id, [april, mai]) = zwei_uebermittelte(&i, "einzeln@example.com").await;
    let mut db = i.admin().await;
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(v["anzahl"], 0, "nothing preselected: {v}");
    let inkl = json!({ "festgeschrieben": ["ustva-2026-04"] });
    let p = json!({ "regel_id": id, "auswahl": inkl, "vorschau_hash": "egal", "begruendung": "falsch" });
    let (tm, _) = i
        .mitglied(&t, &m, "ohne-freigabe@example.com", json!({ "verwalten": true }))
        .await;
    assert_eq!(
        i.cmd(&tm, &m, "regel.zuruecknehmen", p.clone()).await.1["code"],
        "needs_human",
        "without the Freigabe right"
    );
    let (tf, _) = i
        .mitglied(
            &t,
            &m,
            "ohne-faktor@example.com",
            json!({ "verwalten": true, "freigabe": true }),
        )
        .await;
    assert_eq!(
        i.cmd(&tf, &m, "regel.zuruecknehmen", p).await.1["code"],
        "second_factor_required",
        "without the second factor"
    );
    let vi = i.vorschau(&t, &m, &id, inkl.clone()).await;
    assert_eq!(vi["anzahl"], 1, "{vi}");
    let r = i.ok(&t, &m, "regel.zuruecknehmen", json!({ "regel_id": id, "auswahl": inkl, "vorschau_hash": vi["vorschau_hash"], "begruendung": "falsche Kategorie" })).await;
    let a = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-04" }))
        .await;
    assert_eq!(
        (a["zustand"].as_str(), a["stand"]["werte"]["10"].as_str()),
        (Some("berichtigung_noetig"), Some("1")),
        "{a}"
    );
    let b = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-05" }))
        .await;
    assert_eq!(b["zustand"], "uebermittelt", "May untouched: {b}");
    let skip = r["uebersprungen"].as_array().unwrap();
    assert!(
        skip.iter()
            .any(|g| g["grund"] == "zeitraum_festgeschrieben" && g["bezug"] == "ustva-2026-05"),
        "{r}"
    );
    let mut storniert = vec![];
    for v in [&april, &mai] {
        let b = regel_buchung(&mut db, &v["vorgang_id"]).await;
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

/// ustva-ber-008 (requirements session, condition b): a Buchung in a year whose
/// Umsatzsteuererklärung is filed in the product or recorded as filed elsewhere, or in a locked
/// year (I-28), is never reversed, even when its period is included; with both, `jahr_gesperrt`.
#[tokio::test]
async fn the_yearly_return_or_a_locked_year_holds_back_an_included_period() {
    let i = start().await;
    let (t, m, id, _) = zwei_uebermittelte(&i, "jahr@example.com").await;
    let mut db = i.admin().await;
    let inkl = json!({ "festgeschrieben": ["ustva-2026-04", "ustva-2026-05"] });
    assert_eq!(i.vorschau(&t, &m, &id, inkl.clone()).await["anzahl"], 2);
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
                     select $1::uuid, max(seq) + 1, now(), '{}', 'jahr.festschreiben', '{\"jahr\": 2026}', '{}',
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
        assert_eq!(v["anzahl"], 0, "{fall}: nothing is reversed: {v}");
        assert!(
            v["faelle"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|f| f["grund"] == grund)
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
            "delete from command_log where mandant_id = $1::uuid and seq::text = $2 and command = 'jahr.festschreiben'",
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
async fn a_matched_payment_is_released_and_the_chain_is_chosen() {
    let i = start().await;
    let (t, m) = i.gmbh("kette@example.com").await;
    let b0 = i.beleg(&t, &m, "K-0", "119.00").await;
    let mut e0 = erfassung(&b0, "K-0", "119.00");
    e0["bezahlt"] = json!("noch_offen");
    i.ok(&t, &m, "buchung.erfassen", e0).await;
    i.zustellen().await;
    // rn-10: the shipped Regel matches the bank payment of the open Posten.
    let vorlage = i.q(&t, &m, "regel.vorlagen", json!({})).await;
    let bank = i
        .ok(&t, &m, "regel.anlegen", json!({ "regel": vorlage[0]["regel"] }))
        .await["regel_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": bank })).await;
    let konto = i.ok(&t, &m, "bankkonto.anlegen", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 1), "anfangssaldo": "1000.00", "eroeffnet_am": "2026-01-01" })).await;
    let u = i.ok(&t, &m, "bankumsaetze.einliefern", json!({ "bankkonto_id": konto["bankkonto_id"],
        "anfangssaldo": { "betrag": "1000.00", "datum": "2026-04-02" }, "endsaldo": { "betrag": "881.00", "datum": "2026-04-02" },
        "umsaetze": [{ "buchungstag": "2026-04-02", "betrag": "-119.00", "name": "Energie Muster AG", "verwendungszweck": "K-0" }] })).await;
    i.zustellen().await;
    let mut db = i.admin().await;
    let posten = regel_buchung(&mut db, &b0["vorgang_id"]).await;
    assert_eq!(
        i.q(&t, &m, "offener_posten.lesen", json!({ "posten_id": posten }))
            .await["zustand"],
        "ausgeglichen"
    );
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": bank })).await;
    let v = i.vorschau(&t, &m, &bank, json!({})).await;
    assert_eq!(
        (
            v["anzahl"].as_u64(),
            v["abgleiche"].as_u64(),
            v["faelle"][0]["ergebnis"].as_str()
        ),
        (Some(1), Some(1), Some("loesen")),
        "{v}"
    );
    let r = i
        .ok(
            &t,
            &m,
            "regel.zuruecknehmen",
            json!({ "regel_id": bank, "vorschau_hash": v["vorschau_hash"], "begruendung": "falscher Posten" }),
        )
        .await;
    assert!(codes(&r).contains(&"posten_wieder_offen".into()), "{r}");
    assert_eq!(
        i.q(&t, &m, "offener_posten.lesen", json!({ "posten_id": posten }))
            .await["zustand"],
        "offen"
    );
    let lebend: i64 = sqlx::query_scalar("select count(*) from zuordnung o where o.umsatz_id::text = $1 and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id)")
        .bind(u["umsatz_ids"][0].as_str().unwrap()).fetch_one(&mut db).await.unwrap();
    assert_eq!(lebend, 0, "the Bankumsatz is open again");
    // rn-27: a Folgeregel pays every Posten the Kontierungsregel books.
    let e = i
        .q(
            &t,
            &m,
            "regel.entwurf_aus_vorgang",
            json!({ "vorgang_id": b0["vorgang_id"] }),
        )
        .await;
    let id = i.ok(&t, &m, "regel.anlegen", json!({ "regel": e["regel"] })).await["regel_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": id })).await;
    // The Folgeregel pays in cash: from the Kasse (D-279).
    i.ok(
        &t,
        &m,
        "kasse.anlegen",
        json!({ "name": "Kasse", "anfangsbestand": "1000.00", "eroeffnet_am": "2026-01-01" }),
    )
    .await;
    let f = i.ok(&t, &m, "regel.anlegen", json!({ "regel": { "name": "Bar bezahlt", "art": "automatisierung", "ausloeser": "buchung.gebucht",
        "aktion": { "command": "zahlung.erfassen", "payload": { "posten": [{ "posten_id": "{{buchung_id}}" }], "datum": "2026-04-02", "weg": "bar" } } } })).await["regel_id"].as_str().unwrap().to_string();
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": f })).await;
    let b1 = i.beleg(&t, &m, "K-1", "121.00").await;
    i.zustellen().await;
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": id })).await;
    let r1 = regel_buchung(&mut db, &b1["vorgang_id"]).await;
    let v = i.vorschau(&t, &m, &id, json!({})).await;
    assert_eq!(
        (v["faelle"][0]["grund"].as_str(), v["faelle"][0]["bezug"].as_str()),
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
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "auswahl": ketten, "vorschau_hash": vk["vorschau_hash"], "begruendung": "falsch" }),
        )
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Folgeregel „Bar bezahlt“ pausieren")),
        "{r}"
    );
    // rn-29: both paused: the payment first, then the Buchung it rests on.
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": f })).await;
    let vk = i.vorschau(&t, &m, &id, ketten.clone()).await;
    let r = i
        .ok(
            &t,
            &m,
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "auswahl": ketten, "vorschau_hash": vk["vorschau_hash"], "begruendung": "falsch" }),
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
async fn a_key_asks_a_person_and_a_fault_leaves_nothing() {
    let i = start().await;
    let (t, m) = i.gmbh("schluessel-rn@example.com").await;
    let id = kontierungsregel(&i, &t, &m).await;
    for (n, brutto) in [("S-1", "100.00"), ("S-2", "110.00"), ("S-3", "120.00")] {
        i.beleg(&t, &m, n, brutto).await;
    }
    i.zustellen().await;
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": id })).await;
    let tab = i.q(&t, &m, "freigaberichtlinie.tabelle", json!({})).await;
    let zeile = tab["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["freigabeklasse"] == "sammelkorrektur")
        .unwrap()
        .clone();
    assert_eq!(
        (
            zeile["zellen"]["regel"]["fest"].as_bool(),
            zeile["zellen"]["regel"]["text"].as_str()
        ),
        (Some(true), Some("nie"))
    );
    assert_eq!(
        (
            zeile["zellen"]["api_schluessel"]["entscheidung"].as_str(),
            zeile["zellen"]["teammitglied"]["entscheidung"].as_str()
        ),
        (Some("fragt_nach"), Some("darf_allein"))
    );
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "freigaberichtlinie.zelle_setzen",
            json!({ "freigabeklasse": "sammelkorrektur", "spalte": "regel", "entscheidung": "darf_allein" }),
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
    let p = json!({ "regel_id": id, "vorschau_hash": v["vorschau_hash"], "begruendung": "falsch" });
    let (s, _) = i.cmd(&t, &m, "regel.zuruecknehmen", p.clone()).await;
    assert_eq!(s, 500);
    let (stornos, eintraege): (i64, i64) = sqlx::query_as("select (select count(*) from buchung where storno_von is not null), (select count(*) from command_log where command in ('regel.zuruecknehmen', 'buchung.stornieren'))")
        .fetch_one(&mut db).await.unwrap();
    assert_eq!((stornos, eintraege), (0, 0), "nothing posted, no entry");
    sqlx::raw_sql("drop trigger rn_fehler on buchung; drop function rn_fehler();")
        .execute(&mut db)
        .await
        .unwrap();
    let k = i.q(&t, &m, "verlauf.pruefen", json!({})).await;
    assert!(k["fault"].is_null(), "the chain verifies: {k}");
    // rn-39, rn-40.
    let key = i
        .ok(
            &t,
            &m,
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Skript", "freigabeklassen": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, r) = i.cmd(&key, &m, "regel.zuruecknehmen", p.clone()).await;
    assert_eq!(r["code"], "needs_human", "{r}");
    let offen = i
        .q(
            &t,
            &m,
            "bestaetigung.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    assert_eq!(
        (offen["gesamt"].as_u64(), offen["zeilen"][0]["command"].as_str()),
        (Some(1), Some("regel.zuruecknehmen")),
        "{offen}"
    );
    let alt = offen["zeilen"][0]["bestaetigung_id"].clone();
    assert!(
        r["next_step"].as_str().unwrap().contains(alt.as_str().unwrap()),
        "names the pending confirmation"
    );
    i.ok(&t, &m, "buchung.stornieren", json!({ "buchung_id": zweite }))
        .await;
    let (s, r) = i
        .cmd(&t, &m, "bestaetigung.annehmen", json!({ "bestaetigung_id": alt }))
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
            "regel.zuruecknehmen",
            json!({ "regel_id": id, "vorschau_hash": v["vorschau_hash"], "begruendung": "falsch" }),
        )
        .await;
    assert_eq!(r["code"], "needs_human");
    let offen = i
        .q(
            &t,
            &m,
            "bestaetigung.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    let neu = offen["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["bestaetigung_id"] != alt)
        .unwrap()["bestaetigung_id"]
        .clone();
    let a = i
        .ok(&t, &m, "bestaetigung.annehmen", json!({ "bestaetigung_id": neu }))
        .await;
    assert_eq!(a["ergebnis"]["anzahl"], 2, "{a}");
    let actor: Value = sqlx::query_scalar("select actor from command_log where command = 'regel.zuruecknehmen'")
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
            json!({ "verwalten": true, "freigabe": true }),
        )
        .await;
    // Both have the second factor, so a refusal is about the rights.
    i.faktor("lohn@example.com", &nur_lohn).await;
    i.faktor("freigabe@example.com", &nur_freigabe).await;
    let z = json!({ "zeitraum": "2026-01" });
    let filing = [
        (
            "lohnsteuer_anmeldung.freigeben",
            json!({ "zeitraum": "2026-01", "hash": "00", "geprueft": true }),
        ),
        ("lohnsteuer_anmeldung.uebermitteln", z.clone()),
        (
            "lohnsteuer_anmeldung.als_uebermittelt_vermerken",
            json!({ "zeitraum": "2026-01", "transferticket": "TT" }),
        ),
        (
            "lohnsteuer_anmeldung.extern_erfassen",
            json!({ "zeitraum": "2026-01", "uebermittelt_am": "2026-01-01", "transferticket": "TT", "werte": {} }),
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
            "/v1/queries/lohnsteuer_anmeldung.lesen",
            &nur_lohn,
            Some(&m),
            json!({ "payload": z }),
        )
        .await;
    assert!(s != 403, "{r}");
    let (s, _) = i
        .post(
            "/v1/queries/lohnsteuer_anmeldung.lesen",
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
            decuma_mandant::richtlinie::ist_lohn(e.name) || e.name == "mandant.exportieren",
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
    i.ok(&t, &m, "krankenkasse.anlegen", json!({ "gueltig_ab": "2026-01-01", "name": "Muster-Krankenkasse",
        "betriebsnummer": "00000001", "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50" }))
        .await;
    let (ohne, _) = i
        .mitglied(&t, &m, "ohne@example.com", json!({ "verwalten": true }))
        .await;
    let (mit, mit_z) = i
        .mitglied(&t, &m, "mit@example.com", json!({ "verwalten": true, "lohn": true }))
        .await;
    let v = i.q(&t, &m, "verlauf.liste", json!({})).await;
    let seq = v["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["command"] == "krankenkasse.anlegen")
        .unwrap()["seq"]
        .clone();
    let lesen = |tk: String| {
        let seq = seq.clone();
        let m = m.clone();
        let i = &i;
        async move {
            i.post(
                "/v1/queries/verlauf.lesen",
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
    assert_eq!(i.cmd(&ohne, &m, "mandant.exportieren", json!({})).await.0, 403);
    assert_eq!(i.cmd(&mit, &m, "mandant.exportieren", json!({})).await.0, 200);
    let regel = json!({ "regel": { "name": "Lauf", "art": "automatisierung", "ausloeser": "vorgang.bereit",
        "aktion": { "command": "lohnlauf.korrigieren", "payload": {} } } });
    let (s, r) = i.cmd(&ohne, &m, "regel.anlegen", regel.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    assert_eq!(i.cmd(&mit, &m, "regel.anlegen", regel).await.0, 200);
    i.ok(
        &t,
        &m,
        "zugriff.nur_lesen",
        json!({ "zugriff_id": mit_z, "nur_lesen": true }),
    )
    .await;
    let (s, r) = i
        .post(
            "/v1/queries/lohnlauf.lesen",
            &mit,
            Some(&m),
            json!({ "payload": { "monat": "2026-01" } }),
        )
        .await;
    assert!(s != 403, "{r}");
    assert_eq!(lesen(mit.clone()).await.0, 200);
    i.ende().await;
}

/// A member without "Sieht Lohn" sees a payroll Regel and its waiting confirmation without their
/// payload template, and no payroll Command or query among the tools of zugang.befehle (MCP).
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
    let vorlage = json!({ "monat": "{{beleg_id}}" });
    let r = i
        .ok(
            &t,
            &m,
            "regel.anlegen",
            json!({ "regel": { "name": "Lauf", "art": "automatisierung", "ausloeser": "vorgang.bereit",
            "aktion": { "command": "lohnlauf.korrigieren", "payload": vorlage } } }),
        )
        .await;
    let regel_id: Uuid = r["regel_id"].as_str().unwrap().parse().unwrap();
    let mut db = i.admin().await;
    sqlx::query(
        "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
         values ($1, $2, $3, 'lohnlauf.korrigieren', $4, 'lohn-test', 'offen', now())",
    )
    .bind(m.parse::<Uuid>().unwrap())
    .bind(Uuid::new_v4())
    .bind(regel_id)
    .bind(json!({ "monat": "2026-01" }))
    .execute(&mut db)
    .await
    .unwrap();
    for (tm, sichtbar) in [(&ohne, false), (&mit, true)] {
        let l = i.q(tm, &m, "regel.lesen", json!({ "regel_id": regel_id })).await;
        assert_eq!(l["aktion"]["payload"] == vorlage, sichtbar, "{l}");
        let l = i.q(tm, &m, "regel.liste", json!({})).await;
        assert_eq!(l["zeilen"][0]["aktion"]["payload"] == vorlage, sichtbar, "{l}");
        let b = i.q(tm, &m, "bestaetigung.liste", json!({})).await;
        assert_eq!(
            b["zeilen"][0]["payload"] == json!({ "monat": "2026-01" }),
            sichtbar,
            "{b}"
        );
        let befehle = i.q(tm, &m, "zugang.befehle", json!({})).await;
        let lohn = befehle
            .as_array()
            .unwrap()
            .iter()
            .any(|n| decuma_mandant::richtlinie::ist_lohn(n.as_str().unwrap()));
        assert_eq!(lohn, sichtbar, "{befehle}");
    }
    i.ende().await;
}

/// Audit (D-256): a Command marked for the second factor does not pass through a confirmation. A
/// Regel whose action creates an API-Schlüssel asks; a member without the factor who confirms it
/// is refused like the direct call.
#[tokio::test]
async fn a_confirmation_does_not_pass_a_second_factor_command_without_the_factor() {
    let i = start().await;
    let (t, m) = i.gmbh("inhaber-bf@example.com").await;
    let (tm, _) = i.mitglied(&t, &m, "ohne-faktor@example.com", Value::Null).await;
    let regel = |name: &str, command: &str, payload: Value| {
        json!({ "regel": { "name": name, "art": "automatisierung", "ausloeser": "regel.pausiert",
            "aktion": { "command": command, "payload": payload } } })
    };
    let a = i
        .ok(
            &t,
            &m,
            "regel.anlegen",
            regel(
                "Schlüssel",
                "api_schluessel.anlegen",
                json!({ "bezeichnung": "x", "freigabeklassen": [] }),
            ),
        )
        .await;
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": a["regel_id"] }))
        .await;
    let b = i
        .ok(&t, &m, "regel.anlegen", regel("Anstoß", "webhook.senden", json!({})))
        .await;
    i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": b["regel_id"] }))
        .await;
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": b["regel_id"] }))
        .await;
    i.zustellen().await;
    let offen = i
        .q(
            &tm,
            &m,
            "bestaetigung.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    assert_eq!(offen["gesamt"], 1, "{offen}");
    let (s, r) = i
        .cmd(
            &tm,
            &m,
            "bestaetigung.annehmen",
            json!({ "bestaetigung_id": offen["zeilen"][0]["bestaetigung_id"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("second_factor_required")), "{r}");
    i.ende().await;
}

// ---------- Berater, Prüfvermerk, Kanzlei (D-282) ----------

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
                "zugriff.einladen",
                json!({ "email": email, "art": "berater", "beruf": "steuerberater", "rechte": rechte }),
            )
            .await;
        let link = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
        if let Some(bt) = token {
            let (s, r) = self
                .post(
                    "/v1/commands/einladung.annehmen",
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
                "einladung.registrieren",
                json!({ "token": link, "passwort": PASSWORT, "beruf": beruf }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        let bt = self.anmelden(email).await;
        self.faktor(email, &bt).await;
        (bt, e)
    }
    async fn monatlich(&self, t: &str, m: &str) {
        self.ok(t, m, "stammdaten.ab_setzen", json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    }
    async fn kanzlei(&self, t: &str) -> Vec<Value> {
        let (s, r) = self
            .post("/v1/queries/kanzlei.liste", t, None, json!({ "payload": {} }))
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
            json!({ "email": "x@example.com", "art": "berater", "beruf": "steuerberater", "rechte": { "freigabe": true } }),
            "Freigabe",
        ),
        (json!({ "email": "x@example.com", "art": "berater" }), "Beruf"),
    ] {
        let (s, r) = i.cmd(&t, &m, "zugriff.einladen", p).await;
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
    assert_eq!(codes(&e), ["berater_verantwortung"]);
    let meiner = i.q(&bt, &m, "zugriff.meiner", json!({})).await;
    assert_eq!(
        (meiner["art"].as_str(), meiner["freigabe_erlaubt"].as_bool()),
        (Some("berater"), Some(false))
    );
    let z = i.q(&t, &m, "team.liste", json!({})).await["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["art"] == "berater")
        .unwrap()
        .clone();
    assert_eq!(z["beruf"], "steuerberater");
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "zugriff.rechte_setzen",
            json!({ "zugriff_id": z["id"], "rechte": { "freigabe": true } }),
        )
        .await;
    assert_eq!(s, 422);
    // R1: the ownership never goes to a Berater.
    let (s, r) = i
        .cmd(&t, &m, "inhaberschaft.uebertragen", json!({ "zugriff_id": z["id"] }))
        .await;
    assert_eq!(
        (s, r["detail"].as_str()),
        (409, Some("Die Inhaberschaft geht nicht an einen Berater.")),
        "{r}"
    );
    // Guard (audit): a Berater's Zugriff cannot hold the Freigabe switch even in the data, so no
    // reader of the stored rights (Rücknahme of transmitted periods, notifications) sees one.
    let mut db = i.admin().await;
    let r = sqlx::query("update zugriff set rechte = '{\"verwalten\":true,\"freigabe\":true}' where id = $1::uuid")
        .bind(z["id"].as_str().unwrap())
        .execute(&mut db)
        .await;
    assert!(r.is_err(), "a Berater's Zugriff stored the Freigabe");
    let l = i
        .q(&bt, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
        .await;
    let freigabe =
        json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "geprueft": true });
    let (s, r) = i.cmd(&bt, &m, "meldung.freigeben", freigabe.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    // The Prüfvermerk, by the person and by the Berater's own key.
    let pv = i
        .ok(
            &bt,
            &m,
            "pruefvermerk.festhalten",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "vorsteuer", "kommentar": "Vorsteuer geprüft" }),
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
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Kanzlei-Agent", "freigabeklassen": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let pk = i
        .ok(
            &key,
            &m,
            "pruefvermerk.festhalten",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "ganz" }),
        )
        .await;
    assert_eq!(pk["actor"]["kind"], "api_schluessel");
    // The Beruf is changed later: recorded, an earlier Prüfvermerk keeps its Beruf.
    i.ok(&bt, &m, "zugriff.beruf_aendern", json!({ "beruf": "buchhalter" }))
        .await;
    let neu = i
        .ok(
            &bt,
            &m,
            "pruefvermerk.festhalten",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "umsatz" }),
        )
        .await;
    let alle = i
        .q(&t, &m, "pruefvermerk.liste", json!({ "meldung": "ustva-2026-03" }))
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
    let v = i.q(&t, &m, "verlauf.liste", json!({})).await;
    assert!(
        v["zeilen"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["command"] == "zugriff.beruf_aendern"),
        "{v}"
    );
    // Accepting as Berater needs the confirmed Beruf.
    let e2 = i
        .ok(
            &t,
            &m,
            "zugriff.einladen",
            json!({ "email": "ohne@example.com", "art": "berater", "beruf": "steuerberater" }),
        )
        .await;
    let tok = e2["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
    let (s, r) = i
        .anon(
            "commands",
            "einladung.registrieren",
            json!({ "token": tok, "passwort": PASSWORT }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    // A team member records none.
    let (tm, _) = i.mitglied(&t, &m, "team@example.com", Value::Null).await;
    let (s, _) = i
        .cmd(
            &tm,
            &m,
            "pruefvermerk.festhalten",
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
    i.ok(&t, &m, "buchung.erfassen", erf).await;
    let alle = i
        .q(&t, &m, "pruefvermerk.liste", json!({ "meldung": "ustva-2026-03" }))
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
            "pruefvermerk.festhalten",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "umfang": "ganz" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    // Never a precondition: the Inhaber releases a Meldung without any Prüfvermerk.
    i.ok(&t, &m, "organkreis.beantworten", json!({ "antwort": "nein" }))
        .await;
    i.ok(
        &t,
        &m,
        "stammdaten.setzen",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    let l = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-02" }))
        .await;
    i.ok(
        &t,
        &m,
        "meldung.freigeben",
        json!({ "meldung": "ustva-2026-02", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "geprueft": true }),
    )
    .await;
    // The export of the whole Mandant: only for persons who see everything.
    let (s, r) = i.cmd(&bt, &m, "mandant.exportieren", json!({})).await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (
            403,
            Some("Bitte den Inhaber um den Export oder um das Recht „Sieht Lohn“.")
        ),
        "{r}"
    );
    assert!(r["detail"].as_str().unwrap().contains("alles"), "{r}");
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
    .bind(beleg["vorgang_id"].as_str().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    // And one payroll Rückfrage: counted only with "Sieht Lohn".
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am)
         values ($1::uuid, gen_random_uuid(), $2::uuid, 'lohn_zahl_arbeitnehmer', '[]', 'offen', now())",
    )
    .bind(&a)
    .bind(beleg["vorgang_id"].as_str().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    // A service to a business in another member state in February: the list of A then carries
    // the Zusammenfassende Meldung of Q1 too, which takes no Prüfvermerk and must not zero the
    // counts (UI check train 12, finding 26).
    i.ok(
        &ta,
        &a,
        "stammdaten.setzen",
        json!({ "ust_idnr": format!("DE{}", "0".repeat(9)) }),
    )
    .await;
    i.ok(&ta, &a, "rechnungsangaben.setzen", json!({ "absender": { "strasse": "Musterstraße 1", "plz": "12345", "ort": "Musterstadt", "email": "rechnung@example.com" } }))
        .await;
    let kunde = i
        .ok(&ta, &a, "geschaeftspartner.anlegen", json!({ "rollen": ["kunde"], "name": "Kunde FR", "strasse": "Beispielweg 2", "plz": "54321",
            "ort": "Beispielstadt", "kundenart": "unternehmer", "email_rechnung": "buchhaltung@example.com", "land": "FR", "sitz": "eu",
            "ust_idnr": "FR12345678901" })) // leakguard: allow (format pattern of the kb)
        .await;
    let e = i
        .ok(&ta, &a, "rechnung.entwurf_anlegen", json!({ "kunde_id": kunde["geschaeftspartner_id"], "leistungsdatum": "2026-02-10",
            "positionen": [{ "bezeichnung": "Leistung", "menge": "1", "einheit": "Stunde", "preis_netto": "100.00", "kategorie": "erloes_eu_unternehmer" }] }))
        .await;
    i.ok(
        &ta,
        &a,
        "rechnung.ausstellen",
        json!({ "rechnung_id": e["rechnung_id"] }),
    )
    .await;
    let zeilen = i.q(&ta, &a, "meldung.liste", json!({})).await;
    assert!(zeilen.to_string().contains("zm-2026-Q1"), "{zeilen}");
    let l = i
        .q(&bt, &a, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
        .await;
    i.ok(
        &bt,
        &a,
        "pruefvermerk.festhalten",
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
            za["rueckfragen_offen"].as_i64(),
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
    let za_id = i.q(&ta, &a, "team.liste", json!({})).await["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["art"] == "berater")
        .unwrap()["id"]
        .clone();
    i.ok(
        &ta,
        &a,
        "zugriff.rechte_setzen",
        json!({ "zugriff_id": za_id, "rechte": { "verwalten": true, "lohn": true } }),
    )
    .await;
    let liste = i.kanzlei(&bt).await;
    let za = liste.iter().find(|z| z["mandant_id"] == a).unwrap();
    assert_eq!(za["rueckfragen_offen"].as_i64(), Some(2), "{za}");
    // The Berater's own key of A reads the row of A only (I-01), and nothing else of the Account.
    let key = i
        .ok(
            &bt,
            &a,
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Agent", "freigabeklassen": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let mit_schluessel = i.kanzlei(&key).await;
    assert_eq!(mit_schluessel.len(), 1, "{mit_schluessel:?}");
    assert_eq!(mit_schluessel[0]["mandant_id"], a);
    // An agent on MCP finds it among its tools.
    let tools = i.q(&key, &a, "zugang.befehle", json!({})).await;
    assert!(
        tools.as_array().unwrap().iter().any(|n| n == "kanzlei.liste"),
        "{tools}"
    );
    for (kind, name) in [("queries", "mandant.liste"), ("commands", "mandant.anlegen")] {
        let (s, r) = i
            .post(
                &format!("/v1/{kind}/{name}"),
                &key,
                None,
                json!({ "payload": { "anzeigename": "X", "mandantenart": "juristische_person", "rechtsform": "gmbh" } }),
            )
            .await;
        assert_eq!(s, 403, "{name}: {r}");
    }
    // B revokes: B is gone from the list at once.
    let zid = i.q(&tb, &b, "team.liste", json!({})).await["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["art"] == "berater")
        .unwrap()["id"]
        .clone();
    i.ok(&tb, &b, "zugriff.entziehen", json!({ "zugriff_id": zid })).await;
    let liste = i.kanzlei(&bt).await;
    assert_eq!(liste.len(), 1);
    assert_eq!(liste[0]["mandant_id"], a);
    i.ende().await;
}

/// D-223: the ceiling of persons counts the Inhaber and open invitations; the 10th person is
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
            .exec_als(chef.clone(), &m, "zugriff.einladen", einladen(&format!("p{n}")))
            .await
            .unwrap();
        offen.push(r["einladung_id"].clone());
    }
    let e = i
        .exec_als(chef.clone(), &m, "zugriff.einladen", einladen("p11"))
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
        "einladung.zurueckziehen",
        json!({ "einladung_id": offen[0] }),
    )
    .await
    .unwrap();
    i.exec_als(chef.clone(), &m, "zugriff.einladen", einladen("p11"))
        .await
        .unwrap();
    // Lowered (hosted edition): everyone stays, no one more is invited, the refusal says "schreib uns".
    grenze(&mut i, 3, true);
    assert_eq!(i.q(&t, &m, "team.liste", json!({})).await["gesamt"], 10);
    let e = i
        .exec_als(chef.clone(), &m, "zugriff.einladen", einladen("p12"))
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
        .exec_als(chef, &m, "einladung.erneut_senden", json!({ "einladung_id": offen[1] }))
        .await
        .unwrap_err();
    assert_eq!(e.code, decuma_commands::Code::Conflict, "{e:?}");
    i.ende().await;
}

/// R1 "Inhaberschaft übertragen" (D-267, architecture section 12): only to a team member whose
/// Zugriff is accepted, only by the Inhaber, only with the second factor, at once; the former
/// Inhaber stays with Verwalten and gives no Freigabe afterwards.
#[tokio::test]
async fn ownership_goes_to_an_accepted_team_member_only_and_the_former_inhaber_keeps_verwalten() {
    let i = start().await;
    let (t, m) = i.gmbh("alt@example.com").await;
    i.ok(&t, &m, "stammdaten.ab_setzen", json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let (neu, z) = i.mitglied(&t, &m, "neu@example.com", Value::Null).await;
    let (andere, z2) = i.mitglied(&t, &m, "andere@example.com", Value::Null).await;
    i.faktor("andere@example.com", &andere).await;
    let offen = i
        .ok(&t, &m, "zugriff.einladen", json!({ "email": "offen@example.com" }))
        .await;
    // A pending invitation is no team member: refused.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "inhaberschaft.uebertragen",
            json!({ "zugriff_id": offen["einladung_id"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    // Anyone but the Inhaber: refused, also a team member with Verwalten and the second factor.
    let (s, r) = i
        .cmd(&andere, &m, "inhaberschaft.uebertragen", json!({ "zugriff_id": z }))
        .await;
    assert_eq!(s, 403, "{r}");
    // A revoked Zugriff is no team member either.
    i.ok(&t, &m, "zugriff.entziehen", json!({ "zugriff_id": z2 })).await;
    let (s, r) = i
        .cmd(&t, &m, "inhaberschaft.uebertragen", json!({ "zugriff_id": z2 }))
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    // Transferred at once; the new Inhaber is the team list's Inhaber.
    let alt_id = i
        .ok(&t, &m, "inhaberschaft.uebertragen", json!({ "zugriff_id": z }))
        .await["zugriff_id"]
        .clone();
    let team = i.q(&neu, &m, "team.liste", json!({})).await;
    let zeilen = team["zeilen"].as_array().unwrap();
    assert_eq!(zeilen[0]["art"], "inhaber");
    assert_eq!(zeilen[0]["email"], "neu@example.com");
    let alt = zeilen.iter().find(|x| x["email"] == "alt@example.com").unwrap();
    assert_eq!(alt["id"], alt_id);
    assert_eq!(
        (
            alt["rechte"]["verwalten"].as_bool(),
            alt["rechte"]["freigabe"].as_bool()
        ),
        (Some(true), Some(false))
    );
    assert!(
        !zeilen
            .iter()
            .any(|x| x["email"] == "neu@example.com" && x["art"] == "teammitglied")
    );
    // The former Inhaber: Verwalten works, the Freigabe does not, the transfer neither.
    i.ok(
        &t,
        &m,
        "stammdaten.setzen",
        json!({ "anzeigename": "Muster Zwei GmbH" }),
    )
    .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "meldung.freigeben",
            json!({ "meldung": "ustva-2026-03", "hash": "00", "werte": {}, "geprueft": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let (s, _) = i
        .cmd(&t, &m, "inhaberschaft.uebertragen", json!({ "zugriff_id": alt_id }))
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
            "account.registrieren",
            json!({ "email": "ohne@example.com", "passwort": PASSWORT })
        )
        .await
        .0,
        200
    );
    let link = i.post_an("ohne@example.com").last().unwrap().link.clone().unwrap();
    let token = link.split("token=").nth(1).unwrap();
    i.anon("commands", "account.email_bestaetigen", json!({ "token": token }))
        .await;
    let t = i.anmelden("ohne@example.com").await;
    let (s, r) = i
        .post(
            "/v1/commands/mandant.anlegen",
            &t,
            None,
            json!({ "payload": { "anzeigename": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let (_, z) = i.mitglied(&t, &m, "neu@example.com", Value::Null).await;
    let (s, r) = i
        .cmd(&t, &m, "inhaberschaft.uebertragen", json!({ "zugriff_id": z }))
        .await;
    assert_eq!(r["code"].as_str(), Some("second_factor_required"), "{s} {r}");
    let team = i.q(&t, &m, "team.liste", json!({})).await;
    assert_eq!(team["zeilen"][0]["email"], "ohne@example.com", "nothing changed");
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
                    .cmd(
                        tk,
                        &m,
                        "api_schluessel.anlegen",
                        json!({ "bezeichnung": "x", "freigabeklassen": [] }),
                    )
                    .await;
                assert_eq!(r["code"], "second_factor_required", "{s} {r}");
            }
        }
        i.faktor(&email, &tok).await;
        let k = i
            .ok(
                &tok,
                &m,
                "api_schluessel.anlegen",
                json!({ "bezeichnung": n, "freigabeklassen": ["ledger_write"] }),
            )
            .await;
        keys.push((tok, zugriff, k["id"].clone(), k["token"].as_str().unwrap().to_string()));
    }
    let ablegen =
        json!({ "medientyp": "application/pdf", "inhalt": base64::engine::general_purpose::STANDARD.encode(pdf("K")) });
    let (ta, _, ka_id, ka) = &keys[0];
    let (_, zb, kb_id, kb) = &keys[1];
    let (_, zc, _, kc) = &keys[2];
    assert_eq!(i.cmd(ka, &m, "datei.ablegen", ablegen.clone()).await.0, 200);
    // A member lists and revokes only their own key.
    let l = i.q(ta, &m, "api_schluessel.liste", json!({})).await;
    let ids: Vec<&Value> = l["zeilen"].as_array().unwrap().iter().map(|z| &z["id"]).collect();
    assert_eq!(ids, [ka_id], "{l}");
    let (s, _) = i.cmd(ta, &m, "api_schluessel.widerrufen", json!({ "id": kb_id })).await;
    assert_eq!(s, 404);
    // The Inhaber sees and revokes every key.
    assert_eq!(i.q(&t, &m, "api_schluessel.liste", json!({})).await["gesamt"], 3);
    i.ok(&t, &m, "api_schluessel.widerrufen", json!({ "id": ka_id })).await;
    assert_ne!(i.cmd(ka, &m, "datei.ablegen", ablegen.clone()).await.0, 200);
    // Read-only: the creator's key writes nothing from the next request.
    assert_eq!(i.cmd(kb, &m, "datei.ablegen", ablegen.clone()).await.0, 200);
    i.ok(
        &t,
        &m,
        "zugriff.nur_lesen",
        json!({ "zugriff_id": zb, "nur_lesen": true }),
    )
    .await;
    assert_eq!(i.cmd(kb, &m, "datei.ablegen", ablegen.clone()).await.0, 403);
    // Revoked: the key is refused.
    i.ok(&t, &m, "zugriff.entziehen", json!({ "zugriff_id": zc })).await;
    let (s, r) = i.cmd(kc, &m, "datei.ablegen", ablegen).await;
    assert_eq!(s, 401, "{r}");
    i.ende().await;
}

/// `ereignis.holen` (docs/sdk.md, "Polling instead of webhooks"): the Events of the own Mandant
/// after a cursor, oldest first, with the body a webhook receives; paging reads each Event once,
/// a type filter moves the cursor past the other types, another Mandant's Events never show.
#[tokio::test]
async fn ereignis_holen_pages_the_webhook_bodies_of_the_own_mandant_by_cursor() {
    let i = start().await;
    let (t, m) = i.gmbh("holen@example.com").await;
    let (t2, m2) = i.gmbh("fremd@example.com").await;
    for nr in ["", "12345"] {
        i.ok(&t, &m, "stammdaten.setzen", json!({ "steuernummer": nr })).await;
    }
    i.ok(&t2, &m2, "stammdaten.setzen", json!({ "steuernummer": "" })).await;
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
    .map(|(id, typ, daten)| json!({ "id": id, "typ": typ, "daten": daten }))
    .collect();
    assert!(erwartet.len() >= 2, "{erwartet:?}");
    let ohne_at = |e: &Value| json!({ "id": e["id"], "typ": e["typ"], "daten": e["daten"] });

    let (mut cursor, mut gelesen) = (0, vec![]);
    loop {
        let a = i
            .q(&t, &m, "ereignis.holen", json!({ "nach": cursor, "anzahl": 1 }))
            .await;
        gelesen.extend(a["ereignisse"].as_array().unwrap().iter().map(ohne_at));
        cursor = a["cursor"].as_i64().unwrap();
        if a["mehr"] == false {
            break;
        }
    }
    assert_eq!(gelesen, erwartet);
    let alle = i.q(&t, &m, "ereignis.holen", json!({ "anzahl": 500 })).await;
    assert_eq!(alle["cursor"], cursor);
    assert!(alle["ereignisse"][0]["at"].is_string(), "{alle}");
    let leer = i.q(&t, &m, "ereignis.holen", json!({ "nach": cursor })).await;
    assert_eq!(
        (leer["ereignisse"].as_array().unwrap().len(), &leer["cursor"]),
        (0, &json!(cursor))
    );

    let nur = i
        .q(&t, &m, "ereignis.holen", json!({ "typen": ["webhook.pausiert"] }))
        .await;
    assert_eq!(nur["ereignisse"].as_array().unwrap().len(), 0, "{nur}");
    assert_eq!(
        nur["cursor"], cursor,
        "the filter moves the cursor past the other types"
    );

    let fremd = i.q(&t2, &m2, "ereignis.holen", json!({})).await;
    let fremde_ids: Vec<&Value> = fremd["ereignisse"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["id"])
        .collect();
    assert!(!fremde_ids.is_empty() && erwartet.iter().all(|e| !fremde_ids.contains(&&e["id"])));

    let (s, r) = i
        .post(
            "/v1/queries/ereignis.holen",
            &t,
            Some(&m),
            json!({ "payload": { "typen": ["gibt.es_nicht"] } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ende().await;
}

/// Review of ADR 0047 ("tool lists show only what the credential can run"): a team member's key
/// acts within the member's rights as they are now (Richtlinie::decide), so zugang.befehle (and
/// with it MCP tools/list and zugang.werkzeuge) must not offer it a Command those rights refuse.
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
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Skript", "freigabeklassen": ["ledger_write"] }),
        )
        .await;
    let key = key["token"].as_str().unwrap().to_string();
    let befehle = async || {
        let l = i.q(&key, &m, "zugang.befehle", json!({})).await;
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
        "zugriff.rechte_setzen",
        json!({ "zugriff_id": z, "rechte": { "verwalten": false } }),
    )
    .await;
    let (s, r) = i
        .cmd(&key, &m, "stammdaten.setzen", json!({ "anzeigename": "X" }))
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let b = befehle().await;
    assert!(!b.contains(&"stammdaten.setzen".to_string()), "{b:?}");
    // Nur lesen: the key runs no Command at all, so it lists none.
    i.ok(
        &t,
        &m,
        "zugriff.nur_lesen",
        json!({ "zugriff_id": z, "nur_lesen": true }),
    )
    .await;
    let ablegen =
        json!({ "medientyp": "application/pdf", "inhalt": base64::engine::general_purpose::STANDARD.encode(pdf("R")) });
    assert_eq!(i.cmd(&key, &m, "datei.ablegen", ablegen).await.0, 403);
    let b = befehle().await;
    assert!(b.is_empty(), "{b:?}");
    i.ende().await;
}
