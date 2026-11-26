//! Books 3 (#123), Einnahmen: one test per acceptance criterion without a screen, against a
//! local instance with the mail sink and the clock set; no test needs the network. Amounts are
//! round and synthetic. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use base64::Engine;
use decuma_core::{Clock as _, SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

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
    async fn datei(&self, t: &str, m: &str, hash: &str) -> Vec<u8> {
        let r = self
            .http
            .get(format!("{}/v1/dateien/{hash}", self.url))
            .bearer_auth(t)
            .header("decuma-mandant", m)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        r.bytes().await.unwrap().to_vec()
    }
    /// A GmbH with Steuernummer and sender address; `ku`: Kleinunternehmer.
    async fn mandant(&self, email: &str, ku: bool) -> (String, String) {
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
            json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": ku }),
        )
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
    async fn produkt(&self, t: &str, m: &str, preis: &str) -> String {
        self.ok(
            t,
            m,
            "produkt.anlegen",
            json!({ "name": "Beratung", "einheit": "Stunde", "preis_netto": preis, "kategorie": "erloes_inland_19", "steuersatz": "19" }),
        )
        .await["produkt_id"]
            .as_str()
            .unwrap()
            .into()
    }
    /// An Entwurf of one Produkt position, issued; returns the Rechnung.
    async fn rechnung(&self, t: &str, m: &str, kunde: &str, produkt: &str, menge: &str) -> Value {
        let e = self
            .ok(
                t,
                m,
                "rechnung.entwurf_anlegen",
                json!({ "kunde_id": kunde, "leistungsdatum": "2026-03-02", "positionen": [{ "produkt_id": produkt, "menge": menge }] }),
            )
            .await;
        self.ok(t, m, "rechnung.ausstellen", json!({ "rechnung_id": e["rechnung_id"] }))
            .await
    }
    /// A Beleg delivered as a one-page file.
    async fn beleg(&self, t: &str, m: &str, text: &str) -> Value {
        let d: Value = self
            .http
            .post(format!("{}/v1/dateien", self.url))
            .bearer_auth(t)
            .header("decuma-mandant", m)
            .header("content-type", "application/pdf")
            .body(format!("%PDF-1.4\n% {text}\n%%EOF\n").into_bytes())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        self.ok(t, m, "beleg.einliefern", json!({ "seiten": [d["hash"]] }))
            .await
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.ablage_dir);
        self.db.drop().await.unwrap();
    }
}

/// By hand over REST: Kunde and Produkt, a Rechnung written, issued and sent: the next number, the
/// mail in the sink with the file, the Buchung in the Journal, the Offener Posten; after a payment
/// recorded by hand the Rechnung reads bezahlt.
#[tokio::test(flavor = "multi_thread")]
async fn a_rechnung_from_kunde_to_bezahlt() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("weg@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "10").await;
    assert_eq!(r["nummer"], "RE-2026-0001");
    assert_eq!(r["summen"]["brutto"], "1190.00");
    assert_eq!(r["zustand"], "ausgestellt");
    let s = i
        .ok(&t, &m, "rechnung.senden", json!({ "rechnung_id": r["rechnung_id"] }))
        .await;
    assert_eq!(s["zustand"], "gesendet");
    let mail = i
        .post_eingang()
        .into_iter()
        .find(|n| n.an == "buchhaltung@example.com")
        .unwrap();
    assert_eq!(mail.absender_name.as_deref(), Some("Muster GmbH über Decuma"));
    assert_eq!(mail.antwort_an.as_deref(), Some("rechnung@example.com"));
    assert_eq!(mail.anhaenge[0].name, "RE-2026-0001.pdf");
    let b = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_eq!(b["soll"], "1190.00");
    let op = i
        .q(&t, &m, "offener_posten.lesen", json!({ "posten_id": r["posten_id"] }))
        .await;
    assert_eq!(op["rest"], "1190.00");
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": r["posten_id"] }], "datum": "2026-03-02", "weg": "bank" }),
    )
    .await;
    let r = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": r["rechnung_id"] }))
        .await;
    assert_eq!(r["zustand"], "bezahlt");
    i.ende().await;
}

/// The same Rechnung delivered as structured fields with Markdown through REST (the editor's way)
/// and through the CLI with an API-Schlüssel renders to the same bytes, which equal the golden
/// file.
#[tokio::test(flavor = "multi_thread")]
async fn rest_and_cli_render_the_same_bytes() {
    let i = start("2026-03-02T09:00:00Z").await;
    let entwurf = |k: &str| {
        json!({ "kunde_id": k, "leistungsdatum": "2026-03-02", "text": "# Danke\n- Beratung im März\nZahlbar per **Überweisung**.",
            "positionen": [{ "bezeichnung": "Beratung", "menge": "2", "einheit": "Stunde", "preis_netto": "100.00", "steuersatz": "19" }] })
    };
    let (t, m) = i.mandant("rest@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let e = i.ok(&t, &m, "rechnung.entwurf_anlegen", entwurf(&k)).await;
    let r = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    let rest = i.datei(&t, &m, r["dateien"][0]["hash"].as_str().unwrap()).await;

    let (t2, m2) = i.mandant("cli@example.com", false).await;
    let k2 = i.kunde(&t2, &m2, json!({})).await;
    let key = i
        .ok(
            &t2,
            &m2,
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Skript", "freigabeklassen": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let cli = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
            .args(args)
            .args(["--output", "json"])
            .env("DECUMA_URL", &i.url)
            .env("DECUMA_API_KEY", &key)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let e2 = cli(&["rechnung.entwurf_anlegen", "--payload", &entwurf(&k2).to_string()]);
    let r2 = cli(&[
        "rechnung.ausstellen",
        "--payload",
        &json!({ "rechnung_id": e2["rechnung_id"] }).to_string(),
    ]);
    let ueber_cli = i.datei(&t2, &m2, r2["dateien"][0]["hash"].as_str().unwrap()).await;
    assert!(rest == ueber_cli, "the same fields give the same bytes");
    // The golden is the SHA-256 of the PDF: leakguard keeps document files out of the repository.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/golden/rechnung-re-2026-0001.pdf.sha256");
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&rest));
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, format!("{hash}\n")).unwrap();
    }
    assert_eq!(
        hash,
        std::fs::read_to_string(&path).unwrap_or_default().trim(),
        "golden PDF differs; UPDATE_SNAPSHOTS=1 rewrites it"
    );
    i.ende().await;
}

/// 100 Rechnungen issued in parallel get 1 to 100 without gap or duplicate; a deleted Entwurf
/// leaves no gap.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_issuing_is_gapless() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("parallel@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "10.00").await;
    let mut ids = vec![];
    for _ in 0..101 {
        let e = i
            .ok(
                &t,
                &m,
                "rechnung.entwurf_anlegen",
                json!({ "kunde_id": k, "leistungsdatum": "2026-03-02", "positionen": [{ "produkt_id": p }] }),
            )
            .await;
        ids.push(e["rechnung_id"].as_str().unwrap().to_string());
    }
    i.ok(&t, &m, "rechnung.entwurf_loeschen", json!({ "rechnung_id": ids[100] }))
        .await;
    let mut set = tokio::task::JoinSet::new();
    // 100 issuings race for the number, but no more than the pool serves at once: the rest would wait
    // for a connection past its acquire timeout on a loaded host, which is not what the test proves.
    let frei = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
    for id in &ids[..100] {
        let (http, url, t, m, id) = (i.http.clone(), i.url.clone(), t.clone(), m.clone(), id.clone());
        let frei = frei.clone();
        set.spawn(async move {
            let _platz = frei.acquire().await.unwrap();
            let r = http
                .post(format!("{url}/v1/commands/rechnung.ausstellen"))
                .bearer_auth(t)
                .header("decuma-mandant", m)
                .json(&json!({ "payload": { "rechnung_id": id } }))
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        });
    }
    let alle = set.join_all().await;
    let mut nummern: Vec<String> = alle
        .iter()
        .map(|(s, r)| {
            assert_eq!(*s, 200, "{r}");
            r["nummer"].as_str().unwrap().to_string()
        })
        .collect();
    nummern.sort();
    let soll: Vec<String> = (1..=100).map(|n| format!("RE-2026-{n:04}")).collect();
    assert_eq!(nummern, soll);
    i.ende().await;
}

