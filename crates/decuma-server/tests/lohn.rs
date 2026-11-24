//! Lohn 1 (#133): one test per acceptance criterion of the backend, against a local instance with
//! the clock set. The Muster GmbH of the kb (lohn/beispiel-muster-gmbh-lohn-2026.md), synthetic.
//! Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_core::{SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

const PASSWORT: &str = "Muster-Passwort-4711";

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    http: reqwest::Client,
}

/// The Konten of the payroll Kategorien, added to the Kontenrahmen of the build as a test version
/// until the Kontenrahmen ships them (Reports 1).
fn regeln() -> Vec<decuma_regelwerk::Datei> {
    let mut d = decuma_regelwerk::eingebaut();
    let k = d.iter_mut().find(|d| d.name.contains("kontenrahmen-skr04")).unwrap();
    if !k.text.contains("schluessel = \"3730\"") {
        for (nr, name, klasse, art, posten) in [
            (
                "3720",
                "Verbindlichkeiten aus Lohn und Gehalt",
                3,
                "passiv",
                "Passiva C. 8.",
            ),
            (
                "3730",
                "Verbindlichkeiten aus Lohnsteuer und Kirchensteuer",
                3,
                "passiv",
                "Passiva C. 8.",
            ),
            (
                "3740",
                "Verbindlichkeiten im Rahmen der sozialen Sicherheit",
                3,
                "passiv",
                "Passiva C. 8.",
            ),
            ("6020", "Gehälter", 6, "aufwand", "GuV 6. a)"),
            ("6024", "Geschäftsführergehälter", 6, "aufwand", "GuV 6. a)"),
            ("6110", "Gesetzliche soziale Aufwendungen", 6, "aufwand", "GuV 6. b)"),
            ("6035", "Löhne für geringfügig Beschäftigte", 6, "aufwand", "GuV 6. a)"),
            (
                "6036",
                "Pauschale Steuer für geringfügig Beschäftigte",
                6,
                "aufwand",
                "GuV 6. a)",
            ),
            (
                "6171",
                "Soziale Abgaben für geringfügig Beschäftigte",
                6,
                "aufwand",
                "GuV 6. b)",
            ),
        ] {
            k.text.push_str(&format!(
                "\n[[eintrag]]\nschluessel = \"{nr}\"\nbezeichnung = \"{name}\"\nklasse = {klasse}\nart = \"{art}\"\nposten = \"{posten}\"\nnorm = \"§ 266, § 275 HGB\"\nnummer_geprueft = true\n"
            ));
        }
    }
    d
}

async fn start(zeit: &str) -> I {
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").unwrap())
        .await
        .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new(zeit.parse().unwrap()));
    decuma_regelwerk::laden(&pool, &regeln(), decuma_core::Clock::now(&*clock))
        .await
        .unwrap();
    let ablage_dir = std::env::temp_dir().join(format!("decuma-test-ablage-{}", Uuid::new_v4().simple()));
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", ablage_dir.display())).unwrap();
    let app = App::open(pool, clock.clone(), decuma_server::registry("").unwrap(), ablage, true).unwrap();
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
    }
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
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> (u16, Value) {
        self.post(&format!("/v1/queries/{name}"), Some(t), Some(m), p).await
    }
    async fn mandant(&self) -> (String, String) {
        let email = "lohn@example.org";
        self.post(
            "/v1/commands/account.registrieren",
            None,
            None,
            json!({ "email": email, "passwort": PASSWORT }),
        )
        .await;
        let post = self.app.exec.services.get::<decuma_ports::Sammler>().unwrap().liste();
        let link = post.iter().rev().find(|n| n.an == email).unwrap().link.clone().unwrap();
        self.post(
            "/v1/commands/account.email_bestaetigen",
            None,
            None,
            json!({ "token": link.split("token=").nth(1).unwrap() }),
        )
        .await;
        let (_, r) = self
            .post(
                "/v1/commands/sitzung.anmelden",
                None,
                None,
                json!({ "email": email, "passwort": PASSWORT }),
            )
            .await;
        let t = r["token"].as_str().unwrap().to_string();
        let (s, r) = self
            .post(
                "/v1/commands/mandant.anlegen",
                Some(&t),
                None,
                json!({ "anzeigename": "Muster GmbH", "mandantenart": "juristische_person" }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
        (t, r["mandant_id"].as_str().unwrap().to_string())
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.ablage_dir);
        self.db.drop().await.unwrap();
    }
}

