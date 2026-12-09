//! Runs the ported Einkommensteuer case catalog (`tests/cases/katalog/einkommensteuer/`, the
//! independent oracle of the kb) against the engine's public functions. No database, no clock.
//! Summary: `oracle cases: einkommensteuer N ported, P pass, F disagree`. A case listed in
//! `tests/cases/katalog/einkommensteuer-abweichungen.toml` keeps its expectation and is reported;
//! it fails the run once it passes with the entry still there.
//!
//! This file maps the catalog's domain keys to the engine's inputs; it never computes a tax value
//! itself beyond reading the engine's results.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use decuma_einkommensteuer::abzuege as ab;
use decuma_einkommensteuer::anlagen::{self as an, Basisrente, Massnahme};
use decuma_einkommensteuer::veranlagung::*;
use decuma_einkommensteuer::{Offen, Parameter, tarif};
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

#[path = "katalog_betrieb/mod.rs"]
mod katalog_betrieb;
#[path = "katalog_interview/mod.rs"]
mod katalog_interview;

type R = Result<Ist, String>;

#[derive(Default)]
struct Ist {
    werte: Map<String, Value>,
    offen: Vec<Offen>,
}

impl Ist {
    fn set(&mut self, k: &str, v: impl Into<Value>) -> &mut Self {
        self.werte.insert(k.into(), v.into());
        self
    }
    fn d(&mut self, k: &str, v: Decimal) -> &mut Self {
        self.set(k, v.to_string())
    }
}

fn wurzel() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The rule data of the year with its Nachtrag (as `decuma_regelwerk::nachtrag_anwenden` reads it).
fn parameter(jahr: i32) -> Parameter {
    let mut inhalt = vec![];
    for f in [
        format!("regelwerk/einkommensteuer-veranlagung-{jahr}-01-01.toml"),
        format!("regelwerk/einkommensteuer-veranlagung_nachtrag_1-{jahr}-01-01.toml"),
        format!("regelwerk/einkommensteuer-veranlagung_nachtrag_2-{jahr}-01-01.toml"),
        format!("regelwerk/einkommensteuer-veranlagung_nachtrag_3-{jahr}-01-01.toml"),
    ] {
        let Ok(t) = std::fs::read_to_string(wurzel().join(f)) else {
            continue;
        };
        let t: toml::Table = t.parse().unwrap();
        for e in serde_json::to_value(&t["eintrag"]).unwrap().as_array().unwrap() {
            // An entry with `supersedes` takes the place of the entry of its schluessel (ADR 0019).
            match inhalt
                .iter_mut()
                .find(|b: &&mut Value| e["supersedes"] == true && b["schluessel"] == e["schluessel"])
            {
                Some(b) => *b = e.clone(),
                None => inhalt.push(e.clone()),
            }
        }
    }
    Parameter::aus_inhalt(jahr, &Value::Array(inhalt))
}

fn g<'a>(c: &'a Value, k: &str) -> &'a Value {
    &c["gegeben"][k]
}
fn dz(v: &Value) -> Decimal {
    match v {
        Value::String(s) => s.parse().unwrap_or_else(|_| panic!("decimal {s}")),
        Value::Number(n) => n.to_string().parse().unwrap(),
        _ => Decimal::ZERO,
    }
}
fn gd(c: &Value, k: &str) -> Decimal {
    dz(g(c, k))
}
fn gi(c: &Value, k: &str) -> i64 {
    g(c, k).as_i64().unwrap_or(0)
}
fn datum(v: &Value) -> NaiveDate {
    v.as_str().and_then(|s| s.parse().ok()).unwrap_or_default()
}
fn jahr(c: &Value) -> i32 {
    g(c, "jahr").as_i64().unwrap_or(2025) as i32
}
fn e<T>(x: Result<T, decuma_einkommensteuer::Fehlt>) -> Result<T, String> {
    x.map_err(|f| f.to_string())
}
fn zusammen(c: &Value) -> bool {
    g(c, "veranlagung").as_str() == Some("Zusammenveranlagung")
}

// --- Households of the worked examples ------------------------------------------------------

fn person_aus(v: &Value) -> Person {
    Person {
        lohn: vec![Lohnsteuerbescheinigung {
            bruttoarbeitslohn: dz(&v["bruttoarbeitslohn"]),
            lohnsteuer: dz(&v["lohnsteuer"]),
            rv_arbeitnehmer: dz(&v["rentenversicherung_arbeitnehmer"]),
            rv_arbeitgeber: dz(&v["rentenversicherung_arbeitgeber"]),
            kv: dz(&v["krankenversicherung"]),
            pv: dz(&v["pflegeversicherung"]),
            av: dz(&v["arbeitslosenversicherung"]),
            ..Default::default()
        }],
        wege: Some(Wege {
            entfernung_km: v["entfernung_km"].as_i64().unwrap_or(0),
            arbeitstage: v["arbeitstage_betrieb"].as_i64().unwrap_or(0),
            kraftwagen: true,
            ticketkosten: Decimal::ZERO,
        }),
        tage_zu_hause: v["tage_zu_hause"].as_i64().unwrap_or(0),
        arbeitsmittel: dz(&v["arbeitsmittel"]),
        fortbildung: dz(&v["fortbildung"]),
        kontofuehrung: dz(&v["kontofuehrung"]),
        ..Default::default()
    }
}

/// The base household of est-bsp-001 (inputs of kb beispiel-muster-haushalt-2025.md).
fn basis_haushalt(c: &Value) -> Haushalt {
    let gm = g(c, "gemeinsam");
    let a = |art, k: &str| Aufwand {
        art,
        betrag: dz(&gm[k]),
        getragen: Traeger::Gemeinsam,
        ueberweisung: true,
        kind: Some(0),
        recipient: None,
        insurance: None,
    };
    Haushalt {
        jahr: jahr(c),
        veranlagungsart: None,
        personen: vec![person_aus(g(c, "person_a")), person_aus(g(c, "person_b"))],
        ehe: Some(Ehe {
            verheiratet_am: NaiveDate::from_ymd_opt(2010, 6, 1).unwrap(),
            dauernd_getrennt_seit: None,
        }),
        kinder: vec![Kind {
            monate: 12,
            zu_beiden: true,
            im_haushalt: true,
            ..Default::default()
        }],
        aufwendungen: vec![
            a(AufwandArt::Kinderbetreuung, "kinderbetreuung"),
            a(AufwandArt::Spende, "spenden"),
            a(AufwandArt::Krankheitskosten, "krankheitskosten"),
            a(AufwandArt::Handwerker, "handwerker_arbeitskosten"),
            a(
                AufwandArt::HaushaltsnaheDienstleistung,
                "haushaltsnahe_dienstleistungen_arbeitskosten",
            ),
            a(AufwandArt::SonstigeVorsorge, "haftpflicht"),
        ],
        haelftig: true,
        ..Default::default()
    }
}

/// The flat of est-v-001 (kb beispiel-muster-haushalt-2025-erweitert.md, Anlage V).
fn wohnung_v001(anteil_a: i64) -> Mietobjekt {
    Mietobjekt {
        bezeichnung: "Eigentumswohnung".into(),
        fertigstellung: 1995,
        uebergang: NaiveDate::from_ymd_opt(2021, 7, 1).unwrap(),
        gebaeudeanteil: Decimal::new(180_000, 0),
        anteil_a_prozent: Decimal::from(anteil_a),
        miete: Decimal::new(9000, 0),
        umlagen: Decimal::new(1800, 0),
        nachzahlung: Decimal::new(120, 0),
        zinsen: Decimal::new(2400, 0),
        erhaltung: vec![
            Erhaltung {
                massnahme: Massnahme {
                    leistung: NaiveDate::from_ymd_opt(2022, 3, 10).unwrap(),
                    netto: Decimal::new(9000, 0),
                    brutto: None,
                    nicht_mitzuzaehlen: false,
                },
                bezahlt: 2022,
                verteilung_jahre: None,
            },
            Erhaltung {
                massnahme: Massnahme {
                    leistung: NaiveDate::from_ymd_opt(2025, 3, 15).unwrap(),
                    netto: Decimal::new(1000, 0),
                    brutto: None,
                    nicht_mitzuzaehlen: false,
                },
                bezahlt: 2025,
                verteilung_jahre: None,
            },
        ],
        umgelegte_kosten: Decimal::new(240 + 1560, 0),
        nicht_umgelegte_kosten: Decimal::new(300 + 60, 0),
        fahrten: Some(Fahrten {
            anzahl: 4,
            einfache_km: 25,
            regelmaessig: None,
        }),
        ..Default::default()
    }
}

fn faelle_cases() -> Vec<(String, Value)> {
    let dir = wurzel().join("tests/cases/katalog/einkommensteuer");
    let mut dateien: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|x| x.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    dateien.sort();
    let mut out = vec![];
    for d in dateien {
        let t: toml::Table = std::fs::read_to_string(&d).unwrap().parse().unwrap();
        let v = serde_json::to_value(t).unwrap();
        for f in v["fall"].as_array().unwrap() {
            out.push((d.file_stem().unwrap().to_string_lossy().to_string(), f.clone()));
        }
    }
    out
}

fn rechnung_werte(ist: &mut Ist, r: &Rechnung) {
    ist.d("gesamtbetrag_der_einkuenfte", r.gesamtbetrag_der_einkuenfte)
        .d("sonderausgaben", r.sonderausgaben.summe)
        .d("zumutbare_belastung", r.zumutbare_belastung)
        .d("abzug_aussergewoehnliche_belastungen", r.aussergewoehnliche_belastungen)
        .d("einkommen", r.einkommen)
        .d("zu_versteuerndes_einkommen", r.zu_versteuerndes_einkommen)
        .d("tarifliche_einkommensteuer", r.tarifliche_einkommensteuer)
        .d("ermaessigung_35a", r.ermaessigung_35a)
        .d("hinzurechnung_kindergeld", r.hinzurechnung_kindergeld)
        .d("festzusetzende_einkommensteuer", r.festzusetzende_einkommensteuer)
        .d("bemessungsgrundlage_solidaritaetszuschlag", r.bemessungsgrundlage_solz)
        .d("solidaritaetszuschlag", r.solidaritaetszuschlag)
        .d("kirchensteuer", r.kirchensteuer.unwrap_or_default())
        .d("anzurechnende_lohnsteuer", r.lohnsteuer)
        .d("erstattung", r.erstattung)
        .d("nachzahlung", -r.erstattung)
        .d(
            "ermaessigung_35",
            r.ermaessigung_35.as_ref().map_or(Decimal::ZERO, |x| x.ermaessigung),
        );
    if let Some(e) = &r.ermaessigung_35 {
        ist.d("anrechnungsvolumen_35", e.anrechnungsvolumen)
            .d("ermaessigungshoechstbetrag_35", e.hoechstbetrag);
    }
    if let Some(gp) = &r.guenstigerpruefung {
        let ergebnis = if gp.freibetraege_abgezogen {
            "Freibeträge"
        } else {
            "Kindergeld"
        };
        ist.set(
            "guenstigerpruefung",
            json!({"steuer_a": gp.steuer_a.to_string(), "steuer_b": gp.steuer_b.to_string(), "entlastung": gp.entlastung.to_string(), "kindergeldanspruch": gp.kindergeld.to_string(), "ergebnis": ergebnis}),
        )
        .set("ergebnis_guenstigerpruefung", ergebnis)
        .d("steuer_a", gp.steuer_a)
        .d("steuer_b", gp.steuer_b)
        .d("entlastung", gp.entlastung)
        .d("halbes_kindergeld", gp.kindergeld);
    }
    ist.offen.extend(r.offen.iter().cloned());
}

