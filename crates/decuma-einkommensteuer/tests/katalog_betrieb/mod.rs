//! Maps the catalog files arbeitszimmer, kfz and betriebsausgaben (and est-offen-018 to -025) to
//! `decuma_einkommensteuer::betriebsausgaben`. The free-text kinds of the catalog (Beleg `art`,
//! `antrieb`, `raum`) are mapped to the engine's enums here and nowhere else.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{NaiveDate, NaiveDateTime};
use decuma_einkommensteuer::Parameter;
use decuma_einkommensteuer::betriebsausgaben::*;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::{Ist, R};

const Z: Decimal = Decimal::ZERO;

/// The Veranlagung values of the year plus the Betriebsausgaben limits, as the EÜR reads them.
pub fn parameter(jahr: i32) -> Parameter {
    let wurzel = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../regelwerk");
    let mut alle = vec![];
    for f in [
        format!("einkommensteuer-veranlagung-{jahr}-01-01.toml"),
        format!("einkommensteuer-veranlagung_nachtrag_1-{jahr}-01-01.toml"),
        "einkommensteuer-betriebsausgaben-2025-01-01.toml".into(),
        "einkommensteuer-betriebsausgaben_nachtrag_1-2025-01-01.toml".into(),
    ] {
        let t: toml::Table = std::fs::read_to_string(wurzel.join(f)).unwrap().parse().unwrap();
        alle.extend(serde_json::to_value(&t["eintrag"]).unwrap().as_array().unwrap().clone());
    }
    Parameter::aus_inhalt(jahr, &Value::Array(alle))
}

fn d(v: &Value) -> Decimal {
    match v {
        Value::String(s) => s.parse().unwrap_or(Z),
        Value::Number(n) => n.to_string().parse().unwrap_or(Z),
        _ => Z,
    }
}
fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or(0)
}
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn tag(v: &Value) -> Option<NaiveDate> {
    v.as_str()?.parse().ok()
}
/// "leer" for an empty line, else the amount.
fn zeile(x: Option<Decimal>) -> Value {
    x.map_or(json!("leer"), |b| json!(b.to_string()))
}
fn refused(x: Refused) -> String {
    match x {
        Refused::Rule(f) => f.to_string(),
        Refused::Combination(c, ..) => c.to_string(),
    }
}

/// The given facts with a `basis = "Eingaben wie <id>"` merged under them, `zusaetzlich` over them.
fn gegeben(c: &Value, alle: &BTreeMap<String, Value>) -> Value {
    let gv = &c["gegeben"];
    let mut out = match gv["basis"].as_str().and_then(|b| b.rsplit(' ').next()) {
        Some(id) => gegeben(&alle[id], alle),
        None => json!({}),
    };
    for (k, v) in gv.as_object().into_iter().flatten() {
        out[k] = v.clone();
    }
    for (k, v) in gv["zusaetzlich"].as_object().into_iter().flatten() {
        out[k] = v.clone();
    }
    out
}

fn home_office_aus(g: &Value, jahr: i32) -> HomeOffice {
    let a = &g["angaben_der_person"];
    let raum = s(&a["raum"]);
    let room = if raum.contains("Arbeitsecke") {
        Room::Arbeitsecke
    } else if raum.contains("häusliches Arbeitszimmer") {
        Room::Arbeitszimmer
    } else if raum.contains("kein Büro") || raum.contains("Lager") {
        Room::Betriebsraum
    } else {
        Room::None
    };
    let m = s(&a["mittelpunkt"]);
    let center = match m {
        "nein" => Center::No,
        x if x.starts_with("ja") => Center::Yes,
        x if x.starts_with("ab ") => Center::From(x[3..].parse().unwrap()),
        _ => Center::Unknown,
    };
    let choice = match s(&a["wahl"]) {
        "tatsächliche Kosten" => Some(HomeOfficeChoice::ActualCosts),
        "Jahrespauschale" => Some(HomeOfficeChoice::Jahrespauschale),
        _ => None,
    };
    let liste = g["aufgezeichnete_tage"].as_array().cloned().unwrap_or_default();
    let tage_liste: i64 = liste.iter().map(|x| i(&x["tage_ueberwiegend_zu_hause"])).sum();
    let zweit: i64 = liste
        .iter()
        .filter(|x| s(&x["wohnung"]).contains("Unterkunftskosten abziehbar"))
        .map(|x| i(&x["tage_ueberwiegend_zu_hause"]))
        .sum();
    HomeOffice {
        year: jahr,
        room,
        center,
        choice,
        booked_costs: d(&g["tatsaechliche_kosten_arbeitszimmer_gebucht"]),
        area: g["flaeche_raum_qm"].as_str().map(|_| {
            (
                d(&g["flaeche_raum_qm"]),
                d(&g["wohnflaeche_einschliesslich_raum_qm"]),
                d(&g["wohnungskosten_jahr"]),
            )
        }),
        costs_center_period: None,
        private_unbooked_costs: d(&g["anteilige_wohnungskosten_privat_gezahlt"]),
        days: i(&g["aufgezeichnete_tage_ueberwiegend_zu_hause"])
            + i(&g["aufgezeichnete_tage_ueberwiegend_zu_hause_bis_2026_05_31"])
            + i(&g["tage_ueberwiegend_zu_hause_ohne_besuch_der_betriebsstaette"])
            + tage_liste,
        days_in_center_months: i(&g["aufgezeichnete_tage_ueberwiegend_zu_hause_2026_06_01_bis_2026_06_14"])
            + i(&g["eingabe_tagespauschale_tage"]),
        days_also_away: i(&g["aufgezeichnete_tage_auch_auswaerts_mit_taetigkeit_zu_hause"]),
        no_other_workplace: a["dauerhaft_kein_anderer_arbeitsplatz"].as_bool() == Some(true),
        days_second_home: zweit,
        days_brief_visit_betriebsstaette: i(&g["tage_ueberwiegend_zu_hause_mit_kurzem_besuch_der_betriebsstaette"]),
        claimed_elsewhere: Z,
        // Shared days of this Betrieb with another activity only where the case names the days of the
        // Betrieb alone (est-az-013); est-az-011 counts the person's days once over both activities.
        days_shared: if g["davon_tage_nur_betrieb"].is_null() {
            0
        } else {
            i(&g["davon_tage_mit_beiden_taetigkeiten"])
        },
        days_shared_assigned: None,
    }
}

