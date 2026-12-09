//! Privat 1 (#130): the Einkommensteuererklärung through the command layer, one test per
//! acceptance criterion without a screen, against a local instance with the clock set. The tax
//! figures themselves are proven by the case catalog of the engine (crate decuma-einkommensteuer,
//! tests/katalog.rs); here the records, the surfaces and the Meldung. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_cli::Client;
use decuma_core::{SettableClock, Uuid};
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
    _clock: Arc<SettableClock>,
    http: reqwest::Client,
    lesung: Arc<decuma_ports::LesungFake>,
    quelle: Arc<decuma_ports::HinweisquelleFake>,
}

async fn start(zeit: &str) -> I {
    seeded(zeit, false, None).await.0
}

/// With `fakes` the OCR fake and the fake Hinweis provider are the installation's ports.
async fn start_mit(zeit: &str, fakes: bool) -> I {
    seeded(zeit, fakes, None).await.0
}

/// The instance at `zeit` on a copy of the seeded template of `seed` (with the seed's variables),
/// or on an empty database; with `fakes`, the reading and the Hinweis source are fakes.
async fn seeded(zeit: &str, fakes: bool, seed: Option<&str>) -> (I, std::collections::BTreeMap<String, String>) {
    let o = common::open(zeit, seed).await;
    let (app, lesung, quelle) = if fakes {
        let (app, l) = o.app.mit_lesung_fake();
        let (app, q) = app.mit_hinweisquelle_fake();
        (app, l, q)
    } else {
        (o.app, Default::default(), Default::default())
    };
    let i = I {
        url: common::serve(&app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app,
        _clock: o.clock,
        http: reqwest::Client::new(),
        lesung,
        quelle,
    };
    (i, o.vars)
}

impl I {
    async fn post(
        &self,
        path: &str,
        token: &str,
        mandant: Option<&str>,
        payload: Value,
        key: Option<&str>,
    ) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}{path}", self.url))
            .bearer_auth(token)
            .json(&json!({ "payload": payload }))
            .header("accept-language", "de");
        if let Some(m) = mandant {
            r = r.header("decuma-mandant", m);
        }
        if let Some(k) = key {
            r = r.header("idempotency-key", k);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn cmd(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/commands/{name}"), t, Some(m), p, None).await
    }
    async fn ok(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.cmd(t, m, name, p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.post(&format!("/v1/queries/{name}"), t, Some(m), p, None).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn account(&self, email: &str) -> String {
        let anon = |name: &str, p: Value| {
            self.http
                .post(format!("{}/v1/commands/{name}", self.url))
                .json(&json!({ "payload": p }))
                .send()
        };
        anon("account.register", json!({ "email": email, "password": PASSWORT }))
            .await
            .unwrap();
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        anon(
            "account.confirm_email",
            json!({ "token": link.split("token=").nth(1).unwrap() }),
        )
        .await
        .unwrap();
        let r: Value = self
            .http
            .post(format!("{}/v1/commands/session.sign_in", self.url))
            .json(&json!({ "payload": { "email": email, "password": PASSWORT } }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let t = r["token"].as_str().unwrap().to_string();
        // Critical Commands (API-Schlüssel, Freigabe) need the second factor (ADR 0036).
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        t
    }
    /// A household Mandant with Max and Erika Mustermann; returns (token, Mandant, [Person ids]).
    async fn haushalt(&self, t: &str, name: &str) -> (String, Vec<String>) {
        let (_, r) = self
            .post(
                "/v1/commands/mandant.create",
                t,
                None,
                json!({ "display_name": name, "mandantenart": "natuerliche_person",
                        "persons": [{ "first_name": "Max", "last_name": "Mustermann" }, { "first_name": "Erika", "last_name": "Mustermann" }] }),
                None,
            )
            .await;
        let m = r["mandant_id"].as_str().unwrap().to_string();
        let l = self.q(t, &m, "mandant.get", json!({})).await;
        let ids = l["persons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap().to_string())
            .collect();
        (m, ids)
    }
    /// Uploads a synthetic PDF; returns its hash and the Beleg of beleg.deliver, after `vorher`
    /// set the fakes' answers for that hash.
    async fn beleg(&self, t: &str, m: &str, text: &str, vorher: impl FnOnce(&str)) -> String {
        let r: Value = self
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
        let hash = r["hash"].as_str().unwrap().to_string();
        vorher(&hash);
        let b = self
            .ok(t, m, "beleg.deliver", json!({ "pages": [hash], "channel": "app" }))
            .await;
        b["beleg_id"].as_str().unwrap().to_string()
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.ablage_dir);
        self.db.drop().await.unwrap();
    }
}

/// The Commands that enter the base household of kb beispiel-muster-haushalt-2025.md.
fn basis(p: &[String]) -> Vec<(&'static str, Value)> {
    let lstb = |brutto, lst, rv, kv, pv, av| json!({ "bruttoarbeitslohn": brutto, "lohnsteuer": lst, "rv_arbeitgeber": rv, "rv_arbeitnehmer": rv, "kv": kv, "pv": pv, "av": av });
    let aufwand = |art: &str, betrag: &str| {
        (
            "input.set",
            json!({ "year": 2025, "kind": "aufwand", "werte": { "art": art, "betrag": betrag } }),
        )
    };
    vec![
        ("tax_return.create", json!({ "year": 2025 })),
        (
            "private.set_master_record",
            json!({ "kind": "ehe", "werte": { "verheiratet_am": "2010-06-01" } }),
        ),
        (
            "private.set_master_record",
            json!({ "kind": "person", "bezug": p[0], "werte": { "identifikationsnummer": "IDNR-MUSTER-A" } }),
        ),
        (
            "private.set_master_record",
            json!({ "kind": "person", "bezug": p[1], "werte": { "identifikationsnummer": "IDNR-MUSTER-B" } }),
        ),
        (
            "private.set_master_record",
            json!({ "kind": "kind", "werte": { "name": "Kind Mustermann", "monate": 12 } }),
        ),
        (
            "input.set",
            json!({ "year": 2025, "kind": "lohnsteuerbescheinigung", "bezug": p[0], "werte": lstb("60000.00", "10000.00", "5580.00", "4800.00", "1100.00", "780.00") }),
        ),
        (
            "input.set",
            json!({ "year": 2025, "kind": "lohnsteuerbescheinigung", "bezug": p[1], "werte": lstb("36000.00", "4500.00", "3348.00", "2900.00", "650.00", "470.00") }),
        ),
        (
            "input.set",
            json!({ "year": 2025, "kind": "arbeit", "bezug": p[0], "werte": { "entfernung_km": 30, "arbeitstage": 150, "tage_zu_hause": 70, "arbeitsmittel": "200.00", "fortbildung": "500.00", "kontofuehrung": "16.00" } }),
        ),
        (
            "input.set",
            json!({ "year": 2025, "kind": "arbeit", "bezug": p[1], "werte": { "entfernung_km": 8, "arbeitstage": 200, "kontofuehrung": "16.00" } }),
        ),
        aufwand("kinderbetreuung", "3000.00"),
        aufwand("spende", "500.00"),
        aufwand("krankheitskosten", "1500.00"),
        aufwand("handwerker", "1000.00"),
        aufwand("haushaltsnahe_dienstleistung", "500.00"),
        aufwand("sonstige_vorsorge", "100.00"),
        ("tax_return.configure", json!({ "year": 2025, "haelftig": true })),
    ]
}

fn n(v: &Value) -> String {
    let s = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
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

/// Joint figures of the worked example (kb beispiel-muster-haushalt-2025.md, "Zusammenveranlagung").
fn pruefe_basis(e: &Value) {
    let z = &e["result"]["zusammen"];
    assert_eq!(n(&z["einkommen"]), "71194", "{z}");
    assert_eq!(n(&z["festzusetzende_einkommensteuer"]), "11596");
    assert_eq!(n(&z["erstattung"]), "2904");
    assert_eq!(n(&e["result"]["unterschied"]), "249");
    assert_eq!(e["frist"]["kind"], "antrag");
    assert_eq!(e["frist"]["date"], "2029-12-31");
}

/// The base household entered through REST, the CLI and MCP with an API-Schlüssel yields the same
/// Angaben and the same estimate; a repeated key with another payload is idempotency_conflict; a
/// change shows old and new value in the Command-Log; the comparison Hinweis has the document's
/// wording and the Hinweis on further insurance contributions the effect 0,00.
#[tokio::test(flavor = "multi_thread")]
async fn the_base_household_through_rest_cli_and_mcp() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("erika.mustermann@example.com").await;
    let mut ergebnisse = vec![];
    for weg in ["rest", "cli", "mcp"] {
        let (m, p) = i.haushalt(&t, &format!("Haushalt {weg}")).await;
        let (_, k) = i
            .cmd(
                &t,
                &m,
                "api_key.create",
                json!({ "name": "Agent", "approval_classes": ["ledger_write", "administration"] }),
            )
            .await;
        let key = k["token"].as_str().unwrap().to_string();
        let registry = decuma_server::registry("").unwrap();
        let client = Client::new(&i.url, Some(key.clone()), None);
        for (name, payload) in basis(&p) {
            match weg {
                "rest" => {
                    let (s, r) = i.post(&format!("/v1/commands/{name}"), &key, None, payload, None).await;
                    assert_eq!(s, 200, "{name}: {r}");
                }
                "cli" => {
                    let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
                        .args([name, "--payload", &payload.to_string(), "--output", "json"])
                        .env("DECUMA_URL", &i.url)
                        .env("DECUMA_API_KEY", &key)
                        .output()
                        .unwrap();
                    assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
                }
                _ => {
                    let res = decuma_mcp::handle(
                        &registry,
                        &client,
                        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                                 "params": { "name": name.replace('.', "_"), "arguments": { "payload": payload, "rationale": "Test" } } }),
                    )
                    .await
                    .unwrap();
                    assert_ne!(res["result"]["isError"], true, "{name}: {res}");
                }
            }
        }
        let e = i.q(&key, &m, "tax_return.get", json!({ "year": 2025 })).await;
        pruefe_basis(&e);
        ergebnisse.push((m, e));
    }
    let gleich = |e: &Value| {
        let mut angaben: Vec<String> = e["angaben"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| json!([a["kind"], a["werte"]]).to_string())
            .collect();
        angaben.sort();
        (
            angaben,
            e["result"]["zusammen"]["festzusetzende_einkommensteuer"].clone(),
            e["einfach"]["amount"].clone(),
        )
    };
    assert_eq!(gleich(&ergebnisse[0].1), gleich(&ergebnisse[1].1));
    assert_eq!(gleich(&ergebnisse[0].1), gleich(&ergebnisse[2].1));

    let (m, e) = &ergebnisse[0];
    let hinweis = |code: &str| {
        e["notices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["code"] == code)
            .cloned()
            .unwrap()
    };
    assert_eq!(
        hinweis("vergleich_veranlagungsart")["text"],
        "Bei Zusammenveranlagung ist die Einkommensteuer um 249,00 € niedriger als bei Einzelveranlagung (§ 26b, § 32a Abs. 5 EStG)."
    );
    // No provider configured: only rule-computed Hinweise, and reading for Hinweise is refused.
    assert_eq!(e["hinweis_lesung"], false);
    assert!(
        e["notices"].as_array().unwrap().iter().all(|h| h["quelle"] == "regel"),
        "{}",
        e["notices"]
    );
    let (s, r) = i
        .cmd(
            &t,
            m,
            "notice.create_from_beleg",
            json!({ "year": 2025, "beleg_id": Uuid::new_v4() }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Interview"), "{r}");
    let v = hinweis("wirkt_sich_nicht_aus_vorsorge");
    assert_eq!(n(&v["wirkung"]), "0");
    assert!(
        v["text"]
            .as_str()
            .unwrap()
            .starts_with("Weitere Versicherungsbeiträge wirken sich nicht aus")
    );
    assert!(
        e["einfach"]["satz"]
            .as_str()
            .unwrap()
            .starts_with("Ihr bekommt voraussichtlich 2.904,00 €")
    );

    // Idempotency: the same key with another payload.
    let p1 = json!({ "year": 2025, "kind": "aufwand", "werte": { "art": "spende", "betrag": "10.00" } });
    let p2 = json!({ "year": 2025, "kind": "aufwand", "werte": { "art": "spende", "betrag": "20.00" } });
    let (s, _) = i
        .post("/v1/commands/input.set", &t, Some(m), p1, Some("schluessel-1"))
        .await;
    assert_eq!(s, 200);
    let (s, r) = i
        .post("/v1/commands/input.set", &t, Some(m), p2, Some("schluessel-1"))
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("idempotency_conflict")), "{r}");

    // A change: old and new value are both in the Command-Log (payloads of the two Commands).
    let spende = e["angaben"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["werte"]["art"] == "spende")
        .unwrap()["id"]
        .clone();
    i.ok(
        &t,
        m,
        "input.set",
        json!({ "year": 2025, "id": spende, "kind": "aufwand", "werte": { "art": "spende", "betrag": "600.00" } }),
    )
    .await;
    let mut db = sqlx::PgConnection::connect_with(&i.db.admin.clone().database(&i.db.name))
        .await
        .unwrap();
    let log: Vec<Value> =
        sqlx::query_scalar("select payload from command_log where command = 'input.set' order by seq")
            .fetch_all(&mut db)
            .await
            .unwrap_or_default();
    let betraege: Vec<String> = log
        .iter()
        .filter(|p| p["werte"]["art"] == "spende")
        .map(|p| p["werte"]["betrag"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(
        betraege.contains(&"500.00".to_string()) && betraege.contains(&"600.00".to_string()),
        "{betraege:?}"
    );
    i.ende().await;
}

use sqlx::Connection;

/// An API-Schlüssel with the right class: the household entered, the Freigabe asked for through the
/// CLI or MCP is refused as needs_human and the Meldung stays an entwurf (read back, REST is the
/// oracle).
async fn freigabe_ohne_mensch(weg: &str) {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("max.mustermann@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt").await;
    for (name, payload) in basis(&p) {
        i.ok(&t, &m, name, payload).await;
    }
    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing", "ledger_write"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let mel = json!({ "meldung": "est-2025" });
    let l = i.q(&t, &m, "est.get_filing", mel.clone()).await;
    let payload =
        json!({ "meldung": "est-2025", "hash": l["stand_hash"], "offene_punkte_gelesen": true, "fuer_beide": true });
    let text = if weg == "cli" {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
            .args(["est.release", "--payload", &payload.to_string(), "--output", "json"])
            .env("DECUMA_URL", &i.url)
            .env("DECUMA_API_KEY", &key)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(6), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr)
    } else {
        let res = decuma_mcp::handle(
            &decuma_server::registry("").unwrap(),
            &Client::new(&i.url, Some(key), None),
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": { "name": "est_release", "arguments": { "payload": payload, "rationale": "Test" } } }),
        )
        .await
        .unwrap();
        assert_eq!(res["result"]["isError"], true, "{res}");
        assert_eq!(res["result"]["structuredContent"]["code"], "needs_human", "{res}");
        res.to_string()
    };
    assert!(text.contains("needs_human"), "{text}");
    assert!(!text.to_lowercase().contains("steuerberater"), "{text}");
    assert_eq!(i.q(&t, &m, "est.get_filing", mel).await["state"], "entwurf");
}

#[tokio::test(flavor = "multi_thread")]
async fn freigabe_needs_human_through_the_cli() {
    freigabe_ohne_mensch("cli").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn freigabe_needs_human_through_mcp() {
    freigabe_ohne_mensch("mcp").await;
}

/// Freigabe of the joint Erklärung: refused for an API-Schlüssel (needs_human), bound to the hash;
/// a change that leaves every form value equal keeps it, a changed value voids it and marks the
/// input sheet outdated; after the Transferticket a change returns erklaerung_bereits_abgegeben and
/// shows transmitted and new value side by side.
#[tokio::test(flavor = "multi_thread")]
async fn freigabe_of_the_joint_erklaerung() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("max.mustermann@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt").await;
    for (name, payload) in basis(&p) {
        i.ok(&t, &m, name, payload).await;
    }
    let mel = json!({ "meldung": "est-2025" });
    let l = i.q(&t, &m, "est.get_filing", mel.clone()).await;
    assert_eq!(l["state"], "entwurf");
    assert_eq!(l["persons"].as_array().unwrap().len(), 2);
    assert!(l["haftung"].as_str().unwrap().contains("§ 44 Abs. 1 AO"));
    assert!(l["schaetzung"]["notice"].as_str().unwrap().starts_with("Schätzung"));
    let frei =
        |h: &Value| json!({ "meldung": "est-2025", "hash": h, "offene_punkte_gelesen": true, "fuer_beide": true });

    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing", "ledger_write"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let (s, r) = i
        .post("/v1/commands/est.release", &key, None, frei(&l["stand_hash"]), None)
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "est.release",
            json!({ "meldung": "est-2025", "hash": l["stand_hash"], "offene_punkte_gelesen": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let f = i.ok(&t, &m, "est.release", frei(&l["stand_hash"])).await;
    assert_eq!(f["hash"], l["stand_hash"]);
    assert_eq!(i.q(&t, &m, "est.get_filing", mel.clone()).await["state"], "freigegeben");

    // A Beleg added to an Angabe changes no form value: still released.
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let lstb = e["angaben"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "lohnsteuerbescheinigung")
        .unwrap()
        .clone();
    i.ok(&t, &m, "input.set", json!({ "year": 2025, "id": lstb["id"], "kind": lstb["kind"], "bezug": lstb["bezug"], "werte": lstb["werte"], "beleg_ids": [Uuid::new_v4()] }))
        .await;
    assert_eq!(i.q(&t, &m, "est.get_filing", mel.clone()).await["state"], "freigegeben");
    // A changed value voids it.
    let mut w = lstb["werte"].clone();
    w["bruttoarbeitslohn"] = json!("60100.00");
    i.ok(
        &t,
        &m,
        "input.set",
        json!({ "year": 2025, "id": lstb["id"], "kind": "lohnsteuerbescheinigung", "bezug": lstb["bezug"], "werte": w }),
    )
    .await;
    let l2 = i.q(&t, &m, "est.get_filing", mel.clone()).await;
    assert_eq!(
        (l2["state"].as_str(), l2["release"]["state"].as_str()),
        (Some("entwurf"), Some("verfallen"))
    );
    assert_eq!(i.q(&t, &m, "est.input_sheet", mel.clone()).await["outdated"], true);
    let (s, _) = i.cmd(&t, &m, "est.transmit", mel.clone()).await;
    assert_eq!(s, 409);

    // Released again, filed by hand, Transferticket.
    i.ok(&t, &m, "est.release", frei(&l2["stand_hash"])).await;
    let u = i.ok(&t, &m, "est.transmit", mel.clone()).await;
    assert!(
        u["eingabeblatt"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["anlage"] == "N" && z["zeile"] == 5)
    );
    let v = i
        .ok(
            &t,
            &m,
            "est.mark_as_transmitted",
            json!({ "meldung": "est-2025", "transferticket": "TT-MUSTER-1" }),
        )
        .await;
    assert!(v["wie_es_weitergeht"].as_str().unwrap().contains("Bescheid"));
    // After a reload the Meldung itself carries the Transferticket, its day and what comes next.
    let gelesen = i.q(&t, &m, "est.get_filing", mel.clone()).await;
    assert_eq!(gelesen["state"], "uebermittelt");
    let u = &gelesen["transmitted"];
    assert_eq!(
        (&u["transferticket"], &u["transmitted_on"], &u["wie_es_weitergeht"]),
        (&v["transferticket"], &v["transmitted_on"], &v["wie_es_weitergeht"]),
        "{gelesen}"
    );
    w["bruttoarbeitslohn"] = json!("60200.00");
    let r = i
        .ok(&t, &m, "input.set", json!({ "year": 2025, "id": lstb["id"], "kind": "lohnsteuerbescheinigung", "bezug": lstb["bezug"], "werte": w }))
        .await;
    assert!(codes(&r).contains(&"tax_return_already_filed".to_string()), "{r}");
    let l3 = i.q(&t, &m, "est.get_filing", mel).await;
    let a = &l3["deviations"][0];
    assert_eq!(
        (a["transmitted"].as_str(), a["berechnet"].as_str()),
        (Some("60100"), Some("60200")),
        "{l3}"
    );
    i.ende().await;
}

/// The Einkommensteuerbescheid (#203): without a released Erklärung it is recorded with its
/// Einspruchsfrist in frist.list and the comparison is refused with the next step; against the
/// transmitted joint Erklärung a lower credited Lohnsteuer of Person A is one own deviation and the
/// Erstattung follows from it (est-bescheid-002, -006 through the command layer); the est.* Commands
/// act on an Einkommensteuerbescheid only.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_einkommensteuerbescheid_against_the_transmitted_erklaerung() {
    let i = start("2027-03-10T09:00:00Z").await;
    let t = i.account("max.mustermann@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2025-01-01", "finanzamt_land": "BE" }),
    )
    .await;
    for (name, payload) in basis(&p) {
        i.ok(&t, &m, name, payload).await;
    }
    let kopf = |rows: Value| json!({ "year": 2025, "kind": "jahresbescheid", "date": "2027-03-01", "bekanntgabeweg": "post", "angaben": { "rows": rows } });

    // Without an Erklärung: recorded, the Frist in the calendar, no comparison.
    let b0 = i
        .ok(
            &t,
            &m,
            "est.record_bescheid",
            kopf(json!({ "festzusetzende_einkommensteuer": "9000.00" })),
        )
        .await;
    assert!(codes(&b0).contains(&"comparison_not_possible".to_string()), "{b0}");
    assert_eq!(b0["frist_bis"], "2027-04-05", "{b0}");
    let (s, r) = i
        .q_status(&t, &m, "est.bescheid_comparison", json!({ "id": b0["id"] }))
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Erklärung"), "{r}");
    let fl = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    let frist: Vec<&Value> = fl["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["meldungsart"] == "einspruchsfrist")
        .collect();
    assert_eq!(
        (frist.len(), frist[0]["due_on"].as_str()),
        (1, Some("2027-04-05")),
        "{fl}"
    );

    // Released, filed by hand, Transferticket.
    let mel = json!({ "meldung": "est-2025" });
    let l = i.q(&t, &m, "est.get_filing", mel.clone()).await;
    i.ok(
        &t,
        &m,
        "est.release",
        json!({ "meldung": "est-2025", "hash": l["stand_hash"], "offene_punkte_gelesen": true, "fuer_beide": true }),
    )
    .await;
    i.ok(&t, &m, "est.transmit", mel).await;
    i.ok(
        &t,
        &m,
        "est.mark_as_transmitted",
        json!({ "meldung": "est-2025", "transferticket": "TT-MUSTER-2" }),
    )
    .await;
    // The declared values as the comparison reads them.
    let leer = i
        .ok(&t, &m, "est.record_bescheid", kopf(json!({ "festzusetzende_einkommensteuer": "0", "anzurechnende_lohnsteuer_person_a": "0", "anzurechnende_lohnsteuer_person_b": "0", "abrechnung_einkommensteuer": "0" })))
        .await;
    let v = i
        .q(&t, &m, "est.bescheid_comparison", json!({ "id": leer["id"] }))
        .await;
    assert_eq!(v["erklaert_herkunft"], "uebermittelt", "{v}");
    let erkl = |k: &str| -> rust_decimal::Decimal {
        let z = v["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == k)
            .unwrap();
        z["erklaert"].as_str().unwrap().parse().unwrap()
    };
    let (f, la, lb, a) = (
        erkl("festzusetzende_einkommensteuer"),
        erkl("anzurechnende_lohnsteuer_person_a"),
        erkl("anzurechnende_lohnsteuer_person_b"),
        erkl("abrechnung_einkommensteuer"),
    );
    assert_eq!(a, f - la - lb);
    assert_eq!(la.fract(), rust_decimal::Decimal::ZERO, "rounded up to full euro");

    let d = rust_decimal::Decimal::from(200);
    let b = i
        .ok(&t, &m, "est.record_bescheid", kopf(json!({ "festzusetzende_einkommensteuer": f.to_string(), "anzurechnende_lohnsteuer_person_a": (la - d).to_string(), "anzurechnende_lohnsteuer_person_b": lb.to_string(), "abrechnung_einkommensteuer": (a + d).to_string() })))
        .await;
    let id = b["id"].clone();
    let v = i.q(&t, &m, "est.bescheid_comparison", json!({ "id": id })).await;
    assert_eq!(
        (v["eigene"].as_i64(), v["folgende"].as_i64()),
        (Some(1), Some(1)),
        "{v}"
    );
    let abschluss = v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["schluessel"] == "abrechnung_einkommensteuer")
        .unwrap();
    assert_eq!(
        abschluss["folgt_aus"],
        json!(["anzurechnende Lohnsteuer Person A"]),
        "{v}"
    );
    // An Erstattung carries no due date; an Abschlusszahlung does.
    let pay = b["payments"].as_array().unwrap();
    assert!(
        !pay.is_empty()
            && pay
                .iter()
                .all(|z| z["name"].as_str().unwrap().starts_with("Erstattung") == z["due"].is_null()),
        "{b}"
    );
    assert_eq!(
        i.q(&t, &m, "bescheid.get", json!({ "id": id })).await["frist_bis"],
        "2027-04-05"
    );

    // The est.* Commands refuse a Bescheid of another Steuerart.
    let k = i
        .ok(&t, &m, "bescheid.record", json!({ "steuerart": "umsatzsteuer", "year": 2025, "kind": "jahresbescheid", "date": "2027-03-01", "bekanntgabeweg": "post" }))
        .await;
    let (s, _) = i.cmd(&t, &m, "est.confirm_bescheid", json!({ "id": k["id"] })).await;
    assert_eq!(s, 422);
    let c = i.ok(&t, &m, "est.confirm_bescheid", json!({ "id": id })).await;
    assert!(codes(&c).contains(&"deviations_open".to_string()), "{c}");
    i.ende().await;
}

/// Einzelveranlagung of spouses: two Meldungen, each with its own hash and Freigabe; releasing
/// one leaves the other an Entwurf.
#[tokio::test(flavor = "multi_thread")]
async fn slow_einzelveranlagung_has_two_meldungen() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("max.einzeln@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt").await;
    for (name, payload) in basis(&p) {
        i.ok(&t, &m, name, payload).await;
    }
    i.ok(
        &t,
        &m,
        "tax_return.configure",
        json!({ "year": 2025, "veranlagungsart": "einzelveranlagung_ehegatten", "aufteilung_35a_a": "0.7" }),
    )
    .await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    // The tax of the Einzelveranlagung is the sum over both spouses.
    let d = |v: &Value| n(v).parse::<decuma_core::Betrag>().unwrap();
    let steuer: decuma_core::Betrag = e["result"]["einzeln"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| d(&r["festzusetzende_einkommensteuer"]) + d(&r["solidaritaetszuschlag"]))
        .sum();
    assert_eq!(d(&e["result"]["individually_total"]["tax"]), steuer, "{e}");
    // The notified § 35a split reads back, so the screen shows what was stated.
    assert_eq!(n(&e["aufteilung_35a_a"]), "0.7", "{}", e["aufteilung_35a_a"]);
    i.ok(
        &t,
        &m,
        "tax_return.configure",
        json!({ "year": 2025, "aufteilung_35a_a": null }),
    )
    .await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert!(e["aufteilung_35a_a"].is_null());
    // An open section is named as the app names it, not by its key.
    let texte: Vec<&str> = e["offene_punkte"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["code"] == "abschnitt_offen")
        .map(|p| p["text"].as_str().unwrap())
        .collect();
    assert!(
        texte.contains(&"Der Abschnitt „Wege und Homeoffice“ ist noch nicht erledigt."),
        "{texte:?}"
    );
    let namen: Vec<&str> = e["meldungen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["meldung"].as_str().unwrap())
        .collect();
    assert_eq!(namen, ["est-2025-a", "est-2025-b"]);
    let a = i.q(&t, &m, "est.get_filing", json!({ "meldung": "est-2025-a" })).await;
    let b = i.q(&t, &m, "est.get_filing", json!({ "meldung": "est-2025-b" })).await;
    assert_ne!(a["stand_hash"], b["stand_hash"]);
    // Half of the joint Kinderbetreuung in each Meldung.
    let kb = |x: &Value| {
        x["werte"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["schluessel"] == "kind.kinderbetreuung")
            .unwrap()["wert"]
            .clone()
    };
    assert_eq!(kb(&a), "1500");
    i.ok(
        &t,
        &m,
        "est.release",
        json!({ "meldung": "est-2025-a", "hash": a["stand_hash"], "offene_punkte_gelesen": true }),
    )
    .await;
    assert_eq!(
        i.q(&t, &m, "est.get_filing", json!({ "meldung": "est-2025-a" })).await["state"],
        "freigegeben"
    );
    assert_eq!(
        i.q(&t, &m, "est.get_filing", json!({ "meldung": "est-2025-b" })).await["state"],
        "entwurf"
    );
    let (s, _) = i
        .q_status(&t, &m, "est.get_filing", json!({ "meldung": "est-2025" }))
        .await;
    assert_eq!(s, 422);
    i.ende().await;
}

impl I {
    async fn q_status(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/queries/{name}"), t, Some(m), p, None).await
    }
}

/// Refusals and warnings of the records, the case outside the scope, and a Hinweis of the user's
/// own agent taken over: it moves the estimate by exactly its stated effect; "Nicht relevant" can be
/// taken back.
#[tokio::test(flavor = "multi_thread")]
async fn refusals_warnings_and_hinweise() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("erika.regeln@example.com").await;
    let (_, g) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            None,
        )
        .await;
    let (s, r) = i
        .cmd(
            &t,
            g["mandant_id"].as_str().unwrap(),
            "tax_return.create",
            json!({ "year": 2025 }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");

    let (m, p) = i.haushalt(&t, "Haushalt").await;
    let (s, r) = i.cmd(&t, &m, "tax_return.create", json!({ "year": 2026 })).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "input.set",
            json!({ "year": 2025, "kind": "aufwand", "werte": { "art": "spende", "betrag": "1.00" } }),
        )
        .await;
    assert_eq!(s, 422, "no Erklärung yet");
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "tax_return.configure",
            json!({ "year": 2025, "veranlagungsart": "zusammenveranlagung" }),
        )
        .await;
    assert_eq!(s, 422);
    assert!(r["detail"].as_str().unwrap().contains("Ehe"), "{r}");
    let (s, r) = i
        .cmd(&t, &m, "input.set", json!({ "year": 2025, "kind": "arbeit", "bezug": p[0], "werte": { "arbeitstage": 300, "tage_zu_hause": 100 } }))
        .await;
    assert_eq!(s, 422);
    assert!(r["detail"].as_str().unwrap().contains("tage_zu_hause"), "{r}");
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "input.set",
            json!({ "year": 2025, "kind": "arbeit", "bezug": Uuid::new_v4(), "werte": {} }),
        )
        .await;
    assert_eq!(s, 422, "a Person of another Mandant");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "private.set_master_record",
            json!({ "kind": "rente", "bezug": p[0], "werte": { "art": "basis" } }),
        )
        .await;
    assert_eq!(s, 422);
    assert!(r["detail"].as_str().unwrap().contains("beginn"), "{r}");

    // An entry below the Arbeitnehmer-Pauschbetrag: no effect, with the amount still missing.
    i.ok(&t, &m, "input.set", json!({ "year": 2025, "kind": "lohnsteuerbescheinigung", "bezug": p[1], "werte": { "bruttoarbeitslohn": "36000.00", "lohnsteuer": "4500.00" } }))
        .await;
    let r = i
        .ok(&t, &m, "input.set", json!({ "year": 2025, "kind": "arbeit", "bezug": p[1], "werte": { "entfernung_km": 8, "arbeitstage": 200, "kontofuehrung": "16.00" } }))
        .await;
    let w = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "no_effect")
        .unwrap();
    assert!(w["text"].as_str().unwrap().contains("734,00 €"), "{w}");
    let vorher = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let wirkung = i
        .q(
            &t,
            &m,
            "tax_return.effect",
            json!({ "year": 2025, "abschnitt": "wege" }),
        )
        .await;
    assert_eq!(n(&wirkung["wirkung"]), "0");

    // Cash for a craftsman: warning and no effect.
    let r = i
        .ok(&t, &m, "input.set", json!({ "year": 2025, "kind": "aufwand", "werte": { "art": "handwerker", "betrag": "1000.00", "ueberweisung": false } }))
        .await;
    assert!(codes(&r).contains(&"payment_method_not_eligible".to_string()), "{r}");
    let bar = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(bar["einfach"]["amount"], vorher["einfach"]["amount"]);

    // A Hinweis of the user's own agent: taken over, the estimate moves by its effect.
    let h = i
        .ok(
            &t,
            &m,
            "notice.record",
            json!({ "year": 2025, "title": "Spende an den Musterverein", "norm": "§ 10b EStG",
              "proposal": { "kind": "aufwand", "werte": { "art": "spende", "betrag": "800.00" } } }),
        )
        .await;
    let ueb = i.ok(&t, &m, "notice.adopt", json!({ "id": h["id"] })).await;
    assert!(ueb["angabe_id"].is_string());
    let nach = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let d = |x: &Value| x["einfach"]["amount"].as_str().unwrap().parse::<f64>().unwrap();
    assert!(
        (d(&nach) - d(&bar) - h["wirkung"].as_str().unwrap().parse::<f64>().unwrap()).abs() < 0.001,
        "{h} {nach}"
    );
    i.ok(
        &t,
        &m,
        "notice.dismiss",
        json!({ "year": 2025, "code": "pflicht_frist" }),
    )
    .await;
    let x = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert!(
        x["notices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "pflicht_frist" && h["state"] == "beiseite")
    );
    i.ok(
        &t,
        &m,
        "notice.dismiss",
        json!({ "year": 2025, "code": "pflicht_frist", "back": true }),
    )
    .await;

    // A Rente in its second year fixes the steuerfreier Teil on the master record; a later Rente
    // without it is computed with the Rentenanpassungsbetrag and says so.
    let r = i
        .ok(
            &t,
            &m,
            "private.set_master_record",
            json!({ "kind": "rente", "bezug": p[0], "werte": { "art": "basis", "beginn": "2024-07-01" } }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "input.set",
        json!({ "year": 2025, "kind": "rente_jahr", "bezug": r["id"], "werte": { "jahresbetrag": "12000.00" } }),
    )
    .await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let stamm = e["stamm"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == r["id"])
        .unwrap();
    assert_eq!(n(&stamm["werte"]["steuerfreier_teil"]), "2040", "{stamm}");
    let r2 = i
        .ok(
            &t,
            &m,
            "private.set_master_record",
            json!({ "kind": "rente", "bezug": p[1], "werte": { "art": "basis", "beginn": "2020-01-01" } }),
        )
        .await;
    let w = i
        .ok(&t, &m, "input.set", json!({ "year": 2025, "kind": "rente_jahr", "bezug": r2["id"], "werte": { "jahresbetrag": "15000.00", "anpassungsbetrag": "1500.00" } }))
        .await;
    assert!(codes(&w).contains(&"steuerfreier_teil_ersatzweise".to_string()), "{w}");

    i.ende().await;
}

/// Acceptance of #66: over MCP a client gets a hint card for Homeoffice days whose effect is the
/// estimate with the proposal minus the estimate without it (`tax_return.effect`), and adopting it
/// through the card's own action moves the outcome by exactly that amount.
#[tokio::test(flavor = "multi_thread")]
async fn a_hint_card_carries_the_engines_effect_over_mcp() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("erika.karten@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt Karten").await;
    for (name, payload) in basis(&p) {
        i.ok(&t, &m, name, payload).await;
    }
    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let client = Client::new(&i.url, Some(k["token"].as_str().unwrap().to_string()), None);
    let registry = decuma_server::registry("").unwrap();
    let mcp = async |name: &str, payload: Value| {
        let r = decuma_mcp::handle(
            &registry,
            &client,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": { "name": name.replace('.', "_"), "arguments": { "payload": payload, "rationale": "Test" } } }),
        )
        .await
        .unwrap();
        assert_ne!(r["result"]["isError"], true, "{name}: {r}");
        r["result"]["structuredContent"]["result"].clone()
    };
    let d = |v: &Value| v.as_str().unwrap().parse::<rust_decimal::Decimal>().unwrap();
    let proposal = json!({ "kind": "arbeit", "bezug": p[0], "werte": { "tage_zu_hause": 50 } });
    mcp(
        "notice.record",
        json!({ "year": 2025, "title": "Homeoffice-Tage", "norm": "§ 4 Abs. 5 Satz 1 Nr. 6c EStG", "proposal": proposal }),
    )
    .await;
    let cards = mcp("tax_return.cards", json!({ "year": 2025 })).await;
    let card = cards["cards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["body"]["kind"] == "hint" && c["body"]["title"] == "Homeoffice-Tage")
        .unwrap_or_else(|| panic!("{cards}"))
        .clone();
    assert_eq!(card["query"], "tax_return.get");
    let forms: Vec<&Value> = cards["cards"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["body"]["kind"] == "section_form")
        .collect();
    assert!(!forms.is_empty(), "{cards}");
    assert!(
        forms
            .iter()
            .all(|c| c["body"]["title"].as_str().is_some_and(|t| !t.is_empty()))
    );
    let w = mcp(
        "tax_return.effect",
        json!({ "year": 2025, "proposal": card["body"]["proposal"] }),
    )
    .await;
    let effect = d(&card["body"]["effect"]);
    assert!(!effect.is_zero(), "{card}");
    assert_eq!(effect, d(&w["mit"]) - d(&w["without"]), "{w}");
    assert_eq!(d(&w["wirkung"]), effect);

    let vorher = mcp("tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(d(&vorher["einfach"]["amount"]), d(&w["without"]));
    let adopt = card["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["intent"] == "adopt")
        .unwrap();
    mcp(adopt["command"].as_str().unwrap(), adopt["payload"].clone()).await;
    let nachher = mcp("tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(
        d(&nachher["einfach"]["amount"]) - d(&vorher["einfach"]["amount"]),
        effect
    );
    i.ende().await;
}

/// Every action a card can offer is an existing Command and every source a card names an existing
/// query of the build (all flags on); the fake cards for clients' tests use only those.
#[test]
fn every_card_action_is_an_existing_command() {
    use decuma_commands::Kind;
    let flags: Vec<_> = decuma_server::declared_flags().iter().map(|f| f.name).collect();
    let registry = decuma_server::registry(&flags.join(",")).unwrap();
    let kind = |n: &str| registry.get(n).map(|e| e.kind);
    for c in decuma_privat::cards::COMMANDS {
        assert_eq!(kind(c), Some(Kind::Command), "{c}");
    }
    for q in decuma_privat::cards::QUERIES {
        assert_eq!(kind(q), Some(Kind::Query), "{q}");
    }
    let fake = serde_json::to_value(decuma_privat::cards::fake()).unwrap();
    let kinds: std::collections::BTreeSet<_> = fake["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            assert!(
                decuma_privat::cards::QUERIES.contains(&c["query"].as_str().unwrap()),
                "{c}"
            );
            for a in c["actions"].as_array().unwrap() {
                assert!(
                    decuma_privat::cards::COMMANDS.contains(&a["command"].as_str().unwrap()),
                    "{a}"
                );
            }
            c["body"]["kind"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(kinds.len(), 7, "one fake card of each kind: {kinds:?}");
}

/// A topic Decuma does not compute (issue #52): it names Anlage and Zeilen and takes the person's
/// own entry on those lines only; the entry goes into the Erklärung marked as hers, the Freigabe is
/// not refused for it, and the estimate says what it leaves out.
#[tokio::test(flavor = "multi_thread")]
async fn a_topic_not_computed_takes_the_persons_own_entry() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("max.mustermann@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt").await;
    for (name, payload) in basis(&p) {
        i.ok(&t, &m, name, payload).await;
    }
    i.ok(
        &t,
        &m,
        "tax_return.configure",
        // Person A set to p[0]: by the rule of the form Erika comes first, and both Personen are
        // created at once, so p[0] is either of them.
        json!({ "year": 2025, "ausserhalb": ["kapitalertraege"], "person_a": p[0] }),
    )
    .await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(
        e["schaetzung"],
        "Schätzung ohne Anlage KAP, nach der Formel des Gesetzes"
    );
    let kap = &e["result"]["not_computed"][0];
    assert_eq!(
        (kap["form"].as_str(), kap["lines"].as_str()),
        (Some("Anlage KAP"), Some("17 bis 26a, 41")),
        "{kap}"
    );
    assert!(
        kap["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Das rechnet Decuma noch nicht. Trag es in Anlage KAP, Zeilen 18 bis 26a, ein")
    );
    let eigen = |line: u32, amount: &str| json!({ "year": 2025, "kind": "own_entry", "bezug": p[0], "werte": { "form": "kap", "line": line, "amount": amount } });
    let (s, r) = i.cmd(&t, &m, "input.set", eigen(7, "100")).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ok(&t, &m, "input.set", eigen(19, "1500.00")).await;
    i.ok(&t, &m, "input.set", eigen(19, "500.00")).await;
    let l = i.q(&t, &m, "est.get_filing", json!({ "meldung": "est-2025" })).await;
    let w = l["werte"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == "kap.a.z19")
        .unwrap();
    assert_eq!(
        (n(&w["wert"]), &w["own_entry"]),
        ("2000".to_string(), &json!(true)),
        "{w}"
    );
    assert_eq!(l["stand"]["own_entries"], json!(["kap.a.z19"]));
    assert_eq!(l["schaetzung"]["excludes"], json!(["Anlage KAP"]), "{l}");
    assert!(
        l["schaetzung"]["notice"]
            .as_str()
            .unwrap()
            .starts_with("Schätzung ohne Anlage KAP, nach der Formel des Gesetzes;")
    );
    assert_ne!(l["release_missing"]["code"], "ausserhalb_des_umfangs");
    i.ende().await;
}

/// Person A comes first in tax_return.get by the rule of the form, not by the order of entry
/// (#70; kb einkommensteuer/zusammenveranlagung.md, Anleitung 2025 zum Hauptvordruck, Person A):
/// the husband, entered second, leads on every read.
#[tokio::test(flavor = "multi_thread")]
async fn person_a_leads_though_created_second() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("erika.mustermann@example.com").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "display_name": "Haushalt", "mandantenart": "natuerliche_person",
                    "persons": [{ "first_name": "Erika", "last_name": "Mustermann" }] }),
            None,
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let erika = i.q(&t, &m, "mandant.get", json!({})).await["persons"][0]["id"].clone();
    let max = i
        .ok(
            &t,
            &m,
            "person.create",
            json!({ "first_name": "Max", "last_name": "Mustermann" }),
        )
        .await["id"]
        .clone();
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    for (p, g) in [(&erika, "weiblich"), (&max, "männlich")] {
        i.ok(
            &t,
            &m,
            "private.set_master_record",
            json!({ "kind": "person", "bezug": p, "werte": { "geschlecht": g } }),
        )
        .await;
    }
    for _ in 0..2 {
        let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
        let ids: Vec<&Value> = e["persons"].as_array().unwrap().iter().map(|p| &p["id"]).collect();
        assert_eq!(ids, [&max, &erika], "{}", e["persons"]);
    }
    i.ende().await;
}

/// Without a Geschlechtseintrag the rule of the form cannot name Person A and the names never do:
/// tax_return.get keeps the order of entry on every read and asks who is Person A, answered by
/// tax_return.configure person_a (#70; kb einkommensteuer/zusammenveranlagung.md).
#[tokio::test(flavor = "multi_thread")]
async fn without_a_geschlechtseintrag_person_a_is_asked() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("max.mustermann@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt").await;
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    let gefragt = |e: &Value| {
        e["offene_punkte"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["code"] == "person_a_open")
    };
    for _ in 0..2 {
        let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
        let namen: Vec<&str> = e["persons"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap())
            .collect();
        assert_eq!(namen, ["Max Mustermann", "Erika Mustermann"]);
        assert!(gefragt(&e), "{}", e["offene_punkte"]);
    }
    i.ok(
        &t,
        &m,
        "tax_return.configure",
        json!({ "year": 2025, "person_a": p[1] }),
    )
    .await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(e["persons"][0]["id"], p[1].as_str());
    assert!(!gefragt(&e));
    i.ende().await;
}

