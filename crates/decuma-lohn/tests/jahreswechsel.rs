//! The dry run of the yearly update (#133 acceptance criterion): on a synthetic second version of
//! the PAP 2026 it lists exactly the stored cases that change. The synthetic version lifts the
//! Freigrenze of the Solidaritätszuschlag above every income; the cases that change are, by the
//! catalog's own expected values, those with a Solidaritätszuschlag.

use decuma_lohn::{jahreswechsel, lohnsteuer, pap2026};
use rust_decimal::Decimal;

#[test]
fn dry_run_lists_exactly_the_changed_cases() {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let saetze: Vec<&serde_json::Value> = alle
        .iter()
        .filter(|v| v.0 == decuma_regelwerk::Art::Lohn && chrono::Datelike::year(&v.2) == 2026)
        .map(|v| &v.3)
        .collect();
    let w = decuma_lohn::werte::Werte::aus(2026, &saetze).unwrap();
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/cases/katalog-lohn/lohnsteuer-laufend.toml"
    ))
    .unwrap();
    let katalog: toml::Value = toml::from_str(&text).unwrap();
    let ganz = [
        "af", "AJAHR", "ALTER1", "ALV", "KRV", "LZZ", "PKV", "PVS", "PVZ", "R", "STKL", "VJAHR", "ZMVB",
    ];
    let mut cases = vec![];
    let mut mit_soli = vec![];
    for f in katalog["fall"].as_array().unwrap() {
        let Some(pap) = f["gegeben"].get("pap") else { continue };
        let mut json = serde_json::to_value(pap).unwrap();
        for (k, v) in json.as_object_mut().unwrap().iter_mut() {
            if !ganz.contains(&k.as_str())
                && let Some(i) = v.as_i64()
            {
                *v = serde_json::Value::String(i.to_string());
            }
        }
        let id = f["id"].as_str().unwrap().to_string();
        let soli = |k: &str| {
            f["erwartet"]
                .get(k)
                .and_then(|x| x.as_str())
                .is_some_and(|x| x.parse::<Decimal>().unwrap() > Decimal::ZERO)
        };
        if soli("solidaritaetszuschlag") || soli("solidaritaetszuschlag_sonstiger_bezug") {
            mit_soli.push(id.clone());
        }
        cases.push((id, serde_json::from_value::<pap2026::Eingabe>(json).unwrap()));
    }
    assert!(cases.len() > 40 && !mit_soli.is_empty(), "{}", cases.len());

    let jw = lohnsteuer::jahreswerte(&w).unwrap();
    let neu = pap2026::Jahreswerte {
        SOLZFREI: Decimal::from(1_000_000_000),
        ..jw.clone()
    };
    let changes = jahreswechsel::dry_run(
        &cases,
        |e| Ok::<_, ()>(pap2026::berechnen(e, &jw)),
        |e| Ok(pap2026::berechnen(e, &neu)),
    );
    let mut geaendert: Vec<String> = changes.iter().map(|c| c.case.clone()).collect();
    geaendert.dedup();
    assert_eq!(geaendert, mit_soli);
    assert!(
        changes.iter().all(|c| c.output.starts_with("SOLZ") && c.new.is_zero()),
        "{changes:?}"
    );
    // The same version twice changes nothing.
    assert!(
        jahreswechsel::dry_run(
            &cases,
            |e| Ok::<_, ()>(pap2026::berechnen(e, &jw)),
            |e| Ok(pap2026::berechnen(e, &jw))
        )
        .is_empty()
    );
}