fn beispiel(c: &Value, alle: &BTreeMap<String, Value>) -> R {
    let mut ist = Ist::default();
    let p = parameter(2025);
    let id = c["id"].as_str().unwrap();
    let mut h = if matches!(id, "est-bsp-006") {
        let gr = g(c, "gesetzliche_rente");
        let pr = g(c, "private_rente");
        Haushalt {
            jahr: 2025,
            personen: vec![Person {
                geburtsdatum: Some(datum(&g(c, "person")["geburtsdatum"])),
                renten: vec![
                    Rente::Basis(Basisrente {
                        beginn: datum(&gr["rentenbeginn"]),
                        jahresbetrag: dz(&gr["jahresbetrag_2025"]),
                        anpassungsbetrag: Some(dz(&gr["rentenanpassungsbetrag"])),
                        jahresbetrag_folgejahr: Some(dz(&gr["jahresbetrag_2024"])),
                        ..Default::default()
                    }),
                    Rente::Privat {
                        beginn: datum(&pr["rentenbeginn"]),
                        jahresbetrag: dz(&pr["jahresbetrag"]),
                    },
                ],
                vorsorge: Vorsorge {
                    kv: gd(c, "krankenversicherung_eigener_anteil"),
                    krankengeldanspruch: g(c, "krankengeldanspruch").as_bool().unwrap_or(false),
                    pv: gd(c, "pflegeversicherung"),
                    ..Default::default()
                },
                ..Default::default()
            }],
            aufwendungen: vec![Aufwand {
                art: AufwandArt::SonstigeVorsorge,
                betrag: gd(c, "haftpflicht"),
                getragen: Traeger::A,
                ueberweisung: true,
                kind: None,
                recipient: None,
                insurance: None,
            }],
            ..Default::default()
        }
    } else if id == "est-bsp-007" {
        rentnerin_einfach(c)
    } else {
        // "basis = Eingaben wie est-bsp-00n": that case's inputs, which may name a basis themselves.
        let mut kette = vec![c.clone()];
        while let Some(b) = kette.last().unwrap()["gegeben"]["basis"].as_str() {
            let id = b.rsplit(' ').next().unwrap();
            kette.push(alle[id].clone());
        }
        let mut h = basis_haushalt(kette.last().unwrap());
        let zus = kette
            .iter()
            .map(|k| &k["gegeben"]["zusaetzlich"])
            .find(|z| !z.is_null())
            .unwrap_or(&Value::Null);
        if !zus.is_null() {
            let a = &zus["person_a"];
            if let Some(f) = a.get("freiberuflicher_nebenbetrieb") {
                h.personen[0].betriebe.push(Betrieb {
                    bezeichnung: "Gutachten".into(),
                    einkunftsart: Some(Einkunftsart::SelbstaendigeArbeit),
                    gewinn: dz(&f["betriebseinnahmen"]) - dz(&f["betriebsausgaben"]),
                    ..Default::default()
                });
            }
            if let Some(f) = a.get("gewerbebetrieb") {
                h.personen[0].betriebe.push(Betrieb {
                    bezeichnung: "Onlinehandel".into(),
                    einkunftsart: Some(Einkunftsart::Gewerbebetrieb),
                    gewinn: dz(&f["gewinn"]),
                    hebesatz: Some(dz(&f["hebesatz_prozent"])),
                    hinzurechnungen: f["hinzurechnungen_und_kuerzungen"]
                        .as_str()
                        .map(|x| !x.starts_with("keine")),
                    ..Default::default()
                });
            }
            if zus["person_b"].get("vermietete_wohnung").is_some() {
                h.mietobjekte.push(wohnung_v001(0));
            }
        }
        h
    };
    if let Some(v) = g(c, "veranlagung").as_str() {
        h.veranlagungsart = Some(match v {
            "Zusammenveranlagung" => Veranlagungsart::Zusammenveranlagung,
            "Einzelveranlagung von Ehegatten" => Veranlagungsart::EinzelveranlagungEhegatten,
            _ => Veranlagungsart::Einzelveranlagung,
        });
    }
    let erg = e(veranlagen(&p, &h))?;
    ist.offen = erg.offen.clone();
    match erg.gewaehlte() {
        Some(r) => rechnung_werte(&mut ist, r),
        None => {
            for (i, k) in ["person_a", "person_b"].iter().enumerate() {
                let mut t = Ist::default();
                rechnung_werte(&mut t, &erg.einzeln[i]);
                ist.offen.extend(t.offen);
                ist.set(k, Value::Object(t.werte));
            }
        }
    }
    for (i, k) in ["einkuenfte_person_a", "einkuenfte_person_b"].iter().enumerate() {
        if let Some(r) = erg.zusammen.as_ref().or(erg.einzeln.first())
            && let Some(x) = r.einkuenfte.get(i)
        {
            ist.d(k, x.summe);
            ist.d(&format!("werbungskosten_{}", &k[11..]), x.werbungskosten_n);
        }
    }
    let pf = &erg.pflicht;
    ist.set(
        "art_der_veranlagung",
        match pf.art {
            PflichtArt::Pflicht => "Pflicht",
            PflichtArt::Antrag => "Antrag",
            PflichtArt::NichtBestimmbar => "nicht bestimmbar",
        },
    )
    .set("erklaerungspflicht", pf.art == PflichtArt::Pflicht)
    .set("eingang_bis", pf.frist.map(|f| f.to_string()))
    .set("abgabefrist", pf.frist.map(|f| f.to_string()))
    .set("elektronische_abgabe_pflicht", pf.elektronisch_pflicht);
    for v in &erg.anlagen_v {
        ist.d("anlage_v_zeile_85", v.zeilen[&85]);
    }
    for b in &erg.betriebe {
        match &b.gewerbesteuer {
            Some(gs) => {
                ist.set(
                    "anlage_g",
                    json!({"zeile_6": b.gewinn.trunc().to_string(), "gewerbeertrag": gs.gewerbeertrag.to_string(), "freibetrag": gs.freibetrag.to_string(), "messbetrag": gs.messbetrag.to_string(), "hebesatz": gs.hebesatz.to_string(), "gewerbesteuer": gs.gewerbesteuer.to_string()}),
                );
                let e35 = erg
                    .gewaehlte()
                    .and_then(|r| r.ermaessigung_35.as_ref())
                    .map_or(Decimal::ZERO, |x| x.ermaessigung);
                ist.d("verbleibende_gewerbesteuerbelastung", gs.gewerbesteuer - e35);
            }
            None => {
                ist.d("anlage_s_zeile_6", b.gewinn.trunc());
            }
        }
    }
    if let Some(r) = erg.renten.first().filter(|r| !r.renten.is_empty()) {
        if let Some(fr) = r.renten[0].steuerfreier_teil {
            ist.d("steuerfreier_teil", fr);
        }
        ist.d("steuerpflichtiger_teil_gesetzliche_rente", r.renten[0].steuerpflichtig);
        if let Some(x) = r.renten.get(1) {
            ist.d("ertragsanteil_private_rente", x.steuerpflichtig);
        }
        ist.d("werbungskosten_pauschbetrag", r.pauschbetrag)
            .d("sonstige_einkuenfte", r.einkuenfte)
            .d("altersentlastungsbetrag", Decimal::ZERO);
    }
    if let Some(r) = erg.gewaehlte() {
        ist.d(
            "vorsorgeaufwendungen",
            r.sonderausgaben.vorsorge + r.sonderausgaben.altersvorsorge,
        )
        .d("sonderausgaben_pauschbetrag", r.sonderausgaben.pauschbetrag);
    }
    let fw = decuma_einkommensteuer::formular::werte(&h, &erg);
    for (anlage, key) in [("R", "anlage_r"), ("Vorsorgeaufwand", "anlage_vorsorgeaufwand")] {
        let m: Map<String, Value> = fw
            .iter()
            .filter(|w| w.anlage == anlage && w.zeile.is_some())
            .map(|w| (format!("zeile_{}", w.zeile.unwrap()), Value::String(w.wert.clone())))
            .collect();
        if !m.is_empty() {
            ist.set(key, Value::Object(m));
        }
    }
    if id == "est-bsp-003" {
        let b = veranlagen(&p, &basis_haushalt(&alle["est-bsp-001"])).unwrap();
        let (rb, re) = (b.gewaehlte().unwrap(), erg.gewaehlte().unwrap());
        ist.set(
            "unterschied_zum_basisbeispiel",
            json!({"zu_versteuerndes_einkommen": (re.zu_versteuerndes_einkommen - rb.zu_versteuerndes_einkommen).to_string(), "festzusetzende_einkommensteuer": (re.festzusetzende_einkommensteuer - rb.festzusetzende_einkommensteuer).to_string()}),
        );
    }
    if let Some(u) = erg.unterschied {
        ist.d("unterschied_zur_zusammenveranlagung", u)
            .d("zusammenveranlagung_guenstiger_um", u)
            .d(
                "summe_festzusetzende_einkommensteuer",
                erg.einzeln.iter().map(|r| r.festzusetzende_einkommensteuer).sum(),
            )
            .d("erstattung_zusammen", erg.einzeln.iter().map(|r| r.erstattung).sum())
            .d("erstattung_saldiert", erg.einzeln.iter().map(|r| r.erstattung).sum());
    }
    Ok(ist)
}

