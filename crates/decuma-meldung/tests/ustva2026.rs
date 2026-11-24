//! The Formulardefinition USt-VA 2026 as embedded: its schema and sources (the Regelwerk check),
//! one golden test per Kennzahl from fixture Buchungszeilen, the twelve months 2026 of the Muster
//! GmbH of the knowledge base, and its example of the Sondervorauszahlung.

use std::collections::BTreeSet;

use chrono::NaiveDate;
use decuma_buchhaltung::regeln::SchluesselRegel;
use decuma_core::{Betrag, Uuid};
use decuma_meldung::formular::{Definition, Eingabe, Ergebnis, Zeile, berechnen};
use decuma_regelwerk::Art;

fn definition() -> Definition {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let (_, kennung, ab, inhalt) = alle.into_iter().find(|v| v.0 == Art::Formulardefinition).unwrap();
    Definition::aus_eintraegen(&kennung, ab, inhalt.as_array().unwrap()).unwrap()
}

fn schluessel() -> Vec<SchluesselRegel> {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let (_, _, _, inhalt) = alle.into_iter().find(|v| v.0 == Art::Steuerschluessel).unwrap();
    serde_json::from_value(inhalt).unwrap()
}

fn b(s: &str) -> Betrag {
    s.parse().unwrap()
}

/// Every field names its Fundstelle and resolves to Steuerschlüssel that exist; every Kennzahl
/// of the form is a field or listed with its reason; the file passes the Regelwerk check.
#[test]
fn every_kennzahl_has_a_source_and_every_form_line_is_covered_or_listed() {
    assert_eq!(
        decuma_regelwerk::pruefen(&decuma_regelwerk::eingebaut()),
        Vec::<String>::new()
    );
    let d = definition();
    let keys: BTreeSet<String> = schluessel().into_iter().map(|s| s.schluessel).collect();
    for f in &d.felder {
        assert!(!f.fundstelle.trim().is_empty(), "{} without Fundstelle", f.schluessel);
        for a in &f.auswahl {
            for k in &a.schluessel {
                assert!(keys.contains(k), "{}: unknown key {k}", f.schluessel);
            }
        }
    }
    let felder: BTreeSet<&str> = d.felder.iter().filter_map(|f| f.kennzahl.as_deref()).collect();
    for k in &d.vordruck.kennzahlen {
        assert!(
            felder.contains(k.kennzahl.as_str()) != k.grund.is_some(),
            "Kennzahl {}: a field or a reason, not both",
            k.kennzahl
        );
    }
    let vordruck: BTreeSet<&str> = d.vordruck.kennzahlen.iter().map(|k| k.kennzahl.as_str()).collect();
    assert!(felder.is_subset(&vordruck), "no Kennzahl outside the form");
    // The generated list of unsupported lines, readable in the repository.
    let liste: String = d
        .nicht_unterstuetzt()
        .iter()
        .map(|k| {
            format!(
                "| {} | {} | {} |\n",
                k.kennzahl,
                k.zeilen,
                k.grund.as_deref().unwrap_or("")
            )
        })
        .collect();
    let text = format!(
        "# Umsatzsteuer-Voranmeldung 2026: lines not supported\n\nGenerated from `regelwerk/formulardefinition-ustva-2026-01-01.toml` by `crates/decuma-meldung/tests/ustva2026.rs` (UPDATE_SNAPSHOTS=1 rewrites it). A Meldung with Buchungen for these lines cannot be computed by the product.\n\n| Kennzahl | Zeile | Reason |\n|---|---|---|\n{liste}"
    );
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/ustva-2026-nicht-unterstuetzt.md"
    );
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(path, &text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(path).unwrap_or_default(),
        text,
        "UPDATE_SNAPSHOTS=1 rewrites it"
    );
}

struct Fix {
    zeilen: Vec<Zeile>,
    n: i64,
    regeln: Vec<SchluesselRegel>,
}

