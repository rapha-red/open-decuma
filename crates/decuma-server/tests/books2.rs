//! Books 2 (#115), payments, Abgleich, Istversteuerung and Kleinunternehmer: one test per
//! acceptance criterion without a screen, against a local instance with the clock set; Bankumsätze
//! arrive through the API delivery (the file formats are tests/bank.rs). Amounts are round and
//! synthetic; the IBANs are built at runtime. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_core::{Betrag, SettableClock, Uuid};
use decuma_regelwerk::Datei;
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};
use sqlx::Connection;

const PASSWORT: &str = "Muster-Passwort-4711";

fn iban(n: u32) -> String {
    format!("DE{}{n:018}", "00")
}

fn dec(v: &Value) -> Betrag {
    v.as_str().unwrap_or("0").parse().unwrap()
}

fn b(s: &str) -> Betrag {
    s.parse().unwrap()
}

struct I {
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    http: reqwest::Client,
}

/// The rule files of the build, changed by `f` (a test version).
fn regeln(f: impl Fn(&mut Vec<Datei>)) -> Vec<Datei> {
    let mut d = decuma_regelwerk::eingebaut();
    f(&mut d);
    d
}

async fn start(zeit: &str, dateien: Vec<Datei>) -> I {
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").unwrap())
        .await
        .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new(zeit.parse().unwrap()));
    decuma_regelwerk::laden(&pool, &dateien, decuma_core::Clock::now(&*clock))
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
    async fn q(&self, t: &str, m: &str, name: &str, p: Value) -> Value {
        let (s, r) = self.post(&format!("/v1/queries/{name}"), Some(t), Some(m), p).await;
        assert_eq!(s, 200, "{name}: {r}");
        r
    }
    /// A monthly Mandant with a Steuernummer, the Organkreis answered, and the status given.
    async fn mandant(&self, email: &str, art: &str, besteuerung: &str, ku: bool) -> (String, String) {
        let (t, m) = self.neu(email, art).await;
        self.ok(
            &t,
            &m,
            "stammdaten.ab_setzen",
            json!({ "gueltig_ab": "2026-01-01", "besteuerungsart": besteuerung, "voranmeldungszeitraum": "monat", "kleinunternehmer": ku }),
        )
        .await;
        self.ok(&t, &m, "organkreis.beantworten", json!({ "antwort": "nein" }))
            .await;
        (t, m)
    }
    /// A Mandant with a Steuernummer and no master data from a date yet.
    async fn neu(&self, email: &str, art: &str) -> (String, String) {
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
        let natuerlich = art == "natuerliche_person";
        let neu = if natuerlich {
            json!({ "anzeigename": "Muster e. K.", "mandantenart": art, "personen": [{ "vorname": "Erika", "nachname": "Muster" }] })
        } else {
            json!({ "anzeigename": "Muster GmbH", "mandantenart": art, "rechtsform": if art == "personengesellschaft" { "gbr" } else { "gmbh" } })
        };
        let (s, r) = self.post("/v1/commands/mandant.anlegen", Some(&t), None, neu).await;
        assert_eq!(s, 200, "{r}");
        let m = r["mandant_id"].as_str().unwrap().to_string();
        if natuerlich {
            let person = r["personen"][0].clone();
            self.ok(
                &t,
                &m,
                "betrieb.anlegen",
                json!({ "bezeichnung": "Muster e. K.", "person_id": person, "taetigkeitsart": "gewerbebetrieb" }),
            )
            .await;
        }
        self.ok(
            &t,
            &m,
            "stammdaten.setzen",
            json!({ "steuernummer": "Muster-Steuernummer" }),
        )
        .await;
        (t, m)
    }
    async fn beleg(&self, t: &str, m: &str, text: &str) -> Value {
        let r = self
            .http
            .post(format!("{}/v1/dateien", self.url))
            .bearer_auth(t)
            .header("decuma-mandant", m)
            .header("content-type", "application/pdf")
            .body(format!("%PDF-1.4\n% {text}\n%%EOF\n").into_bytes())
            .send()
            .await
            .unwrap();
        let d: Value = r.json().await.unwrap();
        self.ok(t, m, "beleg.einliefern", json!({ "seiten": [d["hash"]] }))
            .await
    }
    /// A Beleg captured with one line; `bezahlt` "noch_offen", "bank", "bar".
    #[allow(clippy::too_many_arguments)]
    async fn erfassen(
        &self,
        t: &str,
        m: &str,
        nr: &str,
        datum: &str,
        kat: &str,
        netto: &str,
        satz: Option<&str>,
        bezahlt: &str,
    ) -> (u16, Value) {
        let bel = self.beleg(t, m, nr).await;
        let mut zeile = json!({ "kategorie": kat, "netto": netto });
        if let Some(s) = satz {
            zeile["steuersatz"] = json!(s);
        }
        self.cmd(
            t,
            m,
            "buchung.erfassen",
            json!({ "beleg_id": bel["beleg_id"], "bezahlt": bezahlt, "belegdaten": {
                "belegart": "rechnung", "aussteller": format!("Aussteller {nr}"), "belegdatum": datum,
                "leistungsdatum": datum, "rechnungsnummer": nr, "rechnung_erhalten_am": datum,
                "zeilen": [zeile] } }),
        )
        .await
    }
    async fn bankkonto(&self, t: &str, m: &str) -> String {
        let r = self
            .ok(
                t,
                m,
                "bankkonto.anlegen",
                json!({ "name": "Geschäftskonto", "iban": iban(1), "anfangssaldo": "10000.00", "eroeffnet_am": "2026-01-01" }),
            )
            .await;
        r["bankkonto_id"].as_str().unwrap().into()
    }
    /// Delivers lines (day, amount, name, reference) continuing the balance held; returns the ids.
    async fn liefern(&self, t: &str, m: &str, konto: &str, zeilen: &[(&str, &str, &str, &str)]) -> Vec<String> {
        let l = self.q(t, m, "bankkonto.liste", json!({})).await;
        let k = l["bankkonten"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["bankkonto_id"] == konto)
            .unwrap()
            .clone();
        let anfang = dec(&k["saldo"]["betrag"]);
        let ende = anfang + zeilen.iter().map(|z| b(z.1)).sum::<Betrag>();
        let r = self
            .ok(
                t,
                m,
                "bankumsaetze.einliefern",
                json!({ "bankkonto_id": konto,
                "anfangssaldo": { "betrag": anfang.to_string(), "datum": zeilen[0].0 },
                "endsaldo": { "betrag": ende.to_string(), "datum": zeilen[zeilen.len() - 1].0 },
                "umsaetze": zeilen.iter().map(|z| json!({ "buchungstag": z.0, "betrag": z.1, "name": z.2, "verwendungszweck": z.3 })).collect::<Vec<_>>() }),
            )
            .await;
        r["umsatz_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    }
    async fn posten(&self, t: &str, m: &str, id: &Value) -> Value {
        self.q(t, m, "offener_posten.lesen", json!({ "posten_id": id })).await
    }
    /// Soll minus Haben of a Konto up to a day.
    async fn saldo(&self, t: &str, m: &str, konto: &str, bis: &str) -> Betrag {
        dec(&self.q(t, m, "konto.blatt", json!({ "konto": konto, "bis": bis })).await["endsaldo"])
    }
    async fn kz(&self, t: &str, m: &str, meldung: &str, k: &str) -> Value {
        let l = self.q(t, m, "meldung.lesen", json!({ "meldung": meldung })).await;
        l["kennzahlen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["schluessel"] == k)
            .unwrap()
            .clone()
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
        .map(|w| w["code"].as_str().unwrap().to_string())
        .collect()
}

/// The manual way alone, over REST: a Rechnung captured "noch offen" is an Offener Posten; a
/// payment recorded by hand settles it; no bank file exists. A second payment is `conflict`.
#[tokio::test(flavor = "multi_thread")]
async fn the_manual_way_alone() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("hand@example.com", "juristische_person", "soll", false).await;
    let (_, e) = i
        .erfassen(
            &t,
            &m,
            "ER-1",
            "2026-03-02",
            "buerobedarf",
            "100.00",
            Some("19"),
            "noch_offen",
        )
        .await;
    let l = i
        .q(
            &t,
            &m,
            "offene_posten.liste",
            json!({ "filter": { "zustand": ["offen"] } }),
        )
        .await;
    assert_eq!(l["gesamt"], 1, "{l}");
    assert_eq!(
        (dec(&l["zeilen"][0]["rest"]), dec(&l["summe_verbindlichkeiten"])),
        (b("119.00"), b("119.00"))
    );
    i.ok(
        &t,
        &m,
        "kasse.anlegen",
        json!({ "name": "Kasse", "anfangsbestand": "500.00", "eroeffnet_am": "2026-01-01" }),
    )
    .await;
    let z = i
        .ok(&t, &m, "zahlung.erfassen", json!({ "posten": [{ "posten_id": e["buchung_id"], "betrag": "19.00" }], "datum": "2026-03-10", "weg": "bar" }))
        .await;
    assert_eq!(
        dec(&z["posten"][0]["rest"]),
        b("100.00"),
        "a partial payment leaves the rest open"
    );
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": e["buchung_id"] }], "datum": "2026-03-12", "weg": "bar" }),
    )
    .await;
    let p = i.posten(&t, &m, &e["buchung_id"]).await;
    assert_eq!(
        (p["zustand"].as_str(), p["zahlungen"].as_array().unwrap().len()),
        (Some("ausgeglichen"), 2)
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "zahlung.erfassen",
            json!({ "posten": [{ "posten_id": e["buchung_id"] }], "datum": "2026-03-13", "weg": "bar" }),
        )
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Offene Posten ansehen")),
        "{r}"
    );
    assert_eq!(i.q(&t, &m, "bankumsatz.liste", json!({})).await["gesamt"], 0);
    i.ende().await;
}

