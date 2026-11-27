//! The tax identifiers of a selbständige Person and her Betriebe (#215; kb
//! foundation/steuerliche-identifikationsmerkmale.md, "Ergebnis" and "Folgen für die Software"):
//! format checks only, no check digit (no official procedure is published), and the proposal of a
//! Wirtschafts-Identifikationsnummer from an early USt-IdNr.

use chrono::NaiveDate;
use decuma_commands::{Code, Error};

fn ziffern(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit())
}

/// Identifikationsnummer: eleven digits (§ 139a Abs. 1 Satz 2 AO; BZSt "elfstellige Nummer").
pub fn idnr_ok(s: &str) -> bool {
    ziffern(s.trim(), 11)
}

/// The USt-IdNr. of a German Unternehmer: "DE" and nine digits (§ 27a UStG; BZSt).
pub fn ust_idnr_ok(s: &str) -> bool {
    s.trim().strip_prefix("DE").is_some_and(|r| ziffern(r, 9))
}

/// Wirtschafts-Identifikationsnummer: "DE", nine digits, a hyphen and the five-digit
/// Unterscheidungsmerkmal (§ 139c Abs. 1 und 5a AO; § 1 Abs. 1 WIdV).
pub fn w_idnr_ok(s: &str) -> bool {
    s.trim()
        .split_once('-')
        .is_some_and(|(n, u)| ust_idnr_ok(n) && ziffern(u, 5))
}

/// The refusal of a Wirtschafts-Identifikationsnummer where a Steuernummer or USt-IdNr. belongs: it
/// does not fill § 14 Abs. 4 Satz 1 Nr. 2 UStG ("derzeit erfüllt die W-IdNr. nicht die in § 14 UStG
/// aufgeführten Anforderungen", BZSt) and replaces neither number in 2026.
pub fn w_idnr_statt(feld: &str) -> Error {
    Error::new(
        Code::Validation,
        format!("{feld}: a Wirtschafts-Identifikationsnummer replaces neither the Steuernummer nor the USt-IdNr. (§ 14 Abs. 4 Satz 1 Nr. 2 UStG)"),
    )
    .de("Eine Wirtschafts-Identifikationsnummer ersetzt weder die Steuernummer noch die USt-IdNr. (§ 14 Abs. 4 Satz 1 Nr. 2 UStG).")
    .next("Give the Steuernummer from the letter of the Finanzamt or the USt-IdNr. from the letter of the BZSt; record the Wirtschafts-Identifikationsnummer in its own field.")
    .next_de("Gib die Steuernummer aus dem Schreiben des Finanzamts oder die USt-IdNr. aus dem Schreiben des BZSt an; die Wirtschafts-Identifikationsnummer gehört in ihr eigenes Feld.")
}

/// The format refusal of an identifier.
pub fn format_falsch(feld: &str, en: &str, de: &str) -> Error {
    Error::new(Code::Validation, format!("{feld}: {en}"))
        .de(de.to_string())
        .next("Copy it from the letter it came with.")
        .next_de("Übernimm sie aus dem Schreiben, mit dem sie kam.")
}

/// A USt-IdNr. issued up to this day is the Wirtschafts-Identifikationsnummer with "-00001" (§ 1
/// Abs. 2 WIdV; öffentliche Bekanntmachung des BZSt, BStBl I 2024 S. 1269,
/// https://www.gesetze-im-internet.de/widv/__1.html, retrieved 2026-11-27).
const USTID_ALS_W_IDNR_BIS: (i32, u32, u32) = (2024, 11, 30);

/// The proposal of a Wirtschafts-Identifikationsnummer from a USt-IdNr. received by `erhalten`:
/// only when it was issued by 30.11.2024 (a USt-IdNr. received by then was issued by then); later
/// ones get theirs by the ELSTER-Postfach, no proposal. The person confirms it.
pub fn w_idnr_vorschlag(ust_idnr: &str, erhalten: NaiveDate) -> Option<String> {
    let (y, m, d) = USTID_ALS_W_IDNR_BIS;
    (ust_idnr_ok(ust_idnr) && NaiveDate::from_ymd_opt(y, m, d).is_some_and(|b| erhalten <= b))
        .then(|| format!("{}-00001", ust_idnr.trim()))
}

