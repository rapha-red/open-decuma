//! Books 4 (#124), Ausgaben: one test per
//! acceptance criterion without a screen, against a local instance with the clock set; Bankumsätze
//! arrive through the API delivery (the file formats are tests/bank.rs). Amounts are round and
//! synthetic; the IBANs are built at runtime. Needs DECUMA_DEV_POSTGRES_URL.

use std::sync::Arc;

use decuma_core::{Betrag, SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};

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
    clock: Arc<SettableClock>,
    secrets: std::sync::Mutex<std::collections::HashMap<String, String>>,
    ablage_dir: std::path::PathBuf,
    db: DevDatabase,
    url: String,
    app: App,
    http: reqwest::Client,
}

async fn start(zeit: &str, dateien: Vec<decuma_regelwerk::Datei>) -> I {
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
        clock,
        secrets: Default::default(),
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
            "master_data.set_from",
            json!({ "valid_from": "2026-01-01", "besteuerungsart": besteuerung, "voranmeldungszeitraum": "monat", "kleinunternehmer": ku }),
        )
        .await;
        self.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
        (t, m)
    }
    /// A Mandant with a Steuernummer and no master data from a date yet.
    async fn neu(&self, email: &str, art: &str) -> (String, String) {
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
        let natuerlich = art == "natuerliche_person";
        let neu = if natuerlich {
            json!({ "display_name": "Muster e. K.", "mandantenart": art, "persons": [{ "first_name": "Erika", "last_name": "Muster" }] })
        } else {
            json!({ "display_name": "Muster GmbH", "mandantenart": art, "rechtsform": if art == "personengesellschaft" { "gbr" } else { "gmbh" } })
        };
        let (s, r) = self.post("/v1/commands/mandant.create", Some(&t), None, neu).await;
        assert_eq!(s, 200, "{r}");
        let m = r["mandant_id"].as_str().unwrap().to_string();
        if natuerlich {
            let person = r["persons"][0].clone();
            self.ok(
                &t,
                &m,
                "betrieb.create",
                json!({ "name": "Muster e. K.", "person_id": person, "taetigkeitsart": "gewerbebetrieb" }),
            )
            .await;
        }
        self.ok(
            &t,
            &m,
            "master_data.set",
            json!({ "steuernummer": "Muster-Steuernummer" }),
        )
        .await;
        (t, m)
    }
    async fn beleg(&self, t: &str, m: &str, text: &str) -> Value {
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
        self.ok(t, m, "beleg.deliver", json!({ "pages": [d["hash"]] })).await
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
        let mut zeile = json!({ "category": kat, "netto": netto });
        if let Some(s) = satz {
            zeile["steuersatz"] = json!(s);
        }
        self.cmd(
            t,
            m,
            "buchung.record",
            json!({ "beleg_id": bel["beleg_id"], "paid": bezahlt, "belegdaten": {
                "belegart": "rechnung", "issuer": format!("Aussteller {nr}"), "belegdatum": datum,
                "leistungsdatum": datum, "rechnungsnummer": nr, "rechnung_erhalten_am": datum,
                "rows": [zeile] } }),
        )
        .await
    }
    async fn bankkonto(&self, t: &str, m: &str) -> String {
        let r = self
            .ok(
                t,
                m,
                "bank_account.create",
                json!({ "name": "Geschäftskonto", "iban": iban(1), "opening_balance": "10000.00", "opened_on": "2026-01-01" }),
            )
            .await;
        r["bank_account_id"].as_str().unwrap().into()
    }
    /// Delivers lines (day, amount, name, reference) continuing the balance held; returns the ids.
    async fn liefern(&self, t: &str, m: &str, konto: &str, zeilen: &[(&str, &str, &str, &str)]) -> Vec<String> {
        let l = self.q(t, m, "bank_account.list", json!({})).await;
        let k = l["bank_accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["bank_account_id"] == konto)
            .unwrap()
            .clone();
        let anfang = dec(&k["saldo"]["amount"]);
        let ende = anfang + zeilen.iter().map(|z| b(z.1)).sum::<Betrag>();
        let r = self
            .ok(
                t,
                m,
                "bank_transaction.deliver",
                json!({ "bank_account_id": konto,
                "opening_balance": { "amount": anfang.to_string(), "date": zeilen[0].0 },
                "closing_balance": { "amount": ende.to_string(), "date": zeilen[zeilen.len() - 1].0 },
                "umsaetze": zeilen.iter().map(|z| json!({ "posting_date": z.0, "amount": z.1, "name": z.2, "remittance_info": z.3 })).collect::<Vec<_>>() }),
            )
            .await;
        r["bank_transaction_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect()
    }
    #[allow(dead_code)]
    async fn posten(&self, t: &str, m: &str, id: &Value) -> Value {
        self.q(t, m, "open_item.get", json!({ "open_item_id": id })).await
    }
    #[allow(dead_code)]
    async fn kz(&self, t: &str, m: &str, meldung: &str, k: &str) -> Value {
        let l = self.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
        l["kennzahlen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["schluessel"] == k)
            .unwrap()
            .clone()
    }
    /// Delivers the outbox (the Regel engine among its consumers) until nothing is due.
    async fn zustellen(&self) {
        let d = decuma_commands::outbox::Dispatcher::new(
            self.app.exec.pool.clone(),
            self.clock.clone(),
            decuma_arbeit::consumers(&self.app.exec),
        );
        for _ in 0..50 {
            if d.run_once().await.unwrap() == 0 {
                return;
            }
        }
        panic!("the outbox does not settle");
    }
    /// Moves the clock and signs in again (the session ended with the time).
    async fn uhr(&self, zeit: &str, email: &str) -> String {
        self.clock.set(zeit.parse().unwrap());
        let g = self.secrets.lock().unwrap().get(email).cloned().unwrap();
        let code = decuma_mandant::totp_code(&g, decuma_core::Clock::now(&*self.clock)).unwrap();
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
        .map(|w| w["code"].as_str().unwrap().to_string())
        .collect()
}

/// A capture in USD over REST: a Beleg of the Drittland supplier (§ 13b) for a performance in
/// October 2026 (expected value of catalog case op-waehrung-001), and one in September across the
/// month boundary, each at the BMF rate of its month; a Beleg of November has no rate yet: the
/// Vorgang waits with `kurs_fehlt`, `question.answer` is `conflict`, and the rate entered
/// by a person books it with `exchange_rate_manual`.
#[tokio::test(flavor = "multi_thread")]
async fn slow_foreign_currency_at_the_monthly_rate() {
    let i = start("2026-12-05T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("waehrung@example.org", "juristische_person", "soll", false)
        .await;
    let usd = |nr: &str, tag: &str| {
        json!({ "belegart": "rechnung", "issuer": format!("Muster Cloud Inc. {nr}"), "belegdatum": tag,
                "leistungsdatum": tag, "rechnungsnummer": nr, "currency": "USD",
                "rows": [{ "category": "software_drittland", "netto": "100.00" }] })
    };
    let mut netto = vec![];
    for (nr, tag) in [("US-1", "2026-10-15"), ("US-2", "2026-09-30")] {
        let bel = i.beleg(&t, &m, nr).await;
        let r = i
            .ok(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": usd(nr, tag) }),
            )
            .await;
        let bu = i
            .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
            .await;
        let basis = bu["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["role"] == "basis")
            .unwrap()
            .clone();
        netto.push(dec(&basis["amount"]));
        let v = i.q(&t, &m, "case.get", json!({ "case_id": r["case_id"] })).await;
        assert_eq!(v["umrechnung"]["currency"], "USD", "{v}");
        assert_eq!(v["umrechnung"]["quelle"], "regelwerk");
        let beleg = i.q(&t, &m, "beleg.get", json!({ "beleg_id": bel["beleg_id"] })).await;
        assert_eq!(
            beleg["belegdaten"]["felder"]["zeilen"][0]["netto"]["wert"], "100.00",
            "kept in USD"
        );
    }
    // 100.00 / 1.1202 and 100.00 / 1.1513 (BMF, October and September 2026).
    assert_eq!(netto, vec![b("89.27"), b("86.86")]);

    let bel = i.beleg(&t, &m, "US-3").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": usd("US-3", "2026-11-10") }),
        )
        .await;
    assert!(r["buchung_id"].is_null(), "{r}");
    let rf = r["question_id"].clone();
    let v = i.q(&t, &m, "case.get", json!({ "case_id": r["case_id"] })).await;
    assert_eq!(v["state"], "rueckfrage");
    assert_eq!(v["questions"][0]["kind"], "kurs_fehlt");
    // The Eingang lists the amount in its own currency, never as euro.
    let l = i.q(&t, &m, "inbox.list", json!({})).await;
    let z = l["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["case_id"] == r["case_id"])
        .cloned()
        .unwrap();
    assert_eq!(z["currency"], "USD", "{z}");
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": rf, "answer": "kurs_erfasst" }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");
    // German text in plain words, no Command name (UI check).
    assert!(
        e["next_step"]
            .as_str()
            .unwrap()
            .contains("Kurs der amtlichen Veröffentlichung"),
        "{e}"
    );
    // The Command for an agent, whatever the language of the text.
    assert_eq!(e["next_command"], "exchange_rate.record", "{e}");
    let k = i
        .ok(&t, &m, "exchange_rate.record", json!({ "currency": "USD", "month": "2026-11", "exchange_rate": "1.1000",
            "veroeffentlicht_am": "2026-12-01", "fundstelle": "BMF-Schreiben vom 1. Dezember 2026 (Muster)", "question_id": rf }))
        .await;
    assert!(k["buchung_id"].is_string(), "{k}");
    assert!(codes(&k).contains(&"exchange_rate_manual".to_string()), "{k}");
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": k["buchung_id"] }))
        .await;
    let basis = bu["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["role"] == "basis")
        .unwrap()
        .clone();
    assert_eq!(dec(&basis["amount"]), b("90.91"), "100.00 / 1.1000");
    i.ende().await;
}

/// Capture at a bank line when the Beleg in USD and the euro debited differ (#141): the Beleg is
/// booked at the monthly rate and the difference, without a question, to the Kursaufwand bei der
/// Zahlung (6881, kb umsatzsteuer/waehrungsumrechnung.md), so the tax stays as converted (catalog op-waehrung-002: 91.50 debited, 89.27 converted, difference 2.23); a debit
/// longer than an euro Posten takes `bankgebuehr`.
#[tokio::test(flavor = "multi_thread")]
async fn a_bank_line_in_another_amount_than_the_beleg() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("kursdifferenz@example.org", "juristische_person", "soll", false)
        .await;
    let konto = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-11-12", "-91.50", "Muster Cloud Inc.", "Card US-9"),
                ("2026-11-13", "-125.00", "Muster Büro GmbH", "RE-7"),
            ],
        )
        .await;
    let bel = i.beleg(&t, &m, "US-9").await;
    let erf = json!({ "beleg_id": bel["beleg_id"], "belegdaten": {
        "belegart": "rechnung", "issuer": "Muster Cloud Inc.", "belegdatum": "2026-10-15", "leistungsdatum": "2026-10-15",
        "rechnungsnummer": "US-9", "currency": "USD", "rows": [{ "category": "software_drittland", "netto": "100.00" }] } });
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[0], "erfassung": erf }),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    let z = |k: &str| {
        bu["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["konto"] == k)
            .map(|z| (z["side"].clone(), dec(&z["amount"])))
    };
    assert_eq!(z("6881"), Some((json!("debit"), b("2.23"))), "{bu}");
    assert_eq!(r["posten"][0]["remainder"], "0.00", "{r}");
    // A euro Posten of 120.00 paid with a debit of 125.00: the bank's fee.
    let (s, p) = i
        .erfassen(
            &t,
            &m,
            "RE-7",
            "2026-11-02",
            "buerobedarf",
            "100.84",
            Some("19"),
            "noch_offen",
        )
        .await;
    assert_eq!(s, 200, "{p}");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "posten": [p["buchung_id"]], "difference": "bankgebuehr" }),
        )
        .await;
    assert_eq!(r["posten"][0]["remainder"], "0.00", "{r}");
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "posten": [p["buchung_id"]], "difference": "kursdifferenz" }),
        )
        .await;
    assert!(s >= 400, "{e}");
    i.ende().await;
}

/// Skonto on both sides (catalog op-skonto-001 and op-skonto-002, moved to 2026): a payment by
/// hand inside the terms books the Skonto with the correction of the Umsatzsteuer in the month of
/// payment (Kz 81 minus 200.00, tax minus 38.00); a debit at the Abgleich inside the terms reduces
/// the Vorsteuer by 5.70; the same difference after the period warns
/// `cash_discount_outside_frist`, is refused as Skonto, and leaves the rest open.
#[tokio::test(flavor = "multi_thread")]
async fn slow_skonto_on_both_sides() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("skonto@example.org", "juristische_person", "soll", false)
        .await;
    let erfasse = |nr: &'static str, tag: &'static str, kat: &'static str, netto: &'static str, tage: i64| {
        json!({ "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": format!("Muster Partner {nr}"), "belegdatum": tag, "leistungsdatum": tag,
            "rechnungsnummer": nr, "rechnung_erhalten_am": tag, "skonto": { "percent": if kat.starts_with("erloes") { "2" } else { "3" }, "tage": tage },
            "rows": [{ "category": kat, "netto": netto, "steuersatz": "19" }] } })
    };
    let mut ids = vec![];
    for (nr, tag, kat, netto) in [
        ("RE-1", "2026-09-24", "erloes_inland_19", "10000.00"),
        ("ER-1", "2026-10-10", "buerobedarf", "1000.00"),
        ("RE-2", "2026-09-01", "erloes_inland_19", "10000.00"),
    ] {
        let bel = i.beleg(&t, &m, nr).await;
        let mut e = erfasse(nr, tag, kat, netto, 10);
        e["beleg_id"] = bel["beleg_id"].clone();
        let r = i.ok(&t, &m, "buchung.record", e).await;
        ids.push(r["buchung_id"].clone());
    }
    let r = i
        .ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": ids[0], "amount": "11662.00" }], "date": "2026-10-03", "weg": "bank", "difference": "skonto" }))
        .await;
    assert_eq!(r["posten"][0]["remainder"], "0.00", "{r}");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-10", "81").await["exakt"]), b("-200.00"));
    assert_eq!(
        dec(&i.kz(&t, &m, "ustva-2026-09", "81").await["exakt"]),
        b("20000.00"),
        "the Rechnung's month is untouched"
    );
    let konto = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-10-17", "-1154.30", "Muster Partner ER-1", "ER-1"),
                ("2026-10-20", "11662.00", "Muster Partner RE-2", "RE-2"),
            ],
        )
        .await;
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[0], "posten": [ids[1]], "difference": "skonto" }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-10", "66").await["exakt"]), b("184.30"));
    // RE-2 is paid on day 49: after the period.
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "posten": [ids[2]], "difference": "skonto" }),
        )
        .await;
    assert_eq!(s, 422, "{e}");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "posten": [ids[2]] }),
        )
        .await;
    assert!(codes(&r).contains(&"cash_discount_outside_frist".to_string()), "{r}");
    assert_eq!(r["posten"][0]["remainder"], "238.00", "{r}");
    i.ende().await;
}

/// Forderungsausfall (catalog op-ausfall-001 and op-ausfall-002, moved to 2026): without a
/// Begründung it is refused; with one the Posten reads `ausgebucht` and the Umsatzsteuer is
/// corrected in the month of the insolvency (Kz 81 minus 1000.00); a quota paid later posts the
/// reversal in its own month (Kz 81 plus 100.00) and the Posten stays written off.
#[tokio::test(flavor = "multi_thread")]
async fn slow_forderungsausfall_and_a_later_quota() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("ausfall@example.org", "juristische_person", "soll", false)
        .await;
    let (_, r) = i
        .erfassen(
            &t,
            &m,
            "RE-100",
            "2026-06-15",
            "erloes_inland_19",
            "1000.00",
            None,
            "noch_offen",
        )
        .await;
    let posten = r["buchung_id"].clone();
    let p = json!({ "open_item_id": posten, "date": "2026-09-12", "reason": "insolvenz" });
    let (s, e) = i.cmd(&t, &m, "receivable.write_off", p.clone()).await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    let r = i
        .http
        .post(format!("{}/v1/commands/receivable.write_off", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .json(&json!({ "payload": p, "rationale": "Insolvenzverfahren eröffnet (Muster-Beschluss)" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200, "{}", r.text().await.unwrap());
    let op = i.posten(&t, &m, &posten).await;
    assert_eq!(
        (op["state"].as_str(), op["remainder"].as_str()),
        (Some("ausgebucht"), Some("0.00")),
        "{op}"
    );
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-09", "81").await["exakt"]), b("-1000.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "81").await["exakt"]), b("1000.00"));
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": posten, "amount": "119.00" }], "date": "2026-11-10", "weg": "bank" }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-11", "81").await["exakt"]), b("100.00"));
    assert_eq!(i.posten(&t, &m, &posten).await["state"], "ausgebucht");
    // Kennzahl 50 repeats the reduction as a positive amount, only in the month of the write-off.
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-09", "50").await["gemeldet"]), b("1000"));
    assert!(
        kz_leer(&i, &t, &m, "ustva-2026-11", "50").await,
        "none at the later quota"
    );
    // A key this product does not correct is refused with a next step in plain words, no field name.
    let (_, r) = i
        .erfassen(
            &t,
            &m,
            "RE-101",
            "2026-06-15",
            "erloes_eu_unternehmer",
            "500.00",
            None,
            "noch_offen",
        )
        .await;
    let r = i
        .http
        .post(format!("{}/v1/commands/receivable.write_off", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .header("accept-language", "de")
        .json(&json!({ "payload": { "open_item_id": r["buchung_id"], "date": "2026-09-12", "reason": "insolvenz" }, "rationale": "Insolvenz" }))
        .send()
        .await
        .unwrap();
    let e: Value = r.json().await.unwrap();
    assert_eq!(
        e["next_step"].as_str(),
        Some(
            "Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Der offene Betrag bleibt stehen; eine Zahlung erfasst du ohne Abzug."
        ),
        "{e}"
    );
    i.ende().await;
}

async fn kz_leer(i: &I, t: &str, m: &str, meldung: &str, k: &str) -> bool {
    let l = i.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
    l["kennzahlen"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["schluessel"] == k)
        .is_none_or(|w| dec(&w["gemeldet"]).is_zero())
}

/// Insolvency events and the debtor's side (catalog op-ausfall-006, ustva-kor-uneinbringlich-003):
/// a provisional administrator writes off only with a power of Abschnitt 17.1 Abs. 12, 13 UStAE
/// (Kz 81 minus, Kz 50 in its month); the debtor's reasoned decision reduces Kz 66 and fills Kz 37,
/// the debt stays open, and a later payment deducts the Vorsteuer of its share again without Kz 37.
#[tokio::test(flavor = "multi_thread")]
async fn slow_uneinbringlichkeit_verwalter_und_schuldner() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("schuldner@example.org", "juristische_person", "soll", false)
        .await;
    let mut ids = vec![];
    for (nr, kat) in [("RE-200", "erloes_inland_19"), ("ER-300", "buerobedarf")] {
        let (_, r) = i
            .erfassen(&t, &m, nr, "2026-01-12", kat, "1000.00", Some("19"), "noch_offen")
            .await;
        ids.push(r["buchung_id"].clone());
    }
    let mit = |name: &str, p: Value| {
        let (http, url) = (i.http.clone(), format!("{}/v1/commands/{name}", i.url));
        let (t, m) = (t.clone(), m.clone());
        async move {
            let r = http
                .post(url)
                .bearer_auth(t)
                .header("decuma-mandant", m)
                .json(&json!({ "payload": p, "rationale": "Beschluss des Insolvenzgerichts / Entscheidung" }))
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let (s, _) = mit(
        "receivable.write_off",
        json!({ "open_item_id": ids[0], "date": "2026-02-10", "reason": "vorlaeufiger_verwalter" }),
    )
    .await;
    assert_eq!(s, 422, "a provisional administrator without a power");
    let (s, r) = mit("receivable.write_off", json!({ "open_item_id": ids[0], "date": "2026-02-10", "reason": "vorlaeufiger_verwalter", "befugnis": "zustimmungsvorbehalt" })).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-02", "81").await["exakt"]), b("-1000.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-02", "50").await["gemeldet"]), b("1000"));
    let (s, r) = mit(
        "payable.write_off",
        json!({ "open_item_id": ids[1], "date": "2026-06-15" }),
    )
    .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "66").await["exakt"]), b("-190.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "37").await["gemeldet"]), b("190.00"));
    assert_eq!(
        i.posten(&t, &m, &ids[1]).await["remainder"],
        "1190.00",
        "the debt stays"
    );
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": ids[1], "amount": "119.00" }], "date": "2026-10-20", "weg": "bank" }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-10", "66").await["exakt"]), b("19.00"));
    assert!(
        kz_leer(&i, &t, &m, "ustva-2026-10", "37").await,
        "no Kz 37 at the later payment"
    );
    i.ende().await;
}

/// The Kategorie version follows the Leistungsdatum, the Belegdatum only without one: a restaurant
/// meal of 30.12.2025 on a Bon of 02.01.2026 with 7 percent is asked about like any 2025 meal (rule
/// data kategorie ausgaben 2025, `rueckfrage_je_satz`; catalog ustva-2025-003), not booked at 7.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_kategorie_version_follows_the_leistungsdatum() {
    let i = start("2026-01-05T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("kategorie-tag@example.org", "juristische_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "BW-2025").await;
    let (s, r) = i
        .cmd(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "bank",
            "bewirtung": { "occasion": "Jahresabschlussessen", "participants": ["Erika Muster", "Max Beispiel"] },
            "belegdaten": { "belegart": "kleinbetragsrechnung", "issuer": "Muster Gasthaus", "issuer_postal_address": "Marktplatz 1, 12345 Musterstadt",
            "leistung": "Speisen laut Bon", "belegdatum": "2026-01-02", "leistungsdatum": "2025-12-30", "rechnung_erhalten_am": "2026-01-02",
            "rows": [{ "category": "bewirtung", "netto": "80.00", "steuersatz": "7" }] } }))
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(
        r["detail"].as_str().is_some_and(|d| d.contains("vor dem 01.01.2026")),
        "{r}"
    );
    i.ende().await;
}

/// Bewirtung (kb umsatzsteuer/bewirtung-und-gemischt-genutzte-kosten.md, § 4 Abs. 5 Satz 1 Nr. 2
/// EStG, § 15 Abs. 1a Satz 2 UStG): without occasion and participants nothing is booked; with
/// them each net amount splits 70 / 30 onto 6640 and 6644 and the Vorsteuer stays in full (food at
/// 7 percent, drinks at 19 percent: Kz 66 = 5.60 + 3.80). A Vorsteuer capture with invoice data
/// that lack a mandatory datum warns `invoice_detail_missing` naming it (catalog re-eingang-002).
#[tokio::test(flavor = "multi_thread")]
async fn slow_bewirtung_and_the_invoice_check() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("bewirtung@example.org", "juristische_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "BW-1").await;
    let mut e = json!({ "beleg_id": bel["beleg_id"], "paid": "bank", "belegdaten": {
        "belegart": "kleinbetragsrechnung", "issuer": "Muster Gasthaus", "issuer_postal_address": "Marktplatz 1, 12345 Musterstadt",
        "leistung": "Speisen und Getränke laut Bon", "belegdatum": "2026-10-08", "leistungsdatum": "2026-10-08", "rechnung_erhalten_am": "2026-10-08",
        "rows": [{ "category": "bewirtung", "netto": "80.00", "steuersatz": "7" }, { "category": "bewirtung", "netto": "20.00", "steuersatz": "19" }] } });
    let (s, r) = i.cmd(&t, &m, "buchung.record", e.clone()).await;
    assert_eq!(s, 422, "{r}");
    e["bewirtung"] = json!({ "occasion": "Projektbesprechung", "participants": ["Erika Muster", "Max Beispiel"] });
    let r = i.ok(&t, &m, "buchung.record", e).await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    let summe = |k: &str| -> Betrag {
        bu["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["konto"] == k)
            .map(|z| dec(&z["amount"]))
            .sum()
    };
    assert_eq!((summe("6640"), summe("6644")), (b("70.00"), b("30.00")), "{bu}");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-10", "66").await["exakt"]), b("9.40"));
    let bel = i.beleg(&t, &m, "ER-9").await;
    let r = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "kleinbetragsrechnung", "issuer": "Muster Technik GmbH", "issuer_postal_address": "Musterweg 1, 12345 Musterstadt",
            "issuer_steuernummer": "Muster-Steuernummer", "leistung": "1 Notebook", "rechnungsnummer": "R-9",
            "belegdatum": "2026-10-01", "leistungsdatum": "2026-10-01", "rechnung_erhalten_am": "2026-10-01",
            "rows": [{ "category": "buerobedarf", "netto": "1200.00", "steuersatz": "19", "steuer": "228.00" }] } }))
        .await;
    let w = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "invoice_detail_missing")
        .cloned();
    assert!(
        w.is_some_and(|w| w["text"].as_str().unwrap().contains("Leistungsempfänger")),
        "{r}"
    );
    // Marked as a small-amount invoice, but above 250 euro: the full requirements apply.
    assert!(
        r["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "small_amount_exceeded"),
        "{r}"
    );
    let p = i
        .q(&t, &m, "invoice_check.get", json!({ "beleg_id": bel["beleg_id"] }))
        .await;
    assert_eq!(p["kleinbetrag"], false, "{p}");
    // re-eingang-026: the limit of the supply's day; 250 euro for a supply of 2024 too.
    let alt = i.beleg(&t, &m, "BON-2024").await;
    i.ok(&t, &m, "beleg_data.correct", json!({ "beleg_id": alt["beleg_id"], "belegdaten": {
        "belegart": "kleinbetragsrechnung", "issuer": "Muster Markt", "issuer_postal_address": "Marktplatz 1, 12345 Musterstadt",
        "leistung": "Büromaterial", "belegdatum": "2024-05-10", "leistungsdatum": "2024-05-10",
        "rows": [{ "category": "buerobedarf", "brutto": "250.00", "steuersatz": "19" }] } }))
        .await;
    let p = i
        .q(&t, &m, "invoice_check.get", json!({ "beleg_id": alt["beleg_id"] }))
        .await;
    assert_eq!(p["kleinbetrag"], true, "{p}");
    // Captured with net and rate only: the list shows the gross of the Posten, the Beleg is above
    // the limit (240.00 at 19 Prozent is 285.60) and shows no tax amount; under § 13b UStG the net
    // amount is the gross.
    for (nr, issuer, rows) in [
        (
            "ER-10",
            "Muster Netto GmbH",
            json!({ "category": "buerobedarf", "netto": "240.00", "steuersatz": "19" }),
        ),
        (
            "ER-11",
            "Muster Cloud SARL",
            json!({ "category": "software_eu", "netto": "240.00", "steuersatz": "19" }),
        ),
    ] {
        let x = i.beleg(&t, &m, nr).await;
        i.ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": x["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": issuer, "issuer_postal_address": "Musterweg 1, 12345 Musterstadt",
            "leistung": "Ware", "rechnungsnummer": nr, "belegdatum": "2026-10-01", "leistungsdatum": "2026-10-01",
            "rechnung_erhalten_am": "2026-10-01", "rows": [rows] } }),
        )
        .await;
        let p = i
            .q(&t, &m, "invoice_check.get", json!({ "beleg_id": x["beleg_id"] }))
            .await;
        // § 33 UStDV does not apply where the recipient owes the tax (§ 33 Satz 3 UStDV): only the
        // gross of ER-11 is checked here (the list below).
        if nr == "ER-10" {
            assert_eq!(p["kleinbetrag"], false, "{p}");
        }
    }
    // The section Ausgaben lists both invoices with payment state and check.
    let l = i
        .q(&t, &m, "incoming_invoice.list", json!({ "sorting": "belegdatum" }))
        .await;
    let zeile = |nr: &str| {
        l["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["supplier"].as_str().unwrap_or_default().contains(nr))
            .cloned()
    };
    for (issuer, brutto) in [("Netto", "285.60"), ("Cloud", "240.00")] {
        let z = zeile(issuer).expect("listed");
        assert_eq!((dec(&z["brutto"]), dec(&z["remainder"])), (b(brutto), b(brutto)), "{z}");
    }
    let er = zeile("Technik").expect("ER-9 listed");
    assert_eq!(
        (er["payment"].as_str(), er["check"].as_str()),
        (Some("offen"), Some("fehlgeschlagen")),
        "{l}"
    );
    i.ende().await;
}

/// Kassenbuch (D-279, kb buchfuehrung/kassenbuch-und-bargeld.md, "Folgen für die Software"):
/// "bar" without a Kasse is refused; with one each entry is numbered without gaps with a running
/// balance; an entry that would bring a day below zero is `conflict`, also when it is a late entry
/// before a later outflow; the application role cannot update an entry; the balance of the Kasse
/// Konto equals the running balance; a Storno entry reverses an entry; a Kassensturz books the
/// difference with an Eigenbeleg; a GmbH has no Privatentnahme; the new tables are exported.
#[tokio::test(flavor = "multi_thread")]
async fn slow_kassenbuch() {
    let i = start("2026-10-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("kasse@example.org", "natuerliche_person", "soll", false)
        .await;
    let bon = |nr: &str, tag: &str, brutto: &str| {
        json!({ "eigenbeleg": { "rationale": format!("Quittung {nr} verloren"), "empfaenger": "Postfiliale", "zweck": "Briefmarken" },
                "belegdaten": { "belegdatum": tag, "rows": [{ "category": "ohne_steuerausweis", "brutto": brutto }] } })
    };
    let mut e = bon("K-1", "2026-10-05", "17.00");
    e["paid"] = json!("bar");
    let (s, r) = i.cmd(&t, &m, "buchung.record", e).await;
    assert!(
        s == 422 && r["next_step"].as_str().unwrap().contains("Lege eine Kasse"),
        "{r}"
    );
    let k = i
        .ok(
            &t,
            &m,
            "cash_box.create",
            json!({ "name": "Ladenkasse", "anfangsbestand": "50.00", "opened_on": "2026-10-01" }),
        )
        .await;
    let kasse = k["kasse_id"].clone();
    let eb = json!({ "rationale": "Einlage aus privatem Geld", "empfaenger": "Kasse", "zweck": "Wechselgeld" });
    i.ok(&t, &m, "cash_book.enter", json!({ "kasse_id": kasse, "kind": "privateinlage", "date": "2026-10-02", "amount": "200.00", "eigenbeleg": eb })).await;
    i.ok(&t, &m, "cash_book.enter", json!({ "kasse_id": kasse, "kind": "betriebsausgabe", "date": "2026-10-05", "erfassung": bon("K-2", "2026-10-05", "17.00") })).await;
    let r = i.ok(&t, &m, "cash_book.enter", json!({ "kasse_id": kasse, "kind": "geldtransit", "date": "2026-10-15", "amount": "230.00", "zur_bank": true, "eigenbeleg": eb })).await;
    assert_eq!(r["bestand"], "3.00", "{r}");
    // A late entry on 2026-10-04 that takes 20.00 leaves 10-04 at 230.00 but brings 10-15 below zero.
    let (s, r) = i
        .cmd(&t, &m, "cash_book.enter", json!({ "kasse_id": kasse, "kind": "betriebsausgabe", "date": "2026-10-04", "erfassung": bon("K-3", "2026-10-04", "20.00") }))
        .await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    let buch = i.q(&t, &m, "cash_book.get", json!({ "kasse_id": kasse })).await;
    let nr: Vec<i64> = buch["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["number"].as_i64().unwrap())
        .collect();
    assert_eq!(nr, [1, 2, 3], "gapless, the refused entry left nothing");
    assert_eq!(buch["endbestand"], "3.00");
    let blatt = i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": "1600" })).await;
    assert_eq!(
        dec(&blatt["closing_balance"]) + b("50.00"),
        b("3.00"),
        "the Kasse Konto plus the fixed opening balance (no Buchung, as for a Bankkonto) equals the running balance"
    );
    let erste = buch["entries"][1]["eintrag_id"].as_str().unwrap().to_string();
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.app)
        .await
        .unwrap();
    let mandant: decuma_core::Uuid = m.parse().unwrap();
    sqlx::query("select set_config('decuma.mandant_id', $1, false)")
        .bind(mandant.to_string())
        .execute(&mut db)
        .await
        .unwrap();
    let u = sqlx::query("update kassenbuch_eintrag set betrag = 1 where id = $1::uuid")
        .bind(&erste)
        .execute(&mut db)
        .await;
    assert!(u.is_err(), "the application role cannot change an entry");
    let r = i.ok(&t, &m, "cash_book.storno", json!({ "eintrag_id": erste })).await;
    assert_eq!(r["bestand"], "20.00", "{r}");
    let r = i
        .ok(
            &t,
            &m,
            "cash_count.record",
            json!({ "kasse_id": kasse, "date": "2026-10-20", "gezaehlt": "19.50", "buchen": true }),
        )
        .await;
    assert_eq!(
        (r["difference"].as_str(), r["eintrag"]["bestand"].as_str()),
        (Some("-0.50"), Some("19.50")),
        "{r}"
    );
    let tabellen = decuma_server::export::tabellen(&mut db).await.unwrap();
    for n in [
        "kasse",
        "kassenbuch_eintrag",
        "kurs_eingabe",
        "umrechnung",
        "forderungsausfall",
    ] {
        assert!(tabellen.iter().any(|x| x == n), "{n} is exported");
    }
    let (t2, m2) = i
        .mandant("kasse-gmbh@example.org", "juristische_person", "soll", false)
        .await;
    let k2 = i
        .ok(
            &t2,
            &m2,
            "cash_box.create",
            json!({ "name": "Kasse", "anfangsbestand": "100.00", "opened_on": "2026-10-01" }),
        )
        .await;
    let (s, _) = i
        .cmd(&t2, &m2, "cash_book.enter", json!({ "kasse_id": k2["kasse_id"], "kind": "privatentnahme", "date": "2026-10-02", "amount": "10.00", "eigenbeleg": eb }))
        .await;
    assert_eq!(s, 422);
    i.ende().await;
}

/// "Wie bezahlt? privat ausgelegt" (kb buchfuehrung/zahlungsstand-eines-belegs.md, catalog
/// op-zahlstand-003 and -007): for a GmbH the refund is owed to the Gesellschafter (3510), for an
/// Einzelunternehmen it is a Privateinlage (2181); the Vorsteuer of a Kleinbetragsrechnung stays.
#[tokio::test(flavor = "multi_thread")]
async fn slow_wie_bezahlt_privat_ausgelegt() {
    let i = start("2027-01-12T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    for (email, art, konto) in [
        ("auslage-gmbh@example.org", "juristische_person", "3510"),
        ("auslage-ek@example.org", "natuerliche_person", "2181"),
    ] {
        let (t, m) = i.mandant(email, art, "soll", false).await;
        let bel = i.beleg(&t, &m, email).await;
        let r = i
            .ok(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": bel["beleg_id"], "paid": "privat_ausgelegt", "belegdaten": {
                "belegart": "kleinbetragsrechnung", "issuer": "Muster Schreibwaren", "belegdatum": "2026-12-12",
                "leistungsdatum": "2026-12-12", "rechnung_erhalten_am": "2026-12-12",
                "rows": [{ "category": "buerobedarf", "brutto": "23.80", "steuersatz": "19" }] } }),
            )
            .await;
        let bu = i
            .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
            .await;
        let z = |k: &str| {
            bu["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|z| z["konto"] == k)
                .map(|z| dec(&z["amount"]))
        };
        assert_eq!(
            (z(konto), z("1406")),
            (Some(b("23.80")), Some(b("3.80"))),
            "{art}: {bu}"
        );
    }
    i.ende().await;
}

/// Anzahlung under Sollversteuerung (catalog ustva-soll-anzahlung-001): 2,380.00 received in March
/// before the performance in May counts in March (Kz 81 2,000.00) and is taken off in May, which
/// keeps the rest (4,000.00); the payment after the performance adds nothing.
#[tokio::test(flavor = "multi_thread")]
async fn slow_anzahlung_under_soll() {
    let i = start("2026-06-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("anzahlung@example.org", "juristische_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "RE-2026-0020").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster GmbH", "belegdatum": "2026-05-29", "leistungsdatum": "2026-05-22",
            "rechnungsnummer": "RE-2026-0020", "rows": [{ "category": "erloes_inland_19", "netto": "6000.00" }] } }),
        )
        .await;
    let posten = r["buchung_id"].clone();
    let z = i
        .ok(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": posten, "amount": "2380.00" }], "date": "2026-03-23", "weg": "bank" }),
        )
        .await;
    assert!(codes(&z).contains(&"payment_before_supply".to_string()), "{z}");
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": posten }], "date": "2026-06-15", "weg": "bank" }),
    )
    .await;
    let kz = |x: Value| dec(&x["exakt"]);
    assert_eq!(kz(i.kz(&t, &m, "ustva-2026-03", "81").await), b("2000.00"));
    assert_eq!(kz(i.kz(&t, &m, "ustva-2026-05", "81").await), b("4000.00"));
    assert_eq!(kz(i.kz(&t, &m, "ustva-2026-06", "81").await), b("0"));
    i.ende().await;
}

