//! Maps the catalog file interview.toml (est-int-, est-wk-) to `decuma_einkommensteuer::interview`:
//! the catalog's given facts to a `Situation`, its expectations to the plan. The catalog's German
//! keys and phrasings are mapped here and nowhere else.
//!
//! Compared: `oeffnet` (forms, or "Merkmal n" applies), `schliesst` (the phrase is a known item and
//! the plan does not hold it), `fragen`, `unterlagen` (at least these, wording free: equal or the
//! plan's label continues it, after dropping brackets and punctuation; a few phrasings by alias),
//! `offene_merkmale` and `mit_ja_nein_geschlossen` (exact), the deciding facts (FAKTEN) and the
//! refusals (the expected open point). The amounts of a case (AUSSERHALB) are compared with the
//! engine's computation (`betraege`) where the engine has the rule; the others are listed in
//! OHNE_REGEL with the topic the engine does not compute. An amount in neither fails the case, as
//! does any other key.

use decuma_einkommensteuer::abzuege as ab;
use decuma_einkommensteuer::betriebsausgaben as ba;
use decuma_einkommensteuer::interview::*;
use decuma_einkommensteuer::veranlagung::{Person, veranlagen};
use decuma_einkommensteuer::{Fehlt, anlagen as an};
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};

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
/// außergewöhnliche Belastungen ...), outside the interview map; compared by `betraege`.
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

// Topics the engine does not compute (its `veranlagung::AUSSERHALB` and `NOT_COMPUTED` topics, or
// a rule it has no function for); the amounts of these keys are counted, not compared.
const REALSPLITTING: &str = "Unterhalt an den früheren Ehegatten (§ 10 Abs. 1a Nr. 1 EStG)";
const VERSORGUNG: &str = "Versorgungsbezüge (topic versorgungsbezuege)";
const STEUERFREI_3_26: &str = "steuerfreie Einnahmen nach § 3 Nr. 26, 26a EStG";
const LEISTUNGEN_22_3: &str = "sonstige Einkünfte aus Leistungen (§ 22 Nr. 3 EStG)";
const AUSBILDUNG: &str = "Ausbildungskosten (§ 10 Abs. 1 Nr. 7, § 9 Abs. 6 EStG; Anlage N Zeile 60)";
const REISEKOSTEN: &str = "Reisekosten der Auswärtstätigkeit (Anlage N Zeilen 65 bis 77: Fahrten je km, gestellte Mahlzeiten, Übernachtung, Dreimonatsfrist je Tätigkeitsstätte)";
const FORMEINGABE: &str = "an input of the form (Zeile 29), passed to the engine, not computed by it";
const EINZELPOSTEN: &str = "single Werbungskosten items (Arbeitsmittel, Kleidung, Telekommunikation, Bewirtung: R 9.1, R 3.31, H 9.1, H 9.12 LStR/LStH)";
const DOPPELTE_HAUSHALTSFUEHRUNG: &str = "doppelte Haushaltsführung (§ 9 Abs. 1 Satz 3 Nr. 5 EStG)";
const KIND_WEITERES: &str =
    "Anlage Kind beyond Kindergeld and Freibeträge (§ 32 Abs. 4, § 33a Abs. 2, § 10 Abs. 1 Nr. 9 EStG, Übertragung)";
const BEHINDERUNG_UNTERHALT: &str = "Behinderung, Pflege, Unterhalt (topic behinderung_unterhalt)";
const HAUSHALTSERSPARNIS: &str = "Haushaltsersparnis bei Heimunterbringung (§ 33 EStG)";
const UMZUG: &str = "Umzugskostenpauschale (BMF vom 28.12.2023)";
const VERAEUSSERUNG: &str = "private Veräußerungsgeschäfte (topic veraeusserung)";
const PARTEISPENDE: &str = "Steuerermäßigung für Parteispenden (§ 34g EStG)";
const SPARZULAGE: &str = "Arbeitnehmer-Sparzulage (5. VermBG)";

