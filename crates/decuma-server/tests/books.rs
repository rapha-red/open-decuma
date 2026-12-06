//! Books 1 (#113): Eingang, Belege, capture, Journal, Kontenplan. One test per acceptance
//! criterion without a screen, against a local instance with the OCR fake where the criterion
//! needs a reading. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_cli::Client;
use decuma_core::{SettableClock, Uuid};
use decuma_ports::LesungFake;
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

use crate::common;
use common::PASSWORT;

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    fake: Arc<LesungFake>,
    http: reqwest::Client,
}

/// An instance at a fixed clock; with `fake` the OCR fake is the reading port.
async fn start(fake: bool) -> I {
    seeded(fake, None).await
}

/// The instance on a copy of the seeded template of `seed`, or on an empty database.
async fn seeded(fake: bool, seed: Option<&str>) -> I {
    let o = common::open("2026-04-02T09:00:00Z", seed).await;
    let (app, f) = if fake {
        o.app.mit_lesung_fake()
    } else {
        (o.app, Arc::new(LesungFake::default()))
    };
    I {
        url: common::serve(&app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app,
        fake: f,
        http: reqwest::Client::new(),
    }
}

impl I {
    async fn post(
        &self,
        path: &str,
        token: &str,
        mandant: Option<&str>,
        body: Value,
        key: Option<&str>,
    ) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}{path}", self.url))
            .bearer_auth(token)
            .json(&body);
        if let Some(m) = mandant {
            r = r.header("decuma-mandant", m);
        }
        if let Some(k) = key {
            r = r.header("idempotency-key", k);
        }
        let r = r.header("accept-language", "de").send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn cmd(&self, t: &str, m: &str, name: &str, payload: Value) -> (u16, Value) {
        self.post(
            &format!("/v1/commands/{name}"),
            t,
            Some(m),
            json!({ "payload": payload }),
            None,
        )
        .await
    }
    async fn ok(&self, t: &str, m: &str, name: &str, payload: Value) -> Value {
        let (s, r) = self.cmd(t, m, name, payload).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn query(&self, t: &str, m: &str, name: &str, payload: Value) -> (u16, Value) {
        self.post(
            &format!("/v1/queries/{name}"),
            t,
            Some(m),
            json!({ "payload": payload }),
            None,
        )
        .await
    }
    async fn q(&self, t: &str, m: &str, name: &str, payload: Value) -> Value {
        let (s, r) = self.query(t, m, name, payload).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    /// Registers, confirms and signs in; returns the session token.
    async fn account(&self, email: &str) -> String {
        let anon = |name: &str, p: Value| {
            self.http
                .post(format!("{}/v1/commands/{name}", self.url))
                .json(&json!({ "payload": p }))
                .send()
        };
        assert!(
            anon("account.register", json!({ "email": email, "password": PASSWORT }))
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        let token = link.split("token=").nth(1).unwrap();
        assert!(
            anon("account.confirm_email", json!({ "token": token }))
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let r: Value = anon("session.sign_in", json!({ "email": email, "password": PASSWORT }))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let t: String = r["token"].as_str().unwrap().into();
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        t
    }
    async fn mandant(&self, t: &str, payload: Value) -> String {
        let (s, r) = self
            .post(
                "/v1/commands/mandant.create",
                t,
                None,
                json!({ "payload": payload }),
                None,
            )
            .await;
        assert_eq!(s, 200, "{r}");
        r["mandant_id"].as_str().unwrap().into()
    }
    async fn gmbh(&self, email: &str) -> (String, String) {
        let t = self.account(email).await;
        let m = self
            .mandant(
                &t,
                json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            )
            .await;
        (t, m)
    }
    /// `POST /v1/files`.
    async fn hochladen(&self, t: &str, m: &str, bytes: Vec<u8>, typ: &str) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}/v1/files", self.url))
            .bearer_auth(t)
            .header("decuma-mandant", m)
            .header("content-type", typ)
            .header("accept-language", "de")
            .body(bytes)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    /// Uploads a synthetic PDF and turns it into a Beleg; returns the result of beleg.deliver.
    async fn beleg(&self, t: &str, m: &str, text: &str) -> Value {
        let (s, d) = self.hochladen(t, m, pdf(text), "application/pdf").await;
        assert_eq!(s, 200, "{d}");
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

/// A capture of a stationery receipt with two tax rates, not yet paid.
fn zwei_saetze(beleg: &Value) -> Value {
    json!({
        "beleg_id": beleg["beleg_id"],
        "belegdaten": {
            "belegart": "rechnung", "issuer": "Papier Muster KG", "belegdatum": "2026-03-10",
            "leistungsdatum": "2026-03-09", "rechnungsnummer": "R-100", "brutto": "226.00",
            "rechnung_erhalten_am": "2026-03-10",
            "rows": [
                { "category": "buerobedarf", "netto": "100.00", "steuersatz": "19" },
                { "category": "buerobedarf", "netto": "100.00", "steuersatz": "7" }
            ]
        }
    })
}

/// Replaces ids and hashes so a golden file is stable.
fn normal(v: &Value) -> Value {
    match v {
        Value::String(s) if Uuid::parse_str(s).is_ok() => json!("<id>"),
        Value::Array(a) => a.iter().map(normal).collect(),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), normal(v))).collect(),
        other => other.clone(),
    }
}

fn golden(name: &str, actual: &Value) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/golden")
        .join(name);
    let text = serde_json::to_string_pretty(actual).unwrap() + "\n";
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(text, want, "golden file {name}; UPDATE_SNAPSHOTS=1 rewrites it");
}

async fn einlieferungen(admin: &mut PgConnection) -> i64 {
    sqlx::query_scalar("select count(*) from einlieferung")
        .fetch_one(admin)
        .await
        .unwrap()
}

// ---------- tests ----------

/// Upload a PDF, beleg.deliver, capture with two tax rates and "noch offen": the Journal holds
/// one balanced Buchung with the key of each rate, the derived tax lines and the deciding day on
/// each (golden file); the same path through the CLI. No reading port is configured.
#[tokio::test(flavor = "multi_thread")]
async fn path_of_the_goal_over_rest_and_cli_without_a_reading_port() {
    let i = start(false).await;
    let (t, m) = i.gmbh("pfad@example.com").await;
    let b = i.beleg(&t, &m, "Papier Muster KG R-100").await;
    assert_eq!(
        (b["state"].as_str(), b["belegdaten"].is_null()),
        (Some("neu"), true),
        "unread: {b}"
    );
    let r = i.ok(&t, &m, "buchung.record", zwei_saetze(&b)).await;
    // Books 4: the capture states no invoice data, so the check of the invoice names them.
    assert_eq!(codes(&r), ["counter_konto_missing", "invoice_detail_missing"]);
    let j = i.q(&t, &m, "journal.list", json!({})).await;
    assert_eq!(
        (j["soll"].as_str(), j["haben"].as_str()),
        (Some("226.00"), Some("226.00"))
    );
    golden("books-erfassung.json", &normal(&j["rows"][0]["rows"]));

    // The CLI with an API-Schlüssel of the Mandant: the same three steps.
    let (_, k) = i
        .post(
            "/v1/commands/api_key.create",
            &t,
            Some(&m),
            json!({ "payload": { "name": "Skript", "approval_classes": ["ledger_write"] } }),
            None,
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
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
    // Upload by path (@PATH, base64 on the way) and download to a path.
    let dir = std::env::temp_dir().join(format!("decuma-cli-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let datei = dir.join("r-101.pdf");
    std::fs::write(&datei, pdf("Papier Muster KG R-101")).unwrap();
    let d = cli(&[
        "file.store",
        "--media-type",
        "application/pdf",
        "--content",
        &format!("@{}", datei.display()),
    ]);
    let zurueck = dir.join("zurueck.pdf");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args(["download", d["hash"].as_str().unwrap(), "--to"])
        .arg(&zurueck)
        .env("DECUMA_URL", &i.url)
        .env("DECUMA_API_KEY", &key)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read(&zurueck).unwrap(), std::fs::read(&datei).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    let b2 = cli(&[
        "beleg.deliver",
        "--payload",
        &json!({ "pages": [d["hash"]] }).to_string(),
    ]);
    let mut e = zwei_saetze(&b2);
    e["belegdaten"]["rechnungsnummer"] = json!("R-101");
    let r2 = cli(&["buchung.record", "--payload", &e.to_string()]);
    let gebucht = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r2["buchung_id"] }))
        .await;
    assert_eq!(
        normal(&gebucht["rows"]),
        normal(&j["rows"][0]["rows"]),
        "the CLI books the same lines"
    );
    i.ende().await;
}

/// The application role cannot update or delete a Buchung, a Buchungszeile, a Belegdaten record
/// or an Einlieferung: the database refuses.
#[tokio::test]
async fn database_refuses_changes_to_the_records_of_the_journal_and_the_eingang() {
    let i = start(false).await;
    let (t, m) = i.gmbh("db@example.com").await;
    let b = i.beleg(&t, &m, "Beleg").await;
    i.ok(&t, &m, "buchung.record", zwei_saetze(&b)).await;
    let mut db = decuma_store::begin_mandant(&i.app.exec.pool, decuma_core::MandantId(m.parse().unwrap()))
        .await
        .unwrap();
    for sql in [
        "update buchung set text = 'x'",
        "delete from buchung",
        "update buchungszeile set betrag = 1",
        "delete from buchungszeile",
        "update belegdaten set felder = '{}'",
        "delete from belegdaten",
        "update einlieferung set kanal = 'app'",
        "delete from einlieferung",
    ] {
        let mut sp = sqlx::Connection::begin(&mut *db).await.unwrap();
        let e = sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&mut *sp).await;
        assert!(e.is_err(), "{sql} must be refused");
        sp.rollback().await.unwrap();
    }
    db.rollback().await.unwrap();
    i.ende().await;
}

/// The refusals, each on REST with code, detail and next step; once in the CLI and in MCP.
#[tokio::test(flavor = "multi_thread")]
async fn refusals_name_what_is_wrong_and_the_next_step_on_rest_cli_and_mcp() {
    let i = start(false).await;
    let (t, m) = i.gmbh("nein@example.com").await;
    let b = i.beleg(&t, &m, "Beleg").await;
    let refused = |r: &Value, code: &str| {
        assert_eq!(r["code"], code, "{r}");
        assert!(!r["detail"].as_str().unwrap().is_empty() && !r["next_step"].as_str().unwrap().is_empty());
    };
    let ohne = json!({ "date": "2026-03-01", "text": "Ohne Beleg", "rows": [
        { "konto": "6815", "side": "debit", "amount": "10.00" },
        { "konto": "1800", "side": "credit", "amount": "10.00" } ] });
    let (s, r) = i.cmd(&t, &m, "buchung.post", ohne.clone()).await;
    assert_eq!(s, 422);
    refused(&r, "validation");
    assert_eq!(r["next_step"], "Beleg angeben oder Eigenbeleg mit Begründung erstellen");

    let schief = json!({ "date": "2026-03-01", "text": "Schief", "belege": [b["beleg_id"]], "rows": [
        { "konto": "6815", "side": "debit", "amount": "10.00" },
        { "konto": "1800", "side": "credit", "amount": "9.00" } ] });
    let (_, r) = i.cmd(&t, &m, "buchung.post", schief).await;
    refused(&r, "validation");
    assert!(
        r["detail"].as_str().unwrap().contains("1,00 €") && r["detail"].as_str().unwrap().contains("Haben"),
        "{r}"
    );
    // api-run H5: a Beleg without its date; buchung.post has no field for it, the refusal names
    // the Command that takes it.
    let ohne_datum = json!({ "date": "2026-03-01", "text": "Fahrkarte", "leistungsdatum": "2026-03-01", "belege": [b["beleg_id"]], "rows": [
        { "konto": "6815", "side": "debit", "amount": "10.70", "amount_is": "brutto", "steuerschluessel": "VST_7" },
        { "konto": "1800", "side": "credit", "amount": "10.70" } ] });
    let (_, r) = i.cmd(&t, &m, "buchung.post", ohne_datum).await;
    refused(&r, "validation");
    assert_eq!(r["next_command"], "beleg_data.correct", "{r}");

    i.ok(
        &t,
        &m,
        "cash_box.create",
        json!({ "name": "Kasse", "anfangsbestand": "500.00", "opened_on": "2026-01-01" }),
    )
    .await;
    let eigen = |key: &str| {
        json!({ "eigenbeleg": { "rationale": "Quittung verloren", "empfaenger": "Parkhaus", "zweck": "Parken" },
                "paid": "bar",
                "belegdaten": { "belegdatum": "2026-03-02", "rows": [
                    { "category": "buerobedarf", "brutto": "11.90", "steuersatz": "19", "steuerschluessel": key } ] } })
    };
    let (_, r) = i.cmd(&t, &m, "buchung.record", eigen("VST_19")).await;
    refused(&r, "validation");
    assert!(r["next_step"].as_str().unwrap().contains("VST_KEINE"), "{r}");
    let r = i.ok(&t, &m, "buchung.record", eigen("VST_KEINE")).await;
    let gebucht = r["buchung_id"].clone();
    // R5: a Kategorie that asks (kb catalog kat-aus-007, -011, -012) never books without the
    // answer: no rate is assumed, not even the preselected one; the Beleg decides.
    for kategorie in ["porto", "fachliteratur", "fortbildung"] {
        let frage = json!({ "beleg_id": b["beleg_id"], "paid": "bar", "belegdaten": { "belegdatum": "2026-03-02",
            "rows": [{ "category": kategorie, "brutto": "0.95" }] } });
        let (_, r) = i.cmd(&t, &m, "buchung.record", frage).await;
        refused(&r, "validation");
        assert!(
            r["detail"].as_str().unwrap().contains("Umsatzsteuer"),
            "{kategorie}: {r}"
        );
    }

    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": gebucht })).await;
    let (s, r) = i.cmd(&t, &m, "buchung.storno", json!({ "buchung_id": gebucht })).await;
    assert_eq!(s, 409);
    refused(&r, "conflict");
    assert!(r["detail"].as_str().unwrap().contains("Storno"), "{r}");

    // CLI: exit code 3 (validation) and the next step in the JSON body.
    let (_, k) = i
        .post(
            "/v1/commands/api_key.create",
            &t,
            Some(&m),
            json!({ "payload": { "name": "Agent", "approval_classes": ["ledger_write"] } }),
            None,
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args(["buchung.post", "--payload", &ohne.to_string(), "--output", "json"])
        .env("DECUMA_URL", &i.url)
        .env("DECUMA_API_KEY", &key)
        .env("LANG", "de_DE.UTF-8")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let all = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(all.contains("Eigenbeleg mit Begründung erstellen"), "{all}");

    // MCP: a tool result with isError and the problem as structured content.
    let registry = decuma_server::registry("").unwrap();
    let client = Client::new(&i.url, Some(key), None);
    let res = decuma_mcp::handle(
        &registry,
        &client,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                 "params": { "name": "buchung_post", "arguments": { "payload": ohne, "rationale": "Test" } } }),
    )
    .await
    .unwrap();
    assert_eq!(res["result"]["isError"], true);
    assert_eq!(res["result"]["structuredContent"]["code"], "validation");
    assert!(res["result"]["structuredContent"]["next_step"].as_str().is_some());
    i.ende().await;
}

