//! The Steuernummer in the ELSTER format (13 digits) from the way the Bescheid writes it and the Land
//! of the Finanzamt, and the formal checks of the 13 digits (kb foundation/steuernummer-elster-format.md;
//! ELSTER, Prüfung der Steuer- und Steueridentifikationsnummer, Stand 02.09.2026, Kapitel 3 to 5,
//! https://download.elster.de/download/schnittstellen/Pruefung_der_Steuer_und_Steueridentifikatsnummer.pdf,
//! retrieved 2026-11-25). The Prüfziffer is left to the official check. The Bundesfinanzamtsnummer must
//! be in the list of the Finanzämter supported by ELSTER, test Finanzämter included (rule data
//! `verwaltung finanzaemter`, written by scripts/finanzaemter.py from the standalone ELSTER download).

use decuma_commands::{Command, Ctx, Error, Kind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A Finanzamt supported by ELSTER: its Bundesfinanzamtsnummer and its name in the exact wording.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "TaxOffice")]
pub struct Finanzamt {
    #[serde(rename = "bufa_number", alias = "schluessel")]
    pub bufa: String,
    pub name: String,
    /// A test Finanzamt of ELSTER (only for test filings).
    #[serde(default)]
    pub test: bool,
}

/// The Finanzämter of the newest rule data `verwaltung finanzaemter` (the current list, not a version
/// per day); empty without that rule data.
pub async fn finanzaemter(ctx: &mut Ctx) -> Result<Vec<Finanzamt>, Error> {
    let inhalt: Option<Value> = sqlx::query_scalar(
        "select inhalt from regelwerk_version where art = 'verwaltung' and kennung = 'finanzaemter' order by gueltig_ab desc limit 1",
    )
    .fetch_optional(ctx.db())
    .await?;
    Ok(inhalt
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Leer {}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "TaxOfficeList")]
pub struct Liste {
    pub tax_offices: Vec<Finanzamt>,
}

pub struct TaxOfficeList;

impl Command for TaxOfficeList {
    const NAME: &'static str = "tax_office.list";
    const DESCRIPTION: &'static str = "The Finanzämter supported by ELSTER: Bundesfinanzamtsnummer and name in the exact wording, test Finanzämter marked; source and data date in the rule data verwaltung finanzaemter.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Liste;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Liste, Error> {
        Ok(Liste {
            tax_offices: finanzaemter(ctx).await?,
        })
    }
}

/// One Land of the rule data `verwaltung steuernummer`.
#[derive(Clone, Debug)]
pub struct Land {
    /// The code of the Land (BW, BY, ...), as `fristen::Land` serialises it.
    pub kennung: String,
    /// The Landesnummer put before the Finanzamtsnummer of the Bescheid.
    pub vorsatz: String,
    /// The ways the Bescheid writes the number (F, B, U, P, a literal 0, separators).
    pub schreibweisen: Vec<String>,
    /// The Bezirk is 100 or more.
    pub bezirk_ab_100: bool,
}

pub fn regeln(eintraege: &[Value]) -> Vec<Land> {
    eintraege
        .iter()
        .filter_map(|e| {
            Some(Land {
                kennung: e["schluessel"].as_str()?.into(),
                vorsatz: e["vorsatz"].as_str()?.into(),
                schreibweisen: [e["schreibweise"].as_str(), e["auch"].as_str()]
                    .into_iter()
                    .flatten()
                    .map(String::from)
                    .collect(),
                bezirk_ab_100: e["bezirk_ab_100"].as_bool() == Some(true),
            })
        })
        .collect()
}

/// Why no 13-digit number results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fehler {
    /// The same way of writing holds in several Länder: the Land of the Finanzamt decides.
    OhneLand,
    /// The Bescheid leaves out the Finanzamt: its Bundesfinanzamtsnummer (from the list) or the
    /// 13-digit number is needed.
    OhneFinanzamt,
    /// The digits do not fit the way the Land writes it.
    Schreibweise,
    /// A formal rule of Kapitel 5 fails.
    Formal(&'static str),
}

impl Fehler {
    /// The question or reason in German, for a refusal.
    pub fn text(&self) -> String {
        match self {
            Fehler::OhneLand => "Für die Steuernummer fehlt das Bundesland des Finanzamts; dieselbe Schreibweise gilt in mehreren Ländern.".into(),
            Fehler::OhneFinanzamt => "Die Steuernummer nennt kein Finanzamt; gib das Finanzamt (Bundesfinanzamtsnummer) oder die 13-stellige Steuernummer an.".into(),
            Fehler::Schreibweise => "Die Steuernummer passt nicht zur Schreibweise auf den Bescheiden des Landes.".into(),
            Fehler::Formal(g) => format!("Die Steuernummer ist im ELSTER-Format nicht gültig: {g}."),
        }
    }
}

