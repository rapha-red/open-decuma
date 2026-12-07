//! The data set of the Einkommensteuererklärung (ElsterErklaerung, Datenart ESt, form E10) from its
//! released Meldungsstand (ADR 0055). Element names, formats and order are those of the official
//! Jahresdokumentation E10 and schema E10 of the form year, shipped with the official library (its
//! release: scripts/orakel/eric-pruefen.py). A released value without a field here is refused, never
//! left out; so is a value its field cannot take as released (cents in a field of whole euros).
//! Golden files: tests/fixtures/elster/est-2025-*.xml.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_ports::eric::{DataSet, Mode};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::elster::{envelope, esc};

/// The one form year this version writes.
pub const FORM_YEAR: &str = "2025";

/// Every element this writer fills, in the order of the schema E10-2025.xsd.
const ORDER: &[&str] = &[
    "ESt1A/Art_Erkl/E0100001",
    "ESt1A/Allg/A/E0100401",
    "ESt1A/Allg/A/E0100201",
    "ESt1A/Allg/A/E0100301",
    "ESt1A/Allg/A/E0100402",
    "ESt1A/Allg/A/E0101104",
    "ESt1A/Allg/A/E0100601",
    "ESt1A/Allg/A/E0100602",
    "ESt1A/Allg/A/E0100701",
    "ESt1A/Allg/Vlg_Art/E0101201",
    "ESt1A/Allg/Vlg_Art/E0102602",
    "ESt1A/Allg/B/E0101001",
    "ESt1A/Allg/B/E0100901",
    "ESt1A/Allg/B/E0100801",
    "ESt1A/Allg/B/E0101002",
    "ESt1A/Allg/BV/E0102102",
    "ESt1A/Allg/BV/Kto_Inh/E0101601",
    "ESt1A/Allg/BV/Kto_Inh/E0102402",
    "AgB/And_Aufw/Krankh/Sum/E0161304",
    "HA_35a/St_Erm/Minijobs/Einz/E0104206",
    "HA_35a/St_Erm/Minijobs/Einz/E0104108",
    "HA_35a/St_Erm/Minijobs/Sum/E0104109",
    "HA_35a/St_Erm/Hhn_BV_DL/Einz/E0107206",
    "HA_35a/St_Erm/Hhn_BV_DL/Einz/E0107207",
    "HA_35a/St_Erm/Hhn_BV_DL/Sum/E0107208",
    "HA_35a/St_Erm/Handw_L/Einz/E0111217",
    "HA_35a/St_Erm/Handw_L/Einz/E0111214",
    "HA_35a/St_Erm/Handw_L/Sum/E0111215",
    "Sonst/EVEG/E0109504",
    "G/Gew/Einz_U/Betr_1_2/E0800301",
    "G/Gew/Einz_U/Betr_1_2/E0800302",
    "G/Gew/Einz_U/Weit_Betr/Sum/E0800402",
    "G/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801607",
    "G/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801608",
    "G/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801606",
    "G/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Zu_zah_GSt_VZ/E0801705",
    "G/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Zu_zah_GSt_VZ/E0801704",
    "S/Gewinn/Freiber_T/E0803101",
    "S/Gewinn/Freiber_T/E0803202",
    "N/ArbL/LStB_1_5_Einz/E0200204",
    "N/ArbL/LStB_1_5_Einz/E0200304",
    "N/ArbL/LStB_1_5_Einz/E0200404",
    "N/ArbL/LStB_1_5_Einz/E0200504",
    "N/ArbL/LStB_1_5_Sum/E0200002",
    "N/ArbL/LStB_1_5_Sum/E0200201",
    "N/ArbL/LStB_1_5_Sum/E0200301",
    "N/ArbL/LStB_1_5_Sum/E0200401",
    "N/ArbL/LStB_1_5_Sum/E0200501",
    "N/Wk/EP/Erste_Taetig/E0203003",
    "N/Wk/EP/Erste_Taetig/E0203501",
    "N/Wk/EP/Erste_Taetig/E0203503",
    "N/Wk/EP/Erste_Taetig/E0203504",
    "N/Wk/Berufsverb/Einz/E0204001",
    "N/Wk/Berufsverb/Einz/E0204003",
    "N/Wk/Berufsverb/Sum/E0204002",
    "N/Wk/Arbeitsmittel/Einz/E0204401",
    "N/Wk/Arbeitsmittel/Einz/E0204402",
    "N/Wk/Arbeitsmittel/Sum/E0204403",
    "N/Wk/Homeoffice/E0204507",
    "N/Wk/Fortb/Einz/E0204804",
    "N/Wk/Fortb/Einz/E0204808",
    "N/Wk/Fortb/Sum/E0204812",
    "N/Wk/Weitere_Wk/Sonst/E0205405",
    "N/Wk/Weitere_Wk/Sonst/E0205406",
    "N/Wk/Weitere_Wk/Sum/E0204803",
    "R/Leibr_gesetzl/Einz/E1800301",
    "R/Leibr_gesetzl/Einz/E1800606",
    "R/Leibr_gesetzl/Einz/E1800501",
    "R/Leibr_priv/Einz/E1801601",
    "R/Leibr_priv/Einz/E1801701",
    "VOR/Beitr_g_KV_PV_Inl/And_Pers/E2001805",
    "VOR/Beitr_g_KV_PV_Inl/And_Pers/E2002105",
    "Vorsatz/Unterfallart",
    "Vorsatz/Vorgang",
    "Vorsatz/StNr",
    "Vorsatz/ID",
    "Vorsatz/IDEhefrau",
    "Vorsatz/Zeitraum",
    "Vorsatz/AbsName",
    "Vorsatz/AbsStr",
    "Vorsatz/AbsPlz",
    "Vorsatz/AbsOrt",
    "Vorsatz/Copyright",
    "Vorsatz/OrdNrArt",
    "Vorsatz/Rueckuebermittlung/Bescheid",
];