/// A Bankumsatz after a booked Beleg settles the Offener Posten and books nothing twice (the bank
/// Konto equals the statement); a Bankumsatz for a payment recorded by hand is linked to it with
/// `zahlung_bereits_erfasst`.
#[tokio::test(flavor = "multi_thread")]
async fn a_bankumsatz_settles_and_books_nothing_twice() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("bank@example.com", "juristische_person", "soll", false).await;
    let k = i.bankkonto(&t, &m).await;
    let (_, e1) = i
        .erfassen(
            &t,
            &m,
            "ER-100",
            "2026-02-02",
            "buerobedarf",
            "1000.00",
            Some("19"),
            "noch_offen",
        )
        .await;
    let (_, e2) = i
        .erfassen(
            &t,
            &m,
            "ER-200",
            "2026-02-03",
            "buerobedarf",
            "200.00",
            Some("19"),
            "noch_offen",
        )
        .await;
    i.ok(&t, &m, "zahlung.erfassen", json!({ "posten": [{ "posten_id": e2["buchung_id"] }], "datum": "2026-02-09", "weg": "bank", "bankkonto_id": k }))
        .await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                ("2026-02-10", "-1190.00", "Aussteller ER-100", "Rechnung ER-100"),
                ("2026-02-11", "-238.00", "Aussteller ER-200", "ER-200"),
            ],
        )
        .await;
    let a = i.q(&t, &m, "bankumsatz.lesen", json!({ "umsatz_id": u[0] })).await;
    assert_eq!(
        (a["kandidaten"].as_array().unwrap().len(), a["passt"].as_bool()),
        (1, Some(true)),
        "{a}"
    );
    // The balance after each line: the opening balance 10000.00 and the lines up to it.
    let nach = i.q(&t, &m, "bankumsatz.lesen", json!({ "umsatz_id": u[1] })).await;
    assert_eq!(
        (a["saldo_danach"].as_str(), nach["saldo_danach"].as_str()),
        (Some("8810.00"), Some("8572.00"))
    );
    let p = i.ok(&t, &m, "bankumsaetze.passende_zuordnen", json!({})).await;
    assert_eq!(p["anzahl"], 2, "{p}");
    let r = i.q(&t, &m, "bankumsatz.lesen", json!({ "umsatz_id": u[1] })).await;
    assert_eq!(
        r["zuordnungen"][0]["eigene_buchung"], false,
        "the hand payment is linked, not booked again"
    );
    let j = i.q(&t, &m, "journal.liste", json!({})).await;
    assert_eq!(j["gesamt"], 4, "two expenses and two payments: {j}");
    let blatt = i.q(&t, &m, "konto.blatt", json!({ "konto": "1800" })).await;
    let kl = i.q(&t, &m, "bankkonto.liste", json!({})).await;
    assert_eq!(
        dec(&blatt["endsaldo"]) + b("10000.00"),
        dec(&kl["bankkonten"][0]["saldo"]["betrag"])
    );
    assert_eq!(i.posten(&t, &m, &e1["buchung_id"]).await["zustand"], "ausgeglichen");
    // The warning, sent by hand over REST.
    let (_, e3) = i
        .erfassen(
            &t,
            &m,
            "ER-300",
            "2026-02-12",
            "buerobedarf",
            "300.00",
            Some("19"),
            "noch_offen",
        )
        .await;
    let z = i
        .ok(
            &t,
            &m,
            "zahlung.erfassen",
            json!({ "posten": [{ "posten_id": e3["buchung_id"] }], "datum": "2026-02-13", "weg": "bank" }),
        )
        .await;
    let u3 = i
        .liefern(&t, &m, &k, &[("2026-02-14", "-357.00", "Aussteller ER-300", "Zahlung")])
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "bankumsatz.zuordnen",
            json!({ "umsatz_id": u3[0], "zahlung_buchung_id": z["buchung_id"] }),
        )
        .await;
    assert_eq!(codes(&r), ["zahlung_bereits_erfasst"]);
    // An overpayment of a Forderung under Soll: the excess is Entgelt of the period of the receipt
    // (catalog case ustva-kor-ueberzahlung-001); the Rückfrage `ueberzahlung` does not block it.
    let (_, a1) = i
        .erfassen(
            &t,
            &m,
            "AR-500",
            "2026-02-16",
            "erloes_inland_19",
            "1000.00",
            None,
            "noch_offen",
        )
        .await;
    let u5 = i
        .liefern(&t, &m, &k, &[("2026-03-02", "1200.00", "Kunde AR-500", "AR-500")])
        .await;
    i.ok(
        &t,
        &m,
        "bankumsatz.zuordnen",
        json!({ "umsatz_id": u5[0], "posten": [a1["buchung_id"]] }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "81").await["exakt"]), b("8.40"));
    let mar = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert!(
        !mar["pruefungen"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "ueberzahlung" && p["ok"] == false),
        "{mar}"
    );
    i.ende().await;
}

/// Abgleich: one Bankumsatz to two Offene Posten; a smaller one returns `betrag_weicht_ab` and
/// leaves the rest open; "Zuordnung lösen" posts the Storno and reopens the items.
#[tokio::test(flavor = "multi_thread")]
async fn two_posten_a_partial_payment_and_loesen() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("abgleich@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let mut re = vec![];
    for (nr, netto) in [("RE-1", "1000.00"), ("RE-2", "1000.00"), ("RE-3", "500.00")] {
        re.push(
            i.erfassen(&t, &m, nr, "2026-02-02", "erloes_inland_19", netto, None, "noch_offen")
                .await
                .1,
        );
    }
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                ("2026-02-20", "2380.00", "Beispiel AG", "RE-1 RE-2"),
                ("2026-02-21", "500.00", "Beispiel AG", "RE-3"),
            ],
        )
        .await;
    let z = i
        .ok(
            &t,
            &m,
            "bankumsatz.zuordnen",
            json!({ "umsatz_id": u[0], "posten": [re[0]["buchung_id"], re[1]["buchung_id"]] }),
        )
        .await;
    assert!(
        z["posten"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| dec(&p["rest"]).is_zero()),
        "{z}"
    );
    let z = i
        .ok(
            &t,
            &m,
            "bankumsatz.zuordnen",
            json!({ "umsatz_id": u[1], "posten": [re[2]["buchung_id"]] }),
        )
        .await;
    assert_eq!(
        (codes(&z), dec(&z["posten"][0]["rest"])),
        (vec!["betrag_weicht_ab".to_string()], b("95.00"))
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bankumsatz.zuordnen",
            json!({ "umsatz_id": u[0], "posten": [re[2]["buchung_id"]] }),
        )
        .await;
    assert_eq!((s, r["next_step"].as_str()), (409, Some("Zuordnung lösen")), "{r}");
    let g = i.ok(&t, &m, "bankumsatz.loesen", json!({ "umsatz_id": u[0] })).await;
    assert_eq!(g["storno_ids"].as_array().unwrap().len(), 1);
    assert_eq!(dec(&i.posten(&t, &m, &re[0]["buchung_id"]).await["rest"]), b("1190.00"));
    assert_eq!(
        i.q(&t, &m, "bankumsatz.lesen", json!({ "umsatz_id": u[0] })).await["zustand"],
        "offen"
    );
    i.ende().await;
}

