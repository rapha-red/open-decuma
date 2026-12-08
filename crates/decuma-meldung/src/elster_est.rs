//! The data set of the Einkommensteuererklärung (ElsterErklaerung, Datenart ESt, form E10) from its
//! released Meldungsstand (ADR 0055). Element names, formats and order are those of the official
//! Jahresdokumentation E10 and schema E10 of the form year, shipped with the official library (its
//! release: scripts/orakel/eric-pruefen.py). A released value without a field here is refused, never
//! left out; so is a value its field cannot take as released (cents in a field of whole euros).
//! Golden files: tests/fixtures/elster/est-2025-*.xml.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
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
    "ESt1A/Allg/A/E0101206",
    "ESt1A/Allg/A/E0101207",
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
    "ESt1A/Allg/BV/E0102603",
    "ESt1A/Allg/BV/E0102201",
    "ESt1A/Allg/BV/Kto_Inh/E0101601",
    "ESt1A/Allg/BV/Kto_Inh/E0102402",
    "SA/KiSt/Gezahlt/Sum/E0107601",
    "SA/KiSt/Erstattet/E0107602",
    "SA/Zuw/Sp_MB/Foerd_st_beg_Zw_Inl/Sum_Best/E0108105",
    "SA/Zuw/Sp_MB/Foerd_st_beg_Zw_EU_EWR/Sum_Best/E0104702",
    "SA/Zuw/Sp_MB/Polit_P/Sum_Best/E0108701",
    "SA/Zuw/Sp_MB/Unabh_Waehl_V/Sum_Best/E0108801",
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
    "Kind/Ang_Kind/Allg/E0500406",
    "Kind/Ang_Kind/Allg/E0500107",
    "Kind/Ang_Kind/Allg/E0500701",
    "Kind/Ang_Kind/Allg/E0500706",
    "Kind/Ang_Kind/WS/Inl/E0500703",
    "Kind/K_Verh/K_Verh_A/E0500807",
    "Kind/K_Verh/K_Verh_A/E0500601",
    "Kind/K_Verh/K_Verh_B/E0500808",
    "Kind/K_Verh/K_Verh_B/E0500805",
    "Kind/K_Verh/K_Verh_and_P/Ang_Pers/E0501103",
    "Kind/K_Verh/K_Verh_and_P/Ang_Pers/E0501903",
    "Kind/K_Verh/K_Verh_and_P/Ang_Pers/E0501106",
    "Kind/KBK/Art/Einz/E0506101",
    "Kind/KBK/Art/Einz/E0506103",
    "Kind/KBK/Art/Einz/E0506104",
    "Kind/KBK/Art/Sum/E0506105",
    "Kind/KBK/Ang_HH/Gem_HH_Elt/E0504807",
    "Kind/KBK/Ang_HH/Gem_HH_Elt/E0504808",
    "Kind/KBK/Ang_HH/K_gem_HH_Elt/E0505201",
    "Kind/KBK/Ang_HH/K_gem_HH_Elt/E0505202",
    "Kind/KBK/Elt_k_ZV/Kosten/Einz/E0506606",
    "Kind/KBK/Elt_k_ZV/Kosten/Einz/E0506605",
    "Kind/KBK/Elt_k_ZV/Kosten/Sum/E0506604",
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
    "N/ArbL/LStB_6_Einz/E0200202",
    "N/ArbL/LStB_6_Einz/E0200302",
    "N/ArbL/LStB_6_Einz/E0200402",
    "N/ArbL/LStB_6_Einz/E0200502",
    "N/ArbL/LStB_6_Sum/E0200203",
    "N/ArbL/LStB_6_Sum/E0200303",
    "N/ArbL/LStB_6_Sum/E0200403",
    "N/ArbL/LStB_6_Sum/E0200503",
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
    "VOR/Weit_Sons_VorAW/A_B_LP/AL_Vers/Sum/E2001403",
    "VOR/Weit_Sons_VorAW/A_B_LP/ErwU_BU_Vers/Sum/E2001503",
    "VOR/Weit_Sons_VorAW/A_B_LP/U_HP_Ris_Vers/Sum/E2001803",
    "VOR/Weit_Sons_VorAW/A_B_LP/RV_m_WR_KapLV/Sum/E2001903",
    "VOR/Weit_Sons_VorAW/A_B_LP/RV_o_WR_o_AV/Sum/E2002003",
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum R {
    /// A cost or deduction: up to the next euro.
    Up,
    /// An income or refund: down to the euro.
    Down,
}

