//! The Feststellungserklärung of a Personengesellschaft, core path of the profit distribution (kb
//! jahresabschluss/feststellung-gewinnverteilung-personengesellschaft.md): GbR, OHG or KG with a few
//! natural persons as Gesellschafter, unchanged all year. Vorab first, the rest by the key; the
//! Sonderbereich (Sondervergütungen booked as expense of the Gesamthand come back as
//! Sonderbetriebseinnahme) per Beteiligter; Zeilen 103 to 106 (Anlage FE-G) or 73 to 76 (Anlage
//! FE-S); the sum of the Beteiligten equals the company to the cent; § 35 EStG percentages from the
//! general key. Everything outside the core path is a question (answerable by an Angabe) or a
//! limit (`grenze`: neutral refusal with a next step), never a silent value.

use decuma_core::{Betrag, Rechtsform};
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

/// § 4 Abs. 4a Satz 4 EStG: the Schuldzinsen up to this amount are never added back; above it the
/// product does not compute the addition for a Personengesellschaft (kb, Regel 7).
pub const SCHULDZINSEN_SOCKEL: Betrag = Betrag::from_parts(2050, 0, 0, false, 0);

/// How a payment of the Gesamthand to a Gesellschafter is classified (kb, Regel 4): asked, never
/// decided by the product.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Einordnung {
    /// Tätigkeitsvergütung, interest or rent without a basis in the Gesellschaftsvertrag.
    Sonderverguetung,
    /// A profit share in advance on the basis of the Gesellschaftsvertrag.
    Vorabverguetung,
    Entnahme,
}

/// Where the profit key comes from (§ 709 Abs. 3 BGB): agreed shares, agreed values of the
/// contributions, or equal shares the person confirmed after denying both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Herkunft {
    Gesellschaftsvertrag,
    Beitragswerte,
    GleicheAnteileBestaetigt,
}

#[derive(Clone, Debug, Default)]
pub struct Beteiligter {
    /// The key of the Gesellschafter in questions (`ergaenzung.<id>`).
    pub id: String,
    /// Weight in the general key (60, or 2 of 2 to 1).
    pub schluessel: Betrag,
    /// Vorabvergütung on the basis of the Gesellschaftsvertrag.
    pub vorab: Betrag,
    /// Saldo of the Sonderbereich: Sonderbetriebseinnahmen minus -ausgaben.
    pub sonder: Betrag,
    /// None: no Ergänzungsbilanz; Some(None): one exists, its result is not entered.
    pub ergaenzung: Option<Option<Betrag>>,
    pub kommanditist: bool,
}

#[derive(Clone, Debug)]
pub struct Zahlung {
    /// The key of the question (`zahlung.<Buchung>`).
    pub id: String,
    /// Index into the Beteiligten.
    pub an: usize,
    /// Booked as expense of the Gesamthand.
    pub betrag: Betrag,
    pub einordnung: Option<Einordnung>,
}

