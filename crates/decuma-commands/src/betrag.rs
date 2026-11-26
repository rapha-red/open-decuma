//! One reading of an amount typed by a person, for every Command of every surface: the fields
//! the payload schema marks as decimal also take the German form ("1.234,56", "12,5", "1 234,50 €").
//! The payload is normalised once, before validation, so no screen parses money on its own.

use serde_json::Value;

/// The pattern schemars gives a decimal (`Betrag`) in the payload schema.
const DEZIMAL: &str = r"^-?\d+(\.\d+)?([eE]\d+)?$";

/// The canonical decimal ("1234.56") of a typed amount; none when it is canonical already or no amount.
fn kanonisch(s: &str) -> Option<String> {
    let t: String = s.trim().replace(['\u{a0}', ' ', '€'], "");
    if t.is_empty() || !t.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-')) {
        return None;
    }
    let (komma, punkt) = (t.rfind(','), t.rfind('.'));
    // The separator that comes last is the decimal one; a single comma is one, several are thousands.
    let dezimal = match (komma, punkt) {
        (Some(k), Some(p)) => Some(if k > p { ',' } else { '.' }),
        (Some(_), None) if t.matches(',').count() == 1 => Some(','),
        (None, Some(_)) if t.matches('.').count() == 1 => Some('.'),
        _ => None,
    };
    let (ganz, rest) = match dezimal.and_then(|d| t.rfind(d)) {
        Some(i) => (&t[..i], Some(&t[i + 1..])),
        None => (&t[..], None),
    };
    // Thousands separators stand between groups of three digits.
    let gruppen: Vec<&str> = ganz.split(['.', ',']).collect();
    if gruppen[1..].iter().any(|g| g.len() != 3) {
        return None;
    }
    let ganz = gruppen.concat();
    let out = match rest {
        Some(r) => format!("{ganz}.{r}"),
        None => ganz,
    };
    let ziffern = out.trim_start_matches('-');
    let ok = !ziffern.is_empty()
        && ziffern
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        && ziffern.matches('.').count() <= 1
        && !out[1..].contains('-');
    (ok && out != s).then_some(out)
}

fn kandidat(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains(',') || s.contains(' ') || s.contains('€') || s.matches('.').count() > 1,
        Value::Array(a) => a.iter().any(kandidat),
        Value::Object(m) => m.values().any(kandidat),
        _ => false,
    }
}

fn gehe(schema: &Value, v: &mut Value) {
    for alt in ["anyOf", "oneOf", "allOf"] {
        for s in schema[alt].as_array().into_iter().flatten() {
            gehe(s, v);
        }
    }
    match v {
        Value::String(s) if schema["pattern"] == DEZIMAL => {
            if let Some(k) = kanonisch(s) {
                *s = k;
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter_mut().enumerate() {
                gehe(schema["prefixItems"].get(i).unwrap_or(&schema["items"]), x);
            }
        }
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                match schema["properties"].get(k) {
                    Some(s) => gehe(s, x),
                    None => gehe(&schema["additionalProperties"], x),
                }
            }
        }
        _ => {}
    }
}

/// Rewrites the decimal fields of `payload` that are typed in German form into the canonical form.
pub fn normalisieren(schema: fn(&mut schemars::SchemaGenerator) -> schemars::Schema, payload: &mut Value) {
    if !kandidat(payload) {
        return;
    }
    let mut g = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.inline_subschemas = true)
        .into_generator();
    gehe(&schema(&mut g).to_value(), payload);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::collections::BTreeMap;

    #[derive(Deserialize, schemars::JsonSchema)]
    #[allow(dead_code)]
    struct Zeile {
        #[serde(rename = "amount")]
        betrag: decuma_core::Betrag,
        text: String,
    }
    #[derive(Deserialize, schemars::JsonSchema)]
    #[allow(dead_code)]
    struct P {
        #[serde(rename = "amount")]
        betrag: decuma_core::Betrag,
        optional: Option<decuma_core::Betrag>,
        #[serde(rename = "rows")]
        zeilen: Vec<Zeile>,
        je_konto: BTreeMap<String, decuma_core::Betrag>,
        #[serde(rename = "note")]
        notiz: String,
    }

    /// The amounts a person types in German, and only the decimal fields of the schema change.
    #[test]
    fn german_amounts_are_read_everywhere_and_text_stays() {
        let mut p = serde_json::json!({
            "betrag": "1.234,56", "optional": "12,5",
            "zeilen": [{ "betrag": "1 234,50 €", "text": "12,50" }],
            "je_konto": { "1200": "-3.000,00" }, "notiz": "7,5"
        });
        normalisieren(|g| g.subschema_for::<P>(), &mut p);
        assert_eq!(p["betrag"], "1234.56");
        assert_eq!(p["optional"], "12.5");
        assert_eq!(p["zeilen"][0]["betrag"], "1234.50");
        assert_eq!(p["zeilen"][0]["text"], "12,50");
        assert_eq!(p["je_konto"]["1200"], "-3000.00");
        assert_eq!(p["notiz"], "7,5");
        serde_json::from_value::<P>(p).unwrap();
        // English thousands, canonical values and junk are left alone or read the same.
        for (typed, want) in [
            ("1,234.56", Some("1234.56")),
            ("1.234.567", Some("1234567")),
            ("12.5", None),
            ("abc,1", None),
            ("1,2,3", None),
        ] {
            assert_eq!(kanonisch(typed).as_deref(), want, "{typed}");
        }
    }
}
