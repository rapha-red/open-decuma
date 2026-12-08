//! Maps the catalog file interview.toml (est-int-, est-wk-) to `decuma_einkommensteuer::interview`:
//! the catalog's given facts to a `Situation`, its expectations to the plan. The catalog's German
//! keys and phrasings are mapped here and nowhere else.
//!
//! Compared: `oeffnet` (forms, or "Merkmal n" applies), `schliesst` (the phrase is a known item and
//! the plan does not hold it), `fragen`, `unterlagen` (at least these, wording free: equal or the
//! plan's label continues it, after dropping brackets and punctuation; a few phrasings by alias),
//! `offene_merkmale` and `mit_ja_nein_geschlossen` (exact), the deciding facts (FAKTEN) and the
//! refusals (the expected open point). The amounts of a case (AUSSERHALB) are rules of the
//! computation, not of the map: counted and reported, not compared. Any other key fails the case.

use decuma_einkommensteuer::interview::*;
use serde_json::{Value, json};

/// Catalog key of a fact -> the plan's fact code.
const FAKTEN: &[(&str, &str)] = &[
    ("dauernd_getrennt", "permanently_separated"),
    ("veranlagung", "joint_assessment"),
    ("erstausbildung_abgeschlossen", "first_education_completed"),
    ("fahrtkosten_art", "study_place_first_place"),
    ("sammelpunkt", "collection_point"),
    ("erste_taetigkeitsstaette", "first_place"),
    ("weitraeumiges_taetigkeitsgebiet", "wide_area"),
    ("arbeitszimmer_mittelpunkt", "home_office_center"),
    ("anlage_kap_pflicht", "capital_return_required"),
    ("privates_veraeusserungsgeschaeft", "private_sale"),
    ("progressionsvorbehalt", "progression_proviso"),
    ("pflichtveranlagung", "mandatory_assessment"),
    ("dreimonatsfrist", "three_month_limit"),
    ("altersvorsorge_hoechstbetrag_gekuerzt", "retirement_ceiling_reduced"),
];

/// Amounts and amount-like results: rules of the computation (Anlage N, Sonderausgaben, Kinder,
/// außergewöhnliche Belastungen ...), outside the interview map.
pub const AUSSERHALB: &[&str] = &[
    "sonderausgaben_pauschbetrag",
    "sparer_pauschbetrag",
    "hoechstbetrag",
    "abziehbar",
    "entfernungspauschale",
    "werbungskosten_angesetzt",
    "hoechstbetrag_sonstige_vorsorge",
    "werbungskosten_pauschbetrag",
    "besteuerungsanteil_prozent",
    "steuerfrei",
    "steuerpflichtig",
    "freibetrag_2025",
    "freibetrag_2026",
    "einkuenfte",
    "sonderausgaben",
    "werbungskosten",
    "fahrtkosten",
    "verpflegung",
    "verpflegung_zeitraeume",
    "fahrtkosten_auswaertstaetigkeit",
    "tagespauschale",
    "arbeitszimmer",
    "arbeitsmittel",
    "unterkunft",
    "familienheimfahrten",
    "tagespauschale_an_tagen_in_der_zweitwohnung",
    "kindergeld_jahr",
    "kinderfreibetrag",
    "bea_freibetrag",
    "beruecksichtigt",
    "behinderten_pauschbetrag_uebertragbar",
    "freibetrag",
    "entlastungsbetrag",
    "uebertragung_ohne_antrag",
    "anrechenbare_bezuege",
    "hoechstbetrag_gekuerzt",
    "behinderten_pauschbetrag",
    "fahrtkostenpauschale",
    "fahrtkosten_arbeit",
    "hinterbliebenen_pauschbetrag",
    "pflege_pauschbetrag",
    "aufwendungen_vor_zumutbarer_belastung",
    "steuerermaessigung",
    "pauschale_sonstige_auslagen",
    "steuerpflichtiger_gewinn",
    "kirchensteuer_sonderausgabe",
    "sparzulage_anspruch",
    "ueber_pauschbetrag",
    "fahrten_im_gebiet",
    "telekommunikation",
    "bildschirmbrille_abziehbar",
    "bewirtung_abziehbar",
    "geschenk_abziehbar",
    "fahrtkosten_ab_sammelpunkt",
    "fahrtkosten_reisekosten",
    "verpflegung_baustelle_x",
    "verpflegung_baustelle_y",
    "uebernachtungspauschale",
    "tage_zeile_29",
    "abziehbare_ausgaben",
    "kleidung_abziehbar",
    "reinigung_abziehbar",
    "schuhe_abziehbar",
    "verpflegung_vor_kuerzung",
    "kuerzung",
    "summe_ohne_fahrtkosten",
];