/// Rest erlassen (verdict 5b and its follow-up; catalog op-ausgleich-018 to -020): the Abgleich
/// offers the waiver only up to the Kleindifferenz parameter and clears nothing by itself;
/// open_item.write_off_remainder needs a Begründung, books the change of the base in the period of its own
/// day (a later one than the payment), split over the rates of a two-rate Rechnung; the supplier's
/// waiver needs the person's confirmation; a day in a filed period is refused.
#[tokio::test(flavor = "multi_thread")]
async fn slow_rest_erlassen() {
    let i = start("2026-12-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("erlass@example.org", "juristische_person", "soll", false)
        .await;
    let mut ids = vec![];
    for (nr, kat) in [
        ("RE-7", "erloes_inland_19"),
        ("RE-8", "erloes_inland_19"),
        ("ER-31", "buerobedarf"),
    ] {
        let (s, r) = i
            .erfassen(&t, &m, nr, "2026-10-01", kat, "1000.00", Some("19"), "noch_offen")
            .await;
        assert_eq!(s, 200, "{r}");
        ids.push(r["buchung_id"].clone());
    }
    let bel = i.beleg(&t, &m, "RE-9").await;
    let r = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Aussteller RE-9", "belegdatum": "2026-10-01", "leistungsdatum": "2026-10-01",
            "rechnungsnummer": "RE-9", "rows": [{ "category": "erloes_inland_19", "netto": "100.00", "steuersatz": "19" },
            { "category": "erloes_inland_7", "netto": "100.00", "steuersatz": "7" }] } }))
        .await;
    ids.push(r["buchung_id"].clone());
    let konto = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-11-02", "1188.81", "Beispiel AG", "RE-7"),
                ("2026-11-02", "1184.05", "Beispiel AG", "RE-8"),
            ],
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[0], "posten": [ids[0]] }),
        )
        .await;
    assert_eq!(r["posten"][0]["remainder"], "1.19", "never cleared by itself: {r}");
    assert!(r.to_string().contains("Rest erlassen"), "offered: {r}");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "posten": [ids[1]] }),
        )
        .await;
    assert!(
        !r.to_string().contains("open_item.write_off_remainder"),
        "above the parameter no offer: {r}"
    );
    for (id, betrag) in [(&ids[2], "1188.81"), (&ids[3], "220.00")] {
        i.ok(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": id, "amount": betrag }], "date": "2026-11-02", "weg": "bank" }),
        )
        .await;
    }
    let erlass = |id: &Value, datum: &str, verzicht: bool| {
        let (http, url) = (
            i.http.clone(),
            format!("{}/v1/commands/open_item.write_off_remainder", i.url),
        );
        let (t, m) = (t.clone(), m.clone());
        let p = json!({ "open_item_id": id, "date": datum, "lieferant_verzichtet": verzicht });
        async move {
            let r = http
                .post(url)
                .bearer_auth(t)
                .header("decuma-mandant", m)
                .json(&json!({ "payload": p, "rationale": "Verzicht vereinbart" }))
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "open_item.write_off_remainder",
            json!({ "open_item_id": ids[0], "date": "2026-12-05" }),
        )
        .await;
    assert_eq!(s, 422, "without a Begründung");
    assert_eq!(
        erlass(&ids[2], "2026-12-05", false).await.0,
        422,
        "supplier's waiver not confirmed"
    );
    for (id, verzicht) in [(&ids[0], false), (&ids[2], true), (&ids[3], false)] {
        let (s, r) = erlass(id, "2026-12-05", verzicht).await;
        assert_eq!(s, 200, "{r}");
    }
    assert_eq!(i.posten(&t, &m, &ids[0]).await["remainder"], "0.00");
    // December, the day of the waiver: RE-7 1.00 and RE-9 2.66 (19 %), RE-9 2.65 (7 %), ER-31 0.19.
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-12", "81").await["exakt"]), b("-3.66"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-12", "86").await["exakt"]), b("-2.65"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-12", "66").await["exakt"]), b("-0.19"));
    // A day in a filed period is refused.
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-11" })).await;
    i.ok(
        &t,
        &m,
        "filing.release",
        json!({ "meldung": "ustva-2026-11", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true }),
    )
    .await;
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
        json!({ "meldung": "ustva-2026-11", "transferticket": "et-nov" }),
    )
    .await;
    let (s, e) = erlass(&ids[1], "2026-11-20", false).await;
    assert!(s == 409 && e["next_step"].is_string(), "{s} {e}");
    i.ende().await;
}

/// Wrong recipient (verdict 7a; catalog re-eingang-017 and -018): an invoice with Vorsteuer that
/// names another person is not booked until the person answers the Rückfrage (an inaccurate name
/// or address of the Mandant is booked with the warning `recipient_inexact`); "we are meant" books
/// Kz 66, "for us, made out to someone else" books the gross expense without Vorsteuer, "not for
/// us" closes the Vorgang without a Buchung. The Mandant's own name asks nothing.
#[tokio::test(flavor = "multi_thread")]
async fn slow_wrong_recipient_rueckfrage() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("empfaenger@example.org", "juristische_person", "soll", false)
        .await;
    let erfasse = |nr: &str, empfaenger: &str, beleg: &Value| {
        json!({ "beleg_id": beleg["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": format!("Muster Lieferant {nr}"), "belegdatum": "2026-10-10",
            "leistungsdatum": "2026-10-05", "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-10-10",
            "empfaenger": empfaenger, "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }] } })
    };
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "street": "Musterstraße 1", "postal_code": "12345", "city": "Musterstadt" }),
    )
    .await;
    let bel = i.beleg(&t, &m, "ER-0").await;
    let r = i
        .ok(&t, &m, "buchung.record", erfasse("ER-0", "muster gmbh", &bel))
        .await;
    assert!(
        r["buchung_id"].is_string() && !codes(&r).contains(&"recipient_inexact".to_string()),
        "own name: booked at once {r}"
    );
    // Inaccurate address or shortened name that still names the Mandant: booked, with a warning.
    for (nr, name, anschrift) in [
        ("ER-A", "Muster GmbH", "Musterstrasse 1, 12345 Musterstadt"),
        ("ER-B", "Muster", "Musterstraße 1, 12345 Musterstadt"),
    ] {
        let bel = i.beleg(&t, &m, nr).await;
        let mut p = erfasse(nr, name, &bel);
        p["belegdaten"]["recipient_postal_address"] = json!(anschrift);
        let r = i.ok(&t, &m, "buchung.record", p).await;
        assert!(
            r["buchung_id"].is_string() && codes(&r).contains(&"recipient_inexact".to_string()),
            "{nr}: {r}"
        );
    }
    for (nr, antwort) in [
        ("ER-1", "wir_sind_gemeint"),
        ("ER-2", "fuer_uns_anderer_empfaenger"),
        ("ER-3", "nicht_fuer_uns"),
    ] {
        let bel = i.beleg(&t, &m, nr).await;
        let r = i
            .ok(&t, &m, "buchung.record", erfasse(nr, "Erika Beispiel", &bel))
            .await;
        assert!(r["buchung_id"].is_null() && r["question_id"].is_string(), "{nr}: {r}");
        let a = i
            .ok(
                &t,
                &m,
                "question.answer",
                json!({ "question_id": r["question_id"], "answer": antwort }),
            )
            .await;
        assert_eq!(a["buchung_id"].is_string(), antwort != "nicht_fuer_uns", "{nr}: {a}");
    }
    // ER-0, ER-A, ER-B and ER-1 deduct 190.00 each; ER-2 none.
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-10", "66").await["exakt"]), b("760.00"));
    i.ende().await;
}

/// Personengesellschaft (verdict 11; catalog ja-bilanz-025, -026 and op-zahlstand-010): each
/// Vollhafter gets own Konten of the blocks 2100 / 2180; a private booking without a named
/// Gesellschafter, a Kommanditist and a reimbursed outlay are refused; "privat ausgelegt, nein,
/// Einlage" books the gross amount on the Gesellschafter's Einlage Konto with the Vorsteuer of the
/// invoice; the Einzelunternehmen Konten 2101 / 2181 are never used.
#[tokio::test(flavor = "multi_thread")]
async fn slow_personengesellschaft_privatkonten() {
    let i = start("2027-01-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("ohg@example.org", "personengesellschaft", "soll", false)
        .await;
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "gesellschafter.create",
            json!({ "name": "Kommanditist B", "haftung": "kommanditist" }),
        )
        .await;
    assert_eq!(s, 422, "Kommanditist refused");
    let a = i
        .ok(
            &t,
            &m,
            "gesellschafter.create",
            json!({ "name": "Gesellschafterin A", "haftung": "vollhafter" }),
        )
        .await;
    let c = i
        .ok(
            &t,
            &m,
            "gesellschafter.create",
            json!({ "name": "Gesellschafter C", "haftung": "vollhafter" }),
        )
        .await;
    assert_eq!(
        (&a["entnahme_konto"], &a["einlage_konto"]),
        (&json!("2100"), &json!("2180"))
    );
    assert_eq!(
        (&c["entnahme_konto"], &c["einlage_konto"]),
        (&json!("2102"), &json!("2182"))
    );
    let auslage = |nr: &str, beleg: &Value, extra: Value| {
        let mut p = json!({ "beleg_id": beleg["beleg_id"], "paid": "privat_ausgelegt", "belegdaten": {
            "belegart": "rechnung", "issuer": format!("Muster Bürobedarf {nr}"), "belegdatum": "2027-01-12",
            "leistungsdatum": "2027-01-12", "rechnungsnummer": nr, "rechnung_erhalten_am": "2027-01-12",
            "rows": [{ "category": "buerobedarf", "netto": "100.00", "steuersatz": "19" }] } });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    for (nr, extra) in [
        ("A-1", json!({})),
        ("A-2", json!({ "gesellschafter_id": a["gesellschafter_id"] })),
        (
            "A-3",
            json!({ "gesellschafter_id": a["gesellschafter_id"], "refunded": true }),
        ),
    ] {
        let bel = i.beleg(&t, &m, nr).await;
        let (s, r) = i.cmd(&t, &m, "buchung.record", auslage(nr, &bel, extra)).await;
        assert_eq!(s, 422, "{nr}: {r}");
    }
    let bel = i.beleg(&t, &m, "A-4").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            auslage(
                "A-4",
                &bel,
                json!({ "gesellschafter_id": c["gesellschafter_id"], "refunded": false }),
            ),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    let z = |k: &str| {
        bu["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["konto"] == k)
            .map(|z| dec(&z["amount"]))
    };
    assert_eq!(
        (z("2182"), z("1406"), z("2181")),
        (Some(b("119.00")), Some(b("19.00")), None),
        "{bu}"
    );
    let k = i
        .ok(
            &t,
            &m,
            "cash_box.create",
            json!({ "name": "Kasse", "anfangsbestand": "1000.00", "opened_on": "2027-01-01" }),
        )
        .await;
    let eb = json!({ "rationale": "Barentnahme", "empfaenger": "Gesellschafterin A", "zweck": "privat" });
    let entnahme = json!({ "kasse_id": k["kasse_id"], "kind": "privatentnahme", "date": "2027-01-15", "amount": "500.00", "eigenbeleg": eb });
    let (s, _) = i.cmd(&t, &m, "cash_book.enter", entnahme.clone()).await;
    assert_eq!(s, 422, "no Gesellschafter named");
    let mut mit = entnahme;
    mit["gesellschafter_id"] = a["gesellschafter_id"].clone();
    let r = i.ok(&t, &m, "cash_book.enter", mit).await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert!(
        bu["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|z| z["konto"] == "2100" && z["side"] == "debit"),
        "{bu}"
    );
    i.ende().await;
}

/// The shipped Regel kleindifferenz_erlassen (catalog op-ausgleich-018, -020; off by
/// default): switched off nothing is cleared; switched on it waives an own Forderung's rest within
/// grenze-kleindifferenz at the payment, split in the payment's period, with the Regel as actor;
/// above the parameter and on the payable side it never fires.
#[tokio::test(flavor = "multi_thread")]
async fn slow_kleindifferenz_regel() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("kleinregel@example.org", "juristische_person", "soll", false)
        .await;
    let mut ids = vec![];
    for (nr, kat) in [
        ("RE-1", "erloes_inland_19"),
        ("RE-2", "erloes_inland_19"),
        ("RE-3", "erloes_inland_19"),
        ("ER-1", "buerobedarf"),
    ] {
        let (s, r) = i
            .erfassen(&t, &m, nr, "2026-10-01", kat, "1000.00", Some("19"), "noch_offen")
            .await;
        assert_eq!(s, 200, "{r}");
        ids.push(r["buchung_id"].clone());
    }
    let zahle = |id: &Value, betrag: &str| json!({ "posten": [{ "open_item_id": id, "amount": betrag }], "date": "2026-11-02", "weg": "bank" });
    // Off (the shipped state): nothing cleared.
    i.ok(&t, &m, "payment.record", zahle(&ids[0], "1188.81")).await;
    i.zustellen().await;
    assert_eq!(i.posten(&t, &m, &ids[0]).await["remainder"], "1.19", "Regel off");
    let v = i.q(&t, &m, "rule.templates", json!({})).await;
    let vorlage = v
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["template"] == "kleindifferenz_erlassen")
        .unwrap()
        .clone();
    let r = i.ok(&t, &m, "rule.create", json!({ "rule": vorlage["rule"] })).await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": r["rule_id"] })).await;
    for (id, betrag) in [(&ids[1], "1188.81"), (&ids[2], "1184.05"), (&ids[3], "1188.81")] {
        i.ok(&t, &m, "payment.record", zahle(id, betrag)).await;
    }
    i.zustellen().await;
    let mut rest = vec![];
    for id in &ids {
        rest.push(i.posten(&t, &m, id).await["remainder"].clone());
    }
    assert_eq!(rest[1], "0.00", "within the parameter: cleared");
    assert_eq!(rest[2], "5.95", "above the parameter: open");
    assert_eq!(rest[3], "1.19", "payable side: never by the Regel");
    // The split in the payment's period, the Regel as actor of the Buchung.
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-11", "81").await["exakt"]), b("-1.00"));
    let p = i.posten(&t, &m, &ids[1]).await;
    let erlass = p["payments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["weg"] == "erlass")
        .unwrap()
        .clone();
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": erlass["buchung_id"] }))
        .await;
    assert_eq!(bu["actor"]["kind"], "regel", "{bu}");
    i.ende().await;
}

/// Fixkosten (kb buchfuehrung/dauerschuldverhaeltnis-vertrag-als-beleg.md, catalog op-serie-001
/// and -009): with the clock moved over three intervals exactly three expected expenses exist and
/// nothing is booked; a Bankumsatz with the Lieferant and the amount completes one on import
/// (Aufwand 1000.00 and Vorsteuer 190.00 against the bank, Kz 66 of March 190.00), linking it again
/// is refused and the Beleg of the month is a further Beleg of the same Buchung; a debit with
/// another amount completes nothing and a link of it is `conflict`.
#[tokio::test(flavor = "multi_thread")]
async fn fixkosten_by_the_clock() {
    let i = start("2026-03-01T08:00:00Z", decuma_regelwerk::eingebaut()).await;
    let email = "fixkosten@example.org";
    let (t, m) = i.mandant(email, "juristische_person", "soll", false).await;
    let konto = i.bankkonto(&t, &m).await;
    let l = i
        .ok(
            &t,
            &m,
            "business_partner.create",
            json!({ "roles": ["lieferant"], "name": "Muster Leasing GmbH", "street": "Leasingweg 1", "postal_code": "12345", "city": "Musterstadt" }),
        )
        .await;
    let vertrag = i.beleg(&t, &m, "Leasingvertrag V-0001").await;
    let f = i
        .ok(
            &t,
            &m,
            "recurring_expense.create",
            json!({ "supplier_id": l["business_partner_id"], "category": "miete_mit_ust", "brutto": "1190.00", "netto": "1000.00",
                "steuer": "190.00", "steuersatz": "19", "angaben": angaben(), "zeitraum_je_rate": false, "intervall": "monat",
                "erster_termin": "2026-03-01", "vertrag_beleg_id": vertrag["beleg_id"], "vertragsdatum": "2026-02-10" }),
        )
        .await;
    assert_eq!(
        f["naechste_termine"],
        json!(["2026-04-01", "2026-05-01", "2026-06-01"]),
        "{f}"
    );
    let id = f["recurring_expense_id"].clone();
    decuma_server::takt(&i.app).await;
    let t = i.uhr("2026-05-01T09:00:00Z", email).await;
    decuma_server::takt(&i.app).await;
    decuma_server::takt(&i.app).await;
    let f = i
        .q(&t, &m, "recurring_expense.get", json!({ "recurring_expense_id": id }))
        .await;
    let laeufe = f["laeufe"].as_array().unwrap();
    assert_eq!(laeufe.len(), 3, "{f}");
    assert!(laeufe.iter().all(|l| l["state"] == "erwartet"), "{f}");
    let journal = "journal.list";
    assert_eq!(i.q(&t, &m, journal, json!({})).await["total"], 0, "the run never books");
    // The shipped Regel "Passende Bankumsätze zuordnen" is on: it links no payment that fits two
    // open rates either.
    let v = i.q(&t, &m, "rule.templates", json!({})).await;
    let vorlage = v
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["template"] == "bankumsatz_passt_zuordnen")
        .unwrap()
        .clone();
    let r = i.ok(&t, &m, "rule.create", json!({ "rule": vorlage["rule"] })).await;
    i.ok(&t, &m, "rule.activate", json!({ "rule_id": r["rule_id"] })).await;
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-03-02", "-1190.00", "Muster Leasing GmbH", "Dauerauftrag V-0001"),
                ("2026-05-04", "-1309.00", "Muster Leasing GmbH", "V-0001 Rate Mai"),
                ("2026-05-04", "-1190.00", "Muster Leasing GmbH", "V-0001 Rate Mai"),
            ],
        )
        .await;
    i.zustellen().await;
    // Requirements: a payment that fits two open rates (April and May) is never linked by itself;
    // the month in the reference text only puts May first.
    let a = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[2] }))
        .await;
    let termine: Vec<_> = a["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| (k["date"].clone(), k["matches"].clone()))
        .collect();
    assert_eq!(
        termine,
        vec![(json!("2026-05-01"), json!(false)), (json!("2026-04-01"), json!(false))],
        "{a}"
    );
    let f = i
        .q(&t, &m, "recurring_expense.get", json!({ "recurring_expense_id": id }))
        .await;
    let maerz = &f["laeufe"][0];
    assert_eq!(
        (&maerz["termin"], &maerz["state"]),
        (&json!("2026-03-01"), &json!("erfuellt")),
        "{f}"
    );
    assert_eq!(f["laeufe"][2]["state"], "erwartet", "another amount completes nothing");
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": maerz["buchung_id"] }))
        .await;
    let z = |k: &str| {
        bu["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["konto"] == k)
            .map(|z| (z["side"].clone(), dec(&z["amount"])))
    };
    assert_eq!(
        (z("6310"), z("1406"), z("1800")),
        (
            Some((json!("debit"), b("1000.00"))),
            Some((json!("debit"), b("190.00"))),
            Some((json!("credit"), b("1190.00")))
        ),
        "{bu}"
    );
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "66").await["exakt"]), b("190.00"));
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[0], "fixkosten_lauf_id": maerz["lauf_id"] }),
        )
        .await;
    assert_eq!(s, 409, "{e}");
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "fixkosten_lauf_id": f["laeufe"][2]["lauf_id"] }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");
    assert!(e["next_step"].as_str().unwrap().contains("Nachtrag"), "{e}");
    let rechnung = i.beleg(&t, &m, "Monatsrechnung März V-0001").await;
    let r = i
        .ok(
            &t,
            &m,
            "recurring_expense.assign_beleg",
            json!({ "lauf_id": maerz["lauf_id"], "beleg_id": rechnung["beleg_id"] }),
        )
        .await;
    assert_eq!(
        (&r["buchung_id"], &r["neue_buchung"]),
        (&maerz["buchung_id"], &json!(false)),
        "{r}"
    );
    assert_eq!(
        i.q(&t, &m, journal, json!({})).await["total"],
        1,
        "one Buchung for the rate"
    );
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let tabellen = decuma_server::export::tabellen(&mut db).await.unwrap();
    for n in ["fixkosten", "fixkosten_betrag", "fixkosten_lauf"] {
        assert!(tabellen.iter().any(|x| x == n), "{n} is exported");
    }
    i.ende().await;
}

/// The statements of a complete synthetic contract (the fields of an Eingangsrechnung).
fn angaben() -> Value {
    json!({ "issuer_postal_address": "Leasingweg 1, 12345 Musterstadt", "issuer_steuernummer": "Muster-Steuernummer-L",
        "empfaenger": "Muster GmbH", "recipient_postal_address": "Musterstraße 1, 12345 Musterstadt", "rechnungsnummer": "V-0001",
        "leistung": "Leasing eines Kopiergeräts" })
}

/// A Mandant with a Bankkonto and three Lieferanten, at the clock of `zeit`.
async fn fixkosten_mandant(i: &I, email: &str) -> (String, String, String, Vec<Value>) {
    let (t, m) = i.mandant(email, "juristische_person", "soll", false).await;
    let konto = i.bankkonto(&t, &m).await;
    let mut l = vec![];
    for name in ["Muster Leasing GmbH", "Muster Wartung GmbH", "Muster Service GmbH"] {
        l.push(
            i.ok(
                &t,
                &m,
                "business_partner.create",
                json!({ "roles": ["lieferant"], "name": name, "street": "Weg 1", "postal_code": "12345", "city": "Musterstadt" }),
            )
            .await["business_partner_id"]
                .clone(),
        );
    }
    (t, m, konto, l)
}

/// A monthly series from 2026-03-01 at 1,190.00 with the statements given.
async fn serie(i: &I, t: &str, m: &str, lieferant: &Value, extra: Value) -> (u16, Value) {
    let vertrag = i.beleg(t, m, &format!("Vertrag {lieferant}")).await;
    let mut p = json!({ "supplier_id": lieferant, "category": "miete_mit_ust", "brutto": "1190.00", "netto": "1000.00",
        "steuer": "190.00", "steuersatz": "19", "angaben": angaben(), "intervall": "monat", "erster_termin": "2026-03-01",
        "vertrag_beleg_id": vertrag["beleg_id"], "vertragsdatum": "2026-02-10" });
    for (k, v) in extra.as_object().unwrap() {
        if v.is_null() {
            p.as_object_mut().unwrap().remove(k);
        } else {
            p[k] = v.clone();
        }
    }
    i.cmd(t, m, "recurring_expense.create", p).await
}

async fn rueckfragen(i: &I, art: &str) -> Vec<(Uuid, Value)> {
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    sqlx::query_as("select id, bezug from rueckfrage where art = $1 and zustand = 'offen' order by erstellt_am")
        .bind(art)
        .fetch_all(&mut db)
        .await
        .unwrap()
}

/// The contract as an invoice (kb table "Der Vertrag als Rechnung: Prüfung je Angabe", § 14 Abs. 4
/// Satz 1 UStG): without the tax rate, or without the Lieferant's Steuernummer and no
/// supplementing document, the contract carries no Vorsteuer, the Rückfrage
/// `fixkosten_angabe_fehlt` names the statement and a matching payment is not booked; the
/// supplementing document settles it and the payment is linked. A complete contract raises no
/// Rückfrage and its payment books the Vorsteuer (the period of the rate is no defect, the
/// statement names it). Unanswered, whether the contract names each rate's period, the Vorsteuer
/// of an unpaid rate waits.
#[tokio::test(flavor = "multi_thread")]
async fn slow_fixkosten_vertrag_als_rechnung() {
    let i = start("2026-03-01T08:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m, konto, l) = fixkosten_mandant(&i, "vertrag-angaben@example.org").await;
    let (s, ohne_satz) = serie(&i, &t, &m, &l[0], json!({ "steuersatz": null })).await;
    assert_eq!(s, 200, "{ohne_satz}");
    assert!(
        codes(&ohne_satz).contains(&"contract_input_missing".into()),
        "{ohne_satz}"
    );
    assert_eq!(
        ohne_satz["fehlende_angaben"],
        json!(["steuersatz_und_betrag"]),
        "{ohne_satz}"
    );
    let mut a = angaben();
    a.as_object_mut().unwrap().remove("issuer_steuernummer");
    let (_, ohne_stnr) = serie(&i, &t, &m, &l[1], json!({ "angaben": a })).await;
    assert_eq!(
        ohne_stnr["fehlende_angaben"],
        json!(["steuernummer_leistender"]),
        "{ohne_stnr}"
    );
    let (_, voll) = serie(&i, &t, &m, &l[2], json!({})).await;
    assert_eq!(
        (voll["fehlende_angaben"].clone(), codes(&voll)),
        (json!([]), vec![]),
        "{voll}"
    );
    let r = rueckfragen(&i, "fixkosten_angabe_fehlt").await;
    assert_eq!(r.len(), 2, "one Rückfrage per incomplete contract");
    assert!(
        r[1].1["frage_de"].as_str().unwrap().contains("Steuernummer"),
        "{}",
        r[1].1
    );
    decuma_server::takt(&i.app).await;
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-03-02", "-1190.00", "Muster Leasing GmbH", "Rate März"),
                ("2026-03-02", "-1190.00", "Muster Wartung GmbH", "Rate März"),
                ("2026-03-02", "-1190.00", "Muster Service GmbH", "Rate März"),
            ],
        )
        .await;
    let zustand = |f: Value| f["laeufe"][0]["state"].clone();
    let lesen = |f: &Value| json!({ "recurring_expense_id": f["recurring_expense_id"] });
    let ohne_satz = i.q(&t, &m, "recurring_expense.get", lesen(&ohne_satz)).await;
    assert_eq!(zustand(ohne_satz.clone()), "erwartet");
    assert_eq!(
        zustand(i.q(&t, &m, "recurring_expense.get", lesen(&ohne_stnr)).await),
        "erwartet"
    );
    let v = i.q(&t, &m, "recurring_expense.get", lesen(&voll)).await;
    assert_eq!(zustand(v.clone()), "erfuellt", "{v}");
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[0], "fixkosten_lauf_id": ohne_satz["laeufe"][0]["lauf_id"] }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (409, Some("conflict")), "{e}");
    let brief = i.beleg(&t, &m, "Schreiben mit der Steuernummer").await;
    let f = i
        .ok(
            &t,
            &m,
            "recurring_expense.supplement_inputs",
            json!({ "recurring_expense_id": ohne_stnr["recurring_expense_id"], "beleg_id": brief["beleg_id"], "angaben": { "issuer_steuernummer": "Muster-Steuernummer-W" } }),
        )
        .await;
    assert_eq!(
        (f["fehlende_angaben"].clone(), zustand(f.clone())),
        (json!([]), json!("erfuellt")),
        "{f}"
    );
    assert_eq!(rueckfragen(&i, "fixkosten_angabe_fehlt").await.len(), 1, "settled");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "66").await["exakt"]), b("380.00"));
    // The answer whether the contract names each rate's period: unanswered, the unpaid rate waits.
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "recurring_expense.confirm_received",
            json!({ "lauf_id": ohne_satz["laeufe"][0]["lauf_id"] }),
        )
        .await;
    assert_eq!(s, 409, "{e}");
    i.ende().await;
}

/// The Rückfrage "Betrag weicht vom Vertrag ab" (domain review answer 2): a debit to the Lieferant
/// with another amount links nothing and asks once; "nachtrag" records the Nachtrag from the rate
/// (a further Beleg) and books 1100.00 + 209.00 (catalog op-serie-005); "einmalig" books the paid
/// 1309.00 once with Vorsteuer 190.00, the tax of the contract; "gehoert_nicht_dazu" leaves the
/// payment and the rate open and asks no second time.
#[tokio::test(flavor = "multi_thread")]
async fn slow_fixkosten_betrag_weicht_ab() {
    let i = start("2026-03-01T08:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m, konto, l) = fixkosten_mandant(&i, "abweichung@example.org").await;
    let mut serien = vec![];
    for x in &l {
        let (s, f) = serie(&i, &t, &m, x, json!({ "zeitraum_je_rate": false })).await;
        assert_eq!(s, 200, "{f}");
        serien.push(f);
    }
    decuma_server::takt(&i.app).await;
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-03-02", "-1309.00", "Muster Leasing GmbH", "Rate März"),
                ("2026-03-02", "-1309.00", "Muster Wartung GmbH", "Rate März"),
                ("2026-03-02", "-1309.00", "Muster Service GmbH", "Rate März"),
            ],
        )
        .await;
    let r = rueckfragen(&i, "fixkosten_betrag_weicht_ab").await;
    assert_eq!(r.len(), 3);
    assert_eq!(
        i.q(&t, &m, "journal.list", json!({})).await["total"],
        0,
        "nothing linked before the answer"
    );
    let s = i
        .q(
            &t,
            &m,
            "search",
            json!({ "text": "Rate März", "kind": "bank_transaction" }),
        )
        .await;
    for h in s["groups"][0]["hits"].as_array().unwrap() {
        assert_eq!(h["next_command"], "recurring_expense.clarify_deviation", "{s}");
    }
    let frage = |n: usize| r.iter().find(|x| x.1["umsatz_id"] == json!(u[n])).unwrap().0;
    let nachtrag = i.beleg(&t, &m, "Nachtrag zu V-0001").await;
    let k = i
        .ok(
            &t,
            &m,
            "recurring_expense.clarify_deviation",
            json!({ "question_id": frage(0), "answer": "nachtrag", "nachtrag": { "beleg_id": nachtrag["beleg_id"],
                "belegdatum": "2026-03-01", "netto": "1100.00", "steuer": "209.00", "steuersatz": "19" } }),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": k["buchung_id"] }))
        .await;
    let z = |bu: &Value, k: &str| {
        bu["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["konto"] == k)
            .map(|z| dec(&z["amount"]))
            .sum::<Betrag>()
    };
    assert_eq!((z(&bu, "6310"), z(&bu, "1406")), (b("1100.00"), b("209.00")), "{bu}");
    assert!(
        bu.to_string().contains(nachtrag["beleg_id"].as_str().unwrap()),
        "the Nachtrag is a Beleg of it: {bu}"
    );
    let f = i
        .q(
            &t,
            &m,
            "recurring_expense.get",
            json!({ "recurring_expense_id": serien[0]["recurring_expense_id"] }),
        )
        .await;
    assert_eq!(
        (f["brutto"].as_str(), f["laeufe"][0]["brutto"].as_str()),
        (Some("1309.00"), Some("1309.00")),
        "{f}"
    );
    let k = i
        .ok(
            &t,
            &m,
            "recurring_expense.clarify_deviation",
            json!({ "question_id": frage(1), "answer": "einmalig" }),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": k["buchung_id"] }))
        .await;
    assert_eq!(
        (z(&bu, "6310"), z(&bu, "1406"), z(&bu, "1800")),
        (b("1119.00"), b("190.00"), b("1309.00")),
        "{bu}"
    );
    let f = i
        .q(
            &t,
            &m,
            "recurring_expense.get",
            json!({ "recurring_expense_id": serien[1]["recurring_expense_id"] }),
        )
        .await;
    assert_eq!(f["brutto"], "1190.00", "a one-off deviation keeps the series");
    let k = i
        .ok(
            &t,
            &m,
            "recurring_expense.clarify_deviation",
            json!({ "question_id": frage(2), "answer": "gehoert_nicht_dazu" }),
        )
        .await;
    assert_eq!(k["buchung_id"], Value::Null);
    decuma_server::takt(&i.app).await;
    let f = i
        .q(
            &t,
            &m,
            "recurring_expense.get",
            json!({ "recurring_expense_id": serien[2]["recurring_expense_id"] }),
        )
        .await;
    assert_eq!(f["laeufe"][0]["state"], "erwartet");
    let ul = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[2] }))
        .await;
    assert_eq!(
        ul["umsatz"]["state"].as_str().or(ul["state"].as_str()),
        Some("offen"),
        "{ul}"
    );
    assert!(
        rueckfragen(&i, "fixkosten_betrag_weicht_ab").await.is_empty(),
        "asked once"
    );
    assert_eq!(i.q(&t, &m, "journal.list", json!({})).await["total"], 2);
    i.ende().await;
}

