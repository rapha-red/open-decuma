//! Runner of the domain `kleinunternehmer`: a Gesamtumsatz (vereinnahmte Entgelte, § 19 Abs. 2
//! UStG) against the limits of the rule data, with the warnings the threshold watch gives.

use decuma_buchhaltung::kleinunternehmer::{Lage, lage};
use decuma_core::Betrag;
use serde::Deserialize;

use crate::regeln::Regeln;
use crate::{Fall, Gedeckt};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Gegeben {
    /// The Gesamtumsatz of the running year after the payment.
    gesamtumsatz: Betrag,
    /// The Gesamtumsatz of the previous year, checked at the first revenue of the year.
    #[serde(default)]
    gesamtumsatz_vorjahr: Option<Betrag>,
    /// The business began in the running year.
    #[serde(default)]
    gruendungsjahr: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Erwartet {
    /// The warning codes, in the order the watch gives them.
    #[serde(rename = "warnings")]
    warnungen: Vec<String>,
}

pub fn fall(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    let g: Gegeben = crate::gegeben(f)?;
    let e: Erwartet = crate::erwartet(f)?;
    let prozent = decuma_buchhaltung::Grenzen::default().ku_warnung_prozent;
    let mut gedeckt = Gedeckt::new();
    let mut warnungen = vec![];
    if let Some(v) = g.gesamtumsatz_vorjahr {
        gedeckt.insert("grenze.kleinunternehmer.vorjahr".into());
        if lage(v, r.grenzen.vorjahr, None).is_some() {
            warnungen.push("kleinunternehmer_prior_year".to_string());
        }
    }
    let (grenze, art) = r.grenzen.des_jahres(g.gruendungsjahr);
    gedeckt.insert(format!("grenze.kleinunternehmer.{art}"));
    match lage(g.gesamtumsatz, grenze, Some(prozent)) {
        Some(Lage::Ueberschritten) => warnungen.push("kleinunternehmer_limit_exceeded".into()),
        Some(Lage::Nah) => warnungen.push("kleinunternehmer_limit_near".into()),
        None => {}
    }
    if warnungen != e.warnungen {
        return Err(format!(
            "warnings {warnungen:?}, expected {:?} (limit {grenze}, {art})",
            e.warnungen
        ));
    }
    Ok(gedeckt)
}
