//! What an export leaves out for a person without "Sieht Lohn": one selection for
//! `mandant.export` and `beleg.export_zip`, computed in the transaction (one snapshot) the files
//! are written from.
//!
//! Fails closed, in four steps:
//! 1. The payroll tables (`tables.toml`, `[payroll]`) and every table not classified there are
//!    left out whole.
//!    The refused attempts are left out too: their messages are free text.
//! 2. The payroll ids: the rows of the one filter of every read (`richtlinie::lohn_zeilen`), every
//!    id of the payroll tables, the Belege and Vorgänge that belong to payroll Buchungen only.
//! 3. A row of any other table is left out when it names a payroll id anywhere (key or value), the
//!    account of an employee, a payroll Command, a Lohnsteuer-Anmeldung, or was read from a bank statement once the
//!    Mandant has payroll; its own id then counts as payroll too, until
//!    nothing more is found (an Event leads to its webhook deliveries, a Freigabe to its
//!    Übermittlung).
//! 4. A stored file goes along only when a row that stays refers to it and no left-out row does;
//!    never the file of a payroll Beleg or document, of a bank delivery (a statement also holds the
//!    lines that became no Bankumsatz: known, held back, undated) once the Mandant has payroll, or
//!    an e-mail that brought one of these.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use decuma_core::Uuid;
use futures_util::TryStreamExt;
use serde_json::Value;
use sqlx::{AssertSqlSafe, PgConnection, Row};

/// Tables whose mention of a file does not mean the file belongs to the books: the list of files
/// itself, and the logs.
const KEIN_BEZUG: &[&str] = &["datei", "command_log", "command_attempt", "event"];

#[derive(Default)]
pub struct OhneLohn {
    /// Per exported table the `ctid`s of the rows left out (valid in this transaction only).
    weg: BTreeMap<String, Vec<String>>,
    tabellen: Vec<String>,
    /// The hashes of the files that go along.
    dateien: BTreeSet<Vec<u8>>,
    /// Tables left out whole, with what they hold.
    pub tabellen_weg: Vec<(String, String)>,
}

impl OhneLohn {
    /// The tables that go along.
    pub fn tabellen(&self) -> &[String] {
        &self.tabellen
    }
    /// The SQL condition of the rows of a table that go along (`t` is the table's alias).
    pub fn bedingung(&self, tabelle: &str) -> String {
        match self.weg.get(tabelle).filter(|w| !w.is_empty()) {
            None => "true".into(),
            Some(w) => {
                let w: Vec<String> = w.iter().map(|c| format!("\"{c}\"")).collect();
                format!("t.ctid <> all ('{{{}}}'::tid[])", w.join(","))
            }
        }
    }
    pub fn datei(&self, hash: &[u8]) -> bool {
        self.dateien.contains(hash)
    }
    /// The tables some rows of which are left out.
    pub fn gefiltert(&self) -> Vec<&str> {
        self.weg
            .iter()
            .filter(|(_, w)| !w.is_empty())
            .map(|(t, _)| t.as_str())
            .collect()
    }

