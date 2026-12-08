//! Verwaltung 1 (#134): one test per acceptance criterion of the Commands, against a local
//! instance with the clock set. The Muster GmbH of the kb, synthetic. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::{Arc, Mutex};

use decuma_core::{Clock as _, SettableClock, Uuid};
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
    secrets: Mutex<std::collections::HashMap<String, String>>,
}

async fn start(zeit: &str) -> I {
    seeded(zeit, None).await.0
}

/// The instance at `zeit` on a copy of the seeded template of `seed` (with the seed's variables),
/// or on an empty database.
async fn seeded(zeit: &str, seed: Option<&str>) -> (I, std::collections::BTreeMap<String, String>) {
    let o = common::open(zeit, seed).await;
    let i = I {
        url: common::serve(&o.app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app: o.app,
        clock: o.clock,
        http: reqwest::Client::new(),
        secrets: Default::default(),
    };
    (i, o.vars)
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
    /// A Command with its rationale (the basis of a decision).
    async fn decide(&self, t: &str, m: &str, name: &str, p: Value, rationale: &str) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}/v1/commands/{name}", self.url))
            .json(&json!({ "payload": p, "rationale": rationale }))
            .header("accept-language", "de")
            .bearer_auth(t)
            .header("decuma-mandant", m)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }
    /// A team member invited with Verwalten, signed in.
    async fn mitglied(&self, t: &str, m: &str, email: &str) -> String {
        let e = self
            .ok(
                t,
                m,
                "access.invite",
                json!({ "email": email, "permissions": { "verwalten": true } }),
            )
            .await;
        let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
        let (s, reg) = self
            .post(
                "/v1/commands/invitation.register",
                None,
                None,
                json!({ "token": token, "password": PASSWORT }),
            )
            .await;
        assert_eq!(s, 200, "{reg}");
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        let confirm = json!({ "token": link.split("token=").nth(1).unwrap() });
        self.post("/v1/commands/account.confirm_email", None, None, confirm)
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
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        t
    }
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.post(&format!("/v1/queries/{name}"), Some(t), Some(m), p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn account(&self, email: &str) -> String {
        self.post(
            "/v1/commands/account.register",
            None,
            None,
            json!({ "email": email, "password": PASSWORT }),
        )
        .await;
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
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
        t
    }
    /// A new session of a registered Account (after the clock moved past the old one).
    async fn anmelden(&self, email: &str) -> String {
        let g = self.secrets.lock().unwrap()[email].clone();
        let code = decuma_mandant::totp_code(&g, self.clock.now());
        let (_, r) = self
            .post(
                "/v1/commands/session.sign_in",
                None,
                None,
                json!({ "email": email, "password": PASSWORT, "code": code }),
            )
            .await;
        r["token"].as_str().unwrap().into()
    }
    /// A GmbH under Soll with a Steuernummer, the Land NW and the Organkreis answered "nein".
    async fn gmbh(&self, email: &str, vaz: &str) -> (String, String) {
        self.gmbh_mit(email, vaz, "skr04").await
    }
    async fn gmbh_mit(&self, email: &str, vaz: &str, kontenrahmen: &str) -> (String, String) {
        self.gesellschaft(email, vaz, kontenrahmen, "gmbh").await
    }
    async fn gesellschaft(&self, email: &str, vaz: &str, kontenrahmen: &str, rechtsform: &str) -> (String, String) {
        let t = self.account(email).await;
        let (_, r) = self
            .post(
                "/v1/commands/mandant.create",
                Some(&t),
                None,
                json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": rechtsform, "kontenrahmen": kontenrahmen }),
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
            json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": vaz,
                    "kleinunternehmer": false, "finanzamt_land": "NW" }),
        )
        .await;
        self.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
        (t, m)
    }
    /// An API-Schlüssel of the Inhaber with the given Freigabeklassen.
    async fn schluessel(&self, t: &str, m: &str, klassen: Value) -> String {
        let k = self
            .ok(
                t,
                m,
                "api_key.create",
                json!({ "name": "Agent", "approval_classes": klassen }),
            )
            .await;
        k["token"].as_str().unwrap().to_string()
    }
    /// The result of beleg.deliver (beleg_id, case_id).
    async fn einliefern(&self, t: &str, m: &str, text: &str) -> Value {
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

fn kz<'a>(m: &'a Value, k: &str) -> &'a Value {
    m["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == k)
        .unwrap()
}

/// The Voranmeldungen 2026 of the Muster GmbH, Kennzahl 83 of kb umsatzsteuer/dauerfristverlaengerung.md
/// ("Durchgerechnetes Beispiel", Schritt 1), recorded as filed elsewhere: 35.416,00 in total.
async fn voranmeldungen_2026(i: &I, t: &str, m: &str) {
    let kz83 = [
        "3448.50", "2656.20", "3481.00", "2660.00", "3412.40", "2977.30", "3243.30", "3572.00", "3832.30", "969.00",
        "1672.00", "3492.00",
    ];
    for (n, w) in kz83.iter().enumerate() {
        i.ok(
            t,
            m,
            "filing.record_external",
            json!({ "meldung": format!("ustva-2026-{:02}", n + 1), "transmitted_on": "2027-01-11",
                    "transferticket": format!("et-{n}"), "werte": { "83": w } }),
        )
        .await;
    }
}

