//! Books 2 (#115), bank import: one test per acceptance criterion of the first block, against a
//! local instance at a fixed clock, with the synthetic statements of `tests/fixtures/bank` (the
//! IBANs in them are placeholders, built here at runtime). Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use base64::Engine;
use decuma_cli::Client;
use decuma_core::{SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

const PASSWORT: &str = "Muster-Passwort-4711";

/// An obviously invented IBAN (check digits 00), built at runtime.
fn iban(n: u32) -> String {
    format!("DE{}{n:018}", "00")
}

fn datei(name: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/bank")
        .join(name);
    let mut s = String::from_utf8(std::fs::read(p).unwrap()).unwrap();
    for n in 1..=5 {
        s = s.replace(&format!("{{IBAN_{n}}}"), &iban(n));
    }
    s.into_bytes()
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    http: reqwest::Client,
    bank: Arc<decuma_ports::bank::BankFake>,
    consent: Arc<decuma_ports::bank::ConsentFake>,
    clock: Arc<SettableClock>,
}

async fn start() -> I {
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").expect("DECUMA_DEV_POSTGRES_URL"))
        .await
        .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new("2026-02-02T09:00:00Z".parse().unwrap()));
    decuma_regelwerk::laden(&pool, &decuma_regelwerk::eingebaut(), decuma_core::Clock::now(&*clock))
        .await
        .unwrap();
    let ablage_dir = std::env::temp_dir().join(format!("decuma-test-ablage-{}", Uuid::new_v4().simple()));
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", ablage_dir.display())).unwrap();
    let (app, bank) = App::open(pool, clock.clone(), decuma_server::registry("").unwrap(), ablage, true)
        .unwrap()
        .mit_bank_fake();
    let (app, consent) = app.mit_consent_fake();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = decuma_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    I {
        ablage_dir,
        db,
        url,
        app,
        http: reqwest::Client::new(),
        bank,
        consent,
        clock,
    }
}

impl I {
    async fn post(
        &self,
        path: &str,
        t: Option<&str>,
        m: Option<&str>,
        payload: Value,
        key: Option<&str>,
    ) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}{path}", self.url))
            .json(&json!({ "payload": payload }))
            .header("accept-language", "de");
        if let Some(t) = t {
            r = r.bearer_auth(t);
        }
        if let Some(m) = m {
            r = r.header("decuma-mandant", m);
        }
        if let Some(k) = key {
            r = r.header("idempotency-key", k);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn cmd(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/commands/{name}"), Some(t), Some(m), p, None)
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
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self
            .post(&format!("/v1/queries/{name}"), Some(t), Some(m), p, None)
            .await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    /// A confirmed Account with a GmbH; returns (session token, Mandant id).
    async fn gmbh(&self, email: &str) -> (String, String) {
        self.post(
            "/v1/commands/account.register",
            None,
            None,
            json!({ "email": email, "password": PASSWORT }),
            None,
        )
        .await;
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        let token = link.split("token=").nth(1).unwrap();
        self.post(
            "/v1/commands/account.confirm_email",
            None,
            None,
            json!({ "token": token }),
            None,
        )
        .await;
        let (_, r) = self
            .post(
                "/v1/commands/session.sign_in",
                None,
                None,
                json!({ "email": email, "password": PASSWORT }),
                None,
            )
            .await;
        let t = r["token"].as_str().unwrap().to_string();
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        let (s, r) = self
            .post(
                "/v1/commands/mandant.create",
                Some(&t),
                None,
                json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
                None,
            )
            .await;
        assert_eq!(s, 200, "{r}");
        (t, r["mandant_id"].as_str().unwrap().into())
    }
    /// A Bankkonto with 10,000.00 at the start of 2026-01-15.
    async fn bankkonto(&self, t: &str, m: &str, n: u32) -> String {
        let r = self
            .ok(
                t,
                m,
                "bank_account.create",
                json!({ "name": "Geschäftskonto", "iban": iban(n), "opening_balance": "10000.00", "opened_on": "2026-01-15" }),
            )
            .await;
        r["bank_account_id"].as_str().unwrap().into()
    }
    async fn import(&self, t: &str, m: &str, konto: &str, name: &str, profil: Option<&Value>) -> (u16, Value) {
        let mut p = json!({ "bank_account_id": konto, "content": b64(&datei(name)) });
        if let Some(pr) = profil {
            p["profile_id"] = pr.clone();
        }
        self.cmd(t, m, "bank_file.import", p).await
    }
    async fn umsaetze(&self, t: &str, m: &str) -> Value {
        self.q(t, m, "bank_transaction.list", json!({})).await["rows"].clone()
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.ablage_dir);
        self.db.drop().await.unwrap();
    }
}

fn codes(r: &Value) -> Vec<String> {
    r["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| w["code"].as_str().unwrap().into())
        .collect()
}

/// The German texts of a response a person reads: refusals, warnings, Rückfragen, Eingang lines.
fn de_texte(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                match (k.as_str(), x) {
                    (
                        "detail" | "next_step" | "text" | "frage" | "frage_de" | "zeile" | "titel" | "satz",
                        Value::String(s),
                    ) => out.push(s.clone()),
                    _ => de_texte(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| de_texte(x, out)),
        _ => {}
    }
}

/// A German text never shows an ISO day (2026-01-20) or a decimal point (92.00): every amount
/// and day goes through the one German formatter (Sprache::eur, tag, monat).
fn deutsch_formatiert(texte: &[String]) {
    let iso = |w: &[u8]| {
        w.len() == 10
            && w.iter().enumerate().all(|(i, c)| {
                if i == 4 || i == 7 {
                    *c == b'-'
                } else {
                    c.is_ascii_digit()
                }
            })
    };
    for t in texte {
        let b = t.as_bytes();
        let punkt = (1..b.len().saturating_sub(2)).any(|i| {
            b[i] == b'.'
                && b[i - 1].is_ascii_digit()
                && b[i + 1].is_ascii_digit()
                && b[i + 2].is_ascii_digit()
                // Not a German day (20.01.2026): no point right after the two digits.
                && b.get(i + 3).is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'.')
                // A reference such as "Abschnitt 14.11 UStAE" is no amount.
                && !t[..i].trim_end_matches(|c: char| c.is_ascii_digit()).ends_with("Abschnitt ")
        });
        assert!(
            !b.windows(10).any(iso) && !punkt,
            "German text with ISO day or decimal point: {t}"
        );
    }
}

/// Replaces ids so a golden file is stable.
fn normal(v: &Value) -> Value {
    match v {
        Value::String(s) if Uuid::parse_str(s).is_ok() => json!("<id>"),
        Value::Array(a) => a.iter().map(normal).collect(),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), normal(v))).collect(),
        other => other.clone(),
    }
}

/// The golden file with the IBANs put back as placeholders (the repository holds none).
fn golden(name: &str, actual: &Value) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/golden")
        .join(name);
    let mut text = serde_json::to_string_pretty(actual).unwrap() + "\n";
    for n in 1..=5 {
        text = text.replace(&iban(n), &format!("{{IBAN_{n}}}"));
    }
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, &text).unwrap();
    }
    assert_eq!(
        text,
        std::fs::read_to_string(&path).unwrap_or_default(),
        "golden file {name}; UPDATE_SNAPSHOTS=1 rewrites it"
    );
}

fn refused(r: &Value, code: &str) {
    assert_eq!(r["code"], code, "{r}");
    assert!(
        !r["detail"].as_str().unwrap().is_empty() && !r["next_step"].as_str().unwrap().is_empty(),
        "{r}"
    );
}

// ---------- tests ----------

/// The statement of 2026-01-15 as camt.053.001.08, MT940 and CSV with the example profile yields
/// the same Bankumsätze (golden file); the file is kept unchanged as a Beleg of the kind
/// Kontoauszug; the profile is remembered on the Bankkonto; the Bankkonto lists the two ways.
#[tokio::test]
async fn one_statement_in_three_formats_yields_the_same_bankumsaetze() {
    let i = start().await;
    let mut ergebnisse = vec![];
    for (n, (name, format)) in [
        ("auszug-2026-01-15.xml", "camt.053.001.08"),
        ("auszug-2026-01-15.mt940.txt", "mt940"),
        ("auszug-2026-01-15.csv", "csv"),
    ]
    .into_iter()
    .enumerate()
    {
        let (t, m) = i.gmbh(&format!("format{n}@example.com")).await;
        let k = i.bankkonto(&t, &m, 1).await;
        let beispiel = i.q(&t, &m, "bank_profile.list", json!({})).await[0].clone();
        assert_eq!(beispiel["example"], true);
        let profil = (format == "csv").then(|| beispiel["profile_id"].clone());
        let (s, r) = i.import(&t, &m, &k, name, profil.as_ref()).await;
        assert_eq!(s, 200, "{name}: {r}");
        assert_eq!((r["format"].as_str(), r["rows_new"].as_u64()), (Some(format), Some(2)));
        assert_eq!(r["saldo"], json!({ "amount": "10800.00", "date": "2026-01-15" }));
        let beleg = i.q(&t, &m, "beleg.get", json!({ "beleg_id": r["beleg_id"] })).await;
        assert_eq!(beleg["belegdaten"]["felder"]["belegart"]["wert"], "kontoauszug");
        let hash = beleg["pages"][0]["hash"].as_str().unwrap();
        let bytes = i
            .http
            .get(format!("{}/v1/files/{hash}", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), datei(name), "stored unchanged");
        let konten = i.q(&t, &m, "bank_account.list", json!({})).await;
        assert_eq!(konten["bank_accounts"][0]["profile_id"], profil.unwrap_or(Value::Null));
        let wege: Vec<_> = konten["wege"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["code"].clone())
            .collect();
        assert_eq!(wege, ["datei_import", "api"]);
        ergebnisse.push(normal(&i.umsaetze(&t, &m).await));
    }
    golden("bank-umsaetze.json", &ergebnisse[0]);
    assert_eq!(ergebnisse[1], ergebnisse[0], "MT940 as camt");
    assert_eq!(ergebnisse[2], ergebnisse[0], "CSV as camt");
    i.ende().await;
}

/// The same file again, and a file overlapping it, add nothing twice and count the known lines;
/// the opening balance stays once lines exist; a closed Bankkonto takes no later lines.
#[tokio::test]
async fn a_second_import_and_an_overlapping_file_add_nothing_twice() {
    let i = start().await;
    let (t, m) = i.gmbh("ueberlapp@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let (_, r) = i.import(&t, &m, &k, "auszug-2026-01-15.xml", None).await;
    assert_eq!(r["rows_new"], 2);
    let (s, r) = i.import(&t, &m, &k, "auszug-2026-01-15.xml", None).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!((r["rows_new"].as_u64(), r["rows_known"].as_u64()), (Some(0), Some(2)));
    assert_eq!(codes(&r), ["zeilen_bekannt"]);
    assert!(r["warnings"][0]["text"].as_str().unwrap().starts_with("2 von 2"), "{r}");
    let (_, r) = i.import(&t, &m, &k, "auszug-2026-01-15-bis-16.xml", None).await;
    assert_eq!(
        (r["rows_new"].as_u64(), r["rows_known"].as_u64()),
        (Some(1), Some(2)),
        "{r}"
    );
    assert_eq!(r["saldo"], json!({ "amount": "10300.00", "date": "2026-01-16" }));
    assert_eq!(i.umsaetze(&t, &m).await.as_array().unwrap().len(), 3);

    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_account.update",
            json!({ "bank_account_id": k, "opening_balance": "0.00" }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    i.ok(
        &t,
        &m,
        "bank_account.close",
        json!({ "bank_account_id": k, "closed_on": "2026-01-16" }),
    )
    .await;
    let (s, r) = i.import(&t, &m, &k, "auszug-2026-01-19.xml", None).await;
    assert_eq!(s, 409, "{r}");
    i.ende().await;
}

/// A file after a missing day is refused with `conflict`, both balances and dates in `detail`,
/// the missing statement in `next_step`, nothing imported; accepted after the missing file. The
/// same for a delivery through the API, which reads the same in the CLI and in MCP; a repeated
/// Idempotency-Key returns the first result.
#[tokio::test(flavor = "multi_thread")]
async fn a_missing_day_is_refused_until_the_missing_statement_is_imported() {
    let i = start().await;
    let (t, m) = i.gmbh("luecke@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    i.import(&t, &m, &k, "auszug-2026-01-15.xml", None).await;
    let (s, r) = i.import(&t, &m, &k, "auszug-2026-01-19.xml", None).await;
    assert_eq!(s, 409);
    refused(&r, "conflict");
    let d = r["detail"].as_str().unwrap();
    for x in [
        "10.300,00 €",
        "16.01.2026",
        "10.800,00 €",
        "15.01.2026",
        "Regel dieses Produkts",
    ] {
        assert!(d.contains(x), "{x} in {d}");
    }
    assert!(
        r["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Fehlenden Kontoauszug zuerst importieren"),
        "{r}"
    );
    assert_eq!(
        i.umsaetze(&t, &m).await.as_array().unwrap().len(),
        2,
        "nothing of the file"
    );
    let (s, _) = i.import(&t, &m, &k, "auszug-2026-01-16.xml", None).await;
    assert_eq!(s, 200);
    let (s, r) = i.import(&t, &m, &k, "auszug-2026-01-19.xml", None).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["saldo"]["amount"], "12300.00");

    // The API: the same lines as a delivery into a second Bankkonto.
    let k2 = i.bankkonto(&t, &m, 5).await;
    let lieferung = |tag: &str, anfang: &str, ende: &str, betrag: &str| {
        json!({ "bank_account_id": k2,
                "opening_balance": { "amount": anfang, "date": tag }, "closing_balance": { "amount": ende, "date": tag },
                "umsaetze": [ { "posting_date": tag, "amount": betrag, "name": "Beispiel AG", "remittance_info": "Rechnung" } ] })
    };
    let erste = lieferung("2026-01-15", "10000.00", "10800.00", "800.00");
    let (_, a) = i
        .post(
            "/v1/commands/bank_transaction.deliver",
            Some(&t),
            Some(&m),
            erste.clone(),
            Some("lief-1"),
        )
        .await;
    let (_, b) = i
        .post(
            "/v1/commands/bank_transaction.deliver",
            Some(&t),
            Some(&m),
            erste,
            Some("lief-1"),
        )
        .await;
    assert_eq!(
        (a["rows_new"].as_u64(), &a["delivery_id"]),
        (Some(1), &b["delivery_id"]),
        "{a} {b}"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.deliver",
            lieferung("2026-01-16", "10000.00", "10900.00", "800.00"),
        )
        .await;
    assert_eq!(s, 422, "lines that do not add up: {r}");
    let luecke = lieferung("2026-01-19", "10300.00", "12300.00", "2000.00");
    let (s, r) = i.cmd(&t, &m, "bank_transaction.deliver", luecke.clone()).await;
    assert_eq!(s, 409);
    refused(&r, "conflict");
    assert!(r["detail"].as_str().unwrap().contains("10.800,00 €"), "{r}");

    let (_, key) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Bankagent", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = key["token"].as_str().unwrap().to_string();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args([
            "bank_transaction.deliver",
            "--payload",
            &luecke.to_string(),
            "--output",
            "text",
        ])
        .env("DECUMA_URL", &i.url)
        .env("DECUMA_API_KEY", &key)
        .env("LANG", "de_DE.UTF-8")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(10), "conflict");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("next: Fehlenden Kontoauszug zuerst importieren"),
        "{err} {}",
        String::from_utf8_lossy(&out.stdout)
    );

    let client = Client::new(&i.url, Some(key), None);
    let res = decuma_mcp::handle(
        &decuma_server::registry("").unwrap(),
        &client,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                 "params": { "name": "bank_transaction_deliver", "arguments": { "payload": luecke, "rationale": "Test" } } }),
    )
    .await
    .unwrap();
    assert_eq!(res["result"]["isError"], true);
    assert_eq!(res["result"]["structuredContent"]["code"], "conflict");
    assert!(
        res["result"]["structuredContent"]["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Import the missing statement first"),
        "{res}"
    );

    i.ok(
        &t,
        &m,
        "bank_transaction.deliver",
        lieferung("2026-01-16", "10800.00", "10300.00", "-500.00"),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.deliver",
            lieferung("2026-01-19", "10300.00", "12300.00", "2000.00"),
        )
        .await;
    assert_eq!(r["saldo"]["amount"], "12300.00");
    i.ende().await;
}

/// A CSV of another layout does not fit the example profile (`validation`, nothing imported); a
/// copy with the amount column changed reads it into the same Bankumsätze (golden file) and is
/// remembered. Without any profile, a CSV and a file of an unknown format are `validation`.
#[tokio::test]
async fn a_copied_profile_with_another_amount_column_changes_the_result() {
    let i = start().await;
    let (t, m) = i.gmbh("profil@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    // A CSV file whose columns are not recognised names the way to a mapping profile.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_file.import",
            json!({ "bank_account_id": k, "content": b64(b"Name;Notiz\nMuster;Text\n") }),
        )
        .await;
    assert_eq!(s, 422);
    refused(&r, "validation");
    assert!(r["next_step"].as_str().unwrap().contains("Zuordnungsprofil"), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_file.import",
            json!({ "bank_account_id": k, "content": b64(b"%PDF-1.4\n%%EOF\n") }),
        )
        .await;
    assert_eq!(s, 422);
    assert!(r["next_step"].as_str().unwrap().contains("camt.053"), "{r}");
    let alt = datei("auszug-2026-01-15.xml");
    let alt = String::from_utf8(alt)
        .unwrap()
        .replace("camt.053.001.08", "camt.053.001.02");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_file.import",
            json!({ "bank_account_id": k, "content": b64(alt.as_bytes()) }),
        )
        .await;
    assert_eq!(s, 422, "{r}");

    let beispiel = i.q(&t, &m, "bank_profile.list", json!({})).await[0].clone();
    let (s, r) = i
        .import(
            &t,
            &m,
            &k,
            "auszug-2026-01-15-waehrung.csv",
            Some(&beispiel["profile_id"]),
        )
        .await;
    assert_eq!(s, 422);
    // The headings of the file differ from the profile's: refused before any cell is read.
    assert!(r["detail"].as_str().unwrap().contains("Waehrung"), "{r}");
    assert!(i.umsaetze(&t, &m).await.as_array().unwrap().is_empty());

    let mut kopie = beispiel["profile"].clone();
    kopie["columns"]["amount"] = json!(7);
    kopie["columns"]["saldo"] = json!(8);
    kopie["columns"]["bank_reference"] = json!(9);
    kopie["ueberschriften"] = json!([
        "Buchungstag",
        "Valuta",
        "Name",
        "IBAN",
        "Verwendungszweck",
        "Waehrung",
        "Betrag",
        "Saldo",
        "Bankreferenz"
    ]);
    let neu = i
        .ok(
            &t,
            &m,
            "bank_profile.create",
            json!({ "name": "Bank mit Währungsspalte", "profile": kopie }),
        )
        .await;
    let (s, r) = i
        .import(&t, &m, &k, "auszug-2026-01-15-waehrung.csv", Some(&neu["profile_id"]))
        .await;
    assert_eq!(s, 200, "{r}");
    golden("bank-umsaetze.json", &normal(&i.umsaetze(&t, &m).await));
    let (s, r) = i.import(&t, &m, &k, "auszug-2026-01-15-waehrung.csv", None).await;
    assert_eq!(
        (s, r["rows_known"].as_u64()),
        (200, Some(2)),
        "the profile is remembered: {r}"
    );
    i.ende().await;
}