/// The final loss of a receivable with an Einzelwertberichtigung (ja-abschluss-022, ADR 0042,
/// kb jahresabschluss/abschlussbuchungen.md, Abschnitt 5): the Wertberichtigung of 2026 posted for
/// the Forderung (E 600 of N 1000) is used first, only N - V is a Forderungsverlust, the
/// Umsatzsteuer is corrected on the whole net (Kennzahl 81 minus 1000).
#[tokio::test(flavor = "multi_thread")]
async fn slow_forderungsausfall_uses_the_einzelwertberichtigung() {
    let i = start("2027-02-15T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("ewb@example.org", "juristische_person", "soll", false).await;
    let (_, r) = i
        .erfassen(
            &t,
            &m,
            "RE-200",
            "2026-06-15",
            "erloes_inland_19",
            "1000.00",
            None,
            "noch_offen",
        )
        .await;
    let posten = r["buchung_id"].clone();
    i.ok(
        &t,
        &m,
        "closing.set_input",
        json!({ "year": 2026, "schluessel": "einzelwertberichtigung", "wert": { "betrag": "600.00", "posten_id": posten } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "abschlussbuchung.adopt",
        json!({ "year": 2026, "schluessel": "einzelwertberichtigung" }),
    )
    .await;
    let r = i
        .http
        .post(format!("{}/v1/commands/receivable.write_off", i.url))
        .bearer_auth(&t)
        .header("decuma-mandant", &m)
        .json(&json!({ "payload": { "open_item_id": posten, "date": "2027-02-10", "reason": "insolvenz" }, "rationale": "Insolvenzverfahren eröffnet (Muster-Beschluss)" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let a: Value = r.json().await.unwrap();
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": a["buchung_id"] }))
        .await;
    let mut z: Vec<(String, String, String)> = bu["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|z| {
            (
                z["konto"].as_str().unwrap().to_string(),
                z["side"].as_str().unwrap().to_string(),
                z["amount"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    z.sort();
    let s = |k: &str, seite: &str, b: &str| (k.to_string(), seite.to_string(), b.to_string());
    let mut soll = vec![
        s("1200", "credit", "1190.00"),
        s("1246", "debit", "600.00"),
        s("3806", "debit", "190.00"),
        s("6936", "debit", "400.00"),
    ];
    soll.sort();
    assert_eq!(z, soll, "{bu}");
    let basis: Betrag = bu["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["role"] == "basis" && z["steuerschluessel"] == "UST_19")
        .map(|z| dec(&z["amount"]))
        .sum();
    assert_eq!(basis, b("1000.00"), "the base of the correction is the whole net: {bu}");
    i.ende().await;
}

/// A receipt that names no day of the supply (kb belegfunktion-und-aufbewahrung.md, "Tag der
/// Leistung, wenn der Beleg keinen nennt", rules 4 and 6): the capture asks with the Belegdatum as
/// the proposal, the person confirms it (also in the list of days to confirm) and it books; paid
/// before a supply in a later month, the person chooses the period.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_day_of_the_supply_is_asked_with_the_belegdatum_and_confirmed_by_the_person() {
    let i = start("2026-07-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("leistungstag@example.org", "juristische_person", "soll", false)
        .await;
    let bon = |b: &Value, leistung: Option<&str>, bezahlt: &str| {
        json!({ "beleg_id": b["beleg_id"], "paid": bezahlt, "belegdaten": {
            "belegart": "kleinbetragsrechnung", "issuer": "Muster Markt", "belegdatum": "2026-07-15", "leistungsdatum": leistung,
            "rows": [{ "category": "buerobedarf", "brutto": "59.50", "steuersatz": "19" }] } })
    };
    let b = i.beleg(&t, &m, "LT-1").await;
    let (s, f) = i.cmd(&t, &m, "buchung.record", bon(&b, None, "noch_offen")).await;
    assert_eq!(s, 422, "{f}");
    assert_eq!(
        f["detail"],
        "Zeile 1: Der Beleg nennt keinen Tag der Leistung; er bestimmt den Zeitraum für „Vorsteuer aus einer Rechnung, 19 Prozent“.",
        "{f}"
    );
    assert!(
        f["next_step"]
            .as_str()
            .is_some_and(|n| n.starts_with("Vorschlag: 15.07.2026, das Belegdatum. ")),
        "{f}"
    );
    i.ok(
        &t,
        &m,
        "invoice_receipt.confirm",
        json!({ "belege": [{ "beleg_id": b["beleg_id"], "supply_date": "2026-07-15", "belegdatum": "2026-07-15" }] }),
    )
    .await;
    let gebucht = i.ok(&t, &m, "buchung.record", bon(&b, None, "noch_offen")).await;
    assert!(gebucht["buchung_id"].is_string(), "{gebucht}");
    // A ticket paid on 28 June for the journey on 2 July: paid privately on the Beleg, the Vorsteuer
    // belongs to June, when Beleg and payment are both given (kb rule 6: no question for the period).
    let b2 = i.beleg(&t, &m, "LT-2").await;
    let fahrt = json!({ "beleg_id": b2["beleg_id"], "paid": "privat_ausgelegt", "belegdaten": {
        "belegart": "kleinbetragsrechnung", "issuer": "Muster Bahn", "belegdatum": "2026-06-28", "leistungsdatum": "2026-07-02",
        "rechnung_erhalten_am": "2026-06-28", "rows": [{ "category": "buerobedarf", "brutto": "59.50", "steuersatz": "19" }] } });
    let ok = i.ok(&t, &m, "buchung.record", fahrt).await;
    assert!(ok["buchung_id"].is_string(), "{ok}");
    // A third receipt with stored Belegdaten and no day: listed with its proposal to confirm.
    let b3 = i.beleg(&t, &m, "LT-3").await;
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": b3["beleg_id"], "belegdaten": bon(&b3, None, "noch_offen")["belegdaten"] }),
    )
    .await;
    let offen = i.q(&t, &m, "invoice_receipt.pending", json!({})).await;
    let o = offen["belege"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["beleg_id"] == b3["beleg_id"])
        .cloned();
    assert_eq!(
        o.map(|o| (o["supply_date_proposal"].clone(), o["receipt_asked"].clone())),
        Some((json!("2026-07-15"), json!(false))),
        "{offen}"
    );
    i.ende().await;
}

/// Catching up an invoice of a past month (#141; catalog ustva-vst-016, -017; kb
/// buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag des Rechnungsbesitzes beim Nacherfassen"):
/// without the day of receipt the capture asks with the Belegdatum as the proposal; one
/// confirmation covers several Belege, each listed with its period, the transmitted March naming the
/// berichtigte Voranmeldung; the capture then takes the confirmed day.
#[tokio::test(flavor = "multi_thread")]
async fn slow_nacherfassen_tag_des_rechnungsbesitzes() {
    let i = start("2026-07-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("nacherfassen@example.org", "juristische_person", "soll", false)
        .await;
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-04-09", "transferticket": "et-maerz", "werte": { "83": "0.00" } }),
    )
    .await;
    let erfasse = |bel: &Value, nr: &str, datum: &str, leistung: &str| {
        json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Beratung", "belegdatum": datum, "leistungsdatum": leistung,
            "rechnungsnummer": nr, "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }] } })
    };
    let maerz = i.beleg(&t, &m, "NE-1").await;
    let juni = i.beleg(&t, &m, "NE-2").await;
    let (s, f) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            erfasse(&maerz, "NE-1", "2026-03-10", "2026-03-05"),
        )
        .await;
    assert_eq!(s, 422, "{f}");
    assert!(
        f["next_step"]
            .as_str()
            .is_some_and(|n| n.starts_with("Vorschlag: 10.03.2026, das Belegdatum")),
        "{f}"
    );
    let best = i
        .ok(
            &t,
            &m,
            "invoice_receipt.confirm",
            json!({ "belege": [
                { "beleg_id": maerz["beleg_id"], "rechnung_erhalten_am": "2026-03-10", "belegdatum": "2026-03-10", "leistungsdatum": "2026-03-05" },
                { "beleg_id": juni["beleg_id"], "rechnung_erhalten_am": "2026-07-02", "belegdatum": "2026-06-28", "leistungsdatum": "2026-06-28" }
            ] }),
        )
        .await;
    let l = best["belege"].as_array().unwrap();
    assert_eq!(
        (
            l[0]["period"].as_str(),
            l[0]["vorschlag_bestaetigt"].as_bool(),
            l[1]["period"].as_str(),
            l[1]["vorschlag_bestaetigt"].as_bool()
        ),
        (Some("2026-03"), Some(true), Some("2026-07"), Some(false)),
        "{best}"
    );
    assert!(
        l[0]["next_step"]
            .as_str()
            .is_some_and(|n| n.contains("berichtigte Voranmeldung März 2026"))
            && l[1]["next_step"].is_null(),
        "{best}"
    );
    // Confirmations at the same instant (the clock stands still): the last one counts, not the one
    // with the larger random id (fix32, identity column of mig 0109).
    for n in 1..=8 {
        i.ok(
            &t,
            &m,
            "invoice_receipt.confirm",
            json!({ "belege": [{ "beleg_id": juni["beleg_id"], "rechnung_erhalten_am": format!("2026-07-0{n}"), "belegdatum": "2026-06-28" }] }),
        )
        .await;
    }
    let zuletzt = i
        .ok(
            &t,
            &m,
            "invoice_receipt.confirm",
            json!({ "belege": [{ "beleg_id": juni["beleg_id"], "supply_date": "2026-06-28", "belegdatum": "2026-06-28" }] }),
        )
        .await;
    assert_eq!(zuletzt["belege"][0]["vorsteuer_tag"], "2026-07-08", "{zuletzt}");
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            erfasse(&maerz, "NE-1", "2026-03-10", "2026-03-05"),
        )
        .await;
    assert!(codes(&r).contains(&"period_already_filed".to_string()), "{r}");
    i.ok(
        &t,
        &m,
        "buchung.record",
        erfasse(&juni, "NE-2", "2026-06-28", "2026-06-28"),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "66").await["exakt"]), b("190.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "66").await["exakt"]), b("190.00"));
    assert!(kz_leer(&i, &t, &m, "ustva-2026-06", "66").await);
    i.ende().await;
}

/// The standing declaration "Rechnungen liegen mir in der Regel am Rechnungsdatum vor" (inbox
/// setting invoice_held_from_invoice_date, on by default; kb belegfunktion-und-aufbewahrung.md,
/// "Tag des Rechnungsbesitzes beim Nacherfassen", Nummer 7 and 8; catalog re-eingang-049, -050): a
/// Beleg caught up later books with its Belegdatum as the day, marked as the setting's, with a
/// one-time notice; a transmitted period is still asked; a later change books a Korrektur and keeps
/// the earlier day visible; switched off, the day is asked again and a day given stays.
#[tokio::test(flavor = "multi_thread")]
async fn slow_invoice_held_from_invoice_date() {
    let i = start("2026-07-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("besitz-standard@example.org", "juristische_person", "soll", false)
        .await;
    let s0 = i.q(&t, &m, "inbox.settings", json!({})).await;
    assert_eq!(
        (&s0["invoice_held_from_invoice_date"], &s0["invoice_held_notice"]),
        (&json!(true), &json!(false)),
        "{s0}"
    );
    let erfasse = |bel: &Value, nr: &str, datum: &str| {
        json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Beratung", "belegdatum": datum, "leistungsdatum": datum,
            "rechnungsnummer": nr, "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }] } })
    };
    // Setting on, March open: booked with the Belegdatum, no question.
    let a = i.beleg(&t, &m, "BS-1").await;
    i.ok(&t, &m, "buchung.record", erfasse(&a, "BS-1", "2026-03-10")).await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "66").await["exakt"]), b("190.00"));
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": a["beleg_id"] })).await;
    assert_eq!(
        g["receipt_day"],
        json!({ "day": "2026-03-10", "by_setting": true, "earlier": null, "period": "2026-03" }),
        "{g}"
    );
    assert_eq!(
        i.q(&t, &m, "inbox.settings", json!({})).await["invoice_held_notice"],
        json!(true)
    );
    // March transmitted: a Beleg of March is asked (8 a).
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-07-20", "transferticket": "et-bs", "werte": { "66": "190.00", "83": "-190.00" } }),
    )
    .await;
    let c = i.beleg(&t, &m, "BS-2").await;
    let (st, f) = i.cmd(&t, &m, "buchung.record", erfasse(&c, "BS-2", "2026-03-20")).await;
    assert_eq!(st, 422, "{f}");
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": c["beleg_id"], "belegdaten": erfasse(&c, "BS-2", "2026-03-20")["belegdaten"] }),
    )
    .await;
    let offen = i.q(&t, &m, "invoice_receipt.pending", json!({})).await;
    assert_eq!(
        offen["belege"][0]["asked_because"],
        json!("period_transmitted"),
        "{offen}"
    );
    // Changing the day later: a Korrektur, the Vorsteuer in July, the earlier day visible (Nummer 7).
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": a["beleg_id"], "belegdaten": { "rechnung_erhalten_am": "2026-07-02" }, "korrektur_buchen": true }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "66").await["exakt"]), b("190.00"));
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": a["beleg_id"] })).await;
    assert_eq!(
        g["receipt_day"],
        json!({ "day": "2026-07-02", "by_setting": false, "earlier": "2026-03-10", "period": "2026-07" }),
        "{g}"
    );
    // The notice dismissed, the setting off: a Beleg of May is asked; the day given stays.
    let s1 = i
        .ok(
            &t,
            &m,
            "inbox.set_settings",
            json!({ "invoice_held_notice_seen": true, "invoice_held_from_invoice_date": false }),
        )
        .await;
    assert_eq!(
        (
            &s1["invoice_held_from_invoice_date"],
            &s1["invoice_held_notice"],
            &s1["dubletten"]
        ),
        (&json!(false), &json!(false), &json!("ablehnen")),
        "{s1}"
    );
    let d = i.beleg(&t, &m, "BS-3").await;
    let (st, f) = i.cmd(&t, &m, "buchung.record", erfasse(&d, "BS-3", "2026-05-10")).await;
    assert_eq!(st, 422, "{f}");
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": d["beleg_id"], "belegdaten": erfasse(&d, "BS-3", "2026-05-10")["belegdaten"] }),
    )
    .await;
    let offen = i.q(&t, &m, "invoice_receipt.pending", json!({})).await;
    let mai = offen["belege"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["beleg_id"] == d["beleg_id"])
        .cloned();
    assert_eq!(
        mai.map(|x| x["asked_because"].clone()),
        Some(json!("setting_off")),
        "{offen}"
    );
    assert_eq!(
        i.q(&t, &m, "beleg.get", json!({ "beleg_id": a["beleg_id"] })).await["receipt_day"]["day"],
        "2026-07-02"
    );
    i.ende().await;
}

/// The setting's day is "the Belegdatum" (kb Nummer 7; catalog re-eingang-052): a Belegdatum
/// corrected after booking (a misread 02.04. corrected to 28.03.) moves the day and the Vorsteuer
/// with it by a Korrektur, the earlier day stays visible; were the new period transmitted, the
/// correction asks (Nummer 8 a) and the Buchung stays (review rev-besitz M1).
#[tokio::test(flavor = "multi_thread")]
async fn slow_setting_day_follows_corrected_belegdatum() {
    let i = start("2026-07-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("besitz-red1@example.org", "juristische_person", "soll", false)
        .await;
    let a = i.beleg(&t, &m, "BR-1").await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": a["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Beratung", "belegdatum": "2026-04-02", "leistungsdatum": "2026-04-02",
            "rechnungsnummer": "BR-1", "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }] } }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-04", "66").await["exakt"]), b("190.00"));
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": a["beleg_id"], "belegdaten": { "belegdatum": "2026-03-28", "leistungsdatum": "2026-03-28" }, "korrektur_buchen": true }),
    )
    .await;
    let g = i.q(&t, &m, "beleg.get", json!({ "beleg_id": a["beleg_id"] })).await;
    assert_eq!(
        dec(&i.kz(&t, &m, "ustva-2026-03", "66").await["exakt"]),
        b("190.00"),
        "setting day stale after Belegdatum correction: {}",
        g["receipt_day"]
    );
    assert!(kz_leer(&i, &t, &m, "ustva-2026-04", "66").await);
    assert_eq!(
        g["receipt_day"],
        json!({ "day": "2026-03-28", "by_setting": true, "earlier": "2026-04-02", "period": "2026-03" })
    );
    // The same correction into a transmitted March: asked, the Buchung stays in April.
    let c = i.beleg(&t, &m, "BR-1b").await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": c["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Beratung", "belegdatum": "2026-04-02", "leistungsdatum": "2026-04-02",
            "rechnungsnummer": "BR-1b", "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }] } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-03", "transmitted_on": "2026-07-20", "transferticket": "et-br", "werte": { "66": "190.00", "83": "-190.00" } }),
    )
    .await;
    let (st, f) = i
        .cmd(
            &t,
            &m,
            "beleg_data.correct",
            json!({ "beleg_id": c["beleg_id"], "belegdaten": { "belegdatum": "2026-03-28", "leistungsdatum": "2026-03-28" }, "korrektur_buchen": true }),
        )
        .await;
    assert_eq!(st, 422, "{f}");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-04", "66").await["exakt"]), b("190.00"));
    i.ende().await;
}

/// kb Nummer 7, last point (catalog re-eingang-051): the day by the setting never lies after a
/// proven latest possession; a Belegdatum after that day is doubtful, the setting fixes nothing and
/// the capture refuses as without it (ReceivedLatest::day; review rev-besitz M2).
#[tokio::test(flavor = "multi_thread")]
async fn slow_setting_never_after_latest_provable_day() {
    let i = start("2026-07-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("besitz-red2@example.org", "juristische_person", "soll", false)
        .await;
    let a = i.beleg(&t, &m, "BR-2").await;
    let (st, f) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": a["beleg_id"], "paid": "noch_offen", "belegdaten": {
                "belegart": "rechnung", "issuer": "Muster Beratung", "belegdatum": "2026-03-10", "leistungsdatum": "2026-02-01",
                "received_latest": { "on": "2026-02-27", "evidence": "own_transfer", "reference": "Kontoauszug 02/2026" },
                "rechnungsnummer": "BR-2", "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }] } }),
        )
        .await;
    assert_eq!(st, 422, "booked with the Belegdatum after the proven latest day: {f}");
    i.ende().await;
}

/// Paid by card on the Belegdatum before the supply (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG): the
/// setting never books into a transmitted period without the question of Nummer 8 a (review
/// rev-besitz probe).
#[tokio::test(flavor = "multi_thread")]
async fn slow_setting_card_paid_before_supply() {
    let i = start("2026-07-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("besitz-red3@example.org", "juristische_person", "soll", false)
        .await;
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-05", "transmitted_on": "2026-06-10", "transferticket": "et-may", "werte": { "66": "0.00", "83": "0.00" } }),
    )
    .await;
    let a = i.beleg(&t, &m, "BR-3").await;
    let (st, f) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": a["beleg_id"], "paid": "card", "belegdaten": {
                "belegart": "rechnung", "issuer": "Muster Beratung", "belegdatum": "2026-03-10", "leistungsdatum": "2026-05-15",
                "rechnungsnummer": "BR-3", "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }] } }),
        )
        .await;
    let may = i.kz(&t, &m, "ustva-2026-05", "66").await;
    assert!(
        st == 422 || dec(&may["exakt"]) == b("0.00"),
        "Vorsteuer booked into transmitted May without a question: {may} {f}"
    );
    i.ende().await;
}

/// Catalog re-eingang-050 against the database (kb belegfunktion-und-aufbewahrung.md, "Tag des
/// Rechnungsbesitzes beim Nacherfassen", Nummer 3 and 7): the ablauf of the case replayed, then
/// every expected value read from the ported catalog and compared: the days with their origin and
/// earlier day, the periods, the corrected June, and the protocol of the setting.
#[tokio::test(flavor = "multi_thread")]
async fn slow_catalog_re_eingang_050() {
    let text = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/cases/katalog-rechnungen/eingangsrechnung.toml"),
    )
    .unwrap();
    let alle: Value = toml::from_str(&text).unwrap();
    let fall = alle["fall"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "re-eingang-050")
        .unwrap()
        .clone();
    let (g, e) = (&fall["gegeben"], &fall["erwartet"]);
    let tag = |d: &Value| format!("{}T10:00:00Z", d.as_str().unwrap());
    let email = "katalog-050@example.org";
    let i = start(&tag(&g["mandant"]["angelegt_am"]), decuma_regelwerk::eingebaut()).await;
    let (_, m) = i.mandant(email, "juristische_person", "soll", false).await;
    let mut belege = std::collections::BTreeMap::new();
    for b in g["belege"].as_array().unwrap() {
        let t = i.uhr(&tag(&b["eingang_in_decuma"]), email).await;
        let nr = b["nr"].as_i64().unwrap();
        let bel = i.beleg(&t, &m, &format!("K50-{nr}")).await;
        i.ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
                "belegart": "rechnung", "issuer": "Muster Beratung", "belegdatum": b["rechnungsdatum"], "leistungsdatum": b["leistungsdatum"],
                "rechnungsnummer": format!("K50-{nr}"), "rows": [{ "category": "buerobedarf", "netto": b["netto"], "steuersatz": "19" }] } }),
        )
        .await;
        belege.insert(nr, bel["beleg_id"].clone());
    }
    let ablauf = g["ablauf"].as_array().unwrap();
    let schritt = |was: &str| {
        ablauf
            .iter()
            .find(|a| a["ereignis"].as_str().unwrap().contains(was))
            .unwrap()
            .clone()
    };
    // The transmitted June, with the Vorsteuer the catalog states for it.
    let juni = e["vorsteuer"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["uebermittelt"].is_string())
        .unwrap();
    let a = schritt("übermittelt");
    let t = i.uhr(&tag(&a["datum"]), email).await;
    let (u, z) = (
        juni["uebermittelt"].as_str().unwrap(),
        juni["zeitraum"].as_str().unwrap(),
    );
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": format!("ustva-{z}"), "transmitted_on": a["datum"], "transferticket": "et-050", "werte": { "66": u, "83": format!("-{u}") } }),
    )
    .await;
    // The person changes the day of Beleg 1, then switches the setting off.
    let a = schritt("ändert den Tag");
    let t = i.uhr(&tag(&a["datum"]), email).await;
    let neu = a["ereignis"].as_str().unwrap().rsplit(' ').next().unwrap().to_string();
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": belege[&1], "belegdaten": { "rechnung_erhalten_am": neu }, "korrektur_buchen": true }),
    )
    .await;
    let a = schritt("schaltet die Einstellung aus");
    let t = i.uhr(&tag(&a["datum"]), email).await;
    i.ok(
        &t,
        &m,
        "inbox.set_settings",
        json!({ "invoice_held_from_invoice_date": false }),
    )
    .await;
    for x in e["belege"].as_array().unwrap() {
        let r = i
            .q(
                &t,
                &m,
                "beleg.get",
                json!({ "beleg_id": belege[&x["nr"].as_i64().unwrap()] }),
            )
            .await["receipt_day"]
            .clone();
        assert_eq!(r["day"], x["besitz"], "{x} {r}");
        assert_eq!(r["by_setting"], json!(x["besitz_herkunft"] == "Einstellung"), "{x} {r}");
        assert_eq!(r["period"], x["zeitraum"], "{x} {r}");
        if x["frueherer_besitz"].is_string() {
            assert_eq!(r["earlier"], x["frueherer_besitz"], "{x} {r}");
        }
        if let Some(z) = x["berichtigt"].as_str() {
            let f = i
                .q(&t, &m, "filing.get", json!({ "meldung": format!("ustva-{z}") }))
                .await;
            assert_eq!(f["state"], "berichtigung_noetig", "{x}");
        }
    }
    for v in e["vorsteuer"].as_array().unwrap() {
        let z = v["zeitraum"].as_str().unwrap();
        let jetzt = v["berichtigt"].as_str().or(v["vorsteuer"].as_str()).unwrap();
        assert_eq!(
            dec(&i.kz(&t, &m, &format!("ustva-{z}"), "66").await["exakt"]),
            b(jetzt),
            "{v}"
        );
    }
    let log = i.q(&t, &m, "inbox.settings", json!({})).await["invoice_held_log"].clone();
    let erwartet = e["protokoll_einstellung"].as_array().unwrap();
    assert_eq!(log.as_array().unwrap().len(), erwartet.len(), "{log}");
    for (l, x) in log.as_array().unwrap().iter().zip(erwartet) {
        assert!(
            l["at"].as_str().unwrap().starts_with(x["zeitpunkt"].as_str().unwrap()),
            "{l} {x}"
        );
        match x["neu"].as_str() {
            None => assert_eq!(
                (&l["value"], &l["source"]),
                (&json!(x["wert"] == "an"), &json!("default_at_creation")),
                "{l}"
            ),
            Some(n) => {
                assert_eq!(
                    (&l["value"], &l["source"]),
                    (&json!(n == "an"), &json!("changed")),
                    "{l}"
                );
                assert_eq!(l["actor"]["kind"], "human", "{l}");
            }
        }
    }
    i.ende().await;
}

/// buchung.post on a Beleg whose day of receipt was confirmed (invoice_receipt.confirm, kb
/// belegfunktion-und-aufbewahrung.md, "Tag des Rechnungsbesitzes beim Nacherfassen"): the Vorsteuer
/// takes the confirmed day like buchung.record does, without the day given again.
#[tokio::test(flavor = "multi_thread")]
async fn slow_buchung_post_takes_the_confirmed_day_of_receipt() {
    let i = start("2026-07-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("post-erhalten@example.org", "juristische_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "NE-3").await;
    i.ok(
        &t,
        &m,
        "beleg_data.correct",
        json!({ "beleg_id": bel["beleg_id"], "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Beratung", "belegdatum": "2026-06-28", "leistungsdatum": "2026-06-28",
            "rechnungsnummer": "NE-3", "rows": [{ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19" }] } }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "invoice_receipt.confirm",
        json!({ "belege": [{ "beleg_id": bel["beleg_id"], "rechnung_erhalten_am": "2026-07-02" }] }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "buchung.post",
        json!({ "date": "2026-06-28", "text": "Beratung", "belege": [bel["beleg_id"]], "rows": [
            { "konto": "6815", "side": "debit", "amount": "1000.00", "steuerschluessel": "VST_19" },
            { "konto": "3300", "side": "credit", "amount": "1190.00" }] }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "66").await["exakt"]), b("190.00"));
    assert!(kz_leer(&i, &t, &m, "ustva-2026-06", "66").await);
    i.ende().await;
}

/// Waiting for the corrected invoice (catalog re-eingang-020, -021; kb
/// buchfuehrung/belegfunktion-und-aufbewahrung.md, "Warten auf eine berichtigte Eingangsrechnung"):
/// booked without Vorsteuer and marked; the correction of a missing Steuernummer works back to
/// February (transmitted: the berichtigte Voranmeldung is named), the one of a missing separate tax
/// counts from May.
#[tokio::test(flavor = "multi_thread")]
async fn slow_warten_auf_berichtigte_rechnung() {
    let i = start("2026-05-05T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("berichtigung@example.org", "juristische_person", "soll", false)
        .await;
    i.ok(
        &t,
        &m,
        "master_data.set",
        json!({ "street": "Musterstraße 1", "postal_code": "12345", "city": "Musterstadt" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-02", "transmitted_on": "2026-03-10", "transferticket": "et-feb", "werte": { "83": "0.00" } }),
    )
    .await;
    let erfasse = |bel: &Value, nr: &str, zeile: Value| {
        json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "wait_for_amendment": true, "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Lieferant GmbH", "issuer_postal_address": "Musterweg 1, 12345 Musterstadt",
            "empfaenger": "Muster GmbH", "recipient_postal_address": "Musterstraße 1, 12345 Musterstadt", "leistung": "Beratung Februar 2026",
            "belegdatum": "2026-02-12", "leistungsdatum": "2026-02-12", "rechnung_erhalten_am": "2026-02-12",
            "rechnungsnummer": nr, "rows": [zeile] } })
    };
    let ohne_stnr = i.beleg(&t, &m, "WB-1").await;
    let ohne_steuer = i.beleg(&t, &m, "WB-2").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            erfasse(
                &ohne_stnr,
                "WB-1",
                json!({ "category": "buerobedarf", "netto": "1000.00", "steuersatz": "19", "steuer": "190.00" }),
            ),
        )
        .await;
    assert!(codes(&r).contains(&"waiting_for_amended_invoice".to_string()), "{r}");
    i.ok(
        &t,
        &m,
        "buchung.record",
        erfasse(
            &ohne_steuer,
            "WB-2",
            json!({ "category": "buerobedarf", "brutto": "1190.00", "steuersatz": "19" }),
        ),
    )
    .await;
    assert!(
        kz_leer(&i, &t, &m, "ustva-2026-02", "66").await,
        "no Vorsteuer while waiting"
    );
    let liste = i.q(&t, &m, "incoming_invoice.list", json!({})).await;
    let wartet = liste.to_string();
    assert!(
        wartet.contains("Steuernummer oder USt-IdNr. des leistenden Unternehmers"),
        "{wartet}"
    );

    let a = i
        .ok(
            &t,
            &m,
            "incoming_invoice.receive_amendment",
            json!({ "beleg_id": ohne_stnr["beleg_id"], "zugang": "2026-05-05", "belegdaten": { "issuer_steuernummer": "Muster-Steuernummer" } }),
        )
        .await;
    assert!(
        !codes(&a).contains(&"invoice_detail_missing".to_string()),
        "the corrected detail is taken: {a}"
    );
    assert_eq!(
        (a["rueckwirkend"].as_bool(), a["period"].as_str()),
        (Some(true), Some("2026-02")),
        "{a}"
    );
    assert!(
        a["next_step"]
            .as_str()
            .is_some_and(|n| n.contains("berichtigte Voranmeldung Februar 2026")),
        "{a}"
    );
    let c = i
        .ok(
            &t,
            &m,
            "incoming_invoice.receive_amendment",
            json!({ "beleg_id": ohne_steuer["beleg_id"], "zugang": "2026-05-05" }),
        )
        .await;
    assert_eq!(
        (c["rueckwirkend"].as_bool(), c["period"].as_str()),
        (Some(false), Some("2026-05")),
        "{c}"
    );
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-02", "66").await["exakt"]), b("190.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-05", "66").await["exakt"]), b("190.00"));
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "incoming_invoice.receive_amendment",
            json!({ "beleg_id": ohne_stnr["beleg_id"], "zugang": "2026-05-06" }),
        )
        .await;
    assert_eq!(s, 409, "received once");
    i.ende().await;
}

/// Own Anzahlung to a supplier (catalog op-anzahlung-007; § 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG,
/// Abschnitt 15.3 Abs. 1 Satz 2 UStAE): paid in March before the invoice arrived in April and
/// before the supply in May, the Vorsteuer counts in April, when invoice and payment both exist; the
/// net amount stands on the Anzahlung Konto of what was ordered, not on the expense Konto (kb
/// anzahlung-und-schlussrechnung-sonderfaelle.md, Abschnitt 5, Regel 1).
#[tokio::test(flavor = "multi_thread")]
async fn slow_vorsteuer_aus_einer_anzahlung() {
    let i = start("2026-04-02T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("vst-anzahlung@example.org", "juristische_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "AR-L-0001").await;
    let r = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Software GmbH", "belegdatum": "2026-04-02", "leistungsdatum": "2026-05-31",
            "rechnung_erhalten_am": "2026-04-02", "rechnungsnummer": "AR-L-0001",
            "rows": [{ "category": "buerobedarf", "netto": "2000.00", "steuersatz": "19" }] }, "prepayment_for": "goods" }))
        .await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": r["buchung_id"] }], "date": "2026-03-22", "weg": "bank" }),
    )
    .await;
    let kz = |x: Value| dec(&x["exakt"]);
    assert!(kz_leer(&i, &t, &m, "ustva-2026-03", "66").await);
    assert_eq!(kz(i.kz(&t, &m, "ustva-2026-04", "66").await), b("380.00"));
    assert!(kz_leer(&i, &t, &m, "ustva-2026-05", "66").await);
    let b = i
        .q(
            &t,
            &m,
            "konto.ledger_sheet",
            json!({ "konto": "1180", "bis": "2026-04-30" }),
        )
        .await;
    assert_eq!(
        b["closing_balance"], "2000.00",
        "Geleistete Anzahlungen auf Vorräte: {b}"
    );
    i.ende().await;
}

/// The same Anzahlung paid by bank before the supplier's Anzahlungsrechnung exists (catalog
/// op-anzahlung-007; kb anzahlung-und-schlussrechnung-sonderfaelle.md, Abschnitt 5, Regel 1): "Beleg
/// folgt" as an Anzahlung books it gross on the Anzahlung Konto; the invoice captured into that
/// Vorgang moves its tax share to the Vorsteuer, in April, and owes nothing more.
#[tokio::test(flavor = "multi_thread")]
async fn slow_anzahlung_vor_der_anzahlungsrechnung() {
    let i = start("2026-03-23T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mail = "anzahlung-vorab@example.org";
    let (t, m) = i.mandant(mail, "juristische_person", "soll", false).await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[(
                "2026-03-22",
                "-2380.00",
                "Beratung Muster KG",
                "Anzahlung auf Bestellung",
            )],
        )
        .await;
    let a = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
        .await;
    let vorgang = a["case_id"].clone();
    assert!(vorgang.is_string(), "{a}");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.clarify",
            json!({ "bank_transaction_id": u[0], "answer": "beleg_folgt", "prepayment_for": "service" }),
        )
        .await;
    assert!(r["buchung_id"].is_string(), "{r}");
    assert!(kz_leer(&i, &t, &m, "ustva-2026-03", "66").await);
    let saldo = |konto: &'static str| {
        let (i, t, m) = (&i, t.clone(), m.clone());
        async move {
            i.q(
                &t,
                &m,
                "konto.ledger_sheet",
                json!({ "konto": konto, "bis": "2026-04-30" }),
            )
            .await["closing_balance"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        }
    };
    assert_eq!(saldo("1300").await, "2380.00", "gross until the invoice");
    let t = i.uhr("2026-04-02T10:00:00Z", mail).await;
    let bel = i.beleg(&t, &m, "LA-31").await;
    let e = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "case_id": vorgang, "belegdaten": {
            "belegart": "rechnung", "issuer": "Beratung Muster KG", "belegdatum": "2026-04-02", "leistungsdatum": "2026-05-31",
            "rechnung_erhalten_am": "2026-04-02", "rechnungsnummer": "LA-31",
            "rows": [{ "category": "beratung", "netto": "2000.00", "steuersatz": "19" }] } }))
        .await;
    assert_eq!(i.posten(&t, &m, &e["buchung_id"]).await["remainder"], "0.00");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-04", "66").await["exakt"]), b("380.00"));
    assert!(kz_leer(&i, &t, &m, "ustva-2026-03", "66").await);
    assert_eq!(saldo("1300").await, "2000.00", "net after the invoice");
    i.ende().await;
}

/// One total for March usage and the April base fee (catalog ustva-rc-mehrere-003): an EU provider's
/// sections lead to two periods, so the amount per section is asked; a third-country provider's both
/// lead to April.
#[tokio::test(flavor = "multi_thread")]
async fn slow_one_total_for_several_sections_is_asked() {
    let i = start("2026-04-02T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("abschnitte@example.org", "juristische_person", "soll", false)
        .await;
    for (nr, kategorie, status) in [("AB-1", "software_eu", 422), ("AB-2", "software_drittland", 200)] {
        let bel = i.beleg(&t, &m, nr).await;
        let (st, r) = i
            .cmd(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
                "belegart": "rechnung", "issuer": "Beispiel Software", "belegdatum": "2026-04-01", "rechnung_erhalten_am": "2026-04-01", "rechnungsnummer": nr,
                "supply_sections": [{ "first_day": "2026-03-01", "last_day": "2026-03-31" }, { "first_day": "2026-04-01", "last_day": "2026-04-30" }],
                "rows": [{ "category": kategorie, "netto": "60.00", "steuersatz": "19" }] } }))
            .await;
        assert_eq!(st, status, "{nr}: {r}");
        if status == 422 {
            assert!(r["next_step"].as_str().unwrap().contains("Abschnitt"), "{r}");
        }
    }
    i.ende().await;
}

/// An expense paid before its invoice (catalog re-eingang-034; kb buchfuehrung/belegfunktion-und-
/// aufbewahrung.md, "Ausgabe bezahlt, Rechnung folgt"): gross without Vorsteuer in May, the invoice of
/// July takes the tax to the Vorsteuer in July and owes nothing more; never for a supplier abroad or a
/// supply still to come. In the Einnahmenüberschussrechnung of the same year the gross is split, and a
/// fee the bank kept is an expense of its own (ja-euer-029).
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_expense_whose_invoice_follows() {
    let i = start("2026-05-19T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mail = "rechnung-folgt@example.org";
    let (t, m) = i.mandant(mail, "natuerliche_person", "soll", false).await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-01-01", "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[("2026-05-18", "-238.00", "Beratung Muster KG", "Beratung Mai")],
        )
        .await;
    let vorgang = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
        .await["case_id"]
        .clone();
    let antwort = |seat: Value, supply: &str| {
        json!({ "bank_transaction_id": u[0], "answer": "beleg_folgt", "category": "beratung", "supplier_seat": seat, "supply_to": supply,
            "eigenbeleg": { "rationale": "Rechnung angefordert", "empfaenger": "Beratung Muster KG", "zweck": "Beratung im Mai" } })
    };
    for (seat, supply) in [
        (Value::Null, "2026-05-18"),
        (json!("eu"), "2026-05-18"),
        (json!("inland"), "2026-09-30"),
    ] {
        let (st, r) = i.cmd(&t, &m, "bank_transaction.clarify", antwort(seat, supply)).await;
        assert_eq!(st, 422, "{r}");
        // Paid before the supply: every way out is named, by the fact that decides between them
        // (kb "Ausgabe bezahlt, Rechnung folgt", Nummer 1).
        if supply == "2026-09-30" {
            let next = r["next_step"].as_str().unwrap_or_default();
            for way in ["supply_to", "prepayment_for", "ohne Kategorie"] {
                assert!(next.contains(way), "{way}: {r}");
            }
        }
    }
    i.ok(
        &t,
        &m,
        "bank_transaction.clarify",
        antwort(json!("inland"), "2026-05-18"),
    )
    .await;
    assert!(kz_leer(&i, &t, &m, "ustva-2026-05", "66").await);
    let t = i.uhr("2026-07-06T10:00:00Z", mail).await;
    let bel = i.beleg(&t, &m, "RF-1").await;
    let e = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "case_id": vorgang, "belegdaten": {
            "belegart": "rechnung", "issuer": "Beratung Muster KG", "belegdatum": "2026-07-03", "leistungsdatum": "2026-05-18",
            "rechnung_erhalten_am": "2026-07-06", "rechnungsnummer": "RF-1",
            "rows": [{ "category": "beratung", "netto": "200.00", "steuersatz": "19" }] } }))
        .await;
    assert_eq!(i.posten(&t, &m, &e["buchung_id"]).await["remainder"], "0.00");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "66").await["exakt"]), b("38.00"));
    assert!(kz_leer(&i, &t, &m, "ustva-2026-05", "66").await, "never back into May");
    let konto = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": e["buchung_id"] }))
        .await["rows"][0]["konto"]
        .clone();
    let konto = konto.as_str().unwrap();
    i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": format!("zeile.{konto}"), "wert": "53", "reason": "Angabe der Inhaberin" })).await;
    let zeile = async |nr: u64| {
        i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["nr"] == nr)
            .map(|z| dec(&z["wert"]))
            .unwrap_or_default()
    };
    assert_eq!((zeile(53).await, zeile(58).await), (b("200.00"), b("38.00")));
    // ja-euer-033, number 4: an Anzahlung whose invoice does not come counts gross in the year of the payment,
    // once the person said which line the later expense belongs to.
    let u = i
        .liefern(&t, &m, &k, &[("2026-06-18", "-59.50", "Werkzeug Muster", "Anzahlung")])
        .await;
    i.ok(
        &t,
        &m,
        "bank_transaction.clarify",
        json!({ "bank_transaction_id": u[0], "answer": "beleg_folgt", "prepayment_for": "goods" }),
    )
    .await;
    let r = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    let text = r.to_string();
    let at = text.find("zeile.prepayment.").unwrap_or_else(|| panic!("{r}"));
    let frage = &text[at..at + "zeile.prepayment.".len() + 36];
    assert_eq!(zeile(52).await, b("0"));
    i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": 2026, "zeile": frage, "wert": "52", "reason": "Angabe der Inhaberin" })).await;
    assert_eq!(zeile(52).await, b("59.50"));
    // 119.00 received less 1.50 the bank kept.
    let (s, p) = i
        .erfassen(
            &t,
            &m,
            "AR-9",
            "2026-07-01",
            "erloes_inland_19",
            "100.00",
            Some("19"),
            "noch_offen",
        )
        .await;
    assert_eq!(s, 200, "{p}");
    let u = i
        .liefern(&t, &m, &k, &[("2026-07-05", "117.50", "Kunde Muster", "AR-9")])
        .await;
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[0], "posten": [p["buchung_id"]], "difference": "bankgebuehr" }),
    )
    .await;
    assert_eq!(
        (zeile(15).await, zeile(17).await, zeile(61).await),
        (b("100.00"), b("19.00"), b("1.50"))
    );
    i.ende().await;
}

/// An expense of December 2025 whose invoice follows in January 2026 (kb, "Ausgabe bezahlt, Rechnung folgt", 2, 3, 5):
/// captured outside its case it is asked about, never a second expense; another payment of the day of the set-off
/// still counts in the Einnahmenüberschussrechnung; it is listed until then.
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_invoice_that_follows_is_found_and_settles_only_its_payment() {
    let i = start("2026-01-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.neu("folgt-folgejahr@example.org", "natuerliche_person").await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat",
        "kleinunternehmer": false, "gewinnermittlung": "einnahmenueberschuss" }),
    )
    .await;
    i.ok(&t, &m, "organkreis.answer", json!({ "answer": "nein" })).await;
    let k = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Geschäftskonto", "iban": iban(1), "opening_balance": "10000.00", "opened_on": "2025-01-01" }),
        )
        .await["bank_account_id"]
        .as_str()
        .unwrap()
        .to_string();
    let folgt = async |tag: &str, betrag: &str, name: &str| {
        let u = i.liefern(&t, &m, &k, &[(tag, betrag, name, "Beratung")]).await;
        i.ok(&t, &m, "bank_transaction.clarify", json!({ "bank_transaction_id": u[0], "answer": "beleg_folgt", "category": "beratung", "supplier_seat": "inland", "supply_to": tag,
            "eigenbeleg": { "rationale": "Rechnung angefordert", "empfaenger": name, "zweck": "Beratung" } })).await;
        i.q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
            .await["case_id"]
            .clone()
    };
    let fall = folgt("2025-12-18", "-238.00", "Beratung Muster KG").await;
    let hinweis =
        async || i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-01" })).await["notices"].to_string();
    assert!(
        hinweis().await.contains("Beratung Muster KG"),
        "listed before the Voranmeldung"
    );
    let erfassen = async |nr: &str, netto: &str, issuer: &str, extra: Value| {
        let bel = i.beleg(&t, &m, nr).await;
        let mut p = json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": issuer, "belegdatum": "2026-01-11",
            "leistungsdatum": "2025-12-18", "rechnung_erhalten_am": "2026-01-11", "rechnungsnummer": nr, "rows": [{ "category": "beratung", "netto": netto, "steuersatz": "19" }] } });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        i.cmd(&t, &m, "buchung.record", p).await
    };
    // Outside the case, by name or by amount.
    for (nr, netto, issuer) in [
        ("RG-1", "400.00", "Beratung Muster KG"),
        ("RG-2", "200.00", "Andere GmbH"),
    ] {
        let (s, r) = erfassen(nr, netto, issuer, json!({})).await;
        assert_eq!((s, &r["retry_payload"]["case_id"]), (422, &fall), "{r}");
    }
    let (s, r) = erfassen("RG-3", "200.00", "Andere GmbH", json!({ "not_paid_before": true })).await;
    assert_eq!(s, 200, "an expense of its own: {r}");
    let (s, r) = erfassen("RG-4", "400.00", "Beratung Muster KG", json!({ "case_id": fall })).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(i.posten(&t, &m, &r["buchung_id"]).await["remainder"], "238.00");
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": r["buchung_id"] }], "date": "2026-01-11", "weg": "bank" }),
    )
    .await;
    let konto = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await["rows"][0]["konto"]
        .clone();
    for jahr in [2025, 2026] {
        i.ok(&t, &m, "filing.set_input", json!({ "meldungsart": "einnahmenueberschussrechnung", "year": jahr, "zeile": format!("zeile.{}", konto.as_str().unwrap()), "wert": "53", "reason": "Angabe der Inhaberin" })).await;
    }
    let e = i.q(&t, &m, "euer.get", json!({ "year": 2026 })).await;
    let zeile = |nr: u64| {
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|z| z["nr"] == nr)
            .map(|z| dec(&z["wert"]))
            .unwrap_or_default()
    };
    assert_eq!(
        (zeile(53), zeile(58)),
        (b("200.00"), b("38.00")),
        "the other payment of that day: {e}"
    );
    assert!(!hinweis().await.contains("Beratung Muster KG"));
    i.ende().await;
}

