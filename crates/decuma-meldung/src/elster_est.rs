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
    "Kind/K_Verh/K_Verh_and_P/Weit_Ang/E0501102",
    "Kind/K_Verh/K_Verh_and_P/Weit_Ang/E0501513",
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
    "KAP/Ant/E1900401",
    "KAP/Ant/E1900501",
    "KAP/KiSt_Pfl/E1900601",
    "KAP/KapErt_inl_StAbz/Betr_lt_StBesch/E1900701",
    "KAP/KapErt_inl_StAbz/Betr_lt_StBesch/E1900901",
    "KAP/KapErt_inl_StAbz/Betr_lt_StBesch/E1901201",
    "KAP/KapErt_inl_StAbz/Betr_lt_StBesch/E1901301",
    "KAP/KapErt_inl_StAbz/Betr_lt_StBesch/E1901403",
    "KAP/KapErt_inl_StAbz/Betr_lt_StBesch/E1901502",
    "KAP/Sp_PB/E1901401",
    "KAP/Sp_PB/E1901402",
    "KAP/KapErt_kein_inl_StAbz/E1901501",
    "KAP/KapErt_kein_inl_StAbz/E1901702",
    "KAP/KapErt_kein_inl_StAbz/E1901701",
    "KAP/KapErt_kein_inl_StAbz/E1901802",
    "KAP/KapErt_kein_inl_StAbz/E1901903",
    "KAP/KapErt_kein_inl_StAbz/E1902001",
    "KAP/KapErt_kein_inl_StAbz/E1902602",
    "KAP/St_Abz_Betr_Inl_u_Inv_Ert/E1904701",
    "KAP/St_Abz_Betr_Inl_u_Inv_Ert/E1904901",
    "KAP/St_Abz_Betr_Inl_u_Inv_Ert/E1904801",
    "KAP/St_Abz_Betr_Inl_u_Inv_Ert/E1905001",
    "KAP/St_Abz_Betr_Inl_u_Inv_Ert/E1905101",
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
    /// GeldBetragMitCent.
    Cent,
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
        // Anlage KAP, the lines of the person's own entries (veranlagung::NOT_COMPUTED, D-425):
        // Jahresdokumentation E10 2025, "KAP - Felder". Rounding per kb est-erklaerung-ausfuellen-
        // und-elster-datensatz, Ergebnis 15: 17, 18, 19 and 26 down; of the lines contained in 18
        // and 19, 20 up, 22 up, 23 down (20 capped in `kap_zeile_20`); 26a down.
        // The computed lines (decuma_einkommensteuer::kapital, kb anlage-kap.md "Steuerbescheinigung
        // und Zeilen"): Anträge as 1; income and the Sparer-Pauschbetrag down, losses up (Ergebnis 1);
        // the withheld and foreign taxes with cent.
        ("kap", "z4") => Feld("KAP{P}/Ant/E1900401", One),
        ("kap", "z5") => Feld("KAP{P}/Ant/E1900501", One),
        ("kap", "z6") => Feld("KAP{P}/KiSt_Pfl/E1900601", One),
        ("kap", "z7") => Feld("KAP{P}/KapErt_inl_StAbz/Betr_lt_StBesch/E1900701", Euro(Down)),
        ("kap", "z8") => Feld("KAP{P}/KapErt_inl_StAbz/Betr_lt_StBesch/E1900901", Euro(Down)),
        ("kap", "z12") => Feld("KAP{P}/KapErt_inl_StAbz/Betr_lt_StBesch/E1901201", Euro(Up)),
        ("kap", "z13") => Feld("KAP{P}/KapErt_inl_StAbz/Betr_lt_StBesch/E1901301", Euro(Up)),
        ("kap", "z14") => Feld("KAP{P}/KapErt_inl_StAbz/Betr_lt_StBesch/E1901403", Euro(Up)),
        ("kap", "z15") => Feld("KAP{P}/KapErt_inl_StAbz/Betr_lt_StBesch/E1901502", Euro(Up)),
        ("kap", "z16") => Feld("KAP{P}/Sp_PB/E1901401", Euro(Down)),
        ("kap", "z37") => Feld("KAP{P}/St_Abz_Betr_Inl_u_Inv_Ert/E1904701", Cent),
        ("kap", "z38") => Feld("KAP{P}/St_Abz_Betr_Inl_u_Inv_Ert/E1904901", Cent),
        ("kap", "z39") => Feld("KAP{P}/St_Abz_Betr_Inl_u_Inv_Ert/E1904801", Cent),
        ("kap", "z40") => Feld("KAP{P}/St_Abz_Betr_Inl_u_Inv_Ert/E1905001", Cent),
        ("kap", "z17") => Feld("KAP{P}/Sp_PB/E1901402", Euro(Down)),
        ("kap", "z18") => Feld("KAP{P}/KapErt_kein_inl_StAbz/E1901501", Euro(Down)),
        ("kap", "z19") => Feld("KAP{P}/KapErt_kein_inl_StAbz/E1901702", Euro(Down)),
        ("kap", "z20") => Feld("KAP{P}/KapErt_kein_inl_StAbz/E1901701", Euro(Up)),
        ("kap", "z22") => Feld("KAP{P}/KapErt_kein_inl_StAbz/E1901802", Euro(Up)),
        ("kap", "z23") => Feld("KAP{P}/KapErt_kein_inl_StAbz/E1901903", Euro(Down)),
        ("kap", "z26") => Feld("KAP{P}/KapErt_kein_inl_StAbz/E1902001", Euro(Down)),
        ("kap", "z26a") => Feld("KAP{P}/KapErt_kein_inl_StAbz/E1902602", Euro(Down)),
        ("kap", "z41") => Feld("KAP{P}/St_Abz_Betr_Inl_u_Inv_Ert/E1905101", Cent),
        _ => return None,
    })
}

/// Why no data set can be written, in English and German: what is missing and where it is entered,
/// or that this version cannot transmit it directly yet (then by hand in Mein ELSTER stays open).
#[derive(Clone, Debug)]
pub struct Refusal {
    pub en: String,
    pub de: String,
}

impl Refusal {
    /// The refusal of the way eric; by hand stays open.
    pub fn error(self) -> decuma_commands::Error {
        decuma_commands::conflict(
            self.en,
            self.de,
            "Enter what is missing where the message says and release again, or choose the way von_hand.",
            "Ergänzen und erneut freigeben oder von Hand in Mein ELSTER abgeben",
        )
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.en)
    }
}

