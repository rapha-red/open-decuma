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
pub mod formular;
pub mod tarif;
pub mod veranlagung;

pub use rust_decimal::Decimal as Euro;

/// A point the engine does not decide: the case of the household is outside what the rules
/// settle. `sperrt` true: a value of the form depends on it (the Freigabe is refused); false: only
/// the estimate depends on it (the figure is labelled an estimate with this text). The texts
/// describe the household's case and never the state of our sources (ADR 0039).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Offen {
    pub code: &'static str,
    pub sperrt: bool,
    pub text: &'static str,
    pub text_en: &'static str,
}

pub(crate) const fn offen(code: &'static str, sperrt: bool, text: &'static str, text_en: &'static str) -> Offen {
    Offen {
        code,
        sperrt,
        text,
        text_en,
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
