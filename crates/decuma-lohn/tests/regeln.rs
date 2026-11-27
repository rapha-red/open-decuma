//! Guards of the payroll rule data and the PAP outside the catalog (the catalog runs in
//! `decuma-meldung --test cases`): the Prüftabellen extract of the PAP 2026 as yearly
//! calculations, the reservation list, no fallback to another year, and no call of the BMF
//! interface anywhere in the product.

use decuma_lohn::lohnsteuer;
use decuma_lohn::pap2026::Eingabe;
use decuma_lohn::werte::Werte;
use rust_decimal::Decimal;

fn werte(jahr: i32) -> Werte {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let saetze: Vec<&serde_json::Value> = alle
        .iter()
        .filter(|v| v.0 == decuma_regelwerk::Art::Lohn && chrono::Datelike::year(&v.2) == jahr)
        .map(|v| &v.3)
        .collect();
    Werte::aus(jahr, &saetze).unwrap()
}

fn d(x: i64) -> Decimal {
    Decimal::from(x)
}

/// "Allgemeine" (ALV, KRV, PKV = 0, KVZ 2,90, PVZ = 1 except class II) and "Besondere" (ALV, KRV,
/// PKV = 1, PKPV 500 euro in class III, 0 in VI, else 300) maschinelle Jahreslohnsteuer 2026, the
/// extract in kb lohn/lohnsteuer-berechnung.md, "Prüftabellen des PAP 2026" (PAP 2026 pages 39, 40).
#[test]
fn pruefeintabellen_auszug() {
    let w = werte(2026);
    // brutto, allgemein I, II, III, V, VI, besondere I, III
    let zeilen: [(i64, [i64; 7]); 6] = [
        (30000, [2248, 1230, 0, 5588, 6120, 2886, 0]),
        (40000, [4407, 3293, 1000, 8720, 9218, 5710, 1420]),
        (45000, [5570, 4408, 1850, 10334, 10865, 7252, 2584]),
        (60000, [9389, 8091, 4822, 15364, 15895, 12396, 6430]),
        (72500, [13062, 11647, 7574, 19681, 20213, 17279, 9932]),
        (100000, [23248, 21634, 15012, 30157, 30689, 28820, 18590]),
    ];
    for (brutto, werte_zeile) in zeilen {
        let faelle = [
            (false, 1),
            (false, 2),
            (false, 3),
            (false, 5),
            (false, 6),
            (true, 1),
            (true, 3),
        ];
        for ((besondere, stkl), soll) in faelle.into_iter().zip(werte_zeile) {
            let e = if besondere {
                Eingabe {
                    LZZ: 1,
                    RE4: d(brutto * 100),
                    STKL: stkl,
                    ALV: 1,
                    KRV: 1,
                    PKV: 1,
                    PKPV: d(match stkl {
                        3 => 50000,
                        6 => 0,
                        _ => 30000,
                    }),
                    ..Default::default()
                }
            } else {
                Eingabe {
                    LZZ: 1,
                    RE4: d(brutto * 100),
                    STKL: stkl,
                    KVZ: "2.90".parse().unwrap(),
                    PVZ: (stkl != 2) as i32,
                    ..Default::default()
                }
            };
            let ist = lohnsteuer::pap(&w, &e).unwrap().LSTLZZ / d(100);
            assert_eq!(
                ist,
                d(soll),
                "{brutto} {} class {stkl}",
                if besondere { "besondere" } else { "allgemein" }
            );
            if stkl == 1 {
                // Steuerklasse IV has the values of class I in both tables.
                let iv = lohnsteuer::pap(&w, &Eingabe { STKL: 4, ..e }).unwrap().LSTLZZ / d(100);
                assert_eq!(iv, d(soll));
            }
        }
    }
}

/// Fälle A and B of the BMF calculator (kb, "Lohnsteuerrechner des BMF"): month, class I, all
/// branches, KVZ 2,90, with Zuschlag, Kirchensteuer Nordrhein-Westfalen.
#[test]
fn rechner_faelle_a_und_b() {
    let w = werte(2026);
    for (brutto, lst, kist) in [(375000, "464.16", "41.77"), (500000, "782.41", "70.41")] {
        let e = Eingabe {
            LZZ: 2,
            RE4: d(brutto),
            STKL: 1,
            R: 1,
            KVZ: "2.90".parse().unwrap(),
            PVZ: 1,
            ..Default::default()
        };
        let a = lohnsteuer::pap(&w, &e).unwrap();
        assert_eq!(lohnsteuer::euro(a.LSTLZZ).to_string(), lst);
        let k = lohnsteuer::kirchensteuer(&w, lohnsteuer::euro(a.BK), d(9)).unwrap();
        assert_eq!(k.to_string(), kist);
    }
}