/// D-426 (11): a CSV file without a chosen profile. A known layout imports with no question and
/// its mapping is saved; one with two date columns asks once (nothing read before the answer)
/// and imports with it; the next file of that bank asks none; a removed profile is asked afresh.
#[tokio::test]
async fn csv_columns_are_recognised_and_asked_only_when_unsure() {
    let i = start().await;
    let (t, m) = i.gmbh("spalten@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let k2 = i.bankkonto(&t, &m, 2).await;
    let datei = |k: &str, text: &str| json!({ "bank_account_id": k, "content": b64(text.as_bytes()) });
    let bekannt = "Umsätze Musterkonto\nBuchungstag;Wertstellung;Auftraggeber/Empfänger;Verwendungszweck;Betrag (EUR)\n16.01.2026;16.01.2026;Beispiel AG;Rechnung RE-2026-0007;1.190,00\n";
    let r = i.ok(&t, &m, "bank_file.import", datei(&k, bekannt)).await;
    assert_eq!(r["rows_new"], 1, "a known layout, no question: {r}");

    let zwei = |a: &str, b: &str| {
        format!(
            "Datum;Ausführung;Empfänger;Verwendungszweck;Betrag\n{a};{b};Muster Vermietung GmbH;Miete Halle 2;-1.000,00\n"
        )
    };
    let erste = zwei("20.01.2026", "21.01.2026");
    let e = i.q(&t, &m, "bank_file.recognize", datei(&k2, &erste)).await;
    assert_eq!(
        e["questions"],
        json!([{ "kind": "column", "field": "posting_date", "columns": [1, 2] }]),
        "{e}"
    );
    let (s, r) = i.cmd(&t, &m, "bank_file.import", datei(&k2, &erste)).await;
    assert_eq!(s, 422, "not read before the answer: {r}");
    assert!(r["detail"].as_str().unwrap().contains("Buchungstag"), "{r}");
    let mut mit = datei(&k2, &erste);
    mit["answers"] = json!({ "columns": { "posting_date": 2 } });
    let r = i.ok(&t, &m, "bank_file.import", mit).await;
    let alle = i.umsaetze(&t, &m).await;
    let u = alle
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["bank_transaction_id"] == r["bank_transaction_ids"][0])
        .unwrap();
    assert_eq!(
        (u["posting_date"].as_str(), u["value_date"].as_str()),
        (Some("2026-01-21"), Some("2026-01-20")),
        "{u}"
    );

    let naechste = zwei("27.01.2026", "28.01.2026");
    let e = i.q(&t, &m, "bank_file.recognize", datei(&k2, &naechste)).await;
    assert_eq!(
        (e["questions"].clone(), e["profile_name"].as_str()),
        (json!([]), Some("Geschäftskonto (CSV)")),
        "{e}"
    );
    let r = i.ok(&t, &m, "bank_file.import", datei(&k2, &naechste)).await;
    assert_eq!(r["rows_new"], 1, "the next file of that bank asks none: {r}");

    let id = e["profile_id"].clone();
    i.ok(&t, &m, "bank_profile.delete", json!({ "profile_id": id })).await;
    let p = i.q(&t, &m, "bank_profile.list", json!({})).await;
    assert!(p.as_array().unwrap().iter().all(|x| x["profile_id"] != id), "{p}");
    let e = i.q(&t, &m, "bank_file.recognize", datei(&k2, &naechste)).await;
    assert_eq!(e["questions"].as_array().map(Vec::len), Some(1), "asked afresh: {e}");
    i.ende().await;
}

/// A bank file is read as data only: an XML file with an external entity is refused and nothing
/// is fetched; a formula in a CSV is kept as text and exported with the apostrophe.
#[tokio::test]
async fn bank_files_are_read_as_data_only() {
    let i = start().await;
    let (t, m) = i.gmbh("daten@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let falle = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let adresse = falle.local_addr().unwrap();
    let xml = String::from_utf8(datei("auszug-2026-01-15.xml")).unwrap().replacen(
        "<Document",
        &format!("<!DOCTYPE Document [<!ENTITY x SYSTEM \"http://{adresse}/x\">]>\n<Document"),
        1,
    );
    let xml = xml.replace("Abo Januar", "&x;");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_file.import",
            json!({ "bank_account_id": k, "content": b64(xml.as_bytes()) }),
        )
        .await;
    assert_eq!(s, 422);
    refused(&r, "validation");
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), falle.accept())
            .await
            .is_err(),
        "nothing fetched"
    );

    let csv = String::from_utf8(datei("auszug-2026-01-15.csv"))
        .unwrap()
        .replace("Abo Januar", "\"=HYPERLINK(\"\"http://x\"\")\"");
    let beispiel = i.q(&t, &m, "bank_profile.list", json!({})).await[0]["profile_id"].clone();
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_file.import",
            json!({ "bank_account_id": k, "content": b64(csv.as_bytes()), "profile_id": beispiel }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let l = i.q(&t, &m, "bank_transaction.list", json!({ "format": "csv" })).await;
    assert_eq!(l["rows"][1]["remittance_info"], "=HYPERLINK(\"http://x\")");
    assert!(l["csv"].as_str().unwrap().contains("'=HYPERLINK"), "{l}");
    i.ende().await;
}

/// A new Bankkonto names its unbooked opening balance and a Konto shared with another Bankkonto;
/// a profile with an unknown date format is refused naming the accepted ones, TT-MM-JJJJ is one.
#[tokio::test]
async fn a_new_bankkonto_warns_and_date_formats_are_named() {
    let i = start().await;
    let (t, m) = i.gmbh("eroeffnung@example.com").await;
    let neu = |n: u32| json!({ "name": format!("Konto {n}"), "iban": iban(n), "opening_balance": "5000.00", "opened_on": "2026-11-01" });
    let a = i.ok(&t, &m, "bank_account.create", neu(1)).await;
    assert_eq!(codes(&a), ["opening_balance_not_posted"]);
    assert!(a["warnings"][0]["text"].as_str().unwrap().contains("5.000,00 €"), "{a}");
    let b = i.ok(&t, &m, "bank_account.create", neu(2)).await;
    assert_eq!(codes(&b), ["opening_balance_not_posted", "konto_shared"]);
    // Answer 3 of domain review: a neutral fact, the reason, the next step as an offer.
    let geteilt = b["warnings"][1]["text"].as_str().unwrap();
    assert!(
        geteilt.contains("nicht mehr mit einem einzelnen Kontoauszug vergleichen")
            && geteilt.contains("Wenn du möchtest: eigenes Konto je Bankkonto anlegen"),
        "{geteilt}"
    );
    // ja-wechsel-015: the GmbH is asked how its books start, three answers; nothing is booked.
    let e = i.q(&t, &m, "inbox.list", json!({})).await;
    let zeile = e["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["state"] == "rueckfrage")
        .unwrap()
        .clone();
    let v = i.q(&t, &m, "case.get", json!({ "case_id": zeile["case_id"] })).await;
    let rf = &v["questions"][0];
    let antworten: Vec<&str> = rf["antworten"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        (rf["kind"].as_str(), antworten),
        (
            Some("anfangssaldo"),
            vec!["konto_neu", "jahr_ab_beginn", "salden_uebernehmen"]
        )
    );
    // ja-wechsel-017 nr 2: "new account" with 5000.00 is refused, the Rückfrage stays open.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": rf["question_id"], "answer": "konto_neu" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    // ja-wechsel-017 nr 3: the Bankkonto alone against the Saldenvortrag is refused.
    let eb = json!({ "rationale": "Saldenliste der bisherigen Buchführung", "empfaenger": "Muster GmbH", "zweck": "Übernahme" });
    let (s, r) = i.cmd(&t, &m, "buchung.post", json!({ "date": "2026-10-31", "text": "Vortrag", "eigenbeleg": eb,
        "rows": [{ "konto": a["konto"], "side": "debit", "amount": "5000.00" }, { "konto": "9000", "side": "credit", "amount": "5000.00" }] })).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Vortragskonto"), "{r}");
    // ja-wechsel-016 (shape): all balances at the cut-off date against 9000 in one Buchung are taken.
    i.ok(&t, &m, "buchung.post", json!({ "date": "2026-10-31", "text": "Übernahme der Salden", "eigenbeleg": eb, "rows": [
        { "konto": a["konto"], "side": "debit", "amount": "5000.00" }, { "konto": "6300", "side": "debit", "amount": "20000.00" },
        { "konto": "9000", "side": "credit", "amount": "25000.00" }, { "konto": "9000", "side": "debit", "amount": "25000.00" },
        { "konto": "2900", "side": "credit", "amount": "25000.00" }] })).await;
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": rf["question_id"], "answer": "salden_uebernehmen" }),
    )
    .await;

    let mut profil = i.q(&t, &m, "bank_profile.list", json!({})).await[0]["profile"].clone();
    profil["datumsformat"] = json!("TT_MM_JJJJ");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_profile.create",
            json!({ "name": "Neobank", "profile": profil.clone() }),
        )
        .await;
    assert_eq!(s, 422);
    refused(&r, "validation");
    assert!(r["next_step"].as_str().unwrap().contains("`TT-MM-JJJJ`"), "{r}");
    profil["datumsformat"] = json!("TT-MM-JJJJ");
    i.ok(
        &t,
        &m,
        "bank_profile.create",
        json!({ "name": "Neobank", "profile": profil }),
    )
    .await;
    i.ende().await;
}

/// A CSV file without a balance column (domain review answers 2 and 4 of 2026-11-24, catalog
/// bank-csv-005 to -009): a profile names its headings or says it has none; a saved profile
/// without them takes them from the file once, confirmed. A stated closing balance the file does
/// not lead to refuses it; without one the file is read with the warning saldo_nicht_geprueft,
/// shown on the Bankkonto until the closing balance completes the check. An overlapping second
/// file holds its repeated lines back in one Rückfrage, neither booked nor counted until decided;
/// two equal lines in one file stay two.
#[tokio::test]
async fn csv_without_balance_column() {
    let i = start().await;
    let (t, m) = i.gmbh("ohnesaldo@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let mut profil = json!({
        "trennzeichen": ";", "encoding": "utf-8", "kopfzeilen": 1, "datumsformat": "TT.MM.JJJJ",
        "dezimaltrenner": ",", "tausendertrenner": ".",
        "columns": { "posting_date": 1, "value_date": 2, "remittance_info": 3, "name": 4, "amount": 5 },
        "vorzeichen": { "kind": "im_betrag" },
    });
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_profile.create",
            json!({ "name": "Ohne Angabe", "profile": profil.clone() }),
        )
        .await;
    assert_eq!(s, 422, "a profile saying nothing about headings: {r}");
    profil["ueberschriften"] = json!(["Buchungstag", "Valuta", "Verwendungszweck", "Gegenpartei", "Betrag"]);
    let p = i
        .ok(
            &t,
            &m,
            "bank_profile.create",
            json!({ "name": "Neobank", "profile": profil }),
        )
        .await["profile_id"]
        .clone();
    // A profile saved before headings were required.
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    sqlx::query("update bankprofil set profil = profil - 'ueberschriften' where id = $1::uuid")
        .bind(p.as_str().unwrap())
        .execute(&mut db)
        .await
        .unwrap();
    let (s, r) = i.import(&t, &m, &k, "ohne-saldo-1.csv", Some(&p)).await;
    assert_eq!(s, 422, "{r}");
    assert!(
        r["detail"].as_str().unwrap().contains("Gegenpartei"),
        "the file's headings are shown: {r}"
    );
    let datei1 = json!({ "bank_account_id": k, "content": b64(&datei("ohne-saldo-1.csv")), "profile_id": p, "ueberschriften_uebernehmen": true });
    let mut mit = datei1.clone();
    mit["closing_balance"] = json!("9990.00");
    let (s, r) = i.cmd(&t, &m, "bank_file.import", mit).await;
    assert_eq!(
        s, 409,
        "a stated closing balance the file does not lead to refuses it: {r}"
    );
    let mut texte = vec![];
    de_texte(&r, &mut texte);
    let r = i.ok(&t, &m, "bank_file.import", datei1.clone()).await;
    de_texte(&r, &mut texte);
    assert_eq!(r["rows_new"], 2, "two equal lines in one file are two: {r}");
    assert_eq!(codes(&r), ["headings_adopted", "saldo_nicht_geprueft"]);
    assert_eq!(
        (r["closing_balance"].clone(), r["question_ids"].clone()),
        (Value::Null, json!([])),
        "a warning, no Rückfrage"
    );
    let konto = |l: Value| l["bank_accounts"][0].clone();
    let offen = konto(i.q(&t, &m, "bank_account.list", json!({})).await)["balance_not_checked"].clone();
    assert_eq!(offen.as_array().unwrap().len(), 1);
    let pruefung =
        |e: &str| json!({ "bank_account_id": k, "delivery_id": offen[0]["delivery_id"], "closing_balance": e });
    let (s, r) = i.cmd(&t, &m, "bank_import.check_balance", pruefung("9990.00")).await;
    assert_eq!(s, 409, "a closing balance that does not fit is refused: {r}");
    de_texte(&r, &mut texte);
    let r = i.ok(&t, &m, "bank_import.check_balance", pruefung("9992.00")).await;
    assert_eq!(r["balance_not_checked"], json!([]), "the warning is gone");

    let r = i.import(&t, &m, &k, "ohne-saldo-2.csv", Some(&p)).await.1;
    assert_eq!(
        (r["rows_new"].as_u64(), r["rows_presented"].as_u64()),
        (Some(1), Some(2)),
        "{r}"
    );
    assert_eq!(r["saldo"]["amount"], "10587.00", "held-back lines are not counted");
    assert_eq!(
        r["question_ids"].as_array().unwrap().len(),
        1,
        "one Rückfrage per import"
    );
    de_texte(&r, &mut texte);
    let vorgelegt = r["question_ids"][0].clone();
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": vorgelegt, "answer": "ja" }),
        )
        .await;
    assert_eq!(s, 422);
    let entscheid = |z: Value| json!({ "question_id": vorgelegt, "rows": z });
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.decide_held_back",
            entscheid(json!([{ "nr": 1, "uebernehmen": false }])),
        )
        .await;
    assert_eq!(s, 422, "every line needs an answer");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.decide_held_back",
            entscheid(json!([{ "nr": 1, "uebernehmen": false }, { "nr": 2, "uebernehmen": true }])),
        )
        .await;
    assert_eq!(r["bank_transaction_ids"].as_array().unwrap().len(), 1);
    assert_eq!(
        konto(i.q(&t, &m, "bank_account.list", json!({})).await)["saldo"]["amount"],
        "10583.00"
    );
    // A file with a line before the opening balance of the Bankkonto.
    let spaet = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Zweitkonto", "iban": iban(2), "opening_balance": "100.00", "opened_on": "2026-01-30" }),
        )
        .await["bank_account_id"]
        .clone();
    let mut frueh = datei1.clone();
    frueh["bank_account_id"] = spaet;
    let (s, r) = i.cmd(&t, &m, "bank_file.import", frueh).await;
    assert_eq!(s, 422, "{r}");
    de_texte(&r, &mut texte);
    de_texte(&i.q(&t, &m, "inbox.list", json!({})).await, &mut texte);
    assert!(
        texte.len() >= 6,
        "refusals, warnings and Eingang lines were read: {texte:?}"
    );
    deutsch_formatiert(&texte);
    i.ende().await;
}

/// An MT940 line without booking day in a statement over several days (catalog bank-mt940-010):
/// it counts in the balance and the continuity check at once, so the next statement is accepted
/// while its Rückfrage is open; only its booking day and Buchung wait, the value date is a hint,
/// and the answer must be a day of the statement.
#[tokio::test]
async fn mt940_line_without_booking_day_counts_and_waits_for_its_day() {
    let i = start().await;
    let (t, m) = i.gmbh("buchungstag@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let r = i.import(&t, &m, &k, "ohne-buchungstag.mt940.txt", None).await.1;
    assert_eq!(
        (r["rows_new"].as_u64(), codes(&r)),
        (Some(1), vec!["buchungstag_fehlt".to_string()]),
        "{r}"
    );
    assert_eq!(r["saldo"]["amount"], "10060.00", "the held line counts at once");
    let folgend = format!(
        ":20:MUSTER0022\r\n:25:{}\r\n:28C:22/1\r\n:60F:C260119EUR10060,00\r\n:61:2601200120C500,00NTRFNONREF//BANKREF-0034\r\n:62F:C260120EUR10560,00\r\n-\r\n",
        iban(1)
    );
    let r2 = i
        .ok(
            &t,
            &m,
            "bank_file.import",
            json!({ "bank_account_id": k, "content": b64(folgend.as_bytes()) }),
        )
        .await;
    assert_eq!(
        r2["saldo"]["amount"], "10560.00",
        "the next statement continues while the Rückfrage is open"
    );
    let rf = r["question_ids"][0].clone();
    let tag = |d: &str| json!({ "question_id": rf, "rows": [{ "nr": 1, "posting_date": d }] });
    let (s, _) = i
        .cmd(&t, &m, "bank_transaction.set_posting_date", tag("2026-01-15"))
        .await;
    assert_eq!(s, 422, "the day of the opening balance is no day of the statement");
    i.ok(&t, &m, "bank_transaction.set_posting_date", tag("2026-01-17"))
        .await;
    let u = i.umsaetze(&t, &m).await;
    assert!(
        u.as_array()
            .unwrap()
            .iter()
            .any(|z| z["posting_date"] == "2026-01-17" && z["value_date"] == "2026-01-16"),
        "{u}"
    );
    let kl = i.q(&t, &m, "bank_account.list", json!({})).await;
    assert_eq!(
        kl["bank_accounts"][0]["saldo"]["amount"], "10560.00",
        "dating it changes no balance"
    );
    i.ende().await;
}

/// An MT940 statement whose opening balance has no date (catalog bank-mt940-011): accepted, its
/// lines held and counted, one Rückfrage for the date; after the answer the line with month and
/// day is booked, the one without waits per bank-mt940-010.
#[tokio::test]
async fn mt940_without_opening_date_asks_once() {
    let i = start().await;
    let (t, m) = i.gmbh("anfangsdatum@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let datei = format!(
        ":20:MUSTER0030\r\n:25:{}\r\n:28C:1/1\r\n:60F:C000000EUR10000,00\r\n:61:2601160116C2500,00NTRFNONREF//BANKREF-0041\r\n:61:260118D60,00NCHGNONREF//BANKREF-0042\r\n:62F:C260119EUR12440,00\r\n-\r\n",
        iban(1)
    );
    let r = i
        .ok(
            &t,
            &m,
            "bank_file.import",
            json!({ "bank_account_id": k, "content": b64(datei.as_bytes()) }),
        )
        .await;
    assert_eq!(
        (r["rows_new"].as_u64(), codes(&r)),
        (Some(0), vec!["anfangsdatum_fehlt".to_string()]),
        "{r}"
    );
    assert_eq!(
        (
            r["question_ids"].as_array().unwrap().len(),
            r["saldo"]["amount"].clone()
        ),
        (1, json!("12440.00"))
    );
    let rf = r["question_ids"][0].clone();
    let (s, _) = i.cmd(&t, &m, "question.withdraw", json!({ "question_id": rf })).await;
    assert_eq!(s, 422, "lines that count in the balance are not withdrawn");
    let a = i
        .ok(
            &t,
            &m,
            "bank_import.set_start_date",
            json!({ "question_id": rf, "date": "2026-01-15" }),
        )
        .await;
    assert_eq!(
        (
            a["bank_transaction_ids"].as_array().unwrap().len(),
            a["question_ids"].as_array().unwrap().len()
        ),
        (1, 1),
        "{a}"
    );
    let u = i.umsaetze(&t, &m).await;
    assert_eq!(u[0]["posting_date"], "2026-01-16", "{u}");
    let kl = i.q(&t, &m, "bank_account.list", json!({})).await;
    assert_eq!(kl["bank_accounts"][0]["saldo"]["amount"], "12440.00");
    i.ende().await;
}

/// The items of a batch entry show as one statement entry (its bank reference and total with each
/// item) and carry their end-to-end references.
#[tokio::test]
async fn a_batch_entry_groups_its_items() {
    let i = start().await;
    let (t, m) = i.gmbh("sammler@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let tx = |b: &str, r: &str| {
        format!(
            r#"<TxDtls><Refs><EndToEndId>{r}</EndToEndId></Refs><Amt Ccy="EUR">{b}</Amt><CdtDbtInd>CRDT</CdtDbtInd></TxDtls>"#
        )
    };
    let bal = |c: &str, b: &str| {
        format!(
            r#"<Bal><Tp><CdOrPrtry><Cd>{c}</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">{b}</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2026-01-16</Dt></Dt></Bal>"#
        )
    };
    let datei = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.08"><BkToCstmrStmt><GrpHdr><MsgId>M</MsgId><CreDtTm>2026-01-16T20:00:00+01:00</CreDtTm></GrpHdr><Stmt><Id>S</Id><ElctrncSeqNb>2</ElctrncSeqNb><Acct><Id><IBAN>{}</IBAN></Id><Ccy>EUR</Ccy></Acct>{}{}<Ntry><Amt Ccy="EUR">600.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Sts><Cd>BOOK</Cd></Sts><BookgDt><Dt>2026-01-16</Dt></BookgDt><AcctSvcrRef>BANKREF-0005</AcctSvcrRef><NtryDtls>{}{}{}</NtryDtls></Ntry></Stmt></BkToCstmrStmt></Document>"#,
        iban(1),
        bal("OPBD", "10000.00"),
        bal("CLBD", "10600.00"),
        tx("100.00", "RE-2026-0001"),
        tx("200.00", "RE-2026-0002"),
        tx("300.00", "RE-2026-0003")
    );
    i.ok(
        &t,
        &m,
        "bank_file.import",
        json!({ "bank_account_id": k, "content": b64(datei.as_bytes()) }),
    )
    .await;
    let u = i.umsaetze(&t, &m).await;
    let u = u.as_array().unwrap();
    assert_eq!(u.len(), 3);
    for (z, r) in u.iter().zip(["RE-2026-0001", "RE-2026-0002", "RE-2026-0003"]) {
        assert_eq!(
            z["eintrag"],
            json!({ "bank_reference": "BANKREF-0005", "amount": "600.00" }),
            "{z}"
        );
        assert_eq!(z["ende_zu_ende_referenz"], r);
    }
    i.ende().await;
}

