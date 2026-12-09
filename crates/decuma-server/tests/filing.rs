//! Filing 1 (#114), the Meldung part: one test per acceptance criterion without a screen, against
//! a local instance with the clock set. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::{Arc, Mutex};

use decuma_cli::Client;
use decuma_commands::{Actor, Call, Code, Target};
use decuma_core::{Clock as _, MandantId, SettableClock, Uuid};
use decuma_ports::{BoxFuture, Sendung, Uebermittlungsweg};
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
    clock: Arc<SettableClock>,
    http: reqwest::Client,
    /// The second-factor secret per address, for a later sign-in.
    secrets: Mutex<std::collections::HashMap<String, String>>,
}

/// A scripted way of transmission that exists only in this harness.
struct Skript(Mutex<Vec<Sendung>>);

impl Uebermittlungsweg for Skript {
    fn name(&self) -> &'static str {
        "skript"
    }
    fn bezeichnung(&self) -> &'static str {
        "Test"
    }
    fn meldungsarten(&self) -> &'static [&'static str] {
        &["umsatzsteuer_voranmeldung"]
    }
    fn pruefen<'a>(&'a self, _: decuma_ports::Auftrag<'a>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn senden<'a>(&'a self, _: decuma_ports::Auftrag<'a>) -> BoxFuture<'a, Sendung> {
        let s = self.0.lock().unwrap().remove(0);
        Box::pin(async move { s })
    }
}

async fn start(zeit: &str, skript: Option<Arc<Skript>>) -> I {
    seeded(zeit, skript, None).await
}

/// The instance at `zeit` on a copy of the seeded template of `seed`, or on an empty database.
async fn seeded(zeit: &str, skript: Option<Arc<Skript>>, seed: Option<&str>) -> I {
    let o = common::open(zeit, seed).await;
    let mut app = o.app;
    if let Some(s) = skript {
        app = app.mit_weg(s);
    }
    I {
        url: common::serve(&app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app,
        clock: o.clock,
        http: reqwest::Client::new(),
        secrets: Default::default(),
    }
}

impl I {
    async fn post(&self, path: &str, token: &str, mandant: Option<&str>, payload: Value) -> (u16, Value) {
        self.post_in("de", path, token, mandant, payload).await
    }
    async fn post_in(
        &self,
        lang: &str,
        path: &str,
        token: &str,
        mandant: Option<&str>,
        payload: Value,
    ) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}{path}", self.url))
            .bearer_auth(token)
            .json(&json!({ "payload": payload }));
        if let Some(m) = mandant {
            r = r.header("decuma-mandant", m);
        }
        let r = r.header("accept-language", lang).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    async fn cmd(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/commands/{name}"), t, Some(m), p).await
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
        let (s, r) = self.post(&format!("/v1/queries/{name}"), t, Some(m), p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn q_en(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.post_in("en", &format!("/v1/queries/{name}"), t, Some(m), p).await;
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
        let t = self.anmelden(email, PASSWORT).await;
        let g = decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        self.secrets.lock().unwrap().insert(email.into(), g);
        t
    }
    async fn anmelden(&self, email: &str, pw: &str) -> String {
        let r: Value = self
            .http
            .post(format!("{}/v1/commands/session.sign_in", self.url))
            .json(&json!({ "payload": { "email": email, "password": pw, "code": self.secrets.lock().unwrap().get(email).map(|g| decuma_mandant::totp_code(g, self.clock.now()).unwrap()) } }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        r["token"].as_str().unwrap().into()
    }
    /// A monthly GmbH under Soll with a Steuernummer and the Organkreis answered "nein".
    async fn gmbh(&self, email: &str) -> (String, String) {
        self.gmbh_mit(email, "monat").await
    }
    async fn gmbh_mit(&self, email: &str, vaz: &str) -> (String, String) {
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
            json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": vaz, "kleinunternehmer": false }),
        )
        .await;
        self.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
        (t, m)
    }
    /// A Beleg captured with one line of a Kategorie at 19 percent.
    async fn rechnung(&self, t: &str, m: &str, text: &str, datum: &str, kat: &str, netto: &str) -> Value {
        let r = self
            .http
            .post(format!("{}/v1/files", self.url))
            .bearer_auth(t)
            .header("decuma-mandant", m)
            .header("content-type", "application/pdf")
            .body(format!("%PDF-1.4\n% {text}\n%%EOF\n").into_bytes())
            .send()
            .await
            .unwrap();
        let d: Value = r.json().await.unwrap();
        let b = self.ok(t, m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
        self.ok(
            t,
            m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": {
                "belegart": "rechnung", "issuer": text, "belegdatum": datum, "leistungsdatum": datum,
                "rechnungsnummer": text, "rechnung_erhalten_am": datum,
                "rows": [{ "category": kat, "netto": netto, "steuersatz": "19" }] } }),
        )
        .await
    }
    async fn freigeben(&self, t: &str, m: &str, meldung: &str) -> (u16, Value) {
        let l = self.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
        self.cmd(
            t,
            m,
            "filing.release",
            json!({ "meldung": meldung, "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true }),
        )
        .await
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.ablage_dir);
        self.db.drop().await.unwrap();
    }
}

fn kz<'a>(m: &'a Value, k: &str) -> &'a Value {
    m["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == k)
        .unwrap()
}

fn codes(r: &Value) -> Vec<String> {
    r["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| w["code"].as_str().unwrap().to_string())
        .collect()
}

/// The seeded Muster GmbH end to end: January recorded as filed elsewhere, April and May
/// transmitted by hand, a later invoice of April (Berichtigung nötig with both values), June
/// open, February and March (with the keys whose period no source settles) transmitted later. The values of
/// April and June are worked out by hand from the seed's Belege (19 percent of round amounts).
/// Then the Berichtigung of April: its input sheet says "berichtigte Anmeldung" and the first
/// version stays readable with its Transferticket; a Buchung into May warns with period and
/// Transferticket; an independent script recomputes the stored hash; the export holds it all.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_seeded_muster_gmbh_end_to_end() {
    let i = seeded("2026-06-15T09:00:00Z", None, Some("muster-gmbh")).await;
    let t = i.anmelden("erika.muster@example.com", "muster-passwort-2026").await;
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, "muster-passwort-2026")
        .await
        .unwrap();
    let (_, l) = i.post("/v1/queries/mandant.list", &t, None, json!({})).await;
    let m = l["rows"][0]["mandant_id"].as_str().unwrap().to_string();

    let liste = i.q(&t, &m, "filing.list", json!({})).await;
    let zustaende: Vec<(String, String)> = liste["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| {
            (
                z["meldung"].as_str().unwrap().into(),
                z["state"].as_str().unwrap().into(),
            )
        })
        .collect();
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(
        zustaende,
        [
            // July to November transmitted (Year-end 3); a Meldung with a Übermittlung is listed
            // even after the day of the clock.
            s("ustva-2026-11", "uebermittelt"),
            s("ustva-2026-10", "uebermittelt"),
            s("ustva-2026-09", "uebermittelt"),
            s("ustva-2026-08", "uebermittelt"),
            s("ustva-2026-07", "uebermittelt"),
            s("ustva-2026-06", "entwurf"),
            s("ustva-2026-05", "uebermittelt"),
            s("ustva-2026-04", "berichtigung_noetig"),
            // February and March transmitted later (Year-end 3).
            s("ustva-2026-03", "uebermittelt"),
            // The seed's service to a business in another member state (Filing 2).
            s("zm-2026-Q1", "entwurf"),
            s("ustva-2026-02", "uebermittelt"),
            s("ustva-2026-01", "uebermittelt"),
        ]
    );
    let feb = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-02" })).await;
    // Kennzahl 45 by the Leistungsausführung (ADR 0039): computed, not blocked.
    assert_ne!(
        feb["release_missing"]["code"], "pruefung_fehlgeschlagen",
        "{}",
        feb["release_missing"]
    );
    assert_eq!(kz(&feb, "45")["exakt"], "1500.00");

    let apr = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    assert_eq!(
        (apr["version"].as_i64(), apr["berichtigte_anmeldung"].as_bool()),
        (Some(2), Some(true))
    );
    // 2,000.00 at 19 percent; Vorsteuer 19.00 + 76.00 of the late invoice. The March Buchungen of
    // the keys of § 13b Abs. 2 and the steuerfreie Erwerb without an invoice date fall into April,
    // the month after the performance (§ 13 Abs. 1 Nr. 6, § 13b Abs. 2 UStG): Kz 91, 73/74, 84/85,
    // with the Vorsteuer of the two § 13b cases in Kz 67.
    assert_eq!(
        apr["stand"]["werte"],
        json!({ "10": "1", "81": "2000", "z13.steuer": "380.00",
        "91": "300", "73": "10000", "74": "1900.00", "84": "1000", "85": "190.00", "z37": "2470.00",
        "66": "95.00", "67": "2090.00", "z45": "285.00", "z48": "285.00", "83": "285.00" })
    );
    let abw: Vec<_> = apr["deviations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["kennzahl"].as_str().unwrap(),
                a["transmitted"].as_str().unwrap(),
                a["berechnet"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(abw, [("66", "19.00", "95.00"), ("83", "361.00", "285.00")]);
    assert_eq!(apr["next_step"]["code"], "berichtigen");
    assert!(
        apr["next_step"]["text"].as_str().unwrap().contains("§ 168 Satz 2 AO"),
        "the tax falls"
    );
    let b66 = &kz(&apr, "66")["buchungen"];
    assert_eq!(b66.as_array().unwrap().len(), 2, "drill-down to both Buchungen: {b66}");
    assert!(
        !b66[1]["beleg_ids"].as_array().unwrap().is_empty(),
        "and on to the Beleg"
    );

    let jun = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-06" })).await;
    assert_eq!(jun["stand"]["werte"]["83"], "285.00", "1,500.00 at 19 percent");
    let jan = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-01" })).await;
    assert_eq!(jan["versions"][0]["weg"], "extern");
    assert!(
        jan["deviations"].as_array().unwrap().is_empty(),
        "{}",
        jan["deviations"]
    );

    // Berichtigung of April through the same Commands.
    let (st, r) = i.freigeben(&t, &m, "ustva-2026-04").await;
    assert_eq!(st, 200, "{r}");
    let u = i
        .ok(
            &t,
            &m,
            "filing.transmit",
            json!({ "meldung": "ustva-2026-04", "weg": "von_hand" }),
        )
        .await;
    let zeilen = u["eingabeblatt"]["rows"].as_array().unwrap();
    assert_eq!(
        (zeilen[0]["kennzahl"].as_str(), zeilen[0]["wert"].as_str()),
        (Some("10"), Some("1"))
    );
    assert_eq!(zeilen.last().unwrap()["wert"], "285,00");
    let reihe: Vec<u64> = zeilen.iter().map(|z| z["zeile"].as_u64().unwrap()).collect();
    assert!(reihe.is_sorted(), "form order: {reihe:?}");
    i.ok(
        &t,
        &m,
        "filing.mark_as_transmitted",
        json!({ "meldung": "ustva-2026-04", "transferticket": " et-b-04 " }),
    )
    .await;
    let apr = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    assert_eq!(apr["state"], "uebermittelt");
    let v: Vec<_> = apr["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["version"].as_i64().unwrap(),
                v["transferticket"].as_str().unwrap(),
                v["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        v,
        [(1, "et-muster-2026-04", "berichtigt"), (2, "et-b-04", "uebermittelt")]
    );

    // A Buchung into the transmitted May.
    let r = i
        .rechnung(&t, &m, "Nachzügler Mai", "2026-05-20", "erloes_inland_19", "100.00")
        .await;
    assert_eq!(codes(&r), ["period_already_filed"]);
    let w = r["warnings"][0]["text"].as_str().unwrap();
    assert!(w.contains("ustva-2026-05") && w.contains("et-muster-2026-05"), "{w}");
    // A Buchung by hand into the transmitted February that touches no Kennzahl (a bank fee without
    // Vorsteuer) needs no Berichtigung: no warning, February stays transmitted (kb
    // umsatzsteuer/berichtigte-voranmeldung-und-153-ao.md, "Tabelle je Fehlerart": a Meldung differs
    // only when a Kennzahl changes).
    let r = i
        .ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-02-10", "text": "Kontoführung Sonderentgelt", "rows": [
                { "konto": "6855", "side": "debit", "amount": "7.50" }, { "konto": "1800", "side": "credit", "amount": "7.50" }],
                "eigenbeleg": { "rationale": "Die Bank stellt keine Rechnung aus", "empfaenger": "Musterbank", "zweck": "Sonderentgelt" } }),
        )
        .await;
    assert!(codes(&r).is_empty(), "{r}");
    let feb = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-02" })).await;
    assert_eq!(feb["state"], "uebermittelt", "{feb}");

    // The independent script recomputes the stored hash of a released Meldungsstand.
    let mut admin = PgConnection::connect_with(&i.db.admin).await.unwrap();
    let (stand, hash): (Value, Vec<u8>) =
        sqlx::query_as("select stand, hash from meldung_freigabe where meldung = 'ustva-2026-04' and version = 2")
            .fetch_one(&mut admin)
            .await
            .unwrap();
    let mut p = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/verify_meldungsstand.py"
        ))
        .args(["--hash", &hex::encode(&hash)])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    p.stdin.take().unwrap().write_all(stand.to_string().as_bytes()).unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), hex::encode(&hash));
    i.ende().await;
}

fn call(actor: Actor, m: &str, name: &str, payload: Value) -> Call {
    Call {
        actor,
        session: None,
        address: None,
        sprache: Default::default(),
        target: Target::Mandant(MandantId(m.parse().unwrap())),
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    }
}