    pub async fn ermitteln(db: &mut PgConnection, alle: Vec<String>) -> anyhow::Result<Self> {
        let (lohn, zeilenweise) = decuma_store::payroll_classes();
        let mut s = Self::default();
        for t in alle {
            if zeilenweise.contains(&t) {
                s.tabellen.push(t);
            } else {
                let grund = lohn.get(&t).map_or("not classified for this export", String::as_str);
                s.tabellen_weg.push((t, grund.to_string()));
            }
        }
        let mut ids = lohn_ids(db, lohn.keys()).await?;
        // Not the Mandant's own accounts, whoever is stored with one.
        let ibans: BTreeSet<String> = sqlx::query_scalar(
            "select upper(replace(iban, ' ', '')) from arbeitnehmer_bankverbindung where iban is not null
             except select upper(replace(iban, ' ', '')) from bankkonto where iban is not null",
        )
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect();
        let hat_lohn = !ids.is_empty() || !ibans.is_empty();
        // The files never exported: of payroll documents and of Belege that touch payroll (a bank
        // statement file holds every line), and the e-mails that brought such a Beleg.
        let mut nie: BTreeSet<Vec<u8>> = sqlx::query_scalar(
            "with b(id) as (
               select beleg_id from buchung_beleg where buchung_id = any($1)
               union select id from beleg where id = any($1)
               union select beleg_id from bankumsatz where $2
               union select beleg_id from belegdaten where $2 and felder->'belegart'->>'wert' = 'kontoauszug'
             )
             select hash from lohn_dokument
             union select unnest(y.seiten) from beleg y join b on b.id = y.id
             union select unnest(e.seiten) from einlieferung e where $2 and (e.kanal = 'datei_import'
               or exists (select 1 from rueckfrage r where r.bezug->>'einlieferung_id' = e.id::text and r.bezug ? 'bankkonto_id'))
             union select unnest(e.seiten) from einlieferung e join beleg y on y.einlieferung_id = e.id
               join b on b.id = y.id where not exists (select 1 from beleg z where z.einlieferung_id = e.id and z.id not in (select id from b))
             union select m.datei from email_nachricht m where m.datei is not null
               and (m.beleg_ids && array(select id from b)
                 or m.einlieferung_id in (select y.einlieferung_id from beleg y join b on b.id = y.id))",
        )
        .bind(ids.iter().copied().collect::<Vec<_>>())
        .bind(hat_lohn)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect();
        // ponytail: reads every row once per round (as a full export does) until no id is new;
        // two or three rounds in practice. Index the references when a Mandant makes it slow.
        // Belege ever read as a bank statement, also when a person changed the kind later.
        let auszuege: BTreeSet<String> = sqlx::query_scalar(
            "select distinct beleg_id::text from belegdaten where felder->'belegart'->>'wert' = 'kontoauszug'",
        )
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect();
        let mut bezug: BTreeSet<Vec<u8>>;
        let mut bezug_weg: BTreeSet<Vec<u8>>;
        loop {
            let vorher = ids.len();
            s.weg.clear();
            (bezug, bezug_weg) = Default::default();
            for t in &s.tabellen {
                let sql = format!("select t.ctid::text, to_jsonb(t.*) from \"{t}\" t");
                let mut rows = sqlx::query(AssertSqlSafe(sql)).fetch(&mut *db);
                let weg = s.weg.entry(t.clone()).or_default();
                while let Some(r) = rows.try_next().await? {
                    let v: Value = r.try_get(1)?;
                    // What was read from a bank statement holds its lines. (A credit from an employee's account
                    // is left out too: its row names that account.)
                    let raus = hat_lohn
                        && (kontoauszug_darin(&v)
                            || t == "belegdaten" && v["beleg_id"].as_str().is_some_and(|b| auszuege.contains(b)))
                        || lohn_darin(&v, &ids)
                        || decuma_mandant::richtlinie::nennt_iban(&v, &ibans);
                    if raus {
                        weg.push(r.try_get(0)?);
                        if let Some(id) = v["id"].as_str().and_then(|x| x.parse().ok()) {
                            ids.insert(id);
                        }
                    }
                    if !KEIN_BEZUG.contains(&t.as_str()) {
                        hashes(&v, if raus { &mut bezug_weg } else { &mut bezug });
                    }
                }
            }
            if ids.len() == vorher {
                break;
            }
        }
        // The prepared copy of a page follows its original.
        let kopien: Vec<(Vec<u8>, Vec<u8>)> =
            sqlx::query_as("select hash, prepared_hash from datei where prepared_hash is not null")
                .fetch_all(&mut *db)
                .await?;
        nie.extend(bezug_weg);
        let (mut mit, mut ohne) = (vec![], vec![]);
        for (h, k) in kopien {
            if h == k {
                continue;
            }
            if nie.contains(&h) || !bezug.contains(&h) {
                ohne.push(k);
            } else {
                mit.push(k);
            }
        }
        bezug.extend(mit);
        nie.extend(ohne);
        s.dateien = bezug.difference(&nie).cloned().collect();
        if s.tabellen.iter().any(|t| t == "datei") {
            let rows: Vec<(String, Vec<u8>)> = sqlx::query_as("select ctid::text, hash from datei")
                .fetch_all(&mut *db)
                .await?;
            s.weg.insert(
                "datei".into(),
                rows.into_iter()
                    .filter(|(_, h)| !s.dateien.contains(h))
                    .map(|(c, _)| c)
                    .collect(),
            );
        }
        Ok(s)
    }
}

/// Whether a row holds, anywhere, what was read from a bank statement (a record of Belegdaten, the result of its
/// reading in the log, the payload of a correction).
fn kontoauszug_darin(v: &Value) -> bool {
    match v {
        Value::Object(o) => {
            o.get("belegart")
                .is_some_and(|b| b == "kontoauszug" || b["wert"] == "kontoauszug")
                || o.values().any(kontoauszug_darin)
        }
        Value::Array(a) => a.iter().any(kontoauszug_darin),
        _ => false,
    }
}

