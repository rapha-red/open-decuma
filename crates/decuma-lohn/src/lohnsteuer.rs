//! Lohnsteuer, Solidaritätszuschlag and Kirchensteuer of one Lohnzahlungszeitraum: the checks the
//! PAP leaves to the calling program (kb lohn/lohnsteuer-berechnung.md, "Eingangsparameter";
//! lohn/lohnsteuer-steuerklassen-kinder-freibetraege.md), the inputs from the
//! Lohnsteuerabzugsmerkmale and the Sozialversicherung status, the PAP of the year, and the
//! Kirchensteuer as BK times the rate of the Land.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Error};
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};

use crate::pap2026::{self, Eingabe, Jahreswerte};
use crate::werte::Werte;

/// The two denominations whose Kennzahlen the Lohnsteuer-Anmeldung has in every Land.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Konfession {
    Ev,
    Rk,
}

/// Lohnsteuerabzugsmerkmale as read from the ELStAM (§ 39 Abs. 4 EStG).
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnsteuerMerkmale")]
#[serde(deny_unknown_fields)]
pub struct Merkmale {
    pub steuerklasse: u8,
    /// Faktor with three decimals (Steuerklasse IV only).
    #[serde(default)]
    pub faktor: Option<Decimal>,
    #[serde(default)]
    pub kinderfreibetraege: Decimal,
    /// None: no Kirchensteuermerkmal.
    #[serde(default)]
    pub konfession: Option<Konfession>,
    /// Another denomination than the two offered (refused).
    #[serde(default)]
    pub andere_konfession: bool,
    /// A Kappung or Mindestkirchensteuer is to be applied (refused while it is an open point).
    #[serde(default)]
    pub kirchensteuer_kappung: bool,
    #[serde(default)]
    pub freibetrag_monat: Decimal,
    #[serde(default)]
    pub hinzurechnungsbetrag_monat: Decimal,
    /// The yearly amounts of the ELStAM (§ 1 Abs. 1 Nr. 7 EBV), shown on the Entgeltbescheinigung;
    /// the run takes the monthly ones.
    #[serde(default)]
    pub freibetrag_jahr: Decimal,
    #[serde(default)]
    pub hinzurechnungsbetrag_jahr: Decimal,
    /// Monthly Beiträge zur privaten Basiskranken- und Pflege-Pflichtversicherung (§ 39 Abs. 4 Nr. 4 Buchst. b EStG).
    #[serde(default)]
    pub private_basisbeitraege_monat: Decimal,
}

/// The facts of the Sozialversicherung that set the flags of the Vorsorgepauschale (BMF-Schreiben
/// vom 14.08.2025, Rn. 10: tax follows the social insurance status).
#[derive(Clone, Debug, Default)]
pub struct Vorsorge {
    pub rentenversicherung: bool,
    pub arbeitslosenversicherung: bool,
    /// Gesetzlich (pflicht or freiwillig) insured: Zusatzbeitragssatz of the Kasse; None: private.
    pub zusatzbeitragssatz: Option<Decimal>,
    pub pv_zuschlag: bool,
    pub pv_abschlaege: u32,
    pub sachsen: bool,
    /// Steuerfreier Zuschuss of the employer to a private insurance, monthly.
    pub zuschuss_privat_monat: Decimal,
}

/// The Vorsorge flags from the SV status; for a privately insured person the tax-free Zuschuss of
/// § 257 Abs. 2 SGB V and § 61 Abs. 2 SGB XI (PKPVAGZ, kb lohn/freiwillig-und-privat-
/// krankenversicherte.md, "Vorsorgepauschale").
pub fn vorsorge(w: &Werte, s: &crate::sv::Merkmale, arbeitslohn: Decimal) -> Result<Vorsorge, Error> {
    if s.kinderlos_ueber_23 && s.kinder_unter_25 > 0 {
        return Err(Error::new(
            Code::Validation,
            "A person with children under 25 is not kinderlos; correct the Pflegeversicherung data.",
        )
        .de("Wer Kinder unter 25 hat, ist nicht kinderlos; die Angaben zur Pflegeversicherung korrigieren.")
        .next("Enter either kinderlos_ueber_23 or the number of children under 25.")
        .next_de("Entweder kinderlos_ueber_23 oder die Zahl der Kinder unter 25 angeben"));
    }
    let gesetzlich = s.gesetzlich();
    let zuschuss_privat_monat = if s.krankenversicherung == crate::sv::Krankenversicherung::Privat {
        crate::sv::beitraege(w, s, &Default::default(), arbeitslohn, 30)?
            .zuschuss
            .map_or(Decimal::ZERO, |z| z.gesamt)
    } else {
        Decimal::ZERO
    };
    Ok(Vorsorge {
        rentenversicherung: s.rentenversicherung || s.berufsstaendisch,
        arbeitslosenversicherung: s.arbeitslosenversicherung,
        zusatzbeitragssatz: gesetzlich.then_some(s.zusatzbeitragssatz),
        pv_zuschlag: gesetzlich && s.kinderlos_ueber_23,
        pv_abschlaege: if gesetzlich { s.pv_abschlaege() } else { 0 },
        sachsen: s.sachsen,
        zuschuss_privat_monat,
    })
}