fn codes(r: &Value) -> Vec<String> {
    r["warnungen"]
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
            "krankenkasse.anlegen",
            json!({ "gueltig_ab": "2026-01-01", "name": "Muster-Krankenkasse", "betriebsnummer": "00000001",
                    "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00", "umlagesatz_u2": "0.50" }),
        )
        .await;
    i.ok(
        t,
        m,
        "lohn.einstellungen_setzen",
        json!({ "gueltig_ab": "2026-01-01", "einstellungen": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat" } }),
    )
    .await;
    let gf = i
        .ok(
            t,
            m,
            "arbeitnehmer.anlegen",
            json!({ "name": "Martin Muster", "gueltig_ab": "2026-01-01", "stand": {
                "art": "geschaeftsfuehrer", "beginn": "2020-01-01", "arbeitslohn": "6000.00",
                "lohnsteuer": merkmale(None, "600.00"), "elstam_abgerufen_am": "2026-01-05",
                "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false },
                "status_herkunft": "eigene_angabe" } }),
        )
        .await;
    assert!(codes(&gf).contains(&"status_eigene_angabe".to_string()), "{gf}");
    let anna = i
        .ok(
            t,
            m,
            "arbeitnehmer.anlegen",
            json!({ "name": "Anna Beispiel", "gueltig_ab": "2026-01-01", "stand": {
                "art": "angestellte", "beginn": "2026-01-01", "arbeitslohn": "5000.00",
                "lohnsteuer": merkmale(Some("ev"), "0"), "elstam_abgerufen_am": "2026-01-05",
                "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true,
                        "zusatzbeitragssatz": "0", "kinderlos_ueber_23": true },
                "krankenkasse_id": kk["krankenkasse_id"] } }),
        )
        .await;
    (
        gf["arbeitnehmer_id"].as_str().unwrap().into(),
        anna["arbeitnehmer_id"].as_str().unwrap().into(),
    )
}