/// A change to an issued Rechnung is conflict with the next step; the Stornorechnung closes the
/// Offener Posten and both keep their numbers.
#[tokio::test(flavor = "multi_thread")]
async fn issued_rechnung_is_immutable_and_storno_closes_the_posten() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("storno@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "1").await;
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "rechnung.entwurf_aendern",
            json!({ "rechnung_id": r["rechnung_id"], "kunde_id": k, "positionen": [{ "produkt_id": p, "menge": "2" }] }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")));
    assert_eq!(e["next_step"], "Stornorechnung oder Korrekturrechnung erstellen");
    // kb storno-und-14c.md: the reason is required and decides the period.
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "rechnung.stornieren",
            json!({ "rechnung_id": r["rechnung_id"] }),
        )
        .await;
    assert_eq!(s, 422, "no Storno without a reason");
    let st = i
        .ok(
            &t,
            &m,
            "rechnung.stornieren",
            json!({ "rechnung_id": r["rechnung_id"], "grund": "entgelt_geaendert", "datum": "2026-04-10" }),
        )
        .await;
    assert_eq!(st["summen"]["brutto"], "-119.00");
    let st = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": st["rechnung_id"] }),
        )
        .await;
    assert_eq!(st["nummer"], "RE-2026-0002");
    // Fall a: the reversal decides on the day of the change, not in the original's March.
    let b = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": st["buchung_id"] }))
        .await;
    assert!(
        b["zeilen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| !z["meldedatum"].is_null())
            .all(|z| z["meldedatum"] == "2026-04-10"),
        "{b}"
    );
    let o = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": r["rechnung_id"] }))
        .await;
    assert_eq!(
        (o["nummer"].as_str(), o["zustand"].as_str()),
        (Some("RE-2026-0001"), Some("storniert"))
    );
    let ops = i
        .q(
            &t,
            &m,
            "offene_posten.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    assert_eq!(ops["gesamt"], 0, "{ops}");
    i.ende().await;
}

/// Mandatory content per kind of Kunde and treatment (§ 14 Abs. 4 UStG, § 14a Abs. 1 UStG,
/// § 34a UStDV; kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, kleinunternehmer-19-ustg.md):
/// a missing address is refused and named; an EU business gets the reverse-charge note and needs
/// both USt-IdNr.; a Kleinunternehmer's Rechnung carries the note and no tax, a tax is refused.
#[tokio::test(flavor = "multi_thread")]
async fn mandatory_content_per_kind() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("pflicht@example.com", false).await;
    let ohne = i
        .kunde(&t, &m, json!({ "name": "Ohne Adresse", "strasse": null }))
        .await;
    let p = i.produkt(&t, &m, "100.00").await;
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": ohne, "leistungsdatum": "2026-03-02", "positionen": [{ "produkt_id": p }] }),
        )
        .await;
    assert_eq!(e["fehlend"][0]["feld"], "kunde.strasse");
    let (s, f) = i
        .cmd(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(s, 422);
    assert!(f["detail"].as_str().unwrap().contains("Straße des Kunden"), "{f}");

    let eu = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Exemple SARL", "land": "FR", "sitz": "eu", "ust_idnr": format!("FR{}1", "0".repeat(10)) }),
        )
        .await;
    let r = i.rechnung(&t, &m, &eu, &p, "1").await;
    assert_eq!(r["positionen"][0]["kategorie"], "erloes_eu_unternehmer");
    assert_eq!(r["summen"]["brutto"], "100.00");
    assert_eq!(
        r["hinweise"][0]["text"],
        "Steuerschuldnerschaft des Leistungsempfängers"
    );
    let dritt = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Example Inc.", "land": "US", "sitz": "drittland" }),
        )
        .await;
    let r = i.rechnung(&t, &m, &dritt, &p, "1").await;
    assert_eq!(r["positionen"][0]["kategorie"], "erloes_drittland_unternehmer");
    let privat_eu = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Jean Exemple", "land": "FR", "sitz": "eu", "kundenart": "verbraucher" }),
        )
        .await;
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": privat_eu, "positionen": [{ "produkt_id": p }] }),
        )
        .await;
    assert_eq!(s, 422, "a consumer abroad needs the Kategorie chosen");

    let (t, m) = i.mandant("ku@example.com", true).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "2").await;
    assert_eq!(r["summen"]["steuer"], json!([]));
    assert_eq!(r["summen"]["brutto"], "200.00");
    assert_eq!(r["hinweise"][0]["text"], "Steuerfrei nach § 19 UStG (Kleinunternehmer)");
    let (s, f) = i
        .cmd(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": k, "positionen": [{ "bezeichnung": "X", "einheit": "Stück", "preis_netto": "1.00", "kategorie": "erloes_inland_19", "steuersatz": "19" }] }),
        )
        .await;
    assert_eq!(
        (s, f["next_step"].as_str()),
        (422, Some("Position ohne Steuer (Kleinunternehmer) anlegen"))
    );
    i.ende().await;
}

