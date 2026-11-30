//! The tax identifiers of a selbständige Person and her Betriebe (#215; kb
//! foundation/steuerliche-identifikationsmerkmale.md, "Ergebnis" and "Folgen für die Software"):
//! format checks, the check digit of the Identifikationsnummer (the only one officially published), and the proposal of a
//! Wirtschafts-Identifikationsnummer from an early USt-IdNr.

use chrono::NaiveDate;
use decuma_commands::{Code, Error};

fn ziffern(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit())
}

/// Identifikationsnummer (§ 139a Abs. 1 Satz 2 AO; kb steuerliche-identifikationsmerkmale.md, "Prüfziffer
/// und Aufbau der Identifikationsnummer", after ELSTER "Prüfung der Steuer- und Steueridentifikationsnummer"
/// Kapitel 2.2): eleven digits, no leading 0 except a test number in test mode, exactly one digit of
/// positions 1 to 10 twice or three times, never three equal digits in a row, the check digit of the
/// official procedure (vw-idm-007).
pub fn idnr_ok(s: &str, test: bool) -> bool {
    let s = s.trim();
    if !ziffern(s, 11) {
        return false;
    }
    let d: Vec<u32> = s.bytes().map(|b| u32::from(b - b'0')).collect();
    let mut n = [0u8; 10];
    d[..10].iter().for_each(|&x| n[x as usize] += 1);
    let mehrfach = n.iter().filter(|&&c| c >= 2).count();
    if (d[0] == 0 && !test)
        || mehrfach != 1
        || n.iter().any(|&c| c > 3)
        || d[..10].windows(3).any(|w| w[0] == w[1] && w[1] == w[2])
    {
        return false;
    }
    let produkt = d[..10].iter().fold(10, |p, &x| {
        let summe = match (x + p) % 10 {
            0 => 10,
            v => v,
        };
        (2 * summe) % 11
    });
    d[10] == (11 - produkt) % 10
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

/// The W-IdNr. as the Voranmeldung, the Dauerfristverlängerung and the Sondervorauszahlung carry it: eleven
/// characters without the Unterscheidungsmerkmal (field WIdNr; kb foundation/steuerliche-
/// identifikationsmerkmale.md, "W-IdNr. in der Voranmeldung und in der E-Bilanz"); none is never derived.
pub fn w_idnr_anmeldung(s: &str) -> Option<&str> {
    w_idnr_ok(s).then(|| s.trim().split_once('-').map_or("", |x| x.0))
}

/// The official hint that a data set of a year from 2026 names no W-IdNr. (rule WIdNr_Hinweis).
pub const W_IDNR_HINT: &str = "11085154";

/// Whether the official validation gives that hint: from 2026, without a number; never an error.
pub fn w_idnr_hint(year: i32, recorded: Option<&str>) -> Option<(&'static str, &'static str, &'static str)> {
    (year >= 2026 && recorded.and_then(w_idnr_anmeldung).is_none()).then_some((
        W_IDNR_HINT,
        "The W-IdNr. is optional. If you were notified of one, enter it in the master data.",
        "Die W-IdNr. ist freiwillig. Wurde dir eine mitgeteilt, trag sie in den Stammdaten ein.",
    ))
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
