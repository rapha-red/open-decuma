//! The Formulardefinition USt-VA 2026 as embedded: its schema and sources (the Regelwerk check)
//! and the generated list of unsupported lines. Its values per Kennzahl are proven by the case
//! files in `tests/cases/ustva` (ADR 0038).

use std::collections::BTreeSet;

use decuma_buchhaltung::regeln::SchluesselRegel;
use decuma_meldung::formular::Definition;
use decuma_regelwerk::Art;

fn definition() -> Definition {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let (_, kennung, ab, inhalt) = alle
        .into_iter()
        .filter(|v| v.0 == Art::Formulardefinition && v.1 == "ustva")
        .max_by_key(|v| v.2)
        .unwrap();
    Definition::aus_eintraegen(&kennung, ab, inhalt.as_array().unwrap()).unwrap()
}

fn schluessel() -> Vec<SchluesselRegel> {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let (_, _, _, inhalt) = alle
        .into_iter()
        .filter(|v| v.0 == Art::Steuerschluessel)
        .max_by_key(|v| v.2)
        .unwrap();
    serde_json::from_value(inhalt).unwrap()
}

/// Every field names its Fundstelle and resolves to Steuerschlüssel that exist; every Kennzahl
/// of the form is a field or listed with its reason; the file passes the Regelwerk check.
#[test]
fn every_kennzahl_has_a_source_and_every_form_line_is_covered_or_listed() {
    assert_eq!(
        decuma_regelwerk::pruefen(&decuma_regelwerk::eingebaut()),
        Vec::<String>::new()
    );
    let d = definition();
    let keys: BTreeSet<String> = schluessel().into_iter().map(|s| s.schluessel).collect();
    for f in &d.felder {
        assert!(!f.fundstelle.trim().is_empty(), "{} without Fundstelle", f.schluessel);
        for a in &f.auswahl {
            for k in &a.schluessel {
                assert!(keys.contains(k), "{}: unknown key {k}", f.schluessel);
            }
        }
    }
    let felder: BTreeSet<&str> = d.felder.iter().filter_map(|f| f.kennzahl.as_deref()).collect();
    for k in &d.vordruck.kennzahlen {
        // A Nachtrag may add the field of a Kennzahl its version listed with a reason (versions never change in
        // place, ADR 0016); the field then supersedes the reason (Definition::nicht_unterstuetzt).
        assert!(
            felder.contains(k.kennzahl.as_str()) || k.grund.is_some(),
            "Kennzahl {}: a field or a reason",
            k.kennzahl
        );
    }
    let vordruck: BTreeSet<&str> = d.vordruck.kennzahlen.iter().map(|k| k.kennzahl.as_str()).collect();
    assert!(felder.is_subset(&vordruck), "no Kennzahl outside the form");
    // The generated list of unsupported lines, readable in the repository.
    let liste: String = d
        .nicht_unterstuetzt()
        .iter()
        .map(|k| {
            format!(
                "| {} | {} | {} |\n",
                k.kennzahl,
                k.zeilen,
                k.grund.as_deref().unwrap_or("")
            )
        })
        .collect();
    let text = format!(
        "# Umsatzsteuer-Voranmeldung 2026: lines not supported\n\nGenerated from `regelwerk/formulardefinition-ustva-2026-01-01.toml` by `crates/decuma-meldung/tests/ustva2026.rs` (UPDATE_SNAPSHOTS=1 rewrites it). A Meldung with Buchungen for these lines cannot be computed by the product.\n\n| Kennzahl | Zeile | Reason |\n|---|---|---|\n{liste}"
    );
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/ustva-2026-nicht-unterstuetzt.md"
    );
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(path, &text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(path).unwrap_or_default(),
        text,
        "UPDATE_SNAPSHOTS=1 rewrites it"
    );
}
