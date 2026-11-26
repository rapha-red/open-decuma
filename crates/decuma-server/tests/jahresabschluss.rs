//! Year-end 1 (#131): one path through the Commands against a local instance with the clock set,
//! from the purchase of an Anlage to the locked year and its Berichtigung. Amounts are round and
//! synthetic. Needs DECUMA_DEV_POSTGRES_URL. The catalog cases ja-anlage-024, ja-wechsel-004,
//! -007 to -014 point here.

use std::sync::Arc;

use decuma_core::{SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

const PASSWORT: &str = "Muster-Passwort-4711";

struct I {
    _clock: Arc<SettableClock>,
    _db: DevDatabase,
    url: String,
    app: App,
    http: reqwest::Client,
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
    let dir = std::env::temp_dir().join(format!("decuma-test-ablage-{}", Uuid::new_v4().simple()));
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", dir.display())).unwrap();
    let app = App::open(pool, clock.clone(), decuma_server::registry("").unwrap(), ablage, true).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = decuma_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    I {
        _clock: clock,
        _db: db,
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
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.post(&format!("/v1/queries/{name}"), Some(t), Some(m), p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    async fn gmbh(&self) -> (String, String) {
        let email = "inhaberin@example.org";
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
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
        let (s, r) = self
            .post(
                "/v1/commands/mandant.anlegen",
                Some(&t),
                None,
                json!({ "anzeigename": "Muster GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh" }),
            )
            .await;
        assert_eq!(s, 200, "{r}");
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
        (t, m)
    }
    /// A manual Buchung with an Eigenbeleg; (status, result).
    async fn buchen(&self, t: &str, m: &str, datum: &str, soll: &str, haben: &str, betrag: &str) -> (u16, Value) {
        self.cmd(
            t,
            m,
            "buchung.buchen",
            json!({ "datum": datum, "text": "Muster", "zeilen": [
                { "konto": soll, "seite": "soll", "betrag": betrag },
                { "konto": haben, "seite": "haben", "betrag": betrag }],
                "eigenbeleg": { "begruendung": "Test", "empfaenger": "Muster", "zweck": "Muster" } }),
        )
        .await
    }
}

fn vorschlag<'a>(v: &'a Value, s: &str) -> &'a Value {
    v["vorschlaege"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["schluessel"] == s)
        .unwrap_or(&Value::Null)
}

/// Grundstücke and Anlagen im Bau get no entry in the Anlagenverzeichnis (orchestrator decision
/// 2026-11-26, protective until the kb covers them): refused with a next step in plain words.
#[tokio::test]
async fn no_entry_for_land_or_assets_under_construction() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    for (nummer, bezeichnung) in [
        ("0215", "Unbebautes Grundstück Muster"),
        ("0705", "Anlage im Bau Muster"),
    ] {
        // 0705 (A. II. 4.) is a Konto of the Kontenrahmen Nachtrag 2 (Anzahlung auf Grundstücke).
        if nummer == "0215" {
            i.ok(
                &t,
                &m,
                "konto.anlegen",
                json!({ "nummer": nummer, "art": "aktiv", "bezeichnung": bezeichnung }),
            )
            .await;
        }
        let (s, kauf) = i.buchen(&t, &m, "2026-07-01", nummer, "1800", "50000.00").await;
        assert_eq!(s, 200, "{kauf}");
        let neu = json!({ "buchung_id": kauf["buchung_id"], "bezeichnung": bezeichnung, "lieferung": "2026-07-01" });
        let (s, r) = i.cmd(&t, &m, "anlage.anlegen", neu).await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
        assert!(
            r["next_step"]
                .as_str()
                .unwrap()
                .starts_with("Führe Verzeichnis und Abschreibung"),
            "{r}"
        );
    }
}

