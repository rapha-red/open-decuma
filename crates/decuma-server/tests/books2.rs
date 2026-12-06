//! Books 2 (#115), payments, Abgleich, Istversteuerung and Kleinunternehmer: one test per
//! acceptance criterion without a screen, against a local instance with the clock set; Bankumsätze
//! arrive through the API delivery (the file formats are tests/bank.rs). Amounts are round and
//! synthetic; the IBANs are built at runtime. Needs DECUMA_DEV_POSTGRES_URL.

use decuma_core::Betrag;
use decuma_regelwerk::Datei;
use decuma_server::App;
use decuma_store::DevDatabase;
use serde_json::{Value, json};
use sqlx::Connection;

use crate::common;
use common::PASSWORT;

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
    seeded(zeit, None, dateien).await
}

/// The instance at `zeit` with the rule files `dateien`, on a copy of the seeded template of `seed`
/// or on an empty database.
async fn seeded(zeit: &str, seed: Option<&str>, dateien: Vec<Datei>) -> I {
    let o = common::open_with(zeit, seed, &dateien).await;
    I {
        url: common::serve(&o.app).await,
        ablage_dir: o.ablage_dir,
        db: o.db,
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
        decuma_server::zweiter_faktor_einschalten(&self.app, &t, PASSWORT)
            .await
            .unwrap();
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
    async fn posten(&self, t: &str, m: &str, id: &Value) -> Value {
        self.q(t, m, "open_item.get", json!({ "open_item_id": id })).await
    }
    /// Soll minus Haben of a Konto up to a day.
    async fn saldo(&self, t: &str, m: &str, konto: &str, bis: &str) -> Betrag {
        dec(&self
            .q(t, m, "konto.ledger_sheet", json!({ "konto": konto, "bis": bis }))
            .await["closing_balance"])
    }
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

/// The manual way alone, over REST: a Rechnung captured "noch offen" is an Offener Posten; a
/// payment recorded by hand settles it; no bank file exists. A second payment is `conflict`.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_manual_way_alone() {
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
        .q(&t, &m, "open_item.list", json!({ "filter": { "state": ["offen"] } }))
        .await;
    assert_eq!(l["total"], 1, "{l}");
    assert_eq!(
        (dec(&l["rows"][0]["remainder"]), dec(&l["summe_verbindlichkeiten"])),
        (b("119.00"), b("119.00"))
    );
    i.ok(
        &t,
        &m,
        "cash_box.create",
        json!({ "name": "Kasse", "anfangsbestand": "500.00", "opened_on": "2026-01-01" }),
    )
    .await;
    let z = i
        .ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": e["buchung_id"], "amount": "19.00" }], "date": "2026-03-10", "weg": "bar" }))
        .await;
    assert_eq!(
        dec(&z["posten"][0]["remainder"]),
        b("100.00"),
        "a partial payment leaves the rest open"
    );
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": e["buchung_id"] }], "date": "2026-03-12", "weg": "bar" }),
    )
    .await;
    let p = i.posten(&t, &m, &e["buchung_id"]).await;
    assert_eq!(
        (p["state"].as_str(), p["payments"].as_array().unwrap().len()),
        (Some("ausgeglichen"), 2)
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": e["buchung_id"] }], "date": "2026-03-13", "weg": "bar" }),
        )
        .await;
    assert_eq!(
        (s, r["next_step"].as_str()),
        (409, Some("Offene Posten ansehen")),
        "{r}"
    );
    assert_eq!(i.q(&t, &m, "bank_transaction.list", json!({})).await["total"], 0);
    i.ende().await;
}

/// command.basis of a proposed bank_transaction.assign (od-ext 1): the deterministic Abgleich has
/// exactly one candidate whose amount equals the Bankumsatz; linking that Offener Posten is it,
/// another Posten is not. Without "Sieht Lohn" a payroll row is no candidate.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_basis_of_a_bank_assignment_is_the_single_fitting_candidate() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("basis-bank@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let mut posten = vec![];
    for (nr, netto) in [("ER-100", "1000.00"), ("ER-200", "200.00")] {
        let (_, e) = i
            .erfassen(&t, &m, nr, "2026-02-02", "buerobedarf", netto, Some("19"), "noch_offen")
            .await;
        posten.push(e["buchung_id"].clone());
    }
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[("2026-02-10", "-1190.00", "Aussteller ER-100", "Rechnung ER-100")],
        )
        .await;
    for (p, passt) in [(&posten[0], true), (&posten[1], false)] {
        let v = i
            .q(
                &t,
                &m,
                "command.basis",
                json!({ "command": "bank_transaction.assign",
                "payload": { "bank_transaction_id": u[0], "posten": [p] } }),
            )
            .await;
        let b = &v["bank_match"];
        assert_eq!(
            (
                &b["candidates"],
                &b["single_match"]["open_item_id"],
                &b["proposal_matches"]
            ),
            (&json!(1), &posten[0], &json!(passt)),
            "{v}"
        );
    }
    // The fitting Posten becomes a payroll row; a member without "Sieht Lohn" sees no candidate.
    let mut db = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
    sqlx::query(
        "insert into lohnlauf (mandant_id, id, betrieb_id, monat, lohnzahlung, eingaben, ergebnis, beleg_id, buchungen, angelegt_am)
         select $1, gen_random_uuid(), (select id from betrieb where mandant_id = $1 limit 1), '2026-02-01', '2026-02-28', '{}', '{}',
                (select beleg_id from buchung_beleg where buchung_id = $2 limit 1), array[$2], now()",
    )
    .bind(m.parse::<decuma_core::Uuid>().unwrap())
    .bind(posten[0].as_str().unwrap().parse::<decuma_core::Uuid>().unwrap())
    .execute(&mut db)
    .await
    .unwrap();
    let e = i
        .ok(
            &t,
            &m,
            "access.invite",
            json!({ "email": "basis-ohne@example.com", "permissions": null }),
        )
        .await;
    let token = e["link"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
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
        .find(|n| n.an == "basis-ohne@example.com")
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
            json!({ "email": "basis-ohne@example.com", "password": PASSWORT }),
        )
        .await;
    let ohne = r["token"].as_str().unwrap().to_string();
    let v = i
        .q(
            &ohne,
            &m,
            "command.basis",
            json!({ "command": "bank_transaction.assign",
            "payload": { "bank_transaction_id": u[0], "posten": [posten[1]] } }),
        )
        .await;
    assert_eq!(
        (&v["bank_match"]["candidates"], &v["bank_match"]["single_match"]),
        (&json!(0), &Value::Null),
        "{v}"
    );
    i.ende().await;
}