/// ADR 0051: the statement of the bank port goes the way of `bank_transaction.deliver` (kept as a
/// Beleg, known lines skipped, continuity checked); a provider that fails or answers in another
/// currency stores nothing.
#[tokio::test]
async fn the_bank_port_fetches_a_statement_into_the_import_path() {
    use decuma_ports::bank::{BankAccountInfo, BankBalance, BankStatement, BankTransaction};
    let i = start().await;
    let (t, m) = i.gmbh("bankport@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let d = |s: &str| s.parse().unwrap();
    let a = |s: &str| s.parse().unwrap();
    let konto = |currency: &str| BankAccountInfo {
        iban: iban(1),
        name: Some("Geschäftskonto".into()),
        currency: currency.into(),
    };
    let auszug = |currency: &str| BankStatement {
        currency: currency.into(),
        opening_balance: BankBalance {
            date: d("2026-01-15"),
            amount: a("10000.00"),
        },
        closing_balance: BankBalance {
            date: d("2026-01-16"),
            amount: a("10750.00"),
        },
        transactions: vec![
            BankTransaction {
                booking_date: d("2026-01-15"),
                amount: a("800.00"),
                name: Some("Beispiel AG".into()),
                reference_text: Some("Rechnung 1".into()),
                bank_reference: Some("R1".into()),
                ..Default::default()
            },
            BankTransaction {
                booking_date: d("2026-01-16"),
                amount: a("-50.00"),
                reference_text: Some("Kontoführung".into()),
                bank_reference: Some("R2".into()),
                ..Default::default()
            },
        ],
    };
    let p = json!({ "bank_account_id": k, "first_day": "2026-01-15", "last_day": "2026-01-16" });

    // A provider without the account's statement: refused, nothing stored.
    i.bank.set(konto("EUR"), None);
    let (s, r) = i.cmd(&t, &m, "bank_transaction.fetch", p.clone()).await;
    assert_eq!(s, 409, "{r}");
    refused(&r, "conflict");
    i.bank.set(konto("USD"), Some(auszug("USD")));
    let (s, r) = i.cmd(&t, &m, "bank_transaction.fetch", p.clone()).await;
    assert_eq!(s, 422, "{r}");
    refused(&r, "validation");
    assert_eq!(i.umsaetze(&t, &m).await.as_array().unwrap().len(), 0);

    i.bank.set(konto("EUR"), Some(auszug("EUR")));
    let konten = i.q(&t, &m, "bank_connection.accounts", json!({})).await;
    assert_eq!(konten[0]["iban"], iban(1), "{konten}");
    let r = i.ok(&t, &m, "bank_transaction.fetch", p.clone()).await;
    assert_eq!(
        (r["format"].as_str(), r["rows_new"].as_u64(), &r["saldo"]["amount"]),
        (Some("api"), Some(2), &json!("10750.00")),
        "{r}"
    );
    let beleg = r["beleg_id"].clone();
    let r = i.ok(&t, &m, "bank_transaction.fetch", p).await;
    assert_eq!(
        (r["rows_new"].as_u64(), r["rows_known"].as_u64()),
        (Some(0), Some(2)),
        "{r}"
    );
    assert_eq!(r["beleg_id"], beleg, "the same statement again reuses its Beleg");
    assert_eq!(i.umsaetze(&t, &m).await.as_array().unwrap().len(), 2);

    // A fetched debit that pays a rate of a recurring expense books it, as a delivered one does
    // (the mark BOOKS_BELEGE, without which the booking is refused).
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let l = i.ok(&t, &m, "business_partner.create", json!({ "roles": ["lieferant"], "name": "Muster Leasing GmbH", "street": "Leasingweg 1", "postal_code": "12345", "city": "Musterstadt" })).await;
    let datei = i
        .ok(
            &t,
            &m,
            "file.store",
            json!({ "media_type": "application/pdf", "content": b64(b"%PDF-1.4\n% Vertrag V-0001\n%%EOF\n") }),
        )
        .await;
    let vertrag = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [datei["hash"]] })).await;
    let f = i.ok(&t, &m, "recurring_expense.create", json!({ "supplier_id": l["business_partner_id"], "category": "miete_mit_ust",
        "brutto": "1190.00", "netto": "1000.00", "steuer": "190.00", "steuersatz": "19", "zeitraum_je_rate": false,
        "angaben": { "issuer_postal_address": "Leasingweg 1, 12345 Musterstadt", "issuer_steuernummer": "Muster-Steuernummer-L",
            "empfaenger": "Muster GmbH", "recipient_postal_address": "Musterstraße 1, 12345 Musterstadt",
            "rechnungsnummer": "V-0001", "leistung": "Leasing eines Kopiergeräts" },
        "intervall": "monat", "erster_termin": "2026-02-01", "vertrag_beleg_id": vertrag["beleg_id"], "vertragsdatum": "2026-01-20" })).await;
    decuma_server::takt(&i.app).await;
    let saldo = |amount: &str| BankBalance {
        date: d("2026-02-02"),
        amount: a(amount),
    };
    let miete = BankStatement {
        currency: "EUR".into(),
        opening_balance: saldo("10750.00"),
        closing_balance: saldo("9560.00"),
        transactions: vec![BankTransaction {
            booking_date: d("2026-02-02"),
            amount: a("-1190.00"),
            name: Some("Muster Leasing GmbH".into()),
            reference_text: Some("V-0001 Februar".into()),
            bank_reference: Some("R3".into()),
            ..Default::default()
        }],
    };
    i.bank.set(konto("EUR"), Some(miete));
    let p = json!({ "bank_account_id": k, "first_day": "2026-02-02", "last_day": "2026-02-02" });
    i.ok(&t, &m, "bank_transaction.fetch", p).await;
    let f = i
        .q(
            &t,
            &m,
            "recurring_expense.get",
            json!({ "recurring_expense_id": f["recurring_expense_id"] }),
        )
        .await;
    assert!(f["laeufe"][0]["buchung_id"].is_string(), "{f}");
    i.ende().await;
}

/// The owner's connection, reading as Mandant `m` under forced row-level security.
async fn als_owner(i: &I, m: &str) -> sqlx::PgConnection {
    use sqlx::Connection;
    let mut o = sqlx::PgConnection::connect_with(&i.db.owner).await.unwrap();
    sqlx::query("select set_config('decuma.mandant_id', $1, false)")
        .bind(m)
        .execute(&mut o)
        .await
        .unwrap();
    o
}

/// Runs the data step of `decuma migrate` as the owner; returns the Rückfragen it opened.
async fn recompute_line_ids(i: &I) -> usize {
    let owner = decuma_store::connect_with(i.db.owner.clone()).await.unwrap();
    let n = decuma_buchhaltung::bank::recompute_line_ids(&owner).await.unwrap();
    owner.close().await;
    n
}

/// ADR 0060, the migration on held lines: lines stored with the identity of ADR 0027 (raw
/// reference text) get the normalised one; two lines of one delivery that only differ by wrapping
/// become two ranks of one identity; such a pair from two deliveries (read twice before the rule)
/// gets one Rückfrage `bankumsatz_doppelt`, once. A later read with the unwrapped text knows all of
/// them by identity (no counterparty given, so nothing is paired).
#[tokio::test]
async fn the_migration_recomputes_the_identity_of_held_lines() {
    let i = start().await;
    let (t, m) = i.gmbh("migration60@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let lieferung = |zeilen: &[(&str, &str)], ende: &str, source: &str| {
        let u: Vec<Value> = zeilen
            .iter()
            .map(|(b, text)| json!({ "posting_date": "2026-01-16", "amount": b, "remittance_info": text }))
            .collect();
        json!({ "bank_account_id": k, "source": source,
                "opening_balance": { "amount": "10000.00", "date": "2026-01-15" },
                "closing_balance": { "amount": ende, "date": "2026-01-16" }, "umsaetze": u })
    };
    let erst = [
        ("-850.00", "Miete Maerz;\nObjekt 12"),
        ("-5.00", "Gebuehr; Januar"),
        ("-5.00", "Gebuehr Januar"),
    ];
    let r = i
        .ok(&t, &m, "bank_transaction.deliver", lieferung(&erst, "9140.00", "api"))
        .await;
    assert_eq!(r["rows_new"], 3, "{r}");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.deliver",
            lieferung(
                &[&erst[..], &[("-850.00", "Miete Maerz Objekt 99")]].concat(),
                "8290.00",
                "api",
            ),
        )
        .await;
    assert_eq!(r["rows_new"], 1, "{r}");
    // As stored before the rule: the second rent the same payment unwrapped, identities of ADR 0027.
    let mut o = als_owner(&i, &m).await;
    sqlx::raw_sql(
        "alter table bankumsatz disable trigger insert_only;
         update bankumsatz set verwendungszweck = 'MIETE Maerz Objekt 12' where verwendungszweck = 'Miete Maerz Objekt 99';
         update bankumsatz set kennung = sha256(convert_to(buchungstag::text || '|' || betrag::text || '|' || verwendungszweck || '|1', 'UTF8'));
         alter table bankumsatz enable trigger insert_only;",
    )
    .execute(&mut o)
    .await
    .unwrap();
    assert_eq!(recompute_line_ids(&i).await, 1);
    assert_eq!(recompute_line_ids(&i).await, 0, "idempotent, asked once");
    let frage: Uuid = sqlx::query_scalar("select id from rueckfrage where art = 'bankumsatz_doppelt'")
        .fetch_one(&mut o)
        .await
        .unwrap();
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": frage, "answer": "dieselbe_zahlung" }),
    )
    .await;
    let wieder = [
        ("-850.00", "miete maerz objekt 12"),
        ("-5.00", "GEBUEHR  Januar"),
        ("-5.00", "Gebuehr Januar"),
        ("-850.00", "Miete Maerz; Objekt 12"),
    ];
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.deliver",
            lieferung(&wieder, "8290.00", "fetch"),
        )
        .await;
    assert_eq!(
        (
            r["rows_new"].as_u64(),
            r["rows_known"].as_u64(),
            r["rows_paired"].as_u64()
        ),
        (Some(0), Some(4), Some(0)),
        "{r}"
    );
    i.ende().await;
}

/// Issue #44: one rent of the 16th stored twice before the rule of ADR 0060 (a second delivery
/// brought it with another wrapping), so the Bankkonto holds 8,300.00 where the bank says 9,150.00;
/// `decuma migrate` asks with a Rückfrage `bankumsatz_doppelt`. Returns (earlier line, duplicate).
async fn zweimal_gespeichert(i: &I, t: &str, m: &str, k: &str) -> (String, String) {
    let lieferung = |texte: &[&str], ende: &str| {
        let u: Vec<Value> = texte
            .iter()
            .map(|text| json!({ "posting_date": "2026-01-16", "amount": "-850.00", "remittance_info": text }))
            .collect();
        json!({ "bank_account_id": k, "source": "api",
                "opening_balance": { "amount": "10000.00", "date": "2026-01-15" },
                "closing_balance": { "amount": ende, "date": "2026-01-16" }, "umsaetze": u })
    };
    i.ok(
        t,
        m,
        "bank_transaction.deliver",
        lieferung(&["Miete Maerz;\nObjekt 12"], "9150.00"),
    )
    .await;
    let r = i
        .ok(
            t,
            m,
            "bank_transaction.deliver",
            lieferung(&["Miete Maerz;\nObjekt 12", "Miete Maerz Objekt 99"], "8300.00"),
        )
        .await;
    assert_eq!(r["rows_new"], 1, "{r}");
    let mut o = als_owner(i, m).await;
    sqlx::raw_sql(
        "alter table bankumsatz disable trigger insert_only;
         update bankumsatz set verwendungszweck = 'MIETE Maerz Objekt 12' where verwendungszweck = 'Miete Maerz Objekt 99';
         alter table bankumsatz enable trigger insert_only;",
    )
    .execute(&mut o)
    .await
    .unwrap();
    assert_eq!(recompute_line_ids(i).await, 1);
    let id = |text: &'static str| {
        sqlx::query_scalar::<_, String>("select id::text from bankumsatz where verwendungszweck = $1").bind(text)
    };
    (
        id("Miete Maerz;\nObjekt 12").fetch_one(&mut o).await.unwrap(),
        id("MIETE Maerz Objekt 12").fetch_one(&mut o).await.unwrap(),
    )
}

/// Issue #44: the duplicate makes a later statement with balances a Konflikt (ADR 0027). Answered
/// "same payment", the answer and the case offer retiring it; retired, it no longer counts, its
/// Vorgänge are closed, and the later statement continues.
#[tokio::test]
async fn a_retired_duplicate_no_longer_breaks_the_balance_continuity() {
    let i = start().await;
    let (t, m) = i.gmbh("stilllegen@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let (erste, doppelt) = zweimal_gespeichert(&i, &t, &m, &k).await;
    let spaeter = json!({ "bank_account_id": k, "source": "api",
        "opening_balance": { "amount": "9150.00", "date": "2026-01-16" },
        "closing_balance": { "amount": "9050.00", "date": "2026-01-20" },
        "umsaetze": [{ "posting_date": "2026-01-20", "amount": "-100.00", "remittance_info": "Strom Januar" }] });
    let (s, r) = i.cmd(&t, &m, "bank_transaction.deliver", spaeter.clone()).await;
    assert_eq!(s, 409, "{r}");
    let mut o = als_owner(&i, &m).await;
    let frage: Uuid = sqlx::query_scalar("select id from rueckfrage where art = 'bankumsatz_doppelt'")
        .fetch_one(&mut o)
        .await
        .unwrap();
    let r = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": frage, "answer": "dieselbe_zahlung" }),
        )
        .await;
    assert_eq!(
        r["warnings"][0]["next_command"], "bank_transaction.retire_duplicate",
        "{r}"
    );
    let fall = json!({ "case_id": r["case_id"] });
    let v = i.q(&t, &m, "case.get", fall.clone()).await;
    assert_eq!(
        (
            v["next_step"]["code"].as_str(),
            v["bank_transaction_id"].as_str(),
            v["duplicate_of"].as_str()
        ),
        (Some("retire_duplicate"), Some(doppelt.as_str()), Some(erste.as_str())),
        "{v}"
    );
    assert_eq!(
        v["questions"][0]["antworten"][0]["text"], "Ja, dieselbe Zahlung, zweimal eingelesen",
        "the answer shows its label, not its code: {v}"
    );
    i.ok(
        &t,
        &m,
        "bank_transaction.retire_duplicate",
        json!({ "bank_transaction_id": doppelt, "original_id": erste, "reason": "Dieselbe Miete, zweimal eingelesen" }),
    )
    .await;
    let offen: i64 = sqlx::query_scalar(
        "select count(*) from vorgang v join bankumsatz_vorgang bv on bv.vorgang_id = v.id
          where bv.umsatz_id = $1::uuid and v.zustand <> 'erledigt_ohne_buchung'",
    )
    .bind(&doppelt)
    .fetch_one(&mut o)
    .await
    .unwrap();
    assert_eq!(offen, 0, "a retired line opens no Vorgang");
    let r = i.ok(&t, &m, "bank_transaction.deliver", spaeter).await;
    assert_eq!(r["rows_new"], 1, "{r}");
    let v = i.q(&t, &m, "case.get", fall).await;
    assert_eq!(v["next_step"]["code"], "keiner", "{v}");
    i.ende().await;
}