/// A capture whose gross differs from what the fake read books and warns with both values; the
/// same with fitting amounts warns not; without "Wie bezahlt?" it books against the open items.
#[tokio::test]
async fn slow_warnings_name_the_differing_amount_and_the_missing_counter_account() {
    let i = start(true).await;
    let (t, m) = i.gmbh("warn@example.com").await;
    let gelesen = |n: &str| {
        json!({ "felder": {
            "belegart": { "wert": "rechnung", "zustand": "gelesen" },
            "aussteller": { "wert": "Telefon Muster AG", "zustand": "gelesen" },
            "belegdatum": { "wert": "2026-03-05", "zustand": "gelesen" },
            "leistungsdatum": { "wert": "2026-02-28", "zustand": "gelesen" },
            "rechnungsnummer": { "wert": n, "zustand": "gelesen" },
            "brutto": { "wert": "119.00", "zustand": "gelesen" },
            "zeilen": [{ "kategorie": { "wert": "telefon_internet", "zustand": "gelesen" },
                         "netto": { "wert": "100.00", "zustand": "gelesen" },
                         "steuersatz": { "wert": "19", "zustand": "gelesen" } }] } })
    };
    let erfassung = |b: &Value, n: &str, brutto: &str, bezahlt: Option<&str>| {
        json!({ "beleg_id": b["beleg_id"], "paid": bezahlt, "belegdaten": {
            "issuer": "Telefon Muster AG", "issuer_postal_address": "Musterweg 1, 12345 Musterstadt", "leistung": "Mobilfunk Februar",
            "belegdatum": "2026-03-05", "leistungsdatum": "2026-02-28",
            "rechnung_erhalten_am": "2026-03-05", "rechnungsnummer": n, "brutto": brutto,
            "rows": [{ "category": "telefon_internet", "brutto": brutto, "steuersatz": "19" }] } })
    };
    let mut ergebnisse = vec![];
    for (n, brutto, bezahlt) in [
        ("T-1", "120.00", Some("bank")),
        ("T-2", "119.00", Some("bank")),
        ("T-3", "119.00", None),
    ] {
        let bytes = pdf(n);
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
        i.fake.setzen(&hash, gelesen(n)["felder"].clone());
        let (_, d) = i.hochladen(&t, &m, bytes, "application/pdf").await;
        let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
        assert_eq!(b["state"], "vorgeschlagen", "{b}");
        ergebnisse.push(i.ok(&t, &m, "buchung.record", erfassung(&b, n, brutto, bezahlt)).await);
    }
    let w = &ergebnisse[0]["warnings"];
    assert!(
        codes(&ergebnisse[0]).contains(&"amount_differs_from_beleg".to_string()),
        "{w}"
    );
    let text = w
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["code"] == "amount_differs_from_beleg")
        .unwrap()["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        text.contains("119.00") && text.contains("120.00") && text.contains("brutto"),
        "{text}"
    );
    assert!(codes(&ergebnisse[1]).is_empty(), "{}", ergebnisse[1]);
    assert_eq!(codes(&ergebnisse[2]), ["counter_konto_missing"]);
    let b = i
        .q(
            &t,
            &m,
            "buchung.get",
            json!({ "buchung_id": ergebnisse[2]["buchung_id"] }),
        )
        .await;
    let gegen = b["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["role"].is_null())
        .unwrap()
        .clone();
    assert_eq!(
        (gegen["konto"].as_str(), gegen["side"].as_str()),
        (Some("3300"), Some("credit"))
    );
    i.ende().await;
}

/// buchung.correct with a failing replacement leaves neither the Storno nor the replacement.
#[tokio::test]
async fn korrektur_with_a_failing_replacement_writes_nothing() {
    let i = start(false).await;
    let (t, m) = i.gmbh("korr@example.com").await;
    let b = i.beleg(&t, &m, "Beleg").await;
    let r = i.ok(&t, &m, "buchung.record", zwei_saetze(&b)).await;
    let schief = json!({ "buchung_id": r["buchung_id"], "neu": { "buchung": {
        "date": "2026-03-10", "text": "Ersatz", "belege": [b["beleg_id"]], "rows": [
            { "konto": "6815", "side": "debit", "amount": "200.00" },
            { "konto": "3300", "side": "credit", "amount": "190.00" } ] } } });
    let (s, _) = i.cmd(&t, &m, "buchung.correct", schief).await;
    assert_eq!(s, 422);
    let j = i.q(&t, &m, "journal.list", json!({})).await;
    assert_eq!(j["total"], 1, "only the original: {j}");
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert_eq!(v["state"], "gebucht");
    i.ende().await;
}

/// The same file twice: with "ablehnen" one Beleg and the second answer links the first with a
/// warning; with "zulassen" two, the second marked. The same REST key returns the first result
/// without a new Einlieferung.
#[tokio::test]
async fn the_same_file_twice_follows_the_duplicates_setting_and_the_idempotency_key() {
    let i = start(false).await;
    let (t, m) = i.gmbh("dup@example.com").await;
    let (_, d) = i.hochladen(&t, &m, pdf("Einmal"), "application/pdf").await;
    let seiten = json!({ "pages": [d["hash"]] });
    let erst = i.ok(&t, &m, "beleg.deliver", seiten.clone()).await;
    let zweit = i.ok(&t, &m, "beleg.deliver", seiten.clone()).await;
    assert_eq!(zweit["beleg_id"], erst["beleg_id"]);
    assert_eq!(codes(&zweit), ["dublette"]);
    assert!(
        zweit["warnings"][0]["text"]
            .as_str()
            .unwrap()
            .contains(erst["beleg_id"].as_str().unwrap())
    );
    i.ok(&t, &m, "inbox.set_settings", json!({ "dubletten": "zulassen" }))
        .await;
    let dritt = i.ok(&t, &m, "beleg.deliver", seiten.clone()).await;
    assert_ne!(dritt["beleg_id"], erst["beleg_id"]);
    assert_eq!(
        (dritt["dublette_von"].clone(), codes(&dritt)),
        (erst["beleg_id"].clone(), vec!["dublette".to_string()])
    );
    let l = i.q(&t, &m, "beleg.list", json!({})).await;
    assert_eq!(l["total"], 2);

    let mut admin = i.admin().await;
    let vorher = einlieferungen(&mut admin).await;
    let body = json!({ "payload": { "pages": [d["hash"]], "channel": "app" } });
    let (_, a) = i
        .post("/v1/commands/beleg.deliver", &t, Some(&m), body.clone(), Some("k-1"))
        .await;
    let (_, b) = i
        .post("/v1/commands/beleg.deliver", &t, Some(&m), body, Some("k-1"))
        .await;
    assert_eq!(a, b);
    assert_eq!(
        einlieferungen(&mut admin).await,
        vorher + 1,
        "one Einlieferung for one key"
    );
    // A new file under a repeated key: the first result again, with the warning that it is a duplicate.
    let (_, d2) = i.hochladen(&t, &m, pdf("Neu"), "application/pdf").await;
    let body = json!({ "payload": { "pages": [d2["hash"]] } });
    let (_, a) = i
        .post("/v1/commands/beleg.deliver", &t, Some(&m), body.clone(), Some("k-2"))
        .await;
    let (_, b) = i
        .post("/v1/commands/beleg.deliver", &t, Some(&m), body, Some("k-2"))
        .await;
    assert_eq!((codes(&a).len(), b["beleg_id"].clone()), (0, a["beleg_id"].clone()));
    assert_eq!(codes(&b), ["dublette"]);
    i.ende().await;
}

/// An agent's retry over MCP books once (https://decuma.de/en/docs/developers/sdks, Idempotency): a
/// Command tool takes `idempotency_key`, and the same key with the same payload answers the first
/// result with the warning `dublette`, over `/mcp` and over `decuma mcp` alike; another payload under
/// the key is `idempotency_conflict`; a key that cannot work is refused; without a key every call books.
#[tokio::test(flavor = "multi_thread")]
async fn an_mcp_retry_with_the_same_idempotency_key_books_once() {
    let o = common::open("2026-04-02T09:00:00Z", None).await;
    let app = o.app.mit_mcp(decuma_server::Mcp::An);
    let i = I {
        url: common::serve(&app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app,
        fake: Arc::new(LesungFake::default()),
        http: reqwest::Client::new(),
    };
    let (t, m) = i.gmbh("mcp-retry@example.com").await;
    let b = i.beleg(&t, &m, "Miete").await;
    let k = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let buchung = |amount: &str| {
        json!({ "date": "2026-03-01", "text": "Miete März", "belege": [b["beleg_id"]], "rows": [
            { "konto": "6815", "side": "debit", "amount": amount },
            { "konto": "1800", "side": "credit", "amount": amount } ] })
    };
    let args = |amount: &str, k: Option<Value>| {
        let mut a = json!({ "payload": buchung(amount), "rationale": "Miete März" });
        if let Some(k) = k {
            a["idempotency_key"] = k;
        }
        a
    };
    let msg = |a: Value| json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "buchung_post", "arguments": a } });
    // `/mcp`, in process.
    let http = |a: Value| {
        let r = i
            .http
            .post(format!("{}/mcp", i.url))
            .bearer_auth(&key)
            .header("mcp-protocol-version", "2025-06-18")
            .json(&msg(a));
        async move { r.send().await.unwrap().json::<Value>().await.unwrap()["result"].clone() }
    };
    // `decuma mcp`, through the REST API.
    let registry = decuma_server::registry("").unwrap();
    let client = Client::new(&i.url, Some(key.clone()), None);
    let stdio = |a: Value| {
        let (registry, client) = (&registry, &client);
        async move { decuma_mcp::handle(registry, client, &msg(a)).await.unwrap()["result"].clone() }
    };
    let mut admin = i.admin().await;

    let erst = http(args("100.00", Some(json!("bank-tx-1")))).await;
    assert_eq!(erst["isError"], false, "{erst}");
    let erst = &erst["structuredContent"]["result"];
    assert!(codes(erst).is_empty(), "{erst}");
    for wieder in [
        http(args("100.00", Some(json!("bank-tx-1")))).await,
        stdio(args("100.00", Some(json!("bank-tx-1")))).await,
    ] {
        let wieder = &wieder["structuredContent"]["result"];
        assert_eq!(
            (&wieder["buchung_id"], codes(wieder)),
            (&erst["buchung_id"], vec!["dublette".to_string()]),
            "{wieder}"
        );
    }
    assert_eq!(buchungen(&mut admin).await, 1, "one Buchung for one key");

    for anders in [
        http(args("200.00", Some(json!("bank-tx-1")))).await,
        stdio(args("200.00", Some(json!("bank-tx-1")))).await,
    ] {
        assert_eq!(
            (&anders["isError"], &anders["structuredContent"]["code"]),
            (&json!(true), &json!("idempotency_conflict")),
            "{anders}"
        );
    }
    for (falsch, detail) in [
        (json!(""), "is empty"),
        (json!("k".repeat(256)), "256 characters"),
        (json!("schlüssel"), "visible ASCII"),
        (json!(7), "string"),
    ] {
        let r = http(args("100.00", Some(falsch))).await;
        assert_eq!(r["structuredContent"]["code"], "validation", "{r}");
        assert!(
            r["structuredContent"]["detail"].as_str().unwrap().contains(detail),
            "{r}"
        );
    }
    assert_eq!(buchungen(&mut admin).await, 1, "nothing booked by a refused key");

    http(args("100.00", None)).await;
    stdio(args("100.00", None)).await;
    assert_eq!(buchungen(&mut admin).await, 3, "without a key every call books");
    drop(admin);
    i.ende().await;
}

async fn buchungen(admin: &mut PgConnection) -> i64 {
    sqlx::query_scalar("select count(*) from buchung")
        .fetch_one(admin)
        .await
        .unwrap()
}

/// A second file with the same issuer, number, date and amount becomes the Rückfrage "Ist das
/// derselbe Beleg?" and no Buchung, under both values of the setting.
#[tokio::test]
async fn a_duplicate_by_content_becomes_a_rueckfrage_under_both_settings() {
    let i = start(true).await;
    let (t, m) = i.gmbh("inhalt@example.com").await;
    let felder = json!({
        "aussteller": { "wert": "Muster Beratung", "zustand": "gelesen" },
        "belegdatum": { "wert": "2026-02-10", "zustand": "gelesen" },
        "leistungsdatum": { "wert": "2026-02-01", "zustand": "gelesen" },
        "rechnungsnummer": { "wert": "B-7", "zustand": "gelesen" },
        "brutto": { "wert": "238.00", "zustand": "gelesen" },
        "zeilen": [{ "kategorie": { "wert": "beratung", "zustand": "gelesen" },
                     "netto": { "wert": "200.00", "zustand": "gelesen" },
                     "steuersatz": { "wert": "19", "zustand": "gelesen" } }] });
    for (n, setting) in [(0, "ablehnen"), (1, "zulassen")] {
        i.ok(&t, &m, "inbox.set_settings", json!({ "dubletten": setting }))
            .await;
        let mut zustaende = vec![];
        for datei in ["Foto", "PDF"] {
            let bytes = pdf(&format!("{datei} {n}"));
            let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
            i.fake.setzen(&hash, felder.clone());
            let (_, d) = i.hochladen(&t, &m, bytes, "application/pdf").await;
            let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
            zustaende.push(b);
        }
        assert_eq!(zustaende[1]["state"], "rueckfrage", "{setting}: {}", zustaende[1]);
        let v = i
            .q(&t, &m, "case.get", json!({ "case_id": zustaende[1]["case_id"] }))
            .await;
        assert_eq!(v["questions"][0]["question"], "Ist das derselbe Beleg?");
        assert!(v["questions"][0]["andere_beleg_id"].is_string());
        assert_eq!(v["buchungen"], json!([]));
        // Answer it: "derselbe" closes the Vorgang, nothing is booked.
        let a = i
            .ok(
                &t,
                &m,
                "question.answer",
                json!({ "question_id": v["questions"][0]["question_id"], "answer": "derselbe" }),
            )
            .await;
        assert_eq!(
            (a["state"].as_str(), a["buchung_id"].is_null()),
            (Some("erledigt_ohne_buchung"), true)
        );
        // R9: the file stays filed and the reason names the Beleg it repeats.
        let v = i
            .q(&t, &m, "case.get", json!({ "case_id": zustaende[1]["case_id"] }))
            .await;
        assert_eq!(v["belege"][0]["beleg_id"], zustaende[1]["beleg_id"]);
        assert_eq!(v["done"]["reason"], "doppelt");
        assert!(
            v["done"]["note"]
                .as_str()
                .unwrap()
                .starts_with("Derselbe Beleg wie Beleg"),
            "{v}"
        );
    }
    assert_eq!(i.q(&t, &m, "journal.list", json!({})).await["total"], 0);
    // R9 "Nein, ein anderer": a Beleg of its own with its own Vorschlag, booked once.
    let bytes = pdf("Drittes");
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    i.fake.setzen(&hash, felder.clone());
    let (_, d) = i.hochladen(&t, &m, bytes, "application/pdf").await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v["questions"][0]["question_id"], "answer": "nicht_derselbe" }),
        )
        .await;
    assert_ne!(a["state"], "erledigt_ohne_buchung", "{a}");
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert!(v["proposal"].is_object(), "own Vorschlag: {v}");
    i.ende().await;
}

/// An oversized file and an unsupported type are refused with validation, each with its own
/// detail, and leave no stored object.
#[tokio::test]
async fn an_oversized_file_and_an_unsupported_type_are_refused_and_nothing_is_stored() {
    let i = start(false).await;
    let (t, m) = i.gmbh("gross@example.com").await;
    let mut gross = pdf("gross");
    gross.resize(25 * 1024 * 1024 + 1, b' ');
    let (s1, r1) = i.hochladen(&t, &m, gross, "application/pdf").await;
    let (s2, r2) = i.hochladen(&t, &m, b"just text".to_vec(), "text/plain").await;
    let (s3, r3) = i.hochladen(&t, &m, b"not a pdf".to_vec(), "application/pdf").await;
    assert_eq!((s1, s2, s3), (422, 422, 422));
    assert!(r1["detail"].as_str().unwrap().contains("25 MB"), "{r1}");
    assert!(
        r2["detail"].as_str().unwrap().contains("text/plain") && r2["detail"].as_str().unwrap().contains("image/heic")
    );
    assert_ne!(r1["detail"], r2["detail"]);
    assert_eq!(r3["code"], "validation");
    let mut admin = i.admin().await;
    let n: i64 = sqlx::query_scalar("select count(*) from datei")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let objekte = std::fs::read_dir(&i.ablage_dir).map(|d| d.count()).unwrap_or(0);
    assert_eq!(objekte, 0, "no object in the Belegablage");
    i.ende().await;
}

