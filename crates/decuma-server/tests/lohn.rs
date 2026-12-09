//! Lohn 1 (#133): one test per acceptance criterion of the backend, against a local instance with
//! the clock set. The Muster GmbH of the kb (lohn/beispiel-muster-gmbh-lohn-2026.md), synthetic.
//! Needs DECUMA_DEV_POSTGRES_URL.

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
    http: reqwest::Client,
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
        http: reqwest::Client::new(),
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
        let (mut s, mut r) = self.cmd(t, m, name, p.clone()).await;
        // A Command with the step-up (ADR 0036): the person confirms the second factor, as in the app.
        if r["code"] == "second_factor_required" {
            // The seeded Accounts have the seed password.
            if decuma_server::step_up(&self.app, t, PASSWORT).await.is_err() {
                let seed = "muster-passwort-2026"; // leakguard: allow (synthetic seed password)
                decuma_server::step_up(&self.app, t, seed).await.unwrap();
            }
            (s, r) = self.cmd(t, m, name, p).await;
        }
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/queries/{name}"), Some(t), Some(m), p).await
    }
    async fn mandant(&self) -> (String, String) {
        let t = self.konto("lohn@example.org").await;
        // The Freigabe needs the second factor (ADR 0036).
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        let (s, r) = self
            .post(
                "/v1/commands/mandant.create",
                Some(&t),
                None,
                json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        (t, r["mandant_id"].as_str().unwrap().to_string())
    }
    /// A registered, confirmed and signed-in Account: its session token.
    async fn konto(&self, email: &str) -> String {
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
        r["token"].as_str().unwrap().to_string()
    }
    /// A team member invited with Verwalten and, if `lohn`, "Sieht Lohn", signed in: (token, access_id).
    async fn mitglied(&self, t: &str, m: &str, email: &str, lohn: bool) -> (String, String) {
        let e = self
            .ok(
                t,
                m,
                "access.invite",
                json!({ "email": email, "permissions": { "verwalten": true, "lohn": lohn } }),
            )
            .await;
        let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
        let reg = json!({ "token": token, "password": PASSWORT });
        let (s, reg) = self.post("/v1/commands/invitation.register", None, None, reg).await;
        assert_eq!(s, 200, "{reg}");
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        let (s, b) = self
            .post(
                "/v1/commands/account.confirm_email",
                None,
                None,
                json!({ "token": link.split("token=").nth(1).unwrap() }),
            )
            .await;
        assert_eq!(s, 200, "the Zugriff comes with the confirmed address: {b}");
        let (_, r) = self
            .post(
                "/v1/commands/session.sign_in",
                None,
                None,
                json!({ "email": email, "password": PASSWORT }),
            )
            .await;
        (
            r["token"].as_str().unwrap().to_string(),
            reg["access_id"].as_str().unwrap().to_string(),
        )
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
        .filter_map(|w| w["code"].as_str().map(String::from))
        .collect()
}

fn merkmale(konfession: Option<&str>, pkpv: &str) -> Value {
    json!({ "steuerklasse": 1, "kinderfreibetraege": "0", "konfession": konfession, "private_basisbeitraege_monat": pkpv })
}

/// Set up the Muster GmbH of the kb: Krankenkasse, settings, Martin Muster (Geschäftsführer without
/// SV duty, privately insured, 600 euro Basisbeiträge) and Anna Beispiel (all branches, kinderlos).
async fn muster(i: &I, t: &str, m: &str) -> (String, String) {
    let kk = i
        .ok(
            t,
            m,
            "krankenkasse.create",
            json!({ "valid_from": "2026-01-01", "name": "Muster-Krankenkasse", "betriebsnummer": "00000001",
                    "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50" }),
        )
        .await;
    i.ok(
        t,
        m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-01-01", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat" } }),
    )
    .await;
    let gf = i
        .ok(
            t,
            m,
            "employee.create",
            json!({ "name": "Martin Muster", "valid_from": "2026-01-01", "stand": {
                "kind": "geschaeftsfuehrer", "start": "2020-01-01", "arbeitslohn": "6000.00",
                "lohnsteuer": merkmale(None, "600.00"), "elstam_abgerufen_am": "2026-01-05",
                "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false },
                "status_origin": "eigene_angabe" } }),
        )
        .await;
    assert!(codes(&gf).contains(&"status_own_input".to_string()), "{gf}");
    let anna = i
        .ok(
            t,
            m,
            "employee.create",
            json!({ "name": "Anna Beispiel", "valid_from": "2026-01-01", "stand": {
                "kind": "angestellte", "start": "2026-01-01", "arbeitslohn": "5000.00",
                "lohnsteuer": merkmale(Some("ev"), "0"), "elstam_abgerufen_am": "2026-01-05",
                "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true,
                        "zusatzbeitragssatz": "0", "kinderlos_ueber_23": true },
                "krankenkasse_id": kk["krankenkasse_id"] } }),
        )
        .await;
    // Security review of api-fix: the payee account is administration, its own Command; the state
    // of employee.create and employee.update refuses it.
    let (s, r) = i
        .cmd(
            t,
            m,
            "employee.update",
            json!({ "employee_id": anna["employee_id"], "valid_from": "2026-01-01", "stand": {
                "kind": "angestellte", "start": "2026-01-01", "arbeitslohn": "5000.00",
                "lohnsteuer": merkmale(Some("ev"), "0"), "elstam_abgerufen_am": "2026-01-05",
                "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true,
                        "zusatzbeitragssatz": "0", "kinderlos_ueber_23": true },
                "krankenkasse_id": kk["krankenkasse_id"], "iban": "DE93100000000000000003" } }), // leakguard: allow
        )
        .await;
    assert_eq!(
        (s, r["next_command"].as_str()),
        (422, Some("employee.set_bank_details")),
        "{r}"
    );
    let ibans = ["DE23100000000000000002", "DE93100000000000000003"]; // leakguard: allow (synthetic)
    for (e, iban) in [(&gf, ibans[0]), (&anna, ibans[1])] {
        i.ok(
            t,
            m,
            "employee.set_bank_details",
            json!({ "employee_id": e["employee_id"], "iban": iban }),
        )
        .await;
    }
    (
        gf["employee_id"].as_str().unwrap().into(),
        anna["employee_id"].as_str().unwrap().into(),
    )
}

fn abrechnung(r: &Value, nr: u64) -> &Value {
    r["result"]["abrechnungen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["nr"] == nr)
        .unwrap()
}

/// January 2026 of the Muster GmbH equals the kb to the cent (taxes, contributions, net pay, total
/// cost), its Buchungen post the Buchungssätze, the Lohnsteuer-Anmeldung opens to the Abrechnungen
/// and agrees with the Journal; one run per month; the correction reverses by Storno and the new
/// run is ordinary; a state change into a settled month is refused; 2027 is refused.
#[tokio::test]
async fn slow_muster_januar_end_to_end() {
    let i = start("2026-01-15T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (_gf, anna) = muster(&i, &t, &m).await;

    let (s, v) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2026-01" })).await;
    assert_eq!(s, 200, "{v}");
    // The month's totals are the sums over its Abrechnungen.
    let netto: decuma_core::Betrag = v["result"]["abrechnungen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["nettolohn"].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap())
        .sum();
    assert_eq!(
        v["totals"]["net_pay"]
            .as_str()
            .unwrap()
            .parse::<decuma_core::Betrag>()
            .unwrap(),
        netto,
        "{v}"
    );
    let a1 = abrechnung(&v, 1);
    let a2 = abrechnung(&v, 2);
    assert_eq!(
        (a1["lohnsteuer"].as_str(), a1["nettolohn"].as_str()),
        (Some("1301.50"), Some("4698.50"))
    );
    assert_eq!(
        (
            a2["lohnsteuer"].as_str(),
            a2["kirchensteuer"].as_str(),
            a2["arbeitnehmeranteil"].as_str(),
            a2["nettolohn"].as_str(),
            a2["gesamtkosten"].as_str()
        ),
        (
            Some("782.41"),
            Some("70.41"),
            Some("1087.50"),
            Some("3059.68"),
            Some("6190.00")
        )
    );

    // Two callers settle the same month at once: one run.
    let p = json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" });
    let (x, y) = tokio::join!(
        i.cmd(&t, &m, "payroll_run.finalize", p.clone()),
        i.cmd(&t, &m, "payroll_run.finalize", p.clone())
    );
    let mut stati = [x.0, y.0];
    stati.sort();
    assert_eq!(stati, [200, 409], "{x:?} {y:?}");
    let (erster, zweiter) = if x.0 == 409 { (y.1, x.1) } else { (x.1, y.1) };
    // The Kirchensteuer method is stated on the Abrechnung, not warned on every run.
    assert!(
        !codes(&erster).contains(&"kirchensteuer_without_cap".to_string()),
        "{erster}"
    );
    assert_eq!(zweiter["next_step"], "Lauf korrigieren", "{zweiter}");

    // The master data and the Lohnkonto as read: the screens and agents see what was stored.
    let l = i.q(&t, &m, "employee.list", json!({})).await.1;
    assert_eq!(
        (
            &l["employee"][1]["name"],
            &l["employee"][1]["staende"][0]["stand"]["arbeitslohn"]
        ),
        (&json!("Anna Beispiel"), &json!("5000.00")),
        "{l}"
    );
    let k = i
        .q(&t, &m, "lohnkonto.get", json!({ "employee_id": anna, "year": 2026 }))
        .await
        .1;
    assert_eq!(
        (
            &k["rows"][0]["month"],
            &k["rows"][0]["lohnsteuer"],
            &k["total"]["nettolohn"]
        ),
        (&json!("2026-01"), &json!("782.41"), &json!("3059.68")),
        "{k}"
    );

    // The Buchungen: 3730 Haben 2154.32, 3740 Haben 1087.50 + 1190.00, 3720 Haben 7758.18.
    for (konto, haben) in [
        ("3730", "2154.32"),
        ("3740", "2277.50"),
        ("3720", "7758.18"),
        ("6110", "0"),
    ] {
        let (s, b) = i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": konto })).await;
        assert_eq!(s, 200, "{b}");
        let summe: decuma_core::Betrag = b["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|z| z["haben"].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap())
            .sum();
        assert_eq!(summe, haben.parse().unwrap(), "{konto}: {b}");
    }

    let (s, la) = i
        .q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "month": "2026-01" }))
        .await;
    assert_eq!(s, 200, "{la}");
    let kz = |k: &str| {
        la["kennzahlen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["kz"] == k)
            .unwrap()
            .clone()
    };
    assert_eq!(kz("86")["wert"], "2");
    assert_eq!(kz("42")["wert"], "2083.91");
    assert_eq!(
        kz("42")["abrechnungen"],
        json!([{ "month": "2026-01", "personalnummer": 1, "amount": "1301.50" },
               { "month": "2026-01", "personalnummer": 2, "amount": "782.41" }])
    );
    assert_eq!(
        kz("61")["abrechnungen"],
        json!([{ "month": "2026-01", "personalnummer": 2, "amount": "70.41" }])
    );
    assert_eq!(kz("83")["wert"], "2154.32");
    assert_eq!(la["journal_stimmt"], true);
    assert_eq!(la["frist"], "2026-02-10");

    // A change into the settled month is refused; a change from February is fine.
    let stand = |ab: &str| {
        json!({ "employee_id": _gf, "valid_from": ab, "stand": {
        "kind": "geschaeftsfuehrer", "start": "2020-01-01", "arbeitslohn": "6500.00",
        "lohnsteuer": merkmale(None, "600.00"), "elstam_abgerufen_am": "2026-01-05",
        "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false },
        "status_origin": "eigene_angabe" } })
    };
    let (s, r) = i.cmd(&t, &m, "employee.update", stand("2026-01-01")).await;
    assert_eq!((s, r["next_step"].as_str()), (409, Some("Lauf korrigieren")), "{r}");
    i.ok(&t, &m, "employee.update", stand("2026-02-01")).await;
    let _ = anna;

    // Correction: Storno of both Buchungen, the run marked as replaced, a new ordinary run.
    let k = i.ok(&t, &m, "payroll_run.correct", json!({ "month": "2026-01" })).await;
    assert_eq!(k["storno"].as_array().unwrap().len(), 2);
    i.ok(&t, &m, "payroll_run.finalize", p).await;
    let (_, laeufe) = i.q(&t, &m, "payroll_run.get", json!({ "month": "2026-01" })).await;
    let ersetzt: Vec<bool> = laeufe
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["replaced"].as_bool().unwrap())
        .collect();
    assert_eq!(ersetzt, [true, false]);
    let (_, b) = i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": "3730" })).await;
    assert_eq!(b["rows"].as_array().unwrap().len(), 3, "original, Storno, new run: {b}");

    // 2027: the Lohnsteuer follows the PAP 2026 under the BMF transition and is marked (kb
    // lohn/werte-2027.md, "Nachprüfung am 09.12.2026"); a value not final yet refuses only the part
    // it changes, naming the value; the month is not posted while one is open.
    let (s, r) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2027-01" })).await;
    assert_eq!(
        (s, r["next_command"].as_str()),
        (422, Some("payroll.confirm_kirchensteuer_rate")),
        "{r}"
    );
    i.ok(
        &t,
        &m,
        "payroll.confirm_kirchensteuer_rate",
        json!({ "year": 2027, "satz": "9" }),
    )
    .await;
    let (s, r) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2027-01" })).await;
    assert_eq!(s, 200, "{r}");
    let offen = r["result"]["open_parts"].as_array().unwrap();
    assert!(
        !offen.is_empty() && offen.iter().all(|o| o["part"] != "Lohnsteuer"),
        "{r}"
    );
    assert!(
        r["result"]["abrechnungen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["minijob"].is_null())
            .all(|a| a["notes"][0]["code"] == "lohnsteuer_transition"),
        "{r}"
    );
    assert!(r["result"]["buchungen"].as_array().unwrap().is_empty(), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": "2027-01", "lohnzahlung": "2027-01-29" }),
        )
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Regelwerk aktualisieren")),
        "{r}"
    );

    // The query for an agent: the same Lohnsteuer as the run.
    let (s, r) = i
        .q(
            &t,
            &m,
            "lohnsteuer.calculate",
            json!({ "month": "2026-01", "arbeitslohn": "5000.00", "land": "NW",
                    "lohnsteuer": merkmale(Some("ev"), "0"),
                    "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true,
                            "zusatzbeitragssatz": "2.90", "kinderlos_ueber_23": true } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(
        (r["lohnsteuer"].as_str(), r["kirchensteuer"].as_str()),
        (Some("782.41"), Some("70.41"))
    );
    i.ende().await;
}

/// Refusals in front of the PAP and for cases not offered: Faktor outside class IV, a partial
/// month, a Geschäftsführer without the origin of his status, a Lohnzahlung outside the month.
#[tokio::test]
async fn ablehnungen() {
    let i = start("2026-03-15T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    muster(&i, &t, &m).await;
    let (s, r) = i
        .q(
            &t,
            &m,
            "lohnsteuer.calculate",
            json!({ "month": "2026-03", "arbeitslohn": "3000.00",
                    "lohnsteuer": { "steuerklasse": 3, "faktor": "0.900" },
                    "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "employee.create",
            json!({ "name": "Neu", "valid_from": "2026-03-01", "stand": {
                "kind": "geschaeftsfuehrer", "start": "2026-03-01", "arbeitslohn": "4000.00",
                "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-03-01",
                "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false } } }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    i.ok(
        &t,
        &m,
        "employee.create",
        json!({ "name": "Teilmonat", "valid_from": "2026-03-16", "stand": {
            "kind": "geschaeftsfuehrer", "start": "2026-03-16", "arbeitslohn": "4000.00",
            "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-03-16",
            "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false },
            "status_origin": "bescheid", "statusfeststellung": { "date": "2026-02-01", "beschaeftigter": false } } }),
    )
    .await;
    let (s, r) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2026-03" })).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(r["detail"].as_str().unwrap_or_default().contains("Teilmonat"), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": "2026-02", "lohnzahlung": "2026-03-02" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    i.ende().await;
}

async fn summe(i: &I, t: &str, m: &str, konto: &str, seite: &str) -> decuma_core::Betrag {
    let (s, b) = i.q(t, m, "konto.ledger_sheet", json!({ "konto": konto })).await;
    assert_eq!(s, 200, "{b}");
    b["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z[seite].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap())
        .sum()
}

/// A Minijob month (kb lohn/minijob-und-midijob.md, 500 euro, Pauschsteuer by the employer):
/// posted to the Minijob Konten (kb lohn/lohnkonten-skr03-skr04.md), the Pauschsteuer under the
/// personnel cost, absent from the Lohnsteuer-Anmeldung, the person counted in Kennzahl 86.
#[tokio::test]
async fn slow_minijob_lauf() {
    let i = start("2026-11-10T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-01-01", "settings": { "land": "NW", "u1_pflichtig": true } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "employee.create",
        json!({ "name": "Aushilfe", "valid_from": "2026-11-01", "stand": {
            "kind": "minijob", "start": "2026-11-01", "arbeitslohn": "500.00",
            "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-11-01",
            "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": false } } }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": "2026-11", "lohnzahlung": "2026-11-30" }),
        )
        .await;
    let bn = &r["result"]["beitragsnachweise"]["Minijob-Zentrale"];
    assert_eq!(bn.as_array().unwrap().last().unwrap()[1], "173.85", "{bn}");
    for (konto, seite, betrag) in [
        ("6035", "soll", "500.00"),
        ("6036", "soll", "10.00"),
        ("6171", "soll", "145.85"),
        ("3740", "haben", "173.85"),
        ("3720", "haben", "482.00"),
    ] {
        assert_eq!(
            summe(&i, &t, &m, konto, seite).await,
            betrag.parse().unwrap(),
            "{konto}"
        );
    }
    // The Anmeldungszeitraum is not set: the Anmeldung is refused; the proposal waits for its limits.
    let (s, r) = i
        .q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "month": "2026-11" }))
        .await;
    assert_eq!(s, 422, "{r}");
    let (s, r) = i
        .q(
            &t,
            &m,
            "lohnsteuer_anmeldung.period_proposal",
            json!({ "year": 2026, "grundlage": { "vorjahr": { "lohnsteuer": "18000.00", "months": 12 } } }),
        )
        .await;
    assert_eq!((s, r["proposal"].as_str()), (200, Some("monat")), "{r}");
    let (s, r) = i
        .q(
            &t,
            &m,
            "lohnsteuer_anmeldung.period_proposal",
            json!({ "year": 2026, "grundlage": { "neu": { "lohnsteuer_erster_voller_monat": null } } }),
        )
        .await;
    assert_eq!(s, 422, "a Rückfrage: {r}");
    assert!(
        !r["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("lohnsteuer_anmeldung."),
        "no internal key: {r}"
    );
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-11-01", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat" } }),
    )
    .await;
    let (_, la) = i
        .q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "month": "2026-11" }))
        .await;
    let kz = |k: &str| {
        la["kennzahlen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["kz"] == k)
            .unwrap()["wert"]
            .clone()
    };
    assert_eq!(
        (kz("86"), kz("42"), kz("83")),
        (json!("1"), json!("0"), json!("0")),
        "{la}"
    );
    i.ende().await;
}

/// Payee accounts set at the same instant (the clock stands still): the last one holds, not the
/// one with the smaller random id (#233).
#[tokio::test]
async fn bank_details_set_at_one_instant_keep_their_order() {
    let i = start("2026-01-15T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (_gf, anna) = muster(&i, &t, &m).await;
    // Synthetic accounts.
    let ibans = [
        "DE66100000000000000004", // leakguard: allow
        "DE39100000000000000005", // leakguard: allow
        "DE12100000000000000006", // leakguard: allow
        "DE82100000000000000007", // leakguard: allow
        "DE55100000000000000008", // leakguard: allow
    ];
    for iban in ibans {
        i.ok(
            &t,
            &m,
            "employee.set_bank_details",
            json!({ "employee_id": anna, "iban": iban }),
        )
        .await;
    }
    let (_, l) = i.q(&t, &m, "employee.list", json!({})).await;
    let a = l["employee"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["employee_id"] == anna.as_str());
    assert_eq!(a.unwrap()["iban"], ibans[4], "{l}");
    i.ende().await;
}

/// A new state of a person with the master data the documents need (§ 1 EBV, § 4 LStDV).
async fn stammdaten_ergaenzen(i: &I, t: &str, m: &str, id: &str, geburt: &str) {
    let (_, l) = i.q(t, m, "employee.list", json!({})).await;
    let mut s = l["employee"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["employee_id"] == id)
        .unwrap()["staende"][0]["stand"]
        .clone();
    s["postal_address"] = json!("Musterweg 2, 12345 Musterstadt");
    s["date_of_birth"] = json!(geburt);
    s["versicherungsnummer"] = json!("12 010190 M 001"); // leakguard: allow
    s["identifikationsnummer"] = json!("01234567890"); // leakguard: allow
    i.ok(
        t,
        m,
        "employee.update",
        json!({ "employee_id": id, "valid_from": "2026-01-02", "stand": s }),
    )
    .await;
}

async fn herunterladen(i: &I, t: &str, m: &str, hash: &str) -> Vec<u8> {
    let r = i
        .http
        .get(format!("{}/v1/files/{hash}", i.url))
        .bearer_auth(t)
        .header("decuma-mandant", m)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    r.bytes().await.unwrap().to_vec()
}

/// #133 blocks 2 and 5: the keys on the person sheet; every item of § 1 EBV that applies is in the
/// stored Entgeltbescheinigung and filled, every item that does not apply is absent (kb
/// lohn/lohnsteuer-anmeldung-und-bescheinigungen.md, "Entgeltbescheinigung"); the PDF is the same
/// file on every download; the Lohnkonto carries its retention; the database refuses to delete
/// what a run stored; a correction keeps the old documents, marked as replaced.
#[tokio::test]
async fn dokumente_und_schluessel() {
    let i = start("2026-02-10T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (gf, anna) = muster(&i, &t, &m).await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "street": "Musterstraße 1", "postal_code": "12345", "city": "Musterstadt" }),
    )
    .await;
    stammdaten_ergaenzen(&i, &t, &m, &anna, "1990-01-01").await;
    stammdaten_ergaenzen(&i, &t, &m, &gf, "1970-01-01").await;

    // Keys: derived, shown; none for a Geschäftsführer without SV duty.
    let (_, l) = i.q(&t, &m, "employee.list", json!({})).await;
    let keys = |id: &str| {
        l["employee"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["employee_id"] == id)
            .unwrap()["staende"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["keys"]
            .clone()
    };
    assert_eq!(
        keys(&anna),
        json!({ "beitragsgruppe": "1-1-1-1", "person_group": "101", "person_group_proposal": true })
    );
    assert_eq!(keys(&gf), Value::Null);

    let r = i
        .ok(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" }),
        )
        .await;
    assert!(!codes(&r).contains(&"entgeltbescheinigung_incomplete".into()), "{r}");

    // § 1 EBV item by item: (provision, applies to Anna, applies to the Geschäftsführer).
    let liste = [
        ("§ 1 Abs. 1 Nr. 1 EBV", true, true),
        ("§ 1 Abs. 1 Nr. 2 EBV", true, true),
        ("§ 1 Abs. 1 Nr. 3 EBV", true, false),
        ("§ 1 Abs. 1 Nr. 4 EBV", true, true),
        ("§ 1 Abs. 1 Nr. 5 EBV", false, false),
        ("§ 1 Abs. 1 Nr. 6 EBV", true, true),
        ("§ 1 Abs. 1 Nr. 7 EBV", true, true),
        ("§ 1 Abs. 1 Nr. 8 EBV", true, false),
        ("§ 1 Abs. 1 Nr. 9 EBV", true, false),
        ("§ 1 Abs. 1 Nr. 10 EBV", false, false),
        ("§ 1 Abs. 1 Nr. 11 EBV", false, false),
        ("§ 1 Abs. 2 Nr. 1 EBV", true, true),
        ("§ 1 Abs. 2 Nr. 2 EBV", true, true),
        ("§ 1 Abs. 2 Nr. 3 EBV", true, true),
        ("§ 1 Abs. 2 Nr. 4 EBV", true, true),
        ("§ 1 Abs. 2 Nr. 5 EBV", false, false),
        ("§ 1 Abs. 2 Nr. 6 EBV", false, false),
        ("§ 1 Abs. 2 Nr. 7 EBV", true, true),
    ];
    let mut hashes = vec![];
    for (id, anna_) in [(&anna, true), (&gf, false)] {
        let (s, eb) = i
            .q(
                &t,
                &m,
                "entgeltbescheinigung.get",
                json!({ "employee_id": id, "month": "2026-01" }),
            )
            .await;
        assert_eq!(s, 200, "{eb}");
        let items = eb["items"].as_array().unwrap();
        for (nr, a, g) in liste {
            let da: Vec<&Value> = items.iter().filter(|x| x["provision"] == nr).collect();
            assert_eq!(!da.is_empty(), if anna_ { a } else { g }, "{nr} {eb}");
            assert!(da.iter().all(|x| !x["value"].as_str().unwrap().is_empty()), "{nr} {eb}");
        }
        let wert = |label: &str| items.iter().find(|x| x["label"] == label).unwrap()["value"].clone();
        if anna_ {
            // The amounts of the kb example (lohn/beispiel-muster-gmbh-lohn-2026.md).
            assert_eq!(
                (
                    wert("Nettoentgelt"),
                    wert("Auszahlungsbetrag"),
                    wert("Beitragsgruppenschlüssel")
                ),
                (json!("3059.68"), json!("3059.68"), json!("1-1-1-1"))
            );
        }
        let pdf = herunterladen(&i, &t, &m, eb["file"]["hash"].as_str().unwrap()).await;
        assert!(pdf.starts_with(b"%PDF"));
        assert_eq!(
            pdf,
            herunterladen(&i, &t, &m, eb["file"]["hash"].as_str().unwrap()).await
        );
        hashes.push(eb["file"]["hash"].clone());
    }

    let (_, k) = i
        .q(&t, &m, "lohnkonto.get", json!({ "employee_id": anna, "year": 2026 }))
        .await;
    assert_eq!(k["retain_until"], "2032-12-31", "{k}");
    assert_eq!(k["rows"][0]["lohnsteuerabzugsmerkmale"]["steuerklasse"], 1, "{k}");
    assert!(k["file"]["hash"].is_string() && k["postal_address"].is_string(), "{k}");

    // The database refuses deleting what a run stored (insert-only: the deletion lock).
    let pool = decuma_store::connect_with(i.db.app.clone()).await.unwrap();
    assert!(sqlx::query("delete from lohn_dokument").execute(&pool).await.is_err());
    assert!(sqlx::query("delete from lohnlauf").execute(&pool).await.is_err());

    // A correction keeps the documents (replaced); the new run stores new ones.
    i.ok(&t, &m, "payroll_run.correct", json!({ "month": "2026-01" })).await;
    i.ok(
        &t,
        &m,
        "payroll_run.finalize",
        json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" }),
    )
    .await;
    let (_, d) = i.q(&t, &m, "payroll_document.list", json!({ "year": 2026 })).await;
    let docs = d["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 8, "{d}");
    assert_eq!(docs.iter().filter(|x| x["replaced"] == true).count(), 4, "{d}");
    // Same data, same renderer: the same file.
    let (_, eb) = i
        .q(
            &t,
            &m,
            "entgeltbescheinigung.get",
            json!({ "employee_id": anna, "month": "2026-01" }),
        )
        .await;
    assert_eq!(eb["file"]["hash"], hashes[0]);

    // Without an item of § 1 EBV (the Steuer-ID) the Entgeltbescheinigung is not handed out: refused
    // with the next step, and marked in the list.
    i.ok(&t, &m, "payroll_run.correct", json!({ "month": "2026-01" })).await;
    let (_, l) = i.q(&t, &m, "employee.list", json!({})).await;
    let mut st = l["employee"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["employee_id"] == gf)
        .unwrap()["staende"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()["stand"]
        .clone();
    st["identifikationsnummer"] = Value::Null;
    i.ok(
        &t,
        &m,
        "employee.update",
        json!({ "employee_id": gf, "valid_from": "2026-01-03", "stand": st }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" }),
        )
        .await;
    assert!(codes(&r).contains(&"entgeltbescheinigung_incomplete".into()), "{r}");
    let (s, e) = i
        .q(
            &t,
            &m,
            "entgeltbescheinigung.get",
            json!({ "employee_id": gf, "month": "2026-01" }),
        )
        .await;
    assert_eq!(s, 422, "{e}");
    assert!(
        e["detail"].as_str().unwrap().contains("Steuer-Identifikationsnummer"),
        "{e}"
    );
    let (_, d) = i.q(&t, &m, "payroll_document.list", json!({ "year": 2026 })).await;
    assert!(
        d["documents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["employee_id"] == gf && x["incomplete"] == true && x["replaced"] == false),
        "{d}"
    );
    i.ende().await;
}

/// Gesamtsumme of the Beitragsnachweis of Anna Beispiel (kinderlos, Zusatzbeitrag 2,90, U1 2,00, U2
/// 0,50) at a monthly pay, by kb lohn/sozialversicherung-beitraege.md (2026 limits 5.812,50 and
/// 8.450,00; half rate rounded and doubled, § 2 BVV).
fn gesamt(x: f64) -> rust_decimal::Decimal {
    use rust_decimal::prelude::*;
    let d = |v: f64| Decimal::from_f64(v).unwrap();
    let r = |v: Decimal| v.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    let kv = d(x.min(5812.50));
    let rv = d(x.min(8450.0));
    let p = |s: &str| Decimal::from_str(s).unwrap() / Decimal::ONE_HUNDRED;
    let zwei = Decimal::TWO;
    zwei * r(kv * p("7.3"))
        + zwei * r(kv * p("1.45"))
        + zwei * r(rv * p("9.3"))
        + zwei * r(rv * p("1.3"))
        + zwei * r(kv * p("1.8"))
        + r(kv * p("0.6"))
        + r(rv * p("2.00"))
        + r(rv * p("0.50"))
        + r(rv * p("0.15"))
}

/// #133 block 6, Beitragsschätzung: a raise recorded for a day after the Beitragsnachweis of
/// February (22.02.2026) is not expected; a raise from 1 March is expected under § 23 Abs. 1 Satz 2
/// SGB IV but not under Satz 3 (contributions of the previous month). The Restbeitrag carried into
/// the next month equals the value computed here, and the next month owes it.
#[tokio::test]
async fn slow_beitragsschaetzung_restbeitrag() {
    let i = start("2026-04-10T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (_gf, anna) = muster(&i, &t, &m).await;
    let (_, l) = i.q(&t, &m, "employee.list", json!({})).await;
    let stand = l["employee"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["employee_id"] == anna)
        .unwrap()["staende"][0]["stand"]
        .clone();
    let rest = |r: &Value, feld: &str| -> rust_decimal::Decimal {
        r["lines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["einzugsstelle"] == "00000001")
            .unwrap()[feld]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    };
    let lauf = |monat: &'static str, tag: &'static str| {
        let (t, m) = (t.clone(), m.clone());
        let i = &i;
        async move {
            i.ok(
                &t,
                &m,
                "payroll_run.finalize",
                json!({ "month": monat, "lohnzahlung": tag }),
            )
            .await;
        }
    };
    let lohn = |ab: &'static str, x: &'static str| {
        let (t, m, anna, mut s) = (t.clone(), m.clone(), anna.clone(), stand.clone());
        let i = &i;
        async move {
            s["arbeitslohn"] = json!(x);
            i.ok(
                &t,
                &m,
                "employee.update",
                json!({ "employee_id": anna, "valid_from": ab, "stand": s }),
            )
            .await;
        }
    };
    let mut verfahren = "expected_amount";
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-01-02", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat",
                "contribution_estimate": verfahren } }),
    )
    .await;
    lauf("2026-01", "2026-01-30").await;
    lohn("2026-02-23", "6000.00").await;
    lauf("2026-02", "2026-02-27").await;
    lohn("2026-03-01", "7000.00").await;
    // Under Satz 3 from March on: the settings of a month decide.
    let (_, r) = i
        .q(&t, &m, "contribution_estimate.get", json!({ "month": "2026-02" }))
        .await;
    assert_eq!(
        (rest(&r, "estimate"), rest(&r, "actual"), rest(&r, "restbeitrag")),
        (gesamt(5000.0), gesamt(6000.0), (gesamt(6000.0) - gesamt(5000.0))),
        "{r}"
    );
    verfahren = "previous_month";
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-03-01", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat",
                "contribution_estimate": verfahren } }),
    )
    .await;
    // March: Restbeitrag of February is carried in and owed with March's estimate.
    let r = i
        .ok(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": "2026-03", "lohnzahlung": "2026-03-31" }),
        )
        .await;
    assert!(codes(&r).contains(&"restbeitrag_from_previous_month".into()), "{r}");
    let (_, r) = i
        .q(&t, &m, "contribution_estimate.get", json!({ "month": "2026-03" }))
        .await;
    assert_eq!(
        rest(&r, "restbeitrag_previous_month"),
        (gesamt(6000.0) - gesamt(5000.0)),
        "{r}"
    );
    // Satz 3: the estimate of March is February's contributions; the raise from 1 March remains.
    assert_eq!(
        (rest(&r, "estimate"), rest(&r, "restbeitrag")),
        (gesamt(6000.0), (gesamt(7000.0) - gesamt(6000.0))),
        "{r}"
    );
    let (_, z) = i.q(&t, &m, "payroll.payments", json!({ "month": "2026-03" })).await;
    assert_eq!(
        posten(&z, "beitraege-00000001")["amount"]
            .as_str()
            .unwrap()
            .parse::<rust_decimal::Decimal>()
            .unwrap(),
        (gesamt(6000.0) + gesamt(6000.0) - gesamt(5000.0)),
        "{z}"
    );
    let (_, r) = i
        .q(&t, &m, "contribution_estimate.get", json!({ "month": "2026-04" }))
        .await;
    assert_eq!(
        rest(&r, "restbeitrag_previous_month"),
        (gesamt(7000.0) - gesamt(6000.0)),
        "{r}"
    );
    // The Beitragsnachweis of March reports the estimate, the Restbeitrag of February and their sum
    // (§ 9 Abs. 1 Nr. 10 BVV; catalog case lohn-sv-023).
    let sv = i.q(&t, &m, "sv_meldung.list", json!({ "year": 2026 })).await.1;
    let bn = sv["meldungen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["schluessel"] == "bn-2026-03-00000001")
        .unwrap_or_else(|| panic!("{sv}"));
    let wert = |f: &str| {
        bn["felder"]
            .as_array()
            .unwrap()
            .iter()
            .find(|y| y["feld"] == f)
            .unwrap()["wert"]
            .clone()
    };
    let euro = |x: rust_decimal::Decimal| json!(format!("{x:.2}").replace('.', ","));
    let vorher = gesamt(6000.0) - gesamt(5000.0);
    assert_eq!(
        (
            wert("Voraussichtliche Beiträge"),
            wert("Restbeitrag Vormonat"),
            wert("Summe")
        ),
        (euro(gesamt(6000.0)), euro(vorher), euro(gesamt(6000.0) + vorher)),
        "{bn}"
    );
    i.ende().await;
}

fn kz<'a>(la: &'a Value, k: &str) -> &'a Value {
    &la["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["kz"] == k)
        .unwrap()["wert"]
}

/// The Lohnsteuer-Anmeldung as a Meldung (#133, "Meldungen"): January 2026 of the Muster GmbH
/// equals the kb (step 5) with its Frist and Kennzahl 83 in Liquidität; the Freigabe is refused for
/// an API-Schlüssel, survives a correction that changes no value and lapses on one that does; the
/// input sheet follows the form; after the Transferticket the next step names amount and day; a
/// correction of the transmitted month warns and leads to a Berichtigung that carries every
/// Kennzahl and Kennzahl 10; a Meldung filed elsewhere is recorded; a quarter is the sum of its
/// months; when the Arbeitnehmer change within it, Kennzahl 86 is a proposal confirmed once.
#[tokio::test]
async fn anmeldung_als_meldung() {
    let i = start("2026-02-03T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    let (_gf, anna) = muster(&i, &t, &m).await;
    let jan = json!({ "period": "2026-01" });
    let lauf = |monat: &str, tag: &str| json!({ "month": monat, "lohnzahlung": tag });
    i.ok(&t, &m, "payroll_run.finalize", lauf("2026-01", "2026-01-30"))
        .await;

    let (s, la) = i.q(&t, &m, "lohnsteuer_anmeldung.get", jan.clone()).await;
    assert_eq!(s, 200, "{la}");
    assert_eq!(
        la["stand"]["werte"],
        json!({ "86": "2", "42": "2083.91", "48": "2083.91", "49": "0.00", "61": "70.41", "62": "0.00", "83": "2154.32" })
    );
    assert_eq!(
        (&la["state"], &la["frist"], &la["payment_until"], &la["version"]),
        (&json!("entwurf"), &json!("2026-02-10"), &json!("2026-02-10"), &json!(1))
    );
    assert!(
        la["nicht_unterstuetzt"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kennzahl"] == "41")
    );
    let (_, liq) = i.q(&t, &m, "report.liquidity", json!({})).await;
    assert!(
        liq["posten"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["kind"] == "meldung" && p["amount"] == "2154.32" && p["date"] == "2026-02-10"),
        "{liq}"
    );

    // Freigabe: never by an API-Schlüssel.
    let frei = |h: &Value| json!({ "period": "2026-01", "hash": h, "checked": true });
    let k = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing"] }),
        )
        .await;
    let (s, r) = i
        .post(
            "/v1/commands/lohnsteuer_anmeldung.release",
            k["token"].as_str(),
            Some(&m),
            frei(&la["stand_hash"]),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    i.ok(&t, &m, "lohnsteuer_anmeldung.release", frei(&la["stand_hash"]))
        .await;
    // A correction that leaves every value equal keeps it; one that changes a value lets it lapse.
    i.ok(&t, &m, "payroll_run.correct", json!({ "month": "2026-01" })).await;
    i.ok(&t, &m, "payroll_run.finalize", lauf("2026-01", "2026-01-29"))
        .await;
    let l = i.q(&t, &m, "lohnsteuer_anmeldung.get", jan.clone()).await.1;
    assert_eq!(l["state"], "freigegeben", "{l}");
    let kk = i
        .ok(
            &t,
            &m,
            "krankenkasse.create",
            json!({ "valid_from": "2026-01-01", "name": "Muster-Krankenkasse", "betriebsnummer": "00000001",
                    "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50" }),
        )
        .await;
    let gehalt = |ab: &str, betrag: &str| {
        json!({ "employee_id": anna, "valid_from": ab, "stand": {
            "kind": "angestellte", "start": "2026-01-01", "arbeitslohn": betrag,
            "lohnsteuer": merkmale(Some("ev"), "0"), "elstam_abgerufen_am": "2026-01-05",
            "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true,
                    "zusatzbeitragssatz": "0", "kinderlos_ueber_23": true },
            "krankenkasse_id": kk["krankenkasse_id"] } })
    };
    i.ok(&t, &m, "payroll_run.correct", json!({ "month": "2026-01" })).await;
    i.ok(&t, &m, "employee.update", gehalt("2026-01-02", "5100.00")).await;
    i.ok(&t, &m, "payroll_run.finalize", lauf("2026-01", "2026-01-30"))
        .await;
    let l = i.q(&t, &m, "lohnsteuer_anmeldung.get", jan.clone()).await.1;
    assert_eq!(
        (l["state"].as_str(), l["release"]["state"].as_str()),
        (Some("entwurf"), Some("verfallen")),
        "{l}"
    );
    assert_eq!(
        i.q(&t, &m, "lohnsteuer_anmeldung.input_sheet", jan.clone()).await.1["outdated"],
        true
    );
    let (s, _) = i.cmd(&t, &m, "lohnsteuer_anmeldung.transmit", jan.clone()).await;
    assert_eq!(s, 409);

    // Released again, typed into Mein ELSTER from the input sheet in the order of the form.
    i.ok(&t, &m, "lohnsteuer_anmeldung.release", frei(&l["stand_hash"]))
        .await;
    let u = i.ok(&t, &m, "lohnsteuer_anmeldung.transmit", jan.clone()).await;
    let zeilen: Vec<(Value, Value)> = u["eingabeblatt"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| (z["kennzahl"].clone(), z["wert"].clone()))
        .collect();
    assert_eq!(zeilen[0], (Value::Null, json!("Muster-Steuernummer")));
    assert_eq!(zeilen[1], (Value::Null, json!("26 01")));
    let kennzahlen: Vec<&str> = zeilen[2..].iter().map(|z| z.0.as_str().unwrap()).collect();
    assert_eq!(kennzahlen, ["86", "42", "48", "49", "61", "62", "83"]);
    // As typed into the form: a decimal comma (UI check), the count of Kz 86 whole.
    assert_eq!((&zeilen[2].1, &zeilen[3].1), (&json!("2"), &json!("2111,16")));
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "lohnsteuer_anmeldung.mark_as_transmitted",
            json!({ "period": "2026-01", "transferticket": " " }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let v = i
        .ok(
            &t,
            &m,
            "lohnsteuer_anmeldung.mark_as_transmitted",
            json!({ "period": "2026-01", "transferticket": "TT-MUSTER-1" }),
        )
        .await;
    let (euro, cent) = kz(&l, "83").as_str().unwrap().split_once('.').unwrap();
    let gemeldet = format!("{}.{},{cent} €", &euro[..1], &euro[1..]);
    assert_eq!(v["next_step"]["code"], "zahlen", "{v}");
    let text = v["next_step"]["text"].as_str().unwrap();
    assert!(text.contains(&gemeldet) && text.contains("10.02.2026"), "{text}");
    assert_eq!(
        i.q(&t, &m, "lohnsteuer_anmeldung.get", jan.clone()).await.1["state"],
        "uebermittelt"
    );
    // The list of Voranmeldungen does not take it for one.
    let (s, ml) = i.q(&t, &m, "filing.list", json!({})).await;
    assert_eq!(s, 200, "{ml}");
    assert!(!ml.to_string().contains("lsta-"), "{ml}");

    // Correcting the transmitted month warns and leads to the Berichtigung with every value.
    let r = i.ok(&t, &m, "payroll_run.correct", json!({ "month": "2026-01" })).await;
    assert!(codes(&r).contains(&"period_already_filed".to_string()), "{r}");
    i.ok(&t, &m, "employee.update", gehalt("2026-01-03", "5000.00")).await;
    i.ok(&t, &m, "payroll_run.finalize", lauf("2026-01", "2026-01-30"))
        .await;
    let b = i.q(&t, &m, "lohnsteuer_anmeldung.get", jan.clone()).await.1;
    assert_eq!(
        (&b["state"], &b["version"]),
        (&json!("berichtigung_noetig"), &json!(2)),
        "{b}"
    );
    assert_eq!(
        b["stand"]["werte"],
        json!({ "10": "1", "86": "2", "42": "2083.91", "48": "2083.91", "49": "0.00", "61": "70.41", "62": "0.00", "83": "2154.32" })
    );
    let a42 = b["deviations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kennzahl"] == "42")
        .unwrap();
    assert_eq!(
        (&a42["transmitted"], &a42["berechnet"]),
        (kz(&l, "42"), &json!("2083.91"))
    );
    i.ok(&t, &m, "lohnsteuer_anmeldung.release", frei(&b["stand_hash"]))
        .await;
    i.ok(&t, &m, "lohnsteuer_anmeldung.transmit", jan.clone()).await;
    i.ok(
        &t,
        &m,
        "lohnsteuer_anmeldung.mark_as_transmitted",
        json!({ "period": "2026-01", "transferticket": "TT-MUSTER-2" }),
    )
    .await;
    let b = i.q(&t, &m, "lohnsteuer_anmeldung.get", jan).await.1;
    assert_eq!(
        (&b["state"], b["transmitted"].as_array().unwrap().len()),
        (&json!("uebermittelt"), 2)
    );

    // February filed elsewhere: recorded; a difference to the Abrechnungen warns.
    i.ok(&t, &m, "payroll_run.finalize", lauf("2026-02", "2026-02-27"))
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "lohnsteuer_anmeldung.record_external",
            json!({ "period": "2026-02", "transmitted_on": "2026-02-03", "transferticket": "TT-EXTERN",
                    "werte": { "86": "2", "42": "2000.00", "48": "2000.00", "61": "70.41", "83": "2070.41" } }),
        )
        .await;
    assert!(codes(&r).contains(&"external_differs".to_string()), "{r}");
    assert_eq!(
        i.q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "period": "2026-02" }))
            .await
            .1["state"],
        "berichtigung_noetig"
    );

    // From April quarterly: the quarter is the sum of its months; a month alone is no Anmeldung.
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-04-01", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "vierteljahr" } }),
    )
    .await;
    for (monat, tag) in [
        ("2026-03", "2026-03-30"),
        ("2026-04", "2026-04-29"),
        ("2026-05", "2026-05-28"),
    ] {
        i.ok(&t, &m, "payroll_run.finalize", lauf(monat, tag)).await;
    }
    let (s, r) = i
        .q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "period": "2026-04" }))
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (422, Some("Anmeldung 2026-Q2 ansehen")),
        "{r}"
    );
    let (s, r) = i
        .q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "period": "2026-Q2" }))
        .await;
    assert_eq!(s, 404, "June is not settled: {r}");
    i.ok(&t, &m, "payroll_run.finalize", lauf("2026-06", "2026-06-29"))
        .await;
    let q = i
        .q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "period": "2026-Q2" }))
        .await
        .1;
    assert_eq!(
        (kz(&q, "86"), kz(&q, "42"), kz(&q, "61"), kz(&q, "83")),
        (&json!("2"), &json!("6251.73"), &json!("211.23"), &json!("6462.96")),
        "{q}"
    );
    // R2: an unchanged staff computes Kennzahl 86 without a Rückfrage.
    assert_eq!(
        (&q["rueckfrage_zahl_arbeitnehmer"], &q["release_missing"]),
        (&Value::Null, &Value::Null),
        "{q}"
    );
    assert_eq!(
        (
            &q["frist"],
            &q["kennzahlen"][1]["abrechnungen"].as_array().unwrap().len()
        ),
        (&json!("2026-07-10"), &6)
    );
    // A third person from August: the Arbeitnehmer change within Q3, refused with a next step.
    i.ok(
        &t,
        &m,
        "employee.create",
        json!({ "name": "Erika Beispiel", "valid_from": "2026-08-01", "stand": {
            "kind": "angestellte", "start": "2026-08-01", "arbeitslohn": "3000.00",
            "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-08-01",
            "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true,
                    "zusatzbeitragssatz": "0", "kinderlos_ueber_23": true },
            "krankenkasse_id": kk["krankenkasse_id"] } }),
    )
    .await;
    for (monat, tag) in [
        ("2026-07", "2026-07-30"),
        ("2026-08", "2026-08-28"),
        ("2026-09", "2026-09-29"),
    ] {
        i.ok(&t, &m, "payroll_run.finalize", lauf(monat, tag)).await;
    }
    let q3 = json!({ "period": "2026-Q3" });
    let (s, r) = i.q(&t, &m, "lohnsteuer_anmeldung.get", q3.clone()).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(
        r["rueckfrage_zahl_arbeitnehmer"],
        json!({ "proposal": 3, "bestaetigt": null, "at_end": 3, "beschaeftigt": 3, "mit_lohn": 3 })
    );
    assert_eq!(r["release_missing"]["code"], "zahl_arbeitnehmer_bestaetigen");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "lohnsteuer_anmeldung.release",
            json!({ "period": "2026-Q3", "hash": r["stand_hash"], "checked": true }),
        )
        .await;
    // R2: the Freigabe is refused while the Rückfrage on Kennzahl 86 is open.
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    i.ok(
        &t,
        &m,
        "lohnsteuer_anmeldung.confirm_employee_count",
        json!({ "period": "2026-Q3", "count": 2 }),
    )
    .await;
    let r = i.q(&t, &m, "lohnsteuer_anmeldung.get", q3).await.1;
    assert_eq!(
        (kz(&r, "86"), &r["stand"]["werte"]["86"]),
        (&json!("2"), &json!("2")),
        "{r}"
    );
    i.ok(
        &t,
        &m,
        "lohnsteuer_anmeldung.release",
        json!({ "period": "2026-Q3", "hash": r["stand_hash"], "checked": true }),
    )
    .await;
    // While the Freigabe is valid, only a person who may give one changes the number.
    let k = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Buchhaltung", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let (s, r) = i
        .post(
            "/v1/commands/lohnsteuer_anmeldung.confirm_employee_count",
            k["token"].as_str(),
            Some(&m),
            json!({ "period": "2026-Q3", "count": 3 }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    // A person of the team with "Sieht Lohn" and Verwalten but without the Freigabe right passes
    // the rights check of this Command and is refused by the Freigabe guard.
    let e = i
        .ok(
            &t,
            &m,
            "access.invite",
            json!({ "email": "lohnbuero@example.org", "permissions": { "verwalten": true, "lohn": true } }),
        )
        .await;
    let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap();
    let (s, r) = i
        .post(
            "/v1/commands/invitation.register",
            None,
            None,
            json!({ "token": token, "password": PASSWORT }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let post = i.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
    let link = post
        .iter()
        .rev()
        .find(|n| n.an == "lohnbuero@example.org")
        .unwrap()
        .link
        .clone()
        .unwrap();
    let (s, b) = i
        .post(
            "/v1/commands/account.confirm_email",
            None,
            None,
            json!({ "token": link.split("token=").nth(1).unwrap() }),
        )
        .await;
    assert_eq!(s, 200, "the Zugriff comes with the confirmed address: {b}");
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "lohnbuero@example.org", "password": PASSWORT }),
        )
        .await;
    let ohne_freigabe = r["token"].as_str().unwrap().to_string();
    let (s, r) = i
        .cmd(
            &ohne_freigabe,
            &m,
            "lohnsteuer_anmeldung.confirm_employee_count",
            json!({ "period": "2026-Q3", "count": 3 }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    assert_eq!(
        i.q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "period": "2026-Q3" }))
            .await
            .1["state"],
        "freigegeben"
    );
    i.ok(
        &t,
        &m,
        "lohnsteuer_anmeldung.confirm_employee_count",
        json!({ "period": "2026-Q3", "count": 3 }),
    )
    .await;
    // Several answers at the same instant (the clock is set): the last one recorded counts.
    for n in [5, 4, 3] {
        i.ok(
            &t,
            &m,
            "lohnsteuer_anmeldung.confirm_employee_count",
            json!({ "period": "2026-Q3", "count": n }),
        )
        .await;
    }
    let r = i
        .q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "period": "2026-Q3" }))
        .await
        .1;
    assert_eq!(kz(&r, "86"), &json!("3"), "{r}");
    i.ende().await;
}