#[derive(Clone, Debug)]
pub struct Eingabe {
    pub rechtsform: Rechtsform,
    /// None: whether the company is gewerblich or freiberuflich is not stated.
    pub gewerblich: Option<bool>,
    pub bilanz: bool,
    /// Laufende Einkünfte of the Gesamthand as booked (after payments booked as expense).
    pub gesamthand: Betrag,
    /// None: no key entered.
    pub herkunft: Option<Herkunft>,
    pub beteiligte: Vec<Beteiligter>,
    pub zahlungen: Vec<Zahlung>,
    /// (all Schuldzinsen of the year, those for loans financing Anlagevermögen); None: not stated.
    pub schuldzinsen: Option<(Betrag, Betrag)>,
    /// A Gesellschafter joined or left in the year; None: not stated.
    pub wechsel: Option<bool>,
    /// From the recorded Gewerbesteuermessbescheid and Gewerbesteuerbescheid.
    pub messbetrag: Option<Betrag>,
    pub gewerbesteuer: Option<Betrag>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub enum Anlage {
    #[serde(rename = "FE-G")]
    FeG,
    #[serde(rename = "FE-S")]
    FeS,
}

impl Anlage {
    pub fn name(self) -> &'static str {
        match self {
            Anlage::FeG => "Anlage FE-G",
            Anlage::FeS => "Anlage FE-S",
        }
    }
    /// The lines of a Beteiligter for laufende Einkünfte, Ergänzung, Vorab and Sonderbereich (ELSTER
    /// Anleitung 2025: FE-G 103 to 106, FE-S 73 to 76; the company lines 3 to 7 in both).
    pub fn zeilen(self) -> [u32; 4] {
        match self {
            Anlage::FeG => [103, 104, 105, 106],
            Anlage::FeS => [73, 74, 75, 76],
        }
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Anteil {
    pub nr: u32,
    pub laufend: Betrag,
    pub ergaenzung: Betrag,
    pub vorab: Betrag,
    pub sonder: Betrag,
    pub einkuenfte: Betrag,
    /// § 35 Abs. 2 EStG: share of the Messbetrag in percent, two decimals; none for FE-S.
    #[serde(rename = "percent")]
    pub prozent: Option<Betrag>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Rechnung {
    pub anlage: Anlage,
    /// Zeilen 3 to 6/7 of the company: the sum of the Beteiligten per column.
    pub laufend: Betrag,
    pub ergaenzung: Betrag,
    pub vorab: Betrag,
    pub sonder: Betrag,
    #[serde(rename = "total")]
    pub summe: Betrag,
    pub anteile: Vec<Anteil>,
    /// Schuldzinsen without those for Anlagevermögen; up to the Sockel nothing is added back and
    /// Zeilen 75 to 88 stay empty.
    pub schuldzinsen_massgeblich: Option<Betrag>,
    /// § 4 Abs. 4a EStG: zero up to the Sockel; none above it (a limit) or while not stated.
    pub hinzurechnung_4_abs_4a: Option<Betrag>,
    /// Zeilen 75 to 88 of the Anlage FE-G need entries (only above the Sockel).
    pub angaben_schuldzinsen: bool,
    pub messbetrag: Option<Betrag>,
    pub gewerbesteuer: Option<Betrag>,
}

/// An open point: a question the person answers with an Angabe, or a limit of the core path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offen {
    pub schluessel: String,
    pub grenze: bool,
}

fn frage(k: impl Into<String>) -> Offen {
    Offen {
        schluessel: k.into(),
        grenze: false,
    }
}

fn grenze(k: impl Into<String>) -> Offen {
    Offen {
        schluessel: k.into(),
        grenze: true,
    }
}

/// Rounded to cents and always shown with two places (the form's percent field reads "60.00").
fn cent(b: Betrag) -> Betrag {
    let mut b = b.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    b.rescale(2);
    b
}

pub fn rechnen(e: &Eingabe) -> (Option<Rechnung>, Vec<Offen>) {
    let mut offen = vec![];
    // Kernpfad: GbR, OHG, KG (kb, first paragraph).
    if !matches!(e.rechtsform, Rechtsform::Gbr | Rechtsform::Ohg | Rechtsform::Kg) {
        return (None, vec![grenze("rechtsform")]);
    }
    // Regel 1: OHG and KG keep books; no Feststellung from an Einnahmenüberschussrechnung.
    if matches!(e.rechtsform, Rechtsform::Ohg | Rechtsform::Kg) && !e.bilanz {
        return (None, vec![grenze("euer_handelsgesellschaft")]);
    }
    let Some(gewerblich) = e.gewerblich else {
        return (None, vec![grenze("einkunftsart")]);
    };
    if e.beteiligte.len() < 2 {
        return (None, vec![grenze("beteiligte")]);
    }
    if e.wechsel.is_none() {
        offen.push(frage("gesellschafterwechsel"));
    } else if e.wechsel == Some(true) {
        offen.push(grenze("gesellschafterwechsel"));
    }
    // Regel 7.
    let massgeblich = e.schuldzinsen.map(|(alle, av)| alle - av);
    match massgeblich {
        None => offen.push(frage("schuldzinsen")),
        Some(m) if m > SCHULDZINSEN_SOCKEL => offen.push(grenze("schuldzinsen")),
        _ => {}
    }
    // Regel 4: Sondervergütungen come back with the recipient; any other payment booked as
    // expense of the Gesamthand is not a case of the core path.
    let mut sonder: Vec<Betrag> = e.beteiligte.iter().map(|b| b.sonder).collect();
    for z in &e.zahlungen {
        match z.einordnung {
            None => offen.push(frage(format!("zahlung.{}", z.id))),
            Some(Einordnung::Sonderverguetung) => sonder[z.an] += z.betrag,
            Some(_) => offen.push(grenze(format!("zahlung.{}", z.id))),
        }
    }
    for b in &e.beteiligte {
        if b.ergaenzung == Some(None) {
            offen.push(frage(format!("ergaenzung.{}", b.id)));
        }
    }
    let gewicht: Betrag = e.beteiligte.iter().map(|b| b.schluessel).sum();
    if e.herkunft.is_none() || gewicht <= Betrag::ZERO || e.beteiligte.iter().any(|b| b.schluessel < Betrag::ZERO) {
        offen.push(frage("gewinnverteilung"));
        return (None, offen);
    }
    // Regeln 5 and 6: Vorab first, the rest by the key; the last Beteiligter takes the cent rest
    // so the sum equals the company to the cent.
    let vorab: Betrag = e.beteiligte.iter().map(|b| b.vorab).sum();
    let rest = e.gesamthand - vorab;
    let mut verteilt = Betrag::ZERO;
    let n = e.beteiligte.len();
    let mut anteile = vec![];
    for (i, b) in e.beteiligte.iter().enumerate() {
        let laufend = if i + 1 == n {
            rest - verteilt
        } else {
            cent(rest * b.schluessel / gewicht)
        };
        verteilt += laufend;
        let ergaenzung = b.ergaenzung.flatten().unwrap_or_default();
        let einkuenfte = laufend + ergaenzung + b.vorab + sonder[i];
        // Regel 9: a loss share of a Kommanditist (§ 15a EStG).
        if b.kommanditist && (laufend < Betrag::ZERO || einkuenfte < Betrag::ZERO) {
            offen.push(grenze(format!("kommanditist_verlust.{}", b.id)));
        }
        anteile.push(Anteil {
            nr: i as u32 + 1,
            laufend,
            ergaenzung,
            vorab: b.vorab,
            sonder: sonder[i],
            einkuenfte,
            // Regel 8: the general key, Vorab and Sonderbereich left out.
            prozent: gewerblich.then(|| cent(b.schluessel * Betrag::ONE_HUNDRED / gewicht)),
        });
    }
    if gewerblich {
        if e.messbetrag.is_none() {
            offen.push(frage("messbescheid"));
        }
        if e.gewerbesteuer.is_none() {
            offen.push(frage("gewerbesteuerbescheid"));
        }
    }
    let spalte = |f: fn(&Anteil) -> Betrag| anteile.iter().map(f).sum::<Betrag>();
    let r = Rechnung {
        anlage: if gewerblich { Anlage::FeG } else { Anlage::FeS },
        laufend: spalte(|a| a.laufend),
        ergaenzung: spalte(|a| a.ergaenzung),
        vorab: spalte(|a| a.vorab),
        sonder: spalte(|a| a.sonder),
        summe: spalte(|a| a.einkuenfte),
        schuldzinsen_massgeblich: massgeblich,
        hinzurechnung_4_abs_4a: massgeblich.filter(|m| *m <= SCHULDZINSEN_SOCKEL).map(|_| Betrag::ZERO),
        angaben_schuldzinsen: massgeblich.is_some_and(|m| m > SCHULDZINSEN_SOCKEL),
        messbetrag: e.messbetrag.filter(|_| gewerblich),
        gewerbesteuer: e.gewerbesteuer.filter(|_| gewerblich),
        anteile,
    };
    (Some(r), offen)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sum of the Beteiligten equals the company to the cent, also for a key that does not divide.
    #[test]
    fn summe_gleich_gesellschaft_auf_den_cent() {
        let b = |id: &str| Beteiligter {
            id: id.into(),
            schluessel: Betrag::ONE,
            ..Default::default()
        };
        let e = Eingabe {
            rechtsform: Rechtsform::Gbr,
            gewerblich: Some(true),
            bilanz: false,
            gesamthand: "100.00".parse().unwrap(),
            herkunft: Some(Herkunft::Gesellschaftsvertrag),
            beteiligte: vec![b("a"), b("b"), b("c")],
            zahlungen: vec![],
            schuldzinsen: Some((Betrag::ZERO, Betrag::ZERO)),
            wechsel: Some(false),
            messbetrag: Some(Betrag::ZERO),
            gewerbesteuer: Some(Betrag::ZERO),
        };
        let (r, offen) = rechnen(&e);
        let r = r.unwrap();
        assert!(offen.is_empty());
        assert_eq!(r.summe, e.gesamthand);
        assert_eq!(r.anteile[2].laufend.to_string(), "33.34");
        assert_eq!(r.anteile[0].prozent.unwrap().to_string(), "33.33");
    }
}