fn validation(en: &str, de: &str) -> Error {
    Error::new(Code::Validation, en)
        .de(de)
        .next("Check the Lohnsteuerabzugsmerkmale against the ELStAM and enter them again.")
        .next_de("Lohnsteuerabzugsmerkmale mit den ELStAM abgleichen und neu eintragen")
}

/// The plausibilities the PAP leaves to the calling program (PAP 2026, section 3.1; § 39f EStG).
pub fn pruefen(m: &Merkmale) -> Result<(), Error> {
    if !(1..=6).contains(&m.steuerklasse) {
        return Err(validation(
            "The Steuerklasse must be 1 to 6.",
            "Die Steuerklasse muss 1 bis 6 sein.",
        ));
    }
    if m.faktor.is_some() && m.steuerklasse != 4 {
        return Err(validation(
            "The Faktorverfahren applies only in Steuerklasse IV.",
            "Das Faktorverfahren gibt es nur in Steuerklasse IV.",
        ));
    }
    if let Some(f) = m.faktor
        && (f <= Decimal::ZERO || f >= Decimal::ONE || f.round_dp(3) != f)
    {
        return Err(validation(
            "The Faktor has three decimals and lies below 1.",
            "Der Faktor hat drei Nachkommastellen und liegt unter 1.",
        ));
    }
    if m.faktor.is_some() && !m.freibetrag_monat.is_zero() {
        return Err(validation(
            "Besides the Faktor no Freibetrag is formed as a Lohnsteuerabzugsmerkmal.",
            "Neben dem Faktor wird kein Freibetrag als Lohnsteuerabzugsmerkmal gebildet.",
        ));
    }
    if m.steuerklasse == 6 && !m.hinzurechnungsbetrag_monat.is_zero() {
        return Err(validation(
            "In Steuerklasse VI no Hinzurechnungsbetrag can be entered.",
            "In Steuerklasse VI gibt es keinen Hinzurechnungsbetrag.",
        ));
    }
    if m.steuerklasse >= 5 && !m.kinderfreibetraege.is_zero() {
        return Err(validation(
            "Kinderfreibeträge exist only in Steuerklasse I to IV.",
            "Kinderfreibeträge gibt es nur in den Steuerklassen I bis IV.",
        ));
    }
    if m.kinderfreibetraege < Decimal::ZERO || m.kinderfreibetraege.round_dp(1) != m.kinderfreibetraege {
        return Err(validation(
            "The number of Kinderfreibeträge has one decimal.",
            "Die Zahl der Kinderfreibeträge hat eine Nachkommastelle.",
        ));
    }
    if m.freibetrag_monat < Decimal::ZERO
        || m.hinzurechnungsbetrag_monat < Decimal::ZERO
        || m.private_basisbeitraege_monat < Decimal::ZERO
    {
        return Err(validation(
            "Amounts must not be negative.",
            "Beträge dürfen nicht negativ sein.",
        ));
    }
    if m.andere_konfession {
        return Err(validation(
            "Kirchensteuer is offered for the evangelische and römisch-katholische Kirche; another denomination is not supported yet.",
            "Kirchensteuer gibt es hier für die evangelische und die römisch-katholische Kirche; eine andere Religionsgemeinschaft wird noch nicht unterstützt.",
        ));
    }
    Ok(())
}

/// ALTER1 and AJAHR from the date of birth (§ 24a EStG): the 64th year completed before the
/// calendar year; AJAHR the year after completion. A birthday on 1 January is an open point.
pub fn altersentlastung(w: &Werte, geburtsdatum: Option<NaiveDate>, jahr: i32) -> Result<(i32, i32), Error> {
    let Some(g) = geburtsdatum else {
        return Ok((0, 0));
    };
    // The 64th year is completed at the end of the day before the 64th birthday (§ 108 Abs. 1 AO,
    // § 187 Abs. 2 Satz 2, § 188 Abs. 2 BGB; kb lohnsteuer-steuerklassen-kinder-freibetraege.md):
    // born on 1 January 1962, it is completed on 31 December 2025.
    let _ = w;
    let geburtstag = NaiveDate::from_ymd_opt(g.year() + 64, g.month(), g.day())
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(g.year() + 64, 3, 1).unwrap());
    let vollendet = geburtstag.pred_opt().unwrap();
    Ok(if vollendet.year() < jahr {
        (1, vollendet.year() + 1)
    } else {
        (0, 0)
    })
}

