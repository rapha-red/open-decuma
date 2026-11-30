//! Level-1 oracle of the Umsatzsteuer-Voranmeldung record: the field formats and the element order
//! of the data type UStVA 2026 as documented in the kb (umsatzsteuer/rundung-und-berechnung-voranmeldung.md,
//! "Elektronischer Datensatz und Prüfungen der Schnittstelle"), written from that documentation; no
//! official schema is committed or fetched. Used by the format cases (`format = "ustva-werte"`) and
//! on the Meldungsstand of every computed case.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_meldung::formular::Definition;

/// The element order of the record (Kennzahlen only; Jahr, Zeitraum and Steuernummer come first).
const REIHENFOLGE: &[&str] = &[
    "09", "10", "21", "22", "26", "29", "35", "36", "37", "39", "41", "42", "43", "44", "45", "46", "47", "48", "49",
    "50", "59", "60", "61", "62", "63", "64", "65", "66", "67", "69", "70", "73", "74", "76", "77", "80", "81", "83",
    "84", "85", "86", "87", "89", "91", "93", "90", "94", "95", "96", "98", "500",
];

const OHNE_CENT: [&str; 24] = [
    "21", "35", "41", "42", "43", "44", "45", "46", "48", "49", "60", "73", "76", "77", "81", "84", "86", "87", "89",
    "90", "91", "93", "94", "95",
];
const MIT_CENT: [&str; 17] = [
    "36", "47", "59", "61", "62", "63", "64", "65", "66", "67", "69", "74", "80", "83", "85", "96", "98",
];
const OHNE_VORZEICHEN: [&str; 3] = ["37", "39", "50"];
const ANKREUZ: [&str; 4] = ["10", "22", "26", "29"];
/// Bemessungsgrundlage and tax entered only together.
const PAARE: [(&str, &str); 7] = [
    ("35", "36"),
    ("46", "47"),
    ("73", "74"),
    ("76", "80"),
    ("84", "85"),
    ("94", "96"),
    ("95", "98"),
];

/// A violated rule: its name and the field.
pub fn pruefen(werte: &[(String, String)]) -> Result<(), String> {
    let pos = |kz: &str| REIHENFOLGE.iter().position(|k| *k == kz);
    let mut vorher = None;
    for (kz, w) in werte {
        let p = pos(kz).ok_or(format!("unbekannte_kennzahl:{kz}"))?;
        if vorher.is_some_and(|v| v >= p) {
            return Err(format!("reihenfolge:{kz}"));
        }
        vorher = Some(p);
        let betrag = |cent: bool| -> Result<(), String> {
            let ziffern = w.strip_prefix('-').unwrap_or(w);
            if w.starts_with('+') {
                return Err(format!("pluszeichen:{kz}"));
            }
            if w.starts_with('-') && OHNE_VORZEICHEN.contains(&kz.as_str()) {
                return Err(format!("vorzeichen:{kz}"));
            }
            // The pattern allows a minus only before an amount other than zero.
            if w.starts_with('-') && ziffern.chars().all(|c| c == '0' || c == '.') {
                return Err(format!("minus_null:{kz}"));
            }
            let (ganz, rest) = match ziffern.split_once('.') {
                Some((g, r)) => (g, Some(r)),
                None => (ziffern, None),
            };
            if cent && rest.is_none() {
                return Err(format!("zwei_nachkommastellen:{kz}"));
            }
            if ganz.is_empty() || !ganz.chars().all(|c| c.is_ascii_digit()) {
                return Err(format!("ziffern:{kz}"));
            }
            if ganz.len() > 1 && ganz.starts_with('0') {
                return Err(format!("fuehrende_null:{kz}"));
            }
            match (cent, rest) {
                (false, None) if ganz.len() <= 13 => Ok(()),
                (false, _) => Err(format!("ganze_euro:{kz}")),
                (true, Some(r)) if r.len() == 2 && r.chars().all(|c| c.is_ascii_digit()) && ganz.len() <= 11 => Ok(()),
                (true, _) => Err(format!("zwei_nachkommastellen:{kz}")),
            }
        };
        if OHNE_CENT.contains(&kz.as_str()) || kz == "50" {
            betrag(false)?;
        } else if MIT_CENT.contains(&kz.as_str()) || kz == "37" || kz == "39" {
            betrag(true)?;
        } else if ANKREUZ.contains(&kz.as_str()) {
            if w != "1" {
                return Err(format!("ankreuzfeld:{kz}"));
            }
        } else if kz == "70" && NaiveDate::parse_from_str(w, "%d.%m.%Y").is_err() {
            return Err(format!("datum:{kz}"));
        }
    }
    if !werte.iter().any(|(k, _)| k == "83") {
        return Err("kz83_pflicht".into());
    }
    let da = |kz: &str| werte.iter().any(|(k, _)| k == kz);
    if let Some((b, s)) = PAARE.iter().find(|(b, s)| da(b) != da(s)) {
        return Err(format!("paar:{b}_{s}"));
    }
    Ok(())
}

