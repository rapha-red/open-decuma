//! Books 3 (#123), Einnahmen: one test per acceptance criterion without a screen, against a
//! local instance with the mail sink and the clock set; no test needs the network. Amounts are
//! round and synthetic. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use base64::Engine;
use decuma_core::{Clock as _, SettableClock};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

use crate::common;
use common::PASSWORT;

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    clock: Arc<SettableClock>,
    http: reqwest::Client,
    /// The second-factor secret per address, for a later sign-in (ADR 0036).
    secrets: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

async fn start(zeit: &str) -> I {
    seeded(zeit, None).await
}

/// The instance at `zeit` on a copy of the seeded template of `seed`, or on an empty database.
async fn seeded(zeit: &str, seed: Option<&str>) -> I {
    let o = common::open(zeit, seed).await;
    I {
        url: common::serve(&o.app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app: o.app,
        clock: o.clock,
        http: reqwest::Client::new(),
        secrets: Default::default(),
    }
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
            .secrets
            .lock()
            .unwrap()
            .get(email)
            .map(|g| decuma_mandant::totp_code(g, self.clock.now()).unwrap());
        let (_, r) = self
            .post(
                "/v1/commands/session.sign_in",
                None,
                None,
                json!({ "email": email, "password": PASSWORT, "code": code }),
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
            .get(format!("{}/v1/files/{hash}", self.url))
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
        self.mandant_als(
            email,
            ku,
            json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            json!({ "steuernummer": "Muster-Steuernummer", "ust_idnr": format!("DE{}", "0".repeat(9)) }),
        )
        .await
    }
    /// A Mandant created with `neu`, master data `stamm` and the sender address.
    async fn mandant_als(&self, email: &str, ku: bool, neu: Value, stamm: Value) -> (String, String) {
        self.post(
            "/v1/commands/account.register",
            None,
            None,
            json!({ "email": email, "password": PASSWORT }),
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
            "/v1/commands/account.confirm_email",
            None,
            None,
            json!({ "token": link.split("token=").nth(1).unwrap() }),
        )
        .await;
        let (_, r) = self
            .post(
                "/v1/commands/session.sign_in",
                None,
                None,
                json!({ "email": email, "password": PASSWORT }),
            )
            .await;
        let t = r["token"].as_str().unwrap().to_string();
        let g = decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        self.secrets.lock().unwrap().insert(email.into(), g);
        let (s, r) = self
            .post("/v1/commands/mandant.create", Some(&t), None, neu.clone())
            .await;
        assert_eq!(s, 200, "{r}");
        let m = r["mandant_id"].as_str().unwrap().to_string();
        self.ok(&t, &m, "master_data.set", stamm).await;
        if neu["mandantenart"] == "natuerliche_person" {
            let person = self.q(&t, &m, "mandant.get", json!({})).await["persons"][0]["id"].clone();
            self.ok(
                &t,
                &m,
                "betrieb.create",
                json!({ "name": "Übersetzung", "person_id": person, "taetigkeitsart": "freiberuflich" }),
            )
            .await;
        }
        self.ok(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": ku }),
        )
        .await;
        self.ok(
            &t,
            &m,
            "invoice_details.set",
            json!({ "sender": { "street": "Musterstraße 1", "postal_code": "12345", "city": "Musterstadt" } }),
        )
        .await;
        self.ok(
            &t,
            &m,
            "invoice_details.set_sender_identity",
            json!({ "email": "rechnung@example.com" }),
        )
        .await;
        (t, m)
    }
    async fn kunde(&self, t: &str, m: &str, extra: Value) -> String {
        let mut p = json!({ "roles": ["kunde"], "name": "Beispiel AG", "street": "Beispielweg 2", "postal_code": "54321",
            "city": "Beispielstadt", "customer_kind": "unternehmer", "email_invoice": "buchhaltung@example.com" });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        self.ok(t, m, "business_partner.create", p).await["business_partner_id"]
            .as_str()
            .unwrap()
            .into()
    }
    async fn produkt(&self, t: &str, m: &str, preis: &str) -> String {
        self.ok(
            t,
            m,
            "product.create",
            json!({ "name": "Beratung", "unit": "Stunde", "net_price": preis, "category": "erloes_inland_19", "steuersatz": "19" }),
        )
        .await["product_id"]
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
                "invoice.create_draft",
                json!({ "customer_id": kunde, "leistungsdatum": "2026-03-02", "line_items": [{ "product_id": produkt, "quantity": menge }] }),
            )
            .await;
        self.ok(t, m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
            .await
    }
    /// A Beleg delivered as a one-page file.
    async fn beleg(&self, t: &str, m: &str, text: &str) -> Value {
        let d: Value = self
            .http
            .post(format!("{}/v1/files", self.url))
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
        self.ok(t, m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await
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
    assert_eq!(r["number"], "RE-2026-0001");
    assert_eq!(r["totals"]["brutto"], "1190.00");
    assert_eq!(r["state"], "ausgestellt");
    let s = i
        .ok(&t, &m, "invoice.send", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_eq!(s["state"], "gesendet");
    let mail = i
        .post_eingang()
        .into_iter()
        .find(|n| n.an == "buchhaltung@example.com")
        .unwrap();
    assert_eq!(mail.absender_name.as_deref(), Some("Muster GmbH über Decuma"));
    assert_eq!(mail.antwort_an.as_deref(), Some("rechnung@example.com"));
    assert_eq!(mail.anhaenge[0].name, "RE-2026-0001.pdf");
    let b = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_eq!(b["soll"], "1190.00");
    let op = i
        .q(&t, &m, "open_item.get", json!({ "open_item_id": r["open_item_id"] }))
        .await;
    assert_eq!(op["remainder"], "1190.00");
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": r["open_item_id"] }], "date": "2026-03-02", "weg": "bank" }),
    )
    .await;
    let r = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_eq!(r["state"], "bezahlt");
    i.ende().await;
}

/// The same Rechnung delivered as structured fields with Markdown through REST (the editor's way)
/// and through the CLI with an API-Schlüssel renders to the same bytes, which equal the golden
/// file.
#[tokio::test(flavor = "multi_thread")]
async fn rest_and_cli_render_the_same_bytes() {
    let i = start("2026-03-02T09:00:00Z").await;
    let entwurf = |k: &str| {
        json!({ "customer_id": k, "leistungsdatum": "2026-03-02", "text": "# Danke\n- Beratung im März\nZahlbar per **Überweisung**.",
            "line_items": [{ "name": "Beratung", "quantity": "2", "unit": "Stunde", "net_price": "100.00", "steuersatz": "19" }] })
    };
    let (t, m) = i.mandant("rest@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let e = i.ok(&t, &m, "invoice.create_draft", entwurf(&k)).await;
    let r = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let rest = i.datei(&t, &m, r["files"][0]["hash"].as_str().unwrap()).await;

    let (t2, m2) = i.mandant("cli@example.com", false).await;
    let k2 = i.kunde(&t2, &m2, json!({})).await;
    let key = i
        .ok(
            &t2,
            &m2,
            "api_key.create",
            json!({ "name": "Skript", "approval_classes": ["ledger_write"] }),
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
    let e2 = cli(&["invoice.create_draft", "--payload", &entwurf(&k2).to_string()]);
    let r2 = cli(&[
        "invoice.issue",
        "--payload",
        &json!({ "invoice_id": e2["invoice_id"] }).to_string(),
    ]);
    let ueber_cli = i.datei(&t2, &m2, r2["files"][0]["hash"].as_str().unwrap()).await;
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

/// 16 Rechnungen issued in parallel (past the 8 the test lets race) get 1 to 16 without gap or duplicate; a deleted Entwurf
/// leaves no gap.
#[tokio::test(flavor = "multi_thread")]
async fn parallel_issuing_is_gapless() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("parallel@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "10.00").await;
    let mut ids = vec![];
    for _ in 0..17 {
        let e = i
            .ok(
                &t,
                &m,
                "invoice.create_draft",
                json!({ "customer_id": k, "leistungsdatum": "2026-03-02", "line_items": [{ "product_id": p }] }),
            )
            .await;
        ids.push(e["invoice_id"].as_str().unwrap().to_string());
    }
    i.ok(&t, &m, "invoice.delete_draft", json!({ "invoice_id": ids[16] }))
        .await;
    let mut set = tokio::task::JoinSet::new();
    // 16 issuings race for the number, but no more than the pool serves at once: the rest would wait
    // for a connection past its acquire timeout on a loaded host, which is not what the test proves.
    let frei = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
    for id in &ids[..16] {
        let (http, url, t, m, id) = (i.http.clone(), i.url.clone(), t.clone(), m.clone(), id.clone());
        let frei = frei.clone();
        set.spawn(async move {
            let _platz = frei.acquire().await.unwrap();
            let r = http
                .post(format!("{url}/v1/commands/invoice.issue"))
                .bearer_auth(t)
                .header("decuma-mandant", m)
                .json(&json!({ "payload": { "invoice_id": id } }))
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
            r["number"].as_str().unwrap().to_string()
        })
        .collect();
    nummern.sort();
    let soll: Vec<String> = (1..=16).map(|n| format!("RE-2026-{n:04}")).collect();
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
            "invoice.update_draft",
            json!({ "invoice_id": r["invoice_id"], "customer_id": k, "line_items": [{ "product_id": p, "quantity": "2" }] }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")));
    assert_eq!(e["next_step"], "Stornorechnung oder Korrekturrechnung erstellen");
    // kb storno-und-14c.md: the reason is required and decides the period.
    let (s, _) = i
        .cmd(&t, &m, "invoice.storno", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_eq!(s, 422, "no Storno without a reason");
    let st = i
        .ok(
            &t,
            &m,
            "invoice.storno",
            json!({ "invoice_id": r["invoice_id"], "reason": "entgelt_geaendert", "date": "2026-04-10" }),
        )
        .await;
    assert_eq!(st["totals"]["brutto"], "-119.00");
    let st = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": st["invoice_id"] }))
        .await;
    assert_eq!(st["number"], "RE-2026-0002");
    // Fall a: the reversal decides on the day of the change, not in the original's March.
    let b = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": st["buchung_id"] }))
        .await;
    assert!(
        b["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| !z["meldedatum"].is_null())
            .all(|z| z["meldedatum"] == "2026-04-10"),
        "{b}"
    );
    // The Rechnung and its Storno are both booked: the Vorgang stays gebucht, not back in the Eingang.
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert_eq!(v["state"], "gebucht", "{v}");
    let o = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_eq!(
        (o["number"].as_str(), o["state"].as_str()),
        (Some("RE-2026-0001"), Some("storniert"))
    );
    let ops = i
        .q(&t, &m, "open_item.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    assert_eq!(ops["total"], 0, "{ops}");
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
    let ohne = i.kunde(&t, &m, json!({ "name": "Ohne Adresse", "street": null })).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let e = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": ohne, "leistungsdatum": "2026-03-02", "line_items": [{ "product_id": p }] }),
        )
        .await;
    assert_eq!(e["missing"][0]["feld"], "customer.street");
    let (s, f) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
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
    assert_eq!(r["line_items"][0]["category"], "erloes_eu_unternehmer");
    assert_eq!(r["totals"]["brutto"], "100.00");
    assert_eq!(r["notices"][0]["text"], "Steuerschuldnerschaft des Leistungsempfängers");
    let dritt = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Example Inc.", "land": "US", "sitz": "drittland", "business_status_proof": { "kind": "other", "date": "2026-01-10" } }),
        )
        .await;
    let r = i.rechnung(&t, &m, &dritt, &p, "1").await;
    assert_eq!(r["line_items"][0]["category"], "erloes_drittland_unternehmer");
    let privat_eu = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Jean Exemple", "land": "FR", "sitz": "eu", "customer_kind": "verbraucher" }),
        )
        .await;
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": privat_eu, "line_items": [{ "product_id": p }] }),
        )
        .await;
    assert_eq!(s, 422, "a consumer abroad needs the Kategorie chosen");

    // #209, kb leistungsort-dienstleistungen-ausland.md (ustva-ort-001): consulting for a private
    // person in Switzerland is not taxable at home (§ 3a Abs. 4 UStG), in Austria 19 percent
    // (§ 3a Abs. 1 UStG); without the kind of service it asks.
    let beratung = json!([{ "name": "Beratung", "unit": "Stunde", "net_price": "100.00", "steuersatz": "19", "service_kind": "catalog" }]);
    let ch = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Hans Muster", "land": "CH", "sitz": "drittland", "customer_kind": "verbraucher" }),
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": ch, "leistungsdatum": "2026-03-02", "line_items": beratung }),
        )
        .await;
    assert_eq!(
        r["line_items"][0]["category"], "erloes_drittland_nicht_steuerbar",
        "{r}"
    );
    assert_eq!(r["line_items"][0]["steuerschluessel"], "NSTB_AUSLAND");
    assert_eq!(r["totals"]["steuer"], json!([]));
    let at = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Maria Muster", "land": "AT", "sitz": "eu", "customer_kind": "verbraucher" }),
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": at, "leistungsdatum": "2026-03-02", "line_items": beratung }),
        )
        .await;
    assert_eq!(r["line_items"][0]["steuerschluessel"], "UST_19", "{r}");
    let (s, f) = i
        .cmd(&t, &m, "invoice.create_draft", json!({ "customer_id": ch, "line_items": [{ "name": "Beratung", "unit": "Stunde", "net_price": "100.00", "steuersatz": "19" }] }))
        .await;
    assert_eq!(s, 422);
    assert!(f["next_step"].as_str().unwrap().contains("Art der Leistung"), "{f}");
    // dom-open20 (ustva-ort-011): a business outside the EU counts as one only with its proof
    // stored; until then a service outside the catalog is taxed at home and the draft says why.
    let foto = json!([{ "name": "Fotoproduktion", "unit": "Stück", "net_price": "500.00", "steuersatz": "19", "service_kind": "other" }]);
    let ca = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Muster Inc.", "land": "CA", "sitz": "drittland", "customer_kind": "unternehmer" }),
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": ca, "leistungsdatum": "2026-03-02", "line_items": foto }),
        )
        .await;
    assert_eq!(r["line_items"][0]["steuerschluessel"], "UST_19", "{r}");
    assert!(codes(&r).contains(&"business_status_proof_missing".to_string()), "{r}");
    i.ok(
        &t,
        &m,
        "business_partner.update",
        json!({ "business_partner_id": ca, "business_status_proof": { "kind": "authority_certificate", "date": "2026-02-20" } }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": ca, "leistungsdatum": "2026-03-02", "line_items": foto }),
        )
        .await;
    assert_eq!(r["line_items"][0]["category"], "erloes_drittland_unternehmer", "{r}");

    let (t, m) = i.mandant("ku@example.com", true).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "2").await;
    assert_eq!(r["totals"]["steuer"], json!([]));
    assert_eq!(r["totals"]["brutto"], "200.00");
    assert_eq!(r["notices"][0]["text"], "Steuerfrei nach § 19 UStG (Kleinunternehmer)");
    let (s, f) = i
        .cmd(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": k, "line_items": [{ "name": "X", "unit": "Stück", "net_price": "1.00", "category": "erloes_inland_19", "steuersatz": "19" }] }),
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
/// § 14 Abs. 2 Satz 2 UStG (#210, re-frist-001, -002, -007): a Rechnung to a business dated after
/// six months from the service warns, never refuses; to a private person without Grundstück none.
#[tokio::test(flavor = "multi_thread")]
async fn slow_late_invoice_warns_after_six_months() {
    let i = start("2027-07-20T09:00:00Z").await;
    let (t, m) = i.mandant("frist@example.com", false).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let warnt = async |kunde: &str| {
        let e = i
            .ok(
                &t,
                &m,
                "invoice.create_draft",
                json!({ "customer_id": kunde, "leistungsdatum": "2027-01-15", "line_items": [{ "product_id": p }] }),
            )
            .await;
        let r = i
            .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
            .await;
        codes(&r).contains(&"invoice_after_six_month_limit".to_string())
    };
    let firma = i.kunde(&t, &m, json!({})).await;
    assert!(warnt(&firma).await, "six months ended on 15.07.2027");
    let privat = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Erika Muster", "customer_kind": "verbraucher" }),
        )
        .await;
    assert!(!warnt(&privat).await);
    i.ende().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn own_numbers_are_unique_and_gaps_warn() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("eigen@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let mut n = 0;
    let mut lade = |nr: &str, quelle: Option<&str>| {
        n += 1;
        let mut p = json!({ "customer_id": k, "number": nr, "invoice_date": "2026-03-02", "leistungsdatum": "2026-03-01",
            "netto": format!("{n}00.00"), "steuersatz": "19" });
        if let Some(q) = quelle {
            p["quelle"] = json!(q);
        }
        p
    };
    let r = i.ok(&t, &m, "invoice.deliver", lade("ALT-0001", None)).await;
    assert_eq!(
        (r["number"].as_str(), r["eigene_nummer"].as_bool()),
        (Some("ALT-0001"), Some(true))
    );
    assert!(codes(&r).is_empty(), "{r}");
    let (s, f) = i.cmd(&t, &m, "invoice.deliver", lade("ALT-0001", None)).await;
    assert_eq!((s, f["code"].as_str()), (409, Some("conflict")), "{f}");
    let r = i.ok(&t, &m, "invoice.deliver", lade("ALT-0004", None)).await;
    assert_eq!(codes(&r), ["gap_in_number_sequence"]);
    assert!(
        r["warnings"][0]["text"]
            .as_str()
            .unwrap()
            .contains("ALT-0002, ALT-0003")
    );
    let (s, _) = i.cmd(&t, &m, "invoice.deliver", lade("ALT-0001", Some("Shop"))).await;
    assert_eq!(s, 409, "another source, the same number");
    let l = i.q(&t, &m, "invoice.list", json!({})).await;
    assert_eq!(l["total"], 2);
    // A repeated idempotency key with another payload.
    let (p1, p2) = (lade("S-1", Some("Shop")), lade("S-2", Some("Shop")));
    let send = |p: Value| {
        i.http
            .post(format!("{}/v1/commands/invoice.deliver", i.url))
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
async fn slow_csv_import_preview_and_result() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("csv@example.com", false).await;
    i.kunde(&t, &m, json!({ "name": "Beispiel AG", "city": "Altstadt" }))
        .await;
    let csv = "Firma;PLZ;Ort;E-Mail;Bemerkung\nBeispiel AG;11111;Neustadt;neu@example.com;x\nMuster KG;12345;Musterstadt;kg@example.com;y\n";
    let inhalt = base64::engine::general_purpose::STANDARD.encode(csv);
    let v = i
        .ok(
            &t,
            &m,
            "business_partner.import",
            json!({ "content": inhalt, "role": "kunde", "preview": true }),
        )
        .await;
    let felder: Vec<&str> = v["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["feld"].as_str().unwrap())
        .collect();
    assert_eq!(
        felder,
        ["name", "postal_code", "city", "email_invoice", "nicht_uebernehmen"]
    );
    // No silent default: a Kunde row without kundenart is an error unless the import states it.
    let ohne = i
        .ok(
            &t,
            &m,
            "business_partner.import",
            json!({ "content": inhalt, "role": "kunde", "preview": true }),
        )
        .await;
    assert_eq!(ohne["rows"][1]["status"], "fehler");
    let v = i
        .ok(
            &t,
            &m,
            "business_partner.import",
            json!({ "content": inhalt, "role": "kunde", "customer_kind": "unternehmer", "preview": true }),
        )
        .await;
    let st: Vec<&str> = v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["status"].as_str().unwrap())
        .collect();
    assert_eq!(st, ["schon_vorhanden", "neu"]);
    assert_eq!(v["result"], "1 neu, 1 schon vorhanden, 0 mit Fehler.");
    assert_eq!(
        i.q(&t, &m, "business_partner.list", json!({})).await["total"],
        1,
        "the preview writes nothing"
    );
    let r = i
        .ok(
            &t,
            &m,
            "business_partner.import",
            json!({ "content": inhalt, "role": "kunde", "customer_kind": "unternehmer", "preview": false }),
        )
        .await;
    assert_eq!((r["neu"].as_u64(), r["result"].clone()), (Some(1), v["result"].clone()));
    assert_eq!(codes(&r), ["customer_already_existing"]);
    let l = i.q(&t, &m, "business_partner.list", json!({ "sorting": "name" })).await;
    assert_eq!(l["rows"][0]["city"], "Altstadt", "the existing record stays unchanged");
    assert_eq!(l["rows"][1]["name"], "Muster KG");
    i.ende().await;
}

/// invoice.send by an API-Schlüssel under the shipped Freigaberichtlinie is needs_human and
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
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["external_communication"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let vorher = i.post_eingang().len();
    let (s, e) = i
        .cmd(&key, &m, "invoice.send", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_eq!((s, e["code"].as_str()), (403, Some("needs_human")));
    let id = r["invoice_id"].as_str().unwrap();
    assert!(
        e["next_step"]
            .as_str()
            .unwrap()
            .contains(&format!("#/einnahmen/rechnungen/{id}")),
        "{e}"
    );
    assert_eq!(i.post_eingang().len(), vorher, "nothing was sent");
    i.ok(&t, &m, "invoice.send", json!({ "invoice_id": id })).await;
    assert_eq!(i.post_eingang().len(), vorher + 1);

    let k2 = i
        .kunde(&t, &m, json!({ "name": "Weg AG", "email_invoice": "weg@example.com" }))
        .await;
    let r2 = i.rechnung(&t, &m, &k2, &p, "1").await;
    i.app
        .exec
        .services
        .get::<decuma_ports::Sammler>()
        .unwrap()
        .abweisen("weg@example.com");
    let s = i
        .ok(&t, &m, "invoice.send", json!({ "invoice_id": r2["invoice_id"] }))
        .await;
    assert_eq!(s["state"], "nicht_zugestellt");
    assert_eq!(s["dispatch"]["state"], "zurueckgewiesen");
    let t = i.uhr("2026-05-01T09:00:00Z", "senden@example.com").await;
    let l = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": r2["invoice_id"] }))
        .await;
    assert_eq!(l["state"], "nicht_zugestellt");
    let l = i.q(&t, &m, "invoice.get", json!({ "invoice_id": id })).await;
    assert_eq!(l["state"], "ueberfaellig", "the delivered one is overdue");
    let ml = i.q(&t, &m, "dunning_notice.list", json!({})).await;
    assert_eq!(ml["total"], 1, "only the delivered one reaches the Mahnwesen");
    i.ende().await;
}

/// A series: with the clock moved over three intervals exactly three Entwürfe exist; a paused
/// series creates none; a changed price applies from the next run.
/// The clock visits each Mandant by itself: a busy one keeps only its own due work waiting.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_mandant_holds_up_no_other_at_the_clock() {
    use sqlx::Connection as _;
    let i = start("2026-03-01T08:00:00Z").await;
    let mut both = vec![];
    for mail in ["takt-a@example.com", "takt-b@example.com"] {
        let (t, m) = i.mandant(mail, false).await;
        let k = i.kunde(&t, &m, json!({})).await;
        let p = i.produkt(&t, &m, "50.00").await;
        let serie = json!({ "customer_id": k, "line_items": [{ "product_id": p }], "intervall": "monat", "erster_lauf": "2026-03-01" });
        i.ok(&t, &m, "recurring_invoice.create", serie).await;
        both.push((mail, m));
    }
    let mut db = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
    // Whichever comes first: each is the busy one once.
    for (busy, day) in [(0, "2026-03-01T09:00:00Z"), (1, "2026-04-01T09:00:00Z")] {
        i.uhr(day, both[busy].0).await;
        let mut other = sqlx::PgConnection::connect_with(&i.db.app).await.unwrap();
        sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
            .bind(format!("mandant:{}", both[busy].1))
            .execute(&mut other)
            .await
            .unwrap();
        let app = i.app.clone();
        let clock = tokio::spawn(async move { decuma_server::takt(&app).await });
        let from = std::time::Instant::now();
        loop {
            let n: i64 = sqlx::query_scalar(
                "select count(*) from command_log where command = 'recurring_invoice.execute' and mandant_id = $1",
            )
            .bind(both[1 - busy].1.parse::<decuma_core::Uuid>().unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
            if n as usize > busy {
                break;
            }
            assert!(from.elapsed().as_secs() < 4, "the other one waits (busy: {busy})");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        other.close().await.unwrap();
        clock.await.unwrap();
    }
    i.ende().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_series_runs_by_the_clock() {
    let i = start("2026-03-01T08:00:00Z").await;
    let (t, m) = i.mandant("serie@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "50.00").await;
    let s = i
        .ok(
            &t,
            &m,
            "recurring_invoice.create",
            json!({ "customer_id": k, "line_items": [{ "product_id": p }], "intervall": "monat", "erster_lauf": "2026-03-01" }),
        )
        .await;
    assert_eq!(s["naechste_termine"], json!(["2026-03-01", "2026-04-01", "2026-05-01"]));
    assert_eq!(s["naechster_lauf"]["brutto"], "59.50");
    decuma_server::takt(&i.app).await;
    i.ok(
        &t,
        &m,
        "product.update",
        json!({ "product_id": p, "net_price": "60.00" }),
    )
    .await;
    let t = i.uhr("2026-05-01T09:00:00Z", "serie@example.com").await;
    decuma_server::takt(&i.app).await;
    let l = i
        .q(&t, &m, "invoice.list", json!({ "filter": { "state": ["entwurf"] } }))
        .await;
    assert_eq!(l["total"], 3, "{l}");
    let mut betraege: Vec<&str> = l["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["netto"].as_str().unwrap())
        .collect();
    betraege.sort();
    assert_eq!(betraege, ["50.00", "60.00", "60.00"]);
    i.ok(
        &t,
        &m,
        "recurring_invoice.pause",
        json!({ "recurring_invoice_id": s["recurring_invoice_id"] }),
    )
    .await;
    let t = i.uhr("2026-07-01T09:00:00Z", "serie@example.com").await;
    decuma_server::takt(&i.app).await;
    let l = i
        .q(&t, &m, "invoice.list", json!({ "filter": { "state": ["entwurf"] } }))
        .await;
    assert_eq!(l["total"], 3, "a paused series creates none");
    let log: i64 = sqlx::query_scalar(
        "select count(*) from command_log where command = 'recurring_invoice.execute' and actor->>'name' like 'serie:%'",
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
        "dunning.configure",
        json!({ "stufen": [
            { "tage": 7, "subject": "Erinnerung {nummer}", "text": "Offen: {offen} EUR." },
            { "tage": 21, "subject": "Mahnung {nummer}", "text": "Bitte {summe} EUR zahlen.", "gebuehr": "5.00" }],
          "verzugszinsen": false, "vor_dem_senden_bestaetigen": true, "automatisch_erstellen": false }),
    )
    .await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "10").await;
    let id = r["invoice_id"].as_str().unwrap().to_string();
    i.ok(&t, &m, "invoice.send", json!({ "invoice_id": id })).await;
    let t = i.uhr("2026-03-17T09:00:00Z", "mahnung@example.com").await;
    let (s, e) = i
        .cmd(&t, &m, "dunning_notice.create", json!({ "invoice_id": id }))
        .await;
    assert_eq!(s, 409, "level 1 falls due on 23.03.: {e}");
    let t = i.uhr("2026-03-24T09:00:00Z", "mahnung@example.com").await;
    let m1 = i.ok(&t, &m, "dunning_notice.create", json!({ "invoice_id": id })).await;
    assert_eq!(codes(&m1), ["bank_details_old"]);
    assert_eq!((m1["level"].as_i64(), m1["offen"].as_str()), (Some(1), Some("1190.00")));
    let (s, e) = i
        .cmd(&t, &m, "dunning_notice.send", json!({ "mahnung_id": m1["mahnung_id"] }))
        .await;
    assert_eq!(s, 409, "old bank data asks once more: {e}");
    let m1 = i
        .ok(
            &t,
            &m,
            "dunning_notice.send",
            json!({ "mahnung_id": m1["mahnung_id"], "bankdaten_alt_bestaetigt": true }),
        )
        .await;
    assert_eq!(m1["state"], "gesendet");
    i.ok(
        &t,
        &m,
        "cash_box.create",
        json!({ "name": "Kasse", "anfangsbestand": "500.00", "opened_on": "2026-01-01" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": r["open_item_id"], "amount": "190.00" }], "date": "2026-03-24", "weg": "bar" }),
    )
    .await;
    let (s, e) = i.cmd(&t, &m, "dunning_case.suspend", json!({ "invoice_id": id })).await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")));
    // An unlinked credit with the remainder holds the next level.
    let konto = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Konto", "iban": format!("DE{}{:018}", "00", 1), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    i.ok(
        &t,
        &m,
        "bank_transaction.deliver",
        json!({ "bank_account_id": konto, "opening_balance": { "amount": "0.00", "date": "2026-04-01" },
            "closing_balance": { "amount": "1000.00", "date": "2026-04-01" },
            "umsaetze": [{ "posting_date": "2026-04-01", "amount": "1000.00", "name": "Jemand", "remittance_info": "Zahlung" }] }),
    )
    .await;
    let t = i.uhr("2026-04-07T09:00:00Z", "mahnung@example.com").await;
    let (s, e) = i
        .cmd(&t, &m, "dunning_notice.create", json!({ "invoice_id": id }))
        .await;
    assert_eq!(
        (s, e["next_step"].as_str()),
        (409, Some("Rückfrage zur Zahlung beantworten"))
    );
    let f = i.q(&t, &m, "dunning_case.get", json!({ "invoice_id": id })).await;
    let d = |v: &Value| v.as_str().map_or(decuma_core::Betrag::ZERO, |s| s.parse().unwrap());
    assert_eq!(
        d(&f["total_claim"]),
        d(&f["offen"]) + d(&f["gebuehren"]) + d(&f["zinsen"]["amount"]),
        "{f}"
    );
    let rf = f["question"]["question_id"].clone();
    assert!(rf.is_string(), "the Rückfrage stays: {f}");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": rf, "answer": "gehoert_nicht_dazu" }),
    )
    .await;
    let m2 = i.ok(&t, &m, "dunning_notice.create", json!({ "invoice_id": id })).await;
    assert_eq!((m2["level"].as_i64(), m2["offen"].as_str()), (Some(2), Some("1000.00")));
    assert_eq!(m2["total"], "1005.00");
    assert!(codes(&m2).is_empty(), "the bank data is newer than the due date: {m2}");
    let m2 = i
        .ok(&t, &m, "dunning_notice.send", json!({ "mahnung_id": m2["mahnung_id"] }))
        .await;
    assert_eq!(m2["state"], "gesendet");
    let f = i.q(&t, &m, "dunning_case.get", json!({ "invoice_id": id })).await;
    assert_eq!(
        (f["state"].as_str(), f["mahnungen"].as_array().unwrap().len()),
        (Some("alle_stufen_gesendet"), 2)
    );
    // The Stand of the bank data is the oldest last imported day over the open accounts; an
    // account without an import leaves it missing (catalog op-verzug-013; kb mahnung-und-verzug.md,
    // "Vor dem Mahnen: Stand der Bankdaten"). The cash payment of 24.03. never counted (op-verzug-012).
    let stand = |f: &Value| (f["bankdaten"]["stand"].clone(), f["bankdaten"]["alt"].clone());
    assert_eq!(stand(&f), (json!("2026-04-01"), json!(false)));
    let zweit = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Zweitkonto", "iban": format!("DE{}{:018}", "00", 2), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    let f = i.q(&t, &m, "dunning_case.get", json!({ "invoice_id": id })).await;
    assert_eq!(stand(&f), (Value::Null, json!(true)), "an account without an import");
    i.ok(
        &t,
        &m,
        "bank_transaction.deliver",
        json!({ "bank_account_id": zweit, "opening_balance": { "amount": "0.00", "date": "2026-03-10" },
            "closing_balance": { "amount": "5.00", "date": "2026-03-10" },
            "umsaetze": [{ "posting_date": "2026-03-10", "amount": "5.00", "name": "Jemand", "remittance_info": "Zins" }] }),
    )
    .await;
    let f = i.q(&t, &m, "dunning_case.get", json!({ "invoice_id": id })).await;
    assert_eq!(
        stand(&f),
        (json!("2026-03-10"), json!(true)),
        "the oldest account counts"
    );
    i.ende().await;
}

/// An Angebot set to angenommen and turned into a Rechnung: the Entwurf names it.
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_accepted_angebot_becomes_a_rechnung() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("angebot@example.com", false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let a = i
        .ok(
            &t,
            &m,
            "quote.create",
            json!({ "customer_id": k, "number": "AN-1", "date": "2026-03-01", "netto": "1000.00", "steuersatz": "19" }),
        )
        .await;
    assert_eq!(
        (a["state"].as_str(), a["brutto"].as_str()),
        (Some("offen"), Some("1190.00"))
    );
    let (s, _) = i
        .cmd(&t, &m, "quote.convert_to_invoice", json!({ "quote_id": a["quote_id"] }))
        .await;
    assert_eq!(s, 409, "only an accepted Angebot");
    i.ok(
        &t,
        &m,
        "quote.set_status",
        json!({ "quote_id": a["quote_id"], "state": "angenommen" }),
    )
    .await;
    let r = i
        .ok(&t, &m, "quote.convert_to_invoice", json!({ "quote_id": a["quote_id"] }))
        .await;
    assert_eq!(
        (r["quote_id"].clone(), r["state"].as_str()),
        (a["quote_id"].clone(), Some("entwurf"))
    );
    assert_eq!(r["totals"]["brutto"], "1190.00");
    i.ende().await;
}

/// The seed of the Muster GmbH replays with the Einnahmen; the export of the Mandant contains the
/// new tables (the isolation suite runs on the seed in foundation.rs).
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_seed_has_einnahmen_and_the_export_their_tables() {
    let i = seeded("2026-11-24T09:00:00Z", Some("muster-gmbh")).await;
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "erika.muster@example.com", "password": "muster-passwort-2026" }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    let ml = i.post("/v1/queries/mandant.list", Some(&t), None, json!({})).await.1;
    let m = ml["rows"][0]["mandant_id"].as_str().unwrap().to_string();
    let l = i.q(&t, &m, "invoice.list", json!({})).await;
    let mut zustaende: Vec<&str> = l["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["state"].as_str().unwrap())
        .collect();
    zustaende.sort();
    zustaende.dedup();
    for z in [
        "entwurf",
        "ausgestellt",
        "ueberfaellig",
        "bezahlt",
        "written_off",
        "storniert",
    ] {
        assert!(zustaende.contains(&z), "{z} in {zustaende:?}");
    }
    // Default order: the Entwürfe first, then the newest Rechnung.
    let zeilen = l["rows"].as_array().unwrap();
    let ersten = zeilen.iter().take_while(|z| z["state"] == "entwurf").count();
    assert!(
        ersten > 0 && zeilen[ersten..].iter().all(|z| z["state"] != "entwurf"),
        "{l}"
    );
    let tage: Vec<&str> = zeilen[ersten..]
        .iter()
        .map(|z| z["invoice_date"].as_str().unwrap_or(""))
        .collect();
    assert!(tage.windows(2).all(|w| w[0] >= w[1]), "{tage:?}");
    let mahn = i.q(&t, &m, "dunning_notice.list", json!({ "sorting": "due_on" })).await;
    let mut stufen: Vec<&str> = mahn["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["level"].as_str().unwrap())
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
    let k = i.kunde(&t, &m, json!({ "number": "KD-1" })).await;
    let p = i.produkt(&t, &m, "1000.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "1").await;
    assert_eq!(
        (r["format"].as_str(), r["files"][0]["kind"].as_str()),
        (Some("zugferd"), Some("zugferd"))
    );
    let pdf = i.datei(&t, &m, r["files"][0]["hash"].as_str().unwrap()).await;
    assert!(pdf.windows(12).any(|w| w == b"factur-x.xml"), "the XML is embedded");
    // UI check: the Entwurf of a Storno of a ZUGFeRD Rechnung names the original
    // (BG-3) from it, so nothing is missing and it can be issued (kb e-rechnung 4.4).
    let st = i
        .ok(
            &t,
            &m,
            "invoice.storno",
            json!({ "invoice_id": r["invoice_id"], "reason": "entgelt_geaendert", "date": "2026-04-01" }),
        )
        .await;
    assert_eq!(st["format"], "zugferd", "{st}");
    assert!(
        !st["missing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["feld"] == "e_rechnung"),
        "the Storno takes its reference from the original: {st}"
    );
    i.ok(
        &t,
        &m,
        "invoice.delete_draft",
        json!({ "invoice_id": st["invoice_id"] }),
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
            "invoice.create_draft",
            json!({ "customer_id": amt, "leistungsdatum": "2026-03-20", "line_items": [{ "product_id": p }] }),
        )
        .await;
    assert_eq!(e["format"], "xrechnung");
    // api-run M12: the missing e-invoice data names the payload field and the Command that takes it.
    assert!(
        e["missing"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["feld"] == "sender.phone" && f["next_command"] == "invoice_details.set"),
        "{e}"
    );
    // api-run H4: the sender is merged field by field; a second partial call keeps the rest.
    // Security review of api-fix: the e-mail (Reply-To) is the sender's identity, administration.
    let (s, f) = i
        .cmd(
            &t,
            &m,
            "invoice_details.set",
            json!({ "sender": { "email": "rechnung@example.com" } }),
        )
        .await;
    assert_eq!(
        (s, f["next_command"].as_str()),
        (422, Some("invoice_details.set_sender_identity")),
        "{f}"
    );
    i.ok(
        &t,
        &m,
        "invoice_details.set",
        json!({ "sender": { "street": "Musterstraße 1", "postal_code": "12345", "city": "Musterstadt" } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "invoice_details.set_sender_identity",
        json!({ "email": "rechnung@example.com" }),
    )
    .await;
    let (s, f) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let text = f["detail"].as_str().unwrap_or_default();
    assert!(
        s == 422 && text.contains("sender.phone") && !text.contains("sender.email"),
        "{f}"
    );
    assert_eq!(f["next_command"], "invoice_details.set", "{f}");
    // Security review of api-fix: the payee IBAN is administration, its own Command.
    let (s, f) = i
        .cmd(
            &t,
            &m,
            "invoice_details.set",
            json!({ "sender": { "phone": "+49 30 0000000", "iban": "DE00000000000000000000" } }), // leakguard: allow
        )
        .await;
    assert_eq!(
        (s, f["next_command"].as_str()),
        (422, Some("invoice_details.set_sender_identity")),
        "{f}"
    );
    i.ok(
        &t,
        &m,
        "invoice_details.set",
        json!({ "sender": { "phone": "+49 30 0000000" } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "invoice_details.set_sender_identity",
        json!({ "iban": "DE00000000000000000000" }), // leakguard: allow
    )
    .await;
    let x = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let xml = x["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "xrechnung")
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
            "invoice.create_draft",
            json!({ "customer_id": k, "teilleistungen": true, "supply_period": { "von": "2026-01-01", "bis": "2026-03-31" },
                "line_items": [{ "product_id": p, "quantity": "3", "unit": "Monat" }] }),
        )
        .await;
    let tl = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let b = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": tl["buchung_id"] }))
        .await;
    let mut tage: Vec<&str> = b["rows"]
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
            "invoice.correct",
            json!({ "invoice_id": r["invoice_id"], "reason": "angaben_falsch" }),
        )
        .await;
    assert_eq!(be["kind"], "berichtigung");
    let be = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": be["invoice_id"] }))
        .await;
    assert!(be["buchung_id"].is_null(), "{be}");
    let o = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_ne!(o["state"], "storniert");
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
            "ust_idnr.check",
            json!({ "ust_idnr": FR, "business_partner_id": eu }),
        )
        .await;
    assert_eq!(
        (g["result"].as_str(), g["kind"].as_str()),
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
async fn slow_tax_shown_too_high_or_without_right() {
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
            "invoice.correct",
            json!({ "invoice_id": r1["invoice_id"], "reason": "steuer_zu_hoch" }),
        )
        .await;
    assert_eq!(s, 422, "the Folgefragen are required: {e}");
    let ko = i
        .ok(
            &t,
            &m,
            "invoice.correct",
            json!({ "invoice_id": r1["invoice_id"], "reason": "steuer_zu_hoch",
            "empfaenger_unternehmer": true, "date": "2026-04-02" }),
        )
        .await;
    i.ok(&t, &m, "invoice.update_draft", json!({ "invoice_id": ko["invoice_id"], "customer_id": k, "leistungsdatum": "2026-03-02",
        "line_items": [{ "name": "Beratung", "quantity": "1", "unit": "Stunde", "net_price": "1000.00", "category": "erloes_inland_7", "steuersatz": "7" }] }))
        .await;
    i.ok(&t, &m, "invoice.issue", json!({ "invoice_id": ko["invoice_id"] }))
        .await;
    // The Rechnung and its Korrekturrechnung are both booked: the Vorgang stays gebucht (ui26 fix).
    let b = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r1["buchung_id"] }))
        .await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert_eq!(v["state"], "gebucht", "{v}");
    let maerz = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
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
    let april = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    let w = werte(&april);
    assert_eq!(
        (&w["86"], &w["z14.steuer"], &w["69"], &w["83"]),
        (&json!("-112"), &json!("-7.85"), &json!("-112.15"), &json!("-120.00")),
        "{april}"
    );
    assert!(
        april["checks"].as_array().unwrap().iter().all(|p| p["ok"] == true),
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
            "invoice.record_consent_14c",
            json!({ "invoice_id": r2["invoice_id"],
            "mitgeteilt_am": "2026-03-20", "period_day": "2026-05-01", "amount": "190.00" }),
        )
        .await;
    assert_eq!(s, 409, "only after the Storno");
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "invoice.storno",
            json!({ "invoice_id": r2["invoice_id"], "reason": "unberechtigter_steuerausweis" }),
        )
        .await;
    assert_eq!(s, 422, "the expense Konto is asked: {e}");
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "invoice.storno",
            json!({ "invoice_id": r2["invoice_id"], "reason": "unberechtigter_steuerausweis", "aufwandskonto": "4400" }),
        )
        .await;
    assert_eq!(s, 422, "never a revenue Konto");
    let st = i
        .ok(
            &t,
            &m,
            "invoice.storno",
            json!({ "invoice_id": r2["invoice_id"], "reason": "unberechtigter_steuerausweis", "aufwandskonto": "7650" }),
        )
        .await;
    i.ok(&t, &m, "invoice.issue", json!({ "invoice_id": st["invoice_id"] }))
        .await;
    let w = werte(&i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await);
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
            "invoice.record_consent_14c",
            json!({ "invoice_id": r2["invoice_id"],
            "mitgeteilt_am": "2026-03-20", "period_day": "2026-05-01", "amount": "190.01" }),
        )
        .await;
    assert_eq!(s, 422, "never more than the tax shown");
    i.ok(
        &t,
        &m,
        "invoice.record_consent_14c",
        json!({ "invoice_id": r2["invoice_id"],
        "mitgeteilt_am": "2026-03-20", "period_day": "2026-05-01", "amount": "190.00" }),
    )
    .await;
    let w = werte(&i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-05" })).await);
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
async fn slow_pdf_for_2027_needs_the_recorded_turnover() {
    let i = start("2027-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("pdf2027@example.com", false).await;
    let k = i.kunde(&t, &m, json!({ "e_invoice": "pdf" })).await;
    let e = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": k, "leistungsdatum": "2027-03-01",
                "line_items": [{ "name": "Beratung", "quantity": "4", "unit": "Stunde", "net_price": "100.00", "steuersatz": "19" }] }),
        )
        .await;
    let (s, f) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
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
        "master_data.set_from",
        json!({ "valid_from": "2027-01-01", "gesamtumsatz_vorjahr": "500000.00" }),
    )
    .await;
    let r = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(r["format"], "pdf", "{r}");
    i.ende().await;
}

/// Security review of api-fix: the Mahnwesen is administration (it sets what is mailed to
/// customers), and the automatic sending goes through the Freigaberichtlinie as a Regel: the
/// shipped policy asks, so the draft waits unsent.
#[tokio::test(flavor = "multi_thread")]
async fn automatic_dunning_is_administration_and_asks_before_sending() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("mahnung-auto@example.com", false).await;
    let einstellung = json!({ "stufen": [{ "tage": 7, "subject": "Erinnerung {nummer}", "text": "Offen: {offen} EUR." }],
        "verzugszinsen": false, "vor_dem_senden_bestaetigen": false, "automatisch_erstellen": true });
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
    let (s, r) = i.cmd(&key, &m, "dunning.configure", einstellung.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    i.ok(&t, &m, "dunning.configure", einstellung).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    let r = i.rechnung(&t, &m, &k, &p, "1").await;
    i.ok(&t, &m, "invoice.send", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    let t = i.uhr("2026-05-04T09:00:00Z", "mahnung-auto@example.com").await;
    let z = decuma_server::takt(&i.app).await;
    assert_eq!(z["mahnungen"], 1, "{z}");
    let _ = t;
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let zustaende: Vec<String> = sqlx::query_scalar("select zustand from mahnung")
        .fetch_all(&mut db)
        .await
        .unwrap();
    assert_eq!(zustaende, ["entwurf"], "created, not sent: the policy asks");
    let gefragt: i64 = sqlx::query_scalar(
        "select count(*) from command_attempt where command = 'dunning_notice.send' and code = 'needs_human'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(gefragt, 1);
    i.ende().await;
}

/// The stop action of the Mahnwesen: automatic drafts off, the levels stay.
#[tokio::test]
async fn slow_mahnwesen_ausschalten_stops_the_automatic_drafts_and_keeps_the_levels() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i.mandant("mahnung-aus@example.com", false).await;
    i.ok(
        &t,
        &m,
        "dunning.configure",
        json!({ "stufen": [{ "tage": 7, "subject": "Erinnerung {nummer}", "text": "Offen: {offen} EUR." }],
          "verzugszinsen": false, "vor_dem_senden_bestaetigen": true, "automatisch_erstellen": true }),
    )
    .await;
    let r = i.ok(&t, &m, "dunning.disable", json!({})).await;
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

/// R8: an Entwurf has no number; an issued Rechnung counts in the Voranmeldung under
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
            "invoice.create_draft",
            json!({ "customer_id": k, "leistungsdatum": "2026-03-02", "line_items": [{ "product_id": p, "quantity": "1" }] }),
        )
        .await;
    assert!(e["number"].is_null(), "an Entwurf has no number: {e}");
    let r = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(r["number"], "RE-2026-0001");
    let w = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await["stand"]["werte"].clone();
    assert_eq!(
        w["81"],
        json!("100"),
        "issued, not sent: in the Voranmeldung under Soll"
    );
    // Unsent and long past the due date: not overdue, no Mahnung.
    let t = i.uhr("2026-06-01T09:00:00Z", "r8@example.com").await;
    let l = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_eq!(l["state"], "ausgestellt");
    assert_eq!(i.q(&t, &m, "dunning_notice.list", json!({})).await["total"], 0);
    for _ in 0..2 {
        let s = i
            .ok(&t, &m, "invoice.send", json!({ "invoice_id": r["invoice_id"] }))
            .await;
        assert_eq!(s["number"].as_str().unwrap_or("RE-2026-0001"), "RE-2026-0001");
    }
    let l = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_eq!(l["number"], "RE-2026-0001", "sending twice gives no second number");
    let n = i.q(&t, &m, "invoice.list", json!({})).await;
    assert_eq!(n["total"], 1);
    i.ende().await;
}

/// One step pauses everything that fires by itself, each marked with the reason; what a
/// person paused before stays paused; one Event for the one notice; a second call changes nothing.
/// One resume switches on exactly what the reason paused; what fell due meanwhile is listed and
/// not caught up; the next due run after the resume runs once.
#[tokio::test(flavor = "multi_thread")]
async fn slow_automatik_pausieren_and_fortsetzen_by_reason() {
    let i = start("2026-03-02T09:00:00Z").await;
    let email = "automatik@example.com";
    let (t, m) = i.mandant(email, false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let p = i.produkt(&t, &m, "100.00").await;
    // An overdue Rechnung: level 1 of the automatic Mahnwesen falls due on 23.03.
    i.ok(
        &t,
        &m,
        "dunning.configure",
        json!({ "stufen": [{ "tage": 7, "subject": "Erinnerung {nummer}", "text": "Offen: {offen} EUR." }],
          "verzugszinsen": false, "vor_dem_senden_bestaetigen": true, "automatisch_erstellen": true }),
    )
    .await;
    let r = i.rechnung(&t, &m, &k, &p, "1").await;
    i.ok(&t, &m, "invoice.send", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    // Two Regeln, one of them paused by hand; two series, one of them paused by hand; a Fixkosten series.
    let regel = |name: &str| {
        json!({ "rule": { "name": name, "kind": "kontierungsregel", "trigger": "case.ready",
            "action": { "command": "buchung.record", "payload": { "beleg_id": "{{beleg_id}}", "belegdaten": { "belegdatum": "2026-04-01" } } } } })
    };
    let a = i.ok(&t, &m, "rule.create", regel("Aktiv")).await["rule_id"].clone();
    let b = i.ok(&t, &m, "rule.create", regel("Von Hand")).await["rule_id"].clone();
    for x in [&a, &b] {
        i.ok(&t, &m, "rule.activate", json!({ "rule_id": x })).await;
    }
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": b })).await;
    let neue_serie = json!({ "customer_id": k, "line_items": [{ "product_id": p }], "intervall": "monat", "erster_lauf": "2026-04-01" });
    let s1 = i.ok(&t, &m, "recurring_invoice.create", neue_serie.clone()).await["recurring_invoice_id"].clone();
    let s2 = i.ok(&t, &m, "recurring_invoice.create", neue_serie).await["recurring_invoice_id"].clone();
    i.ok(&t, &m, "recurring_invoice.pause", json!({ "recurring_invoice_id": s2 }))
        .await;
    let l = i
        .ok(
            &t,
            &m,
            "business_partner.create",
            json!({ "roles": ["lieferant"], "name": "Muster Leasing GmbH", "street": "Leasingweg 1", "postal_code": "12345", "city": "Musterstadt" }),
        )
        .await;
    let vertrag = i.beleg(&t, &m, "Leasingvertrag V-0001").await;
    let f = i
        .ok(
            &t,
            &m,
            "recurring_expense.create",
            json!({ "supplier_id": l["business_partner_id"], "category": "miete_mit_ust", "brutto": "1190.00", "netto": "1000.00",
                "steuer": "190.00", "steuersatz": "19",
                "angaben": { "issuer_postal_address": "Leasingweg 1, 12345 Musterstadt", "issuer_steuernummer": "Muster-Steuernummer-L",
                    "empfaenger": "Muster GmbH", "recipient_postal_address": "Musterstraße 1, 12345 Musterstadt",
                    "rechnungsnummer": "V-0001", "leistung": "Leasing eines Kopiergeräts" },
                "zeitraum_je_rate": false, "intervall": "monat", "erster_termin": "2026-04-01",
                "vertrag_beleg_id": vertrag["beleg_id"], "vertragsdatum": "2026-02-10" }),
        )
        .await["recurring_expense_id"]
        .clone();

    // The pause: the four kinds, each marked; nothing of the person's is touched.
    let p1 = i.ok(&t, &m, "automation.pause", json!({ "reason": "downgrade" })).await;
    let mut arten: Vec<&str> = p1["posten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["kind"].as_str().unwrap())
        .collect();
    arten.sort();
    assert_eq!(arten, ["fixkosten", "mahnwesen", "regel", "serie"], "{p1}");
    let (ra, rb) = (
        i.q(&t, &m, "rule.get", json!({ "rule_id": a })).await,
        i.q(&t, &m, "rule.get", json!({ "rule_id": b })).await,
    );
    assert_eq!(
        (ra["active"].as_bool(), ra["paused_by"].as_str()),
        (Some(false), Some("downgrade")),
        "{ra}"
    );
    assert_eq!(
        (rb["paused_reason"].as_str(), rb["paused_by"].as_str()),
        (Some("von_hand"), None),
        "{rb}"
    );
    let (x1, x2) = (
        i.q(&t, &m, "recurring_invoice.get", json!({ "recurring_invoice_id": s1 }))
            .await,
        i.q(&t, &m, "recurring_invoice.get", json!({ "recurring_invoice_id": s2 }))
            .await,
    );
    assert_eq!(
        (x1["state"].as_str(), x1["paused_by"].as_str()),
        (Some("pausiert"), Some("downgrade"))
    );
    assert_eq!(
        (x2["state"].as_str(), x2["paused_by"].as_str()),
        (Some("pausiert"), None)
    );
    let fx = i
        .q(&t, &m, "recurring_expense.get", json!({ "recurring_expense_id": f }))
        .await;
    assert_eq!(
        (fx["state"].as_str(), fx["paused_by"].as_str()),
        (Some("pausiert"), Some("downgrade"))
    );
    let mw = i.q(&t, &m, "dunning.settings", json!({})).await;
    assert_eq!(
        (mw["automatisch_erstellen"].as_bool(), mw["paused_by"].as_str()),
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
    assert_eq!(events("automation.paused").await, 1, "one Event, one notice");
    let p2 = i.ok(&t, &m, "automation.pause", json!({ "reason": "downgrade" })).await;
    assert_eq!(p2["posten"], json!([]), "nothing left to pause");
    assert_eq!(events("automation.paused").await, 1, "no second notice");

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
    let liste = i.q(&t, &m, "automation.list", json!({ "reason": "downgrade" })).await;
    let tage = |art: &str| -> Vec<String> {
        liste
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["kind"] == art)
            .flat_map(|x| {
                x["ausgelassen"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|a| a["date"].as_str().unwrap().to_string())
            })
            .collect()
    };
    assert_eq!(tage("serie"), ["2026-04-01", "2026-05-01", "2026-06-01"]);
    assert_eq!(tage("fixkosten"), ["2026-04-01", "2026-05-01", "2026-06-01"]);
    assert_eq!(tage("mahnwesen"), ["2026-03-23"]);

    // The resume: exactly what the reason paused, nothing caught up.
    let r = i
        .ok(&t, &m, "automation.resume", json!({ "reason": "downgrade" }))
        .await;
    assert_eq!(r["posten"].as_array().unwrap().len(), 4, "{r}");
    let (ra, rb) = (
        i.q(&t, &m, "rule.get", json!({ "rule_id": a })).await,
        i.q(&t, &m, "rule.get", json!({ "rule_id": b })).await,
    );
    assert_eq!(
        (ra["active"].as_bool(), ra["paused_by"].as_str()),
        (Some(true), None),
        "{ra}"
    );
    assert_eq!(rb["active"], false, "paused by the person before: stays paused");
    let sl = |id: &Value| i.q(&t, &m, "recurring_invoice.get", json!({ "recurring_invoice_id": id }));
    assert_eq!(sl(&s1).await["state"], "aktiv");
    assert_eq!(
        sl(&s2).await["state"],
        "pausiert",
        "paused by the person before: stays paused"
    );
    assert!(i.q(&t, &m, "dunning.settings", json!({})).await["paused_by"].is_null());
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
    let x = i
        .q(&t, &m, "recurring_invoice.get", json!({ "recurring_invoice_id": s1 }))
        .await;
    assert_eq!(x["laeufe"].as_array().unwrap().len(), 1, "{x}");
    i.ende().await;
}

/// The XRechnung of a Rechnung issued as PDF (catalog re-ausgang-015 to -017; kb
/// accounting/e-rechnung.md, "Nachträglich erzeugte E-Rechnung zu einer ausgestellten sonstigen
/// Rechnung"): without the duty a copy of the same Rechnung from the stored data (number, date, 380,
/// the address as issued); with the duty (2027, not transmitted by 31.12.2026) the copy is refused
/// and "als E-Rechnung berichtigen" makes a 384 XRechnung naming the original, without a Buchung.
#[tokio::test(flavor = "multi_thread")]
async fn slow_xml_copy_of_a_pdf_rechnung_and_the_berichtigung_as_e_invoice() {
    let email = "xmlkopie@example.com";
    let i = start("2026-12-20T09:00:00Z").await;
    let (t, m) = i.mandant(email, false).await;
    let k = i.kunde(&t, &m, json!({ "e_invoice": "pdf", "number": "KD-7" })).await;
    let e = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": k, "leistungsdatum": "2026-12-15",
                "line_items": [{ "name": "Beratung", "quantity": "20", "unit": "Stunde", "net_price": "100.00", "steuersatz": "19" }] }),
        )
        .await;
    let r = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(r["format"], "pdf", "{r}");
    let id = json!({ "invoice_id": r["invoice_id"] });
    let nr = r["number"].as_str().unwrap().to_string();
    i.ok(
        &t,
        &m,
        "invoice_details.set",
        json!({ "sender": { "street": "Beispielallee 9", "postal_code": "12345", "city": "Musterstadt",
            "phone": "+49 30 0000000" } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "invoice_details.set_sender_identity",
        json!({ "iban": format!("DE{}{:018}", "00", 7), "email": "rechnung@example.com" }),
    )
    .await;
    let x = i.q(&t, &m, "invoice.xml_copy", id.clone()).await;
    let xml = x["content"].as_str().unwrap();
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
    let (s, f) = i.cmd(&t, &m, "invoice.amend_as_e_invoice", id.clone()).await;
    assert_eq!(
        (s, f["next_step"].as_str()),
        (409, Some("XML-Kopie herunterladen")),
        "{f}"
    );

    // In 2027 the PDF goes out after the transition of § 27 Abs. 38 Nr. 1 UStG: a Berichtigung.
    let t = i.uhr("2027-01-05T09:00:00Z", email).await;
    let (s, f) = i
        .post("/v1/queries/invoice.xml_copy", Some(&t), Some(&m), id.clone())
        .await;
    assert_eq!(
        (s, f["next_step"].as_str()),
        (409, Some("Als E-Rechnung berichtigen und den Entwurf ausstellen")),
        "{f}"
    );
    let b = i.ok(&t, &m, "invoice.amend_as_e_invoice", id).await;
    assert_eq!(
        (b["kind"].as_str(), b["format"].as_str(), b["korrektur_von"].as_str()),
        (Some("berichtigung"), Some("xrechnung"), r["invoice_id"].as_str()),
        "{b}"
    );
    // The draft names the original by number and date, as its preview shows.
    assert_eq!(
        (b["bezug"]["number"].as_str(), b["bezug"]["invoice_date"].as_str()),
        (Some(nr.as_str()), Some("2026-12-20")),
        "{b}"
    );
    let a = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": b["invoice_id"] }))
        .await;
    assert!(a["buchung_id"].is_null(), "no Buchung: {a}");
    let datei = a["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "xrechnung")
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
    let l = i.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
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

/// An Anzahlung received less a fee the bank kept, in the Einnahmenüberschussrechnung: the Entgelt and the tax in full,
/// the fee once as an expense (kb jahresabschluss/euer-und-anlage-aveuer.md, "Bankentgelt").
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_fee_of_a_received_anzahlung_is_deducted_once() {
    let i = start("2026-03-15T09:00:00Z").await;
    let (t, m) = i
        .mandant_als(
            "anzahlung-entgelt@example.com",
            false,
            json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "haushalt": false,
                    "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
            json!({ "steuernummer": "Muster-Steuernummer" }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    let k = i.kunde(&t, &m, json!({})).await;
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "anzahlung", "customer_id": k, "leistungsdatum": "2026-05-31",
            "line_items": [{ "name": "Beratung", "quantity": "1", "unit": "pauschal", "net_price": "100.00", "category": "erloes_inland_19" }] }))
        .await;
    let a = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let bank = i
        .ok(&t, &m, "bank_account.create", json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 1), "opening_balance": "0.00", "opened_on": "2026-01-01" }))
        .await["bank_account_id"]
        .clone();
    let u = i
        .ok(&t, &m, "bank_transaction.deliver", json!({ "bank_account_id": bank, "opening_balance": { "amount": "0.00", "date": "2026-03-14" },
            "closing_balance": { "amount": "117.50", "date": "2026-03-14" },
            "umsaetze": [{ "posting_date": "2026-03-14", "amount": "117.50", "name": "Beispiel AG", "remittance_info": "Anzahlung" }] }))
        .await["bank_transaction_ids"][0]
        .clone();
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u, "posten": [a["open_item_id"]], "difference": "bankgebuehr" }),
    )
    .await;
    let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    let zeile = |nr: u64| {
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["nr"] == nr)
            .and_then(|z| z["wert"].as_str().map(str::to_string))
            .unwrap_or_default()
    };
    assert_eq!(
        [15, 16, 17, 61].map(zeile),
        ["100.00", "", "19.00", "1.50"].map(String::from),
        "{e}"
    );
    i.ende().await;
}

/// Anzahlungsrechnung and Schlussrechnung under Sollversteuerung (catalog op-anzahlung-001, -003,
/// -004; kb buchfuehrung/skonto-anzahlung-forderungsausfall.md, Beispiel 3; § 13 Abs. 1 Nr. 1
/// Buchst. a Satz 4, § 14 Abs. 5 UStG, Abschnitt 14.8 UStAE): the Anzahlungsrechnung posts nothing
/// and is an Offener Posten of its own (an e-invoice of type 386); each payment books Erhaltene
/// Anzahlungen and the tax of the share received in the month of receipt; the Schlussrechnung (380)
/// shows the whole supply, deducts the Anzahlungen received with their tax (BT-113) and books the
/// rest in the month of the supply; the rest payment changes no Kennzahl.
#[tokio::test(flavor = "multi_thread")]
async fn slow_anzahlungsrechnung_und_schlussrechnung() {
    let i = start("2026-03-15T09:00:00Z").await;
    let mail = "anzahlung@example.com";
    let (t, m) = i.mandant(mail, false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let pos = |netto: &str| json!([{ "name": "Beratungsprojekt Einführung", "quantity": "1", "unit": "pauschal", "net_price": netto, "category": "erloes_inland_19" }]);
    let e = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "kind": "anzahlung", "customer_id": k, "leistungsdatum": "2026-05-31", "line_items": pos("2000.00") }),
        )
        .await;
    let a = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(a["kind"], "anzahlung");
    assert!(a["buchung_id"].is_null(), "no Buchung: {a}");
    assert_eq!(a["offen"], "2380.00", "{a}");
    let pdf = a["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "zugferd")
        .unwrap();
    let pdf = String::from_utf8_lossy(&i.datei(&t, &m, pdf["hash"].as_str().unwrap()).await).to_string();
    assert!(
        pdf.contains("<ram:TypeCode>386</ram:TypeCode>"),
        "type 386 in the embedded XML"
    );
    assert_eq!(kz(&i, &t, &m, "ustva-2026-03", "81").await, "0");
    let op = i
        .q(&t, &m, "open_item.get", json!({ "open_item_id": a["open_item_id"] }))
        .await;
    assert_eq!(
        (op["kind"].as_str(), op["remainder"].as_str()),
        (Some("anzahlung"), Some("2380.00")),
        "{op}"
    );
    // op-anzahlung-004: half paid in March; op-anzahlung-003: the rest in April.
    for (tag, betrag) in [("2026-03-22", "1190.00"), ("2026-04-01", "1190.00")] {
        i.ok(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": a["open_item_id"], "amount": betrag }], "date": tag, "weg": "bank" }),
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
            "invoice.create_draft",
            json!({ "customer_id": k, "leistungsdatum": "2026-05-31", "line_items": pos("100.00") }),
        )
        .await;
    let (st, x) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    assert_eq!(st, 409, "a question, not a warning: {x}");
    i.ok(
        &t,
        &m,
        "invoice.issue",
        json!({ "invoice_id": r["invoice_id"], "unrelated_anzahlungen": true }),
    )
    .await;
    // § 14 Abs. 5 UStG: a Schlussrechnung that leaves out an Anzahlung received is refused
    // (op-anzahlung-005), and so is one whose total is below the Anzahlungen.
    let ohne = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "kind": "schluss", "customer_id": k, "leistungsdatum": "2026-05-31", "line_items": pos("6000.00") }),
        )
        .await;
    let (s, r) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": ohne["invoice_id"] }))
        .await;
    assert_eq!(s, 422, "{r}");
    let klein = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "schluss", "customer_id": k, "leistungsdatum": "2026-05-31", "anzahlungen": [a["invoice_id"]], "line_items": pos("1000.00") }))
        .await;
    let (s, r) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": klein["invoice_id"] }))
        .await;
    assert_eq!(s, 422, "{r}");
    for x in [&ohne, &klein] {
        i.ok(&t, &m, "invoice.delete_draft", json!({ "invoice_id": x["invoice_id"] }))
            .await;
    }
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "schluss", "customer_id": k, "leistungsdatum": "2026-05-31", "anzahlungen": [a["invoice_id"]], "line_items": pos("6000.00") }))
        .await;
    let s = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(s["totals"]["brutto"], "7140.00");
    assert_eq!(s["deductions"][0]["net"], "2000.00", "{s}");
    assert_eq!(s["deductions"][0]["tax"], "380.00", "{s}");
    assert_eq!(s["amount_due"], "4760.00");
    assert_eq!(s["offen"], "4760.00");
    let pdf = s["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "zugferd")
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
        .q(&t, &m, "invoice.get", json!({ "invoice_id": a["invoice_id"] }))
        .await;
    assert_eq!(
        (a["state"].as_str(), a["offen"].as_str()),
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
        "payment.record",
        json!({ "posten": [{ "open_item_id": s["open_item_id"] }], "date": "2026-06-14", "weg": "bank" }),
    )
    .await;
    assert_eq!(kz(&i, &t, &m, "ustva-2026-06", "81").await, "0");
    let s = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": s["invoice_id"] }))
        .await;
    assert_eq!(s["state"], "bezahlt");
    i.ende().await;
}