/// The whole year-end of a small GmbH: an Anlage from its purchase, the useful life changed before
/// and refused after the posted Abschreibung (ja-anlage-024), the checks, the closing entries with
/// the taxes last, the Jahresabschluss stored with a hash this test reproduces, Offenlegung only
/// after the Feststellung, the provisional Saldenvortrag (ja-wechsel-007, -008), the lock refused
/// to an API-Schlüssel under a policy that allows everything and done by a person, a Buchung in the
/// locked year refused with the next step (ja-wechsel-009, -011), and the Berichtigung with its
/// reason, a second Jahresabschluss beside the first and a replaced Saldenvortrag (ja-wechsel-012,
/// -013, -014).
#[tokio::test]
async fn year_end_from_the_asset_to_the_berichtigung() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    // The year: capital, revenue, rent, a server.
    assert_eq!(i.buchen(&t, &m, "2026-01-02", "1800", "2900", "25000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-03-31", "1800", "4400", "100000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-06-30", "6310", "1800", "12000.00").await.0, 200);
    let (s, kauf) = i.buchen(&t, &m, "2026-07-01", "0690", "1800", "3000.00").await;
    assert_eq!(s, 200);
    assert!(kauf["warnungen"].to_string().contains("anlage_ohne_eintrag"), "{kauf}");
    let v = i.q(&t, &m, "anlage.liste", json!({ "jahr": 2026 })).await;
    assert_eq!(v["offene_kaeufe"].as_array().unwrap().len(), 1, "{v}");
    // A deviation from no proposal needs years, origin and a reason.
    let neu = json!({ "buchung_id": kauf["buchung_id"], "bezeichnung": "Server", "lieferung": "2026-07-01" });
    let (s, r) = i.cmd(&t, &m, "anlage.anlegen", neu.clone()).await;
    assert_eq!(s, 422, "{r}");
    let mut neu2 = neu.clone();
    neu2["jahre"] = json!(3);
    neu2["herkunft"] = json!("eigene_schaetzung");
    neu2["begruendung"] = json!("Einsatzdauer im Betrieb");
    let a = i.ok(&t, &m, "anlage.anlegen", neu2.clone()).await;
    assert_eq!(
        i.cmd(&t, &m, "anlage.anlegen", neu2).await.0,
        409,
        "one entry per purchase"
    );
    let id = a["anlage_id"].clone();
    let aendern = json!({ "anlage_id": id, "jahre": 4, "herkunft": "eigene_schaetzung", "begruendung": "länger" });
    let r = i.ok(&t, &m, "anlage.nutzungsdauer_aendern", aendern.clone()).await;
    assert_eq!(r["plan"][0]["afa"], "375.00", "4 years from July: 750 x 6/12 {r}");
    i.ok(
        &t,
        &m,
        "anlage.nutzungsdauer_aendern",
        json!({ "anlage_id": id, "jahre": 3, "herkunft": "eigene_schaetzung", "begruendung": "zurück" }),
    )
    .await;

    // Before the close: a Buchung in 2027 is accepted, the Saldenvortrag is provisional.
    assert_eq!(i.buchen(&t, &m, "2027-01-15", "6310", "1800", "1000.00").await.0, 200);
    let sv = i.q(&t, &m, "jahr.saldenvortrag", json!({ "jahr": 2026 })).await;
    assert_eq!(sv["vorlaeufig"], true);
    let bank = |sv: &Value, k: &str| {
        sv["zeilen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["konto"] == k)
            .map(|z| z["saldo"].clone())
    };
    assert_eq!(bank(&sv, "0690"), Some(json!("3000.00")));
    // A Saldenvortrag of the bank alone is refused: opening values are derived, not typed.
    assert_eq!(i.buchen(&t, &m, "2027-01-01", "1800", "9000", "100.00").await.0, 422);

    // While the size class is open the Feststellung shows the earlier day (31.08.), as the Verwaltung does.
    let offen = i.q(&t, &m, "abschluss.arbeitsmappe", json!({ "jahr": 2026 })).await;
    assert_eq!(offen["groessenklasse"]["klasse"], Value::Null);
    assert_eq!(offen["termine"]["feststellung"], "2027-08-31", "{offen}");

    // The questions of the closing.
    for (s, w) in [
        ("arbeitnehmer", json!({ "anzahl": "1" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
        ("rueckstellung_abschlusskosten", json!({ "betrag": "1500.00" })),
    ] {
        i.ok(
            &t,
            &m,
            "abschluss.angabe",
            json!({ "jahr": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "abschluss.angabe",
            json!({ "jahr": 2026, "schluessel": "hebesatz", "wert": { "prozent": "150" } }),
        )
        .await;
    assert_eq!(s, 422, "below the minimum Hebesatz of 2026: {r}");
    i.ok(
        &t,
        &m,
        "abschluss.angabe",
        json!({ "jahr": 2026, "schluessel": "hebesatz", "wert": { "prozent": "400" } }),
    )
    .await;
    let w = i.q(&t, &m, "abschluss.arbeitsmappe", json!({ "jahr": 2026 })).await;
    assert_eq!(w["groessenklasse"]["klasse"], "kleinst", "{}", w["groessenklasse"]);
    assert_eq!(
        w["termine"]["feststellung"], "2027-11-30",
        "a small company has eleven months"
    );
    assert_eq!(w["naechster_schritt"], "buchungen", "{}", w["schritte"]);
    assert_eq!(vorschlag(&w, "abschreibung")["zeilen"][0]["betrag"], "500.00");
    assert_eq!(vorschlag(&w, "gewerbesteuer")["vorlaeufig"], true);
    let jahr_2026 = json!({ "von": "2026-01-01", "bis": "2026-12-31", "ohne_vergleich": true });
    let vorher = i.q(&t, &m, "bericht.guv", jahr_2026.clone()).await["ergebnis"].clone();
    // The taxes come last.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "abschlussbuchung.uebernehmen",
            json!({ "jahr": 2026, "schluessel": "gewerbesteuer" }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    i.ok(&t, &m, "abschlussbuchung.uebernehmen", json!({ "jahr": 2026 }))
        .await;
    i.ok(
        &t,
        &m,
        "abschlussbuchung.uebernehmen",
        json!({ "jahr": 2026, "schluessel": "rueckstellung_abschlusskosten" }),
    )
    .await;
    let (s, r) = i.cmd(&t, &m, "anlage.nutzungsdauer_aendern", aendern).await;
    assert_eq!(s, 409, "after the posted Abschreibung: {r}");
    // E = 100000 - 12000 - 500 - 1500 = 86000; GewSt 86000 x 3.5 % x 400 % = 12040.
    let w = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2026 })).await;
    assert_eq!(vorschlag(&w, "gewerbesteuer")["zeilen"][0]["betrag"], "12040.00", "{w}");
    for s in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.uebernehmen",
            json!({ "jahr": 2026, "schluessel": s }),
        )
        .await;
    }

    // The reports without the closing entries show the books as they stood before them.
    let mut ohne = jahr_2026.clone();
    ohne["ohne_abschlussbuchungen"] = json!(true);
    assert_eq!(i.q(&t, &m, "bericht.guv", ohne).await["ergebnis"], vorher);
    assert_ne!(i.q(&t, &m, "bericht.guv", jahr_2026).await["ergebnis"], vorher);

    // Offenlegung only after the Feststellung; the stored state with a reproducible hash.
    let auf = i
        .ok(&t, &m, "jahresabschluss.aufstellen", json!({ "jahr": 2026 }))
        .await;
    let ja = i.q(&t, &m, "jahresabschluss.lesen", json!({ "jahr": 2026 })).await;
    use sha2::Digest;
    let eigen = hex::encode(sha2::Sha256::digest(
        serde_jcs::to_string(&ja["werte"]).unwrap().as_bytes(),
    ));
    assert_eq!(
        auf["hash"],
        json!(eigen),
        "the documented format: SHA-256 over JCS of the values"
    );
    let pdf = i
        .q(
            &t,
            &m,
            "jahresabschluss.lesen",
            json!({ "jahr": 2026, "format": "pdf" }),
        )
        .await;
    assert_eq!(pdf["datei"]["medientyp"], "application/pdf");
    let off = json!({ "jahr": 2026, "weg": "hinterlegung", "am": "2027-02-15" });
    assert_eq!(
        i.cmd(&t, &m, "jahresabschluss.offenlegung_vermerken", off.clone())
            .await
            .0,
        409
    );
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "jahresabschluss.feststellung_vermerken",
            json!({ "jahr": 2026, "hash": "falsch", "beschluss_am": "2027-02-15" }),
        )
        .await;
    assert_eq!(s, 409, "a resolution names the stored Jahresabschluss");
    let f = i
        .ok(
            &t,
            &m,
            "jahresabschluss.feststellung_vermerken",
            json!({ "jahr": 2026, "hash": auf["hash"], "beschluss_am": "2027-02-15" }),
        )
        .await;
    assert_eq!(f["vortrag"], ja["werte"]["jahresergebnis"], "carried forward in full");
    i.ok(&t, &m, "jahresabschluss.offenlegung_vermerken", off).await;

    // The lock: an API-Schlüssel under a policy that allows everything is refused.
    let regeln: Vec<Value> = ["api_schluessel", "regel", "agent"]
        .iter()
        .flat_map(|k| {
            ["ledger_write", "filing", "money", "external_communication"]
                .map(|f| json!({ "actor_kind": k, "freigabeklasse": f, "entscheidung": "allow" }))
        })
        .collect();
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
    let (s, r) = i.cmd(&key, &m, "jahr.festschreiben", json!({ "jahr": 2026 })).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let g = i.ok(&t, &m, "jahr.festschreiben", json!({ "jahr": 2026 })).await;
    assert!(g["saldenvortrag_buchung"].is_string(), "{g}");
    let sv = i.q(&t, &m, "jahr.saldenvortrag", json!({ "jahr": 2026 })).await;
    assert_eq!(
        (sv["vorlaeufig"].clone(), sv["summe_soll"].clone()),
        (json!(false), sv["summe_haben"].clone())
    );
    let (s, r) = i.buchen(&t, &m, "2026-12-20", "6310", "1800", "119.00").await;
    assert_eq!(s, 409, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Berichtigung"), "{r}");

    // The Berichtigung: a reason, a Buchung, a new Jahresabschluss, a replaced Saldenvortrag.
    assert_eq!(
        i.cmd(
            &t,
            &m,
            "jahr.berichtigung_beginnen",
            json!({ "jahr": 2026, "grund": "" })
        )
        .await
        .0,
        422
    );
    let (s, r) = i
        .cmd(
            &key,
            &m,
            "jahr.berichtigung_beginnen",
            json!({ "jahr": 2026, "grund": "Rechnung" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")));
    let b = i
        .ok(
            &t,
            &m,
            "jahr.berichtigung_beginnen",
            json!({ "jahr": 2026, "grund": "nicht gebuchte Rechnung vom Juni" }),
        )
        .await;
    assert!(b["warnungen"].to_string().contains("feststellung_aendern"), "{b}");
    assert_eq!(i.buchen(&t, &m, "2026-06-15", "6815", "1800", "1000.00").await.0, 200);
    // The close refuses while the stored Jahresabschluss is stale against the Journal.
    let (s, r) = i
        .cmd(&t, &m, "jahr.berichtigung_abschliessen", json!({ "jahr": 2026 }))
        .await;
    assert_eq!(s, 409, "{r}");
    assert!(
        r["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Jahresabschluss neu aufstellen"),
        "{r}"
    );
    let w = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2026 })).await;
    assert_eq!(vorschlag(&w, "gewerbesteuer")["zustand"], "ueberholt", "{w}");
    for s in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.anpassen",
            json!({ "jahr": 2026, "schluessel": s }),
        )
        .await;
    }
    let auf2 = i
        .ok(&t, &m, "jahresabschluss.aufstellen", json!({ "jahr": 2026 }))
        .await;
    assert_eq!(auf2["version"], 2);
    let g2 = i
        .ok(&t, &m, "jahr.berichtigung_abschliessen", json!({ "jahr": 2026 }))
        .await;
    assert_ne!(g2["saldenvortrag_buchung"], g["saldenvortrag_buchung"]);
    assert_eq!(i.buchen(&t, &m, "2026-12-20", "6310", "1800", "1.00").await.0, 409);
}