/// A Bankumsatz without a candidate becomes a Vorgang with a Rückfrage and no Buchung; "kein Beleg"
/// writes an Eigenbeleg and refuses a Vorsteuer key.
#[tokio::test(flavor = "multi_thread")]
async fn a_bankumsatz_without_candidate_is_a_rueckfrage() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("ohne@example.com", "juristische_person", "soll", false).await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[("2026-02-27", "-50.00", "Musterbank", "Kontoführung Februar")],
        )
        .await;
    let e = i.q(&t, &m, "eingang.liste", json!({})).await;
    assert_eq!(
        (e["gesamt"].as_u64(), e["zeilen"][0]["zustand"].as_str()),
        (Some(1), Some("rueckfrage")),
        "{e}"
    );
    let v = i
        .q(
            &t,
            &m,
            "vorgang.lesen",
            json!({ "vorgang_id": e["zeilen"][0]["vorgang_id"] }),
        )
        .await;
    assert_eq!(v["umsatz_id"].as_str(), Some(u[0].as_str()), "{v}");
    assert_eq!(i.q(&t, &m, "journal.liste", json!({})).await["gesamt"], 0);
    let eb = json!({ "begruendung": "Die Bank stellt keine Rechnung aus", "empfaenger": "Musterbank", "zweck": "Kontoführung" });
    let (s, r) = i
        .cmd(&t, &m, "bankumsatz.klaeren", json!({ "umsatz_id": u[0], "antwort": "kein_beleg", "kategorie": "telefon_internet", "steuersatz": "19", "eigenbeleg": eb }))
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("VST_KEINE"), "{r}");
    let r = i
        .ok(
            &t,
            &m,
            "bankumsatz.klaeren",
            json!({ "umsatz_id": u[0], "antwort": "kein_beleg", "kategorie": "bankgebuehren", "eigenbeleg": eb }),
        )
        .await;
    let beleg = i.q(&t, &m, "beleg.lesen", json!({ "beleg_id": r["beleg_id"] })).await;
    assert!(
        beleg["eigenbeleg"]["nummer"].as_str().unwrap().starts_with("EB-"),
        "{beleg}"
    );
    assert_eq!(
        i.q(&t, &m, "bankumsatz.lesen", json!({ "umsatz_id": u[0] })).await["zustand"],
        "zugeordnet"
    );
    i.ende().await;
}

/// The Eingang puts what waits for a person first (Rückfrage, new, Vorschlag), booked and closed
/// last, and a Vorgang is named by what it is about: a Rückfrage of a Bankumsatz by its payer or
/// payee, with the amount and the date in the language of the caller.
#[tokio::test(flavor = "multi_thread")]
async fn the_eingang_lists_what_waits_first_and_names_a_vorgang_by_its_subject() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("reihe@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    i.liefern(
        &t,
        &m,
        &k,
        &[("2026-02-27", "-50.00", "Musterbank", "Kontoführung Februar")],
    )
    .await;
    // A Beleg that arrived after the Rückfrage: by arrival it would be first.
    i.beleg(&t, &m, "neuer-beleg").await;
    let e = i.q(&t, &m, "eingang.liste", json!({})).await;
    let z: Vec<&str> = e["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["zustand"].as_str().unwrap())
        .collect();
    assert_eq!(z, ["rueckfrage", "neu"], "{e}");
    assert_eq!(e["zeilen"][0]["zeile"], "Musterbank, -50,00 € vom 27.02.2026", "{e}");
    let v = i
        .q(
            &t,
            &m,
            "vorgang.lesen",
            json!({ "vorgang_id": e["zeilen"][0]["vorgang_id"] }),
        )
        .await;
    assert_eq!(
        (v["titel"].as_str(), v["betrag"].as_str()),
        (Some("Musterbank"), Some("-50.00")),
        "{v}"
    );
    assert!(
        v["rueckfragen"][0]["frage"].as_str().unwrap().contains("27.02.2026"),
        "{v}"
    );
    // An unread Beleg has no subject yet: no title, the sheet names it by its number.
    let v = i
        .q(
            &t,
            &m,
            "vorgang.lesen",
            json!({ "vorgang_id": e["zeilen"][1]["vorgang_id"] }),
        )
        .await;
    assert!(v["titel"].is_null() && v["betrag"].is_null(), "{v}");
    i.ende().await;
}

/// The rule files of the build plus a synthetic copy of the 2026 Steuerschlüssel, Kategorien and
/// Formulardefinition for 2027 (no rule data of 2027 exist yet), so that a year end can be tested.
fn mit_2027() -> Vec<Datei> {
    regeln(|d| {
        let mut neu = vec![];
        for f in d.iter_mut() {
            if [
                "steuerschluessel-standard",
                "kategorie-dienstleistung",
                "formulardefinition-ustva",
            ]
            .iter()
            .any(|n| f.name.contains(n))
            {
                if !f.text.contains("gueltig_bis") {
                    f.text = f.text.replacen(
                        "gueltig_ab = 2026-01-01",
                        "gueltig_ab = 2026-01-01\ngueltig_bis = 2026-12-31",
                        1,
                    );
                }
                neu.push(Datei {
                    name: f.name.replace("2026", "2027"),
                    text: f
                        .text
                        .replace("gueltig_ab = 2026-01-01", "gueltig_ab = 2027-01-01")
                        .replace("gueltig_bis = 2026-12-31", "gueltig_bis = 2027-12-31"),
                });
            }
        }
        d.extend(neu);
    })
}