impl Fix {
    fn new() -> Self {
        Fix {
            zeilen: vec![],
            n: 0,
            regeln: schluessel(),
        }
    }
    /// A line of key `key` and role `rolle` with the deciding day.
    fn zeile(&mut self, key: &str, rolle: &str, seite: &str, betrag: &str, tag: &str) -> &mut Self {
        self.n += 1;
        let r = self.regeln.iter().find(|s| s.schluessel == key).unwrap();
        let tag: NaiveDate = tag.parse().unwrap();
        self.zeilen.push(Zeile {
            buchung_id: Uuid::from_u128(self.n as u128),
            nummer: self.n,
            datum: tag,
            text: key.into(),
            pos: 1,
            konto: "0000".into(),
            seite: seite.into(),
            betrag: b(betrag),
            steuerschluessel: Some(key.into()),
            rolle: Some(rolle.into()),
            meldedatum: if r.meldezeitraum == "nicht_belegt" {
                None
            } else {
                Some(tag)
            },
            betrieb_id: Uuid::nil(),
            beleg_ids: vec![],
            bei_zahlung: false,
            satz: r.satz,
            ist_bei_zahlung: r.richtung == "ausgang" && r.steuer_schuldet.as_deref() == Some("leistender"),
            ist: false,
        });
        self
    }
    /// A base line with its tax lines as Books 1 derives them (ADR 0024): output tax on the same
    /// side; for reverse charge and Erwerb the tax owed on the other side and the Vorsteuer.
    fn umsatz(&mut self, key: &str, netto: &str, tag: &str) -> &mut Self {
        let r = self.regeln.iter().find(|s| s.schluessel == key).unwrap().clone();
        let seite = if r.richtung == "ausgang" { "haben" } else { "soll" };
        self.zeile(key, "basis", seite, netto, tag);
        if let Some(satz) = r.satz {
            let st = decuma_buchhaltung::regeln::steuer_aus_netto(b(netto), satz).to_string();
            if r.konto_steuer.is_some() {
                self.zeile(key, "steuer", "haben", &st, tag);
            }
            if r.konto_vorsteuer.is_some() {
                self.zeile(key, "vorsteuer", "soll", &st, tag);
            }
        }
        self
    }
    fn rechnen(&self, von: &str, bis: &str, svz: Option<&str>, berichtigt: bool) -> Ergebnis {
        berechnen(
            &definition(),
            &Eingabe {
                von: von.parse().unwrap(),
                bis: bis.parse().unwrap(),
                zeilen: &self.zeilen,
                datum_wechsel: None,
                berichtigt,
                sondervorauszahlung: svz.map(b),
                sprache: decuma_commands::Sprache::De,
            },
        )
    }
}

fn wert(r: &Ergebnis, k: &str) -> String {
    let w = r.wert(k).unwrap();
    format!("{}|{}", w.exakt, w.gemeldet)
}

