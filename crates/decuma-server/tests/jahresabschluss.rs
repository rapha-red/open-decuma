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
    assert_eq!(w["naechster_schritt"], "buchungen", "{}", w["schritte"]);
    assert_eq!(vorschlag(&w, "abschreibung")["zeilen"][0]["betrag"], "500.00");
    assert_eq!(vorschlag(&w, "gewerbesteuer")["vorlaeufig"], true);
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
