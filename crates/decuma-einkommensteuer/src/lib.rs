//! Einkommensteuer engine (issue #130, ADR 0037): a pure function of the household's Angaben and
//! the rule data of the Veranlagungsjahr. No clock, no database, decimal arithmetic, rounding only
//! where the statute rounds. The building blocks are public so that the case catalog
//! (`tests/cases/katalog/einkommensteuer/`) runs them directly; `veranlagung::veranlagen` composes
//! them in the order of R 2 EStR.
//!
//! Rules come from the kb documents `einkommensteuer/*.md` named on each function and from the rule
//! data `regelwerk/einkommensteuer-veranlagung-<jahr>-01-01.toml`; nothing is a constant here.

use std::collections::BTreeMap;

use rust_decimal::{Decimal, RoundingStrategy};
use serde::Serialize;
use serde_json::Value;

pub mod abzuege;
pub mod anlagen;
pub mod betriebsausgaben;
pub mod estimate;
pub mod formular;
pub mod interview;
pub mod kapital;
pub mod taetigkeit;
pub mod tarif;
pub mod veranlagung;

pub use rust_decimal::Decimal as Euro;

/// What an open point withholds (catalog rule: a point that can move an amount by more than one
/// euro is a refusal or a Rückfrage, never a computed figure; pure rounding points are no open
/// points but configured rules of the rule data).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OffenArt {
    /// A value of the form depends on it: the Freigabe is refused.
    Freigabe,
    /// The estimate depends on it: no tax figure is shown as a result.
    Schaetzung,
    /// A question to the person; until it is answered the part it touches is not computed.
    Rueckfrage,
    /// The entry touches a topic that depends on the facts of the case; computed as stated.
    Fachlich,
    /// A topic Decuma does not compute yet: the person enters its lines herself, the estimate leaves
    /// it out and says so.
    NotComputed,
}

// Internal: ADR 0039
/// A point the engine does not decide. The texts describe the household's case and never the state
/// of our sources.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Offen {
    pub code: &'static str,
    pub art: OffenArt,
    pub text: &'static str,
    pub text_en: &'static str,
    /// The Person it belongs to (index), where it touches only her Meldung.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<usize>,
}

impl Offen {
    pub fn fuer(mut self, person: usize) -> Self {
        self.person = Some(person);
        self
    }
    /// Refuses the Freigabe.
    pub fn sperrt(&self) -> bool {
        self.art == OffenArt::Freigabe
    }
    /// Withholds a figure (everything but a plain Fachlich flag): the engine does not decide it.
    pub fn haelt_zurueck(&self) -> bool {
        self.art != OffenArt::Fachlich
    }
    /// Withholds the estimate shown to the person; a topic not computed only shortens it ("Schätzung
    /// ohne Anlage KAP").
    pub fn withholds_estimate(&self) -> bool {
        self.haelt_zurueck() && self.art != OffenArt::NotComputed
    }
}

pub(crate) const fn offen(code: &'static str, art: OffenArt, text: &'static str, text_en: &'static str) -> Offen {
    Offen {
        code,
        art,
        text,
        text_en,
        person: None,
    }
}

/// Rule data missing for the year (a programming or configuration error, never a tax answer).
#[derive(Debug)]
pub struct Fehlt(pub String);

impl std::fmt::Display for Fehlt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no rule data {} for this Veranlagungsjahr", self.0)
    }
}

/// The parameters of one Veranlagungsjahr: the entries of the rule data version, by `schluessel`.
#[derive(Clone, Debug, Default)]
pub struct Parameter {
    pub jahr: i32,
    werte: BTreeMap<String, Value>,
}

impl Parameter {
    /// From the `inhalt` of a rule data version (the array of its entries).
    pub fn aus_inhalt(jahr: i32, inhalt: &Value) -> Self {
        let werte = inhalt
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| Some((e.get("schluessel")?.as_str()?.to_string(), e.get("wert")?.clone())))
            .collect();
        Self { jahr, werte }
    }
    pub fn wert(&self, gruppe: &str, feld: &str) -> Result<&Value, Fehlt> {
        self.werte
            .get(gruppe)
            .and_then(|g| if feld.is_empty() { Some(g) } else { g.get(feld) })
            .ok_or_else(|| Fehlt(format!("{gruppe}.{feld}")))
    }
    pub fn d(&self, gruppe: &str, feld: &str) -> Result<Decimal, Fehlt> {
        let v = self.wert(gruppe, feld)?;
        match v {
            Value::String(s) => s.parse().ok(),
            Value::Number(n) => n.to_string().parse().ok(),
            _ => None,
        }
        .ok_or_else(|| Fehlt(format!("{gruppe}.{feld}")))
    }
    pub fn liste(&self, gruppe: &str, feld: &str) -> Result<Vec<Decimal>, Fehlt> {
        self.wert(gruppe, feld)?
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str()?.parse().ok()).collect())
            .ok_or_else(|| Fehlt(format!("{gruppe}.{feld}")))
    }
}

/// Down to full euro (§ 32a Abs. 1 Satz 1 and 6 EStG and every other "abrunden").
pub fn euro_ab(x: Decimal) -> Decimal {
    x.round_dp_with_strategy(0, RoundingStrategy::ToNegativeInfinity)
}

/// Down to the cent ("Bruchteile eines Cents bleiben außer Ansatz", § 4 SolZG).
pub fn cent_ab(x: Decimal) -> Decimal {
    x.round_dp_with_strategy(2, RoundingStrategy::ToNegativeInfinity)
}

/// To the cent, half away from zero: products of a typed amount and a rate where no rule rounds.
pub fn cent(x: Decimal) -> Decimal {
    x.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

pub(crate) fn dec(n: i64) -> Decimal {
    Decimal::from(n)
}

/// A rounding the statute leaves open, by the configured rule of the rule data (entry `rundung`,
/// one named variant of the case catalog per point): `cent`/`centgenau` to the cent,
/// `volle_euro_abgerundet`/`volle_euro_abgeschnitten` down, `volle_euro_aufgerundet` up.
pub fn runde(p: &Parameter, punkt: &str, x: Decimal) -> Result<Decimal, Fehlt> {
    Ok(match regel(p, punkt)?.as_str() {
        "cent" | "centgenau" => cent_ab(x),
        "volle_euro_abgerundet" | "volle_euro_abgeschnitten" => euro_ab(x),
        "volle_euro_aufgerundet" => x.round_dp_with_strategy(0, RoundingStrategy::ToPositiveInfinity),
        _ => return Err(Fehlt(format!("rundung.{punkt}"))),
    })
}

/// The configured rule of a rounding point (its variant name in the case catalog).
pub fn regel(p: &Parameter, punkt: &str) -> Result<String, Fehlt> {
    p.wert("rundung", punkt)?
        .as_str()
        .map(String::from)
        .ok_or_else(|| Fehlt(format!("rundung.{punkt}")))
}