/// An own Rechnung uploaded keeps its number; the same number again, from any source, is refused
/// (§ 14 Abs. 4 Satz 1 Nr. 4 UStG); a number that skips two warns luecke_in_der_nummernfolge naming
/// them and is saved (Abschnitt 14.5 Abs. 10 Satz 4 UStAE). A second Betrieb cannot take a pattern
/// that reads like the first one's (Abschnitt 14.5 Abs. 11 UStAE).
#[tokio::test(flavor = "multi_thread")]
async fn own_numbers_are_unique_and_gaps_warn() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("eigen@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let mut n = 0;
    let mut lade = |nr: &str, quelle: Option<&str>| {
        n += 1;
        let mut p = json!({ "kunde_id": k, "nummer": nr, "rechnungsdatum": "2026-03-02", "leistungsdatum": "2026-03-01",
            "netto": format!("{n}00.00"), "steuersatz": "19" });
        if let Some(q) = quelle {
            p["quelle"] = json!(q);
        }
        p
    };
    let r = i.ok(&t, &m, "rechnung.einliefern", lade("ALT-0001", None)).await;
    assert_eq!(
        (r["nummer"].as_str(), r["eigene_nummer"].as_bool()),
        (Some("ALT-0001"), Some(true))
    );
    assert!(codes(&r).is_empty(), "{r}");
    let (s, f) = i.cmd(&t, &m, "rechnung.einliefern", lade("ALT-0001", None)).await;
    assert_eq!((s, f["code"].as_str()), (409, Some("conflict")), "{f}");
    let r = i.ok(&t, &m, "rechnung.einliefern", lade("ALT-0004", None)).await;
    assert_eq!(codes(&r), ["luecke_in_der_nummernfolge"]);
    assert!(
        r["warnungen"][0]["text"]
            .as_str()
            .unwrap()
            .contains("ALT-0002, ALT-0003")
    );
    let (s, _) = i
        .cmd(&t, &m, "rechnung.einliefern", lade("ALT-0001", Some("Shop")))
        .await;
    assert_eq!(s, 409, "another source, the same number");
    let l = i.q(&t, &m, "rechnung.liste", json!({})).await;
    assert_eq!(l["gesamt"], 2);
    // A repeated idempotency key with another payload.
    let (p1, p2) = (lade("S-1", Some("Shop")), lade("S-2", Some("Shop")));
    let send = |p: Value| {
        i.http
            .post(format!("{}/v1/commands/rechnung.einliefern", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .header("idempotency-key", "shop-1")
            .json(&json!({ "payload": p }))
            .send()
    };
    assert_eq!(send(p1).await.unwrap().status(), 200);
    assert_eq!(send(p2).await.unwrap().status(), 409);
    i.ende().await;
}

/// CSV import: the preview marks neu and schon vorhanden, existing records stay unchanged, the
/// same file through the API gives the same result.
#[tokio::test(flavor = "multi_thread")]
async fn csv_import_preview_and_result() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("csv@example.com", false).await;
    i.kunde(&t, &m, json!({ "name": "Beispiel AG", "ort": "Altstadt" }))
        .await;
    let csv = "Firma;PLZ;Ort;E-Mail;Bemerkung\nBeispiel AG;11111;Neustadt;neu@example.com;x\nMuster KG;12345;Musterstadt;kg@example.com;y\n";
    let inhalt = base64::engine::general_purpose::STANDARD.encode(csv);
    let v = i
        .ok(
            &t,
            &m,
            "geschaeftspartner.importieren",
            json!({ "inhalt": inhalt, "rolle": "kunde", "vorschau": true }),
        )
        .await;
    let felder: Vec<&str> = v["spalten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["feld"].as_str().unwrap())
        .collect();
    assert_eq!(felder, ["name", "plz", "ort", "email_rechnung", "nicht_uebernehmen"]);
    // No silent default: a Kunde row without kundenart is an error unless the import states it.
    let ohne = i
        .ok(
            &t,
            &m,
            "geschaeftspartner.importieren",
            json!({ "inhalt": inhalt, "rolle": "kunde", "vorschau": true }),
        )
        .await;
    assert_eq!(ohne["zeilen"][1]["status"], "fehler");
    let v = i
        .ok(
            &t,
            &m,
            "geschaeftspartner.importieren",
            json!({ "inhalt": inhalt, "rolle": "kunde", "kundenart": "unternehmer", "vorschau": true }),
        )
        .await;
    let st: Vec<&str> = v["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["status"].as_str().unwrap())
        .collect();
    assert_eq!(st, ["schon_vorhanden", "neu"]);
    assert_eq!(v["ergebnis"], "1 neu, 1 schon vorhanden, 0 mit Fehler.");
    assert_eq!(
        i.q(&t, &m, "geschaeftspartner.liste", json!({})).await["gesamt"],
        1,
        "the preview writes nothing"
    );
    let r = i
        .ok(
            &t,
            &m,
            "geschaeftspartner.importieren",
            json!({ "inhalt": inhalt, "rolle": "kunde", "kundenart": "unternehmer", "vorschau": false }),
        )
        .await;
    assert_eq!(
        (r["neu"].as_u64(), r["ergebnis"].clone()),
        (Some(1), v["ergebnis"].clone())
    );
    assert_eq!(codes(&r), ["kunde_schon_vorhanden"]);
    let l = i
        .q(&t, &m, "geschaeftspartner.liste", json!({ "sortierung": "name" }))
        .await;
    assert_eq!(l["zeilen"][0]["ort"], "Altstadt", "the existing record stays unchanged");
    assert_eq!(l["zeilen"][1]["name"], "Muster KG");
    i.ende().await;
}

/// rechnung.senden by an API-Schlüssel under the shipped Freigaberichtlinie is needs_human and
/// nothing reaches the sink; a person sends it. A rejected message leaves it nicht_zugestellt, and
/// a clock past the due date does not make it overdue.
#[tokio::test(flavor = "multi_thread")]
async fn sending_needs_a_person_and_a_rejection_is_not_delivered() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("senden@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "1").await;
    let key = i
        .ok(
            &t,
            &m,
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Agent", "freigabeklassen": ["external_communication"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let vorher = i.post_eingang().len();
    let (s, e) = i
        .cmd(&key, &m, "rechnung.senden", json!({ "rechnung_id": r["rechnung_id"] }))
        .await;
    assert_eq!((s, e["code"].as_str()), (403, Some("needs_human")));
    let id = r["rechnung_id"].as_str().unwrap();
    assert!(
        e["next_step"]
            .as_str()
            .unwrap()
            .contains(&format!("#/einnahmen/rechnungen/{id}")),
        "{e}"
    );
    assert_eq!(i.post_eingang().len(), vorher, "nothing was sent");
    i.ok(&t, &m, "rechnung.senden", json!({ "rechnung_id": id })).await;
    assert_eq!(i.post_eingang().len(), vorher + 1);

    let k2 = i
        .kunde(&t, &m, json!({ "name": "Weg AG", "email_rechnung": "weg@example.com" }))
        .await;
    let r2 = i.rechnung(&t, &m, &k2, &p, "1").await;
    i.app
        .exec
        .services
        .get::<decuma_ports::Sammler>()
        .unwrap()
        .abweisen("weg@example.com");
    let s = i
        .ok(&t, &m, "rechnung.senden", json!({ "rechnung_id": r2["rechnung_id"] }))
        .await;
    assert_eq!(s["zustand"], "nicht_zugestellt");
    assert_eq!(s["zustellung"]["zustand"], "zurueckgewiesen");
    let t = i.uhr("2026-05-01T09:00:00Z", "senden@example.com").await;
    let l = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": r2["rechnung_id"] }))
        .await;
    assert_eq!(l["zustand"], "nicht_zugestellt");
    let l = i.q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": id })).await;
    assert_eq!(l["zustand"], "ueberfaellig", "the delivered one is overdue");
    let ml = i.q(&t, &m, "mahnung.liste", json!({})).await;
    assert_eq!(ml["gesamt"], 1, "only the delivered one reaches the Mahnwesen");
    i.ende().await;
}

/// A series: with the clock moved over three intervals exactly three Entwürfe exist; a paused
/// series creates none; a changed price applies from the next run.
#[tokio::test(flavor = "multi_thread")]
async fn series_runs_by_the_clock() {
    let i = start("2026-03-01T08:00:00Z").await;
    let (t, m) = i.mandant("serie@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "50.00").await;
    let s = i
        .ok(
            &t,
            &m,
            "serie.anlegen",
            json!({ "kunde_id": k, "positionen": [{ "produkt_id": p }], "intervall": "monat", "erster_lauf": "2026-03-01" }),
        )
        .await;
    assert_eq!(s["naechste_termine"], json!(["2026-03-01", "2026-04-01", "2026-05-01"]));
    assert_eq!(s["naechster_lauf"]["brutto"], "59.50");
    decuma_server::takt(&i.app).await;
    i.ok(
        &t,
        &m,
        "produkt.aendern",
        json!({ "produkt_id": p, "preis_netto": "60.00" }),
    )
    .await;
    let t = i.uhr("2026-05-01T09:00:00Z", "serie@example.com").await;
    decuma_server::takt(&i.app).await;
    let l = i
        .q(
            &t,
            &m,
            "rechnung.liste",
            json!({ "filter": { "zustand": ["entwurf"] } }),
        )
        .await;
    assert_eq!(l["gesamt"], 3, "{l}");
    let mut betraege: Vec<&str> = l["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["netto"].as_str().unwrap())
        .collect();
    betraege.sort();
    assert_eq!(betraege, ["50.00", "60.00", "60.00"]);
    i.ok(&t, &m, "serie.pausieren", json!({ "serie_id": s["serie_id"] }))
        .await;
    let t = i.uhr("2026-07-01T09:00:00Z", "serie@example.com").await;
    decuma_server::takt(&i.app).await;
    let l = i
        .q(
            &t,
            &m,
            "rechnung.liste",
            json!({ "filter": { "zustand": ["entwurf"] } }),
        )
        .await;
    assert_eq!(l["gesamt"], 3, "a paused series creates none");
    let log: i64 = sqlx::query_scalar(
        "select count(*) from command_log where command = 'serie.ausfuehren' and actor->>'name' like 'serie:%'",
    )
    .fetch_one(
        &mut <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
            .await
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(log, 3, "each run is in the Command-Log as done by the series");
    i.ende().await;
}

/// Mahnungen with the clock moved: a Rechnung walks through the levels; a partial payment lowers
/// the amount of the next one; suspending without a reason is refused; an unlinked Bankumsatz with
/// the amount of the remainder holds the Mahnung (conflict) and raises the Rückfrage; bank data
/// older than the due date warns bankdaten_alt.
#[tokio::test(flavor = "multi_thread")]
async fn mahnungen_walk_through_the_levels() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("mahnung@example.com", false).await;
    i.ok(
        &t,
        &m,
        "mahnwesen.einstellen",
        json!({ "stufen": [
            { "tage": 7, "betreff": "Erinnerung {nummer}", "text": "Offen: {offen} EUR." },
            { "tage": 21, "betreff": "Mahnung {nummer}", "text": "Bitte {summe} EUR zahlen.", "gebuehr": "5.00" }],
          "verzugszinsen": false, "vor_dem_senden_bestaetigen": true, "automatisch_erstellen": false }),
    )
    .await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "10").await;
    let id = r["rechnung_id"].as_str().unwrap().to_string();
    i.ok(&t, &m, "rechnung.senden", json!({ "rechnung_id": id })).await;
    let t = i.uhr("2026-03-17T09:00:00Z", "mahnung@example.com").await;
    let (s, e) = i.cmd(&t, &m, "mahnung.erstellen", json!({ "rechnung_id": id })).await;
    assert_eq!(s, 409, "level 1 falls due on 23.03.: {e}");
    let t = i.uhr("2026-03-24T09:00:00Z", "mahnung@example.com").await;
    let m1 = i.ok(&t, &m, "mahnung.erstellen", json!({ "rechnung_id": id })).await;
    assert_eq!(codes(&m1), ["bankdaten_alt"]);
    assert_eq!((m1["stufe"].as_i64(), m1["offen"].as_str()), (Some(1), Some("1190.00")));
    let (s, e) = i
        .cmd(&t, &m, "mahnung.senden", json!({ "mahnung_id": m1["mahnung_id"] }))
        .await;
    assert_eq!(s, 409, "old bank data asks once more: {e}");
    let m1 = i
        .ok(
            &t,
            &m,
            "mahnung.senden",
            json!({ "mahnung_id": m1["mahnung_id"], "bankdaten_alt_bestaetigt": true }),
        )
        .await;
    assert_eq!(m1["zustand"], "gesendet");
    i.ok(
        &t,
        &m,
        "kasse.anlegen",
        json!({ "name": "Kasse", "anfangsbestand": "500.00", "eroeffnet_am": "2026-01-01" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": r["posten_id"], "betrag": "190.00" }], "datum": "2026-03-24", "weg": "bar" }),
    )
    .await;
    let (s, e) = i.cmd(&t, &m, "mahnfall.aussetzen", json!({ "rechnung_id": id })).await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")));
    // An unlinked credit with the remainder holds the next level.
    let konto = i
        .ok(
            &t,
            &m,
            "bankkonto.anlegen",
            json!({ "name": "Konto", "iban": format!("DE{}{:018}", "00", 1), "anfangssaldo": "0.00", "eroeffnet_am": "2026-01-01" }),
        )
        .await["bankkonto_id"]
        .clone();
    i.ok(
        &t,
        &m,
        "bankumsaetze.einliefern",
        json!({ "bankkonto_id": konto, "anfangssaldo": { "betrag": "0.00", "datum": "2026-04-01" },
            "endsaldo": { "betrag": "1000.00", "datum": "2026-04-01" },
            "umsaetze": [{ "buchungstag": "2026-04-01", "betrag": "1000.00", "name": "Jemand", "verwendungszweck": "Zahlung" }] }),
    )
    .await;
    let t = i.uhr("2026-04-07T09:00:00Z", "mahnung@example.com").await;
    let (s, e) = i.cmd(&t, &m, "mahnung.erstellen", json!({ "rechnung_id": id })).await;
    assert_eq!(
        (s, e["next_step"].as_str()),
        (409, Some("Rückfrage zur Zahlung beantworten"))
    );
    let f = i.q(&t, &m, "mahnfall.lesen", json!({ "rechnung_id": id })).await;
    let rf = f["rueckfrage"]["rueckfrage_id"].clone();
    assert!(rf.is_string(), "the Rückfrage stays: {f}");
    i.ok(
        &t,
        &m,
        "rueckfrage.beantworten",
        json!({ "rueckfrage_id": rf, "antwort": "gehoert_nicht_dazu" }),
    )
    .await;
    let m2 = i.ok(&t, &m, "mahnung.erstellen", json!({ "rechnung_id": id })).await;
    assert_eq!((m2["stufe"].as_i64(), m2["offen"].as_str()), (Some(2), Some("1000.00")));
    assert_eq!(m2["summe"], "1005.00");
    assert!(codes(&m2).is_empty(), "the bank data is newer than the due date: {m2}");
    let m2 = i
        .ok(&t, &m, "mahnung.senden", json!({ "mahnung_id": m2["mahnung_id"] }))
        .await;
    assert_eq!(m2["zustand"], "gesendet");
    let f = i.q(&t, &m, "mahnfall.lesen", json!({ "rechnung_id": id })).await;
    assert_eq!(
        (f["zustand"].as_str(), f["mahnungen"].as_array().unwrap().len()),
        (Some("alle_stufen_gesendet"), 2)
    );
    i.ende().await;
}

/// An Angebot set to angenommen and turned into a Rechnung: the Entwurf names it.
#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_angebot_becomes_a_rechnung() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("angebot@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let a = i
        .ok(
            &t,
            &m,
            "angebot.anlegen",
            json!({ "kunde_id": k, "nummer": "AN-1", "datum": "2026-03-01", "netto": "1000.00", "steuersatz": "19" }),
        )
        .await;
    assert_eq!(
        (a["zustand"].as_str(), a["brutto"].as_str()),
        (Some("offen"), Some("1190.00"))
    );
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "angebot.in_rechnung_umwandeln",
            json!({ "angebot_id": a["angebot_id"] }),
        )
        .await;
    assert_eq!(s, 409, "only an accepted Angebot");
    i.ok(
        &t,
        &m,
        "angebot.status_setzen",
        json!({ "angebot_id": a["angebot_id"], "zustand": "angenommen" }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "angebot.in_rechnung_umwandeln",
            json!({ "angebot_id": a["angebot_id"] }),
        )
        .await;
    assert_eq!(
        (r["angebot_id"].clone(), r["zustand"].as_str()),
        (a["angebot_id"].clone(), Some("entwurf"))
    );
    assert_eq!(r["summen"]["brutto"], "1190.00");
    i.ende().await;
}

/// The seed of the Muster GmbH replays with the Einnahmen; the export of the Mandant contains the
/// new tables (the isolation suite runs on the seed in foundation.rs).
#[tokio::test(flavor = "multi_thread")]
async fn the_seed_has_einnahmen_and_the_export_their_tables() {
    let i = start("2026-11-24T09:00:00Z").await;
    decuma_server::seed(&i.app, "muster-gmbh").await.unwrap();
    let (_, r) = i
        .post(
            "/v1/commands/sitzung.anmelden",
            None,
            None,
            json!({ "email": "erika.muster@example.com", "passwort": "muster-passwort-2026" }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    let ml = i.post("/v1/queries/mandant.liste", Some(&t), None, json!({})).await.1;
    let m = ml["zeilen"][0]["mandant_id"].as_str().unwrap().to_string();
    let l = i.q(&t, &m, "rechnung.liste", json!({})).await;
    let mut zustaende: Vec<&str> = l["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["zustand"].as_str().unwrap())
        .collect();
    zustaende.sort();
    zustaende.dedup();
    for z in ["entwurf", "ausgestellt", "ueberfaellig", "bezahlt", "storniert"] {
        assert!(zustaende.contains(&z), "{z} in {zustaende:?}");
    }
    // Default order: the Entwürfe first, then the newest Rechnung.
    let zeilen = l["zeilen"].as_array().unwrap();
    let ersten = zeilen.iter().take_while(|z| z["zustand"] == "entwurf").count();
    assert!(
        ersten > 0 && zeilen[ersten..].iter().all(|z| z["zustand"] != "entwurf"),
        "{l}"
    );
    let tage: Vec<&str> = zeilen[ersten..]
        .iter()
        .map(|z| z["rechnungsdatum"].as_str().unwrap_or(""))
        .collect();
    assert!(tage.windows(2).all(|w| w[0] >= w[1]), "{tage:?}");
    let mahn = i
        .q(&t, &m, "mahnung.liste", json!({ "sortierung": "faellig_am" }))
        .await;
    let mut stufen: Vec<&str> = mahn["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["stufe"].as_str().unwrap())
        .collect();
    stufen.sort();
    assert!(
        stufen.starts_with(&["0"]) && stufen.contains(&"1") && stufen.contains(&"2"),
        "{stufen:?}"
    );
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.app)
        .await
        .unwrap();
    let tabellen = decuma_server::export::tabellen(&mut db).await.unwrap();
    for n in [
        "geschaeftspartner",
        "produkt",
        "rechnung",
        "rechnungsangaben",
        "zustellung",
        "angebot",
        "serie",
        "serie_lauf",
        "mahnwesen",
        "mahnung",
        "mahnfall_aussetzung",
        "buchung_partner",
        "ustid_abfrage",
    ] {
        assert!(tabellen.iter().any(|x| x == n), "{n} is exported");
    }
    i.ende().await;
}

/// The kb of 2026-11-24 on the Commands: a business Kunde at home gets ZUGFeRD (the PDF carries
/// factur-x.xml), a public buyer XRechnung once the data it needs are there; a monthly price over
/// a quarter is booked per month; "nur Angaben falsch" is a Berichtigung without Buchung; each
/// USt-IdNr. query is kept as a record.
#[tokio::test(flavor = "multi_thread")]
async fn e_invoices_teilleistungen_berichtigung_and_ustid_records() {
    let i = start("2026-04-02T09:00:00Z").await;
    let (t, m) = i.mandant("erechnung@example.com", false).await;
    let k = i.kunde(&t, &m, json!({ "nummer": "KD-1" })).await;
    let p = i.produkt(&t, &m, "1000.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "1").await;
    assert_eq!(
        (r["format"].as_str(), r["dateien"][0]["art"].as_str()),
        (Some("zugferd"), Some("zugferd"))
    );
    let pdf = i.datei(&t, &m, r["dateien"][0]["hash"].as_str().unwrap()).await;
    assert!(pdf.windows(12).any(|w| w == b"factur-x.xml"), "the XML is embedded");
    // UI check train 8 #2: the Entwurf of a Storno of a ZUGFeRD Rechnung names the original
    // (BG-3) from it, so nothing is missing and it can be issued (kb e-rechnung 4.4).
    let st = i
        .ok(
            &t,
            &m,
            "rechnung.stornieren",
            json!({ "rechnung_id": r["rechnung_id"], "grund": "entgelt_geaendert", "datum": "2026-04-01" }),
        )
        .await;
    assert_eq!(st["format"], "zugferd", "{st}");
    assert!(
        !st["fehlend"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["feld"] == "e_rechnung"),
        "the Storno takes its reference from the original: {st}"
    );
    i.ok(
        &t,
        &m,
        "rechnung.entwurf_loeschen",
        json!({ "rechnung_id": st["rechnung_id"] }),
    )
    .await;

    // A public buyer: XRechnung needs telephone and IBAN of the sender first.
    let amt = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Stadt Musterstadt", "leitweg_id": "04011000-12345-03" }),
        )
        .await;
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": amt, "leistungsdatum": "2026-03-20", "positionen": [{ "produkt_id": p }] }),
        )
        .await;
    assert_eq!(e["format"], "xrechnung");
    assert!(
        e["fehlend"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["feld"] == "e_rechnung"),
        "{e}"
    );
    i.ok(
        &t,
        &m,
        "rechnungsangaben.setzen",
        json!({ "absender": { "strasse": "Musterstraße 1", "plz": "12345", "ort": "Musterstadt", "email": "rechnung@example.com",
            "telefon": "+49 30 0000000", "iban": "DE00000000000000000000" } }), // leakguard: allow
    )
    .await;
    let x = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    let xml = x["dateien"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["art"] == "xrechnung")
        .unwrap();
    let xml = i.datei(&t, &m, xml["hash"].as_str().unwrap()).await;
    assert!(
        String::from_utf8(xml)
            .unwrap()
            .contains("<cbc:BuyerReference>04011000-12345-03</cbc:BuyerReference>")
    );

    // Teilleistungen: 3 x 1,000.00 for January to March, one deciding day per month.
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": k, "teilleistungen": true, "leistungszeitraum": { "von": "2026-01-01", "bis": "2026-03-31" },
                "positionen": [{ "produkt_id": p, "menge": "3", "einheit": "Monat" }] }),
        )
        .await;
    let tl = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    let b = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": tl["buchung_id"] }))
        .await;
    let mut tage: Vec<&str> = b["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|z| z["meldedatum"].as_str())
        .collect();
    tage.sort();
    tage.dedup();
    assert_eq!(tage, ["2026-01-31", "2026-02-28", "2026-03-31"], "{b}");

    // Fall d: a Berichtigung of the details; the original stays open and keeps its Buchung.
    let be = i
        .ok(
            &t,
            &m,
            "rechnung.korrigieren",
            json!({ "rechnung_id": r["rechnung_id"], "grund": "angaben_falsch" }),
        )
        .await;
    assert_eq!(be["art"], "berichtigung");
    let be = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": be["rechnung_id"] }),
        )
        .await;
    assert!(be["buchung_id"].is_null(), "{be}");
    let o = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": r["rechnung_id"] }))
        .await;
    assert_ne!(o["zustand"], "storniert");
    assert_eq!(o["offen"], "1190.00");

    // USt-IdNr.: the query and its record are kept (dev fake), one row per query.
    const FR: &str = "FR12345678901"; // leakguard: allow (format pattern of the kb)
    let eu = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Exemple SARL", "land": "FR", "sitz": "eu", "ust_idnr": FR }),
        )
        .await;
    let g = i
        .ok(
            &t,
            &m,
            "ustidnr.pruefen",
            json!({ "ust_idnr": FR, "geschaeftspartner_id": eu }),
        )
        .await;
    assert_eq!(
        (g["ergebnis"].as_str(), g["art"].as_str()),
        (Some("bestaetigt"), Some("qualifiziert")),
        "{g}"
    );
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("select count(*) from ustid_abfrage")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(n, 2, "creation and the explicit query");
    i.ende().await;
}

/// § 14c UStG as Commands (kb umsatzsteuer/storno-und-14c.md, "Minderung der Kennzahl 69" and
/// "Buchung der Steuer nach § 14c UStG"): a Korrektur "Steuer zu hoch" that lowers the amount keeps
/// the original gross as base with the excess in Kennzahl 69 and takes both back in the period the
/// corrected Rechnung reaches the recipient; a Storno "unberechtigter Steuerausweis" books the whole
/// tax against an expense chosen once; the Finanzamt's consent reduces Kennzahl 69 of the period it
/// names. Konto 3851 is empty after both corrections.
#[tokio::test(flavor = "multi_thread")]
async fn tax_shown_too_high_or_without_right() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("14c@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "1000.00").await;
    let werte = |l: &Value| -> Value { l["stand"]["werte"].clone() };
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let saldo = |konto: &'static str| {
        sqlx::query_scalar::<_, Option<decuma_core::Betrag>>(
            "select sum(case when seite = 'haben' then betrag else -betrag end) from buchungszeile where konto = $1",
        )
        .bind(konto)
    };

    // b1: 19 % shown for a turnover owed at 7 %; corrected to 1,000.00 + 7 % (1,070.00), unpaid,
    // received on 02.04.: Kz 86 1,112.15 / 77.85 and Kz 69 112.15 in March, taken back in April.
    let r1 = i.rechnung(&t, &m, &k, &p, "1").await;
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "rechnung.korrigieren",
            json!({ "rechnung_id": r1["rechnung_id"], "grund": "steuer_zu_hoch" }),
        )
        .await;
    assert_eq!(s, 422, "the Folgefragen are required: {e}");
    let ko = i
        .ok(
            &t,
            &m,
            "rechnung.korrigieren",
            json!({ "rechnung_id": r1["rechnung_id"], "grund": "steuer_zu_hoch",
            "empfaenger_unternehmer": true, "datum": "2026-04-02" }),
        )
        .await;
    i.ok(&t, &m, "rechnung.entwurf_aendern", json!({ "rechnung_id": ko["rechnung_id"], "kunde_id": k, "leistungsdatum": "2026-03-02",
        "positionen": [{ "bezeichnung": "Beratung", "menge": "1", "einheit": "Stunde", "preis_netto": "1000.00", "kategorie": "erloes_inland_7", "steuersatz": "7" }] }))
        .await;
    i.ok(
        &t,
        &m,
        "rechnung.ausstellen",
        json!({ "rechnung_id": ko["rechnung_id"] }),
    )
    .await;
    let maerz = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
        .await;
    let w = werte(&maerz);
    assert_eq!(
        (&w["86"], &w["z14.steuer"], &w["69"], &w["83"], w.get("81")),
        (
            &json!("1112"),
            &json!("77.85"),
            &json!("112.15"),
            &json!("190.00"),
            None
        ),
        "{maerz}"
    );
    let april = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-04" }))
        .await;
    let w = werte(&april);
    assert_eq!(
        (&w["86"], &w["z14.steuer"], &w["69"], &w["83"]),
        (&json!("-112"), &json!("-7.85"), &json!("-112.15"), &json!("-120.00")),
        "{april}"
    );
    assert!(
        april["pruefungen"].as_array().unwrap().iter().all(|p| p["ok"] == true),
        "computed, not gated: {april}"
    );
    assert_eq!(
        saldo("3851").fetch_one(&mut db).await.unwrap().unwrap_or_default(),
        decuma_core::Betrag::ZERO
    );

    // c: an invoice to the wrong recipient, reversed; the expense Konto is asked once; the consent of
    // the Finanzamt names May.
    let r2 = i.rechnung(&t, &m, &k, &p, "1").await;
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "rechnung.zustimmung_14c_erfassen",
            json!({ "rechnung_id": r2["rechnung_id"],
            "mitgeteilt_am": "2026-03-20", "zeitraum_tag": "2026-05-01", "betrag": "190.00" }),
        )
        .await;
    assert_eq!(s, 409, "only after the Storno");
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "rechnung.stornieren",
            json!({ "rechnung_id": r2["rechnung_id"], "grund": "unberechtigter_steuerausweis" }),
        )
        .await;
    assert_eq!(s, 422, "the expense Konto is asked: {e}");
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "rechnung.stornieren",
            json!({ "rechnung_id": r2["rechnung_id"], "grund": "unberechtigter_steuerausweis", "aufwandskonto": "4400" }),
        )
        .await;
    assert_eq!(s, 422, "never a revenue Konto");
    let st = i
        .ok(
            &t,
            &m,
            "rechnung.stornieren",
            json!({ "rechnung_id": r2["rechnung_id"], "grund": "unberechtigter_steuerausweis", "aufwandskonto": "7650" }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "rechnung.ausstellen",
        json!({ "rechnung_id": st["rechnung_id"] }),
    )
    .await;
    let w = werte(
        &i.q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
            .await,
    );
    assert_eq!(
        (&w["69"], &w["83"], w.get("81")),
        (&json!("302.15"), &json!("380.00"), None),
        "{w}"
    );
    assert_eq!(
        saldo("7650").fetch_one(&mut db).await.unwrap(),
        Some("-190.00".parse().unwrap())
    );
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "rechnung.zustimmung_14c_erfassen",
            json!({ "rechnung_id": r2["rechnung_id"],
            "mitgeteilt_am": "2026-03-20", "zeitraum_tag": "2026-05-01", "betrag": "190.01" }),
        )
        .await;
    assert_eq!(s, 422, "never more than the tax shown");
    i.ok(
        &t,
        &m,
        "rechnung.zustimmung_14c_erfassen",
        json!({ "rechnung_id": r2["rechnung_id"],
        "mitgeteilt_am": "2026-03-20", "zeitraum_tag": "2026-05-01", "betrag": "190.00" }),
    )
    .await;
    let w = werte(
        &i.q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-05" }))
            .await,
    );
    assert_eq!((&w["69"], &w["83"]), (&json!("-190.00"), &json!("-190.00")), "{w}");
    assert_eq!(
        saldo("3851").fetch_one(&mut db).await.unwrap().unwrap_or_default(),
        decuma_core::Betrag::ZERO
    );
    assert_eq!(
        saldo("7650").fetch_one(&mut db).await.unwrap().unwrap_or_default(),
        decuma_core::Betrag::ZERO
    );
    i.ende().await;
}

