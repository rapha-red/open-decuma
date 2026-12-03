//! Runner of the ported catalog `jahresabschluss` (tests/cases/katalog-jahresabschluss/): the
//! Anlagenverzeichnis, the Abschlussbuchungen, the tax provisions, Bilanz and GuV, the size classes
//! and the year change of Year-end 1 against the pure modules of decuma-abschluss and the Bilanz of
//! decuma-auswertung. What only a Command decides (the year lock, the Berichtigung) is recorded in
//! abweichungen.toml with the database test that checks it; Year-end 2 (yearly returns, schemes of
//! the income taxes, E-Bilanz, EÜR) is not ported here.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use chrono::{Datelike, NaiveDate};
use decuma_abschluss::afa::{self, Herkunft, Linear, Zeitanteil};
use decuma_abschluss::buchungen::{self, Markierung, Zeile as BZeile};
use decuma_abschluss::groesse::{self, Klasse, Merkmale};
use decuma_abschluss::regeln::Regeln as Jahr;
use decuma_abschluss::steuern::{self, Eingaben, Finanzierungsentgelte, Vorauszahlungen};
use decuma_abschluss::verzeichnis::{self, Anlage, Frage};
use decuma_abschluss::{fristen, pruefen, vortrag};
use decuma_auswertung::{Basis, Form, Knoten, Zeile, Zeitraum};
use decuma_buchhaltung::anlage::{self, Behandlung};
use decuma_buchhaltung::journal::{self, Plan};
use decuma_buchhaltung::regeln::{PositionRegel, Version};
use decuma_core::{Betrag, Uuid};
use decuma_regelwerk::Art;
use toml::Value;

use crate::regeln::Regeln;

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn b(v: &Value, k: &str) -> Option<Betrag> {
    s(v, k).and_then(|x| x.split(' ').next()?.parse().ok())
}

fn tag(v: &Value, k: &str) -> Option<NaiveDate> {
    s(v, k).and_then(|x| x.parse().ok())
}

fn i(v: &Value, k: &str) -> Option<i64> {
    v.get(k).and_then(Value::as_integer)
}

fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// The rule data of the year-end valid for the Wirtschaftsjahr `jahr` (calendar year), from the build.
pub(crate) fn jahr(j: i32) -> Jahr {
    let alle = crate::inhalte();
    let tag = NaiveDate::from_ymd_opt(j, 12, 31).unwrap();
    let eine = |k: &str, d: NaiveDate| -> Vec<serde_json::Value> {
        alle.iter()
            .filter(|v| v.0 == Art::Abschluss && v.1 == k && v.2 <= d)
            .max_by_key(|v| v.2)
            .unwrap_or_else(|| panic!("abschluss {k} for {j}"))
            .3
            .as_array()
            .unwrap()
            .clone()
    };
    Jahr::aus(
        j,
        &eine("ertragsteuern", tag),
        &eine("groessenklassen", NaiveDate::from_ymd_opt(j, 1, 1).unwrap()),
        &eine("nutzungsdauer", tag),
        &eine("jahresabschluss", tag),
    )
    .unwrap()
}

pub(crate) fn j26() -> &'static Jahr {
    static J: OnceLock<Jahr> = OnceLock::new();
    J.get_or_init(|| jahr(2026))
}

/// The Kontenplan of a Kontenrahmen of the build, with the positions of the Gliederung.
pub(crate) fn plan(kennung: &str) -> Plan {
    let alle = crate::inhalte();
    let (_, k, ab, inhalt) = alle
        .iter()
        .find(|v| v.0 == Art::Kontenrahmen && v.1 == kennung)
        .unwrap()
        .clone();
    let version = Version {
        kennung: k,
        gueltig_ab: ab,
        quelle_url: String::new(),
        abgerufen_am: ab,
        verifikation: serde_json::Value::Null,
        inhalt: inhalt.as_array().unwrap().clone(),
    };
    let gliederung: Vec<PositionRegel> =
        serde_json::from_value(alle.iter().find(|v| v.0 == Art::Gliederung).unwrap().3.clone()).unwrap();
    let konten = journal::konten_der_regeln(&version, &gliederung).unwrap();
    Plan {
        betrieb: Uuid::nil(),
        version,
        gliederung,
        konten,
        schluessel_ab: ab,
        schluessel: vec![],
    }
}

