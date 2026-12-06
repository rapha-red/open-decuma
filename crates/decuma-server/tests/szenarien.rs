//! Scenario runs (https://decuma.de/en/docs/developers/verification, "Scenario runs"): a few synthetic businesses living
//! through a year and the year change, replayed as Commands at their clock from
//! `tests/fixtures/szenarien/*.json`, with generic invariants checked at every month end and a
//! few anchor figures from the kb. Not part of quick or full: `scripts/test.sh szenarien`. The same
//! invariants run on the seeds in L2, once at their end (`invariants_of_the_seed_*`).
//! Needs DECUMA_DEV_POSTGRES_URL.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use chrono::{Datelike, NaiveDate};
use decuma_core::{Betrag, Clock, SettableClock, Uuid};
use decuma_server::{Abspielen, App};
use serde_json::{Value, json};

fn b(v: &Value) -> Betrag {
    v.as_str().and_then(|s| s.parse().ok()).unwrap_or_default()
}

fn tag(s: &str) -> NaiveDate {
    s.parse().unwrap()
}

/// The last day of the month before `d`.
fn vormonatsende(d: NaiveDate) -> NaiveDate {
    d.with_day(1).unwrap().pred_opt().unwrap()
}

/// `a/b[k=v]/c`: a JSON path where `[k=v]` picks the element of an array whose field k is v.
fn pfad<'a>(v: &'a Value, p: &str) -> Option<&'a Value> {
    p.split('/').filter(|s| !s.is_empty()).try_fold(v, |v, seg| {
        if let Some((name, rest)) = seg.split_once('[') {
            let (k, w) = rest.trim_end_matches(']').split_once('=')?;
            let arr = if name.is_empty() { v } else { v.get(name)? };
            arr.as_array()?.iter().find(|x| {
                x.get(k)
                    .is_some_and(|f| f.as_str() == Some(w) || f.as_i64().map(|n| n.to_string()).as_deref() == Some(w))
            })
        } else if let Ok(i) = seg.parse::<usize>() {
            v.get(i)
        } else {
            v.get(seg)
        }
    })
}

/// Ids and hashes differ between runs; everything else must not.
fn normal(v: &Value) -> Value {
    match v {
        Value::String(s) if Uuid::parse_str(s).is_ok() => json!("<id>"),
        Value::Array(a) => Value::Array(a.iter().map(normal).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| !k.contains("hash") && !k.contains("token") && *k != "erstellt_am")
                .map(|(k, v)| (k.clone(), normal(v)))
                .collect(),
        ),
        _ => v.clone(),
    }
}

const ENGLISCH: &[&str] = &[
    " the ", " is ", " are ", " with ", " not ", " this ", " of the ", " first ", " cannot ",
];

struct Lauf {
    name: String,
    a: Abspielen,
    roh: Vec<Value>,
    als: String,
    auf: String,
    befehle: BTreeSet<&'static str>,
    funde: Vec<String>,
    spur: Vec<Value>,
    /// Meldung -> the lines (Buchung, pos) it declares, to find a line declared twice.
    gemeldet: BTreeMap<(Uuid, i64), String>,
    schritt: String,
    /// The first year of the books: from the next one on, opening values are checked.
    erstes_jahr: i32,
}

impl Lauf {
    /// A finding, reported once with the first step it shows at (later checkpoints repeat it).
    fn fund(&mut self, s: String) {
        if self.funde.iter().any(|f| f.ends_with(&format!(": {s}"))) {
            return;
        }
        eprintln!("[{}] {} :: {s}", self.name, self.schritt);
        self.funde.push(format!("{} @ {}: {s}", self.name, self.schritt));
    }
    async fn q(&mut self, name: &str, p: Value) -> Option<Value> {
        match self.a.abfrage(&self.als, &self.auf, name, p.clone()).await {
            Ok(v) => Some(v),
            Err(e) => {
                let t = format!(
                    "{} / {}",
                    e.detail(decuma_commands::Sprache::De),
                    e.next_step(decuma_commands::Sprache::De)
                );
                self.sprache(&t, &format!("{name} {p}"));
                self.spur
                    .push(json!({ "abfrage": name, "payload": p, "abgelehnt": e.code.as_str() }));
                None
            }
        }
    }