/// § 27 Abs. 38 Nr. 2 UStG (owner decision 2026-11-24): a plain PDF for a service of 2027 to a
/// business at home is refused while the Gesamtumsatz of the previous year is not recorded; with
/// it recorded within the limit and the Kunde's consent (format pdf) it is issued.
#[tokio::test(flavor = "multi_thread")]
async fn pdf_for_2027_needs_the_recorded_turnover() {
    let i = start("2027-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("pdf2027@example.com", false).await;
    let k = i.kunde(&t, &m, json!({ "e_rechnung": "pdf" })).await;
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": k, "leistungsdatum": "2027-03-01",
                "positionen": [{ "bezeichnung": "Beratung", "menge": "4", "einheit": "Stunde", "preis_netto": "100.00", "steuersatz": "19" }] }),
        )
        .await;
    let (s, f) = i
        .cmd(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(
        (s, f["next_step"].as_str()),
        (
            422,
            Some("Vorjahresumsatz erfassen oder die strukturierte Rechnung ausstellen")
        ),
        "{f}"
    );
    i.ok(
        &t,
        &m,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2027-01-01", "gesamtumsatz_vorjahr": "500000.00" }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(r["format"], "pdf", "{r}");
    i.ende().await;
}

/// The stop action of the Mahnwesen: automatic drafts off, the levels stay.
#[tokio::test]
async fn mahnwesen_ausschalten_stops_the_automatic_drafts_and_keeps_the_levels() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("mahnung-aus@example.com", false).await;
    i.ok(
        &t,
        &m,
        "mahnwesen.einstellen",
        json!({ "stufen": [{ "tage": 7, "betreff": "Erinnerung {nummer}", "text": "Offen: {offen} EUR." }],
          "verzugszinsen": false, "vor_dem_senden_bestaetigen": true, "automatisch_erstellen": true }),
    )
    .await;
    let r = i.ok(&t, &m, "mahnwesen.ausschalten", json!({})).await;
    assert_eq!(
        (
            r["automatisch_erstellen"].as_bool(),
            r["stufen"].as_array().map(Vec::len)
        ),
        (Some(false), Some(1)),
        "{r}"
    );
    i.ende().await;
}