/// Istversteuerung, golden values: a Rechnung in March paid in April and May counts in April and
/// May in proportion (1,190.00 gross: 595.00 makes 500.00 and 95.00 due); the same data under Soll
/// count in March. The drill-down leads to the payment and on to the Rechnung. A change from Soll
/// to Ist at the year end counts a Rechnung of the old year once, in the old year.
#[tokio::test(flavor = "multi_thread")]
async fn istversteuerung_golden() {
    let i = start("2027-02-20T09:00:00Z", mit_2027()).await;
    let (t, m) = i.mandant("ist@example.com", "juristische_person", "ist", false).await;
    let (_, re) = i
        .erfassen(
            &t,
            &m,
            "RE-10",
            "2026-03-10",
            "erloes_inland_19",
            "1000.00",
            None,
            "noch_offen",
        )
        .await;
    assert!(dec(&i.kz(&t, &m, "ustva-2026-03", "81").await["exakt"]).is_zero());
    // The tax of the unpaid Rechnung is not due: on „nicht fällig“, in no period, no open period
    // (ja-abschluss-044).
    assert_eq!(i.saldo(&t, &m, "3816", "2026-03-31").await, b("-190.00"));
    assert!(i.saldo(&t, &m, "3806", "2026-03-31").await.is_zero());
    let maerz = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert!(
        !maerz["pruefungen"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "zeitraum_offen"),
        "{}",
        maerz["pruefungen"]
    );
    let z = i
        .ok(&t, &m, "zahlung.erfassen", json!({ "posten": [{ "posten_id": re["buchung_id"], "betrag": "595.00" }], "datum": "2026-04-05", "weg": "bank" }))
        .await;
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": re["buchung_id"] }], "datum": "2026-05-04", "weg": "bank" }),
    )
    .await;
    // Each payment moves its share to the Umsatzsteuer Konto.
    assert_eq!(i.saldo(&t, &m, "3816", "2026-04-30").await, b("-95.00"));
    assert_eq!(i.saldo(&t, &m, "3806", "2026-04-30").await, b("-95.00"));
    assert!(i.saldo(&t, &m, "3816", "2026-05-31").await.is_zero());
    assert_eq!(i.saldo(&t, &m, "3806", "2026-05-31").await, b("-190.00"));
    let april = i.kz(&t, &m, "ustva-2026-04", "81").await;
    assert_eq!(dec(&april["exakt"]), b("500.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-04", "83").await["gemeldet"]), b("95.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-05", "81").await["exakt"]), b("500.00"));
    let beitrag = &april["buchungen"][0];
    assert_eq!(
        beitrag["buchung_id"], z["buchung_id"],
        "the drill-down names the payment"
    );
    let zahlung = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": z["buchung_id"] }))
        .await;
    let rechnung = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": re["buchung_id"] }))
        .await;
    assert!(
        zahlung["belege"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["beleg_id"] == rechnung["belege"][0]["beleg_id"]),
        "{zahlung}"
    );

    let (t2, m2) = i.mandant("soll@example.com", "juristische_person", "soll", false).await;
    let (_, re2) = i
        .erfassen(
            &t2,
            &m2,
            "RE-10",
            "2026-03-10",
            "erloes_inland_19",
            "1000.00",
            None,
            "noch_offen",
        )
        .await;
    i.ok(&t2, &m2, "zahlung.erfassen", json!({ "posten": [{ "posten_id": re2["buchung_id"], "betrag": "595.00" }], "datum": "2026-04-05", "weg": "bank" }))
        .await;
    assert_eq!(dec(&i.kz(&t2, &m2, "ustva-2026-03", "81").await["exakt"]), b("1000.00"));
    assert!(dec(&i.kz(&t2, &m2, "ustva-2026-04", "81").await["exakt"]).is_zero());

    // Soll in 2026, Ist from 1 January 2027.
    i.ok(
        &t2,
        &m2,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2027-01-01", "besteuerungsart": "ist" }),
    )
    .await;
    let (_, alt) = i
        .erfassen(
            &t2,
            &m2,
            "RE-11",
            "2026-12-10",
            "erloes_inland_19",
            "2000.00",
            None,
            "noch_offen",
        )
        .await;
    let (_, neu) = i
        .erfassen(
            &t2,
            &m2,
            "RE-12",
            "2027-01-10",
            "erloes_inland_19",
            "3000.00",
            None,
            "noch_offen",
        )
        .await;
    for p in [&alt, &neu] {
        i.ok(
            &t2,
            &m2,
            "zahlung.erfassen",
            json!({ "posten": [{ "posten_id": p["buchung_id"] }], "datum": "2027-02-03", "weg": "bank" }),
        )
        .await;
    }
    assert_eq!(dec(&i.kz(&t2, &m2, "ustva-2026-12", "81").await["exakt"]), b("2000.00"));
    assert!(dec(&i.kz(&t2, &m2, "ustva-2027-01", "81").await["exakt"]).is_zero());
    assert_eq!(
        dec(&i.kz(&t2, &m2, "ustva-2027-02", "81").await["exakt"]),
        b("3000.00"),
        "RE-11 counted once, RE-12 at payment"
    );
    i.ende().await;
}

/// An Ist Rechnung posted before the Konten „nicht fällig“ (its tax on 3806): the year-end check
/// lists it, umsatzsteuer.nicht_faellig_umbuchen moves its open tax once, and the payment moves it
/// back with the day of the payment (kb jahresabschluss/abschlussbuchungen.md, Abschnitt 8).
#[tokio::test(flavor = "multi_thread")]
async fn ist_tax_posted_before_nicht_faellig_is_moved() {
    let i = start("2027-02-20T09:00:00Z", mit_2027()).await;
    let (t, m) = i
        .mandant("istalt@example.com", "juristische_person", "ist", false)
        .await;
    let (_, re) = i
        .erfassen(
            &t,
            &m,
            "RE-20",
            "2026-12-10",
            "erloes_inland_19",
            "1000.00",
            None,
            "noch_offen",
        )
        .await;
    // Test only: the line as the earlier version posted it (insert-only tables, triggers off).
    let mut db = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
    for q in [
        "set session_replication_role = replica",
        "update buchungszeile set konto = '3806', meldedatum = leistung_meldedatum, leistung_meldedatum = null where konto = '3816'",
        "set session_replication_role = default",
    ] {
        sqlx::query(q).execute(&mut db).await.unwrap();
    }
    let pruefung = |v: &Value| {
        v["pruefungen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["schluessel"] == "umsatzsteuer_nicht_faellig")
            .cloned()
            .unwrap_or_default()
    };
    let v = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2026 })).await;
    assert_eq!(pruefung(&v)["stand"], "offen", "{v}");
    let u = i.ok(&t, &m, "umsatzsteuer.nicht_faellig_umbuchen", json!({})).await;
    assert_eq!(u["buchungen"].as_array().unwrap().len(), 1, "{u}");
    assert_eq!(dec(&u["buchungen"][0]["betrag"]), b("190.00"));
    let u = i.ok(&t, &m, "umsatzsteuer.nicht_faellig_umbuchen", json!({})).await;
    assert!(u["buchungen"].as_array().unwrap().is_empty(), "once: {u}");
    assert_eq!(i.saldo(&t, &m, "3816", "2026-12-31").await, b("-190.00"));
    assert!(i.saldo(&t, &m, "3806", "2026-12-31").await.is_zero());
    let v = i.q(&t, &m, "abschluss.vorschlaege", json!({ "jahr": 2026 })).await;
    assert_eq!(pruefung(&v)["stand"], "geprueft", "{v}");
    i.ok(
        &t,
        &m,
        "zahlung.erfassen",
        json!({ "posten": [{ "posten_id": re["buchung_id"] }], "datum": "2027-01-14", "weg": "bank" }),
    )
    .await;
    assert!(i.saldo(&t, &m, "3816", "2027-01-31").await.is_zero());
    assert_eq!(i.saldo(&t, &m, "3806", "2027-01-31").await, b("-190.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2027-01", "81").await["exakt"]), b("1000.00"));
    assert!(dec(&i.kz(&t, &m, "ustva-2026-12", "81").await["exakt"]).is_zero());
    i.ende().await;
}