/// D-415: with the Inhaber's standing approval an API-Schlüssel with the class filing releases a
/// Voranmeldung without the person's Freigabe, and the values are kept for the Inhaber (Event); a
/// Berichtigung of a transmitted Meldung keeps the person's Freigabe until the Inhaber sets otherwise.
#[tokio::test]
async fn a_standing_approval_releases_the_voranmeldung_but_not_a_berichtigung() {
    let i = start("2026-03-31T09:00:00Z", None).await;
    let (t, m) = i.gmbh("dauer@example.com").await;
    i.rechnung(&t, &m, "AR-1", "2026-03-10", "erloes_inland_19", "1000.00")
        .await;
    i.rechnung(&t, &m, "AR-0", "2026-02-10", "erloes_inland_19", "1000.00")
        .await;
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-02", "transmitted_on": "2026-03-09", "transferticket": "et-02",
                "werte": { "81": "900", "83": "171.00" } }),
    )
    .await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing", "ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let release = |meldung: &'static str| {
        let (i, key) = (&i, &key);
        async move {
            let (_, l) = i
                .post("/v1/queries/filing.get", key, None, json!({ "meldung": meldung }))
                .await;
            let p =
                json!({ "meldung": meldung, "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true });
            i.post("/v1/commands/filing.release", key, None, p).await
        }
    };
    let (st, r) = release("ustva-2026-03").await;
    assert_eq!((st, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let (st, r) = i
        .cmd(&key, &m, "delegation.set_standing_approval", json!({ "granted": true }))
        .await;
    assert_ne!(st, 200, "the Inhaber's in person: {r}");
    i.ok(&t, &m, "delegation.set_standing_approval", json!({ "granted": true }))
        .await;
    let (st, r) = release("ustva-2026-03").await;
    assert_eq!(st, 200, "{r}");
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    let shown: Value =
        sqlx::query_scalar("select payload from event where type = 'filing.released_under_standing_approval'")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(
        (&shown["meldung"], &shown["values"]["83"]),
        (&json!("ustva-2026-03"), &json!("190.00")),
        "{shown}"
    );
    let (st, r) = release("ustva-2026-02").await;
    assert_eq!(
        (st, r["code"].as_str()),
        (403, Some("needs_human")),
        "a Berichtigung: {r}"
    );
    i.ok(
        &t,
        &m,
        "delegation.set_major_decisions",
        json!({ "amount_limit": null, "correction_keeps_release": false }),
    )
    .await;
    let (st, r) = release("ustva-2026-02").await;
    assert_eq!(st, 200, "{r}");
    i.ende().await;
}

/// The refusals of the Freigabe: needs_human for an API-Schlüssel (REST, CLI, MCP), a Regel and
/// the Agent under a policy that allows everything; conflict for a hash that no longer matches
/// (naming the Kennzahl) and a new Freigabe on the current state succeeds; conflict while a
/// Vorgang is open, without the Organkreis answer, without a Steuernummer; not_allowed under
/// Istversteuerung. Then: a Korrektur that changes no value leaves the Freigabe gültig, a Buchung
/// that changes one voids it and "Als übermittelt vermerken" is refused; a second Übermittlung of
/// the same version is refused; frist_abgelaufen warns on a late Freigabe.
#[tokio::test(flavor = "multi_thread")]
async fn freigabe_is_bound_to_the_hash_and_to_a_human() {
    let i = start("2026-03-31T09:00:00Z", None).await;
    let (t, m) = i.gmbh("freigabe@example.com").await;
    i.rechnung(&t, &m, "AR-1", "2026-03-10", "erloes_inland_19", "1000.00")
        .await;
    let mel = json!({ "meldung": "ustva-2026-03" });
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(l["state"], "entwurf");
    let payload =
        json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true });

    // Everything allowed by the policy; still a human only.
    let regeln: Vec<Value> = ["api_schluessel", "regel", "agent"]
        .iter()
        .flat_map(|k| {
            ["ledger_write", "filing", "money", "external_communication"]
                .map(|f| json!({ "actor_kind": k, "approval_class": f, "entscheidung": "allow" }))
        })
        .collect();
    i.ok(&t, &m, "approval_policy.set", json!({ "rules": regeln })).await;
    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing", "ledger_write"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let (st, r) = i.post("/v1/commands/filing.release", &key, None, payload.clone()).await;
    assert_eq!((st, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    assert!(
        r["next_step"]
            .as_str()
            .unwrap()
            .contains("#/steuern/ustva-2026-03/freigabe")
    );
    for actor in [
        Actor::Regel { id: Uuid::new_v4() },
        Actor::Agent {
            id: Uuid::new_v4(),
            on_behalf_of: None,
            without_payroll: false,
        },
    ] {
        let e = i
            .app
            .exec
            .execute(call(actor, &m, "filing.release", payload.clone()))
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::NeedsHuman);
    }
    let cli = |p: &Value| {
        std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
            .args(["filing.release", "--payload", &p.to_string(), "--output", "text"])
            .env("DECUMA_URL", &i.url)
            .env("DECUMA_API_KEY", &key)
            .env("LANG", "de_DE.UTF-8")
            .output()
            .unwrap()
    };
    let out = cli(&payload);
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(6), "{text}");
    assert!(
        text.contains("next: Der Inhaber gibt die Freigabe selbst im Freigabe-Bildschirm"),
        "{text}"
    );
    let registry = decuma_server::registry("").unwrap();
    let client = Client::new(&i.url, Some(key.clone()), None);
    let mcp = |p: Value| {
        let (registry, client) = (&registry, &client);
        async move {
            decuma_mcp::handle(
                registry,
                client,
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "filing_release", "arguments": { "payload": p, "rationale": "Test" } } }),
            )
            .await
            .unwrap()
        }
    };
    let res = mcp(payload.clone()).await;
    assert_eq!(res["result"]["structuredContent"]["code"], "needs_human", "{res}");

    // The values change after they were shown.
    i.rechnung(&t, &m, "AR-2", "2026-03-11", "erloes_inland_19", "500.00")
        .await;
    let (st, r) = i.cmd(&t, &m, "filing.release", payload.clone()).await;
    assert_eq!((st, r["code"].as_str()), (409, Some("conflict")));
    assert_eq!(r["next_step"], "Meldung neu ansehen und erneut freigeben");
    let detail = r["detail"].as_str().unwrap();
    assert!(
        detail.contains("Kennzahl 81") && detail.contains("Kennzahl 83") && !detail.contains("Kennzahl 66"),
        "{detail}"
    );
    // The same hash conflict over the CLI and MCP with the person's own session.
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_decuma"))
        .args(["filing.release", "--payload", &payload.to_string(), "--output", "text"])
        .env("DECUMA_URL", &i.url)
        .env("DECUMA_API_KEY", &t)
        .env("DECUMA_MANDANT", &m)
        .env("LANG", "de_DE.UTF-8")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    assert_eq!(out.status.code(), Some(10), "{text}");
    assert!(
        text.contains("next: Meldung neu ansehen und erneut freigeben"),
        "{text}"
    );
    // Over MCP even a person's session never reaches the Freigabe (ADR 0046): needs_human.
    let person = Client::new(&i.url, Some(t.clone()), Some(m.clone()));
    let res = decuma_mcp::handle(
        &registry,
        &person,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "filing_release", "arguments": { "payload": payload, "rationale": "Test" } } }),
    )
    .await
    .unwrap();
    assert_eq!(res["result"]["structuredContent"]["code"], "needs_human", "{res}");

    // An open Vorgang of the period (an Entwurf, not a Buchung) changes no value.
    let vorher = i.q(&t, &m, "filing.get", mel.clone()).await["stand"]["hash"].clone();
    let (_, d) = i.post("/v1/queries/mandant.get", &t, Some(&m), json!({})).await;
    assert_eq!(d["steuernummer"], "Muster-Steuernummer");
    let rd = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% offen\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap();
    let h: Value = rd.json().await.unwrap();
    let offen = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [h["hash"]] })).await;
    let (st, r) = i.freigeben(&t, &m, "ustva-2026-03").await;
    assert_eq!(
        (st, r["next_step"].as_str()),
        (409, Some("erst klären oder ohne diese Vorgänge bestätigen")),
        "{r}"
    );
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(l["open_cases"][0]["case_id"], offen["case_id"]);
    assert_eq!(
        l["stand"]["hash"], vorher,
        "an open Vorgang must not change the Meldungsstand"
    );
    let ok = i
        .ok(
            &t,
            &m,
            "filing.release",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"],
        "werte": l["stand"]["werte"], "checked": true, "without_cases": [offen["case_id"]] }),
        )
        .await;
    assert!(codes(&ok).is_empty(), "the Frist of March is open on 31 March");
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(
        (l["state"].as_str(), l["release"]["state"].as_str()),
        (Some("freigegeben"), Some("gueltig"))
    );
    assert_eq!(l["next_step"]["code"], "uebermitteln");

    // A Korrektur that changes no value: the Freigabe stays gültig.
    let erste = l["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == "81")
        .unwrap()["buchungen"][0]["buchung_id"]
        .clone();
    let alt = i.q(&t, &m, "buchung.get", json!({ "buchung_id": erste })).await;
    let neu = json!({ "date": "2026-04-02", "text": "AR-1 mit neuem Text", "leistungsdatum": "2026-03-10", "case_id": alt["case_id"],
        "belege": alt["belege"].as_array().unwrap().iter().map(|b| b["beleg_id"].clone()).collect::<Vec<_>>(),
        "rows": [ { "konto": "1800", "side": "debit", "amount": "1190.00" },
                    { "konto": "4400", "side": "credit", "amount": "1000.00", "steuerschluessel": "UST_19" } ] });
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "buchung.correct",
            json!({ "buchung_id": erste, "neu": { "buchung": neu.clone() } }),
        )
        .await;
    assert_eq!(st, 200, "{r}");
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(l["release"]["state"], "gueltig", "same values, same hash");

    // A value changes between Freigabe and Transferticket: the Freigabe verfällt.
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-03", "weg": "von_hand" }),
    )
    .await;
    i.rechnung(&t, &m, "AR-3", "2026-03-12", "erloes_inland_19", "10.00")
        .await;
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "filing.mark_as_transmitted",
            json!({ "meldung": "ustva-2026-03", "transferticket": "et-1" }),
        )
        .await;
    assert_eq!(
        (st, r["next_step"].as_str()),
        (409, Some("erneut freigeben, neues Eingabeblatt verwenden")),
        "{r}"
    );
    let blatt = i.q(&t, &m, "filing.input_sheet", mel.clone()).await;
    assert_eq!(blatt["outdated"], true);

    // Released again, transmitted, and a second Übermittlung of the same version is refused.
    i.clock.set("2026-04-11T09:00:00Z".parse().unwrap());
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    let ok = i
        .ok(
            &t,
            &m,
            "filing.release",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"],
        "werte": l["stand"]["werte"], "checked": true, "without_cases": [offen["case_id"]] }),
        )
        .await;
    assert_eq!(codes(&ok), ["frist_expired"], "the Frist of March ended on 10 April");
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-03", "weg": "von_hand" }),
    )
    .await;
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "filing.mark_as_transmitted",
            json!({ "meldung": "ustva-2026-03", "transferticket": "  " }),
        )
        .await;
    assert_eq!((st, r["code"].as_str()), (422, Some("validation")));
    i.ok(
        &t,
        &m,
        "filing.mark_as_transmitted",
        json!({ "meldung": "ustva-2026-03", "transferticket": "et-2" }),
    )
    .await;
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "filing.mark_as_transmitted",
            json!({ "meldung": "ustva-2026-03", "transferticket": "et-3" }),
        )
        .await;
    assert_eq!(
        (st, r["next_step"].as_str()),
        (409, Some("Berichtigung prüfen und freigeben")),
        "{r}"
    );

    // Without the Organkreis answer, without a Steuernummer, under Istversteuerung.
    let (t2, m2) = i.gmbh("ohne@example.com").await;
    i.ok(&t2, &m2, "master_data.set", json!({ "steuernummer": "" })).await;
    let (st, r) = i.freigeben(&t2, &m2, "ustva-2026-03").await;
    assert_eq!(
        (st, r["next_step"].as_str()),
        (409, Some("Steuernummer in Konto > Unternehmen eintragen")),
        "{r}"
    );
    i.ok(
        &t2,
        &m2,
        "master_data.set_from",
        json!({ "valid_from": "2026-03-01", "besteuerungsart": "ist" }),
    )
    .await;
    // Books 2 lifted the refusal for Istversteuerung: the next missing thing is the Steuernummer.
    let (st, r) = i.freigeben(&t2, &m2, "ustva-2026-03").await;
    assert_eq!(
        (st, r["next_step"].as_str()),
        (409, Some("Steuernummer in Konto > Unternehmen eintragen")),
        "{r}"
    );
    let l = i.q(&t2, &m2, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(
        (l["release_missing"]["code"].as_str(), l["without_buchungen"].as_bool()),
        (Some("steuernummer_fehlt"), Some(true))
    );
    // The Organkreis is a Stammdatum with dates (#141): from 15 February on, March is filed by the
    // Organträger, January by the business itself, February straddles the start (filed by hand).
    let (t3, m3) = i.gmbh("organ@example.com").await;
    let (st, _) = i.cmd(&t3, &m3, "organkreis.answer", json!({ "answer": "ja" })).await;
    assert_eq!(st, 422, "ja needs the day it holds from");
    i.ok(
        &t3,
        &m3,
        "organkreis.answer",
        json!({ "answer": "ja", "ab": "2026-02-15" }),
    )
    .await;
    let (st, r) = i.freigeben(&t3, &m3, "ustva-2026-03").await;
    assert_eq!(st, 409, "{r}");
    let (st, r) = i.freigeben(&t3, &m3, "ustva-2026-02").await;
    assert_eq!(st, 409, "{r}");
    assert!(
        r["detail"].as_str().unwrap().contains("innerhalb dieses Zeitraums"),
        "{r}"
    );
    let zustand = |l: &Value, m: &str| {
        l["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["meldung"] == m)
            .unwrap()["state"]
            .clone()
    };
    let liste = i.q(&t3, &m3, "filing.list", json!({})).await;
    assert_eq!(
        (zustand(&liste, "ustva-2026-01"), zustand(&liste, "ustva-2026-03")),
        (json!("entwurf"), json!("entfaellt")),
        "{liste}"
    );
    let feb = i.q(&t3, &m3, "filing.get", json!({ "meldung": "ustva-2026-02" })).await;
    assert_eq!(feb["release_missing"]["code"], "organkreis_wechsel", "{feb}");
    i.ende().await;
}

/// The same Freigabe and Übermittlung records from the by-hand way and the scripted way; a
/// scripted rejection leaves the Freigabe gültig and a later acceptance uses it up.
#[tokio::test]
async fn slow_the_port_boundary_with_a_scripted_way() {
    let skript = Arc::new(Skript(Mutex::new(vec![
        Sendung::Abgelehnt {
            grund: "Plausibilität".into(),
            protokoll: json!({ "error": 1 }),
        },
        Sendung::Angenommen {
            transferticket: "et-skript".into(),
            protokoll: json!({ "ok": true }),
            datei: None,
        },
    ])));
    let i = start("2026-04-02T09:00:00Z", Some(skript)).await;
    let (t, m) = i.gmbh("weg@example.com").await;
    i.rechnung(&t, &m, "AR-1", "2026-03-10", "erloes_inland_19", "1000.00")
        .await;
    i.rechnung(&t, &m, "AR-2", "2026-02-10", "erloes_inland_19", "1000.00")
        .await;
    let mel = |x: &str| json!({ "meldung": x, "weg": "skript" });
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let r = i.ok(&t, &m, "filing.transmit", mel("ustva-2026-03")).await;
    assert_eq!(r["state"], "abgelehnt");
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(
        l["release"]["state"], "gueltig",
        "a rejection leaves the Freigabe gültig"
    );
    let r = i.ok(&t, &m, "filing.transmit", mel("ustva-2026-03")).await;
    assert_eq!(
        (r["state"].as_str(), r["transferticket"].as_str()),
        (Some("angenommen"), Some("et-skript"))
    );
    // The by-hand way on February.
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-02").await.0, 200);
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-02", "weg": "von_hand" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.mark_as_transmitted",
        json!({ "meldung": "ustva-2026-02", "transferticket": "et-hand" }),
    )
    .await;
    let mut admin = PgConnection::connect_with(&i.db.admin).await.unwrap();
    let rows: Vec<(String, String, String, bool)> = sqlx::query_as(
        "select u.weg, e.ergebnis, u.meldung, u.freigabe_id is not null from uebermittlung u
         join uebermittlung_ergebnis e on e.uebermittlung_id = u.id order by e.erfasst_am, u.weg",
    )
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let s = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string(), true);
    assert_eq!(
        rows,
        [
            s("skript", "abgelehnt", "ustva-2026-03"),
            s("skript", "angenommen", "ustva-2026-03"),
            s("von_hand", "angenommen", "ustva-2026-02"),
        ]
    );
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(
        (l["state"].as_str(), l["release"]["state"].as_str()),
        (Some("uebermittelt"), Some("verbraucht"))
    );
    i.ende().await;
}