/// The payroll ids the search starts from.
async fn lohn_ids(db: &mut PgConnection, lohn: impl Iterator<Item = &String>) -> anyhow::Result<HashSet<Uuid>> {
    let mut ids: HashSet<Uuid> = decuma_mandant::richtlinie::lohn_zeilen(db).await?.into_keys().collect();
    for t in lohn {
        let hat_id: bool = sqlx::query_scalar(
            "select exists(select 1 from information_schema.columns
               where table_schema = 'public' and table_name = $1 and column_name = 'id' and data_type = 'uuid')",
        )
        .bind(t)
        .fetch_one(&mut *db)
        .await?;
        if hat_id {
            ids.extend(
                sqlx::query_scalar::<_, Uuid>(AssertSqlSafe(format!("select id from \"{t}\"")))
                    .fetch_all(&mut *db)
                    .await?,
            );
        }
    }
    // The evidence of payroll Buchungen only (a payslip filed with a payment) and their Vorgänge;
    // a bank document is not one of them (its lines stay, its file does not).
    let mehr: Vec<Uuid> = sqlx::query_scalar(
        "with nur(id) as (
           select beleg_id from buchung_beleg group by beleg_id having bool_and(buchung_id = any($1))
         ), b(id) as (
           select id from nur where not exists (select 1 from bankumsatz u where u.beleg_id = nur.id)
           union select id from beleg where id = any($1)
         )
         select id from b
         union select vorgang_id from buchung where vorgang_id is not null
           group by vorgang_id having bool_and(id = any($1))
         union select y.vorgang_id from beleg y join b on b.id = y.id
           where y.vorgang_id is not null
             and not exists (select 1 from buchung x where x.vorgang_id = y.vorgang_id and x.id <> all($1))",
    )
    .bind(ids.iter().copied().collect::<Vec<_>>())
    .fetch_all(&mut *db)
    .await?;
    ids.extend(mehr);
    Ok(ids)
}

/// Whether a row names a payroll id anywhere, a payroll Command, or a Lohnsteuer-Anmeldung.
fn lohn_darin(v: &Value, ids: &HashSet<Uuid>) -> bool {
    match v {
        Value::String(s) => nennt_id(s, ids) || lohn_name(s),
        Value::Array(a) => a.iter().any(|x| lohn_darin(x, ids)),
        Value::Object(o) => o.iter().any(|(k, x)| {
            // A list of Meldungen (the state of a year lock) names them only; a value is about one.
            nennt_id(k, ids) || x.as_str().is_some_and(|s| s.contains("lsta-")) || lohn_darin(x, ids)
        }),
        _ => false,
    }
}

/// A payroll Command, query or Meldungsart by its name, not a word of a text; also the exports whose
/// log entry holds the file itself.
fn lohn_name(s: &str) -> bool {
    s == "lohnsteuer_anmeldung"
        || decuma_auswertung::verlauf::MIT_DATEIEN.contains(&s)
        || (s.contains('.')
            && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'.')
            && decuma_mandant::richtlinie::ist_lohn(s))
}

fn nennt_id(s: &str, ids: &HashSet<Uuid>) -> bool {
    let b = s.as_bytes();
    (0..b.len().saturating_sub(35))
        .any(|i| b[i + 8] == b'-' && Uuid::try_parse_ascii(&b[i..i + 36]).is_ok_and(|u| ids.contains(&u)))
}

/// Every SHA-256 (64 hex digits) a row names.
fn hashes(v: &Value, out: &mut BTreeSet<Vec<u8>>) {
    match v {
        Value::String(s) => out.extend(
            s.split(|c: char| !c.is_ascii_hexdigit())
                .filter(|r| r.len() == 64)
                .filter_map(|r| hex::decode(r).ok()),
        ),
        Value::Array(a) => a.iter().for_each(|x| hashes(x, out)),
        Value::Object(o) => o.values().for_each(|x| hashes(x, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What makes a row payroll: an id as value, inside a text or as a key, a Command, a Meldung;
    /// not a word of a text, nor the list of Meldungen of a year lock.
    #[test]
    fn a_row_that_names_payroll_is_recognised() {
        let id = Uuid::new_v4();
        let ids = HashSet::from([id]);
        for v in [
            json!({ "buchung_id": id }),
            json!({ "link": format!("/lohn/{id}?x") }),
            json!({ "payload": { "personen": { id.to_string(): { "stunden": 3 } } } }),
            json!({ "aktion": { "command": "payroll_run.correct" } }),
            json!({ "meldungsart": "lohnsteuer_anmeldung" }),
            json!({ "command": "datev.export", "result": { "files": [] } }),
            json!({ "meldung": "lsta-2026-01-x" }),
            json!({ "link": "/meldungen/lsta-2026-01" }),
        ] {
            assert!(lohn_darin(&v, &ids), "{v}");
        }
        for v in [
            json!({ "id": Uuid::new_v4(), "text": "Lohnprogramm, Lizenz" }),
            json!({ "rechte": { "lohn": true, "verwalten": true } }),
            json!({ "kategorie": "lohnnebenkosten", "payroll_start": null }),
            json!({ "meldungen": ["lsta-2026-01-x"] }),
        ] {
            assert!(!lohn_darin(&v, &ids), "{v}");
        }
    }
}