/// Catalog phrasings that differ from the kb wording the plan uses.
const ALIAS: &[(&str, &[&str])] = &[
    ("Fragen zur Veranlagungsart", &["Zusammen- oder Einzelveranlagung"]),
    (
        "Unterhalt an den früheren Ehegatten",
        &["Unterhalt gezahlt oder erhalten"],
    ),
    (
        "Zustimmung des Empfängers zum Sonderausgabenabzug",
        &["Zustimmung zum Sonderausgabenabzug"],
    ),
    ("Studienbescheinigung", &["Studien- oder Ausbildungsbescheinigung"]),
    ("Hortkosten mit Rechnung und Überweisung", &["Kosten der Betreuung"]),
    (
        "ob eine andere volljährige Person im Haushalt lebt",
        &["Haushaltsgemeinschaft mit anderer volljähriger Person"],
    ),
    ("Papierbescheinigung des Anbieters", &["Bescheinigung des Anbieters"]),
    ("Anlage N Zeilen 58, 59", &["Anlage N Zeile 58", "Anlage N Zeile 59"]),
];

/// The open point each refusal case must raise.
const ERWARTET_OFFEN: &[(&str, &str)] = &[
    ("est-int-027", "collection_point_instruction"),
    ("est-int-032", "home_office_days_exceed"),
    ("est-int-036", "second_household_single"),
    ("est-int-049", "maintenance_abroad"),
    ("est-int-058", "energy_renovation"),
    ("est-wk-010", "per_diem_abroad"),
    ("est-wk-013", "class_trips"),
];