/// A Betrieb that pays wages from February and files quarterly: January, with nobody employed,
/// counts as a month without wages, so the Anmeldung of Q1 is the sum of February and March. It
/// carries the Steuernummer of the lohnsteuerliche Betriebsstätte when one is set (the Mandant's
/// otherwise) and appears in the list of Lohnsteuer-Anmeldungen with its state, amount and Frist.
#[tokio::test]
async fn slow_quartal_mit_leerem_monat_und_liste() {
    let i = start("2026-04-02T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    let kk = i
        .ok(
            &t,
            &m,
            "krankenkasse.create",
            json!({ "valid_from": "2026-01-01", "name": "Muster-Krankenkasse", "betriebsnummer": "00000001",
                    "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50" }),
        )
        .await;
    let einstellungen = |ab: &str, steuernummer: Value| {
        json!({ "valid_from": ab, "settings": { "land": "NW", "u1_pflichtig": true,
                "anmeldungszeitraum": "vierteljahr", "lohnsteuer_finanzamt": "Finanzamt Musterstadt",
                "lohnsteuer_steuernummer": steuernummer } })
    };
    i.ok(&t, &m, "payroll.set_settings", einstellungen("2025-12-01", Value::Null))
        .await;
    i.ok(
        &t,
        &m,
        "employee.create",
        json!({ "name": "Anna Beispiel", "valid_from": "2026-02-01", "stand": {
            "kind": "angestellte", "start": "2026-02-01", "arbeitslohn": "5000.00",
            "lohnsteuer": merkmale(Some("ev"), "0"), "elstam_abgerufen_am": "2026-02-01",
            "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true,
                    "zusatzbeitragssatz": "0", "kinderlos_ueber_23": true },
            "krankenkasse_id": kk["krankenkasse_id"] } }),
    )
    .await;
    for (monat, tag) in [("2026-02", "2026-02-27"), ("2026-03", "2026-03-30")] {
        i.ok(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": monat, "lohnzahlung": tag }),
        )
        .await;
    }
    let q1 = json!({ "period": "2026-Q1" });
    let (s, q) = i.q(&t, &m, "lohnsteuer_anmeldung.get", q1.clone()).await;
    assert_eq!(s, 200, "{q}");
    assert_eq!(
        (kz(&q, "86"), kz(&q, "42"), kz(&q, "61")),
        (&json!("1"), &json!("1564.82"), &json!("140.82")),
        "{q}"
    );
    assert_eq!(
        (&q["stand"]["steuernummer"], &q["frist"]),
        (&json!("Muster-Steuernummer"), &json!("2026-04-10"))
    );

    // The Steuernummer of the lohnsteuerliche Betriebsstätte replaces the Mandant's (from the
    // start of the period: a change inside it is refused below).
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        einstellungen("2026-01-01", json!("Muster-LSt-Steuernummer")),
    )
    .await;
    let q = i.q(&t, &m, "lohnsteuer_anmeldung.get", q1.clone()).await.1;
    assert_eq!(q["stand"]["steuernummer"], "Muster-LSt-Steuernummer");
    i.ok(
        &t,
        &m,
        "lohnsteuer_anmeldung.release",
        json!({ "period": "2026-Q1", "hash": q["stand_hash"], "checked": true }),
    )
    .await;
    let b = i.q(&t, &m, "lohnsteuer_anmeldung.input_sheet", q1).await.1;
    let kopf: Vec<(&Value, &Value)> = b["rows"].as_array().unwrap()[..3]
        .iter()
        .map(|z| (&z["name"], &z["wert"]))
        .collect();
    assert_eq!(
        kopf,
        [
            (&json!("Finanzamt"), &json!("Finanzamt Musterstadt")),
            (&json!("Steuernummer"), &json!("Muster-LSt-Steuernummer")),
            (&json!("Anmeldungszeitraum"), &json!("26 41"))
        ]
    );

    let (s, l) = i.q(&t, &m, "lohnsteuer_anmeldung.list", json!({})).await;
    assert_eq!(s, 200, "{l}");
    let z = &l["rows"].as_array().unwrap()[0];
    assert_eq!(
        (&z["period"], &z["state"], &z["amount"], &z["frist"]),
        (
            &json!("2026-Q1"),
            &json!("freigegeben"),
            kz(&q, "83"),
            &json!("2026-04-10")
        ),
        "{l}"
    );

    // One Betriebsstätte per Anmeldung (domain review answer 8): the settings hold exactly one, and
    // a second Finanzamt from inside the period is never merged into this Anmeldung.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "payroll.set_settings",
            json!({ "valid_from": "2026-01-01", "settings": { "land": "NW", "u1_pflichtig": true,
                    "betriebsstaetten": [{ "lohnsteuer_finanzamt": "Finanzamt Beispielstadt" }] } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let mut anders = einstellungen("2026-02-01", json!("Muster-LSt-Steuernummer-2"));
    anders["settings"]["lohnsteuer_finanzamt"] = json!("Finanzamt Beispielstadt");
    i.ok(&t, &m, "payroll.set_settings", anders).await;
    let (s, r) = i
        .q(&t, &m, "lohnsteuer_anmeldung.get", json!({ "period": "2026-Q1" }))
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (
            422,
            Some("Neues Finanzamt und Steuernummer ab Beginn eines Anmeldungszeitraums eintragen")
        ),
        "{r}"
    );
    i.ende().await;
}

/// The stop action of the Lohnabrechnung: after the Austritt the Arbeitnehmer is settled up to his
/// last month only; a state before the latest one is refused.
#[tokio::test]
async fn slow_austritt_ends_the_settlement_after_the_last_month() {
    let i = start("2026-01-15T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (_gf, anna) = muster(&i, &t, &m).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "employee.record_departure",
            json!({ "employee_id": anna, "end": "2025-12-31" }),
        )
        .await;
    assert_eq!(s, 409, "before the beginning: {r}");
    i.ok(
        &t,
        &m,
        "employee.record_departure",
        json!({ "employee_id": anna, "end": "2026-01-31" }),
    )
    .await;
    let nummern = |v: &Value| -> Vec<u64> {
        v["result"]["abrechnungen"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["nr"].as_u64().unwrap())
            .collect()
    };
    let (_, jan) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2026-01" })).await;
    assert_eq!(nummern(&jan), [1, 2], "{jan}");
    let (_, feb) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2026-02" })).await;
    assert_eq!(nummern(&feb), [1], "{feb}");
    i.ende().await;
}

/// Audit: the stop action only ends an employment, never extends or resumes it. A later Austritt
/// after a recorded one is refused, so the open stop Command cannot stand in for
/// employee.update.
#[tokio::test]
async fn slow_austritt_never_moves_a_recorded_end_later() {
    let i = start("2026-01-15T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (_gf, anna) = muster(&i, &t, &m).await;
    let austritt = |ende: &str| json!({ "employee_id": anna, "end": ende });
    i.ok(&t, &m, "employee.record_departure", austritt("2026-01-31")).await;
    let (s, r) = i.cmd(&t, &m, "employee.record_departure", austritt("2026-03-31")).await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    let (_, maerz) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2026-03" })).await;
    assert_eq!(maerz["result"]["abrechnungen"].as_array().unwrap().len(), 1, "{maerz}");
    i.ende().await;
}

fn posten<'a>(z: &'a Value, schluessel: &str) -> &'a Value {
    z["posten"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["schluessel"].as_str().unwrap().starts_with(schluessel))
        .unwrap_or_else(|| panic!("{schluessel}: {z}"))
}

/// Invariant (kb lohn/lohnkonten-skr03-skr04.md, "Zahlungsposten der Lohnabrechnung"; catalog
/// lohn-zahlung-005): the balance of each liability Konto equals the sum of its open payment items,
/// and Liquidität lists exactly the open payroll items.
async fn invariante(i: &I, t: &str, m: &str) {
    let z = i.q(t, m, "payroll.payments", json!({ "month": "2026-01" })).await.1;
    let offen = |gruppe: &str| -> decuma_core::Betrag {
        z["posten"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["paid"].is_null() && (gruppe.is_empty() || p["group"] == gruppe))
            .map(|p| p["amount"].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap())
            .sum()
    };
    for (konto, gruppe) in [("3720", "nettolohn"), ("3730", "lohnsteuer"), ("3740", "beitraege")] {
        let saldo = summe(i, t, m, konto, "haben").await - summe(i, t, m, konto, "soll").await;
        assert_eq!(saldo, offen(gruppe), "{konto}: {z}");
    }
    let liq = i.q(t, m, "report.liquidity", json!({})).await.1;
    let lohn: decuma_core::Betrag = liq["posten"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["open_item_id"].is_null() && p["meldung"].is_null())
        .map(|p| p["amount"].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap())
        .sum();
    assert_eq!(lohn, offen(""), "{liq}");
}

/// Zahlungen of January 2026 (kb lohn/beispiel-muster-gmbh-lohn-2026.md, Buchungen 3 to 5 and the
/// Termine; catalog lohn-muster-001): what is due to whom on which day; the payment by hand needs
/// its day, a payment of the contributions before the run is valid, a late one warns; after the
/// three payments the liability Konten are balanced; the SEPA files of the net wages and of the
/// Lohnsteuer carry the open amounts (schema oracle with DECUMA_ORAKEL=1), the Einzugsstellen file
/// is refused.
#[tokio::test]
async fn slow_zahlungen_januar_und_sepa() {
    let i = start("2026-01-27T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    muster(&i, &t, &m).await;
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-01-02", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat",
                "lohnsteuer_steuernummer": "5133/0815/4711", "finanzamt_iban": "DE28100000000000000009" } }), // leakguard: allow
    )
    .await;
    i.ok(
        &t,
        &m,
        "bank_account.create",
        json!({ "name": "Geschäftskonto", "iban": "DE50100000000000000001", "opening_balance": "50000.00", "opened_on": "2026-01-01" }), // leakguard: allow
    )
    .await;
    let jan = json!({ "month": "2026-01" });
    let z = i.q(&t, &m, "payroll.payments", jan.clone()).await.1;
    assert_eq!(z["abgerechnet"], false, "{z}");
    i.ok(
        &t,
        &m,
        "payroll_run.finalize",
        json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" }),
    )
    .await;
    let z = i.q(&t, &m, "payroll.payments", jan.clone()).await.1;
    let soll = |k: &str| {
        let p = posten(&z, k);
        (
            p["amount"].as_str().unwrap().to_string(),
            p["due"].as_str().unwrap().to_string(),
        )
    };
    assert_eq!(
        soll("beitraege-00000001"),
        ("2277.50".into(), "2026-01-28".into()),
        "{z}"
    );
    assert_eq!(soll("lohnsteuer"), ("2154.32".into(), "2026-02-10".into()));
    let netto: Vec<_> = z["posten"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["group"] == "nettolohn")
        .map(|p| (p["amount"].as_str().unwrap(), p["due"].as_str().unwrap()))
        .collect();
    assert_eq!(netto, [("4698.50", "2026-01-30"), ("3059.68", "2026-01-30")]);

    // SEPA: one writer, the open items of a group.
    let datei = |g: &str| json!({ "month": "2026-01", "group": g, "ausfuehrung": "2026-01-30" });
    let (s, n) = i.q(&t, &m, "payroll.payment_file", datei("nettolohn")).await;
    assert_eq!(s, 200, "{n}");
    let x = n["content"].as_str().unwrap();
    let anna_iban = "DE93100000000000000003"; // leakguard: allow
    assert!(x.contains("<CtrlSum>7758.18</CtrlSum>") && x.contains(anna_iban), "{x}");
    let (s, f) = i.q(&t, &m, "payroll.payment_file", datei("lohnsteuer")).await;
    assert_eq!(s, 200, "{f}");
    let fx = f["content"].as_str().unwrap();
    assert!(
        fx.contains("<Ustrd>StNr 5133/0815/4711 Lohnsteuer 01/2026</Ustrd>") && fx.contains("2154.32"),
        "{fx}"
    );
    // Einzugsstelle without account and mandate: no transfer, the item says why.
    let (s, e) = i.q(&t, &m, "payroll.payment_file", datei("beitraege")).await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    assert!(posten(&z, "beitraege")["notice"].is_string(), "{z}");
    // With the account the Kasse publishes and the Betriebsnummer: the transfer with the proposed
    // purpose, or another one per item.
    let kk = i.q(&t, &m, "krankenkasse.list", json!({})).await.1["krankenkassen"][0]["krankenkasse_id"].clone();
    i.ok(
        &t,
        &m,
        "krankenkasse.create",
        json!({ "krankenkasse_id": kk, "valid_from": "2026-01-02", "name": "Muster-Krankenkasse", "betriebsnummer": "00000001",
                "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50",
                "iban": "DE79100100100000000003" }), // leakguard: allow
    )
    .await;
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-01-03", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat",
                "lohnsteuer_steuernummer": "5133/0815/4711", "finanzamt_iban": "DE28100000000000000009", "betriebsnummer": "12345678" } }), // leakguard: allow
    )
    .await;
    let (s, sv) = i.q(&t, &m, "payroll.payment_file", datei("beitraege")).await;
    assert_eq!(s, 200, "{sv}");
    let svx = sv["content"].as_str().unwrap();
    assert!(
        svx.contains("<Ustrd>12345678 Januar 2026</Ustrd>") && svx.contains("<InstdAmt Ccy=\"EUR\">2277.50</InstdAmt>"),
        "{svx}"
    );
    let mut anders = datei("beitraege");
    anders["verwendungszwecke"] = json!({ "beitraege-00000001": "12345678 Beitrag 01/2026" });
    let (_, sv2) = i.q(&t, &m, "payroll.payment_file", anders).await;
    assert!(
        sv2["content"]
            .as_str()
            .unwrap()
            .contains("<Ustrd>12345678 Beitrag 01/2026</Ustrd>"),
        "{sv2}"
    );
    if std::env::var("DECUMA_ORAKEL").as_deref() == Ok("1") {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/orakel");
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b, c) = (
            dir.join("sepa-netto.xml"),
            dir.join("sepa-lst.xml"),
            dir.join("sepa-sv.xml"),
        );
        std::fs::write(&a, x).unwrap();
        std::fs::write(&b, fx).unwrap();
        std::fs::write(&c, svx).unwrap();
        let o = std::process::Command::new(std::env::var("DECUMA_ORAKEL_PYTHON").unwrap_or("python3".into()))
            .arg("-I")
            .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/orakel/sepa-pruefen.py"))
            .args([&a, &b, &c])
            .output()
            .unwrap();
        println!("{}", String::from_utf8_lossy(&o.stdout));
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    }

    // The payment by hand: the day is required; contributions before the run, wages on the day,
    // the Lohnsteuer a day late.
    let zahlen = |k: &str, datum: Option<&str>| {
        let k = posten(&z, k)["schluessel"].clone();
        let mut p = json!({ "month": "2026-01", "posten": k });
        if let Some(d) = datum {
            p["date"] = json!(d);
        }
        p
    };
    let (s, r) = i.cmd(&t, &m, "payroll.record_payment", zahlen("beitraege", None)).await;
    assert_eq!(s, 422, "{r}");
    invariante(&i, &t, &m).await;
    // Bankumsätze (the debit of the contributions and the two transfers of the net wages) are
    // matched to the items like Offene Posten: each item names its one candidate.
    let konto = i.q(&t, &m, "bank_account.list", json!({})).await.1["bank_accounts"][0]["bank_account_id"].clone();
    let u = i
        .ok(
            &t,
            &m,
            "bank_transaction.deliver",
            json!({ "bank_account_id": konto,
                "opening_balance": { "amount": "50000.00", "date": "2026-01-28" },
                "closing_balance": { "amount": "39964.32", "date": "2026-01-30" },
                "umsaetze": [
                    { "posting_date": "2026-01-28", "amount": "-2277.50", "name": "Muster-Krankenkasse", "remittance_info": "12345678 Januar 2026" },
                    { "posting_date": "2026-01-30", "amount": "-4698.50", "name": "Martin Muster", "remittance_info": "Lohn/Gehalt Januar 2026" },
                    { "posting_date": "2026-01-30", "amount": "-3059.68", "name": "Anna Beispiel", "remittance_info": "Lohn/Gehalt Januar 2026" } ] }),
        )
        .await;
    let ids = u["bank_transaction_ids"].as_array().unwrap().clone();
    let z = i.q(&t, &m, "payroll.payments", jan.clone()).await.1;
    assert_eq!(
        posten(&z, "beitraege")["candidate"]["bank_transaction_id"],
        ids[0],
        "{z}"
    );
    let r = i
        .ok(
            &t,
            &m,
            "payroll.record_payment",
            json!({ "month": "2026-01", "posten": posten(&z, "beitraege")["schluessel"], "bank_transaction_id": ids[0] }),
        )
        .await;
    assert!(codes(&r).is_empty(), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "payroll.record_payment",
            zahlen("beitraege", Some("2026-01-28")),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    for p in z["posten"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["group"] == "nettolohn")
    {
        assert!(p["candidate"].is_object(), "{p}");
        i.ok(
            &t,
            &m,
            "payroll.record_payment",
            json!({ "month": "2026-01", "posten": p["schluessel"], "bank_transaction_id": p["candidate"]["bank_transaction_id"] }),
        )
        .await;
    }
    let z = i.q(&t, &m, "payroll.payments", jan.clone()).await.1;
    assert_eq!(posten(&z, "beitraege")["paid"]["bank_transaction_id"], ids[0], "{z}");
    assert_eq!(posten(&z, "beitraege")["paid"]["date"], "2026-01-28", "{z}");
    invariante(&i, &t, &m).await;
    let r = i
        .ok(
            &t,
            &m,
            "payroll.record_payment",
            zahlen("lohnsteuer", Some("2026-02-11")),
        )
        .await;
    assert_eq!(codes(&r), ["payment_after_due_date"], "{r}");
    invariante(&i, &t, &m).await;
    // Taken back: the item is open again and its file can be written again.
    i.ok(
        &t,
        &m,
        "payroll.roll_back_payment",
        json!({ "lohn_zahlung_id": r["lohn_zahlung_id"] }),
    )
    .await;
    let z2 = i.q(&t, &m, "payroll.payments", jan).await.1;
    assert!(posten(&z2, "lohnsteuer")["paid"].is_null(), "{z2}");
    assert!(!posten(&z2, "beitraege")["paid"].is_null(), "{z2}");
    let (s, _) = i.q(&t, &m, "payroll.payment_file", datei("nettolohn")).await;
    assert_eq!(s, 422);
    i.ende().await;
}

