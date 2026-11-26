//! The size class of a Kapitalgesellschaft (§§ 267, 267a HGB; kb legal/groessenklassen-hgb.md,
//! "Schwellenwerte"): a class is kept by whoever does not exceed at least two of its three marks;
//! the consequence of crossing needs two consecutive Stichtage (§ 267 Abs. 4 Satz 1 HGB), after a
//! foundation the first Stichtag decides (Satz 2). Pure; the thresholds are rule data.

use decuma_core::Betrag;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "GroesseKlasse")]
#[serde(rename_all = "snake_case")]
pub enum Klasse {
    Kleinst,
    Klein,
    Mittelgross,
    Gross,
}

/// The marks at one Stichtag.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "GroesseMerkmale")]
pub struct Merkmale {
    /// Aktiva A to E, without a Fehlbetrag under § 268 Abs. 3 HGB (§ 267 Abs. 4a HGB).
    pub bilanzsumme: Betrag,
    /// Of the twelve months before the Stichtag.
    pub umsatzerloese: Betrag,
    /// Yearly average (§ 267 Abs. 5 HGB).
    #[serde(rename = "employee")]
    pub arbeitnehmer: Betrag,
}

/// Thresholds of a class (rule data `abschluss` `groessenklassen`).
#[derive(Clone, Copy, Debug)]
pub struct Schwelle {
    pub bilanzsumme: Betrag,
    pub umsatzerloese: Betrag,
    pub arbeitnehmer: Betrag,
}

#[derive(Clone)]
pub struct Schwellen {
    pub kleinst: Schwelle,
    pub klein: Schwelle,
    pub mittelgross: Schwelle,
}

impl Schwellen {
    pub fn aus(e: &[Value]) -> Option<Self> {
        let s = |k: &str| -> Option<Schwelle> {
            let e = e.iter().find(|e| e["schluessel"] == k)?;
            let b = |f: &str| e[f].as_str()?.parse().ok();
            Some(Schwelle {
                bilanzsumme: b("bilanzsumme")?,
                umsatzerloese: b("umsatzerloese")?,
                arbeitnehmer: b("arbeitnehmer")?,
            })
        };
        Some(Schwellen {
            kleinst: s("kleinst")?,
            klein: s("klein")?,
            mittelgross: s("mittelgross")?,
        })
    }
}

/// At least two of the three marks do not exceed the threshold ("nicht überschreiten").
fn haelt(m: &Merkmale, s: &Schwelle) -> bool {
    [
        m.bilanzsumme <= s.bilanzsumme,
        m.umsatzerloese <= s.umsatzerloese,
        m.arbeitnehmer <= s.arbeitnehmer,
    ]
    .iter()
    .filter(|x| **x)
    .count()
        >= 2
}

/// The class the marks of one Stichtag point to.
pub fn am_stichtag(m: &Merkmale, s: &Schwellen) -> Klasse {
    if haelt(m, &s.kleinst) {
        Klasse::Kleinst
    } else if haelt(m, &s.klein) {
        Klasse::Klein
    } else if haelt(m, &s.mittelgross) {
        Klasse::Mittelgross
    } else {
        Klasse::Gross
    }
}

/// The class of the year and, when the Stichtag of the year points to a larger class for the first
/// time, that class (the consequence follows only when the next Stichtag repeats it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Bestimmung {
    pub klasse: Klasse,
    pub ueberschritten: Option<Klasse>,
}

/// `vorjahr`: the marks of the previous Stichtag, None after a foundation (the first Stichtag
/// decides). `bisher`: the class of the previous year. Err: the two Stichtage differ and the class
/// of the previous year is unknown (a Rückfrage).
pub fn bestimmen(
    vorjahr: Option<&Merkmale>,
    jahr: &Merkmale,
    bisher: Option<Klasse>,
    s: &Schwellen,
) -> Result<Bestimmung, &'static str> {
    let jetzt = am_stichtag(jahr, s);
    let Some(v) = vorjahr else {
        return Ok(Bestimmung {
            klasse: jetzt,
            ueberschritten: None,
        });
    };
    let vor = am_stichtag(v, s);
    if vor == jetzt {
        return Ok(Bestimmung {
            klasse: jetzt,
            ueberschritten: None,
        });
    }
    let klasse = bisher.ok_or("groessenklasse_vorjahr")?;
    Ok(Bestimmung {
        klasse,
        ueberschritten: (jetzt > klasse).then_some(jetzt),
    })
}

/// The yearly average of employees: a quarter of those employed on 31 March, 30 June, 30 September
/// and 31 December, without apprentices (§ 267 Abs. 5 HGB).
pub fn arbeitnehmer(quartale: [Betrag; 4]) -> Betrag {
    quartale.iter().copied().sum::<Betrag>() / Betrag::from(4)
}