/// "Extern abgegeben" with values that differ: the period is locked, the difference shown per
/// Kennzahl, the warning extern_weicht_ab, a second first Übermittlung refused. The
/// Sondervorauszahlung: a quarterly filer cannot record one; a monthly filer gets it deducted in
/// December and in no other month.
#[tokio::test]
async fn slow_extern_abgegeben_and_the_sondervorauszahlung() {
    let i = start("2026-12-20T09:00:00Z", None).await;
    let (t, m) = i.gmbh("extern@example.com").await;
    i.rechnung(&t, &m, "AR-1", "2026-03-10", "erloes_inland_19", "1000.00")
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "filing.record_external",
            json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-04-09",
        "transferticket": "et-ext", "werte": { "81": "900", "83": "171.00" } }),
        )
        .await;
    assert_eq!(codes(&r), ["external_differs"]);
    let abw: Vec<_> = r["deviations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["kennzahl"].as_str().unwrap())
        .collect();
    assert_eq!(abw, ["81", "83"]);
    // Without a Transferticket another evidence is needed, and enough (kb steuerzahlungen-und-
    // vorauszahlungen.md, "Erstattung oder Zahlung zu einer außerhalb des Programms abgegebenen
    // Anmeldung").
    let mut ohne = json!({ "meldung": "ustva-2026-02", "transmitted_on": "2026-03-09", "werte": { "83": "0.00" } });
    let (st, e) = i.cmd(&t, &m, "filing.record_external", ohne.clone()).await;
    assert!(
        st == 422 && e["next_step"].as_str().unwrap().contains("Nachweis"),
        "{e}"
    );
    ohne["evidence"] = json!("Kopie der Anmeldung");
    i.ok(&t, &m, "filing.record_external", ohne).await;
    let feb = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-02" })).await;
    assert!(
        feb["versions"][0]["weg"] == "extern" && feb["versions"][0]["transferticket"].is_null(),
        "{feb}"
    );
    // #153: the filed period is erledigt in frist.list, without the consequence; April is not.
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2026 })).await;
    let lage = |k: &str| {
        let x = f["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["period"]["kennung"] == k)
            .unwrap();
        let without = x["folge"].is_null() && x["folge_ohne_zahllast"].is_null();
        (x["lage"].as_str().unwrap().to_string(), without)
    };
    assert_eq!(lage("2026-03"), ("erledigt".into(), true));
    assert_eq!(lage("2026-04"), ("abgelaufen".into(), false));
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(l["state"], "berichtigung_noetig");
    let (st, r) = i
        .cmd(
            &t,
            &m,
            "filing.record_external",
            json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-04-09",
        "transferticket": "et-ext-2", "werte": { "83": "190.00" } }),
        )
        .await;
    assert_eq!(
        (st, r["next_step"].as_str()),
        (409, Some("Berichtigung prüfen und freigeben"))
    );
    let r = i
        .rechnung(&t, &m, "AR-2", "2026-03-20", "erloes_inland_19", "10.00")
        .await;
    assert_eq!(codes(&r), ["period_already_filed"], "the period is festgeschrieben");

    let (st, r) = i
        .cmd(
            &t,
            &m,
            "filing.record_external",
            json!({ "meldung": "ustva-2026-04", "transmitted_on": "2026-12-21",
        "transferticket": "et-zukunft", "werte": { "83": "0.00" } }),
        )
        .await;
    assert_eq!(
        (st, r["code"].as_str()),
        (422, Some("validation")),
        "a day after today: {r}"
    );

    let svz = json!({ "year": 2026, "amount": "3000", "angemeldet_am": "2026-02-10" });
    let (st, r) = i.cmd(&t, &m, "sondervorauszahlung.record", svz.clone()).await;
    assert_eq!(
        (st, r["next_step"].as_str()),
        (422, Some("Dauerfristverlängerung in Steuern > Einstellungen eintragen")),
        "no Dauerfristverlängerung in the master data: {r}"
    );
    i.ok(
        &t,
        &m,
        "dauerfristverlaengerung.record_external",
        json!({ "year": 2026, "transmitted_on": "2026-02-10", "transferticket": "et-dfv", "kz38": "3000" }),
    )
    .await;
    let r = i.ok(&t, &m, "sondervorauszahlung.record", svz.clone()).await;
    assert_eq!(r["abzug_in"], "ustva-2026-12");
    for (meldung, kz39) in [("ustva-2026-11", "0"), ("ustva-2026-12", "3000.00")] {
        let l = i.q(&t, &m, "filing.get", json!({ "meldung": meldung })).await;
        assert_eq!(kz(&l, "39")["gemeldet"], kz39, "{meldung}");
    }
    let dez = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-12" })).await;
    assert_eq!(dez["result"]["gemeldet"], "-3000.00", "a refund");
    let (t2, m2) = i.gmbh_mit("quartal@example.com", "quartal").await;
    let (st, r) = i.cmd(&t2, &m2, "sondervorauszahlung.record", svz).await;
    assert_eq!((st, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ende().await;
}

/// R13, Kennzahl 38 (kb umsatzsteuer/dauerfristverlaengerung.md, "Folgen für die Software"; case
/// vw-svz-001): without an amount the Sondervorauszahlung is one eleventh of the recorded
/// Voranmeldungen of the previous year, 35.416,00 / 11 -> 3.220 by the shipped rounding; it is
/// stored, and December deducts the stored amount even when the Formulardefinition of that year
/// rounds the other way. Kz 39 stays out of the Meldungsstand from January to November.
#[tokio::test]
async fn slow_sondervorauszahlung_computed_stored_and_deducted() {
    let i = start("2028-01-05T09:00:00Z", None).await;
    // The Formulardefinition of 2027 read with the rounding switched (a Nachtrag superseding the
    // parameter, ADR 0019 fix26).
    let quelle = "url = \"https://www.gesetze-im-internet.de/ustdv_1980/__47.html\"\nabgerufen_am = 2026-12-07\n";
    let text = format!(
        "art = \"formulardefinition\"\nkennung = \"ustva_nachtrag_1\"\ngueltig_ab = 2027-01-01\ngueltig_bis = 2027-12-31\n\n[quelle]\n{quelle}\n\
         [verifikation]\nquelle = true\nzweite_ableitung = false\ngolden_tests = true\n\n\
         [[eintrag]]\nschluessel = \"sondervorauszahlung_rundung\"\ntyp = \"parameter\"\nsupersedes = true\nwert = \"abgerundet\"\n\
         verifiziert = true\nfundstelle = \"§ 47 Abs. 1 Satz 2 UStDV\"\nhinweis = \"\"\n[eintrag.quelle]\n{quelle}"
    );
    let pool = decuma_store::connect_with(i.db.app.clone()).await.unwrap();
    let neu = decuma_regelwerk::laden(
        &pool,
        &[
            decuma_regelwerk::eingebaut()
                .into_iter()
                .find(|d| d.name.ends_with("formulardefinition-ustva-2027-01-01.toml"))
                .unwrap(),
            decuma_regelwerk::Datei {
                name: "formulardefinition-ustva_nachtrag_1-2027-01-01.toml".into(),
                text,
            },
        ],
        i.clock.now(),
    )
    .await
    .unwrap();
    assert_eq!(neu, 1);
    let (t, m) = i.gmbh("svz@example.com").await;
    i.ok(
        &t,
        &m,
        "dauerfristverlaengerung.record_external",
        json!({ "year": 2027, "transmitted_on": "2027-02-10", "transferticket": "et-dfv", "kz38": "3220" }),
    )
    .await;
    let svz = json!({ "year": 2027, "angemeldet_am": "2027-02-10" });
    let (st, r) = i.cmd(&t, &m, "sondervorauszahlung.record", svz.clone()).await;
    assert_eq!(
        (st, r["code"].as_str()),
        (422, Some("validation")),
        "no Voranmeldung of 2026: {r}"
    );
    for monat in 1..=12 {
        let kz83 = if monat == 3 { "35416.00" } else { "0.00" };
        i.ok(
            &t,
            &m,
            "filing.record_external",
            json!({ "meldung": format!("ustva-2026-{monat:02}"), "transmitted_on": "2027-01-20",
                "transferticket": format!("et-{monat}"), "werte": { "83": kz83 } }),
        )
        .await;
    }
    let r = i.ok(&t, &m, "sondervorauszahlung.record", svz).await;
    assert_eq!(
        (r["amount"].as_str(), r["abzug_in"].as_str()),
        (Some("3220"), Some("ustva-2027-12"))
    );
    let dez = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2027-12" })).await;
    assert_eq!(kz(&dez, "39")["gemeldet"], "3220.00", "the stored amount, not 3219");
    assert_eq!(dez["stand"]["werte"]["39"], "3220.00");
    assert!(
        !dez["formular"]["rundung"].to_string().contains("sondervorauszahlung"),
        "the rounding of Kz 38 is never shown"
    );
    for monat in ["01", "11"] {
        let l = i
            .q(
                &t,
                &m,
                "filing.get",
                json!({ "meldung": format!("ustva-2027-{monat}") }),
            )
            .await;
        assert!(
            l["stand"]["werte"].get("39").is_none(),
            "Kz 39 empty in {monat}: {}",
            l["stand"]
        );
    }
    i.ende().await;
}

/// Audit: a natürliche Person with two Betriebe files one Meldung over both, with each Betrieb's
/// share beside the value; a Storno in a later period cancels in the period of the original
/// (its deciding day), warns that the period was filed and leaves the later period untouched;
/// the Berichtigung released after the Frist of the period carries no `frist_expired` (the
/// Frist was met by the first version; a Berichtigung is due without delay, § 153 Abs. 1 AO).
#[tokio::test]
async fn slow_two_betriebe_one_meldung_and_a_storno_across_periods() {
    let i = start("2026-04-05T09:00:00Z", None).await;
    let t = i.account("np@example.com").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person",
                "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let person = r["persons"][0].clone();
    let mut betriebe = vec![];
    for b in ["Laden", "Werkstatt"] {
        let r = i
            .ok(
                &t,
                &m,
                "betrieb.create",
                json!({ "name": b, "person_id": person, "taetigkeitsart": "gewerbebetrieb" }),
            )
            .await;
        betriebe.push(r["id"].clone());
    }
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false }),
    )
    .await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    let mut buchungen = vec![];
    for (b, text, netto) in [(&betriebe[0], "AR-L", "1000.00"), (&betriebe[1], "AR-W", "500.00")] {
        let d: Value = i
            .http
            .post(format!("{}/v1/files", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .header("content-type", "application/pdf")
            .body(format!("%PDF-1.4\n% {text}\n%%EOF\n").into_bytes())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let beleg = i
            .ok(
                &t,
                &m,
                "beleg.deliver",
                json!({ "pages": [d["hash"]], "betrieb_id": b }),
            )
            .await;
        let r = i
            .ok(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": beleg["beleg_id"], "betrieb_id": b, "paid": "bank", "belegdaten": {
                "belegart": "rechnung", "issuer": text, "belegdatum": "2026-03-10", "leistungsdatum": "2026-03-10",
                "rechnungsnummer": text, "rechnung_erhalten_am": "2026-03-10",
                "rows": [{ "category": "erloes_inland_19", "netto": netto, "steuersatz": "19" }] } }),
            )
            .await;
        buchungen.push(r["buchung_id"].clone());
    }
    let mel = json!({ "meldung": "ustva-2026-03" });
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(kz(&l, "81")["gemeldet"], "1500");
    let anteile: Vec<(Value, Value)> = kz(&l, "81")["betriebe"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["betrieb_id"].clone(), a["exakt"].clone()))
        .collect();
    assert_eq!(anteile.len(), 2, "{anteile:?}");
    assert!(
        anteile.contains(&(betriebe[0].clone(), json!("1000.00")))
            && anteile.contains(&(betriebe[1].clone(), json!("500.00")))
    );
    let (st, r) = i.freigeben(&t, &m, "ustva-2026-03").await;
    assert_eq!(st, 200, "{r}");
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-03", "weg": "von_hand" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.mark_as_transmitted",
        json!({ "meldung": "ustva-2026-03", "transferticket": "et-np-03" }),
    )
    .await;

    // After the Frist of March (10 April): the Storno of the Werkstatt invoice in April.
    i.clock.set("2026-04-20T09:00:00Z".parse().unwrap());
    let t = i.anmelden("np@example.com", PASSWORT).await;
    let r = i
        .ok(&t, &m, "buchung.storno", json!({ "buchung_id": buchungen[1] }))
        .await;
    assert_eq!(codes(&r), ["period_already_filed"], "{r}");
    let april = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    assert_eq!(
        april["without_buchungen"], true,
        "the Storno counts in March, not April"
    );
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(
        (
            l["state"].as_str(),
            l["version"].as_i64(),
            kz(&l, "81")["gemeldet"].as_str()
        ),
        (Some("berichtigung_noetig"), Some(2), Some("1000"))
    );
    assert_eq!(l["deviations"][0]["transmitted"], "1500");
    let offen: Vec<Value> = l["open_cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["case_id"].clone())
        .collect();
    let r = i
        .ok(
            &t,
            &m,
            "filing.release",
            json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"], "werte": l["stand"]["werte"],
                "checked": true, "without_cases": offen }),
        )
        .await;
    assert!(codes(&r).is_empty(), "a Berichtigung is not late: {r}");

    // A later invoice raises the tax while the Vorgang of the Storno is open: the step still
    // says that the correction is due without delay.
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% AR-L2\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let beleg = i
        .ok(
            &t,
            &m,
            "beleg.deliver",
            json!({ "pages": [d["hash"]], "betrieb_id": betriebe[0] }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": beleg["beleg_id"], "betrieb_id": betriebe[0], "paid": "bank", "belegdaten": {
        "belegart": "rechnung", "issuer": "AR-L2", "belegdatum": "2026-03-20", "leistungsdatum": "2026-03-20",
        "rechnungsnummer": "AR-L2", "rechnung_erhalten_am": "2026-03-20",
        "rows": [{ "category": "erloes_inland_19", "netto": "2000.00", "steuersatz": "19" }] } }),
    )
    .await;
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    let n = &l["next_step"];
    assert!(
        n["code"] == "vorgaenge_klaeren" && n["text"].as_str().unwrap().contains("unverzüglich"),
        "{n}"
    );
    i.ende().await;
}

