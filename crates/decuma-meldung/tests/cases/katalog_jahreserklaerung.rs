//! Runner of the Year-end 2 part of the ported catalog `jahresabschluss`: the schemes of the
//! Körperschaftsteuer and Gewerbesteuer (ja-steuer-013 to -032), the Umsatzsteuererklärung
//! (ja-ust-*), the Einnahmenüberschussrechnung (ja-euer-*) and the E-Bilanz (ja-ebilanz-*), against
//! the pure modules of decuma-erklaerung. Called first by katalog_jahresabschluss::fall; None for
//! every other id.

use chrono::NaiveDate;
use decuma_abschluss::afa::Linear;
use decuma_abschluss::steuern::{Finanzierungsentgelte, Saetze};
use decuma_abschluss::verzeichnis::Anlage;
use decuma_commands::Sprache;
use decuma_core::Betrag;
use decuma_erklaerung::ebilanz_teile::{
    Anlagenspiegel, Bvv, BvvEingabe, MUSS, Sofortart, WURZEL, abgleich, anlagen_zeilen, anlagenspiegel, bvv,
};
use decuma_erklaerung::ertragsteuer::{self as est, Beteiligung, Eingaben, GewEingaben, Regeln};
use decuma_erklaerung::ust;
use decuma_mandant::fristen::Zeitraum;
use decuma_meldung::formular::{self, Definition, Eingabe, Ergebnis, Zeile};
use decuma_regelwerk::Art;
use std::collections::BTreeMap;
use toml::Value;

use crate::regeln::Regeln as Alle;
use crate::ustva::{self, Gegeben};

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn b(v: &Value, k: &str) -> Option<Betrag> {
    s(v, k).and_then(|x| x.split(' ').next()?.parse().ok())
}

fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// The newest version of `abschluss <kennung>` that starts on or before the end of `jahr` and,
/// read from the file, has not ended before it.
pub(crate) fn abschluss(kennung: &str, jahr: i32) -> Option<Vec<serde_json::Value>> {
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31)?;
    let bis = |ab: NaiveDate| -> Option<NaiveDate> {
        crate::tabellen()
            .iter()
            .find(|t| {
                t.get("art").and_then(Value::as_str) == Some("abschluss")
                    && t.get("kennung").and_then(Value::as_str) == Some(kennung)
                    && t.get("gueltig_ab").map(|x| x.to_string()) == Some(ab.to_string())
            })?
            .get("gueltig_bis")
            .map(|x| x.to_string().parse().unwrap())
    };
    crate::inhalte()
        .iter()
        .filter(|v| v.0 == Art::Abschluss && v.1 == kennung && v.2 <= ende)
        .max_by_key(|v| v.2)
        .filter(|v| bis(v.2).is_none_or(|b| b >= ende))
        .map(|v| v.3.as_array().unwrap().clone())
}

/// The rules of the schemes of a year, None when the year has no version.
pub(crate) fn regeln(jahr: i32) -> Option<Regeln> {
    Regeln::aus(
        Saetze::aus(&abschluss("ertragsteuern", jahr)?)?,
        &abschluss("erklaerung", jahr)?,
    )
}

/// The person's answers as the kb's examples assume them: no loss carried forward, no carry-back
/// question.
fn kst_basis(g: &Value) -> Eingaben {
    let gb = g.get("gebucht").cloned().unwrap_or(Value::Table(Default::default()));
    let vz = g
        .get("vorauszahlungen")
        .cloned()
        .unwrap_or(Value::Table(Default::default()));
    Eingaben {
        jahresueberschuss: b(g, "jahresueberschuss").unwrap_or_default(),
        koerperschaftsteuer: b(&gb, "koerperschaftsteuer").unwrap_or_default(),
        solidaritaetszuschlag: b(&gb, "solidaritaetszuschlag").unwrap_or_default(),
        gewerbesteuer: b(&gb, "gewerbesteuer").unwrap_or_default(),
        bewirtung: b(&gb, "bewirtung").unwrap_or_default(),
        geschenke: b(&gb, "geschenke_ueber_50_euro").unwrap_or_default(),
        vorauszahlungen_kst: b(&vz, "koerperschaftsteuer").unwrap_or_default(),
        vorauszahlungen_soli: b(&vz, "solidaritaetszuschlag").unwrap_or_default(),
        verlustvortrag: Some(Betrag::ZERO),
        ..Default::default()
    }
}

fn gleich(diff: &mut Vec<String>, e: &Value, k: &str, ist: Betrag) {
    if b(e, k) != Some(ist) {
        diff.push(format!("{k}: engine {ist}, expected {:?}", s(e, k)));
    }
}

fn fall_von(id: &str) -> Value {
    let t = std::fs::read_to_string(crate::wurzel().join("tests/cases/katalog-jahresabschluss/steuern.toml")).unwrap();
    let d: toml::Table = toml::from_str(&t).unwrap();
    d["fall"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| s(f, "id") == Some(id))
        .unwrap()
        .clone()
}

fn holding(g: &Value, quote: Betrag) -> Beteiligung {
    Beteiligung {
        dividende: b(g, "dividende").unwrap_or_default(),
        quote_kalenderjahr: Some(quote),
        quote_erhebungszeitraum: Some(quote),
        kapitalertragsteuer: b(g, "einbehaltene_kapitalertragsteuer").unwrap_or_default(),
        solidaritaetszuschlag: b(g, "einbehaltener_solidaritaetszuschlag").unwrap_or_default(),
        bescheinigung: g.get("steuerbescheinigung").and_then(Value::as_bool) == Some(true),
        ..Default::default()
    }
}

