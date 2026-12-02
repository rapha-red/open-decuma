//! The coverage matrix: every rule-data item and the cases covering it, written to
//! `docs/testing/coverage.md`. An item without a case fails unless the allowlist
//! (`tests/cases/abdeckung-ausnahmen.toml`) names it with a reason.

use std::collections::{BTreeMap, BTreeSet};

use decuma_regelwerk::Art;
use serde::Deserialize;

use crate::regeln::Regeln;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ausnahmen {
    #[serde(default)]
    ausnahme: Vec<Ausnahme>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ausnahme {
    item: String,
    grund: String,
}

/// Every item with its description, in the order of the rule data.
pub fn items(r: &Regeln) -> Vec<(String, String)> {
    let mut out = vec![];
    for s in &r.schluessel {
        out.push((format!("steuerschluessel.{}", s.schluessel), s.bezeichnung.clone()));
        if s.eigene_steuer() {
            out.push((
                format!("steuerschluessel.{}@ist", s.schluessel),
                "under Istversteuerung, due at payment".into(),
            ));
        }
        if s.vorsteuer() && s.steuer_schuldet.as_deref() == Some("empfaenger") {
            out.push((
                format!("steuerschluessel.{}@ohne_vorsteuerabzug", s.schluessel),
                "tax owed, Vorsteuer not deductible".into(),
            ));
        }
    }
    out.push((
        "format.ustva-werte".into(),
        "record of the Voranmeldung: field formats and element order (level-1 check)".into(),
    ));
    for p in &r.def.parameter {
        out.push((format!("parameter.{}", p.schluessel), p.wert.clone()));
    }
    for f in &r.def.felder {
        let kz = f.kennzahl.as_deref().map_or(String::new(), |k| format!("Kz {k}, "));
        out.push((
            format!("feld.{}", f.schluessel),
            format!("{kz}Zeile {}: {}", f.zeile, f.label),
        ));
    }
    for k in r.def.nicht_unterstuetzt() {
        out.push((
            format!("vordruck.{}", k.kennzahl),
            format!("Zeile {}: {}", k.zeilen, k.grund.as_deref().unwrap_or_default()),
        ));
    }
    for p in &r.def.pruefungen {
        out.push((format!("pruefung.{}", p.schluessel), p.code.clone()));
    }
    for (art, kennung, v) in &r.roh {
        let prefix = match (art, kennung.as_str()) {
            (Art::Frist, "umsatzsteuer_voranmeldung") => "frist",
            (Art::Frist, "feiertage") => "feiertage",
            (Art::Grenze, k) => &format!("grenze.{k}"),
            // The labels of the E-Bilanz positions decide nothing (decuma-erklaerung test
            // every_position_has_a_label proves one per position).
            (Art::Abschluss, "ebilanz_bezeichnung") => continue,
            (Art::Abschluss, k) => &format!("abschluss.{k}"),
            _ => continue,
        };
        for e in v.as_array().into_iter().flatten() {
            let s = e["schluessel"].as_str().unwrap_or_default();
            let text = e["norm"].as_str().or(e["name"].as_str()).unwrap_or_default();
            // A rule set with a version per year (abschluss ertragsteuern) lists each item once.
            if out.iter().any(|(i, _)| *i == format!("{prefix}.{s}")) {
                continue;
            }
            out.push((format!("{prefix}.{s}"), text.to_string()));
        }
    }
    // Payroll: every value, open point and parameter of the catalog's year (2026).
    for e in r.lohn.eintraege.values() {
        out.push((format!("lohn.{}", e.schluessel), e.norm.clone().unwrap_or_default()));
    }
    out
}

pub fn matrix(r: &Regeln, gedeckt: &BTreeMap<String, Vec<String>>) -> (String, Vec<String>) {
    let mut fehler = vec![];
    let pfad = crate::wurzel().join("tests/cases/abdeckung-ausnahmen.toml");
    let ausnahmen: Ausnahmen = toml::from_str(&std::fs::read_to_string(&pfad).unwrap_or_default())
        .unwrap_or_else(|e| panic!("{}: {e}", pfad.display()));
    let mut erlaubt: BTreeMap<&str, &str> = ausnahmen
        .ausnahme
        .iter()
        .map(|a| (a.item.as_str(), a.grund.as_str()))
        .collect();
    // A line of the form without a rule: no Steuerschlüssel leads to it, so the capture refuses
    // such a turnover (case ustva.nicht_unterstuetzt.unbekannter_schluessel); listed with the
    // reason of the Formulardefinition.
    let unterstuetzt_nicht: Vec<String> = r
        .def
        .nicht_unterstuetzt()
        .iter()
        .map(|k| format!("vordruck.{}", k.kennzahl))
        .collect();
    for i in &unterstuetzt_nicht {
        erlaubt.insert(
            i,
            "no rule yet: refused, not omitted (no key leads to it; https://decuma.de/en/docs/reference/coverage)",
        );
    }
    let items = items(r);
    let namen: BTreeSet<&str> = items.iter().map(|(i, _)| i.as_str()).collect();
    let mut tabelle = String::new();
    let mut abgedeckt = 0;
    for (item, text) in &items {
        let faelle = gedeckt.get(item).map(|v| v.join(", ")).unwrap_or_default();
        let spalte = match (faelle.is_empty(), erlaubt.get(item.as_str())) {
            (false, None) => {
                abgedeckt += 1;
                faelle
            }
            (true, Some(g)) => format!("allowlist: {g}"),
            (true, None) => {
                fehler.push(format!("{item} has no case"));
                "**none**".into()
            }
            (false, Some(_)) => {
                fehler.push(format!("{item} is covered now; remove it from the allowlist"));
                faelle
            }
        };
        tabelle.push_str(&format!("| `{item}` | {} | {spalte} |\n", text.replace('|', "/")));
    }
    for a in erlaubt.keys().filter(|a| !namen.contains(*a)) {
        fehler.push(format!("allowlist names {a}, which is no item"));
    }
    for i in gedeckt.keys().filter(|i| !namen.contains(i.as_str())) {
        fehler.push(format!("a case declares {i}, which is no item"));
    }
    let zeile = format!(
        "coverage: {abgedeckt}/{} items, allowlist {}, no rule yet {}",
        items.len(),
        erlaubt.len() - unterstuetzt_nicht.len(),
        unterstuetzt_nicht.len()
    );
    let text = format!(
        "# Coverage of the rule data by domain cases\n\nGenerated by `cargo test -p decuma-meldung --test cases` (`UPDATE_SNAPSHOTS=1` rewrites it) from the rule data in `regelwerk/` and the case files in `tests/cases/`. Every item needs a case or an entry with a reason in `tests/cases/abdeckung-ausnahmen.toml`; see `https://decuma.de/en/docs/developers/verification`.\n\n{zeile}\n\n| Item | Rule data | Cases |\n|---|---|---|\n{tabelle}"
    );
    let doc = crate::wurzel().join("docs/testing/coverage.md");
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::create_dir_all(doc.parent().unwrap()).unwrap();
        std::fs::write(&doc, &text).unwrap();
    }
    if std::fs::read_to_string(&doc).unwrap_or_default() != text {
        fehler.push("docs/testing/coverage.md is stale (UPDATE_SNAPSHOTS=1 rewrites it)".into());
    }
    (zeile, fehler)
}