/// Unlinking a payment whose Meldezeitraum is festgeschrieben posts the reversal, returns
/// `zeitraum_bereits_gemeldet`, and the Meldung reads Berichtigung nötig.
#[tokio::test(flavor = "multi_thread")]
async fn loesen_in_a_festgeschriebenen_period() {
    let i = start("2026-05-05T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("fest@example.com", "juristische_person", "ist", false).await;
    let k = i.bankkonto(&t, &m).await;
    let (_, re) = i
        .erfassen(
            &t,
            &m,
            "RE-20",
            "2026-03-10",
            "erloes_inland_19",
            "1000.00",
            None,
            "noch_offen",
        )
        .await;
    let u = i
        .liefern(&t, &m, &k, &[("2026-04-03", "1190.00", "Beispiel AG", "RE-20")])
        .await;
    i.ok(
        &t,
        &m,
        "bankumsatz.zuordnen",
        json!({ "umsatz_id": u[0], "posten": [re["buchung_id"]] }),
    )
    .await;
    let mel = json!({ "meldung": "ustva-2026-04" });
    let l = i.q(&t, &m, "meldung.lesen", mel.clone()).await;
    assert_eq!(dec(&l["ergebnis"]["gemeldet"]), b("190.00"), "{l}");
    i.ok(
        &t,
        &m,
        "meldung.freigeben",
        json!({ "meldung": "ustva-2026-04", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "geprueft": true }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "meldung.uebermitteln",
        json!({ "meldung": "ustva-2026-04", "weg": "von_hand" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "meldung.als_uebermittelt_vermerken",
        json!({ "meldung": "ustva-2026-04", "transferticket": "et-ist" }),
    )
    .await;
    let g = i.ok(&t, &m, "bankumsatz.loesen", json!({ "umsatz_id": u[0] })).await;
    assert_eq!(codes(&g), ["zeitraum_bereits_gemeldet"]);
    assert_eq!(
        i.q(&t, &m, "meldung.lesen", mel).await["zustand"],
        "berichtigung_noetig"
    );
    i.ende().await;
}

/// Kleinunternehmer: a taxed revenue key and a Vorsteuer key are refused with the allowed keys;
/// the Fristen show no Voranmeldung; a service received with the recipient owing the tax makes the
/// Meldung of that period appear with the tax owed and no Vorsteuer (kb kleinunternehmer-19-ustg.md:
/// software from another member state, 100 euros, 19 euros in Kennzahl 46/47, nothing in 67).
#[tokio::test(flavor = "multi_thread")]
async fn kleinunternehmer_keys_fristen_and_reverse_charge() {
    let i = start("2026-04-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("ku@example.com", "natuerliche_person", "soll", true).await;
    let (s, r) = i
        .erfassen(&t, &m, "RE-1", "2026-02-02", "erloes_inland_19", "100.00", None, "bank")
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Kleinunternehmer"), "{r}");
    let (s, r) = i
        .erfassen(
            &t,
            &m,
            "ER-1",
            "2026-02-02",
            "buerobedarf",
            "100.00",
            Some("19"),
            "bank",
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("ohne Vorsteuer"), "{r}");
    let (s, r) = i
        .erfassen(
            &t,
            &m,
            "RE-2",
            "2026-02-03",
            "erloes_kleinunternehmer",
            "100.00",
            None,
            "bank",
        )
        .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(
        i.q(&t, &m, "fristen.liste", json!({ "jahr": 2026 })).await["fristen"],
        json!([])
    );
    i.erfassen(
        &t,
        &m,
        "ER-EU",
        "2026-03-05",
        "software_eu",
        "100.00",
        Some("19"),
        "bank",
    )
    .await;
    let f = i.q(&t, &m, "fristen.liste", json!({ "jahr": 2026 })).await;
    assert_eq!(f["fristen"].as_array().unwrap().len(), 1, "{f}");
    let liste = i.q(&t, &m, "meldung.liste", json!({})).await;
    let namen: Vec<&str> = liste["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| z["meldung"].as_str().unwrap())
        .collect();
    assert_eq!(namen, ["ustva-2026-03"]);
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "46").await["gemeldet"]), b("100"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "47").await["gemeldet"]), b("19.00"));
    assert!(dec(&i.kz(&t, &m, "ustva-2026-03", "67").await["gemeldet"]).is_zero());
    let (s, _) = i
        .post(
            "/v1/queries/meldung.lesen",
            Some(&t),
            Some(&m),
            json!({ "meldung": "ustva-2026-02" }),
        )
        .await;
    assert_eq!(s, 422, "no Voranmeldung in a period without such tax");
    i.ende().await;
}

/// The limits come from the rule data; a test version with another limit changes the outcome.
/// Near the limit `kleinunternehmer_grenze_nah`; the payment above it raises the Rückfrage, and
/// further revenue with KLEINUNTERNEHMER is `conflict` until it is answered; "Regelbesteuerung"
/// records the change with the day of that payment, and the Voranmeldung of that period carries
/// it in Kennzahl 70. A limit file without source fails the Regelwerk check.
#[tokio::test(flavor = "multi_thread")]
async fn kleinunternehmer_threshold() {
    let grenze = |betrag: &str| {
        regeln(move |d| {
            let f = d
                .iter_mut()
                .find(|f| f.name.contains("grenze-kleinunternehmer"))
                .unwrap();
            f.text = f.text.replace("betrag = \"100000\"", &format!("betrag = \"{betrag}\""));
        })
    };
    let ohne_quelle = decuma_regelwerk::pruefen(&[Datei {
        name: "grenze-ohne-quelle.toml".into(),
        text: "art = \"grenze\"\nkennung = \"kleinunternehmer\"\ngueltig_ab = 2025-01-01\n[verifikation]\nquelle = false\nzweite_ableitung = false\ngolden_tests = false\n[[eintrag]]\nschluessel = \"vorjahr\"\nbetrag = \"25000\"\nnorm = \"x\"\nhinweis = \"x\"\n".into(),
    }]);
    assert!(!ohne_quelle.is_empty());

    // The built-in limit of 100,000: 95,000 received warns, 10,000 more exceed it.
    let i = start("2026-05-20T09:00:00Z", grenze("100000")).await;
    let (t, m) = i
        .mandant("grenze@example.com", "natuerliche_person", "soll", true)
        .await;
    // An older business: the stated Beginn rules out the year of foundation.
    i.ok(
        &t,
        &m,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2020-01-01", "taetigkeit_beginn": true }),
    )
    .await;
    let (_, r) = i
        .erfassen(
            &t,
            &m,
            "RE-1",
            "2026-04-02",
            "erloes_kleinunternehmer",
            "95000.00",
            None,
            "bank",
        )
        .await;
    assert_eq!(codes(&r), ["kleinunternehmer_grenze_nah"], "{r}");
    let (_, r) = i
        .erfassen(
            &t,
            &m,
            "RE-2",
            "2026-05-11",
            "erloes_kleinunternehmer",
            "10000.00",
            None,
            "bank",
        )
        .await;
    assert_eq!(codes(&r), ["kleinunternehmer_grenze_ueberschritten"], "{r}");
    let (s, r) = i
        .erfassen(
            &t,
            &m,
            "RE-3",
            "2026-05-12",
            "erloes_kleinunternehmer",
            "100.00",
            None,
            "bank",
        )
        .await;
    assert_eq!(s, 409, "{r}");
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({})).await;
    assert_eq!(dec(&st["gesamtumsatz"]["betrag"]), b("105000.00"));
    let rf = st["rueckfrage"]["rueckfrage_id"].clone();
    i.ok(
        &t,
        &m,
        "rueckfrage.beantworten",
        json!({ "rueckfrage_id": rf, "antwort": "regelbesteuerung" }),
    )
    .await;
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({})).await;
    assert_eq!(
        (st["kleinunternehmer"].as_bool(), &st["wechsel"]),
        (Some(false), &json!({ "datum": "2026-05-11", "grund": "grenze" }))
    );
    let kz70 = i.kz(&t, &m, "ustva-2026-05", "70").await;
    assert_eq!(kz70["datum"], "2026-05-11");
    // A later Meldung of the year is computed and released like any other; Kennzahl 70 is not
    // repeated by the setting of the rule data (kz70_folgemeldungen), never a block.
    let juni = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-06" }))
        .await;
    assert!(
        juni["pruefungen"].as_array().unwrap().iter().all(|p| p["ok"] == true),
        "{juni}"
    );
    assert!(i.kz(&t, &m, "ustva-2026-06", "70").await["datum"].is_null());
    i.ende().await;

    // A test version with a limit of 50,000: the first payment exceeds it already.
    let i = start("2026-05-20T09:00:00Z", grenze("50000")).await;
    let (t, m) = i.mandant("test@example.com", "natuerliche_person", "soll", true).await;
    let (_, r) = i
        .erfassen(
            &t,
            &m,
            "RE-1",
            "2026-04-02",
            "erloes_kleinunternehmer",
            "95000.00",
            None,
            "bank",
        )
        .await;
    assert_eq!(codes(&r), ["kleinunternehmer_grenze_ueberschritten"], "{r}");
    i.ende().await;
}

