//! The rule data of Books 1 as embedded in the binary: every Konto, Steuerschlüssel and Kategorie
//! has a source (the Regelwerk check), parses into its schema, and every reference resolves.

use std::collections::BTreeSet;

use decuma_buchhaltung::regeln::{KategorieRegel, KontoRegel, SchluesselRegel};
use decuma_regelwerk::Art;

fn eintraege<T: serde::de::DeserializeOwned>(art: Art) -> Vec<T> {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let (_, _, _, inhalt) = alle.into_iter().find(|v| v.0 == art).expect("a version of the art");
    serde_json::from_value(inhalt).expect("entries parse into their schema")
}

#[test]
fn every_konto_key_and_kategorie_has_a_source_and_resolves() {
    assert_eq!(
        decuma_regelwerk::pruefen(&decuma_regelwerk::eingebaut()),
        Vec::<String>::new(),
        "every file and entry names its source"
    );
    let konten: Vec<KontoRegel> = eintraege(Art::Kontenrahmen);
    let schluessel: Vec<SchluesselRegel> = eintraege(Art::Steuerschluessel);
    let kategorien: Vec<KategorieRegel> = eintraege(Art::Kategorie);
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
        for (satz, konto) in &k.konto_je_satz {
            assert!(k.steuerschluessel.contains_key(satz), "{}: rate {satz}", k.schluessel);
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