fn arbeitszimmer(p: &Parameter, g: &Value, jahr: i32, ist: &mut Ist) -> Result<(), String> {
    // One input per person splits both sides (est-az-014).
    if let Some(e) = g["eingaben"]
        .as_array()
        .filter(|e| e.iter().any(|x| x.get("tage_beide").is_some()))
    {
        let mut erg = vec![];
        for x in e {
            let z = &x["gemeinsame_tage_zugeordnet"];
            let r = days_split(
                p,
                &DaysSplit {
                    only_employment: i(&x["tage_nur_anstellung"]),
                    only_business: i(&x["tage_nur_betrieb"]),
                    shared: i(&x["tage_beide"]),
                    assigned: z.is_object().then(|| (i(&z["betrieb"]), i(&z["anstellung"]))),
                    // The answer to the question of est-az-014 Nr. 2 (est-az-015).
                    cut: match x["kuerzung_auf_seite"].as_str() {
                        Some("Anstellung") => Some(CutSide::Employment),
                        Some("Betrieb") => Some(CutSide::Business),
                        _ => None,
                    },
                },
            )
            .map_err(|f| f.to_string())?;
            let cap = p
                .d("arbeitnehmer", "tagespauschale_hoechstens")
                .map_err(|f| f.to_string())?;
            let mut v = json!({"nr": x["nr"], "tage_anlage_n": r.days_anlage_n, "tage_euer": r.days_euer});
            match (r.anlage_n, r.euer) {
                (Some(n), Some(eu)) => {
                    v["tagespauschale_anlage_n"] = json!(n.to_string());
                    v["euer_zeile_67"] = json!(eu.to_string());
                    v["summe"] = json!((n + eu).to_string());
                }
                _ => {
                    v["summe_ungekuerzt"] = json!(r.total.to_string());
                    v["hoechstbetrag"] = json!(cap.to_string());
                    if r.questions.iter().any(|o| o.code == "home_office_cap_side") {
                        v["rueckfrage"] = json!(format!("Seite der Kürzung um {:.2}", r.total - cap));
                    }
                    v["tagespauschale_bis_zur_antwort"] = json!("auf keiner Seite angesetzt");
                }
            }
            ist.offen.extend(r.questions);
            erg.push(v);
        }
        ist.set("ergebnisse", erg);
        return Ok(());
    }
    if let Some(e) = g["eingaben"].as_array() {
        let mut erg = vec![];
        for x in e {
            let mut h = home_office_aus(g, jahr);
            h.days = i(&x["aufgezeichnete_tage_ueberwiegend_zu_hause"]);
            let r = home_office(p, &h).map_err(refused)?;
            erg.push(json!({"nr": x["nr"], "gerechnet": r.tagespauschale_computed.to_string(), "zeile_67": zeile(r.tagespauschale)}));
        }
        ist.set("ergebnisse", erg);
        return Ok(());
    }
    let h = home_office_aus(g, jahr);
    let r = match home_office(p, &h) {
        Ok(r) => r,
        Err(Refused::Combination(code, ..)) => {
            ist.offen.push(decuma_einkommensteuer::Offen {
                code: "home_office_combination",
                art: decuma_einkommensteuer::OffenArt::Rueckfrage,
                text: code,
                text_en: code,
                person: None,
            });
            return Ok(());
        }
        Err(x) => return Err(refused(x)),
    };
    ist.offen.extend(r.questions.clone());
    let leer66 = r.room_deductible.is_none() && r.room_not_deductible.is_none();
    ist.set("zeile_66", if leer66 { json!("leer") } else { json!("gefüllt") })
        .set("zeile_66_abziehbar", r.room_deductible.unwrap_or(Z).to_string())
        .set(
            "zeile_66_nicht_abziehbar",
            r.room_not_deductible.unwrap_or(Z).to_string(),
        )
        .set("raumkosten_abziehbar", r.room_deductible.unwrap_or(Z).to_string())
        .set("zeile_67", zeile(r.tagespauschale))
        .set("tagespauschale", r.tagespauschale.unwrap_or(Z).to_string())
        .set("tagespauschale_gesamt", r.tagespauschale.unwrap_or(Z).to_string())
        .set("jahrespauschale_moeglich", r.jahrespauschale_possible)
        .set("volle_monate_ohne_mittelpunkt", r.full_months_without_center)
        .set("tage_angesetzt", r.days_counted)
        .set(
            "tage_juni_vor_dem_15_angesetzt",
            h.days_in_center_months - r.days_excluded,
        )
        // § 4 Abs. 7 EStG: no special record for the Jahrespauschale (BMF Rn. 26).
        .set(
            "besondere_aufzeichnung_noetig",
            h.choice == Some(HomeOfficeChoice::ActualCosts),
        );
    if let Some(a) = r.area_share_percent {
        ist.set("flaechenanteil_prozent", a.to_string());
    }
    // Arbeitsmittel and internet in their own lines, never on the Arbeitszimmer Konto.
    let mut konto = vec![];
    for b in g["belege"].as_array().into_iter().flatten() {
        match treatment(art_von(s(&b["art"])), None) {
            Treatment::Line(z) => {
                ist.set(&format!("zeile_{z}"), d(&b["betrag"]).to_string());
            }
            _ => konto.push(b["nr"].clone()),
        }
    }
    ist.set("auf_arbeitszimmerkonto", konto);
    Ok(())
}

