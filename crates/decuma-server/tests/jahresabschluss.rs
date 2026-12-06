//! Year-end 1 (#131): one path through the Commands against a local instance with the clock set,
//! from the purchase of an Anlage to the locked year and its Berichtigung. Amounts are round and
//! synthetic. Needs DECUMA_DEV_POSTGRES_URL. The catalog cases ja-anlage-024, ja-wechsel-004,
//! -007 to -014 point here.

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
    let o = common::open(zeit, None).await;
    I {
        url: common::serve(&o.app).await,
        _clock: o.clock,
        _db: o.db,
        app: o.app,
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
        (t, m)
    }
    /// A manual Buchung with an Eigenbeleg; (status, result).
    async fn buchen(&self, t: &str, m: &str, datum: &str, soll: &str, haben: &str, betrag: &str) -> (u16, Value) {
        self.cmd(
            t,
            m,
            "buchung.post",
            json!({ "date": datum, "text": "Muster", "rows": [
                { "konto": soll, "side": "debit", "amount": betrag },
                { "konto": haben, "side": "credit", "amount": betrag }],
                "eigenbeleg": { "rationale": "Test", "empfaenger": "Muster", "zweck": "Muster" } }),
        )
        .await
    }
}

fn vorschlag<'a>(v: &'a Value, s: &str) -> &'a Value {
    v["proposals"]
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
    assert!(kauf["warnings"].to_string().contains("asset_without_entry"), "{kauf}");
    let v = i.q(&t, &m, "asset.list", json!({ "year": 2026 })).await;
    assert_eq!(v["offene_kaeufe"].as_array().unwrap().len(), 1, "{v}");
    // A deviation from no proposal needs years, origin and a reason.
    let neu = json!({ "buchung_id": kauf["buchung_id"], "name": "Server", "lieferung": "2026-07-01" });
    let (s, r) = i.cmd(&t, &m, "asset.create", neu.clone()).await;
    assert_eq!(s, 422, "{r}");
    let mut neu2 = neu.clone();
    neu2["years"] = json!(3);
    neu2["origin"] = json!("eigene_schaetzung");
    neu2["rationale"] = json!("Einsatzdauer im Betrieb");
    let a = i.ok(&t, &m, "asset.create", neu2.clone()).await;
    assert_eq!(
        i.cmd(&t, &m, "asset.create", neu2).await.0,
        409,
        "one entry per purchase"
    );
    let id = a["asset_id"].clone();
    let aendern = json!({ "asset_id": id, "years": 4, "origin": "eigene_schaetzung", "rationale": "länger" });
    let r = i.ok(&t, &m, "asset.update_useful_life", aendern.clone()).await;
    assert_eq!(r["plan"][0]["afa"], "375.00", "4 years from July: 750 x 6/12 {r}");
    i.ok(
        &t,
        &m,
        "asset.update_useful_life",
        json!({ "asset_id": id, "years": 3, "origin": "eigene_schaetzung", "rationale": "zurück" }),
    )
    .await;
    // The register's totals of the year: cost, AfA 1000 x 6/12, book value at its end.
    let v = i.q(&t, &m, "asset.list", json!({ "year": 2026 })).await;
    assert_eq!(
        (
            &v["totals"]["acquisition_cost"],
            &v["totals"]["afa"],
            &v["totals"]["book_value"]
        ),
        (&json!("3000.00"), &json!("500.00"), &json!("2500.00")),
        "{v}"
    );
    assert_eq!(v["afa_by_year"][0], json!({ "year": 2026, "afa": "500.00" }), "{v}");

    // Before the close: a Buchung in 2027 is accepted, the Saldenvortrag is provisional.
    assert_eq!(i.buchen(&t, &m, "2027-01-15", "6310", "1800", "1000.00").await.0, 200);
    let sv = i.q(&t, &m, "year.balance_carryforward", json!({ "year": 2026 })).await;
    assert_eq!(sv["vorlaeufig"], true);
    let bank = |sv: &Value, k: &str| {
        sv["rows"]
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
    let offen = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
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
            "closing.set_input",
            json!({ "year": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "closing.set_input",
            json!({ "year": 2026, "schluessel": "hebesatz", "wert": { "prozent": "150" } }),
        )
        .await;
    assert_eq!(s, 422, "below the minimum Hebesatz of 2026: {r}");
    i.ok(
        &t,
        &m,
        "closing.set_input",
        json!({ "year": 2026, "schluessel": "hebesatz", "wert": { "prozent": "400" } }),
    )
    .await;
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
    assert_eq!(w["groessenklasse"]["klasse"], "kleinst", "{}", w["groessenklasse"]);
    assert_eq!(
        w["termine"]["feststellung"], "2027-11-30",
        "a small company has eleven months"
    );
    assert_eq!(w["next_step"], "buchungen", "{}", w["steps"]);
    assert_eq!(vorschlag(&w, "abschreibung")["rows"][0]["amount"], "500.00");
    assert_eq!(vorschlag(&w, "gewerbesteuer")["vorlaeufig"], true);
    let jahr_2026 = json!({ "von": "2026-01-01", "bis": "2026-12-31", "ohne_vergleich": true });
    let vorher = i.q(&t, &m, "report.profit_and_loss", jahr_2026.clone()).await["result"].clone();
    // The taxes come last.
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "abschlussbuchung.adopt",
            json!({ "year": 2026, "schluessel": "gewerbesteuer" }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    i.ok(&t, &m, "abschlussbuchung.adopt", json!({ "year": 2026 })).await;
    i.ok(
        &t,
        &m,
        "abschlussbuchung.adopt",
        json!({ "year": 2026, "schluessel": "rueckstellung_abschlusskosten" }),
    )
    .await;
    let (s, r) = i.cmd(&t, &m, "asset.update_useful_life", aendern).await;
    assert_eq!(s, 409, "after the posted Abschreibung: {r}");
    // E = 100000 - 12000 - 500 - 1500 = 86000; GewSt 86000 x 3.5 % x 400 % = 12040.
    let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    assert_eq!(vorschlag(&w, "gewerbesteuer")["rows"][0]["amount"], "12040.00", "{w}");
    for s in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.adopt",
            json!({ "year": 2026, "schluessel": s }),
        )
        .await;
    }

    // The reports without the closing entries show the books as they stood before them.
    let mut ohne = jahr_2026.clone();
    ohne["ohne_abschlussbuchungen"] = json!(true);
    assert_eq!(i.q(&t, &m, "report.profit_and_loss", ohne).await["result"], vorher);
    assert_ne!(i.q(&t, &m, "report.profit_and_loss", jahr_2026).await["result"], vorher);

    // Offenlegung only after the Feststellung; the stored state with a reproducible hash.
    let auf = i.ok(&t, &m, "jahresabschluss.prepare", json!({ "year": 2026 })).await;
    let ja = i.q(&t, &m, "jahresabschluss.get", json!({ "year": 2026 })).await;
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
        .q(&t, &m, "jahresabschluss.get", json!({ "year": 2026, "format": "pdf" }))
        .await;
    assert_eq!(pdf["file"]["media_type"], "application/pdf");
    let off = json!({ "year": 2026, "weg": "hinterlegung", "am": "2027-02-15" });
    assert_eq!(
        i.cmd(&t, &m, "jahresabschluss.record_disclosure", off.clone()).await.0,
        409
    );
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "jahresabschluss.record_feststellung",
            json!({ "year": 2026, "hash": "falsch", "beschluss_am": "2027-02-15" }),
        )
        .await;
    assert_eq!(s, 409, "a resolution names the stored Jahresabschluss");
    let f = i
        .ok(
            &t,
            &m,
            "jahresabschluss.record_feststellung",
            json!({ "year": 2026, "hash": auf["hash"], "beschluss_am": "2027-02-15" }),
        )
        .await;
    assert_eq!(f["vortrag"], ja["werte"]["jahresergebnis"], "carried forward in full");
    // The file for the register (vw-offen-010): a Kleinst company whose previous year the books do
    // not know is proposed Veröffentlichung; PDF while the XBRL file is not fully checked.
    let v = i.q(&t, &m, "disclosure.proposal", json!({ "year": 2026 })).await;
    assert_eq!(
        (
            v["format"].as_str(),
            v["vorschlag"].as_str(),
            v["feststellung_am"].as_str()
        ),
        (Some("pdf"), Some("veroeffentlichung"), Some("2027-02-15")),
        "{v}"
    );
    i.ok(&t, &m, "jahresabschluss.record_disclosure", off).await;

    // The lock: an API-Schlüssel under a policy that allows everything is refused.
    let regeln: Vec<Value> = ["api_schluessel", "regel", "agent"]
        .iter()
        .flat_map(|k| {
            ["ledger_write", "filing", "money", "external_communication"]
                .map(|f| json!({ "actor_kind": k, "approval_class": f, "entscheidung": "allow" }))
        })
        .collect();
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
    let (s, r) = i.cmd(&key, &m, "year.festschreiben", json!({ "year": 2026 })).await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    let g = i.ok(&t, &m, "year.festschreiben", json!({ "year": 2026 })).await;
    assert!(g["saldenvortrag_buchung"].is_string(), "{g}");
    let sv = i.q(&t, &m, "year.balance_carryforward", json!({ "year": 2026 })).await;
    assert_eq!(
        (sv["vorlaeufig"].clone(), sv["summe_soll"].clone()),
        (json!(false), sv["summe_haben"].clone())
    );
    let (s, r) = i.buchen(&t, &m, "2026-12-20", "6310", "1800", "119.00").await;
    assert_eq!(s, 409, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Berichtigung"), "{r}");

    // The Berichtigung: a reason, a Buchung, a new Jahresabschluss, a replaced Saldenvortrag.
    assert_eq!(
        i.cmd(&t, &m, "year.start_amendment", json!({ "year": 2026, "reason": "" }))
            .await
            .0,
        422
    );
    let (s, r) = i
        .cmd(
            &key,
            &m,
            "year.start_amendment",
            json!({ "year": 2026, "reason": "Rechnung" }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")));
    let b = i
        .ok(
            &t,
            &m,
            "year.start_amendment",
            json!({ "year": 2026, "reason": "nicht gebuchte Rechnung vom Juni" }),
        )
        .await;
    assert!(b["warnings"].to_string().contains("feststellung_update"), "{b}");
    assert_eq!(i.buchen(&t, &m, "2026-06-15", "6815", "1800", "1000.00").await.0, 200);
    // The close refuses while the stored Jahresabschluss is stale against the Journal.
    let (s, r) = i.cmd(&t, &m, "year.complete_amendment", json!({ "year": 2026 })).await;
    assert_eq!(s, 409, "{r}");
    assert!(
        r["next_step"]
            .as_str()
            .unwrap()
            .starts_with("Jahresabschluss neu aufstellen"),
        "{r}"
    );
    let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    assert_eq!(vorschlag(&w, "gewerbesteuer")["state"], "ueberholt", "{w}");
    for s in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"] {
        i.ok(
            &t,
            &m,
            "abschlussbuchung.adjust",
            json!({ "year": 2026, "schluessel": s }),
        )
        .await;
    }
    let auf2 = i.ok(&t, &m, "jahresabschluss.prepare", json!({ "year": 2026 })).await;
    assert_eq!(auf2["version"], 2);
    let g2 = i.ok(&t, &m, "year.complete_amendment", json!({ "year": 2026 })).await;
    assert_ne!(g2["saldenvortrag_buchung"], g["saldenvortrag_buchung"]);
    assert_eq!(i.buchen(&t, &m, "2026-12-20", "6310", "1800", "1.00").await.0, 409);
}

fn pruefung<'a>(w: &'a Value, s: &str) -> Vec<&'a Value> {
    w["checks"]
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
async fn slow_open_checks_are_listed_and_the_close_needs_a_reason() {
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
            "konto.create",
            json!({ "number": "3760", "kind": "passiv", "name": "Einbehaltene Kapitalertragsteuer" }),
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
            "closing.set_input",
            json!({ "year": 2026, "schluessel": s, "wert": w }),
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
        "filing.record_external",
        json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-04-09", "transferticket": "et-ext", "werte": { "83": "100.00" } }),
    )
    .await;
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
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
        vorschlag(&w, "rueckstellung_abschlusskosten")["rows"][0]["amount"],
        "1500.00",
        "the later of two answers at the same instant counts"
    );
    let a = pruefung(&w, "anlagen");
    assert_eq!(a[0]["stand"], "offen", "{a:?}");
    let posten = a[0]["posten"].to_string();
    assert!(posten.contains("2.000,00") && posten.contains("10.11.2026"), "{posten}");
    assert!(a[0]["next_step"].is_string());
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
    assert!(rest["next_step"].as_str().unwrap().contains("Grund"), "{rest}");
    // Open checks block neither the entries nor the Jahresabschluss.
    i.ok(&t, &m, "abschlussbuchung.adopt", json!({ "year": 2026 })).await;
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
    let auf = i.ok(&t, &m, "jahresabschluss.prepare", json!({ "year": 2026 })).await;
    // The Einstellung in Gewinnrücklagen asks for the reserve's Konto and is booked on the day of
    // the resolution: Gewinnvortrag vor Verwendung an Gewinnrücklage.
    let mut f = json!({ "year": 2026, "hash": auf["hash"], "beschluss_am": "2027-02-15", "ausschuettung": "10000.00", "einstellung_gewinnruecklagen": "20000.00" });
    assert_eq!(
        i.cmd(&t, &m, "jahresabschluss.record_feststellung", f.clone()).await.0,
        422
    );
    f["ruecklagenkonto"] = json!("2960");
    let fe = i.ok(&t, &m, "jahresabschluss.record_feststellung", f).await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": fe["ruecklage_buchung"] }))
        .await;
    assert_eq!(bu["date"], "2027-02-15", "{bu}");
    let z: Vec<String> = bu["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| {
            format!(
                "{} {} {}",
                z["konto"].as_str().unwrap(),
                z["side"].as_str().unwrap(),
                z["amount"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(z, ["2970 debit 20000.00", "2960 credit 20000.00"], "{bu}");
    // The close: refused naming the checks, refused without a reason, done with one.
    let (s, r) = i.cmd(&t, &m, "year.festschreiben", json!({ "year": 2026 })).await;
    assert_eq!(s, 409, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Anlagenverzeichnis"), "{r}");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "year.festschreiben",
            json!({ "year": 2026, "bestaetigt": true, "reason": " " }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    let grund = "Monitor wird im Februar als Anlage nachgetragen";
    let g = i
        .ok(
            &t,
            &m,
            "year.festschreiben",
            json!({ "year": 2026, "bestaetigt": true, "reason": grund }),
        )
        .await;
    assert_eq!(g["reason"], grund);
    assert!(g["offene_pruefungen"].as_array().unwrap().len() >= 2, "{g}");
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
    assert_eq!(
        w["bestaetigung"]["reason"], grund,
        "kept with the lock: {}",
        w["bestaetigung"]
    );
    assert!(w["bestaetigung"]["checks"].to_string().contains("3760"));
}

/// A year before the rule data of the year-end (2024) was closed outside Decuma: its balances come
/// in as one opening Buchung of 2025 against the Vortragskonto; the Jahresabschluss 2024 is refused neutrally with the next step, 2025 opens.
#[tokio::test]
async fn a_year_closed_outside_decuma_is_refused_with_the_opening_values() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2025-01-01", "text": "Eröffnungswerte aus der Schlussbilanz 2024", "rows": [
                { "konto": "1800", "side": "debit", "amount": "25000.00" },
                { "konto": "9000", "side": "credit", "amount": "25000.00" },
                { "konto": "9000", "side": "debit", "amount": "25000.00" },
                { "konto": "2900", "side": "credit", "amount": "25000.00" }],
                "eigenbeleg": { "rationale": "Schlussbilanz 2024", "empfaenger": "Muster GmbH", "zweck": "Eröffnungswerte" } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    for (name, p) in [
        ("closing.workbook", json!({ "year": 2024 })),
        ("year.festschreiben", json!({ "year": 2024 })),
    ] {
        let (s, r) = if name == "year.festschreiben" {
            i.cmd(&t, &m, name, p).await
        } else {
            i.post(&format!("/v1/queries/{name}"), Some(&t), Some(&m), p).await
        };
        assert_eq!(s, 409, "{name}: {r}");
        let text = r.to_string();
        assert!(text.contains("Eröffnungswerte für 2025 eintragen"), "{name}: {r}");
        for wort in ["Steuerberater", "nicht verifiziert", "Regeln", "Aktualisiere"] {
            assert!(!text.contains(wort), "{name}: {wort} in {r}");
        }
    }
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2025 })).await;
    assert_eq!(w["year"], 2025);
}