/// The year 2026 of the Muster GmbH settled month by month (catalog lohn-muster-002): the
/// Lohnsteuerbescheinigung per person (kb lohn/lohnsteuer-anmeldung-und-bescheinigungen.md, Muster
/// 2026 and Frist 01.03.2027), the prepared reports for the SV-Meldeportal (kb
/// lohn/meldungen-zur-sozialversicherung.md, "Anwendung": Anmeldung by 12.02.2026, Beitragsnachweis
/// January by 25.01.2026, Jahresmeldung by 15.02.2027), none for the Geschäftsführer without
/// Sozialversicherungspflicht; recording a report needs a person; no Command writes into the portal.
#[tokio::test]
async fn slow_jahresende_und_sv_meldungen() {
    let i = start("2026-12-30T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (gf, anna) = muster(&i, &t, &m).await;
    for mo in 1..=12 {
        let monat = format!("2026-{mo:02}");
        let tag = if mo == 12 {
            "2026-12-30".to_string()
        } else {
            format!("{monat}-28")
        };
        i.ok(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": monat, "lohnzahlung": tag }),
        )
        .await;
    }
    let lsb = |id: &str| json!({ "employee_id": id, "year": 2026 });
    let (s, a) = i.q(&t, &m, "lohnsteuerbescheinigung.get", lsb(&anna)).await;
    assert_eq!(s, 200, "{a}");
    let nr = |l: &Value, n: &str| {
        l["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["nr"] == n)
            .cloned()
            .unwrap_or(Value::Null)
    };
    assert_eq!(
        (&a["frist"], &a["von"], &a["bis"]),
        (&json!("2027-03-01"), &json!("2026-01-01"), &json!("2026-12-31"))
    );
    for (n, w) in [
        ("3", "60000.00"),
        ("4", "9388.92"),
        ("6", "844.92"),
        ("22a", "5580.00"),
        ("23a", "5580.00"),
    ] {
        assert_eq!(nr(&a, n)["amount"], json!(w), "{n}: {a}");
    }
    // Compulsorily insured: 25 with the Zusatzbeitrag, 26 with the Zuschlag für Kinderlose, 24
    // empty, no Rückfrage (catalog lohn-lstb-001).
    for (n, w) in [("25", "5250.00"), ("26", "1440.00"), ("27", "780.00")] {
        assert_eq!(nr(&a, n)["amount"], json!(w), "{n}: {a}");
    }
    assert!(nr(&a, "24a").is_null() && a["question"].is_null(), "{a}");
    let g = i.q(&t, &m, "lohnsteuerbescheinigung.get", lsb(&gf)).await.1;
    assert_eq!(
        (nr(&g, "3")["amount"].clone(), nr(&g, "4")["amount"].clone()),
        (json!("72000.00"), json!("15618.00")),
        "{g}"
    );
    assert!(
        nr(&g, "23a").is_null() && nr(&g, "6").is_null() && g["question"].is_null(),
        "{g}"
    );
    // Catalog lohn-muster-002: Kennzahl 42 of the year = the two numbers 4.
    assert_eq!(
        nr(&a, "4")["amount"]
            .as_str()
            .unwrap()
            .parse::<decuma_core::Betrag>()
            .unwrap()
            + nr(&g, "4")["amount"]
                .as_str()
                .unwrap()
                .parse::<decuma_core::Betrag>()
                .unwrap(),
        "25006.92".parse().unwrap()
    );

    let sv = i.q(&t, &m, "sv_meldung.list", json!({ "year": 2026 })).await.1;
    let alle = sv["meldungen"].as_array().unwrap();
    let meldung = |k: &str| {
        alle.iter()
            .find(|x| x["schluessel"] == k)
            .unwrap_or_else(|| panic!("{k}: {sv}"))
    };
    let wert =
        |x: &Value, f: &str| x["felder"].as_array().unwrap().iter().find(|y| y["feld"] == f).unwrap()["wert"].clone();
    let bn = meldung("bn-2026-01-00000001");
    assert_eq!(
        (&bn["frist"], wert(bn, "Gesamtsumme")),
        (&json!("2026-01-25"), json!("2277,50")),
        "{bn}"
    );
    let an = meldung(&format!("an-{anna}"));
    assert_eq!(
        (
            &an["frist"],
            wert(an, "Abgabegrund"),
            wert(an, "Beitragsgruppe"),
            wert(an, "Versicherungsnummer")
        ),
        (&json!("2026-02-12"), json!("10"), json!("1-1-1-1"), Value::Null),
        "{an}"
    );
    let jm = meldung(&format!("jm-2026-{anna}"));
    assert_eq!(
        (&jm["frist"], wert(jm, "Beitragspflichtiges Arbeitsentgelt")),
        (&json!("2027-02-15"), json!("60000"))
    );
    // Personengruppe 101 is a proposal to confirm (no group in the master data).
    let pg = an["felder"]
        .as_array()
        .unwrap()
        .iter()
        .find(|y| y["feld"] == "Personengruppe")
        .unwrap();
    assert_eq!((&pg["wert"], &pg["proposal"]), (&json!("101"), &json!(true)), "{an}");
    assert!(an["question"].is_string(), "{an}");
    // The Geschäftsführer without SV duty: no report; whether he is insured in the
    // Unfallversicherung is asked (case lohn-meld-008), without a Frist.
    let gf_meldungen: Vec<_> = alle
        .iter()
        .filter(|x| x["schluessel"].as_str().unwrap().contains(&gf))
        .collect();
    assert_eq!(gf_meldungen.len(), 1, "{sv}");
    assert!(
        gf_meldungen[0]["frist"].is_null() && gf_meldungen[0]["question"].is_string(),
        "{sv}"
    );
    // With the UV-Jahresmeldung of Anna, the UV question for the Geschäftsführer and the Lohnnachweis.
    assert_eq!(alle.len(), 17, "{sv}");

    // Recorded as sent: a person only; once; taken back.
    let k = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["filing"] }),
        )
        .await;
    let v = json!({ "year": 2026, "schluessel": "bn-2026-01-00000001", "am": "2026-01-26" });
    let (s, r) = i
        .post(
            "/v1/commands/sv_meldung.record",
            k["token"].as_str(),
            Some(&m),
            v.clone(),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let r = i.ok(&t, &m, "sv_meldung.record", v.clone()).await;
    assert_eq!(codes(&r), ["beitragsnachweis_frist_past"], "{r}");
    assert_eq!(i.cmd(&t, &m, "sv_meldung.record", v.clone()).await.0, 409);
    i.ok(&t, &m, "sv_meldung.roll_back", json!({ "vermerk_id": r["vermerk_id"] }))
        .await;
    i.ok(&t, &m, "sv_meldung.record", v).await;
    // Nothing of the product writes into the portal: the SV Commands only read and record.
    let registry = decuma_server::registry("").unwrap();
    let mut sv_namen: Vec<&str> = registry
        .iter()
        .map(|e| e.name)
        .filter(|n| n.starts_with("sv_meldung."))
        .collect();
    sv_namen.sort();
    assert_eq!(
        sv_namen,
        ["sv_meldung.list", "sv_meldung.record", "sv_meldung.roll_back"]
    );
    i.ende().await;
}

fn zeile<'a>(a: &'a Value, zweig: &str) -> (&'a str, &'a str) {
    let z = a["beitraege"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["zweig"] == zweig)
        .unwrap_or_else(|| panic!("{zweig}: {a}"));
    (z["employee"].as_str().unwrap(), z["arbeitgeber"].as_str().unwrap())
}

/// A pay in the Übergangsbereich is settled in the run (kb lohn/minijob-und-midijob.md, catalog
/// lohn-midi-002 and lohn-midi-006: 1,000 euro, contributions from BE and BE_AN, Umlagen from BE);
/// a Minijob above the limit is refused at creation naming the kind that fits; the third month
/// above the limit in the Zeitjahr warns and holds the run (§ 8 Abs. 1b SGB IV); the salary of a
/// Gesellschafter-Geschäftsführer is flagged when set or changed, never assessed.
#[tokio::test]
async fn slow_midijob_minijob_limit_and_gf_salary() {
    let i = start("2026-11-10T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let kk = i
        .ok(
            &t,
            &m,
            "krankenkasse.create",
            json!({ "valid_from": "2026-01-01", "name": "Muster-Krankenkasse", "betriebsnummer": "00000001",
                    "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50" }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-01-01", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat" } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "employee.create",
        json!({ "name": "Mia Midi", "valid_from": "2026-01-01", "stand": {
            "kind": "angestellte", "start": "2026-01-01", "arbeitslohn": "1000.00",
            "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-01-02",
            "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true,
                    "zusatzbeitragssatz": "0", "kinder_unter_25": 1 },
            "krankenkasse_id": kk["krankenkasse_id"] } }),
    )
    .await;
    let (_, r) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2026-01" })).await;
    let a = abrechnung(&r, 1);
    assert_eq!(a["uebergangsbereich"]["einnahme_gesamtbeitrag"], "854.06", "{a}");
    assert_eq!(a["uebergangsbereich"]["einnahme_arbeitnehmeranteil"], "568.36");
    for (zweig, an, ag) in [
        ("Rentenversicherung", "52.86", "106.00"),
        ("Arbeitslosenversicherung", "7.39", "14.81"),
        ("Pflegeversicherung", "10.23", "20.51"),
        ("Krankenversicherung", "41.49", "83.21"),
        ("Zusatzbeitrag", "8.24", "16.52"),
        ("UmlageU1", "0", "17.08"),
        ("UmlageU2", "0", "4.27"),
        ("Insolvenzgeldumlage", "0", "1.28"),
    ] {
        let (x, y) = zeile(a, zweig);
        assert_eq!(
            (x.parse::<f64>().unwrap(), y),
            (an.parse::<f64>().unwrap(), ag),
            "{zweig}"
        );
    }

    // Minijob: the yearly forecast above the limit is no Minijob; the refusal names the kind.
    let mini = |lohn: &str, ab: &str| {
        json!({ "kind": "minijob", "start": "2026-01-01", "arbeitslohn": lohn,
                "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": ab,
                "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": false } })
    };
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "employee.create",
            json!({ "name": "Zu viel", "valid_from": "2026-01-01", "stand": mini("700.00", "2026-01-01") }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Übergangsbereich"), "{r}");
    let aus = i
        .ok(
            &t,
            &m,
            "employee.create",
            json!({ "name": "Aushilfe", "valid_from": "2026-01-01", "stand": mini("500.00", "2026-01-01") }),
        )
        .await;
    let id = aus["employee_id"].clone();
    let mut letzte = Value::Null;
    for (ab, lohn) in [
        ("2026-03-01", "700.00"),
        ("2026-04-01", "500.00"),
        ("2026-06-01", "700.00"),
        ("2026-07-01", "500.00"),
        ("2026-09-01", "700.00"),
    ] {
        letzte = i
            .ok(
                &t,
                &m,
                "employee.update",
                json!({ "employee_id": id, "valid_from": ab, "stand": mini(lohn, ab) }),
            )
            .await;
        if ab == "2026-06-01" {
            assert!(
                !codes(&letzte).contains(&"minijob_limit_exceeded".to_string()),
                "two months are harmless: {letzte}"
            );
        }
    }
    assert!(
        codes(&letzte).contains(&"minijob_limit_exceeded".to_string()),
        "{letzte}"
    );
    assert!(letzte["warnings"].to_string().contains("in 3 Monaten"), "{letzte}");
    let (s, r) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2026-10" })).await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");

    // Gesellschafter-Geschäftsführer: flagged on creation and on a new pay, not on another change.
    let gf = |lohn: &str| {
        json!({ "kind": "geschaeftsfuehrer", "start": "2020-01-01", "arbeitslohn": lohn,
                "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-01-05", "gesellschafter": true,
                "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false },
                "status_origin": "bescheid", "statusfeststellung": { "date": "2019-12-01", "beschaeftigter": false } })
    };
    let r = i
        .ok(
            &t,
            &m,
            "employee.create",
            json!({ "name": "GF", "valid_from": "2026-01-01", "stand": gf("6000.00") }),
        )
        .await;
    assert!(
        codes(&r).contains(&"gesellschafter_geschaeftsfuehrer_salary".to_string()),
        "{r}"
    );
    let g = r["employee_id"].clone();
    let r = i
        .ok(
            &t,
            &m,
            "employee.update",
            json!({ "employee_id": g, "valid_from": "2026-11-01", "stand": gf("6000.00") }),
        )
        .await;
    assert!(
        !codes(&r).contains(&"gesellschafter_geschaeftsfuehrer_salary".to_string()),
        "{r}"
    );
    let r = i
        .ok(
            &t,
            &m,
            "employee.update",
            json!({ "employee_id": g, "valid_from": "2026-12-01", "stand": gf("8000.00") }),
        )
        .await;
    assert!(
        codes(&r).contains(&"gesellschafter_geschaeftsfuehrer_salary".to_string()),
        "{r}"
    );
    i.ende().await;
}

/// ELStAM by hand: every retrieval stays in the history, a change becomes a new state, an old
/// retrieval warns in the run. The payroll tasks of the year appear in frist.list and in the
/// payroll calendar: ELStAM per month, Beitragsnachweis with the due day (kb: January 2026 by
/// 25.01., due 28.01.), the Lohnsteuer-Anmeldung, the Anmeldung of Anna by 12.02.2026.
#[tokio::test]
async fn slow_elstam_and_payroll_fristen() {
    let i = start("2026-03-15T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (gf, anna) = muster(&i, &t, &m).await;
    let r = i
        .ok(
            &t,
            &m,
            "elstam.record",
            json!({ "employee_id": anna, "retrieved_on": "2026-03-02",
             "source": "Mein ELSTER", "lohnsteuer": merkmale(Some("ev"), "0") }),
        )
        .await;
    assert_eq!(r["changed"], false, "{r}");
    let r = i
        .ok(
            &t,
            &m,
            "elstam.record",
            json!({ "employee_id": anna, "retrieved_on": "2026-03-10",
             "source": "Mein ELSTER", "valid_from": "2026-03-01",
             "lohnsteuer": { "steuerklasse": 1, "kinderfreibetraege": "0.5", "konfession": "ev" } }),
        )
        .await;
    assert_eq!(r["changed"], true, "{r}");
    // ui27: a change from the day the person was created (a state on that day exists) replaces
    // that day's state instead of failing on the key.
    let r = i
        .ok(
            &t,
            &m,
            "elstam.record",
            json!({ "employee_id": anna, "retrieved_on": "2026-03-12",
             "source": "Mein ELSTER", "valid_from": "2026-01-01",
             "lohnsteuer": { "steuerklasse": 4, "kinderfreibetraege": "0", "konfession": "ev" } }),
        )
        .await;
    assert_eq!(r["changed"], true, "{r}");
    let (_, l) = i.q(&t, &m, "employee.list", json!({})).await;
    let st = l["employee"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["employee_id"] == anna.as_str())
        .unwrap()["staende"]
        .as_array()
        .unwrap()
        .clone();
    let tage: Vec<(&str, &Value)> = st
        .iter()
        .map(|s| {
            (
                s["valid_from"].as_str().unwrap(),
                &s["stand"]["lohnsteuer"]["steuerklasse"],
            )
        })
        .collect();
    assert_eq!(tage, [("2026-01-01", &json!(4)), ("2026-03-01", &json!(1))], "{l}");
    let (_, h) = i.q(&t, &m, "elstam.list", json!({ "employee_id": anna })).await;
    assert_eq!(h["retrievals"].as_array().unwrap().len(), 3, "{h}");
    // Warnings of a query are not returned: the run shows it.
    let v = i
        .ok(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": "2026-03", "lohnzahlung": "2026-03-31" }),
        )
        .await;
    let alt: Vec<&Value> = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["code"] == "elstam_older_than_one_month")
        .collect();
    assert_eq!(alt.len(), 1, "only Martin's retrieval is old: {v}");
    assert!(alt[0].to_string().contains("Martin"), "{v}");
    let _ = gf;

    let (s, f) = i.q(&t, &m, "frist.list", json!({ "year": 2026 })).await;
    assert_eq!(s, 200, "{f}");
    let fristen = f["fristen"].as_array().unwrap();
    let finde = |art: &str, teil: &str| {
        fristen
            .iter()
            .find(|x| x["meldungsart"] == art && x["period"]["kennung"].as_str().unwrap().contains(teil))
            .unwrap_or_else(|| panic!("{art} {teil}: {f}"))
    };
    let bn = finde("beitragsnachweis", "Januar 2026");
    assert_eq!(
        (bn["due_on"].as_str(), bn["payment_until"].as_str()),
        (Some("2026-01-25"), Some("2026-01-28")),
        "{bn}"
    );
    assert_eq!(finde("elstam", "Januar 2026")["lage"], "erledigt", "{f}");
    assert_eq!(
        finde("elstam", "März 2026")["lage"],
        "offen",
        "Martin retrieved in January only: {f}"
    );
    assert_eq!(finde("lohnsteuer_anmeldung", "2026-01")["due_on"], "2026-02-10");
    assert_eq!(finde("sv_meldung", "Anmeldung Anna")["due_on"], "2026-02-12");
    let (_, k) = i.q(&t, &m, "payroll.calendar", json!({ "year": 2026 })).await;
    assert_eq!(
        k["fristen"].as_array().unwrap().len(),
        fristen
            .iter()
            .filter(|x| ["elstam", "beitragsnachweis", "lohnsteuer_anmeldung", "sv_meldung"]
                .contains(&x["meldungsart"].as_str().unwrap()))
            .count(),
        "{k}"
    );
    i.ende().await;
}

/// The occasions of kb lohn/meldungen-zur-sozialversicherung.md beyond start, end and turn of the
/// year: a change of Krankenkasse gives an Abmeldung (31) and an Anmeldung (11) split at the day
/// (§ 12 Abs. 1 DEÜV); a Minijob that becomes an employment above the limit gives an Ab- and an
/// Anmeldung within six weeks (§ 8 Abs. 3 DEÜV); the Sofortmeldung of a branch with the duty, the
/// exemption of a Minijob from the pension insurance (six weeks from receipt), the UV-Jahresmeldung
/// and the Lohnnachweis (16 February) are prepared; equal months propose a Dauer-Beitragsnachweis.
/// The checklist records its steps and lands the numbers in the settings; the unsupported cases
/// are one list.
#[tokio::test]
async fn slow_sv_occasions_checklist_and_unsupported() {
    let i = start("2026-05-20T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (_, anna) = muster(&i, &t, &m).await;
    i.ok(
        &t,
        &m,
        "payroll.set_settings",
        json!({ "valid_from": "2026-01-02", "settings": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat",
                 "sofortmeldung_branch": true, "uv_unternehmensnummer": "123456789012345" } }),
    )
    .await;
    let kk2 = i
        .ok(
            &t,
            &m,
            "krankenkasse.create",
            json!({ "valid_from": "2026-01-01", "name": "Zweite Krankenkasse", "betriebsnummer": "00000002",
                    "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50" }),
        )
        .await;
    let (_, l) = i.q(&t, &m, "employee.list", json!({})).await;
    let mut anna_stand = l["employee"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["employee_id"] == anna.as_str())
        .unwrap_or_else(|| panic!("{l}"))["staende"][0]["stand"]
        .clone();
    let mini = json!({ "kind": "minijob", "start": "2026-01-01", "arbeitslohn": "500.00",
        "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-01-01", "von_rv_befreit": true,
        "rv_exemption_received_on": "2026-01-10",
        "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": false } });
    let aus = i
        .ok(
            &t,
            &m,
            "employee.create",
            json!({ "name": "Aushilfe", "valid_from": "2026-01-01", "stand": mini }),
        )
        .await;
    let kurz = i
        .ok(&t, &m, "employee.create", json!({ "name": "Kurz", "valid_from": "2026-01-01", "stand": {
            "kind": "angestellte", "start": "2026-01-01", "arbeitslohn": "3000.00",
            "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-01-01",
            "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true, "zusatzbeitragssatz": "0" },
            "krankenkasse_id": anna_stand["krankenkasse_id"] } }))
        .await;
    i.ok(
        &t,
        &m,
        "employee.record_departure",
        json!({ "employee_id": kurz["employee_id"], "end": "2026-02-28" }),
    )
    .await;
    anna_stand["krankenkasse_id"] = kk2["krankenkasse_id"].clone();
    i.ok(
        &t,
        &m,
        "employee.update",
        json!({ "employee_id": anna, "valid_from": "2026-04-01", "stand": anna_stand }),
    )
    .await;
    let mut angestellt = mini.clone();
    angestellt["kind"] = json!("angestellte");
    angestellt["arbeitslohn"] = json!("2500.00");
    angestellt["von_rv_befreit"] = json!(false);
    angestellt["sv"]["arbeitslosenversicherung"] = json!(true);
    angestellt["krankenkasse_id"] = kk2["krankenkasse_id"].clone();
    i.ok(
        &t,
        &m,
        "employee.update",
        json!({ "employee_id": aus["employee_id"], "valid_from": "2026-05-01", "stand": angestellt }),
    )
    .await;
    for (mo, tag) in [
        ("2026-01", "2026-01-30"),
        ("2026-02", "2026-02-27"),
        ("2026-03", "2026-03-31"),
        ("2026-04", "2026-04-30"),
    ] {
        i.ok(
            &t,
            &m,
            "payroll_run.finalize",
            json!({ "month": mo, "lohnzahlung": tag }),
        )
        .await;
    }
    let (s, l) = i.q(&t, &m, "sv_meldung.list", json!({ "year": 2026 })).await;
    assert_eq!(s, 200, "{l}");
    let ms = l["meldungen"].as_array().unwrap();
    let mel = |k: &str| {
        ms.iter()
            .find(|x| x["schluessel"].as_str().unwrap().starts_with(k))
            .unwrap_or_else(|| panic!("{k}: {l}"))
    };
    let wert = |x: &Value, f: &str| {
        x["felder"]
            .as_array()
            .unwrap()
            .iter()
            .find(|y| y["feld"] == f)
            .map(|y| y["wert"].clone())
            .unwrap_or(Value::Null)
    };
    let ab = mel(&format!("ab-{anna}-2026-03-31"));
    assert_eq!(
        (wert(ab, "Abgabegrund"), wert(ab, "Beitragspflichtiges Arbeitsentgelt")),
        (json!("31"), json!("15000")),
        "{ab}"
    );
    assert_eq!(wert(ab, "Einzugsstelle"), "Muster-Krankenkasse");
    // § 12 Abs. 4, § 6 DEÜV: with the first run after the change (April, paid 30.04.), at the latest
    // six weeks after it (13.05.).
    assert_eq!(ab["frist"], "2026-04-30", "{ab}");
    let an = mel(&format!("an-{anna}-2026-04-01"));
    assert_eq!(
        (wert(an, "Abgabegrund"), wert(an, "Einzugsstelle")),
        (json!("11"), json!("Zweite Krankenkasse")),
        "{an}"
    );
    let id = aus["employee_id"].as_str().unwrap();
    let ab = mel(&format!("ab-{id}-2026-04-30"));
    let an = mel(&format!("an-{id}-2026-05-01"));
    assert_eq!(
        (ab["frist"].as_str(), an["frist"].as_str()),
        (Some("2026-06-12"), Some("2026-06-12")),
        "{ab} {an}"
    );
    // Minijob-Zentrale to Krankenkasse: 31 and 11 (case lohn-meld-007).
    assert_eq!(
        (wert(ab, "Abgabegrund"), wert(an, "Abgabegrund")),
        (json!("31"), json!("11")),
        "{ab} {an}"
    );
    assert_eq!(mel(&format!("rvb-{id}"))["frist"], "2026-02-21");
    assert_eq!(mel(&format!("so-{anna}"))["frist"], "2026-01-01");
    assert!(
        !ms.iter()
            .any(|x| x["schluessel"].as_str().unwrap().contains("so-")
                && x["title"].as_str().unwrap().contains("Martin")),
        "the Geschäftsführer without SV duty: {l}"
    );
    let kid = kurz["employee_id"].as_str().unwrap();
    let uv = mel(&format!("uv-2026-{kid}"));
    assert_eq!(
        (
            uv["frist"].as_str(),
            wert(uv, "Abgabegrund"),
            wert(uv, "Unternehmernummer")
        ),
        (Some("2027-02-16"), json!("92"), json!("123456789012345")),
        "{uv}"
    );
    assert_eq!(mel("ln-2026")["frist"], "2027-02-16");
    assert!(
        mel("bn-2026-02-00000001")["question"]
            .as_str()
            .unwrap()
            .contains("Dauer-Beitragsnachweis")
    );

    // Checklist: the steps with who and where; a number lands in the settings.
    let (_, c) = i.q(&t, &m, "payroll.checklist", json!({})).await;
    assert_eq!(
        c["steps"].as_array().unwrap().len(),
        5,
        "with the Statusfeststellung of the Geschäftsführer: {c}"
    );
    i.ok(
        &t,
        &m,
        "payroll.record_checklist_step",
        json!({ "step": "betriebsnummer", "done": true, "value": "12345678" }),
    )
    .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "payroll.record_checklist_step",
            json!({ "step": "betriebsnummer", "done": true, "value": "123" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let (_, c) = i.q(&t, &m, "payroll.checklist", json!({})).await;
    let st = c["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["step"] == "betriebsnummer")
        .unwrap();
    assert_eq!(
        (st["done"].as_bool(), st["value"].as_str()),
        (Some(true), Some("12345678")),
        "{c}"
    );
    let (_, e) = i.q(&t, &m, "payroll.settings", json!({})).await;
    assert!(e.to_string().contains("12345678"), "{e}");
    let (_, u) = i.q(&t, &m, "payroll.unsupported_cases", json!({})).await;
    let u = u["cases"].as_array().unwrap();
    assert!(
        u.iter().any(|x| x["kind"] == "case" && x["key"] == "teilmonat")
            && u.iter().any(|x| x["kind"] == "kennzahl" && x["key"] == "41"),
        "{u:?}"
    );
    i.ende().await;
}

/// The payroll seed (muster-gmbh-lohn): the twelve months of kb lohn/beispiel-muster-gmbh-lohn-2026.md
/// with their payments give the balances at the year end (Lohnsteuer of December open, 2,154.32;
/// soziale Sicherheit and net wages 0.00) and Anna's Lohnsteuerbescheinigung the year sums.
#[tokio::test]
async fn slow_payroll_seed_year_end() {
    let (i, vars) = seeded("2026-12-31T18:00:00Z", Some("muster-gmbh-lohn")).await;
    let m = vars["mandant"].clone();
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
    let saldo = |soll: decuma_core::Betrag, haben: decuma_core::Betrag| haben - soll;
    for (konto, erwartet) in [("3730", "2154.32"), ("3740", "0.00"), ("3720", "0.00")] {
        let s = saldo(
            summe(&i, &t, &m, konto, "soll").await,
            summe(&i, &t, &m, konto, "haben").await,
        );
        assert_eq!(s, erwartet.parse().unwrap(), "{konto}");
    }
    let (s, l) = i
        .q(
            &t,
            &m,
            "lohnsteuerbescheinigung.get",
            json!({ "employee_id": vars["anna"], "year": 2026 }),
        )
        .await;
    assert_eq!(s, 200, "{l}");
    assert!(
        l.to_string().contains("9388.92") || l.to_string().contains("9.388,92"),
        "{l}"
    );
    i.ende().await;
}

/// Firmenzahler of a berufsständische Versorgungseinrichtung (case lohn-konten-004): the employer
/// owes the whole contribution to the Versorgungswerk as one payment item, the person's share is
/// withheld from the net pay.
#[tokio::test]
async fn slow_versorgungswerk_firmenzahler_payment() {
    let i = start("2026-02-10T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (_gf, anna) = muster(&i, &t, &m).await;
    let (_, l) = i.q(&t, &m, "employee.list", json!({})).await;
    let mut s = l["employee"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["employee_id"] == anna)
        .unwrap()["staende"][0]["stand"]
        .clone();
    s["sv"]["rentenversicherung"] = json!(false);
    s["sv"]["berufsstaendisch"] = json!(true);
    s["sv"]["beitrag_versorgungseinrichtung"] = json!("930.00");
    s["sv"]["versorgungswerk_firmenzahler"] = json!(true);
    s["sv"]["versorgungswerk"] = json!("Versorgungswerk Beispiel");
    i.ok(
        &t,
        &m,
        "employee.update",
        json!({ "employee_id": anna, "valid_from": "2026-01-02", "stand": s }),
    )
    .await;
    let (_, v) = i.q(&t, &m, "payroll_run.preview", json!({ "month": "2026-01" })).await;
    let a = abrechnung(&v, 2);
    i.ok(
        &t,
        &m,
        "payroll_run.finalize",
        json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" }),
    )
    .await;
    let dec = |v: &Value| v.as_str().unwrap().parse::<rust_decimal::Decimal>().unwrap();
    assert_eq!(
        dec(&a["nettolohn"]) - dec(&a["auszahlung"]),
        rust_decimal::Decimal::new(46500, 2),
        "{a}"
    );
    let (_, z) = i.q(&t, &m, "payroll.payments", json!({ "month": "2026-01" })).await;
    let p = posten(&z, "versorgungswerk-Versorgungswerk Beispiel");
    assert_eq!(
        (dec(&p["amount"]), p["group"].as_str()),
        (rust_decimal::Decimal::new(930, 0), Some("beitraege")),
        "{p}"
    );
    i.ende().await;
}

/// A read never bypasses a right (attention.list): the Lohnsteuer-Anmeldung waiting for its
/// Freigabe is an item for the Inhaber and for a team member who sees payroll, and absent for one
/// without "Sieht Lohn", who still gets the rest of the list.
#[tokio::test]
async fn attention_shows_payroll_only_to_who_sees_it() {
    let i = start("2026-02-03T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    muster(&i, &t, &m).await;
    i.ok(
        &t,
        &m,
        "payroll_run.finalize",
        json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" }),
    )
    .await;
    let (ohne, mit) = (
        i.mitglied(&t, &m, "ohne.lohn@example.org", false).await.0,
        i.mitglied(&t, &m, "mit.lohn@example.org", true).await.0,
    );
    let lsta = |tk: String| {
        let (i, m) = (&i, m.clone());
        async move {
            let (s, a) = i.q(&tk, &m, "attention.list", json!({})).await;
            assert_eq!(s, 200, "{a}");
            a["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| x["next_command"].as_str().unwrap().starts_with("lohnsteuer_anmeldung."))
                .map(|x| {
                    (
                        x["kind"].as_str().unwrap().to_string(),
                        x["due_on"].as_str().unwrap().to_string(),
                    )
                })
                .collect::<Vec<_>>()
        }
    };
    let erwartet = vec![("release".to_string(), "2026-02-10".to_string())];
    assert_eq!(lsta(t.clone()).await, erwartet);
    assert_eq!(lsta(mit).await, erwartet);
    assert!(lsta(ohne).await.is_empty());
    i.ende().await;
}

/// The raw file route `GET /v1/files/{hash}` follows the same policy as every query: a foreign
/// Account and a revoked team member get 404, and a payroll document (Entgeltbescheinigung,
/// Lohnkonto) is absent for a member without "Sieht Lohn", by the route as by `file.get`.
#[tokio::test]
async fn file_route_follows_the_policy() {
    let i = start("2026-02-03T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    muster(&i, &t, &m).await;
    i.ok(
        &t,
        &m,
        "payroll_run.finalize",
        json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" }),
    )
    .await;
    let (_, d) = i.q(&t, &m, "payroll_document.list", json!({ "year": 2026 })).await;
    let lohn = d["documents"][0]["file"]["hash"].as_str().unwrap().to_string();
    let r = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Rechnung\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap();
    let beleg = r.json::<Value>().await.unwrap()["hash"].as_str().unwrap().to_string();
    let status = |tk: String, hash: String| {
        let (i, m) = (&i, m.clone());
        async move {
            i.http
                .get(format!("{}/v1/files/{hash}", i.url))
                .bearer_auth(tk)
                .header("decuma-mandant", m)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };
    let (ohne, zugriff) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    let fremd = i.konto("fremd@example.org").await;
    assert_eq!(status(t.clone(), lohn.clone()).await, 200);
    assert_eq!(status(ohne.clone(), beleg.clone()).await, 200);
    assert_eq!(
        status(ohne.clone(), lohn.clone()).await,
        404,
        "payroll without Sieht Lohn"
    );
    assert_eq!(i.q(&ohne, &m, "file.get", json!({ "hash": lohn })).await.0, 404);
    assert_eq!(status(fremd, beleg.clone()).await, 404, "foreign Account");
    // The ZIP of every Beleg holds payroll: a member with "Sieht Lohn" makes the reference.
    let (mit, zugriff_mit) = i.mitglied(&t, &m, "mit.lohn@example.org", true).await;
    let zip = i.ok(&mit, &m, "beleg.export_zip", json!({})).await;
    let zip = zip["download_url"]
        .as_str()
        .unwrap()
        .trim_start_matches("/v1/files/")
        .to_string();
    // A replay hands out the stored result only with today's rights (ADR 0054): with "Sieht Lohn",
    // not once it is taken away, not after the revocation.
    let replay = || {
        let r = i
            .http
            .post(format!("{}/v1/commands/beleg.export_zip", i.url))
            .bearer_auth(&mit)
            .header("decuma-mandant", &m)
            .header("idempotency-key", "zip-1")
            .json(&json!({ "payload": {} }));
        async move {
            let r = r.send().await.unwrap();
            let s = r.status().as_u16();
            (s, r.json::<Value>().await.unwrap().get("download_url").is_some())
        }
    };
    assert_eq!(replay().await, (200, true));
    assert_eq!(replay().await, (200, true), "the first result");
    let ohne_lohn = json!({ "access_id": zugriff_mit, "permissions": { "verwalten": true, "lohn": false } });
    i.ok(&t, &m, "access.set_permissions", ohne_lohn).await;
    assert_eq!(replay().await, (403, false), "payroll taken away");
    i.ok(&t, &m, "access.revoke", json!({ "access_id": zugriff })).await;
    i.ok(&t, &m, "access.revoke", json!({ "access_id": zugriff_mit })).await;
    assert_eq!(replay().await, (404, false), "revoked");
    assert_eq!(status(ohne, beleg).await, 404, "revoked member");
    assert_eq!(status(mit, zip).await, 404, "a reference made before the revocation");
    i.ende().await;
}

/// Payroll lines of the bank statement stay with "Sieht Lohn": a member without it and a key of that
/// member find none in the search of Bankumsätze, by name, remittance text, amount or day. The
/// warning of a Buchung by hand with the amount and day of an open Bankumsatz is kept in the
/// Command-Log: it is never given for a payroll line, whoever books, and read there (history.get)
/// it names nothing of a line that became payroll afterwards.
#[tokio::test]
async fn slow_payroll_bank_lines_in_search_and_logged_warnings() {
    let (i, vars) = seeded("2026-12-31T18:00:00Z", Some("muster-gmbh-lohn")).await;
    let m = vars["mandant"].clone();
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
    let (ohne, _) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    decuma_server::zweiter_faktor_einschalten(&i.app, &ohne, PASSWORT)
        .await
        .unwrap();
    let k = i
        .ok(
            &ohne,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await;
    let schluessel = k["token"].as_str().unwrap().to_string();
    let pool = decuma_store::connect_with(i.db.admin.clone()).await.unwrap();
    // A line to the stored account of an employee, not yet assigned: payroll already.
    let (offen, tag, betrag, zweck): (String, String, String, String) = sqlx::query_as(
        "select u.id::text, u.buchungstag::text, abs(u.betrag)::text, u.verwendungszweck from bankumsatz u
         where u.name = 'Anna Beispiel' and not exists (select 1 from zuordnung z where z.umsatz_id = u.id)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // A line like it, of an account nobody has stored yet: no payroll.
    let spaeter: String = sqlx::query_scalar(
        "insert into bankumsatz select (jsonb_populate_record(u, jsonb_build_object('id', gen_random_uuid(),
             'kennung', '\\x' || repeat('ab', 32), 'position', 900, 'name', 'Clara Zuvor', 'iban', 'KONTO-CLARA',
             'verwendungszweck', 'Vorauszahlung Clara', 'betrag', -123.45))).*
         from bankumsatz u where u.id = $1::uuid returning id::text",
    )
    .bind(&offen)
    .fetch_one(&pool)
    .await
    .unwrap();

    let d: Vec<&str> = tag.split('-').collect();
    let (deutsch, komma) = (format!("{}.{}.{}", d[2], d[1], d[0]), betrag.replace('.', ","));
    for text in ["Anna Beispiel", &zweck, &komma, &deutsch] {
        for (wer, sieht) in [(&t, true), (&ohne, false), (&schluessel, false)] {
            let p = json!({ "text": text, "kind": "bank_transaction", "je_art": 100 });
            let (s, r) = i.q(wer, &m, "search", p).await;
            assert_eq!((s, r.to_string().contains(&offen)), (200, sieht), "{text}: {r}");
        }
    }
    // A credit of the same name on another account: a payment without an invoice on the hidden line is
    // offered as refundable only to who sees payroll.
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": offen, "erfassung": { "eigenbeleg": { "rationale": "x", "empfaenger": "y", "zweck": "z" },
            "belegdaten": { "belegdatum": tag, "rows": [{ "category": "bankgebuehren", "brutto": betrag }] } } }),
    )
    .await;
    let credit: String = sqlx::query_scalar(
        "insert into bankumsatz select (jsonb_populate_record(u, jsonb_build_object('id', gen_random_uuid(),
             'kennung', '\\x' || repeat('ef', 32), 'position', 902, 'name', 'Anna Beispiel', 'iban', 'KONTO-FREMD',
             'verwendungszweck', 'Gutschrift', 'betrag', 1.00))).*
         from bankumsatz u where u.id = $1::uuid returning id::text",
    )
    .bind(&offen)
    .fetch_one(&pool)
    .await
    .unwrap();
    for (wer, sieht) in [(&t, true), (&ohne, false), (&schluessel, false)] {
        let (s, g) = i
            .q(
                wer,
                &m,
                "bank_transaction.get",
                json!({ "bank_transaction_id": credit }),
            )
            .await;
        assert_eq!((s, g["refundable"].to_string().contains(&offen)), (200, sieht), "{g}");
    }
    // By the IBAN of the employee's account and the bank's reference: no hit, and none counted.
    sqlx::query(
        "insert into bankumsatz select (jsonb_populate_record(u, jsonb_build_object('id', gen_random_uuid(),
             'kennung', '\\x' || repeat('cd', 32), 'position', 901, 'bankreferenz', 'REF-LOHN-4711'))).*
         from bankumsatz u where u.id = $1::uuid",
    )
    .bind(&offen)
    .execute(&pool)
    .await
    .unwrap();
    let iban: String = sqlx::query_scalar("select iban from bankumsatz where id = $1::uuid")
        .bind(&offen)
        .fetch_one(&pool)
        .await
        .unwrap();
    for text in [iban.as_str(), "REF-LOHN-4711"] {
        for (wer, sieht) in [(&t, true), (&ohne, false), (&schluessel, false)] {
            let p = json!({ "text": text, "kind": "bank_transaction" });
            let (s, r) = i.q(wer, &m, "search", p).await;
            let groups = r["groups"].as_array().unwrap();
            let n: i64 = groups.iter().map(|g| g["count"].as_i64().unwrap()).sum();
            assert!(s == 200 && (n > 0) == sieht, "{text}: {n} {r}");
        }
    }
    // Wages that came back from that account: a credit is payroll as a debit is, as the export has it.
    let zurueck: String = sqlx::query_scalar(
        "insert into bankumsatz select (jsonb_populate_record(u, jsonb_build_object('id', gen_random_uuid(),
             'kennung', '\\x' || repeat('fa', 32), 'position', 909, 'verwendungszweck', 'Lohn zurück Anna', 'betrag', 77.70))).*
         from bankumsatz u where u.id = $1::uuid returning id::text",
    )
    .bind(&offen)
    .fetch_one(&pool)
    .await
    .unwrap();
    for (wer, sieht) in [(&t, true), (&ohne, false), (&schluessel, false)] {
        let (_, l) = i.q(wer, &m, "bank_transaction.list", json!({ "per_page": 500 })).await;
        assert!(l.to_string().contains(&zurueck), "the line stays");
        assert_eq!(l.to_string().contains("Lohn zurück Anna"), sieht);
    }
    // An open Rückfrage on the case of a payroll line: named in the rows of who sees payroll, null on
    // the neutral row of who does not; its case is not found.
    let (umsatz, fall): (String, String) =
        sqlx::query_as("select umsatz_id::text, vorgang_id::text from bankumsatz_vorgang limit 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    let frage: String = sqlx::query_scalar(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am)
         select mandant_id, gen_random_uuid(), vorgang_id, 'bankumsatz_ohne_beleg', '[\"beleg_folgt\", \"kein_beleg\"]', 'offen', '2000-01-01'
         from bankumsatz_vorgang where vorgang_id = $1::uuid returning id::text",
    )
    .bind(&fall)
    .fetch_one(&pool)
    .await
    .unwrap();
    for (wer, sieht) in [(&t, true), (&ohne, false), (&schluessel, false)] {
        let liste = json!({ "per_page": 500 });
        let row = |v: &Value, k: &str, id: &str| {
            let rows = v["rows"].as_array().unwrap();
            rows.iter().find(|z| z[k] == id).cloned()
        };
        let (_, l) = i.q(wer, &m, "bank_transaction.list", liste.clone()).await;
        let z = row(&l, "bank_transaction_id", &umsatz).expect("the line stays as a neutral row");
        let id = z["question"]["question_id"].as_str();
        assert_eq!(id, sieht.then_some(frage.as_str()), "{z}");
        assert!(sieht || z["question"].is_null(), "{z}");
        let (_, l) = i.q(wer, &m, "inbox.list", liste).await;
        let z = row(&l, "case_id", &fall);
        let id = z.as_ref().and_then(|z| z["question"]["question_id"].as_str());
        assert_eq!(id, sieht.then_some(frage.as_str()), "{z:?}");
        assert!(sieht || !l.to_string().contains(&frage), "{l}");
        let (s, v) = i.q(wer, &m, "case.get", json!({ "case_id": fall })).await;
        let gestellt = v["questions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|q| q["question_id"] == frage.as_str() && q["command"] == "bank_transaction.clarify");
        assert_eq!((s, gestellt), (if sieht { 200 } else { 404 }, sieht), "{v}");
    }
    let code = "open_bank_transaction_same_amount";
    // In a dry run too: silent for a payroll line, said for the other one.
    for wer in [&t, &ohne, &schluessel] {
        for (summe, warnt) in [(betrag.as_str(), false), ("123.45", true)] {
            let zeilen = json!([{ "konto": "6855", "side": "debit", "amount": summe },
                                { "konto": "1800", "side": "credit", "amount": summe }]);
            let eigen = json!({ "rationale": "Synthetisch", "empfaenger": "Bank", "zweck": "Entgelt" });
            let p = json!({ "date": tag, "text": "Entgelt", "rows": zeilen, "eigenbeleg": eigen });
            let r = i
                .http
                .post(format!("{}/v1/commands/buchung.post", i.url))
                .bearer_auth(wer)
                .header("decuma-mandant", &m)
                .json(&json!({ "dry_run": true, "rationale": "Probe", "payload": p }))
                .send()
                .await
                .unwrap();
            let r: Value = r.json().await.unwrap();
            assert_eq!(r["result"], "ausfuehrbar", "{r}");
            assert_eq!(r.to_string().contains(code), warnt, "{summe}: {r}");
        }
    }
    let hand = |wer: String, betrag: String| {
        let (i, m, tag) = (&i, &m, tag.clone());
        async move {
            let zeilen = json!([{ "konto": "6855", "side": "debit", "amount": betrag },
                                { "konto": "1800", "side": "credit", "amount": betrag }]);
            let eigen = json!({ "rationale": "Synthetisch", "empfaenger": "Bank", "zweck": "Entgelt" });
            let p = json!({ "date": tag, "text": "Entgelt", "rows": zeilen, "eigenbeleg": eigen });
            i.ok(&wer, m, "buchung.post", p).await
        }
    };
    // Never for a payroll line, whoever books; each Buchung is taken back, so the next one is alike.
    for wer in [&t, &ohne, &schluessel] {
        let r = hand(wer.clone(), betrag.clone()).await;
        assert!(!r.to_string().contains(code), "{r}");
        i.ok(wer, &m, "buchung.storno", json!({ "buchung_id": r["buchung_id"] }))
            .await;
    }
    // The other line warns, the Inhaber too; then its account is stored for an employee.
    let r = hand(t.clone(), "123.45".into()).await;
    assert!(r.to_string().contains(code) && r.to_string().contains(&deutsch), "{r}");
    sqlx::query(
        "insert into arbeitnehmer_bankverbindung (mandant_id, id, arbeitnehmer_id, iban, actor, angelegt_am)
         select mandant_id, gen_random_uuid(), arbeitnehmer_id, 'KONTO-CLARA', actor, angelegt_am
         from arbeitnehmer_bankverbindung limit 1",
    )
    .execute(&pool)
    .await
    .unwrap();
    let seq: i64 = sqlx::query_scalar(
        "select seq from command_log where mandant_id = $1::uuid and command = 'buchung.post' order by seq desc limit 1",
    )
    .bind(&m)
    .fetch_one(&pool)
    .await
    .unwrap();
    for wer in [&ohne, &schluessel] {
        let (s, r) = i.q(wer, &m, "history.get", json!({ "seq": seq })).await;
        let text = r.to_string();
        assert!(s == 200 && text.contains(code), "the logged warning is read: {s} {r}");
        for geheim in ["Clara", "KONTO-CLARA", spaeter.as_str()] {
            assert!(!text.contains(geheim), "{geheim}: {r}");
        }
        let (_, r) = i.q(wer, &m, "history.list", json!({ "per_page": 200 })).await;
        assert!(!r.to_string().contains("Clara"), "{r}");
    }
    i.ende().await;
}

