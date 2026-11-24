//! The reservation list of ADR 0039: every rule item this release ships unverified. A rule data
//! version with `[verifikation] quelle = false` or an entry with `verifiziert = false` must be
//! listed here, with how it ships; the test fails when the set changes without this list.
//! Users never see this state (ADR 0039); it lives here, in the rule data comments and in the ADR.
//!
//! Unsettled items that live in code (not checked by this test, listed for the audits):
//! - `decuma-einkommensteuer` veranlagung.rs: the ceiling of the sonstige Vorsorge for a person
//!   without wages (1.900 or 2.800 Euro) is asked (Rückfrage `vorsorge_zuschuss_frage`) when the
//!   answer changes the deduction; without an answer the estimate uses 1.900 Euro and is withheld.
//! - `decuma-einkommensteuer` veranlagung.rs: the § 35a EStG Ermäßigung of the household split
//!   between spouses under Einzelveranlagung in proportion to their shares (audit a077403).

use std::collections::BTreeSet;

/// (item, how it ships). `gated`: the product refuses or asks (a Prüfung, a refusal, a Rückfrage).
/// `rounding`: worst case a rounding difference within the form's tolerance; silent.
/// `suggestion`: proposes only, a person confirms every use.
const VORBEHALTE: &[(&str, &str)] = &[
    (
        "einkommensteuer-veranlagung-2025-01-01/kirchensteuer",
        "gated: only the plain rate; different membership of spouses is an open point of the estimate, not a form value",
    ),
    (
        "einkommensteuer-veranlagung-2025-01-01/rundung",
        "rounding: configured variants of the case catalog (centgenau), at most one euro per amount",
    ),
    (
        "einkommensteuer-veranlagung-2026-01-01/rundung",
        "rounding: configured variants of the case catalog (centgenau), at most one euro per amount",
    ),
    (
        "einkommensteuer-veranlagung-2025-01-01/zumutbare_belastung_rundung",
        "rounding: down to full euro (owner decision 2026-11-24, official calculator)",
    ),
    (
        "formulardefinition-ustva-2026-01-01",
        "rounding: version quelle = false (rounding direction and base of computed tax)",
    ),
    ("formulardefinition-ustva-2026-01-01/bemessungsgrundlage", "rounding"),
    ("formulardefinition-ustva-2026-01-01/steuer_basis", "rounding"),
    (
        "kategorie-dienstleistung-2026-01-01",
        "suggestion: the list awaits the owner's approval",
    ),
    (
        "steuerschluessel-standard-2026-01-01",
        "gated: NSTB_AUSLAND and UST_13B_AUSGANG have meldezeitraum offen, Prüfung zeitraum_offen",
    ),
];

#[test]
fn every_unverified_rule_item_is_on_the_reservation_list() {
    let mut gefunden = BTreeSet::new();
    for d in decuma_regelwerk::eingebaut() {
        let v: toml::Table = d.text.parse().unwrap();
        let datei = std::path::Path::new(&d.name)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_string();
        if v.get("verifikation")
            .and_then(|x| x.get("quelle"))
            .and_then(toml::Value::as_bool)
            == Some(false)
        {
            gefunden.insert(datei.clone());
        }
        for e in v.get("eintrag").and_then(toml::Value::as_array).into_iter().flatten() {
            if e.get("verifiziert").and_then(toml::Value::as_bool) == Some(false) {
                gefunden.insert(format!("{datei}/{}", e["schluessel"].as_str().unwrap()));
            }
        }
    }
    let liste: BTreeSet<String> = VORBEHALTE.iter().map(|(k, _)| k.to_string()).collect();
    assert_eq!(gefunden, liste, "update VORBEHALTE (ADR 0039) with how each item ships");
}
