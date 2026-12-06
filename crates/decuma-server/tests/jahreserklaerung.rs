//! Year-end 2 (#132), the Umsatzsteuererklärung: one path through the Commands against a local
//! instance with the clock set. Amounts are round and synthetic. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_core::SettableClock;
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

use crate::common;
use common::PASSWORT;

struct I {
    _clock: Arc<SettableClock>,
    _db: DevDatabase,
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
        _clock: o.clock,
        _db: o.db,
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
        let (s, r) = self.cmd(t, m, name, p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn query(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/queries/{name}"), Some(t), Some(m), p).await
    }
    async fn gmbh(&self) -> (String, String) {
        let t = self.konto("inhaberin@example.org").await;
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
    /// A confirmed Account with the second factor, signed in: its token.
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
        let t = r["token"].as_str().unwrap().to_string();
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        t
    }
}

/// No year is refused as such (D-286): 2025 has no form of the Umsatzsteuererklärung and answers
/// neutrally like 2028; the Freigabe is refused while Voranmeldungen are open, naming them; with all
/// twelve recorded as filed elsewhere the return goes through Freigabe, input sheet and
/// Transferticket and is locked.
#[tokio::test]
async fn umsatzsteuererklaerung_from_the_open_months_to_the_lock() {
    let i = start("2027-03-01T09:00:00Z").await;
    let (t, m) = i.gmbh().await;

    let (s, r) = i
        .query(&t, &m, "umsatzsteuererklaerung.get", json!({ "year": 2025 }))
        .await;
    assert_eq!(s, 409, "{r}");
    assert!(
        r["detail"].as_str().is_some_and(|m| m.contains("noch kein Formular")),
        "{r}"
    );
    assert!(!r.to_string().contains("ab 2026"), "{r}");

    let (s, l) = i
        .query(&t, &m, "umsatzsteuererklaerung.get", json!({ "year": 2026 }))
        .await;
    assert_eq!(s, 200, "{l}");
    assert_eq!(l["state"], "entwurf");
    assert_eq!(l["abstimmung"]["offen"].as_array().unwrap().len(), 12);
    assert_eq!(l["abschluss"], "0.00");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "umsatzsteuererklaerung.release",
            json!({ "year": 2026, "hash": l["stand_hash"], "checked": true }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    assert!(r.to_string().contains("2026-01"), "{r}");

    for n in 1..=12 {
        i.ok(
            &t,
            &m,
            "filing.record_external",
            json!({ "meldung": format!("ustva-2026-{n:02}"), "transmitted_on": "2027-01-11",
                "transferticket": format!("et-{n}"), "werte": { "83": "0.00" } }),
        )
        .await;
    }
    let (_, l) = i
        .query(&t, &m, "umsatzsteuererklaerung.get", json!({ "year": 2026 }))
        .await;
    assert!(l["abstimmung"]["offen"].as_array().unwrap().is_empty(), "{l}");
    assert_eq!(l["vorauszahlungssoll"], "0.00");
    let r = i
        .ok(
            &t,
            &m,
            "umsatzsteuererklaerung.release",
            json!({ "year": 2026, "hash": l["stand_hash"], "checked": true }),
        )
        .await;
    assert_eq!(r["meldung"], "ust-2026");
    let b = i
        .ok(&t, &m, "umsatzsteuererklaerung.transmit", json!({ "year": 2026 }))
        .await;
    let blatt: Vec<String> = b["eingabeblatt"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z[1].as_str().unwrap().to_string())
        .collect();
    assert!(
        blatt.contains(&"816".to_string()) && blatt.contains(&"820".to_string()),
        "{b}"
    );
    let v = i
        .ok(
            &t,
            &m,
            "umsatzsteuererklaerung.mark_as_transmitted",
            json!({ "year": 2026, "transferticket": "et-jahr" }),
        )
        .await;
    assert_eq!(v["abschluss"], "0.00");
    let (_, l) = i
        .query(&t, &m, "umsatzsteuererklaerung.get", json!({ "year": 2026 }))
        .await;
    assert_eq!(l["state"], "uebermittelt");
}

/// The setting "adviser engaged" (master_data.set_from, § 149 Abs. 3 AO) moves the Abgabefrist of
/// the yearly returns of its year: 31.07.2027 (a Saturday, so Monday 02.08.) becomes the end of
/// February 2028; the Steuern > Einstellungen read is master_data.valid.
#[tokio::test]
async fn slow_adviser_engaged_moves_the_abgabefrist() {
    let i = start("2027-03-01T09:00:00Z").await;
    let (t, m) = i.gmbh().await;
    async fn frist(i: &I, t: &str, m: &str, art: &str) -> Option<String> {
        let (s, r) = i.query(t, m, &format!("{art}.get"), json!({ "year": 2026 })).await;
        assert_eq!(s, 200, "{r}");
        r["frist"].as_str().map(str::to_owned)
    }
    for art in ["umsatzsteuererklaerung", "gewerbesteuererklaerung"] {
        assert_eq!(frist(&i, &t, &m, art).await.as_deref(), Some("2027-08-02"), "{art}");
    }
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-06-01", "berater_fuer_erklaerungen": true }),
    )
    .await;
    for art in ["umsatzsteuererklaerung", "gewerbesteuererklaerung"] {
        assert_eq!(frist(&i, &t, &m, art).await.as_deref(), Some("2028-02-29"), "{art}");
    }
    let (_, g) = i
        .query(&t, &m, "master_data.valid", json!({ "date": "2026-12-31" }))
        .await;
    assert_eq!(g["berater_fuer_erklaerungen"], true, "{g}");
    let (_, g) = i
        .query(&t, &m, "master_data.valid", json!({ "date": "2026-05-31" }))
        .await;
    assert!(g["berater_fuer_erklaerungen"].is_null(), "{g}");
}

/// Körperschaftsteuer and Gewerbesteuer before the Jahresabschluss is aufgestellt wait for it; an
/// Angabe on a computed line and a Hebesatz below the floor of its year are refused; the amount on
/// the flag of a verdeckte Gewinnausschüttung is taken from a person.
#[tokio::test]
async fn slow_income_tax_returns_wait_for_the_jahresabschluss_and_check_angaben() {
    let i = start("2027-03-01T09:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let (s, r) = i.query(&t, &m, "ertragsteuer.get", json!({ "year": 2026 })).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["state"], "wartet_auf_jahresabschluss");
    let angabe = |zeile: &str, art: &str, wert: Value| json!({ "meldungsart": art, "year": 2026, "zeile": zeile, "wert": wert, "reason": "Bescheid 2025" });
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "filing.set_input",
            angabe("jahresueberschuss", "koerperschaftsteuererklaerung", json!("1.00")),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "filing.set_input",
            angabe("hebesatz", "gewerbesteuererklaerung", json!("150")),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r.to_string().contains("200 Prozent"), "{r}");
    i.ok(
        &t,
        &m,
        "filing.set_input",
        angabe("verlustvortrag", "koerperschaftsteuererklaerung", json!("0.00")),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.set_input",
        angabe(
            "verdeckte_gewinnausschuettung",
            "koerperschaftsteuererklaerung",
            json!("0.00"),
        ),
    )
    .await;
    // Angaben recorded at the same instant (the clock stands still): the last one counts, not the
    // one with the larger random id (#230).
    for n in 1..=5 {
        i.ok(
            &t,
            &m,
            "filing.set_input",
            angabe(
                "verlustvortrag",
                "koerperschaftsteuererklaerung",
                json!(format!("{n}.00")),
            ),
        )
        .await;
    }
    let (s, r) = i
        .query(&t, &m, "koerperschaftsteuererklaerung.get", json!({ "year": 2026 }))
        .await;
    assert_eq!((s, r["angaben"]["verlustvortrag"].as_str()), (200, Some("5.00")), "{r}");
}

fn golden(name: &str, inhalt: &str) {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/snapshots")
        .join(name);
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&p, inhalt).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&p).unwrap_or_default(),
        inhalt,
        "golden file {name} differs (UPDATE_SNAPSHOTS=1 rewrites it)"
    );
}