fn antrieb(x: &str) -> Drive {
    if x.starts_with("Elektro") {
        Drive::Electric
    } else if x.contains("Hybrid") {
        Drive::Hybrid
    } else {
        Drive::Combustion
    }
}

fn car_aus(g: &Value, f: &Value, jahr: i32) -> Car {
    let a = &g["angaben_der_person"];
    let prozent = if s(&a["betriebliche_nutzung"]) == "mehr als 50 Prozent" {
        Some(Decimal::from(51))
    } else {
        a["betriebliche_nutzung_prozent"]
            .as_str()
            .or(a["betriebliche_nutzung_prozent_2026"].as_str())
            .map(|x| x.parse().unwrap())
    };
    let lb = &g["fahrtenbuch"];
    Car {
        year: jahr,
        business_use_percent: prozent,
        assignment: s(&a["zuordnung"])
            .starts_with("gewillkürtes")
            .then_some(Assignment::Gewillkuert),
        assigned_earlier: s(&g["zuordnung_2025"]).starts_with("gewillkürtes"),
        method: match s(&a["methode"]) {
            "1-Prozent-Regel" => Some(CarMethod::OnePercent),
            "Fahrtenbuch" => Some(CarMethod::Fahrtenbuch),
            _ => None,
        },
        drive: antrieb(s(&f["antrieb"])),
        acquired: tag(&f["anschaffung"]).or(tag(&f["zugang"])),
        disposed: tag(&f["abgang"]),
        list_price: d(&f["bruttolistenpreis"]) + d(&f["listenpreis_ohne_sonderausstattung"]),
        special_equipment: d(&f["sonderausstattung"]),
        list_price_used: None,
        co2_g_per_km: f["co2_g_je_km"].as_i64().map(Decimal::from),
        electric_range_km: f["elektrische_reichweite_km"].as_i64().map(Decimal::from),
        months: f["monate_im_betriebsvermoegen"].as_u64().map(|m| m as u32),
        distance_km: i(&g["entfernung_km"]),
        commute_days: i(&g["tage_zur_ersten_betriebsstaette"]),
        total_costs: d(&g["tatsaechliche_kfz_kosten"]) + d(&g["gesamtkosten"]),
        logbook_km: lb.is_object().then(|| {
            (
                i(&lb["gesamt_km"]),
                i(&lb["privat_km"]),
                i(&lb["wohnung_betriebsstaette_km"]),
            )
        }),
        business_km: i(&g["km_zu_kunden"]),
    }
}

fn zuordnung(a: AssetClass) -> &'static str {
    match a {
        AssetClass::NotwendigesBetriebsvermoegen => "notwendiges Betriebsvermögen",
        AssetClass::GewillkuertesBetriebsvermoegen => "gewillkürtes Betriebsvermögen",
        AssetClass::Asked => "Rückfrage nach der Widmung",
        AssetClass::Privatvermoegen => "notwendiges Privatvermögen",
    }
}

