//! The ported cases of the name in the ELSTER data sets (tests/cases/katalog/datensatz-name.toml,
//! ustva-name-001 to -007): the writer `decuma_meldung::elster` and the character check of the
//! master data (`decuma_mandant::elster_name`), read back from the written data set.

use decuma_ports::eric::{Mode, PLACEHOLDER};
use serde_json::{Value, json};

use crate::regeln::Regeln;

/// The text of element `tag` in the first element `block` that has one (unescaped).
fn element(xml: &str, block: &str, tag: &str) -> Option<String> {
    xml.match_indices(&format!("<{block}>")).find_map(|(i, _)| {
        let rest = &xml[i..];
        let rest = &rest[..rest.find(&format!("</{block}>"))?];
        let a = rest.find(&format!("<{tag}>"))? + tag.len() + 2;
        let b = rest[a..].find(&format!("</{tag}>"))? + a;
        Some(
            rest[a..b]
                .replace("&amp;", "&")
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\""),
        )
    })
}

fn s<'a>(v: &'a toml::Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or_default()
}

/// The released declarant of the given Mandant, as `declarant()` builds it.
fn declarant(m: &toml::Value, zm: bool) -> Value {
    let mut d = json!({ "street": "Musterstrasse 1", "postal_code": "12345", "city": "Musterstadt",
        "steuernummer": format!("{}0{}", 9198, "11310010"), "recipient": { "number": if zm { "BF" } else { "9198" } } });
    if s(m, "firma").is_empty() {
        d["name"] = json!(format!("{} {}", s(m, "vorname"), s(m, "nachname")));
        d["person"] = json!({ "first_name": s(m, "vorname"), "last_name": s(m, "nachname") });
    } else {
        d["name"] = json!(s(m, "firma"));
    }
    if !s(m, "kurzform").is_empty() {
        d["short_name"] = json!(s(m, "kurzform"));
    }
    d
}

fn fall(r: &Regeln, f: &toml::Value) -> Result<(), String> {
    let g = &f["gegeben"];
    let e = f.get("erwartet");
    if let Some(eingaben) = g.get("eingaben").and_then(|x| x.as_array()) {
        // The format of DatenLieferant/Name (1 to 45 characters), as given and with the edges trimmed.
        let e = e.ok_or("erwartet")?;
        for (i, x) in eingaben.iter().enumerate() {
            let w = s(x, "wert");
            let ok = decuma_mandant::elster_name::check(w, 45).is_ok();
            let trim = decuma_mandant::elster_name::check(w.trim(), 45).is_ok();
            let (a, b) = (&e["format_in_ordnung"][i], &e["nach_trimmen_in_ordnung"][i]);
            if a.as_bool() != Some(ok) || b.as_bool() != Some(trim) {
                return Err(format!("input {}: {w:?} gives {ok}/{trim}, expected {a}/{b}", i + 1));
            }
            if !trim && decuma_mandant::elster_name::refusal("legal_name", w.trim(), 45).is_none() {
                return Err(format!("input {}: no refusal", i + 1));
            }
        }
        return Ok(());
    }
    let m = &g["mandant"];
    let jahr = r.def.gueltig_ab.format("%Y").to_string();
    let stand = json!({ "zeitraum": format!("{jahr}-01"), "declarant": declarant(m, false),
        "werte": { "81": "1000", "83": "190.00" } });
    let erstellt = r.def.gueltig_ab + chrono::Days::new(40);
    let u = decuma_meldung::elster::ustva(&r.def, &stand, erstellt, Mode::Test);
    let mut z = json!({ "zeitraum": format!("{jahr}-Q1"), "ust_idnr": format!("DE{}", "123456788"), "berichtigung": false,
        "declarant": declarant(m, true), "meldezeilen": { format!("FR{}:S", "12345678901"): "100" } }); // leakguard: allow (synthetic)
    let x = decuma_meldung::elster::zm(&z, Mode::Test)
        .map_err(|e| format!("ZM: {e}"))?
        .xml;
    z["zm"] = json!(element(&x, "anschrift", "name"));
    if f.get("erwartet_ablehnung").is_some() {
        return match (u, decuma_meldung::elster::declarant_fits(&stand, false)) {
            (Err(_), Err(_)) if z["zm"] == json!(s(m, "firma")) => Ok(()),
            (u, b) => Err(format!(
                "expected a refusal before and at writing, and the ZM with the Firma: {:?} {:?} {}",
                u.map(|d| d.datenart),
                b.err().map(|e| e.message),
                z["zm"]
            )),
        };
    }
    let e = e.ok_or("erwartet")?;
    let u = u.map_err(|e| format!("UStVA: {e}"))?.xml;
    let mut diff = vec![];
    for tag in ["Bezeichnung", "Name", "Vorname"] {
        let ist = element(&u, "Unternehmer", tag);
        let soll = e["ustva_unternehmer"]
            .get(tag)
            .and_then(|x| x.as_str())
            .map(String::from);
        if ist != soll {
            diff.push(format!("Unternehmer/{tag}: {ist:?}, expected {soll:?}"));
        }
    }
    let lief = element(&u, "DatenLieferant", "Name");
    if let Some(soll) = e.get("ustva_datenlieferant_name").and_then(|x| x.as_str())
        && lief.as_deref() != Some(soll)
    {
        diff.push(format!("DatenLieferant/Name: {lief:?}, expected {soll:?}"));
    }
    if let Some(soll) = e.get("zm_name").and_then(|x| x.as_str())
        && z["zm"] != json!(soll)
    {
        diff.push(format!("ZM name: {}, expected {soll:?}", z["zm"]));
    }
    // Kennzahl 09 holds only the Hersteller-ID: the placeholder the transmission fills with it.
    if e.get("kz09").is_some() && element(&u, "Umsatzsteuervoranmeldung", "Kz09").as_deref() != Some(PLACEHOLDER) {
        diff.push("Kz09 holds more than the Hersteller-ID".into());
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// (cases, passed, failures).
pub fn alle(r: &Regeln) -> (usize, usize, Vec<String>) {
    let p = crate::wurzel().join("tests/cases/katalog/datensatz-name.toml");
    let d: toml::Table = toml::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let faelle = d["fall"].as_array().cloned().unwrap_or_default();
    let fehler: Vec<String> = faelle
        .iter()
        .filter_map(|f| {
            fall(r, f)
                .err()
                .map(|e| format!("{} [{}]: {e}", s(f, "id"), s(f, "quelle_kb")))
        })
        .collect();
    (faelle.len(), faelle.len() - fehler.len(), fehler)
}
