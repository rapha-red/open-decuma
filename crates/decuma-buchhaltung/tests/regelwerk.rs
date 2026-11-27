//! The rule data of Books 1 as embedded in the binary: every Konto, Steuerschlüssel and Kategorie
//! has a source (the Regelwerk check), parses into its schema, and every reference resolves.

use std::collections::BTreeSet;

use decuma_buchhaltung::regeln::{KategorieRegel, KontoRegel, SchluesselRegel};
use decuma_regelwerk::Art;

fn eintraege<T: serde::de::DeserializeOwned>(art: Art, kennung: Option<&str>) -> Vec<T> {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let liste = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    // Every rule set of the art (Kategorien live in several, Books 4), or the one named as read:
    // with its Nachträge applied in the order of n.
    let inhalt: Vec<serde_json::Value> = match kennung {
        None => alle.iter().filter(|v| v.0 == art).flat_map(|v| liste(&v.3)).collect(),
        Some(k) => {
            let mut n: Vec<_> = alle
                .iter()
                .filter(|v| v.0 == art)
                .filter_map(|v| {
                    let r = v.1.strip_prefix(k)?.strip_prefix(decuma_regelwerk::NACHTRAG)?;
                    Some((r.parse::<u32>().ok()?, liste(&v.3)))
                })
                .collect();
            n.sort_by_key(|x| x.0);
            let basis = alle
                .iter()
                .filter(|v| v.0 == art && v.1 == k)
                .flat_map(|v| liste(&v.3))
                .collect();
            n.into_iter()
                .fold(basis, |b, (_, e)| decuma_regelwerk::nachtrag_anwenden(b, e))
        }
    };
    assert!(!inhalt.is_empty(), "a version of the art");
    serde_json::from_value(serde_json::Value::Array(inhalt)).expect("entries parse into their schema")
}

/// Another Kontenrahmen (SKR03): every Konto names its SKR04 counterpart, which exists and stands
/// in the same position (kb jahresabschluss/gliederung-bilanz-und-guv.md, Probe in SKR03 numbers);
/// the roles of SKR04 are complete and each names one Konto.
#[test]
fn skr03_konten_resolve_to_skr04_counterparts_of_the_same_position() {
    let skr04: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, Some("skr04"));
    let skr03: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, Some("skr03"));
    let rollen: BTreeSet<&str> = skr04.iter().filter_map(|k| k.rolle.as_deref()).collect();
    assert_eq!(
        rollen,
        BTreeSet::from([
            "bank",
            "forderungen",
            "gesellschafter",
            "kasse",
            "privateinlage",
            "verbindlichkeiten"
        ])
    );
    for k in &skr03 {
        let g = skr04
            .iter()
            .find(|g| Some(&g.nummer) == k.skr04.as_ref())
            .unwrap_or_else(|| panic!("{}: SKR04 counterpart", k.nummer));
        assert_eq!(
            (
                &k.position,
                &k.position_gegenseite,
                &k.rolle,
                &k.steuerschluessel,
                &k.seitenwechsel
            ),
            (
                &g.position,
                &g.position_gegenseite,
                &g.rolle,
                &g.steuerschluessel,
                &g.seitenwechsel
            ),
            "{} / {}",
            k.nummer,
            g.nummer
        );
        assert_eq!(k.nummer[..1].parse::<u8>().unwrap(), k.klasse, "{}", k.nummer);
    }
    assert!(skr04.iter().all(|k| k.skr04.is_none()));
    // The Kapitalrücklage and the Nachschusskapital one to one (kb koerperschaftsteuer-erklaerung.md,
    // "Konten der Zeile 95"), so that the Nachschusskapital of SKR03 stays one when read as SKR04.
    let gegen = |n: &str| skr03.iter().find(|k| k.nummer == n).and_then(|k| k.skr04.clone());
    assert_eq!(
        ["0840", "0841", "0842", "0843", "0844", "0845"].map(gegen),
        ["2920", "2925", "2926", "2927", "2928", "2929"].map(|n| Some(n.to_string()))
    );
    // A side is decided per claim or netted only where the Konto has a second position.
    for k in skr04.iter().chain(&skr03) {
        if let Some(w) = &k.seitenwechsel {
            assert!(
                ["je_posten", "je_bankkonto", "je_gesellschafter", "saldiert_finanzamt"].contains(&w.as_str()),
                "{}: {w}",
                k.nummer
            );
            assert!(
                k.position_gegenseite.is_some(),
                "{}: seitenwechsel without a second position",
                k.nummer
            );
        }
    }
}