fn abrechnung(r: &Value, nr: u64) -> &Value {
    r["ergebnis"]["abrechnungen"]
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
async fn muster_januar_end_to_end() {
    let i = start("2026-01-15T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    let (_gf, anna) = muster(&i, &t, &m).await;

    let (s, v) = i.q(&t, &m, "lohnlauf.vorschau", json!({ "monat": "2026-01" })).await;
    assert_eq!(s, 200, "{v}");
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
    let p = json!({ "monat": "2026-01", "lohnzahlung": "2026-01-30" });
    let (x, y) = tokio::join!(
        i.cmd(&t, &m, "lohnlauf.abrechnen", p.clone()),
        i.cmd(&t, &m, "lohnlauf.abrechnen", p.clone())
    );
    let mut stati = [x.0, y.0];
    stati.sort();
    assert_eq!(stati, [200, 409], "{x:?} {y:?}");
    let (erster, zweiter) = if x.0 == 409 { (y.1, x.1) } else { (x.1, y.1) };
    assert!(
        codes(&erster).contains(&"kirchensteuer_ohne_kappung".to_string()),
        "{erster}"
    );
    assert_eq!(zweiter["next_step"], "Lauf korrigieren", "{zweiter}");

    // The Buchungen: 3730 Haben 2154.32, 3740 Haben 1087.50 + 1190.00, 3720 Haben 7758.18.
    for (konto, haben) in [
        ("3730", "2154.32"),
        ("3740", "2277.50"),
        ("3720", "7758.18"),
        ("6110", "0"),
    ] {
        let (s, b) = i.q(&t, &m, "konto.blatt", json!({ "konto": konto })).await;
        assert_eq!(s, 200, "{b}");
        let summe: decuma_core::Betrag = b["zeilen"]
            .as_array()
            .unwrap()
            .iter()
            .map(|z| z["haben"].as_str().unwrap().parse::<decuma_core::Betrag>().unwrap())
            .sum();
        assert_eq!(summe, haben.parse().unwrap(), "{konto}: {b}");
    }

    let (s, la) = i
        .q(&t, &m, "lohnsteuer_anmeldung.lesen", json!({ "monat": "2026-01" }))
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
    assert_eq!(kz("42")["abrechnungen"], json!([[1, "1301.50"], [2, "782.41"]]));
    assert_eq!(kz("61")["abrechnungen"], json!([[2, "70.41"]]));
    assert_eq!(kz("83")["wert"], "2154.32");
    assert_eq!(la["journal_stimmt"], true);
    assert_eq!(la["frist"], "2026-02-10");

    // A change into the settled month is refused; a change from February is fine.
    let stand = |ab: &str| {
        json!({ "arbeitnehmer_id": _gf, "gueltig_ab": ab, "stand": {
        "art": "geschaeftsfuehrer", "beginn": "2020-01-01", "arbeitslohn": "6500.00",
        "lohnsteuer": merkmale(None, "600.00"), "elstam_abgerufen_am": "2026-01-05",
        "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false },
        "status_herkunft": "eigene_angabe" } })
    };
    let (s, r) = i.cmd(&t, &m, "arbeitnehmer.aendern", stand("2026-01-01")).await;
    assert_eq!((s, r["next_step"].as_str()), (409, Some("Lauf korrigieren")), "{r}");
    i.ok(&t, &m, "arbeitnehmer.aendern", stand("2026-02-01")).await;
    let _ = anna;

    // Correction: Storno of both Buchungen, the run marked as replaced, a new ordinary run.
    let k = i
        .ok(&t, &m, "lohnlauf.korrigieren", json!({ "monat": "2026-01" }))
        .await;
    assert_eq!(k["storno"].as_array().unwrap().len(), 2);
    i.ok(&t, &m, "lohnlauf.abrechnen", p).await;
    let (_, laeufe) = i.q(&t, &m, "lohnlauf.lesen", json!({ "monat": "2026-01" })).await;
    let ersetzt: Vec<bool> = laeufe
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["ersetzt"].as_bool().unwrap())
        .collect();
    assert_eq!(ersetzt, [true, false]);
    let (_, b) = i.q(&t, &m, "konto.blatt", json!({ "konto": "3730" })).await;
    assert_eq!(
        b["zeilen"].as_array().unwrap().len(),
        3,
        "original, Storno, new run: {b}"
    );

    // 2027: the draft values are refused, naming one.
    let (s, r) = i.q(&t, &m, "lohnlauf.vorschau", json!({ "monat": "2027-01" })).await;
    assert_eq!(s, 409, "{r}");
    assert_eq!(r["next_step"], "Regelwerk aktualisieren");

    // The query for an agent: the same Lohnsteuer as the run.
    let (s, r) = i
        .q(
            &t,
            &m,
            "lohnsteuer.berechnen",
            json!({ "monat": "2026-01", "arbeitslohn": "5000.00", "land": "NW",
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
            "lohnsteuer.berechnen",
            json!({ "monat": "2026-03", "arbeitslohn": "3000.00",
                    "lohnsteuer": { "steuerklasse": 3, "faktor": "0.900" },
                    "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true } }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "arbeitnehmer.anlegen",
            json!({ "name": "Neu", "gueltig_ab": "2026-03-01", "stand": {
                "art": "geschaeftsfuehrer", "beginn": "2026-03-01", "arbeitslohn": "4000.00",
                "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-03-01",
                "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false } } }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    i.ok(
        &t,
        &m,
        "arbeitnehmer.anlegen",
        json!({ "name": "Teilmonat", "gueltig_ab": "2026-03-16", "stand": {
            "art": "geschaeftsfuehrer", "beginn": "2026-03-16", "arbeitslohn": "4000.00",
            "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-03-16",
            "sv": { "krankenversicherung": "keine", "rentenversicherung": false, "arbeitslosenversicherung": false, "beschaeftigter": false },
            "status_herkunft": "bescheid" } }),
    )
    .await;
    let (s, r) = i.q(&t, &m, "lohnlauf.vorschau", json!({ "monat": "2026-03" })).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(r["detail"].as_str().unwrap_or_default().contains("Teilmonat"), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "lohnlauf.abrechnen",
            json!({ "monat": "2026-02", "lohnzahlung": "2026-03-02" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    i.ende().await;
}

async fn summe(i: &I, t: &str, m: &str, konto: &str, seite: &str) -> decuma_core::Betrag {
    let (s, b) = i.q(t, m, "konto.blatt", json!({ "konto": konto })).await;
    assert_eq!(s, 200, "{b}");
    b["zeilen"]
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
async fn minijob_lauf() {
    let i = start("2026-11-10T10:00:00Z").await;
    let (t, m) = i.mandant().await;
    i.ok(
        &t,
        &m,
        "lohn.einstellungen_setzen",
        json!({ "gueltig_ab": "2026-01-01", "einstellungen": { "land": "NW", "u1_pflichtig": true } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "arbeitnehmer.anlegen",
        json!({ "name": "Aushilfe", "gueltig_ab": "2026-11-01", "stand": {
            "art": "minijob", "beginn": "2026-11-01", "arbeitslohn": "500.00",
            "lohnsteuer": merkmale(None, "0"), "elstam_abgerufen_am": "2026-11-01",
            "sv": { "krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": false } } }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "lohnlauf.abrechnen",
            json!({ "monat": "2026-11", "lohnzahlung": "2026-11-30" }),
        )
        .await;
    let bn = &r["ergebnis"]["beitragsnachweise"]["Minijob-Zentrale"];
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
        .q(&t, &m, "lohnsteuer_anmeldung.lesen", json!({ "monat": "2026-11" }))
        .await;
    assert_eq!(s, 422, "{r}");
    let (s, r) = i
        .q(
            &t,
            &m,
            "lohnsteuer_anmeldung.zeitraum_vorschlag",
            json!({ "jahr": 2026, "grundlage": { "vorjahr": { "lohnsteuer": "18000.00", "monate": 12 } } }),
        )
        .await;
    assert_eq!((s, r["vorschlag"].as_str()), (200, Some("monat")), "{r}");
    let (s, r) = i
        .q(
            &t,
            &m,
            "lohnsteuer_anmeldung.zeitraum_vorschlag",
            json!({ "jahr": 2026, "grundlage": { "neu": { "lohnsteuer_erster_voller_monat": null } } }),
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
        "lohn.einstellungen_setzen",
        json!({ "gueltig_ab": "2026-11-01", "einstellungen": { "land": "NW", "u1_pflichtig": true, "anmeldungszeitraum": "monat" } }),
    )
    .await;
    let (_, la) = i
        .q(&t, &m, "lohnsteuer_anmeldung.lesen", json!({ "monat": "2026-11" }))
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