/// No year of foundation is assumed without a stated Beginn (orchestrator 2026-11-24): a
/// Gesamtumsatz between the limit of the year of foundation and the running-year limit asks for
/// the date, computes nothing on a guess and holds revenue with KLEINUNTERNEHMER; the answer
/// needs the Beginn entered.
#[tokio::test]
async fn kleinunternehmer_without_beginn_asks_for_the_date() {
    let i = start("2026-05-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("beginn@example.com", "natuerliche_person", "soll", true)
        .await;
    let (_, r) = i
        .erfassen(
            &t,
            &m,
            "RE-1",
            "2026-04-02",
            "erloes_kleinunternehmer",
            "30000.00",
            None,
            "bank",
        )
        .await;
    assert_eq!(codes(&r), ["kleinunternehmer_beginn_fehlt"], "{r}");
    let (s, _) = i
        .erfassen(
            &t,
            &m,
            "RE-2",
            "2026-04-03",
            "erloes_kleinunternehmer",
            "100.00",
            None,
            "bank",
        )
        .await;
    assert_eq!(s, 409, "revenue with KLEINUNTERNEHMER waits");
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({})).await;
    let rf = st["rueckfrage"]["rueckfrage_id"].clone();
    let antwort = json!({ "rueckfrage_id": rf, "antwort": "beginn_eingetragen" });
    let (s, r) = i.cmd(&t, &m, "rueckfrage.beantworten", antwort.clone()).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "no Beginn yet: {r}");
    i.ok(
        &t,
        &m,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2020-01-01", "taetigkeit_beginn": true }),
    )
    .await;
    i.ok(&t, &m, "rueckfrage.beantworten", antwort).await;
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({})).await;
    assert_eq!(
        (st["kleinunternehmer"].as_bool(), st["gruendungsjahr"].as_bool()),
        (Some(true), Some(false))
    );
    i.ende().await;
}

/// Without a Beginn, only a revenue Buchung of an earlier year proves the year is not the year of
/// foundation (requirements 2026-11-24): then no Rückfrage; an earlier expense alone still asks.
#[tokio::test]
async fn kleinunternehmer_earlier_revenue_settles_the_year_an_expense_does_not() {
    let i = start("2027-05-20T09:00:00Z", mit_2027()).await;
    for (email, kat, frage) in [
        ("umsatz@example.com", "erloes_kleinunternehmer", false),
        ("ausgabe@example.com", "bankgebuehren", true),
    ] {
        let (t, m) = i.mandant(email, "natuerliche_person", "soll", true).await;
        let (s, r) = i
            .erfassen(&t, &m, "VJ-1", "2026-06-02", kat, "1000.00", None, "bank")
            .await;
        assert_eq!(s, 200, "{kat}: {r}");
        let (_, r) = i
            .erfassen(
                &t,
                &m,
                "RE-1",
                "2027-04-02",
                "erloes_kleinunternehmer",
                "30000.00",
                None,
                "bank",
            )
            .await;
        assert_eq!(
            codes(&r).contains(&"kleinunternehmer_beginn_fehlt".to_string()),
            frage,
            "{kat}: {r}"
        );
    }
    i.ende().await;
}

/// The isolation suite with the new tables (foundation.rs runs it on the seed); here: the export
/// of a Mandant contains the payments and the links.
#[tokio::test(flavor = "multi_thread")]
async fn the_export_contains_payments_and_links() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("export@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let (_, re) = i
        .erfassen(
            &t,
            &m,
            "RE-30",
            "2026-02-02",
            "erloes_inland_19",
            "100.00",
            None,
            "noch_offen",
        )
        .await;
    let u = i
        .liefern(&t, &m, &k, &[("2026-02-20", "119.00", "Beispiel AG", "RE-30")])
        .await;
    i.ok(
        &t,
        &m,
        "bankumsatz.zuordnen",
        json!({ "umsatz_id": u[0], "posten": [re["buchung_id"]] }),
    )
    .await;
    let mut db = sqlx::PgConnection::connect_with(&i.db.app).await.unwrap();
    let tabellen = decuma_server::export::tabellen(&mut db).await.unwrap();
    for n in [
        "bankkonto",
        "bankumsatz",
        "bankprofil",
        "zahlung",
        "zuordnung",
        "zuordnung_loesung",
        "bankumsatz_vorgang",
        "umsatz_ausnahme",
    ] {
        assert!(tabellen.iter().any(|x| x == n), "{n} is exported");
    }
    i.ende().await;
}