    /// German text addressed to a person: no Command name, no English sentence.
    fn sprache(&mut self, text: &str, wo: &str) {
        let befehl = self.befehle.iter().find(|b| text.contains(*b)).copied();
        if let Some(b) = befehl {
            self.fund(format!("Command name {b} in German text of {wo}: {text}"));
        }
        let t = format!(" {} ", text.to_lowercase());
        if let Some(w) = ENGLISCH.iter().find(|w| t.contains(*w)) {
            self.fund(format!("English ({}) in German text of {wo}: {text}", w.trim()));
        }
    }

    /// The texts of a step's result a person reads: warnings, hints, refusals.
    fn texte(&mut self, wo: &str, v: &Value) {
        let mut t = vec![];
        fn sammeln(v: &Value, schluessel: &str, t: &mut Vec<String>) {
            match v {
                Value::Object(o) => o.iter().for_each(|(k, x)| sammeln(x, k, t)),
                Value::Array(a) => a.iter().for_each(|x| sammeln(x, schluessel, t)),
                Value::String(s)
                    if [
                        "text",
                        "detail",
                        "next_step",
                        "naechster_schritt",
                        "hinweis",
                        "meldung",
                        "warnung",
                    ]
                    .contains(&schluessel)
                        && s.contains(' ') =>
                {
                    t.push(s.clone())
                }
                _ => {}
            }
        }
        for k in ["warnungen", "hinweise", "detail", "next_step"] {
            if let Some(x) = v.get(k) {
                sammeln(x, k, &mut t);
            }
        }
        for s in t {
            self.sprache(&s, wo);
        }
    }