/// No Buchung before the day of the opening values (domain review): opening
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
            "buchung.post",
            json!({ "date": "2026-07-01", "text": "Eröffnungswerte zum Umstieg", "rows": [
                { "konto": "1800", "side": "debit", "amount": "25000.00" },
                { "konto": "9000", "side": "credit", "amount": "25000.00" },
                { "konto": "9000", "side": "debit", "amount": "25000.00" },
                { "konto": "2900", "side": "credit", "amount": "25000.00" }],
                "eigenbeleg": { "rationale": "Saldenliste", "empfaenger": "Muster GmbH", "zweck": "Eröffnungswerte" } }),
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

/// Called-up Nachschüsse (ja-bilanz-028; kb jahresabschluss/gliederung-bilanz-und-guv.md, "Kapitalrücklage und
/// eingeforderte Nachschüsse in beiden Kontenrahmen"): the first Buchung on 1299 asks for the
/// Gesellschafterbeschluss and posts nothing without it; an Abandonrecht is refused; with the Beschluss it posts
/// (kept with the Buchung); the next one asks no more. The Bilanz shows the own Posten and the Vermerk.
#[tokio::test]
async fn the_first_nachschuss_asks_for_the_gesellschafterbeschluss() {
    let i = start("2026-08-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let (s, r) = i.buchen(&t, &m, "2026-07-01", "1299", "2929", "3000.00").await;
    assert_eq!(
        (
            s,
            r["detail"]
                .as_str()
                .is_some_and(|x| x.contains("Gesellschafterbeschluss"))
        ),
        (422, true),
        "{r}"
    );
    let mit = |abandonrecht: bool| {
        json!({ "date": "2026-07-01", "text": "Nachschuss eingefordert", "rows": [
            { "konto": "1299", "side": "debit", "amount": "3000.00" },
            { "konto": "2929", "side": "credit", "amount": "3000.00" }],
            "eigenbeleg": { "rationale": "Gesellschafterbeschluss", "empfaenger": "Muster GmbH", "zweck": "Nachschuss" },
            "nachschuss_beschluss": { "resolved_on": "2026-06-30", "abandonrecht": abandonrecht, "payment_expected": true } })
    };
    assert_eq!(i.cmd(&t, &m, "buchung.post", mit(true)).await.0, 422);
    i.ok(&t, &m, "buchung.post", mit(false)).await;
    assert_eq!(i.buchen(&t, &m, "2026-07-02", "1299", "2929", "500.00").await.0, 200);
    let b = i
        .q(
            &t,
            &m,
            "report.balance_sheet",
            json!({ "von": "2026-01-01", "bis": "2026-12-31", "form": "gross" }),
        )
        .await
        .to_string();
    assert!(
        b.contains(r#""position":"aktiva.B.II.eingeforderte_nachschuesse""#)
            && b.contains("davon eingefordertes Nachschusskapital"),
        "{b}"
    );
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
        "asset.create",
        json!({ "buchung_id": kauf["buchung_id"], "name": "Server", "lieferung": "2026-07-01", "years": 3,
                "origin": "eigene_schaetzung", "rationale": "Einsatzdauer im Betrieb" }),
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
            "closing.set_input",
            json!({ "year": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    i.ok(&t, &m, "abschlussbuchung.adopt", json!({ "year": 2026 })).await;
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
    i.ok(&t, &m, "jahresabschluss.prepare", json!({ "year": 2026 })).await;
    i.ok(&t, &m, "year.festschreiben", json!({ "year": 2026 })).await;
    assert_eq!(i.buchen(&t, &m, "2027-01-15", "1800", "4400", "10000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2027-02-10", "6310", "1800", "2000.00").await.0, 200);
    (t, m)
}

fn zeile_von<'a>(r: &'a Value, konto: &str) -> &'a Value {
    r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["konto"] == konto)
        .unwrap_or(&Value::Null)
}

/// SuSa, BWA, Liquidität and the Kontoblatt/Kontenplan over the year change: opening 110.000,00 on the bank Konto,
/// 118.000,00 after the movements; the BWA of January and February 2027 holds only their movements.
#[tokio::test]
async fn slow_wechsel_berichte_ohne_doppelzaehlung() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = gesperrt_2026(&i).await;
    let q = |name: &'static str, p: Value| {
        let (i, t, m) = (&i, t.clone(), m.clone());
        async move { i.q(&t, &m, name, p).await }
    };
    // SuSa: the opening value of the Saldenvortrag once; the result of 2026 rides on 2970, not twice.
    let s = q(
        "report.trial_balance",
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
        (s["total"]["anfangswert"].as_str(), s["vortrag"].as_str()),
        (Some("0"), Some("0")),
        "{s}"
    );
    let s = q(
        "report.trial_balance",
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
        let w = q("report.bwa", json!({ "von": von, "bis": bis, "ohne_vergleich": true })).await;
        assert_eq!(
            (w["result"].as_str(), w["ergebnis_guv"].as_str()),
            (Some(erg), Some(erg)),
            "bwa {von} {w}"
        );
    }
    // Liquidität today (2027-02-15): the balance of the bank Konto.
    let l = q("report.liquidity", json!({})).await;
    assert_eq!(l["bestand"]["amount"], "118000.00", "{l}");
    // Kontoblatt: from the opening Buchung on; a sheet of February starts with the balance of January.
    let b = q(
        "konto.ledger_sheet",
        json!({ "konto": "1800", "von": "2027-01-01", "bis": "2027-02-28" }),
    )
    .await;
    assert_eq!(
        (b["opening_balance"].as_str(), b["closing_balance"].as_str()),
        (Some("0"), Some("118000.00")),
        "{b}"
    );
    assert_eq!(b["rows"][0]["saldo"], "110000.00", "the Saldenvortrag line: {b}");
    let b = q(
        "konto.ledger_sheet",
        json!({ "konto": "1800", "von": "2027-02-01", "bis": "2027-02-28" }),
    )
    .await;
    assert_eq!(
        (b["opening_balance"].as_str(), b["closing_balance"].as_str()),
        (Some("120000.00"), Some("118000.00")),
        "{b}"
    );
    let b = q("konto.ledger_sheet", json!({ "konto": "1800", "bis": "2026-12-31" })).await;
    assert_eq!(b["closing_balance"], "110000.00", "the closed year as before: {b}");
    // Kontenplan: the balance of the Konto up to a day.
    let k = q("chart_of_accounts.get", json!({ "bis": "2027-02-28" })).await;
    let saldo = |k: &Value, nr: &str| {
        k["klassen"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| c["konten"].as_array().unwrap())
            .find(|x| x["number"] == nr)
            .map(|x| x["saldo"].clone())
    };
    assert_eq!(saldo(&k, "1800"), Some(json!("118000.00")), "{k}");
    assert_eq!(saldo(&k, "2900"), Some(json!("-25000.00")), "{k}");
}