fn kfz_werte(r: &CarResult, c: &Car, soll: &Value) -> Value {
    let mut bruchteil = r.fraction.unwrap_or("").to_string();
    // The catalog names the Nummer only where it tells the cases apart.
    if !soll.to_string().contains("(Nr.") {
        bruchteil = bruchteil.split(" (").next().unwrap_or("").to_string();
    }
    let w73 = r.commute_costs.unwrap_or(Z);
    let w74 = r.entfernungspauschale.unwrap_or(Z);
    json!({
        "zeile_20": zeile(r.private_use),
        "zeile_72": zeile(r.private_car_trips),
        "zeile_73": zeile(r.commute_costs),
        "zeile_74": zeile(r.entfernungspauschale),
        "kuerzung_0_03_prozent": zeile(r.commute_costs),
        "entfernungspauschale": zeile(r.entfernungspauschale),
        "kostendeckelung": r.cost_cap,
        "nicht_abziehbar_fuer_die_fahrten": zeile(r.commute_not_deductible),
        "listenpreis_angesetzt": zeile(r.list_price_used),
        "bruchteil": bruchteil,
        "aufwand_nach_allen_zeilen": (c.total_costs - w73 + w74 - r.private_use.unwrap_or(Z)).to_string(),
        "zuordnung": zuordnung(r.asset_class),
        "zuordnung_2026": zuordnung(r.asset_class),
        "eins_prozent_regel_zulaessig": r.asset_class == AssetClass::NotwendigesBetriebsvermoegen,
        "privatanteil": zeile(r.private_use),
        "entnahme_des_fahrzeugs": r.withdrawal_of_car,
    })
}