/// "Sieht Lohn" in every read (ADR 0040), on the payroll seed: a team member without the right
/// gets no payroll row (the Buchungen of a run, the payroll payments and their Stornos, the
/// payroll Eigenbeleg, an employee's name) from any query, while the aggregates (Salden, reports)
/// stay complete, equal to the Inhaber's; the Inhaber reads the payroll rows. A DATEV or audit file of
/// a period with payroll is refused (the ZIPs: `export_without_payroll_holds_no_payroll`).
#[tokio::test]
async fn slow_payroll_rows_only_with_sieht_lohn() {
    let (i, vars) = seeded("2026-12-31T18:00:00Z", Some("muster-gmbh-lohn")).await;
    let m = vars["mandant"].clone();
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
    let (ohne, _) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    // An API-Schlüssel of that member acts within the member's rights.
    decuma_server::zweiter_faktor_einschalten(&i.app, &ohne, PASSWORT)
        .await
        .unwrap();
    let k = i
        .ok(
            &ohne,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write", "administration"] }),
        )
        .await;
    let schluessel = k["token"].as_str().unwrap().to_string();
    // What is payroll, read from the database itself: ids of the Buchungen (runs, payments, their
    // Stornos and Korrekturen, transitively) and of the Eigenbelege of the runs, and the names of
    // the persons employed. The seed holds a payment taken back, one recorded against a bank line
    // and a corrected payment Buchung.
    let pool = decuma_store::connect_with(i.db.admin.clone()).await.unwrap();
    let ids: Vec<String> = sqlx::query_scalar(
        "with recursive l(id) as (select unnest(buchungen) from lohnlauf union select buchung_id from lohn_zahlung
           union select b.id from buchung b join l on b.storno_von = l.id or b.korrektur_von = l.id)
         select id::text from l union select beleg_id::text from lohnlauf",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let lohn_buchung: String = sqlx::query_scalar("select unnest(buchungen)::text from lohnlauf limit 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let lohn_beleg: String = sqlx::query_scalar("select beleg_id::text from lohnlauf limit 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (storno, korrektur, umsatz, fall): (String, String, String, String) = sqlx::query_as(
        "select (select s.id::text from buchung s join lohn_zahlung z on z.buchung_id = s.storno_von limit 1),
                (select k.id::text from buchung k where k.korrektur_von is not null limit 1),
                (select o.umsatz_id::text from zuordnung o join lohn_zahlung z on z.buchung_id = o.buchung_id limit 1),
                (select v.vorgang_id::text from bankumsatz_vorgang v limit 1)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(ids.contains(&storno) && ids.contains(&korrektur), "the seed holds both");
    // A line to the stored account of an employee, not yet assigned: payroll already.
    let offen: String = sqlx::query_scalar(
        "select u.id::text from bankumsatz u where u.name = 'Anna Beispiel'
           and not exists (select 1 from zuordnung z where z.umsatz_id = u.id)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // An open Rückfrage on the case of a payroll line.
    let frage: String = sqlx::query_scalar(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am)
         select mandant_id, gen_random_uuid(), vorgang_id, 'bankumsatz_ohne_beleg', '[\"beleg_folgt\", \"kein_beleg\"]', 'offen', now()
         from bankumsatz_vorgang where vorgang_id = $1::uuid returning id::text",
    )
    .bind(&fall)
    .fetch_one(&pool)
    .await
    .unwrap();
    let laeufe: Vec<String> = sqlx::query_scalar("select lohnzahlung::text from lohnlauf")
        .fetch_all(&pool)
        .await
        .unwrap();
    let mut geheim = ids;
    geheim.push(frage.clone());
    // The names of the persons and the text of a run's Buchung ("Löhne und Gehälter" alone is
    // also the name of a Konto, which the reports show).
    geheim.extend(["Martin Muster", "Anna Beispiel", "Löhne und Gehälter 2026"].map(String::from));
    let leak = |v: &Value| {
        let s = v.to_string();
        geheim.iter().find(|g| s.contains(g.as_str())).cloned()
    };
    // Rows: the Inhaber reads payroll rows, the member gets the rest without them. Gone: the
    // member gets not_found. Same: an aggregate, equal for both. Clean: no payroll row for the
    // member. Refused: a file never made in part, refused without the right. Write: a Command naming a
    // payroll row, not_found for the member (run last: on a red run it changes the books).
    #[derive(Debug, PartialEq)]
    enum E {
        Rows,
        Gone,
        Same,
        Clean,
        Refused,
        Write,
    }
    use E::*;
    let liste = json!({ "per_page": 200 });
    let jahr = json!({ "year": 2026 });
    let zeitraum = json!({ "von": "2026-01-01", "bis": "2026-12-31" });
    let faelle: Vec<(&str, Value, E)> = vec![
        ("journal.list", liste.clone(), Rows),
        ("konto.ledger_sheet", json!({ "konto": "1800" }), Rows),
        ("beleg.list", liste.clone(), Rows),
        ("history.list", liste.clone(), Rows),
        ("event.poll", json!({ "count": 500 }), Rows),
        ("attention.list", json!({}), Rows),
        ("frist.list", jahr.clone(), Rows),
        ("search", json!({ "text": "Lohn" }), Rows),
        ("search", json!({ "text": "Anna" }), Rows),
        ("buchung.get", json!({ "buchung_id": lohn_buchung }), Gone),
        ("beleg.get", json!({ "beleg_id": lohn_beleg }), Gone),
        ("report.trial_balance", json!({}), Same),
        ("report.bwa", json!({}), Same),
        ("report.profit_and_loss", json!({}), Same),
        ("report.balance_sheet", json!({}), Same),
        ("report.overview", json!({}), Same),
        ("report.cost_centers", json!({}), Same),
        ("chart_of_accounts.get", json!({}), Same),
        ("year.balance_carryforward", jahr.clone(), Same),
        ("tax_payment.plan", jahr.clone(), Same),
        ("closing.workbook", jahr.clone(), Same),
        ("report.liquidity", json!({}), Clean),
        ("inbox.list", liste.clone(), Clean),
        ("open_item.list", liste.clone(), Clean),
        ("bank_transaction.list", liste.clone(), Rows),
        ("bank_transaction.get", json!({ "bank_transaction_id": umsatz }), Rows),
        ("bank_transaction.get", json!({ "bank_transaction_id": offen }), Rows),
        ("buchung.get", json!({ "buchung_id": storno }), Gone),
        ("case.get", json!({ "case_id": fall }), Gone),
        ("buchung.get", json!({ "buchung_id": korrektur }), Gone),
        ("event.list", liste.clone(), Clean),
        ("notification.list", liste.clone(), Clean),
        ("confirmation.list", liste.clone(), Clean),
        ("automation.list", json!({}), Clean),
        ("closing.proposals", jahr.clone(), Clean),
        ("tax_payment.outlook", jahr.clone(), Clean),
        ("obligation.calendar", jahr.clone(), Clean),
        ("filing.list", liste.clone(), Clean),
        ("filing.get", json!({ "meldung": "ustva-2026-12" }), Rows),
        ("mandant.readiness", json!({}), Clean),
        ("business_partner.list", liste.clone(), Clean),
        ("incoming_invoice.list", liste.clone(), Clean),
        ("recurring_expense.list", liste.clone(), Clean),
        ("datev.export", zeitraum.clone(), Refused),
        ("check.export", zeitraum.clone(), Refused),
        ("buchung.storno", json!({ "buchung_id": lohn_buchung }), Write),
        (
            "buchung.correct",
            json!({ "buchung_id": korrektur, "neu": { "buchung": {} } }),
            Write,
        ),
        (
            "bank_transaction.assign",
            json!({ "bank_transaction_id": umsatz, "posten": [] }),
            Write,
        ),
        ("beleg.assign", json!({ "beleg_id": lohn_beleg }), Write),
        (
            "bank_transaction.clarify",
            json!({ "bank_transaction_id": offen, "answer": "beleg_folgt" }),
            Write,
        ),
        (
            "question.answer",
            json!({ "question_id": frage, "answer": "kein_beleg" }),
            Write,
        ),
        ("question.withdraw", json!({ "question_id": frage }), Write),
    ];
    // Every case is checked; the failures are listed together.
    let mut fehler: Vec<String> = vec![];
    for (name, p, e) in &faelle {
        let route = if matches!(e, Refused | Write) {
            "commands"
        } else {
            "queries"
        };
        let path = format!("/v1/{route}/{name}");
        let fall = format!("{name} {p} {e:?}");
        let mut pruefe = |ok: bool, was: String| {
            if !ok {
                fehler.push(format!("{fall}: {was}"));
            }
        };
        if *e == Write {
            for wer in [&ohne, &schluessel] {
                let (so, vo) = i.post(&path, Some(wer), Some(&m), p.clone()).await;
                pruefe(
                    (so, vo["code"].as_str()) == (404, Some("not_found")),
                    format!("not_found for the member and their key, got {so} {vo}"),
                );
            }
            continue;
        }
        let (si, vi) = i.post(&path, Some(&t), Some(&m), p.clone()).await;
        let (so, vo) = i.post(&path, Some(&ohne), Some(&m), p.clone()).await;
        // The key reads what its member reads (a notification is a person's).
        let (sk, vk) = i.post(&path, Some(&schluessel), Some(&m), p.clone()).await;
        pruefe(
            (sk == so || *name == "notification.list") && leak(&vk).is_none(),
            format!("the key of the member: {sk} {:?}", leak(&vk)),
        );
        match e {
            Refused => {
                pruefe(
                    si != 403 && so == 403,
                    format!("refused for the member only, got {si} {so}"),
                );
                continue;
            }
            Gone => pruefe(so == 404, format!("not_found for the member, got {so}")),
            _ => pruefe(
                (si, so) == (200, 200),
                format!("200 for both, got {si} {so}: {vi} {vo}"),
            ),
        }
        match e {
            Rows | Gone => pruefe(leak(&vi).is_some(), "the Inhaber reads payroll rows".into()),
            Same => pruefe(vi == vo, "aggregates stay complete".into()),
            _ => {}
        }
        pruefe(
            leak(&vo).is_none(),
            format!("payroll row without Sieht Lohn: {:?}", leak(&vo)),
        );
    }
    assert!(fehler.is_empty(), "{}", fehler.join("\n"));
    // A bank document linked to a payroll payment carries no amount of it in the search.
    let bank: i64 = sqlx::query_scalar(
        "select y.nummer from beleg y join buchung_beleg x on x.beleg_id = y.id
         join lohn_zahlung z on z.buchung_id = x.buchung_id
         where exists (select 1 from bankumsatz u where u.beleg_id = y.id) limit 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for (wer, sieht) in [(&t, true), (&ohne, false), (&schluessel, false)] {
        let p = json!({ "text": bank.to_string(), "kind": "beleg" });
        let (_, r) = i.q(wer, &m, "search", p).await;
        assert_eq!(r["groups"][0]["hits"][0]["amount"].is_string(), sieht, "{r}");
    }
    // A Beleg filed with a payroll Buchung only is payroll; filed with another one too it stays in the
    // list with the amount of that one.
    let zettel: String = sqlx::query_scalar(
        "with b as (
           insert into beleg (mandant_id, id, nummer, identitaet, seiten, ersetzt, eingang_am)
           select mandant_id, gen_random_uuid(), 9001, sha256('zettel'), '{}', '{}', now() from lohnlauf limit 1 returning mandant_id, id)
         insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am)
         select b.mandant_id, (select z.buchung_id from lohn_zahlung z
             where not exists (select 1 from buchung s where s.storno_von = z.buchung_id) limit 1), b.id, now()
         from b returning beleg_id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    for mit_anderer in [false, true] {
        if mit_anderer {
            sqlx::query(
                "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am)
                 select mandant_id, id, $1::uuid, now() from buchung where text = 'Einzahlung Stammkapital'",
            )
            .bind(&zettel)
            .execute(&pool)
            .await
            .unwrap();
        }
        for (wer, sieht) in [(&t, true), (&ohne, false)] {
            let (_, v) = i.q(wer, &m, "beleg.list", liste.clone()).await;
            let rows = v["rows"].as_array().unwrap();
            let z = rows.iter().find(|z| z["beleg_id"] == zettel.as_str());
            assert_eq!(z.is_some(), sieht || mit_anderer, "{z:?}");
            if let Some(z) = z.filter(|_| !sieht) {
                assert_eq!(z["amount_posted"], "25000.00", "{z}");
            }
        }
    }
    // The account sheet keeps the balance of the books: payroll as neutral lines.
    let blatt = |tk: String| {
        let (i, m) = (&i, m.clone());
        async move { i.q(&tk, &m, "konto.ledger_sheet", json!({ "konto": "1800" })).await.1 }
    };
    let (bi, bo) = (blatt(t.clone()).await, blatt(ohne.clone()).await);
    assert_eq!(bi["closing_balance"], bo["closing_balance"], "{bo}");
    let neutral: Vec<&Value> = bo["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["buchung_id"].is_null())
        .collect();
    assert!(neutral.iter().any(|z| z["text"] == "Lohn 2026-01"), "{bo}");
    // One line per payroll month and kind, on the payment day of the month's run: no person's
    // payment stands alone on its own day.
    for z in &neutral {
        assert!(laeufe.iter().any(|d| z["date"] == d.as_str()), "{z}");
    }
    let (_, l) = i.q(&ohne, &m, "report.liquidity", json!({})).await;
    assert!(l.to_string().contains("Lohn 2026-12"), "{l}");
    // A webhook acts within the rights of its creator: the member's webhook gets no Event of a
    // payroll Buchung, and still those of the rest of the books.
    // The member creates it through the executor with a resolver that names a local receiver.
    let sink = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = sink.local_addr().unwrap().port();
    let empfaenger = axum::Router::new().fallback(|| async { axum::http::StatusCode::OK });
    tokio::spawn(async move { axum::serve(sink, empfaenger).await.unwrap() });
    let mut hook = i.app.clone();
    let netz = decuma_arbeit::webhook::Netz {
        erlaubt: decuma_arbeit::webhook::netze_lesen("127.0.0.1/32").unwrap(),
        aufloesen: std::sync::Arc::new(|_, port| {
            Box::pin(async move { Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))]) })
        }),
    };
    hook.exec.services = std::sync::Arc::new((*hook.exec.services).clone().with(netz));
    let mitglied: decuma_core::Uuid =
        sqlx::query_scalar("select account_id from account where email = 'ohne.lohn@example.org'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let w = hook
        .exec
        .execute(decuma_commands::Call {
            actor: decuma_commands::Actor::Human {
                account_id: decuma_core::AccountId(mitglied),
            },
            session: None,
            address: None,
            sprache: decuma_commands::Sprache::De,
            target: decuma_commands::Target::Mandant(decuma_core::MandantId(m.parse().unwrap())),
            name: "webhook.create".into(),
            payload: json!({ "url": format!("http://hook.test:{port}/h"), "events": ["buchung.posted"] }),
            idempotency_key: None,
            begruendung: None,
            origin: None,
        })
        .await
        .unwrap();
    // A webhook the Inhaber created and the member changed acts with the lesser rights of both.
    let inhaberin: decuma_core::Uuid =
        sqlx::query_scalar("select account_id from account where email = 'erika.muster@example.com'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let als = |account: decuma_core::Uuid, name: &str, payload: Value| decuma_commands::Call {
        actor: decuma_commands::Actor::Human {
            account_id: decuma_core::AccountId(account),
        },
        session: None,
        address: None,
        sprache: decuma_commands::Sprache::De,
        target: decuma_commands::Target::Mandant(decuma_core::MandantId(m.parse().unwrap())),
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    };
    let url = format!("http://hook.test:{port}/h");
    let geteilt = hook
        .exec
        .execute(als(
            inhaberin,
            "webhook.create",
            json!({ "url": url, "events": ["buchung.posted"] }),
        ))
        .await
        .unwrap();
    hook.exec
        .execute(als(
            mitglied,
            "webhook.update",
            json!({ "webhook_id": geteilt["webhook_id"], "events": ["buchung.posted", "beleg.reading_outcome"] }),
        ))
        .await
        .unwrap();
    // Only what it delivers and where makes an editor a co-owner, not its description.
    let nur_text = hook
        .exec
        .execute(als(
            inhaberin,
            "webhook.create",
            json!({ "url": url, "events": ["buchung.posted", "beleg.reading_outcome"] }),
        ))
        .await
        .unwrap();
    hook.exec
        .execute(als(
            mitglied,
            "webhook.update",
            json!({ "webhook_id": nur_text["webhook_id"], "description": "geändert" }),
        ))
        .await
        .unwrap();
    // A webhook whose creation is not in the Command-Log is filtered as for a caller without
    // "Sieht Lohn" (protective).
    let ohne_log = decuma_core::Uuid::new_v4();
    sqlx::query(
        "insert into webhook (mandant_id, id, url, ereignisse, erstellt_am)
         values ($1::uuid, $2, $3, array['buchung.posted'], now())",
    )
    .bind(&m)
    .bind(ohne_log)
    .bind(format!("http://hook.test:{port}/h"))
    .execute(&pool)
    .await
    .unwrap();
    // What the reading of a bank statement reported is payroll too.
    sqlx::query(
        "with b as (
           insert into beleg (mandant_id, id, nummer, identitaet, seiten, ersetzt, eingang_am)
           select $1::uuid, gen_random_uuid(), 900, sha256('auszug'), '{}', '{}', now() returning mandant_id, id),
         d as (
           insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder)
           select mandant_id, gen_random_uuid(), id, 'port', '{}', now(), '{\"belegart\": {\"wert\": \"kontoauszug\", \"zustand\": \"gelesen\"}}' from b)
         insert into event (mandant_id, seq, id, type, payload, at, log_seq)
         select b.mandant_id, (select max(seq) + 1 from event where mandant_id = $1::uuid), gen_random_uuid(), 'beleg.reading_outcome',
           jsonb_build_object('beleg_id', b.id, 'outcome', jsonb_build_object('outcome', 'not_a_beleg', 'reason', 'KANARIE')), now(),
           (select max(log_seq) from event where mandant_id = $1::uuid) from b",
    )
    .bind(&m)
    .execute(&pool)
    .await
    .unwrap();
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": lohn_buchung }))
        .await;
    let eigen = json!({ "rationale": "Synthetisch", "empfaenger": "Bank", "zweck": "Kontoführung" });
    let zeilen = json!([{ "konto": "6855", "side": "debit", "amount": "5.00" },
                        { "konto": "1800", "side": "credit", "amount": "5.00" }]);
    let gebucht = i
        .ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-12-31", "text": "Kontoführung", "rows": zeilen, "eigenbeleg": eigen }),
        )
        .await;
    let d = decuma_commands::outbox::Dispatcher::new(
        hook.exec.pool.clone(),
        hook.exec.clock.clone(),
        decuma_arbeit::consumers(&hook.exec),
    );
    // The seed's Events are still in the outbox: deliver until nothing is due.
    while d.run_once().await.unwrap() > 0 {}
    for webhook in [
        w["webhook_id"].as_str().unwrap().to_string(),
        geteilt["webhook_id"].as_str().unwrap().to_string(),
        ohne_log.to_string(),
    ] {
        let zugestellt: Vec<Option<String>> = sqlx::query_scalar(
            "select e.payload->>'buchung_id' from webhook_zustellung z join event e on e.id = z.event_id
             where z.webhook_id = $1::uuid",
        )
        .bind(&webhook)
        .fetch_all(&pool)
        .await
        .unwrap();
        let zugestellt: Vec<String> = zugestellt.into_iter().flatten().collect();
        assert!(
            zugestellt.iter().any(|b| gebucht["buchung_id"] == b.as_str()),
            "{webhook}: {zugestellt:?}"
        );
        assert!(
            !zugestellt.iter().any(|b| geheim.contains(b)),
            "{webhook}: {zugestellt:?}"
        );
    }
    for (webhook, n) in [(&geteilt, 0), (&nur_text, 1)] {
        let da: i64 = sqlx::query_scalar(
            "select count(*) from webhook_zustellung where webhook_id = $1::uuid and ereignis_typ = 'beleg.reading_outcome'",
        )
        .bind(webhook["webhook_id"].as_str().unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(da, n, "the reading of a bank statement at a webhook");
    }
    let inhaber_zustellung: Vec<Option<String>> = sqlx::query_scalar(
        "select e.payload->>'buchung_id' from webhook_zustellung z join event e on e.id = z.event_id
         where z.webhook_id = $1::uuid",
    )
    .bind(nur_text["webhook_id"].as_str().unwrap())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        inhaber_zustellung.iter().flatten().any(|b| geheim.contains(b)),
        "a description changed by the member keeps the Inhaber's webhook"
    );
    // A Regel acts with the lesser rights of the person who created it and the one who changed it
    // last; one without a known creator acts as a team member without "Sieht Lohn". Such a Regel
    // may not name a payroll Buchung in a Command and reads no payroll row; the Inhaber's may.
    let regel = json!({ "rule": { "name": "Lauf", "kind": "automatisierung", "trigger": "case.ready",
        "action": { "command": "webhook.send", "payload": {} } } });
    let von_ohne = i.ok(&ohne, &m, "rule.create", regel.clone()).await;
    let vom_inhaber = i.ok(&t, &m, "rule.create", regel.clone()).await;
    let geaendert = i.ok(&t, &m, "rule.create", regel.clone()).await;
    let mut aenderung = regel.clone();
    aenderung["rule_id"] = geaendert["rule_id"].clone();
    aenderung["rule"]["action"]["payload"] = json!({ "data": { "a": 1 } });
    i.ok(&ohne, &m, "rule.update", aenderung).await;
    // A new name alone makes no co-owner.
    let umbenannt = i.ok(&t, &m, "rule.create", regel.clone()).await;
    let mut name = regel.clone();
    name["rule_id"] = umbenannt["rule_id"].clone();
    name["rule"]["name"] = json!("Anders");
    i.ok(&ohne, &m, "rule.update", name).await;
    let ohne_ersteller = decuma_core::Uuid::new_v4();
    sqlx::query(
        "insert into regel (mandant_id, id, name, art, ausloeser, aktion, aktiv, erstellt_am, geaendert_am)
         values ($1::uuid, $2, 'Alt', 'automatisierung', 'case.ready', $3, false, now(), now())",
    )
    .bind(&m)
    .bind(ohne_ersteller)
    .bind(json!({ "command": "webhook.send", "payload": {} }))
    .execute(&pool)
    .await
    .unwrap();
    let ohne_ersteller = json!({ "rule_id": ohne_ersteller.to_string() });
    // What a team member switches on stays within their rights, the ids it names included.
    let lohn_regel = json!({ "rule": { "name": "Storno", "kind": "automatisierung", "trigger": "case.ready",
        "action": { "command": "buchung.storno", "payload": { "buchung_id": lohn_buchung } } } });
    let lohn_regel = i.ok(&t, &m, "rule.create", lohn_regel).await;
    let (s, r) = i
        .cmd(&ohne, &m, "rule.activate", json!({ "rule_id": lohn_regel["rule_id"] }))
        .await;
    assert_eq!((s, r["code"].as_str()), (404, Some("not_found")), "{r}");
    let mandant = decuma_core::MandantId(m.parse().unwrap());
    let storno = i.app.exec.registry.get("buchung.storno").unwrap();
    for (r, sieht) in [
        (&von_ohne, false),
        (&vom_inhaber, true),
        (&geaendert, false),
        (&umbenannt, true),
        (&ohne_ersteller, false),
    ] {
        let actor = decuma_commands::Actor::Regel {
            id: r["rule_id"].as_str().unwrap().parse().unwrap(),
        };
        let mut db = decuma_store::begin_mandant(&i.app.exec.pool, mandant).await.unwrap();
        let target = decuma_commands::Target::Mandant(mandant);
        let d = i
            .app
            .exec
            .policy
            .decide(
                &mut db,
                &actor,
                target,
                storno,
                &json!({ "buchung_id": lohn_buchung }),
                None,
            )
            .await;
        assert_eq!(
            d.as_ref().err().map(|e| e.code),
            (!sieht).then_some(decuma_commands::Code::NotFound),
            "{d:?}"
        );
        let v = decuma_mandant::richtlinie::lohn_verborgen_fuer(&mut db, &actor, target)
            .await
            .unwrap();
        assert_eq!(v.is_empty(), sieht, "{r}");
        db.rollback().await.unwrap();
    }
    i.ende().await;
}