/// The year-end of 2027 reads the Konten through the opening values: the Anlagenverzeichnis equals the Journal
/// (Buchwert 1.500,00 after the Abschreibung 2027), and the closing entries of 2027 start from the opening values.
#[tokio::test]
async fn slow_wechsel_jahresabschluss_pruefungen() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = gesperrt_2026(&i).await;
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2027 })).await;
    let a = pruefung(&w, "anlagen");
    assert!(
        a.iter().all(|x| x["posten"].as_array().unwrap().is_empty()),
        "Anlagenverzeichnis equals Journal: {a:?}"
    );
    // The Saldenvortrag of 2027 (provisional) carries the bank balance once.
    let sv = i.q(&t, &m, "year.balance_carryforward", json!({ "year": 2027 })).await;
    assert_eq!(
        sv["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["konto"] == "1800")
            .map(|z| z["saldo"].clone()),
        Some(json!("118000.00")),
        "{sv}"
    );
    // The closing entry of the Abschreibung 2027 on the Anlage: a third of 3.000,00.
    let v = i.q(&t, &m, "closing.proposals", json!({ "year": 2027 })).await;
    assert_eq!(vorschlag(&v, "abschreibung")["rows"][0]["amount"], "1000.00", "{v}");
}

/// The Verwaltung over the year change: the bank balance beside the taxes (Rahmen of the distribution) and the final
/// payment of a Bescheid against the Rückstellung that the Saldenvortrag carried: the Rückstellung counts once.
#[tokio::test]
async fn slow_wechsel_verwaltung() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = gesperrt_2026(&i).await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2027-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat",
                "kleinunternehmer": false, "finanzamt_land": "NW" }),
    )
    .await;
    let bk = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": format!("DE00{:018}", 7), "opening_balance": "0.00", "opened_on": "2026-01-01" }),
        )
        .await;
    let r = i
        .q(&t, &m, "distribution.available", json!({ "geschaeftsjahr": 2026 }))
        .await;
    assert_eq!(r["bankguthaben"], "118000.00", "{r}");
    // The Körperschaftsteuer Rückstellung of 2026 as the year-end posted it; the Bescheid asks 100,00 more.
    let v = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    let rueck: decuma_core::Betrag = vorschlag(&v, "koerperschaftsteuer")["rows"][0]["amount"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let zahlung = rueck + decuma_core::Betrag::from(100);
    let b = i
        .ok(
            &t,
            &m,
            "bescheid.record",
            json!({ "steuerart": "koerperschaftsteuer", "year": 2026, "kind": "jahresbescheid", "date": "2027-02-12",
                    "bekanntgabeweg": "post", "angaben": { "rows": { "abschlusszahlung_koerperschaftsteuer": zahlung.to_string() } } }),
        )
        .await;
    i.ok(&t, &m, "bescheid.confirm", json!({ "id": b["id"] })).await;
    i.ok(
        &t,
        &m,
        "tax_payment.record",
        json!({ "year": 2027, "schluessel": format!("bescheid-{}-0", b["id"].as_str().unwrap()), "paid_on": "2027-02-14",
                "bank_account_id": bk["bank_account_id"] }),
    )
    .await;
    let blatt = |konto: &'static str| {
        i.q(
            &t,
            &m,
            "konto.ledger_sheet",
            json!({ "konto": konto, "bis": "2027-02-28" }),
        )
    };
    assert_eq!(
        blatt("3040").await["closing_balance"],
        "0.00",
        "the Rückstellung is used up once"
    );
    assert_eq!(
        blatt("7603").await["closing_balance"],
        "100.00",
        "the excess on the tax for previous years"
    );
}