/// A paid expense whose invoice follows is listed before the Voranmeldung but does not hold it (kb
/// buchfuehrung/belegfunktion-und-aufbewahrung.md, "Ausgabe bezahlt, Rechnung folgt", Nummer 1: no
/// amount in the Voranmeldung, "steht in der Liste vor jeder Voranmeldung"; Nummer 7: such a Posten
/// "hält sie aber nicht auf"); nor does a payment before the supply booked as a geleistete Anzahlung
/// (Nummer 1: "Ist die Leistung noch nicht erbracht, wird eine geleistete Anzahlung gebucht"); a bank
/// line nobody clarified still needs resolving or a reason.
#[tokio::test(flavor = "multi_thread")]
async fn an_expense_whose_invoice_follows_does_not_hold_the_voranmeldung() {
    let i = start("2026-07-02T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("folgt-frei@example.org", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                ("2026-06-18", "-238.00", "Beratung Muster KG", "Beratung"),
                ("2026-06-19", "-59.50", "Unbekannt Muster", "Lastschrift"),
                ("2026-06-20", "-119.00", "Abo Muster GmbH", "Abo Juli"),
            ],
        )
        .await;
    i.ok(&t, &m, "bank_transaction.clarify", json!({ "bank_transaction_id": u[0], "answer": "beleg_folgt", "category": "beratung", "supplier_seat": "inland",
        "supply_to": "2026-06-18", "eigenbeleg": { "rationale": "Rechnung angefordert", "empfaenger": "Beratung Muster KG", "zweck": "Beratung" } })).await;
    i.ok(
        &t,
        &m,
        "bank_transaction.clarify",
        json!({ "bank_transaction_id": u[2], "answer": "beleg_folgt", "prepayment_for": "service" }),
    )
    .await;
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-06" })).await;
    let offen: Vec<&Value> = l["open_bank_transactions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| &b["bank_transaction_id"])
        .collect();
    assert_eq!(offen, [&json!(u[1])], "only the unclear line: {l}");
    assert_eq!(l["release_missing"]["code"], "bankumsaetze_bestaetigen", "{l}");
    assert!(l["notices"].to_string().contains("Beratung Muster KG"), "listed: {l}");
    i.ende().await;
}

/// An open question how the books of a Bankkonto start (opening balance not booked) does not hold
/// a Voranmeldung from the day the Bankkonto opens: the opening balance is no Buchung and no
/// Umsatz (kb jahresabschluss/jahreswechsel-eroeffnung-und-festschreibung.md, "Einstieg während des
/// Geschäftsjahrs", "keine Buchung, die das Gesetz kennt"); what it keeps open is the Abstimmung of
/// the Bankkonto and the Abschluss ("Folgen für die Software", Einstieg während des Jahres). For a
/// period with days before the opening it still holds: the movements before the start belong in its
/// Voranmeldung ("die Bewegungen vor dem Einstieg fehlen sonst ... in den Voranmeldungen").
#[tokio::test(flavor = "multi_thread")]
async fn an_open_opening_balance_question_holds_the_abschluss_not_the_voranmeldung() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("anfangssaldo-frei@example.org", "juristische_person", "soll", false)
        .await;
    i.ok(
        &t,
        &m,
        "bank_account.create",
        json!({ "name": "Geschäftskonto", "iban": iban(1), "opening_balance": "10000.00", "opened_on": "2026-11-01" }),
    )
    .await;
    let frage = async || {
        let e = i.q(&t, &m, "inbox.list", json!({})).await;
        e["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["state"] == "rueckfrage")
            .count()
    };
    assert_eq!(frage().await, 1, "the question stays open");
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-11" })).await;
    assert!(l["open_cases"].as_array().unwrap().is_empty(), "{l}");
    assert_ne!(l["release_missing"]["code"], "vorgaenge_bestaetigen", "{l}");
    let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
    let bank = w["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["schluessel"] == "bank")
        .unwrap_or_else(|| panic!("{w}"));
    assert_eq!(
        (bank["stand"].as_str(), dec(&bank["amount"])),
        (Some("offen"), b("-10000.00")),
        "{w}"
    );
    // A second Bankkonto opened in the middle of the period: the days before it are not in the books.
    i.ok(
        &t,
        &m,
        "bank_account.create",
        json!({ "name": "Zweitkonto", "iban": iban(2), "opening_balance": "500.00", "opened_on": "2026-11-15" }),
    )
    .await;
    assert_eq!(frage().await, 2);
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-11" })).await;
    assert_eq!(l["open_cases"].as_array().unwrap().len(), 1, "{l}");
    assert_eq!(l["release_missing"]["code"], "vorgaenge_bestaetigen", "{l}");
    i.ende().await;
}

/// A payment of 2026-06-18 booked as an expense of Beratung whose invoice follows; its case.
async fn expense_to_follow(i: &I, t: &str, m: &str, amount: &str, name: &str) -> Value {
    let k = i.bankkonto(t, m).await;
    let u = i.liefern(t, m, &k, &[("2026-06-18", amount, name, "Beratung")]).await;
    i.ok(t, m, "bank_transaction.clarify", json!({ "bank_transaction_id": u[0], "answer": "beleg_folgt", "category": "beratung", "supplier_seat": "inland",
        "supply_to": "2026-06-18", "eigenbeleg": { "rationale": "Rechnung angefordert", "empfaenger": name, "zweck": "Beratung" } })).await;
    i.q(t, m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
        .await["case_id"]
        .clone()
}

fn its_invoice(beleg: &Value, nr: &str, issuer: &str, extra: Value) -> Value {
    let mut p = json!({ "beleg_id": beleg["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": issuer, "belegdatum": "2026-06-30",
        "leistungsdatum": "2026-06-18", "rechnung_erhalten_am": "2026-06-30", "rechnungsnummer": nr,
        "rows": [{ "category": "beratung", "netto": "200.00", "steuersatz": "19" }] } });
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    p
}

/// The open question on the 62.00 paid more than the invoice `nr` asks.
async fn over_payment_asked(i: &I, t: &str, m: &str, nr: &str) -> Option<Value> {
    difference_asked(i, t, m, nr, "62,00").await
}

/// The open question on `amount` paid more than the invoice `nr` asks.
async fn difference_asked(i: &I, t: &str, m: &str, nr: &str, amount: &str) -> Option<Value> {
    let inbox = i.q(t, m, "inbox.list", json!({})).await;
    for c in inbox["rows"].as_array().unwrap() {
        let v = i.q(t, m, "case.get", json!({ "case_id": c["case_id"] })).await;
        for q in v["questions"].as_array().unwrap() {
            if q["state"] == "offen"
                && q["question"]
                    .as_str()
                    .is_some_and(|q| q.contains(amount) && q.contains(nr))
            {
                return Some(q["question_id"].clone());
            }
        }
    }
    None
}

/// Paid more than the invoice asks (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Ausgabe bezahlt, Rechnung
/// folgt", 3): asked in a case of its own, the booked case stays booked before and after the answer.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_question_of_an_over_payment_leaves_the_case_booked() {
    let i = start("2026-07-01T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("ueberzahlt@example.org", "juristische_person", "soll", false)
        .await;
    let case = expense_to_follow(&i, &t, &m, "-300.00", "Planung Muster").await;
    let bel = i.beleg(&t, &m, "UE-1").await;
    let record = its_invoice(&bel, "UE-1", "Planung Muster", json!({ "case_id": case }));
    i.ok(&t, &m, "buchung.record", record.clone()).await;
    let state = async || i.q(&t, &m, "case.get", json!({ "case_id": case })).await["state"].clone();
    assert_eq!(state().await, "gebucht");
    let asked = over_payment_asked(&i, &t, &m, "UE-1").await.expect("asked");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": asked, "answer": "credit" }),
    )
    .await;
    assert_eq!(state().await, "gebucht");
    let (s, r) = i.cmd(&t, &m, "buchung.record", record).await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    // The invoice reversed: there is no difference to ask about.
    let (t, m) = i
        .mandant("ueberzahlt-storno@example.org", "juristische_person", "soll", false)
        .await;
    let case = expense_to_follow(&i, &t, &m, "-300.00", "Planung Muster").await;
    let bel = i.beleg(&t, &m, "UE-2").await;
    let record = its_invoice(&bel, "UE-2", "Planung Muster", json!({ "case_id": case }));
    let e = i.ok(&t, &m, "buchung.record", record.clone()).await;
    let asked = over_payment_asked(&i, &t, &m, "UE-2").await;
    assert!(asked.is_some());
    // A correction is no Storno of the invoice: the question stays and follows the new Buchung.
    let c = i
        .ok(
            &t,
            &m,
            "buchung.correct",
            json!({ "buchung_id": e["buchung_id"], "neu": { "erfassung": record } }),
        )
        .await;
    assert_eq!(over_payment_asked(&i, &t, &m, "UE-2").await, asked);
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": c["buchung_id"] }))
        .await;
    assert_eq!(over_payment_asked(&i, &t, &m, "UE-2").await, None);
    i.ende().await;
}

/// A correction of a paid invoice clears against its payments again (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
/// "Ausgabe bezahlt, Rechnung folgt", 3; banking/zahlungsabgleich-und-offene-posten.md): the payment before the
/// invoice is set off with the corrected amount and the question shows the current difference; a bank payment pays
/// the new Buchung.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_corrected_invoice_is_cleared_against_its_payments_again() {
    let i = start("2026-07-01T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("korrigiert-bezahlt@example.org", "juristische_person", "soll", false)
        .await;
    let case = expense_to_follow(&i, &t, &m, "-300.00", "Planung Muster").await;
    let bel = i.beleg(&t, &m, "UE-9").await;
    let record = its_invoice(&bel, "UE-9", "Planung Muster", json!({ "case_id": case }));
    let mut id = i.ok(&t, &m, "buchung.record", record.clone()).await["buchung_id"].clone();
    let asked = over_payment_asked(&i, &t, &m, "UE-9").await.expect("asked");
    // (netto, remainder, difference asked): same amounts, less, more than paid.
    for (netto, remainder, difference) in [
        ("200.00", "0.00", Some("62,00")),
        ("210.00", "0.00", Some("50,10")),
        ("260.00", "9.40", None),
    ] {
        let mut r = record.clone();
        r["belegdaten"]["rows"][0]["netto"] = json!(netto);
        id = i
            .ok(
                &t,
                &m,
                "buchung.correct",
                json!({ "buchung_id": id, "neu": { "erfassung": r } }),
            )
            .await["buchung_id"]
            .clone();
        assert_eq!(i.posten(&t, &m, &id).await["remainder"], remainder, "{netto}");
        // None: no open question names the invoice.
        assert_eq!(
            difference_asked(&i, &t, &m, "UE-9", difference.unwrap_or("")).await,
            difference.map(|_| asked.clone()),
            "{netto}"
        );
    }
    // Paid by bank, then corrected.
    let bel = i.beleg(&t, &m, "UE-10").await;
    let record = its_invoice(&bel, "UE-10", "Andere GmbH", json!({}));
    let id = i.ok(&t, &m, "buchung.record", record.clone()).await["buchung_id"].clone();
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": id }], "date": "2026-06-30", "weg": "bank" }),
    )
    .await;
    let c = i
        .ok(
            &t,
            &m,
            "buchung.correct",
            json!({ "buchung_id": id, "neu": { "erfassung": record } }),
        )
        .await;
    assert_eq!(i.posten(&t, &m, &c["buchung_id"]).await["remainder"], "0.00");
    // Paid by bank, then corrected from the Belegdaten: the invoice is corrected, not the payment citing its Beleg.
    let bel = i.beleg(&t, &m, "UE-11").await;
    let record = its_invoice(&bel, "UE-11", "Andere GmbH", json!({}));
    let id = i.ok(&t, &m, "buchung.record", record.clone()).await["buchung_id"].clone();
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": id }], "date": "2026-06-30", "weg": "bank" }),
    )
    .await;
    let mut d = record["belegdaten"].clone();
    d["rows"][0]["netto"] = json!("210.00");
    let c = i
        .ok(
            &t,
            &m,
            "beleg_data.correct",
            json!({ "beleg_id": bel["beleg_id"], "belegdaten": d, "korrektur_buchen": true }),
        )
        .await;
    assert!(c["buchung_id"].is_string(), "{c}");
    assert_eq!(i.posten(&t, &m, &c["buchung_id"]).await["remainder"], "11.90");
    i.ende().await;
}

/// The invoice captured into the case of its payment closes the case it arrived in: it is not booked a second time
/// (kb, same section, 2); reversed, it is there again.
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_invoice_captured_into_the_case_of_its_payment_leaves_no_open_case() {
    let i = start("2026-07-01T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("eigener-vorgang@example.org", "juristische_person", "soll", false)
        .await;
    let case = expense_to_follow(&i, &t, &m, "-238.00", "Beratung Muster KG").await;
    let bel = i.beleg(&t, &m, "EV-1").await;
    let own = || its_invoice(&bel, "EV-1", "Beratung Muster KG", json!({}));
    let (s, r) = i.cmd(&t, &m, "buchung.record", own()).await;
    assert_eq!((s, &r["retry_payload"]["case_id"]), (422, &case), "{r}");
    let e = i
        .ok(
            &t,
            &m,
            "buchung.record",
            its_invoice(&bel, "EV-1", "Beratung Muster KG", json!({ "case_id": case })),
        )
        .await;
    let state = async || i.q(&t, &m, "case.get", json!({ "case_id": bel["case_id"] })).await["state"].clone();
    assert_eq!(state().await, "erledigt_ohne_buchung");
    let (s, r) = i.cmd(&t, &m, "buchung.record", own()).await;
    assert_eq!((s, r["code"].as_str()), (409, Some("conflict")), "{r}");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "66").await["exakt"]), b("38.00"));
    i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": e["buchung_id"] }))
        .await;
    assert_ne!(state().await, "erledigt_ohne_buchung");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            its_invoice(&bel, "EV-1", "Beratung Muster KG", json!({ "not_paid_before": true })),
        )
        .await;
    assert_eq!(s, 200, "an expense of its own after all: {r}");
    i.ende().await;
}

/// "Not that payment" says nothing on the own Anzahlungen to the supplier, and `prepayments: []` nothing on an
/// expense whose invoice follows (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG: the Vorsteuer of an Anzahlung is deducted once).
#[tokio::test(flavor = "multi_thread")]
async fn slow_no_to_an_expense_that_follows_still_asks_for_the_anzahlung() {
    let i = start("2026-07-01T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("folgt-und-anzahlung@example.org", "juristische_person", "soll", false)
        .await;
    let case = expense_to_follow(&i, &t, &m, "-238.00", "Andere GmbH").await;
    let bel = i.beleg(&t, &m, "FA-1").await;
    let la = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "prepayment_for": "service", "belegdaten": {
            "belegart": "rechnung", "issuer": "Beratung Muster KG", "belegdatum": "2026-06-01", "leistungsdatum": "2026-06-18",
            "rechnung_erhalten_am": "2026-06-01", "rechnungsnummer": "FA-1", "rows": [{ "category": "beratung", "netto": "100.00", "steuersatz": "19" }] } }))
        .await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": la["buchung_id"] }], "date": "2026-06-02", "weg": "bank" }),
    )
    .await;
    let bel = i.beleg(&t, &m, "FA-2").await;
    let record = |extra: Value| its_invoice(&bel, "FA-2", "Beratung Muster KG", extra);
    for extra in [json!({}), json!({ "prepayments": [] })] {
        let (s, r) = i.cmd(&t, &m, "buchung.record", record(extra)).await;
        assert_eq!((s, &r["retry_payload"]["case_id"]), (422, &case), "{r}");
    }
    let (s, r) = i
        .cmd(&t, &m, "buchung.record", record(json!({ "not_paid_before": true })))
        .await;
    assert!(s == 200 && r["question_id"].is_string(), "the Anzahlung is asked: {r}");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": r["question_id"], "answer": "anzahlung_gehoert_dazu" }),
    )
    .await;
    assert_eq!(
        dec(&i.kz(&t, &m, "ustva-2026-06", "66").await["exakt"]),
        b("38.00"),
        "the tax of both once"
    );
    i.ende().await;
}

/// A Beleg is booked into the case it belongs to: named under another case that holds a Beleg of
/// its own (by a capture or a manual Buchung), it is refused with its own case as the next step, and
/// nothing is booked. (A case without a Beleg takes the one that arrives:
/// `anzahlung_vor_der_anzahlungsrechnung`.)
#[tokio::test(flavor = "multi_thread")]
async fn a_beleg_is_not_booked_into_another_case_with_a_beleg() {
    let i = start("2026-04-02T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("fremder-vorgang@example.org", "juristische_person", "soll", false)
        .await;
    let k1 = i.beleg(&t, &m, "K-1").await;
    let k4 = i.beleg(&t, &m, "K-4").await;
    let capture = |case: &Value| {
        json!({ "beleg_id": k4["beleg_id"], "case_id": case, "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Beratung Muster KG", "belegdatum": "2026-04-01", "leistungsdatum": "2026-04-01",
            "rechnung_erhalten_am": "2026-04-02", "rechnungsnummer": "K-4",
            "rows": [{ "category": "beratung", "netto": "100.00", "steuersatz": "19" }] } })
    };
    let post = json!({ "date": "2026-04-01", "text": "Beratung", "belege": [k4["beleg_id"]], "case_id": k1["case_id"],
        "rows": [{ "konto": "6815", "seite": "soll", "amount": "100.00" }, { "konto": "1800", "seite": "haben", "amount": "100.00" }] });
    for (name, p) in [("buchung.record", capture(&k1["case_id"])), ("buchung.post", post)] {
        let (st, r) = i.cmd(&t, &m, name, p).await;
        assert_eq!((st, r["code"].as_str()), (422, Some("validation")), "{name}: {r}");
        assert!(
            r["next_step"]
                .as_str()
                .unwrap()
                .contains(k4["case_id"].as_str().unwrap()),
            "{name}: {r}"
        );
    }
    assert_eq!(
        i.q(&t, &m, "journal.list", json!({})).await["total"],
        0,
        "nothing booked"
    );
    i.ok(&t, &m, "buchung.record", capture(&k4["case_id"])).await;
    i.ende().await;
}

/// The supplier's Endrechnung (catalog op-anzahlung-016, -017, -018; kb anzahlung-und-
/// schlussrechnung-sonderfaelle.md, Abschnitt 5; § 15 Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt 15.3 Abs. 5
/// UStAE): an invoice of a supplier with an own Anzahlung open asks whether it belongs; linked, the
/// Vorsteuer is only the tax on the rest (also when the invoice did not deduct it), the Anzahlung
/// Konto is cleared and the expense carries the whole Entgelt; a deduction without a recorded own
/// Anzahlung is refused.
#[tokio::test(flavor = "multi_thread")]
async fn slow_endrechnung_des_lieferanten() {
    let i = start("2026-04-02T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("endrechnung@example.org", "juristische_person", "soll", false)
        .await;
    // op-anzahlung-018: a deduction no own payment stands behind.
    let bel = i.beleg(&t, &m, "LE-19").await;
    let (st, r) = i
        .cmd(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "deducted_on_invoice": "2380.00", "belegdaten": {
            "belegart": "rechnung", "issuer": "Beratung Muster KG", "belegdatum": "2026-03-31", "leistungsdatum": "2026-03-31",
            "rechnung_erhalten_am": "2026-04-02", "rechnungsnummer": "LE-19",
            "rows": [{ "category": "beratung", "netto": "6000.00", "steuersatz": "19" }] } }))
        .await;
    assert_eq!(st, 422, "{r}");
    // The own Anzahlung: its invoice (a sonstige Leistung) and its payment.
    let bel = i.beleg(&t, &m, "LA-17").await;
    let la = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "prepayment_for": "service", "belegdaten": {
            "belegart": "rechnung", "issuer": "Beratung Muster KG", "belegdatum": "2026-04-02", "leistungsdatum": "2026-05-31",
            "rechnung_erhalten_am": "2026-04-02", "rechnungsnummer": "LA-17",
            "rows": [{ "category": "beratung", "netto": "2000.00", "steuersatz": "19" }] } }))
        .await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": la["buchung_id"] }], "date": "2026-04-02", "weg": "bank" }),
    )
    .await;
    let vst = |x: Value| dec(&x["exakt"]);
    assert_eq!(vst(i.kz(&t, &m, "ustva-2026-04", "66").await), b("380.00"));
    // op-anzahlung-017: the Endrechnung does not deduct; asked, then linked.
    let t = i.uhr("2026-06-03T10:00:00Z", "endrechnung@example.org").await;
    let bel = i.beleg(&t, &m, "LE-20").await;
    let erf = json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
        "belegart": "rechnung", "issuer": "Beratung Muster KG", "belegdatum": "2026-05-31", "leistungsdatum": "2026-05-31",
        "rechnung_erhalten_am": "2026-06-03", "rechnungsnummer": "LE-20",
        "rows": [{ "category": "beratung", "netto": "6000.00", "steuersatz": "19" }] } });
    let r = i.ok(&t, &m, "buchung.record", erf).await;
    assert!(r["buchung_id"].is_null(), "a Rückfrage: {r}");
    let rf = r["question_id"].clone();
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": rf, "answer": "anzahlung_gehoert_dazu" }),
        )
        .await;
    assert!(a["buchung_id"].is_string(), "{a}");
    assert_eq!(
        vst(i.kz(&t, &m, "ustva-2026-06", "66").await),
        b("760.00"),
        "only the tax on the rest"
    );
    assert_eq!(
        i.q(
            &t,
            &m,
            "konto.ledger_sheet",
            json!({ "konto": "1300", "bis": "2026-06-30" })
        )
        .await["closing_balance"],
        "0.00",
        "the Anzahlung Konto is cleared"
    );
    assert_eq!(
        i.q(
            &t,
            &m,
            "konto.ledger_sheet",
            json!({ "konto": "6825", "bis": "2026-06-30" })
        )
        .await["closing_balance"],
        "6000.00",
        "the expense carries the whole Entgelt"
    );
    assert_eq!(
        i.q(
            &t,
            &m,
            "konto.ledger_sheet",
            json!({ "konto": "3300", "bis": "2026-06-30" })
        )
        .await["closing_balance"],
        "-4760.00",
        "owed is the rest"
    );
    i.ende().await;
}

fn zeile_auf(bu: &Value, konto: &str) -> Option<Betrag> {
    bu["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["konto"] == konto)
        .map(|z| dec(&z["amount"]))
        .reduce(|a, b| a + b)
}

/// The checks and inputs of the capture of #124 (cases tests/cases/ausgaben/eingangsrechnung.toml,
/// mitbenutzung.toml): an invoice with German tax and a foreign USt-IdNr. asks for the issuer's
/// seat (abroad: not booked, at home: booked); a PDF invoice of an issuer at home for a service of
/// 2028 is refused with `validation` unless the person names a way; an asset of 600.00 asks for
/// the choice of the year and is booked on 0670 after "sofortabzug", one of 1,200.00 on 0690;
/// mixed use of an Einzelunternehmer books the business share and the rest on 2101, a GmbH is
/// refused.
#[tokio::test(flavor = "multi_thread")]
async fn eingangsrechnung_checks_and_inputs_at_capture() {
    let i = start("2028-03-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("eingang5@example.org", "natuerliche_person", "soll", false)
        .await;
    let zeile = |netto: &str| json!({ "category": "buerobedarf", "netto": netto, "steuersatz": "19" });
    let erfasse = |nr: &str, beleg: &Value, zeilen: Value, extra: Value| {
        let mut p = json!({ "beleg_id": beleg["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": format!("Muster Lieferant {nr}"), "belegdatum": "2028-03-02",
            "leistungsdatum": "2028-03-01", "rechnungsnummer": nr, "rechnung_erhalten_am": "2028-03-02",
            "rows": zeilen } });
        for (k, v) in extra.as_object().unwrap() {
            if k == "issuer_steuernummer" {
                p["belegdaten"][k] = v.clone();
            } else {
                p[k] = v.clone();
            }
        }
        p
    };
    // The seat: a USt-IdNr. of another member state asks; "eu" books nothing, "inland" books.
    for (nr, antwort, gebucht) in [("S-1", "eu", false), ("S-2", "inland", true)] {
        let bel = i.beleg(&t, &m, nr).await;
        let r = i
            .ok(
                &t,
                &m,
                "buchung.record",
                erfasse(
                    nr,
                    &bel,
                    json!([zeile("100.00")]),
                    json!({ "issuer_steuernummer": "IE9999999XX", "e_rechnung_weg": "objektiver_nachweis" }), // leakguard: allow
                ),
            )
            .await;
        assert!(r["buchung_id"].is_null() && r["question_id"].is_string(), "{nr}: {r}");
        let a = i
            .ok(
                &t,
                &m,
                "question.answer",
                json!({ "question_id": r["question_id"], "answer": antwort }),
            )
            .await;
        assert_eq!(a["buchung_id"].is_string(), gebucht, "{nr}: {a}");
    }
    // The format: a PDF of an issuer at home for a service of 2028.
    let bel = i.beleg(&t, &m, "F-1").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            erfasse("F-1", &bel, json!([zeile("1000.00")]), json!({})),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    assert!(r["detail"].as_str().unwrap().contains("E-Rechnung"), "{r}");
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            erfasse(
                "F-1",
                &bel,
                json!([zeile("1000.00")]),
                json!({ "e_rechnung_weg": "uebergangsregel_angenommen" }),
            ),
        )
        .await;
    assert!(codes(&r).contains(&"e_rechnung_fehlt".to_string()), "{r}");
    let weg = json!({ "e_rechnung_weg": "objektiver_nachweis" });
    // An asset of 600.00: the choice of the year first, then 0670; 1,200.00 on 0690; 200.00 an expense.
    let mut gut = zeile("600.00");
    gut["wirtschaftsgut"] = json!({ "selbstaendig_nutzbar": true });
    let bel = i.beleg(&t, &m, "A-1").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            erfasse("A-1", &bel, json!([gut]), weg.clone()),
        )
        .await;
    assert!(r["question_id"].is_string(), "{r}");
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": r["question_id"], "answer": "sofortabzug" }),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": a["buchung_id"] }))
        .await;
    assert_eq!(zeile_auf(&bu, "0670"), Some(b("600.00")), "{bu}");
    for (nr, netto, konto) in [("A-2", "1200.00", "0690"), ("A-3", "200.00", "6815")] {
        let mut gut = zeile(netto);
        gut["wirtschaftsgut"] = json!({ "selbstaendig_nutzbar": true, "kind": "computerhardware" });
        let bel = i.beleg(&t, &m, nr).await;
        let r = i
            .ok(&t, &m, "buchung.record", erfasse(nr, &bel, json!([gut]), weg.clone()))
            .await;
        let bu = i
            .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
            .await;
        assert_eq!(zeile_auf(&bu, konto), Some(b(netto)), "{nr}: {bu}");
    }
    // Mixed use: 60 percent of a telephone contract; the rest is a withdrawal.
    let mut tel = zeile("100.00");
    tel["mitbenutzung"] = json!({ "kind": "laufend", "unternehmensanteil": "60" });
    let bel = i.beleg(&t, &m, "M-1").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            erfasse("M-1", &bel, json!([tel.clone()]), weg.clone()),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_eq!(
        (zeile_auf(&bu, "6815"), zeile_auf(&bu, "1406"), zeile_auf(&bu, "2101")),
        (Some(b("60.00")), Some(b("11.40")), Some(b("47.60"))),
        "{bu}"
    );
    let (tg, mg) = i
        .mandant("eingang5-gmbh@example.org", "juristische_person", "soll", false)
        .await;
    let bel = i.beleg(&tg, &mg, "M-2").await;
    let (s, r) = i
        .cmd(&tg, &mg, "buchung.record", erfasse("M-2", &bel, json!([tel]), weg))
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ende().await;
}

/// A desk of 952.00 with 152.00 tax shown, bought by a Kleinunternehmer (line without a rate).
fn tisch(gut: Value) -> Value {
    json!({ "category": "buerobedarf", "brutto": "952.00", "steuerschluessel": "VST_KEINE", "wirtschaftsgut": gut })
}

fn kauf(nr: &str, beleg: &Value, rows: Value) -> Value {
    json!({ "beleg_id": beleg["beleg_id"], "paid": "noch_offen", "e_rechnung_weg": "objektiver_nachweis", "belegdaten": {
        "belegart": "rechnung", "issuer": "Muster Moebel GmbH", "belegdatum": "2026-05-12",
        "leistungsdatum": "2026-05-12", "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-05-12",
        "rows": rows } })
}

fn anlage_neu(bid: &Value, line: Option<i64>, steuer: Option<&str>) -> Value {
    let mut p = json!({ "buchung_id": bid, "name": "Schreibtisch", "lieferung": "2026-05-12", "selbstaendig_nutzbar": true, "wahl_des_jahres": "sofortabzug" });
    if let Some(l) = line {
        p["line"] = json!(l);
    }
    if let Some(s) = steuer {
        p["invoice_tax"] = json!(s);
    }
    p
}

fn gwg(x: &Value) -> (Option<String>, Betrag) {
    (x["treatment"].as_str().map(str::to_string), dec(&x["acquisition_cost"]))
}

/// The GWG limits on the Nettowert for a Mandant without Vorsteuerabzug (catalog ja-anlage-010; kb
/// buchfuehrung/hardware-gwg-nutzungsdauer.md, "Folgen für die Software"; § 6 Abs. 2 Satz 1, § 9b
/// Abs. 1 EStG, R 9b Abs. 2 Satz 1 und 2 EStR): a Kleinunternehmer books a desk of 952.00 with 152.00
/// tax shown; its Nettowert 800.00 is a GWG, written off with 952.00, in the capture and in the
/// entry of the Anlagenverzeichnis. Without the tax shown the limit is asked, not guessed; a tax
/// above the tax at the highest rate is refused.
#[tokio::test(flavor = "multi_thread")]
async fn slow_gwg_limit_on_the_net_value_without_vorsteuerabzug() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("gwg-netto@example.org", "natuerliche_person", "soll", true)
        .await;
    let bel = i.beleg(&t, &m, "G-1").await;
    for gut in [
        json!({ "selbstaendig_nutzbar": true }),
        // 152.00 is the tax at 19 percent of 952.00, the highest rate: one cent more is refused.
        json!({ "selbstaendig_nutzbar": true, "invoice_tax": "152.01" }),
    ] {
        let (s, r) = i
            .cmd(&t, &m, "buchung.record", kauf("G-1", &bel, json!([tisch(gut)])))
            .await;
        assert_eq!(s, 422, "{r}");
        assert!(r["detail"].as_str().unwrap().contains("ausgewiesene Steuer"), "{r}");
    }
    let gut = json!({ "selbstaendig_nutzbar": true, "invoice_tax": "152.00" });
    let r = i
        .ok(&t, &m, "buchung.record", kauf("G-1", &bel, json!([tisch(gut)])))
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": r["question_id"], "answer": "sofortabzug" }),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": a["buchung_id"] }))
        .await;
    assert_eq!(zeile_auf(&bu, "0670"), Some(b("952.00")), "{bu}");
    let x = i
        .ok(&t, &m, "asset.create", anlage_neu(&a["buchung_id"], None, None))
        .await;
    assert_eq!(gwg(&x), (Some("gwg".into()), b("952.00")), "{x}");
    i.ende().await;
}

/// Two desks of one capture are two entries, each by its own line and with the tax recorded for
/// it (rev-gwg42 1 and 4; § 6 Abs. 2 Satz 1 EStG: the limit is per Wirtschaftsgut).
#[tokio::test(flavor = "multi_thread")]
async fn slow_gwg_one_entry_per_purchase_line() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("gwg-zeilen@example.org", "natuerliche_person", "soll", true)
        .await;
    let gut = json!({ "selbstaendig_nutzbar": true, "invoice_tax": "152.00" });
    let bel = i.beleg(&t, &m, "G-2").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            kauf("G-2", &bel, json!([tisch(gut.clone()), tisch(gut)])),
        )
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": r["question_id"], "answer": "sofortabzug" }),
        )
        .await;
    let (s, e) = i
        .cmd(&t, &m, "asset.create", anlage_neu(&r["buchung_id"], None, None))
        .await;
    assert_eq!(s, 422, "{e}");
    assert!(e["next_step"].as_str().unwrap().contains("952,00"), "{e}");
    // A line that is no purchase line is named as such, with the purchase lines.
    let (s, e) = i
        .cmd(&t, &m, "asset.create", anlage_neu(&r["buchung_id"], Some(99), None))
        .await;
    assert_eq!(s, 422, "{e}");
    assert!(
        e["detail"]
            .as_str()
            .unwrap()
            .starts_with("Zeile 99 ist keine Zeile eines Kaufs"),
        "{e}"
    );
    let l = i.q(&t, &m, "asset.list", json!({ "year": 2026 })).await;
    let lines: Vec<i64> = l["offene_kaeufe"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["line"].as_i64().unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{l}");
    for line in lines {
        let x = i
            .ok(&t, &m, "asset.create", anlage_neu(&r["buchung_id"], Some(line), None))
            .await;
        assert_eq!(gwg(&x), (Some("gwg".into()), b("952.00")), "{x}");
    }
    i.ende().await;
}

/// A GWG or a Sammelposten captured with its kind is booked on 0670 or 0675, not on the Konto of the kind (kb
/// buchfuehrung/hardware-gwg-nutzungsdauer.md, "Konten und Buchung in SKR04 und SKR03"; § 6 Abs. 2, 2a EStG): its
/// entry is created there with the kind.
#[tokio::test(flavor = "multi_thread")]
async fn gwg_with_its_kind_is_entered_on_the_gwg_konto() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    for (wahl, konto) in [("sofortabzug", "0670"), ("sammelposten", "0675")] {
        let (t, m) = i
            .mandant(
                &format!("gwg-art-{wahl}@example.org"),
                "juristische_person",
                "soll",
                false,
            )
            .await;
        let bel = i.beleg(&t, &m, "G-4").await;
        let row = json!({ "category": "buerobedarf", "netto": "600.00", "steuersatz": "19",
            "wirtschaftsgut": { "selbstaendig_nutzbar": true, "kind": "computerhardware" } });
        let r = i.ok(&t, &m, "buchung.record", kauf("G-4", &bel, json!([row]))).await;
        let a = i
            .ok(
                &t,
                &m,
                "question.answer",
                json!({ "question_id": r["question_id"], "answer": wahl }),
            )
            .await;
        let bu = i
            .q(&t, &m, "buchung.get", json!({ "buchung_id": a["buchung_id"] }))
            .await;
        assert_eq!(zeile_auf(&bu, konto), Some(b("600.00")), "{bu}");
        let mut p = anlage_neu(&a["buchung_id"], None, None);
        p["wahl_des_jahres"] = json!(wahl);
        let x = i.ok(&t, &m, "asset.create", p).await;
        let treatment = if wahl == "sofortabzug" { "gwg" } else { wahl };
        assert_eq!(gwg(&x), (Some(treatment.into()), b("600.00")), "{x}");
        // Written off on the GWG or Sammelposten expense Konto, not on the kind's: the year-end check agrees.
        let schluessel = if wahl == "sofortabzug" { "gwg" } else { wahl };
        i.ok(
            &t,
            &m,
            "abschlussbuchung.adopt",
            json!({ "year": 2026, "schluessel": schluessel }),
        )
        .await;
        let w = i.q(&t, &m, "closing.workbook", json!({ "year": 2026 })).await;
        assert!(
            w.to_string()
                .contains("Das Anlagenverzeichnis stimmt mit dem Journal überein."),
            "{wahl}: {w}"
        );
    }
    i.ende().await;
}

/// A desk posted by hand by a Kleinunternehmer: the tax the invoice shows is asked as in the
/// capture, then the limit holds the Nettowert (rev-gwg42 2; ja-anlage-010).
#[tokio::test(flavor = "multi_thread")]
async fn slow_gwg_limit_of_a_purchase_posted_by_hand() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("gwg-hand@example.org", "natuerliche_person", "soll", true)
        .await;
    let bel = i.beleg(&t, &m, "G-3").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.post",
            json!({ "date": "2026-05-12", "text": "Schreibtisch", "belege": [bel["beleg_id"]], "rows": [
                { "konto": "0690", "side": "debit", "amount": "952.00" },
                { "konto": "3300", "side": "credit", "amount": "952.00" }] }),
        )
        .await;
    let (s, e) = i
        .cmd(&t, &m, "asset.create", anlage_neu(&r["buchung_id"], None, None))
        .await;
    assert_eq!(s, 422, "{e}");
    assert!(e["detail"].as_str().unwrap().contains("ausgewiesene Steuer"), "{e}");
    let x = i
        .ok(
            &t,
            &m,
            "asset.create",
            anlage_neu(&r["buchung_id"], None, Some("152.00")),
        )
        .await;
    assert_eq!(gwg(&x), (Some("gwg".into()), b("952.00")), "{x}");
    i.ende().await;
}