/// One case per Kennzahl of the definition, from fixture Buchungen of each Steuerschlüssel (kb
/// umsatzsteuer/steuerschluessel-und-kennzahlen.md for the mapping; rounding as the parameters of
/// the definition say). Each line: field, exact | reported.
#[test]
fn golden_per_kennzahl() {
    let mut f = Fix::new();
    f.umsatz("UST_19", "1000.40", "2026-03-02")
        .umsatz("UST_7", "100.60", "2026-03-03")
        .umsatz("FREI_IGL", "800.50", "2026-03-04")
        .umsatz("FREI_MIT_VST", "600.00", "2026-03-05")
        .umsatz("FREI_OHNE_VST", "500.00", "2026-03-06")
        .umsatz("IGE_FREI", "300.00", "2026-03-07")
        .umsatz("IGE_19", "1000.00", "2026-03-08")
        .umsatz("IGE_7", "200.00", "2026-03-09")
        .umsatz("RC_EU_19", "200.00", "2026-03-10")
        .umsatz("RC_EU_7", "100.00", "2026-03-11")
        .umsatz("RC_GRESTG", "10000.00", "2026-03-12")
        .umsatz("RC_AUSLAND_19", "400.00", "2026-03-13")
        .umsatz("RC_AUSLAND_7", "100.00", "2026-03-14")
        .umsatz("RC_INLAND_SONST", "1000.00", "2026-03-15")
        .umsatz("NSTB_EU_B2B", "2000.00", "2026-03-16")
        .umsatz("VST_19", "100.00", "2026-03-17")
        .umsatz("VST_7", "50.00", "2026-03-18")
        // No Kennzahl: the Innenumsatz and the input without Vorsteuer.
        .umsatz("NSTB_INLAND", "500.00", "2026-03-19")
        .umsatz("VST_KEINE", "300.00", "2026-03-20");
    let r = f.rechnen("2026-03-01", "2026-03-31", None, false);
    let soll = [
        ("10", "0|0"),
        ("70", "0|0"),
        ("81", "1000.40|1000"),
        ("z13.steuer", "190.08|190.08"), // 1000.40 x 19 % = 190.076
        ("86", "100.60|101"),            // half and more rounds up
        ("z14.steuer", "7.04|7.04"),     // 100.60 x 7 % = 7.042
        ("41", "800.50|801"),
        ("43", "600.00|600"),
        ("48", "500.00|500"),
        ("91", "300.00|300"),
        ("89", "1000.00|1000"),
        ("z25.steuer", "190.00|190.00"),
        ("93", "200.00|200"),
        ("z26.steuer", "14.00|14.00"),
        ("46", "300.00|300"),
        ("47", "45.00|45.00"), // 200 x 19 % + 100 x 7 %, per rate
        ("73", "10000.00|10000"),
        ("74", "1900.00|1900.00"),
        ("84", "1500.00|1500"),
        ("85", "273.00|273.00"), // 400 x 19 % + 100 x 7 % + 1000 x 19 %
        ("60", "0|0"),
        ("21", "2000.00|2000"),
        ("45", "0|0"),
        ("z37", "2619.12|2619.12"),
        ("66", "22.50|22.50"),
        ("61", "204.00|204.00"),
        ("67", "2218.00|2218.00"),
        ("z45", "174.62|174.62"),
        ("z48", "174.62|174.62"),
        ("39", "0|0"),
        ("83", "174.62|174.62"),
    ];
    let ist: Vec<(String, String)> = r
        .werte
        .iter()
        .map(|w| (w.feld.schluessel.clone(), wert(&r, &w.feld.schluessel)))
        .collect();
    let soll: Vec<(String, String)> = soll.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    assert_eq!(ist, soll);
    assert!(
        r.pruefungen.iter().all(|p| p.ok),
        "{:?}",
        r.pruefungen.iter().find(|p| !p.ok)
    );

    // Kennzahl 60 and 45: their period is not settled; booked in the period they block it.
    let mut g = Fix::new();
    g.umsatz("UST_13B_AUSGANG", "3000.00", "2026-03-06")
        .umsatz("NSTB_AUSLAND", "1500.00", "2026-03-10");
    let r = g.rechnen("2026-03-01", "2026-03-31", None, false);
    let offen: Vec<_> = r
        .pruefungen
        .iter()
        .filter(|p| !p.ok)
        .map(|p| (p.code.as_str(), p.kennzahl.as_deref().unwrap()))
        .collect();
    assert_eq!(
        offen,
        [("zeitraum_nicht_belegt", "60"), ("zeitraum_nicht_belegt", "45")]
    );

    // Kennzahl 10 on a Berichtigung.
    assert_eq!(
        wert(&Fix::new().rechnen("2026-03-01", "2026-03-31", None, true), "10"),
        "1|1"
    );
}