/// With the fake returning one field as unsure, the reading marks that field "bitte prüfen" and
/// the Vorgang waits for a look instead of offering a Vorschlag.
#[tokio::test]
async fn slow_a_field_the_fake_is_unsure_of_is_bitte_pruefen() {
    let i = start(true).await;
    let (t, m) = i.gmbh("pruefen@example.com").await;
    let bytes = pdf("b3");
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    // Through the dev route, as the browser tests set it.
    let dev = decuma_server::dev_router(
        i.app.clone(),
        Arc::new(SettableClock::new("2026-04-02T09:00:00Z".parse().unwrap())),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dev_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, dev).await.unwrap() });
    let r = i
        .http
        .put(format!("{dev_url}/dev/lesung/{hash}"))
        .json(&json!({ "felder": {
            "aussteller": { "wert": "Druckerei Muster", "zustand": "gelesen" },
            "belegdatum": { "wert": "2026-03-20", "zustand": "gelesen" },
            "brutto": { "wert": "59.50", "zustand": "bitte_pruefen" } } }))
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success());
    let (_, d) = i.hochladen(&t, &m, bytes, "application/pdf").await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    assert_eq!(b["belegdaten"]["felder"]["brutto"]["zustand"], "bitte_pruefen");
    assert_eq!(b["belegdaten"]["felder"]["aussteller"]["zustand"], "gelesen");
    assert_eq!(b["state"], "gelesen", "no Vorschlag while a field needs a look");
    let gelesen: Vec<Value> = i
        .http
        .get(format!("{dev_url}/dev/lesung"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(gelesen.len(), 1);
    i.ende().await;
}

/// A provider's reported usage lands as the Event `reading.usage` of the reading's
/// transaction (metering by the embedding product); a failed reading leaves the Beleg stored
/// unread with a warning, as without a provider (ADR 0045).
#[tokio::test]
async fn slow_reading_usage_is_an_event_and_a_failed_reading_stores_the_beleg_unread() {
    let i = start(true).await;
    let (t, m) = i.gmbh("verbrauch@example.com").await;
    i.fake.verbrauch(decuma_ports::Verbrauch {
        einheiten: 1234,
        kosten: Some("0.0042".parse().unwrap()),
        modell: Some("beispiel-1".into()),
    });
    let bytes = pdf("v1");
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    i.fake.setzen(
        &hash,
        json!({ "aussteller": { "wert": "Muster AG", "zustand": "gelesen" } }),
    );
    let (_, d) = i.hochladen(&t, &m, bytes, "application/pdf").await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let ev: Vec<Value> = sqlx::query_scalar("select payload from event where type = 'reading.usage'")
        .fetch_all(&mut i.admin().await)
        .await
        .unwrap();
    assert_eq!(
        ev,
        [json!({ "beleg_id": b["beleg_id"], "einheiten": 1234, "kosten": "0.0042", "modell": "beispiel-1" })]
    );
    let bytes = pdf("v2");
    i.fake
        .scheitern(&hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes)));
    let (_, d) = i.hochladen(&t, &m, bytes, "application/pdf").await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    assert_eq!(
        (b["state"].as_str(), b["belegdaten"].is_null()),
        (Some("neu"), true),
        "{b}"
    );
    assert_eq!(codes(&b), ["not_read"]);
    i.ende().await;
}

/// Correcting a read amount on a booked Vorgang writes a new Belegdaten record, a Storno and a
/// new Buchung; the earlier reading stays readable.
#[tokio::test]
async fn slow_correcting_a_read_amount_on_a_booked_vorgang_posts_a_korrektur() {
    let i = start(true).await;
    let (t, m) = i.gmbh("b3@example.com").await;
    let bytes = pdf("Software Muster");
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    i.fake.setzen(
        &hash,
        json!({
            "belegart": { "wert": "rechnung", "zustand": "gelesen" },
            "aussteller": { "wert": "Software Muster GmbH", "zustand": "gelesen" },
            "belegdatum": { "wert": "2026-04-01", "zustand": "gelesen" },
            "leistungsdatum": { "wert": "2026-04-01", "zustand": "gelesen" },
            "rechnungsnummer": { "wert": "S-1", "zustand": "gelesen" },
            "brutto": { "wert": "119.00", "zustand": "gelesen" },
            "zeilen": [{ "kategorie": { "wert": "software_inland", "zustand": "gelesen" },
                         "brutto": { "wert": "119.00", "zustand": "gelesen" },
                         "steuersatz": { "wert": "19", "zustand": "gelesen" } }] }),
    );
    let (_, d) = i.hochladen(&t, &m, bytes, "application/pdf").await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let mut e = v["proposal"]["erfassung"].clone();
    e["paid"] = json!("bank");
    let gebucht = i.ok(&t, &m, "buchung.record", e.clone()).await;
    let mut neu = e["belegdaten"].clone();
    neu["brutto"] = json!("238.00");
    neu["rows"][0]["brutto"] = json!("238.00");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "beleg_data.correct",
            json!({ "beleg_id": b["beleg_id"], "belegdaten": neu }),
        )
        .await;
    assert_eq!(s, 409, "asks first: {r}");
    let k = i
        .ok(
            &t,
            &m,
            "beleg_data.correct",
            json!({ "beleg_id": b["beleg_id"], "belegdaten": neu, "korrektur_buchen": true }),
        )
        .await;
    let alt = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": gebucht["buchung_id"] }))
        .await;
    assert_eq!(alt["storniert_durch"], k["storno_id"]);
    let ersatz = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": k["buchung_id"] }))
        .await;
    assert_eq!(
        (ersatz["korrektur_von"].clone(), ersatz["soll"].as_str()),
        (gebucht["buchung_id"].clone(), Some("238.00"))
    );
    let beleg = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    let verlauf = beleg["history"].as_array().unwrap();
    assert_eq!(verlauf.len(), 3, "port reading, capture, correction");
    assert_eq!(beleg["belegdaten"]["felder"]["brutto"]["wert"], "238.00");
    assert_eq!(verlauf.last().unwrap()["quelle"], "port");
    assert_eq!(
        verlauf.last().unwrap()["felder"]["brutto"]["wert"],
        "119.00",
        "the earlier reading stays"
    );
    let vg = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert_eq!(vg["state"], "gebucht");
    i.ende().await;
}

/// The tab "Ohne Buchung": each of the three next steps works; "Nicht relevant" without a reason
/// is refused.
#[tokio::test]
async fn slow_belege_without_buchung_offer_three_next_steps() {
    let i = start(false).await;
    let (t, m) = i.gmbh("offen@example.com").await;
    let a = i.beleg(&t, &m, "A").await;
    let b = i.beleg(&t, &m, "B").await;
    let c = i.beleg(&t, &m, "C").await;
    let offen = i
        .q(
            &t,
            &m,
            "beleg.list",
            json!({ "filter": { "status": ["ohne_buchung"] } }),
        )
        .await;
    assert_eq!(offen["total"], 3);
    assert_eq!(offen["rows"][0]["warum_offen"], "noch_nicht_erfasst");
    assert_eq!(
        offen["rows"][0]["next_steps"],
        json!(["buchen", "zuordnen", "nicht_relevant"])
    );
    let gebucht = i.ok(&t, &m, "buchung.record", zwei_saetze(&a)).await;
    i.ok(
        &t,
        &m,
        "beleg.assign",
        json!({ "beleg_id": b["beleg_id"], "buchung_id": gebucht["buchung_id"] }),
    )
    .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "case.resolve_without_buchung",
            json!({ "case_id": c["case_id"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")));
    i.ok(
        &t,
        &m,
        "case.resolve_without_buchung",
        json!({ "case_id": c["case_id"], "reason": "kein_geschaeftsvorfall" }),
    )
    .await;
    let l = i.q(&t, &m, "beleg.list", json!({ "sorting": "number" })).await;
    let status: Vec<&str> = l["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["status"].as_str().unwrap())
        .collect();
    assert_eq!(status, ["gebucht", "gebucht", "erledigt"]);
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": gebucht["buchung_id"] }))
        .await;
    assert_eq!(bu["belege"].as_array().unwrap().len(), 2, "one Buchung, two Belege");
    assert_eq!(i.q(&t, &m, "journal.list", json!({})).await["total"], 1);
    i.ende().await;
}

/// The Journal and the Kontenplan of the seed: the footer equals the sum of every line, a class
/// balance equals its Konten, a Konto's sheet ends at its balance and leads to the Buchung and on
/// to the Beleg.
#[tokio::test]
async fn journal_and_kontenplan_of_the_seed_add_up() {
    let i = seeded(false, Some("muster-gmbh")).await;
    let r: Value = i
        .http
        .post(format!("{}/v1/commands/session.sign_in", i.url))
        .json(&json!({ "payload": { "email": "erika.muster@example.com", "password": "muster-passwort-2026" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let t = r["token"].as_str().unwrap().to_string();
    let (_, l) = i.post("/v1/queries/mandant.list", &t, None, json!({}), None).await;
    let m = l["rows"][0]["mandant_id"].as_str().unwrap().to_string();
    let j = i.q(&t, &m, "journal.list", json!({ "per_page": 500 })).await;
    // Every Buchung balanced and the footer equal to its lines: szenarien.rs invariants_of_the_seed_*.
    let dec = |v: &Value| v.as_str().unwrap().parse::<decuma_core::Betrag>().unwrap();
    let keys: std::collections::BTreeSet<&str> = j["rows"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|b| b["rows"].as_array().unwrap())
        .filter_map(|z| z["steuerschluessel"].as_str())
        .collect();
    let alle = i
        .q(&t, &m, "steuerschluessel.valid", json!({ "date": "2026-03-01" }))
        .await;
    for s in alle["entries"].as_array().unwrap() {
        // A GmbH that is no Kleinunternehmer cannot use KLEINUNTERNEHMER (Books 2 tests it).
        // UST_14C is booked only by the § 14c Commands of Books 3 (books3.rs tests them).
        // The Wertabgabe keys are booked only by wertabgabe.post (books4.rs tests them).
        if s["schluessel"] == "KLEINUNTERNEHMER"
            || s["schluessel"] == "UST_14C"
            || s["schluessel"].as_str().is_some_and(|k| k.ends_with("_WERTABGABE"))
        {
            continue;
        }
        assert!(
            keys.contains(s["schluessel"].as_str().unwrap()),
            "the seed uses {}",
            s["schluessel"]
        );
    }
    let kp = i
        .q(&t, &m, "chart_of_accounts.get", json!({ "bis": "2026-03-31" }))
        .await;
    let mut gesamt = decuma_core::Betrag::ZERO;
    for k in kp["klassen"].as_array().unwrap() {
        let summe: decuma_core::Betrag = k["konten"].as_array().unwrap().iter().map(|x| dec(&x["saldo"])).sum();
        assert_eq!(summe, dec(&k["saldo"]));
        gesamt += summe;
    }
    assert_eq!(
        gesamt,
        decuma_core::Betrag::ZERO,
        "the balances of all Konten add up to zero"
    );
    let bank = kp["klassen"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|k| k["konten"].as_array().unwrap())
        .find(|x| x["number"] == "1800")
        .unwrap()
        .clone();
    let blatt = i
        .q(
            &t,
            &m,
            "konto.ledger_sheet",
            json!({ "konto": "1800", "bis": "2026-03-31" }),
        )
        .await;
    assert_eq!(blatt["closing_balance"], bank["saldo"]);
    let zeile = &blatt["rows"][0];
    let buchung = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": zeile["buchung_id"] }))
        .await;
    let beleg = i
        .q(
            &t,
            &m,
            "beleg.get",
            json!({ "beleg_id": buchung["belege"][0]["beleg_id"] }),
        )
        .await;
    assert_eq!(beleg["beleg_id"], buchung["belege"][0]["beleg_id"]);
    let gefiltert = i
        .q(
            &t,
            &m,
            "journal.list",
            json!({ "filter": { "konto": ["1800"] }, "bis": "2026-03-31", "per_page": 500 }),
        )
        .await;
    assert_eq!(
        dec(&gefiltert["saldo"]),
        dec(&bank["saldo"]),
        "the footer with a Konto filter is its balance"
    );
    let csv = i.q(&t, &m, "journal.list", json!({ "format": "csv" })).await;
    assert!(csv["csv"].as_str().unwrap().starts_with("number,date,text,pos,konto"));
    i.ende().await;
}

/// A Mandant "Privat" uploads a Beleg, sees it in the list and downloads the original; a Command
/// of the Journal is refused with not_allowed.
#[tokio::test]
async fn a_privat_mandant_collects_belege_but_has_no_journal() {
    let i = start(false).await;
    let t = i.account("privat@example.com").await;
    let m = i
        .mandant(&t, json!({ "display_name": "Erika privat", "mandantenart": "natuerliche_person", "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }))
        .await;
    let bytes = pdf("Arztrechnung");
    let b = i.beleg(&t, &m, "Arztrechnung").await;
    assert!(b["case_id"].is_null());
    let l = i.q(&t, &m, "beleg.list", json!({})).await;
    assert_eq!(l["rows"][0]["status"], "abgelegt");
    let beleg = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    let hash = beleg["pages"][0]["hash"].as_str().unwrap();
    let r = i
        .http
        .get(format!("{}/v1/files/{hash}", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .send()
        .await
        .unwrap();
    assert_eq!(r.headers()["content-type"], "application/pdf");
    assert_eq!(r.bytes().await.unwrap().to_vec(), bytes);
    for (name, payload) in [
        ("buchung.record", zwei_saetze(&b)),
        ("buchung.post", json!({ "date": "2026-03-01", "text": "x", "rows": [] })),
    ] {
        let (s, r) = i.cmd(&t, &m, name, payload).await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{name}: {r}");
    }
    let (s, r) = i.query(&t, &m, "journal.list", json!({})).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")));
    let bereit = i.q(&t, &m, "mandant.readiness", json!({})).await;
    assert_eq!(
        (bereit[0]["to_file"].as_bool(), bereit[0]["missing"].clone()),
        (Some(false), json!([]))
    );
    i.ende().await;
}

/// Who files a Voranmeldung: a Kleinunternehmer with only own turnover does not; once the
/// Journal holds tax he owes as recipient of a service (§ 13b), he does.
#[tokio::test]
async fn slow_a_kleinunternehmer_files_a_voranmeldung_only_with_tax_he_owes_as_recipient() {
    let i = start(false).await;
    let (t, m) = i.gmbh("klein@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "kleinunternehmer": true }),
    )
    .await;
    let r = i.q(&t, &m, "mandant.readiness", json!({})).await;
    assert_eq!(
        (r[0]["to_file"].as_bool(), r[0]["missing"].clone()),
        (Some(false), json!([]))
    );
    assert!(r[0]["reason"].as_str().unwrap().contains("Kleinunternehmer"));
    let b = i.beleg(&t, &m, "Cloud EU").await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": {
        "issuer": "Cloud Muster SARL", "belegdatum": "2026-03-03", "leistungsdatum": "2026-02-28",
        "rows": [{ "category": "software_eu", "netto": "100.00", "steuersatz": "19" }] } }),
    )
    .await;
    let r = i.q(&t, &m, "mandant.readiness", json!({})).await;
    assert_eq!(r[0]["to_file"], true, "{r}");
    assert!(r[0]["reason"].as_str().unwrap().contains("13b"));
    // He owes the § 13b tax without deduction, and a Vorsteuer key is refused (§ 15 Abs. 2 UStG).
    let j = i.q(&t, &m, "journal.list", json!({})).await;
    let rollen: Vec<_> = j["rows"][0]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["role"].clone())
        .collect();
    assert!(
        rollen.contains(&json!("nicht_abziehbar")) && !rollen.contains(&json!("vorsteuer")),
        "{rollen:?}"
    );
    let b = i.beleg(&t, &m, "Telefon").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "belegdaten": {
            "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rows": [{ "category": "telefon_internet", "netto": "100.00", "steuersatz": "19" }] } }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Kleinunternehmer"), "{r}");
    i.ende().await;
}

/// What the capture cannot decide from its input is refused with the norm, never assigned to a
/// guessed period: tax above the legal amount, an Anzahlung, a refund, a revenue under
/// Istversteuerung, § 13b without a Leistungsdatum; a key whose period no source settles books
/// without a deciding day and warns.
#[tokio::test]
async fn the_capture_refuses_what_it_cannot_decide_and_names_the_norm() {
    let i = start(false).await;
    let (t, m) = i.gmbh("regeln@example.com").await;
    let zeile = |kategorie: &str, extra: Value| {
        let mut z = json!({ "category": kategorie, "netto": "100.00", "steuersatz": "19" });
        z.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        z
    };
    let mut faelle = vec![
        (
            "vorsteuer_zu_hoch",
            json!({ "belegdaten": { "leistungsdatum": "2026-04-01",
            "rows": [zeile("telefon_internet", json!({ "steuer": "20.00" }))] } }),
            "§ 15 Abs. 1 Satz 1 Nr. 1",
        ),
        (
            "anzahlung",
            json!({ "paid": "bank", "belegdaten": { "leistungsdatum": "2026-05-01",
            "rows": [zeile("erloes_inland_19", json!({}))] } }),
            "Anzahlung",
        ),
        (
            "erstattung",
            json!({ "refund": true, "belegdaten": { "leistungsdatum": "2026-04-01",
            "rows": [zeile("telefon_internet", json!({}))] } }),
            "§ 17 Abs. 1 Satz 8",
        ),
        (
            "ohne_leistungsdatum",
            json!({ "eigenbeleg": { "rationale": "Rechnung fehlt", "empfaenger": "Cloud SARL", "zweck": "Hosting" },
            "belegdaten": { "rows": [zeile("software_eu", json!({}))] } }),
            // The field in words, never its key (UI check).
            "kein Tag der Leistung",
        ),
    ];
    for (name, mut e, norm) in faelle.drain(..) {
        if e.get("eigenbeleg").is_none() {
            e["beleg_id"] = i.beleg(&t, &m, name).await["beleg_id"].clone();
        }
        e["belegdaten"]["belegdatum"] = json!("2026-04-01");
        let (s, r) = i.cmd(&t, &m, "buchung.record", e).await;
        assert_eq!(s, 422, "{name}: {r}");
        assert!(r["detail"].as_str().unwrap().contains(norm), "{name}: {r}");
        assert!(!r["next_step"].as_str().unwrap().is_empty(), "{name}");
    }
    // Two lines at 19 percent on one invoice: the tax of their sum, 20.06 x 19 % = 3.81, not
    // 1.91 + 1.91 per line (Abschnitt 14.5 Abs. 20 UStAE).
    let b = i.beleg(&t, &m, "Zwei Zeilen").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": {
            "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01", "brutto": "23.87",
            "issuer": "Muster Markt", "issuer_postal_address": "Marktplatz 1, 12345 Musterstadt", "leistung": "Büromaterial und Prepaid-Guthaben", "rows": [
                { "category": "buerobedarf", "netto": "10.03", "steuersatz": "19" },
                { "category": "telefon_internet", "netto": "10.03", "steuersatz": "19" }] } }),
        )
        .await;
    assert!(codes(&r).is_empty(), "{r}");
    let g = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    let vorsteuer: Vec<_> = g["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["role"] == "vorsteuer")
        .map(|z| z["amount"].clone())
        .collect();
    assert_eq!(vorsteuer, [json!("1.91"), json!("1.90")]);
    let b = i.beleg(&t, &m, "Drittland").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": {
            "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rows": [{ "category": "erloes_drittland_unternehmer", "netto": "100.00" }] } }),
        )
        .await;
    // Kz 45 by the Leistungsausführung (ADR 0039): booked without a warning.
    assert!(codes(&r).is_empty(), "{r}");
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "ist" }),
    )
    .await;
    let b = i.beleg(&t, &m, "Ist").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": {
            "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rows": [zeile("erloes_inland_19", json!({}))] } }),
        )
        .await;
    assert_eq!(
        s, 200,
        "Books 2: taxed revenue under Ist is booked, due at payment: {r}"
    );
    // Non-taxable own turnover without a period rule for Ist (Kz 45): refused; Kz 21 and 41 follow
    // § 18b UStG under Ist too and are booked (cases ustva-ist-007, ustva-ist-008).
    let b = i.beleg(&t, &m, "Ist frei").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": {
            "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rows": [{ "category": "erloes_drittland_unternehmer", "netto": "100.00" }] } }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Istversteuerung"), "{r}");
    i.ende().await;
}

