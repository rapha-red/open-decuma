//! Filing 2 (#127): the Zusammenfassende Meldung by hand, its Fristen, and the upload files: one
//! test per acceptance criterion without a screen, against a local instance with the clock set; no
//! test needs the network. Amounts and USt-IdNrn. are synthetic. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_core::{Clock as _, SettableClock};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};
use sqlx::{Connection as _, PgConnection};

const FR: &str = "FR12345678901"; // leakguard: allow (format pattern of the kb)
const NL: &str = "NL123456789B01"; // leakguard: allow (format pattern of the kb)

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
    geheimnisse: std::sync::Mutex<std::collections::HashMap<String, String>>,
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
        geheimnisse: Default::default(),
    }
}

#[allow(dead_code)]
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
            .geheimnisse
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
    /// A monthly GmbH with Steuernummer, USt-IdNr. and sender address, the Organkreis answered;
    /// `ku`: Kleinunternehmer, `art`: soll or ist.
    async fn mandant(&self, email: &str, ku: bool, art: &str) -> (String, String) {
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
        self.geheimnisse.lock().unwrap().insert(email.into(), g);
        let (s, r) = self
            .post(
                "/v1/commands/mandant.create",
                Some(&t),
                None,
                json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        let m = r["mandant_id"].as_str().unwrap().to_string();
        self.ok(
            &t,
            &m,
            "master_data.set",
            json!({ "steuernummer": "Muster-Steuernummer", "ust_idnr": format!("DE{}", "0".repeat(9)) }),
        )
        .await;
        self.ok(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2026-01-01", "besteuerungsart": art, "voranmeldungszeitraum": "monat", "kleinunternehmer": ku }),
        )
        .await;
        self.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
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
            .ok(t, m, "invoice.create_draft", json!({ "customer_id": kunde, "leistungsdatum": leistung,
                "line_items": [{ "name": "Beratung", "quantity": "1", "unit": "Stunde", "net_price": netto, "category": "erloes_eu_unternehmer" }] }))
            .await;
        self.ok(t, m, "invoice.issue", json!({ "invoice_id": e["invoice_id"] }))
            .await
    }
    /// Storno of a Rechnung wrong from the start: it counts in the original's period.
    async fn storno(&self, t: &str, m: &str, r: &Value) {
        let s = self
            .ok(
                t,
                m,
                "invoice.storno",
                json!({ "invoice_id": r["invoice_id"], "reason": "neu_ausstellen" }),
            )
            .await;
        self.ok(t, m, "invoice.issue", json!({ "invoice_id": s["invoice_id"] }))
            .await;
    }
    async fn zm(&self, t: &str, m: &str, meldung: &str) -> Value {
        self.q(t, m, "zusammenfassende_meldung.get", json!({ "meldung": meldung }))
            .await
    }
    async fn zm_freigeben(&self, t: &str, m: &str, meldung: &str) -> (u16, Value) {
        let l = self.zm(t, m, meldung).await;
        self.cmd(
            t,
            m,
            "zusammenfassende_meldung.release",
            json!({ "meldung": meldung, "hash": l["stand_hash"], "checked": true }),
        )
        .await
    }
    /// Release, start by hand and record the Transferticket.
    async fn zm_uebermitteln(&self, t: &str, m: &str, meldung: &str, ticket: &str) {
        let (s, r) = self.zm_freigeben(t, m, meldung).await;
        assert_eq!(s, 200, "{r}");
        self.ok(t, m, "zusammenfassende_meldung.transmit", json!({ "meldung": meldung }))
            .await;
        self.ok(
            t,
            m,
            "zusammenfassende_meldung.mark_as_transmitted",
            json!({ "meldung": meldung, "transferticket": ticket }),
        )
        .await;
    }
    async fn va_uebermitteln(&self, t: &str, m: &str, meldung: &str) {
        let l = self.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
        self.ok(
            t,
            m,
            "filing.release",
            json!({ "meldung": meldung, "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true }),
        )
        .await;
        self.ok(
            t,
            m,
            "filing.transmit",
            json!({ "meldung": meldung, "weg": "von_hand" }),
        )
        .await;
        self.ok(
            t,
            m,
            "filing.mark_as_transmitted",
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
    let oktober = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-10" })).await;
    let november = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-11" })).await;
    assert_eq!((kz21(&oktober), kz21(&november)), (json!("9100"), json!("5000")));

    let t = i.uhr("2027-01-05T09:00:00Z", "zm@example.com").await;
    // The prototype's route spells the quarter in lower case.
    let z = i.zm(&t, &m, "zm-2026-q4").await;
    assert_eq!(z["meldung"], "zm-2026-Q4");
    let zeilen: Vec<(String, String, String)> = z["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["ust_idnr"].as_str().unwrap().into(),
                l["kind"].as_str().unwrap().into(),
                l["amount"].as_str().unwrap().into(),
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
        (z["total"].as_str(), z["state"].as_str()),
        (Some("14100"), Some("entwurf"))
    );
    assert_eq!(z["frist"]["due_on"], "2027-01-25");
    assert!(z["frist"]["payment_until"].is_null(), "no payment: {}", z["frist"]);

    // Fristen: the ZM of the quarter with a turnover only; the Schonfrist beside the payment.
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2026 })).await;
    let zm: Vec<&Value> = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["meldungsart"] == "zusammenfassende_meldung")
        .collect();
    assert_eq!(zm.len(), 1, "{zm:?}");
    assert_eq!(
        (zm[0]["period"]["kennung"].as_str(), zm[0]["due_on"].as_str()),
        (Some("2026-Q4"), Some("2027-01-25"))
    );
    let va = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["period"]["kennung"] == "2026-10")
        .unwrap();
    assert_eq!(
        (va["payment_until"].as_str(), va["schonfrist_until"].as_str()),
        (Some("2026-11-10"), Some("2026-11-13"))
    );

    // The upload files: not released, then no confirmed layout.
    let datei =
        |name: &'static str, meldung: &'static str| i.post(name, Some(&t), Some(&m), json!({ "meldung": meldung }));
    let (s, e) = datei("/v1/queries/zusammenfassende_meldung.file", "zm-2026-Q4").await;
    assert_eq!((s, e["next_step"].as_str()), (409, Some("erst freigeben")), "{e}");
    let (s, e) = datei("/v1/queries/filing.file", "ustva-2026-10").await;
    assert_eq!((s, e["next_step"].as_str()), (409, Some("erst freigeben")), "{e}");

    let (s, r) = i.zm_freigeben(&t, &m, "zm-2026-Q4").await;
    assert_eq!(s, 200, "{r}");
    let (s, e) = datei("/v1/queries/zusammenfassende_meldung.file", "zm-2026-Q4").await;
    assert_eq!((s, e["next_step"].as_str()), (409, Some("von Hand übertragen")), "{e}");
    let b = i
        .q(
            &t,
            &m,
            "zusammenfassende_meldung.input_sheet",
            json!({ "meldung": "zm-2026-Q4" }),
        )
        .await;
    assert_eq!(
        (b["rows"].as_array().unwrap().len(), b["berichtigung"].as_bool()),
        (2, Some(false)),
        "{b}"
    );
    i.ok(
        &t,
        &m,
        "zusammenfassende_meldung.transmit",
        json!({ "meldung": "zm-2026-Q4" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "zusammenfassende_meldung.mark_as_transmitted",
        json!({ "meldung": "zm-2026-Q4", "transferticket": "et-zm-q4" }),
    )
    .await;
    let l = i.q(&t, &m, "filing.list", json!({})).await;
    let zeile = l["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["meldung"] == "zm-2026-Q4")
        .unwrap();
    assert_eq!(
        (zeile["state"].as_str(), zeile["amount"].as_str()),
        (Some("uebermittelt"), Some("14100")),
        "{zeile}"
    );

    // Paid a quarter later: the payment changes neither the Meldung nor Kennzahl 21.
    let t = i.uhr("2027-02-10T09:00:00Z", "zm@example.com").await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": offen["open_item_id"] }], "date": "2027-02-10", "weg": "bank" }),
    )
    .await;
    assert_eq!(i.zm(&t, &m, "zm-2026-Q4").await["state"], "uebermittelt");
    let november = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-11" })).await;
    assert_eq!(kz21(&november), json!("5000"));
    i.ende().await;
}

/// The way eric (ADR 0055) of the Zusammenfassende Meldung: what is released names the declarant; an
/// open input sheet blocks it until a person says so; an accepted transmission that is not recorded
/// refuses a record from elsewhere and is taken over, nothing is sent twice.
#[tokio::test(flavor = "multi_thread")]
async fn zm_on_the_way_eric() {
    use decuma_ports::eric::Seen;
    let mut i = start("2026-11-20T09:00:00Z").await;
    i.app.exec.registry = Arc::new(decuma_server::registry("eric").unwrap());
    let (app, fake) = i.app.clone().mit_eric_fake();
    i.url = common::serve(&app).await;
    i.app = app;
    fake.live.store(true, std::sync::atomic::Ordering::SeqCst);
    let sent = || {
        let s = fake.seen.lock().unwrap();
        s.iter().filter(|s| matches!(s, Seen::Send(..))).count()
    };
    let mut db = PgConnection::connect_with(&i.db.admin).await.unwrap();
    for settled in [false, true] {
        let email = format!("zm-eric-{settled}@example.com");
        i.clock.set("2026-11-20T09:00:00Z".parse().unwrap());
        let (t, m) = i.mandant(&email, false, "soll").await;
        let address = json!({ "street": "Musterstrasse 1", "postal_code": "12345", "city": "Musterstadt" });
        i.ok(&t, &m, "master_data.set", address).await;
        let fr = i.eu_kunde(&t, &m, "FR", FR).await;
        i.leistung(&t, &m, &fr, "2026-10-15", "9100.00").await;
        let t = i.uhr("2027-01-05T09:00:00Z", &email).await;
        let mut p12 = vec![0x30, 0x82, 0x01, 0x00];
        p12.extend([7u8; 256]);
        let p12 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, p12);
        i.ok(
            &t,
            &m,
            "elster.certificate_set",
            json!({ "content": p12, "pin": "pin-1234", "password": PASSWORT, "notice_acknowledged": true }),
        )
        .await;
        let z = "zm-2026-Q4";
        let l = i.zm(&t, &m, z).await;
        let ways: Vec<_> = l["wege"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| (&w["weg"], &w["mode"]))
            .collect();
        assert_eq!(
            ways,
            [(&json!("von_hand"), &Value::Null), (&json!("eric"), &json!("live"))]
        );
        assert_eq!(l["stand"]["declarant"]["recipient"]["number"], "BF", "{l}");
        let eric = json!({ "meldung": z, "weg": "eric" });
        if !settled {
            assert_eq!(i.zm_freigeben(&t, &m, z).await.0, 200);
            i.ok(&t, &m, "master_data.set", json!({ "city": "Beispielstadt" }))
                .await;
            let (s, r) = i.cmd(&t, &m, "zusammenfassende_meldung.transmit", eric.clone()).await;
            assert_eq!(s, 409, "another address is another release: {r}");
        }
        assert_eq!(i.zm_freigeben(&t, &m, z).await.0, 200);
        if settled {
            sqlx::query(
                "with a as (insert into eric_attempt (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, hash, mode,
                   dataset_sha256, certificate_id, actor, started_at, attempt_no)
                 select f.mandant_id, f.id, f.meldung, 'zusammenfassende_meldung', '2026-10-01', '2026-12-31', f.version, f.id, f.hash, 'live', f.hash, f.id,
                   f.actor, now(), 1 from meldung_freigabe f where f.mandant_id = $1 returning mandant_id, id)
                 insert into eric_attempt_result (mandant_id, attempt_id, outcome, transferticket, protocol, at)
                 select mandant_id, id, 'accepted', 'et-frueher', '{}', now() from a",
            )
            .bind(m.parse::<decuma_core::Uuid>().unwrap())
            .execute(&mut db)
            .await
            .unwrap();
            let p = json!({ "meldung": z, "transmitted_on": "2027-01-04", "transferticket": "et-x", "rows": [] });
            let (s, r) = i.cmd(&t, &m, "zusammenfassende_meldung.record_external", p).await;
            assert_eq!(s, 409, "{r}");
            let p = json!({ "meldung": z, "transferticket": "et-hand" });
            let (s, r) = i.cmd(&t, &m, "zusammenfassende_meldung.mark_as_transmitted", p).await;
            assert_eq!(s, 409, "{r}");
            let p = json!({ "meldung": z });
            let r = i.ok(&t, &m, "zusammenfassende_meldung.transmit", p).await;
            let got = (r["state"].as_str(), r["transferticket"].as_str());
            assert_eq!(got, (Some("angenommen"), Some("et-frueher")), "{r}");
            assert_eq!(sent(), 1, "nothing was sent again");
        } else {
            let p = json!({ "meldung": z });
            i.ok(&t, &m, "zusammenfassende_meldung.transmit", p).await;
            let (s, r) = i.cmd(&t, &m, "zusammenfassende_meldung.transmit", eric.clone()).await;
            assert_eq!((s, sent()), (409, 0), "the input sheet is open: {r}");
            let mut p = eric.clone();
            p["not_filed_by_hand"] = json!(true);
            let r = i.ok(&t, &m, "zusammenfassende_meldung.transmit", p).await;
            assert_eq!(r["state"], "angenommen", "{r}");
            let last = fake.seen.lock().unwrap().last().cloned();
            assert!(
                matches!(last, Some(Seen::Send(_, d)) if d.datenart == "ZMDO" && d.xml.contains("<ort>Beispielstadt</ort>"))
            );
            let (s, _) = i.cmd(&t, &m, "zusammenfassende_meldung.transmit", eric).await;
            assert_eq!((s, sent()), (409, 1));
        }
        assert_eq!(i.zm(&t, &m, z).await["state"], "uebermittelt");
    }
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
            "/v1/queries/closing.workbook",
            Some(&t),
            Some(&m),
            json!({ "year": 2026 }),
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
        .post(format!("{}/v1/files", i.url))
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
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let ohne = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster GmbH", "belegdatum": "2026-11-12", "leistungsdatum": "2026-11-12",
            "rechnungsnummer": "A-1", "rows": [{ "category": "erloes_eu_unternehmer", "netto": "300.00", "steuersatz": "0" }] } }))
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
        .q(&t, &m, "buchung.get", json!({ "buchung_id": ohne["buchung_id"] }))
        .await["number"]
        .clone();
    let detail = e["detail"].as_str().unwrap();
    assert!(
        detail.contains(&format!("Buchung {nr} (")) && detail.contains("A-1"),
        "{e}"
    );
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": ohne["buchung_id"] }))
        .await;
    // October was transmitted; a service of October recorded now breaks the equality.
    let spaet = i.leistung(&t, &m, &fr, "2026-10-20", "500.00").await;
    let nummer = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": spaet["buchung_id"] }))
        .await["number"]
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
        (z["abgleich"].clone(), z["total"].as_str()),
        (json!([]), Some("3000")),
        "{z}"
    );
    assert_eq!(z["rows"][0]["exakt"], "1000.40", "{z}");
    i.zm_uebermitteln(&t, &m, "zm-2026-Q4", "et-zm-1").await;

    // Berichtigung: the Storno of the first Rechnung changes the line of FR only.
    let t = i.uhr("2027-02-03T09:00:00Z", "zm2@example.com").await;
    i.storno(&t, &m, &erste).await;
    let z = i.zm(&t, &m, "zm-2026-Q4").await;
    assert_eq!(
        (z["state"].as_str(), z["version"].as_i64()),
        (Some("berichtigung_noetig"), Some(2)),
        "{z}"
    );
    assert_eq!(
        z["meldezeilen"],
        json!([{ "ust_idnr": FR, "kind": "S", "amount": "0" }])
    );
    assert_eq!(
        (z["erkannt_am"].as_str(), z["berichtigung_bis"].as_str()),
        (Some("2027-02-03"), Some("2027-03-03"))
    );
    // The transmitted October now differs: the Berichtigung waits for its Voranmeldung.
    assert_eq!(z["release_missing"]["code"], "abgleich", "{z}");

    let (t2, m2) = i.mandant("ku@example.com", true, "soll").await;
    let (s, e) = i
        .post(
            "/v1/queries/zusammenfassende_meldung.get",
            Some(&t2),
            Some(&m2),
            json!({ "meldung": "zm-2026-Q4" }),
        )
        .await;
    assert_eq!(e["code"], "not_allowed", "{s} {e}");
    i.ende().await;
}