/// D-367 (2), bank_transaction.assign_matching: unambiguous is the one Offener Posten of the partner
/// with the amount to the cent (or with its Rechnungsnummer in the memo); the partner's other open
/// items with another amount, candidates by name only, do not block it. Two of the same amount
/// without a number in the memo stay ambiguous.
#[tokio::test(flavor = "multi_thread")]
async fn slow_name_only_candidates_with_another_amount_leave_the_match_unambiguous() {
    let i = start("2026-12-09T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("eindeutig@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let mut posten = std::collections::BTreeMap::new();
    for (nr, partner, brutto) in [
        ("RE-2026-0006", "Beispiel AG", "476.00"),
        ("RE-2026-0007", "Beispiel AG", "238.00"),
        ("ALT-0001", "Beispiel AG", "238.00"),
        ("MK-1", "Muster KG", "100.00"),
        ("MK-2", "Muster KG", "100.00"),
    ] {
        let bel = i.beleg(&t, &m, nr).await;
        let e = i
            .ok(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
                "belegart": "rechnung", "issuer": partner, "belegdatum": "2026-11-20", "leistungsdatum": "2026-11-20",
                "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-11-20",
                "rows": [{ "category": "buerobedarf", "brutto": brutto, "steuersatz": "19" }] } }),
            )
            .await;
        posten.insert(nr, e["buchung_id"].clone());
    }
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                ("2026-12-08", "-476.00", "Beispiel AG", "RE-2026-0006"),
                ("2026-12-08", "-100.00", "Muster KG", "Danke"),
            ],
        )
        .await;
    let basis = |u: &String| {
        i.q(
            &t,
            &m,
            "command.basis",
            json!({ "command": "bank_transaction.assign",
            "payload": { "bank_transaction_id": u, "posten": [] } }),
        )
    };
    let v = basis(&u[0]).await;
    assert_eq!(
        v["bank_match"]["single_match"]["open_item_id"], posten["RE-2026-0006"],
        "{v}"
    );
    let v = basis(&u[1]).await;
    assert!(v["bank_match"]["single_match"].is_null(), "{v}");
    let p = i.ok(&t, &m, "bank_transaction.assign_matching", json!({})).await;
    assert_eq!(
        (&p["count"], &p["assigned"][0]["bank_transaction_id"]),
        (&json!(1), &json!(u[0])),
        "{p}"
    );
    i.ende().await;
}

/// The match is unique on both sides, the payment lies not weeks before the
/// invoice, and the amount alone is no match; the batch links none of these.
#[tokio::test(flavor = "multi_thread")]
async fn one_item_claimed_by_several_lines_is_no_match() {
    let i = start("2026-12-09T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("beidseitig@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    for (nr, brutto) in [("AB-1", "119.00"), ("AB-2", "357.00"), ("AB-3", "238.00")] {
        i.erfassen(
            &t,
            &m,
            nr,
            "2026-11-20",
            "buerobedarf",
            brutto,
            Some("19"),
            "noch_offen",
        )
        .await;
    }
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                // Weeks before the invoice.
                ("2026-08-20", "-424.83", "Aussteller AB-2", "Abo"),
                // Two plausible lines of one supplier claim one item.
                ("2026-08-20", "-141.61", "Aussteller AB-1", "Abo"),
                ("2026-11-20", "-141.61", "Aussteller AB-1", "Abo"),
                ("2026-12-01", "-141.61", "Aussteller AB-1", "Abo"),
                // The amount alone.
                ("2026-12-01", "-283.22", "Jemand anderes", "Abo"),
            ],
        )
        .await;
    for x in &u {
        let a = i
            .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": x }))
            .await;
        assert_eq!(
            (a["candidates"].as_array().unwrap().len(), a["matches"].as_bool()),
            (1, Some(false)),
            "{a}"
        );
    }
    let p = i.ok(&t, &m, "bank_transaction.assign_matching", json!({})).await;
    assert_eq!(p["count"], 0, "{p}");
    i.ende().await;
}

/// op-waehrung-021: an invoice of 100.00 USD captured in euro (89.27 at the rate of October) takes
/// its currency later only when the amounts give the booked euro; then the card payment of 91.50
/// leaves an exchange difference.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_euro_capture_takes_the_currency_of_its_invoice() {
    let i = start("2026-12-09T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("waehrung@example.com", "juristische_person", "ist", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let (_, e) = i
        .erfassen(
            &t,
            &m,
            "FW-1",
            "2026-10-15",
            "software_eu",
            "89.27",
            Some("19"),
            "noch_offen",
        )
        .await;
    let u = i
        .liefern(&t, &m, &k, &[("2026-11-05", "-91.50", "Aussteller FW-1", "Abo")])
        .await;
    let link = json!({ "bank_transaction_id": u[0], "posten": [e["buchung_id"]], "difference": "kursdifferenz" });
    let (s, r) = i.cmd(&t, &m, "bank_transaction.assign", link.clone()).await;
    assert_eq!(s, 422, "{r}");
    assert_eq!(r["next_command"], "buchung.add_currency", "{r}");
    let add = |amount: &str| json!({ "buchung_id": e["buchung_id"], "currency": "USD", "month": "2026-10", "rows": [{ "netto": amount }] });
    let (s, r) = i.cmd(&t, &m, "buchung.add_currency", add("102.50")).await;
    assert_eq!(s, 422, "{r}");
    i.ok(&t, &m, "buchung.add_currency", add("100.00")).await;
    let r = i.ok(&t, &m, "bank_transaction.assign", link).await;
    assert_eq!(r["difference"]["amount"], "2.23", "{r}");
    assert_eq!(i.posten(&t, &m, &e["buchung_id"]).await["state"], "ausgeglichen");
    i.ende().await;
}

/// A Bankumsatz after a booked Beleg settles the Offener Posten and books nothing twice (the bank
/// Konto equals the statement); a Bankumsatz for a payment recorded by hand is linked to it with
/// `payment_already_recorded`.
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
    i.ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": e2["buchung_id"] }], "date": "2026-02-09", "weg": "bank", "bank_account_id": k }))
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
    let a = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
        .await;
    assert_eq!(
        (a["candidates"].as_array().unwrap().len(), a["matches"].as_bool()),
        (1, Some(true)),
        "{a}"
    );
    // The balance after each line: the opening balance 10000.00 and the lines up to it.
    let nach = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[1] }))
        .await;
    assert_eq!(
        (a["balance_after"].as_str(), nach["balance_after"].as_str()),
        (Some("8810.00"), Some("8572.00"))
    );
    let p = i.ok(&t, &m, "bank_transaction.assign_matching", json!({})).await;
    assert_eq!(p["count"], 2, "{p}");
    let r = i
        .q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[1] }))
        .await;
    assert_eq!(
        r["assignments"][0]["eigene_buchung"], false,
        "the hand payment is linked, not booked again"
    );
    let j = i.q(&t, &m, "journal.list", json!({})).await;
    assert_eq!(j["total"], 4, "two expenses and two payments: {j}");
    let blatt = i.q(&t, &m, "konto.ledger_sheet", json!({ "konto": "1800" })).await;
    let kl = i.q(&t, &m, "bank_account.list", json!({})).await;
    assert_eq!(
        dec(&blatt["closing_balance"]) + b("10000.00"),
        dec(&kl["bank_accounts"][0]["saldo"]["amount"])
    );
    assert_eq!(i.posten(&t, &m, &e1["buchung_id"]).await["state"], "ausgeglichen");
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
            "payment.record",
            json!({ "posten": [{ "open_item_id": e3["buchung_id"] }], "date": "2026-02-13", "weg": "bank" }),
        )
        .await;
    let u3 = i
        .liefern(&t, &m, &k, &[("2026-02-14", "-357.00", "Aussteller ER-300", "Zahlung")])
        .await;
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u3[0], "zahlung_buchung_id": z["buchung_id"] }),
        )
        .await;
    assert_eq!(codes(&r), ["payment_already_recorded"]);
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
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u5[0], "posten": [a1["buchung_id"]] }),
    )
    .await;
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2026-03", "81").await["exakt"]), b("8.40"));
    // Its line carries that Rückfrage in the search: question.answer, not bank_transaction.clarify.
    let s = i
        .q(
            &t,
            &m,
            "search",
            json!({ "text": "AR-500", "kind": "bank_transaction" }),
        )
        .await;
    assert_eq!(s["groups"][0]["hits"][0]["next_command"], "question.answer", "{s}");
    let mar = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert!(
        !mar["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "ueberzahlung" && p["ok"] == false),
        "{mar}"
    );
    i.ende().await;
}