/// Books 6, the kinds of assets (catalog ja-anlage-047, -048, -052, -056): an activated asset without
/// its kind is refused; a Pkw goes to 0520 with the useful life of its kind; an Anlage im Bau has no
/// Abschreibung until it is completed into a Maschine by an Umbuchung that the Anlagenspiegel shows;
/// a part not usable on its own is booked on its Anlage once the remaining life is confirmed.
#[tokio::test(flavor = "multi_thread")]
async fn slow_books6_anlagearten_im_bau_und_teil() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("anlagen6@example.org", "juristische_person", "soll", false)
        .await;
    let kauf = |nr: &str, beleg: &Value, netto: &str, tag: &str, gut: Value| {
        json!({ "beleg_id": beleg["beleg_id"], "paid": "noch_offen", "e_rechnung_weg": "objektiver_nachweis", "belegdaten": {
            "belegart": "rechnung", "issuer": format!("Muster Lieferant {nr}"), "belegdatum": tag,
            "leistungsdatum": tag, "rechnungsnummer": nr, "rechnung_erhalten_am": tag,
            "rows": [{ "category": "buerobedarf", "netto": netto, "steuersatz": "19", "wirtschaftsgut": gut }] } })
    };
    let bel = i.beleg(&t, &m, "P-1").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            kauf(
                "P-1",
                &bel,
                "30000.00",
                "2026-03-10",
                json!({ "selbstaendig_nutzbar": true }),
            ),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Art"), "{r}");
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            kauf(
                "P-1",
                &bel,
                "30000.00",
                "2026-03-10",
                json!({ "selbstaendig_nutzbar": true, "kind": "pkw" }),
            ),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_eq!(zeile_auf(&bu, "0520"), Some(b("30000.00")), "{bu}");
    let pkw = i
        .ok(
            &t,
            &m,
            "asset.create",
            json!({ "buchung_id": r["buchung_id"], "name": "Pkw", "lieferung": "2026-03-10" }),
        )
        .await;
    assert_eq!(pkw["years"], 6, "{pkw}");
    // A kind without a proposal: the years the capture recorded are the entry's, not asked again.
    let bel = i.beleg(&t, &m, "S-1").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            kauf(
                "S-1",
                &bel,
                "2000.00",
                "2026-03-12",
                json!({ "selbstaendig_nutzbar": true, "kind": "bga_sonstige", "useful_life_years": 8 }),
            ),
        )
        .await;
    let s1 = i
        .ok(
            &t,
            &m,
            "asset.create",
            json!({ "buchung_id": r["buchung_id"], "name": "Regalanlage", "lieferung": "2026-03-12" }),
        )
        .await;
    assert_eq!(
        (s1["years"].as_i64(), s1["origin"].as_str()),
        (Some(8), Some("eigene_schaetzung")),
        "{s1}"
    );
    // An Anlage im Bau, completed in October.
    let bel = i.beleg(&t, &m, "B-1").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            kauf(
                "B-1",
                &bel,
                "20000.00",
                "2026-06-01",
                json!({ "selbstaendig_nutzbar": true, "kind": "maschinen_im_bau" }),
            ),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_eq!(zeile_auf(&bu, "0770"), Some(b("20000.00")), "{bu}");
    let ib = i
        .ok(
            &t,
            &m,
            "asset.create",
            json!({ "buchung_id": r["buchung_id"], "name": "Verpackungsmaschine", "lieferung": "2026-06-01" }),
        )
        .await;
    assert!(ib["years"].is_null(), "{ib}");
    let f = i
        .ok(&t, &m, "asset.complete", json!({ "asset_id": ib["asset_id"], "date": "2026-10-10", "kind": "maschine", "years": 13, "origin": "tabelle", "rationale": "AfA-Tabelle AV 5.23" }))
        .await;
    assert_eq!(
        (f["konto"].as_str(), f["years"].as_i64()),
        (Some("0440"), Some(13)),
        "{f}"
    );
    let l = i.q(&t, &m, "asset.list", json!({ "year": 2026 })).await;
    let sp = l["anlagenspiegel"].as_array().unwrap();
    let umb: Vec<Betrag> = sp
        .iter()
        .map(|z| dec(&z["umbuchungen"]))
        .filter(|x| !x.is_zero())
        .collect();
    assert_eq!(umb.iter().copied().sum::<Betrag>(), Betrag::ZERO, "{l}");
    assert_eq!(umb.len(), 2, "{l}");
    // A part of the Pkw: the remaining life is asked, then booked on 0520.
    let teil = json!({ "selbstaendig_nutzbar": false, "gehoert_zu": pkw["asset_id"] });
    let bel = i.beleg(&t, &m, "T-1").await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.record",
            kauf("T-1", &bel, "1000.00", "2026-11-02", teil.clone()),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Vorschlag 6"), "{r}");
    let mut mit = teil;
    mit["restnutzungsdauer"] = json!(6);
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            kauf("T-1", &bel, "1000.00", "2026-11-02", mit),
        )
        .await;
    let bu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    assert_eq!(zeile_auf(&bu, "0520"), Some(b("1000.00")), "{bu}");
    let l = i.q(&t, &m, "asset.list", json!({ "year": 2026 })).await;
    assert!(l["offene_kaeufe"].as_array().unwrap().is_empty(), "{l}");
    i.ende().await;
}

/// Books 7: Bauten im Bau completed into a Geschäftsbau (kb anlagenverzeichnis-und-afa.md, "Anlagen im
/// Bau"): the rate asks for the day of the Bauantrag, the first year for its counting, then 3 percent
/// from the month of completion on 0240; its Abgang takes the share of the year the person chose.
#[tokio::test(flavor = "multi_thread")]
async fn slow_books7_bauten_im_bau_bis_zum_abgang() {
    let i = start("2026-11-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("bau7@example.org", "juristische_person", "soll", false).await;
    let bel = i.beleg(&t, &m, "BB-1").await;
    let r = i
        .ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "e_rechnung_weg": "objektiver_nachweis", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Bau GmbH", "belegdatum": "2026-03-02", "leistungsdatum": "2026-03-02",
            "rechnungsnummer": "BB-1", "rechnung_erhalten_am": "2026-03-02",
            "rows": [{ "category": "buerobedarf", "netto": "200000.00", "steuersatz": "19", "wirtschaftsgut": { "selbstaendig_nutzbar": true, "kind": "bauten_im_bau" } }] } }))
        .await;
    let ib = i
        .ok(
            &t,
            &m,
            "asset.create",
            json!({ "buchung_id": r["buchung_id"], "name": "Lagerhalle", "lieferung": "2026-03-02" }),
        )
        .await;
    let fertig = json!({ "asset_id": ib["asset_id"], "date": "2026-07-15", "kind": "geschaeftsbau" });
    let (s, r) = i.cmd(&t, &m, "asset.complete", fertig.clone()).await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Bauantrag"), "{r}");
    let mut mit = fertig;
    mit["gebaeude"] = json!({ "wohnzwecke": false, "bauantrag": "2025-01-10" });
    let (s, r) = i.cmd(&t, &m, "asset.complete", mit.clone()).await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("3.000,00"), "{r}");
    mit["erstes_jahr"] = json!("volle_monate_mit_anschaffungsmonat");
    let f = i.ok(&t, &m, "asset.complete", mit).await;
    assert_eq!((f["konto"].as_str(), dec(&f["satz"])), (Some("0240"), b("3")), "{f}");
    assert_eq!(dec(&f["plan"][0]["afa"]), b("3000.00"), "{f}");
    // The Abgang on 10 November: the share is asked, then five twelfths of 6000.00.
    let ab = json!({ "asset_id": ib["asset_id"], "date": "2026-11-10", "erloes": "0.00" });
    let (s, r) = i.cmd(&t, &m, "asset.record_disposal", ab.clone()).await;
    assert_eq!(s, 422, "{r}");
    let mut ab = ab;
    ab["zeitanteil"] = json!("monate_mit_abgangsmonat");
    let x = i.ok(&t, &m, "asset.record_disposal", ab).await;
    assert_eq!(
        (dec(&x["afa"]), dec(&x["restbuchwert"])),
        (b("2500.00"), b("197500.00")),
        "{x}"
    );
    i.ende().await;
}

/// Books 6, Mitbenutzung "ganz" (catalog ustva-vst-018, -022): an Einzelunternehmerin's camera
/// wholly assigned with 30 percent private use, first used on 20 March: the months are asked, then
/// the Wertabgabe of 6.00 a month from April; the Voranmeldung of April is not complete until it is
/// booked, then Kennzahl 81 holds it. Books 7 (ustva-vst-026): an object at 7 percent goes to 4630 and
/// Kennzahl 86.
#[tokio::test(flavor = "multi_thread")]
async fn slow_books6_wertabgabe_je_monat() {
    let i = start("2026-05-05T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("wertabgabe6@example.org", "natuerliche_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "K-1").await;
    let kauf = |mb: Value| {
        json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "e_rechnung_weg": "objektiver_nachweis", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Kamerahandel", "belegdatum": "2026-03-20",
            "leistungsdatum": "2026-03-20", "rechnungsnummer": "K-1", "rechnung_erhalten_am": "2026-03-20",
            "rows": [{ "category": "buerobedarf", "netto": "1200.00", "steuersatz": "19",
                "wirtschaftsgut": { "selbstaendig_nutzbar": true, "kind": "bga_sonstige" }, "mitbenutzung": mb }] } })
    };
    let mb = json!({ "kind": "gegenstand", "unternehmensanteil": "70", "assignment": "ganz" });
    let (s, r) = i.cmd(&t, &m, "buchung.record", kauf(mb.clone())).await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Vorschlag 60"), "{r}");
    let mut mb = mb;
    mb["months"] = json!(60);
    let r = i.ok(&t, &m, "buchung.record", kauf(mb)).await;
    assert!(codes(&r).contains(&"wertabgabe_geplant".to_string()), "{r}");
    let april = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    assert!(
        april["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "wertabgabe_offen" && p["ok"] == false),
        "{april}"
    );
    let g = i.ok(&t, &m, "wertabgabe.post", json!({})).await;
    assert_eq!(g["posted"].as_array().unwrap().len(), 1, "{g}");
    assert_eq!(i.kz(&t, &m, "ustva-2026-04", "81").await["gemeldet"], json!("6"));
    let april = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    assert!(
        !april["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "wertabgabe_offen"),
        "{april}"
    );
    let bel = i.beleg(&t, &m, "B-7").await;
    let mut buch =
        kauf(json!({ "kind": "gegenstand", "unternehmensanteil": "70", "assignment": "ganz", "months": 60 }));
    buch["beleg_id"] = bel["beleg_id"].clone();
    buch["belegdaten"]["rechnungsnummer"] = json!("B-7");
    buch["belegdaten"]["rows"][0]["netto"] = json!("1200.00");
    buch["belegdaten"]["rows"][0]["steuersatz"] = json!("7");
    let r = i.ok(&t, &m, "buchung.record", buch).await;
    assert!(codes(&r).contains(&"wertabgabe_geplant".to_string()), "{r}");
    let g = i.ok(&t, &m, "wertabgabe.post", json!({})).await;
    assert_eq!(g["posted"].as_array().unwrap().len(), 1, "{g}");
    assert_eq!(i.kz(&t, &m, "ustva-2026-04", "86").await["gemeldet"], json!("6"));
    let blatt = i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": "4630" })).await;
    assert_eq!(dec(&blatt["closing_balance"]).abs(), b("6.00"), "{blatt}");
    i.ende().await;
}

/// Books 6, a Bankkonto in US-Dollar (catalog op-waehrung-014, -016, -017): a camt.053 in USD is
/// read with its balance check in USD; the exchange from the euro account takes the euro amount
/// charged, a fee the ECB rate of the last day before a holiday; the conversion at the Stichtag is
/// proposed.
#[tokio::test(flavor = "multi_thread")]
async fn slow_books6_bankkonto_in_usd() {
    let i = start("2027-01-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("usd6@example.org", "juristische_person", "soll", false).await;
    let iban = format!("DE{}{:018}", "00", 61);
    let k = i
        .ok(&t, &m, "bank_account.create", json!({ "name": "Dollarkonto", "iban": iban, "opening_balance": "0.00", "opened_on": "2026-10-01", "currency": "USD" }))
        .await;
    let ntry = |b: &str, ind: &str, d: &str, zweck: &str| {
        format!(
            r#"<Ntry><Amt Ccy="USD">{b}</Amt><CdtDbtInd>{ind}</CdtDbtInd><Sts><Cd>BOOK</Cd></Sts><BookgDt><Dt>{d}</Dt></BookgDt><NtryDtls><TxDtls><Amt Ccy="USD">{b}</Amt><CdtDbtInd>{ind}</CdtDbtInd><RmtInf><Ustrd>{zweck}</Ustrd></RmtInf></TxDtls></NtryDtls></Ntry>"#
        )
    };
    let bal = |cd: &str, b: &str, d: &str| {
        format!(
            r#"<Bal><Tp><CdOrPrtry><Cd>{cd}</Cd></CdOrPrtry></Tp><Amt Ccy="USD">{b}</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>{d}</Dt></Dt></Bal>"#
        )
    };
    let datei_fuer = |iban: &str| {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Document xmlns="{}"><BkToCstmrStmt><Stmt><Id>1</Id><ElctrncSeqNb>1</ElctrncSeqNb><Acct><Id><IBAN>{iban}</IBAN></Id><Ccy>USD</Ccy></Acct>{}{}{}{}</Stmt></BkToCstmrStmt></Document>"#,
            decuma_buchhaltung::bankformat::CAMT_053_08,
            bal("OPBD", "0.00", "2026-09-30"),
            bal("CLBD", "11490.00", "2026-10-31"),
            ntry("11500.00", "CRDT", "2026-10-01", "Umtausch vom Euro-Konto"),
            ntry("10.00", "DBIT", "2026-10-04", "Kontoführungsentgelt"),
        )
    };
    use base64::Engine;
    let datei = base64::engine::general_purpose::STANDARD.encode(datei_fuer(&iban));
    let import = json!({ "bank_account_id": k["bank_account_id"], "content": datei,
        "kurse": [{ "position": 1, "betrag_eur": "10000.00", "nachweis": "Auszug des Euro-Kontos" }] });
    // Books 7: without a rate of the day (no feed, an installation offline) the line waits for one.
    let (s, r) = i.cmd(&t, &m, "bank_file.import", import.clone()).await;
    assert_eq!(s, 422, "{r}");
    assert_eq!(r["next_command"], "reference_rate.record", "{r}");
    // The feed: the ECB's XML from a local server (no outside call); Sunday 4 October takes Friday's rate.
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?><gesmes:Envelope xmlns:gesmes="http://www.gesmes.org/xml/2002-08-01" xmlns="http://www.ecb.int/vocabulary/2002-08-01/eurofxref"><gesmes:subject>Reference rates</gesmes:subject><Cube><Cube time="2026-10-05"><Cube currency="USD" rate="1.1720"/></Cube><Cube time="2026-10-02"><Cube currency="USD" rate="1.1700"/><Cube currency="JPY" rate="172.05"/></Cube></Cube></gesmes:Envelope>"#;
    let feed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let feed_url = format!("http://{}/eurofxref.xml", feed.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(
            feed,
            axum::Router::new().route("/eurofxref.xml", axum::routing::get(move || async move { xml })),
        )
        .await
        .unwrap()
    });
    let jetzt = "2027-01-20T10:00:00Z".parse().unwrap();
    assert_eq!(
        decuma_server::referenzkurse::abrufen(&i.app.exec.pool, &feed_url, jetzt)
            .await
            .unwrap(),
        3
    );
    assert_eq!(
        decuma_server::referenzkurse::abrufen(&i.app.exec.pool, &feed_url, jetzt)
            .await
            .unwrap(),
        0
    );
    let imp = i.ok(&t, &m, "bank_file.import", import).await;
    assert_eq!(imp["rows_new"], 2, "{imp}");
    let l = i.q(&t, &m, "bank_account.list", json!({})).await;
    let dk = l["bank_accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["bank_account_id"] == k["bank_account_id"])
        .unwrap()
        .clone();
    // 10.00 USD on Sunday 4 October at the rate of Friday 2 October 2026 (ECB): 10.00 / 1.1700 = 8.55.
    let fr = i.q(&t, &m, "bank_transaction.list", json!({})).await;
    let gebuehr = fr["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["fremd"]["amount"] == "-10.00")
        .unwrap()
        .clone();
    assert_eq!(
        (
            gebuehr["fremd"]["kursquelle"].as_str(),
            gebuehr["fremd"]["kurstag"].as_str()
        ),
        (Some("ezb"), Some("2026-10-02")),
        "{gebuehr}"
    );
    assert_eq!(dec(&gebuehr["amount"]), b("-8.55"), "{gebuehr}");
    assert_eq!(dec(&dk["saldo"]["amount"]), b("11490.00"), "{dk}");
    assert_eq!(dec(&dk["euro_saldo"]), b("10000.00") + dec(&gebuehr["amount"]), "{dk}");
    // A file in USD for a euro account is refused.
    let iban2 = format!("DE{}{:018}", "00", 62);
    let e = i
        .ok(
            &t,
            &m,
            "bank_account.create",
            json!({ "name": "Euro", "iban": iban2, "opening_balance": "0.00", "opened_on": "2026-10-01" }),
        )
        .await;
    let inhalt = base64::engine::general_purpose::STANDARD.encode(datei_fuer(&iban2));
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_file.import",
            json!({ "bank_account_id": e["bank_account_id"], "content": inhalt }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("USD"), "{r}");
    // Books 7: a CSV file of the Dollarkonto is read with a mapping profile in USD; the example
    // profile (no currency, so EUR) is refused. 5.00 USD on 2 November at the recorded 1.1800 = 4.24.
    let csv = "Buchungstag;Valuta;Name;IBAN;Verwendungszweck;Betrag;Saldo;Bankreferenz\n02.11.2026;02.11.2026;Bank;;Entgelt;-5,00;11.485,00;R1\n";
    let csv_import = |profil: &Value| json!({ "bank_account_id": k["bank_account_id"], "content": base64::engine::general_purpose::STANDARD.encode(csv), "profile_id": profil });
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_file.import",
            csv_import(&json!("00000000-0000-4000-8000-00000000b001")),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["detail"].as_str().unwrap().contains("Zuordnungsprofil"), "{r}");
    let mut profil: Value =
        serde_json::from_str(include_str!("../../decuma-buchhaltung/src/beispielprofil.json")).unwrap();
    profil["currency"] = json!("USD");
    let p = i
        .ok(
            &t,
            &m,
            "bank_profile.create",
            json!({ "name": "Dollar-CSV", "profile": profil }),
        )
        .await;
    i.ok(
        &t,
        &m,
        "reference_rate.record",
        json!({ "currency": "USD", "day": "2026-11-02", "rate": "1.1800", "evidence": "Mitteilung der Bank" }),
    )
    .await;
    let imp = i.ok(&t, &m, "bank_file.import", csv_import(&p["profile_id"])).await;
    assert_eq!(imp["rows_new"], 1, "{imp}");
    let fr = i.q(&t, &m, "bank_transaction.list", json!({})).await;
    let csv_zeile = fr["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["fremd"]["amount"] == "-5.00")
        .unwrap()
        .clone();
    assert_eq!(
        (dec(&csv_zeile["amount"]), csv_zeile["fremd"]["kursquelle"].as_str()),
        (b("-4.24"), Some("angabe")),
        "{csv_zeile}"
    );
    // The conversion at the Stichtag: the rate of 31 December 2026 is not in the data yet, so it is asked.
    let v = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    let x = v["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["schluessel"].as_str().unwrap().starts_with("waehrung_"))
        .cloned()
        .unwrap();
    assert_eq!(x["state"], "frage", "{x}");
    // The rate of the Stichtag recorded from a document: the conversion is proposed with it
    // (11485.00 / 1.2000 = 9570.83 against the euro balance 9987.21: 416.38 expense, 6880).
    i.ok(&t, &m, "reference_rate.record", json!({ "currency": "USD", "day": "2026-12-31", "rate": "1.2000", "evidence": "Veröffentlichung der EZB vom 31.12.2026" })).await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "reference_rate.record",
            json!({ "currency": "USD", "day": "2026-12-31", "rate": "1.2100", "evidence": "x" }),
        )
        .await;
    assert_eq!(s, 409, "{r}");
    let l = i
        .q(
            &t,
            &m,
            "reference_rate.list",
            json!({ "currency": "USD", "since": "2026-10-01" }),
        )
        .await;
    assert_eq!(
        (
            l[0]["source"].as_str(),
            l[0]["day"].as_str(),
            l.as_array().unwrap().len()
        ),
        (Some("recorded"), Some("2026-12-31"), 4),
        "{l}"
    );
    let v = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    let x = v["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["schluessel"].as_str().unwrap().starts_with("waehrung_"))
        .cloned()
        .unwrap();
    assert_eq!(x["state"], "vorgeschlagen", "{x}");
    assert!(
        x["invoice"][0]
            .as_str()
            .unwrap()
            .contains("/ 1.2 (2026-12-31) = 9.570,83"),
        "{x}"
    );
    i.ende().await;
}

/// Books 7 (catalog ustva-vst-025): a ticket bought on 28 March and paid privately for a journey on
/// 2 April, captured before the journey: no refusal; the Vorsteuer belongs to March, when Beleg
/// and payment are both given.
#[tokio::test(flavor = "multi_thread")]
async fn slow_books7_fahrausweis_vorab_bezahlt() {
    let i = start("2026-03-30T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("ticket7@example.org", "juristische_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "T-1").await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": bel["beleg_id"], "paid": "privat_ausgelegt", "belegdaten": {
        "belegart": "fahrausweis", "issuer": "Muster Bahn", "belegdatum": "2026-03-28",
        "leistungsdatum": "2026-04-02", "rechnung_erhalten_am": "2026-03-28",
        "rows": [{ "category": "buerobedarf", "brutto": "119.00", "steuersatz": "19" }] } }),
    )
    .await;
    assert_eq!(i.kz(&t, &m, "ustva-2026-03", "66").await["gemeldet"], json!("19.00"));
    i.ende().await;
}

/// What the capture does not decide on its own (ustva8; catalog ustva-vst-027, -011, -010,
/// ustva-kor-rueckzahlung-001): a ticket paid with the business card before the journey counts in
/// the month of the card payment; fuel of a GmbH for someone else's car, a partly deductible
/// Vorsteuer, a credit card with a monthly statement and a refund without its day are refused with
/// the next step; a refund books on the day the money went back.
#[tokio::test(flavor = "multi_thread")]
async fn slow_card_vehicle_partly_deductible_and_refund() {
    let i = start("2026-04-05T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("ustva8@example.org", "juristische_person", "soll", false)
        .await;
    let erfassung = |b: &Value, paid: &str, tag: &str, leistung: &str, row: Value, mehr: Value| {
        let mut e = json!({ "beleg_id": b["beleg_id"], "paid": paid, "belegdaten": {
            "belegart": "kleinbetragsrechnung", "issuer": "Muster Bus", "belegdatum": tag, "leistungsdatum": leistung,
            "rechnung_erhalten_am": tag, "rows": [row] } });
        e.as_object_mut().unwrap().extend(mehr.as_object().unwrap().clone());
        e
    };
    let zeile = |brutto: &str, mehr: Value| {
        let mut z = json!({ "category": "buerobedarf", "brutto": brutto, "steuersatz": "19" });
        z.as_object_mut().unwrap().extend(mehr.as_object().unwrap().clone());
        z
    };
    let b1 = i.beleg(&t, &m, "U8-1").await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        erfassung(
            &b1,
            "card",
            "2026-03-31",
            "2026-04-10",
            zeile("238.00", json!({})),
            json!({}),
        ),
    )
    .await;
    let kz66 = |meldung: &'static str| {
        let (i, t, m) = (&i, &t, &m);
        async move {
            let l = i.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
            l["kennzahlen"]
                .as_array()
                .unwrap()
                .iter()
                .find(|w| w["schluessel"] == "66")
                .map_or(Betrag::ZERO, |w| dec(&w["gemeldet"]))
        }
    };
    assert_eq!(kz66("ustva-2026-03").await, b("38.00"));
    assert!(kz_leer(&i, &t, &m, "ustva-2026-04", "66").await);
    for (n, paid, row, mehr, text) in [
        (
            "U8-2",
            "bank",
            json!({ "vehicle": "other", "trip_documented": true }),
            json!({}),
            "Kraftstoff",
        ),
        (
            "U8-3",
            "bank",
            json!({ "partly_deductible": true }),
            json!({}),
            "teilweise",
        ),
        ("U8-4", "credit_card", json!({}), json!({}), "Kreditkarte"),
        ("U8-5", "bank", json!({}), json!({ "refund": true }), "Rückzahlung"),
    ] {
        let b = i.beleg(&t, &m, n).await;
        let (s, f) = i
            .cmd(
                &t,
                &m,
                "buchung.record",
                erfassung(&b, paid, "2026-04-02", "2026-04-02", zeile("11.90", row), mehr),
            )
            .await;
        assert_eq!(s, 422, "{n}: {f}");
        assert!(
            f["detail"].as_str().is_some_and(|d| d.contains(text)) && f["next_step"].is_string(),
            "{n}: {f}"
        );
    }
    let b6 = i.beleg(&t, &m, "U8-6").await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        erfassung(
            &b6,
            "bank",
            "2026-03-30",
            "2026-03-30",
            zeile("11.90", json!({})),
            json!({ "refund": true, "refunded_on": "2026-04-02" }),
        ),
    )
    .await;
    assert_eq!(kz66("ustva-2026-04").await, b("-1.90"));
    i.ende().await;
}

/// The open checks of a Meldung with the given code: the Kennzahl each names.
async fn offen(i: &I, t: &str, m: &str, meldung: &str, code: &str) -> Vec<Value> {
    let l = i.q(t, m, "filing.get", json!({ "meldung": meldung })).await;
    l["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["code"].as_str().unwrap().split(':').next() == Some(code) && p["ok"] == false)
        .map(|p| p["kennzahl"].clone())
        .collect()
}

/// Payouts of a payment provider under Istversteuerung (catalogs ustva-ist-011, -013, -014, op-ist-005
/// and ustva-rc-zahlungsgebuehr-001; kb soll-und-istversteuerung.md "Vereinnahmung über
/// Zahlungsdienstleister"): the marked credit asks what the contract says, once per provider, and the
/// Voranmeldungen it may concern wait. A provider that collects: the payment counts on the day of its
/// report, the payout books the fee only, and the fee asks how it is taxed. Payments recorded at the
/// provider before the payout settle the Posten. A changed answer is kept beside the first.
#[tokio::test(flavor = "multi_thread")]
async fn payout_of_a_payment_provider() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("auszahlung@example.org", "juristische_person", "ist", false)
        .await;
    let konto = i.bankkonto(&t, &m).await;
    let mut posten = vec![];
    for (nr, netto) in [("RE-200", "1000.00"), ("RE-201", "100.00")] {
        let (s, p) = i
            .erfassen(&t, &m, nr, "2026-06-01", "erloes_inland_19", netto, None, "noch_offen")
            .await;
        assert_eq!(s, 200, "{p}");
        posten.push(p["buchung_id"].clone());
    }
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-07-02", "1155.30", "Muster Pay Ltd", "Auszahlung 7"),
                ("2026-07-20", "116.00", "Muster Pay Ltd", "Auszahlung 8"),
            ],
        )
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "payment_provider.create",
            json!({ "name": "Muster Pay Ltd", "seat": "eu" }),
        )
        .await;
    let provider = &a["payment_provider_id"];
    let mark = |n: usize| json!({ "bank_transaction_id": u[n], "payment_provider_id": provider });
    let r = i.ok(&t, &m, "bank_transaction.mark_payout", mark(0)).await;
    assert!(r["question_id"].is_string(), "{r}");
    let r2 = i.ok(&t, &m, "bank_transaction.mark_payout", mark(1)).await;
    assert_eq!(r2["question_id"], r["question_id"], "one question per provider");
    for (va, n) in [("ustva-2026-06", 2), ("ustva-2026-07", 2)] {
        assert_eq!(
            offen(&i, &t, &m, va, "payment_provider_contract").await.len(),
            n,
            "{va}"
        );
    }
    let mut zuordnen = json!({ "bank_transaction_id": u[0], "posten": [posten[0]], "difference": "bankgebuehr", "customer_paid_on": "2026-06-30" });
    let (s, e) = i.cmd(&t, &m, "bank_transaction.assign", zuordnen.clone()).await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": r["question_id"], "answer": "collects" }),
    )
    .await;
    let l = i.q(&t, &m, "payment_provider.list", json!({})).await;
    assert_eq!(l["rows"][0]["contract"], "collects", "{l}");
    assert_eq!(offen(&i, &t, &m, "ustva-2026-06", "payout_receipt_day").await.len(), 2);
    zuordnen.as_object_mut().unwrap().remove("customer_paid_on");
    let (s, e) = i.cmd(&t, &m, "bank_transaction.assign", zuordnen.clone()).await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    zuordnen["customer_paid_on"] = json!("2026-06-30");
    i.ok(&t, &m, "bank_transaction.assign", zuordnen.clone()).await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "81").await["exakt"]), b("1000.00"));
    // Payment recorded before the payout: the Posten is settled, the payout books the fee.
    let pay = i
        .ok(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": posten[1] }], "date": "2026-06-29", "weg": "payment_provider", "payment_provider_id": provider }),
        )
        .await;
    assert_eq!(dec(&pay["posten"][0]["remainder"]), b("0.00"));
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[1], "provider_payments": [pay["buchung_id"]], "difference": "bankgebuehr" }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "81").await["exakt"]), b("1100.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "81").await["exakt"]), b("0.00"));
    for va in ["ustva-2026-06", "ustva-2026-07"] {
        assert!(offen(&i, &t, &m, va, "payout_receipt_day").await.is_empty(), "{va}");
    }
    // A key deciding for the person (ADR 0061): the payments of a period count against the amount
    // limit: what the confirmation releases (fail closed), a contract's terms are a major decision.
    let (_, k) = i
        .cmd(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write", "decision"] }),
        )
        .await;
    let key = k["token"].as_str().unwrap().to_string();
    let decide = async |name: &str, p: Value| {
        let r = i
            .http
            .post(format!("{}/v1/commands/{name}", i.url))
            .bearer_auth(&key)
            .header("decuma-mandant", &m)
            .json(&json!({ "payload": p, "rationale": "Bericht des Anbieters" }))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap())
    };
    let (s, r) = decide(
        "payment_provider.confirm_payments",
        json!({ "payment_provider_id": provider, "first_day": "2026-07-01", "last_day": "2026-07-31" }),
    )
    .await;
    assert_eq!((s, r["code"].as_str()), (403, Some("needs_human")), "{r}");
    assert!(
        r.to_string().contains("1,000.00") || r.to_string().contains("1.000,00"),
        "{r}"
    );
    // Before each Voranmeldung a person confirms the provider's payments of the period (Regel 9).
    let open = "provider_payments_unconfirmed";
    assert_eq!(offen(&i, &t, &m, "ustva-2026-06", open).await.len(), 1);
    i.ok(
        &t,
        &m,
        "payment_provider.confirm_payments",
        json!({ "payment_provider_id": provider, "first_day": "2026-06-01", "last_day": "2026-06-30" }),
    )
    .await;
    assert!(offen(&i, &t, &m, "ustva-2026-06", open).await.is_empty());
    assert_eq!(offen(&i, &t, &m, "ustva-2026-07", open).await.len(), 1);
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let transit: (i64, Option<decuma_core::Betrag>) = sqlx::query_as(
        "select count(*), sum(case when seite = 'soll' then betrag else -betrag end) from buchungszeile where konto = '1460'",
    )
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(transit, (4, Some(b("0.00"))), "the payouts empty the Geldtransit Konto");
    let fee = rueckfragen(&i, "provider_fee").await;
    assert_eq!(fee.len(), 2);
    assert_eq!(offen(&i, &t, &m, "ustva-2026-07", "provider_fee").await.len(), 6);
    for f in &fee {
        i.ok(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": f.0, "answer": "reverse_charge" }),
        )
        .await;
    }
    assert!(offen(&i, &t, &m, "ustva-2026-07", "provider_fee").await.is_empty());
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "46").await["exakt"]), b("37.70"));
    // Ending the link reverses the payout and the payment it booked.
    let x = i
        .ok(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[0] }),
        )
        .await;
    assert_eq!(x["storno_ids"].as_array().unwrap().len(), 2, "{x}");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "81").await["exakt"]), b("100.00"));
    // A changed answer: kept beside the first, the payout then counts with the platform's payment.
    let p = i
        .ok(
            &t,
            &m,
            "payment_provider.set_contract",
            json!({ "payment_provider_id": provider, "contract": "platform_is_customer" }),
        )
        .await;
    assert_eq!(p["contract_answers"].as_array().unwrap().len(), 2, "{p}");
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[0], "posten": [posten[0]], "difference": "bankgebuehr" }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "81").await["exakt"]), b("1000.00"));
    // Back to a provider that collects: the payout is named for review, nothing is recomputed. A
    // key does not decide it for the person: a major decision.
    let contract = json!({ "payment_provider_id": provider, "contract": "collects" });
    let (s, r) = decide("payment_provider.set_contract", contract.clone()).await;
    assert!(s == 403 && r.to_string().contains("major decisions"), "{r}");
    let p = i.ok(&t, &m, "payment_provider.set_contract", contract).await;
    assert_eq!(p["payouts_to_review"][0]["counted_on"], "2026-07-02", "{p}");
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "81").await["exakt"]), b("1000.00"));
    assert_eq!(offen(&i, &t, &m, "ustva-2026-07", "payout_receipt_day").await.len(), 1);
    i.ende().await;
}

/// Tax the recipient owes and the payment (kb umsatzsteuer/reverse-charge-eingangsleistungen.md,
/// "Abschnitt, Zahlung und offener Posten"; § 13b Abs. 4 Satz 2 UStG): a bank line without a Beleg is
/// asked whether it was paid in advance, the payment then decides the period; an invoice of a section
/// ending after the period is listed on its Voranmeldung until it is paid.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_payment_before_the_supply_decides_the_period_and_an_unpaid_section_is_listed() {
    let i = start("2026-04-25T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("voraus@example.org", "juristische_person", "soll", false)
        .await;
    let konto = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-03-28", "-100.00", "Wolke Muster Inc", "Abo"),
                ("2026-03-29", "-30.00", "Server Muster Inc", "Server"),
            ],
        )
        .await;
    let eb = json!({ "rationale": "Keine Rechnung erhältlich", "empfaenger": "Wolke Muster Inc", "zweck": "Abo" });
    let mut p = json!({ "bank_transaction_id": u[0], "answer": "kein_beleg", "category": "software_drittland", "eigenbeleg": eb });
    let (s, e) = i.cmd(&t, &m, "bank_transaction.clarify", p.clone()).await;
    assert_eq!(
        (s, &e["retry_payload"]),
        (422, &json!({ "paid_in_advance": true })),
        "{e}"
    );
    p["paid_in_advance"] = json!(true);
    i.ok(&t, &m, "bank_transaction.clarify", p.clone()).await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "84").await["exakt"]), b("100.00"));
    // Supplied on the one day of the payment and never invoiced: the month after the supply (catalog
    // ustva-rc-ohne-beleg-001 number 2; only the last day given would be the period of the payment).
    p = json!({ "bank_transaction_id": u[1], "answer": "kein_beleg", "category": "software_drittland", "eigenbeleg": eb, "supply_from": "2026-03-29", "supply_to": "2026-03-29" });
    i.ok(&t, &m, "bank_transaction.clarify", p).await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "84").await["exakt"]), b("100.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-04", "84").await["exakt"]), b("30.00"));
    // The section of an EU provider ends in April, the invoice is of March.
    let bel = i.beleg(&t, &m, "EU-1").await;
    i.ok(
        &t,
        &m,
        "buchung.record",
        json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
        "belegart": "rechnung", "issuer": "Anbieter Muster Ltd", "belegdatum": "2026-03-15", "rechnungsnummer": "EU-1",
        "supply_from": "2026-03-15", "supply_to": "2026-04-14",
        "rows": [{ "category": "software_eu", "netto": "60.00" }] } }),
    )
    .await;
    let f = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    let l = &f["unpaid_sections"];
    assert_eq!(
        (l.as_array().unwrap().len(), &l[0]["supply_to"], dec(&l[0]["remainder"])),
        (1, &json!("2026-04-14"), b("60.00")),
        "{f}"
    );
    assert!(
        f["notices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "unpaid_sections"),
        "{f}"
    );
    let f = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-04" })).await;
    assert_eq!(f["unpaid_sections"], json!([]));
    i.ende().await;
}

