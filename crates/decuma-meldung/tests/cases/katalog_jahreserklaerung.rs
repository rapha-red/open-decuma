//! Runner of the Year-end 2 part of the ported catalog `jahresabschluss`: the schemes of the
//! Körperschaftsteuer and Gewerbesteuer (ja-steuer-013 to -032), the Umsatzsteuererklärung
//! (ja-ust-*), the Einnahmenüberschussrechnung (ja-euer-*) and the E-Bilanz (ja-ebilanz-*), against
//! the pure modules of decuma-erklaerung. Called first by katalog_jahresabschluss::fall; None for
//! every other id.

use chrono::NaiveDate;
use decuma_abschluss::steuern::{Finanzierungsentgelte, Saetze};
use decuma_commands::Sprache;
use decuma_core::Betrag;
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
fn abschluss(kennung: &str, jahr: i32) -> Option<Vec<serde_json::Value>> {
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31)?;
    let alle = decuma_regelwerk::eingebaut();
    let bis = |ab: NaiveDate| -> Option<NaiveDate> {
        alle.iter()
            .map(|d| toml::from_str::<toml::Table>(&d.text).unwrap())
            .find(|t| {
                t.get("art").and_then(Value::as_str) == Some("abschluss")
                    && t.get("kennung").and_then(Value::as_str) == Some(kennung)
                    && t.get("gueltig_ab").map(|x| x.to_string()) == Some(ab.to_string())
            })?
            .get("gueltig_bis")
            .map(|x| x.to_string().parse().unwrap())
    };
    decuma_regelwerk::inhalte(&alle)
        .into_iter()
        .filter(|v| v.0 == Art::Abschluss && v.1 == kennung && v.2 <= ende)
        .max_by_key(|v| v.2)
        .filter(|v| bis(v.2).is_none_or(|b| b >= ende))
        .map(|v| v.3.as_array().unwrap().clone())
}

/// The rules of the schemes of a year, None when the year has no version.
fn regeln(jahr: i32) -> Option<Regeln> {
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
        "ja-steuer-013" | "ja-steuer-014" | "ja-steuer-015" => {
            let mut x = kst_basis(g);
            if id != "ja-steuer-013" {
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
        "ja-steuer-023" | "ja-steuer-024" | "ja-steuer-025" => {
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
        "ja-steuer-030" => return Err("the year 2028 has rule data".into()),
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
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let (_, k, ab, inhalt) = alle
        .into_iter()
        .find(|v| v.0 == Art::Formulardefinition && v.1 == "ust2a")
        .expect("ust2a");
    Definition::aus_eintraegen(&k, ab, inhalt.as_array().unwrap()).unwrap()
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
            if let Some(x) = b(z, k) {
                if ist != Some(x) {
                    diff.push(format!("Zeile {n} {k}: engine {ist:?}, expected {x}"));
                }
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
                if let Some(vk) = s(z, "vorsteuer_kz") {
                    if !traegt(vk, None) {
                        diff.push(format!("{key} -> Vorsteuer Kz {vk}"));
                    }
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

/// The cases of Year-end 2; None for every other id of the catalog.
pub fn fall(r: &Alle, f: &Value) -> Option<Result<(), String>> {
    let id = s(f, "id")?;
    if id.starts_with("ja-ust-") {
        return Some(ust_fall(r, f));
    }
    let n: u32 = id.strip_prefix("ja-steuer-").and_then(|n| n.parse().ok()).unwrap_or(0);
    if (13..=32).contains(&n) {
        return Some(steuer_fall(f));
    }
    None
}

/// The coverage items a passing case of Year-end 2 proves.
pub fn deckt(id: &str) -> &'static [&'static str] {
    match id {
        "ja-steuer-023" => &["abschluss.erklaerung.mindestbesteuerung"],
        "ja-steuer-027" => &["abschluss.erklaerung.verlustruecktrag"],
        "ja-steuer-026" => &["abschluss.erklaerung.gewerbeverlust"],
        "ja-steuer-013" => &["abschluss.erklaerung.nicht_abziehbar"],
        "ja-steuer-014" | "ja-steuer-021" => &["abschluss.erklaerung.beteiligung"],
        "ja-steuer-031" => &["abschluss.erklaerung.zuwendungen"],
        _ => &[],
    }
}