/// Found by the scenario runs: a Zusammenfassende Meldung in the year (an EU customer) made the
/// workbook of the closing refuse, because the Umsatzsteuer check read it as a Voranmeldung; and
/// the Verprobung of an input key (Vorsteuer) or of reverse charge reported a difference of the
/// whole tax, because it read only the Umsatzsteuer line and its sign.
#[tokio::test]
async fn slow_the_workbook_with_a_zusammenfassende_meldung_vorsteuer_and_reverse_charge() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    i.ok(
        &t,
        &m,
        "invoice_details.set",
        json!({ "sender": { "street": "Musterweg 1", "postal_code": "12345", "city": "Musterstadt" } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "invoice_details.set_sender_identity",
        json!({ "ust_idnr": format!("DE{}", "0".repeat(9)) }),
    )
    .await;
    let k = i
        .ok(
            &t,
            &m,
            "business_partner.create",
            json!({ "name": "Kunde FR", "street": "Rue 1", "postal_code": "75000", "city": "Paris", "land": "FR", "sitz": "eu", "ust_idnr": format!("FR{}", "0".repeat(11)), "roles": ["kunde"], "customer_kind": "unternehmer" }),
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "invoice.create_draft",
            json!({ "customer_id": k["business_partner_id"], "leistungsdatum": "2026-11-10",
                "line_items": [{ "name": "Beratung", "quantity": "1", "unit": "Stunde", "net_price": "1000.00", "category": "erloes_eu_unternehmer" }] }),
        )
        .await;
    i.ok(&t, &m, "invoice.issue", json!({ "invoice_id": r["invoice_id"] }))
        .await;
    for (nr, kat, satz) in [("ER-1", "buerobedarf", Some("19")), ("ER-2", "software_eu", None)] {
        let d: Value = i
            .http
            .post(format!("{}/v1/files", i.url))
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
        let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
        let mut zeile = json!({ "category": kat, "netto": "1000.00" });
        if let Some(s) = satz {
            zeile["steuersatz"] = json!(s);
        }
        i.ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": { "belegart": "rechnung",
                "issuer": format!("Lieferant {nr}"), "belegdatum": "2026-11-12", "leistungsdatum": "2026-11-12",
                "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-11-12", "rows": [zeile] } }),
        )
        .await;
    }
    let l = i.q(&t, &m, "filing.list", json!({})).await;
    assert!(l.to_string().contains("zm-2026-Q4"), "{l}");
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
    let v = pruefung(&w, "verprobung");
    assert_eq!(v.len(), 2, "VST_19 and RC_EU_19: {v:?}");
    assert!(v.iter().all(|p| p["stand"] == "geprueft"), "{v:?}");
}