#[derive(Clone, Copy)]
enum F {
    /// GeldBetragOhneCent: whole euros, cents rounded in the taxpayer's favour.
    Euro(R),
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
    /// A field several values add up into (the values of both Personen in a joint form); rounded once.
    Summe(&'static str, R),
    /// One item with its name and its amount under a sum; the rules of the form refuse a sum without
    /// items. Each item is rounded up, the sum adds the items.
    Posten {
        text: &'static str,
        label: &'static str,
        amount: &'static str,
        sum: &'static str,
    },
    /// Kinderbetreuungskosten of one child: written with the child's Anlage Kind.
    Betreuung,
}

/// The field of a released value by its key (decuma-einkommensteuer formular: `<Anlage>[.<Person>][.<Objekt>].<Zeile>`).
fn ziel(anlage: &str, rest: &str) -> Option<Ziel> {
    use F::*;
    use R::*;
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
            label: "Gewerkschaft",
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
        ("vorsorge", "z16") => Feld("VOR/Beitr_g_KV_PV_Inl{P}/And_Pers/E2001805", Euro(Up)),
        ("vorsorge", "z18") => Feld("VOR/Beitr_g_KV_PV_Inl{P}/And_Pers/E2002105", Euro(Up)),
        ("vorsorge", "sonstige.unemployment") => Summe("VOR/Weit_Sons_VorAW/A_B_LP/AL_Vers/Sum/E2001403", Up),
        ("vorsorge", "sonstige.disability") => Summe("VOR/Weit_Sons_VorAW/A_B_LP/ErwU_BU_Vers/Sum/E2001503", Up),
        ("vorsorge", "sonstige.accident_liability_risk") => {
            Summe("VOR/Weit_Sons_VorAW/A_B_LP/U_HP_Ris_Vers/Sum/E2001803", Up)
        }
        ("vorsorge", "sonstige.pension_with_capital_option_before2005") => {
            Summe("VOR/Weit_Sons_VorAW/A_B_LP/RV_m_WR_KapLV/Sum/E2001903", Up)
        }
        ("vorsorge", "sonstige.pension_before2005") => {
            Summe("VOR/Weit_Sons_VorAW/A_B_LP/RV_o_WR_o_AV/Sum/E2002003", Up)
        }
        ("sa", "z4.gezahlt") => Summe("SA/KiSt/Gezahlt/Sum/E0107601", Up),
        ("sa", "z4.erstattet") => Summe("SA/KiSt/Erstattet/E0107602", Down),
        ("sa", "spenden.germany") => Summe("SA/Zuw/Sp_MB/Foerd_st_beg_Zw_Inl/Sum_Best/E0108105", Up),
        ("sa", "spenden.eu_eea") => Summe("SA/Zuw/Sp_MB/Foerd_st_beg_Zw_EU_EWR/Sum_Best/E0104702", Up),
        ("sa", "spenden.political_party") => Summe("SA/Zuw/Sp_MB/Polit_P/Sum_Best/E0108701", Up),
        ("sa", "spenden.voters_association") => Summe("SA/Zuw/Sp_MB/Unabh_Waehl_V/Sum_Best/E0108801", Up),
        ("kind", "kinderbetreuung") => Betreuung,
        ("r", "z4") => Feld("R{P}/Leibr_gesetzl/Einz{O}/E1800301", Euro(Down)),
        ("r", "z5") => Feld("R{P}/Leibr_gesetzl/Einz{O}/E1800606", Euro(Down)),
        ("r", "z6") => Feld("R{P}/Leibr_gesetzl/Einz{O}/E1800501", Date),
        ("r", "z13") => Feld("R{P}/Leibr_priv/Einz{O}/E1801601", Euro(Down)),
        ("r", "z14") => Feld("R{P}/Leibr_priv/Einz{O}/E1801701", Date),
        ("s", "z4") => Feld("S{P}/Gewinn/Freiber_T/E0803101", Text),
        ("s", "z6") => Feld("S{P}/Gewinn/Freiber_T/E0803202", Euro(Down)),
        ("g", "z4") => Feld("G{P}/Gew/Einz_U/Betr_1_2/E0800301", Text),
        ("g", "z6") => Feld("G{P}/Gew/Einz_U/Betr_1_2/E0800302", Euro(Down)),
        ("g", "z10") => Feld("G{P}/Gew/Einz_U/Weit_Betr/Sum/E0800402", Euro(Down)),
        ("g", "z51.gewerbeertrag") => Feld(
            "G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801607",
            Euro(Down),
        ),
        ("g", "z51.freibetrag") => Feld(
            "G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801608",
            Euro(Up),
        ),
        ("g", "z51.messbetrag") => Feld(
            "G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Festzus_GMB_VZ/E0801606",
            Euro(Up),
        ),
        ("g", "z52.hebesatz") => Feld("G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Zu_zah_GSt_VZ/E0801705", Count),
        ("g", "z52.gewerbesteuer") => Feld("G{P}/St_Erm_P35/Ang_GSt_GMB/Einz_Betr/Zu_zah_GSt_VZ/E0801704", Euro(Up)),
        ("agb", "krankheitskosten") => Feld("AgB/And_Aufw/Krankh/Sum/E0161304", Euro(Up)),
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

/// What is missing for a value the version knows but cannot place yet: a detail of its Angabe.
fn fehlt(anlage: &str, rest: &str) -> Option<&'static str> {
    Some(match (anlage, rest) {
        ("sa", "spenden") => "the recipient of the Spende (in Germany, EU/EEA, party, voters' association) is missing",
        ("vorsorge", "sonstige") => "the kind of insurance of the weitere sonstige Vorsorgeaufwendungen is missing",
        _ => return None,
    })
}

fn text<'a>(d: &'a Value, key: &str) -> &'a str {
    d[key].as_str().unwrap_or_default().trim()
}

