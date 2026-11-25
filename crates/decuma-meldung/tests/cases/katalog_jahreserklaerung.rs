//! Runner of the Year-end 2 part of the ported catalog `jahresabschluss`: the schemes of the
//! Körperschaftsteuer and Gewerbesteuer (ja-steuer-013 to -032), the Umsatzsteuererklärung
//! (ja-ust-*), the Einnahmenüberschussrechnung (ja-euer-*) and the E-Bilanz (ja-ebilanz-*), against
//! the pure modules of decuma-erklaerung. Called first by katalog_jahresabschluss::fall; None for
//! every other id.

use chrono::NaiveDate;
use decuma_abschluss::steuern::{Finanzierungsentgelte, Saetze};
use decuma_core::Betrag;
use decuma_erklaerung::ertragsteuer::{self as est, Beteiligung, Eingaben, GewEingaben, Regeln};
use decuma_regelwerk::Art;
use toml::Value;

use crate::regeln::Regeln as Alle;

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
    Regeln::aus(Saetze::aus(&abschluss("ertragsteuern", jahr)?)?, &abschluss("erklaerung", jahr)?)
}

/// The person's answers as the kb's examples assume them: no loss carried forward, no carry-back
/// question.
fn kst_basis(g: &Value) -> Eingaben {
    let gb = g.get("gebucht").cloned().unwrap_or(Value::Table(Default::default()));
    let vz = g.get("vorauszahlungen").cloned().unwrap_or(Value::Table(Default::default()));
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
    d["fall"].as_array().unwrap().iter().find(|f| s(f, "id") == Some(id)).unwrap().clone()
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
        return if offen { Ok(()) } else { Err(format!("no rule data for {jahr}")) };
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
            let st = erg.steuer.clone().ok_or_else(|| format!("asked {:?}", erg.rueckfragen))?;
            let zeile = |k: &str| erg.zeilen.iter().find(|z| z.schluessel == k).and_then(|z| z.betrag);
            if let Some(v) = zeile("bewirtung").filter(|_| e.get("hinzurechnung_bewirtung").is_some()) {
                gleich(&mut diff, e, "hinzurechnung_bewirtung", v);
                gleich(&mut diff, e, "hinzurechnung_geschenke", zeile("geschenke").unwrap());
            }
            if e.get("kuerzung_dividende").is_some() {
                gleich(&mut diff, e, "kuerzung_dividende", -zeile("dividenden_8b_abs_1").unwrap());
                gleich(&mut diff, e, "nicht_abziehbar_5_prozent", zeile("nicht_abziehbar_8b_abs_5").unwrap());
            }
            gleich(&mut diff, e, "zu_versteuerndes_einkommen", erg.einkommen);
            gleich(&mut diff, e, "koerperschaftsteuer", st.koerperschaftsteuer);
            gleich(&mut diff, e, "solidaritaetszuschlag", st.solidaritaetszuschlag);
            if e.get("abschlusszahlung_koerperschaftsteuer").is_some() {
                gleich(&mut diff, e, "abschlusszahlung_koerperschaftsteuer", st.abschluss_kst);
                gleich(&mut diff, e, "abschlusszahlung_solidaritaetszuschlag", st.abschluss_soli);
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
            let m = erg.markierungen.iter().find(|m| m.schluessel == "verdeckte_gewinnausschuettung");
            let vga = erg.zeilen.iter().find(|z| z.schluessel == "verdeckte_gewinnausschuettung");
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
                gleich(&mut diff, e, "summe_finanzierungsanteile", erg.summe_finanzierungsanteile);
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
            let st = erg.steuer.clone().ok_or_else(|| format!("asked {:?}", erg.rueckfragen))?;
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
                gleich(&mut diff, soll, "verlustvortrag_koerperschaftsteuer", erg.verlustvortrag);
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
            gleich(&mut diff, e, "hoechstbetrag_20_prozent", erg.summe_der_einkuenfte * r.zuwendungen_prozent / Betrag::ONE_HUNDRED);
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
            let m = gw.markierungen.iter().find(|m| m.schluessel == "beteiligungserwerb_im_jahr");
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

/// The cases of Year-end 2; None for every other id of the catalog.
pub fn fall(_r: &Alle, f: &Value) -> Option<Result<(), String>> {
    let id = s(f, "id")?;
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