/// Found by the scenario runs: in a loss year the tax provisions read 0.00 and could neither be
/// posted nor declined, so the Jahresabschluss waited for them. Nothing to book is no entry.
#[tokio::test]
async fn slow_a_loss_year_declines_the_tax_provisions() {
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
            "closing.set_input",
            json!({ "year": 2026, "schluessel": s, "wert": w }),
        )
        .await;
    }
    i.ok(&t, &m, "abschlussbuchung.adopt", json!({ "year": 2026 })).await;
    i.ok(
        &t,
        &m,
        "closing.set_input",
        json!({ "year": 2026, "schluessel": "verzicht_rueckstellung_abschlusskosten", "wert": { "grund": "keine" } }),
    )
    .await;
    let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    for s in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"] {
        assert!(vorschlag(&w, s).is_null(), "{s}: {w}");
    }
    i.ok(&t, &m, "jahresabschluss.prepare", json!({ "year": 2026 })).await;
}

/// Found by the scenario runs: the provisions ignored a loss carried forward. Outside the founding
/// year the taxes wait for the Vortrag of the last Feststellungsbescheid (never assumed 0), then
/// deduct it, each tax with its own (§ 10d EStG, § 10a GewStG).
#[tokio::test]
async fn slow_the_tax_provisions_ask_for_the_loss_carried_forward() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    assert_eq!(i.buchen(&t, &m, "2026-03-31", "1800", "4400", "30000.00").await.0, 200);
    assert_eq!(i.buchen(&t, &m, "2026-06-30", "6310", "1800", "10000.00").await.0, 200);
    let angabe = |s: &'static str, w: Value| json!({ "year": 2026, "schluessel": s, "wert": w });
    for (s, w) in [
        ("vorjahr", json!({ "neugruendung": false })),
        ("hebesatz", json!({ "prozent": "400" })),
        ("verzicht_rueckstellung_abschlusskosten", json!({ "grund": "keine" })),
    ] {
        i.ok(&t, &m, "closing.set_input", angabe(s, w)).await;
    }
    let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    for (s, k) in [
        ("koerperschaftsteuer", "verlustvortrag_koerperschaftsteuer"),
        ("solidaritaetszuschlag", "verlustvortrag_koerperschaftsteuer"),
        ("gewerbesteuer", "verlustvortrag_gewerbesteuer"),
    ] {
        let x = vorschlag(&w, s);
        assert_eq!(
            (&x["state"], &x["question"]["schluessel"]),
            (&json!("frage"), &json!(k)),
            "{x}"
        );
        assert!(
            x["rows"].as_array().unwrap().is_empty() && x["question"]["proposal"].is_null(),
            "{x}"
        );
    }
    let (st, _) = i
        .cmd(
            &t,
            &m,
            "closing.set_input",
            angabe("verlustvortrag_gewerbesteuer", json!({ "betrag": "-1.00" })),
        )
        .await;
    assert_eq!(st, 422);
    i.ok(
        &t,
        &m,
        "closing.set_input",
        angabe("verlustvortrag_koerperschaftsteuer", json!({ "betrag": "5000.00" })),
    )
    .await;
    i.ok(
        &t,
        &m,
        "closing.set_input",
        angabe("verlustvortrag_gewerbesteuer", json!({ "betrag": "8000.00" })),
    )
    .await;
    let w = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    // 20,000 - 5,000 = 15,000 x 15 % = 2,250; 5.5 % = 123.75; 20,000 - 8,000 = 12,000 x 3.5 % x 400 % = 1,680.
    for (s, b) in [
        ("koerperschaftsteuer", "2250.00"),
        ("solidaritaetszuschlag", "123.75"),
        ("gewerbesteuer", "1680.00"),
    ] {
        assert_eq!(vorschlag(&w, s)["rows"][0]["amount"], json!(b), "{s}: {w}");
    }
}