/// Abgleich: one Bankumsatz to two Offene Posten; a smaller one returns `amount_differs` and
/// leaves the rest open; "Zuordnung lösen" posts the Storno and reopens the items.
#[tokio::test(flavor = "multi_thread")]
async fn slow_two_posten_a_partial_payment_and_loesen() {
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
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[0], "posten": [re[0]["buchung_id"], re[1]["buchung_id"]] }),
        )
        .await;
    assert!(
        z["posten"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| dec(&p["remainder"]).is_zero()),
        "{z}"
    );
    let z = i
        .ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[1], "posten": [re[2]["buchung_id"]] }),
        )
        .await;
    assert_eq!(
        (codes(&z), dec(&z["posten"][0]["remainder"])),
        (vec!["amount_differs".to_string()], b("95.00"))
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[0], "posten": [re[2]["buchung_id"]] }),
        )
        .await;
    assert_eq!((s, r["next_step"].as_str()), (409, Some("Zuordnung lösen")), "{r}");
    let g = i
        .ok(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[0] }),
        )
        .await;
    assert_eq!(g["storno_ids"].as_array().unwrap().len(), 1);
    assert_eq!(
        dec(&i.posten(&t, &m, &re[0]["buchung_id"]).await["remainder"]),
        b("1190.00")
    );
    assert_eq!(
        i.q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
            .await["state"],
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
    let e = i.q(&t, &m, "inbox.list", json!({})).await;
    assert_eq!(
        (e["total"].as_u64(), e["rows"][0]["state"].as_str()),
        (Some(1), Some("rueckfrage")),
        "{e}"
    );
    let v = i
        .q(&t, &m, "case.get", json!({ "case_id": e["rows"][0]["case_id"] }))
        .await;
    assert_eq!(v["bank_transaction_id"].as_str(), Some(u[0].as_str()), "{v}");
    assert_eq!(i.q(&t, &m, "journal.list", json!({})).await["total"], 0);
    // The inbox row, the Bankumsatz row and a search hit of its text name the open Rückfrage and
    // the Command that answers it; a case id is no question id, and the refusal says where it is.
    let q = &e["rows"][0]["question"];
    assert_eq!(
        (
            q["command"].as_str(),
            &q["question_id"],
            q["answers"].as_array().map(|a| a.contains(&json!("kein_beleg")))
        ),
        (
            Some("bank_transaction.clarify"),
            &v["questions"][0]["question_id"],
            Some(true)
        ),
        "{e}"
    );
    let l = i.q(&t, &m, "bank_transaction.list", json!({})).await;
    assert_eq!(l["rows"][0]["question"], *q, "{l}");
    let s = i.q(&t, &m, "search", json!({ "text": "Kontoführung" })).await;
    let hit = s["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["kind"] == "bank_transaction")
        .unwrap_or(&Value::Null);
    assert_eq!(
        (
            hit["kind"].as_str(),
            hit["hits"][0]["id"].as_str(),
            hit["hits"][0]["next_command"].as_str()
        ),
        (
            Some("bank_transaction"),
            Some(u[0].as_str()),
            Some("bank_transaction.clarify")
        ),
        "{s}"
    );
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": e["rows"][0]["case_id"], "answer": "kein_beleg" }),
        )
        .await;
    assert_eq!((s, r["next_command"].as_str()), (404, Some("case.get")), "{r}");
    let eb = json!({ "rationale": "Die Bank stellt keine Rechnung aus", "empfaenger": "Musterbank", "zweck": "Kontoführung" });
    let (s, r) = i
        .cmd(&t, &m, "bank_transaction.clarify", json!({ "bank_transaction_id": u[0], "answer": "kein_beleg", "category": "telefon_internet", "steuersatz": "19", "eigenbeleg": eb }))
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("VST_KEINE"), "{r}");
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.clarify",
            json!({ "bank_transaction_id": u[0], "answer": "kein_beleg", "category": "bankgebuehren", "eigenbeleg": eb }),
        )
        .await;
    let beleg = i.q(&t, &m, "beleg.get", json!({ "beleg_id": r["beleg_id"] })).await;
    assert!(
        beleg["eigenbeleg"]["nummer"].as_str().unwrap().starts_with("EB-"),
        "{beleg}"
    );
    assert_eq!(
        i.q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
            .await["state"],
        "zugeordnet"
    );
    i.ende().await;
}

/// A Buchung by hand of a payment whose Bankumsatz is still open warns with that Bankumsatz and the
/// Command that links them, so the payment is not booked twice (kb
/// banking/zahlungsabgleich-und-offene-posten.md, "Kontoauszug als Beleg": every bank Buchung refers
/// to its single line); linked, nothing more is booked. Another amount does not warn.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_buchung_by_hand_of_an_open_bankumsatz_warns_and_links() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i.mandant("hand@example.com", "juristische_person", "soll", false).await;
    let k = i.bankkonto(&t, &m).await;
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[("2026-02-27", "-10.00", "Musterbank", "Kontoführung Februar")],
        )
        .await;
    let post = |betrag: &str| {
        json!({ "date": "2026-02-28", "text": "Kontoführung Februar", "rows": [
            { "konto": "6855", "side": "debit", "amount": betrag }, { "konto": "1800", "side": "credit", "amount": betrag }],
            "eigenbeleg": { "rationale": "Die Bank stellt keine Rechnung aus", "empfaenger": "Musterbank", "zweck": "Kontoführung" } })
    };
    let r = i.ok(&t, &m, "buchung.post", post("9.00")).await;
    assert!(codes(&r).is_empty(), "{r}");
    let r = i.ok(&t, &m, "buchung.post", post("10.00")).await;
    assert_eq!(codes(&r), ["open_bank_transaction_same_amount"], "{r}");
    let w = &r["warnings"][0];
    assert!(
        w["next_command"] == "bank_transaction.assign" && w["text"].as_str().unwrap().contains("27.02.2026"),
        "{r}"
    );
    i.ok(
        &t,
        &m,
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[0], "zahlung_buchung_id": r["buchung_id"] }),
    )
    .await;
    assert_eq!(
        i.q(&t, &m, "bank_transaction.get", json!({ "bank_transaction_id": u[0] }))
            .await["state"],
        "zugeordnet"
    );
    assert_eq!(i.q(&t, &m, "journal.list", json!({})).await["total"], 2);
    i.ende().await;
}