/// Cost of the payroll filter on a large Mandant (run by hand: `-- --ignored --nocapture`): the
/// payroll seed with 10,000 more Buchungen, 1,000 of them payroll payments, 2,000 Korrekturen
/// (half of payroll ones). Prints the median of the hidden set for a team member without
/// "Sieht Lohn" and of a write of that member, which the policy checks against the set.
#[tokio::test]
#[ignore]
async fn payroll_filter_cost() {
    let log = common::server_log();
    let (i, vars) = seeded("2026-12-31T18:00:00Z", Some("muster-gmbh-lohn")).await;
    let m = vars["mandant"].clone();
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
    let (ohne, _) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    let pool = decuma_store::connect_with(i.db.admin.clone()).await.unwrap();
    for sql in [
        "insert into buchung (mandant_id, id, betrieb_id, nummer, datum, text, erstellt_am, actor)
         select b.mandant_id, gen_random_uuid(), b.betrieb_id, n.m + g, date '2026-06-01', 'Last ' || g, now(), b.actor
         from (select * from buchung limit 1) b, (select max(nummer) m from buchung) n, generate_series(1, 10000) g",
        "insert into lohn_zahlung (mandant_id, id, betrieb_id, monat, schluessel, datum, betrag, buchung_id, angelegt_am)
         select x.mandant_id, gen_random_uuid(), x.betrieb_id, date '2026-06-01', 'nettolohn-last', x.datum, 1, x.id, now()
         from (select * from buchung where text like 'Last %' order by nummer limit 1000) x",
        "insert into buchung (mandant_id, id, betrieb_id, nummer, datum, text, korrektur_von, erstellt_am, actor)
         select x.mandant_id, gen_random_uuid(), x.betrieb_id, n.m + row_number() over (), x.datum, 'Korrektur', x.id, now(), x.actor
         from (select * from buchung where text like 'Last %' order by nummer limit 2000) x, (select max(nummer) m from buchung) n",
        // Each with a Beleg of its own.
        "with b as (
           insert into beleg (mandant_id, id, nummer, identitaet, seiten, ersetzt, eingang_am)
           select x.mandant_id, gen_random_uuid(), 100000 + row_number() over (order by x.nummer), sha256(x.id::text::bytea), '{}', '{}', now()
           from buchung x where x.text like 'Last %' returning mandant_id, id, nummer)
         insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am)
         select b.mandant_id, x.id, b.id, now() from b join
           (select id, 100000 + row_number() over (order by nummer) as n from buchung where text like 'Last %') x on x.n = b.nummer",
        // As autovacuum would after such an insert: statistics for the planner.
        "analyze beleg",
        "analyze buchung_beleg",
        "analyze buchung",
        "analyze lohn_zahlung",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let mitglied: decuma_core::Uuid =
        sqlx::query_scalar("select account_id from account where email = 'ohne.lohn@example.org'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let frei: Vec<String> =
        sqlx::query_scalar("select id::text from buchung where text like 'Last %' order by nummer desc limit 21")
            .fetch_all(&pool)
            .await
            .unwrap();
    let mandant = decuma_core::MandantId(m.parse().unwrap());
    let actor = decuma_commands::Actor::Human {
        account_id: decuma_core::AccountId(mitglied),
    };
    let median = |mut v: Vec<u128>| {
        v.sort();
        v[v.len() / 2]
    };
    let mut lesen = vec![];
    let mut versteckt = 0;
    for _ in 0..21 {
        let mut db = decuma_store::begin_mandant(&i.app.exec.pool, mandant).await.unwrap();
        let t0 = std::time::Instant::now();
        let v =
            decuma_mandant::richtlinie::lohn_verborgen_fuer(&mut db, &actor, decuma_commands::Target::Mandant(mandant))
                .await
                .unwrap();
        lesen.push(t0.elapsed().as_micros());
        versteckt = v.len();
        db.rollback().await.unwrap();
    }
    let mut schreiben = vec![];
    let mut status = vec![];
    for b in &frei {
        let t0 = std::time::Instant::now();
        let (s, _) = i.cmd(&ohne, &m, "buchung.storno", json!({ "buchung_id": b })).await;
        schreiben.push(t0.elapsed().as_micros());
        status.push(s);
    }
    let mut journal = vec![];
    for _ in 0..21 {
        let t0 = std::time::Instant::now();
        let (s, _) = i.q(&ohne, &m, "journal.list", json!({ "per_page": 50 })).await;
        assert_eq!(s, 200);
        journal.push(t0.elapsed().as_micros());
    }
    // One page of the list, by the number of its statements (as the server log names them).
    let anzahl = |name: &'static str, p: Value| {
        let (i, m, ohne, log) = (&i, &m, &ohne, log.clone());
        async move {
            log.lock().unwrap().clear();
            assert_eq!(i.q(ohne, m, name, p).await.0, 200);
            let l = String::from_utf8_lossy(&log.lock().unwrap()).to_string();
            l.matches("sqlx::query").count()
        }
    };
    println!(
        "COST journal.list median {} us; statements: journal.list 50 rows {}, 500 rows {}, beleg.list {}, open_item.list {}",
        median(journal),
        anzahl("journal.list", json!({ "per_page": 50 })).await,
        anzahl("journal.list", json!({ "per_page": 500 })).await,
        anzahl("beleg.list", json!({ "per_page": 50 })).await,
        anzahl("open_item.list", json!({ "per_page": 50 })).await,
    );
    println!(
        "COST hidden rows {versteckt}; lohn_verborgen median {} us; member write median {} us (status {:?})",
        median(lesen),
        median(schreiben),
        status.iter().collect::<std::collections::BTreeSet<_>>()
    );
    i.ende().await;
}

/// "Sieht Lohn" in what Commands answer and do: the outputs of the Regeln (also a repeated request
/// under the same idempotency key, and the history of them) show no payroll template, a test run
/// and the history of a Regel no payroll row, and a Regel or a collective Abgleich acts on payroll
/// only for who sees it.
#[tokio::test]
async fn payroll_in_command_outputs_only_with_sieht_lohn() {
    let _batch = common::SEEDED_BATCH.lock().await;
    let (i, vars) = seeded("2026-12-31T18:00:00Z", Some("muster-gmbh-lohn")).await;
    let m = vars["mandant"].clone();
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
    let (ohne, _) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    let (mit, mit_zugriff) = i.mitglied(&t, &m, "mit.lohn@example.org", true).await;
    let pool = decuma_store::connect_with(i.db.admin.clone()).await.unwrap();
    let lohn_buchung: String = sqlx::query_scalar("select unnest(buchungen)::text from lohnlauf limit 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let vorlage = |command: &str, payload: Value| {
        json!({ "rule": { "name": command, "kind": "automatisierung", "trigger": "buchung.posted",
            "action": { "command": command, "payload": payload } } })
    };
    // A payroll Command, and another Command that names a payroll row.
    let lohn = vorlage(
        "payroll_run.finalize",
        json!({ "month": "2026-01", "lohnzahlung": "2026-01-30" }),
    );
    let nennt = vorlage("buchung.storno", json!({ "buchung_id": lohn_buchung }));
    for regel in [&lohn, &nennt] {
        let id = i.ok(&t, &m, "rule.create", regel.clone()).await["rule_id"].clone();
        let p = json!({ "rule_id": id });
        let (_, g) = i.q(&ohne, &m, "rule.get", p.clone()).await;
        assert!(g["action"]["payload"].is_null(), "rule.get: {g}");
        let (_, l) = i.q(&ohne, &m, "rule.list", json!({})).await;
        let z = l["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["rule_id"] == id)
            .unwrap();
        assert!(z["action"]["payload"].is_null(), "rule.list: {z}");
        let v = i.ok(&ohne, &m, "rule.pause", p.clone()).await;
        assert!(v["action"]["payload"].is_null(), "rule.pause: {v}");
        let (_, v) = i.q(&t, &m, "rule.get", p.clone()).await;
        assert!(v["action"]["payload"].is_object(), "the Inhaber reads it: {v}");
        // The history of the Command that created it.
        let seq: i64 =
            sqlx::query_scalar("select seq from command_log where command = 'rule.create' and result->>'rule_id' = $1")
                .bind(id.as_str().unwrap())
                .fetch_one(&pool)
                .await
                .unwrap();
        let (_, h) = i.q(&t, &m, "history.get", json!({ "seq": seq })).await;
        assert!(h["payload"]["rule"]["action"]["payload"].is_object(), "{h}");
        let (_, h) = i.q(&ohne, &m, "history.get", json!({ "seq": seq })).await;
        assert!(
            !h["payload"]["rule"]["action"]["payload"].is_object() && !h["result"]["action"]["payload"].is_object(),
            "history.get: {h}"
        );
    }
    // A repeated request is answered within the rights as they are now.
    let id = i.ok(&t, &m, "rule.create", lohn.clone()).await["rule_id"].clone();
    let wiederholt = |name: &'static str| {
        let (i, m, mit, id) = (&i, &m, &mit, &id);
        async move {
            let r = i
                .http
                .post(format!("{}/v1/commands/{name}", i.url))
                .bearer_auth(mit)
                .header("decuma-mandant", m)
                .header("idempotency-key", name)
                .json(&json!({ "payload": { "rule_id": id } }))
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let rechte = |lohn: bool| json!({ "access_id": mit_zugriff, "permissions": { "verwalten": true, "lohn": lohn } });
    for name in ["rule.activate", "rule.pause"] {
        let (s, v) = wiederholt(name).await;
        assert!(s == 200 && v["action"]["payload"].is_object(), "{name}: {s} {v}");
    }
    i.ok(&t, &m, "access.set_permissions", rechte(false)).await;
    let (s, v) = wiederholt("rule.pause").await;
    assert!(
        s == 200 && v["action"]["payload"].is_null(),
        "rule.pause repeated: {s} {v}"
    );
    let (s, v) = wiederholt("rule.activate").await;
    assert!(
        s != 200 || v["action"]["payload"].is_null(),
        "rule.activate repeated: {s} {v}"
    );
    // A test run over Events of the books, and what a Regel did.
    let probe = vorlage("buchung.storno", json!({ "buchung_id": "{{buchung_id}}" }));
    let lohn_ids: Vec<String> = sqlx::query_scalar(
        "select unnest(buchungen)::text from lohnlauf union select buchung_id::text from lohn_zahlung",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for (wer, sieht) in [(&t, true), (&ohne, false)] {
        let (s, v) = i.q(wer, &m, "rule.test", probe.clone()).await;
        assert_eq!(s, 200, "{v}");
        let text = v.to_string();
        assert_eq!(
            lohn_ids.iter().any(|x| text.contains(x.as_str())),
            sieht,
            "rule.test: {v}"
        );
    }
    sqlx::query(
        "insert into command_attempt (id, mandant_id, at, actor, command, payload, code, message)
         values (gen_random_uuid(), $1::uuid, now(), $2, 'payroll_run.finalize', '{}', 'conflict', 'Anna Beispiel')",
    )
    .bind(&m)
    .bind(json!({ "kind": "regel", "id": id }))
    .execute(&pool)
    .await
    .unwrap();
    for (wer, sieht) in [(&t, true), (&ohne, false)] {
        let (_, v) = i.q(wer, &m, "rule.history", json!({ "rule_id": id })).await;
        assert_eq!(v.to_string().contains("Anna Beispiel"), sieht, "rule.history: {v}");
    }
    // Applying a payroll Regel again is for who could run its Command.
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": id })).await;
    let erneut = json!({ "rule_id": id, "rollback_id": lohn_buchung });
    let (s, v) = i.cmd(&t, &m, "rule.apply_again", erneut.clone()).await;
    assert_eq!(
        (s, v["code"].as_str()),
        (404, Some("not_found")),
        "no such Rücknahme: {v}"
    );
    let erneut = json!({ "rule_id": id, "rollback_id": decuma_core::Uuid::new_v4() });
    let (s, v) = i.cmd(&ohne, &m, "rule.apply_again", erneut).await;
    assert_eq!((s, v["code"].as_str()), (403, Some("not_allowed")), "{v}");
    // The collective Abgleich links a payroll payment only for who sees payroll.
    let n = sqlx::query(
        "insert into bankumsatz (mandant_id, id, bankkonto_id, einlieferung_id, beleg_id, position, buchungstag, valuta,
             betrag, name, iban, verwendungszweck, bankreferenz, kennung)
         select u.mandant_id, gen_random_uuid(), u.bankkonto_id, u.einlieferung_id, u.beleg_id, 99, z.datum, z.datum,
             -z.betrag, u.name, u.iban, 'Lohn November', 'BANKREF-X', sha256('x')
         from bankumsatz u, lohn_zahlung z
         where u.name = 'Anna Beispiel' and z.monat = '2026-11-01' and z.schluessel like 'nettolohn-%'
           and z.betrag = (select -x.betrag from bankumsatz x where x.betrag < -1000 limit 1) limit 1",
    )
    .execute(&pool)
    .await
    .unwrap()
    .rows_affected();
    assert_eq!(n, 1);
    // Nor an item of a batch that names it (ADR 0056).
    let (u, z): (decuma_core::Uuid, decuma_core::Uuid) = sqlx::query_as(
        "select u.id, z.buchung_id from bankumsatz u, lohn_zahlung z
         where u.bankreferenz = 'BANKREF-X' and z.schluessel like 'nettolohn-%' and z.buchung_id is not null limit 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let v = i
        .ok(
            &ohne,
            &m,
            "command.batch",
            json!({ "command": "bank_transaction.assign", "items": [{ "payload": { "bank_transaction_id": u, "zahlung_buchung_id": z } }] }),
        )
        .await;
    assert_eq!(
        (&v["results"][0]["status"], &v["results"][0]["code"]),
        (&json!("refused"), &json!("not_found")),
        "{v}"
    );
    // Nor a confirmation whose Command names it: it says no more than that Command would.
    let b = decuma_core::Uuid::new_v4();
    sqlx::query(
        "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
         select mandant_id, $1, id, 'bank_transaction.assign', $2, 'Regel x, batch', 'offen', now() from regel limit 1",
    )
    .bind(b)
    .bind(json!({ "bank_transaction_id": u, "zahlung_buchung_id": z }))
    .execute(&pool)
    .await
    .unwrap();
    let v = i
        .ok(
            &ohne,
            &m,
            "command.batch",
            json!({ "command": "confirmation.accept", "items": [{ "payload": { "bestaetigung_id": b } }] }),
        )
        .await;
    assert_eq!(v["results"][0]["code"], "not_found", "{v}");
    let v = i.ok(&ohne, &m, "bank_transaction.assign_matching", json!({})).await;
    assert_eq!(v["count"], 0, "{v}");
    let v = i.ok(&t, &m, "bank_transaction.assign_matching", json!({})).await;
    assert_eq!(v["count"], 1, "{v}");
    // Resuming what a reason paused: without the right the payroll Regeln stay paused, with a warning.
    let andere = vorlage("webhook.send", json!({}));
    let andere = i.ok(&t, &m, "rule.create", andere).await["rule_id"].clone();
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": andere })).await;
    let grund = json!({ "reason": "downgrade" });
    i.ok(&t, &m, "automation.pause", grund.clone()).await;
    let aktiv = || async {
        let v: Vec<bool> =
            sqlx::query_scalar("select aktiv from regel where id::text = any($1) order by (id::text = $2) desc")
                .bind([id.as_str().unwrap().to_string(), andere.as_str().unwrap().to_string()].to_vec())
                .bind(id.as_str().unwrap())
                .fetch_all(&pool)
                .await
                .unwrap();
        (v[0], v[1])
    };
    assert_eq!(aktiv().await, (false, false));
    let v = i.ok(&ohne, &m, "automation.resume", grund.clone()).await;
    assert!(codes(&v).contains(&"payroll_rules_stay_paused".to_string()), "{v}");
    assert!(!v["posten"].to_string().contains(id.as_str().unwrap()), "{v}");
    assert_eq!(aktiv().await, (false, true));
    i.ok(&t, &m, "automation.resume", grund).await;
    assert_eq!(aktiv().await, (true, true));
    // The lines an import held back: a debit to the stored account of an employee is neutral, as
    // the same line is once it is a Bankumsatz; every other line stays as imported.
    let fall: String = sqlx::query_scalar(
        "with v as (
           insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
           select $1::uuid, gen_random_uuid(), (select id from betrieb limit 1), 'rueckfrage', '2026-12-30T10:00:00Z', '{}', now() returning id)
         insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         select $1::uuid, gen_random_uuid(), v.id, 'bankumsaetze_vorgelegt', '[]', 'offen', now(), jsonb_build_object('zeilen', jsonb_build_array(
           jsonb_build_object('nr', 1, 'position', 1, 'amount', '-3059.68', 'name', 'Anna Beispiel', 'remittance_info', 'Entgelt Anna Beispiel',
             'iban', (select b.iban from arbeitnehmer_bankverbindung b join arbeitnehmer a on a.id = b.arbeitnehmer_id
                      where a.name = 'Anna Beispiel' and b.iban is not null limit 1)),
           jsonb_build_object('nr', 2, 'position', 2, 'amount', '-20.00', 'name', 'Papier Muster KG', 'remittance_info', 'Papier',
             'iban', 'DE00000000000000000001'))) from v returning vorgang_id::text", // leakguard: allow (synthetic)
    )
    .bind(&m)
    .fetch_one(&pool)
    .await
    .unwrap();
    for (wer, sieht) in [(&t, true), (&ohne, false)] {
        let (s, v) = i.q(wer, &m, "case.get", json!({ "case_id": fall })).await;
        assert_eq!(s, 200, "{v}");
        assert_eq!(v.to_string().contains("Anna Beispiel"), sieht, "case.get: {v}");
        let text = v.to_string();
        assert!(text.contains("3059.68") && text.contains("Papier Muster KG"), "{v}");
    }
    // The Rücknahme of a Regel that booked payroll: its preview is refused without the right, the
    // list of Rücknahmen shows the rest. The entries of the log as a Regel's run leaves them.
    let eintrag = |command: &'static str, actor: Value, payload: Value, result: Value| {
        let (pool, m) = (&pool, &m);
        async move {
            let seq: i64 = sqlx::query_scalar(
                "insert into command_log (mandant_id, seq, at, actor, command, payload, result, prev_hash, hash)
                 select mandant_id, seq + 1, at, $2, $3, $4, $5, hash, sha256('x')
                 from command_log where mandant_id = $1::uuid order by seq desc limit 1 returning seq",
            )
            .bind(m)
            .bind(actor)
            .bind(command)
            .bind(payload)
            .bind(result)
            .fetch_one(pool)
            .await
            .unwrap();
            seq
        }
    };
    let seq = eintrag(
        "buchung.record",
        json!({ "kind": "regel", "id": andere }),
        json!({}),
        json!({ "buchung_id": lohn_buchung }),
    )
    .await;
    sqlx::query(
        "insert into event (mandant_id, seq, id, type, payload, at, log_seq)
         select mandant_id, seq + 1, gen_random_uuid(), 'buchung.posted', jsonb_build_object('buchung_id', $2::text), at, $3
         from event where mandant_id = $1::uuid order by seq desc limit 1",
    )
    .bind(&m)
    .bind(&lohn_buchung)
    .bind(seq)
    .execute(&pool)
    .await
    .unwrap();
    let frei: String = sqlx::query_scalar("select id::text from buchung where text = 'Einzahlung Stammkapital'")
        .fetch_one(&pool)
        .await
        .unwrap();
    eintrag(
        "rule.roll_back",
        json!({ "kind": "human", "account_id": decuma_core::Uuid::nil() }),
        json!({ "rule_id": andere }),
        json!({ "rollback_id": decuma_core::Uuid::new_v4(), "rationale": "x", "count": 0, "brutto": "0.00", "cases": [],
            "uebersprungen": [{ "buchung_id": lohn_buchung, "reason": "folgeregel" }, { "buchung_id": frei, "reason": "folgeregel" }] }),
    )
    .await;
    let p = json!({ "rule_id": andere });
    let (s, v) = i.q(&t, &m, "rule.rollback_preview", p.clone()).await;
    assert!(s == 200 && v.to_string().contains(&lohn_buchung), "{s} {v}");
    let (s, v) = i.q(&ohne, &m, "rule.rollback_preview", p.clone()).await;
    assert_eq!((s, v["code"].as_str()), (403, Some("not_allowed")), "{v}");
    for (wer, sieht) in [(&t, true), (&ohne, false)] {
        let (_, v) = i.q(wer, &m, "rule.rollbacks", p.clone()).await;
        assert_eq!(v.to_string().contains(&lohn_buchung), sieht, "rule.rollbacks: {v}");
        assert!(v.to_string().contains(&frei), "{v}");
        // Sums that count payroll Buchungen are absent as well.
        assert_eq!(v[0]["count"].is_null(), !sieht, "{v}");
        assert_eq!(v[0]["brutto"].is_null(), !sieht, "{v}");
    }
    // Applying again: the cases of payroll only for who sees it, the others for both.
    let lohn_fall: String = sqlx::query_scalar(
        "select b.vorgang_id::text from bankumsatz_vorgang b join vorgang v on v.id = b.vorgang_id where v.zustand = 'rueckfrage' limit 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let rollback = decuma_core::Uuid::new_v4();
    eintrag(
        "rule.roll_back",
        json!({ "kind": "human", "account_id": decuma_core::Uuid::nil() }),
        json!({ "rule_id": andere }),
        json!({ "rollback_id": rollback, "rationale": "x", "count": 2, "brutto": "0.00", "uebersprungen": [],
            "cases": [lohn_fall, fall] }),
    )
    .await;
    for (wer, sieht) in [(&ohne, false), (&t, true)] {
        let v = i
            .ok(
                wer,
                &m,
                "rule.apply_again",
                json!({ "rule_id": andere, "rollback_id": rollback }),
            )
            .await;
        let text = v.to_string();
        assert!(text.contains(&fall), "{v}");
        assert_eq!(text.contains(&lohn_fall), sieht, "rule.apply_again: {v}");
    }
    // A Rücknahme of payroll without the right: refused, and nothing is reversed.
    i.ok(&t, &m, "rule.pause", json!({ "rule_id": andere })).await;
    let (_, v) = i.q(&t, &m, "rule.rollback_preview", p.clone()).await;
    let stornos = || async {
        sqlx::query_scalar::<_, i64>("select count(*) from buchung where storno_von is not null")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let vorher = stornos().await;
    let mut zurueck = p.clone();
    zurueck["preview_hash"] = v["preview_hash"].clone();
    zurueck["rationale"] = json!("Synthetisch");
    let (s, v) = i.cmd(&ohne, &m, "rule.roll_back", zurueck).await;
    assert_eq!((s, v["code"].as_str()), (403, Some("not_allowed")), "{v}");
    assert_eq!(stornos().await, vorher);
    // A repeated Rücknahme is answered within the rights as they are now.
    let konto: decuma_core::Uuid =
        sqlx::query_scalar("select account_id from account where email = 'mit.lohn@example.org'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let einmal = json!({ "rule_id": andere, "preview_hash": "x", "rationale": "y" });
    sqlx::query(
        "insert into command_log (mandant_id, seq, at, actor, command, payload, result, idempotency_key, prev_hash, hash)
         select mandant_id, seq + 1, at, $2, 'rule.roll_back', $3, $4, 'einmal', hash, sha256('x')
         from command_log where mandant_id = $1::uuid order by seq desc limit 1",
    )
    .bind(&m)
    .bind(json!({ "kind": "human", "account_id": konto }))
    .bind(&einmal)
    .bind(json!({ "rollback_id": decuma_core::Uuid::new_v4(), "count": 1, "brutto": "9.00",
        "stornos": [{ "buchung_id": lohn_buchung, "storno_id": frei }] }))
    .execute(&pool)
    .await
    .unwrap();
    let r = i
        .http
        .post(format!("{}/v1/commands/rule.roll_back", i.url))
        .bearer_auth(&mit)
        .header("decuma-mandant", &m)
        .header("idempotency-key", "einmal")
        .json(&json!({ "payload": einmal }))
        .send()
        .await
        .unwrap();
    let (s, v) = (r.status().as_u16(), r.json::<Value>().await.unwrap());
    assert!(s == 200 && !v.to_string().contains(&lohn_buchung), "{s} {v}");
    assert!(v["count"].is_null() && v["brutto"].is_null(), "{v}");
    // Entries of the history without a payroll id: a payroll Command under its earlier name, and
    // the lines of a bank delivery of which none became a Bankumsatz (known or held back).
    let iban: String = sqlx::query_scalar(
        "select b.iban from arbeitnehmer_bankverbindung b join arbeitnehmer a on a.id = b.arbeitnehmer_id
         where a.name = 'Anna Beispiel' and b.iban is not null limit 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let mensch = json!({ "kind": "human", "account_id": decuma_core::Uuid::nil() });
    let zeile = json!({ "name": "Anna Beispiel", "iban": format!("{} {}", &iban[..4], iban[4..].to_lowercase()), "amount": "-3059.68" });
    for (command, payload) in [
        ("arbeitnehmer.anlegen", json!({ "name": "Anna Beispiel" })),
        ("bank_transaction.deliver", json!({ "rows": [zeile] })),
    ] {
        let seq = eintrag(command, mensch.clone(), payload, json!({})).await;
        for (wer, sieht) in [(&t, true), (&ohne, false)] {
            let (s, h) = i.q(wer, &m, "history.get", json!({ "seq": seq })).await;
            assert_eq!(
                s == 200 && h.to_string().contains("Anna Beispiel"),
                sieht,
                "{command}: {h}"
            );
            let (_, l) = i.q(wer, &m, "history.list", json!({ "per_page": 200 })).await;
            let da = l["rows"].as_array().unwrap().iter().any(|z| z["seq"] == seq);
            assert_eq!(da, sieht, "history.list: {command}");
        }
    }
    let einmal = json!({});
    sqlx::query(
        "insert into command_log (mandant_id, seq, at, actor, command, payload, result, idempotency_key, prev_hash, hash)
         select mandant_id, seq + 1, at, $2, 'bank_transaction.assign_matching', $3, $4, 'einmal', hash, sha256('x')
         from command_log where mandant_id = $1::uuid order by seq desc limit 1",
    )
    .bind(&m)
    .bind(json!({ "kind": "human", "account_id": konto }))
    .bind(&einmal)
    .bind(json!({ "count": 1, "assigned": [{ "bank_transaction_id": frei, "buchung_id": lohn_buchung }] }))
    .execute(&pool)
    .await
    .unwrap();
    for name in ["bank_transaction.assign_matching", "check.export"] {
        if name == "check.export" {
            sqlx::query(
                "insert into command_log (mandant_id, seq, at, actor, command, payload, result, idempotency_key, prev_hash, hash)
                 select mandant_id, seq + 1, at, $2, $3, $4, '{\"files\": []}', 'einmal', hash, sha256('x')
                 from command_log where mandant_id = $1::uuid order by seq desc limit 1",
            )
            .bind(&m)
            .bind(json!({ "kind": "human", "account_id": konto }))
            .bind(name)
            .bind(json!({ "von": "2026-01-01", "bis": "2026-01-31" }))
            .execute(&pool)
            .await
            .unwrap();
        }
        let p = if name == "check.export" {
            json!({ "von": "2026-01-01", "bis": "2026-01-31" })
        } else {
            einmal.clone()
        };
        let r = i
            .http
            .post(format!("{}/v1/commands/{name}", i.url))
            .bearer_auth(&mit)
            .header("decuma-mandant", &m)
            .header("idempotency-key", "einmal")
            .header("accept-language", "de")
            .json(&json!({ "payload": p }))
            .send()
            .await
            .unwrap();
        let (s, v) = (r.status().as_u16(), r.json::<Value>().await.unwrap());
        if name == "check.export" {
            assert_eq!((s, v["code"].as_str()), (403, Some("not_allowed")), "{v}");
            assert!(v["detail"].as_str().unwrap().contains("ersten Anfrage"), "{v}");
        } else {
            assert!(s == 200 && !v.to_string().contains(&lohn_buchung), "{s} {v}");
        }
    }
    i.ok(
        &t,
        &m,
        "betrieb.set_datev",
        json!({ "beraternummer": 1001, "mandantennummer": 1 }),
    )
    .await;
    // The files of an export that holds every Buchung, kept in its history entry.
    // (a run's Buchung is none the DATEV-Format expresses; a payment is).
    for (name, von, bis) in [
        ("check.export", "2026-01-01", "2026-01-31"),
        ("datev.export", "2026-02-01", "2026-02-20"),
    ] {
        let v = i.ok(&t, &m, name, json!({ "von": von, "bis": bis })).await;
        let inhalt = v["files"][0]["content"].as_str().unwrap().to_string();
        let seq: i64 = sqlx::query_scalar("select max(seq) from command_log where command = $1")
            .bind(name)
            .fetch_one(&pool)
            .await
            .unwrap();
        for (wer, sieht) in [(&t, true), (&ohne, false)] {
            let (s, h) = i.q(wer, &m, "history.get", json!({ "seq": seq })).await;
            assert_eq!(s, 200, "{h}");
            assert_eq!(h.to_string().contains(&inhalt), sieht, "history.get of {name}");
        }
    }
    // A Meldung with an unresolved bank line of payroll: who may give the Freigabe but not see
    // payroll reads that a person who sees it settles the line or gives the Freigabe.
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "steuernummer": "Muster-Steuernummer" }),
    )
    .await;
    decuma_server::zweiter_faktor_einschalten(&i.app, &mit, PASSWORT)
        .await
        .unwrap();
    i.ok(
        &t,
        &m,
        "access.set_permissions",
        json!({ "access_id": mit_zugriff, "permissions": { "verwalten": true, "release": true, "lohn": false } }),
    )
    .await;
    let (s, v) = i.q(&mit, &m, "filing.get", json!({ "meldung": "ustva-2026-12" })).await;
    assert_eq!(s, 200, "{v}");
    let offen = v["open_bank_transactions"].as_array().unwrap();
    assert!(
        offen
            .iter()
            .any(|b| b["bank_transaction_id"].is_null() && b["zeile"].as_str().unwrap().starts_with("Lohnzahlung")),
        "{v}"
    );
    assert_eq!(v["release_missing"]["code"], "bankumsaetze_lohn", "{v}");
    let (s, v) = i
        .cmd(
            &mit,
            &m,
            "filing.release",
            json!({ "meldung": "ustva-2026-12", "hash": v["stand_hash"], "werte": v["stand"]["werte"], "checked": true }),
        )
        .await;
    assert_eq!((s, v["code"].as_str()), (403, Some("not_allowed")), "{v}");
    assert!(v["detail"].as_str().unwrap().contains("Sieht Lohn"), "{v}");
    assert!(!v.to_string().contains("Anna Beispiel"), "{v}");
    // The Inhaber gives the Freigabe with a reason for the line; the member transmits it.
    decuma_server::step_up(&i.app, &t, pw).await.unwrap();
    let frei_geben = |meldung: &'static str| {
        let (i, t, m) = (&i, &t, &m);
        async move {
            let (_, v) = i.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
            let bank: Vec<Value> = v["open_bank_transactions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| json!({ "bank_transaction_id": b["bank_transaction_id"], "reason": "Lohn" }))
                .collect();
            let faelle: Vec<&Value> = v["open_cases"]
                .as_array()
                .unwrap()
                .iter()
                .map(|c| &c["case_id"])
                .collect();
            let p = json!({ "meldung": meldung, "hash": v["stand_hash"], "werte": v["stand"]["werte"], "checked": true,
                "without_cases": faelle, "without_bank_transactions": bank });
            (p, v)
        }
    };
    let (p, _) = frei_geben("ustva-2026-12").await;
    i.ok(&t, &m, "filing.release", p).await;
    let (_, v) = i.q(&mit, &m, "filing.get", json!({ "meldung": "ustva-2026-12" })).await;
    let weg = v["wege"][0]["weg"].clone();
    i.ok(
        &mit,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-12", "weg": weg }),
    )
    .await;
    // An open payroll case keeps the Freigabe back for both; the member reads why, not which.
    let versteckt: String = sqlx::query_scalar(
        "with v as (
           insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
           select $1::uuid, gen_random_uuid(), (select id from betrieb limit 1), 'vorgeschlagen', '2026-11-15T10:00:00Z', '{}', now() returning id)
         insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id)
         select $1::uuid, (select id from bankumsatz where position = 99), v.id from v returning vorgang_id::text",
    )
    .bind(&m)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (mut p, v) = frei_geben("ustva-2026-11").await;
    assert!(v["open_cases"].to_string().contains(&versteckt), "{v}");
    p["without_cases"] = json!([]);
    let (s, v) = i.cmd(&t, &m, "filing.release", p.clone()).await;
    assert_eq!((s, v["code"].as_str()), (409, Some("conflict")), "{v}");
    let (s, v) = i.cmd(&mit, &m, "filing.release", p.clone()).await;
    assert_eq!((s, v["code"].as_str()), (403, Some("not_allowed")), "{v}");
    let (_, v) = i.q(&mit, &m, "filing.get", json!({ "meldung": "ustva-2026-11" })).await;
    assert_eq!(v["release_missing"]["code"], "bankumsaetze_lohn", "{v}");
    assert!(!v.to_string().contains(&versteckt), "{v}");
    // Released without it by the Inhaber: the Freigabe does not name it to the member.
    p["without_cases"] = json!([versteckt]);
    i.ok(&t, &m, "filing.release", p).await;
    for (wer, sieht) in [(&t, true), (&mit, false)] {
        let (_, v) = i.q(wer, &m, "filing.get", json!({ "meldung": "ustva-2026-11" })).await;
        assert_eq!(v["release"].to_string().contains(&versteckt), sieht, "{v}");
    }
    i.ende().await;
}