/// Found by the scenario runs: a Buchung by hand that cites a Beleg books that Beleg's Vorgang, so
/// it no longer counts as open for the Freigabe of the Voranmeldung; a Storno opens it again.
#[tokio::test]
async fn slow_a_buchung_citing_a_beleg_books_its_vorgang() {
    let i = start("2026-03-20T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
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
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": { "belegart": "rechnung", "issuer": "Lieferant", "belegdatum": "2026-03-06",
            "leistungsdatum": "2026-03-06", "rechnungsnummer": "MT-1", "rechnung_erhalten_am": "2026-03-06", "rows": [] } }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-03-06", "text": "Messgerät", "belege": [b["beleg_id"]], "rows": [
                { "konto": "0690", "side": "debit", "amount": "1000.00", "steuerschluessel": "VST_19" },
                { "konto": "1800", "side": "credit", "amount": "1190.00" }] }),
        )
        .await;
    let zustand = || i.q(&t, &m, "case.get", json!({ "case_id": b["case_id"] }));
    assert_eq!(zustand().await["state"], "gebucht");
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_ne!(zustand().await["state"], "gebucht");
}

/// The two master data fields of the year-end are stored (the field list of stammdaten_verlauf
/// knows them, migration 0055); a UI check found both refused by the database.
#[tokio::test]
async fn slow_the_gwg_setting_and_the_bundesfinanzamtsnummer_are_stored() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "gwg_als_abgang": true, "bundesfinanzamtsnummer": "9198" }),
    )
    .await;
    // Set again for the same day, the value is corrected: the newest entry wins, once in the history.
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "bundesfinanzamtsnummer": "9199" }),
    )
    .await;
    let v = i.q(&t, &m, "master_data.history", json!({})).await;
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
            "master_data.set_from",
            json!({ "valid_from": "2026-01-01", "bundesfinanzamtsnummer": "2399" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
}

/// A Bilanz: a ticket of the year without a day of the supply and without Vorsteuer is asked once
/// before the close, in one list with the Belegdatum as proposal (kb belegfunktion-und-
/// aufbewahrung.md, "Belege ohne Buchung am Jahresende", Nummer 6; catalog re-eingang-029); one
/// answer confirms it, a day after the Stichtag points to the next year and books nothing.
#[tokio::test]
async fn slow_the_days_of_the_supply_without_vorsteuer_are_one_list_before_the_close() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Flugschein\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": { "belegart": "fahrausweis", "issuer": "Muster Air", "belegdatum": "2026-12-20",
            "rows": [{ "brutto": "238.00" }] } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "buchung.post",
        json!({ "date": "2026-12-20", "text": "Flug", "belege": [b["beleg_id"]], "rows": [
            { "konto": "6300", "side": "debit", "amount": "238.00" },
            { "konto": "1800", "side": "credit", "amount": "238.00" }] }),
    )
    .await;
    let nr = i.q(&t, &m, "beleg.get", json!({ "beleg_id": b["beleg_id"] })).await["number"].clone();
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
    let l = pruefung(&w, "leistungstage");
    assert_eq!(l[0]["stand"], "offen", "{l:?}");
    assert!(l[0]["posten"].to_string().contains("20.12.2026"), "{l:?}");
    i.ok(
        &t,
        &m,
        "closing.set_input",
        json!({ "year": 2026, "schluessel": "leistungstage", "wert": { "confirmed": true, "days": { nr.to_string(): "2027-01-10" } } }),
    )
    .await;
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
    let l = pruefung(&w, "leistungstage");
    assert_eq!(l[0]["stand"], "hinweis", "{l:?}");
    assert!(l[0]["posten"].to_string().contains("folgende Geschäftsjahr"), "{l:?}");
}

