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
    r["warnungen"]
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
        anon("account.registrieren", json!({ "email": email, "passwort": PASSWORT }))
            .await
            .unwrap();
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        anon(
            "account.email_bestaetigen",
            json!({ "token": link.split("token=").nth(1).unwrap() }),
        )
        .await
        .unwrap();
        let r: Value = self
            .http
            .post(format!("{}/v1/commands/sitzung.anmelden", self.url))
            .json(&json!({ "payload": { "email": email, "passwort": PASSWORT } }))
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
                "/v1/commands/mandant.anlegen",
                &t,
                None,
                json!({ "anzeigename": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            )
            .await;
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
    /// An Umstieg during the year with the fixture, its mappings and the old program's list.
    async fn umstieg(&self, t: &str, m: &str, datei: &[u8]) -> String {
        let u = self
            .ok(
                t,
                m,
                "umstieg.anlegen",
                json!({ "art": "laufendes_jahr", "beginn": "2026-04-01" }),
            )
            .await;
        let id = u["umstieg_id"].as_str().unwrap().to_string();
        self.ok(
            t,
            m,
            "umstieg.datei_hinzufuegen",
            json!({ "umstieg_id": id, "name": "EXTF_Buchungsstapel_2026Q1.csv", "inhalt": b64(datei) }),
        )
        .await;
        self.ok(
            t,
            m,
            "umstieg.salden_setzen",
            json!({ "umstieg_id": id, "art": "stichtag", "salden": susa() }),
        )
        .await;
        id
    }
    async fn analyse(&self, t: &str, m: &str, id: &str) -> Value {
        self.q(t, m, "umstieg.analyse", json!({ "umstieg_id": id })).await
    }
    async fn saldo(&self, t: &str, m: &str) -> BTreeMap<String, String> {
        let s = self
            .q(
                t,
                m,
                "bericht.susa",
                json!({ "von": "2026-01-01", "bis": "2026-12-31", "ohne_vergleich": true }),
            )
            .await;
        s["zeilen"]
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
            "umstieg.datei_hinzufuegen",
            json!({ "umstieg_id": id, "name": "nochmal.csv", "inhalt": b64(&datei) }),
        )
        .await;
    assert_eq!(noch["schon_da"], true);

    // A broken file is refused with file, line and field; nothing of it is kept.
    let kaputt = String::from_utf8_lossy(&datei).replacen("\"S\";", ";", 1);
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "umstieg.datei_hinzufuegen",
            json!({ "umstieg_id": id, "name": "kaputt.csv", "inhalt": b64(kaputt.as_bytes()) }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(
        r["detail"].as_str().unwrap().contains("kaputt.csv, Zeile 3, Feld 2"),
        "{r}"
    );

    let a = i.analyse(&t, &m, &id).await;
    let fragen: Vec<(String, String)> = a["rueckfragen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| {
            (
                q["art"].as_str().unwrap().into(),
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
    let z = &a["rueckfragen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["art"] == "zeile")
        .unwrap()
        .clone();
    assert_eq!(z["zeile"], 12, "{a}");
    i.ok(
        &t,
        &m,
        "umstieg.zeile_beantworten",
        json!({ "umstieg_id": id, "datei": z["datei"], "zeile": 12, "nettokonto": "6815" }),
    )
    .await;
    assert_eq!(a["bereit"], false);
    i.ok(
        &t,
        &m,
        "umstieg.konto_festlegen",
        json!({ "umstieg_id": id, "konto": "6390", "art": "aufwand", "bezeichnung": "Sonstige Kosten (bisher)" }),
    )
    .await;
    let a = i.analyse(&t, &m, &id).await;
    assert_eq!(a["rueckfragen"], json!([]), "{a}");
    let offen: Vec<&str> = a["salden"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["zustand"] == "offen")
        .map(|s| s["konto"].as_str().unwrap())
        .collect();
    assert_eq!(offen, ["6300", "6390"], "{a}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "umstieg.anwenden",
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
            "umstieg.differenz_akzeptieren",
            json!({ "umstieg_id": id, "konto": k, "begruendung": grund }),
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
            "umstieg.anwenden",
            json!({ "umstieg_id": id, "analyse_hash": a["analyse_hash"] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    i.ok(&t, &m, "umstieg.meldung_beantworten", json!({ "umstieg_id": id, "meldung": "ustva-2026-01", "antwort": "extern_abgegeben",
        "uebermittelt_am": "2026-02-10", "transferticket": "Muster-Ticket-1", "werte": { "81": "10000", "66": "190.00", "83": "1710.00" } })).await;
    i.ok(
        &t,
        &m,
        "umstieg.meldung_beantworten",
        json!({ "umstieg_id": id, "meldung": "ustva-2026-02", "antwort": "nicht_abgegeben" }),
    )
    .await;
    i.ok(&t, &m, "umstieg.meldung_beantworten", json!({ "umstieg_id": id, "meldung": "ustva-2026-03", "antwort": "extern_abgegeben",
        "uebermittelt_am": "2026-04-09", "transferticket": "Muster-Ticket-3", "werte": { "66": "90.00", "83": "-90.00" } })).await;
    let a = i.analyse(&t, &m, &id).await;
    assert_eq!(a["bereit"], true, "{a}");
    let hash = a["analyse_hash"].clone();

    // An API-Schlüssel never applies, under a policy that allows everything: REST, CLI, MCP.
    let regeln: Vec<Value> = [
        "ledger_write",
        "filing",
        "money",
        "external_communication",
        "sammelkorrektur",
    ]
    .map(|f| json!({ "actor_kind": "api_schluessel", "freigabeklasse": f, "entscheidung": "allow" }))
    .to_vec();
    i.ok(&t, &m, "freigaberichtlinie.setzen", json!({ "regeln": regeln }))
        .await;
    let k = i
        .ok(
            &t,
            &m,
            "api_schluessel.anlegen",
            json!({ "bezeichnung": "Agent", "freigabeklassen": ["ledger_write"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let payload = json!({ "umstieg_id": id, "analyse_hash": hash });
    let (s, r) = i
        .post("/v1/commands/umstieg.anwenden", &key, None, payload.clone())
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let next = r["next_step"].as_str().unwrap().to_string();
    assert!(
        next.contains("Anwenden") || next.contains("#/konto/unternehmen/umstieg/anwenden"),
        "{r}"
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args([
            "umstieg.anwenden",
            "--payload",
            &payload.to_string(),
            "--output",
            "text",
        ])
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
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "umstieg_anwenden", "arguments": { "payload": payload, "begruendung": "Test" } } }),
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
            "umstieg.datei_hinzufuegen",
            json!({ "umstieg_id": id, "name": "extra.csv", "inhalt": b64(extra.as_bytes()) }),
        )
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "umstieg.anwenden",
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
        "umstieg.datei_entfernen",
        json!({ "umstieg_id": id, "hash": x["hash"] }),
    )
    .await;
    assert_eq!(i.analyse(&t, &m, &id).await["analyse_hash"], hash);

    let r = i
        .ok(
            &t,
            &m,
            "umstieg.anwenden",
            json!({ "umstieg_id": id, "analyse_hash": hash }),
        )
        .await;
    assert_eq!(r["buchungen"], 8, "{r}");
    assert_eq!(
        codes(&r).iter().filter(|c| *c == "extern_weicht_ab").count(),
        1,
        "one warning per difference: {r}"
    );
    let w = r["warnungen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "extern_weicht_ab")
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
    let log: i64 = sqlx::query_scalar("select count(*) from command_log where command = 'umstieg.differenz_akzeptieren' and payload->>'begruendung' = $1")
        .bind(grund)
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(log, 2);

    // Export: identical bytes again, and the round trip into an empty Mandant.
    i.ok(
        &t,
        &m,
        "betrieb.datev_setzen",
        json!({ "beraternummer": 1001, "mandantennummer": 1 }),
    )
    .await;
    let ex = json!({ "von": "2026-01-01", "bis": "2026-03-31", "eroeffnung": true });
    let e1 = i.ok(&t, &m, "datev.exportieren", ex.clone()).await;
    let e2 = i.ok(&t, &m, "datev.exportieren", ex.clone()).await;
    assert_eq!(e1["dateien"], e2["dateien"]);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(e1["dateien"][0]["inhalt"].as_str().unwrap())
        .unwrap();
    let (t2, m2) = i.gmbh("ziel@example.com").await;
    let id2 = i
        .ok(
            &t2,
            &m2,
            "umstieg.anlegen",
            json!({ "art": "laufendes_jahr", "beginn": "2026-04-01" }),
        )
        .await["umstieg_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(
        &t2,
        &m2,
        "umstieg.datei_hinzufuegen",
        json!({ "umstieg_id": id2, "name": "export.csv", "inhalt": b64(&bytes) }),
    )
    .await;
    // A remembered answer that differs from the table stays in force and is listed for
    // confirmation (datev-tabelle-012); answered as the table, the listing is empty again.
    for (k, n) in [("UST_7", 1), ("UST_19", 0)] {
        i.ok(
            &t2,
            &m2,
            "umstieg.zuordnen",
            json!({ "umstieg_id": id2, "bu": "101", "steuerschluessel": k }),
        )
        .await;
        let l = i.analyse(&t2, &m2, &id2).await["zur_bestaetigung"].clone();
        assert_eq!(l.as_array().unwrap().len(), n, "{l}");
        if n == 1 {
            assert_eq!(
                l[0],
                json!({ "schluessel": "101", "gemerkt": "UST_7", "tabelle": "UST_19" })
            );
        }
    }
    let z2 = i.analyse(&t2, &m2, &id2).await["rueckfragen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["art"] == "zeile")
        .unwrap()["zeile"]
        .clone();
    i.ok(
        &t2,
        &m2,
        "umstieg.zeile_beantworten",
        json!({ "umstieg_id": id2, "datei": "export.csv", "zeile": z2, "nettokonto": "6815" }),
    )
    .await;
    i.ok(
        &t2,
        &m2,
        "umstieg.konto_festlegen",
        json!({ "umstieg_id": id2, "konto": "6390", "art": "aufwand", "bezeichnung": "Sonstige Kosten (bisher)" }),
    )
    .await;
    let a2 = i.analyse(&t2, &m2, &id2).await;
    assert_eq!(a2["rueckfragen"], json!([]), "{a2}");
    let neu: BTreeMap<String, String> = {
        i.ok(
            &t2,
            &m2,
            "umstieg.salden_setzen",
            json!({ "umstieg_id": id2, "art": "stichtag", "salden": [] }),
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
            "pruefung.exportieren",
            json!({ "von": "2026-01-01", "bis": "2026-12-31" }),
        )
        .await;
    let csv = |name: &str| -> Vec<Vec<String>> {
        let d = pr["dateien"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["dateiname"] == name)
            .unwrap();
        let t = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(d["inhalt"].as_str().unwrap())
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
    let vd = i.ok(&t, &m, "verfahrensdokumentation.exportieren", json!({})).await;
    let vd = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(vd["dateien"][0]["inhalt"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(
        vd.contains("Nachweis: Test database_refuses_changes_to_the_records_of_the_journal_and_the_eingang")
            && vd.contains("Muster GmbH"),
        "{vd}"
    );

    // A Buchung before the cut lands in a period recorded as filed.
    let eb = json!({ "begruendung": "Nachtrag", "empfaenger": "Muster GmbH", "zweck": "Test" });
    let r = i.ok(&t, &m, "buchung.buchen", json!({ "datum": "2026-01-20", "text": "Nachtrag", "eigenbeleg": eb, "leistungsdatum": "2026-01-20",
        "zeilen": [{ "konto": "4400", "seite": "haben", "betrag": "100.00", "steuerschluessel": "UST_19" }, { "konto": "1800", "seite": "soll", "betrag": "119.00" }] })).await;
    assert!(codes(&r).contains(&"zeitraum_bereits_gemeldet".to_string()), "{r}");
    i.ok(&t, &m, "buchung.stornieren", json!({ "buchung_id": r["buchung_id"] }))
        .await;

    // Take back: every balance zero, the Stornos exist; a new import applies again.
    let z = i.ok(&t, &m, "umstieg.zuruecknehmen", json!({ "umstieg_id": id })).await;
    assert_eq!(z["stornos"], 8);
    assert_eq!(i.saldo(&t, &m).await, BTreeMap::new());
    let id3 = i.umstieg(&t, &m, &datei).await;
    i.ok(
        &t,
        &m,
        "umstieg.zeile_beantworten",
        json!({ "umstieg_id": id3, "datei": "EXTF_Buchungsstapel_2026Q1.csv", "zeile": 12, "nettokonto": "6815" }),
    )
    .await;
    for k in ["6300", "6390"] {
        i.ok(
            &t,
            &m,
            "umstieg.differenz_akzeptieren",
            json!({ "umstieg_id": id3, "konto": k, "begruendung": grund }),
        )
        .await;
    }
    i.ok(
        &t,
        &m,
        "umstieg.meldung_beantworten",
        json!({ "umstieg_id": id3, "meldung": "ustva-2026-02", "antwort": "nicht_abgegeben" }),
    )
    .await;
    let a3 = i.analyse(&t, &m, &id3).await;
    assert_eq!(a3["meldungen"][0]["antwort"], "bereits_erfasst", "{a3}");
    i.ok(
        &t,
        &m,
        "umstieg.anwenden",
        json!({ "umstieg_id": id3, "analyse_hash": a3["analyse_hash"] }),
    )
    .await;

    // February, before the cut and not filed (requirements answer 2): never filed from Decuma.
    let l = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-02" }))
        .await;
    let (st, r) = i
        .cmd(&t, &m, "meldung.freigeben", json!({ "meldung": "ustva-2026-02", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "geprueft": true }))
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
    let b = i.q(&t, &m, "mandant.lesen", json!({})).await["betriebe"][0]["id"].clone();
    i.ok(
        &t,
        &m,
        "betrieb.taetigkeit_setzen",
        json!({ "betrieb_id": b, "beginn": "2026-01-01", "ende": null }),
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
            "umstieg.anlegen",
            json!({ "art": "laufendes_jahr", "beginn": "2026-04-01" }),
        )
        .await["umstieg_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(
        &t,
        &m,
        "umstieg.datei_hinzufuegen",
        json!({ "umstieg_id": id, "name": "gu.csv", "inhalt": b64(&datei) }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "umstieg.salden_setzen",
        json!({ "umstieg_id": id, "art": "stichtag", "salden": [{ "konto": "10000", "saldo": "119.00" }, { "konto": "4200", "saldo": "-100.00" }, { "konto": "3806", "saldo": "-19.00" }] }),
    )
    .await;
    // The accounts of the case: unknown ones named, those with a tax meaning answered "no tax".
    for q in i.analyse(&t, &m, &id).await["rueckfragen"].as_array().unwrap() {
        let k = q["schluessel"].as_str().unwrap();
        match q["art"].as_str().unwrap() {
            "konto" => {
                i.ok(
                    &t,
                    &m,
                    "umstieg.konto_festlegen",
                    json!({ "umstieg_id": id, "konto": k, "art": "ertrag", "bezeichnung": format!("Konto {k}") }),
                )
                .await
            }
            "konto_steuer" => {
                i.ok(&t, &m, "umstieg.zuordnen", json!({ "umstieg_id": id, "konto": k }))
                    .await
            }
            x => panic!("unexpected Rückfrage {x}"),
        };
    }
    for mo in ["01", "02", "03"] {
        i.ok(
            &t,
            &m,
            "umstieg.meldung_beantworten",
            json!({ "umstieg_id": id, "meldung": format!("ustva-2026-{mo}"), "antwort": "nicht_abgegeben" }),
        )
        .await;
    }
    let a = i.analyse(&t, &m, &id).await;
    assert_eq!(a["bereit"], true, "{a}");
    i.ok(
        &t,
        &m,
        "umstieg.anwenden",
        json!({ "umstieg_id": id, "analyse_hash": a["analyse_hash"] }),
    )
    .await;
    let s = i
        .q(
            &t,
            &m,
            "bericht.susa",
            json!({ "von": "2026-01-01", "bis": "2026-12-31", "ohne_vergleich": true }),
        )
        .await;
    let ist: BTreeMap<String, (String, String, String)> = s["zeilen"]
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
        let bl = i.q(&t, &m, "konto.blatt", json!({ "konto": k })).await;
        let summe = |f: &str| {
            format!(
                "{:.2}",
                bl["zeilen"]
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
            "konto.blatt {k}"
        );
    }
    let pr = i
        .ok(
            &t,
            &m,
            "pruefung.exportieren",
            json!({ "von": "2026-01-01", "bis": "2026-12-31" }),
        )
        .await;
    let d = pr["dateien"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["dateiname"] == "buchungszeile.csv")
        .unwrap();
    let csv = decuma_commands::export::csv_lesen(
        &String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(d["inhalt"].as_str().unwrap())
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
    let j = i.q(&t, &m, "journal.liste", json!({ "pro_seite": 500 })).await;
    let markiert: Vec<String> = j["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| {
            b["zeilen"]
                .as_array()
                .unwrap()
                .iter()
                .all(|z| z["generalumkehr"] == true)
        })
        .map(|b| b["datum"].as_str().unwrap().to_string())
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
    let gu_id = j["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["datum"] == "2026-03-16")
        .unwrap()["buchung_id"]
        .clone();
    i.ok(&t, &m, "buchung.stornieren", json!({ "buchung_id": gu_id })).await;
    for (k, w) in [("4930", ("119.00", "0.00")), ("70000", ("0.00", "119.00"))] {
        let bl = i.q(&t, &m, "konto.blatt", json!({ "konto": k })).await;
        let summe = |f: &str| {
            format!(
                "{:.2}",
                bl["zeilen"]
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
    let eb = json!({ "begruendung": "Barverkauf", "empfaenger": "Muster Kunde", "zweck": "Test" });
    i.ok(&t, &m, "buchung.buchen", json!({ "datum": "2026-04-15", "text": "Verkauf", "eigenbeleg": eb, "leistungsdatum": "2026-04-15",
        "zeilen": [{ "konto": "4200", "seite": "haben", "betrag": "100.00", "steuerschluessel": "UST_19" }, { "konto": "1200", "seite": "soll", "betrag": "119.00" }] })).await;
    i.ok(
        &t,
        &m,
        "betrieb.datev_setzen",
        json!({ "beraternummer": 1001, "mandantennummer": 1 }),
    )
    .await;
    let ex = i
        .ok(
            &t,
            &m,
            "datev.exportieren",
            json!({ "von": "2026-03-01", "bis": "2026-04-30", "eroeffnung": false }),
        )
        .await;
    let csv = String::from_utf8_lossy(
        &base64::engine::general_purpose::STANDARD
            .decode(ex["dateien"][0]["inhalt"].as_str().unwrap())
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