/// A text ELSTER takes: refused when missing or with a character ELSTER does not take.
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
    Ok(tag(v, what)?.format("%d.%m.%Y").to_string())
}

fn tag(v: &str, what: &str) -> Result<NaiveDate, String> {
    v.trim().parse().map_err(|_| format!("{what} is missing or no date"))
}

fn zahl(v: &str, what: &str) -> Result<Decimal, String> {
    v.trim().parse().map_err(|_| format!("{what} is no amount"))
}

/// GeldBetragOhneCent: "Cent-Beträge runden Sie zu Ihren Gunsten auf volle Euro-Beträge auf oder ab"
/// (Anleitung zur Einkommensteuererklärung 2025, ESt 1 A, "So füllen Sie die Vordrucke aus"), per field.
fn euro(d: Decimal, r: R) -> String {
    match r {
        R::Up => d.ceil(),
        R::Down => d.floor(),
    }
    .normalize()
    .to_string()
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
        F::Euro(r) => Ok(euro(zahl(v, what)?, r)),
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
    sums: BTreeMap<String, (Decimal, R)>,
    items: BTreeMap<String, u32>,
    /// Kinderbetreuungskosten of the Erklärung per child (1-based, as in the formular key).
    betreuung: BTreeMap<usize, Decimal>,
}