/// The day confirmed in the list before the close is the Beleg's one day of the supply: a later
/// capture with Vorsteuer reads it and asks nothing, the Vorsteuer counts in December (kb
/// belegfunktion-und-aufbewahrung.md, "Belege ohne Buchung am Jahresende", Nummer 7; catalog
/// re-lesen-005 nr 2).
#[tokio::test]
async fn slow_the_confirmed_day_of_the_supply_is_read_by_a_later_capture() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = i.gmbh().await;
    let d: Value = i
        .http
        .post(format!("{}/v1/files", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("content-type", "application/pdf")
        .body(b"%PDF-1.4\n% Kassenbon\n%%EOF\n".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let b = i.ok(&t, &m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await;
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b["beleg_id"], "belegdaten": { "belegart": "kleinbetragsrechnung", "issuer": "Papier Muster KG", "belegdatum": "2026-12-15",
            "rows": [{ "brutto": "59.50" }] } }),
    )
    .await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-12-15", "text": "Bürobedarf", "belege": [b["beleg_id"]], "rows": [
            { "konto": "6815", "side": "debit", "amount": "59.50" },
            { "konto": "1800", "side": "credit", "amount": "59.50" }] }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "closing.set_input",
        json!({ "year": 2026, "schluessel": "leistungstage", "wert": { "confirmed": true, "days": {} } }),
    )
    .await;
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": b["beleg_id"], "paid": "bank", "belegdaten": { "belegart": "kleinbetragsrechnung", "issuer": "Papier Muster KG",
            "belegdatum": "2026-12-15", "rechnung_erhalten_am": "2026-12-15",
            "rows": [{ "category": "buerobedarf", "brutto": "59.50", "steuersatz": "19" }] } }),
    )
    .await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-12" })).await;
    let kz66 = l["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == "66")
        .map(|w| w["gemeldet"].clone());
    assert_eq!(kz66, Some(json!("9.50")), "{l}");
}

