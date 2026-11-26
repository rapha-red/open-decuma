//! Amounts in a payload, for every Command and query of every surface: the fields the payload schema
//! marks as decimal take one canonical form, a plain decimal with a dot and no grouping ("1234.56").
//! The German form is read too where it is unambiguous: a decimal comma, with dots grouping
//! thousands or not ("1.234,56", "12,5", "1 234,50 €"). Other grouped or ambiguous text ("1,000",
//! "1,234.56", "1.234.567", "1.000 €") is refused with the canonical form named. Screens convert
//! from the UI language before sending (app `lib/number.ts`). Normalised once, before validation.

use serde_json::Value;

use crate::{Code, Error};

/// The pattern schemars gives a decimal (`Betrag`) in the payload schema.
const DEZIMAL: &str = r"^-?\d+(\.\d+)?([eE]\d+)?$";

/// The canonical decimal ("1234.56") of a typed amount in German form; Err when the text is grouped
/// or ambiguous. Only called for strings that are not canonical (see `kandidat`).
fn kanonisch(s: &str) -> Result<String, ()> {
    let t: String = s.trim().replace(['\u{a0}', ' ', '€'], "");
    let (vz, z) = t.strip_prefix('-').map_or(("", t.as_str()), |r| ("-", r));
    let ziffern = |x: &str| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit());
    let Some((ganz, rest)) = z.split_once(',') else {
        // No decimal comma: only a plain integer ("1000 €"); "1.000" or "1.234.567" could be either.
        return if ziffern(z) { Ok(format!("{vz}{z}")) } else { Err(()) };
    };
    let gruppen: Vec<&str> = ganz.split('.').collect();
    let gruppiert = gruppen.len() > 1;
    let ok = ziffern(rest)
        && gruppen.iter().all(|g| ziffern(g))
        && (!gruppiert || (gruppen[0].len() <= 3 && gruppen[1..].iter().all(|g| g.len() == 3)))
        // "1,000" is one in German and a thousand in English.
        && (gruppiert || ganz.len() > 3 || rest.len() != 3);
    if ok {
        Ok(format!("{vz}{}.{rest}", gruppen.concat()))
    } else {
        Err(())
    }
}

/// Text that is not a canonical decimal as it stands: a comma, a space, a euro sign or several dots.
fn kandidat_text(s: &str) -> bool {
    s.contains(',') || s.contains(' ') || s.contains('\u{a0}') || s.contains('€') || s.matches('.').count() > 1
}

fn kandidat(v: &Value) -> bool {
    match v {
        Value::String(s) => kandidat_text(s),
        Value::Array(a) => a.iter().any(kandidat),
        Value::Object(m) => m.values().any(kandidat),
        _ => false,
    }
}

fn gehe(schema: &Value, v: &mut Value) -> Result<(), Error> {
    for alt in ["anyOf", "oneOf", "allOf"] {
        for s in schema[alt].as_array().into_iter().flatten() {
            gehe(s, v)?;
        }
    }
    match v {
        Value::String(s) if schema["pattern"] == DEZIMAL && kandidat_text(s) => {
            *s = kanonisch(s).map_err(|()| {
                Error::new(
                    Code::Validation,
                    format!("\"{s}\" is no unambiguous amount: send a plain decimal with a dot and no grouping, such as 1234.56"),
                )
                .de(format!(
                    "\"{s}\" ist kein eindeutiger Betrag: schreibe ihn ohne Tausenderpunkte mit Komma (1234,56) oder mit Punkt als Dezimalzeichen (1234.56)."
                ))
            })?;
        }
        Value::Array(a) => {
            for (i, x) in a.iter_mut().enumerate() {
                gehe(schema["prefixItems"].get(i).unwrap_or(&schema["items"]), x)?;
            }
        }
        Value::Object(m) => {
            for (k, x) in m.iter_mut() {
                match schema["properties"].get(k) {
                    Some(s) => gehe(s, x)?,
                    None => gehe(&schema["additionalProperties"], x)?,
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Rewrites the decimal fields of `payload` typed in the German form into the canonical form;
/// refuses a decimal field whose text is grouped or ambiguous.
pub fn normalisieren(
    schema: fn(&mut schemars::SchemaGenerator) -> schemars::Schema,
    payload: &mut Value,
) -> Result<(), Error> {
    if !kandidat(payload) {
        return Ok(());
    }
    let mut g = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.inline_subschemas = true)
        .into_generator();
    gehe(&schema(&mut g).to_value(), payload)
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
        normalisieren(|g| g.subschema_for::<P>(), &mut p).unwrap();
        assert_eq!(p["betrag"], "1234.56");
        assert_eq!(p["optional"], "12.5");
        assert_eq!(p["zeilen"][0]["betrag"], "1234.50");
        assert_eq!(p["zeilen"][0]["text"], "12,50");
        assert_eq!(p["je_konto"]["1200"], "-3000.00");
        assert_eq!(p["notiz"], "7,5");
        serde_json::from_value::<P>(p).unwrap();
        // Plain decimals pass untouched; grouped or ambiguous text in a decimal field is refused.
        for typed in [
            "1,000",
            "1.000 €",
            "1,234.56",
            "1.234.567",
            "1,2,3",
            "abc,1",
            "12.345,6.7",
        ] {
            let mut p = serde_json::json!({ "betrag": typed, "zeilen": [], "je_konto": {}, "notiz": "" });
            let e = normalisieren(|g| g.subschema_for::<P>(), &mut p).unwrap_err();
            assert!(e.message.contains("1234.56"), "{typed}: {}", e.message);
        }
        for (typed, want) in [
            ("1000 €", "1000"),
            ("1234,500", "1234.500"),
            ("1,5", "1.5"),
            ("-0,25", "-0.25"),
        ] {
            assert_eq!(kanonisch(typed).as_deref(), Ok(want), "{typed}");
        }
    }
}