/// Employment stated in the situation opens the work sections before any Lohnsteuerbescheinigung
/// (#71); the Lohnsteuerbescheinigung is listed as missing for that Person (kb
/// einkommensteuer/interview-merkmale-und-fragen.md, Merkmal 2: Arbeitnehmer, Unterlagen).
#[tokio::test(flavor = "multi_thread")]
async fn employment_stated_opens_the_work_sections_without_a_lohnsteuerbescheinigung() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("max.mustermann@example.com").await;
    let (m, _) = i.haushalt(&t, "Haushalt").await;
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    let lage = json!({ "persons": [{ "income": [{ "kind": "employee" }] }, { "income": [] }] });
    i.ok(
        &t,
        &m,
        "input.set",
        json!({ "year": 2025, "kind": "situation", "werte": lage }),
    )
    .await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert!(
        e["abschnitte"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["abschnitt"] == "wege"),
        "{}",
        e["abschnitte"]
    );
    let fehlt: Vec<&Value> = e["offene_punkte"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["code"] == "beleg_fehlt")
        .map(|p| &p["person"])
        .collect();
    assert_eq!(fehlt, [&e["persons"][0]["id"]], "{}", e["offene_punkte"]);
    i.ende().await;
}

/// The situation decides what is asked (#65): stored with input.set, planned by
/// tax_return.questions, and the sections it rules out leave the interview (they can still be
/// opened); a situation passed in plans without the stored one.
#[tokio::test(flavor = "multi_thread")]
async fn the_situation_decides_questions_and_hides_sections() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("max.mustermann@example.com").await;
    let (m, _) = i.haushalt(&t, "Haushalt").await;
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    let bau = json!({ "household": { "status": "married" }, "children": [], "capital": [],
        "persons": [{ "income": [{ "kind": "employee", "workplace": "none", "job_group": "construction_site" }] }] });
    i.ok(
        &t,
        &m,
        "input.set",
        json!({ "year": 2025, "kind": "situation", "werte": bau }),
    )
    .await;
    let codes = |v: &Value| {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| x["code"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let p = i.q(&t, &m, "tax_return.questions", json!({ "year": 2025 })).await;
    assert_eq!(&codes(&p["werbungskosten"])[..2], ["travel_km", "per_diem"], "{p}");
    assert_eq!(
        p["sections_not_applicable"][0],
        json!({ "section": "kinder", "title": "Kinder" }),
        "{p}"
    );
    assert_eq!(
        p["werbungskosten"][1]["source"],
        "einkommensteuer/werbungskosten-nach-berufsgruppe.md"
    );
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(
        e["hidden_sections"],
        json!(["kinder", "kapital"]),
        "{}",
        e["hidden_sections"]
    );
    assert!(
        !e["abschnitte"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["abschnitt"] == "kinder")
    );
    // A second write replaces the one situation of the year.
    let buero = json!({ "persons": [{ "income": [{ "kind": "employee", "workplace": "first_place", "job_group": "office" }] }] });
    i.ok(
        &t,
        &m,
        "input.set",
        json!({ "year": 2025, "kind": "situation", "werte": buero.clone() }),
    )
    .await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(e["hidden_sections"], json!([]));
    assert_eq!(
        e["angaben"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["kind"] == "situation")
            .count(),
        1
    );
    let p = i
        .q(
            &t,
            &m,
            "tax_return.questions",
            json!({ "year": 2025, "situation": bau }),
        )
        .await;
    assert_eq!(p["next"]["code"], "second_household", "{}", p["next"]);
    i.ende().await;
}

/// The Angaben of the Anlage KAP (issue #53) go in and come back as stored; the lines the engine
/// computes from them are values of the Meldung, not own entries.
#[tokio::test(flavor = "multi_thread")]
async fn the_anlage_kap_angaben_round_trip_into_computed_lines() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("erika.zinsen@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt mit Zinsen").await;
    for (name, payload) in basis(&p) {
        i.ok(&t, &m, name, payload).await;
    }
    i.ok(
        &t,
        &m,
        "tax_return.configure",
        json!({ "year": 2025, "person_a": p[0] }),
    )
    .await;
    let set =
        |kind: &str, werte: serde_json::Value| json!({ "year": 2025, "kind": kind, "bezug": p[0], "werte": werte });
    // Synthetic: a bank without Freistellungsauftrag (25 % of 500 and 5.5 % of it), a dividend abroad.
    let bescheinigung = json!({ "issuer": "Musterbank", "kapitalertraege": "500", "kapitalertragsteuer": "125", "solidaritaetszuschlag": "6.87" });
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "input.set",
            set(
                "steuerbescheinigung",
                json!({ "kapitalertraege": "500", "aktiengewinne": "600" }),
            ),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ok(&t, &m, "input.set", set("steuerbescheinigung", bescheinigung))
        .await;
    let ausland = json!({ "kind": "dividend", "amount": "110", "rate": "1.1", "quellensteuer": "16.5", "ermaessigungsanspruch": "0" });
    i.ok(&t, &m, "input.set", set("foreign_capital_income", ausland)).await;
    i.ok(
        &t,
        &m,
        "input.set",
        set("kapitalvermoegen", json!({ "guenstigerpruefung": false })),
    )
    .await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let werte = |kind: &str| {
        e["angaben"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["kind"] == kind)
            .map(|a| a["werte"].clone())
            .unwrap()
    };
    assert_eq!(werte("steuerbescheinigung")["issuer"], "Musterbank");
    assert_eq!(n(&werte("steuerbescheinigung")["kapitalertragsteuer"]), "125");
    assert_eq!(n(&werte("foreign_capital_income")["rate"]), "1.1");
    assert_eq!(werte("foreign_capital_income")["kind"], "dividend");
    assert!(
        e["abschnitte"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["abschnitt"] == "kapital")
    );
    let l = i.q(&t, &m, "est.get_filing", json!({ "meldung": "est-2025" })).await;
    let zeile = |k: &str| {
        l["werte"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["schluessel"] == k)
            .cloned()
            .unwrap_or_else(|| panic!("{k}: {l}"))
    };
    // Line 5 lowers the tax: the Sparer-Pauschbetrag the bank did not grant. Line 19: 110 / 1.1.
    assert_eq!(zeile("kap.a.z5")["wert"], "Ja");
    assert_eq!(n(&zeile("kap.a.z7")["wert"]), "500");
    assert_eq!(n(&zeile("kap.a.z19")["wert"]), "100");
    assert_eq!(zeile("kap.a.z37")["own_entry"], json!(false));
    assert_eq!(l["stand"]["own_entries"], json!(null), "{l}");
    i.ende().await;
}