/// Filing 1 (#114), Fristen: computed on read from master data with valid-from dates and the
/// clock. A change of the Voranmeldungszeitraum changes only the Fristen from its date; without
/// the Land of the Finanzamt every Frist is marked; Dauerfristverlängerung moves the Frist.
#[tokio::test]
async fn slow_fristen_follow_master_data_valid_on_the_period_and_the_clock() {
    let i = start(false).await;
    let (t, m) = i.gmbh("fristen@example.com").await;
    let ab = |p: Value| i.ok(&t, &m, "master_data.set_from", p);
    ab(json!({ "valid_from": "2026-01-01", "voranmeldungszeitraum": "monat" })).await;
    let fristen = |jahr: i32| i.q(&t, &m, "frist.list", json!({ "year": jahr }));
    let r2026 = fristen(2026).await;
    let f = r2026["fristen"].as_array().unwrap();
    // api-run H8: twelve Voranmeldungen, then the yearly returns of a GmbH for 2026, seven months
    // after the year, 31.07.2027 a Saturday (§ 149 Abs. 2 Satz 1, § 108 Abs. 3 AO; kb
    // jahresabschluss/umsatzsteuererklaerung-jahr.md, "Pflicht und Frist").
    let jahr: Vec<(&str, &str)> = f
        .iter()
        // The hint on a missing Vorauszahlungsbescheid is verwaltung.rs's (vw-zahl-018).
        .filter(|f| {
            !matches!(
                f["meldungsart"].as_str(),
                Some("umsatzsteuer_voranmeldung" | "vorauszahlungsbescheid")
            )
        })
        .map(|f| (f["meldungsart"].as_str().unwrap(), f["due_on"].as_str().unwrap()))
        .collect();
    assert_eq!(
        jahr,
        [
            // The year-end 2025 (rule data from 2025, #193) falls into 2026.
            ("transparenzregister", "2026-08-31"),
            ("feststellung", "2026-08-31"),
            ("offenlegung", "2026-12-31"),
            ("umsatzsteuererklaerung", "2027-08-02"),
            ("koerperschaftsteuererklaerung", "2027-08-02"),
            ("gewerbesteuererklaerung", "2027-08-02")
        ]
    );
    // 18 plus the two hints on a missing Vorauszahlungsbescheid (Körperschaft- and Gewerbesteuer).
    assert_eq!(f.len(), 20);
    // The Fristen of the year-end are no Fristen of the Finanzamt.
    assert!(
        f.iter()
            .filter(|f| !matches!(
                f["meldungsart"].as_str(),
                Some("transparenzregister" | "feststellung" | "offenlegung")
            ))
            .all(|f| f["feiertagspruefung"] == "ohne_feiertagspruefung")
    );
    // Today is 2026-04-02: February ended on 10.03.2026, March ends on 10.04.2026.
    assert_eq!(
        (f[1]["lage"].as_str(), f[1]["folge"].is_string()),
        (Some("abgelaufen"), true)
    );
    assert_eq!(
        (f[2]["due_on"].as_str(), f[2]["lage"].as_str()),
        (Some("2026-04-10"), Some("offen"))
    );

    ab(json!({ "valid_from": "2026-01-01", "finanzamt_land": "NW" })).await;
    ab(json!({ "valid_from": "2026-07-01", "voranmeldungszeitraum": "quartal" })).await;
    // The Antrag (filed elsewhere) sets the Dauerfristverlängerung, never a setting (#134).
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2027-01-01", "dauerfristverlaengerung": true }),
        )
        .await;
    assert_eq!((st, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ok(
        &t,
        &m,
        "dauerfristverlaengerung.record_external",
        json!({ "year": 2027, "transmitted_on": "2026-04-01", "transferticket": "et-dfv" }),
    )
    .await;
    let neu = fristen(2026).await;
    let enden = |r: &Value| -> Vec<Value> {
        r["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["meldungsart"] == "umsatzsteuer_voranmeldung")
            .map(|f| f["due_on"].clone())
            .collect()
    };
    let mut soll = enden(&r2026)[..6].to_vec();
    soll.extend([json!("2026-10-12"), json!("2027-01-11")]);
    assert_eq!(enden(&neu), soll, "the months before 2026-07-01 keep their Fristen");
    assert!(
        neu["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["meldungsart"] == "umsatzsteuer_voranmeldung")
            .all(|f| f["feiertagspruefung"] == "landesfeiertage")
    );
    let r2027 = fristen(2027).await;
    let q: Vec<_> = r2027["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["meldungsart"] == "umsatzsteuer_voranmeldung")
        .map(|f| {
            (
                f["period"]["kennung"].as_str().unwrap().to_string(),
                f["due_on"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    // kb fristen/feiertage-und-fristverschiebung.md, "Anwendung", column with DFV.
    assert_eq!(
        q,
        [
            ("2027-Q1", "2027-05-10"),
            ("2027-Q2", "2027-08-10"),
            ("2027-Q3", "2027-11-10"),
            ("2027-Q4", "2028-02-10")
        ]
        .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    let g = i.q(&t, &m, "master_data.valid", json!({ "date": "2027-01-01" })).await;
    assert_eq!(
        (g["dauerfristverlaengerung"].as_bool(), g["finanzamt_land"].as_str()),
        (Some(true), Some("NW"))
    );
    assert_eq!(
        (&g["fiscal_year"], &g["previous_fiscal_year"]),
        (
            &json!({ "start": "2027-01-01", "end": "2027-12-31" }),
            &json!({ "start": "2026-01-01", "end": "2026-12-31" })
        )
    );
    let (s, r) = i.query(&t, &m, "frist.list", json!({ "year": 2025 })).await;
    assert_eq!(s, 200, "no period in 2025 without master data: {r}");
    i.ende().await;
}

/// R6: a § 13b Kategorie of the manual capture (an EU and a third-country provider, kb
/// umsatzsteuer/reverse-charge-eingangsleistungen.md) posts reverse charge: what is paid is the
/// net amount, the tax stands on both sides (owed and Vorsteuer), never as a domestic expense.
#[tokio::test]
async fn slow_a_13b_kategorie_of_the_manual_capture_posts_reverse_charge() {
    let i = start(false).await;
    let (t, m) = i.gmbh("rc@example.com").await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    for kategorie in ["werbung_eu", "werbung_drittland"] {
        let b = i.beleg(&t, &m, kategorie).await;
        let r = i
            .ok(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
                "issuer": "Muster Ads Ltd", "belegdatum": "2026-03-03", "leistungsdatum": "2026-03-01",
                "rechnung_erhalten_am": "2026-03-03",
                "rows": [{ "category": kategorie, "netto": "100.00", "steuersatz": "19" }] } }),
            )
            .await;
        let bu = i
            .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
            .await;
        let zeilen = bu["rows"].as_array().unwrap();
        let summe = |f: &dyn Fn(&Value) -> bool| -> decuma_core::Betrag {
            zeilen
                .iter()
                .filter(|z| f(z))
                .map(|z| z["amount"].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap())
                .sum()
        };
        let neunzehn: decuma_core::Betrag = "19.00".parse().unwrap();
        assert_eq!(
            summe(&|z| z["role"] == "steuer" && z["side"] == "credit"),
            neunzehn,
            "{kategorie}: {bu}"
        );
        assert_eq!(
            summe(&|z| z["role"] == "vorsteuer" && z["side"] == "debit"),
            neunzehn,
            "{kategorie}: {bu}"
        );
        assert_eq!(
            summe(&|z| z["role"].is_null() && z["side"] == "credit"),
            "100.00".parse::<decuma_core::Betrag>().unwrap(),
            "{kategorie}: gross equals net: {bu}"
        );
    }
    i.ende().await;
}

/// The lists behind the Eingang and the Belege and the readiness of the Jahresabschluss: Kategorie
/// and Quelle per Vorgang; a booked Beleg read without a gross amount shows what its Buchung moves
/// and whether it is paid; a GmbH without Registergericht and Registernummer is told that the
/// Jahresabschluss needs them (§ 264 Abs. 1a HGB).
#[tokio::test]
async fn slow_lists_show_kategorie_source_gross_and_payment_and_the_jahresabschluss_its_register() {
    let i = start(false).await;
    let (t, m) = i.gmbh("listen@example.com").await;
    let netto = |b: &Value, bezahlt: &str| {
        json!({ "beleg_id": b["beleg_id"], "paid": bezahlt, "belegdaten": {
            "belegart": "rechnung", "issuer": "Papier Muster KG", "belegdatum": "2026-03-10",
            "leistungsdatum": "2026-03-09", "rechnung_erhalten_am": "2026-03-10",
            "rows": [{ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19" }] } })
    };
    let a = i.beleg(&t, &m, "Per Bank bezahlt").await;
    let b = i.beleg(&t, &m, "Noch offen").await;
    i.ok(&t, &m, "buchung.record", netto(&a, "bank")).await;
    i.ok(&t, &m, "buchung.record", netto(&b, "noch_offen")).await;
    let l = i.q(&t, &m, "beleg.list", json!({ "sorting": "number" })).await;
    let z = |n: usize| (l["rows"][n]["amount_posted"].as_str(), l["rows"][n]["payment"].as_str());
    assert_eq!(
        (z(0), z(1)),
        ((Some("119.00"), Some("bezahlt")), (Some("119.00"), Some("offen"))),
        "{l}"
    );
    // An invoice the Mandant wrote is no Eingangsrechnung.
    let c = i.beleg(&t, &m, "Eigene Rechnung").await;
    let mut aus = netto(&c, "noch_offen");
    aus["belegdaten"]["rows"][0]["category"] = json!("erloes_inland_19");
    i.ok(&t, &m, "buchung.record", aus).await;
    let er = i.q(&t, &m, "incoming_invoice.list", json!({})).await;
    let mut zahlung: Vec<_> = er["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["payment"].as_str().unwrap())
        .collect();
    zahlung.sort();
    assert_eq!(zahlung, ["bezahlt", "offen"], "{er}");
    let e = i.q(&t, &m, "inbox.list", json!({})).await;
    let mut k: Vec<_> = e["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| (z["category"].as_str().unwrap(), z["quelle"].as_str().unwrap()))
        .collect();
    k.sort();
    assert_eq!(
        k,
        [
            ("buerobedarf", "api"),
            ("buerobedarf", "api"),
            ("erloes_inland_19", "api")
        ]
    );
    let felder = |r: &Value| {
        r[1]["missing"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["feld"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let r = i.q(&t, &m, "mandant.readiness", json!({})).await;
    assert_eq!(
        (r[1]["meldung"].as_str(), felder(&r)),
        (
            Some("jahresabschluss"),
            vec!["registergericht".to_string(), "registernummer".into()]
        ),
        "{r}"
    );
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "registergericht": "Amtsgericht Musterstadt", "registernummer": "HRB 12345" }),
    )
    .await;
    let r = i.q(&t, &m, "mandant.readiness", json!({})).await;
    assert_eq!(r[1]["ready"], true, "{r}");
    i.ende().await;
}

/// A Verbindlichkeit booked by hand without Belegdaten is a row of the Eingangsrechnungen, marked,
/// so the open rest of the list equals what the Offene Posten count as still to pay; its
/// Belegdaten are completed without a Korrektur (nothing in the Journal changes).
#[tokio::test]
async fn slow_verbindlichkeit_without_belegdaten_is_listed_and_completed_without_a_korrektur() {
    let i = start(false).await;
    let (t, m) = i.gmbh("ohnedaten@example.com").await;
    let b = i.beleg(&t, &m, "Von Hand gebucht").await;
    let bu = i
        .ok(&t, &m, "buchung.post", json!({ "date": "2026-03-12", "text": "Material von Hand", "belege": [b["beleg_id"]],
            "rows": [{ "konto": "5200", "side": "debit", "amount": "300.00" }, { "konto": "3300", "side": "credit", "amount": "300.00" }] }))
        .await;
    let l = i.q(&t, &m, "incoming_invoice.list", json!({})).await;
    let op = i
        .q(
            &t,
            &m,
            "open_item.list",
            json!({ "filter": { "state": ["offen", "guthaben"] } }),
        )
        .await;
    let zeilen = l["rows"].as_array().unwrap();
    let rest: decuma_core::Betrag = zeilen
        .iter()
        .filter_map(|z| z["remainder"].as_str())
        .map(|r| r.parse::<decuma_core::Betrag>().unwrap())
        .sum();
    assert_eq!(
        rest,
        op["summe_verbindlichkeiten"].as_str().unwrap().parse().unwrap(),
        "{l}"
    );
    assert_eq!(
        (zeilen.len(), &zeilen[0]["ohne_belegdaten"], &zeilen[0]["buchungstext"]),
        (1, &json!(true), &json!("Material von Hand")),
        "{l}"
    );

    let k = i
        .ok(&t, &m, "beleg_data.correct", json!({ "beleg_id": b["beleg_id"], "belegdaten": { "belegart": "rechnung", "issuer": "Material Muster KG", "belegdatum": "2026-03-10" } }))
        .await;
    assert!(k["storno_id"].is_null() && k["buchung_id"].is_null(), "{k}");
    let l = i.q(&t, &m, "incoming_invoice.list", json!({})).await;
    assert_eq!(
        (
            &l["rows"][0]["supplier"],
            &l["rows"][0]["ohne_belegdaten"],
            &l["rows"][0]["buchung_id"]
        ),
        (&json!("Material Muster KG"), &json!(false), &bu["buchung_id"]),
        "{l}"
    );
    i.ende().await;
}

/// #239: a picture below the quality limits gets "Bitte neu aufnehmen" with why, and the reading
/// port is never asked for it: not at the delivery, not when stored unread anyway, not on
/// `beleg.read_again`. A good picture reaches the port as its prepared copy (content hash).
#[tokio::test]
async fn a_picture_below_the_quality_limits_never_reaches_the_reading_port() {
    use decuma_belege::synthetic::Capture;
    let i = start(true).await;
    let (t, m) = i.gmbh("aufnahme@example.com").await;
    let unscharf = Capture {
        blur: 6.0,
        ..Default::default()
    }
    .bytes();
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&unscharf));
    let felder = json!({ "aussteller": { "wert": "Muster GmbH", "zustand": "gelesen" } });
    i.fake.setzen(&hash, felder.clone());
    let (s, d) = i.hochladen(&t, &m, unscharf, "image/jpeg").await;
    assert_eq!(
        (s, d["quality"]["accepted"].clone(), d["quality"]["problem"].clone()),
        (200, json!(false), json!("blurred")),
        "{d}"
    );
    let (s, r) = i.cmd(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(
        r["detail"]
            .as_str()
            .unwrap()
            .starts_with("Bitte neu aufnehmen: Das Bild ist unscharf"),
        "{r}"
    );
    assert_eq!(r["retry_payload"], json!({ "skip_quality_check": true }), "{r}");
    let b = i
        .ok(
            &t,
            &m,
            "beleg.deliver",
            json!({ "pages": [d["hash"]], "skip_quality_check": true }),
        )
        .await;
    assert_eq!(
        (b["belegdaten"].clone(), codes(&b)),
        (Value::Null, vec!["retake".to_string()]),
        "{b}"
    );
    let (_, again) = i
        .cmd(&t, &m, "beleg.read_again", json!({ "beleg_id": b["beleg_id"] }))
        .await;
    assert_eq!(codes(&again), ["retake"], "{again}");
    assert_eq!(i.fake.calls(), 0, "the reading port was asked");

    let gut = Capture {
        angle: 5.0,
        ..Default::default()
    }
    .bytes();
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&gut));
    i.fake.setzen(&hash, felder);
    let (_, d) = i.hochladen(&t, &m, gut, "image/jpeg").await;
    assert_eq!(d["quality"]["accepted"], true, "{d}");
    assert_ne!(d["content_hash"], d["hash"]);
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    assert_eq!(b["belegdaten"]["felder"]["aussteller"]["wert"], "Muster GmbH", "{b}");
    assert_eq!(i.fake.calls(), 1);
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(g["pages"][0]["content_hash"], d["content_hash"]);
    let (_, f) = i.query(&t, &m, "file.get", json!({ "hash": d["content_hash"] })).await;
    assert_eq!(f["media_type"], "image/jpeg", "the prepared copy is stored");
    i.ende().await;
}

/// #239: the same bytes delivered twice give the same content hash, and the second delivery is
/// marked as known.
#[tokio::test]
async fn the_same_bytes_twice_have_the_same_content_hash_and_are_known() {
    let i = start(false).await;
    let (t, m) = i.gmbh("bekannt@example.com").await;
    let bytes = decuma_belege::synthetic::Capture {
        angle: -3.0,
        ..Default::default()
    }
    .bytes();
    let (_, a) = i.hochladen(&t, &m, bytes.clone(), "image/jpeg").await;
    let (_, b) = i.hochladen(&t, &m, bytes, "image/jpeg").await;
    assert_eq!(a["content_hash"], b["content_hash"]);
    let erst = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [a["hash"]] })).await;
    let zweit = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [b["hash"]] })).await;
    assert_eq!(
        (erst["known"].clone(), zweit["known"].clone()),
        (json!(false), json!(true))
    );
    i.ende().await;
}

// ---------- the outcome of a reading and the checks of every reading ----------

/// Delivers a synthetic PDF whose reading the fake answers with `felder` and `outcome`.
async fn gelesen_mit(i: &I, t: &str, m: &str, text: &str, felder: Option<Value>, outcome: Value) -> Value {
    let bytes = pdf(text);
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    if let Some(f) = felder {
        i.fake.setzen(&hash, f);
    }
    i.fake.outcome(&hash, serde_json::from_value(outcome).unwrap());
    let (_, d) = i.hochladen(t, m, bytes, "application/pdf").await;
    i.ok(t, m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await
}

fn g(wert: &str) -> Value {
    json!({ "wert": wert, "zustand": "gelesen" })
}

/// Belegdaten of a stationery invoice of 119.00; `kategorie` on its line when given.
fn rechnung(aussteller: &str, kategorie: Option<&str>, steuer: &str) -> Value {
    let mut z = json!({ "netto": g("100.00"), "steuersatz": g("19"), "steuer": g(steuer), "brutto": g("119.00") });
    if let Some(k) = kategorie {
        z["kategorie"] = g(k);
    }
    json!({ "belegart": g("rechnung"), "aussteller": g(aussteller), "belegdatum": g("2026-03-10"),
            "leistungsdatum": g("2026-03-09"), "rechnungsnummer": g("R-1"), "brutto": g("119.00"), "zeilen": [z] })
}

async fn bereit(i: &I, beleg: &Value) -> i64 {
    sqlx::query_scalar("select count(*) from event where type = 'case.ready' and payload->>'beleg_id' = $1")
        .bind(beleg["beleg_id"].as_str().unwrap())
        .fetch_one(&mut i.admin().await)
        .await
        .unwrap()
}

/// A Vorschlag over a Belegdatum read in doubt carries no day: confirming it as proposed books
/// nothing and asks for a look at the Beleg, until the person sends the day (kb buchfuehrung/
/// belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht festlegt"; Abschnitt
/// 15.2a Abs. 1a Satz 11 UStAE).
#[tokio::test]
async fn slow_confirming_a_vorschlag_over_a_doubtful_date_books_nothing() {
    let i = start(true).await;
    let (t, m) = i.gmbh("zweifel-datum@example.com").await;
    let mut f = rechnung("Papier Muster KG", None, "19.00");
    f["belegdatum"] = json!({ "wert": "2026-03-25", "zustand": "bitte_pruefen" });
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "zd1",
        Some(f),
        json!({
        "outcome": "question", "kind": "category", "field": "zeilen[0].kategorie", "proposed": "buerobedarf",
        "options": [{ "key": "buerobedarf", "text_de": "Bürobedarf", "text_en": "Office supplies" }] }),
    )
    .await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    i.ok(
        &t,
        &m,
        "question.answer",
        // Beside the date question, created in the same step: found by its option, not its place.
        json!({ "question_id": v["questions"].as_array().unwrap().iter().find(|q| q.to_string().contains("buerobedarf")).unwrap()["question_id"], "answer": "buerobedarf" }),
    )
    .await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let mut e = v["proposal"]["erfassung"].clone();
    assert!(
        e["belegdaten"]["rows"][0]["category"] == "buerobedarf" && e["belegdaten"]["belegdatum"].is_null(),
        "{v}"
    );
    e["paid"] = json!("noch_offen");
    let (s, r) = i.cmd(&t, &m, "buchung.record", e.clone()).await;
    assert!(
        s == 422 && r.to_string().contains("braucht einen Blick auf den Beleg"),
        "{s} {r}"
    );
    let n: i64 = sqlx::query_scalar("select count(*) from buchung_beleg where beleg_id = $1::uuid")
        .bind(b["beleg_id"].as_str().unwrap())
        .fetch_one(&mut i.admin().await)
        .await
        .unwrap();
    assert_eq!(n, 0, "nothing booked");
    // The day the person checked on the Beleg books (with the day it came in, March).
    e["belegdaten"]["belegdatum"] = json!("2026-03-25");
    e["belegdaten"]["rechnung_erhalten_am"] = json!("2026-03-26");
    i.ok(&t, &m, "buchung.record", e).await;
    i.ende().await;
}

/// A Kleinunternehmer's invoice whose day of the supply lies far from the Belegdatum: without tax
/// from the Beleg it is not asked, but it stays for a look (a check's doubt is no reading that can be
/// assumed; kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht
/// festlegt", Nummer 7).
#[tokio::test]
async fn slow_a_far_supply_date_without_tax_stays_for_a_look() {
    let i = start(true).await;
    let (t, m) = i.gmbh("weit-weg@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2024-01-01", "kleinunternehmer": true }),
    )
    .await;
    let mut f = rechnung("Papier Muster KG", Some("buerobedarf"), "19.00");
    f["leistungsdatum"] = g("2024-12-02");
    let b = gelesen_mit(&i, &t, &m, "ww1", Some(f), json!({ "outcome": "filled" })).await;
    assert!(
        !codes(&b).contains(&"date_reading_settled".to_string())
            && b["belegdaten"]["felder"]["leistungsdatum"]["zustand"] == "bitte_pruefen",
        "{b}"
    );
    i.ende().await;
}

/// An own invoice whose Belegdatum reads two ways in two periods: the tax is the Mandant's own, so
/// the date is asked and the Voranmeldung of the earlier reading held until the answer (kb
/// buchfuehrung/belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht festlegt",
/// Nummer 5: "eigene Rechnung").
#[tokio::test]
async fn slow_an_own_invoice_read_two_ways_holds_the_earlier_voranmeldung() {
    let i = start(true).await;
    let (t, m) = i.gmbh("eigene-lesart@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat" }),
    )
    .await;
    let mut f = rechnung("Muster GmbH", None, "19.00");
    f["leistungsdatum"] = Value::Null;
    f["belegdatum"] = json!({ "wert": "2026-03-02", "zustand": "bitte_pruefen" });
    let b = gelesen_mit(&i, &t, &m, "el1", Some(f), json!({ "outcome": "filled" })).await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert!(
        v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["state"] == "offen" && q["question"] == "An welchem Tag wurde der Beleg ausgestellt?"),
        "{v}"
    );
    let va = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-02" })).await;
    assert!(va.to_string().contains("date_reading_open"), "{va}");
    i.ende().await;
}

