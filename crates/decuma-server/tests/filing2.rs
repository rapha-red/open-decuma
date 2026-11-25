//! Filing 2 (#127): the Zusammenfassende Meldung by hand, its Fristen, and the upload files: one
//! test per acceptance criterion without a screen, against a local instance with the clock set; no
//! test needs the network. Amounts and USt-IdNrn. are synthetic. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_core::{Clock as _, SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

const FR: &str = "FR12345678901"; // leakguard: allow (format pattern of the kb)
const NL: &str = "NL123456789B01"; // leakguard: allow (format pattern of the kb)

const PASSWORT: &str = "Muster-Passwort-4711";

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    clock: Arc<SettableClock>,
    http: reqwest::Client,
    /// The second-factor secret per address, for a later sign-in (ADR 0036).
    geheimnisse: std::sync::Mutex<std::collections::HashMap<String, String>>,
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
    let ablage_dir = std::env::temp_dir().join(format!("decuma-test-ablage-{}", Uuid::new_v4().simple()));
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", ablage_dir.display())).unwrap();
    let app = App::open(pool, clock.clone(), decuma_server::registry("").unwrap(), ablage, true).unwrap();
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
        geheimnisse: Default::default(),
    }
}

#[allow(dead_code)]
fn codes(r: &Value) -> Vec<String> {
    r["warnungen"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| w["code"].as_str().unwrap().to_string())
        .collect()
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
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.post(&format!("/v1/queries/{name}"), Some(t), Some(m), p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    /// Moves the clock and signs in again (the session would have expired).
    async fn uhr(&self, zeit: &str, email: &str) -> String {
        self.clock.set(zeit.parse().unwrap());
        let code = self
            .geheimnisse
            .lock()
            .unwrap()
            .get(email)
            .map(|g| decuma_mandant::totp_code(g, self.clock.now()).unwrap());
        let (_, r) = self
            .post(
                "/v1/commands/sitzung.anmelden",
                None,
                None,
                json!({ "email": email, "passwort": PASSWORT, "code": code }),
            )
            .await;
        r["token"].as_str().unwrap().to_string()
    }
    fn post_eingang(&self) -> Vec<decuma_ports::Nachricht> {
        self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste()
    }
    /// A monthly GmbH with Steuernummer, USt-IdNr. and sender address, the Organkreis answered;
    /// `ku`: Kleinunternehmer, `art`: soll or ist.
    async fn mandant(&self, email: &str, ku: bool, art: &str) -> (String, String) {
        self.post(
            "/v1/commands/account.registrieren",
            None,
            None,
            json!({ "email": email, "passwort": PASSWORT }),
        )
        .await;
        let link = self
            .post_eingang()
            .iter()
            .rev()
            .find(|n| n.an == email)
            .unwrap()
            .link
            .clone()
            .unwrap();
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
        let g = decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        self.geheimnisse.lock().unwrap().insert(email.into(), g);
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
            json!({ "steuernummer": "Muster-Steuernummer", "ust_idnr": format!("DE{}", "0".repeat(9)) }),
        )
        .await;
        self.ok(
            &t,
            &m,
            "stammdaten.ab_setzen",
            json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": art, "voranmeldungszeitraum": "monat", "kleinunternehmer": ku }),
        )
        .await;
        self.ok(&t, &m, "organkreis.beantworten", json!({ "antwort": "nein" }))
            .await;
        self.ok(
            &t,
            &m,
            "rechnungsangaben.setzen",
            json!({ "absender": { "strasse": "Musterstraße 1", "plz": "12345", "ort": "Musterstadt", "email": "rechnung@example.com" } }),
        )
        .await;
        (t, m)
    }
    async fn kunde(&self, t: &str, m: &str, extra: Value) -> String {
        let mut p = json!({ "rollen": ["kunde"], "name": "Beispiel AG", "strasse": "Beispielweg 2", "plz": "54321",
            "ort": "Beispielstadt", "kundenart": "unternehmer", "email_rechnung": "buchhaltung@example.com" });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        self.ok(t, m, "geschaeftspartner.anlegen", p).await["geschaeftspartner_id"]
            .as_str()
            .unwrap()
            .into()
    }
    async fn eu_kunde(&self, t: &str, m: &str, land: &str, ust_idnr: &str) -> String {
        self.kunde(
            t,
            m,
            json!({ "name": format!("Kunde {land}"), "land": land, "sitz": "eu", "ust_idnr": ust_idnr }),
        )
        .await
    }
    /// A Rechnung for a service to a business in another member state, issued; returns it.
    async fn leistung(&self, t: &str, m: &str, kunde: &str, leistung: &str, netto: &str) -> Value {
        let e = self
            .ok(t, m, "rechnung.entwurf_anlegen", json!({ "kunde_id": kunde, "leistungsdatum": leistung,
                "positionen": [{ "bezeichnung": "Beratung", "menge": "1", "einheit": "Stunde", "preis_netto": netto, "kategorie": "erloes_eu_unternehmer" }] }))
            .await;
        self.ok(t, m, "rechnung.ausstellen", json!({ "rechnung_id": e["rechnung_id"] }))
            .await
    }
    /// Storno of a Rechnung wrong from the start: it counts in the original's period.
    async fn storno(&self, t: &str, m: &str, r: &Value) {
        let s = self
            .ok(
                t,
                m,
                "rechnung.stornieren",
                json!({ "rechnung_id": r["rechnung_id"], "grund": "neu_ausstellen" }),
            )
            .await;
        self.ok(t, m, "rechnung.ausstellen", json!({ "rechnung_id": s["rechnung_id"] }))
            .await;
    }
    async fn zm(&self, t: &str, m: &str, meldung: &str) -> Value {
        self.q(t, m, "zusammenfassende_meldung.lesen", json!({ "meldung": meldung }))
            .await
    }
    async fn zm_freigeben(&self, t: &str, m: &str, meldung: &str) -> (u16, Value) {
        let l = self.zm(t, m, meldung).await;
        self.cmd(
            t,
            m,
            "zusammenfassende_meldung.freigeben",
            json!({ "meldung": meldung, "hash": l["stand_hash"], "geprueft": true }),
        )
        .await
    }
    /// Release, start by hand and record the Transferticket.
    async fn zm_uebermitteln(&self, t: &str, m: &str, meldung: &str, ticket: &str) {
        let (s, r) = self.zm_freigeben(t, m, meldung).await;
        assert_eq!(s, 200, "{r}");
        self.ok(
            t,
            m,
            "zusammenfassende_meldung.uebermitteln",
            json!({ "meldung": meldung }),
        )
        .await;
        self.ok(
            t,
            m,
            "zusammenfassende_meldung.als_uebermittelt_vermerken",
            json!({ "meldung": meldung, "transferticket": ticket }),
        )
        .await;
    }
    async fn va_uebermitteln(&self, t: &str, m: &str, meldung: &str) {
        let l = self.q(t, m, "meldung.lesen", json!({ "meldung": meldung })).await;
        self.ok(
            t,
            m,
            "meldung.freigeben",
            json!({ "meldung": meldung, "hash": l["stand_hash"], "werte": l["stand"]["werte"], "geprueft": true }),
        )
        .await;
        self.ok(
            t,
            m,
            "meldung.uebermitteln",
            json!({ "meldung": meldung, "weg": "von_hand" }),
        )
        .await;
        self.ok(
            t,
            m,
            "meldung.als_uebermittelt_vermerken",
            json!({ "meldung": meldung, "transferticket": "et-va" }),
        )
        .await;
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.ablage_dir);
        self.db.drop().await.unwrap();
    }
}