/// The amount keys without an engine rule: (case, key, topic); case "*": every case with the key.
const OHNE_REGEL: &[(&str, &str, &str)] = &[
    ("est-int-004", "hoechstbetrag", REALSPLITTING),
    ("est-int-004", "abziehbar", REALSPLITTING),
    ("est-int-009", "werbungskosten_pauschbetrag", VERSORGUNG),
    ("*", "steuerfrei", STEUERFREI_3_26),
    ("est-int-015", "steuerpflichtig", STEUERFREI_3_26),
    ("*", "freibetrag_2025", STEUERFREI_3_26),
    ("*", "freibetrag_2026", STEUERFREI_3_26),
    ("*", "abziehbare_ausgaben", STEUERFREI_3_26),
    ("*", "einkuenfte", LEISTUNGEN_22_3),
    ("est-int-018", "steuerpflichtig", LEISTUNGEN_22_3),
    ("est-int-019", "steuerpflichtig", LEISTUNGEN_22_3),
    ("*", "sonderausgaben", AUSBILDUNG),
    ("est-int-021", "werbungskosten", AUSBILDUNG),
    ("est-int-022", "werbungskosten", AUSBILDUNG),
    ("est-int-025", "fahrtkosten", REISEKOSTEN),
    ("est-wk-003", "fahrtkosten", REISEKOSTEN),
    ("est-wk-011", "fahrtkosten", REISEKOSTEN),
    ("est-int-025", "verpflegung", REISEKOSTEN),
    ("est-wk-018", "verpflegung", REISEKOSTEN),
    ("*", "kuerzung", REISEKOSTEN),
    ("*", "fahrten_im_gebiet", REISEKOSTEN),
    ("*", "verpflegung_zeitraeume", REISEKOSTEN),
    ("*", "fahrtkosten_auswaertstaetigkeit", REISEKOSTEN),
    ("*", "fahrtkosten_reisekosten", REISEKOSTEN),
    ("*", "fahrtkosten_ab_sammelpunkt", REISEKOSTEN),
    ("*", "verpflegung_baustelle_x", REISEKOSTEN),
    ("*", "verpflegung_baustelle_y", REISEKOSTEN),
    ("*", "uebernachtungspauschale", REISEKOSTEN),
    ("*", "tage_zeile_29", FORMEINGABE),
    ("*", "arbeitsmittel", EINZELPOSTEN),
    ("*", "telekommunikation", EINZELPOSTEN),
    ("*", "bildschirmbrille_abziehbar", EINZELPOSTEN),
    ("*", "bewirtung_abziehbar", EINZELPOSTEN),
    ("*", "kleidung_abziehbar", EINZELPOSTEN),
    ("*", "reinigung_abziehbar", EINZELPOSTEN),
    ("*", "schuhe_abziehbar", EINZELPOSTEN),
    ("*", "summe_ohne_fahrtkosten", EINZELPOSTEN),
    ("*", "unterkunft", DOPPELTE_HAUSHALTSFUEHRUNG),
    (
        "*",
        "tagespauschale_an_tagen_in_der_zweitwohnung",
        DOPPELTE_HAUSHALTSFUEHRUNG,
    ),
    ("*", "beruecksichtigt", KIND_WEITERES),
    ("*", "behinderten_pauschbetrag_uebertragbar", KIND_WEITERES),
    ("*", "freibetrag", KIND_WEITERES),
    ("est-int-044", "abziehbar", KIND_WEITERES),
    ("*", "uebertragung_ohne_antrag", KIND_WEITERES),
    ("*", "anrechenbare_bezuege", BEHINDERUNG_UNTERHALT),
    ("*", "hoechstbetrag_gekuerzt", BEHINDERUNG_UNTERHALT),
    ("est-int-048", "abziehbar", BEHINDERUNG_UNTERHALT),
    ("*", "behinderten_pauschbetrag", BEHINDERUNG_UNTERHALT),
    ("*", "fahrtkostenpauschale", BEHINDERUNG_UNTERHALT),
    ("*", "fahrtkosten_arbeit", BEHINDERUNG_UNTERHALT),
    ("*", "hinterbliebenen_pauschbetrag", BEHINDERUNG_UNTERHALT),
    ("*", "pflege_pauschbetrag", BEHINDERUNG_UNTERHALT),
    ("*", "aufwendungen_vor_zumutbarer_belastung", HAUSHALTSERSPARNIS),
    ("*", "pauschale_sonstige_auslagen", UMZUG),
    ("*", "steuerpflichtiger_gewinn", VERAEUSSERUNG),
    ("est-int-073", "steuerermaessigung", PARTEISPENDE),
    ("*", "sparzulage_anspruch", SPARZULAGE),
];