/// A reading question becomes one Rückfrage of the case (no `case.ready` yet); answering it with
/// an option, or with typed text, writes the field as the person's record and continues the case.
#[tokio::test]
async fn slow_a_reading_question_is_answered_and_the_case_continues() {
    let i = start(true).await;
    let (t, m) = i.gmbh("frage@example.com").await;
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "q1",
        Some(rechnung("Papier Muster KG", None, "19.00")),
        json!({
        "outcome": "question", "kind": "category", "field": "zeilen[0].kategorie", "proposed": "buerobedarf",
        "options": [{ "key": "buerobedarf", "text_de": "Bürobedarf", "text_en": "Office supplies" }] }),
    )
    .await;
    assert_eq!(b["state"], "rueckfrage", "{b}");
    assert_eq!(bereit(&i, &b).await, 0);
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let q = &v["questions"][0];
    assert_eq!(
        (q["kind"].as_str(), q["question"].as_str()),
        (Some("reading_question"), Some("Wofür war diese Ausgabe?"))
    );
    assert_eq!(
        (q["antworten"][0]["text"].as_str(), q["proposed_answer"].as_str()),
        (Some("Bürobedarf"), Some("buerobedarf"))
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "irgendwas" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "buerobedarf" }),
        )
        .await;
    assert_eq!(a["state"], "vorgeschlagen", "{a}");
    assert_eq!(bereit(&i, &b).await, 1);
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"], "buerobedarf",
        "{v}"
    );
    assert_eq!(v["belege"][0]["belegdaten"]["quelle"], "person");
    // Typed in: what the law wants in words.
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "q2",
        Some(rechnung("Gasthaus Muster", Some("bewirtung"), "19.00")),
        json!({
        "outcome": "question", "kind": "hospitality", "field": "leistung", "free_text": true }),
    )
    .await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert_eq!(v["questions"][0]["free_text"], true);
    i.ok(&t, &m, "question.answer", json!({ "question_id": v["questions"][0]["question_id"], "answer": "Mittagessen mit der Beispiel AG, Anlass Angebot" })).await;
    let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(
        d["belegdaten"]["felder"]["leistung"]["wert"],
        "Mittagessen mit der Beispiel AG, Anlass Angebot"
    );
    i.ende().await;
}

/// The reading port knows the Mandant (#132 point 7): a Kleinunternehmer's proposal books the
/// tax shown as part of the expense (VST_KEINE, § 15 Abs. 2 Satz 1 Nr. 1, § 19 Abs. 1 UStG).
#[tokio::test]
async fn slow_the_reader_knows_the_mandant_and_a_kleinunternehmer_gets_no_vorsteuer() {
    let i = start(true).await;
    let (t, m) = i.gmbh("ku-lesen@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "kleinunternehmer": true }),
    )
    .await;
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "ku1",
        Some(rechnung("Papier Muster KG", Some("buerobedarf"), "19.00")),
        json!({ "outcome": "filled" }),
    )
    .await;
    let c = i.fake.last_context().expect("the port got the context");
    assert!(c.kleinunternehmer && !c.names.is_empty(), "{c:?}");
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let z = &v["proposal"]["erfassung"]["belegdaten"]["rows"][0];
    assert_eq!(
        (z["steuerschluessel"].as_str(), z["brutto"].as_str()),
        (Some("VST_KEINE"), Some("119.00")),
        "{v}"
    );
    i.ende().await;
}