/// R8 (D-240): an Entwurf has no number; an issued Rechnung counts in the Voranmeldung under
/// Soll without being sent and starts no due date of the Mahnwesen while unsent; sending twice
/// keeps its one number.
#[tokio::test(flavor = "multi_thread")]
async fn issuing_is_not_sending() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("r8@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": k, "leistungsdatum": "2026-03-02", "positionen": [{ "produkt_id": p, "menge": "1" }] }),
        )
        .await;
    assert!(e["nummer"].is_null(), "an Entwurf has no number: {e}");
    let r = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(r["nummer"], "RE-2026-0001");
    let w = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
        .await["stand"]["werte"]
        .clone();
    assert_eq!(
        w["81"],
        json!("100"),
        "issued, not sent: in the Voranmeldung under Soll"
    );
    // Unsent and long past the due date: not overdue, no Mahnung.
    let t = i.uhr("2026-06-01T09:00:00Z", "r8@example.com").await;
    let l = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": r["rechnung_id"] }))
        .await;
    assert_eq!(l["zustand"], "ausgestellt");
    assert_eq!(i.q(&t, &m, "mahnung.liste", json!({})).await["gesamt"], 0);
    for _ in 0..2 {
        let s = i
            .ok(&t, &m, "rechnung.senden", json!({ "rechnung_id": r["rechnung_id"] }))
            .await;
        assert_eq!(s["nummer"].as_str().unwrap_or("RE-2026-0001"), "RE-2026-0001");
    }
    let l = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": r["rechnung_id"] }))
        .await;
    assert_eq!(l["nummer"], "RE-2026-0001", "sending twice gives no second number");
    let n = i.q(&t, &m, "rechnung.liste", json!({})).await;
    assert_eq!(n["gesamt"], 1);
    i.ende().await;
}