/// The Antrag auf Dauerfristverlängerung as a Meldung (I-12; kb umsatzsteuer/dauerfristverlaengerung.md,
/// "Durchgerechnetes Beispiel", case vw-svz-001): Kennzahl 38 = 35.416,00 / 11 -> 3.220, due
/// 10.02.2027. A setting never sets it; an API-Schlüssel never releases it; a human with the second
/// factor does, for exactly the hash. After the Transferticket it is locked, the Fristen of 2027
/// move by a month, December deducts the stored 3.220 in Kennzahl 39. A quarterly filer files the
/// Antrag without Kennzahl 38. An Antrag after 10.02. is refused with the next year as next step.
#[tokio::test]
async fn slow_dauerfristverlaengerung_als_meldung() {
    let i = start("2027-01-20T09:00:00Z").await;
    let (t, m) = i.gmbh("dfv@example.com", "monat").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2027-01-01", "dauerfristverlaengerung": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    voranmeldungen_2026(&i, &t, &m).await;
    let d = i
        .q(&t, &m, "dauerfristverlaengerung.get", json!({ "year": 2027 }))
        .await;
    assert_eq!(
        (
            d["kind"].as_str(),
            d["sondervorauszahlung"]["bemessungsgrundlage"].as_str(),
            d["sondervorauszahlung"]["kz38"].as_str(),
            d["bis"].as_str(),
            d["state"].as_str()
        ),
        (
            Some("monatlich"),
            Some("35416.00"),
            Some("3220"),
            Some("2027-02-10"),
            Some("entwurf")
        ),
        "{d}"
    );
    let frei = json!({ "year": 2027, "hash": d["stand_hash"], "checked": true });

    // Not by an API-Schlüssel, whatever its classes.
    let k = i.schluessel(&t, &m, json!(["filing", "ledger_write"])).await;
    let (s, r) = i.cmd(&k, &m, "dauerfristverlaengerung.release", frei.clone()).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");

    i.ok(&t, &m, "dauerfristverlaengerung.release", frei.clone()).await;
    let u = i
        .ok(&t, &m, "dauerfristverlaengerung.transmit", json!({ "year": 2027 }))
        .await;
    assert!(u["eingabeblatt"].to_string().contains("3220"), "{u}");
    let v = i
        .ok(
            &t,
            &m,
            "dauerfristverlaengerung.mark_as_transmitted",
            json!({ "year": 2027, "transferticket": "et-dfv-2027" }),
        )
        .await;
    assert_eq!(
        (
            v["valid_from"].as_str(),
            v["sondervorauszahlung"].as_str(),
            v["payment_until"].as_str()
        ),
        (Some("2027-01-01"), Some("3220"), Some("2027-02-10"))
    );
    let (s, r) = i.cmd(&t, &m, "dauerfristverlaengerung.release", frei).await;
    assert_eq!(
        (s, r["code"].as_str()),
        (409, Some("conflict")),
        "locked after the Übermittlung: {r}"
    );

    // kb "Schritt 3": January 2027 due 10.03.2027, February 12.04.2027.
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    let ab: Vec<&str> = f["fristen"].as_array().unwrap()[..2]
        .iter()
        .map(|f| f["due_on"].as_str().unwrap())
        .collect();
    assert_eq!(ab, ["2027-03-10", "2027-04-12"]);
    // The form of 2027 is built from its release day (01.02.2027); December deducts the amount.
    let (s, r) = i
        .post(
            "/v1/queries/filing.get",
            Some(&t),
            Some(&m),
            json!({ "meldung": "ustva-2027-12" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.clock.set("2027-02-01T09:00:00Z".parse().unwrap());
    let dez = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2027-12" })).await;
    assert_eq!(kz(&dez, "39")["gemeldet"], "3220.00");
    i.clock.set("2027-01-20T09:00:00Z".parse().unwrap());

    // Quarterly: the Antrag without Kennzahl 38.
    let (t2, m2) = i.gmbh("quartal@example.com", "quartal").await;
    let q = i
        .q(&t2, &m2, "dauerfristverlaengerung.get", json!({ "year": 2027 }))
        .await;
    assert_eq!(
        (
            q["kind"].as_str(),
            q["sondervorauszahlung"].is_null(),
            q["bis"].as_str()
        ),
        (Some("vierteljaehrlich"), true, Some("2027-04-12")),
        "{q}"
    );

    // During the year (kb: § 48 Abs. 1 Satz 1 UStDV): on 11.02.2027 January is due already, so
    // the Antrag holds from February; one for January is refused naming February.
    i.clock.set("2027-02-11T09:00:00Z".parse().unwrap());
    let (t3, m3) = i.gmbh("spaet@example.com", "monat").await;
    voranmeldungen_2026(&i, &t3, &m3).await;
    let d = i
        .q(&t3, &m3, "dauerfristverlaengerung.get", json!({ "year": 2027 }))
        .await;
    assert_eq!(
        (
            d["valid_from"].as_str(),
            d["bis"].as_str(),
            d["sondervorauszahlung"]["kz38"].as_str()
        ),
        (Some("2027-02-01"), Some("2027-03-10"), Some("3220")),
        "{d}"
    );
    let jan = json!({ "year": 2027, "eingaben": { "ab": "2027-01-01" } });
    let dj = i.q(&t3, &m3, "dauerfristverlaengerung.get", jan).await;
    let (s, r) = i
        .cmd(
            &t3,
            &m3,
            "dauerfristverlaengerung.release",
            json!({ "year": 2027, "eingaben": { "ab": "2027-01-01" }, "hash": dj["stand_hash"], "checked": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Februar 2027"), "{r}");
    i.ok(
        &t3,
        &m3,
        "dauerfristverlaengerung.release",
        json!({ "year": 2027, "hash": d["stand_hash"], "checked": true }),
    )
    .await;
    i.ok(&t3, &m3, "dauerfristverlaengerung.transmit", json!({ "year": 2027 }))
        .await;
    let v = i
        .ok(
            &t3,
            &m3,
            "dauerfristverlaengerung.mark_as_transmitted",
            json!({ "year": 2027, "transferticket": "et-dfv-feb" }),
        )
        .await;
    assert_eq!(v["valid_from"], "2027-02-01");
    let f = i.q(&t3, &m3, "frist.list", json!({ "year": 2027 })).await;
    let ab: Vec<&str> = f["fristen"].as_array().unwrap()[..2]
        .iter()
        .map(|f| f["due_on"].as_str().unwrap())
        .collect();
    assert_eq!(
        ab,
        ["2027-02-10", "2027-04-12"],
        "January unextended, February extended"
    );
    i.ende().await;
}

/// Einreichungen (R10): "eingereicht am" is refused before the Freigabe; an API-Schlüssel
/// may prepare and change one but releases it only once the Mandant opened the row Einreichung;
/// a change of the content voids the Freigabe; the cell Regel is fixed; the same key stays refused
/// on the Freigabe of the Dauerfristverlängerung, row opened or not (it is a Meldung).
#[tokio::test]
async fn einreichung_braucht_freigabe() {
    let i = start("2027-01-20T09:00:00Z").await;
    let (t, m) = i.gmbh("einreichung@example.com", "monat").await;
    voranmeldungen_2026(&i, &t, &m).await;
    let k = i.schluessel(&t, &m, json!(["submission", "filing"])).await;
    let e = i
        .ok(
            &k,
            &m,
            "submission.prepare",
            json!({ "kind": "antrag", "formular": "fristverlaengerung",
                    "content": { "felder": [["Steuerart", "Körperschaftsteuer"], ["Jahr", "2026"]], "text": "Entwurf" } }),
        )
        .await;
    let id = e["id"].clone();
    assert_eq!(e["state"], "vorbereitet");
    let eingereicht = json!({ "id": id, "am": "2027-01-20", "referenz": "et-antrag" });
    // More attachments than the portal takes is refused before the person meets the limit there
    // (kb verwaltung/antraege-ueber-elster.md: at most 20).
    let anlagen: Vec<String> = (0..21).map(|_| Uuid::new_v4().to_string()).collect();
    let (s, r) = i
        .cmd(
            &k,
            &m,
            "submission.update",
            json!({ "id": id, "content": { "text": "Entwurf", "anlagen": anlagen } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(r["detail"].as_str().unwrap().contains("20"), "{r}");
    let (s, r) = i.cmd(&t, &m, "submission.mark_as_submitted", eingereicht.clone()).await;
    assert_eq!(
        (s, r["code"].as_str()),
        (409, Some("conflict")),
        "before the Freigabe: {r}"
    );

    let frei = |h: &Value| json!({ "id": id, "hash": h, "checked": true });
    let (s, r) = i.cmd(&k, &m, "submission.release", frei(&e["hash"])).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "row closed: {r}");

    let (s, r) = i
        .cmd(
            &t,
            &m,
            "approval_policy.set_cell",
            json!({ "approval_class": "submission", "column": "regel", "entscheidung": "darf_allein" }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (422, Some("validation")),
        "the cell Regel is fixed: {r}"
    );
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        json!({ "approval_class": "submission", "column": "api_schluessel", "entscheidung": "darf_allein" }),
    )
    .await;
    i.ok(&k, &m, "submission.release", frei(&e["hash"])).await;

    // A change voids it; released again, filed, the answer recorded.
    let e2 = i
        .ok(
            &k,
            &m,
            "submission.update",
            json!({ "id": id, "content": { "text": "Begründung" } }),
        )
        .await;
    assert_eq!(e2["state"], "vorbereitet");
    let (s, _) = i.cmd(&k, &m, "submission.mark_as_submitted", eingereicht.clone()).await;
    assert_eq!(s, 409);
    i.ok(&k, &m, "submission.release", frei(&e2["hash"])).await;
    let r = i.ok(&k, &m, "submission.mark_as_submitted", eingereicht).await;
    assert_eq!(
        (r["state"].as_str(), r["referenz"].as_str()),
        (Some("eingereicht"), Some("et-antrag"))
    );
    let r = i
        .ok(
            &t,
            &m,
            "submission.record_answer",
            json!({ "id": id, "result": "bewilligt", "am": "2027-01-20" }),
        )
        .await;
    assert_eq!(r["state"], "bewilligt");

    // The row Einreichung never covers the Dauerfristverlängerung.
    let d = i
        .q(&t, &m, "dauerfristverlaengerung.get", json!({ "year": 2027 }))
        .await;
    let (s, r) = i
        .cmd(
            &k,
            &m,
            "dauerfristverlaengerung.release",
            json!({ "year": 2027, "hash": d["stand_hash"], "checked": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let tab = i.q(&t, &m, "approval_policy.table", json!({})).await;
    let zeile = tab["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["approval_class"] == "submission")
        .unwrap();
    assert_eq!(
        (
            zeile["cells"]["api_schluessel"]["entscheidung"].as_str(),
            zeile["cells"]["regel"]["fest"].as_bool()
        ),
        (Some("darf_allein"), Some(true))
    );
    i.ende().await;
}

fn warn_codes(r: &Value) -> Vec<String> {
    r["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["code"].as_str().map(String::from))
        .collect()
}

/// Bescheide (kb verwaltung/steuerbescheid-pruefen-und-einspruch.md; vw-bescheid-002, -005, -006,
/// fristen-einspruch-001 and -014): recorded with typed values, the Einspruchsfrist of case A with
/// the assumed day of posting, three deviations, the payments and new Vorauszahlungen; the Frist is
/// listed until the Einspruch is filed. The Einspruch holds the formal parts and three empty fields;
/// an API-Schlüssel fills them. A Bescheid of a Gemeinde gets no computed day: typed, then listed.
#[tokio::test]
async fn slow_bescheid_vergleich_und_einspruch() {
    let i = start("2027-03-10T09:00:00Z").await;
    let (t, m) = i.gmbh("bescheid@example.com", "monat").await;
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2026, "kind": "jahresbescheid", "date": "2027-03-01",
                "bekanntgabeweg": "post", "angaben": {
                    "rows": { "zu_versteuerndes_einkommen": "62120.00", "koerperschaftsteuer": "9318.00", "solidaritaetszuschlag": "512.49",
                                "angerechnete_vorauszahlungen_koerperschaftsteuer": "4000.00", "abschlusszahlung_koerperschaftsteuer": "5318.00" },
                    "erklaert": { "zu_versteuerndes_einkommen": "60120.00", "koerperschaftsteuer": "9018.00", "solidaritaetszuschlag": "495.99",
                                  "vorauszahlungen_koerperschaftsteuer": "4000.00" },
                    "neue_vorauszahlungen": [{ "termin": "2027-06-10", "amount": "2254.00" }],
                    "verbunden": ["Feststellung des verbleibenden Verlustvortrags"],
                    "erlaeuterungen": "Aufwendungen von 2.000,00 nicht als Betriebsausgaben anerkannt" } }),
        )
        .await;
    assert_eq!(
        (b["einspruchsfrist"]["bekanntgabe"].as_str(), b["frist_bis"].as_str()),
        (Some("2027-03-05"), Some("2027-04-05"))
    );
    assert!(warn_codes(&b).contains(&"aufgabedatum_angenommen".into()), "{b}");
    let abw: Vec<(&str, &str)> = b["deviations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| (z["name"].as_str().unwrap(), z["deviation"].as_str().unwrap()))
        .collect();
    assert_eq!(
        abw,
        [
            ("zu versteuerndes Einkommen", "2000.00"),
            ("Körperschaftsteuer", "300.00"),
            ("Solidaritätszuschlag", "16.50")
        ]
    );
    // the lines that agree stay in "verglichen", so "no difference" has its figures
    assert!(
        b["verglichen"].as_array().unwrap().len() > abw.len()
            && b["verglichen"]
                .as_array()
                .unwrap()
                .iter()
                .any(|z| z["deviation"].as_str().is_some_and(|a| a.parse::<f64>() == Ok(0.0))),
        "{b}"
    );
    let zahl: Vec<(&str, &str, &str)> = b["payments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| {
            (
                z["name"].as_str().unwrap(),
                z["amount"].as_str().unwrap(),
                z["due"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        zahl,
        [
            ("Abschlusszahlung Körperschaftsteuer", "5318.00", "2027-04-05"),
            ("Vorauszahlung Körperschaftsteuer", "2254.00", "2027-06-10")
        ]
    );
    let frist = |r: &Value| {
        r["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["meldungsart"] == "einspruchsfrist")
            .map(|f| f["due_on"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        frist(&i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await),
        ["2027-04-05"]
    );
    // the Einspruchsfrist names its Bescheid, so the app links the single Bescheid
    let liste = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    let ef = liste["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["meldungsart"] == "einspruchsfrist")
        .unwrap();
    assert_eq!(ef["bescheid_id"], b["id"], "{liste}");
    // What needs attention names the Bescheid as its next step, and that step runs as given.
    let a = i.q(&t, &m, "attention.list", json!({ "horizon_days": 90 })).await;
    let x = a["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| {
            x["reference"]
                .as_str()
                .is_some_and(|r| r.starts_with("einspruchsfrist"))
        })
        .unwrap_or_else(|| panic!("{a}"));
    let (s, r) = i
        .post(
            &format!("/v1/queries/{}", x["next_command"].as_str().unwrap()),
            Some(&t),
            Some(&m),
            x["next_payload"].clone(),
        )
        .await;
    assert_eq!((s, &r["id"]), (200, &b["id"]), "{x} {r}");

    let e = i
        .ok(&t, &m, "einspruch.prepare", json!({ "bescheid_id": b["id"] }))
        .await;
    let ein = &e["einreichung"];
    assert!(
        ein["content"]["text"]
            .as_str()
            .unwrap()
            .starts_with("Hiermit lege ich Einspruch ein gegen den Körperschaftsteuerbescheid 2026 vom 01.03.2027"),
        "{e}"
    );
    let leer: Vec<&str> = ein["content"]["felder"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f[1] == "")
        .map(|f| f[0].as_str().unwrap())
        .collect();
    assert_eq!(leer, ["Umfang", "Begründung", "Beweismittel"]);
    assert!(e["notice"].as_str().unwrap().contains("schiebt die Zahlung nicht auf"));
    let k = i.schluessel(&t, &m, json!(["submission"])).await;
    let mut felder = ein["content"]["felder"].clone();
    felder[3][1] = json!("Die Aufwendungen sind Betriebsausgaben.");
    let e2 = i
        .ok(
            &k,
            &m,
            "submission.update",
            json!({ "id": ein["id"], "content": { "felder": felder, "text": ein["content"]["text"] } }),
        )
        .await;
    // the text to copy carries what the person filled in, whatever text came with the change
    assert!(
        e2["content"]["text"]
            .as_str()
            .unwrap()
            .contains("Begründung: Die Aufwendungen sind Betriebsausgaben."),
        "{e2}"
    );
    i.ok(
        &t,
        &m,
        "submission.release",
        json!({ "id": ein["id"], "hash": e2["hash"], "checked": true }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "submission.mark_as_submitted",
        json!({ "id": ein["id"], "am": "2027-03-10", "referenz": "et-einspruch" }),
    )
    .await;
    assert!(
        frist(&i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await).is_empty(),
        "filed: the Frist ends"
    );
    let r = i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
    assert!(warn_codes(&r).contains(&"deviations_open".into()), "{r}");

    let gem = json!({ "steuerart": "gewerbesteuer", "year": 2026, "kind": "gemeinde", "date": "2027-03-02", "bekanntgabeweg": "post" });
    let (s, r) = i.cmd(&t, &m, "bescheid.record", gem.clone()).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let mut gem = gem;
    gem["angaben"] = json!({ "rechtsbehelf": "Widerspruch", "rechtsbehelf_bis": "2027-04-06" });
    let g = i.ok(&t, &m, "bescheid.record", gem).await;
    assert!(g["einspruchsfrist"].is_null());
    assert_eq!(
        frist(&i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await),
        ["2027-04-06"]
    );
    // the declared side is the Meldung filed elsewhere once one exists, not the typed values (#134 "Comparison")
    let v = i.q(&t, &m, "bescheid.comparison", json!({ "id": b["id"] })).await;
    assert_eq!(
        (
            v["erklaert_herkunft"].as_str(),
            v["eigene"].as_u64(),
            v["folgende"].as_u64()
        ),
        (Some("eingegeben"), Some(3), Some(0)),
        "{v}"
    );
    i.ok(
        &t,
        &m,
        "koerperschaftsteuererklaerung.record_external",
        json!({ "year": 2026, "transmitted_on": "2027-02-15",
        "transferticket": "et-kst-2026", "werte": { "zu_versteuerndes_einkommen": "62120.00",
        "festzusetzende_koerperschaftsteuer": "9318.00", "festzusetzender_solidaritaetszuschlag": "512.49" } }),
    )
    .await;
    let v = i.q(&t, &m, "bescheid.comparison", json!({ "id": b["id"] })).await;
    assert_eq!(
        (v["erklaert_herkunft"].as_str(), v["eigene"].as_u64()),
        (Some("extern_abgegeben"), Some(0)),
        "{v}"
    );
    assert_eq!(v["rows"][0]["erklaert"], "62120.00", "{v}");
    i.ende().await;
}

/// #58 Bescheid erfassen: three photos of one Bescheid become one document with three pages; with
/// the fake reader the proposal names the filed Körperschaftsteuererklärung and the list offers
/// every filed Meldung; "Passt" records the read lines; without a reader the values are typed.
#[tokio::test]
async fn three_photos_become_one_bescheid_assigned_to_the_filed_meldung() {
    use decuma_belege::synthetic::Capture;
    let o = common::open("2027-03-10T09:00:00Z", None).await;
    let (app, fake) = o.app.mit_bescheid_reader_fake();
    let i = I {
        url: common::serve(&app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
        app,
        clock: o.clock,
        http: reqwest::Client::new(),
        secrets: Default::default(),
    };
    let (t, m) = i.gmbh("bescheid-lesen@example.com", "monat").await;
    for (art, werte) in [
        (
            "koerperschaftsteuererklaerung",
            json!({ "festzusetzende_koerperschaftsteuer": "9018.00" }),
        ),
        ("gewerbesteuererklaerung", json!({ "gewerbesteuer": "0.00" })),
    ] {
        i.ok(
            &t,
            &m,
            &format!("{art}.record_external"),
            json!({ "year": 2026, "transmitted_on": "2027-02-15", "transferticket": format!("et-{art}"), "werte": werte }),
        )
        .await;
    }
    let mut pages = vec![];
    for seed in 1..=3 {
        let bytes = Capture {
            seed,
            ..Default::default()
        }
        .bytes();
        let d: Value = i
            .http
            .post(format!("{}/v1/files", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .header("content-type", "image/jpeg")
            .body(bytes)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        pages.push(d["hash"].as_str().unwrap().to_string());
    }
    let read = |value: Value| json!({ "value": value, "confidence": 0.9 });
    fake.set(
        &pages[0],
        serde_json::from_value(json!({
            "steuerart": read(json!("koerperschaftsteuer")), "year": read(json!(2026)),
            "date": read(json!("2027-03-01")), "kind": read(json!("jahresbescheid")),
            "rows": [{ "key": "koerperschaftsteuer", "amount": read(json!("9318.00")) }]
        }))
        .unwrap(),
    );
    let r = i.ok(&t, &m, "bescheid.read", json!({ "pages": pages })).await;
    assert_eq!(r["pages"], 3, "{r}");
    let beleg = i.q(&t, &m, "beleg.get", json!({ "beleg_id": r["beleg_id"] })).await;
    assert_eq!(beleg["pages"].as_array().map(Vec::len), Some(3), "{beleg}");
    assert_eq!(
        (
            r["assignment"]["outcome"].as_str(),
            r["assignment"]["proposed"]["steuerart"].as_str()
        ),
        (Some("proposed"), Some("koerperschaftsteuer")),
        "{r}"
    );
    let filed: Vec<&str> = r["filed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["steuerart"].as_str().unwrap())
        .collect();
    assert_eq!(filed.len(), 2, "{r}");
    assert!(filed.contains(&"gewerbesteuer"), "{r}");
    assert_eq!(r["row_names"]["koerperschaftsteuer"], "Körperschaftsteuer");
    // "Passt": the read values are recorded and compared with the filed Erklärung
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2026, "kind": "jahresbescheid", "date": "2027-03-01",
                "bekanntgabeweg": "post", "beleg_id": r["beleg_id"], "angaben": { "rows": { "koerperschaftsteuer": "9318.00" } } }),
        )
        .await;
    assert_eq!(
        (
            b["erklaert_herkunft"].as_str(),
            b["deviations"][0]["deviation"].as_str()
        ),
        (Some("extern_abgegeben"), Some("300.00")),
        "{b}"
    );
    i.ende().await;

    // Without a reader: stored as one Bescheid, nothing read, the values typed.
    let i = start("2027-03-10T09:00:00Z").await;
    let (t, m) = i.gmbh("bescheid-tippen@example.com", "monat").await;
    let d = i.einliefern(&t, &m, "Bescheid").await;
    let hash = i.q(&t, &m, "beleg.get", json!({ "beleg_id": d["beleg_id"] })).await["pages"][0]["hash"].clone();
    let r = i.ok(&t, &m, "bescheid.read", json!({ "pages": [hash] })).await;
    assert!(r["reading"].is_null() && r["assignment"].is_null(), "{r}");
    assert_eq!(r["beleg_id"], d["beleg_id"], "the same file is the same document: {r}");
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2026, "kind": "jahresbescheid", "date": "2027-03-01",
                "bekanntgabeweg": "post", "beleg_id": r["beleg_id"] }),
        )
        .await;
    assert_eq!(b["beleg_id"], r["beleg_id"]);
    i.ende().await;
}

/// The payment plan 2027 of the Muster GmbH (kb verwaltung/steuerzahlungen-und-vorauszahlungen.md,
/// "Termine 2027"; vw-zahl-002, -004): the Voranmeldung of December 2026 due 11.01.2027; the
/// Vorauszahlungen on their shifted days without amounts until a Vorauszahlungsbescheid is
/// confirmed; a credit nine days late warns with 34,50; a row is settled once.
#[tokio::test]
async fn slow_steuerzahlungen_plan() {
    let i = start("2027-01-25T09:00:00Z").await;
    let (t, m) = i.gmbh("plan@example.com", "monat").await;
    let bk = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 3), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-12", "transmitted_on": "2027-01-08", "transferticket": "et-12", "werte": { "83": "3492.00" } }),
    )
    .await;
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    let z = p["rows"].as_array().unwrap();
    let tage: Vec<(&str, &str, &str)> = z
        .iter()
        .map(|z| {
            (
                z["name"].as_str().unwrap(),
                z["due"].as_str().unwrap(),
                z["empfaenger"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(tage[0], ("Umsatzsteuer Dezember 2026", "2027-01-11", "Finanzamt"));
    assert!(
        tage.contains(&("Gewerbesteuer-Vorauszahlung II", "2027-05-18", "Gemeinde")),
        "{tage:?}"
    );
    assert!(tage.contains(&("Gewerbesteuer-Vorauszahlung III", "2027-08-16", "Gemeinde")));
    assert_eq!(p["without_amount"], 8, "no Vorauszahlungsbescheid yet");
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2027, "kind": "vorauszahlungsbescheid", "date": "2027-01-20",
                    "bekanntgabeweg": "post", "angaben": { "neue_vorauszahlungen": [
                        { "termin": "2027-03-10", "amount": "2254.00" }, { "termin": "2027-06-10", "amount": "2254.00" } ] } }),
        )
        .await;
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    assert_eq!(p["without_amount"], 8, "an unconfirmed Bescheid changes nothing");
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    assert_eq!(p["without_amount"], 6);
    let v = i
        .ok(
            &t,
            &m,
            "tax_payment.record",
            json!({ "year": 2027, "schluessel": "ustva-2026-12", "paid_on": "2027-01-20", "bank_account_id": bk }),
        )
        .await;
    assert_eq!(
        (v["zeile"]["state"].as_str(), v["saeumniszuschlag"].as_str()),
        (Some("bezahlt"), Some("34.50"))
    );
    assert!(warn_codes(&v).contains(&"payment_after_schonfrist".into()));
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "tax_payment.record",
            json!({ "year": 2027, "schluessel": "ustva-2026-12", "paid_on": "2027-01-20" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    i.ende().await;
}

/// #218: the Vorauszahlungen a confirmed Bescheid sets are Fristen of frist.list on their due day
/// after § 108 Abs. 3 AO (vw-zahl-002: GewSt 15.05.2027 to Tuesday 18.05.), with the payment on that
/// day and no Schonfrist shown (vw-zahl-005); a day without an amount is none; a paid row is
/// erledigt; a person is reminded once within the lead time, never of a paid row.
#[tokio::test]
async fn slow_vorauszahlungen_in_den_fristen() {
    let i = start("2027-01-25T09:00:00Z").await;
    let (t, m) = i.gmbh("vzfrist@example.com", "monat").await;
    let bk = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 4), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    for (steuerart, tage, amount) in [
        ("koerperschaftsteuer", ["2027-03-10", "2027-06-10"], "2254.00"),
        ("gewerbesteuer", ["2027-05-15", "2027-08-15"], "2103.00"),
    ] {
        let b = i
            .ok(
                &t,
                &m,
                "bescheid.record",
                json!({ "steuerart": steuerart, "year": 2027, "kind": "vorauszahlungsbescheid", "date": "2027-01-20", "bekanntgabeweg": "post",
                        "angaben": { "neue_vorauszahlungen": tage.map(|d| json!({ "termin": d, "amount": amount })) } }),
            )
            .await;
        i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
    }
    let vz = |f: &Value| -> Vec<(String, String, Value, Value, String)> {
        f["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["meldungsart"] == "vorauszahlung")
            .map(|f| {
                let s = |k: &str| f[k].as_str().unwrap_or_default().to_string();
                (
                    f["period"]["kennung"].as_str().unwrap().into(),
                    s("due_on"),
                    f["payment_until"].clone(),
                    f["schonfrist_until"].clone(),
                    s("lage"),
                )
            })
            .collect()
    };
    let z = |k: &str, d: &str, lage: &str| (k.to_string(), d.to_string(), json!(d), Value::Null, lage.to_string());
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    assert_eq!(
        vz(&f),
        vec![
            z("vz-koerperschaftsteuer-2027-1", "2027-03-10", "offen"),
            z("vz-gewerbesteuer-2027-2", "2027-05-18", "offen"),
            z("vz-koerperschaftsteuer-2027-2", "2027-06-10", "offen"),
            z("vz-gewerbesteuer-2027-3", "2027-08-16", "offen"),
        ],
        "{f}"
    );
    let erinnerungen = || async {
        let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
            .await
            .unwrap();
        sqlx::query_scalar::<_, String>(
            "select payload ->> 'schluessel' from event where type = 'tax_payment.reminder' order by seq",
        )
        .fetch_all(&mut db)
        .await
        .unwrap()
    };
    // Six days ahead of 10.03. (lead time 7 days): one reminder, however often the job runs.
    i.clock.set("2027-03-04T08:00:00Z".parse().unwrap());
    decuma_arbeit::benachrichtigung::fristen_lauf(&i.app.exec)
        .await
        .unwrap();
    decuma_arbeit::benachrichtigung::fristen_lauf(&i.app.exec)
        .await
        .unwrap();
    assert_eq!(erinnerungen().await, ["vz-koerperschaftsteuer-2027-1"]);
    // Paid early: erledigt and no reminder; the passed, unpaid Gewerbesteuer names its consequence.
    i.clock.set("2027-06-01T08:00:00Z".parse().unwrap());
    let t = i.anmelden("vzfrist@example.com").await;
    i.ok(
        &t,
        &m,
        "tax_payment.record",
        json!({ "year": 2027, "schluessel": "vz-koerperschaftsteuer-2027-2", "paid_on": "2027-06-01", "bank_account_id": bk }),
    )
    .await;
    i.clock.set("2027-06-05T08:00:00Z".parse().unwrap());
    decuma_arbeit::benachrichtigung::fristen_lauf(&i.app.exec)
        .await
        .unwrap();
    assert_eq!(erinnerungen().await, ["vz-koerperschaftsteuer-2027-1"]);
    let t = i.anmelden("vzfrist@example.com").await;
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    let l = vz(&f);
    assert_eq!(l[2].4, "erledigt", "{l:?}");
    let gew = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["period"]["kennung"] == "vz-gewerbesteuer-2027-2")
        .unwrap();
    assert!(gew["folge"].as_str().unwrap().contains("Säumniszuschlag"), "{gew}");
    // The Fristen screen shows the overdue Vorauszahlung with its amount.
    assert_eq!(
        (gew["lage"].as_str(), gew["amount"].as_str()),
        (Some("abgelaufen"), Some("2103.00")),
        "{gew}"
    );
    i.ende().await;
}

/// vw-zahl-018, -019: a GmbH without a recorded Vorauszahlungsbescheid gets one hint per Steuerart and
/// year in frist.list (no Frist with an amount) until it confirms there is none; an Abschlusszahlung of
/// a confirmed Bescheid is a Frist with its amount on the due day the Bescheid states.
#[tokio::test]
async fn slow_vorauszahlungsbescheid_hinweis_und_abschlusszahlung() {
    let i = start("2027-01-25T09:00:00Z").await;
    let (t, m) = i.gmbh("vzhinweis@example.com", "monat").await;
    let art = |f: &Value, a: &str| -> Vec<(String, String)> {
        f["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["meldungsart"] == a)
            .map(|f| {
                (
                    f["period"]["kennung"].as_str().unwrap().to_string(),
                    f["amount"].as_str().unwrap_or("-").to_string(),
                )
            })
            .collect()
    };
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    let mut h = art(&f, "vorauszahlungsbescheid");
    h.sort();
    assert_eq!((h.len(), art(&f, "vorauszahlung").len()), (2, 0), "{h:?} {f}");
    i.ok(
        &t,
        &m,
        "tax_payment.confirm_no_bescheid",
        json!({ "steuerart": "koerperschaftsteuer", "year": 2027 }),
    )
    .await;
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    assert_eq!(
        art(&f, "vorauszahlungsbescheid"),
        [("gewerbesteuer-2027".to_string(), "-".to_string())],
        "{f}"
    );
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2026, "kind": "jahresbescheid", "date": "2027-07-12", "bekanntgabeweg": "post",
                    "angaben": { "rows": { "abschlusszahlung_koerperschaftsteuer": "1200.00" }, "payment_due": "2027-08-16" } }),
        )
        .await;
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    assert_eq!(
        art(&f, "steuerzahlung"),
        [(
            "Abschlusszahlung Körperschaftsteuer 2026".to_string(),
            "1200.00".to_string()
        )],
        "{f}"
    );
    let z = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["meldungsart"] == "steuerzahlung")
        .unwrap();
    assert_eq!(
        (z["due_on"].as_str(), z["remind_on"].as_str()),
        (Some("2027-08-16"), Some("2027-08-12")),
        "{z}"
    );
    i.ende().await;
}

/// vw-zahl-017 (fix33): with a SEPA-Lastschriftmandat a Vorauszahlung is erledigt only once its debit
/// is found as a Bankumsatz; without it, after the due day it stays open with a hint; a later credit
/// with the bank's return reason and the debit's end-to-end reference opens it again and names the reason.
#[tokio::test]
async fn slow_lastschrift_erst_mit_abbuchung_erledigt() {
    let i = start("2027-01-25T09:00:00Z").await;
    let (t, m) = i.gmbh("lastschrift@example.com", "monat").await;
    let bk = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 7), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    i.ok(&t, &m, "tax_payment.set_recipient",
        json!({ "steuerart": "koerperschaftsteuer", "stelle": "finanzamt", "sepa_mandat": true, "valid_from": "2027-01-01" }))
        .await;
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2027, "kind": "vorauszahlungsbescheid", "date": "2027-01-20", "bekanntgabeweg": "post",
                    "angaben": { "neue_vorauszahlungen": [{ "termin": "2027-03-10", "amount": "2254.00" }] } }),
        )
        .await;
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
    let frist = |t: String| {
        let i = &i;
        let m = m.clone();
        async move {
            let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
            let x = f["fristen"]
                .as_array()
                .unwrap()
                .iter()
                .find(|f| f["period"]["kennung"] == "vz-koerperschaftsteuer-2027-1")
                .cloned()
                .unwrap();
            (
                x["lage"].as_str().unwrap().to_string(),
                x["notice"].as_str().unwrap_or("").to_string(),
            )
        }
    };
    i.clock.set("2027-03-15T08:00:00Z".parse().unwrap());
    let t = i.anmelden("lastschrift@example.com").await;
    let (lage, hinweis) = frist(t.clone()).await;
    assert_eq!(lage, "abgelaufen");
    assert!(hinweis.starts_with("Abbuchung nicht gefunden"), "{hinweis}");
    let liefern = |von: &str, bis: &str, tag: &str, amount: &str, extra: Value| {
        let mut u = json!({ "posting_date": tag, "amount": amount, "remittance_info": "Muster-Steuernummer KSt VZ I 2027", "ende_zu_ende_referenz": "E2E-VZ1" });
        u.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        json!({ "bank_account_id": bk, "opening_balance": { "amount": von, "date": tag },
                "closing_balance": { "amount": bis, "date": tag }, "umsaetze": [u] })
    };
    i.ok(
        &t,
        &m,
        "bank_transaction.deliver",
        liefern("0.00", "-2254.00", "2027-03-10", "-2254.00", json!({})),
    )
    .await;
    assert_eq!(frist(t.clone()).await, ("erledigt".to_string(), String::new()));
    i.ok(
        &t,
        &m,
        "bank_transaction.deliver",
        liefern(
            "-2254.00",
            "0.00",
            "2027-03-12",
            "2254.00",
            json!({ "remittance_info": "Rueckbuchung", "return_reason": "AM04" }),
        ),
    )
    .await;
    let (lage, hinweis) = frist(t.clone()).await;
    assert_eq!(lage, "abgelaufen");
    assert!(hinweis.starts_with("Lastschrift zurückgegeben (AM04)"), "{hinweis}");
    i.ende().await;
}

/// The payment plan of a natürliche Person (#206; kb einkommensteuer/vorauszahlungen-natuerliche-
/// person.md, "Anwendung", Zahlungskalender 2027): no row and no Körperschaftsteuer before a confirmed
/// Bescheid; then Einkommensteuer with Kirchensteuer as the Bescheid sets it on 10.03., 10.06., 10.09.,
/// 10.12. to the Finanzamt and Gewerbesteuer to the Gemeinde, 15.05. moved to Tuesday 18.05.2027
/// (Pfingstmontag) and 15.08. to Monday 16.08.2027; a Bescheid below the minimum of § 37 Abs. 5 EStG
/// is flagged.
#[tokio::test]
async fn slow_zahlungsplan_natuerliche_person() {
    let i = start("2027-01-25T09:00:00Z").await;
    let t = i.account("person@example.com").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Max Muster", "mandantenart": "natuerliche_person", "haushalt": false,
                    "persons": [{ "first_name": "Max", "last_name": "Muster" }] }),
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let person = r["persons"][0].clone();
    i.ok(
        &t,
        &m,
        "betrieb.create",
        json!({ "name": "Handel", "person_id": person, "taetigkeitsart": "gewerbebetrieb" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "finanzamt_land": "NW" }),
    )
    .await;
    let plan = |p: &Value| -> Vec<(String, String, String, String, String)> {
        p["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["kind"] == "vorauszahlung")
            .map(|z| {
                let s = |k: &str| z[k].as_str().unwrap_or_default().to_string();
                (s("name"), s("gesetzlicher_tag"), s("due"), s("empfaenger"), s("amount"))
            })
            .collect()
    };
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    assert!(plan(&p).is_empty(), "no row without a confirmed Bescheid: {p}");
    // A person with a Gewerbebetrieb: one hint each for the Einkommensteuer and the Gewerbesteuer
    // before the first statutory day, no Frist with an amount (vw-zahl-021).
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    let mut h: Vec<(String, String)> = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["meldungsart"] == "vorauszahlungsbescheid")
        .map(|f| {
            (
                f["period"]["kennung"].as_str().unwrap().into(),
                f["due_on"].as_str().unwrap().into(),
            )
        })
        .collect();
    h.sort();
    assert_eq!(
        h,
        [
            ("einkommensteuer-2027".to_string(), "2027-03-10".to_string()),
            ("gewerbesteuer-2027".to_string(), "2027-02-15".to_string())
        ],
        "{f}"
    );
    let termine = |steuer: &str, tage: [&str; 4], amount: &str, kist: Option<&str>| {
        json!({ "steuerart": steuer, "year": 2027, "kind": "vorauszahlungsbescheid", "date": "2027-01-20", "bekanntgabeweg": "post",
                "angaben": { "neue_vorauszahlungen": tage.iter().map(|d| json!({ "termin": format!("2027-{d}"), "amount": amount, "kirchensteuer": kist })).collect::<Vec<_>>() } })
    };
    let est = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            termine(
                "einkommensteuer",
                ["03-10", "06-10", "09-10", "12-10"],
                "3000.00",
                Some("30.00"),
            ),
        )
        .await;
    let gew = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            termine("gewerbesteuer", ["02-15", "05-15", "08-15", "11-15"], "700.00", None),
        )
        .await;
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    assert!(plan(&p).is_empty(), "an unconfirmed Bescheid sets nothing");
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": est["id"] })).await;
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": gew["id"] })).await;
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    let z = |n: &str, g: &str, d: &str, e: &str, a: &str| {
        (
            n.to_string(),
            g.to_string(),
            d.to_string(),
            e.to_string(),
            a.to_string(),
        )
    };
    assert_eq!(
        plan(&p),
        vec![
            z(
                "Gewerbesteuer-Vorauszahlung I",
                "2027-02-15",
                "2027-02-15",
                "Gemeinde",
                "700.00"
            ),
            z(
                "Einkommensteuer-Vorauszahlung I",
                "2027-03-10",
                "2027-03-10",
                "Finanzamt",
                "3030.00"
            ),
            z(
                "Gewerbesteuer-Vorauszahlung II",
                "2027-05-15",
                "2027-05-18",
                "Gemeinde",
                "700.00"
            ),
            z(
                "Einkommensteuer-Vorauszahlung II",
                "2027-06-10",
                "2027-06-10",
                "Finanzamt",
                "3030.00"
            ),
            z(
                "Gewerbesteuer-Vorauszahlung III",
                "2027-08-15",
                "2027-08-16",
                "Gemeinde",
                "700.00"
            ),
            z(
                "Einkommensteuer-Vorauszahlung III",
                "2027-09-10",
                "2027-09-10",
                "Finanzamt",
                "3030.00"
            ),
            z(
                "Gewerbesteuer-Vorauszahlung IV",
                "2027-11-15",
                "2027-11-15",
                "Gemeinde",
                "700.00"
            ),
            z(
                "Einkommensteuer-Vorauszahlung IV",
                "2027-12-10",
                "2027-12-10",
                "Finanzamt",
                "3030.00"
            ),
        ]
    );
    assert!(!warn_codes(&p).contains(&"prepayment_below_minimum".into()));
    let klein = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            termine("einkommensteuer", ["03-10", "06-10", "09-10", "12-10"], "90.00", None),
        )
        .await;
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": klein["id"] })).await;
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    assert!(warn_codes(&p).contains(&"prepayment_below_minimum".into()), "{p}");
    i.ende().await;
}

/// Two refunds for Voranmeldungen filed elsewhere (03 and 04/2026) on the bank, the books taken
/// over on 1 May with a claim of 100.00, and a wage tax debit that is no row: the two rows of the
/// plan and an admin connection to the database.
async fn refunds_filed_elsewhere(i: &I, t: &str, m: &str) -> (Value, Value, sqlx::PgConnection) {
    let bk = i
        .ok(
            t,
            m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 7), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    // The books were taken over on 1 May with a claim of 100.00 (Vorsteuer 250.00 less Umsatzsteuer 150.00).
    let b = i.ok(t, m, "buchung.post", json!({ "date": "2026-05-01", "text": "Eröffnung", "eigenbeleg": { "rationale": "Übernahme", "empfaenger": "Muster GmbH", "zweck": "Eröffnung" },
        "rows": [{ "konto": "1406", "side": "debit", "amount": "250.00" }, { "konto": "3806", "side": "credit", "amount": "150.00" }, { "konto": "2900", "side": "credit", "amount": "100.00" }] })).await["buchung_id"].clone();
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    sqlx::query("set session_replication_role = replica")
        .execute(&mut db)
        .await
        .unwrap();
    sqlx::query("update buchung set erfassung = '{\"saldenvortrag\": 2026}' where id = $1::uuid")
        .bind(b.as_str().unwrap())
        .execute(&mut db)
        .await
        .unwrap();
    i.ok(t, m, "bank_transaction.deliver", json!({ "bank_account_id": bk, "opening_balance": { "amount": "0.00", "date": "2026-06-10" }, "closing_balance": { "amount": "-150.00", "date": "2026-06-10" }, "umsaetze": [
        { "posting_date": "2026-06-10", "amount": "100.00", "name": "Finanzamt", "remittance_info": "UMS.ST 03/2026 ERSTATT." },
        { "posting_date": "2026-06-10", "amount": "50.00", "name": "Finanzamt", "remittance_info": "UMS.ST 04/2026 ERSTATT." },
        { "posting_date": "2026-06-10", "amount": "-300.00", "name": "Finanzamt", "remittance_info": "LOHNSTEUER AUGUST 08/2026" }] })).await;
    let plan = i.q(t, m, "tax_payment.plan", json!({ "year": 2026 })).await;
    let rows: Vec<Value> = plan["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["kind"] == "bank")
        .cloned()
        .collect();
    assert_eq!(rows.len(), 2, "the wage tax is no row: {plan}");
    let row = |p: &str| {
        rows.iter()
            .find(|z| z["schluessel"].as_str().unwrap().ends_with(p))
            .unwrap()
            .clone()
    };
    let (maerz, april) = (row("2026-03"), row("2026-04"));
    (maerz, april, db)
}

/// A refund for a Voranmeldung filed elsewhere, from its bank line (vw-zahl-023, -024): against the opening claim up
/// to its balance, once, never against a Konto of Vorsteuer or Umsatzsteuer; the uncovered part is asked, a person
/// answers and the case ends. A debit "LOHNSTEUER AUGUST 08/2026" is no Umsatzsteuer (wage tax is no row here).
#[tokio::test]
async fn a_refund_for_a_filing_made_elsewhere_is_booked_and_asked() {
    let i = start("2026-06-12T09:00:00Z").await;
    let (t, m) = i.gmbh("erstattung@example.com", "monat").await;
    let (maerz, april, mut db) = refunds_filed_elsewhere(&i, &t, &m).await;
    let reconcile = |z: &Value, konto: Value| json!({ "year": 2026, "schluessel": z["schluessel"], "bank_transaction_id": z["candidate"], "konto": konto, "rationale": if konto.is_null() { Value::Null } else { json!("so") } });
    for konto in ["1406", "3806"] {
        let (s, r) = i
            .cmd(&t, &m, "tax_payment.reconcile", reconcile(&maerz, json!(konto)))
            .await;
        assert!(s == 422 && r.to_string().contains("Umsatzsteuerkonto"), "{konto}: {r}");
    }
    let mut other = reconcile(&maerz, Value::Null);
    other["bank_transaction_id"] = april["candidate"].clone();
    let (s, r) = i.cmd(&t, &m, "tax_payment.reconcile", other).await;
    assert!(s == 422 && r.to_string().contains("anderen Bankumsatz"), "{r}");
    let key = i.schluessel(&t, &m, json!(["ledger_write"])).await;
    assert_ne!(
        i.cmd(&key, &m, "tax_payment.reconcile", reconcile(&maerz, Value::Null))
            .await
            .0,
        200,
        "a person confirms"
    );
    i.ok(&t, &m, "tax_payment.reconcile", reconcile(&maerz, Value::Null))
        .await;
    async fn fragen(db: &mut sqlx::PgConnection) -> Vec<(decuma_core::Uuid, decuma_core::Uuid)> {
        sqlx::query_as("select id, vorgang_id from rueckfrage where art = 'reading_question' and zustand = 'offen'")
            .fetch_all(db)
            .await
            .unwrap()
    }
    assert!(fragen(&mut db).await.is_empty(), "covered by the claim");
    i.ok(&t, &m, "tax_payment.reconcile", reconcile(&april, Value::Null))
        .await;
    assert_eq!(
        i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": "3820" })).await["closing_balance"],
        "-150.00"
    );
    let f = fragen(&mut db).await;
    assert_eq!(f.len(), 1, "the claim is used up");
    let answer = json!({ "question_id": f[0].0, "answer": "opening_claim_missing" });
    assert_ne!(
        i.cmd(&key, &m, "question.answer", answer.clone()).await.0,
        200,
        "a person answers"
    );
    i.ok(&t, &m, "question.answer", answer).await;
    assert!(fragen(&mut db).await.is_empty());
    let state: String = sqlx::query_scalar("select zustand from vorgang where id = $1")
        .bind(f[0].1)
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(state, "erledigt_ohne_buchung");
    i.ende().await;
}

/// A tax payment posts one Buchung and the bank Abgleich completes it without a second (#134 block 3;
/// kb accounting/konten-je-funktion-skr03-skr04.md, "Anwendung": Umsatzsteuer-Vorauszahlungen 3820 an
/// Bank; kb jahresabschluss/beispiel-muster-gmbh-2026.md: Vorauszahlungen on 7600 and 7608; vw-zahl-001
/// 2.254,00 + 123,97). Order A: vermerken, then the Bankumsatz is offered and linked. Order B: the
/// Bankumsatz first, then the row is paid with it. A second link is refused.
#[tokio::test]
async fn steuerzahlung_bucht_einmal() {
    let i = start("2027-03-12T09:00:00Z").await;
    let (t, m) = i.gmbh("zahlung@example.com", "monat").await;
    let bk = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 7), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-12", "transmitted_on": "2027-01-08", "transferticket": "et-12", "werte": { "83": "3492.00" } }),
    )
    .await;
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2027, "kind": "vorauszahlungsbescheid", "date": "2027-01-20",
                    "bekanntgabeweg": "post", "angaben": { "neue_vorauszahlungen": [
                        { "termin": "2027-03-10", "amount": "2254.00", "solidaritaetszuschlag": "123.97" } ] } }),
        )
        .await;
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
    let anzahl = |j: Value| j["total"].as_u64().unwrap();
    let einliefern = |von: &str, bis: &str, betrag: &str, tag: &str, vwz: &str| {
        json!({ "bank_account_id": bk, "opening_balance": { "amount": von, "date": tag }, "closing_balance": { "amount": bis, "date": tag },
                "umsaetze": [{ "posting_date": tag, "amount": betrag, "name": "Finanzamt", "remittance_info": vwz }] })
    };

    // Order A: recorded as paid from the Bankkonto, one Buchung "3820 an Bank".
    let v = i
        .ok(
            &t,
            &m,
            "tax_payment.record",
            json!({ "year": 2027, "schluessel": "ustva-2026-12", "paid_on": "2027-01-11", "bank_account_id": bk }),
        )
        .await;
    assert!(v["zeile"]["buchung_id"].is_string(), "{v}");
    assert_eq!(
        i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": "3820" })).await["closing_balance"],
        "3492.00"
    );
    assert_eq!(anzahl(i.q(&t, &m, "journal.list", json!({})).await), 1);
    i.ok(
        &t,
        &m,
        "bank_transaction.deliver",
        einliefern(
            "0.00",
            "-3492.00",
            "-3492.00",
            "2027-01-11",
            "Muster-Steuernummer USt 12/2026",
        ),
    )
    .await;
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    let zeile = |p: &Value, k: &str| {
        p["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == k)
            .unwrap()
            .clone()
    };
    let u1 = zeile(&p, "ustva-2026-12")["candidate"].clone();
    assert!(u1.is_string(), "the Bankumsatz is offered: {p}");
    assert!(
        zeile(&p, "ustva-2026-12")["candidate_date"].is_string(),
        "with its day: {p}"
    );
    let a = i
        .ok(
            &t,
            &m,
            "tax_payment.reconcile",
            json!({ "year": 2027, "schluessel": "ustva-2026-12", "bank_transaction_id": u1 }),
        )
        .await;
    assert_eq!(a["zeile"]["bank_transaction_id"], u1);
    assert_eq!(
        anzahl(i.q(&t, &m, "journal.list", json!({})).await),
        1,
        "no second Buchung"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "tax_payment.reconcile",
            json!({ "year": 2027, "schluessel": "ustva-2026-12", "bank_transaction_id": u1 }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");

    // Order B: the Bankumsatz first; the row is paid with it, 7600 and 7608 at Bank.
    i.ok(
        &t,
        &m,
        "bank_transaction.deliver",
        einliefern(
            "-3492.00",
            "-5869.97",
            "-2377.97",
            "2027-03-10",
            "Muster-Steuernummer KSt I/2027",
        ),
    )
    .await;
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    let z = zeile(&p, "vz-koerperschaftsteuer-2027-1");
    assert_eq!(
        (z["amount"].as_str(), z["solidaritaetszuschlag"].as_str()),
        (Some("2377.97"), Some("123.97"))
    );
    let u2 = z["candidate"].clone();
    assert!(u2.is_string(), "{z}");
    let a = i
        .ok(
            &t,
            &m,
            "tax_payment.reconcile",
            json!({ "year": 2027, "schluessel": "vz-koerperschaftsteuer-2027-1", "bank_transaction_id": u2, "paid_on": "2027-03-10" }),
        )
        .await;
    assert_eq!(
        (a["zeile"]["state"].as_str(), &a["zeile"]["bank_transaction_id"]),
        (Some("bezahlt"), &u2)
    );
    for (k, saldo) in [("7600", "2254.00"), ("7608", "123.97")] {
        assert_eq!(
            i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": k })).await["closing_balance"],
            saldo
        );
    }
    assert_eq!(anzahl(i.q(&t, &m, "journal.list", json!({})).await), 2);
    let l = i.q(&t, &m, "bank_transaction.list", json!({})).await;
    assert!(
        l["rows"].as_array().unwrap().iter().all(|u| u["state"] == "zugeordnet"),
        "{l}"
    );
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "tax_payment.record",
            json!({ "year": 2027, "schluessel": "vz-koerperschaftsteuer-2027-1", "paid_on": "2027-03-10", "bank_account_id": bk }),
        )
        .await;
    assert_eq!(s, 409, "settled once");
    i.ende().await;
}

/// Abschlusszahlungen of the previous year against their Rückstellungen (kb jahresabschluss/abschlussbuchungen.md,
/// section 9, "Abschlusszahlung für ein Vorjahr"; ja-abschluss-041..043 at plugin 06a810f): equal consumes the
/// Rückstellung (041, SKR03 0963); above it the excess goes on the tax for previous years (042: 300,00 on 7603,
/// 16,50 on 7609); below it a Gewerbesteuerrückstellung releases the rest (043: 212,00 to 7643 / 2283), a
/// Solidaritätszuschlag below its Rückstellung is asked. A Konto given by hand needs a Begründung, kept in the
/// Buchung, and is refused to a Regel. The record carries art, Steuerart and Jahr for the year-end checks.
#[tokio::test]
async fn abschlusszahlung_gegen_rueckstellung() {
    use decuma_commands::{Actor, Call, Target};
    let i = start("2027-10-20T09:00:00Z").await;
    for (kr, email) in [("skr04", "rs4@example.com"), ("skr03", "rs3@example.com")] {
        let (t, m) = i.gmbh_mit(email, "monat", kr).await;
        let bk = i
            .ok(
                &t,
                &m,
                "bank_account.create",
                json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 9), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
            )
            .await["bank_account_id"]
            .clone();
        let k = |a: &'static str, b: &'static str| if kr == "skr04" { a } else { b };
        for (aufwand, rs, betrag) in [
            (k("7600", "2200"), k("3040", "0963"), "5018.00"),
            (k("7608", "2208"), k("3020", "0955"), "275.99"),
            (k("7610", "4320"), k("3035", "0956"), "4412.00"),
        ] {
            i.ok(
                &t,
                &m,
                "buchung.post",
                json!({ "date": "2026-12-31", "text": "Steuerrückstellung 2026", "rows": [
                    { "konto": aufwand, "side": "debit", "amount": betrag }, { "konto": rs, "side": "credit", "amount": betrag } ],
                    "eigenbeleg": { "rationale": "Berechnungsblatt", "empfaenger": "Finanzamt", "zweck": "Rückstellung 2026" } }),
            )
            .await;
        }
        let (kst, soli) = if kr == "skr04" {
            ("5318.00", "292.49")
        } else {
            ("5018.00", "250.00")
        };
        let mut ids = vec![];
        for (steuerart, zeilen) in [
            (
                "koerperschaftsteuer",
                json!({ "abschlusszahlung_koerperschaftsteuer": kst, "abschlusszahlung_solidaritaetszuschlag": soli }),
            ),
            ("gewerbesteuer", json!({ "abschlusszahlung_gewerbesteuer": "4200.00" })),
        ] {
            let b = i
                .ok(
                    &t,
                    &m,
                    "bescheid.record",
                    json!({ "steuerart": steuerart, "year": 2026, "kind": "jahresbescheid", "date": "2027-08-20", "bekanntgabeweg": "post",
                            "angaben": { "rows": zeilen } }),
                )
                .await;
            i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
            ids.push(b["id"].as_str().unwrap().to_string());
        }
        let zahle = |b: &str, n: u8| json!({ "year": 2027, "schluessel": format!("bescheid-{b}-{n}"), "paid_on": "2027-09-15", "bank_account_id": bk });
        let blatt = |konto: &'static str| i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": konto }));
        i.ok(&t, &m, "tax_payment.record", zahle(&ids[0], 0)).await;
        i.ok(&t, &m, "tax_payment.record", zahle(&ids[1], 0)).await;
        assert_eq!(blatt(k("3040", "0963")).await["closing_balance"], "0.00");
        assert_eq!(blatt(k("3035", "0956")).await["closing_balance"], "0.00");
        assert_eq!(blatt(k("7643", "2283")).await["closing_balance"], "-212.00", "043");
        if kr == "skr04" {
            i.ok(&t, &m, "tax_payment.record", zahle(&ids[0], 1)).await;
            assert_eq!(blatt("7603").await["closing_balance"], "300.00", "042");
            assert_eq!(blatt("7609").await["closing_balance"], "16.50", "042");
            assert_eq!(blatt("3020").await["closing_balance"], "0.00");
            continue;
        }
        // SKR03: the Solidaritätszuschlag 250,00 below its Rückstellung 275,99 is asked.
        let (s, r) = i.cmd(&t, &m, "tax_payment.record", zahle(&ids[0], 1)).await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
        assert!(r["detail"].as_str().unwrap().contains("25,99 €"), "{r}");
        let mut von_hand = zahle(&ids[0], 1);
        von_hand["konto"] = json!("0955");
        let (s, r) = i.cmd(&t, &m, "tax_payment.record", von_hand.clone()).await;
        assert_eq!((s, r["next_step"].as_str()), (422, Some("Begründung angeben")), "{r}");
        von_hand["rationale"] = json!("Rest von 25,99 von Hand aufgelöst");
        let e = i
            .app
            .exec
            .execute(Call {
                actor: Actor::Regel { id: Uuid::new_v4() },
                session: None,
                address: None,
                sprache: Default::default(),
                target: Target::Mandant(decuma_core::MandantId(m.parse().unwrap())),
                name: "tax_payment.record".into(),
                payload: von_hand.clone(),
                idempotency_key: None,
                begruendung: None,
                origin: None,
            })
            .await
            .unwrap_err();
        assert!(
            e.code == decuma_commands::Code::NotAllowed && e.message.contains("Regel never"),
            "a Regel never chooses the Konto: {e:?}"
        );
        let v = i.ok(&t, &m, "tax_payment.record", von_hand).await;
        let j = i.q(&t, &m, "journal.list", json!({ "text": "Konto von Hand" })).await;
        assert_eq!(j["total"], 1, "the Begründung is kept in the Buchung: {j}");
        assert_eq!(v["zeile"]["year"], 2026);
        let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
            .await
            .unwrap();
        let rec: (String, String, i32) =
            sqlx::query_as("select art, steuerart, jahr from steuerzahlung where schluessel = $1")
                .bind(format!("bescheid-{}-1", ids[0]))
                .fetch_one(&mut admin)
                .await
                .unwrap();
        assert_eq!(rec, ("bescheid".into(), "solidaritaetszuschlag".into(), 2026));
        // The year-end check of 2027 finds the recorded final payment and the rest on 0955.
        let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2027 })).await;
        assert!(
            w["checks"]
                .to_string()
                .contains("Abschlusszahlung 250,00 Euro gebucht, Saldo noch 25,99 Euro"),
            "{}",
            w["checks"]
        );
    }
    i.ende().await;
}