/// Issue #44: retiring deletes nothing. The line and its mark with the reason stay in the data
/// access export (GoBD Rz. 108, 173), the Command in the Command-Log; only the lists leave it out.
#[tokio::test]
async fn a_retired_duplicate_stays_in_the_export_and_the_audit_trail() {
    let i = start().await;
    let (t, m) = i.gmbh("stilllegen-export@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let (erste, doppelt) = zweimal_gespeichert(&i, &t, &m, &k).await;
    i.ok(
        &t,
        &m,
        "bank_transaction.retire_duplicate",
        json!({ "bank_transaction_id": doppelt, "original_id": erste, "reason": "Zweimal eingelesen" }),
    )
    .await;
    assert_eq!(i.umsaetze(&t, &m).await.as_array().unwrap().len(), 1);
    let mut o = als_owner(&i, &m).await;
    let geloggt: i64 = sqlx::query_scalar(
        "select count(*) from command_log where command = 'bank_transaction.retire_duplicate'
            and payload->>'reason' = 'Zweimal eingelesen'",
    )
    .fetch_one(&mut o)
    .await
    .unwrap();
    assert_eq!(geloggt, 1);
    let r = i.ok(&t, &m, "mandant.export", json!({})).await;
    let zip = i
        .http
        .get(format!("{}{}", i.url, r["download_url"].as_str().unwrap()))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip.to_vec())).unwrap();
    let mut lesen = |n: &str| {
        let mut b = String::new();
        std::io::Read::read_to_string(&mut z.by_name(n).unwrap(), &mut b).unwrap();
        b
    };
    let marke = lesen("tabellen/bankumsatz_duplicate.json");
    assert!(lesen("tabellen/bankumsatz.json").contains(&doppelt), "the row stays");
    assert!(
        marke.contains(&doppelt) && marke.contains("Zweimal eingelesen"),
        "{marke}"
    );
    i.ende().await;
}

/// ADR 0060 through the API: a delivery marked `source: fetch` pairs a line without bank
/// reference with a held line of the same day, amount and counterparty silently (counted in
/// `rows_paired`, no Rückfrage); a line before `bookkeeping_start` is stored but opens no Vorgang,
/// a line from the start on does (ADR 0058).
#[tokio::test]
async fn a_fetched_delivery_pairs_silently_and_lines_before_the_start_open_no_vorgang() {
    let i = start().await;
    let (t, m) = i.gmbh("abruf59@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let zeile = |tag: &str, text: &str, referenz: Option<&str>| {
        json!({ "posting_date": tag, "amount": "-40.00", "iban": iban(3), "name": "Muster Parkhaus GmbH",
                "remittance_info": text, "bank_reference": referenz })
    };
    let datei = json!({ "bank_account_id": k,
        "opening_balance": { "amount": "10000.00", "date": "2026-01-15" },
        "closing_balance": { "amount": "9960.00", "date": "2026-01-16" },
        "umsaetze": [zeile("2026-01-16", "Parkhaus 01/26", Some("AV-1"))] });
    i.ok(&t, &m, "bank_transaction.deliver", datei).await;
    let abruf = json!({ "bank_account_id": k, "source": "fetch", "bookkeeping_start": "2026-01-17",
        "opening_balance": { "amount": "10000.00", "date": "2026-01-15" },
        "closing_balance": { "amount": "9880.00", "date": "2026-01-17" },
        "umsaetze": [zeile("2026-01-16", "PARKHAUS", None), zeile("2026-01-16", "Parkhaus 2", None),
                     zeile("2026-01-17", "Parkhaus 3", None)] });
    let r = i.ok(&t, &m, "bank_transaction.deliver", abruf).await;
    assert_eq!(
        (
            r["rows_new"].as_u64(),
            r["rows_known"].as_u64(),
            r["rows_paired"].as_u64()
        ),
        (Some(2), Some(1), Some(1)),
        "{r}"
    );
    assert_eq!(r["question_ids"], json!([]), "{r}");
    let mut o = als_owner(&i, &m).await;
    let mit_vorgang: Vec<String> = sqlx::query_scalar(
        "select u.verwendungszweck from bankumsatz u join bankumsatz_vorgang v on v.umsatz_id = u.id
          where u.verwendungszweck in ('Parkhaus 2', 'Parkhaus 3')",
    )
    .fetch_all(&mut o)
    .await
    .unwrap();
    assert_eq!(mit_vorgang, ["Parkhaus 3"]);
    i.ende().await;
}

/// A CSV profile and a file of five lines as a bank's portal exports them: no bank reference, no
/// IBAN, a name cut short or none; two equal parking fees on one day.
async fn csv_datei(i: &I, t: &str, m: &str, k: &str) -> Value {
    csv_zeilen(
        i,
        t,
        m,
        k,
        "20.01.2026;20.01.2026;Miete Januar;Muster Vermietung Gmb;-850,00\n\
         21.01.2026;21.01.2026;Kontofuehrung;;-9,90\n\
         22.01.2026;22.01.2026;Parkhaus;Muster Parkhaus GmbH;-40,00\n\
         22.01.2026;22.01.2026;Parkhaus;Muster Parkhaus GmbH;-40,00\n\
         23.01.2026;23.01.2026;Strom Januar;Muster Energie;-60,00\n",
    )
    .await
}

/// A CSV file of these lines (Buchungstag;Valuta;Verwendungszweck;Gegenpartei;Betrag), its profile
/// created first.
async fn csv_zeilen(i: &I, t: &str, m: &str, k: &str, zeilen: &str) -> Value {
    let profil = json!({
        "trennzeichen": ";", "encoding": "utf-8", "kopfzeilen": 1, "datumsformat": "TT.MM.JJJJ",
        "dezimaltrenner": ",", "tausendertrenner": ".",
        "columns": { "posting_date": 1, "value_date": 2, "remittance_info": 3, "name": 4, "amount": 5 },
        "vorzeichen": { "kind": "im_betrag" },
        "ueberschriften": ["Buchungstag", "Valuta", "Verwendungszweck", "Gegenpartei", "Betrag"],
    });
    let p = i
        .ok(
            t,
            m,
            "bank_profile.create",
            json!({ "name": "Muster CSV", "profile": profil }),
        )
        .await["profile_id"]
        .clone();
    let csv = format!("Buchungstag;Valuta;Verwendungszweck;Gegenpartei;Betrag\n{zeilen}");
    let r = i
        .ok(
            t,
            m,
            "bank_file.import",
            json!({ "bank_account_id": k, "content": b64(csv.as_bytes()), "profile_id": p }),
        )
        .await;
    assert_eq!(r["rows_new"], zeilen.lines().count(), "{r}");
    r
}

/// The same bookings fetched live (entry reference, IBAN, full name, the provider's text), `shift`
/// days later than the file's; the energy line with another text; a new line after them.
fn abruf(k: &str, shift: u64) -> Value {
    let tag = |d: &str| (d.parse::<chrono::NaiveDate>().unwrap() + chrono::Days::new(shift)).to_string();
    let z = |d: &str, betrag: &str, text: &str, name: Option<&str>, r: &str| {
        json!({ "posting_date": tag(d), "amount": betrag, "name": name, "iban": name.map(|_| iban(3)),
                "remittance_info": text, "bank_reference": r })
    };
    json!({ "bank_account_id": k, "source": "fetch", "umsaetze": [
        z("2026-01-20", "-850.00", "SVWZ+Miete Januar EREF+M1", Some("Muster Vermietung GmbH"), "E1"),
        z("2026-01-21", "-9.90", "Entgelt Kontofuehrung", None, "E2"),
        z("2026-01-22", "-40.00", "PARKHAUS TICKET", Some("Muster Parkhaus GmbH"), "E3"),
        z("2026-01-22", "-40.00", "PARKHAUS TICKET", Some("Muster Parkhaus GmbH"), "E4"),
        z("2026-01-23", "-60.00", "Abschlag 0815", Some("Muster Energie AG"), "E5"),
        z("2026-01-24", "-12.00", "Porto", Some("Muster Post AG"), "E6") ] })
}

async fn zahlen(o: &mut sqlx::PgConnection) -> (i64, i64, i64) {
    sqlx::query_as(
        "select (select count(*) from bankumsatz), (select count(*) from vorgang), (select count(*) from buchung)",
    )
    .fetch_one(o)
    .await
    .unwrap()
}

/// ADR 0060, amended 2026-12-04. Source: GoBD Rz. 36 and 40, § 146 Abs. 1 Satz 1 AO, § 239 Abs. 2
/// HGB (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Belege ohne Buchung am Jahresende"):
/// one payment is recorded once; kb banking/kontoauszugsformate-camt-und-mt940.md, "CSV-Profile": a
/// line no rule decides is presented, neither booked nor counted. A fetch after a CSV file of the
/// same bookings stores no line twice and opens no Vorgang for them, a file line booked already
/// included; the line with another text waits in the Rückfrage with the file line as hint; the next
/// daily read asks nothing again; another Bankkonto is never matched.
#[tokio::test]
async fn a_fetch_after_a_csv_file_adds_no_line_twice() {
    let i = start().await;
    let (t, m) = i.gmbh("dateiabruf@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    let datei = csv_datei(&i, &t, &m, &k).await;
    let eb = json!({ "rationale": "Die Bank stellt keine Rechnung aus", "empfaenger": "Musterbank", "zweck": "Kontoführung" });
    i.ok(
        &t,
        &m,
        "bank_transaction.clarify",
        json!({ "bank_transaction_id": datei["bank_transaction_ids"][1], "answer": "kein_beleg", "category": "bankgebuehren", "eigenbeleg": eb }),
    )
    .await;
    let mut o = als_owner(&i, &m).await;
    let vorher = zahlen(&mut o).await;
    let r = i.ok(&t, &m, "bank_transaction.deliver", abruf(&k, 0)).await;
    assert_eq!(
        (
            r["rows_new"].as_u64(),
            r["rows_paired"].as_u64(),
            r["rows_presented"].as_u64()
        ),
        (Some(1), Some(4), Some(1)),
        "{r}"
    );
    let nachher = zahlen(&mut o).await;
    assert_eq!(
        (nachher.0 - vorher.0, nachher.1 - vorher.1, nachher.2 - vorher.2),
        (1, 2, 0),
        "one new line with its Vorgang, one Rückfrage of the held-back line, no Buchung"
    );
    let bezug: Value = sqlx::query_scalar("select bezug from rueckfrage where art = 'bankumsaetze_vorgelegt'")
        .fetch_one(&mut o)
        .await
        .unwrap();
    let z = &bezug["zeilen"][0];
    assert_eq!(z["possible_duplicate_of"], datei["bank_transaction_ids"][4], "{bezug}");
    assert!(
        z["hint"]
            .as_str()
            .unwrap()
            .starts_with("Möglicherweise schon aus der Datei vom"),
        "{bezug}"
    );
    let r = i.ok(&t, &m, "bank_transaction.deliver", abruf(&k, 0)).await;
    assert_eq!(
        (r["rows_new"].as_u64(), r["rows_presented"].as_u64()),
        (Some(0), Some(0)),
        "the daily overlap: {r}"
    );
    // Review rev-dedup M5: answered as the same line, it is not asked again by the next overlap.
    let frage: String = sqlx::query_scalar("select id::text from rueckfrage where art = 'bankumsaetze_vorgelegt'")
        .fetch_one(&mut o)
        .await
        .unwrap();
    i.ok(
        &t,
        &m,
        "bank_transaction.decide_held_back",
        json!({ "question_id": frage, "rows": [{ "nr": 1, "uebernehmen": false }] }),
    )
    .await;
    let r = i.ok(&t, &m, "bank_transaction.deliver", abruf(&k, 0)).await;
    let fragen: i64 = sqlx::query_scalar("select count(*) from rueckfrage where art = 'bankumsaetze_vorgelegt'")
        .fetch_one(&mut o)
        .await
        .unwrap();
    assert_eq!(
        (r["rows_new"].as_u64(), r["rows_presented"].as_u64(), fragen),
        (Some(0), Some(0), 1),
        "after the answer: {r}"
    );
    let k2 = i.bankkonto(&t, &m, 2).await;
    let r = i.ok(&t, &m, "bank_transaction.deliver", abruf(&k2, 0)).await;
    assert_eq!(
        (r["rows_new"].as_u64(), r["rows_paired"].as_u64()),
        (Some(6), Some(0)),
        "{r}"
    );
    i.ende().await;
}

/// ADR 0060, amended 2026-12-04, the repair: lines a fetch stored a second time before the rule
/// (made here by a fetch 8 days later moved back to the file's days) are listed by a query that
/// writes nothing, then marked by the Inhaber: they leave lists and balance, their Vorgang is
/// closed, nothing is deleted (a Bankumsatz is insert-only, ADR 0027; a deletion mark, logged: § 146
/// Abs. 4 AO, GoBD Rz. 59 and 110), and the data access export keeps them with their mark (GoBD Rz.
/// 108, 173; review rev-dedup M1). A booked one is listed and left; the line with another text is
/// held back for the person (kb banking/kontoauszugsformate-camt-und-mt940.md, "CSV-Profile"; M4).
/// A mark is taken back by a row of its own (H3); a key cannot run the repair (M2); a later read of
/// the same bookings adds nothing.
#[tokio::test(flavor = "multi_thread")]
async fn mark_duplicates_marks_untouched_lines_read_twice() {
    let i = start().await;
    let (t, m) = i.gmbh("doppelt@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    csv_datei(&i, &t, &m, &k).await;
    i.clock.set("2026-02-02T10:00:00Z".parse().unwrap());
    let r = i.ok(&t, &m, "bank_transaction.deliver", abruf(&k, 8)).await;
    assert_eq!(r["rows_new"], 6, "{r}");
    let mut o = als_owner(&i, &m).await;
    zurueckdatieren(&mut o).await;
    let e3 = umsatz_id(&mut o, "E3").await;
    let eb = json!({ "rationale": "Parkschein verloren", "empfaenger": "Muster Parkhaus GmbH", "zweck": "Parken" });
    i.ok(
        &t,
        &m,
        "bank_transaction.clarify",
        json!({ "bank_transaction_id": e3, "answer": "kein_beleg", "category": "bankgebuehren", "eigenbeleg": eb }),
    )
    .await;
    let zeilen = i.umsaetze(&t, &m).await.as_array().unwrap().len();
    let vorher = eintraege(&mut o).await;
    let liste = json!({ "bank_account_id": k });
    let probe = i.q(&t, &m, "bank_transaction.list_duplicates", liste.clone()).await;
    fn aktionen(r: &Value) -> Vec<&str> {
        r["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["action"].as_str().unwrap())
            .collect()
    }
    assert_eq!(
        (
            probe["marked"].as_u64(),
            probe["held"].as_u64(),
            probe["left"].as_u64(),
            aktionen(&probe)
        ),
        (
            Some(3),
            Some(1),
            Some(1),
            vec!["mark", "mark", "booked", "mark", "hold"]
        ),
        "{probe}"
    );
    assert_eq!(probe["rows"][0]["original_source"], "file", "{probe}");
    // Each line names its Vorgang, the Vorgang's Rückfragen, and what the repair does to it.
    let fall = &probe["rows"][0]["cases"][0];
    assert_eq!(
        (
            fall["on_apply"].as_str(),
            fall["questions"][0]["state"].as_str(),
            probe["rows"][2]["cases"][0]["on_apply"].as_str()
        ),
        (Some("closed_bankumsatz_doppelt"), Some("offen"), Some("unchanged")),
        "{probe}"
    );
    // The Inhaber runs it with the CLI and the session of `decuma login` (a token of a person).
    let cli = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args([
            "bank_transaction.list_duplicates",
            "--payload",
            &liste.to_string(),
            "--output",
            "json",
        ])
        .env("DECUMA_URL", &i.url)
        .env("DECUMA_API_KEY", &t)
        .env("DECUMA_MANDANT", &m)
        .output()
        .unwrap();
    assert!(
        cli.status.success() && String::from_utf8_lossy(&cli.stdout).contains("closed_bankumsatz_doppelt"),
        "{} {}",
        String::from_utf8_lossy(&cli.stdout),
        String::from_utf8_lossy(&cli.stderr)
    );
    assert!(
        probe["rows"][0].get("amount").is_none(),
        "no amounts in the list: {probe}"
    );
    assert_eq!(
        (
            i.umsaetze(&t, &m).await.as_array().unwrap().len(),
            eintraege(&mut o).await
        ),
        (zeilen, vorher),
        "the list changes nothing and logs nothing"
    );
    // A program cannot run the repair, whatever its rights. Creating the key needs the step-up.
    decuma_server::step_up(&i.app, &t, PASSWORT).await.unwrap();
    let (_, key) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Skript", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let (s, r) = i
        .cmd(
            key["token"].as_str().unwrap(),
            &m,
            "bank_transaction.mark_duplicates",
            json!({ "bank_account_id": k, "digest": probe["digest"] }),
        )
        .await;
    assert_ne!(s, 200, "{r}");
    // A person with Verwalten runs neither the repair nor its undo: both stay the Inhaber's (ADR 0060, 0061).
    let verwalter = i.member(&t, &m, "verwalter-doppelt@example.org").await;
    for (name, p) in [
        (
            "bank_transaction.mark_duplicates",
            json!({ "bank_account_id": k, "digest": probe["digest"] }),
        ),
        (
            "bank_transaction.unmark_duplicate",
            json!({ "bank_transaction_id": Uuid::new_v4() }),
        ),
    ] {
        let (s, r) = i.cmd(&verwalter, &m, name, p).await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{name}: {r}");
    }
    // A key the Inhaber let decide for her runs it (ADR 0061): the sum of the lines it marks or
    // holds back counts against the amount limit.
    let (_, agent) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write", "decision"] }),
        )
        .await;
    let agent = agent["token"].as_str().unwrap().to_string();
    let decide = async || {
        let r = i
            .http
            .post(format!("{}/v1/commands/bank_transaction.mark_duplicates", i.url))
            .bearer_auth(&agent)
            .header("decuma-mandant", &m)
            .json(&json!({ "payload": { "bank_account_id": k, "digest": probe["digest"] }, "rationale": "Liste geprüft" }))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap())
    };
    let limit = |l: Value| json!({ "amount_limit": l, "correction_keeps_release": true });
    i.ok(&t, &m, "delegation.set_major_decisions", limit(json!("1.00")))
        .await;
    let (s, r) = decide().await;
    assert!(
        s == 403 && r.to_string().contains("4 Bankumsätze"),
        "the sum of the lines counts: {r}"
    );
    i.ok(&t, &m, "delegation.set_major_decisions", limit(Value::Null)).await;
    let (s, r) = decide().await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(
        (r["marked"].as_u64(), r["held"].as_u64(), r["applied"].as_bool()),
        (Some(3), Some(1), Some(true)),
        "{r}"
    );
    assert_eq!(i.umsaetze(&t, &m).await.as_array().unwrap().len(), zeilen - 4);
    let (gehalten, markiert, geschlossen, ereignisse): (i64, i64, i64, i64) = sqlx::query_as(
        "select (select count(*) from bankumsatz), (select count(*) from bankumsatz_duplicate),
                (select count(*) from vorgang v join bankumsatz_vorgang bv on bv.vorgang_id = v.id
                   join bankumsatz_duplicate d on d.umsatz_id = bv.umsatz_id
                  where v.zustand = 'erledigt_ohne_buchung' and v.erledigt_grund = 'bankumsatz_doppelt'),
                (select count(*) from event where type = 'bank_transaction.duplicates_marked')",
    )
    .fetch_one(&mut o)
    .await
    .unwrap();
    assert_eq!((gehalten, markiert, geschlossen, ereignisse), (11, 4, 4, 1));
    let snapshot: Value = sqlx::query_scalar(
        "select line from bankumsatz_duplicate d join bankumsatz u on u.id = d.umsatz_id where u.bankreferenz = 'E1'",
    )
    .fetch_one(&mut o)
    .await
    .unwrap();
    assert!(
        ["einlieferung_id", "beleg_id", "position", "kennung", "valuta"]
            .iter()
            .all(|f| snapshot.get(*f).is_some()),
        "the whole row: {snapshot}"
    );
    // The data access keeps every row, the marked ones with their mark.
    let e1 = umsatz_id(&mut o, "E1").await;
    let r = i.ok(&t, &m, "mandant.export", json!({})).await;
    let zip = i
        .http
        .get(format!("{}{}", i.url, r["download_url"].as_str().unwrap()))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip.to_vec())).unwrap();
    let mut lesen = |n: &str| {
        let mut b = String::new();
        std::io::Read::read_to_string(&mut z.by_name(n).unwrap(), &mut b).unwrap();
        b
    };
    assert!(
        lesen("tabellen/bankumsatz.json").contains(&e1) && lesen("tabellen/bankumsatz_duplicate.json").contains(&e1)
    );
    // A second list: nothing new to mark or hold.
    let r = i.q(&t, &m, "bank_transaction.list_duplicates", liste.clone()).await;
    assert_eq!(
        (r["marked"].as_u64(), r["held"].as_u64(), r["left"].as_u64()),
        (Some(0), Some(0), Some(1)),
        "{r}"
    );
    // The held-back line, taken over by the person, counts again; a mark taken back too, once.
    let frage = probe_frage(&mut o).await;
    i.ok(
        &t,
        &m,
        "bank_transaction.decide_held_back",
        json!({ "question_id": frage, "rows": [{ "nr": 1, "uebernehmen": true }] }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "bank_transaction.unmark_duplicate",
        json!({ "bank_transaction_id": e1 }),
    )
    .await;
    assert_eq!(i.umsaetze(&t, &m).await.as_array().unwrap().len(), zeilen - 2);
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.unmark_duplicate",
            json!({ "bank_transaction_id": e1 }),
        )
        .await;
    assert_eq!(s, 404, "{r}");
    let (widerrufen, ereignisse): (i64, i64) = sqlx::query_as(
        "select (select count(*) from bankumsatz_duplicate_revoked),
                (select count(*) from event where type = 'bank_transaction.duplicate_unmarked')",
    )
    .fetch_one(&mut o)
    .await
    .unwrap();
    assert_eq!((widerrufen, ereignisse), (2, 2));
    let r = i.q(&t, &m, "bank_transaction.list_duplicates", liste.clone()).await;
    assert_eq!(
        (r["marked"].as_u64(), r["held"].as_u64()),
        (Some(0), Some(0)),
        "a revoked pair is two payments: {r}"
    );
    let r = i.ok(&t, &m, "bank_transaction.deliver", abruf(&k, 0)).await;
    assert_eq!(r["rows_new"], 0, "{r}");
    i.ende().await;
}