/// A ZIP of an export by file name, checked to be one.
fn zip_dateien(zip: &[u8]) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip.to_vec())).unwrap();
    (0..z.len())
        .map(|n| {
            let mut f = z.by_index(n).unwrap();
            let mut b = vec![];
            std::io::Read::read_to_end(&mut f, &mut b).unwrap();
            (f.name().unwrap().to_string(), b)
        })
        .collect()
}

/// Exports for a member without "Sieht Lohn" (and the key of one): the two ZIPs come without
/// payroll and say so; the DATEV and the audit file are refused for a period with payroll only.
/// Every file of the ZIP and every row of every table is searched for the payroll of the seed and
/// for rows planted in each kind of place payroll reaches; what is not payroll is all there.
#[tokio::test]
async fn export_without_payroll_holds_no_payroll() {
    let _batch = common::SEEDED_BATCH.lock().await;
    let (i, vars) = seeded("2026-12-31T18:00:00Z", Some("muster-gmbh-lohn")).await;
    let m = vars["mandant"].clone();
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
    let pool = decuma_store::connect_with(i.db.admin.clone()).await.unwrap();

    // Every exported table is classified, in one class only.
    let mut db = decuma_store::begin_mandant(&pool, decuma_core::MandantId(m.parse().unwrap()))
        .await
        .unwrap();
    let alle: std::collections::BTreeSet<String> = decuma_server::export::tabellen(&mut db)
        .await
        .unwrap()
        .into_iter()
        .collect();
    db.rollback().await.unwrap();
    let (lohn, zeilen) = decuma_store::payroll_classes();
    let lohn: std::collections::BTreeSet<String> = lohn.into_keys().collect();
    assert!(lohn.is_disjoint(&zeilen));
    assert_eq!(
        lohn.union(&zeilen).cloned().collect::<std::collections::BTreeSet<_>>(),
        alle,
        "a new Mandant table is classified in tables.toml ([payroll] or [without_payroll_rows])"
    );

    // Files: a payslip filed with a payroll payment, an ordinary receipt, a payslip nobody filed yet.
    let datei = |text: &'static str| {
        let (i, t, m) = (&i, t.clone(), m.clone());
        async move {
            let r = i
                .http
                .post(format!("{}/v1/files", i.url))
                .bearer_auth(t)
                .header("decuma-mandant", m)
                .header("content-type", "application/pdf")
                .body(format!("%PDF-1.4\n% {text}\n%%EOF\n"))
                .send()
                .await
                .unwrap();
            r.json::<Value>().await.unwrap()["hash"].as_str().unwrap().to_string()
        }
    };
    let liefern = |hash: String| {
        let (i, t, m) = (&i, t.clone(), m.clone());
        async move {
            let r = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [hash] })).await;
            r["beleg_id"].as_str().unwrap().to_string()
        }
    };
    let (zettel, quittung, lose) = (
        datei("KANARIE Zettel").await,
        datei("Quittung").await,
        datei("KANARIE lose").await,
    );
    let zettel_beleg = liefern(zettel.clone()).await;
    let quittung_beleg = liefern(quittung.clone()).await;
    // An ordinary Buchung and an ordinary bank line in the file of a payroll line.
    let eigen = json!({ "rationale": "Synthetisch", "empfaenger": "Bank", "zweck": "Kontoführung" });
    let gebuehr = i
        .ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-12-31", "text": "Kontoführung", "eigenbeleg": eigen,
                "rows": [{ "konto": "6855", "side": "debit", "amount": "5.00" },
                         { "konto": "1800", "side": "credit", "amount": "5.00" }] }),
        )
        .await["buchung_id"]
        .as_str()
        .unwrap()
        .to_string();
    // One row in each kind of place payroll reaches beyond its own tables: a Meldung with its
    // Übermittlung and answer, a Prüfvermerk, a notification, a Regel and its confirmation, a
    // refused attempt, an Event with its delivery, the e-mail that brought the payslip.
    let mandant: decuma_core::Uuid = m.parse().unwrap();
    for sql in [
        "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am)
         select $1, (select buchung_id from lohn_zahlung limit 1), $2::uuid, now()",
        "insert into email_nachricht (mandant_id, id, message_id, von, betreff, empfangen_am, ergebnis, beleg_ids)
         select $1, gen_random_uuid(), 'm1', 'a@example.org', 'KANARIE', now(), 'angenommen', array[$2::uuid]",
        "insert into meldung_freigabe (mandant_id, id, meldung, version, hash, stand, werte, formular, formular_ab, stammdaten, actor, erstellt_am)
         select $1, $2::uuid, 'lsta-2026-01-x', 1, sha256('KANARIE'), '{}', '{\"42\": \"KANARIE\"}', 'lsta', '2026-01-01', '{}', '{}', now()",
        "insert into uebermittlung (mandant_id, id, meldung, meldungsart, von, bis, version, weg, hash, stand, stammdaten, actor, begonnen_am, freigabe_id)
         select $1, 'aaaaaaaa-0000-4000-8000-000000000001', 'lsta-2026-01-x', 'lohnsteuer_anmeldung', '2026-01-01', '2026-01-31', 1, 'mein_elster',
                sha256('KANARIE'), '{\"k\": \"KANARIE\"}', '{}', '{}', now(), $2::uuid",
        "insert into uebermittlung_ergebnis (mandant_id, uebermittlung_id, ergebnis, grund, actor, erfasst_am)
         select $1, 'aaaaaaaa-0000-4000-8000-000000000001', 'abgelehnt', 'KANARIE', '{}', now() where $2 <> ''",
        "insert into pruefvermerk (mandant_id, id, meldung, version, hash, umfang, kommentar, actor, account_id, name, beruf, erstellt_am)
         select $1, gen_random_uuid(), 'lsta-2026-01-x', 1, sha256('x'), 'ganz', 'KANARIE', '{}', gen_random_uuid(), 'x', 'steuerberater', now() where $2 <> ''",
        "insert into benachrichtigung (mandant_id, id, empfaenger, anlass, schluessel, text, link, erstellt_am, daten)
         select $1, gen_random_uuid(), gen_random_uuid(), 'freigabe_angefragt', 'k', 'KANARIE', null, now(), '{\"meldung\": \"lsta-2026-01-x\"}' where $2 <> ''",
        "insert into regel (mandant_id, id, name, art, ausloeser, aktion, aktiv, erstellt_am, geaendert_am)
         select $1, 'aaaaaaaa-0000-4000-8000-000000000002', 'KANARIE', 'automatisierung', 'case.ready',
                '{\"command\": \"payroll_run.correct\", \"payload\": {}}', false, now(), now() where $2 <> ''",
        "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
         select $1, gen_random_uuid(), 'aaaaaaaa-0000-4000-8000-000000000002', 'buchung.post', '{\"betrag\": \"KANARIE\"}', 'x', 'offen', now() where $2 <> ''",
        "insert into command_attempt (id, mandant_id, at, actor, command, payload, code, message)
         select gen_random_uuid(), $1, now(), '{}', 'employee.update', '{\"arbeitslohn\": \"KANARIE\"}', 'validation', 'KANARIE' where $2 <> ''",
        "insert into webhook (mandant_id, id, url, ereignisse, erstellt_am)
         select $1, 'aaaaaaaa-0000-4000-8000-000000000003', 'http://hook.test/h', array['buchung.posted'], now() where $2 <> ''",
        "insert into webhook_zustellung (mandant_id, id, webhook_id, event_id, ereignis_typ, erstellt_am, status, fehler)
         select $1, gen_random_uuid(), 'aaaaaaaa-0000-4000-8000-000000000003', e.id, 'buchung.posted', now(), 'fehlgeschlagen', 'KANARIE'
         from event e join lohn_zahlung z on z.buchung_id::text = e.payload->>'buchung_id' where $2 <> '' limit 1",
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         select $1, gen_random_uuid(), (select vorgang_id from beleg where id = $2::uuid), 'x', '[]', 'offen', now(), '{\"frage_de\": \"KANARIE\"}'",
    ] {
        let n = sqlx::query(sql)
            .bind(mandant)
            .bind(&zettel_beleg)
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
            .rows_affected();
        assert_eq!(n, 1, "{sql}");
    }

    // Two statement files without a Bankumsatz of their own (every line known from an overlapping
    // one, or held back): a Beleg of the kind Kontoauszug, and a delivery of the file import.
    let (auszug, import) = (datei("KANARIE Auszug").await, datei("KANARIE Import").await);
    let auszug_beleg = liefern(auszug.clone()).await;
    sqlx::query(
        "insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder)
         select $1, gen_random_uuid(), $2::uuid, 'struktur', '{}', now(), '{\"belegart\": {\"wert\": \"kontoauszug\", \"zustand\": \"gelesen\"}, \"leistung\": {\"wert\": \"KANARIE\", \"zustand\": \"gelesen\"}}'",
    )
    .bind(mandant)
    .bind(&auszug_beleg)
    .execute(&pool)
    .await
    .unwrap();
    // A person changed the kind later; the log keeps what was read.
    for sql in [
        "insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder)
         select $1, gen_random_uuid(), $2::uuid, 'person', '{}', now() + interval '1 second', '{\"belegart\": {\"wert\": \"sonstiges\", \"zustand\": \"gelesen\"}, \"leistung\": {\"wert\": \"KANARIE\", \"zustand\": \"gelesen\"}}'",
        "insert into command_attempt (id, mandant_id, at, actor, command, payload, code, message)
         select gen_random_uuid(), $1, now(), '{}', 'beleg_data.correct', '{\"belegdaten\": {\"belegart\": \"kontoauszug\", \"leistung\": \"KANARIE\"}}', 'validation', 'x' where $2 <> ''",
    ] {
        sqlx::query(sql).bind(mandant).bind(&auszug_beleg).execute(&pool).await.unwrap();
    }
    sqlx::query(
        "insert into einlieferung (mandant_id, id, kanal, actor, schluessel, seiten, eingegangen_am)
         values ($1, gen_random_uuid(), 'datei_import', '{}', 'k-import', array[decode($2, 'hex')], now())",
    )
    .bind(mandant)
    .bind(&import)
    .execute(&pool)
    .await
    .unwrap();
    // Rows with payroll text and no payroll id: held-back lines, the payload of a delivery, refused
    // attempts (a delivery, a Freigabe), a payroll Command under its earlier name.
    for sql in [
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         select $1, gen_random_uuid(), (select vorgang_id from beleg where id = $2::uuid), 'bankumsaetze_vorgelegt', '[]', 'offen', now(),
           jsonb_build_object('zeilen', jsonb_build_array(jsonb_build_object('name', 'KANARIE', 'amount', '-3059.68', 'iban',
             (select lower(iban) from arbeitnehmer_bankverbindung where iban is not null limit 1))))",
        "insert into command_log (mandant_id, seq, at, actor, command, payload, result, prev_hash, hash)
         select mandant_id, seq + 1, at, actor, 'bank_transaction.deliver', jsonb_build_object('rows', jsonb_build_array(
           jsonb_build_object('name', 'KANARIE', 'iban', (select iban from arbeitnehmer_bankverbindung where iban is not null limit 1)))),
           '{}', hash, sha256('x') from command_log where mandant_id = $1 and $2 <> '' order by seq desc limit 1",
        "insert into command_log (mandant_id, seq, at, actor, command, payload, result, prev_hash, hash)
         select mandant_id, seq + 1, at, actor, 'arbeitnehmer.anlegen', '{\"name\": \"KANARIE\"}', '{}', hash, sha256('x')
         from command_log where mandant_id = $1 and $2 <> '' order by seq desc limit 1",
        "insert into command_attempt (id, mandant_id, at, actor, command, payload, code, message, message_de)
         select gen_random_uuid(), $1, now(), '{}', 'filing.release', '{}', 'conflict', 'KANARIE', 'KANARIE' where $2 <> ''",
        "insert into command_attempt (id, mandant_id, at, actor, command, payload, code, message)
         select gen_random_uuid(), $1, now(), '{}', 'bank_transaction.deliver', '{\"name\": \"KANARIE\"}', 'validation', 'x' where $2 <> ''",
        // A collective transfer: the linked line also pays an ordinary Buchung.
        "insert into zuordnung (mandant_id, id, umsatz_id, buchung_id, betrag, eigene_buchung, angelegt_am)
         select $1, gen_random_uuid(), (select umsatz_id from zuordnung limit 1), id, -5, false, now()
         from buchung where text = 'Kontoführung' and $2 <> ''",
    ] {
        let n = sqlx::query(sql)
            .bind(mandant)
            .bind(&zettel_beleg)
            .execute(&pool)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
            .rows_affected();
        assert_eq!(n, 1, "{sql}");
    }

    // What is payroll, read from the database itself: ids, persons, accounts, amounts of payroll
    // Buchungen that occur nowhere else, hashes of the documents.
    let geheim: Vec<String> = sqlx::query_scalar(
        "with recursive l(id) as (select unnest(buchungen) from lohnlauf union select buchung_id from lohn_zahlung
           union select b.id from buchung b join l on b.storno_von = l.id or b.korrektur_von = l.id)
         select id::text from l union select beleg_id::text from lohnlauf union select id::text from lohnlauf
         union select id::text from arbeitnehmer union select id::text from lohn_zahlung union select id::text from krankenkasse
         union select name from arbeitnehmer union select iban from arbeitnehmer_bankverbindung
         union select encode(hash, 'hex') from lohn_dokument
         union select z.betrag::text from buchungszeile z where z.buchung_id in (select id from l)
           and z.betrag not in (select y.betrag from buchungszeile y where y.buchung_id not in (select id from l))
         union select id::text from bankumsatz where name = 'Anna Beispiel'
         union select vorgang_id::text from bankumsatz_vorgang",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(geheim.len() > 150);
    let mut geheim: Vec<String> = geheim.into_iter().filter(|g| !g.is_empty()).collect();
    geheim.extend(["KANARIE", "Löhne und Gehälter 2026", "Lohnabrechnung 2026"].map(String::from));

    // The files of exports that hold every Buchung are in the log as well.
    i.ok(
        &t,
        &m,
        "betrieb.set_datev",
        json!({ "beraternummer": 1001, "mandantennummer": 1 }),
    )
    .await;
    for (name, von, bis) in [
        ("check.export", "2026-01-01", "2026-01-31"),
        ("datev.export", "2026-02-01", "2026-02-20"),
    ] {
        let v = i.ok(&t, &m, name, json!({ "von": von, "bis": bis })).await;
        geheim.push(v["files"][0]["content"].as_str().unwrap().to_string());
    }
    let (ohne, _) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    decuma_server::zweiter_faktor_einschalten(&i.app, &ohne, PASSWORT)
        .await
        .unwrap();
    let (mit, mit_zugriff) = i.mitglied(&t, &m, "mit.lohn@example.org", true).await;
    let leck = |b: &[u8]| {
        let s = String::from_utf8_lossy(b).to_string();
        // An amount stands alone: 5000.00 is no part of 25000.00.
        geheim
            .iter()
            .find(|g| {
                s.match_indices(g.as_str())
                    .any(|(n, _)| !g.contains('.') || !s[..n].ends_with(|c: char| c.is_ascii_digit()))
            })
            .cloned()
    };
    let laden = |tk: String, url: String| {
        let (i, m) = (&i, m.clone());
        async move {
            let r = i
                .http
                .get(format!("{}{url}", i.url))
                .bearer_auth(tk)
                .header("decuma-mandant", m)
                .send()
                .await
                .unwrap();
            let name = r
                .headers()
                .get("content-disposition")
                .map(|h| h.to_str().unwrap().to_string())
                .unwrap_or_default();
            (r.status().as_u16(), name, r.bytes().await.unwrap().to_vec())
        }
    };
    let url = |r: &Value| r["download_url"].as_str().unwrap().to_string();
    // The warning of a deletion (its dry run): an export without payroll is not the export of today.
    decuma_server::step_up(&i.app, &t, pw).await.unwrap();
    let warnt = || async {
        let r = i
            .http
            .post(format!("{}/v1/commands/mandant.delete", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .json(&json!({ "payload": { "password": pw }, "dry_run": true }))
            .send()
            .await
            .unwrap();
        let v = r.json::<Value>().await.unwrap();
        // Without the handler's output the answer says nothing about the warning.
        assert!(v["output"].is_object(), "{v}");
        codes(&v["output"]).contains(&"no_export".to_string())
    };
    // An item of a batch stands in the log with its batch (ADR 0056), in every export of it.
    let regel = json!({ "rule": { "name": "Sammel", "kind": "automatisierung", "trigger": "case.ready",
        "action": { "command": "webhook.send", "payload": {} } } });
    let regel = i.ok(&t, &m, "rule.create", regel).await["rule_id"].clone();
    let bestaetigung = decuma_core::Uuid::new_v4();
    sqlx::query(
        "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
         select mandant_id, $1, id, 'webhook.send', '{}', 'Regel Sammel', 'offen', now() from regel where id = $2",
    )
    .bind(bestaetigung)
    .bind(regel.as_str().unwrap().parse::<decuma_core::Uuid>().unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let batch = i
        .ok(
            &t,
            &m,
            "command.batch",
            json!({ "command": "confirmation.reject", "items": [{ "payload": { "bestaetigung_id": bestaetigung } }] }),
        )
        .await;
    assert_eq!(batch["done"], 1, "{batch}");
    let batch = format!("\"batch_id\" : {}", batch["batch_id"]);
    for name in ["mandant.export", "beleg.export_zip"] {
        let key = i
            .ok(
                &ohne,
                &m,
                "api_key.create",
                json!({ "name": name, "approval_classes": [] }),
            )
            .await["token"]
            .as_str()
            .unwrap()
            .to_string();
        for tk in [&ohne, &key] {
            let r = i.ok(tk, &m, name, json!({})).await;
            assert_eq!(r["payroll_included"], false, "{r}");
            assert!(codes(&r).contains(&"export_without_payroll".to_string()), "{r}");
            let (s, datei, zip) = laden(tk.clone(), url(&r)).await;
            assert_eq!(s, 200);
            assert!(datei.contains("-ohne-lohn-"), "{datei}");
            let dateien = zip_dateien(&zip);
            assert!(dateien.contains_key("OHNE-LOHN.txt"));
            let manifest: Value = serde_json::from_slice(&dateien["manifest.json"]).unwrap();
            assert_eq!(
                (&manifest["complete"], &manifest["payroll_included"]),
                (&json!(false), &json!(false))
            );
            assert!(
                manifest["without_payroll"]["note_de"]
                    .as_str()
                    .unwrap()
                    .contains("nicht vollständig")
            );
            let lecks: Vec<String> = dateien
                .iter()
                .filter_map(|(n, b)| leck(n.as_bytes()).or_else(|| leck(b)).map(|g| format!("{n}: {g}")))
                .collect();
            assert!(lecks.is_empty(), "{name}: {}", lecks.join("\n"));
            // No file of theirs goes along (a row may name its hash).
            for h in [&zettel, &lose, &auszug, &import] {
                assert!(!dateien.keys().any(|n| n.contains(h.as_str())), "{name}: {h}");
            }
            assert!(
                dateien.keys().any(|n| n.contains(&quittung)),
                "{name}: the ordinary receipt is there"
            );
            if name == "beleg.export_zip" {
                let weg = manifest["without_payroll"]["belege_left_out"].as_array().unwrap();
                assert_eq!(weg.len(), 4, "three bank files and the payslip: {weg:?}");
            }
        }
    }

    assert!(warnt().await, "only exports without payroll so far");
    // The complete exports hold each secret, or the search above proves nothing.
    let r = i.ok(&t, &m, "mandant.export", json!({})).await;
    assert_eq!(r["payroll_included"], true);
    assert!(!warnt().await, "the complete export of today");
    let (_, name, zip) = laden(t.clone(), url(&r)).await;
    assert!(!name.contains("ohne-lohn"), "{name}");
    let voll = zip_dateien(&zip);
    assert!(String::from_utf8_lossy(&voll["verlauf/command_log.jsonl"]).contains(&batch));
    let manifest: Value = serde_json::from_slice(&voll["manifest.json"]).unwrap();
    assert_eq!(
        (&manifest["complete"], &manifest["payroll_included"]),
        (&json!(true), &json!(true))
    );
    let alles: String = voll
        .iter()
        .map(|(n, b)| format!("{n} {}", String::from_utf8_lossy(b)))
        .collect();
    for g in &geheim {
        assert!(alles.contains(g.as_str()), "{g} is not in the complete export");
    }

    // What is not payroll is all there: the Buchungen, Belege and history entries the member reads.
    let r = i.ok(&ohne, &m, "mandant.export", json!({})).await;
    let (_, _, zip) = laden(ohne.clone(), url(&r)).await;
    let teil = zip_dateien(&zip);
    assert!(String::from_utf8_lossy(&teil["verlauf/command_log.jsonl"]).contains(&batch));
    let tabelle = |d: &std::collections::BTreeMap<String, Vec<u8>>, t: &str| -> Vec<Value> {
        serde_json::from_slice(&d[&format!("tabellen/{t}.json")]).unwrap()
    };
    let spalte =
        |v: Vec<Value>, k: &str| -> std::collections::BTreeSet<String> { v.iter().map(|z| z[k].to_string()).collect() };
    let alle_seiten = json!({ "per_page": 200 });
    for (query, feld, tab, spalte_) in [
        ("journal.list", "buchung_id", "buchung", "id"),
        ("history.list", "seq", "command_log", "seq"),
    ] {
        let (_, v) = i.q(&ohne, &m, query, alle_seiten.clone()).await;
        let mut gelesen = spalte(v["rows"].as_array().unwrap().clone(), feld);
        let mut exportiert = spalte(tabelle(&teil, tab), spalte_);
        if tab == "command_log" {
            // The export itself is written after it read; entries of the test since then too.
            let n = exportiert.len();
            for x in sqlx::query_scalar::<_, i64>(
                "select seq from command_log where command in ('datev.export', 'check.export')",
            )
            .fetch_all(&pool)
            .await
            .unwrap()
            {
                assert!(gelesen.remove(&x.to_string()), "history.list names it");
            }
            gelesen.retain(|s| exportiert.contains(s) || s.parse::<usize>().unwrap() <= n);
            exportiert.retain(|s| gelesen.contains(s) || s.parse::<usize>().unwrap() <= n);
        }
        assert_eq!(gelesen, exportiert, "{query} and table {tab}");
    }
    assert!(spalte(tabelle(&teil, "buchung"), "id").contains(&format!("\"{gebuehr}\"")));
    let (_, v) = i.q(&ohne, &m, "beleg.get", json!({ "beleg_id": quittung_beleg })).await;
    assert!(v.to_string().contains(&quittung), "{v}");
    for t in &zeilen {
        let (a, b) = (tabelle(&voll, t), tabelle(&teil, t));
        assert!(
            b.len() <= a.len() || ["command_log", "command_attempt", "event"].contains(&t.as_str()),
            "{t}"
        );
        // Tables payroll never reaches here are complete.
        if [
            "mandant",
            "betrieb",
            "bankkonto",
            "geschaeftspartner",
            "stammdaten_verlauf",
            "kontenplan",
            "zugriff",
            "webhook",
        ]
        .contains(&t.as_str())
        {
            assert_eq!(a, b, "{t}");
        }
        let csv = String::from_utf8_lossy(&teil[&format!("tabellen/{t}.csv")])
            .lines()
            .count();
        assert!(csv > b.len(), "{t}.csv has its header and the rows");
    }
    for t in &lohn {
        assert!(!teil.keys().any(|n| n.starts_with(&format!("tabellen/{t}."))), "{t}");
    }

    // The independent script never calls the part complete.
    let pfad = std::env::temp_dir().join(format!("decuma-ohne-lohn-{}.zip", decuma_core::Uuid::new_v4().simple()));
    std::fs::write(&pfad, &zip).unwrap();
    let out = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/verify_export.py"))
        .arg(&pfad)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(3), "{stdout}");
    assert!(
        stdout.contains("NOT COMPLETE: payroll is left out") && stdout.contains("entries checked one by one"),
        "{stdout}"
    );
    // Nor after someone relabels its manifest.
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(&pfad).unwrap());
        for (n, b) in &teil {
            w.start_file(n.as_str(), zip::write::SimpleFileOptions::default())
                .unwrap();
            let b = if n == "manifest.json" {
                let mut v: Value = serde_json::from_slice(b).unwrap();
                v["complete"] = json!(true);
                v["payroll_included"] = json!(true);
                v.as_object_mut().unwrap().remove("without_payroll");
                serde_json::to_vec(&v).unwrap()
            } else {
                b.clone()
            };
            std::io::Write::write_all(&mut w, &b).unwrap();
        }
        w.finish().unwrap();
    }
    let out = std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/verify_export.py"))
        .arg(&pfad)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&pfad);
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stdout));

    // A reference made with the right downloads nothing once the right is gone.
    let r = i.ok(&mit, &m, "mandant.export", json!({})).await;
    assert_eq!(r["payroll_included"], true);
    i.ok(
        &t,
        &m,
        "access.set_permissions",
        json!({ "access_id": mit_zugriff, "permissions": { "verwalten": true, "lohn": false } }),
    )
    .await;
    assert_eq!(laden(mit.clone(), url(&r)).await.0, 404);

    // DATEV and audit: refused for a period with payroll, with the way out; a period without it is
    // the same complete file the Inhaber gets.
    for name in ["datev.export", "check.export"] {
        let (s, r) = i
            .cmd(&ohne, &m, name, json!({ "von": "2026-01-01", "bis": "2026-01-31" }))
            .await;
        assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{name}: {r}");
        assert!(r["detail"].as_str().unwrap().contains("Salden"), "{r}");
        let ruhig = json!({ "von": "2026-01-01", "bis": "2026-01-20" });
        let (so, o) = i.cmd(&ohne, &m, name, ruhig.clone()).await;
        let (si, e) = i.cmd(&t, &m, name, ruhig).await;
        assert_eq!((so, si), (200, 200), "{name}: {o} {e}");
        assert_eq!(o["files"], e["files"], "{name}");
    }
    // Every table of the catalogue: a row planted in it that names a payroll Buchung is left out.
    let mut con = pool.acquire().await.unwrap();
    sqlx::raw_sql("set session_replication_role = replica")
        .execute(&mut *con)
        .await
        .unwrap();
    let lohn_buchung: String = sqlx::query_scalar("select unnest(buchungen)::text from lohnlauf limit 1")
        .fetch_one(&mut *con)
        .await
        .unwrap();
    // The Mandant's own row, and a table without a column that could name anything.
    const OHNE_PLATZ: [&str; 2] = ["mandant", "eingang_webhook"];
    let (mut gepflanzt, mut nicht) = (vec![], vec![]);
    for t in zeilen.iter().filter(|t| !OHNE_PLATZ.contains(&t.as_str())) {
        let spalten: Vec<(String, String, bool)> = sqlx::query_as(
            "select column_name::text, udt_name::text, is_nullable = 'NO' and column_default is null and is_identity = 'NO' and is_generated = 'NEVER'
             from information_schema.columns where table_schema = 'public' and table_name = $1 and is_generated = 'NEVER' and is_identity = 'NO'
             order by ordinal_position",
        )
        .bind(t)
        .fetch_all(&mut *con)
        .await
        .unwrap();
        let ziel = ["jsonb", "text", "uuid"]
            .iter()
            .find_map(|u| spalten.iter().find(|s| s.1 == *u && s.0 != "mandant_id"))
            .unwrap_or_else(|| panic!("{t} has no place for a reference"));
        let (mut namen, mut werte) = (vec![], vec![]);
        for (name, typ, pflicht) in &spalten {
            let wert = if name == "mandant_id" {
                format!("'{m}'")
            } else if name == &ziel.0 {
                match typ.as_str() {
                    "jsonb" => format!("'{{\"x\": [\"{lohn_buchung}\"]}}'"),
                    "text" => format!("'x {lohn_buchung}'"),
                    _ => format!("'{lohn_buchung}'"),
                }
            } else if !pflicht {
                continue;
            } else {
                match typ.as_str() {
                    "uuid" => "gen_random_uuid()".into(),
                    "int2" | "int4" | "int8" => "(random() * 30000 + 1000)::int".into(),
                    "numeric" => "1".into(),
                    "bool" => "false".into(),
                    "date" => "'2026-06-01'".into(),
                    "timestamptz" => "'2026-06-01T10:00:00Z'".into(),
                    "bytea" => "sha256(gen_random_uuid()::text::bytea)".into(),
                    "jsonb" => "'{}'".into(),
                    x if x.starts_with('_') => "'{}'".into(),
                    "text" | "varchar" => "gen_random_uuid()::text".into(),
                    _ => "'x'".into(),
                }
            };
            namen.push(format!("\"{name}\""));
            werte.push(wert);
        }
        let checks: Vec<String> = sqlx::query_scalar(
            "select conname::text from pg_constraint where conrelid = $1::regclass and contype = 'c'",
        )
        .bind(format!("\"{t}\""))
        .fetch_all(&mut *con)
        .await
        .unwrap();
        for c in checks {
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "alter table \"{t}\" drop constraint \"{c}\""
            )))
            .execute(&mut *con)
            .await
            .unwrap();
        }
        // A table of one row per Mandant (its settings, written at mandant.create): that row gives way.
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "delete from \"{t}\" where mandant_id = '{m}' and (select array_agg(a.attname::text) from pg_index i
               join pg_attribute a on a.attrelid = i.indrelid and a.attnum = any(i.indkey)
              where i.indrelid = '\"{t}\"'::regclass and i.indisprimary) = array['mandant_id']"
        )))
        .execute(&mut *con)
        .await
        .unwrap();
        let sql = format!(
            "insert into \"{t}\" ({}) values ({})",
            namen.join(", "),
            werte.join(", ")
        );
        match sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone())).execute(&mut *con).await {
            Ok(_) => gepflanzt.push(t.clone()),
            Err(e) => nicht.push(format!("{sql}: {e}")),
        }
    }
    assert!(nicht.is_empty(), "{}", nicht.join("\n"));
    let r = i.ok(&ohne, &m, "mandant.export", json!({})).await;
    let (_, _, zip) = laden(ohne.clone(), url(&r)).await;
    let teil = zip_dateien(&zip);
    for t in gepflanzt {
        for ext in ["json", "csv"] {
            let b = &teil[&format!("tabellen/{t}.{ext}")];
            assert!(!String::from_utf8_lossy(b).contains(&lohn_buchung), "{t}.{ext}");
        }
    }
    i.ende().await;
}