impl Satz {
    fn put(&mut self, path: impl Into<String>, v: impl Into<String>) {
        self.leaves.insert(path.into(), v.into());
    }
    fn add(&mut self, path: String, b: Decimal, r: R) {
        let e = self.sums.entry(path).or_insert((Decimal::ZERO, r));
        e.0 += b;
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

/// The Lohnsteuerbescheinigungen of one Person (Anlage N lines 4 to 8): Steuerklasse I to V in one
/// block with its Steuerklasse, VI in the other (Vordruck: "Summe Lohnsteuerbescheinigung(en)
/// Steuerklasse 1-5" and "Steuerklasse 6 oder einer Urlaubskasse"). Steuerklasse IV with Faktor is IV:
/// the data set has no field for the Faktor.
fn lohn(s: &mut Satz, p: &Value, pp: &str, z5: &str) -> Result<(), String> {
    let l = p["wage_statements"]
        .as_array()
        .filter(|l| !l.is_empty())
        .ok_or("the Lohnsteuerbescheinigung is missing")?;
    let mut klasse = None;
    // Per block: number of statements, then the sums of gross, Lohnsteuer, Soli, Kirchensteuer.
    let mut bloecke = [(0, [Decimal::ZERO; 4]), (0, [Decimal::ZERO; 4])];
    for b in l {
        let k = match text(b, "tax_class") {
            "I" => "1",
            "II" => "2",
            "III" => "3",
            "IV" => "4",
            "V" => "5",
            "VI" => "6",
            "" => return Err("the Steuerklasse of the Lohnsteuerbescheinigung is missing".into()),
            k => return Err(format!("Steuerklasse {k} is no Steuerklasse")),
        };
        let (block, einz, codes) = if k == "6" {
            (1, "LStB_6_Einz", ["E0200202", "E0200302", "E0200402", "E0200502"])
        } else {
            // One field for the class of the block; the sources name none for a change of class.
            if klasse.is_some_and(|x| x != k) {
                return Err(
                    "Lohnsteuerbescheinigungen with different Steuerklassen I to V have no field in the data set of this version"
                        .into(),
                );
            }
            klasse = Some(k);
            (0, "LStB_1_5_Einz", ["E0200204", "E0200304", "E0200404", "E0200504"])
        };
        bloecke[block].0 += 1;
        let e = format!("N{pp}/ArbL/{einz}[{}]", bloecke[block].0);
        for (j, (key, what)) in [
            ("gross", "Bruttoarbeitslohn"),
            ("wage_tax", "Lohnsteuer"),
            ("soli", "Solidaritätszuschlag"),
            ("church_tax", "Kirchensteuer"),
        ]
        .into_iter()
        .enumerate()
        {
            let x = match text(b, key) {
                "" if j > 0 => Decimal::ZERO,
                t => zahl(t, what)?,
            };
            bloecke[block].1[j] += x;
            // Lohnsteuer also when zero (rule 310010).
            if j < 2 || !x.is_zero() {
                s.put(format!("{e}/{}", codes[j]), cent(x, what)?);
            }
        }
    }
    let gesamt = bloecke[0].1[0] + bloecke[1].1[0];
    if zahl(z5, "Bruttoarbeitslohn")? != gesamt {
        return Err("the Bruttoarbeitslohn does not match its Lohnsteuerbescheinigungen".into());
    }
    for (block, sum, codes) in [
        (0, "LStB_1_5_Sum", ["E0200201", "E0200301", "E0200401", "E0200501"]),
        (1, "LStB_6_Sum", ["E0200203", "E0200303", "E0200403", "E0200503"]),
    ] {
        let (n, b) = bloecke[block];
        if n == 0 {
            continue;
        }
        let e = format!("N{pp}/ArbL/{sum}");
        if block == 0 {
            s.put(format!("{e}/E0200002"), klasse.unwrap_or_default());
        }
        s.put(format!("{e}/{}", codes[0]), euro(b[0], R::Down));
        for j in 1..4 {
            if j == 1 || !b[j].is_zero() {
                s.put(format!("{e}/{}", codes[j]), cent(b[j], "Lohnsteuerbescheinigung")?);
            }
        }
    }
    Ok(())
}

fn idnr<'a>(p: &'a Value, what: &str) -> Result<&'a str, String> {
    let i = text(p, "id_number");
    if i.len() != 11 || !i.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "the Identifikationsnummer of {what} is missing or has not eleven digits"
        ));
    }
    Ok(i)
}

/// Street, Hausnummer (digits only) and Hausnummerzusatz of one address line: the number is the last
/// word when it starts with a digit ("Musterweg 12a" is Musterweg, 12, a); otherwise the whole line
/// is the street.
fn strasse(line: &str) -> (&str, Option<(&str, &str)>) {
    let Some((street, last)) = line.trim().rsplit_once(' ') else {
        return (line.trim(), None);
    };
    let n = last.bytes().take_while(u8::is_ascii_digit).count();
    if n == 0 || street.trim().is_empty() {
        return (line.trim(), None);
    }
    (
        street.trim(),
        Some((&last[..n], last[n..].trim_start_matches(['-', '/']))),
    )
}

/// `TT.MM-TT.MM` of the part of the year from `von` (a date, or the 1 January) to `bis` (or 31 December).
fn bereich(jahr: i32, von: Option<NaiveDate>, bis: Option<NaiveDate>, what: &str) -> Result<String, String> {
    let anfang = NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or("year")?;
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or("year")?;
    let (v, b) = (von.unwrap_or(anfang).max(anfang), bis.unwrap_or(ende).min(ende));
    if v > b {
        return Err(format!("{what} lies outside {jahr}"));
    }
    Ok(format!("{}-{}", v.format("%d.%m"), b.format("%d.%m")))
}

fn opt_tag(v: &Value, key: &str, what: &str) -> Result<Option<NaiveDate>, String> {
    match text(v, key) {
        "" => Ok(None),
        t => tag(t, what).map(Some),
    }
}