fn norm(s: &str) -> String {
    let mut out = String::new();
    let mut tiefe = 0;
    for ch in s.chars() {
        match ch {
            '(' => tiefe += 1,
            ')' => tiefe -= 1,
            c if tiefe == 0 => out.extend(if c.is_alphanumeric() {
                c.to_lowercase().collect::<Vec<_>>()
            } else {
                vec![' ']
            }),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The catalog phrase names this label: equal, or the label continues it.
fn passt(phrase: &str, label: &str) -> bool {
    let (p, l) = (norm(phrase), norm(label));
    l == p || l.starts_with(&format!("{p} "))
}

fn varianten(phrase: &str) -> Vec<&str> {
    ALIAS
        .iter()
        .find(|(a, _)| *a == phrase)
        .map(|(_, v)| v.to_vec())
        .unwrap_or_else(|| vec![phrase])
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn situation(g: &Value) -> Situation {
    let has = |k: &str| !g[k].is_null();
    let mut h = json!(null);
    let status = match s(&g["familienstand"]) {
        "ledig" => Some("single"),
        "verheiratet" => Some("married"),
        "geschieden" => Some("divorced"),
        "verwitwet" => Some("widowed"),
        "dauernd getrennt" => Some("separated"),
        _ if s(&g["veranlagung"]) == "Zusammenveranlagung" => Some("married"),
        _ => None,
    };
    if let Some(st) = status {
        h = json!({
            "status": st,
            "apart_for_work": s(&g["getrennte_wohnungen_grund"]).contains("beruflich"),
            "assessment_chosen": g["veranlagungsart_gewaehlt"].as_bool().unwrap_or(false),
            "return_for_deceased": g["erklaerung_auch_fuer_verstorbene_person"].as_bool().unwrap_or(false),
            "maintenance": has("unterhalt_ueberwiesen").then_some("paid"),
        });
    }
    // Person A (and B where the catalog names two employees).
    let mut income = vec![];
    let job = |kind: &str| {
        let mut j = json!({ "kind": kind });
        let wp = match s(&g["arbeitsort"]) {
            "erste Tätigkeitsstätte" => Some("first_place"),
            "Sammelpunkt" => Some("collection_point"),
            "weiträumiges Tätigkeitsgebiet" => Some("wide_area"),
            "keine erste Tätigkeitsstätte" => Some("none"),
            _ if has("entfernung_naechster_zugang_km") => Some("wide_area"),
            _ if has("weisung_arbeitgeber") || has("faehrt_meist_zum_betrieb") => None,
            _ if has("entfernung_km") || has("tage_erste_taetigkeitsstaette") || has("entfernung_flughafen_km") => {
                Some("first_place")
            }
            _ => None,
        };
        j["workplace"] = json!(wp);
        if let Some(n) = g["berufsgruppe"].as_u64() {
            j["job_group"] = json!(
                [
                    "office",
                    "field_sales",
                    "construction_site",
                    "driver",
                    "aircrew",
                    "care",
                    "teacher",
                    "public_service",
                    "delivery_forestry",
                    "arts_media",
                    "work_clothing"
                ][n as usize - 1]
            );
        }
        if has("weisung_arbeitgeber") || has("faehrt_meist_zum_betrieb") {
            j["meets_at_depot"] = json!(true);
            let w = s(&g["weisung_arbeitgeber"]);
            j["daily_by_instruction"] =
                json!((w != "unbekannt" && !w.is_empty()).then(|| w.contains("jedem Arbeitstag")));
        }
        for k in [
            "mehrtaegige_einsaetze_von_anfang_an_vorgesehen",
            "mehrtaegige_fernbaustellen_von_anfang_an_vorgesehen",
        ] {
            if has(k) {
                j["multi_day_planned"] = g[k].clone();
            }
        }
        if has("zuordnung_dienststelle") {
            j["assigned_place"] = g["zuordnung_dienststelle"].clone();
        }
        if s(&g["arbeitgeber"]).contains("ambulant") {
            j["care_setting"] = json!("ambulant");
            j["same_patients_daily"] = g["dieselben_personen_arbeitstaeglich"].clone();
        }
        if has("dienstreisen") {
            j["business_trips"] = json!(true);
        }
        if has("umlauf") {
            j["trips_abroad"] = json!(true);
        }
        if has("klassenfahrt_kosten") {
            j["class_trips"] = json!(true);
        }
        if has("beihilfeanspruch") {
            j["beihilfe"] = g["beihilfeanspruch"].clone();
        }
        if has("lohnsteuerbescheinigung_uebermittelt") {
            j["lohnsteuerbescheinigung_transmitted"] = g["lohnsteuerbescheinigung_uebermittelt"].clone();
            j["special_lines"] = g["angaben_in_zeilen_10_18_19_21_bis_26"].clone();
            // The Werbungskosten the person expects, from the engine's Entfernungspauschale.
            let p = super::parameter(2025);
            let km = g["entfernung_km"].as_i64().unwrap_or(0);
            let tage = g["tage_erste_taetigkeitsstaette"].as_i64().unwrap_or(0);
            let wk = decuma_einkommensteuer::abzuege::entfernungspauschale(&p, km, tage, true).unwrap()
                + super::dz(&g["weitere_werbungskosten"]);
            j["werbungskosten"] = json!(wk.to_string());
        }
        j
    };
    let arbeitnehmer = g["arbeitnehmer"].as_array().map_or(0, Vec::len);
    match s(&g["beschaeftigung"]) {
        "Arbeitnehmer" => income.push(job("employee")),
        "Beamter" => income.push(job("beamter")),
        "Pensionär" => income.push(json!({ "kind": "pensioner" })),
        "Rentner" => income.push(json!({ "kind": "retiree" })),
        "Minijob" => income.push(json!({ "kind": "minijob", "flat_taxed": g["pauschal_versteuert"] })),
        "selbständig" => income.push(json!({ "kind": "self_employed" })),
        _ => {}
    }
    if arbeitnehmer > 0 {
        income.push(job("employee"));
    }
    let arbeitsort_da = [
        "arbeitsort",
        "berufsgruppe",
        "entfernung_km",
        "tage_erste_taetigkeitsstaette",
        "entfernung_naechster_zugang_km",
        "weisung_arbeitgeber",
        "faehrt_meist_zum_betrieb",
        "zuordnung_dienststelle",
        "entfernung_flughafen_km",
    ]
    .iter()
    .any(|k| has(k));
    if income.is_empty() && arbeitsort_da {
        income.push(job("employee"));
    }
    if let Some(l) = g["lohnersatz"].as_str() {
        let kind = match l {
            "Arbeitslosengeld" => "unemployment",
            "Kurzarbeitergeld" => "short_time_work",
            "Krankengeld" => "sick_pay",
            _ => "parental_allowance",
        };
        income.push(
            json!({ "kind": "wage_replacement", "benefit": kind, "amount": g["betrag"],
            "on_lohnsteuerbescheinigung": g["auf_lohnsteuerbescheinigung"] }),
        );
    }
    match s(&g["nebentaetigkeit"]) {
        "" => {}
        "selbständige Tätigkeit" => income.push(json!({ "kind": "self_employed" })),
        _ => income.push(json!({ "kind": "side_activity", "as_employee": g["als_arbeitnehmer"] })),
    }
    if has("leistung") {
        income.push(json!({ "kind": "occasional" }));
    }
    let mut person = json!({});
    if !income.is_empty() {
        person["income"] = json!(income);
    }
    if has("ausbildung") || has("entfernung_hochschule_km") {
        let fr = &g["fruehere_ausbildung"];
        let earlier = fr.is_object().then(|| {
            json!({ "months": fr["dauer_monate"], "full_time": fr["vollzeit"],
                "final_exam": fr["abschlusspruefung"], "completed": fr["abgeschlossen"] })
        });
        person["education"] = json!([{
            "in_employment": g["dienstverhaeltnis_waehrend_ausbildung"].as_bool().unwrap_or(false),
            "full_time_study": s(&g["ausbildung"]).contains("Vollzeit"),
            "earlier": earlier,
        }]);
    }
    let ho = if has("arbeitszimmer_mittelpunkt") || has("arbeitszimmer_vorhanden") {
        Some("center")
    } else if g["anderer_arbeitsplatz_verfuegbar"] == false || g["anderer_arbeitsplatz_in_der_schule"] == false {
        Some("no_other_workplace")
    } else if has("tage_homeoffice") {
        Some("days")
    } else {
        None
    };
    if let Some(k) = ho {
        person["home_office"] = json!({
            "kind": k,
            "days_home": g["tage_homeoffice"],
            "days_first_place": if has("tage_betrieb") { &g["tage_betrieb"] } else { &g["tage_erste_taetigkeitsstaette"] },
            "working_days": g["arbeitstage"],
            "equipment": has("schreibtisch"),
        });
    }
    if has("hauptwohnung") {
        person["second_household"] = json!(true);
    }
    let mut persons = vec![];
    if person.as_object().is_some_and(|o| !o.is_empty()) {
        persons.push(person);
    }
    if arbeitnehmer == 2 {
        persons.push(json!({ "income": [{ "kind": "employee" }] }));
    }
    // Merkmal 7 to 15.
    let mut sit = json!({ "household": h, "persons": persons });
    let kind = &g["kind"];
    if kind.is_object() {
        let betreuung = has("betreuung") || !kind["betreuung"].is_null();
        sit["children"] = json!([{
            "age": kind["alter"],
            "disability": !kind["grad_der_behinderung"].is_null(),
            "childcare": betreuung,
            "away_for_education": kind["auswaertig_untergebracht"].as_bool().unwrap_or(false),
            "private_school": has("schulgeld_ohne_beherbergung_betreuung_verpflegung"),
            "insurance_paid": kind["beitraege_von_eltern_getragen"].as_bool().unwrap_or(false),
            "with_other_parent": s(&kind["gemeldet_bei"]) == "anderer Elternteil",
        }]);
    } else if let Some(n) = g["kinder"].as_u64() {
        sit["children"] = json!((0..n).map(|_| json!({})).collect::<Vec<_>>());
    }
    if g["person"].is_object() {
        sit["supported_persons"] = json!([{ "abroad": s(&g["person"]["wohnsitz"]) != "Inland" }]);
    }
    let mut health = vec![];
    if let Some(d) = g["grad_der_behinderung"].as_u64() {
        health.push(json!({ "kind": "disability", "degree": d, "marks": g["merkzeichen"] }));
    }
    if let Some(v) = g["grad_der_behinderung_verlauf"].as_array() {
        let d = v.iter().filter_map(|x| x["grad"].as_u64()).max();
        health.push(json!({ "kind": "disability", "degree": d }));
    }
    if has("hinterbliebenenbezuege") {
        health.push(json!({ "kind": "survivor" }));
    }
    if has("gepflegte_person") {
        health.push(json!({ "kind": "care_of_relative" }));
    }
    if has("pflegeheim_kosten") {
        health.push(json!({ "kind": "costs" }));
    }
    if !health.is_empty() {
        sit["health"] = json!(health);
    }
    let mut housing = vec![];
    match s(&g["wohnung"]) {
        w if w.starts_with("Eigentum") => housing.push("owner"),
        "Miete" => housing.push("tenant"),
        _ => {}
    }
    if has("massnahme") {
        housing.push("energy_renovation");
    }
    if has("umzug_am") && has("anlass") {
        housing.push("move_for_work");
    }
    if !housing.is_empty() {
        sit["housing"] = json!(housing);
    }
    let mut capital = vec![];
    if has("kapitalertraege_inland") && g["abgeltungsteuer_einbehalten"] == true {
        capital.push(json!({ "kind": "domestic_withheld" }));
    }
    if g["inlaendischer_steuerabzug"] == false {
        capital.push(json!({ "kind": "without_deduction" }));
    }
    if has("beteiligung_prozent") {
        capital.push(json!({ "kind": "holding" }));
    }
    if let Some(v) = g["verkauf"].as_object() {
        let art = s(&v["art"]);
        let asset = if art.starts_with("Grundstück") {
            "land"
        } else if art.starts_with("Krypto") {
            "crypto"
        } else {
            "other"
        };
        capital.push(json!({ "kind": "sale", "asset": asset, "acquired": v["angeschafft"], "sold": v["veraeussert"] }));
    }
    if has("staking_ertraege") {
        capital.push(json!({ "kind": "crypto_yield" }));
    }
    if !capital.is_empty() {
        sit["capital"] = json!(capital);
    }
    let mut letting = vec![];
    letting.extend(std::iter::repeat_n(
        "property",
        g["objekte_vermietet"].as_u64().unwrap_or(0) as usize,
    ));
    if g["arbeitszimmer_an_arbeitgeber_vermietet"] == true {
        letting.push("office_to_employer");
    }
    if !letting.is_empty() {
        sit["letting"] = json!(letting);
    }
    let mut provision = vec![];
    for (k, v) in [
        ("riester_vertrag", "riester"),
        ("kirchensteuer_gezahlt", "church_member"),
        ("parteispende", "donations"),
        ("vermoegenswirksame_leistungen", "vl"),
    ] {
        if has(k) {
            provision.push(v);
        }
    }
    if s(&g["krankenversicherung"]) == "privat" {
        provision.push("private_insurance");
    }
    if !provision.is_empty() {
        sit["provision"] = json!(provision);
    }
    let mut abroad = vec![];
    for st in g["arbeitslohn_ausland_staaten"].as_array().into_iter().flatten() {
        abroad.push(json!({ "kind": "wages_abroad", "state": st }));
    }
    if has("grenzgaenger_nach") {
        abroad.push(json!({ "kind": "cross_border_commuter" }));
    }
    if !abroad.is_empty() {
        sit["abroad"] = json!(abroad);
    }
    if let Some(art) = g["ereignis"]["art"].as_str() {
        let e = match art {
            "Heirat" => "marriage",
            "Geburt" => "birth",
            "zweites Dienstverhältnis nebeneinander" => "second_job_concurrent",
            "Arbeitgeberwechsel nacheinander mit Umzug" => "job_change_with_move",
            "Elternzeit mit Elterngeld" => "wage_replacement",
            "Rentenbeginn" => "retirement_start",
            "Umzug" => "move",
            "Erbschaft einer Wohnung" => "property_change",
            x => panic!("event {x}"),
        };
        sit["events"] = json!([e]);
    }
    serde_json::from_value(sit).unwrap_or_else(|e| panic!("situation: {e}"))
}

fn liste(v: &Value) -> Vec<&str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

pub fn pruefen(c: &Value) -> Result<(), String> {
    let id = s(&c["id"]);
    let plan = plan(&super::parameter(2025), &situation(&c["gegeben"])).map_err(|e| e.to_string())?;
    if c.get("erwartet_status").is_some() || c.get("erwartet_ablehnung").is_some() {
        let code = ERWARTET_OFFEN
            .iter()
            .find(|(i, _)| *i == id)
            .ok_or("refusal case without its open point in ERWARTET_OFFEN")?
            .1;
        return match plan.open.iter().find(|o| o.code == code) {
            Some(o) if o.haelt_zurueck() => Ok(()),
            _ => Err(format!(
                "expected the open point {code}, plan raised {:?}",
                plan.open.iter().map(|o| o.code).collect::<Vec<_>>()
            )),
        };
    }
    let mut diff = vec![];
    let alles: Vec<&Item> = plan
        .forms
        .iter()
        .chain(&plan.questions)
        .chain(&plan.documents)
        .collect();
    let applies = |m: u8| {
        plan.merkmale
            .iter()
            .any(|x| x.merkmal == m && x.state == MerkmalState::Applies)
    };
    let fehlt = |phrase: &str, in_: &[Item]| !varianten(phrase).iter().all(|v| in_.iter().any(|i| passt(v, &i.label)));
    for (k, soll) in c["erwartet"].as_object().into_iter().flatten() {
        match k.as_str() {
            "anmerkung" => {}
            "oeffnet" => {
                for p in liste(soll) {
                    if let Some(m) = p.strip_prefix("Merkmal ") {
                        let n: u8 = m.split(' ').next().unwrap().parse().unwrap();
                        if !applies(n) {
                            diff.push(format!("Merkmal {n} does not apply"));
                        }
                    } else if fehlt(p, &plan.forms) {
                        diff.push(format!("form \"{p}\" not opened"));
                    }
                }
            }
            "fragen" if liste(soll).iter().any(|p| fehlt(p, &plan.questions)) => diff.push(format!(
                "questions {:?} missing",
                liste(soll)
                    .into_iter()
                    .filter(|p| fehlt(p, &plan.questions))
                    .collect::<Vec<_>>()
            )),
            "unterlagen" if liste(soll).iter().any(|p| fehlt(p, &plan.documents)) => diff.push(format!(
                "documents {:?} missing",
                liste(soll)
                    .into_iter()
                    .filter(|p| fehlt(p, &plan.documents))
                    .collect::<Vec<_>>()
            )),
            "fragen" | "unterlagen" => {}
            "schliesst" => {
                for p in liste(soll) {
                    let p = p.split(" für ").next().unwrap();
                    for v in varianten(p) {
                        if !ITEMS.iter().any(|d| passt(v, d.label)) {
                            diff.push(format!("\"{v}\" names no item of the map"));
                        } else if let Some(i) = alles.iter().find(|i| passt(v, &i.label)) {
                            diff.push(format!("\"{v}\" should be closed, plan holds \"{}\"", i.label));
                        }
                    }
                }
            }
            "offene_merkmale" | "mit_ja_nein_geschlossen" => {
                let soll: Vec<u64> = soll.as_array().unwrap().iter().filter_map(Value::as_u64).collect();
                let ist: Vec<u64> = plan
                    .merkmale
                    .iter()
                    .filter(|x| (x.state == MerkmalState::Applies) == (k == "offene_merkmale"))
                    .map(|x| x.merkmal as u64)
                    .collect();
                if soll != ist {
                    diff.push(format!("{k}: expected {soll:?}, plan {ist:?}"));
                }
            }
            _ if AUSSERHALB.contains(&k.as_str()) => {}
            _ => {
                let Some((_, code)) = FAKTEN.iter().find(|(f, _)| f == k) else {
                    diff.push(format!("{k}: key not mapped"));
                    continue;
                };
                // "Zusammenveranlagung", "Entfernungspauschale", "Dienststelle" state a yes.
                let soll = soll.as_bool().unwrap_or(soll.is_string());
                match plan.facts.iter().find(|f| f.code == *code) {
                    Some(f) if f.value == soll => {}
                    f => diff.push(format!("{k}: expected {soll}, plan {:?}", f.map(|f| f.value))),
                }
            }
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The amounts of the file not compared by this runner: (keys, cases).
pub fn ausserhalb(faelle: &[(String, Value)]) -> (usize, usize) {
    let mut keys = 0;
    let mut cases = 0;
    for (_, c) in faelle.iter().filter(|(d, _)| d == "interview") {
        let n = c["erwartet"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| AUSSERHALB.contains(&k.as_str()))
            .count();
        keys += n;
        cases += usize::from(n > 0);
    }
    (keys, cases)
}
