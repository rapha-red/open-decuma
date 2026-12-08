//! The reservation list of ADR 0039: every rule item this release ships unverified. A rule data
//! version with `[verifikation] quelle = false` or an entry with `verifiziert = false` must be
//! listed here, with how it ships; the test fails when the set changes without this list.
//! Users never see this state (ADR 0039); it lives here, in the rule data comments and in the ADR.

use std::collections::BTreeSet;

/// (item, how it ships). `gated`: the product refuses or asks (a Prüfung, a refusal, a Rückfrage).
/// `rounding`: worst case a rounding difference within the form's tolerance; silent.
/// `suggestion`: proposes only, a person confirms every use.
/// `report`: rows of a management report; no filing value, no Bilanz or GuV position.
const VORBEHALTE: &[(&str, &str)] = &[
    (
        "abschluss-ebilanz_nachtrag_1-2025-01-01",
        "gated like the E-Bilanz it adds to: the rows of the asset Konten from the kb, those of the Abschreibung Konten 6200, 6221, 6222 from the taxonomy's row names (open question to the kb); a Konto without a row refuses the run",
    ),
    (
        "abschluss-ebilanz-2025-01-01",
        "gated: positions below the sums chosen from the taxonomy and not run against the official check; a Konto without a row refuses the run, the data file is offered only without an open question and is never said to have passed an official check",
    ),
    (
        "abschluss-ebilanz-2025-01-01/vorzeichen_kontennachweis",
        "variant chosen: the sign of the position for a Konto balance in the Kontennachweis (the sum of the balances per position equals its value, Leitfaden A.13); the value of the position is the same either way, the alternative buchfuehrung is built; ja-ebilanz-010",
    ),
    (
        "abschluss-ebilanz-2025-01-01/abschreibungsart_sofort_und_aufloesung",
        "variant chosen: an immediate write-off of a GWG and the release of a Sammelposten stand under regular in the Anlagenspiegel (the alternative misc is built); book value and profit are the same either way, one choice for the whole data set; ja-ebilanz-027",
    ),
    (
        "formulardefinition-ust2a-2026-01-01",
        "rounding: version quelle = false (rounding direction and base of computed tax, as the Voranmeldung)",
    ),
    ("formulardefinition-ust2a-2026-01-01/bemessungsgrundlage", "rounding"),
    ("formulardefinition-ust2a-2026-01-01/steuer_basis", "rounding"),
    (
        "abschluss-jahresabschluss-2026-01-01/rundung_zwoelftel",
        "rounding: the twelfths of the first year to the cent (kaufmaennisch, default) or cut; the last year takes the rest, so the plan sums to the cost; both variants run against ja-anlage-016",
    ),
    (
        "abschluss-jahresabschluss-2025-01-01/rundung_zwoelftel",
        "rounding: the twelfths of the first year to the cent (kaufmaennisch, default) or cut; the last year takes the rest, so the plan sums to the cost; both variants run against ja-anlage-016",
    ),
    (
        "abschluss-jahresabschluss-2026-01-01/rundung_viertel",
        "rounding: the quarter of the UG reserve to the cent (kaufmaennisch, default) or cut; a cent at most; both variants run against ja-abschluss-025",
    ),
    (
        "abschluss-jahresabschluss-2025-01-01/rundung_viertel",
        "rounding: the quarter of the UG reserve to the cent (kaufmaennisch, default) or cut; a cent at most; both variants run against ja-abschluss-025",
    ),
    (
        "grenze-gwg-2026-01-01/rundung_fuenftel",
        "rounding: a fifth of a Sammelposten to the cent (kaufmaennisch, default) or cut (abgeschnitten); the fifth year takes the rest, a cent at most per year; both variants run against ja-anlage-045",
    ),
    (
        "grenze-gwg-2025-01-01/rundung_fuenftel",
        "rounding: a fifth of a Sammelposten to the cent (kaufmaennisch, default) or cut (abgeschnitten); the fifth year takes the rest, a cent at most per year; both variants run against ja-anlage-045",
    ),
    (
        "grenze-kleindifferenz-2026-01-01",
        "product value: only decides when the Abgleich offers open_item.write_off_remainder; nothing is booked without a person's answer, so it never decides whether or where an amount is declared",
    ),
    (
        "bwa-standard-2026-01-01",
        "report: rows of a management report (no filing value) by the ranges documented for 2021 (SKR04, SKR03); the last row equals the GuV result",
    ),
    (
        "einkommensteuer-veranlagung-2025-01-01/kirchensteuer",
        "gated: only the plain rate; different membership of spouses is an open point of the estimate, not a form value",
    ),
    (
        "einkommensteuer-veranlagung_nachtrag_1-2026-01-01/kirchensteuer",
        "estimate only (#207): the rate of the Land of residence with the Baden-Württemberg exception; Kappung and Mindestbeträge named as assumptions, a couple is asked first",
    ),
    (
        "einkommensteuer-bescheidvergleich-2025-01-01/rundung_anrechnung_zuschlaege",
        "rounding, settled: the credited Solidaritätszuschlag and Kirchensteuer rounded up to full euro (aufgerundet), confirmed by the kb on 27.11.2026 (§ 1 Abs. 2 SolzG with § 36 Abs. 3 EStG); the loaded entry keeps its mark; est-bescheid-010",
    ),
    (
        "einkommensteuer-veranlagung_nachtrag_2-2025-01-01/kapital_rundung",
        "rounding: the cent of the tax of § 32d Abs. 1 Satz 4 EStG with Kirchensteuer cut (cent_abgeschnitten), the other variant of est-kap-010 kaufmaennisch; one cent at most",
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
        "formulardefinition-ustva-2026-01-01/kz70_folgemeldungen",
        "setting: Kennzahl 70 not repeated in later Meldungen of the year; carries no amount, never a block (owner decision 2026-11-24)",
    ),
    (
        "formulardefinition-ustva-2026-01-01/sondervorauszahlung_rundung",
        "rounding: the eleventh of Kennzahl 38 in full euros, commercial by default (owner decision 2026-11-24, kb variant B); one euro moves between February and December, never shown",
    ),
    (
        "formulardefinition-ustva-2027-01-01",
        "rounding: version quelle = false, the same reservations as 2026 (rounding direction and base of computed tax)",
    ),
    ("formulardefinition-ustva-2027-01-01/bemessungsgrundlage", "rounding"),
    ("formulardefinition-ustva-2027-01-01/steuer_basis", "rounding"),
    (
        "formulardefinition-ustva-2027-01-01/kz70_folgemeldungen",
        "setting: as 2026",
    ),
    (
        "formulardefinition-ustva-2027-01-01/sondervorauszahlung_rundung",
        "rounding: as 2026",
    ),
    (
        "verwaltung-ausschuettung-2026-01-01/kirchensteuer_rundung",
        "rounding: Kapitalertragsteuer and Kirchensteuer to the cent, kaufmaennisch (default, the BMF example) or abgeschnitten; one cent; both variants run against vw-aus-006",
    ),
    (
        "verwaltung-ausschuettung-2026-01-01/volle_euro",
        "rounding: full euros of § 44 Abs. 1 Satz 6 EStG, einbehalt_abgerundet (default) or nur_abfuehrung_abgerundet; below one euro per amount; both run against vw-aus-008",
    ),
    (
        "kategorie-ausgaben-2026-01-01",
        "suggestion: the list awaits the owner's approval (Books 4: Bewirtung, Einfuhrumsatzsteuer)",
    ),
    (
        "kategorie-dienstleistung-2026-01-01",
        "suggestion: the list awaits the owner's approval",
    ),
    (
        "steuerschluessel-standard-2026-01-01",
        "computed: NSTB_AUSLAND (Kz 45) and UST_13B_AUSGANG (Kz 60) by the Leistungsausführung, the kb's inference from the Anleitung; no tax in the Kennzahl (ADR 0039). UST_14C: a reduction after the correction enters Kz 69 of its period with a minus sign, the kb's inference from Vordruck, record type and § 168 AO (storno-und-14c.md, Minderung der Kennzahl 69; domain review 2026-11-24)",
    ),
    // The 2025 versions of the Voranmeldung sets (#193 item 1), the same reservations.
    (
        "formulardefinition-ustva-2025-01-01",
        "rounding: version quelle = false (rounding direction and base of computed tax)",
    ),
    ("formulardefinition-ustva-2025-01-01/bemessungsgrundlage", "rounding"),
    ("formulardefinition-ustva-2025-01-01/steuer_basis", "rounding"),
    (
        "formulardefinition-ustva-2025-01-01/kz70_folgemeldungen",
        "setting: Kennzahl 70 not repeated in later Meldungen of the year; carries no amount, never a block (owner decision 2026-11-24)",
    ),
    (
        "formulardefinition-ustva-2025-01-01/sondervorauszahlung_rundung",
        "rounding: the eleventh of Kennzahl 38 in full euros, commercial by default (owner decision 2026-11-24, kb variant B); one euro moves between February and December, never shown",
    ),
    (
        "kategorie-ausgaben-2025-01-01",
        "suggestion: the list awaits the owner's approval (Books 4: Bewirtung, Einfuhrumsatzsteuer)",
    ),
    (
        "kategorie-dienstleistung-2025-01-01",
        "suggestion: the list awaits the owner's approval",
    ),
    (
        "steuerschluessel-standard-2025-01-01",
        "computed: NSTB_AUSLAND (Kz 45) and UST_13B_AUSGANG (Kz 60) by the Leistungsausführung, the kb's inference from the Anleitung; no tax in the Kennzahl (ADR 0039). UST_14C: a reduction after the correction enters Kz 69 of its period with a minus sign, the kb's inference from Vordruck, record type and § 168 AO (storno-und-14c.md, Minderung der Kennzahl 69; domain review 2026-11-24)",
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