/// One Anlage Kind per child of the household (Anleitung zur Anlage Kind 2025: "für jedes Kind eine
/// Anlage Kind"): lines 4 to 12 from the master data, lines 67, 69 and 72 for its
/// Kinderbetreuungskosten (`betreuung`: this Erklärung's value of the child).
fn kinder(s: &mut Satz, d: &Value, jahr: i32, ehe: bool, evg: bool) -> Result<(), String> {
    let kinder = d["children"].as_array().cloned().unwrap_or_default();
    if let Some(k) = s.betreuung.keys().find(|k| **k == 0 || **k > kinder.len()) {
        return Err(format!(
            "the child {k} of the Kinderbetreuungskosten is not in the household"
        ));
    }
    for (i, k) in kinder.iter().enumerate() {
        let name = txt(k, "first_name", "the first name of the child")?;
        let c = format!("Kind[{}]", i + 1);
        let geboren = tag(text(k, "birth_date"), "the date of birth of the child")?;
        if geboren.year() > jahr {
            continue;
        }
        let wer = format!("the child {name}");
        let ab = (geboren.year() == jahr).then_some(geboren);
        let ganz = bereich(jahr, ab, None, &wer)?;
        s.put(format!("{c}/Ang_Kind/Allg/E0500406"), idnr(k, &wer)?);
        s.put(format!("{c}/Ang_Kind/Allg/E0500107"), name);
        s.put(
            format!("{c}/Ang_Kind/Allg/E0500701"),
            geboren.format("%d.%m.%Y").to_string(),
        );
        s.put(
            format!("{c}/Ang_Kind/Allg/E0500706"),
            txt(k, "family_benefits_office", &format!("the Familienkasse of {wer}"))?,
        );
        if k["lives_abroad"].as_bool() == Some(true) {
            return Err(format!(
                "{wer} lived abroad: the state and period have no field in this version"
            ));
        }
        s.put(format!("{c}/Ang_Kind/WS/Inl/E0500703"), ganz.clone());
        let daheim = k["in_household"].as_bool() != Some(false);
        let art = match text(k, "relation") {
            "biological" => "1",
            "foster" => "2",
            "grand_or_stepchild" => "3",
            _ => return Err(format!("the Kindschaftsverhältnis of {wer} is missing")),
        };
        s.put(format!("{c}/K_Verh/K_Verh_A/E0500807"), art);
        s.put(format!("{c}/K_Verh/K_Verh_A/E0500601"), ganz.clone());
        let beide = k["both_parents"].as_bool() != Some(false);
        if ehe && beide {
            s.put(format!("{c}/K_Verh/K_Verh_B/E0500808"), art);
            s.put(format!("{c}/K_Verh/K_Verh_B/E0500805"), ganz.clone());
        } else if ehe {
            return Err(format!(
                "which of you is the parent of {wer} has no field in this version"
            ));
        } else if art != "2" {
            // A child of one parent: the other parent (rule 100500048), "Name, Vorname" with the
            // same kind of relation.
            let andere = txt(k, "other_parent", &format!("the other parent of {wer}"))?;
            if art == "3" {
                return Err(format!(
                    "a Stiefkind or Enkelkind of one parent ({wer}) has no field in this version"
                ));
            }
            s.put(format!("{c}/K_Verh/K_Verh_and_P/Ang_Pers/E0501103"), andere);
            s.put(format!("{c}/K_Verh/K_Verh_and_P/Ang_Pers/E0501903"), ganz.clone());
            s.put(format!("{c}/K_Verh/K_Verh_and_P/Ang_Pers/E0501106"), art);
        }
        let Some(eigen) = s.betreuung.get(&(i + 1)).copied() else {
            continue;
        };
        let posten = k["care"].as_array().cloned().unwrap_or_default();
        if posten.is_empty() {
            return Err(format!("the provider of the Kinderbetreuung of {wer} is missing"));
        }
        let mut gesamt = Decimal::ZERO;
        let mut zeit: Option<(NaiveDate, NaiveDate)> = None;
        for (n, p) in posten.iter().enumerate() {
            let e = format!("{c}/KBK/Art/Einz[{}]", n + 1);
            s.put(
                format!("{e}/E0506101"),
                txt(p, "provider", &format!("the provider of the Kinderbetreuung of {wer}"))?,
            );
            let von = opt_tag(p, "from", "the first day of the Kinderbetreuung")?;
            let bis = opt_tag(p, "to", "the last day of the Kinderbetreuung")?;
            let (Some(v), Some(b)) = (von, bis) else {
                return Err(format!("the period of the Kinderbetreuung of {wer} is missing"));
            };
            zeit = Some(zeit.map_or((v, b), |(x, y)| (x.min(v), y.max(b))));
            s.put(format!("{e}/E0506103"), bereich(jahr, von, bis, &wer)?);
            let b = euro(zahl(text(p, "amount"), "Kinderbetreuungskosten")?, R::Up);
            gesamt += zahl(&b, "Kinderbetreuungskosten")?;
            s.put(format!("{e}/E0506104"), b);
        }
        s.put(format!("{c}/KBK/Art/Sum/E0506105"), gesamt.to_string());
        // Line 69: the parents' household and the child in it.
        if ehe {
            s.put(format!("{c}/KBK/Ang_HH/Gem_HH_Elt/E0504807"), ganz.clone());
            s.put(format!("{c}/KBK/Ang_HH/Gem_HH_Elt/E0504808"), ganz.clone());
        } else if !daheim {
            return Err(format!(
                "{wer} did not live in your household: the other household has no field in this version"
            ));
        } else {
            s.put(format!("{c}/KBK/Ang_HH/K_gem_HH_Elt/E0505201"), ganz.clone());
            s.put(format!("{c}/KBK/Ang_HH/K_gem_HH_Elt/E0505202"), ganz.clone());
        }
        // Line 72: what this parent bore, when the parents are not assessed together (rule 100500024).
        if evg || !ehe {
            let eigen = euro(eigen, R::Up);
            let (v, b) = zeit.unzip();
            s.put(
                format!("{c}/KBK/Elt_k_ZV/Kosten/Einz[1]/E0506606"),
                bereich(jahr, v, b, &wer)?,
            );
            s.put(format!("{c}/KBK/Elt_k_ZV/Kosten/Einz[1]/E0506605"), eigen.clone());
            s.put(format!("{c}/KBK/Elt_k_ZV/Kosten/Sum/E0506604"), eigen);
        } else if zahl(&euro(eigen, R::Up), "")? != gesamt {
            return Err(format!(
                "the Kinderbetreuungskosten of {wer} do not match their providers"
            ));
        }
    }
    if let Some(k) = s
        .betreuung
        .keys()
        .find(|k| !s.leaves.contains_key(&format!("Kind[{k}]/KBK/Art/Sum/E0506105")))
    {
        return Err(format!(
            "the child {k} of the Kinderbetreuungskosten was not born in {jahr}"
        ));
    }
    Ok(())
}