/// D-285: one step pauses everything that fires by itself, each marked with the reason; what a
/// person paused before stays paused; one Event for the one notice; a second call changes nothing.
/// One resume switches on exactly what the reason paused; what fell due meanwhile is listed and
/// not caught up; the next due run after the resume runs once.
#[tokio::test(flavor = "multi_thread")]
async fn automatik_pausieren_and_fortsetzen_by_reason() {
    let i = start("2026-03-02T09:00:00Z").await;
    let email = "automatik@example.com";
    let (t, m) = i.mandant(email, false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    // An overdue Rechnung: level 1 of the automatic Mahnwesen falls due on 23.03.
    i.ok(
        &t,
        &m,
        "mahnwesen.einstellen",
        json!({ "stufen": [{ "tage": 7, "betreff": "Erinnerung {nummer}", "text": "Offen: {offen} EUR." }],
          "verzugszinsen": false, "vor_dem_senden_bestaetigen": true, "automatisch_erstellen": true }),
    )
    .await;
    let r = i.rechnung(&t, &m, &k, &p, "1").await;
    i.ok(&t, &m, "rechnung.senden", json!({ "rechnung_id": r["rechnung_id"] }))
        .await;
    // Two Regeln, one of them paused by hand; two series, one of them paused by hand; a Fixkosten series.
    let regel = |name: &str| {
        json!({ "regel": { "name": name, "art": "kontierungsregel", "ausloeser": "vorgang.bereit",
            "aktion": { "command": "buchung.erfassen", "payload": { "beleg_id": "{{beleg_id}}", "belegdaten": { "belegdatum": "2026-04-01" } } } } })
    };
    let a = i.ok(&t, &m, "regel.anlegen", regel("Aktiv")).await["regel_id"].clone();
    let b = i.ok(&t, &m, "regel.anlegen", regel("Von Hand")).await["regel_id"].clone();
    for x in [&a, &b] {
        i.ok(&t, &m, "regel.aktivieren", json!({ "regel_id": x })).await;
    }
    i.ok(&t, &m, "regel.pausieren", json!({ "regel_id": b })).await;
    let neue_serie = json!({ "kunde_id": k, "positionen": [{ "produkt_id": p }], "intervall": "monat", "erster_lauf": "2026-04-01" });
    let s1 = i.ok(&t, &m, "serie.anlegen", neue_serie.clone()).await["serie_id"].clone();
    let s2 = i.ok(&t, &m, "serie.anlegen", neue_serie).await["serie_id"].clone();
    i.ok(&t, &m, "serie.pausieren", json!({ "serie_id": s2 })).await;
    let l = i
        .ok(
            &t,
            &m,
            "geschaeftspartner.anlegen",
            json!({ "rollen": ["lieferant"], "name": "Muster Leasing GmbH", "strasse": "Leasingweg 1", "plz": "12345", "ort": "Musterstadt" }),
        )
        .await;
    let vertrag = i.beleg(&t, &m, "Leasingvertrag V-0001").await;
    let f = i
        .ok(
            &t,
            &m,
            "fixkosten.anlegen",
            json!({ "lieferant_id": l["geschaeftspartner_id"], "kategorie": "miete_mit_ust", "brutto": "1190.00", "netto": "1000.00",
                "steuer": "190.00", "steuersatz": "19",
                "angaben": { "aussteller_anschrift": "Leasingweg 1, 12345 Musterstadt", "aussteller_steuernummer": "Muster-Steuernummer-L",
                    "empfaenger": "Muster GmbH", "empfaenger_anschrift": "Musterstraße 1, 12345 Musterstadt",
                    "rechnungsnummer": "V-0001", "leistung": "Leasing eines Kopiergeräts" },
                "zeitraum_je_rate": false, "intervall": "monat", "erster_termin": "2026-04-01",
                "vertrag_beleg_id": vertrag["beleg_id"], "vertragsdatum": "2026-02-10" }),
        )
        .await["fixkosten_id"]
        .clone();

    // The pause: the four kinds, each marked; nothing of the person's is touched.
    let p1 = i
        .ok(&t, &m, "automatik.pausieren", json!({ "grund": "downgrade" }))
        .await;
    let mut arten: Vec<&str> = p1["posten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["art"].as_str().unwrap())
        .collect();
    arten.sort();
    assert_eq!(arten, ["fixkosten", "mahnwesen", "regel", "serie"], "{p1}");
    let (ra, rb) = (
        i.q(&t, &m, "regel.lesen", json!({ "regel_id": a })).await,
        i.q(&t, &m, "regel.lesen", json!({ "regel_id": b })).await,
    );
    assert_eq!(
        (ra["aktiv"].as_bool(), ra["pausiert_durch"].as_str()),
        (Some(false), Some("downgrade")),
        "{ra}"
    );
    assert_eq!(
        (rb["pausiert_grund"].as_str(), rb["pausiert_durch"].as_str()),
        (Some("von_hand"), None),
        "{rb}"
    );
    let (x1, x2) = (
        i.q(&t, &m, "serie.lesen", json!({ "serie_id": s1 })).await,
        i.q(&t, &m, "serie.lesen", json!({ "serie_id": s2 })).await,
    );
    assert_eq!(
        (x1["zustand"].as_str(), x1["pausiert_durch"].as_str()),
        (Some("pausiert"), Some("downgrade"))
    );
    assert_eq!(
        (x2["zustand"].as_str(), x2["pausiert_durch"].as_str()),
        (Some("pausiert"), None)
    );
    let fx = i.q(&t, &m, "fixkosten.lesen", json!({ "fixkosten_id": f })).await;
    assert_eq!(
        (fx["zustand"].as_str(), fx["pausiert_durch"].as_str()),
        (Some("pausiert"), Some("downgrade"))
    );
    let mw = i.q(&t, &m, "mahnwesen.einstellungen", json!({})).await;
    assert_eq!(
        (mw["automatisch_erstellen"].as_bool(), mw["pausiert_durch"].as_str()),
        (Some(true), Some("downgrade")),
        "the settings stay: {mw}"
    );
    let events = |name: &'static str| {
        let admin = i.db.admin.clone();
        async move {
            let mut c = <sqlx::PgConnection as sqlx::Connection>::connect_with(&admin)
                .await
                .unwrap();
            sqlx::query_scalar::<_, i64>("select count(*) from event where type = $1")
                .bind(name)
                .fetch_one(&mut c)
                .await
                .unwrap()
        }
    };
    assert_eq!(events("automatik.pausiert").await, 1, "one Event, one notice");
    let p2 = i
        .ok(&t, &m, "automatik.pausieren", json!({ "grund": "downgrade" }))
        .await;
    assert_eq!(p2["posten"], json!([]), "nothing left to pause");
    assert_eq!(events("automatik.pausiert").await, 1, "no second notice");

    // Time passes: nothing fires, and what would have run is listed.
    let t = i.uhr("2026-06-15T09:00:00Z", email).await;
    decuma_server::takt(&i.app).await;
    let zaehle = |q: &'static str| {
        let admin = i.db.admin.clone();
        async move {
            let mut c = <sqlx::PgConnection as sqlx::Connection>::connect_with(&admin)
                .await
                .unwrap();
            sqlx::query_scalar::<_, i64>(q).fetch_one(&mut c).await.unwrap()
        }
    };
    let laeufe = || async {
        (
            zaehle("select count(*) from serie_lauf").await,
            zaehle("select count(*) from fixkosten_lauf").await,
            zaehle("select count(*) from mahnung").await,
        )
    };
    assert_eq!(laeufe().await, (0, 0, 0), "paused: nothing fires");
    let liste = i.q(&t, &m, "automatik.liste", json!({ "grund": "downgrade" })).await;
    let tage = |art: &str| -> Vec<String> {
        liste
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["art"] == art)
            .flat_map(|x| {
                x["ausgelassen"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a["datum"].as_str().unwrap().to_string())
            })
            .collect()
    };
    assert_eq!(tage("serie"), ["2026-04-01", "2026-05-01", "2026-06-01"]);
    assert_eq!(tage("fixkosten"), ["2026-04-01", "2026-05-01", "2026-06-01"]);
    assert_eq!(tage("mahnwesen"), ["2026-03-23"]);

    // The resume: exactly what the reason paused, nothing caught up.
    let r = i
        .ok(&t, &m, "automatik.fortsetzen", json!({ "grund": "downgrade" }))
        .await;
    assert_eq!(r["posten"].as_array().unwrap().len(), 4, "{r}");
    let (ra, rb) = (
        i.q(&t, &m, "regel.lesen", json!({ "regel_id": a })).await,
        i.q(&t, &m, "regel.lesen", json!({ "regel_id": b })).await,
    );
    assert_eq!(
        (ra["aktiv"].as_bool(), ra["pausiert_durch"].as_str()),
        (Some(true), None),
        "{ra}"
    );
    assert_eq!(rb["aktiv"], false, "paused by the person before: stays paused");
    let sl = |id: &Value| i.q(&t, &m, "serie.lesen", json!({ "serie_id": id }));
    assert_eq!(sl(&s1).await["zustand"], "aktiv");
    assert_eq!(
        sl(&s2).await["zustand"],
        "pausiert",
        "paused by the person before: stays paused"
    );
    assert!(i.q(&t, &m, "mahnwesen.einstellungen", json!({})).await["pausiert_durch"].is_null());
    decuma_server::takt(&i.app).await;
    assert_eq!(laeufe().await, (0, 0, 0), "nothing is caught up");
    // The next due date after the resume runs once.
    let t = i.uhr("2026-07-01T09:00:00Z", email).await;
    decuma_server::takt(&i.app).await;
    assert_eq!(
        laeufe().await,
        (1, 1, 0),
        "the 1 July run only; level 1 of 23 March is not caught up"
    );
    let x = i.q(&t, &m, "serie.lesen", json!({ "serie_id": s1 })).await;
    assert_eq!(x["laeufe"].as_array().unwrap().len(), 1, "{x}");
    i.ende().await;
}

/// The XRechnung of a Rechnung issued as PDF (catalog re-ausgang-015 to -017; kb
/// accounting/e-rechnung.md, "Nachträglich erzeugte E-Rechnung zu einer ausgestellten sonstigen
/// Rechnung"): without the duty a copy of the same Rechnung from the stored data (number, date, 380,
/// the address as issued); with the duty (2027, not transmitted by 31.12.2026) the copy is refused
/// and "als E-Rechnung berichtigen" makes a 384 XRechnung naming the original, without a Buchung.
#[tokio::test(flavor = "multi_thread")]
async fn xml_copy_of_a_pdf_rechnung_and_the_berichtigung_as_e_invoice() {
    let email = "xmlkopie@example.com";
    let i = start("2026-12-20T09:00:00Z").await;
    let (t, m) = i.mandant(email, false).await;
    let k = i.kunde(&t, &m, json!({ "e_rechnung": "pdf", "nummer": "KD-7" })).await;
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": k, "leistungsdatum": "2026-12-15",
                "positionen": [{ "bezeichnung": "Beratung", "menge": "20", "einheit": "Stunde", "preis_netto": "100.00", "steuersatz": "19" }] }),
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(r["format"], "pdf", "{r}");
    let id = json!({ "rechnung_id": r["rechnung_id"] });
    let nr = r["nummer"].as_str().unwrap().to_string();
    i.ok(
        &t,
        &m,
        "rechnungsangaben.setzen",
        json!({ "absender": { "strasse": "Beispielallee 9", "plz": "12345", "ort": "Musterstadt", "email": "rechnung@example.com",
            "telefon": "+49 30 0000000", "iban": format!("DE{}{:018}", "00", 7) } }),
    )
    .await;
    let x = i.q(&t, &m, "rechnung.xml_kopie", id.clone()).await;
    let xml = x["inhalt"].as_str().unwrap();
    for s in [
        format!("<cbc:ID>{nr}</cbc:ID>"),
        "<cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>".into(),
        "Musterstraße 1".into(),
    ] {
        assert!(xml.contains(&s), "{s}: {xml}");
    }
    assert!(
        !xml.contains("Beispielallee 9"),
        "today's address is not the issued one"
    );
    let (s, f) = i.cmd(&t, &m, "rechnung.als_e_rechnung_berichtigen", id.clone()).await;
    assert_eq!(
        (s, f["next_step"].as_str()),
        (409, Some("XML-Kopie herunterladen")),
        "{f}"
    );

    // In 2027 the PDF goes out after the transition of § 27 Abs. 38 Nr. 1 UStG: a Berichtigung.
    let t = i.uhr("2027-01-05T09:00:00Z", email).await;
    let (s, f) = i
        .post("/v1/queries/rechnung.xml_kopie", Some(&t), Some(&m), id.clone())
        .await;
    assert_eq!(
        (s, f["next_step"].as_str()),
        (409, Some("Als E-Rechnung berichtigen und den Entwurf ausstellen")),
        "{f}"
    );
    let b = i.ok(&t, &m, "rechnung.als_e_rechnung_berichtigen", id).await;
    assert_eq!(
        (b["art"].as_str(), b["format"].as_str(), b["korrektur_von"].as_str()),
        (Some("berichtigung"), Some("xrechnung"), r["rechnung_id"].as_str()),
        "{b}"
    );
    // The draft names the original by number and date, as its preview shows.
    assert_eq!(
        (b["bezug"]["nummer"].as_str(), b["bezug"]["rechnungsdatum"].as_str()),
        (Some(nr.as_str()), Some("2026-12-20")),
        "{b}"
    );
    let a = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": b["rechnung_id"] }),
        )
        .await;
    assert!(a["buchung_id"].is_null(), "no Buchung: {a}");
    let datei = a["dateien"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["art"] == "xrechnung")
        .unwrap_or_else(|| panic!("{a}"));
    let xml = String::from_utf8(i.datei(&t, &m, datei["hash"].as_str().unwrap()).await).unwrap();
    assert!(xml.contains("<cbc:InvoiceTypeCode>384</cbc:InvoiceTypeCode>"), "{xml}");
    let bezug = xml
        .split("<cac:InvoiceDocumentReference>")
        .nth(1)
        .and_then(|x| x.split("</cac:InvoiceDocumentReference>").next())
        .unwrap_or_default();
    assert!(
        bezug.contains(&format!("<cbc:ID>{nr}</cbc:ID>"))
            && bezug.contains("<cbc:IssueDate>2026-12-20</cbc:IssueDate>"),
        "{xml}"
    );
    if std::env::var("DECUMA_ORAKEL").as_deref() == Ok("1") {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let f = root.join("target/orakel/berichtigung-384-command.xml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, &xml).unwrap();
        let o = std::process::Command::new(root.join("scripts/orakel/e-rechnung-pruefen.sh"))
            .arg(&f)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&o.stdout);
        println!("e-rechnung oracle (command): {text}");
        assert!(text.lines().any(|l| l.starts_with("OK ")), "{text}");
    }
    i.ende().await;
}