/// Where a missing detail is entered: over the API and in the app.
#[derive(Clone, Copy)]
enum Wo {
    Personen,
    Arbeit,
    Wege,
    Vorsorge,
    Kinder,
    Spenden,
    Anlagen,
    Konto,
    /// The person's own entries on a topic Decuma does not compute.
    Eigene,
    /// Nowhere yet: this version cannot transmit it directly.
    Version,
}

impl Wo {
    /// The Command and record, the place in the app in English and in German.
    fn ort(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Wo::Personen => (
                "private.set_master_record (kind person or ehe)",
                "Einkommensteuererklärung > Personen",
                "Einkommensteuererklärung > Personen",
            ),
            Wo::Arbeit => (
                "input.set (kind lohnsteuerbescheinigung)",
                "Einkommensteuererklärung > Work",
                "Einkommensteuererklärung > Arbeit",
            ),
            Wo::Wege => (
                "input.set (kind arbeit)",
                "Einkommensteuererklärung > Commute and home office",
                "Einkommensteuererklärung > Wege und Homeoffice",
            ),
            Wo::Vorsorge => (
                "input.set (kind aufwand, art sonstige_vorsorge)",
                "Einkommensteuererklärung > Insurance and provision",
                "Einkommensteuererklärung > Versicherungen und Vorsorge",
            ),
            Wo::Kinder => (
                "private.set_master_record (kind kind) and input.set (kind aufwand, art kinderbetreuung)",
                "Einkommensteuererklärung > Children",
                "Einkommensteuererklärung > Kinder",
            ),
            Wo::Spenden => (
                "input.set (kind aufwand, art spende)",
                "Einkommensteuererklärung > Donations and Kirchensteuer",
                "Einkommensteuererklärung > Spenden und Kirchensteuer",
            ),
            Wo::Anlagen => (
                "input.set",
                "Einkommensteuererklärung > Anlagen",
                "Einkommensteuererklärung > Anlagen",
            ),
            Wo::Konto => (
                "master_data.set",
                "Konto > Unternehmen > Persons and Steuernummern",
                "Konto > Unternehmen > Personen und Steuernummern",
            ),
            Wo::Eigene => (
                "input.set (kind own_entry)",
                "Einkommensteuererklärung > Personen",
                "Einkommensteuererklärung > Personen",
            ),
            Wo::Version => ("", "", ""),
        }
    }
}

/// A refusal: `en` and `de` say what is missing, `wo` where it is entered.
fn nein(wo: Wo, en: impl std::fmt::Display, de: impl std::fmt::Display) -> Refusal {
    let (api, app_en, app_de) = wo.ort();
    match wo {
        Wo::Version => Refusal {
            en: format!(
                "{en}: this version cannot transmit it directly yet; file the Erklärung by hand in Mein ELSTER"
            ),
            de: format!(
                "{de}: Das kann diese Version noch nicht direkt an ELSTER übermitteln. Gib die Erklärung von Hand in Mein ELSTER ab."
            ),
        },
        _ => Refusal {
            en: format!("{en}; enter it under {app_en} (API: {api})"),
            de: format!("{de}. Du trägst das unter {app_de} ein."),
        },
    }
}

/// The form of a value of the formular (`<Anlage>.<...>`), for a refusal.
fn vordruck(k: &str) -> &'static str {
    match k.split('.').next().unwrap_or_default() {
        "n" => "Anlage N",
        "vorsorge" => "Anlage Vorsorgeaufwand",
        "sa" => "Anlage Sonderausgaben",
        "agb" => "Anlage Außergewöhnliche Belastungen",
        "haushaltsnahe" => "Anlage Haushaltsnahe Aufwendungen",
        "kind" => "Anlage Kind",
        "r" => "Anlage R",
        "s" => "Anlage S",
        "g" => "Anlage G",
        "v" => "Anlage V",
        "kap" => "Anlage KAP",
        "rav" => "Anlage R-AV/bAV",
        _ => "Hauptvordruck",
    }
}

/// Where the values of a form are entered.
fn wo_von(k: &str) -> Wo {
    match k.split('.').next().unwrap_or_default() {
        "n" => Wo::Wege,
        "vorsorge" => Wo::Vorsorge,
        "sa" => Wo::Spenden,
        "kind" => Wo::Kinder,
        "r" | "s" | "g" | "v" => Wo::Anlagen,
        "kap" => Wo::Eigene,
        _ => Wo::Version,
    }
}

/// A value of the formular this version has no field for.
fn kein_feld(k: &str) -> Refusal {
    let v = vordruck(k);
    nein(Wo::Version, format!("{v}, value {k}"), format!("{v}, Wert {k}"))
}

/// What is missing for a value the version knows but cannot place yet: a detail of its Angabe.
fn fehlt(anlage: &str, rest: &str) -> Option<Refusal> {
    Some(match (anlage, rest) {
        ("sa", "spenden") => nein(
            Wo::Spenden,
            "the recipient of the Spende is missing",
            "Es fehlt, wer die Spende bekommen hat",
        ),
        ("vorsorge", "sonstige") => nein(
            Wo::Vorsorge,
            "the kind of insurance of the weitere sonstige Vorsorgeaufwendungen is missing",
            "Es fehlt, welche Versicherung die weiteren Vorsorgeaufwendungen sind",
        ),
        _ => return None,
    })
}

fn text<'a>(d: &'a Value, key: &str) -> &'a str {
    d[key].as_str().unwrap_or_default().trim()
}

/// A text ELSTER takes: refused when missing or with a character ELSTER does not take.
fn txt<'a>(d: &'a Value, key: &str, wo: Wo, en: &str, de: &str) -> Result<&'a str, Refusal> {
    let t = text(d, key);
    if t.is_empty() {
        return Err(nein(wo, format!("{en} is missing"), format!("{de} fehlt")));
    }
    zeichen(t, wo, en, de)?;
    Ok(t)
}

fn zeichen(t: &str, wo: Wo, en: &str, de: &str) -> Result<(), Refusal> {
    match t.chars().find(|c| !decuma_mandant::elster_name::allowed(*c)) {
        Some(c) => Err(nein(
            wo,
            format!("{en} has the character „{c}“, which ELSTER does not accept"),
            format!("{de} enthält das Zeichen „{c}“, das ELSTER nicht annimmt"),
        )),
        None => Ok(()),
    }
}