/// The time of a supply whose tax the recipient owes, answered by a person, holds for the issuer's
/// later Belege until revoked (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rechnung ohne
/// Leistungszeitpunkt", Nummer 3); credit counts with the last day of its month, or is no supply.
#[tokio::test]
async fn slow_a_person_answers_once_per_issuer_until_revoked() {
    let i = start(true).await;
    let (t, m) = i.gmbh("aussteller@example.com").await;
    let deliver = async |nr: &str, issuer: &str| {
        let f = json!({ "belegart": g("rechnung"), "aussteller": g(issuer), "belegdatum": g("2026-03-10"),
            "rechnungsnummer": g(nr), "brutto": g("80.00"),
            "zeilen": [{ "netto": g("80.00"), "brutto": g("80.00"), "kategorie": g("software_eu") }] });
        let b = gelesen_mit(&i, &t, &m, nr, Some(f), json!({ "outcome": "filled" })).await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
        let open: Vec<Value> = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|q| q["kind"] == "reading_question")
            .cloned()
            .collect();
        (
            open,
            d["belegdaten"]["felder"]["leistungsdatum"]["wert"].clone(),
            v["proposal"].clone(),
        )
    };
    let answer = async |q: &Value, code: &str, inputs: Value| {
        i.ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": code, "inputs": inputs }),
        )
        .await
    };
    let (q, _, _) = deliver("W-1", "Wolke Muster Ltd").await;
    assert_eq!(q.len(), 1, "{q:?}");
    answer(
        &q[0],
        "supplied_in_invoice_month",
        json!({ "leistungsdatum": "2026-03-10" }),
    )
    .await;
    let (q, day, _) = deliver("W-2", "Wolke Muster Ltd.").await;
    assert!(q.is_empty() && day == "2026-03-10", "{q:?} {day}");
    let l = i.q(&t, &m, "issuer_answer.list", json!({})).await;
    assert_eq!(
        (l["rows"].as_array().unwrap().len(), l["rows"][0]["answer"].as_str()),
        (1, Some("supplied_in_invoice_month")),
        "{l}"
    );
    i.ok(
        &t,
        &m,
        "issuer_answer.revoke",
        json!({ "question_id": l["rows"][0]["question_id"] }),
    )
    .await;
    let (q, day, _) = deliver("W-3", "Wolke Muster Ltd").await;
    assert!(q.len() == 1 && day.is_null(), "{q:?} {day}");
    // Another USt-IdNr. under the same name, and another Kategorie, are asked (Nummer 3a).
    answer(
        &q[0],
        "supplied_in_invoice_month",
        json!({ "leistungsdatum": "2026-03-10" }),
    )
    .await;
    for (nr, change) in [
        ("W-4", json!({ "issuer_ust_idnr": g("IE9999999XX") })), // leakguard: allow
        (
            "W-5",
            json!({ "zeilen": [{ "netto": g("80.00"), "brutto": g("80.00"), "kategorie": g("werbung_eu") }] }),
        ),
        ("W-6", json!({})),
    ] {
        let mut f = json!({ "belegart": g("rechnung"), "aussteller": g("Wolke Muster Ltd"), "belegdatum": g("2026-03-10"),
            "rechnungsnummer": g(nr), "brutto": g("80.00"),
            "zeilen": [{ "netto": g("80.00"), "brutto": g("80.00"), "kategorie": g("software_eu") }] });
        for (k, v) in change.as_object().unwrap() {
            f[k] = v.clone();
        }
        let b = gelesen_mit(&i, &t, &m, nr, Some(f), json!({ "outcome": "filled" })).await;
        let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
        let f = &d["belegdaten"]["felder"];
        assert_eq!(f["issuer_answer"].is_object(), nr == "W-6", "{nr}: {f}");
        assert_eq!(f["leistungsdatum"].is_object(), nr == "W-6", "{nr}: {f}");
    }
    // Credit: own services count with the month of the credit; any other use is no supply.
    let (q, _, _) = deliver("G-1", "Guthaben Muster AG").await;
    answer(&q[0], "prepaid_own_services", json!({ "credited_on": "2026-03-10" })).await;
    // The last day of the month is computed, never recorded as the day of the supply.
    let (q, day, proposal) = deliver("G-2", "Guthaben Muster AG").await;
    let d = &proposal["erfassung"]["belegdaten"];
    assert!(q.is_empty() && day.is_null(), "{q:?} {day}");
    assert!(d["prepaid_credit"] == true && d["leistungsdatum"].is_null(), "{d}");
    let (q, _, _) = deliver("P-1", "Plattform Muster AG").await;
    answer(&q[0], "prepaid_other", json!({})).await;
    let (q, day, proposal) = deliver("P-2", "Plattform Muster AG").await;
    assert!(
        q.is_empty() && day.is_null() && proposal.is_null(),
        "{q:?} {day} {proposal}"
    );
    i.ende().await;
}

/// An invoice above the limit without a time of the supply (kb belegfunktion-und-aufbewahrung.md,
/// "Tag der Leistung, wenn der Beleg keinen nennt", Regel 5; catalog re-eingang-025): one question
/// with three choices, the day inside "deduct" with the Belegdatum as proposal and its note; the
/// warning stays after the answer; "wait" and "without Vorsteuer" shape the Vorschlag.
#[tokio::test]
async fn slow_a_missing_supply_date_is_one_question_with_choices() {
    let i = start(true).await;
    let (t, m) = i.gmbh("leistung@example.com").await;
    let ohne_tag = |nr: &str| {
        let mut f = rechnung("Papier Muster KG", Some("buerobedarf"), "190.00");
        f["rechnungsnummer"] = g(nr);
        f["zeilen"][0]["netto"] = g("1000.00");
        f["zeilen"][0]["brutto"] = g("1190.00");
        f["brutto"] = g("1190.00");
        f.as_object_mut().unwrap().remove("leistungsdatum");
        f
    };
    let frage = json!({ "outcome": "question", "kind": "missing_supply_date" });
    let b = gelesen_mit(&i, &t, &m, "l1", Some(ohne_tag("l1")), frage.clone()).await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let q = &v["questions"][0];
    assert_eq!(v["questions"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(
        q["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["deduct", "wait_for_amendment", "without_vorsteuer"]
    );
    assert_eq!(q["choices"][0]["inputs"][0]["proposal"], "2026-03-10");
    assert!(q["note"].as_str().unwrap().contains("Monat des Belegdatums"), "{q}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "deduct" }),
        )
        .await;
    assert_eq!(s, 422, "the day is required: {r}");
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "deduct", "inputs": { "leistungsdatum": "2026-03-10" } }),
        )
        .await;
    // 1,000.00 of Bürobedarf: an asset or not is the next question, the day stays answered.
    assert_eq!(a["state"], "rueckfrage", "{a}");
    let no_asset = async |b: &Value| {
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        let q = v["questions"].as_array().unwrap().iter();
        let q: Vec<_> = q.filter(|q| q["state"] == "offen").collect();
        assert_eq!(
            (q.len(), q[0]["kind"].as_str()),
            (1, Some("asset_or_consumption")),
            "{v}"
        );
        let a = json!({ "question_id": q[0]["question_id"], "answer": "consumption" });
        let a = i.ok(&t, &m, "question.answer", a).await;
        assert_eq!(a["state"], "vorgeschlagen", "{a}");
    };
    no_asset(&b).await;
    let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(d["belegdaten"]["felder"]["leistungsdatum"]["wert"], "2026-03-10");
    assert!(
        d["hints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "supply_date_missing"),
        "the warning stays: {d}"
    );
    for (n, antwort) in [("l2", "wait_for_amendment"), ("l3", "without_vorsteuer")] {
        let b = gelesen_mit(&i, &t, &m, n, Some(ohne_tag(n)), frage.clone()).await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        i.ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": v["questions"][0]["question_id"], "answer": antwort }),
        )
        .await;
        no_asset(&b).await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        let e = &v["proposal"]["erfassung"];
        if antwort == "wait_for_amendment" {
            assert_eq!(e["wait_for_amendment"], true, "{v}");
        } else {
            assert_eq!(e["belegdaten"]["rows"][0]["steuerschluessel"], "VST_KEINE", "{v}");
        }
        let r = i.ok(&t, &m, "buchung.record", e.clone()).await;
        assert!(r["buchung_id"].is_string(), "{antwort}: {r}");
    }
    // A reader that saw another recipient (re-eingang-018): the capture's Rückfrage with its three
    // answers; "not for us" closes the case without a Buchung.
    let mut f = ohne_tag("l4");
    f["leistungsdatum"] = g("2026-03-09");
    f["empfaenger"] = g("Erika Beispiel");
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "l4",
        Some(f),
        json!({ "outcome": "question", "kind": "other_recipient" }),
    )
    .await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let q = &v["questions"][0];
    assert_eq!(
        (q["kind"].as_str(), q["antworten"].as_array().map(Vec::len)),
        (Some("empfaenger_weicht_ab"), Some(3)),
        "{v}"
    );
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "nicht_fuer_uns" }),
        )
        .await;
    assert_eq!(a["state"], "erledigt_ohne_buchung", "{a}");
    i.ende().await;
}

/// An own brand (mandant.set_brands) spares the question about the recipient of a
/// small receipt (re-eingang-037).
#[tokio::test]
async fn slow_an_own_brand_is_a_sign_of_the_mandant() {
    let i = start(true).await;
    let (t, m) = i.gmbh("marke@example.com").await;
    i.ok(&t, &m, "mandant.set_brands", json!({ "brands": ["Musterwerk"] }))
        .await;
    for (nr, recipient, asked) in [("m1", "Musterwerk", 0), ("m2", "Erika Beispiel", 1)] {
        let mut f = rechnung("Papier Muster KG", Some("buerobedarf"), "19.00");
        f["rechnungsnummer"] = g(nr);
        f["empfaenger"] = g(recipient);
        let b = gelesen_mit(
            &i,
            &t,
            &m,
            nr,
            Some(f),
            json!({ "outcome": "question", "kind": "other_recipient" }),
        )
        .await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        let n = v["questions"].as_array().unwrap().iter();
        let n = n.filter(|q| q["kind"] == "empfaenger_weicht_ab").count();
        assert_eq!(n, asked, "{recipient}: {v}");
    }
    i.ende().await;
}

/// The time of the supply is asked when the question about the recipient falls away, and after it was
/// answered; a case whose only question is answered continues (kb umsatzsteuer/
/// rechnungsanforderungen-vorsteuer.md, "Falscher oder ungenauer Rechnungsempfänger": the one question
/// does not hide the other; re-eingang-037 Nr. 9).
#[tokio::test]
async fn slow_the_day_is_asked_when_the_recipient_is_not() {
    let i = start(true).await;
    let (t, m) = i.gmbh("tag-fehlt@example.com").await;
    i.ok(&t, &m, "mandant.set_brands", json!({ "brands": ["Musterwerk"] }))
        .await;
    let other = json!({ "outcome": "question", "kind": "other_recipient" });
    let kinds = |v: &Value| -> Vec<String> {
        v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|q| q["state"] == "offen")
            .map(|q| q["kind"].as_str().unwrap().to_string())
            .collect()
    };
    let deliver = async |nr: &str, f: Value| {
        let b = gelesen_mit(&i, &t, &m, nr, Some(f), other.clone()).await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        (b, v)
    };
    let domestic = |nr: &str, recipient: &str, day: bool| {
        let mut f = rechnung("Papier Muster KG", None, "19.00");
        f["rechnungsnummer"] = g(nr);
        f["empfaenger"] = g(recipient);
        if !day {
            f.as_object_mut().unwrap().remove("leistungsdatum");
        }
        f
    };
    // The brand shows the Mandant: nothing hides the missing day, and nothing is proposed before it.
    let (_, v) = deliver("d1", domestic("d1", "Musterwerk", false)).await;
    assert_eq!(kinds(&v), ["reading_question"], "{v}");
    assert!(
        v["proposal"].is_null() && v["questions"][0]["choices"][0]["inputs"][0]["input"] == "date",
        "{v}"
    );
    let (b, v) = deliver("d2", domestic("d2", "Musterwerk", true)).await;
    assert!(kinds(&v).is_empty(), "{v}");
    assert_eq!(bereit(&i, &b).await, 1);
    // Asked and answered without a Kategorie read: the case goes on to the decision about it.
    let (b, v) = deliver("d3", domestic("d3", "Erika Beispiel", true)).await;
    assert_eq!(kinds(&v), ["empfaenger_weicht_ab"], "{v}");
    assert_eq!(bereit(&i, &b).await, 0);
    let answer = async |v: &Value, code: &str| {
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
            json!({ "question_id": q["question_id"], "answer": code }),
        )
        .await
    };
    answer(&v, "for_us").await;
    assert_eq!(bereit(&i, &b).await, 1);
    // A tax the recipient may owe, without a time of the supply: asked without the recipient, and
    // after its answer.
    let abroad = |nr: &str, recipient: &str| {
        json!({ "belegart": g("rechnung"), "aussteller": g("Beispiel Software Ltd."), "belegdatum": g("2026-03-10"),
            "rechnungsnummer": g(nr), "brutto": g("400.00"), "empfaenger": g(recipient),
            "issuer_ust_idnr": g("IE1234567AB"), // leakguard: allow
            "zeilen": [{ "netto": g("400.00"), "brutto": g("400.00") }] })
    };
    let (_, v) = deliver("d4", abroad("d4", "Musterwerk")).await;
    assert_eq!(kinds(&v), ["reading_question"], "{v}");
    let (b, v) = deliver("d5", abroad("d5", "Erika Beispiel")).await;
    assert_eq!(kinds(&v), ["empfaenger_weicht_ab"], "{v}");
    answer(&v, "for_us").await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert_eq!(kinds(&v), ["reading_question"], "{v}");
    assert_eq!(bereit(&i, &b).await, 0);
    i.ende().await;
}

/// The own number of the master data, and of the invoice details as far as it counts (kb umsatzsteuer/
/// rechnungsanforderungen-vorsteuer.md, "Eigene USt-IdNr."): equal shows the Mandant, another one, also a
/// second one stored for the invoices, is asked about.
#[tokio::test]
async fn slow_the_own_number_of_the_invoice_details_is_a_sign_of_the_mandant() {
    let i = start(true).await;
    let (t, m) = i.gmbh("nummer@example.com").await;
    i.ok(
        &t,
        &m,
        "invoice_details.set_sender_identity",
        json!({ "ust_idnr": "DE 999 999 999" }), // leakguard: allow
    )
    .await;
    for (nr, number, asked) in [
        ("o1", "DE999999999", 0), // leakguard: allow
        ("o2", "DE111111111", 1), // leakguard: allow
        // Another number in the master data: only that one is the Mandant's, the other is like none.
        ("o3", "DE999999999", 1), // leakguard: allow
        ("o4", "DE222222222", 0), // leakguard: allow
    ] {
        if nr == "o3" {
            let c = i.fake.last_context().expect("the port got the context");
            assert_eq!(c.ust_idnr.as_deref(), Some("DE 999 999 999")); // leakguard: allow
            let r = i
                .ok(&t, &m, "master_data.set", json!({ "ust_idnr": "DE222222222" })) // leakguard: allow
                .await;
            assert!(r["warnings"].to_string().contains("own_ust_idnr_differs"), "{r}");
            let (_, g) = i.query(&t, &m, "mandant.get", json!({})).await;
            assert!(g["warnings"].to_string().contains("own_ust_idnr_differs"), "{g}");
        }
        let mut f = rechnung("Papier Muster KG", None, "19.00");
        f["rechnungsnummer"] = g(nr);
        f["brutto"] = g("1190.00");
        f["zeilen"] =
            json!([{ "netto": g("1000.00"), "steuersatz": g("19"), "steuer": g("190.00"), "brutto": g("1190.00") }]);
        f["empfaenger"] = g("Muster");
        f["recipient_ust_idnr"] = g(number);
        let b = gelesen_mit(
            &i,
            &t,
            &m,
            nr,
            Some(f),
            json!({ "outcome": "question", "kind": "other_recipient" }),
        )
        .await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        let n = v["questions"].as_array().unwrap().iter();
        let n = n.filter(|q| q["kind"] == "empfaenger_weicht_ab").count();
        assert_eq!(n, asked, "{number}: {v}");
    }
    i.ende().await;
}

/// A small receipt made out to another person asks only "was it for us?"
/// (re-eingang-037 Nr. 1); a capture that leaves out what was read takes it from the Beleg, names a
/// value it overrides, and leaves no answered question open.
#[tokio::test]
async fn slow_a_capture_completes_from_the_reading() {
    let i = start(true).await;
    let (t, m) = i.gmbh("ergaenzt@example.com").await;
    let mut f = rechnung("Papier Muster KG", None, "19.00");
    f["empfaenger"] = g("Erika Beispiel");
    f["supply_from"] = g("2026-02-10");
    f["supply_to"] = g("2026-03-09");
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "p1",
        Some(f),
        json!({ "outcome": "question", "kind": "other_recipient" }),
    )
    .await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let q = &v["questions"][0];
    let codes: Vec<&str> = q["antworten"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["code"].as_str())
        .collect();
    assert_eq!(
        (q["kind"].as_str(), codes),
        (Some("empfaenger_weicht_ab"), vec!["for_us", "nicht_fuer_uns"]),
        "{v}"
    );
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "for_us" }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
                "rechnungsnummer": "R-2", "rechnung_erhalten_am": "2026-03-10", "rows": [{ "category": "buerobedarf" }] } }),
        )
        .await;
    assert!(r["buchung_id"].is_string(), "{r}");
    let over: Vec<&Value> = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["code"] == "read_value_overridden")
        .collect();
    assert_eq!(over.len(), 1, "{r}");
    let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    let x = &d["belegdaten"]["felder"];
    assert_eq!(
        (
            &x["leistungsdatum"]["wert"],
            &x["zeilen"][0]["netto"]["wert"],
            &x["rechnungsnummer"]["wert"]
        ),
        (&json!("2026-03-09"), &json!("100.00"), &json!("R-2")),
        "{d}"
    );
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert!(
        v["questions"].as_array().unwrap().iter().all(|q| q["state"] != "offen"),
        "{v}"
    );
    i.ende().await;
}