/// The seeded Muster GmbH (seed muster-gmbh-jahresabschluss) closed by Year-end 1, then the
/// Körperschaftsteuer-, Gewerbesteuererklärung and E-Bilanz as Meldungen: before the Aufstellung
/// they wait and their Freigabe names the workbook; after it the schemes are golden and the tax
/// equals Steuerrückstellungen plus Vorauszahlungen of the Jahresabschluss; a missing Angabe blocks
/// the Freigabe with its question, the Angabe changes the hash; Freigabe, input sheet without the
/// form's line numbers, Transferticket and lock; the E-Bilanz asks once for the tax balance sheet
/// and is recorded as handed in elsewhere; 2025 is not refused as a year (no rule data of
/// the Jahresabschluss: neutral answer like 2028) and is recorded as filed elsewhere with its values.
#[tokio::test]
async fn yearly_returns_of_the_muster_gmbh_after_year_end_1() {
    let (i, vars) = seeded("2027-03-01T09:00:00Z", Some("muster-gmbh-jahresabschluss")).await;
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
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, pw).await.unwrap();
    let jahr = json!({ "year": 2026 });

    // Before the Aufstellung: waiting, and the Freigabe names the workbook.
    let (s, k) = i.query(&t, &m, "koerperschaftsteuererklaerung.get", jahr.clone()).await;
    assert_eq!(
        (s, k["state"].as_str()),
        (200, Some("wartet_auf_jahresabschluss")),
        "{k}"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "koerperschaftsteuererklaerung.release",
            json!({ "year": 2026, "hash": k["stand_hash"], "checked": true }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Arbeitsmappe"), "{r}");

    // Year-end 1: the open purchase, the asked amounts, the closing entries with the taxes last,
    // the two notes, aufstellen.
    let a = i.query(&t, &m, "asset.list", jahr.clone()).await.1;
    for k in a["offene_kaeufe"].as_array().unwrap() {
        i.ok(
            &t,
            &m,
            "asset.create",
            json!({ "buchung_id": k["buchung_id"], "name": "Server", "lieferung": "2026-07-01", "years": 3,
                "origin": "eigene_schaetzung", "rationale": "Einsatz im Betrieb drei Jahre" }),
        )
        .await;
    }
    for (s, w) in [
        ("rueckstellung_abschlusskosten", json!({ "betrag": "1500.00" })),
        ("hebesatz", json!({ "prozent": "400" })),
        ("haftungsverhaeltnisse", json!({ "keine": true })),
        ("vorschuesse_geschaeftsfuehrer", json!({ "keine": true })),
    ] {
        i.ok(
            &t,
            &m,
            "closing.set_input",
            json!({ "year": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    i.ok(&t, &m, "abschlussbuchung.adopt", jahr.clone()).await;
    for s in [
        "rueckstellung_abschlusskosten",
        "gewerbesteuer",
        "koerperschaftsteuer",
        "solidaritaetszuschlag",
    ] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.adopt",
            json!({ "year": 2026, "schluessel": s }),
        )
        .await;
    }
    i.ok(&t, &m, "jahresabschluss.prepare", jahr.clone()).await;

    // A missing Angabe blocks the Freigabe with its question; setting it changes the hash.
    let (_, k) = i.query(&t, &m, "koerperschaftsteuererklaerung.get", jahr.clone()).await;
    {
        let q = &k["questions"][0];
        assert_eq!(q["schluessel"], "verlustvortrag", "{k}");
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "koerperschaftsteuererklaerung.release",
                json!({ "year": 2026, "hash": k["stand_hash"], "checked": true }),
            )
            .await;
        assert_eq!(s, 409, "{r}");
        assert!(r.to_string().contains(q["question"].as_str().unwrap()), "{r}");
    }
    i.ok(
        &t,
        &m,
        "filing.set_input",
        json!({ "meldungsart": "koerperschaftsteuererklaerung", "year": 2026, "zeile": "verlustvortrag", "wert": "0.00", "reason": "Neugründung 2026" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.set_input",
        json!({ "meldungsart": "gewerbesteuererklaerung", "year": 2026, "zeile": "fehlbetrag", "wert": "0.00", "reason": "Neugründung 2026" }),
    )
    .await;
    let (_, k2) = i.query(&t, &m, "koerperschaftsteuererklaerung.get", jahr.clone()).await;
    assert_ne!(k2["stand_hash"], k["stand_hash"]);
    assert_eq!(k2["state"], "entwurf");

    // The schemes: tax = Steuerrückstellungen plus Vorauszahlungen of the Jahresabschluss.
    let (s, e) = i.query(&t, &m, "ertragsteuer.get", jahr.clone()).await;
    assert_eq!(s, 200, "{e}");
    let v = &e["vergleich_jahresabschluss"];
    assert_eq!(v[0], v[1], "tax of the returns against the tax expense booked: {e}");
    assert!(v[0].is_string() && v[0] != "0.00", "{e}");
    let zeilen = |x: &Value| -> String {
        x["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|z| {
                format!(
                    "{} {} {}\n",
                    z["schluessel"].as_str().unwrap(),
                    z["origin"].as_str().unwrap(),
                    z["wert"]
                )
            })
            .chain(
                x["markers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|z| format!("markierung {}\n", z["schluessel"])),
            )
            .collect::<String>()
            + &format!("abschluss {}\n", x["abschluss"])
    };
    let (_, k) = i.query(&t, &m, "koerperschaftsteuererklaerung.get", jahr.clone()).await;
    let (_, g) = i.query(&t, &m, "gewerbesteuererklaerung.get", jahr.clone()).await;
    assert!(
        k["questions"].as_array().unwrap().is_empty() && g["questions"].as_array().unwrap().is_empty(),
        "{k} {g}"
    );
    golden(
        "ertragsteuern-muster-gmbh-2026.txt",
        &format!(
            "# koerperschaftsteuererklaerung\n{}# gewerbesteuererklaerung\n{}",
            zeilen(&k),
            zeilen(&g)
        ),
    );

    // The vGA trigger: a Buchung with a Geschäftspartner who is Gesellschafter is listed on the flag
    // (never an amount); a partner without beziehung is not.
    let partner = |name: &str, extra: Value| {
        let mut p = json!({ "roles": ["lieferant"], "name": name, "street": "Weg 1", "postal_code": "12345", "city": "Musterstadt" });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    for (name, extra, nr) in [
        ("Muster Fremdlieferant", json!({}), 1),
        ("Erika Muster", json!({ "beziehung": "gesellschafter" }), 2),
    ] {
        let g = i.ok(&t, &m, "business_partner.create", partner(name, extra)).await["business_partner_id"].clone();
        i.ok(
            &t,
            &m,
            "buchung.record",
            json!({ "business_partner_id": g, "paid": "noch_offen", "text": format!("Leistung {nr}"),
                "eigenbeleg": { "rationale": "Beleg fehlt", "empfaenger": name, "zweck": "Leistung" },
                "belegdaten": { "belegdatum": "2026-12-20", "rows": [
                    { "category": "buerobedarf", "brutto": "119.00", "steuersatz": "19", "steuerschluessel": "VST_KEINE" } ] } }),
        )
        .await;
    }
    let (_, k3) = i.query(&t, &m, "koerperschaftsteuererklaerung.get", jahr.clone()).await;
    let vga = k3["markers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["schluessel"] == "verdeckte_gewinnausschuettung")
        .unwrap_or_else(|| panic!("{k3}"));
    let ausloeser = vga["trigger"].to_string();
    assert!(ausloeser.contains("Erika Muster, gesellschafter"), "{vga}");
    assert!(!ausloeser.contains("Fremdlieferant"), "{vga}");
    // The relation can be set back: the partner is no trigger any more.
    let id = i.query(&t, &m, "business_partner.list", json!({})).await.1["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "Erika Muster")
        .unwrap()["business_partner_id"]
        .clone();
    i.ok(
        &t,
        &m,
        "business_partner.update",
        json!({ "business_partner_id": id, "beziehung": "keine" }),
    )
    .await;
    let (_, k4) = i.query(&t, &m, "koerperschaftsteuererklaerung.get", jahr.clone()).await;
    assert!(!k4["markers"].to_string().contains("Erika Muster"), "{k4}");

    let f = json!({ "year": 2026, "hash": k2["stand_hash"], "checked": true, "markierungen_gesehen": true });
    i.ok(&t, &m, "koerperschaftsteuererklaerung.release", f.clone()).await;
    let b = i
        .ok(&t, &m, "koerperschaftsteuererklaerung.transmit", jahr.clone())
        .await;
    assert!(b["warnings"].to_string().contains("without_form_lines"), "{b}");
    assert!(!b["eingabeblatt"].as_array().unwrap().is_empty());
    let v = i
        .ok(
            &t,
            &m,
            "koerperschaftsteuererklaerung.mark_as_transmitted",
            json!({ "year": 2026, "transferticket": "et-kst" }),
        )
        .await;
    assert!(
        v["notice"].as_str().unwrap().contains("Bescheid") || v["abschluss"] == "0.00",
        "{v}"
    );
    let (_, k3) = i.query(&t, &m, "koerperschaftsteuererklaerung.get", jahr.clone()).await;
    assert_eq!(k3["state"], "uebermittelt");
    let (s, _) = i.cmd(&t, &m, "koerperschaftsteuererklaerung.release", f).await;
    assert_eq!(s, 409, "locked after the transmission");

    // Gewerbesteuer: the two notices that follow.
    let (_, g) = i.query(&t, &m, "gewerbesteuererklaerung.get", jahr.clone()).await;
    i.ok(
        &t,
        &m,
        "gewerbesteuererklaerung.release",
        json!({ "year": 2026, "hash": g["stand_hash"], "checked": true, "markierungen_gesehen": true }),
    )
    .await;
    i.ok(&t, &m, "gewerbesteuererklaerung.transmit", jahr.clone()).await;
    let v = i
        .ok(
            &t,
            &m,
            "gewerbesteuererklaerung.mark_as_transmitted",
            json!({ "year": 2026, "transferticket": "et-gewst" }),
        )
        .await;
    assert!(v["notice"].as_str().unwrap().contains("Gemeinde"), "{v}");

    // E-Bilanz: Bilanzsumme and Jahresergebnis equal the Jahresabschluss; one Rückfrage per year.
    let (s, eb) = i.query(&t, &m, "ebilanz.get", jahr.clone()).await;
    assert_eq!(s, 200, "{eb}");
    let ja = i.query(&t, &m, "jahresabschluss.get", jahr.clone()).await.1;
    let wert = |k: &str| {
        eb["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == k)
            .map(|z| z["wert"].clone())
    };
    assert_eq!(wert("bs.ass"), Some(ja["werte"]["bilanzsumme"].clone()), "{eb}");
    assert_eq!(wert("is.netIncome"), Some(ja["werte"]["jahresergebnis"].clone()));
    // A person reads the German label of the taxonomy, never its identifier (that stays in the file).
    for z in eb["rows"].as_array().unwrap() {
        let b = z["name"].as_str().unwrap();
        assert!(!b.contains('.') || b.contains(' '), "{z}");
    }
    let zeile = |k: &str| {
        eb["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == k)
            .cloned()
    };
    assert_eq!(zeile("bs.ass").unwrap()["name"], "Bilanzsumme, Summe Aktiva");
    // One question on the tax balance sheet first, then those of the Betriebsvermögensvergleich: the
    // figure of the previous year (first year in Decuma), the Kapitalanpassung.
    let fragen: Vec<&str> = eb["questions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["schluessel"].as_str())
        .collect();
    assert_eq!(
        fragen,
        [
            "steuerbilanz_abweichend",
            "betriebsvermoegen_vorjahr",
            "kapitalanpassung",
        ],
        "{eb}"
    );
    assert!(!eb["bericht"]["kontennachweis"].as_array().unwrap().is_empty());
    // A Mandant with a missing answer gets the question, not a file.
    let (s, r) = i.query(&t, &m, "ebilanz.file", jahr.clone()).await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    // Named by the question, not by its key.
    let d = r["detail"].as_str().unwrap();
    assert!(d.contains("Kapitalanpassung") && !d.contains("kapitalanpassung"), "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("filing.set_input"), "{r}");
    for (zeile, wert, grund) in [
        (
            "betriebsvermoegen_vorjahr",
            json!("0.00"),
            "Neugründung 2026, kein Vorjahr",
        ),
        ("kapitalanpassung", json!("0.00"), "keine Betriebsprüfung"),
    ] {
        i.ok(
            &t,
            &m,
            "filing.set_input",
            json!({ "meldungsart": "ebilanz", "year": 2026, "zeile": zeile, "wert": wert, "reason": grund }),
        )
        .await;
    }
    // ja-anlage-058: a tax balance sheet that differs from the commercial one is refused with its
    // next step (no reconciliation values); the newest answer counts.
    i.ok(
        &t,
        &m,
        "filing.set_input",
        json!({ "meldungsart": "ebilanz", "year": 2026, "zeile": "steuerbilanz_abweichend", "wert": true, "reason": "andere Nutzungsdauer in der Handelsbilanz" }),
    )
    .await;
    let (_, eb) = i.query(&t, &m, "ebilanz.get", jahr.clone()).await;
    assert!(eb.to_string().contains("Überleitungsrechnung"), "{eb}");
    // The correction a second later is the newest answer.
    let jetzt = decuma_core::Clock::now(&*i._clock);
    i._clock.set(jetzt + chrono::Duration::seconds(1));
    i.ok(
        &t,
        &m,
        "filing.set_input",
        json!({ "meldungsart": "ebilanz", "year": 2026, "zeile": "steuerbilanz_abweichend", "wert": false, "reason": "Einheitsbilanz" }),
    )
    .await;
    let (_, eb) = i.query(&t, &m, "ebilanz.get", jahr.clone()).await;
    i.ok(
        &t,
        &m,
        "ebilanz.release",
        json!({ "year": 2026, "hash": eb["stand_hash"], "checked": true }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "ebilanz.record_external",
        json!({ "year": 2026, "transmitted_on": "2027-03-01", "transferticket": "et-ebilanz" }),
    )
    .await;
    let (_, eb) = i.query(&t, &m, "ebilanz.get", jahr.clone()).await;
    assert_eq!(eb["state"], "uebermittelt");
    // Without the master data the file is refused, naming what is missing; with them it is made.
    let (s, r) = i.query(&t, &m, "ebilanz.file", jahr.clone()).await;
    assert_eq!(s, 409, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Steuernummer"), "{r}");
    // The way of the Bescheid of the official test Finanzamt in Nordrhein-Westfalen (the Land of the
    // seed): the file carries it in the ELSTER format (kb foundation/steuernummer-elster-format.md).
    let (bescheid, nummer) = ("400/8150/8159", "5400081508159"); // leakguard: allow (amtliches Testfinanzamt)
    let r = i
        .http
        .post(format!("{}/v1/commands/master_data.set", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .json(&json!({
            "payload": { "steuernummer": bescheid, "street": "Musterstraße 1", "postal_code": "12345", "city": "Musterstadt" },
            "rationale": "Steuernummer laut Bescheid für die E-Bilanz"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{:?}", r.text().await);
    // The data file of a real Mandant: the Betriebsvermögensvergleich with the result of the year
    // as its first position and the previous year from the person, the Anlagenspiegel, and no
    // finding of the own pre-check; with the oracle also Arelle accepts it.
    let (s, r) = i.query(&t, &m, "ebilanz.file", jahr.clone()).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(
        (r["file_name"].as_str(), r["media_type"].as_str()),
        (Some("ebilanz-2026.xml"), Some("application/xml"))
    );
    let xml = r["content"].as_str().unwrap();
    assert!(
        ["BVV", "BAL"]
            .iter()
            .all(|k| xml.contains(&format!(r#"reportElements.{k} contextRef="D-AKTJAHR"/>"#))),
        "{xml}"
    );
    assert!(
        xml.contains(&format!(
            r#"<de-gaap-ci:BVV.profitLoss contextRef="D-AKTJAHR" unitRef="EUR" decimals="2">{}<"#,
            ja["werte"]["jahresergebnis"].as_str().unwrap()
        )),
        "{xml}"
    );
    // Founded in 2026: no previous year (NIL), the paid-in capital is the contribution of the year.
    assert!(
        xml.contains(r#"BVV.profitLoss.assetsPreviousYear.assets contextRef="D-AKTJAHR" unitRef="EUR" xsi:nil="true""#)
    );
    assert!(xml.contains(
        r#"<de-gaap-ci:BVV.profitLoss.contribution contextRef="D-AKTJAHR" unitRef="EUR" decimals="2">25000.00<"#
    ));
    assert!(xml.contains(
        r#"BVV.profitLoss.assetsPreviousYear.capAdjustments contextRef="D-AKTJAHR" unitRef="EUR" xsi:nil="true""#
    ));
    assert!(!xml.contains("BVV.profitLoss.EStG6b"));
    assert!(xml.contains(nummer), "the Steuernummer of the Mandant");
    assert_eq!(
        decuma_erklaerung::ebilanz_xbrl::vorabpruefung(xml),
        Vec::<String>::new()
    );
    if std::env::var("DECUMA_ORAKEL").as_deref() == Ok("1") {
        let f = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ebilanz/muster-gmbh-command.xml");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, xml).unwrap();
        let o = std::process::Command::new(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/orakel/ebilanz-pruefen.sh"),
        )
        .arg(&f)
        .output()
        .unwrap();
        let text = String::from_utf8_lossy(&o.stdout);
        println!("e-bilanz oracle (command): {text}");
        assert!(text.lines().any(|l| l.starts_with("OK ")), "{text}");
    }

    // 2025 (D-286): not refused as a year. The scheme answers 200 and waits for a Jahresabschluss
    // that Decuma cannot set up for 2024 (its rule data starts 2025: a neutral conflict with the opening values as next step; 2033 is not loaded); a return
    // filed elsewhere is recorded with its values.
    let (s, r) = i
        .query(&t, &m, "gewerbesteuererklaerung.get", json!({ "year": 2025 }))
        .await;
    assert_eq!(
        (s, r["state"].as_str()),
        (200, Some("wartet_auf_jahresabschluss")),
        "{r}"
    );
    for (jahr, text) in [(2024, "führt die Bücher ab 2025"), (2033, "nicht geladen")] {
        let (s, r) = i.query(&t, &m, "jahresabschluss.get", json!({ "year": jahr })).await;
        assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{jahr}: {r}");
        assert!(r["detail"].as_str().is_some_and(|m| m.contains(text)), "{jahr}: {r}");
    }
    i.ok(
        &t,
        &m,
        "gewerbesteuererklaerung.record_external",
        json!({ "year": 2025, "transmitted_on": "2026-07-15", "transferticket": "et-2025", "werte": { "gewerbesteuer": "0.00" } }),
    )
    .await;
}

/// The seeded Muster Freiberuflerin (seed muster-freiberuflerin, kb jahresabschluss/
/// euer-und-anlage-aveuer.md, Anwendung): every line of the table "Anlage EÜR 2026" to the cent from
/// the payments of the Journal (the December invoice paid in 2027 counts nothing, the payment of
/// IV/2025 on 12.01.2026 counts in 2026, the one of IV/2026 on 11.01.2027 in 2027), the Anlage
/// AVEÜR and the Umsatzsteuer effect; Freigabe, input sheet and Transferticket. A Betrieb with a
/// balance sheet is refused with not_allowed.
#[tokio::test]
async fn slow_einnahmenueberschussrechnung_of_the_muster_freiberuflerin() {
    let (i, vars) = seeded("2027-03-01T09:00:00Z", Some("muster-freiberuflerin")).await;
    let m = vars["freib"].clone();
    let pw = "muster-passwort-2026"; // leakguard: allow (synthetic seed password)
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "mia.muster@example.com", "password": pw }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, pw).await.unwrap();
    let (s, e) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    assert_eq!(s, 200, "{e}");
    let zeilen: Vec<(u64, String)> = e["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| (z["nr"].as_u64().unwrap(), z["wert"].as_str().unwrap().to_string()))
        .collect();
    let kb: Vec<(u64, String)> = [
        (8, "3"),
        (15, "60000.00"),
        (17, "11400.00"),
        (23, "71400.00"),
        (34, "450.00"),
        (37, "500.00"),
        (40, "6000.00"),
        (44, "1200.00"),
        (46, "1000.00"),
        (52, "400.00"),
        (58, "931.00"),
        (59, "9505.00"),
        (76, "19986.00"),
        (98, "51414.00"),
    ]
    .iter()
    .map(|(z, w)| (*z, w.to_string()))
    .collect();
    assert_eq!(zeilen, kb, "{e}");
    assert_eq!(e["bericht"]["umsatzsteuer_effekt"], "964.00");
    let g = &e["bericht"]["aveuer"]["groups"]["bueroausstattung"];
    assert_eq!(
        (g["zugaenge"].as_str(), g["afa"].as_str(), g["buchwert_ende"].as_str()),
        (Some("1800.00"), Some("450.00"), Some("1350.00")),
        "{e}"
    );
    assert!(e["questions"].as_array().unwrap().is_empty(), "{e}");
    i.ok(
        &t,
        &m,
        "euer.release",
        json!({ "year": 2026, "hash": e["stand_hash"], "checked": true }),
    )
    .await;
    let b = i.ok(&t, &m, "euer.transmit", json!({ "year": 2026 })).await;
    assert_eq!(b["eingabeblatt"][1]["nr"], 15, "{b}");
    i.ok(
        &t,
        &m,
        "euer.mark_as_transmitted",
        json!({ "year": 2026, "transferticket": "et-euer" }),
    )
    .await;

    // A GmbH keeps a balance sheet: no Einnahmenüberschussrechnung.
    let (tg, mg) = i.gmbh().await;
    let (s, r) = i.query(&tg, &mg, "euer.get", json!({ "year": 2026 })).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("not_allowed")), "{r}");
}

/// Home office, car and gifts of the Einnahmenüberschussrechnung (#211, #212, #213; catalog
/// est-az-006, est-kfz-001, est-ba-001): a room of her own is asked for the Mittelpunkt first; not the
/// Mittelpunkt, 230 days give 1.380 Euro of which 1.260 Euro stand in Zeile 67 and the rest is shown
/// as not deductible. A car at 70 percent business use is asked for its method; the 1 percent rule
/// gives 400 Euro per month in Zeile 20, 0,03 percent in Zeile 73 (deducted) and the
/// Entfernungspauschale in Zeile 74. A gift needs its recipient; two gifts to one recipient above the
/// Freigrenze stand in Zeile 63 "nicht abziehbar", one below it "abziehbar".
#[tokio::test]
async fn slow_home_office_car_and_gifts_in_the_euer() {
    let (i, vars) = seeded("2027-03-01T09:00:00Z", Some("muster-freiberuflerin")).await;
    let m = vars["freib"].clone();
    let pw = "muster-passwort-2026"; // leakguard: allow (synthetic seed password)
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "mia.muster@example.com", "password": pw }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, pw).await.unwrap();
    let setzen = |k: &'static str, w: Value| {
        let (t, m) = (t.clone(), m.clone());
        let i = &i;
        async move {
            i.ok(
                &t,
                &m,
                "filing.set_input",
                json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": k, "wert": w, "reason": "Angabe der Inhaberin" }),
            )
            .await
        }
    };
    let euer = || async {
        let (s, e) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
        assert_eq!(s, 200, "{e}");
        e
    };
    let zeile = |e: &Value, k: &str| -> Option<String> {
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == k)
            .map(|z| z["wert"].as_str().unwrap().to_string())
    };
    let fragen = |e: &Value| -> Vec<String> {
        e["questions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| q["schluessel"].as_str().unwrap().to_string())
            .collect()
    };
    // A value that does not fit its key is refused.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "filing.set_input",
            json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": "home_office.room", "wert": "keller", "reason": "x" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");

    setzen("home_office.room", json!("arbeitszimmer")).await;
    let e = euer().await;
    assert!(fragen(&e).contains(&"home_office.center".to_string()), "{e}");
    setzen("home_office.center", json!("no")).await;
    // The days of the Tagespauschale are asked, never taken as none (D-262).
    assert_eq!(fragen(&euer().await), ["home_office.days"]);
    setzen("home_office.days", json!(230)).await;
    let e = euer().await;
    assert_eq!(zeile(&e, "zeile_67").as_deref(), Some("1260.00"), "{e}");
    assert!(fragen(&e).is_empty(), "{e}");
    let w = e["warnings"].as_array().unwrap();
    assert!(
        w.iter()
            .any(|x| x["code"] == "tagespauschale_cap" && x["text"].as_str().unwrap().contains("120,00")),
        "{e}"
    );

    setzen("car.business_use_percent", json!("70")).await;
    let e = euer().await;
    assert!(fragen(&e).contains(&"car.method".to_string()), "{e}");
    for (k, w) in [
        ("car.method", json!("one_percent")),
        ("car.list_price", json!("40000.00")),
        ("car.distance_km", json!(10)),
        ("car.commute_days", json!(200)),
    ] {
        setzen(k, w).await;
    }
    // Drive, months and total costs decide the amount: asked, never assumed (D-262).
    let e = euer().await;
    assert_eq!(fragen(&e), ["car.acquired", "car.drive", "car.total_costs"], "{e}");
    assert!(zeile(&e, "zeile_20").is_none(), "{e}");
    for (k, w) in [
        ("car.drive", json!("combustion")),
        ("car.acquired", json!("2024-03-15")),
        ("car.total_costs", json!("8000.00")),
    ] {
        setzen(k, w).await;
    }
    let e = euer().await;
    assert_eq!(
        ["zeile_20", "zeile_73", "zeile_74"].map(|k| zeile(&e, k)),
        [Some("4800.00".into()), Some("1440.00".into()), Some("760.00".into())],
        "{e}"
    );
    assert_eq!(
        e["bericht"]["limited_expenses"]["car"]["private_use_month"], "400.00",
        "{e}"
    );

    // Gifts: the recipient is required; Kunde B gets 60 Euro in the year, Kunde A 40 Euro.
    let geschenk = |nr: &'static str, betrag: &'static str, an: Option<&'static str>| {
        let (t, m) = (t.clone(), m.clone());
        let i = &i;
        async move {
            let r = i
                .http
                .post(format!("{}/v1/files", i.url))
                .bearer_auth(&t)
                .header("decuma-mandant", &m)
                .header("content-type", "application/pdf")
                .body(format!("%PDF-1.4\n% {nr}\n%%EOF\n").into_bytes())
                .send()
                .await
                .unwrap();
            let d: Value = r.json().await.unwrap();
            let bel = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
            let mut e = json!({ "beleg_id": bel["beleg_id"], "paid": "bank", "belegdaten": {
                "belegart": "kleinbetragsrechnung", "issuer": "Muster Laden", "issuer_postal_address": "Marktplatz 1, 12345 Musterstadt",
                "leistung": "Präsentkorb", "belegdatum": "2026-12-01", "leistungsdatum": "2026-12-01", "rechnung_erhalten_am": "2026-12-01",
                "rows": [{ "category": "geschenk", "netto": betrag, "steuersatz": "0" }] } });
            if let Some(a) = an {
                e["gift"] = json!({ "recipient": a });
            }
            i.cmd(&t, &m, "buchung.record", e).await
        }
    };
    let (s, r) = geschenk("G-0", "30.00", None).await;
    assert_eq!(s, 422, "{r}");
    for (nr, b, a) in [
        ("G-1", "30.00", "Kunde B"),
        ("G-2", "30.00", "Kunde B"),
        ("G-3", "40.00", "Kunde A"),
    ] {
        let (s, r) = geschenk(nr, b, Some(a)).await;
        assert_eq!(s, 200, "{r}");
    }
    let e = euer().await;
    assert_eq!(
        (zeile(&e, "zeile_63"), zeile(&e, "zeile_63_nicht_abziehbar")),
        (Some("40.00".into()), Some("60.00".into())),
        "{e}"
    );
}

/// An unset Gewinnermittlung is asked with the proposal, never read as a balance sheet (kb
/// jahresabschluss/euer-und-anlage-aveuer.md, "Wer die Einnahmenüberschussrechnung nutzen darf"):
/// a Freiberufler gets the Rückfrage with the Einnahmenüberschussrechnung as proposal. The first
/// answer holds from the first Wirtschaftsjahr in Decuma: not for a year before it, but for a
/// year whose Buchungen are kept here.
#[tokio::test]
async fn an_unset_gewinnermittlung_is_asked_with_the_proposal() {
    let i = start("2027-03-01T09:00:00Z").await;
    let t = i.konto("freiberufler@example.org").await;
    let (s, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let b = i
        .ok(
            &t,
            &m,
            "betrieb.create",
            json!({ "name": "Muster Design", "person_id": r["persons"][0], "taetigkeitsart": "freiberuflich" }),
        )
        .await["id"]
        .clone();
    let (s, r) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    assert!(!r.to_string().contains("bilanziert"), "{r}");
    assert!(
        r["next_step"]
            .as_str()
            .unwrap()
            .contains("Vorschlag Einnahmenüberschussrechnung"),
        "{r}"
    );
    let e = i.query(&t, &m, "tax.settings", json!({})).await.1;
    assert_eq!(
        (&e["gewinnermittlung"], &e["gewinnermittlung_vorschlag"]),
        (&Value::Null, &json!("einnahmenueberschuss")),
        "{e}"
    );
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2027-03-01", "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    assert_eq!(
        i.query(&t, &m, "tax.settings", json!({})).await.1["gewinnermittlung"],
        "einnahmenueberschuss"
    );
    let (s, r) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    assert_eq!(s, 409, "2026 lies before Decuma: still asked {r}");
    i.ok(
        &t,
        &m,
        "buchung.post",
        json!({ "betrieb_id": b, "date": "2026-06-01", "text": "Rechnung", "rows": [
            { "konto": "1200", "side": "debit", "amount": "100.00" }, { "konto": "9000", "side": "credit", "amount": "100.00" }],
            "eigenbeleg": { "rationale": "Beispiel", "empfaenger": "Muster", "zweck": "Rechnung" } }),
    )
    .await;
    let (s, r) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    assert_eq!(s, 200, "2026 is kept in Decuma now: {r}");
}

/// The warning buchfuehrungsgrenze_ueberschritten (catalog ja-euer-018 to -020; kb
/// jahresabschluss/euer-und-anlage-aveuer.md, "Hinweis, wenn eine Grenze des § 141 AO überschritten
/// ist"): the seeded Freiberuflerin above 80.000 Euro profit gets none; as a Gewerbebetrieb she gets
/// it and the EÜR is still computed; the recorded notice of the Finanzamt refuses the EÜR from the
/// following year.
#[tokio::test]
async fn slow_euer_warns_above_the_limits_of_141_ao_and_the_notice_refuses_the_next_year() {
    let (i, vars) = seeded("2027-03-01T09:00:00Z", Some("muster-freiberuflerin")).await;
    let m = vars["freib"].clone();
    let pw = "muster-passwort-2026"; // leakguard: allow (synthetic seed password)
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "mia.muster@example.com", "password": pw }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, pw).await.unwrap();
    let warnt = |r: &Value| {
        r["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|w| w["code"] == "buchfuehrungsgrenze_ueberschritten")
            .cloned()
    };
    // 30.000 Euro more revenue with 5.700 Euro Umsatzsteuer received: profit 87.114 Euro (line 98).
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% AR-141\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bel = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": bel["beleg_id"], "paid": "bank", "belegdaten": {
            "belegart": "rechnung", "issuer": "Mia Muster", "belegdatum": "2026-11-30", "leistungsdatum": "2026-11-30",
            "rechnungsnummer": "AR-141", "rows": [{ "category": "erloes_inland_19", "netto": "30000.00", "steuersatz": "19" }] } }),
    )
    .await;
    let (s, e) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    assert_eq!(s, 200, "{e}");
    assert!(warnt(&e).is_none(), "a Freiberuflerin: no warning {e}");
    let ml = i.query(&t, &m, "mandant.get", json!({})).await.1;
    let b = &ml["betriebe"][0];
    i.ok(
        &t,
        &m,
        "betrieb.set_activity",
        json!({ "betrieb_id": b["id"], "start": b["taetigkeit_beginn"], "end": b["taetigkeit_ende"], "taetigkeitsart": "gewerbebetrieb" }),
    )
    .await;
    let (s, e) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    assert_eq!(s, 200, "computed, not refused: {e}");
    let w = warnt(&e).unwrap_or_else(|| panic!("{e}"));
    let text = w["text"]
        .as_str()
        .or(w["detail"].as_str())
        .unwrap_or_default()
        .to_string()
        + &w.to_string();
    assert!(
        text.contains("Der Gewinn dieses Betriebs liegt 2026 bei 87.114,00 Euro und damit über 80.000 Euro."),
        "{w}"
    );
    i.ok(
        &t,
        &m,
        "betrieb.set_buchfuehrungspflicht_notice",
        json!({ "betrieb_id": b["id"], "mitteilung_am": "2026-06-01" }),
    )
    .await;
    assert_eq!(
        i.query(&t, &m, "mandant.get", json!({})).await.1["betriebe"][0]["buchfuehrungspflicht_mitteilung_am"],
        "2026-06-01"
    );
    assert_eq!(i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await.0, 200);
    let (s, r) = i.query(&t, &m, "euer.get", json!({ "year": 2027 })).await;
    assert_eq!(s, 403, "{r}");
    assert!(
        r["detail"]
            .as_str()
            .is_some_and(|d| d.contains("Mitteilung des Finanzamts vom 01.06.2026")),
        "{r}"
    );
}

/// R-F-09 with kb legal/unternehmer-mehrere-betriebe.md, "Folgen für die Software": a natürliche
/// Person with two Betriebe files one Umsatzsteuer-Voranmeldung over both (§ 2 Abs. 1 Satz 2 UStG,
/// Abschnitt 2.7 Abs. 1 UStAE) and one Einnahmenüberschussrechnung per Betrieb (Anleitung zur
/// Anlage EÜR 2025: "Für jeden Betrieb ist eine separate Anlage EÜR zu übermitteln"), each from its
/// own Journal; without betrieb_id a query reads the main Betrieb (the first one), and the Belege
/// and the Journal filter by Betrieb.
#[tokio::test]
async fn slow_one_voranmeldung_over_the_betriebe_and_one_euer_per_betrieb() {
    let i = start("2027-03-01T09:00:00Z").await;
    let t = i.konto("zwei@example.org").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    let person = r["persons"][0].clone();
    let mut b = vec![];
    for (name, art) in [("Muster Design", "freiberuflich"), ("Muster Handel", "gewerbebetrieb")] {
        let r = i
            .ok(
                &t,
                &m,
                "betrieb.create",
                json!({ "name": name, "person_id": person, "taetigkeitsart": art }),
            )
            .await;
        b.push(r["id"].as_str().unwrap().to_string());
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
        json!({ "valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat",
            "kleinunternehmer": false, "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    for (betrieb, text, netto) in [(&b[0], "AR-D", "1000.00"), (&b[1], "AR-H", "500.00")] {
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
                json!({ "pages": [d["hash"]], "betrieb_id": betrieb }),
            )
            .await;
        i.ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": beleg["beleg_id"], "betrieb_id": betrieb, "paid": "bank", "belegdaten": {
                "belegart": "rechnung", "issuer": text, "belegdatum": "2026-03-10", "leistungsdatum": "2026-03-10",
                "rechnungsnummer": text, "rechnung_erhalten_am": "2026-03-10",
                "rows": [{ "category": "erloes_inland_19", "netto": netto, "steuersatz": "19" }] } }),
        )
        .await;
    }
    // Umsatzsteuer: the Unternehmer's, one Voranmeldung over both Betriebe.
    let (s, v) = i
        .query(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert_eq!(s, 200, "{v}");
    let kz81 = v["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == "81")
        .unwrap();
    assert_eq!(kz81["gemeldet"], "1500", "{kz81}");
    // Einkommensteuer: one Einnahmenüberschussrechnung per Betrieb, from its own Journal.
    let zeile = |e: &Value, nr: u64| {
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["nr"] == nr)
            .map(|z| z["wert"].clone())
    };
    let mut euer = vec![];
    for p in [
        json!({ "year": 2026 }),
        json!({ "year": 2026, "betrieb_id": b[0] }),
        json!({ "year": 2026, "betrieb_id": b[1] }),
    ] {
        let (s, e) = i.query(&t, &m, "euer.get", p).await;
        assert_eq!(s, 200, "{e}");
        euer.push((e["meldung"].clone(), zeile(&e, 8), zeile(&e, 15)));
    }
    assert_eq!(
        euer,
        [
            (json!("euer-2026"), Some(json!("3")), Some(json!("1000.00"))),
            (json!("euer-2026"), Some(json!("3")), Some(json!("1000.00"))),
            (
                json!(format!("euer-2026-{}", b[1])),
                Some(json!("2")),
                Some(json!("500.00"))
            ),
        ]
    );
    // The other yearly returns are not per Betrieb here.
    let (s, r) = i
        .query(
            &t,
            &m,
            "gewerbesteuererklaerung.get",
            json!({ "year": 2026, "betrieb_id": b[1] }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    // Belege and Journal filter by Betrieb.
    for liste in ["beleg.list", "journal.list"] {
        let (s, l) = i
            .query(&t, &m, liste, json!({ "filter": { "betrieb_id": [b[1]] } }))
            .await;
        assert_eq!((s, &l["total"]), (200, &json!(1)), "{liste}: {l}");
    }
}

/// The yearly returns in frist.list by Rechtsform (kb fristen/jahreserklaerungen-nach-rechtsform.md;
/// catalog fristen-rform-008 to -010, -013): a gewerblicher Einzelunternehmer gets the
/// Einkommensteuer with Anlage G and EÜR and a conditional Gewerbesteuer until the Gewerbeertrag is
/// recorded; a GbR gets the Feststellung, and a question instead of the Gewerbesteuer until it
/// states gewerblich or freiberuflich.
#[tokio::test]
async fn slow_frist_list_shows_the_yearly_returns_of_the_rechtsform() {
    let i = start("2027-03-01T09:00:00Z").await;
    let t = i.konto("rform@example.org").await;
    let jahr = |m: String| {
        let (i, t) = (&i, t.clone());
        async move {
            let (s, f) = i.query(&t, &m, "frist.list", json!({ "year": 2026 })).await;
            assert_eq!(s, 200, "{f}");
            let liste: Vec<(String, Value, Value)> = f["fristen"]
                .as_array()
                .unwrap()
                .iter()
                // The yearly returns; the hint on a missing Vorauszahlungsbescheid is verwaltung.rs's.
                .filter(|x| {
                    !matches!(
                        x["meldungsart"].as_str(),
                        Some("umsatzsteuer_voranmeldung" | "vorauszahlungsbescheid")
                    )
                })
                .map(|x| {
                    (
                        x["meldungsart"].as_str().unwrap().to_string(),
                        x["anlagen"].clone(),
                        x["conditional"].clone(),
                    )
                })
                .collect();
            (liste, f["warnings"].to_string())
        }
    };
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Erika Muster", "mandantenart": "natuerliche_person", "persons": [{ "first_name": "Erika", "last_name": "Muster" }] }),
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    i.ok(
        &t,
        &m,
        "betrieb.create",
        json!({ "name": "Muster Handel", "person_id": r["persons"][0], "taetigkeitsart": "gewerbebetrieb" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    let (l, _) = jahr(m.clone()).await;
    assert_eq!(
        l,
        [
            ("umsatzsteuererklaerung".into(), json!([]), json!(false)),
            (
                "einkommensteuer".into(),
                json!(["Anlage G", "Anlage EÜR"]),
                json!(false)
            ),
            ("gewerbesteuererklaerung".into(), json!([]), json!(true)),
        ]
    );
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "gewerbeertrag": "18000", "fehlbetrag_festgestellt": false }),
    )
    .await;
    let (l, _) = jahr(m.clone()).await;
    assert!(l.iter().all(|x| x.0 != "gewerbesteuererklaerung"), "{l:?}");
    // Asked for by the Finanzamt (§ 25 Abs. 1 Nr. 7 GewStDV, vw-vzp-005): due whatever the limit says.
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "requested_returns": ["gewerbesteuererklaerung"] }),
    )
    .await;
    let (l, _) = jahr(m.clone()).await;
    assert!(
        l.iter()
            .any(|x| x.0 == "gewerbesteuererklaerung" && x.2 == json!(false)),
        "{l:?}"
    );

    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Muster GbR", "mandantenart": "personengesellschaft", "rechtsform": "gbr" }),
        )
        .await;
    let g = r["mandant_id"].as_str().unwrap().to_string();
    let (l, w) = jahr(g.clone()).await;
    assert_eq!(
        l.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        ["umsatzsteuererklaerung", "feststellungserklaerung"]
    );
    assert!(
        w.contains("annual_return_question") && w.contains("betrieb.set_activity"),
        "{w}"
    );
    i.ok(
        &t,
        &g,
        "betrieb.set_activity",
        json!({ "betrieb_id": r["betrieb_id"], "taetigkeitsart": "freiberuflich" }),
    )
    .await;
    let (l, w) = jahr(g).await;
    assert_eq!(l.len(), 2, "{l:?}");
    assert!(!w.contains("annual_return_question"), "{w}");
}

/// WJ 2025 (#193): a GmbH founded 2025 closes its 2025 year (the 2025 rule data of Kontenrahmen,
/// Gliederung and Jahresabschluss) and its Körperschaftsteuererklärung 2025 shows the lines of the
/// 2025 forms; the Gewerbesteuer starts at GewSt 1 A Zeile 39.
#[tokio::test]
async fn slow_a_2025_year_closes_and_its_returns_show_the_2025_form_lines() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.konto("inhaberin@example.org").await;
    let (s, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let m = r["mandant_id"].as_str().unwrap().to_string();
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
        json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat",
            "kleinunternehmer": false, "wirtschaftsjahr_beginn_monat": 1, "finanzamt_land": "NW" }),
    )
    .await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    for (tag, text, soll, haben, betrag) in [
        ("2025-01-02", "Einzahlung Stammkapital", "1800", "2900", "25000.00"),
        ("2025-06-30", "Beratungsleistungen", "1800", "4400", "80000.00"),
        ("2025-07-01", "Büromiete", "6310", "1800", "12000.00"),
    ] {
        i.ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": tag, "text": text, "rows": [
                { "konto": soll, "side": "debit", "amount": betrag },
                { "konto": haben, "side": "credit", "amount": betrag } ],
                "eigenbeleg": { "rationale": "Synthetischer Beleg", "empfaenger": "Muster GmbH", "zweck": text } }),
        )
        .await;
    }
    let jahr = json!({ "year": 2025 });
    for (s, w) in [
        ("arbeitnehmer", json!({ "anzahl": "0" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
        ("rueckstellung_abschlusskosten", json!({ "betrag": "1500.00" })),
        ("hebesatz", json!({ "prozent": "400" })),
        ("haftungsverhaeltnisse", json!({ "keine": true })),
        ("vorschuesse_geschaeftsfuehrer", json!({ "keine": true })),
    ] {
        i.ok(
            &t,
            &m,
            "closing.set_input",
            json!({ "year": 2025, "schluessel": s, "wert": w }),
        )
        .await;
    }
    i.ok(&t, &m, "abschlussbuchung.adopt", jahr.clone()).await;
    for s in [
        "rueckstellung_abschlusskosten",
        "gewerbesteuer",
        "koerperschaftsteuer",
        "solidaritaetszuschlag",
    ] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.adopt",
            json!({ "year": 2025, "schluessel": s }),
        )
        .await;
    }
    i.ok(&t, &m, "jahresabschluss.prepare", jahr.clone()).await;

    let (s, k) = i.query(&t, &m, "koerperschaftsteuererklaerung.get", jahr.clone()).await;
    assert_eq!(s, 200, "{k}");
    let linie = |x: &Value, k: &str| -> Option<String> {
        x["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == k)
            .and_then(|z| z["formularzeile"].as_str().map(str::to_owned))
    };
    assert_eq!(
        linie(&k, "jahresueberschuss").as_deref(),
        Some("Anlage GK, Zeile 11"),
        "{k}"
    );
    assert_eq!(
        linie(&k, "summe_der_einkuenfte").as_deref(),
        Some("Anlage GK, Zeile 300; Anlage ZVE, Zeile 2; Anlage ZVE, Zeile 32"),
        "{k}"
    );
    let (s, g) = i.query(&t, &m, "gewerbesteuererklaerung.get", jahr).await;
    assert_eq!(s, 200, "{g}");
    assert_eq!(linie(&g, "gewinn").as_deref(), Some("GewSt 1 A, Zeile 39"), "{g}");
}

/// #193 item 1 (catalog ustva-2025-001, -005): Buchungen of 2025 with Steuerschlüssel book (the 2025
/// version of the keys) and the Voranmeldung of a 2025 month computes (the 2025 Formulardefinition);
/// a period before 2025 is refused with Mein ELSTER as the next step.
#[tokio::test]
async fn slow_a_2025_month_books_with_steuerschluessel_and_its_voranmeldung_computes() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.konto("inhaberin@example.org").await;
    let (s, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let m = r["mandant_id"].as_str().unwrap().to_string();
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
        json!({ "valid_from": "2024-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat",
            "kleinunternehmer": false, "wirtschaftsjahr_beginn_monat": 1, "finanzamt_land": "NW" }),
    )
    .await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Lizenz\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let beleg = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": beleg["beleg_id"], "belegdaten": { "belegart": "rechnung", "issuer": "Lieferant", "belegdatum": "2025-03-03",
            "leistungsdatum": "2025-03-03", "rechnungsnummer": "SL-1", "rechnung_erhalten_am": "2025-03-03", "rows": [] } }),
    )
    .await;
    for (tag, text, soll, haben, betrag, schluessel, konto) in [
        ("2025-03-14", "Beratung", "1200", "4400", "1190.00", "UST_19", "haben"),
        ("2025-03-20", "Lieferung", "1200", "4300", "535.00", "UST_7", "haben"),
        (
            "2025-03-03",
            "Software-Lizenz",
            "6300",
            "3300",
            "1190.00",
            "VST_19",
            "soll",
        ),
    ] {
        let (netto, brutto) = (if schluessel == "UST_7" { "500.00" } else { "1000.00" }, betrag);
        let rows = if konto == "haben" {
            json!([{ "konto": soll, "side": "debit", "amount": brutto },
                   { "konto": haben, "side": "credit", "amount": netto, "steuerschluessel": schluessel }])
        } else {
            json!([{ "konto": soll, "side": "debit", "amount": netto, "steuerschluessel": schluessel },
                   { "konto": haben, "side": "credit", "amount": brutto }])
        };
        let mut p = json!({ "date": tag, "leistungsdatum": tag, "text": text, "rows": rows });
        if konto == "soll" {
            (p["belege"], p["rechnung_erhalten_am"]) = (json!([beleg["beleg_id"]]), json!(tag));
        } else {
            p["eigenbeleg"] = json!({ "rationale": "Synthetischer Beleg", "empfaenger": "Muster GmbH", "zweck": text });
        }
        i.ok(&t, &m, "buchung.post", p).await;
    }
    let (s, f) = i
        .query(&t, &m, "filing.get", json!({ "meldung": "ustva-2025-03" }))
        .await;
    assert_eq!(s, 200, "{f}");
    let kz = |k: &str| {
        f["kennzahlen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["schluessel"] == k)
            .map(|w| w["gemeldet"].as_str().unwrap_or_default().to_owned())
    };
    assert_eq!(
        ["81", "86", "66", "83"].map(kz),
        [
            Some("1000".into()),
            Some("500".into()),
            Some("190.00".into()),
            Some("35.00".into())
        ],
        "{f}"
    );
    // ustva-2025-003 and -002: a restaurant Beleg of 2025 with 7 percent for Speisen is a Rückfrage;
    // at 19 percent on both items the full Vorsteuer counts in Kennzahl 66.
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Bewirtung\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bw = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    let essen = |speisen: &str| {
        json!({ "beleg_id": bw["beleg_id"], "paid": "bank", "bewirtung": { "occasion": "Projektbesprechung", "participants": ["Erika Muster", "Max Beispiel"] },
            "belegdaten": { "belegart": "kleinbetragsrechnung", "issuer": "Muster Gasthaus", "issuer_postal_address": "Marktplatz 1, 12345 Musterstadt",
            "leistung": "Speisen und Getränke laut Bon", "belegdatum": "2025-06-12", "leistungsdatum": "2025-06-12", "rechnung_erhalten_am": "2025-06-12",
            "rows": [{ "category": "bewirtung", "netto": "100.00", "steuersatz": speisen }, { "category": "bewirtung", "netto": "30.00", "steuersatz": "19" }] } })
    };
    let (s, r) = i.cmd(&t, &m, "buchung.record", essen("7")).await;
    assert_eq!(s, 422, "{r}");
    assert!(
        r["detail"]
            .as_str()
            .unwrap()
            .contains("vor dem 01.01.2026 gilt 19 Prozent"),
        "{r}"
    );
    i.ok(&t, &m, "buchung.record", essen("19")).await;
    let (_, f) = i
        .query(&t, &m, "filing.get", json!({ "meldung": "ustva-2025-06" }))
        .await;
    let kz66 = f["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == "66")
        .cloned();
    assert_eq!(kz66.map(|w| w["gemeldet"].clone()), Some(json!("24.70")), "{f}");
    // ustva-2025-005: December 2024 has no rule data; the refusal names Mein ELSTER.
    let (s, f) = i
        .query(&t, &m, "filing.get", json!({ "meldung": "ustva-2024-12" }))
        .await;
    assert_ne!(s, 200, "{f}");
    assert!(f.to_string().contains("Mein ELSTER"), "{f}");
}

/// The Feststellungserklärung of a GbR (#182; kb jahresabschluss/feststellung-gewinnverteilung-
/// personengesellschaft.md, catalog ja-fest-002 and -003 through the Commands): the questions of
/// the year, a Tätigkeitsvergütung booked as expense and classified as Sondervergütung comes back
/// with A, a Sonderbetriebsausgabe of B lowers only B; the sum equals the company; the share of
/// the Messbetrag in percent and the Messbetrag from the recorded Bescheid; a change of
/// Gesellschafter is a neutral refusal; Freigabe, input sheet and Transferticket. Year 2025 (#222: the EÜR
/// rule data of 2025), so the rows carry the lines of the Anlage FE-G 2025.
#[tokio::test]
async fn slow_feststellungserklaerung_of_a_gbr_with_sonderbereich() {
    let i = start("2026-03-02T09:00:00Z").await;
    let t = i.konto("gbr@example.org").await;
    let (_, r) = i
        .post(
            "/v1/commands/mandant.create",
            Some(&t),
            None,
            json!({ "display_name": "Muster GbR", "mandantenart": "personengesellschaft", "rechtsform": "gbr" }),
        )
        .await;
    let m = r["mandant_id"].as_str().unwrap().to_string();
    i.ok(
        &t,
        &m,
        "betrieb.set_activity",
        json!({ "betrieb_id": r["betrieb_id"], "taetigkeitsart": "gewerbebetrieb" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false, "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    let mut ids = vec![];
    for n in ["Gesellschafterin A", "Gesellschafterin B"] {
        ids.push(
            i.ok(
                &t,
                &m,
                "gesellschafter.create",
                json!({ "name": n, "haftung": "vollhafter" }),
            )
            .await["gesellschafter_id"]
                .clone(),
        );
    }
    let jahr = json!({ "year": 2025 });
    let fragen = |e: &Value| -> Vec<String> {
        e["questions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| q["schluessel"].as_str().unwrap().to_string())
            .collect()
    };
    let (s, e) = i.query(&t, &m, "feststellungserklaerung.get", jahr.clone()).await;
    assert_eq!(s, 200, "{e}");
    assert_eq!(
        fragen(&e),
        [
            "ergaenzungsbilanz",
            "gesellschafterwechsel",
            "schuldzinsen",
            "gewinnverteilung"
        ],
        "{e}"
    );

    // Revenue, and a Tätigkeitsvergütung to A booked as expense of the company.
    let (ir, tr, mr) = (&i, t.as_str(), m.as_str());
    let buchen = |p: Value| async move { ir.ok(tr, mr, "buchung.record", p).await };
    buchen(json!({ "paid": "bank", "text": "Leistung", "eigenbeleg": { "rationale": "Beleg fehlt", "empfaenger": "Kunde", "zweck": "Leistung" },
        "belegdaten": { "belegdatum": "2025-06-02", "leistungsdatum": "2025-06-02", "rows": [{ "category": "erloes_inland_19", "netto": "100000.00", "steuersatz": "19" }] } }))
    .await;
    let a = i
        .ok(&t, &m, "business_partner.create", json!({ "roles": ["lieferant"], "name": "Gesellschafterin A", "street": "Weg 1", "postal_code": "12345", "city": "Musterstadt", "beziehung": "gesellschafter" }))
        .await["business_partner_id"]
        .clone();
    let v = buchen(json!({ "business_partner_id": a, "paid": "bank", "text": "Tätigkeitsvergütung", "eigenbeleg": { "rationale": "Vertrag", "empfaenger": "Gesellschafterin A", "zweck": "Tätigkeit" },
        "belegdaten": { "belegdatum": "2025-12-01", "rows": [{ "category": "telefon_internet", "brutto": "24000.00", "steuersatz": "19", "steuerschluessel": "VST_KEINE" }] } }))
    .await;
    let angabe = |zeile: String, wert: Value| async move {
        ir.ok(tr, mr, "filing.set_input", json!({ "meldungsart": "feststellungserklaerung", "year": 2025, "zeile": zeile, "wert": wert, "reason": "Gesellschaftsvertrag" })).await;
    };
    angabe("gewinnverteilung".into(), json!({ "origin": "gesellschaftsvertrag", "shares": { ids[0].as_str().unwrap(): "50", ids[1].as_str().unwrap(): "50" } })).await;
    let (_, e) = i.query(&t, &m, "feststellungserklaerung.get", jahr.clone()).await;
    let zahlung = format!("zahlung.{}", v["buchung_id"].as_str().unwrap());
    assert!(fragen(&e).contains(&zahlung), "{e}");
    angabe(
        zahlung,
        json!({ "gesellschafter_id": ids[0], "classification": "sonderverguetung" }),
    )
    .await;
    angabe("schuldzinsen".into(), json!("0")).await;
    angabe("ergaenzungsbilanz".into(), json!(false)).await;
    angabe("gesellschafterwechsel".into(), json!(true)).await;
    let (_, e) = i.query(&t, &m, "feststellungserklaerung.get", jahr.clone()).await;
    assert!(
        e["nicht_unterstuetzt"]
            .as_str()
            .unwrap()
            .contains("ein- oder ausgetreten"),
        "{e}"
    );
    // The answer is changed: the newer one counts (the frozen clock moves on a second).
    i._clock.set("2026-03-02T09:00:01Z".parse().unwrap());
    angabe("gesellschafterwechsel".into(), json!(false)).await;
    i.ok(&t, &m, "sonderbereich.record", json!({ "gesellschafter_id": ids[1], "date": "2025-09-01", "kind": "sonderbetriebsausgabe", "amount": "1000.00", "text": "Fahrtkosten" })).await;
    let (_, e) = i.query(&t, &m, "feststellungserklaerung.get", jahr.clone()).await;
    assert_eq!(fragen(&e), ["messbetrag"], "{e}");
    for (kind, rows) in [
        ("jahresbescheid", json!({ "steuermessbetrag": "1890.00" })),
        ("gemeinde", json!({ "gewerbesteuer": "7560.00" })),
    ] {
        i.ok(&t, &m, "bescheid.record", json!({ "steuerart": "gewerbesteuer", "year": 2025, "kind": kind, "date": "2026-02-02", "bekanntgabeweg": "post",
            "angaben": { "rows": rows, "rechtsbehelf": "Widerspruch", "rechtsbehelf_bis": "2026-03-04" } }))
        .await;
    }
    let (_, e) = i.query(&t, &m, "feststellungserklaerung.get", jahr.clone()).await;
    assert!(fragen(&e).is_empty() && e["nicht_unterstuetzt"].is_null(), "{e}");
    let w = |k: &str| {
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == k)
            .unwrap_or_else(|| panic!("{k} {e}"))["wert"]
            .as_str()
            .unwrap()
            .parse::<decuma_core::Betrag>()
            .unwrap()
    };
    // Laufende Einkünfte after the expense, by the key; the Sondervergütung back with A.
    let laufend = w("gesellschaft.zeile_3");
    assert_eq!(w("beteiligter_1.laufend") + w("beteiligter_2.laufend"), laufend);
    assert_eq!(
        (
            w("beteiligter_1.sonder").to_string(),
            w("beteiligter_2.sonder").to_string()
        ),
        ("24000.00".into(), "-1000.00".into())
    );
    assert_eq!(
        w("beteiligter_1.einkuenfte") + w("beteiligter_2.einkuenfte"),
        w("gesellschaft.einkuenfte")
    );
    assert_eq!(w("gesellschaft.einkuenfte"), laufend + w("gesellschaft.zeile_7"));
    assert_eq!(
        (
            w("beteiligter_1.prozent").to_string(),
            w("gesellschaft.messbetrag").to_string()
        ),
        ("50.00".into(), "1890.00".into())
    );
    // Zeile 124 as amount: the Messbetrag times the percentage, to the cent (ja-fest-017).
    assert_eq!(w("beteiligter_1.messbetrag").to_string(), "945.00");
    // The lines of the Anlage FE-G 2025 (ELSTER Anleitung 2025, kb "Rechtsgrundlagen").
    let zeile = |k: &str| {
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == k)
            .and_then(|z| z["formularzeile"].as_str())
            .map(String::from)
    };
    for (k, l) in [
        ("gesellschaft.zeile_3", "Anlage FE-G, Zeile 3"),
        ("gesellschaft.zeile_7", "Anlage FE-G, Zeile 7"),
        ("gesellschaft.messbetrag", "Anlage FE-G, Zeile 27"),
        ("beteiligter_1.laufend", "Anlage FE-G, Zeile 103 (Beteiligter 1)"),
        ("beteiligter_2.sonder", "Anlage FE-G, Zeile 106 (Beteiligter 2)"),
        ("beteiligter_1.messbetrag", "Anlage FE-G, Zeile 124 (Beteiligter 1)"),
    ] {
        assert_eq!(zeile(k).as_deref(), Some(l), "{k} {e}");
    }

    i.ok(
        &t,
        &m,
        "feststellungserklaerung.release",
        json!({ "year": 2025, "hash": e["stand_hash"], "checked": true }),
    )
    .await;
    let b = i.ok(&t, &m, "feststellungserklaerung.transmit", jahr.clone()).await;
    assert!(b["eingabeblatt"].to_string().contains("-1000.00"), "{b}");
    i.ok(
        &t,
        &m,
        "feststellungserklaerung.mark_as_transmitted",
        json!({ "year": 2025, "transferticket": "et-fe" }),
    )
    .await;
    let (_, e) = i.query(&t, &m, "feststellungserklaerung.get", jahr).await;
    assert_eq!(e["state"], "uebermittelt", "{e}");
}

/// The monthly Buchung of the private use of a car (#230, catalog est-kfz-017): list price 40.000 Euro,
/// combustion, 70 percent business use, Vorsteuer deducted at acquisition: per month Privatkonto 460,80
/// against 4645 320,00 with 60,80 Umsatzsteuer and 4639 80,00. A second run books nothing; a changed list
/// price cancels each month and books it anew. Zeile 20 of the EÜR is the booked amount, never twice;
/// Kostendeckelung and an electric car are refused with the question.
#[tokio::test]
async fn slow_car_private_use_booked_monthly() {
    let (i, vars) = seeded("2027-03-01T09:00:00Z", Some("muster-freiberuflerin")).await;
    let m = vars["freib"].clone();
    let pw = "muster-passwort-2026"; // leakguard: allow (synthetic seed password)
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "mia.muster@example.com", "password": pw }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, pw).await.unwrap();
    let setzen = |k: &'static str, w: Value| {
        let (t, m) = (t.clone(), m.clone());
        let i = &i;
        async move {
            i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": k, "wert": w, "reason": "Angabe der Inhaberin" }))
                .await
        }
    };
    for (k, w) in [
        ("car.business_use_percent", json!("70")),
        ("car.method", json!("one_percent")),
        ("car.list_price", json!("40000.00")),
        ("car.drive", json!("combustion")),
        ("car.acquired", json!("2024-03-15")),
        ("car.total_costs", json!("8000.00")),
    ] {
        setzen(k, w).await;
    }
    let buchen = || i.cmd(&t, &m, "car.post_private_use", json!({ "year": 2026 }));
    // Whether the Vorsteuer was deducted at acquisition decides the simplification: asked first.
    let (s, r) = buchen().await;
    assert_eq!(s, 422, "{r}");
    setzen("car.acquired_with_vorsteuer", json!(true)).await;
    // Booked up to May only: Zeile 20 adds the rest, the months not booked are named (est-kfz-019 Nr. 1).
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "car.post_private_use",
            json!({ "year": 2026, "until": "2026-05-31" }),
        )
        .await;
    assert_eq!((s, r["posted"].as_array().map(Vec::len)), (200, Some(5)), "{r}");
    let (_, e) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    assert!(
        e.to_string().contains("ist für Juni bis Dezember nicht gebucht") && e["questions"] == json!([]),
        "{e}"
    );
    let (s, r) = buchen().await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["posted"].as_array().unwrap().len(), 7, "{r}");
    let zeilen = |id: &Value| {
        let (t, m, id) = (t.clone(), m.clone(), id.clone());
        let i = &i;
        async move {
            let (_, b) = i.query(&t, &m, "buchung.get", json!({ "buchung_id": id })).await;
            let mut v: Vec<(String, String, String)> = b["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|z| {
                    (
                        z["konto"].as_str().unwrap().into(),
                        z["side"].as_str().unwrap().into(),
                        z["amount"].as_str().unwrap().into(),
                    )
                })
                .collect();
            v.sort();
            v
        }
    };
    let s = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(
        zeilen(&r["posted"][0][1]).await,
        [
            s("2131", "debit", "460.80"),
            s("3806", "credit", "60.80"),
            s("4639", "credit", "80.00"),
            s("4645", "credit", "320.00")
        ]
    );
    let euer = || async {
        let (st, e) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
        assert_eq!(st, 200, "{e}");
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == "zeile_20")
            .map(|z| z["wert"].as_str().unwrap().to_string())
    };
    assert_eq!(euer().await.as_deref(), Some("4800.00"));
    // Idempotent: the same months are not booked twice.
    let (_, r) = buchen().await;
    assert_eq!(
        (
            r["posted"].as_array().unwrap().len(),
            r["unchanged"].as_array().unwrap().len()
        ),
        (0, 12),
        "{r}"
    );
    // A changed basis: Storno and a new Buchung per month, never an edit.
    // A later statement (the clock stands still in the test; the newest Angabe counts).
    i._clock.set("2027-03-01T10:00:00Z".parse().unwrap());
    setzen("car.list_price", json!("41000.00")).await;
    let (_, r) = buchen().await;
    assert_eq!(
        (
            r["posted"].as_array().unwrap().len(),
            r["cancelled"].as_array().unwrap().len()
        ),
        (12, 12),
        "{r}"
    );
    assert_eq!(
        zeilen(&r["posted"][11][1]).await,
        [
            s("2131", "debit", "472.32"),
            s("3806", "credit", "62.32"),
            s("4639", "credit", "82.00"),
            s("4645", "credit", "328.00")
        ]
    );
    assert_eq!(euer().await.as_deref(), Some("4920.00"));
    // Sold at the end of September: more booked than the value of nine months is a question that keeps
    // the return from the Freigabe, with the Storno of October to December proposed (est-kfz-019 Nr. 2).
    setzen("car.disposed", json!("2026-09-30")).await;
    let (_, e) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    let q = e["questions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["schluessel"] == "car.private_use_booked")
        .cloned();
    assert!(
        q.is_some_and(|q| q["question"].as_str().unwrap().contains("Storno Oktober bis Dezember")),
        "{e}"
    );
    // Kostendeckelung and a fraction of the list price: a question, no Buchung (est-kfz-017 Nr. 2, 3).
    i._clock.set("2027-03-01T11:00:00Z".parse().unwrap());
    setzen("car.total_costs", json!("3000.00")).await;
    let (st, r) = buchen().await;
    assert_eq!(st, 422, "{r}");
    i._clock.set("2027-03-01T12:00:00Z".parse().unwrap());
    setzen("car.total_costs", json!("8000.00")).await;
    setzen("car.drive", json!("electric")).await;
    let (st, r) = buchen().await;
    assert_eq!(st, 422, "{r}");
}