/// frist.list of 2027 without the Voranmeldungen: (meldungsart, abgabe_bis).
async fn fristen_ohne_va(i: &I, t: &str, m: &str) -> Vec<(String, String)> {
    let f = i.q(t, m, "frist.list", json!({ "year": 2027 })).await;
    f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["meldungsart"] != "umsatzsteuer_voranmeldung")
        .map(|f| {
            (
                f["meldungsart"].as_str().unwrap().to_string(),
                f["due_on"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// Feststellung, Offenlegung and the further duties in frist.list (kb verwaltung/offenlegung-feststellung-
/// transparenzregister.md, "Folgen für die Software"; vw-kal-003 Lohnnachweis 16.02.; vw-offen-003 the Ordnungsgeld
/// 2.500 to 25.000). Feststellung and Offenlegung come from the year-end (its single record; before a stored size
/// class the earlier eight months); a passed Offenlegung names the Ordnungsgeld. A duty set aside needs a reason,
/// stays visible in the calendar and leaves the list until taken up again.
#[tokio::test]
async fn slow_offenlegung_und_kalender() {
    let i = start("2027-01-10T09:00:00Z").await;
    let (t, m) = i.gmbh("offen@example.com", "monat").await;
    i.ok(
        &t,
        &m,
        "obligation.set_inputs",
        json!({ "versicherte_beschaeftigte_vorjahr": true }),
    )
    .await;
    let l = fristen_ohne_va(&i, &t, &m).await;
    for x in [
        ("lohnnachweis", "2027-02-16"),
        ("feststellung", "2027-08-31"),
        ("offenlegung", "2027-12-31"),
    ] {
        assert!(l.contains(&(x.0.into(), x.1.into())), "{x:?} in {l:?}");
    }
    assert!(!l.iter().any(|x| x.0 == "rundfunkbeitrag"), "no Betriebsstätte: {l:?}");
    let k = i.q(&t, &m, "obligation.calendar", json!({ "year": 2027 })).await;
    let e = |k: &Value, id: &str| {
        k["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(e(&k, "offenlegung")["verweis"], "#/steuern/jahresabschluss/2026");

    let (s, _) = i
        .cmd(
            &t,
            &m,
            "obligation.set_aside",
            json!({ "pflicht": "lohnnachweis", "reason": " " }),
        )
        .await;
    assert_eq!(s, 422);
    let k = i
        .ok(
            &t,
            &m,
            "obligation.set_aside",
            json!({ "pflicht": "lohnnachweis", "reason": "Keine Beschäftigten mehr" }),
        )
        .await;
    assert_eq!(e(&k, "lohnnachweis")["zurueckgelegt"], "Keine Beschäftigten mehr");
    assert!(!fristen_ohne_va(&i, &t, &m).await.iter().any(|x| x.0 == "lohnnachweis"));
    i.ok(&t, &m, "obligation.restore", json!({ "pflicht": "lohnnachweis" }))
        .await;
    assert!(fristen_ohne_va(&i, &t, &m).await.iter().any(|x| x.0 == "lohnnachweis"));

    // A session ends within the year; an API-Schlüssel reads on.
    let k = i.schluessel(&t, &m, json!([])).await;
    let kw = i.schluessel(&t, &m, json!(["ledger_write"])).await;
    i.clock.set("2028-01-05T09:00:00Z".parse().unwrap());
    let f = i.q(&k, &m, "frist.list", json!({ "year": 2027 })).await;
    let o = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["meldungsart"] == "offenlegung")
        .unwrap()
        .clone();
    assert_eq!(o["feiertagspruefung"], "verschiebung_nicht_angewandt");
    assert!(
        o["folge"].as_str().unwrap().contains("2.500,00 € bis 25.000,00 €"),
        "{o}"
    );

    // From which year the yearly duties apply (#217; vw-kal-009 to -011). Not known: asked once,
    // nothing hidden.
    let k = i.q(&kw, &m, "obligation.calendar", json!({ "year": 2027 })).await;
    let w: Vec<&Value> = k["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["code"] == "first_fiscal_year_start_question")
        .collect();
    assert_eq!(w.len(), 1, "{k}");
    assert_eq!(w[0]["next_command"], "obligation.set_inputs");
    assert!(k["first_fiscal_year_start_question"].is_string() && e(&k, "feststellung")["trifft_zu"] == true);
    // Books in Decuma from 2027 (a company taken over): Feststellung 2026 stays with its Frist, to be
    // met outside Decuma, and is asked about; set aside for 2026 only.
    i.ok(&kw, &m, "buchung.post", json!({ "date": "2027-03-31", "text": "Zinserträge", "rows": [
        { "konto": "1800", "side": "debit", "amount": "100.00" }, { "konto": "7100", "side": "credit", "amount": "100.00" } ],
        "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster GmbH", "zweck": "Zinsen" } }))
        .await;
    let k = i.q(&kw, &m, "obligation.calendar", json!({ "year": 2027 })).await;
    let f = e(&k, "feststellung");
    assert!(
        f["verweis"].is_null() && f["question"].is_string() && f["notice"] == "außerhalb von Decuma zu erfüllen",
        "{f}"
    );
    let k = i
        .ok(
            &kw,
            &m,
            "obligation.set_aside",
            json!({ "pflicht": "feststellung", "year": 2027, "reason": "festgestellt am 2027-06-01" }),
        )
        .await;
    assert!(e(&k, "feststellung")["question"].is_null());
    let k = i.q(&kw, &m, "obligation.calendar", json!({ "year": 2028 })).await;
    assert!(e(&k, "feststellung")["zurueckgelegt"].is_null(), "{k}");
    // First Geschäftsjahr from 2027-03-01: nothing of 2026, the yearly check of the
    // Transparenzregister not yet; the returns of 2027 stay.
    let art = |f: &Value| {
        f["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["meldungsart"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert!(
        art(&i.q(&kw, &m, "frist.list", json!({ "year": 2026 })).await)
            .iter()
            .any(|a| a == "koerperschaftsteuererklaerung")
    );
    let k = i
        .ok(
            &kw,
            &m,
            "obligation.set_inputs",
            json!({ "first_fiscal_year_start": "2027-03-01" }),
        )
        .await;
    assert_eq!(k["first_fiscal_year_start"], "2027-03-01");
    let k = i.q(&kw, &m, "obligation.calendar", json!({ "year": 2027 })).await;
    assert!(
        k["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["id"] != "feststellung" && e["id"] != "offenlegung"),
        "{k}"
    );
    assert_eq!(e(&k, "transparenzregister")["trifft_zu"], false);
    assert!(
        !art(&i.q(&kw, &m, "frist.list", json!({ "year": 2026 })).await)
            .iter()
            .any(|a| a.ends_with("erklaerung"))
    );
    let f27 = art(&i.q(&kw, &m, "frist.list", json!({ "year": 2027 })).await);
    assert!(f27.iter().any(|a| a == "koerperschaftsteuererklaerung"), "{f27:?}");
    i.ende().await;
}

fn feld<'a>(e: &'a Value, name: &str) -> &'a str {
    e["einreichung"]["content"]["felder"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f[0] == name)
        .and_then(|f| f[1].as_str())
        .unwrap_or_else(|| panic!("no field {name}: {e}"))
}

/// The Anträge as Einreichungen (kb verwaltung/antraege-ueber-elster.md). Anpassung der Vorauszahlungen, the worked
/// example ("Anwendung"): 30.000,00 expected income, 4.500,00 tax, 1.125,00 and 61,87 per Termin, 4.508,00 paid on
/// 10.03. and 10.06.2027, so 0,00 asked for 10.09. and 10.12.; the plan keeps the old amounts. Änderung der
/// Bankverbindung names the missing mandate; a move of the seat raises the month of § 137 AO until filed; a
/// Voranmeldung is not extended; an API-Schlüssel prepares and is refused the release.
#[tokio::test]
async fn slow_antraege_als_einreichungen() {
    let i = start("2027-07-15T09:00:00Z").await;
    let (t, m) = i.gmbh("antrag@example.com", "monat").await;
    let bk = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 11), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["bank_account_id"]
        .clone();
    let vz: Vec<Value> = ["03-10", "06-10", "09-10", "12-10"]
        .iter()
        .map(|d| json!({ "termin": format!("2027-{d}"), "amount": "2254.00", "solidaritaetszuschlag": "123.97" }))
        .collect();
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2027, "kind": "vorauszahlungsbescheid", "date": "2027-01-20",
                    "bekanntgabeweg": "post", "angaben": { "neue_vorauszahlungen": vz } }),
        )
        .await;
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
    for (n, d) in [(1, "2027-03-10"), (2, "2027-06-10")] {
        i.ok(
            &t,
            &m,
            "tax_payment.record",
            json!({ "year": 2027, "schluessel": format!("vz-koerperschaftsteuer-2027-{n}"), "paid_on": d, "bank_account_id": bk }),
        )
        .await;
    }
    let a = i
        .ok(
            &t,
            &m,
            "antrag.prepare",
            json!({ "formular": "vorauszahlung_anpassen", "steuerart": "koerperschaftsteuer", "year": 2027, "einkommen": "30000.00",
                    "rationale": "Halbjahresergebnis aus der Buchführung" }),
        )
        .await;
    assert_eq!(a["formularname"], "Antrag auf Anpassung von Vorauszahlungen");
    assert_eq!(a["abgerufen_am"], "2026-11-23");
    assert_eq!(feld(&a, "Voraussichtliche Jahressteuer"), "4.500,00 €");
    assert_eq!(
        feld(&a, "Hochgerechnet je Termin"),
        "1.125,00 € Körperschaftsteuer, 61,87 € Solidaritätszuschlag"
    );
    assert_eq!(feld(&a, "Bereits gezahlt"), "4.508,00 €");
    for d in ["10.09.2027", "10.12.2027"] {
        assert_eq!(
            feld(&a, &format!("Beantragt zum {d}")),
            "0,00 € (Solidaritätszuschlag 0,00 €)"
        );
    }
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    let z3 = p["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["schluessel"] == "vz-koerperschaftsteuer-2027-3")
        .unwrap();
    assert_eq!(z3["amount"], "2377.97", "the old amount stays due");

    let bv = i
        .ok(
            &t,
            &m,
            "antrag.prepare",
            json!({ "formular": "bankverbindung", "bank_account_id": bk }),
        )
        .await;
    assert_eq!(feld(&bv, "IBAN"), format!("DE00{:018}", 11));
    assert!(
        bv["notices"][0]
            .as_str()
            .unwrap()
            .contains("kein SEPA-Lastschriftmandat")
    );

    // § 137 AO (vw-sitz-001 to -003): the resolution alone starts no Frist and is asked back; each event
    // day its own Frist; the notice goes to the Finanzamt competent so far and names the pending entry;
    // after it is filed the entry raises its own Frist.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "master_data.set",
            json!({ "sitzverlegung": { "beschlossen_am": "2027-06-20" } }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "street": "Musterweg 1", "postal_code": "12345", "city": "Musterstadt",
        "sitzverlegung": { "beschlossen_am": "2027-06-20", "geschaeftsleitung_verlegt_am": "2027-07-01",
            "neuer_sitz": "Musterstadt", "neues_finanzamt": "Finanzamt Musterstadt" } }),
    )
    .await;
    // 01.08.2027 is a Sunday.
    assert!(
        fristen_ohne_va(&i, &t, &m)
            .await
            .contains(&("adresse".into(), "2027-08-02".into()))
    );
    let ad = i
        .ok(
            &t,
            &m,
            "antrag.prepare",
            json!({ "formular": "adresse", "postal_address": "Musterweg 1, 12345 Musterstadt", "sitzverlegung": true }),
        )
        .await;
    assert!(feld(&ad, "Empfänger").contains("bisher zuständig"), "{ad}");
    assert!(
        feld(&ad, "Zuständig danach").starts_with("Finanzamt Musterstadt, sobald"),
        "{ad}"
    );
    let text = ad["einreichung"]["content"]["text"].as_str().unwrap();
    for teil in [
        "Die Geschäftsleitung ist am 01.07.2027",
        "am 20.06.2027 die Verlegung des Sitzes nach Musterstadt beschlossen; die Eintragung im Handelsregister folgt",
    ] {
        assert!(text.contains(teil), "{teil} in {text}");
    }
    let id = ad["einreichung"]["id"].clone();
    let e = i.q(&t, &m, "submission.get", json!({ "id": id })).await;
    i.ok(
        &t,
        &m,
        "submission.release",
        json!({ "id": id, "hash": e["hash"], "checked": true }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "submission.mark_as_submitted",
        json!({ "id": id, "am": "2027-07-14", "referenz": "et-adresse" }),
    )
    .await;
    assert!(!fristen_ohne_va(&i, &t, &m).await.iter().any(|x| x.0 == "adresse"));
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "sitzverlegung": { "sitz_eingetragen_am": "2027-07-12" } }),
    )
    .await;
    let l = fristen_ohne_va(&i, &t, &m).await;
    assert_eq!(
        l.iter().filter(|x| x.0 == "adresse").collect::<Vec<_>>(),
        [&("adresse".to_string(), "2027-08-12".to_string())],
        "{l:?}"
    );

    let (s, r) = i
        .cmd(
            &t,
            &m,
            "antrag.prepare",
            json!({ "formular": "fristverlaengerung", "steuerart": "umsatzsteuer", "year": 2027, "bis": "2027-09-30",
                    "meldungsart": "umsatzsteuer_voranmeldung", "kennung": "2027-08" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");

    let k = i.schluessel(&t, &m, json!(["submission"])).await;
    let n = i
        .ok(
            &k,
            &m,
            "antrag.prepare",
            json!({ "formular": "sonstige_nachricht", "subject": "Rückfrage", "text": "Bitte um Rückruf." }),
        )
        .await;
    let (s, r) = i
        .cmd(
            &k,
            &m,
            "submission.release",
            json!({ "id": n["einreichung"]["id"], "hash": n["einreichung"]["hash"], "checked": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    i.ende().await;
}

async fn est_frist(i: &I, t: &str, m: &str) -> Value {
    let f = i.q(t, m, "frist.list", json!({ "year": 2025 })).await;
    f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["meldungsart"] == "einkommensteuer")
        .unwrap()
        .clone()
}

/// A granted Antrag auf Fristverlängerung moves exactly the Frist it names (§ 109 Abs. 1 AO; kb
/// verwaltung/antraege-ueber-elster.md): filed it changes nothing, granted with a day the Frist of the
/// Einkommensteuererklärung of the seeded household ends on that day and names the Antrag.
#[tokio::test(flavor = "multi_thread")]
async fn slow_fristverlaengerung_wirkt_bei_bewilligung() {
    let (i, vars) = seeded("2026-06-01T09:00:00Z", Some("muster-haushalt")).await;
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "max.mustermann@example.com", "password": "muster-passwort-2026" }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, "muster-passwort-2026")
        .await
        .unwrap();
    let m = vars["haushalt"].clone();
    let m = m.as_str();
    let vorher = est_frist(&i, &t, m).await;
    let a = i
        .ok(
            &t,
            m,
            "antrag.prepare",
            json!({ "formular": "fristverlaengerung", "steuerart": "einkommensteuer", "year": 2025, "bis": "2026-09-30",
                    "meldungsart": "einkommensteuer", "kennung": vorher["period"]["kennung"] }),
        )
        .await;
    let id = a["einreichung"]["id"].clone();
    i.ok(
        &t,
        m,
        "submission.release",
        json!({ "id": id, "hash": a["einreichung"]["hash"], "checked": true }),
    )
    .await;
    i.ok(
        &t,
        m,
        "submission.mark_as_submitted",
        json!({ "id": id, "am": "2026-06-01", "referenz": "et-frist" }),
    )
    .await;
    assert_eq!(
        est_frist(&i, &t, m).await["due_on"],
        vorher["due_on"],
        "filed changes nothing"
    );
    i.ok(
        &t,
        m,
        "submission.record_answer",
        json!({ "id": id, "result": "bewilligt", "am": "2026-06-01", "gewaehrter_tag": "2026-09-30" }),
    )
    .await;
    let nachher = est_frist(&i, &t, m).await;
    assert_eq!(
        (nachher["due_on"].as_str(), &nachher["antrag_id"]),
        (Some("2026-09-30"), &id),
        "{nachher}"
    );
    i.ende().await;
}

/// A Mandant in Gründung (kb verwaltung/gruendung-steuerliche-erfassung.md, "Anwendung"; vw-gruend-001): Beurkundung
/// 04.01., Eintragung 25.01., Beginn 01.02.2027 yield the Fragebogen by 04.02., the Berufsgenossenschaft by 08.02.
/// and the first Voranmeldung by 10.03.2027; abschliessen ends it.
#[tokio::test]
async fn slow_gruendung_checkliste() {
    let i = start("2027-01-05T09:00:00Z").await;
    let (t, m) = i.gmbh("gruendung@example.com", "monat").await;
    assert_eq!(
        i.q(&t, &m, "formation.checklist", json!({})).await["in_gruendung"],
        false
    );
    let c = i
        .ok(
            &t,
            &m,
            "formation.start",
            json!({ "beurkundung": "2027-01-04", "eintragung": "2027-01-25", "start": "2027-02-01" }),
        )
        .await;
    let bis: Vec<(&str, Option<&str>)> = c["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["aufgabe"].as_str().unwrap(), s["spaetestens"].as_str()))
        .collect();
    for (a, d) in [
        (
            "Anzeige der Gründung und Fragebogen zur steuerlichen Erfassung, darin USt-IdNr. beantragen",
            "2027-02-04",
        ),
        (
            "Anzeige an die Berufsgenossenschaft, falls die Gewerbeanzeige nicht bis dahin erstattet ist",
            "2027-02-08",
        ),
        ("erste Voranmeldung für Februar 2027", "2027-03-10"),
    ] {
        assert!(bis.contains(&(a, Some(d))), "{a} {d} in {bis:?}");
    }
    // the calendar and the Fristen read the same table and must not trip over the Gründung entry
    i.q(&t, &m, "obligation.calendar", json!({ "year": 2027 })).await;
    i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await;
    let c = i.ok(&t, &m, "formation.complete", json!({})).await;
    assert_eq!(c["in_gruendung"], false);
    i.ende().await;
}

/// Gründung (kb verwaltung/gruendung-steuerliche-erfassung.md; the Neu Muster GmbH of "Anwendung"):
/// the Voranmeldungszeitraum is proposed (from 2027 monthly in the year of the start, § 18 Abs. 2
/// Satz 4 UStG) and written only by the person's confirmation; "angezeigt am" of the Gewerbeanzeige
/// within the week fulfils the Unfallversicherung (§ 192 Abs. 1 SGB VII); the Fragebogen holds exactly
/// the sections of the catalogue, names the absent ones, preselects no choice and, filed, closes its
/// step; the numbers arrive with their day; the Eröffnungsbilanz is booked once, balanced, with its Beleg.
#[tokio::test]
async fn gruendung_fragebogen_und_eroeffnungsbilanz() {
    let i = start("2027-01-05T09:00:00Z").await;
    let (t, m) = i.gmbh("fragebogen@example.com", "monat").await;
    let tage = json!({ "beurkundung": "2027-01-04", "eintragung": "2027-01-25", "start": "2027-02-01" });
    let (s, e) = i.cmd(&t, &m, "formation.prepare_fragebogen", json!({})).await;
    assert_eq!(s, 422, "{e}");
    // Asked first how the activity began (vw-gruend-005); a Vorratsgesellschaft is monthly at once.
    let c = i.ok(&t, &m, "formation.start", tage.clone()).await;
    let v = &c["voranmeldungszeitraum"];
    assert!(v["proposal"].is_null() && v["question"].is_string(), "{v}");
    let mut vorrat = tage.clone();
    vorrat["start_kind"] = json!("vorratsgesellschaft");
    let c = i.ok(&t, &m, "formation.start", vorrat).await;
    let v = &c["voranmeldungszeitraum"];
    assert_eq!(
        (v["proposal"].as_str(), v["next_year"].as_str()),
        (Some("monat"), Some("monat")),
        "{v}"
    );
    let mut tage = tage;
    tage["start_kind"] = json!("new");
    let c = i.ok(&t, &m, "formation.start", tage.clone()).await;
    // No Vorauszahlung before the founding: the plan of 2026 lists none, 2027 starts after the Beurkundung.
    for jahr in [2026, 2027] {
        let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": jahr })).await;
        let vor: Vec<&Value> = p["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["kind"] == "vorauszahlung" && z["due"].as_str().is_some_and(|f| f < "2027-01-04"))
            .collect();
        assert!(vor.is_empty(), "{jahr}: {vor:?}");
    }
    let v = &c["voranmeldungszeitraum"];
    assert_eq!(
        (v["year"].as_i64(), v["proposal"].as_str()),
        (Some(2027), Some("monat")),
        "{v}"
    );
    assert!(
        v["bestaetigt"].is_null() && v["reason"].as_str().unwrap().contains("Mitteilung des Finanzamts"),
        "{v}"
    );
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2027-02-01", "voranmeldungszeitraum": "monat" }),
    )
    .await;
    let schritt = |c: &Value, id: &str| {
        c["steps"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["id"] == id)
            .unwrap()
            .clone()
    };
    let mut mit = tage.clone();
    mit["gewerbeanzeige_am"] = json!("2027-02-03");
    let c = i.ok(&t, &m, "formation.start", mit).await;
    assert_eq!(c["voranmeldungszeitraum"]["bestaetigt"], "monat");
    assert_eq!(schritt(&c, "gewerbeanzeige")["erledigt_am"], "2027-02-03");
    assert_eq!(schritt(&c, "unfallversicherung")["erledigt_am"], "2027-02-03");
    assert!(schritt(&c, "anzeige")["erledigt_am"].is_null());

    let f = i
        .ok(
            &t,
            &m,
            "formation.prepare_fragebogen",
            json!({ "taetigkeit": "Beratung", "umsatz_gruendungsjahr": "60000.00" }),
        )
        .await;
    let titel: Vec<&str> = f["abschnitte"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titel,
        [
            "Steuernummer, zuständiges Finanzamt",
            "Art des ausgeübten Gewerbes oder der Tätigkeit",
            "Betriebstätten",
            "Vertretungs- und Empfangsvollmacht",
            "Bankverbindung",
            "Abweichendes Wirtschaftsjahr",
            "Betriebsaufspaltung",
            "Lohnsteuer",
            "Umsatzsteuer",
            "Anhänge"
        ]
    );
    assert_eq!(f["nicht_enthalten"].as_array().unwrap().len(), 4, "{f}");
    let felder = f["einreichung"]["content"]["felder"].as_array().unwrap();
    let wert = |l: &str| {
        felder
            .iter()
            .find(|x| x[0] == l)
            .map(|x| x[1].as_str().unwrap().to_string())
    };
    // A Steuernummer that is no number the Finanzamt issued ("Muster-Steuernummer") is not shown
    // as one; the person enters it in the portal (UI check).
    assert_eq!(
        wert("Steuernummer, zuständiges Finanzamt: Steuernummer").as_deref(),
        Some("")
    );
    assert_eq!(
        wert("Umsatzsteuer: Voranmeldungszeitraum").as_deref(),
        Some("Kalendermonat")
    );
    assert_eq!(
        wert("Umsatzsteuer: Umsatzsteuer-Identifikationsnummer beantragen").as_deref(),
        Some("")
    );
    let wahl = |k: &str| {
        f["wahlen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["question"] == k)
            .unwrap()["selected"]
            .clone()
    };
    assert_eq!(wahl("Umsatzsteuer-Identifikationsnummer beantragen"), Value::Null);
    assert_eq!(
        wahl("Kleinunternehmerregelung oder Regelbesteuerung"),
        "Regelbesteuerung"
    );
    // prepared again: the same Einreichung, new content
    let f2 = i
        .ok(
            &t,
            &m,
            "formation.prepare_fragebogen",
            json!({ "taetigkeit": "Beratung", "ust_idnr_beantragen": true }),
        )
        .await;
    assert_eq!(f2["einreichung"]["id"], f["einreichung"]["id"]);
    let id = f2["einreichung"]["id"].clone();
    i.ok(
        &t,
        &m,
        "submission.release",
        json!({ "id": id, "hash": f2["einreichung"]["hash"], "checked": true }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "submission.mark_as_submitted",
        json!({ "id": id, "am": "2027-01-05", "referenz": "et-fsek" }),
    )
    .await;
    let c = i.q(&t, &m, "formation.checklist", json!({})).await;
    assert_eq!(schritt(&c, "anzeige")["erledigt_am"], "2027-01-05");

    // the numbers with the day they arrived
    let (s, e) = i
        .cmd(&t, &m, "master_data.set", json!({ "wirtschafts_idnr": "123" }))
        .await;
    assert_eq!(s, 422, "{e}");
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "wirtschafts_idnr": "DE000000000-00001", "zugegangen_am": "2027-02-15" }), // leakguard: allow (synthetic, zeros)
    )
    .await;
    let ml = i.q(&t, &m, "mandant.get", json!({})).await;
    assert_eq!(
        (
            ml["wirtschafts_idnr"].as_str(),
            ml["zugang"]["wirtschafts_idnr"].as_str()
        ),
        (Some("DE000000000-00001"), Some("2027-02-15")) // leakguard: allow (synthetic, zeros)
    );

    // the Eröffnungsbilanz: balanced, with its Beleg, once
    let (s, e) = i
        .post("/v1/queries/opening_balance_sheet.get", Some(&t), Some(&m), json!({}))
        .await;
    assert_eq!((s, e["code"].as_str()), (404, Some("not_found")), "{e}");
    let geliefert = i.einliefern(&t, &m, "Gesellschaftsvertrag").await;
    let beleg = geliefert["beleg_id"].as_str().unwrap().to_string();
    let zeilen = |b: &str| json!([{ "konto": "1800", "side": "debit", "amount": b }, { "konto": "2900", "side": "credit", "amount": "25000.00" }]);
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "eroeffnungsbilanz.post",
            json!({ "stichtag": "2027-01-04", "beleg_id": beleg, "rows": zeilen("24000.00") }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    let b = i
        .ok(
            &t,
            &m,
            "eroeffnungsbilanz.post",
            json!({ "stichtag": "2027-01-04", "beleg_id": beleg, "rows": zeilen("25000.00") }),
        )
        .await;
    assert!(b["buchung_id"].is_string());
    // api-run H2: its Beleg's case is booked, so nobody captures the Beleg again.
    let v = i
        .q(&t, &m, "case.get", json!({ "case_id": geliefert["case_id"] }))
        .await;
    assert_eq!(v["state"], "gebucht", "{v}");
    // api-run H3: assigning the Beleg to the Buchung it already is evidence of succeeds.
    i.ok(
        &t,
        &m,
        "beleg.assign",
        json!({ "beleg_id": beleg, "buchung_id": b["buchung_id"] }),
    )
    .await;
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "eroeffnungsbilanz.post",
            json!({ "stichtag": "2027-01-04", "beleg_id": beleg, "rows": zeilen("25000.00") }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");

    // The statement (§ 242 Abs. 1 HGB) and its E-Bilanz (§ 5b Abs. 1 Satz 4 EStG; kb
    // jahresabschluss/e-bilanz-xbrl-instanz.md, "Eröffnungsbilanz", ja-ebilanz-038): the opening
    // Buchung on its day, downloadable as PDF; the file shows the same total.
    let eb = i
        .q(
            &t,
            &m,
            "opening_balance_sheet.get",
            json!({ "form": "kleinst", "format": "pdf" }),
        )
        .await;
    assert_eq!(
        (
            eb["stichtag"].as_str(),
            eb["summe_aktiva"].as_str(),
            eb["summe_passiva"].as_str(),
            eb["checked"].as_bool()
        ),
        (Some("2027-01-04"), Some("25000.00"), Some("25000.00"), Some(true)),
        "{eb}"
    );
    assert_eq!(eb["file"]["media_type"], "application/pdf");
    // A founded company has no Steuernummer yet (the helper's placeholder goes; the Commands cannot clear it).
    let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    sqlx::query("update mandant set steuernummer = null where mandant_id = $1::uuid")
        .bind(&m)
        .execute(&mut admin)
        .await
        .unwrap();
    let (s, e) = i
        .post(
            "/v1/queries/opening_balance_sheet.export_ebilanz",
            Some(&t),
            Some(&m),
            json!({}),
        )
        .await;
    assert_eq!(s, 409, "{e}");
    // Without the Steuernummer no file (ja-ebilanz-040): transmit after receiving it.
    assert!(
        e["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Nach Erhalt der Steuernummer übermitteln"),
        "{e}"
    );
    // #199: its Meldung stays "nicht erzeugt" with the same next step, and the Freigabe waits.
    let jahr = json!({ "year": 2027 });
    let g = i.q(&t, &m, "opening_ebilanz.get", jahr.clone()).await;
    assert_eq!(g["state"], "nicht_erzeugt", "{g}");
    assert!(
        g["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Nach Erhalt der Steuernummer übermitteln"),
        "{g}"
    );
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "opening_ebilanz.release",
            json!({ "year": 2027, "hash": g["stand_hash"], "checked": true }),
        )
        .await;
    assert_eq!(s, 409, "{e}");
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "400/8150/8159", "street": "Musterstraße 1", "postal_code": "12345", "city": "Musterstadt" }), // leakguard: allow (amtliches Testfinanzamt)
    )
    .await;
    // Art des Unternehmens (ja-ebilanz-056): at most 25 characters, stated by a person.
    let kind = |k: &str| json!({ "valid_from": "2027-01-04", "business_kind": k });
    assert_eq!(
        i.cmd(
            &t,
            &m,
            "master_data.set_from",
            kind("Entwicklung und Vertrieb von Software")
        )
        .await
        .0,
        422
    );
    let key = i.schluessel(&t, &m, json!(["administration"])).await;
    assert_ne!(
        i.cmd(&key, &m, "master_data.set_from", kind("Softwareentwicklung"))
            .await
            .0,
        200
    );
    i.ok(&t, &m, "master_data.set_from", kind("Softwareentwicklung")).await;
    let f = i.q(&t, &m, "opening_balance_sheet.export_ebilanz", json!({})).await;
    assert_eq!(f["file_name"], "ebilanz-eroeffnungsbilanz-2027-01-04.xml");
    let xml = f["content"].as_str().unwrap();
    for teil in [
        "statementType.statementType.EB contextRef",
        ">Softwareentwicklung<",
        "reportElements.EB contextRef",
        "<xbrli:startDate>2027-01-04</xbrli:startDate><xbrli:endDate>2027-01-04</xbrli:endDate>",
        r#"fiscalYearEnd contextRef="D-AKTJAHR">2027-12-31<"#,
        r#"<de-gaap-ci:bs.ass contextRef="I-AKTJAHR" unitRef="EUR" decimals="2">25000.00<"#,
    ] {
        assert!(xml.contains(teil), "{teil}: {xml}");
    }
    assert!(
        !xml.contains(r#"reportElements.GuV contextRef="D-AKTJAHR"/>"#) && !xml.contains("BVV."),
        "{xml}"
    );
    // The ELSTER data set: the same instance in its envelope, Empfänger the Finanzamt of the
    // Steuernummer, stichtag the day of the Eröffnungsbilanz.
    // SAFETY: the tests that read the variable set the same synthetic value.
    unsafe { std::env::set_var("DECUMA_ELSTER_HERSTELLER_ID", "12345") };
    let f = i
        .q(
            &t,
            &m,
            "opening_balance_sheet.export_ebilanz",
            json!({ "elster": true }),
        )
        .await;
    let huelle = f["content"].as_str().unwrap();
    for teil in [
        r#"<Empfaenger id="F">5400</Empfaenger>"#,
        "<ebilanz:stichtag>20270104</ebilanz:stichtag>",
        "<HerstellerID>12345</HerstellerID>",
    ] {
        assert!(huelle.contains(teil), "{teil}: {huelle}");
    }
    assert!(
        huelle.contains(
            xml.trim_start_matches(r#"<?xml version="1.0" encoding="UTF-8"?>"#)
                .trim()
        )
    );
    // The Meldung of 2027: released exactly as shown (a stale hash is refused), then recorded as
    // handed in with a program that has the official interface; the version is locked.
    let g = i.q(&t, &m, "opening_ebilanz.get", jahr.clone()).await;
    assert_eq!(
        (g["state"].as_str(), g["meldung"].as_str()),
        (Some("entwurf"), Some("eroeffnungsbilanz-2027")),
        "{g}"
    );
    assert!(
        g["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["schluessel"] == "bs.ass" && z["wert"] == "25000.00"),
        "{g}"
    );
    // A founding in 2027 shows German labels too (the rule date of the run, not the Stichtag).
    assert!(
        g["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|z| z["name"].is_string() && z["name"] != z["schluessel"]),
        "{g}"
    );
    assert!(
        g["abgabe"].as_str().unwrap().contains("kein Formular in Mein ELSTER"),
        "{g}"
    );
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "opening_ebilanz.release",
            json!({ "year": 2027, "hash": "00", "checked": true }),
        )
        .await;
    assert_eq!(s, 409, "{e}");
    i.ok(
        &t,
        &m,
        "opening_ebilanz.release",
        json!({ "year": 2027, "hash": g["stand_hash"], "checked": true }),
    )
    .await;
    assert_eq!(
        i.q(&t, &m, "opening_ebilanz.get", jahr.clone()).await["state"],
        "freigegeben"
    );
    i.ok(
        &t,
        &m,
        "opening_ebilanz.record_external",
        json!({ "year": 2027, "transmitted_on": "2027-01-05", "transferticket": "et-eroeffnung" }),
    )
    .await;
    assert_eq!(i.q(&t, &m, "opening_ebilanz.get", jahr).await["state"], "uebermittelt");
    i.ende().await;
}

/// Gesellschafter of a GmbH as master data (#134 block 1, 6, 7; kb verwaltung/gewinnausschuettung-gmbh.md,
/// verwaltung/offenlegung-feststellung-transparenzregister.md, verwaltung/steuerzahlungen-und-vorauszahlungen.md):
/// the Stammkapital is checked against the Gezeichnetes Kapital (stammkapital_weicht_ab); a direct holding above
/// 25 percent is proposed as wirtschaftlich Berechtigter, a holding through a company is flagged; a change after
/// the last notification raises the reminder; a resolution without payees takes the master data, a deviating split
/// warns verteilung_weicht_ab (§ 29 Abs. 3 GmbHG). The recipient of a Steuerart with a SEPA mandate turns its rows
/// into collected ones.
#[tokio::test]
async fn slow_gesellschafter_stammdaten_und_empfaenger() {
    let i = start("2027-06-14T09:00:00Z").await;
    let (t, m) = i.gmbh("anteile@example.com", "monat").await;
    buecher(&i, &t, &m, "10000.00", "42194.01").await;
    let martin = |anteil: &str, id: Option<&Value>| {
        let mut v = json!({ "valid_from": "2026-01-01", "name": "Martin Muster", "kind": "natuerliche_person",
                            "geschaeftsanteil": anteil, "wohnort": "Musterstadt", "staatsangehoerigkeiten": ["deutsch"] });
        if let Some(id) = id {
            v["id"] = id.clone();
        }
        v
    };
    let s1 = i.ok(&t, &m, "gesellschafter.record", martin("20000.00", None)).await;
    assert!(warn_codes(&s1).contains(&"stammkapital_weicht_ab".into()), "{s1}");
    let id = s1["gesellschafter"][0]["id"].clone();
    let s2 = i
        .ok(&t, &m, "gesellschafter.record", martin("25000.00", Some(&id)))
        .await;
    assert!(!warn_codes(&s2).contains(&"stammkapital_weicht_ab".into()), "{s2}");
    assert_eq!(
        (s2["stammkapital"].as_str(), s2["kontosaldo"].as_str()),
        (Some("25000.00"), Some("25000.00"))
    );
    let tr = &s2["transparenzregister"];
    assert_eq!(tr["wirtschaftlich_berechtigte"], json!(["Martin Muster"]));
    assert!(tr["erinnerung"].is_string() && tr["mittelbar"] == false, "{tr}");
    // the notification filed in the register's portal ends the reminder
    let e = i
        .ok(
            &t,
            &m,
            "submission.prepare",
            json!({ "kind": "registermitteilung", "formular": "transparenzregister" }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "submission.release",
        json!({ "id": e["id"], "hash": e["hash"], "checked": true }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "submission.mark_as_submitted",
        json!({ "id": e["id"], "am": "2027-06-01", "referenz": "tr-1" }),
    )
    .await;
    let st = i.q(&t, &m, "gesellschafter.status", json!({})).await;
    assert!(st["transparenzregister"]["erinnerung"].is_null(), "{st}");
    // the Gesellschafterliste without a notary is reminded of until its day of filing is recorded
    // (§ 40 Abs. 1 GmbHG); a day in the future is refused
    assert!(st["transparenzregister"]["gesellschafterliste"].is_string(), "{st}");
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "gesellschafterliste.record_filed",
            json!({ "filed_on": "2027-06-15" }),
        )
        .await;
    assert_eq!(s, 422);
    let st = i
        .ok(
            &t,
            &m,
            "gesellschafterliste.record_filed",
            json!({ "filed_on": "2027-06-02" }),
        )
        .await;
    assert_eq!(
        (
            st["transparenzregister"]["gesellschafterliste"].is_null(),
            st["transparenzregister"]["gesellschafterliste_filed_on"].as_str()
        ),
        (true, Some("2027-06-02")),
        "{st}"
    );
    // half of the share goes to a company from 10.06.2027: flagged, the reminders are back
    let mut halb = martin("12500.00", Some(&id));
    halb["valid_from"] = json!("2027-06-10");
    i.ok(&t, &m, "gesellschafter.record", halb).await;
    i.ok(&t, &m, "gesellschafter.record",
        json!({ "valid_from": "2027-06-10", "name": "Muster Holding GmbH", "kind": "kapitalgesellschaft", "geschaeftsanteil": "12500.00" }))
        .await;
    let st = i.q(&t, &m, "gesellschafter.status", json!({})).await;
    let tr = &st["transparenzregister"];
    assert_eq!(
        (
            tr["mittelbar"].as_bool(),
            tr["erinnerung"].is_string(),
            tr["gesellschafterliste"].is_string()
        ),
        (Some(true), true, true),
        "{tr}"
    );
    assert_eq!(
        tr["wirtschaftlich_berechtigte"],
        json!(["Martin Muster"]),
        "a direct 50 percent; the company proposes nobody"
    );
    assert_eq!(
        i.q(&t, &m, "gesellschafter.status", json!({ "am": "2027-06-09" }))
            .await["gesellschafter"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // the resolution takes the payees from the master data; a deviating split warns
    for (k, w) in [
        ("arbeitnehmer", json!({ "anzahl": "0" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
    ] {
        i.ok(
            &t,
            &m,
            "closing.set_input",
            json!({ "year": 2026, "schluessel": k, "wert": w }),
        )
        .await;
    }
    let b = i
        .ok(
            &t,
            &m,
            "distribution.resolve",
            json!({ "geschaeftsjahr": 2026, "beschluss_am": "2027-06-14", "amount": "10000.00" }),
        )
        .await;
    assert_eq!(
        b["je_gesellschafter"],
        json!([["Martin Muster", "5000.00"], ["Muster Holding GmbH", "5000.00"]]),
        "{b}"
    );
    assert!(!warn_codes(&b).contains(&"verteilung_weicht_ab".into()));
    let b = i
        .ok(&t, &m, "distribution.resolve", json!({ "geschaeftsjahr": 2026, "beschluss_am": "2027-06-14", "amount": "10000.00",
            "gesellschafter": [{ "name": "Martin Muster", "anteil_prozent": "60" }, { "name": "Muster Holding GmbH", "anteil_prozent": "40", "kapitalgesellschaft": true }] }))
        .await;
    assert!(warn_codes(&b).contains(&"verteilung_weicht_ab".into()), "{b}");

    // the Stammkapital of the Gesellschaftsvertrag (vw-ges-001, -002): a GmbH below 25.000 Euro is
    // refused; one that disagrees with the Nennbeträge warns and stops the split of a distribution
    let vertrag =
        |k: &str| json!({ "valid_from": "2026-01-01", "stammkapital": k, "geschaeftsfuehrer": ["Martin Muster"] });
    let (s, e) = i.cmd(&t, &m, "gesellschaftsvertrag.record", vertrag("10000")).await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    let st = i.ok(&t, &m, "gesellschaftsvertrag.record", vertrag("30000")).await;
    assert!(
        warn_codes(&st).contains(&"stammkapital_weicht_ab".into()) && st["stammkapital_weicht_ab"] == true,
        "{st}"
    );
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "distribution.resolve",
            json!({ "geschaeftsjahr": 2026, "beschluss_am": "2027-06-14", "amount": "10000.00" }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");
    let st = i.ok(&t, &m, "gesellschaftsvertrag.record", vertrag("25000")).await;
    assert!(!warn_codes(&st).contains(&"stammkapital_weicht_ab".into()), "{st}");
    // a share with cents is refused (§ 5 Abs. 2 GmbHG)
    let (s, _) = i
        .cmd(&t, &m, "gesellschafter.record", martin("12500.50", Some(&id)))
        .await;
    assert_eq!(s, 422);
    // erworbene eigene Anteile (SKR04 2909) stay out of the Gezeichnetes Kapital; a balance on them
    // warns and stops the split of a distribution (vw-ges-001; kb gesellschafter-stammdaten.md)
    i.ok(
        &t,
        &m,
        "konto.create",
        json!({ "number": "2909", "kind": "eigenkapital", "name": "Eigene Anteile" }),
    )
    .await;
    i.ok(&t, &m, "buchung.post", json!({ "date": "2026-07-01", "text": "Erwerb eigener Anteile", "rows": [
            { "konto": "2909", "side": "debit", "amount": "1000.00" }, { "konto": "1800", "side": "credit", "amount": "1000.00" } ],
            "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Martin Muster", "zweck": "eigene Anteile" } }))
        .await;
    let st = i.q(&t, &m, "gesellschafter.status", json!({})).await;
    assert_eq!(
        (
            st["kontosaldo"].as_str(),
            st["eigene_anteile"].as_str(),
            st["stammkapital_weicht_ab"].as_bool()
        ),
        (Some("25000.00"), Some("1000.00"), Some(false)),
        "{st}"
    );
    let st = i.ok(&t, &m, "gesellschaftsvertrag.record", vertrag("25000")).await;
    assert!(warn_codes(&st).contains(&"eigene_anteile".into()), "{st}");
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "distribution.resolve",
            json!({ "geschaeftsjahr": 2026, "beschluss_am": "2027-06-14", "amount": "10000.00" }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");

    // the recipient of the Gewerbesteuer with a SEPA mandate: its rows are collected
    let r = i
        .ok(&t, &m, "tax_payment.set_recipient",
            json!({ "steuerart": "gewerbesteuer", "stelle": "gemeinde", "sepa_mandat": true, "valid_from": "2027-01-01" }))
        .await;
    assert!(warn_codes(&r).contains(&"mandat_gesondert".into()), "{r}");
    let plan = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    let gew: Vec<&Value> = plan["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["steuerart"] == "gewerbesteuer")
        .collect();
    assert!(
        !gew.is_empty()
            && gew
                .iter()
                .all(|z| z["lastschrift"] == true && z["empfaenger"] == "Gemeinde"),
        "{plan}"
    );
    assert!(
        plan["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["steuerart"] == "koerperschaftsteuer")
            .all(|z| z["lastschrift"] == false)
    );
    assert_eq!(plan["empfaenger"][0]["steuerart"], "gewerbesteuer");

    // a form name read more than the installation's span ago (default 365 days) warns; an API-Schlüssel
    // outlives the session (with a Freigabeklasse: a key without one only reads, ADR 0047)
    let k = i.schluessel(&t, &m, json!(["submission"])).await;
    let a = i
        .ok(
            &k,
            &m,
            "antrag.prepare",
            json!({ "formular": "sonstige_nachricht", "subject": "Test", "text": "Test" }),
        )
        .await;
    assert!(!warn_codes(&a).contains(&"formularname_alt".into()), "{a}");
    i.clock.set("2027-12-01T09:00:00Z".parse().unwrap());
    let a = i
        .ok(
            &k,
            &m,
            "antrag.prepare",
            json!({ "formular": "sonstige_nachricht", "subject": "Test", "text": "Test" }),
        )
        .await;
    assert!(warn_codes(&a).contains(&"formularname_alt".into()), "{a}");
    i.ende().await;
}

/// Around the Jahresabschluss and what the Bescheide still bring (#134 blocks 3, 4, 5, 7; kb
/// verwaltung/offenlegung-feststellung-transparenzregister.md "Anwendung", verwaltung/steuerzahlungen-und-
/// vorauszahlungen.md, verwaltung/antraege-ueber-elster.md, verwaltung/weitere-pflichten-kalender.md): the
/// Feststellungsbeschluss without a distribution carries the Jahresüberschuss forward; an Androhung brings its six
/// weeks into frist.list; a move of the seat in the master data raises the one-month Frist once, also after the
/// Antrag is prepared; the Abschlusszahlung to expect is the Steuerrückstellung; the projection from the books
/// gives the Hinweis above the Mandant's threshold; intra-Community deliveries in the books bring Intrastat in.
#[tokio::test]
async fn slow_rund_um_den_abschluss() {
    let i = start("2027-06-14T09:00:00Z").await;
    let (t, m) = i.gmbh("abschluss-rund@example.com", "monat").await;
    buecher(&i, &t, &m, "10000.00", "42194.01").await;
    i.ok(&t, &m, "gesellschafter.record",
        json!({ "valid_from": "2026-01-01", "name": "Martin Muster", "kind": "natuerliche_person", "geschaeftsanteil": "25000.00" }))
        .await;
    for (k, w) in [
        ("arbeitnehmer", json!({ "anzahl": "0" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
    ] {
        i.ok(
            &t,
            &m,
            "closing.set_input",
            json!({ "year": 2026, "schluessel": k, "wert": w }),
        )
        .await;
    }
    let f = i
        .q(
            &t,
            &m,
            "closing.feststellungsbeschluss",
            json!({ "geschaeftsjahr": 2026 }),
        )
        .await;
    let text = f["text"].as_str().unwrap();
    for teil in [
        "Der alleinige Gesellschafter Martin Muster beschließt",
        "2. Der Jahresüberschuss von 42.194,01 Euro wird auf neue Rechnung vorgetragen.",
    ] {
        assert!(text.contains(teil), "{teil} in {text}");
    }
    assert_eq!(f["gewinnvortrag_danach"], "52194.01");

    let a = i
        .ok(
            &t,
            &m,
            "androhung.record",
            json!({ "geschaeftsjahr": 2025, "zugang_am": "2027-06-01", "amount": "2500.00" }),
        )
        .await;
    assert_eq!(
        (a["nachfrist_bis"].as_str(), a["in_der_nachfrist"].as_str()),
        (Some("2027-07-13"), Some("0.00")),
        "{a}"
    );
    assert!(warn_codes(&a).contains(&"ordnungsgeld_droht".into()));

    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "street": "Neue Straße 2", "postal_code": "54321", "city": "Neustadt", "sitzverlegung": { "geschaeftsleitung_verlegt_am": "2027-06-01" } }),
    )
    .await;
    let arten = |l: &Value| -> Vec<(String, String)> {
        l["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["meldungsart"].as_str().unwrap().to_string(),
                    f["due_on"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    };
    let l = arten(&i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await);
    assert!(l.contains(&("androhung".into(), "2027-07-13".into())), "{l:?}");
    assert!(l.contains(&("adresse".into(), "2027-07-01".into())), "{l:?}");
    i.ok(&t, &m, "antrag.prepare",
        json!({ "formular": "adresse", "postal_address": "Neue Straße 2, 54321 Neustadt", "event_on": "2027-06-01", "sitzverlegung": true }))
        .await;
    let l = arten(&i.q(&t, &m, "frist.list", json!({ "year": 2027 })).await);
    assert_eq!(l.iter().filter(|x| x.0 == "adresse").count(), 1, "{l:?}");

    // the Rückstellung of 2026 is the Abschlusszahlung to expect; the projection of 2027 from the books
    i.ok(&t, &m, "buchung.post", json!({ "date": "2026-12-31", "text": "Körperschaftsteuerrückstellung", "rows": [
        { "konto": "7600", "side": "debit", "amount": "6000.00" }, { "konto": "3040", "side": "credit", "amount": "6000.00" } ],
        "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster GmbH", "zweck": "Rückstellung" } }))
        .await;
    i.ok(&t, &m, "buchung.post", json!({ "date": "2027-03-31", "text": "Zinserträge", "rows": [
        { "konto": "1800", "side": "debit", "amount": "12000.00" }, { "konto": "7100", "side": "credit", "amount": "12000.00" } ],
        "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster GmbH", "zweck": "Zinsen" } }))
        .await;
    let o = i.q(&t, &m, "tax_payment.outlook", json!({ "year": 2027 })).await;
    assert_eq!(o["abschlusszahlungen"][0]["steuerart"], "koerperschaftsteuer", "{o}");
    assert_eq!(o["abschlusszahlungen"][0]["rueckstellung"], "6000.00", "{o}");
    let h = &o["hochrechnung"];
    assert_eq!(
        (
            h["ergebnis_bisher"].as_str(),
            h["months"].as_u64(),
            h["ergebnis_jahr"].as_str()
        ),
        (Some("12000.00"), Some(6), Some("24000.00")),
        "{h}"
    );
    assert!(h["notice"].is_null(), "no threshold, no Hinweis: {h}");
    let o = i
        .q(
            &t,
            &m,
            "tax_payment.outlook",
            json!({ "year": 2027, "schwelle": "100.00" }),
        )
        .await;
    assert!(o["hochrechnung"]["notice"].is_string(), "{o}");

    // intra-Community deliveries above the threshold in the books bring Intrastat into the calendar
    i.ok(&t, &m, "buchung.post", json!({ "date": "2027-04-30", "text": "Lieferung EU", "rows": [
        { "konto": "1200", "side": "debit", "amount": "1000000.01" },
        { "konto": "4125", "side": "credit", "amount": "1000000.01", "steuerschluessel": "FREI_IGL" } ], "leistungsdatum": "2027-04-30",
        "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster GmbH", "zweck": "Lieferung" } }))
        .await;
    let k = i.q(&t, &m, "obligation.calendar", json!({ "year": 2027 })).await;
    let intra = k["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "intrastat")
        .unwrap();
    assert_eq!(intra["trifft_zu"], true, "{intra}");
    let h = intra["notice"].as_str().unwrap();
    assert!(h.contains("Versendung") && h.contains("Pflicht ab April"), "{intra}");
    assert_eq!(intra["von"], "2027-04-01", "{intra}");
    assert!(intra["question"].as_str().unwrap().contains("ohne Verkauf"), "{intra}");
    let tr = k["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "transparenzregister")
        .unwrap();
    assert!(tr["notice"].as_str().unwrap().contains("19,80"), "{tr}");
    i.ende().await;
}

/// The seed of the Verwaltung (#134 block 9): the Muster GmbH with its Gesellschafter, a confirmed
/// Vorauszahlungsbescheid whose amounts stand in the plan, an open Jahresbescheid with one constructed
/// deviation and its Einspruchsfrist, and the Neu Muster GmbH in Gründung with the days of the kb example.
#[tokio::test]
async fn seed_der_verwaltung() {
    let (i, vars) = seeded("2027-03-10T09:00:00Z", Some("muster-gmbh-verwaltung")).await;
    let pw = "muster-passwort-2026"; // leakguard: allow (synthetic seed password)
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "erika.muster@example.com", "password": pw }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    let m = vars["mandant"].to_string();
    let st = i.q(&t, &m, "gesellschafter.status", json!({})).await;
    assert_eq!(
        (st["stammkapital"].as_str(), st["kontosaldo"].as_str()),
        (Some("25000.00"), Some("25000.00")),
        "{st}"
    );
    let plan = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    let kst: Vec<&Value> = plan["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["steuerart"] == "koerperschaftsteuer" && z["kind"] == "vorauszahlung")
        .collect();
    assert!(kst.len() == 4 && kst.iter().all(|z| z["amount"] == "1055.00"), "{plan}");
    let v = i.q(&t, &m, "bescheid.comparison", json!({ "id": vars["jb"] })).await;
    assert_eq!(v["eigene"], 3, "{v}");
    let neu = vars["neu"].to_string();
    let c = i.q(&t, &neu, "formation.checklist", json!({})).await;
    assert_eq!(c["in_gruendung"], true, "{c}");
    i.ende().await;
}

/// Synthetic books of 2026 for a distribution: Stammkapital 25.000 (2900), a Gewinnvortrag (2970) and revenue
/// without tax (4200) on the bank (1800), each with an Eigenbeleg; nothing else, so the Jahresüberschuss is the revenue.
async fn buecher(i: &I, t: &str, m: &str, gewinnvortrag: &str, erloese: &str) {
    for (konto, betrag, text) in [
        ("2900", "25000.00", "Stammkapital"),
        ("2970", gewinnvortrag, "Gewinnvortrag"),
        ("7100", erloese, "Zinserträge"),
    ] {
        i.ok(
            t,
            m,
            "buchung.post",
            json!({ "date": "2026-06-30", "text": text, "rows": [
                { "konto": "1800", "side": "debit", "amount": betrag }, { "konto": konto, "side": "credit", "amount": betrag } ],
                "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster GmbH", "zweck": text } }),
        )
        .await;
    }
}

/// What may be distributed, checked before the resolution, and the Gesellschafterbeschluss as the Beleg (kb
/// verwaltung/gewinnausschuettung-gmbh.md, "Anwendung": Stammkapital 25.000,00, Gewinnvortrag 10.000,00,
/// Jahresüberschuss 42.194,01, verfügbar 52.194,01; vw-aus-001, -003): one cent above is refused and nothing is
/// written; the deadline 30.11.2027 of a small company; without a day of payment the day after counts; the text of
/// the kb template; distribution.post is refused before the signed document and cites it in every Buchung.
#[tokio::test]
async fn slow_ausschuettung_rahmen_und_beschluss() {
    let i = start("2027-06-14T09:00:00Z").await;
    let (t, m) = i.gmbh("beschluss@example.com", "monat").await;
    let bk = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 5), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await;
    buecher(&i, &t, &m, "10000.00", "42194.01").await;
    // Before the size class is known, the earlier day of a larger company (§ 42a Abs. 2: eight months).
    let r = i
        .q(&t, &m, "distribution.available", json!({ "geschaeftsjahr": 2026 }))
        .await;
    assert_eq!(r["frist_des_beschlusses"], "2027-08-31", "{r}");
    for (k, w) in [
        ("arbeitnehmer", json!({ "anzahl": "0" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
    ] {
        i.ok(
            &t,
            &m,
            "closing.set_input",
            json!({ "year": 2026, "schluessel": k, "wert": w }),
        )
        .await;
    }
    let r = i
        .q(&t, &m, "distribution.available", json!({ "geschaeftsjahr": 2026 }))
        .await;
    assert_eq!(
        (
            r["jahresueberschuss"].as_str(),
            r["gewinnvortrag"].as_str(),
            r["available"].as_str(),
            r["eigenkapital"].as_str(),
            r["stammkapital"].as_str(),
            r["frist_des_beschlusses"].as_str()
        ),
        (
            Some("42194.01"),
            Some("10000.00"),
            Some("52194.01"),
            Some("77194.01"),
            Some("25000.00"),
            Some("2027-11-30")
        ),
        "{r}"
    );
    assert!(r["festgestellt_am"].is_null(), "figures of the books as they stand");
    let beschluss = |betrag: &str| {
        json!({ "geschaeftsjahr": 2026, "beschluss_am": "2027-06-14", "amount": betrag,
                "gesellschafter": [{ "name": "Martin Muster", "anteil_prozent": "100" }] })
    };
    let mut vorab = beschluss("1000.00");
    vorab["beschluss_am"] = json!("2026-10-01");
    let (s, e) = i.cmd(&t, &m, "distribution.resolve", vorab).await;
    assert_eq!(
        e["code"], "not_allowed",
        "an advance distribution is not supported: {s} {e}"
    );
    assert!(e["next_step"].is_string());
    let (s, e) = i.cmd(&t, &m, "distribution.resolve", beschluss("52194.02")).await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    let b = i.ok(&t, &m, "distribution.resolve", beschluss("40000.00")).await;
    assert_eq!(b["zufluss"], "2027-06-15", "the day after the resolution");
    assert!(warn_codes(&b).contains(&"zufluss_day_after_resolution".into()));
    let text = b["text"].as_str().unwrap();
    for teil in [
        "Der alleinige Gesellschafter Martin Muster beschließt unter Verzicht auf alle Formen und Fristen der Einberufung",
        "zusammen 52.194,01 Euro, werden 40.000,00 Euro an den Gesellschafter ausgeschüttet; 12.194,01 Euro werden auf neue Rechnung vorgetragen.",
        "Die Ausschüttung ist am 15.06.2027 zur Auszahlung fällig.",
    ] {
        assert!(text.contains(teil), "{teil} in {text}");
    }
    let buchen = json!({ "beschluss_id": b["id"], "bank_account_id": bk["bank_account_id"] });
    let (s, e) = i.cmd(&t, &m, "distribution.post", buchen.clone()).await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Gesellschafterbeschluss unterschrieben\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let beleg_id = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await["beleg_id"]
        .as_str()
        .unwrap()
        .to_string();
    i.ok(
        &t,
        &m,
        "distribution.record_signed",
        json!({ "id": b["id"], "am": "2027-06-14", "beleg_id": beleg_id }),
    )
    .await;
    let g = i.ok(&t, &m, "distribution.post", buchen.clone()).await;
    assert_eq!(
        (
            g["abfluss_bank"].as_str(),
            g["verbindlichkeit_gesellschafter_danach"].as_str()
        ),
        (Some("40000.00"), Some("0.00")),
        "{g}"
    );
    for id in g["buchungen"].as_array().unwrap() {
        let j = i.q(&t, &m, "buchung.get", json!({ "buchung_id": id })).await;
        assert!(
            j.to_string().contains(&beleg_id),
            "every Buchung cites the resolution: {j}"
        );
    }
    let (s, _) = i.cmd(&t, &m, "distribution.post", buchen).await;
    assert_eq!(s, 409, "booked once");
    i.ende().await;
}

fn vorschlag<'a>(v: &'a Value, s: &str) -> &'a Value {
    v["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["schluessel"] == s)
        .unwrap_or(&Value::Null)
}

/// The statutory reserve of a UG (ja-abschluss-024 to -026; § 5a Abs. 3 GmbHG), end to end in both charts: the
/// reserve follows the taxes and is posted with the closing entries (Vortrag rebooked, a quarter of the
/// Jahresüberschuss into the reserve), the Rahmen of the distribution is refused until then and excludes it
/// afterwards (the quarter cannot be distributed), the equity is unchanged, the Bilanz shows Bilanzgewinn
/// instead of A.IV and A.V. A year without a positive base posts nothing and leaves the Rahmen as a GmbH's.
#[tokio::test]
async fn slow_ug_ruecklage_und_ausschuettung() {
    let i = start("2027-06-14T09:00:00Z").await;
    for (kr, email) in [("skr04", "ug4@example.com"), ("skr03", "ug3@example.com")] {
        let k = |a: &'static str, b: &'static str| if kr == "skr04" { a } else { b };
        let (t, m) = i.gesellschaft(email, "monat", kr, "ug").await;
        for (konto, betrag, text) in [
            (k("2900", "0800"), "25000.00", "Stammkapital"),
            (k("2970", "0860"), "10000.00", "Gewinnvortrag"),
            (k("7100", "2660"), "42194.01", "Erträge"),
        ] {
            i.ok(
                &t,
                &m,
                "buchung.post",
                json!({ "date": "2026-06-30", "text": text, "rows": [
                    { "konto": k("1800", "1200"), "side": "debit", "amount": betrag }, { "konto": konto, "side": "credit", "amount": betrag } ],
                    "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster UG", "zweck": text } }),
            )
            .await;
        }
        for (s, w) in [
            ("arbeitnehmer", json!({ "anzahl": "0" })),
            ("vorjahr", json!({ "neugruendung": true })),
            ("holding", json!({ "nur_beteiligungen": false })),
            ("hebesatz", json!({ "prozent": "400" })),
        ] {
            i.ok(
                &t,
                &m,
                "closing.set_input",
                json!({ "year": 2026, "schluessel": s, "wert": w }),
            )
            .await;
        }
        let (s, e) = i
            .post(
                "/v1/queries/distribution.available",
                Some(&t),
                Some(&m),
                json!({ "geschaeftsjahr": 2026 }),
            )
            .await;
        assert_eq!(
            (s, e["code"].as_str()),
            (409, Some("conflict")),
            "the reserve is not posted yet: {e}"
        );
        assert!(e["next_step"].as_str().unwrap().contains("Abschlussbuchungen"), "{e}");
        // Everything the year asks except the reserve: declined or posted; the taxes last.
        let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
        for x in w["proposals"].as_array().unwrap() {
            if x["state"] == "frage"
                && x["kind"] == "gefragt"
                && x["eingabe"].is_string()
                && !x["schluessel"].as_str().unwrap().ends_with("steuer")
                && x["schluessel"] != "solidaritaetszuschlag"
            {
                i.ok(&t, &m, "closing.set_input", json!({ "year": 2026, "schluessel": format!("verzicht_{}", x["schluessel"].as_str().unwrap()), "wert": { "verzicht": true } })).await;
            }
        }
        i.ok(&t, &m, "abschlussbuchung.adopt", json!({ "year": 2026 })).await;
        let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
        assert_eq!(
            vorschlag(&w, "ug_ruecklage")["rows"],
            json!([]),
            "announced, not computed, before the taxes: {w}"
        );
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "abschlussbuchung.adopt",
                json!({ "year": 2026, "schluessel": "ug_ruecklage" }),
            )
            .await;
        assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");
        // The reserve is formed by law: no Verzicht (ja-abschluss-051).
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "closing.set_input",
                json!({ "year": 2026, "schluessel": "verzicht_ug_ruecklage", "wert": { "verzicht": true } }),
            )
            .await;
        assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
        for st in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"] {
            i.ok(
                &t,
                &m,
                "abschlussbuchung.adopt",
                json!({ "year": 2026, "schluessel": st }),
            )
            .await;
        }
        // The reserve: a quarter of the Jahresüberschuss after the taxes, the Vortrag rebooked in full.
        let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
        let (einst, rueck, vor, nach) = (
            k("7765", "2496"),
            k("2930", "0846"),
            k("2970", "0860"),
            k("7700", "2860"),
        );
        let rl = &vorschlag(&w, "ug_ruecklage")["rows"];
        assert_eq!(
            (
                rl[0]["konto"].as_str(),
                rl[0]["side"].as_str(),
                rl[1]["konto"].as_str(),
                rl[1]["side"].as_str()
            ),
            (Some(einst), Some("debit"), Some(rueck), Some("credit")),
            "{w}"
        );
        let gv = &vorschlag(&w, "ug_gewinnvortrag")["rows"];
        assert_eq!(
            (
                gv[0]["konto"].as_str(),
                gv[0]["amount"].as_str(),
                gv[1]["konto"].as_str()
            ),
            (Some(vor), Some("10000.00"), Some(nach)),
            "{w}"
        );
        let (s, e) = i
            .post(
                "/v1/queries/distribution.available",
                Some(&t),
                Some(&m),
                json!({ "geschaeftsjahr": 2026 }),
            )
            .await;
        assert_eq!(
            (s, e["code"].as_str()),
            (409, Some("conflict")),
            "refused until the reserve is posted: {e}"
        );
        i.ok(&t, &m, "abschlussbuchung.adopt", json!({ "year": 2026 })).await;
        let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
        assert_eq!(
            (
                vorschlag(&w, "ug_ruecklage")["state"].as_str(),
                vorschlag(&w, "ug_gewinnvortrag")["state"].as_str()
            ),
            (Some("gebucht"), Some("gebucht")),
            "{w}"
        );
        let r = i
            .q(&t, &m, "distribution.available", json!({ "geschaeftsjahr": 2026 }))
            .await;
        let b = |k: &str| {
            r[k].as_str()
                .unwrap_or_else(|| panic!("{k}: {r}"))
                .parse::<decuma_core::Betrag>()
                .unwrap()
        };
        let (jue, ruecklage) = (b("jahresueberschuss"), b("einstellung_gesetzliche_ruecklage"));
        let viertel = jue / decuma_core::Betrag::from(4);
        assert!(
            (ruecklage - viertel).abs() <= "0.005".parse().unwrap(),
            "a quarter of {jue}: {ruecklage}"
        );
        assert_eq!(
            (b("gewinnvortrag"), b("verlustvortrag")),
            (decuma_core::Betrag::from(10000), decuma_core::Betrag::ZERO),
            "{r}"
        );
        assert_eq!(b("available"), jue + b("gewinnvortrag") - ruecklage, "{r}");
        assert_eq!(
            b("eigenkapital"),
            b("stammkapital") + b("gewinnvortrag") + jue,
            "the equity is unchanged by the reserve: {r}"
        );
        // The E-Bilanz of the UG: the Bilanzgewinn with the Ergebnisverwendung, every Konto mapped
        // in both charts (ja-ebilanz-031, -032).
        for (k, w) in [
            ("haftungsverhaeltnisse", json!({ "keine": true })),
            ("vorschuesse_geschaeftsfuehrer", json!({ "keine": true })),
        ] {
            i.ok(
                &t,
                &m,
                "closing.set_input",
                json!({ "year": 2026, "schluessel": k, "wert": w }),
            )
            .await;
        }
        i.ok(&t, &m, "jahresabschluss.prepare", json!({ "year": 2026 })).await;
        let eb = i.q(&t, &m, "ebilanz.get", json!({ "year": 2026 })).await;
        let zeile = |k: &str| {
            eb["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|z| z["schluessel"] == k)
                .map(|z| z["wert"].clone())
        };
        assert!(eb["nicht_unterstuetzt"].is_null(), "{eb}");
        assert_eq!(
            zeile("bs.eqLiab.equity.profitLoss"),
            zeile("incomeUse.gainLoss"),
            "{eb}"
        );
        assert_eq!(
            zeile("bs.eqLiab.equity.revenueRes.legal").and_then(|v| v.as_str().map(String::from)),
            Some(ruecklage.to_string()),
            "{eb}"
        );
        // What a GmbH could distribute, a UG cannot: the quarter stays.
        let beschluss = |betrag: String| {
            json!({ "geschaeftsjahr": 2026, "beschluss_am": "2027-06-14", "amount": betrag,
            "gesellschafter": [{ "name": "Martin Muster", "anteil_prozent": "100" }] })
        };
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "distribution.resolve",
                beschluss((jue + b("gewinnvortrag")).to_string()),
            )
            .await;
        assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
        let ok = i
            .ok(&t, &m, "distribution.resolve", beschluss(b("available").to_string()))
            .await;
        assert_eq!(
            ok["amount"].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap(),
            b("available")
        );
        // The Bilanz: Bilanzgewinn in place of A.IV and A.V, the reserve in A.III.1.
        let bil = i
            .q(
                &t,
                &m,
                "report.balance_sheet",
                json!({ "bis": "2026-12-31", "form": "gross" }),
            )
            .await;
        let passiva = bil["passiva"].to_string();
        assert!(
            passiva.contains("passiva.A.VI") && !passiva.contains("passiva.A.IV") && !passiva.contains("passiva.A.V\""),
            "{passiva}"
        );
        assert_eq!(bil["checked"], true, "{bil}");
        // The Saldenvortrag: the Bilanzgewinn opens on the Gewinnvortrag Konto, the reserve on its own; the
        // Konten of the transfer open with nothing.
        let sv = i.q(&t, &m, "year.balance_carryforward", json!({ "year": 2026 })).await;
        let saldo = |konto: &str| {
            sv["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|z| z["konto"] == konto)
                .map(|z| z["saldo"].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap())
        };
        assert_eq!(
            (saldo(vor), saldo(rueck), saldo(einst), saldo(nach)),
            (Some(-b("available")), Some(-ruecklage), None, None),
            "{sv}"
        );
        assert_eq!(sv["summe_soll"], sv["summe_haben"]);
    }
    // No positive base: nothing is posted, the Rahmen reads as a GmbH's.
    let (t, m) = i.gesellschaft("ug0@example.com", "monat", "skr04", "ug").await;
    buecher(&i, &t, &m, "10000.00", "0.01").await;
    for (s, w) in [
        ("arbeitnehmer", json!({ "anzahl": "0" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
    ] {
        i.ok(
            &t,
            &m,
            "closing.set_input",
            json!({ "year": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    i.ok(&t, &m, "buchung.post", json!({ "date": "2026-07-01", "text": "Aufwand", "rows": [
        { "konto": "6310", "side": "debit", "amount": "500.00" }, { "konto": "1800", "side": "credit", "amount": "500.00" } ],
        "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster", "zweck": "Miete" } })).await;
    let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    assert!(
        vorschlag(&w, "ug_ruecklage").is_null() && vorschlag(&w, "ug_gewinnvortrag").is_null(),
        "a loss: no reserve, no entry: {w}"
    );
    let r = i
        .q(&t, &m, "distribution.available", json!({ "geschaeftsjahr": 2026 }))
        .await;
    assert_eq!(
        (
            r["einstellung_gesetzliche_ruecklage"].as_str(),
            r["gewinnvortrag"].as_str(),
            r["available"].as_str()
        ),
        (Some("0"), Some("10000.00"), Some("9500.01")),
        "{r}"
    );
    i.ende().await;
}

/// The year change of a UG with a reserve (Bilanzidentität, § 252 Abs. 1 Nr. 1 HGB): after the 2026 closing entries
/// incl. the reserve, the Jahresabschluss and the lock (Saldenvortrag posted on 2027-01-01), the opening Bilanz of
/// 2027 equals the closing Bilanz of 2026: both sides, the equity in total, the reserve on 2930, and the Bilanzgewinn
/// opened on 2970 once, not counted twice.
#[tokio::test]
async fn slow_ug_saldenvortrag_eroeffnungsbilanz_gleich_schlussbilanz() {
    let i = start("2027-06-14T09:00:00Z").await;
    let (t, m) = i.gesellschaft("ugsv@example.com", "monat", "skr04", "ug").await;
    buecher(&i, &t, &m, "10000.00", "42194.01").await;
    for (s, w) in [
        ("arbeitnehmer", json!({ "anzahl": "0" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
        ("hebesatz", json!({ "prozent": "400" })),
    ] {
        i.ok(
            &t,
            &m,
            "closing.set_input",
            json!({ "year": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    for x in w["proposals"].as_array().unwrap() {
        let k = x["schluessel"].as_str().unwrap();
        if x["state"] == "frage"
            && x["kind"] == "gefragt"
            && x["eingabe"].is_string()
            && !k.ends_with("steuer")
            && k != "solidaritaetszuschlag"
        {
            i.ok(
                &t,
                &m,
                "closing.set_input",
                json!({ "year": 2026, "schluessel": format!("verzicht_{k}"), "wert": { "verzicht": true } }),
            )
            .await;
        }
    }
    i.ok(&t, &m, "abschlussbuchung.adopt", json!({ "year": 2026 })).await;
    for st in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.adopt",
            json!({ "year": 2026, "schluessel": st }),
        )
        .await;
    }
    i.ok(&t, &m, "abschlussbuchung.adopt", json!({ "year": 2026 })).await;
    i.ok(&t, &m, "jahresabschluss.prepare", json!({ "year": 2026 })).await;
    i.ok(&t, &m, "year.festschreiben", json!({ "year": 2026 })).await;

    let bilanz = |bis: &str| {
        i.q(
            &t,
            &m,
            "report.balance_sheet",
            json!({ "bis": bis, "ohne_vergleich": true }),
        )
    };
    let (zu, auf) = (bilanz("2026-12-31").await, bilanz("2027-01-01").await);
    // Every Konto line of the passiva side by number, every Konto of the aktiva side: the same amounts.
    fn konten(b: &Value, seite: &str) -> std::collections::BTreeMap<String, String> {
        fn lauf(n: &Value, m: &mut std::collections::BTreeMap<String, String>) {
            for k in n["konten"].as_array().into_iter().flatten() {
                if let Some(nr) = k["konto"].as_str() {
                    m.insert(nr.to_string(), k["wert"].as_str().unwrap().to_string());
                }
            }
            for c in n["kinder"].as_array().into_iter().flatten() {
                lauf(c, m);
            }
        }
        let mut m = Default::default();
        for n in b[seite].as_array().unwrap() {
            lauf(n, &mut m);
        }
        m
    }
    let betrag = |v: &Value| v.as_str().unwrap().parse::<decuma_core::Betrag>().unwrap();
    assert_eq!(
        (betrag(&zu["summe_aktiva"]), betrag(&zu["summe_passiva"])),
        (betrag(&auf["summe_aktiva"]), betrag(&auf["summe_passiva"])),
        "{auf}"
    );
    assert_eq!(zu["checked"], true);
    assert_eq!(auf["checked"], true, "{auf}");
    assert_eq!(konten(&zu, "aktiva"), konten(&auf, "aktiva"));
    let ek = |b: &Value| {
        betrag(
            &b["passiva"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["position"] == "passiva.A")
                .unwrap()["wert"],
        )
    };
    assert_eq!(ek(&zu), ek(&auf), "equity: {auf}");
    let (kz, ka) = (konten(&zu, "passiva"), konten(&auf, "passiva"));
    assert_eq!(kz.get("2930"), ka.get("2930"), "the reserve opens once");
    assert_eq!(kz.get("2900"), ka.get("2900"));
    // The Bilanzgewinn of 2026 (A.VI of the closing Bilanz) is the Gewinnvortrag 2970 of the opening Bilanz.
    fn knoten<'a>(n: &'a [Value], pos: &str) -> Option<&'a Value> {
        n.iter().find_map(|x| {
            if x["position"] == pos {
                Some(x)
            } else {
                knoten(x["kinder"].as_array().map_or(&[], |v| v), pos)
            }
        })
    }
    let bg = betrag(
        &knoten(zu["passiva"].as_array().unwrap(), "passiva.A.VI").expect("Bilanzgewinn in the closing Bilanz")["wert"],
    );
    assert_eq!(
        ka.get("2970").map(|v| v.parse::<decuma_core::Betrag>().unwrap()),
        Some(bg),
        "{auf}"
    );
    assert!(!ka.contains_key("7765") && !ka.contains_key("7700"), "{ka:?}");
    i.ende().await;
}

/// The Gewinnausschüttung in the Journal and its Anmeldung (kb verwaltung/gewinnausschuettung-gmbh.md;
/// vw-aus-002, the day path): two Gesellschafter with Kirchensteuer 9 and 8 percent, 80.000 gross.
/// The resolution on its day, withholding, payout and payment on the day of receipt; the
/// liability to the Gesellschafter ends at 0, Konto 3760 keeps the 0,87 of the rounding. The
/// Anmeldung declares 19.583 Kapitalertragsteuer; an API-Schlüssel never releases it, a human
/// does; after the Transferticket it is locked; the payment row is due on the same day.
#[tokio::test]
async fn ausschuettung_buchen_und_anmelden() {
    let i = start("2027-06-30T09:00:00Z").await;
    let (t, m) = i.gmbh("ausschuettung@example.com", "monat").await;
    let bk = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 1), "opening_balance": "0.00", "opened_on": "2027-01-01" }),
        )
        .await;
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Gesellschafterbeschluss\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let beleg = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    buecher(&i, &t, &m, "10000.00", "100000.00").await;
    // The payees from the master data: the Kirchensteuermerkmal with its Religionsgemeinschaft
    // (A) or without (B).
    for (n, merkmal) in [
        (
            "A",
            json!({ "satz": "9", "year": 2027, "religionsgemeinschaft": "römisch-katholisch" }),
        ),
        ("B", json!({ "satz": "8", "year": 2027 })),
    ] {
        i.ok(
            &t,
            &m,
            "gesellschafter.record",
            json!({ "valid_from": "2026-01-01", "name": n, "kind": "natuerliche_person", "geschaeftsanteil": "12500",
                    "kirchensteuermerkmal": merkmal, "kirchensteuermerkmal_am": "2026-10-15" }),
        )
        .await;
    }
    let b = i
        .ok(
            &t,
            &m,
            "distribution.resolve",
            json!({ "geschaeftsjahr": 2026, "beschluss_am": "2027-06-14", "auszahlungstag": "2027-06-30", "amount": "80000.00" }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "distribution.record_signed",
        json!({ "id": b["id"], "am": "2027-06-14", "beleg_id": beleg["beleg_id"] }),
    )
    .await;
    // The data of the Steuerbescheinigung only after the payout and the payment of the tax.
    let bsch = json!({ "beschluss_id": b["id"] });
    let (s, e) = i
        .post(
            "/v1/queries/distribution.certificate_data",
            Some(t.as_str()),
            Some(m.as_str()),
            bsch.clone(),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");
    let r = i
        .ok(
            &t,
            &m,
            "distribution.post",
            json!({ "beschluss_id": b["id"], "bank_account_id": bk["bank_account_id"] }),
        )
        .await;
    assert_eq!(
        (
            r["verbindlichkeit_gesellschafter_danach"].as_str(),
            r["rest_einbehaltung"].as_str(),
            r["tag"]["kapitalertragsteuer_abzufuehren"].as_str()
        ),
        (Some("0.00"), Some("0.87"), Some("19583"))
    );
    assert_eq!(r["buchungen"].as_array().unwrap().len(), 4);
    assert!(warn_codes(&r).contains(&"rounding_remainder_withholding".into()));
    let d = i.q(&t, &m, "distribution.certificate_data", bsch).await;
    assert_eq!(
        (d[0]["gesellschafter"].as_str(), d[0]["daten"]["zahlungstag"].as_str()),
        (Some("A"), Some("2027-06-30")),
        "{d}"
    );
    // Each certificate carries that Gesellschafter's withholding to the cent.
    for (n, g) in r["tag"]["je_gesellschafter"].as_array().unwrap().iter().enumerate() {
        assert_eq!(d[n]["daten"]["kapitalertragsteuer"], g["kapitalertragsteuer"], "{d}");
        assert_eq!(d[n]["daten"]["kirchensteuer"], g["kirchensteuer"], "{d}");
    }
    let blatt = i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": "3760" })).await;
    assert_eq!(blatt["closing_balance"], "-0.87", "{blatt}");
    // The Steuerbescheinigung of A as PDF (vw-aus-016): Kirchensteuer withheld needs the
    // Religionsgemeinschaft, given or stored with the Kirchensteuermerkmal (B has none stored);
    // issued once, then locked (the same one again).
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "distribution.issue_certificate",
            json!({ "beschluss_id": b["id"], "gesellschafter": "B", "anschrift": "Beispielweg 3, 12345 Musterstadt" }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    let aus =
        json!({ "beschluss_id": b["id"], "gesellschafter": "A", "anschrift": "Beispielweg 2, 12345 Musterstadt" });
    let c1 = i.ok(&t, &m, "distribution.issue_certificate", aus.clone()).await;
    assert_eq!(
        (
            c1["media_type"].as_str(),
            c1["daten"]["ergaenzend"].as_bool(),
            c1["daten"]["religionsgemeinschaft"].as_str()
        ),
        (Some("application/pdf"), Some(false), Some("römisch-katholisch"))
    );
    assert_eq!(
        c1["daten"]["betraege"]["kapitalertragsteuer"],
        d[0]["daten"]["kapitalertragsteuer"]
    );
    let c2 = i.ok(&t, &m, "distribution.issue_certificate", aus).await;
    assert_eq!(
        (c2["id"].clone(), c2["content"].clone()),
        (c1["id"].clone(), c1["content"].clone())
    );
    let alle = i
        .q(&t, &m, "distribution.certificates", json!({ "beschluss_id": b["id"] }))
        .await;
    assert_eq!(alle.as_array().unwrap().len(), 1);

    let a = i
        .q(
            &t,
            &m,
            "kapitalertragsteuer_anmeldung.get",
            json!({ "zufluss": "2027-06-30" }),
        )
        .await;
    assert_eq!(
        (
            a["werte"]["kapitalertragsteuer"].as_str(),
            a["werte"]["kapitalertraege"].as_str(),
            a["frist"].as_str()
        ),
        (Some("19583"), Some("80000.00"), Some("2027-06-30"))
    );
    let frei = json!({ "zufluss": "2027-06-30", "hash": a["stand_hash"], "checked": true });
    let k = i.schluessel(&t, &m, json!(["filing", "submission"])).await;
    let (s, x) = i
        .cmd(&k, &m, "kapitalertragsteuer_anmeldung.release", frei.clone())
        .await;
    assert_eq!((s, x["code"].as_str()), (403, Some("needs_human")), "{x}");
    i.ok(&t, &m, "kapitalertragsteuer_anmeldung.release", frei.clone())
        .await;
    i.ok(
        &t,
        &m,
        "kapitalertragsteuer_anmeldung.transmit",
        json!({ "zufluss": "2027-06-30" }),
    )
    .await;
    let v = i
        .ok(
            &t,
            &m,
            "kapitalertragsteuer_anmeldung.mark_as_transmitted",
            json!({ "zufluss": "2027-06-30", "transferticket": "et-kapest" }),
        )
        .await;
    assert_eq!(v["state"], "uebermittelt");
    let (s, _) = i.cmd(&t, &m, "kapitalertragsteuer_anmeldung.release", frei).await;
    assert_eq!(s, 409, "locked");
    let p = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2027 })).await;
    let z = p["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["schluessel"] == "kapest-2027-06-30")
        .unwrap();
    // 19.583 + 1.077,10 SolZ + 1.664,51 KiSt.
    assert_eq!(
        (z["due"].as_str(), z["amount"].as_str()),
        (Some("2027-06-30"), Some("22324.61")),
        "{z}"
    );
    i.ende().await;
}

/// A year with a Jahresfehlbetrag (kb verwaltung/offenlegung-feststellung-transparenzregister.md, "Feststellung" and
/// "Anwendung"; vw-offen-007 to -009): the Feststellungsbeschluss carries the loss forward with the Vortrag after it
/// and no distribution; a distribution wished in that year is asked back, never computed; equity below half the
/// Stammkapital brings the warning of § 49 Abs. 3 GmbHG.
#[tokio::test]
async fn slow_feststellung_mit_jahresfehlbetrag() {
    let i = start("2027-06-14T09:00:00Z").await;
    let (t, m) = i.gmbh("fehlbetrag@example.com", "monat").await;
    buecher(&i, &t, &m, "10000.00", "0.01").await;
    let aufwand = |betrag: &'static str| {
        json!({ "date": "2026-09-30", "text": "Aufwand", "rows": [
            { "konto": "6300", "side": "debit", "amount": betrag }, { "konto": "1800", "side": "credit", "amount": betrag } ],
            "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster GmbH", "zweck": "Aufwand" } })
    };
    i.ok(&t, &m, "buchung.post", aufwand("15000.01")).await;
    i.ok(&t, &m, "gesellschafter.record",
        json!({ "valid_from": "2026-01-01", "name": "Martin Muster", "kind": "natuerliche_person", "geschaeftsanteil": "25000.00" }))
        .await;
    let f = i
        .q(
            &t,
            &m,
            "closing.feststellungsbeschluss",
            json!({ "geschaeftsjahr": 2026 }),
        )
        .await;
    let text = f["text"].as_str().unwrap();
    for teil in [
        "einem Jahresfehlbetrag von 15.000,00 Euro wird festgestellt",
        "2. Der Jahresfehlbetrag von 15.000,00 Euro wird auf neue Rechnung vorgetragen. Zusammen mit dem Gewinnvortrag von 10.000,00 Euro ergibt sich ein Verlustvortrag von 5.000,00 Euro. Eine Ausschüttung erfolgt nicht.",
    ] {
        assert!(text.contains(teil), "{teil} in {text}");
    }
    assert_eq!(f["gewinnvortrag_danach"], "-5000.00", "{f}");
    assert!(f["einberufung"].is_null(), "{f}");
    let (s, r) = i
        .post(
            "/v1/queries/distribution.available",
            Some(&t),
            Some(&m),
            json!({ "geschaeftsjahr": 2026, "amount": "1000.00" }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    // Equity 25.000 + 10.000 - 25.000 = 10.000, below 12.500.
    i.ok(&t, &m, "buchung.post", aufwand("10000.00")).await;
    let f = i
        .q(
            &t,
            &m,
            "closing.feststellungsbeschluss",
            json!({ "geschaeftsjahr": 2026 }),
        )
        .await;
    assert!(f["einberufung"].as_str().unwrap().contains("§ 49 Abs. 3 GmbHG"), "{f}");
    i.ende().await;
}

/// Triggers from the books (kb verwaltung/weitere-pflichten-kalender.md, "Folgen für die Software"; vw-kal-006 to
/// -008): the Künstlersozialabgabe counts the net Entgelte by the day of payment, not payments to a GmbH, and asks
/// which rule of § 24 KSVG applies; under Abs. 2 the limit of 1.000 Euro holds. Intrastat names the month a
/// direction becomes due.
#[tokio::test]
async fn slow_ausloeser_aus_den_buechern() {
    let i = start("2027-06-14T09:00:00Z").await;
    let (t, m) = i.gmbh("ausloeser@example.com", "monat").await;
    let partner = |name: &str| json!({ "roles": ["lieferant"], "name": name, "land": "DE", "sitz": "inland" });
    let mut ids = vec![];
    for (name, art) in [
        ("Grafikerin Muster", "natuerliche_person"),
        ("Text Muster GmbH", "juristische_person"),
    ] {
        let g = i.ok(&t, &m, "business_partner.create", partner(name)).await["business_partner_id"].clone();
        i.ok(
            &t,
            &m,
            "business_partner.mark_as_kuenstler",
            json!({ "business_partner_id": g, "kuenstler": true, "kind": art }),
        )
        .await;
        ids.push(g);
    }
    // Invoices of 2026 without Vorsteuer (Eigenbelege): 952,00 and 476,00 to the designer, open until paid; 3.570,00 to
    // the GmbH.
    let mut posten = vec![];
    for (g, brutto, tag) in [
        (&ids[0], "952.00", "2026-05-04"),
        (&ids[0], "476.00", "2026-12-20"),
        (&ids[1], "3570.00", "2026-05-04"),
    ] {
        let e = i
            .ok(
                &t,
                &m,
                "buchung.record",
                json!({ "business_partner_id": g, "paid": "noch_offen", "text": "Gestaltung",
                "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster GmbH", "zweck": "Gestaltung" },
                "belegdaten": { "belegdatum": tag, "rows": [
                    { "category": "buerobedarf", "brutto": brutto, "steuersatz": "19", "steuerschluessel": "VST_KEINE" } ] } }),
            )
            .await;
        posten.push(e["buchung_id"].clone());
    }
    // A capture paid at once on its day: 47,60.
    i.ok(&t, &m, "buchung.record", json!({ "business_partner_id": &ids[0], "paid": "privat_ausgelegt", "text": "Foto",
        "eigenbeleg": { "rationale": "synthetisch", "empfaenger": "Muster GmbH", "zweck": "Foto" },
        "belegdaten": { "belegdatum": "2026-08-03", "rows": [
            { "category": "buerobedarf", "brutto": "47.60", "steuersatz": "19", "steuerschluessel": "VST_KEINE" } ] } }))
        .await;
    // Paid in 2026, except the December invoice, paid in 2027.
    for (p, tag) in [
        (&posten[0], "2026-05-20"),
        (&posten[1], "2027-01-12"),
        (&posten[2], "2026-05-20"),
    ] {
        i.ok(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": p }], "date": tag, "weg": "privat_ausgelegt" }),
        )
        .await;
    }
    let ksa = |k: &Value| {
        k["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == "kuenstlersozialabgabe")
            .unwrap()
            .clone()
    };
    let k = ksa(&i.q(&t, &m, "obligation.calendar", json!({ "year": 2027 })).await);
    assert_eq!(
        k["trifft_zu"], true,
        "rule of § 24 not answered: any Entgelt counts. {k}"
    );
    assert!(
        k["notice"].as_str().unwrap().contains("999,60"),
        "paid in 2026, not to the GmbH: {k}"
    );
    assert!(k["question"].as_str().unwrap().contains("§ 24 Abs. 2 KSVG"), "{k}");
    let k = ksa(&i
        .ok(
            &t,
            &m,
            "obligation.set_inputs",
            json!({ "kuenstlersozialabgabe_grundlage": "abs2" }),
        )
        .await);
    assert_eq!(k["trifft_zu"], false, "999,60 under the limit of Abs. 2: {k}");
    let gp = i
        .q(
            &t,
            &m,
            "business_partner.get_kuenstler",
            json!({ "business_partner_id": &ids[1] }),
        )
        .await;
    assert_eq!(
        (gp["kuenstler"].as_bool(), gp["kind"].as_str()),
        (Some(true), Some("juristische_person")),
        "{gp}"
    );
    // Answers per year: Versendungen above 1 Million in the year before bring Intrastat from January.
    let k = i
        .ok(
            &t,
            &m,
            "obligation.set_inputs",
            json!({ "year": 2026, "versendungen_eu": "1000000.01" }),
        )
        .await;
    let e = |k: &Value, id: &str| {
        k["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        (
            e(&k, "intrastat")["trifft_zu"].as_bool(),
            e(&k, "intrastat")["von"].as_str()
        ),
        (Some(true), Some("2027-01-01")),
        "{k}"
    );
    assert_eq!(k["angaben_vorjahr"]["versendungen_eu"], "1000000.01", "{k}");
    assert!(k["angaben"]["versendungen_eu"].is_null(), "{k}");
    // One-Stop-Shop: the answer of the year counts; exactly 10.000,00 does not exceed the threshold.
    for (wert, an) in [("10000.01", true), ("10000.00", false)] {
        let k = i
            .ok(
                &t,
                &m,
                "obligation.set_inputs",
                json!({ "erloese_nichtunternehmer_eu": wert }),
            )
            .await;
        assert_eq!(e(&k, "oss")["trifft_zu"], an, "{wert}: {k}");
        if an {
            assert!(
                e(&k, "oss")["notice"]
                    .as_str()
                    .unwrap()
                    .contains("Deine Angabe 2027: 10.000,01"),
                "{k}"
            );
        }
    }
    i.ende().await;
}

/// formation.fragebogen_file (#198, kb verwaltung/fragebogen-datensatz-elsterfse.md): open answers come back
/// as questions without a file (never preset); with them the ELSTER data set of the GmbH, with the
/// Geschäftsführerin as Vertreter and neither Steuerberater nor Empfangsbevollmächtigter.
#[tokio::test]
async fn slow_gruendung_fragebogen_datensatz() {
    // SAFETY: only this test reads the variable; the installation's Hersteller-ID (synthetic).
    unsafe { std::env::set_var("DECUMA_ELSTER_HERSTELLER_ID", "12345") };
    let i = start("2027-01-05T09:00:00Z").await;
    let (t, m) = i.gmbh("fse@example.com", "monat").await;
    let stnr = format!("{}0{}", 5133, "12345678");
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": stnr, "street": "Musterweg 1", "postal_code": "12345", "city": "Musterstadt" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "formation.start",
        json!({ "beurkundung": "2027-01-04", "start": "2027-02-01", "start_kind": "new" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "gesellschaftsvertrag.record",
        json!({ "valid_from": "2027-01-04", "stammkapital": "25000", "geschaeftsfuehrer": ["Anna Muster"] }),
    )
    .await;
    i.ok(&t, &m, "gesellschafter.record", json!({ "valid_from": "2027-01-04", "name": "Anna Muster", "kind": "natuerliche_person", "geschaeftsanteil": "25000.00", "date_of_birth": "1980-05-01" }))
        .await;
    let f = i
        .q(
            &t,
            &m,
            "formation.fragebogen_file",
            json!({ "umsatz_gruendungsjahr": "60000.00" }),
        )
        .await;
    let felder: Vec<&str> = f["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["field"].as_str().unwrap())
        .collect();
    assert!(f["content"].is_null(), "{f}");
    for k in ["persons[Anna Muster]", "finanzamt", "einlage", "treuhand", "zahllast"] {
        assert!(felder.contains(&k), "{k}: {felder:?}");
    }
    let f = i
        .q(&t, &m, "formation.fragebogen_file", json!({
            "taetigkeit": "Beratung", "finanzamt": "5133", "umsatz_gruendungsjahr": "60000.00", "umsatz_folgejahr": "90000.00",
            "zahllast": "6000.00", "profit_start_year": "-5000.00", "profit_next_year": "20000.00", "einlage": "bar", "treuhand": false,
            "persons": [{ "first_name": "Anna", "last_name": "Muster", "date_of_birth": "1980-05-01",
                          "address": { "street": "Musterweg 2", "postcode": "12345", "city": "Musterstadt" } }]
        }))
        .await;
    assert_eq!(f["questions"], json!([]), "{f}");
    let x = f["content"].as_str().unwrap();
    assert!(
        x.contains("<OrdNrArt>S</OrdNrArt>") && x.contains("<HerstellerID>12345</HerstellerID>"),
        "{x}"
    );
    assert!(
        x.contains("<Vertreter>")
            && x.contains("<Name>Muster</Name>")
            && x.contains("<KleinUnternUStVerzicht>true</KleinUnternUStVerzicht>"),
        "{x}"
    );
    assert!(!x.contains("Steuerberater") && !x.contains("Empfangsbev"), "{x}");
    assert_eq!(f["file_name"], "fragebogen-kapg.xml");
}

/// The income tax estimate of a self-employed person (#207; kb einkommensteuer/steuerschaetzung-und-
/// ruecklage.md, cases vw-sch-001, 004, 016, 017, 021): a Freiberuflerin on 15 December with 22.000
/// Euro received in November and 1.000 Euro in December. Only the eleven completed months count:
/// 22.000 * 12 / 11 = 24.000, zvE 23.964, Einkommensteuer 2.578 (§ 32a EStG 2026). Without a
/// Vorauszahlungsbescheid no monthly reserve, a Rückfrage. The stored statements of the year (forecast
/// 50.000, other income 10.000, capital income with Kapitalertragsteuer) hold for every later read:
/// zvE 59.964, Einkommensteuer 14.219, the Kapitalertragsteuer never credited. A household of two is
/// asked first.
#[tokio::test]
async fn slow_einkommensteuer_schaetzung() {
    let i = start("2026-12-15T09:00:00Z").await;
    let t = i.account("erika@example.com").await;
    let person = |personen: Value| json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "haushalt": false, "persons": personen });
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            person(json!([{ "first_name": "Erika", "last_name": "Muster" }])),
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let b = i
        .ok(
            &t,
            &m,
            "betrieb.create",
            json!({ "name": "Übersetzungen", "person_id": r["persons"][0], "taetigkeitsart": "freiberuflich" }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "kleinunternehmer": true, "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% AR-1\n%%EOF\n".to_vec())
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
            json!({ "pages": [d["hash"]], "betrieb_id": b["id"] }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": beleg["beleg_id"], "betrieb_id": b["id"], "paid": "bank", "belegdaten": {
            "belegart": "rechnung", "issuer": "Erika Muster", "belegdatum": "2026-11-02", "leistungsdatum": "2026-11-02",
            "rechnungsnummer": "AR-1", "rechnung_erhalten_am": "2026-11-02",
            "rows": [{ "category": "erloes_kleinunternehmer", "netto": "22000.00" }] } }),
    )
    .await;
    let d2: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% AR-2\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let beleg2 = i
        .ok(
            &t,
            &m,
            "beleg.deliver",
            json!({ "pages": [d2["hash"]], "betrieb_id": b["id"] }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": beleg2["beleg_id"], "betrieb_id": b["id"], "paid": "bank", "belegdaten": {
            "belegart": "rechnung", "issuer": "Erika Muster", "belegdatum": "2026-12-05", "leistungsdatum": "2026-12-05",
            "rechnungsnummer": "AR-2", "rechnung_erhalten_am": "2026-12-05",
            "rows": [{ "category": "erloes_kleinunternehmer", "netto": "1000.00" }] } }),
    )
    .await;
    let o = i.q(&t, &m, "tax_payment.outlook", json!({ "year": 2026 })).await;
    assert!(o["hochrechnung"].is_null(), "no Körperschaftsteuer for a person: {o}");
    let e = &o["income_tax"];
    assert_eq!(e["is_estimate"], true, "{o}");
    assert_eq!(e["until"], "2026-11-30");
    assert_eq!(e["betriebe"][0]["basis"], "projection");
    assert_eq!(e["betriebe"][0]["completed_months"], 11);
    let schritt = |e: &Value, k: &str| -> String {
        let s = e["steps"].as_array().unwrap().iter().find(|s| s["key"] == k).unwrap();
        assert!(
            s["norm"].as_str().is_some_and(|n| n.contains('§')),
            "step {k} names its norm: {s}"
        );
        s["amount"].as_str().unwrap().parse::<f64>().unwrap().to_string()
    };
    assert_eq!(schritt(e, "summe_der_einkuenfte"), "24000");
    assert_eq!(schritt(e, "zu_versteuerndes_einkommen"), "23964");
    assert_eq!(schritt(e, "tarifliche_einkommensteuer"), "2578");
    assert_eq!(schritt(e, "gewerbesteuer"), "0");
    assert!(e["reserve"].is_null(), "{e}");
    assert_eq!(e["reserve_question"]["code"], "estimate_prepayments", "{e}");
    let zahl = |v: &Value| v.as_str().unwrap().parse::<f64>().unwrap();
    let notes: Vec<&str> = e["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["code"].as_str().unwrap())
        .collect();
    assert!(
        notes.contains(&"estimate_vorsorge_missing") && notes.contains(&"estimate_church_missing"),
        "{notes:?}"
    );
    // Stored statements: the forecast wins, other income counts, capital income with
    // Kapitalertragsteuer neither counts nor is credited (it was creditable through tax_withheld).
    for (kind, value, betrieb) in [
        ("forecast", json!({ "profit": "50000" }), Some(b["id"].clone())),
        ("other_income", json!({ "amount": "10000" }), None),
        (
            "capital_income",
            json!({ "income": "3000", "kapitalertragsteuer": "750" }),
            None,
        ),
        ("prepayments", json!({ "fixed": false }), None),
    ] {
        let mut p = json!({ "year": 2026, "kind": kind, "value": value });
        if let Some(b) = betrieb {
            p["betrieb_id"] = b;
        }
        i.ok(&t, &m, "tax_payment.set_estimate_input", p).await;
    }
    for _ in 0..2 {
        let o = i
            .q(
                &t,
                &m,
                "tax_payment.outlook",
                json!({ "year": 2026, "schwelle": "500" }),
            )
            .await;
        let e = &o["income_tax"];
        assert_eq!(e["betriebe"][0]["basis"], "forecast", "{e}");
        assert_eq!(schritt(e, "summe_der_einkuenfte"), "60000");
        assert_eq!(schritt(e, "tarifliche_einkommensteuer"), "14219");
        assert_eq!(schritt(e, "steuerabzug"), "0");
        assert_eq!(e["inputs"].as_array().unwrap().len(), 4, "{e}");
        // No Vorauszahlungen fixed: the whole tax is the final payment, spread over December alone.
        assert_eq!(e["reserve"]["months"], 1, "{e}");
        assert_eq!(zahl(&e["reserve"]["monthly"]), 14219.0);
        assert!(e["notice"].as_str().is_some_and(|n| n.contains("Anpassung")), "{e}");
        assert!(
            e["notes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["code"] == "estimate_capital_income")
        );
    }
    // A statement taken back no longer counts; a value of the wrong shape is refused.
    i.ok(
        &t,
        &m,
        "tax_payment.set_estimate_input",
        json!({ "year": 2026, "kind": "other_income", "value": null }),
    )
    .await;
    let o = i.q(&t, &m, "tax_payment.outlook", json!({ "year": 2026 })).await;
    assert_eq!(schritt(&o["income_tax"], "summe_der_einkuenfte"), "50000");
    let (st, _) = i
        .cmd(
            &t,
            &m,
            "tax_payment.set_estimate_input",
            json!({ "year": 2026, "kind": "forecast", "value": { "profit": "1" } }),
        )
        .await;
    assert_eq!(st, 422, "a forecast needs its Betrieb");
    // Two persons: whether they are assessed jointly is theirs to choose; a Rückfrage, no figure.
    let (_, r2) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            person(json!([{ "first_name": "Erika", "last_name": "Muster" }, { "first_name": "Max", "last_name": "Muster" }])),
        )
        .await;
    let m2 = r2["mandant_id"].as_str().unwrap().to_string();
    i.ok(
        &t,
        &m2,
        "betrieb.create",
        json!({ "name": "Übersetzungen", "person_id": r2["persons"][0], "taetigkeitsart": "freiberuflich" }),
    )
    .await;
    let o = i.q(&t, &m2, "tax_payment.outlook", json!({ "year": 2026 })).await;
    assert!(o["income_tax"].is_null(), "{o}");
    assert_eq!(o["income_tax_question"]["code"], "estimate_married", "{o}");
    // Married, with the spouse's statement: Zusammenveranlagung (#32), 2 x 4.206 on half of 59.928
    // (§ 32a Abs. 5 EStG, 72 Euro Pauschbetrag).
    i.ok(
        &t,
        &m2,
        "private.set_master_record",
        json!({ "kind": "ehe", "werte": { "verheiratet_am": "2010-06-01" } }),
    )
    .await;
    i.ok(
        &t,
        &m2,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "kleinunternehmer": true, "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    for (kind, value) in [
        (
            "spouse",
            json!({ "income": { "in_tariff": "60000" }, "church_member": false }),
        ),
        ("church", json!({ "member": false })),
    ] {
        i.ok(
            &t,
            &m2,
            "tax_payment.set_estimate_input",
            json!({ "year": 2026, "kind": kind, "value": value }),
        )
        .await;
    }
    let o = i.q(&t, &m2, "tax_payment.outlook", json!({ "year": 2026 })).await;
    let e = &o["income_tax"];
    assert!(e.is_object(), "{o}");
    assert_eq!(schritt(e, "zu_versteuerndes_einkommen"), "59928");
    assert_eq!(schritt(e, "tarifliche_einkommensteuer"), "8412");
    assert!(
        e["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["code"] == "estimate_joint"),
        "{e}"
    );
    // One spouse a church member: no Kirchensteuer estimated; the amount of the last Bescheid
    // answers the Rückfrage and stands beside the estimate, outside the total.
    i.ok(
        &t,
        &m2,
        "tax_payment.set_estimate_input",
        json!({ "year": 2026, "kind": "spouse", "value": { "income": { "in_tariff": "60000" }, "church_member": true, "church_tax_last_bescheid": "300" } }),
    )
    .await;
    let o = i.q(&t, &m2, "tax_payment.outlook", json!({ "year": 2026 })).await;
    let e = &o["income_tax"];
    assert_eq!(zahl(&e["church_tax_last_bescheid"]), 300.0, "{e}");
    assert_eq!(zahl(&e["total"]), 8412.0, "{e}");
    assert!(
        e["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["code"] == "estimate_church_last_bescheid"),
        "{e}"
    );
    i.ende().await;
}

/// #214 (kb lohn/sozialversicherung-selbststaendiger.md; lohn-selbst-002, -004): a self-employed
/// natürliche Person is asked for her group of § 2 SGB VI; a teacher without employees gets the
/// Meldung with its reminder, in the calendar and in frist.list; with no group no duty.
#[tokio::test]
async fn slow_sozialversicherung_selbststaendige() {
    let i = start("2026-05-10T09:00:00Z").await;
    let t = i.account("lehrerin@example.com").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "haushalt": false,
                    "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let sv = |k: &Value| -> Vec<Value> {
        k["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| {
                [
                    "rentenversicherung",
                    "rentenversicherung_befreiung",
                    "statusfeststellung",
                    "kuenstlersozialkasse",
                ]
                .contains(&e["id"].as_str().unwrap())
            })
            .cloned()
            .collect()
    };
    let k = i.q(&t, &m, "obligation.calendar", json!({ "year": 2026 })).await;
    assert!(sv(&k).is_empty(), "no Betrieb, no question: {k}");
    let person = r["persons"][0].clone();
    i.ok(
        &t,
        &m,
        "betrieb.create",
        json!({ "name": "Sprachkurse", "person_id": person, "taetigkeitsart": "freiberuflich" }),
    )
    .await;
    let k = i.q(&t, &m, "obligation.calendar", json!({ "year": 2026 })).await;
    let e = sv(&k);
    assert!(
        e.len() == 1 && e[0]["question"].is_string() && e[0]["date"].is_null(),
        "asked: {k}"
    );
    let k = i
        .ok(&t, &m, "obligation.set_inputs", json!({ "pension_groups": ["teaching"], "employs_insured_staff": false, "self_employed_since": "2026-04-01" }))
        .await;
    let e = sv(&k);
    assert!(
        e.len() == 1
            && e[0]["id"] == "rentenversicherung"
            && e[0]["trifft_zu"] == true
            && e[0]["date"] == "2026-06-30"
            && e[0]["question"].is_null()
            && e[0]["notice"]
                .as_str()
                .unwrap()
                .contains("möglicherweise rentenversicherungspflichtig"),
        "{k}"
    );
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2026 })).await;
    assert!(
        f["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["meldungsart"] == "rentenversicherung" && x["due_on"] == "2026-06-30"),
        "{f}"
    );
    let k = i
        .ok(&t, &m, "obligation.set_inputs", json!({ "pension_groups": [] }))
        .await;
    let e = sv(&k);
    assert!(
        e.len() == 1
            && e[0]["trifft_zu"] == false
            && e[0]["zurueckgelegt"]
                .as_str()
                .unwrap()
                .contains("keine Rentenversicherungspflicht"),
        "{k}"
    );
    assert_eq!(k["angaben"]["self_employed_since"], "2026-04-01", "{k}");
    i.ende().await;
}

/// #229 (kb fristen/jahreserklaerungen-nach-rechtsform.md, table): the recipients and SEPA mandates
/// offered follow the Steuerarten of the Mandantenart; a tax the Mandant does not pay is refused.
#[tokio::test]
async fn mandate_je_mandantenart() {
    let i = start("2026-06-15T09:00:00Z").await;
    let t = i.account("mandate@example.com").await;
    for (art, betrieb, taxes) in [
        (
            "juristische_person",
            None,
            vec!["umsatzsteuer", "koerperschaftsteuer", "gewerbesteuer"],
        ),
        ("personengesellschaft", None, vec!["umsatzsteuer", "gewerbesteuer"]),
        (
            "natuerliche_person",
            Some("freiberuflich"),
            vec!["umsatzsteuer", "einkommensteuer"],
        ),
        (
            "natuerliche_person",
            Some("gewerbebetrieb"),
            vec!["umsatzsteuer", "einkommensteuer", "gewerbesteuer"],
        ),
    ] {
        let mut p = json!({ "display_name": "Muster", "mandantenart": art });
        match art {
            "natuerliche_person" => {
                p["haushalt"] = false.into();
                p["persons"] = json!([{ "first_name": "Max", "last_name": "Muster" }]);
            }
            "personengesellschaft" => p["rechtsform"] = "gbr".into(),
            _ => p["rechtsform"] = "gmbh".into(),
        }
        let (_, r) = i.post("/v1/commands/mandant.create", Some(&t), None, p).await;
        let m = r["mandant_id"].as_str().unwrap().to_string();
        if let Some(a) = betrieb {
            i.ok(
                &t,
                &m,
                "betrieb.create",
                json!({ "name": "Praxis", "person_id": r["persons"][0], "taetigkeitsart": a }),
            )
            .await;
        }
        let plan = i.q(&t, &m, "tax_payment.plan", json!({ "year": 2026 })).await;
        assert_eq!(plan["taxes"], json!(taxes), "{art} {betrieb:?}");
        // No Körperschaftsteuer projection for a Mandant that owes none (od228 UI check).
        let o = i.q(&t, &m, "tax_payment.outlook", json!({ "year": 2026 })).await;
        assert_eq!(
            o["hochrechnung"].is_object(),
            taxes.contains(&"koerperschaftsteuer"),
            "{art}: {o}"
        );
        let fremd = if art == "juristische_person" {
            "einkommensteuer"
        } else {
            "koerperschaftsteuer"
        };
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "tax_payment.set_recipient",
                json!({ "steuerart": fremd, "stelle": "finanzamt", "sepa_mandat": true, "valid_from": "2026-06-15" }),
            )
            .await;
        assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{art}: {e}");
    }
    i.ende().await;
}

/// D-414: a decision on the facts the person would take (reconciling a tax payment of a Voranmeldung
/// filed elsewhere, the question that follows it) runs for an API-Schlüssel only with the class
/// decision, which the Inhaber grants and a team member cannot; it states its basis and is recorded
/// with the key and the person who granted it. The key column of the row decision set to "fragt nach"
/// keeps it with the person; a Regel never gets the row.
#[tokio::test]
async fn a_key_decides_for_the_person_only_with_the_inhabers_grant() {
    let i = start("2026-06-12T09:00:00Z").await;
    let (t, m) = i.gmbh("delegiert@example.com", "monat").await;
    let (maerz, april, mut db) = refunds_filed_elsewhere(&i, &t, &m).await;
    let reconcile =
        |z: &Value| json!({ "year": 2026, "schluessel": z["schluessel"], "bank_transaction_id": z["candidate"] });
    let plain = i.schluessel(&t, &m, json!(["ledger_write"])).await;
    let (s, r) = i
        .decide(&plain, &m, "tax_payment.reconcile", reconcile(&maerz), "Kontoauszug")
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let member = i.mitglied(&t, &m, "team@example.com").await;
    let (s, r) = i
        .cmd(
            &member,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["decision"] }),
        )
        .await;
    assert_eq!(
        (s, r["code"].as_str()),
        (403, Some("not_allowed")),
        "only the Inhaber grants it: {r}"
    );
    let key = i.schluessel(&t, &m, json!(["ledger_write", "decision"])).await;
    let (s, r) = i.cmd(&key, &m, "tax_payment.reconcile", reconcile(&maerz)).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "a basis: {r}");
    let (s, r) = i
        .decide(
            &key,
            &m,
            "tax_payment.reconcile",
            reconcile(&maerz),
            "Kontoauszug, Zeile 1",
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let (ev, inhaber): (Value, Uuid) = sqlx::query_as(
        "select e.payload, (select inhaber_account_id from mandant where mandant_id = e.mandant_id)
           from event e where e.type = 'decision.delegated'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(
        (&ev["command"], &ev["key_id"], &ev["granted_by"], &ev["basis"]),
        (
            &json!("tax_payment.reconcile"),
            &json!(key.split('.').nth(2).unwrap()),
            &json!(inhaber),
            &json!("Kontoauszug, Zeile 1")
        ),
        "{ev}"
    );
    let (s, r) = i
        .decide(
            &key,
            &m,
            "tax_payment.reconcile",
            reconcile(&april),
            "Kontoauszug, Zeile 2",
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let q: Uuid = sqlx::query_scalar("select id from rueckfrage where art = 'reading_question' and zustand = 'offen'")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let answer = json!({ "question_id": q, "answer": "opening_claim_missing" });
    // A Regel never decides for the person; the key column says "fragt nach": the person's again.
    let cell = |column: &str, e: &str| json!({ "approval_class": "decision", "column": column, "entscheidung": e });
    let (s, _) = i
        .cmd(&t, &m, "approval_policy.set_cell", cell("regel", "darf_allein"))
        .await;
    assert_eq!(s, 422);
    i.ok(&t, &m, "approval_policy.set_cell", cell("api_schluessel", "fragt_nach"))
        .await;
    let (s, r) = i
        .decide(&key, &m, "question.answer", answer.clone(), "Die Inhaberin sagt es")
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    i.ok(
        &t,
        &m,
        "approval_policy.set_cell",
        cell("api_schluessel", "darf_allein"),
    )
    .await;
    // Its case has no Beleg: the amount is its bank line's (50.00), shown before the answer; above
    // the limit the refusal names it, below the default limit of 1,000.00 the key decides.
    let g = i.q(&key, &m, "question.groups", json!({})).await;
    let open = g["open"].as_array().unwrap();
    let o = open.iter().find(|o| o["question_id"] == json!(q)).expect("listed");
    assert_eq!(o["amount"], "50.00", "{o}");
    let limit = |l: Value| json!({ "amount_limit": l, "correction_keeps_release": true });
    i.ok(&t, &m, "delegation.set_major_decisions", limit(json!("10.00")))
        .await;
    let (s, r) = i
        .decide(&key, &m, "question.answer", answer.clone(), "Die Inhaberin sagt es")
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    assert!(r.to_string().contains("50,00"), "names the amount: {r}");
    i.ok(&t, &m, "delegation.set_major_decisions", limit(json!("1000.00")))
        .await;
    let (s, r) = i
        .decide(&key, &m, "question.answer", answer, "Die Inhaberin sagt es")
        .await;
    assert_eq!(s, 200, "{r}");
    let ev: Value = sqlx::query_scalar(
        "select payload from event where type = 'decision.delegated' and payload->>'command' = 'question.answer'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(
        ev["target"]["question_id"],
        json!([q]),
        "the audit names its target: {ev}"
    );
    // A repair of the Inhaber is a decision of the person too: her key runs it, a team member not.
    // Closing the questions of booked cases moves no money: under a limit again, it does not count.
    i.ok(
        &t,
        &m,
        "delegation.set_major_decisions",
        json!({ "amount_limit": "0.00", "correction_keeps_release": true }),
    )
    .await;
    let count = i.q(&key, &m, "question.count_booked_open", json!({})).await;
    let settle = json!({ "digest": count["digest"] });
    let member = i.mitglied(&t, &m, "team-reparatur@example.com").await;
    let (s, r) = i.cmd(&member, &m, "question.settle_booked", settle.clone()).await;
    assert_eq!(s, 403, "{r}");
    let (s, r) = i
        .decide(
            &key,
            &m,
            "question.settle_booked",
            settle,
            "Die Inhaberin hat die Zählung gesehen",
        )
        .await;
    assert_eq!(s, 200, "{r}");
    i.ende().await;
}

/// D-414 (8): above the Mandant's amount limit a decision stays the person's, and the refusal names
/// the item, its amount and the limit; question.groups lists every open question with who decides it
/// and the Command that answers it.
#[tokio::test]
async fn a_major_decision_stays_with_the_person_and_open_decisions_say_who_decides() {
    let i = start("2026-06-12T09:00:00Z").await;
    let (t, m) = i.gmbh("gross@example.com", "monat").await;
    let (maerz, april, _db) = refunds_filed_elsewhere(&i, &t, &m).await;
    let reconcile =
        |z: &Value| json!({ "year": 2026, "schluessel": z["schluessel"], "bank_transaction_id": z["candidate"] });
    let key = i
        .schluessel(&t, &m, json!(["ledger_write", "decision", "administration"]))
        .await;
    let limit = json!({ "amount_limit": "60.00", "correction_keeps_release": true });
    let (s, _) = i.cmd(&key, &m, "delegation.set_major_decisions", limit.clone()).await;
    assert_ne!(s, 200, "the Inhaber's own setting");
    i.ok(&t, &m, "delegation.set_major_decisions", limit).await;
    let (s, r) = i
        .decide(&key, &m, "tax_payment.reconcile", reconcile(&maerz), "Kontoauszug")
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let detail = r["detail"].as_str().unwrap();
    assert!(detail.contains("100,00 €") && detail.contains("60,00 €"), "{detail}");
    i.ok(&t, &m, "tax_payment.reconcile", reconcile(&maerz)).await;
    let (s, r) = i
        .decide(&key, &m, "tax_payment.reconcile", reconcile(&april), "Kontoauszug")
        .await;
    assert_eq!(s, 200, "below the limit: {r}");
    let g = i.q(&key, &m, "question.groups", json!({})).await;
    let open = g["open"].as_array().unwrap();
    let q = open.iter().find(|o| o["kind"] == "reading_question").expect("listed");
    assert_eq!(
        (&q["decided_by"], &q["command"]),
        (&json!("delegable"), &json!("question.answer")),
        "{q}"
    );
    i.ende().await;
}

/// Review (D-414 (2), (3)): what a key decides for the person is the Inhaber's to set. A team member
/// with Verwalten does not turn the row decision back to "runs" after the Inhaber set it to "asks".
#[tokio::test]
async fn review_a_team_member_does_not_reopen_the_row_decision() {
    let i = start("2026-06-12T09:00:00Z").await;
    let (t, m) = i.gmbh("zeile@example.com", "monat").await;
    let cell = |e: &str| json!({ "approval_class": "decision", "column": "api_schluessel", "entscheidung": e });
    i.ok(&t, &m, "approval_policy.set_cell", cell("fragt_nach")).await;
    let member = i.mitglied(&t, &m, "team-zeile@example.com").await;
    let (s, r) = i
        .cmd(&member, &m, "approval_policy.set_cell", cell("darf_allein"))
        .await;
    assert_ne!(s, 200, "a team member reopened delegated decisions: {r}");
    i.ende().await;
}

/// The open question of a bank line paying or refunding at the tax office names the Commands of the
/// payment plan beside its own answers (kb verwaltung/steuerzahlungen-und-vorauszahlungen.md: a payment
/// to the Finanzamt is matched to its row of the payment plan); a line to anyone else names none.
#[tokio::test]
async fn a_bank_line_to_the_tax_office_names_the_tax_payment_commands() {
    let i = start("2026-06-12T09:00:00Z").await;
    let (t, m) = i.gmbh("finanzamt-frage@example.com", "monat").await;
    let (maerz, _, _db) = refunds_filed_elsewhere(&i, &t, &m).await;
    let bk = i.q(&t, &m, "bank_account.list", json!({})).await["bank_accounts"][0]["bank_account_id"].clone();
    i.ok(&t, &m, "bank_transaction.deliver", json!({ "bank_account_id": bk, "opening_balance": { "amount": "-150.00", "date": "2026-06-11" }, "closing_balance": { "amount": "-170.00", "date": "2026-06-11" }, "umsaetze": [
        { "posting_date": "2026-06-11", "amount": "-20.00", "name": "Muster Büro KG", "remittance_info": "Papier" }] })).await;
    let g = i.q(&t, &m, "question.groups", json!({})).await;
    let open = g["open"].as_array().unwrap();
    let r = open
        .iter()
        .find(|o| o["kind"] == "bankumsatz_ohne_beleg" && o["line"].as_str().is_some_and(|l| l.contains("03/2026")))
        .unwrap_or_else(|| panic!("{g}"));
    assert_eq!(r["settled_by"]["command"], "tax_payment.reconcile", "{r}");
    assert_eq!(r["settled_by"]["find_with"], "tax_payment.plan", "{r}");
    assert_eq!(
        r["settled_by"]["payload"],
        json!({ "year": 2026, "bank_transaction_id": maerz["candidate"] }),
        "{r}"
    );
    let other = open
        .iter()
        .find(|o| o["line"].as_str().is_some_and(|l| l.contains("Muster Büro")))
        .unwrap_or_else(|| panic!("{g}"));
    assert!(other["settled_by"].is_null(), "{other}");
    i.ende().await;
}
