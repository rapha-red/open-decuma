//! The case catalog of the Belegabruf (`tests/cases/einkommensteuer/vast-lstb.toml`) against the
//! rule data `einkommensteuer vast_lstb` and `decuma_privat::abruf`. No database.
//! Summary: `oracle cases: vast_lstb N, P pass`.

use std::collections::BTreeMap;
use std::path::Path;

use decuma_privat::abruf::{Regel, je_angabe, lesen};

fn datei(p: &str) -> toml::Table {
    let w = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(p);
    std::fs::read_to_string(w).unwrap().parse().unwrap()
}

/// A decoded Beleg in the shape of the schema VaSt_LStB-202501, inside a wrapper.
fn beleg(klassen: &[String], felder: &toml::Table, idnr: &str) -> String {
    let elstam: String = klassen
        .iter()
        .map(|k| {
            format!("<ELStAM><GueltigAb>0101</GueltigAb><Steuerklasse><Klasse>{k}</Klasse></Steuerklasse></ELStAM>")
        })
        .collect();
    let grund: String = felder
        .iter()
        .map(|(k, v)| format!("<{k}>{}</{k}>", v.as_str().unwrap()))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><Daten><v:VaSt_LStB xmlns:v="http://finkonsens.de/elster/elstervast/vastlstb/v202501" version="202501"><v:ArbGName>Muster GmbH</v:ArbGName><Allgemein><IdNr>{idnr}</IdNr></Allgemein><Dauer><Jahr>2025</Jahr><Anfang>0101</Anfang><Ende>3112</Ende></Dauer><Besteuerungsmerkmal>{elstam}</Besteuerungsmerkmal><Besteuerungsgrund>{grund}</Besteuerungsgrund></v:VaSt_LStB></Daten>"#
    )
}

#[test]
fn vast_lstb_cases() {
    let regeln: Vec<Regel> = datei("regelwerk/einkommensteuer-vast_lstb-2025-01-01.toml")["eintrag"]
        .clone()
        .try_into()
        .unwrap();
    let faelle = datei("tests/cases/einkommensteuer/vast-lstb.toml")["fall"]
        .as_array()
        .unwrap()
        .clone();
    let idnr = format!("{}{}", "0".repeat(10), 9);
    let mut fehler = vec![];
    for f in &faelle {
        let id = f["id"].as_str().unwrap();
        let g = &f["gegeben"];
        let klassen: Vec<String> = g["klassen"].clone().try_into().unwrap();
        let b = lesen(&beleg(&klassen, g["felder"].as_table().unwrap(), &idnr), &regeln).unwrap();
        assert_eq!(
            (b.belegart.as_str(), b.schemaversion.as_str()),
            ("VaSt_LStB", "202501"),
            "{id}"
        );
        assert_eq!(b.aussteller.as_deref(), Some("Muster GmbH"), "{id}");
        assert_eq!(b.idnr.as_deref(), Some(idnr.as_str()), "{id}");
        let e = &f["erwartet"];
        let soll: BTreeMap<String, String> = e["werte"].clone().try_into().unwrap();
        let ist: BTreeMap<String, String> = b.werte.iter().map(|w| (w.field.clone(), w.value.clone())).collect();
        let angabe: BTreeMap<String, String> = e["angabe"].clone().try_into().unwrap();
        let nur: Vec<String> = e
            .get("nur_angezeigt")
            .map(|v| v.clone().try_into().unwrap())
            .unwrap_or_default();
        let ohne: Vec<String> = b
            .werte
            .iter()
            .filter(|w| w.input_field.is_none())
            .map(|w| w.field.clone())
            .collect();
        if ist != soll || je_angabe(&b.werte, None) != angabe || ohne != nur {
            fehler.push(format!("{id}: {ist:?} / {:?} / {ohne:?}", je_angabe(&b.werte, None)));
        }
        // Every placed value has Anlage and Zeile.
        assert!(b.werte.iter().all(|w| !w.form.is_empty() && w.line > 0), "{id}");
    }
    println!(
        "oracle cases: vast_lstb {}, {} pass",
        faelle.len(),
        faelle.len() - fehler.len()
    );
    assert!(fehler.is_empty(), "{fehler:#?}");
}