/// The 13-digit number: a number of 13 digits is taken as it is, else the Bescheid's way of the
/// Land is read (`land`: its code), or with the Bundesfinanzamtsnummer `bufa` a number without
/// Finanzamt (`BBB/UUUUP`). Every result passes [`pruefen`] against the list `fa`.
pub fn elster(
    eingabe: &str,
    land: Option<&str>,
    bufa: Option<&str>,
    r: &[Land],
    fa: &[Finanzamt],
) -> Result<String, Fehler> {
    if eingabe
        .chars()
        .any(|c| !c.is_ascii_digit() && !matches!(c, '/' | ' ' | '-'))
    {
        return Err(Fehler::Schreibweise);
    }
    let z: String = eingabe.chars().filter(char::is_ascii_digit).collect();
    if z.len() == 13 {
        pruefen(&z, r, fa)?;
        return Ok(z);
    }
    let l = land.and_then(|k| r.iter().find(|l| l.kennung == k));
    if let Some(b) = bufa.filter(|b| b.len() == 4 && b.bytes().all(|x| x.is_ascii_digit())) {
        // Bezirk, Unterscheidungsnummer and Prüfziffer without the Finanzamt: eight digits.
        if z.len() == 8 && l.is_none_or(|l| b.starts_with(&l.vorsatz)) {
            let nr = format!("{b}0{z}");
            pruefen(&nr, r, fa)?;
            return Ok(nr);
        }
    }
    let Some(l) = l else {
        return Err(Fehler::OhneLand);
    };
    let mut ohne_finanzamt = false;
    for s in &l.schreibweisen {
        let muster: Vec<char> = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        if muster.len() == z.len() {
            let (mut fa, mut rest) = (String::new(), String::new());
            let mut passt = true;
            for (m, c) in muster.iter().zip(z.chars()) {
                match m {
                    'F' => fa.push(c),
                    '0' => passt &= c == '0',
                    _ => rest.push(c),
                }
            }
            if passt {
                let nr = format!("{}{fa}0{rest}", l.vorsatz);
                if nr.len() != 13 {
                    return Err(Fehler::Schreibweise);
                }
                pruefen(&nr, r, fa)?;
                return Ok(nr);
            }
        }
        ohne_finanzamt |= muster.iter().filter(|m| !matches!(m, 'F' | '0')).count() == z.len();
    }
    Err(if ohne_finanzamt {
        Fehler::OhneFinanzamt
    } else {
        Fehler::Schreibweise
    })
}

/// The formal checks of Kapitel 5: 13 digits, the fifth is 0, the Bundesfinanzamtsnummer belongs to a
/// Land, the Bezirk is not 000, 998 or 999 (Nordrhein-Westfalen: four digits, not 0000, 0998, 0999,
/// and the Unterscheidungsnummer with the Prüfziffer above 0009), and at least 100 where every Land
/// of the Bundesfinanzamtsnummer requires it; the Bundesfinanzamtsnummer is in the list `fa` (not
/// checked when the list is empty).
pub fn pruefen(nr: &str, r: &[Land], fa: &[Finanzamt]) -> Result<(), Fehler> {
    if nr.len() != 13 || !nr.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Fehler::Formal("13 Ziffern"));
    }
    if &nr[4..5] != "0" {
        return Err(Fehler::Formal("die fünfte Stelle ist 0"));
    }
    if !fa.is_empty() && !fa.iter().any(|f| f.bufa == nr[..4]) {
        return Err(Fehler::Formal("die Bundesfinanzamtsnummer steht nicht in der Liste der Finanzämter"));
    }
    // The Länder whose Landesnummer and Finanzamtsnummer make these four digits.
    let laender: Vec<&Land> = r
        .iter()
        .filter(|l| {
            nr.starts_with(&l.vorsatz)
                && l.schreibweisen
                    .first()
                    .is_some_and(|s| s.matches('F').count() + l.vorsatz.len() == 4)
        })
        .collect();
    if laender.is_empty() {
        return Err(Fehler::Formal("die Bundesfinanzamtsnummer gehört zu keinem Land"));
    }
    if laender.iter().all(|l| l.kennung == "NW") {
        if matches!(&nr[5..9], "0000" | "0998" | "0999") {
            return Err(Fehler::Formal("unzulässiger Bezirk"));
        }
        if &nr[9..13] <= "0009" {
            return Err(Fehler::Formal("unzulässige Unterscheidungsnummer"));
        }
        return Ok(());
    }
    let bezirk = &nr[5..8];
    if matches!(bezirk, "000" | "998" | "999") || (laender.iter().all(|l| l.bezirk_ab_100) && bezirk < "100") {
        return Err(Fehler::Formal("unzulässiger Bezirk"));
    }
    Ok(())
}