/// Queries whose figures are totals of the books or of the bank, payroll included (ADR 0040: the
/// aggregates stay complete), with the reason: an amount of a payroll Buchung may equal one of them.
/// Never an id, a name, an account or a text.
const AGGREGATES: &[(&str, &str)] = &[
    ("attention.list", "bank lines: the amount is the bank's"),
    ("bank_transaction.get", "bank lines: the amount is the bank's"),
    ("bank_transaction.list", "bank lines: the amount is the bank's"),
    (
        "cash_book.get",
        "cash lines: the amount is the box's (the id of the Buchung reads not_found)",
    ),
    ("cash_box.list", "the balance of the box"),
    ("chart_of_accounts.get", "balances"),
    (
        "closing.proposals",
        "balances of Konten (the Anlagenverzeichnis against the Journal)",
    ),
    ("closing.workbook", "balances"),
    ("distribution.available", "balances"),
    ("jahresabschluss.get", "balances"),
    (
        "konto.ledger_sheet",
        "one neutral line per payroll month and kind, balances",
    ),
    ("report.balance_sheet", "balances"),
    ("report.bwa", "sums of Konten"),
    ("report.cost_centers", "sums of Konten"),
    ("report.liquidity", "one neutral line per payroll month and kind"),
    ("report.overview", "sums of Konten"),
    ("report.profit_and_loss", "sums of Konten"),
    ("report.trial_balance", "sums of Konten"),
    ("year.balance_carryforward", "balances"),
];

/// Queries no payload of this test answers with 200 even for the Inhaber, with the reason why they
/// hold no payroll row.
const NOT_REACHED: &[(&str, &str)] = &[
    ("filing.file", "a form: figures by its Kennzahlen, totals of Konten"),
    (
        "filing.input_sheet",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    ("ebilanz.file", "a form: figures by its Kennzahlen, totals of Konten"),
    ("euer.get", "a form: figures by its Kennzahlen, totals of Konten"),
    (
        "feststellungserklaerung.get",
        "a Personengesellschaft, the seed is a GmbH; its payment list reads 'Lohn' for the text of a payroll Buchung",
    ),
    (
        "kapitalertragsteuer_anmeldung.get",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "dauerfristverlaengerung.get",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "zusammenfassende_meldung.file",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "zusammenfassende_meldung.get",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "zusammenfassende_meldung.input_sheet",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "opening_balance_sheet.export_ebilanz",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "opening_balance_sheet.get",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "disclosure.proposal",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "closing.feststellungsbeschluss",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "formation.fragebogen_file",
        "a form: figures by its Kennzahlen, totals of Konten",
    ),
    (
        "invoice.files",
        "invoices and offers the Mandant wrote, and their series",
    ),
    ("invoice.get", "invoices and offers the Mandant wrote, and their series"),
    (
        "invoice.preview",
        "invoices and offers the Mandant wrote, and their series",
    ),
    (
        "invoice.xml_copy",
        "invoices and offers the Mandant wrote, and their series",
    ),
    ("quote.get", "invoices and offers the Mandant wrote, and their series"),
    (
        "recurring_invoice.get",
        "invoices and offers the Mandant wrote, and their series",
    ),
    (
        "dunning_case.get",
        "invoices and offers the Mandant wrote, and their series",
    ),
    ("recurring_expense.get", "a recurring expense with its own Buchungen"),
    (
        "bescheid.comparison",
        "a Bescheid, a resolution or a submission as recorded",
    ),
    ("bescheid.get", "a Bescheid, a resolution or a submission as recorded"),
    (
        "distribution.certificate_data",
        "a Bescheid, a resolution or a submission as recorded",
    ),
    (
        "distribution.certificates",
        "a Bescheid, a resolution or a submission as recorded",
    ),
    (
        "distribution.get_resolution",
        "a Bescheid, a resolution or a submission as recorded",
    ),
    ("submission.get", "a Bescheid, a resolution or a submission as recorded"),
    (
        "est.bescheid_comparison",
        "the household of a natural person, no Betrieb with payroll",
    ),
    (
        "est.get_filing",
        "the household of a natural person, no Betrieb with payroll",
    ),
    (
        "est.input_sheet",
        "the household of a natural person, no Betrieb with payroll",
    ),
    (
        "tax_return.cards",
        "the household of a natural person, no Betrieb with payroll",
    ),
    (
        "tax_return.effect",
        "the household of a natural person, no Betrieb with payroll",
    ),
    (
        "tax_return.questions",
        "a plan from the typed situation and the rule data, else the stored one of a natural person's household",
    ),
    (
        "bank_file.recognize",
        "the caller's own file read back and the saved column profile, no rows of the books",
    ),
    (
        "tax_return.get",
        "the household of a natural person, no Betrieb with payroll",
    ),
    (
        "home_office.get_days",
        "the household of a natural person, no Betrieb with payroll",
    ),
    ("bank_connection.accounts", "the accounts of the bank port, no lines"),
    (
        "bank_connection.preparation",
        "a state of the consent port for a pending Bankzugang, none in this instance",
    ),
    (
        "bank_connection.banks",
        "the banks a provider of the consent port offers, none in this instance",
    ),
    (
        "migration.analysis",
        "the books of the earlier program, before payroll here",
    ),
    ("notification.fristen_due", "run by the installation only"),
    ("oauth.request", "a sign-in flow, no rows of the books"),
    ("invitation.get", "a sign-in flow, no rows of the books"),
];

/// Optional fields of queries that change no row and no field of the answer, with the reason.
const OPTIONAL_PLAIN: &[(&str, &str)] = &[
    ("sorting", "the order of the rows"),
    ("filter", "fewer of the rows"),
    ("page", "the rows of per_page 500 in parts"),
    ("idempotency_key", "a check is not stored"),
    ("origin", "who asks for it"),
    ("rationale", "why it is asked"),
    ("betrieb_id", "fewer of the rows"),
    ("cost_center_id", "fewer of the rows"),
    ("selection", "fewer of the Buchungen"),
    ("home_tax_office", "a name typed into a guide"),
    ("management_tax_office", "a name typed into a guide"),
];

/// Values for an optional field of a query: those its schema names (an enum, yes and no), a day, a
/// number, an amount, or those known by its name. None: a text nobody can make values for.
fn optionale(name: &str, feld: &Value) -> Vec<Value> {
    match name {
        "per_page" | "count" | "je_art" | "horizon_days" => {
            return vec![json!(if name == "je_art" { 100 } else { 500 })];
        }
        "von" | "since" => return vec![json!("2026-01-01")],
        "nach" => return vec![json!(0)],
        "kind" => {
            return [
                "page",
                "beleg",
                "invoice",
                "contact",
                "buchung",
                "bank_transaction",
                "kb",
            ]
            .map(|x| json!(x))
            .to_vec();
        }
        "query" | "reason" => return vec![json!("a")],
        "role" => return vec![json!("bank"), json!("kreditor")],
        "direction" => return vec![json!("ausgabe"), json!("einnahme")],
        "types" => return vec![json!(["beleg.reading_outcome", "case.ready"])],
        "areas" => return vec![json!([])],
        "seite" => return vec![json!(1)],
        _ => {}
    }
    let mut out = vec![];
    for teil in ["anyOf", "oneOf"] {
        for s in feld[teil].as_array().into_iter().flatten() {
            out.extend(optionale(name, s));
        }
    }
    out.extend(
        feld["enum"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|x| !x.is_null())
            .cloned(),
    );
    out.extend(feld.get("const").cloned());
    let typ = |t: &str| feld["type"] == t || feld["type"].as_array().is_some_and(|l| l.iter().any(|x| x == t));
    if typ("boolean") {
        out.extend([json!(true), json!(false)]);
    } else if feld["format"] == "date" {
        out.push(json!(if name.ends_with("von") {
            "2026-01-01"
        } else {
            "2026-12-31"
        }));
    } else if typ("integer") && name != "year" {
        out.push(json!(1));
    } else if typ("number") {
        out.push(json!("1.00"));
    }
    out
}

/// The registry guard of "Sieht Lohn" (ADR 0040): EVERY query of a Mandant, with payloads made from
/// its schema, for a member without the right and a key of theirs: no payroll id, name, account,
/// text or amount. A new query is called by itself; one whose payload cannot be made fails here
/// until `werte` or `NOT_REACHED` names it. The default run calls each query once (the first payload
/// it answers) as the member and as the Inhaber's Agent without payroll; the on-demand sweep below
/// calls every payload as all four callers.
#[tokio::test]
async fn every_query_hides_payroll_without_the_right() {
    payroll_sweep(false).await;
}

/// The full sweep of the registry guard: every payload of every query as the member, the member's key,
/// the member's Agent and the Inhaber's Agent without payroll (about 270 s alone).
#[tokio::test]
async fn slow_every_query_hides_payroll_for_every_payload_and_caller() {
    payroll_sweep(true).await;
}

async fn payroll_sweep(voll: bool) {
    let (i, vars) = seeded("2026-12-31T18:00:00Z", Some("muster-gmbh-lohn")).await;
    let m = vars["mandant"].clone();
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
    let pool = decuma_store::connect_with(i.db.admin.clone()).await.unwrap();
    let eins = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(sql)
                .fetch_one(&pool)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"))
        }
    };
    let tun = |sql: &'static str, p: Vec<String>| {
        let pool = pool.clone();
        async move {
            let mut q = sqlx::query(sql);
            for x in p {
                q = q.bind(x);
            }
            let n = q
                .execute(&pool)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"))
                .rows_affected();
            assert!(n > 0, "{sql}");
        }
    };
    // Where payroll stands beyond its own tables. Corrections of two payments by hand, each with an
    // Eigenbeleg of its own: one leaves an open item of a partner, one lies on an asset Konto.
    let mut korrekturen = vec![];
    for (monat, konto, betrag) in [("2026-11-01", "3300", "4711.22"), ("2026-10-01", "0135", "4712.33")] {
        let b: String = sqlx::query_scalar(
            "select buchung_id::text from lohn_zahlung where monat = $1::date and schluessel like 'nettolohn-%'
             order by schluessel limit 1",
        )
        .bind(monat)
        .fetch_one(&pool)
        .await
        .unwrap();
        let zeilen = if konto == "3300" {
            json!([{ "konto": "3720", "side": "debit", "amount": betrag }, { "konto": konto, "side": "credit", "amount": betrag }])
        } else {
            json!([{ "konto": konto, "side": "debit", "amount": betrag }, { "konto": "1800", "side": "credit", "amount": betrag }])
        };
        let eigen =
            json!({ "rationale": "KANARIE Grund", "empfaenger": "KANARIE Empfaenger", "zweck": "KANARIE Zweck" });
        let neu = json!({ "buchung": { "date": "2026-11-30", "text": format!("KANARIE {konto}"), "rows": zeilen, "eigenbeleg": eigen } });
        let r = i
            .ok(&t, &m, "buchung.correct", json!({ "buchung_id": b, "neu": neu }))
            .await;
        korrekturen.push(r["buchung_id"].as_str().unwrap().to_string());
    }
    let partner = i
        .ok(
            &t,
            &m,
            "business_partner.create",
            json!({ "name": "Papier Muster KG", "roles": ["lieferant"] }),
        )
        .await["business_partner_id"]
        .as_str()
        .unwrap()
        .to_string();
    tun(
        "insert into buchung_partner (mandant_id, buchung_id, geschaeftspartner_id)
         select mandant_id, id, $2::uuid from buchung where id = $1::uuid",
        vec![korrekturen[0].clone(), partner.clone()],
    )
    .await;
    let kasse = i
        .ok(
            &t,
            &m,
            "cash_box.create",
            json!({ "name": "Kasse", "anfangsbestand": "0.00", "opened_on": "2026-01-01" }),
        )
        .await["kasse_id"]
        .as_str()
        .unwrap()
        .to_string();
    tun(
        "insert into kassenbuch_eintrag (mandant_id, id, kasse_id, nummer, datum, erfasst_am, art, betrag, text, buchung_id, actor)
         select mandant_id, gen_random_uuid(), $2::uuid, 1, '2026-11-30', now(), 'betriebsausgabe', -4713.44, 'KANARIE Kasse', id, '{}'
         from buchung where id = $1::uuid",
        vec![korrekturen[1].clone(), kasse.clone()],
    )
    .await;
    // A correction captured from a case.
    tun(
        "with v as (
           insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
           select mandant_id, gen_random_uuid(), betrieb_id, 'gebucht', now(), '{}', now() from buchung where id = $1::uuid
           returning id)
         insert into buchung (mandant_id, id, betrieb_id, nummer, datum, text, korrektur_von, vorgang_id, erfassung, erstellt_am, actor)
         select b.mandant_id, gen_random_uuid(), b.betrieb_id, (select max(nummer) + 1 from buchung), b.datum, 'KANARIE Fall', b.id, v.id,
           '{\"belegdaten\": {\"issuer\": \"KANARIE Aussteller\", \"brutto\": \"4715.66\",
              \"rows\": [{\"category\": \"bankgebuehren\", \"brutto\": \"4715.66\"}]}}', now(), b.actor
         from buchung b, v where b.id = $1::uuid",
        vec![korrekturen[0].clone()],
    )
    .await;
    // Files: a payslip filed with a payroll payment, an ordinary receipt, a bank statement.
    let mut hashes = vec![];
    let mut belege = vec![];
    for (text, art) in [
        ("KANARIE Zettel", "sonstiges"),
        ("Quittung", "rechnung"),
        ("KANARIE Auszug", "kontoauszug"),
    ] {
        let r = i
            .http
            .post(format!("{}/v1/files", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .header("content-type", "application/pdf")
            .body(format!("%PDF-1.4\n% {text}\n%%EOF\n"))
            .send()
            .await
            .unwrap();
        let hash = r.json::<Value>().await.unwrap()["hash"].as_str().unwrap().to_string();
        let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [hash] })).await["beleg_id"]
            .as_str()
            .unwrap()
            .to_string();
        let betrag = if text == "KANARIE Zettel" { "4714.55" } else { "11.00" };
        tun(
            "insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder)
             select mandant_id, gen_random_uuid(), id, 'port', '{}', now(), jsonb_build_object(
               'belegart', jsonb_build_object('wert', $2::text, 'zustand', 'gelesen'),
               case when $2 = 'kontoauszug' then 'leistung' else 'aussteller' end, jsonb_build_object('wert', $3::text, 'zustand', 'gelesen'),
               'belegdatum', jsonb_build_object('wert', '2026-11-30', 'zustand', 'gelesen'),
               'brutto', jsonb_build_object('wert', $4::text, 'zustand', 'gelesen'))
             from beleg where id = $1::uuid",
            vec![b.clone(), art.into(), text.into(), betrag.into()],
        )
        .await;
        hashes.push(hash);
        belege.push(b);
    }
    tun(
        "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am)
         select mandant_id, (select buchung_id from lohn_zahlung limit 1), id, now() from beleg where id = $1::uuid",
        vec![belege[0].clone()],
    )
    .await;
    // Cases that hold payroll beside something else: the receipt with a payslip of the same mail, an
    // ordinary Buchung with a payroll correction.
    tun(
        "with v as (select vorgang_id, mandant_id from beleg where id = $1::uuid),
         y as (insert into beleg (mandant_id, id, nummer, identitaet, seiten, ersetzt, eingang_am, vorgang_id)
           select mandant_id, gen_random_uuid(), (select max(nummer) + 1 from beleg), sha256('gemischt'), '{}', '{}', now(), vorgang_id from v returning mandant_id, id),
         d as (insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder)
           select mandant_id, gen_random_uuid(), id, 'port', '{}', clock_timestamp(), jsonb_build_object(
             'aussteller', jsonb_build_object('wert', 'KANARIE gemischt', 'zustand', 'gelesen'),
             'brutto', jsonb_build_object('wert', '4714.55', 'zustand', 'gelesen')) from y)
         insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am)
         select mandant_id, (select buchung_id from lohn_zahlung limit 1), id, now() from y",
        vec![belege[1].clone()],
    )
    .await;
    tun(
        "with v as (
           insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
           select mandant_id, gen_random_uuid(), betrieb_id, 'gebucht', now(), '{}', now() from buchung where id = $1::uuid returning id)
         insert into buchung (mandant_id, id, betrieb_id, nummer, datum, text, korrektur_von, vorgang_id, erstellt_am, actor)
         select b.mandant_id, gen_random_uuid(), b.betrieb_id, (select max(nummer) from buchung) + n.n, b.datum,
           case n.n when 1 then 'KANARIE Fall 2' else 'Büromaterial' end, case n.n when 1 then b.id end, v.id, now(), b.actor
         from buchung b, v, (values (1), (2)) n(n) where b.id = $1::uuid",
        vec![korrekturen[0].clone()],
    )
    .await;
    // What the reading of the statement asked and reported.
    tun(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         select mandant_id, gen_random_uuid(), vorgang_id, 'reading_question', '[]', 'offen', now(), '{\"frage_de\": \"KANARIE Frage\", \"zeile\": \"KANARIE\"}'
         from beleg where id = $1::uuid",
        vec![belege[2].clone()],
    )
    .await;
    tun(
        "insert into event (mandant_id, seq, id, type, payload, at, log_seq)
         select mandant_id, seq + 1, gen_random_uuid(), 'beleg.reading_outcome', jsonb_build_object('beleg_id', $1::text,
           'outcome', jsonb_build_object('outcome', 'not_a_beleg', 'reason', 'KANARIE')), at, log_seq
         from event where mandant_id = $2::uuid order by seq desc limit 1",
        vec![belege[2].clone(), m.clone()],
    )
    .await;
    // What a person corrected in it, in the log.
    tun(
        "insert into command_log (mandant_id, seq, at, actor, command, payload, result, prev_hash, hash)
         select mandant_id, seq + 1, at, actor, 'beleg_data.correct',
           '{\"belegdaten\": {\"belegart\": \"kontoauszug\", \"leistung\": \"KANARIE Auszug\"}}', '{}', hash, sha256('x')
         from command_log where mandant_id = $1::uuid order by seq desc limit 1",
        vec![m.clone()],
    )
    .await;
    // A line of the bank that names nobody, with the amount of a payroll payment not linked yet.
    tun(
        "insert into bankumsatz select (jsonb_populate_record(u, jsonb_build_object('id', gen_random_uuid(),
           'kennung', '\\x' || repeat('ee', 32), 'position', 910, 'name', null, 'iban', null, 'verwendungszweck', 'Überweisung',
           'ende_zu_ende_referenz', null, 'bankreferenz', 'REF-910', 'buchungstag', z.datum, 'valuta', z.datum, 'betrag', -z.betrag))).*
         from bankumsatz u, lohn_zahlung z
         where z.schluessel like 'nettolohn-%' and z.monat = '2026-06-01'
           and not exists (select 1 from zuordnung o where o.buchung_id = z.buchung_id)
           and u.id = (select umsatz_id from zuordnung limit 1) order by z.schluessel limit 1",
        vec![],
    )
    .await;
    // The file of the bank delivery that holds the net wage.
    let lieferung =
        eins("select encode(seiten[1], 'hex') from beleg where id = (select u.beleg_id from bankumsatz u join zuordnung z on z.umsatz_id = u.id limit 1)")
            .await;
    let (ohne, zugriff) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    let regel = json!({ "rule": { "name": "Regel", "kind": "automatisierung", "trigger": "buchung.posted",
        "action": { "command": "buchung.storno", "payload": { "buchung_id": korrekturen[0] } } } });
    let regel = i.ok(&t, &m, "rule.create", regel).await["rule_id"].clone();
    decuma_server::zweiter_faktor_einschalten(&i.app, &ohne, PASSWORT)
        .await
        .unwrap();
    let schluessel = i
        .ok(
            &ohne,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();

    // What is payroll, from the database: ids of Buchungen, Eigenbelege and their only evidence, the
    // names and accounts of the employees, and the amounts of payroll lines that occur in no other.
    let geheim: Vec<String> = sqlx::query_scalar(
        "with recursive l(id) as (select unnest(buchungen) from lohnlauf union select buchung_id from lohn_zahlung
           union select b.id from buchung b join l on b.storno_von = l.id or b.korrektur_von = l.id)
         select id::text from l union select beleg_id::text from lohnlauf union select id::text from arbeitnehmer
         union select bb.beleg_id::text from buchung_beleg bb where not exists (select 1 from bankumsatz u where u.beleg_id = bb.beleg_id)
           group by bb.beleg_id having bool_and(bb.buchung_id in (select id from l))
         union select name from arbeitnehmer union select iban from arbeitnehmer_bankverbindung where iban is not null
         union select v.id::text from vorgang v where not exists (select 1 from buchung b where b.vorgang_id = v.id and b.id not in (select id from l))
           and not exists (select 1 from beleg y where y.vorgang_id = v.id and y.id <> all(array(
             select bb.beleg_id from buchung_beleg bb group by bb.beleg_id having bool_and(bb.buchung_id in (select id from l)))))
           and (exists (select 1 from buchung b where b.vorgang_id = v.id) or exists (select 1 from beleg y where y.vorgang_id = v.id))",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let mut geheim: Vec<String> = geheim.into_iter().filter(|g| !g.is_empty()).collect();
    geheim.extend(["KANARIE", "Löhne und Gehälter 2026", "Lohnabrechnung 2026"].map(String::from));
    let mut betraege: Vec<String> = sqlx::query_scalar(
        "with recursive l(id) as (select unnest(buchungen) from lohnlauf union select buchung_id from lohn_zahlung
           union select b.id from buchung b join l on b.storno_von = l.id or b.korrektur_von = l.id)
         select distinct z.betrag::text from buchungszeile z where z.buchung_id in (select id from l)
           and z.betrag not in (select y.betrag from buchungszeile y where y.buchung_id not in (select id from l))",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    betraege.extend(["4713.44", "4714.55", "4715.66"].map(String::from));
    // Also as a text prints them.
    let deutsch: Vec<String> = betraege
        .iter()
        .map(|b| {
            decuma_commands::Sprache::De
                .eur(b.parse().unwrap())
                .replace("\u{a0}€", "")
                .replace(" €", "")
        })
        .collect();
    betraege.extend(deutsch);
    let leck = |name: &str, v: &Value| -> Vec<String> {
        let s = v.to_string();
        let mut l: Vec<String> = geheim
            .iter()
            .filter(|g| s.contains(g.as_str()))
            .filter(|g| name != "cash_book.get" || g.parse::<decuma_core::Uuid>().is_err())
            .cloned()
            .collect();
        if !AGGREGATES.iter().any(|(n, _)| *n == name) {
            // An amount stands alone: 5000.00 is no part of 25000.00.
            let ziffer = |c: char| c.is_ascii_digit();
            l.extend(
                betraege
                    .iter()
                    .filter(|g| s.match_indices(g.as_str()).any(|(n, _)| !s[..n].ends_with(ziffer)))
                    .cloned(),
            );
        }
        l
    };

    let faelle: Vec<String> = sqlx::query_scalar("select id::text from vorgang")
        .fetch_all(&pool)
        .await
        .unwrap();
    let fragen: Vec<String> = sqlx::query_scalar("select id::text from rueckfrage")
        .fetch_all(&pool)
        .await
        .unwrap();
    let umsaetze: Vec<String> = sqlx::query_scalar("select id::text from bankumsatz")
        .fetch_all(&pool)
        .await
        .unwrap();
    let bankkonten: Vec<String> = sqlx::query_scalar("select id::text from bankkonto")
        .fetch_all(&pool)
        .await
        .unwrap();
    // The payloads: every required field from its name, one payload per value of a name.
    let werte = |name: &str| -> Vec<Value> {
        match name {
            "year" | "geschaeftsjahr" => vec![json!(2026)],
            "month" | "period" => vec![json!("2026-11")],
            "date" | "datum" | "am" => vec![json!("2026-12-30")],
            "von" => vec![json!("2026-01-01")],
            "bis" => vec![json!("2026-12-31")],
            "konto" => vec![
                json!("1800"),
                json!("3720"),
                json!("3300"),
                json!("0135"),
                json!("6020"),
            ],
            "text" => vec![json!("KANARIE"), json!("Anna"), json!("4711.22")],
            "kasse_id" => vec![json!(kasse)],
            "bank_account_id" => bankkonten.iter().map(|x| json!(x)).collect(),
            "business_partner_id" => vec![json!(partner)],
            "open_item_id" => vec![json!(korrekturen[0])],
            "buchung_id" => korrekturen.iter().map(|k| json!(k)).collect(),
            "beleg_id" => belege.iter().map(|b| json!(b)).collect(),
            "hash" => hashes.iter().chain([&lieferung]).map(|h| json!(h)).collect(),
            "meldung" => vec![json!("ustva-2026-12"), json!("ustva-2026-11"), json!("zm-2026-11")],
            "command" => vec![json!("buchung.storno"), json!("bank_transaction.assign")],
            "payload" => vec![
                json!({ "buchung_id": korrekturen[0] }),
                json!({ "bank_transaction_id": umsaetze[0], "posten": [] }),
            ],
            "steuer" => vec![json!("1000.00")],
            "access_id" => vec![json!(zugriff)],
            "rule_id" => vec![regel.clone()],
            "currency" => vec![json!("USD")],
            "activity" => vec![json!("handel")],
            "art" => vec![json!("kontenrahmen")],
            "kennung" => vec![json!("SKR04")],
            "meldungsart" => vec![json!("umsatzsteuer_voranmeldung")],
            "abschnitt" => vec![json!("arbeitnehmer")],
            "rule" => vec![
                json!({ "name": "x", "kind": "automatisierung", "trigger": "buchung.posted",
                "action": { "command": "buchung.storno", "payload": { "buchung_id": "{{buchung_id}}" } } }),
            ],
            _ => vec![],
        }
    };
    let seqs: Vec<i64> = sqlx::query_scalar(
        "select seq from command_log where mandant_id = $1::uuid and (command like 'bank%' or command like 'b%.correct' or command like 'payroll%') order by seq desc limit 12",
    )
    .bind(&m)
    .fetch_all(&pool)
    .await
    .unwrap();
    // A query that leaks under an optional field only: one the schema or the name gives values for is
    // called with them, another fails the guard.
    assert_eq!(
        optionale("mode", &json!({ "enum": ["plain", "full"], "type": "string" })),
        [json!("plain"), json!("full")]
    );
    assert!(optionale("mode", &json!({ "type": ["string", "null"] })).is_empty() && werte("mode").is_empty());
    let mut fehler: Vec<String> = vec![];
    // An Agent of the installation's runtime, acting for an Account (or for none).
    let konto = |email: &'static str| {
        let pool = pool.clone();
        async move {
            decuma_core::AccountId(
                sqlx::query_scalar("select account_id from account where email = $1")
                    .bind(email)
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
            )
        }
    };
    let (mitglied, inhaberin) = (
        konto("ohne.lohn@example.org").await,
        konto("erika.muster@example.com").await,
    );
    let mid = decuma_core::MandantId(m.parse().unwrap());
    // `(account, without payroll)`: an unattended run whose results every member sees reads without
    // "Sieht Lohn", also for the Inhaber.
    let agent = |(fuer, without_payroll): (Option<decuma_core::AccountId>, bool),
                 name: &str,
                 mandant: bool,
                 payload: Value| decuma_commands::Call {
        actor: decuma_commands::Actor::Agent {
            id: decuma_core::Uuid::from_u128(0xa6),
            on_behalf_of: fuer,
            without_payroll,
        },
        session: None,
        address: None,
        sprache: decuma_commands::Sprache::De,
        target: if mandant {
            decuma_commands::Target::Mandant(mid)
        } else {
            decuma_commands::Target::Account(fuer.unwrap_or(mitglied))
        },
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    };
    // Payroll itself: the Agent acting for the Inhaber reads it; for the member, or for nobody, it is
    // refused as the member's own call is.
    let namen = |v: &Value| geheim.iter().any(|g| v.to_string().contains(g.as_str()));
    let v = i
        .app
        .exec
        .query(agent((Some(inhaberin), false), "employee.list", true, json!({})))
        .await;
    assert!(v.as_ref().is_ok_and(namen), "{v:?}");
    for fuer in [(Some(mitglied), false), (None, false), (Some(inhaberin), true)] {
        let e = i.app.exec.query(agent(fuer, "employee.list", true, json!({}))).await;
        assert_eq!(
            e.err().map(|e| e.code),
            Some(decuma_commands::Code::NotAllowed),
            "{fuer:?}"
        );
    }
    // For an Account without access to the Mandant it is admitted nowhere, as that Account is not.
    let fremd = Some(decuma_core::AccountId(decuma_core::Uuid::new_v4()));
    let e = i
        .app
        .exec
        .query(agent((fremd, false), "employee.list", true, json!({})))
        .await;
    assert_eq!(e.err().map(|e| e.code), Some(decuma_commands::Code::NotFound));
    let (mut gezaehlt, mut aufrufe) = (0, 0);
    let registry = i.app.exec.registry.clone();
    for e in registry.iter() {
        // Account queries too (the list of Mandanten); an installation's hold no Mandant.
        if e.kind != decuma_commands::Kind::Query || e.scope == decuma_commands::Scope::Installation {
            continue;
        }
        let auf = (e.scope == decuma_commands::Scope::Mandant).then_some(m.as_str());
        if decuma_mandant::richtlinie::ist_lohn(e.name) {
            continue; // the policy refuses these without the right (the crate's own test)
        }
        gezaehlt += 1;
        let schema = decuma_commands::inline_schema(e.payload_schema);
        let pflicht: Vec<String> = schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        let mut payloads = vec![json!({})];
        for f in &pflicht {
            let w: Vec<Value> = match f.as_str() {
                "case_id" => faelle.iter().map(|x| json!(x)).collect(),
                "question_id" => fragen.iter().map(|x| json!(x)).collect(),
                "bank_transaction_id" => umsaetze.iter().map(|x| json!(x)).collect(),
                "seq" => seqs.iter().map(|x| json!(x)).collect(),
                f => werte(f),
            };
            payloads = payloads
                .iter()
                .flat_map(|p| {
                    w.iter().map(move |x| {
                        let mut p = p.clone();
                        p[f.as_str()] = x.clone();
                        p
                    })
                })
                .collect();
        }
        // Optional ones: every value the schema names, else one known here. One that can be neither
        // made nor is known to change nothing fails, as a new query does.
        let basis = payloads.clone();
        for (f, feld) in schema["properties"].as_object().into_iter().flatten() {
            if pflicht.contains(f) || OPTIONAL_PLAIN.iter().any(|(n, _)| n == f) {
                continue;
            }
            let w = match optionale(f, feld) {
                w if !w.is_empty() => w,
                _ => werte(f),
            };
            if w.is_empty() && !NOT_REACHED.iter().any(|(n, _)| *n == e.name) {
                fehler.push(format!("{}: no value for the optional field {f}", e.name));
            }
            // The list parameter `text` reads other rows than the first page; `search` requires it.
            for p in &basis {
                for x in &w {
                    let mut p = p.clone();
                    p[f.as_str()] = x.clone();
                    payloads.push(p);
                }
            }
        }
        let path = format!("/v1/queries/{}", e.name);
        let mut erreicht = false;
        for (nr, p) in payloads.iter().enumerate() {
            let mut jetzt = false;
            if !erreicht {
                erreicht = i.post(&path, Some(&t), auf, p.clone()).await.0 == 200;
                jetzt = erreicht;
            }
            if !voll && !jetzt && nr != 0 {
                continue;
            }
            // The key reads within the member's rights: one call per query shows it. The Agent acting
            // for the member holds the member's rights (rev91a M3), and one acting for the Inhaber without
            // payroll reads as the member does: every call.
            for wer in ["member", "key", "agent", "bot"].into_iter().filter(|w| {
                if voll {
                    nr == 0 || *w != "key"
                } else {
                    *w == "member" || *w == "bot"
                }
            }) {
                aufrufe += 1;
                let (so, vo) = match wer {
                    "member" => i.post(&path, Some(&ohne), auf, p.clone()).await,
                    "key" => i.post(&path, Some(&schluessel), auf, p.clone()).await,
                    _ => match i
                        .app
                        .exec
                        .query(agent(
                            if wer == "bot" {
                                (Some(inhaberin), true)
                            } else {
                                (Some(mitglied), false)
                            },
                            e.name,
                            auf.is_some(),
                            p.clone(),
                        ))
                        .await
                    {
                        Ok(v) => (200, v),
                        Err(x) => (400, json!(format!("{x:?}"))),
                    },
                };
                let mut suche = vo.clone();
                // The content of a file is searched as it is.
                if let Some(c) = vo["content"].as_str()
                    && let Ok(b) = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, c)
                {
                    suche["content"] = json!(String::from_utf8_lossy(&b));
                }
                // What the caller named is no news.
                let mut l = leck(e.name, &suche);
                l.retain(|g| !p.to_string().contains(g.as_str()) || (so == 200 && p.get("text").is_none()));
                // Nor is a payroll row read by its id.
                let id = p.as_object().unwrap().iter().any(|(k, x)| {
                    k.ends_with("_id") && k != "rule_id" && x.as_str().is_some_and(|x| geheim.iter().any(|g| g == x))
                });
                if id && so == 200 {
                    l.push("answered by the id of a payroll row".into());
                }
                if !l.is_empty() {
                    l.truncate(6);
                    fehler.push(format!("{} {p} ({wer}, {so}): {l:?}", e.name));
                }
            }
        }
        if !erreicht && !NOT_REACHED.iter().any(|(n, _)| *n == e.name) {
            let (s, v) = match payloads.first() {
                Some(p) => i.post(&path, Some(&t), auf, p.clone()).await,
                None => (0, json!(pflicht)),
            };
            fehler.push(format!("{}: no payload answered with 200: {s} {v}", e.name));
        }
    }
    // The raw file route reads as file.get does.
    for h in hashes.iter().chain([&lieferung]) {
        for tk in [&ohne, &schluessel] {
            let r = i
                .http
                .get(format!("{}/v1/files/{h}", i.url))
                .bearer_auth(tk)
                .header("decuma-mandant", &m)
                .send()
                .await
                .unwrap();
            let b = r.bytes().await.unwrap();
            let l = leck("file", &json!(String::from_utf8_lossy(&b)));
            if !l.is_empty() {
                fehler.push(format!("GET /v1/files/{h}: {l:?}"));
            }
        }
    }
    // A check of the year-end comes out the same for whoever runs it: it decides the closing.
    let mut staende = vec![];
    for tk in [&t, &ohne] {
        let (_, v) = i.q(tk, &m, "closing.proposals", json!({ "year": 2026 })).await;
        let l = v["checks"].as_array().cloned().unwrap_or_default();
        staende.push(
            l.iter()
                .map(|c| (c["schluessel"].clone(), c["stand"].clone()))
                .collect::<Vec<_>>(),
        );
    }
    assert!(
        staende[0].iter().any(|(k, s)| k == "anlagen" && s == "offen"),
        "{staende:?}"
    );
    if staende[0] != staende[1] {
        fehler.push(format!("closing.proposals: {staende:?}"));
    }
    println!("{gezaehlt} queries, {aufrufe} calls, {} findings", fehler.len());
    assert!(fehler.is_empty(), "{}", fehler.join("\n"));
    i.ende().await;
}