/// A Konto the rule data do not list takes the position of its range, as an own Konto does.
fn konto_aufnehmen(plan: &mut Plan, nr: &str) {
    if plan.konten.contains_key(nr) {
        return;
    }
    let pos = decuma_buchhaltung::regeln::position_der_nummer(&plan.gliederung, &plan.version.kennung, nr)
        .map(|p| p.schluessel.clone());
    plan.konten.insert(
        nr.into(),
        journal::Konto {
            nummer: nr.into(),
            bezeichnung: nr.into(),
            klasse: nr[..1].parse().unwrap(),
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

/// The case file of the catalog by name.
fn datei(name: &str) -> Vec<Value> {
    let p = crate::wurzel().join("tests/cases/katalog-jahresabschluss").join(name);
    let t: toml::Table = toml::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    t["fall"].as_array().unwrap().clone()
}

fn fall_von(name: &str, id: &str) -> Value {
    datei(name).into_iter().find(|f| s(f, "id") == Some(id)).unwrap()
}

/// The trial balance of the Muster GmbH before the closing entries (ja-bilanz-001).
pub(crate) fn muster_salden() -> BTreeMap<String, Betrag> {
    let f = fall_von("bilanz-guv.toml", "ja-bilanz-001");
    arr(&f["gegeben"], "salden_vor_abschluss")
        .iter()
        .map(|z| (s(z, "konto").unwrap().to_string(), b(z, "saldo").unwrap()))
        .collect()
}

/// The ten closing entries as the catalog states them (ja-abschluss-001 to -010), as lines.
pub(crate) fn muster_buchungen() -> Vec<Vec<BZeile>> {
    let alle = datei("abschlussbuchungen.toml");
    (1..=10)
        .map(|n| {
            let f = alle
                .iter()
                .find(|f| s(f, "id") == Some(&format!("ja-abschluss-{n:03}")))
                .unwrap();
            zeilen_von(&f["erwartet"]["buchung"])
        })
        .collect()
}

fn zeilen_von(bu: &Value) -> Vec<BZeile> {
    let mut out = vec![];
    for seite in ["soll", "haben"] {
        for l in arr(bu, seite) {
            out.push(BZeile {
                konto: s(l, "konto").unwrap().into(),
                seite: seite.into(),
                betrag: b(l, "betrag").unwrap(),
            });
        }
    }
    out
}

pub(crate) fn anwenden(salden: &mut BTreeMap<String, Betrag>, z: &[BZeile]) {
    for l in z {
        let v = if l.seite == "soll" { l.betrag } else { -l.betrag };
        *salden.entry(l.konto.clone()).or_insert(Betrag::ZERO) += v;
    }
}

/// Compares the engine's lines with the catalog's Buchungssatz (order of lines free).
fn gleiche_buchung(ist: &[BZeile], soll: &Value) -> Result<(), String> {
    let mut a: Vec<_> = ist
        .iter()
        .map(|z| (z.seite.clone(), z.konto.clone(), z.betrag))
        .collect();
    let mut e: Vec<_> = zeilen_von(soll)
        .into_iter()
        .map(|z| (z.seite, z.konto, z.betrag))
        .collect();
    a.sort();
    e.sort();
    if a == e {
        Ok(())
    } else {
        Err(format!("booking {a:?}, expected {e:?}"))
    }
}

/// The result before income taxes: the Erfolgskonten without the position of the income taxes
/// (GuV 14), Erträge positive (kb abschlussbuchungen.md, section 9, Rechenweg step 1).
fn ergebnis_vor_steuern(plan: &mut Plan, salden: &BTreeMap<String, Betrag>) -> Betrag {
    let mut e = Betrag::ZERO;
    for (k, v) in salden {
        konto_aufnehmen(plan, k);
        let p = plan.konten[k].position.clone().unwrap_or_default();
        if p.starts_with("guv.") && p != "guv.14" {
            e -= *v;
        }
    }
    e
}

/// The Muster GmbH after the closing entries 1 to 7 (with `ersetzen` of one entry), and the tax
/// calculation on it.
fn muster_steuern(ersetzen: Option<(usize, Vec<BZeile>)>) -> (Betrag, steuern::Ergebnis) {
    let mut salden = muster_salden();
    for (n, z) in muster_buchungen().into_iter().enumerate().take(7) {
        match &ersetzen {
            Some((m, x)) if *m == n + 1 => anwenden(&mut salden, x),
            _ => anwenden(&mut salden, &z),
        }
    }
    let e = ergebnis_vor_steuern(&mut plan("skr04"), &salden);
    let erg = steuern::berechnen(
        &Eingaben {
            ergebnis_vor_ertragsteuern: e,
            hebesatz: Some(Betrag::from(400)),
            // The kb's Muster GmbH has no loss from earlier years (gewerbesteuer-erklaerung.md, Rechenschema).
            verlustvortrag: Some(Betrag::ZERO),
            fehlbetrag: Some(Betrag::ZERO),
            vorauszahlungen: Vorauszahlungen {
                koerperschaftsteuer: salden["7600"],
                solidaritaetszuschlag: salden["7608"],
                gewerbesteuer: salden["7610"],
            },
            ..Default::default()
        },
        &j26().saetze,
    );
    (e, erg)
}

/// The Bilanz and GuV of the Muster GmbH after the ten closing entries, from Reports 1: the opening
/// balances on the last day of 2025 (the comparison), the rest of the trial balance in 2026, the
/// closing entries on the Stichtag.
fn muster_basis() -> Basis {
    let mut p = plan("skr04");
    let eroeffnung: [(&str, Betrag); 9] = [
        ("0690", Betrag::from(1600)),
        ("1200", Betrag::from(11900)),
        ("1800", Betrag::from(45000)),
        ("2900", Betrag::from(-25000)),
        ("2970", Betrag::from(-10000)),
        ("3640", Betrag::from(-20000)),
        ("3730", Betrag::from(-1500)),
        ("3840", Betrag::from(-2000)),
        ("9000", Betrag::ZERO),
    ];
    let mut zeilen = vec![];
    let mut zeile = |datum: NaiveDate, konto: &str, saldo: Betrag, p: &mut Plan| {
        konto_aufnehmen(p, konto);
        zeilen.push(Zeile {
            datum,
            konto: konto.into(),
            soll: saldo.max(Betrag::ZERO),
            haben: (-saldo).max(Betrag::ZERO),
            kostenstelle: None,
            eb: false,
            sv: false,
            posten: None,
        });
    };
    let d25 = NaiveDate::from_ymd_opt(2025, 12, 31).unwrap();
    let d26 = NaiveDate::from_ymd_opt(2026, 6, 30).unwrap();
    let st = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    let mut rest = muster_salden();
    for (k, v) in eroeffnung {
        zeile(d25, k, v, &mut p);
        *rest.entry(k.into()).or_insert(Betrag::ZERO) -= v;
    }
    for (k, v) in &rest {
        zeile(d26, k, *v, &mut p);
    }
    for bu in muster_buchungen() {
        for l in bu {
            zeile(
                st,
                &l.konto,
                if l.seite == "soll" { l.betrag } else { -l.betrag },
                &mut p,
            );
        }
    }
    Basis {
        betrieb: Uuid::nil(),
        plan: p,
        zeilen,
        wj_monat: 1,
        z: Zeitraum {
            von: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            bis: st,
        },
        v: Some(Zeitraum {
            von: NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
            bis: d25,
        }),
        kostenstelle: None,
        einzelunternehmen: false,
    }
}

/// Positions of a tree in the catalog's notation ("A. Anlagevermögen" by its key "aktiva.A").
fn werte(k: &[Knoten], out: &mut BTreeMap<String, (Betrag, Betrag, String)>) {
    for n in k {
        out.insert(n.position.clone(), (n.wert, n.vergleich, n.bezeichnung.clone()));
        werte(&n.kinder, out);
    }
}

/// A node and every node below it.
fn alle_knoten(k: &Knoten) -> Vec<&Knoten> {
    std::iter::once(k)
        .chain(k.kinder.iter().flat_map(alle_knoten))
        .collect()
}

/// The key of a position in the catalog's text: "A.II. Sachanlagen" -> "A.II", "6 a) ..." -> "6.a".
fn schluessel_von(text: &str) -> String {
    let kopf = text.split_whitespace().next().unwrap_or_default();
    let mut k = kopf.trim_end_matches(['.', ')']).to_string();
    if let Some(buchstabe) = text
        .split_whitespace()
        .nth(1)
        .filter(|w| w.ends_with(')') && w.len() == 2)
    {
        k = format!("{k}.{}", &buchstabe[..1]);
    }
    k.replace(". ", ".")
}

fn bilanz_pruefen(seite: &str, ist: &BTreeMap<String, (Betrag, Betrag, String)>, e: &[Value], diff: &mut Vec<String>) {
    for p in e {
        let text = s(p, "posten").unwrap();
        let key = format!("{seite}.{}", schluessel_von(text));
        match ist.get(&key) {
            Some((w, v, _)) => {
                if b(p, "betrag") != Some(*w) {
                    diff.push(format!(
                        "{key}: engine {w}, expected {text} {}",
                        s(p, "betrag").unwrap()
                    ));
                }
                if let Some(x) = b(p, "vorjahr")
                    && x != *v
                {
                    diff.push(format!("{key} previous year: engine {v}, expected {x}"));
                }
            }
            None => diff.push(format!("no position {key} ({text})")),
        }
    }
}

pub fn fall(r: &Regeln, f: &Value) -> Result<(), String> {
    if s(f, "id").is_some_and(|id| id.starts_with("ja-fest-")) {
        return crate::katalog_feststellung::fall(f);
    }
    if let Some(x) = crate::katalog_jahreserklaerung::fall(r, f) {
        return x;
    }
    let id = s(f, "id").unwrap_or_default();
    let g = f.get("gegeben").ok_or("gegeben")?;
    let e = f.get("erwartet");
    let ablehnung = f.get("erwartet_ablehnung").is_some();
    let offen = s(f, "erwartet_status") == Some("nicht_berechenbar");
    let grenzen = crate::ausgaben::grenzen(r);
    let j = j26();
    let mut diff: Vec<String> = vec![];
    let wahl = |v: &Value| s(v, "wahl_des_jahres").and_then(crate::ausgaben::wahl);
    // The asset kinds of the catalog's descriptions, as the person picks them in the product.
    let kategorie = |text: &str| -> Option<&'static str> {
        let t = text.to_lowercase();
        if t.contains("notebook") || t.contains("computer") {
            Some("computerhardware")
        } else if t.contains("software") {
            Some("software")
        } else {
            None
        }
    };
    if let Some(x) = arten_fall(r, f) {
        return x;
    }
    match id {
        "ja-anlage-041" | "ja-anlage-042" | "ja-anlage-045" | "ja-anlage-001" | "ja-anlage-002" | "ja-anlage-003"
        | "ja-anlage-004" | "ja-anlage-005" | "ja-anlage-006" | "ja-anlage-007" | "ja-anlage-043" | "ja-anlage-044" => {
            return gwg_fall(r, f);
        }
        // Asked before a line is proposed as an expense (anlage::may_be_asset).
        "ja-anlage-060" | "ja-anlage-063" => {
            use decuma_buchhaltung::eingang::{Feld, ZeileFelder, Zustand};
            let e = e.ok_or("erwartet")?;
            let feld = |wert: Option<Betrag>| {
                wert.map(|wert| Feld {
                    wert,
                    zustand: Zustand::Gelesen,
                })
            };
            for z in arr(g, "zeilen") {
                // An earlier answer (6, 14) is a fact of the database: the server test
                // an_ongoing_service_is_asked_once_until_revoked.
                if z.get("fruehere_antwort").is_some() {
                    continue;
                }
                let key = match s(z, "kategorie").unwrap_or_default() {
                    "Bürobedarf" => "buerobedarf",
                    "Ausgabe ohne Steuerausweis" => "ohne_steuerausweis",
                    "Telefon und Internet" => "telefon_internet",
                    "Fachliteratur" => "fachliteratur",
                    "Berufskleidung" => "kleidung",
                    "Werbung" => "werbung",
                    "Waren aus einem anderen EU-Staat" => "wareneinkauf_eu",
                    "Versicherung" => "versicherung",
                    "Software" => "software_inland",
                    "Fremdleistung" => "fremdleistung_inland",
                    x => return Err(format!("no Kategorie for {x}")),
                };
                let line = ZeileFelder {
                    netto: feld(b(z, "netto")),
                    steuer: feld(b(z, "steuer")),
                    ..Default::default()
                };
                let asked = anlage::may_be_asset(
                    &anlage::AssetLine {
                        category: Some(key),
                        line: &line,
                        positions: &[],
                        incidental: Betrag::ZERO,
                        period: z.get("nur_befristetes_recht").and_then(Value::as_bool) == Some(true),
                        description: s(z, "beschreibung"),
                        to_euro: Some(Betrag::ONE),
                    },
                    grenzen.aufwand,
                );
                let soll = arr(e, "ergebnis").iter().find(|x| i(x, "nr") == i(z, "nr"));
                let soll = soll.and_then(|x| x.get("frage")?.as_bool());
                // A Kategorie the person chose is asked about when she answers the question for it, not
                // when she captures the Beleg herself (buchung.record).
                if s(z, "kategorie_gewaehlt_von") == Some("Person") {
                    diff.push(format!("line {:?}: the person's own capture asks nothing", i(z, "nr")));
                }
                if soll != Some(asked != anlage::MayBeAsset::No) {
                    diff.push(format!("line {:?}: {asked:?}", i(z, "nr")));
                }
            }
        }
        // A Fachliteratur line of complete books, each at most the limit with all incidental costs, is
        // not asked; volumes of a work, a Loseblattwerk or an e-book keep the rule on positions (064).
        // The proposal of the rule on positions counts all incidental costs against each position
        // (065). Both anlage::may_be_asset.
        "ja-anlage-064" | "ja-anlage-065" => {
            use decuma_buchhaltung::eingang::{Feld, PositionFelder, ZeileFelder, Zustand};
            let e = e.ok_or("erwartet")?;
            let category = match s(g, "kategorie") {
                Some("Fachliteratur") => "fachliteratur",
                Some("Bürobedarf") => "buerobedarf",
                x => return Err(format!("no Kategorie for {x:?}")),
            };
            let feld = |wert| Feld {
                wert,
                zustand: Zustand::Gelesen,
            };
            for z in arr(g, "zeilen") {
                let line = ZeileFelder {
                    netto: b(z, "netto").map(feld),
                    ..Default::default()
                };
                let positions: Vec<PositionFelder> = arr(z, "positionen")
                    .iter()
                    .map(|p| PositionFelder {
                        text: Feld {
                            wert: s(p, "text").unwrap_or_default().to_string(),
                            zustand: Zustand::Gelesen,
                        },
                        steuersatz: None,
                        brutto: b(p, "stueckpreis").map(|x| feld(x * Betrag::from(i(p, "menge").unwrap_or(1)))),
                        drink: None,
                    })
                    .collect();
                let asked = anlage::may_be_asset(
                    &anlage::AssetLine {
                        category: Some(category),
                        line: &line,
                        positions: &positions,
                        incidental: b(z, "versand_andere_zeile").unwrap_or_default(),
                        period: false,
                        description: None,
                        to_euro: Some(Betrag::ONE),
                    },
                    grenzen.aufwand,
                );
                let soll = arr(e, "ergebnis").iter().find(|x| i(x, "nr") == i(z, "nr"));
                let soll = soll.map(|x| match (x.get("frage").and_then(Value::as_bool), s(x, "vorschlag")) {
                    (Some(false), _) => anlage::MayBeAsset::No,
                    (_, Some("keiner")) => anlage::MayBeAsset::Ask { proposed: None },
                    _ => anlage::MayBeAsset::Ask {
                        proposed: Some(anlage::CONSUMPTION),
                    },
                });
                if soll != Some(asked) {
                    diff.push(format!("line {:?}: {asked:?}", i(z, "nr")));
                }
            }
        }
        // The uniform choice of the year is enforced (§ 6 Abs. 2a Satz 5 EStG).
        "ja-anlage-008" => {
            let vorhanden = arr(g, "vorhanden")
                .iter()
                .find_map(|v| s(v, "behandlung").and_then(crate::ausgaben::wahl));
            let neu = &g["neu"];
            let ak = b(neu, "anschaffungskosten").ok_or("ak")?;
            return match verzeichnis::behandeln(
                anlage::Kosten::netto(ak),
                vorhanden,
                Some(true),
                s(neu, "gewuenscht").and_then(crate::ausgaben::wahl),
                &grenzen,
            ) {
                Err(Frage::WahlFestgelegt { .. }) if ablehnung => Ok(()),
                x => Err(format!("engine {x:?}, expected the refusal")),
            };
        }
        // The limit applies to the cost without deductible Vorsteuer (§ 9b Abs. 1 EStG).
        "ja-anlage-009" | "ja-anlage-010" => {
            let e = e.ok_or("erwartet")?;
            let re = &g["rechnung"];
            let voll = s(g, "vorsteuerabzug") == Some("voll");
            let kosten = gebucht(r, "VST_19", b(re, "netto").ok_or("netto")?, voll, None)?;
            let ak = kosten.anschaffungskosten;
            let beh =
                verzeichnis::behandeln(kosten, wahl(g), Some(true), None, &grenzen).map_err(|x| format!("{x:?}"))?;
            if b(e, "anschaffungskosten") != Some(ak) {
                diff.push(format!("cost {ak}"));
            }
            let name = if beh == Behandlung::Anlage {
                "Abschreibung über die Nutzungsdauer"
            } else {
                "Sofortabzug"
            };
            if s(e, "behandlung") != Some(name) {
                diff.push(format!("treatment {beh:?}"));
            }
        }
        // A Mandant without Vorsteuerabzug: the limits on the Nettowert, the amounts with the tax that
        // is not deductible (R 9b Abs. 1 Satz 1, Abs. 2 Satz 1 und 2 EStR; § 9b Abs. 1 EStG).
        "ja-anlage-059" => {
            let e = e.ok_or("erwartet")?;
            for (re, ex) in arr(g, "rechnungen").iter().zip(arr(e, "ergebnis")) {
                let nr = i(re, "nr").unwrap_or_default();
                // What the engine books for the invoice (journal::ableiten) and the Kosten it reads
                // from those lines (anlage::kosten_der_zeile, as asset.create does).
                let netto = b(re, "netto").or(b(re, "gesamt")).ok_or("netto")?;
                let kosten = match (s(re, "aussteller"), s(re, "art"), b(re, "vorsteuerabzug_anteil")) {
                    (Some(_), _, _) => gebucht(r, "VST_KEINE", netto, false, b(re, "steuer"))?,
                    (_, Some(_), _) => gebucht(r, "IGE_19", netto, false, None)?,
                    // Part deductible: posted by hand, the deductible half as Vorsteuer.
                    (_, _, Some(anteil)) => {
                        let st = b(re, "steuer").ok_or("steuer")?;
                        let ab = st * anteil / Betrag::from(100);
                        let rolle = |x: &str| Some(x.to_string());
                        anlage::kosten_der_zeile(
                            &[
                                ("0670".into(), netto, rolle("basis")),
                                ("1406".into(), ab, rolle("vorsteuer")),
                                ("0670".into(), st - ab, rolle("nicht_abziehbar")),
                            ],
                            0,
                        )
                    }
                    _ => gebucht(r, "VST_19", netto, false, None)?,
                };
                let ak = kosten.anschaffungskosten;
                if b(ex, "nettowert") != Some(kosten.nettowert) {
                    diff.push(format!("{nr}: Nettowert {}", kosten.nettowert));
                }
                let beh = verzeichnis::behandeln(kosten, wahl(re), Some(true), None, &grenzen)
                    .map_err(|x| format!("{nr}: {x:?}"))?;
                let name = match beh {
                    Behandlung::Aufwand => "Aufwand",
                    Behandlung::Gwg => "Sofortabzug",
                    Behandlung::Sammelposten => "Sammelposten",
                    Behandlung::Anlage => "Abschreibung über die Nutzungsdauer",
                };
                if s(ex, "behandlung") != Some(name) {
                    diff.push(format!("{nr}: treatment {beh:?}"));
                }
                if ex
                    .get("verzeichnis")
                    .and_then(Value::as_bool)
                    .is_some_and(|v| v != verzeichnis::verzeichnisse(beh).1)
                {
                    diff.push(format!("{nr}: register"));
                }
                if b(ex, "betrag").or(b(ex, "anschaffungskosten")).is_some_and(|x| x != ak) {
                    diff.push(format!("{nr}: amount {ak}"));
                }
                if b(ex, "aufloesung_je_jahr").is_some_and(|x| x != anlage::aufloesung(ak, 2026, 2026, grenzen.rundung))
                {
                    diff.push(format!("{nr}: dissolution"));
                }
            }
        }
        // Whether a part is usable on its own is the person's answer; without it nothing is booked.
        "ja-anlage-011" => {
            let w = &g["wirtschaftsgut"];
            let selbst = s(w, "art").map(|a| a.contains("selbständig nutzbar"));
            return match verzeichnis::behandeln(
                anlage::Kosten::netto(b(w, "anschaffungskosten").ok_or("ak")?),
                wahl(g),
                selbst,
                None,
                &grenzen,
            ) {
                Err(Frage::SelbstaendigNutzbar) if ablehnung => Ok(()),
                x => Err(format!("engine {x:?}, expected the Rückfrage")),
            };
        }
        // Linear plans (§ 7 Abs. 1 Satz 1, 2 and 4 EStG).
        "ja-anlage-012" | "ja-anlage-013" | "ja-anlage-014" | "ja-anlage-015" | "ja-anlage-016" | "ja-anlage-022"
        | "ja-anlage-017" | "ja-anlage-018" | "ja-anlage-019" => {
            let e = e.ok_or("erwartet")?;
            let w = &g["wirtschaftsgut"];
            let ak = b(w, "anschaffungskosten").ok_or("ak")?;
            let lieferung = tag(w, "lieferung").ok_or("lieferung")?;
            let entscheidung = s(g, "entscheidung_des_nutzers").unwrap_or_default();
            let vorschlag = s(w, "beschreibung").and_then(kategorie).and_then(|k| j.vorschlag(k));
            let jahre = match i(g, "nutzungsdauer_jahre") {
                Some(n) => n as u32,
                None => {
                    let (n, h, _) = verzeichnis::nutzungsdauer(vorschlag, None).map_err(|x| format!("{x:?}"))?;
                    if let Some(x) = i(e, "vorschlag_nutzungsdauer_jahre")
                        && x != n as i64
                    {
                        diff.push(format!("proposal {n}"));
                    }
                    if let Some(x) = s(e, "herkunft_nutzungsdauer")
                        && (h != Herkunft::BmfComputer || vorschlag.map(|v| v.herkunft.as_str()) != Some(x))
                    {
                        diff.push(format!("origin {h:?}"));
                    }
                    n
                }
            };
            let voll = entscheidung.contains("volle Abschreibung");
            if voll && !vorschlag.is_some_and(|v| v.voll_im_ersten_jahr_zulaessig) {
                diff.push("full first year without the letter".into());
            }
            let a = Linear {
                anschaffungskosten: ak,
                lieferung,
                jahre,
                voll_im_ersten_jahr: voll,
            };
            let varianten: Vec<(&str, anlage::Rundung)> = if e.get("variante_kaufmaennisch").is_some() {
                vec![
                    ("variante_kaufmaennisch", anlage::Rundung::Kaufmaennisch),
                    ("variante_abgeschnitten", anlage::Rundung::Abgeschnitten),
                ]
            } else {
                vec![("", j.rundung)]
            };
            for (v, rundung) in varianten {
                let ex = if v.is_empty() { e } else { &e[v] };
                let p = afa::plan(&a, 1, rundung);
                for z in arr(ex, "plan") {
                    let y = i(z, "jahr").ok_or("jahr")? as i32;
                    let ist = p.iter().find(|x| x.jahr == y);
                    if ist.map(|x| (x.afa, x.buchwert)) != Some((b(z, "afa").unwrap(), b(z, "buchwert").unwrap())) {
                        diff.push(format!("{v} {y}: engine {ist:?}"));
                    }
                }
                if let Some(x) = b(ex, "summe_afa")
                    && p.iter().map(|x| x.afa).sum::<Betrag>() != x
                {
                    diff.push(format!("{v} sum"));
                }
                if let Some(x) = b(ex, "jahresbetrag")
                    && x != ak / Betrag::from(jahre)
                {
                    diff.push("yearly amount".into());
                }
                for (k, x) in ex.as_table().into_iter().flatten() {
                    let jahr_von = |p: &str| k.strip_prefix(p).and_then(|y| y.parse::<i32>().ok());
                    if let Some(y) = jahr_von("afa_") {
                        let ist = afa::im_jahr(&p, y);
                        if x.as_str().and_then(|x| x.parse().ok()) != Some(ist) {
                            diff.push(format!("{v} {k}: engine {ist}"));
                        }
                    } else if let Some(y) = jahr_von("buchwert_") {
                        let ist = afa::buchwert(&a, &p, y);
                        if x.as_str().and_then(|x| x.parse().ok()) != Some(ist) {
                            diff.push(format!("{v} {k}: engine {ist}"));
                        }
                    }
                }
                if let Some(m) = i(ex, "volle_monate_davor")
                    && (m as u32) != (lieferung.format("%m").to_string().parse::<u32>().unwrap() - 1)
                {
                    diff.push("months before".into());
                }
                if let Some(m) = s(ex, "anschaffungsmonat")
                    && lieferung.format("%Y-%m").to_string() != m
                {
                    diff.push("month of acquisition".into());
                }
            }
            // Hardware and Software with one year: a register entry, no GWG, no pool.
            let beh = verzeichnis::behandeln(anlage::Kosten::netto(ak), None, Some(true), None, &grenzen)
                .unwrap_or(Behandlung::Anlage);
            let (bestand, gwg) = verzeichnis::verzeichnisse(beh);
            for (k, ist) in [
                ("bestandsverzeichnis", bestand),
                ("geringwertiges_wirtschaftsgut", gwg),
                ("sammelposten", beh == Behandlung::Sammelposten),
            ] {
                if e.get(k).and_then(Value::as_bool).is_some_and(|x| x != ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
        }
        // A deviation from the one year of the letter: the product asks the years and keeps the
        // origin "eigene Schätzung"; it never takes three years from the former table position.
        "ja-anlage-020" => {
            let w = &g["wirtschaftsgut"];
            let v = s(w, "beschreibung").and_then(kategorie).and_then(|k| j.vorschlag(k));
            return match verzeichnis::nutzungsdauer(v, Some((0, Herkunft::EigeneSchaetzung, ""))) {
                Err(Frage::Nutzungsdauer) if ablehnung && v.is_some() => Ok(()),
                x => Err(format!("engine {x:?}, expected the Rückfrage")),
            };
        }
        "ja-anlage-021" => {
            for v in arr(e.ok_or("erwartet")?, "vorschlag") {
                let name = s(v, "wirtschaftsgut").unwrap();
                let ist = j.nutzungsdauer.iter().find(|x| x.bezeichnung.as_deref() == Some(name));
                if ist.map(|x| (x.fundstelle.as_str(), x.jahre as i64))
                    != Some((s(v, "fundstelle").unwrap(), i(v, "jahre").unwrap()))
                {
                    diff.push(format!("{name}: engine {ist:?}"));
                }
            }
        }
        // A server: no proposal, the person decides between the two readings.
        "ja-anlage-023" => {
            let v = s(&g["wirtschaftsgut"], "beschreibung")
                .and_then(kategorie)
                .and_then(|k| j.vorschlag(k));
            return match verzeichnis::nutzungsdauer(v, None) {
                Err(Frage::Nutzungsdauer) if offen => Ok(()),
                x => Err(format!("engine {x:?}, expected no useful life")),
            };
        }
        // A changed useful life after Abschreibung is posted is refused (asset.update_useful_life);
        // the kb has no rule for it. Checked by the Command: crates/decuma-server/tests/jahresabschluss.rs.
        "ja-anlage-024" | "ja-wechsel-004" | "ja-wechsel-007" | "ja-wechsel-009" | "ja-wechsel-010"
        | "ja-wechsel-011" | "ja-wechsel-012" | "ja-wechsel-013" | "ja-wechsel-014" => {
            return Err("checked by a Command against the database".into());
        }
        // Buildings and other assets that are not movable are not served (ticket #131, list of
        // unsupported cases): the product refuses, it computes nothing.
        "ja-anlage-033" | "ja-anlage-040" => {
            return if offen { Ok(()) } else { Err("expected open".into()) };
        }
        // Abgang during the year: the share up to the day is offered for confirmation, never as a
        // rule; the candidates of the kb are the engine's candidates.
        "ja-anlage-034" => {
            let w = &g["wirtschaftsgut"];
            let a = Linear {
                anschaffungskosten: b(w, "anschaffungskosten").unwrap(),
                lieferung: tag(w, "lieferung").unwrap(),
                jahre: i(w, "nutzungsdauer_jahre").unwrap() as u32,
                voll_im_ersten_jahr: false,
            };
            let ab = &g["abgang"];
            let x = verzeichnis::abgang(
                &a,
                None,
                &[],
                1,
                j,
                tag(ab, "datum").unwrap(),
                b(ab, "erloes_netto").unwrap(),
                None,
            );
            let k = verzeichnis::abgang_kandidaten(&a, None, &[], 1, j, tag(ab, "datum").unwrap());
            if !x.frage || x.afa.is_some() || !offen {
                diff.push("the share is not asked without a preselected answer".into());
            }
            let dt = tag(ab, "datum").unwrap();
            if k.iter().any(|(z, _)| {
                let (x, rest) = afa::bis_abgang(&a, None, &[], 1, j.rundung, dt, *z);
                x + rest != b(w, "buchwert_zum_2026_12_31").unwrap()
            }) {
                diff.push("afa + book value".into());
            }
            let monate: Vec<Betrag> = k
                .iter()
                .filter(|(z, _)| *z != Zeitanteil::Tage)
                .map(|(_, b)| *b)
                .collect();
            if monate != [Betrag::new(33333, 2), Betrag::new(41667, 2)] {
                diff.push(format!("candidates {k:?}"));
            }
        }
        // The person's own setting decides the share of the year; both answers of the kb.
        "ja-anlage-046" => {
            let e = e.ok_or("erwartet")?;
            let w = &g["wirtschaftsgut"];
            let a = Linear {
                anschaffungskosten: b(w, "anschaffungskosten").unwrap(),
                lieferung: tag(w, "lieferung").unwrap(),
                jahre: i(w, "nutzungsdauer_jahre").unwrap() as u32,
                voll_im_ersten_jahr: false,
            };
            let ab = &g["abgang"];
            let (t, erl) = (tag(ab, "datum").unwrap(), b(ab, "erloes_netto").unwrap());
            if !verzeichnis::abgang(&a, None, &[], 1, j, t, erl, None).frage || s(e, "art") != Some("gefragt") {
                diff.push("not asked".into());
            }
            for x in arr(e, "ergebnis") {
                let z = if s(x, "einstellung").unwrap().contains("einschließlich") {
                    Zeitanteil::MonateMitAbgangsmonat
                } else {
                    Zeitanteil::MonateOhneAbgangsmonat
                };
                let y = verzeichnis::abgang(&a, None, &[], 1, j, t, erl, Some(z));
                if (y.afa, y.restbuchwert, Some(y.ertrag))
                    != (b(x, "afa_2027"), b(x, "restbuchwert_aufwand"), b(x, "ertrag"))
                    || y.afa.unwrap() + y.restbuchwert.unwrap() != b(e, "summe_afa_und_restbuchwert").unwrap()
                {
                    diff.push(format!("{z:?}: engine {y:?}"));
                }
            }
        }
        "ja-anlage-035" => {
            let e = e.ok_or("erwartet")?;
            let w = &g["wirtschaftsgut"];
            let a = Linear {
                anschaffungskosten: b(w, "anschaffungskosten").unwrap(),
                lieferung: tag(w, "lieferung").unwrap(),
                jahre: 3,
                voll_im_ersten_jahr: false,
            };
            let ab = &g["abgang"];
            let t = tag(ab, "datum").unwrap();
            let x = verzeichnis::abgang(&a, None, &[], 1, j, t, b(ab, "erloes_netto").unwrap(), None);
            let anl = Anlage {
                bezeichnung: "Notebook".into(),
                konto: "0690".into(),
                behandlung: "anlage".into(),
                anschaffungskosten: a.anschaffungskosten,
                lieferung: a.lieferung,
                jahre: Some(3),
                voll_im_ersten_jahr: false,
                abgang: Some(t),
                zeitanteil: None,
                ..Default::default()
            };
            let sp = verzeichnis::spiegel("aktiva.A.II.3", &[anl], 2028, j, 1, grenzen.rundung, false);
            for (k, ist) in [
                ("afa_2028", x.afa.unwrap_or(Betrag::ONE)),
                ("restbuchwert_aufwand", x.restbuchwert.unwrap_or(Betrag::ONE)),
                ("ertrag", x.ertrag),
                ("anlagenspiegel_abgang_anschaffungskosten", sp.abgaenge),
                ("anlagenspiegel_abgang_abschreibungen", sp.abschreibungen_abgaenge),
            ] {
                if b(e, k) != Some(ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
            if x.frage || tag(e, "tag_des_abgangs") != Some(t) {
                diff.push("Abgang".into());
            }
        }
        "ja-anlage-036" => {
            let e = e.ok_or("erwartet")?;
            let w = &g["wirtschaftsgut"];
            let anl = Anlage {
                bezeichnung: "Notebook".into(),
                konto: "0690".into(),
                behandlung: "anlage".into(),
                anschaffungskosten: b(w, "anschaffungskosten").unwrap(),
                lieferung: tag(w, "lieferung").unwrap(),
                jahre: Some(3),
                voll_im_ersten_jahr: false,
                abgang: None,
                zeitanteil: None,
                ..Default::default()
            };
            let sp = verzeichnis::spiegel(
                "aktiva.A.II.3",
                std::slice::from_ref(&anl),
                2028,
                j,
                1,
                grenzen.rundung,
                false,
            );
            let (bestand, _) = verzeichnis::verzeichnisse(anl.behandlung());
            if !bestand
                || sp.anschaffungskosten_ende != anl.anschaffungskosten
                || Some(sp.buchwert_ende) != b(e, "bilanzwert")
            {
                diff.push(format!("engine {sp:?}"));
            }
        }
        // A pool is not reduced by an Abgang (§ 6 Abs. 2a Satz 3 EStG).
        "ja-anlage-037" => {
            let e = e.ok_or("erwartet")?;
            let sp = &g["sammelposten"];
            let (bj, summe) = (i(sp, "jahr_der_bildung").unwrap() as i32, b(sp, "zugang").unwrap());
            let ab = &g["abgang"];
            for (k, ist) in [
                ("aufloesung_2027", anlage::aufloesung(summe, bj, 2027, grenzen.rundung)),
                ("aufloesung_2028", anlage::aufloesung(summe, bj, 2028, grenzen.rundung)),
                (
                    "bestand_sammelposten_2027",
                    anlage::buchwert(summe, bj, 2027, grenzen.rundung),
                ),
                ("restbuchwert_aufwand", Betrag::ZERO),
                ("ertrag", b(ab, "erloes_netto").unwrap()),
            ] {
                if b(e, k) != Some(ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
        }
        "ja-anlage-038" => {
            let e = e.ok_or("erwartet")?;
            for v in arr(e, "verzeichnisse") {
                let nr = i(v, "nr").unwrap();
                let w = arr(g, "wirtschaftsgueter")
                    .iter()
                    .find(|w| i(w, "nr") == Some(nr))
                    .unwrap();
                let text = s(w, "beschreibung").unwrap();
                let beh = if text.contains("Sammelposten") {
                    Behandlung::Sammelposten
                } else if text.contains("Sofortabzug") {
                    Behandlung::Gwg
                } else {
                    Behandlung::Anlage
                };
                let ist = verzeichnis::verzeichnisse(beh);
                if (
                    v["bestandsverzeichnis"].as_bool(),
                    v["verzeichnis_geringwertige"].as_bool(),
                ) != (Some(ist.0), Some(ist.1))
                {
                    diff.push(format!("{nr}: engine {ist:?}"));
                }
            }
        }
        // The Anlagenspiegel of the worked example; the one open presentation question is a parameter.
        "ja-anlage-039" => {
            let e = e.ok_or("erwartet")?;
            let anl = vec![
                Anlage {
                    bezeichnung: "Notebook".into(),
                    konto: "0690".into(),
                    behandlung: "anlage".into(),
                    anschaffungskosten: Betrag::from(2400),
                    lieferung: NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
                    jahre: Some(3),
                    voll_im_ersten_jahr: false,
                    abgang: None,
                    zeitanteil: None,
                    ..Default::default()
                },
                Anlage {
                    bezeichnung: "Server".into(),
                    konto: "0690".into(),
                    behandlung: "anlage".into(),
                    anschaffungskosten: Betrag::from(3000),
                    lieferung: NaiveDate::from_ymd_opt(2026, 7, 1).unwrap(),
                    jahre: Some(3),
                    voll_im_ersten_jahr: false,
                    abgang: None,
                    zeitanteil: None,
                    ..Default::default()
                },
                Anlage {
                    bezeichnung: "Bürostuhl".into(),
                    konto: "0670".into(),
                    behandlung: "gwg".into(),
                    anschaffungskosten: Betrag::from(600),
                    lieferung: NaiveDate::from_ymd_opt(2026, 5, 12).unwrap(),
                    jahre: None,
                    voll_im_ersten_jahr: false,
                    abgang: None,
                    zeitanteil: None,
                    ..Default::default()
                },
            ];
            // The setting of the Mandant without a value: no Abgang (default).
            let sp = verzeichnis::spiegel("aktiva.A.II.3", &anl, 2026, j, 1, grenzen.rundung, false);
            for (k, ist) in [
                ("anschaffungskosten_beginn", sp.anschaffungskosten_beginn),
                ("zugaenge", sp.zugaenge),
                ("abschreibungen_kumuliert_beginn", sp.abschreibungen_beginn),
                ("abschreibungen_des_geschaeftsjahrs", sp.abschreibungen_jahr),
                ("buchwert_ende", sp.buchwert_ende),
                ("buchwert_vorjahr", sp.buchwert_vorjahr),
            ] {
                if b(e, k) != Some(ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
            if !diff.is_empty() {
                return Err(format!("computed part: {}", diff.join("; ")));
            }
            // A setting with a default, no Rückfrage (the row has no question); the other variant
            // with the setting.
            let mit = verzeichnis::spiegel("aktiva.A.II.3", &anl, 2026, j, 1, grenzen.rundung, true);
            let d = &e["darstellung_des_sofortabzugs"];
            if s(d, "vorgabe") != Some("ohne Abgang")
                || d.get("rueckfrage").and_then(Value::as_bool) != Some(false)
                || (sp.anschaffungskosten_ende, sp.abschreibungen_ende) != (Betrag::from(6000), Betrag::from(2700))
                || (mit.anschaffungskosten_ende, mit.abschreibungen_ende, mit.buchwert_ende)
                    != (Betrag::from(5400), Betrag::from(2100), sp.buchwert_ende)
            {
                diff.push(format!("open field: engine {sp:?} / {mit:?}"));
            }
        }
        id if id.starts_with("ja-anlage-0") && (25..=32).contains(&id[10..].parse::<u32>().unwrap_or(0)) => {
            return Err("Not built: degressive Abschreibung and the schedule for electric vehicles are not offered (ticket #131, unsupported cases)".into());
        }

        // ---------- Abschlussbuchungen ----------
        "ja-abschluss-001" => {
            let e = e.ok_or("erwartet")?;
            let mut zeilen = vec![];
            let mut rechnung = vec![];
            for a in arr(g, "anlagen") {
                let l = Linear {
                    anschaffungskosten: b(a, "anschaffungskosten").unwrap(),
                    lieferung: tag(a, "lieferung").unwrap(),
                    jahre: i(a, "nutzungsdauer_jahre").unwrap() as u32,
                    voll_im_ersten_jahr: false,
                };
                let p = afa::plan(&l, 1, j.rundung);
                let x = afa::im_jahr(&p, 2026);
                let zwoelftel = if afa::wj_jahr(l.lieferung, 1) == 2026 {
                    13 - l.lieferung.format("%m").to_string().parse::<u32>().unwrap()
                } else {
                    12
                };
                rechnung.push(buchungen::afa_rechnung(
                    s(a, "beschreibung").unwrap(),
                    l.anschaffungskosten,
                    l.jahre,
                    zwoelftel,
                    x,
                ));
                zeilen.extend(buchungen::aufwand_an(&j.konten.abschreibung_sachanlagen, "0690", x));
            }
            let summe = |seite: &str, k: &str| -> Betrag {
                zeilen
                    .iter()
                    .filter(|z| z.seite == seite && z.konto == k)
                    .map(|z| z.betrag)
                    .sum()
            };
            let ab = &j.konten.abschreibung_sachanlagen;
            let zus = buchungen::aufwand_an(ab, "0690", summe("soll", ab));
            diff.extend(gleiche_buchung(&zus, &e["buchung"]).err());
            let soll: Vec<String> = arr(e, "rechnung")
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect();
            if rechnung != soll {
                diff.push(format!("sheet {rechnung:?}"));
            }
            if s(e, "art") != Some("berechnet") || s(e, "beleg") != Some("AfA-Plan") {
                diff.push("kind".into());
            }
        }
        "ja-abschluss-002" => {
            let e = e.ok_or("erwartet")?;
            let w = &g["wirtschaftsgut"];
            let (bestand, aufwand) = Behandlung::Gwg.konten().unwrap();
            if s(w, "konto") != Some(bestand) {
                diff.push("asset Konto".into());
            }
            diff.extend(
                gleiche_buchung(
                    &buchungen::aufwand_an(aufwand, bestand, b(w, "anschaffungskosten").unwrap()),
                    &e["buchung"],
                )
                .err(),
            );
        }
        "ja-abschluss-003" | "ja-abschluss-017" => {
            let e = e.ok_or("erwartet")?;
            let be = &g["beleg"];
            let netto = b(be, "netto").unwrap();
            let st = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
            let (nach, _, betrag) = buchungen::rechnungsabgrenzung(
                netto,
                tag(be, "leistungszeitraum_von").unwrap(),
                tag(be, "leistungszeitraum_bis").unwrap(),
                st,
            )
            .ok_or("no deferral")?;
            let konto = s(be, "konto").unwrap_or("6400");
            let z = vec![
                buchungen::soll(&j.konten.rechnungsabgrenzung_aktiv, betrag),
                buchungen::haben(konto, betrag),
            ];
            if let Some(m) = i(e, "monate_nach_dem_stichtag")
                && m != nach as i64
            {
                diff.push(format!("months {nach}"));
            }
            if let Some(bu) = e.get("buchung") {
                diff.extend(gleiche_buchung(&z, bu).err());
            }
            if let Some(x) = b(e, "abgrenzung")
                && x != betrag
            {
                diff.push(format!("amount {betrag}"));
            }
            let klein = j
                .eintraege
                .iter()
                .find(|x| x["schluessel"] == "rechnungsabgrenzung_kleinbetrag")
                .unwrap()["betrag"]
                .as_str()
                .unwrap()
                .parse::<Betrag>()
                .unwrap();
            let markiert = netto <= klein;
            if markiert != !arr(e, "markiert").is_empty() {
                diff.push(format!("flag {:?}: {markiert}", Markierung::VerzichtKleinbetrag));
            }
        }
        "ja-abschluss-016" => {
            // Without the Leistungszeitraum on the Beleg nothing is deferred; the period is asked.
            let be = &g["beleg"];
            return if tag(be, "leistungszeitraum_von").is_none() && ablehnung {
                Ok(())
            } else {
                Err("expected the Rückfrage".into())
            };
        }
        // The Einzelwertberichtigung on the net amount, decided by the person; no tax correction.
        "ja-abschluss-004" => {
            let e = e.ok_or("erwartet")?;
            let fo = &g["forderung"];
            let n = if s(g, "entscheidung_des_nutzers").is_some_and(|x| x.contains("Nettobetrag")) {
                b(fo, "netto").unwrap()
            } else {
                return Err("no decision".into());
            };
            let z = buchungen::aufwand_an(
                &j.konten.einzelwertberichtigung_bildung,
                &j.konten.einzelwertberichtigung,
                n,
            );
            diff.extend(gleiche_buchung(&z, &e["buchung"]).err());
            if s(e, "art") != Some("gefragt") || e["umsatzsteuer_berichtigung"].as_bool() != Some(false) {
                diff.push("kind or tax".into());
            }
        }
        // The final loss of a receivable that carries an Einzelwertberichtigung, in both charts.
        "ja-abschluss-022" | "ja-abschluss-023" => {
            let e = e.ok_or("erwartet")?;
            let fo = &g["forderung"];
            let (brutto, _netto, steuer, ewb) = (
                b(fo, "brutto").unwrap(),
                b(fo, "netto").unwrap(),
                b(fo, "steuer").unwrap(),
                b(fo, "einzelwertberichtigung").unwrap(),
            );
            let gezahlt: Betrag = arr(g, "ereignisse")
                .iter()
                .filter(|x| s(x, "art") == Some("Zahlungseingang"))
                .filter_map(|x| b(x, "betrag"))
                .sum();
            let rest_brutto = brutto - gezahlt;
            let rest_steuer = (steuer * rest_brutto / brutto).round_dp(2);
            let rest_netto = rest_brutto - rest_steuer;
            let k = &j.konten;
            let ust: String = r
                .regel("UST_19")
                .and_then(|x| x.konto_steuer.clone())
                .unwrap_or_else(|| "3806".into());
            let (aus, aufl) = buchungen::ausfall_mit_wertberichtigung(
                rest_netto,
                rest_steuer,
                ewb,
                (
                    &k.einzelwertberichtigung,
                    &k.forderungsverlust_19,
                    &ust,
                    "1200",
                    &k.einzelwertberichtigung_aufloesung,
                ),
            );
            let mut ist = vec![];
            if gezahlt > Betrag::ZERO {
                ist.push(vec![
                    buchungen::soll("1800", gezahlt),
                    buchungen::haben("1200", gezahlt),
                ]);
            }
            ist.push(aus.clone());
            if !aufl.is_empty() {
                ist.push(aufl.clone());
            }
            for (feld, skr03) in [("buchungen_skr04", false), ("buchungen_skr03", true)] {
                let soll = arr(e, feld);
                if soll.len() != ist.len() {
                    diff.push(format!("{feld}: {} bookings, expected {}", ist.len(), soll.len()));
                    continue;
                }
                for (z, x) in ist.iter().zip(soll) {
                    let z: Vec<BZeile> = z
                        .iter()
                        .map(|l| BZeile {
                            konto: if skr03 {
                                crate::katalog_jahresabschluss::skr03(r, &l.konto).unwrap_or_default()
                            } else {
                                l.konto.clone()
                            },
                            ..l.clone()
                        })
                        .collect();
                    diff.extend(gleiche_buchung(&z, x).err().map(|d| format!("{feld}: {d}")));
                }
            }
            let verlust = rest_netto - ewb.min(rest_netto);
            for (key, w) in [
                ("aufwand_2027", verlust),
                ("forderungsverlust_2027", verlust),
                ("ertrag_aus_herabsetzung_2027", ewb - ewb.min(rest_netto)),
                ("einzelwertberichtigung_danach", Betrag::ZERO),
            ] {
                if b(e, key).is_some_and(|x| x != w) {
                    diff.push(format!("{key}: engine {w}"));
                }
            }
            let u = &e["umsatzsteuer"];
            if (b(u, "bemessungsgrundlage"), b(u, "steuer")) != (Some(-rest_netto), Some(-rest_steuer)) {
                diff.push(format!("Umsatzsteuer {rest_netto} {rest_steuer}"));
            }
        }
        "ja-abschluss-005" => {
            let e = e.ok_or("erwartet")?;
            let art = &j.rueckstellungen[0];
            let z = buchungen::aufwand_an(&art.aufwand, &art.rueckstellung, b(&g["eingabe"], "betrag").unwrap());
            diff.extend(gleiche_buchung(&z, &e["buchung"]).err());
            if s(e, "art") != Some("gefragt") {
                diff.push("kind".into());
            }
        }
        "ja-abschluss-006" => {
            let e = e.ok_or("erwartet")?;
            let d = &g["darlehen"];
            let z = buchungen::zinsen(b(d, "betrag").unwrap(), b(d, "zins_prozent").unwrap());
            let k = s(d, "konto").unwrap();
            let zeilen = buchungen::aufwand_an(&j.konten.zinsaufwand_darlehen, k, z);
            diff.extend(gleiche_buchung(&zeilen, &e["buchung"]).err());
            let mut salden = muster_salden();
            anwenden(&mut salden, &zeilen);
            if b(e, "saldo_3640_danach").map(|x| -x) != salden.get(k).copied() {
                diff.push("balance after".into());
            }
            if arr(e, "markiert").len() != 1 {
                diff.push(format!("flag {:?}", Markierung::Fremdueblichkeit));
            }
        }
        "ja-abschluss-007" => {
            let e = e.ok_or("erwartet")?;
            let salden: Vec<(String, Betrag)> = g["salden"]
                .as_table()
                .unwrap()
                .iter()
                .map(|(k, v)| {
                    let t = v.as_str().unwrap();
                    let x: Betrag = t.split(' ').next().unwrap().parse().unwrap();
                    (k.clone(), if t.ends_with("Haben") { -x } else { x })
                })
                .collect();
            let (z, rest) = buchungen::umsatzsteuer_abschluss(&salden, &j.konten.umsatzsteuer_jahr);
            diff.extend(gleiche_buchung(&z, &e["buchung"]).err());
            if b(e, "restschuld") != Some(rest) {
                diff.push(format!("rest {rest}"));
            }
        }
        "ja-abschluss-008" | "ja-abschluss-009" | "ja-abschluss-010" => {
            let e = e.ok_or("erwartet")?;
            let (steuer, aufwand, rueck) = match id {
                "ja-abschluss-008" => (
                    "gewerbesteuer",
                    &j.konten.gewerbesteuer,
                    &j.konten.gewerbesteuer_rueckstellung,
                ),
                "ja-abschluss-009" => (
                    "koerperschaftsteuer",
                    &j.konten.koerperschaftsteuer,
                    &j.konten.koerperschaftsteuer_rueckstellung,
                ),
                _ => (
                    "solidaritaetszuschlag",
                    &j.konten.solidaritaetszuschlag,
                    &j.konten.solidaritaetszuschlag_rueckstellung,
                ),
            };
            // The engine computes the tax itself from the Muster GmbH after entries 1 to 7.
            let (_, erg) = muster_steuern(None);
            let ist = match steuer {
                "gewerbesteuer" => erg.gewerbesteuer.unwrap().steuer.unwrap_or_default(),
                "koerperschaftsteuer" => erg.koerperschaftsteuer.unwrap(),
                _ => erg.solidaritaetszuschlag.unwrap(),
            };
            if b(g, steuer) != Some(ist) {
                diff.push(format!("{steuer}: engine {ist}"));
            }
            let z = buchungen::aufwand_an(aufwand, rueck, ist - b(g, "vorauszahlungen").unwrap());
            diff.extend(gleiche_buchung(&z, &e["buchung"]).err());
            if (s(e, "art"), s(e, "kennzeichnung")) != (Some("gefragt"), Some("vorläufig")) {
                diff.push("kind".into());
            }
        }
        "ja-abschluss-011" => {
            let e = e.ok_or("erwartet")?;
            let art = &j.rueckstellungen[0];
            let (ev, erg) = muster_steuern(Some((
                5,
                buchungen::aufwand_an(&art.aufwand, &art.rueckstellung, Betrag::from(2500)),
            )));
            let gw = erg.gewerbesteuer.clone().unwrap();
            let (kst, soli) = (erg.koerperschaftsteuer.unwrap(), erg.solidaritaetszuschlag.unwrap());
            let jue = ev - gw.steuer.unwrap() - kst - soli;
            for (k, ist) in [
                ("ergebnis_vor_ertragsteuern", ev),
                ("gewerbeertrag", gw.gewerbeertrag),
                ("steuermessbetrag", gw.steuermessbetrag),
                ("gewerbesteuer", gw.steuer.unwrap()),
                ("koerperschaftsteuer", kst),
                ("solidaritaetszuschlag", soli),
                ("rueckstellung_gewerbesteuer", erg.rueckstellung_gewerbesteuer.unwrap()),
                (
                    "rueckstellung_koerperschaftsteuer",
                    erg.rueckstellung_koerperschaftsteuer.unwrap(),
                ),
                (
                    "rueckstellung_solidaritaetszuschlag",
                    erg.rueckstellung_solidaritaetszuschlag.unwrap(),
                ),
                ("jahresueberschuss", jue),
            ] {
                if b(e, k) != Some(ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
        }
        // A difference is named and never booked away: the check is "offen" with the amount.
        "ja-abschluss-012" => {
            let k = &g["bankkonto"];
            let d = b(k, "buchsaldo").unwrap() - b(k, "auszugssaldo_zum_stichtag").unwrap();
            return if ablehnung && d == Betrag::from(150) {
                Ok(())
            } else {
                Err(format!("difference {d}"))
            };
        }
        "ja-abschluss-013" => {
            let e = e.ok_or("erwartet")?;
            let salden = muster_salden();
            let ok = [
                -salden["3300"] == b(g, "offene_posten_verbindlichkeiten_summe").unwrap(),
                salden["1200"] == b(g, "offene_posten_forderungen_summe").unwrap(),
                -salden["3730"] == b(g, "noch_nicht_abgefuehrte_lohnsteuer_und_kirchensteuer").unwrap(),
                arr(g, "verrechnungskonten")
                    .iter()
                    .all(|v| b(v, "saldo") == Some(Betrag::ZERO)),
            ];
            if !ok.iter().all(|x| *x) || arr(e, "pruefungen").iter().any(|p| s(p, "ergebnis") != Some("stimmt")) {
                diff.push(format!("checks {ok:?}"));
            }
        }
        "ja-abschluss-014" => {
            let e = e.ok_or("erwartet")?;
            let k = &g["konto"];
            let soll = s(k, "saldo").unwrap().ends_with("Soll");
            let mut m = vec![];
            if soll {
                m.push(Markierung::SollSaldoGesellschafter);
            }
            if !k["darlehensvertrag"].as_bool().unwrap() {
                m.push(Markierung::VertragFehlt);
            }
            if m.len() != arr(e, "markiert").len() || e["buchung_durch_das_programm"].as_bool() != Some(false) {
                diff.push(format!("flags {m:?}"));
            }
        }
        "ja-abschluss-015" => {
            let sal = g["salden"].as_table().unwrap();
            let x = |k: &str| {
                sal[k]
                    .as_str()
                    .unwrap()
                    .split(' ')
                    .next()
                    .unwrap()
                    .parse::<Betrag>()
                    .unwrap()
            };
            let d = x("4400") * Betrag::new(19, 2) - x("3806");
            return if ablehnung && d == Betrag::from(190) {
                Ok(())
            } else {
                Err(format!("difference {d}"))
            };
        }
        "ja-abschluss-018" => {
            let e = e.ok_or("erwartet")?;
            if s(e, "art") != Some("markiert") || e["buchung_durch_das_programm"].as_bool() != Some(false) {
                diff.push(format!("{:?}", Markierung::Bestaende));
            }
        }
        "ja-abschluss-019" | "ja-abschluss-020" | "ja-abschluss-024" | "ja-abschluss-048" => {
            let e = e.ok_or("erwartet")?;
            let (basis, rl) = buchungen::ug_ruecklage(
                b(g, "jahresueberschuss").unwrap(),
                b(g, "verlustvortrag").unwrap(),
                j.rundung_viertel,
            );
            if b(e, "einstellung_gesetzliche_ruecklage") != Some(rl)
                || b(e, "bemessungsgrundlage").is_some_and(|x| x != basis)
            {
                diff.push(format!("engine {basis} {rl}"));
            }
            if id == "ja-abschluss-024" || id == "ja-abschluss-048" {
                let u = j.eintraege.iter().find(|x| x["schluessel"] == "ug_ruecklage").unwrap();
                let k = |f: &str| u[f].as_str().unwrap().to_string();
                let gv = b(g, "gewinnvortrag").unwrap();
                let vv = b(g, "verlustvortrag").unwrap();
                for (feld, kr) in [("buchungen_skr04", "skr04"), ("buchungen_skr03", "skr03")] {
                    let vortrag = if kr == "skr04" {
                        j.konten.ergebnisvortrag_gewinn.clone()
                    } else {
                        skr03(r, &j.konten.ergebnisvortrag_gewinn).unwrap_or_default()
                    };
                    let verlust = if kr == "skr04" {
                        j.konten.ergebnisvortrag_verlust.clone()
                    } else {
                        skr03(r, &j.konten.ergebnisvortrag_verlust).unwrap_or_default()
                    };
                    let kn = buchungen::UgKonten {
                        einstellung: &k(&format!("einstellung_{kr}")),
                        ruecklage: &k(&format!("ruecklage_{kr}")),
                        gewinnvortrag_vor: &vortrag,
                        gewinnvortrag_nach: &k(&format!("gewinnvortrag_umbuchung_{kr}")),
                        verlustvortrag_vor: &verlust,
                        verlustvortrag_nach: &k(&format!("verlustvortrag_umbuchung_{kr}")),
                    };
                    let (vortrag_buchung, einstellung) = buchungen::ug_buchungen(rl, gv, vv, &kn);
                    let ist = [vortrag_buchung, einstellung];
                    for (z, x) in ist.iter().zip(arr(e, feld)) {
                        diff.extend(gleiche_buchung(z, x).err().map(|d| format!("{feld}: {d}")));
                    }
                }
                let bi = &e["bilanz"];
                let bilanzgewinn = b(g, "jahresueberschuss").unwrap() + gv - vv - rl;
                let davon = b(bi, "davon_gewinnvortrag").or(b(bi, "davon_verlustvortrag"));
                if (b(bi, "gesetzliche_ruecklage_a_iii_1"), b(bi, "bilanzgewinn"), davon)
                    != (Some(rl), Some(bilanzgewinn), Some(gv.max(vv)))
                {
                    diff.push(format!("Bilanz {rl} {bilanzgewinn}"));
                }
                // The Vortrag that counts is the balance on the Stichtag; nothing else moved it.
                if b(g, "verlustvortrag_zu_jahresbeginn").is_some_and(|x| {
                    buchungen::ug_lesarten(b(g, "jahresueberschuss").unwrap(), x, vv, j.rundung_viertel).is_some()
                }) {
                    diff.push("asked although only the Saldenvortrag moved the Verlustvortrag".into());
                }
            }
        }
        // A Buchung other than the Saldenvortrag moved the Verlustvortrag: both readings, no entry.
        "ja-abschluss-049" => {
            let jue = b(g, "jahresueberschuss").unwrap();
            return match buchungen::ug_lesarten(
                jue,
                b(g, "verlustvortrag_zu_jahresbeginn").unwrap(),
                b(g, "verlustvortrag_am_stichtag").unwrap(),
                j.rundung_viertel,
            ) {
                Some((stichtag, beginn)) if (stichtag, beginn) == (Betrag::from(8750), Betrag::from(7500)) => Ok(()),
                x => Err(format!("engine {x:?}")),
            };
        }
        // The UG with an Einstellung in the small form (reserve, Bilanzgewinn with the Vortrag stated
        // under it, no A.IV and A.V) and the Kleinst form (the equity as one item), the GuV ending
        // with the Jahresüberschuss in both.
        "ja-abschluss-050" => {
            let e = e.ok_or("erwartet")?;
            let mut basis = muster_basis();
            let st = basis.z.bis;
            for bu in arr(
                &fall_von("abschlussbuchungen.toml", "ja-abschluss-024")["erwartet"],
                "buchungen_skr04",
            ) {
                for l in zeilen_von(bu) {
                    konto_aufnehmen(&mut basis.plan, &l.konto);
                    basis.zeilen.push(Zeile {
                        datum: st,
                        konto: l.konto.clone(),
                        soll: if l.seite == "soll" { l.betrag } else { Betrag::ZERO },
                        haben: if l.seite == "haben" { l.betrag } else { Betrag::ZERO },
                        kostenstelle: None,
                        eb: false,
                        sv: false,
                        posten: None,
                    });
                }
            }
            let klein = decuma_auswertung::bilanz(&basis, Form::Klein);
            let mut p = BTreeMap::new();
            werte(&klein.passiva, &mut p);
            let wert = |k: &str| p.get(k).map(|x| x.0);
            let bg = klein
                .passiva
                .iter()
                .flat_map(|n| &n.kinder)
                .find(|n| n.position == "passiva.A.VI");
            let k = &e["kleine_form"];
            let ek = arr(k, "eigenkapital");
            // The small form shows the positions with Roman numerals (§ 266 Abs. 1 Satz 3 HGB): the
            // reserve stands in A.III, which holds nothing else here.
            if (
                wert("passiva.A.I"),
                wert("passiva.A.III.1").or(wert("passiva.A.III")),
                wert("passiva.A.VI"),
            ) != (b(&ek[0], "betrag"), b(&ek[1], "betrag"), b(&ek[2], "betrag"))
                || p.contains_key("passiva.A.IV")
                || p.contains_key("passiva.A.V")
                || s(k, "posten_a_iv_und_a_v") != Some("entfallen")
            {
                diff.push(format!("small form {p:?}"));
            }
            let davon = bg.and_then(|n| n.davon.as_ref()).map(|d| {
                format!(
                    "{} {}",
                    d.bezeichnung,
                    decuma_commands::Sprache::De.eur(d.wert).trim_end_matches(" €")
                )
            });
            if davon.as_deref() != s(&ek[2], "davon_vermerk") {
                diff.push(format!("davon: {davon:?}"));
            }
            let kleinst = decuma_auswertung::bilanz(&basis, Form::Kleinst);
            let ek = kleinst.passiva.iter().find(|n| n.position == "passiva.A");
            let mut alle = vec![];
            fn vermerke(k: &[Knoten], out: &mut Vec<String>) {
                for n in k {
                    out.extend(n.davon.iter().map(|d| d.bezeichnung.clone()));
                    vermerke(&n.kinder, out);
                }
            }
            vermerke(&kleinst.passiva, &mut alle);
            if ek.map(|n| n.wert) != b(&arr(&e["kleinstform"], "eigenkapital")[0], "betrag")
                || ek.is_some_and(|n| !n.kinder.is_empty())
                || !alle.is_empty()
            {
                diff.push(format!("Kleinst form: {:?}, davon {alle:?}", ek.map(|n| n.wert)));
            }
            // The GuV ends with the Jahresüberschuss in both forms; the Einstellung is no line of it.
            for (form, soll) in [(Form::Klein, &e["kleine_form"]), (Form::Kleinst, &e["kleinstform"])] {
                let (g, ergebnis, _, _) = decuma_auswertung::guv_baum(&basis, form);
                let letzter = g.last().map(|n| (n.bezeichnung.clone(), n.wert));
                let soll_wert =
                    s(soll, "guv_letzter_posten").and_then(|t| t.rsplit(' ').next()?.parse::<Betrag>().ok());
                if letzter.as_ref().map(|x| x.1) != soll_wert
                    || Some(ergebnis) != soll_wert
                    || !letzter.as_ref().is_some_and(|x| x.0.contains("Jahresüberschuss"))
                {
                    diff.push(format!("{form:?} GuV ends with {letzter:?}"));
                }
            }
        }
        // No Verzicht on the reserve; while another closing entry is open it is announced only (the
        // database test ug_ruecklage_und_ausschuettung checks the announcement through the Commands).
        "ja-abschluss-051" => {
            if !["ug_gewinnvortrag", "ug_ruecklage"]
                .iter()
                .all(|k| buchungen::UG_OHNE_VERZICHT.contains(k))
            {
                diff.push("a Verzicht on the reserve is accepted".into());
            }
        }
        "ja-abschluss-025" => {
            let e = e.ok_or("erwartet")?;
            let jue = b(g, "jahresueberschuss").unwrap();
            for (v, rd) in [
                ("variante_kaufmaennisch", anlage::Rundung::Kaufmaennisch),
                ("variante_abgeschnitten", anlage::Rundung::Abgeschnitten),
            ] {
                let (_, rl) = buchungen::ug_ruecklage(jue, Betrag::ZERO, rd);
                if (b(&e[v], "einstellung_gesetzliche_ruecklage"), b(&e[v], "bilanzgewinn"))
                    != (Some(rl), Some(jue - rl))
                {
                    diff.push(format!("{v}: engine {rl}"));
                }
            }
            if j.rundung_viertel != anlage::Rundung::Kaufmaennisch {
                diff.push("the default of the rule data changed".into());
            }
        }
        "ja-abschluss-026" => {
            for (x, y) in arr(g, "eingaben").iter().zip(arr(e.ok_or("erwartet")?, "ergebnis")) {
                let jue = b(x, "jahresueberschuss").or(b(x, "jahresfehlbetrag")).unwrap();
                let (basis, rl) = buchungen::ug_ruecklage(jue, b(x, "verlustvortrag").unwrap(), j.rundung_viertel);
                if b(y, "einstellung_gesetzliche_ruecklage") != Some(rl)
                    || b(y, "bemessungsgrundlage").is_some_and(|z| z != basis)
                    || y["buchung"].as_bool() != Some(!rl.is_zero())
                {
                    diff.push(format!("engine {basis} {rl}"));
                }
            }
        }
        // Part-year interest: asked (the kb gives no day count); the person's amount is booked.
        "ja-abschluss-027" => {
            let e = e.ok_or("erwartet")?;
            let d = &g["darlehen"];
            let st = tag(g, "abschlussstichtag").unwrap();
            let ganzes_jahr =
                tag(d, "ausgezahlt_am").is_some_and(|x| x <= NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
            if ganzes_jahr || s(e, "art") != Some("gefragt") || st != NaiveDate::from_ymd_opt(2026, 12, 31).unwrap() {
                diff.push("not asked".into());
            }
            let z = buchungen::aufwand_an(
                &j.konten.zinsaufwand_darlehen,
                s(d, "konto").unwrap(),
                b(&g["eingabe"], "zinsen_bis_zum_stichtag").unwrap(),
            );
            diff.extend(gleiche_buchung(&z, &e["buchung"]).err());
            if arr(e, "markiert").len() != usize::from(s(d, "geber") == Some("Gesellschafter")) {
                diff.push(format!("{:?}", Markierung::Fremdueblichkeit));
            }
        }
        // No Rückstellung is invented: the kinds the Kontenrahmen provides are asked without an amount.
        "ja-abschluss-021" => {
            return if offen && j.rueckstellungen.iter().all(|a| !a.bezeichnung.contains("Unfall")) {
                Ok(())
            } else {
                Err("expected no amount".into())
            };
        }

        // ---------- Steuern ----------
        "ja-steuer-001" => {
            let (ev, _) = muster_steuern(None);
            if b(e.ok_or("erwartet")?, "ergebnis_vor_ertragsteuern") != Some(ev) {
                diff.push(format!("engine {ev}"));
            }
        }
        "ja-steuer-002" => {
            let e = e.ok_or("erwartet")?;
            let erg = steuern::berechnen(
                &Eingaben {
                    ergebnis_vor_ertragsteuern: b(g, "gewinn_aus_gewerbebetrieb").unwrap(),
                    hebesatz: b(g, "hebesatz_prozent"),
                    vorauszahlungen: Vorauszahlungen {
                        gewerbesteuer: b(g, "vorauszahlungen").unwrap(),
                        ..Default::default()
                    },
                    finanzierungsentgelte: Finanzierungsentgelte {
                        zinsen: b(g, "zinsen").unwrap(),
                        miete_unbeweglich: b(g, "miete_unbeweglich").unwrap(),
                        rechte: b(g, "rechteueberlassung").unwrap(),
                        ..Default::default()
                    },
                    fehlbetrag: b(g, "fehlbetrag_aus_vorjahren"),
                    ..Default::default()
                },
                &j.saetze,
            );
            let gw = erg.gewerbesteuer.as_ref().ok_or("Gewerbeverlust asked")?;
            for (k, ist) in [
                ("summe_finanzierungsanteile", gw.summe_finanzierungsanteile),
                ("hinzurechnung", gw.hinzurechnung),
                ("gewerbeertrag", gw.gewerbeertrag),
                ("steuermessbetrag", gw.steuermessbetrag),
                ("gewerbesteuer", gw.steuer.unwrap()),
                ("abschlusszahlung", erg.rueckstellung_gewerbesteuer.unwrap()),
            ] {
                if b(e, k) != Some(ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
            // The Rechte line is flagged as a question of judgement whenever it carries an amount.
            if arr(e, "markiert").is_empty() == (b(g, "rechteueberlassung").unwrap() > Betrag::ZERO) {
                diff.push(format!("flag {:?}", Markierung::Rechteueberlassung));
            }
        }
        "ja-steuer-003" => {
            let e = e.ok_or("erwartet")?;
            let zve = b(g, "jahresueberschuss").unwrap()
                + b(g, "gebucht_koerperschaftsteuer").unwrap()
                + b(g, "gebucht_solidaritaetszuschlag").unwrap()
                + b(g, "gebucht_gewerbesteuer").unwrap();
            let (kst, soli) = steuern::koerperschaftsteuer(zve, &j.saetze);
            for (k, ist) in [
                ("zu_versteuerndes_einkommen", zve),
                ("koerperschaftsteuer", kst),
                ("solidaritaetszuschlag", soli),
                (
                    "abschlusszahlung_koerperschaftsteuer",
                    kst - b(g, "vorauszahlungen_koerperschaftsteuer").unwrap(),
                ),
                (
                    "abschlusszahlung_solidaritaetszuschlag",
                    soli - b(g, "vorauszahlungen_solidaritaetszuschlag").unwrap(),
                ),
            ] {
                if b(e, k) != Some(ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
        }
        "ja-steuer-004" => {
            let e = e.ok_or("erwartet")?;
            let (_, erg) = muster_steuern(None);
            let v = &g["vorauszahlungen"];
            let summe = erg.gewerbesteuer.clone().unwrap().steuer.unwrap()
                + erg.koerperschaftsteuer.unwrap()
                + erg.solidaritaetszuschlag.unwrap();
            let vz = b(v, "koerperschaftsteuer").unwrap()
                + b(v, "solidaritaetszuschlag").unwrap()
                + b(v, "gewerbesteuer").unwrap();
            let rueck = erg.rueckstellung_gewerbesteuer.unwrap()
                + erg.rueckstellung_koerperschaftsteuer.unwrap()
                + erg.rueckstellung_solidaritaetszuschlag.unwrap();
            for (k, ist) in [
                ("steuern_vom_einkommen_und_vom_ertrag", summe),
                ("vorauszahlungen_summe", vz),
                ("steuerrueckstellungen", rueck),
                ("jahresueberschuss", b(g, "ergebnis_vor_ertragsteuern").unwrap() - summe),
            ] {
                if b(e, k) != Some(ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
        }
        "ja-steuer-005" | "ja-steuer-006" => {
            let e = e.ok_or("erwartet")?;
            let (kst, soli) = match b(g, "zu_versteuerndes_einkommen") {
                Some(z) => steuern::koerperschaftsteuer(z, &j.saetze),
                None => {
                    let k = b(g, "festgesetzte_koerperschaftsteuer").unwrap();
                    (k, steuern::solidaritaetszuschlag(k, &j.saetze))
                }
            };
            if b(e, "koerperschaftsteuer").is_some_and(|x| x != kst) || b(e, "solidaritaetszuschlag") != Some(soli) {
                diff.push(format!("engine {kst} {soli}"));
            }
        }
        "ja-steuer-007" | "ja-steuer-008" | "ja-steuer-009" => {
            let e = e.ok_or("erwartet")?;
            let (ertrag, mess, steuer) = match b(g, "gewerbeertrag_vor_rundung") {
                Some(v) => steuern::gewerbesteuer(v, b(g, "hebesatz_prozent"), &j.saetze),
                None => {
                    let m = b(g, "steuermessbetrag").unwrap();
                    let h = b(g, "hebesatz_prozent").unwrap();
                    (Betrag::ZERO, m, Some((m * h / Betrag::ONE_HUNDRED).round_dp(2)))
                }
            };
            if b(e, "gewerbeertrag").is_some_and(|x| x != ertrag)
                || b(e, "steuermessbetrag").is_some_and(|x| x != mess)
                || b(e, "gewerbesteuer") != steuer
            {
                diff.push(format!("engine {ertrag} {mess} {steuer:?}"));
            }
        }
        "ja-steuer-010" => {
            // Without the Hebesatz: the Messbetrag, no Gewerbesteuer, no provision.
            let erg = steuern::berechnen(
                &Eingaben {
                    ergebnis_vor_ertragsteuern: Betrag::from(60100),
                    hebesatz: None,
                    fehlbetrag: Some(Betrag::ZERO),
                    ..Default::default()
                },
                &j.saetze,
            );
            return if ablehnung
                && erg.gewerbesteuer.as_ref().is_some_and(|g| g.steuer.is_none())
                && erg.rueckstellung_gewerbesteuer.is_none()
            {
                Ok(())
            } else {
                Err(format!("engine {erg:?}"))
            };
        }
        "ja-steuer-011" => {
            for (x, y) in arr(g, "eingaben").iter().zip(arr(e.ok_or("erwartet")?, "ergebnis")) {
                let jr = jahr(i(x, "erhebungszeitraum").unwrap() as i32);
                let ok = steuern::hebesatz_pruefen(b(x, "hebesatz_prozent").unwrap(), &jr.saetze).is_ok();
                if b(y, "mindesthebesatz") != Some(jr.saetze.mindesthebesatz)
                    || ok != (s(y, "eingabe") == Some("angenommen"))
                {
                    diff.push(format!("{}: engine {ok} {}", jr.jahr, jr.saetze.mindesthebesatz));
                }
            }
        }
        "ja-steuer-012" => {
            let e = e.ok_or("erwartet")?;
            let r = b(g, "koerperschaftsteuer").unwrap() - b(g, "vorauszahlungen_koerperschaftsteuer").unwrap();
            if (b(e, "rueckstellung"), b(e, "forderung")) != (Some(r.max(Betrag::ZERO)), Some((-r).max(Betrag::ZERO))) {
                diff.push(format!("engine {r}"));
            }
        }
        // Refund claims per tax, never netted (verdict 4): KSt 1450, GewSt provision, SolZ claim
        // without a Konto (its posting waits for the person's Konto).
        "ja-steuer-033" => {
            let e = e.ok_or("erwartet")?;
            let x = |k: &str| b(g, k).unwrap();
            let (kst, soli, gew) = (
                x("koerperschaftsteuer") - x("vorauszahlungen_koerperschaftsteuer"),
                x("solidaritaetszuschlag") - x("vorauszahlungen_solidaritaetszuschlag"),
                x("gewerbesteuer") - x("vorauszahlungen_gewerbesteuer"),
            );
            for (k, w) in [
                ("forderung_koerperschaftsteuer", (-kst).max(Betrag::ZERO)),
                ("forderung_solidaritaetszuschlag", (-soli).max(Betrag::ZERO)),
                ("rueckstellung_gewerbesteuer", gew.max(Betrag::ZERO)),
                ("rueckstellung_koerperschaftsteuer", kst.max(Betrag::ZERO)),
                ("rueckstellung_solidaritaetszuschlag", soli.max(Betrag::ZERO)),
            ] {
                if b(e, k) != Some(w) {
                    diff.push(format!("{k}: engine {w}"));
                }
            }
            let k = &j.konten;
            let ist = [
                vec![
                    buchungen::soll(&k.erstattung_koerperschaftsteuer, -kst),
                    buchungen::haben(&k.koerperschaftsteuer, -kst),
                ],
                vec![
                    buchungen::soll("offen", -soli),
                    buchungen::haben(&k.solidaritaetszuschlag, -soli),
                ],
                buchungen::aufwand_an(&k.gewerbesteuer, &k.gewerbesteuer_rueckstellung, gew),
            ];
            for (z, x) in ist.iter().zip(arr(e, "buchungen_skr04")) {
                diff.extend(gleiche_buchung(z, x).err());
            }
            if e["verrechnung_forderung_mit_rueckstellung"].as_bool() != Some(false)
                || s(&e["konto_forderung_solidaritaetszuschlag"], "status") != Some("nicht_berechenbar")
            {
                diff.push("netting or SolZ Konto".into());
            }
        }
        // The loss carried forward in the provision: where it comes from, then the taxes.
        "ja-steuer-034" | "ja-steuer-035" | "ja-steuer-036" | "ja-steuer-037" => {
            let y = i(g, "jahr").ok_or("jahr")? as i32;
            let leer = Value::Table(Default::default());
            let vj = g.get("vorjahr_im_programm").unwrap_or(&leer);
            let berechnet = vj.get("erklaerung_2026_berechnet").and_then(Value::as_bool) == Some(true);
            let erkl = |k: &str| b(vj, k).filter(|_| berechnet);
            let bescheid = g.get("feststellungsbescheid_2026").unwrap_or(&leer);
            let gruendung = i(g, "gruendungsjahr") == Some(y as i64);
            let (vk, pk) = steuern::vortrag(
                gruendung,
                b(bescheid, "verbleibender_verlustvortrag"),
                erkl("verbleibender_verlustvortrag_laut_erklaerung"),
            );
            let (vg, pg) = steuern::vortrag(
                gruendung,
                b(bescheid, "vortragsfaehiger_fehlbetrag"),
                erkl("vortragsfaehiger_fehlbetrag_laut_erklaerung"),
            );
            let saetze = jahr(y).saetze;
            let rechne = |vk, vg| {
                steuern::berechnen(
                    &Eingaben {
                        ergebnis_vor_ertragsteuern: b(g, "ergebnis_vor_ertragsteuern").unwrap(),
                        hebesatz: b(g, "hebesatz_prozent"),
                        verlustvortrag: vk,
                        fehlbetrag: vg,
                        ..Default::default()
                    },
                    &saetze,
                )
            };
            let werte = |erg: &steuern::Ergebnis| -> Vec<(&str, Option<Betrag>)> {
                let gw = erg.gewerbesteuer.as_ref();
                vec![
                    ("verlustabzug", erg.verlustabzug),
                    ("einkommen", erg.zu_versteuerndes_einkommen),
                    ("koerperschaftsteuer", erg.koerperschaftsteuer),
                    ("solidaritaetszuschlag", erg.solidaritaetszuschlag),
                    ("gewerbeertrag", gw.map(|x| x.gewerbeertrag)),
                    ("steuermessbetrag", gw.map(|x| x.steuermessbetrag)),
                    ("gewerbesteuer", gw.and_then(|x| x.steuer)),
                    (
                        "rueckstellung_koerperschaftsteuer",
                        erg.rueckstellung_koerperschaftsteuer,
                    ),
                    (
                        "rueckstellung_solidaritaetszuschlag",
                        erg.rueckstellung_solidaritaetszuschlag,
                    ),
                    ("rueckstellung_gewerbesteuer", erg.rueckstellung_gewerbesteuer),
                ]
            };
            let vergleichen = |e: &Value, erg: &steuern::Ergebnis, diff: &mut Vec<String>| {
                for (k, w) in werte(erg) {
                    if let Some(x) = b(e, k).filter(|x| Some(*x) != w) {
                        diff.push(format!("{k}: expected {x}, engine {w:?}"));
                    }
                }
            };
            let keine_rueckstellung = |erg: &steuern::Ergebnis| {
                erg.rueckstellung_koerperschaftsteuer.is_none() && erg.rueckstellung_gewerbesteuer.is_none()
            };
            if ablehnung {
                // Asked, nothing proposed (not the Jahresfehlbetrag of the books), no provision.
                if vk.is_some() || vg.is_some() || pk.is_some() || pg.is_some() || !keine_rueckstellung(&rechne(vk, vg))
                {
                    diff.push(format!("engine used {vk:?} {vg:?}, proposed {pk:?} {pg:?}"));
                }
            } else {
                let e = e.ok_or("erwartet")?;
                if s(e, "art") == Some("gefragt") {
                    let v = &e["vorschlag"];
                    if vk.is_some() || vg.is_some() || !keine_rueckstellung(&rechne(vk, vg)) {
                        diff.push("computed before the confirmation".into());
                    }
                    if (pk, pg)
                        != (
                            b(v, "verlustvortrag_koerperschaftsteuer"),
                            b(v, "fehlbetrag_gewerbesteuer"),
                        )
                    {
                        diff.push(format!("proposal: engine {pk:?} {pg:?}"));
                    }
                    vergleichen(&e["nach_bestaetigung"], &rechne(pk, pg), &mut diff);
                } else {
                    if vk.is_none() || vg.is_none() || pk.is_some() || pg.is_some() {
                        diff.push(format!("asked: engine used {vk:?} {vg:?}, proposed {pk:?} {pg:?}"));
                    }
                    vergleichen(e, &rechne(vk, vg), &mut diff);
                }
            }
        }
        // The lines of the official forms on the input sheet (rule data abschluss formularzeilen
        // with its Nachträge): the rows of the Meldung (from the given values, or from the schemes run
        // on them), their form lines and the sheet with the sums of shared lines.
        "ja-steuer-038" | "ja-steuer-039" | "ja-steuer-040" | "ja-steuer-043" | "ja-steuer-044" | "ja-steuer-045"
        | "ja-steuer-046" | "ja-steuer-050" | "ja-steuer-051" => {
            use decuma_erklaerung::ertrag_befehle::{self as eb, Blattangaben};
            use decuma_erklaerung::ertragsteuer as est;
            use decuma_erklaerung::jahr_meldung::{self as jm, Zeile as MZeile};
            let e = e.ok_or("erwartet")?;
            let jahr: i32 = s(g.get("mandant").ok_or("mandant")?, "wirtschaftsjahr")
                .and_then(|x| x.parse().ok())
                .ok_or("wirtschaftsjahr")?;
            let leer = Value::Table(Default::default());
            let w = g.get("werte").unwrap_or(&leer);
            let wb = |k: &str| b(w, k).unwrap_or_default();
            let bt = g.get("beteiligung");
            // Kapitalertragsteuer withheld with a certificate is credited (§ 36 Abs. 2 Nr. 2 EStG).
            let kest = bt.is_some_and(|x| {
                x.get("steuerbescheinigung").and_then(Value::as_bool) == Some(true)
                    && b(x, "kapitalertragsteuer").is_some_and(|k| !k.is_zero())
            });
            let sp = decuma_commands::Sprache::De;
            let zeile = |k: &str, v: Betrag| MZeile {
                schluessel: k.into(),
                nr: None,
                bezeichnung: k.into(),
                formularzeile: None,
                formular: vec![],
                herkunft: "berechnet".into(),
                wert: Some(v),
            };
            let (mut kst, mut gew): (Vec<MZeile>, Vec<MZeile>) = (vec![], vec![]);
            let direkt = matches!(id, "ja-steuer-038" | "ja-steuer-039" | "ja-steuer-040");
            if direkt {
                // The value of the books and the rows that carry it (GewSt 1 A Zeile 39: the Summe der
                // Einkünfte, in the Gewerbesteuer scheme the Gewinn before additions and reductions).
                for (k, v) in w.as_table().ok_or("werte")? {
                    let v: Betrag = v.as_str().and_then(|x| x.parse().ok()).ok_or("amount")?;
                    let zeilen: &[(&str, &str)] = match k.as_str() {
                        "jahresueberschuss" | "solidaritaetszuschlag" | "zu_versteuerndes_einkommen" => &[("kst", k)],
                        "einlage_in_die_kapitalruecklage" => &[("kst", "einlagen_kapitalruecklage")],
                        "summe_der_einkuenfte" => &[("kst", "summe_der_einkuenfte"), ("gewst", "gewinn")],
                        "gewerbesteuer_aufwand" => &[("kst", "gewerbesteuer")],
                        _ => return Err(format!("value {k} has no row")),
                    };
                    for (art, z) in zeilen {
                        if *art == "kst" { &mut kst } else { &mut gew }.push(zeile(z, v));
                    }
                }
            } else {
                let rg = crate::katalog_jahreserklaerung::regeln(jahr).ok_or("rule data of the schemes")?;
                if id == "ja-steuer-046" {
                    let x = est::GewEingaben {
                        gewinn: wb("gewinn"),
                        finanzierungsentgelte: Finanzierungsentgelte {
                            zinsen: wb("zinsaufwand"),
                            miete_beweglich: wb("miete_bewegliche_wirtschaftsgueter"),
                            miete_unbeweglich: wb("miete_unbewegliche_wirtschaftsgueter"),
                            ..Default::default()
                        },
                        grundsteuer: wb("grundsteuer_als_betriebsausgabe"),
                        zuwendungen: wb("zuwendungen"),
                        umsaetze: wb("umsaetze_und_loehne"),
                        fehlbetrag: b(w, "fehlbetrag_vorjahr"),
                        ..Default::default()
                    };
                    gew = eb::zeilen(&est::gewerbesteuer(&x, &rg).zeilen, sp);
                    gew.extend(eb::gew_zusatzzeilen(&x, sp));
                } else if matches!(id, "ja-steuer-050" | "ja-steuer-051") {
                    // § 9 Nr. 5 GewStG: the Höchstbeträge, the Kürzung of Zuwendungen plus Vortrag
                    // and the Vortrag left; only the given values have lines.
                    let x = est::GewEingaben {
                        gewinn: wb("gewinn_zeile_39"),
                        zuwendungen: wb("zuwendungen_des_jahres"),
                        umsaetze: wb("umsaetze_und_loehne"),
                        zuwendungsvortrag: wb("zuwendungsvortrag_vorjahr"),
                        fehlbetrag: Some(Betrag::ZERO),
                        ..Default::default()
                    };
                    let za = est::zuwendungsabzug(x.gewinn, x.umsaetze, x.zuwendungen + x.zuwendungsvortrag, &rg);
                    let r = est::gewerbesteuer(&x, &rg);
                    for (k, v) in [
                        ("hoechstbetrag_20_prozent", za.hoechst_prozent),
                        ("hoechstbetrag_4_promille", za.hoechst_promille),
                        ("kuerzung_zuwendungen", r.kuerzung_zuwendungen),
                        ("verbleibender_zuwendungsvortrag", r.verbleibender_zuwendungsvortrag),
                    ] {
                        if b(e, k) != Some(v) {
                            diff.push(format!("{k}: engine {v}"));
                        }
                    }
                    gew = eb::zeilen(&r.zeilen, sp);
                    gew.extend(eb::gew_zusatzzeilen(&x, sp));
                } else {
                    let x = est::Eingaben {
                        jahresueberschuss: wb("jahresueberschuss"),
                        koerperschaftsteuer: wb("koerperschaftsteuer"),
                        solidaritaetszuschlag: wb("solidaritaetszuschlag"),
                        gewerbesteuer: wb("gewerbesteuer"),
                        // The case gives the non-deductible part; the scheme takes the booked amount.
                        bewirtung: wb("bewirtung_nicht_abziehbar") / rg.bewirtung,
                        geschenke: wb("geschenke"),
                        zuwendungen: wb("zuwendungen"),
                        umsaetze: wb("umsaetze_und_loehne"),
                        investitionsabzug_deducted: wb("investitionsabzug_des_jahres"),
                        investitionsabzug_added_back: wb("hinzurechnung_investitionsabzug"),
                        einlagen: wb("einlage_erfolgswirksam_gebucht"),
                        verlustvortrag: Some(wb("verlustvortrag")),
                        beteiligungen: bt
                            .map(|x| est::Beteiligung {
                                dividende: b(x, "dividende").unwrap_or_default(),
                                quote_kalenderjahr: b(x, "quote_zu_jahresbeginn_prozent"),
                                quote_erhebungszeitraum: b(x, "quote_zu_jahresbeginn_prozent"),
                                kapitalertragsteuer: b(x, "kapitalertragsteuer").unwrap_or_default(),
                                solidaritaetszuschlag: b(x, "solidaritaetszuschlag_darauf").unwrap_or_default(),
                                bescheinigung: x.get("steuerbescheinigung").and_then(Value::as_bool) == Some(true),
                                ..Default::default()
                            })
                            .into_iter()
                            .collect(),
                        ..Default::default()
                    };
                    kst = eb::zeilen(&est::koerperschaftsteuer(&x, &rg).zeilen, sp);
                    kst.extend(eb::kst_zusatzzeilen(&x, &Default::default(), sp));
                }
            }
            let mut fragen = vec![];
            if let Some(z) = formularzeilen(r, jahr) {
                // The given facts: no Nebenleistungen in the booked taxes (ja-steuer-043: "Keine
                // Nebenleistungen"; the others book none), the year of the deduction and the payment of
                // the Einlage as stated ("unbekannt": not stated).
                let a = Blattangaben {
                    kapitalertragsteuer_angerechnet: kest,
                    nebenleistungen: Some(Betrag::ZERO),
                    investitionsabzug_jahr: s(w, "jahr_des_abzugs").and_then(|j| j.parse().ok()),
                    einlagen_geleistet: w
                        .get("einlage_bis_ende_wirtschaftsjahr_geleistet")
                        .and_then(Value::as_bool),
                    steuerbilanz_abweichend: false,
                    einlagen_offen_abgesetzt: false,
                };
                fragen.extend(eb::formular(&z, "kst", &mut kst, &a));
                fragen.extend(eb::formular(&z, "gewst", &mut gew, &a));
            }
            let mut ist: Vec<(String, String, String)> = jm::blatt(&kst)
                .into_iter()
                .chain(jm::blatt(&gew))
                .filter_map(|z| {
                    let (v, n) = z
                        .formularzeile?
                        .split_once(", Zeile ")
                        .map(|(v, n)| (v.to_string(), n.to_string()))?;
                    Some((v, n, z.wert))
                })
                .collect();
            let mut soll: Vec<(String, String, String)> = arr(e, "zeilen")
                .iter()
                .map(|z| {
                    let n = z
                        .get("zeile")
                        .map(|n| n.as_str().map_or(n.to_string(), str::to_owned))
                        .unwrap_or_default();
                    (
                        s(z, "vordruck").unwrap_or_default().into(),
                        n,
                        s(z, "wert").unwrap_or_default().into(),
                    )
                })
                .collect();
            ist.sort();
            soll.sort();
            // From the given values every line is expected; from a scheme the case names the lines of
            // its class, the scheme fills more.
            if if direkt {
                ist != soll
            } else {
                !soll.iter().all(|x| ist.contains(x))
            } {
                diff.push(format!("lines {ist:?}, expected {soll:?}"));
            }
            for k in arr(e, "ohne_zeile").iter().filter_map(Value::as_str) {
                let k = match k {
                    "gewerbesteuer_aufwand" => "gewerbesteuer",
                    "hinzurechnung_investitionsabzug" => "investitionsabzug_added_back",
                    x => x,
                };
                if kst
                    .iter()
                    .chain(&gew)
                    .any(|z| z.schluessel == k && !z.formular.is_empty())
                {
                    diff.push(format!("{k} has a line"));
                }
            }
            if fragen.len() != arr(e, "rueckfrage").len() {
                diff.push(format!("questions {fragen:?}, expected {:?}", arr(e, "rueckfrage")));
            }
        }
        // Anlage GK Zeile 88 from the Konten of the Nebenleistungen after the refunded
        // Nachzahlungszinsen, in both Kontenrahmen; a negative balance is asked and has no line.
        "ja-steuer-047" | "ja-steuer-048" => {
            use decuma_erklaerung::ertrag_befehle::{self as eb, Blattangaben};
            use decuma_erklaerung::ertragsteuer as est;
            let rg = crate::katalog_jahreserklaerung::regeln(2025).ok_or("rule data of the schemes")?;
            let linien = formularzeilen(r, 2025).ok_or("formularzeilen 2025")?;
            let m = g.get("mandant").ok_or("mandant")?;
            let leer = Value::Table(Default::default());
            let w = g.get("werte").unwrap_or(&leer);
            let rahmen: Vec<String> = match s(m, "kontenrahmen") {
                Some(k) => vec![k.to_lowercase()],
                None => vec!["skr04".into(), "skr03".into()],
            };
            let salden = arr(g, "salden");
            let steuer = |skr04: &str| {
                salden
                    .iter()
                    .find(|x| s(x, "skr04") == Some(skr04))
                    .and_then(|x| b(x, "betrag"))
            };
            for kr in &rahmen {
                let saldo = |n: &str| -> Betrag {
                    salden
                        .iter()
                        .filter(|x| s(x, kr).or(s(x, "konto")) == Some(n))
                        .filter_map(|x| b(x, "betrag"))
                        .sum()
                };
                let x = est::Eingaben {
                    jahresueberschuss: b(w, "jahresueberschuss").unwrap_or_default(),
                    koerperschaftsteuer: steuer("7600").unwrap_or_default(),
                    gewerbesteuer: steuer("7610").unwrap_or_default(),
                    nebenleistungen: eb::nebenleistungen(kr, &saldo),
                    verlustvortrag: Some(Betrag::ZERO),
                    ..Default::default()
                };
                let sp = decuma_commands::Sprache::De;
                let mut kst = eb::zeilen(&est::koerperschaftsteuer(&x, &rg).zeilen, sp);
                let a = Blattangaben {
                    nebenleistungen: Some(Betrag::ZERO),
                    ..Default::default()
                };
                let fragen = eb::formular(&linien, "kst", &mut kst, &a);
                let ist: Vec<(String, String)> = decuma_erklaerung::jahr_meldung::blatt(&kst)
                    .into_iter()
                    .filter_map(|z| Some((z.formularzeile?, z.wert)))
                    .collect();
                if ablehnung {
                    let zeile = kst
                        .iter()
                        .find(|z| z.schluessel == "nebenleistungen_konten")
                        .and_then(|z| z.wert);
                    if fragen != ["nebenleistungen_negativ"]
                        || ist.iter().any(|(l, _)| l == "Anlage GK, Zeile 88")
                        || zeile != Some("-500.00".parse().unwrap())
                    {
                        diff.push(format!("{kr}: {fragen:?} {ist:?} row {zeile:?}"));
                    }
                    continue;
                }
                for z in arr(e.ok_or("erwartet")?, "zeilen") {
                    let soll = (
                        format!("{}, Zeile {}", s(z, "vordruck").unwrap_or_default(), z["zeile"]),
                        s(z, "wert").unwrap_or_default().to_string(),
                    );
                    if !ist.contains(&soll) {
                        diff.push(format!("{kr}: {soll:?} not in {ist:?}"));
                    }
                }
                if !fragen.is_empty() {
                    diff.push(format!("{kr}: questions {fragen:?}"));
                }
            }
        }
        // KSt 1 F Zeile 18: the nominal Stammkapital at the end of the previous year; uncalled
        // Einlagen deducted openly leave Zeile 17 without a line and ask.
        "ja-steuer-049" => {
            use decuma_erklaerung::ertrag_befehle::{self as eb, Blattangaben, KstZusatz};
            let m = g.get("mandant").ok_or("mandant")?;
            let kr = s(m, "kontenrahmen").ok_or("kontenrahmen")?.to_lowercase();
            let salden = arr(g, "salden_schluss_vorjahr");
            let saldo = |n: &str| -> Betrag {
                salden
                    .iter()
                    .filter(|x| s(x, "konto") == Some(n))
                    .filter_map(|x| b(x, "betrag"))
                    .sum()
            };
            let (nenn, offen) = eb::nennkapital(&kr, &saldo);
            let eigen: Betrag = -salden.iter().filter_map(|x| b(x, "betrag")).sum::<Betrag>();
            let sp = decuma_commands::Sprache::De;
            let mut kst = eb::kst_zusatzzeilen(
                &Default::default(),
                &KstZusatz {
                    eigenkapital: Some(eigen),
                    nennkapital: Some(nenn),
                    einlagen_offen: offen,
                    ..Default::default()
                },
                sp,
            );
            let a = Blattangaben {
                einlagen_offen_abgesetzt: offen > Betrag::ZERO,
                ..Default::default()
            };
            eb::formular(
                &formularzeilen(r, 2025).ok_or("formularzeilen 2025")?,
                "kst",
                &mut kst,
                &a,
            );
            let linie = |k: &str| {
                kst.iter()
                    .find(|z| z.schluessel == k)
                    .and_then(|z| z.formularzeile.clone())
            };
            let e = e.ok_or("erwartet")?;
            let soll = &arr(e, "zeilen")[0];
            if linie("nennkapital").as_deref() != Some("Anlage KSt 1 F, Zeile 18")
                || b(soll, "wert") != Some(nenn)
                || linie("eigenkapital").is_some()
                || (offen > Betrag::ZERO) != !arr(e, "rueckfrage").is_empty()
            {
                diff.push(format!("nennkapital {nenn}, offen {offen}, rows {kst:?}"));
            }
        }
        // A Kürzung that would raise a Fehlbetrag: Rückfrage, neither Kürzung nor tax (ja-steuer-052).
        "ja-steuer-052" => {
            use decuma_erklaerung::ertragsteuer as est;
            let w = g.get("werte").ok_or("werte")?;
            let wb = |k: &str| b(w, k).unwrap_or_default();
            let rg = crate::katalog_jahreserklaerung::regeln(2025).ok_or("rule data of the schemes")?;
            let x = est::GewEingaben {
                gewinn: wb("gewinn_zeile_39"),
                zuwendungen: wb("zuwendungen_des_jahres"),
                umsaetze: wb("umsaetze_und_loehne"),
                zuwendungsvortrag: wb("zuwendungsvortrag_vorjahr"),
                fehlbetrag: Some(Betrag::ZERO),
                hebesatz: Some(Betrag::from(400)),
                ..Default::default()
            };
            let za = est::zuwendungsabzug(x.gewinn, x.umsaetze, x.zuwendungen + x.zuwendungsvortrag, &rg);
            let r = est::gewerbesteuer(&x, &rg);
            if !offen
                || za.hoechst_promille != Betrag::from(4000)
                || r.steuer.is_some()
                || !r.kuerzung_zuwendungen.is_zero()
                || !r.rueckfragen.iter().any(|q| q.schluessel == "zuwendungen_fehlbetrag")
            {
                diff.push(format!("engine {za:?} {:?} {:?}", r.steuer, r.rueckfragen));
            }
        }
        // Zeile 95 from the credits of the year on the Kapitalrücklage, without the Saldenvortrag; the
        // Nachschusskapital asks (kb koerperschaftsteuer-erklaerung.md, "Konten der Zeile 95").
        "ja-steuer-041" | "ja-steuer-042" => {
            let m = g.get("mandant").ok_or("mandant")?;
            let kr = s(m, "kontenrahmen").ok_or("kontenrahmen")?.to_lowercase();
            // Every Konto of the rule exists in the Kontenrahmen, on the Kapitalrücklage (Passiva A. II.).
            let p = plan(&kr);
            let (zaehlt, nachschuss) = decuma_erklaerung::ertrag_befehle::zeile_95_konten(&kr);
            for n in zaehlt.iter().chain([&nachschuss]) {
                if p.konten.get(*n).and_then(|k| k.position.as_deref()) != Some("passiva.A.II") {
                    diff.push(format!("{n} is no Konto of the Kapitalrücklage"));
                }
            }
            let gutschriften: Vec<(String, Betrag)> = arr(g, "buchungen")
                .iter()
                .filter(|x| s(x, "text") != Some("Saldenvortrag"))
                .map(|x| (s(x, "haben").unwrap_or_default().to_string(), b(x, "betrag").unwrap()))
                .collect();
            let (wert, nachschuss) = decuma_erklaerung::ertrag_befehle::zeile_95(&kr, &gutschriften);
            if offen {
                if nachschuss.is_zero() {
                    diff.push("no Rückfrage for the Nachschusskapital".into());
                }
            } else {
                let jahr: i32 = s(m, "wirtschaftsjahr")
                    .and_then(|x| x.parse().ok())
                    .ok_or("wirtschaftsjahr")?;
                let zeile = formularzeilen(r, jahr).and_then(|z| {
                    let mut zeilen = vec![decuma_erklaerung::jahr_meldung::Zeile {
                        schluessel: "einlagen_kapitalruecklage".into(),
                        nr: None,
                        bezeichnung: String::new(),
                        formularzeile: None,
                        formular: vec![],
                        herkunft: "berechnet".into(),
                        wert: Some(wert),
                    }];
                    decuma_erklaerung::ertrag_befehle::formular(&z, "kst", &mut zeilen, &Default::default());
                    zeilen.remove(0).formularzeile
                });
                let soll = arr(e.ok_or("erwartet")?, "zeilen").first().map(|z| {
                    (
                        format!(
                            "{}, Zeile {}",
                            s(z, "vordruck").unwrap_or_default(),
                            i(z, "zeile").unwrap_or_default()
                        ),
                        b(z, "wert"),
                    )
                });
                if !nachschuss.is_zero() || soll != Some((zeile.unwrap_or_default(), Some(wert))) {
                    diff.push(format!("engine {wert} (Nachschuss {nachschuss}), expected {soll:?}"));
                }
            }
        }
        // KSt 1 F Zeilen 17 to 20 from the balances at the end of the previous year; none in the first
        // Wirtschaftsjahr, and with a Leistung there neither Zeile 20 nor the end of the Einlagekonto
        // (ja-steuer-056 to -058).
        "ja-steuer-056" | "ja-steuer-057" | "ja-steuer-058" => {
            use decuma_erklaerung::ertrag_befehle::{self as eb, KstZusatz};
            let m = g.get("mandant").ok_or("mandant")?;
            let kr = s(m, "kontenrahmen").ok_or("kontenrahmen")?.to_lowercase();
            let p = plan(&kr);
            let salden = arr(g, "salden_schluss_vorjahr");
            // The result of the previous year stands in its GuV (a Posten without Konto).
            let ek = (!salden.is_empty()).then(|| {
                eb::eigenkapital_vorjahr(salden.iter().map(|x| {
                    let pos = s(x, "konto")
                        .and_then(|n| p.konten.get(n))
                        .and_then(|k| k.position.as_deref());
                    (
                        pos.or(s(x, "posten").map(|_| "guv.17")),
                        b(x, "betrag").unwrap_or_default(),
                    )
                }))
            });
            let saldo = |n: &str| -> Betrag {
                salden
                    .iter()
                    .filter(|x| s(x, "konto") == Some(n))
                    .filter_map(|x| b(x, "betrag"))
                    .sum()
            };
            let (nenn, offen_einlagen) = eb::nennkapital(&kr, &saldo);
            let leistung = !arr(g, "leistungen_im_wirtschaftsjahr").is_empty();
            let z = KstZusatz {
                eigenkapital: ek,
                nennkapital: Some(nenn).filter(|n| !n.is_zero()),
                einlagen_offen: offen_einlagen,
                einlagekonto: Some(b(g, "einlagekonto_schluss_vorjahr").unwrap_or_default()),
                leistung_erstes_jahr: ek.is_none() && leistung,
                ..Default::default()
            };
            let mut kst = eb::kst_zusatzzeilen(&Default::default(), &z, decuma_commands::Sprache::De);
            eb::formular(
                &formularzeilen(r, 2025).ok_or("formularzeilen 2025")?,
                "kst",
                &mut kst,
                &Default::default(),
            );
            let ist: Vec<(String, String)> = decuma_erklaerung::jahr_meldung::blatt(&kst)
                .into_iter()
                .filter_map(|z| Some((z.formularzeile?, z.wert)))
                .collect();
            let zeilen_17_20 = |(l, _): &&(String, String)| {
                ["17", "18", "19", "20"]
                    .iter()
                    .any(|n| l == &format!("Anlage KSt 1 F, Zeile {n}"))
            };
            if ablehnung {
                if !z.leistung_erstes_jahr || kst.iter().any(|z| z.schluessel == "einlagekonto_endbestand") {
                    diff.push(format!("no question for the Leistung: {kst:?}"));
                }
            } else if let Some(e) = e.filter(|e| e.get("zeilen").is_some()) {
                for x in arr(e, "zeilen") {
                    let soll = (
                        format!("{}, Zeile {}", s(x, "vordruck").unwrap_or_default(), x["zeile"]),
                        s(x, "wert").unwrap_or_default().to_string(),
                    );
                    if !ist.contains(&soll) {
                        diff.push(format!("{soll:?} not in {ist:?}"));
                    }
                }
            } else if ist.iter().any(|x| zeilen_17_20(&x)) {
                diff.push(format!("first year with lines 17 to 20: {ist:?}"));
            }
        }
        // GewSt 1 A Zeile 50: interest of §§ 233a to 237 AO counts, the deductible Säumniszuschläge
        // not; a Rückfrage only when they lift the Finanzierungsanteile over the Freibetrag
        // (ja-steuer-059, -060).
        "ja-steuer-059" | "ja-steuer-060" => {
            use decuma_erklaerung::ertrag_befehle as eb;
            use decuma_erklaerung::ertragsteuer as est;
            let rg = crate::katalog_jahreserklaerung::regeln(2025).ok_or("rule data of the schemes")?;
            let linien = formularzeilen(r, 2025).ok_or("formularzeilen 2025")?;
            let m = g.get("mandant").ok_or("mandant")?;
            let rahmen: Vec<String> = match s(m, "kontenrahmen") {
                Some(k) => vec![k.to_lowercase()],
                None => vec!["skr04".into(), "skr03".into()],
            };
            let salden = arr(g, "salden");
            for kr in &rahmen {
                let saldo = |n: &str| -> Betrag {
                    salden
                        .iter()
                        .filter(|x| s(x, kr).or(s(x, "konto")) == Some(n))
                        .filter_map(|x| b(x, "betrag"))
                        .sum()
                };
                // A Konto outside the rule data takes the position of its range (an own Konto).
                let p = plan(kr);
                let position = |n: &str| {
                    p.konten.get(n).and_then(|k| k.position.clone()).or_else(|| {
                        decuma_buchhaltung::regeln::position_der_nummer(&p.gliederung, kr, n)
                            .map(|x| x.schluessel.clone())
                    })
                };
                let je_konto: BTreeMap<String, Betrag> = salden
                    .iter()
                    .filter_map(|x| {
                        Some((
                            s(x, kr).or(s(x, "konto"))?.to_string(),
                            saldo(s(x, kr).or(s(x, "konto"))?),
                        ))
                    })
                    .collect();
                let (zinsen, saeumnis) = eb::zinsen_und_saeumniszuschlaege(kr, &je_konto, &position);
                let x = est::GewEingaben {
                    finanzierungsentgelte: decuma_abschluss::steuern::Finanzierungsentgelte {
                        zinsen,
                        ..Default::default()
                    },
                    saeumniszuschlaege: saeumnis,
                    fehlbetrag: Some(Betrag::ZERO),
                    hebesatz: Some(Betrag::from(400)),
                    ..Default::default()
                };
                let gew = est::gewerbesteuer(&x, &rg);
                let gefragt = gew.rueckfragen.iter().any(|q| q.schluessel == "saeumniszuschlaege");
                let mut z = eb::gew_zusatzzeilen(&x, decuma_commands::Sprache::De);
                if gefragt {
                    z.retain(|z| z.schluessel != "entgelte_fuer_schulden");
                }
                eb::formular(&linien, "gewst", &mut z, &Default::default());
                let ist: Vec<(String, String)> = decuma_erklaerung::jahr_meldung::blatt(&z)
                    .into_iter()
                    .filter_map(|z| Some((z.formularzeile?, z.wert)))
                    .collect();
                if ablehnung {
                    if !gefragt || ist.iter().any(|(l, _)| l == "GewSt 1 A, Zeile 50") {
                        diff.push(format!("{kr}: no question {:?} {ist:?}", gew.rueckfragen));
                    }
                    continue;
                }
                for y in arr(e.ok_or("erwartet")?, "zeilen") {
                    let soll = (
                        format!("{}, Zeile {}", s(y, "vordruck").unwrap_or_default(), y["zeile"]),
                        s(y, "wert").unwrap_or_default().to_string(),
                    );
                    if !ist.contains(&soll) {
                        diff.push(format!("{kr}: {soll:?} not in {ist:?}"));
                    }
                }
                if gefragt {
                    diff.push(format!("{kr}: question {:?}", gew.rueckfragen));
                }
            }
        }
        id if id.starts_with("ja-steuer-") => {
            return Err("Not built: the schemes of Körperschaftsteuer and Gewerbesteuer with additions, reductions and loss deduction belong to Year-end 2 (#132)".into());
        }

        // ---------- Bilanz und GuV ----------
        "ja-bilanz-001" | "ja-bilanz-002" => {
            let e = e.ok_or("erwartet")?;
            let basis = muster_basis();
            let form = if id == "ja-bilanz-001" {
                Form::Kleinst
            } else {
                Form::Klein
            };
            let t = decuma_auswertung::bilanz(&basis, form);
            let (mut a, mut p) = (BTreeMap::new(), BTreeMap::new());
            werte(&t.aktiva, &mut a);
            werte(&t.passiva, &mut p);
            bilanz_pruefen("aktiva", &a, arr(e, "aktiva"), &mut diff);
            bilanz_pruefen("passiva", &p, arr(e, "passiva"), &mut diff);
            let summe: Betrag = t.aktiva.iter().map(|n| n.wert).sum();
            let passiv: Betrag = t.passiva.iter().map(|n| n.wert).sum();
            if b(e, "bilanzsumme") != Some(summe) || summe != passiv {
                diff.push(format!("sum {summe} {passiv}"));
            }
            if let Some(x) = b(e, "bilanzsumme_vorjahr")
                && x != t.aktiva.iter().map(|n| n.vergleich).sum::<Betrag>()
            {
                diff.push("previous year sum".into());
            }
            if let Some(x) = b(e, "eigenkapitalveraenderung")
                && Some(x) != p.get("passiva.A").map(|v| v.0 - v.1)
            {
                diff.push("change in equity".into());
            }
            if id == "ja-bilanz-001" {
                let salden = muster_salden();
                let soll: Betrag = salden.values().filter(|v| **v > Betrag::ZERO).copied().sum();
                if b(e, "summe_soll_vor_abschluss") != Some(soll) || b(e, "summe_haben_vor_abschluss") != Some(soll) {
                    diff.push("trial balance".into());
                }
            }
        }
        "ja-bilanz-003" | "ja-bilanz-004" => {
            let e = e.ok_or("erwartet")?;
            let basis = muster_basis();
            let form = if id == "ja-bilanz-004" {
                Form::Kleinst
            } else {
                Form::Klein
            };
            let (k, ergebnis, _, ohne) = decuma_auswertung::guv_baum(&basis, form);
            let mut w = BTreeMap::new();
            werte(&k, &mut w);
            if !ohne.is_empty() {
                diff.push(format!("unmapped {ohne:?}"));
            }
            let posten = arr(e, "posten");
            if id == "ja-bilanz-003" {
                // The small form by position: "6 a) ..." is guv.6.a, "Rohergebnis" guv.rohergebnis.
                for x in posten {
                    let text = s(x, "posten").unwrap();
                    let key = format!("guv.{}", schluessel_von(text).to_lowercase());
                    match w.get(&key) {
                        Some((wert, _, _)) if b(x, "betrag") == Some(wert.abs()) => {}
                        ist => diff.push(format!("{key} ({text}): engine {ist:?}")),
                    }
                }
                return if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) };
            }
            let liste: Vec<(String, Betrag)> = k.iter().map(|n| (n.bezeichnung.clone(), n.wert)).collect();
            if posten.len() != liste.len() {
                diff.push(format!(
                    "{} positions, expected {}: {liste:?}",
                    liste.len(),
                    posten.len()
                ));
            }
            for (x, (name, wert)) in posten.iter().zip(&liste) {
                // An expense shows positive in the catalog, negative in the tree.
                if b(x, "betrag") != Some(wert.abs()) {
                    diff.push(format!("{}: engine {name} {wert}", s(x, "posten").unwrap()));
                }
            }
            if ergebnis != Betrag::new(4219401, 2) {
                diff.push(format!("result {ergebnis}"));
            }
        }
        // The Konten of the steuerliche Nebenleistungen: paired between the charts, each in its GuV
        // Posten, never in the Posten of the taxes (ja-bilanz-029).
        "ja-bilanz-029" => {
            let e = e.ok_or("erwartet")?;
            let (p03, p04) = (plan("skr03"), plan("skr04"));
            for (k03, k04) in e.get("paare").and_then(Value::as_table).ok_or("paare")? {
                let k04 = k04.as_str().unwrap_or_default();
                if skr03(r, k04).as_deref() != Some(k03.as_str()) {
                    diff.push(format!("{k03} is not the SKR03 pair of {k04}"));
                }
            }
            for (kr, p) in [("skr03", &p03), ("skr04", &p04)] {
                let mut je_posten: BTreeMap<String, Betrag> = BTreeMap::new();
                for x in arr(g, "salden") {
                    let n = s(x, kr).ok_or(kr)?;
                    let pos = p.konten.get(n).and_then(|k| k.position.clone()).unwrap_or_default();
                    *je_posten.entry(pos).or_default() += b(x, "saldo").unwrap_or_default();
                }
                for x in arr(e, "ausweis_beide_kontenrahmen") {
                    let nr = s(x, "posten")
                        .and_then(|t| t.strip_prefix("GuV "))
                        .and_then(|t| t.split('.').next())
                        .ok_or("posten")?;
                    let ist = je_posten.get(&format!("guv.{nr}")).copied().unwrap_or_default().abs();
                    if Some(ist) != b(x, "betrag_aus_diesen_konten") {
                        diff.push(format!("{kr}: GuV {nr} {ist}"));
                    }
                }
                if je_posten.keys().any(|k| k == "guv.14" || k == "guv.16") {
                    diff.push(format!("{kr}: a balance in the Posten of the taxes {je_posten:?}"));
                }
            }
        }
        // Kapitalrücklage and called-up Nachschüsse in both charts: the pairs, the Bilanz of each chart
        // (Form::Gross, where the own Posten and the Vermerk stand).
        "ja-bilanz-028" => {
            let e = e.ok_or("erwartet")?;
            let st = tag(g, "stichtag").ok_or("stichtag")?;
            let p03 = plan("skr03");
            for (nr03, nr04) in e["paare"].as_table().ok_or("paare")? {
                let ist = p03.konten.get(nr03.as_str()).and_then(|k| k.skr04.clone());
                if ist.as_deref() != nr04.as_str() {
                    diff.push(format!("{nr03}: engine {ist:?}"));
                }
            }
            for kr in ["skr03", "skr04"] {
                let mut p = plan(kr);
                let zeilen = arr(g, "salden")
                    .iter()
                    .map(|z| {
                        let (konto, saldo) = (s(z, kr).unwrap(), b(z, "saldo").unwrap());
                        konto_aufnehmen(&mut p, konto);
                        Zeile {
                            datum: st,
                            konto: konto.into(),
                            soll: saldo.max(Betrag::ZERO),
                            haben: (-saldo).max(Betrag::ZERO),
                            kostenstelle: None,
                            eb: false,
                            sv: false,
                            posten: None,
                        }
                    })
                    .collect();
                let basis = Basis {
                    betrieb: Uuid::nil(),
                    plan: p,
                    zeilen,
                    wj_monat: 1,
                    z: Zeitraum {
                        von: NaiveDate::from_ymd_opt(st.year(), 1, 1).unwrap(),
                        bis: st,
                    },
                    v: None,
                    kostenstelle: None,
                    einzelunternehmen: false,
                };
                let t = decuma_auswertung::bilanz(&basis, Form::Gross);
                let alle: Vec<&Knoten> = t.aktiva.iter().chain(&t.passiva).flat_map(alle_knoten).collect();
                let knoten = |k: &str| alle.iter().find(|n| n.position == k).copied();
                let [kr_, ns] = arr(e, "ausweis_beide_kontenrahmen") else {
                    return Err("ausweis".into());
                };
                let a2 = knoten("passiva.A.II");
                let ist = (a2.map(|n| n.wert), a2.and_then(|n| n.davon.as_ref()).map(|d| d.wert));
                if ist != (b(kr_, "betrag"), b(kr_, "davon_eingefordertes_nachschusskapital")) {
                    diff.push(format!("{kr} A.II: engine {ist:?}"));
                }
                let n = knoten("aktiva.B.II.eingeforderte_nachschuesse").map(|n| n.wert);
                if n != b(ns, "betrag") {
                    diff.push(format!("{kr} eingeforderte Nachschüsse: engine {n:?}"));
                }
                for x in arr(e, "nicht_in").iter().filter_map(Value::as_str) {
                    let k = format!(
                        "aktiva.{}",
                        x.trim_start_matches("Aktiva ").replace(' ', "").trim_end_matches('.')
                    );
                    if knoten(&k).is_some_and(|n| !n.wert.is_zero()) {
                        diff.push(format!("{kr}: a value in {k}"));
                    }
                }
            }
        }
        id if id.starts_with("ja-bilanz-") => {
            return Err(
                "Not built here: covered by the case files of Reports 1 (tests/cases/auswertung) or a later runner"
                    .into(),
            );
        }

        // ---------- Größenklassen ----------
        id if id.starts_with("ja-groesse-") => return groesse_fall(j, f),

        // ---------- Jahreswechsel ----------
        "ja-wechsel-001" | "ja-wechsel-008" => {
            let mut salden = muster_salden();
            let mut p = plan("skr04");
            let bu = muster_buchungen();
            let bis = if id == "ja-wechsel-008" { 0 } else { 10 };
            for z in bu.iter().take(bis) {
                anwenden(&mut salden, z);
            }
            let ab = |p: &mut Plan, salden: &BTreeMap<String, Betrag>| {
                for k in salden.keys() {
                    konto_aufnehmen(p, k);
                }
                vortrag::ableiten(
                    salden,
                    |k| p.konten[k].position.as_deref().is_some_and(|x| x.starts_with("guv.")),
                    |k| p.konten[k].art == "vortrag",
                    (&j.konten.ergebnisvortrag_gewinn, &j.konten.ergebnisvortrag_verlust),
                )
            };
            if id == "ja-wechsel-008" {
                let vor = ab(&mut p, &salden);
                anwenden(&mut salden, &bu[0]);
                let nach = ab(&mut p, &salden);
                let k = |v: &vortrag::Saldenvortrag| v.zeilen.iter().find(|z| z.konto == "0690").map(|z| z.saldo);
                if (k(&vor), k(&nach))
                    != (
                        b(g, "vortrag_0690_vor_ereignis_2"),
                        b(e.unwrap(), "vortrag_0690_nach_ereignis_2"),
                    )
                {
                    diff.push(format!("0690 {:?} {:?}", k(&vor), k(&nach)));
                }
                return if diff.is_empty() {
                    Err("pure part passes; accepted booking in the open year checked by the Command".into())
                } else {
                    Err(format!("computed part: {}", diff.join("; ")))
                };
            }
            let e = e.ok_or("erwartet")?;
            let v = ab(&mut p, &salden);
            let soll: Vec<(String, Betrag)> = arr(e, "vortrag")
                .iter()
                .map(|z| (s(z, "konto").unwrap().to_string(), b(z, "saldo").unwrap()))
                .collect();
            let ist: Vec<(String, Betrag)> = v.zeilen.iter().map(|z| (z.konto.clone(), z.saldo)).collect();
            let (mut a, mut x) = (ist.clone(), soll.clone());
            a.sort();
            x.sort();
            if a != x {
                diff.push(format!("carry-forward {ist:?}"));
            }
            if (b(e, "summe_soll"), b(e, "summe_haben")) != (Some(v.summe_soll), Some(v.summe_haben)) {
                diff.push("sums".into());
            }
            for k in arr(e, "ohne_vortrag") {
                if v.zeilen
                    .iter()
                    .any(|z| Some(z.konto.as_str()) == k.as_str() && !z.ergebnisvortrag)
                {
                    diff.push(format!("{k} carried"));
                }
            }
            if b(e, "davon_2970_vorjahresergebnis_ohne_beschluss").is_some_and(|x| x != v.ergebnis) {
                diff.push(format!("result {}", v.ergebnis));
            }
            // The Bilanzsumme less the Wertberichtigung deducted from the receivables.
            if b(e, "probe_bilanzsumme") != Some(v.summe_soll - Betrag::from(1000)) {
                diff.push("probe".into());
            }
        }
        "ja-wechsel-002" | "ja-wechsel-003" | "ja-wechsel-005" => {
            let e = e.ok_or("erwartet")?;
            let be = g.get("beschluss");
            let ergebnis = b(g, "jahresueberschuss_2026").or(b(g, "jahresfehlbetrag")).unwrap();
            let v = buchungen::verwendung(
                ergebnis,
                b(g, "gewinnvortrag_aus_vorjahren").unwrap(),
                be.and_then(|x| b(x, "ausschuettung")).unwrap_or_default(),
                be.and_then(|x| b(x, "ruecklage")).unwrap_or_default(),
            )
            .map_err(|x| format!("refused {x}"))?;
            if let Some(x) = be.and_then(|x| b(x, "vortrag"))
                && x != ergebnis - v.ausschuettung - v.einstellung_gewinnruecklagen
            {
                diff.push("vortrag of the year".into());
            }
            for (k, ist) in [
                ("gewinnvortrag_nach_beschluss", v.vortrag),
                ("verbindlichkeit_gegenueber_gesellschaftern", v.ausschuettung),
                ("posten_a_iv_nach_vortrag", v.vortrag),
            ] {
                if b(e, k).is_some_and(|x| x != ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
            if s(e, "bezeichnung").is_some_and(|x| (x == "Verlustvortrag") != (v.vortrag < Betrag::ZERO)) {
                diff.push("label".into());
            }
        }
        "ja-wechsel-006" => {
            let e = e.ok_or("erwartet")?;
            let salden = muster_salden();
            if b(e, "offene_posten_forderungen_summe") != Some(salden["1200"])
                || b(e, "offene_posten_verbindlichkeiten_summe") != Some(-salden["3300"])
            {
                diff.push("Offene Posten".into());
            }
            let mut summe = Betrag::ZERO;
            for a in arr(e, "anlagen") {
                let (ak, lieferung) = match s(a, "beschreibung").unwrap() {
                    "Notebook" => (Betrag::from(2400), "2025-01-01"),
                    _ => (Betrag::from(3000), "2026-07-01"),
                };
                let l = Linear {
                    anschaffungskosten: ak,
                    lieferung: lieferung.parse().unwrap(),
                    jahre: 3,
                    voll_im_ersten_jahr: false,
                };
                let p = afa::plan(&l, 1, j.rundung);
                let bw = afa::buchwert(&l, &p, 2026);
                summe += bw;
                if (b(a, "abschreibungen_kumuliert"), b(a, "buchwert")) != (Some(ak - bw), Some(bw)) {
                    diff.push(format!("{a}: engine {bw}"));
                }
            }
            if summe != salden["0690"] - Betrag::from(1300) {
                diff.push("register against Konto 0690".into());
            }
        }
        // The opening of the Ergebnisvortrag before the resolution (verdict 2), in both charts.
        "ja-wechsel-018" => {
            let e = e.ok_or("erwartet")?;
            let mut salden = BTreeMap::new();
            salden.insert(
                j.konten.ergebnisvortrag_gewinn.clone(),
                -b(g, "gewinnvortrag_aus_vorjahren").unwrap(),
            );
            salden.insert("4400".to_string(), b(g, "jahresfehlbetrag_vorjahr").unwrap().abs());
            let v = vortrag::ableiten(
                &salden,
                |k| k == "4400",
                |_| false,
                (&j.konten.ergebnisvortrag_gewinn, &j.konten.ergebnisvortrag_verlust),
            );
            for (feld, kr) in [("eroeffnung_skr04", false), ("eroeffnung_skr03", true)] {
                let m = |k: &str| {
                    if kr {
                        skr03(r, k).unwrap_or_default()
                    } else {
                        k.to_string()
                    }
                };
                let ist: Vec<Vec<BZeile>> = v
                    .zeilen
                    .iter()
                    .map(|z| {
                        if z.saldo < Betrag::ZERO {
                            vec![
                                buchungen::soll(&j.konten.saldenvortrag, -z.saldo),
                                buchungen::haben(&m(&z.konto), -z.saldo),
                            ]
                        } else {
                            vec![
                                buchungen::soll(&m(&z.konto), z.saldo),
                                buchungen::haben(&j.konten.saldenvortrag, z.saldo),
                            ]
                        }
                    })
                    .collect();
                for (z, x) in ist.iter().zip(arr(e, feld)) {
                    diff.extend(gleiche_buchung(z, x).err().map(|d| format!("{feld}: {d}")));
                }
                if ist.len() != arr(e, feld).len() {
                    diff.push(format!("{feld}: {} bookings", ist.len()));
                }
            }
            let a4: Betrag = -v.zeilen.iter().map(|z| z.saldo).sum::<Betrag>();
            if b(e, "posten_a_iv") != Some(a4) || (s(e, "bezeichnung") == Some("Verlustvortrag")) != (a4 < Betrag::ZERO)
            {
                diff.push(format!("A.IV {a4}"));
            }
        }
        // Starting during the year (Migration 1): the Rückfrage of the Bankkonto and Weg C.
        "ja-wechsel-015" => {
            let a = &g["auszug"];
            let differenz = b(a, "anfangssaldo").unwrap() - b(&g["bankkonto"], "buchsaldo_vor_import").unwrap();
            let tag: chrono::NaiveDate = s(a, "von").unwrap().parse().unwrap();
            let bilanz = s(&g["mandant"], "gewinnermittlung") == Some("Bilanz");
            if decuma_buchhaltung::bank::anfangssaldo_frage(differenz, tag, bilanz).map(|x| x.len()) != Some(3) {
                diff.push("no Rückfrage with three answers".into());
            }
        }
        "ja-wechsel-016" => {
            let e = e.ok_or("erwartet")?;
            let m: BTreeMap<String, Betrag> = g["salden"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| (s(x, "konto").unwrap().to_string(), b(x, "saldo").unwrap()))
                .collect();
            let z =
                decuma_meldung::umstieg::saldenuebernahme(&m, "9000", &["1800".into()], decuma_commands::Sprache::De)
                    .map_err(|e| format!("refused: {}", e.message))?;
            let seite = |k: Option<&str>, soll: bool| -> Betrag {
                z.iter()
                    .filter(|x| {
                        k.is_none_or(|k| x.konto == k) && (x.seite == decuma_buchhaltung::journal::Seite::Soll) == soll
                    })
                    .map(|x| x.betrag)
                    .sum()
            };
            let ohne_vortrag = |soll| seite(None, soll) - seite(Some("9000"), soll);
            let bank = seite(Some("1800"), true) - seite(Some("1800"), false);
            for (k, ist) in [
                ("summe_soll", ohne_vortrag(true)),
                ("summe_haben", ohne_vortrag(false)),
                (
                    "saldo_vortragskonto_nach_uebernahme",
                    seite(Some("9000"), true) - seite(Some("9000"), false),
                ),
                ("buchsaldo_bank", bank),
                ("differenz_zum_auszug", b(&g["auszug"], "anfangssaldo").unwrap() - bank),
            ] {
                if b(e, k) != Some(ist) {
                    diff.push(format!("{k} {ist}"));
                }
            }
            let tag: chrono::NaiveDate = s(&g["auszug"], "von").unwrap().parse().unwrap();
            let hinweis = decuma_buchhaltung::bank::anfangssaldo_frage(
                b(&g["auszug"], "anfangssaldo").unwrap() - bank,
                tag,
                true,
            )
            .is_some();
            if Some(hinweis) != e.get("hinweis_anfangssaldo").and_then(Value::as_bool) {
                diff.push(format!("hinweis_anfangssaldo {hinweis}"));
            }
        }
        "ja-wechsel-017" => {
            let e = e.ok_or("erwartet")?;
            let tag: chrono::NaiveDate = "2026-07-01".parse().unwrap();
            for (x, w) in g["eingaben"]
                .as_array()
                .unwrap()
                .iter()
                .zip(e["ergebnis"].as_array().unwrap())
            {
                let nr = x["nr"].as_integer().unwrap_or_default();
                let ist = match nr {
                    // "Das Konto ist neu": no Buchung; the hint stays while the balance is not 0,00.
                    1 | 2 => {
                        let a = b(x, "anfangssaldo_auszug").unwrap();
                        let hinweis = decuma_buchhaltung::bank::anfangssaldo_frage(a, tag, true).is_some()
                            && !decuma_buchhaltung::bank::konto_neu_zulaessig(a);
                        (Some("keine"), None, Some(hinweis))
                    }
                    3 => {
                        let m = BTreeMap::from([("1800".to_string(), Betrag::from(12500))]);
                        let r = decuma_meldung::umstieg::saldenuebernahme(
                            &m,
                            "9000",
                            &["1800".into()],
                            decuma_commands::Sprache::De,
                        );
                        (None, Some(if r.is_err() { "abgelehnt" } else { "angenommen" }), None)
                    }
                    _ => {
                        let m = BTreeMap::from([
                            ("1800".to_string(), b(x, "summe_soll").unwrap()),
                            ("2900".to_string(), -b(x, "summe_haben").unwrap()),
                        ]);
                        let r = decuma_meldung::umstieg::saldenuebernahme(
                            &m,
                            "9000",
                            &["1800".into()],
                            decuma_commands::Sprache::De,
                        );
                        (None, Some(if r.is_err() { "abgelehnt" } else { "angenommen" }), None)
                    }
                };
                let soll = (
                    s(w, "buchung"),
                    s(w, "eingabe"),
                    w.get("hinweis_anfangssaldo").and_then(Value::as_bool),
                );
                if ist != soll {
                    diff.push(format!("nr {nr}: {ist:?}, expected {soll:?}"));
                }
            }
        }
        // The checks before the close (ADR 0042, "Year-end checks"): tolerance zero, a check
        // lists and never books.
        "ja-abschluss-028" | "ja-abschluss-029" | "ja-abschluss-030" | "ja-abschluss-031" | "ja-abschluss-032" => {
            let e = e.ok_or("erwartet")?;
            let basis = if id == "ja-abschluss-029" {
                &fall_von("abschlussbuchungen.toml", "ja-abschluss-028")["gegeben"]
            } else {
                g
            };
            let stichtag = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
            let mut eintraege: Vec<pruefen::Eintrag> = arr(basis, "verzeichnis")
                .iter()
                .map(|v| {
                    if let Some(ak) = b(v, "anschaffungskosten") {
                        let a = Anlage {
                            bezeichnung: s(v, "beschreibung").unwrap_or_default().into(),
                            konto: s(v, "konto").unwrap_or_default().into(),
                            behandlung: "gwg".into(),
                            anschaffungskosten: ak,
                            lieferung: tag(v, "tag_der_anschaffung").unwrap(),
                            jahre: None,
                            voll_im_ersten_jahr: false,
                            abgang: None,
                            zeitanteil: None,
                            ..Default::default()
                        };
                        pruefen::Eintrag::von(&a, 2026, stichtag, j, 1, grenzen.rundung, "6260")
                    } else {
                        pruefen::Eintrag {
                            konto: s(v, "konto").unwrap_or_default().into(),
                            aufwand: j.konten.abschreibung_sachanlagen.clone(),
                            buchwert: b(v, "buchwert_am_stichtag").unwrap_or_default(),
                            afa: b(v, "afa_des_jahres").unwrap_or_default(),
                        }
                    }
                })
                .collect();
            for p in arr(g, "sammelposten") {
                let y = i(p, "bildungsjahr").unwrap() as i32;
                let a = Anlage {
                    bezeichnung: format!("Sammelposten {y}"),
                    konto: "0675".into(),
                    behandlung: "sammelposten".into(),
                    anschaffungskosten: b(p, "betrag").unwrap(),
                    lieferung: NaiveDate::from_ymd_opt(y, 6, 30).unwrap(),
                    jahre: None,
                    voll_im_ersten_jahr: false,
                    // § 6 Abs. 2a Satz 3 EStG: the sale of the event does not reduce the pool.
                    abgang: tag(&g["ereignis"], "datum")
                        .filter(|_| s(&g["ereignis"], "art").is_some_and(|x| x.ends_with(&y.to_string()))),
                    zeitanteil: None,
                    ..Default::default()
                };
                let x = pruefen::Eintrag::von(&a, 2026, stichtag, j, 1, grenzen.rundung, "6264");
                if let Some(z) = arr(e, "plan").iter().find(|z| i(z, "bildungsjahr") == Some(y as i64))
                    && (b(z, "aufloesung_2026") != Some(x.afa) || b(z, "buchwert_am_stichtag") != Some(x.buchwert))
                {
                    diff.push(format!("pool {y}: {} {}", x.afa, x.buchwert));
                }
                eintraege.push(x);
            }
            let salden: BTreeMap<String, Betrag> = g
                .get("salden")
                .or_else(|| arr(g, "eingaben").first().and_then(|x| x.get("salden")))
                .and_then(Value::as_table)
                .map(|t| {
                    t.iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap().parse().unwrap()))
                        .collect()
                })
                .unwrap_or_default();
            let lauf = |salden: &BTreeMap<String, Betrag>, e: &Value, diff: &mut Vec<String>| {
                let ab = pruefen::anlagen(&eintraege, salden);
                for x in &ab {
                    let k = &x.konto;
                    let summe = if x.konto.starts_with('0') {
                        format!("summe_buchwerte_{k}")
                    } else {
                        ["summe_afa", "summe_sofortabzug", "summe_aufloesung"]
                            .into_iter()
                            .find(|f| e.get(f).is_some())
                            .unwrap_or("summe_afa")
                            .into()
                    };
                    if b(e, &summe).is_some_and(|w| w != x.verzeichnis) {
                        diff.push(format!("{summe}: engine {}", x.verzeichnis));
                    }
                    if b(e, &format!("differenz_{k}")).is_some_and(|w| w != x.differenz) {
                        diff.push(format!("differenz_{k}: engine {}", x.differenz));
                    }
                }
                let stimmt = ab.iter().all(|x| x.differenz.is_zero());
                if s(e, "pruefung").is_some_and(|p| (p == "stimmt") != stimmt) {
                    diff.push(format!("pruefung: engine stimmt={stimmt}"));
                }
            };
            if arr(e, "ergebnis").is_empty() {
                lauf(&salden, e, &mut diff);
            } else {
                for x in arr(e, "ergebnis") {
                    let eingabe = arr(g, "eingaben")
                        .iter()
                        .find(|y| i(y, "nr") == i(x, "nr"))
                        .ok_or("eingabe")?;
                    let sa = eingabe["salden"]
                        .as_table()
                        .unwrap()
                        .iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap().parse().unwrap()))
                        .collect();
                    lauf(&sa, x, &mut diff);
                }
            }
        }
        "ja-abschluss-033" | "ja-abschluss-034" | "ja-abschluss-035" | "ja-abschluss-036" | "ja-abschluss-037" => {
            let jahr = i(g, "geschaeftsjahr").unwrap() as i32;
            let (beginn, stichtag) = (afa::beginn(jahr, 1), afa::stichtag(jahr, 1));
            let be = &g["beleg"];
            let leistung = tag(be, "leistungszeitraum_von").zip(tag(be, "leistungszeitraum_bis"));
            let belegdatum = tag(be, "belegdatum");
            let eingang = tag(be, "eingang").or(belegdatum).unwrap();
            let offen = pruefen::beleg(beginn, stichtag, belegdatum, eingang, leistung);
            if ablehnung {
                // Rule 5: asked and listed until answered, never assigned to a year.
                if offen != Some(pruefen::OffenerBeleg::OhneLeistung) {
                    diff.push(format!("engine {offen:?}, expected a Rückfrage"));
                }
            } else {
                let e = e.ok_or("erwartet")?;
                let gelistet = |abgeschlossen: bool| !abgeschlossen && offen.is_some();
                for k in ["gelistet", "gelistet_fuer_2026"] {
                    if let Some(w) = e.get(k).and_then(Value::as_bool)
                        && w != gelistet(false)
                    {
                        diff.push(format!("{k}: engine {}", gelistet(false)));
                    }
                }
                for x in arr(e, "ergebnis") {
                    let eingabe = arr(g, "eingaben")
                        .iter()
                        .find(|y| i(y, "nr") == i(x, "nr"))
                        .ok_or("eingabe")?;
                    // The close without a Buchung needs its reason (case.resolve_without_buchung).
                    let angenommen =
                        s(&eingabe["abschluss_ohne_buchung"], "grund").is_some_and(|g| !g.trim().is_empty());
                    if x.get("abschluss_angenommen").and_then(Value::as_bool) != Some(angenommen)
                        || x.get("gelistet").and_then(Value::as_bool) != Some(gelistet(angenommen))
                    {
                        diff.push(format!("nr {:?}: engine angenommen={angenommen}", i(x, "nr")));
                    }
                }
                if let Some(z) = s(e, "vorsteuer_zeitraum") {
                    let ist = match offen {
                        Some(pruefen::OffenerBeleg::NachStichtag { vorsteuer: (y, m) }) => format!("{y}-{m:02}"),
                        _ => String::new(),
                    };
                    if ist != z {
                        diff.push(format!("vorsteuer_zeitraum: engine {ist}"));
                    }
                    let netto = b(be, "brutto").unwrap() - b(be, "steuer").unwrap();
                    if b(e, "aufwand_2026_vorschlag") != Some(netto) {
                        diff.push(format!("aufwand: {netto}"));
                    }
                }
            }
        }
        // The final payment of a previous year against its Rückstellung, as tax_payment.record
        // books it (decuma_verwaltung::zahlungsplan::abschlusszahlung), on SKR04 and SKR03.
        "ja-abschluss-041" | "ja-abschluss-042" | "ja-abschluss-043" => {
            let e = e.ok_or("erwartet")?;
            let w = crate::katalog_verwaltung::werte(r, "zahlungen");
            let einzeln = |k: &str| g.get(k).map(|x| vec![x.clone()]).unwrap_or_default();
            let rs = [arr(g, "rueckstellungen").to_vec(), einzeln("rueckstellung")].concat();
            let zs = [arr(g, "abschlusszahlungen").to_vec(), einzeln("abschlusszahlung")].concat();
            let art = |steuer: &str| match steuer {
                "Körperschaftsteuer" => "koerperschaftsteuer",
                "Solidaritätszuschlag" => "solidaritaetszuschlag",
                _ => "gewerbesteuer",
            };
            for kr in ["skr04", "skr03"] {
                let p = plan(kr);
                let bank = p.konto_der_regel("1800").map_err(|e| e.message)?;
                let mut ist: Vec<Vec<BZeile>> = vec![];
                let (mut danach, mut aufwand, mut ertrag) = (Betrag::ZERO, Betrag::ZERO, Betrag::ZERO);
                for z in &zs {
                    let steuer = s(z, "steuer").or_else(|| s(&rs[0], "steuer")).unwrap();
                    let r0 = rs
                        .iter()
                        .find(|x| s(x, "steuer") == Some(steuer))
                        .ok_or("rueckstellung")?;
                    let betrag = b(z, "betrag").unwrap();
                    let a = decuma_verwaltung::zahlungsplan::abschlusszahlung(
                        &w,
                        &p,
                        art(steuer),
                        betrag,
                        b(r0, "betrag").unwrap(),
                    )
                    .map_err(|e| e.message)?;
                    aufwand += a
                        .soll
                        .iter()
                        .filter(|x| x.0 != a.rueckstellung)
                        .map(|x| x.1)
                        .sum::<Betrag>();
                    let mut bu: Vec<BZeile> = a.soll.iter().map(|(k, x)| buchungen::soll(k, *x)).collect();
                    bu.push(BZeile {
                        konto: bank.clone(),
                        seite: "haben".into(),
                        betrag,
                    });
                    ist.push(bu);
                    match a.aufloesung.filter(|_| a.rest > Betrag::ZERO) {
                        Some(k) => {
                            ertrag += a.rest;
                            ist.push(vec![
                                buchungen::soll(&a.rueckstellung, a.rest),
                                BZeile {
                                    konto: k,
                                    seite: "haben".into(),
                                    betrag: a.rest,
                                },
                            ]);
                        }
                        None => danach += a.rest,
                    }
                }
                let soll = arr(e, &format!("buchungen_{kr}"));
                if soll.len() != ist.len() {
                    diff.push(format!("{kr}: {} Buchungen, expected {}", ist.len(), soll.len()));
                }
                for (x, y) in ist.iter().zip(soll) {
                    if let Err(d) = gleiche_buchung(x, y) {
                        diff.push(format!("{kr}: {d}"));
                    }
                }
                for (k, w) in [
                    ("rueckstellung_danach", danach),
                    ("rueckstellungen_danach", danach),
                    ("aufwand_2027", aufwand),
                    ("ertrag_2027", ertrag),
                ] {
                    if b(e, k).is_some_and(|x| x != w) {
                        diff.push(format!("{kr} {k}: engine {w}"));
                    }
                }
            }
        }
        // Istversteuerung: the tax of the unpaid Rechnung on „nicht fällig“, the checks, the closing
        // entry and the move at the payment, in both Kontenrahmen.
        "ja-abschluss-044" => {
            let e = e.ok_or("erwartet")?;
            let re = arr(g, "vorgaenge_2026")
                .iter()
                .find(|v| i(v, "nr") == Some(3))
                .ok_or("vorgang 3")?;
            let rechnung_tag = tag(re, "rechnungsdatum").unwrap();
            let zahlung_tag = tag(&arr(re, "zahlungen")[0], "datum").unwrap();
            let stichtag = tag(g, "bilanzstichtag").unwrap();
            for (kennung, sk) in [
                ("skr04", "salden_skr04_vor_abschluss"),
                ("skr03", "salden_skr03_vor_abschluss"),
            ] {
                let mut p = plan(kennung);
                p.schluessel = r.schluessel.clone();
                let k = |nr: &str| p.konto_der_regel(nr).unwrap();
                let zeile = |konto: String, seite, betrag: &str, rolle: Option<journal::Rolle>| journal::Zeile {
                    konto,
                    seite,
                    betrag: betrag.parse().unwrap(),
                    steuerschluessel: rolle.map(|_| "UST_19".into()),
                    steuerschluessel_ab: rolle.map(|_| r.schluessel_ab),
                    rolle,
                    meldedatum: rolle.map(|_| rechnung_tag),
                    bei_zahlung: false,
                    leistung_meldedatum: None,
                    kostenstelle_id: None,
                };
                let mut rechnung = vec![
                    zeile(
                        p.konto_der_rolle("forderungen").unwrap(),
                        journal::Seite::Soll,
                        "3570.00",
                        None,
                    ),
                    zeile(k("4400"), journal::Seite::Haben, "3000.00", Some(journal::Rolle::Basis)),
                    zeile(k("3806"), journal::Seite::Haben, "570.00", Some(journal::Rolle::Steuer)),
                ];
                journal::nicht_faellig_buchen(&p, &mut rechnung, |_| true);
                let erw = &e[format!("buchung_rechnung_{kennung}").as_str()];
                let steuer = &rechnung[2];
                let nf = s(&arr(erw, "haben")[1], "konto").unwrap();
                if steuer.konto != nf || steuer.meldedatum.is_some() || rechnung[1].meldedatum != Some(rechnung_tag) {
                    diff.push(format!(
                        "{kennung} Rechnung: engine {} {:?}",
                        steuer.konto, steuer.meldedatum
                    ));
                }
                // The checks on the balances before the closing entry.
                let sa = |nr: &str| b(&g[sk], &k(nr)).unwrap_or_default();
                let ust = -(sa("3806") + sa("3816"));
                let ev = &e["erloesverprobung"];
                if -sa("4400") * Betrag::new(19, 2) != ust || b(ev, "umsatzsteuer_plus_nicht_faellig") != Some(ust) {
                    diff.push(format!("{kennung} Erlösverprobung: engine {ust}"));
                }
                let basis = &g["voranmeldungen_uebermittelt"];
                let meldungen = vec![
                    pruefen::Voranmeldung {
                        meldung: "2026-01 bis 2026-11".into(),
                        kz83: b(&basis[0], "summe_kz83").unwrap(),
                        kz83_heute: b(&basis[0], "summe_kz83").unwrap(),
                        faellig: Some(stichtag),
                        uebermittelt: true,
                        gezahlt: None,
                    },
                    pruefen::Voranmeldung {
                        meldung: "2026-12".into(),
                        kz83: b(&basis[1], "kz83").unwrap(),
                        kz83_heute: b(&basis[1], "kz83").unwrap(),
                        faellig: tag(&basis[1], "faellig"),
                        uebermittelt: true,
                        gezahlt: None,
                    },
                ];
                // The Steuerkonten of the check: the Konten "nicht fällig" are not among them.
                let steuerkonten: Betrag = p
                    .konten
                    .values()
                    .filter(|x| x.art == "steuer" && x.seitenwechsel.as_deref() == Some("saldiert_finanzamt"))
                    .filter(|x| {
                        !["3820", "3830", "3840"]
                            .iter()
                            .any(|n| p.konto_der_regel(n).ok().as_ref() == Some(&x.nummer))
                    })
                    .map(|x| b(&g[sk], &x.nummer).unwrap_or_default())
                    .sum();
                let u = pruefen::umsatzsteuer(
                    stichtag,
                    stichtag,
                    steuerkonten,
                    sa("3820"),
                    Betrag::ZERO,
                    &meldungen,
                    None,
                );
                let (an, ge) = (
                    &e["angemeldet_gegen_steuerkonten"],
                    &e["gezahlt_gegen_vorauszahlungskonten"],
                );
                if Some(u.vorauszahlungssoll) != b(an, "vorauszahlungssoll")
                    || Some(u.saldo_steuerkonten) != b(an, "saldo_steuerkonten_ohne_nicht_faellig")
                    || Some(u.differenz_angemeldet) != b(an, "differenz")
                    || Some(u.schuld_laut_buechern) != b(ge, "schuld_laut_buechern")
                    || Some(u.am_stichtag_noch_nicht_faellig) != b(ge, "am_stichtag_noch_nicht_faellig")
                    || !u.stimmt
                {
                    diff.push(format!("{kennung} Umsatzsteuer: engine {u:?}"));
                }
                let nfo = &e["nicht_faellig_gegen_offene_posten"];
                let je = pruefen::nicht_faellig(&[(k("3816"), -sa("3816"))], &[(steuer.konto.clone(), steuer.betrag)]);
                if je
                    != [(
                        k("3816"),
                        b(nfo, "saldo_nicht_faellig").unwrap(),
                        b(nfo, "steuer_offener_ist_forderungen").unwrap(),
                    )]
                {
                    diff.push(format!("{kennung} nicht fällig: engine {je:?}"));
                }
                // The closing entry leaves "nicht fällig" standing; Bilanz B.2, carried forward.
                let ust_salden: Vec<(String, Betrag)> = p
                    .konten
                    .values()
                    .filter(|x| {
                        x.art == "steuer"
                            && x.seitenwechsel.as_deref() == Some("saldiert_finanzamt")
                            && x.nummer != k("3840")
                    })
                    .filter_map(|x| b(&g[sk], &x.nummer).map(|v| (x.nummer.clone(), v)))
                    .collect();
                let (ab, _) = buchungen::umsatzsteuer_abschluss(&ust_salden, &k("3840"));
                diff.extend(gleiche_buchung(&ab, &e[format!("abschlussbuchung_{kennung}").as_str()]).err());
                let konto = &p.konten[&k("3816")];
                if konto.position.as_deref() != Some("passiva.B.2")
                    || konto.position_gegenseite.as_deref() != Some("aktiva.B.II.4")
                {
                    diff.push(format!("{kennung} 3816 position {:?}", konto.position));
                }
                // The payment moves the tax to the Umsatzsteuer Konto, dated the credit.
                let ist: Vec<(journal::Zeile, decuma_buchhaltung::zahlung::Zaehlt)> = rechnung[1..]
                    .iter()
                    .map(|z| {
                        (
                            journal::Zeile {
                                meldedatum: z.meldedatum.or(z.leistung_meldedatum),
                                ..z.clone()
                            },
                            decuma_buchhaltung::zahlung::Zaehlt::Ist,
                        )
                    })
                    .collect();
                let anteile = decuma_buchhaltung::zahlung::ist_anteile_aus(
                    &ist,
                    Betrag::ZERO,
                    b(&arr(re, "zahlungen")[0], "brutto").unwrap(),
                    b(re, "brutto").unwrap(),
                    zahlung_tag,
                    &journal::nicht_faellig(&p),
                )
                .map_err(|x| x.message)?;
                let bz = &e[format!("buchung_zahlung_{kennung}").as_str()]
                    .as_array()
                    .ok_or("buchung_zahlung")?[1];
                let (so, ha) = (&arr(bz, "soll")[0], &arr(bz, "haben")[0]);
                let erwartet = vec![
                    format!("{} Soll {} None", s(so, "konto").unwrap(), s(so, "betrag").unwrap()),
                    format!(
                        "{} Haben {} Some({})",
                        s(ha, "konto").unwrap(),
                        s(ha, "betrag").unwrap(),
                        s(bz, "meldedatum").unwrap()
                    ),
                ];
                let umbuchung: Vec<String> = anteile
                    .iter()
                    .filter(|z| z.rolle != Some(journal::Rolle::Basis) && z.konto != k("4400"))
                    .map(|z| format!("{} {:?} {} {:?}", z.konto, z.seite, z.betrag, z.meldedatum))
                    .collect();
                if umbuchung != erwartet {
                    diff.push(format!("{kennung} Zahlung: engine {umbuchung:?}"));
                }
            }
        }
        "ja-abschluss-038" | "ja-abschluss-039" | "ja-abschluss-040" => {
            let e = e.ok_or("erwartet")?;
            let basis = &fall_von("abschlussbuchungen.toml", "ja-abschluss-038")["gegeben"];
            let stichtag = tag(basis, "bilanzstichtag").unwrap();
            let sa = |k: &str| {
                g.get("salden")
                    .and_then(|x| b(x, k))
                    .or_else(|| b(&basis["salden"], k))
                    .unwrap_or_default()
            };
            let mut meldungen = vec![];
            for v in arr(basis, "voranmeldungen_uebermittelt") {
                let z = s(v, "zeitraeume").unwrap();
                let (von, bis) = z.split_once(" bis ").unwrap_or((z, z));
                let m0: u32 = von[5..].parse().unwrap();
                let m1: u32 = bis[5..].parse().unwrap();
                for m in m0..=m1 {
                    let kz83 = b(v, "kz83_je_zeitraum").unwrap();
                    let faellig = tag(v, "faellig").or_else(|| {
                        // Due before the Stichtag where the case says so: the tenth of the month after next.
                        v.get("faellig_vor_dem_stichtag")
                            .and_then(Value::as_bool)
                            .filter(|x| *x)
                            .map(|_| NaiveDate::from_ymd_opt(2026, m, 1).unwrap())
                    });
                    meldungen.push(pruefen::Voranmeldung {
                        meldung: format!("2026-{m:02}"),
                        kz83,
                        kz83_heute: kz83,
                        faellig,
                        uebermittelt: true,
                        gezahlt: None,
                    });
                }
            }
            let leer = Value::Table(Default::default());
            let zus = g.get("zusaetzlich").unwrap_or(&leer);
            if let Some(bu) = zus.get("buchung") {
                let z = s(bu, "zeitraum").unwrap();
                let m = meldungen.iter_mut().find(|m| m.meldung == z).unwrap();
                m.kz83_heute -= b(bu, "vorsteuer").unwrap();
            }
            let mut svz_konto = sa("3830");
            if let Some(va) = zus.get("voranmeldung") {
                // The payment of this Voranmeldung is not booked.
                let m = meldungen
                    .iter_mut()
                    .find(|m| Some(m.meldung.as_str()) == s(va, "zeitraum"))
                    .unwrap();
                m.faellig = tag(va, "faellig");
            }
            if id == "ja-abschluss-038" && !basis["sondervorauszahlung"]["zahlung_gebucht"].as_bool().unwrap() {
                svz_konto = Betrag::ZERO;
            }
            let u = pruefen::umsatzsteuer(
                stichtag,
                stichtag,
                sa("3806") + sa("1406"),
                sa("3820"),
                svz_konto,
                &meldungen,
                b(&basis["sondervorauszahlung"], "kz38"),
            );
            for (k, w) in [
                (
                    "summe_kz83",
                    u.vorauszahlungssoll - b(&basis["sondervorauszahlung"], "kz38").unwrap(),
                ),
                ("vorauszahlungssoll", u.vorauszahlungssoll),
                ("saldo_steuerkonten", u.saldo_steuerkonten),
                ("differenz_angemeldet", u.differenz_angemeldet),
                ("saldo_vorauszahlungskonten", u.saldo_vorauszahlungskonten),
                ("schuld_laut_buechern", u.schuld_laut_buechern),
                ("am_stichtag_noch_nicht_faellig", u.am_stichtag_noch_nicht_faellig),
                ("faellig_ohne_gebuchte_zahlung", u.faellig_ohne_gebuchte_zahlung),
            ] {
                if b(e, k).is_some_and(|x| x != w) {
                    diff.push(format!("{k}: engine {w}"));
                }
            }
            if (s(e, "pruefung") == Some("stimmt")) != u.stimmt {
                diff.push(format!("pruefung: engine stimmt={}", u.stimmt));
            }
            let mut gelistet: Vec<String> = u
                .abweichend
                .iter()
                .map(|(m, a, h)| format!("{m} {a} {h} {}", h - a))
                .collect();
            gelistet.extend(u.ohne_zahlung.iter().map(|(m, x)| format!("{m} {x}")));
            let soll: Vec<String> = arr(e, "gelistet")
                .iter()
                .map(|x| match b(x, "unterschied") {
                    Some(d) => format!(
                        "{} {} {} {d}",
                        s(x, "zeitraum").unwrap(),
                        b(x, "kz83_uebermittelt").unwrap(),
                        b(x, "kz83_nach_buchungsstand").unwrap()
                    ),
                    None => format!("{} {}", s(x, "zeitraum").unwrap(), b(x, "kz83").unwrap()),
                })
                .collect();
            if gelistet != soll {
                diff.push(format!("gelistet: engine {gelistet:?}"));
            }
        }
        "ja-wechsel-019" => {
            let e = e.ok_or("erwartet")?;
            let offene = arr(g, "offene_pruefungen").len();
            for x in arr(e, "ergebnis") {
                let v = arr(g, "versuche")
                    .iter()
                    .find(|y| i(y, "nr") == i(x, "nr"))
                    .ok_or("versuch")?;
                let r = pruefen::abschliessen(
                    offene,
                    v.get("bestaetigung").and_then(Value::as_bool).unwrap_or(false),
                    s(v, "grund"),
                );
                let ok = match (x.get("abgeschlossen").and_then(Value::as_bool), s(x, "verlangt")) {
                    (Some(true), _) => r == Ok(true),
                    (_, Some("Grund")) => r == Err(pruefen::Verweigert::OhneGrund),
                    _ => r == Err(pruefen::Verweigert::Offen),
                };
                if !ok {
                    diff.push(format!("nr {:?}: engine {r:?}", i(x, "nr")));
                }
            }
            if pruefen::abschliessen(0, false, None) != Ok(false) {
                diff.push("without an open check the close needs no confirmation".into());
            }
        }
        // The opening after a UG year with an Einstellung: the Bilanzgewinn on Gewinnvortrag vor
        // Verwendung, the reserve carried, the Konten of the Ergebnisverwendung at zero.
        "ja-wechsel-020" => {
            let e = e.ok_or("erwartet")?;
            for kr in ["skr04", "skr03"] {
                let mut p = plan(kr);
                let nr = |k: &str| {
                    if kr == "skr04" {
                        k.to_string()
                    } else {
                        skr03(r, k).unwrap()
                    }
                };
                let mut salden: BTreeMap<String, Betrag> = arr(g, "salden_am_stichtag")
                    .iter()
                    .map(|z| (nr(s(z, "konto").unwrap()), b(z, "saldo").unwrap()))
                    .collect();
                // The result of the GuV on a revenue Konto; the assets balance the books.
                let jue = b(g, "jahresueberschuss").unwrap();
                salden.insert(nr("4400"), -jue);
                let summe: Betrag = salden.values().copied().sum();
                salden.insert(nr("1800"), -summe);
                for k in salden.keys() {
                    konto_aufnehmen(&mut p, k);
                }
                let v = vortrag::ableiten(
                    &salden,
                    |k| {
                        p.konten[k].position.as_deref().is_some_and(|x| x.starts_with("guv."))
                            || p.konten[k].art == "ergebnisverwendung"
                    },
                    |k| p.konten[k].art == "vortrag",
                    (
                        &nr(&j.konten.ergebnisvortrag_gewinn),
                        &nr(&j.konten.ergebnisvortrag_verlust),
                    ),
                );
                let saldo = |k: &str| v.zeilen.iter().find(|z| z.konto == k).map(|z| -z.saldo);
                for bu in arr(e, &format!("eroeffnungsbuchungen_{kr}")) {
                    let h = &arr(bu, "haben")[0];
                    if saldo(s(h, "konto").unwrap()) != b(h, "betrag") {
                        diff.push(format!(
                            "{kr} {}: engine {:?}",
                            s(h, "konto").unwrap(),
                            saldo(s(h, "konto").unwrap())
                        ));
                    }
                }
                for k in arr(e, "beginnen_mit_null").iter().filter_map(Value::as_str) {
                    if v.zeilen.iter().any(|z| z.konto == k) {
                        diff.push(format!("{kr} {k} carried"));
                    }
                }
                let ek: Betrag = v
                    .zeilen
                    .iter()
                    .filter(|z| p.konten[&z.konto].art == "eigenkapital")
                    .map(|z| -z.saldo)
                    .sum();
                if Some(ek) != b(e, "probe_eigenkapital") {
                    diff.push(format!("{kr} equity {ek}"));
                }
            }
        }
        id if id.starts_with("ja-wechsel-") => {
            return Err("Not built: the opening balance of a Bankkonto when starting during the year belongs to the import (Migration 1, #126)".into());
        }
        _ => return Err("Not built: Year-end 2 (#132)".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

fn groesse_fall(j: &Jahr, f: &Value) -> Result<(), String> {
    let id = s(f, "id").unwrap_or_default();
    let g = &f["gegeben"];
    let e = f.get("erwartet");
    let ablehnung = f.get("erwartet_ablehnung").is_some();
    let offen = s(f, "erwartet_status") == Some("nicht_berechenbar");
    let m = |v: &Value| -> Merkmale {
        Merkmale {
            bilanzsumme: b(v, "bilanzsumme").unwrap_or_default(),
            umsatzerloese: s(v, "umsatzerloese")
                .and_then(|x| x.trim_start_matches("unter ").parse().ok())
                .unwrap_or_default(),
            arbeitnehmer: b(v, "arbeitnehmer")
                .or(b(v, "arbeitnehmer_ohne_geschaeftsfuehrer"))
                .unwrap_or_default(),
        }
    };
    let klasse = |k: &str| -> Option<Klasse> {
        Some(match k {
            "kleinst" => Klasse::Kleinst,
            "klein" => Klasse::Klein,
            "mittelgroß" => Klasse::Mittelgross,
            "groß" => Klasse::Gross,
            _ => return None,
        })
    };
    match id {
        "ja-groesse-010" => {
            for (x, y) in arr(g, "gesellschaften").iter().zip(arr(e.unwrap(), "ergebnis")) {
                let mm = m(&x["an_beiden_stichtagen"]);
                let ist = groesse::bestimmen(Some(&mm), &mm, None, &j.schwellen).map_err(str::to_string)?;
                if Some(ist.klasse) != s(y, "groessenklasse").and_then(klasse) {
                    return Err(format!("engine {ist:?}"));
                }
            }
            Ok(())
        }
        // A capital-market company counts as large whatever the marks: refused, not served.
        "ja-groesse-011" => {
            if ablehnung && g["kapitalmarktorientiert"].as_bool() == Some(true) {
                Ok(())
            } else {
                Err("expected the refusal".into())
            }
        }
        "ja-groesse-012" => {
            let q: Vec<Betrag> = arr(g, "beschaeftigte")
                .iter()
                .map(|x| Betrag::from(i(x, "arbeitnehmer").unwrap()))
                .collect();
            let n = groesse::arbeitnehmer([q[0], q[1], q[2], q[3]]);
            let e = e.unwrap();
            if b(e, "arbeitnehmer_im_jahresdurchschnitt") != Some(n)
                || e["schwelle_10_ueberschritten"].as_bool() != Some(n > j.schwellen.kleinst.arbeitnehmer)
            {
                return Err(format!("engine {n}"));
            }
            Ok(())
        }
        // Whether the managing shareholder counts decides the class here: the product asks when the
        // two counts lead to different classes.
        "ja-groesse-013" => {
            let x = &g["an_beiden_stichtagen"];
            let ohne = m(x);
            let mit = Merkmale {
                arbeitnehmer: ohne.arbeitnehmer + Betrag::from(i(x, "gesellschafter_geschaeftsfuehrer").unwrap()),
                ..ohne
            };
            let k = |v: &Merkmale| groesse::am_stichtag(v, &j.schwellen);
            if offen && k(&ohne) != k(&mit) {
                Ok(())
            } else {
                Err("expected the Rückfrage".into())
            }
        }
        // The exclusion of a pure holding is judgement: a Rückfrage whenever the class is Kleinst
        // and the company holds participations.
        "ja-groesse-014" => {
            let mm = m(&g["an_beiden_stichtagen"]);
            let holding = s(g, "gegenstand_laut_satzung").is_some_and(|t| t.contains("Beteiligungen"));
            let k = groesse::am_stichtag(&mm, &j.schwellen);
            if offen && holding && k == Klasse::Kleinst {
                Ok(())
            } else {
                Err(format!("engine {k:?}"))
            }
        }
        _ => {
            let st = arr(g, "stichtage");
            let neu = g.get("neugruendung").and_then(Value::as_bool) == Some(true);
            let (vor, jetzt) = match (neu, st.len()) {
                (true, _) | (_, 1) => (None, m(&st[0])),
                _ => (Some(m(&st[0])), m(&st[1])),
            };
            let bisher = s(g, "klasse_bisher").and_then(klasse);
            let ist = groesse::bestimmen(vor.as_ref(), &jetzt, bisher, &j.schwellen).map_err(str::to_string)?;
            let e = e.ok_or("erwartet")?;
            if Some(ist.klasse) != s(e, "groessenklasse_2026").and_then(klasse) {
                return Err(format!("engine {ist:?}"));
            }
            Ok(())
        }
    }
}

/// The Kosten of an asset bought for `netto` under `key` as the engine books and reads it: the lines
/// of journal::ableiten on 0670 and anlage::kosten_der_zeile; a line without a rate takes the tax
/// the invoice shows (anlage::ohne_satz).
fn gebucht(
    r: &Regeln,
    key: &str,
    netto: Betrag,
    abziehbar: bool,
    gezeigt: Option<Betrag>,
) -> Result<anlage::Kosten, String> {
    let plan = r.plan();
    let tag = NaiveDate::from_ymd_opt(2026, 5, 12);
    let a = journal::ableiten(
        &plan,
        &journal::Basis {
            konto: "0670".into(),
            seite: journal::Seite::Soll,
            betrag: netto,
            ist_brutto: false,
            steuer: None,
            schluessel: key.into(),
            vorsteuer_abziehbar: abziehbar,
            kostenstelle_id: None,
        },
        &decuma_buchhaltung::regeln::Tage {
            leistung: tag,
            rechnung: tag,
            erhalten: tag,
            eingang: tag,
        },
    )
    .map_err(|e| e.message)?;
    let zeilen: Vec<_> = a
        .zeilen
        .into_iter()
        .filter(|z| z.seite == journal::Seite::Soll)
        .map(|z| (z.konto, z.betrag, z.rolle.map(|x| x.as_str().to_string())))
        .collect();
    let k = anlage::kosten_der_zeile(&zeilen, 0);
    match plan.regel(key).map_err(|e| e.message)?.satz {
        Some(_) => Ok(k),
        None => anlage::ohne_satz(
            k,
            gezeigt,
            anlage::hoechster_satz(&plan),
            None,
            &crate::ausgaben::grenzen(r),
        )
        .map_err(|x| format!("{x:?}")),
    }
}

/// The geringwertige Wirtschaftsgüter and the Sammelposten (Books 4 block 3, ja-anlage-001 to -007,
/// -041 to -045).
fn gwg_fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let id = s(f, "id").unwrap_or_default();
    let g = f.get("gegeben").ok_or("gegeben")?;
    let e = f.get("erwartet");
    let grenzen = crate::ausgaben::grenzen(r);
    let mut diff = vec![];
    match id {
        "ja-anlage-041" => {
            let e = e.ok_or("erwartet")?;
            let w = g.get("wirtschaftsgut").ok_or("wirtschaftsgut")?;
            let netto = b(w, "anschaffungskosten").ok_or("anschaffungskosten")?;
            let wahl = s(g, "wahl_des_jahres").and_then(crate::ausgaben::wahl);
            let beh =
                anlage::einordnen(anlage::Kosten::netto(netto), wahl, &grenzen).map_err(|x| format!("asks {x}"))?;
            let Some((bestand, aufwand)) = beh.konten().filter(|_| beh == Behandlung::Gwg) else {
                return Err(format!("treatment {beh:?}, expected a GWG"));
            };
            // The acquisition: the asset, the Vorsteuer of the key, the liability (the capture).
            let vst = r
                .regel("VST_19")
                .and_then(|x| x.konto_vorsteuer.clone())
                .unwrap_or_default();
            let vorsteuer = (netto * Betrag::from(19) / Betrag::ONE_HUNDRED).round_dp(2);
            let mut ist: Vec<Vec<(&str, String, Betrag)>> = vec![
                vec![
                    ("soll", bestand.into(), netto),
                    ("soll", vst, vorsteuer),
                    ("haben", "3300".into(), netto + vorsteuer),
                ],
                vec![("soll", aufwand.into(), netto), ("haben", bestand.into(), netto)],
            ];
            for bu in e.get("buchungen").and_then(Value::as_array).ok_or("buchungen")? {
                let nr = bu.get("nr").and_then(Value::as_integer).ok_or("nr")? as usize;
                let zeilen = ist.get_mut(nr - 1).ok_or("nr")?;
                for seite in ["soll", "haben"] {
                    for l in bu.get(seite).and_then(Value::as_array).into_iter().flatten() {
                        match zeilen
                            .iter()
                            .position(|z| z.0 == seite && s(l, "skr04") == Some(z.1.as_str()))
                        {
                            Some(i) => {
                                let z = zeilen.remove(i);
                                diff.extend(zeile(r, l, &z.1, z.2));
                            }
                            None => diff.push(format!("booking {nr}: no line of the engine for {l}")),
                        }
                    }
                }
                diff.extend(zeilen.iter().map(|z| format!("booking {nr}: line {z:?} not expected")));
            }
            if b(e, "aufwand_2026") != Some(netto) || b(e, "buchwert_2026_12_31") != Some(Betrag::ZERO) {
                diff.push("expense or book value".into());
            }
            if s(e, "guv_posten") != Some(position(r, aufwand).as_str())
                || s(e, "bilanzposten_bestandskonto") != Some(position(r, bestand).as_str())
            {
                diff.push(format!("positions {} {}", position(r, aufwand), position(r, bestand)));
            }
        }
        "ja-anlage-042" => {
            let e = e.ok_or("erwartet")?;
            let wahl = g.get("wahl_des_jahres").ok_or("wahl")?;
            let mut pools = vec![];
            for z in g.get("zugaenge").and_then(Value::as_array).ok_or("zugaenge")? {
                let jahr = z.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
                let netto = b(z, "anschaffungskosten").ok_or("anschaffungskosten")?;
                let w = s(wahl, &jahr.to_string()).and_then(crate::ausgaben::wahl);
                if anlage::einordnen(anlage::Kosten::netto(netto), w, &grenzen) != Ok(Behandlung::Sammelposten) {
                    diff.push(format!("{jahr}: {netto} not into the pool"));
                }
                pools.push((jahr, netto));
            }
            let (bestand, aufwand) = Behandlung::Sammelposten.konten().unwrap();
            let k = e.get("konten").ok_or("konten")?;
            let soll = [
                ("bestand_skr04", Some(bestand.to_string())),
                ("bestand_skr03", skr03(r, bestand)),
                ("aufwand_skr04", Some(aufwand.to_string())),
                ("aufwand_skr03", skr03(r, aufwand)),
                ("guv_posten", Some(position(r, aufwand))),
                ("bilanzposten", Some(position(r, bestand))),
            ];
            for (feld, ist) in soll {
                if s(k, feld).map(str::to_string) != ist {
                    diff.push(format!("{feld}: engine {ist:?}, expected {:?}", s(k, feld)));
                }
            }
            for a in e.get("aufloesung").and_then(Value::as_array).ok_or("aufloesung")? {
                let jahr = a.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
                let mut summe = Betrag::ZERO;
                for (bildung, netto) in &pools {
                    let x = anlage::aufloesung(*netto, *bildung, jahr, grenzen.rundung);
                    summe += x;
                    if b(a, &format!("aus_{bildung}")) != Some(x) {
                        diff.push(format!("{jahr} from {bildung}: engine {x}"));
                    }
                }
                let wert: Betrag = pools
                    .iter()
                    .map(|(bi, n)| anlage::buchwert(*n, *bi, jahr, grenzen.rundung))
                    .sum();
                if (b(a, "summe"), b(a, "buchwert_ende")) != (Some(summe), Some(wert)) {
                    diff.push(format!("{jahr}: engine {summe} {wert}"));
                }
            }
        }
        // A pool not divisible by five: the rounding of a fifth is a parameter; the default of the
        // rule data runs against its variant, the other setting against the other variant.
        "ja-anlage-045" => {
            let e = e.ok_or("erwartet")?;
            let summe = b(g.get("sammelposten").ok_or("sammelposten")?, "summe").ok_or("summe")?;
            for (rundung, variante) in [
                (anlage::Rundung::Kaufmaennisch, "variante_kaufmaennisch"),
                (anlage::Rundung::Abgeschnitten, "variante_abgeschnitten"),
            ] {
                let v = e.get(variante).ok_or(variante)?;
                let mut gesamt = Betrag::ZERO;
                for y in 2026..=2030 {
                    let x = anlage::aufloesung(summe, 2026, y, rundung);
                    gesamt += x;
                    if b(v, &format!("aufloesung_{y}")) != Some(x) {
                        diff.push(format!("{variante} {y}: engine {x}"));
                    }
                }
                if b(v, "summe_aufloesung") != Some(gesamt) {
                    diff.push(format!("{variante}: sum {gesamt}"));
                }
            }
            if grenzen.rundung != anlage::Rundung::Kaufmaennisch {
                diff.push("the default of the rule data changed: update this case's note".into());
            }
        }
        // One acquisition against the limits and the choice of the year (§ 6 Abs. 2 and 2a EStG).
        _ => {
            let w = g.get("wirtschaftsgut").ok_or("wirtschaftsgut")?;
            let netto = b(w, "anschaffungskosten").ok_or("anschaffungskosten")?;
            let wahl = s(g, "wahl_des_jahres").and_then(crate::ausgaben::wahl);
            let selbst = s(w, "art").map(|a| a.contains("selbständig nutzbar"));
            let ist = verzeichnis::behandeln(anlage::Kosten::netto(netto), wahl, selbst, None, &grenzen);
            let Some(e) = e else {
                // ja-anlage-044: the choice is asked, nothing is booked.
                return match ist {
                    Err(Frage::WahlDesJahres) if f.get("erwartet_ablehnung").is_some() => Ok(()),
                    x => Err(format!("engine {x:?}, expected the Rückfrage")),
                };
            };
            let beh = ist.map_err(|x| format!("asks {x:?}"))?;
            let name = match beh {
                Behandlung::Aufwand | Behandlung::Gwg => "Sofortabzug",
                Behandlung::Sammelposten => "Sammelposten",
                Behandlung::Anlage => "Abschreibung über die Nutzungsdauer",
            };
            if s(e, "behandlung") != Some(name) {
                diff.push(format!("treatment {beh:?}"));
            }
            let flag = |k: &str| e.get(k).and_then(Value::as_bool);
            // The list of § 6 Abs. 2 Satz 4 EStG is kept above the expense limit only.
            for (k, ist) in [
                ("verzeichnis_geringwertige", beh == Behandlung::Gwg),
                ("sammelposten", beh == Behandlung::Sammelposten),
                ("sofortabzug", matches!(beh, Behandlung::Aufwand | Behandlung::Gwg)),
                ("bestandsverzeichnis", beh == Behandlung::Anlage),
            ] {
                if flag(k).is_some_and(|x| x != ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
            if let Some(x) = b(e, "aufwand_2026")
                && x != netto
            {
                diff.push(format!("expense {netto}"));
            }
            let jahr = |y: i32| anlage::aufloesung(netto, 2026, y, grenzen.rundung);
            for a in e.get("aufloesung").and_then(Value::as_array).into_iter().flatten() {
                let y = a.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
                if b(a, "betrag") != Some(jahr(y)) {
                    diff.push(format!("{y}: engine {}", jahr(y)));
                }
            }
            if let Some(je) = b(e, "aufloesung_je_jahr")
                && (2026..=2030).any(|y| jahr(y) != je)
            {
                diff.push("fifth per year".into());
            }
            if let Some(jahre) = e.get("jahre").and_then(Value::as_array) {
                let ist: Vec<i64> = (2026..2032).filter(|y| !jahr(*y).is_zero()).map(i64::from).collect();
                if jahre.iter().filter_map(Value::as_integer).collect::<Vec<_>>() != ist {
                    diff.push(format!("years {ist:?}"));
                }
            }
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// An entry of a Kontenrahmen of the rule data by its number.
/// The kinds of assets of the rule data (Books 6, ja-anlage-047 to -057): Konten, positions, rows of
/// the E-Bilanz, proposals, buildings, Anlagen im Bau, Finanzanlagen, nachträgliche Anschaffungskosten.
fn arten_fall(r: &Regeln, f: &Value) -> Option<Result<(), String>> {
    let id = s(f, "id")?;
    let n: u32 = id.strip_prefix("ja-anlage-")?.parse().ok()?;
    if !(47..=57).contains(&n) {
        return None;
    }
    Some(arten_pruefen(r, f, n))
}

fn arten_pruefen(r: &Regeln, f: &Value, n: u32) -> Result<(), String> {
    let roh = |k: &str| -> Vec<serde_json::Value> {
        r.roh
            .iter()
            .find(|(a, x, _)| *a == Art::Abschluss && x == k)
            .and_then(|v| v.2.as_array().cloned())
            .unwrap_or_default()
    };
    let eintraege = roh("anlagearten");
    let arten = anlage::arten(&eintraege);
    let art = |k: &str| {
        arten
            .iter()
            .find(|a| a.schluessel == k)
            .cloned()
            .ok_or(format!("kind {k}"))
    };
    let ebilanz = roh("ebilanz");
    let zeile_eb = |skr04: &str| -> Option<String> {
        ebilanz
            .iter()
            .find(|e| e["schluessel"] == format!("skr04.{skr04}"))
            .and_then(|e| e["soll"].as_str())
            .map(str::to_string)
    };
    let posten = |skr04: &str| position(r, skr04).replacen("Aktiva ", "", 1);
    let g = f.get("gegeben").ok_or("gegeben")?;
    let e = f.get("erwartet");
    let grenzen = crate::ausgaben::grenzen(r);
    let j = j26();
    let mut diff: Vec<String> = vec![];
    // The Konten of a kind in both charts against `skr04 = { bestandskonto, abschreibungskonto }`.
    let konten = |e: &Value, a: &decuma_buchhaltung::anlage::Anlageart, diff: &mut Vec<String>| {
        let ist4 = (Some(a.konto.clone()), a.afa_konto.clone());
        let ist3 = (skr03(r, &a.konto), a.afa_konto.as_deref().and_then(|k| skr03(r, k)));
        for (kr, ist) in [("skr04", ist4), ("skr03", ist3)] {
            if let Some(x) = e.get(kr).filter(|x| x.is_table()) {
                let soll = (
                    s(x, "bestandskonto").map(str::to_string),
                    s(x, "abschreibungskonto").map(str::to_string),
                );
                if soll != ist {
                    diff.push(format!("{kr} {ist:?}, expected {soll:?}"));
                }
            }
        }
    };
    let wg = g.get("wirtschaftsgut");
    let afa_von = |a: &Anlage, jahr: i32| a.afa(jahr, j, 1, grenzen.rundung);
    let bw_von = |a: &Anlage, jahr: i32| a.ak_bis(jahr, 1) - a.kumuliert(jahr, j, 1, grenzen.rundung);
    match n {
        47 | 49 | 50 => {
            let e = e.ok_or("erwartet")?;
            let w = wg.ok_or("wirtschaftsgut")?;
            let key = match s(w, "art").unwrap_or_default() {
                "Personenkraftwagen" => "pkw",
                "Maschine" => "maschine",
                _ => "software",
            };
            let a = art(key)?;
            konten(e, &a, &mut diff);
            let ak = b(w, "anschaffungskosten").ok_or("anschaffungskosten")?;
            let wahl = s(g, "wahl_des_jahres").and_then(crate::ausgaben::wahl);
            if let Some(sp) = e.get("sammelposten").and_then(Value::as_bool) {
                let beh = anlage::einordnen_art(&a, anlage::Kosten::netto(ak), wahl, &grenzen);
                if (beh == Ok(Behandlung::Sammelposten)) != sp {
                    diff.push(format!("treatment {beh:?}"));
                }
            }
            if s(e, "bilanzposten") != Some(posten(&a.konto).as_str()) {
                diff.push(format!("position {}", posten(&a.konto)));
            }
            if s(e, "zeile_e_bilanz").map(str::to_string) != zeile_eb(&a.konto) {
                diff.push(format!("row {:?}", zeile_eb(&a.konto)));
            }
            match e.get("vorschlag_nutzungsdauer") {
                Some(Value::Table(v)) => {
                    let quelle = v
                        .get("fundstelle")
                        .or(v.get("quelle"))
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let ok = a.jahre == v.get("jahre").and_then(Value::as_integer).map(|x| x as u32)
                        && (a.fundstelle.as_deref() == Some(quelle)
                            || a.herkunft
                                .as_deref()
                                .is_some_and(|h| quelle.contains(&h.replace("BMF-Schreiben", "BMF"))));
                    if !ok {
                        diff.push(format!("proposal {:?} {:?} {:?}", a.jahre, a.fundstelle, a.herkunft));
                    }
                }
                Some(_) if a.jahre.is_some() => diff.push("a proposal, expected none".into()),
                _ => {}
            }
            if let (Some(soll), Some(jahre)) = (
                b(e, "afa_2026"),
                w.get("nutzungsdauer_bestaetigt").and_then(Value::as_integer),
            ) {
                let x = Anlage {
                    konto: a.konto.clone(),
                    behandlung: "anlage".into(),
                    anschaffungskosten: ak,
                    lieferung: tag(w, "lieferung").ok_or("lieferung")?,
                    jahre: Some(jahre as u32),
                    ..Default::default()
                };
                if afa_von(&x, 2026) != soll || Some(bw_von(&x, 2026)) != b(e, "buchwert_2026_12_31") {
                    diff.push(format!("afa {} bw {}", afa_von(&x, 2026), bw_von(&x, 2026)));
                }
            }
        }
        48 => {
            // Activated (above the limits) and no kind named: the capture asks (erfassung::art_fehlt).
            let ak = b(wg.ok_or("wirtschaftsgut")?, "anschaffungskosten").ok_or("ak")?;
            if anlage::einordnen(anlage::Kosten::netto(ak), None, &grenzen) != Ok(Behandlung::Anlage)
                || s(wg.unwrap(), "art").is_some()
            {
                diff.push("not an activated asset without kind".into());
            }
        }
        51 => {
            let e = e.ok_or("erwartet")?;
            let a = art("software")?;
            let ak = b(wg.ok_or("wirtschaftsgut")?, "anschaffungskosten").ok_or("ak")?;
            let beh = anlage::einordnen_art(
                &a,
                anlage::Kosten::netto(ak),
                Some(anlage::Wahl::Sammelposten),
                &grenzen,
            );
            if beh != Ok(Behandlung::Sammelposten) {
                diff.push(format!("treatment {beh:?}"));
            }
            let (k, x) = Behandlung::Sammelposten.konten().unwrap();
            let pool = decuma_buchhaltung::anlage::Anlageart {
                konto: k.into(),
                afa_konto: Some(x.into()),
                ..a
            };
            konten(e, &pool, &mut diff);
            if b(e, "aufloesung_2026") != Some(anlage::aufloesung(ak, 2026, 2026, grenzen.rundung)) {
                diff.push("dissolution".into());
            }
        }
        52 => {
            let e = e.ok_or("erwartet")?;
            let m = g.get("anlagegut").ok_or("anlagegut")?;
            let t = g.get("teil").ok_or("teil")?;
            let a = art("maschine")?;
            let x = Anlage {
                konto: a.konto.clone(),
                behandlung: "anlage".into(),
                anschaffungskosten: b(m, "anschaffungskosten").ok_or("ak")?,
                lieferung: tag(m, "lieferung").ok_or("lieferung")?,
                jahre: i(m, "nutzungsdauer_jahre").map(|x| x as u32),
                nachtraege: vec![afa::Nachtrag {
                    datum: tag(t, "lieferung").ok_or("lieferung")?,
                    betrag: b(t, "anschaffungskosten").ok_or("ak")?,
                    restnutzungsdauer: i(g, "restnutzungsdauer_zu_beginn_2026_bestaetigt").ok_or("rnd")? as u32,
                }],
                ..Default::default()
            };
            let soll = e
                .get("buchung_des_teils")
                .and_then(|x| s(x, "soll"))
                .unwrap_or_default();
            if !soll.starts_with(&a.konto) || !soll.contains(&skr03(r, &a.konto).unwrap_or_default()) {
                diff.push(format!("Konto {}", a.konto));
            }
            if b(e, "anschaffungskosten_des_anlageguts") != Some(x.ak_bis(2026, 1))
                || b(e, "afa_2026") != Some(afa_von(&x, 2026))
                || b(e, "buchwert_2026_12_31") != Some(bw_von(&x, 2026))
            {
                diff.push(format!(
                    "ak {} afa {} bw {}",
                    x.ak_bis(2026, 1),
                    afa_von(&x, 2026),
                    bw_von(&x, 2026)
                ));
            }
        }
        53 => {
            // One purchase on the building's Konto, no share of Grund und Boden named: refused.
            if !verzeichnis::aufteilung_fehlt(&["0240"], Some("0235"), false) {
                diff.push("no refusal without the split".into());
            }
        }
        54 => {
            let e = e.ok_or("erwartet")?;
            let w = wg.ok_or("wirtschaftsgut")?;
            let am = tag(w, "uebergang").ok_or("uebergang")?;
            let bauantrag = s(w, "bauantrag").and_then(|x| format!("{x}-01-01").parse().ok());
            let satz =
                anlage::gebaeude_satz(&eintraege, false, bauantrag, None).map_err(|x| format!("refused: {x}"))?;
            for (teil, k, betrag, satz) in [
                (
                    "grund_und_boden",
                    art("grund_und_boden")?,
                    b(w, "grund_und_boden").ok_or("gub")?,
                    None,
                ),
                (
                    "gebaeude",
                    art("geschaeftsbau")?,
                    b(w, "gebaeude").ok_or("gebaeude")?,
                    Some(satz),
                ),
            ] {
                let x = e.get(teil).ok_or(teil)?;
                let a = Anlage {
                    konto: k.konto.clone(),
                    behandlung: "anlage".into(),
                    anschaffungskosten: betrag,
                    lieferung: am,
                    satz,
                    ..Default::default()
                };
                let mut d = vec![];
                if s(x, "skr04") != Some(k.konto.as_str()) || s(x, "skr03").map(str::to_string) != skr03(r, &k.konto) {
                    d.push("Konto");
                }
                if s(x, "zeile_e_bilanz").map(str::to_string) != zeile_eb(&k.konto) {
                    d.push("row");
                }
                if b(x, "afa_2026") != Some(afa_von(&a, 2026)) || b(x, "buchwert_2026_12_31") != Some(bw_von(&a, 2026))
                {
                    d.push("afa");
                }
                if let Some(sz) = s(x, "satz")
                    && (Some(sz.parse::<Betrag>().ok()) != Some(satz)
                        || s(x, "abschreibungskonto")
                            != Some(&format!(
                                "{} / {}",
                                k.afa_konto.clone().unwrap_or_default(),
                                k.afa_konto.as_deref().and_then(|z| skr03(r, z)).unwrap_or_default()
                            )))
                {
                    d.push("rate or Konto of the Abschreibung");
                }
                if !d.is_empty() {
                    diff.push(format!(
                        "{teil}: {d:?} (afa {}, bw {})",
                        afa_von(&a, 2026),
                        bw_von(&a, 2026)
                    ));
                }
            }
        }
        55 => {
            let e = e.ok_or("erwartet")?;
            for (x, soll) in arr(g, "gebaeude").iter().zip(arr(e, "saetze")) {
                let satz = anlage::gebaeude_satz(
                    &eintraege,
                    s(x, "nutzung") == Some("Wohnzwecke"),
                    None,
                    tag(x, "fertigstellung"),
                )
                .map_err(|y| format!("refused: {y}"))?;
                let jb = b(x, "anschaffungskosten").ok_or("ak")? * satz / Betrag::ONE_HUNDRED;
                if s(soll, "satz").and_then(|y| y.parse::<Betrag>().ok()) != Some(satz)
                    || b(soll, "jahresbetrag") != Some(jb)
                {
                    diff.push(format!("{satz} {jb}"));
                }
            }
        }
        56 => {
            let e = e.ok_or("erwartet")?;
            let im_bau = art("maschinen_im_bau")?;
            let ziel = art("maschine")?;
            let v = arr(g, "vorgaenge");
            let ak = b(&v[0], "netto").ok_or("netto")?;
            let fertig = tag(&v[1], "datum").ok_or("datum")?;
            let jahre = g
                .get("nutzungsdauer_bestaetigt")
                .and_then(|x| i(x, "jahre"))
                .ok_or("jahre")? as u32;
            let zugang = NaiveDate::from_ymd_opt(2026, 6, 1).unwrap();
            let vorher = Anlage {
                konto: im_bau.konto.clone(),
                behandlung: "anlage".into(),
                anschaffungskosten: ak,
                lieferung: zugang,
                ..Default::default()
            };
            let nachher = Anlage {
                konto: ziel.konto.clone(),
                lieferung: fertig,
                jahre: Some(jahre),
                im_bau: Some(verzeichnis::ImBau {
                    konto: im_bau.konto.clone(),
                    zugang,
                }),
                ..vorher.clone()
            };
            let spiegel = |a: &Anlage, jahr: i32| -> BTreeMap<String, verzeichnis::Spiegelzeile> {
                let mut je: BTreeMap<String, Vec<Anlage>> = BTreeMap::new();
                for t in a.teile() {
                    je.entry(zeile_eb(&t.konto).unwrap_or_default()).or_default().push(t);
                }
                je.iter()
                    .map(|(p, x)| {
                        (
                            p.clone(),
                            verzeichnis::spiegel(p, x, jahr, j, 1, grenzen.rundung, false),
                        )
                    })
                    .collect()
            };
            for (jahr, a, key) in [(2026, &vorher, "jahr_2026"), (2027, &nachher, "jahr_2027")] {
                let x = e.get(key).ok_or(key)?;
                let sp = spiegel(a, jahr);
                if b(x, "afa") != Some(afa_von(a, jahr)) {
                    diff.push(format!("{jahr}: afa {}", afa_von(a, jahr)));
                }
                for z in arr(x, "anlagenspiegel") {
                    let ist = sp.get(s(z, "zeile").unwrap_or_default()).cloned().unwrap_or_default();
                    let pruef = [
                        ("zugang", ist.zugaenge),
                        ("umbuchung", ist.umbuchungen),
                        ("abschreibung", ist.abschreibungen_jahr),
                        ("buchwert", ist.buchwert_ende),
                    ];
                    for (k, w) in pruef {
                        if let Some(soll) = b(z, k)
                            && soll != w
                        {
                            diff.push(format!(
                                "{jahr} {}: {k} {w}, expected {soll}",
                                s(z, "zeile").unwrap_or_default()
                            ));
                        }
                    }
                }
                if let Some(summe) = b(x, "summe_umbuchungen")
                    && sp.values().map(|z| z.umbuchungen).sum::<Betrag>() != summe
                {
                    diff.push("Umbuchungen do not sum to zero".into());
                }
                // The same rows in the Anlagenspiegel of the E-Bilanz: the Umbuchung is gross.movements
                // (no Abschreibung moved: accDepr.movements NIL), and the Anlagevermögen sums them to 0.
                let pos = decuma_erklaerung::ebilanz::regeldaten(&ebilanz, "skr04")
                    .ok_or("ebilanz")?
                    .positionen;
                let zeilen: Vec<_> = sp.clone().into_iter().collect();
                let eb = decuma_erklaerung::ebilanz_teile::anlagenspiegel(
                    &zeilen,
                    &pos,
                    decuma_erklaerung::ebilanz_teile::Sofortart::Regular,
                );
                let spalte = |p: &str, k: &str| {
                    eb.zeilen
                        .iter()
                        .find(|z| z.position == p)
                        .and_then(|z| z.spalten.get(k).copied().flatten())
                };
                for z in arr(x, "anlagenspiegel") {
                    let p = s(z, "zeile").unwrap_or_default();
                    if b(z, "umbuchung") != spalte(p, "gross.movements") || spalte(p, "accDepr.movements").is_some() {
                        diff.push(format!(
                            "{jahr} {p}: E-Bilanz movements {:?}",
                            spalte(p, "gross.movements")
                        ));
                    }
                }
                if jahr == 2027 && spalte("bs.ass.fixAss", "gross.movements") != Some(Betrag::ZERO) {
                    diff.push(format!(
                        "bs.ass.fixAss movements {:?}",
                        spalte("bs.ass.fixAss", "gross.movements")
                    ));
                }
            }
            let konten = e.get("jahr_2026").and_then(|x| s(x, "konto")).unwrap_or_default();
            if !konten.starts_with(&format!(
                "{} / {}",
                im_bau.konto,
                skr03(r, &im_bau.konto).unwrap_or_default()
            )) {
                diff.push(format!("Konto {}", im_bau.konto));
            }
        }
        57 => {
            let e = e.ok_or("erwartet")?;
            let w = wg.ok_or("wirtschaftsgut")?;
            let a = art("beteiligung")?;
            let x = Anlage {
                konto: a.konto.clone(),
                behandlung: "anlage".into(),
                anschaffungskosten: b(w, "anschaffungskosten").ok_or("ak")?,
                lieferung: tag(w, "erwerb").ok_or("erwerb")?,
                ..Default::default()
            };
            let sp = verzeichnis::spiegel("", std::slice::from_ref(&x), 2026, j, 1, grenzen.rundung, false);
            let row = e.get("anlagenspiegel").ok_or("anlagenspiegel")?;
            if s(e, "skr04") != Some(a.konto.as_str())
                || s(e, "skr03").map(str::to_string) != skr03(r, &a.konto)
                || a.afa != "keine"
                || b(e, "afa_2026") != Some(afa_von(&x, 2026))
                || b(e, "buchwert_2026_12_31") != Some(bw_von(&x, 2026))
                || s(row, "zeile").map(str::to_string) != zeile_eb(&a.konto)
                || b(row, "zugang") != Some(sp.zugaenge)
                || b(row, "buchwert") != Some(sp.buchwert_ende)
            {
                diff.push(format!(
                    "{} {:?} {} {:?}",
                    a.konto,
                    zeile_eb(&a.konto),
                    afa_von(&x, 2026),
                    sp
                ));
            }
        }
        _ => return Err("not run".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// One kind of asset of the rule data against the values of the kb (own cases jahresabschluss.anlageart.*).
pub fn anlageart(r: &Regeln, art: &str, e: &Value) -> Result<(), String> {
    let roh = r
        .roh
        .iter()
        .find(|(a, x, _)| *a == Art::Abschluss && x == "anlagearten")
        .and_then(|v| v.2.as_array().cloned())
        .unwrap_or_default();
    let a = anlage::arten(&roh)
        .into_iter()
        .find(|a| a.schluessel == art)
        .ok_or(format!("kind {art}"))?;
    let zeile = r
        .roh
        .iter()
        .find(|(x, k, _)| *x == Art::Abschluss && k == "ebilanz")
        .and_then(|v| {
            v.2.as_array()?
                .iter()
                .find(|z| z["schluessel"] == format!("skr04.{}", a.konto))?["soll"]
                .as_str()
                .map(str::to_string)
        });
    let ist = (
        a.konto.clone(),
        skr03(r, &a.konto).unwrap_or_default(),
        position(r, &a.konto).replacen("Aktiva ", "", 1),
        zeile.unwrap_or_default(),
        a.afa_konto.clone().unwrap_or_default(),
        a.afa_konto.as_deref().and_then(|k| skr03(r, k)).unwrap_or_default(),
        i64::from(a.jahre.unwrap_or(0)),
        a.fundstelle.clone().unwrap_or_default(),
    );
    let soll = (
        s(e, "skr04").unwrap_or_default().to_string(),
        s(e, "skr03").unwrap_or_default().to_string(),
        s(e, "bilanzposten").unwrap_or_default().to_string(),
        s(e, "zeile_e_bilanz").unwrap_or_default().to_string(),
        s(e, "afa_konto").unwrap_or_default().to_string(),
        s(e, "afa_konto_skr03").unwrap_or_default().to_string(),
        i(e, "jahre").unwrap_or(0),
        s(e, "fundstelle").unwrap_or_default().to_string(),
    );
    if ist == soll {
        Ok(())
    } else {
        Err(format!("{ist:?}, expected {soll:?}"))
    }
}

/// The entries of the rule data abschluss formularzeilen (with its Nachtrag) valid at the end of
/// `jahr`, as the input sheet reads them; none for a year without a version.
fn formularzeilen(r: &Regeln, jahr: i32) -> Option<Vec<serde_json::Value>> {
    let tag = NaiveDate::from_ymd_opt(jahr, 12, 31)?;
    let gilt = crate::tabellen().iter().any(|v| {
        let datum = |k: &str| {
            v.get(k)
                .and_then(|x| x.as_datetime())
                .and_then(|x| x.to_string().parse::<NaiveDate>().ok())
        };
        v.get("kennung").and_then(Value::as_str) == Some("formularzeilen")
            && datum("gueltig_ab").is_some_and(|a| a <= tag)
            && datum("gueltig_bis").is_none_or(|b| b >= tag)
    });
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == decuma_regelwerk::Art::Abschluss && k == "formularzeilen")?;
    gilt.then(|| v.as_array().cloned()).flatten()
}

fn konto<'a>(r: &'a Regeln, kennung: &str, nr: &str) -> Option<&'a serde_json::Value> {
    r.roh
        .iter()
        .find(|(a, k, _)| *a == Art::Kontenrahmen && k == kennung)?
        .2
        .as_array()?
        .iter()
        .find(|e| e["schluessel"] == nr)
}

/// The SKR03 Konto the rule data map to an SKR04 Konto.
pub fn skr03(r: &Regeln, skr04: &str) -> Option<String> {
    r.roh
        .iter()
        .find(|(a, k, _)| *a == Art::Kontenrahmen && k == "skr03")?
        .2
        .as_array()?
        .iter()
        .find(|e| e["skr04"] == skr04)
        .and_then(|e| e["schluessel"].as_str())
        .map(str::to_string)
}

/// The position of the rule data in the catalog's notation ("Aktiva A.II.3", "7 a").
fn position(r: &Regeln, skr04: &str) -> String {
    let p = konto(r, "skr04", skr04)
        .and_then(|e| e["position"].as_str())
        .unwrap_or_default();
    match p.strip_prefix("guv.") {
        Some(g) => g.replace('.', " "),
        None => p.replacen("aktiva.", "Aktiva ", 1).replacen("passiva.", "Passiva ", 1),
    }
}

/// One line of the catalog: function, SKR04, SKR03 and amount against the engine's Konto.
fn zeile(r: &Regeln, l: &Value, skr04: &str, betrag: Betrag) -> Option<String> {
    let ok = s(l, "skr04") == Some(skr04)
        && s(l, "skr03").map(str::to_string) == skr03(r, skr04)
        && b(l, "betrag") == Some(betrag);
    (!ok).then(|| format!("engine {skr04}/{:?} {betrag}, expected {l}", skr03(r, skr04)))
}

/// The coverage items a passing case of this catalog proves (rule data `grenze` `gwg`, `abschluss`).
pub fn deckt(id: &str) -> &'static [&'static str] {
    match id {
        "ja-anlage-001" | "ja-anlage-002" => &["grenze.gwg.aufwand"],
        "ja-anlage-003" | "ja-anlage-004" | "ja-anlage-041" => &["grenze.gwg.gwg"],
        "ja-anlage-006" | "ja-anlage-007" | "ja-anlage-043" | "ja-anlage-042" => &["grenze.gwg.sammelposten"],
        "ja-anlage-045" => &["grenze.gwg.rundung_fuenftel"],
        "ja-anlage-047" => &["abschluss.anlagearten.pkw"],
        "ja-anlage-049" | "ja-anlage-052" => &["abschluss.anlagearten.maschine"],
        "ja-anlage-050" | "ja-anlage-051" => &["abschluss.anlagearten.software"],
        "ja-anlage-054" => &[
            "abschluss.anlagearten.grund_und_boden",
            "abschluss.anlagearten.geschaeftsbau",
            "abschluss.anlagearten.satz.nr_1",
        ],
        "ja-anlage-055" => &[
            "abschluss.anlagearten.satz.nr_2_a",
            "abschluss.anlagearten.satz.nr_2_b",
            "abschluss.anlagearten.satz.nr_2_c",
        ],
        "ja-anlage-056" => &["abschluss.anlagearten.maschinen_im_bau"],
        "ja-anlage-057" => &["abschluss.anlagearten.beteiligung"],
        "ja-anlage-016" => &["abschluss.jahresabschluss.rundung_zwoelftel"],
        "ja-anlage-017" => &["abschluss.nutzungsdauer.computerhardware"],
        "ja-anlage-019" => &["abschluss.nutzungsdauer.software"],
        "ja-anlage-021" => &[
            "abschluss.nutzungsdauer.pkw",
            "abschluss.nutzungsdauer.mobilfunkendgeraet",
            "abschluss.nutzungsdauer.grossrechner",
            "abschluss.nutzungsdauer.bueromoebel",
        ],
        "ja-abschluss-024" => &["abschluss.jahresabschluss.ug_ruecklage"],
        "ja-abschluss-025" => &["abschluss.jahresabschluss.rundung_viertel"],
        "ja-abschluss-001" => &["abschluss.jahresabschluss.konten"],
        "ja-abschluss-005" => &["abschluss.jahresabschluss.rueckstellung_abschlusskosten"],
        "ja-abschluss-017" => &["abschluss.jahresabschluss.rechnungsabgrenzung_kleinbetrag"],
        "ja-steuer-002" => &[
            "abschluss.ertragsteuern.hinzurechnung",
            "abschluss.ertragsteuern.gewerbeertrag_rundung",
            "abschluss.ertragsteuern.steuermesszahl",
        ],
        "ja-steuer-038" => &[
            "abschluss.formularzeilen.kst.gewerbesteuer",
            "abschluss.formularzeilen.kst.summe_der_einkuenfte",
            "abschluss.formularzeilen.kst.summe_der_einkuenfte/zve_2",
            "abschluss.formularzeilen.kst.summe_der_einkuenfte/zve_32",
            "abschluss.formularzeilen.kst.zu_versteuerndes_einkommen",
        ],
        "ja-steuer-043" => &[
            "abschluss.formularzeilen.kst.koerperschaftsteuer",
            "abschluss.formularzeilen.kst.bewirtung",
            "abschluss.formularzeilen.kst.geschenke",
            "abschluss.formularzeilen.kst.zuwendungen",
            "abschluss.formularzeilen.kst.zuwendungen/anlage_z",
            "abschluss.formularzeilen.kst.abziehbare_zuwendungen",
            "abschluss.formularzeilen.kst.abziehbare_zuwendungen/zve_34",
            "abschluss.formularzeilen.kst.gesamtbetrag_der_einkuenfte",
            "abschluss.formularzeilen.kst.einkommen",
            "abschluss.formularzeilen.kst.umsaetze_und_loehne",
        ],
        "ja-steuer-044" => &["abschluss.formularzeilen.kst.investitionsabzug_deducted"],
        "ja-steuer-045" => &[
            "abschluss.formularzeilen.kst.dividenden_8b_abs_1",
            "abschluss.formularzeilen.kst.dividenden_8b_abs_1/saldo",
            "abschluss.formularzeilen.kst.nicht_abziehbar_8b_abs_5",
            "abschluss.formularzeilen.kst.nicht_abziehbar_8b_abs_5/saldo",
        ],
        "ja-steuer-046" => &[
            "abschluss.formularzeilen.gewst.entgelte_fuer_schulden",
            "abschluss.formularzeilen.gewst.kuerzung_grundbesitz",
            "abschluss.formularzeilen.gewst.zuwendungen",
            "abschluss.formularzeilen.gewst.umsaetze_und_loehne",
            "abschluss.formularzeilen.gewst.fehlbetrag_vorjahr",
        ],
        "ja-steuer-050" => &["abschluss.formularzeilen.gewst.zuwendungsvortrag"],
        "ja-steuer-047" => &["abschluss.formularzeilen.kst.nebenleistungen"],
        "ja-steuer-056" => &[
            "abschluss.formularzeilen.kst.einlagekonto_vorjahr",
            "abschluss.formularzeilen.kst.ausschuettbarer_gewinn",
        ],
        "ja-steuer-049" => &["abschluss.formularzeilen.kst.nennkapital"],
        "ja-steuer-005" => &["abschluss.ertragsteuern.koerperschaftsteuer"],
        "ja-steuer-006" => &["abschluss.ertragsteuern.solidaritaetszuschlag"],
        "ja-steuer-011" => &["abschluss.ertragsteuern.mindesthebesatz"],
        "ja-groesse-002" => &["abschluss.groessenklassen.kleinst"],
        "ja-groesse-008" => &["abschluss.groessenklassen.klein"],
        "ja-groesse-010" => &["abschluss.groessenklassen.mittelgross"],
        "fristen-abschluss-001" => &[
            "abschluss.jahresabschluss.aufstellung",
            "abschluss.jahresabschluss.aufstellung_klein",
        ],
        "fristen-abschluss-003" => &["abschluss.jahresabschluss.feststellung_klein"],
        "fristen-abschluss-004" => &["abschluss.jahresabschluss.feststellung"],
        "fristen-abschluss-005" => &["abschluss.jahresabschluss.offenlegung"],
        "fristen-abschluss-006" => &["abschluss.jahresabschluss.offenlegung_kapitalmarkt"],
        "fristen-aufbewahrung-001" => &["abschluss.jahresabschluss.aufbewahrung_belege"],
        "fristen-aufbewahrung-002" => &["abschluss.jahresabschluss.aufbewahrung_rechnungen"],
        "fristen-aufbewahrung-003" => &["abschluss.jahresabschluss.aufbewahrung_briefe"],
        "fristen-aufbewahrung-004" => &["abschluss.jahresabschluss.aufbewahrung_buecher"],
        "fristen-aufbewahrung-006" => &["abschluss.jahresabschluss.aufbewahrung_jahresabschluss"],
        "fristen-aufbewahrung-010" => &["abschluss.jahresabschluss.aufbewahrung_lieferscheine"],
        "fristen-aufbewahrung-011" => &["abschluss.jahresabschluss.aufbewahrung_belege_kreditinstitut"],
        id => crate::katalog_jahreserklaerung::deckt(id),
    }
}

/// The dates of the year-end and the retention periods (catalog fristen, rules "Jahresabschluss, ..."
/// and "Aufbewahrung"): None for every other rule.
pub fn frist_fall(f: &Value) -> Option<Result<(), String>> {
    let g = f.get("gegeben")?;
    let regel = s(g, "regel")?;
    if !(regel.starts_with("Jahresabschluss") || regel == "Aufbewahrung") {
        return None;
    }
    let e = f.get("erwartet");
    let j = j26();
    Some((|| -> Result<(), String> {
        let diff = std::cell::RefCell::new(Vec::<String>::new());
        let gleich = |k: &str, ist: NaiveDate| {
            if e.and_then(|e| tag(e, k)) != Some(ist) {
                diff.borrow_mut().push(format!("{k}: engine {ist}"));
            }
        };
        if regel == "Aufbewahrung" {
            let u = s(g, "unterlage").unwrap_or_default();
            if s(f, "erwartet_status") == Some("nicht_berechenbar") {
                // The period does not end while the Festsetzungsfrist of a tax it matters for is open.
                return if g.get("festsetzungsfrist_der_betroffenen_steuer").is_some() {
                    Ok(())
                } else {
                    Err("expected open".into())
                };
            }
            let (art, tag1, tag2) = if u.starts_with("Jahresabschluss") {
                ("jahresabschluss", tag(g, "aufgestellt_am"), tag(g, "festgestellt_am"))
            } else if u.contains("Ausgangsrechnung") {
                ("rechnungen", tag(g, "ausgestellt_am"), None)
            } else if u.contains("Lieferschein") {
                ("lieferscheine", tag(g, "rechnung_erhalten_am"), None)
            } else if u.contains("Geschäftsbrief") {
                ("briefe", tag(g, "abgesandt_am").or(tag(g, "empfangen_am")), None)
            } else if u.contains("Journal") || u.contains("Verfahrensdokumentation") {
                (
                    "buecher",
                    tag(g, "letzte_eintragung_am").or(tag(g, "entstanden_am")),
                    None,
                )
            } else if s(g, "unternehmen") == Some("Kreditinstitut") {
                ("belege_kreditinstitut", tag(g, "entstanden_am"), None)
            } else {
                ("belege", tag(g, "entstanden_am"), None)
            };
            let a = fristen::aufbewahrung(j, art, tag1.ok_or("event")?, tag2).ok_or("rule")?;
            if art != "lieferscheine" {
                gleich("fristbeginn", a.fristbeginn);
                if e.and_then(|e| i(e, "jahre")) != a.jahre.map(i64::from) {
                    diff.borrow_mut().push(format!("years {:?}", a.jahre));
                }
            }
            match e.and_then(|e| tag(e, "nicht_vor")) {
                // Organisationsunterlagen: as long as the records they explain are kept.
                Some(n) => {
                    if g.get("erlaeuterte_unterlagen_aufzubewahren_bis")
                        .and_then(|_| tag(g, "erlaeuterte_unterlagen_aufzubewahren_bis"))
                        != Some(n)
                        || a.bis > n
                    {
                        diff.borrow_mut().push(format!("nicht_vor {n}, engine {}", a.bis));
                    }
                }
                None => gleich("datum", a.bis),
            }
            if art == "jahresabschluss" && e.and_then(|e| e.get("nach_abgabenordnung")).is_some() {
                let ao = fristen::aufbewahrung(j, art, tag1.unwrap(), None).unwrap().bis;
                let hgb = fristen::aufbewahrung(j, art, tag2.unwrap(), None).unwrap().bis;
                gleich("nach_abgabenordnung", ao);
                gleich("nach_handelsgesetzbuch", hgb);
            }
            let d = diff.into_inner();
            return if d.is_empty() { Ok(()) } else { Err(d.join("; ")) };
        }
        let st = tag(g, "abschlussstichtag").ok_or("abschlussstichtag")?;
        let klasse = match s(g, "groessenklasse").unwrap_or_default() {
            "kleinst" => Klasse::Kleinst,
            "klein" => Klasse::Klein,
            "mittelgroß" => Klasse::Mittelgross,
            _ => Klasse::Gross,
        };
        let km = g.get("kapitalmarktorientiert").and_then(Value::as_bool) == Some(true);
        let t = fristen::termine(j, st, klasse, km).ok_or("rule data")?;
        match regel {
            "Jahresabschluss, Aufstellung" => match t.aufstellung_spaetestens {
                Some(x) => {
                    gleich("regelfrist", t.aufstellung);
                    gleich("spaetestens", x);
                }
                None => gleich("datum", t.aufstellung),
            },
            "Jahresabschluss, Feststellung" => gleich("datum", t.feststellung),
            "Jahresabschluss, Offenlegung" => gleich("datum", t.offenlegung),
            _ => {
                gleich("aufstellung_regelfrist", t.aufstellung);
                gleich(
                    "aufstellung_spaetestens",
                    t.aufstellung_spaetestens.unwrap_or(t.aufstellung),
                );
                gleich("feststellung", t.feststellung);
                gleich("offenlegung", t.offenlegung);
            }
        }
        // The dates of HGB and GmbHG are not moved: a neutral flag, no text for the user.
        if let Some(k) = e.and_then(|e| s(e, "merkmal")) {
            let ok = k == "verschiebung_nicht_angewandt"
                && t.verschiebung_nicht_angewandt
                && e.and_then(|e| e["verschoben"].as_bool()) == Some(false)
                && e.and_then(|e| e["text_fuer_den_nutzer"].as_bool()) == Some(false);
            if !ok {
                diff.borrow_mut().push(format!("flag {k}"));
            }
        }
        if let Some(k) = e.and_then(|e| s(e, "kennzeichnung")) {
            let nicht = j
                .eintraege
                .iter()
                .find(|x| x["schluessel"] == "offenlegung")
                .is_some_and(|x| x["verschiebung"] == false);
            if k != "ohne Wochenendverschiebung gerechnet" || !nicht {
                diff.borrow_mut().push(format!("mark {k}"));
            }
        }
        let d = diff.into_inner();
        if d.is_empty() { Ok(()) } else { Err(d.join("; ")) }
    })())
}