#[derive(Clone, Copy)]
enum F {
    /// GeldBetragOhneCent: whole euros.
    Euro,
    /// A whole number above zero (days, km).
    Count,
    Date,
    Text,
    /// Ja (1).
    One,
}

/// Where a released value goes: `{P}` is the Person, `{O}` the object (Rente, Mietobjekt), `{I}` the
/// running number of an item under its sum.
enum Ziel {
    Feld(&'static str, F),
    /// One item with its name and the sum of its lines; the rules of the form refuse a sum without items.
    Posten {
        text: &'static str,
        label: &'static str,
        amount: &'static str,
        sum: &'static str,
    },
}

/// The field of a released value by its key (decuma-einkommensteuer formular: `<Anlage>[.<Person>][.<Objekt>].<Zeile>`).
fn ziel(anlage: &str, rest: &str) -> Option<Ziel> {
    use F::*;
    use Ziel::*;
    Some(match (anlage, rest) {
        ("n", "wege.tage") => Feld("N{P}/Wk/EP/Erste_Taetig/E0203503", Count),
        ("n", "wege.km") => Feld("N{P}/Wk/EP/Erste_Taetig/E0203504", Count),
        ("n", "z58") => Feld("N{P}/Wk/Homeoffice/E0204507", Count),
        ("n", "arbeitsmittel") => Posten {
            text: "N{P}/Wk/Arbeitsmittel/Einz{I}/E0204401",
            label: "Arbeitsmittel",
            amount: "N{P}/Wk/Arbeitsmittel/Einz{I}/E0204402",
            sum: "N{P}/Wk/Arbeitsmittel/Sum/E0204403",
        },
        ("n", "union_dues") => Posten {
            text: "N{P}/Wk/Berufsverb/Einz{I}/E0204001",
            label: "Gewerkschaftsbeiträge",
            amount: "N{P}/Wk/Berufsverb/Einz{I}/E0204003",
            sum: "N{P}/Wk/Berufsverb/Sum/E0204002",
        },
        ("n", "z60") => Posten {
            text: "N{P}/Wk/Fortb/Einz{I}/E0204804",
            label: "Fortbildungskosten",
            amount: "N{P}/Wk/Fortb/Einz{I}/E0204808",
            sum: "N{P}/Wk/Fortb/Sum/E0204812",
        },
        ("n", "kontofuehrung") => Posten {
            text: "N{P}/Wk/Weitere_Wk/Sonst{I}/E0205405",
            label: "Kontoführungsgebühren",
            amount: "N{P}/Wk/Weitere_Wk/Sonst{I}/E0205406",
            sum: "N{P}/Wk/Weitere_Wk/Sum/E0204803",
        },
        ("n", "weitere") => Posten {
            text: "N{P}/Wk/Weitere_Wk/Sonst{I}/E0205405",
            label: "Weitere Werbungskosten",
            amount: "N{P}/Wk/Weitere_Wk/Sonst{I}/E0205406",
            sum: "N{P}/Wk/Weitere_Wk/Sum/E0204803",
        },
        ("vorsorge", "z16") => Feld("VOR/Beitr_g_KV_PV_Inl{P}/And_Pers/E2001805", Euro),
        ("vorsorge", "z18") => Feld("VOR/Beitr_g_KV_PV_Inl{P}/And_Pers/E2002105", Euro),
        ("r", "z4") => Feld("R{P}/Leibr_gesetzl/Einz{O}/E1800301", Euro),
        ("r", "z5") => Feld("R{P}/Leibr_gesetzl/Einz{O}/E1800606", Euro),
        ("r", "z6") => Feld("R{P}/Leibr_gesetzl/Einz{O}/E1800501", Date),
        ("r", "z13") => Feld("R{P}/Leibr_priv/Einz{O}/E1801601", Euro),
        ("r", "z14") => Feld("R{P}/Leibr_priv/Einz{O}/E1801701", Date),
        ("s", "z4") => Feld("S{P}/Gewinn/Freiber_T/E0803101", Text),
        ("s", "z6") => Feld("S{P}/Gewinn/Freiber_T/E0803202", Euro),
        ("g", "z4") => Feld("G{P}/Gew/Einz_U/Betr_1_2/E0800301", Text),
        ("g", "z6") => Feld("G{P}/Gew/Einz_U/Betr_1_2/E0800302", Euro),
        ("g", "z10") => Feld("G{P}/Gew/Einz_U/Weit_Betr/Sum/E0800402", Euro),
        ("g", "z51.gewerbeertrag") => Feld("G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801607", Euro),
        ("g", "z51.freibetrag") => Feld("G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801608", Euro),
        ("g", "z51.messbetrag") => Feld("G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801606", Euro),
        ("g", "z52.hebesatz") => Feld("G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Zu_zah_GSt_VZ/E0801705", Count),
        ("g", "z52.gewerbesteuer") => Feld("G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Zu_zah_GSt_VZ/E0801704", Euro),
        ("agb", "krankheitskosten") => Feld("AgB/And_Aufw/Krankh/Sum/E0161304", Euro),
        ("haushaltsnahe", "minijob") => Posten {
            text: "HA_35a/St_Erm/Minijobs/Einz{I}/E0104206",
            label: "Haushaltshilfe",
            amount: "HA_35a/St_Erm/Minijobs/Einz{I}/E0104108",
            sum: "HA_35a/St_Erm/Minijobs/Sum/E0104109",
        },
        ("haushaltsnahe", "dienstleistungen") => Posten {
            text: "HA_35a/St_Erm/Hhn_BV_DL/Einz{I}/E0107206",
            label: "Haushaltsnahe Dienstleistungen",
            amount: "HA_35a/St_Erm/Hhn_BV_DL/Einz{I}/E0107207",
            sum: "HA_35a/St_Erm/Hhn_BV_DL/Sum/E0107208",
        },
        ("haushaltsnahe", "handwerker") => Posten {
            text: "HA_35a/St_Erm/Handw_L/Einz{I}/E0111217",
            label: "Handwerkerleistungen",
            amount: "HA_35a/St_Erm/Handw_L/Einz{I}/E0111214",
            sum: "HA_35a/St_Erm/Handw_L/Sum/E0111215",
        },
        ("sonstiges", "z21") => Feld("Sonst/EVEG/E0109504", One),
        _ => return None,
    })
}

fn text<'a>(d: &'a Value, key: &str) -> &'a str {
    d[key].as_str().unwrap_or_default().trim()
}