/// An Anzahlungsrechnung nobody pays (catalog op-anzahlung-002; Abschnitt 14.8 Abs. 2 and 5 UStAE):
/// no tax and nothing deducted; the Schlussrechnung that names it shows the whole supply, and the
/// request is settled by it. Its BG-3 and BT-22 (op-anzahlung-014); a payment received after the supply is no Anzahlung
/// of the Schlussrechnung (op-anzahlung-015).
#[tokio::test(flavor = "multi_thread")]
async fn slow_anzahlungsrechnung_ohne_zahlung() {
    let i = start("2026-03-15T09:00:00Z").await;
    let mail = "unbezahlt@example.com";
    let (t, m) = i.mandant(mail, false).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let pos = |netto: &str| json!([{ "name": "Beratungsprojekt Einführung", "quantity": "1", "unit": "pauschal", "net_price": netto, "category": "erloes_inland_19" }]);
    let e = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "kind": "anzahlung", "customer_id": k, "service_time_not_agreed": true, "line_items": pos("2000.00") }),
        )
        .await;
    let a = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let t = i.uhr("2026-05-31T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "schluss", "customer_id": k, "leistungsdatum": "2026-05-31", "anzahlungen": [a["invoice_id"]], "line_items": pos("6000.00") }))
        .await;
    let s = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(s["offen"], "7140.00", "{s}");
    assert_eq!(kz(&i, &t, &m, "ustva-2026-03", "81").await, "0");
    assert_eq!(kz(&i, &t, &m, "ustva-2026-05", "81").await, "6000");
    // op-anzahlung-014: one BG-3 per Anzahlungsrechnung named, BT-22 says it is settled unpaid.
    let pdf = s["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == "zugferd")
        .unwrap();
    let pdf = String::from_utf8_lossy(&i.datei(&t, &m, pdf["hash"].as_str().unwrap()).await).to_string();
    assert!(pdf.contains("<ram:InvoiceReferencedDocument>"), "BG-3");
    assert!(pdf.contains("wurde vor der Leistung nichts gezahlt"), "BT-22");
    assert!(!pdf.contains("TotalPrepaidAmount"), "no BT-113");
    let a = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": a["invoice_id"] }))
        .await;
    assert_eq!(a["offen"], "0.00", "{a}");
    // op-anzahlung-014 event 2: a later payment quoting the Anzahlungsrechnung pays the Schlussrechnung.
    let konto = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Konto", "iban": format!("DE{}{:018}", "00", 1), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    let t = i.uhr("2026-06-05T09:00:00Z", mail).await;
    let u = i
        .ok(
            &t,
            &m,
            "bank_transaction.deliver",
            json!({ "bank_account_id": konto, "opening_balance": { "amount": "0.00", "date": "2026-06-05" },
                "closing_balance": { "amount": "2380.00", "date": "2026-06-05" },
                "umsaetze": [{ "posting_date": "2026-06-05", "amount": "2380.00", "name": "Beispiel AG", "remittance_info": a["number"] }] }),
        )
        .await["bank_transaction_ids"][0]
        .clone();
    let l = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u }))
        .await;
    let kd = &l["candidates"][0];
    assert_eq!(
        (kd["open_item_id"].as_str(), l["candidates"].as_array().unwrap().len()),
        (s["open_item_id"].as_str(), 1),
        "{l}"
    );
    assert!(
        kd["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["code"] == "anzahlungsrechnung"),
        "{kd}"
    );
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u, "posten": [s["open_item_id"]] }),
    )
    .await;
    let s2 = i
        .q(&t, &m, "invoice.get", json!({ "invoice_id": s["invoice_id"] }))
        .await;
    assert_eq!(s2["offen"], "4760.00", "{s2}");
    assert_eq!(kz(&i, &t, &m, "ustva-2026-06", "81").await, "0");
    // op-anzahlung-015: a payment booked as Anzahlung but received after the supply is no Anzahlung.
    let e = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "kind": "anzahlung", "customer_id": k, "leistungsdatum": "2026-06-30", "line_items": pos("2000.00") }),
        )
        .await;
    let a2 = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let t = i.uhr("2026-07-03T09:00:00Z", mail).await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": a2["open_item_id"] }], "date": "2026-07-03", "weg": "bank" }),
    )
    .await;
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "schluss", "customer_id": k, "leistungsdatum": "2026-06-30", "anzahlungen": [a2["invoice_id"]], "line_items": pos("6000.00") }))
        .await;
    let (st, r) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(st, 422, "{r}");
    i.ende().await;
}