/// A month as the time of the supply (kb belegfunktion-und-aufbewahrung.md, "Tag der Leistung", Nummer 3a;
/// catalog re-eingang-040, -042): with its year it fills the period and is kept as a month through a capture
/// that only repeats the computed day; without its year it is asked, the year is never completed silently.
#[tokio::test]
async fn slow_a_printed_month_is_kept_and_one_without_its_year_is_asked() {
    let i = start(true).await;
    let (t, m) = i.gmbh("monat@example.com").await;
    let mut f = rechnung("Papier Muster KG", Some("buerobedarf"), "19.00");
    f.as_object_mut().unwrap().remove("leistungsdatum");
    f["belegdatum"] = g("2026-03-03");
    f["supply_period"] = g("--02");
    f["supply_text"] = g("Februar");
    let b = gelesen_mit(&i, &t, &m, "m1", Some(f), json!({ "outcome": "filled" })).await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let q = &v["questions"][0];
    let input = &q["choices"][0]["inputs"][0];
    assert_eq!(
        (input["field"].as_str(), input["proposal"].as_str()),
        (Some("supply_period"), Some("2026-02")),
        "{v}"
    );
    let a = |month: &str| {
        json!({ "question_id": q["question_id"], "answer": "deduct",
            "inputs": { "supply_period": month } })
    };
    let (s, e) = i.cmd(&t, &m, "question.answer", a("Februar")).await;
    assert_eq!(s, 422, "{e}");
    i.ok(&t, &m, "question.answer", a("2026-02")).await;
    let x = async || {
        let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
        d["belegdaten"]["felder"].clone()
    };
    let kept = |x: &Value| {
        let w = |k: &str| x[k]["wert"].as_str().unwrap_or_default().to_string();
        (
            w("supply_from"),
            w("supply_to"),
            w("supply_precision"),
            w("supply_text"),
            w("leistungsdatum"),
        )
    };
    let soll: (String, String, String, String, String) = (
        "2026-02-01".into(),
        "2026-02-28".into(),
        "month".into(),
        "Februar".into(),
        "2026-02-28".into(),
    );
    assert_eq!(kept(&x().await), soll);
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "leistungsdatum": "2026-02-28", "rechnung_erhalten_am": "2026-03-10", "rows": [{ "category": "buerobedarf" }] } }),
    )
    .await;
    assert_eq!(kept(&x().await), soll);
    i.ende().await;
}

/// No Beleg: nothing written or proposed, the Rückfrage closes the case on "Stimmt"; a page to
/// capture again: unread, `retake` names the page; flags: Hinweise of the case.
#[tokio::test]
async fn slow_not_a_beleg_recapture_and_flags_are_shown_with_the_case() {
    let i = start(true).await;
    let (t, m) = i.gmbh("ausgang@example.com").await;
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "n1",
        None,
        json!({ "outcome": "not_a_beleg", "reason": "private_photo" }),
    )
    .await;
    assert_eq!(
        (codes(&b), b["belegdaten"].is_null()),
        (vec!["not_a_beleg".to_string()], true),
        "{b}"
    );
    let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(
        d["reading_outcome"],
        json!({ "outcome": "not_a_beleg", "reason": "private_photo" })
    );
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert!(
        v["questions"][0]["question"]
            .as_str()
            .unwrap()
            .contains("ein privates Foto"),
        "{v}"
    );
    let q = &v["questions"][0];
    assert_eq!(
        q["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["keep_as_attachment", "close_not_relevant", "is_a_beleg"],
        "{v}"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "close_not_relevant" }),
        )
        .await;
    assert_eq!(s, 422, "a reason is required: {r}");
    // The inputs are a list of {field, value} with a strict schema.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "close_not_relevant", "inputs": [{ "field": "reason", "wert": "Urlaubsfoto" }] }),
        )
        .await;
    assert_eq!(s, 422, "an unknown key of an input: {r}");
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": q["question_id"], "answer": "close_not_relevant", "inputs": [{ "field": "reason", "value": "Urlaubsfoto" }] }),
        )
        .await;
    assert_eq!(a["state"], "erledigt_ohne_buchung");
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "n2",
        None,
        json!({ "outcome": "recapture", "page": 1, "problem": "cut_off" }),
    )
    .await;
    assert_eq!(codes(&b), ["retake"]);
    assert!(
        b["warnings"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("Seite 1 ließ sich nicht lesen: Ein Teil des Belegs"),
        "{b}"
    );
    let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(d["can_read_again"], true);
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "n3",
        Some(rechnung("Papier Muster KG", Some("buerobedarf"), "19.00")),
        json!({
        "outcome": "flagged", "flags": [{ "code": "already_paid" }] }),
    )
    .await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert!(
        v["hints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "already_paid" && h["text"] == "Der Beleg zeigt, dass er schon bezahlt ist."),
        "{v}"
    );
    i.ende().await;
}

/// The checks without a provider: a tax that does not fit holds the case (field bitte_pruefen,
/// no `case.ready`); an invoice the Mandant issued gets no expense proposal; a small total sets
/// the kind.
#[tokio::test]
async fn slow_the_checks_hold_a_reading_that_does_not_fit() {
    let i = start(true).await;
    let (t, m) = i.gmbh("checks@example.com").await;
    let mut f = rechnung("Papier Muster KG", Some("buerobedarf"), "17.00");
    f["zeilen"][0]["brutto"] = g("117.00");
    f["brutto"] = g("117.00");
    let b = gelesen_mit(&i, &t, &m, "c1", Some(f), json!({ "outcome": "filled" })).await;
    assert!(codes(&b).contains(&"tax_mismatch".to_string()), "{b}");
    assert_eq!(
        b["belegdaten"]["felder"]["zeilen"][0]["steuer"]["zustand"],
        "bitte_pruefen"
    );
    assert_eq!((b["state"].as_str(), bereit(&i, &b).await), (Some("gelesen"), 0));
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert!(
        v["hints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "tax_mismatch"),
        "{v}"
    );
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "c2",
        Some(rechnung("Muster GmbH", Some("buerobedarf"), "19.00")),
        json!({ "outcome": "filled" }),
    )
    .await;
    // An own invoice is income (#132 point 6): the revenue Kategorie of its rate, held for the
    // person (no case.ready); the same number with other content warns.
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert_eq!(
        v["proposal"]["erfassung"]["belegdaten"]["rows"][0]["category"], "erloes_inland_19",
        "{v}"
    );
    assert_eq!(bereit(&i, &b).await, 0);
    assert!(
        v["hints"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "issuer_is_mandant")
    );
    // An own invoice without a day of the supply under Soll: asked with the Belegdatum as proposal,
    // its Voranmeldung held until the answer (re-lesen-002).
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat" }),
    )
    .await;
    let mut ohne = rechnung("Muster GmbH", None, "19.00");
    ohne["leistungsdatum"] = Value::Null;
    ohne["rechnungsnummer"] = g("R-9");
    let b9 = gelesen_mit(&i, &t, &m, "c9", Some(ohne), json!({ "outcome": "filled" })).await;
    let v9 = i.q(&t, &m, "case.get", json!({ "case_id": b9["case_id"] })).await;
    let q = v9["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["choices"].to_string().contains("confirm_supply_date"))
        .unwrap_or_else(|| panic!("{v9}"))
        .clone();
    let va = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert!(va.to_string().contains("own_supply_date_open"), "{va}");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q["question_id"], "answer": "confirm_supply_date",
        "inputs": { "leistungsdatum": "2026-02-27" } }),
    )
    .await;
    let va = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert!(!va.to_string().contains("own_supply_date_open"), "{va}");
    let v9 = i.q(&t, &m, "case.get", json!({ "case_id": b9["case_id"] })).await;
    assert_eq!(
        v9["proposal"]["erfassung"]["belegdaten"]["leistungsdatum"], "2026-02-27",
        "{v9}"
    );
    let mut f = rechnung("Muster GmbH", None, "38.00");
    f["zeilen"][0]["netto"] = g("200.00");
    f["zeilen"][0]["brutto"] = g("238.00");
    f["brutto"] = g("238.00");
    let b = gelesen_mit(&i, &t, &m, "c2b", Some(f), json!({ "outcome": "filled" })).await;
    assert!(codes(&b).contains(&"duplicate_number".to_string()), "{b}");
    let b = gelesen_mit(
        &i,
        &t,
        &m,
        "c3",
        Some(rechnung("Papier Muster KG", Some("buerobedarf"), "19.00")),
        json!({ "outcome": "filled" }),
    )
    .await;
    assert_eq!(
        b["belegdaten"]["felder"]["belegart"]["wert"], "kleinbetragsrechnung",
        "{b}"
    );
    assert!(codes(&b).contains(&"kind_by_total".to_string()));
    assert_eq!(bereit(&i, &b).await, 1);
    // A Kleinunternehmer's own invoice showing tax (kb storno-und-14c.md, b1): no
    // proposal, a neutral pointer to correct it.
    let (t2, m2) = i.gmbh("checks-ku@example.com").await;
    i.ok(
        &t2,
        &m2,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "kleinunternehmer": true }),
    )
    .await;
    let b = gelesen_mit(
        &i,
        &t2,
        &m2,
        "c4",
        Some(rechnung("Muster GmbH", None, "19.00")),
        json!({ "outcome": "filled" }),
    )
    .await;
    assert!(
        codes(&b).contains(&"own_invoice_tax_kleinunternehmer".to_string()),
        "{b}"
    );
    let v = i.q(&t2, &m2, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert!(v["proposal"].is_null(), "{v}");
    i.ende().await;
}

/// A structured E-Rechnung ends like a read Beleg: checks, Vorschlag, `case.ready`, so the
/// Regeln and the decision port see it.
#[tokio::test]
async fn slow_a_structured_e_rechnung_reaches_the_decision_step() {
    let i = start(false).await;
    let (t, m) = i.gmbh("erechnung@example.com").await;
    let xml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
    ))
    .unwrap()
    .replace("2026-11-24", "2026-03-24")
    .replace("2026-11-20", "2026-03-20")
    .replace("2026-12-08", "2026-04-08");
    let (s, d) = i.hochladen(&t, &m, xml.into_bytes(), "application/xml").await;
    assert_eq!(s, 200, "{d}");
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    assert_eq!(
        (b["belegdaten"]["quelle"].as_str(), b["state"].as_str()),
        (Some("struktur"), Some("gelesen")),
        "{b}"
    );
    assert_eq!(bereit(&i, &b).await, 1);
    i.ende().await;
}

/// An E-Rechnung over the turn of a Voranmeldungszeitraum with pieces (C62) and hours, Kategorie open
/// (catalog re-lesen-022; kb belegfunktion-und-aufbewahrung.md, Nummer 1c): the capture asks goods or
/// service, also when only its last day comes with the capture; a person's "service" holds for the
/// issuer's next invoice of the Kategorie; software never asks; goods count with their day.
#[tokio::test]
async fn slow_an_e_rechnung_over_a_period_asks_goods_or_service() {
    let i = start(false).await;
    let (t, m) = i.gmbh("ware@example.com").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat" }),
    )
    .await;
    let xml = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/e-rechnung/rechnung-ubl.xml"
    ))
    .unwrap()
    .replace("2026-11-24", "2026-03-24")
    .replace("2026-12-08", "2026-04-08")
    .replace("Beispiel Handel GmbH", "Muster GmbH");
    let (a, e) = (xml.find("<cac:Delivery>").unwrap(), "</cac:Delivery>");
    let z = xml.find(e).unwrap() + e.len();
    let period = "<cac:InvoicePeriod><cbc:StartDate>2026-03-15</cbc:StartDate><cbc:EndDate>2026-04-14</cbc:EndDate></cac:InvoicePeriod><cac:AccountingSupplierParty>";
    let xml = format!("{}{}", &xml[..a], &xml[z..]).replace("<cac:AccountingSupplierParty>", period);
    let record = async |nr: &str, category: &str, leistung: Option<&str>, row: Value| {
        let (s, d) = i
            .hochladen(&t, &m, xml.replace("RE-2026-0100", nr).into_bytes(), "application/xml")
            .await;
        assert_eq!(s, 200, "{d}");
        let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
        let mut z = json!({ "category": category, "netto": "1099.99", "steuersatz": "19", "steuer": "209.00" });
        for (k, v) in row.as_object().unwrap() {
            z[k] = v.clone();
        }
        let mut d = json!({ "belegdatum": "2026-03-24", "rechnung_erhalten_am": "2026-03-24", "rows": [z] });
        if let Some(l) = leistung {
            d["leistungsdatum"] = json!(l);
        }
        i.cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "belegdaten": d, "paid": "noch_offen" }),
        )
        .await
    };
    for (nr, l) in [("W-1", None), ("W-2", Some("2026-04-14"))] {
        let (s, e) = record(nr, "buerobedarf", l, json!({})).await;
        assert_eq!(
            (s, &e["retry_payload"]["belegdaten"]["rows"][0]["is_service"]),
            (422, &json!(true)),
            "{e}"
        );
    }
    let (s, r) = record("W-3", "software_inland", None, json!({})).await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = record("W-4", "fachliteratur", None, json!({ "delivered_on": "2026-03-20" })).await;
    assert_eq!(s, 200, "{r}");
    let b = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert!(
        b.to_string().contains("2026-03-2") && !b.to_string().contains("2026-04-14"),
        "{b}"
    );
    let (s, r) = record("W-5", "buerobedarf", None, json!({ "is_service": true })).await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = record("W-6", "buerobedarf", None, json!({})).await;
    assert_eq!(s, 200, "{r}");
    i.ende().await;
}

/// `beleg.read_again` on a Beleg whose readings keep ending without fields stops after the
/// configured number of re-reads (default 5): refused with the neutral next step, and
/// `can_read_again` false, so a caller cannot loop a provider that charges per call.
#[tokio::test]
async fn slow_reading_again_without_a_result_is_bounded() {
    let i = start(true).await;
    let (t, m) = i.gmbh("nochmal@example.com").await;
    let bytes = pdf("r1");
    i.fake
        .scheitern(&hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes)));
    let (_, d) = i.hochladen(&t, &m, bytes, "application/pdf").await;
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    for _ in 0..5 {
        let r = i
            .ok(&t, &m, "beleg.read_again", json!({ "beleg_id": b["beleg_id"] }))
            .await;
        assert_eq!(codes(&r), ["not_read"], "{r}");
    }
    let calls = i.fake.calls();
    let (s, r) = i
        .cmd(&t, &m, "beleg.read_again", json!({ "beleg_id": b["beleg_id"] }))
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Daten von Hand erfassen.")),
        "{r}"
    );
    assert_eq!(i.fake.calls(), calls, "the provider is not asked again");
    let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await;
    assert_eq!(d["can_read_again"], false);
    i.ende().await;
}

