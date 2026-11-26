//! The condition language of Regeln and of the Freigaberichtlinie (ADR 0010, 0030): a small typed
//! expression over a flat set of named fields. Deterministic; a missing value makes a comparison
//! false.

use std::str::FromStr;

use decuma_core::Betrag;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Code, Error};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Feldtyp {
    Text,
    Betrag,
    Datum,
    Id,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Gleich,
    Ungleich,
    Kleiner,
    KleinerGleich,
    Groesser,
    GroesserGleich,
    Enthaelt,
    BeginntMit,
    EinesVon,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum Bedingung {
    Alle {
        #[serde(rename = "all")]
        alle: Vec<Bedingung>,
    },
    Eines {
        eines: Vec<Bedingung>,
    },
    Nicht {
        nicht: Box<Bedingung>,
    },
    Vergleich {
        feld: String,
        op: Op,
        wert: Value,
    },
}

fn invalid(en: String, de: String) -> Error {
    Error::new(Code::Validation, en)
        .de(de)
        .next("Use a field and an operator that event.types lists for this event type.")
        .next_de("Nimm ein Feld und einen Vergleich, die die Liste der Ereignistypen (event.types) für diesen Ereignistyp nennt.")
}

fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

impl Bedingung {
    /// Checks fields, operators and values against the typed fields of a trigger.
    pub fn pruefen(&self, felder: &[(&str, Feldtyp)]) -> Result<(), Error> {
        match self {
            Bedingung::Alle { alle: v } | Bedingung::Eines { eines: v } => v.iter().try_for_each(|b| b.pruefen(felder)),
            Bedingung::Nicht { nicht } => nicht.pruefen(felder),
            Bedingung::Vergleich { feld, op, wert } => {
                let Some((_, typ)) = felder.iter().find(|(n, _)| n == feld) else {
                    let known: Vec<_> = felder.iter().map(|(n, _)| *n).collect();
                    return Err(invalid(
                        format!("unknown field {feld:?}; known: {}", known.join(", ")),
                        format!("Unbekanntes Feld {feld:?}; bekannt: {}", known.join(", ")),
                    ));
                };
                let geordnet = matches!(op, Op::Kleiner | Op::KleinerGleich | Op::Groesser | Op::GroesserGleich);
                let textop = matches!(op, Op::Enthaelt | Op::BeginntMit);
                if (geordnet && !matches!(typ, Feldtyp::Betrag | Feldtyp::Datum)) || (textop && *typ != Feldtyp::Text) {
                    return Err(invalid(
                        format!("the operator {op:?} does not apply to the field {feld:?}"),
                        format!("Der Vergleich {op:?} passt nicht zum Feld {feld:?}."),
                    ));
                }
                let werte: Vec<&Value> = match (op, wert) {
                    (Op::EinesVon, Value::Array(a)) => a.iter().collect(),
                    (Op::EinesVon, _) => {
                        return Err(invalid(
                            format!("eines_von on {feld:?} takes a list"),
                            format!("eines_von bei {feld:?} braucht eine Liste."),
                        ));
                    }
                    (_, w) => vec![w],
                };
                for w in werte {
                    let ok = match (typ, as_text(w)) {
                        (_, None) => false,
                        (Feldtyp::Betrag, Some(t)) => Betrag::from_str(&t).is_ok(),
                        (Feldtyp::Datum, Some(t)) => chrono::NaiveDate::from_str(&t).is_ok(),
                        _ => true,
                    };
                    if !ok {
                        return Err(invalid(
                            format!("the value for {feld:?} is not a {typ:?}"),
                            format!("Der Wert für {feld:?} ist kein {typ:?}."),
                        ));
                    }
                }
                Ok(())
            }
        }
    }

    /// Whether the condition compares the field anywhere.
    pub fn nennt(&self, feld: &str) -> bool {
        match self {
            Bedingung::Alle { alle: v } | Bedingung::Eines { eines: v } => v.iter().any(|b| b.nennt(feld)),
            Bedingung::Nicht { nicht } => nicht.nennt(feld),
            Bedingung::Vergleich { feld: f, .. } => f == feld,
        }
    }

    /// Whether the condition holds for the values (the fields of `felder`, as JSON).
    pub fn gilt(&self, werte: &Map<String, Value>, felder: &[(&str, Feldtyp)]) -> bool {
        match self {
            Bedingung::Alle { alle } => alle.iter().all(|b| b.gilt(werte, felder)),
            Bedingung::Eines { eines } => eines.iter().any(|b| b.gilt(werte, felder)),
            Bedingung::Nicht { nicht } => !nicht.gilt(werte, felder),
            Bedingung::Vergleich { feld, op, wert } => {
                let typ = felder
                    .iter()
                    .find(|(n, _)| n == feld)
                    .map_or(Feldtyp::Text, |(_, t)| *t);
                let Some(ist) = werte.get(feld).and_then(as_text) else {
                    return false;
                };
                let cmp = |soll: &Value| -> Option<std::cmp::Ordering> {
                    let soll = as_text(soll)?;
                    match typ {
                        Feldtyp::Betrag => Some(Betrag::from_str(&ist).ok()?.cmp(&Betrag::from_str(&soll).ok()?)),
                        Feldtyp::Datum => Some(
                            chrono::NaiveDate::from_str(&ist)
                                .ok()?
                                .cmp(&chrono::NaiveDate::from_str(&soll).ok()?),
                        ),
                        Feldtyp::Text => Some(ist.to_lowercase().cmp(&soll.to_lowercase())),
                        Feldtyp::Id => Some(ist.cmp(&soll)),
                    }
                };
                use std::cmp::Ordering::*;
                match op {
                    Op::Gleich => cmp(wert) == Some(Equal),
                    Op::Ungleich => cmp(wert).is_some_and(|o| o != Equal),
                    Op::Kleiner => cmp(wert) == Some(Less),
                    Op::KleinerGleich => matches!(cmp(wert), Some(Less | Equal)),
                    Op::Groesser => cmp(wert) == Some(Greater),
                    Op::GroesserGleich => matches!(cmp(wert), Some(Greater | Equal)),
                    Op::Enthaelt => as_text(wert).is_some_and(|w| ist.to_lowercase().contains(&w.to_lowercase())),
                    Op::BeginntMit => as_text(wert).is_some_and(|w| ist.to_lowercase().starts_with(&w.to_lowercase())),
                    Op::EinesVon => wert.as_array().is_some_and(|a| a.iter().any(|w| cmp(w) == Some(Equal))),
                }
            }
        }
    }

    /// The condition in words, for the sentence of a Regel; `feld` names a field in words.
    pub fn satz(&self, sp: crate::Sprache, feld: &dyn Fn(&str) -> String) -> String {
        let (und, oder, nicht) = match sp {
            crate::Sprache::De => (" und ", " oder ", "nicht "),
            crate::Sprache::En => (" and ", " or ", "not "),
        };
        match self {
            Bedingung::Alle { alle } => alle.iter().map(|b| b.satz(sp, feld)).collect::<Vec<_>>().join(und),
            Bedingung::Eines { eines } => format!(
                "({})",
                eines.iter().map(|b| b.satz(sp, feld)).collect::<Vec<_>>().join(oder)
            ),
            Bedingung::Nicht { nicht: n } => format!("{nicht}{}", n.satz(sp, feld)),
            Bedingung::Vergleich { feld: f, op, wert } => {
                let w = match wert {
                    Value::Array(a) => a.iter().filter_map(as_text).collect::<Vec<_>>().join(", "),
                    w => as_text(w).unwrap_or_default(),
                };
                let (en, de) = match op {
                    Op::Gleich => ("is", "ist"),
                    Op::Ungleich => ("is not", "ist nicht"),
                    Op::Kleiner => ("less than", "kleiner als"),
                    Op::KleinerGleich => ("at most", "höchstens"),
                    Op::Groesser => ("greater than", "größer als"),
                    Op::GroesserGleich => ("at least", "mindestens"),
                    Op::Enthaelt => ("contains", "enthält"),
                    Op::BeginntMit => ("begins with", "beginnt mit"),
                    Op::EinesVon => ("is one of", "ist eines von"),
                };
                // A number or day in German form; the stored condition keeps the canonical value.
                let w = if sp == crate::Sprache::De { de_wert(&w) } else { w };
                format!("{} {} \"{w}\"", feld(f), sp.pick(en, de))
            }
        }
    }
}

/// "119.00" as "119,00", "2026-05-20" as "20.05.2026"; any other text unchanged.
fn de_wert(w: &str) -> String {
    if let Ok(d) = w.parse::<chrono::NaiveDate>() {
        return crate::Sprache::De.tag(d);
    }
    match w.parse::<decuma_core::Betrag>() {
        Ok(_) if w.contains('.') => w.replace('.', ","),
        _ => w.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn conditions_compare_by_type_and_name_unknown_fields() {
        let f = [
            ("betrag", Feldtyp::Betrag),
            ("aussteller", Feldtyp::Text),
            ("datum", Feldtyp::Datum),
        ];
        let b: Bedingung = serde_json::from_value(json!({"alle": [
            {"feld": "betrag", "op": "kleiner_gleich", "wert": "100.00"},
            {"feld": "aussteller", "op": "enthaelt", "wert": "energie"},
            {"nicht": {"feld": "datum", "op": "kleiner", "wert": "2026-01-01"}}
        ]}))
        .unwrap();
        b.pruefen(&f).unwrap();
        let w = |betrag: &str| {
            json!({"betrag": betrag, "aussteller": "Muster Energie AG", "datum": "2026-02-01"})
                .as_object()
                .unwrap()
                .clone()
        };
        assert!(b.gilt(&w("99.99"), &f));
        assert!(b.gilt(&w("100"), &f), "decimal, not text: 100 = 100.00");
        assert!(!b.gilt(&w("100.01"), &f));
        let unbekannt: Bedingung =
            serde_json::from_value(json!({"feld": "iban", "op": "gleich", "wert": "x"})).unwrap();
        assert!(unbekannt.pruefen(&f).unwrap_err().message.contains("iban"));
    }
}