/// Moves the fetched lines (bank references E1 to E9) 8 days back, to the file's days: lines a
/// fetch stored again before the rule.
async fn zurueckdatieren(o: &mut sqlx::PgConnection) {
    sqlx::raw_sql(
        "alter table bankumsatz disable trigger insert_only;
         update bankumsatz set buchungstag = buchungstag - 8 where bankreferenz like 'E_';
         alter table bankumsatz enable trigger insert_only;",
    )
    .execute(o)
    .await
    .unwrap();
}

async fn umsatz_id(o: &mut sqlx::PgConnection, bankreferenz: &str) -> String {
    sqlx::query_scalar("select id::text from bankumsatz where bankreferenz = $1")
        .bind(bankreferenz)
        .fetch_one(o)
        .await
        .unwrap()
}

async fn eintraege(o: &mut sqlx::PgConnection) -> i64 {
    sqlx::query_scalar("select count(*) from command_log")
        .fetch_one(o)
        .await
        .unwrap()
}

async fn probe_frage(o: &mut sqlx::PgConnection) -> String {
    sqlx::query_scalar("select id::text from rueckfrage where art = 'bankumsaetze_vorgelegt' and zustand = 'offen'")
        .fetch_one(o)
        .await
        .unwrap()
}

/// Review rev-dedup H1: the file holds one parking payment of the 22nd, the bank two (the file was
/// exported between them). The repair marks the one that repeats the file line; a second run marks
/// nothing, so the real second payment stays (GoBD Rz. 36: none is lost).
#[tokio::test]
async fn rev_mark_duplicates_second_run_marks_nothing_new() {
    let i = start().await;
    let (t, m) = i.gmbh("zweitlauf@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    csv_zeilen(
        &i,
        &t,
        &m,
        &k,
        "20.01.2026;20.01.2026;Miete Januar;Muster Vermietung Gmb;-850,00\n\
         22.01.2026;22.01.2026;Parkhaus;Muster Parkhaus GmbH;-40,00\n",
    )
    .await;
    i.clock.set("2026-02-02T10:00:00Z".parse().unwrap());
    i.ok(&t, &m, "bank_transaction.deliver", abruf(&k, 8)).await;
    zurueckdatieren(&mut als_owner(&i, &m).await).await;
    let liste = json!({ "bank_account_id": k });
    let probe = i.q(&t, &m, "bank_transaction.list_duplicates", liste.clone()).await;
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.mark_duplicates",
            json!({ "bank_account_id": k, "digest": probe["digest"] }),
        )
        .await;
    assert_eq!(
        (r["marked"].as_u64(), r["held"].as_u64()),
        (Some(2), Some(0)),
        "rent and one parking payment: {r}"
    );
    let zeilen = i.umsaetze(&t, &m).await.as_array().unwrap().len();
    let r = i.q(&t, &m, "bank_transaction.list_duplicates", liste).await;
    assert_eq!((r["marked"].as_u64(), r["held"].as_u64()), (Some(0), Some(0)), "{r}");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.mark_duplicates",
            json!({ "bank_account_id": k, "digest": r["digest"] }),
        )
        .await;
    assert_eq!(r["marked"], 0, "{r}");
    assert_eq!(
        i.umsaetze(&t, &m).await.as_array().unwrap().len(),
        zeilen,
        "the second payment stays"
    );
    i.ende().await;
}

/// Review D1: the apply marks exactly what the dry run showed. A fetch between the two that adds a
/// pair (made here, as above, by moving its line back to the file's day) changes the list, so the
/// digest of the list shown no longer fits: refused with a conflict, nothing marked; with the digest
/// of the list read again, it marks; a list after that shows 0.
#[tokio::test]
async fn rev_mark_duplicates_refuses_a_stale_digest() {
    let i = start().await;
    let (t, m) = i.gmbh("veraltet@example.com").await;
    let k = i.bankkonto(&t, &m, 1).await;
    csv_zeilen(
        &i,
        &t,
        &m,
        &k,
        "20.01.2026;20.01.2026;Miete Januar;Muster Vermietung Gmb;-850,00\n\
         22.01.2026;22.01.2026;Parkhaus;Muster Parkhaus GmbH;-40,00\n",
    )
    .await;
    let nur = |r: &str| {
        let mut a = abruf(&k, 8);
        a["umsaetze"]
            .as_array_mut()
            .unwrap()
            .retain(|z| z["bank_reference"] == r);
        a
    };
    let zurueck = |r: &'static str| {
        let (i, m) = (&i, &m);
        async move {
            let mut o = als_owner(i, m).await;
            sqlx::raw_sql("alter table bankumsatz disable trigger insert_only")
                .execute(&mut o)
                .await
                .unwrap();
            sqlx::query("update bankumsatz set buchungstag = buchungstag - 8 where bankreferenz = $1")
                .bind(r)
                .execute(&mut o)
                .await
                .unwrap();
            sqlx::raw_sql("alter table bankumsatz enable trigger insert_only")
                .execute(&mut o)
                .await
                .unwrap();
        }
    };
    i.clock.set("2026-02-02T10:00:00Z".parse().unwrap());
    i.ok(&t, &m, "bank_transaction.deliver", nur("E1")).await;
    zurueck("E1").await;
    let liste = json!({ "bank_account_id": k });
    let probe = i.q(&t, &m, "bank_transaction.list_duplicates", liste.clone()).await;
    assert_eq!(probe["marked"], 1, "{probe}");
    let alt = probe["digest"].as_str().expect("a digest").to_string();
    assert_eq!(alt.len(), 64, "sha256 hex: {probe}");
    // A fetch after the dry run brings the parking payment the file holds already.
    i.ok(&t, &m, "bank_transaction.deliver", nur("E3")).await;
    zurueck("E3").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.mark_duplicates",
            json!({ "bank_account_id": k, "digest": alt }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    assert!(
        r.to_string()
            .contains("Seit der Prüfung hat sich etwas geändert. Bitte neu prüfen."),
        "{r}"
    );
    let markiert: i64 = sqlx::query_scalar("select count(*) from bankumsatz_duplicate")
        .fetch_one(&mut als_owner(&i, &m).await)
        .await
        .unwrap();
    assert_eq!(markiert, 0, "nothing marked");
    let neu = i.q(&t, &m, "bank_transaction.list_duplicates", liste.clone()).await;
    assert_ne!(neu["digest"], probe["digest"], "{neu}");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.mark_duplicates",
            json!({ "bank_account_id": k, "digest": neu["digest"] }),
        )
        .await;
    assert_eq!(
        (r["marked"].as_u64(), r["applied"].as_bool()),
        (Some(2), Some(true)),
        "{r}"
    );
    let r = i.q(&t, &m, "bank_transaction.list_duplicates", liste).await;
    assert_eq!((r["marked"].as_u64(), r["held"].as_u64()), (Some(0), Some(0)), "{r}");
    i.ende().await;
}