/// Statements that read Bankumsätze, and the rows they returned, as sqlx logs them. Left out: what
/// payment.record reads of the payments of its Posten beside the warning.
fn bank_reads(log: &std::sync::Mutex<Vec<u8>>) -> (usize, usize) {
    let text = String::from_utf8(std::mem::take(&mut *log.lock().unwrap())).unwrap();
    let rows: Vec<usize> = text
        .lines()
        .filter(|l| l.contains("sqlx::query") && (l.contains("from bankumsatz") || l.contains("join bankumsatz")))
        .filter_map(|l| {
            l.split("rows_returned=")
                .nth(1)?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
        .collect();
    (rows.len(), rows.iter().sum())
}

/// What buchung.post and payment.record read for the warning of an open Bankumsatz does not grow
/// with the books: with one line and one Buchung as with 200 lines and 20 Buchungen more, the same
/// statements, and no more rows. At most three lines are named, the nearest days first.
/// On one thread: the log of sqlx is read through the thread's own subscriber.
#[tokio::test]
async fn slow_the_open_bankumsatz_warning_reads_no_more_with_the_books() {
    struct W(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for W {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let log = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let l = log.clone();
    // With one subscriber alive, tracing asks the thread that meets a callsite first, which may be
    // another test's without one; a second subscriber makes it ask them all.
    let _other = tracing::Dispatch::new(tracing_subscriber::fmt().with_max_level(tracing::Level::DEBUG).finish());
    let _log = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || W(l.clone()))
            .finish(),
    );
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("viele@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let post = |betrag: &str, day: &str| {
        json!({ "date": day, "text": "Kontoführung", "rows": [
            { "konto": "6855", "side": "debit", "amount": betrag }, { "konto": "1800", "side": "credit", "amount": betrag }],
            "eigenbeleg": { "rationale": "Die Bank stellt keine Rechnung aus", "empfaenger": "Musterbank", "zweck": "Kontoführung" } })
    };
    let mut offen = vec![];
    for n in 0..4 {
        let (_, e) = i
            .erfassen(
                &t,
                &m,
                &format!("ER-{n}"),
                "2026-02-02",
                "buerobedarf",
                "100.00",
                Some("19"),
                "noch_offen",
            )
            .await;
        offen.push(e["buchung_id"].clone());
    }
    let zahlen = |n: usize| json!({ "posten": [{ "open_item_id": offen[n] }], "date": "2026-03-10", "weg": "bank" });
    i.liefern(&t, &m, &k, &[("2026-02-27", "-10.00", "Musterbank", "Kontoführung")])
        .await;
    // Once each, so that the statements of a first call (types, rule data) are behind.
    i.ok(&t, &m, "buchung.post", post("9.00", "2026-02-28")).await;
    i.ok(&t, &m, "payment.record", zahlen(0)).await;
    let mut gelesen = vec![];
    for (runde, tag) in [(1, "2026-03-03"), (2, "2026-03-04")] {
        bank_reads(&log);
        i.ok(&t, &m, "buchung.post", post("9.00", "2026-02-28")).await;
        let a = bank_reads(&log);
        let w = i.ok(&t, &m, "buchung.post", post("10.00", "2026-02-28")).await;
        assert_eq!(codes(&w), ["open_bank_transaction_same_amount"], "{w}");
        let b = bank_reads(&log);
        i.ok(&t, &m, "payment.record", zahlen(runde)).await;
        let c = bank_reads(&log);
        assert!(
            a.0 > 0 && b.0 > 0 && c.0 > 0,
            "the log names the statements: {a:?} {b:?} {c:?}"
        );
        gelesen.push((a, b, c));
        let viele: Vec<String> = (1..=200).map(|n| format!("-{}.50", 100 + n)).collect();
        let zeilen: Vec<_> = viele.iter().map(|x| (tag, x.as_str(), "Lieferant", "Rate")).collect();
        i.liefern(&t, &m, &k, &zeilen).await;
        for n in 0..20 {
            i.ok(&t, &m, "buchung.post", post(&format!("{}.25", 500 + n), tag))
                .await;
        }
    }
    assert_eq!(
        gelesen[0], gelesen[1],
        "(statements, rows) of a miss, a hit and a payment, before and after"
    );
    // Four open lines of one amount within five days, one further away: three warnings, nearest first.
    let tage = ["2026-03-06", "2026-03-10", "2026-03-12", "2026-03-13", "2026-03-17"];
    let zeilen: Vec<_> = tage.map(|d| (d, "-33.00", "Musterbank", "Gebühr")).to_vec();
    i.liefern(&t, &m, &k, &zeilen).await;
    let r = i.ok(&t, &m, "buchung.post", post("33.00", "2026-03-12")).await;
    let texte: Vec<&str> = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["text"].as_str().unwrap())
        .collect();
    assert_eq!(texte.len(), 3, "{r}");
    for (text, tag) in texte.iter().zip(["12.03.2026", "13.03.2026", "10.03.2026"]) {
        assert!(text.contains(tag), "{text}");
    }
    i.ende().await;
}

/// Every filter a list names in its tool schema is accepted by that list.
#[tokio::test(flavor = "multi_thread")]
async fn every_named_filter_of_a_list_is_accepted() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("listen@example.com", "juristische_person", "soll", false)
        .await;
    let mut n = 0;
    for e in i.app.exec.registry.iter().filter(|e| e.columns.is_some()) {
        let mandant = (e.scope == decuma_commands::Scope::Mandant).then_some(m.as_str());
        for k in e.columns.unwrap().kategorien {
            let (s, r) = i
                .post(
                    &format!("/v1/queries/{}", e.name),
                    Some(&t),
                    mandant,
                    json!({ "filter": { *k: [] } }),
                )
                .await;
            assert_eq!(s, 200, "{} {k}: {r}", e.name);
            n += 1;
        }
    }
    assert!(n > 20, "{n}");
    i.ende().await;
}

/// A payment recorded by hand while its Bankumsatz is open warns as a Buchung by hand does.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_payment_by_hand_of_an_open_bankumsatz_warns() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("zahlung@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    // Two lines of the amount, so the Abgleich leaves both to a person.
    let l = ("2026-03-06", "-119.00", "Unbekannt", "Ohne Nummer");
    i.liefern(&t, &m, &k, &[l, l]).await;
    let (_, e) = i
        .erfassen(
            &t,
            &m,
            "ER-9",
            "2026-03-02",
            "buerobedarf",
            "100.00",
            Some("19"),
            "noch_offen",
        )
        .await;
    let p = json!({ "posten": [{ "open_item_id": e["buchung_id"] }], "date": "2026-03-05", "weg": "bank" });
    let r = i.ok(&t, &m, "payment.record", p).await;
    assert!(
        codes(&r).contains(&"open_bank_transaction_same_amount".to_string()),
        "{r}"
    );
    i.ende().await;
}