fn kz21(l: &Value) -> Value {
    l["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["schluessel"] == "21")
        .unwrap()["gemeldet"]
        .clone()
}

/// By hand under Istversteuerung: services to two Kunden in other member states in October and
/// November, one paid only in February; the Zusammenfassende Meldung of the fourth quarter has one
/// line per USt-IdNr. (kb zusammenfassende-meldung.md, "Anwendung"), equal to Kennzahl 21 of the
/// months, its own Frist on 25 January, and goes Freigabe, input sheet, Transferticket. The upload
/// file is refused before the Freigabe and, the layout not being confirmed, after it.
#[tokio::test(flavor = "multi_thread")]
async fn zm_by_hand_from_rechnung_to_transmitted() {
    let i = start("2026-11-20T09:00:00Z").await;
    let (t, m) = i.mandant("zm@example.com", false, "ist").await;
    let fr = i.eu_kunde(&t, &m, "FR", FR).await;
    let nl = i.eu_kunde(&t, &m, "NL", NL).await;
    i.leistung(&t, &m, &fr, "2026-10-15", "9100.00").await;
    let offen = i.leistung(&t, &m, &fr, "2026-11-10", "2000.00").await;
    i.leistung(&t, &m, &nl, "2026-11-05", "3000.00").await;
    let oktober = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-10" }))
        .await;
    let november = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-11" }))
        .await;
    assert_eq!((kz21(&oktober), kz21(&november)), (json!("9100"), json!("5000")));

    let t = i.uhr("2027-01-05T09:00:00Z", "zm@example.com").await;
    // The prototype's route spells the quarter in lower case.
    let z = i.zm(&t, &m, "zm-2026-q4").await;
    assert_eq!(z["meldung"], "zm-2026-Q4");
    let zeilen: Vec<(String, String, String)> = z["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["ust_idnr"].as_str().unwrap().into(),
                l["art"].as_str().unwrap().into(),
                l["betrag"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        zeilen,
        [
            (FR.into(), "S".into(), "11100".into()),
            (NL.into(), "S".into(), "3000".into())
        ]
    );
    assert_eq!(
        (z["summe"].as_str(), z["zustand"].as_str()),
        (Some("14100"), Some("entwurf"))
    );
    assert_eq!(z["frist"]["abgabe_bis"], "2027-01-25");
    assert!(z["frist"]["zahlung_bis"].is_null(), "no payment: {}", z["frist"]);

    // Fristen: the ZM of the quarter with a turnover only; the Schonfrist beside the payment.
    let f = i.q(&t, &m, "fristen.liste", json!({ "jahr": 2026 })).await;
    let zm: Vec<&Value> = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["meldungsart"] == "zusammenfassende_meldung")
        .collect();
    assert_eq!(zm.len(), 1, "{zm:?}");
    assert_eq!(
        (zm[0]["zeitraum"]["kennung"].as_str(), zm[0]["abgabe_bis"].as_str()),
        (Some("2026-Q4"), Some("2027-01-25"))
    );
    let va = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["zeitraum"]["kennung"] == "2026-10")
        .unwrap();
    assert_eq!(
        (va["zahlung_bis"].as_str(), va["schonfrist_bis"].as_str()),
        (Some("2026-11-10"), Some("2026-11-13"))
    );

    // The upload files: not released, then no confirmed layout.
    let datei =
        |name: &'static str, meldung: &'static str| i.post(name, Some(&t), Some(&m), json!({ "meldung": meldung }));
    let (s, e) = datei("/v1/queries/zusammenfassende_meldung.datei", "zm-2026-Q4").await;
    assert_eq!((s, e["next_step"].as_str()), (409, Some("erst freigeben")), "{e}");
    let (s, e) = datei("/v1/queries/meldung.datei", "ustva-2026-10").await;
    assert_eq!((s, e["next_step"].as_str()), (409, Some("erst freigeben")), "{e}");

    let (s, r) = i.zm_freigeben(&t, &m, "zm-2026-Q4").await;
    assert_eq!(s, 200, "{r}");
    let (s, e) = datei("/v1/queries/zusammenfassende_meldung.datei", "zm-2026-Q4").await;
    assert_eq!((s, e["next_step"].as_str()), (409, Some("von Hand übertragen")), "{e}");
    let b = i
        .q(
            &t,
            &m,
            "zusammenfassende_meldung.eingabeblatt",
            json!({ "meldung": "zm-2026-Q4" }),
        )
        .await;
    assert_eq!(
        (b["zeilen"].as_array().unwrap().len(), b["berichtigung"].as_bool()),
        (2, Some(false)),
        "{b}"
    );
    i.ok(
        &t,
        &m,
        "zusammenfassende_meldung.uebermitteln",
        json!({ "meldung": "zm-2026-Q4" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "zusammenfassende_meldung.als_uebermittelt_vermerken",
        json!({ "meldung": "zm-2026-Q4", "transferticket": "et-zm-q4" }),
    )
    .await;
    let l = i.q(&t, &m, "meldung.liste", json!({})).await;
    let zeile = l["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["meldung"] == "zm-2026-Q4")
        .unwrap();
    assert_eq!(
        (zeile["zustand"].as_str(), zeile["betrag"].as_str()),
        (Some("uebermittelt"), Some("14100")),
        "{zeile}"
    );

    // Paid a quarter later: the payment changes neither the Meldung nor Kennzahl 21.
    let t = i.uhr("2027-02-10T09:00:00Z", "zm@example.com").await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": offen["posten_id"] }], "datum": "2027-02-10", "weg": "bank" }),
    )
    .await;
    assert_eq!(i.zm(&t, &m, "zm-2026-Q4").await["zustand"], "uebermittelt");
    let november = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-11" }))
        .await;
    assert_eq!(kz21(&november), json!("5000"));
    i.ende().await;
}

/// The refusals of the Freigabe and the Berichtigung: a turnover without USt-IdNr. of the Kunde
/// blocks until it is gone; a Buchung recorded after the Voranmeldung of its month was transmitted
/// blocks with its number until the Storno; after the Übermittlung a Stornorechnung changes one line
/// and the Berichtigung holds only that line, due within one month (§ 18a Abs. 10 UStG). No
/// Zusammenfassende Meldung for a Kleinunternehmer (§ 18a Abs. 4 UStG).
/// Audit finding (UI check 2026-11-25): the Jahresabschluss checks listed the Zusammenfassende
/// Meldungen of the year with the Voranmeldungen and failed with "zm-2026-Q3 is not a Meldung of
/// this Mandant". Only a Voranmeldung carries Kennzahl 83; the year's checks read the open
/// Voranmeldungen and are not refused by the presence of a ZM.
#[tokio::test(flavor = "multi_thread")]
async fn year_checks_are_not_refused_by_a_zm_in_the_year() {
    let i = start("2026-11-20T09:00:00Z").await;
    let (t, m) = i.mandant("zmja@example.com", false, "ist").await;
    let fr = i.eu_kunde(&t, &m, "FR", FR).await;
    i.leistung(&t, &m, &fr, "2026-08-15", "9100.00").await;
    let (s, w) = i
        .post(
            "/v1/queries/abschluss.arbeitsmappe",
            Some(&t),
            Some(&m),
            json!({ "jahr": 2026 }),
        )
        .await;
    assert_eq!(s, 200, "{w}");
    assert!(!w.to_string().contains("is not a Meldung"), "{w}");
}

#[tokio::test(flavor = "multi_thread")]
async fn zm_refusals_and_berichtigung() {
    let i = start("2026-11-20T09:00:00Z").await;
    let (t, m) = i.mandant("zm2@example.com", false, "soll").await;
    let fr = i.eu_kunde(&t, &m, "FR", FR).await;
    let nl = i.eu_kunde(&t, &m, "NL", NL).await;
    let erste = i.leistung(&t, &m, &fr, "2026-10-15", "1000.40").await;
    i.leistung(&t, &m, &nl, "2026-11-05", "2000.40").await;
    // A turnover of the quarter captured from a Beleg without a Kunde: no USt-IdNr.
    let d: Value = i
        .http
        .post(format!("{}/v1/dateien", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Ausgangsrechnung\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let b = i.ok(&t, &m, "beleg.einliefern", json!({ "seiten": [d["hash"]] })).await;
    let ohne = i
        .ok(&t, &m, "buchung.erfassen", json!({ "beleg_id": b["beleg_id"], "bezahlt": "bank", "belegdaten": {
            "belegart": "rechnung", "aussteller": "Muster GmbH", "belegdatum": "2026-11-12", "leistungsdatum": "2026-11-12",
            "rechnungsnummer": "A-1", "zeilen": [{ "kategorie": "erloes_eu_unternehmer", "netto": "300.00", "steuersatz": "0" }] } }))
        .await;
    let t = i.uhr("2026-12-02T09:00:00Z", "zm2@example.com").await;
    i.va_uebermitteln(&t, &m, "ustva-2026-10").await;

    let t = i.uhr("2027-01-05T09:00:00Z", "zm2@example.com").await;
    let (s, e) = i.zm_freigeben(&t, &m, "zm-2026-Q4").await;
    assert_eq!(
        (s, e["next_step"].as_str()),
        (409, Some("USt-IdNr. beim Kunden eintragen")),
        "{e}"
    );
    // The refusal names the Rechnung concerned (Buchung number and its text).
    let nr = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": ohne["buchung_id"] }))
        .await["nummer"]
        .clone();
    let detail = e["detail"].as_str().unwrap();
    assert!(
        detail.contains(&format!("Buchung {nr} (")) && detail.contains("A-1"),
        "{e}"
    );
    i.ok(
        &t,
        &m,
        "buchung.stornieren",
        json!({ "buchung_id": ohne["buchung_id"] }),
    )
    .await;
    // October was transmitted; a service of October recorded now breaks the equality.
    let spaet = i.leistung(&t, &m, &fr, "2026-10-20", "500.00").await;
    let nummer = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": spaet["buchung_id"] }))
        .await["nummer"]
        .clone();
    let (s, e) = i.zm_freigeben(&t, &m, "zm-2026-Q4").await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");
    assert!(
        e["detail"].as_str().unwrap().contains(&format!("Buchung {nummer}")),
        "{e}"
    );
    i.storno(&t, &m, &spaet).await;
    // Lines in full euros from sums with cents (1000.40, 2000.40): the check compares the
    // Voranmeldung's own values, so the rounding per line raises no difference.
    let z = i.zm(&t, &m, "zm-2026-Q4").await;
    assert_eq!(
        (z["abgleich"].clone(), z["summe"].as_str()),
        (json!([]), Some("3000")),
        "{z}"
    );
    assert_eq!(z["zeilen"][0]["exakt"], "1000.40", "{z}");
    i.zm_uebermitteln(&t, &m, "zm-2026-Q4", "et-zm-1").await;

    // Berichtigung: the Storno of the first Rechnung changes the line of FR only.
    let t = i.uhr("2027-02-03T09:00:00Z", "zm2@example.com").await;
    i.storno(&t, &m, &erste).await;
    let z = i.zm(&t, &m, "zm-2026-Q4").await;
    assert_eq!(
        (z["zustand"].as_str(), z["version"].as_i64()),
        (Some("berichtigung_noetig"), Some(2)),
        "{z}"
    );
    assert_eq!(z["meldezeilen"], json!([{ "ust_idnr": FR, "art": "S", "betrag": "0" }]));
    assert_eq!(
        (z["erkannt_am"].as_str(), z["berichtigung_bis"].as_str()),
        (Some("2027-02-03"), Some("2027-03-03"))
    );
    // The transmitted October now differs: the Berichtigung waits for its Voranmeldung.
    assert_eq!(z["freigabe_fehlt"]["code"], "abgleich", "{z}");

    let (t2, m2) = i.mandant("ku@example.com", true, "soll").await;
    let (s, e) = i
        .post(
            "/v1/queries/zusammenfassende_meldung.lesen",
            Some(&t2),
            Some(&m2),
            json!({ "meldung": "zm-2026-Q4" }),
        )
        .await;
    assert_eq!(e["code"], "not_allowed", "{s} {e}");
    i.ende().await;
}