/// The reservation list: exactly these parameters are used silently. Adding one needs its entry
/// here and in tests/cases/katalog-lohn/abweichungen.toml where a case rests on it.
#[test]
fn vorbehalte() {
    assert_eq!(werte(2026).vorbehalte(), ["kirchensteuer.land"]);
}

/// The one parameter of the reservation list changes the result and nothing else: with another
/// value of `kirchensteuer.land` the month is refused, never computed with a guessed Land.
#[test]
fn parameter_aendert_nur_das_ergebnis() {
    let mut w = werte(2026);
    assert!(decuma_lohn::monat::abrechnen(&w, "NW", &[]).is_ok());
    w.eintraege.get_mut("kirchensteuer.land").unwrap().wert = Some("wohnsitz".into());
    assert!(decuma_lohn::monat::abrechnen(&w, "NW", &[]).is_err());
}

/// A year without final rule data is refused and names the missing value; nothing falls back.
#[test]
fn kein_jahr_ohne_regeldaten() {
    let w = Werte {
        jahr: 2028,
        ..Default::default()
    };
    let e = lohnsteuer::pap(&w, &Eingabe::default()).unwrap_err();
    assert_eq!(serde_json::to_value(e.code).unwrap(), "conflict");
    assert!(e.next_step_de.as_deref() == Some("Regelwerk aktualisieren"));
    // A value of 2027 not final yet refuses only the branch it changes, naming the value and the year.
    let w27 = werte(2027);
    let b = decuma_lohn::sv::beitraege(
        &w27,
        &serde_json::from_value(serde_json::json!({"krankenversicherung": "pflicht", "rentenversicherung": true, "arbeitslosenversicherung": true, "kinderlos_ueber_23": true})).unwrap(),
        &Default::default(),
        d(5000),
        30,
    )
    .unwrap();
    assert_eq!(b.offen.len(), 1, "{:?}", b.offen);
    assert!(
        b.offen[0].message.contains("2027") && b.offen[0].message.contains("Kinderlose"),
        "{}",
        b.offen[0].message
    );
    assert!(
        b.zeilen
            .iter()
            .any(|z| z.zweig == decuma_lohn::sv::Zweig::Rentenversicherung)
    );
}

/// No code, rule data or asset of the product calls the BMF programming interface (kb case
/// lohn-offen-019; its use for calculations is prohibited).
#[test]
fn keine_bmf_schnittstelle() {
    let wurzel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut treffer = vec![];
    for dir in ["crates", "app/src", "regelwerk"] {
        let mut stapel = vec![wurzel.join(dir)];
        while let Some(p) = stapel.pop() {
            for e in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    if !p.ends_with("target") && !p.ends_with("node_modules") {
                        stapel.push(p);
                    }
                } else if let Ok(t) = std::fs::read_to_string(&p)
                    && t.contains(concat!("bmf-steuerrechner.de/", "interface/"))
                    && !t.contains(concat!("bmf-steuerrechner.de/", "interface/pseudocodes"))
                {
                    treffer.push(p.display().to_string());
                }
            }
        }
    }
    assert!(treffer.is_empty(), "{treffer:?}");
}

/// A member of a berufsständische Versorgungseinrichtung counts in the Vorsorgepauschale like the
/// Rentenversicherung (PAP KRV = 0; kb lohn/lohnsteuer-berechnung.md, Eingangsparameter).
#[test]
fn berufsstaendisch_krv_null() {
    let w = werte(2026);
    let m: decuma_lohn::sv::Merkmale = serde_json::from_value(serde_json::json!({
        "krankenversicherung": "pflicht", "rentenversicherung": false, "arbeitslosenversicherung": true,
        "zusatzbeitragssatz": "2.90", "berufsstaendisch": true }))
    .unwrap();
    let v = lohnsteuer::vorsorge(&w, &m, d(5000)).unwrap();
    let e = lohnsteuer::eingabe_monat(&Default::default(), &v, d(5000), (0, 0));
    assert_eq!(e.KRV, 0);
}