/// A text of the master data: refused when missing or with a character ELSTER does not take.
fn txt<'a>(d: &'a Value, key: &str, what: &str) -> Result<&'a str, String> {
    let t = text(d, key);
    if t.is_empty() {
        return Err(format!("{what} is missing"));
    }
    if let Some(c) = t.chars().find(|c| !decuma_mandant::elster_name::allowed(*c)) {
        return Err(format!("{what} has the character „{c}“, which ELSTER does not accept"));
    }
    Ok(t)
}

fn datum(v: &str, what: &str) -> Result<String, String> {
    let d: NaiveDate = v.parse().map_err(|_| format!("{what} is no date"))?;
    Ok(d.format("%d.%m.%Y").to_string())
}

fn zahl(v: &str, what: &str) -> Result<Decimal, String> {
    v.trim().parse().map_err(|_| format!("{what} is no amount"))
}

/// GeldBetragOhneCent. Rounding to whole euros is not settled for these fields: a value with cents is refused.
fn euro(d: Decimal, what: &str) -> Result<String, String> {
    if !d.fract().is_zero() {
        return Err(format!("{what}: {d} has cents, the field takes whole euros"));
    }
    Ok(d.trunc().normalize().to_string())
}

/// GeldBetragMitCent: two places after a comma.
fn cent(d: Decimal, what: &str) -> Result<String, String> {
    if d.round_dp(2) != d {
        return Err(format!("{what}: {d} has more than two decimal places"));
    }
    Ok(format!("{:.2}", d).replace('.', ","))
}