/// The twelve Voranmeldungen 2026 of the Muster GmbH (kb jahresabschluss/umsatzsteuererklaerung-jahr.md,
/// table of the months; kb jahresabschluss/muster-gmbh-stammdaten-und-annahmen.md): Kennzahl 83 per
/// month and the sum of the year 35,416.00 (September with its berichtigter value). Then the
/// Sondervorauszahlung of the kb illustration (Abwandlung, same document): 3,000.00 deducted in
/// December gives Kennzahl 83 = 492.00.
#[test]
fn muster_gmbh_2026_of_the_knowledge_base() {
    // Month, Kz 81, Kz 21, Kz 46, Kz 66, Kz 83 (kb).
    let monate = [
        (1u32, "18500", "0", "740", "66.50", "3448.50"),
        (2, "14300", "2000", "740", "60.80", "2656.20"),
        (3, "18700", "2000", "740", "72.00", "3481.00"),
        (4, "14300", "2500", "740", "57.00", "2660.00"),
        (5, "18600", "0", "740", "121.60", "3412.40"),
        (6, "16000", "0", "740", "62.70", "2977.30"),
        (7, "20400", "2500", "740", "632.70", "3243.30"),
        (8, "19600", "2000", "740", "152.00", "3572.00"),
        (9, "20900", "0", "740", "138.70", "3832.30"),
        (10, "8000", "9100", "740", "551.00", "969.00"),
        (11, "10000", "5000", "740", "228.00", "1672.00"),
        (12, "20700", "14900", "860", "441.00", "3492.00"),
    ];
    let mut jahr = Betrag::ZERO;
    let mut dezember = Fix::new();
    for (m, kz81, kz21, kz46, kz66, kz83) in monate {
        let tag = format!("2026-{m:02}-15");
        let mut f = Fix::new();
        f.umsatz("UST_19", kz81, &tag);
        if kz21 != "0" {
            f.umsatz("NSTB_EU_B2B", kz21, &tag);
        }
        f.umsatz("RC_EU_19", kz46, &tag);
        f.zeile("VST_19", "vorsteuer", "soll", kz66, &tag);
        let bis = NaiveDate::from_ymd_opt(2026 + m as i32 / 12, m % 12 + 1, 1)
            .unwrap()
            .pred_opt()
            .unwrap();
        let r = f.rechnen(&format!("2026-{m:02}-01"), &bis.to_string(), None, false);
        assert_eq!(r.wert("83").unwrap().gemeldet, b(kz83), "month {m}");
        assert_eq!(
            r.wert("47").unwrap().gemeldet,
            r.wert("67").unwrap().gemeldet,
            "47 and 67 cancel"
        );
        jahr += r.wert("83").unwrap().gemeldet;
        if m == 12 {
            dezember = f;
        }
    }
    assert_eq!(jahr, b("35416.00"));
    let r = dezember.rechnen("2026-12-01", "2026-12-31", Some("3000"), false);
    assert_eq!(
        (wert(&r, "z48"), wert(&r, "39"), wert(&r, "83")),
        ("3492.00|3492.00".into(), "3000|3000".into(), "492.00|492.00".into())
    );
}

/// Kennzahl 67 and 61 are the deductible part of the declared tax (§ 15 Abs. 1 Satz 1 Nr. 3, 4
/// UStG; kb umsatzsteuer/rundung-und-berechnung-voranmeldung.md), decided per declared field:
/// a non-deductible line reversed in its own period (Korrektur) does not block the proof, a
/// non-deductible EU service does not take the proof from a Bauleistung, and a Kleinunternehmer
/// (every line not deductible) reports 0.
#[test]
fn vorsteuer_of_13b_and_erwerb_from_the_declared_tax() {
    let tag = "2026-03-10";
    let nicht_abziehbar = |f: &mut Fix, key: &str, netto: &str, storno: bool| {
        let (s, h) = if storno { ("haben", "soll") } else { ("soll", "haben") };
        f.zeile(key, "basis", s, netto, tag)
            .zeile(key, "steuer", h, "19.00", tag)
            .zeile(key, "nicht_abziehbar", s, "19.00", tag);
    };
    let kz = |f: &Fix, k: &str| wert(&f.rechnen("2026-03-01", "2026-03-31", None, false), k);
    let mut f = Fix::new();
    for _ in 0..3 {
        f.umsatz("RC_EU_19", "333.33", tag).umsatz("IGE_19", "333.33", tag);
    }
    nicht_abziehbar(&mut f, "RC_EU_19", "100.00", false);
    nicht_abziehbar(&mut f, "RC_EU_19", "100.00", true);
    assert_eq!(
        (kz(&f, "47"), kz(&f, "67"), kz(&f, "z25.steuer"), kz(&f, "61")),
        (
            "189.99|190.00".into(),
            "189.99|190.00".into(),
            "189.99|190.00".into(),
            "189.99|190.00".into()
        )
    );

    let mut g = Fix::new();
    for _ in 0..3 {
        g.umsatz("RC_INLAND_SONST", "333.33", tag);
    }
    nicht_abziehbar(&mut g, "RC_EU_19", "100.00", false);
    assert_eq!(
        (kz(&g, "47"), kz(&g, "85"), kz(&g, "67")),
        ("19.00|19.00".into(), "189.99|190.00".into(), "189.99|190.00".into())
    );

    let mut k = Fix::new();
    nicht_abziehbar(&mut k, "RC_EU_19", "100.00", false);
    assert_eq!((kz(&k, "47"), kz(&k, "67")), ("19.00|19.00".into(), "0|0".into()));
}