/// One input of the home-office days per Person and year for the Anlage N and the EÜR (#231, catalog
/// est-az-014): 60 days for the employment alone, 80 for the Betrieb, 40 with both assigned 30 to the
/// Betrieb: Zeile 67 660 Euro, Anlage N 70 days (420 Euro). With 100 days for the employment the 220 days
/// exceed 210: a question on both sides and no Tagespauschale on either until the side to cut is named.
/// The Anlage N is offered for 2025 only and the seed's EÜR starts in 2026: the same input per year is
/// read by the EÜR of 2026 and the Anlage N of 2025.
#[tokio::test]
async fn slow_home_office_days_one_input_for_both_sides() {
    let (i, vars) = seeded("2027-03-01T09:00:00Z", Some("muster-freiberuflerin")).await;
    let (m, mia) = (vars["freib"].clone(), vars["mia"].clone());
    let pw = "muster-passwort-2026"; // leakguard: allow (synthetic seed password)
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "mia.muster@example.com", "password": pw }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    decuma_server::zweiter_faktor_einschalten(&i.app, &t, pw).await.unwrap();
    i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": "home_office.room", "wert": "arbeitsecke", "reason": "Angabe der Inhaberin" }))
        .await;
    i.ok(&t, &m, "tax_return.create", json!({ "year": 2025 })).await;
    i.ok(&t, &m, "input.set", json!({ "year": 2025, "kind": "lohnsteuerbescheinigung", "bezug": mia, "werte": { "bruttoarbeitslohn": "40000.00" } })).await;
    // The days of input.set are replaced by the one input.
    i.ok(&t, &m, "input.set", json!({ "year": 2025, "kind": "arbeit", "bezug": mia, "werte": { "tage_zu_hause": 50, "arbeitsmittel": "2000.00" } })).await;
    let tage = |nur_anstellung: i64, cut: Option<&'static str>| {
        let (t, m, mia) = (t.clone(), m.clone(), mia.clone());
        let i = &i;
        async move {
            let mut r = Value::Null;
            for jahr in [2025, 2026] {
                r = i.ok(&t, &m, "home_office.set_days", json!({ "person_id": mia, "year": jahr, "only_employment": nur_anstellung, "only_business": 80, "shared": 40,
                    "assigned": { "business": 30, "employment": 10 }, "cut": cut, "reason": "Kalender der Inhaberin" }))
                    .await;
            }
            r
        }
    };
    let stand = || async {
        let (s, e) = i.query(&t, &m, "euer.get", json!({ "year": 2026 })).await;
        assert_eq!(s, 200, "{e}");
        let z67 = e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["schluessel"] == "zeile_67")
            .map(|z| z["wert"].as_str().unwrap().to_string());
        let frage = e["questions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["schluessel"] == "home_office_days");
        let (_, n) = i.query(&t, &m, "tax_return.get", json!({ "year": 2025 })).await;
        let wk = n["result"]["einzeln"][0]["einkuenfte"][0]["werbungskosten_n"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let offen = n["offene_punkte"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "home_office_cap_side");
        (z67, frage, wk, offen)
    };
    let r = tage(60, None).await;
    assert_eq!(
        (r["result"]["days_anlage_n"].as_i64(), r["result"]["days_euer"].as_i64()),
        (Some(70), Some(110)),
        "{r}"
    );
    assert_eq!(stand().await, (Some("660.00".into()), false, "2420.00".into(), false));
    tage(100, None).await;
    assert_eq!(stand().await, (None, true, "2000.00".into(), true));
    // Answered: the employment side is cut by the 10 days above 210.
    tage(100, Some("employment")).await;
    assert_eq!(stand().await, (Some("660.00".into()), false, "2600.00".into(), false));
    // Shared days that do not add up are refused.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "home_office.set_days",
            json!({ "person_id": mia, "year": 2026, "only_employment": 0, "only_business": 0, "shared": 40,
            "assigned": { "business": 30, "employment": 5 }, "reason": "x" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
}