fn format(f: F, v: &str, what: &str) -> Result<String, String> {
    match f {
        F::Euro => euro(zahl(v, what)?, what),
        F::Count => match v.trim().parse::<u32>() {
            Ok(n) if n > 0 => Ok(n.to_string()),
            _ => Err(format!("{what}: {v} is no whole number above zero")),
        },
        F::Date => datum(v, what),
        F::Text => {
            let t = v.trim();
            match t.chars().find(|c| !decuma_mandant::elster_name::allowed(*c)) {
                _ if t.is_empty() => Err(format!("{what} is empty")),
                Some(c) => Err(format!("{what} has the character „{c}“, which ELSTER does not accept")),
                None => Ok(t.to_string()),
            }
        }
        F::One => Ok("1".into()),
    }
}

/// `n.a.z5` into Anlage, Person, Objekt and the rest.
fn teile(k: &str) -> (&str, Option<&str>, Option<&str>, String) {
    let mut s: Vec<&str> = k.split('.').collect();
    let anlage = s.remove(0);
    let person = (s.len() > 1 && matches!(s[0], "a" | "b")).then(|| s.remove(0));
    let objekt = (s.len() > 1 && s[0].bytes().all(|b| b.is_ascii_digit())).then(|| s.remove(0));
    (anlage, person, objekt, s.join("."))
}

#[derive(Default)]
struct Satz {
    leaves: BTreeMap<String, String>,
    sums: BTreeMap<String, Decimal>,
    items: BTreeMap<String, u32>,
}

impl Satz {
    fn put(&mut self, path: impl Into<String>, v: impl Into<String>) {
        self.leaves.insert(path.into(), v.into());
    }
}

/// Position of the subtree `prefix` in the schema order.
fn stelle(prefix: &str) -> Result<usize, String> {
    ORDER
        .iter()
        .position(|p| *p == prefix || p.strip_prefix(prefix).is_some_and(|r| r.starts_with('/')))
        .ok_or_else(|| format!("{prefix} has no place in the data set"))
}

type Seg = (String, Option<String>);
/// Per level: place in the schema, number and name of the instance.
type Stelle = Vec<(usize, u32, String)>;

fn segmente(path: &str) -> Vec<Seg> {
    path.split('/')
        .map(|s| match s.split_once('[') {
            Some((n, i)) => (n.to_string(), Some(i.trim_end_matches(']').to_string())),
            None => (s.to_string(), None),
        })
        .collect()
}