/// Audit: a change of the Besteuerungsart or of the Voranmeldungszeitraum with a valid-from date
/// never recomputes a transmitted Meldung (#114); the period is listed on Steuern > Einstellungen.
#[tokio::test]
async fn slow_master_data_change_leaves_a_transmitted_meldung_alone() {
    let i = start("2026-04-05T09:00:00Z", None).await;
    let (t, m) = i.gmbh("wechsel@example.com").await;
    i.rechnung(&t, &m, "AR-1", "2026-03-10", "erloes_inland_19", "1000.00")
        .await;
    let (st, r) = i.freigeben(&t, &m, "ustva-2026-03").await;
    assert_eq!(st, 200, "{r}");
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-03", "weg": "von_hand" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.mark_as_transmitted",
        json!({ "meldung": "ustva-2026-03", "transferticket": "et-w-03" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-03-01", "besteuerungsart": "ist" }),
    )
    .await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(l["state"], "uebermittelt", "{}", l["deviations"]);
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-02-01", "voranmeldungszeitraum": "quartal" }),
    )
    .await;
    let (st, l) = i
        .post(
            "/v1/queries/filing.get",
            &t,
            Some(&m),
            json!({ "meldung": "ustva-2026-03" }),
        )
        .await;
    assert_eq!((st, l["state"].as_str()), (200, Some("uebermittelt")), "{l}");
    let e = i.q(&t, &m, "tax.settings", json!({})).await;
    assert_eq!(e["unter_altem_wert"].as_array().unwrap().len(), 2, "{e}");
    let liste = i.q(&t, &m, "filing.list", json!({})).await;
    assert!(
        liste["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["meldung"] == "ustva-2026-03" && z["state"] == "uebermittelt"),
        "{liste}"
    );

    i.ende().await;
}

/// Integration of #114: the texts of the Meldung follow the caller's language (English here, the
/// harness asks in German elsewhere); after the Übermittlung of a late period the late
/// consequence is gone and a Berichtigung reads "without delay"; the Organkreis "ja" sentence
/// covers Organgesellschaft and Organträger.
#[tokio::test]
async fn slow_texts_follow_the_language_and_a_filed_period_is_never_late() {
    let i = start("2026-12-20T09:00:00Z", None).await;
    let (t, m) = i.gmbh("en@example.com").await;
    i.rechnung(&t, &m, "AR-1", "2026-11-10", "erloes_inland_19", "1000.00")
        .await;
    let mel = json!({ "meldung": "ustva-2026-11" });
    let l = i.q_en(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(l["name"], "Voranmeldung November 2026");
    assert_eq!(l["next_step"]["code"], "freigeben");
    assert!(
        l["next_step"]["text"]
            .as_str()
            .unwrap()
            .starts_with("Ready for the Freigabe"),
        "{l}"
    );
    assert!(
        l["frist"]["folge"]
            .as_str()
            .unwrap()
            .starts_with("The Frist has passed"),
        "{l}"
    );
    // No internal verification state in the answer (ADR 0039).
    let alles = l.to_string().to_lowercase();
    for w in [
        "verifi",
        "vorläufig",
        "provisional",
        "[nicht",
        "kb ",
        "wissensbasis",
        "knowledge base",
    ] {
        assert!(!alles.contains(w), "{w}: {l}");
    }
    let liste = i.q_en(&t, &m, "filing.list", json!({})).await;
    assert!(liste["next_step"]["text"].as_str().unwrap().contains(": "), "{liste}");
    assert!(!liste.to_string().contains("Dezember") && !liste.to_string().contains("Bereit zur Freigabe"));

    let (st, r) = i.freigeben(&t, &m, "ustva-2026-11").await;
    assert_eq!((st, codes(&r)), (200, vec!["frist_expired".to_string()]), "{r}");
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-11", "weg": "von_hand" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.mark_as_transmitted",
        json!({ "meldung": "ustva-2026-11", "transferticket": "et-en-11" }),
    )
    .await;
    i.rechnung(&t, &m, "AR-2", "2026-11-20", "erloes_inland_19", "100.00")
        .await;
    let l = i.q_en(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(l["state"], "berichtigung_noetig");
    assert!(
        l["frist"]["folge"].is_null() && l["frist"]["folge_ohne_zahllast"].is_null(),
        "a filed period is not late: {}",
        l["frist"]
    );
    let text = l["next_step"]["text"].as_str().unwrap();
    assert!(text.contains("EUR 19.00") && text.contains("without delay"), "{text}");
    let liste = i.q(&t, &m, "filing.list", json!({})).await;
    let zeile = liste["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["meldung"] == "ustva-2026-11")
        .unwrap();
    assert!(zeile["frist"]["folge"].is_null(), "{zeile}");

    let (t2, m2) = i.gmbh("organ-en@example.com").await;
    i.ok(
        &t2,
        &m2,
        "organkreis.answer",
        json!({ "answer": "ja", "ab": "2026-01-01" }),
    )
    .await;
    let l = i.q_en(&t2, &m2, "filing.get", mel).await;
    let text = l["next_step"]["text"].as_str().unwrap();
    assert!(
        text.contains("Organgesellschaft") && text.contains("Organträger itself"),
        "{text}"
    );
    i.ende().await;
}

/// § 13b: Kz 67 is the deductible part of the declared tax (§ 15 Abs. 1 Satz 1 Nr. 4 UStG, kb
/// rundung-und-berechnung-voranmeldung.md). 3 x 333.33 at 19 %: Kz 46 999 (cents cut), Kz 47 190.00 on the exact sum,
/// booked Vorsteuer 189.99. Full deduction: Kz 67 reports 190.00, Zahllast 0.00, the booked sum
/// and the lines stay visible. One line not deductible: the booked Vorsteuer and the Hinweis.
#[tokio::test]
async fn slow_a_cent_between_13b_tax_and_its_vorsteuer() {
    let i = start("2026-12-05T09:00:00Z", None).await;
    let (t, m) = i.gmbh("rundung@example.com").await;
    for n in ["ER-1", "ER-2", "ER-3"] {
        i.rechnung(&t, &m, n, "2026-11-10", "software_eu", "333.33").await;
    }
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-11" })).await;
    let k67 = kz(&l, "67");
    assert_eq!(
        (
            &kz(&l, "46")["gemeldet"],
            &kz(&l, "47")["gemeldet"],
            &k67["gemeldet"],
            &k67["exakt"]
        ),
        (&json!("999"), &json!("190.00"), &json!("190.00"), &json!("189.99"))
    );
    assert_eq!(k67["buchungen"].as_array().unwrap().len(), 3);
    // Zahllast zero (the JSON decimal carries no scale for zero).
    assert!(
        matches!(l["result"]["gemeldet"].as_str(), Some("0" | "0.00")),
        "{}",
        l["result"]
    );
    let codes = |l: &Value| {
        l["notices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["code"].clone())
            .collect::<Vec<_>>()
    };
    assert!(!codes(&l).contains(&json!("rundung_13b_vorsteuer")), "{}", l["notices"]);

    for n in ["ER-4", "ER-5"] {
        i.rechnung(&t, &m, n, "2026-10-10", "software_eu", "333.33").await;
    }
    i.ok(
        &t,
        &m,
        "buchung.post",
        json!({ "date": "2026-10-10", "text": "Cloud, nicht abziehbar", "leistungsdatum": "2026-10-10",
            "eigenbeleg": { "rationale": "Rechnung fehlt", "empfaenger": "Cloud Muster SARL", "zweck": "Cloud" },
            "rows": [
                { "konto": "5923", "side": "debit", "amount": "333.33", "steuerschluessel": "RC_EU_19", "vorsteuer_abziehbar": false },
                { "konto": "1800", "side": "credit", "amount": "333.33" } ] }),
    )
    .await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-10" })).await;
    assert_eq!(
        (&kz(&l, "47")["gemeldet"], &kz(&l, "67")["gemeldet"]),
        (&json!("190.00"), &json!("126.66"))
    );
    let h = l["notices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["code"] == "rundung_13b_vorsteuer")
        .unwrap_or_else(|| panic!("{}", l["notices"]));
    let text = h["text"].as_str().unwrap();
    assert!(
        text.contains("Kennzahl 67") && text.contains("63,34 €") && !text.contains("verifiziert"),
        "{text}"
    );
    i.ende().await;
}

/// Beginn and Ende der Tätigkeit are Stammdaten of the Betrieb (domain review 2026-11-24), one
/// field for the Kleinunternehmer status and the founders' rule (§ 18 Abs. 2 Satz 4 UStG, R15):
/// a stated Beginn decides both; without one the founders' rule counts from the year of the first
/// Buchung (a Rückfrage), the Kleinunternehmer year of foundation is never guessed; an Ende in the
/// year makes the Umsatzsteuererklärung due one month after it (§ 149 Abs. 5 AO, § 18 Abs. 3 Satz 2
/// UStG; catalog fristen-rform-016) and says so in one line.
#[tokio::test]
async fn slow_the_taetigkeit_of_the_betrieb_is_one_field() {
    let i = start("2027-03-01T10:00:00Z", None).await;
    let (t, m) = i.gmbh_mit("taetigkeit@example.com", "quartal").await;
    let b = i.q(&t, &m, "mandant.get", json!({})).await["betriebe"][0]["id"].clone();
    let setzen = |beginn: Value, ende: Value| json!({ "betrieb_id": b, "start": beginn, "end": ende });
    i.rechnung(&t, &m, "AR-1", "2027-02-10", "erloes_inland_19", "100.00")
        .await;
    let pruefen = || i.ok(&t, &m, "voranmeldungszeitraum.check", json!({}));
    let ku = || i.q(&t, &m, "kleinunternehmer.status", json!({ "year": 2027 }));

    // Stated Beginn 2020: an older business; the first Buchung of 2027 does not make it a founder.
    i.ok(&t, &m, "betrieb.set_activity", setzen(json!("2020-01-01"), Value::Null))
        .await;
    assert!(pruefen().await["question_id"].is_null());
    assert_eq!(ku().await["gruendungsjahr"], false);
    i.ok(&t, &m, "betrieb.set_activity", setzen(json!("2027-02-01"), Value::Null))
        .await;
    assert_eq!(ku().await["gruendungsjahr"], true, "the same field decides the limit");
    // Without a Beginn: the founders' rule counts from the first Buchung (2027, monthly); the
    // Kleinunternehmer limit does not guess a year of foundation.
    i.ok(&t, &m, "betrieb.set_activity", setzen(Value::Null, Value::Null))
        .await;
    assert_eq!(ku().await["gruendungsjahr"], false);
    assert!(
        pruefen().await["question_id"].is_string(),
        "quarterly against the founders' rule"
    );
    // An Ende is stored and moves the Frist of the Umsatzsteuererklärung of its year.
    let r = i
        .ok(
            &t,
            &m,
            "betrieb.set_activity",
            setzen(json!("2020-01-01"), json!("2027-06-30")),
        )
        .await;
    assert_eq!(
        r["notice"],
        "Das Ende der Tätigkeit ist gespeichert; die Umsatzsteuererklärung dieses Jahres ist einen Monat danach abzugeben (Fristen)."
    );
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    let ust = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["meldungsart"] == "umsatzsteuererklaerung")
        .unwrap();
    assert_eq!(
        (&ust["due_on"], &ust["period"]["bis"]),
        (&json!("2027-07-30"), &json!("2027-06-30")),
        "{ust}"
    );
    let l = i.q(&t, &m, "mandant.get", json!({})).await;
    assert_eq!(
        (
            &l["betriebe"][0]["taetigkeit_beginn"],
            &l["betriebe"][0]["taetigkeit_ende"]
        ),
        (&json!("2020-01-01"), &json!("2027-06-30"))
    );
    assert_eq!(ku().await["gruendungsjahr"], false);
    i.ende().await;
}

/// D-274: the onboarding's "Jedes Quartal" on 24 November gave "Voranmeldung Dezember 2026". The
/// stated period holds for the calendar year (from the Tätigkeitsbeginn in it); a founder of 2026
/// stating quarterly gets one Rückfrage for 2027, and the stated period stays.
#[tokio::test]
async fn slow_the_stated_quarterly_period_gives_quarters_and_one_rueckfrage_where_the_rule_disagrees() {
    let i = start("2026-11-24T10:00:00Z", None).await;
    let t = i.account("quartal@example.com").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    // The periods of the Voranmeldung (Fristen of the Verwaltung stand beside them).
    let kennungen = |r: Value| -> Vec<String> {
        r["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["meldungsart"] == "umsatzsteuer_voranmeldung")
            .map(|f| f["period"]["kennung"].as_str().unwrap().to_string())
            .collect()
    };
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-11-24", "voranmeldungszeitraum": "quartal" }),
    )
    .await;
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2026 })).await;
    assert_eq!(kennungen(f), ["2026-Q1", "2026-Q2", "2026-Q3", "2026-Q4"]);
    // No disagreement for an older business without a stated tax.
    let r = i.ok(&t, &m, "voranmeldungszeitraum.check", json!({})).await;
    assert!(r["question_id"].is_null());

    // A business that began in May 2026: its quarters from the second, and for 2027 the law gives
    // monthly (§ 18 Abs. 2 Satz 4 UStG).
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            &t,
            None,
            json!({ "display_name": "Neu Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
        )
        .await;
    let n = r["mandant_id"].as_str().unwrap().to_string();
    i.ok(
        &t,
        &n,
        "master_data.set_from",
        json!({ "valid_from": "2026-05-10", "taetigkeit_beginn": true }),
    )
    .await;
    i.ok(
        &t,
        &n,
        "master_data.set_from",
        json!({ "valid_from": "2026-11-24", "voranmeldungszeitraum": "quartal" }),
    )
    .await;
    assert_eq!(
        kennungen(i.q(&t, &n, "frist.list", json!({ "year": 2026 })).await),
        ["2026-Q2", "2026-Q3", "2026-Q4"]
    );
    let r = i.ok(&t, &n, "voranmeldungszeitraum.check", json!({})).await;
    let rf = r["question_id"].as_str().expect("one Rückfrage for 2027").to_string();
    let r = i.ok(&t, &n, "voranmeldungszeitraum.check", json!({})).await;
    assert!(r["question_id"].is_null(), "only one");
    i.ok(
        &t,
        &n,
        "question.answer",
        json!({ "question_id": rf, "answer": "finanzamt_vierteljaehrlich" }),
    )
    .await;
    assert_eq!(
        kennungen(i.q(&t, &n, "frist.list", json!({ "year": 2027 })).await),
        ["2027-Q1", "2027-Q2", "2027-Q3", "2027-Q4"],
        "the stated period stays"
    );
    i.db.drop().await.unwrap();
}

/// attention.list on the seed (issue #226) at the Startseite's clock and in a running year: its year-end Hinweise are exactly the Hinweise of each year's closing.workbook (the running
/// year computes only its checks), and it answers within its time budget (#31).
#[tokio::test(flavor = "multi_thread")]
async fn attention_year_end_hints_match_the_workbook() {
    for uhr in ["2027-01-05T09:00:00Z", "2026-11-24T09:00:00Z"] {
        let i = seeded(uhr, None, Some("muster-gmbh")).await;
        let t = i.anmelden("erika.muster@example.com", "muster-passwort-2026").await;
        let (_, l) = i.post("/v1/queries/mandant.list", &t, None, json!({})).await;
        let m = l["rows"][0]["mandant_id"].as_str().unwrap().to_string();
        // #31: the fastest of three within the budget (about 1 s in a debug build on a busy host, 2 s
        // before #31). A debug build beside the gate's parallel run needs headroom, as in
        // reports.rs: the bound fails a regression of several times, it is not a benchmark.
        let mut ms = u128::MAX;
        let mut a = Value::Null;
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            a = i.q(&t, &m, "attention.list", json!({})).await;
            ms = ms.min(t0.elapsed().as_millis());
        }
        eprintln!("latency attention.list {uhr}: {ms} ms");
        assert!(ms < 5_000, "attention.list took {ms} ms");
        let jahr: i32 = uhr[..4].parse().unwrap();
        for j in [jahr - 1, jahr] {
            let (s, w) = i
                .post("/v1/queries/closing.workbook", &t, Some(&m), json!({ "year": j }))
                .await;
            let soll: Vec<&str> = if s == 200 {
                w["checks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|p| p["stand"] == "hinweis")
                    .map(|p| p["text"].as_str().unwrap())
                    .collect()
            } else {
                vec![]
            };
            let quelle = format!("Jahresabschluss {j}");
            let ist: Vec<&str> = a["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| x["source"].as_str() == Some(quelle.as_str()))
                .map(|x| x["text"].as_str().unwrap())
                .collect();
            eprintln!("{uhr} {j}: {} Hinweise", soll.len());
            assert_eq!(ist, soll, "{uhr} {j}: {w}");
        }
        i.db.drop().await.unwrap();
    }
}

/// What needs attention (attention.list): the Meldungen of ended periods by their Frist, overdue
/// first, each naming its next Command; the Freigabe marked as a person's with the reason; then the
/// queues (a Beleg not booked). Read with an API-Schlüssel, as an agent does.
#[tokio::test(flavor = "multi_thread")]
async fn slow_attention_ranks_by_urgency_and_names_the_next_command() {
    let i = start("2026-04-02T09:00:00Z", None).await;
    let (t, m) = i.gmbh("attention@example.com").await;
    i.rechnung(&t, &m, "AR-1", "2026-03-10", "erloes_inland_19", "1000.00")
        .await;
    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body("%PDF-1.4\n% ER-1\n%%EOF\n".as_bytes().to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let a = i.q(&key, &m, "attention.list", json!({})).await;
    let items = a["items"].as_array().unwrap();
    // The GmbH has no Vorauszahlungsbescheid: its hints lead to the payment plan (vw-zahl-018).
    assert!(
        items
            .iter()
            .filter(|x| x["reference"]
                .as_str()
                .is_some_and(|r| r.starts_with("vorauszahlungsbescheid-")))
            .all(|x| x["next_command"] == "tax_payment.plan"),
        "{a}"
    );
    let items: Vec<&Value> = items
        .iter()
        .filter(|x| {
            !x["reference"]
                .as_str()
                .is_some_and(|r| r.starts_with("vorauszahlungsbescheid-"))
        })
        .collect();
    let was: Vec<(&str, &str, &str, bool)> = items
        .iter()
        .map(|x| {
            (
                x["kind"].as_str().unwrap(),
                x["reference"].as_str().unwrap_or(""),
                x["next_command"].as_str().unwrap(),
                x["overdue"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        &was[..4],
        [
            ("release", "ustva-2026-01", "filing.release", true),
            ("release", "ustva-2026-02", "filing.release", true),
            ("release", "ustva-2026-03", "filing.release", false),
            ("beleg", "", "inbox.list", false),
        ],
        "{a}"
    );
    assert!(
        items[0]["person_reason"].as_str().unwrap().contains("Hash") && items[0]["needs_person"] == true,
        "{a}"
    );
    assert_eq!(
        (items[2]["amount"].as_str(), items[3]["count"].as_i64()),
        (Some("190.00"), Some(1)),
        "{a}"
    );
    assert!(was[4..].iter().all(|w| w.0 == "notice"), "{a}");
    // A wider horizon adds the Voranmeldung of the running month as an upcoming Frist, nothing to do yet.
    let b = i.q(&key, &m, "attention.list", json!({ "horizon_days": 60 })).await;
    let april = b["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["reference"] == "ustva-2026-04")
        .unwrap();
    assert_eq!(
        (april["kind"].as_str(), april["due_on"].as_str()),
        (Some("frist"), Some("2026-05-11")),
        "{b}"
    );
    i.ende().await;
}

/// A Command only a person runs (the year lock, ADR 0042) or only the installation runs is no tool
/// of a program: neither in MCP tools/list nor in access.commands; the dry run answers needs_human.
#[tokio::test(flavor = "multi_thread")]
async fn a_person_or_installation_only_command_is_no_tool_of_a_program() {
    let i = start("2026-04-02T09:00:00Z", None).await;
    let (t, m) = i.gmbh("nurmensch@example.com").await;
    let (_, k) = i
        .cmd(&t, &m, "api_key.create", json!({ "name": "Agent", "approval_classes": ["ledger_write", "filing", "money", "external_communication"] }))
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let names = |v: Value| -> Vec<String> { serde_json::from_value(v).unwrap() };
    let programm = names(i.q(&key, &m, "access.commands", json!({})).await);
    let mensch = names(i.q(&t, &m, "access.commands", json!({})).await);
    for n in [
        "year.festschreiben",
        "year.start_amendment",
        "year.complete_amendment",
        "case.propose_category",
        "recurring_invoice.execute",
    ] {
        assert!(!programm.contains(&n.to_string()), "{n} offered to a key");
    }
    assert!(programm.contains(&"buchung.record".to_string()));
    assert!(
        mensch.contains(&"year.festschreiben".to_string()) && !mensch.contains(&"case.propose_category".to_string())
    );
    let registry = decuma_server::registry("").unwrap();
    let client = Client::new(&i.url, Some(key.clone()), None);
    let tools = decuma_mcp::handle(
        &registry,
        &client,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await
    .unwrap();
    let tools = tools["result"]["tools"].to_string();
    assert!(
        !tools.contains("year_festschreiben")
            && !tools.contains("kategorie_vorschlagen")
            && tools.contains("buchung_record")
    );
    let r = i
        .q(
            &key,
            &m,
            "command.check",
            json!({ "command": "year.festschreiben", "payload": { "year": 2025 }, "rationale": "Jahr abschließen" }),
        )
        .await;
    assert_eq!(
        (r["result"].as_str(), r["code"].as_str()),
        (Some("braucht_menschen"), Some("needs_human")),
        "{r}"
    );
    i.ende().await;
}

/// A check that opens after the Freigabe (an Istversteuerer names a payment provider) changes no value:
/// the Übermittlung waits for it as the Freigabe does; a ticket of a return already sent is recorded.
#[tokio::test]
async fn slow_a_check_opened_after_the_freigabe_holds_the_transmission() {
    let i = start("2026-05-04T10:00:00Z", None).await;
    let (t, m) = i.gmbh("pruefung-danach@example.org").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "ist" }),
    )
    .await;
    i.rechnung(&t, &m, "R-1", "2026-04-10", "erloes_inland_19", "100.00")
        .await;
    let (s, r) = i.freigeben(&t, &m, "ustva-2026-04").await;
    assert_eq!(s, 200, "{r}");
    let mut p = i
        .ok(
            &t,
            &m,
            "payment_provider.create",
            json!({ "name": "Muster Pay", "seat": "inland" }),
        )
        .await;
    let transmit = json!({ "meldung": "ustva-2026-04", "weg": "von_hand" });
    let (s, e) = i.cmd(&t, &m, "filing.transmit", transmit.clone()).await;
    assert_eq!(s, 409, "{e}");
    assert!(e["detail"].as_str().unwrap().contains("Muster Pay"), "{e}");
    p = p["payment_provider_id"].take();
    let confirm = json!({ "payment_provider_id": p, "first_day": "2026-04-01", "last_day": "2026-04-30" });
    i.ok(&t, &m, "payment_provider.confirm_payments", confirm).await;
    i.ok(&t, &m, "filing.transmit", transmit).await;
    i.ok(
        &t,
        &m,
        "payment_provider.create",
        json!({ "name": "Zweiter Dienst", "seat": "inland" }),
    )
    .await;
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "filing.mark_as_transmitted",
            json!({ "meldung": "ustva-2026-04", "transferticket": "MUSTER-TICKET" }),
        )
        .await;
    // The return is sent by then: its ticket is recorded, with a warning.
    assert_eq!(s, 200, "{e}");
    assert!(codes(&e).iter().any(|c| c == "check_open_since"), "{e}");
    i.ende().await;
}

// ---------- the way eric (ADR 0055) ----------

use decuma_ports::eric::{Answer, Fake, Mode, Outcome, Seen};

/// The instance with the flag `eric` and the fake worker.
async fn mit_eric() -> (I, Arc<Fake>) {
    let mut i = start("2026-04-02T09:00:00Z", None).await;
    i.app.exec.registry = Arc::new(decuma_server::registry("eric").unwrap());
    let (app, fake) = i.app.clone().mit_eric_fake();
    i.url = common::serve(&app).await;
    i.app = app;
    (i, fake)
}

impl I {
    /// A GmbH with a 13-digit Steuernummer and a Voranmeldung for March.
    async fn eric_gmbh(&self, email: &str) -> (String, String) {
        let (t, m) = self.gmbh(email).await;
        let nr = format!("{}{}", "9181", "081508155");
        self.ok(
            &t,
            &m,
            "master_data.set",
            json!({ "steuernummer": nr, "street": "Musterstrasse 1", "postal_code": "12345", "city": "Musterstadt" }),
        )
        .await;
        self.rechnung(&t, &m, "AR-1", "2026-03-10", "erloes_inland_19", "1000.00")
            .await;
        (t, m)
    }
    async fn zertifikat(&self, t: &str, m: &str) -> Value {
        self.ok(t, m, "elster.certificate_set", zertifikat()).await
    }
    async fn eric(&self, t: &str, m: &str) -> (u16, Value) {
        self.cmd(
            t,
            m,
            "filing.transmit",
            json!({ "meldung": "ustva-2026-03", "weg": "eric" }),
        )
        .await
    }
    async fn zustand(&self, t: &str, m: &str) -> String {
        let l = self.q(t, m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
        l["state"].as_str().unwrap().into()
    }
}

/// A synthetic file of the outer shape of a PKCS#12 container, with a recognisable content.
fn zertifikat() -> Value {
    use base64::Engine;
    let mut p12 = vec![0x30, 0x82, 0x01, 0x00];
    p12.extend(b"geheimes-zertifikat".iter().cycle().take(256));
    json!({ "content": base64::engine::general_purpose::STANDARD.encode(p12), "pin": "pin-48151623",
        "password": PASSWORT, "notice_acknowledged": true })
}

fn gesendet(f: &Fake) -> Vec<(Mode, String)> {
    let s = f.seen.lock().unwrap();
    s.iter()
        .filter_map(|s| match s {
            Seen::Send(m, d) => Some((*m, d.xml.clone())),
            _ => None,
        })
        .collect()
}

/// The embedding build decides at run time whether a Mandant may use the way `eric` now (a feature flag
/// switched off, a Tarif): a refusal of its guard stops the transmission before anything begins, also
/// with a certificate stored earlier, and the way says so; without a guard nothing changes.
#[tokio::test]
async fn a_guard_of_the_build_refuses_the_way_eric_at_run_time() {
    struct NotNow;
    impl decuma_meldung::eric::EricAllowed for NotNow {
        fn refusal<'a>(
            &'a self,
            _: &'a mut decuma_commands::Ctx,
        ) -> decuma_commands::BoxFuture<'a, Result<Option<decuma_commands::Error>, decuma_commands::Error>> {
            Box::pin(async {
                Ok(Some(
                    decuma_commands::Error::new(Code::Conflict, "not open for this Mandant now")
                        .de("not open for this Mandant now"),
                ))
            })
        }
    }
    let (mut i, fake) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-guard@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    i.app.exec.services = Arc::new(
        (*i.app.exec.services)
            .clone()
            .with(decuma_meldung::eric::EricGuard(Arc::new(NotNow))),
    );
    i.url = common::serve(&i.app).await;
    let (s, r) = i.eric(&t, &m).await;
    assert_eq!(s, 409, "{r}");
    assert!(
        r["detail"].as_str().unwrap().contains("not open for this Mandant now"),
        "{r}"
    );
    assert!(gesendet(&fake).is_empty(), "nothing was sent");
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert!(
        l.to_string().contains("not open for this Mandant now"),
        "the way says so: {l}"
    );
    i.ende().await;
}

/// #3: no secret in any table, answer or export; a person with her password only; per Mandant;
/// removal leaves nothing.
#[tokio::test]
async fn the_elster_certificate_is_write_only() {
    let (i, _) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-zert@example.com").await;
    let mut alle = String::new();
    let mut falsch = zertifikat();
    falsch["password"] = json!("ein falsches Passwort!");
    let (s, r) = i.cmd(&t, &m, "elster.certificate_set", falsch).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
    for (feld, wert) in [
        ("pin", json!(48151623)),
        ("notice_acknowledged", json!(false)),
        ("content", json!("AAAA")),
    ] {
        let mut x = zertifikat();
        x[feld] = wert;
        let (s, r) = i.cmd(&t, &m, "elster.certificate_set", x).await;
        assert_eq!(s, 422, "{feld}: {r}");
        alle += &r.to_string();
    }
    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing", "ledger_write", "administration"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    for (name, p) in [
        ("elster.certificate_set", zertifikat()),
        ("elster.certificate_remove", json!({ "password": PASSWORT })),
    ] {
        let (s, r) = i.post(&format!("/v1/commands/{name}"), &key, None, p).await;
        assert_eq!(s, 403, "{name}: {r}");
        alle += &r.to_string();
    }
    let mit_schluessel = |p: Value| {
        i.http
            .post(format!("{}/v1/commands/elster.certificate_set", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .header("idempotency-key", "k-1")
            .json(&json!({ "payload": p }))
            .send()
    };
    for _ in 0..2 {
        assert_eq!(mit_schluessel(zertifikat()).await.unwrap().status(), 200);
    }
    let mut andere = zertifikat();
    andere["pin"] = json!("pin-anders");
    assert_eq!(mit_schluessel(andere).await.unwrap().status(), 409, "another payload");
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    let h: Vec<u8> = sqlx::query_scalar("select payload_hash from command_log where idempotency_key = 'k-1'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    use sha2::Digest;
    let mut plain = b"k-1\0".to_vec();
    plain.extend(serde_jcs::to_vec(&zertifikat()).unwrap());
    assert_ne!(
        h,
        sha2::Sha256::digest(&plain).to_vec(),
        "no unkeyed hash of the PIN and the password"
    );
    alle += &i.zertifikat(&t, &m).await.to_string();
    let st = i.q(&t, &m, "elster.status", json!({})).await;
    assert_eq!(
        (st["mode"].as_str(), st["certificate"]["uses"].as_i64()),
        (Some("test"), Some(0)),
        "{st}"
    );
    alle += &st.to_string();
    let (_, m2) = i.eric_gmbh("eric-zert2@example.com").await;
    let t2 = i.anmelden("eric-zert2@example.com", PASSWORT).await;
    assert_eq!(
        i.q(&t2, &m2, "elster.status", json!({})).await["certificate"],
        Value::Null
    );
    // Every row of every table as text, bytes as text too.
    let tabellen: Vec<String> = sqlx::query_scalar("select tablename::text from pg_tables where schemaname = 'public'")
        .fetch_all(&mut db)
        .await
        .unwrap();
    for tab in tabellen {
        let z: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select x::text from {tab} x")))
            .fetch_all(&mut db)
            .await
            .unwrap();
        alle += &z.join("\n");
    }
    let voll = zertifikat();
    let b64 = voll["content"].as_str().unwrap();
    for geheim in [
        "48151623",
        &b64[40..80],
        "geheimes-zertifikat",
        &hex::encode("geheimes-zertifikat"),
        &hex::encode("48151623"),
    ] {
        assert!(!alle.contains(geheim), "{geheim} found");
    }
    let n = "select count(*) from secret where kind like 'elster%'";
    let da: i64 = sqlx::query_scalar(n).fetch_one(&mut db).await.unwrap();
    assert_eq!(da, 2);
    i.ok(&t, &m, "elster.certificate_remove", json!({ "password": PASSWORT }))
        .await;
    let da: i64 = sqlx::query_scalar(n).fetch_one(&mut db).await.unwrap();
    assert_eq!(da, 0);
    i.ende().await;
}

/// A test installation sends with the Testmerker and files nothing; a Freigabe carries one accepted
/// attempt; without certificate, Freigabe or after a refusal of the official check nothing is sent.
#[tokio::test]
async fn a_test_transmission_files_nothing() {
    let (i, fake) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-test@example.com").await;
    assert_eq!(i.eric(&t, &m).await.0, 409, "no Freigabe");
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    assert_eq!(i.eric(&t, &m).await.0, 409, "no certificate");
    i.zertifikat(&t, &m).await;
    fake.verdicts
        .lock()
        .unwrap()
        .push(Answer::with(Outcome::Invalid, "110085064", "Kz83"));
    let (s, r) = i.eric(&t, &m).await;
    assert!(s == 409 && r["detail"].as_str().unwrap().contains("110085064"), "{r}");
    assert!(gesendet(&fake).is_empty());
    let p = json!({ "payload": { "meldung": "ustva-2026-03", "weg": "eric" }, "dry_run": true });
    let r = i
        .http
        .post(format!("{}/v1/commands/filing.transmit", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .json(&p)
        .send();
    assert_eq!(r.await.unwrap().status(), 200);
    assert!(gesendet(&fake).is_empty(), "a dry run sends nothing");
    let (s, r) = i.eric(&t, &m).await;
    assert_eq!((s, r["state"].as_str()), (200, Some("test_accepted")), "{r}");
    let g = gesendet(&fake);
    assert_eq!(g.len(), 1);
    assert!(g[0].0 == Mode::Test && g[0].1.contains("<Testmerker>700000004</Testmerker>"));
    assert!(g[0].1.contains("<Kz81>1000</Kz81>") && g[0].1.contains("<HerstellerID>00000</HerstellerID>"));
    assert_eq!(i.zustand(&t, &m).await, "freigegeben");
    for live in [false, true] {
        fake.live.store(live, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(i.eric(&t, &m).await.0, 409, "the Freigabe carried one");
    }
    assert_eq!(gesendet(&fake).len(), 1);
    assert_eq!(i.q(&t, &m, "elster.status", json!({})).await["certificate"]["uses"], 1);
    i.ende().await;
}

/// Live: a rejection keeps the Freigabe; an unknown outcome blocks every way until a person says
/// what happened; an acceptance files with Transferticket and protocol, once.
#[tokio::test]
async fn slow_live_outcomes_of_the_way_eric() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-live@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    fake.answers.lock().unwrap().extend([
        Answer::with(Outcome::Rejected, "371015213", "nicht zugeordnet"),
        Answer::with(Outcome::Unknown, "610101283", "Zeitüberschreitung"),
    ]);
    let (_, r) = i.eric(&t, &m).await;
    assert!(
        r["state"] == "abgelehnt" && r["reason"].as_str().unwrap().contains("371015213"),
        "{r}"
    );
    assert_eq!(i.zustand(&t, &m).await, "freigegeben");
    let (_, r) = i.eric(&t, &m).await;
    assert_eq!(r["state"], "unknown", "{r}");
    let hand = json!({ "meldung": "ustva-2026-03", "weg": "von_hand" });
    assert_eq!(i.eric(&t, &m).await.0, 409, "never resent");
    assert_eq!(i.cmd(&t, &m, "filing.transmit", hand).await.0, 409, "by hand neither");
    assert_eq!(gesendet(&fake).len(), 2);
    let l = i
        .q(&t, &m, "filing.attempts", json!({ "meldung": "ustva-2026-03" }))
        .await;
    let offen: Vec<&Value> = l["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["outcome"] == "unknown")
        .collect();
    assert_eq!(offen.len(), 1, "{l}");
    let a = offen[0]["attempt_id"].clone();
    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing"] }),
        )
        .await;
    let p = json!({ "meldung": "ustva-2026-03", "attempt_id": a, "arrived": false });
    let (s, r) = i.cmd(&t, &m, "filing.resolve_attempt", p.clone()).await;
    assert_eq!(s, 409, "a worker the server cannot kill may still run: {r}");
    i.clock.set("2026-04-02T09:11:00Z".parse().unwrap());
    let (s, _) = i
        .post(
            "/v1/commands/filing.resolve_attempt",
            k["token"].as_str().unwrap(),
            None,
            p.clone(),
        )
        .await;
    assert_eq!(s, 403, "a person only");
    i.ok(&t, &m, "filing.resolve_attempt", p.clone()).await;
    assert_eq!(i.cmd(&t, &m, "filing.resolve_attempt", p).await.0, 409, "once");
    let (_, r) = i.eric(&t, &m).await;
    assert_eq!(r["state"], "angenommen", "{r}");
    let g = gesendet(&fake);
    assert!(g.len() == 3 && !g[2].1.contains("Testmerker"));
    assert_eq!(i.zustand(&t, &m).await, "uebermittelt");
    assert_eq!(i.eric(&t, &m).await.0, 409, "one accepted version");
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    let pdf: Vec<u8> =
        sqlx::query_scalar("select protokoll_datei from uebermittlung_ergebnis where ergebnis = 'angenommen'")
            .fetch_one(&mut db)
            .await
            .unwrap();
    assert_eq!(pdf, b"%PDF-fake");
    i.ende().await;
}

/// The Command that sent did not get to its end: without an answer the outcome is unknown and a
/// person records the arrival (with the state that was sent); with one the next call takes it over.
/// Nothing is sent twice. A Freigabe that is not a person's is not enough.
#[tokio::test]
async fn slow_an_attempt_outlives_its_command() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    for answered in [true, false] {
        let (t, m) = i.eric_gmbh(&format!("eric-weg-{answered}@example.com")).await;
        i.zertifikat(&t, &m).await;
        assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
        let id = Uuid::new_v4();
        let m_id: Uuid = m.parse().unwrap();
        sqlx::query(
            "insert into eric_attempt (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, hash, mode, dataset_sha256,
               certificate_id, actor, started_at, attempt_no)
             select f.mandant_id, $1, f.meldung, 'umsatzsteuer_voranmeldung', '2026-03-01', '2026-03-31', f.version, f.id, f.hash, 'live', f.hash, $1, f.actor,
               '2026-04-02T08:00:00Z', 1 from meldung_freigabe f where f.mandant_id = $2",
        )
        .bind(id)
        .bind(m_id)
        .execute(&mut db)
        .await
        .unwrap();
        if answered {
            sqlx::query(
                "insert into eric_attempt_result (mandant_id, attempt_id, outcome, transferticket, protocol, at)
                 values ($1, $2, 'accepted', 'et-frueher', '{}', now())",
            )
            .bind(m_id)
            .bind(id)
            .execute(&mut db)
            .await
            .unwrap();
            let (_, r) = i.eric(&t, &m).await;
            assert_eq!(
                (r["state"].as_str(), r["transferticket"].as_str()),
                (Some("angenommen"), Some("et-frueher")),
                "{r}"
            );
        } else {
            assert_eq!(i.eric(&t, &m).await.0, 409);
            // A value changes meanwhile: the arrival still records what was sent.
            i.rechnung(&t, &m, "AR-2", "2026-03-11", "erloes_inland_19", "500.00")
                .await;
            let p = json!({ "meldung": "ustva-2026-03", "attempt_id": id, "arrived": true, "transferticket": "et-spaeter" });
            i.ok(&t, &m, "filing.resolve_attempt", p).await;
            let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
            assert_eq!(l["versions"][0]["transferticket"], "et-spaeter", "{l}");
        }
    }
    assert!(gesendet(&fake).is_empty(), "nothing was sent again");
    let (t, m) = i.eric_gmbh("eric-regel@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    sqlx::query("alter table meldung_freigabe disable trigger user")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("update meldung_freigabe set actor = '{\"kind\":\"agent\"}' where mandant_id = $1")
        .bind(m.parse::<Uuid>().unwrap())
        .execute(&mut db)
        .await
        .unwrap();
    assert_eq!(i.eric(&t, &m).await.0, 409);
    assert!(gesendet(&fake).is_empty());
    i.ende().await;
}

/// The probes of the review: a caller who hangs up, at any moment and while the certificate is in
/// use, never leads to a second transmission.
#[tokio::test]
async fn a_caller_who_hangs_up_is_never_sent_twice() {
    use sha2::Digest;
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    *fake.delay.lock().unwrap() = std::time::Duration::from_millis(700);
    let voll = zertifikat();
    let p12 = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        voll["content"].as_str().unwrap(),
    )
    .unwrap();
    let schloss = format!("elster_certificate:{}", hex::encode(sha2::Sha256::digest(p12)));
    let mut db = PgConnection::connect_with(&i.db.app).await.unwrap();
    for (n, ms) in [2u64, 200, 900].into_iter().enumerate() {
        let (t, m) = i.eric_gmbh(&format!("eric-auf-{n}@example.com")).await;
        i.zertifikat(&t, &m).await;
        assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
        let vorher = gesendet(&fake).len();
        // The certificate is in use elsewhere for the first second.
        let halten = n % 2 == 0;
        if halten {
            sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
                .bind(&schloss)
                .execute(&mut db)
                .await
                .unwrap();
        }
        let aufgelegt = tokio::time::timeout(std::time::Duration::from_millis(ms), i.eric(&t, &m)).await;
        let zweiter = tokio::spawn({
            let (http, url, t, m) = (i.http.clone(), i.url.clone(), t.clone(), m.clone());
            async move {
                let p = json!({ "payload": { "meldung": "ustva-2026-03", "weg": "eric" } });
                let r = http
                    .post(format!("{url}/v1/commands/filing.transmit"))
                    .bearer_auth(t)
                    .header("decuma-mandant", m);
                r.json(&p).send().await.unwrap().status().as_u16()
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        if halten {
            sqlx::query("select pg_advisory_unlock(hashtextextended($1, 0))")
                .bind(&schloss)
                .execute(&mut db)
                .await
                .unwrap();
        }
        let st = zweiter.await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let sent = gesendet(&fake).len() - vorher;
        assert!(
            sent <= 1,
            "{ms} ms: sent {sent} times ({}, then {st})",
            aufgelegt.is_err()
        );
        // A further call takes the acceptance over, or says that it is not known.
        let (st, r) = i.eric(&t, &m).await;
        assert!(st == 409 || r["state"] == "angenommen", "{ms}: {r}");
        assert_eq!(
            gesendet(&fake).len() - vorher,
            sent.max(usize::from(r["state"] == "angenommen")),
            "{ms}"
        );
    }
    i.ende().await;
}

/// A transmission that waits for the certificate sends nothing once a person recorded what happened,
/// and nobody records it while it can still run.
#[tokio::test]
async fn a_resolved_attempt_is_not_sent() {
    use sha2::Digest;
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-warten@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let p12 = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        zertifikat()["content"].as_str().unwrap(),
    )
    .unwrap();
    let mut other = PgConnection::connect_with(&i.db.app).await.unwrap();
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(format!("elster_certificate:{}", hex::encode(sha2::Sha256::digest(p12))))
        .execute(&mut other)
        .await
        .unwrap();
    let person = async {
        let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
        // The intent is there before anything waits for the certificate.
        let mut begun = None::<Uuid>;
        for _ in 0..250 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let a = sqlx::query_scalar("select id from eric_attempt").fetch_optional(&mut db);
            begun = a.await.unwrap();
            if begun.is_some() {
                break;
            }
        }
        assert!(begun.is_some(), "no intent while the transmission waits");
        sqlx::query(
            "insert into eric_attempt_resolution (mandant_id, attempt_id, outcome, actor, at)
             select mandant_id, id, 'not_arrived', '{}', now() from eric_attempt",
        )
        .execute(&mut db)
        .await
        .unwrap();
        other.close().await.unwrap();
    };
    let ((s, r), ()) = tokio::join!(i.eric(&t, &m), person);
    assert_eq!((s, r["state"].as_str()), (200, Some("abgelehnt")), "{r}");
    assert!(gesendet(&fake).is_empty(), "a resolved attempt was sent");
    // Without a result and started a moment ago: it may still run.
    let id = Uuid::new_v4();
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    sqlx::query(
        "insert into eric_attempt (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, hash, mode, dataset_sha256,
           certificate_id, actor, started_at, attempt_no)
         select mandant_id, $1, meldung, meldungsart, von, bis, version, freigabe_id, hash, mode, dataset_sha256, certificate_id, actor,
           '2026-04-02T08:55:00Z', 2 from eric_attempt",
    )
    .bind(id)
    .execute(&mut db)
    .await
    .unwrap();
    let p = json!({ "meldung": "ustva-2026-03", "attempt_id": id, "arrived": false });
    let (s, r) = i.cmd(&t, &m, "filing.resolve_attempt", p).await;
    assert_eq!(s, 409, "{r}");
    i.ende().await;
}

/// An accepted transmission nobody recorded stands in the way of every way, also after a value
/// changed and a new Freigabe was given: it is recorded with the state that was sent, once.
#[tokio::test]
async fn an_accepted_attempt_is_settled_before_anything_else() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    for (n, weg) in ["eric", "von_hand"].into_iter().enumerate() {
        let (t, m) = i.eric_gmbh(&format!("eric-uebernahme-{n}@example.com")).await;
        i.zertifikat(&t, &m).await;
        assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
        let (id, m_id) = (Uuid::new_v4(), m.parse::<Uuid>().unwrap());
        sqlx::query(
            "insert into eric_attempt (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, hash, mode, dataset_sha256,
               certificate_id, actor, started_at, attempt_no)
             select f.mandant_id, $1, f.meldung, 'umsatzsteuer_voranmeldung', '2026-03-01', '2026-03-31', f.version, f.id, f.hash, 'live', f.hash, $1, f.actor,
               '2026-04-02T08:00:00Z', 1 from meldung_freigabe f where f.mandant_id = $2",
        )
        .bind(id)
        .bind(m_id)
        .execute(&mut db)
        .await
        .unwrap();
        // A person said it did not arrive; the server's acceptance, written later, still wins.
        sqlx::query("insert into eric_attempt_resolution (mandant_id, attempt_id, outcome, actor, at) values ($1, $2, 'not_arrived', '{}', now())")
            .bind(m_id)
            .bind(id)
            .execute(&mut db)
            .await
            .unwrap();
        sqlx::query(
            "insert into eric_attempt_result (mandant_id, attempt_id, outcome, transferticket, protocol, at)
             values ($1, $2, 'accepted', 'et-frueher', '{}', now())",
        )
        .bind(m_id)
        .bind(id)
        .execute(&mut db)
        .await
        .unwrap();
        i.rechnung(&t, &m, "AR-2", "2026-03-12", "erloes_inland_19", "500.00")
            .await;
        assert_eq!(
            i.freigeben(&t, &m, "ustva-2026-03").await.0,
            200,
            "a new Freigabe of other values"
        );
        let p = json!({ "meldung": "ustva-2026-03", "transferticket": "et-hand" });
        assert_eq!(i.cmd(&t, &m, "filing.mark_as_transmitted", p).await.0, 409);
        let p = json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-04-01", "transferticket": "et-x", "werte": { "83": "0.00" } });
        assert_eq!(i.cmd(&t, &m, "filing.record_external", p).await.0, 409);
        let r = i
            .ok(
                &t,
                &m,
                "filing.transmit",
                json!({ "meldung": "ustva-2026-03", "weg": weg }),
            )
            .await;
        assert_eq!(
            (r["state"].as_str(), r["transferticket"].as_str()),
            (Some("angenommen"), Some("et-frueher")),
            "{weg}: {r}"
        );
        let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
        assert_eq!(l["versions"].as_array().unwrap().len(), 1, "{l}");
        assert_eq!(
            l["state"], "berichtigung_noetig",
            "the new value follows as a Berichtigung"
        );
        let kz81: String = sqlx::query_scalar("select stand->'werte'->>'81' from uebermittlung where mandant_id = $1")
            .bind(m_id)
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(kz81, "1000", "the state that was sent");
    }
    assert!(gesendet(&fake).is_empty(), "nothing was sent");
    i.ende().await;
}

/// By hand and directly exclude each other until a person says so; live a person starts it; name,
/// address, Steuernummer and Finanzamt are shown, released and sent.
#[tokio::test]
async fn slow_the_way_eric_is_a_persons_and_declares_what_was_released() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-mensch@example.com").await;
    i.zertifikat(&t, &m).await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    let d = &l["stand"]["declarant"];
    assert!(
        d["name"] == "Muster GmbH" && d["recipient"]["number"] == "9181" && d["city"] == "Musterstadt",
        "{d}"
    );
    assert!(d["recipient"]["name"].is_string() && d["steuernummer"].as_str().unwrap().len() == 13);
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    i.ok(&t, &m, "master_data.set", json!({ "city": "Beispielstadt" }))
        .await;
    i.clock.set("2026-04-02T09:01:00Z".parse().unwrap());
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(l["release"]["state"], "verfallen", "another address is another release");
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing"] }),
        )
        .await;
    let p = json!({ "meldung": "ustva-2026-03", "weg": "eric" });
    let (s, r) = i
        .post("/v1/commands/filing.transmit", k["token"].as_str().unwrap(), None, p)
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-03", "weg": "von_hand" }),
    )
    .await;
    assert_eq!(i.eric(&t, &m).await.0, 409, "the input sheet is open");
    assert!(gesendet(&fake).is_empty());
    let r = i
        .ok(
            &t,
            &m,
            "filing.transmit",
            json!({ "meldung": "ustva-2026-03", "weg": "eric", "not_filed_by_hand": true }),
        )
        .await;
    assert_eq!(r["state"], "angenommen", "{r}");
    assert!(gesendet(&fake)[0].1.contains("<Ort>Beispielstadt</Ort>"));
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    let more: i32 = sqlx::query_scalar("select jsonb_array_length(protocol->'more_files') from eric_attempt_result")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(more, 1, "a second file is kept apart");
    i.ende().await;
}

/// Names entered today reach the period being filed (the first one counts for every period, a later one
/// from its day); a name that does not fit is said before the Freigabe and refused in German before a
/// data set is written; a character ELSTER does not take is refused with a spelling to confirm; the
/// short name fills the fields too short for the registered name and can be taken back.
#[tokio::test]
async fn slow_the_registered_name_declares_and_the_short_name_fills_short_fields() {
    let (i, fake) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-name@example.com").await;
    i.zertifikat(&t, &m).await;
    let lang = "Muster Beteiligungs- und Verwaltungsgesellschaft für Handel und Dienste mbH";
    let ab = |v: &str, k: &str, w: &str| json!({ "valid_from": v, k: w });
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "master_data.set_from",
            ab("2026-04-02", "short_name", &"x".repeat(46)),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "master_data.set_from",
            ab("2026-04-02", "legal_name", "Muster’s Handel GmbH"),
        )
        .await;
    assert!(
        s == 422 && r["retry_payload"]["legal_name"] == "Muster's Handel GmbH",
        "a spelling to confirm: {r}"
    );
    // Entered today, the first name counts for March; a later one only from its day.
    i.ok(&t, &m, "master_data.set_from", ab("2026-04-02", "legal_name", lang))
        .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        ab("2026-05-01", "legal_name", "Muster Neu GmbH"),
    )
    .await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    let d = &l["stand"]["declarant"];
    assert!(
        d["name"] == lang && d.get("short_name").is_none(),
        "the name for March: {d}"
    );
    assert!(
        l["warnings"].to_string().contains("declarant_name"),
        "said before the Freigabe: {l}"
    );
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let (s, r) = i.eric(&t, &m).await;
    let detail = r["detail"].as_str().unwrap_or_default();
    assert!(
        s == 409 && detail.contains("Kurzname") && !detail.contains("short name"),
        "{r}"
    );
    assert!(gesendet(&fake).is_empty());
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        ab("2026-04-02", "short_name", " Muster Beteiligungs GmbH "),
    )
    .await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(
        l["release"]["state"], "verfallen",
        "the short name is released with the values"
    );
    assert_eq!(l["stand"]["declarant"]["short_name"], "Muster Beteiligungs GmbH");
    assert!(!l["warnings"].to_string().contains("declarant_name"), "{l}");
    i.clock.set("2026-04-02T09:01:00Z".parse().unwrap());
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let r = i
        .ok(
            &t,
            &m,
            "filing.transmit",
            json!({ "meldung": "ustva-2026-03", "weg": "eric" }),
        )
        .await;
    assert_eq!(r["state"], "test_accepted", "{r}");
    let x = &gesendet(&fake)[0].1;
    assert!(
        x.contains("<Bezeichnung>Muster Beteiligungs GmbH</Bezeichnung>")
            && x.contains("<DatenLieferant><Name>Muster Beteiligungs GmbH</Name>")
            && x.contains(&format!("<DatenLieferant>{lang}</DatenLieferant>")),
        "the Firma wherever it fits: {x}"
    );
    i.ok(&t, &m, "master_data.set_from", ab("2026-06-01", "short_name", ""))
        .await;
    let v = i.q(&t, &m, "master_data.valid", json!({ "date": "2026-06-01" })).await;
    assert!(
        v["legal_name"] == "Muster Neu GmbH" && v["short_name"].is_null(),
        "taken back: {v}"
    );
    i.ende().await;
}

