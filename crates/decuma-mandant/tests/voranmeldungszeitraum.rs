//! Runs the case files of tests/cases/voranmeldungszeitraum/ against the rule (no database).

use chrono::NaiveDate;
use decuma_core::Betrag;
use decuma_mandant::mandant::Voranmeldungszeitraum;
use decuma_mandant::voranmeldungszeitraum::{abweichung, vorschlag};

fn faelle(datei: &str) -> Vec<toml::Value> {
    let pfad = format!(
        "{}/../../tests/cases/voranmeldungszeitraum/{datei}",
        env!("CARGO_MANIFEST_DIR")
    );
    let t: toml::Table = toml::from_str(&std::fs::read_to_string(pfad).unwrap()).unwrap();
    t["fall"].as_array().unwrap().clone()
}

fn datum(f: &toml::Value, k: &str) -> Option<NaiveDate> {
    f.get(k).map(|v| v.as_str().unwrap().parse().unwrap())
}

fn betrag(f: &toml::Value, k: &str) -> Option<Betrag> {
    f.get(k).map(|v| v.as_str().unwrap().parse().unwrap())
}

/// The end of the suspension as the shipped rule data state it (`verwaltung gruendung`).
fn aussetzung_bis() -> i32 {
    let pfad = format!(
        "{}/../../regelwerk/verwaltung-gruendung-2026-01-01.toml",
        env!("CARGO_MANIFEST_DIR")
    );
    let t: toml::Table = toml::from_str(&std::fs::read_to_string(pfad).unwrap()).unwrap();
    t["eintrag"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["schluessel"].as_str() == Some("neugruender_aussetzung_bis"))
        .and_then(|e| e["wert"].as_str()?.parse().ok())
        .expect("neugruender_aussetzung_bis in the rule data")
}

fn vaz(s: &str) -> Voranmeldungszeitraum {
    serde_json::from_value(serde_json::json!(s)).unwrap()
}

#[test]
fn vorschlag_per_case_file() {
    for f in faelle("vorschlag.toml") {
        let name = f["name"].as_str().unwrap();
        let (v, en, de) = vorschlag(
            f["jahr"].as_integer().unwrap() as i32,
            datum(&f, "beginn"),
            betrag(&f, "steuer").unwrap(),
            f.get("aussetzung_bis")
                .map_or_else(aussetzung_bis, |v| v.as_integer().unwrap() as i32),
        );
        assert_eq!(v, vaz(f["erwartet"].as_str().unwrap()), "{name}");
        let hinweis = f
            .get("hinweis_befreiung")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false);
        assert_eq!(de.contains("befreien"), hinweis, "{name}: {de}");
        assert!(
            de.contains("§ 18 Abs. 2") && en.contains("§ 18 Abs. 2"),
            "{name}: the reason names the rule"
        );
    }
}

#[test]
fn abweichung_per_case_file() {
    for f in faelle("abweichung.toml") {
        let name = f["name"].as_str().unwrap();
        let r = abweichung(
            f["jahr"].as_integer().unwrap() as i32,
            vaz(f["angegeben"].as_str().unwrap()),
            datum(&f, "beginn"),
            betrag(&f, "steuer_vorjahr"),
            aussetzung_bis(),
        );
        assert_eq!(r.is_some(), f["rueckfrage"].as_bool().unwrap(), "{name}");
    }
}
