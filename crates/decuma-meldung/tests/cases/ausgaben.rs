//! Runner of the domain `ausgaben` (Books 4 block 3): geringwertige Wirtschaftsgüter and the
//! Sammelposten against the limits of the rule data (`grenze` `gwg`), `decuma_buchhaltung::anlage`.

use decuma_buchhaltung::anlage::{self, Behandlung, Grenzen, Wahl};
use decuma_core::Betrag;
use decuma_regelwerk::Art;
use serde::Deserialize;

use crate::regeln::Regeln;
use crate::{Fall, Gedeckt};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Gegeben {
    /// Anschaffungskosten without deductible Vorsteuer.
    netto: Betrag,
    /// The choice of the year: sofortabzug or sammelposten; none: not chosen yet.
    #[serde(default)]
    wahl: Option<String>,
    /// For a pool: the year of formation and the year whose dissolution is expected.
    #[serde(default)]
    jahre: Option<(i32, i32)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Erwartet {
    /// aufwand, gwg, sammelposten, anlage or rueckfrage (the choice of the year is asked).
    behandlung: String,
    #[serde(default)]
    aufloesung: Option<Betrag>,
    #[serde(default)]
    buchwert: Option<Betrag>,
}

/// The limits of the rule data `grenze` `gwg`.
pub fn grenzen(r: &Regeln) -> Grenzen {
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Grenze && k == "gwg")
        .expect("grenze gwg");
    let g = |s: &str| -> Betrag {
        v.as_array().unwrap().iter().find(|e| e["schluessel"] == s).unwrap()["betrag"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    };
    Grenzen {
        aufwand: g("aufwand"),
        gwg: g("gwg"),
        sammelposten: g("sammelposten"),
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
    let grenze: Betrag = v[0]["betrag"].as_str().ok_or("betrag")?.parse().map_err(|_| "betrag")?;
    let ist = decuma_buchhaltung::ausgaben::rest_erlassen_anbieten(g.rest, grenze);
    if ist == e.angebot {
        Ok(Gedeckt::new())
    } else {
        Err(format!("offer {ist}, expected {}", e.angebot))
    }
}

pub fn fall(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    if f.id.starts_with("ausgaben.kleindifferenz.") {
        return kleindifferenz(f, r);
    }
    let g: Gegeben = crate::gegeben(f)?;
    let e: Erwartet = crate::erwartet(f)?;
    let gr = grenzen(r);
    let ist = match anlage::einordnen(g.netto, g.wahl.as_deref().and_then(wahl), &gr) {
        Ok(Behandlung::Aufwand) => "aufwand",
        Ok(Behandlung::Gwg) => "gwg",
        Ok(Behandlung::Sammelposten) => "sammelposten",
        Ok(Behandlung::Anlage) => "anlage",
        Err(_) => "rueckfrage",
    };
    let mut diff = vec![];
    if ist != e.behandlung {
        diff.push(format!("treatment {ist}, expected {}", e.behandlung));
    }
    if let Some((bildung, jahr)) = g.jahre {
        let a = anlage::aufloesung(g.netto, bildung, jahr);
        let w = anlage::buchwert(g.netto, bildung, jahr);
        if (Some(a), Some(w)) != (e.aufloesung, e.buchwert) {
            diff.push(format!(
                "dissolution {a}, book value {w}, expected {:?} {:?}",
                e.aufloesung, e.buchwert
            ));
        }
    }
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}