/// With the flag off nothing of it exists: no Command, no way, no text of the Meldung.
#[tokio::test]
async fn without_the_flag_there_is_no_way_eric() {
    let i = start("2026-04-02T09:00:00Z", None).await;
    let (t, m) = i.eric_gmbh("eric-aus@example.com").await;
    let (s, r) = i.cmd(&t, &m, "elster.certificate_set", zertifikat()).await;
    assert_eq!((s, r["code"].as_str()), (404, Some("unknown_command")), "{r}");
    assert_eq!(i.eric(&t, &m).await.0, 422);
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(l["wege"].as_array().unwrap().len(), 1, "{}", l["wege"]);
    assert!(l["stand"].get("declarant").is_none());
    i.ende().await;
}

/// The columns of the period; a Freigabe of March.
const PERIOD: (&str, &str) = ("von, bis, ", "'2026-03-01', '2026-03-31', ");

/// An attempt of the newest Freigabe of the Mandant, as a Command that did not get to its end left it.
async fn attempt_row(i: &I, m: &str, started: &str, no: i32, result: Option<(&str, Option<&str>)>) -> Uuid {
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    let id = Uuid::new_v4();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "insert into eric_attempt (mandant_id, id, meldung, meldungsart, {}version, freigabe_id, hash, mode, dataset_sha256,
           certificate_id, actor, started_at, attempt_no)
         select f.mandant_id, $1, f.meldung, 'umsatzsteuer_voranmeldung', {}f.version, f.id, f.hash, 'live', f.hash, $1, f.actor,
           $3::timestamptz, $4 from meldung_freigabe f where f.mandant_id = $2 order by f.erstellt_am desc limit 1",
        PERIOD.0, PERIOD.1
    )))
    .bind(id)
    .bind(m.parse::<Uuid>().unwrap())
    .bind(started.parse::<chrono::DateTime<chrono::Utc>>().unwrap())
    .bind(no)
    .execute(&mut db)
    .await
    .unwrap();
    if let Some((outcome, ticket)) = result {
        sqlx::query(
            "insert into eric_attempt_result (mandant_id, attempt_id, outcome, transferticket, protocol, at)
             values ($1, $2, $3, $4, '{}', $5)",
        )
        .bind(m.parse::<Uuid>().unwrap())
        .bind(id)
        .bind(outcome)
        .bind(ticket)
        .bind(started.parse::<chrono::DateTime<chrono::Utc>>().unwrap())
        .execute(&mut db)
        .await
        .unwrap();
    }
    id
}