fn pruefung<'a>(w: &'a Value, s: &str) -> Vec<&'a Value> {
    w["pruefungen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["schluessel"] == s)
        .collect()
}

/// The checks before the close (ja-abschluss-028 to -040, ja-wechsel-019): a purchase on an
/// Anlagekonto without its entry and a rest on the Konto of the withheld Kapitalertragsteuer are
/// listed with their next step and block neither the closing entries nor the Jahresabschluss; the
/// close is refused while they are open, refused with a confirmation but no reason, and done with
/// the reason, which the lock keeps with the open checks. A Voranmeldung whose Kennzahl 83 the
/// books do not carry is listed by the Umsatzsteuer check. A provision with its final payment and a rest is listed. The Einstellung in Gewinnrücklagen
/// of the resolution is booked on its day. Two answers at the same instant keep
/// their order (nr).
#[tokio::test]
async fn open_checks_are_listed_and_the_close_needs_a_reason() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    assert_eq!(i.buchen(&t, &m, "2026-01-02", "1800", "2900", "25000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-03-31", "1800", "4400", "100000.00").await.0, 200);
    let (s, kauf) = i.buchen(&t, &m, "2026-11-10", "0690", "1800", "2000.00").await;
    assert_eq!(s, 200, "{kauf}");
    // The Konto of the withheld Kapitalertragsteuer, by its number (rule data may not carry it yet).
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "konto.anlegen",
            json!({ "nummer": "3760", "art": "passiv", "bezeichnung": "Einbehaltene Kapitalertragsteuer" }),
        )
        .await;
    if s == 200 {
        assert_eq!(i.buchen(&t, &m, "2026-12-15", "1800", "3760", "0.40").await.0, 200);
    } else {
        assert_eq!(s, 409, "3760 is a Konto of the Kontenrahmen already: {r}");
        assert_eq!(i.buchen(&t, &m, "2026-12-15", "1800", "3760", "0.40").await.0, 200);
    }
    for (s, w) in [
        ("arbeitnehmer", json!({ "anzahl": "0" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
        ("hebesatz", json!({ "prozent": "400" })),
        ("rueckstellung_abschlusskosten", json!({ "betrag": "1000.00" })),
        ("rueckstellung_abschlusskosten", json!({ "betrag": "1500.00" })),
    ] {
        i.ok(
            &t,
            &m,
            "abschluss.angabe",
            json!({ "jahr": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    // A provision of the previous year with its final payment of 800 leaves 200 (direct Buchungen).
    assert_eq!(i.buchen(&t, &m, "2026-01-05", "1800", "3040", "1000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-08-20", "3040", "1800", "800.00").await.0, 200);
    // A Voranmeldung filed elsewhere whose Kennzahl 83 the books do not carry.
    i.ok(
        &t,
        &m,
        "meldung.extern_erfassen",
        json!({ "meldung": "ustva-2026-03", "uebermittelt_am": "2026-04-09", "transferticket": "et-ext", "werte": { "83": "100.00" } }),
    )
    .await;
    let w = i.q(&t, &m, "abschluss.arbeitsmappe", json!({ "jahr": 2026 })).await;
    let rs = pruefung(&w, "rueckstellungen");
    assert!(
        rs[0]["text"]
            .as_str()
            .unwrap()
            .contains("Abschlusszahlung 800,00 Euro gebucht, Saldo noch 200,00 Euro"),
        "{rs:?}"
    );
    let u = pruefung(&w, "umsatzsteuer");
    assert_eq!(u[0]["stand"], "offen", "{u:?}");
    assert!(u[0]["posten"].to_string().contains("100,00"), "{u:?}");
    assert_eq!(
        vorschlag(&w, "rueckstellung_abschlusskosten")["zeilen"][0]["betrag"],
        "1500.00",
        "the later of two answers at the same instant counts"
    );
    let a = pruefung(&w, "anlagen");
    assert_eq!(a[0]["stand"], "offen", "{a:?}");
    let posten = a[0]["posten"].to_string();
    assert!(posten.contains("2.000,00") && posten.contains("10.11.2026"), "{posten}");
    assert!(a[0]["naechster_schritt"].is_string());
    let v = pruefung(&w, "verrechnungskonten");
    let rest = v
        .iter()
        .find(|x| x["text"].as_str().unwrap().contains("3760"))
        .expect("3760 listed");
    assert!(
        rest["text"]
            .as_str()
            .unwrap()
            .contains("stammt aus der gesetzlichen Rundung"),
        "{rest}"
    );
    assert!(rest["naechster_schritt"].as_str().unwrap().contains("Grund"), "{rest}");
    // Open checks block neither the entries nor the Jahresabschluss.
    i.ok(&t, &m, "abschlussbuchung.uebernehmen", json!({ "jahr": 2026 }))
        .await;
    for s in [
        "rueckstellung_abschlusskosten",
        "gewerbesteuer",
        "koerperschaftsteuer",
        "solidaritaetszuschlag",
    ] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.uebernehmen",
            json!({ "jahr": 2026, "schluessel": s }),
        )
        .await;
    }
    let auf = i
        .ok(&t, &m, "jahresabschluss.aufstellen", json!({ "jahr": 2026 }))
        .await;
    // The Einstellung in Gewinnrücklagen asks for the reserve's Konto and is booked on the day of
    // the resolution: Gewinnvortrag vor Verwendung an Gewinnrücklage.
    let mut f = json!({ "jahr": 2026, "hash": auf["hash"], "beschluss_am": "2027-02-15", "ausschuettung": "10000.00", "einstellung_gewinnruecklagen": "20000.00" });
    assert_eq!(
        i.cmd(&t, &m, "jahresabschluss.feststellung_vermerken", f.clone())
            .await
            .0,
        422
    );
    f["ruecklagenkonto"] = json!("2960");
    let fe = i.ok(&t, &m, "jahresabschluss.feststellung_vermerken", f).await;
    let bu = i
        .q(
            &t,
            &m,
            "buchung.lesen",
            json!({ "buchung_id": fe["ruecklage_buchung"] }),
        )
        .await;
    assert_eq!(bu["datum"], "2027-02-15", "{bu}");
    let z: Vec<String> = bu["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| {
            format!(
                "{} {} {}",
                z["konto"].as_str().unwrap(),
                z["seite"].as_str().unwrap(),
                z["betrag"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(z, ["2970 soll 20000.00", "2960 haben 20000.00"], "{bu}");
    // The close: refused naming the checks, refused without a reason, done with one.
    let (s, r) = i.cmd(&t, &m, "jahr.festschreiben", json!({ "jahr": 2026 })).await;
    assert_eq!(s, 409, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Anlagenverzeichnis"), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "jahr.festschreiben",
            json!({ "jahr": 2026, "bestaetigt": true, "grund": " " }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let grund = "Monitor wird im Februar als Anlage nachgetragen";
    let g = i
        .ok(
            &t,
            &m,
            "jahr.festschreiben",
            json!({ "jahr": 2026, "bestaetigt": true, "grund": grund }),
        )
        .await;
    assert_eq!(g["grund"], grund);
    assert!(g["offene_pruefungen"].as_array().unwrap().len() >= 2, "{g}");
    let w = i.q(&t, &m, "abschluss.arbeitsmappe", json!({ "jahr": 2026 })).await;
    assert_eq!(
        w["bestaetigung"]["grund"], grund,
        "kept with the lock: {}",
        w["bestaetigung"]
    );
    assert!(w["bestaetigung"]["pruefungen"].to_string().contains("3760"));
}

/// A year before the rule data of the year-end (2025) was closed outside Decuma: its balances come
/// in as one opening Buchung of 2026 against the Vortragskonto; the Jahresabschluss 2025 is refused neutrally with the next step, 2026 opens.
#[tokio::test]
async fn a_year_closed_outside_decuma_is_refused_with_the_opening_values() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.buchen",
            json!({ "datum": "2026-01-01", "text": "Eröffnungswerte aus der Schlussbilanz 2025", "zeilen": [
                { "konto": "1800", "seite": "soll", "betrag": "25000.00" },
                { "konto": "9000", "seite": "haben", "betrag": "25000.00" },
                { "konto": "9000", "seite": "soll", "betrag": "25000.00" },
                { "konto": "2900", "seite": "haben", "betrag": "25000.00" }],
                "eigenbeleg": { "begruendung": "Schlussbilanz 2025", "empfaenger": "Muster GmbH", "zweck": "Eröffnungswerte" } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    for (name, p) in [
        ("abschluss.arbeitsmappe", json!({ "jahr": 2025 })),
        ("jahr.festschreiben", json!({ "jahr": 2025 })),
    ] {
        let (s, r) = if name == "jahr.festschreiben" {
            i.cmd(&t, &m, name, p).await
        } else {
            i.post(&format!("/v1/queries/{name}"), Some(&t), Some(&m), p).await
        };
        assert_eq!(s, 409, "{name}: {r}");
        let text = r.to_string();
        assert!(text.contains("Eröffnungswerte für 2026 eintragen"), "{name}: {r}");
        for wort in ["Steuerberater", "nicht verifiziert", "Regeln", "Aktualisiere"] {
            assert!(!text.contains(wort), "{name}: {wort} in {r}");
        }
    }
    let w = i.q(&t, &m, "abschluss.arbeitsmappe", json!({ "jahr": 2026 })).await;
    assert_eq!(w["jahr"], 2026);
}

/// No Buchung before the day of the opening values (requirements answer 1 of train 14): opening
/// values taken over on 1 July refuse a Buchung of 30 June with the next step; a Saldenvortrag of a
/// closed year does not count as opening values.
#[tokio::test]
async fn no_buchung_before_the_opening_values() {
    let i = start("2026-08-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.buchen",
            json!({ "datum": "2026-07-01", "text": "Eröffnungswerte zum Umstieg", "zeilen": [
                { "konto": "1800", "seite": "soll", "betrag": "25000.00" },
                { "konto": "9000", "seite": "haben", "betrag": "25000.00" },
                { "konto": "9000", "seite": "soll", "betrag": "25000.00" },
                { "konto": "2900", "seite": "haben", "betrag": "25000.00" }],
                "eigenbeleg": { "begruendung": "Saldenliste", "empfaenger": "Muster GmbH", "zweck": "Eröffnungswerte" } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let (s, r) = i.buchen(&t, &m, "2026-06-30", "6815", "1800", "10.00").await;
    assert_eq!(
        (
            s,
            r["next_step"]
                .as_str()
                .is_some_and(|n| n.starts_with("Buche zum 01.07.2026"))
        ),
        (422, true),
        "{r}"
    );
    assert_eq!(i.buchen(&t, &m, "2026-07-01", "6815", "1800", "10.00").await.0, 200);
}

// ---------- The year change: reports across a Saldenvortrag (Bilanzidentität, § 252 Abs. 1 Nr. 1 HGB) ----------
//
// A locked 2026 and two movements in 2027 (revenue 10.000,00 on 2027-01-15, rent 2.000,00 on 2027-02-10). On every
// 2027 date a balance is the opening value of 2026 plus the movements of 2027, nothing twice; a report of movements
// stays a report of the period.

/// The 2026 of `year_end_from_the_asset_to_the_berichtigung` closed and locked: bank 110.000,00 and Stammkapital
/// 25.000,00 at the Stichtag, an Anlage on 0690 with its Abschreibung; then the two movements of 2027.
async fn gesperrt_2026(i: &I) -> (String, String) {
    let (t, m) = i.gmbh().await;
    assert_eq!(i.buchen(&t, &m, "2026-01-02", "1800", "2900", "25000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-03-31", "1800", "4400", "100000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-06-30", "6310", "1800", "12000.00").await.0, 200);
    let (_, kauf) = i.buchen(&t, &m, "2026-07-01", "0690", "1800", "3000.00").await;
    i.ok(
        &t,
        &m,
        "anlage.anlegen",
        json!({ "buchung_id": kauf["buchung_id"], "bezeichnung": "Server", "lieferung": "2026-07-01", "jahre": 3,
                "herkunft": "eigene_schaetzung", "begruendung": "Einsatzdauer im Betrieb" }),
    )
    .await;
    for (s, w) in [
        ("arbeitnehmer", json!({ "anzahl": "1" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
        ("rueckstellung_abschlusskosten", json!({ "betrag": "1500.00" })),
        ("hebesatz", json!({ "prozent": "400" })),
    ] {
        i.ok(
            &t,
            &m,
            "abschluss.angabe",
            json!({ "jahr": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    i.ok(&t, &m, "abschlussbuchung.uebernehmen", json!({ "jahr": 2026 }))
        .await;
    for s in [
        "rueckstellung_abschlusskosten",
        "gewerbesteuer",
        "koerperschaftsteuer",
        "solidaritaetszuschlag",
    ] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.uebernehmen",
            json!({ "jahr": 2026, "schluessel": s }),
        )
        .await;
    }
    i.ok(&t, &m, "jahresabschluss.aufstellen", json!({ "jahr": 2026 }))
        .await;
    i.ok(&t, &m, "jahr.festschreiben", json!({ "jahr": 2026 })).await;
    assert_eq!(i.buchen(&t, &m, "2027-01-15", "1800", "4400", "10000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2027-02-10", "6310", "1800", "2000.00").await.0, 200);
    (t, m)
}

fn zeile_von<'a>(r: &'a Value, konto: &str) -> &'a Value {
    r["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["konto"] == konto)
        .unwrap_or(&Value::Null)
}

/// SuSa, BWA, Liquidität and the Kontoblatt/Kontenplan over the year change: opening 110.000,00 on the bank Konto,
/// 118.000,00 after the movements; the BWA of January and February 2027 holds only their movements.
#[tokio::test]
async fn wechsel_berichte_ohne_doppelzaehlung() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = gesperrt_2026(&i).await;
    let q = |name: &'static str, p: Value| {
        let (i, t, m) = (&i, t.clone(), m.clone());
        async move { i.q(&t, &m, name, p).await }
    };
    // SuSa: the opening value of the Saldenvortrag once; the result of 2026 rides on 2970, not twice.
    let s = q(
        "bericht.susa",
        json!({ "von": "2027-01-01", "bis": "2027-02-28", "ohne_vergleich": true }),
    )
    .await;
    let b = zeile_von(&s, "1800");
    assert_eq!(
        (
            b["anfangswert"].as_str(),
            b["soll"].as_str(),
            b["haben"].as_str(),
            b["saldo"].as_str()
        ),
        (Some("110000.00"), Some("10000.00"), Some("2000.00"), Some("118000.00")),
        "susa {s}"
    );
    assert_eq!(zeile_von(&s, "2900")["anfangswert"], "-25000.00", "{s}");
    assert_eq!(
        (s["summe"]["anfangswert"].as_str(), s["vortrag"].as_str()),
        (Some("0"), Some("0")),
        "{s}"
    );
    let s = q(
        "bericht.susa",
        json!({ "von": "2027-02-01", "bis": "2027-02-28", "ohne_vergleich": true }),
    )
    .await;
    let b = zeile_von(&s, "1800");
    assert_eq!(
        (b["anfangswert"].as_str(), b["saldo"].as_str()),
        (Some("120000.00"), Some("118000.00")),
        "{s}"
    );
    // BWA: movements of the period only, never the opening values or the year before.
    for (von, bis, erg) in [
        ("2027-01-01", "2027-02-28", "8000.00"),
        ("2027-02-01", "2027-02-28", "-2000.00"),
    ] {
        let w = q("bericht.bwa", json!({ "von": von, "bis": bis, "ohne_vergleich": true })).await;
        assert_eq!(
            (w["ergebnis"].as_str(), w["ergebnis_guv"].as_str()),
            (Some(erg), Some(erg)),
            "bwa {von} {w}"
        );
    }
    // Liquidität today (2027-02-15): the balance of the bank Konto.
    let l = q("bericht.liquiditaet", json!({})).await;
    assert_eq!(l["bestand"]["betrag"], "118000.00", "{l}");
    // Kontoblatt: from the opening Buchung on; a sheet of February starts with the balance of January.
    let b = q(
        "konto.blatt",
        json!({ "konto": "1800", "von": "2027-01-01", "bis": "2027-02-28" }),
    )
    .await;
    assert_eq!(
        (b["anfangssaldo"].as_str(), b["endsaldo"].as_str()),
        (Some("0"), Some("118000.00")),
        "{b}"
    );
    assert_eq!(b["zeilen"][0]["saldo"], "110000.00", "the Saldenvortrag line: {b}");
    let b = q(
        "konto.blatt",
        json!({ "konto": "1800", "von": "2027-02-01", "bis": "2027-02-28" }),
    )
    .await;
    assert_eq!(
        (b["anfangssaldo"].as_str(), b["endsaldo"].as_str()),
        (Some("120000.00"), Some("118000.00")),
        "{b}"
    );
    let b = q("konto.blatt", json!({ "konto": "1800", "bis": "2026-12-31" })).await;
    assert_eq!(b["endsaldo"], "110000.00", "the closed year as before: {b}");
    // Kontenplan: the balance of the Konto up to a day.
    let k = q("kontenplan.lesen", json!({ "bis": "2027-02-28" })).await;
    let saldo = |k: &Value, nr: &str| {
        k["klassen"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| c["konten"].as_array().unwrap())
            .find(|x| x["nummer"] == nr)
            .map(|x| x["saldo"].clone())
    };
    assert_eq!(saldo(&k, "1800"), Some(json!("118000.00")), "{k}");
    assert_eq!(saldo(&k, "2900"), Some(json!("-25000.00")), "{k}");
}

/// The year-end of 2027 reads the Konten through the opening values: the Anlagenverzeichnis equals the Journal
/// (Buchwert 1.500,00 after the Abschreibung 2027), and the closing entries of 2027 start from the opening values.
#[tokio::test]
async fn wechsel_jahresabschluss_pruefungen() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = gesperrt_2026(&i).await;
    let w = i.q(&t, &m, "abschluss.arbeitsmappe", json!({ "jahr": 2027 })).await;
    let a = pruefung(&w, "anlagen");
    assert!(
        a.iter().all(|x| x["posten"].as_array().unwrap().is_empty()),
        "Anlagenverzeichnis equals Journal: {a:?}"
    );
    // The Saldenvortrag of 2027 (provisional) carries the bank balance once.
    let sv = i.q(&t, &m, "jahr.saldenvortrag", json!({ "jahr": 2027 })).await;
    assert_eq!(
        sv["zeilen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["konto"] == "1800")
            .map(|z| z["saldo"].clone()),
        Some(json!("118000.00")),
        "{sv}"
    );
    // The closing entry of the Abschreibung 2027 on the Anlage: a third of 3.000,00.
    let v = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2027 })).await;
    assert_eq!(vorschlag(&v, "abschreibung")["zeilen"][0]["betrag"], "1000.00", "{v}");
}

/// The Verwaltung over the year change: the bank balance beside the taxes (Rahmen of the distribution) and the final
/// payment of a Bescheid against the Rückstellung that the Saldenvortrag carried: the Rückstellung counts once.
#[tokio::test]
async fn wechsel_verwaltung() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = gesperrt_2026(&i).await;
    i.ok(
        &t,
        &m,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2027-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat",
                "kleinunternehmer": false, "finanzamt_land": "NW" }),
    )
    .await;
    let bk = i
        .ok(
            &t,
            &m,
            "bankkonto.anlegen",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 7), "anfangssaldo": "0.00", "eroeffnet_am": "2026-01-01" }),
        )
        .await;
    let r = i
        .q(&t, &m, "ausschuettung.rahmen", json!({ "geschaeftsjahr": 2026 }))
        .await;
    assert_eq!(r["bankguthaben"], "118000.00", "{r}");
    // The Körperschaftsteuer Rückstellung of 2026 as the year-end posted it; the Bescheid asks 100,00 more.
    let v = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2026 })).await;
    let rueck: decuma_core::Betrag = vorschlag(&v, "koerperschaftsteuer")["zeilen"][0]["betrag"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let zahlung = rueck + decuma_core::Betrag::from(100);
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.erfassen",
            json!({ "steuerart": "koerperschaftsteuer", "jahr": 2026, "art": "jahresbescheid", "datum": "2027-02-12",
                    "bekanntgabeweg": "post", "angaben": { "zeilen": { "abschlusszahlung_koerperschaftsteuer": zahlung.to_string() } } }),
        )
        .await;
    i.ok(&t, &m, "bescheid.bestaetigen", json!({ "id": b["id"] })).await;
    i.ok(
        &t,
        &m,
        "steuerzahlung.vermerken",
        json!({ "jahr": 2027, "schluessel": format!("bescheid-{}-0", b["id"].as_str().unwrap()), "gezahlt_am": "2027-02-14",
                "bankkonto_id": bk["bankkonto_id"] }),
    )
    .await;
    let blatt = |konto: &'static str| i.q(&t, &m, "konto.blatt", json!({ "konto": konto, "bis": "2027-02-28" }));
    assert_eq!(
        blatt("3040").await["endsaldo"],
        "0.00",
        "the Rückstellung is used up once"
    );
    assert_eq!(
        blatt("7603").await["endsaldo"],
        "100.00",
        "the excess on the tax for previous years"
    );
}

/// Found by the scenario runs: a Zusammenfassende Meldung in the year (an EU customer) made the
/// workbook of the closing refuse, because the Umsatzsteuer check read it as a Voranmeldung; and
/// the Verprobung of an input key (Vorsteuer) or of reverse charge reported a difference of the
/// whole tax, because it read only the Umsatzsteuer line and its sign.
#[tokio::test]
async fn the_workbook_with_a_zusammenfassende_meldung_vorsteuer_and_reverse_charge() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    i.ok(
        &t,
        &m,
        "rechnungsangaben.setzen",
        json!({ "absender": { "strasse": "Musterweg 1", "plz": "12345", "ort": "Musterstadt", "ust_idnr": format!("DE{}", "0".repeat(9)) } }),
    )
    .await;
    let k = i
        .ok(
            &t,
            &m,
            "geschaeftspartner.anlegen",
            json!({ "name": "Kunde FR", "strasse": "Rue 1", "plz": "75000", "ort": "Paris", "land": "FR", "sitz": "eu", "ust_idnr": format!("FR{}", "0".repeat(11)), "rollen": ["kunde"], "kundenart": "unternehmer" }),
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "rechnung.entwurf_anlegen",
            json!({ "kunde_id": k["geschaeftspartner_id"], "leistungsdatum": "2026-11-10",
                "positionen": [{ "bezeichnung": "Beratung", "menge": "1", "einheit": "Stunde", "preis_netto": "1000.00", "kategorie": "erloes_eu_unternehmer" }] }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "rechnung.ausstellen",
        json!({ "rechnung_id": r["rechnung_id"] }),
    )
    .await;
    for (nr, kat, satz) in [("ER-1", "buerobedarf", Some("19")), ("ER-2", "software_eu", None)] {
        let d: Value = i
            .http
            .post(format!("{}/v1/dateien", i.url))
            .bearer_auth(&t)
            .header("decuma-mandant", &m)
            .header("content-type", "application/pdf")
            .body(format!("%PDF-1.4\n% {nr}\n%%EOF\n").into_bytes())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let b = i.ok(&t, &m, "beleg.einliefern", json!({ "seiten": [d["hash"]] })).await;
        let mut zeile = json!({ "kategorie": kat, "netto": "1000.00" });
        if let Some(s) = satz {
            zeile["steuersatz"] = json!(s);
        }
        i.ok(
            &t,
            &m,
            "buchung.erfassen",
            json!({ "beleg_id": b["beleg_id"], "bezahlt": "bank", "belegdaten": { "belegart": "rechnung",
                "aussteller": format!("Lieferant {nr}"), "belegdatum": "2026-11-12", "leistungsdatum": "2026-11-12",
                "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-11-12", "zeilen": [zeile] } }),
        )
        .await;
    }
    let l = i.q(&t, &m, "meldung.liste", json!({})).await;
    assert!(l.to_string().contains("zm-2026-Q4"), "{l}");
    let w = i.q(&t, &m, "abschluss.arbeitsmappe", json!({ "jahr": 2026 })).await;
    let v = pruefung(&w, "verprobung");
    assert_eq!(v.len(), 2, "VST_19 and RC_EU_19: {v:?}");
    assert!(v.iter().all(|p| p["stand"] == "geprueft"), "{v:?}");
}

/// Found by the scenario runs: in a loss year the tax provisions read 0.00 and could neither be
/// posted nor declined, so the Jahresabschluss waited for them. Nothing to book is no entry.
#[tokio::test]
async fn a_loss_year_declines_the_tax_provisions() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    assert_eq!(i.buchen(&t, &m, "2026-01-02", "1800", "2900", "25000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-06-30", "6310", "1800", "12000.00").await.0, 200);
    for (s, w) in [
        ("arbeitnehmer", json!({ "anzahl": "0" })),
        ("vorjahr", json!({ "neugruendung": true })),
        ("holding", json!({ "nur_beteiligungen": false })),
        ("hebesatz", json!({ "prozent": "400" })),
    ] {
        i.ok(
            &t,
            &m,
            "abschluss.angabe",
            json!({ "jahr": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    i.ok(&t, &m, "abschlussbuchung.uebernehmen", json!({ "jahr": 2026 }))
        .await;
    i.ok(
        &t,
        &m,
        "abschluss.angabe",
        json!({ "jahr": 2026, "schluessel": "verzicht_rueckstellung_abschlusskosten", "wert": { "grund": "keine" } }),
    )
    .await;
    let w = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2026 })).await;
    for s in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"] {
        assert!(vorschlag(&w, s).is_null(), "{s}: {w}");
    }
    i.ok(&t, &m, "jahresabschluss.aufstellen", json!({ "jahr": 2026 }))
        .await;
}

/// Found by the scenario runs: the provisions ignored a loss carried forward. Outside the founding
/// year the taxes wait for the Vortrag of the last Feststellungsbescheid (never assumed 0), then
/// deduct it, each tax with its own (§ 10d EStG, § 10a GewStG).
#[tokio::test]
async fn the_tax_provisions_ask_for_the_loss_carried_forward() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    assert_eq!(i.buchen(&t, &m, "2026-03-31", "1800", "4400", "30000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-06-30", "6310", "1800", "10000.00").await.0, 200);
    let angabe = |s: &'static str, w: Value| json!({ "jahr": 2026, "schluessel": s, "wert": w });
    for (s, w) in [
        ("vorjahr", json!({ "neugruendung": false })),
        ("hebesatz", json!({ "prozent": "400" })),
        ("verzicht_rueckstellung_abschlusskosten", json!({ "grund": "keine" })),
    ] {
        i.ok(&t, &m, "abschluss.angabe", angabe(s, w)).await;
    }
    let w = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2026 })).await;
    for (s, k) in [
        ("koerperschaftsteuer", "verlustvortrag_koerperschaftsteuer"),
        ("solidaritaetszuschlag", "verlustvortrag_koerperschaftsteuer"),
        ("gewerbesteuer", "verlustvortrag_gewerbesteuer"),
    ] {
        let x = vorschlag(&w, s);
        assert_eq!(
            (&x["zustand"], &x["frage"]["schluessel"]),
            (&json!("frage"), &json!(k)),
            "{x}"
        );
        assert!(
            x["zeilen"].as_array().unwrap().is_empty() && x["frage"]["vorschlag"].is_null(),
            "{x}"
        );
    }
    let (st, _) = i
        .cmd(
            &t,
            &m,
            "abschluss.angabe",
            angabe("verlustvortrag_gewerbesteuer", json!({ "betrag": "-1.00" })),
        )
        .await;
    assert_eq!(st, 422);
    i.ok(
        &t,
        &m,
        "abschluss.angabe",
        angabe("verlustvortrag_koerperschaftsteuer", json!({ "betrag": "5000.00" })),
    )
    .await;
    i.ok(
        &t,
        &m,
        "abschluss.angabe",
        angabe("verlustvortrag_gewerbesteuer", json!({ "betrag": "8000.00" })),
    )
    .await;
    let w = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2026 })).await;
    // 20,000 - 5,000 = 15,000 x 15 % = 2,250; 5.5 % = 123.75; 20,000 - 8,000 = 12,000 x 3.5 % x 400 % = 1,680.
    for (s, b) in [
        ("koerperschaftsteuer", "2250.00"),
        ("solidaritaetszuschlag", "123.75"),
        ("gewerbesteuer", "1680.00"),
    ] {
        assert_eq!(vorschlag(&w, s)["zeilen"][0]["betrag"], json!(b), "{s}: {w}");
    }
}