/// The PAP year values from rule data: `pap.*`, or under a transition the values of the PAP it
/// names (`pap_2026.*`, [`uebergang`]).
pub fn jahreswerte(w: &Werte) -> Result<Jahreswerte, Error> {
    let prefix = if uebergang(w).is_some() { "pap_2026" } else { "pap" };
    let d = |k: &str| w.d(&format!("{prefix}.{k}"));
    Ok(Jahreswerte {
        BBGRVALV: d("BBGRVALV")?,
        AVSATZAN: d("AVSATZAN")?,
        RVSATZAN: d("RVSATZAN")?,
        BBGKVPV: d("BBGKVPV")?,
        KVSATZAN_GRUND: d("KVSATZAN_GRUND")?,
        PVSATZAN_SACHSEN: d("PVSATZAN_SACHSEN")?,
        PVSATZAN_GRUND: d("PVSATZAN_GRUND")?,
        PVZ_ZUSCHLAG: d("PVZ_ZUSCHLAG")?,
        PVA_ABSCHLAG: d("PVA_ABSCHLAG")?,
        W1STKL5: d("W1STKL5")?,
        W2STKL5: d("W2STKL5")?,
        W3STKL5: d("W3STKL5")?,
        GFB: d("GFB")?,
        SOLZFREI: d("SOLZFREI")?,
        ANP_ARBEITNEHMER: d("ANP_ARBEITNEHMER")?,
        ANP_VERSORGUNG: d("ANP_VERSORGUNG")?,
        SAP: d("SAP")?,
        EFA: d("EFA")?,
        KFB_ZAEHLER: d("KFB_ZAEHLER")?,
        KFB_ZAEHLER_STKL4: d("KFB_ZAEHLER_STKL4")?,
        VSPHB_HOECHST: d("VSPHB_HOECHST")?,
    })
}

/// The PAP of the year chosen by the end of the Lohnzahlungszeitraum. One module so far: the PAP
/// 2026, for 2026 and for a later year whose rule data name it as transition
/// (`lohnsteuer.uebergang_pap`, [`uebergang`]).
pub fn pap(w: &Werte, e: &Eingabe) -> Result<pap2026::Ausgabe, Error> {
    if w.jahr != 2026 && uebergang(w).is_none() {
        return Err(crate::werte::fehlt(w.jahr, "pap"));
    }
    Ok(pap2026::berechnen(e, &jahreswerte(w)?))
}

/// A note on an Abrechnung, in English and German.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "PayrollNote")]
pub struct Note {
    pub code: String,
    pub text: String,
    pub text_de: String,
}

/// The mark of a period whose Lohnsteuer is computed with an earlier year's PAP by a transition
/// rule (BMF-Schreiben vom 04.12.2026; kb lohn/werte-2027.md, "Nachprüfung am 09.12.2026": the
/// Abrechnungen are to be marked as to be corrected later under § 41c EStG). None outside one.
pub fn uebergang(w: &Werte) -> Option<Note> {
    if w.jahr == 2026 {
        return None;
    }
    let v = w.s("lohnsteuer.uebergang_pap").ok().filter(|v| v == "2026")?;
    let j = w.jahr;
    Some(Note {
        code: "lohnsteuer_transition".into(),
        text: format!(
            "Lohnsteuer under the transition rule (PAP {v}); a correction under § 41c EStG is planned once the PAP {j} is published"
        ),
        text_de: format!(
            "Lohnsteuer nach Übergangsregel (PAP {v}); Korrektur nach § 41c EStG nach Bekanntgabe des PAP {j} vorgesehen"
        ),
    })
}