/// Only the month is printed (kb belegfunktion-und-aufbewahrung.md, "Tag der Leistung", Nummer 3a;
/// catalog ustva-rc-monat-001, -002): a payment in that month before the invoice of the next one counts in
/// the period of the payment, shown as an assumption, with a full deduction; without one the day is asked
/// and the answer moves the period. Printed days are asked nothing. A change inside the month asks for the
/// day at the capture.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_printed_month_is_assumed_or_asked_by_the_deduction() {
    let i = start("2026-07-25T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    for (ku, email) in [(false, "voll@example.org"), (true, "ohne@example.org")] {
        let (t, m) = i.mandant(email, "natuerliche_person", "soll", ku).await;
        let konto = i.bankkonto(&t, &m).await;
        let u = i
            .liefern(
                &t,
                &m,
                &konto,
                &[
                    ("2026-06-10", "-100.00", "Beratung Muster Inc", "B-1"),
                    ("2026-06-11", "-70.00", "Beratung Muster Inc", "B-2"),
                ],
            )
            .await;
        let data = |nr: &str, netto: &str| {
            json!({ "belegart": "rechnung", "issuer": "Beratung Muster Inc", "belegdatum": "2026-07-03", "rechnungsnummer": nr,
                "supply_from": "2026-06-01", "supply_to": "2026-06-30", "rows": [{ "category": "software_drittland", "netto": netto }] })
        };
        let record = async |nr: &str, netto: &str, precision: Option<&str>| {
            let bel = i.beleg(&t, &m, &format!("{email}{nr}")).await;
            let mut d = data(nr, netto);
            if let Some(p) = precision {
                d["supply_precision"] = json!(p);
            }
            let p = json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": d });
            let r = i.ok(&t, &m, "buchung.record", p).await;
            (bel["beleg_id"].clone(), r["buchung_id"].clone())
        };
        let (beleg, posten) = record("B-1", "100.00", Some("month")).await;
        let (_, days) = record("B-2", "70.00", None).await;
        let pay = async |u: &str, p: &Value| {
            i.cmd(
                &t,
                &m,
                "bank_transaction.assign",
                json!({ "bank_transaction_id": u, "posten": [p] }),
            )
            .await
        };
        // Days typed: the last one is printed, so the payment comes before it, no question.
        let (s, r) = pay(&u[1], &days).await;
        assert_eq!(s, 200, "{r}");
        assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "84").await["exakt"]), b("70.00"));
        let (s, r) = pay(&u[0], &posten).await;
        let hints = async || -> Vec<String> {
            let d = i.q(&t, &m, "beleg.get", json!({ "beleg_id": beleg })).await;
            d["hints"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|h| h["code"].as_str().map(String::from))
                .collect()
        };
        assert!(hints().await.contains(&"supply_month_printed".to_string()));
        if !ku {
            assert_eq!(s, 200, "{r}");
            assert!(
                r["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|w| w["code"] == "supply_period_assumed"),
                "{r}"
            );
            assert!(hints().await.contains(&"supply_period_assumed".to_string()));
            assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "84").await["exakt"]), b("170.00"));
            assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "84").await["exakt"]), b("0.00"));
            continue;
        }
        assert_eq!(s, 422, "{r}");
        assert!(r["next_step"].as_str().unwrap().contains("ganzen Monat"), "{r}");
        // The day before the payment: the invoice decides.
        let mut d = data("B-1", "100.00");
        for k in ["supply_from", "supply_to"] {
            d.as_object_mut().unwrap().remove(k);
        }
        d["leistungsdatum"] = json!("2026-06-05");
        let c = json!({ "beleg_id": beleg, "belegdaten": d, "korrektur_buchen": true });
        let r = i.ok(&t, &m, "beleg_data.correct", c).await;
        let (s, e) = pay(&u[0], &r["buchung_id"]).await;
        assert_eq!(s, 200, "{e}");
        assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-06", "84").await["exakt"]), b("70.00"));
        assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-07", "84").await["exakt"]), b("100.00"));
        // The Organkreis ends on 14.06.: the day is asked, the answer "whole month" books.
        i.ok(
            &t,
            &m,
            "organkreis.answer",
            json!({ "answer": "ja", "ab": "2026-01-01", "bis": "2026-06-14" }),
        )
        .await;
        let bel = i.beleg(&t, &m, "B-3").await;
        let mut d = data("B-3", "30.00");
        d["supply_precision"] = json!("month");
        let mut p = json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": d });
        let (s, e) = i.cmd(&t, &m, "buchung.record", p.clone()).await;
        assert_eq!(s, 422, "{e}");
        p["belegdaten"]["whole_month"] = json!(true);
        i.ok(&t, &m, "buchung.record", p).await;
        // A period typed without a Beleg is days: nothing asked.
        let eb =
            json!({ "rationale": "Rechnung nicht erhalten", "empfaenger": "Beratung Muster Inc", "zweck": "Beratung" });
        i.ok(
            &t,
            &m,
            "buchung.record",
            json!({ "eigenbeleg": eb, "paid": "noch_offen", "belegdaten": data("E-1", "40.00") }),
        )
        .await;
    }
    i.ende().await;
}

/// The two refusals of a section whose tax the recipient owes, each with a retry that succeeds: paid
/// by bank before its last day in another month (the bank line gives the day), and over the turn of the
/// year without full deduction (ustva-rc-abschnitt-006: asked, proposal the last day).
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_section_paid_by_bank_or_over_the_turn_of_the_year_is_asked() {
    let i = start("2027-01-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let record = async |t: &str, m: &str, nr: &str, paid: &str, day: Option<&str>| {
        let bel = i.beleg(t, m, nr).await;
        let mut d = json!({ "belegart": "rechnung", "issuer": "Anbieter Muster Ltd", "belegdatum": "2026-12-15",
            "rechnungsnummer": nr, "supply_from": "2026-12-15", "supply_to": "2027-01-14",
            "rows": [{ "category": "software_eu", "netto": "310.00" }] });
        if let Some(day) = day {
            d["leistungsdatum"] = json!(day);
        }
        i.cmd(
            t,
            m,
            "buchung.record",
            json!({ "beleg_id": bel["beleg_id"], "paid": paid, "belegdaten": d }),
        )
        .await
    };
    let (t, m) = i.mandant("bank@example.org", "juristische_person", "soll", false).await;
    let (s, e) = record(&t, &m, "B-1", "bank", None).await;
    assert_eq!((s, &e["retry_payload"]), (422, &json!({ "paid": "noch_offen" })), "{e}");
    let (s, e) = record(&t, &m, "B-2", "noch_offen", None).await;
    assert_eq!(s, 200, "{e}");
    let (t, m) = i.mandant("jahr@example.org", "natuerliche_person", "soll", true).await;
    let (s, e) = record(&t, &m, "J-1", "noch_offen", None).await;
    let retry = json!({ "belegdaten": { "leistungsdatum": "2027-01-14" } });
    assert_eq!((s, &e["retry_payload"]), (422, &retry), "{e}");
    let (s, e) = record(&t, &m, "J-2", "noch_offen", Some("2027-01-14")).await;
    assert_eq!(s, 200, "{e}");
    i.ende().await;
}

/// Card payments (kb belegfunktion-und-aufbewahrung.md, rule 7): the later bank movement confirms
/// a card payment and moves nothing; a movement of another amount, one that returns it, and none
/// at all while the statements run on each ask a Rückfrage, and the Vorsteuer stays in its month.
#[tokio::test(flavor = "multi_thread")]
async fn slow_card_payment_and_its_bank_movement() {
    let i = start("2026-04-25T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("karte@example.org", "juristische_person", "soll", false)
        .await;
    let konto = i.bankkonto(&t, &m).await;
    for (nr, tag) in [
        ("K1", "2026-03-31"),
        ("K2", "2026-03-31"),
        ("K3", "2026-03-02"),
        ("K4", "2026-03-30"),
    ] {
        let (s, r) = i
            .erfassen(&t, &m, nr, tag, "buerobedarf", "100.00", Some("19"), "card")
            .await;
        assert_eq!(s, 200, "{r}");
    }
    let kz66 = || async { dec(&i.kz(&t, &m, "ustva-2026-03", "66").await["exakt"]) };
    assert_eq!(kz66().await, b("76.00"));
    i.liefern(
        &t,
        &m,
        &konto,
        &[
            ("2026-03-01", "-10.00", "Muster Bank", "Entgelt"),
            ("2026-04-01", "-121.00", "Aussteller K1", "Kartenzahlung"),
            ("2026-04-02", "119.00", "Aussteller K2", "Rückbuchung"),
            ("2026-04-02", "-119.00", "Aussteller K4", "Kartenzahlung"),
            ("2026-04-20", "-50.00", "Muster Versicherung", "Beitrag"),
        ],
    )
    .await;
    for art in ["card_payment_differs", "card_payment_returned", "card_payment_missing"] {
        assert_eq!(rueckfragen(&i, art).await.len(), 1, "{art}");
    }
    assert_eq!(kz66().await, b("76.00"));
    let q = rueckfragen(&i, "card_payment_missing").await;
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q[0].0, "answer": "payment_stands" }),
    )
    .await;
    assert_eq!(kz66().await, b("76.00"));
    i.ende().await;
}

/// A fee of a payment provider under § 13b at 7 percent is refused with the next step (catalog
/// ustva-rc-satz-002; kb accounting/umsatzsteuer-faelle.md, Steuersatz der Gebühr).
#[tokio::test(flavor = "multi_thread")]
async fn a_payment_provider_fee_at_7_percent_under_13b_is_refused() {
    let i = start("2026-04-02T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("gebuehr7@example.org", "juristische_person", "soll", false)
        .await;
    let b = i.beleg(&t, &m, "PSP-1").await;
    let (s, f) = i
        .cmd(&t, &m, "buchung.record", json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "issuer": "Muster Payments Ltd.", "belegdatum": "2026-03-31", "leistungsdatum": "2026-03-31",
            "rows": [{ "category": "plattform_eu", "netto": "100.00", "steuersatz": "7" }] } }))
        .await;
    assert_eq!(s, 422, "{f}");
    assert!(
        f["detail"]
            .as_str()
            .is_some_and(|d| d.starts_with("Zeile 1: Eine Gebühr eines Zahlungsdienstleisters")),
        "{f}"
    );
    assert!(f["next_step"].as_str().is_some_and(|n| n.contains("19 Prozent")), "{f}");
}

/// Vorsteuer of gifts (catalog est-ba-017; § 15 Abs. 1a UStG, Abschnitt 15.6 Abs. 5 UStAE): the
/// second gift to Kunde E takes the year's net sum to 75 Euro: its Vorsteuer is not deductible and
/// the 4.75 deducted in April are reduced in December (Kz 66 -4.75); April stays as it was.
#[tokio::test(flavor = "multi_thread")]
async fn slow_gift_vorsteuer_above_the_freigrenze() {
    let i = start("2026-12-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("geschenk@example.org", "juristische_person", "soll", false)
        .await;
    let mut ids = vec![];
    for (nr, tag, netto) in [("GE-1", "2026-04-10", "25.00"), ("GE-2", "2026-12-15", "50.00")] {
        let bel = i.beleg(&t, &m, nr).await;
        let r = i.ok(&t, &m, "buchung.record", json!({ "beleg_id": bel["beleg_id"], "paid": "bank", "gift": { "recipient": "Kunde E" },
            "belegdaten": { "belegart": "kleinbetragsrechnung", "issuer": "Muster Laden", "issuer_postal_address": "Marktplatz 1, 12345 Musterstadt",
                "leistung": "Präsentkorb", "belegdatum": tag, "leistungsdatum": tag, "rechnung_erhalten_am": tag,
                "rows": [{ "category": "geschenk", "netto": netto, "steuersatz": "19" }] } }))
            .await;
        ids.push(r["buchung_id"].clone());
    }
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-04", "66").await["exakt"]), b("4.75"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-12", "66").await["exakt"]), b("-4.75"));
    // The same Buchung moves gift 1 from 6610 to 6620 (est-ba-019): 6620 holds both gifts with the
    // lost Vorsteuer, 6610 nothing.
    let bu = i.q(&t, &m, "buchung.get", json!({ "buchung_id": ids[1] })).await;
    let saldo = |k: &str| -> Betrag {
        bu["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|z| z["konto"] == k)
            .map(|z| {
                if z["side"] == "debit" {
                    dec(&z["amount"])
                } else {
                    -dec(&z["amount"])
                }
            })
            .sum()
    };
    assert_eq!((saldo("6610"), saldo("6620")), (b("-25.00"), b("89.25")), "{bu}");
    // A Storno of gift 1 brings the sum back to 50 Euro: the counter-entry is only proposed, with the
    // Voranmeldungen to correct (est-ba-020).
    let r = i.ok(&t, &m, "buchung.storno", json!({ "buchung_id": ids[0] })).await;
    let w = r["warnings"].as_array().unwrap();
    assert!(
        w.iter()
            .any(|x| x["code"] == "gift_storno_correction" && x["text"].as_str().unwrap().contains("2026-04, 2026-12")),
        "{r}"
    );
}

/// A receipt day answered before the question about the contract (kb soll-und-istversteuerung.md,
/// "Vereinnahmung über Zahlungsdienstleister", Regel 8): migration 0156 asks "available balance" and
/// "bank credit" again and replaces an open question with the three days, per Mandant as the owner under
/// forced row-level security; "customer payment" is a provider that collects. The earlier setting no
/// longer counts: the period waits, and after the answer the payouts counted on the credit are named.
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_earlier_receipt_day_is_asked_again() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let mut mandanten = vec![];
    for (email, st) in [("a", "ist"), ("b", "ist"), ("c", "soll")] {
        let (t, m) = i
            .mandant(&format!("vorher-{email}@example.org"), "juristische_person", st, false)
            .await;
        let p = i
            .ok(
                &t,
                &m,
                "payment_provider.create",
                json!({ "name": format!("Muster Pay {email}"), "seat": "inland" }),
            )
            .await["payment_provider_id"]
            .as_str()
            .unwrap()
            .to_string();
        mandanten.push((t, m, p));
    }
    let (ta, a, pa) = &mandanten[0];
    let (tb, b, pb) = &mandanten[1];
    let (tc, c, pc) = &mandanten[2];
    i.ok(
        ta,
        a,
        "payment_provider.create",
        json!({ "name": "Muster Kartendienst", "seat": "inland" }),
    )
    .await;
    // A: a payout linked on the day of its credit, the method "bank credit". B: the old question is open.
    let konto = i.bankkonto(ta, a).await;
    let (s, p) = i
        .erfassen(
            ta,
            a,
            "RE-300",
            "2026-06-01",
            "erloes_inland_19",
            "100.00",
            None,
            "noch_offen",
        )
        .await;
    assert_eq!(s, 200, "{p}");
    let u = i
        .liefern(ta, a, &konto, &[("2026-07-02", "119.00", "Muster Pay", "Auszahlung")])
        .await;
    i.ok(
        ta,
        a,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[0], "posten": [p["buchung_id"]] }),
    )
    .await;
    let konto = i.bankkonto(tb, b).await;
    let v = i
        .liefern(tb, b, &konto, &[("2026-07-03", "50.00", "Muster Pay", "Auszahlung")])
        .await;
    let mark = i
        .ok(
            tb,
            b,
            "bank_transaction.mark_payout",
            json!({ "bank_transaction_id": v[0], "payment_provider_id": pb }),
        )
        .await;
    for sql in [
        format!("insert into auszahlung (mandant_id, id, umsatz_id, zahlungsdienstleister_id, erfasst_am) values ('{a}', gen_random_uuid(), '{}', '{pa}', now())", u[0]),
        format!("update zahlungsdienstleister set vereinnahmung = 'bank_credit', vereinnahmung_seit = '2026-01-01' where id = '{pa}'"),
        "update zahlungsdienstleister set vereinnahmung = 'customer_payment', vereinnahmung_seit = '2026-01-01' where name = 'Muster Kartendienst'".into(),
        format!("update zahlungsdienstleister set vereinnahmung = 'available_balance', vereinnahmung_seit = '2026-01-01' where id = '{pc}'"),
        format!(
            "update rueckfrage set art = 'payout_receipt_method', antworten = '[\"customer_payment\", \"available_balance\", \"bank_credit\"]' where id = '{}'",
            mark["question_id"].as_str().unwrap()
        ),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&mut admin).await.unwrap();
    }
    // The earlier setting no longer counts, whether or not the migration asked yet.
    assert_eq!(
        offen(&i, ta, a, "ustva-2026-07", "payment_provider_contract")
            .await
            .len(),
        1
    );

    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../decuma-store/migrations/0156_payment_provider_contract.sql"
    );
    let sql = std::fs::read_to_string(file).unwrap();
    let backfill = format!("do $${}", sql.split_once("do $$").unwrap().1);
    let without_mandant = backfill.replace("perform set_config('decuma.mandant_id', m::text, true);", "");
    assert_ne!(backfill, without_mandant);
    let read = "select m.anzeigename || ' ' || coalesce(r.bezug->>'zeile', '') || ' ' || r.art || ' ' || r.zustand
         from rueckfrage r join mandant m using (mandant_id)
         where r.art in ('payout_receipt_method', 'payment_provider_contract') order by m.erstellt_am, r.art desc";
    let mut owner = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.owner)
        .await
        .unwrap();
    let bypasses: bool =
        sqlx::query_scalar("select rolsuper or rolbypassrls from pg_roles where rolname = current_user")
            .fetch_one(&mut owner)
            .await
            .unwrap();
    assert!(!bypasses, "the owner role must not bypass row-level security");
    let before: Vec<String> = sqlx::query_scalar(read).fetch_all(&mut admin).await.unwrap();
    assert_eq!(before.len(), 1, "{before:?}");
    // Without the Mandant set the owner reads no row: the run is green and changes nothing.
    sqlx::raw_sql(sqlx::AssertSqlSafe(without_mandant))
        .execute(&mut owner)
        .await
        .unwrap();
    let broken: Vec<String> = sqlx::query_scalar(read).fetch_all(&mut admin).await.unwrap();
    assert_eq!(broken, before);
    sqlx::raw_sql(sqlx::AssertSqlSafe(backfill.clone()))
        .execute(&mut owner)
        .await
        .unwrap();
    let after: Vec<String> = sqlx::query_scalar(read).fetch_all(&mut admin).await.unwrap();
    println!("before {before:#?}\nwithout the Mandant {broken:#?}\nafter {after:#?}");
    let of = async |m: &str, art: &str, z: &str| -> i64 {
        let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
            .await
            .unwrap();
        sqlx::query_scalar("select count(*) from rueckfrage where mandant_id = $1::uuid and art = $2 and zustand = $3")
            .bind(m)
            .bind(art)
            .bind(z)
            .fetch_one(&mut db)
            .await
            .unwrap()
    };
    let (old, new) = ("payout_receipt_method", "payment_provider_contract");
    // A second run asks nothing again (15); no day of an order is known, so every period before waits (10).
    sqlx::raw_sql(sqlx::AssertSqlSafe(backfill))
        .execute(&mut owner)
        .await
        .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>(read)
            .fetch_all(&mut admin)
            .await
            .unwrap(),
        after
    );
    assert_eq!(offen(&i, ta, a, "ustva-2026-03", new).await.len(), 1);
    assert_eq!(
        (
            of(a, new, "offen").await,
            of(b, new, "offen").await,
            of(c, new, "offen").await
        ),
        (1, 1, 0)
    );
    assert_eq!((of(b, old, "zurueckgezogen").await, of(b, old, "offen").await), (1, 0));

    // B: in the case of the old question, answerable; its period waits.
    let q = rueckfragen(&i, new).await;
    assert_eq!(q.len(), 2, "{q:?}");
    assert_eq!(offen(&i, tb, b, "ustva-2026-07", new).await.len(), 1);
    let l = i.q(tc, c, "payment_provider.list", json!({})).await;
    assert!(l["rows"][0]["contract"].is_null(), "{l}");
    let l = i.q(ta, a, "payment_provider.list", json!({})).await;
    assert_eq!(l["rows"][0]["name"], "Muster Kartendienst", "{l}");
    assert_eq!(
        (&l["rows"][0]["contract"], &l["rows"][1]["contract"]),
        (&json!("collects"), &Value::Null),
        "{l}"
    );
    let mine = q
        .iter()
        .find(|(_, bezug)| bezug["payment_provider_id"] == json!(pa))
        .unwrap();
    i.ok(
        ta,
        a,
        "question.answer",
        json!({ "question_id": mine.0, "answer": "collects" }),
    )
    .await;
    let l = i.q(ta, a, "payment_provider.list", json!({})).await;
    let p = &l["rows"][1];
    assert_eq!(
        (&p["contract"], &p["payouts_to_review"][0]["counted_on"]),
        (&json!("collects"), &json!("2026-07-02")),
        "{p}"
    );
    assert!(offen(&i, ta, a, "ustva-2026-07", new).await.is_empty());
    assert_eq!(offen(&i, ta, a, "ustva-2026-07", "payout_receipt_day").await.len(), 1);
    i.ende().await;
}

/// Credit of the issuer's own services (catalog ustva-rc-guthaben-005): the period is the month of the
/// credit, the day itself decides Kennzahl 67 when the taxation changes inside the month; without the
/// day it is asked then, and the last day of the month is recorded nowhere.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_day_of_a_credit_decides_the_deduction() {
    let i = start("2026-05-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("guthaben@example.org", "juristische_person", "soll", true)
        .await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-03-18", "kleinunternehmer": false }),
    )
    .await;
    let record = async |nr: &str, credited: Option<&str>| {
        let b = i.beleg(&t, &m, nr).await;
        i.cmd(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": b["beleg_id"], "paid": "noch_offen", "belegdaten": { "issuer": "Guthaben Muster Ltd", "belegdatum": "2026-03-12",
                "rechnungsnummer": nr, "prepaid_credit": true, "leistungsdatum": credited,
                "rows": [{ "category": "software_eu", "netto": "50.00" }] } }),
        )
        .await
    };
    let (s, e) = record("G-0", None).await;
    assert!(
        s == 422 && e["detail"].as_str().unwrap().contains("Tag der Gutschrift"),
        "{e}"
    );
    for (nr, day) in [("G-1", "2026-03-10"), ("G-2", "2026-03-20")] {
        let (s, r) = record(nr, Some(day)).await;
        assert_eq!(s, 200, "{r}");
        let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
            .await
            .unwrap();
        let (counts, vorsteuer, recorded): (Option<chrono::NaiveDate>, bool, Option<String>) = sqlx::query_as(
            "select max(l.meldedatum), bool_or(l.rolle = 'vorsteuer'),
               (select d.felder->'leistungsdatum'->>'wert' from buchung_beleg x join belegdaten d using (beleg_id)
                where x.buchung_id = $1::uuid order by d.nr desc limit 1)
             from buchungszeile l where l.buchung_id = $1::uuid",
        )
        .bind(r["buchung_id"].as_str().unwrap())
        .fetch_one(&mut db)
        .await
        .unwrap();
        assert_eq!(counts.map(|d| d.to_string()).as_deref(), Some("2026-03-31"));
        assert_eq!((vorsteuer, recorded.as_deref()), (nr == "G-2", Some(day)), "{nr}");
    }
    i.ende().await;
}

/// The ways around the day of a payout under Istversteuerung (review): a payment recorded by bank, a
/// capture or "kein Beleg" on a marked payout is refused; closing the case leaves the contract question
/// open; only a person takes the mark back; a Kleinunternehmer is not asked; a payout after the change to
/// Soll still needs its day; a corrected contract names links made under the other answer.
#[tokio::test(flavor = "multi_thread")]
async fn slow_no_way_around_the_day_of_a_payout() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("umweg@example.org", "juristische_person", "ist", false).await;
    let konto = i.bankkonto(&t, &m).await;
    let mut posten = vec![];
    for nr in ["RE-401", "RE-402", "RE-403"] {
        let (s, p) = i
            .erfassen(
                &t,
                &m,
                nr,
                "2026-06-01",
                "erloes_inland_19",
                "100.00",
                None,
                "noch_offen",
            )
            .await;
        assert_eq!(s, 200, "{p}");
        posten.push(p["buchung_id"].clone());
    }
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-07-02", "119.00", "Muster Pay", "Auszahlung 1"),
                ("2026-07-03", "119.00", "Muster Pay", "Auszahlung 2"),
                ("2026-07-06", "77.00", "Muster Pay", "Auszahlung 3"),
            ],
        )
        .await;
    let p = i
        .ok(
            &t,
            &m,
            "payment_provider.create",
            json!({ "name": "Muster Pay", "seat": "inland" }),
        )
        .await;
    let provider = &p["payment_provider_id"];
    let mut q = Value::Null;
    for x in &u {
        let r = i
            .ok(
                &t,
                &m,
                "bank_transaction.mark_payout",
                json!({ "bank_transaction_id": x, "payment_provider_id": provider }),
            )
            .await;
        q = r["question_id"].clone();
    }
    // 6a: the question is answered, not closed.
    let case: String = {
        let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
            .await
            .unwrap();
        sqlx::query_scalar("select vorgang_id::text from rueckfrage where id = $1::uuid")
            .bind(q.as_str().unwrap())
            .fetch_one(&mut db)
            .await
            .unwrap()
    };
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "case.resolve_without_buchung",
            json!({ "case_id": case, "reason": "kein_geschaeftsvorfall" }),
        )
        .await;
    assert_eq!(s, 409, "{e}");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": q, "answer": "collects" }),
    )
    .await;
    // 2: a payment recorded by bank on the day of the credit.
    let pay = i
        .ok(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": posten[0] }], "date": "2026-07-02", "weg": "bank", "bank_account_id": konto }),
        )
        .await;
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[0], "zahlung_buchung_id": pay["buchung_id"] }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    // 12: a capture, with the day or without; "kein Beleg".
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[2], "customer_paid_on": "2026-06-30", "erfassung": { "eigenbeleg": { "rationale": "x", "empfaenger": "y", "zweck": "z" },
                "belegdaten": { "belegdatum": "2026-07-06", "rows": [{ "category": "erloes_inland_19", "brutto": "77.00", "steuersatz": "19" }] } } }),
        )
        .await;
    assert!(
        s == 422 && e["next_step"].as_str().unwrap().contains("noch offen"),
        "{e}"
    );
    let (s, e) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.clarify",
            json!({ "bank_transaction_id": u[2], "answer": "kein_beleg", "category": "erloes_inland_19", "steuersatz": "19",
                "eigenbeleg": { "rationale": "x", "empfaenger": "y", "zweck": "z" } }),
        )
        .await;
    assert_eq!((s, e["code"].as_str()), (422, Some("validation")), "{e}");
    // 1: a payout linked on the credit is not settled by the confirmation of the period.
    i.ok(
        &t,
        &m,
        "payment_provider.set_contract",
        json!({ "payment_provider_id": provider, "contract": "platform_is_customer" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[1], "posten": [posten[1]] }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "payment_provider.set_contract",
        json!({ "payment_provider_id": provider, "contract": "collects" }),
    )
    .await;
    for (from, to) in [("2026-06-01", "2026-06-30"), ("2026-07-01", "2026-07-31")] {
        i.ok(
            &t,
            &m,
            "payment_provider.confirm_payments",
            json!({ "payment_provider_id": provider, "first_day": from, "last_day": to }),
        )
        .await;
        assert_eq!(
            offen(&i, &t, &m, &format!("ustva-{}", &from[..7]), "payout_receipt_day")
                .await
                .len(),
            1
        );
    }
    i.ok(
        &t,
        &m,
        "bank_transaction.unassign",
        json!({ "bank_transaction_id": u[1] }),
    )
    .await;
    // 5: a link with a stated day under one answer, then another answer.
    i.ok(
        &t,
        &m,
        "payment_provider.set_contract",
        json!({ "payment_provider_id": provider, "contract": "buys_claim" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[1], "posten": [posten[1]], "receipt_day": "2026-07-03" }),
    )
    .await;
    let p = i
        .ok(
            &t,
            &m,
            "payment_provider.set_contract",
            json!({ "payment_provider_id": provider, "contract": "collects" }),
        )
        .await;
    assert_eq!(p["payouts_to_review"][0]["bank_transaction_id"], json!(u[1]), "{p}");
    assert_eq!(offen(&i, &t, &m, "ustva-2026-07", "payout_receipt_day").await.len(), 1);
    // 6b: a wrong mark is taken back, by a person.
    i.ok(
        &t,
        &m,
        "bank_transaction.unmark_payout",
        json!({ "bank_transaction_id": u[2] }),
    )
    .await;
    let g = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[2] }))
        .await;
    assert!(g["payout"].is_null(), "{g}");
    // 18: the confirmation can be taken back.
    let open = "provider_payments_unconfirmed";
    assert!(offen(&i, &t, &m, "ustva-2026-06", open).await.is_empty());
    i.ok(
        &t,
        &m,
        "payment_provider.confirm_payments",
        json!({ "payment_provider_id": provider, "first_day": "2026-06-01", "last_day": "2026-06-30", "complete": false }),
    )
    .await;
    assert_eq!(offen(&i, &t, &m, "ustva-2026-06", open).await.len(), 1);

    // 4: Ist until June, Soll after; the credit of July needs the day. 9: no question for a Kleinunternehmer.
    for (email, ku, from_july) in [
        ("wechsel", false, json!({ "besteuerungsart": "soll" })),
        ("klein", true, json!({})),
    ] {
        let (t, m) = i
            .mandant(&format!("{email}@example.org"), "juristische_person", "ist", ku)
            .await;
        if !from_july.as_object().unwrap().is_empty() {
            i.ok(
                &t,
                &m,
                "master_data.set_from",
                json!({ "valid_from": "2026-07-01", "besteuerungsart": "soll" }),
            )
            .await;
        }
        let konto = i.bankkonto(&t, &m).await;
        let (s, posten) = i
            .erfassen(
                &t,
                &m,
                "RE-501",
                "2026-06-01",
                if ku {
                    "erloes_kleinunternehmer"
                } else {
                    "erloes_inland_19"
                },
                "119.00",
                None,
                "noch_offen",
            )
            .await;
        assert_eq!(s, 200, "{posten}");
        let gross = if ku { "119.00" } else { "141.61" };
        let u = i
            .liefern(&t, &m, &konto, &[("2026-07-02", gross, "Muster Pay", "Auszahlung")])
            .await;
        let p = i
            .ok(
                &t,
                &m,
                "payment_provider.create",
                json!({ "name": "Muster Pay", "seat": "inland" }),
            )
            .await;
        let r = i
            .ok(
                &t,
                &m,
                "bank_transaction.mark_payout",
                json!({ "bank_transaction_id": u[0], "payment_provider_id": p["payment_provider_id"] }),
            )
            .await;
        assert_eq!(r["question_id"].is_string(), !ku, "{email} {r}");
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "bank_transaction.assign",
                json!({ "bank_transaction_id": u[0], "posten": [posten["buchung_id"]] }),
            )
            .await;
        assert_eq!(s, if ku { 200 } else { 422 }, "{email} {e}");
    }
    i.ende().await;
}