/// A Betrieb that keeps its books here says so (`has_bookings`, so the app hides the profit form)
/// and refuses a typed profit: its profit comes from its Gewinnermittlung.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_betrieb_with_bookings_takes_no_typed_profit() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.account("erika.buecher@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt mit Büchern").await;
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    let b = i
        .ok(
            &t,
            &m,
            "betrieb.create",
            json!({ "name": "Muster Handel", "person_id": p[0], "taetigkeitsart": "gewerbebetrieb" }),
        )
        .await;
    let bookings = |l: &Value| l["betriebe"][0]["has_bookings"].clone();
    assert_eq!(bookings(&i.q(&t, &m, "mandant.get", json!({})).await), json!(false));
    let beleg = i.beleg(&t, &m, "Papier Muster KG R-7", |_| {}).await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": beleg, "betrieb_id": b["id"], "belegdaten": {
            "belegart": "rechnung", "issuer": "Papier Muster KG", "belegdatum": "2026-03-01", "leistungsdatum": "2026-03-01",
            "rechnungsnummer": "R-7", "brutto": "119.00",
            "rows": [{ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19" }] } }),
    )
    .await;
    assert_eq!(bookings(&i.q(&t, &m, "mandant.get", json!({})).await), json!(true));
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "input.set",
            json!({ "year": 2025, "kind": "gewinn", "bezug": b["id"], "werte": { "gewinn": "1000.00" } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    i.ende().await;
}

/// Without the flag `eric` no route, Command or text offers a retrieval of data from the Finanzamt
/// (the Belegabruf of #54 is behind it); no text calls the software a Steuerberater or gives Beratung.
#[test]
fn no_retrieval_from_the_finanzamt_and_no_forbidden_words() {
    let registry = decuma_server::registry("").unwrap();
    for e in registry.iter() {
        let text = format!("{} {}", e.name, e.description).to_lowercase();
        assert!(
            !text.contains("abruf") && !text.contains("vorausgefüllt") && !text.contains("retriev"),
            "{}",
            e.name
        );
        if e.name.starts_with("est.")
            || e.name.starts_with("tax_return.")
            || e.name.starts_with("input.")
            || e.name.starts_with("notice.")
            || e.name.starts_with("private.")
        {
            assert!(
                !text.contains("beratung") && !text.contains("steuerberater") && !text.contains("empfehl"),
                "{}",
                e.name
            );
        }
    }
    // Every text of this ticket: the Commands and the engine, and the app's screens and strings.
    let wurzel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut dateien: Vec<std::path::PathBuf> = [
        "crates/decuma-privat/src",
        "crates/decuma-einkommensteuer/src",
        "app/src/lib/strings/est.ts",
        "app/src/lib/est.svelte.ts",
    ]
    .iter()
    .flat_map(|d| {
        let d = wurzel.join(d);
        if d.is_dir() {
            std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().path()).collect()
        } else {
            vec![d]
        }
    })
    .collect();
    for e in std::fs::read_dir(wurzel.join("app/src/screens"))
        .unwrap()
        .chain(std::fs::read_dir(wurzel.join("app/src/lib")).unwrap())
    {
        let pfad = e.unwrap().path();
        let name = pfad.file_name().unwrap().to_string_lossy().to_string();
        if name.starts_with("Privat") || name.starts_with("Est") {
            dateien.push(pfad);
        }
    }
    assert!(dateien.len() > 12, "{dateien:?}");
    for f in &dateien {
        let s = std::fs::read_to_string(f).unwrap();
        let klein = s.to_lowercase();
        for wort in [
            "beratung",
            "steuerberater",
            "empfehl",
            "recommend",
            "nicht verifiziert",
            "verifikationsstatus",
            "stb-frage",
            "vorläufig",
            "provisional",
        ] {
            assert!(!klein.contains(wort), "{} contains {wort}", f.display());
        }
        // No sentence that recommends a Veranlagungsart: a sentence naming one never says which
        // is better, worth it, or should be chosen.
        for satz in klein.split(['.', '!', '?', '\n']) {
            if ["veranlagung", "joint return", "single return", "separate assessment"]
                .iter()
                .any(|w| satz.contains(w))
            {
                for rat in [
                    "besser",
                    "lohnt",
                    "solltet",
                    "solltest",
                    "vorteilhaft",
                    "rät ",
                    "better",
                    "worth",
                    "should",
                    "advis",
                ] {
                    assert!(!satz.contains(rat), "{}: {satz:?} recommends ({rat})", f.display());
                }
            }
        }
    }
}

/// The route table: every route of the server is inbound (our own API, an upload, the Eingang
/// webhook, a health check, the dev helpers); none fetches from the Finanzamt. A new route fails
/// here until it is listed, which is the review.
#[test]
fn the_route_table_has_no_route_that_retrieves_from_the_finanzamt() {
    let wurzel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut routen = std::collections::BTreeSet::new();
    for d in [
        "crates/decuma-server/src",
        "crates/decuma-api/src",
        "crates/decuma-mcp/src",
    ] {
        for f in std::fs::read_dir(wurzel.join(d)).unwrap() {
            let pfad = f.unwrap().path();
            if pfad.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let s = std::fs::read_to_string(pfad).unwrap();
            for teil in s.split(".route(").skip(1) {
                let t = teil.trim_start();
                if let Some(rest) = t.strip_prefix('"') {
                    routen.insert(rest.split('"').next().unwrap().to_string());
                }
            }
        }
    }
    let erwartet: std::collections::BTreeSet<String> = [
        "/dev/bank",
        "/dev/bank_consent",
        "/dev/bank_consent/logo",
        "/dev/bank_consent/page",
        "/dev/bank_consent/prepare",
        // The fake Bescheid reader of `decuma dev` (#58): an upload is read, nothing is fetched.
        "/dev/bescheid_reading/{hash}",
        "/dev/clock",
        "/dev/einrichtungslink",
        "/dev/email",
        "/dev/entscheidung",
        "/dev/hinweisquelle/{hash}",
        "/dev/lesung",
        "/dev/lesung/{hash}",
        "/dev/post",
        "/dev/post/abweisen",
        "/dev/takt",
        "/health",
        // Remote MCP and its OAuth endpoints (ADR 0046): inbound only.
        "/mcp",
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
        "/.well-known/oauth-authorization-server",
        "/oauth/authorize",
        "/oauth/token",
        "/oauth/register",
        "/oauth/revoke",
        // The bank picker's logos: a copy of the address the consent port lists, nothing else.
        "/v1/bank_logo",
        "/v1/commands/{name}",
        "/v1/files",
        "/v1/files/{ref}",
        "/v1/inbox/{mandant}",
        "/v1/openapi.json",
        "/v1/queries/{name}",
    ]
    .iter()
    .map(|x| x.to_string())
    .collect();
    assert_eq!(
        routen, erwartet,
        "a route was added or removed: review it, then list it"
    );
    // The documented paths: our Commands and queries by name, plus the file routes.
    let doc = decuma_api::openapi(&decuma_server::registry("").unwrap());
    for pfad in doc["paths"].as_object().unwrap().keys() {
        let k = pfad.to_lowercase();
        assert!(
            ["abruf", "vorausgef", "retriev", "postfach"]
                .iter()
                .all(|w| !k.contains(w)),
            "{pfad}"
        );
    }
}

/// The seed: the extended Muster-Haushalt reproduces its worked example (Pflicht, Frist 31.07.2026,
/// Erstattung 512,00) and the Rentnerin hers (Nachzahlung 1.022,00); with the clock after the
/// Frist one line says so and nothing is blocked.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_seeded_households() {
    let (i, vars) = seeded("2026-08-03T09:00:00Z", false, Some("muster-haushalt")).await;
    let r: Value = i
        .http
        .post(format!("{}/v1/commands/session.sign_in", i.url))
        .json(&json!({ "payload": { "email": "max.mustermann@example.com", "password": "muster-passwort-2026" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let t = r["token"].as_str().unwrap().to_string();
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, "muster-passwort-2026")
        .await
        .unwrap();
    let h = i
        .q(&t, &vars["haushalt"], "tax_return.get", json!({ "year": 2025 }))
        .await;
    let z = &h["result"]["zusammen"];
    assert_eq!(
        (n(&z["einkommen"]), n(&z["erstattung"])),
        ("78894".into(), "512".into()),
        "{z}"
    );
    assert_eq!(
        (h["frist"]["kind"].as_str(), h["frist"]["date"].as_str()),
        (Some("pflicht"), Some("2026-07-31"))
    );
    // Max is Person A (the husband); the flat is Erika's alone, so its surplus goes to Person B
    // (kb beispiel-muster-haushalt-2025-erweitert.md, Anlage V Zeile 86).
    assert!(
        h["persons"][0]["name"].as_str().unwrap().starts_with("Max"),
        "{}",
        h["persons"]
    );
    assert_eq!(
        (
            n(&h["result"]["anlagen_v"][0]["zurechnung"][0]),
            n(&h["result"]["anlagen_v"][0]["zurechnung"][1])
        ),
        ("0".into(), "1700".into())
    );
    assert_eq!(h["frist"]["lage"], "abgelaufen");
    assert!(h["frist"]["text"].as_str().unwrap().contains("abgelaufen"));
    // The Fristen query carries the Frist of the Erklärung (the Startseite reads it there too).
    let fl = i.q(&t, &vars["haushalt"], "frist.list", json!({ "year": 2025 })).await;
    let est: Vec<&Value> = fl["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["meldungsart"] == "einkommensteuer")
        .collect();
    assert_eq!(est.len(), 1, "{fl}");
    assert_eq!(
        (
            est[0]["due_on"].as_str(),
            est[0]["lage"].as_str(),
            est[0]["payment_until"].is_null()
        ),
        (Some("2026-07-31"), Some("abgelaufen"), true)
    );
    assert!(est[0]["folge"].as_str().unwrap().contains("§ 152 AO"));
    // The expected Belege carry their kind of the Belegablage.
    let arten: Vec<&str> = h["belege"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["belegart"].as_str().unwrap())
        .collect();
    assert!(
        arten.contains(&"lohnsteuerbescheinigung") && arten.contains(&"mietunterlage"),
        "{arten:?}"
    );
    let v = &h["result"]["anlagen_v"][0]["zeilen"];
    assert_eq!(
        (n(&v["32"]), n(&v["83"]), n(&v["85"])),
        ("10920".into(), "9220".into(), "1700".into()),
        "{v}"
    );
    let l = i
        .q(
            &t,
            &vars["haushalt"],
            "est.get_filing",
            json!({ "meldung": "est-2025" }),
        )
        .await;
    let f = i
        .ok(&t, &vars["haushalt"], "est.release", json!({ "meldung": "est-2025", "hash": l["stand_hash"], "offene_punkte_gelesen": true, "fuer_beide": true }))
        .await;
    assert!(codes(&f).contains(&"frist_expired".to_string()), "{f}");
    let e = i
        .q(&t, &vars["rentnerin"], "tax_return.get", json!({ "year": 2025 }))
        .await;
    let r = &e["result"]["einzeln"][0];
    assert_eq!(
        (n(&r["zu_versteuerndes_einkommen"]), n(&r["erstattung"])),
        ("17473".into(), "-1022".into()),
        "{r}"
    );
    assert_eq!(e["frist"]["kind"], "pflicht");
    i.ende().await;
}

/// The reading ports (#130 blocks 5 and 6): a Lohnsteuerbescheinigung read by the OCR fake shows its
/// values by number as "gelesen" or "bitte prüfen" and writes nothing until "Übernehmen"
/// (input.set with herkunft beleg); a Hinweis the fake provider derives from a Beleg names
/// that Beleg, and "Übernehmen" moves the estimate by exactly its stated effect.
#[tokio::test(flavor = "multi_thread")]
async fn slow_readings_through_the_ports() {
    let i = start_mit("2026-03-02T09:00:00Z", true).await;
    let t = i.account("max.lesung@example.com").await;
    let (m, p) = i.haushalt(&t, "Haushalt").await;
    for (name, payload) in basis(&p) {
        i.ok(&t, &m, name, payload).await;
    }
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(e["hinweis_lesung"], true);
    let lstb = e["angaben"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "lohnsteuerbescheinigung" && a["bezug"] == p[0].as_str())
        .unwrap()
        .clone();
    let beleg = i
        .beleg(&t, &m, "Lohnsteuerbescheinigung Max", |h| {
            i.lesung.setzen(
                h,
                json!({ "lohnsteuerbescheinigung": {
                    "3": { "wert": "60500.00", "zustand": "gelesen" },
                    "4": { "wert": "10000.00", "zustand": "bitte_pruefen" } } }),
            )
        })
        .await;
    i.ok(&t, &m, "input.set", json!({ "year": 2025, "id": lstb["id"], "kind": lstb["kind"], "bezug": lstb["bezug"], "werte": lstb["werte"], "beleg_ids": [beleg] }))
        .await;
    let e2 = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(
        e2["einfach"]["amount"], e["einfach"]["amount"],
        "a reading writes nothing"
    );
    let gelesen = &e2["belege"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["angabe_id"] == lstb["id"])
        .unwrap()["read"];
    let w: Vec<(String, String, String, String, bool)> = gelesen
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            (
                g["feld"].as_str().unwrap().into(),
                g["number"].as_str().unwrap().into(),
                n(&g["wert"]),
                g["state"].as_str().unwrap().into(),
                g["uebernommen"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        w,
        [
            (
                "bruttoarbeitslohn".into(),
                "3".into(),
                "60500".into(),
                "gelesen".into(),
                false
            ),
            (
                "lohnsteuer".into(),
                "4".into(),
                "10000".into(),
                "bitte_pruefen".into(),
                true
            ),
        ]
    );
    let mut werte = lstb["werte"].clone();
    werte["bruttoarbeitslohn"] = json!("60500.00");
    i.ok(&t, &m, "input.set", json!({ "year": 2025, "id": lstb["id"], "kind": lstb["kind"], "bezug": lstb["bezug"], "werte": werte, "origin": "beleg", "beleg_ids": [beleg] }))
        .await;
    let e3 = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let a = e3["angaben"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == lstb["id"])
        .unwrap();
    assert_eq!(a["origin"], "beleg");

    // A Hinweis from reading a Spendenquittung.
    let quittung = i
        .beleg(&t, &m, "Zuwendungsbestaetigung Musterverein", |h| {
            i.quelle.setzen(
                h,
                vec![decuma_ports::HinweisVorschlag {
                    titel: "Spende an den Musterverein".into(),
                    norm: "§ 10b EStG".into(),
                    vorschlag: json!({ "kind": "aufwand", "werte": { "art": "spende", "betrag": "800.00" } }),
                }],
            )
        })
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "notice.create_from_beleg",
            json!({ "year": 2025, "beleg_id": quittung }),
        )
        .await;
    let h = &r["notices"][0];
    let e4 = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let gespeichert = e4["notices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == h["id"])
        .unwrap();
    assert_eq!(
        (gespeichert["quelle"].as_str(), gespeichert["beleg_id"].as_str()),
        (Some("port"), Some(quittung.as_str()))
    );
    // The read query computes the same effect as the Command (it runs read-only: no write).
    assert_eq!(n(&gespeichert["wirkung"]), n(&h["wirkung"]), "{gespeichert}");
    assert_ne!(n(&h["wirkung"]), "0");
    i.ok(&t, &m, "notice.adopt", json!({ "id": h["id"] })).await;
    let e5 = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let d = |x: &Value| {
        x["einfach"]["amount"]
            .as_str()
            .unwrap()
            .parse::<decuma_core::Betrag>()
            .unwrap()
    };
    assert_eq!(d(&e5) - d(&e4), h["wirkung"].as_str().unwrap().parse().unwrap(), "{h}");
    i.ende().await;
}

/// The Einkommensteuererklärung on the way eric (D-424): the Freizeichnungsdokument before the
/// Freigabe from the official library (preview), then the released Erklärung with the person's own
/// certificate; without a certificate nothing is sent, and what the data set cannot hold refuses the
/// way while by hand stays open. The data set itself: decuma-meldung elster_est (golden files).
#[tokio::test(flavor = "multi_thread")]
async fn est_on_the_way_eric() {
    let o = common::open("2026-03-02T09:00:00Z", None).await;
    let mut app = o.app;
    app.exec.registry = Arc::new(decuma_server::registry("eric").unwrap());
    let (app, fake) = app.mit_eric_fake();
    let i = I {
        url: common::serve(&app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app,
        _clock: o.clock,
        http: reqwest::Client::new(),
        lesung: Default::default(),
        quelle: Default::default(),
    };
    let t = i.account("max.mustermann@example.com").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "display_name": "Max", "mandantenart": "natuerliche_person",
                    "persons": [{ "first_name": "Max", "last_name": "Mustermann" }] }),
            None,
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let p = i.q(&t, &m, "mandant.get", json!({})).await["persons"][0]["id"].clone();
    i.ok(&t, &m, "master_data.set", json!({ "steuernummer": format!("9198{}", "011310010"), "street": "Musterweg 1", "postal_code": "12345", "city": "Musterstadt" })).await;
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    // Official test numbers (ERiC Entwicklerhandbuch 6.5.1 and 6.5.2), built so no such number stands here.
    let idnr = format!("0{}", "1234567888");
    // The IdNr of the Person (person.set_idnr) stands in where the ESt record has none.
    let konto = "12345678911"; // leakguard: allow (invented, check digit by the official procedure)
    i.ok(
        &t,
        &m,
        "person.set_idnr",
        json!({ "person_id": p, "idnr": konto, "valid_from": "2025-01-01" }),
    )
    .await;
    let mel = json!({ "meldung": "est-2025" });
    let l = i.q(&t, &m, "est.get_filing", mel.clone()).await;
    assert_eq!(l["stand"]["declarant"]["persons"][0]["id_number"], konto, "{l}");
    let person = json!({ "kind": "person", "bezug": p, "werte": { "identifikationsnummer": idnr,
        "geburtsdatum": "1985-03-01", "iban": format!("DE02{}", "120300000000202051") } });
    i.ok(&t, &m, "private.set_master_record", person.clone()).await;
    i.ok(
        &t,
        &m,
        "input.set",
        json!({ "year": 2025, "kind": "lohnsteuerbescheinigung", "bezug": p,
        "werte": { "bruttoarbeitslohn": "48000.00", "lohnsteuer": "7000.00", "steuerklasse": "I" } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "input.set",
        json!({ "year": 2025, "kind": "arbeit", "bezug": p,
        "werte": { "entfernung_km": 12, "arbeitstage": 180, "workplace": "12345 Musterstadt, Werkstraße 1" } }),
    )
    .await;
    let l = i.q(&t, &m, "est.get_filing", mel.clone()).await;
    // Who declares is part of the Meldungsstand: shown and hashed.
    assert_eq!(l["stand"]["declarant"]["persons"][0]["id_number"], idnr.as_str(), "{l}");
    // No religion entered and no Kirchensteuer anywhere: the writer sends 11.
    assert_eq!(l["stand"]["declarant"]["persons"][0]["religion"], Value::Null);

    let d = i.q(&t, &m, "est.release_document", mel.clone()).await;
    assert_eq!(
        (d["hash"].as_str(), d["pdf"].is_string()),
        (l["stand_hash"].as_str(), true),
        "{d}"
    );
    assert!(
        fake.seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| matches!(s, decuma_ports::eric::Seen::Preview(x) if x.datenart == "ESt_2025"))
    );

    let frei = json!({ "meldung": "est-2025", "hash": l["stand_hash"], "offene_punkte_gelesen": true });
    i.ok(&t, &m, "est.release", frei).await;
    let eric = json!({ "meldung": "est-2025", "weg": "eric" });
    let (s, e) = i.cmd(&t, &m, "est.transmit", eric.clone()).await;
    assert_eq!(s, 409, "without a certificate: {e}");
    use base64::Engine;
    let mut p12 = vec![0x30, 0x82, 0x01, 0x00];
    p12.extend(b"geheimes-zertifikat".iter().cycle().take(256));
    i.ok(
        &t,
        &m,
        "elster.certificate_set",
        json!({ "content": base64::engine::general_purpose::STANDARD.encode(p12),
        "pin": "pin-48151623", "password": PASSWORT, "notice_acknowledged": true }),
    )
    .await;
    let u = i.ok(&t, &m, "est.transmit", eric.clone()).await;
    assert_eq!(u["state"], "test_accepted", "{u}");
    let gesendet: Vec<_> = fake
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|s| match s {
            decuma_ports::eric::Seen::Send(_, x) => Some(x.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(gesendet.len(), 1);
    assert_eq!(gesendet[0].datenart, "ESt_2025");
    assert!(
        gesendet[0].xml.contains("<E0200201>48000</E0200201>")
            && gesendet[0].xml.contains(&format!("<StNr>9198{}</StNr>", "011310010"))
            && gesendet[0].xml.contains("<E0100402>11</E0100402>")
    );

    // A Spende without its recipient: the way names the missing detail, by hand stays open; with
    // the recipient it goes to its line.
    let spende = |werte: Value| json!({ "year": 2025, "kind": "aufwand", "werte": werte });
    let id = i
        .ok(
            &t,
            &m,
            "input.set",
            spende(json!({ "art": "spende", "betrag": "100.40" })),
        )
        .await["id"]
        .clone();
    let freigeben = async || {
        let l = i.q(&t, &m, "est.get_filing", mel.clone()).await;
        i.ok(
            &t,
            &m,
            "est.release",
            json!({ "meldung": "est-2025", "hash": l["stand_hash"], "offene_punkte_gelesen": true }),
        )
        .await;
    };
    // The screen names the missing detail and where it is entered, in the language of the request.
    let w = i.q(&t, &m, "est.get_filing", mel.clone()).await["wege"].clone();
    assert!(
        w[1]["refusal"]
            .as_str()
            .is_some_and(|r| r.contains("Spende bekommen") && r.contains("> Spenden und Kirchensteuer")),
        "{w}"
    );
    freigeben().await;
    let (s, e) = i.cmd(&t, &m, "est.transmit", eric.clone()).await;
    assert_eq!(s, 409, "{e}");
    assert!(e.to_string().contains("Spende"), "{e}");
    let mut mit = spende(json!({ "art": "spende", "betrag": "100.40", "recipient": "germany" }));
    mit["id"] = id;
    i.ok(&t, &m, "input.set", mit).await;
    freigeben().await;
    assert_eq!(i.ok(&t, &m, "est.transmit", eric).await["state"], "test_accepted");
    let x = fake
        .seen
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|s| match s {
            decuma_ports::eric::Seen::Send(_, x) => Some(x.xml.clone()),
            _ => None,
        })
        .unwrap();
    // Cents of a cost round up (Anleitung ESt 1 A 2025).
    assert!(x.contains("<E0108105>101</E0108105>"), "{x}");
    i.ok(&t, &m, "est.transmit", mel).await;
    i.ende().await;
}

/// The Belegabruf (#54) on the ERiC fake: the fetch goes out as a test request for the Person's IdNr
/// and year; the list places each value by Anlage and Zeile beside the entered one; nothing counts
/// until "Übernehmen" (§ 150 Abs. 7 Satz 2 AO), after it the Ergebnis uses the values. The Beleg is
/// in the documented shape of VaSt_LStB 202501 with values of the official test case 1.
#[tokio::test(flavor = "multi_thread")]
async fn est_belegabruf_counts_only_once_adopted() {
    let o = common::open("2026-03-02T09:00:00Z", None).await;
    let mut app = o.app;
    app.exec.registry = Arc::new(decuma_server::registry("eric").unwrap());
    let (app, fake) = app.mit_eric_fake();
    let i = I {
        url: common::serve(&app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app,
        _clock: o.clock,
        http: reqwest::Client::new(),
        lesung: Default::default(),
        quelle: Default::default(),
    };
    let t = i.account("erika.muster@example.com").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "display_name": "Erika", "mandantenart": "natuerliche_person",
                    "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
            None,
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let p = i.q(&t, &m, "mandant.get", json!({})).await["persons"][0]["id"].clone();
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    let idnr = format!("0{}", "1234567888");
    i.ok(
        &t,
        &m,
        "private.set_master_record",
        json!({ "kind": "person", "bezug": p, "werte": { "identifikationsnummer": idnr } }),
    )
    .await;
    // Entered by hand: a gross wage that differs from the Beleg.
    i.ok(
        &t,
        &m,
        "input.set",
        json!({ "year": 2025, "kind": "lohnsteuerbescheinigung", "bezug": p,
        "werte": { "bruttoarbeitslohn": "6000.00" } }),
    )
    .await;
    use base64::Engine;
    let mut p12 = vec![0x30, 0x82, 0x01, 0x00];
    p12.extend(b"geheimes-zertifikat".iter().cycle().take(256));
    i.ok(
        &t,
        &m,
        "elster.certificate_set",
        json!({ "content": base64::engine::general_purpose::STANDARD.encode(p12),
        "pin": "pin-48151623", "password": PASSWORT, "notice_acknowledged": true }),
    )
    .await;
    let beleg = format!(
        r#"<VaSt_LStB xmlns="http://finkonsens.de/elster/elstervast/vastlstb/v202501" version="202501"><ArbGName>Muster GmbH</ArbGName><Allgemein><IdNr>{idnr}</IdNr></Allgemein><Dauer><Jahr>2025</Jahr><Anfang>0101</Anfang><Ende>3112</Ende></Dauer><Besteuerungsmerkmal><ELStAM><GueltigAb>0101</GueltigAb><Steuerklasse><Klasse>1</Klasse></Steuerklasse><Kirchensteuerabzug><Konfession>rk</Konfession></Kirchensteuerabzug></ELStAM></Besteuerungsmerkmal><Besteuerungsgrund><BruttoArbLohn>6007.98</BruttoArbLohn><LSteuer>836.26</LSteuer><Soli>45.77</Soli><ArbnKiSteuer>66.71</ArbnKiSteuer><ArbgAnteilRenVers>588.78</ArbgAnteilRenVers><ArbnAnteilRenVers>588.78</ArbnAnteilRenVers><ArbnAnteilKrankVers>492.65</ArbnAnteilKrankVers><ArbnAnteilPflegVers>73.59</ArbnAnteilPflegVers><ArbnAnteilArblVers>90.12</ArbnAnteilArblVers></Besteuerungsgrund></VaSt_LStB>"#
    );
    fake.fetches.lock().unwrap().push(decuma_ports::eric::Answer {
        documents: vec![beleg],
        ..decuma_ports::eric::Answer::of(decuma_ports::eric::Outcome::Accepted)
    });
    let vorher = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let l = i
        .ok(&t, &m, "prefill.fetch", json!({ "year": 2025, "person": p }))
        .await;
    assert!(
        fake.seen.lock().unwrap().iter().any(|s| matches!(s,
            decuma_ports::eric::Seen::Fetch(decuma_ports::eric::Mode::Test, x, 2025) if *x == idnr)),
        "a test request for the Person's IdNr and year"
    );
    let d = &l["documents"][0];
    assert_eq!(
        (d["kind"].as_str(), d["issuer"].as_str()),
        (Some("VaSt_LStB"), Some("Muster GmbH")),
        "{l}"
    );
    let wert = |f: &str| {
        d["values"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["field"] == f)
            .cloned()
            .unwrap()
    };
    let brutto = wert("E0200204");
    assert_eq!(
        (
            brutto["form"].as_str(),
            brutto["line"].as_i64(),
            brutto["value"].as_str(),
            brutto["entered"].as_str()
        ),
        (Some("N"), Some(5), Some("6007.98"), Some("6000.00")),
        "{brutto}"
    );
    assert_eq!(
        (wert("E2001203")["form"].as_str(), wert("E2001203")["line"].as_i64()),
        (Some("Vorsorgeaufwand"), Some(11))
    );
    // Fetched, not adopted: the Erklärung is as before.
    let nachher = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    assert_eq!(vorher["result"], nachher["result"]);
    assert_eq!(vorher["angaben"], nachher["angaben"]);
    // input.set cannot claim the origin of a fetched value.
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "input.set",
            json!({ "year": 2025, "kind": "lohnsteuerbescheinigung", "bezug": p,
        "werte": { "bruttoarbeitslohn": "1.00" }, "origin": "elster" }),
        )
        .await;
    assert_eq!(s, 422);

    i.ok(&t, &m, "prefill.adopt", json!({ "id": d["id"] })).await;
    let e = i.q(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
    let lstb: Vec<&Value> = e["angaben"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["kind"] == "lohnsteuerbescheinigung")
        .collect();
    assert_eq!(lstb.len(), 1, "into the entered Angabe, no second one");
    assert_eq!(lstb[0]["origin"], "elster");
    assert_eq!(
        (
            lstb[0]["werte"]["bruttoarbeitslohn"].as_str(),
            lstb[0]["werte"]["lohnsteuer"].as_str(),
            lstb[0]["werte"]["kv"].as_str(),
            lstb[0]["werte"]["steuerklasse"].as_str()
        ),
        (Some("6007.98"), Some("836.26"), Some("492.65"), Some("I"))
    );
    assert_ne!(e["result"], vorher["result"], "the Ergebnis uses the adopted values");
    let l = i.q(&t, &m, "prefill.list", json!({ "year": 2025 })).await;
    let b = l["documents"][0]["values"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["field"] == "E0200204")
        .cloned()
        .unwrap();
    assert_eq!(
        (b["adopted"].as_bool(), b["entered"].is_null()),
        (Some(true), true),
        "{b}"
    );
    i.ende().await;
}