/// Review dedup40: after the data step of `decuma migrate` a held line must carry the identity the Rust import computes,
/// so delivering the identical lines again knows all of them. `collate_c` simulates a database whose
/// LC_CTYPE is C (SQL lower() folds ASCII only).
async fn rehash_then_redeliver(texte: [&str; 2], collate_c: bool) -> (u16, Value) {
    let i = start().await;
    let (t, m) = i.gmbh(&format!("rev0167{collate_c}@example.com")).await;
    let k = i.bankkonto(&t, &m, 1).await;
    let lieferung = json!({ "bank_account_id": k,
        "opening_balance": { "amount": "10000.00", "date": "2026-01-15" },
        "closing_balance": { "amount": "9990.00", "date": "2026-01-16" },
        "umsaetze": [
            { "posting_date": "2026-01-16", "amount": "-5.00", "remittance_info": texte[0] },
            { "posting_date": "2026-01-16", "amount": "-5.00", "remittance_info": texte[1] } ] });
    // The column is C before the server reads it (as in such a database), not changed under its
    // cached statements.
    let mut o = als_owner(&i, &m).await;
    if collate_c {
        sqlx::raw_sql(r#"alter table bankumsatz alter column verwendungszweck type text collate "C""#)
            .execute(&mut o)
            .await
            .unwrap();
    }
    let r = i.ok(&t, &m, "bank_transaction.deliver", lieferung.clone()).await;
    assert_eq!(r["rows_new"], 2, "{r}");
    sqlx::raw_sql(
        "alter table bankumsatz disable trigger insert_only;
         update bankumsatz set kennung = sha256(convert_to(buchungstag::text || '|' || betrag::text || '|' || verwendungszweck || '|1', 'UTF8'));
         alter table bankumsatz enable trigger insert_only;",
    )
    .execute(&mut o)
    .await
    .unwrap();
    drop(o);
    if std::env::var("REV_SKIP_REHASH").is_err() {
        recompute_line_ids(&i).await;
    }
    let r = i.cmd(&t, &m, "bank_transaction.deliver", lieferung).await;
    i.ende().await;
    r
}

#[tokio::test]
async fn rev_migration_matches_rust_for_no_break_space() {
    let (s, r) = rehash_then_redeliver(["Gebuehr\u{a0}Januar", "Gebuehr\u{a0}Februar"], false).await;
    assert_eq!(
        (s, r["rows_new"].as_u64(), r["rows_known"].as_u64()),
        (200, Some(0), Some(2)),
        "{r}"
    );
}

#[tokio::test]
async fn rev_migration_matches_rust_for_uppercase_umlaut_on_c_ctype() {
    let (s, r) = rehash_then_redeliver(["GEBÜHR JANUAR", "GEBÜHR FEBRUAR"], true).await;
    assert_eq!(
        (s, r["rows_new"].as_u64(), r["rows_known"].as_u64()),
        (200, Some(0), Some(2)),
        "{r}"
    );
}

#[tokio::test]
async fn rev_migration_matches_rust_control_ascii() {
    let (s, r) = rehash_then_redeliver(["GEBUEHR JANUAR", "GEBUEHR FEBRUAR"], true).await;
    assert_eq!(
        (s, r["rows_new"].as_u64(), r["rows_known"].as_u64()),
        (200, Some(0), Some(2)),
        "{r}"
    );
}

// ---------- Bankzugang (ADR 0058) ----------

mod bankzugang {
    use super::*;
    use decuma_commands::outbox::Dispatcher;
    use decuma_commands::{Actor, Call, Code, Target};
    use decuma_core::{AccountId, MandantId};
    use decuma_ports::bank::{
        BankBalance, BankConsent, BankTransaction, ConsentAccount, FakeAccount, Preparation, SessionStatus,
        StatementRange,
    };
    use sqlx::{Connection, PgConnection};

    fn d(s: &str) -> chrono::NaiveDate {
        s.parse().unwrap()
    }
    fn line(day: &str, amount: &str, text: &str, reference: &str) -> BankTransaction {
        BankTransaction {
            booking_date: d(day),
            amount: amount.parse().unwrap(),
            name: Some("Beispiel AG".into()),
            reference_text: Some(text.into()),
            bank_reference: Some(reference.into()),
            ..Default::default()
        }
    }
    fn account(n: u32, typ: Option<&str>, opening: &str, lines: Vec<BankTransaction>) -> FakeAccount {
        FakeAccount {
            account: ConsentAccount {
                identification_hash: format!("hash-{n}"),
                uid: format!("uid-{n}"),
                iban: Some(iban(n)),
                currency: "EUR".into(),
                name: Some(format!("Konto {n}")),
                cash_account_type: typ.map(Into::into),
            },
            opening_balance: BankBalance {
                date: d("2025-11-30"),
                amount: opening.parse().unwrap(),
            },
            transactions: lines,
            without_balance: false,
            rows_refused: 0,
        }
    }
    /// The state and code of the URL the fake answers (the bank's redirect back).
    fn callback(url: &str) -> (String, String) {
        let q = url.split('?').nth(1).unwrap();
        let v = |k: &str| {
            q.split('&')
                .find_map(|p| p.strip_prefix(&format!("{k}=")))
                .unwrap()
                .to_string()
        };
        (v("state"), v("code"))
    }

    impl I {
        async fn admin(&self) -> PgConnection {
            PgConnection::connect_with(&self.db.admin).await.unwrap()
        }
        async fn start_bank(&self, t: &str, m: &str, renews: Option<&Value>) -> (String, String, String) {
            let mut p = json!({ "aspsp_name": "Musterbank", "aspsp_country": "DE", "psu_type": "business" });
            if let Some(r) = renews {
                p["renews"] = r.clone();
            }
            let r = self.ok(t, m, "bank_connection.start", p).await;
            let (state, code) = callback(r["url"].as_str().unwrap());
            (r["bank_connection_id"].as_str().unwrap().into(), state, code)
        }
        async fn connection(&self, t: &str, m: &str, id: &str) -> Value {
            let l = self.q(t, m, "bank_connection.list", json!({})).await;
            l.as_array()
                .unwrap()
                .iter()
                .find(|c| c["bank_connection_id"] == id)
                .unwrap()
                .clone()
        }
        async fn agent(&self, m: &str, name: &str, p: Value) -> Result<Value, decuma_commands::Error> {
            let mut db = self.admin().await;
            let inhaber: Uuid = sqlx::query_scalar("select inhaber_account_id from mandant where mandant_id = $1")
                .bind(Uuid::parse_str(m).unwrap())
                .fetch_one(&mut db)
                .await
                .unwrap();
            let call = Call {
                actor: Actor::Agent {
                    id: Uuid::new_v4(),
                    on_behalf_of: Some(AccountId(inhaber)),
                    without_payroll: false,
                },
                session: None,
                address: None,
                sprache: Default::default(),
                target: Target::Mandant(MandantId(m.parse().unwrap())),
                name: name.into(),
                payload: p,
                idempotency_key: None,
                begruendung: Some("Test".into()),
                origin: None,
            };
            let exec = &self.app.exec;
            if exec
                .registry
                .get(name)
                .is_some_and(|e| e.kind == decuma_commands::Kind::Query)
            {
                exec.query(call).await
            } else {
                exec.execute(call).await
            }
        }
    }

    /// ADR 0058, acceptance: the fake drives start, complete (binding, first read of all history),
    /// sync (delta from the last delivered day − 7, a vanished account unbound, a transient error
    /// only in the health fields), renewal (superseded, the Bankkonto continues), revoke (state
    /// first, then the provider; a sync after it is refused) and the end at the bank. Lines before
    /// the bookkeeping start open no Vorgang; fetched lines notify nobody. No session id, code or
    /// state reaches the Command-Log, an Event or a refusal; the log keeps sha256(code).
    #[tokio::test]
    async fn a_bankzugang_runs_from_start_to_revoke_with_the_fake() {
        let i = start().await;
        let (t, m) = i.gmbh("bankzugang@example.com").await;
        // Known by IBAN: 10,000.00 at the start of 2026-01-15; the bank's history runs from December.
        let k1 = i.bankkonto(&t, &m, 1).await;
        i.consent.set(account(
            1,
            Some("CACC"),
            "9000.00",
            vec![
                line("2025-12-10", "1000.00", "Einlage", "A1"),
                line("2026-01-20", "500.00", "Rechnung 1", "A2"),
            ],
        ));
        i.consent.set(account(
            2,
            None,
            "0.00",
            vec![
                line("2025-12-05", "200.00", "Vor dem Beginn", "B1"),
                line("2026-01-10", "-50.00", "Gebühr", "B2"),
            ],
        ));
        i.consent.set(account(3, Some("CARD"), "0.00", vec![]));

        let (id, state, code) = i.start_bank(&t, &m, None).await;
        assert_eq!(i.connection(&t, &m, &id).await["state"], "pending");
        let r = i
            .ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "code": code }),
            )
            .await;
        assert_eq!(r["state"], "active", "{r}");
        let a = r["sync"]["accounts"].as_array().unwrap();
        let by = |n: u32| a.iter().find(|x| x["iban"] == iban(n)).unwrap();
        assert_eq!(
            (
                by(1)["outcome"].as_str(),
                by(1)["bank_account_id"].as_str(),
                by(1)["rows_new"].as_u64()
            ),
            (Some("loaded"), Some(k1.as_str()), Some(1)),
            "bound by IBAN, read from its opening day: {r}"
        );
        assert_eq!(
            (
                by(2)["outcome"].as_str(),
                by(2)["rows_new"].as_u64(),
                by(2)["rows_before_start"].as_u64()
            ),
            (Some("loaded"), Some(2), Some(1)),
            "a new Bankkonto with all history: {r}"
        );
        assert_eq!(by(3)["outcome"], "not_eligible", "a card is never bound");
        let k2 = by(2)["bank_account_id"].as_str().unwrap().to_string();
        assert_eq!(
            i.consent.reads(),
            vec![StatementRange::Longest, StatementRange::Longest]
        );
        let mut db = i.admin().await;
        let vorgaenge = |vor: bool| {
            sqlx::query_scalar::<_, i64>(
                "select count(*) from bankumsatz u join bankumsatz_vorgang v on v.umsatz_id = u.id
                 where (u.buchungstag < '2026-01-01') = $1",
            )
            .bind(vor)
        };
        assert_eq!(
            vorgaenge(true).fetch_one(&mut db).await.unwrap(),
            0,
            "before the start: stored, no Vorgang"
        );
        assert_eq!(vorgaenge(false).fetch_one(&mut db).await.unwrap(), 2);
        let n: i64 = sqlx::query_scalar("select count(*) from bankumsatz where buchungstag < '2026-01-01'")
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(n, 1, "the line before the start is stored");
        let d2 = Dispatcher::new(
            i.app.exec.pool.clone(),
            i.clock.clone(),
            decuma_arbeit::consumers(&i.app.exec),
        );
        while d2.run_once().await.unwrap() > 0 {}
        let notified = |art: &'static str| {
            sqlx::query_scalar::<_, i64>(
                "select count(*) from benachrichtigung b join rueckfrage r on r.id::text = b.schluessel where r.art = $1",
            )
            .bind(art)
        };
        assert_eq!(
            notified("bankumsatz_ohne_beleg").fetch_one(&mut db).await.unwrap(),
            0,
            "fetched lines notify nobody"
        );
        assert!(
            notified("anfangssaldo").fetch_one(&mut db).await.unwrap() > 0,
            "a Rückfrage of a person notifies"
        );

        // A day later: from the last delivered day − 7; account 2 is gone at the bank: unbound.
        i.clock.set("2026-02-03T09:00:00Z".parse().unwrap());
        i.consent.remove("hash-2");
        i.consent.set(account(
            1,
            Some("CACC"),
            "9000.00",
            vec![
                line("2025-12-10", "1000.00", "Einlage", "A1"),
                line("2026-01-20", "500.00", "Rechnung 1", "A2"),
                line("2026-02-02", "-100.00", "Miete", "A3"),
            ],
        ));
        let r = i.ok(&t, &m, "bank_connection.sync", json!({ "id": id })).await;
        assert_eq!(
            i.consent.reads().last(),
            Some(&StatementRange::Days {
                from: d("2026-01-13"),
                to: d("2026-02-03")
            })
        );
        let a1 = r["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["iban"] == iban(1))
            .unwrap()
            .clone();
        assert_eq!(
            (a1["rows_new"].as_u64(), a1["rows_known"].as_u64()),
            (Some(1), Some(1)),
            "{r}"
        );
        assert_eq!(r["unbound"], json!([k2]), "{r}");
        // A manual read at most every 5 minutes per Bankzugang: a conflict that names the wait.
        i.clock.set("2026-02-03T09:03:00Z".parse().unwrap());
        let (s, r) = i.cmd(&t, &m, "bank_connection.sync", json!({ "id": id })).await;
        assert_eq!(s, 409, "{r}");
        refused(&r, "conflict");
        assert!(r.to_string().contains("2 Min"), "{r}");
        // A transient error: still active, only the health fields change; the next unattended
        // attempt an hour later.
        i.clock.set("2026-02-03T09:05:00Z".parse().unwrap());
        i.consent.fail_next("ASPSP_ERROR");
        let r = i.ok(&t, &m, "bank_connection.sync", json!({ "id": id })).await;
        assert_eq!(r["state"], "active", "{r}");
        let c = i.connection(&t, &m, &id).await;
        assert_eq!(
            (c["failure_count"].as_i64(), c["last_error"].as_str()),
            (Some(1), Some("ASPSP_ERROR (HTTP 503)"))
        );
        assert_eq!(c["next_attempt_at"], "2026-02-03T10:05:00Z");
        i.clock.set("2026-02-03T09:10:00Z".parse().unwrap());
        // A bank that states no balance: the lines go without a balance check, and lines the
        // provider could not read are counted.
        let mut a = account(
            1,
            Some("CACC"),
            "9000.00",
            vec![
                line("2026-02-02", "-100.00", "Miete", "A3"),
                line("2026-02-03", "-20.00", "Gebühr", "A4"),
            ],
        );
        (a.without_balance, a.rows_refused) = (true, 2);
        i.consent.set(a);
        let r = i.ok(&t, &m, "bank_connection.sync", json!({ "id": id })).await;
        let a1 = r["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["iban"] == iban(1))
            .unwrap();
        assert_eq!(
            (
                a1["without_balance"].as_bool(),
                a1["rows_refused"].as_u64(),
                a1["rows_new"].as_u64(),
                a1["rows_known"].as_u64()
            ),
            (Some(true), Some(2), Some(1), Some(1)),
            "{r}"
        );

        // The Agent may start and read; revoking stays a person's (default policy).
        i.clock.set("2026-02-03T09:15:00Z".parse().unwrap());
        assert!(i.agent(&m, "bank_connection.sync", json!({ "id": id })).await.is_ok());
        let e = i
            .agent(&m, "bank_connection.revoke", json!({ "id": id }))
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::NeedsHuman, "{e:?}");

        // Renewal: a new Bankzugang; the earlier one is superseded and its session ended; the
        // Bankkonto continues from its last delivered day.
        let (id2, state, code) = i.start_bank(&t, &m, Some(&json!(id))).await;
        let r = i
            .ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "code": code }),
            )
            .await;
        assert_eq!(r["state"], "active", "{r}");
        assert!(
            r["sync"]["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["bank_account_id"] == k1.as_str() && x["outcome"] == "loaded"),
            "{r}"
        );
        assert!(matches!(i.consent.reads().last(), Some(StatementRange::Days { .. })));
        let c = i.connection(&t, &m, &id).await;
        assert_eq!(
            (c["state"].as_str(), c["end_reason"].as_str()),
            (Some("superseded"), Some("superseded"))
        );
        let sessions = i.consent.sessions();
        assert_eq!(sessions.iter().filter(|s| s.1 == SessionStatus::Active).count(), 1);

        // Revoke: state first, then the provider; a sync after it is refused.
        let r = i.ok(&t, &m, "bank_connection.revoke", json!({ "id": id2 })).await;
        assert_eq!(r["state"], "revoked");
        assert!(i.consent.sessions().iter().all(|s| s.1 != SessionStatus::Active));
        let (s, r) = i.cmd(&t, &m, "bank_connection.sync", json!({ "id": id2 })).await;
        assert_eq!(s, 409, "{r}");
        refused(&r, "conflict");
        assert_eq!(
            i.connection(&t, &m, &id2).await["bank_accounts"][0]["bank_account_id"],
            k1,
            "history stays"
        );

        // Withdrawn at the bank: the session status decides.
        let (id3, state, code) = i.start_bank(&t, &m, Some(&json!(id2))).await;
        i.ok(
            &t,
            &m,
            "bank_connection.complete",
            json!({ "state": state, "code": code }),
        )
        .await;
        i.consent.set_status(SessionStatus::Revoked);
        i.clock.set("2026-02-03T09:20:00Z".parse().unwrap());
        let r = i.ok(&t, &m, "bank_connection.sync", json!({ "id": id3 })).await;
        assert_eq!(r["state"], "revoked", "{r}");
        assert_eq!(i.connection(&t, &m, &id3).await["end_reason"], "revoked_at_bank");

        // No secret anywhere a caller or the log reads; the log keeps sha256(code).
        let stored: Vec<String> = sqlx::query_scalar(
            "select payload::text || result::text from command_log
             union all select payload::text || message from command_attempt
             union all select payload::text from event",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        let all = stored.join("\n");
        for (s, _) in i.consent.sessions() {
            assert!(!all.contains(&s), "a session id is stored outside the secret store");
        }
        assert!(!all.contains("fake-code-"), "a callback code is stored");
        assert!(!all.contains(&state), "a state token is stored");
        assert!(
            all.contains(&hex::encode(<sha2::Sha256 as sha2::Digest>::digest(code.as_bytes()))),
            "sha256(code) is logged"
        );
        let session = i.consent.complete("fake-code-99").await.unwrap();
        assert!(
            !format!("{session:?}").contains(&session.session_id),
            "a session prints without its id"
        );
        i.ende().await;
    }

    /// ADR 0058, scheduler: the in-process runner reads what is due as the installation, one runner
    /// at a time (advisory lock); three failed days notify once, and 14 and 7 days before
    /// `valid_until` one reminder each, to the persons who manage the Mandant, as Events too.
    #[tokio::test]
    async fn the_runner_reads_daily_backs_off_and_reminds_once() {
        let i = start().await;
        let (t, m) = i.gmbh("abruf@example.com").await;
        i.consent.set(account(
            1,
            None,
            "0.00",
            vec![line("2026-01-20", "500.00", "Rechnung 1", "A2")],
        ));
        // Completed late in the evening (UTC): the consent ends at 22:30 UTC, already the next day
        // in the time zone of the installation, which is the day the reminder names.
        i.clock.set("2026-02-02T22:30:00Z".parse().unwrap());
        let (id, state, code) = i.start_bank(&t, &m, None).await;
        i.ok(
            &t,
            &m,
            "bank_connection.complete",
            json!({ "state": state, "code": code }),
        )
        .await;
        let round = || decuma_buchhaltung::bank_schedule::round(&i.app.exec);
        let at = |s: &str| i.clock.set(s.parse().unwrap());
        assert_eq!(round().await.unwrap(), 0, "read on completion, next a day later");

        // A second runner (another process) holds the lock: this one reads nothing.
        at("2026-02-03T22:30:00Z");
        let mut other = i.admin().await;
        sqlx::query("select pg_advisory_lock(hashtextextended('decuma.bank_sync', 0))")
            .execute(&mut other)
            .await
            .unwrap();
        assert_eq!(round().await.unwrap(), 0);
        sqlx::query("select pg_advisory_unlock_all()")
            .execute(&mut other)
            .await
            .unwrap();
        let reads = i.consent.reads().len();
        assert_eq!(round().await.unwrap(), 1);
        assert!(i.consent.reads().len() > reads);

        // Failing: +1 h, +4 h, the next day after the 20-hour guard; on day three one notice. A
        // failed read is no read (the count), but an attempt.
        let mut db = i.admin().await;
        let uid = Uuid::parse_str(&id).unwrap();
        let last_attempt = move || {
            sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
                "select last_attempt_at from bank_connection where id = $1",
            )
            .bind(uid)
        };
        for (time, due) in [
            ("2026-02-04T22:30:00Z", true),
            ("2026-02-04T23:00:00Z", false),
            ("2026-02-04T23:30:00Z", true),
            ("2026-02-05T03:30:00Z", true),
            ("2026-02-05T23:29:00Z", false),
            ("2026-02-05T23:30:00Z", true),
            ("2026-02-06T00:30:00Z", true),
            ("2026-02-06T04:30:00Z", true),
            ("2026-02-07T00:30:00Z", true),
            ("2026-02-07T01:30:00Z", true),
        ] {
            at(time);
            i.consent.fail_next("ASPSP_ERROR");
            let before = last_attempt().fetch_one(&mut db).await.unwrap();
            assert_eq!(round().await.unwrap(), 0, "{time}");
            let after = last_attempt().fetch_one(&mut db).await.unwrap();
            assert_eq!(after != before, due, "{time}");
        }
        let events =
            |typ: &'static str| sqlx::query_scalar::<_, i64>("select count(*) from event where type = $1").bind(typ);
        assert_eq!(events("bank_connection.failing").fetch_one(&mut db).await.unwrap(), 1);

        // A success resets the run; reminders 14 and 7 days before valid_until, each once. (The
        // session of the test has expired by now: the rows are read directly.)
        let valid_until = sqlx::query_scalar::<_, chrono::DateTime<chrono::Utc>>(
            "select valid_until from bank_connection where id = $1",
        )
        .bind(Uuid::parse_str(&id).unwrap());
        assert_eq!(
            valid_until.fetch_one(&mut db).await.unwrap(),
            "2026-08-01T22:30:00Z".parse::<chrono::DateTime<chrono::Utc>>().unwrap()
        );
        for time in ["2026-07-18T22:30:00Z", "2026-07-19T22:30:00Z", "2026-07-25T22:30:00Z"] {
            at(time);
            assert_eq!(round().await.unwrap(), 1, "{time}");
        }
        assert_eq!(events("bank_connection.expiring").fetch_one(&mut db).await.unwrap(), 2);
        assert_eq!(
            sqlx::query_scalar::<_, i32>("select failure_count from bank_connection where id = $1")
                .bind(Uuid::parse_str(&id).unwrap())
                .fetch_one(&mut db)
                .await
                .unwrap(),
            0
        );
        let d = Dispatcher::new(
            i.app.exec.pool.clone(),
            i.clock.clone(),
            decuma_arbeit::consumers(&i.app.exec),
        );
        while d.run_once().await.unwrap() > 0 {}
        let notices: Vec<(String, String)> = sqlx::query_as(
            "select anlass, text from benachrichtigung where anlass like 'bank_connection.%' order by anlass",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(
            notices,
            vec![
                ("bank_connection.expiring".into(), "Der Bankzugang zu Musterbank endet am 02.08.2026. Verbinde die Bank neu, damit die Umsätze weiter kommen.".into()),
                ("bank_connection.expiring".into(), "Der Bankzugang zu Musterbank endet am 02.08.2026. Verbinde die Bank neu, damit die Umsätze weiter kommen.".into()),
                ("bank_connection.failing".into(), "Musterbank konnte seit drei Tagen nicht abgerufen werden. Ruf die Bank einmal selbst ab oder verbinde sie neu.".into()),
            ]
        );
        i.ende().await;
    }

    /// ADR 0058, callback: the state is single use and expires after 30 minutes; an error from the
    /// bank fails the Bankzugang with its reason; a state of another Mandant or a program's call is
    /// refused; of two Bankzugänge for the same accounts only one completes; deleting the Mandant
    /// revokes every Bankzugang first.
    #[tokio::test]
    async fn the_callback_is_single_use_and_the_mandant_deletion_revokes_first() {
        let i = start().await;
        let (t, m) = i.gmbh("rueckruf@example.com").await;
        i.consent.set(account(
            1,
            None,
            "0.00",
            vec![line("2026-01-20", "500.00", "Rechnung 1", "A2")],
        ));

        let (id, state, _) = i.start_bank(&t, &m, None).await;
        let r = i
            .ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "error": "access_denied" }),
            )
            .await;
        assert_eq!(
            (r["state"].as_str(), r["end_reason"].as_str()),
            (Some("failed"), Some("cancelled_at_bank: access_denied")),
            "{r}"
        );
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "code": "fake-code-1" }),
            )
            .await;
        assert_eq!(s, 409, "single use: {r}");
        refused(&r, "conflict");
        assert!(!r.to_string().contains(&state), "no state in a refusal");
        assert_eq!(i.connection(&t, &m, &id).await["state"], "failed");

        let (_, state, code) = i.start_bank(&t, &m, None).await;
        i.clock.set("2026-02-02T09:31:00Z".parse().unwrap());
        let r = i
            .ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "code": code }),
            )
            .await;
        assert_eq!(
            (r["state"].as_str(), r["end_reason"].as_str()),
            (Some("failed"), Some("timeout")),
            "{r}"
        );

        // Bound to the Mandant of the state, and run by the person the bank sends back.
        let (a, state_a, code_a) = i.start_bank(&t, &m, None).await;
        let (s, r) = i
            .post(
                "/v1/commands/mandant.create",
                Some(&t),
                None,
                json!({ "display_name": "Beispiel GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
                None,
            )
            .await;
        assert_eq!(s, 200, "{r}");
        let m2 = r["mandant_id"].as_str().unwrap().to_string();
        let (s, r) = i
            .cmd(
                &t,
                &m2,
                "bank_connection.complete",
                json!({ "state": state_a, "code": code_a }),
            )
            .await;
        assert_eq!(s, 409, "another Mandant's state: {r}");
        let e = i
            .agent(
                &m,
                "bank_connection.complete",
                json!({ "state": state_a, "code": code_a }),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::NeedsHuman, "{e:?}");

        // Two started for the same bank: the first completes, the second fails.
        let (b, state_b, code_b) = i.start_bank(&t, &m, None).await;
        let r = i
            .ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state_a, "code": code_a }),
            )
            .await;
        assert_eq!(r["state"], "active", "{r}");
        let r = i
            .ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state_b, "code": code_b }),
            )
            .await;
        assert_eq!(
            (r["state"].as_str(), r["end_reason"].as_str()),
            (Some("failed"), Some("already_connected")),
            "{r}"
        );
        assert_eq!(i.connection(&t, &m, &a).await["state"], "active");
        assert_eq!(i.connection(&t, &m, &b).await["state"], "failed");

        i.ok(&t, &m, "mandant.delete", json!({ "password": PASSWORT })).await;
        assert!(
            i.consent.sessions().iter().all(|s| s.1 != SessionStatus::Active),
            "{:?}",
            i.consent.sessions()
        );
        i.ende().await;
    }

    impl I {
        /// A member of `m` who may manage it, signed in; returns their session token.
        pub(super) async fn member(&self, t: &str, m: &str, email: &str) -> String {
            let e = self
                .ok(
                    t,
                    m,
                    "access.invite",
                    json!({ "email": email, "permissions": { "verwalten": true } }),
                )
                .await;
            let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
            let (s, r) = self
                .post(
                    "/v1/commands/invitation.register",
                    None,
                    None,
                    json!({ "token": token, "password": PASSWORT }),
                    None,
                )
                .await;
            assert_eq!(s, 200, "{r}");
            let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
            let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
            let (s, r) = self
                .post(
                    "/v1/commands/account.confirm_email",
                    None,
                    None,
                    json!({ "token": link.split("token=").nth(1).unwrap() }),
                    None,
                )
                .await;
            assert_eq!(s, 200, "{r}");
            let (s, r) = self
                .post(
                    "/v1/commands/session.sign_in",
                    None,
                    None,
                    json!({ "email": email, "password": PASSWORT }),
                    None,
                )
                .await;
            assert_eq!(s, 200, "{r}");
            r["token"].as_str().unwrap().into()
        }
    }

    /// Only the person who started a Bankzugang completes it, on the Mandant it was started for:
    /// another member of the Mandant, or the starter on another Mandant, is refused, and the state
    /// stays usable by the starter. A start by an Agent is completed by the person it acts for.
    #[tokio::test]
    async fn only_the_person_who_started_a_bankzugang_completes_it() {
        let i = start().await;
        let (t, m) = i.gmbh("starter@example.com").await;
        i.consent.set(account(
            1,
            None,
            "0.00",
            vec![line("2026-01-20", "500.00", "Rechnung 1", "A2")],
        ));
        let t2 = i.member(&t, &m, "kollege@example.com").await;
        // The member passes the step-up, so the refusal shown is the starter rule, not the factor.
        decuma_server::step_up(&i.app, &t2, PASSWORT).await.unwrap();
        let (id, state, code) = i.start_bank(&t, &m, None).await;
        let p = json!({ "state": state, "code": code });
        let (s, r) = i.cmd(&t2, &m, "bank_connection.complete", p.clone()).await;
        assert_eq!(s, 409, "another member: {r}");
        assert!(r.to_string().contains("begonnen"), "{r}");
        let (s, r) = i
            .post(
                "/v1/commands/mandant.create",
                Some(&t),
                None,
                json!({ "display_name": "Beispiel GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
                None,
            )
            .await;
        assert_eq!(s, 200, "{r}");
        let m2 = r["mandant_id"].as_str().unwrap().to_string();
        let (s, r) = i.cmd(&t, &m2, "bank_connection.complete", p.clone()).await;
        assert_eq!(s, 409, "another Mandant: {r}");
        assert!(r.to_string().contains("begonnen"), "{r}");
        assert_eq!(i.connection(&t, &m, &id).await["state"], "pending");
        let r = i.ok(&t, &m, "bank_connection.complete", p).await;
        assert_eq!(r["state"], "active", "the starter completes: {r}");

        let s = i
            .agent(
                &m,
                "bank_connection.start",
                json!({ "aspsp_name": "Musterbank", "aspsp_country": "DE", "psu_type": "business" }),
            )
            .await
            .unwrap();
        let (state, code) = callback(s["url"].as_str().unwrap());
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "code": code }),
            )
            .await;
        assert_eq!(s, 200, "the person the Agent acts for completes: {r}");
        i.ende().await;
    }

    /// A line longer than a bank read takes is neither cut nor left out: on the first read the
    /// opening balance would absorb it and the books would balance without the payment. The account
    /// is not read, and the person is told which line (day, counterparty, amount; not the text).
    #[tokio::test]
    async fn a_first_read_with_an_overlong_line_is_refused_and_names_the_line() {
        let i = start().await;
        let (t, m) = i.gmbh("langer-text@example.com").await;
        i.consent.set(account(
            1,
            None,
            "0.00",
            vec![
                line("2026-01-10", "100.00", "Rechnung 1", "A1"),
                line("2026-01-20", "500.00", &"T".repeat(1001), "A2"),
            ],
        ));
        let (_, state, code) = i.start_bank(&t, &m, None).await;
        let r = i
            .ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "code": code }),
            )
            .await;
        let a = &r["sync"]["accounts"][0];
        assert_eq!(a["outcome"], "refused", "{r}");
        let message = a["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("20.01.2026") && message.contains("Beispiel AG") && !message.contains("TTTT"),
            "{message}"
        );
        assert_eq!(i.umsaetze(&t, &m).await, json!([]), "nothing delivered: {r}");
        i.ende().await;
    }

    /// A session the instance key no longer opens holds neither a revoke nor the deletion of the
    /// Mandant: the secret is forgotten, the consent lapses at the bank.
    #[tokio::test]
    async fn a_session_the_key_no_longer_opens_holds_neither_revoke_nor_deletion() {
        let i = start().await;
        let (t, m) = i.gmbh("schluessel@example.com").await;
        i.consent.set(account(
            1,
            None,
            "0.00",
            vec![line("2026-01-20", "500.00", "Rechnung 1", "A2")],
        ));
        let mut db = i.admin().await;
        let connect = || async {
            let (id, state, code) = i.start_bank(&t, &m, None).await;
            i.ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "code": code }),
            )
            .await;
            id
        };
        let spoil = "update secret set value = sha256(value) where kind = 'bank_session'";
        let id = connect().await;
        sqlx::query(spoil).execute(&mut db).await.unwrap();
        let (s, r) = i.cmd(&t, &m, "bank_connection.revoke", json!({ "id": id })).await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(i.connection(&t, &m, &id).await["state"], "revoked");
        let left: i64 = sqlx::query_scalar("select count(*) from secret where kind = 'bank_session' and ref_id = $1")
            .bind(Uuid::parse_str(&id).unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(left, 0, "the secret row is gone");

        connect().await;
        sqlx::query(spoil).execute(&mut db).await.unwrap();
        let (s, r) = i.cmd(&t, &m, "mandant.delete", json!({ "password": PASSWORT })).await;
        assert_eq!(s, 200, "{r}");
        i.ende().await;
    }

    /// A dry run of start asks no provider for a consent (an installation whose dry run keeps the
    /// consent port: its own DryRunServices).
    #[tokio::test]
    async fn a_dry_run_of_start_calls_no_provider() {
        let i = start().await;
        let (t, m) = i.gmbh("probelauf@example.com").await;
        fn keep(s: &decuma_commands::Services) -> decuma_commands::Services {
            decuma_server::dry_run_services(s).copy::<decuma_ports::bank::Consent>(s)
        }
        let mut exec = i.app.exec.clone();
        exec.services = Arc::new((*exec.services).clone().with(decuma_commands::DryRunServices(keep)));
        let mut db = i.admin().await;
        let inhaber: Uuid = sqlx::query_scalar("select inhaber_account_id from mandant where mandant_id = $1")
            .bind(Uuid::parse_str(&m).unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
        let r = exec
            .dry_run(Call {
                actor: Actor::Agent {
                    id: Uuid::new_v4(),
                    on_behalf_of: Some(AccountId(inhaber)),
                    without_payroll: false,
                },
                session: None,
                address: None,
                sprache: Default::default(),
                target: Target::Mandant(MandantId(m.parse().unwrap())),
                name: "bank_connection.start".into(),
                payload: json!({ "aspsp_name": "Musterbank", "aspsp_country": "DE", "psu_type": "business" }),
                idempotency_key: None,
                begruendung: Some("Test".into()),
                origin: None,
            })
            .await
            .unwrap();
        let (_, _, code) = i.start_bank(&t, &m, None).await;
        assert_eq!(code, "fake-code-1", "the dry run called the provider: {r}");
        i.ende().await;
    }

    /// ADR 0058 (review of #38): an account whose delivery is refused keeps its binding and is not
    /// reported unbound; a Bankzugang that ends by expiry forgets its session.
    #[tokio::test]
    async fn a_refused_account_stays_bound_and_expiry_forgets_the_session() {
        let i = start().await;
        let (t, m) = i.gmbh("revbank@example.com").await;
        i.consent.set(account(
            1,
            None,
            "0.00",
            vec![line("2026-01-20", "500.00", "Rechnung 1", "A2")],
        ));
        let (id, state, code) = i.start_bank(&t, &m, None).await;
        let r = i
            .ok(
                &t,
                &m,
                "bank_connection.complete",
                json!({ "state": state, "code": code }),
            )
            .await;
        assert_eq!(r["state"], "active", "{r}");
        // The bank now states another balance before the held line: the delivery is refused.
        i.clock.set("2026-02-03T09:00:00Z".parse().unwrap());
        i.consent.set(account(
            1,
            None,
            "7.00",
            vec![line("2026-01-20", "500.00", "Rechnung 1", "A2")],
        ));
        let r = i.ok(&t, &m, "bank_connection.sync", json!({ "id": id })).await;
        let (outcome, unbound) = (r["accounts"][0]["outcome"].clone(), r["unbound"].clone());
        let mut db = i.admin().await;
        i.clock.set("2026-09-01T09:00:00Z".parse().unwrap());
        // The person's sign-in has lapsed by then; the Agent reads (allowed by the default policy).
        let r2 = i.agent(&m, "bank_connection.sync", json!({ "id": id })).await.unwrap();
        assert_eq!(r2["state"], "expired", "{r2}");
        let left: i64 = sqlx::query_scalar("select count(*) from secret where kind = 'bank_session' and ref_id = $1")
            .bind(Uuid::parse_str(&id).unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(outcome, "refused", "{r}");
        assert_eq!(
            left, 0,
            "an expired Bankzugang keeps its session id in the secret store"
        );
        assert_eq!(unbound, json!([]), "a refused account is reported unbound: {r}");
        i.ende().await;
    }

    /// The bank picker (#42): the banks of a country through the consent port, for one kind of
    /// account holder, by name; an agent may read it; a country is two letters.
    #[tokio::test]
    async fn the_bank_picker_lists_the_banks_of_a_country_for_one_kind_of_account() {
        let i = start().await;
        let (t, m) = i.gmbh("bankwahl@example.com").await;
        let names = |r: &Value| -> Vec<String> {
            r.as_array()
                .unwrap()
                .iter()
                .map(|b| b["name"].as_str().unwrap().to_string())
                .collect()
        };
        let r = i
            .q(
                &t,
                &m,
                "bank_connection.banks",
                json!({ "country": "de", "psu_type": "business" }),
            )
            .await;
        assert_eq!(names(&r), ["Beispielbank", "Geschäftsbank Muster", "Musterbank"], "{r}");
        assert_eq!(r[0]["country"], "DE");
        let r = i
            .agent(&m, "bank_connection.banks", json!({ "country": "FR" }))
            .await
            .unwrap();
        assert_eq!(names(&r), ["Banque Exemple"]);
        let (s, r) = i
            .post(
                "/v1/queries/bank_connection.banks",
                Some(&t),
                Some(&m),
                json!({ "country": "Deutschland" }),
                None,
            )
            .await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
        i.ende().await;
    }

    /// An installation's policy that keeps `bank_connection.start` from one Mandant and hands
    /// everything else to the open policy.
    struct OhneStart(Arc<dyn decuma_commands::Policy>, MandantId);

    impl decuma_commands::Policy for OhneStart {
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
            if entry.name == "bank_connection.start" && target == Target::Mandant(self.1) {
                return Box::pin(async { Err(decuma_commands::Error::new(Code::NotAllowed, "not on this Mandant")) });
            }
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
        fn visible<'a>(
            &'a self,
            db: &'a mut PgConnection,
            actor: &'a Actor,
            target: Target,
            entries: Vec<&'a decuma_commands::Entry>,
        ) -> decuma_commands::BoxFuture<'a, Vec<&'static str>> {
            Box::pin(async move {
                let mut v = self.0.visible(db, actor, target, entries).await;
                if target == Target::Mandant(self.1) {
                    v.retain(|n| *n != "bank_connection.start");
                }
                v
            })
        }
    }

    /// ADR 0058 (preparing step): a provider whose start first needs a step at its own site answers
    /// `step: prepare` with that step's address; `bank_connection.preparation` tells when it is done,
    /// to the person who started it on its Mandant only (another Mandant: not found; a program: a
    /// person's step); the next start with the same choice answers the consent.
    #[tokio::test]
    async fn a_start_says_when_it_prepares_and_the_preparation_is_read_per_mandant() {
        let i = start().await;
        let (t, m) = i.gmbh("vorbereitung@example.com").await;
        let (t2, m2) = i.gmbh("andere@example.com").await;
        i.consent.prepare_next(1);
        let p = json!({ "aspsp_name": "Musterbank", "aspsp_country": "DE", "psu_type": "business" });
        let r = i.ok(&t, &m, "bank_connection.start", p.clone()).await;
        assert_eq!(r["step"], "prepare", "{r}");
        assert!(r["url"].as_str().unwrap().contains("/dev/bank_consent/page"), "{r}");
        let id = json!({ "id": r["bank_connection_id"] });
        let asked = async |t: &str, m: &str| {
            i.post(
                "/v1/queries/bank_connection.preparation",
                Some(t),
                Some(m),
                id.clone(),
                None,
            )
            .await
        };
        assert_eq!(asked(&t, &m).await.1["state"], "unknown");
        i.consent.set_prepared(Preparation::Ready);
        assert_eq!(asked(&t, &m).await.1["state"], "ready");
        assert_eq!(asked(&t2, &m2).await.0, 404, "another Mandant's Bankzugang");
        let e = i
            .agent(&m, "bank_connection.preparation", id.clone())
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::NeedsHuman);
        let r = i.ok(&t, &m, "bank_connection.start", p).await;
        assert_eq!(r["step"], "consent", "{r}");
        assert!(r["url"].as_str().unwrap().contains("/bank/callback"), "{r}");
        i.ende().await;
    }

    /// The app offers "Bank verbinden" only where `access.commands` (area bank) names
    /// `bank_connection.start`: the installation's policy answers per Mandant.
    #[tokio::test]
    async fn access_commands_names_the_start_only_where_the_policy_allows_it() {
        let mut i = start().await;
        let (t1, m1) = i.gmbh("ohne-start@example.com").await;
        let (t2, m2) = i.gmbh("mit-start@example.com").await;
        let mut app = i.app.clone();
        app.exec.policy = Arc::new(OhneStart(app.exec.policy.clone(), MandantId(m1.parse().unwrap())));
        i.url = crate::common::serve(&app).await;
        let bank = async |t: &str, m: &str| -> Vec<String> {
            serde_json::from_value(i.q(t, m, "access.commands", json!({ "areas": ["bank"] })).await).unwrap()
        };
        let has = |l: &[String], n: &str| l.iter().any(|x| x == n);
        let ohne = bank(&t1, &m1).await;
        assert!(
            has(&ohne, "bank_connection.list") && !has(&ohne, "bank_connection.start"),
            "{ohne:?}"
        );
        assert!(has(&bank(&t2, &m2).await, "bank_connection.start"));
        i.ende().await;
    }

    /// An installation's policy that refuses `bank_connection.sync` in its decision (`decide`) or
    /// in a counted limit (`limit`), and counts how often either is asked about it; it hands
    /// everything else to the open policy.
    struct NoSync {
        open: Arc<dyn decuma_commands::Policy>,
        decide: bool,
        limit: bool,
        asked: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl NoSync {
        fn asked(&self, entry: &decuma_commands::Entry, refuse: bool) -> Option<decuma_commands::Error> {
            if entry.name != "bank_connection.sync" {
                return None;
            }
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            refuse.then(|| decuma_commands::Error::new(Code::NotAllowed, "not here"))
        }
    }

    impl decuma_commands::Policy for NoSync {
        fn admit<'a>(
            &'a self,
            db: &'a mut PgConnection,
            actor: &'a Actor,
            target: Target,
        ) -> decuma_commands::BoxFuture<'a, Result<decuma_commands::Access, decuma_commands::Error>> {
            self.open.admit(db, actor, target)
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
            if let Some(e) = self.asked(entry, self.decide) {
                return Box::pin(async { Err(e) });
            }
            self.open.decide(db, actor, target, entry, payload, origin)
        }
        fn limit<'a>(
            &'a self,
            db: &'a mut PgConnection,
            actor: &'a Actor,
            target: Target,
            entry: &'a decuma_commands::Entry,
            payload: &'a Value,
        ) -> decuma_commands::BoxFuture<'a, Result<(), decuma_commands::Error>> {
            if let Some(e) = self.asked(entry, self.limit) {
                return Box::pin(async { Err(e) });
            }
            self.open.limit(db, actor, target, entry, payload)
        }
        fn event_visible<'a>(
            &'a self,
            db: &'a mut PgConnection,
            actor: &'a Actor,
            target: Target,
            payload: &'a Value,
        ) -> decuma_commands::BoxFuture<'a, Result<bool, decuma_commands::Error>> {
            self.open.event_visible(db, actor, target, payload)
        }
    }

    /// An active Bankzugang (completed at 2026-02-02 09:00, read then) and an executor whose
    /// policy refuses `bank_connection.sync` in its decision and/or a counted limit, with the
    /// count of how often the policy was asked about it.
    async fn sync_refused(
        i: &I,
        email: &str,
        decide: bool,
        limit: bool,
    ) -> (Uuid, decuma_commands::Executor, Arc<std::sync::atomic::AtomicUsize>) {
        let (t, m) = i.gmbh(email).await;
        i.consent.set(account(
            1,
            None,
            "0.00",
            vec![line("2026-01-20", "500.00", "Rechnung 1", "A2")],
        ));
        let (id, state, code) = i.start_bank(&t, &m, None).await;
        i.ok(
            &t,
            &m,
            "bank_connection.complete",
            json!({ "state": state, "code": code }),
        )
        .await;
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut exec = i.app.exec.clone();
        exec.policy = Arc::new(NoSync {
            open: exec.policy.clone(),
            decide,
            limit,
            asked: n.clone(),
        });
        (id.parse().unwrap(), exec, n)
    }

    /// ADR 0058, scheduler: a read the installation's policy refuses is an attempt: the next one
    /// a day later, no failure counted, nothing retried at the next round.
    #[tokio::test]
    async fn a_refused_unattended_read_waits_a_day_and_counts_no_failure() {
        let i = start().await;
        let (id, exec, asked) = sync_refused(&i, "verweigert@example.com", true, false).await;
        let at = |s: &str| i.clock.set(s.parse().unwrap());
        at("2026-02-03T09:00:00Z");
        assert_eq!(decuma_buchhaltung::bank_schedule::round(&exec).await.unwrap(), 0);
        let first = asked.load(std::sync::atomic::Ordering::SeqCst);
        at("2026-02-03T09:05:00Z");
        assert_eq!(decuma_buchhaltung::bank_schedule::round(&exec).await.unwrap(), 0);
        let mut db = i.admin().await;
        let (next, failures, since): (
            Option<chrono::DateTime<chrono::Utc>>,
            i32,
            Option<chrono::DateTime<chrono::Utc>>,
        ) = sqlx::query_as("select next_attempt_at, failure_count, failing_since from bank_connection where id = $1")
            .bind(id)
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert!(first > 0);
        assert_eq!(
            asked.load(std::sync::atomic::Ordering::SeqCst),
            first,
            "retried at the next round"
        );
        assert_eq!(next, Some("2026-02-04T09:00:00Z".parse().unwrap()));
        assert_eq!((failures, since), (0, None));
        i.ende().await;
    }

    /// ADR 0058: a Bankzugang past `valid_until` ends as expired at the next round even when the
    /// installation's policy refuses its reads, as a normal expiry does (Event
    /// `bank_connection.ended`, the session forgotten), without asking the provider.
    #[tokio::test]
    async fn a_refused_unattended_read_still_ends_an_expired_bankzugang() {
        let i = start().await;
        let (id, exec, _) = sync_refused(&i, "abgelaufen@example.com", true, false).await;
        i.clock.set("2026-09-01T09:00:00Z".parse().unwrap());
        assert_eq!(decuma_buchhaltung::bank_schedule::round(&exec).await.unwrap(), 0);
        let mut db = i.admin().await;
        let (state, reason): (String, Option<String>) =
            sqlx::query_as("select state, end_reason from bank_connection where id = $1")
                .bind(id)
                .fetch_one(&mut db)
                .await
                .unwrap();
        assert_eq!((state.as_str(), reason.as_deref()), ("expired", Some("expired")));
        let ended: Vec<Value> = sqlx::query_scalar("select payload from event where type = 'bank_connection.ended'")
            .fetch_all(&mut db)
            .await
            .unwrap();
        assert_eq!(
            ended,
            vec![json!({ "bank_connection_id": id, "state": "expired", "end_reason": "expired" })]
        );
        let secrets: i64 =
            sqlx::query_scalar("select count(*) from secret where kind = 'bank_session' and ref_id = $1")
                .bind(id)
                .fetch_one(&mut db)
                .await
                .unwrap();
        assert_eq!(secrets, 0, "the session is forgotten");
        assert!(
            i.consent.sessions().iter().all(|s| s.1 == SessionStatus::Active),
            "the provider is not asked: {:?}",
            i.consent.sessions()
        );
        i.ende().await;
    }

    /// The executor that ends an expired Bankzugang past a refusing policy lets exactly one call
    /// through: `bank_connection.sync` by the installation's runner. Over the whole catalogue, every
    /// other Command and query, and that sync for any other actor, is refused.
    #[tokio::test]
    async fn the_ending_executor_allows_only_the_runners_sync() {
        let i = start().await;
        let (_, m) = i.gmbh("nur-ablauf@example.com").await;
        let target = Target::Mandant(MandantId(m.parse().unwrap()));
        let ending = decuma_buchhaltung::bank_schedule::ending(&i.app.exec);
        let actors = [
            Actor::System {
                name: "bank_sync".into(),
            },
            Actor::System { name: "other".into() },
            Actor::Human {
                account_id: AccountId(Uuid::new_v4()),
            },
            Actor::ApiSchluessel { id: Uuid::new_v4() },
            Actor::Regel { id: Uuid::new_v4() },
            Actor::Agent {
                id: Uuid::new_v4(),
                on_behalf_of: None,
                without_payroll: false,
            },
            Actor::Anonymous,
        ];
        let mut db = i.admin().await;
        let all = decuma_server::entries();
        let mut passed = vec![];
        for e in &all {
            for a in &actors {
                let ok = match e.kind {
                    decuma_commands::Kind::Command => ending
                        .policy
                        .decide(&mut db, a, target, e, &Value::Null, None)
                        .await
                        .is_ok(),
                    decuma_commands::Kind::Query => ending.policy.abfrage_erlaubt(&mut db, a, target, e).await.is_ok(),
                };
                if ok {
                    passed.push(format!("{} by {a:?}", e.name));
                }
            }
        }
        assert_eq!(passed, [r#"bank_connection.sync by System { name: "bank_sync" }"#]);
        let listed = ending
            .policy
            .visible(&mut db, &actors[0], target, all.iter().collect())
            .await;
        assert!(listed.is_empty(), "{listed:?}");
        i.ende().await;
    }

    /// Without the consent port, the sync handler goes no further than the expiry: for a Bankzugang
    /// whose consent runs on it refuses before the provider or the secret store, and changes nothing.
    #[tokio::test]
    async fn without_the_consent_port_sync_only_ends_an_expired_bankzugang() {
        let i = start().await;
        let (id, _, _) = sync_refused(&i, "kein-anbieter@example.com", true, false).await;
        let ending = decuma_buchhaltung::bank_schedule::ending(&i.app.exec);
        let mut db = i.admin().await;
        let state = async |db: &mut PgConnection| -> (Value, i64, i64, i64) {
            sqlx::query_as(
                "select (select to_jsonb(b) from bank_connection b where id = $1),
                        (select count(*) from event), (select count(*) from command_log),
                        (select count(*) from secret where kind = 'bank_session' and ref_id = $1)",
            )
            .bind(id)
            .fetch_one(db)
            .await
            .unwrap()
        };
        let before = state(&mut db).await;
        let (reads, sessions) = (i.consent.reads().len(), i.consent.sessions());
        let mandant: Uuid = sqlx::query_scalar("select mandant_id from bank_connection where id = $1")
            .bind(id)
            .fetch_one(&mut db)
            .await
            .unwrap();
        for at in ["2026-02-02T09:10:00Z", "2026-02-03T09:00:00Z"] {
            // Not due yet, then due: refused either way.
            i.clock.set(at.parse().unwrap());
            let r = ending
                .execute(Call {
                    actor: Actor::System {
                        name: "bank_sync".into(),
                    },
                    session: None,
                    address: None,
                    sprache: Default::default(),
                    target: Target::Mandant(MandantId(mandant)),
                    name: "bank_connection.sync".into(),
                    payload: json!({ "id": id }),
                    idempotency_key: None,
                    begruendung: Some("Test".into()),
                    origin: None,
                })
                .await;
            assert_eq!(r.map_err(|e| e.code), Err(Code::NotAllowed), "{at}");
        }
        assert_eq!(state(&mut db).await, before);
        assert_eq!((i.consent.reads().len(), i.consent.sessions()), (reads, sessions));
        i.ende().await;
    }

    /// The state and the next unattended attempt of a Bankzugang.
    async fn state_of(i: &I, id: Uuid) -> (String, Option<chrono::DateTime<chrono::Utc>>) {
        sqlx::query_as("select state, next_attempt_at from bank_connection where id = $1")
            .bind(id)
            .fetch_one(&mut i.admin().await)
            .await
            .unwrap()
    }

    /// One round at `at`; how often the policy has been asked about `bank_connection.sync` since.
    async fn round_at(
        i: &I,
        exec: &decuma_commands::Executor,
        asked: &std::sync::atomic::AtomicUsize,
        at: &str,
    ) -> usize {
        i.clock.set(at.parse().unwrap());
        assert_eq!(decuma_buchhaltung::bank_schedule::round(exec).await.unwrap(), 0);
        asked.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// ADR 0058: when ending an expired Bankzugang fails as well (here a counted limit of the
    /// policy refuses it), the round tries again a day later, like a refused read, not every round.
    #[tokio::test]
    async fn a_failed_ending_is_tried_again_a_day_later() {
        let i = start().await;
        let (id, exec, asked) = sync_refused(&i, "ende-scheitert@example.com", true, true).await;
        let first = round_at(&i, &exec, &asked, "2026-09-01T09:00:00Z").await;
        assert_eq!(
            round_at(&i, &exec, &asked, "2026-09-01T09:05:00Z").await,
            first,
            "retried at the next round"
        );
        assert!(
            round_at(&i, &exec, &asked, "2026-09-02T09:00:00Z").await > first,
            "not tried a day later"
        );
        assert_eq!(state_of(&i, id).await.0, "active");
        i.ende().await;
    }

    /// ADR 0058: a counted limit of the installation's policy refusing the read waits a day like
    /// its decision does: an attempt, no failure counted, not retried at the next round.
    #[tokio::test]
    async fn a_limit_refusal_waits_a_day_too() {
        let i = start().await;
        let (id, exec, asked) = sync_refused(&i, "grenze@example.com", false, true).await;
        let first = round_at(&i, &exec, &asked, "2026-02-03T09:00:00Z").await;
        assert_eq!(
            round_at(&i, &exec, &asked, "2026-02-03T09:05:00Z").await,
            first,
            "retried at the next round"
        );
        assert_eq!(
            state_of(&i, id).await,
            ("active".into(), Some("2026-02-04T09:00:00Z".parse().unwrap()))
        );
        let failures: i32 = sqlx::query_scalar("select failure_count from bank_connection where id = $1")
            .bind(id)
            .fetch_one(&mut i.admin().await)
            .await
            .unwrap();
        assert_eq!(failures, 0);
        i.ende().await;
    }

    /// A database error in the round for one Mandant (here its Bankzugänge cannot be listed) is
    /// logged; the Bankzugänge of the other Mandanten are still read in the same round.
    #[tokio::test]
    async fn a_database_error_of_one_mandant_leaves_the_others_read() {
        let i = start().await;
        let (read, _, _) = sync_refused(&i, "gelesen@example.com", false, false).await;
        let (broken, _, _) = sync_refused(&i, "kaputt@example.com", false, false).await;
        let mut db = i.admin().await;
        let m: Uuid = sqlx::query_scalar("select mandant_id from bank_connection where id = $1")
            .bind(broken)
            .fetch_one(&mut db)
            .await
            .unwrap();
        // Any row of that Mandant divides by zero when it is read.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "create policy broken_for_one on bank_connection as restrictive for select
               using ((case when mandant_id = '{m}' then 1 / (length(mandant_id::text) - 36) else 1 end) = 1)"
        )))
        .execute(&mut db)
        .await
        .unwrap();
        i.clock.set("2026-02-03T09:00:00Z".parse().unwrap());
        let n = decuma_buchhaltung::bank_schedule::round(&i.app.exec).await;
        assert_eq!(n.map_err(|e| e.message), Ok(1));
        let last: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("select last_success_at from bank_connection where id = $1")
                .bind(read)
                .fetch_one(&mut db)
                .await
                .unwrap();
        assert_eq!(last, Some("2026-02-03T09:00:00Z".parse().unwrap()));
        i.ende().await;
    }

    /// Without the consent port only the runner (`bank_sync`) ends an expired Bankzugang; another
    /// program of the installation is refused like a person ("no provider").
    #[tokio::test]
    async fn without_the_consent_port_only_the_runner_ends_an_expired_bankzugang() {
        let i = start().await;
        let (id, _, _) = sync_refused(&i, "anderes-programm@example.com", true, false).await;
        let mut exec = i.app.exec.clone();
        exec.services = Arc::new((*exec.services).clone().without::<decuma_ports::bank::Consent>());
        let mandant: Uuid = sqlx::query_scalar("select mandant_id from bank_connection where id = $1")
            .bind(id)
            .fetch_one(&mut i.admin().await)
            .await
            .unwrap();
        i.clock.set("2026-09-01T09:00:00Z".parse().unwrap());
        let r = exec
            .execute(Call {
                actor: Actor::System { name: "other".into() },
                session: None,
                address: None,
                sprache: Default::default(),
                target: Target::Mandant(MandantId(mandant)),
                name: "bank_connection.sync".into(),
                payload: json!({ "id": id }),
                idempotency_key: None,
                begruendung: Some("Test".into()),
                origin: None,
            })
            .await;
        assert_eq!(r.map_err(|e| e.code), Err(Code::NotAllowed));
        assert_eq!(state_of(&i, id).await.0, "active");
        i.ende().await;
    }

    /// `bank_connection.sync` of a Bankzugang by `actor` under `mandant`.
    fn sync_as(actor: &str, mandant: &str, id: &str) -> Call {
        Call {
            actor: Actor::System { name: actor.into() },
            session: None,
            address: None,
            sprache: Default::default(),
            target: Target::Mandant(MandantId(mandant.parse().unwrap())),
            name: "bank_connection.sync".into(),
            payload: json!({ "id": id }),
            idempotency_key: None,
            begruendung: Some("Test".into()),
            origin: None,
        }
    }

    /// ADR 0058: a start the account holder abandoned at the bank ends at the first round after its
    /// 30 minutes, as a late callback ends in `bank_connection.complete`: failed, reason timeout,
    /// Event `bank_connection.ended`. A start still within its 30 minutes is left alone.
    #[tokio::test]
    async fn an_abandoned_start_ends_as_timeout_at_the_next_round() {
        let i = start().await;
        let (t, m) = i.gmbh("verlassen@example.com").await;
        i.consent.set(account(1, None, "0.00", vec![]));
        let (old, _, _) = i.start_bank(&t, &m, None).await;
        i.clock.set("2026-02-02T09:20:00Z".parse().unwrap());
        let (fresh, _, _) = i.start_bank(&t, &m, None).await;
        i.clock.set("2026-02-02T09:31:00Z".parse().unwrap());
        assert_eq!(decuma_buchhaltung::bank_schedule::round(&i.app.exec).await.unwrap(), 0);
        let c = i.connection(&t, &m, &old).await;
        assert_eq!(
            (c["state"].as_str(), c["end_reason"].as_str()),
            (Some("failed"), Some("timeout"))
        );
        assert_eq!(i.connection(&t, &m, &fresh).await["state"], "pending");
        let ended: Vec<Value> = sqlx::query_scalar("select payload from event where type = 'bank_connection.ended'")
            .fetch_all(&mut i.admin().await)
            .await
            .unwrap();
        assert_eq!(
            ended,
            vec![json!({ "bank_connection_id": old, "state": "failed", "end_reason": "timeout" })]
        );
        i.ende().await;
    }

    /// Only the runner ends an abandoned start, and only under its own Mandant: a person and another
    /// program of the installation are refused as for any Bankzugang that is not active, and the
    /// runner's call under another Mandant does not find it (RLS).
    #[tokio::test]
    async fn only_the_runner_ends_an_abandoned_start_in_its_own_mandant() {
        let i = start().await;
        let (t, m) = i.gmbh("verlassen-a@example.com").await;
        let (_, other) = i.gmbh("verlassen-b@example.com").await;
        i.consent.set(account(1, None, "0.00", vec![]));
        let (id, _, _) = i.start_bank(&t, &m, None).await;
        i.clock.set("2026-02-02T09:31:00Z".parse().unwrap());
        let (s, r) = i.cmd(&t, &m, "bank_connection.sync", json!({ "id": id })).await;
        assert_eq!(s, 409, "a person: {r}");
        let exec = &i.app.exec;
        let refused = [
            (exec.execute(sync_as("other", &m, &id)).await, Code::Conflict),
            (exec.execute(sync_as("bank_sync", &other, &id)).await, Code::NotFound),
        ];
        for (r, code) in refused {
            assert_eq!(r.map_err(|e| e.code), Err(code));
        }
        assert_eq!(i.connection(&t, &m, &id).await["state"], "pending");
        let r = exec.execute(sync_as("bank_sync", &m, &id)).await.unwrap();
        assert_eq!(r["state"], "failed", "{r}");
        i.ende().await;
    }
}