/// The elements in schema order, nested; a Person context starts with its `Person`.
fn xml(leaves: &BTreeMap<String, String>) -> Result<String, String> {
    let mut l: Vec<(Stelle, Vec<Seg>, &String)> = vec![];
    for (p, v) in leaves {
        let s = segmente(p);
        let mut key = vec![];
        let mut namen = String::new();
        for (n, i) in &s {
            if !namen.is_empty() {
                namen.push('/');
            }
            namen.push_str(n);
            let i = i.clone().unwrap_or_default();
            key.push((stelle(&namen)?, i.parse().unwrap_or(0), i));
        }
        l.push((key, s, v));
    }
    l.sort();
    let mut out = String::new();
    let mut offen: Vec<Seg> = vec![];
    for (_, s, v) in l {
        let ctx = &s[..s.len() - 1];
        let gleich = offen.iter().zip(ctx).take_while(|(a, b)| a == b).count();
        for (n, _) in offen.drain(gleich..).rev() {
            out.push_str(&format!("</{n}>"));
        }
        for seg in &ctx[gleich..] {
            out.push_str(&format!("<{}>", seg.0));
            if let Some(p) = seg.1.as_deref().filter(|p| p.starts_with("Person")) {
                out.push_str(&format!("<Person>{p}</Person>"));
            }
            offen.push(seg.clone());
        }
        let n = &s[s.len() - 1].0;
        out.push_str(&format!("<{n}>{}</{n}>", esc(v)));
    }
    for (n, _) in offen.into_iter().rev() {
        out.push_str(&format!("</{n}>"));
    }
    Ok(out)
}

const PERSON: [&str; 2] = ["[PersonA]", "[PersonB]"];

/// Steuerklasse I to V of the Lohnsteuerbescheinigungen of one Person (lines 4 to 8 of Anlage N).
fn lohn(s: &mut Satz, p: &Value, pp: &str, z5: &str) -> Result<(), String> {
    let l = p["wage_statements"]
        .as_array()
        .filter(|l| !l.is_empty())
        .ok_or("the Lohnsteuerbescheinigung is missing")?;
    let mut klasse = None;
    let mut sum = [Decimal::ZERO; 3];
    for (i, b) in l.iter().enumerate() {
        let k = match text(b, "tax_class") {
            "I" => "1",
            "II" => "2",
            "III" => "3",
            "IV" => "4",
            "V" => "5",
            "" => return Err("the Steuerklasse of the Lohnsteuerbescheinigung is missing".into()),
            k => return Err(format!("Steuerklasse {k} has no field in the data set of this version")),
        };
        if b["factor"].as_bool() == Some(true) {
            return Err("Steuerklasse IV with Faktor has no field in the data set of this version".into());
        }
        if klasse.is_some_and(|x| x != k) {
            return Err(
                "Lohnsteuerbescheinigungen with different Steuerklassen have no field in the data set of this version"
                    .into(),
            );
        }
        klasse = Some(k);
        let e = format!("N{pp}/ArbL/LStB_1_5_Einz[{}]", i + 1);
        let g = zahl(text(b, "gross"), "Bruttoarbeitslohn")?;
        s.put(format!("{e}/E0200204"), cent(g, "Bruttoarbeitslohn")?);
        for (j, (key, code, what)) in [
            ("wage_tax", "E0200304", "Lohnsteuer"),
            ("soli", "E0200404", "Solidaritätszuschlag"),
            ("church_tax", "E0200504", "Kirchensteuer"),
        ]
        .into_iter()
        .enumerate()
        {
            let x = match text(b, key) {
                "" => Decimal::ZERO,
                t => zahl(t, what)?,
            };
            sum[j] += x;
            if j == 0 || !x.is_zero() {
                s.put(format!("{e}/{code}"), cent(x, what)?);
            }
        }
    }
    let e = format!("N{pp}/ArbL/LStB_1_5_Sum");
    s.put(format!("{e}/E0200002"), klasse.unwrap_or_default());
    s.put(
        format!("{e}/E0200201"),
        euro(zahl(z5, "Bruttoarbeitslohn")?, "Bruttoarbeitslohn")?,
    );
    for (j, code) in ["E0200301", "E0200401", "E0200501"].into_iter().enumerate() {
        if j == 0 || !sum[j].is_zero() {
            s.put(format!("{e}/{code}"), cent(sum[j], "Lohnsteuerbescheinigung")?);
        }
    }
    Ok(())
}

fn idnr(p: &Value) -> Result<&str, String> {
    let i = text(p, "id_number");
    if i.len() != 11 || !i.bytes().all(|b| b.is_ascii_digit()) {
        return Err("the Identifikationsnummer is missing or has not eleven digits".into());
    }
    Ok(i)
}