fn steuer_fall(f: &Value) -> Result<(), String> {
    let id = s(f, "id").unwrap_or_default();
    let g = f.get("gegeben").ok_or("gegeben")?;
    let leer = Value::Table(Default::default());
    let e = f.get("erwartet").unwrap_or(&leer);
    let jahr = g.get("jahr").and_then(Value::as_integer).unwrap_or(2026) as i32;
    let offen = s(f, "erwartet_status") == Some("nicht_berechenbar") || f.get("erwartet_ablehnung").is_some();
    let Some(r) = regeln(jahr) else {
        // A year without the rule data of its scheme is refused for that Meldungsart.
        return if offen {
            Ok(())
        } else {
            Err(format!("no rule data for {jahr}"))
        };
    };
    let mut diff = vec![];
    match id {
        "ja-steuer-013" | "ja-steuer-014" | "ja-steuer-015" | "ja-steuer-053" => {
            let mut x = kst_basis(g);
            if id == "ja-steuer-053" {
                let d = &g["dividende"];
                x.beteiligungen = vec![Beteiligung {
                    dividende: b(d, "betrag").unwrap(),
                    ..holding(d, b(d, "beteiligung_zu_jahresbeginn_prozent").unwrap())
                }];
            } else if id != "ja-steuer-013" {
                let h = fall_von("ja-steuer-014");
                let hg = &h["gegeben"];
                x = kst_basis(&fall_von("ja-steuer-013")["gegeben"]);
                x.jahresueberschuss = b(hg, "jahresueberschuss").unwrap();
                let q = if id == "ja-steuer-015" {
                    Betrag::from(5)
                } else {
                    b(&hg["zusaetzlich"], "beteiligung_zu_jahresbeginn_prozent").unwrap()
                };
                x.beteiligungen = vec![holding(&hg["zusaetzlich"], q)];
            }
            let erg = est::koerperschaftsteuer(&x, &r);
            let st = erg
                .steuer
                .clone()
                .ok_or_else(|| format!("asked {:?}", erg.rueckfragen))?;
            let zeile = |k: &str| erg.zeilen.iter().find(|z| z.schluessel == k).and_then(|z| z.betrag);
            if let Some(v) = zeile("bewirtung").filter(|_| e.get("hinzurechnung_bewirtung").is_some()) {
                gleich(&mut diff, e, "hinzurechnung_bewirtung", v);
                gleich(&mut diff, e, "hinzurechnung_geschenke", zeile("geschenke").unwrap());
            }
            if e.get("kuerzung_dividende").is_some() {
                gleich(
                    &mut diff,
                    e,
                    "kuerzung_dividende",
                    -zeile("dividenden_8b_abs_1").unwrap(),
                );
                gleich(
                    &mut diff,
                    e,
                    "nicht_abziehbar_5_prozent",
                    zeile("nicht_abziehbar_8b_abs_5").unwrap(),
                );
            }
            gleich(&mut diff, e, "zu_versteuerndes_einkommen", erg.einkommen);
            gleich(&mut diff, e, "koerperschaftsteuer", st.koerperschaftsteuer);
            gleich(&mut diff, e, "solidaritaetszuschlag", st.solidaritaetszuschlag);
            if e.get("abschlusszahlung_koerperschaftsteuer").is_some() {
                gleich(&mut diff, e, "abschlusszahlung_koerperschaftsteuer", st.abschluss_kst);
                gleich(
                    &mut diff,
                    e,
                    "abschlusszahlung_solidaritaetszuschlag",
                    st.abschluss_soli,
                );
            }
        }
        // Without the quota at the beginning of the year: a Rückfrage, no tax.
        "ja-steuer-016" => {
            let x = Eingaben {
                beteiligungen: vec![Beteiligung {
                    dividende: b(g, "dividende").unwrap(),
                    ..Default::default()
                }],
                verlustvortrag: Some(Betrag::ZERO),
                ..Default::default()
            };
            let erg = est::koerperschaftsteuer(&x, &r);
            if erg.steuer.is_some() || !erg.rueckfragen.iter().any(|q| q.schluessel == "beteiligungsquote") {
                diff.push(format!("engine {:?}", erg.rueckfragen));
            }
        }
        // A trigger is flagged; the program adds nothing.
        "ja-steuer-017" => {
            let bu = &g["buchung"];
            let x = Eingaben {
                jahresueberschuss: Betrag::from(50000),
                vga_ausloeser: vec![s(bu, "beschreibung").unwrap_or_default().to_string()],
                verlustvortrag: Some(Betrag::ZERO),
                ..Default::default()
            };
            let erg = est::koerperschaftsteuer(&x, &r);
            let m = erg
                .markierungen
                .iter()
                .find(|m| m.schluessel == "verdeckte_gewinnausschuettung");
            let vga = erg
                .zeilen
                .iter()
                .find(|z| z.schluessel == "verdeckte_gewinnausschuettung");
            if m.is_none()
                || vga.and_then(|z| z.betrag) != Some(Betrag::ZERO)
                || erg.einkommen != Betrag::from(50000)
                || e["hinzurechnung_durch_das_programm"].as_bool() != Some(false)
            {
                diff.push(format!("engine {:?} {:?}", erg.markierungen, vga));
            }
        }
        "ja-steuer-018" | "ja-steuer-019" | "ja-steuer-020" | "ja-steuer-021" => {
            let basis = fall_von("ja-steuer-018");
            let bg = &basis["gegeben"];
            let q = match id {
                "ja-steuer-020" => b(g, "beteiligung_zu_beginn_des_erhebungszeitraums_prozent"),
                "ja-steuer-021" => Some(Betrag::from(12)),
                _ => None,
            };
            let quelle = if id == "ja-steuer-019" { g } else { bg };
            let x = GewEingaben {
                gewinn: b(g, "gewinn_aus_gewerbebetrieb")
                    .or(b(&fall_von("ja-steuer-020")["gegeben"], "gewinn_aus_gewerbebetrieb"))
                    .unwrap(),
                finanzierungsentgelte: Finanzierungsentgelte {
                    zinsen: b(quelle, "zinsen").unwrap(),
                    miete_beweglich: b(quelle, "leasing_beweglich").unwrap(),
                    miete_unbeweglich: b(quelle, "miete_unbeweglich").unwrap(),
                    ..Default::default()
                },
                beteiligungen: q
                    .map(|q| {
                        vec![Beteiligung {
                            dividende: Betrag::from(100000),
                            quote_kalenderjahr: Some(q),
                            quote_erhebungszeitraum: Some(q),
                            ..Default::default()
                        }]
                    })
                    .unwrap_or_default(),
                fehlbetrag: Some(Betrag::ZERO),
                hebesatz: b(quelle, "hebesatz_prozent"),
                vorauszahlungen: b(bg, "vorauszahlungen").unwrap(),
                ..Default::default()
            };
            let erg = est::gewerbesteuer(&x, &r);
            let st = erg.steuer.ok_or_else(|| format!("asked {:?}", erg.rueckfragen))?;
            if e.get("summe_finanzierungsanteile").is_some() {
                gleich(
                    &mut diff,
                    e,
                    "summe_finanzierungsanteile",
                    erg.summe_finanzierungsanteile,
                );
                gleich(&mut diff, e, "hinzurechnung", erg.hinzurechnung_8_nr_1);
            }
            if e.get("uebersteigender_betrag").is_some() {
                let u = erg.summe_finanzierungsanteile - r.saetze.hinzurechnung.freibetrag;
                gleich(&mut diff, e, "uebersteigender_betrag", u);
            }
            if e.get("hinzurechnung_8_nr_5").is_some() {
                gleich(&mut diff, e, "hinzurechnung_8_nr_5", erg.hinzurechnung_8_nr_5);
            }
            gleich(&mut diff, e, "gewerbeertrag", erg.gewerbeertrag);
            gleich(&mut diff, e, "steuermessbetrag", erg.steuermessbetrag);
            gleich(&mut diff, e, "gewerbesteuer", st);
            if e.get("abschlusszahlung").is_some() {
                gleich(&mut diff, e, "abschlusszahlung", erg.abschluss.unwrap());
            }
        }
        // Software and cloud fees: flagged with both results, nothing changes until stated.
        "ja-steuer-022" => {
            let x = GewEingaben {
                finanzierungsentgelte: Finanzierungsentgelte {
                    zinsen: b(g, "finanzierungsanteile_ohne_lizenzen").unwrap(),
                    ..Default::default()
                },
                rechte_fraglich: b(g, "software_und_cloud_entgelte").unwrap(),
                fehlbetrag: Some(Betrag::ZERO),
                hebesatz: Some(Betrag::from(400)),
                ..Default::default()
            };
            let erg = est::gewerbesteuer(&x, &r);
            let m = erg.markierungen.iter().find(|m| m.schluessel == "rechteueberlassung");
            let v: Vec<Betrag> = m.map(|m| m.varianten.iter().map(|v| v.1).collect()).unwrap_or_default();
            if v != [Betrag::new(250000, 2), Betrag::ZERO] || !erg.hinzurechnung_8_nr_1.is_zero() {
                diff.push(format!("engine {v:?} {}", erg.hinzurechnung_8_nr_1));
            }
        }
        "ja-steuer-023" | "ja-steuer-024" | "ja-steuer-025" | "ja-steuer-030" => {
            let x = Eingaben {
                jahresueberschuss: b(g, "gesamtbetrag_der_einkuenfte").unwrap(),
                verlustvortrag: b(g, "verlustvortrag_laut_feststellungsbescheid"),
                ..Default::default()
            };
            let erg = est::koerperschaftsteuer(&x, &r);
            let st = erg
                .steuer
                .clone()
                .ok_or_else(|| format!("asked {:?}", erg.rueckfragen))?;
            gleich(&mut diff, e, "verlustabzug", erg.verlustabzug);
            gleich(&mut diff, e, "einkommen", erg.einkommen);
            gleich(&mut diff, e, "koerperschaftsteuer", st.koerperschaftsteuer);
            gleich(&mut diff, e, "solidaritaetszuschlag", st.solidaritaetszuschlag);
            gleich(&mut diff, e, "verbleibender_verlustvortrag", erg.verlustvortrag);
        }
        "ja-steuer-026" => {
            let x = GewEingaben {
                gewinn: b(g, "massgebender_gewerbeertrag").unwrap(),
                fehlbetrag: b(g, "fehlbetrag_laut_feststellungsbescheid"),
                hebesatz: b(g, "hebesatz_prozent"),
                ..Default::default()
            };
            let erg = est::gewerbesteuer(&x, &r);
            gleich(&mut diff, e, "kuerzung", erg.kuerzung_gewerbeverlust);
            gleich(&mut diff, e, "gewerbeertrag", erg.gewerbeertrag);
            gleich(&mut diff, e, "steuermessbetrag", erg.steuermessbetrag);
            gleich(&mut diff, e, "gewerbesteuer", erg.steuer.unwrap_or_default());
            gleich(&mut diff, e, "verbleibender_fehlbetrag", erg.fehlbetrag);
        }
        // A loss year: carry-back without an application, waived only in full; the Gewerbeverlust
        // is only carried forward; both are kept apart.
        "ja-steuer-027" => {
            for verzicht in [false, true] {
                let x = Eingaben {
                    jahresueberschuss: b(g, "negativer_gesamtbetrag_der_einkuenfte").unwrap(),
                    verlustvortrag: Some(Betrag::ZERO),
                    gesamtbetrag_vorjahr: b(g, "gesamtbetrag_der_einkuenfte_2025"),
                    verzicht_ruecktrag: verzicht,
                    ..Default::default()
                };
                let erg = est::koerperschaftsteuer(&x, &r);
                let soll = if verzicht { &e["bei_verzicht"] } else { e };
                gleich(&mut diff, soll, "ruecktrag_nach_2025", erg.ruecktrag);
                gleich(
                    &mut diff,
                    soll,
                    "verlustvortrag_koerperschaftsteuer",
                    erg.verlustvortrag,
                );
            }
            let gew = est::gewerbesteuer(
                &GewEingaben {
                    gewinn: b(g, "gewerbeverlust_2026").unwrap(),
                    fehlbetrag: Some(Betrag::ZERO),
                    hebesatz: Some(Betrag::from(400)),
                    ..Default::default()
                },
                &r,
            );
            gleich(&mut diff, e, "vortragsfaehiger_gewerbeverlust", gew.fehlbetrag);
        }
        // Carry-back into both previous years: computed while both readings of the Höchstbetrag agree
        // (054), asked when they differ (055), and the answer between them is taken.
        "ja-steuer-054" | "ja-steuer-055" => {
            let mut x = Eingaben {
                jahresueberschuss: b(g, "negativer_gesamtbetrag_der_einkuenfte").unwrap(),
                verlustvortrag: Some(Betrag::ZERO),
                gesamtbetrag_vorjahr: b(g, &format!("gesamtbetrag_der_einkuenfte_{}", jahr - 1)),
                gesamtbetrag_vorvorjahr: b(g, &format!("gesamtbetrag_der_einkuenfte_{}", jahr - 2)),
                ..Default::default()
            };
            let erg = est::koerperschaftsteuer(&x, &r);
            if offen {
                let gefragt = erg
                    .rueckfragen
                    .iter()
                    .any(|q| q.schluessel == "verlustruecktrag_hoechstbetrag");
                let varianten = erg
                    .markierungen
                    .iter()
                    .find_map(|m| (m.schluessel == "verlustruecktrag_hoechstbetrag").then(|| m.varianten.clone()));
                if erg.steuer.is_some()
                    || !gefragt
                    || erg.ruecktrag != Betrag::from(800000)
                    || !erg.ruecktrag_vorvorjahr.is_zero()
                {
                    diff.push(format!(
                        "engine {:?} {} {}",
                        erg.rueckfragen, erg.ruecktrag, erg.ruecktrag_vorvorjahr
                    ));
                }
                // The catalog's two candidates (kandidaten, prose): 200.000 and 700.000; an answer
                // between them is taken, one outside is asked again.
                let soll = Some(vec![
                    ("hoechstbetrag_insgesamt", Betrag::from(200000)),
                    ("hoechstbetrag_je_jahr", Betrag::from(700000)),
                ]);
                if varianten != soll {
                    diff.push(format!("variants {varianten:?}"));
                }
                for (antwort, ok) in [(500000, true), (700001, false)] {
                    x.ruecktrag_vorvorjahr = Some(Betrag::from(antwort));
                    let a = est::koerperschaftsteuer(&x, &r);
                    if a.steuer.is_some() != ok || ok && a.verlustvortrag != Betrag::from(200000) {
                        diff.push(format!("answer {antwort}: {:?} {}", a.rueckfragen, a.verlustvortrag));
                    }
                }
            } else {
                gleich(&mut diff, e, &format!("ruecktrag_nach_{}", jahr - 1), erg.ruecktrag);
                gleich(
                    &mut diff,
                    e,
                    &format!("ruecktrag_nach_{}", jahr - 2),
                    erg.ruecktrag_vorvorjahr,
                );
                gleich(&mut diff, e, "verlustvortrag_koerperschaftsteuer", erg.verlustvortrag);
            }
        }
        // Without the assessment notice: asked, separately for both taxes.
        "ja-steuer-028" => {
            let k = est::koerperschaftsteuer(&Eingaben::default(), &r);
            let gw = est::gewerbesteuer(
                &GewEingaben {
                    hebesatz: Some(Betrag::from(400)),
                    ..Default::default()
                },
                &r,
            );
            if k.steuer.is_some()
                || !k.rueckfragen.iter().any(|q| q.schluessel == "verlustvortrag")
                || gw.steuer.is_some()
                || !gw.rueckfragen.iter().any(|q| q.schluessel == "fehlbetrag")
            {
                diff.push(format!("engine {:?} {:?}", k.rueckfragen, gw.rueckfragen));
            }
        }
        // §§ 8c, 8d KStG: flagged with both readings, never decided.
        "ja-steuer-029" => {
            let x = Eingaben {
                jahresueberschuss: b(g, "gesamtbetrag_der_einkuenfte").unwrap(),
                verlustvortrag: b(g, "verlustvortrag_laut_feststellungsbescheid"),
                anteilsuebertragung: true,
                ..Default::default()
            };
            let erg = est::koerperschaftsteuer(&x, &r);
            let v: Vec<Betrag> = erg
                .markierungen
                .iter()
                .find(|m| m.schluessel == "anteilsuebertragung")
                .map(|m| m.varianten.iter().map(|v| v.1).collect())
                .unwrap_or_default();
            if v != [Betrag::from(60000), Betrag::ZERO] {
                diff.push(format!("engine {v:?}"));
            }
        }
        "ja-steuer-031" => {
            let zuw = b(g, "zuwendungen_mit_bestaetigung").unwrap();
            let x = Eingaben {
                jahresueberschuss: b(g, "einkommen_vor_zuwendungen_und_verlustabzug").unwrap() - zuw,
                zuwendungen: zuw,
                umsaetze: b(g, "umsaetze").unwrap(),
                loehne: b(g, "loehne_und_gehaelter").unwrap(),
                verlustvortrag: Some(Betrag::ZERO),
                ..Default::default()
            };
            let erg = est::koerperschaftsteuer(&x, &r);
            gleich(
                &mut diff,
                e,
                "hoechstbetrag_20_prozent",
                erg.summe_der_einkuenfte * r.zuwendungen_prozent / Betrag::ONE_HUNDRED,
            );
            gleich(
                &mut diff,
                e,
                "hoechstbetrag_4_promille",
                (x.umsaetze + x.loehne) * r.zuwendungen_promille / Betrag::ONE_THOUSAND,
            );
            gleich(&mut diff, e, "abziehbar", erg.abziehbare_zuwendungen);
            gleich(&mut diff, e, "zuwendungsvortrag", erg.zuwendungsvortrag);
            gleich(&mut diff, e, "einkommen", erg.einkommen);
        }
        // An acquisition in the year: KSt by the fiction of § 8b Abs. 4 Satz 6, GewSt flagged.
        "ja-steuer-032" => {
            let d = b(&g["dividende"], "betrag").unwrap();
            let bt = Beteiligung {
                dividende: d,
                quote_kalenderjahr: b(&g["erwerb"], "anteil_prozent"),
                quote_erhebungszeitraum: Some(Betrag::ZERO),
                erwerb_im_jahr: true,
                ..Default::default()
            };
            let k = est::koerperschaftsteuer(
                &Eingaben {
                    jahresueberschuss: d,
                    beteiligungen: vec![bt.clone()],
                    verlustvortrag: Some(Betrag::ZERO),
                    ..Default::default()
                },
                &r,
            );
            let gw = est::gewerbesteuer(
                &GewEingaben {
                    gewinn: k.summe_der_einkuenfte,
                    beteiligungen: vec![bt],
                    fehlbetrag: Some(Betrag::ZERO),
                    hebesatz: Some(Betrag::from(400)),
                    ..Default::default()
                },
                &r,
            );
            let m = gw
                .markierungen
                .iter()
                .find(|m| m.schluessel == "beteiligungserwerb_im_jahr");
            if k.einkommen != d * Betrag::new(5, 2)
                || m.map(|m| m.varianten.iter().map(|v| v.1).collect::<Vec<_>>())
                    != Some(vec![Betrag::from(95000), Betrag::ZERO])
            {
                diff.push(format!("engine {} {m:?}", k.einkommen));
            }
        }
        _ => return Err("no runner".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The yearly form of 2026 from the build.
fn ust2a() -> Definition {
    let alle = crate::inhalte();
    let (_, k, ab, inhalt) = alle
        .iter()
        .find(|v| v.0 == Art::Formulardefinition && v.1 == "ust2a")
        .expect("ust2a");
    let mut d = Definition::aus_eintraegen(k, *ab, inhalt.as_array().unwrap()).unwrap();
    // As the Command reads it: the rounding of the Voranmeldung (Definition::rundung_von).
    let (_, k, ab, inhalt) = alle
        .iter()
        .find(|v| v.0 == Art::Formulardefinition && v.1 == "ustva")
        .expect("ustva");
    d.rundung_von(&Definition::aus_eintraegen(k, *ab, inhalt.as_array().unwrap()).unwrap());
    d
}

fn jahr26() -> Zeitraum {
    Zeitraum {
        von: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        bis: NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
    }
}

/// A Gegeben of the Voranmeldung test kit: lines (key, netto, typed tax, day).
fn gegeben(buchungen: &[(&str, Betrag, Option<Betrag>, String)], ist: bool, svz: Option<Betrag>) -> Gegeben {
    let b: Vec<serde_json::Value> = buchungen
        .iter()
        .map(|(k, n, st, t)| {
            let mut x = serde_json::json!({ "schluessel": k, "netto": n.to_string(), "tag": t });
            if let Some(st) = st {
                x["steuer"] = st.to_string().into();
            }
            x
        })
        .collect();
    serde_json::from_value(serde_json::json!({
        "zeitraum": "2026-12",
        "besteuerungsart": if ist { "ist" } else { "soll" },
        "sondervorauszahlung": svz.map(|x| x.to_string()),
        "buchung": b,
    }))
    .unwrap()
}

fn zeilen(r: &Alle, g: &Gegeben, z: &Zeitraum) -> Vec<Zeile> {
    let bu = ustva::buchen(r, g).expect("buchen");
    ustva::lesen(r, g, z, &bu)
}

/// The yearly form over the lines of `g` with Vorauszahlungssoll (or tax assessed so far).
fn jahr_rechnen(r: &Alle, d: &Definition, g: &Gegeben, soll: Betrag, berichtigt: bool) -> Ergebnis {
    let z = jahr26();
    let zl = zeilen(r, g, &z);
    formular::berechnen(
        d,
        &Eingabe {
            von: z.von,
            bis: z.bis,
            zeilen: &zl,
            datum_wechsel: None,
            berichtigt,
            sondervorauszahlung: None,
            sprache: Sprache::De,
            eingaben: BTreeMap::from([
                (
                    "133".to_string(),
                    ust::kz133(g.besteuerungsart.as_deref() == Some("ist")),
                ),
                ("z125".to_string(), soll),
            ]),
        },
    )
}

/// The lines of one month of the Muster GmbH from its Voranmeldung values (ja-ust-001).
fn monat_buchungen(m: &Value) -> Vec<(&'static str, Betrag, Option<Betrag>, String)> {
    let tag = format!("{}-15", s(m, "monat").unwrap());
    let mut out = vec![("UST_19", b(m, "kz81").unwrap(), None, tag.clone())];
    for (k, f) in [("NSTB_EU_B2B", "kz21"), ("RC_EU_19", "kz46")] {
        let n = b(m, f).unwrap();
        if !n.is_zero() {
            out.push((k, n, None, tag.clone()));
        }
    }
    let vst = b(m, "kz66").unwrap();
    out.push(("VST_19", (vst / Betrag::new(19, 2)).round_dp(2), Some(vst), tag));
    out
}

fn muster_monate() -> Vec<Value> {
    arr(
        &fall_von_datei("umsatzsteuererklaerung", "ja-ust-001")["gegeben"],
        "voranmeldungen",
    )
    .to_vec()
}

fn fall_von_datei(datei: &str, id: &str) -> Value {
    let t = std::fs::read_to_string(crate::wurzel().join(format!("tests/cases/katalog-jahresabschluss/{datei}.toml")))
        .unwrap();
    let d: toml::Table = toml::from_str(&t).unwrap();
    d["fall"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| s(f, "id") == Some(id))
        .unwrap()
        .clone()
}

/// The lines of the year of ja-ust-002 (one Buchung per yearly value).
fn jahr_buchungen(g: &Value) -> Vec<(&'static str, Betrag, Option<Betrag>, String)> {
    let j = &g["jahreswerte"];
    let t = "2026-06-15".to_string();
    let vst = b(j, "vorsteuer_rechnungen").unwrap();
    vec![
        ("UST_19", b(j, "umsaetze_19_prozent").unwrap(), None, t.clone()),
        ("RC_EU_19", b(j, "leistungen_13b_abs_1").unwrap(), None, t.clone()),
        (
            "NSTB_EU_B2B",
            b(j, "nicht_steuerbare_leistungen_eu").unwrap(),
            None,
            t.clone(),
        ),
        ("VST_19", (vst / Betrag::new(19, 2)).round_dp(2), Some(vst), t),
    ]
}

fn wert(e: &Ergebnis, k: &str) -> Betrag {
    e.wert(k).map_or(Betrag::ZERO, |w| w.gemeldet)
}

/// Compares the expected lines `{ zeile, kz?, bemessungsgrundlage?, steuer?, wert? }` of the form.
fn zeilen_pruefen(d: &Definition, e: &Ergebnis, soll: &[Value], diff: &mut Vec<String>) {
    for z in soll {
        let n = z.get("zeile").and_then(Value::as_integer).unwrap() as u32;
        let im = |pred: &dyn Fn(&formular::Feld) -> bool| {
            d.felder
                .iter()
                .find(|f| f.zeile == n && pred(f))
                .map(|f| wert(e, &f.schluessel))
        };
        for (k, ist) in [
            ("bemessungsgrundlage", im(&|f| f.art == "bemessungsgrundlage")),
            ("steuer", im(&|f| f.art != "bemessungsgrundlage" && f.einheit == "cent")),
            ("wert", im(&|f| f.art == "angabe")),
        ] {
            if let Some(x) = b(z, k)
                && ist != Some(x)
            {
                diff.push(format!("Zeile {n} {k}: engine {ist:?}, expected {x}"));
            }
        }
    }
}

fn ust_fall(r: &Alle, f: &Value) -> Result<(), String> {
    let id = s(f, "id").unwrap_or_default();
    let g = f.get("gegeben").ok_or("gegeben")?;
    let leer = Value::Table(Default::default());
    let e = f.get("erwartet").unwrap_or(&leer);
    let d = ust2a();
    let mut diff = vec![];
    let basis = fall_von_datei("umsatzsteuererklaerung", "ja-ust-002");
    let jahr002 = |extra: Option<(&'static str, Betrag)>, soll: Betrag, berichtigt: bool| {
        let mut bu = jahr_buchungen(&basis["gegeben"]);
        if let Some((k, n)) = extra {
            bu.push((k, n, None, "2026-06-20".into()));
        }
        jahr_rechnen(r, &d, &gegeben(&bu, false, None), soll, berichtigt)
    };
    match id {
        "ja-ust-001" => {
            let mut alle = vec![];
            let kz83 = arr(e, "kz83");
            for (i, m) in arr(g, "voranmeldungen").iter().enumerate() {
                let bu = monat_buchungen(m);
                let gg = gegeben(&bu, false, None);
                let z = ustva::zeitraum(s(m, "monat").unwrap())?;
                let erg = ustva::rechnen(r, &gg, &z, &zeilen(r, &gg, &z));
                for (feld, kz) in [("47", "kz47"), ("67", "kz67"), ("66", "kz66")] {
                    if Some(wert(&erg, feld)) != b(m, kz) {
                        diff.push(format!(
                            "{} {feld}: engine {}",
                            s(m, "monat").unwrap(),
                            wert(&erg, feld)
                        ));
                    }
                }
                let soll: Betrag = kz83[i].as_str().unwrap().parse().unwrap();
                if wert(&erg, "83") != soll {
                    diff.push(format!(
                        "{} 83: engine {}, expected {soll}",
                        s(m, "monat").unwrap(),
                        wert(&erg, "83")
                    ));
                }
                alle.extend(bu);
            }
            let j = jahr_rechnen(r, &d, &gegeben(&alle, false, None), Betrag::ZERO, false);
            let jw = &e["jahr"];
            for (k, feld) in [
                ("kz81", "177"),
                ("steuer_zeile_13", "z24.steuer"),
                ("kz21", "721"),
                ("kz46", "846"),
                ("kz47", "847"),
                ("kz66", "320"),
                ("kz67", "467"),
                ("kz83", "816"),
            ] {
                gleich(&mut diff, jw, k, wert(&j, feld));
            }
        }
        "ja-ust-002" => {
            let soll = b(g, "voranmeldungen_kz83_summe").unwrap();
            let j = jahr002(None, soll, false);
            zeilen_pruefen(&d, &j, arr(e, "zeilen"), &mut diff);
            if j.pruefungen.iter().any(|p| !p.ok) {
                diff.push(format!("checks {:?}", j.pruefungen));
            }
        }
        "ja-ust-003" => {
            let soll = ust::vorauszahlungssoll([b(g, "angemeldet_kz83_januar_bis_dezember").unwrap()], Betrag::ZERO);
            let j = jahr002(None, soll, false);
            gleich(&mut diff, e, "zeile_125_vorauszahlungssoll", soll);
            gleich(&mut diff, e, "zeile_126", wert(&j, "820"));
            gleich(
                &mut diff,
                e,
                "restschuld_in_der_bilanz",
                soll - b(g, "gezahlt_bis_2026_12_31").unwrap(),
            );
        }
        "ja-ust-004" => {
            let a = &g["angemeldet"];
            let soll = ust::vorauszahlungssoll(
                [
                    b(a, "januar_bis_august_und_oktober_bis_dezember").unwrap(),
                    b(a, "september_erstmalig").unwrap(),
                ],
                Betrag::ZERO,
            );
            let j = jahr002(None, soll, false);
            gleich(&mut diff, e, "zeile_124", wert(&j, "816"));
            gleich(&mut diff, e, "zeile_125_vorauszahlungssoll", soll);
            gleich(&mut diff, e, "zeile_126", wert(&j, "820"));
        }
        "ja-ust-005" | "ja-ust-009" => {
            let x = g.get("zusaetzlich").or(g.get("berichtigung")).ok_or("extra")?;
            let berichtigt = id == "ja-ust-009";
            let soll = if berichtigt {
                b(&g["erstmalige_erklaerung"], "zeile_124").unwrap()
            } else {
                Betrag::new(3541600, 2)
            };
            let j = jahr002(
                Some(("UST_19", b(x, "ausgangsrechnung_juni_netto").unwrap())),
                soll,
                berichtigt,
            );
            let z24 = &e["zeile_24"];
            gleich(&mut diff, z24, "bemessungsgrundlage", wert(&j, "177"));
            gleich(&mut diff, z24, "steuer", wert(&j, "z24.steuer"));
            gleich(&mut diff, e, "zeile_124", wert(&j, "816"));
            gleich(
                &mut diff,
                e,
                if berichtigt {
                    "zeile_125"
                } else {
                    "zeile_125_vorauszahlungssoll"
                },
                wert(&j, "z125"),
            );
            gleich(&mut diff, e, "zeile_126", wert(&j, "820"));
            let eingang = s(g, "eingang_der_erklaerung").and_then(|t| t.parse().ok());
            let faellig = ust::faellig(
                eingang.unwrap_or_default(),
                berichtigt,
                Some((&r.kalender, decuma_mandant::fristen::Land::Nw)),
            );
            if berichtigt {
                gleich(&mut diff, e, "zeile_3_kz110", wert(&j, "110"));
                if faellig.is_some() || s(&e["faelligkeit_des_mehrbetrags"], "status") != Some("nicht_berechenbar") {
                    diff.push(format!("due date {faellig:?}"));
                }
            } else if faellig.map(|x| x.to_string()).as_deref() != s(e, "faellig") {
                diff.push(format!("faellig: engine {faellig:?}"));
            }
        }
        "ja-ust-006" => {
            let m = muster_monate();
            let dez = m.iter().find(|m| s(m, "monat") == Some("2026-12")).unwrap();
            let svz = b(g, "sondervorauszahlung_angemeldet").unwrap();
            let gg = gegeben(&monat_buchungen(dez), false, Some(b(&g["dezember"], "kz39").unwrap()));
            let z = ustva::zeitraum("2026-12")?;
            let erg = ustva::rechnen(r, &gg, &z, &zeilen(r, &gg, &z));
            gleich(&mut diff, e, "dezember_kz83", wert(&erg, "83"));
            let soll = ust::vorauszahlungssoll([b(g, "kz83_januar_bis_november").unwrap(), wert(&erg, "83")], svz);
            gleich(&mut diff, e, "zeile_125_vorauszahlungssoll", soll);
            let eigene = d
                .felder
                .iter()
                .any(|f| f.quelle_wert.as_deref() == Some("sondervorauszahlung"));
            if e["eigene_zeile_fuer_die_sondervorauszahlung"].as_bool() != Some(eigene) {
                diff.push("own line".into());
            }
        }
        "ja-ust-007" | "ja-ust-008" => {
            // The year from the twelve months, each transmitted as computed.
            let mut alle = vec![];
            let mut monate = vec![];
            let mut kz21 = BTreeMap::new();
            for m in muster_monate() {
                let bu = monat_buchungen(&m);
                let gg = gegeben(&bu, false, None);
                let z = ustva::zeitraum(s(&m, "monat").unwrap())?;
                let erg = ustva::rechnen(r, &gg, &z, &zeilen(r, &gg, &z));
                let werte: BTreeMap<String, Betrag> = erg
                    .werte
                    .iter()
                    .map(|w| (w.feld.schluessel.clone(), w.gemeldet))
                    .collect();
                kz21.insert(s(&m, "monat").unwrap().to_string(), werte["21"]);
                monate.push(ust::Monat {
                    zeitraum: s(&m, "monat").unwrap().into(),
                    buecher: werte.clone(),
                    gemeldet: Some(werte),
                    exakt: ust::exakt(&erg),
                });
                alle.extend(bu);
            }
            let soll: Betrag = monate.iter().map(|m| m.gemeldet.as_ref().unwrap()["83"]).sum();
            let j = jahr_rechnen(r, &d, &gegeben(&alle, false, None), soll, false);
            let a = ust::abstimmung(&d, &j, &monate);
            let zm: BTreeMap<u32, Betrag> = arr(g, "zusammenfassende_meldungen")
                .iter()
                .map(|x| (s(x, "quartal").unwrap()[6..].parse().unwrap(), b(x, "betrag").unwrap()))
                .collect();
            let zmd = ust::zm_abstimmung(2026, &kz21, &zm);
            if id == "ja-ust-008" {
                let ok = zmd.len() == 1
                    && zmd[0].zeitraum == "2026-Q4"
                    && zmd[0].differenz == Betrag::from(2000)
                    && b(g, "kz721") == Some(wert(&j, "721"));
                return if ok { Ok(()) } else { Err(format!("engine {zmd:?}")) };
            }
            let k = basis_konten(&f["gegeben"]["konten"]);
            if !a.differenzen.is_empty() || a.paare.iter().any(|(_, x, y)| x != y) || !zmd.is_empty() {
                diff.push(format!(
                    "engine {:?} {zmd:?}",
                    a.paare.iter().filter(|(_, x, y)| x != y).collect::<Vec<_>>()
                ));
            }
            if ust::konten_probe(2026, wert(&j, "816"), k.0).is_some() || wert(&j, "721") != k.1 {
                diff.push(format!("Konten {k:?}"));
            }
        }
        "ja-ust-010" => {
            for z in arr(e, "zuordnung") {
                // The kb's names: § 14c is the key UST_14C; RC_AUSLAND is split by rate in the product.
                let key = match s(z, "schluessel").unwrap() {
                    "§ 14c UStG" => "UST_14C".to_string(),
                    k if r.regel(k).is_none() && r.regel(&format!("{k}_19")).is_some() => format!("{k}_19"),
                    k => k.to_string(),
                };
                let key = key.as_str();
                let kz = s(z, "kz").unwrap().split(", ").next().unwrap();
                if r.regel(key).is_none() {
                    // No such key in the rule data: the Kennzahl stands as unsupported with its reason.
                    if !d.nicht_unterstuetzt().iter().any(|k| k.kennzahl == kz) {
                        diff.push(format!("{key}: no key and Kz {kz} not named"));
                    }
                    continue;
                }
                let traegt = |kennzahl: &str, zeile: Option<i64>| {
                    d.felder.iter().any(|f| {
                        f.kennzahl.as_deref() == Some(kennzahl)
                            && zeile.is_none_or(|n| f.zeile as i64 == n)
                            && f.auswahl.iter().any(|a| a.schluessel.iter().any(|k| k == key))
                    })
                };
                if !traegt(kz, z.get("zeile").and_then(Value::as_integer)) {
                    diff.push(format!("{key} -> Kz {kz}"));
                }
                if let Some(vk) = s(z, "vorsteuer_kz")
                    && !traegt(vk, None)
                {
                    diff.push(format!("{key} -> Vorsteuer Kz {vk}"));
                }
                let va = s(z, "voranmeldung").unwrap().split([',', ' ']).next().unwrap();
                if !r.def.felder.iter().any(|f| {
                    f.kennzahl.as_deref() == Some(va) && f.auswahl.iter().any(|a| a.schluessel.iter().any(|k| k == key))
                }) {
                    diff.push(format!("{key} -> Voranmeldung Kz {va}"));
                }
            }
            let gefragt: Vec<&String> = d
                .pruefungen
                .iter()
                .filter(|p| p.code == "rueckfrage")
                .flat_map(|p| &p.steuerschluessel)
                .collect();
            for z in arr(e, "rueckfrage_noetig") {
                if !gefragt.iter().any(|k| Some(k.as_str()) == s(z, "schluessel")) {
                    diff.push(format!("no Rückfrage for {:?}", s(z, "schluessel")));
                }
            }
        }
        "ja-ust-011" => {
            for (u, soll) in arr(g, "unternehmen").iter().zip(arr(e, "ergebnis")) {
                let ist = s(u, "besteuerungsart") == Some("vereinnahmte Entgelte");
                let j = jahr_rechnen(
                    r,
                    &d,
                    &gegeben(&[], ist, None),
                    b(u, "vorauszahlungssoll").unwrap(),
                    false,
                );
                gleich(&mut diff, soll, "kz133", wert(&j, "133"));
                gleich(&mut diff, soll, "kz816", wert(&j, "816"));
                gleich(&mut diff, soll, "kz820", wert(&j, "820"));
            }
            let pflicht: Vec<&String> = d
                .pruefungen
                .iter()
                .filter(|p| p.code == "pflicht")
                .flat_map(|p| &p.felder)
                .collect();
            if !["816", "820", "133"].iter().all(|k| pflicht.iter().any(|p| p == k)) {
                diff.push("pflicht".into());
            }
        }
        "ja-ust-012" => {
            let n = b(g, "summe_der_entgelte_19_prozent").unwrap();
            for (v, bmg, basis) in [
                ("variante_summe_centgenau_abgeschnitten", "abschneiden", "exakte_summe"),
                (
                    "variante_summe_centgenau_kaufmaennisch",
                    "kaufmaennisch",
                    "exakte_summe",
                ),
                (
                    "variante_volle_euro_basis_abgeschnitten",
                    "abschneiden",
                    "gerundete_bmg",
                ),
                (
                    "variante_volle_euro_basis_kaufmaennisch",
                    "kaufmaennisch",
                    "gerundete_bmg",
                ),
            ] {
                let mut dv = d.clone();
                for p in dv.parameter.iter_mut() {
                    if p.schluessel == "bemessungsgrundlage" {
                        p.wert = bmg.into();
                    }
                    if p.schluessel == "steuer_basis" {
                        p.wert = basis.into();
                    }
                }
                let j = jahr_rechnen(
                    r,
                    &dv,
                    &gegeben(&[("UST_19", n, None, "2026-05-05".into())], false, None),
                    Betrag::ZERO,
                    false,
                );
                gleich(&mut diff, &e[v], "kz177_bemessungsgrundlage", wert(&j, "177"));
                gleich(&mut diff, &e[v], "steuer", wert(&j, "z24.steuer"));
            }
            // The shipped setting is the product default of the catalog (that of the Voranmeldung).
            let j = jahr_rechnen(
                r,
                &d,
                &gegeben(&[("UST_19", n, None, "2026-05-05".into())], false, None),
                Betrag::ZERO,
                false,
            );
            let v = "variante_summe_centgenau_abgeschnitten";
            gleich(&mut diff, &e[v], "kz177_bemessungsgrundlage", wert(&j, "177"));
            gleich(&mut diff, &e[v], "steuer", wert(&j, "z24.steuer"));
        }
        // A doubtful receivable written down without a key changes no line of the form.
        "ja-ust-013" => {
            let a = jahr002(None, Betrag::ZERO, false);
            let mut bu = jahr_buchungen(&basis["gegeben"]);
            bu.push(("VST_KEINE", Betrag::from(1000), None, "2026-12-31".into()));
            let x = jahr_rechnen(r, &d, &gegeben(&bu, false, None), Betrag::ZERO, false);
            gleich(&mut diff, e, "aenderung_kz177", wert(&x, "177") - wert(&a, "177"));
            gleich(&mut diff, e, "aenderung_steuer", wert(&x, "816") - wert(&a, "816"));
        }
        // § 15a: no field derives it from keys; the form names its lines as not offered.
        "ja-ust-014" => {
            let nicht: Vec<&str> = d.nicht_unterstuetzt().iter().map(|k| k.kennzahl.as_str()).collect();
            if !(nicht.contains(&"357") && nicht.contains(&"359")) {
                diff.push(format!("not named: {nicht:?}"));
            }
        }
        // The return 2025 filed elsewhere: Abschnitt K by the lines of the form 2025 (the kb's
        // Rechenweg), stored by Kennzahl. The form 2026 carries the same Kennzahlen on other lines,
        // so values keyed by line are refused (befehle::extern_werte_pruefen).
        "ja-ust-015" => {
            let z111 = b(g, "zwischensumme_steuer_zeile_108").unwrap() - b(g, "vorsteuer_zeile_109").unwrap();
            let z118 = z111;
            let z120 = z118 - b(g, "vorauszahlungssoll_zeile_119").unwrap();
            let mut werte = std::collections::BTreeMap::new();
            for z in arr(e, "zeilen") {
                let (zeile, soll) = (z["zeile"].as_integer().unwrap(), b(z, "wert").unwrap());
                let ist = match zeile {
                    111 => z111,
                    118 => z118,
                    120 => z120,
                    n => return Err(format!("line {n}")),
                };
                if ist != soll {
                    diff.push(format!("line {zeile}: {ist}"));
                }
                if let Some(kz) = s(z, "kennzahl") {
                    if d.felder
                        .iter()
                        .any(|f| f.kennzahl.as_deref() == Some(kz) && f.zeile as i64 == zeile)
                    {
                        diff.push(format!(
                            "Kz {kz} on line {zeile} in 2026 too: the case does not tell the forms apart"
                        ));
                    }
                    werte.insert(kz.to_string(), ist.to_string());
                }
            }
            if decuma_erklaerung::befehle::extern_werte_pruefen(&werte).is_err() {
                diff.push(format!("by Kennzahl refused: {werte:?}"));
            }
            let zeilen = std::collections::BTreeMap::from([("z118".to_string(), z118.to_string())]);
            if decuma_erklaerung::befehle::extern_werte_pruefen(&zeilen).is_ok() {
                diff.push("by line accepted".into());
            }
        }
        // The monthly car Wertabgabe of an Einzelunternehmer (key UST_19_WERTABGABE on 4645, no key on
        // 4639): Kennzahl 81 of each Voranmeldung with the sales, in the year Zeile 26 / Kz 179 apart from
        // Zeile 24. Its counterpart est-kfz-018 of the Einkommensteuer catalog (the car part alone) is
        // checked here too, with the same engine.
        "ja-ust-016" => {
            let est = std::fs::read_to_string(crate::wurzel().join("tests/cases/katalog/einkommensteuer/kfz.toml"))
                .map_err(|x| x.to_string())?;
            let est: toml::Table = toml::from_str(&est).map_err(|x| x.to_string())?;
            let est = est["fall"]
                .as_array()
                .and_then(|a| a.iter().find(|f| s(f, "id") == Some("est-kfz-018")))
                .ok_or("est-kfz-018")?;
            for (fid, g, e) in [(id, g, e), ("est-kfz-018", &est["gegeben"], &est["erwartet"])] {
                // Only a keyed line reaches a Meldung; 4639 carries none, so 177 and 179 below hold
                // without its 80 Euro.
                let monat = |m: u32| -> Vec<(&'static str, Betrag, Option<Betrag>, String)> {
                    arr(g, "buchungen_je_monat")
                        .iter()
                        .filter_map(|x| {
                            let k = match (s(x, "schluessel"), s(x, "konto")) {
                                (Some("UST_19"), _) => "UST_19",
                                (Some(w), _) if w.starts_with("Wertabgabe") => "UST_19_WERTABGABE",
                                (None, Some("4645")) => "UST_19_WERTABGABE",
                                _ => return None,
                            };
                            Some((k, b(x, "betrag")?, b(x, "steuer"), format!("2026-{m:02}-15")))
                        })
                        .collect()
                };
                let vm = e.get("voranmeldung_je_monat").ok_or("voranmeldung_je_monat")?;
                let n = g["gebuchte_monate"].as_integer().ok_or("gebuchte_monate")? as u32;
                let mut alle = vec![];
                let mut summe = Betrag::ZERO;
                for m in 1..=n {
                    let bu = monat(m);
                    let gg = gegeben(&bu, false, None);
                    let z = ustva::zeitraum(&format!("2026-{m:02}"))?;
                    let erg = ustva::rechnen(r, &gg, &z, &zeilen(r, &gg, &z));
                    for (k, feld) in [("kz81", "81"), ("steuer_kz81", "z13.steuer"), ("kz83", "83")] {
                        if vm.get(k).is_some() && b(vm, k) != Some(wert(&erg, feld)) {
                            diff.push(format!("{fid} {m}: {feld} engine {}", wert(&erg, feld)));
                        }
                    }
                    summe += wert(&erg, "83");
                    alle.extend(bu);
                }
                if e.get("voranmeldungen_kz83_summe").is_some() {
                    gleich(&mut diff, e, "voranmeldungen_kz83_summe", summe);
                }
                let j = jahr_rechnen(r, &d, &gegeben(&alle, false, None), summe, false);
                zeilen_pruefen(&d, &j, arr(e, "zeilen"), &mut diff);
                let je = e.get("jahreserklaerung").unwrap_or(&leer);
                if e.get("jahreserklaerung").is_some() {
                    gleich(&mut diff, je, "zeile_26_kz179", wert(&j, "179"));
                    gleich(&mut diff, je, "steuer_zeile_26", wert(&j, "z26.steuer.179"));
                }
                // Empty: Zeile 25 / Kz 178, Zeile 32 / Kz 159; Zeile 24 holds the sales alone.
                for kz in ["178", "159"] {
                    if !wert(&j, kz).is_zero() {
                        diff.push(format!("{fid}: Kz {kz} engine {}", wert(&j, kz)));
                    }
                }
                if e.get("jahreserklaerung").is_some() && !wert(&j, "177").is_zero() {
                    diff.push(format!("{fid}: Kz 177 from the use {}", wert(&j, "177")));
                }
            }
        }
        _ => return Err("no runner".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// (signed sum of the tax Konten, Konto 4336) of ja-ust-007: Umsatzsteuer on the Haben side minus
/// Vorsteuer.
fn basis_konten(k: &Value) -> (Betrag, Betrag) {
    let x = |n: &str| b(k, n).unwrap_or_default();
    (x("3806") + x("3837") - x("1406") - x("1407"), x("4336"))
}

fn tag(v: &Value, k: &str) -> Option<NaiveDate> {
    s(v, k).and_then(|x| x.parse().ok())
}

/// The line of an expense of the freelancer by its description (rule data map Konten in the product).
fn ausgabenzeile(t: &str) -> u32 {
    let t = t.to_lowercase();
    if t.contains("miete") {
        40
    } else if t.contains("telefon") {
        44
    } else if t.contains("fortbildung") {
        46
    } else {
        52
    }
}

/// A payment to the Finanzamt for a Voranmeldung `2026-Q4`: line 59, recurring, statutory due date
/// the 10th after the quarter.
fn zahlung_fa(z: &Value) -> decuma_erklaerung::euer::Posten {
    use decuma_erklaerung::euer::{Posten, Wiederkehrend};
    let va = s(z, "voranmeldung").unwrap();
    let jahr: i32 = va[..4].parse().unwrap();
    let q: u32 = va[6..].parse().unwrap();
    let faellig = tag(z, "gesetzlich_faellig").unwrap_or_else(|| {
        let (j, m) = if q == 4 { (jahr + 1, 1) } else { (jahr, 3 * q + 1) };
        NaiveDate::from_ymd_opt(j, m, 10).unwrap()
    });
    Posten {
        zeile: 59,
        betrag: b(z, "betrag").unwrap(),
        steuer: Betrag::ZERO,
        steuerzeile: None,
        gezahlt: tag(z, "gezahlt").unwrap(),
        wiederkehrend: Some(Wiederkehrend { faellig, jahr }),
    }
}

/// The lines of the Anlage EÜR 2026 from the rule data.
fn f26() -> decuma_erklaerung::euer::Formular {
    decuma_erklaerung::euer::Formular::aus(&abschluss("euer", 2026).unwrap()).unwrap()
}

/// The freelancer of ja-euer-001 as payments, the Anlage AVEÜR and the GWG.
fn freiberuflerin(g: &Value, q4: Option<&Value>) -> decuma_erklaerung::euer::Ergebnis {
    use decuma_erklaerung::euer::{self as eu, Anlagegut, Posten};
    let mut p = vec![];
    for (i, v) in arr(g, "vereinnahmt").iter().enumerate() {
        p.push(Posten {
            zeile: 15,
            betrag: b(v, "netto").unwrap(),
            steuer: b(v, "umsatzsteuer").unwrap(),
            steuerzeile: Some(17),
            gezahlt: NaiveDate::from_ymd_opt(2026, 3 * i as u32 + 2, 15).unwrap(),
            wiederkehrend: None,
        });
    }
    let mut weitere = vec![(8, Betrag::from(3))];
    let mut anlagen = vec![];
    for a in arr(g, "ausgaben_bezahlt") {
        let t = s(a, "beschreibung").unwrap();
        let (n, v) = (b(a, "netto").unwrap(), b(a, "vorsteuer").unwrap());
        let zeile = if t.contains("geringwertig") {
            37
        } else if t.contains("Notebook") {
            anlagen.push(Anlagegut {
                linear: Linear {
                    anschaffungskosten: n,
                    lieferung: NaiveDate::from_ymd_opt(2026, 4, 1).unwrap(),
                    jahre: 3,
                    voll_im_ersten_jahr: false,
                },
                gruppe: None,
                beweglich: true,
                reductions: vec![],
            });
            0
        } else {
            ausgabenzeile(t)
        };
        let gezahlt = NaiveDate::from_ymd_opt(2026, 4, 1).unwrap();
        if zeile != 0 {
            p.push(Posten {
                zeile,
                betrag: n,
                steuer: v,
                steuerzeile: Some(58),
                gezahlt,
                wiederkehrend: None,
            });
        } else {
            p.push(Posten {
                zeile: 58,
                betrag: v,
                steuer: Betrag::ZERO,
                steuerzeile: None,
                gezahlt,
                wiederkehrend: None,
            });
        }
    }
    for z in arr(g, "zahlungen_an_das_finanzamt") {
        match q4 {
            Some(x) if s(z, "voranmeldung") == Some("2026-Q4") => p.push(zahlung_fa(x)),
            _ => p.push(zahlung_fa(z)),
        }
    }
    let av = eu::aveuer(2026, &anlagen, decuma_buchhaltung::anlage::Rundung::Kaufmaennisch);
    weitere.push((34, av.zeile_63));
    eu::berechnen(2026, &f26(), &p, &weitere)
}

fn euer_fall(f: &Value) -> Result<(), String> {
    use decuma_erklaerung::euer::{self as eu, Anlagegut, Posten, Wiederkehrend};
    let id = s(f, "id").unwrap_or_default();
    let g = f.get("gegeben").ok_or("gegeben")?;
    let leer = Value::Table(Default::default());
    let e = f.get("erwartet").unwrap_or(&leer);
    let mut diff = vec![];
    let zeile = |erg: &eu::Ergebnis, z: u32| erg.zeilen.get(&z).copied();
    let z0 = |erg: &eu::Ergebnis, z: u32| zeile(erg, z).unwrap_or_default();
    let basis = fall_von_datei("euer", "ja-euer-001");
    // An expected line "leer" is absent, never 0,00.
    let leer_oder = |diff: &mut Vec<String>, erg: &eu::Ergebnis, k: &str, z: u32| {
        let soll = s(e, k).unwrap();
        let ok = if soll == "leer" {
            zeile(erg, z).is_none()
        } else {
            Some(z0(erg, z)) == soll.parse().ok()
        };
        if !ok {
            diff.push(format!("{k}: engine {:?}", zeile(erg, z)));
        }
    };
    let einzel = |zeile: u32, betrag: Betrag, steuer: Betrag, steuerzeile: Option<u32>, gezahlt: NaiveDate| Posten {
        zeile,
        betrag,
        steuer,
        steuerzeile,
        gezahlt,
        wiederkehrend: None,
    };
    let d = |t: &str| t.parse::<NaiveDate>().unwrap();
    match id {
        "ja-euer-001" => {
            // The rule data abschluss euer give the lines this case uses (the product's DB test
            // runs the same seed through them).
            let r = abschluss("euer", 2026).ok_or("abschluss euer")?;
            let wert = |typ: &str, k: &str, feld: &str| {
                r.iter()
                    .find(|x| x["typ"] == typ && (k.is_empty() || x["konto"] == k))
                    .and_then(|x| x[feld].as_u64())
            };
            for (typ, k, feld, soll) in [
                ("konto", "4400", "zeile", 15),
                ("konto", "6310", "zeile", ausgabenzeile("Miete")),
                ("konto", "6805", "zeile", ausgabenzeile("Telefon")),
                ("konto", "6821", "zeile", ausgabenzeile("Fortbildung")),
                ("steuer", "", "steuer", 17),
                ("steuer", "", "vorsteuer", 58),
                ("finanzamt", "3820", "abfluss", 59),
                ("einkunftsart", "", "freiberuflich", 3),
                ("anlage", "", "linear", 34),
                ("anlage", "", "gwg", 37),
            ] {
                if wert(typ, k, feld) != Some(u64::from(soll)) {
                    diff.push(format!("rule data {typ} {k} {feld}: {:?}", wert(typ, k, feld)));
                }
            }
            let erg = freiberuflerin(g, None);
            for z in arr(e, "zeilen") {
                let n = z.get("zeile").and_then(Value::as_integer).unwrap() as u32;
                let soll = b(z, "betrag").or(b(z, "wert"));
                if zeile(&erg, n) != soll {
                    diff.push(format!("Zeile {n}: engine {:?}, expected {soll:?}", zeile(&erg, n)));
                }
            }
            gleich(&mut diff, e, "probe_umsatzsteuer_effekt", erg.umsatzsteuer_effekt);
        }
        "ja-euer-002" => {
            let erg = freiberuflerin(&basis["gegeben"], g.get("zahlung"));
            gleich(&mut diff, e, "zeile_59", z0(&erg, 59));
            gleich(&mut diff, e, "zeile_98", z0(&erg, 98));
            if !erg.zehn_tage.iter().any(|(_, _, j)| *j == 2026) {
                diff.push("ten-day rule not shown".into());
            }
        }
        "ja-euer-003" => {
            for (z, soll) in arr(g, "zahlungen").iter().zip(arr(e, "jahr_der_betriebsausgabe")) {
                let p = zahlung_fa(z);
                let (j, _) = eu::jahr(p.gezahlt, p.wiederkehrend);
                if Some(j as i64) != soll.get("jahr").and_then(Value::as_integer) {
                    diff.push(format!("{:?}: engine {j}", s(z, "voranmeldung")));
                }
            }
        }
        "ja-euer-004" => {
            let z = &g["zahlung"];
            let ab = eu::abfluss_lastschrift(
                tag(z, "faellig").unwrap(),
                tag(z, "abgegeben").unwrap(),
                z["lastschriftmandat"].as_bool() == Some(true),
                z["konto_gedeckt"].as_bool() == Some(true),
                tag(z, "belastet").unwrap(),
            );
            let (j, _) = eu::jahr(
                ab,
                Some(Wiederkehrend {
                    faellig: tag(z, "faellig").unwrap(),
                    jahr: 2027,
                }),
            );
            if Some(ab) != tag(e, "abfluss_gilt_als_erfolgt_am")
                || Some(j as i64) != e["jahr_der_betriebsausgabe"].as_integer()
            {
                diff.push(format!("engine {ab} {j}"));
            }
        }
        "ja-euer-005" | "ja-euer-006" | "ja-euer-007" => {
            let z = &g["zahlung"];
            let t = s(z, "beschreibung").unwrap();
            let w = t.contains("regelmäßig wiederkehrend").then(|| Wiederkehrend {
                faellig: tag(z, "faellig").unwrap(),
                jahr: if t.contains("Januar 2027") { 2027 } else { 2026 },
            });
            let (j, regel) = eu::jahr(tag(z, "gezahlt").unwrap(), w);
            if Some(j as i64) != e["jahr_der_betriebsausgabe"].as_integer() || (id == "ja-euer-007") != regel {
                diff.push(format!("engine {j} {regel}"));
            }
        }
        "ja-euer-008" => {
            let r = &g["rechnung"];
            let p = [einzel(
                15,
                b(r, "netto").unwrap(),
                b(r, "umsatzsteuer").unwrap(),
                Some(17),
                tag(r, "zahlungseingang").unwrap(),
            )];
            let (a, c) = (
                eu::berechnen(2026, &f26(), &p, &[]),
                eu::berechnen(2027, &f26(), &p, &[]),
            );
            gleich(&mut diff, e, "zeile_15_2026", z0(&a, 15));
            gleich(&mut diff, e, "zeile_17_2026", z0(&a, 17));
            gleich(&mut diff, e, "zeile_15_2027", z0(&c, 15));
            gleich(&mut diff, e, "zeile_17_2027", z0(&c, 17));
        }
        "ja-euer-009" => {
            let w = &g["wirtschaftsgut"];
            let a = [Anlagegut {
                linear: Linear {
                    anschaffungskosten: b(w, "anschaffungskosten").unwrap(),
                    lieferung: tag(w, "lieferung").unwrap(),
                    jahre: w["nutzungsdauer_jahre"].as_integer().unwrap() as u32,
                    voll_im_ersten_jahr: false,
                },
                gruppe: None,
                beweglich: true,
                reductions: vec![],
            }];
            let r = decuma_buchhaltung::anlage::Rundung::Kaufmaennisch;
            let (x, y) = (eu::aveuer(2026, &a, r), eu::aveuer(2027, &a, r));
            let gr = &x.gruppen["offen"];
            let av = &e["aveuer"];
            gleich(&mut diff, e, "afa_2026", gr.afa);
            gleich(&mut diff, av, "zugaenge", gr.zugaenge);
            gleich(&mut diff, av, "afa", gr.afa);
            gleich(&mut diff, av, "buchwert_ende", gr.buchwert_ende);
            gleich(&mut diff, av, "zeile_63", x.zeile_63);
            gleich(&mut diff, e, "euer_zeile_34", x.zeile_63);
            gleich(&mut diff, e, "anfangswert_2027", y.gruppen["offen"].buchwert_beginn);
            if s(&e["gruppe"], "status") != Some("nicht_berechenbar") || x.gruppen.keys().any(|k| k != "offen") {
                diff.push("group".into());
            }
        }
        "ja-euer-010" => {
            use decuma_buchhaltung::anlage::Behandlung;
            let w = &g["wirtschaftsgut"];
            let erg = eu::berechnen(
                2026,
                &f26(),
                &[einzel(
                    37,
                    b(w, "anschaffungskosten").unwrap(),
                    Betrag::ZERO,
                    None,
                    tag(w, "lieferung").unwrap(),
                )],
                &[],
            );
            let (bestand, gwg) = decuma_abschluss::verzeichnis::verzeichnisse(Behandlung::Gwg);
            gleich(&mut diff, e, "euer_zeile_37", z0(&erg, 37));
            if bestand || !gwg || e["in_anlage_aveuer"].as_bool() != Some(false) {
                diff.push("registers".into());
            }
        }
        "ja-euer-011" => {
            let a = &g["ausgabe"];
            let erg = eu::berechnen(
                2026,
                &f26(),
                &[einzel(
                    44,
                    b(a, "netto").unwrap(),
                    Betrag::ZERO,
                    Some(58),
                    tag(a, "gezahlt").unwrap(),
                )],
                &[],
            );
            gleich(&mut diff, e, "ausgabenzeile_betrag", z0(&erg, 44));
            leer_oder(&mut diff, &erg, "zeile_58", 58);
        }
        "ja-euer-012" => {
            let a = &g["ausgabe"];
            let t = d("2026-05-05");
            let erg = eu::berechnen(
                2026,
                &f26(),
                &[
                    einzel(12, b(&g["einnahme"], "vereinnahmt").unwrap(), Betrag::ZERO, None, t),
                    einzel(52, b(a, "brutto").unwrap(), Betrag::ZERO, None, t),
                ],
                &[],
            );
            gleich(&mut diff, e, "zeile_12", z0(&erg, 12));
            gleich(&mut diff, e, "ausgabenzeile_betrag", z0(&erg, 52));
            leer_oder(&mut diff, &erg, "zeile_58", 58);
            if (15..=17).any(|z| zeile(&erg, z).is_some()) {
                diff.push("15 to 17 filled".into());
            }
        }
        "ja-euer-013" => {
            let r = &g["rechnung"];
            let p: Vec<Posten> = arr(g, "zahlungseingaenge")
                .iter()
                .map(|z| {
                    let (n, st) = eu::teilen(
                        b(r, "netto").unwrap(),
                        b(r, "umsatzsteuer").unwrap(),
                        b(z, "betrag").unwrap(),
                    );
                    einzel(15, n, st, Some(17), tag(z, "datum").unwrap())
                })
                .collect();
            for (j, k) in [(2026, "jahr_2026"), (2027, "jahr_2027")] {
                let erg = eu::berechnen(j, &f26(), &p, &[]);
                gleich(&mut diff, &e[k], "zeile_15", z0(&erg, 15));
                gleich(&mut diff, &e[k], "zeile_17", z0(&erg, 17));
            }
        }
        "ja-euer-014" => {
            for (a, soll) in arr(g, "abgaenge").iter().zip(arr(e, "ergebnis")) {
                let t = s(a, "beschreibung").unwrap();
                let rbw = if t.contains("400,00") {
                    Betrag::from(400)
                } else {
                    Betrag::ZERO
                };
                let w = eu::abgang(b(a, "erloes_netto").unwrap(), rbw, t.contains("Sammelpostens"));
                let p: Vec<Posten> = w
                    .iter()
                    .map(|(z, x)| einzel(*z, *x, Betrag::ZERO, None, tag(a, "zufluss").unwrap()))
                    .collect();
                let erg = eu::berechnen(2026, &f26(), &p, &[]);
                gleich(&mut diff, soll, "zeile_19", z0(&erg, 19));
                let z39 = s(soll, "zeile_39").unwrap();
                if (z39 == "leer") != zeile(&erg, 39).is_none()
                    || (z39 != "leer" && Some(z0(&erg, 39)) != z39.parse().ok())
                {
                    diff.push(format!("39: {:?}", zeile(&erg, 39)));
                }
            }
        }
        // A loan: a payment on a Konto without a line is asked, never counted.
        "ja-euer-015" => {
            let v = &g["vorgang"];
            let erg = eu::berechnen(
                2026,
                &f26(),
                &[einzel(
                    0,
                    b(v, "betrag").unwrap(),
                    Betrag::ZERO,
                    None,
                    tag(v, "zufluss").unwrap(),
                )],
                &[],
            );
            if erg.offen.is_empty() || z0(&erg, 23) != Betrag::ZERO {
                diff.push("loan counted".into());
            }
        }
        "ja-euer-016" => {
            for (bt, soll) in arr(g, "betriebe").iter().zip(arr(e, "ergebnis")) {
                let art = s(bt, "art").unwrap();
                let m = s(bt, "mitteilung_der_finanzbehoerde").and_then(|t| t.split(' ').next_back()?.parse().ok());
                let ok: Vec<bool> = (2026..=2028)
                    .map(|j| eu::zulaessig(art == "GmbH", art.starts_with("Freiberufler"), m, j))
                    .collect();
                let erwartet = match s(soll, "euer").unwrap() {
                    x if x.starts_with("abgelehnt") => vec![false; 3],
                    "zulässig" => vec![true; 3],
                    _ => vec![true, true, false],
                };
                if ok != erwartet {
                    diff.push(format!("{art}: engine {ok:?}"));
                }
            }
        }
        "ja-euer-017" => {
            for (k, soll) in arr(g, "kaufleute").iter().zip(arr(e, "ergebnis")) {
                let st: Vec<(Betrag, Betrag)> = arr(k, "stichtage")
                    .iter()
                    .map(|x| (b(x, "umsatzerloese").unwrap(), b(x, "jahresueberschuss").unwrap()))
                    .collect();
                let ok = eu::befreit_241a(&st, Betrag::from(800000), Betrag::from(80000));
                if Some(ok) != soll["befreit_nach_241a"].as_bool() {
                    diff.push(format!("engine {ok}"));
                }
            }
        }
        // The same events in the lines of each year's rule data (kb, "Anlage EÜR und Anlage AVEÜR
        // 2025"): every line comes from `abschluss euer` of the year, none from this runner; the gift
        // (nr 7) from the Nachtrag 1 of each year (#213, 2025 twin).
        "ja-euer-021" => {
            for (jahr, k) in [(2025, "jahr_2025"), (2026, "jahr_2026")] {
                let r = abschluss("euer", jahr).ok_or(format!("abschluss euer {jahr}"))?;
                let f = eu::Formular::aus(&r).ok_or("formular")?;
                let wert = |typ: &str, konto: &str, feld: &str| {
                    r.iter()
                        .find(|x| x["typ"] == typ && (konto.is_empty() || x["konto"] == konto))
                        .and_then(|x| x[feld].as_u64())
                        .map(|v| v as u32)
                };
                let t = NaiveDate::from_ymd_opt(jahr, 5, 5).unwrap();
                let (st, vst) = (f.umsatzsteuer[0], f.umsatzsteuer[2]);
                let mut p = vec![];
                let mut weitere = vec![];
                for v in arr(g, "vorgaenge") {
                    let nr = v["nr"].as_integer().unwrap();
                    let betrag = b(v, "netto").or(b(v, "betrag")).unwrap();
                    let zeile = match nr {
                        1 => wert("konto", "4400", "zeile"),
                        2 => wert("konto", "5200", "zeile"),
                        3 => wert("konto", "6310", "zeile"),
                        4 => wert("konto", "6805", "zeile"),
                        5 => wert("finanzamt", "3820", "abfluss"),
                        6 => {
                            weitere.push((wert("anlage", "", "linear").ok_or("anlage")?, betrag));
                            continue;
                        }
                        _ => wert("konto", "6610", "zeile"),
                    }
                    .ok_or(format!("{jahr}: no line for Vorgang {nr}"))?;
                    let (steuer, steuerzeile) = match (b(v, "umsatzsteuer"), b(v, "vorsteuer")) {
                        (Some(x), _) => (x, Some(st)),
                        (_, Some(x)) => (x, Some(vst)),
                        _ => (Betrag::ZERO, None),
                    };
                    p.push(einzel(zeile, betrag, steuer, steuerzeile, t));
                }
                let ea = wert("einkunftsart", "", "zeile").ok_or("einkunftsart")?;
                weitere.push((
                    ea,
                    Betrag::from(wert("einkunftsart", "", "freiberuflich").ok_or("freiberuflich")?),
                ));
                let erg = eu::berechnen(jahr, &f, &p, &weitere);
                for (key, soll) in e[k].as_table().ok_or(k)? {
                    let n: u32 = key
                        .strip_prefix("zeile_")
                        .and_then(|x| x.split('_').next()?.parse().ok())
                        .ok_or(key.clone())?;
                    if zeile(&erg, n) != soll.as_str().and_then(|x| x.parse().ok()) {
                        diff.push(format!("{jahr} {key}: engine {:?}, expected {soll}", zeile(&erg, n)));
                    }
                }
                let ausgaben: Betrag = (f.ausgaben.0..=f.ausgaben.1).filter_map(|z| zeile(&erg, z)).sum();
                if zeile(&erg, f.summe_ausgaben) != Some(ausgaben) || zeile(&erg, f.gewinn).is_none() {
                    diff.push(format!(
                        "{jahr}: sums not in lines {} and {}",
                        f.summe_ausgaben, f.gewinn
                    ));
                }
            }
        }
        // The three Wareneingang Konten in the line of the Waren of each year (kb, "Die EÜR als Bericht
        // über ein doppeltes Journal"): the line of the SKR04 Konto from the year's rule data, the
        // Vorsteuer in the year's Vorsteuer line, the expenses summed in the year's sum line.
        "ja-euer-022" => {
            for (jahr, k) in [(2025, "jahr_2025"), (2026, "jahr_2026")] {
                let r = abschluss("euer", jahr).ok_or(format!("abschluss euer {jahr}"))?;
                let f = eu::Formular::aus(&r).ok_or("formular")?;
                let t = NaiveDate::from_ymd_opt(jahr, 5, 5).unwrap();
                let mut p = vec![];
                for v in arr(g, "vorgaenge") {
                    // "5400 (3400)": the SKR04 Konto, the SKR03 one in brackets, both in the same line.
                    let text = v["konto"].as_str().ok_or("konto")?;
                    let linie = |kr: &str, konto: &str| {
                        r.iter()
                            .find(|x| x["typ"] == "konto" && x["kontenrahmen"] == kr && x["konto"] == konto)
                            .and_then(|x| x["zeile"].as_u64())
                    };
                    let konto = text.split(' ').next().ok_or("konto")?;
                    let zeile = linie("skr04", konto).ok_or(format!("{jahr}: no line for Konto {konto}"))? as u32;
                    let skr03 = text.split(['(', ')']).nth(1).ok_or("skr03")?;
                    if linie("skr03", skr03) != Some(zeile.into()) {
                        diff.push(format!("{jahr}: SKR03 {skr03} line {:?}", linie("skr03", skr03)));
                    }
                    let vst = b(v, "vorsteuer");
                    p.push(einzel(
                        zeile,
                        b(v, "netto").unwrap(),
                        vst.unwrap_or_default(),
                        vst.map(|_| f.umsatzsteuer[2]),
                        t,
                    ));
                }
                let erg = eu::berechnen(jahr, &f, &p, &[]);
                for (key, soll) in e[k].as_table().ok_or(k)? {
                    let n: u32 = key
                        .strip_prefix("zeile_")
                        .and_then(|x| x.parse().ok())
                        .ok_or(key.clone())?;
                    if zeile(&erg, n) != soll.as_str().and_then(|x| x.parse().ok()) {
                        diff.push(format!("{jahr} {key}: engine {:?}, expected {soll}", zeile(&erg, n)));
                    }
                }
            }
        }
        // The Wareneinkauf as innergemeinschaftlicher Erwerb (5425, SKR03 3425) in the line of the
        // Waren of each year, its Vorsteuer and Erwerbsteuer in no line of the EÜR (they cancel out;
        // Anleitung zur Zeile 58, 2025 Zeile 57): the Voranmeldung part runs in the ustva catalog.
        "ja-euer-023" => {
            for (jahr, k) in [(2025, "jahr_2025"), (2026, "jahr_2026")] {
                let r = abschluss("euer", jahr).ok_or(format!("abschluss euer {jahr}"))?;
                let f = eu::Formular::aus(&r).ok_or("formular")?;
                let t = NaiveDate::from_ymd_opt(jahr, 5, 5).unwrap();
                let linie = |kr: &str, konto: &str| {
                    r.iter()
                        .find(|x| x["typ"] == "konto" && x["kontenrahmen"] == kr && x["konto"] == konto)
                        .and_then(|x| x["zeile"].as_u64())
                };
                let soll = e[k].as_table().ok_or(k)?;
                let (k04, k03) = (
                    soll["konto_skr04"].as_str().ok_or("konto_skr04")?,
                    soll["konto_skr03"].as_str().ok_or("konto_skr03")?,
                );
                let z = linie("skr04", k04).ok_or(format!("{jahr}: no line for Konto {k04}"))? as u32;
                if linie("skr03", k03) != Some(z.into()) {
                    diff.push(format!("{jahr}: SKR03 {k03} line {:?}", linie("skr03", k03)));
                }
                let p: Vec<_> = arr(g, "vorgaenge")
                    .iter()
                    .map(|v| einzel(z, b(v, "netto").unwrap(), Betrag::ZERO, None, t))
                    .collect();
                let erg = eu::berechnen(jahr, &f, &p, &[]);
                for (key, soll) in soll {
                    let Some(n) = key.strip_prefix("zeile_").and_then(|x| x.parse::<u32>().ok()) else {
                        continue;
                    };
                    let soll = soll.as_str().filter(|x| *x != "leer").and_then(|x| x.parse().ok());
                    if zeile(&erg, n).filter(|x| !x.is_zero()) != soll {
                        diff.push(format!("{jahr} {key}: engine {:?}, expected {soll:?}", zeile(&erg, n)));
                    }
                }
            }
        }
        // What settles an item without a payment counts nothing, an Aufrechnung counts (kb, "Die EÜR
        // als Bericht über ein doppeltes Journal"; the rows of the database: work1.rs
        // the_euer_counts_only_what_was_paid).
        "ja-euer-024" | "ja-euer-025" | "ja-euer-026" => {
            use chrono::Datelike;
            use eu::{Settlement as S, paid};
            let v = arr(g, "vorgaenge");
            let tag = |v: &Value| d(s(v, "datum").unwrap());
            let w = |v: &Value, k: &str| b(v, k).unwrap();
            // (net, tax, amount settled, how, day) of an expense or of money back on it (negative).
            let (mut p, mut p27) = (vec![], vec![]);
            let mut zahlt = |net: Betrag, tax: Betrag, amount: Betrag, how: S, t: NaiveDate| {
                let sign = Betrag::from(if amount < Betrag::ZERO { -1 } else { 1 });
                let (n, u) = eu::teilen(net, tax, paid(amount.abs(), how));
                let x = einzel(52, sign * n, sign * u, Some(58), t);
                let liste = if t.year() == 2026 { &mut p } else { &mut p27 };
                liste.push(x);
                (n, u)
            };
            let (n, u) = (w(&v[0], "netto"), w(&v[0], "vorsteuer"));
            let ist = match id {
                "ja-euer-024" => {
                    let teil = w(&v[1], "betrag");
                    let split = decuma_buchhaltung::gutschrift::split_at_open_rest(w(&v[2], "betrag"), n + u - teil);
                    zahlt(n, u, teil, S::Paid, tag(&v[1]));
                    zahlt(n, u, split.now, S::Reduction, tag(&v[2]));
                    gleich(&mut diff, &v[3], "betrag", split.on_refund);
                    zahlt(n, u, -split.on_refund, S::Paid, tag(&v[3]));
                    None
                }
                "ja-euer-025" => {
                    zahlt(n, u, n + u, S::Paid, tag(&v[0]));
                    let (bn, bu) = (w(&v[2], "netto"), w(&v[2], "vorsteuer"));
                    let (geld, gegen) = (w(&v[3], "betrag"), w(&v[3], "aufgerechnet"));
                    let x = zahlt(bn, bu, geld, S::Paid, tag(&v[3]));
                    let y = zahlt(bn, bu, gegen, S::Paid, tag(&v[3]));
                    let z = zahlt(n, u, -gegen, S::Paid, tag(&v[3]));
                    Some([("rechnung_b", (x.0 + y.0, x.1 + y.1)), ("rueckzahlung_aus_a", z)])
                }
                _ => {
                    let money = w(&v[1], "betrag");
                    zahlt(n, u, n + u, S::Discount { money }, tag(&v[1]));
                    None
                }
            };
            for (jahr, k, p) in [(2026, "jahr_2026", &p), (2027, "jahr_2027", &p27)] {
                let Some(soll) = e.get(k).and_then(Value::as_table) else {
                    continue;
                };
                let erg = eu::berechnen(jahr, &f26(), p, &[]);
                for (key, w) in soll {
                    let ok = match key.strip_prefix("zeile_").and_then(|x| x.parse().ok()) {
                        Some(z) => zeile(&erg, z) == w.as_str().and_then(|x| x.parse().ok()),
                        None if key == "wirkung_auf_den_gewinn" => {
                            Some(z0(&erg, 98)) == w.as_str().and_then(|x| x.parse().ok())
                        }
                        None => ist.as_ref().is_some_and(|i| {
                            i.iter().any(|(name, (n, u))| {
                                name == key && b(w, "netto") == Some(*n) && b(w, "vorsteuer") == Some(*u)
                            })
                        }),
                    };
                    if !ok {
                        diff.push(format!("{k} {key}: engine {:?} {ist:?}, expected {w}", erg.zeilen));
                    }
                }
            }
        }
        // The price of an asset reduced after the year of its delivery (kb, "Minderung des Preises
        // eines Anlageguts"); the rows of the database: work1.rs.
        "ja-euer-027" => {
            use chrono::Datelike;
            use decuma_abschluss::afa::{Verfahren, plan_reduced};
            let r = decuma_buchhaltung::anlage::Rundung::Kaufmaennisch;
            let v = arr(g, "vorgaenge");
            for (i, (name, jahre, art)) in [
                ("gut_a", 5, Verfahren::Linear),
                ("gut_b", 3, Verfahren::Linear),
                ("gut_c", 1, Verfahren::Linear),
                ("gut_d", 10, Verfahren::Declining(Betrag::from(30))),
            ]
            .into_iter()
            .enumerate()
            {
                let (kauf, nachlass) = (&v[2 * i], &v[2 * i + 1]);
                let a = Linear {
                    anschaffungskosten: b(kauf, "netto").unwrap(),
                    lieferung: d(s(kauf, "datum").unwrap()),
                    jahre,
                    voll_im_ersten_jahr: jahre == 1,
                };
                let m = [(d(s(nachlass, "datum").unwrap()).year(), b(nachlass, "netto").unwrap())];
                let p = plan_reduced(&a, art, &m, 2030, r);
                for (k, soll) in e[name].as_table().unwrap() {
                    let jahr: i32 = k.rsplit('_').next().unwrap().parse().unwrap();
                    let y = p.iter().find(|y| y.jahr == jahr).unwrap();
                    let ist = match k.as_str() {
                        _ if k.starts_with("afa") => y.afa,
                        _ if k.starts_with("zugang") => y.addition,
                        _ if k.starts_with("buchwert") => y.buchwert,
                        _ => y.excess,
                    };
                    if soll.as_str().and_then(|x| x.parse().ok()) != Some(ist) {
                        diff.push(format!("{name} {k}: engine {ist}, expected {soll}"));
                    }
                }
            }
        }
        // A fully deducted small asset: the reduction lowers Zeile 37 of its year (product rule).
        "ja-euer-028" => {
            let v = arr(g, "vorgaenge");
            let w = |i: usize, k: &str| b(&v[i], k).unwrap();
            let tag = |i: usize| d(s(&v[i], "datum").unwrap());
            let p = [
                einzel(58, w(0, "vorsteuer"), Betrag::ZERO, None, tag(0)),
                einzel(58, -w(1, "vorsteuer"), Betrag::ZERO, None, tag(1)),
            ];
            let alt = eu::berechnen(2026, &f26(), &p, &[(37, w(0, "netto"))]);
            let neu = eu::berechnen(2027, &f26(), &p, &[(37, -w(1, "netto"))]);
            gleich(&mut diff, &e["jahr_2026"], "zeile_37", z0(&alt, 37));
            gleich(&mut diff, &e["jahr_2026"], "zeile_58", z0(&alt, 58));
            gleich(&mut diff, &e["jahr_2027"], "wirkung_auf_den_gewinn", z0(&neu, 98));
            gleich(&mut diff, &e["jahr_2027"], "davon_steuer", -z0(&neu, 58));
        }
        // The withheld fee of the bank and the euro that flowed.
        "ja-euer-029" => {
            let v = arr(g, "vorgaenge");
            let w = |i: usize, k: &str| b(&v[i], k).unwrap();
            let tag = |i: usize| d(s(&v[i], "datum").unwrap());
            let brutto = w(0, "gutschrift") + w(0, "entgelt_der_bank");
            let (n, u) = eu::teilen("1000.00".parse().unwrap(), "190.00".parse().unwrap(), brutto);
            let p = [
                einzel(15, n, u, Some(17), tag(0)),
                einzel(61, w(0, "entgelt_der_bank"), Betrag::ZERO, None, tag(0)),
            ];
            let erg = eu::berechnen(2026, &f26(), &p, &[]);
            let x = &e["vorgang_1"];
            gleich(&mut diff, x, "zeile_15", z0(&erg, 15));
            gleich(&mut diff, x, "zeile_17", z0(&erg, 17));
            gleich(&mut diff, x, "bankentgelt", z0(&erg, 61));
            let (n, u) = eu::at_paid_euro(Betrag::ZERO, w(1, "belastung"));
            gleich(&mut diff, &e["vorgang_2"], "ausgabe", n + u);
            let (n, u) = eu::at_paid_euro("204.70".parse().unwrap(), w(2, "belastung"));
            gleich(&mut diff, &e["vorgang_3"], "ausgabe", n);
            gleich(&mut diff, &e["vorgang_3"], "zeile_58", u);
        }
        // Anzahlungen count on the day of the payment, their set-off not again (the set-off lowers the
        // lines of the Schlussrechnung before its payments count).
        "ja-euer-030" => {
            let v = arr(g, "vorgaenge");
            let w = |i: usize, k: &str| b(&v[i], k).unwrap();
            let tag = |i: usize| d(s(&v[i], "datum").unwrap());
            let (netto, steuer) = (Betrag::from(2000), Betrag::from(380));
            let paid = eu::settle(
                &[netto + steuer],
                &[
                    eu::Event::Reduced(vec![w(0, "netto") + w(0, "steuer")]),
                    eu::Event::Paid(w(1, "betrag")),
                ],
            );
            let (n, u) = eu::teilen(netto, steuer, paid[1][0]);
            let p = [
                einzel(15, w(0, "netto"), w(0, "steuer"), Some(17), tag(0)),
                einzel(15, n, u, Some(17), tag(1)),
                einzel(52, w(2, "netto"), w(2, "vorsteuer"), Some(58), tag(2)),
                einzel(58, w(3, "vorsteuer"), Betrag::ZERO, None, tag(3)),
            ];
            for (jahr, k) in [(2026, "jahr_2026"), (2027, "jahr_2027")] {
                let erg = eu::berechnen(jahr, &f26(), &p, &[]);
                for key in e[k].as_table().unwrap().keys() {
                    let z = key.strip_prefix("zeile_").map_or(34, |z| z.parse().unwrap());
                    gleich(&mut diff, &e[k], key, z0(&erg, z));
                }
            }
        }
        "ja-euer-031" => {
            use eu::{Counter as C, Imported as I};
            for (z, soll) in arr(g, "zeilen").iter().zip(arr(e, "art")) {
                let (debit, credit) = (s(z, "soll").unwrap(), s(z, "haben").unwrap());
                let kreditor = debit == "Kreditor";
                let c = match if kreditor { credit } else { debit } {
                    "Bank" => C::Money,
                    "Aufwand" => C::Expense,
                    "Erlösschmälerung" => C::RevenueReduction,
                    "Forderungsverlust" => C::BadDebt,
                    "Umsatzerlös" => C::Revenue,
                    "Debitor" => C::OtherParty,
                    "Bestandskonto Anlagevermögen" => C::FixedAsset,
                    _ => C::Other,
                };
                let ist = match eu::imported_settlement(kreditor, c) {
                    I::Payment => "Zahlung",
                    I::Reduction => "Minderung",
                    I::CostReduction => "Minderung der Anschaffungskosten",
                    I::SetOff => "Aufrechnung",
                    I::Ask => "Rückfrage",
                };
                if s(soll, "art") != Some(ist) {
                    diff.push(format!("{debit} an {credit}: engine {ist}, expected {soll}"));
                }
            }
        }
        // Two rates, part paid, one line corrected away: per line what was paid.
        "ja-euer-032" => {
            let v = arr(g, "vorgaenge");
            let w = |i: usize| b(&v[i], "betrag").unwrap();
            let x = |t: &str| -> Betrag { t.parse().unwrap() };
            let paid = eu::settle(
                &[x("1190.00"), x("1070.00")],
                &[
                    eu::Event::Paid(w(1)),
                    eu::Event::Reduced(vec![Betrag::ZERO, w(2)]),
                    eu::Event::Paid(w(3)),
                ],
            );
            let teil = |l: usize, nr: usize| {
                let (n, u) = [("1000.00", "190.00"), ("1000.00", "70.00")][l];
                eu::teilen(x(n), x(u), paid[nr][l])
            };
            let plus = |a: (Betrag, Betrag), c: (Betrag, Betrag)| (a.0 + c.0, a.1 + c.1);
            for (k, a19, a7) in [
                ("jahr_2026", teil(0, 0), teil(1, 0)),
                ("jahr_2027", plus(teil(0, 1), teil(0, 2)), plus(teil(1, 1), teil(1, 2))),
            ] {
                let j = &e[k];
                gleich(&mut diff, j, "netto_19", a19.0);
                gleich(&mut diff, j, "vorsteuer_19", a19.1);
                gleich(&mut diff, j, "netto_7", a7.0);
                gleich(&mut diff, j, "vorsteuer_7", a7.1);
                if j.get("wirkung_auf_den_gewinn").is_some() {
                    gleich(&mut diff, j, "wirkung_auf_den_gewinn", -(a19.0 + a19.1 + a7.0 + a7.1));
                }
            }
        }
        // Received Anzahlungen without domestic tax: the line by the treatment and the status, or the question.
        "ja-euer-034" => {
            use eu::Advance as A;
            for (name, jahr, small) in [
                ("regelbesteuerung_2026", 2026, false),
                ("regelbesteuerung_2027", 2027, false),
                ("kleinunternehmer_2026", 2026, true),
            ] {
                let mut p = vec![];
                for v in arr(g, "vorgaenge")
                    .iter()
                    .filter(|v| (s(v, "mandant") == Some("Kleinunternehmer")) == small)
                {
                    let nr = v["nr"].as_integer().unwrap();
                    let a = match nr {
                        1 | 5 | 7 => A::NotTaxable,
                        2 | 3 => A::Untaxed,
                        4 => A::SmallBusiness,
                        _ => A::Open,
                    };
                    let tag = d(s(v, "datum").unwrap());
                    let line = eu::advance_line(a, small);
                    if let Some(z) = line {
                        p.push(einzel(z, b(v, "betrag").unwrap(), Betrag::ZERO, None, tag));
                    }
                    if jahr == 2026 && nr == 6 && line.is_some() {
                        diff.push(format!("Vorgang 6: engine line {line:?}, expected Frage"));
                    }
                }
                let erg = eu::berechnen(jahr, &f26(), &p, &[]);
                for key in e[name].as_table().unwrap().keys() {
                    if let Some(z) = key.strip_prefix("zeile_") {
                        gleich(&mut diff, &e[name], key, z0(&erg, z.parse().unwrap()));
                    }
                }
            }
        }
        // The warning buchfuehrungsgrenze_ueberschritten (kb, "Hinweis, wenn eine Grenze des § 141 AO
        // überschritten ist"): per Betrieb, "mehr als", never for selbständige Arbeit, blocks nothing.
        "ja-euer-018" | "ja-euer-019" | "ja-euer-020" => {
            let grenzen = crate::inhalte()
                .iter()
                .find(|v| v.0 == Art::Grenze && v.1 == "buchfuehrungspflicht")
                .and_then(|v| eu::Grenzen141::aus(v.3.as_array()?))
                .ok_or("rule data grenze buchfuehrungspflicht")?;
            let jahr = g["jahr"].as_integer().unwrap() as i32;
            let betriebe: Vec<Value> = match g.get("betriebe") {
                Some(x) => x.as_array().unwrap().clone(),
                None => {
                    let mut t = g["betrieb"].as_table().unwrap().clone();
                    for k in [
                        "gewinn_laut_euer",
                        "gesamtumsatz",
                        "erhoehte_absetzungen_und_sonderabschreibungen",
                    ] {
                        if let Some(x) = g.get(k) {
                            t.insert(k.into(), x.clone());
                        }
                    }
                    vec![Value::Table(t)]
                }
            };
            let ergebnisse = arr(e, "ergebnis");
            for (i, bt) in betriebe.iter().enumerate() {
                let frei = s(bt, "einkunftsart").is_some_and(|x| x.starts_with("selbständige Arbeit"));
                // The Gesamtumsatz counts the Entgelte received without the Umsatzsteuer.
                let umsatz = b(bt, "gesamtumsatz")
                    .or(b(bt, "vereinnahmte_entgelte_netto_19"))
                    .unwrap_or_default();
                let u = eu::buchfuehrungsgrenze(
                    frei,
                    umsatz,
                    b(bt, "gewinn_laut_euer").unwrap_or_default(),
                    b(bt, "erhoehte_absetzungen_und_sonderabschreibungen").unwrap_or_default(),
                    grenzen,
                );
                let soll = ergebnisse.get(i).unwrap_or(e);
                let warnt = soll
                    .get("warnung")
                    .is_some_and(|w| w.as_str().is_some() || w.as_bool() == Some(true));
                if u.is_empty() == warnt {
                    diff.push(format!("Betrieb {}: engine {u:?}", i + 1));
                }
                if let Some(v) = soll.get("verglichen") {
                    let ist = u.iter().find(|x| x.groesse == "gewinn").map(|x| (x.betrag, x.grenze));
                    if ist != Some((b(v, "betrag").unwrap(), b(v, "grenze").unwrap())) {
                        diff.push(format!("compared: engine {ist:?}"));
                    }
                }
                if let Some(bb) = b(soll, "betriebseinnahmen")
                    && b(soll, "gesamtumsatz") == Some(umsatz)
                    && bb <= umsatz
                {
                    diff.push("Betriebseinnahmen not above the Gesamtumsatz".into());
                }
                if warnt {
                    let (_, de) = eu::buchfuehrungsgrenze_text(jahr, &u).unwrap_or_default();
                    for t in [
                        "über 80.000 Euro",
                        "ab dem Wirtschaftsjahr nach seiner Mitteilung",
                        "Handelsgesetzbuch",
                        "Datum ihrer Bekanntgabe",
                    ] {
                        if !de.contains(t) {
                            diff.push(format!("wording without \"{t}\": {de}"));
                        }
                    }
                    // The EÜR is computed and stays allowed until a notice is recorded.
                    if !eu::zulaessig(false, false, None, jahr + 1) {
                        diff.push("EÜR refused without a notice".into());
                    }
                }
            }
        }
        _ => return Err("no runner".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The rule data `abschluss ebilanz` of the build.
fn ebilanz_regeln() -> (
    Vec<decuma_erklaerung::ebilanz::Version>,
    Vec<decuma_erklaerung::ebilanz::Zuordnung>,
    Vec<bool>,
) {
    use decuma_erklaerung::ebilanz::{Version, Zuordnung};
    let e = abschluss("ebilanz", 2026).expect("abschluss ebilanz");
    let d = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap().parse::<NaiveDate>().unwrap();
    let versionen = e
        .iter()
        .filter(|x| x["typ"] == "version")
        .map(|x| Version {
            kennung: x["schluessel"].as_str().unwrap().into(),
            regel_beginn_nach: d(x, "regel_beginn_nach"),
            auch_beginn_nach: d(x, "auch_beginn_nach"),
            letztmalig_ende_vor: d(x, "letztmalig_ende_vor"),
            echtfaelle_ab: d(x, "echtfaelle_ab"),
        })
        .collect();
    let z: Vec<Zuordnung> = decuma_erklaerung::ebilanz::regeldaten(&e, "skr04").unwrap().zuordnung;
    let auffang = z.iter().map(|z| z.auffang).collect();
    (versionen, z, auffang)
}

/// The mapping of the Muster GmbH as the cases of the Anlagenspiegel state it (ja-ebilanz-025,
/// given `zuordnung`): the hardware on Konto 0690 as office equipment. The kb maps the Konto itself
/// to the other equipment; an asset's own position is the case's (kb
/// e-bilanz-kontenzuordnung-und-ergebnisverwendung.md, Auswahl, 0690).
fn muster_zuordnung() -> Vec<decuma_erklaerung::ebilanz::Zuordnung> {
    let mut z = ebilanz_regeln().1;
    for r in z.iter_mut().filter(|r| r.konto == "0690") {
        r.soll = "bs.ass.fixAss.tan.otherEquipm.office".into();
        r.haben = r.soll.clone();
    }
    z
}

/// The positions of the taxonomy 6.9 as the rule data `abschluss ebilanz` ship them (identifiers
/// and structure written by `scripts/ebilanz-taxonomie.py regeldaten`).
fn taxonomie() -> Option<Vec<decuma_erklaerung::ebilanz::Position>> {
    let e = abschluss("ebilanz", 2026)?;
    Some(decuma_erklaerung::ebilanz::regeldaten(&e, "skr04")?.positionen)
}

/// The flat positions of the mapping rows (for the checks that need no tree).
fn flach(z: &[decuma_erklaerung::ebilanz::Zuordnung], auffang: &[bool]) -> Vec<decuma_erklaerung::ebilanz::Position> {
    z.iter()
        .zip(auffang)
        .flat_map(|(z, a)| [(z.soll.clone(), *a), (z.haben.clone(), *a)])
        .map(|(name, a)| decuma_erklaerung::ebilanz::Position {
            eltern: None,
            gewicht: 1,
            soll: name.starts_with("bs.ass") || !name.starts_with("bs."),
            mussfeld: false,
            auffang: a,
            stichtag: name.starts_with("bs."),
            name,
        })
        .collect()
}

/// The Sachkonten of the Muster GmbH after the ten closing entries, with the keys of the revenue.
fn muster_nach_abschluss() -> Vec<decuma_erklaerung::ebilanz::Saldo> {
    let mut salden = crate::katalog_jahresabschluss::muster_salden();
    for bu in crate::katalog_jahresabschluss::muster_buchungen() {
        crate::katalog_jahresabschluss::anwenden(&mut salden, &bu);
    }
    salden
        .into_iter()
        .filter(|(_, v)| !v.is_zero())
        .map(|(k, v)| decuma_erklaerung::ebilanz::Saldo {
            steuerschluessel: match k.as_str() {
                "4400" => Some("UST_19".into()),
                "4336" => Some("NSTB_EU_B2B".into()),
                _ => None,
            },
            bezeichnung: format!("Konto {k}"),
            konto: k,
            saldo: v,
            aktiv: None,
        })
        .collect()
}

/// The synthetic Steuernummer of the cases: thirteen nines, built at runtime.
fn st13() -> String {
    "9".repeat(13)
}

/// The instance of the Muster GmbH 2026 after the ten closing entries, with synthetic master data,
/// made on `am`.
fn muster_instanz(r: &Alle, am: NaiveDate) -> String {
    muster_instanz_mit(r, am, false, Sofortart::Regular, false)
}

/// The instance with the Anlagenspiegel of the Muster assets (`ohne_anlagen`: of a company without
/// fixed assets, its 3.300,00 in the bank), the choice of the Abschreibungsart of an immediate
/// write-off and whether a GWG shows as a disposal in its year.
fn muster_instanz_mit(r: &Alle, am: NaiveDate, ohne_anlagen: bool, art: Sofortart, gwg_abgang: bool) -> String {
    let l = muster_lauf(ohne_anlagen);
    let anlagen = if ohne_anlagen { vec![] } else { muster_anlagen() };
    instanz_aus(r, am, &l, &anlagen, art, gwg_abgang, "GMBH")
}

/// The instance of a run with the Betriebsvermögensvergleich of the Muster GmbH (equity at the end
/// of 2025 35.000,00) and the Anlagenspiegel of `anlagen`.
fn instanz_aus(
    r: &Alle,
    am: NaiveDate,
    l: &decuma_erklaerung::ebilanz::Lauf,
    anlagen: &[Anlage],
    art: Sofortart,
    gwg_abgang: bool,
    rechtsform: &str,
) -> String {
    use decuma_erklaerung::ebilanz_xbrl::{Instanz, Stammdaten, instanz};
    let t = taxonomie().expect("positions");
    let bvv = muster_bvv(l);
    let anlagen = spiegel_von(r, anlagen, art, gwg_abgang);
    let d = |m, t| NaiveDate::from_ymd_opt(2026, m, t).unwrap();
    let xml = instanz(&Instanz {
        art: decuma_erklaerung::ebilanz_xbrl::Bilanzart::Jahresabschluss,
        stammdaten: Stammdaten {
            name: "Muster GmbH",
            strasse: "Musterstraße 1",
            plz: "12345",
            ort: "Musterstadt",
            steuernummer: &st13(),
            rechtsform,
            w_idnr: None,
            art_des_unternehmens: Some("Softwareentwicklung"),
            vorjahr: Some((
                NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
                NaiveDate::from_ymd_opt(2025, 12, 31).unwrap(),
            )),
        },
        beginn: d(1, 1),
        ende: d(12, 31),
        stichtag: d(12, 31),
        am,
        lauf: l,
        positionen: &t,
        bvv: &bvv,
        anlagen: &anlagen,
    })
    .expect("instance");
    // The record for the official check: in its envelope, with a Steuernummer that exists.
    let satz = huelle_zum(&xml.replace(&st13(), &st13_eb()), d(12, 31));
    crate::eric_satz("Bilanz-6.9", "jahresabschluss", &satz);
    xml
}

/// The assets of the Muster GmbH 2026 (kb anlagenverzeichnis-und-afa.md, AfA-Plan).
fn muster_anlagen() -> Vec<Anlage> {
    vec![
        anlage("Notebook", "0690", "anlage", 2400, "2025-01-01", Some(3)),
        anlage("Server", "0690", "anlage", 3000, "2026-07-01", Some(3)),
        anlage("Bürostuhl", "0670", "gwg", 600, "2026-05-12", None),
    ]
}

fn anlage(bez: &str, konto: &str, beh: &str, ak: i64, lieferung: &str, jahre: Option<u32>) -> Anlage {
    Anlage {
        bezeichnung: bez.into(),
        konto: konto.into(),
        behandlung: beh.into(),
        anschaffungskosten: Betrag::from(ak),
        lieferung: lieferung.parse().unwrap(),
        jahre,
        voll_im_ersten_jahr: false,
        abgang: None,
        zeitanteil: None,
        ..Default::default()
    }
}

/// The Anlagenspiegel of assets as the Commands build it: the rows by the mapping of the Konten,
/// the sums above them.
fn spiegel_von(r: &Alle, anlagen: &[Anlage], art: Sofortart, gwg_abgang: bool) -> Anlagenspiegel {
    let z = muster_zuordnung();
    let g = crate::ausgaben::grenzen(r);
    let zeilen = anlagen_zeilen(
        anlagen,
        |k| z.iter().find(|z| z.konto == k).map(|z| z.soll.clone()),
        2026,
        crate::katalog_jahresabschluss::j26(),
        1,
        g.rundung,
        gwg_abgang,
    )
    .expect("rows");
    anlagenspiegel(&zeilen, &taxonomie().unwrap(), art)
}

/// The run of the Muster GmbH after the closing entries; `ohne_anlagen`: the assets in the bank.
fn muster_lauf(ohne_anlagen: bool) -> decuma_erklaerung::ebilanz::Lauf {
    let zuordnung = muster_zuordnung();
    let mut sa = muster_nach_abschluss();
    if ohne_anlagen {
        let anlage = sa.iter().position(|s| s.konto == "0690").unwrap();
        let wert = sa.remove(anlage).saldo;
        sa.iter_mut().find(|s| s.konto == "1800").unwrap().saldo += wert;
    }
    decuma_erklaerung::ebilanz::lauf(
        &sa,
        &zuordnung,
        &taxonomie().unwrap(),
        decuma_erklaerung::ebilanz::Vorzeichen::Position,
    )
    .expect("run")
}

/// The Betriebsvermögensvergleich of the Muster GmbH: equity at the end of 2025 35.000,00 (opening
/// balance), no distribution, contribution or Kapitalanpassung.
fn muster_bvv(l: &decuma_erklaerung::ebilanz::Lauf) -> Bvv {
    let w = |k: &str| l.werte.get(k).copied().unwrap_or_default();
    bvv(&BvvEingabe {
        ende: w("bs.eqLiab.equity") - w("bs.ass.deficitNotCoveredByCapital"),
        jahresueberschuss: w("is.netIncome"),
        vorjahr: Betrag::from(35000),
        kapitalanpassung: Betrag::ZERO,
        ausschuettung: Betrag::ZERO,
        einlage: Betrag::ZERO,
    })
    .expect("the Muster GmbH balances")
}

/// The facts of a Betriebsvermögensvergleich against a result line of a case (short names, "NIL").
fn bvv_vergleichen(eingabe: &BvvEingabe, soll: &Value, diff: &mut Vec<String>) {
    let v = match bvv(eingabe) {
        Ok(v) => v,
        Err(d) => return diff.push(format!("no BVV: difference {d}")),
    };
    for (n, x) in v.fakten() {
        let kurz = n.rsplit('.').next().unwrap();
        let kurz = if n == "BVV.profitLoss" { "profitLoss" } else { kurz };
        if let Some(e) = s(soll, kurz)
            && bvv_text(x) != e
        {
            diff.push(format!("{n}: engine {}, expected {e}", bvv_text(x)));
        }
    }
}

fn erzeugt() -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 3, 1).unwrap()
}

/// Arelle with the taxonomy 6.9 (scripts/orakel/ebilanz-pruefen.sh) over the files written for
/// the cases, once per run with DECUMA_ORAKEL=1: file name to its line ("OK ..." or
/// "ABGELEHNT ...: codes"). None without DECUMA_ORAKEL or when the oracle is not set up.
fn arelle(name: &str, xml: &str) -> Option<String> {
    if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
        return None;
    }
    let dir = crate::wurzel().join("target/ebilanz/faelle");
    std::fs::create_dir_all(&dir).ok()?;
    let f = dir.join(format!("{name}.xml"));
    std::fs::write(&f, xml).ok()?;
    let out = std::process::Command::new(crate::wurzel().join("scripts/orakel/ebilanz-pruefen.sh"))
        .arg(&f)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    crate::oracle_cache_count(&text);
    let kopf = text.lines().next().unwrap_or_default().to_string();
    // Once per run: the tool, taxonomy checksum and date, or why the oracle is skipped.
    ORAKEL_KOPF.get_or_init(|| {
        println!("e-bilanz oracle: {kopf}");
        kopf
    });
    let zeile = text
        .lines()
        .find(|l| l.starts_with("OK ") || l.starts_with("ABGELEHNT "))?;
    let zeile = zeile.replace(&format!("{}", f.display()), name);
    println!("e-bilanz oracle: {zeile}");
    Some(zeile)
}

static ORAKEL_KOPF: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// One mutation of the Muster instance: (needle, replacement), the first occurrence.
fn mutiert(xml: &str, alt: &str, neu: &str) -> String {
    assert!(xml.contains(alt), "mutation: {alt}");
    xml.replacen(alt, neu, 1)
}

/// The first monetary fact of the Bilanz in the Muster instance.
const AKTIVA: &str =
    r#"<de-gaap-ci:bs.ass contextRef="I-AKTJAHR" unitRef="EUR" decimals="2">116950.32</de-gaap-ci:bs.ass>"#;

/// A Betriebsvermögensvergleich value as the catalog writes it.
fn bvv_text(v: Option<Betrag>) -> String {
    v.map_or("NIL".into(), |b| format!("{b:.2}"))
}

fn arr_bvv_namen() -> [&'static str; 7] {
    Bvv::default().fakten().map(|(n, _)| n)
}

/// The line of a fact of the Betriebsvermögensvergleich in an instance.
fn bvv_zeile(xml: &str, n: &str) -> Option<String> {
    xml.lines()
        .find(|l| l.trim_start().starts_with(&format!("<de-gaap-ci:{n} contextRef")))
        .map(|l| l.trim().to_string())
}

/// The context of the row of the Anlagenspiegel of a position.
fn zeilen_kontext(xml: &str, pos: &str) -> String {
    let m = format!(">de-gaap-ci:{pos}</xbrldi:explicitMember>");
    xml.lines()
        .find(|l| l.contains(r#"<xbrli:context id="ANL-"#) && l.contains(&m))
        .and_then(|l| l.split('"').nth(1))
        .unwrap_or_else(|| panic!("no row {pos}"))
        .to_string()
}

/// The line of a column of a row.
fn zeilen_fakt(xml: &str, pos: &str, spalte: &str) -> String {
    let m = format!(r#"<de-gaap-ci:{spalte} contextRef="{}""#, zeilen_kontext(xml, pos));
    xml.lines()
        .find(|l| l.trim_start().starts_with(&m))
        .unwrap_or_else(|| panic!("no column {spalte} in {pos}"))
        .trim()
        .to_string()
}

/// The instance with another value in a column of a row.
fn zeile_setzen(xml: &str, pos: &str, spalte: &str, neu: &str) -> String {
    let z = zeilen_fakt(xml, pos, spalte);
    let alt = z.split('>').nth(1).unwrap().split('<').next().unwrap().to_string();
    mutiert(xml, &z, &z.replacen(&format!(">{alt}<"), &format!(">{neu}<"), 1))
}

/// The rows of the Anlagenspiegel against those of a case (a column "NIL" or an amount).
fn zeilen_vergleichen(sp: &Anlagenspiegel, soll: &[Value], diff: &mut Vec<String>) {
    for z in soll {
        let p = s(z, "zeile").unwrap_or_default();
        let Some(ist) = sp.zeilen.iter().find(|x| x.position == p) else {
            diff.push(format!("{p}: row missing"));
            continue;
        };
        for (k, v) in z
            .as_table()
            .unwrap()
            .iter()
            .filter(|(k, v)| v.is_str() && *k != "zeile")
        {
            let v = v.as_str().unwrap();
            let ok = match ist.spalten.get(k.as_str()) {
                Some(None) => v == "NIL",
                Some(Some(b)) => v.parse::<Betrag>().ok() == Some(*b),
                None => false,
            };
            if !ok {
                diff.push(format!(
                    "{p} {k}: engine {:?}, expected {v}",
                    ist.spalten.get(k.as_str())
                ));
            }
        }
    }
}

/// The Eröffnungsbilanz of the Muster GmbH on 2027-01-04 (ja-ebilanz-038): Bank 1800 to
/// gezeichnetes Kapital 2900, 25.000,00, first Wirtschaftsjahr the calendar year.
fn eroeffnung_instanz(steuernummer: &str) -> Result<String, Vec<String>> {
    eroeffnung_instanz_mit(steuernummer, &[("1800", 25000), ("2900", -25000)])
}

fn eroeffnung_instanz_mit(steuernummer: &str, salden: &[(&str, i64)]) -> Result<String, Vec<String>> {
    use decuma_erklaerung::ebilanz_xbrl::{Bilanzart, Instanz, Stammdaten, instanz};
    let saldo = |konto: &str, b: i64| decuma_erklaerung::ebilanz::Saldo {
        konto: konto.into(),
        bezeichnung: format!("Konto {konto}"),
        saldo: Betrag::from(b),
        steuerschluessel: None,
        aktiv: None,
    };
    let t = taxonomie().expect("positions");
    let l = decuma_erklaerung::ebilanz::lauf(
        &salden.iter().map(|(k, b)| saldo(k, *b)).collect::<Vec<_>>(),
        &muster_zuordnung(),
        &t,
        decuma_erklaerung::ebilanz::Vorzeichen::Position,
    )
    .expect("run");
    let d = |m, t| NaiveDate::from_ymd_opt(2027, m, t).unwrap();
    instanz(&Instanz {
        art: Bilanzart::Eroeffnungsbilanz,
        stammdaten: Stammdaten {
            name: "Muster GmbH",
            strasse: "Musterstraße 1",
            plz: "12345",
            ort: "Musterstadt",
            steuernummer,
            rechtsform: "GMBH",
            w_idnr: None,
            art_des_unternehmens: None,
            vorjahr: None,
        },
        beginn: d(1, 4),
        ende: d(12, 31),
        stichtag: d(1, 4),
        am: d(3, 1),
        lauf: &l,
        positionen: &t,
        bvv: &Bvv::default(),
        anlagen: &Anlagenspiegel::default(),
    })
}

const EB_INSTANZ: &str = "tests/fixtures/ebilanz/eroeffnung.xml";
const EB_HUELLE: &str = "tests/fixtures/elster/ebilanz-huelle-eroeffnung.xml";
const JA_HUELLE: &str = "tests/fixtures/elster/ebilanz-huelle-jahresabschluss.xml";
const EB_HUELLE_GUV: &str = "tests/fixtures/elster/ebilanz-huelle-eroeffnung-guv.xml";

/// An official test Steuernummer (ERiC-Entwicklerhandbuch, Tabelle 6-5, the first) at the test
/// Finanzamt 9198: the envelope schema takes only a real Finanzamt as Empfänger, and ERiC checks the
/// check digit.
fn st13_eb() -> String {
    format!("{}0{}", 9198, "11310010")
}

/// The ELSTER envelope of an instance of the Eröffnungsbilanz (stichtag 2027-01-04).
fn eb_huelle(xml: &str) -> String {
    huelle_zum(xml, NaiveDate::from_ymd_opt(2027, 1, 4).unwrap())
}

fn huelle_zum(xml: &str, stichtag: NaiveDate) -> String {
    use decuma_erklaerung::ebilanz_xbrl::{Absender, huelle};
    let a = Absender {
        hersteller_id: "00000",
        testmerker: Some("700000004"),
        datenlieferant: "Muster GmbH",
    };
    huelle(&a, &st13_eb(), stichtag, xml)
}

/// A fixture of the repository: each line with the synthetic Steuernummer carries the leakguard marker.
fn synthetisch(xml: &str) -> String {
    xml.lines()
        .map(|l| {
            if l.contains(&st13_eb()) {
                format!("{l}<!-- leakguard: allow (synthetic) -->\n")
            } else {
                format!("{l}\n")
            }
        })
        .collect()
}

/// The Eröffnungsbilanz (ja-ebilanz-038 to -041): golden file, GCD, report parts, contexts, values,
/// Kontennachweis, the taxonomy version, Arelle accepts it and rejects a broken sum; the pre-check
/// rejects each data set of -039.
fn eroeffnung_fall(id: &str, g: &Value, e: &Value) -> Result<(), String> {
    use decuma_erklaerung::ebilanz_xbrl::vorabpruefung;
    let xml = eroeffnung_instanz(&st13_eb()).expect("instance");
    let mut diff = vec![];
    let basis = vorabpruefung(&xml);
    if !basis.is_empty() {
        diff.push(format!("pre-check: {basis:?}"));
    }
    if id == "ja-ebilanz-041" {
        // Sachgründung: the writer refuses fixed assets (the command names the next step).
        let salden: Vec<(String, i64)> = arr(g, "buchung")
            .iter()
            .map(|x| {
                let v: i64 = s(x, "betrag").unwrap().trim_end_matches(".00").parse().unwrap();
                (
                    s(x, "konto").unwrap().to_string(),
                    if s(x, "seite") == Some("Soll") { v } else { -v },
                )
            })
            .collect();
        let salden: Vec<(&str, i64)> = salden.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        if eroeffnung_instanz_mit(&st13(), &salden).is_ok() {
            diff.push("made with fixed assets".into());
        }
    } else if id == "ja-ebilanz-038" {
        // The instance and its ELSTER envelope as golden fixtures: the format cases of
        // tests/cases/jahresabschluss/format.toml hand them to Arelle and to elster-pruefen.sh.
        crate::golden_datei(EB_INSTANZ, &synthetisch(&xml))?;
        crate::golden_datei(EB_HUELLE, &synthetisch(&eb_huelle(&xml)))?;
        crate::eric_satz("Bilanz-6.9", "eroeffnung", &eb_huelle(&xml));
        for x in arr(e, "gcd") {
            let pos = s(x, "position").unwrap();
            let ok = match (s(x, "auspraegung"), s(x, "wert")) {
                (Some(a), _) => xml.contains(&format!(
                    "<de-gcd:{pos}.{}.{a} contextRef",
                    pos.rsplit('.').next().unwrap()
                )),
                (None, Some(w)) => xml.contains(&format!(r#"<de-gcd:{pos} contextRef="D-AKTJAHR">{w}</de-gcd:{pos}>"#)),
                _ => false,
            };
            if !ok {
                diff.push(pos.to_string());
            }
        }
        let teil = |k: &str| xml.contains(&format!(r#"reportElements.{k} contextRef="D-AKTJAHR"/>"#));
        for k in arr(e, "berichtsbestandteile") {
            if !teil(k.as_str().unwrap()) {
                diff.push(format!("{k} not announced"));
            }
        }
        if teil("B") {
            diff.push("B announced beside EB".into());
        }
        for k in arr(e, "nicht_angekuendigt") {
            if teil(k.as_str().unwrap()) {
                diff.push(format!("{k} announced"));
            }
        }
        if xml.matches("<xbrli:context ").count() != 2
            || !xml.contains("<xbrli:startDate>2027-01-04</xbrli:startDate><xbrli:endDate>2027-01-04</xbrli:endDate>")
            || !xml.contains("<xbrli:instant>2027-01-04</xbrli:instant>")
        {
            diff.push("contexts".into());
        }
        for x in arr(e, "bilanz") {
            let (p, w) = (s(x, "position").unwrap(), s(x, "wert").unwrap());
            if !xml.contains(&format!(
                r#"<de-gaap-ci:{p} contextRef="I-AKTJAHR" unitRef="EUR" decimals="2">{w}</de-gaap-ci:{p}>"#
            )) {
                diff.push(format!("{p} {w}"));
            }
        }
        for x in arr(e, "kontennachweis") {
            let (k, w) = (s(x, "konto").unwrap(), s(x, "saldo").unwrap());
            if !xml.contains(&format!(r#"accountNumber contextRef="D-AKTJAHR">{k}</"#))
                || !xml.contains(&format!(
                    r#"amount contextRef="D-AKTJAHR" unitRef="EUR" decimals="2">{w}</"#
                ))
            {
                diff.push(format!("Kontennachweis {k}"));
            }
        }
        let d = |m, t| NaiveDate::from_ymd_opt(2027, m, t).unwrap();
        let v = decuma_erklaerung::ebilanz::versionen_eroeffnung(&ebilanz_regeln().0, d(1, 4), d(12, 31));
        if !v.iter().any(|x| x == decuma_erklaerung::ebilanz_xbrl::VERSION) {
            diff.push(format!("taxonomy 6.9 not allowed: {v:?}"));
        }
        // The oracle: the file accepted, a broken sum (Calculation Linkbase) rejected.
        let summe =
            r#"<de-gaap-ci:bs.ass contextRef="I-AKTJAHR" unitRef="EUR" decimals="2">25000.00</de-gaap-ci:bs.ass>"#;
        if let (Some(a), Some(b)) = (
            arelle("eroeffnung-2027", &xml),
            arelle(
                "eroeffnung-2027-summe",
                &mutiert(&xml, summe, &summe.replace("25000.00", "24000.00")),
            ),
        ) && (!a.starts_with("OK") || !b.starts_with("ABGELEHNT"))
        {
            diff.push(format!("Arelle: {a} | {b}"));
        }
    } else if id == "ja-ebilanz-053" {
        // The report parts of an opening: B, EB or both pass the own pre-check, neither is refused
        // (170405021). The writer keeps EB alone (ja-ebilanz-038).
        let gcd =
            |k: &str| format!(r#"<de-gcd:genInfo.report.id.reportElement.reportElements.{k} contextRef="D-AKTJAHR"/>"#);
        let nil = |k: &str| gcd(k).replace("/>", r#" xsi:nil="true"/>"#);
        // A component is given or NIL.
        let ohne_b = mutiert(&xml, &nil("B"), "");
        for (x, soll) in arr(g, "datensaetze").iter().zip(arr(e, "ergebnis")) {
            let teile: Vec<&str> = arr(x, "berichtsbestandteile")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let neu: String = ["B", "EB"]
                .map(|k| if teile.contains(&k) { gcd(k) } else { nil(k) })
                .concat();
            let befunde: Vec<String> = vorabpruefung(&mutiert(&ohne_b, &gcd("EB"), &neu))
                .into_iter()
                .filter(|b| !basis.contains(b))
                .collect();
            let abgelehnt = befunde.iter().any(|b| b.contains(s(soll, "fehlercode").unwrap_or("-")));
            if (s(soll, "datensatz") == Some("abgelehnt")) != abgelehnt
                || (s(soll, "datensatz") == Some("zulässig") && !befunde.is_empty())
            {
                diff.push(format!("nr {}: {befunde:?}", x["nr"]));
            }
        }
    } else if id == "ja-ebilanz-040" {
        let r = arr(e, "ergebnis");
        let bf4 = s(&r[0], "bundesfinanzamtsnummer").unwrap_or("9198");
        // Nr 1: without the Steuernummer the Eröffnungsbilanz is not made (the Commands name the next
        // step: crates/decuma-server/tests/verwaltung.rs, gruendung_fragebogen_und_eroeffnungsbilanz).
        if s(&r[0], "datensatz") == Some("nicht erzeugt") && eroeffnung_instanz(bf4).is_ok() {
            diff.push("nr 1: made with the Bundesfinanzamtsnummer".into());
        }
        // Nr 2: a Jahresabschluss never takes it.
        use decuma_erklaerung::ebilanz_xbrl::{Bilanzart, Instanz, Stammdaten, hindernisse};
        let l = decuma_erklaerung::ebilanz::Lauf {
            werte: Default::default(),
            nil: vec![],
            kontennachweis: vec![],
            auffang_konten: vec![],
            auffang_anteil: Betrag::ZERO,
            bilanzgewinn: false,
        };
        let d = |m, t| NaiveDate::from_ymd_opt(2027, m, t).unwrap();
        let h = hindernisse(&Instanz {
            art: Bilanzart::Jahresabschluss,
            stammdaten: Stammdaten {
                name: "Muster GmbH",
                strasse: "Musterstraße 1",
                plz: "12345",
                ort: "Musterstadt",
                steuernummer: bf4,
                rechtsform: "GMBH",
                w_idnr: None,
                art_des_unternehmens: None,
                vorjahr: None,
            },
            beginn: d(1, 1),
            ende: d(12, 31),
            stichtag: d(12, 31),
            am: NaiveDate::from_ymd_opt(2028, 3, 1).unwrap(),
            lauf: &l,
            positionen: &[],
            bvv: &Bvv::default(),
            anlagen: &Anlagenspiegel::default(),
        });
        if h.is_empty() {
            diff.push("nr 2: not refused".into());
        }
    } else {
        let gcd = |n: &str| format!(r#"<de-gcd:genInfo.report.id.{n} contextRef="D-AKTJAHR"/>"#);
        // Every component not announced stands as NIL in the writer's file.
        let nil = |k: &str| gcd(&format!("reportElement.reportElements.{k}")).replace("/>", r#" xsi:nil="true"/>"#);
        let faelle = [
            mutiert(&xml, &nil("GuV"), &gcd("reportElement.reportElements.GuV")),
            mutiert(&xml, &nil("BVV"), &gcd("reportElement.reportElements.BVV")),
            mutiert(
                &xml,
                r#"fiscalYearBegin contextRef="D-AKTJAHR">2027-01-04<"#,
                r#"fiscalYearBegin contextRef="D-AKTJAHR">2027-01-01<"#,
            ),
            mutiert(
                &xml,
                r#"incomeStatementendswithBalProfit contextRef="D-AKTJAHR">false<"#,
                r#"incomeStatementendswithBalProfit contextRef="D-AKTJAHR">true<"#,
            ),
            mutiert(
                &xml,
                &gcd("statementType.statementType.EB"),
                &gcd("statementType.statementType.E"),
            ),
        ];
        // Nr 1 in its envelope: the fixture the oracle rejects (170205021, format case
        // jahresabschluss.format.huelle_eroeffnung_guv).
        crate::golden_datei(EB_HUELLE_GUV, &synthetisch(&eb_huelle(&faelle[0])))?;
        for (i, (m, soll)) in faelle.iter().zip(arr(e, "ergebnis")).enumerate() {
            let neu: Vec<String> = vorabpruefung(m).into_iter().filter(|b| !basis.contains(b)).collect();
            if s(soll, "datensatz") == Some("abgelehnt") && neu.is_empty() {
                diff.push(format!("nr {}: pre-check finds nothing", i + 1));
            }
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The writer cases: the pre-check and, with the oracle, Arelle. Ok(()) when every item holds.
fn xbrl_fall(r: &Alle, id: &str, g: &Value, e: &Value) -> Result<(), String> {
    use decuma_erklaerung::ebilanz_xbrl::vorabpruefung;
    let xml = muster_instanz(r, erzeugt());
    let mut diff = vec![];
    let befund = |x: &str, teil: &str| vorabpruefung(x).iter().any(|b| b.contains(teil));
    match id {
        "ja-ebilanz-005" => {
            let nil = xml
                .lines()
                .find(|l| l.contains(r#"xsi:nil="true""#) && l.contains("unitRef"))
                .ok_or("no NIL fact")?;
            let mit = nil.replace(r#"xsi:nil="true""#, r#"xsi:nil="true" decimals="2""#);
            let m = mutiert(&xml, nil, &mit);
            if !vorabpruefung(&xml).iter().all(|b| !b.contains("NIL")) || !befund(&m, "decimals an einem NIL-Fakt") {
                diff.push("pre-check of the NIL syntax".to_string());
            }
            if let (Some(a), Some(b)) = (arelle("005-1", &xml), arelle("005-2", &m))
                && (!a.starts_with("OK") || !b.starts_with("ABGELEHNT"))
            {
                diff.push(format!("Arelle: {a} | {b}"));
            }
        }
        "ja-ebilanz-006" => {
            let faelle = [
                AKTIVA.to_string(),
                AKTIVA.replace("116950.32", "116950,32"),
                AKTIVA.replace(r#" unitRef="EUR""#, ""),
                AKTIVA.replace(r#"decimals="2""#, r#"decimals="0""#),
                AKTIVA.replace(r#"unitRef="EUR""#, r#"unitRef="USD""#),
            ];
            for (i, (f, soll)) in faelle.iter().zip(arr(e, "ergebnis")).enumerate() {
                let mut m = mutiert(&xml, AKTIVA, f);
                if i == 4 {
                    m = m.replace(
                        "</xbrli:unit>",
                        r#"</xbrli:unit><xbrli:unit id="USD"><xbrli:measure>iso4217:USD</xbrli:measure></xbrli:unit>"#,
                    );
                }
                let zulaessig = soll.get("zulaessig").and_then(Value::as_bool) == Some(true);
                let erkannt = soll.get("vom_xbrl_prozessor_erkannt").and_then(Value::as_bool) == Some(true);
                // Only what the mutation adds to the findings of the instance itself.
                let basis = vorabpruefung(&xml);
                let neu: Vec<String> = vorabpruefung(&m).into_iter().filter(|b| !basis.contains(b)).collect();
                let vorab = neu.is_empty();
                match arelle(&format!("006-{}", i + 1), &m) {
                    Some(a) => {
                        let ok = a.starts_with("OK");
                        if zulaessig != (ok && vorab) || (!zulaessig && erkannt == ok) {
                            diff.push(format!("{}: Arelle {a}, pre-check {neu:?}", i + 1));
                        }
                    }
                    // Without the oracle only what the pre-check must find.
                    None if !zulaessig && !erkannt && vorab => diff.push(format!("{}: pre-check finds nothing", i + 1)),
                    None if zulaessig && !vorab => diff.push(format!("{}: {neu:?}", i + 1)),
                    None => {}
                }
            }
        }
        "ja-ebilanz-012" => {
            let refs = xml.matches("<link:schemaRef").count();
            if Some(refs as i64) != e["anzahl_schema_referenzen"].as_integer()
                || !xml.contains("de-gcd-2025-04-01-shell.xsd")
                || !xml.contains("de-gaap-ci-2025-04-01-shell-fiscal.xsd")
            {
                diff.push(format!("{refs} schema references"));
            }
            diff.push("nr 1: the MicroBilG entry schema is not built (the Muster GmbH sets up Bilanz and GuV in the form of the kleine Kapitalgesellschaft)".into());
        }
        "ja-ebilanz-013" => {
            crate::golden("ebilanz-muster-gmbh-2026.xml", &xml.replace(&st13(), "STEUERNUMMER"))?;
            // The same file in its envelope: format case jahresabschluss.format.huelle_jahresabschluss.
            let stichtag = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
            let huelle = huelle_zum(&xml.replace(&st13(), &st13_eb()), stichtag);
            crate::golden_datei(JA_HUELLE, &synthetisch(&huelle))?;
            // Two contexts of the Bilanz and the GuV, and one per row of the Anlagenspiegel.
            let kontexte = xml.matches("<xbrli:context ").count() - xml.matches(r#"<xbrli:context id="ANL-"#).count();
            if kontexte != 2
                || !xml
                    .contains("<xbrli:startDate>2026-01-01</xbrli:startDate><xbrli:endDate>2026-12-31</xbrli:endDate>")
                || !xml.contains("<xbrli:instant>2026-12-31</xbrli:instant>")
                || !vorabpruefung(&xml).iter().all(|b| !b.contains("Kontext"))
            {
                diff.push(format!("{kontexte} contexts"));
            }
            if let Some(a) = arelle("muster-gmbh-2026", &xml)
                && !a.starts_with("OK")
            {
                diff.push(format!("Arelle: {a}"));
            }
        }
        "ja-ebilanz-014" => {
            for x in arr(e, "gcd") {
                let pos = s(x, "position").unwrap();
                let ok = match (s(x, "auspraegung"), s(x, "wert")) {
                    (Some(a), _) => {
                        xml.contains(&format!("<de-gcd:{pos}.")) && xml.contains(&format!(".{a} contextRef"))
                    }
                    (None, Some(w)) => {
                        xml.contains(&format!(r#"<de-gcd:{pos} contextRef="D-AKTJAHR">{w}</de-gcd:{pos}>"#))
                    }
                    _ => false,
                };
                if !ok {
                    diff.push(pos.to_string());
                }
            }
            for n in arr(e, "nicht_im_datensatz").iter().filter_map(Value::as_str) {
                if xml.contains(&format!("de-gcd:{n}")) {
                    diff.push(format!("{n} written"));
                }
            }
            for b in arr(e, "berichtsbestandteile") {
                let b = b.as_str().unwrap().split(' ').next().unwrap();
                if !xml.contains(&format!(r#"reportElements.{b} contextRef="D-AKTJAHR"/>"#)) {
                    diff.push(format!("Berichtsbestandteil {b} not announced (not derived)"));
                }
            }
        }
        "ja-ebilanz-015" => {
            use decuma_erklaerung::ebilanz_xbrl::{Instanz, Stammdaten, hindernisse};
            let l = decuma_erklaerung::ebilanz::Lauf {
                werte: Default::default(),
                nil: vec![],
                kontennachweis: vec![],
                auffang_konten: vec![],
                auffang_anteil: Betrag::ZERO,
                bilanzgewinn: false,
            };
            let d = |y, m, t| NaiveDate::from_ymd_opt(y, m, t).unwrap();
            let fall = |st: &str, stichtag: NaiveDate, am: NaiveDate| {
                hindernisse(&Instanz {
                    art: decuma_erklaerung::ebilanz_xbrl::Bilanzart::Jahresabschluss,
                    stammdaten: Stammdaten {
                        name: "Muster GmbH",
                        strasse: "Musterstraße 1",
                        plz: "12345",
                        ort: "Musterstadt",
                        steuernummer: st,
                        rechtsform: "GMBH",
                        w_idnr: None,
                        art_des_unternehmens: None,
                        vorjahr: None,
                    },
                    beginn: d(2026, 1, 1),
                    ende: d(2026, 12, 31),
                    stichtag,
                    am,
                    lauf: &l,
                    positionen: &[],
                    bvv: &Bvv::default(),
                    anlagen: &Anlagenspiegel::default(),
                })
            };
            let r = [
                fall("", d(2026, 12, 31), erzeugt()),
                fall(&st13(), d(2026, 12, 31), d(2026, 12, 31)),
                fall(&st13(), d(2026, 11, 30), erzeugt()),
            ];
            for (i, h) in r.iter().enumerate() {
                if h.is_empty() {
                    diff.push(format!("nr {}: not refused", i + 1));
                }
            }
            diff.push(
                "nr 4: the Fertigstellungsstatus vorläufig is not offered; the writer makes final data sets only"
                    .into(),
            );
        }
        "ja-ebilanz-016" => {
            let t = taxonomie().unwrap();
            let namen: std::collections::BTreeSet<&str> = t.iter().map(|p| p.name.as_str()).collect();
            for l in xml
                .lines()
                .filter(|l| l.trim_start().starts_with("<de-gaap-ci:") && !l.contains("detailedInformation"))
            {
                let n = l
                    .trim_start()
                    .trim_start_matches("<de-gaap-ci:")
                    .split(' ')
                    .next()
                    .unwrap();
                if !namen.contains(n)
                    && !n.starts_with("BVV.")
                    && !decuma_erklaerung::ebilanz_teile::spalten().any(|c| c == n)
                {
                    diff.push(format!("{n}: not a position of the rule data"));
                }
            }
        }
        "ja-ebilanz-017" => {
            let ohne_ks: String = xml
                .lines()
                .filter(|l| !l.contains("detailedInformation.accountBalances"))
                .map(|l| format!("{l}\n"))
                .collect();
            let ohne_ankuendigung = ohne_ks.replace(
                r#"<de-gcd:genInfo.report.id.reportElement.reportElements.KS contextRef="D-AKTJAHR"/>"#,
                "",
            );
            let checks = [
                (
                    2,
                    befund(&ohne_ks, "Berichtsbestandteil KS angekündigt ohne werthaltige Position"),
                ),
                (3, befund(&ohne_ankuendigung, "transmissionNotYetPossible")),
                (
                    4,
                    befund(
                        &xml.replace(
                            r#"<de-gcd:genInfo.report.id.reportElement.reportElements.BVV contextRef="D-AKTJAHR"/>"#,
                            "",
                        ),
                        "BVV fehlt",
                    ),
                ),
            ];
            for (nr, ok) in checks {
                if !ok {
                    diff.push(format!("nr {nr}: not found by the pre-check"));
                }
            }
            // Nr 1: table facts of an Anlagenspiegel that is not announced.
            let ohne_bal = xml.replace(
                r#"<de-gcd:genInfo.report.id.reportElement.reportElements.BAL contextRef="D-AKTJAHR"/>"#,
                "",
            );
            if !befund(&ohne_bal, "BAL nicht angekündigt, aber übermittelt") {
                diff.push("nr 1: not found by the pre-check".into());
            }
        }
        "ja-ebilanz-019" => {
            let entity = format!(
                r#"<xbrli:identifier scheme="http://www.rzf-nrw.de/Steuernummer">{}</xbrli:identifier>"#,
                st13()
            );
            let m = [
                ("doppelt", mutiert(&xml, AKTIVA, &format!("{AKTIVA}{AKTIVA}"))),
                (
                    "Kontext",
                    xml.replace(
                        "<xbrli:unit ",
                        &format!(r#"<xbrli:context id="X"><xbrli:entity>{entity}</xbrli:entity><xbrli:period><xbrli:instant>2026-06-30</xbrli:instant></xbrli:period></xbrli:context><xbrli:unit "#),
                    ),
                ),
                ("entity", mutiert(&xml, &entity, &entity.replace(&st13(), &"8".repeat(13)))),
                (
                    "GCD-Mussfeld",
                    xml.lines().filter(|l| !l.contains("genInfo.company.id.name")).map(|l| format!("{l}\n")).collect(),
                ),
            ];
            for (i, (teil, x)) in m.iter().enumerate() {
                if !befund(x, teil) {
                    diff.push(format!("{teil}: not found by the pre-check"));
                }
                if let Some(a) = arelle(&format!("019-{}", i + 1), x)
                    && !a.starts_with("OK")
                {
                    diff.push(format!("{teil}: Arelle finds it ({a})"));
                }
            }
            let _ = g;
        }
        "ja-ebilanz-021" => {
            let l = muster_lauf(false);
            let w = |k: &str| l.werte.get(k).copied().unwrap_or_default();
            if b(g, "eigenkapital_ende") != Some(w("bs.eqLiab.equity"))
                || b(g, "jahresueberschuss_guv") != Some(w("is.netIncome"))
            {
                diff.push("the books do not give the equity or the result of the case".into());
            }
            let v = muster_bvv(&l);
            for (p, (n, ist)) in arr(e, "positionen").iter().zip(v.fakten()) {
                if s(p, "name") != Some(n) || bvv_text(ist) != s(p, "wert").unwrap_or_default() {
                    diff.push(format!("{n}: engine {}", bvv_text(ist)));
                }
            }
            // In the instance: the facts in the Zeitraumkontext, the value or NIL, never EStG6b.
            for (n, ist) in v.fakten() {
                let zeile = bvv_zeile(&xml, n).ok_or(format!("{n} not written"))?;
                let soll = match ist {
                    Some(b) => format!(r#"decimals="2">{b:.2}<"#),
                    None => r#"xsi:nil="true"/>"#.to_string(),
                };
                if !zeile.contains(&soll) || !zeile.contains(r#"contextRef="D-AKTJAHR""#) {
                    diff.push(format!("{n}: {zeile}"));
                }
            }
            if xml.contains("BVV.profitLoss.EStG6b") {
                diff.push("EStG6b written for a GmbH".into());
            }
            if !vorabpruefung(&xml).is_empty() {
                diff.push(format!("pre-check {:?}", vorabpruefung(&xml)));
            }
        }
        "ja-ebilanz-022" => {
            for (c, soll) in arr(g, "gesellschaften").iter().zip(arr(e, "ergebnis")) {
                let z = |k: &str| b(c, k).unwrap_or_default();
                let v = bvv(&BvvEingabe {
                    ende: z("eigenkapital_ende"),
                    jahresueberschuss: z("jahresueberschuss_guv"),
                    vorjahr: z("eigenkapital_ende_vorjahr"),
                    kapitalanpassung: z("kapitalanpassung_nach_angabe_der_person"),
                    ausschuettung: z("ausschuettung_beschlossen_im_jahr"),
                    einlage: z("zuzahlung_in_die_kapitalruecklage"),
                })
                .map_err(|d| format!("nr {}: difference {d}", s(soll, "nr").unwrap_or("?")))?;
                for (k, ist) in [
                    ("profitLoss", Some(v.ergebnis)),
                    ("assetsCurrentYear", Some(v.ende)),
                    ("assetsPreviousYear", v.vorjahr_summe),
                    ("assets", v.vorjahr),
                    ("capAdjustments", v.kapitalanpassung),
                    ("withdrawalDistrib", v.ausschuettung),
                    ("contribution", v.einlage),
                ] {
                    if bvv_text(ist) != s(soll, k).unwrap_or_default() {
                        diff.push(format!("{k}: engine {}", bvv_text(ist)));
                    }
                }
            }
        }
        "ja-ebilanz-023" => {
            let ohne = xml.replace(
                r#"<de-gcd:genInfo.report.id.reportElement.reportElements.BVV contextRef="D-AKTJAHR"/>"#,
                "",
            );
            if !xml.contains(r#"reportElements.BVV contextRef="D-AKTJAHR"/>"#) || !befund(&ohne, "BVV") {
                diff.push("the Betriebsvermögensvergleich is not announced with the GuV".into());
            }
            for p in arr(e, "pflichtpositionen") {
                if bvv_zeile(&xml, p.as_str().unwrap()).is_none_or(|z| !z.contains(r#"contextRef="D-AKTJAHR""#)) {
                    diff.push(format!("{p}: not in the Zeitraumkontext"));
                }
            }
            // A Mussfeld without a value is NIL, never 0,00.
            if bvv_zeile(&xml, "BVV.profitLoss.contribution")
                .is_none_or(|z| z.contains("0.00") || !z.contains("xsi:nil"))
            {
                diff.push("a Mussfeld without a value is not NIL".into());
            }
            if !vorabpruefung(&xml).is_empty() {
                diff.push(format!("pre-check {:?}", vorabpruefung(&xml)));
            }
        }
        "ja-ebilanz-024" => {
            let rest = |x: &str, n: &str| bvv_zeile(x, n).unwrap();
            let ohne = |n: &str| mutiert(&xml, &rest(&xml, n), "");
            let nur_nil = arr_bvv_namen().iter().fold(xml.clone(), |x, n| {
                let z = rest(&x, n);
                mutiert(
                    &x,
                    &z,
                    &format!(r#"<de-gaap-ci:{n} contextRef="D-AKTJAHR" unitRef="EUR" xsi:nil="true"/>"#),
                )
            });
            let mit_6b = mutiert(
                &xml,
                &rest(&xml, "BVV.profitLoss.contribution"),
                &format!(
                    "{}\n  {}",
                    rest(&xml, "BVV.profitLoss.contribution"),
                    r#"<de-gaap-ci:BVV.profitLoss.EStG6b contextRef="D-AKTJAHR" unitRef="EUR" xsi:nil="true"/>"#
                ),
            );
            let wert = |x: &str, n: &str, neu: &str| {
                let z = rest(x, n);
                let alt = z.split('>').nth(1).unwrap().split('<').next().unwrap().to_string();
                mutiert(x, &z, &z.replacen(&format!(">{alt}<"), &format!(">{neu}<"), 1))
            };
            let abw = wert(&xml, "BVV.profitLoss", "42000.00");
            let ende = wert(&abw, "BVV.profitLoss.assetsCurrentYear", "77000.00");
            let vor = wert(
                &wert(&xml, "BVV.profitLoss.assetsPreviousYear.assets", "30000.00"),
                "BVV.profitLoss.assetsPreviousYear",
                "30000.00",
            );
            let faelle = [
                (
                    ohne("BVV.profitLoss.assetsPreviousYear.assets"),
                    "BVV.profitLoss.assetsPreviousYear.assets: Mussfeld fehlt",
                    None,
                ),
                (nur_nil, "BVV angekündigt ohne werthaltige Position", None),
                (mit_6b, "EStG6b", None),
                (abw, "ungleich Jahresüberschuss der GuV", Some(true)),
                (ende, "ungleich Eigenkapital der Bilanz", Some(false)),
                (vor, "ungleich Betriebsvermögen am Ende", Some(true)),
            ];
            for (i, (x, teil, erkannt)) in faelle.iter().enumerate() {
                if !befund(x, teil) {
                    diff.push(format!(
                        "nr {}: the pre-check does not find '{teil}': {:?}",
                        i + 1,
                        vorabpruefung(x)
                    ));
                }
                if let (Some(a), Some(soll)) = (arelle(&format!("024-{}", i + 1), x), erkannt)
                    && a.starts_with("ABGELEHNT") != *soll
                {
                    diff.push(format!("nr {}: Arelle {a}", i + 1));
                }
            }
            // Nr 6 stops in the engine: no amount balances it, the difference is named.
            let eingabe = BvvEingabe {
                ende: Betrag::new(7719401, 2),
                jahresueberschuss: Betrag::new(4219401, 2),
                vorjahr: Betrag::from(30000),
                kapitalanpassung: Betrag::ZERO,
                ausschuettung: Betrag::ZERO,
                einlage: Betrag::ZERO,
            };
            if bvv(&eingabe) != Err(Betrag::from(5000)) {
                diff.push(format!("nr 6: engine {:?}", bvv(&eingabe)));
            }
        }
        "ja-ebilanz-025" => {
            let sp = spiegel_von(r, &muster_anlagen(), Sofortart::Regular, false);
            zeilen_vergleichen(&sp, arr(e, "zeilen"), &mut diff);
            let z = |p: &str, k: &str| {
                sp.zeilen
                    .iter()
                    .find(|z| z.position == p)
                    .and_then(|z| z.spalten.get(k).copied().flatten())
            };
            let o = e["ohne_abgang_im_jahr_des_sofortabzugs"].clone();
            let gwg = "bs.ass.fixAss.tan.otherEquipm.gwg";
            if z(gwg, "gross") != b(&o, "gross_gwg")
                || z(gwg, "accDepr") != b(&o, "accDepr_gwg")
                || z(WURZEL, "gross") != b(&o, "gross_oberzeilen")
                || z(WURZEL, "accDepr") != b(&o, "accDepr_oberzeilen")
            {
                diff.push("rows without the disposal of the GWG".into());
            }
            if sp
                .zeilen
                .iter()
                .any(|z| MUSS.iter().any(|k| !z.spalten.contains_key(k)))
            {
                diff.push("a row without its 17 Pflichtfelder".into());
            }
            let l = muster_lauf(false);
            for (p, all, bil) in abgleich(&sp, &l.werte) {
                diff.push(format!("{p}: book value {all}, Bilanz {bil}"));
            }
            if let Some(a) = arelle("025", &xml)
                && !a.starts_with("OK")
            {
                diff.push(format!("Arelle: {a}"));
            }
        }
        "ja-ebilanz-026" => {
            let mut a = anlage("A", "0690", "anlage", 6000, "2024-01-01", Some(5));
            a.abgang = Some("2026-06-30".parse().unwrap());
            a.zeitanteil = Some(decuma_abschluss::afa::Zeitanteil::MonateMitAbgangsmonat);
            let bb = anlage("B", "0690", "anlage", 4000, "2026-07-01", Some(4));
            let sp = spiegel_von(r, &[a, bb], Sofortart::Regular, false);
            let office = "bs.ass.fixAss.tan.otherEquipm.office";
            let ist = |k: &str| {
                sp.zeilen
                    .iter()
                    .find(|z| z.position == office)
                    .and_then(|z| z.spalten.get(k).copied().flatten())
            };
            for (k, _) in e.as_table().unwrap().iter().filter(|(_, v)| v.is_str()) {
                if let Some(soll) = b(e, k)
                    && ist(k) != Some(soll)
                    && !k.starts_with("restbuchwert")
                {
                    diff.push(format!("{k}: engine {:?}, expected {soll}", ist(k)));
                }
            }
            if ist("gross.release").zip(ist("accDepr.release")).map(|(x, y)| x - y) != b(e, "restbuchwert_des_abgangs")
            {
                diff.push("book value of the disposal".into());
            }
            if sp
                .zeilen
                .iter()
                .any(|z| z.spalten.contains_key("restbuchwert") || z.spalten.contains_key("proceeds"))
            {
                diff.push("the residual book value or the proceeds are a column".into());
            }
        }
        "ja-ebilanz-027" => {
            let sofort = anlage("Bürostuhl", "0670", "gwg", 600, "2026-05-12", None);
            let mut pool = anlage("Sammelposten 2026", "0675", "sammelposten", 900, "2026-03-01", None);
            // A leaving asset does not reduce the pool (§ 6 Abs. 2a Satz 3 EStG): no disposal in the row.
            pool.abgang = Some("2026-09-30".parse().unwrap());
            let sp = spiegel_von(r, &[sofort.clone(), pool.clone()], Sofortart::Regular, false);
            let l = muster_lauf(false);
            let mut bilanz = l.werte.clone();
            bilanz.retain(|k, _| !k.starts_with("bs.ass.fixAss"));
            for p in [
                "bs.ass.fixAss",
                "bs.ass.fixAss.tan",
                "bs.ass.fixAss.tan.otherEquipm",
                "bs.ass.fixAss.tan.otherEquipm.gwgsammelposten",
            ] {
                bilanz.insert(p.into(), Betrag::from(720));
            }
            for (x, soll) in [(1, &arr(e, "ergebnis")[0]), (2, &arr(e, "ergebnis")[1])] {
                let z = sp.zeilen.iter().find(|z| Some(z.position.as_str()) == s(soll, "zeile"));
                let Some(z) = z else {
                    diff.push(format!("nr {x}: row missing"));
                    continue;
                };
                for (k, v) in soll.as_table().unwrap().iter().filter(|(_, v)| v.is_str()) {
                    if k == "zeile" || k == "bilanzposition" {
                        continue;
                    }
                    if z.spalten.get(k.as_str()).copied().flatten() != v.as_str().and_then(|v| v.parse().ok()) {
                        diff.push(format!("nr {x} {k}: engine {:?}", z.spalten.get(k.as_str())));
                    }
                }
                if z.spalten.contains_key("gross.release") {
                    diff.push(format!("nr {x}: disposal shown"));
                }
            }
            for p in arr(e, "oberzeilen") {
                if !sp.zeilen.iter().any(|z| Some(z.position.as_str()) == p.as_str()) {
                    diff.push(format!("{p}: row of the sums missing"));
                }
            }
            for (p, all, bil) in abgleich(&sp, &bilanz) {
                diff.push(format!("{p}: book value {all}, Bilanz {bil}"));
            }
            // The two open fields are settings of the rule data; both variants write a data set that
            // the pre-check and the oracle accept.
            for (nr, art, abgang) in [
                (1, Sofortart::Regular, false),
                (2, Sofortart::Misc, false),
                (3, Sofortart::Regular, true),
            ] {
                let x = muster_instanz_mit(r, erzeugt(), false, art, abgang);
                if !vorabpruefung(&x).is_empty() {
                    diff.push(format!("variant {nr}: {:?}", vorabpruefung(&x)));
                }
                if let Some(a) = arelle(&format!("027-{nr}"), &x)
                    && !a.starts_with("OK")
                {
                    diff.push(format!("variant {nr}: Arelle {a}"));
                }
            }
            let misc = muster_instanz_mit(r, erzeugt(), false, Sofortart::Misc, false);
            if !misc.contains("accDepr.DeprPeriod.misc contextRef")
                || misc.contains("accDepr.DeprPeriod.regular contextRef=\"ANL-3\" unitRef=\"EUR\" decimals")
            {
                diff.push("the Abschreibungsart setting does not move the amount".into());
            }
        }
        "ja-ebilanz-028" => {
            let ohne = muster_instanz_mit(r, erzeugt(), true, Sofortart::Regular, false);
            let sp = spiegel_von(r, &[], Sofortart::Regular, false);
            let z = &sp.zeilen;
            if z.len() as i64 != e["anzahl_zeilen"].as_integer().unwrap() || z[0].position != s(e, "zeile").unwrap() {
                diff.push(format!("{} rows", z.len()));
            }
            let nil: Vec<&str> = z[0]
                .spalten
                .iter()
                .filter(|(_, v)| v.is_none())
                .map(|(k, _)| *k)
                .collect();
            let mut soll: Vec<&str> = arr(e, "als_nil").iter().filter_map(Value::as_str).collect();
            soll.sort();
            let mut ist = nil.clone();
            ist.sort();
            if ist != soll || z[0].spalten.get("all").copied().flatten() != b(e, "all") {
                diff.push(format!("columns {ist:?}"));
            }
            for n in arr(e, "nicht_im_datensatz").iter().filter_map(Value::as_str) {
                if z[0].spalten.contains_key(n) {
                    diff.push(format!("{n} written"));
                }
            }
            if !ohne.contains(r#"reportElements.BAL contextRef="D-AKTJAHR"/>"#) || !vorabpruefung(&ohne).is_empty() {
                diff.push(format!("not announced or findings {:?}", vorabpruefung(&ohne)));
            }
            // Other outputs: all NIL although announced; NIL without the announcement.
            let wert = zeilen_fakt(&ohne, WURZEL, "all");
            let nur_nil = mutiert(
                &ohne,
                &wert,
                &format!(
                    r#"<de-gaap-ci:all contextRef="{}" unitRef="EUR" xsi:nil="true"/>"#,
                    zeilen_kontext(&ohne, WURZEL)
                ),
            );
            let ohne_ankuendigung = ohne.replace(
                r#"<de-gcd:genInfo.report.id.reportElement.reportElements.BAL contextRef="D-AKTJAHR"/>"#,
                "",
            );
            if !befund(&nur_nil, "BAL angekündigt ohne werthaltige Position") {
                diff.push("nr 1: not found by the pre-check".into());
            }
            if !befund(&ohne_ankuendigung, "BAL nicht angekündigt, aber übermittelt") {
                diff.push("nr 2: not found by the pre-check".into());
            }
            if let Some(a) = arelle("028", &ohne)
                && !a.starts_with("OK")
            {
                diff.push(format!("Arelle: {a}"));
            }
        }
        "ja-ebilanz-029" => {
            let office = "bs.ass.fixAss.tan.otherEquipm.office";
            let parent = "bs.ass.fixAss.tan.otherEquipm";
            let basis = vorabpruefung(&xml);
            let nr2 = [("gross.addition", "3700.00"), ("gross", "6100.00"), ("all", "3400.00")]
                .iter()
                .fold(xml.clone(), |x, (k, v)| zeile_setzen(&x, parent, k, v));
            let bil = mutiert(
                &xml,
                r#"<de-gaap-ci:bs.ass.fixAss.tan.otherEquipm.office contextRef="I-AKTJAHR" unitRef="EUR" decimals="2">3300.00<"#,
                r#"<de-gaap-ci:bs.ass.fixAss.tan.otherEquipm.office contextRef="I-AKTJAHR" unitRef="EUR" decimals="2">3000.00<"#,
            );
            let faelle = [
                (zeile_setzen(&xml, office, "all", "3400.00"), "Spalte all"),
                (nr2, "Summe der Unterzeilen"),
                (bil, "Spalte all"),
                (
                    zeile_setzen(&xml, office, "all_Prev_period", "1500.00"),
                    "Spalte all_Prev_period",
                ),
            ];
            for (i, ((x, teil), soll)) in faelle.iter().zip(arr(g, "datensaetze")).enumerate() {
                let neu: Vec<String> = vorabpruefung(x).into_iter().filter(|f| !basis.contains(f)).collect();
                if !neu.iter().any(|f| f.contains(teil)) {
                    diff.push(format!("nr {}: the pre-check does not find '{teil}': {neu:?}", i + 1));
                }
                let erkannt = soll.get("vom_xbrl_prozessor_erkannt").and_then(Value::as_bool) == Some(true);
                // Nr 3: in a whole instance a single changed Bilanz position also breaks the sums of
                // the Bilanz, which Arelle finds; the tie to the Anlagenspiegel is the pre-check's.
                if let Some(a) = arelle(&format!("029-{}", i + 1), x)
                    && i != 2
                    && a.starts_with("ABGELEHNT") != erkannt
                {
                    diff.push(format!("nr {}: Arelle {a}", i + 1));
                }
            }
        }
        "ja-ebilanz-030" => {
            let office = "bs.ass.fixAss.tan.otherEquipm.office";
            let k = zeilen_kontext(&xml, office);
            let zeile = xml
                .lines()
                .find(|l| l.contains(&format!(r#"<xbrli:context id="{k}""#)))
                .unwrap()
                .to_string();
            let aendern = |alt: &str, neu: &str| {
                assert!(zeile.contains(alt), "{alt}");
                mutiert(&xml, &zeile, &zeile.replacen(alt, neu, 1))
            };
            let segment = mutiert(&xml, &zeile, &zeile.replace("scenario>", "segment>"));
            let taxtrans = r#"<xbrldi:explicitMember dimension="de-gaap-ci:dim_taxTrans">de-gaap-ci:dim_taxBal</xbrldi:explicitMember>"#;
            let faelle = [
                (xml.clone(), ""),
                (segment, "im segment"),
                (aendern(taxtrans, ""), "Überleitung fehlt"),
                (
                    aendern(&format!("de-gaap-ci:{office}<"), "de-gaap-ci:bs.ass.currAss<"),
                    "Anlagevermögen",
                ),
                (
                    aendern(
                        "<xbrli:startDate>2026-01-01</xbrli:startDate><xbrli:endDate>2026-12-31</xbrli:endDate>",
                        "<xbrli:instant>2026-12-31</xbrli:instant>",
                    ),
                    "Stichtagskontext",
                ),
                (aendern("dim_taxBal<", "dim_comBal<"), "nur Steuerbilanzwerte"),
            ];
            let basis = vorabpruefung(&xml);
            for ((i, (x, teil)), soll) in faelle.iter().enumerate().zip(arr(e, "ergebnis")) {
                let neu: Vec<String> = vorabpruefung(x).into_iter().filter(|f| !basis.contains(f)).collect();
                let zulaessig = soll.get("zulaessig").and_then(Value::as_bool) == Some(true);
                if zulaessig != neu.is_empty() || (!zulaessig && !neu.iter().any(|f| f.contains(teil))) {
                    diff.push(format!("nr {}: pre-check {neu:?}", i + 1));
                }
                let erkannt = soll.get("vom_xbrl_prozessor_erkannt").and_then(Value::as_bool) == Some(true);
                if let Some(a) = arelle(&format!("030-{}", i + 1), x)
                    && (a.starts_with("OK") != zulaessig && a.starts_with("OK") != !erkannt)
                {
                    diff.push(format!("nr {}: Arelle {a}", i + 1));
                }
            }
        }
        // Only the official check decides (stage 3, without sending); the product never says the file passed
        // it. Without the library the line says so; a rejection fails the case.
        "ja-ebilanz-020" => {
            if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
                return Err(crate::katalog_rechnungen::OHNE_ORAKEL.into());
            }
            let datei = crate::wurzel().join("target/orakel/ja-ebilanz-020.xml");
            let stichtag = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
            std::fs::create_dir_all(datei.parent().unwrap()).map_err(|x| x.to_string())?;
            std::fs::write(&datei, huelle_zum(&xml.replace(&st13(), &st13_eb()), stichtag))
                .map_err(|x| x.to_string())?;
            let out = std::process::Command::new(crate::wurzel().join("scripts/orakel/eric-pruefen.sh"))
                .env("DECUMA_HEUTE", "2027-04-15")
                .arg(&datei)
                .output()
                .map_err(|x| x.to_string())?;
            let text = String::from_utf8_lossy(&out.stdout);
            crate::stufe3_zeilen(&text);
            let ohne = text.contains("skipped (needs Hersteller-ID)");
            if !ohne && !text.contains(&format!("OK {}", datei.display())) {
                diff.push(text.trim().to_string());
            }
        }
        // The count of the Mussfelder the writer takes care of, by module and report part, and that the file
        // holds each GCD one; UKV and MicroBilG are not built.
        // The recorded master data of the GCD module have a value, the rest is NIL.
        "ja-ebilanz-055" => {
            use decuma_erklaerung::ebilanz_xbrl::{Bilanzart, Instanz, Stammdaten, instanz};
            let l = decuma_erklaerung::ebilanz::Lauf {
                werte: Default::default(),
                nil: vec![],
                kontennachweis: vec![],
                auffang_konten: vec![],
                auffang_anteil: Betrag::ZERO,
                bilanzgewinn: false,
            };
            for (x, soll) in arr(g, "datensaetze").iter().zip(arr(e, "ergebnis")) {
                let d = |v: &Value| v.as_str().and_then(|x| x.parse::<NaiveDate>().ok()).unwrap();
                let wj = arr(x, "wirtschaftsjahr");
                let eb = s(x, "bilanzart") == Some("EB");
                let vor = arr(x, "vorjahr");
                let leer = |k| s(x, k).filter(|v| !v.is_empty());
                let i = Instanz {
                    art: if eb {
                        Bilanzart::Eroeffnungsbilanz
                    } else {
                        Bilanzart::Jahresabschluss
                    },
                    stammdaten: Stammdaten {
                        name: "Muster GmbH",
                        strasse: s(x, "strasse").unwrap(),
                        plz: "12345",
                        ort: "Musterstadt",
                        steuernummer: &st13(),
                        rechtsform: "GMBH",
                        w_idnr: leer("w_idnr"),
                        art_des_unternehmens: leer("art_des_unternehmens"),
                        vorjahr: (vor.len() == 2).then(|| (d(&vor[0]), d(&vor[1]))),
                    },
                    beginn: d(&wj[0]),
                    ende: d(&wj[1]),
                    stichtag: d(if eb { &wj[0] } else { &wj[1] }),
                    am: NaiveDate::from_ymd_opt(2028, 3, 1).unwrap(),
                    lauf: &l,
                    positionen: &[],
                    bvv: &Bvv::default(),
                    anlagen: &Anlagenspiegel::default(),
                };
                let xml = instanz(&i).map_err(|h| h.join(" "))?;
                for (k, v) in soll.as_table().unwrap() {
                    let Some(v) = v.as_str() else { continue };
                    let ok = if v == "NIL" {
                        xml.contains(&format!(r#".{k} contextRef="D-AKTJAHR" xsi:nil="true"/>"#))
                    } else {
                        xml.contains(&format!(r#".{k} contextRef="D-AKTJAHR">{v}</de-gcd:"#))
                    };
                    if !ok {
                        diff.push(format!("{:?} {k}: expected {v}", x["nr"]));
                    }
                }
                if !xml.contains(r#"companyId.STID contextRef="D-AKTJAHR" xsi:nil="true"/>"#)
                    || !xml.contains(r#"shareholder.name contextRef="D-AKTJAHR" xsi:nil="true"/>"#)
                {
                    diff.push(format!("{:?}: shareholder or STID", x["nr"]));
                }
            }
        }
        "ja-ebilanz-054" => {
            // Only a Sonderbilanz gives these two a value (onlyPermittedForSoBil_ErgBil, Leitfaden B.17): NIL here,
            // and no Konto leads to them.
            for n in ["bs.ass.currAss.receiv.colEntity", "bs.eqLiab.liab.colEntity"] {
                if !xml.contains(&format!(
                    r#"<de-gaap-ci:{n} contextRef="I-AKTJAHR" unitRef="EUR" xsi:nil="true"/>"#
                )) {
                    diff.push(format!("{n} not NIL"));
                }
                for kr in ["skr04", "skr03"] {
                    let alle = abschluss("ebilanz", 2026).ok_or("rule data")?;
                    let z = decuma_erklaerung::ebilanz::regeldaten(&alle, kr)
                        .ok_or("rule data")?
                        .zuordnung;
                    if z.iter().any(|z| z.soll == n || z.haben == n) {
                        diff.push(format!("{kr}: a Konto leads to {n}"));
                    }
                }
            }
            use decuma_erklaerung::ebilanz_xbrl::GCD_MUSS;
            if e["gcd_mussfelder"].as_integer() != Some(GCD_MUSS.len() as i64) {
                diff.push(format!("GCD: {}", GCD_MUSS.len()));
            }
            for n in GCD_MUSS.iter().filter(|n| !xml.contains(&format!("<de-gcd:{n}"))) {
                diff.push(format!("{n} not in the file"));
            }
            let t = taxonomie().ok_or("positions")?;
            for (teil, anfang) in [
                ("Bilanz", "bs."),
                ("GuV Gesamtkostenverfahren", "is."),
                ("Ergebnisverwendung", "incomeUse"),
            ] {
                let x = arr(e, "gaap")
                    .iter()
                    .find(|x| s(x, "berichtsteil") == Some(teil))
                    .ok_or("berichtsteil")?;
                let soll = x["mussfelder"].as_integer().unwrap() + x["summenmussfelder"].as_integer().unwrap();
                let muss: Vec<&str> = t
                    .iter()
                    .filter(|p| p.mussfeld && p.name.starts_with(anfang))
                    .map(|p| p.name.as_str())
                    .collect();
                if muss.len() as i64 != soll {
                    diff.push(format!("{teil}: {} of {soll}", muss.len()));
                }
                if anfang != "incomeUse" {
                    for n in muss.iter().filter(|n| !xml.contains(&format!("<de-gaap-ci:{n} "))) {
                        diff.push(format!("{n} not in the file"));
                    }
                }
            }
            for n in arr(e, "nicht_im_datensatz").iter().filter_map(Value::as_str) {
                if xml.contains(&format!("de-gcd:{n}")) {
                    diff.push(format!("{n} written"));
                }
            }
        }
        _ => return Err("no runner".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

fn ebilanz_fall(r: &Alle, f: &Value) -> Result<(), String> {
    use decuma_erklaerung::ebilanz::{self as eb, Fehler, Saldo};
    let id = s(f, "id").unwrap_or_default();
    let g = f.get("gegeben").ok_or("gegeben")?;
    let leer = Value::Table(Default::default());
    let e = f.get("erwartet").unwrap_or(&leer);
    let (versionen, zuordnung, auffang) = ebilanz_regeln();
    let saldo = |konto: &str, b: Betrag, key: Option<&str>| Saldo {
        konto: konto.into(),
        bezeichnung: konto.into(),
        saldo: b,
        steuerschluessel: key.map(Into::into),
        aktiv: None,
    };
    let mut diff = vec![];
    match id {
        "ja-ebilanz-001" | "ja-ebilanz-004" => {
            let Some(t) = taxonomie() else {
                return Err(crate::katalog_rechnungen::OHNE_ORAKEL.into());
            };
            let l = eb::lauf(&muster_nach_abschluss(), &zuordnung, &t, eb::Vorzeichen::Position)
                .map_err(|x| format!("{x:?}"))?;
            if id == "ja-ebilanz-001" {
                for p in arr(e, "positionen") {
                    let n = s(p, "name").unwrap();
                    gleich(&mut diff, p, "wert", l.werte.get(n).copied().unwrap_or_default());
                }
                // No row targets a sum: every target is a leaf of the tree.
                let summen: std::collections::BTreeSet<&str> = t.iter().filter_map(|p| p.eltern.as_deref()).collect();
                // The kb names the two equity positions; their children are the development of
                // the equity (previous year, movements), not parts of the value.
                let kb = ["bs.eqLiab.equity.subscribed.corp", "bs.eqLiab.equity.retainedEarnings"];
                let auf_summe: Vec<&str> = zuordnung
                    .iter()
                    .filter(|z| !z.unzulaessig && summen.contains(z.soll.as_str()) && !kb.contains(&z.soll.as_str()))
                    .map(|z| z.konto.as_str())
                    .collect();
                if !auf_summe.is_empty() {
                    diff.push(format!("a row targets a sum: {auf_summe:?}"));
                }
            } else {
                let red = "is.netIncome.regular.operatingTC.grossTradingProfit.totalOutput.netSales.grossSales.reducedRateVAT";
                if !l.nil.iter().any(|n| n == red)
                    || l.werte.contains_key(red)
                    || e["als_null"].as_bool() != Some(false)
                {
                    diff.push(format!("NIL: {:?}", l.nil));
                }
            }
        }
        "ja-ebilanz-002" => {
            return match eb::pruefen(
                b(g, "summe_aktiva").unwrap(),
                b(g, "summe_passiva").unwrap(),
                Betrag::ZERO,
                Betrag::ZERO,
            ) {
                Err(Fehler::AktivaPassiva { .. }) => Ok(()),
                x => Err(format!("engine {x:?}")),
            };
        }
        "ja-ebilanz-003" => {
            return match eb::pruefen(
                Betrag::ONE,
                Betrag::ONE,
                b(g, "guv_jahresueberschuss").unwrap(),
                b(g, "bilanzposten_jahresueberschuss").unwrap(),
            ) {
                Err(Fehler::Jahresergebnis { .. }) => Ok(()),
                x => Err(format!("engine {x:?}")),
            };
        }
        // The Anzahlung Konten (supplements `skr04.anzahlungen`, `ebilanz.anzahlungen`) on their positions.
        "ja-ebilanz-036" => {
            let Some(t) = taxonomie() else {
                return Err(crate::katalog_rechnungen::OHNE_ORAKEL.into());
            };
            let mut sa: Vec<Saldo> = arr(g, "salden_am_stichtag")
                .iter()
                .map(|k| saldo(s(k, "konto").unwrap(), b(k, "saldo").unwrap(), None))
                .collect();
            // The balances of the case stand alone; a Verbindlichkeit closes the Bilanz.
            let rest: Betrag = sa.iter().map(|x| x.saldo).sum();
            sa.push(saldo("3300", -rest, None));
            let l = eb::lauf(&sa, &zuordnung, &t, eb::Vorzeichen::Position).map_err(|x| format!("{x:?}"))?;
            for w in arr(e, "wenn_konten_in_regeldaten") {
                let (konto, pos) = (s(w, "konto").unwrap(), s(w, "position").unwrap());
                if !l.kontennachweis.iter().any(|n| n.konto == konto && n.position == pos) {
                    diff.push(format!("{konto}: not on {pos}"));
                }
                if l.werte.get(pos) != b(w, "wert").as_ref() {
                    diff.push(format!("{pos}: engine {:?}", l.werte.get(pos)));
                }
            }
        }
        "ja-ebilanz-007" => {
            let k = &g["konto"];
            let mut sa = muster_nach_abschluss();
            sa.push(saldo(s(k, "nummer").unwrap(), b(k, "saldo").unwrap(), None));
            return match eb::lauf(&sa, &zuordnung, &flach(&zuordnung, &auffang), eb::Vorzeichen::Position) {
                Err(Fehler::OhneZuordnung(x)) if x == [s(k, "nummer").unwrap()] => Ok(()),
                x => Err(format!("engine {:?}", x.err())),
            };
        }
        "ja-ebilanz-008" => {
            let sa: Vec<Saldo> = arr(g, "konten")
                .iter()
                .map(|k| {
                    let nr = s(k, "konto").unwrap();
                    let key = match nr {
                        "4400" => Some("UST_19"),
                        "4336" => Some("NSTB_EU_B2B"),
                        _ => None,
                    };
                    // Revenue and capital are credit balances.
                    let v = b(k, "saldo").unwrap();
                    saldo(
                        nr,
                        if nr.starts_with('2') || nr.starts_with('4') {
                            -v
                        } else {
                            v
                        },
                        key,
                    )
                })
                .collect();
            let l = eb::lauf(&sa, &zuordnung, &flach(&zuordnung, &auffang), eb::Vorzeichen::Position)
                .map_err(|x| format!("{x:?}"))?;
            if Some(l.kontennachweis.len() as i64) != e["anzahl_tupel"].as_integer() {
                diff.push(format!("{} lines", l.kontennachweis.len()));
            }
            for n in &l.kontennachweis {
                let summe: Betrag = l
                    .kontennachweis
                    .iter()
                    .filter(|x| x.position == n.position)
                    .map(|x| x.saldo)
                    .sum();
                if l.werte.get(&n.position) != Some(&summe) {
                    diff.push(format!("{}: sum", n.position));
                }
            }
        }
        // Unverdichtet: three bank Konten stay three lines; Personenkonten are not passed.
        "ja-ebilanz-009" => {
            let sa: Vec<Saldo> = ["1800", "1810", "1820"]
                .iter()
                .zip(arr(g, "sachkonten"))
                .map(|(k, x)| saldo(k, b(x, "saldo").unwrap(), None))
                .collect();
            let z = vec![eb::Zuordnung {
                konto: "1800-1820".into(),
                steuerschluessel: None,
                soll: "bs.ass.currAss.cashEquiv.bank".into(),
                haben: "bs.ass.currAss.cashEquiv.bank".into(),
                auffang: false,
                unzulaessig: false,
                vermerk: None,
                nur_personenunternehmen: false,
            }];
            let l = eb::lauf(&sa, &z, &flach(&z, &[false]), eb::Vorzeichen::Position).map_err(|x| format!("{x:?}"))?;
            if Some(l.kontennachweis.len() as i64) != e["tupel_fuer_bankkonten"].as_integer() {
                diff.push(format!("{} lines", l.kontennachweis.len()));
            }
        }
        // The sign of a Konto balance in the Kontennachweis: the variant "sign of the position" is the
        // setting `vorzeichen_kontennachweis` of the rule data; the sum of the balances is the value.
        "ja-ebilanz-010" => {
            let sa: Vec<Saldo> = arr(g, "konten")
                .iter()
                .map(|k| {
                    let t = s(k, "saldo").unwrap();
                    let v = b(k, "saldo").unwrap();
                    saldo(s(k, "konto").unwrap(), if t.ends_with("Haben") { -v } else { v }, None)
                })
                .collect();
            let v = &e["variante_vorzeichen_der_position"];
            let l = eb::lauf(&sa, &zuordnung, &flach(&zuordnung, &auffang), eb::Vorzeichen::Position)
                .map_err(|x| format!("{x:?}"))?;
            let summe: Betrag = l.kontennachweis.iter().map(|n| n.saldo).sum();
            let ist: Vec<(String, Betrag)> = l.kontennachweis.iter().map(|n| (n.konto.clone(), n.saldo)).collect();
            let soll: Vec<(String, Betrag)> = arr(v, "kontensalden")
                .iter()
                .map(|k| (s(k, "konto").unwrap().to_string(), b(k, "betrag").unwrap()))
                .collect();
            if ist != soll
                || Some(summe) != b(v, "summe_der_kontensalden")
                || l.werte.get("bs.ass.currAss.receiv.trade.other").copied() != b(v, "wert_der_position")
            {
                diff.push(format!("{ist:?} sum {summe}"));
            }
        }
        "ja-ebilanz-011" => {
            for (w, soll) in arr(g, "wirtschaftsjahre").iter().zip(arr(e, "ergebnis")) {
                let (ok, vorschlag) = eb::versionen(
                    &versionen,
                    tag(w, "beginn").unwrap(),
                    tag(w, "ende").unwrap(),
                    tag(w, "erzeugt_am").unwrap_or(tag(w, "ende").unwrap()),
                );
                match (s(w, "gewuenschte_version"), soll["zulaessig"].as_array()) {
                    (Some(v), _) => {
                        if ok.iter().any(|x| x == v) == (soll["zulaessig"].as_bool() == Some(false)) {
                            diff.push(format!("{v}: {ok:?}"));
                        }
                    }
                    (None, Some(z)) => {
                        let z: Vec<&str> = z.iter().filter_map(Value::as_str).collect();
                        if ok != z || s(soll, "vorschlag").is_some_and(|v| vorschlag.as_deref() != Some(v)) {
                            diff.push(format!("{ok:?} {vorschlag:?}"));
                        }
                    }
                    _ => diff.push("case".into()),
                }
            }
        }
        // WJ 2025 after 26.05.2026: 6.8 and 6.9 allowed, 6.9 proposed; the file is written in the one
        // version with a mapping (6.9), which must be allowed; the Kontennachweis is always written.
        "ja-ebilanz-045" => {
            let w = &g["wirtschaftsjahr"];
            let (ok, vorschlag) = eb::versionen(
                &versionen,
                tag(w, "beginn").unwrap(),
                tag(w, "ende").unwrap(),
                tag(w, "erzeugt_am").unwrap(),
            );
            let z: Vec<&str> = arr(e, "zulaessig").iter().filter_map(Value::as_str).collect();
            let datei = decuma_erklaerung::ebilanz_xbrl::VERSION;
            if ok != z || vorschlag.as_deref() != s(e, "vorschlag") || !ok.iter().any(|v| v == datei) {
                diff.push(format!("{ok:?} {vorschlag:?}, file {datei}"));
            }
            let l = eb::lauf(
                &[saldo("1800", Betrag::from(100), None)],
                &zuordnung,
                &flach(&zuordnung, &auffang),
                eb::Vorzeichen::Position,
            )
            .map_err(|x| format!("{x:?}"))?;
            if s(e, "kontennachweis") == Some("Pflicht") && l.kontennachweis.is_empty() {
                diff.push("no Kontennachweis".into());
            }
        }
        // The key decides the revenue position; without one the catch-all, its share shown.
        "ja-ebilanz-018" => {
            let sa = vec![
                saldo("4400", -Betrag::from(200000), Some("UST_19")),
                saldo("4499", -Betrag::from(5000), None),
            ];
            let l = eb::lauf(&sa, &zuordnung, &flach(&zuordnung, &auffang), eb::Vorzeichen::Position)
                .map_err(|x| format!("{x:?}"))?;
            if l.auffang_konten != ["4499"] || l.auffang_anteil.is_zero() {
                diff.push(format!("engine {:?} {}", l.auffang_konten, l.auffang_anteil));
            }
        }
        // The UG with an Einstellung: Bilanzgewinn, the Ergebnisverwendung with its 26 positions, the
        // ties, the Kontennachweis of its Konten and the GCD of the file.
        "ja-ebilanz-031" => {
            let t = taxonomie().ok_or("positions")?;
            let mut sa = muster_nach_abschluss();
            sa.retain(|x| x.konto != "2970");
            for z in arr(g, "salden_am_stichtag") {
                let v = b(z, "saldo").unwrap();
                if !v.is_zero() {
                    sa.push(saldo(s(z, "konto").unwrap(), v, None));
                }
            }
            let l = eb::lauf(&sa, &muster_zuordnung(), &t, eb::Vorzeichen::Position).map_err(|x| format!("{x:?}"))?;
            let wert = |n: &str| match l.werte.get(n) {
                Some(v) => format!("{v:.2}"),
                None if l.nil.iter().any(|x| x == n) => "NIL".into(),
                None => "absent".into(),
            };
            for p in arr(e, "bilanz_stichtag")
                .iter()
                .chain(arr(e, "ergebnisverwendung_zeitraum"))
            {
                let (n, soll) = (s(p, "name").unwrap(), s(p, "wert").unwrap());
                if wert(n) != soll {
                    diff.push(format!("{n}: engine {}, expected {soll}", wert(n)));
                }
            }
            for n in arr(e, "ergebnisverwendung_nil").iter().filter_map(Value::as_str) {
                if wert(n) != "NIL" {
                    diff.push(format!("{n}: engine {}, expected NIL", wert(n)));
                }
            }
            let ev = l.werte.keys().chain(&l.nil).filter(|n| n.starts_with(eb::EV)).count();
            if ev != 26 || !l.bilanzgewinn {
                diff.push(format!(
                    "{ev} positions of the Ergebnisverwendung, bilanzgewinn {}",
                    l.bilanzgewinn
                ));
            }
            for k in arr(e, "kontennachweis") {
                let nr = s(k, "konto").unwrap();
                match l.kontennachweis.iter().find(|n| n.konto == nr) {
                    Some(n)
                        if Some(n.position.as_str()) == s(k, "position") && Some(n.saldo) == b(k, "saldo_betrag") => {}
                    x => diff.push(format!("Kontennachweis {nr}: {x:?}")),
                }
            }
            for nr in arr(e, "nicht_im_kontennachweis").iter().filter_map(Value::as_str) {
                if l.kontennachweis.iter().any(|n| n.konto == nr) {
                    diff.push(format!("{nr} in the Kontennachweis"));
                }
            }
            let w = |n: &str| l.werte.get(n).copied().unwrap_or_default();
            gleich(&mut diff, &e["abgleich_bilanzgewinn"], "bilanz", w(eb::BILANZGEWINN));
            gleich(
                &mut diff,
                &e["abgleich_bilanzgewinn"],
                "ergebnisverwendung",
                w(eb::EV_BILANZGEWINN),
            );
            gleich(
                &mut diff,
                &e["abgleich_jahresueberschuss"],
                "ergebnisverwendung",
                w("incomeUse.gainLoss.netIncome"),
            );
            gleich(&mut diff, &e["abgleich_jahresueberschuss"], "guv", w("is.netIncome"));
            let v = muster_bvv(&l);
            for (n, x) in v.fakten() {
                if let Some(soll) = s(&e["betriebsvermoegensvergleich"], n)
                    && x.map(|x| format!("{x:.2}")).as_deref() != Some(soll)
                {
                    diff.push(format!("{n}: engine {x:?}"));
                }
            }
            // The file: GCD yes and the part announced; the GmbH without an Einstellung says no and
            // carries no fact of the part, not even NIL.
            let xml = instanz_aus(r, erzeugt(), &l, &muster_anlagen(), Sofortart::Regular, false, "UG");
            let gmbh = muster_instanz(r, erzeugt());
            if !xml.contains(r#"incomeStatementendswithBalProfit contextRef="D-AKTJAHR">true<"#)
                || !xml.contains(r#"reportElements.EV contextRef="D-AKTJAHR"/>"#)
                || !gmbh.contains(r#"incomeStatementendswithBalProfit contextRef="D-AKTJAHR">false<"#)
                || !gmbh.contains(r#"reportElements.EV contextRef="D-AKTJAHR" xsi:nil="true"/>"#)
                || gmbh.contains("incomeUse.")
            {
                diff.push("GCD of the Bilanzgewinn".into());
            }
            let befunde = decuma_erklaerung::ebilanz_xbrl::vorabpruefung(&xml);
            if !befunde.is_empty() {
                diff.push(format!("pre-check {befunde:?}"));
            }
            if let Some(a) = arelle("031-ug", &xml)
                && !a.starts_with("OK")
            {
                diff.push(format!("Arelle: {a}"));
            }
        }
        // One Konto per rule of the mapping, in both Kontenrahmen (044: each Konto in one of them, the
        // catch-alls below the sums of Aktiva A. III. 3. and 6.); and every Konto of the rule data but
        // the Vortragskonten has a row (kb, Folgen für die Software).
        "ja-ebilanz-032" | "ja-ebilanz-037" | "ja-ebilanz-042" | "ja-ebilanz-044" => {
            let alle = abschluss("ebilanz", 2026).ok_or("rule data")?;
            let flat: Vec<eb::Position> = taxonomie()
                .ok_or("positions")?
                .into_iter()
                .map(|p| eb::Position { eltern: None, ..p })
                .collect();
            for kr in ["skr04", "skr03"] {
                let z = eb::regeldaten(&alle, kr).ok_or("rule data")?.zuordnung;
                for (k, soll) in arr(g, "konten").iter().zip(arr(e, "ergebnis")) {
                    let Some(nr) = s(k, kr) else { continue };
                    let text = s(k, "saldo").unwrap();
                    let v = if text.starts_with("Haben") {
                        -Betrag::ONE_HUNDRED
                    } else {
                        Betrag::ONE_HUNDRED
                    };
                    let key = s(k, "steuerschluessel").filter(|x| *x != "ohne");
                    let aktiv = if text.contains("ergeben eine Schuld") {
                        Some(false)
                    } else if text.contains("ergeben eine Forderung") {
                        Some(true)
                    } else {
                        None
                    };
                    let x = Saldo {
                        saldo: if text.starts_with("ohne") { Betrag::ZERO } else { v },
                        aktiv,
                        ..saldo(nr, v, key)
                    };
                    let l =
                        eb::lauf(&[x], &z, &flat, eb::Vorzeichen::Position).map_err(|x| format!("{kr} {nr}: {x:?}"))?;
                    let ist = l.kontennachweis.first().map_or("keine", |n| n.position.as_str());
                    let auffang = !l.auffang_konten.is_empty();
                    if Some(ist) != s(soll, "position")
                        || soll
                            .get("auffang")
                            .and_then(Value::as_bool)
                            .is_some_and(|a| a != auffang)
                    {
                        diff.push(format!("{kr} {nr}: engine {ist} (auffang {auffang})"));
                    }
                }
                let plan = crate::katalog_jahresabschluss::plan(kr);
                // A row for a Personenunternehmen only counts as a row (ja-ebilanz-049).
                let z = eb::regeldaten_alle(&alle, kr).ok_or("rule data")?.zuordnung;
                for k in plan.konten.values().filter(|k| k.art != "vortrag") {
                    if !z.iter().any(|r| r.konto == k.nummer && r.steuerschluessel.is_none()) {
                        diff.push(format!("{kr} {}: no row", k.nummer));
                    }
                }
                for k in plan.konten.values().filter(|k| k.art == "vortrag") {
                    if z.iter().any(|r| r.konto == k.nummer) {
                        diff.push(format!("{kr} {}: a Vortragskonto has a row", k.nummer));
                    }
                }
            }
            // The file of the Muster GmbH with 1.000,00 each on 0820 and 0940 out of the bank: the
            // catch-alls add up to their sums (pre-check and Arelle, calculation linkbase).
            if id == "ja-ebilanz-044" {
                let mut sa = muster_nach_abschluss();
                let bank = sa.iter().position(|x| x.konto == "1800").ok_or("1800")?;
                sa[bank].saldo -= Betrag::from(2000);
                sa.push(saldo("0820", Betrag::from(1000), None));
                sa.push(saldo("0940", Betrag::from(1000), None));
                let l = eb::lauf(
                    &sa,
                    &muster_zuordnung(),
                    &taxonomie().ok_or("positions")?,
                    eb::Vorzeichen::Position,
                )
                .map_err(|x| format!("run: {x:?}"))?;
                let mut anlagen = muster_anlagen();
                anlagen.push(anlage("Beteiligung", "0820", "anlage", 1000, "2026-02-01", None));
                anlagen.push(anlage("Darlehen", "0940", "anlage", 1000, "2026-02-01", None));
                let xml = instanz_aus(r, erzeugt(), &l, &anlagen, Sofortart::Regular, false, "GMBH");
                for p in ["bs.ass.fixAss.fin.particip.other", "bs.ass.fixAss.fin.otherLoans.misc"] {
                    if l.werte.get(p) != Some(&Betrag::from(1000)) {
                        diff.push(format!("{p}: {:?}", l.werte.get(p)));
                    }
                }
                let befunde = decuma_erklaerung::ebilanz_xbrl::vorabpruefung(&xml);
                if !befunde.is_empty() {
                    diff.push(format!("pre-check {befunde:?}"));
                }
                if let Some(a) = arelle("044", &xml)
                    && !a.starts_with("OK")
                {
                    diff.push(format!("Arelle: {a}"));
                }
            }
        }
        // Called-up Einlagen and Nachschüsse: own summands of the Forderungen, the Nachschusskapital in the
        // Kapitalrücklage with its Vermerk, in both charts (a bank balance closes the Bilanz); then the file of
        // the Muster GmbH with the three balances (pre-check and Arelle).
        "ja-ebilanz-046" => {
            let alle = abschluss("ebilanz", 2026).ok_or("rule data")?;
            for (kr, bank) in [("skr04", "1800"), ("skr03", "1200")] {
                let rd = eb::regeldaten(&alle, kr).ok_or("rule data")?;
                let mut sa: Vec<Saldo> = arr(g, "konten")
                    .iter()
                    .map(|k| saldo(s(k, kr).unwrap(), b(k, "saldo").unwrap(), None))
                    .collect();
                sa.push(saldo(bank, sa.iter().map(|x| -x.saldo).sum(), None));
                let l = eb::lauf(&sa, &rd.zuordnung, &rd.positionen, eb::Vorzeichen::Position)
                    .map_err(|x| format!("{kr}: {x:?}"))?;
                let w = |n: &str| l.werte.get(n).copied();
                for (k, soll) in arr(g, "konten").iter().zip(arr(e, "ergebnis")) {
                    let nr = s(k, kr).unwrap();
                    let ist = l
                        .kontennachweis
                        .iter()
                        .find(|n| n.konto == nr)
                        .map(|n| n.position.as_str());
                    if ist != s(soll, "position") {
                        diff.push(format!("{kr} {nr}: engine {ist:?}"));
                    }
                    let pos = s(soll, "position").unwrap();
                    if let Some(x) = b(soll, "wert")
                        && w(pos) != Some(x)
                    {
                        diff.push(format!("{kr} {pos}: engine {:?}", w(pos)));
                    }
                    if let Some(sv) = s(soll, "summand_von")
                        && rd
                            .positionen
                            .iter()
                            .find(|p| p.name == pos)
                            .and_then(|p| p.eltern.as_deref())
                            != Some(sv)
                    {
                        diff.push(format!("{pos}: no summand of {sv}"));
                    }
                    if let Some(d) = soll.get("davon")
                        && w(s(d, "position").unwrap()) != b(d, "wert")
                    {
                        diff.push(format!("{kr} Vermerk: engine {:?}", w(s(d, "position").unwrap())));
                    }
                }
                // Nr. 4, Unterkonto 1 of the Kapitalrücklage: its Davon-Vermerk of § 272 Abs. 2 Nr. 1 HGB (kb, same
                // section, table row 2925 / 0841: Vermerk sharePremium).
                if w("bs.eqLiab.equity.capRes.sharePremium") != Some(Betrag::from(5000)) {
                    diff.push(format!(
                        "{kr} sharePremium: engine {:?}",
                        w("bs.eqLiab.equity.capRes.sharePremium")
                    ));
                }
                if w("bs.eqLiab.equity.capRes") != b(e, "kapitalruecklage") {
                    diff.push(format!("{kr} capRes: engine {:?}", w("bs.eqLiab.equity.capRes")));
                }
                for n in arr(e, "nicht_in").iter().filter_map(Value::as_str) {
                    if w(n).is_some() {
                        diff.push(format!("{kr}: a value in {n}"));
                    }
                }
            }
            let mut sa = muster_nach_abschluss();
            // Both claims out of the bank, the Nachschusskapital out of the Gewinnvortrag: the Bilanzsumme, the
            // equity and its Betriebsvermögensvergleich stay those of the Muster GmbH.
            for (k, v) in [("1800", -5500), ("2970", 3000)] {
                sa.iter_mut().find(|x| x.konto == k).ok_or(k)?.saldo += Betrag::from(v);
            }
            for (k, v) in [("1298", 2500), ("1299", 3000), ("2929", -3000)] {
                sa.push(saldo(k, Betrag::from(v), None));
            }
            let l = eb::lauf(
                &sa,
                &muster_zuordnung(),
                &taxonomie().ok_or("positions")?,
                eb::Vorzeichen::Position,
            )
            .map_err(|x| format!("run: {x:?}"))?;
            let xml = instanz_aus(r, erzeugt(), &l, &muster_anlagen(), Sofortart::Regular, false, "GMBH");
            if !xml.contains(r#"<de-gaap-ci:bs.eqLiab.equity.capRes.cashRequGmbh contextRef="I-AKTJAHR" unitRef="EUR" decimals="2">3000.00<"#) {
                diff.push("cashRequGmbh not in the file".into());
            }
            let befunde = decuma_erklaerung::ebilanz_xbrl::vorabpruefung(&xml);
            if !befunde.is_empty() {
                diff.push(format!("pre-check {befunde:?}"));
            }
            if let Some(a) = arelle("046", &xml)
                && !a.starts_with("OK")
            {
                diff.push(format!("Arelle: {a}"));
            }
        }
        // A Konto outside the list takes the catch-all of its Posten, or refuses.
        "ja-ebilanz-033" => {
            let flat: Vec<eb::Position> = taxonomie()
                .ok_or("positions")?
                .into_iter()
                .map(|p| eb::Position { eltern: None, ..p })
                .collect();
            for (k, soll) in arr(g, "konten").iter().zip(arr(e, "ergebnis")) {
                let nr = s(k, "skr04").unwrap();
                let x = saldo(nr, -Betrag::ONE_HUNDRED, None);
                match (
                    eb::lauf(&[x], &zuordnung, &flat, eb::Vorzeichen::Position),
                    s(soll, "position"),
                ) {
                    (Err(Fehler::OhneZuordnung(o)), Some("keine")) if o == [nr] => {}
                    (Ok(l), Some(p))
                        if l.kontennachweis.first().map(|n| n.position.as_str()) == Some(p)
                            && l.auffang_konten == [nr] => {}
                    (x, _) => diff.push(format!("{nr}: engine {:?}", x.map(|l| l.kontennachweis))),
                }
            }
        }
        // Rückstellungen, Verbindlichkeiten, Rechnungsabgrenzung and Finanzergebnis by Regel 6 with the
        // positions of the rule data: catch-all, exact (one position), "Konto zuordnen", and refused
        // where the Posten is not permitted for tax (Regel 3).
        "ja-ebilanz-043" => {
            let alle = abschluss("ebilanz", 2026).ok_or("abschluss ebilanz")?;
            let rd = eb::regeldaten(&alle, "skr04").ok_or("rule data")?;
            let flat: Vec<eb::Position> = rd
                .positionen
                .into_iter()
                .map(|p| eb::Position { eltern: None, ..p })
                .collect();
            for (k, soll) in arr(g, "konten").iter().zip(arr(e, "ergebnis")) {
                let nr = s(k, "skr04").unwrap();
                let betrag = if s(k, "saldo") == Some("Soll") {
                    Betrag::ONE_HUNDRED
                } else {
                    -Betrag::ONE_HUNDRED
                };
                let x = saldo(nr, betrag, None);
                match (
                    eb::lauf(&[x], &rd.zuordnung, &flat, eb::Vorzeichen::Position),
                    s(soll, "position"),
                ) {
                    (Err(Fehler::OhneZuordnung(o)), Some("keine"))
                        if o == [nr] && s(soll, "naechster_schritt") == Some("Konto zuordnen") => {}
                    (Err(Fehler::SteuerlichUnzulaessig(o)), Some("keine"))
                        if o == [nr] && s(soll, "naechster_schritt").is_none() => {}
                    (Ok(l), Some(p))
                        if l.kontennachweis.first().map(|n| n.position.as_str()) == Some(p)
                            && soll.get("auffang").and_then(Value::as_bool) == Some(!l.auffang_konten.is_empty()) => {}
                    (x, _) => diff.push(format!("{nr}: engine {:?}", x.map(|l| l.kontennachweis))),
                }
            }
        }
        // Arbeitszimmer, Tagespauschale and the private use of a car: own positions; the car's for an
        // Einzelunternehmen only, a GmbH gets "Konto zuordnen". Wareneingang 7 and 19 percent on the
        // positions of their rate (ja-ebilanz-050); Wareneingang without a rate in the Konto by the
        // Steuerschlüssel of the Buchung, the catch-all without one, SKR03 3200 as SKR04 5200 (ja-ebilanz-051).
        "ja-ebilanz-049" | "ja-ebilanz-050" | "ja-ebilanz-051" | "ja-ebilanz-052" => {
            let alle = abschluss("ebilanz", 2026).ok_or("abschluss ebilanz")?;
            for (k, soll) in arr(g, "eingaben").iter().zip(arr(e, "ergebnis")) {
                let (kr, nr) = match (s(k, "skr04"), s(k, "skr03")) {
                    (Some(n), _) => ("skr04", n),
                    (_, Some(n)) => ("skr03", n),
                    _ => return Err("konto".into()),
                };
                let rd = if s(k, "rechtsform") == Some("GmbH") {
                    eb::regeldaten(&alle, kr)
                } else {
                    eb::regeldaten_alle(&alle, kr)
                }
                .ok_or("rule data")?;
                let flat: Vec<eb::Position> = rd
                    .positionen
                    .into_iter()
                    .map(|p| eb::Position { eltern: None, ..p })
                    .collect();
                // A Konto without a balance on the day (the Saldenvortrag 9000, ja-ebilanz-052 Nr. 31).
                let betrag = match s(k, "saldo") {
                    Some("Soll") => Betrag::ONE_HUNDRED,
                    Some("Haben") => -Betrag::ONE_HUNDRED,
                    _ => Betrag::ZERO,
                };
                match (
                    eb::lauf(
                        &[saldo(nr, betrag, s(k, "steuerschluessel").filter(|x| *x != "ohne"))],
                        &rd.zuordnung,
                        &flat,
                        eb::Vorzeichen::Position,
                    ),
                    s(soll, "ablehnung"),
                ) {
                    (Err(Fehler::OhneZuordnung(o)), Some("Konto zuordnen")) if o == [nr] => {}
                    (Ok(l), None) if s(soll, "position") == Some("keine") && l.kontennachweis.is_empty() => {}
                    (Ok(l), None)
                        if l.kontennachweis.first().map(|n| n.position.as_str()) == s(soll, "position")
                            && soll.get("auffang").and_then(Value::as_bool) == Some(!l.auffang_konten.is_empty()) => {}
                    (x, _) => diff.push(format!(
                        "{kr} {nr}: engine {:?}",
                        x.map(|l| (l.kontennachweis, l.auffang_konten))
                    )),
                }
            }
        }
        // Gifts, other not deductible expenses and the steuerliche Nebenleistungen on their own
        // positions in both Kontenrahmen (Nachtrag 12), the catch-all only where the kb keeps it.
        "ja-ebilanz-047" | "ja-ebilanz-048" => {
            let alle = abschluss("ebilanz", 2026).ok_or("abschluss ebilanz")?;
            for (k, soll) in arr(g, "konten").iter().zip(arr(e, "ergebnis")) {
                let (kr, nr) = match (s(k, "skr04"), s(k, "skr03")) {
                    (Some(n), _) => ("skr04", n),
                    (_, Some(n)) => ("skr03", n),
                    _ => return Err("konto".into()),
                };
                let rd = eb::regeldaten(&alle, kr).ok_or("rule data")?;
                let flat: Vec<eb::Position> = rd
                    .positionen
                    .into_iter()
                    .map(|p| eb::Position { eltern: None, ..p })
                    .collect();
                let betrag = if s(k, "saldo") == Some("Soll") {
                    Betrag::ONE_HUNDRED
                } else {
                    -Betrag::ONE_HUNDRED
                };
                match eb::lauf(
                    &[saldo(nr, betrag, None)],
                    &rd.zuordnung,
                    &flat,
                    eb::Vorzeichen::Position,
                ) {
                    Ok(l)
                        if l.kontennachweis.first().map(|n| n.position.as_str()) == s(soll, "position")
                            && soll.get("auffang").and_then(Value::as_bool) == Some(!l.auffang_konten.is_empty()) => {}
                    x => diff.push(format!(
                        "{kr} {nr}: engine {:?}",
                        x.map(|l| (l.kontennachweis, l.auffang_konten))
                    )),
                }
            }
        }
        // The previous Wirtschaftsjahr by the facts; the Art des Unternehmens and the country are written by the
        // instance (ja-ebilanz-055 and the server test).
        "ja-ebilanz-056" => {
            use chrono::Datelike;
            for (f, soll) in arr(g, "datensaetze").iter().zip(arr(e, "ergebnis")) {
                let d = |k: &str| s(f, k).and_then(|x| x.parse::<NaiveDate>().ok());
                let recorded = f.get("rumpfwirtschaftsjahr").and_then(Value::as_array).map(|r| {
                    let x = |i: usize| r[i].as_str().unwrap().parse::<NaiveDate>().unwrap();
                    (x(0), x(1))
                });
                let opening = d("eroeffnungsbilanz");
                let before = d("frueheste_buchung").into_iter().chain(opening).min();
                let ist = decuma_erklaerung::ebilanz_befehle::previous_year(
                    2026,
                    recorded,
                    before,
                    opening.filter(|o| o.year() == 2025),
                    d("beginn_taetigkeit"),
                );
                for (k, x) in [
                    ("fiscalPreviousYearBegin", ist.map(|v| v.0)),
                    ("fiscalPreviousYearEnd", ist.map(|v| v.1)),
                ] {
                    let x = x.map_or("NIL".to_string(), |x| x.to_string());
                    if s(soll, k) != Some(x.as_str()) {
                        diff.push(format!("nr {} {k}: engine {x}, expected {:?}", f["nr"], s(soll, k)));
                    }
                }
            }
        }
        // The Betriebsvermögensvergleich from the books: the distribution in the year of its
        // resolution, a contribution on the subscribed capital or the capital reserve; a vGA booked as
        // an expense and a hidden contribution booked as income stay in the result.
        "ja-ebilanz-034" => {
            let vorjahr = b(g, "eigenkapital_ende_vorjahr").unwrap();
            for (f, soll) in arr(g, "faelle").iter().zip(arr(e, "ergebnis")) {
                let ausschuettung = f
                    .get("ausschuettung")
                    .filter(|a| s(a, "beschluss").is_some_and(|d| d.starts_with("2026")))
                    .and_then(|a| b(a, "betrag"))
                    .unwrap_or_default();
                let einlage = f
                    .get("verdeckte_einlage")
                    .filter(|a| s(a, "gebucht").is_some_and(|t| t.contains("an 2920")))
                    .and_then(|a| b(a, "betrag"))
                    .unwrap_or_default();
                bvv_vergleichen(
                    &BvvEingabe {
                        ende: b(f, "eigenkapital_ende").unwrap(),
                        jahresueberschuss: b(f, "jahresueberschuss_guv").unwrap(),
                        vorjahr,
                        kapitalanpassung: Betrag::ZERO,
                        ausschuettung,
                        einlage,
                    },
                    soll,
                    &mut diff,
                );
            }
        }
        // The first year after the founding: the previous year is the equity of the opening values,
        // NIL without them; the Stammkapital booked in the year is a contribution.
        "ja-ebilanz-035" => {
            for (f, soll) in arr(g, "faelle").iter().zip(arr(e, "ergebnis")) {
                let eroeffnung = s(f, "eroeffnungswerte") != Some("keine");
                let stammkapital = f.get("stammkapital").and_then(|x| b(x, "betrag")).unwrap_or_default();
                bvv_vergleichen(
                    &BvvEingabe {
                        ende: b(g, "eigenkapital_ende").unwrap(),
                        jahresueberschuss: b(g, "jahresueberschuss_guv").unwrap(),
                        vorjahr: if eroeffnung { Betrag::from(25000) } else { Betrag::ZERO },
                        kapitalanpassung: Betrag::ZERO,
                        ausschuettung: Betrag::ZERO,
                        einlage: stammkapital,
                    },
                    soll,
                    &mut diff,
                );
            }
        }
        "ja-ebilanz-005" | "ja-ebilanz-006" | "ja-ebilanz-012" | "ja-ebilanz-013" | "ja-ebilanz-014"
        | "ja-ebilanz-015" | "ja-ebilanz-016" | "ja-ebilanz-017" | "ja-ebilanz-019" | "ja-ebilanz-020"
        | "ja-ebilanz-021" | "ja-ebilanz-022" | "ja-ebilanz-023" | "ja-ebilanz-024" | "ja-ebilanz-025"
        | "ja-ebilanz-026" | "ja-ebilanz-027" | "ja-ebilanz-028" | "ja-ebilanz-029" | "ja-ebilanz-030"
        | "ja-ebilanz-054" | "ja-ebilanz-055" => {
            return xbrl_fall(r, id, g, e);
        }
        "ja-ebilanz-038" | "ja-ebilanz-039" | "ja-ebilanz-040" | "ja-ebilanz-041" | "ja-ebilanz-053" => {
            return eroeffnung_fall(id, g, e);
        }
        _ => return Err("Variante gewählt: Vorzeichen der Position (the parameter vorzeichen_kontennachweis)".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The Fristen of the yearly returns (catalog fristen, rules "Jahreserklärung" and "E-Bilanz"):
/// None for every other rule.
pub fn frist_fall(r: &Alle, f: &Value) -> Option<Result<(), String>> {
    let g = f.get("gegeben")?;
    let regel = s(g, "regel")?;
    if regel == "E-Bilanz" {
        // No Frist of its own: the product shows the one of the tax return, named as such.
        return Some(if s(f, "erwartet_status") == Some("nicht_berechenbar") {
            Ok(())
        } else {
            Err("expected open".into())
        });
    }
    if regel != "Jahreserklärung" && regel != "Jahreserklärungen des Mandanten" {
        return None;
    }
    let e = f.get("erwartet");
    let jahr = g.get("besteuerungszeitraum")?.as_integer()? as i32;
    // The rule data as read on the last day of the Besteuerungszeitraum (a Nachtrag of one year only
    // applies to that year, fristen-rform-017).
    let Some(eintraege) = decuma_regelwerk::inhalte_am(
        &decuma_regelwerk::eingebaut(),
        chrono::NaiveDate::from_ymd_opt(jahr, 12, 31)?,
    )
    .into_iter()
    .find(|v| v.0 == Art::Frist && v.1 == "jahreserklaerung")
    .map(|v| v.3.as_array().unwrap().clone()) else {
        return Some(Err(format!("no rule data for {jahr}")));
    };
    let beraten = g.get("beraten").and_then(Value::as_bool) == Some(true);
    if regel == "Jahreserklärungen des Mandanten" {
        return Some(rechtsform_fall(r, f, &eintraege, jahr, beraten));
    }
    // One day in every Land (fristen-rform-014): with and without an adviser.
    if let Some(laender) = g.get("laender").and_then(Value::as_array) {
        let mut diff = vec![];
        let mut unbekannt = false;
        for l in laender {
            let land = match crate::katalog_fristen::land(l.as_str().unwrap_or_default()) {
                Ok(x) => x,
                Err(x) => return Some(Err(x)),
            };
            for (k, b) in [("ohne_berater", false), ("mit_berater", true)] {
                let (d, bekannt) = decuma_erklaerung::fristen::abgabe(&eintraege, jahr, b, Some((&r.kalender, land)))?;
                unbekannt |= !bekannt;
                if e.and_then(|e| tag(e, k)) != Some(d) {
                    diff.push(format!("{l} {k}: engine {d}"));
                }
            }
        }
        if e.and_then(|e| s(e, "kennzeichnung")).is_some() != unbekannt {
            diff.push(format!("holidays unknown: {unbekannt}"));
        }
        return Some(if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) });
    }
    let (d, feiertage) = decuma_erklaerung::fristen::abgabe(
        &eintraege,
        jahr,
        beraten,
        Some((&r.kalender, decuma_mandant::fristen::Land::Nw)),
    )?;
    let mut diff = vec![];
    if e.and_then(|e| tag(e, "datum")) != Some(d) {
        diff.push(format!("engine {d}"));
    }
    if e.and_then(|e| s(e, "kennzeichnung")).is_some() == feiertage {
        diff.push(format!("holidays known: {feiertage}"));
    }
    Some(if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) })
}

/// The yearly returns of a Mandant by Rechtsform (fristen-rform-*): the complete list with day,
/// Anlagen and mark, the questions, the shortened period of § 149 Abs. 5 AO.
fn rechtsform_fall(
    r: &Alle,
    f: &Value,
    eintraege: &[serde_json::Value],
    jahr: i32,
    beraten: bool,
) -> Result<(), String> {
    use decuma_erklaerung::fristen::{self as fr, Fakten, Form, Frage};
    let g = f.get("gegeben").ok_or("gegeben")?;
    let m = g.get("mandant").ok_or("mandant")?;
    let land = crate::katalog_fristen::land(s(g, "land").ok_or("land")?)?;
    let b = |k: &str| m.get(k).and_then(Value::as_bool);
    let n = |k: &str| m.get(k).and_then(Value::as_integer).map(Betrag::from);
    if b("steuerbefreit") == Some(true) || b("aufforderung") == Some(true) {
        return Err("not expressible: no Steuerbefreiung and no request of the Finanzamt".into());
    }
    let form = match s(m, "rechtsform").ok_or("rechtsform")? {
        "AG" | "GmbH" | "UG" => Form::Kapitalgesellschaft,
        "eG" => Form::Genossenschaft,
        "e.V." => Form::Verein,
        "KG" | "OHG" | "GbR" | "PartG" => Form::Personengesellschaft,
        "Einzelunternehmen" => Form::Einzelunternehmen,
        x => return Err(format!("rechtsform {x}")),
    };
    let taetigkeit = s(m, "taetigkeit");
    let fakten = Fakten {
        form,
        gewerblich: taetigkeit.map(|t| t == "gewerblich"),
        freiberuflich: taetigkeit == Some("freiberuflich"),
        euer: s(m, "gewinnermittlung") == Some("EÜR"),
        kleinunternehmer: b("kleinunternehmer") == Some(true),
        steuerbeguenstigt: b("steuerbeguenstigt"),
        wgb_einnahmen: n("einnahmen_wgb"),
        gewerbeertrag: n("gewerbeertrag"),
        unternehmer: if form == Form::Verein {
            b("unternehmer")
        } else {
            Some(true)
        },
        fehlbetrag: b("fehlbetrag_festgestellt"),
        taetigkeit_ende: tag(m, "taetigkeit_endet"),
        requested: vec![],
    };
    let (liste, fragen) = fr::erklaerungen(&fakten, eintraege).ok_or("no limits in the rule data")?;
    if f.get("erwartet_ablehnung").is_some() {
        return match (liste.is_empty(), fragen.as_slice()) {
            (true, [Frage::Verein(_)]) => Ok(()),
            _ => Err(format!(
                "expected a question before the list, engine {liste:?} {fragen:?}"
            )),
        };
    }
    let e = f.get("erwartet").ok_or("erwartet")?;
    let bekannt = [
        "erklaerungen",
        "nicht_in_liste",
        "kennzeichnung",
        "termin",
        "gewerbesteuer",
        "fragen",
    ];
    if let Some(k) = e
        .as_table()
        .and_then(|t| t.keys().find(|k| !bekannt.contains(&k.as_str())))
    {
        return Err(format!("not expressible: the product gives no \"{k}\""));
    }
    let name = |m: &str| match m {
        decuma_erklaerung::ertrag_befehle::KST => "Körperschaftsteuer",
        decuma_erklaerung::ertrag_befehle::GEWST => "Gewerbesteuer",
        decuma_meldung::JAHRESERKLAERUNG => "Umsatzsteuer",
        fr::FESTSTELLUNG => "Feststellung",
        fr::EINKOMMENSTEUER => "Einkommensteuer",
        _ => "?",
    };
    let mut unbekannt = false;
    let mut ist = std::collections::BTreeSet::new();
    for x in &liste {
        let (d, bekannt) = fr::termin(
            eintraege,
            jahr,
            beraten,
            x.meldungsart,
            fakten.taetigkeit_ende,
            Some((&r.kalender, land)),
        )
        .ok_or("no Frist")?;
        unbekannt |= !bekannt;
        ist.insert(format!(
            "{} {d} {:?}{}",
            name(x.meldungsart),
            x.anlagen,
            if x.conditional { " pflicht_bedingt" } else { "" }
        ));
    }
    let soll: std::collections::BTreeSet<String> = e
        .get("erklaerungen")
        .and_then(Value::as_array)
        .ok_or("erklaerungen")?
        .iter()
        .map(|x| {
            let anlagen: Vec<&str> = x
                .get("anlagen")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            format!(
                "{} {} {anlagen:?}{}",
                s(x, "erklaerung").unwrap_or_default(),
                s(x, "datum").unwrap_or_default(),
                s(x, "merkmal").map(|m| format!(" {m}")).unwrap_or_default()
            )
        })
        .collect();
    let mut diff = vec![];
    if ist != soll {
        diff.push(format!("engine {ist:?}, expected {soll:?}"));
    }
    if e.get("kennzeichnung").is_some() != unbekannt {
        diff.push(format!("holidays unknown: {unbekannt}"));
    }
    let gefragt = fragen.contains(&Frage::Taetigkeit);
    if (s(e, "gewerbesteuer") == Some("gefragt")) != gefragt || e.get("fragen").is_some() != !fragen.is_empty() {
        diff.push(format!("questions: engine {fragen:?}"));
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The cases of Year-end 2; None for every other id of the catalog.
pub fn fall(r: &Alle, f: &Value) -> Option<Result<(), String>> {
    let id = s(f, "id")?;
    if id.starts_with("ja-ebilanz-") {
        return Some(ebilanz_fall(r, f));
    }
    if id.starts_with("ja-euer-") {
        return Some(euer_fall(f));
    }
    if id.starts_with("ja-ust-") {
        return Some(ust_fall(r, f));
    }
    let n: u32 = id.strip_prefix("ja-steuer-").and_then(|n| n.parse().ok()).unwrap_or(0);
    if (13..=32).contains(&n) || (53..=55).contains(&n) {
        return Some(steuer_fall(f));
    }
    None
}

/// The coverage items a passing case of Year-end 2 proves.
pub fn deckt(id: &str) -> &'static [&'static str] {
    static ZEILEN: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    let ebilanz = |typ: &str| -> Vec<&'static str> {
        abschluss("ebilanz", 2026)
            .unwrap_or_default()
            .iter()
            .filter(|x| x["typ"] == typ)
            .map(|x| &*Box::leak(format!("abschluss.ebilanz.{}", x["schluessel"].as_str().unwrap()).into_boxed_str()))
            .collect()
    };
    match id {
        // The run of the Muster GmbH reads every mapping row and the tree of positions; the
        // version table, every version; the Kontennachweis, the sign parameter.
        "ja-ebilanz-001" => ZEILEN.get_or_init(|| {
            let mut v = ebilanz("zuordnung");
            v.extend(ebilanz("position"));
            v
        }),
        "ja-ebilanz-008" => &["abschluss.ebilanz.vorzeichen_kontennachweis"],
        "ja-euer-001" => &[
            "abschluss.euer.skr04.4400",
            "abschluss.euer.skr04.6310",
            "abschluss.euer.skr04.6805",
            "abschluss.euer.skr04.6821",
            "abschluss.euer.steuer",
            "abschluss.euer.finanzamt.skr04",
            "abschluss.euer.einkunftsart",
            "abschluss.euer.anlage",
        ],
        // Kleinunternehmer revenue in Zeile 12; the row itself: decuma-erklaerung euer_befehle test.
        "ja-euer-012" => &["abschluss.euer.skr04.4184"],
        // The lines of 2025 and 2026 side by side: the Wareneingang and the sums of each year's form.
        "ja-euer-021" => &["abschluss.euer.skr04.5200", "abschluss.euer.formular"],
        "ja-euer-022" => &[
            "abschluss.euer.skr04.5300",
            "abschluss.euer.skr04.5400",
            "abschluss.euer.skr03.3200",
            "abschluss.euer.skr03.3300",
            "abschluss.euer.skr03.3400",
        ],
        "ja-euer-023" => &[
            "abschluss.euer.skr04.5425",
            "abschluss.euer.skr04.5420",
            "abschluss.euer.skr03.3425",
            "abschluss.euer.skr03.3420",
        ],
        // The limits of § 141 AO: profit above (ja-euer-018), both exactly at the limit (ja-euer-019).
        "ja-euer-019" => &[
            "grenze.buchfuehrungspflicht.gesamtumsatz",
            "grenze.buchfuehrungspflicht.gewinn",
        ],
        "ja-ebilanz-011" => Box::leak(ebilanz("version").into_boxed_slice()),
        "ja-ebilanz-027" => &["abschluss.ebilanz.abschreibungsart_sofort_und_aufloesung"],
        "ja-steuer-023" => &["abschluss.ertragsteuern.mindestbesteuerung"],
        "ja-steuer-027" => &["abschluss.erklaerung.verlustruecktrag"],
        "ja-steuer-026" => &["abschluss.ertragsteuern.gewerbeverlust"],
        "ja-steuer-013" => &["abschluss.erklaerung.nicht_abziehbar"],
        "ja-steuer-014" | "ja-steuer-021" => &["abschluss.erklaerung.beteiligung"],
        "ja-steuer-031" => &["abschluss.erklaerung.zuwendungen"],
        _ => &[],
    }
}

/// An own case of the E-Bilanz ranges (tests/cases/jahresabschluss/ebilanz-bereiche.toml): each Konto
/// alone through the run with the mapping of its Kontenrahmen; its position and the catch-all mark.
pub fn ebilanz_bereich(f: &crate::Fall) -> Result<crate::Gedeckt, String> {
    use decuma_erklaerung::ebilanz as eb;
    let alle = abschluss("ebilanz", 2026).ok_or("abschluss ebilanz")?;
    let e = f.erwartet.as_ref().ok_or("erwartet")?;
    let mut diff = vec![];
    for (k, soll) in arr(&f.gegeben, "konten").iter().zip(arr(e, "ergebnis")) {
        let (kr, nr) = (
            s(k, "kontenrahmen").ok_or("kontenrahmen")?,
            s(k, "konto").ok_or("konto")?,
        );
        let rd = eb::regeldaten(&alle, kr).ok_or("rule data")?;
        let x = eb::Saldo {
            konto: nr.into(),
            bezeichnung: nr.into(),
            saldo: b(k, "saldo").ok_or("saldo")?,
            steuerschluessel: None,
            aktiv: None,
        };
        // Flat positions: one Konto alone does not balance (as ja-ebilanz-033).
        let flat: Vec<eb::Position> = rd
            .positionen
            .into_iter()
            .map(|p| eb::Position { eltern: None, ..p })
            .collect();
        match eb::lauf(&[x], &rd.zuordnung, &flat, eb::Vorzeichen::Position) {
            Ok(l) => {
                let ist = l.kontennachweis.first().map_or("keine", |n| n.position.as_str());
                let auffang = !l.auffang_konten.is_empty();
                if Some(ist) != s(soll, "position") || soll.get("auffang").and_then(Value::as_bool) != Some(auffang) {
                    diff.push(format!("{kr} {nr}: engine {ist} (auffang {auffang})"));
                }
            }
            Err(eb::Fehler::SteuerlichUnzulaessig(o)) if o == [nr] && s(soll, "erzeugung") == Some("abgelehnt") => {}
            Err(x) => diff.push(format!("{kr} {nr}: {x:?}")),
        }
    }
    if diff.is_empty() {
        Ok(crate::Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

/// Gate rule D-262 (an invariant of tests/cases/main.rs): the carry-back of a loss (§ 10d Abs. 1
/// EStG) is capped by the Gesamtbetrag der Einkünfte of the previous years; an unknown one is asked,
/// never read as zero (ja-steuer-027, -054).
pub(crate) fn missing_gesamtbetrag_is_asked() -> Result<(), String> {
    let r = regeln(2027).ok_or("rules 2027")?;
    let gefragt = |x: &Eingaben| {
        let erg = est::koerperschaftsteuer(x, &r);
        erg.rueckfragen.iter().map(|q| q.schluessel).collect::<Vec<_>>()
    };
    let x = Eingaben {
        jahresueberschuss: Betrag::from(-300000),
        verlustvortrag: Some(Betrag::ZERO),
        ..Default::default()
    };
    let q = gefragt(&x);
    if !q.contains(&"gesamtbetrag_vorjahr") {
        return Err(format!("no previous year: {q:?}"));
    }
    // The first previous year takes only part of the loss: the second is asked for the rest.
    let x = Eingaben {
        gesamtbetrag_vorjahr: Some(Betrag::from(200000)),
        ..x
    };
    let q = gefragt(&x);
    if !q.contains(&"gesamtbetrag_second_prior_year") || q.contains(&"gesamtbetrag_vorjahr") {
        return Err(format!("first year given: {q:?}"));
    }
    // Waived carry-back: nothing to ask.
    let x = Eingaben {
        gesamtbetrag_vorjahr: None,
        verzicht_ruecktrag: true,
        ..x
    };
    let q = gefragt(&x);
    if q.iter().any(|k| k.starts_with("gesamtbetrag")) {
        return Err(format!("waived: {q:?}"));
    }
    Ok(())
}
