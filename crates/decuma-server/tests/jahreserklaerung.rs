//! Year-end 2 (#132), the Umsatzsteuererklärung: one path through the Commands against a local
//! instance with the clock set. Amounts are round and synthetic. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_core::{SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

const PASSWORT: &str = "Muster-Passwort-4711";

struct I {
    _clock: Arc<SettableClock>,
    _db: DevDatabase,
    url: String,
    app: App,
    http: reqwest::Client,
}

async fn start(zeit: &str) -> I {
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").unwrap())
        .await
        .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new(zeit.parse().unwrap()));
    decuma_regelwerk::laden(&pool, &decuma_regelwerk::eingebaut(), decuma_core::Clock::now(&*clock))
        .await
        .unwrap();
    let dir = std::env::temp_dir().join(format!("decuma-test-ablage-{}", Uuid::new_v4().simple()));
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", dir.display())).unwrap();
    let app = App::open(pool, clock.clone(), decuma_server::registry("").unwrap(), ablage, true).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = decuma_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    I {
        _clock: clock,
        _db: db,
        url,
        app,
        http: reqwest::Client::new(),
    }
}

impl I {
    async fn post(&self, path: &str, token: Option<&str>, mandant: Option<&str>, payload: Value) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}{path}", self.url))
            .json(&json!({ "payload": payload }))
            .header("accept-language", "de");
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        if let Some(m) = mandant {
            r = r.header("decuma-mandant", m);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn cmd(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/commands/{name}"), Some(t), Some(m), p).await
    }
    async fn ok(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.cmd(t, m, name, p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn query(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/queries/{name}"), Some(t), Some(m), p).await
    }
    async fn gmbh(&self) -> (String, String) {
        let email = "inhaberin@example.org";
        self.post(
            "/v1/commands/account.registrieren",
            None,
            None,
            json!({ "email": email, "passwort": PASSWORT }),
        )
        .await;
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        self.post(
            "/v1/commands/account.email_bestaetigen",
            None,
            None,
            json!({ "token": link.split("token=").nth(1).unwrap() }),
        )
        .await;
        let (_, r) = self
            .post(
                "/v1/commands/sitzung.anmelden",
                None,
                None,
                json!({ "email": email, "passwort": PASSWORT }),
            )
            .await;
        let t = r["token"].as_str().unwrap().to_string();
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        let (s, r) = self
            .post(
                "/v1/commands/mandant.anlegen",
                Some(&t),
                None,
                json!({ "anzeigename": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        let m = r["mandant_id"].as_str().unwrap().to_string();
        self.ok(
            &t,
            &m,
            "stammdaten.setzen",
            json!({ "steuernummer": "Muster-Steuernummer" }),
        )
        .await;
        self.ok(
            &t,
            &m,
            "stammdaten.ab_setzen",
            json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false }),
        )
        .await;
        self.ok(&t, &m, "organkreis.beantworten", json!({ "antwort": "nein" }))
            .await;
        (t, m)
    }
}

/// A year before Decuma keeps the books is refused like its Jahresabschluss (the product offers
/// no 2025 return); the Freigabe is refused while Voranmeldungen are open, naming them; with all
/// twelve recorded as filed elsewhere the return goes through Freigabe, input sheet and
/// Transferticket and is locked.
#[tokio::test]
async fn umsatzsteuererklaerung_from_the_open_months_to_the_lock() {
    let i = start("2027-03-01T09:00:00Z").await;
    let (t, m) = i.gmbh().await;

    let (s, r) = i
        .query(&t, &m, "umsatzsteuererklaerung.lesen", json!({ "jahr": 2025 }))
        .await;
    assert_eq!(s, 409, "{r}");
    assert!(r.to_string().contains("ab 2026"), "{r}");

    let (s, l) = i
        .query(&t, &m, "umsatzsteuererklaerung.lesen", json!({ "jahr": 2026 }))
        .await;
    assert_eq!(s, 200, "{l}");
    assert_eq!(l["zustand"], "entwurf");
    assert_eq!(l["abstimmung"]["offen"].as_array().unwrap().len(), 12);
    assert_eq!(l["abschluss"], "0.00");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "umsatzsteuererklaerung.freigeben",
            json!({ "jahr": 2026, "hash": l["stand_hash"], "geprueft": true }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    assert!(r.to_string().contains("2026-01"), "{r}");

    for n in 1..=12 {
        i.ok(
            &t,
            &m,
            "meldung.extern_erfassen",
            json!({ "meldung": format!("ustva-2026-{n:02}"), "uebermittelt_am": "2027-01-11",
                "transferticket": format!("et-{n}"), "werte": { "83": "0.00" } }),
        )
        .await;
    }
    let (_, l) = i
        .query(&t, &m, "umsatzsteuererklaerung.lesen", json!({ "jahr": 2026 }))
        .await;
    assert!(l["abstimmung"]["offen"].as_array().unwrap().is_empty(), "{l}");
    assert_eq!(l["vorauszahlungssoll"], "0.00");
    let r = i
        .ok(
            &t,
            &m,
            "umsatzsteuererklaerung.freigeben",
            json!({ "jahr": 2026, "hash": l["stand_hash"], "geprueft": true }),
        )
        .await;
    assert_eq!(r["meldung"], "ust-2026");
    let b = i
        .ok(&t, &m, "umsatzsteuererklaerung.uebermitteln", json!({ "jahr": 2026 }))
        .await;
    let blatt: Vec<String> = b["eingabeblatt"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z[1].as_str().unwrap().to_string())
        .collect();
    assert!(
        blatt.contains(&"816".to_string()) && blatt.contains(&"820".to_string()),
        "{b}"
    );
    let v = i
        .ok(
            &t,
            &m,
            "umsatzsteuererklaerung.als_uebermittelt_vermerken",
            json!({ "jahr": 2026, "transferticket": "et-jahr" }),
        )
        .await;
    assert_eq!(v["abschluss"], "0.00");
    let (_, l) = i
        .query(&t, &m, "umsatzsteuererklaerung.lesen", json!({ "jahr": 2026 }))
        .await;
    assert_eq!(l["zustand"], "uebermittelt");
}

/// Körperschaftsteuer and Gewerbesteuer before the Jahresabschluss is aufgestellt wait for it; an
/// Angabe on a computed line and a Hebesatz below the floor of its year are refused; the amount on
/// the flag of a verdeckte Gewinnausschüttung is taken from a person.
#[tokio::test]
async fn income_tax_returns_wait_for_the_jahresabschluss_and_check_angaben() {
    let i = start("2027-03-01T09:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let (s, r) = i.query(&t, &m, "ertragsteuern.lesen", json!({ "jahr": 2026 })).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["zustand"], "wartet_auf_jahresabschluss");
    let angabe = |zeile: &str, art: &str, wert: Value| json!({ "meldungsart": art, "jahr": 2026, "zeile": zeile, "wert": wert, "grund": "Bescheid 2025" });
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "meldung.angabe_setzen",
            angabe("jahresueberschuss", "koerperschaftsteuererklaerung", json!("1.00")),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "meldung.angabe_setzen",
            angabe("hebesatz", "gewerbesteuererklaerung", json!("150")),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r.to_string().contains("200 Prozent"), "{r}");
    i.ok(
        &t,
        &m,
        "meldung.angabe_setzen",
        angabe("verlustvortrag", "koerperschaftsteuererklaerung", json!("0.00")),
    )
    .await;
    i.ok(
        &t,
        &m,
        "meldung.angabe_setzen",
        angabe(
            "verdeckte_gewinnausschuettung",
            "koerperschaftsteuererklaerung",
            json!("0.00"),
        ),
    )
    .await;
}