/// The value reported in a Kennzahl of a Meldung, zero when the field is absent.
async fn kz(i: &I, t: &str, m: &str, meldung: &str, k: &str) -> String {
    let l = i.q(t, m, "meldung.lesen", json!({ "meldung": meldung })).await;
    l["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == k)
        .and_then(|w| w["exakt"].as_str())
        .unwrap_or("0")
        .parse::<decuma_core::Betrag>()
        .unwrap()
        .normalize()
        .to_string()
}

/// Anzahlungsrechnung and Schlussrechnung under Sollversteuerung (catalog op-anzahlung-001, -003,
/// -004; kb buchfuehrung/skonto-anzahlung-forderungsausfall.md, Beispiel 3; § 13 Abs. 1 Nr. 1
/// Buchst. a Satz 4, § 14 Abs. 5 UStG, Abschnitt 14.8 UStAE): the Anzahlungsrechnung posts nothing
/// and is an Offener Posten of its own (an e-invoice of type 386); each payment books Erhaltene
/// Anzahlungen and the tax of the share received in the month of receipt; the Schlussrechnung (380)
/// shows the whole supply, deducts the Anzahlungen received with their tax (BT-113) and books the
/// rest in the month of the supply; the rest payment changes no Kennzahl.
#[tokio::test(flavor = "multi_thread")]
async fn anzahlungsrechnung_und_schlussrechnung() {
    let i = start("2026-03-15T09:00:00Z").await;
    let mail = "anzahlung@example.com";
    let (t, m) = i.mandant(mail, false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let pos = |netto: &str| json!([{ "bezeichnung": "Beratungsprojekt Einführung", "menge": "1", "einheit": "pauschal", "preis_netto": netto, "kategorie": "erloes_inland_19" }]);
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "art": "anzahlung", "kunde_id": k, "leistungsdatum": "2026-05-31", "positionen": pos("2000.00") }),
        )
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(a["art"], "anzahlung");
    assert!(a["buchung_id"].is_null(), "no Buchung: {a}");
    assert_eq!(a["offen"], "2380.00", "{a}");
    let pdf = a["dateien"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["art"] == "zugferd")
        .unwrap();
    let pdf = String::from_utf8_lossy(&i.datei(&t, &m, pdf["hash"].as_str().unwrap()).await).to_string();
    assert!(
        pdf.contains("<ram:TypeCode>386</ram:TypeCode>"),
        "type 386 in the embedded XML"
    );
    assert_eq!(kz(&i, &t, &m, "ustva-2026-03", "81").await, "0");
    let op = i
        .q(&t, &m, "offener_posten.lesen", json!({ "posten_id": a["posten_id"] }))
        .await;
    assert_eq!(
        (op["art"].as_str(), op["rest"].as_str()),
        (Some("anzahlung"), Some("2380.00")),
        "{op}"
    );
    // op-anzahlung-004: half paid in March; op-anzahlung-003: the rest in April.
    for (tag, betrag) in [("2026-03-22", "1190.00"), ("2026-04-01", "1190.00")] {
        i.ok(
            &t,
            &m,
            "zahlung.erfassen",
            json!({ "posten": [{ "posten_id": a["posten_id"], "betrag": betrag }], "datum": tag, "weg": "bank" }),
        )
        .await;
    }
    assert_eq!(kz(&i, &t, &m, "ustva-2026-03", "81").await, "1000");
    assert_eq!(kz(&i, &t, &m, "ustva-2026-04", "81").await, "1000");
    let t = i.uhr("2026-05-31T09:00:00Z", mail).await;
    // op-anzahlung-005 (D-262): a Rechnung to this Kunde asks whether an Anzahlung belongs to it.
    let r = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": k, "leistungsdatum": "2026-05-31", "positionen": pos("100.00") }),
        )
        .await;
    let (st, x) = i
        .cmd(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": r["rechnung_id"] }),
        )
        .await;
    assert_eq!(st, 409, "a question, not a warning: {x}");
    i.ok(
        &t,
        &m,
        "rechnung.ausstellen",
        json!({ "rechnung_id": r["rechnung_id"], "unrelated_anzahlungen": true }),
    )
    .await;
    // § 14 Abs. 5 UStG: a Schlussrechnung that leaves out an Anzahlung received is refused
    // (op-anzahlung-005), and so is one whose total is below the Anzahlungen.
    let ohne = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "art": "schluss", "kunde_id": k, "leistungsdatum": "2026-05-31", "positionen": pos("6000.00") }),
        )
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": ohne["rechnung_id"] }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let klein = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "schluss", "kunde_id": k, "leistungsdatum": "2026-05-31", "anzahlungen": [a["rechnung_id"]], "positionen": pos("1000.00") }))
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": klein["rechnung_id"] }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    for x in [&ohne, &klein] {
        i.ok(
            &t,
            &m,
            "rechnung.entwurf_loeschen",
            json!({ "rechnung_id": x["rechnung_id"] }),
        )
        .await;
    }
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "schluss", "kunde_id": k, "leistungsdatum": "2026-05-31", "anzahlungen": [a["rechnung_id"]], "positionen": pos("6000.00") }))
        .await;
    let s = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(s["summen"]["brutto"], "7140.00");
    assert_eq!(s["deductions"][0]["net"], "2000.00", "{s}");
    assert_eq!(s["deductions"][0]["tax"], "380.00", "{s}");
    assert_eq!(s["amount_due"], "4760.00");
    assert_eq!(s["offen"], "4760.00");
    let pdf = s["dateien"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["art"] == "zugferd")
        .unwrap();
    let pdf = String::from_utf8_lossy(&i.datei(&t, &m, pdf["hash"].as_str().unwrap()).await).to_string();
    assert!(
        pdf.contains("<ram:TotalPrepaidAmount>2380.00</ram:TotalPrepaidAmount>"),
        "BT-113"
    );
    assert!(
        pdf.contains("<ram:DuePayableAmount>4760.00</ram:DuePayableAmount>"),
        "BT-115"
    );
    let a = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": a["rechnung_id"] }))
        .await;
    assert_eq!(
        (a["zustand"].as_str(), a["offen"].as_str()),
        (Some("settled"), Some("0.00")),
        "{a}"
    );
    assert_eq!(
        kz(&i, &t, &m, "ustva-2026-05", "81").await,
        "4100",
        "the rest and the other Rechnung"
    );
    let t = i.uhr("2026-06-14T09:00:00Z", mail).await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": s["posten_id"] }], "datum": "2026-06-14", "weg": "bank" }),
    )
    .await;
    assert_eq!(kz(&i, &t, &m, "ustva-2026-06", "81").await, "0");
    let s = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": s["rechnung_id"] }))
        .await;
    assert_eq!(s["zustand"], "bezahlt");
    i.ende().await;
}

/// An Anzahlungsrechnung nobody pays (catalog op-anzahlung-002; Abschnitt 14.8 Abs. 2 and 5 UStAE):
/// no tax and nothing deducted; the Schlussrechnung that names it shows the whole supply, and the
/// request is settled by it. Its BG-3 and BT-22 (op-anzahlung-014); a payment received after the supply is no Anzahlung
/// of the Schlussrechnung (op-anzahlung-015).
#[tokio::test(flavor = "multi_thread")]
async fn anzahlungsrechnung_ohne_zahlung() {
    let i = start("2026-03-15T09:00:00Z").await;
    let mail = "unbezahlt@example.com";
    let (t, m) = i.mandant(mail, false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let pos = |netto: &str| json!([{ "bezeichnung": "Beratungsprojekt Einführung", "menge": "1", "einheit": "pauschal", "preis_netto": netto, "kategorie": "erloes_inland_19" }]);
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "art": "anzahlung", "kunde_id": k, "service_time_not_agreed": true, "positionen": pos("2000.00") }),
        )
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    let t = i.uhr("2026-05-31T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "schluss", "kunde_id": k, "leistungsdatum": "2026-05-31", "anzahlungen": [a["rechnung_id"]], "positionen": pos("6000.00") }))
        .await;
    let s = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(s["offen"], "7140.00", "{s}");
    assert_eq!(kz(&i, &t, &m, "ustva-2026-03", "81").await, "0");
    assert_eq!(kz(&i, &t, &m, "ustva-2026-05", "81").await, "6000");
    // op-anzahlung-014: one BG-3 per Anzahlungsrechnung named, BT-22 says it is settled unpaid.
    let pdf = s["dateien"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["art"] == "zugferd")
        .unwrap();
    let pdf = String::from_utf8_lossy(&i.datei(&t, &m, pdf["hash"].as_str().unwrap()).await).to_string();
    assert!(pdf.contains("<ram:InvoiceReferencedDocument>"), "BG-3");
    assert!(pdf.contains("wurde vor der Leistung nichts gezahlt"), "BT-22");
    assert!(!pdf.contains("TotalPrepaidAmount"), "no BT-113");
    let a = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": a["rechnung_id"] }))
        .await;
    assert_eq!(a["offen"], "0.00", "{a}");
    // op-anzahlung-014 event 2: a later payment quoting the Anzahlungsrechnung pays the Schlussrechnung.
    let konto = i
        .ok(
            &t,
            &m,
            "bankkonto.anlegen",
            json!({ "name": "Konto", "iban": format!("DE{}{:018}", "00", 1), "anfangssaldo": "0.00", "eroeffnet_am": "2026-01-01" }),
        )
        .await["bankkonto_id"]
        .clone();
    let t = i.uhr("2026-06-05T09:00:00Z", mail).await;
    let u = i
        .ok(
            &t,
            &m,
            "bankumsaetze.einliefern",
            json!({ "bankkonto_id": konto, "anfangssaldo": { "betrag": "0.00", "datum": "2026-06-05" },
                "endsaldo": { "betrag": "2380.00", "datum": "2026-06-05" },
                "umsaetze": [{ "buchungstag": "2026-06-05", "betrag": "2380.00", "name": "Beispiel AG", "verwendungszweck": a["nummer"] }] }),
        )
        .await["umsatz_ids"][0]
        .clone();
    let l = i.q(&t, &m, "bankumsatz.lesen", json!({ "umsatz_id": u })).await;
    let kd = &l["kandidaten"][0];
    assert_eq!(
        (kd["posten_id"].as_str(), l["kandidaten"].as_array().unwrap().len()),
        (s["posten_id"].as_str(), 1),
        "{l}"
    );
    assert!(
        kd["gruende"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["code"] == "anzahlungsrechnung"),
        "{kd}"
    );
    i.ok(
        &t,
        &m,
        "bankumsatz.zuordnen",
        json!({ "umsatz_id": u, "posten": [s["posten_id"]] }),
    )
    .await;
    let s2 = i
        .q(&t, &m, "rechnung.lesen", json!({ "rechnung_id": s["rechnung_id"] }))
        .await;
    assert_eq!(s2["offen"], "4760.00", "{s2}");
    assert_eq!(kz(&i, &t, &m, "ustva-2026-06", "81").await, "0");
    // op-anzahlung-015: a payment booked as Anzahlung but received after the supply is no Anzahlung.
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "art": "anzahlung", "kunde_id": k, "leistungsdatum": "2026-06-30", "positionen": pos("2000.00") }),
        )
        .await;
    let a2 = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    let t = i.uhr("2026-07-03T09:00:00Z", mail).await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": a2["posten_id"] }], "datum": "2026-07-03", "weg": "bank" }),
    )
    .await;
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "schluss", "kunde_id": k, "leistungsdatum": "2026-06-30", "anzahlungen": [a2["rechnung_id"]], "positionen": pos("6000.00") }))
        .await;
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(st, 422, "{r}");
    i.ende().await;
}

