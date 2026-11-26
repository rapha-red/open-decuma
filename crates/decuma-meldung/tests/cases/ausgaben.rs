//! Runner of the domain `ausgaben` (Books 4 block 3): the Kleindifferenz offer; and the limits of
//! the rule data `grenze` `gwg` for the catalog runner of `jahresabschluss`.

use decuma_buchhaltung::anlage::{Grenzen, Rundung, Wahl};
use decuma_core::Betrag;
use decuma_regelwerk::Art;
use serde::Deserialize;

use crate::regeln::Regeln;
use crate::{Fall, Gedeckt};

/// The limits of the rule data `grenze` `gwg`.
pub fn grenzen(r: &Regeln) -> Grenzen {
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Grenze && k == "gwg")
        .expect("grenze gwg");
    let g = |s: &str| -> Betrag {
        v.as_array().unwrap().iter().find(|e| e["key"] == s).unwrap()["amount"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    };
    let rundung = v
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == "rundung_fuenftel")
        .unwrap()["wert"]
        .as_str()
        .and_then(Rundung::aus)
        .unwrap();
    Grenzen {
        aufwand: g("aufwand"),
        gwg: g("gwg"),
        sammelposten: g("sammelposten"),
        rundung,
    }
}

pub fn wahl(s: &str) -> Option<Wahl> {
    match s.to_lowercase().as_str() {
        "sofortabzug" => Some(Wahl::Sofortabzug),
        "sammelposten" => Some(Wahl::Sammelposten),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rest {
    #[serde(rename = "remainder")]
    rest: Betrag,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Angebot {
    angebot: bool,
}

fn kleindifferenz(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    let g: Rest = crate::gegeben(f)?;
    let e: Angebot = crate::erwartet(f)?;
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Grenze && k == "kleindifferenz")
        .ok_or("grenze kleindifferenz")?;
    let grenze: Betrag = v[0]["amount"].as_str().ok_or("betrag")?.parse().map_err(|_| "betrag")?;
    let ist = decuma_buchhaltung::ausgaben::rest_erlassen_anbieten(g.rest, grenze);
    if ist == e.angebot {
        Ok(Gedeckt::new())
    } else {
        Err(format!("offer {ist}, expected {}", e.angebot))
    }
}

pub fn fall(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    kleindifferenz(f, r)
}