/// Of several open Rückfragen of a Bankumsatz the rows name the oldest, of the same instant the one
/// with the smallest id: the same in every list and at every call, with the Command that answers it.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_row_names_the_oldest_open_question() {
    let i = start("2026-03-20T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("fragen@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    i.liefern(
        &t,
        &m,
        &k,
        &[("2026-02-27", "-10.00", "Musterbank", "Kontoführung Februar")],
    )
    .await;
    let mut admin = sqlx::PgConnection::connect_with(&i.db.admin).await.unwrap();
    // Two questions an hour older than the line's own, of one instant, the larger id stored first.
    for id in [
        "bbbbbbbb-0000-4000-8000-000000000000",
        "aaaaaaaa-0000-4000-8000-000000000000",
    ] {
        sqlx::query(
            "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am)
             select mandant_id, $1::uuid, vorgang_id, 'card_payment_differs', '[\"stands\"]', 'offen', erstellt_am - interval '1 hour'
             from rueckfrage where art = 'bankumsatz_ohne_beleg'",
        )
        .bind(id)
        .execute(&mut admin)
        .await
        .unwrap();
    }
    let erwartet = (json!("aaaaaaaa-0000-4000-8000-000000000000"), json!("question.answer"));
    for liste in ["inbox.list", "bank_transaction.list"] {
        let l = i.q(&t, &m, liste, json!({})).await;
        let q = &l["rows"][0]["question"];
        assert_eq!(
            (q["question_id"].clone(), q["command"].clone()),
            erwartet,
            "{liste}: {l}"
        );
    }
    let s = i
        .q(
            &t,
            &m,
            "search",
            json!({ "text": "Kontoführung", "kind": "bank_transaction" }),
        )
        .await;
    assert_eq!(s["groups"][0]["hits"][0]["next_command"], "question.answer", "{s}");
    i.ende().await;
}

/// The Eingang puts what waits for a person first (Rückfrage, new, Vorschlag), booked and closed
/// last, and a Vorgang is named by what it is about: a Rückfrage of a Bankumsatz by its payer or
/// payee, with the amount and the date in the language of the caller.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_eingang_lists_what_waits_first_and_names_a_vorgang_by_its_subject() {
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
    let e = i.q(&t, &m, "inbox.list", json!({})).await;
    let z: Vec<&str> = e["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["state"].as_str().unwrap())
        .collect();
    assert_eq!(z, ["rueckfrage", "neu"], "{e}");
    assert_eq!(e["rows"][0]["zeile"], "Musterbank, -50,00 € vom 27.02.2026", "{e}");
    let v = i
        .q(&t, &m, "case.get", json!({ "case_id": e["rows"][0]["case_id"] }))
        .await;
    assert_eq!(
        (v["title"].as_str(), v["amount"].as_str()),
        (Some("Musterbank"), Some("-50.00")),
        "{v}"
    );
    assert!(
        v["questions"][0]["question"].as_str().unwrap().contains("27.02.2026"),
        "{v}"
    );
    // An unread Beleg has no subject yet: no title, the sheet names it by its number.
    let v = i
        .q(&t, &m, "case.get", json!({ "case_id": e["rows"][1]["case_id"] }))
        .await;
    assert!(v["title"].is_null() && v["amount"].is_null(), "{v}");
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
                && f.name.ends_with("-2026-01-01.toml")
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
    let maerz = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert!(
        !maerz["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "zeitraum_offen"),
        "{}",
        maerz["checks"]
    );
    let z = i
        .ok(&t, &m, "payment.record", json!({ "posten": [{ "open_item_id": re["buchung_id"], "amount": "595.00" }], "date": "2026-04-05", "weg": "bank" }))
        .await;
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": re["buchung_id"] }], "date": "2026-05-04", "weg": "bank" }),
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
        .q(&t, &m, "buchung.get", json!({ "buchung_id": z["buchung_id"] }))
        .await;
    let rechnung = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": re["buchung_id"] }))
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
    i.ok(&t2, &m2, "payment.record", json!({ "posten": [{ "open_item_id": re2["buchung_id"], "amount": "595.00" }], "date": "2026-04-05", "weg": "bank" }))
        .await;
    assert_eq!(dec(&i.kz(&t2, &m2, "ustva-2026-03", "81").await["exakt"]), b("1000.00"));
    assert!(dec(&i.kz(&t2, &m2, "ustva-2026-04", "81").await["exakt"]).is_zero());

    // Soll in 2026, Ist from 1 January 2027.
    i.ok(
        &t2,
        &m2,
        "master_data.set_from",
        json!({ "valid_from": "2027-01-01", "besteuerungsart": "ist" }),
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
            "payment.record",
            json!({ "posten": [{ "open_item_id": p["buchung_id"] }], "date": "2027-02-03", "weg": "bank" }),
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
/// lists it, umsatzsteuer.reclassify_not_due moves its open tax once, and the payment moves it
/// back with the day of the payment (kb jahresabschluss/abschlussbuchungen.md, Abschnitt 8).
#[tokio::test(flavor = "multi_thread")]
async fn slow_ist_tax_posted_before_nicht_faellig_is_moved() {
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
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["schluessel"] == "umsatzsteuer_nicht_faellig")
            .cloned()
            .unwrap_or_default()
    };
    let v = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    assert_eq!(pruefung(&v)["stand"], "offen", "{v}");
    let u = i.ok(&t, &m, "umsatzsteuer.reclassify_not_due", json!({})).await;
    assert_eq!(u["buchungen"].as_array().unwrap().len(), 1, "{u}");
    assert_eq!(dec(&u["buchungen"][0]["amount"]), b("190.00"));
    let u = i.ok(&t, &m, "umsatzsteuer.reclassify_not_due", json!({})).await;
    assert!(u["buchungen"].as_array().unwrap().is_empty(), "once: {u}");
    assert_eq!(i.saldo(&t, &m, "3816", "2026-12-31").await, b("-190.00"));
    assert!(i.saldo(&t, &m, "3806", "2026-12-31").await.is_zero());
    let v = i.q(&t, &m, "closing.proposals", json!({ "year": 2026 })).await;
    assert_eq!(pruefung(&v)["stand"], "geprueft", "{v}");
    i.ok(
        &t,
        &m,
        "payment.record",
        json!({ "posten": [{ "open_item_id": re["buchung_id"] }], "date": "2027-01-14", "weg": "bank" }),
    )
    .await;
    assert!(i.saldo(&t, &m, "3816", "2027-01-31").await.is_zero());
    assert_eq!(i.saldo(&t, &m, "3806", "2027-01-31").await, b("-190.00"));
    assert_eq!(dec(&i.kz(&t, &m, "ustva-2027-01", "81").await["exakt"]), b("1000.00"));
    assert!(dec(&i.kz(&t, &m, "ustva-2026-12", "81").await["exakt"]).is_zero());
    i.ende().await;
}

/// Unlinking a payment whose Meldezeitraum is festgeschrieben posts the reversal, returns
/// `period_already_filed`, and the Meldung reads Berichtigung nötig.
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
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[0], "posten": [re["buchung_id"]] }),
    )
    .await;
    let mel = json!({ "meldung": "ustva-2026-04" });
    let l = i.q(&t, &m, "filing.get", mel.clone()).await;
    assert_eq!(dec(&l["result"]["gemeldet"]), b("190.00"), "{l}");
    i.ok(
        &t,
        &m,
        "filing.release",
        json!({ "meldung": "ustva-2026-04", "hash": l["stand_hash"], "werte": l["stand"]["werte"], "checked": true }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.transmit",
        json!({ "meldung": "ustva-2026-04", "weg": "von_hand" }),
    )
    .await;
    i.ok(
        &t,
        &m,
        "filing.mark_as_transmitted",
        json!({ "meldung": "ustva-2026-04", "transferticket": "et-ist" }),
    )
    .await;
    let g = i
        .ok(
            &t,
            &m,
            "bank_transaction.unassign",
            json!({ "bank_transaction_id": u[0] }),
        )
        .await;
    assert_eq!(codes(&g), ["period_already_filed"]);
    assert_eq!(i.q(&t, &m, "filing.get", mel).await["state"], "berichtigung_noetig");
    i.ende().await;
}

