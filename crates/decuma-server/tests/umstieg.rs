//! Migration 1 (#126): switching from another program with the second synthetic set of books
//! (`tests/fixtures/umstieg`), one test per acceptance criterion of the import path, against a
//! local instance at a fixed clock. Needs DECUMA_DEV_POSTGRES_URL.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use base64::Engine;
use decuma_cli::Client;
use decuma_core::{SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};
use sqlx::Connection;

const PASSWORT: &str = "Muster-Passwort-4711";

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    http: reqwest::Client,
    geheimnisse: Mutex<std::collections::HashMap<String, String>>,
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/umstieg")
            .join(name),
    )
    .unwrap()
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn codes(r: &Value) -> Vec<String> {
    r["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| w["code"].as_str().unwrap().into())
        .collect()
}

fn susa() -> Value {
    let t = String::from_utf8(fixture("susa-2026-03-31.csv")).unwrap();
    t.lines()
        .skip(1)
        .map(|l| {
            let (k, s) = l.split_once(';').unwrap();
            json!({ "konto": k, "saldo": s })
        })
        .collect()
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
    let app = App::open(pool, clock, decuma_server::registry("").unwrap(), ablage, true).unwrap();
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
        geheimnisse: Default::default(),
    }
}

impl I {
    async fn post(&self, path: &str, token: &str, mandant: Option<&str>, payload: Value) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}{path}", self.url))
            .bearer_auth(token)
            .json(&json!({ "payload": payload }));
        if let Some(m) = mandant {
            r = r.header("decuma-mandant", m);
        }
        let r = r.header("accept-language", "de").send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn cmd(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/commands/{name}"), t, Some(m), p).await
    }
    async fn ok(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.cmd(t, m, name, p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.post(&format!("/v1/queries/{name}"), t, Some(m), p).await;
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
        let g = decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        self.geheimnisse.lock().unwrap().insert(email.into(), g);
        t
    }
    /// A monthly GmbH under Soll (SKR04) with a Steuernummer and the Organkreis answered "nein".
    async fn gmbh(&self, email: &str) -> (String, String) {
        let t = self.account(email).await;
        let (_, r) = self
            .post(
                "/v1/commands/mandant.create",
                &t,
                None,
                json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            )
            .await;
        let m = r["mandant_id"].as_str().unwrap().to_string();
        self.ok(
            &t,
            &m,
            "master_data.set",
            json!({ "steuernummer": "Muster-Steuernummer" }),
        )
        .await;
        self.ok(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false }),
        )
        .await;
        self.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
        (t, m)
    }
    /// An Umstieg during the year with the fixture, its mappings and the old program's list.
    async fn umstieg(&self, t: &str, m: &str, datei: &[u8]) -> String {
        let u = self
            .ok(
                t,
                m,
                "migration.create",
                json!({ "kind": "laufendes_jahr", "start": "2026-04-01" }),
            )
            .await;
        let id = u["umstieg_id"].as_str().unwrap().to_string();
        self.ok(
            t,
            m,
            "migration.add_file",
            json!({ "umstieg_id": id, "name": "EXTF_Buchungsstapel_2026Q1.csv", "content": b64(datei) }),
        )
        .await;
        self.ok(
            t,
            m,
            "migration.set_balances",
            json!({ "umstieg_id": id, "kind": "stichtag", "salden": susa() }),
        )
        .await;
        id
    }
    async fn analyse(&self, t: &str, m: &str, id: &str) -> Value {
        self.q(t, m, "migration.analysis", json!({ "umstieg_id": id })).await
    }
    async fn saldo(&self, t: &str, m: &str) -> BTreeMap<String, String> {
        let s = self
            .q(
                t,
                m,
                "report.trial_balance",
                json!({ "von": "2026-01-01", "bis": "2026-12-31", "ohne_vergleich": true }),
            )
            .await;
        s["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["saldo"].as_str() != Some("0.00"))
            .map(|z| {
                (
                    z["konto"].as_str().unwrap().to_string(),
                    z["saldo"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.ablage_dir);
        self.db.drop().await.unwrap();
    }
}

/// The whole path over REST on the second seed: upload (a repeated file returns the first
/// result), analysis with its Rückfragen, the mapping answered, both rows of the built-in
/// difference accepted with a reason, the earlier Meldungen recorded, apply with the hash. Apply
/// by an API-Schlüssel is needs_human under a policy that allows everything (REST, CLI, MCP);
/// apply after one more file is conflict with the next step to look again. Afterwards the SuSa
/// equals the uploaded list except the accepted difference, the reason is in the Command-Log, a
/// Buchung before the cut warns zeitraum_bereits_gemeldet and March warns extern_weicht_ab.
/// Export: identical bytes for an unchanged period, and the round trip into an empty Mandant
/// yields the same balances. Take back: every balance zero, Stornos exist, a new import applies;
/// a period before the cut answered "nicht abgegeben" is never released from Decuma.
#[tokio::test(flavor = "multi_thread")]
async fn umstieg_im_laufenden_jahr() {
    let i = start("2026-04-10T09:00:00Z").await;
    let (t, m) = i.gmbh("umstieg@example.com").await;
    let datei = fixture("EXTF_Buchungsstapel_2026Q1.csv");
    let id = i.umstieg(&t, &m, &datei).await;
    let noch = i
        .ok(
            &t,
            &m,
            "migration.add_file",
            json!({ "umstieg_id": id, "name": "nochmal.csv", "content": b64(&datei) }),
        )
        .await;
    assert_eq!(noch["schon_da"], true);

    // A broken file is refused with file, line and field; nothing of it is kept.
    let kaputt = String::from_utf8_lossy(&datei).replacen("\"S\";", ";", 1);
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "migration.add_file",
            json!({ "umstieg_id": id, "name": "kaputt.csv", "content": b64(kaputt.as_bytes()) }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(
        r["detail"].as_str().unwrap().contains("kaputt.csv, Zeile 3, Feld 2"),
        "{r}"
    );

    let a = i.analyse(&t, &m, &id).await;
    let fragen: Vec<(String, String)> = a["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| {
            (
                q["kind"].as_str().unwrap().into(),
                q["schluessel"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        fragen,
        // The key 9 and the automatic account 4400 resolve through the table of 2026; asked are the
        // account outside the Kontenrahmen and line 12, key 9 on two Sachkonten.
        [("konto".into(), "6390".into()), ("zeile".into(), "12".into())],
        "{a}"
    );
    assert_eq!(a["zur_bestaetigung"], json!([]));
    // Line 12 has key 9 on two Sachkonten (6815 and 1800): which bears the net amount is asked,
    // never chosen.
    let a = i.analyse(&t, &m, &id).await;
    let z = &a["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["kind"] == "zeile")
        .unwrap()
        .clone();
    assert_eq!(z["zeile"], 12, "{a}");
    i.ok(
        &t,
        &m,
        "migration.answer_row",
        json!({ "umstieg_id": id, "file": z["file"], "zeile": 12, "nettokonto": "6815" }),
    )
    .await;
    assert_eq!(a["ready"], false);
    i.ok(
        &t,
        &m,
        "migration.set_konto",
        json!({ "umstieg_id": id, "konto": "6390", "kind": "aufwand", "name": "Sonstige Kosten (bisher)" }),
    )
    .await;
    let a = i.analyse(&t, &m, &id).await;
    assert_eq!(a["questions"], json!([]), "{a}");
    let offen: Vec<&str> = a["salden"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["state"] == "offen")
        .map(|s| s["konto"].as_str().unwrap())
        .collect();
    assert_eq!(offen, ["6300", "6390"], "{a}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "migration.apply",
            json!({ "umstieg_id": id, "analyse_hash": a["analyse_hash"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    assert_eq!(r["next_step"], "Differenz klären oder mit Begründung akzeptieren");
    assert!(r["detail"].as_str().unwrap().contains("6300, 6390"), "{r}");
    let grund = "Das bisherige Programm führte die sonstigen Kosten auf 6300";
    for k in ["6300", "6390"] {
        i.ok(
            &t,
            &m,
            "migration.accept_difference",
            json!({ "umstieg_id": id, "konto": k, "rationale": grund }),
        )
        .await;
    }
    let a = i.analyse(&t, &m, &id).await;
    let perioden: Vec<&str> = a["meldungen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["meldung"].as_str().unwrap())
        .collect();
    assert_eq!(perioden, ["ustva-2026-01", "ustva-2026-02", "ustva-2026-03"]);
    assert_eq!(
        (
            a["meldungen"][0]["umsatzsteuer"].as_str(),
            a["meldungen"][0]["vorsteuer"].as_str()
        ),
        (Some("1900.00"), Some("190.00"))
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "migration.apply",
            json!({ "umstieg_id": id, "analyse_hash": a["analyse_hash"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    i.ok(&t, &m, "migration.answer_filing", json!({ "umstieg_id": id, "meldung": "ustva-2026-01", "answer": "extern_abgegeben",
        "transmitted_on": "2026-02-10", "transferticket": "Muster-Ticket-1", "werte": { "81": "10000", "66": "190.00", "83": "1710.00" } })).await;
    i.ok(
        &t,
        &m,
        "migration.answer_filing",
        json!({ "umstieg_id": id, "meldung": "ustva-2026-02", "answer": "nicht_abgegeben" }),
    )
    .await;
    i.ok(&t, &m, "migration.answer_filing", json!({ "umstieg_id": id, "meldung": "ustva-2026-03", "answer": "extern_abgegeben",
        "transmitted_on": "2026-04-09", "transferticket": "Muster-Ticket-3", "werte": { "66": "90.00", "83": "-90.00" } })).await;
    // Contacts and Belege come along (#204). The contacts file of the old program: Muster AG
    // exists already and twice in the file, so it exists once afterwards; the numbers match the
    // Personenkonten 10000 and 70000, which take the partner's name.
    i.ok(
        &t,
        &m,
        "business_partner.create",
        json!({ "roles": ["kunde"], "name": "Muster AG", "customer_kind": "unternehmer" }),
    )
    .await;
    let kunden = "Name;Kundennummer;Kundenart\nMuster AG;10000;unternehmer\nMuster AG;10000;unternehmer\nBeispiel KG;10001;unternehmer\n";
    let k = i
        .ok(
            &t,
            &m,
            "migration.add_contacts",
            json!({ "umstieg_id": id, "name": "kunden.csv", "role": "kunde", "content": b64(kunden.as_bytes()) }),
        )
        .await;
    assert_eq!((k["new"].as_u64(), k["existing"].as_u64()), (Some(1), Some(2)), "{k}");
    let lieferanten = "Name;Lieferantennummer\nMuster OHG;70000\n";
    i.ok(&t, &m, "migration.add_contacts", json!({ "umstieg_id": id, "name": "lieferanten.csv", "role": "lieferant", "content": b64(lieferanten.as_bytes()) }))
        .await;
    // A Belegpaket is refused with a next step; its index format is not read.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "migration.add_beleg",
            json!({ "umstieg_id": id, "name": "belege.zip", "content": b64(b"PK\x03\x04 Muster") }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(r["next_step"].as_str().is_some(), "{r}");
    // Each file is matched by its Belegfeld 1 (the file name or given); ER2026-999 names no
    // Buchung of the file: it goes to the Eingang with a Rückfrage, never to another Buchung.
    let pdf = |n: &str| format!("%PDF-1.4\n% Muster {n}\n%%EOF\n").into_bytes();
    for (name, feld) in [
        ("AR2026-001.pdf", None),
        ("scan-17.pdf", Some("ER2026-001")),
        ("ER2026-999.pdf", None),
    ] {
        let mut p = json!({ "umstieg_id": id, "name": name, "content": b64(&pdf(name)) });
        if let Some(f) = feld {
            p["belegfeld1"] = json!(f);
        }
        i.ok(&t, &m, "migration.add_beleg", p).await;
    }
    // The same content under another name is kept once, and the answer says so.
    let d = i
        .ok(
            &t,
            &m,
            "migration.add_beleg",
            json!({ "umstieg_id": id, "name": "kopie.pdf", "content": b64(&pdf("AR2026-001.pdf")) }),
        )
        .await;
    assert!(d["warnings"].to_string().contains("migration_beleg_duplicate"), "{d}");
    let a = i.analyse(&t, &m, &id).await;
    assert_eq!(
        (
            a["belege_linked"].as_u64(),
            a["belege_to_inbox"].as_u64(),
            a["contacts_new"].as_u64()
        ),
        (Some(2), Some(1), Some(2)),
        "{a}"
    );
    assert!(
        !a["checklist"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["punkt"] == "kontakte_belege"),
        "{a}"
    );
    let a = i.analyse(&t, &m, &id).await;
    assert_eq!(a["ready"], true, "{a}");
    let hash = a["analyse_hash"].clone();

    // An API-Schlüssel never applies, under a policy that allows everything: REST, CLI, MCP.
    let regeln: Vec<Value> = [
        "ledger_write",
        "filing",
        "money",
        "external_communication",
        "bulk_correction",
    ]
    .map(|f| json!({ "actor_kind": "api_schluessel", "approval_class": f, "entscheidung": "allow" }))
    .to_vec();
    i.ok(&t, &m, "approval_policy.set", json!({ "rules": regeln })).await;
    let k = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let payload = json!({ "umstieg_id": id, "analyse_hash": hash });
    let (s, r) = i
        .post("/v1/commands/migration.apply", &key, None, payload.clone())
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let next = r["next_step"].as_str().unwrap().to_string();
    assert!(
        next.contains("Anwenden") || next.contains("#/konto/unternehmen/umstieg/anwenden"),
        "{r}"
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args(["migration.apply", "--payload", &payload.to_string(), "--output", "text"])
        .env("DECUMA_URL", &i.url)
        .env("DECUMA_API_KEY", &key)
        .env("LANG", "de_DE.UTF-8")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(text.contains(&format!("next: {next}")), "{text}");
    let registry = decuma_server::registry("").unwrap();
    let client = Client::new(&i.url, Some(key.clone()), None);
    let res = decuma_mcp::handle(
        &registry,
        &client,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "migration_apply", "arguments": { "payload": payload, "rationale": "Test" } } }),
    )
    .await
    .unwrap();
    assert_eq!(res["result"]["structuredContent"]["code"], "needs_human", "{res}");

    // One more file: the hash no longer matches.
    let extra = String::from_utf8_lossy(&datei)
        .lines()
        .take(3)
        .collect::<Vec<_>>()
        .join("\r\n")
        + "\r\n";
    let x = i
        .ok(
            &t,
            &m,
            "migration.add_file",
            json!({ "umstieg_id": id, "name": "extra.csv", "content": b64(extra.as_bytes()) }),
        )
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "migration.apply",
            json!({ "umstieg_id": id, "analyse_hash": hash }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str(), r["next_step"].as_str()),
        (409, Some("conflict"), Some("Analyse neu ansehen und erneut anwenden")),
        "{r}"
    );
    i.ok(
        &t,
        &m,
        "migration.remove_file",
        json!({ "umstieg_id": id, "hash": x["hash"] }),
    )
    .await;
    assert_eq!(i.analyse(&t, &m, &id).await["analyse_hash"], hash);

    let r = i
        .ok(
            &t,
            &m,
            "migration.apply",
            json!({ "umstieg_id": id, "analyse_hash": hash }),
        )
        .await;
    assert_eq!(r["buchungen"], 8, "{r}");
    assert_eq!(
        (
            r["belege_linked"].as_u64(),
            r["belege_to_inbox"].as_u64(),
            r["contacts_created"].as_u64()
        ),
        (Some(2), Some(1), Some(2)),
        "{r}"
    );
    {
        let mut db = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
        // Every Beleg hangs at the Buchungen of its Belegfeld 1 (invoice and payment), and only there.
        let felder: Vec<String> = sqlx::query_scalar(
            "select b.erfassung->'umstieg'->>'belegfeld1' from buchung_beleg bb join buchung b on b.id = bb.buchung_id
             join beleg g on g.id = bb.beleg_id join datei d on d.hash = g.seiten[1]
             where d.medientyp = 'application/pdf' order by 1",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(felder, ["AR2026-001", "AR2026-001", "ER2026-001", "ER2026-001"]);
        let kunden: Vec<(String, i64)> = sqlx::query_as(
            "select name, count(*) from geschaeftspartner where archiviert_am is null group by name order by name",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(
            kunden,
            [
                ("Beispiel KG".into(), 1),
                ("Muster AG".into(), 1),
                ("Muster OHG".into(), 1)
            ]
        );
        let namen: Vec<String> = sqlx::query_scalar(
            "select bezeichnung from konto_eigen where nummer in ('10000', '70000') order by nummer",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(namen, ["Muster AG", "Muster OHG"]);
        let frage: Vec<String> = sqlx::query_scalar(
            "select r.art from rueckfrage r join beleg g on g.vorgang_id = r.vorgang_id where r.zustand = 'offen'",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(frage, ["migration_beleg_without_buchung"]);
    }
    assert_eq!(
        codes(&r).iter().filter(|c| *c == "external_differs").count(),
        1,
        "one warning per difference: {r}"
    );
    let w = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "external_differs")
        .unwrap();
    assert!(
        w["text"].as_str().unwrap().contains("Voranmeldung März 2026")
            && !w["text"].as_str().unwrap().contains("ustva-")
            && w["text"].as_str().unwrap().contains("Kennzahl 66"),
        "{w}"
    );

    // The SuSa equals the old program's list except the accepted difference.
    let mut alt: BTreeMap<String, String> = susa()
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["konto"].as_str().unwrap().into(), s["saldo"].as_str().unwrap().into()))
        .collect();
    alt.remove("6300");
    alt.insert("6390".into(), "300.00".into());
    assert_eq!(i.saldo(&t, &m).await, alt);
    let mut db = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
    let log: i64 = sqlx::query_scalar(
        "select count(*) from command_log where command = 'migration.accept_difference' and payload->>'rationale' = $1",
    )
    .bind(grund)
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(log, 2);

    // Export: identical bytes again, and the round trip into an empty Mandant.
    i.ok(
        &t,
        &m,
        "betrieb.set_datev",
        json!({ "beraternummer": 1001, "mandantennummer": 1 }),
    )
    .await;
    let ex = json!({ "von": "2026-01-01", "bis": "2026-03-31", "eroeffnung": true });
    let e1 = i.ok(&t, &m, "datev.export", ex.clone()).await;
    let e2 = i.ok(&t, &m, "datev.export", ex.clone()).await;
    assert_eq!(e1["files"], e2["files"]);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(e1["files"][0]["content"].as_str().unwrap())
        .unwrap();
    let (t2, m2) = i.gmbh("ziel@example.com").await;
    let id2 = i
        .ok(
            &t2,
            &m2,
            "migration.create",
            json!({ "kind": "laufendes_jahr", "start": "2026-04-01" }),
        )
        .await["umstieg_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(
        &t2,
        &m2,
        "migration.add_file",
        json!({ "umstieg_id": id2, "name": "export.csv", "content": b64(&bytes) }),
    )
    .await;
    // A remembered answer that differs from the table stays in force and is listed for
    // confirmation (datev-tabelle-012); answered as the table, the listing is empty again.
    for (k, n) in [("UST_7", 1), ("UST_19", 0)] {
        i.ok(
            &t2,
            &m2,
            "migration.assign",
            json!({ "umstieg_id": id2, "bu": "101", "steuerschluessel": k }),
        )
        .await;
        let l = i.analyse(&t2, &m2, &id2).await["zur_bestaetigung"].clone();
        assert_eq!(l.as_array().unwrap().len(), n, "{l}");
        if n == 1 {
            assert_eq!(
                l[0],
                json!({ "schluessel": "101", "gemerkt": "UST_7", "table": "UST_19" })
            );
        }
    }
    let z2 = i.analyse(&t2, &m2, &id2).await["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["kind"] == "zeile")
        .unwrap()["zeile"]
        .clone();
    i.ok(
        &t2,
        &m2,
        "migration.answer_row",
        json!({ "umstieg_id": id2, "file": "export.csv", "zeile": z2, "nettokonto": "6815" }),
    )
    .await;
    i.ok(
        &t2,
        &m2,
        "migration.set_konto",
        json!({ "umstieg_id": id2, "konto": "6390", "kind": "aufwand", "name": "Sonstige Kosten (bisher)" }),
    )
    .await;
    let a2 = i.analyse(&t2, &m2, &id2).await;
    assert_eq!(a2["questions"], json!([]), "{a2}");
    let neu: BTreeMap<String, String> = {
        i.ok(
            &t2,
            &m2,
            "migration.set_balances",
            json!({ "umstieg_id": id2, "kind": "stichtag", "salden": [] }),
        )
        .await;
        i.analyse(&t2, &m2, &id2).await["salden"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["neu"].as_str() != Some("0.00"))
            .map(|s| (s["konto"].as_str().unwrap().into(), s["neu"].as_str().unwrap().into()))
            .collect()
    };
    let mut quelle = i.saldo(&t, &m).await;
    quelle.retain(|_, v| v != "0.00");
    assert_eq!(neu, quelle);

    // Tax audit: the Journal of the period unverdichtet; its lines add up to the SuSa per Konto.
    let pr = i
        .ok(
            &t,
            &m,
            "check.export",
            json!({ "von": "2026-01-01", "bis": "2026-12-31" }),
        )
        .await;
    let csv = |name: &str| -> Vec<Vec<String>> {
        let d = pr["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["file_name"] == name)
            .unwrap();
        let t = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(d["content"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        decuma_commands::export::csv_lesen(&t)
    };
    let zeilen = csv("buchungszeile.csv");
    let spalte = |n: &str| zeilen[0].iter().position(|c| c == n).unwrap();
    let (k, sd, b) = (spalte("konto"), spalte("seite"), spalte("betrag"));
    let mut je: BTreeMap<String, decuma_core::Betrag> = BTreeMap::new();
    for z in &zeilen[1..] {
        let v: decuma_core::Betrag = z[b].parse().unwrap();
        *je.entry(z[k].clone()).or_default() += if z[sd] == "soll" { v } else { -v };
    }
    let je: BTreeMap<String, String> = je
        .into_iter()
        .filter(|(_, v)| !v.is_zero())
        .map(|(k, v)| (k, format!("{v:.2}")))
        .collect();
    let mut s1 = i.saldo(&t, &m).await;
    s1.retain(|_, v| v != "0.00");
    assert_eq!(je, s1);
    assert!(
        csv("beschreibung.csv")
            .iter()
            .any(|r| r[0] == "buchungszeile.csv" && r[2] == "betrag")
    );
    let vd = i.ok(&t, &m, "verfahrensdokumentation.export", json!({})).await;
    let vd = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(vd["files"][0]["content"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(
        vd.contains("Nachweis: Test database_refuses_changes_to_the_records_of_the_journal_and_the_eingang")
            && vd.contains("Muster GmbH"),
        "{vd}"
    );

    // A Buchung before the cut lands in a period recorded as filed.
    let eb = json!({ "rationale": "Nachtrag", "empfaenger": "Muster GmbH", "zweck": "Test" });
    let r = i.ok(&t, &m, "buchung.post", json!({ "date": "2026-01-20", "text": "Nachtrag", "eigenbeleg": eb, "leistungsdatum": "2026-01-20",
        "rows": [{ "konto": "4400", "side": "credit", "amount": "100.00", "steuerschluessel": "UST_19" }, { "konto": "1800", "side": "debit", "amount": "119.00" }] })).await;
    assert!(codes(&r).contains(&"period_already_filed".to_string()), "{r}");
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": r["buchung_id"] }))
        .await;

    // Take back: every balance zero, the Stornos exist; a new import applies again.
    let z = i.ok(&t, &m, "migration.roll_back", json!({ "umstieg_id": id })).await;
    assert_eq!(z["stornos"], 8);
    // Nothing of the import stays live: its partners are gone, its Rückfrage is withdrawn; the
    // files stay stored as evidence (GoBD), linked only to reversed Buchungen.
    {
        let mut db = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
        let p: Vec<String> =
            sqlx::query_scalar("select name from geschaeftspartner where archiviert_am is null order by name")
                .fetch_all(&mut db)
                .await
                .unwrap();
        assert_eq!(p, ["Muster AG"]);
        let offen: i64 = sqlx::query_scalar(
            "select count(*) from rueckfrage where art = 'migration_beleg_without_buchung' and zustand = 'offen'",
        )
        .fetch_one(&mut db)
        .await
        .unwrap();
        assert_eq!(offen, 0);
        let lebend: i64 = sqlx::query_scalar(
            "select count(*) from buchung_beleg bb join buchung b on b.id = bb.buchung_id join beleg g on g.id = bb.beleg_id
             join datei d on d.hash = g.seiten[1] where d.medientyp = 'application/pdf' and b.storno_von is null
               and not exists (select 1 from buchung s where s.storno_von = b.id)",
        )
        .fetch_one(&mut db)
        .await
        .unwrap();
        assert_eq!(lebend, 0);
    }
    assert_eq!(i.saldo(&t, &m).await, BTreeMap::new());
    let id3 = i.umstieg(&t, &m, &datei).await;
    i.ok(
        &t,
        &m,
        "migration.answer_row",
        json!({ "umstieg_id": id3, "file": "EXTF_Buchungsstapel_2026Q1.csv", "zeile": 12, "nettokonto": "6815" }),
    )
    .await;
    for k in ["6300", "6390"] {
        i.ok(
            &t,
            &m,
            "migration.accept_difference",
            json!({ "umstieg_id": id3, "konto": k, "rationale": grund }),
        )
        .await;
    }
    i.ok(
        &t,
        &m,
        "migration.answer_filing",
        json!({ "umstieg_id": id3, "meldung": "ustva-2026-02", "answer": "nicht_abgegeben" }),
    )
    .await;
    let a3 = i.analyse(&t, &m, &id3).await;
    assert_eq!(a3["meldungen"][0]["answer"], "bereits_erfasst", "{a3}");
    i.ok(
        &t,
        &m,
        "migration.apply",
        json!({ "umstieg_id": id3, "analyse_hash": a3["analyse_hash"] }),
    )
    .await;

    // February, before the cut and not filed (domain review answer 2): never filed from Decuma.
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-02" })).await;
    let (st, r) = i
        .cmd(&t, &m, "filing.release", json!({ "meldung": "ustva-2026-02", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true }))
        .await;
    assert_eq!((st, r["code"].as_str()), (409, Some("conflict")), "{r}");
    assert_eq!(
        r["next_step"],
        "aus dem bisherigen System abgeben, dann als extern abgegeben erfassen"
    );
    i.ende().await;
}

/// The Generalumkehr after apply (datev-zeile-020, binding verdict): the four pairs of the case,
/// each an original and its reversal (field 118 with 1 and G, the former key 20, and a pair with 0
/// that is no reversal); the posted Buchungen give the case's Verkehrszahlen in the SuSa: the
/// reversal lowers the totals on the side of the original, an ordinary reverse entry raises them.
#[tokio::test(flavor = "multi_thread")]
async fn generalumkehr_senkt_die_verkehrszahlen() {
    let i = start("2026-04-10T09:00:00Z").await;
    let (t, m) = i.gmbh("gu@example.com").await;
    // Founded in 2026: the file needs no opening entries (datev-stapel-007 does not apply).
    let b = i.q(&t, &m, "mandant.get", json!({})).await["betriebe"][0]["id"].clone();
    i.ok(
        &t,
        &m,
        "betrieb.set_activity",
        json!({ "betrieb_id": b, "start": "2026-01-01", "end": null }),
    )
    .await;
    let kopf = "\"EXTF\";700;21;\"Buchungsstapel\";13;20261124120000000;;\"\";\"\";\"\";1001;1;20260101;4;20260301;20260331;\"Journal 03/2026\";\"\";1;0;0;\"EUR\";;\"\";;;\"\";;;\"\";\"\"";
    let zeilen: [&[(usize, &str)]; 9] = [
        // An output line with the three-digit key 101 (19 percent): it goes out as it came in.
        &[
            (1, "119,00"),
            (2, "\"S\""),
            (7, "10000"),
            (8, "4200"),
            (9, "\"101\""),
            (10, "2303"),
        ],
        &[(1, "119,00"), (2, "\"S\""), (7, "4930"), (8, "70000"), (10, "1503")],
        &[
            (1, "119,00"),
            (2, "\"H\""),
            (7, "4930"),
            (8, "70000"),
            (10, "1603"),
            (118, "\"1\""),
        ],
        &[(1, "50,00"), (2, "\"S\""), (7, "4210"), (8, "1200"), (10, "1703")],
        &[
            (1, "50,00"),
            (2, "\"H\""),
            (7, "4210"),
            (8, "1200"),
            (10, "1803"),
            (118, "\"G\""),
        ],
        &[(1, "30,00"), (2, "\"S\""), (7, "4920"), (8, "1200"), (10, "1903")],
        &[
            (1, "30,00"),
            (2, "\"H\""),
            (7, "4920"),
            (8, "1200"),
            (9, "\"20\""),
            (10, "2003"),
        ],
        &[
            (1, "70,00"),
            (2, "\"S\""),
            (7, "4940"),
            (8, "1200"),
            (10, "2103"),
            (118, "\"0\""),
        ],
        &[
            (1, "70,00"),
            (2, "\"H\""),
            (7, "4940"),
            (8, "1200"),
            (10, "2203"),
            (118, "\"0\""),
        ],
    ];
    let mut text = vec![
        kopf.to_string(),
        (1..=125).map(|n| format!("Feld {n}")).collect::<Vec<_>>().join(";"),
    ];
    for z in zeilen {
        let mut f = vec![String::new(); 125];
        for (n, v) in z {
            f[n - 1] = v.to_string();
        }
        text.push(f.join(";"));
    }
    let datei = (text.join("\r\n") + "\r\n").into_bytes();
    let id = i
        .ok(
            &t,
            &m,
            "migration.create",
            json!({ "kind": "laufendes_jahr", "start": "2026-04-01" }),
        )
        .await["umstieg_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(
        &t,
        &m,
        "migration.add_file",
        json!({ "umstieg_id": id, "name": "gu.csv", "content": b64(&datei) }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "migration.set_balances",
        json!({ "umstieg_id": id, "kind": "stichtag", "salden": [{ "konto": "10000", "saldo": "119.00" }, { "konto": "4200", "saldo": "-100.00" }, { "konto": "3806", "saldo": "-19.00" }] }),
    )
    .await;
    // The accounts of the case: unknown ones named, those with a tax meaning answered "no tax".
    for q in i.analyse(&t, &m, &id).await["questions"].as_array().unwrap() {
        let k = q["schluessel"].as_str().unwrap();
        match q["kind"].as_str().unwrap() {
            "konto" => {
                i.ok(
                    &t,
                    &m,
                    "migration.set_konto",
                    json!({ "umstieg_id": id, "konto": k, "kind": "ertrag", "name": format!("Konto {k}") }),
                )
                .await
            }
            "konto_steuer" => {
                i.ok(&t, &m, "migration.assign", json!({ "umstieg_id": id, "konto": k }))
                    .await
            }
            x => panic!("unexpected Rückfrage {x}"),
        };
    }
    for mo in ["01", "02", "03"] {
        i.ok(
            &t,
            &m,
            "migration.answer_filing",
            json!({ "umstieg_id": id, "meldung": format!("ustva-2026-{mo}"), "answer": "nicht_abgegeben" }),
        )
        .await;
    }
    let a = i.analyse(&t, &m, &id).await;
    assert_eq!(a["ready"], true, "{a}");
    i.ok(
        &t,
        &m,
        "migration.apply",
        json!({ "umstieg_id": id, "analyse_hash": a["analyse_hash"] }),
    )
    .await;
    let s = i
        .q(
            &t,
            &m,
            "report.trial_balance",
            json!({ "von": "2026-01-01", "bis": "2026-12-31", "ohne_vergleich": true }),
        )
        .await;
    let ist: BTreeMap<String, (String, String, String)> = s["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| {
            let v = |k: &str| format!("{:.2}", z[k].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap());
            (
                z["konto"].as_str().unwrap().to_string(),
                (v("soll"), v("haben"), v("saldo")),
            )
        })
        .collect();
    let soll = |s: &str, h: &str, x: &str| (s.to_string(), h.to_string(), x.to_string());
    let erwartet: BTreeMap<String, (String, String, String)> = [
        ("1200", soll("70.00", "70.00", "0.00")),
        ("4210", soll("0.00", "0.00", "0.00")),
        ("4920", soll("0.00", "0.00", "0.00")),
        ("4930", soll("0.00", "0.00", "0.00")),
        ("4940", soll("70.00", "70.00", "0.00")),
        ("70000", soll("0.00", "0.00", "0.00")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    // The SuSa leaves out a Konto whose totals are all zero: such a Konto reads as zeros.
    let null = soll("0.00", "0.00", "0.00");
    let ist: BTreeMap<_, _> = erwartet
        .keys()
        .map(|k| (k.clone(), ist.get(k).cloned().unwrap_or_else(|| null.clone())))
        .collect();
    assert_eq!(ist, erwartet);

    // (1) One report basis: the account sheet and the audit export give the same totals.
    let betrag = |v: &Value| v.as_str().unwrap().parse::<decuma_core::Betrag>().unwrap();
    for (k, (so, ha, _)) in &erwartet {
        let bl = i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": k })).await;
        let summe = |f: &str| {
            format!(
                "{:.2}",
                bl["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|z| betrag(&z[f]))
                    .sum::<decuma_core::Betrag>()
            )
        };
        assert_eq!(
            (summe("soll"), summe("haben")),
            (so.clone(), ha.clone()),
            "konto.ledger_sheet {k}"
        );
    }
    let pr = i
        .ok(
            &t,
            &m,
            "check.export",
            json!({ "von": "2026-01-01", "bis": "2026-12-31" }),
        )
        .await;
    let d = pr["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["file_name"] == "buchungszeile.csv")
        .unwrap();
    let csv = decuma_commands::export::csv_lesen(
        &String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(d["content"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap(),
    );
    let sp = |n: &str| csv[0].iter().position(|c| c == n).unwrap();
    let (kk, vs, vh, gu) = (
        sp("konto"),
        sp("verkehr_soll"),
        sp("verkehr_haben"),
        sp("generalumkehr"),
    );
    for (k, (so, ha, _)) in &erwartet {
        let summe = |c: usize| {
            format!(
                "{:.2}",
                csv[1..]
                    .iter()
                    .filter(|r| &r[kk] == k)
                    .map(|r| r[c].parse::<decuma_core::Betrag>().unwrap())
                    .sum::<decuma_core::Betrag>()
            )
        };
        assert_eq!((summe(vs), summe(vh)), (so.clone(), ha.clone()), "audit export {k}");
    }
    // (2) The mark on the line: the audit export and the Journal view (three marked Buchungen).
    assert_eq!(csv[1..].iter().filter(|r| r[gu] == "true").count(), 6);
    let j = i.q(&t, &m, "journal.list", json!({ "per_page": 500 })).await;
    let markiert: Vec<String> = j["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["rows"].as_array().unwrap().iter().all(|z| z["generalumkehr"] == true))
        .map(|b| b["date"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(markiert, ["2026-03-16", "2026-03-18", "2026-03-20"]);
    // (3) The mark is immutable with the Buchung ...
    let mut admin = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
    for sql in [
        "update buchung_generalumkehr set buchung_id = buchung_id",
        "delete from buchung_generalumkehr",
    ] {
        assert!(sqlx::query(sql).execute(&mut admin).await.is_err(), "{sql}");
    }
    // ... and the Storno of a marked Buchung reverses its effect: 4930 and 70000 stand as after the
    // original alone (Soll 119,00 on 4930, Haben 119,00 on 70000).
    let gu_id = j["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["date"] == "2026-03-16")
        .unwrap()["buchung_id"]
        .clone();
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": gu_id })).await;
    for (k, w) in [("4930", ("119.00", "0.00")), ("70000", ("0.00", "119.00"))] {
        let bl = i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": k })).await;
        let summe = |f: &str| {
            format!(
                "{:.2}",
                bl["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|z| betrag(&z[f]))
                    .sum::<decuma_core::Betrag>()
            )
        };
        assert_eq!(
            (summe("soll"), summe("haben")),
            (w.0.to_string(), w.1.to_string()),
            "after the Storno, {k}"
        );
    }

    // Export keys (requirements): an own Buchung at 19 percent output tax goes out with the shortest
    // key of the table ("3"), the imported line with the key it came in with ("101").
    let eb = json!({ "rationale": "Barverkauf", "empfaenger": "Muster Kunde", "zweck": "Test" });
    i.ok(&t, &m, "buchung.post", json!({ "date": "2026-04-15", "text": "Verkauf", "eigenbeleg": eb, "leistungsdatum": "2026-04-15",
        "rows": [{ "konto": "4200", "side": "credit", "amount": "100.00", "steuerschluessel": "UST_19" }, { "konto": "1200", "side": "debit", "amount": "119.00" }] })).await;
    i.ok(
        &t,
        &m,
        "betrieb.set_datev",
        json!({ "beraternummer": 1001, "mandantennummer": 1 }),
    )
    .await;
    let ex = i
        .ok(
            &t,
            &m,
            "datev.export",
            json!({ "von": "2026-03-01", "bis": "2026-04-30", "eroeffnung": false }),
        )
        .await;
    let csv = String::from_utf8_lossy(
        &base64::engine::general_purpose::STANDARD
            .decode(ex["files"][0]["content"].as_str().unwrap())
            .unwrap(),
    )
    .to_string();
    let bu_am = |tag: &str| -> Vec<String> {
        csv.lines()
            .skip(2)
            .map(|l| l.split(';').collect::<Vec<_>>())
            .filter(|f| f[9] == tag)
            .map(|f| f[8].to_string())
            .collect()
    };
    assert_eq!(bu_am("1504"), ["\"3\""], "{csv}");
    assert_eq!(bu_am("2303"), ["\"101\""], "{csv}");
    i.ende().await;
}

/// A DATEV-Format file: the header line of the kind and its lines with the fields named (the
/// rest empty), Windows-1252 is not needed for these ASCII samples.
fn extf(kopf: &str, n: usize, zeilen: &[&[(usize, &str)]]) -> Vec<u8> {
    let mut t = vec![
        kopf.to_string(),
        (1..=n).map(|i| format!("Feld {i}")).collect::<Vec<_>>().join(";"),
    ];
    for z in zeilen {
        let mut f = vec![String::new(); n];
        for (i, v) in *z {
            f[i - 1] = v.to_string();
        }
        t.push(f.join(";"));
    }
    (t.join("\r\n") + "\r\n").into_bytes()
}

/// #216: Offene Posten from imported invoices, the contacts of a DATEV Debitoren/Kreditoren file and
/// the documents of a Belegpaket. A paid imported invoice is not open; an unpaid one is, with the
/// due date of field 117; a partial payment of the same Belegfeld 1 leaves the rest; a key in
/// Belegfeld 2 asks for the due date. The package's document is linked by the GUID of the
/// Beleglink, one without a Buchung goes to the Eingang; another ZIP file is refused.
#[tokio::test(flavor = "multi_thread")]
async fn umstieg_offene_posten_kontakte_belegpaket() {
    let i = start("2026-04-10T09:00:00Z").await;
    let (t, m) = i.gmbh("op@example.com").await;
    let guid = "0F1E2D3C-4B5A-4978-8695-A4B3C2D1E0F9";
    let link = format!("\"BEDI \"\"{guid}\"\"\"");
    let stapel = extf(
        "\"EXTF\";700;21;\"Buchungsstapel\";13;20260405100000000;;\"\";\"\";\"\";1001;1;20260101;4;20260101;20260331;\"\";\"\";1;0;0;\"EUR\";;\"\";;;\"\";;;\"\";\"\"",
        125,
        &[
            &[
                (1, "1000,00"),
                (2, "\"S\""),
                (7, "1800"),
                (8, "9000"),
                (10, "0101"),
                (11, "\"EB-1\""),
            ],
            &[
                (1, "1000,00"),
                (2, "\"H\""),
                (7, "2900"),
                (8, "9000"),
                (10, "0101"),
                (11, "\"EB-2\""),
            ],
            &[
                (1, "1190,00"),
                (2, "\"S\""),
                (7, "10001"),
                (8, "4400"),
                (10, "0203"),
                (11, "\"AR-1\""),
            ],
            &[
                (1, "1190,00"),
                (2, "\"S\""),
                (7, "1800"),
                (8, "10001"),
                (10, "0903"),
                (11, "\"AR-1\""),
            ],
            &[
                (1, "595,00"),
                (2, "\"S\""),
                (7, "10002"),
                (8, "4400"),
                (10, "0403"),
                (11, "\"AR-2\""),
                (20, &link),
                (117, "15042026"),
            ],
            &[
                (1, "238,00"),
                (2, "\"S\""),
                (7, "10002"),
                (8, "4400"),
                (10, "0503"),
                (11, "\"AR-3\""),
                (12, "\"4415\""),
            ],
            &[
                (1, "100,00"),
                (2, "\"S\""),
                (7, "1800"),
                (8, "10002"),
                (10, "1603"),
                (11, "\"AR-2\""),
                (12, "\"160326\""),
            ],
        ],
    );
    let u = i
        .ok(
            &t,
            &m,
            "migration.create",
            json!({ "kind": "laufendes_jahr", "start": "2026-04-01" }),
        )
        .await;
    let id = u["umstieg_id"].as_str().unwrap().to_string();
    i.ok(
        &t,
        &m,
        "migration.add_file",
        json!({ "umstieg_id": id, "name": "EXTF_op.csv", "content": b64(&stapel) }),
    )
    .await;
    let salden = [
        ("1800", "2290.00"),
        ("2900", "-1000.00"),
        ("10002", "733.00"),
        ("3806", "-323.00"),
        ("4400", "-1700.00"),
    ]
    .map(|(k, s)| json!({ "konto": k, "saldo": s }));
    i.ok(
        &t,
        &m,
        "migration.set_balances",
        json!({ "umstieg_id": id, "kind": "stichtag", "salden": salden }),
    )
    .await;
    for monat in ["01", "02", "03"] {
        i.ok(
            &t,
            &m,
            "migration.answer_filing",
            json!({ "umstieg_id": id, "meldung": format!("ustva-2026-{monat}"), "answer": "nicht_abgegeben" }),
        )
        .await;
    }

    // Contacts from DATEV: Debitoren become Kunden, the Kreditor a Lieferant; its several payment
    // targets are a question, the partner is created without one.
    let stamm = extf(
        "\"EXTF\";700;16;\"Debitoren/Kreditoren\";5;20260405100000000;;\"\";\"\";\"\";1001;1;20260101;4;;;\"\";\"\";;;;\"\";;\"\";;;\"\";;;\"\";\"\"",
        254,
        &[
            // #224: bank account, Kundennummer and Skonto of the file (case datev-stamm-001).
            &[
                (1, "10001"),
                (2, "\"Muster Handel GmbH\""),
                (45, "\"DE89370400440532013000\""), // leakguard: allow (synthetic example IBAN)
                (47, "\"COBADEFFXXX\""),
                (49, "\"1\""),
                (99, "\"K-100\""),
                (110, "14"),
                (111, "2,00"),
            ],
            &[
                (1, "10002"),
                (2, "\"Beispiel Werkstatt KG\""),
                (45, "\"GB82WEST12345698765432\""), // leakguard: allow (synthetic example IBAN)
            ],
            &[
                (1, "70001"),
                (2, "\"Muster Papier GmbH\""),
                (112, "10"),
                (113, "3,00"),
                (116, "30"),
            ],
        ],
    );
    let k = i
        .ok(
            &t,
            &m,
            "migration.add_contacts",
            json!({ "umstieg_id": id, "name": "EXTF_Stamm.csv", "content": b64(&stamm), "customer_kind": "unternehmer" }),
        )
        .await;
    assert_eq!(
        (k["new"].as_u64(), k["questions"].as_array().map(Vec::len)),
        (Some(3), Some(1)),
        "{k}"
    );

    // Documents: a Belegpaket (one document.xml at the top), and a ZIP file without one.
    let zip = |index: bool| {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        let o = zip::write::SimpleFileOptions::default();
        let mut xml = String::from(
            "<?xml version=\"1.0\"?><archive xmlns=\"http://xml.datev.de/bedi/tps/document/v06.0\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" version=\"6.0\"><content>",
        );
        for (g, n) in [
            (guid.to_lowercase(), "beleg-a.pdf"),
            ("11111111-2222-4333-8444-555555555555".into(), "beleg-b.pdf"),
        ] {
            z.start_file(n, o).unwrap();
            z.write_all(format!("%PDF-1.4\n% Muster {n}\n%%EOF\n").as_bytes())
                .unwrap();
            xml += &format!("<document guid=\"{g}\"><extension xsi:type=\"File\" name=\"{n}\"/></document>");
        }
        if index {
            z.start_file("document.xml", o).unwrap();
            z.write_all((xml + "</content></archive>").as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    };
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "migration.add_beleg",
            json!({ "umstieg_id": id, "name": "download.zip", "content": b64(&zip(false)) }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let p = i
        .ok(
            &t,
            &m,
            "migration.add_beleg",
            json!({ "umstieg_id": id, "name": "belege.zip", "content": b64(&zip(true)) }),
        )
        .await;
    assert_eq!(p["belege"].as_array().map(Vec::len), Some(2), "{p}");

    let a = i.analyse(&t, &m, &id).await;
    let q: Vec<(&str, &str)> = a["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| (q["kind"].as_str().unwrap(), q["schluessel"].as_str().unwrap()))
        .collect();
    assert_eq!(q, [("due_date", "AR-3")], "{a}");
    assert_eq!(
        (
            a["open_items"].as_u64(),
            a["belege_linked"].as_u64(),
            a["belege_to_inbox"].as_u64()
        ),
        (Some(2), Some(1), Some(1)),
        "{a}"
    );
    i.ok(
        &t,
        &m,
        "migration.answer_row",
        json!({ "umstieg_id": id, "file": "EXTF_op.csv", "zeile": 8, "due_date": "2026-04-30" }),
    )
    .await;
    let a = i.analyse(&t, &m, &id).await;
    assert_eq!(a["ready"], true, "{a}");
    // The person applying sees the account the hash binds (#224).
    assert_eq!(
        a["contacts"][0]["bank_details"],
        json!([
            { "number": "10001", "name": "Muster Handel GmbH", "iban": "DE89370400440532013000", "bic": "COBADEFFXXX" }, // leakguard: allow
            { "number": "10002", "name": "Beispiel Werkstatt KG", "iban": "GB82WEST12345698765432", "bic": "" } // leakguard: allow
        ]),
        "{a}"
    );
    i.ok(
        &t,
        &m,
        "migration.apply",
        json!({ "umstieg_id": id, "analyse_hash": a["analyse_hash"] }),
    )
    .await;
    let gp = i.q(&t, &m, "business_partner.list", json!({})).await;
    let kunde = gp["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["number"] == "10001")
        .unwrap();
    assert_eq!(
        (
            &kunde["iban"],
            &kunde["bic"],
            &kunde["customer_number"],
            &kunde["cash_discount_percent"],
            &kunde["zahlungsziel_tage"]
        ),
        (
            &json!("DE89370400440532013000"), // leakguard: allow
            &json!("COBADEFFXXX"),
            &json!("K-100"),
            &json!("2.00"),
            &json!(14)
        ),
        "{kunde}"
    );

    let op = i.q(&t, &m, "open_item.list", json!({})).await;
    let offen: Vec<(&str, &str, &str, &str)> = op["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["rechnungsnummer"].as_str().unwrap_or_default(),
                p["state"].as_str().unwrap(),
                p["remainder"].as_str().unwrap(),
                p["due_date"].as_str().unwrap_or_default(),
            )
        })
        .collect();
    assert_eq!(
        offen,
        [
            ("AR-1", "ausgeglichen", "0.00", ""),
            ("AR-2", "offen", "495.00", "2026-04-15"),
            ("AR-3", "offen", "238.00", "2026-04-30")
        ],
        "{op}"
    );
    {
        let mut db = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
        // The package's document hangs at AR-2 (its GUID), the other one is in the Eingang.
        let felder: Vec<String> = sqlx::query_scalar(
            "select b.erfassung->'umstieg'->>'belegfeld1' from buchung_beleg bb join buchung b on b.id = bb.buchung_id
             join beleg g on g.id = bb.beleg_id join datei d on d.hash = g.seiten[1]
             where d.medientyp = 'application/pdf' order by 1",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(felder, ["AR-2"]);
        let namen: Vec<String> = sqlx::query_scalar(
            "select bezeichnung from konto_eigen where nummer in ('10001', '10002') order by nummer",
        )
        .fetch_all(&mut db)
        .await
        .unwrap();
        assert_eq!(namen, ["Muster Handel GmbH", "Beispiel Werkstatt KG"]);
        // The account was set as the Inhaber, with the file's hash and who added it.
        let grund: String = sqlx::query_scalar(
            "select begruendung from command_log where command = 'business_partner.set_bank_details'",
        )
        .fetch_one(&mut db)
        .await
        .unwrap();
        assert!(
            grund.contains(&format!("SHA-256 {}", k["hash"].as_str().unwrap())) && grund.contains("hinzugefügt von"),
            "{grund}"
        );
    }
    // Take back removes the accounts it set (a row of its own; the partner is archived), but not
    // one an administrator changed meanwhile.
    let gp = i.q(&t, &m, "business_partner.list", json!({})).await;
    let von = |gp: &Value, nr: &str| {
        gp["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["number"] == nr)
            .unwrap()
            .clone()
    };
    let spaeter = "FR1420041010050500013M02606"; // leakguard: allow (synthetic example IBAN)
    let r: Value = i
        .http
        .post(format!("{}/v1/commands/business_partner.set_bank_details", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .json(&json!({ "payload": { "business_partner_id": von(&gp, "10001")["business_partner_id"], "iban": spaeter }, "rationale": "Neue Bankverbindung laut Schreiben" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["iban"], spaeter, "{r}");
    i.ok(&t, &m, "migration.roll_back", json!({ "umstieg_id": id })).await;
    let gp = i.q(&t, &m, "business_partner.list", json!({})).await;
    let (a, b) = (von(&gp, "10001"), von(&gp, "10002"));
    assert_eq!(
        (&a["iban"], &b["iban"], b["archived_at"].is_null()),
        (&json!(spaeter), &Value::Null, false),
        "{gp}"
    );
    i.ende().await;
}

/// Security guard (#224, ADR 0052): the bank account of a partner is where a payment goes. A key
/// with ledger_write cannot set it: not by the administration Command, not by create, update or
/// the CSV import, and not by the Umstieg (it may add the DATEV file, applying needs a person, who
/// sees the accounts in the analysis). The Command itself needs a Begründung and keeps the Actor.
#[tokio::test(flavor = "multi_thread")]
async fn a_ledger_write_key_cannot_set_the_iban_of_a_partner() {
    let i = start("2026-04-10T09:00:00Z").await;
    let (t, m) = i.gmbh("iban@example.com").await;
    let iban = "DE89370400440532013000"; // leakguard: allow (synthetic example IBAN)
    let k = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Buchhaltung", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let gp = i
        .ok(
            &key,
            &m,
            "business_partner.create",
            json!({ "roles": ["lieferant"], "name": "Muster Papier GmbH" }),
        )
        .await;
    let id = gp["business_partner_id"].as_str().unwrap().to_string();
    let setzen = json!({ "business_partner_id": id, "iban": iban });
    let (s, r) = i
        .cmd(&key, &m, "business_partner.set_bank_details", setzen.clone())
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    let (s, r) = i
        .cmd(
            &key,
            &m,
            "business_partner.update",
            json!({ "business_partner_id": id, "iban": iban }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let csv = b64(format!("name;IBAN\r\nMuster Bau GmbH;{iban}\r\n").as_bytes());
    let (s, r) = i
        .cmd(
            &key,
            &m,
            "business_partner.import",
            json!({ "content": csv, "role": "lieferant", "preview": false, "assignment": { "name": "name", "IBAN": "iban" } }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let r = i
        .ok(
            &key,
            &m,
            "business_partner.import",
            json!({ "content": csv, "role": "lieferant", "preview": false }),
        )
        .await;
    assert_eq!(r["neu"], 1, "{r}");

    let u = i
        .ok(
            &key,
            &m,
            "migration.create",
            json!({ "kind": "laufendes_jahr", "start": "2026-04-01" }),
        )
        .await;
    let uid = u["umstieg_id"].as_str().unwrap().to_string();
    let feld = format!("\"{iban}\"");
    let stamm = extf(
        "\"EXTF\";700;16;\"Debitoren/Kreditoren\";5;20260405100000000;;\"\";\"\";\"\";1001;1;20260101;4;;;\"\";\"\";;;;\"\";;\"\";;;\"\";;;\"\";\"\"",
        254,
        &[&[(1, "70001"), (2, "\"Muster Druck GmbH\""), (45, &feld)]],
    );
    i.ok(
        &key,
        &m,
        "migration.add_contacts",
        json!({ "umstieg_id": uid, "name": "EXTF_Stamm.csv", "content": b64(&stamm) }),
    )
    .await;
    // The key's file carries no account: only someone who may set bank details takes it over.
    let a = i.analyse(&t, &m, &uid).await;
    assert_eq!(a["contacts"][0]["bank_details"], json!([]), "{a}");
    assert_eq!(a["contacts"][0]["questions"][0]["question"], "bankverbindung", "{a}");
    let (s, r) = i
        .cmd(
            &key,
            &m,
            "migration.apply",
            json!({ "umstieg_id": uid, "analyse_hash": a["analyse_hash"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let alle = i.q(&t, &m, "business_partner.list", json!({})).await;
    let mit: Vec<&Value> = alle["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| !g["iban"].is_null())
        .collect();
    assert!(mit.is_empty(), "{alle}");

    // The Inhaber's file: the account with the partner's name. A corrected file is not ignored:
    // its account is asked while the first one is there, taken once that is taken out. An
    // account that is no IBAN is asked, never stored (and never a panic).
    let datei = |konto: &str, iban: &str| {
        b64(&extf(
            "\"EXTF\";700;16;\"Debitoren/Kreditoren\";5;20260405100000000;;\"\";\"\";\"\";1001;1;20260101;4;;;\"\";\"\";;;;\"\";;\"\";;;\"\";;;\"\";\"\"",
            254,
            &[&[
                (1, konto),
                (2, "\"Muster Werkstatt GmbH\""),
                (45, &format!("\"{iban}\"")),
            ]],
        ))
    };
    let banken = |a: &Value| -> Vec<(String, String, String)> {
        a["contacts"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|k| k["bank_details"].as_array().unwrap().clone())
            .map(|b| {
                (
                    b["number"].as_str().unwrap().into(),
                    b["name"].as_str().unwrap().into(),
                    b["iban"].as_str().unwrap().into(),
                )
            })
            .collect()
    };
    let neu = "GB82WEST12345698765432"; // leakguard: allow (synthetic example IBAN)
    let erst = i
        .ok(
            &t,
            &m,
            "migration.add_contacts",
            json!({ "umstieg_id": uid, "name": "stamm.csv", "content": datei("70002", iban) }),
        )
        .await;
    let zweit = json!({ "umstieg_id": uid, "name": "stamm-neu.csv", "content": datei("70002", neu) });
    let k = i.ok(&t, &m, "migration.add_contacts", zweit.clone()).await;
    assert_eq!(k["questions"].as_array().map(Vec::len), Some(1), "{k}");
    let w = |n: &str, x: &str| (n.to_string(), "Muster Werkstatt GmbH".to_string(), x.to_string());
    assert_eq!(banken(&i.analyse(&t, &m, &uid).await), [w("70002", iban)]);
    i.ok(
        &t,
        &m,
        "migration.remove_file",
        json!({ "umstieg_id": uid, "hash": erst["hash"] }),
    )
    .await;
    i.ok(&t, &m, "migration.add_contacts", zweit.clone()).await;
    assert_eq!(banken(&i.analyse(&t, &m, &uid).await), [w("70002", neu)]);
    // The identical file again changes nothing: no question, the account stays.
    let k = i.ok(&t, &m, "migration.add_contacts", zweit).await;
    assert_eq!(k["questions"], json!([]), "{k}");
    assert_eq!(banken(&i.analyse(&t, &m, &uid).await), [w("70002", neu)]);
    let k = i
        .ok(
            &t,
            &m,
            "migration.add_contacts",
            json!({ "umstieg_id": uid, "name": "breit.csv", "content": datei("70003", "ＤＥ89370400440532013000") }),
        )
        .await;
    assert_eq!(k["questions"].as_array().map(Vec::len), Some(1), "{k}");
    assert_eq!(banken(&i.analyse(&t, &m, &uid).await), [w("70002", neu)]);

    // A person: only with a Begründung; the log keeps it with the Actor.
    let (s, r) = i.cmd(&t, &m, "business_partner.set_bank_details", setzen.clone()).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let r: Value = i
        .http
        .post(format!("{}/v1/commands/business_partner.set_bank_details", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .json(&json!({ "payload": setzen, "rationale": "Schreiben des Lieferanten vom 2026-04-09" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(r["iban"], iban, "{r}");
    let mut db = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
    let (actor, grund): (Value, Option<String>) = sqlx::query_as(
        "select actor, begruendung from command_log where command = 'business_partner.set_bank_details'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(
        (actor["kind"].as_str(), grund.as_deref()),
        (Some("human"), Some("Schreiben des Lieferanten vom 2026-04-09")),
        "{actor}"
    );
    drop(db);
    i.ende().await;
}