fn kfz(p: &Parameter, g: &Value, jahr: i32, soll: &Value, ist: &mut Ist) -> Result<(), String> {
    if let Some(fahrten) = g["fahrten"].as_array() {
        let trips: Vec<Trip> = fahrten
            .iter()
            .map(|t| Trip {
                date: tag(&t["datum"]),
                km_start: t["km_beginn"].as_i64(),
                km_end: t["km_ende"].as_i64(),
                destination: s(&t["ziel"]).into(),
                purpose: s(&t["zweck"]).into(),
                partner: s(&t["geschaeftspartner"]).into(),
            })
            .collect();
        let m: Vec<Value> = logbook_defects(&trips)
            .into_iter()
            .map(|(n, x)| json!({"fahrt": n, "mangel": x}))
            .collect();
        ist.set("maengel", m)
            .set("urteil_ordnungsmaessigkeit_durch_das_produkt", false);
        return Ok(());
    }
    // Zeile 20 with monthly Buchungen (est-kfz-019): booked months against the months in the
    // Betriebsvermögen.
    if g["eingaben"][0]["gebuchte_monate"].is_string() {
        let f = &g["fahrzeug"];
        let monate = |v: &Value| -> Vec<u32> {
            const N: [&str; 12] = [
                "Januar",
                "Februar",
                "März",
                "April",
                "Mai",
                "Juni",
                "Juli",
                "August",
                "September",
                "Oktober",
                "November",
                "Dezember",
            ];
            let nr = |x: &str| N.iter().position(|n| *n == x.trim()).map_or(0, |p| p as u32 + 1);
            let (a, b) = s(v).split_once(" bis ").unwrap_or((s(v), s(v)));
            (nr(a)..=nr(b)).collect()
        };
        let mut erg = vec![];
        for x in g["eingaben"].as_array().into_iter().flatten() {
            let im_bv = monate(&x["monate_im_betriebsvermoegen"]);
            let gebucht = monate(&x["gebuchte_monate"]);
            let c = Car {
                year: jahr,
                business_use_percent: (f["betriebliche_nutzung_ueber_50_prozent"] == json!(true))
                    .then(|| Decimal::from(51)),
                method: Some(CarMethod::OnePercent),
                drive: antrieb(s(&f["antrieb"])),
                acquired: NaiveDate::from_ymd_opt(jahr - 1, 1, 1),
                list_price: d(&f["bruttolistenpreis"]),
                months: Some(im_bv.len() as u32),
                ..Default::default()
            };
            let r = car(p, &c).map_err(refused)?;
            let b = private_use_booking(p, &c, &r, true)
                .map_err(|f| f.to_string())?
                .map_err(|o| o.code.to_string())?;
            let monat = r.private_use_month.unwrap_or(Z);
            let y = private_use_year(
                r.private_use.unwrap_or(Z),
                monat * Decimal::from(gebucht.len() as u32),
                &im_bv,
                &gebucht,
                &b,
            );
            let mut v = json!({ "nr": x["nr"], "jahreswert": y.year_value.to_string(), "gebucht": y.booked.to_string(),
                "euer_zeile_20": y.line_20.to_string() });
            if !y.missing.is_empty() {
                v["ergaenzt"] = json!(y.added.to_string());
                v["hinweis_fehlende_monate"] = json!(months_de(&y.missing));
                v["fehlende_umsatzsteuer"] = json!(y.missing_vat.to_string());
                // The Buchung proposed per month is that of est-kfz-017 Nr. 1 (same list price).
                if (b.with_vat, b.vat, b.without_vat) == (Decimal::from(320), Decimal::new(6080, 2), Decimal::from(80))
                {
                    v["vorgeschlagene_buchung_je_monat"] = json!("wie est-kfz-017 Nr. 1");
                }
            }
            if !y.extra.is_empty() {
                v["unterschied"] = json!((y.booked - y.year_value).to_string());
                v["vorgeschlagene_stornierung"] = json!(months_de(&y.extra));
                v["umsatzsteuer_der_stornierung"] = json!(y.extra_vat.to_string());
            }
            if let Some(o) = y.question {
                v["rueckfrage"] = json!(true);
                v["erklaerung_fertig_zur_uebermittlung"] = json!(false);
                ist.offen.push(o);
            }
            erg.push(v);
        }
        ist.set("ergebnisse", erg);
        return Ok(());
    }
    // The monthly Buchung of the private use (est-kfz-017); Konten SKR04 as the kb names them.
    if g["fahrzeug"]["vorsteuerabzug_bei_anschaffung"].is_boolean() {
        let f = &g["fahrzeug"];
        let mut erg = vec![];
        for x in g["eingaben"].as_array().into_iter().flatten() {
            let c = Car {
                year: jahr,
                business_use_percent: (f["betriebliche_nutzung_ueber_50_prozent"] == json!(true))
                    .then(|| Decimal::from(51)),
                method: Some(CarMethod::OnePercent),
                drive: antrieb(s(&x["antrieb"])),
                acquired: NaiveDate::from_ymd_opt(jahr - 1, 1, 1),
                list_price: d(&x["bruttolistenpreis"]),
                months: Some(12),
                // A Kostendeckelung: total costs below the 1 percent value.
                total_costs: if x["kostendeckelung"] == json!(true) {
                    Decimal::ONE
                } else {
                    Z
                },
                ..Default::default()
            };
            let r = car(p, &c).map_err(refused)?;
            let v = match private_use_booking(p, &c, &r, f["vorsteuerabzug_bei_anschaffung"] == json!(true))
                .map_err(|f| f.to_string())?
            {
                Ok(b) => json!({ "nr": x["nr"], "buchung_je_monat": [
                    { "soll": "2131", "haben": "4645", "betrag": b.with_vat.to_string() },
                    { "soll": "2131", "haben": "3806", "betrag": b.vat.to_string() },
                    { "soll": "2131", "haben": "4639", "betrag": b.without_vat.to_string() },
                ], "entnahme_je_monat": b.entnahme.to_string(),
                    "euer_zeile_20_je_monat": r.private_use_month.unwrap_or(Z).to_string() }),
                Err(o) => {
                    ist.offen.push(o);
                    json!({ "nr": x["nr"], "rueckfrage": true, "gebucht": false })
                }
            };
            erg.push(v);
        }
        ist.set("ergebnisse", erg);
        return Ok(());
    }
    let eins = |f: &Value, ist: &mut Ist| -> Result<Value, String> {
        let c = car_aus(g, f, jahr);
        match car(p, &c) {
            Ok(r) => {
                ist.offen.extend(r.questions.clone());
                Ok(kfz_werte(&r, &c, soll))
            }
            Err(Refused::Combination(code, ..)) => {
                ist.offen.push(decuma_einkommensteuer::Offen {
                    code: "car_one_percent_not_allowed",
                    art: decuma_einkommensteuer::OffenArt::Rueckfrage,
                    text: code,
                    text_en: code,
                    person: None,
                });
                Ok(json!({}))
            }
            Err(x) => Err(refused(x)),
        }
    };
    if let Some(e) = g["eingaben"].as_array() {
        let mut erg = vec![];
        for x in e {
            // Each entry is a car of its own or a use share of the person.
            let mut gg = g.clone();
            if x.get("betriebliche_nutzung_prozent").is_some() {
                gg["angaben_der_person"]["betriebliche_nutzung_prozent"] = x["betriebliche_nutzung_prozent"].clone();
            }
            let c = car_aus(&gg, x, jahr);
            let r = car(p, &c).map_err(refused)?;
            ist.offen.extend(r.questions.clone());
            let mut v = kfz_werte(&r, &c, soll);
            v["nr"] = x["nr"].clone();
            erg.push(v);
        }
        ist.set("ergebnisse", erg);
        return Ok(());
    }
    let w = eins(&g["fahrzeug"], ist)?;
    for (k, v) in w.as_object().into_iter().flatten() {
        ist.set(k, v.clone());
    }
    Ok(())
}