/// Kleinunternehmer: a taxed revenue key and a Vorsteuer key are refused with the allowed keys;
/// the Fristen show no Voranmeldung; a service received with the recipient owing the tax makes the
/// Meldung of that period appear with the tax owed and no Vorsteuer (kb kleinunternehmer-19-ustg.md:
/// software from another member state, 100 euros, 19 euros in Kennzahl 46/47, nothing in 67).
#[tokio::test(flavor = "multi_thread")]
async fn slow_kleinunternehmer_keys_fristen_and_reverse_charge() {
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
    // No Voranmeldung and no Umsatzsteuererklärung; the Einkommensteuer and the Gewerbesteuer while
    // the Gewerbeertrag is unknown (kb fristen/jahreserklaerungen-nach-rechtsform.md).
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2026 })).await;
    let arten: Vec<&str> = f["fristen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["meldungsart"].as_str().unwrap())
        .filter(|a| *a != "vorauszahlungsbescheid")
        .collect();
    // (A person with a Betrieb also gets the hints to record the Vorauszahlungsbescheide, vw-zahl-021.)
    assert_eq!(arten, ["einkommensteuer", "gewerbesteuererklaerung"], "{f}");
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
    let f = i.q(&t, &m, "frist.list", json!({ "year": 2026 })).await;
    let ustva = |f: &Value| {
        f["fristen"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["meldungsart"] == "umsatzsteuer_voranmeldung")
            .count()
    };
    assert_eq!(ustva(&f), 1, "{f}");
    let liste = i.q(&t, &m, "filing.list", json!({})).await;
    let namen: Vec<&str> = liste["rows"]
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
            "/v1/queries/filing.get",
            Some(&t),
            Some(&m),
            json!({ "meldung": "ustva-2026-02" }),
        )
        .await;
    assert_eq!(s, 422, "no Voranmeldung in a period without such tax");
    i.ende().await;
}

/// The limits come from the rule data; a test version with another limit changes the outcome.
/// Near the limit `kleinunternehmer_limit_near`; the payment above it raises the Rückfrage, and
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
        "master_data.set_from",
        json!({ "valid_from": "2020-01-01", "taetigkeit_beginn": true }),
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
    assert_eq!(codes(&r), ["kleinunternehmer_limit_near"], "{r}");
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
    assert_eq!(codes(&r), ["kleinunternehmer_limit_exceeded"], "{r}");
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
    assert_eq!(dec(&st["gesamtumsatz"]["amount"]), b("105000.00"));
    let rf = st["question"]["question_id"].clone();
    i.ok(
        &t,
        &m,
        "question.answer",
        json!({ "question_id": rf, "answer": "regelbesteuerung" }),
    )
    .await;
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({})).await;
    assert_eq!(
        (st["kleinunternehmer"].as_bool(), &st["wechsel"]),
        (Some(false), &json!({ "date": "2026-05-11", "reason": "grenze" }))
    );
    let kz70 = i.kz(&t, &m, "ustva-2026-05", "70").await;
    assert_eq!(kz70["date"], "2026-05-11");
    // A later Meldung of the year is computed and released like any other; Kennzahl 70 is not
    // repeated by the setting of the rule data (kz70_folgemeldungen), never a block.
    let juni = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-06" })).await;
    assert!(
        juni["checks"].as_array().unwrap().iter().all(|p| p["ok"] == true),
        "{juni}"
    );
    assert!(i.kz(&t, &m, "ustva-2026-06", "70").await["date"].is_null());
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
    assert_eq!(codes(&r), ["kleinunternehmer_limit_exceeded"], "{r}");
    i.ende().await;
}

/// No year of foundation is assumed without a stated Beginn (domain review 2026-11-24): a
/// Gesamtumsatz between the limit of the year of foundation and the running-year limit asks for
/// the date, computes nothing on a guess and holds revenue with KLEINUNTERNEHMER; the answer
/// needs the Beginn entered.
#[tokio::test]
async fn slow_kleinunternehmer_without_beginn_asks_for_the_date() {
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
    assert_eq!(codes(&r), ["kleinunternehmer_start_missing"], "{r}");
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
    let rf = st["question"]["question_id"].clone();
    let antwort = json!({ "question_id": rf, "answer": "beginn_eingetragen" });
    let (s, r) = i.cmd(&t, &m, "question.answer", antwort.clone()).await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "no Beginn yet: {r}");
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2020-01-01", "taetigkeit_beginn": true }),
    )
    .await;
    i.ok(&t, &m, "question.answer", antwort).await;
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
async fn slow_kleinunternehmer_earlier_revenue_settles_the_year_an_expense_does_not() {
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
            codes(&r).contains(&"kleinunternehmer_start_missing".to_string()),
            frage,
            "{kat}: {r}"
        );
    }
    i.ende().await;
}