fn datum(v: &str, wo: Wo, en: &str, de: &str) -> Result<String, Refusal> {
    Ok(tag(v, wo, en, de)?.format("%d.%m.%Y").to_string())
}

fn tag(v: &str, wo: Wo, en: &str, de: &str) -> Result<NaiveDate, Refusal> {
    v.trim().parse().map_err(|_| {
        nein(
            wo,
            format!("{en} is missing or no date"),
            format!("{de} fehlt oder ist kein Datum"),
        )
    })
}

fn zahl(v: &str, wo: Wo, en: &str, de: &str) -> Result<Decimal, Refusal> {
    v.trim()
        .parse()
        .map_err(|_| nein(wo, format!("{en} is no amount"), format!("{de} ist kein Betrag")))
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
fn cent(d: Decimal, wo: Wo, en: &str, de: &str) -> Result<String, Refusal> {
    if d.round_dp(2) != d {
        return Err(nein(
            wo,
            format!("{en}: {d} has more than two decimal places"),
            format!("{de}: {d} hat mehr als zwei Nachkommastellen"),
        ));
    }
    Ok(format!("{:.2}", d).replace('.', ","))
}

/// A value of the formular in the format of its field.
fn format(f: F, v: &str, k: &str) -> Result<String, Refusal> {
    let form = vordruck(k);
    let (wo, en, de) = (wo_von(k), format!("{form}, value {k}"), format!("{form}, Wert {k}"));
    match f {
        F::Euro(r) => Ok(euro(zahl(v, wo, &en, &de)?, r)),
        F::Cent => cent(zahl(v, wo, &en, &de)?, wo, &en, &de),
        F::Count => match v.trim().parse::<u32>() {
            Ok(n) if n > 0 => Ok(n.to_string()),
            _ => Err(nein(
                wo,
                format!("{en}: {v} is no whole number above zero"),
                format!("{de}: {v} ist keine ganze Zahl über null"),
            )),
        },
        F::Date => datum(v, wo, &en, &de),
        F::Text => {
            let t = v.trim();
            if t.is_empty() {
                return Err(nein(wo, format!("{en} is empty"), format!("{de} ist leer")));
            }
            zeichen(t, wo, &en, &de)?;
            Ok(t.to_string())
        }
        F::One => Ok("1".into()),
    }
}

/// Anlage KAP Zeile 20 (gains on shares, contained in lines 18 and 19) is at most the sum of the
/// rounded lines 18, 19, 22 and 23 (E10 2025 rule 101900007; kb est-erklaerung-ausfuellen-und-
/// elster-datensatz, Ergebnis 15). Rounding line 20 up can pass that sum by a euro: then the sum is
/// written. An entry above the sum before rounding is refused: it cannot be contained in it.
fn kap_zeile_20(s: &mut Satz, werte: &BTreeMap<String, String>, p: &str, pp: &str) -> Result<(), Refusal> {
    let b = |z: &str| {
        werte
            .get(&format!("kap.{p}.{z}"))
            .and_then(|v| v.trim().parse::<Decimal>().ok())
            .unwrap_or_default()
    };
    if !werte.contains_key(&format!("kap.{p}.z20")) {
        return Ok(());
    }
    let (z18, z19, z22, z23) = (b("z18"), b("z19"), b("z22"), b("z23"));
    let summe = z18.floor() + z19.floor() + z22.ceil() + z23.floor();
    // A loss in line 18 that rounds the sum below zero leaves no room for any gain in line 20.
    if summe < Decimal::ZERO {
        return Err(nein(
            Wo::Eigene,
            "Anlage KAP, line 20: after rounding, the loss in line 18 leaves lines 18, 19, 22 and 23 below zero together, so line 20 cannot hold a gain; check lines 18 and 20",
            "Anlage KAP, Zeile 20: Nach dem Runden lässt der Verlust in Zeile 18 die Zeilen 18, 19, 22 und 23 zusammen unter null, Zeile 20 kann dann keinen Gewinn enthalten. Prüf die Zeilen 18 und 20",
        ));
    }
    if b("z20") > z18 + z19 + z22 + z23 {
        return Err(nein(
            Wo::Eigene,
            "Anlage KAP, line 20: the gains on shares are higher than lines 18, 19, 22 and 23 together, which contain them",
            "Anlage KAP, Zeile 20: Die Gewinne aus Aktienveräußerungen sind höher als die Zeilen 18, 19, 22 und 23 zusammen, in denen sie enthalten sind",
        ));
    }
    if b("z20").ceil() > summe {
        s.put(format!("KAP{pp}/KapErt_kein_inl_StAbz/E1901701"), euro(summe, R::Down));
    }
    Ok(())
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
fn stelle(prefix: &str) -> Result<usize, Refusal> {
    ORDER
        .iter()
        .position(|p| *p == prefix || p.strip_prefix(prefix).is_some_and(|r| r.starts_with('/')))
        .ok_or_else(|| {
            nein(
                Wo::Version,
                format!("{prefix} has no place in the data set"),
                format!("{prefix} hat keinen Platz im Datensatz"),
            )
        })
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
fn xml(leaves: &BTreeMap<String, String>) -> Result<String, Refusal> {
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
fn lohn(s: &mut Satz, p: &Value, pp: &str, z5: &str) -> Result<(), Refusal> {
    let wer = text(p, "first_name");
    let l = p["wage_statements"]
        .as_array()
        .filter(|l| !l.is_empty())
        .ok_or_else(|| {
            nein(
                Wo::Arbeit,
                format!("the Lohnsteuerbescheinigung of {wer} is missing"),
                format!("Die Lohnsteuerbescheinigung von {wer} fehlt"),
            )
        })?;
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
            k => {
                return Err(nein(
                    Wo::Arbeit,
                    format!("the Steuerklasse of the Lohnsteuerbescheinigung of {wer} is missing ({k})"),
                    format!("Die Steuerklasse auf der Lohnsteuerbescheinigung von {wer} fehlt ({k})"),
                ));
            }
        };
        let (block, einz, codes) = if k == "6" {
            (1, "LStB_6_Einz", ["E0200202", "E0200302", "E0200402", "E0200502"])
        } else {
            // One field for the class of the block; the sources name none for a change of class.
            if klasse.is_some_and(|x| x != k) {
                return Err(nein(
                    Wo::Version,
                    format!("Lohnsteuerbescheinigungen of {wer} with different Steuerklassen I to V"),
                    format!("Lohnsteuerbescheinigungen von {wer} mit verschiedenen Steuerklassen I bis V"),
                ));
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
                t => zahl(t, Wo::Arbeit, &format!("{what} of {wer}"), &format!("{what} von {wer}"))?,
            };
            bloecke[block].1[j] += x;
            // Lohnsteuer also when zero (rule 310010).
            if j < 2 || !x.is_zero() {
                s.put(
                    format!("{e}/{}", codes[j]),
                    cent(x, Wo::Arbeit, &format!("{what} of {wer}"), &format!("{what} von {wer}"))?,
                );
            }
        }
    }
    let gesamt = bloecke[0].1[0] + bloecke[1].1[0];
    if zahl(z5, Wo::Arbeit, "Bruttoarbeitslohn", "Bruttoarbeitslohn")? != gesamt {
        return Err(nein(
            Wo::Arbeit,
            format!("the Bruttoarbeitslohn of {wer} does not match the Lohnsteuerbescheinigungen"),
            format!("Der Bruttoarbeitslohn von {wer} passt nicht zu den Lohnsteuerbescheinigungen"),
        ));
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
                s.put(
                    format!("{e}/{}", codes[j]),
                    cent(b[j], Wo::Arbeit, "Lohnsteuerbescheinigung", "Lohnsteuerbescheinigung")?,
                );
            }
        }
    }
    Ok(())
}