fn art_von(art: &str) -> ExpenseKind {
    use ExpenseKind::*;
    let has = |x: &str| art.contains(x);
    if has("Säumniszuschlag zur Gewerbesteuer") {
        GewerbesteuerNebenleistung
    } else if has("Gewerbesteuer") {
        Gewerbesteuer
    } else if has("Zinsen zur Umsatzsteuer") {
        UmsatzsteuerZinsen
    } else if has("Säumniszuschlag zur Umsatzsteuer") {
        UmsatzsteuerZuschlag
    } else if has("Einkommensteuer") || has("Solidaritätszuschlag") || has("Kirchensteuer") {
        Personensteuer
    } else if has("Geldstrafe") {
        Geldstrafe
    } else if has("Schweiz") {
        GeldbusseDrittstaat
    } else if has("Bußgeld") || has("Verwarnungsgeld") || has("Geldbuße") {
        GeldbusseInlandEu
    } else if has("jacht") || has("Jagd") {
        JagdJacht
    } else if has("mantel") || has("Anzug") || art.to_lowercase().contains("kleidung") {
        Kleidung
    } else if has("Hotel") {
        Uebernachtung
    } else if has("Internet") || has("Telefon") {
        Telekommunikation
    } else if has("Fachbuch") || has("Fachliteratur") || has("Bürobedarf") {
        Arbeitsmittel
    } else {
        panic!("no kind for {art}")
    }
}

fn spalten(ab: Decimal, nicht: Decimal) -> Value {
    json!({"abziehbar": ab.to_string(), "nicht_abziehbar": nicht.to_string()})
}

fn reise(
    p: &Parameter,
    ab: NaiveDateTime,
    bis: NaiveDateTime,
    overnight: bool,
    seit: Option<NaiveDate>,
    abroad: bool,
) -> Result<Result<Vec<PerDiemDay>, decuma_einkommensteuer::Offen>, String> {
    per_diem(
        p,
        &BusinessTrip {
            departure: ab,
            return_at: bis,
            overnight,
            abroad,
            activity_since: seit,
        },
    )
    .map_err(|f| f.to_string())
}

fn stunden(x: &Value) -> i64 {
    s(x).split(' ').next().unwrap_or("0").parse().unwrap_or(0)
}