/// A Command that waited for the Mandant is not old when it begins: while its attempt runs nobody
/// resolves it, and it is sent once.
#[tokio::test]
async fn slow_a_waited_attempt_is_not_resolved_in_flight() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    *fake.delay.lock().unwrap() = std::time::Duration::from_secs(8);
    let (t, m) = i.eric_gmbh("eric-gewartet@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let mut other = PgConnection::connect_with(&i.db.app).await.unwrap();
    let key = format!("mandant:{m}");
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(&key)
        .execute(&mut other)
        .await
        .unwrap();
    let (url, http, t1, m1) = (i.url.clone(), i.http.clone(), t.clone(), m.clone());
    let first = tokio::spawn(async move {
        let p = json!({ "payload": { "meldung": "ustva-2026-03", "weg": "eric" } });
        let r = http
            .post(format!("{url}/v1/commands/filing.transmit"))
            .bearer_auth(t1)
            .header("decuma-mandant", m1);
        tokio::time::timeout(std::time::Duration::from_secs(4), r.json(&p).send())
            .await
            .is_err()
    });
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    i.clock.set("2026-04-02T09:11:00Z".parse().unwrap());
    other.close().await.unwrap();
    assert!(first.await.unwrap(), "the caller gave up");
    let l = i
        .q(&t, &m, "filing.attempts", json!({ "meldung": "ustva-2026-03" }))
        .await;
    let p = json!({ "meldung": "ustva-2026-03", "attempt_id": l["attempts"][0]["attempt_id"], "arrived": false });
    let (s, r) = i.cmd(&t, &m, "filing.resolve_attempt", p.clone()).await;
    println!("PROBE 1 resolve while running: {s} {r}");
    // Also ten minutes later by the clock: the task holds the lock of its attempt.
    i.clock.set("2026-04-02T09:30:00Z".parse().unwrap());
    decuma_server::step_up(&i.app, &t, PASSWORT).await.unwrap();
    let (s2, _) = i.cmd(&t, &m, "filing.resolve_attempt", p).await;
    let (s3, r3) = i.eric(&t, &m).await;
    println!("PROBE 1 second: {s3} {}; sent {}", r3["state"], gesendet(&fake).len());
    assert_eq!((s, s2), (409, 409));
    assert_eq!(gesendet(&fake).len(), 1, "sent twice");
    i.ende().await;
}

/// The day of the filing is the day it was sent, or received by the server, not the day it is settled.
#[tokio::test]
async fn slow_the_day_of_a_settled_filing_is_the_day_it_was_sent() {
    let (i, fake) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-tag@example.com").await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    attempt_row(&i, &m, "2026-04-02T09:00:00Z", 1, Some(("accepted", Some("et-b")))).await;
    i.clock.set("2026-04-20T09:00:00Z".parse().unwrap());
    let t = i.anmelden("eric-tag@example.com", PASSWORT).await;
    let (s, r) = i.eric(&t, &m).await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    println!(
        "PROBE 2 {s} {} transmitted_on {}",
        r["state"], l["versions"][0]["transmitted_on"]
    );
    assert_eq!(
        l["versions"][0]["transmitted_on"], "2026-04-02",
        "filed on 2 April, before the Frist"
    );
    // The server names the moment of receipt: after midnight in Germany it is the next day.
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    i.clock.set("2026-04-02T21:59:58Z".parse().unwrap());
    let (t, m) = i.eric_gmbh("eric-mitternacht@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    fake.answers.lock().unwrap().push(Answer {
        transferticket: Some("et-m".into()),
        server_answer: Some("<Elster><EingangsDatum>20260403000004</EingangsDatum></Elster>".into()),
        ..Answer::of(Outcome::Accepted)
    });
    let (_, r) = i.eric(&t, &m).await;
    assert_eq!(r["state"], "angenommen", "{r}");
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(l["versions"][0]["transmitted_on"], "2026-04-03");
    i.ende().await;
}

/// A slow transmission and writes of its own Mandant that wait for it: another Mandant still reads
/// and writes at once.
#[tokio::test]
async fn slow_a_slow_transmission_never_holds_up_another_mandant() {
    let (i, fake) = mit_eric().await;
    *fake.delay.lock().unwrap() = std::time::Duration::from_secs(6);
    let (t, m) = i.eric_gmbh("eric-langsam@example.com").await;
    let (t2, m2) = i.eric_gmbh("eric-anderer@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let call = |name: &'static str, p: Value| {
        let (url, http, t, m) = (i.url.clone(), i.http.clone(), t.clone(), m.clone());
        tokio::spawn(async move {
            let _ = http
                .post(format!("{url}/v1/commands/{name}"))
                .bearer_auth(t)
                .header("decuma-mandant", m)
                .json(&json!({ "payload": p }))
                .send()
                .await;
        })
    };
    let a = call("filing.transmit", json!({ "meldung": "ustva-2026-03", "weg": "eric" }));
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let w: Vec<_> = (0..12)
        .map(|_| call("master_data.set", json!({ "city": "Musterstadt" })))
        .collect();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let von = std::time::Instant::now();
    i.q(&t2, &m2, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    let d = von.elapsed();
    i.ok(&t2, &m2, "master_data.set", json!({ "city": "Beispielstadt" }))
        .await;
    println!("PROBE 3 other Mandant: read {d:?}, read and write {:?}", von.elapsed());
    for x in w.into_iter().chain([a]) {
        let _ = x.await;
    }
    assert!(d < std::time::Duration::from_secs(2), "another Mandant waits {d:?}");
    i.ende().await;
}

/// A database restored from before a transmission: the journal knows it. It is sent neither again nor
/// by hand; a person records it with its Transferticket. A journal that is not this database's sends
/// nothing until the operator confirmed the comparison.
#[tokio::test]
async fn a_restored_database_files_nothing_twice() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-sicherung@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let (_, r) = i.eric(&t, &m).await;
    let ticket = r["transferticket"].as_str().unwrap().to_string();
    assert_eq!(gesendet(&fake).len(), 1);
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    sqlx::raw_sql(
        "set session_replication_role = replica; delete from eric_attempt_result; delete from eric_attempt;
         delete from uebermittelt; delete from uebermittlung_ergebnis; delete from uebermittlung;
         set session_replication_role = origin",
    )
    .execute(&mut db)
    .await
    .unwrap();
    assert_eq!(i.zustand(&t, &m).await, "freigegeben", "as in the backup");
    let (s, r) = i.eric(&t, &m).await;
    println!(
        "PROBE 4 after the restore: {s} {}; sent {}",
        r["state"],
        gesendet(&fake).len()
    );
    assert_eq!(gesendet(&fake).len(), 1, "filed twice");
    assert!(s == 409 && r["detail"].as_str().unwrap().contains(&ticket), "{r}");
    let hand = json!({ "meldung": "ustva-2026-03", "weg": "von_hand" });
    assert_eq!(i.cmd(&t, &m, "filing.transmit", hand).await.0, 409);
    let extern_ = |ticket: &str| json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-04-02", "transferticket": ticket, "werte": { "81": "1000", "83": "190.00" } });
    assert_eq!(
        i.cmd(&t, &m, "filing.record_external", extern_("et-anders")).await.0,
        409
    );
    i.ok(&t, &m, "filing.record_external", extern_(&ticket)).await;
    assert_eq!(i.zustand(&t, &m).await, "uebermittelt");
    // Another journal: an accepted transmission of the database is not in it.
    let (t, m) = i.eric_gmbh("eric-kopie@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    attempt_row(&i, &m, "2026-03-31T09:00:00Z", 1, Some(("accepted", Some("et-kopie")))).await;
    assert_eq!(i.eric(&t, &m).await.1["transferticket"], "et-kopie", "taken over");
    i.rechnung(&t, &m, "AR-2", "2026-03-12", "erloes_inland_19", "500.00")
        .await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let (s, r) = i.eric(&t, &m).await;
    assert!(
        s == 409 && r["detail"].as_str().unwrap().contains("Übermittlungsverzeichnis"),
        "{r}"
    );
    let dir = fake.journal_dir().join(&m);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("compared"), "2026-04-01T00:00:00Z\n").unwrap();
    let (_, r) = i.eric(&t, &m).await;
    assert_eq!(r["state"], "angenommen", "{r}");
    // What cannot be read is never taken as empty.
    let (t, m) = i.eric_gmbh("eric-unlesbar@example.com").await;
    let dir = fake.journal_dir().join(&m);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("compared"), "gestern").unwrap();
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    assert_eq!(i.eric(&t, &m).await.0, 409);
    assert_eq!(gesendet(&fake).len(), 2);
    i.ende().await;
}

/// As if the database were restored from before any transmission (the journal stays).
async fn restored(i: &I) -> PgConnection {
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    sqlx::raw_sql(
        "set session_replication_role = replica; delete from eric_attempt_result; delete from eric_attempt;
         delete from uebermittelt; delete from uebermittlung_ergebnis; delete from uebermittlung;
         set session_replication_role = origin",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db
}

fn journal_entry(fake: &Fake, m: &str, id: Uuid, version: i32, at: &str, ticket: Option<&str>) {
    let journal = decuma_ports::eric::Eric::journal(fake).unwrap();
    let entry = json!({ "meldungsart": "umsatzsteuer_voranmeldung", "meldung": "ustva-2026-03", "von": "2026-03-01", "bis": "2026-03-31",
        "version": version, "freigabe_id": Uuid::new_v4(), "hash": "00", "dataset_sha256": "00", "started_at": at });
    let name = format!("{id}.umsatzsteuer_voranmeldung.2026-03-01.2026-03-31.json");
    journal.write(m, &name, &entry).unwrap();
    if let Some(t) = ticket {
        let r = json!({ "outcome": "accepted", "transferticket": t, "at": at });
        journal.write(m, &format!("{id}.result"), &r).unwrap();
    }
}

/// Two transmissions of one Meldung after the backup: a person records each entry of the journal, the
/// older first, the one whose Freigabe the backup holds as it was released, another with its values.
#[tokio::test]
async fn slow_two_versions_after_the_backup_are_recorded_one_by_one() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-zwei@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let t1 = i.eric(&t, &m).await.1["transferticket"].as_str().unwrap().to_string();
    i.rechnung(&t, &m, "AR-2", "2026-03-12", "erloes_inland_19", "500.00")
        .await;
    i.clock.set("2026-04-02T09:05:00Z".parse().unwrap());
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let t2 = i.eric(&t, &m).await.1["transferticket"].as_str().unwrap().to_string();
    // A third, whose Freigabe came after the backup; a fourth whose answer was lost; a fifth refused.
    let (third, fourth) = (Uuid::new_v4(), Uuid::new_v4());
    journal_entry(&fake, &m, third, 3, "2026-04-02T09:06:00Z", Some("et-drei"));
    journal_entry(&fake, &m, fourth, 4, "2026-04-02T09:07:00Z", None);
    let mut db = restored(&i).await;
    i.clock.set("2026-04-03T09:00:00Z".parse().unwrap());
    let list = || async {
        let a = i
            .q(&t, &m, "filing.attempts", json!({ "meldung": "ustva-2026-03" }))
            .await;
        a["attempts"].as_array().unwrap().clone()
    };
    let l = list().await;
    println!("R2-2 {l:?}");
    assert_eq!(l.len(), 4, "{l:?}");
    assert!(l.iter().all(|a| a["from_journal"] == true && a["outcome"] == "unknown"));
    let g = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    let n = g["notices"].as_array().unwrap().iter();
    assert_eq!(
        n.filter(|n| n["code"] == "transmission_not_known_here").count(),
        4,
        "{g}"
    );
    decuma_server::step_up(&i.app, &t, PASSWORT).await.unwrap();
    let resolve = |n: usize, arrived: bool, ticket: Option<&str>| {
        let p = json!({ "meldung": "ustva-2026-03", "attempt_id": l[n]["attempt_id"], "arrived": arrived, "transferticket": ticket });
        i.cmd(&t, &m, "filing.resolve_attempt", p)
    };
    let (s, r) = resolve(1, true, Some(&t2)).await;
    assert_eq!(s, 409, "the older first: {r}");
    let (s, r) = resolve(0, false, None).await;
    assert_eq!(s, 409, "ELSTER accepted it: {r}");
    let (s, r) = resolve(0, true, Some("et-anders")).await;
    assert_eq!(s, 409, "another ticket: {r}");
    let (s, r) = resolve(0, true, Some(&format!(" {t1} "))).await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = resolve(1, true, Some(&t2)).await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = resolve(2, true, Some("et-drei")).await;
    assert!(s == 409 && r["next_step"].as_str().unwrap().contains("Werten"), "{r}");
    let ext = |ticket: &str, kz: &str, st: &str| json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-04-02", "transferticket": ticket, "werte": { "81": kz, "83": st } });
    let (s, r) = i
        .cmd(&t, &m, "filing.record_external", ext("et-anders", "1600", "304.00"))
        .await;
    assert_eq!(s, 409, "{r}");
    let (s, r) = i
        .cmd(&t, &m, "filing.record_external", ext("et-drei ", "1600", "304.00"))
        .await;
    assert_eq!((s, &r["version"]), (200, &json!(3)), "{r}");
    let (s, r) = resolve(3, false, None).await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = i
        .cmd(&t, &m, "filing.record_external", ext("et-fuenf", "1600", "304.00"))
        .await;
    assert_eq!(s, 409, "nothing is missing any more: {r}");
    let v: Vec<(i32, String, chrono::NaiveDate)> = sqlx::query_as(
        "select t.version, e.transferticket, e.uebermittelt_am from uebermittelt t
         join uebermittlung_ergebnis e on e.uebermittlung_id = t.uebermittlung_id order by 1",
    )
    .fetch_all(&mut db)
    .await
    .unwrap();
    let day = "2026-04-02".parse().unwrap();
    assert_eq!(v, [(1, t1, day), (2, t2, day), (3, "et-drei".into(), day)]);
    // The guard is open again: a Berichtigung is sent.
    i.rechnung(&t, &m, "AR-3", "2026-03-13", "erloes_inland_19", "700.00")
        .await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let (s, r) = i.eric(&t, &m).await;
    assert_eq!((s, r["state"].as_str()), (200, Some("angenommen")), "{r}");
    assert_eq!(gesendet(&fake).len(), 3);
    i.ende().await;
}