fn ohne_regel(id: &str, k: &str) -> Option<&'static str> {
    OHNE_REGEL
        .iter()
        .find(|(c, key, _)| (*c == "*" || *c == id) && *key == k)
        .map(|x| x.2)
}

/// Wages or pension receipts the catalog leaves out: the Pauschbeträge are limited to the receipts
/// (§ 9a Satz 2 EStG); a case that states none states that the limit does not bite.
const OHNE_GRENZE: Decimal = Decimal::from_parts(1_000_000, 0, 0, false, 0);

fn pd(v: &Value) -> Decimal {
    super::dz(v)
}

/// The engine's computation of a case's amounts, for the keys the engine has a rule for. Inputs
/// are mapped from the catalog's facts; every figure comes from an engine function or the engine's
/// rule data, never from arithmetic here.
fn betraege(c: &Value, plan: &Plan) -> Result<Map<String, Value>, String> {
    let p = super::parameter(2025);
    let pb = super::katalog_betrieb::parameter(2025);
    let g = &c["gegeben"];
    let soll = &c["erwartet"];
    let has = |k: &str| !g[k].is_null();
    let want = |k: &str| !soll[k].is_null();
    let e = |x: Result<Decimal, Fehlt>| x.map_err(|f| f.to_string());
    let i = |k: &str| g[k].as_i64().unwrap_or(0);
    let mut ist = Map::new();
    let mut put = |k: &str, v: Decimal| {
        ist.insert(k.to_string(), json!(v.to_string()));
    };
    let married = s(&g["familienstand"]) == "verheiratet" || s(&g["veranlagung"]) == "Zusammenveranlagung";
    if want("sonderausgaben_pauschbetrag") {
        put(
            "sonderausgaben_pauschbetrag",
            e(ab::sonderausgaben_pauschbetrag(&p, married))?,
        );
    }
    if want("sparer_pauschbetrag") {
        let k = if married {
            "sparer_pauschbetrag_zusammen"
        } else {
            "sparer_pauschbetrag"
        };
        put("sparer_pauschbetrag", e(p.d("kapital", k))?);
    }
    // Entfernungspauschale: the distance to the first place, the Sammelpunkt, the nearest access of
    // the area or the airport; on days with one way only half the days go into Zeile 29 (H 9.10
    // LStH "bei einfacher Fahrt", Anleitung Anlage N Zeile 29).
    let km = [
        "entfernung_km",
        "entfernung_naechster_zugang_km",
        "entfernung_wohnung_betrieb_km",
        "entfernung_flughafen_km",
    ]
    .iter()
    .find_map(|k| g[*k].as_i64());
    let kraftwagen = !has("verkehrsmittel") || s(&g["verkehrsmittel"]) == "eigener Pkw";
    let epf = |km, tage| e(ab::entfernungspauschale(&p, km, tage, kraftwagen));
    let mut ep = match km {
        Some(km) if has("tage_hin_und_zurueck") => {
            Some(epf(km, i("tage_hin_und_zurueck"))? + epf(km, i("tage_nur_ein_weg"))? / Decimal::TWO)
        }
        Some(km) => [
            "tage_erste_taetigkeitsstaette",
            "tage",
            "tage_mit_arbeit_zu_hause_und_im_betrieb",
            "unterrichtstage_mit_vorbereitung_zu_hause",
        ]
        .iter()
        .find_map(|k| g[*k].as_i64())
        .map(|t| epf(km, t))
        .transpose()?,
        None => None,
    };
    // No Sammelpunkt by the map's rule: the trips are Reisekosten, no Entfernungspauschale.
    if plan.facts.iter().any(|f| f.code == "collection_point" && !f.value) {
        ep = Some(Decimal::ZERO);
    }
    if let (Some(x), true) = (ep, want("entfernungspauschale")) {
        put("entfernungspauschale", x);
    }
    if want("werbungskosten_angesetzt") {
        let nach = ep.unwrap_or_default() + pd(&g["weitere_werbungskosten"]);
        put(
            "werbungskosten_angesetzt",
            e(ab::werbungskosten_n(&p, OHNE_GRENZE, nach, Decimal::ZERO))?,
        );
    }
    // The Hochschule as erste Tätigkeitsstätte (§ 9 Abs. 4 Satz 8 EStG): the Entfernungspauschale.
    if has("entfernung_hochschule_km") && want("fahrtkosten") {
        let x = ab::entfernungspauschale(&p, i("entfernung_hochschule_km"), i("tage_an_der_hochschule"), true);
        put("fahrtkosten", e(x)?);
    }
    // Familienheimfahrten: the Entfernungspauschale per trip (§ 9 Abs. 1 Satz 3 Nr. 5 Satz 6 EStG).
    if want("familienheimfahrten") {
        let x = ab::entfernungspauschale(&p, i("entfernung_heimfahrt_km"), i("familienheimfahrten"), true);
        put("familienheimfahrten", e(x)?);
    }
    // Tagespauschale: days mostly at home; without another workplace also the days at the Betrieb
    // or school (§ 4 Abs. 5 Satz 1 Nr. 6c Satz 2 EStG).
    let tp_tage = if has("tage_homeoffice") {
        Some(i("tage_homeoffice"))
    } else if has("tage_mit_arbeit_zu_hause_und_im_betrieb") {
        Some(i("tage_mit_arbeit_zu_hause_und_im_betrieb"))
    } else if has("unterrichtstage_mit_vorbereitung_zu_hause") {
        Some(i("unterrichtstage_mit_vorbereitung_zu_hause") + i("ferientage_mit_arbeit_zu_hause"))
    } else {
        None
    };
    let tp = tp_tage
        .map(|t| ab::tagespauschale(&p, t))
        .transpose()
        .map_err(|f| f.to_string())?;
    if let (Some(x), true) = (tp, want("tagespauschale")) {
        put("tagespauschale", x);
    }
    if want("werbungskosten") && (has("tage_homeoffice") || has("entfernung_km")) {
        let nach = ep.unwrap_or_default() + tp.unwrap_or_default();
        let wk = e(ab::werbungskosten_n(&p, OHNE_GRENZE, nach, Decimal::ZERO))?;
        put("werbungskosten", wk);
        if want("ueber_pauschbetrag") {
            put("ueber_pauschbetrag", wk - e(p.d("arbeitnehmer", "pauschbetrag"))?);
        }
    }
    if s(&g["beschaeftigung"]) == "Rentner" {
        let beginn: i32 = s(&g["rentenbeginn"])[..4].parse().map_err(|_| "rentenbeginn")?;
        put("besteuerungsanteil_prozent", e(an::besteuerungsanteil(&p, beginn))?);
        put(
            "werbungskosten_pauschbetrag",
            e(an::renten_pauschbetrag(&p, OHNE_GRENZE, Decimal::ZERO))?,
        );
    }
    // § 10 Abs. 4 Satz 1, 2 EStG: with wages (employer share) or Beihilfe 1.900, else 2.800 Euro.
    if want("hoechstbetrag_sonstige_vorsorge") {
        let lohn = s(&g["beschaeftigung"]) == "Arbeitnehmer";
        let zuschuss = g["beihilfeanspruch"]
            .as_bool()
            .or(g["zuschuss_oder_beihilfe"].as_bool());
        match ab::vorsorge_hoechstbetrag_fuer(&p, lohn, zuschuss, Decimal::ZERO, Decimal::ZERO)
            .map_err(|f| f.to_string())?
        {
            Ok(x) => put("hoechstbetrag_sonstige_vorsorge", x),
            Err(o) => return Err(format!("hoechstbetrag_sonstige_vorsorge: engine asks {}", o.code)),
        }
    }
    let kind = &g["kind"];
    if want("kindergeld_jahr") {
        let monate = kind["kindergeld_monate"].as_i64().unwrap_or(12);
        let n = Decimal::from(if married { 2 } else { 1 });
        let kfb = e(p.d("kinder", "kinderfreibetrag"))? * n * Decimal::from(monate) / Decimal::from(12);
        put("kindergeld_jahr", e(ab::kindergeld(&p, monate))?);
        put("kinderfreibetrag", kfb);
        put("bea_freibetrag", e(ab::freibetraege_kind(&p, monate, married))? - kfb);
    }
    let betreuung = &g["betreuung"];
    if !betreuung["kosten"].is_null() && want("abziehbar") {
        let x = ab::kinderbetreuung(&p, pd(&betreuung["kosten"]), s(&betreuung["zahlung"]) != "bar");
        put("abziehbar", e(x)?);
    }
    // § 24b Abs. 4 EStG: the months before the month in which another adult joins the household.
    if want("entlastungsbetrag") {
        let ab_monat: i64 = s(&g["andere_volljaehrige_person_im_haushalt_ab"])
            .get(5..7)
            .and_then(|m| m.parse().ok())
            .unwrap_or(13);
        let x = ab::entlastungsbetrag(&p, i("kinder") as usize, ab_monat - 1);
        put("entlastungsbetrag", e(x)?);
    }
    if has("handwerker_arbeitskosten") && want("steuerermaessigung") {
        let u = s(&g["zahlung"]) != "bar";
        let x = ab::haushaltsnahe(&p, Decimal::ZERO, Decimal::ZERO, pd(&g["handwerker_arbeitskosten"]), u)
            .map_err(|f| f.to_string())?;
        put("steuerermaessigung", x.handwerker);
    }
    if want("kirchensteuer_sonderausgabe") {
        let h = super::einfacher_haushalt(
            2025,
            vec![Person {
                kirchensteuerpflichtig: true,
                kirchensteuer_gezahlt: pd(&g["kirchensteuer_gezahlt"]),
                kirchensteuer_erstattet: pd(&g["kirchensteuer_erstattet"]),
                ..Default::default()
            }],
        );
        let erg = veranlagen(&p, &h).map_err(|f| f.to_string())?;
        let r = erg.gewaehlte().ok_or("kirchensteuer_sonderausgabe: no computation")?;
        put("kirchensteuer_sonderausgabe", r.sonderausgaben.kirchensteuer);
    }
    // Arbeitszimmer as Mittelpunkt, Jahrespauschale (§ 4 Abs. 5 Satz 1 Nr. 6b Satz 4 EStG).
    if want("arbeitszimmer") && s(&g["wahl"]) == "Jahrespauschale" {
        let h = ba::HomeOffice {
            year: 2025,
            room: ba::Room::Arbeitszimmer,
            center: ba::Center::Yes,
            choice: Some(ba::HomeOfficeChoice::Jahrespauschale),
            ..Default::default()
        };
        let r = ba::home_office(&pb, &h).map_err(|x| format!("{x:?}"))?;
        put("arbeitszimmer", r.room_deductible.unwrap_or_default());
    }
    // Werbegeschenke: § 4 Abs. 5 Satz 1 Nr. 1 EStG applies through § 9 Abs. 5 Satz 1 EStG; § 4
    // Abs. 7 (separate recording) is not among the provisions applied.
    if want("geschenk_abziehbar") {
        let x = &g["geschenk_an_kunde"];
        let gift = ba::Gift {
            recipient: s(&x["empfaenger"]).into(),
            amount: pd(&x["wert"]),
            separately_booked: true,
            scatter_items: false,
        };
        put(
            "geschenk_abziehbar",
            ba::gifts(&pb, &[gift]).map_err(|f| f.to_string())?.deductible,
        );
    }
    // Verpflegungspauschalen (§ 9 Abs. 4a Satz 3 EStG) of day trips over 8 hours and of trips with
    // nights, before any Kürzung for meals provided.
    let eintaegig = ["eintaegige_touren_mehr_als_8_stunden", "eintaegig_mehr_als_8_stunden"]
        .iter()
        .find_map(|k| g[*k].as_i64());
    let mehrtaegig = if g["mehrtaegige_touren"].is_object() {
        &g["mehrtaegige_touren"]
    } else {
        &g["mehrtaegig"]
    };
    if let Some(n) = eintaegig {
        let tag = chrono::NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        let mut reisen = vec![];
        let mut d = tag;
        for _ in 0..n {
            reisen.push((d, 0));
            d = d.succ_opt().unwrap();
        }
        let naechte = mehrtaegig["naechte_je_reise"].as_i64().unwrap_or(0);
        for _ in 0..mehrtaegig["reisen"].as_i64().unwrap_or(0) {
            reisen.push((d, naechte));
            d = d + chrono::Days::new(naechte as u64 + 1);
        }
        let mut summe = Decimal::ZERO;
        for (d, n) in reisen {
            let t = ba::BusinessTrip {
                departure: d.and_hms_opt(7, 0, 0).unwrap(),
                return_at: (d + chrono::Days::new(n as u64))
                    .and_hms_opt(if n == 0 { 17 } else { 12 }, 0, 0)
                    .unwrap(),
                overnight: n > 0,
                abroad: false,
                activity_since: None,
            };
            let tage = ba::per_diem(&pb, &t)
                .map_err(|f| f.to_string())?
                .map_err(|o| o.code.to_string())?;
            summe += tage.iter().map(|x| x.amount).sum::<Decimal>();
        }
        if want("verpflegung_vor_kuerzung") {
            put("verpflegung_vor_kuerzung", summe);
        } else if !has("fruehstueck_gestellt") {
            put("verpflegung", summe);
        }
    }
    Ok(ist)
}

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
    let plan = plan(&super::parameter(2025), &situation(&c["gegeben"]), false).map_err(|e| e.to_string())?;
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
    let ist = betraege(c, &plan)?;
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
            _ if AUSSERHALB.contains(&k.as_str()) => match (ist.get(k), ohne_regel(id, k)) {
                (Some(v), None) if !super::gleich(soll, v) => diff.push(format!("{k}: expected {soll}, engine {v}")),
                (Some(_), None) | (None, Some(_)) => {}
                (Some(_), Some(t)) => diff.push(format!("{k}: the engine computes it, OHNE_REGEL lists it ({t})")),
                (None, None) => diff.push(format!("{k}: no engine rule mapped and not in OHNE_REGEL")),
            },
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

/// The amounts of the file: (keys, cases, compared with the engine, without an engine rule).
pub fn betraege_stand(faelle: &[(String, Value)]) -> (usize, usize, usize, usize) {
    let (mut keys, mut cases, mut verglichen) = (0, 0, 0);
    for (_, c) in faelle.iter().filter(|(d, _)| d == "interview") {
        let ks: Vec<&String> = c["erwartet"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k)
            .filter(|k| AUSSERHALB.contains(&k.as_str()))
            .collect();
        let ist = plan(&super::parameter(2025), &situation(&c["gegeben"]), false)
            .ok()
            .and_then(|pl| betraege(c, &pl).ok())
            .unwrap_or_default();
        keys += ks.len();
        cases += usize::from(!ks.is_empty());
        verglichen += ks.iter().filter(|k| ist.contains_key(k.as_str())).count();
    }
    (keys, cases, verglichen, keys - verglichen)
}