/// Signed in as the Inhaber of the payroll seed, a pool of the owner, and the Mandant.
async fn lohn_seed() -> (I, String, String, sqlx::PgPool) {
    let (i, vars) = seeded("2026-12-31T18:00:00Z", Some("muster-gmbh-lohn")).await;
    let pw = "muster-passwort-2026"; // leakguard: allow (synthetic seed password)
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "erika.muster@example.com", "password": pw }),
        )
        .await;
    let pool = decuma_store::connect_with(i.db.admin.clone()).await.unwrap();
    (
        i,
        r["token"].as_str().unwrap().to_string(),
        vars["mandant"].clone(),
        pool,
    )
}

/// A PDF of the Mandant: its hash.
async fn pdf(i: &I, t: &str, m: &str, text: &str) -> String {
    let r = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(t)
        .header("decuma-mandant", m)
        .header("content-type", "application/pdf")
        .body(format!("%PDF-1.4\n% {text}\n%%EOF\n"))
        .send()
        .await
        .unwrap();
    r.json::<Value>().await.unwrap()["hash"].as_str().unwrap().to_string()
}

/// What an import stores does not depend on who imports ("Sieht Lohn" hides, it never decides): the
/// same cases, questions, links and Buchungen; a payment of payroll is booked once, whether the line
/// has that one candidate, a second one (a rate of a recurring expense, an open item), or a question.
#[tokio::test]
async fn slow_an_import_stores_the_same_for_a_member_without_the_right() {
    let mut zustaende: Vec<Vec<String>> = vec![];
    let mut fehler: Vec<String> = vec![];
    for als_mitglied in [false, true] {
        let (i, t, m, pool) = lohn_seed().await;
        let (ohne, _) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
        let konto = i.q(&t, &m, "bank_account.list", json!({})).await.1["bank_accounts"][0]["bank_account_id"].clone();
        let lieferant = |name: &'static str| {
            let (i, t, m) = (&i, &t, &m);
            async move {
                i.ok(t, m, "business_partner.create", json!({ "roles": ["lieferant"], "name": name, "street": "Leasingweg 1", "postal_code": "12345", "city": "Musterstadt" }))
                    .await["business_partner_id"]
                    .clone()
            }
        };
        // Recorded and not linked: the contributions (2277.50, 2026-12-28) and a net wage (4698.50,
        // 2026-12-30). A rate of a recurring expense has the amount of the second.
        let hash = pdf(&i, &t, &m, "Vertrag V-0001").await;
        let vertrag = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [hash] })).await;
        i.ok(&t, &m, "recurring_expense.create", json!({ "supplier_id": lieferant("Muster Leasing GmbH").await, "category": "miete_mit_ust",
            "brutto": "4698.50", "netto": "3948.32", "steuer": "750.18", "steuersatz": "19", "zeitraum_je_rate": false,
            "angaben": { "issuer_postal_address": "Leasingweg 1, 12345 Musterstadt", "issuer_steuernummer": "Muster-Steuernummer-L",
                "empfaenger": "Muster GmbH", "recipient_postal_address": "Musterstraße 1, 12345 Musterstadt",
                "rechnungsnummer": "V-0001", "leistung": "Leasing einer Maschine" },
            "intervall": "monat", "erster_termin": "2026-12-30", "vertrag_beleg_id": vertrag["beleg_id"], "vertragsdatum": "2026-12-20" })).await;
        decuma_server::takt(&i.app).await;
        // An open item with the amount of the contributions.
        let eigen = json!({ "rationale": "Synthetisch", "empfaenger": "Papier Muster KG", "zweck": "Papier" });
        i.ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-12-30", "text": "Papier Muster KG", "eigenbeleg": eigen,
            "rows": [{ "konto": "6815", "side": "debit", "amount": "2277.50" }, { "konto": "3300", "side": "credit", "amount": "2277.50" }] }),
        )
        .await;
        // A net wage corrected by hand onto Verbindlichkeiten: a payroll open item, a candidate by
        // its name for a line of another amount.
        let netto: String = sqlx::query_scalar(
            "select buchung_id::text from lohn_zahlung where monat = '2026-11-01' and schluessel like 'nettolohn-%' order by schluessel limit 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        i.ok(&t, &m, "buchung.correct", json!({ "buchung_id": netto, "neu": { "buchung": { "date": "2026-11-30", "text": "Muster Nachzahlung",
            "rows": [{ "konto": "3720", "side": "debit", "amount": "1234.56" }, { "konto": "3300", "side": "credit", "amount": "1234.56" }],
            "eigenbeleg": { "rationale": "Synthetisch", "empfaenger": "Muster Nachzahlung", "zweck": "Korrektur" } } } }))
            .await;
        let wer = if als_mitglied { &ohne } else { &t };
        let bekannt: String = sqlx::query_scalar("select bankreferenz from bankumsatz where betrag = -100")
            .fetch_one(&pool)
            .await
            .unwrap();
        let u = i
            .ok(
                wer,
                &m,
                "bank_transaction.deliver",
                json!({ "bank_account_id": konto,
                    "opening_balance": { "amount": "-3059.68", "date": "2026-12-30" },
                    "closing_balance": { "amount": "-13513.18", "date": "2026-12-31" },
                    "umsaetze": [
                        // The line of that day known already.
                        { "posting_date": "2026-12-31", "amount": "-100.00", "name": "Anna Beispiel", "remittance_info": "Vorschuss Januar", "bank_reference": bekannt },
                        { "posting_date": "2026-12-31", "amount": "-2277.50", "name": "Muster-Krankenkasse", "remittance_info": "Beitrag Dezember", "bank_reference": "R1" },
                        { "posting_date": "2026-12-31", "amount": "-4698.50", "name": "Muster Leasing GmbH", "remittance_info": "V-0001", "bank_reference": "R2" },
                        { "posting_date": "2026-12-31", "amount": "-2277.50", "name": "Papier Muster KG", "remittance_info": "Papier", "bank_reference": "R3" },
                        { "posting_date": "2026-12-31", "amount": "-100.00", "name": "Muster Unbekannt", "remittance_info": "Ohne Beleg", "bank_reference": "R4" },
                        { "posting_date": "2026-12-31", "amount": "-1000.00", "name": "Muster Nachzahlung", "remittance_info": "Teilzahlung", "bank_reference": "R5" } ] }),
            )
            .await;
        let ids: Vec<String> = u["bank_transaction_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().into())
            .collect();
        assert_eq!(ids.len(), 5, "{u}");
        let zustand = || {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, String>(
                    "select * from (select 'question ' || r.art || ' ' || coalesce(u.verwendungszweck, '-') || ' ' || r.zustand as x from rueckfrage r
                left join bankumsatz_vorgang b on b.vorgang_id = r.vorgang_id left join bankumsatz u on u.id = b.umsatz_id
             union all select 'case ' || zustand || ' ' || count(*) from vorgang group by zustand
             union all select 'link ' || u.verwendungszweck || ' ' || b.text || ' ' || o.betrag from zuordnung o
                join bankumsatz u on u.id = o.umsatz_id join buchung b on b.id = o.buchung_id
             union all select 'buchung ' || text || ' ' || count(*) from buchung group by text
             union all select 'konto 1800 ' || sum(case when seite = 'soll' then betrag else -betrag end) from buchungszeile where konto = '1800') s order by x",
                )
                .fetch_all(&pool)
                .await
                .unwrap()
            }
        };
        zustaende.push(zustand().await);
        if als_mitglied {
            // The payment of payroll a member does not see keeps its line from being linked elsewhere.
            i.ok(&ohne, &m, "bank_transaction.assign_matching", json!({})).await;
            let danach: Vec<String> = zustand().await;
            fehler.extend(
                danach
                    .iter()
                    .filter(|z| !zustaende[1].contains(z))
                    .map(|z| format!("assign_matching: {z}")),
            );
        }
        if als_mitglied {
            for (wer, a, b) in [("Inhaber", 0, 1), ("member", 1, 0)] {
                let nur = zustaende[a].iter().filter(|z| !zustaende[b].contains(z));
                fehler.extend(nur.map(|z| format!("import, only for the {wer}: {z}")));
            }
            assert!(fehler.is_empty(), "{} differences\n{}", fehler.len(), fehler.join("\n"));
            // The candidates stay hidden; the line is open and asks nothing.
            for id in &ids[..3] {
                let (_, v) = i
                    .q(&ohne, &m, "bank_transaction.get", json!({ "bank_transaction_id": id }))
                    .await;
                assert!(!v.to_string().contains("Lohn") && v["matches"] == false, "{v}");
                assert!(v["case_id"].is_null(), "{v}");
            }
            let (_, l) = i
                .q(&ohne, &m, "bank_transaction.list", json!({ "per_page": 200 }))
                .await;
            for z in l["rows"].as_array().unwrap() {
                assert!(
                    !ids[..3].iter().any(|x| z["bank_transaction_id"] == x.as_str()) || z["matches"] == false,
                    "{z}"
                );
            }
            // Nor is the line booked a second time by the one who cannot see its payment: not as a
            // new capture, not as a rate, not as the answer to a question asked before the payment.
            let (s, r) = i
                .cmd(&ohne, &m, "bank_transaction.assign", json!({ "bank_transaction_id": ids[0],
                    "erfassung": { "eigenbeleg": eigen, "paid": "bank", "belegdaten": { "issuer": "Krankenkasse", "belegdatum": "2026-12-31", "leistungsdatum": "2026-12-31",
                        "rows": [{ "category": "bankgebuehren", "brutto": "2277.50" }] } } }))
                .await;
            assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
            assert!(r.to_string().contains("Inhaber"), "{r}");
            // Also when the hidden candidate has another amount (a payroll open item named like it).
            let (s, r) = i
                .cmd(&ohne, &m, "bank_transaction.assign", json!({ "bank_transaction_id": ids[4],
                    "erfassung": { "eigenbeleg": eigen, "paid": "bank", "belegdaten": { "issuer": "Muster Nachzahlung", "belegdatum": "2026-12-31", "leistungsdatum": "2026-12-31",
                        "rows": [{ "category": "bankgebuehren", "brutto": "1000.00" }] } } }))
                .await;
            assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "another amount: {r}");
            let lauf: String = sqlx::query_scalar("select id::text from fixkosten_lauf limit 1")
                .fetch_one(&pool)
                .await
                .unwrap();
            let (s, r) = i
                .cmd(
                    &ohne,
                    &m,
                    "bank_transaction.assign",
                    json!({ "bank_transaction_id": ids[1], "fixkosten_lauf_id": lauf }),
                )
                .await;
            assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
            sqlx::query(
                "with v as (insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
                   select $1::uuid, gen_random_uuid(), (select id from betrieb limit 1), 'rueckfrage', now(), '{}', now() returning id),
                 r as (insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am)
                   select $1::uuid, gen_random_uuid(), id, 'bankumsatz_ohne_beleg', '[\"kein_beleg\"]', 'offen', now() from v)
                 insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) select $1::uuid, $2::uuid, id from v",
            )
            .bind(&m)
            .bind(&ids[0])
            .execute(&pool)
            .await
            .unwrap();
            let klaeren = json!({ "bank_transaction_id": ids[0], "answer": "kein_beleg", "category": "bankgebuehren", "eigenbeleg": eigen });
            let (s, r) = i.cmd(&ohne, &m, "bank_transaction.clarify", klaeren.clone()).await;
            assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
            // The Inhaber sees the payment and decides.
            i.ok(&t, &m, "bank_transaction.clarify", klaeren).await;
        }
        i.ende().await;
    }
}

/// Cases that hold payroll beside something else, for a member without "Sieht Lohn": what is not
/// payroll stays visible and workable, of the payroll part nothing shows. And what was read from a
/// bank statement shows nowhere, whichever entry, Event or question repeats it; its pages are taken
/// by no Command.
#[tokio::test]
async fn mixed_cases_and_statements_without_the_right() {
    let (i, t, m, pool) = lohn_seed().await;
    let (ohne, _) = i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    let fall = |zustand: &'static str| {
        let (pool, m) = (pool.clone(), m.clone());
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
                 select $1::uuid, gen_random_uuid(), (select id from betrieb limit 1), $2, '2026-12-15T10:00:00Z', '{}', now() returning id::text",
            )
            .bind(m)
            .bind(zustand)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    // A Beleg with what was read from it, delivered to the case; `lohn`: filed with a payroll payment.
    let beleg = |fall: String, aussteller: &'static str, brutto: &'static str, art: &'static str, lohn: bool| {
        let pool = pool.clone();
        async move {
            let b: String = sqlx::query_scalar(
                "insert into beleg (mandant_id, id, nummer, identitaet, seiten, ersetzt, eingang_am, vorgang_id)
                 select mandant_id, gen_random_uuid(), (select max(nummer) + 1 from beleg), sha256(gen_random_uuid()::text::bytea), '{}', '{}', now(), id
                 from vorgang where id = $1::uuid returning id::text",
            )
            .bind(fall)
            .fetch_one(&pool)
            .await
            .unwrap();
            if aussteller.is_empty() {
                return b;
            }
            sqlx::query(
                "insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder)
                 select mandant_id, gen_random_uuid(), id, 'port', '{}', clock_timestamp(), jsonb_build_object(
                   'belegart', jsonb_build_object('wert', $4::text, 'zustand', 'gelesen'),
                   'aussteller', jsonb_build_object('wert', $2::text, 'zustand', 'gelesen'),
                   'belegdatum', jsonb_build_object('wert', '2026-12-15', 'zustand', 'gelesen'),
                   'brutto', jsonb_build_object('wert', $3::text, 'zustand', 'gelesen'))
                 from beleg where id = $1::uuid",
            )
            .bind(&b)
            .bind(aussteller)
            .bind(brutto)
            .bind(art)
            .execute(&pool)
            .await
            .unwrap();
            if lohn {
                sqlx::query(
                    "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am)
                     select mandant_id, (select buchung_id from lohn_zahlung order by monat limit 1), id, now() from beleg where id = $1::uuid",
                )
                .bind(&b)
                .execute(&pool)
                .await
                .unwrap();
            }
            b
        }
    };
    // Unbooked: an invoice and a payslip of one mail, the payslip read last and proposed.
    let offen = fall("neu").await;
    let rechnung = beleg(offen.clone(), "Papier Muster KG", "119.00", "rechnung", false).await;
    let zettel = beleg(offen.clone(), "KANARIE Zettel", "4716.77", "sonstiges", true).await;
    sqlx::query("update vorgang set vorschlag = $2 where id = $1::uuid")
        .bind(&offen)
        .bind(json!({ "satz": "KANARIE Satz", "erfassung": { "beleg_id": zettel, "paid": "bank",
            "belegdaten": { "issuer": "KANARIE Vorschlag", "rows": [{ "category": "bankgebuehren", "brutto": "4716.77" }] } } }))
        .execute(&pool)
        .await
        .unwrap();
    // The reading asked about the payslip before it was filed with payroll.
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         select mandant_id, gen_random_uuid(), id, 'reading_question', '[\"KANARIE_b\"]', 'offen', now(),
           jsonb_build_object('beleg_id', $2::text, 'frage_de', 'KANARIE Lesefrage', 'frage_en', 'KANARIE reading', 'field', 'brutto',
             'proposed', 'KANARIE 4719.11', 'antwort_texte_de', jsonb_build_object('KANARIE_b', 'KANARIE Antwort'), 'choices', jsonb_build_array())
         from vorgang where id = $1::uuid",
    )
    .bind(&offen)
    .bind(&zettel)
    .execute(&pool)
    .await
    .unwrap();
    // And about the invoice, later: the question the member's inbox row shows.
    let frage: String = sqlx::query_scalar(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         select mandant_id, gen_random_uuid(), id, 'reading_question', '[\"a\"]', 'offen', now() + interval '1 second',
           jsonb_build_object('beleg_id', $2::text, 'frage_de', 'Betrag?', 'frage_en', 'Amount?', 'field', 'brutto', 'choices', jsonb_build_array())
         from vorgang where id = $1::uuid returning id::text",
    )
    .bind(&offen)
    .bind(&rechnung)
    .fetch_one(&pool)
    .await
    .unwrap();
    // Booked: an ordinary Buchung and a payroll correction, the correction first, with its Beleg.
    let gebucht = fall("gebucht").await;
    for (text, korrektur) in [("KANARIE Korrektur", true), ("Büromaterial", false)] {
        let b: String = sqlx::query_scalar(
            "with b as (insert into buchung (mandant_id, id, betrieb_id, nummer, datum, text, korrektur_von, vorgang_id, erstellt_am, actor)
               select b.mandant_id, gen_random_uuid(), b.betrieb_id, (select max(nummer) + 1 from buchung), b.datum, $2, case when $3 then b.id end, $1::uuid, now(), b.actor
               from buchung b where b.id = (select buchung_id from lohn_zahlung order by monat limit 1) returning mandant_id, id)
             select id::text from b",
        )
        .bind(&gebucht)
        .bind(text)
        .bind(korrektur)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "insert into buchungszeile (mandant_id, buchung_id, pos, konto, seite, betrag)
             select mandant_id, id, n, k, s::text, x::numeric from buchung, (values (1, '6815', 'soll', $2), (2, '1800', 'haben', $2)) v(n, k, s, x) where id = $1::uuid",
        )
        .bind(&b)
        .bind(if korrektur { "4717.88" } else { "12.00" })
        .execute(&pool)
        .await
        .unwrap();
    }
    let quittung = beleg(gebucht.clone(), "", "", "rechnung", false).await;
    let abrechnung = beleg(gebucht.clone(), "KANARIE Abrechnung", "4717.88", "sonstiges", true).await;
    // Only a payslip, not booked: hidden as a whole.
    let nur = fall("neu").await;
    beleg(nur.clone(), "KANARIE allein", "4718.99", "sonstiges", true).await;

    let mut fehler: Vec<String> = vec![];
    let mut pruefe = |ok: bool, was: &str, v: &Value| {
        if !ok {
            fehler.push(format!(
                "{was}: {}",
                v.to_string().chars().take(600).collect::<String>()
            ));
        }
    };
    let sauber = |v: &Value| {
        let s = v.to_string();
        !["KANARIE", "4716.77", "4717.88", "4718.99"]
            .iter()
            .any(|x| s.contains(x))
    };
    let (_, liste) = i.q(&ohne, &m, "inbox.list", json!({ "per_page": 200 })).await;
    pruefe(sauber(&liste), "4 inbox.list", &liste);
    for (id, name, b) in [(&offen, "unbooked", &rechnung), (&gebucht, "booked", &quittung)] {
        let (s, v) = i.q(&ohne, &m, "case.get", json!({ "case_id": id })).await;
        pruefe(
            s == 200
                && v["belege"]
                    .as_array()
                    .is_some_and(|l| l.len() == 1 && l[0]["beleg_id"] == b.as_str()),
            &format!("4 case.get {name}"),
            &v,
        );
        pruefe(sauber(&v), &format!("4 case.get {name} texts"), &v);
        pruefe(
            liste["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|z| z["case_id"] == id.as_str()),
            &format!("4 inbox.list {name} missing"),
            &liste,
        );
        let (s, v) = i.q(&t, &m, "case.get", json!({ "case_id": id })).await;
        pruefe(
            s == 200 && v["belege"].as_array().is_some_and(|l| l.len() == 2) && v.to_string().contains("KANARIE"),
            &format!("4 Inhaber {name}"),
            &v,
        );
    }
    let z = liste["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["case_id"] == offen.as_str())
        .cloned()
        .unwrap_or_default();
    pruefe(
        z["amount"] == "119.00"
            && z["beleg_ids"] == json!([rechnung])
            && z["question"]["question_id"] == frage.as_str(),
        "4 inbox.list unbooked",
        &z,
    );
    let (_, v) = i.q(&ohne, &m, "case.get", json!({ "case_id": gebucht })).await;
    pruefe(
        v["title"] == "Büromaterial" && v["buchungen"].as_array().is_some_and(|b| b.len() == 1),
        "4 case.get booked title",
        &v,
    );
    pruefe(
        i.q(&ohne, &m, "case.get", json!({ "case_id": nur })).await.0 == 404,
        "4 case.get only payroll",
        &json!(nur),
    );
    for b in [&zettel, &abrechnung] {
        pruefe(
            i.q(&ohne, &m, "beleg.get", json!({ "beleg_id": b })).await.0 == 404,
            "4 beleg.get payslip",
            &json!(b),
        );
    }
    let (_, v) = i
        .q(&ohne, &m, "filing.get", json!({ "meldung": "ustva-2026-12" }))
        .await;
    pruefe(
        sauber(&v) && v.to_string().contains("Papier Muster KG"),
        "4 filing.get",
        &v,
    );
    // The note of the open cases in a report adds up the visible ones.
    let summe = |v: &Value| {
        let h = v["notices"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|h| h["code"] == "offene_vorgaenge");
        h.map_or(Value::Null, |h| h["amount"].clone())
    };
    let zeit = json!({ "von": "2026-12-01", "bis": "2026-12-31" });
    let (_, alle) = i.q(&t, &m, "report.bwa", zeit.clone()).await;
    let (_, teil) = i.q(&ohne, &m, "report.bwa", zeit).await;
    pruefe(summe(&alle) == "9435.76", "5 Inhaber sum", &alle["notices"]);
    pruefe(summe(&teil) == "119.00", "5 report.bwa note", &teil["notices"]);

    // A bank statement read as a Beleg: corrected, asked about, reported by the reading.
    let hash = pdf(&i, &t, &m, "KANARIE Auszug").await;
    let auszug = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [hash] })).await["beleg_id"]
        .as_str()
        .unwrap()
        .to_string();
    sqlx::query(
        "insert into belegdaten (mandant_id, id, beleg_id, quelle, actor, erfasst_am, felder)
         select mandant_id, gen_random_uuid(), id, 'port', '{}', now(), '{\"belegart\": {\"wert\": \"kontoauszug\", \"zustand\": \"gelesen\"},
           \"leistung\": {\"wert\": \"KANARIE Zeile\", \"zustand\": \"gelesen\"}}' from beleg where id = $1::uuid",
    )
    .bind(&auszug)
    .execute(&pool)
    .await
    .unwrap();
    let (_, v) = i.q(&ohne, &m, "beleg.get", json!({ "beleg_id": auszug })).await;
    pruefe(sauber(&v), "statement beleg.get", &v);
    pruefe(!v.to_string().contains(&hash), "6 beleg.get page hash", &v);
    pruefe(
        v["hints"]
            .as_array()
            .is_some_and(|h| h.iter().any(|h| h["code"] == "payroll_withheld")),
        "7 beleg.get says what is withheld",
        &v,
    );
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": auszug, "belegdaten": { "issuer": "KANARIE Bank", "belegdatum": "2026-12-15",
        "rows": [{ "category": "bankgebuehren", "brutto": "4719.10" }] } }),
    )
    .await;
    let seqs: Vec<i64> = sqlx::query_scalar("select seq from command_log where mandant_id = $1::uuid and command in ('beleg_data.correct', 'beleg.deliver') order by seq desc limit 3")
        .bind(&m)
        .fetch_all(&pool)
        .await
        .unwrap();
    for seq in seqs {
        let (_, v) = i.q(&ohne, &m, "history.get", json!({ "seq": seq })).await;
        pruefe(sauber(&v) && !v.to_string().contains("4719.10"), "2 history.get", &v);
    }
    let (_, v) = i.q(&ohne, &m, "history.list", json!({ "per_page": 200 })).await;
    pruefe(
        sauber(&v)
            && !v["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|z| z["command"] == "beleg_data.correct"),
        "2 history.list",
        &v,
    );
    let fall_auszug: String = sqlx::query_scalar("select vorgang_id::text from beleg where id = $1::uuid")
        .bind(&auszug)
        .fetch_one(&pool)
        .await
        .unwrap();
    for sql in [
        "insert into event (mandant_id, seq, id, type, payload, at, log_seq)
         select e.mandant_id, e.seq + 1, gen_random_uuid(), 'beleg.reading_outcome', jsonb_build_object('beleg_id', $1::text, 'vorgang_id', $2::text,
           'outcome', jsonb_build_object('outcome', 'question', 'text', 'KANARIE Ereignis')), e.at, e.log_seq
         from event e where e.mandant_id = (select mandant_id from beleg where id = $1::uuid) order by e.seq desc limit 1",
        "insert into event (mandant_id, seq, id, type, payload, at, log_seq)
         select e.mandant_id, e.seq + 1, gen_random_uuid(), 'case.ready', jsonb_build_object('beleg_id', $1::text, 'vorgang_id', $2::text), e.at, e.log_seq
         from event e where e.mandant_id = (select mandant_id from beleg where id = $1::uuid) order by e.seq desc limit 1",
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
         select mandant_id, gen_random_uuid(), vorgang_id, 'reading_question', '[\"KANARIE_a\"]', 'offen', now(),
           jsonb_build_object('frage_de', 'KANARIE Frage', 'frage_en', 'KANARIE question', 'field', 'leistung', 'proposed', 'KANARIE Antwort',
             'zeile', 'KANARIE Bezug', 'betrag', '4716.77', 'note_de', 'KANARIE Notiz', 'choices', jsonb_build_array()) from beleg where id = $1::uuid and $2 <> ''",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&auszug).bind(&fall_auszug).execute(&pool).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let (_, v) = i.q(&ohne, &m, "event.poll", json!({ "nach": 0, "count": 500 })).await;
    pruefe(sauber(&v), "3 event.poll", &v);
    pruefe(
        v["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["type"] == "case.ready" && e["data"]["beleg_id"] == auszug.as_str()),
        "3 event.poll keeps what holds ids only",
        &v["cursor"],
    );
    let (_, v) = i.q(&t, &m, "event.poll", json!({ "nach": 0, "count": 500 })).await;
    pruefe(
        v.to_string().contains("KANARIE Ereignis"),
        "3 Inhaber event.poll",
        &v["cursor"],
    );
    let (s, v) = i.q(&ohne, &m, "case.get", json!({ "case_id": fall_auszug })).await;
    pruefe(
        s == 200 && sauber(&v) && !v.to_string().contains("4719.10"),
        "3 case.get",
        &v,
    );
    for (name, p) in [
        ("inbox.list", json!({ "per_page": 200 })),
        ("beleg.list", json!({ "per_page": 200 })),
        ("search", json!({ "text": "KANARIE" })),
        ("question.groups", json!({})),
        ("attention.list", json!({})),
    ] {
        let (_, mut v) = i.q(&ohne, &m, name, p).await;
        // What the caller typed is no news.
        v["text"] = Value::Null;
        pruefe(sauber(&v), &format!("3 {name}"), &v);
    }
    // Its page is no page of another Beleg, no logo, no invoice.
    let andere = pdf(&i, &ohne, &m, "Deckblatt").await;
    for (name, p) in [
        ("beleg.deliver", json!({ "pages": [hash, andere] })),
        ("beleg.deliver", json!({ "pages": [hash.to_uppercase()] })),
        ("invoice_details.set", json!({ "logo": hash })),
    ] {
        let (s, r) = i.cmd(&ohne, &m, name, p).await;
        pruefe(
            (s, r["code"].as_str()) == (403, Some("not_allowed")),
            &format!("6 {name}"),
            &r,
        );
    }
    let (s, r) = i.cmd(&ohne, &m, "beleg.deliver", json!({ "pages": [andere] })).await;
    pruefe(s == 200, "6 an own page", &r);
    assert!(fehler.is_empty(), "{} findings\n{}", fehler.len(), fehler.join("\n"));
    i.ende().await;
}

/// The Events an agent runtime receives are those its Agent may read, as `event.poll` and webhooks
/// give them: none naming a payroll row for an Agent acting for a member without "Sieht Lohn", or for
/// the Inhaber without payroll; all of them for the Inhaber's Agent with payroll. An Agent acting for
/// an Account without access to the Mandant receives none.
#[tokio::test]
async fn an_agent_runtime_receives_only_the_events_its_agent_may_read() {
    #[derive(Default)]
    struct Rec(std::sync::Mutex<Vec<decuma_ports::runtime::RuntimeEvent>>);
    impl decuma_ports::runtime::AgentRuntime for Rec {
        fn on_event<'a>(
            &'a self,
            e: &'a decuma_ports::runtime::RuntimeEvent,
            _: &'a dyn decuma_ports::runtime::Toolbox,
        ) -> decuma_ports::BoxFuture<'a, Result<(), String>> {
            self.0.lock().unwrap().push(e.clone());
            Box::pin(async { Ok(()) })
        }
    }
    let (i, t, m, pool) = lohn_seed().await;
    i.mitglied(&t, &m, "ohne.lohn@example.org", false).await;
    let konto = |email: &'static str| {
        let pool = pool.clone();
        async move {
            decuma_core::AccountId(
                sqlx::query_scalar("select account_id from account where email = $1")
                    .bind(email)
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
            )
        }
    };
    let (mitglied, inhaberin) = (
        konto("ohne.lohn@example.org").await,
        konto("erika.muster@example.com").await,
    );
    let fremd = decuma_core::AccountId(decuma_core::Uuid::new_v4());
    let laeufe = [
        ("member", Some(mitglied), false),
        ("nobody", None, false),
        ("inhaber_without_payroll", Some(inhaberin), true),
        ("inhaber", Some(inhaberin), false),
        ("foreign", Some(fremd), false),
    ];
    let recs: Vec<std::sync::Arc<Rec>> = laeufe.iter().map(|_| Default::default()).collect();
    let consumers = laeufe
        .iter()
        .zip(&recs)
        .zip(["r_member", "r_nobody", "r_masked", "r_inhaber", "r_foreign"])
        .map(|(((_, fuer, ohne), rec), name)| {
            std::sync::Arc::new(decuma_commands::runtime::RuntimeConsumer {
                name,
                exec: i.app.exec.clone(),
                runtime: rec.clone(),
                agent: decuma_core::Uuid::from_u128(0xa6),
                on_behalf_of: *fuer,
                without_payroll: *ohne,
            }) as std::sync::Arc<dyn decuma_commands::outbox::Consumer>
        })
        .collect();
    let d = decuma_commands::outbox::Dispatcher::new(i.app.exec.pool.clone(), i.app.exec.clock.clone(), consumers);
    while d.run_once().await.unwrap() > 0 {}
    let mid = decuma_core::MandantId(m.parse().unwrap());
    let mut tx = decuma_commands::begin(&pool, decuma_commands::Target::Mandant(mid))
        .await
        .unwrap();
    let v = decuma_mandant::richtlinie::lohn_zeilen(&mut tx).await.unwrap();
    let a = decuma_mandant::richtlinie::auszuege(&mut tx).await.unwrap();
    drop(tx);
    let mut zahlen = vec![];
    for ((wer, ..), rec) in laeufe.iter().zip(&recs) {
        let got = rec.0.lock().unwrap().clone();
        let hier: Vec<_> = got.iter().filter(|e| e.mandant_id == m).collect();
        let verborgen = hier
            .iter()
            .filter(|e| decuma_mandant::richtlinie::ereignis_verborgen(&e.data, &v, &a))
            .count();
        zahlen.push((*wer, hier.len(), verborgen));
    }
    println!("runtime events (who, of the Mandant, payroll): {zahlen:?}");
    for (wer, alle, verborgen) in &zahlen {
        match *wer {
            "inhaber" => assert!(*verborgen > 0 && *alle > *verborgen, "{zahlen:?}"),
            "foreign" => assert_eq!(*alle, 0, "{zahlen:?}"),
            _ => assert!(*verborgen == 0 && *alle > 0, "{zahlen:?}"),
        }
    }
    i.ende().await;
}