/// The Identifikationsnummer of a Person or child (`en`, `de`: whose).
fn idnr<'a>(p: &'a Value, wo: Wo, en: &str, de: &str) -> Result<&'a str, Refusal> {
    let i = text(p, "id_number");
    if i.len() != 11 || !i.bytes().all(|b| b.is_ascii_digit()) {
        return Err(nein(
            wo,
            format!("the Identifikationsnummer of {en} is missing or has not eleven digits"),
            format!("Die Identifikationsnummer von {de} fehlt oder hat nicht elf Ziffern"),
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
fn bereich(jahr: i32, von: Option<NaiveDate>, bis: Option<NaiveDate>, wer: &str) -> Result<String, Refusal> {
    let anfang = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap_or_default();
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap_or_default();
    let (v, b) = (von.unwrap_or(anfang).max(anfang), bis.unwrap_or(ende).min(ende));
    if v > b {
        return Err(nein(
            Wo::Kinder,
            format!("the period of {wer} lies outside {jahr}"),
            format!("Der Zeitraum für {wer} liegt außerhalb von {jahr}"),
        ));
    }
    Ok(format!("{}-{}", v.format("%d.%m"), b.format("%d.%m")))
}

fn opt_tag(v: &Value, key: &str, en: &str, de: &str) -> Result<Option<NaiveDate>, Refusal> {
    match text(v, key) {
        "" => Ok(None),
        t => tag(t, Wo::Kinder, en, de).map(Some),
    }
}

/// One Anlage Kind per child of the household (Anleitung zur Anlage Kind 2025: "für jedes Kind eine
/// Anlage Kind"): lines 4 to 12 from the master data, lines 67, 69 and 72 for its
/// Kinderbetreuungskosten (`betreuung`: this Erklärung's value of the child).
fn kinder(s: &mut Satz, d: &Value, jahr: i32, ehe: bool, evg: bool) -> Result<(), Refusal> {
    let kinder = d["children"].as_array().cloned().unwrap_or_default();
    if s.betreuung.keys().any(|k| *k == 0 || *k > kinder.len()) {
        return Err(nein(
            Wo::Kinder,
            "the child of the Kinderbetreuungskosten is not in the household",
            "Das Kind der Kinderbetreuungskosten gehört nicht zum Haushalt",
        ));
    }
    for (i, k) in kinder.iter().enumerate() {
        let name = txt(
            k,
            "first_name",
            Wo::Kinder,
            "the first name of a child",
            "Der Vorname eines Kindes",
        )?;
        let c = format!("Kind[{}]", i + 1);
        let geboren = tag(
            text(k, "birth_date"),
            Wo::Kinder,
            &format!("the date of birth of {name}"),
            &format!("Das Geburtsdatum von {name}"),
        )?;
        if geboren.year() > jahr {
            continue;
        }
        let ab = (geboren.year() == jahr).then_some(geboren);
        let ganz = bereich(jahr, ab, None, name)?;
        s.put(format!("{c}/Ang_Kind/Allg/E0500406"), idnr(k, Wo::Kinder, name, name)?);
        s.put(format!("{c}/Ang_Kind/Allg/E0500107"), name);
        s.put(
            format!("{c}/Ang_Kind/Allg/E0500701"),
            geboren.format("%d.%m.%Y").to_string(),
        );
        s.put(
            format!("{c}/Ang_Kind/Allg/E0500706"),
            txt(
                k,
                "family_benefits_office",
                Wo::Kinder,
                &format!("the Familienkasse of {name}"),
                &format!("Die Familienkasse von {name}"),
            )?,
        );
        if k["lives_abroad"].as_bool() == Some(true) {
            return Err(nein(
                Wo::Version,
                format!("{name} lived abroad"),
                format!("{name} hat im Ausland gelebt"),
            ));
        }
        s.put(format!("{c}/Ang_Kind/WS/Inl/E0500703"), ganz.clone());
        let daheim = k["in_household"].as_bool() != Some(false);
        let art = match text(k, "relation") {
            "biological" => "1",
            "foster" => "2",
            "grand_or_stepchild" => "3",
            _ => {
                return Err(nein(
                    Wo::Kinder,
                    format!("the Kindschaftsverhältnis to {name} is missing"),
                    format!("Das Kindschaftsverhältnis zu {name} fehlt"),
                ));
            }
        };
        s.put(format!("{c}/K_Verh/K_Verh_A/E0500807"), art);
        s.put(format!("{c}/K_Verh/K_Verh_A/E0500601"), ganz.clone());
        let beide = k["both_parents"].as_bool() != Some(false);
        if ehe && beide {
            s.put(format!("{c}/K_Verh/K_Verh_B/E0500808"), art);
            s.put(format!("{c}/K_Verh/K_Verh_B/E0500805"), ganz.clone());
        } else if ehe {
            return Err(nein(
                Wo::Version,
                format!("{name} is the child of only one of you"),
                format!("{name} ist das Kind nur von einem von euch"),
            ));
        } else if art != "2" && k["other_parent_unknown"].as_bool() == Some(true) {
            // A child of one parent (rule 100500048): line 15, the other parent's whereabouts are
            // unknown or the father cannot be determined.
            s.put(format!("{c}/K_Verh/K_Verh_and_P/Weit_Ang/E0501513"), "1");
        } else if art != "2" && !text(k, "other_parent_died_on").is_empty() {
            // Line 14: the relation to the other parent ended by death on this day.
            let tod = datum(
                text(k, "other_parent_died_on"),
                Wo::Kinder,
                &format!("the day the other parent of {name} died"),
                &format!("Der Todestag des anderen Elternteils von {name}"),
            )?;
            s.put(format!("{c}/K_Verh/K_Verh_and_P/Weit_Ang/E0501102"), tod);
        } else if art != "2" {
            // Lines 11 and 12: the other parent, "Name, Vorname", with the duration and the same kind
            // of relation, together (rule 100500001).
            let andere = txt(
                k,
                "other_parent",
                Wo::Kinder,
                &format!("the other parent of {name}"),
                &format!("Der andere Elternteil von {name}"),
            )?;
            if art == "3" {
                return Err(nein(
                    Wo::Version,
                    format!("{name} is a Stiefkind or Enkelkind of one parent"),
                    format!("{name} ist Stiefkind oder Enkelkind eines Elternteils"),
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
        let anbieter = (
            format!("the provider of the Kinderbetreuung of {name}"),
            format!("Wer {name} betreut hat (Art und Anbieter)"),
        );
        if posten.is_empty() {
            return Err(nein(
                Wo::Kinder,
                format!("{} is missing", anbieter.0),
                format!("Es fehlt: {}", anbieter.1),
            ));
        }
        let mut gesamt = Decimal::ZERO;
        let mut zeit: Option<(NaiveDate, NaiveDate)> = None;
        for (n, p) in posten.iter().enumerate() {
            let e = format!("{c}/KBK/Art/Einz[{}]", n + 1);
            s.put(
                format!("{e}/E0506101"),
                txt(p, "provider", Wo::Kinder, &anbieter.0, &anbieter.1)?,
            );
            let von = opt_tag(
                p,
                "from",
                "the first day of the Kinderbetreuung",
                "Der erste Tag der Kinderbetreuung",
            )?;
            let bis = opt_tag(
                p,
                "to",
                "the last day of the Kinderbetreuung",
                "Der letzte Tag der Kinderbetreuung",
            )?;
            let (Some(v), Some(b)) = (von, bis) else {
                return Err(nein(
                    Wo::Kinder,
                    format!("the period of the Kinderbetreuung of {name} is missing"),
                    format!("Der Zeitraum der Kinderbetreuung von {name} fehlt"),
                ));
            };
            zeit = Some(zeit.map_or((v, b), |(x, y)| (x.min(v), y.max(b))));
            s.put(format!("{e}/E0506103"), bereich(jahr, von, bis, name)?);
            let kosten = ("Kinderbetreuungskosten", "Kinderbetreuungskosten");
            let b = euro(zahl(text(p, "amount"), Wo::Kinder, kosten.0, kosten.1)?, R::Up);
            gesamt += zahl(&b, Wo::Kinder, kosten.0, kosten.1)?;
            s.put(format!("{e}/E0506104"), b);
        }
        s.put(format!("{c}/KBK/Art/Sum/E0506105"), gesamt.to_string());
        // Line 69: the parents' household and the child in it.
        if ehe {
            s.put(format!("{c}/KBK/Ang_HH/Gem_HH_Elt/E0504807"), ganz.clone());
            s.put(format!("{c}/KBK/Ang_HH/Gem_HH_Elt/E0504808"), ganz.clone());
        } else if !daheim {
            return Err(nein(
                Wo::Version,
                format!("{name} did not live in your household"),
                format!("{name} hat nicht in deinem Haushalt gelebt"),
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
                bereich(jahr, v, b, name)?,
            );
            s.put(format!("{c}/KBK/Elt_k_ZV/Kosten/Einz[1]/E0506605"), eigen.clone());
            s.put(format!("{c}/KBK/Elt_k_ZV/Kosten/Sum/E0506604"), eigen);
        } else if eigen.ceil() != gesamt {
            return Err(nein(
                Wo::Kinder,
                format!("the Kinderbetreuungskosten of {name} do not match the amounts of the care"),
                format!("Die Kinderbetreuungskosten von {name} passen nicht zu den Beträgen der Betreuung"),
            ));
        }
    }
    if s.betreuung
        .keys()
        .any(|k| !s.leaves.contains_key(&format!("Kind[{k}]/KBK/Art/Sum/E0506105")))
    {
        return Err(nein(
            Wo::Kinder,
            format!("a child with Kinderbetreuungskosten was not born in {jahr} or before"),
            format!("Ein Kind mit Kinderbetreuungskosten ist nicht {jahr} oder früher geboren"),
        ));
    }
    Ok(())
}

/// The IBAN for a refund: a German one in line 30, a foreign one in line 31 with the BIC of line 32
/// where rule 1032 requires it (outside the EU/EEA within SEPA).
fn bank(s: &mut Satz, d: &Value, keys: &[&str]) -> Result<(), Refusal> {
    let iban: String = text(d, "iban")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    if iban.len() < 15 || !iban.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(nein(
            Wo::Personen,
            "the IBAN of the account for a refund is missing",
            "Die IBAN des Kontos für eine Erstattung fehlt",
        ));
    }
    if iban.starts_with("DE") {
        s.put("ESt1A/Allg/BV/E0102102", iban);
    } else {
        let bic = text(d, "bic");
        if ["AL", "CH", "MC", "MD", "ME", "MK", "RS", "SM"].contains(&&iban[..2]) && bic.is_empty() {
            return Err(nein(
                Wo::Personen,
                format!("the BIC of the account in {} is missing", &iban[..2]),
                format!("Die BIC des Kontos in {} fehlt", &iban[..2]),
            ));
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
    let kein = || {
        nein(
            Wo::Personen,
            "the holder of the account is missing or no Person of this Erklärung",
            "Der Kontoinhaber fehlt oder ist keine Person dieser Erklärung",
        )
    };
    for h in inhaber {
        match keys.iter().position(|k| *k == h) {
            Some(0) => s.put("ESt1A/Allg/BV/Kto_Inh/E0101601", "X"),
            Some(_) => s.put("ESt1A/Allg/BV/Kto_Inh/E0102402", "X"),
            // A spouse outside this Erklärung (Einzelveranlagung): her name would be a third holder.
            None if keys.len() == 1 => {}
            None => return Err(kein()),
        }
    }
    if !s.leaves.keys().any(|k| k.starts_with("ESt1A/Allg/BV/Kto_Inh/")) {
        return Err(kein());
    }
    Ok(())
}

/// The Einkommensteuererklärung from its released Meldungsstand: the values of the forms (`werte`)
/// and who declares (`declarant`), for the Personen of the Meldung (`personen`, Person A first).
pub fn est(stand: &Value, mode: Mode) -> Result<DataSet, Refusal> {
    let jahr = text(stand, "zeitraum");
    if jahr != FORM_YEAR {
        return Err(nein(
            Wo::Version,
            format!("the Einkommensteuererklärung {jahr}"),
            format!("Die Einkommensteuererklärung {jahr}"),
        ));
    }
    let j: i32 = jahr.parse().unwrap_or_default();
    // A topic Decuma does not compute, answered with yes, without the person's own entries.
    if let Some(n) = stand["not_computed"].as_array().and_then(|a| a.first()) {
        let form = text(n, "form");
        return Err(if n["takes_entries"].as_bool() == Some(true) {
            nein(
                Wo::Eigene,
                format!("{form}: your own entries are missing"),
                format!("{form}: Deine eigenen Eintragungen fehlen"),
            )
        } else {
            nein(Wo::Version, form, form)
        });
    }
    let werte: BTreeMap<String, String> = serde_json::from_value(stand["werte"].clone())
        .map_err(|e| nein(Wo::Version, format!("the values ({e})"), format!("Die Werte ({e})")))?;
    let d = &stand["declarant"];
    let keys: Vec<&str> = stand["personen"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let persons = d["persons"].as_array().cloned().unwrap_or_default();
    let art = werte.get("est1a.z19").map(String::as_str).unwrap_or_default();
    let zv = match (art, keys.len()) {
        _ if persons.len() != keys.len() || persons.iter().zip(&keys).any(|(p, k)| text(p, "key") != *k) => None,
        ("Zusammenveranlagung", 2) => Some(true),
        ("Einzelveranlagung von Ehegatten" | "Einzelveranlagung", 1) => Some(false),
        _ => None,
    };
    let Some(zv) = zv else {
        return Err(nein(
            Wo::Personen,
            format!("the Personen of the Erklärung do not fit the Veranlagungsart {art}"),
            format!("Die Personen der Erklärung passen nicht zur Veranlagungsart {art}"),
        ));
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
            Some(p) => Some(person(p).ok_or_else(|| kein_feld(k))?),
            None => None,
        };
        if (anlage, rest.as_str()) == ("n", "z5") {
            let i = i.ok_or_else(|| kein_feld(k))?;
            lohn(&mut s, &persons[i], PERSON[i], v)?;
            continue;
        }
        let z = ziel(anlage, &rest).ok_or_else(|| fehlt(anlage, &rest).unwrap_or_else(|| kein_feld(k)))?;
        let fill = |t: &str, n: u32| -> Result<String, Refusal> {
            if t.contains("{P}") && i.is_none() || t.contains("{O}") && o.is_none() {
                return Err(kein_feld(k));
            }
            Ok(t.replace("{P}", i.map_or("", |i| PERSON[i]))
                .replace("{O}", &format!("[{}]", o.unwrap_or_default()))
                .replace("{I}", &format!("[{n}]")))
        };
        let (wo, en, de) = (
            wo_von(k),
            format!("{}, value {k}", vordruck(k)),
            format!("{}, Wert {k}", vordruck(k)),
        );
        let (en, de) = (en.as_str(), de.as_str());
        match z {
            Ziel::Feld(t, f) => {
                let path = fill(t, 0)?;
                if rest == "wege.tage" {
                    let w = &persons[i.unwrap_or_default()];
                    let wer = text(w, "first_name");
                    let ort = txt(
                        w,
                        "workplace",
                        Wo::Wege,
                        &format!("the address of the erste Tätigkeitsstätte or meeting point of {wer}"),
                        &format!("Die Anschrift der ersten Tätigkeitsstätte oder des Sammelpunkts von {wer}"),
                    )?;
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
                s.add(fill(t, 0)?, zahl(v, wo, en, de)?, r);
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
                let b = euro(zahl(v, wo, en, de)?, R::Up);
                s.put(fill(t, n)?, label);
                s.add(sum, zahl(&b, wo, en, de)?, R::Up);
                s.put(fill(amount, n)?, b);
            }
            Ziel::Betreuung => {
                let o: usize = o.and_then(|o| o.parse().ok()).ok_or_else(|| {
                    nein(
                        Wo::Kinder,
                        "the child of the Kinderbetreuungskosten is missing",
                        "Es fehlt, für welches Kind die Kinderbetreuungskosten sind",
                    )
                })?;
                *s.betreuung.entry(o).or_default() += zahl(v, wo, en, de)?;
            }
        }
    }
    for (p, (b, r)) in std::mem::take(&mut s.sums) {
        s.put(p, euro(b, r));
    }
    for (i, p) in keys.iter().enumerate() {
        kap_zeile_20(&mut s, &werte, p, PERSON[i])?;
    }
    kinder(
        &mut s,
        d,
        j,
        keys.len() == 2 || !text(d, "married_since").is_empty(),
        evg,
    )?;

    let a = &persons[0];
    let line = txt(d, "street", Wo::Konto, "the street", "Die Straße")?;
    let city = txt(d, "city", Wo::Konto, "the city", "Der Ort")?;
    let plz = text(d, "postal_code");
    if plz.len() != 5 || !plz.bytes().all(|b| b.is_ascii_digit()) {
        return Err(nein(
            Wo::Konto,
            "the postcode is missing or has not five digits",
            "Die Postleitzahl fehlt oder hat nicht fünf Ziffern",
        ));
    }
    let stnr = text(d, "steuernummer");
    if stnr.len() != 13 || !stnr.bytes().all(|b| b.is_ascii_digit()) {
        return Err(nein(
            Wo::Konto,
            "the Steuernummer has no 13-digit form yet (Land or number of the Finanzamt)",
            "Die Steuernummer hat noch keine 13-stellige Form (Land oder Nummer des Finanzamts fehlt)",
        ));
    }
    let fa = text(&d["recipient"], "number");
    if fa.len() != 4 || !stnr.starts_with(fa) {
        return Err(nein(
            Wo::Konto,
            "the Finanzamt of the Steuernummer is not known",
            "Das Finanzamt der Steuernummer ist nicht bekannt",
        ));
    }
    // ELSTER key; 11 is "nicht kirchensteuerpflichtig" (E10 2025, Religionsschluessel_ab_VZ_2014).
    // Without a key, 11 only where no Kirchensteuer appears: a church member, Kirchensteuer on a
    // Lohnsteuerbescheinigung or paid in Sonderausgaben Zeile 4 (also on Kapitalerträge taxed at the
    // normal rate; in a Zusammenveranlagung by either spouse) is refused, never sent as not
    // kirchensteuerpflichtig.
    let religion = |p: &Value| -> Result<String, Refusal> {
        let r = text(p, "religion");
        let wer = text(p, "first_name");
        if r.is_empty() {
            let positiv = |v: &str| v.trim().parse::<Decimal>().is_ok_and(|d| !d.is_zero());
            let lohn = p["wage_statements"].as_array().into_iter().flatten().any(|l| {
                l["church_tax"].as_str().is_some_and(positiv) || l["church_tax"].as_f64().is_some_and(|x| x != 0.0)
            });
            // Zeile 4 is one line of the Erklärung (E0107601, no Person): in a Zusammenveranlagung
            // it does not say whose Kirchensteuer it is, so any spouse's entry counts for both.
            let gezahlt = werte
                .iter()
                .any(|(k, v)| k.starts_with("sa.") && k.ends_with(".z4.gezahlt") && positiv(v));
            if p["church_member"].as_bool() == Some(true) || lohn || gezahlt {
                return Err(nein(
                    Wo::Personen,
                    format!("the religious affiliation of {wer} is missing"),
                    format!("Es fehlt die Religionszugehörigkeit von {wer}"),
                ));
            }
            return Ok("11".into());
        }
        if r.len() != 2 || !r.bytes().all(|b| b.is_ascii_digit()) {
            return Err(nein(
                Wo::Personen,
                format!("the religion of {wer} (key of ELSTER) is not known"),
                format!("Die Religion von {wer} ist kein Schlüssel von ELSTER"),
            ));
        }
        Ok(r.to_string())
    };
    // Name, first name and date of birth of a Person of the Erklärung.
    fn wer(p: &Value) -> Result<(String, &str, &str), Refusal> {
        let vorname = txt(
            p,
            "first_name",
            Wo::Konto,
            "the first name of a Person",
            "Der Vorname einer Person",
        )?;
        let geboren = datum(
            text(p, "birth_date"),
            Wo::Personen,
            &format!("the date of birth of {vorname}"),
            &format!("Das Geburtsdatum von {vorname}"),
        )?;
        let name = txt(
            p,
            "last_name",
            Wo::Konto,
            &format!("the last name of {vorname}"),
            &format!("Der Nachname von {vorname}"),
        )?;
        Ok((geboren, name, vorname))
    }
    s.put("ESt1A/Art_Erkl/E0100001", "X");
    let (geboren, name, vorname) = wer(a)?;
    s.put("ESt1A/Allg/A/E0100401", geboren);
    s.put("ESt1A/Allg/A/E0100201", name);
    s.put("ESt1A/Allg/A/E0100301", vorname);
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
            datum(
                text(d, "married_since"),
                Wo::Personen,
                "the date of the marriage",
                "Das Datum der Heirat",
            )?,
        );
    }
    if zv {
        let b = &persons[1];
        let (geboren, name, vorname) = wer(b)?;
        s.put("ESt1A/Allg/Vlg_Art/E0101201", "X");
        s.put("ESt1A/Allg/B/E0101001", geboren);
        s.put("ESt1A/Allg/B/E0100901", name);
        s.put("ESt1A/Allg/B/E0100801", vorname);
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
    fn id(p: &Value) -> Result<&str, Refusal> {
        let w = text(p, "first_name");
        idnr(p, Wo::Personen, w, w)
    }
    s.put("Vorsatz/ID", id(a)?);
    if zv {
        s.put("Vorsatz/IDEhefrau", id(&persons[1])?);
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
        xml: envelope("ElsterErklaerung", "ESt", ("F", fa), &absname, mode, &body).map_err(|e| {
            nein(
                Wo::Konto,
                &e,
                format!("Der Name von {} passt nicht in den Datensatz", text(a, "first_name")),
            )
        })?,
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
        assert_eq!(s.len(), 8);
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
        let (name, base) = staende().remove(5);
        assert_eq!(name, "est-2025-rente");
        let refused = |f: &dyn Fn(&mut Value)| {
            let mut s = base.clone();
            f(&mut s);
            est(&s, Mode::Test).unwrap_err().en
        };
        for (k, e) in [
            ("kind.kinderbetreuung", "child"),
            ("kind.1.kinderbetreuung", "not in the household"),
            ("sa.spenden", "recipient"),
            ("vorsorge.sonstige", "kind of insurance"),
            ("sa.a.z4", "cannot transmit"),
            ("v.1.z15", "cannot transmit"),
            ("n.a.z20", "cannot transmit"),
        ] {
            let x = refused(&|s| s["werte"][k] = json!("100"));
            assert!(x.contains(e), "{k}: {x}");
        }
        // In German as well, with the place where the detail is entered.
        let mut s = base.clone();
        s["werte"]["sa.spenden"] = json!("100");
        let de = est(&s, Mode::Test).unwrap_err().de;
        assert!(
            de.contains("Spende") && de.contains("unter Einkommensteuererklärung > Spenden und Kirchensteuer"),
            "{de}"
        );
        assert!(refused(&|s| s["declarant"]["iban"] = Value::Null).contains("IBAN"));
        // A topic not computed (D-425) without the person's own entries is never sent as if absent.
        assert!(
            refused(&|s| s["not_computed"] = json!([{ "form": "Anlage KAP", "takes_entries": true }]))
                .contains("Anlage KAP: your own entries are missing")
        );
        assert!(refused(&|s| s["declarant"]["account_holders"] = json!([])).contains("holder"));
        // Anlage KAP Zeile 20 above lines 18, 19, 22 and 23 together (rule 101900007) is refused;
        // the cap after rounding is in the golden est-2025-kap (Person B).
        assert!(
            refused(&|s| {
                s["werte"]["kap.a.z19"] = json!("300.40");
                s["werte"]["kap.a.z20"] = json!("300.41");
            })
            .contains("line 20")
        );
        // A loss in line 18 that rounds lines 18, 19, 22 and 23 below zero: line 20 is refused, never
        // written as 0 (ERiC would reject it under rule 101900007).
        let r = est(
            &{
                let mut s = base.clone();
                s["werte"]["kap.a.z18"] = json!("-0.40");
                s["werte"]["kap.a.z19"] = json!("0.50");
                s["werte"]["kap.a.z20"] = json!("0.10");
                s
            },
            Mode::Test,
        )
        .unwrap_err();
        assert!(
            r.de.starts_with("Anlage KAP, Zeile 20:") && r.de.contains("Zeilen 18 und 20"),
            "{}",
            r.de
        );
        // Without a religion: 11 only where no Kirchensteuer appears; Kirchensteuer on the
        // Lohnsteuerbescheinigung, paid in Sonderausgaben Zeile 4 or a church member is refused.
        let ohne = |s: &mut Value| s["declarant"]["persons"][0]["religion"] = Value::Null;
        let x = est(
            &{
                let mut s = base.clone();
                ohne(&mut s);
                s
            },
            Mode::Test,
        )
        .unwrap();
        assert!(x.xml.contains("<E0100402>11</E0100402>"));
        for f in [
            &(|s: &mut Value| s["werte"]["sa.a.z4.gezahlt"] = json!("50")) as &dyn Fn(&mut Value),
            &|s: &mut Value| s["declarant"]["persons"][0]["church_member"] = json!(true),
            &|s: &mut Value| s["declarant"]["persons"][0]["wage_statements"] = json!([{ "church_tax": "12.40" }]),
        ] {
            let mut s = base.clone();
            ohne(&mut s);
            f(&mut s);
            let r = est(&s, Mode::Test).unwrap_err();
            assert!(
                r.de.starts_with("Es fehlt die Religionszugehörigkeit von") && r.de.contains("> Personen"),
                "{}",
                r.de
            );
        }
        // Zusammenveranlagung: Anlage Sonderausgaben Zeile 4 is one line of both (E0107601 without
        // Person), so Kirchensteuer paid under either spouse needs the religion of both.
        let (_, zv) = staende().remove(7);
        for (ohne, mit, wer) in [(0, "b", "Max"), (1, "a", "Erika")] {
            let mut s = zv.clone();
            s["declarant"]["persons"][ohne]["religion"] = Value::Null;
            s["werte"][format!("sa.{mit}.z4.gezahlt")] = json!("50");
            let r = est(&s, Mode::Test).unwrap_err();
            assert!(
                r.de.starts_with(&format!("Es fehlt die Religionszugehörigkeit von {wer}")),
                "{}",
                r.de
            );
        }
        assert!(refused(&|s| s["zeitraum"] = json!("2026")).contains("2026"));
        assert!(refused(&|s| s["personen"] = json!(["a", "b"])).contains("Personen"));
        let (name, zv) = staende().remove(7);
        assert_eq!(name, "est-2025-zusammen");
        let with = |f: &dyn Fn(&mut Value)| {
            let mut s = zv.clone();
            f(&mut s);
            est(&s, Mode::Test).map_err(|r| r.en)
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

    /// A child of one parent (rule 100500048, kb est-erklaerung-ausfuellen-und-elster-datensatz,
    /// Ergebnis 6): the other parent by name, duration and kind together (lines 11 and 12, rule
    /// 100500001), or alone line 14 (the relation ended by death) or line 15 (whereabouts unknown).
    #[test]
    fn est_other_parent() {
        let (name, v) = staende().remove(6);
        assert_eq!(name, "est-2025-varianten");
        let mit = |f: &dyn Fn(&mut Value)| {
            let mut s = v.clone();
            s["declarant"]["children"][0]["other_parent"] = Value::Null;
            f(&mut s);
            est(&s, Mode::Test).map(|d| d.xml).map_err(|r| r.en)
        };
        assert!(mit(&|_| {}).unwrap_err().contains("other parent"));
        let x = mit(&|s| s["declarant"]["children"][0]["other_parent_died_on"] = json!("2020-05-01")).unwrap();
        assert!(
            x.contains("<K_Verh_and_P><Weit_Ang><E0501102>01.05.2020</E0501102></Weit_Ang></K_Verh_and_P>"),
            "{x}"
        );
        let x = mit(&|s| s["declarant"]["children"][0]["other_parent_unknown"] = json!(true)).unwrap();
        assert!(
            x.contains("<K_Verh_and_P><Weit_Ang><E0501513>1</E0501513></Weit_Ang></K_Verh_and_P>"),
            "{x}"
        );
    }

    /// Cents go to the taxpayer's favour per field (Anleitung ESt 1 A 2025): a cost up, an income
    /// down; a sum adds its rounded items; a field with cents keeps them.
    #[test]
    fn est_rounds_in_favour() {
        let (name, v) = staende().remove(6);
        assert_eq!(name, "est-2025-varianten");
        let x = est(&v, Mode::Test).unwrap().xml;
        for e in [
            "<E0204402>90</E0204402>",       // Arbeitsmittel 89.10
            "<E0200201>38000</E0200201>",    // Bruttoarbeitslohn I to V 38000.50
            "<E0200203>3000</E0200203>",     // Steuerklasse VI 3000.05
            "<E0200204>38000,50</E0200204>", // the Lohnsteuerbescheinigung itself
            "<E0200301>5100,20</E0200301>",  // the sum of the Lohnsteuer keeps its cents
            "<E0200501>408,17</E0200501>",   // so does the sum of the Kirchensteuer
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