    /// Every invariant as of day `d` (the clock is after it).
    async fn pruefen(&mut self, d: NaiveDate) {
        let mut snap = BTreeMap::new();
        // 1. Every Buchung balances; the Journal's sums agree.
        let mut buchungen: Vec<Value> = vec![];
        for seite in 1.. {
            let Some(j) = self.q("journal.list", json!({ "page": seite, "per_page": 500 })).await else {
                return;
            };
            let z = j["rows"].as_array().cloned().unwrap_or_default();
            let n = z.len();
            buchungen.extend(z);
            if n < 500 {
                if b(&j["soll"]) != b(&j["haben"]) {
                    self.fund(format!("Journal Soll {} != Haben {}", j["soll"], j["haben"]));
                }
                break;
            }
        }
        for bu in &buchungen {
            let (s, h) = bu["rows"]
                .as_array()
                .unwrap()
                .iter()
                .fold((Betrag::ZERO, Betrag::ZERO), |(s, h), z| {
                    if z["side"] == "debit" {
                        (s + b(&z["amount"]), h)
                    } else {
                        (s, h + b(&z["amount"]))
                    }
                });
            if s != h {
                self.fund(format!(
                    "Buchung {} {}: Soll {s} != Haben {h}",
                    bu["number"], bu["text"]
                ));
            }
        }
        snap.insert(
            "journal",
            json!(
                buchungen
                    .iter()
                    .map(|bu| json!([
                        bu["number"],
                        bu["date"],
                        bu["text"],
                        bu["kind"],
                        bu["rows"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|z| json!([
                                z["konto"],
                                z["side"],
                                z["amount"],
                                z["steuerschluessel"],
                                z["meldedatum"]
                            ]))
                            .collect::<Vec<_>>()
                    ]))
                    .collect::<Vec<_>>()
            ),
        );

        // 2. Balances on day d: SuSa = Kontoblatt = Kontenplan = Journal; SuSa adds up.
        let wj = NaiveDate::from_ymd_opt(d.year(), 1, 1).unwrap();
        if let Some(susa) = self
            .q(
                "report.trial_balance",
                json!({ "von": wj, "bis": d, "ohne_vergleich": true }),
            )
            .await
        {
            let sum = &susa["total"];
            if b(&sum["saldo"]) + b(&susa["vortrag"]) != Betrag::ZERO {
                self.fund(format!(
                    "SuSa {d}: sum of balances {} + vortrag {} != 0",
                    sum["saldo"], susa["vortrag"]
                ));
            }
            if b(&sum["anfangswert"]) + b(&susa["vortrag"]) != Betrag::ZERO {
                self.fund(format!(
                    "SuSa {d}: opening values {} + vortrag {} != 0",
                    sum["anfangswert"], susa["vortrag"]
                ));
            }
            let plan = self
                .q("chart_of_accounts.get", json!({ "bis": d }))
                .await
                .unwrap_or_default();
            let plan_saldo: BTreeMap<String, (Betrag, String)> = plan["klassen"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|k| k["konten"].as_array().cloned().unwrap_or_default())
                .map(|k| {
                    (
                        k["number"].as_str().unwrap().to_string(),
                        (b(&k["saldo"]), k["kind"].as_str().unwrap_or("").to_string()),
                    )
                })
                .collect();
            let erfolg = |art: &str| art == "ertrag" || art == "aufwand";
            let eb = |bu: &Value| {
                bu["rows"].as_array().unwrap().iter().any(|z| {
                    plan_saldo
                        .get(z["konto"].as_str().unwrap())
                        .is_some_and(|x| x.1 == "vortrag")
                })
            };
            // A balance-sheet Konto counts from the last opening Buchung on or before the day (the
            // opening values of the books or the Saldenvortrag of a closed year).
            let eroeffnung = buchungen
                .iter()
                .filter(|bu| eb(bu))
                .map(|bu| tag(bu["date"].as_str().unwrap()))
                .filter(|t| *t <= d)
                .max();
            for z in susa["rows"].as_array().cloned().unwrap_or_default() {
                let k = z["konto"].as_str().unwrap().to_string();
                let saldo = b(&z["saldo"]);
                if b(&z["anfangswert"]) + b(&z["soll"]) - b(&z["haben"]) != saldo {
                    self.fund(format!("SuSa {d} {k}: opening + movements != balance {z}"));
                }
                // Movements of the year from the Journal itself (opening Buchungen count as opening).
                let (mut soll, mut haben, mut alle) = (Betrag::ZERO, Betrag::ZERO, Betrag::ZERO);
                for bu in &buchungen {
                    let dat = tag(bu["date"].as_str().unwrap());
                    if dat > d {
                        continue;
                    }
                    let eb = eb(bu);
                    for zz in bu["rows"].as_array().unwrap().iter().filter(|zz| zz["konto"] == k) {
                        let w = b(&zz["amount"]);
                        let soll_seite = zz["side"] == "debit";
                        if eroeffnung.is_none_or(|e| dat >= e) {
                            alle += if soll_seite { w } else { -w };
                        }
                        if dat >= wj && !eb {
                            if soll_seite { soll += w } else { haben += w }
                        }
                    }
                }
                if (soll, haben) != (b(&z["soll"]), b(&z["haben"])) {
                    self.fund(format!(
                        "SuSa {d} {k}: movements Soll {} Haben {} but Journal {soll} {haben}",
                        z["soll"], z["haben"]
                    ));
                }
                let (ps, art) = plan_saldo.get(&k).cloned().unwrap_or_default();
                if !erfolg(&art) {
                    if ps != saldo {
                        self.fund(format!("{d} Konto {k}: SuSa balance {saldo} != Kontenplan {ps}"));
                    }
                    if alle != saldo {
                        self.fund(format!(
                            "{d} Konto {k}: SuSa balance {saldo} != the Journal lines since the opening {alle}"
                        ));
                    }
                }
                let von = if erfolg(&art) { json!(wj) } else { Value::Null };
                if let Some(bl) = self
                    .q("konto.ledger_sheet", json!({ "konto": k, "von": von, "bis": d }))
                    .await
                {
                    // An Erfolgskonto counts from the start of the Wirtschaftsjahr.
                    let blatt = b(&bl["closing_balance"])
                        - if erfolg(&art) {
                            b(&bl["opening_balance"])
                        } else {
                            Betrag::ZERO
                        };
                    if blatt != saldo {
                        self.fund(format!("{d} Konto {k}: SuSa balance {saldo} != Kontoblatt {blatt}"));
                    }
                }
            }
            snap.insert("susa", susa["rows"].clone());
            // 3. Opening values of a year = closing balances of the year before.
            if d.year() > self.erstes_jahr {
                let ende = wj.pred_opt().unwrap();
                if let Some(vj) = self.q("report.trial_balance", json!({ "von": NaiveDate::from_ymd_opt(ende.year(), 1, 1), "bis": ende, "ohne_vergleich": true })).await {
                    let saldo_von = |v: &Value, f: &str| -> BTreeMap<String, Betrag> {
                        v["rows"].as_array().unwrap().iter().map(|z| (z["konto"].as_str().unwrap().to_string(), b(&z[f]))).collect()
                    };
                    let (alt, neu) = (saldo_von(&vj, "saldo"), saldo_von(&susa, "anfangswert"));
                    for k in alt.keys().chain(neu.keys()).collect::<BTreeSet<_>>() {
                        let art = plan_saldo.get(k).map(|x| x.1.clone()).unwrap_or_default();
                        // The result of the year goes into the equity: checked by the sums above.
                        if erfolg(&art) || art == "vortrag" || art == "eigenkapital" || art == "ergebnisverwendung" {
                            continue;
                        }
                        let (a, c) = (neu.get(k).copied().unwrap_or_default(), alt.get(k).copied().unwrap_or_default());
                        if a != c {
                            self.fund(format!("opening {} {k}: {a} != closing {} {c}", wj.year(), ende.year()));
                        }
                    }
                }
            }
        }
        // 4. Bilanz: Aktiva = Passiva.
        if let Some(bil) = self
            .q("report.balance_sheet", json!({ "bis": d, "ohne_vergleich": true }))
            .await
        {
            let (a, p) = (
                pfad(&bil, "summe_aktiva").or(pfad(&bil, "aktiva/summe")),
                pfad(&bil, "summe_passiva").or(pfad(&bil, "passiva/summe")),
            );
            match (a, p) {
                (Some(a), Some(p)) if b(a) == b(p) => {}
                (a, p) => self.fund(format!("Bilanz {d}: Aktiva {a:?} != Passiva {p:?}")),
            }
            // A Konto whose balance is zero shows no amount on either side.
            let salden: BTreeMap<String, Betrag> = snap
                .get("susa")
                .and_then(|z| z.as_array())
                .into_iter()
                .flatten()
                .map(|z| (z["konto"].as_str().unwrap_or("").to_string(), b(&z["saldo"])))
                .collect();
            fn konten(n: &Value, out: &mut Vec<(String, Betrag)>) {
                for k in n["konten"].as_array().into_iter().flatten() {
                    if let Some(nr) = k["konto"].as_str() {
                        out.push((nr.to_string(), b(&k["wert"])));
                    }
                }
                n["kinder"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .for_each(|x| konten(x, out));
            }
            for seite in ["aktiva", "passiva"] {
                let mut out = vec![];
                bil[seite]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .for_each(|n| konten(n, &mut out));
                for (k, w) in out {
                    if !w.is_zero() && salden.get(&k).is_none_or(|s| s.is_zero()) {
                        self.fund(format!(
                            "Bilanz: Konto {k} shows {w} on the {seite} side though its balance is 0"
                        ));
                    }
                }
            }
            snap.insert("bilanz", normal(&bil));
        }
        // 5. Every Voranmeldung up to d: its lines are Journal lines of its period, each line is
        // declared in one period only; its Frist is the one of the Fristen list.
        let mut fristen: BTreeMap<String, Value> = BTreeMap::new();
        for jahr in 2026..=d.year() {
            if let Some(f) = self.q("frist.list", json!({ "year": jahr })).await {
                for x in f["fristen"].as_array().cloned().unwrap_or_default() {
                    if x["meldungsart"] == "umsatzsteuer_voranmeldung" {
                        fristen.insert(x["period"]["kennung"].as_str().unwrap_or("").to_string(), x);
                    }
                }
            }
        }
        let zeilen: BTreeMap<(Uuid, i64), (Value, NaiveDate)> = buchungen
            .iter()
            .flat_map(|bu| {
                let id: Uuid = bu["buchung_id"].as_str().unwrap().parse().unwrap();
                let dat = tag(bu["date"].as_str().unwrap());
                bu["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(move |z| ((id, z["pos"].as_i64().unwrap()), (z.clone(), dat)))
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut meldungen = BTreeMap::new();
        // Under Istversteuerung a line of an invoice is declared by the line posted at its payment.
        let mut ist = false;
        for (kennung, f) in fristen.clone() {
            let bis = f["period"]["bis"].as_str().map(tag);
            if bis.is_none_or(|bis| bis > d) {
                continue;
            }
            let Some(m) = self
                .q("filing.get", json!({ "meldung": format!("ustva-{kennung}") }))
                .await
            else {
                continue;
            };
            let (von, bis) = (
                tag(m["period"]["von"].as_str().unwrap()),
                tag(m["period"]["bis"].as_str().unwrap()),
            );
            if m["frist"]["due_on"] != f["due_on"] {
                self.fund(format!(
                    "ustva-{kennung}: Frist of the Meldung {} != Fristen list {}",
                    m["frist"]["due_on"], f["due_on"]
                ));
            }
            for kz in m["kennzahlen"].as_array().cloned().unwrap_or_default() {
                for x in kz["buchungen"].as_array().cloned().unwrap_or_default() {
                    let key = (
                        x["buchung_id"].as_str().unwrap().parse().unwrap(),
                        x["pos"].as_i64().unwrap(),
                    );
                    let Some((z, dat)) = zeilen.get(&key) else {
                        self.fund(format!(
                            "ustva-{kennung} Kz {}: line {key:?} not in the Journal",
                            kz["schluessel"]
                        ));
                        continue;
                    };
                    let md = z["meldedatum"].as_str().map(tag).unwrap_or(*dat);
                    if md < von || md > bis {
                        self.fund(format!(
                            "ustva-{kennung} Kz {}: line of {md} outside the period",
                            kz["schluessel"]
                        ));
                    }
                    let k = format!("ustva-{kennung}");
                    if let Some(andere) = self.gemeldet.insert(key, k.clone())
                        && andere != k
                    {
                        self.fund(format!("line {key:?} declared in {andere} and {k}"));
                    }
                }
            }
            ist |= m["besteuerungsart"] == "ist";
            meldungen.insert(
                kennung,
                json!(
                    m["kennzahlen"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|k| json!([k["schluessel"], k["exakt"], k["gemeldet"]]))
                        .collect::<Vec<_>>()
                ),
            );
        }
        // Every tax line up to the last declared period is in a Meldung, and so is some line of every
        // Buchung that carries tax.
        if let Some(letzte) = meldungen
            .keys()
            .last()
            .and_then(|k| fristen.get(k))
            .and_then(|f| f["period"]["bis"].as_str())
            .map(tag)
        {
            let mut buchung_gemeldet: BTreeMap<Uuid, bool> = BTreeMap::new();
            for (key, (z, dat)) in &zeilen {
                let md = z["meldedatum"].as_str().map(tag).unwrap_or(*dat);
                if z["steuerschluessel"].is_string()
                    && z["meldedatum"].is_string()
                    && md <= letzte
                    && (!ist || z["bei_zahlung"] == true)
                {
                    let da = self.gemeldet.contains_key(key);
                    // A Buchung that carries tax (not a Kleinunternehmer or non-deductible line alone).
                    if zeilen
                        .iter()
                        .any(|(k, (z, _))| k.0 == key.0 && (z["role"] == "steuer" || z["role"] == "vorsteuer"))
                    {
                        *buchung_gemeldet.entry(key.0).or_default() |= da;
                    }
                    if z["role"] == "steuer" && !da {
                        self.fund(format!(
                            "tax line {key:?} {} {} {} ({}, Meldedatum {md}) in no Voranmeldung",
                            z["konto"], z["side"], z["amount"], z["steuerschluessel"]
                        ));
                    }
                }
            }
            for (id, da) in buchung_gemeldet {
                if !da && !self.gemeldet.keys().any(|k| k.0 == id) {
                    self.fund(format!(
                        "Buchung {id} has lines with a tax key but none in a Voranmeldung"
                    ));
                }
            }
        }
        snap.insert("meldungen", json!(meldungen));
        self.spur.push(json!({ "tag": d, "werte": snap }));
    }
}

async fn abspielen(name: &str, text: &str) -> (Vec<String>, Vec<Value>, std::time::Duration) {
    let start = std::time::Instant::now();
    let db = decuma_store::DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").unwrap())
        .await
        .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let roh: Value = serde_json::from_str(text).unwrap();
    let clock = Arc::new(SettableClock::new(roh["time"].as_str().unwrap().parse().unwrap()));
    let dir = std::env::temp_dir().join(format!("decuma-szenario-{}", Uuid::new_v4().simple()));
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", dir.display())).unwrap();
    let registry = decuma_server::registry("").unwrap();
    let befehle = registry.iter().map(|e| e.name).collect();
    let app = App::open(pool, clock, registry, ablage, true).unwrap();
    let a = Abspielen::neu(&app, name, text, decuma_commands::Sprache::De)
        .await
        .unwrap();
    let mut l = Lauf {
        name: name.into(),
        a,
        roh: roh["steps"].as_array().unwrap().clone(),
        als: roh["als"].as_str().unwrap().into(),
        auf: roh["auf"].as_str().unwrap().into(),
        befehle,
        funde: vec![],
        spur: vec![],
        gemeldet: BTreeMap::new(),
        schritt: "start".into(),
        erstes_jahr: roh["time"].as_str().unwrap()[..4].parse().unwrap(),
    };
    let mut monat = l.a.clock.now().date_naive().with_day(1).unwrap();
    loop {
        let vorher = l.a.clock.now().date_naive();
        let r = match l.a.schritt().await {
            Ok(Some(r)) => r,
            Ok(None) => break,
            Err(e) => {
                l.schritt = "replay".into();
                l.fund(format!("step refused: {e:#}"));
                break;
            }
        };
        let (i, command, out) = r;
        l.schritt = format!("#{i} {command} ({vorher})");
        l.texte(&command, &out);
        if let Some(erwartet) = l.roh[i].get("erwartet").and_then(|e| e.as_object()).cloned() {
            for (p, w) in erwartet {
                let ist = pfad(&out, &p).cloned().unwrap_or(Value::Null);
                if ist != w && !(ist.is_string() && w.is_string() && b(&ist) == b(&w) && b(&w) != Betrag::ZERO) {
                    let o = out.to_string();
                    l.fund(format!(
                        "anchor {p}: expected {w}, got {ist} in {}",
                        &o[..o.len().min(15000)]
                    ));
                }
            }
        }
        let jetzt = l.a.clock.now().date_naive().with_day(1).unwrap();
        if jetzt > monat {
            monat = jetzt;
            l.pruefen(vormonatsende(jetzt)).await;
        }
    }
    let ende = l.a.clock.now().date_naive();
    l.schritt = "end".into();
    l.pruefen(ende).await;
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
    (l.funde, l.spur, start.elapsed())
}

/// Replays a scenario twice on fresh databases: every invariant at every month end, the anchors,
/// and the same values both times.
async fn szenario(name: &str, text: &str) {
    let (funde, spur, dauer) = abspielen(name, text).await;
    // SZENARIO_EINMAL=1 skips the second run while a scenario is written.
    let spur2 = if std::env::var("SZENARIO_EINMAL").is_ok() {
        spur.clone()
    } else {
        abspielen(name, text).await.1
    };
    // Findings marked `offen` in the scenario are known and tracked elsewhere (`verweis`); a mark
    // whose finding no longer shows is itself a finding, so that it is removed once fixed.
    let offen: Vec<String> = serde_json::from_str::<Value>(text).unwrap()["offen"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| format!(": {}", o["befund"].as_str().unwrap()))
        .collect();
    let (bekannt, mut funde): (Vec<String>, Vec<String>) =
        funde.into_iter().partition(|f| offen.iter().any(|o| f.ends_with(o)));
    for f in &bekannt {
        eprintln!("[{name}] expected open: {f}");
    }
    for o in offen.iter().filter(|o| !bekannt.iter().any(|f| f.ends_with(*o))) {
        funde.push(format!("{name}: marked offen but no longer found{o}: remove the mark"));
    }
    if let Some(i) = (0..spur.len().max(spur2.len())).find(|i| spur.get(*i) != spur2.get(*i)) {
        funde.push(format!(
            "{name}: replay not deterministic at checkpoint {i}: {}",
            spur.get(i).map(|s| s["tag"].clone()).unwrap_or_default()
        ));
    }
    eprintln!(
        "scenario {name}: {} checkpoints, {} findings, {:.1} s per run",
        spur.iter().filter(|s| s.get("tag").is_some()).count(),
        funde.len(),
        dauer.as_secs_f64()
    );
    assert!(
        funde.is_empty(),
        "{name}: {} findings:\n{}",
        funde.len(),
        funde.join("\n")
    );
}

/// The invariants of the scenario runs on a seed as it is after its replay (a copy of its seeded
/// template), checked once at the time of its last step: what the examples of single reports
/// asserted (Journal sums, SuSa, Bilanz, the opening values of a year equal the closing balances of
/// the year before) holds for every seed the browser tests and `decuma dev` start from. L2.
async fn seed_invarianten(name: &str, text: &str, auf: &str, erstes_jahr: i32) {
    let url = std::env::var("DECUMA_DEV_POSTGRES_URL").unwrap();
    let (db, dir, vars) = decuma_server::seeded_database(&url, name, "2026-01-01T00:00:00Z".parse().unwrap())
        .await
        .unwrap();
    let roh: Value = serde_json::from_str(text).unwrap();
    let ende = roh["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["time"].as_str())
        .chain(roh["time"].as_str())
        .max()
        .unwrap()
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap();
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", dir.display())).unwrap();
    let registry = decuma_server::registry("").unwrap();
    let befehle = registry.iter().map(|e| e.name).collect();
    let app = App::open(pool, Arc::new(SettableClock::new(ende)), registry, ablage, true).unwrap();
    let a = Abspielen::neu(&app, name, text, decuma_commands::Sprache::De)
        .await
        .unwrap()
        .mit_variablen(&vars);
    a.clock.set(ende);
    let mut l = Lauf {
        name: name.into(),
        a,
        roh: vec![],
        als: "account".into(),
        auf: auf.into(),
        befehle,
        funde: vec![],
        spur: vec![],
        gemeldet: BTreeMap::new(),
        schritt: "end".into(),
        erstes_jahr,
    };
    l.pruefen(ende.date_naive()).await;
    // The checkpoint ran to its end on a booked seed (a refused Journal returns early).
    let werte = l
        .spur
        .iter()
        .find_map(|s| s.get("werte"))
        .unwrap_or_else(|| panic!("{name}: {:?}", l.spur));
    assert!(
        werte["journal"].as_array().is_some_and(|j| !j.is_empty()),
        "{name}: no Buchung"
    );
    drop(app);
    let _ = std::fs::remove_dir_all(dir);
    db.drop().await.unwrap();
    assert!(
        l.funde.is_empty(),
        "{name}: {} findings:\n{}",
        l.funde.len(),
        l.funde.join("\n")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn invariants_of_the_seed_muster_gmbh() {
    seed_invarianten(
        "muster-gmbh",
        include_str!("../../../tests/fixtures/seeds/muster-gmbh.json"),
        "mandant",
        2026,
    )
    .await;
}

/// Its first year closed: the opening values of 2027 equal the closing balances of 2026.
#[tokio::test(flavor = "multi_thread")]
async fn slow_invariants_of_the_seed_muster_gmbh_jahresabschluss() {
    seed_invarianten(
        "muster-gmbh-jahresabschluss",
        include_str!("../../../tests/fixtures/seeds/muster-gmbh-jahresabschluss.json"),
        "mandant",
        2026,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_invariants_of_the_seed_muster_freiberuflerin() {
    seed_invarianten(
        "muster-freiberuflerin",
        include_str!("../../../tests/fixtures/seeds/muster-freiberuflerin.json"),
        "freib",
        2026,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_invariants_of_the_seed_muster_gmbh_lohn() {
    seed_invarianten(
        "muster-gmbh-lohn",
        include_str!("../../../tests/fixtures/seeds/muster-gmbh-lohn.json"),
        "mandant",
        2026,
    )
    .await;
}

#[tokio::test]
#[ignore = "scenario run: scripts/test.sh szenarien"]
async fn gmbh() {
    szenario("gmbh", include_str!("../../../tests/fixtures/szenarien/gmbh.json")).await;
}

#[tokio::test]
#[ignore = "scenario run: scripts/test.sh szenarien"]
async fn ug() {
    szenario("ug", include_str!("../../../tests/fixtures/szenarien/ug.json")).await;
}

#[tokio::test]
#[ignore = "scenario run: scripts/test.sh szenarien"]
async fn freiberuflerin() {
    szenario(
        "freiberuflerin",
        include_str!("../../../tests/fixtures/szenarien/freiberuflerin.json"),
    )
    .await;
}