/// The PAP inputs of a month from the Merkmale and the Vorsorge flags (amounts in euro).
pub fn eingabe_monat(m: &Merkmale, v: &Vorsorge, arbeitslohn: Decimal, alter: (i32, i32)) -> Eingabe {
    let cent = Decimal::ONE_HUNDRED;
    Eingabe {
        LZZ: 2,
        RE4: arbeitslohn * cent,
        STKL: m.steuerklasse as i32,
        ZKF: m.kinderfreibetraege,
        R: m.konfession.is_some() as i32,
        af: m.faktor.is_some() as i32,
        f: m.faktor.unwrap_or(Decimal::ONE),
        LZZFREIB: m.freibetrag_monat * cent,
        LZZHINZU: m.hinzurechnungsbetrag_monat * cent,
        KRV: (!v.rentenversicherung) as i32,
        ALV: (!v.arbeitslosenversicherung) as i32,
        PKV: v.zusatzbeitragssatz.is_none() as i32,
        KVZ: v.zusatzbeitragssatz.unwrap_or_default(),
        PVZ: v.pv_zuschlag as i32,
        PVA: Decimal::from(v.pv_abschlaege),
        PVS: v.sachsen as i32,
        PKPV: m.private_basisbeitraege_monat * cent,
        PKPVAGZ: v.zuschuss_privat_monat * cent,
        ALTER1: alter.0,
        AJAHR: alter.1,
        ..Default::default()
    }
}

/// Kirchensteuer: the rate of the Land on BK, fractions of a cent dropped, as the BMF calculator
/// shows (kb lohn/lohnsteuer-berechnung.md, "Kirchensteuer"; case lohn-offen-010). Kappung and
/// Mindestkirchensteuer are not computed: asked for, they are refused ([`kappung_pruefen`]).
pub fn kirchensteuer(_w: &Werte, bk_euro: Decimal, satz_prozent: Decimal) -> Result<Decimal, Error> {
    Ok((bk_euro * satz_prozent / Decimal::ONE_HUNDRED).round_dp_with_strategy(2, RoundingStrategy::ToZero))
}

/// A Kappung or Mindestkirchensteuer of the Land (open point `kirchensteuer.kappung_mindestbetrag`).
pub fn kappung_pruefen(w: &Werte) -> Result<(), Error> {
    w.offen(
        "kirchensteuer.kappung_mindestbetrag",
        "A Kappung or Mindestkirchensteuer of the Land is not applied in payroll yet.",
        "Eine Kappung oder Mindestkirchensteuer des Landes wird in der Lohnabrechnung noch nicht angewandt.",
    )
}

/// The Kirchensteuer rate of a Land (`kirchensteuer.satz.<Land>`, percent). While the rate of
/// the year is only a proposal (kb lohn/werte-2027.md, "Kirchensteuer 2027") it is a Rückfrage:
/// the person confirms it once for the year and the Land, or enters the rate of their payroll.
pub fn kirchensteuersatz(w: &Werte, land: &str) -> Result<Decimal, Error> {
    let key = format!("kirchensteuer.satz.{land}");
    if let Some(v) = w.vorschlag(&key) {
        let name = LAENDER.iter().find(|l| l.0 == land).map_or(land, |l| l.1);
        let j = w.jahr;
        return Err(Error::new(
            Code::Validation,
            format!("The Kirchensteuerbeschlüsse for {j} are not published yet. The proposal is the rate of {} ({v} percent in {name}). Confirm the rate or enter the rate of your payroll.", j - 1),
        )
        .de(format!(
            "Die Kirchensteuerbeschlüsse für {j} sind noch nicht bekannt gemacht. Gerechnet wird mit dem Satz von {} ({v} Prozent in {name}). Bestätige den Satz oder trag den Satz deiner Lohnabrechnung ein.",
            j - 1
        ))
        .next(format!("Confirm the rate for {j} (payroll.confirm_kirchensteuer_rate with jahr {j} and satz {v}), then settle the month again."))
        .next_de(format!("Kirchensteuersatz für {j} bestätigen")));
    }
    w.d(&key)
}

/// The Länder by their two letters, for a person.
pub const LAENDER: [(&str, &str); 16] = [
    ("BW", "Baden-Württemberg"),
    ("BY", "Bayern"),
    ("BE", "Berlin"),
    ("BB", "Brandenburg"),
    ("HB", "Bremen"),
    ("HH", "Hamburg"),
    ("HE", "Hessen"),
    ("MV", "Mecklenburg-Vorpommern"),
    ("NI", "Niedersachsen"),
    ("NW", "Nordrhein-Westfalen"),
    ("RP", "Rheinland-Pfalz"),
    ("SL", "Saarland"),
    ("SN", "Sachsen"),
    ("ST", "Sachsen-Anhalt"),
    ("SH", "Schleswig-Holstein"),
    ("TH", "Thüringen"),
];

pub fn euro(cent: Decimal) -> Decimal {
    (cent / Decimal::ONE_HUNDRED).round_dp(2)
}