async fn saldo(i: &I, t: &str, m: &str, konto: &str, bis: &str) -> String {
    let b = i.q(t, m, "konto.blatt", json!({ "konto": konto, "bis": bis })).await;
    b["endsaldo"].as_str().unwrap_or("0").to_string()
}

/// An Anzahlung under Istversteuerung (catalog op-anzahlung-009; kb buchfuehrung/anzahlung-und-
/// schlussrechnung-sonderfaelle.md, Abschnitt 1; § 13 Abs. 1 Nr. 1 Buchst. b, § 20 UStG, Abschnitt
/// 13.6 Abs. 1 Satz 2 UStAE): the Anzahlung's tax in the month of receipt; the Schlussrechnung's tax
/// on „Umsatzsteuer nicht fällig“ less the Anzahlung's, nothing reported in May; the rest due with
/// its payment.
#[tokio::test(flavor = "multi_thread")]
async fn anzahlung_bei_istversteuerung() {
    let i = start("2026-03-15T09:00:00Z").await;
    let mail = "anzahlung-ist@example.com";
    let (t, m) = i.mandant(mail, false).await;
    i.ok(&t, &m, "stammdaten.ab_setzen", json!({ "gueltig_ab": "2026-02-01", "besteuerungsart": "ist", "voranmeldungszeitraum": "monat", "kleinunternehmer": false }))
        .await;
    let k = i.kunde(&t, &m, json!({})).await;
    let pos = |netto: &str| json!([{ "bezeichnung": "Beratungsprojekt Einführung", "menge": "1", "einheit": "pauschal", "preis_netto": netto, "kategorie": "erloes_inland_19" }]);
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "art": "anzahlung", "kunde_id": k, "leistungsdatum": "2026-05-31", "positionen": pos("2000.00") }),
        )
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": a["posten_id"] }], "datum": "2026-03-22", "weg": "bank" }),
    )
    .await;
    assert_eq!(kz(&i, &t, &m, "ustva-2026-03", "81").await, "2000");
    assert_eq!(
        saldo(&i, &t, &m, "3250", "2026-03-31").await,
        "-2000.00",
        "Erhaltene Anzahlungen from the supplement"
    );
    let t = i.uhr("2026-05-31T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "schluss", "kunde_id": k, "leistungsdatum": "2026-05-31", "anzahlungen": [a["rechnung_id"]], "positionen": pos("6000.00") }))
        .await;
    let s = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(s["offen"], "4760.00", "{s}");
    assert_eq!(kz(&i, &t, &m, "ustva-2026-05", "81").await, "0", "nothing in May");
    assert_eq!(
        saldo(&i, &t, &m, "3816", "2026-05-31").await,
        "-760.00",
        "nicht fällig: 1,140.00 less 380.00"
    );
    assert_eq!(saldo(&i, &t, &m, "3250", "2026-05-31").await, "0.00");
    let t = i.uhr("2026-06-14T09:00:00Z", mail).await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": s["posten_id"] }], "datum": "2026-06-14", "weg": "bank" }),
    )
    .await;
    assert_eq!(kz(&i, &t, &m, "ustva-2026-06", "81").await, "4000");
    assert_eq!(saldo(&i, &t, &m, "3816", "2026-06-30").await, "0.00");
    i.ende().await;
}

/// An Anzahlung to a Kleinunternehmer (catalog op-anzahlung-010; kb Abschnitt 2; § 19 Abs. 1 UStG,
/// Abschnitt 19.2 Abs. 1 Satz 2 and 14.8 Abs. 7 Satz 1 UStAE): no tax shown, received on Erhaltene
/// Anzahlungen without tax, in the Gesamtumsatz on the day of receipt, deducted without tax.
#[tokio::test(flavor = "multi_thread")]
async fn anzahlung_als_kleinunternehmer() {
    let i = start("2026-04-01T09:00:00Z").await;
    let mail = "anzahlung-ku@example.com";
    let (t, m) = i.mandant(mail, true).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let pos = |netto: &str| json!([{ "bezeichnung": "Webdesign Startseite", "menge": "1", "einheit": "pauschal", "preis_netto": netto, "kategorie": "erloes_kleinunternehmer" }]);
    let e = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "art": "anzahlung", "kunde_id": k, "leistungsdatum": "2026-06-30", "positionen": pos("1000.00") }),
        )
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(a["summen"]["brutto"], "1000.00", "no tax shown: {a}");
    let vorher =
        i.q(&t, &m, "kleinunternehmer.status", json!({ "jahr": 2026 })).await["gesamtumsatz"]["betrag"].clone();
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": a["posten_id"] }], "datum": "2026-04-08", "weg": "bank" }),
    )
    .await;
    let nachher =
        i.q(&t, &m, "kleinunternehmer.status", json!({ "jahr": 2026 })).await["gesamtumsatz"]["betrag"].clone();
    assert_eq!(
        (vorher.as_str(), nachher.as_str()),
        (Some("0"), Some("1000.00")),
        "counts at receipt"
    );
    assert_eq!(saldo(&i, &t, &m, "3250", "2026-04-30").await, "-1000.00");
    let t = i.uhr("2026-06-30T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "schluss", "kunde_id": k, "leistungsdatum": "2026-06-30", "anzahlungen": [a["rechnung_id"]], "positionen": pos("3000.00") }))
        .await;
    let s = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(
        (s["offen"].as_str(), s["deductions"][0]["tax"].as_str()),
        (Some("2000.00"), Some("0")),
        "{s}"
    );
    let nachher =
        i.q(&t, &m, "kleinunternehmer.status", json!({ "jahr": 2026 })).await["gesamtumsatz"]["betrag"].clone();
    assert_eq!(
        nachher, "1000.00",
        "the Schlussrechnung adds nothing until the rest is received"
    );
    assert_eq!(saldo(&i, &t, &m, "3250", "2026-06-30").await, "0.00");
    i.ende().await;
}

/// Anzahlungen without domestic tax (catalog op-anzahlung-011, -012, -013; kb Abschnitt 3; Abschnitt
/// 13.5 Abs. 4 UStAE, Anleitung USt 1 E 2026): an export Anzahlung is reported nowhere at receipt and
/// the whole amount in Kennzahl 43 with the Schlussrechnung; § 13b (Kennzahl 60) is refused; a
/// Schlussrechnung with another treatment than its Anzahlung is refused.
#[tokio::test(flavor = "multi_thread")]
async fn anzahlung_ohne_inlandssteuer() {
    let i = start("2026-03-01T09:00:00Z").await;
    let mail = "anzahlung-frei@example.com";
    let (t, m) = i.mandant(mail, false).await;
    let ch = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Beispiel SA", "land": "CH", "sitz": "drittland", "plz": "8000", "ort": "Beispielort" }),
        )
        .await;
    let pos = |netto: &str, kat: &str| json!([{ "bezeichnung": "Sondermaschine Typ A", "menge": "1", "einheit": "Stück", "preis_netto": netto, "kategorie": kat }]);
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "anzahlung", "kunde_id": ch, "leistungsdatum": "2026-05-20", "positionen": pos("5000.00", "erloes_ausfuhr") }))
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": a["posten_id"] }], "datum": "2026-03-10", "weg": "bank" }),
    )
    .await;
    assert_eq!(
        kz(&i, &t, &m, "ustva-2026-03", "43").await,
        "0",
        "no Kennzahl at receipt"
    );
    let t = i.uhr("2026-05-20T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "schluss", "kunde_id": ch, "leistungsdatum": "2026-05-20", "anzahlungen": [a["rechnung_id"]], "positionen": pos("20000.00", "erloes_ausfuhr") }))
        .await;
    let s = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(s["offen"], "15000.00", "{s}");
    assert_eq!(
        kz(&i, &t, &m, "ustva-2026-05", "43").await,
        "20000",
        "the whole amount with the supply"
    );
    // op-anzahlung-012: § 13b, Kennzahl 60.
    let bau = i.kunde(&t, &m, json!({ "name": "Bau Muster GmbH" })).await;
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "anzahlung", "kunde_id": bau, "leistungsdatum": "2026-08-31", "positionen": pos("10000.00", "erloes_kunde_schuldet_steuer") }))
        .await;
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(st, 422, "{r}");
    assert!(r.to_string().contains("ganze Entgelt"), "{r}");
    // op-anzahlung-013: the Anzahlung is export, the Schlussrechnung taxable at home.
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "anzahlung", "kunde_id": ch, "leistungsdatum": "2026-07-20", "positionen": pos("4000.00", "erloes_ausfuhr") }))
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": a["posten_id"] }], "datum": "2026-05-21", "weg": "bank" }),
    )
    .await;
    let t = i.uhr("2026-07-20T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "rechnung.entwurf_anlegen", json!({ "art": "schluss", "kunde_id": ch, "leistungsdatum": "2026-07-20", "anzahlungen": [a["rechnung_id"]], "positionen": pos("10000.00", "erloes_inland_19") }))
        .await;
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "rechnung.ausstellen",
            json!({ "rechnung_id": e["rechnung_id"] }),
        )
        .await;
    assert_eq!(st, 422, "{r}");
    assert!(r.to_string().contains("berichtigt"), "{r}");
    i.ende().await;
}