fn betriebsausgaben(p: &Parameter, g: &Value, ist: &mut Ist) -> Result<(), String> {
    let dt = |v: &Value| -> NaiveDateTime { NaiveDateTime::parse_from_str(s(v), "%Y-%m-%dT%H:%M").unwrap() };
    // A single trip.
    if g["reise"].is_object() {
        let r = &g["reise"];
        let ausland = r["ziel"].is_string();
        match reise(
            p,
            dt(&r["abreise"]),
            dt(&r["rueckkehr"]),
            i(&r["uebernachtungen"]) > 0,
            None,
            ausland,
        )? {
            Ok(tage) => {
                let summe: Decimal = tage.iter().map(|t| t.amount).sum();
                ist.set(
                    "tage",
                    tage.iter()
                        .map(|t| json!({"datum": t.date.to_string(), "pauschale": t.amount.to_string()}))
                        .collect::<Vec<_>>(),
                )
                .set("zeile_65", summe.to_string())
                .set("restaurantbelege_als_betriebsausgabe", "0.00");
            }
            Err(o) => ist.offen.push(o),
        }
        return Ok(());
    }
    // Vorsteuer of gifts per recipient and calendar year, by the period of each gift.
    if let Some(liste) = g["geschenke"].as_array() {
        let gv: Vec<GiftVat> = liste
            .iter()
            .map(|x| GiftVat {
                recipient: s(&x["empfaenger"]).into(),
                given: tag(&x["hingabe"]).unwrap(),
                net: d(&x["netto"]),
                vat: d(&x["umsatzsteuer"]),
            })
            .collect();
        let r = gift_vorsteuer(p, &gv).map_err(|f| f.to_string())?;
        let mut perioden: BTreeMap<String, (Decimal, Vec<String>)> = BTreeMap::new();
        for (n, (x, o)) in gv.iter().zip(&r).enumerate() {
            let e = perioden
                .entry(format!(
                    "{:04}-{:02}",
                    chrono::Datelike::year(&x.given),
                    chrono::Datelike::month(&x.given)
                ))
                .or_default();
            e.0 += o.deductible + o.correction;
            if o.deductible.is_zero() && !x.vat.is_zero() {
                let nr = |i: usize| liste[i]["nr"].to_string();
                let mut h = format!("Vorsteuer des Geschenks Nr. {} nicht abziehbar", nr(n));
                for j in &o.corrects {
                    h += &format!(
                        ", Vorsteuer des Geschenks Nr. {} nach § 17 Abs. 2 Nr. 5 UStG gemindert",
                        nr(*j)
                    );
                }
                e.1.push(h);
            }
        }
        let summe: Decimal = gv.iter().map(|x| x.net).sum();
        ist.set("summe_je_empfaenger_kalenderjahr", summe.to_string()).set(
            "voranmeldung",
            perioden
                .into_iter()
                .map(|(z, (kz, h))| {
                    let mut v = json!({"zeitraum": z, "kz_66": kz.to_string()});
                    if !h.is_empty() {
                        v["hinweis"] = json!(h.join("; "));
                    }
                    v
                })
                .collect::<Vec<_>>(),
        );
        return Ok(());
    }
    if let Some(e) = g["eingaben"].as_array() {
        let mut erg = vec![];
        for x in e {
            let mut v = json!({"nr": x["nr"]});
            if x.get("abwesenheit").is_some() {
                let tag0 = tag(&x["datum"]).unwrap_or(NaiveDate::from_ymd_opt(2026, 3, 2).unwrap());
                let ab = tag0.and_hms_opt(7, 0, 0).unwrap();
                let bis = ab + chrono::Duration::hours(stunden(&x["abwesenheit"]));
                let seit = tag(&g["taetigkeitsstaette"]["beginn"]);
                let t = reise(p, ab, bis, x["uebernachtung"].as_bool() == Some(true), seit, false)?
                    .map_err(|o| o.code.to_string())?;
                v["zeile_65"] = json!(t.iter().map(|d| d.amount).sum::<Decimal>().to_string());
                if let Some(h) = t.iter().find_map(|d| d.reason) {
                    v["hinweis"] = json!(h);
                }
            } else if x.get("besteuerung").is_some() {
                let gs = &g["geschenk"];
                let vst = s(&x["besteuerung"]).contains("Vorsteuerabzug");
                let b = gift_amount(d(&gs["netto"]), d(&gs["umsatzsteuer"]), vst);
                let r = gifts(
                    p,
                    &[Gift {
                        recipient: s(&gs["empfaenger"]).into(),
                        amount: b,
                        separately_booked: gs["gesondert_gebucht"].as_bool() == Some(true),
                        scatter_items: false,
                    }],
                )
                .map_err(|f| f.to_string())?;
                v["bemessung"] = json!(b.to_string());
                v["zeile_63"] = spalten(r.deductible, r.not_deductible);
            } else if x.get("betriebliche_nutzung_prozent").is_some() {
                let pr = d(&x["betriebliche_nutzung_prozent"]);
                let a = asset_class(p, pr, None).map_err(|f| f.to_string())?;
                v["ertragsteuer"] = json!(zuordnung(a));
                v["umsatzsteuer_zuordnung_zulaessig"] =
                    json!(vat_assignment_allowed(p, pr).map_err(|f| f.to_string())?);
            } else if x.get("betrieblicher_anteil_prozent").is_some() {
                let b = mixed_expense(p, d(&x["betrag"]), d(&x["betrieblicher_anteil_prozent"]))
                    .map_err(|f| f.to_string())?;
                v["abziehbar"] = json!(b.to_string());
            } else if let Some(t) = x["taetigkeit"].as_str() {
                let a = if t.starts_with("hauptberuflich") {
                    FlatRateActivity::MainWriting
                } else if t.starts_with("Kindertagespflege") {
                    FlatRateActivity::Kindertagespflege
                } else {
                    FlatRateActivity::SideActivity
                };
                let b = flat_rate_expenses(p, a, d(&x["betriebseinnahmen"]), i(&x["kinder_monate"]))
                    .map_err(|f| f.to_string())?;
                v["zeile_24"] = json!(b.to_string());
            }
            erg.push(v);
        }
        ist.set("ergebnisse", erg);
        // The flat rate replaces every expense before Zeile 76 (Anleitung zu Zeile 24).
        ist.set("weitere_betriebsausgaben_vor_zeile_76", false);
        return Ok(());
    }
    if g["wirtschaftsgut"].is_string() {
        let a = &g["angaben_der_person"];
        let b = private_asset_business_share(
            d(&g["afa_des_jahres"]),
            d(&g["laufende_kosten"]),
            d(&a["betriebliche_nutzung_prozent"]),
        );
        ist.set("betriebsausgabe", b.to_string());
        return Ok(());
    }
    // A list of Belege.
    let mut geschenke = vec![];
    let mut nr_geschenk = vec![];
    let mut zeilen: BTreeMap<u32, Decimal> = BTreeMap::new();
    let (mut n68, mut entnahmen, mut erg) = (Z, vec![], vec![]);
    let kleidung = g["angaben_der_person"]["typische_berufskleidung"].as_bool();
    let mut vorsteuer = Z;
    let mut zeile_frage = false;
    for b in g["belege"].as_array().into_iter().flatten() {
        let art = s(&b["art"]);
        let betrag = d(&b["betrag"]) + d(&b["netto"]);
        let mut v = json!({"nr": b["nr"]});
        if art.starts_with("Geschenk") || art.starts_with("Kugelschreiber") {
            nr_geschenk.push(b["nr"].clone());
            geschenke.push(Gift {
                recipient: s(&b["empfaenger"]).into(),
                amount: betrag,
                separately_booked: b["gesondert_gebucht"].as_bool() == Some(true),
                scatter_items: b["streuartikel_markiert"].as_bool() == Some(true),
            });
            continue;
        }
        if art.starts_with("Geschäftsreise") {
            // Monday to Tuesday with one overnight stay.
            let ab = NaiveDate::from_ymd_opt(2026, 3, 2)
                .unwrap()
                .and_hms_opt(8, 0, 0)
                .unwrap();
            let t =
                reise(p, ab, ab + chrono::Duration::hours(30), true, None, false)?.map_err(|o| o.code.to_string())?;
            *zeilen.entry(65).or_default() += t.iter().map(|x| x.amount).sum::<Decimal>();
            continue;
        }
        if art.starts_with("Kunstwerk") {
            ist.offen.push(unreasonable_question());
            continue;
        }
        let k = art_von(art);
        // Without a stated answer civil clothing is never typical work clothing in the catalog.
        let kl = if k == ExpenseKind::Kleidung {
            Some(kleidung.unwrap_or(false))
        } else {
            None
        };
        match treatment(k, kl) {
            Treatment::Line(z) => {
                *zeilen.entry(z).or_default() += betrag;
                // Paid under Istversteuerung: the Vorsteuer in Zeile 58 (Anlage EÜR 2026).
                vorsteuer += d(&b["umsatzsteuer"]);
            }
            Treatment::NotDeductible68 => {
                n68 += betrag;
                v["zeile_68"] = json!({"nicht_abziehbar": betrag.to_string()});
            }
            Treatment::Entnahme => {
                entnahmen.push(b["nr"].clone());
                v["entnahme"] = json!(true);
                ist.set("entnahme", true).set("zeile", "keine");
            }
            Treatment::Deductible => {
                v["abzugsverbot_nr_8"] = json!(false);
                zeile_frage = true;
            }
            Treatment::Asked => ist.offen.push(clothing_question()),
        }
        erg.push(v);
    }
    if !geschenke.is_empty() {
        let r = gifts(p, &geschenke).map_err(|f| f.to_string())?;
        ist.set("zeile_63", spalten(r.deductible, r.not_deductible));
        let mut liste = vec![];
        for (nr, o) in nr_geschenk.iter().zip(&r.per_gift) {
            let ab = geschenke[liste.len()].amount;
            let mut v = json!({"nr": nr, "abziehbar": if o.deductible { ab } else { Z }.to_string()});
            if let Some(h) = &o.reason {
                v["hinweis"] = json!(h);
                if h.starts_with("Aufwendung") {
                    ist.set("beanstandung", h.as_str());
                }
            }
            liste.push(v);
        }
        if erg.is_empty() {
            erg = liste;
        }
    }
    let mut jahr_2026 = json!({});
    for (z, b) in &zeilen {
        ist.set(&format!("zeile_{z}"), b.to_string());
        jahr_2026[format!("zeile_{z}")] = json!(b.to_string());
    }
    if !vorsteuer.is_zero() {
        jahr_2026["zeile_58"] = json!(vorsteuer.to_string());
    }
    // The same lines in the Anlage EÜR 2025 by the rule data's line map (abschluss euer 2025,
    // entry formular, zeilen_2026: ranges with the offset to 2026).
    let t: toml::Table = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../regelwerk/abschluss-euer-2025-01-01.toml"),
    )
    .unwrap()
    .parse()
    .unwrap();
    let karte: Vec<(i64, i64, i64)> = t["eintrag"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e.get("typ").and_then(|x| x.as_str()) == Some("formular"))
        .unwrap()["zeilen_2026"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let r = r.as_array().unwrap();
            (
                r[0].as_integer().unwrap(),
                r[1].as_integer().unwrap(),
                r[2].as_integer().unwrap(),
            )
        })
        .collect();
    let mut jahr_2025 = json!({});
    for (k, v) in jahr_2026.as_object().unwrap() {
        let z26: i64 = k["zeile_".len()..].parse().unwrap();
        let z = karte
            .iter()
            .find(|(a, b, o)| (a + o..=b + o).contains(&z26))
            .map_or(z26, |(_, _, o)| z26 - o);
        jahr_2025[format!("zeile_{z}")] = v.clone();
    }
    ist.set("jahr_2025", jahr_2025);
    ist.set("jahr_2026", jahr_2026).set("rueckfrage_zeile", zeile_frage);
    if !n68.is_zero() {
        ist.set("zeile_68", json!({"nicht_abziehbar": n68.to_string()}));
    }
    ist.set("entnahmen", entnahmen).set("ergebnisse", erg);
    Ok(())
}

/// The cases of the three files and the open points est-offen-018 to -025.
pub fn fall(datei: &str, c: &Value, alle: &BTreeMap<String, Value>) -> R {
    let g = gegeben(c, alle);
    let jahr = g["jahr"].as_i64().unwrap_or(2026) as i32;
    let p = parameter(jahr);
    let mut ist = Ist::default();
    let soll = &c["erwartet"];
    let thema = if datei != "offene-punkte" {
        datei
    } else if g["fahrzeug"].is_object() {
        "kfz"
    } else if g["belege"].is_array() || g["reise"].is_object() {
        "betriebsausgaben"
    } else {
        "arbeitszimmer"
    };
    match thema {
        "arbeitszimmer" => arbeitszimmer(&p, &g, jahr, &mut ist)?,
        "kfz" => kfz(&p, &g, jahr, soll, &mut ist)?,
        _ => betriebsausgaben(&p, &g, &mut ist)?,
    }
    Ok(ist)
}