/// The values of a Meldungsstand as the record carries them: the fields with a Kennzahl in the
/// element order, Kennzahl 70 as TT.MM.JJJJ. (No transmission writer exists yet; this is the
/// mapping it has to apply, ADR 0038.)
pub fn aus_meldungsstand(def: &Definition, werte: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = def
        .felder
        .iter()
        .filter_map(|f| {
            let kz = f.kennzahl.clone()?;
            let w = werte.get(&f.schluessel)?;
            let w = if f.einheit == "datum" {
                w.parse::<NaiveDate>()
                    .map_or(w.clone(), |d| d.format("%d.%m.%Y").to_string())
            } else {
                w.clone()
            };
            Some((kz, w))
        })
        .collect();
    out.sort_by_key(|(k, _)| REIHENFOLGE.iter().position(|x| x == k));
    out
}

/// The record check of the Meldungsstand of a period; with the oracles on, its data set for the official
/// check as well.
pub fn meldungsstand_pruefen(
    def: &Definition,
    id: &str,
    zeitraum: &str,
    werte: &BTreeMap<String, String>,
) -> Result<(), String> {
    let satz = aus_meldungsstand(def, werte);
    pruefen(&satz).map_err(|r| format!("the Meldungsstand fails the record check: {r}"))?;
    let (jahr, z) = zeitraum.split_once('-').ok_or("zeitraum")?;
    crate::eric_satz(
        &format!("UStVA-{jahr}"),
        &format!("{id}-{zeitraum}"),
        &ustva_xml(jahr, z, &satz),
    );
    Ok(())
}

/// The UStVA data set of a record, for the official check only: the product has no writer of it yet
/// (kb umsatzsteuer/rundung-und-berechnung-voranmeldung.md, "Elektronischer Datensatz und Prüfungen der
/// Schnittstelle"), so this proves the values of the Meldungsstand, not a writer. Synthetic Unternehmer, an
/// official test Steuernummer (ERiC-Entwicklerhandbuch, Tabelle 6-5).
fn ustva_xml(jahr: &str, zeitraum: &str, satz: &[(String, String)]) -> String {
    // A quarter is 41 to 44.
    let z = zeitraum.replace('Q', "4");
    let steuernummer = format!("{}0{}", 9198, "11310010");
    let kz: String = std::iter::once(("09".to_string(), "00000".to_string()))
        .chain(satz.iter().cloned())
        .map(|(k, w)| format!("<Kz{k}>{w}</Kz{k}>"))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Elster xmlns="http://www.elster.de/elsterxml/schema/v11"><TransferHeader version="11"><Verfahren>ElsterAnmeldung</Verfahren><DatenArt>UStVA</DatenArt><Vorgang>send-Auth</Vorgang><Testmerker>700000004</Testmerker><HerstellerID>00000</HerstellerID><DatenLieferant>Muster GmbH</DatenLieferant><Datei><Verschluesselung>CMSEncryptedData</Verschluesselung><Kompression>GZIP</Kompression></Datei></TransferHeader><DatenTeil><Nutzdatenblock><NutzdatenHeader version="11"><NutzdatenTicket>1</NutzdatenTicket><Empfaenger id="F">9198</Empfaenger></NutzdatenHeader><Nutzdaten><Anmeldungssteuern xmlns="http://finkonsens.de/elster/elsteranmeldung/ustva/v{jahr}" version="{jahr}"><Erstellungsdatum>20270115</Erstellungsdatum><DatenLieferant><Name>Muster GmbH</Name><Strasse>Musterstrasse 1</Strasse><PLZ>12345</PLZ><Ort>Musterstadt</Ort></DatenLieferant><Steuerfall><Unternehmer><Bezeichnung>Muster GmbH</Bezeichnung><Str>Musterstrasse</Str><Hausnummer>1</Hausnummer><Ort>Musterstadt</Ort><PLZ>12345</PLZ></Unternehmer><Umsatzsteuervoranmeldung><Jahr>{jahr}</Jahr><Zeitraum>{z}</Zeitraum><Steuernummer>{steuernummer}</Steuernummer>{kz}</Umsatzsteuervoranmeldung></Steuerfall></Anmeldungssteuern></Nutzdaten></Nutzdatenblock></DatenTeil></Elster>
"#
    )
}