/// The bank picker's logos come from this origin: only the logo of a bank the port lists for the
/// caller's Mandant, only an image, at most 256 KiB, no redirect followed, a failure remembered.
#[tokio::test]
async fn the_logo_of_a_listed_bank_is_served_from_this_origin() {
    use axum::http::header::{CONTENT_TYPE, LOCATION};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let png = b"\x89PNG\r\n\x1a\n synthetic".to_vec();
    let bild = png.clone();
    let html_hits = Arc::new(AtomicUsize::new(0));
    let hits = html_hits.clone();
    let origin = axum::Router::new()
        .route(
            "/png",
            axum::routing::get(move || async move { ([(CONTENT_TYPE, "image/png")], bild) }),
        )
        .route(
            "/html",
            axum::routing::get(move || async move {
                hits.fetch_add(1, Ordering::SeqCst);
                ([(CONTENT_TYPE, "text/html")], "<script></script>")
            }),
        )
        .route(
            "/big",
            axum::routing::get(|| async { ([(CONTENT_TYPE, "image/png")], vec![0u8; 300 * 1024]) }),
        )
        .route(
            "/svg",
            axum::routing::get(|| async {
                (
                    [(CONTENT_TYPE, "image/svg+xml")],
                    "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
                )
            }),
        )
        .route(
            "/moved",
            axum::routing::get(|| async { (axum::http::StatusCode::FOUND, [(LOCATION, "/png")]) }),
        );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let o = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, origin).await.unwrap() });
    let i = start().await;
    // The fake's local addresses are fetched only by `decuma dev`; the served router guards always.
    let dl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dev = format!("http://{}", dl.local_addr().unwrap());
    let dev_router = decuma_server::dev_router(i.app.clone(), i.clock.clone());
    tokio::spawn(async move { axum::serve(dl, dev_router).await.unwrap() });
    let (t, m) = i.gmbh("logo@example.com").await;
    let (_, fremd) = i.gmbh("logo-fremd@example.com").await;
    i.consent.set_logo("Musterbank", &format!("{o}/png"));
    i.consent.set_logo("Beispielbank", &format!("{o}/html"));
    i.consent.set_logo("Geschäftsbank Muster", &format!("{o}/big"));
    i.consent.set_logo("Privatbank Beispiel", &format!("{o}/moved"));
    let logo = |base: &str, country: &str, name: &str, auth: bool, mandant: &str| {
        let url =
            reqwest::Url::parse_with_params(&format!("{base}/v1/bank_logo"), [("country", country), ("name", name)])
                .unwrap();
        let r = i.http.get(url).header("decuma-mandant", mandant);
        if auth { r.bearer_auth(&t) } else { r }.send()
    };
    let get = |country: &str, name: &str, auth: bool, mandant: &str| logo(&dev, country, name, auth, mandant);

    let r = get("DE", "Musterbank", true, &m).await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "image/png");
    assert_eq!(r.headers()["cache-control"], "private, max-age=86400");
    assert_eq!(r.headers()["x-content-type-options"], "nosniff");
    assert_eq!(
        r.headers()["content-security-policy"],
        "default-src 'none'; style-src 'unsafe-inline'; sandbox"
    );
    assert_eq!(r.bytes().await.unwrap().to_vec(), png);
    // A name the port did not list, a page that is no image, an image over the cap, a redirect, a
    // listed bank without a logo: none.
    for (country, name) in [
        ("DE", "Unbekannte Bank"),
        ("DE", "Beispielbank"),
        ("DE", "Geschäftsbank Muster"),
        ("DE", "Privatbank Beispiel"),
        ("FR", "Banque Exemple"),
    ] {
        assert_eq!(get(country, name, true, &m).await.unwrap().status(), 404, "{name}");
    }
    // The page that is no image is not fetched again on the next request.
    assert_eq!(get("DE", "Beispielbank", true, &m).await.unwrap().status(), 404);
    assert_eq!(html_hits.load(Ordering::SeqCst), 1);
    // Another Mandant's or no credentials: nothing, not even a listed bank's logo.
    assert_eq!(get("DE", "Musterbank", true, &fremd).await.unwrap().status(), 404);
    assert_eq!(get("DE", "Musterbank", false, &m).await.unwrap().status(), 401);
    // No SVG: opened on its own it would render on this origin.
    i.consent.set_logo("Musterbank", &format!("{o}/svg"));
    assert_eq!(get("DE", "Musterbank", true, &m).await.unwrap().status(), 404);
    // The served router fetches no local address, whatever the port is, and has no dev route.
    i.consent.set_logo("Musterbank", &format!("{o}/png?served"));
    assert_eq!(logo(&i.url, "DE", "Musterbank", true, &m).await.unwrap().status(), 404);
    let setzen = |base: &str| {
        i.http
            .put(format!("{base}/dev/bank_consent/logo"))
            .json(&json!({ "name": "Musterbank", "url": format!("{o}/png") }))
            .send()
    };
    assert_eq!(setzen(&i.url).await.unwrap().status(), 404);
    assert_eq!(setzen(&dev).await.unwrap().status(), 200);
    i.ende().await;
}