/// Regel 4 without possible Vorsteuer (kb belegfunktion-und-aufbewahrung.md, "Tag der Leistung,
/// wenn der Beleg keinen nennt", Nummer 4; catalog re-eingang-028): an air ticket without a rate
/// asks no day of the supply. A credit note whose issuer is neither supplier nor customer
/// (skonto-anzahlung-forderungsausfall.md, "Erhaltene Gutschrift", Nummer 1; re-eingang-030 nr 3):
/// the question of its kind, nothing booked.
#[tokio::test]
async fn slow_no_day_question_without_vorsteuer_and_a_credit_note_asks_its_kind() {
    let i = start(true).await;
    let (t, m) = i.gmbh("gutschrift@example.com").await;
    let flug = json!({ "belegart": g("fahrausweis"), "aussteller": g("Muster Air"), "belegdatum": g("2026-03-10"),
        "brutto": g("238.00"), "zeilen": [{ "brutto": g("238.00") }] });
    let frage = json!({ "outcome": "question", "kind": "missing_supply_date" });
    let b = gelesen_mit(&i, &t, &m, "f1", Some(flug), frage).await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    assert!(v["questions"].as_array().unwrap().is_empty(), "{v}");
    let gs = json!({ "belegart": g("credit_note"), "aussteller": g("Niemand Bekannt GmbH"), "belegdatum": g("2026-03-12"),
        "brutto": g("59.50"), "zeilen": [{ "netto": g("50.00"), "steuersatz": g("19"), "steuer": g("9.50"), "brutto": g("59.50") }] });
    let b = gelesen_mit(&i, &t, &m, "g1", Some(gs), json!({ "outcome": "filled" })).await;
    let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
    let q = &v["questions"][0];
    assert_eq!(
        (
            q["kind"].as_str(),
            q["antworten"].as_array().map(Vec::len),
            v["proposal"].is_null()
        ),
        (Some("credit_note_kind"), Some(2), true),
        "{v}"
    );
    i.ende().await;
}

// ---------- batch (ADR 0056) ----------

/// `seen` of the case's row in the inbox.
async fn seen_of(i: &I, t: &str, m: &str, b: &Value) -> Value {
    let l = i.q(t, m, "inbox.list", json!({})).await;
    let mut r = l["rows"].as_array().unwrap().iter();
    r.find(|r| r["case_id"] == b["case_id"]).unwrap()["seen"].clone()
}

fn states(v: &Value) -> Vec<(&str, Option<&str>)> {
    let r = v["results"].as_array().unwrap().iter();
    r.map(|x| (x["status"].as_str().unwrap(), x["code"].as_str())).collect()
}

const DONE: (&str, Option<&str>) = ("done", None);
const NOT_HERE: (&str, Option<&str>) = ("refused", Some("not_allowed"));

/// Proposals in a batch: each unchanged one books as a Command of its own, named in the history by
/// the batch, with one warning for all; a changed one, a held one and one booked meanwhile are
/// listed and stop nothing; a Storno reverses one item; the chain verifies.
#[tokio::test]
async fn slow_a_batch_books_unchanged_proposals_and_lists_the_rest() {
    let i = start(true).await;
    let (t, m) = i.gmbh("batch@example.com").await;
    let (mut p, mut seen) = (vec![], vec![]);
    for nr in ["s1", "s2", "s3"] {
        let mut f = rechnung("Papier Muster KG", Some("buerobedarf"), "19.00");
        (f["belegdatum"], f["leistungsdatum"]) = (g("2026-04-01"), g("2026-04-01"));
        f["rechnungsnummer"] = g(nr);
        let b = gelesen_mit(&i, &t, &m, nr, Some(f), json!({ "outcome": "filled" })).await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        assert_eq!(v["state"], "vorgeschlagen", "{v}");
        let mut e = v["proposal"]["erfassung"].clone();
        e["case_id"] = b["case_id"].clone();
        p.push(e);
        seen.push(seen_of(&i, &t, &m, &b).await);
    }
    // A page that differs from its sum is held: it needs a look.
    let mut f = rechnung("Papier Muster KG", Some("buerobedarf"), "19.00");
    (f["belegdatum"], f["leistungsdatum"]) = (g("2026-04-01"), g("2026-04-01"));
    f["rechnungsnummer"] = g("s4");
    let held = gelesen_mit(
        &i,
        &t,
        &m,
        "s4",
        Some(f),
        json!({ "outcome": "flagged", "flags": [{ "code": "image_part_differs" }] }),
    )
    .await;
    let mut h = p[0].clone();
    (h["case_id"], h["beleg_id"]) = (held["case_id"].clone(), held["beleg_id"].clone());
    let mut changed = p[2].clone();
    changed["paid"] = json!("bank");
    // An unauthenticated mail: nothing of it is decided in a batch.
    let mut db = i.admin().await;
    let mut f = rechnung("Papier Muster KG", Some("buerobedarf"), "19.00");
    (f["belegdatum"], f["leistungsdatum"]) = (g("2026-04-01"), g("2026-04-01"));
    f["rechnungsnummer"] = g("s5");
    let mail = gelesen_mit(&i, &t, &m, "s5", Some(f), json!({ "outcome": "filled" })).await;
    let vm = i.q(&t, &m, "case.get", json!({ "case_id": mail["case_id"] })).await;
    let mut e = vm["proposal"]["erfassung"].clone();
    e["case_id"] = mail["case_id"].clone();
    let smail = seen_of(&i, &t, &m, &mail).await;
    let mailed = sqlx::query(
        "insert into email_nachricht (mandant_id, id, message_id, von, empfangen_am, ergebnis, einlieferung_id, absender_geprueft)
         select mandant_id, gen_random_uuid(), 'm-1', 'x@example.com', now(), 'angenommen', einlieferung_id, false from beleg where id = $1",
    )
    .bind(mail["beleg_id"].as_str().unwrap().parse::<decuma_core::Uuid>().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(mailed.rows_affected(), 1);
    let item = |p: &Value, s: &Value| json!({ "payload": p, "seen": s });
    let v = i
        .ok(
            &t,
            &m,
            "command.batch",
            json!({ "command": "buchung.record", "items": [item(&p[0], &seen[0]), item(&changed, &seen[2]), item(&h, &seen[0]),
                item(&p[0], &seen[0]), item(&p[1], &seen[1]), item(&e, &smail), item(&p[2], &seen[1]), { "payload": p[2] }] }),
        )
        .await;
    const CHANGED: (&str, Option<&str>) = ("refused", Some("conflict"));
    const UNSEEN: (&str, Option<&str>) = ("refused", Some("validation"));
    assert_eq!(
        states(&v),
        [DONE, NOT_HERE, NOT_HERE, NOT_HERE, DONE, NOT_HERE, CHANGED, UNSEEN],
        "{v}"
    );
    // Corrected after the list was read: another thing than the person saw.
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": p[2]["beleg_id"], "belegdaten": p[2]["belegdaten"] }),
    )
    .await;
    let n = seen_of(&i, &t, &m, &json!({ "case_id": p[2]["case_id"] })).await;
    assert_ne!(n, seen[2], "a new record of the Belegdaten is another thing seen");
    assert_eq!((&v["done"], &v["not_done"]), (&json!(2), &json!(6)), "{v}");
    for w in v["shared_warnings"].as_array().unwrap() {
        assert_eq!(w["positions"], json!([0, 4]), "once for the items it holds for: {v}");
    }
    let log = i
        .q(
            &t,
            &m,
            "history.list",
            json!({ "filter": { "batch_id": [v["batch_id"]] } }),
        )
        .await;
    assert_eq!(log["total"], 2, "an entry per item: {log}");
    assert!(
        log["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["command"] == "buchung.record" && r["actor"]["kind"] == "human"),
        "{log}"
    );
    let buchung = v["results"][0]["result"]["buchung_id"].clone();
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": buchung })).await;
    let c = i.q(&t, &m, "history.check", json!({})).await;
    assert!(c["fault"].is_null(), "{c}");
    i.ende().await;
}

/// The same question of one issuer gets one answer; another issuer, the recipient of an invoice, a
/// question that needs a look at its Beleg and a second need on the case are refused; the groups
/// list exactly what the batch takes.
#[tokio::test]
async fn slow_one_answer_for_questions_of_one_kind_and_the_same_facts() {
    let i = start(true).await;
    let (t, m) = i.gmbh("gruppe@example.com").await;
    let category = json!({ "outcome": "question", "kind": "category", "field": "zeilen[0].kategorie",
        "options": [{ "key": "buerobedarf", "text_de": "Büro", "text_en": "Office" }, { "key": "telefon_internet", "text_de": "Telefon", "text_en": "Phone" }] });
    let mut held = category.clone();
    held["flags"] = json!([{ "code": "image_part_differs" }]);
    let mut q = vec![];
    for (nr, issuer, outcome) in [
        ("g1", "Papier Muster KG", category.clone()),
        ("g2", "Papier Muster KG", category.clone()),
        ("g3", "Druck Beispiel AG", category.clone()),
        (
            "g4",
            "Papier Muster KG",
            json!({ "outcome": "question", "kind": "document_kind",
            "options": [{ "key": "rechnung", "text_de": "Rechnung", "text_en": "Invoice" }, { "key": "vertrag", "text_de": "Vertrag", "text_en": "Contract" }] }),
        ),
        (
            "g5",
            "Papier Muster KG",
            json!({ "outcome": "question", "kind": "missing_supply_date" }),
        ),
        ("g6", "Papier Muster KG", held),
        // The recipient of an invoice is decided one by one.
        (
            "g7",
            "Papier Muster KG",
            json!({ "outcome": "question", "kind": "other_recipient" }),
        ),
    ] {
        let mut f = rechnung(issuer, None, "19.00");
        f["rechnungsnummer"] = g(nr);
        if nr == "g5" {
            f.as_object_mut().unwrap().remove("leistungsdatum");
        }
        if nr == "g7" {
            f["empfaenger"] = g("Erika Beispiel");
        }
        let b = gelesen_mit(&i, &t, &m, nr, Some(f), outcome).await;
        let v = i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] })).await;
        let f = v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["state"] == "offen");
        q.push(f.unwrap_or_else(|| panic!("{nr}: {v}"))["question_id"].clone());
    }
    let gr = i.q(&t, &m, "question.groups", json!({})).await;
    assert_eq!(gr["groups"].as_array().unwrap().len(), 1, "{gr}");
    let one = &gr["groups"][0];
    assert_eq!(
        (&one["issuer"], &one["count"], &one["total"]),
        (&json!("Papier Muster KG"), &json!(2), &json!("238.00")),
        "{gr}"
    );
    let seen = |x: &Value| {
        let mut items = one["items"].as_array().unwrap().iter();
        items
            .find(|y| y["question_id"] == *x)
            .map_or(json!("0"), |y| y["seen"].clone())
    };
    let a = |x: &Value, answer: &str, s: Value| json!({ "seen": s, "payload": { "question_id": x, "answer": answer } });
    let mut items = vec![a(&q[0], "buerobedarf", seen(&q[0]))];
    // Another answer, and another thing seen, in the same batch.
    items.push(a(&q[1], "telefon_internet", seen(&q[1])));
    items.push(a(&q[1], "buerobedarf", seen(&q[0])));
    items.extend(q[1..].iter().map(|x| a(x, "buerobedarf", seen(x))));
    let v = i
        .ok(
            &t,
            &m,
            "command.batch",
            json!({ "command": "question.answer", "items": items }),
        )
        .await;
    let s = states(&v);
    assert_eq!(s[..4], [DONE, NOT_HERE, ("refused", Some("conflict")), DONE], "{v}");
    assert!(s[4..].iter().all(|x| x.0 == "refused"), "{v}");
    let n: i64 = sqlx::query_scalar("select count(*) from buchung")
        .fetch_one(&mut i.admin().await)
        .await
        .unwrap();
    assert_eq!(n, 0, "an answer books nothing");
    i.ende().await;
}

/// The closed list: exactly these Commands opt in; filings, payments, sending, the approval policy
/// and administration are refused as a whole, also a batch in a batch; the limits hold.
#[tokio::test]
async fn a_batch_holds_only_what_its_closed_list_names() {
    let i = start(true).await;
    let (t, m) = i.gmbh("grenzen@example.com").await;
    let marked: Vec<&str> = i
        .app
        .exec
        .registry
        .iter()
        .filter(|e| e.batch.is_some())
        .map(|e| e.name)
        .collect();
    assert_eq!(
        marked,
        [
            "bank_transaction.assign",
            "buchung.record",
            "confirmation.accept",
            "confirmation.reject",
            "question.answer"
        ]
    );
    for c in i.app.exec.registry.iter().filter(|e| e.batch.is_some()) {
        assert!(
            !c.human_inhaber_only && !c.zweiter_faktor && !c.nur_inhaber,
            "{}",
            c.name
        );
        assert!(
            matches!(
                c.freigabeklasse,
                None | Some(decuma_commands::Freigabeklasse::LedgerWrite)
            ),
            "{}",
            c.name
        );
    }
    for name in [
        "filing.release",
        "filing.transmit",
        "zusammenfassende_meldung.transmit",
        "approval_policy.set_cell",
        "invoice.send",
        "buchung.post",
        "rule.activate",
        "command.batch",
    ] {
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "command.batch",
                json!({ "command": name, "items": [{ "payload": {} }] }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{name}: {r}");
    }
    // Its items have no verdict together, and a key is valid and used once before anything runs.
    let c = i
        .q(
            &t,
            &m,
            "command.check",
            json!({ "command": "command.batch", "payload": { "command": "question.answer", "items": [] } }),
        )
        .await;
    assert_eq!(
        (&c["result"], &c["code"]),
        (&json!("abgelehnt"), &json!("validation")),
        "{c}"
    );
    for k in [
        json!(["a", "a"]),
        json!(["", "b"]),
        json!(["ä", "b"]),
        json!(["x".repeat(256), "b"]),
    ] {
        let items: Vec<Value> = k
            .as_array()
            .unwrap()
            .iter()
            .map(|k| json!({ "payload": {}, "idempotency_key": k }))
            .collect();
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "command.batch",
                json!({ "command": "question.answer", "items": items }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{k}: {r}");
    }
    let many: Vec<Value> = (0..101).map(|_| json!({ "payload": {} })).collect();
    for items in [
        json!([]),
        json!(many),
        json!([{ "payload": { "answer": "x".repeat(270_000) } }]),
    ] {
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "command.batch",
                json!({ "command": "question.answer", "items": items }),
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    }
    i.ende().await;
}

/// Review (D-414 (8)): a decision for the person on an item above the Mandant's limit stays the
/// person's also where the capture's amount is not computed (a line with an explicit Steuerschlüssel,
/// a foreign currency): a key with the class decision books no 5,950.00 line that may be an asset
/// without the person's answer.
#[tokio::test]
async fn slow_review_a_major_decision_without_a_computed_amount_stays_with_the_person() {
    let i = start(false).await;
    let (t, m) = i.gmbh("gross-schluessel@example.com").await;
    let (_, k) = i
        .post(
            "/v1/commands/api_key.create",
            &t,
            Some(&m),
            json!({ "payload": { "name": "Agent", "approval_classes": ["ledger_write", "decision"] } }),
            None,
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let capture = |b: &Value, nr: &str, row: Value| {
        json!({ "payload": { "beleg_id": b["beleg_id"], "belegdaten": {
            "belegart": "rechnung", "issuer": "Technik Muster KG", "belegdatum": "2026-03-10",
            "leistungsdatum": "2026-03-09", "rechnungsnummer": nr, "brutto": "5950.00",
            "rechnung_erhalten_am": "2026-03-10", "rows": [row] } },
            "rationale": "Die Inhaberin sagt: Verbrauch" })
    };
    let b = i.beleg(&t, &m, "Technik Muster KG T-1").await;
    let (s, r) = i
        .post(
            "/v1/commands/buchung.record",
            &key,
            None,
            capture(
                &b,
                "T-1",
                json!({ "category": "buerobedarf", "netto": "5000.00", "steuersatz": "19" }),
            ),
            None,
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "control: {r}");
    let b = i.beleg(&t, &m, "Technik Muster KG T-2").await;
    let (s, r) = i
        .post(
            "/v1/commands/buchung.record",
            &key,
            None,
            capture(
                &b,
                "T-2",
                json!({ "category": "buerobedarf", "netto": "5000.00", "steuersatz": "19", "steuerschluessel": "VST_19" }),
            ),
            None,
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("needs_human")),
        "a key decided a 5,950.00 line for the person: {r}"
    );
    i.ende().await;
}