/// The small rules around a payout's day, each named when it no longer holds (review, number 20).
#[tokio::test(flavor = "multi_thread")]
async fn slow_each_rule_of_the_payout_day_holds() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("regeln@example.org", "juristische_person", "ist", false)
        .await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let konto = i.bankkonto(&t, &m).await;
    let mut posten = vec![];
    for nr in ["RE-601", "RE-602", "RE-603"] {
        let (s, p) = i
            .erfassen(
                &t,
                &m,
                nr,
                "2026-05-01",
                "erloes_inland_19",
                "100.00",
                None,
                "noch_offen",
            )
            .await;
        assert_eq!(s, 200, "{p}");
        posten.push(p["buchung_id"].clone());
    }
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[
                ("2026-05-28", "119.00", "Muster Pay", "Auszahlung RE-601"),
                ("2026-06-29", "119.00", "Muster Pay", "Auszahlung RE-602"),
            ],
        )
        .await;
    let p = i
        .ok(
            &t,
            &m,
            "payment_provider.create",
            json!({ "name": "Muster Pay", "seat": "inland" }),
        )
        .await;
    let provider = &p["payment_provider_id"];
    for x in &u {
        i.ok(
            &t,
            &m,
            "bank_transaction.mark_payout",
            json!({ "bank_transaction_id": x, "payment_provider_id": provider }),
        )
        .await;
    }
    let contract = async |c: &str| {
        i.ok(
            &t,
            &m,
            "payment_provider.set_contract",
            json!({ "payment_provider_id": provider, "contract": c }),
        )
        .await
    };
    let mut wrong = vec![];
    // Recorded at the provider only when it collects.
    let record = json!({ "posten": [{ "open_item_id": posten[2] }], "date": "2026-05-20", "weg": "payment_provider", "payment_provider_id": provider });
    if i.cmd(&t, &m, "payment.record", record.clone()).await.0 == 200 {
        wrong.push("f: a payment at a provider whose contract is open");
    }
    // Candidates that fit are not linked by the collective Command.
    if i.cmd(&t, &m, "bank_transaction.assign_matching", json!({})).await.0 != 200 {
        wrong.push("h: the collective Command stops at a payout");
    }
    let g = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
        .await;
    if !g["assignments"].as_array().unwrap().is_empty() {
        wrong.push("h: a payout linked by the collective Command");
        i.cmd(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[0] }),
        )
        .await;
        i.cmd(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[1] }),
        )
        .await;
    }
    // A day only a person states.
    contract("buys_claim").await;
    let (_, e) = i
        .cmd(
            &key,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "posten": [posten[1]], "receipt_day": "2026-06-29" }),
        )
        .await;
    if e["code"] != "needs_human" {
        wrong.push("a: a key states the day");
        i.cmd(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[1] }),
        )
        .await;
    }
    // Payments recorded under another answer are not taken.
    contract("collects").await;
    let (s, pay) = i.cmd(&t, &m, "payment.record", record).await;
    if s != 200 {
        wrong.push("a payment at a provider that collects");
    }
    contract("buys_claim").await;
    let (s, _) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "provider_payments": [pay["buchung_id"]] }),
        )
        .await;
    if s == 200 {
        wrong.push("b: a payment on a day the contract does not count");
        i.cmd(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[1] }),
        )
        .await;
    }
    // Only a period that is over is confirmed.
    contract("collects").await;
    let confirm = |to: &str| json!({ "payment_provider_id": provider, "first_day": "2026-05-01", "last_day": to });
    if i.cmd(&t, &m, "payment_provider.confirm_payments", confirm("2026-08-31"))
        .await
        .0
        == 200
    {
        wrong.push("d: a period that is not over");
    }
    i.ok(&t, &m, "payment_provider.confirm_payments", confirm("2026-07-31"))
        .await;
    // An advance holds the later periods, confirmed or not.
    if !offen(&i, &t, &m, "ustva-2026-07", "payout_receipt_day")
        .await
        .is_empty()
    {
        wrong.push("a confirmed period held");
    }
    i.ok(
        &t,
        &m,
        "bank_transaction.mark_payout",
        json!({ "bank_transaction_id": u[0], "payment_provider_id": provider, "advance": {} }),
    )
    .await;
    if offen(&i, &t, &m, "ustva-2026-07", "payout_receipt_day").await.len() != 1 {
        wrong.push("c: an advance without its arrival");
    }
    // A transmitted period is not held.
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-07", "transmitted_on": "2026-08-03", "transferticket": "et-juli", "werte": { "83": "0.00" } }),
    )
    .await;
    if !offen(&i, &t, &m, "ustva-2026-07", "payout_receipt_day")
        .await
        .is_empty()
    {
        wrong.push("g: a transmitted period held");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// A payout two periods after the change to Soll still needs its day; it holds while the period of
/// the last day under Istversteuerung is not filed (kb Nr. 9, no fixed distance); a payout marked with the
/// wrong provider is marked with the right one; a check names its provider.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_payout_long_after_the_change_and_a_wrong_provider() {
    let i = start("2026-08-31T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("spaet@example.org", "juristische_person", "ist", false).await;
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-07-01", "besteuerungsart": "soll" }),
    )
    .await;
    let konto = i.bankkonto(&t, &m).await;
    let (s, posten) = i
        .erfassen(
            &t,
            &m,
            "RE-701",
            "2026-06-01",
            "erloes_inland_19",
            "100.00",
            None,
            "noch_offen",
        )
        .await;
    assert_eq!(s, 200, "{posten}");
    let u = i
        .liefern(&t, &m, &konto, &[("2026-08-28", "119.00", "Muster Pay", "Auszahlung")])
        .await;
    let mut p = vec![];
    for name in ["Falscher Dienst", "Muster Pay"] {
        let x = i
            .ok(
                &t,
                &m,
                "payment_provider.create",
                json!({ "name": name, "seat": "inland" }),
            )
            .await;
        p.push(x["payment_provider_id"].clone());
    }
    let mut wrong = vec![];
    let mark = |p: &Value| json!({ "bank_transaction_id": u[0], "payment_provider_id": p });
    i.ok(&t, &m, "bank_transaction.mark_payout", mark(&p[0])).await;
    i.ok(
        &t,
        &m,
        "bank_transaction.unmark_payout",
        json!({ "bank_transaction_id": u[0] }),
    )
    .await;
    if i.cmd(&t, &m, "bank_transaction.mark_payout", mark(&p[1])).await.0 != 200 {
        wrong.push("21: marked with the right provider");
    }
    let g = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
        .await;
    if g["payout"]["name"] != "Muster Pay" {
        wrong.push("21: the newest mark decides the provider");
    }
    let f = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-06" })).await;
    let checks = f["checks"].as_array().unwrap();
    let held = checks.iter().find(|c| c["code"] == "payment_provider_contract");
    if held.is_none() {
        wrong.push("4b: June is held by the payout of August");
    }
    if held.is_none_or(|c| {
        c["payment_provider"]["payment_provider_id"] != p[1] || !c["text"].as_str().unwrap().contains("Muster Pay")
    }) {
        wrong.push("23: the check names its provider");
    }
    let assign = json!({ "bank_transaction_id": u[0], "posten": [posten["buchung_id"]] });
    if i.cmd(&t, &m, "bank_transaction.assign", assign.clone()).await.0 == 200 {
        wrong.push("4b: linked without a day");
        i.cmd(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[0] }),
        )
        .await;
    }
    // June is filed: not held, corrected; the day is still asked (kb Nr. 9, Nr. 7).
    i.ok(
        &t,
        &m,
        "filing.record_external",
        json!({ "meldung": "ustva-2026-06", "transmitted_on": "2026-08-30", "transferticket": "et-juni", "werte": { "83": "0.00" } }),
    )
    .await;
    let (s, _) = i.cmd(&t, &m, "bank_transaction.assign", assign.clone()).await;
    if s != 422 {
        wrong.push("4c: a filed June, linked without a day");
        i.cmd(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[0] }),
        )
        .await;
    }
    i.ok(
        &t,
        &m,
        "payment_provider.set_contract",
        json!({ "payment_provider_id": p[1], "contract": "collects" }),
    )
    .await;
    let mut with_day = assign;
    with_day["customer_paid_on"] = json!("2026-06-30");
    let (s, e) = i.cmd(&t, &m, "bank_transaction.assign", with_day).await;
    assert_eq!(s, 200, "{e}");
    let f = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-06" })).await;
    if dec(&i.kz(&t, &m, "ustva-2026-06", "81").await["exakt"]) != b("100.00") || f["state"] != "berichtigung_noetig" {
        wrong.push("4c: counted in June with the Berichtigung");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// Istversteuerung until the year-end, Soll after, a payout of early January for a payment of December
/// (kb Nr. 9, Nr. 7): the day is asked whether the December return is filed before the link or not; unfiled
/// it is held, filed it is corrected. A Posten of the Soll time needs no day once customers are stated never to
/// pay before the supply; a link on the credit is named for review.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_payout_of_january_for_a_payment_of_december() {
    let i = start("2027-01-20T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mut wrong = vec![];
    for filed in [true, false] {
        let (t, m) = i
            .mandant(
                &format!("jahreswechsel-{filed}@example.org"),
                "juristische_person",
                "ist",
                false,
            )
            .await;
        let konto = i.bankkonto(&t, &m).await;
        let mut posten = vec![];
        for (nr, day) in [
            ("RE-801", "2026-12-28"),
            ("RE-802", "2026-12-29"),
            ("RE-803", "2027-01-04"),
        ] {
            if day == "2027-01-04" {
                i.ok(
                    &t,
                    &m,
                    "master_data.set_from",
                    json!({ "valid_from": "2027-01-01", "besteuerungsart": "soll" }),
                )
                .await;
            }
            let (s, p) = i
                .erfassen(&t, &m, nr, day, "erloes_inland_19", "100.00", None, "noch_offen")
                .await;
            assert_eq!(s, 200, "{p}");
            posten.push(p["buchung_id"].clone());
        }
        let u = i
            .liefern(
                &t,
                &m,
                &konto,
                &[
                    ("2027-01-05", "119.00", "Muster Pay", "Auszahlung 1"),
                    ("2027-01-06", "119.00", "Muster Pay", "Auszahlung 2"),
                    ("2027-01-07", "119.00", "Muster Pay", "Auszahlung 3"),
                ],
            )
            .await;
        let p = i
            .ok(
                &t,
                &m,
                "payment_provider.create",
                json!({ "name": "Muster Pay", "seat": "inland" }),
            )
            .await;
        let provider = &p["payment_provider_id"];
        if filed {
            i.ok(
                &t,
                &m,
                "filing.record_external",
                json!({ "meldung": "ustva-2026-12", "transmitted_on": "2027-01-08", "transferticket": "et-dez", "werte": { "83": "0.00" } }),
            )
            .await;
        }
        for x in &u {
            i.ok(
                &t,
                &m,
                "bank_transaction.mark_payout",
                json!({ "bank_transaction_id": x, "payment_provider_id": provider }),
            )
            .await;
        }
        if offen(&i, &t, &m, "ustva-2026-12", "payment_provider_contract")
            .await
            .is_empty()
            != filed
        {
            wrong.push(format!("filed {filed}: the hold of December"));
        }
        let contract = async |c: &str| {
            i.ok(
                &t,
                &m,
                "payment_provider.set_contract",
                json!({ "payment_provider_id": provider, "contract": c }),
            )
            .await
        };
        // Linked on the credit under another answer, then corrected: named for review.
        contract("platform_is_customer").await;
        i.ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "posten": [posten[1]] }),
        )
        .await;
        let r = contract("collects").await;
        if r["payouts_to_review"].as_array().unwrap().len() != 1 {
            wrong.push(format!("filed {filed}: the link on the credit to review"));
        }
        let mut assign = json!({ "bank_transaction_id": u[0], "posten": [posten[0]] });
        let (s, _) = i.cmd(&t, &m, "bank_transaction.assign", assign.clone()).await;
        if s != 422 {
            wrong.push(format!("filed {filed}: linked without a day"));
            i.cmd(
                &t,
                &m,
                "bank_transaction.unassign",
                json!({ "bank_transaction_id": u[0] }),
            )
            .await;
        }
        assign["customer_paid_on"] = json!("2026-12-30");
        let (s, e) = i.cmd(&t, &m, "bank_transaction.assign", assign).await;
        assert_eq!(s, 200, "{e}");
        let f = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-12" })).await;
        if dec(&i.kz(&t, &m, "ustva-2026-12", "81").await["exakt"]) != b("100.00")
            || (f["state"] == "berichtigung_noetig") != filed
        {
            wrong.push(format!("filed {filed}: counted in December, {}", f["state"]));
        }
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "bank_transaction.assign",
                json!({ "bank_transaction_id": u[2], "posten": [posten[2]] }),
            )
            .await;
        // Supplied under Soll on 04.01.: it may have been paid in December, until a person says never before
        // the supply (catalog ustva-ist-017, ustva-soll-anzahlung-004).
        if s != 422 {
            wrong.push(format!(
                "filed {filed}: a Posten of the Soll time linked without a day: {e}"
            ));
        }
        i.ok(
            &t,
            &m,
            "payment_provider.set_facts",
            json!({ "payment_provider_id": provider, "never_before_supply": true }),
        )
        .await;
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "bank_transaction.assign",
                json!({ "bank_transaction_id": u[2], "posten": [posten[2]] }),
            )
            .await;
        if s != 200 {
            wrong.push(format!("filed {filed}: a Posten of the Soll time asked: {e}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// One Mandant with a payment provider whose payouts are linked.
struct Provider<'a> {
    i: &'a I,
    t: String,
    m: String,
    konto: String,
    id: Value,
}

impl<'a> Provider<'a> {
    async fn new(i: &'a I, email: &str, art: &str, soll_from: Option<&str>) -> Self {
        let (t, m) = i
            .mandant(&format!("{email}@example.org"), "juristische_person", art, false)
            .await;
        if let Some(d) = soll_from {
            i.ok(
                &t,
                &m,
                "master_data.set_from",
                json!({ "valid_from": d, "besteuerungsart": "soll" }),
            )
            .await;
        }
        let konto = i.bankkonto(&t, &m).await;
        let p = i
            .ok(
                &t,
                &m,
                "payment_provider.create",
                json!({ "name": "Muster Pay", "seat": "inland" }),
            )
            .await;
        let id = p["payment_provider_id"].clone();
        Provider { i, t, m, konto, id }
    }
    /// An invoice with one line per (category, net, own day).
    async fn invoice(&self, nr: &str, day: &str, rows: &[(&str, &str, Option<&str>)]) -> Value {
        let bel = self.i.beleg(&self.t, &self.m, nr).await;
        let rows: Vec<Value> = rows
            .iter()
            .map(|(k, n, d)| json!({ "category": k, "netto": n, "leistungsdatum": d }))
            .collect();
        let r = self
            .cmd(
                "buchung.record",
                json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": nr, "belegdatum": day,
                    "leistungsdatum": day, "rechnungsnummer": nr, "rechnung_erhalten_am": day, "rows": rows } }),
            )
            .await;
        assert_eq!(r.0, 200, "{}", r.1);
        r.1["buchung_id"].clone()
    }
    async fn cmd(&self, name: &str, p: Value) -> (u16, Value) {
        self.i.cmd(&self.t, &self.m, name, p).await
    }
    /// A credit marked as a payout.
    async fn payout(&self, day: &str, amount: &str) -> (Value, Value) {
        let u = self
            .i
            .liefern(
                &self.t,
                &self.m,
                &self.konto,
                &[(day, amount, "Muster Pay", &format!("Auszahlung {day}"))],
            )
            .await;
        let r = self
            .cmd(
                "bank_transaction.mark_payout",
                json!({ "bank_transaction_id": u[0], "payment_provider_id": self.id }),
            )
            .await;
        assert_eq!(r.0, 200, "{}", r.1);
        (json!(u[0]), r.1)
    }
    async fn assign(&self, u: &Value, posten: &Value, paid: Option<&str>) -> (u16, Value) {
        let mut p = json!({ "bank_transaction_id": u, "posten": [posten] });
        if let Some(d) = paid {
            p["customer_paid_on"] = json!(d);
        }
        self.cmd("bank_transaction.assign", p).await
    }
    async fn facts(&self, p: Value) -> (u16, Value) {
        let mut x = json!({ "payment_provider_id": self.id });
        x.as_object_mut().unwrap().extend(p.as_object().unwrap().clone());
        self.cmd("payment_provider.set_facts", x).await
    }
    async fn contract(&self, c: &str) -> Value {
        self.i
            .ok(
                &self.t,
                &self.m,
                "payment_provider.set_contract",
                json!({ "payment_provider_id": self.id, "contract": c }),
            )
            .await
    }
    async fn kz81(&self, month: &str) -> Betrag {
        dec(&self.i.kz(&self.t, &self.m, &format!("ustva-2026-{month}"), "81").await["exakt"])
    }
    /// The codes of the failed checks of a month that name the provider.
    async fn held(&self, month: &str) -> Vec<String> {
        let f = self
            .i
            .q(
                &self.t,
                &self.m,
                "filing.get",
                json!({ "meldung": format!("ustva-2026-{month}") }),
            )
            .await;
        f["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["ok"] == false && c["payment_provider"].is_object())
            .map(|c| c["code"].as_str().unwrap().to_string())
            .collect()
    }
    async fn record_filed(&self, month: &str, on: &str) {
        self.i
            .ok(
                &self.t,
                &self.m,
                "filing.record_external",
                json!({ "meldung": format!("ustva-2026-{month}"), "transmitted_on": on, "transferticket": format!("et-{month}"), "werte": { "83": "0.00" } }),
            )
            .await;
    }
}