/// `compared` of one Mandant says nothing about another, hides no entry of the journal, and is refused
/// when it lies ahead; a file written earlier than the time it names counts up to when it was written.
#[tokio::test]
async fn slow_compared_is_of_one_mandant_and_never_ahead() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-vergleich@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let dir = fake.journal_dir();
    // Of the whole installation: says nothing.
    std::fs::write(dir.join("compared"), "2027-04-02T10:00:00Z").unwrap();
    assert_eq!(i.eric(&t, &m).await.0, 200);
    restored(&i).await;
    let (s, r) = i.eric(&t, &m).await;
    println!(
        "R2-3 global compared: {s} {}; sent {}",
        r["state"],
        gesendet(&fake).len()
    );
    assert_eq!((s, gesendet(&fake).len()), (409, 1), "filed twice: {r}");
    std::fs::write(dir.join(&m).join("compared"), "2026-04-02T08:00:00Z").unwrap();
    let (s, r) = i.eric(&t, &m).await;
    println!(
        "R2-3 after the restore {s} {}; sent {}",
        r["state"],
        gesendet(&fake).len()
    );
    assert_eq!((s, gesendet(&fake).len()), (409, 1), "filed twice: {r}");
    // Ahead of the clock: refused, not taken as a comparison.
    let (t, m) = i.eric_gmbh("eric-voraus@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    std::fs::create_dir_all(dir.join(&m)).unwrap();
    std::fs::write(dir.join(&m).join("compared"), "2027-04-02T10:00:00Z").unwrap();
    let (s, r) = i.eric(&t, &m).await;
    assert!(s == 409 && r["detail"].as_str().unwrap().contains("Vergleich"), "{r}");
    i.ende().await;
}

/// The journal of a lost directory is seen before the first acceptance too; it knows its database; a
/// deleted Mandant leaves nothing in it.
#[tokio::test]
async fn the_journal_belongs_to_one_database_and_goes_with_its_mandant() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-verzeichnis@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    fake.answers
        .lock()
        .unwrap()
        .push(Answer::with(Outcome::Rejected, "x", "no"));
    assert_eq!(i.eric(&t, &m).await.1["state"], "abgelehnt");
    let dir = fake.journal_dir().join(&m);
    let away = fake.journal_dir().join("away");
    std::fs::rename(&dir, &away).unwrap();
    let (s, r) = i.eric(&t, &m).await;
    println!("R2-4 empty journal: {s} {}", r["state"]);
    assert!(
        s == 409 && r["detail"].as_str().unwrap().contains("Übermittlungsverzeichnis"),
        "{r}"
    );
    std::fs::remove_dir_all(&dir).ok();
    std::fs::rename(&away, &dir).unwrap();
    assert_eq!(i.eric(&t, &m).await.1["state"], "angenommen");
    assert!(std::fs::read_dir(&dir).unwrap().count() > 0);
    i.ok(&t, &m, "mandant.delete", json!({ "password": PASSWORT })).await;
    println!("R2-4 after the deletion: {}", dir.exists());
    assert!(!dir.exists(), "left behind");
    i.ende().await;
}

/// A Mandant is not deleted while a transmission whose caller is gone still runs: its answer is recorded
/// first (so the export has it), then the deletion leaves nothing, and nothing comes back.
#[tokio::test]
async fn a_mandant_is_not_deleted_during_a_transmission() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    *fake.delay.lock().unwrap() = std::time::Duration::from_secs(3);
    let (t, m) = i.eric_gmbh("eric-loeschen@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let sent = async {
        while gesendet(&fake).is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        _ = i.eric(&t, &m) => panic!("answered before it was sent"),
        _ = tokio::time::timeout(std::time::Duration::from_secs(20), sent) => {}
    }
    let (s, r) = i.cmd(&t, &m, "mandant.delete", json!({ "password": PASSWORT })).await;
    let (s2, r2) = i
        .post("/v1/commands/account.delete", &t, None, json!({ "password": PASSWORT }))
        .await;
    println!("R3-d in flight: {s} {}; the Account: {s2} {}", r["code"], r2["code"]);
    assert_eq!((s, r["code"].as_str()), (503, Some("busy")), "{r}");
    assert_eq!((s2, r2["code"].as_str()), (503, Some("busy")), "{r2}");
    let installed = i.app.exec.services.get::<decuma_ports::eric::Installed>().unwrap();
    assert!(installed.drain(std::time::Duration::from_secs(20)).await);
    let dir = fake.journal_dir().join(&m);
    let a = i
        .q(&t, &m, "filing.attempts", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert_eq!(a["attempts"][0]["outcome"], "accepted", "{a}");
    assert!(a["attempts"][0]["transferticket"].is_string(), "{a}");
    // Its connection is lost and its answer still to come.
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    for (started, status) in [("2026-04-02T08:55:00Z", 503), ("2026-04-02T08:45:00Z", 200)] {
        sqlx::raw_sql("set session_replication_role = replica; delete from eric_attempt_result; delete from eric_attempt where attempt_no = 9; set session_replication_role = origin")
            .execute(&mut db)
            .await
            .unwrap();
        attempt_row(&i, &m, started, 9, None).await;
        sqlx::raw_sql("set session_replication_role = replica; delete from eric_attempt where attempt_no < 9; set session_replication_role = origin")
            .execute(&mut db)
            .await
            .unwrap();
        let (s, r) = i.cmd(&t, &m, "mandant.delete", json!({ "password": PASSWORT })).await;
        assert_eq!(s, status, "{started}: {r}");
    }
    assert!(!dir.exists(), "left behind");
    i.ende().await;
}

/// A file the journal did not write stops nothing; one of its own that cannot be read stops its own
/// Meldung and what overlaps it, by hand too; nothing in it stops a person from seeing the Meldung.
#[tokio::test]
async fn slow_a_damaged_journal_stops_only_its_own_meldung() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-fremd@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let dir = fake.journal_dir().join(&m);
    std::fs::create_dir_all(dir.join("a directory")).unwrap();
    std::fs::write(dir.join("x.json"), "kaputt").unwrap();
    let own = |days: &str| dir.join(format!("{}.umsatzsteuer_voranmeldung.{days}.json", Uuid::new_v4()));
    std::fs::write(own("2026-01-01.2026-01-31"), "kaputt").unwrap();
    std::fs::write(dir.join(format!("{}.result", Uuid::new_v4())), "kaputt").unwrap();
    let codes = |r: &Value| -> Vec<String> {
        let n = r["notices"].as_array().unwrap();
        n.iter().map(|n| n["code"].as_str().unwrap().to_string()).collect()
    };
    let get = async || {
        let r = i
            .post(
                "/v1/queries/filing.get",
                &t,
                Some(&m),
                json!({ "meldung": "ustva-2026-03" }),
            )
            .await;
        println!("R3-e filing.get: {} {}", r.0, r.1["detail"]);
        assert_eq!(r.0, 200, "{}", r.1);
        codes(&r.1)
    };
    let hidden = "transmission_journal_unreadable".to_string();
    assert!(!get().await.contains(&hidden), "of another month");
    assert_eq!(i.eric(&t, &m).await.1["state"], "angenommen");
    // A Berichtigung of the month whose entry is damaged.
    i.rechnung(&t, &m, "AR-2", "2026-03-12", "erloes_inland_19", "500.00")
        .await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let damaged = own("2026-03-01.2026-03-31");
    std::fs::write(&damaged, "{").unwrap();
    assert!(get().await.contains(&hidden));
    assert_eq!(i.eric(&t, &m).await.0, 409);
    let hand = json!({ "meldung": "ustva-2026-03", "weg": "von_hand" });
    assert_eq!(i.cmd(&t, &m, "filing.transmit", hand.clone()).await.0, 409);
    std::fs::remove_file(&damaged).unwrap();
    // An attempt without a result whose answer is damaged: nobody resolves it before that is cleared.
    let id = attempt_row(&i, &m, "2026-04-02T08:00:00Z", 2, None).await;
    journal_entry(&fake, &m, id, 2, "2026-04-02T08:00:00Z", None);
    std::fs::write(dir.join(format!("{id}.result")), "{").unwrap();
    let p = json!({ "meldung": "ustva-2026-03", "attempt_id": id, "arrived": false });
    let (s, r) = i.cmd(&t, &m, "filing.resolve_attempt", p).await;
    assert!(
        s == 409 && r["detail"].as_str().unwrap().contains("nicht lesbar"),
        "{r}"
    );
    // Where the database knows nothing: a person records what Mein ELSTER shows while the damaged entry
    // still blocks every way; only then it is moved away.
    let feb = own("2026-02-01.2026-02-28");
    std::fs::write(&feb, "{").unwrap();
    let hand_feb = json!({ "meldung": "ustva-2026-02", "weg": "von_hand" });
    assert_eq!(i.cmd(&t, &m, "filing.transmit", hand_feb).await.0, 409);
    let external = json!({ "meldung": "ustva-2026-02", "transmitted_on": "2026-03-10", "transferticket": "et-feb", "werte": { "81": "0", "83": "0.00" } });
    let (s, r) = i.cmd(&t, &m, "filing.record_external", external).await;
    println!("R4-6 recorded while damaged: {s} {}", r["detail"]);
    assert_eq!(s, 200, "{r}");
    // The whole directory.
    std::fs::rename(&dir, dir.with_extension("away")).unwrap();
    std::fs::write(&dir, "no directory").unwrap();
    assert!(get().await.contains(&hidden));
    assert_eq!(i.cmd(&t, &m, "filing.transmit", hand).await.0, 409);
    assert_eq!(gesendet(&fake).len(), 1);
    i.ende().await;
}

/// The answer is already in the journal while its task still writes the row: nobody takes it over from
/// there, without its protocol, as long as the attempt is held.
#[tokio::test]
async fn slow_a_running_attempt_is_not_taken_over_from_the_journal() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-laeuft@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let id = attempt_row(&i, &m, "2026-04-02T08:00:00Z", 1, None).await;
    journal_entry(&fake, &m, id, 1, "2026-04-02T08:00:00Z", Some("et-laeuft"));
    let mut task = PgConnection::connect_with(&i.db.app).await.unwrap();
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(format!("eric_attempt:{id}"))
        .execute(&mut task)
        .await
        .unwrap();
    let (s, r) = i.eric(&t, &m).await;
    println!("R2-7 while it runs: {s} {}", r["state"]);
    assert_eq!(s, 409, "{r}");
    task.close().await.unwrap();
    assert_eq!(i.eric(&t, &m).await.1["transferticket"], "et-laeuft");
    i.ende().await;
}

/// The answer reached the journal and not the database: the next call takes it over with its
/// Transferticket, and nobody resolves it otherwise.
#[tokio::test]
async fn a_transferticket_survives_a_lost_row() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-verloren@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let id = attempt_row(&i, &m, "2026-04-02T08:00:00Z", 1, None).await;
    journal_entry(&fake, &m, id, 1, "2026-04-02T08:00:00Z", Some("et-gerettet"));
    let journal = decuma_ports::eric::Eric::journal(&*fake).unwrap();
    assert!(journal.write(&m, &format!("{id}.result"), &json!({})).is_err(), "once");
    let p = json!({ "meldung": "ustva-2026-03", "attempt_id": id, "arrived": false });
    assert_eq!(i.cmd(&t, &m, "filing.resolve_attempt", p).await.0, 409, "it is known");
    let (_, r) = i.eric(&t, &m).await;
    assert_eq!(
        (r["state"].as_str(), r["transferticket"].as_str()),
        (Some("angenommen"), Some("et-gerettet")),
        "{r}"
    );
    assert!(gesendet(&fake).is_empty());
    i.ende().await;
}

/// The result is written on a fresh connection until it is there.
#[tokio::test]
async fn slow_the_result_is_written_again_after_a_failure() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-nochmal@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    sqlx::raw_sql(
        "create table kaputt as select 1; grant select on kaputt to public;
         create function kaputt() returns trigger language plpgsql as
           $$ begin if exists(select from kaputt) then raise exception 'kaputt'; end if; return new; end $$;
         create trigger kaputt before insert on eric_attempt_result for each row execute function kaputt()",
    )
    .execute(&mut db)
    .await
    .unwrap();
    let repair = async {
        tokio::time::sleep(std::time::Duration::from_millis(1800)).await;
        sqlx::raw_sql("delete from kaputt").execute(&mut db).await.unwrap();
    };
    let ((_, r), ()) = tokio::join!(i.eric(&t, &m), repair);
    assert_eq!(r["state"], "angenommen", "{r}");
    let n: i64 = sqlx::query_scalar("select count(*) from eric_attempt_result where outcome = 'accepted'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!((n, gesendet(&fake).len()), (1, 1));
    i.ende().await;
}

/// The Voranmeldungszeitraum changed after the transmission: the accepted one is recorded from what
/// was sent, and the quarter over the same months is refused on every way.
#[tokio::test]
async fn slow_a_meldung_of_another_period_sees_the_open_one() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let (t, m) = i.eric_gmbh("eric-quartal@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let id = attempt_row(&i, &m, "2026-04-02T08:00:00Z", 1, Some(("accepted", Some("et-monat")))).await;
    // In the journal too: only the rule of the overlapping period is left to refuse the quarter.
    journal_entry(&fake, &m, id, 1, "2026-04-02T08:00:00Z", Some("et-monat"));
    let p = json!({ "valid_from": "2026-01-01", "voranmeldungszeitraum": "quartal" });
    i.ok(&t, &m, "master_data.set_from", p).await;
    let q = "ustva-2026-Q1";
    let (s, r) = i.freigeben(&t, &m, q).await;
    assert_eq!(s, 200, "{r}");
    for weg in ["eric", "von_hand"] {
        let (s, r) = i
            .cmd(&t, &m, "filing.transmit", json!({ "meldung": q, "weg": weg }))
            .await;
        println!(
            "PROBE 5 the quarter {weg}: {s} {}; sent {}",
            r["state"],
            gesendet(&fake).len()
        );
        assert!(
            s == 409
                && r["detail"]
                    .as_str()
                    .unwrap()
                    .contains("frühere Übermittlung dieses Zeitraums"),
            "{weg}: {r}"
        );
    }
    let (s, r) = i.eric(&t, &m).await;
    println!("PROBE 5 the month: {s} {}", r["transferticket"]);
    assert_eq!((s, r["transferticket"].as_str()), (200, Some("et-monat")), "{r}");
    let (s, r) = i
        .cmd(&t, &m, "filing.transmit", json!({ "meldung": q, "weg": "eric" }))
        .await;
    assert_eq!(s, 409, "a part of the quarter is filed: {r}");
    assert!(gesendet(&fake).is_empty());
    i.ende().await;
}

/// What the Freigabe checks holds for the Übermittlung too: an answer that changes no value.
#[tokio::test]
async fn the_transmission_checks_what_the_release_checks() {
    let (i, fake) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-organ@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    i.ok(
        &t,
        &m,
        "organkreis.answer",
        json!({ "answer": "ja", "ab": "2026-01-01" }),
    )
    .await;
    for weg in ["eric", "von_hand"] {
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "filing.transmit",
                json!({ "meldung": "ustva-2026-03", "weg": weg }),
            )
            .await;
        println!(
            "PROBE 9 {weg} as Organgesellschaft: {s} {}; sent {}",
            r["state"],
            gesendet(&fake).len()
        );
        assert_eq!(s, 409, "{weg}: {r}");
    }
    assert!(gesendet(&fake).is_empty());
    i.ende().await;
}

/// Test or live, and why the way is not possible, are said before a Freigabe; an older library, a
/// certificate that expired since and one that is expired when stored are refused.
#[tokio::test]
async fn slow_the_way_says_what_it_is_before_a_release() {
    let (i, fake) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-vorher@example.com").await;
    let way = || async {
        let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
        l["wege"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["weg"] == "eric")
            .cloned()
            .unwrap()
    };
    println!("PROBE 8 {}", way().await);
    assert!(
        way().await["mode"] == "test" && way().await["refusal"].is_string(),
        "no certificate"
    );
    let end = |t: &str| Answer {
        valid_until: Some(t.parse::<chrono::DateTime<chrono::Utc>>().unwrap().timestamp()),
        ..Answer::of(Outcome::Valid)
    };
    let set = || i.cmd(&t, &m, "elster.certificate_set", zertifikat());
    fake.certificates.lock().unwrap().extend([
        end("2026-04-02T08:59:59Z"),
        Answer::with(Outcome::Invalid, "610201106", "PIN"),
        Answer::with(Outcome::Setup, "worker", "nothing"),
        end("2026-04-02T09:05:00Z"),
    ]);
    for code in [409, 422, 409] {
        let (s, r) = set().await;
        assert_eq!(s, code, "{r}");
    }
    assert!(way().await["refusal"].is_string(), "nothing was stored");
    assert_eq!(set().await.0, 200);
    assert_eq!(way().await["refusal"], Value::Null);
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    *fake.release.lock().unwrap() = Some("44.3.6.0");
    let (s, r) = i.eric(&t, &m).await;
    assert_eq!(s, 409, "also in test mode: {r}");
    *fake.release.lock().unwrap() = None;
    i.clock.set("2026-04-02T09:05:00Z".parse().unwrap());
    assert!(way().await["refusal"].as_str().unwrap().contains("02.04.2026"));
    let st = i.q(&t, &m, "elster.status", json!({})).await;
    assert!(
        st["duties"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "certificate_valid" && d["met"] == false)
    );
    let (s, r) = i.eric(&t, &m).await;
    assert_eq!(s, 409, "{r}");
    assert!(gesendet(&fake).is_empty());
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(way().await["mode"], "live");
    i.ende().await;
}

