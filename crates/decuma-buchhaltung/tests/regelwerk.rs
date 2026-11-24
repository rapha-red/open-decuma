//! The rule data of Books 1 as embedded in the binary: every Konto, Steuerschlüssel and Kategorie
//! has a source (the Regelwerk check), parses into its schema, and every reference resolves.

use std::collections::BTreeSet;

use decuma_buchhaltung::regeln::{KategorieRegel, KontoRegel, SchluesselRegel};
use decuma_regelwerk::Art;

fn eintraege<T: serde::de::DeserializeOwned>(art: Art, kennung: Option<&str>) -> Vec<T> {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let (_, _, _, inhalt) = alle
        .into_iter()
        .find(|v| v.0 == art && kennung.is_none_or(|k| v.1 == k))
        .expect("a version of the art");
    serde_json::from_value(inhalt).expect("entries parse into their schema")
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
        assert_eq!(
            steuer,
            s.satz.is_some(),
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

/// The account fields of the kb's category catalog (tests/cases/katalog/kategorien-konten, ported
/// from testfaelle/kategorien, decuma-plugin 75337b3): every Kategorie the catalog names exists with
/// that label, books on the SKR04 Konto the catalog gives, in its GuV position, and has its SKR03
/// counterpart in the same position.
#[test]
fn kategorien_konten_des_katalogs() {
    #[derive(serde::Deserialize)]
    struct Datei {
        fall: Vec<Fall>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Fall {
        id: String,
        quelle_kb: String,
        norm: String,
        kategorie: String,
        #[serde(default)]
        konto_skr04: Option<String>,
        #[serde(default)]
        guv_posten: Option<String>,
    }
    let kategorien: Vec<KategorieRegel> = eintraege(Art::Kategorie, None);
    let skr04: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, Some("skr04"));
    let skr03: Vec<KontoRegel> = eintraege(Art::Kontenrahmen, Some("skr03"));
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/cases/katalog/kategorien-konten"
    );
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap() {
        let d: Datei = toml::from_str(&std::fs::read_to_string(e.unwrap().path()).unwrap()).unwrap();
        for f in d.fall {
            n += 1;
            assert!(!f.quelle_kb.is_empty() && !f.norm.is_empty(), "{}", f.id);
            let k = kategorien
                .iter()
                .find(|k| k.satz == f.kategorie)
                .unwrap_or_else(|| panic!("{}: no Kategorie {:?}", f.id, f.kategorie));
            if let Some(nr) = &f.konto_skr04 {
                assert_eq!(&k.konto, nr, "{}", f.id);
            }
            let konto = skr04.iter().find(|x| x.nummer == k.konto).unwrap();
            if let Some(p) = &f.guv_posten {
                assert_eq!(konto.position, format!("guv.{}", p.replace(' ', ".")), "{}", f.id);
            }
            let k3 = skr03
                .iter()
                .find(|x| x.skr04.as_deref() == Some(konto.nummer.as_str()))
                .unwrap_or_else(|| panic!("{}: no SKR03 counterpart of {}", f.id, konto.nummer));
            assert_eq!(k3.position, konto.position, "{}", f.id);
        }
    }
    assert_eq!(n, 28, "the catalog's 28 cases");
}
