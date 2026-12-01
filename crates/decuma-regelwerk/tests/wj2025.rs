//! WJ 2025 (#193): the rule sets that start in 2026 and that a 2025 year-end reads carry a 2025
//! version with the same content (kb jahresabschluss/bestandteile-und-fristen.md, "Wirtschaftsjahr
//! 2025"); a Nachtrag added to the 2026 version without its 2025 twin would let the years drift.

#[test]
fn every_2026_part_of_the_year_end_sets_has_its_2025_twin() {
    let namen: Vec<String> = decuma_regelwerk::eingebaut()
        .into_iter()
        .filter_map(|d| {
            std::path::Path::new(&d.name)
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
        })
        .collect();
    let saetze = [
        "gliederung-hgb",
        "abschluss-jahresabschluss",
        "abschluss-anlagearten",
        "kontenrahmen-skr03",
        "kontenrahmen-skr04",
        "grenze-gwg",
        // A 2025 Voranmeldung and the Belege of 2025 (#193 item 1).
        "steuerschluessel-standard",
        "formulardefinition-ustva",
        "kategorie-dienstleistung",
        "kategorie-ausgaben",
    ];
    let fehlt: Vec<&String> = namen
        .iter()
        .filter(|n| n.ends_with("-2026-01-01.toml") && saetze.iter().any(|s| n.starts_with(s)))
        .filter(|n| !namen.contains(&n.replace("-2026-01-01", "-2025-01-01")))
        // Kennzahl 65 for an advance received as a Kleinunternehmer has its source for 2026 only (Anleitung USt 1 E
        // 2026 zu Zeile 46); a 2025 Voranmeldung with such Nachsteuer is held by the check `nachsteuer`.
        .filter(|n| n.as_str() != "formulardefinition-ustva_nachtrag_2-2026-01-01.toml")
        .collect();
    assert!(fehlt.is_empty(), "no 2025 version of {fehlt:?}");
}