/// The IBAN for a refund: a German one in line 30, a foreign one in line 31 with the BIC of line 32
/// where rule 1032 requires it (outside the EU/EEA within SEPA).
fn bank(s: &mut Satz, d: &Value, keys: &[&str]) -> Result<(), String> {
    let iban: String = text(d, "iban")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    if iban.len() < 15 || !iban.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("the IBAN of an account for a refund is missing".into());
    }
    if iban.starts_with("DE") {
        s.put("ESt1A/Allg/BV/E0102102", iban);
    } else {
        let bic = text(d, "bic");
        if ["AL", "CH", "MC", "MD", "ME", "MK", "RS", "SM"].contains(&&iban[..2]) && bic.is_empty() {
            return Err(format!("the BIC of the account in {} is missing", &iban[..2]));
        }
        s.put("ESt1A/Allg/BV/E0102603", iban);
        if !bic.is_empty() {
            s.put("ESt1A/Allg/BV/E0102201", bic.to_uppercase());
        }
    }
    let inhaber: Vec<&str> = d["account_holders"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if inhaber.is_empty() {
        return Err("the holder of the account is missing".into());
    }
    for h in inhaber {
        match keys.iter().position(|k| *k == h) {
            Some(0) => s.put("ESt1A/Allg/BV/Kto_Inh/E0101601", "X"),
            Some(_) => s.put("ESt1A/Allg/BV/Kto_Inh/E0102402", "X"),
            // A spouse outside this Erklärung (Einzelveranlagung): her name would be a third holder.
            None if keys.len() == 1 => {}
            None => return Err("the holder of the account is no Person of this Erklärung".into()),
        }
    }
    if !s.leaves.keys().any(|k| k.starts_with("ESt1A/Allg/BV/Kto_Inh/")) {
        return Err("the holder of the account is no Person of this Erklärung".into());
    }
    Ok(())
}