/// The router as `decuma serve` builds it for an https address: a Secure session cookie, no dev
/// route, and a logo at a local address refused although the port is the fake.
#[tokio::test]
async fn the_served_router_keeps_its_guards() {
    use axum::http::header::CONTENT_TYPE;
    let origin = axum::Router::new().route(
        "/png",
        axum::routing::get(|| async { ([(CONTENT_TYPE, "image/png")], b"\x89PNG\r\n\x1a\n".to_vec()) }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let o = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, origin).await.unwrap() });
    let i = start().await;
    let sl = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let served = format!("http://{}", sl.local_addr().unwrap());
    let router = decuma_server::serve_router(i.app.clone(), "https://decuma.example");
    tokio::spawn(async move { axum::serve(sl, router).await.unwrap() });
    let (t, m) = i.gmbh("served@example.com").await;
    i.consent.set_logo("Musterbank", &format!("{o}/png?served-router"));

    // An Account without a second factor signs in from the browser.
    let email = "cookie@example.com";
    i.post(
        "/v1/commands/account.register",
        None,
        None,
        json!({ "email": email, "password": PASSWORT }),
        None,
    )
    .await;
    let post = i.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
    let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
    let token = link.split("token=").nth(1).unwrap();
    i.post(
        "/v1/commands/account.confirm_email",
        None,
        None,
        json!({ "token": token }),
        None,
    )
    .await;
    let r = i
        .http
        .post(format!("{served}/v1/commands/session.sign_in"))
        .header("x-decuma-client", "web")
        .json(&json!({ "payload": { "email": email, "password": PASSWORT } }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let cookie = r.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(cookie.contains("; Secure"), "{cookie}");
    let r = i
        .http
        .put(format!("{served}/dev/bank_consent/logo"))
        .json(&json!({ "name": "Musterbank", "url": format!("{o}/png") }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    let url = reqwest::Url::parse_with_params(
        &format!("{served}/v1/bank_logo"),
        [("country", "DE"), ("name", "Musterbank")],
    )
    .unwrap();
    let r = i
        .http
        .get(url)
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
    i.ende().await;
}