/// The seed of the Muster GmbH: three months of statements, linked; the bank fee without Beleg is
/// the one Rückfrage; the bank Konten of the Journal equal the statements but for that open line;
/// each month in the other two formats adds nothing.
#[tokio::test(flavor = "multi_thread")]
async fn the_seed_reconciles() {
    let i = start("2026-06-15T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    decuma_server::seed(&i.app, "muster-gmbh").await.unwrap();
    let (_, r) = i
        .post(
            "/v1/commands/sitzung.anmelden",
            None,
            None,
            json!({ "email": "erika.muster@example.com", "passwort": "muster-passwort-2026" }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    let ml = i.post("/v1/queries/mandant.liste", Some(&t), None, json!({})).await.1;
    let m = ml["zeilen"][0]["mandant_id"].as_str().unwrap().to_string();
    let l = i.q(&t, &m, "bankumsatz.liste", json!({})).await;
    let offen: Vec<(String, String)> = l["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["zustand"] != "zugeordnet")
        .map(|z| {
            (
                z["verwendungszweck"].as_str().unwrap().into(),
                z["zustand"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        offen,
        [("Kontoführung Februar".to_string(), "rueckfrage".to_string())],
        "{l}"
    );
    let blatt = i
        .q(&t, &m, "konto.blatt", json!({ "konto": "1800", "bis": "2026-03-31" }))
        .await;
    assert_eq!(
        dec(&blatt["endsaldo"]),
        b("14907.00"),
        "statement 14,897.00 without the open fee of -10.00"
    );
    let tg = i
        .q(&t, &m, "konto.blatt", json!({ "konto": "1810", "bis": "2026-03-31" }))
        .await;
    assert_eq!(dec(&tg["endsaldo"]), b("5000.00"));
    let konten = i.q(&t, &m, "bankkonto.liste", json!({})).await;
    let k = konten["bankkonten"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["iban"] == iban(1))
        .unwrap()["bankkonto_id"]
        .as_str()
        .unwrap()
        .to_string();
    let p = i.q(&t, &m, "bankprofil.liste", json!({})).await;
    let profil = p.as_array().unwrap().last().unwrap()["profil_id"].clone();
    for name in [
        "2026-01.mt940.txt",
        "2026-01.csv",
        "2026-02.xml",
        "2026-02.csv",
        "2026-03.xml",
        "2026-03.mt940.txt",
    ] {
        let mut text = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/bank/muster-gmbh")
                .join(name),
        )
        .unwrap();
        for n in 1..=9 {
            text = text.replace(&format!("{{IBAN_{n}}}"), &iban(n));
        }
        let mut pl = json!({ "bankkonto_id": k, "inhalt": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, text) });
        if name.ends_with(".csv") {
            pl["profil_id"] = profil.clone();
        }
        let r = i.ok(&t, &m, "bankdatei.importieren", pl).await;
        assert_eq!(
            (r["zeilen_neu"].as_u64(), codes(&r)),
            (Some(0), vec!["zeilen_bekannt".to_string()]),
            "{name}: {r}"
        );
    }
    i.ende().await;
}

/// Audit: a change of the Besteuerungsart at a year end with a partial payment across it counts
/// each Rechnung once by the Besteuerungsart on its Leistungsdatum (§ 20 Satz 3 UStG, Abschnitt
/// 13.6 Abs. 3 UStAE); a returned payment of a Forderung whose payment made tax due under Ist
/// reduces the base in the period of the return (§ 17 Abs. 1 Satz 8 UStG, Abschnitt 17.1 Abs. 2
/// Satz 3 UStAE).
#[tokio::test(flavor = "multi_thread")]
async fn audit_year_end_partial_payment_and_return_under_ist() {
    let i = start("2027-02-20T09:00:00Z", mit_2027()).await;
    for (mail, vorher, nachher, dez, jan) in [
        ("sollist@example.com", "soll", "ist", "1000.00", "0"),
        ("istsoll@example.com", "ist", "soll", "0", "500.00"),
    ] {
        let (t, m) = i.mandant(mail, "juristische_person", vorher, false).await;
        i.ok(
            &t,
            &m,
            "stammdaten.ab_setzen",
            json!({ "gueltig_ab": "2027-01-01", "besteuerungsart": nachher }),
        )
        .await;
        let k = i.bankkonto(&t, &m).await;
        let (_, re) = i
            .erfassen(
                &t,
                &m,
                "RE-30",
                "2026-12-10",
                "erloes_inland_19",
                "1000.00",
                None,
                "noch_offen",
            )
            .await;
        let u = i
            .liefern(
                &t,
                &m,
                &k,
                &[
                    ("2026-12-20", "595.00", "Beispiel AG", "RE-30"),
                    ("2026-12-22", "-595.00", "Beispiel AG", "Ruecklastschrift RE-30"),
                    ("2027-01-15", "595.00", "Beispiel AG", "RE-30"),
                ],
            )
            .await;
        i.ok(
            &t,
            &m,
            "bankumsatz.zuordnen",
            json!({ "umsatz_id": u[0], "posten": [re["buchung_id"]] }),
        )
        .await;
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "bankumsatz.zuordnen",
                json!({ "umsatz_id": u[1], "posten": [re["buchung_id"]] }),
            )
            .await;
        if vorher == "ist" {
            assert_eq!(s, 200, "a returned payment reduces the base in its period: {r}");
            // A key without an entry in the Voranmeldung has no period to decide under Ist either.
            let bel = i.beleg(&t, &m, "Innenumsatz").await;
            let (s, r) = i
                .cmd(
                    &t,
                    &m,
                    "buchung.buchen",
                    json!({ "datum": "2026-12-05", "text": "Innenumsatz", "belege": [bel["beleg_id"]], "zeilen": [
                    { "konto": "1800", "seite": "soll", "betrag": "100.00" },
                    { "konto": "4100", "seite": "haben", "betrag": "100.00", "steuerschluessel": "NSTB_INLAND" } ] }),
                )
                .await;
            assert_eq!(s, 200, "{r}");
        } else {
            assert_eq!(s, 200, "{r}");
        }
        i.ok(
            &t,
            &m,
            "bankumsatz.zuordnen",
            json!({ "umsatz_id": u[2], "posten": [re["buchung_id"]] }),
        )
        .await;
        assert_eq!(
            dec(&i.kz(&t, &m, "ustva-2026-12", "81").await["exakt"]),
            b(dez),
            "{mail}"
        );
        assert_eq!(
            dec(&i.kz(&t, &m, "ustva-2027-01", "81").await["exakt"]),
            b(jan),
            "{mail}"
        );
    }
    i.ende().await;
}

/// Audit: the Gesamtumsatz counts Entgelte, net of the Umsatzsteuer (§ 19 Abs. 2, § 10 Abs. 1
/// Satz 2 UStG): 22,000.00 net (26,180.00 received) in a regularly taxed year stays under the
/// vorjahr limit. A capture paid before its Leistungsdatum warns `zahlung_vor_leistung`. After the
/// change by the limit, a payment of a Posten booked with KLEINUNTERNEHMER warns that it is taxable
/// (Abschnitt 19.7 Abs. 1 UStAE).
#[tokio::test(flavor = "multi_thread")]
async fn audit_gesamtumsatz_net_and_after_the_limit() {
    let i = start("2027-06-20T09:00:00Z", mit_2027()).await;
    let (t, m) = i
        .mandant("netto@example.com", "natuerliche_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "RE-40").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.erfassen",
            json!({ "beleg_id": bel["beleg_id"], "bezahlt": "bank", "belegdaten": {
                "belegart": "rechnung", "aussteller": "Muster e. K.", "belegdatum": "2026-07-01",
                "leistungsdatum": "2026-07-10", "rechnungsnummer": "RE-40",
                "zeilen": [{ "kategorie": "erloes_inland_19", "netto": "22000.00" }] } }),
        )
        .await;
    assert_eq!(codes(&r), ["zahlung_vor_leistung"], "{r}");
    i.ok(
        &t,
        &m,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2027-01-01", "kleinunternehmer": true }),
    )
    .await;
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({ "jahr": 2027 })).await;
    assert_eq!(dec(&st["vorjahr"]["betrag"]), b("22000.00"), "{st}");
    let (_, r) = i
        .erfassen(
            &t,
            &m,
            "RE-41",
            "2027-02-01",
            "erloes_kleinunternehmer",
            "95000.00",
            None,
            "bank",
        )
        .await;
    assert_eq!(codes(&r), ["kleinunternehmer_grenze_nah"], "no vorjahr Rückfrage: {r}");
    let (_, offen) = i
        .erfassen(
            &t,
            &m,
            "RE-42",
            "2027-02-10",
            "erloes_kleinunternehmer",
            "2000.00",
            None,
            "noch_offen",
        )
        .await;
    i.erfassen(
        &t,
        &m,
        "RE-43",
        "2027-03-11",
        "erloes_kleinunternehmer",
        "10000.00",
        None,
        "bank",
    )
    .await;
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({})).await;
    i.ok(
        &t,
        &m,
        "rueckfrage.beantworten",
        json!({ "rueckfrage_id": st["rueckfrage"]["rueckfrage_id"], "antwort": "regelbesteuerung" }),
    )
    .await;
    let z = i
        .ok(
            &t,
            &m,
            "zahlung.erfassen",
            json!({ "posten": [{ "posten_id": offen["buchung_id"] }], "datum": "2027-04-01", "weg": "bank" }),
        )
        .await;
    assert_eq!(codes(&z), ["kleinunternehmer_nachversteuerung"], "{z}");
    // Its Korrektur with the taxed key: performed in February, before the change, received in
    // April; its tax belongs to the period of the receipt (Abschnitt 19.7 Abs. 1 Satz 6 UStAE,
    // catalog ustva-ku-010).
    let g = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": offen["buchung_id"] }))
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.korrigieren",
            json!({ "buchung_id": offen["buchung_id"], "neu": { "erfassung": {
                "beleg_id": g["belege"][0]["beleg_id"], "bezahlt": "noch_offen", "belegdaten": {
                "belegart": "rechnung", "aussteller": "Aussteller RE-42", "belegdatum": "2027-02-10",
                "leistungsdatum": "2027-02-10", "rechnungsnummer": "RE-42", "rechnung_erhalten_am": "2027-02-10",
                "zeilen": [{ "kategorie": "erloes_inland_19", "netto": "2000.00", "steuersatz": "19" }] } } } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let neu = i
        .q(&t, &m, "buchung.lesen", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    let tage: Vec<&str> = neu["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|z| z["meldedatum"].as_str())
        .collect();
    assert!(!tage.is_empty() && tage.iter().all(|d| *d == "2027-04-01"), "{neu}");
    i.ende().await;
}

/// The Verzicht may start with the activity itself (Abschnitt 19.3 Abs. 1 Satz 5 Nr. 1 UStAE, kb
/// umsatzsteuer/kleinunternehmer-19-ustg.md); no change is recorded, so no Kennzahl 70.
#[tokio::test(flavor = "multi_thread")]
async fn verzicht_from_the_start_of_the_activity() {
    let i = start("2026-05-20T09:00:00Z", regeln(|_| {})).await;
    let (t, m) = i
        .mandant("gruender@example.com", "natuerliche_person", "soll", true)
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "stammdaten.ab_setzen",
            json!({ "gueltig_ab": "2026-03-02", "kleinunternehmer_verzicht": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ok(
        &t,
        &m,
        "stammdaten.ab_setzen",
        json!({ "gueltig_ab": "2026-03-02", "taetigkeit_beginn": true, "kleinunternehmer_verzicht": true }),
    )
    .await;
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({})).await;
    assert_eq!(st["kleinunternehmer"], false, "{st}");
    assert_eq!(st["wechsel"], Value::Null, "{st}");
    assert_eq!(
        st["verzicht"],
        json!({ "ab_jahr": 2026, "widerruf_ab_jahr": 2031 }),
        "{st}"
    );
    i.ende().await;
}

/// Onboarding sets the first status "from today": it applies from the Tätigkeitsbeginn in the
/// current year, else from 1 January of the current year (owner decision, ADR 0028).
#[tokio::test]
async fn the_first_status_applies_from_the_taetigkeitsbeginn() {
    let i = start("2026-03-20T09:00:00Z", regeln(|_| {})).await;
    for (email, beginn, vorher, ab) in [
        ("neu@example.com", "2026-02-01", "2026-01-31", "2026-02-10"),
        ("alt@example.com", "2024-05-01", "2025-12-31", "2026-01-01"),
    ] {
        let (t, m) = i.neu(email, "natuerliche_person").await;
        i.ok(
            &t,
            &m,
            "stammdaten.ab_setzen",
            json!({ "gueltig_ab": beginn, "taetigkeit_beginn": true }),
        )
        .await;
        i.ok(
            &t,
            &m,
            "stammdaten.ab_setzen",
            json!({ "gueltig_ab": "2026-03-20", "kleinunternehmer": true }),
        )
        .await;
        let am = |d: &str| i.q(&t, &m, "stammdaten.gueltig", json!({ "datum": d }));
        assert_eq!(am(ab).await["kleinunternehmer"], true, "{email}");
        assert_ne!(am(vorher).await["kleinunternehmer"], true, "{email}");
    }
    i.ende().await;
}

/// #141: unresolved Bankumsätze of a period are open items like open Vorgänge: the next step is
/// never plain "ready" and the Freigabe needs each one resolved or set aside with a reason, under
/// Soll (Rückfrage without Beleg) and under Ist (also an incoming payment without a link).
#[tokio::test(flavor = "multi_thread")]
async fn unresolved_bankumsaetze_need_a_reason_at_the_freigabe() {
    let i = start("2026-04-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let freigeben = |t: String, m: String, ohne: Value| {
        let i = &i;
        async move {
            let l = i
                .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
                .await;
            i.cmd(
                &t,
                &m,
                "meldung.freigeben",
                json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"],
                "werte": l["stand"]["werte"], "geprueft": true, "ohne_bankumsaetze": ohne }),
            )
            .await
        }
    };
    let (t, m) = i
        .mandant("soll141@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    i.liefern(
        &t,
        &m,
        &k,
        &[("2026-03-12", "-119.00", "Muster Software Ltd", "Abo März")],
    )
    .await;
    let l = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert_eq!(l["offene_bankumsaetze"].as_array().unwrap().len(), 1, "{l}");
    assert_eq!(l["naechster_schritt"]["code"], "bankumsaetze_klaeren", "{l}");
    assert!(
        l["hinweise"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "bankumsaetze_offen")
    );
    assert!(
        l["offene_vorgaenge"].as_array().unwrap().is_empty(),
        "counted once, by its Buchungstag"
    );
    assert_eq!(l["freigabe_fehlt"]["code"], "bankumsaetze_bestaetigen", "{l}");
    let (s, r) = freigeben(t.clone(), m.clone(), json!([])).await;
    assert_eq!(s, 409, "{r}");
    let u = l["offene_bankumsaetze"][0]["umsatz_id"].clone();
    let (s, r) = freigeben(
        t.clone(),
        m.clone(),
        json!([{ "umsatz_id": u, "grund": "Beleg folgt nach der Frist" }]),
    )
    .await;
    assert_eq!(s, 200, "{r}");

    let (t, m) = i
        .mandant("ist141@example.com", "juristische_person", "ist", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(&t, &m, &k, &[("2026-03-12", "500.00", "Muster Kunde", "Zahlung")])
        .await;
    let l = i
        .q(&t, &m, "meldung.lesen", json!({ "meldung": "ustva-2026-03" }))
        .await;
    assert_eq!(l["freigabe_fehlt"]["code"], "bankumsaetze_bestaetigen", "{l}");
    let (s, r) = freigeben(t.clone(), m.clone(), json!([{ "umsatz_id": u[0], "grund": " " }])).await;
    assert_eq!(s, 409, "a reason is required: {r}");
    let (s, r) = freigeben(
        t.clone(),
        m.clone(),
        json!([{ "umsatz_id": u[0], "grund": "Darlehen der Gesellschafterin" }]),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    i.ende().await;
}

/// Audit 2026-11-24: the excess of an overpayment on a line without own tax and with a Kennzahl
/// (here Kz 41) has no settled period; an answer to its Rückfrage is refused with a next step.
#[tokio::test(flavor = "multi_thread")]
async fn an_overpayment_answer_on_kz41_is_refused() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("ueber41@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let (s, re) = i
        .erfassen(
            &t,
            &m,
            "RE-41",
            "2026-01-12",
            "erloes_igl",
            "1000.00",
            None,
            "noch_offen",
        )
        .await;
    assert_eq!(s, 200, "{re}");
    let u = i
        .liefern(&t, &m, &k, &[("2026-02-10", "1010.00", "Muster SARL", "RE-41")])
        .await;
    i.ok(
        &t,
        &m,
        "bankumsatz.zuordnen",
        json!({ "umsatz_id": u[0], "posten": [re["buchung_id"]] }),
    )
    .await;
    let e = i.q(&t, &m, "eingang.liste", json!({})).await;
    let zeile = e["zeilen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["zustand"] == "rueckfrage")
        .unwrap()
        .clone();
    let v = i
        .q(&t, &m, "vorgang.lesen", json!({ "vorgang_id": zeile["vorgang_id"] }))
        .await;
    let rf = v["rueckfragen"][0]["rueckfrage_id"].clone();
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "rueckfrage.beantworten",
            json!({ "rueckfrage_id": rf, "antwort": "wird_erstattet" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Löse die Zuordnung"), "{r}");
    i.ende().await;
}

/// The end-to-end reference the payer gave finds the Posten before the reference text does: a
/// line whose text names no number is matched by it.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_to_end_reference_matches_before_the_reference_text() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("e2e@example.com", "juristische_person", "soll", false).await;
    let k = i.bankkonto(&t, &m).await;
    i.erfassen(
        &t,
        &m,
        "ER-300",
        "2026-02-02",
        "buerobedarf",
        "100.00",
        Some("19"),
        "noch_offen",
    )
    .await;
    let l = i.q(&t, &m, "bankkonto.liste", json!({})).await;
    let anfang = dec(&l["bankkonten"][0]["saldo"]["betrag"]);
    let r = i
        .ok(
            &t,
            &m,
            "bankumsaetze.einliefern",
            json!({ "bankkonto_id": k,
                "anfangssaldo": { "betrag": anfang.to_string(), "datum": "2026-02-10" },
                "endsaldo": { "betrag": (anfang - b("119.00")).to_string(), "datum": "2026-02-10" },
                "umsaetze": [{ "buchungstag": "2026-02-10", "betrag": "-119.00", "name": "Zahlungsdienst Muster", "verwendungszweck": "Sammelzahlung Februar", "ende_zu_ende_referenz": "ER-300" }] }),
        )
        .await;
    let a = i
        .q(&t, &m, "bankumsatz.lesen", json!({ "umsatz_id": r["umsatz_ids"][0] }))
        .await;
    let gruende: Vec<&str> = a["kandidaten"][0]["gruende"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["code"].as_str().unwrap())
        .collect();
    assert!(
        gruende.contains(&"ende_zu_ende") && !gruende.contains(&"rechnungsnummer"),
        "{a}"
    );
    assert_eq!(a["umsatz"]["ende_zu_ende_referenz"], "ER-300");
    i.ende().await;
}