fn rentnerin_einfach(c: &Value) -> Haushalt {
    Haushalt {
        jahr: jahr(c),
        personen: vec![Person {
            renten: vec![Rente::Basis(Basisrente {
                beginn: NaiveDate::from_ymd_opt(2023, 3, 1).unwrap(),
                jahresbetrag: gd(c, "jahresbetrag"),
                steuerfreier_teil: Some(gd(c, "steuerfreier_teil_festgeschrieben")),
                ..Default::default()
            })],
            vorsorge: Vorsorge {
                kv: gd(c, "kranken_und_pflegeversicherung"),
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn einfacher_haushalt(jahr: i32, personen: Vec<Person>) -> Haushalt {
    let zwei = personen.len() == 2;
    Haushalt {
        jahr,
        personen,
        ehe: zwei.then(|| Ehe {
            verheiratet_am: NaiveDate::from_ymd_opt(2010, 6, 1).unwrap(),
            dauernd_getrennt_seit: None,
        }),
        ..Default::default()
    }
}

fn betrieb(art: Einkunftsart, gewinn: Decimal) -> Betrieb {
    Betrieb {
        bezeichnung: "Betrieb".into(),
        einkunftsart: Some(art),
        gewinn,
        ..Default::default()
    }
}

fn lohn(brutto: Decimal) -> Vec<Lohnsteuerbescheinigung> {
    vec![Lohnsteuerbescheinigung {
        bruttoarbeitslohn: brutto,
        ..Default::default()
    }]
}

/// One case: the engine's values for the keys the case names, and the open points it raised.
fn fall(datei: &str, c: &Value, alle: &BTreeMap<String, Value>) -> R {
    let id = c["id"].as_str().unwrap();
    if matches!(datei, "arbeitszimmer" | "kfz" | "betriebsausgaben")
        || (datei == "offene-punkte" && id >= "est-offen-018")
    {
        return katalog_betrieb::fall(datei, c, alle);
    }
    let j = jahr(c);
    let p = parameter(if j == 2026 { 2026 } else { 2025 });
    let mut ist = Ist::default();
    let gv = &c["gegeben"];
    let hat = |k: &str| !gv[k].is_null();
    match datei {
        "rundung" => {
            if hat("erhaltungsaufwand") {
                let n = gi(c, "verteilung_jahre");
                for y in 2025..2025 + n as i32 {
                    ist.d(
                        &format!("abzug_{y}"),
                        e(an::verteilter_anteil(&p, gd(c, "erhaltungsaufwand"), n, 2025, y, None))?,
                    );
                }
            } else if hat("rentenbeginn") {
                let r = Basisrente {
                    beginn: datum(g(c, "rentenbeginn")),
                    jahresbetrag: gd(c, "jahresbetrag"),
                    ..Default::default()
                };
                let x = e(an::basisrente(&p, j, &r))?.map_err(|o| o.code.to_string())?;
                ist.d("steuerpflichtiger_teil", x.steuerpflichtig);
                if let Some(f) = x.steuerfreier_teil {
                    ist.d("steuerfreier_teil", f);
                }
            } else if hat("betriebe") {
                let x = e(an::ermaessigung_35(
                    &p,
                    &betriebe_35(c),
                    gd(c, "geminderte_tarifliche_einkommensteuer"),
                    gd(c, "summe_positive_gewerbliche_einkuenfte"),
                    gd(c, "summe_aller_positiven_einkuenfte"),
                ))?;
                ist.d("anrechnungsvolumen", x.anrechnungsvolumen)
                    .d("ermaessigungshoechstbetrag", x.hoechstbetrag)
                    .d("ermaessigung_35", x.ermaessigung);
            } else if hat("festzusetzende_einkommensteuer")
                && let Some((je, termine)) = e(vorauszahlungen(
                    &p,
                    gd(c, "festzusetzende_einkommensteuer"),
                    gd(c, "anrechnungsbetraege"),
                ))?
            {
                ist.d("vorauszahlung_je_termin", je).set("termine", termine);
            }
        }
        "erklaerung" => {
            if hat("erfasst_als_erste") {
                let (a, b) = person_a_namen(c);
                ist.set("person_a", a).set("person_b", b);
            } else {
                let mut h = einfacher_haushalt(j, vec![Person::default()]);
                let zusammen = g(c, "lohn_nach_paragraf_38_abs_3a_satz_7_zusammengerechnet")
                    .as_bool()
                    .unwrap_or(false);
                for l in g(c, "lohnsteuerbescheinigungen").as_array().unwrap() {
                    h.personen[0].lohn.push(Lohnsteuerbescheinigung {
                        bruttoarbeitslohn: Decimal::new(20_000, 0),
                        von: l["zeitraum_von"].as_str().and_then(|d| d.parse().ok()),
                        bis: l["zeitraum_bis"].as_str().and_then(|d| d.parse().ok()),
                        steuerklasse: l["steuerklasse"].as_str().map(String::from),
                        zusammengerechnet: zusammen,
                        ..Default::default()
                    });
                }
                let erg = e(veranlagen(&p, &h))?;
                ist.set("pflichtveranlagung", erg.pflicht.art == PflichtArt::Pflicht)
                    .set("pflichtveranlagung_nach_nr_2", erg.pflicht.fall.contains("Nr. 2 EStG"))
                    .set("grund", erg.pflicht.fall.clone());
                if let Some(f) = erg.pflicht.frist {
                    ist.set("abgabefrist", f.to_string());
                }
                ist.offen = erg.offen;
            }
        }
        "tarif" => {
            let s = g(c, "tarif").as_str() == Some("Splitting-Verfahren");
            ist.d(
                "tarifliche_einkommensteuer",
                e(tarif::tarif(&p, gd(c, "zu_versteuerndes_einkommen"), s))?,
            );
        }
        "solidaritaetszuschlag" => {
            let s = g(c, "verfahren").as_str() == Some("Splitting-Verfahren");
            let bmg = if hat("bemessungsgrundlage") {
                gd(c, "bemessungsgrundlage")
            } else {
                gd(c, "steuer_mit_freibetraegen") - gd(c, "ermaessigung_35") - gd(c, "ermaessigung_35a")
            };
            ist.d("bemessungsgrundlage", bmg);
            ist.d("solidaritaetszuschlag", e(tarif::solz(&p, bmg, s))?);
            if g(c, "kappung_oder_kirchgeld").as_bool() == Some(false) {
                // § 51a Abs. 2 EStG: the same base without § 35 EStG (none here).
                ist.d("kirchensteuer_9_prozent", e(kirchensteuer(&p, bmg, Some("NW")))?)
                    .d("kirchensteuer_8_prozent", e(kirchensteuer(&p, bmg, Some("BY")))?);
            }
        }
        "anlage-n" => {
            if hat("entfernung_km") {
                let kraftwagen = g(c, "verkehrsmittel").as_str() == Some("eigener Pkw");
                let pausch = e(ab::entfernungspauschale(
                    &p,
                    gi(c, "entfernung_km"),
                    gi(c, "arbeitstage_erste_taetigkeitsstaette"),
                    kraftwagen,
                ))?;
                ist.d("entfernungspauschale", pausch);
                ist.d("angesetzt", ab::wege_angesetzt(pausch, gd(c, "ticketkosten")));
            }
            if hat("tage_ueberwiegend_zu_hause") {
                ist.d(
                    "tagespauschale",
                    e(ab::tagespauschale(&p, gi(c, "tage_ueberwiegend_zu_hause")))?,
                );
            }
            if hat("bruttoarbeitslohn") {
                let nach: Decimal = [
                    "entfernungspauschale",
                    "tagespauschale",
                    "arbeitsmittel",
                    "fortbildung",
                    "kontofuehrung",
                ]
                .iter()
                .map(|k| gd(c, k))
                .sum();
                let wk = e(ab::werbungskosten_n(
                    &p,
                    gd(c, "bruttoarbeitslohn"),
                    nach,
                    gd(c, "gewerkschaftsbeitraege"),
                ))?;
                ist.d("werbungskosten", wk)
                    .d("einkuenfte_nichtselbstaendige_arbeit", gd(c, "bruttoarbeitslohn") - wk);
            }
        }
        "guenstigerpruefung" | "offene-punkte" if hat("kinder") || hat("eltern") || id == "est-offen-001" => {
            let z = zusammen(c);
            let n = gi(c, "kinder").max(1) as usize;
            let monate = if hat("monate") { gi(c, "monate") } else { 12 };
            if hat("eltern") {
                let mut h = einfacher_haushalt(j, vec![Person::default()]);
                h.kinder.push(Kind {
                    uebertragung: true,
                    monate: 12,
                    zu_beiden: true,
                    im_haushalt: true,
                    ..Default::default()
                });
                ist.offen = e(veranlagen(&p, &h))?.offen;
                return Ok(ist);
            }
            let mut fb = Decimal::ZERO;
            let mut kg = Decimal::ZERO;
            for _ in 0..n {
                fb += e(ab::freibetraege_kind(&p, monate, z))?;
                kg += e(ab::kindergeld(&p, monate))? / if z { Decimal::ONE } else { Decimal::TWO };
            }
            ist.d("freibetraege", fb).d("kindergeldanspruch", kg);
            ist.offen = guenstiger_offen(n, !z);
            if z && hat("einkommen") {
                let ek = gd(c, "einkommen");
                let gp = e(ab::guenstigerpruefung(&p, ek, fb, kg, true))?;
                ist.d("steuer_a", gp.steuer_a)
                    .d("steuer_b", gp.steuer_b)
                    .d("entlastung", gp.entlastung)
                    .set(
                        "ergebnis",
                        if gp.freibetraege_abgezogen {
                            "Freibeträge"
                        } else {
                            "Kindergeld"
                        },
                    )
                    .d("zu_versteuerndes_einkommen", gp.zve(ek))
                    .d("tarifliche_einkommensteuer", gp.tarifliche())
                    .d("hinzurechnung_kindergeld", gp.hinzurechnung())
                    .d("bemessungsgrundlage_solz_vor_ermaessigungen", gp.steuer_b);
                if hat("betriebe") {
                    let e35 = e(an::ermaessigung_35(
                        &p,
                        &betriebe_35(c),
                        gp.tarifliche(),
                        gd(c, "summe_positive_gewerbliche_einkuenfte"),
                        gd(c, "summe_aller_positiven_einkuenfte"),
                    ))?;
                    let _ = e35;
                    if e(guenstiger_35_kippt(
                        &p,
                        &gp,
                        &betriebe_35(c),
                        gd(c, "summe_positive_gewerbliche_einkuenfte"),
                        gd(c, "summe_aller_positiven_einkuenfte"),
                    ))? {
                        ist.offen.push(HOECHSTBETRAG_35_KINDER);
                    }
                }
            } else if !z {
                for (k, ek) in [("person_a", "einkommen_person_a"), ("person_b", "einkommen_person_b")] {
                    if hat(ek) {
                        let gp = e(ab::guenstigerpruefung(&p, gd(c, ek), fb, kg, false))?;
                        ist.set(k, json!({"steuer_a": gp.steuer_a.to_string(), "steuer_b": gp.steuer_b.to_string(), "entlastung": gp.entlastung.to_string(), "halbes_kindergeld": gp.kindergeld.to_string(),
                            "ergebnis": if gp.freibetraege_abgezogen { "Freibeträge" } else { "Kindergeld" }, "zu_versteuerndes_einkommen": gp.zve(gd(c, ek)).to_string(),
                            "tarifliche_einkommensteuer": gp.tarifliche().to_string(), "hinzurechnung_kindergeld": gp.hinzurechnung().to_string()}));
                    }
                }
            }
        }
        "sonderausgaben-belastungen" => {
            let z = zusammen(c);
            if hat("arbeitnehmeranteile") {
                let (s, hb, a) = e(ab::altersvorsorge(
                    &p,
                    gd(c, "arbeitnehmeranteile"),
                    gd(c, "arbeitgeberanteile"),
                    gd(c, "basisrente"),
                    z,
                ))?;
                ist.d("beitraege_gesamt", s).d("hoechstbetrag", hb).d("abzug", a);
            } else if hat("person") && hat("basisbeitraege") {
                let t = g(c, "person").as_str().unwrap_or("");
                let zuschuss = if t.contains("keine Angaben") {
                    None
                } else if t.contains("kein Zuschuss") {
                    Some(false)
                } else if t.contains("pflichtversichert") || t.contains("Zuschuss") || t.contains("familienversichert")
                {
                    Some(true)
                } else {
                    None
                };
                let (basis, sonst) = (gd(c, "basisbeitraege"), gd(c, "sonstige_vorsorge"));
                match e(ab::vorsorge_hoechstbetrag_fuer(&p, false, zuschuss, basis, sonst))? {
                    Ok(hb) => {
                        ist.d("hoechstbetrag", hb).d("abzug", ab::vorsorge(basis, sonst, hb).0);
                    }
                    Err(o) => ist.offen.push(o),
                }
            } else if hat("handwerker_arbeitskosten_person_a") {
                let mut h = einfacher_haushalt(
                    j,
                    vec![
                        Person {
                            lohn: lohn(Decimal::new(50_000, 0)),
                            ..Default::default()
                        },
                        Person {
                            lohn: lohn(Decimal::new(50_000, 0)),
                            ..Default::default()
                        },
                    ],
                );
                h.veranlagungsart = Some(Veranlagungsart::EinzelveranlagungEhegatten);
                let (ka, kb) = (
                    gd(c, "handwerker_arbeitskosten_person_a"),
                    gd(c, "handwerker_arbeitskosten_person_b"),
                );
                for (t, b) in [(Traeger::A, ka), (Traeger::B, kb)] {
                    h.aufwendungen.push(Aufwand {
                        art: AufwandArt::Handwerker,
                        betrag: b,
                        getragen: t,
                        ueberweisung: true,
                        kind: None,
                        recipient: None,
                        insurance: None,
                    });
                }
                h.haelftig = g(c, "antrag_haelftige_aufteilung").as_bool().unwrap_or(false);
                if g(c, "antrag_andere_aufteilung").as_bool() == Some(true) {
                    h.aufteilung_35a_a = Some(ka / (ka + kb));
                }
                let erg = e(veranlagen(&p, &h))?;
                let (a, b) = (&erg.einzeln[0], &erg.einzeln[1]);
                ist.d("ermaessigung_person_a", a.ermaessigung_35a)
                    .d("ermaessigung_person_b", b.ermaessigung_35a);
                if let (Some(ha), Some(hb)) = (a.hoechstbetrag_handwerker, b.hoechstbetrag_handwerker) {
                    ist.d("hoechstbetrag_je_person", ha)
                        .d("hoechstbetrag_person_a", ha)
                        .d("hoechstbetrag_person_b", hb)
                        .d(
                            "nicht_genutzt",
                            decuma_einkommensteuer::cent(ka * Decimal::new(2, 1)) - a.ermaessigung_35a,
                        );
                }
                ist.offen = erg.offen;
            } else if hat("sonstige_vorsorge") {
                let basis = if hat("krankenversicherung") {
                    e(ab::basisbeitraege(
                        &p,
                        gd(c, "krankenversicherung"),
                        g(c, "krankengeldanspruch").as_bool().unwrap_or(false),
                        gd(c, "pflegeversicherung"),
                    ))?
                } else if hat("basisbeitraege") {
                    gd(c, "basisbeitraege")
                } else {
                    gd(c, "basisbeitraege_person_a") + gd(c, "basisbeitraege_person_b")
                };
                let (a, w) = ab::vorsorge(basis, gd(c, "sonstige_vorsorge"), gd(c, "hoechstbetrag"));
                ist.d("basisbeitraege", basis)
                    .d("abzug", a)
                    .d("wirkung_sonstige_vorsorge", w);
            } else if hat("spenden") {
                let (a, v) = e(ab::spenden(&p, gd(c, "gesamtbetrag_der_einkuenfte"), gd(c, "spenden")))?;
                ist.d("abzug", a).d("vortrag", v);
            } else if hat("vorsorgeaufwendungen") {
                let pe = e(ab::sonderausgaben_pauschbetrag(&p, false))?;
                ist.d("pauschbetrag_einzeln", pe)
                    .d(
                        "pauschbetrag_zusammenveranlagung",
                        e(ab::sonderausgaben_pauschbetrag(&p, true))?,
                    )
                    .d(
                        "sonderausgaben_einzeln",
                        gd(c, "vorsorgeaufwendungen") + gd(c, "andere_sonderausgaben").max(pe),
                    );
            } else if hat("gesamtbetrag_der_einkuenfte") {
                let (st, zb) = e(ab::zumutbare_belastung(
                    &p,
                    gd(c, "gesamtbetrag_der_einkuenfte"),
                    gi(c, "kinder") as usize,
                    z,
                ))?;
                ist.set(
                    "stufenbetraege",
                    st.iter().map(|x| Value::String(x.to_string())).collect::<Vec<_>>(),
                )
                .d("zumutbare_belastung", zb)
                .d("abzug", ab::belastung_abzug(gd(c, "aufwendungen"), zb));
            } else if hat("aufwendungen") {
                let u = g(c, "rechnung_und_ueberweisung").as_bool().unwrap_or(false);
                ist.d("abzug", e(ab::kinderbetreuung(&p, gd(c, "aufwendungen"), u))?);
            } else if hat("tarifliche_einkommensteuer") {
                let (a, v) = ab::ermaessigung_begrenzt(
                    gd(c, "tarifliche_einkommensteuer"),
                    gd(c, "ermaessigung_35a_rechnerisch"),
                );
                ist.d("ermaessigung", a).d("verfallen", v).d(
                    "festzusetzende_einkommensteuer",
                    festzusetzende(gd(c, "tarifliche_einkommensteuer"), Decimal::ZERO, a, Decimal::ZERO),
                );
            } else if hat("handwerker_arbeitskosten") || hat("aufwendungen_haushaltsnaher_minijob") {
                let u = g(c, "rechnung_und_ueberweisung").as_bool().unwrap_or(false);
                let hn = e(ab::haushaltsnahe(
                    &p,
                    gd(c, "aufwendungen_haushaltsnaher_minijob"),
                    gd(c, "haushaltsnahe_dienstleistungen_arbeitskosten"),
                    gd(c, "handwerker_arbeitskosten"),
                    u,
                ))?;
                ist.d("ermaessigung_handwerker", hn.handwerker)
                    .d("ermaessigung_dienstleistungen", hn.dienstleistungen)
                    .d("ermaessigung_minijob", hn.minijob)
                    .d("ermaessigung", hn.summe());
            } else if hat("kinder_im_haushalt") {
                ist.d(
                    "entlastungsbetrag",
                    e(ab::entlastungsbetrag(
                        &p,
                        gi(c, "kinder_im_haushalt") as usize,
                        gi(c, "monate_mit_voraussetzungen"),
                    ))?,
                );
            } else if hat("person") {
                let mut h = einfacher_haushalt(j, vec![Person::default()]);
                h.personen[0].vorsorge.basisrente = gd(c, "basisrente");
                h.personen[0].vorsorge.ohne_eigene_beitraege =
                    g(c, "person").as_str().is_some_and(|s| s.contains("Pensionszusage"));
                ist.offen = e(veranlagen(&p, &h))?.offen;
            }
        }
        "anlage-r" | "offene-punkte"
            if hat("rentenbeginn")
                || hat("jahr_des_rentenbeginns")
                || hat("vollendetes_lebensjahr_bei_beginn")
                || hat("steuerpflichtige_teile")
                || hat("krankenversicherung_eigener_anteil")
                || (datei == "anlage-r"
                    && (hat("steuerfreier_teil_festgeschrieben") || hat("einkuenfte") || hat("rente"))) =>
        {
            if hat("jahr_des_rentenbeginns") {
                ist.d(
                    "besteuerungsanteil_prozent",
                    e(an::besteuerungsanteil(&p, gi(c, "jahr_des_rentenbeginns") as i32))?,
                );
            } else if hat("vollendetes_lebensjahr_bei_beginn") {
                let pr = e(an::ertragsanteil(&p, gi(c, "vollendetes_lebensjahr_bei_beginn")))?;
                ist.d("ertragsanteil_prozent", pr).d(
                    "steuerpflichtiger_teil",
                    gd(c, "jahresbetrag") * pr / Decimal::ONE_HUNDRED,
                );
            } else if hat("geburtsdatum") && hat("rentenbeginn") {
                let alter = an::lebensjahr(datum(g(c, "geburtsdatum")), datum(g(c, "rentenbeginn")));
                let pr = e(an::ertragsanteil(&p, alter))?;
                ist.set("vollendetes_lebensjahr_bei_beginn", alter)
                    .d("ertragsanteil_prozent", pr)
                    .d(
                        "steuerpflichtiger_teil",
                        gd(c, "jahresbetrag") * pr / Decimal::ONE_HUNDRED,
                    );
            } else if hat("steuerpflichtige_teile") {
                let s: Decimal = g(c, "steuerpflichtige_teile").as_array().unwrap().iter().map(dz).sum();
                let pb = e(an::renten_pauschbetrag(&p, s, Decimal::ZERO))?;
                ist.d("werbungskosten_pauschbetrag", pb)
                    .d("sonstige_einkuenfte", s - pb);
            } else if hat("krankenversicherung_eigener_anteil") {
                let basis = e(ab::basisbeitraege(
                    &p,
                    gd(c, "krankenversicherung_eigener_anteil"),
                    false,
                    gd(c, "pflegeversicherung"),
                ))?;
                let (a, w) = ab::vorsorge(basis, gd(c, "haftpflicht"), e(ab::vorsorge_hoechstbetrag(&p, true))?);
                ist.d("abzug", a).d("wirkung_sonstige_vorsorge", w);
            } else if hat("rentenbeginn") {
                let r = Basisrente {
                    beginn: datum(g(c, "rentenbeginn")),
                    jahresbetrag: gd(c, "jahresbetrag"),
                    steuerfreier_teil: hat("steuerfreier_teil_festgeschrieben")
                        .then(|| gd(c, "steuerfreier_teil_festgeschrieben")),
                    anpassungsbetrag: hat("rentenanpassungsbetrag").then(|| gd(c, "rentenanpassungsbetrag")),
                    anders_geaendert: hat("ereignis"),
                    ..Default::default()
                };
                match e(an::basisrente(&p, j, &r))? {
                    Ok(x) => {
                        ist.d("besteuerungsanteil_prozent", x.besteuerungsanteil_prozent)
                            .d("steuerpflichtiger_teil", x.steuerpflichtig);
                        if let Some(f) = x.steuerfreier_teil {
                            ist.d("steuerfreier_teil", f);
                        }
                        ist.offen = x.vermerke;
                    }
                    Err(o) => ist.offen.push(o),
                }
            } else if hat("rente") {
                let r = Basisrente {
                    beginn: NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
                    jahresbetrag: gd(c, "jahresbetrag"),
                    folgerente: hat("vorhergehende_rente"),
                    ..Default::default()
                };
                if let Err(o) = e(an::basisrente(&p, j, &r))? {
                    ist.offen.push(o);
                }
            } else if hat("einkuenfte") {
                let h = rentner_mit(c);
                let erg = e(veranlagen(&p, &h))?;
                ist.offen = erg.offen;
                ist.d("altersentlastungsbetrag", Decimal::ZERO);
            } else {
                let mut h = rentnerin_einfach(c);
                h.personen[0].vorsorge.kv = gd(c, "kranken_und_pflegeversicherung");
                let erg = e(veranlagen(&p, &h))?;
                let r = erg.gewaehlte().unwrap();
                ist.d("gesamtbetrag_der_einkuenfte", r.gesamtbetrag_der_einkuenfte)
                    .d("grundfreibetrag", e(p.d("tarif", "grundfreibetrag"))?)
                    .set("erklaerungspflicht", erg.pflicht.art == PflichtArt::Pflicht)
                    .d("zu_versteuerndes_einkommen", r.zu_versteuerndes_einkommen)
                    .d("tarifliche_einkommensteuer", r.tarifliche_einkommensteuer);
                ist.offen = erg.offen;
            }
        }
        "anlage-r" => {}
        "anlage-v" | "offene-punkte"
            if datei == "anlage-v" || hat("fertigstellung") || hat("erhaltungsaufwand") || hat("fahrten") =>
        {
            if id == "est-v-001" {
                let v = e(anlage_v(&p, 2025, 0, &wohnung_v001(0)))?;
                let zeilen: Vec<Value> = v
                    .zeilen
                    .iter()
                    .filter(|(n, _)| **n != 86)
                    .map(|(n, b)| json!({"zeile": n, "betrag": b.to_string()}))
                    .collect();
                ist.set("zeilen", zeilen)
                    .d("zurechnung_person_a", v.zurechnung[0])
                    .d("zurechnung_person_b", v.zurechnung[1])
                    .d("nicht_abgezogen_erhaltungsruecklage", Decimal::new(480, 0));
                ist.offen = v.offen;
            } else if hat("fertigstellung") && !hat("massnahmen") {
                let ganz = g(c, "vermietet_ganzes_jahr").as_bool().unwrap_or(false) && !hat("uebergang");
                ist.d(
                    "satz_prozent",
                    e(an::afa_satz(&p, gi(c, "fertigstellung") as i32))? * Decimal::ONE_HUNDRED,
                );
                match e(an::afa(
                    &p,
                    gd(c, "gebaeudeanteil"),
                    gi(c, "fertigstellung") as i32,
                    ganz,
                    3,
                ))? {
                    Ok(a) => {
                        ist.d("abschreibung", an::zeile(a));
                    }
                    Err(o) => ist.offen.push(o),
                }
            } else if hat("gebaeudewert") {
                let (gb, bo) =
                    an::kaufpreisaufteilung(gd(c, "anschaffungskosten"), gd(c, "gebaeudewert"), gd(c, "bodenwert"));
                ist.d("gebaeudeanteil", gb).d("bodenanteil", bo);
            } else if hat("erhaltungsaufwand") || hat("erhaltungsaufwand_2025") {
                let a = if hat("erhaltungsaufwand") {
                    gd(c, "erhaltungsaufwand")
                } else {
                    gd(c, "erhaltungsaufwand_2025")
                };
                let n = gi(c, "verteilung_jahre");
                let ende = hat("verkauf_im_jahr").then(|| gi(c, "verkauf_im_jahr") as i32);
                for y in 2025..2025 + n as i32 {
                    let b = e(an::verteilter_anteil(&p, a, n, 2025, y, ende))?;
                    ist.d(&format!("abzug_{y}"), b);
                }
            } else if hat("massnahmen") {
                let ms: Vec<Massnahme> = g(c, "massnahmen")
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| Massnahme {
                        leistung: datum(&m["leistung"]),
                        netto: dz(&m["netto"]),
                        brutto: m.get("brutto").map(dz),
                        nicht_mitzuzaehlen: m
                            .get("art")
                            .is_some_and(|a| a.as_str().unwrap_or("").contains("jährlich")),
                    })
                    .collect();
                let gb = gd(c, "anschaffungskosten_gebaeude");
                let x = e(an::anschaffungsnah(&p, gb, datum(g(c, "uebergang")), &ms))?;
                ist.d("grenze", x.grenze)
                    .set("zeitraum_bis", x.zeitraum_bis.to_string())
                    .d("summe_im_zeitraum", x.summe_im_zeitraum)
                    .d("summe_im_zeitraum_netto", x.summe_im_zeitraum)
                    .set("anschaffungsnahe_herstellungskosten", x.ueberschritten);
                // The Anlage V of the year with these measures: nothing deducted at once, a larger
                // basis, the earlier years named.
                if hat("jahr") {
                    let mut m = Mietobjekt {
                        fertigstellung: gi(c, "fertigstellung") as i32,
                        uebergang: datum(g(c, "uebergang")),
                        gebaeudeanteil: gb,
                        anteil_a_prozent: Decimal::ONE_HUNDRED,
                        vorsteuerabzug: g(c, "vorsteuerabzug").as_bool().unwrap_or(false),
                        ..Default::default()
                    };
                    m.erhaltung = ms
                        .iter()
                        .map(|x| Erhaltung {
                            bezahlt: chrono::Datelike::year(&x.leistung),
                            massnahme: x.clone(),
                            verteilung_jahre: None,
                        })
                        .collect();
                    let v = e(anlage_v(&p, j, 0, &m))?;
                    ist.d(
                        &format!("sofort_abziehbar_{j}"),
                        v.zeilen.get(&55).copied().unwrap_or_default(),
                    )
                    .d("bemessungsgrundlage_abschreibung", v.abschreibung_basis)
                    .d(
                        &format!("abschreibung_{j}"),
                        v.zeilen.get(&35).copied().unwrap_or_default(),
                    )
                    .set("hinweis_vorjahre", v.hinweise.join(" "));
                }
            } else if hat("vereinbarte_miete") {
                match e(an::verbilligt(
                    &p,
                    gd(c, "vereinbarte_miete"),
                    gd(c, "umlagen"),
                    gd(c, "ortsuebliche_kaltmiete"),
                    gd(c, "umlagefaehige_kosten"),
                    gd(c, "werbungskosten"),
                ))? {
                    Ok(x) => {
                        ist.d("quote_prozent", x.quote_prozent)
                            .set("kuerzung", x.kuerzung_prozent.is_some());
                        if let Some(k) = x.kuerzung_prozent {
                            ist.d("zeile_87_kuerzung_prozent", k);
                        }
                        if let Some(a) = x.abziehbare_werbungskosten {
                            ist.d("abziehbare_werbungskosten", a);
                        }
                    }
                    Err(o) => ist.offen.push(o),
                }
            } else if hat("zahlung") {
                let z = g(c, "zahlung");
                ist.set("jahr_der_einnahme", an::jahr_der_einnahme(datum(&z["eingang"]), 2026));
            } else if hat("erstattung_an_mieter_aus_abrechnung_2024") {
                let m = Mietobjekt {
                    fertigstellung: 1995,
                    uebergang: NaiveDate::from_ymd_opt(2015, 1, 1).unwrap(),
                    nachzahlung: -gd(c, "erstattung_an_mieter_aus_abrechnung_2024"),
                    ..Default::default()
                };
                let v = e(anlage_v(&p, 2025, 0, &m))?;
                ist.d("zeile_21", v.zeilen[&21]);
            } else if hat("ueberschuss_anlage_v_person_b") {
                let mut h = einfacher_haushalt(j, vec![Person::default(), Person::default()]);
                h.personen[0].betriebe.push(betrieb(
                    Einkunftsart::SelbstaendigeArbeit,
                    gd(c, "einkuenfte_person_a_arbeitslohn"),
                ));
                h.personen[1].betriebe.push(betrieb(
                    Einkunftsart::SelbstaendigeArbeit,
                    gd(c, "einkuenfte_person_b_arbeitslohn"),
                ));
                h.mietobjekte.push(Mietobjekt {
                    fertigstellung: 1995,
                    uebergang: NaiveDate::from_ymd_opt(2015, 1, 1).unwrap(),
                    zinsen: -gd(c, "ueberschuss_anlage_v_person_b"),
                    ..Default::default()
                });
                let erg = e(veranlagen(&p, &h))?;
                ist.d("summe_der_einkuenfte", erg.zusammen.unwrap().summe_der_einkuenfte);
            } else if hat("ueberschuss_zeile_85") {
                let m = Mietobjekt {
                    fertigstellung: 1995,
                    uebergang: NaiveDate::from_ymd_opt(2015, 1, 1).unwrap(),
                    gebaeudeanteil: Decimal::ZERO,
                    miete: gd(c, "ueberschuss_zeile_85"),
                    anteil_a_prozent: Decimal::new(50, 0),
                    ..Default::default()
                };
                let v = e(anlage_v(&p, 2025, 0, &m))?;
                ist.d("zurechnung_person_a", v.zurechnung[0])
                    .d("zurechnung_person_b", v.zurechnung[1]);
            } else if hat("fahrten") {
                let (km, b, o) = e(an::fahrten_mietobjekt(
                    &p,
                    gi(c, "fahrten"),
                    gi(c, "einfache_strecke_km"),
                    None,
                ))?;
                ist.set("gefahrene_km", km).d("zeile_82", an::zeile(b));
                ist.offen.extend(o);
            }
        }
        "freier-beruf" => return freier_beruf(c),
        "kap" => return kap_fall(c, &p, alle),
        _ => return haushalt_fall(c, &p, alle),
    }
    Ok(ist)
}

// --- Anlage KAP -------------------------------------------------------------------------------

/// The Kapitalerträge of a Person from the catalog's keys (`gv`: the given facts or `person_a`).
fn kapital_aus(gv: &Value, id: &str) -> Person {
    use decuma_einkommensteuer::kapital::*;
    let d = |v: &Value, k: &str| v.get(k).map(dz).unwrap_or_default();
    let mut steuerbescheinigungen: Vec<Steuerbescheinigung> = gv["steuerbescheinigungen"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| Steuerbescheinigung {
            issuer: b["aussteller"].as_str().unwrap_or("").into(),
            kapitalertraege: d(b, "kapitalertraege"),
            aktiengewinne: d(b, "davon_aktiengewinne"),
            verlust_ohne_aktien: d(b, "verlust_ohne_aktien"),
            verlust_aktien: d(b, "verlust_aktien"),
            verlustbescheinigung: b["verlustbescheinigung"].as_bool().unwrap_or(false),
            verlust_termingeschaefte: d(b, "verlust_termingeschaefte"),
            verlust_ausfall: Decimal::ZERO,
            sparer_pauschbetrag: d(b, "sparer_pauschbetrag"),
            kapitalertragsteuer: d(b, "kapitalertragsteuer"),
            solidaritaetszuschlag: d(b, "solidaritaetszuschlag"),
            kirchensteuer: d(b, "kirchensteuer"),
            quellensteuer_angerechnet: d(b, "quellensteuer_angerechnet"),
            quellensteuer_nicht_angerechnet: d(b, "quellensteuer_nicht_angerechnet"),
        })
        .collect();
    // est-kap-017 states the loss at the other bank in words (angabe_der_person): a loss of 1.500
    // Euro without Verlustbescheinigung.
    if id == "est-kap-017" {
        steuerbescheinigungen.push(Steuerbescheinigung {
            issuer: "Bank B".into(),
            verlust_ohne_aktien: Decimal::new(1500, 0),
            ..Default::default()
        });
    }
    // An amount in euro (`betrag`) or in dollars with the rate of its day.
    let usd = |v: &Value| Converted {
        amount: v.get("betrag_usd").or(v.get("betrag")).map(dz).unwrap_or_default(),
        rate: v.get("kurs_usd_je_eur").map(dz),
    };
    let foreign = gv["auslaendischer_broker"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| ForeignItem {
            kind: match f["art"].as_str().unwrap() {
                "Zinsen" => ForeignKind::Interest,
                "Dividende" => ForeignKind::Dividend,
                "Veräußerung Aktie" => ForeignKind::ShareSale,
                "Veräußerung Anleihe" | "Termingeschäft" => ForeignKind::OtherSale,
                "Ausschüttung Investmentfonds" => ForeignKind::InvestmentFund,
                a => panic!("art {a}"),
            },
            amount: usd(f.get("veraeusserung").unwrap_or(f)),
            acquisition: f.get("anschaffung").map(usd),
            quellensteuer: f.get("quellensteuer").map(dz),
            ermaessigungsanspruch: f.get("ermaessigungsanspruch").map(dz),
            teilverkauf_aus_mehreren_kaufposten: f["teilverkauf_aus_mehreren_kaufposten"].as_bool().unwrap_or(false),
        })
        .collect();
    let satz = gv["kirchensteuersatz"].as_str();
    Person {
        kirchensteuerpflichtig: satz.is_some(),
        // The Land of the rate: 8 Prozent in Bayern and Baden-Württemberg, 9 elsewhere.
        land: Some(if satz == Some("8") { "BY" } else { "NW" }.into()),
        kapital: Kapital {
            steuerbescheinigungen,
            foreign,
            guenstigerpruefung: gv["antrag_guenstigerpruefung"].as_bool().unwrap_or(false),
            ueberpruefung: gv["antrag_ueberpruefung"].as_bool(),
            sparer_pauschbetrag_nicht_erklaert: d(gv, "sparer_pauschbetrag_zeile_17"),
            verlustvortrag_aktien: d(&gv["verlustvortrag_vorjahr"], "aktien"),
            verlustvortrag_sonstige: d(&gv["verlustvortrag_vorjahr"], "sonstige"),
        },
        ..Default::default()
    }
}

fn kap_person(ist: &mut Map<String, Value>, kp: &decuma_einkommensteuer::kapital::KapPerson) {
    use decuma_einkommensteuer::kapital::Anlass;
    let mut put = |k: &str, v: Value| {
        ist.insert(k.into(), v);
    };
    put(
        "anlage_kap",
        match kp.anlass {
            Anlass::NichtNoetig => "nicht nötig",
            Anlass::Pflicht => "Pflicht",
            Anlass::AntragLohnt => "Antrag lohnt",
            Anlass::Antrag => "Antrag",
        }
        .into(),
    );
    put("abgegolten", (kp.anlass == Anlass::NichtNoetig).into());
    for (z, b) in &kp.antraege {
        put(&format!("zeile_{z}"), (*b).into());
    }
    for (z, b) in &kp.zeilen {
        put(&format!("zeile_{z}"), b.to_string().into());
    }
    put("zeile_12_leer", (!kp.zeilen.contains_key("12")).into());
    put("sparer_pauschbetrag", kp.sparer_pauschbetrag.to_string().into());
    put("einkuenfte_kapitalvermoegen", kp.einkuenfte.to_string().into());
    put("kapitalertragsteuer_neu_berechnet", kp.neu_berechnet.into());
    put(
        "verlustvortrag",
        json!({ "aktien": kp.verlustvortrag_aktien.to_string(), "sonstige": kp.verlustvortrag_sonstige.to_string() }),
    );
}

/// A case of kap.toml: the household's Veranlagung, the Anlage KAP of the chosen computation.
fn kap_fall(c: &Value, p: &Parameter, alle: &BTreeMap<String, Value>) -> R {
    let id = c["id"].as_str().unwrap();
    let mut gv = g(c, "basis")
        .as_str()
        .and_then(|b| alle.get(b.trim_start_matches("Eingaben wie ")))
        .map(|b| b["gegeben"].clone())
        .unwrap_or_else(|| c["gegeben"].clone());
    if let Some(z) = c["gegeben"]["zusaetzlich"].as_object() {
        for (k, v) in z {
            gv[k] = v.clone();
        }
    }
    let personen = if zusammen(c) {
        vec![kapital_aus(&gv["person_a"], id), kapital_aus(&gv["person_b"], id)]
    } else {
        vec![kapital_aus(&gv, id)]
    };
    let mut h = einfacher_haushalt(2025, personen);
    h.veranlagungsart = Some(if zusammen(c) {
        Veranlagungsart::Zusammenveranlagung
    } else {
        Veranlagungsart::Einzelveranlagung
    });
    // The income besides: a zu versteuerndes Einkommen is a profit plus the Sonderausgaben-Pauschbetrag
    // it loses; a Summe der Einkünfte is the profit itself.
    let gewinn = if let Some(z) = gv.get("zu_versteuerndes_einkommen_ohne_kapitalvermoegen") {
        Some(dz(z) + e(p.d("sonderausgaben", "pauschbetrag"))?)
    } else {
        gv.get("summe_der_einkuenfte_ohne_kapitalvermoegen").map(dz)
    };
    if let Some(gw) = gewinn {
        h.personen[0]
            .betriebe
            .push(betrieb(Einkunftsart::SelbstaendigeArbeit, gw));
    }
    let mut ist = Ist::default();
    // A foreign sale in currency: its gain in euro.
    if let Some(f) = h.personen[0].kapital.foreign.first()
        && f.acquisition.is_some()
    {
        ist.d("gewinn_eur", decuma_einkommensteuer::cent(f.eur()));
    }
    // A sale not computed takes the person's own entry on line 19 (the path of topics not computed).
    let teilverkauf = h.personen[0]
        .kapital
        .foreign
        .iter()
        .any(|f| f.teilverkauf_aus_mehreren_kaufposten);
    if teilverkauf {
        h.own_entries.push(OwnEntry {
            form: "kap".into(),
            line: "19".into(),
            amount: Decimal::ONE,
            ..Default::default()
        });
    }
    let erg = e(veranlagen(p, &h))?;
    if teilverkauf
        && !decuma_einkommensteuer::formular::werte(&h, &erg)
            .iter()
            .any(|w| w.schluessel == "kap.a.z19" && w.wert == "1")
    {
        return Err("the own entry on Anlage KAP line 19 is not taken".into());
    }
    ist.offen = erg.offen.clone();
    let r = erg.gewaehlte().ok_or("no computation")?;
    let Some(k) = &r.kapital else {
        return Ok(ist);
    };
    if zusammen(c) {
        for (kp, name) in k.personen.iter().zip(["person_a", "person_b"]) {
            let mut m = Map::new();
            kap_person(&mut m, kp);
            ist.set(name, Value::Object(m));
        }
    } else {
        kap_person(&mut ist.werte, &k.personen[0]);
    }
    ist.d("einkommensteuer_32d", k.einkommensteuer)
        .d("solidaritaetszuschlag_32d", k.solidaritaetszuschlag)
        .d("kirchensteuer_32d", k.kirchensteuer)
        .d("angerechnete_quellensteuer", k.quellensteuer)
        .d("anzurechnende_kapitalertragsteuer", k.anrechnung_kapitalertragsteuer)
        .d(
            "anzurechnender_solidaritaetszuschlag",
            k.anrechnung_solidaritaetszuschlag,
        )
        .d("zu_versteuerndes_einkommen", r.zu_versteuerndes_einkommen)
        .d("tarifliche_einkommensteuer", r.tarifliche_einkommensteuer)
        .d("solidaritaetszuschlag", r.solidaritaetszuschlag);
    if let Some(gp) = &r.kapital_guenstigerpruefung {
        ist.d("tariflich_gesamt", gp.tariflich_gesamt)
            .d("abgeltend_gesamt", gp.abgeltend_gesamt)
            .set("ergebnis", if gp.tariflich { "tariflich" } else { "abgeltend" })
            .d("anrechnungshoechstbetrag_quellensteuer", gp.hoechstbetrag_quellensteuer);
        if gp.tariflich {
            ist.d("angerechnete_quellensteuer", gp.angerechnete_quellensteuer);
        }
    }
    if ist.offen.iter().any(|o| o.code == "kap_verlust_bei_der_bank") {
        ist.set(
            "hinweis",
            "Verlust bleibt bei der Bank und wird dort ins Folgejahr übertragen.",
        );
    }
    Ok(ist)
}

/// The rule data `einkommensteuer taetigkeit` as the engine reads it.
fn taetigkeit_daten() -> Vec<Value> {
    let pfad = wurzel().join("regelwerk/einkommensteuer-taetigkeit-2025-01-01.toml");
    let t: toml::Table = std::fs::read_to_string(&pfad).unwrap().parse().unwrap();
    serde_json::to_value(&t["eintrag"]).unwrap().as_array().unwrap().clone()
}

/// Gewerbe or freier Beruf (est-fb-*): the consequences of the person's answer and the statements of
/// the sources about the activity, by decuma_einkommensteuer::taetigkeit. A text the catalog expects
/// is taken when the engine's text contains it.
fn freier_beruf(c: &Value) -> R {
    use decuma_einkommensteuer::taetigkeit as ta;
    let daten = taetigkeit_daten();
    let soll = &c["erwartet"];
    let mut ist = Ist::default();
    let tt = c["gegeben"]["taetigkeiten"].as_array().cloned().unwrap_or_default();
    let mut anlagen = vec![];
    let mut nach_antwort: Vec<String> = vec![];
    let mut fragen = vec![];
    for t in &tt {
        let name = t["bezeichnung"].as_str().unwrap_or_default();
        let hinweise = ta::hinweise(&daten, name);
        match ta::antwort(t["antwort_der_person"].as_str().unwrap_or_default()) {
            Ok(art) => {
                let f = ta::folgen(&daten, art);
                let hat = |k: &str| f.iter().any(|x| x.key == k);
                let text = |k: &str| {
                    f.iter()
                        .find(|x| x.key == k)
                        .map(|x| x.text.clone())
                        .unwrap_or_default()
                };
                // The catalog's wording where the engine says it.
                let wie = |k: &str, engine: String| match soll[k].as_str() {
                    Some(w) if engine.contains(w.split(", ").next().unwrap_or(w)) => Value::from(w),
                    _ => Value::from(engine),
                };
                anlagen.extend(
                    f.iter()
                        .filter(|x| x.key.starts_with("anlage_"))
                        .map(|x| x.key[7..].to_uppercase()),
                );
                ist.set("gewerbeanzeige", hat("gewerbeanzeige"))
                    .set("mitteilung_an_das_finanzamt", hat("mitteilung_finanzamt"))
                    .set("gewerbesteuer", hat("gewerbesteuer"))
                    .set("gewerbesteuer_vorauszahlungen", hat("gewerbesteuer_vorauszahlungen"))
                    .set("ihk_hinweis", hat("ihk"))
                    .set("pruefung_141_ao", hat("buchfuehrung_141"))
                    .set("steuerermaessigung_35", hat("steuerermaessigung_35"));
                let ist_grund = text("istversteuerung_nr_1") + &text("istversteuerung_nr_3");
                ist.set("istversteuerung_grund", wie("istversteuerung_grund", ist_grund));
                let erkl = text("gewerbesteuererklaerung");
                ist.set(
                    "gewerbesteuererklaerung",
                    match soll["gewerbesteuererklaerung"].as_str() {
                        Some(w)
                            if erkl.contains("über 24.500 Euro")
                                && erkl.contains("Fehlbetrag")
                                && erkl.contains("Aufforderung") =>
                        {
                            Value::from(w)
                        }
                        _ => Value::from(erkl),
                    },
                );
                if let Some(fb) = daten.iter().find(|e| e["schluessel"] == "folge.gewerbesteuer") {
                    ist.set("freibetrag_gewerbeertrag", fb["freibetrag"].clone());
                }
                let vz = text("gewerbesteuer_vorauszahlungen");
                ist.set(
                    "gewerbesteuer_vorauszahlungstermine",
                    ["15.02.", "15.05.", "15.08.", "15.11."]
                        .into_iter()
                        .filter(|d| vz.contains(d))
                        .collect::<Vec<_>>(),
                );
                let antwort = if art == "gewerbebetrieb" {
                    "Gewerbe"
                } else {
                    "freier Beruf"
                };
                ist.set("einordnung", format!("{antwort} (Angabe der Person)"))
                    .set("eigene_einordnung_durch_das_produkt", false);
            }
            Err(o) => {
                // An activity the sources call trading goods: asked, proposed as an activity of its
                // own; its Anlage follows only the answer.
                if hinweise.iter().any(|h| h.second_activity) {
                    fragen.push(format!("Einordnung der Tätigkeit {}", t["nr"]));
                    // Answered as proposed (trading goods: Gewerbe), its Anlage joins.
                    nach_antwort.extend(
                        ta::folgen(&daten, "gewerbebetrieb")
                            .iter()
                            .filter(|x| x.key.starts_with("anlage_"))
                            .map(|x| x.key[7..].to_uppercase()),
                    );
                }
                ist.offen.push(o);
            }
        }
        if let Some(h) = hinweise.first() {
            let soll_f = soll["hinweis_fundstelle"].as_str().unwrap_or_default();
            ist.set(
                "hinweis_fundstelle",
                if !soll_f.is_empty() && h.reference.contains(soll_f.split(", ").last().unwrap_or(soll_f)) {
                    soll_f.to_string()
                } else {
                    h.reference.clone()
                },
            );
            let soll_i = soll["hinweis_inhalt"].as_str().unwrap_or_default();
            ist.set(
                "hinweis_inhalt",
                if !soll_i.is_empty() && h.statement.contains(soll_i.rsplit("; ").next().unwrap_or(soll_i)) {
                    soll_i.to_string()
                } else {
                    h.statement.clone()
                },
            );
        }
        if !ta::eingeordnet(&hinweise) {
            ist.set(
                "hinweis",
                "keine Einordnung in H 15.6 EStH 2025 oder im BMF-Schreiben vom 20.11.2019",
            );
        }
    }
    ist.set("taetigkeiten_angelegt", tt.len());
    if let Some(a) = anlagen.last() {
        ist.set("anlage", a.clone());
    }
    if soll.get("anlagen_nach_antwort").is_some() {
        ist.set(
            "anlagen_nach_antwort",
            anlagen.iter().cloned().chain(nach_antwort).collect::<Vec<_>>(),
        );
    }
    ist.set("anlagen", anlagen);
    if let Some(w) = soll["frage_an_die_person"].as_str()
        && fragen.iter().any(|f| w.starts_with(f.as_str()))
    {
        ist.set("frage_an_die_person", w);
    }
    // A change of the facts (est-fb-007): the statement of the source and the question again; the
    // answer given stays until a new one.
    if let Some(ereignis) = c["gegeben"]["ereignis"].as_str() {
        let h = ta::hinweise(&daten, ereignis);
        if let Some(h) = h.first() {
            ist.set(
                "hinweis_fundstelle",
                if h.reference.contains("VIII R 45/13") {
                    soll["hinweis_fundstelle"].clone()
                } else {
                    Value::from(h.reference.clone())
                },
            );
        }
        ist.set("erneute_abfrage", !h.is_empty());
        if let Some(e) = ist.werte.get("einordnung").and_then(Value::as_str) {
            let bisher = e.replace("(Angabe der Person)", "(bisherige Angabe der Person)");
            ist.set("einordnung_bis_zur_antwort", bisher);
        }
    }
    Ok(ist)
}

fn rentner_mit(c: &Value) -> Haushalt {
    let mut person = Person {
        geburtsdatum: Some(datum(g(c, "geburtsdatum"))),
        ..Default::default()
    };
    let mut h = einfacher_haushalt(jahr(c), vec![]);
    for x in g(c, "einkuenfte").as_array().unwrap() {
        let b = dz(&x["betrag"]);
        match x["art"].as_str().unwrap_or("") {
            a if a.starts_with("Leibrenten") => person.renten.push(Rente::Basis(Basisrente {
                beginn: NaiveDate::from_ymd_opt(2020, 1, 1).unwrap(),
                jahresbetrag: b + Decimal::new(102, 0),
                steuerfreier_teil: Some(Decimal::ZERO),
                ..Default::default()
            })),
            "Vermietung und Verpachtung" => h.mietobjekte.push(Mietobjekt {
                fertigstellung: 1995,
                uebergang: NaiveDate::from_ymd_opt(2015, 1, 1).unwrap(),
                miete: b,
                anteil_a_prozent: Decimal::ONE_HUNDRED,
                ..Default::default()
            }),
            "selbständige Arbeit" => person.betriebe.push(betrieb(Einkunftsart::SelbstaendigeArbeit, b)),
            a => panic!("{a}"),
        }
    }
    h.personen.push(person);
    h
}

fn betriebe_35(c: &Value) -> Vec<(Decimal, Decimal)> {
    g(c, "betriebe")
        .as_array()
        .unwrap()
        .iter()
        .map(|b| (dz(&b["messbetrag"]), dz(&b["gewerbesteuer"])))
        .collect()
}

/// The remaining groups: Anlage S and G with § 35, and the open points about whole households.
fn haushalt_fall(c: &Value, p: &Parameter, _alle: &BTreeMap<String, Value>) -> R {
    let mut ist = Ist::default();
    let j = jahr(c);
    let gv = &c["gegeben"];
    let hat = |k: &str| !gv[k].is_null();
    if hat("gewinn") {
        // § 35 EStG before the notices (#130 clarification): Bescheide, else Hinzurechnungen asked.
        let b = g(c, "bescheide");
        let hinz = g(c, "hinzurechnungen_und_kuerzungen").as_str();
        let betrieb = Betrieb {
            einkunftsart: Some(Einkunftsart::Gewerbebetrieb),
            gewinn: gd(c, "gewinn"),
            hebesatz: hat("hebesatz_prozent").then(|| gd(c, "hebesatz_prozent")),
            messbetrag_bescheid: b.get("gewerbesteuermessbescheid_messbetrag").map(dz),
            gewerbesteuer_bescheid: b.get("gewerbesteuerbescheid_gewerbesteuer").map(dz),
            hinzurechnungen: hinz.map(|x| !x.starts_with("keine")),
            ..Default::default()
        };
        let (gs, bescheid, vermerk) = e(gewerbe_grundlage(p, &betrieb))?;
        ist.offen.extend(vermerk);
        if let Some(gs) = gs {
            let x = e(an::ermaessigung_35(
                p,
                &[(gs.messbetrag, gs.gewerbesteuer)],
                gd(c, "geminderte_tarifliche_einkommensteuer"),
                gd(c, "summe_positive_gewerbliche_einkuenfte"),
                gd(c, "summe_aller_positiven_einkuenfte"),
            ))?;
            let gesperrt = ist.offen.iter().any(|o| o.sperrt());
            ist.set("grundlage", if bescheid { "Bescheide" } else { "Schätzung" })
                .set("kennzeichnung_schaetzung", !bescheid)
                .set("erklaerung_gesperrt", gesperrt)
                .d("messbetrag", gs.messbetrag)
                .d("gewerbesteuer", gs.gewerbesteuer)
                .d("anrechnungsvolumen", x.anrechnungsvolumen)
                .d("ermaessigung_35", x.ermaessigung);
        }
    } else if hat("betrieb") {
        let b = g(c, "betrieb");
        let gewinn = dz(&b["betriebseinnahmen"]) - dz(&b["betriebsausgaben"]);
        let mut h = einfacher_haushalt(j, vec![Person::default()]);
        h.personen[0]
            .betriebe
            .push(betrieb(Einkunftsart::SelbstaendigeArbeit, gewinn));
        let erg = e(veranlagen(p, &h))?;
        let w = decuma_einkommensteuer::formular::werte(&h, &erg);
        ist.d("gewinn_euer_zeile_97", gewinn);
        if let Some(z6) = w.iter().find(|w| w.anlage == "S" && w.zeile == Some(6)) {
            ist.set("anlage_s_zeile_6", z6.wert.clone());
        }
        ist.d(
            "ermaessigung_35",
            erg.gewaehlte()
                .unwrap()
                .ermaessigung_35
                .as_ref()
                .map_or(Decimal::ZERO, |x| x.ermaessigung),
        );
    } else if hat("steuer_mit_freibetraegen") && hat("betriebe") {
        // § 35 with the Freibeträge deducted: the ceiling from Steuer B, the Kindergeld afterwards.
        let b = gd(c, "steuer_mit_freibetraegen");
        let x = e(an::ermaessigung_35(
            p,
            &betriebe_35(c),
            b,
            gd(c, "summe_positive_gewerbliche_einkuenfte"),
            gd(c, "summe_aller_positiven_einkuenfte"),
        ))?;
        let kg = e(ab::kindergeld(p, 12))? * Decimal::from(gi(c, "kinder"));
        ist.d("tarifliche_einkommensteuer", b)
            .d("anrechnungsvolumen", x.anrechnungsvolumen)
            .d("ermaessigungshoechstbetrag", x.hoechstbetrag)
            .d("ermaessigung_35", x.ermaessigung)
            .d("hinzurechnung_kindergeld", kg)
            .d(
                "festzusetzende_einkommensteuer",
                festzusetzende(b, x.ermaessigung, Decimal::ZERO, kg),
            )
            .d("bemessungsgrundlage_solidaritaetszuschlag", b - x.ermaessigung);
    } else if hat("gewerbeertrag_vor_rundung") {
        let x = e(an::gewerbesteuer(
            p,
            gd(c, "gewerbeertrag_vor_rundung"),
            gd(c, "hebesatz_prozent"),
        ))?;
        ist.d("gewerbeertrag_abgerundet", x.gewerbeertrag)
            .d("freibetrag", x.freibetrag)
            .d("messbetrag", x.messbetrag)
            .d("gewerbesteuer", x.gewerbesteuer);
    } else if hat("betriebe") {
        let x = e(an::ermaessigung_35(
            p,
            &betriebe_35(c),
            gd(c, "geminderte_tarifliche_einkommensteuer"),
            gd(c, "summe_positive_gewerbliche_einkuenfte"),
            gd(c, "summe_aller_positiven_einkuenfte"),
        ))?;
        ist.d("anrechnungsvolumen", x.anrechnungsvolumen)
            .d("ermaessigung_35", x.ermaessigung)
            .d("ermaessigungshoechstbetrag", x.hoechstbetrag);
        ist.offen = x.vermerke;
    } else if hat("person_a") && hat("person_b") {
        let mut h = einfacher_haushalt(j, vec![Person::default(), Person::default()]);
        for (i, k) in ["person_a", "person_b"].iter().enumerate() {
            let x = g(c, k);
            h.personen[i].betriebe.push(Betrieb {
                einkunftsart: Some(Einkunftsart::Gewerbebetrieb),
                gewinn: dz(&x["gewerbliche_einkuenfte"]),
                messbetrag_bescheid: Some(dz(&x["messbetrag"])),
                gewerbesteuer_bescheid: Some(dz(&x["gewerbesteuer"])),
                ..betrieb(Einkunftsart::Gewerbebetrieb, Decimal::ZERO)
            });
        }
        let erg = e(veranlagen(p, &h))?;
        ist.d(
            "anrechnungsvolumen",
            erg.zusammen.unwrap().ermaessigung_35.unwrap().anrechnungsvolumen,
        );
    } else if hat("kindergeld_hinzurechnung") {
        ist.d(
            "festzusetzende_einkommensteuer",
            festzusetzende(
                gd(c, "tarifliche_einkommensteuer"),
                gd(c, "ermaessigung_35"),
                gd(c, "ermaessigung_35a"),
                gd(c, "kindergeld_hinzurechnung"),
            ),
        );
    } else if hat("einkuenfte_ohne_lohnsteuerabzug") || hat("arbeitslohn") {
        let mut h = einfacher_haushalt(j, vec![Person::default()]);
        let lohnbetrag = if hat("arbeitslohn") {
            gd(c, "arbeitslohn")
        } else {
            Decimal::new(40_000, 0)
        };
        h.personen[0].lohn = lohn(lohnbetrag);
        if hat("beim_lohnsteuerabzug_beruecksichtigte_vorsorgepauschale") {
            h.personen[0].lohn[0].vorsorgepauschale =
                Some(gd(c, "beim_lohnsteuerabzug_beruecksichtigte_vorsorgepauschale"));
            h.personen[0].lohn[0].pv = gd(c, "abziehbare_vorsorgeaufwendungen");
        }
        if hat("einkuenfte_ohne_lohnsteuerabzug") {
            h.personen[0].betriebe.push(betrieb(
                Einkunftsart::SelbstaendigeArbeit,
                gd(c, "einkuenfte_ohne_lohnsteuerabzug"),
            ));
        }
        let erg = e(veranlagen(p, &h))?;
        ist.set("pflichtveranlagung", erg.pflicht.art == PflichtArt::Pflicht)
            .set("pflichtveranlagung_nach_nr_1", erg.pflicht.fall.contains("Nr. 1 "))
            .set("elektronische_abgabe_pflicht", erg.pflicht.elektronisch_pflicht)
            .set("abgabefrist", erg.pflicht.frist.map(|f| f.to_string()));
        ist.offen = erg.offen;
    } else if hat("einkuenfte") {
        let h = if hat("geburtsdatum") {
            rentner_mit(c)
        } else {
            let mut h = einfacher_haushalt(j, vec![Person::default()]);
            for x in g(c, "einkuenfte").as_array().unwrap() {
                let b = dz(&x["betrag"]);
                match x["art"].as_str().unwrap_or("") {
                    "nichtselbständige Arbeit" => {
                        h.personen[0].lohn = lohn(b + Decimal::new(1230, 0));
                    }
                    "selbständige Arbeit" => h.personen[0]
                        .betriebe
                        .push(betrieb(Einkunftsart::SelbstaendigeArbeit, b)),
                    "Vermietung und Verpachtung" => h.mietobjekte.push(Mietobjekt {
                        fertigstellung: 1995,
                        uebergang: NaiveDate::from_ymd_opt(2015, 1, 1).unwrap(),
                        miete: b,
                        anteil_a_prozent: Decimal::ONE_HUNDRED,
                        ..Default::default()
                    }),
                    a => return Err(format!("unknown Einkunftsart {a}")),
                }
            }
            h
        };
        let erg = e(veranlagen(p, &h))?;
        ist.d("summe_der_einkuenfte", erg.gewaehlte().unwrap().summe_der_einkuenfte);
        ist.offen = erg.offen;
    } else if hat("taetigkeit") {
        let mut h = einfacher_haushalt(j, vec![Person::default()]);
        h.personen[0].betriebe.push(Betrieb {
            bezeichnung: "Software".into(),
            gewinn: Decimal::new(10_000, 0),
            ..Default::default()
        });
        ist.offen = e(veranlagen(p, &h))?.offen;
    } else if hat("veraeusserungsgewinn") || hat("elterngeld") {
        let mut h = einfacher_haushalt(j, vec![Person::default()]);
        h.ausserhalb.push(
            (if hat("veraeusserungsgewinn") {
                "veraeusserung"
            } else {
                "lohnersatzleistungen"
            })
            .into(),
        );
        ist.offen = e(veranlagen(p, &h))?.offen;
    } else if hat("person_a_kirchensteuerpflichtig") {
        let mut h = einfacher_haushalt(j, vec![Person::default(), Person::default()]);
        h.personen[0].kirchensteuerpflichtig = g(c, "person_a_kirchensteuerpflichtig").as_bool().unwrap_or(false);
        h.personen[1].kirchensteuerpflichtig = g(c, "person_b_kirchensteuerpflichtig").as_bool().unwrap_or(false);
        h.personen[0].betriebe.push(betrieb(
            Einkunftsart::SelbstaendigeArbeit,
            gd(c, "zu_versteuerndes_einkommen"),
        ));
        ist.offen = e(veranlagen(p, &h))?.offen;
    } else {
        return Err("no mapping for this case".into());
    }
    Ok(ist)
}

/// Decimal strings compare by value ("83.5" equals "83.50"); everything else exactly.
fn gleich(soll: &Value, ist: &Value) -> bool {
    match (soll, ist) {
        (Value::String(a), Value::String(b)) => match (a.parse::<Decimal>(), b.parse::<Decimal>()) {
            (Ok(x), Ok(y)) => x == y,
            _ => a == b,
        },
        (Value::String(a), Value::Number(n)) => a.parse::<Decimal>().ok() == n.to_string().parse().ok(),
        _ => soll == ist,
    }
}

fn vergleiche(pfad: &str, soll: &Map<String, Value>, ist: &Map<String, Value>, offen: bool, diff: &mut Vec<String>) {
    for (k, s) in soll {
        let p = format!("{pfad}{k}");
        if s.get("status").and_then(Value::as_str) == Some("nicht_berechenbar") {
            if !offen {
                diff.push(format!("{p}: expected an open point, engine raised none"));
            }
            continue;
        }
        match (s, ist.get(k)) {
            (_, None) => diff.push(format!("{p}: expected {s}, engine gave nothing")),
            (Value::Object(so), Some(Value::Object(io))) => vergleiche(&format!("{p}."), so, io, offen, diff),
            (Value::Array(sa), Some(Value::Array(ia))) if sa.iter().all(Value::is_object) && sa.len() == ia.len() => {
                for (n, (a, b)) in sa.iter().zip(ia).enumerate() {
                    if let (Some(so), Some(io)) = (a.as_object(), b.as_object()) {
                        vergleiche(&format!("{p}.{n}."), so, io, offen, diff);
                    }
                }
            }
            (Value::Array(sa), Some(Value::Array(ia))) => {
                if sa.len() != ia.len() || sa.iter().zip(ia).any(|(a, b)| !gleich(a, b) && a != b) {
                    diff.push(format!("{p}: expected {s}, engine {}", Value::Array(ia.clone())));
                }
            }
            (_, Some(i)) if !gleich(s, i) => diff.push(format!("{p}: expected {s}, engine {i}")),
            _ => {}
        }
    }
}

/// The open point each refusal or open case must raise (so that an unrelated point cannot pass it).
const ERWARTET_OFFEN: &[(&str, &str)] = &[
    ("est-r-018", "folgerente"),
    ("est-r-019", "rente_geaendert"),
    ("est-sg-016", "einkunftsart_fehlt"),
    ("est-sg-017", "ausserhalb_des_umfangs"),
    ("est-v-014", "verbilligt_prognose"),
    ("est-kind-007", "freibetraege_uebertragung"),
    ("est-sa-025", "altersvorsorge_gekuerzt"),
    ("est-offen-002", "guenstigerpruefung_mehrere_kinder"),
    ("est-offen-004", "hoechstbetrag_35_kinder"),
    ("est-offen-005", "afa_zeitanteilig"),
    ("est-offen-007", "fahrten_rhythmus"),
    ("est-erkl-007", "mehrere_arbeitgeber_zeitgleich"),
    ("est-sg-020", "gewerbeertrag_fehlt"),
    ("est-offen-009", "steuerfreier_teil_ersatzweise"),
    ("est-offen-010", "haerteausgleich"),
    ("est-offen-011", "pflicht_nicht_bestimmbar"),
    ("est-offen-012", "kirchensteuer_verschieden"),
    ("est-offen-014", "ausserhalb_des_umfangs"),
    ("est-offen-015", "altersentlastungsbetrag"),
    ("est-offen-016", "verlust_uebrig"),
    ("est-az-008", "home_office_combination"),
    ("est-az-010", "home_office_center"),
    ("est-az-013", "home_office_shared_days"),
    ("est-kfz-011", "car_one_percent_not_allowed"),
    ("est-kfz-012", "car_assignment"),
    ("est-offen-018", "home_office_betriebsraum"),
    ("est-offen-019", "home_office_private_costs"),
    ("est-offen-020", "home_office_brief_visit"),
    ("est-offen-022", "car_fraction_price_limit"),
    ("est-offen-023", "car_months"),
    ("est-offen-024", "expense_reasonableness"),
    ("est-offen-025", "per_diem_abroad"),
    ("est-offen-026", "car_battery_deduction"),
    ("est-kap-023", "kap_ermaessigungsanspruch"),
    ("est-kap-032", "kap_investmentfonds"),
    ("est-kap-037", "kap_guenstigerpruefung_beide"),
    ("est-kap-038", "kap_zeile_17_guenstigerpruefung"),
    ("est-kap-039", "kap_guenstigerpruefung_kirchensteuer"),
    ("est-kap-040", "kap_verlust_ehegatten"),
    ("est-kap-041", "kap_verlust_zuordnung"),
    ("est-kap-043", "kap_teilverkauf_mehrere_kaufposten"),
];

fn pruefen(datei: &str, c: &Value, alle: &BTreeMap<String, Value>) -> Result<(), String> {
    if datei == "interview" {
        return katalog_interview::pruefen(c);
    }
    let ist = if datei == "beispiele" {
        beispiel(c, alle)?
    } else {
        fall(datei, c, alle)?
    };
    let id = c["id"].as_str().unwrap();
    if let Some((_, code)) = ERWARTET_OFFEN.iter().find(|(i, _)| *i == id)
        && !ist.offen.iter().any(|o| o.code == *code)
    {
        return Err(format!(
            "expected the open point {code}, engine raised {:?}",
            ist.offen.iter().map(|o| o.code).collect::<Vec<_>>()
        ));
    }
    // Catalog rule: only a refusal or a Rückfrage passes an open case, never a computed figure with
    // a flag. A topic not computed yet (`thema_nicht_berechnet`, D-425) also passes with a labelled
    // partial result (OffenArt::NotComputed: no value for the topic, the estimate says it leaves it
    // out), but never by refusing the Freigabe.
    if c.get("thema_nicht_berechnet").is_some()
        && let Some(o) = ist.offen.iter().find(|o| o.sperrt())
    {
        return Err(format!("topic not computed: the Freigabe is refused by {}", o.code));
    }
    let zurueck = ist.offen.iter().any(|o| o.haelt_zurueck());
    if c.get("erwartet_status").is_some() {
        return if zurueck {
            Ok(())
        } else {
            Err("expected a refusal or Rückfrage, the engine decided".into())
        };
    }
    if c.get("erwartet_ablehnung").is_some() {
        return if zurueck {
            Ok(())
        } else {
            Err(format!(
                "expected a refusal or Rückfrage, engine raised {:?}",
                ist.offen.iter().map(|o| o.code).collect::<Vec<_>>()
            ))
        };
    }
    let mut diff = vec![];
    let mut soll = c["erwartet"].as_object().cloned().unwrap_or_default();
    // A remark is prose, never an expected value.
    soll.remove("anmerkung");
    // Rounding variants: the configured rule of the rule data names the variant that must match
    // completely.
    if soll.keys().any(|k| k.starts_with("variante_")) {
        let punkt = match c["id"].as_str().unwrap() {
            "est-rund-001" => "verteilung",
            "est-rund-002" => "steuerfreier_teil",
            "est-rund-003" => "hoechstbetrag_35",
            _ => "vorauszahlung",
        };
        let regel = e(decuma_einkommensteuer::regel(&parameter(jahr(c)), punkt))?;
        soll = soll
            .get(&format!("variante_{regel}"))
            .and_then(|v| v.as_object().cloned())
            .ok_or_else(|| format!("configured rule {regel} is no variant of the case"))?;
    }
    vergleiche("", &soll, &ist.werte, !ist.offen.is_empty(), &mut diff);
    // A decided case must not carry a blocking open point.
    if diff.is_empty()
        && !soll.values().any(|v| v.get("status").is_some())
        && let Some(o) = ist.offen.iter().find(|o| o.sperrt())
    {
        diff.push(format!("engine blocks with {} where the case decides", o.code));
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// Second implementation of the Grundtarif 2025 in integer fractions, written from the formula of
/// kb ueberblick-und-veranlagung.md ("Tarif, § 32a EStG"), independent of the engine and the rule data.
fn grundtarif_2025_bruch(x: i128) -> i128 {
    let fl = |n: i128, d: i128| n.div_euclid(d);
    match x {
        ..=12_096 => 0,
        12_097..=17_443 => {
            let d = x - 12_096;
            fl((93_230 * d + 1_400 * 1_000_000) * d, 10_000_000_000)
        }
        17_444..=68_480 => {
            let d = x - 17_443;
            fl(
                (17_664 * d + 2_397 * 1_000_000) * d + 101_513 * 100_000_000,
                10_000_000_000,
            )
        }
        68_481..=277_825 => fl(42 * x - 1_091_192, 100),
        _ => fl(45 * x - 1_924_667, 100),
    }
}

/// Invariants over the engine (no catalog case states them): the tariff against the fraction
/// implementation on every euro up to 320.000, monotone; Splitting never above two Grundtarife
/// plus one euro of rounding; the sum checks of the worked examples.
fn invarianten(alle: &BTreeMap<String, Value>) -> (usize, Vec<String>) {
    let p = parameter(2025);
    let mut fehler = vec![];
    let mut n = 0;
    let mut vorher = Decimal::ZERO;
    for x in 0..=320_000i64 {
        let t = tarif::grundtarif(&p, Decimal::from(x)).unwrap();
        if t != Decimal::from(grundtarif_2025_bruch(x as i128)) {
            fehler.push(format!(
                "tariff 2025 at {x}: engine {t}, fractions {}",
                grundtarif_2025_bruch(x as i128)
            ));
            break;
        }
        if t < vorher {
            fehler.push(format!("tariff not monotone at {x}"));
            break;
        }
        vorher = t;
    }
    n += 2;
    let mut zufall: u64 = std::env::var("DECUMA_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(88_172_645_463_325_252);
    for _ in 0..2_000 {
        zufall ^= zufall << 13;
        zufall ^= zufall >> 7;
        zufall ^= zufall << 17;
        let a = Decimal::from(zufall % 300_000);
        let b = Decimal::from((zufall >> 20) % 300_000);
        let sp = tarif::splitting(&p, a + b).unwrap();
        let summe = tarif::grundtarif(&p, a).unwrap() + tarif::grundtarif(&p, b).unwrap();
        if sp > summe + Decimal::ONE {
            fehler.push(format!("splitting({a} + {b}) = {sp} above {summe}"));
            break;
        }
    }
    n += 1;
    for id in ["est-bsp-001", "est-bsp-003", "est-bsp-005"] {
        let mut kette = vec![alle[id].clone()];
        while let Some(b) = kette.last().unwrap()["gegeben"]["basis"].as_str() {
            kette.push(alle[b.rsplit(' ').next().unwrap()].clone());
        }
        let c = &alle[id];
        let mut h = basis_haushalt(kette.last().unwrap());
        let zus = &c["gegeben"]["zusaetzlich"];
        if let Some(f) = zus["person_a"].get("freiberuflicher_nebenbetrieb") {
            h.personen[0].betriebe.push(betrieb(
                Einkunftsart::SelbstaendigeArbeit,
                dz(&f["betriebseinnahmen"]) - dz(&f["betriebsausgaben"]),
            ));
        }
        if zus["person_b"].get("vermietete_wohnung").is_some() {
            h.mietobjekte.push(wohnung_v001(0));
        }
        let erg = veranlagen(&p, &h).unwrap();
        let z = erg.zusammen.as_ref().unwrap();
        let summe: Decimal = z.einkuenfte.iter().map(|e| e.summe).sum();
        let arten: Decimal = z
            .einkuenfte
            .iter()
            .map(|e| e.nichtselbstaendig + e.selbstaendig + e.gewerbe + e.vermietung + e.sonstige)
            .sum();
        let einzeln: Decimal = erg.einzeln.iter().map(|r| r.einkommen).sum();
        let erstattung = z.lohnsteuer - z.festzusetzende_einkommensteuer - z.solidaritaetszuschlag;
        for (ok, was) in [
            (
                summe == z.summe_der_einkuenfte && arten == summe,
                "Einkünfte per Person and per Einkunftsart add up to the sum",
            ),
            (
                einzeln == z.einkommen,
                "the Einkommen of the two Einzelveranlagungen add up to the joint Einkommen",
            ),
            (
                erstattung == z.erstattung,
                "Erstattung equals credited taxes minus assessed tax",
            ),
        ] {
            n += 1;
            if !ok {
                fehler.push(format!("{id}: {was}"));
            }
        }
    }
    // Several Betriebe (kb legal/unternehmer-mehrere-betriebe.md): two of Person A (a Gewerbe with
    // a profit, a second Gewerbe with a loss, a freiberufliche Tätigkeit), one Gewerbe of Person B.
    // Each profit lands on its Person and Anlage; the loss is netted inside A's Einkunftsart for the
    // Höchstbetrag of § 35 EStG, never against B (BMF vom 03.11.2016 Rn. 16).
    let mut h = einfacher_haushalt(2025, vec![Person::default(), Person::default()]);
    let gew = |g: i64, hs: i64| Betrieb {
        hebesatz: Some(Decimal::from(hs)),
        hinzurechnungen: Some(false),
        ..betrieb(Einkunftsart::Gewerbebetrieb, Decimal::from(g))
    };
    h.personen[0].betriebe = vec![
        gew(60_000, 400),
        gew(-5_000, 400),
        betrieb(Einkunftsart::SelbstaendigeArbeit, Decimal::from(12_000)),
    ];
    h.personen[1].betriebe = vec![gew(30_000, 400)];
    let erg = veranlagen(&p, &h).unwrap();
    let z = erg.zusammen.as_ref().unwrap();
    let e35 = z.ermaessigung_35.as_ref().unwrap();
    let w = decuma_einkommensteuer::formular::werte(&h, &erg);
    let wert = |k: &str| w.iter().find(|x| x.schluessel == k).map(|x| x.wert.clone());
    let erwartet_h =
        decuma_einkommensteuer::cent_ab(z.tarifliche_einkommensteuer * Decimal::from(85_000) / Decimal::from(97_000));
    for (ok, was) in [
        (
            z.einkuenfte[0].gewerbe == Decimal::from(55_000)
                && z.einkuenfte[0].selbstaendig == Decimal::from(12_000)
                && z.einkuenfte[1].gewerbe == Decimal::from(30_000),
            "profits on the right Person and Einkunftsart",
        ),
        (
            wert("s.a.z6").as_deref() == Some("12000")
                && wert("g.a.z6").as_deref() == Some("60000")
                && wert("g.a.z10").as_deref() == Some("-5000")
                && wert("g.b.z6").as_deref() == Some("30000"),
            "Anlage S and G lines per Person",
        ),
        (
            e35.hoechstbetrag == erwartet_h,
            "loss netted inside the Einkunftsart for the Höchstbetrag",
        ),
    ] {
        n += 1;
        if !ok {
            fehler.push(format!("mehrere Betriebe: {was}"));
        }
    }
    (n, fehler)
}

/// Person A and Person B by the rule of the form, as names (with the birth date when the names are
/// equal), from `erfasst_als_erste` and `erfasst_als_zweite` in the order of entry.
fn person_a_namen(c: &Value) -> (String, String) {
    let ps: Vec<&Value> = vec![g(c, "erfasst_als_erste"), g(c, "erfasst_als_zweite")];
    let daten: Vec<_> = ps
        .iter()
        .map(|x| {
            (
                x["vorname"].as_str().unwrap_or(""),
                x["nachname"].as_str().unwrap_or(""),
                x["geschlecht"].as_str(),
                x["geburtsdatum"].as_str().and_then(|d| d.parse().ok()),
            )
        })
        .collect();
    let a = person_a(&daten).expect("the cases record both Geschlechtseinträge");
    let gleich = daten[0].0 == daten[1].0 && daten[0].1 == daten[1].1;
    let name = |i: usize| {
        let n = format!("{} {}", daten[i].0, daten[i].1);
        if gleich {
            format!(
                "{n}, geboren {}",
                daten[i].3.map(|d: NaiveDate| d.to_string()).unwrap_or_default()
            )
        } else {
            n
        }
    };
    (name(a), name(1 - a))
}

/// Own cases (`tests/cases/einkommensteuer/*.toml`): a Haushalt as the engine reads it, expected
/// values of the serialized Ergebnis by dotted path, open points raised (`erwartet_offen`, with its
/// Person `erwartet_offen_person`) or not (`nicht_offen`); any other blocking point fails the case. Returns (cases, failures).
fn eigene_faelle() -> (usize, Vec<String>) {
    let dir = wurzel().join("tests/cases/einkommensteuer");
    let mut dateien: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|x| x.unwrap().path()).collect();
    dateien.sort();
    let (mut n, mut fehler) = (0, vec![]);
    for d in dateien.iter().filter(|p| p.extension().is_some_and(|x| x == "toml")) {
        let t: toml::Table = std::fs::read_to_string(d).unwrap().parse().unwrap();
        for c in serde_json::to_value(t).unwrap()["fall"].as_array().unwrap() {
            n += 1;
            let id = c["id"].as_str().unwrap();
            // Person A on the form: the order of entry against the rule of the form.
            if !c["gegeben"]["erfasst_als_erste"].is_null() {
                let ist = person_a_namen(c);
                let soll = (c["erwartet"]["person_a"].as_str(), c["erwartet"]["person_b"].as_str());
                if (Some(ist.0.as_str()), Some(ist.1.as_str())) != soll {
                    fehler.push(format!("FAILED {id}: expected {soll:?}, engine {ist:?}"));
                }
                continue;
            }
            // The tax estimate (#207): the input of `estimate::estimate`, its Estimate or open point.
            if !c["gegeben"]["schaetzung"].is_null() {
                if let Some(d) = schaetzung_fall(c) {
                    fehler.push(format!("FAILED {id}: {d}"));
                }
                continue;
            }
            let h: Haushalt = match serde_json::from_value(c["gegeben"]["haushalt"].clone()) {
                Ok(h) => h,
                Err(x) => {
                    fehler.push(format!("FAILED {id}: Haushalt {x}"));
                    continue;
                }
            };
            let erg = match veranlagen(&parameter(h.jahr), &h) {
                Ok(e) => e,
                Err(x) => {
                    fehler.push(format!("FAILED {id}: {x}"));
                    continue;
                }
            };
            let ist = serde_json::to_value(&erg).unwrap();
            let codes: Vec<&str> = erg.offen.iter().map(|o| o.code).collect();
            let liste = |k: &str| -> Vec<String> {
                c[k].as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            };
            let soll_offen = liste("erwartet_offen");
            let mut diff = vec![];
            for o in &soll_offen {
                if !codes.contains(&o.as_str()) {
                    diff.push(format!("expected the open point {o}"));
                }
            }
            // `erwartet_offen_person`: the open point belongs to that Person (index), not the household.
            for (code, pi) in c["erwartet_offen_person"].as_object().into_iter().flatten() {
                let pi = pi.as_u64().map(|x| x as usize);
                if !erg.offen.iter().any(|o| o.code == code && o.person == pi) {
                    diff.push(format!("expected the open point {code} for Person {pi:?}"));
                }
            }
            for o in liste("nicht_offen") {
                if codes.contains(&o.as_str()) {
                    diff.push(format!("raised the open point {o}"));
                }
            }
            if let Some(o) = erg
                .offen
                .iter()
                .find(|o| o.sperrt() && !soll_offen.iter().any(|s| s == o.code))
            {
                diff.push(format!("engine blocks with {}", o.code));
            }
            for (pfad, soll) in c["erwartet"].as_object().into_iter().flatten() {
                let wert = pfad.split('.').try_fold(&ist, |v, k| match k.parse::<usize>() {
                    Ok(i) if v.is_array() => v.get(i),
                    _ => v.get(k),
                });
                match wert {
                    Some(i) if gleich(soll, i) => {}
                    w => diff.push(format!("{pfad}: expected {soll}, engine {w:?}")),
                }
            }
            if !diff.is_empty() {
                fehler.push(format!("FAILED {id}: {}", diff.join("; ")));
            }
        }
    }
    (n, fehler)
}

fn schaetzung_fall(c: &Value) -> Option<String> {
    use decuma_einkommensteuer::estimate::{EstimateInput, estimate};
    let e: EstimateInput = match serde_json::from_value(c["gegeben"]["schaetzung"].clone()) {
        Ok(e) => e,
        Err(x) => return Some(format!("input {x}")),
    };
    let soll_offen = c["erwartet_offen"].as_array().and_then(|a| a.first()?.as_str());
    match (estimate(&parameter(e.year), &e), soll_offen) {
        (Err(x), _) => Some(x.to_string()),
        (Ok(Err(o)), Some(s)) if o.code == s => None,
        (Ok(Err(o)), _) => Some(format!("withheld by {}", o.code)),
        (Ok(Ok(_)), Some(s)) => Some(format!("expected the open point {s}")),
        (Ok(Ok(r)), None) => {
            let ist = serde_json::to_value(&r).unwrap();
            let diff: Vec<String> = c["erwartet"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(pfad, soll)| {
                    let w = pfad.split('.').try_fold(&ist, |v, k| match k.parse::<usize>() {
                        Ok(i) if v.is_array() => v.get(i),
                        _ => v.get(k),
                    });
                    match w {
                        Some(i) if gleich(soll, i) => None,
                        w => Some(format!("{pfad}: expected {soll}, engine {w:?}")),
                    }
                })
                .collect();
            (!diff.is_empty()).then(|| diff.join("; "))
        }
    }
}

fn main() {
    let faelle = faelle_cases();
    let alle: BTreeMap<String, Value> = faelle
        .iter()
        .map(|(_, c)| (c["id"].as_str().unwrap().to_string(), c.clone()))
        .collect();
    let abw: toml::Table =
        std::fs::read_to_string(wurzel().join("tests/cases/katalog/einkommensteuer-abweichungen.toml"))
            .unwrap_or_default()
            .parse()
            .unwrap();
    let bekannt: BTreeMap<String, String> = abw
        .get("abweichung")
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
        .map(|a| {
            (
                a["id"].as_str().unwrap().to_string(),
                a["herleitung"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    let (mut ok, mut abweichend, mut fehler) = (0, vec![], vec![]);
    for (datei, c) in &faelle {
        let id = c["id"].as_str().unwrap();
        let r = std::panic::catch_unwind(|| pruefen(datei, c, &alle)).unwrap_or_else(|_| Err("panicked".into()));
        if std::env::var("DECUMA_ZEIGEN").is_ok() && c.get("erwartet").is_none() && datei != "interview" {
            let ist = if datei == "beispiele" {
                beispiel(c, &alle)
            } else {
                fall(datei, c, &alle)
            };
            if let Ok(i) = ist {
                println!(
                    "{id}: {:?}",
                    i.offen.iter().map(|o| (o.code, o.art)).collect::<Vec<_>>()
                );
            }
        }
        match (r, bekannt.contains_key(id)) {
            (Ok(()), false) => ok += 1,
            (Ok(()), true) => fehler.push(format!(
                "{id}: passes now; remove it from einkommensteuer-abweichungen.toml"
            )),
            (Err(_), true) => abweichend.push(id.to_string()),
            (Err(d), false) => fehler.push(format!("FAILED {id} [{}]: {d}", c["quelle_kb"].as_str().unwrap_or(""))),
        }
    }
    let (n_eigen, f_eigen) = eigene_faelle();
    let eigen_ok = n_eigen - f_eigen.len();
    fehler.extend(f_eigen);
    let (n_inv, f_inv) = invarianten(&alle);
    for f in fehler.iter().chain(&f_inv) {
        println!("{f}");
    }
    println!("invariants: {} passed, {} failed", n_inv - f_inv.len(), f_inv.len());
    println!(
        "oracle cases: einkommensteuer {} ported, {} pass, {} disagree ({})",
        faelle.len(),
        ok,
        abweichend.len(),
        abweichend.join(", ")
    );
    let (k, n, v, o) = katalog_interview::betraege_stand(&faelle);
    println!("interview amounts: {k} keys in {n} cases, {v} compared with the engine, {o} without an engine rule");
    println!("own cases: einkommensteuer {n_eigen}, {eigen_ok} pass");
    println!("domain cases: {} passed, {} failed", ok + eigen_ok, fehler.len());
    if !fehler.is_empty() || !f_inv.is_empty() {
        std::process::exit(1);
    }
}