/// The Einkommensteuererklärung from its released Meldungsstand: the values of the forms (`werte`)
/// and who declares (`declarant`), for the Personen of the Meldung (`personen`, Person A first).
pub fn est(stand: &Value, mode: Mode) -> Result<DataSet, String> {
    let jahr = text(stand, "zeitraum");
    if jahr != FORM_YEAR {
        return Err(format!("no data set of the form year {jahr} yet"));
    }
    let werte: BTreeMap<String, String> = serde_json::from_value(stand["werte"].clone()).map_err(|e| e.to_string())?;
    let d = &stand["declarant"];
    let keys: Vec<&str> = stand["personen"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let persons = d["persons"].as_array().cloned().unwrap_or_default();
    if persons.len() != keys.len() || persons.iter().zip(&keys).any(|(p, k)| text(p, "key") != *k) {
        return Err("the declarant does not hold the Personen of the Meldung".into());
    }
    let art = werte.get("est1a.z19").map(String::as_str).unwrap_or_default();
    let zv = match (art, keys.len()) {
        ("Zusammenveranlagung", 2) => true,
        ("Einzelveranlagung von Ehegatten" | "Einzelveranlagung", 1) => false,
        _ => {
            return Err(format!(
                "the Veranlagungsart {art} does not fit the Personen of the Meldung"
            ));
        }
    };
    let person = |k: &str| keys.iter().position(|x| *x == k);
    let mut s = Satz::default();
    for (k, v) in &werte {
        if k == "est1a.z19" {
            continue;
        }
        let (anlage, p, o, rest) = teile(k);
        let i = match p {
            Some(p) => Some(person(p).ok_or(format!("{k}: the Person is not part of this Erklärung"))?),
            None => None,
        };
        if (anlage, rest.as_str()) == ("n", "z5") {
            let i = i.ok_or(format!("{k} has no Person"))?;
            lohn(&mut s, &persons[i], PERSON[i], v)?;
            continue;
        }
        let z = ziel(anlage, &rest).ok_or_else(|| format!("{k} has no field in the data set of this version"))?;
        let fill = |t: &str, n: u32| -> Result<String, String> {
            if t.contains("{P}") && i.is_none() || t.contains("{O}") && o.is_none() {
                return Err(format!("{k} lacks its Person or object"));
            }
            Ok(t.replace("{P}", i.map_or("", |i| PERSON[i]))
                .replace("{O}", &format!("[{}]", o.unwrap_or_default()))
                .replace("{I}", &format!("[{n}]")))
        };
        match z {
            Ziel::Feld(t, f) => {
                let path = fill(t, 0)?;
                if rest == "wege.tage" {
                    let w = txt(
                        &persons[i.unwrap_or_default()],
                        "workplace",
                        "the address of the erste Tätigkeitsstätte",
                    )?;
                    let ep = path.rsplit_once('/').map(|x| x.0).unwrap_or_default();
                    s.put(format!("{ep}/E0203003"), "1");
                    s.put(format!("{ep}/E0203501"), w);
                }
                s.put(path, format(f, v, k)?);
            }
            Ziel::Posten {
                text: t,
                label,
                amount,
                sum,
            } => {
                let sum = fill(sum, 0)?;
                let n = s.items.entry(sum.clone()).or_default();
                *n += 1;
                let n = *n;
                let b = zahl(v, k)?;
                euro(b, k)?;
                s.put(fill(t, n)?, label);
                s.put(fill(amount, n)?, euro(b, k)?);
                *s.sums.entry(sum).or_default() += b;
            }
        }
    }
    for (p, b) in std::mem::take(&mut s.sums) {
        s.put(p, euro(b, "sum")?);
    }

    let a = &persons[0];
    let street = txt(d, "street", "the street")?;
    let city = txt(d, "city", "the city")?;
    let plz = text(d, "postal_code");
    if plz.len() != 5 || !plz.bytes().all(|b| b.is_ascii_digit()) {
        return Err("the postcode is missing or has not five digits".into());
    }
    let stnr = text(d, "steuernummer");
    if stnr.len() != 13 || !stnr.bytes().all(|b| b.is_ascii_digit()) {
        return Err("the Steuernummer has no 13-digit form yet (Land or number of the Finanzamt)".into());
    }
    let fa = text(&d["recipient"], "number");
    if fa.len() != 4 || !stnr.starts_with(fa) {
        return Err("the Finanzamt of the Steuernummer is not known".into());
    }
    let religion = |p: &Value| -> Result<String, String> {
        let r = text(p, "religion");
        if r.len() != 2 || !r.bytes().all(|b| b.is_ascii_digit()) {
            return Err("the religion (key of ELSTER) is missing".into());
        }
        Ok(r.to_string())
    };
    s.put("ESt1A/Art_Erkl/E0100001", "X");
    s.put(
        "ESt1A/Allg/A/E0100401",
        datum(text(a, "birth_date"), "the date of birth")?,
    );
    s.put("ESt1A/Allg/A/E0100201", txt(a, "last_name", "the name")?);
    s.put("ESt1A/Allg/A/E0100301", txt(a, "first_name", "the first name")?);
    s.put("ESt1A/Allg/A/E0100402", religion(a)?);
    s.put("ESt1A/Allg/A/E0101104", street);
    s.put("ESt1A/Allg/A/E0100601", plz);
    s.put("ESt1A/Allg/A/E0100602", city);
    if art != "Einzelveranlagung" {
        s.put(
            "ESt1A/Allg/A/E0100701",
            datum(text(d, "married_since"), "the date of the marriage")?,
        );
    }
    if zv {
        let b = &persons[1];
        s.put("ESt1A/Allg/Vlg_Art/E0101201", "X");
        s.put(
            "ESt1A/Allg/B/E0101001",
            datum(text(b, "birth_date"), "the date of birth")?,
        );
        s.put("ESt1A/Allg/B/E0100901", txt(b, "last_name", "the name")?);
        s.put("ESt1A/Allg/B/E0100801", txt(b, "first_name", "the first name")?);
        s.put("ESt1A/Allg/B/E0101002", religion(b)?);
    } else if art == "Einzelveranlagung von Ehegatten" {
        s.put("ESt1A/Allg/Vlg_Art/E0102602", "X");
    }
    let iban: String = text(d, "iban").chars().filter(|c| !c.is_whitespace()).collect();
    if !iban.starts_with("DE") || iban.len() != 22 {
        return Err("the IBAN of a German account for a refund is missing".into());
    }
    s.put("ESt1A/Allg/BV/E0102102", iban);
    match person(text(d, "account_holder")) {
        Some(0) => s.put("ESt1A/Allg/BV/Kto_Inh/E0101601", "X"),
        Some(_) => s.put("ESt1A/Allg/BV/Kto_Inh/E0102402", "X"),
        None => return Err("the holder of the account is no Person of this Erklärung".into()),
    }
    let absname = format!("{} {}", text(a, "first_name"), text(a, "last_name"));
    s.put("Vorsatz/Unterfallart", "10");
    s.put("Vorsatz/Vorgang", "01");
    s.put("Vorsatz/StNr", stnr);
    s.put("Vorsatz/ID", idnr(a)?);
    if zv {
        s.put("Vorsatz/IDEhefrau", idnr(&persons[1])?);
    }
    s.put("Vorsatz/Zeitraum", jahr);
    s.put("Vorsatz/AbsName", absname.clone());
    s.put("Vorsatz/AbsStr", street);
    s.put("Vorsatz/AbsPlz", plz);
    s.put("Vorsatz/AbsOrt", city);
    s.put("Vorsatz/Copyright", "Decuma");
    // S: by Steuernummer; a Neuaufnahme (O) is not written.
    s.put("Vorsatz/OrdNrArt", "S");
    // 2: no electronic Bescheiddaten.
    s.put("Vorsatz/Rueckuebermittlung/Bescheid", "2");
    let body = format!(
        r#"<E10 xmlns="http://finkonsens.de/elster/elstererklaerung/est/e10/v{jahr}" version="{jahr}">{}</E10>"#,
        xml(&s.leaves)?
    );
    Ok(DataSet {
        datenart: format!("ESt_{jahr}"),
        xml: envelope("ElsterErklaerung", "ESt", ("F", fa), &absname, mode, &body)?,
    })
}

/// Placeholders of the example file and the official test numbers they stand for: test Steuernummern
/// of the Testfinanzamt 9198 (ERiC Entwicklerhandbuch 6.5.1, Tabelle 6-5: the numbers ending 10045,
/// verheiratet, and 10053, ledig, both without religion), test IdNr. with a leading zero (6.5.2) and a
/// synthetic IBAN.
pub fn testnummern() -> [(&'static str, String); 5] {
    [
        ("STNR-VERHEIRATET", format!("9198{}", "011310045")),
        ("STNR-LEDIG", format!("9198{}", "011310053")),
        ("IDNR-A", format!("0{}", "1234567888")),
        ("IDNR-B", format!("0{}", "2345678223")),
        ("IBAN-MUSTER", format!("DE02{}", "120300000000202051")),
    ]
}

/// The Meldungsstände of the kb examples (tests/fixtures/elster/est-2025-staende.json: the values the
/// engine yields for each, with a synthetic declarant), with the test numbers in place.
pub fn beispiele(json: &str) -> Vec<(String, Value)> {
    let json = testnummern().iter().fold(json.to_string(), |j, (p, n)| j.replace(p, n));
    let v: BTreeMap<String, Value> = serde_json::from_str(&json).unwrap_or_default();
    v.into_iter().map(|(k, x)| (k, x["stand"].clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wurzel() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn staende() -> Vec<(String, Value)> {
        beispiele(&std::fs::read_to_string(wurzel().join("tests/fixtures/elster/est-2025-staende.json")).unwrap())
    }

    /// Every kb example the version writes, in schema order, with the Testmerker in a test case; the
    /// official library accepts each (scripts/orakel/eric-pruefen.sh, records of the case suite).
    #[test]
    fn est_golden() {
        let s = staende();
        assert_eq!(s.len(), 5);
        for (name, stand) in s {
            let d = est(&stand, Mode::Test).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(d.datenart, "ESt_2025");
            assert!(d.xml.contains("<Testmerker>700000004</Testmerker>"));
            let p = wurzel().join("tests/fixtures/elster").join(format!("{name}.xml"));
            // The golden file with the placeholders: no number of that shape in the repository.
            let xml = testnummern()
                .iter()
                .fold(format!("{}\n", d.xml), |x, (p, n)| x.replace(n, p));
            if std::env::var("UPDATE_GOLDEN").is_ok() {
                std::fs::write(&p, &xml).unwrap();
            }
            assert_eq!(std::fs::read_to_string(&p).unwrap(), xml, "{name}");
            let live = est(&stand, Mode::Live).unwrap();
            assert!(!live.xml.contains("Testmerker"));
        }
    }

    /// What the version cannot place is refused, never left out or guessed.
    #[test]
    fn est_refuses() {
        let (name, base) = staende().remove(3);
        assert_eq!(name, "est-2025-rente");
        let refused = |f: &dyn Fn(&mut Value)| {
            let mut s = base.clone();
            f(&mut s);
            est(&s, Mode::Test).unwrap_err()
        };
        for k in [
            "kind.kinderbetreuung",
            "sa.spenden",
            "vorsorge.sonstige",
            "sa.a.z4",
            "v.1.z15",
        ] {
            let e = refused(&|s| s["werte"][k] = json!("100"));
            assert!(e.contains("has no field"), "{k}: {e}");
        }
        assert!(refused(&|s| s["werte"]["r.a.1.z4"] = json!("24000.5")).contains("cents"));
        assert!(refused(&|s| s["declarant"]["iban"] = Value::Null).contains("IBAN"));
        assert!(refused(&|s| s["declarant"]["persons"][0]["religion"] = Value::Null).contains("religion"));
        assert!(refused(&|s| s["zeitraum"] = json!("2026")).contains("form year"));
        assert!(refused(&|s| s["personen"] = json!(["a", "b"])).contains("Personen"));
        let (name, zv) = staende().remove(4);
        assert_eq!(name, "est-2025-zusammen");
        let mut s = zv.clone();
        s["declarant"]["persons"][1]["workplace"] = Value::Null;
        assert!(est(&s, Mode::Test).unwrap_err().contains("erste Tätigkeitsstätte"));
        for (k, v) in [
            ("tax_class", json!("VI")),
            ("factor", json!(true)),
            ("tax_class", Value::Null),
        ] {
            let mut s = zv.clone();
            s["declarant"]["persons"][0]["wage_statements"][0][k] = v;
            assert!(est(&s, Mode::Test).unwrap_err().contains("Steuerklasse"), "{k}");
        }
    }
}