/// The dry run of a Command (`dry_run: true`, od-ext tools point 1): the handler runs in a transaction that is
/// rolled back. A Buchung in the locked 2026 shows the handler's refusal with its next step (command.check cannot
/// see it); one in 2027 shows what executing returns; an invitation is not mailed; and nothing stays: rows, the
/// head of the chain, Events and attempts are as before.
#[tokio::test]
async fn slow_dry_run_shows_the_handler_and_keeps_nothing() {
    let i = start("2027-02-15T10:00:00Z").await;
    let (t, m) = gesperrt_2026(&i).await;
    let mid = decuma_core::MandantId(m.parse().unwrap());
    let stand = || async {
        let mut tx = decuma_commands::begin(&i.app.exec.pool, decuma_commands::Target::Mandant(mid))
            .await
            .unwrap();
        let mut n = vec![];
        for sql in [
            "select count(*) from buchung",
            "select coalesce(max(seq), 0) from command_log",
            "select count(*) from event",
            "select count(*) from command_attempt",
            "select count(*) from einladung",
        ] {
            n.push(sqlx::query_scalar::<_, i64>(sql).fetch_one(&mut *tx).await.unwrap());
        }
        n
    };
    let post = i.app.exec.services.get::<decuma_ports::Sammler>().unwrap();
    let (vorher, mails) = (stand().await, post.liste().len());
    let dry = |name: &'static str, p: Value| {
        let (i, t, m) = (&i, t.clone(), m.clone());
        async move {
            let r = i
                .http
                .post(format!("{}/v1/commands/{name}", i.url))
                .bearer_auth(&t)
                .header("decuma-mandant", &m)
                .header("accept-language", "en")
                .json(&json!({ "payload": p, "dry_run": true }))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 200);
            r.json::<Value>().await.unwrap()
        }
    };
    let buchung = |datum: &str| {
        json!({ "date": datum, "text": "Muster", "rows": [
            { "konto": "1800", "side": "debit", "amount": "100.00" },
            { "konto": "4400", "side": "credit", "amount": "100.00" }],
            "eigenbeleg": { "rationale": "Test", "empfaenger": "Muster", "zweck": "Muster" } })
    };
    let r = dry("buchung.post", buchung("2026-12-01")).await;
    assert_eq!(
        (r["result"].as_str(), r["code"].as_str()),
        (Some("abgelehnt"), Some("conflict")),
        "{r}"
    );
    assert!(r["next_step"].as_str().unwrap().contains("year.start_amendment"), "{r}");
    assert!(r.get("output").is_none(), "{r}");
    let r = dry("buchung.post", buchung("2027-02-12")).await;
    assert_eq!(r["result"], "ausfuehrbar", "{r}");
    assert!(r["output"]["buchung_id"].is_string(), "{r}");
    let r = dry("access.invite", json!({ "email": "probe@example.com" })).await;
    assert_eq!(r["result"], "ausfuehrbar", "{r}");
    assert_eq!(r["output"]["link"], "[secret]", "a dry run's link never existed: {r}");
    assert_eq!(
        (stand().await, post.liste().len()),
        (vorher, mails),
        "nothing stays, nothing is mailed"
    );
}