/// Every Konto a Steuerschlüssel, a Kategorie or a role names in SKR04 has its SKR03 counterpart
/// (kb accounting/konten-je-funktion-skr03-skr04.md, Konten je Funktion), so no treatment of the
/// rule data is refused for a Betrieb on SKR03.
#[test]
fn every_konto_of_a_key_kategorie_or_role_has_its_skr03_counterpart() {
    let skr04: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, Some("skr04"));
    let skr03: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, Some("skr03"));
    let schluessel: Vec<SchluesselRegel> = eintraege(Art::Steuerschluessel, None);
    let kategorien: Vec<KategorieRegel> = eintraege(Art::Kategorie, None);
    let mut noetig: BTreeSet<String> = skr04
        .iter()
        .filter(|k| k.rolle.is_some())
        .map(|k| k.nummer.clone())
        .collect();
    for s in &schluessel {
        noetig.extend([&s.konto_steuer, &s.konto_vorsteuer].into_iter().flatten().cloned());
    }
    noetig.extend(kategorien.iter().map(|k| k.konto.clone()));
    // Konten the code names in SKR04: Skonto, Forderungsausfall and its reversal, Kassendifferenz,
    // Bewirtung (verdict 12 of decuma-plugin e1384eb, case ja-bilanz-024).
    noetig.extend(
        [
            "4730", "4731", "4736", "5731", "5736", "6930", "6931", "6936", "4925", "4830", "6643", "6644",
            // Anzahlungen (kb konten-je-funktion-skr03-skr04.md, Gruppe Anzahlung).
            "3250", "1180", "0170", "0705", "0720", "0780", "0795", "1300",
        ]
        .map(String::from),
    );
    let fehlt: Vec<_> = noetig
        .iter()
        .filter(|n| !skr03.iter().any(|k| k.skr04.as_deref() == Some(n.as_str())))
        .collect();
    assert!(fehlt.is_empty(), "SKR04 Konten without an SKR03 counterpart: {fehlt:?}");
}

#[test]
fn every_konto_key_and_kategorie_has_a_source_and_resolves() {
    assert_eq!(
        decuma_regelwerk::pruefen(&decuma_regelwerk::eingebaut()),
        Vec::<String>::new(),
        "every file and entry names its source"
    );
    let konten: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, Some("skr04"));
    let schluessel: Vec<SchluesselRegel> = eintraege(Art::Steuerschluessel, None);
    let kategorien: Vec<KategorieRegel> = eintraege(Art::Kategorie, None);
    let nummern: BTreeSet<&str> = konten.iter().map(|k| k.nummer.as_str()).collect();
    let keys: BTreeSet<&str> = schluessel.iter().map(|s| s.schluessel.as_str()).collect();
    for k in &konten {
        assert_eq!(k.nummer.len(), 4, "{}", k.nummer);
        assert_eq!(k.nummer[..1].parse::<u8>().unwrap(), k.klasse, "{}", k.nummer);
        assert!(
            k.steuerschluessel.as_deref().is_none_or(|s| keys.contains(s)),
            "{}",
            k.nummer
        );
    }
    for s in &schluessel {
        for konto in [&s.konto_steuer, &s.konto_vorsteuer].into_iter().flatten() {
            assert!(nummern.contains(konto.as_str()), "{}: {konto}", s.schluessel);
        }
        let steuer = s.konto_steuer.is_some() || s.konto_vorsteuer.is_some();
        // § 14c UStG: the line is the tax itself, posted without a rate in the period of the invoice.
        assert_eq!(
            steuer,
            s.satz.is_some() || s.meldezeitraum == "rechnung",
            "{}: a rate exactly where tax is posted",
            s.schluessel
        );
        assert!(
            ["ausgang", "eingang"].contains(&s.richtung.as_str()),
            "{}",
            s.schluessel
        );
        assert!(
            [
                "leistung",
                "leistung_und_rechnung",
                "rechnung",
                "rechnung_spaetestens_folgemonat",
                "keine",
                "offen"
            ]
            .contains(&s.meldezeitraum.as_str()),
            "{}: a rule regeln::meldedatum knows",
            s.schluessel
        );
        // §§ 14, 14a UStG: an Eigenbeleg allows no Vorsteuer from an invoice; § 13b tax is
        // deductible without one (kb buchfuehrung/eigenbeleg.md).
        if s.eigenbeleg_zulaessig && s.konto_vorsteuer.is_some() {
            assert_eq!(s.steuer_schuldet.as_deref(), Some("empfaenger"), "{}", s.schluessel);
        }
    }
    for k in &kategorien {
        assert!(nummern.contains(k.konto.as_str()), "{}: {}", k.schluessel, k.konto);
        for (key, konto) in &k.konto_je_schluessel {
            assert!(
                k.steuerschluessel.values().any(|v| v == key),
                "{}: key {key}",
                k.schluessel
            );
            assert!(nummern.contains(konto.as_str()), "{}: {konto}", k.schluessel);
        }
        assert!(!k.kb.is_empty(), "{} names its knowledge", k.schluessel);
        for (satz, key) in &k.steuerschluessel {
            let s = schluessel.iter().find(|s| &s.schluessel == key).expect(key);
            let richtung = if k.richtung == "ausgabe" { "eingang" } else { "ausgang" };
            assert_eq!(s.richtung, richtung, "{}: {key}", k.schluessel);
            assert_eq!(
                decuma_buchhaltung::regeln::satz_text(s.satz),
                *satz,
                "{}: the rate of {key}",
                k.schluessel
            );
        }
    }
}

/// The engine's copy of the Nachtrag rule reads as the build's check does (Books 7).
#[test]
fn nachtrag_rule_of_the_engine_is_the_checks() {
    let basis = vec![
        serde_json::json!({ "schluessel": "a", "liste": ["x"] }),
        serde_json::json!({ "schluessel": "c" }),
    ];
    let n = vec![
        serde_json::json!({ "schluessel": "b", "vor": "c" }),
        serde_json::json!({ "schluessel": "a.mehr", "ergaenzt": "a", "liste": ["y"] }),
        serde_json::json!({ "schluessel": "c" }),
    ];
    assert_eq!(
        decuma_buchhaltung::regeln::nachtrag_anwenden(basis.clone(), n.clone()),
        decuma_regelwerk::nachtrag_anwenden(basis, n)
    );
}
