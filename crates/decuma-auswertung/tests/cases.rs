//! Table-driven cases of the report logic (tests/cases/auswertung/*.toml): each case books lines
//! on the Kontenrahmen of the build and states the values of the report positions it expects,
//! citing the kb document and the norm. No database: the Basis is built from the case.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_auswertung::{Basis, Form, Knoten, Zeile, Zeitraum};
use decuma_buchhaltung::journal::{self, Plan};
use decuma_buchhaltung::regeln::{PositionRegel, Version};
use decuma_core::{Betrag, Uuid};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fall {
    titel: String,
    kb: String,
    norm: String,
    bericht: String,
    #[serde(default)]
    form: Option<String>,
    von: NaiveDate,
    bis: NaiveDate,
    #[serde(default)]
    vergleich_von: Option<NaiveDate>,
    #[serde(default)]
    vergleich_bis: Option<NaiveDate>,
    #[serde(default)]
    wj_monat: Option<u32>,
    /// "einzelunternehmen": the equity as one item; default a Kapitalgesellschaft.
    #[serde(default)]
    rechtsform: Option<String>,
    /// The kennung of the Kontenrahmen; default skr04.
    #[serde(default)]
    kontenrahmen: Option<String>,
    buchung: Vec<Buchung>,
    erwartet: Erwartet,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Buchung {
    datum: NaiveDate,
    /// [Konto, "s" or "h", amount] or [Konto, "s" or "h", amount, claim]: the claim (Offener
    /// Posten, bank account, Gesellschafter) whose own balance decides the side.
    zeilen: Vec<Vec<String>>,
    /// The Saldenvortrag of a closed year: the balances start anew from it.
    #[serde(default)]
    saldenvortrag: bool,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Erwartet {
    /// Position, BWA row, or "<Konto>.<column>" of the SuSa, to its value.
    #[serde(default)]
    werte: BTreeMap<String, String>,
    /// Positions or rows that are absent.
    #[serde(default)]
    fehlt: Vec<String>,
    #[serde(default)]
    ergebnis: Option<String>,
    #[serde(default)]
    vortrag: Option<String>,
    #[serde(default)]
    geprueft: Option<bool>,
    /// The Bilanz is refused; the text its next step contains (a balance on a Konto without a position).
    #[serde(default)]
    ablehnung: Option<String>,
    /// Konten booked but in no position (Bilanz).
    #[serde(default)]
    ohne_position: Vec<String>,
    /// Summe Aktiva (Bilanz).
    #[serde(default)]
    bilanzsumme: Option<String>,
    /// Konten with zero balance that hold opposite claims and so stand on both sides (§ 246 Abs. 2
    /// HGB); every other Konto with zero balance shows no amount.
    #[serde(default)]
    getrennt: Vec<String>,
}

fn regeln(kontenrahmen: &str) -> (Plan, Vec<decuma_auswertung::BwaRegel>) {
    // Read once per run: parsing the rule data again for every case was most of this test's time.
    static ALLE: std::sync::OnceLock<Vec<(decuma_regelwerk::Art, String, chrono::NaiveDate, Value)>> =
        std::sync::OnceLock::new();
    let alle = ALLE.get_or_init(|| decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut()));
    let teil = |art| alle.iter().find(|v| v.0 == art).unwrap().clone();
    let (_, kennung, ab, inhalt) = alle
        .iter()
        .find(|v| v.0 == decuma_regelwerk::Art::Kontenrahmen && v.1 == kontenrahmen)
        .unwrap_or_else(|| panic!("Kontenrahmen {kontenrahmen}"))
        .clone();
    let version = Version {
        kennung,
        gueltig_ab: ab,
        quelle_url: String::new(),
        abgerufen_am: ab,
        verifikation: Value::Null,
        inhalt: inhalt.as_array().unwrap().clone(),
    };
    let gliederung: Vec<PositionRegel> = serde_json::from_value(teil(decuma_regelwerk::Art::Gliederung).3).unwrap();
    let konten = journal::konten_der_regeln(&version, &gliederung).unwrap();
    let bwa = serde_json::from_value(teil(decuma_regelwerk::Art::Bwa).3).unwrap();
    (
        Plan {
            betrieb: Uuid::nil(),
            version,
            gliederung,
            konten,
            schluessel_ab: ab,
            schluessel: vec![],
        },
        bwa,
    )
}

fn konten(k: &[Knoten], out: &mut Vec<(String, Betrag)>) {
    for n in k {
        out.extend(n.konten.iter().filter_map(|k| Some((k.konto.clone()?, k.wert))));
        konten(&n.kinder, out);
    }
}

fn baum(k: &[Knoten], out: &mut BTreeMap<String, Betrag>) {
    for n in k {
        out.insert(n.position.clone(), n.wert);
        for k in n.konten.iter().filter(|k| k.virtuell.is_some()) {
            out.insert(format!("{}.{}", n.position, k.virtuell.as_deref().unwrap()), k.wert);
        }
        baum(&n.kinder, out);
    }
}

#[test]
fn every_case_of_the_report_logic() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/cases/auswertung");
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap() {
        let pfad = e.unwrap().path();
        let fall: Fall =
            toml::from_str(&std::fs::read_to_string(&pfad).unwrap()).unwrap_or_else(|e| panic!("{pfad:?}: {e}"));
        assert!(
            !fall.kb.is_empty() && !fall.norm.is_empty(),
            "{}: cites kb and norm",
            fall.titel
        );
        let (mut plan, schema) = regeln(fall.kontenrahmen.as_deref().unwrap_or("skr04"));
        // A number the rule data does not list takes the position of its range, as an own Konto
        // of the Betrieb does (journal::plan); a number in no range keeps none.
        for bu in &fall.buchung {
            for z in &bu.zeilen {
                if plan.konten.contains_key(&z[0]) {
                    continue;
                }
                let pos =
                    decuma_buchhaltung::regeln::position_der_nummer(&plan.gliederung, &plan.version.kennung, &z[0])
                        .map(|p| p.schluessel.clone());
                plan.konten.insert(
                    z[0].clone(),
                    journal::Konto {
                        nummer: z[0].clone(),
                        bezeichnung: z[0].clone(),
                        klasse: z[0][..1].parse().unwrap(),
                        art: "aktiv".into(),
                        posten: None,
                        position: pos,
                        position_gegenseite: None,
                        position_bezeichnung: None,
                        norm: None,
                        steuerschluessel: None,
                        eigenes: true,
                        nummer_geprueft: false,
                        rolle: None,
                        skr04: None,
                        seitenwechsel: None,
                        eigenkapital: None,
                        quelle_url: None,
                        abgerufen_am: None,
                        saldo: None,
                    },
                );
            }
        }
        let vortrag: Vec<String> = plan
            .konten
            .values()
            .filter(|k| k.position.as_deref() == Some("vortrag"))
            .map(|k| k.nummer.clone())
            .collect();
        let mut zeilen = vec![];
        for bu in &fall.buchung {
            let eb = bu.zeilen.iter().any(|z| vortrag.contains(&z[0]));
            let (mut s, mut h) = (Betrag::ZERO, Betrag::ZERO);
            for z in &bu.zeilen {
                let (konto, seite, betrag) = (&z[0], &z[1], &z[2]);
                assert!(
                    plan.konten.contains_key(konto),
                    "{}: Konto {konto} of the Kontenrahmen",
                    fall.titel
                );
                let x: Betrag = betrag.parse().unwrap();
                let (soll, haben) = if seite == "s" {
                    (x, Betrag::ZERO)
                } else {
                    (Betrag::ZERO, x)
                };
                s += soll;
                h += haben;
                zeilen.push(Zeile {
                    datum: bu.datum,
                    konto: konto.clone(),
                    soll,
                    haben,
                    kostenstelle: None,
                    eb,
                    sv: bu.saldenvortrag,
                    posten: z.get(3).cloned(),
                });
            }
            assert_eq!(s, h, "{}: a Buchung of the case is balanced", fall.titel);
        }
        let v = match (fall.vergleich_von, fall.vergleich_bis) {
            (Some(von), Some(bis)) => Some(Zeitraum { von, bis }),
            _ => None,
        };
        let b = Basis {
            betrieb: Uuid::nil(),
            plan,
            zeilen,
            wj_monat: fall.wj_monat.unwrap_or(1),
            z: Zeitraum {
                von: fall.von,
                bis: fall.bis,
            },
            v,
            kostenstelle: None,
            einzelunternehmen: fall.rechtsform.as_deref() == Some("einzelunternehmen"),
        };
        let form = match fall.form.as_deref() {
            Some("klein") => Form::Klein,
            Some("kleinst") => Form::Kleinst,
            _ => Form::Gross,
        };
        let mut ist: BTreeMap<String, Betrag> = BTreeMap::new();
        let (mut ergebnis, mut vortrag_ist, mut geprueft, mut summe) = (None, None, None, None);
        let mut plan_ohne: Vec<String> = vec![];
        match fall.bericht.as_str() {
            "bilanz" => {
                let t = decuma_auswertung::bilanz(&b, form);
                baum(&t.aktiva, &mut ist);
                baum(&t.passiva, &mut ist);
                let s = |k: &[Knoten]| k.iter().map(|n| n.wert).sum::<Betrag>();
                geprueft = Some(s(&t.aktiva) == s(&t.passiva));
                summe = Some(s(&t.aktiva));
                ergebnis = Some(t.ergebnis);
                plan_ohne = t.ohne.clone();
                // Invariant over every Bilanz: a Konto with zero balance shows no amount.
                let salden = b.salden_bis(fall.bis);
                let mut kw = vec![];
                konten(&t.aktiva, &mut kw);
                konten(&t.passiva, &mut kw);
                for (k, w) in kw {
                    assert!(
                        w.is_zero()
                            || !salden.get(&k).copied().unwrap_or_default().is_zero()
                            || fall.erwartet.getrennt.contains(&k),
                        "{}: Konto {k} shows {w} though its balance is 0",
                        fall.titel
                    );
                }
                match (
                    decuma_auswertung::ohne_position_pruefen(&b, &t.ohne),
                    &fall.erwartet.ablehnung,
                ) {
                    (Err(e), Some(text)) => assert!(
                        format!("{} {}", e.message, e.next_step.clone().unwrap_or_default()).contains(text.as_str()),
                        "{}: refusal {e:?} names {text}",
                        fall.titel
                    ),
                    (Ok(()), Some(text)) => panic!("{}: no refusal, expected one naming {text}", fall.titel),
                    (Err(e), None) => panic!("{}: refused: {e:?}", fall.titel),
                    (Ok(()), None) => {}
                }
            }
            "guv" => {
                let (k, e, _, _) = decuma_auswertung::guv_baum(&b, form);
                baum(&k, &mut ist);
                ergebnis = Some(e);
            }
            "susa" => {
                let (z, _, v) = decuma_auswertung::susa(&b);
                for r in z {
                    for (f, w) in [
                        ("anfangswert", r.anfangswert),
                        ("soll", r.soll),
                        ("haben", r.haben),
                        ("saldo", r.saldo),
                    ] {
                        ist.insert(format!("{}.{f}", r.konto), w);
                    }
                }
                vortrag_ist = Some(v);
            }
            "bwa" => {
                let (z, e, guv) = decuma_auswertung::bwa(&b, &schema);
                for r in z {
                    ist.insert(r.zeile, r.wert);
                }
                assert_eq!(e, guv, "{}: the last row equals the GuV result", fall.titel);
                ergebnis = Some(e);
            }
            x => panic!("{}: no report {x}", fall.titel),
        }
        for (k, w) in &fall.erwartet.werte {
            assert_eq!(
                ist.get(k).copied(),
                Some(w.parse::<Betrag>().unwrap()),
                "{}: {k} in {ist:?}",
                fall.titel
            );
        }
        for k in &fall.erwartet.ohne_position {
            assert!(
                plan_ohne.contains(k),
                "{}: {k} has no position ({plan_ohne:?})",
                fall.titel
            );
        }
        for k in &fall.erwartet.fehlt {
            assert!(!ist.contains_key(k), "{}: {k} is absent", fall.titel);
        }
        if let Some(e) = &fall.erwartet.ergebnis {
            assert_eq!(ergebnis, Some(e.parse().unwrap()), "{}: result", fall.titel);
        }
        if let Some(v) = &fall.erwartet.vortrag {
            assert_eq!(vortrag_ist, Some(v.parse().unwrap()), "{}: vortrag", fall.titel);
        }
        if let Some(s) = &fall.erwartet.bilanzsumme {
            assert_eq!(summe, Some(s.parse().unwrap()), "{}: Bilanzsumme", fall.titel);
        }
        if let Some(g) = fall.erwartet.geprueft {
            assert_eq!(geprueft, Some(g), "{}: Aktiva = Passiva", fall.titel);
        }
        n += 1;
    }
    assert!(n >= 10, "{n} cases");
}