/// The isolation suite with the new tables (foundation.rs runs it on the seed); here: the export
/// of a Mandant contains the payments and the links.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_export_contains_payments_and_links() {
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
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[0], "posten": [re["buchung_id"]] }),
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
async fn slow_the_seed_reconciles() {
    let i = seeded(
        "2026-06-15T09:00:00Z",
        Some("muster-gmbh"),
        decuma_regelwerk::eingebaut(),
    )
    .await;
    let (_, r) = i
        .post(
            "/v1/commands/session.sign_in",
            None,
            None,
            json!({ "email": "erika.muster@example.com", "password": "muster-passwort-2026" }),
        )
        .await;
    let t = r["token"].as_str().unwrap().to_string();
    let ml = i.post("/v1/queries/mandant.list", Some(&t), None, json!({})).await.1;
    let m = ml["rows"][0]["mandant_id"].as_str().unwrap().to_string();
    let l = i.q(&t, &m, "bank_transaction.list", json!({})).await;
    let offen: Vec<(String, String)> = l["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|z| z["state"] != "zugeordnet")
        .map(|z| {
            (
                z["remittance_info"].as_str().unwrap().into(),
                z["state"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        offen,
        [("Kontoführung Februar".to_string(), "rueckfrage".to_string())],
        "{l}"
    );
    let blatt = i
        .q(
            &t,
            &m,
            "konto.ledger_sheet",
            json!({ "konto": "1800", "bis": "2026-03-31" }),
        )
        .await;
    assert_eq!(
        dec(&blatt["closing_balance"]),
        b("14907.00"),
        "statement 14,897.00 without the open fee of -10.00"
    );
    let tg = i
        .q(
            &t,
            &m,
            "konto.ledger_sheet",
            json!({ "konto": "1810", "bis": "2026-03-31" }),
        )
        .await;
    assert_eq!(dec(&tg["closing_balance"]), b("5000.00"));
    let konten = i.q(&t, &m, "bank_account.list", json!({})).await;
    let k = konten["bank_accounts"]
        .as_array()
        .unwrap()
        .iter()
        // The seed's Geschäftskonto: the synthetic IBAN with valid check digits.
        .find(|k| k["iban"] == format!("DE{}{:018}", "09", 1))
        .unwrap()["bank_account_id"]
        .as_str()
        .unwrap()
        .to_string();
    let p = i.q(&t, &m, "bank_profile.list", json!({})).await;
    let profil = p.as_array().unwrap().last().unwrap()["profile_id"].clone();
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
            let x = if n == 1 {
                format!("DE{}{:018}", "09", 1)
            } else {
                iban(n)
            };
            text = text.replace(&format!("{{IBAN_{n}}}"), &x);
        }
        let mut pl = json!({ "bank_account_id": k, "content": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, text) });
        if name.ends_with(".csv") {
            pl["profile_id"] = profil.clone();
        }
        let r = i.ok(&t, &m, "bank_file.import", pl).await;
        assert_eq!(
            (r["rows_new"].as_u64(), codes(&r)),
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
async fn slow_audit_year_end_partial_payment_and_return_under_ist() {
    let i = start("2027-02-20T09:00:00Z", mit_2027()).await;
    for (mail, vorher, nachher, dez, jan) in [
        ("sollist@example.com", "soll", "ist", "1000.00", "0"),
        ("istsoll@example.com", "ist", "soll", "0", "500.00"),
    ] {
        let (t, m) = i.mandant(mail, "juristische_person", vorher, false).await;
        i.ok(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2027-01-01", "besteuerungsart": nachher }),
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
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[0], "posten": [re["buchung_id"]] }),
        )
        .await;
        let (s, r) = i
            .cmd(
                &t,
                &m,
                "bank_transaction.assign",
                json!({ "bank_transaction_id": u[1], "posten": [re["buchung_id"]] }),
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
                    "buchung.post",
                    json!({ "date": "2026-12-05", "text": "Innenumsatz", "belege": [bel["beleg_id"]], "rows": [
                    { "konto": "1800", "side": "debit", "amount": "100.00" },
                    { "konto": "4100", "side": "credit", "amount": "100.00", "steuerschluessel": "NSTB_INLAND" } ] }),
                )
                .await;
            assert_eq!(s, 200, "{r}");
        } else {
            assert_eq!(s, 200, "{r}");
        }
        i.ok(
            &t,
            &m,
            "bank_transaction.assign",
            json!({ "bank_transaction_id": u[2], "posten": [re["buchung_id"]] }),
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
/// vorjahr limit. A capture paid before its Leistungsdatum warns `payment_before_supply`. After the
/// change by the limit, a payment of a Posten booked with KLEINUNTERNEHMER warns that it is taxable
/// (Abschnitt 19.7 Abs. 1 UStAE).
#[tokio::test(flavor = "multi_thread")]
async fn slow_audit_gesamtumsatz_net_and_after_the_limit() {
    let i = start("2027-06-20T09:00:00Z", mit_2027()).await;
    let (t, m) = i
        .mandant("netto@example.com", "natuerliche_person", "soll", false)
        .await;
    let bel = i.beleg(&t, &m, "RE-40").await;
    let r = i
        .ok(
            &t,
            &m,
            "buchung.record",
            json!({ "beleg_id": bel["beleg_id"], "paid": "bank", "belegdaten": {
                "belegart": "rechnung", "issuer": "Muster e. K.", "belegdatum": "2026-07-01",
                "leistungsdatum": "2026-07-10", "rechnungsnummer": "RE-40",
                "rows": [{ "category": "erloes_inland_19", "netto": "22000.00" }] } }),
        )
        .await;
    assert_eq!(codes(&r), ["payment_before_supply"], "{r}");
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2027-01-01", "kleinunternehmer": true }),
    )
    .await;
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({ "year": 2027 })).await;
    assert_eq!(dec(&st["prior_year"]["amount"]), b("22000.00"), "{st}");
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
    assert_eq!(codes(&r), ["kleinunternehmer_limit_near"], "no vorjahr Rückfrage: {r}");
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
        "question.answer",
        json!({ "question_id": st["question"]["question_id"], "answer": "regelbesteuerung" }),
    )
    .await;
    let z = i
        .ok(
            &t,
            &m,
            "payment.record",
            json!({ "posten": [{ "open_item_id": offen["buchung_id"] }], "date": "2027-04-01", "weg": "bank" }),
        )
        .await;
    assert_eq!(codes(&z), ["kleinunternehmer_nachversteuerung"], "{z}");
    // Its Korrektur with the taxed key: performed in February, before the change, received in
    // April; its tax belongs to the period of the receipt (Abschnitt 19.7 Abs. 1 Satz 6 UStAE,
    // catalog ustva-ku-010).
    let g = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": offen["buchung_id"] }))
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "buchung.correct",
            json!({ "buchung_id": offen["buchung_id"], "neu": { "erfassung": {
                "beleg_id": g["belege"][0]["beleg_id"], "paid": "noch_offen", "belegdaten": {
                "belegart": "rechnung", "issuer": "Aussteller RE-42", "belegdatum": "2027-02-10",
                "leistungsdatum": "2027-02-10", "rechnungsnummer": "RE-42", "rechnung_erhalten_am": "2027-02-10",
                "rows": [{ "category": "erloes_inland_19", "netto": "2000.00", "steuersatz": "19" }] } } } }),
        )
        .await;
    assert_eq!(s, 200, "{r}");
    let neu = i
        .q(&t, &m, "buchung.get", json!({ "buchung_id": r["buchung_id"] }))
        .await;
    let tage: Vec<&str> = neu["rows"]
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
async fn slow_verzicht_from_the_start_of_the_activity() {
    let i = start("2026-05-20T09:00:00Z", regeln(|_| {})).await;
    let (t, m) = i
        .mandant("gruender@example.com", "natuerliche_person", "soll", true)
        .await;
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2026-03-02", "kleinunternehmer_verzicht": true }),
        )
        .await;
    assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
    i.ok(
        &t,
        &m,
        "master_data.set_from",
        json!({ "valid_from": "2026-03-02", "taetigkeit_beginn": true, "kleinunternehmer_verzicht": true }),
    )
    .await;
    let st = i.q(&t, &m, "kleinunternehmer.status", json!({})).await;
    assert_eq!(st["kleinunternehmer"], false, "{st}");
    assert_eq!(st["wechsel"], Value::Null, "{st}");
    assert_eq!(
        st["verzicht"],
        json!({ "from_year": 2026, "widerruf_ab_jahr": 2031 }),
        "{st}"
    );
    i.ende().await;
}