/// Found by the scenario runs: a Buchung by hand that cites a Beleg books that Beleg's Vorgang, so
/// it no longer counts as open for the Freigabe of the Voranmeldung; a Storno opens it again.
#[tokio::test]
async fn a_buchung_citing_a_beleg_books_its_vorgang() {
    let i = start("2026-03-20T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let d: Value = i
        .http
        .post(format!("{}/v1/dateien", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Messgeraet\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let b = i.ok(&t, &m, "beleg.einliefern", json!({ "seiten": [d["hash"]] })).await;
    i.ok(
        &t,
        &m,
        "belegdaten.korrigieren",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": { "belegart": "rechnung", "aussteller": "Lieferant", "belegdatum": "2026-03-06",
            "leistungsdatum": "2026-03-06", "rechnungsnummer": "MT-1", "rechnung_erhalten_am": "2026-03-06", "zeilen": [] } }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.buchen",
            json!({ "datum": "2026-03-06", "text": "Messgerät", "belege": [b["beleg_id"]], "zeilen": [
                { "konto": "0690", "seite": "soll", "betrag": "1000.00", "steuerschluessel": "VST_19" },
                { "konto": "1800", "seite": "haben", "betrag": "1190.00" }] }),
        )
        .await;
    let zustand = || i.q(&t, &m, "vorgang.lesen", json!({ "vorgang_id": b["vorgang_id"] }));
    assert_eq!(zustand().await["zustand"], "gebucht");
    i.ok(&t, &m, "buchung.stornieren", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_ne!(zustand().await["zustand"], "gebucht");
}

/// The two master data fields of the year-end are stored (the field list of stammdaten_verlauf
/// knows them, migration 0055); a train 20 UI check found both refused by the database.
#[tokio::test]
async fn the_gwg_setting_and_the_bundesfinanzamtsnummer_are_stored() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    i.ok(
        &t,
        &m,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2026-01-01", "gwg_als_abgang": true, "bundesfinanzamtsnummer": "9198" }),
    )
    .await;
    // Set again for the same day, the value is corrected: the newest entry wins, once in the history.
    i.ok(
        &t,
        &m,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2026-01-01", "bundesfinanzamtsnummer": "9199" }),
    )
    .await;
    let v = i.q(&t, &m, "stammdaten.verlauf", json!({})).await;
    let bufa: Vec<&Value> = v
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["feld"] == "bundesfinanzamtsnummer")
        .map(|e| &e["wert"])
        .collect();
    assert_eq!(bufa, [&json!("9199")], "{v}");
    // The field offers the Finanzämter of ELSTER (rule data, kb steuernummer-elster-format.md) and
    // takes no number outside that list.
    let l = i.q(&t, &m, "tax_office.list", json!({})).await;
    let fa = l["tax_offices"].as_array().unwrap();
    assert!(fa.len() > 600, "{}", fa.len());
    assert!(
        fa.iter().any(|f| f["bufa_number"] == "9198"
            && f["test"] == true
            && f["name"].as_str().is_some_and(|n| !n.is_empty())),
        "{l}"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "stammdaten.ab_setzen",
            json!({ "gueltig_ab": "2026-01-01", "bundesfinanzamtsnummer": "2399" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
}