async fn saldo(i: &I, t: &str, m: &str, konto: &str, bis: &str) -> String {
    let b = i
        .q(t, m, "konto.ledger_sheet", json!({ "konto": konto, "bis": bis }))
        .await;
    b["closing_balance"].as_str().unwrap_or("0").to_string()
}

/// An Anzahlung under Istversteuerung (catalog op-anzahlung-009; kb buchfuehrung/anzahlung-und-
/// schlussrechnung-sonderfaelle.md, Abschnitt 1; § 13 Abs. 1 Nr. 1 Buchst. b, § 20 UStG, Abschnitt
/// 13.6 Abs. 1 Satz 2 UStAE): the Anzahlung's tax in the month of receipt; the Schlussrechnung's tax
/// on „Umsatzsteuer nicht fällig“ less the Anzahlung's, nothing reported in May; the rest due with
/// its payment.
#[tokio::test(flavor = "multi_thread")]
async fn slow_anzahlung_bei_istversteuerung() {
    let i = start("2026-03-15T09:00:00Z").await;
    let mail = "anzahlung-ist@example.com";
    let (t, m) = i.mandant(mail, false).await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-02-01", "besteuerungsart": "ist", "voranmeldungszeitraum": "monat", "kleinunternehmer": false }))
        .await;
    let k = i.kunde(&t, &m, json!({})).await;
    let pos = |netto: &str| json!([{ "name": "Beratungsprojekt Einführung", "quantity": "1", "unit": "pauschal", "net_price": netto, "category": "erloes_inland_19" }]);
    let e = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "kind": "anzahlung", "customer_id": k, "leistungsdatum": "2026-05-31", "line_items": pos("2000.00") }),
        )
        .await;
    let a = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": a["open_item_id"] }], "date": "2026-03-22", "weg": "bank" }),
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
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "schluss", "customer_id": k, "leistungsdatum": "2026-05-31", "anzahlungen": [a["invoice_id"]], "line_items": pos("6000.00") }))
        .await;
    let s = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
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
        "payment.record",
        json!({ "posten": [{ "open_item_id": s["open_item_id"] }], "date": "2026-06-14", "weg": "bank" }),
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
async fn slow_anzahlung_als_kleinunternehmer() {
    let i = start("2026-04-01T09:00:00Z").await;
    let mail = "anzahlung-ku@example.com";
    let (t, m) = i.mandant(mail, true).await;
    let k = i.kunde(&t, &m, json!({})).await;
    let pos = |netto: &str| json!([{ "name": "Webdesign Startseite", "quantity": "1", "unit": "pauschal", "net_price": netto, "category": "erloes_kleinunternehmer" }]);
    let e = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "kind": "anzahlung", "customer_id": k, "leistungsdatum": "2026-06-30", "line_items": pos("1000.00") }),
        )
        .await;
    let a = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(a["totals"]["brutto"], "1000.00", "no tax shown: {a}");
    let vorher =
        i.q(&t, &m, "kleinunternehmer.status", json!({ "year": 2026 })).await["gesamtumsatz"]["amount"].clone();
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": a["open_item_id"] }], "date": "2026-04-08", "weg": "bank" }),
    )
    .await;
    let nachher =
        i.q(&t, &m, "kleinunternehmer.status", json!({ "year": 2026 })).await["gesamtumsatz"]["amount"].clone();
    assert_eq!(
        (vorher.as_str(), nachher.as_str()),
        (Some("0"), Some("1000.00")),
        "counts at receipt"
    );
    assert_eq!(saldo(&i, &t, &m, "3250", "2026-04-30").await, "-1000.00");
    let t = i.uhr("2026-06-30T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "schluss", "customer_id": k, "leistungsdatum": "2026-06-30", "anzahlungen": [a["invoice_id"]], "line_items": pos("3000.00") }))
        .await;
    let s = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(
        (s["offen"].as_str(), s["deductions"][0]["tax"].as_str()),
        (Some("2000.00"), Some("0")),
        "{s}"
    );
    let nachher =
        i.q(&t, &m, "kleinunternehmer.status", json!({ "year": 2026 })).await["gesamtumsatz"]["amount"].clone();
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
async fn slow_anzahlung_ohne_inlandssteuer() {
    let i = start("2026-03-01T09:00:00Z").await;
    let mail = "anzahlung-frei@example.com";
    let (t, m) = i.mandant(mail, false).await;
    let ch = i
        .kunde(
            &t,
            &m,
            json!({ "name": "Beispiel SA", "land": "CH", "sitz": "drittland", "postal_code": "8000", "city": "Beispielort" }),
        )
        .await;
    let pos = |netto: &str, kat: &str| json!([{ "name": "Sondermaschine Typ A", "quantity": "1", "unit": "Stück", "net_price": netto, "category": kat }]);
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "anzahlung", "customer_id": ch, "leistungsdatum": "2026-05-20", "line_items": pos("5000.00", "erloes_ausfuhr") }))
        .await;
    let a = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": a["open_item_id"] }], "date": "2026-03-10", "weg": "bank" }),
    )
    .await;
    assert_eq!(
        kz(&i, &t, &m, "ustva-2026-03", "43").await,
        "0",
        "no Kennzahl at receipt"
    );
    let t = i.uhr("2026-05-20T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "schluss", "customer_id": ch, "leistungsdatum": "2026-05-20", "anzahlungen": [a["invoice_id"]], "line_items": pos("20000.00", "erloes_ausfuhr") }))
        .await;
    let s = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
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
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "anzahlung", "customer_id": bau, "leistungsdatum": "2026-08-31", "line_items": pos("10000.00", "erloes_kunde_schuldet_steuer") }))
        .await;
    let (st, r) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(st, 422, "{r}");
    assert!(r.to_string().contains("ganze Entgelt"), "{r}");
    // op-anzahlung-013: the Anzahlung is export, the Schlussrechnung taxable at home.
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "anzahlung", "customer_id": ch, "leistungsdatum": "2026-07-20", "line_items": pos("4000.00", "erloes_ausfuhr") }))
        .await;
    let a = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": a["open_item_id"] }], "date": "2026-05-21", "weg": "bank" }),
    )
    .await;
    let t = i.uhr("2026-07-20T09:00:00Z", mail).await;
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "kind": "schluss", "customer_id": ch, "leistungsdatum": "2026-07-20", "anzahlungen": [a["invoice_id"]], "line_items": pos("10000.00", "erloes_inland_19") }))
        .await;
    let (st, r) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert_eq!(st, 422, "{r}");
    assert!(r.to_string().contains("berichtigt"), "{r}");
    i.ende().await;
}