/// Onboarding sets the first status "from today": it applies from the Tätigkeitsbeginn in the
/// current year, else from 1 January of the current year (owner decision, ADR 0028).
#[tokio::test]
async fn slow_the_first_status_applies_from_the_taetigkeitsbeginn() {
    let i = start("2026-03-20T09:00:00Z", regeln(|_| {})).await;
    for (email, beginn, vorher, ab) in [
        ("neu@example.com", "2026-02-01", "2026-01-31", "2026-02-10"),
        ("alt@example.com", "2024-05-01", "2025-12-31", "2026-01-01"),
    ] {
        let (t, m) = i.neu(email, "natuerliche_person").await;
        i.ok(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": beginn, "taetigkeit_beginn": true }),
        )
        .await;
        i.ok(
            &t,
            &m,
            "master_data.set_from",
            json!({ "valid_from": "2026-03-20", "kleinunternehmer": true }),
        )
        .await;
        let am = |d: &str| i.q(&t, &m, "master_data.valid", json!({ "date": d }));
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
            let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
            i.cmd(
                &t,
                &m,
                "filing.release",
                json!({ "meldung": "ustva-2026-03", "hash": l["stand_hash"],
                "werte": l["stand"]["werte"], "checked": true, "without_bank_transactions": ohne }),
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
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(l["open_bank_transactions"].as_array().unwrap().len(), 1, "{l}");
    assert_eq!(l["next_step"]["code"], "bankumsaetze_klaeren", "{l}");
    assert!(
        l["notices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["code"] == "bankumsaetze_offen")
    );
    assert!(
        l["open_cases"].as_array().unwrap().is_empty(),
        "counted once, by its Buchungstag"
    );
    assert_eq!(l["release_missing"]["code"], "bankumsaetze_bestaetigen", "{l}");
    let (s, r) = freigeben(t.clone(), m.clone(), json!([])).await;
    assert_eq!(s, 409, "{r}");
    let u = l["open_bank_transactions"][0]["bank_transaction_id"].clone();
    let (s, r) = freigeben(
        t.clone(),
        m.clone(),
        json!([{ "bank_transaction_id": u, "reason": "Beleg folgt nach der Frist" }]),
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
    let l = i.q(&t, &m, "filing.get", json!({ "meldung": "ustva-2026-03" })).await;
    assert_eq!(l["release_missing"]["code"], "bankumsaetze_bestaetigen", "{l}");
    let (s, r) = freigeben(
        t.clone(),
        m.clone(),
        json!([{ "bank_transaction_id": u[0], "reason": " " }]),
    )
    .await;
    assert_eq!(s, 409, "a reason is required: {r}");
    let (s, r) = freigeben(
        t.clone(),
        m.clone(),
        json!([{ "bank_transaction_id": u[0], "reason": "Darlehen der Gesellschafterin" }]),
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
        "bank_transaction.assign",
        json!({ "bank_transaction_id": u[0], "posten": [re["buchung_id"]] }),
    )
    .await;
    let e = i.q(&t, &m, "inbox.list", json!({})).await;
    let zeile = e["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|z| z["state"] == "rueckfrage")
        .unwrap()
        .clone();
    let v = i.q(&t, &m, "case.get", json!({ "case_id": zeile["case_id"] })).await;
    let rf = v["questions"][0]["question_id"].clone();
    let (s, r) = i
        .cmd(
            &t,
            &m,
            "question.answer",
            json!({ "question_id": rf, "answer": "wird_erstattet" }),
        )
        .await;
    assert_eq!(s, 422, "{r}");
    assert!(r["next_step"].as_str().unwrap().contains("Löse die Zuordnung"), "{r}");
    i.ende().await;
}

/// The end-to-end reference the payer gave finds the Posten before the reference text does: a
/// line whose text names no number is matched by it.
#[tokio::test(flavor = "multi_thread")]
async fn slow_the_end_to_end_reference_matches_before_the_reference_text() {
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
    let l = i.q(&t, &m, "bank_account.list", json!({})).await;
    let anfang = dec(&l["bank_accounts"][0]["saldo"]["amount"]);
    let r = i
        .ok(
            &t,
            &m,
            "bank_transaction.deliver",
            json!({ "bank_account_id": k,
                "opening_balance": { "amount": anfang.to_string(), "date": "2026-02-10" },
                "closing_balance": { "amount": (anfang - b("119.00")).to_string(), "date": "2026-02-10" },
                "umsaetze": [{ "posting_date": "2026-02-10", "amount": "-119.00", "name": "Zahlungsdienst Muster", "remittance_info": "Sammelzahlung Februar", "ende_zu_ende_referenz": "ER-300" }] }),
        )
        .await;
    let a = i
        .q(
            &t,
            &m,
            "bank_transaction.get",
            json!({ "bank_transaction_id": r["bank_transaction_ids"][0] }),
        )
        .await;
    let gruende: Vec<&str> = a["candidates"][0]["reasons"]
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

/// A bank match in a batch (ADR 0056): only the unambiguous candidate, as it is when the item runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_batch_links_only_the_unambiguous_match() {
    let i = start("2026-12-09T09:00:00Z", decuma_regelwerk::eingebaut()).await;
    let (t, m) = i
        .mandant("sammel@example.com", "juristische_person", "soll", false)
        .await;
    let k = i.bankkonto(&t, &m).await;
    let mut posten = vec![];
    for (nr, partner, brutto) in [
        ("RE-1", "Beispiel AG", "476.00"),
        ("MK-1", "Muster KG", "100.00"),
        ("MK-2", "Muster KG", "100.00"),
    ] {
        let bel = i.beleg(&t, &m, nr).await;
        let e = i
            .ok(
                &t,
                &m,
                "buchung.record",
                json!({ "beleg_id": bel["beleg_id"], "paid": "noch_offen", "belegdaten": {
                "belegart": "rechnung", "issuer": partner, "belegdatum": "2026-11-20", "leistungsdatum": "2026-11-20",
                "rechnungsnummer": nr, "rechnung_erhalten_am": "2026-11-20",
                "rows": [{ "category": "buerobedarf", "brutto": brutto, "steuersatz": "19" }] } }),
            )
            .await;
        posten.push(e["buchung_id"].clone());
    }
    let u = i
        .liefern(
            &t,
            &m,
            &k,
            &[
                ("2026-12-08", "-476.00", "Beispiel AG", "RE-1"),
                ("2026-12-08", "-100.00", "Muster KG", "Danke"),
            ],
        )
        .await;
    let v = i
        .ok(
            &t,
            &m,
            "command.batch",
            json!({ "command": "bank_transaction.assign", "items": [
                { "payload": { "bank_transaction_id": u[1], "posten": [posten[1]] } },
                { "payload": { "bank_transaction_id": u[0], "posten": [posten[0]] } }] }),
        )
        .await;
    let r = &v["results"];
    assert_eq!(
        (&r[0]["status"], &r[0]["code"], &r[1]["status"]),
        (&json!("refused"), &json!("not_allowed"), &json!("done")),
        "{v}"
    );
    i.ende().await;
}