/// The Einkommensteuererklärung from its released Meldungsstand: the values of the forms (`werte`)
/// and who declares (`declarant`), for the Personen of the Meldung (`personen`, Person A first).
pub fn est(stand: &Value, mode: Mode) -> Result<DataSet, String> {
    let jahr = text(stand, "zeitraum");
    if jahr != FORM_YEAR {
        return Err(format!("no data set of the form year {jahr} yet"));
    }
    let j: i32 = jahr.parse().map_err(|_| "the year is not readable")?;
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
    let evg = art == "Einzelveranlagung von Ehegatten";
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
        let z = ziel(anlage, &rest).ok_or_else(|| match fehlt(anlage, &rest) {
            Some(f) => format!("{k}: {f}"),
            None => format!("{k} has no field in the data set of this version"),
        })?;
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
                    let w = &persons[i.unwrap_or_default()];
                    let ort = txt(w, "workplace", "the address of the erste Tätigkeitsstätte")?;
                    let ep = path.rsplit_once('/').map(|x| x.0).unwrap_or_default();
                    // 1 erste Tätigkeitsstätte, 2 Sammelpunkt or weiträumiges Tätigkeitsgebiet.
                    let ziel = if w["meeting_point"].as_bool() == Some(true) {
                        "2"
                    } else {
                        "1"
                    };
                    s.put(format!("{ep}/E0203003"), ziel);
                    s.put(format!("{ep}/E0203501"), ort);
                }
                s.put(path, format(f, v, k)?);
            }
            Ziel::Summe(t, r) => {
                s.add(fill(t, 0)?, zahl(v, k)?, r);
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
                let b = euro(zahl(v, k)?, R::Up);
                s.put(fill(t, n)?, label);
                s.add(sum, zahl(&b, k)?, R::Up);
                s.put(fill(amount, n)?, b);
            }
            Ziel::Betreuung => {
                let o: usize = o
                    .and_then(|o| o.parse().ok())
                    .ok_or(format!("{k}: the child is missing"))?;
                *s.betreuung.entry(o).or_default() += zahl(v, k)?;
            }
        }
    }
    for (p, (b, r)) in std::mem::take(&mut s.sums) {
        s.put(p, euro(b, r));
    }
    kinder(
        &mut s,
        d,
        j,
        keys.len() == 2 || !text(d, "married_since").is_empty(),
        evg,
    )?;

    let a = &persons[0];
    let line = txt(d, "street", "the street")?;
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
    // ELSTER key; 11 is "nicht kirchensteuerpflichtig" (E10 2025, Religionsschluessel_ab_VZ_2014).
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
    let (street, nummer) = strasse(line);
    s.put("ESt1A/Allg/A/E0101104", street);
    if let Some((nr, zusatz)) = nummer {
        s.put("ESt1A/Allg/A/E0101206", nr);
        if !zusatz.is_empty() {
            s.put("ESt1A/Allg/A/E0101207", zusatz);
        }
    }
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
    } else if evg {
        // Each spouse files her own Erklärung as its Person A (rule 101100043; Anleitung ESt 1 A,
        // line 19: "muss jede oder jeder von Ihnen eine eigene Einkommensteuererklärung abgeben").
        s.put("ESt1A/Allg/Vlg_Art/E0102602", "X");
    }
    bank(&mut s, d, &keys)?;
    let absname = format!("{} {}", text(a, "first_name"), text(a, "last_name"));
    s.put("Vorsatz/Unterfallart", "10");
    s.put("Vorsatz/Vorgang", "01");
    s.put("Vorsatz/StNr", stnr);
    s.put("Vorsatz/ID", idnr(a, "Person A")?);
    if zv {
        s.put("Vorsatz/IDEhefrau", idnr(&persons[1], "Person B")?);
    }
    s.put("Vorsatz/Zeitraum", jahr);
    s.put("Vorsatz/AbsName", absname.clone());
    s.put("Vorsatz/AbsStr", line);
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
/// verheiratet, and 10053, ledig, both without religion), test IdNr. with a leading zero (6.5.2) and
/// synthetic IBANs.
pub fn testnummern() -> [(&'static str, String); 7] {
    [
        ("STNR-VERHEIRATET", format!("9198{}", "011310045")),
        ("STNR-LEDIG", format!("9198{}", "011310053")),
        ("IDNR-A", format!("0{}", "1234567888")),
        ("IDNR-B", format!("0{}", "2345678223")),
        ("IDNR-K", format!("0{}", "3456789118")),
        ("IBAN-MUSTER", format!("DE02{}", "120300000000202051")),
        ("IBAN-SCHWEIZ", format!("CH32{}", "00000000000123456")),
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
        assert_eq!(s.len(), 6);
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

    /// What the version cannot place is refused, never left out or guessed; a missing detail of an
    /// Angabe is named.
    #[test]
    fn est_refuses() {
        let (name, base) = staende().remove(3);
        assert_eq!(name, "est-2025-rente");
        let refused = |f: &dyn Fn(&mut Value)| {
            let mut s = base.clone();
            f(&mut s);
            est(&s, Mode::Test).unwrap_err()
        };
        for (k, e) in [
            ("kind.kinderbetreuung", "child"),
            ("kind.1.kinderbetreuung", "not in the household"),
            ("sa.spenden", "recipient"),
            ("vorsorge.sonstige", "kind of insurance"),
            ("sa.a.z4", "has no field"),
            ("v.1.z15", "has no field"),
        ] {
            let x = refused(&|s| s["werte"][k] = json!("100"));
            assert!(x.contains(e), "{k}: {x}");
        }
        assert!(refused(&|s| s["declarant"]["iban"] = Value::Null).contains("IBAN"));
        assert!(refused(&|s| s["declarant"]["account_holders"] = json!([])).contains("holder"));
        assert!(refused(&|s| s["declarant"]["persons"][0]["religion"] = Value::Null).contains("religion"));
        assert!(refused(&|s| s["zeitraum"] = json!("2026")).contains("form year"));
        assert!(refused(&|s| s["personen"] = json!(["a", "b"])).contains("Personen"));
        let (name, zv) = staende().remove(5);
        assert_eq!(name, "est-2025-zusammen");
        let with = |f: &dyn Fn(&mut Value)| {
            let mut s = zv.clone();
            f(&mut s);
            est(&s, Mode::Test)
        };
        assert!(
            with(&|s| s["declarant"]["persons"][1]["workplace"] = Value::Null)
                .unwrap_err()
                .contains("erste Tätigkeitsstätte")
        );
        assert!(
            with(&|s| s["declarant"]["children"][0]["relation"] = Value::Null)
                .unwrap_err()
                .contains("Kindschaftsverhältnis")
        );
        assert!(
            with(&|s| s["declarant"]["children"][0]["care"] = json!([]))
                .unwrap_err()
                .contains("provider")
        );
        // A child without costs still gets its Anlage Kind; one without a Familienkasse is refused.
        assert!(
            with(&|s| s["declarant"]["children"][0]["family_benefits_office"] = Value::Null)
                .unwrap_err()
                .contains("Familienkasse")
        );
        let lstb = |k: &str, v: Value| with(&|s| s["declarant"]["persons"][0]["wage_statements"][0][k] = v.clone());
        assert!(lstb("tax_class", Value::Null).unwrap_err().contains("Steuerklasse"));
        assert!(lstb("factor", json!(true)).is_ok());
        let zwei = with(&|s| {
            let l = &mut s["declarant"]["persons"][0]["wage_statements"];
            l[0]["gross"] = json!("50000.00");
            l.as_array_mut()
                .unwrap()
                .push(json!({ "gross": "10000.00", "wage_tax": "0", "tax_class": "I" }));
        });
        assert!(zwei.unwrap_err().contains("different Steuerklassen"));
    }

    /// Cents go to the taxpayer's favour per field (Anleitung ESt 1 A 2025): a cost up, an income
    /// down; a sum adds its rounded items; a field with cents keeps them.
    #[test]
    fn est_rounds_in_favour() {
        let (name, v) = staende().remove(4);
        assert_eq!(name, "est-2025-varianten");
        let x = est(&v, Mode::Test).unwrap().xml;
        for e in [
            "<E0204402>90</E0204402>",       // Arbeitsmittel 89.10
            "<E0200201>38000</E0200201>",    // Bruttoarbeitslohn I to V 38000.50
            "<E0200203>3000</E0200203>",     // Steuerklasse VI 3000.05
            "<E0200204>38000,50</E0200204>", // the Lohnsteuerbescheinigung itself
            "<E0107601>456</E0107601>",      // Kirchensteuer gezahlt 455.37
            "<E0107602>20</E0107602>",       // Kirchensteuer erstattet 20.80
            "<E0506105>2401</E0506105>",     // Kinderbetreuung 2400.40
        ] {
            assert!(x.contains(e), "{e}");
        }
        assert_eq!(strasse("Musterstraße 12a"), ("Musterstraße", Some(("12", "a"))));
        assert_eq!(strasse("Am Markt 3-5"), ("Am Markt", Some(("3", "5"))));
        assert_eq!(strasse("Straße des 17. Juni"), ("Straße des 17. Juni", None));
    }
}