/// Tax identifiers per holder (#215; kb foundation/steuerliche-identifikationsmerkmale.md, vw-idm-001
/// to -004): the Identifikationsnummer at the Person, checked and never replaced without a reason;
/// Steuernummer and Wirtschafts-Identifikationsnummer at the Betrieb; a Rechnung whose sender has only
/// the Wirtschafts-Identifikationsnummer is refused with the Rückfrage (§ 14 Abs. 4 Satz 1 Nr. 2
/// UStG); the Identifikationsnummer appears in no file of the Rechnung.
#[tokio::test(flavor = "multi_thread")]
async fn slow_steuermerkmale_und_rechnung() {
    let i = start("2026-03-02T09:00:00Z").await;
    let (t, m) = i
        .mandant_als(
            "idm@example.com",
            false,
            json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "haushalt": false,
                    "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
            json!({}),
        )
        .await;
    let g = i.q(&t, &m, "mandant.get", json!({})).await;
    let (person, b) = (g["persons"][0]["id"].clone(), g["betriebe"][0]["id"].clone());
    let idnr = "12345678911"; // leakguard: allow (invented, check digit by the official procedure)
    let widnr = "DE000000000-00001"; // leakguard: allow (synthetic zeros)
    let idnr2 = "98765432198"; // leakguard: allow (invented, valid check digit)
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "person.set_idnr",
            json!({ "person_id": person, "idnr": "0123456789", "valid_from": "2026-01-01" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    // A wrong check digit (vw-idm-007): refused, nothing stored, the right digit never named.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "person.set_idnr",
            json!({ "person_id": person, "idnr": format!("{}2", &idnr[..10]), "valid_from": "2026-01-01" }),
        )
        .await;
    assert!(
        s == 422 && !r.to_string().contains(idnr) && !r.to_string().contains("Prüfziffer 1"),
        "{r}"
    );
    i.ok(
        &t,
        &m,
        "person.set_idnr",
        json!({ "person_id": person, "idnr": idnr, "valid_from": "2026-01-01", "source": "Brief des BZSt" }),
    )
    .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "person.set_idnr",
            json!({ "person_id": person, "idnr": idnr2, "valid_from": "2026-01-01" }),
        )
        .await;
    assert_eq!(s, 422, "a stored Identifikationsnummer changes only with a reason: {r}");
    for (cmd, p) in [
        ("master_data.set", json!({ "ust_idnr": widnr })),
        ("master_data.set", json!({ "steuernummer": widnr })),
        (
            "betrieb.set_tax_ids",
            json!({ "betrieb_id": b, "tax_number": widnr, "valid_from": "2026-03-01" }),
        ),
        ("invoice_details.set_sender_identity", json!({ "ust_idnr": widnr })),
    ] {
        let (s, r) = i.cmd(&t, &m, cmd, p).await;
        assert_eq!(s, 422, "{cmd}: a W-IdNr. fills no Steuernummer or USt-IdNr.: {r}");
    }
    i.ok(
        &t,
        &m,
        "betrieb.set_tax_ids",
        json!({ "betrieb_id": b, "wirtschafts_idnr": widnr, "valid_from": "2026-03-01", "source": "ELSTER-Postfach" }),
    )
    .await;
    let k = i.kunde(&t, &m, json!({})).await;
    let e = i
        .ok(&t, &m, "invoice.create_draft", json!({ "customer_id": k, "leistungsdatum": "2026-03-02",
            "line_items": [{ "name": "Übersetzung", "quantity": "1", "unit": "Seite", "net_price": "100.00", "steuersatz": "19" }] }))
        .await;
    let (s, r) = i
        .cmd(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    assert!(
        s >= 400 && r.to_string().contains("Wirtschafts-Identifikationsnummer"),
        "only a W-IdNr.: {s} {r}"
    );
    let stnr = "12/345/67890"; // leakguard: allow (synthetic)
    i.ok(
        &t,
        &m,
        "betrieb.set_tax_ids",
        json!({ "betrieb_id": b, "tax_number": stnr, "valid_from": "2026-03-01" }),
    )
    .await;
    let r = i
        .ok(&t, &m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
        .await;
    let mut mit_stnr = 0;
    for f in r["files"].as_array().unwrap() {
        let bytes = String::from_utf8_lossy(&i.datei(&t, &m, f["hash"].as_str().unwrap()).await).to_string();
        mit_stnr += usize::from(bytes.contains(stnr));
        assert!(!bytes.contains(idnr), "the Identifikationsnummer in {}", f["name"]);
    }
    assert!(
        mit_stnr > 0,
        "the Steuernummer of the Betrieb stands in a readable file of the Rechnung"
    );
    let g = i.q(&t, &m, "mandant.get", json!({})).await;
    assert_eq!(
        (
            g["persons"][0]["idnr"].as_str(),
            g["betriebe"][0]["wirtschafts_idnr"].as_str()
        ),
        (Some(idnr), Some(widnr))
    );
    i.ende().await;
}