/// Sollversteuerung, payments through a provider (catalogs ustva-soll-anzahlung-003, -004; kb
/// soll-und-istversteuerung.md, "Vereinnahmung über Zahlungsdienstleister", Regel 11; § 13 Abs. 1 Nr. 1
/// Buchst. a Satz 4 UStG): a payment before the supply and an overpayment count on the day of the
/// customer's payment; the day is asked when the possible days lead to different periods, for every line's
/// own day; a person's statement that customers never pay before the supply settles the rest, not a payout
/// credited before the supply.
#[tokio::test(flavor = "multi_thread")]
async fn slow_advances_through_a_provider_under_soll() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let p = Provider::new(&i, "soll", "soll", None).await;
    let key = i
        .ok(
            &p.t,
            &p.m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let mut wrong: Vec<String> = vec![];
    let mut check = |ok: bool, what: &str| {
        if !ok {
            wrong.push(what.into());
        }
    };
    let eur = "erloes_inland_19";
    // Asked once per provider, at the mark; the periods wait.
    let (u, r) = p.payout("2026-07-02", "119.00").await;
    let question = r["question_id"].clone();
    check(question.is_string(), "4: no question at the mark");
    let q = rueckfragen(&i, "payment_before_supply").await;
    check(q.len() == 1, "4: the question about payments before the supply");
    for m in ["06", "07"] {
        check(
            p.held(m).await == ["payment_before_supply"],
            &format!("4: {m} is not held by an unlinked payout"),
        );
    }
    check(p.held("08").await.is_empty(), "4: a later period is held");
    // -003: supplied on 31.07., paid on 30.06., credited on 02.07.
    let a = p.invoice("RE-901", "2026-07-31", &[(eur, "100.00", None)]).await;
    check(
        p.assign(&u, &a, None).await.0 == 422,
        "1: an advance linked without a day",
    );
    check(
        p.assign(&u, &a, Some("2026-06-30")).await.0 == 422,
        "1: an advance linked with the contract open",
    );
    p.contract("collects").await;
    check(
        p.assign(&u, &a, Some("2026-06-30")).await.0 == 200,
        "1: an advance with its day",
    );
    check(
        (p.kz81("06").await, p.kz81("07").await) == (b("100.00"), b("0.00")),
        "1: the advance counts in June",
    );
    // Tax-free turnover: the day is not asked (-004 number 10).
    let (u, _) = p.payout("2026-07-03", "50.00").await;
    let x = p
        .invoice("RE-902", "2026-07-31", &[("erloes_steuerfrei", "50.00", None)])
        .await;
    check(p.assign(&u, &x, None).await.0 == 200, "1: tax-free turnover asked");
    // Performed and paid after: asked while nothing bounds the days (-004 numbers 13, 14).
    let (u, r) = p.payout("2026-07-06", "119.00").await;
    check(r["question_id"] == question, "4: one question per provider");
    let x = p.invoice("RE-903", "2026-06-10", &[(eur, "100.00", None)]).await;
    check(
        p.assign(&u, &x, None).await.0 == 422,
        "1: supply of June without a bound not asked",
    );
    // The statement: by a person only, also as the answer to the question.
    let (_, e) = i
        .cmd(
            &key,
            &p.m,
            "payment_provider.set_facts",
            json!({ "payment_provider_id": p.id, "never_before_supply": true }),
        )
        .await;
    check(e["code"] == "needs_human", "3: a key states it");
    if question.is_string() {
        let (_, e) = i
            .cmd(
                &key,
                &p.m,
                "question.answer",
                json!({ "question_id": question, "answer": "never" }),
            )
            .await;
        check(e["code"] == "needs_human", "3: a key answers the question");
        let (s, _) = p
            .cmd("question.answer", json!({ "question_id": question, "answer": "never" }))
            .await;
        check(s == 200, "3: a person answers the question");
    }
    check(
        p.held("06").await.is_empty() && p.held("07").await.is_empty(),
        "3: held after the statement",
    );
    check(p.assign(&u, &x, None).await.0 == 200, "3: supply of June, stated");
    check(p.kz81("06").await == b("200.00"), "3: the supply counts in June");
    let in_june = u.clone();
    // Credited before the supply: the statement does not settle it (-004 number 16).
    let (u, _) = p.payout("2026-07-07", "119.00").await;
    let x = p.invoice("RE-904", "2026-07-31", &[(eur, "100.00", None)]).await;
    check(
        p.assign(&u, &x, None).await.0 == 422,
        "3: credited before the supply, not asked",
    );
    check(
        p.assign(&u, &x, Some("2026-07-01")).await.0 == 200 && p.kz81("07").await == b("100.00"),
        "3: credited before the supply, with the day",
    );
    // Overpaid: the excess counts on the day of the customer's payment.
    let (u, _) = p.payout("2026-07-08", "129.00").await;
    let x = p.invoice("RE-905", "2026-06-10", &[(eur, "100.00", None)]).await;
    check(p.assign(&u, &x, None).await.0 == 422, "1: an overpayment without a day");
    check(
        p.assign(&u, &x, Some("2026-06-30")).await.0 == 200 && p.kz81("06").await == b("308.40"),
        "1: the excess counts in June",
    );
    // 27: a line of its own day, after the credit; the other lines performed.
    let (u, _) = p.payout("2026-07-09", "238.00").await;
    let x = p
        .invoice(
            "RE-906",
            "2026-06-10",
            &[(eur, "100.00", None), (eur, "100.00", Some("2026-07-31"))],
        )
        .await;
    check(
        p.assign(&u, &x, None).await.0 == 422,
        "27: a line of July paid before it, not asked",
    );
    check(
        p.assign(&u, &x, Some("2026-06-30")).await.0 == 200 && p.kz81("06").await == b("508.40"),
        &format!("27: both lines in June, {}", p.kz81("06").await),
    );
    // 27: the header after the credit, the line performed in June: nothing to ask.
    let (u, _) = p.payout("2026-07-10", "119.00").await;
    let x = p
        .invoice("RE-907", "2026-07-31", &[(eur, "100.00", Some("2026-06-12"))])
        .await;
    let (s, e) = p.assign(&u, &x, None).await;
    check(s == 200, &format!("27: a line performed in June asked: {e}"));
    check(
        p.kz81("06").await == b("608.40"),
        &format!("27: the line in June, {}", p.kz81("06").await),
    );
    // 26: an advance taken back with the mark.
    let (u, _) = p.payout("2026-07-13", "70.00").await;
    let mark = json!({ "bank_transaction_id": u, "payment_provider_id": p.id });
    let mut advance = mark.clone();
    advance["advance"] = json!({});
    p.cmd("bank_transaction.mark_payout", advance).await;
    check(
        !p.held("07").await.is_empty(),
        "26: an advance holds, whatever was stated",
    );
    p.cmd("bank_transaction.unmark_payout", json!({ "bank_transaction_id": u }))
        .await;
    p.cmd("bank_transaction.mark_payout", mark).await;
    check(
        p.held("07").await.is_empty(),
        "26: the advance survives the mark taken back",
    );
    // Taken back: the linked payout is named for review, the periods wait again (Regel 7).
    let (s, r) = p.facts(json!({ "never_before_supply": false })).await;
    check(
        s == 200
            && r["payouts_to_review"]
                .as_array()
                .is_some_and(|l| l.iter().any(|x| x["bank_transaction_id"] == in_june)),
        &format!("3: taken back, nothing named: {r}"),
    );
    check(!p.held("06").await.is_empty(), "3: taken back, June not held");
    // The start of the connection bounds the days (-004 number 13): July not before it.
    let (s, _) = p
        .facts(json!({ "never_before_supply": true, "connected_since": "2026-07-01" }))
        .await;
    check(s == 200, "the connection");
    let (s, _) = p.facts(json!({ "never_before_supply": false })).await;
    check(
        s == 200 && p.held("06").await.is_empty() && !p.held("07").await.is_empty(),
        "the connection bounds the periods that wait",
    );
    // 29, the normal user under Soll: twelve payouts of performed supplies, one question, then none.
    let n = Provider::new(&i, "normal", "soll", None).await;
    let (mut questions, mut asked) = (std::collections::BTreeSet::new(), 0);
    for k in 1..=12 {
        let x = n
            .invoice(&format!("RN-{k}"), "2026-06-10", &[(eur, "100.00", None)])
            .await;
        let (u, r) = n.payout(&format!("2026-07-{k:02}"), "119.00").await;
        if r["question_id"].is_string() {
            questions.insert(r["question_id"].to_string());
        }
        if k == 1 {
            n.facts(json!({ "never_before_supply": true })).await;
        }
        asked += (n.assign(&u, &x, None).await.0 != 200) as u32;
    }
    check(
        (questions.len(), asked) == (1, 0),
        &format!("4: a normal user is asked {questions:?}, links refused {asked}"),
    );
    check(
        n.held("06").await.is_empty() && n.held("07").await.is_empty(),
        "4: a normal user is held",
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// The change of the Besteuerungsart (catalog ustva-ist-017; kb Regel 12; Abschnitt 13.6 Abs. 1 Satz 2 and
/// Abs. 3 UStAE): an advance stays in the period of the customer's payment, else the method on the day of
/// the supply decides; the statement never releases an unlinked payout that may pay a supply under
/// Istversteuerung, and is only a lower bound for one that is linked.
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_advance_across_the_change_of_the_besteuerungsart() {
    let i = start("2026-08-31T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mut wrong: Vec<String> = vec![];
    let mut check = |ok: bool, what: &str| {
        if !ok {
            wrong.push(what.into());
        }
    };
    let eur = "erloes_inland_19";
    // Number 1 and 5: Ist until June, supplied under Soll in July, paid in June, credited in July.
    for filed in [false, true] {
        let p = Provider::new(&i, &format!("w1{filed}"), "ist", Some("2026-07-01")).await;
        p.contract("collects").await;
        if filed {
            p.record_filed("06", "2026-07-20").await;
        }
        let x = p.invoice("RE-911", "2026-07-31", &[(eur, "100.00", None)]).await;
        let (u, _) = p.payout("2026-07-02", "119.00").await;
        check(
            p.held("06").await.is_empty() == filed && !p.held("07").await.is_empty(),
            &format!("28: filed {filed}: the unlinked payout"),
        );
        check(
            p.assign(&u, &x, None).await.0 == 422,
            &format!("28: filed {filed}: an advance across the change linked without a day"),
        );
        check(
            p.assign(&u, &x, Some("2026-06-28")).await.0 == 200
                && (p.kz81("06").await, p.kz81("07").await) == (b("100.00"), b("0.00")),
            &format!("28: filed {filed}: counted in June"),
        );
    }
    // Number 11: supplied under Ist in June, the statement bounds the days by the supply.
    let p = Provider::new(&i, "w11", "ist", Some("2026-07-01")).await;
    p.contract("collects").await;
    p.facts(json!({ "never_before_supply": true })).await;
    let x = p.invoice("RE-912", "2026-06-10", &[(eur, "100.00", None)]).await;
    let (u, _) = p.payout("2026-07-02", "119.00").await;
    check(
        p.assign(&u, &x, None).await.0 == 422,
        "11: supplied under Ist, not asked",
    );
    // Number 12: not linked, an open supply under Ist: held in spite of the statement.
    check(
        !p.held("06").await.is_empty() && !p.held("07").await.is_empty(),
        "12: released although it may pay a supply under Ist",
    );
    // 29: the last period under Ist is filed; only the open Posten of that time keeps the hold and the question.
    for month in ["06"] {
        p.record_filed(month, "2026-07-20").await;
    }
    check(
        p.held("06").await.is_empty() && !p.held("07").await.is_empty(),
        "29: June is filed, the open Posten of it keeps July",
    );
    let o = Provider::new(&i, "w29", "ist", Some("2026-07-01")).await;
    o.facts(json!({ "never_before_supply": true, "ist_supplies_recorded": true }))
        .await;
    o.record_filed("06", "2026-07-20").await;
    let (u, r) = o.payout("2026-08-03", "119.00").await;
    check(
        r["question_id"].is_null() && o.held("07").await.is_empty(),
        "29: no Posten of the Ist time, still asked",
    );
    let x = o.invoice("RE-913", "2026-06-10", &[(eur, "100.00", None)]).await;
    let (_, r) = o.payout("2026-08-04", "119.00").await;
    check(
        r["question_id"].is_string() && o.held("07").await == ["payment_provider_contract"; 2],
        "29: an open Posten of the Ist time, not asked",
    );
    o.contract("collects").await;
    check(
        o.assign(&u, &x, Some("2026-07-31")).await.0 == 200 && o.kz81("07").await == b("100.00"),
        "4 of 017: supplied under Ist, paid in July",
    );
    check(o.held("07").await.is_empty(), "29: the Posten is paid, July still held");
    // Number 8: the other direction, supplied under Soll, paid and credited under Ist: the supply decides.
    let p = Provider::new(&i, "w8", "soll", None).await;
    i.ok(
        &p.t,
        &p.m,
        "master_data.set_from",
        json!({ "valid_from": "2026-07-01", "besteuerungsart": "ist" }),
    )
    .await;
    p.contract("collects").await;
    p.facts(json!({ "never_before_supply": true })).await;
    let x = p.invoice("RE-914", "2026-06-10", &[(eur, "100.00", None)]).await;
    let y = p.invoice("RE-915", "2026-07-20", &[(eur, "100.00", None)]).await;
    let (u, _) = p.payout("2026-07-08", "119.00").await;
    let (s, e) = p.assign(&u, &x, None).await;
    check(s == 200, &format!("8: supplied under Soll, asked: {e}"));
    // Number 9: an advance of June for a supply under Ist in July.
    let (u, _) = p.payout("2026-07-09", "119.00").await;
    check(
        p.assign(&u, &y, None).await.0 == 422 && p.assign(&u, &y, Some("2026-06-30")).await.0 == 200,
        "9: an advance of June",
    );
    check(
        (p.kz81("06").await, p.kz81("07").await) == (b("200.00"), b("0.00")),
        &format!("8, 9: June {} July {}", p.kz81("06").await, p.kz81("07").await),
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// The change of the Besteuerungsart recorded AFTER the booking (kb soll-und-istversteuerung.md, Regel 12): an
/// advance stays in the period of its receipt, in both directions, by bank and through a provider, filed and not;
/// what is left follows the method on the day of the supply. `unstamped`: booked while the advance line did not
/// keep the day of its supply.
#[tokio::test(flavor = "multi_thread")]
async fn an_advance_stays_when_the_change_is_recorded_after_it() {
    let i = start("2026-08-31T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let mut wrong: Vec<String> = vec![];
    for (from, to) in [("soll", "ist"), ("ist", "soll")] {
        // The distinct classes: by bank and filed, through a provider and unstamped.
        for (bank, filed, unstamped) in [(true, true, false), (false, false, true)] {
            let name = format!("nach-{from}-{bank}-{filed}-{unstamped}");
            let p = Provider::new(&i, &name, from, None).await;
            let x = p
                .invoice("RE-921", "2026-07-31", &[("erloes_inland_19", "100.00", None)])
                .await;
            if bank {
                let r = p
                    .cmd(
                        "payment.record",
                        json!({ "posten": [{ "open_item_id": x, "amount": "59.50" }], "date": "2026-06-30", "weg": "bank" }),
                    )
                    .await;
                assert_eq!(r.0, 200, "{}", r.1);
            } else {
                p.contract("collects").await;
                let (u, _) = p.payout("2026-07-02", "59.50").await;
                let r = p.assign(&u, &x, Some("2026-06-30")).await;
                assert_eq!(r.0, 200, "{}", r.1);
            }
            if unstamped {
                sqlx::raw_sql("set session_replication_role = replica; update buchungszeile set leistung_meldedatum = null where not bei_zahlung and meldedatum is not null; set session_replication_role = default")
                    .execute(&mut admin)
                    .await
                    .unwrap();
            }
            if filed {
                i.ok(
                    &p.t,
                    &p.m,
                    "filing.record_external",
                    json!({ "meldung": "ustva-2026-06", "transmitted_on": "2026-07-10", "transferticket": "et-06", "werte": { "81": "50", "83": "9.50" } }),
                )
                .await;
            }
            let before = p.kz81("06").await;
            i.ok(
                &p.t,
                &p.m,
                "master_data.set_from",
                json!({ "valid_from": "2026-07-01", "besteuerungsart": to }),
            )
            .await;
            let got = (before, p.kz81("06").await, p.kz81("07").await);
            let july = if to == "soll" { "50.00" } else { "0.00" };
            if got != (b("50.00"), b("50.00"), b(july)) {
                wrong.push(format!("{name}: before, June, July {got:?}"));
            }
            // The rest, paid in August: under Ist in August, under Soll already in July.
            let r = p
                .cmd(
                    "payment.record",
                    json!({ "posten": [{ "open_item_id": x }], "date": "2026-08-12", "weg": "bank" }),
                )
                .await;
            assert_eq!(r.0, 200, "{}", r.1);
            let got = (p.kz81("06").await, p.kz81("07").await, p.kz81("08").await);
            let august = if to == "soll" { "0.00" } else { "50.00" };
            if got != (b("50.00"), b(july), b(august)) {
                wrong.push(format!("{name}: rest, June, July, August {got:?}"));
            }
            // Nothing that only the change left without a period blocks the return.
            for m in ["06", "07", "08"] {
                let f =
                    p.i.q(
                        &p.t,
                        &p.m,
                        "filing.get",
                        json!({ "meldung": format!("ustva-2026-{m}") }),
                    )
                    .await;
                if f["checks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["code"] == "zeitraum_offen" && c["ok"] == false)
                {
                    wrong.push(format!("{name}: {m} zeitraum_offen"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// A payment recorded under Sollversteuerung before a change to Istversteuerung recorded later (kb
/// soll-und-istversteuerung.md, Regel 12: a supply under Istversteuerung counts in the period of the receipt; § 13
/// Abs. 1 Nr. 1 Buchst. b UStG, Abschnitt 13.6 Abs. 3 UStAE) carries no line of its receipt: its period waits until
/// the payment is booked again, per invoice and per tax line. One payment for two invoices (one of them an advance);
/// one invoice with lines on both sides of the change.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_payment_booked_before_the_change_to_ist_holds_per_invoice_and_line() {
    let i = start("2026-08-31T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mut wrong: Vec<String> = vec![];
    let held = async |p: &Provider<'_>, m: &str| -> bool {
        let f = i
            .q(
                &p.t,
                &p.m,
                "filing.get",
                json!({ "meldung": format!("ustva-2026-{m}") }),
            )
            .await;
        f["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["code"] == "paid_before_change" && c["ok"] == false)
    };
    // Collective: X supplied 10.06., Y supplied 31.07., both paid in full on 05.07. by one payment; Ist from 01.06.
    let p = Provider::new(&i, "sammel", "soll", None).await;
    let x = p
        .invoice("RE-981", "2026-06-10", &[("erloes_inland_19", "100.00", None)])
        .await;
    let y = p
        .invoice("RE-982", "2026-07-31", &[("erloes_inland_19", "100.00", None)])
        .await;
    let r = p
        .cmd(
            "payment.record",
            json!({ "posten": [{ "open_item_id": x }, { "open_item_id": y }], "date": "2026-07-05", "weg": "bank" }),
        )
        .await;
    assert_eq!(r.0, 200, "{}", r.1);
    i.ok(
        &p.t,
        &p.m,
        "master_data.set_from",
        json!({ "valid_from": "2026-06-01", "besteuerungsart": "ist" }),
    )
    .await;
    if !held(&p, "07").await {
        wrong.push(format!(
            "collective: July not held, Kz 81 June/July {} {}",
            p.kz81("06").await,
            p.kz81("07").await
        ));
    }
    // Two days: lines of 20.05. (Soll) and 10.06. (Ist after the change), 238.00 paid 05.07.
    let q = Provider::new(&i, "zwei-tage", "soll", None).await;
    let z = q
        .invoice(
            "RE-983",
            "2026-06-10",
            &[
                ("erloes_inland_19", "100.00", Some("2026-05-20")),
                ("erloes_inland_19", "100.00", Some("2026-06-10")),
            ],
        )
        .await;
    let r = q
        .cmd(
            "payment.record",
            json!({ "posten": [{ "open_item_id": z }], "date": "2026-07-05", "weg": "bank" }),
        )
        .await;
    assert_eq!(r.0, 200, "{}", r.1);
    i.ok(
        &q.t,
        &q.m,
        "master_data.set_from",
        json!({ "valid_from": "2026-06-01", "besteuerungsart": "ist" }),
    )
    .await;
    if q.kz81("05").await != b("100.00") || !held(&q, "07").await {
        wrong.push(format!(
            "two days: May {}, July held {}",
            q.kz81("05").await,
            held(&q, "07").await
        ));
    }
    // Booked again under Istversteuerung: nothing held, July 100.
    i.ok(&q.t, &q.m, "buchung.storno", json!({ "buchung_id": r.1["buchung_id"] }))
        .await;
    let r = q
        .cmd(
            "payment.record",
            json!({ "posten": [{ "open_item_id": z }], "date": "2026-07-05", "weg": "bank" }),
        )
        .await;
    assert_eq!(r.0, 200, "{}", r.1);
    if held(&q, "07").await || q.kz81("07").await != b("100.00") || q.kz81("05").await != b("100.00") {
        wrong.push(format!(
            "booked again: July {} held {}",
            q.kz81("07").await,
            held(&q, "07").await
        ));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// A payout captured with its invoice, or without a Beleg, whose supply turns out to come after the credit is
/// refused after the booking and leaves nothing booked (Regel 11; nothing stated, Sollversteuerung).
#[tokio::test(flavor = "multi_thread")]
async fn a_captured_advance_of_a_payout_is_refused_and_not_booked() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let p = Provider::new(&i, "gate", "soll", None).await;
    let mut wrong: Vec<String> = vec![];
    let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let mut count = async || -> i64 {
        sqlx::query_scalar("select count(*) from buchung")
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    let before = count().await;
    let (u, _) = p.payout("2026-07-02", "119.00").await;
    let bel = i.beleg(&p.t, &p.m, "RE-931").await;
    let (s, e) = p
        .cmd(
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u, "erfassung": { "beleg_id": bel["beleg_id"], "belegdaten": { "belegart": "rechnung", "issuer": "RE-931",
                "belegdatum": "2026-07-01", "leistungsdatum": "2026-07-31", "rechnungsnummer": "RE-931", "rechnung_erhalten_am": "2026-07-01",
                "rows": [{ "category": "erloes_inland_19", "netto": "100.00" }] } } }),
        )
        .await;
    if s != 422 || !e.to_string().contains("Auszahlung von Muster Pay") {
        wrong.push(format!("the capture of an advance: {s} {e}"));
    }
    let (s, e) = p
        .cmd(
            "bank_transaction.clarify",
            json!({ "bank_transaction_id": u, "answer": "kein_beleg", "category": "erloes_inland_19", "steuersatz": "19",
                "eigenbeleg": { "rationale": "x", "empfaenger": "y", "zweck": "z" } }),
        )
        .await;
    if s != 422 || !e.to_string().contains("Auszahlung von Muster Pay") {
        wrong.push(format!("no Beleg for an advance: {s} {e}"));
    }
    if count().await != before || p.kz81("06").await != b("0.00") || p.kz81("07").await != b("0.00") {
        wrong.push("something is booked".into());
    }
    // A supply performed before the credit passes once a person stated that nobody pays before it.
    p.facts(json!({ "never_before_supply": true })).await;
    let bel = i.beleg(&p.t, &p.m, "RE-932").await;
    let (s, e) = p
        .cmd(
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u, "erfassung": { "beleg_id": bel["beleg_id"], "belegdaten": { "belegart": "rechnung", "issuer": "RE-932",
                "belegdatum": "2026-06-12", "leistungsdatum": "2026-06-10", "rechnungsnummer": "RE-932", "rechnung_erhalten_am": "2026-06-12",
                "rows": [{ "category": "erloes_inland_19", "netto": "100.00" }] } } }),
        )
        .await;
    if s != 200 || p.kz81("06").await != b("100.00") {
        wrong.push(format!("a supply of June: {s} {e}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// What releases the payouts not linked after Istversteuerung (kb Regel 11, catalog ustva-ist-019): the last
/// period of it filed (or before these books begin), no open Posten of it, and a person's confirmation that every
/// supply of it is recorded; and the facts that bound a sold claim (Regel 3, catalog ustva-ist-018).
#[tokio::test(flavor = "multi_thread")]
async fn slow_what_a_person_states_releases_the_payouts() {
    let i = start("2026-08-31T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mut wrong: Vec<String> = vec![];
    let mut check = |ok: bool, what: String| {
        if !ok {
            wrong.push(what);
        }
    };
    // -019 numbers 5 and 7.
    let p = Provider::new(&i, "ist019", "ist", Some("2026-07-01")).await;
    p.contract("collects").await;
    p.facts(json!({ "never_before_supply": true })).await;
    p.record_filed("06", "2026-07-20").await;
    p.payout("2026-07-06", "119.00").await;
    check(
        !p.held("07").await.is_empty(),
        "7: released without the confirmation".into(),
    );
    let key = i
        .ok(
            &p.t,
            &p.m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, e) = i
        .cmd(
            &key,
            &p.m,
            "payment_provider.set_facts",
            json!({ "payment_provider_id": p.id, "ist_supplies_recorded": true }),
        )
        .await;
    check(e["code"] == "needs_human", format!("a key confirms it: {e}"));
    let (s, r) = p.facts(json!({ "ist_supplies_recorded": true })).await;
    check(
        s == 200 && r["ist_supplies_recorded_until"] == "2026-06-30" && p.held("07").await.is_empty(),
        format!("5: held after the confirmation: {r}"),
    );
    // An open Posten of that time holds again; taken back it holds.
    let (s, _) = p.facts(json!({ "clear": ["ist_supplies_recorded"] })).await;
    check(
        s == 200 && !p.held("07").await.is_empty(),
        "taken back, not held".into(),
    );
    // Under Istversteuerung there is nothing to confirm.
    let q = Provider::new(&i, "ist019b", "ist", None).await;
    check(
        q.facts(json!({ "ist_supplies_recorded": true })).await.0 == 422,
        "confirmed while Istversteuerung applies".into(),
    );
    // The last period under Istversteuerung lies before these books: never filed here, released all the same.
    let o = Provider::new(&i, "vorher", "soll", None).await;
    i.ok(
        &o.t,
        &o.m,
        "master_data.set_from",
        json!({ "valid_from": "2025-01-01", "besteuerungsart": "ist", "voranmeldungszeitraum": "monat" }),
    )
    .await;
    o.invoice("RE-941", "2026-06-10", &[("erloes_inland_19", "100.00", None)])
        .await;
    o.contract("collects").await;
    o.facts(json!({ "never_before_supply": true })).await;
    o.payout("2026-07-06", "50.00").await;
    check(
        o.held("07").await == ["ist_supplies_unconfirmed"],
        format!("4: the check does not name the confirmation: {:?}", o.held("07").await),
    );
    o.facts(json!({ "ist_supplies_recorded": true })).await;
    check(
        o.held("06").await.is_empty() && o.held("07").await.is_empty(),
        "4: books that begin after Istversteuerung hold for good".into(),
    );
    // A fact given by mistake is taken back.
    let (s, r) = o
        .facts(json!({ "connected_since": "2026-07-01", "buyer_bears_risk": true }))
        .await;
    check(s == 200 && r["connected_since"] == "2026-07-01", format!("7: {r}"));
    let (s, r) = o
        .facts(json!({ "clear": ["connected_since", "buyer_bears_risk"] }))
        .await;
    check(
        s == 200 && r["connected_since"].is_null() && r["buyer_bears_risk"].is_null(),
        format!("7: not taken back: {r}"),
    );
    // -018: a sold claim, the buyer bears the risk. Number 3: performed in June, price in July, the customer pays the
    // buyer in August: August, without a question.
    let f = Provider::new(&i, "ist018", "ist", None).await;
    f.contract("buys_claim").await;
    f.facts(json!({ "buyer_bears_risk": true })).await;
    let x = f
        .invoice("RE-951", "2026-06-10", &[("erloes_inland_19", "100.00", None)])
        .await;
    let (early, _) = f.payout("2026-06-02", "119.00").await;
    let (u, _) = f.payout("2026-07-02", "119.00").await;
    let (s, e) = f.assign(&u, &x, Some("2026-08-05")).await;
    check(
        s == 200 && (f.kz81("07").await, f.kz81("08").await) == (b("0.00"), b("100.00")),
        format!("018 no. 3: {e}"),
    );
    // Numbers 4 and 8: the day unknown waits from the earliest day on; "not paid until" releases up to it.
    f.facts(json!({ "connected_since": "2026-06-01" })).await;
    let u = early;
    for m in ["06", "07"] {
        check(!f.held(m).await.is_empty(), format!("018 no. 4: {m} not held"));
    }
    let until = json!({ "bank_transaction_id": u, "until": "2026-06-30" });
    let (_, e) = i
        .cmd(&key, &p.m, "bank_transaction.set_not_paid_until", until.clone())
        .await;
    check(e["code"] == "needs_human", format!("a key states it: {e}"));
    let (s, e) = f.cmd("bank_transaction.set_not_paid_until", until).await;
    let code = |l: Vec<String>| l.iter().any(|c| c == "payout_receipt_day");
    check(
        s == 200 && !code(f.held("06").await) && code(f.held("07").await),
        format!("018 no. 8: {e}"),
    );
    let (s, _) = f
        .cmd(
            "bank_transaction.set_not_paid_until",
            json!({ "bank_transaction_id": u, "until": null }),
        )
        .await;
    check(
        s == 200 && code(f.held("06").await),
        "018 no. 8: taken back, not held".into(),
    );
    // Never the customer's day for a supply already made under Sollversteuerung.
    let g = Provider::new(&i, "soll018", "soll", None).await;
    g.contract("buys_claim").await;
    g.facts(json!({ "buyer_bears_risk": true })).await;
    let x = g
        .invoice("RE-952", "2026-06-10", &[("erloes_inland_19", "100.00", None)])
        .await;
    let (u, _) = g.payout("2026-07-02", "119.00").await;
    let (s, e) = g.assign(&u, &x, Some("2026-08-05")).await;
    check(
        s == 200 && (g.kz81("06").await, g.kz81("08").await) == (b("100.00"), b("0.00")),
        format!("Soll, already made: {e}"),
    );
    // Number 6: the customer pays the buyer a part.
    let h = Provider::new(&i, "ist018b", "ist", None).await;
    h.contract("buys_claim").await;
    h.facts(json!({ "buyer_bears_risk": true })).await;
    let x = h
        .invoice("RE-953", "2026-06-10", &[("erloes_inland_19", "100.00", None)])
        .await;
    let (s, e) = h
        .cmd(
            "payment.record",
            json!({ "posten": [{ "open_item_id": x, "amount": "59.50" }], "date": "2026-08-05", "weg": "payment_provider", "payment_provider_id": h.id }),
        )
        .await;
    check(s == 200 && h.kz81("08").await == b("50.00"), format!("018 no. 6: {e}"));
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// An advance received as a Kleinunternehmer for a turnover under regular taxation (kb kleinunternehmer-19-ustg.md,
/// "Anzahlung vor dem Übergang zur Regelbesteuerung"; catalog ustva-ku-025): Kennzahl 65 for one of an earlier
/// calendar year, whatever the Besteuerungsart becomes; else asked of a person, the periods wait; a period under
/// § 19 is declared by hand.
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_advance_received_as_a_kleinunternehmer() {
    // Payments of the year before need the limits of that year.
    let mut rules = decuma_regelwerk::eingebaut();
    for d in rules.iter_mut().filter(|d| d.name.starts_with("grenze-kleindifferenz")) {
        d.text = d.text.replace("gueltig_ab = 2026-01-01", "gueltig_ab = 2025-01-01");
    }
    let i = start("2026-10-25T10:00:00Z", rules).await;
    let mut wrong: Vec<String> = vec![];
    let mut check = |ok: bool, what: String| {
        if !ok {
            wrong.push(what);
        }
    };
    let eur = "erloes_inland_19";
    struct Ku<'a> {
        i: &'a I,
        t: String,
        m: String,
    }
    impl Ku<'_> {
        async fn cmd(&self, name: &str, p: Value) -> (u16, Value) {
            self.i.cmd(&self.t, &self.m, name, p).await
        }
        async fn status(&self, from: &str, p: Value) {
            let mut x = json!({ "valid_from": from });
            x.as_object_mut().unwrap().extend(p.as_object().unwrap().clone());
            self.i.ok(&self.t, &self.m, "master_data.set_from", x).await;
        }
        async fn invoice(&self, nr: &str, day: &str, supply: &str, kat: &str, net: &str) -> Value {
            let bel = self.i.beleg(&self.t, &self.m, nr).await;
            let r = self
                .cmd(
                    "buchung.record",
                    json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": nr, "belegdatum": day,
                        "leistungsdatum": supply, "rechnungsnummer": nr, "rechnung_erhalten_am": day, "rows": [{ "category": kat, "netto": net }] } }),
                )
                .await;
            assert_eq!(r.0, 200, "{}", r.1);
            r.1["buchung_id"].clone()
        }
        async fn pay(&self, posten: &Value, day: &str, amount: &str) -> Value {
            self.i
                .ok(
                    &self.t,
                    &self.m,
                    "payment.record",
                    json!({ "posten": [{ "open_item_id": posten, "amount": amount }], "date": day, "weg": "bank" }),
                )
                .await
        }
        async fn kz(&self, month: &str, k: &str) -> Betrag {
            dec(&self.i.kz(&self.t, &self.m, &format!("ustva-2026-{month}"), k).await["gemeldet"])
        }
        async fn held(&self, month: &str) -> Vec<Value> {
            let f = self
                .i
                .q(
                    &self.t,
                    &self.m,
                    "filing.get",
                    json!({ "meldung": format!("ustva-2026-{month}") }),
                )
                .await;
            let checks = f["checks"].as_array().unwrap().iter();
            checks
                .filter(|c| c["code"] == "ku_advance" && c["ok"] == false)
                .cloned()
                .collect()
        }
        async fn advances(&self) -> Value {
            self.i.q(&self.t, &self.m, "kleinunternehmer.status", json!({})).await["advances"].clone()
        }
    }
    let new = async |name: &str, art: &str| {
        let (t, m) = i
            .mandant(&format!("{name}@example.org"), "juristische_person", art, true)
            .await;
        Ku { i: &i, t, m }
    };
    // Numbers 2 and 3: of an earlier calendar year.
    for (art, other) in [("soll", "ist"), ("ist", "soll")] {
        let k = new(&format!("ku65-{art}"), art).await;
        k.status(
            "2025-01-01",
            json!({ "kleinunternehmer": true, "besteuerungsart": art, "voranmeldungszeitraum": "monat" }),
        )
        .await;
        k.status("2026-01-01", json!({ "kleinunternehmer": false })).await;
        let x = k.invoice("RE-961", "2026-01-20", "2026-01-20", eur, "5000.00").await;
        k.pay(&x, "2025-12-15", "2380.00").await;
        let rest = k.pay(&x, "2026-01-25", "3570.00").await;
        let got = (k.kz("01", "81").await, k.kz("01", "65").await, k.kz("01", "83").await);
        check(
            got == (b("3000"), b("380.00"), b("950.00")) && k.held("01").await.is_empty(),
            format!("2 {art}: {got:?}"),
        );
        k.status("2026-01-01", json!({ "besteuerungsart": other })).await;
        // The rest booked under Sollversteuerung carries no line of a payment under Istversteuerung: January waits
        // until it is booked again, then counts it (Kennzahl 81 3000 under Soll and Ist).
        if other == "ist" {
            let f =
                k.i.q(&k.t, &k.m, "filing.get", json!({ "meldung": "ustva-2026-01" }))
                    .await;
            let held = f["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["code"] == "paid_before_change" && c["ok"] == false);
            check(
                held,
                format!(
                    "2 soll, changed after: the rest booked before is not held: {}",
                    f["checks"]
                ),
            );
            k.i.ok(
                &k.t,
                &k.m,
                "buchung.storno",
                json!({ "buchung_id": rest["buchung_id"] }),
            )
            .await;
            k.pay(&x, "2026-01-25", "3570.00").await;
        }
        let got = (k.kz("01", "81").await, k.kz("01", "65").await);
        check(
            got == (b("3000"), b("380.00")),
            format!("2 {art}, changed after: {got:?}"),
        );
        // Number 13: supplied under § 19, the rest after the turn of the year: nothing.
        let y = k
            .invoice(
                "RE-962",
                "2025-12-15",
                "2025-12-15",
                "erloes_kleinunternehmer",
                "5950.00",
            )
            .await;
        k.pay(&y, "2025-11-11", "2380.00").await;
        let r = k.pay(&y, "2026-01-20", "3570.00").await;
        check(
            !codes(&r).contains(&"kleinunternehmer_nachversteuerung".to_string()) && k.held("01").await.is_empty(),
            format!("13 {art}: {r}"),
        );
        // A Verzicht that reaches back (kb Regel 5): the payment is booked anew.
        k.status("2025-01-01", json!({ "kleinunternehmer": false })).await;
        check(
            k.held("01").await.len() == 1,
            format!("5 {art}: a payment booked as Nachsteuer by other facts does not hold"),
        );
    }
    // Number 8: the limit crossed on 03.08., everything received before: whether and when is asked.
    let k = new("ku8", "soll").await;
    k.status("2026-08-03", json!({ "kleinunternehmer": false })).await;
    let key = i
        .ok(
            &k.t,
            &k.m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let x = k.invoice("RE-963", "2026-09-10", "2026-09-10", eur, "5000.00").await;
    k.pay(&x, "2026-05-11", "5950.00").await;
    let held = k.held("09").await;
    check(
        held.len() == 1 && k.held("08").await.is_empty() && k.held("10").await.is_empty(),
        format!("8: {held:?}"),
    );
    let a = held.first().map(|c| c["ku_advance"].clone()).unwrap_or_default();
    check(
        a["answers"] == json!(["receipt", "supply", "not_taxable"]) && a["counts"].is_null() && a["tax"] == "950.00",
        format!("8: {a}"),
    );
    let answer =
        |counts: &str, declared: bool| json!({ "payment_id": a["payment_id"], "counts": counts, "declared": declared });
    let set = "kleinunternehmer.set_advance_period";
    let (_, e) = i.cmd(&key, &k.m, set, answer("receipt", false)).await;
    check(e["code"] == "needs_human", format!("8: a key answers: {e}"));
    // A key deciding for the person (ADR 0061): the tax status is a major decision whatever the
    // amount, until the Inhaber takes it off the list of major decisions.
    let agent = i
        .ok(
            &k.t,
            &k.m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write", "decision"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let decide = async |p: Value| {
        let r = i
            .http
            .post(format!("{}/v1/commands/{set}", i.url))
            .bearer_auth(&agent)
            .header("decuma-mandant", &k.m)
            .json(&json!({ "payload": p, "rationale": "Die Inhaberin sagt es" }))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json::<Value>().await.unwrap())
    };
    let (_, e) = decide(answer("crossing", false)).await;
    check(
        e["code"] == "needs_human"
            && (e.to_string().contains("major decisions") || e.to_string().contains("großen Entscheidungen")),
        format!("8: the tax status is major: {e}"),
    );
    i.ok(
        &k.t,
        &k.m,
        "delegation.set_major_decisions",
        json!({ "amount_limit": "1000.00", "correction_keeps_release": true, "major_commands": [] }),
    )
    .await;
    let (_, e) = decide(answer("crossing", false)).await;
    // Past the check of who decides, an answer not offered is refused as for anyone.
    check(
        e["code"] != "needs_human",
        format!("8: off the list the key decides: {e}"),
    );
    let (s, _) = k.cmd(set, answer("crossing", false)).await;
    check(s != 200, "8: an answer that was not offered".into());
    let (s, r) = k.cmd(set, answer("receipt", false)).await;
    check(
        s == 200 && r["by_hand"] == json!({ "day": "2026-05-11", "net": "5000.00", "tax": "950.00" }),
        format!("9: {r}"),
    );
    check(
        k.held("09").await.is_empty() && k.kz("09", "81").await == b("0") && k.kz("09", "83").await == b("0.00"),
        format!("9: September {}", k.kz("09", "81").await),
    );
    check(
        k.advances().await[0]["state"] == "by_hand",
        "9: the point is closed".into(),
    );
    let (s, _) = k.cmd(set, answer("receipt", true)).await;
    check(
        s == 200 && k.advances().await == json!([]),
        "9: declared, still open".into(),
    );
    let (s, r) = k.cmd(set, answer("supply", false)).await;
    check(
        s == 200 && k.kz("09", "81").await == b("5000") && k.held("09").await.is_empty(),
        format!("8: changed to the supply: {r}"),
    );
    let (s, r) = k.cmd(set, answer("not_taxable", false)).await;
    check(
        s == 200 && k.kz("09", "81").await == b("0") && k.kz("09", "83").await == b("0.00"),
        format!("8: not taxable: {r}"),
    );
    // Number 11: Soll, the rest before the supply: no question.
    let x = k.invoice("RE-964", "2026-09-12", "2026-09-12", eur, "5000.00").await;
    k.pay(&x, "2026-05-11", "2380.00").await;
    k.pay(&x, "2026-08-20", "3570.00").await;
    check(
        k.held("09").await.is_empty() && (k.kz("08", "81").await, k.kz("09", "81").await) == (b("3000"), b("2000")),
        format!(
            "11: August {} September {}",
            k.kz("08", "81").await,
            k.kz("09", "81").await
        ),
    );
    // Number 12: Istversteuerung, the rest in October: three periods wait.
    let k = new("ku12", "ist").await;
    k.status("2026-08-03", json!({ "kleinunternehmer": false })).await;
    let x = k.invoice("RE-965", "2026-09-10", "2026-09-10", eur, "5000.00").await;
    k.pay(&x, "2026-05-11", "2380.00").await;
    k.pay(&x, "2026-10-20", "3570.00").await;
    for m in ["08", "09", "10"] {
        check(k.held(m).await.len() == 1, format!("12: {m} is not held"));
    }
    let a = k.advances().await[0].clone();
    let (s, r) = k
        .cmd(set, json!({ "payment_id": a["payment_id"], "counts": "crossing" }))
        .await;
    check(
        s == 200
            && (k.kz("08", "81").await, k.kz("09", "81").await, k.kz("10", "81").await)
                == (b("2000"), b("0"), b("3000"))
            && k.held("09").await.is_empty(),
        format!(
            "12: {r} {} {} {}",
            k.kz("08", "81").await,
            k.kz("09", "81").await,
            k.kz("10", "81").await
        ),
    );
    // Booked as turnover of a Kleinunternehmer before the change was known: the invoice is corrected first.
    let k = new("ku-alt", "soll").await;
    let x = k
        .invoice(
            "RE-966",
            "2026-05-04",
            "2026-09-10",
            "erloes_kleinunternehmer",
            "5950.00",
        )
        .await;
    k.pay(&x, "2026-05-11", "2380.00").await;
    k.status("2026-08-03", json!({ "kleinunternehmer": false })).await;
    let held = k.held("09").await;
    check(
        held.len() == 1 && held[0]["ku_advance"]["state"] == "invoice_to_correct",
        format!("an invoice as a Kleinunternehmer: {held:?}"),
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// A purchase of land (catalog ustva-rc-grestg-002; kb reverse-charge-eingangsleistungen.md, "Alle Fälle des § 13b
/// UStG"): nothing is booked without the answer; opted: Kennzahl 73 and 74, never 84 and 85; else no Kennzahl.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_purchase_of_land_is_asked() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("land@example.org", "juristische_person", "soll", false).await;
    let mut wrong: Vec<String> = vec![];
    for (nr, answer, kz73) in [
        ("RE-971", None, "0"),
        ("RE-972", Some("no_option"), "0"),
        ("RE-973", Some("whole_business"), "0"),
        ("RE-974", Some("taxed_by_option"), "100000"),
    ] {
        let bel = i.beleg(&t, &m, nr).await;
        let mut w = json!({ "selbstaendig_nutzbar": true, "kind": "grundstueck_unbebaut" });
        if let Some(a) = answer {
            w["land_purchase"] = json!(a);
        }
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": format!("Verkäufer {nr}"),
                    "belegdatum": "2026-06-20", "leistungsdatum": "2026-06-15", "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-06-20",
                    "rows": [{ "category": "buerobedarf", "netto": "100000.00", "steuersatz": "19", "wirtschaftsgut": w }] } }),
            )
            .await;
        let booked = s == 200;
        if booked != answer.is_some() {
            wrong.push(format!("{nr}: {s} {e}"));
        }
        for (k, want) in [
            ("73", kz73),
            ("74", if kz73 == "0" { "0" } else { "19000.00" }),
            ("84", "0"),
            ("85", "0"),
            ("66", "0"),
        ] {
            let got = dec(&i.kz(&t, &m, "ustva-2026-06", k).await["gemeldet"]);
            if got != b(want) {
                wrong.push(format!("{nr}: Kennzahl {k} {got}"));
            }
        }
    }
    // A building bought with its land (kinds geschaeftsbau, wohnbau): asked the same, protective until the domain
    // question is settled; opted: 73 and 74 of July.
    for (nr, kind, answer, kz73) in [
        ("RE-975", "geschaeftsbau", None, "0"),
        ("RE-976", "wohnbau", None, "0"),
        ("RE-977", "geschaeftsbau", Some("taxed_by_option"), "50000"),
    ] {
        let bel = i.beleg(&t, &m, nr).await;
        let mut w = json!({ "selbstaendig_nutzbar": true, "kind": kind });
        if let Some(a) = answer {
            w["land_purchase"] = json!(a);
        }
        let (s, e) = i
            .cmd(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": { "belegart": "rechnung", "issuer": format!("Verkäufer {nr}"),
                    "belegdatum": "2026-07-20", "leistungsdatum": "2026-07-15", "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-07-20",
                    "rows": [{ "category": "buerobedarf", "netto": "50000.00", "steuersatz": "19", "wirtschaftsgut": w }] } }),
            )
            .await;
        if (s == 200) != answer.is_some() {
            wrong.push(format!("{nr} {kind}: {s} {e}"));
        }
        let got = dec(&i.kz(&t, &m, "ustva-2026-07", "73").await["gemeldet"]);
        if got != b(kz73) {
            wrong.push(format!("{nr} {kind}: Kennzahl 73 {got}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    i.ende().await;
}

/// Migration 0157 asks once per provider with a marked payout under Sollversteuerung whether customers pay
/// there before the supply, per Mandant as the owner under forced row-level security; a Mandant under
/// Istversteuerung, a Kleinunternehmer and an answered provider are not asked.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_provider_marked_before_is_asked_about_payments_before_the_supply() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let ku = i.mandant("m-ku@example.org", "juristische_person", "soll", true).await;
    let mut providers = vec![];
    for (email, art) in [("m-soll", "soll"), ("m-ist", "ist"), ("m-gesagt", "soll")] {
        let p = Provider::new(&i, email, art, None).await;
        p.payout("2026-07-02", "119.00").await;
        providers.push(p);
    }
    providers[2].facts(json!({ "never_before_supply": true })).await;
    let konto = i.bankkonto(&ku.0, &ku.1).await;
    let id = i
        .ok(
            &ku.0,
            &ku.1,
            "payment_provider.create",
            json!({ "name": "Muster Pay", "seat": "inland" }),
        )
        .await["payment_provider_id"]
        .clone();
    let p = Provider {
        i: &i,
        t: ku.0,
        m: ku.1,
        konto,
        id,
    };
    p.payout("2026-07-02", "119.00").await;
    // As before the migration: nobody was asked.
    sqlx::query(
        "update rueckfrage set zustand = 'zurueckgezogen' where art = 'payment_before_supply' and zustand = 'offen'",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../decuma-store/migrations/0157_provider_facts.sql"
    );
    let sql = std::fs::read_to_string(file).unwrap();
    let backfill = format!("do $${}", sql.split_once("do $$").unwrap().1);
    let without_mandant = backfill.replace("perform set_config('decuma.mandant_id', m::text, true);", "");
    assert_ne!(backfill, without_mandant);
    let mut owner = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.owner)
        .await
        .unwrap();
    let bypasses: bool =
        sqlx::query_scalar("select rolsuper or rolbypassrls from pg_roles where rolname = current_user")
            .fetch_one(&mut owner)
            .await
            .unwrap();
    assert!(!bypasses, "the owner role must not bypass row-level security");
    let read = "select r.mandant_id::text || ' ' || (r.bezug->>'zeile') from rueckfrage r
         where r.art = 'payment_before_supply' and r.zustand = 'offen'";
    // Without the Mandant set the owner reads no row; with it one question, and none again.
    let expected = vec![format!("{} Zahlungen vor der Leistung über Muster Pay", providers[0].m)];
    for (run, rows) in [
        (&without_mandant, &vec![]),
        (&backfill, &expected),
        (&backfill, &expected),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(run.clone()))
            .execute(&mut owner)
            .await
            .unwrap();
        let open: Vec<String> = sqlx::query_scalar(read).fetch_all(&mut admin).await.unwrap();
        assert_eq!(&open, rows);
    }
    // 0161 and 0162 as the same owner.
    for (table, file) in [
        ("payout_not_paid", "0161_payout_not_paid"),
        ("ku_advance", "0162_ku_advance"),
    ] {
        let file = format!("{}/../decuma-store/migrations/{file}.sql", env!("CARGO_MANIFEST_DIR"));
        let sql = format!("drop table {table}; {}", std::fs::read_to_string(file).unwrap());
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&mut owner)
            .await
            .unwrap();
        let forced: bool = sqlx::query_scalar("select relforcerowsecurity from pg_class where relname = $1")
            .bind(table)
            .fetch_one(&mut owner)
            .await
            .unwrap();
        assert!(forced, "{table}");
    }
    // Answerable: a person says it happens, the contract is asked then.
    let p = &providers[0];
    let q = rueckfragen(&i, "payment_before_supply").await;
    let (s, e) = p
        .cmd(
            "question.answer",
            json!({ "question_id": q[0].0, "answer": "possible" }),
        )
        .await;
    assert_eq!(s, 200, "{e}");
    assert_eq!(p.held("07").await, ["payment_provider_contract"]);
    let asked = rueckfragen(&i, "payment_provider_contract").await;
    assert!(asked.iter().any(|(_, b)| b["payment_provider_id"] == p.id), "{asked:?}");
    i.ende().await;
}

/// A correction of an invoice of the open year whose bank payment lies in a locked year (kb jahresabschluss/
/// jahreswechsel-eroeffnung-und-festschreibung.md: nothing is posted into it): the payment stays where it is, and the
/// warning says to record it again on its own day (kb umsatzsteuer/storno-und-14c.md: the original period).
#[tokio::test(flavor = "multi_thread")]
async fn a_correction_leaves_a_payment_of_a_locked_year_where_it_is() {
    let i = start("2026-07-01T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("rev-gesperrt@example.org", "juristische_person", "soll", false)
        .await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let bel = i.beleg(&t, &m, "UE-30").await;
    let mut record = its_invoice(&bel, "UE-30", "Andere GmbH", json!({}));
    record["belegdaten"]["belegdatum"] = json!("2026-01-05");
    record["belegdaten"]["leistungsdatum"] = json!("2026-01-05");
    record["belegdaten"]["rechnung_erhalten_am"] = json!("2026-01-05");
    let id = i.ok(&t, &m, "buchung.record", record.clone()).await["buchung_id"].clone();
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": id }], "date": "2025-12-28", "weg": "bank" }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    sqlx::query(
        "insert into jahressperre (mandant_id, id, betrieb_id, jahr, letzte_nummer, meldungen, actor, gesperrt_am)
        select mandant_id, gen_random_uuid(), betrieb_id, 2025, 0, '[]', '{}', now() from buchung where id = $1::uuid",
    )
    .bind(id.as_str().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    let mut r2 = record.clone();
    r2["belegdaten"]["rows"][0]["netto"] = json!("210.00");
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.correct",
            json!({ "buchung_id": id, "neu": { "erfassung": r2 } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let w = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["code"] == "payment_record_again")
        .cloned();
    assert!(w.is_some_and(|w| w["text"].to_string().contains("28.12.2025")), "{r}");
    i.ende().await;
}

/// A correction inside the year under its Berichtigung moves the payments of that year with it (kb jahresabschluss/
/// jahreswechsel-eroeffnung-und-festschreibung.md: the Berichtigung reopens the year): the paid invoice stays paid.
#[tokio::test(flavor = "multi_thread")]
async fn a_correction_in_the_amended_year_moves_its_payments() {
    let i = start("2026-07-01T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("berichtigung-zahlung@example.org", "juristische_person", "soll", false)
        .await;
    i.ok(&t, &m, "master_data.set_from", json!({ "valid_from": "2025-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": false })).await;
    let bel = i.beleg(&t, &m, "UE-31").await;
    let mut record = its_invoice(&bel, "UE-31", "Andere GmbH", json!({}));
    for f in ["belegdatum", "leistungsdatum", "rechnung_erhalten_am"] {
        record["belegdaten"][f] = json!("2025-11-05");
    }
    let id = i.ok(&t, &m, "buchung.record", record.clone()).await["buchung_id"].clone();
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": id }], "date": "2025-11-20", "weg": "bank" }),
    )
    .await;
    let mut db = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    for sql in [
        "insert into jahressperre (mandant_id, id, betrieb_id, jahr, letzte_nummer, meldungen, actor, gesperrt_am)
        select mandant_id, gen_random_uuid(), betrieb_id, 2025, 0, '[]', '{}', now() from buchung where id = $1::uuid",
        "insert into berichtigung (mandant_id, id, betrieb_id, jahr, grund, actor, begonnen_am)
        select mandant_id, gen_random_uuid(), betrieb_id, 2025, 'Pruefung', '{}', now() from buchung where id = $1::uuid",
    ] {
        sqlx::query(sql)
            .bind(id.as_str().unwrap())
            .execute(&mut db)
            .await
            .unwrap();
    }
    let r = i
        .ok(
            &t,
            &m,
            "buchung.correct",
            json!({ "buchung_id": id, "neu": { "erfassung": record } }),
        )
        .await;
    assert!(!r.to_string().contains("payment_record_again"), "{r}");
    assert_eq!(i.posten(&t, &m, &r["buchung_id"]).await["remainder"], "0.00");
    i.ende().await;
}

/// The answer to the difference of one invoice is no answer for another invoice of the issuer with the same
/// difference (kb, "Ausgabe bezahlt, Rechnung folgt", 3; invoices without Rechnungsnummer).
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_answered_difference_is_asked_again_for_another_invoice() {
    let i = start("2026-07-01T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("rev-antwort@example.org", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                ("2026-06-18", "-300.00", "Planung Muster", "Juni"),
                ("2026-06-19", "-300.00", "Planung Muster", "Juli"),
            ],
        )
        .await;
    let mut cases = vec![];
    for x in &u {
        i.ok(&t, &m, "bank_transaction.clarify", json!({ "bank_transaction_id": x, "answer": "beleg_folgt", "category": "beratung", "supplier_seat": "inland",
            "supply_to": "2026-06-18", "eigenbeleg": { "rationale": "Rechnung angefordert", "empfaenger": "Planung Muster", "zweck": "Beratung" } })).await;
        cases.push(
            i.q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": x }))
                .await["case_id"]
                .clone(),
        );
    }
    let record = |bel: &Value, case: &Value| {
        let mut r = its_invoice(bel, "", "Planung Muster", json!({ "case_id": case }));
        r["belegdaten"].as_object_mut().unwrap().remove("rechnungsnummer");
        r
    };
    let bel = i.beleg(&t, &m, "UE-40").await;
    i.ok(&t, &m, "buchung.record", record(&bel, &cases[0])).await;
    let asked = difference_asked(&i, &t, &m, "Planung Muster", "62,00")
        .await
        .expect("first asked");
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": asked, "answer": "credit" }),
    )
    .await;
    let bel = i.beleg(&t, &m, "UE-41").await;
    i.ok(&t, &m, "buchung.record", record(&bel, &cases[1])).await;
    assert!(
        difference_asked(&i, &t, &m, "Planung Muster", "62,00").await.is_some(),
        "second invoice's over-payment not asked"
    );
    i.ende().await;
}

/// Review delta 1 (D-414 (8)): what the contract with a payment provider says decides the period of
/// its payments; a key with the class decision does not take that decision above the Mandant's
/// limit. The same answer is refused over question.answer on the 50,000.00 payout; over
/// payment_provider.set_contract (declared NoAmount) it must be refused too.
#[tokio::test(flavor = "multi_thread")]
async fn review_the_contract_of_a_large_payout_stays_with_the_person() {
    let i = start("2026-08-03T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("vertrag-gross@example.org", "juristische_person", "ist", false)
        .await;
    let konto = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &konto,
            &[("2026-07-02", "50000.00", "Muster Pay Ltd", "Auszahlung 7")],
        )
        .await;
    let a = i
        .ok(
            &t,
            &m,
            "payment_provider.create",
            json!({ "name": "Muster Pay Ltd", "seat": "eu" }),
        )
        .await;
    let provider = a["payment_provider_id"].clone();
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.mark_payout",
            json!({ "bank_transaction_id": u[0], "payment_provider_id": provider }),
        )
        .await;
    let key = i
        .ok(
            &t,
            &m,
            "api_key.create",
            json!({ "name": "Agent", "approval_classes": ["ledger_write", "decision"] }),
        )
        .await["token"]
        .as_str()
        .unwrap()
        .to_string();
    let decide = |name: &str, p: Value| {
        let (i, key, m) = (&i, &key, &m);
        let name = name.to_string();
        async move {
            let r = i
                .http
                .post(format!("{}/v1/commands/{name}", i.url))
                .json(&json!({ "payload": p, "rationale": "Vertrag gelesen" }))
                .header("accept-language", "de")
                .bearer_auth(key)
                .header("decuma-mandant", m)
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let (s, e) = decide(
        "question.answer",
        json!({ "question_id": r["question_id"], "answer": "collects" }),
    )
    .await;
    assert_eq!((s, e["code"].as_str()), (403, Some("needs_human")), "control: {e}");
    let (s, e) = decide(
        "payment_provider.set_contract",
        json!({ "payment_provider_id": provider, "contract": "collects" }),
    )
    .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (403, Some("needs_human")),
        "a key decided the period of a 50,000.00 payout through the contract: {e}"
    );
    i.ende().await;
}

/// An invoice captured from its bank line (bank_transaction.assign with erfassung) whose date is not the
/// bank line's: the invoice is booked on its date against the Verbindlichkeit, the payment on the day of
/// the bank line (kb banking/zahlungsabgleich-und-offene-posten.md, "Buchungssätze": Eingangsrechnung,
/// then Zahlungsausgang; Datum der Gutschrift is the Buchungsdatum of the Bankumsatz). Paid on its own day,
/// one Buchung against the Bank (GoBD Rz. 49).
#[tokio::test(flavor = "multi_thread")]
async fn a_capture_from_the_bank_line_books_the_payment_on_the_bank_lines_day() {
    let i = start("2026-11-28T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("bankdatum@example.org", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                ("2026-11-27", "-357.00", "Montage Muster GmbH", "RE-77"),
                ("2026-11-27", "-119.00", "Muster Büro KG", "RE-78"),
            ],
        )
        .await;
    let capture = async |u: &str, nr: &str, day: &str, netto: &str| {
        let bel = i.beleg(&t, &m, nr).await;
        i.ok(&t, &m, "bank_transaction.assign", json!({ "bank_transaction_id": u, "erfassung": { "beleg_id": bel["beleg_id"],
            "belegdaten": { "belegart": "rechnung", "issuer": format!("Lieferant {nr}"), "belegdatum": day, "leistungsdatum": day,
                "rechnungsnummer": nr, "rechnung_erhalten_am": day, "rows": [{ "category": "beratung", "netto": netto, "steuersatz": "19" }] } } }))
            .await
    };
    capture(&u[0], "RE-77", "2026-11-16", "300.00").await;
    capture(&u[1], "RE-78", "2026-11-27", "100.00").await;
    let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
        .await
        .unwrap();
    let bank: String = sqlx::query_scalar("select konto from bankkonto where id = $1::uuid")
        .bind(&k)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    // Per Beleg: the day of each Buchung and whether it moves the Bank.
    let rows: Vec<(String, chrono::NaiveDate, bool)> = sqlx::query_as(
        "select b.erfassung->'belegdaten'->>'rechnungsnummer', b.datum, bool_or(l.konto = $1)
           from buchung b join buchungszeile l on l.buchung_id = b.id
          where b.erfassung is not null group by b.id order by 1, 2",
    )
    .bind(&bank)
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let paid: Vec<(chrono::NaiveDate, bool)> = sqlx::query_as(
        "select b.datum, bool_or(l.konto = $1) from buchung b join buchungszeile l on l.buchung_id = b.id
          where b.id in (select buchung_id from zuordnung where umsatz_id = $2::uuid) group by b.id order by 1",
    )
    .bind(&bank)
    .bind(&u[0])
    .fetch_all(&mut admin)
    .await
    .unwrap();
    let d = |s: &str| s.parse::<chrono::NaiveDate>().unwrap();
    assert_eq!(
        rows,
        vec![
            ("RE-77".into(), d("2026-11-16"), false),
            ("RE-78".into(), d("2026-11-27"), true)
        ],
        "the invoice on its date, not against the Bank; on the bank line's day one Buchung"
    );
    assert_eq!(
        paid,
        vec![(d("2026-11-27"), true)],
        "only the payment is linked, on the bank line's day"
    );
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-11", "66").await["exakt"]), b("76.00"));
    i.ende().await;
}

/// A § 13b Abs. 2 invoice captured from its bank line, paid after the invoice but before the end of its
/// section (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Abschnitt, Zahlung und offener Posten":
/// for 84/85 the paid part counts on the earlier day of payment and issue of the invoice): the tax stays in
/// the period of the invoice; the payment moves nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_reverse_charge_invoice_paid_after_its_issue_keeps_the_period_of_the_invoice() {
    let i = start("2026-12-02T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("rc-rechnung@example.org", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[("2026-11-26", "-500.00", "Example Software Inc.", "INV-104")],
        )
        .await;
    let bel = i.beleg(&t, &m, "INV-104").await;
    i.ok(&t, &m, "bank_transaction.assign", json!({ "bank_transaction_id": u[0], "erfassung": { "beleg_id": bel["beleg_id"],
        "belegdaten": { "belegart": "rechnung", "issuer": "Example Software Inc.", "issuer_country": "US",
            "belegdatum": "2026-10-15", "rechnung_erhalten_am": "2026-10-15",
            "leistungsdatum": "2026-11-30", "supply_from": "2026-11-01", "supply_to": "2026-11-30", "supply_precision": "month",
            "rechnungsnummer": "INV-104", "rows": [{ "category": "software_drittland", "netto": "500.00", "steuersatz": "19" }] } } }))
        .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-10", "84").await["exakt"]), b("500.00"));
    assert!(
        kz_leer(&i, &t, &m, "ustva-2026-11", "84").await,
        "the payment moves nothing into November"
    );
    i.ende().await;
}

/// A bank line linked to a Buchung is settled (kb banking/zahlungsabgleich-und-offene-posten.md,
/// "Folgen für die Software": the Zuordnung links Bankumsatz and Buchung; open are only the lines not
/// cleared): posted by hand into the line's own case and linked with zahlung_buchung_id, it no longer
/// holds the Freigabe and its question ends with the link; a withdrawn question leaves a booked case booked.
#[tokio::test(flavor = "multi_thread")]
async fn a_bank_line_linked_to_a_buchung_of_its_own_case_is_not_open() {
    let i = start("2026-07-02T10:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("verknuepft@example.org", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                ("2026-06-18", "-50.00", "Muster Versand", "Porto"),
                ("2026-06-19", "-20.00", "Muster Post", "Porto"),
            ],
        )
        .await;
    let bank: String = {
        let mut admin = <sqlx::PgConnection as sqlx::Connection>::connect_with(&i.db.admin)
            .await
            .unwrap();
        sqlx::query_scalar("select konto from bankkonto where id = $1::uuid")
            .bind(&k)
            .fetch_one(&mut admin)
            .await
            .unwrap()
    };
    let mut cases = vec![];
    for (u, day, amount) in [(&u[0], "2026-06-18", "50.00"), (&u[1], "2026-06-19", "20.00")] {
        let case = i
            .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u }))
            .await["case_id"]
            .clone();
        let b = i
            .ok(&t, &m, "buchung.post", json!({ "date": day, "text": "Porto", "case_id": case,
                "eigenbeleg": { "rationale": "Porto ohne Beleg", "empfaenger": "Muster", "zweck": "Porto" },
                "rows": [{ "konto": "6800", "side": "debit", "amount": amount }, { "konto": bank, "side": "credit", "amount": amount }] }))
            .await;
        cases.push((u.clone(), case, b["buchung_id"].clone()));
    }
    let case = |c: &Value| i.q(&t, &m, "case.get", json!({ "case_id": c }));
    // The first: its question withdrawn before the link; the case stays booked.
    let q = case(&cases[0].1).await["questions"][0]["question_id"].clone();
    i.ok(&t, &m, "question.withdraw", json!({ "question_id": q })).await;
    assert_eq!(case(&cases[0].1).await["state"], "gebucht");
    for (u, c, b) in &cases {
        i.ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u, "zahlung_buchung_id": b }),
        )
        .await;
        let c = case(c).await;
        assert!(
            c["questions"].as_array().unwrap().iter().all(|q| q["state"] != "offen"),
            "{c}"
        );
    }
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-06" })).await;
    assert_eq!(l["open_bank_transactions"], json!([]), "{l}");
    i.ende().await;
}