/// After an accepted test transmission the same values are released again and sent, test or live.
#[tokio::test]
async fn slow_after_a_test_transmission_the_meldung_is_released_again() {
    let (i, fake) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-nachtest@example.com").await;
    i.zertifikat(&t, &m).await;
    for live in [false, false, true] {
        fake.live.store(live, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
        let (_, r) = i.eric(&t, &m).await;
        assert_eq!(r["state"], if live { "angenommen" } else { "test_accepted" }, "{r}");
        i.clock
            .set(decuma_core::Clock::now(&*i.clock) + chrono::Duration::minutes(1));
    }
    i.ende().await;
}

/// A second acceptance is never swallowed; an unknown one names the ticket the library still gave.
#[tokio::test]
async fn slow_a_second_acceptance_is_shown() {
    let (i, _) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-zweite@example.com").await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    attempt_row(&i, &m, "2026-04-02T07:00:00Z", 1, Some(("accepted", Some("et-eins")))).await;
    assert_eq!(i.eric(&t, &m).await.1["transferticket"], "et-eins");
    attempt_row(&i, &m, "2026-04-02T07:20:00Z", 2, Some(("accepted", Some("et-zwei")))).await;
    let get = || i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" }));
    let l = get().await;
    let notice = l["notices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["code"] == "accepted_twice");
    println!("PROBE 1c second acceptance shown: {notice:?}");
    assert!(notice.unwrap()["text"].as_str().unwrap().contains("et-zwei"));
    let a = i
        .q(&t, &m, "filing.attempts", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert_eq!(
        (&a["attempts"][0]["extra"], &a["attempts"][1]["extra"]),
        (&json!(false), &json!(true))
    );
    // Unknown after a ticket (the protocol could not be printed): the person sees it.
    let (t, m) = i.eric_gmbh("eric-druck@example.com").await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let id = attempt_row(&i, &m, "2026-04-02T07:00:00Z", 1, None).await;
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    sqlx::query(
        "insert into eric_attempt_result (mandant_id, attempt_id, outcome, protocol, at)
         values ($1, $2, 'unknown', '{\"transferticket\":\"et-druck\"}', now())",
    )
    .bind(m.parse::<Uuid>().unwrap())
    .bind(id)
    .execute(&mut db)
    .await
    .unwrap();
    let a = i
        .q(&t, &m, "filing.attempts", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert_eq!(a["attempts"][0]["transferticket"], "et-druck");
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert!(
        l["notices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["code"] == "transmission_unknown")
    );
    i.ende().await;
}

/// The stop of the server waits for a transmission whose caller is gone, until its result is written;
/// none begins any more.
#[tokio::test]
async fn slow_the_stop_of_the_server_waits_for_the_answer() {
    let (i, fake) = mit_eric().await;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    *fake.delay.lock().unwrap() = std::time::Duration::from_secs(2);
    let (t, m) = i.eric_gmbh("eric-stopp@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    // The caller hangs up once it is sent, however long the steps before that take.
    let sent = async {
        while gesendet(&fake).is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        _ = i.eric(&t, &m) => panic!("answered before it was sent"),
        _ = tokio::time::timeout(std::time::Duration::from_secs(20), sent) => {}
    }
    let installed = i.app.exec.services.get::<decuma_ports::eric::Installed>().unwrap();
    assert_eq!(installed.slots.available_permits(), 1, "one runs");
    assert!(installed.drain(std::time::Duration::from_secs(20)).await);
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    let n: i64 = sqlx::query_scalar("select count(*) from eric_attempt_result where outcome = 'accepted'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!((n, gesendet(&fake).len()), (1, 1));
    let (t, m) = i.eric_gmbh("eric-stopp2@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    let (s, r) = i.eric(&t, &m).await;
    println!("R3-c no slot: {s} {}", r["code"]);
    assert_eq!((s, r["code"].as_str()), (503, Some("busy")), "none begins: {r}");
    assert_eq!(gesendet(&fake).len(), 1);
    i.ende().await;
}

/// The guard of the by-hand record alone (input sheet open, then an unknown attempt); a second attempt
/// under the same number is a conflict; a confirmed Command is inside another one and sends nothing.
#[tokio::test]
async fn nothing_is_sent_beside_an_attempt_or_inside_another_command() {
    let (i, fake) = mit_eric().await;
    let (t, m) = i.eric_gmbh("eric-neben@example.com").await;
    i.zertifikat(&t, &m).await;
    assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
    // The next number is taken by one that began at the same time (a second server).
    attempt_row(&i, &m, "2026-04-02T08:00:00Z", 2, Some(("rejected", None))).await;
    let (s, r) = i.eric(&t, &m).await;
    assert!(
        s == 409 && r["detail"].as_str().unwrap().contains("gerade begonnen"),
        "{r}"
    );
    // A confirmation a Regel left.
    let id = Uuid::new_v4();
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    sqlx::query(
        "with r as (insert into regel (mandant_id, id, name, art, ausloeser, aktion, erstellt_am, geaendert_am)
           values ($1, $2, 'Regel', 'automatisierung', 'x', '{}', now(), now()) returning id)
         insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
         select $1, $2, id, 'filing.transmit', $3, 'Regel', 'offen', now() from r",
    )
    .bind(m.parse::<Uuid>().unwrap())
    .bind(id)
    .bind(json!({ "meldung": "ustva-2026-03", "weg": "eric" }))
    .execute(&mut db)
    .await
    .unwrap();
    let (s, r) = i
        .cmd(&t, &m, "confirmation.accept", json!({ "bestaetigung_id": id }))
        .await;
    println!("PROBE 14 confirmed: {s} {r}");
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-03", "weg": "von_hand" }),
    )
    .await;
    attempt_row(&i, &m, "2026-04-02T08:00:00Z", 3, None).await;
    let p = json!({ "meldung": "ustva-2026-03", "transferticket": "et-hand" });
    let (s, r) = i.cmd(&t, &m, "filing.mark_as_transmitted", p).await;
    assert_eq!(s, 409, "{r}");
    assert!(gesendet(&fake).is_empty());
    i.ende().await;
}

/// The worker of the drills: `scripts/orakel/eric-jail.sh`, so the official library runs under the product's
/// worker in a namespace with no route out (live switch, nothing can leave; the ELSTER server's name ends at
/// a listener of the namespace that counts each connection: a transmission that reached the network).
struct Jail {
    child: std::process::Child,
    dir: std::path::PathBuf,
    worker: String,
    /// Connections counted by the jails before this one.
    before: usize,
}

impl Jail {
    fn start(dir: &std::path::Path, worker: &str, before: usize) -> Jail {
        let _ = std::fs::remove_file(dir.join("worker.sock"));
        let child = std::process::Command::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/orakel/eric-jail.sh"
        ))
        .args([dir.to_str().unwrap(), worker])
        .stdin(std::process::Stdio::null())
        .spawn()
        .unwrap();
        for _ in 0..200 {
            if dir.join("worker.sock").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(dir.join("worker.sock").exists(), "the jail did not start");
        Jail {
            child,
            dir: dir.into(),
            worker: worker.into(),
            before,
        }
    }
    /// Every connection that reached the network, over all jails of the drill.
    fn connections(&self) -> usize {
        self.before
            + std::fs::read_to_string(self.dir.join("connections"))
                .unwrap_or_default()
                .lines()
                .count()
    }
    /// (pid, parent) of the processes of this worker program: the listener and its workers.
    fn processes(&self) -> Vec<(i32, i32, bool)> {
        let mut out = vec![];
        for e in std::fs::read_dir("/proc").unwrap().flatten() {
            let Ok(pid) = e.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            let Ok(cmd) = std::fs::read(e.path().join("cmdline")) else {
                continue;
            };
            let args: Vec<&[u8]> = cmd.split(|b| *b == 0).filter(|a| !a.is_empty()).collect();
            if args.first() != Some(&self.worker.as_bytes()) {
                continue;
            }
            let stat = std::fs::read_to_string(e.path().join("stat")).unwrap_or_default();
            let ppid = stat
                .rsplit(')')
                .next()
                .and_then(|r| r.split_whitespace().nth(1))
                .and_then(|p| p.parse().ok());
            out.push((pid, ppid.unwrap_or(0), args.len() > 1));
        }
        out
    }
    fn kill(pids: impl IntoIterator<Item = i32>) -> Vec<i32> {
        let pids: Vec<i32> = pids.into_iter().collect();
        for p in &pids {
            let _ = std::process::Command::new("kill").args(["-9", &p.to_string()]).status();
        }
        pids
    }
    fn workers(&self) -> Vec<i32> {
        self.processes().into_iter().filter(|p| !p.2).map(|p| p.0).collect()
    }
    fn listener(&self) -> Vec<i32> {
        self.processes().into_iter().filter(|p| p.2).map(|p| p.0).collect()
    }
    fn stop(mut self) -> usize {
        let n = self.connections();
        let _ = self.child.kill();
        let _ = self.child.wait();
        n
    }
}

async fn until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    for _ in 0..secs * 50 {
        if f() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("not within {secs} s: {what}");
}

/// What the journal holds of a Mandant: each file with its outcome, if it has one.
fn journal_says(dir: &std::path::Path, m: &str) -> String {
    let mut files: Vec<String> = std::fs::read_dir(dir.join(m))
        .map(|d| {
            d.flatten()
                .map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let v: Value = std::fs::read(e.path())
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok())
                        .unwrap_or(Value::Null);
                    let what = v.get("outcome").map(|o| format!(" outcome={o}")).unwrap_or_default();
                    format!("{}{what}", name.split_once('.').map_or(name.as_str(), |(_, k)| k))
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    if files.is_empty() {
        "nothing".into()
    } else {
        files.join(", ")
    }
}

/// Drills of the LIVE list with the official library, nothing sent (https://decuma.de/en/docs/developers/verification, "ERiC drills"):
/// the worker, its listener and the server killed in the middle, and a database restored from before a
/// recorded attempt. Each time the journal says exactly what is known and a restart sends nothing again.
/// Needs DECUMA_ERIC_HOME (pinned release), DECUMA_ELSTER_HERSTELLER_ID, DECUMA_ELSTER_TESTZERTIFIKAT(_PIN)
/// (the official test certificate) and DECUMA_ERIC_DRILL_WORKER (absolute path of decuma-eric-worker).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "drill with the official ELSTER library, by hand: https://decuma.de/en/docs/developers/verification"]
async fn drill_the_real_library_killed_and_restored_files_nothing_twice() {
    use base64::Engine as _;
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set"));
    let (home, bin) = (var("DECUMA_ERIC_HOME"), var("DECUMA_ERIC_DRILL_WORKER"));
    let pfx = std::fs::read(var("DECUMA_ELSTER_TESTZERTIFIKAT")).unwrap();
    let pin = std::fs::read_to_string(var("DECUMA_ELSTER_TESTZERTIFIKAT_PIN")).unwrap();
    let dir = std::env::temp_dir().join(format!("decuma-drill-{}", Uuid::new_v4().simple()));
    let journal = dir.join("journal");
    std::fs::create_dir_all(&journal).unwrap();
    std::fs::set_permissions(&journal, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut jail = Jail::start(&dir, &bin, 0);
    let worker = decuma_ports::eric::Worker::from_vars(|k| match k {
        "DECUMA_ERIC_HOME" => Some(home.clone()),
        "DECUMA_ELSTER_HERSTELLER_ID" => std::env::var(k).ok(),
        "DECUMA_ERIC_WORKER" => Some(format!("unix:{}", dir.join("worker.sock").display())),
        "DECUMA_ERIC_MODE" => Some("live".into()),
        "DECUMA_ERIC_JOURNAL" => Some(journal.display().to_string()),
        "DECUMA_ERIC_NOTICE_URL" => Some("https://example.org/notice".into()),
        _ => None,
    })
    .unwrap();
    let mut i = start("2026-04-02T09:00:00Z", None).await;
    i.app.exec.registry = Arc::new(decuma_server::registry("eric").unwrap());
    i.app = i.app.clone().mit_eric(Arc::new(worker));
    i.url = common::serve(&i.app).await;
    let certificate = json!({ "content": base64::engine::general_purpose::STANDARD.encode(&pfx), "pin": pin.trim(),
        "password": PASSWORT, "notice_acknowledged": true });
    let mandant = async |email: &str| {
        let (t, m) = i.eric_gmbh(email).await;
        // The first official test number of the test Finanzamt 9198 (ERiC-Entwicklerhandbuch, Tabelle 6-5).
        let nr = json!({ "steuernummer": format!("{}{}", "9198", "011310010") });
        i.ok(&t, &m, "master_data.set", nr).await;
        i.ok(&t, &m, "elster.certificate_set", certificate.clone()).await;
        assert_eq!(i.freigeben(&t, &m, "ustva-2026-03").await.0, 200);
        (t, m)
    };
    let transmit = |url: String, t: String, m: String| {
        let http = i.http.clone();
        tokio::spawn(async move {
            let p = json!({ "payload": { "meldung": "ustva-2026-03", "weg": "eric" } });
            let r = http
                .post(format!("{url}/v1/commands/filing.transmit"))
                .bearer_auth(t)
                .header("decuma-mandant", m);
            match r.json(&p).send().await {
                Ok(r) => (r.status().as_u16(), r.json::<Value>().await.unwrap_or(Value::Null)),
                Err(e) => (0, json!(e.to_string())),
            }
        })
    };

    // 1. The worker killed mid-send, while its connection hangs. A copy of the database is taken before (4.).
    let (t1, m1) = mandant("drill-worker@example.com").await;
    let backup = dir.join("before.dump");
    let dump = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "docker exec decuma-pg pg_dump -U postgres -Fc {} > {}",
            i.db.name,
            backup.display()
        ))
        .status()
        .unwrap();
    assert!(dump.success());
    let send = transmit(i.url.clone(), t1.clone(), m1.clone());
    until("the library reached the network", 120, || jail.connections() == 1).await;
    let killed = Jail::kill(jail.workers());
    let (s, r) = send.await.unwrap();
    println!(
        "DRILL 1 worker killed mid-send ({} killed): {s} {} | journal: {}",
        killed.len(),
        r["state"],
        journal_says(&journal, &m1)
    );
    assert_eq!((s, r["state"].as_str()), (200, Some("unknown")), "{r}");
    let (s, r) = i.eric(&t1, &m1).await;
    println!("DRILL 1 again: {s} {} | connections {}", r["code"], jail.connections());
    assert_eq!((s, jail.connections()), (409, 1), "{r}");

    // 2. The listener killed while it validates: nothing leaves, nothing is recorded as begun.
    let (t2, m2) = mandant("drill-listener@example.com").await;
    let send = transmit(i.url.clone(), t2.clone(), m2.clone());
    until("a worker runs", 60, || !jail.workers().is_empty()).await;
    let killed = Jail::kill(jail.listener());
    let (s, r) = send.await.unwrap();
    let n = jail.stop();
    println!(
        "DRILL 2 listener killed ({killed:?}) mid-validation: {s} {} {} | journal: {} | connections {n}",
        r["state"],
        r["code"],
        journal_says(&journal, &m2)
    );
    assert_eq!(n, 1, "nothing left");
    jail = Jail::start(&dir, &bin, n);
    let (s, r) = i.eric(&t2, &m2).await;
    println!(
        "DRILL 2 after a restart of the listener: {s} {} | journal: {}",
        r["state"],
        journal_says(&journal, &m2)
    );

    // 3. The server killed mid-send: its runtime ends at once, its connections close, the worker goes on.
    let (t3, m3) = mandant("drill-server@example.com").await;
    let before = jail.connections();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (app, app_options, clock) = (i.app.clone(), i.db.app.clone(), i.clock.clone());
    rt.spawn(async move {
        let mut app = app;
        let pool = decuma_store::connect_with(app_options).await.unwrap();
        app.exec.pool = pool.clone();
        app.auth = Arc::new(decuma_mandant::Zugang { pool, clock });
        tx.send(common::serve(&app).await).unwrap();
        std::future::pending::<()>().await;
    });
    let killed_server = rx.await.unwrap();
    let send = transmit(killed_server, t3.clone(), m3.clone());
    until("the library reached the network", 120, || {
        jail.connections() == before + 1
    })
    .await;
    rt.shutdown_background();
    let (s, _) = send.await.unwrap();
    println!(
        "DRILL 3 server killed mid-send: caller got {s} | journal: {}",
        journal_says(&journal, &m3)
    );
    let (s, r) = i.eric(&t3, &m3).await;
    let attempts = i
        .q(&t3, &m3, "filing.attempts", json!({ "meldung": "ustva-2026-03" }))
        .await;
    println!(
        "DRILL 3 after the restart: {s} {} | attempts {attempts} | connections {}",
        r["code"],
        jail.connections()
    );
    assert_eq!((s, jail.connections()), (409, before + 1), "{r}");

    // 4. Restore: the database from before attempt 1 (dump above) under a new server, the journal kept.
    let restored = format!("{}_restored", i.db.name);
    let restore = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!(
            "docker exec decuma-pg createdb -U postgres -T template0 {restored} && docker exec -i decuma-pg pg_restore -U postgres --no-owner --role=postgres -d {restored} < {}",
            backup.display()
        ))
        .status()
        .unwrap();
    assert!(restore.success());
    let pool = decuma_store::connect_with(i.db.app.clone().database(&restored))
        .await
        .unwrap();
    let mut app = i.app.clone();
    app.exec.pool = pool.clone();
    app.auth = Arc::new(decuma_mandant::Zugang {
        pool,
        clock: i.clock.clone(),
    });
    let url = common::serve(&app).await;
    let before = jail.connections();
    let (s, r) = transmit(url.clone(), t1.clone(), m1.clone()).await.unwrap();
    println!(
        "DRILL 4 restored database, transmit again: {s} {} {} | journal: {} | connections {}",
        r["code"],
        r["detail"],
        journal_says(&journal, &m1),
        jail.connections()
    );
    assert_eq!((s, jail.connections()), (409, before), "{r}");
    let hand = json!({ "payload": { "meldung": "ustva-2026-03", "weg": "von_hand" } });
    let r = i
        .http
        .post(format!("{url}/v1/commands/filing.transmit"))
        .bearer_auth(&t1)
        .header("decuma-mandant", &m1)
        .json(&hand)
        .send()
        .await
        .unwrap();
    println!("DRILL 4 by hand on the restored database: {}", r.status());
    assert_eq!(r.status().as_u16(), 409);
    jail.stop();
    let _ = std::process::Command::new("docker")
        .args(["exec", "decuma-pg", "dropdb", "-U", "postgres", "--force", &restored])
        .status();
    let _ = std::fs::remove_dir_all(&dir);
    i.ende().await;
}
