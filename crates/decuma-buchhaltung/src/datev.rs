//! The DATEV-Format (EXTF Buchungsstapel): one reader and one writer of a journal, without a
//! database. Rules from the kb document `accounting/datev-format-export-und-import.md`, sections
//! "Feldpositionen und Wertregeln für den Import und Export eines Journals" and "Bruttoprinzip,
//! BU-Schlüssel, Generalumkehr und Pflichtfelder" (DATEV Developer Portal and help documents, read
//! on 2026-11-24); case catalog `tests/cases/katalog-datev-format`. The publisher's tables, heading
//! texts and sample files are not reproduced. A file is read as data only; a file the reader does
//! not understand is refused as a whole and the refusal names the file, the line and the field.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, Months, NaiveDate, NaiveDateTime};
use decuma_commands::{Code, Error};
use decuma_core::Betrag;
use serde::{Deserialize, Serialize};

use crate::bankformat::{self, CP1252, Kodierung};
use crate::journal::Seite;

/// Version of the header line the reader and the writer know (kb: only 700 is documented).
pub const VORLAUFVERSION: u32 = 700;
/// Format version the writer pins (kb table "Dateiarten": Buchungsstapel 13).
pub const FORMATVERSION: u32 = 13;
const HEADER_FELDER: usize = 31;

/// Fields of a booking line per format version (kb: 13 has 125, 12 has 124, 11 has 122, 10 has 120).
pub fn spalten(version: u32) -> Option<usize> {
    match version {
        13 => Some(125),
        12 => Some(124),
        11 => Some(122),
        10 => Some(120),
        _ => None,
    }
}

/// The raw fields of a line, quotes kept: a quoted field may hold semicolons and doubled quotes.
pub fn felder(zeile: &str) -> Vec<&str> {
    let (mut out, mut start, mut quote) = (vec![], 0, false);
    for (i, b) in zeile.bytes().enumerate() {
        match b {
            b'"' => quote = !quote,
            b';' if !quote => {
                out.push(&zeile[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&zeile[start..]);
    out
}

/// A text field: empty, or in quotes with inner quotes doubled. An unquoted text is not read.
pub fn text(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return Some(String::new());
    }
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    Some(inner.replace("\"\"", "\""))
}

fn ziffern(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Field 1 (Umsatz, also Skonto): one to ten digits, a comma, exactly two decimals; no sign, no
/// thousands separator, not zero.
pub fn betrag(raw: &str) -> Option<Betrag> {
    let (e, c) = raw.split_once(',')?;
    if e.len() > 10 || c.len() != 2 || !ziffern(e) || !ziffern(c) {
        return None;
    }
    let b: Betrag = format!("{e}.{c}").parse().ok()?;
    (!b.is_zero()).then_some(b)
}

/// Field 13 (Skonto) by its own check pattern, not that of field 1: one to eight digits before
/// the comma, the first not 0, exactly two decimals (`^[1-9]\d{0,7},\d{2}$`, so at least 1,00;
/// kb accounting/datev-format-export-und-import.md, field table). Empty: no Skonto.
pub fn skonto(raw: &str) -> Option<Option<Betrag>> {
    if raw.is_empty() {
        return Some(None);
    }
    let (e, c) = raw.split_once(',')?;
    if e.len() > 8 || c.len() != 2 || !ziffern(e) || !ziffern(c) || e.starts_with('0') {
        return None;
    }
    format!("{e}.{c}").parse().ok().map(Some)
}

/// Field 2: `S` or `H` in quotes, referring to field 7. Empty is refused, never read as `S`.
pub fn seite(raw: &str) -> Option<Seite> {
    match raw {
        "\"S\"" => Some(Seite::Soll),
        "\"H\"" => Some(Seite::Haben),
        _ => None,
    }
}

/// Field 10: day and month; the year follows from the Wirtschaftsjahresbeginn (on or after its
/// day and month: its year, before: the next).
pub fn belegdatum(raw: &str, beginn: NaiveDate) -> Option<NaiveDate> {
    if raw.len() != 4 || !ziffern(raw) {
        return None;
    }
    let (t, m): (u32, u32) = (raw[..2].parse().ok()?, raw[2..].parse().ok()?);
    let jahr = if (m, t) >= (beginn.month(), beginn.day()) {
        beginn.year()
    } else {
        beginn.year() + 1
    };
    NaiveDate::from_ymd_opt(jahr, m, t)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub enum Kontoart {
    Sachkonto,
    Personenkonto,
}

/// Fields 7 and 8: digits only, at most nine, not only zeros; a Personenkonto is one digit longer
/// than the Sachkontenlänge, a shorter Sachkonto is filled with leading zeros.
pub fn konto(raw: &str, laenge: usize) -> Option<(String, Kontoart)> {
    if !ziffern(raw) || raw.len() > 9 || raw.bytes().all(|b| b == b'0') || raw.len() > laenge + 1 {
        return None;
    }
    Some(if raw.len() == laenge + 1 {
        (raw.to_string(), Kontoart::Personenkonto)
    } else {
        (format!("{raw:0>laenge$}"), Kontoart::Sachkonto)
    })
}

/// Field 9 read: the key without filling zeros, and for a four-digit key the Buchungsschlüssel
/// (fourth digit from the right) and the Steuerschlüssel (the three digits right of it). What a
/// key means is looked up in a table, never computed from its digits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bu {
    pub wert: String,
    pub buchungsschluessel: String,
    pub steuerschluessel: String,
}

pub fn bu(raw: &str) -> Option<Bu> {
    let v = text(raw)?;
    if v.is_empty() {
        return Some(Bu::default());
    }
    if v.len() > 4 || !ziffern(&v) {
        return None;
    }
    let k = v.trim_start_matches('0');
    if k.is_empty() {
        return None;
    }
    Some(if k.len() == 4 {
        Bu {
            wert: k.into(),
            buchungsschluessel: k[..1].into(),
            steuerschluessel: k[1..].trim_start_matches('0').into(),
        }
    } else {
        Bu {
            wert: k.into(),
            buchungsschluessel: String::new(),
            steuerschluessel: k.into(),
        }
    })
}

/// The header line as read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Vorlauf {
    pub kennzeichen: String,
    pub formatversion: u32,
    pub beraternummer: Option<u32>,
    pub mandantennummer: Option<u32>,
    pub wirtschaftsjahr_beginn: NaiveDate,
    pub sachkontenlaenge: usize,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub festschreibung: bool,
    #[serde(rename = "currency", alias = "waehrung")]
    pub waehrung: String,
    /// Field 27, a voluntary hint on the Kontenrahmen ("03", "04"); `None` when empty or malformed.
    pub sachkontenrahmen: Option<String>,
}

/// A booking line as read. `soll` and `haben` follow the Kennzeichen of field 2 (it refers to
/// field 7); a Generalumkehr keeps them and lowers the turnover totals instead of raising them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Line {
    /// Line number in the file (the header is line 1).
    pub nr: usize,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub soll: String,
    pub haben: String,
    pub bu: String,
    pub belegfeld1: String,
    pub text: String,
    pub generalumkehr: bool,
    /// Field 114 is 1: the publisher's program fixes the whole batch.
    pub festschreibung: bool,
    /// Field 43: the Sachverhalt of § 13b UStG for the keys that need it.
    #[serde(default)]
    pub sachverhalt: Option<String>,
    /// Field 119: the rate for the keys that take it from the line.
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    /// Field 12: a due date, a key or a document number, by the kind of line (see `posten`).
    #[serde(default)]
    pub belegfeld2: String,
    /// Field 117 (Fälligkeit, day, month, year), for Offene Posten.
    #[serde(default, rename = "due_date")]
    pub faelligkeit: Option<NaiveDate>,
    /// Field 20 (Beleglink): the GUID in it, lower case, or empty.
    #[serde(default)]
    pub beleglink_guid: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Stapel {
    pub vorlauf: Vorlauf,
    #[serde(rename = "rows")]
    pub zeilen: Vec<Line>,
    /// UTF-8 (with a byte order mark) or Windows-1252.
    pub zeichensatz: String,
}

impl Stapel {
    /// The file marks its bookings as fixed (header field 21 or any line's field 114).
    pub fn festschreibung_laut_datei(&self) -> bool {
        self.vorlauf.festschreibung || self.zeilen.iter().any(|z| z.festschreibung)
    }
}

fn wj_ende(beginn: NaiveDate) -> NaiveDate {
    beginn
        .checked_add_months(Months::new(12))
        .and_then(|d| d.pred_opt())
        .unwrap_or(beginn)
}

fn fehler(datei: &str, zeile: usize, feld: Option<usize>, en: &str, de: &str) -> Error {
    let f_en = feld.map(|f| format!(", field {f}")).unwrap_or_default();
    let f_de = feld.map(|f| format!(", Feld {f}")).unwrap_or_default();
    Error::new(Code::Validation, format!("{datei}, line {zeile}{f_en}: {en}"))
        .de(format!("{datei}, Zeile {zeile}{f_de}: {de}"))
        .next("Export the file again from the previous program or correct the line; nothing of the file was taken over.")
        .next_de("Exportiere die Datei im bisherigen Programm neu oder berichtige die Zeile; aus der Datei wurde nichts übernommen.")
}

/// Text of a file: with a UTF-8 byte order mark as UTF-8, otherwise Windows-1252.
pub fn dekodieren(bytes: &[u8]) -> Option<(String, &'static str)> {
    match bytes.strip_prefix(b"\xef\xbb\xbf") {
        Some(rest) => std::str::from_utf8(rest).ok().map(|s| (s.to_string(), "UTF-8")),
        None => bankformat::dekodieren(bytes, Kodierung::Windows1252).map(|s| (s, "Windows-1252")),
    }
}

fn lesen_vorlauf(datei: &str, z: &str) -> Result<Vorlauf, Error> {
    let f = felder(z);
    let err = |feld, en: &str, de: &str| fehler(datei, 1, feld, en, de);
    if f.len() != HEADER_FELDER {
        return Err(err(
            None,
            &format!(
                "the header line has {} fields instead of 31; this is no DATEV-Format file",
                f.len()
            ),
            &format!(
                "Die Vorlaufzeile hat {} statt 31 Felder; das ist keine Datei im DATEV-Format.",
                f.len()
            ),
        ));
    }
    let kennzeichen = text(f[0]).unwrap_or_default();
    if kennzeichen != "EXTF" && kennzeichen != "DTVF" {
        return Err(err(
            Some(1),
            "no DATEV-Format mark (EXTF or DTVF)",
            "Kein Kennzeichen des DATEV-Formats (EXTF oder DTVF).",
        ));
    }
    if f[1] != VORLAUFVERSION.to_string() {
        return Err(err(
            Some(2),
            &format!("header version {} is not read; read is version 700", f[1]),
            &format!(
                "Die Vorlaufversion {} wird nicht gelesen; gelesen wird die Version 700.",
                f[1]
            ),
        ));
    }
    let name = text(f[3]).unwrap_or_default();
    if f[2] != "21" || name != "Buchungsstapel" {
        let art = match f[2] {
            "16" => "Debitoren/Kreditoren".to_string(),
            "20" => "Sachkontenbeschriftungen".to_string(),
            x => format!("Formatkategorie {x}"),
        };
        let e = err(
            Some(3),
            &format!("the file is of the kind {art}, not a Buchungsstapel; no Buchung is read from it"),
            &format!("Die Datei ist der Art {art}, kein Buchungsstapel; aus ihr wird keine Buchung gelesen."),
        );
        return Err(if f[2] == "16" {
            e.next("Add the file as contacts (migration.add_contacts).")
                .next_de("Füge die Datei als Kontakte hinzu.")
        } else {
            e
        });
    }
    let formatversion: u32 = f[4].parse().unwrap_or(0);
    if spalten(formatversion).is_none() {
        return Err(err(
            Some(5),
            &format!(
                "format version {} of the Buchungsstapel is not documented (read are 10 to 13)",
                f[4]
            ),
            &format!(
                "Die Formatversion {} des Buchungsstapels ist nicht beschrieben (gelesen werden 10 bis 13).",
                f[4]
            ),
        ));
    }
    let datum = |i: usize| {
        NaiveDate::parse_from_str(f[i], "%Y%m%d")
            .ok()
            .filter(|_| f[i].len() == 8)
    };
    let laenge: usize = f[13].parse().unwrap_or(0);
    if f[13].len() != 1 || !(4..=8).contains(&laenge) {
        return Err(err(
            Some(14),
            &format!("Sachkontenlänge {} outside 4 to 8", f[13]),
            &format!("Sachkontenlänge {} liegt nicht zwischen 4 und 8.", f[13]),
        ));
    }
    let (Some(beginn), Some(von), Some(bis)) = (datum(12), datum(14), datum(15)) else {
        return Err(err(
            Some(13),
            "Wirtschaftsjahresbeginn, Datum von or Datum bis is no date",
            "Wirtschaftsjahresbeginn, Datum von oder Datum bis ist kein Datum.",
        ));
    };
    if von > bis || von < beginn || bis > wj_ende(beginn) {
        return Err(err(
            Some(15),
            "the period does not lie in the one Wirtschaftsjahr of the batch (the Belegdatum carries no year)",
            "Der Zeitraum liegt nicht in dem einen Wirtschaftsjahr des Stapels (das Belegdatum trägt kein Jahr).",
        ));
    }
    let festschreibung = match f[20] {
        "0" => false,
        "1" => true,
        _ => {
            return Err(err(
                Some(21),
                "Festschreibung is neither 0 nor 1",
                "Festschreibung ist weder 0 noch 1.",
            ));
        }
    };
    let waehrung = text(f[21]).filter(|w| !w.is_empty()).unwrap_or_else(|| "EUR".into());
    if waehrung != "EUR" {
        return Err(err(
            Some(22),
            &format!("base currency {waehrung}: Decuma keeps books in euro"),
            &format!("Basiswährung {waehrung}: Decuma führt Bücher in Euro."),
        ));
    }
    let skr = text(f[26]).filter(|s| matches!(s.len(), 2 | 4) && ziffern(s));
    Ok(Vorlauf {
        kennzeichen,
        formatversion,
        beraternummer: f[10].parse().ok(),
        mandantennummer: f[11].parse().ok(),
        wirtschaftsjahr_beginn: beginn,
        sachkontenlaenge: laenge,
        von,
        bis,
        bezeichnung: text(f[16]).unwrap_or_default(),
        festschreibung,
        waehrung,
        sachkontenrahmen: skr,
    })
}

/// Reads a Buchungsstapel. One invalid line refuses the whole file: nothing is read in part.
pub fn lesen(datei: &str, bytes: &[u8]) -> Result<Stapel, Error> {
    let Some((inhalt, zeichensatz)) = dekodieren(bytes) else {
        return Err(fehler(
            datei,
            1,
            None,
            "the text is neither UTF-8 with a byte order mark nor Windows-1252",
            "Der Text ist weder UTF-8 mit Byte-Order-Mark noch Windows-1252.",
        ));
    };
    let mut zeilen: Vec<&str> = inhalt.split('\n').map(|z| z.strip_suffix('\r').unwrap_or(z)).collect();
    if zeilen.last() == Some(&"") {
        zeilen.pop();
    }
    let vorlauf = lesen_vorlauf(datei, zeilen.first().copied().unwrap_or_default())?;
    if zeilen.len() < 2 {
        return Err(fehler(
            datei,
            2,
            None,
            "the line of column headings is missing",
            "Die Zeile mit den Spaltenüberschriften fehlt.",
        ));
    }
    let n = spalten(vorlauf.formatversion).unwrap_or(125);
    let laenge = vorlauf.sachkontenlaenge;
    let mut out = vec![];
    for (i, z) in zeilen.iter().enumerate().skip(2) {
        let nr = i + 1;
        let f = felder(z);
        let err = |feld: usize, en: &str, de: &str| fehler(datei, nr, Some(feld), en, de);
        if f.len() != n {
            return Err(fehler(
                datei,
                nr,
                None,
                &format!("{} fields; format version {} has {n}", f.len(), vorlauf.formatversion),
                &format!(
                    "{} Felder; die Formatversion {} hat {n}.",
                    f.len(),
                    vorlauf.formatversion
                ),
            ));
        }
        let b = betrag(f[0]).ok_or_else(|| {
            err(
                1,
                "Umsatz missing or not as 1234,56 (positive, not zero)",
                "Umsatz fehlt oder steht nicht als 1234,56 (positiv, nicht null).",
            )
        })?;
        let s = seite(f[1]).ok_or_else(|| {
            err(
                2,
                "Soll/Haben-Kennzeichen missing or neither S nor H; it is never assumed",
                "Soll/Haben-Kennzeichen fehlt oder ist weder S noch H; es wird nie angenommen.",
            )
        })?;
        let w = text(f[2]).ok_or_else(|| err(3, "currency not quoted", "Währung steht nicht in Anführungszeichen."))?;
        if !w.is_empty() && w != vorlauf.waehrung {
            return Err(err(
                3,
                &format!("amount in {w}: a line in a foreign currency is not taken over and not converted"),
                &format!("Betrag in {w}: eine Zeile in fremder Währung wird nicht übernommen und nicht umgerechnet."),
            ));
        }
        let k = konto(f[6], laenge).ok_or_else(|| {
            err(
                7,
                "Konto missing or no account number",
                "Konto fehlt oder ist keine Kontonummer.",
            )
        })?;
        let g = konto(f[7], laenge).ok_or_else(|| {
            err(
                8,
                "Gegenkonto missing or no account number",
                "Gegenkonto fehlt oder ist keine Kontonummer.",
            )
        })?;
        let mut key = bu(f[8])
            .ok_or_else(|| {
                err(
                    9,
                    "BU-Schlüssel not one to four digits",
                    "BU-Schlüssel hat nicht eine bis vier Ziffern.",
                )
            })?
            .wert;
        let datum = belegdatum(f[9], vorlauf.wirtschaftsjahr_beginn).ok_or_else(|| {
            err(
                10,
                "Belegdatum missing or no day and month",
                "Belegdatum fehlt oder ist kein Tag und Monat.",
            )
        })?;
        let belegfeld1 = text(f[10]).ok_or_else(|| {
            err(
                11,
                "Belegfeld 1 not quoted",
                "Belegfeld 1 steht nicht in Anführungszeichen.",
            )
        })?;
        let belegfeld2 = text(f[11]).ok_or_else(|| {
            err(
                12,
                "Belegfeld 2 not quoted",
                "Belegfeld 2 steht nicht in Anführungszeichen.",
            )
        })?;
        let beleglink_guid = guid(&text(f[19]).unwrap_or_default()).unwrap_or_default();
        let faelligkeit = match f.get(116).copied().unwrap_or_default() {
            "" => None,
            x => Some(
                NaiveDate::parse_from_str(x, "%d%m%Y")
                    .ok()
                    .filter(|_| x.len() == 8)
                    .ok_or_else(|| {
                        err(
                            117,
                            "Fälligkeit is no date (day, month, year)",
                            "Fälligkeit ist kein Datum (Tag, Monat, Jahr).",
                        )
                    })?,
            ),
        };
        // Field 13: a Skonto is checked by its own pattern; a line that carries one is not taken
        // over (the import books the Umsatz only, it would drop the Skonto).
        match skonto(f[12]) {
            None => {
                return Err(err(
                    13,
                    "Skonto not as 1,00 to 99999999,99 (the first digit not 0)",
                    "Skonto steht nicht als 1,00 bis 99999999,99 (erste Ziffer nicht 0).",
                ));
            }
            Some(Some(_)) => {
                return Err(err(
                    13,
                    "a line with a Skonto is not taken over; export the payment and the Skonto as separate lines",
                    "Eine Zeile mit Skonto wird nicht übernommen; exportiere Zahlung und Skonto als getrennte Zeilen.",
                ));
            }
            Some(None) => {}
        }
        let txt = text(f[13]).ok_or_else(|| {
            err(
                14,
                "Buchungstext not quoted",
                "Buchungstext steht nicht in Anführungszeichen.",
            )
        })?;
        let festschreibung = match f.get(113).copied().unwrap_or_default() {
            "" | "0" => false,
            "1" => true,
            _ => {
                return Err(err(
                    114,
                    "Festschreibung is neither empty, 0 nor 1",
                    "Festschreibung ist weder leer, 0 noch 1.",
                ));
            }
        };
        let mut generalumkehr = match f.get(117).copied().unwrap_or_default() {
            "" | "\"\"" | "\"0\"" => false,
            "\"1\"" | "\"G\"" => true,
            _ => {
                return Err(err(
                    118,
                    "Generalumkehr is neither 0, 1 nor G",
                    "Generalumkehr ist weder 0, 1 noch G.",
                ));
            }
        };
        // The former keys of the Generalumkehr (kb: 20 alone, 2 before a one-digit key, 80 with
        // the suspension of the automatic function) become the mark and leave the key.
        if key.len() == 2 && (key.starts_with('2') || key == "80") {
            generalumkehr = true;
            key = match key.as_str() {
                "20" => String::new(),
                "80" => "40".into(),
                x => x[1..].into(),
            };
        }
        let (soll, haben) = if s == Seite::Soll { (k.0, g.0) } else { (g.0, k.0) };
        // Fields 43 and 119 matter only for the keys that name them; a value that is no number is
        // read as missing (the key then asks).
        let sachverhalt = f
            .get(42)
            .map(|x| x.trim_matches('"'))
            .filter(|x| ziffern(x))
            .map(String::from);
        let steuersatz = f
            .get(118)
            .map(|x| x.trim_matches('"'))
            .filter(|x| !x.is_empty())
            .and_then(|x| x.replace(',', ".").parse().ok());
        out.push(Line {
            nr,
            datum,
            betrag: b,
            soll,
            haben,
            bu: key,
            belegfeld1,
            text: txt,
            generalumkehr,
            festschreibung,
            sachverhalt,
            steuersatz,
            belegfeld2,
            faelligkeit,
            beleglink_guid,
        });
    }
    Ok(Stapel {
        vorlauf,
        zeilen: out,
        zeichensatz: zeichensatz.into(),
    })
}

/// How the amount of a line relates to the tax (kb steuerschluessel-und-automatikkonten-im-datev-format.md,
/// "Reihenfolge der Auflösung", step 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Betragsart {
    /// The amount includes the tax: net = amount / (1 + rate).
    Brutto,
    /// The amount is the base and the tax comes on top (Erwerb, § 13b UStG).
    Aufgeschlagen,
    /// No tax: the amount is the base.
    Ohne,
}

/// An own treatment: the Steuerschlüssel, its rate and how the amount is read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Behandlung {
    pub schluessel: String,
    pub satz: Betrag,
    #[serde(rename = "amount")]
    pub betrag: Betragsart,
    #[serde(default)]
    pub ohne_vorsteuer: bool,
}

/// What a key or an account means: one treatment, a treatment per rate of field 119, one per
/// Sachverhalt of field 43, or a Rückfrage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Eintrag {
    Fest(Behandlung),
    NachSatz(BTreeMap<String, Behandlung>),
    NachSachverhalt {
        satz: Betrag,
        #[serde(rename = "amount")]
        betrag: Betragsart,
        ohne_vorsteuer: bool,
    },
    Rueckfrage,
}

/// The tax meaning of keys and accounts: rule data and the Mandant's answers, never a guess. An
/// answer remembered for a key that depends on field 43 or 119 is stored under `<key>|43=<value>`
/// or `<key>|119=<rate>`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Zuordnung {
    pub schluessel: BTreeMap<String, Eintrag>,
    /// Keys that suspend the automatic function of an account for the line (no tax).
    pub aufhebung: BTreeSet<String>,
    /// Accounts with an automatic function.
    pub automatik: BTreeMap<String, Eintrag>,
    /// Field 43: the treatment at 19 and at 7 percent.
    pub sachverhalt: BTreeMap<String, (String, String)>,
}

impl Zuordnung {
    /// The key of an own treatment for the export: an answer of the Mandant or a fixed row, the
    /// shortest key first, the lowest number on a tie (requirements: 19 percent Umsatzsteuer "3").
    pub fn bu_fuer(&self, eigen: &str) -> Option<&str> {
        let mut k: Vec<&str> = self
            .schluessel
            .iter()
            .filter(|(bu, e)| {
                !bu.contains('|') && matches!(e, Eintrag::Fest(b) if b.schluessel == eigen && !b.ohne_vorsteuer)
            })
            .map(|(bu, _)| bu.as_str())
            .collect();
        k.sort_by_key(|b| (b.len(), b.parse::<u32>().unwrap_or(u32::MAX)));
        k.first().copied()
    }
}

/// The rule data of art `datev`, kennung `schluessel` (one year) for a Kontenrahmen ("skr03",
/// "skr04"), as a Zuordnung. Key 40 suspends the automatic function (kb datev-format-export-und-import.md).
pub fn tabelle(eintraege: &[serde_json::Value], kontenrahmen: &str) -> Zuordnung {
    let s = |e: &serde_json::Value, k: &str| e.get(k).and_then(|v| v.as_str()).map(String::from);
    let betragsart = |e: &serde_json::Value| match s(e, "betrag").as_deref() {
        Some("brutto") => Some(Betragsart::Brutto),
        Some("aufgeschlagen") => Some(Betragsart::Aufgeschlagen),
        Some("ohne") => Some(Betragsart::Ohne),
        _ => None,
    };
    let satz = |e: &serde_json::Value| s(e, "satz").and_then(|x| x.parse::<Betrag>().ok()).unwrap_or_default();
    let ohne_vst = |e: &serde_json::Value| e.get("ohne_vorsteuer").and_then(|v| v.as_bool()).unwrap_or(false);
    let eintrag = |e: &serde_json::Value| -> Eintrag {
        let Some(art) = betragsart(e) else {
            return Eintrag::Rueckfrage;
        };
        if e.get("rueckfrage").is_some() {
            return Eintrag::Rueckfrage;
        }
        if let Some(m) = e.get("feld119").and_then(|v| v.as_object()) {
            return Eintrag::NachSatz(
                m.iter()
                    .filter_map(|(r, b)| {
                        Some((
                            r.clone(),
                            Behandlung {
                                schluessel: b.as_str()?.into(),
                                satz: r.parse().ok()?,
                                betrag: art,
                                ohne_vorsteuer: ohne_vst(e),
                            },
                        ))
                    })
                    .collect(),
            );
        }
        if e.get("feld43").and_then(|v| v.as_bool()) == Some(true) {
            return Eintrag::NachSachverhalt {
                satz: satz(e),
                betrag: art,
                ohne_vorsteuer: ohne_vst(e),
            };
        }
        match s(e, "behandlung") {
            Some(b) => Eintrag::Fest(Behandlung {
                schluessel: b,
                satz: satz(e),
                betrag: art,
                ohne_vorsteuer: ohne_vst(e),
            }),
            None => Eintrag::Rueckfrage,
        }
    };
    let mut zu = Zuordnung {
        aufhebung: ["40".to_string()].into(),
        ..Default::default()
    };
    for e in eintraege {
        let schluessel = s(e, "schluessel").unwrap_or_default();
        match s(e, "art").as_deref() {
            Some("bu") => {
                zu.schluessel
                    .insert(schluessel.trim_start_matches("bu:").into(), eintrag(e));
            }
            Some("feld43") => {
                if let (Some(a), Some(b)) = (s(e, "behandlung_19"), s(e, "behandlung_7")) {
                    zu.sachverhalt
                        .insert(schluessel.trim_start_matches("feld43:").into(), (a, b));
                }
            }
            Some("konto") if s(e, "kontenrahmen").as_deref() == Some(kontenrahmen) => {
                let bereich = schluessel.split_once(':').map_or("", |x| x.1);
                let (von, bis) = bereich.split_once('-').unwrap_or((bereich, bereich));
                let (Ok(a), Ok(b)) = (von.parse::<u32>(), bis.parse::<u32>()) else {
                    continue;
                };
                for n in a..=b {
                    zu.automatik
                        .insert(format!("{n:0>width$}", width = von.len()), eintrag(e));
                }
            }
            _ => {}
        }
    }
    zu
}

/// The Mandant's remembered answers over the table: an answer stays in force; one that differs
/// from a fixed row of the table is returned for confirmation as (key, answer, table) (kb
/// "Folgen für die Software"; datev-tabelle-012).
pub fn gemerkt_anwenden(
    zu: &mut Zuordnung,
    schluessel: Vec<(String, Behandlung)>,
    konten: Vec<(String, Behandlung)>,
) -> Vec<(String, String, String)> {
    let mut abweichend = vec![];
    for (k, b) in schluessel {
        if let Some(Eintrag::Fest(t)) = zu.schluessel.get(&k)
            && t.schluessel != b.schluessel
        {
            abweichend.push((k.clone(), b.schluessel.clone(), t.schluessel.clone()));
        }
        zu.schluessel.insert(k, Eintrag::Fest(b));
    }
    for (k, b) in konten {
        if let Some(Eintrag::Fest(t)) = zu.automatik.get(&k)
            && t.schluessel != b.schluessel
        {
            abweichend.push((k.clone(), b.schluessel.clone(), t.schluessel.clone()));
        }
        zu.automatik.insert(k, Eintrag::Fest(b));
    }
    abweichend
}

/// The tax derived from a line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Steuer {
    pub eigener_schluessel: String,
    /// The account that bears the net amount (the base).
    pub konto: String,
    /// The amount of the line.
    pub brutto: Betrag,
    /// The base (Bemessungsgrundlage).
    pub netto: Betrag,
    pub steuer: Betrag,
    /// The rate the table names for the line (checked against the own Steuerschlüssel's rate).
    pub satz: Betrag,
    pub vorsteuer_abziehbar: bool,
}

/// Why the tax of a line is not derived: a Rückfrage or a line to correct at the source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Offen {
    /// The table has no row for the key, marks it a Rückfrage, or its field 43 or 119 is missing
    /// (then `bu` names the field: `94|43=`): the Mandant names the own Steuerschlüssel.
    SchluesselUnbekannt {
        bu: String,
    },
    /// An account whose function the table marks a Rückfrage.
    KontoUnbekannt {
        konto: String,
    },
    /// A tax key on an account with automatic function (kb: open; never booked).
    SchluesselAufAutomatikkonto {
        bu: String,
        konto: String,
    },
    /// A keyed line naming two Sachkonten: the Mandant names the one bearing the net amount.
    NettokontoOffen,
    /// The amount does not divide evenly: the Mandant gives the tax of the line.
    RundungOffen,
    /// A Generalumkehr with a tax (kb: the reversal of the tax is an inference).
    GeneralumkehrMitSteuer,
    /// A suspension key on a line without an automatic account.
    AufhebungOhneAutomatik {
        bu: String,
    },
    ZweiAutomatikkonten,
}

impl Offen {
    pub fn text(&self) -> (String, String) {
        match self {
            Offen::SchluesselUnbekannt { bu } => match bu.split_once('|') {
                Some((k, f)) => (
                    format!(
                        "BU-Schlüssel {k} depends on field {}, which names no value the table resolves",
                        f.trim_end_matches(|c: char| c != '=').trim_end_matches('=')
                    ),
                    format!(
                        "Der BU-Schlüssel {k} hängt von Feld {} ab, das keinen Wert nennt, den die Tabelle auflöst.",
                        f.trim_end_matches(|c: char| c != '=').trim_end_matches('=')
                    ),
                ),
                None => (
                    format!("no own Steuerschlüssel is assigned to BU-Schlüssel {bu}"),
                    format!("Dem BU-Schlüssel {bu} ist kein eigener Steuerschlüssel zugeordnet."),
                ),
            },
            Offen::KontoUnbekannt { konto } => (
                format!("account {konto} has an automatic function without an own treatment"),
                format!("Das Konto {konto} hat eine Automatikfunktion ohne eigene Behandlung."),
            ),
            Offen::SchluesselAufAutomatikkonto { bu, konto } => (
                format!("BU-Schlüssel {bu} on account {konto}, which has an automatic function"),
                format!("BU-Schlüssel {bu} auf dem Konto {konto}, das eine Automatikfunktion hat."),
            ),
            Offen::NettokontoOffen => (
                "the line names two Sachkonten; which one bears the net amount is open".into(),
                "Die Zeile nennt zwei Sachkonten; welches den Nettobetrag trägt, ist offen.".into(),
            ),
            Offen::RundungOffen => (
                "the amount does not divide evenly into base and tax".into(),
                "Der Betrag teilt sich nicht glatt in Bemessungsgrundlage und Steuer.".into(),
            ),
            Offen::GeneralumkehrMitSteuer => (
                "a Generalumkehr with a tax is not taken over".into(),
                "Eine Generalumkehr mit Steuer wird nicht übernommen.".into(),
            ),
            Offen::AufhebungOhneAutomatik { bu } => (
                format!("BU-Schlüssel {bu} suspends an automatic function, but no account of the line has one"),
                format!("Der BU-Schlüssel {bu} hebt eine Automatik auf, aber kein Konto der Zeile hat eine."),
            ),
            Offen::ZweiAutomatikkonten => (
                "both accounts of the line have an automatic function".into(),
                "Beide Konten der Zeile haben eine Automatikfunktion.".into(),
            ),
        }
    }
}

/// The Mandant's answers for one line: the account bearing the net amount, the tax amount.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Antwort {
    pub nettokonto: Option<String>,
    pub steuer: Option<Betrag>,
    /// The due date of an invoice line whose Belegfeld 2 gives none.
    #[serde(default)]
    pub due_date: Option<NaiveDate>,
}

/// A rate as a key of field 119 and of the table: "19", "7", "16".
pub fn satz_text(b: Betrag) -> String {
    b.normalize().to_string()
}

/// The treatment of a key for one line: answers under `<key>|43=` or `<key>|119=` first, then the
/// key itself; field 43 and 119 resolved; the fourth digit from the right (kb "Vierte Stelle"):
/// 6 before a key in 500-599 or 700-799 switches the Vorsteuer off, any other a Rückfrage.
fn behandlung_des_schluessels(z: &Line, zu: &Zuordnung) -> Result<Behandlung, Offen> {
    let bu = z.bu.as_str();
    let f43 = format!("{bu}|43={}", z.sachverhalt.as_deref().unwrap_or(""));
    let f119 = format!("{bu}|119={}", z.steuersatz.map(satz_text).unwrap_or_default());
    let (key, ohne_vst) = if bu.len() == 4 {
        let rest = bu[1..].trim_start_matches('0');
        let n: u32 = rest.parse().unwrap_or(0);
        match (zu.schluessel.get(bu), &bu[..1]) {
            (Some(Eintrag::Fest(b)), _) => return Ok(b.clone()),
            (_, "6") if (500..600).contains(&n) || (700..800).contains(&n) => (rest.to_string(), true),
            _ => return Err(Offen::SchluesselUnbekannt { bu: bu.into() }),
        }
    } else {
        (bu.to_string(), false)
    };
    let gemerkt = [&f43, &f119]
        .into_iter()
        .find_map(|k| match zu.schluessel.get(k.as_str()) {
            Some(Eintrag::Fest(b)) if bu.len() < 4 => Some(b.clone()),
            _ => None,
        });
    let b = match (gemerkt, zu.schluessel.get(&key)) {
        (Some(b), _) => b,
        (None, Some(Eintrag::Fest(b))) => b.clone(),
        (None, Some(Eintrag::NachSatz(m))) => m
            .get(&z.steuersatz.map(satz_text).unwrap_or_default())
            .cloned()
            .ok_or(Offen::SchluesselUnbekannt { bu: f119 })?,
        (
            None,
            Some(Eintrag::NachSachverhalt {
                satz,
                betrag,
                ohne_vorsteuer,
            }),
        ) => {
            let (b19, b7) = z
                .sachverhalt
                .as_ref()
                .and_then(|v| zu.sachverhalt.get(v))
                .ok_or(Offen::SchluesselUnbekannt { bu: f43.clone() })?;
            let schluessel = match satz_text(*satz).as_str() {
                "19" => b19.clone(),
                "7" => b7.clone(),
                _ => return Err(Offen::SchluesselUnbekannt { bu: f43 }),
            };
            Behandlung {
                schluessel,
                satz: *satz,
                betrag: *betrag,
                ohne_vorsteuer: *ohne_vorsteuer,
            }
        }
        (None, _) => return Err(Offen::SchluesselUnbekannt { bu: bu.into() }),
    };
    // The fourth digit 6 applies only where the key's own treatment has a Vorsteuer to switch off.
    if ohne_vst && b.betrag != Betragsart::Aufgeschlagen {
        return Err(Offen::SchluesselUnbekannt { bu: bu.into() });
    }
    Ok(Behandlung {
        ohne_vorsteuer: b.ohne_vorsteuer || ohne_vst,
        ..b
    })
}

/// The tax of a line: a line with a tax key or on an automatic account is read by the table
/// (gross, base with tax on top, or no tax). Rounding and the net account are never chosen here:
/// without an answer they stay open.
pub fn steuer(z: &Line, zu: &Zuordnung, laenge: usize, antwort: Option<&Antwort>) -> Result<Option<Steuer>, Offen> {
    let konten = [&z.soll, &z.haben];
    let auto: Vec<&String> = konten.into_iter().filter(|k| zu.automatik.contains_key(*k)).collect();
    let (b, konto) = if !z.bu.is_empty() {
        let bu = z.bu.clone();
        if zu.aufhebung.contains(&bu) {
            return if auto.is_empty() {
                Err(Offen::AufhebungOhneAutomatik { bu })
            } else {
                Ok(None)
            };
        }
        if let Some(k) = auto.first() {
            return Err(Offen::SchluesselAufAutomatikkonto {
                bu,
                konto: (*k).clone(),
            });
        }
        let b = behandlung_des_schluessels(z, zu)?;
        let sach: Vec<&String> = konten.into_iter().filter(|k| k.len() == laenge).collect();
        let konto = match (sach.as_slice(), antwort.and_then(|a| a.nettokonto.as_ref())) {
            ([k], _) => (*k).clone(),
            (_, Some(k)) if konten.contains(&k) => k.clone(),
            _ => return Err(Offen::NettokontoOffen),
        };
        (b, konto)
    } else {
        match auto.as_slice() {
            [] => return Ok(None),
            [k] => match &zu.automatik[*k] {
                Eintrag::Fest(b) => (b.clone(), (*k).clone()),
                _ => return Err(Offen::KontoUnbekannt { konto: (*k).clone() }),
            },
            _ => return Err(Offen::ZweiAutomatikkonten),
        }
    };
    if z.generalumkehr && b.betrag != Betragsart::Ohne {
        return Err(Offen::GeneralumkehrMitSteuer);
    }
    let hundert = Betrag::from(100);
    let gegeben = antwort.and_then(|a| a.steuer);
    let (netto, steuer) = match b.betrag {
        Betragsart::Ohne => (z.betrag, Betrag::ZERO),
        Betragsart::Brutto => {
            let netto = z.betrag * hundert / (hundert + b.satz);
            if netto.round_dp(2) == netto {
                (netto, z.betrag - netto)
            } else {
                let s = gegeben.ok_or(Offen::RundungOffen)?;
                (z.betrag - s, s)
            }
        }
        Betragsart::Aufgeschlagen => {
            let s = z.betrag * b.satz / hundert;
            if s.round_dp(2) == s {
                (z.betrag, s)
            } else {
                (z.betrag, gegeben.ok_or(Offen::RundungOffen)?)
            }
        }
    };
    Ok(Some(Steuer {
        eigener_schluessel: b.schluessel,
        konto,
        brutto: z.betrag,
        netto,
        steuer,
        satz: b.satz,
        vorsteuer_abziehbar: !b.ohne_vorsteuer,
    }))
}

/// Debit and credit totals per account; a Generalumkehr lowers the totals of the opposite sides
/// (the credit total of `soll`, the debit total of `haben`), so the balance moves as usual.
pub fn verkehrszahlen(zeilen: &[Line]) -> BTreeMap<String, (Betrag, Betrag)> {
    let mut t: BTreeMap<String, (Betrag, Betrag)> = BTreeMap::new();
    for z in zeilen {
        if z.generalumkehr {
            t.entry(z.soll.clone()).or_default().1 -= z.betrag;
            t.entry(z.haben.clone()).or_default().0 -= z.betrag;
        } else {
            t.entry(z.soll.clone()).or_default().0 += z.betrag;
            t.entry(z.haben.clone()).or_default().1 += z.betrag;
        }
    }
    t
}

// Internal: kb jahreswechsel: a complete opening sums to zero
/// The opening entries of a batch: the lines against a Vortragskonto, their balances (Soll minus
/// Haben) and whether they cancel out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Eroeffnung {
    pub buchungen: usize,
    pub salden: BTreeMap<String, Betrag>,
    #[serde(rename = "total")]
    pub summe: Betrag,
    #[serde(rename = "complete")]
    pub vollstaendig: bool,
}

pub fn eroeffnung(zeilen: &[Line], vortragskonten: &BTreeSet<String>) -> Eroeffnung {
    let mut salden: BTreeMap<String, Betrag> = BTreeMap::new();
    let mut buchungen = 0;
    for z in zeilen {
        let mut hit = false;
        for (k, v) in [(&z.soll, z.betrag), (&z.haben, -z.betrag)] {
            if vortragskonten.contains(k) {
                *salden.entry(k.clone()).or_default() += v;
                hit = true;
            }
        }
        buchungen += usize::from(hit);
    }
    let summe: Betrag = salden.values().copied().sum();
    Eroeffnung {
        buchungen,
        salden,
        summe,
        vollstaendig: buchungen > 0 && summe.is_zero(),
    }
}

/// A batch of a year that is not the first of the business without opening entries: the format
/// carries no balances (kb "Was das Format nicht trägt"), so the import asks for the Summen- und
/// Saldenliste at the start of the Wirtschaftsjahr and derives nothing from the movements.
pub fn anfangsbestand_fehlt(e: &Eroeffnung, erstes_jahr: bool) -> bool {
    !erstes_jahr && e.buchungen == 0
}

// ---------------------------------------------------------------------------------------------
// Writer

/// Master data of the header line.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Stammdaten {
    pub beraternummer: Option<u32>,
    pub mandantennummer: Option<u32>,
    pub wirtschaftsjahr_beginn: NaiveDate,
    pub sachkontenlaenge: usize,
    /// SKR03 or SKR04: field 27 carries its two-digit number.
    pub kontenrahmen: Option<String>,
}

/// One gross line to write.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Satz {
    pub datum: NaiveDate,
    pub betrag: Betrag,
    pub soll: String,
    pub haben: String,
    /// The own Steuerschlüssel of the line, mapped to a BU-Schlüssel through the table.
    pub steuerschluessel: Option<String>,
    pub belegnummer: String,
    pub text: String,
    pub generalumkehr: bool,
    /// A Saldenvortrag entry of the opening.
    pub saldenvortrag: bool,
    /// The BU-Schlüssel a Buchung came in with (Umstieg): it goes out with the same key.
    #[serde(default)]
    pub bu: Option<String>,
    /// How a refusal names the Buchung ("Buchung 17").
    pub bezug: String,
}

pub struct Ausfuhr<'a> {
    pub stammdaten: Stammdaten,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub bezeichnung: String,
    pub festschreibung: bool,
    pub erzeugt_am: NaiveDateTime,
    pub saetze: Vec<Satz>,
    /// Whether the opening entries go along; `None` while not asked (kb: open, datev-stapel-008).
    pub eroeffnung: Option<bool>,
    pub zuordnung: &'a Zuordnung,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Datei {
    pub name: String,
    #[serde(skip)]
    #[schemars(skip)]
    pub bytes: Vec<u8>,
    #[serde(rename = "rows")]
    pub zeilen: usize,
    /// Lines whose Buchungstext was cut to 60 characters.
    pub gekuerzt: Vec<String>,
}

/// The heading of line 2: the kb's own names for the fields a journal uses, else the number.
fn ueberschriften(n: usize) -> String {
    (1..=n)
        .map(|i| match i {
            1 => "Umsatz".to_string(),
            2 => "Soll/Haben-Kennzeichen".into(),
            3 => "Währung".into(),
            7 => "Konto".into(),
            8 => "Gegenkonto".into(),
            9 => "BU-Schlüssel".into(),
            10 => "Belegdatum".into(),
            11 => "Belegfeld 1".into(),
            14 => "Buchungstext".into(),
            114 => "Festschreibung".into(),
            118 => "Generalumkehr".into(),
            _ => format!("Feld {i}"),
        })
        .collect::<Vec<_>>()
        .join(";")
}

pub fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// A text field (Buchungstext, Bezeichnung) with an apostrophe before a first character a
/// spreadsheet opening the file reads as a formula (`=`, `+`, `-`, `@`, tab, CR). Text fields only:
/// an amount, a date or a number stays as it is (DATEV reads it), and so does Belegfeld 1, whose
/// characters cannot form a formula call and which has no apostrophe in its allowed set.
pub fn formelsicher(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    }
}

/// Field 14 as written: formula-safe, up to 60 characters, cut with a notice.
pub fn textfeld(s: &str) -> (String, bool) {
    let s = formelsicher(s);
    let n = s.chars().count();
    (quote(&s.chars().take(60).collect::<String>()), n > 60)
}

/// Belegfeld 1 (kb): up to 36 of letters without umlauts, digits, `_ $ & % * + - /`.
pub fn belegnummer_gueltig(s: &str) -> bool {
    s.chars().count() <= 36 && s.chars().all(|c| c.is_ascii_alphanumeric() || "_$&%*+-/".contains(c))
}

/// Windows-1252 bytes of a text, `None` when a character has no place there or is a control
/// character (kb: reported before the export, never replaced).
pub fn kodieren(s: &str) -> Option<Vec<u8>> {
    s.chars()
        .map(|c| match c as u32 {
            0..=0x1F | 0x7F => None,
            x @ (0x20..=0x7E | 0xA0..=0xFF) => Some(x as u8),
            _ => CP1252.iter().position(|x| *x == Some(c)).map(|i| 0x80 + i as u8),
        })
        .collect()
}

fn kontonummer(k: &str) -> String {
    let t = k.trim_start_matches('0');
    if t.is_empty() { k.to_string() } else { t.to_string() }
}

fn ein(b: bool) -> &'static str {
    if b { "1" } else { "0" }
}

/// Writes the journal of a period: one Buchungsstapel per Wirtschaftsjahr, gross lines with the
/// BU-Schlüssel of the table and no tax line, Windows-1252 with CR LF. Every line the format
/// cannot carry refuses the export and is named; nothing is written with a default.
pub fn schreiben(a: &Ausfuhr) -> Result<Vec<Datei>, Error> {
    let m = &a.stammdaten;
    let (Some(berater), Some(mandant)) = (m.beraternummer, m.mandantennummer) else {
        return Err(Error::new(
            Code::Validation,
            "the DATEV export needs the Beraternummer and the Mandantennummer; no number is invented",
        )
        .de("Für den DATEV-Export fehlen Beraternummer und Mandantennummer; Decuma erfindet keine Nummer.")
        .next(
            "Enter the Beraternummer and Mandantennummer the recipient of the file uses (betrieb.set_datev), then export again.",
        )
        .next_de(
            "Trag die Berater- und Mandantennummer ein, die der Empfänger der Datei verwendet, und exportiere dann erneut.",
        ));
    };
    let vortrag = a.saetze.iter().any(|s| s.saldenvortrag);
    if vortrag && a.eroeffnung.is_none() {
        return Err(Error::new(Code::Conflict, "the period holds the opening entries; say whether they go into the export")
            .de("Der Zeitraum enthält die Eröffnungsbuchungen; sag, ob sie mit exportiert werden.")
            .next("Export again with eroeffnung true or false, as agreed with the recipient (a recipient who carries the balances forward itself would count them twice).")
            .next_de("Exportiere erneut mit oder ohne Eröffnungsbuchungen, wie mit dem Empfänger abgesprochen; trägt er die Salden selbst vor, stünden sie doppelt."));
    }
    let mut probleme: Vec<(String, String)> = vec![];
    let mut dateien = vec![];
    let mut beginn = m.wirtschaftsjahr_beginn;
    while wj_ende(beginn) < a.von {
        beginn = beginn.checked_add_months(Months::new(12)).unwrap_or(beginn);
    }
    while beginn <= a.bis {
        let (von, bis) = (a.von.max(beginn), a.bis.min(wj_ende(beginn)));
        let ts = format!(
            "{}{:03}",
            a.erzeugt_am.format("%Y%m%d%H%M%S"),
            a.erzeugt_am.and_utc().timestamp_subsec_millis()
        );
        let kr = m
            .kontenrahmen
            .as_deref()
            .map(|k| k.trim_start_matches(|c: char| !c.is_ascii_digit()))
            .unwrap_or("");
        let vorlauf = [
            quote("EXTF"),
            VORLAUFVERSION.to_string(),
            "21".into(),
            quote("Buchungsstapel"),
            FORMATVERSION.to_string(),
            ts,
            String::new(),
            quote(""),
            quote(""),
            quote(""),
            berater.to_string(),
            mandant.to_string(),
            beginn.format("%Y%m%d").to_string(),
            m.sachkontenlaenge.to_string(),
            von.format("%Y%m%d").to_string(),
            bis.format("%Y%m%d").to_string(),
            quote(&formelsicher(&a.bezeichnung).chars().take(30).collect::<String>()),
            quote(""),
            "1".into(),
            "0".into(),
            ein(a.festschreibung).into(),
            quote("EUR"),
            String::new(),
            quote(""),
            String::new(),
            String::new(),
            quote(kr),
            String::new(),
            String::new(),
            quote(""),
            quote(""),
        ]
        .join(";");
        let n = spalten(FORMATVERSION).unwrap_or(125);
        let mut text = vec![vorlauf, ueberschriften(n)];
        let mut gekuerzt = vec![];
        for s in a.saetze.iter().filter(|s| (von..=bis).contains(&s.datum)) {
            if s.saldenvortrag && a.eroeffnung == Some(false) {
                continue;
            }
            let mut p =
                |en: String, de: String| probleme.push((format!("{}: {en}", s.bezug), format!("{}: {de}", s.bezug)));
            if s.betrag <= Betrag::ZERO {
                p(
                    "an amount of 0,00 cannot stand as a line".into(),
                    "ein Betrag von 0,00 kann nicht als Zeile stehen".into(),
                );
            }
            if !belegnummer_gueltig(&s.belegnummer) {
                p(
                    format!(
                        "Belegnummer {:?} holds characters Belegfeld 1 does not allow (or is longer than 36)",
                        s.belegnummer
                    ),
                    format!(
                        "die Belegnummer „{}“ enthält Zeichen, die Belegfeld 1 nicht zulässt (oder ist länger als 36)",
                        s.belegnummer
                    ),
                );
            }
            if kodieren(&s.text).is_none() {
                p(
                    "the Buchungstext holds a character Windows-1252 cannot carry".into(),
                    "der Buchungstext enthält ein Zeichen, das Windows-1252 nicht darstellen kann".into(),
                );
            }
            let auto = |k: &str| {
                [&s.soll, &s.haben]
                    .iter()
                    .any(|x| matches!(a.zuordnung.automatik.get(*x), Some(Eintrag::Fest(b)) if b.schluessel == k))
            };
            let key = match s.steuerschluessel.as_deref() {
                _ if s.bu.is_some() => s.bu.as_deref().unwrap_or_default(),
                None => "",
                Some(k) if auto(k) => "",
                Some(k) => a.zuordnung.bu_fuer(k).unwrap_or_else(|| {
                    p(
                        format!("no BU-Schlüssel is assigned to Steuerschlüssel {k}"),
                        format!("dem Steuerschlüssel {k} ist kein BU-Schlüssel zugeordnet"),
                    );
                    ""
                }),
            };
            let (tf, cut) = textfeld(&s.text);
            if cut {
                gekuerzt.push(s.bezug.clone());
            }
            let mut f = vec![String::new(); n];
            f[0] = format!("{:.2}", s.betrag).replace('.', ",");
            f[1] = quote("S");
            f[6] = kontonummer(&s.soll);
            f[7] = kontonummer(&s.haben);
            f[8] = quote(key);
            f[9] = s.datum.format("%d%m").to_string();
            f[10] = quote(&s.belegnummer);
            f[13] = tf;
            if s.generalumkehr {
                f[117] = quote("1");
            }
            text.push(f.join(";"));
        }
        let zeilen = text.len() - 2;
        let inhalt = text.join("\r\n") + "\r\n";
        let bytes = kodieren_datei(&inhalt);
        dateien.push(Datei {
            name: format!(
                "EXTF_Buchungsstapel_{}_{}.csv",
                von.format("%Y%m%d"),
                bis.format("%Y%m%d")
            ),
            bytes,
            zeilen,
            gekuerzt,
        });
        beginn = beginn
            .checked_add_months(Months::new(12))
            .unwrap_or(a.bis.succ_opt().unwrap_or(a.bis));
    }
    if !probleme.is_empty() {
        let en: Vec<_> = probleme.iter().map(|p| p.0.as_str()).collect();
        let de: Vec<_> = probleme.iter().map(|p| p.1.as_str()).collect();
        return Err(Error::new(Code::Conflict, format!("the DATEV-Format cannot carry these Buchungen: {}", en.join("; ")))
            .de(format!("Diese Buchungen kann das DATEV-Format nicht tragen: {}", de.join("; ")))
            .next("Correct the named Buchungen by a Storno and a new Buchung, or leave the period out, then export again.")
            .next_de("Berichtige die genannten Buchungen mit Storno und neuer Buchung oder lass den Zeitraum weg, dann exportiere erneut."));
    }
    Ok(dateien)
}

/// The whole file in Windows-1252; texts were checked line by line, so a character without a place
/// here can only come from a heading or a number and does not occur.
fn kodieren_datei(s: &str) -> Vec<u8> {
    s.chars()
        .map(|c| match c as u32 {
            x @ (0..=0x7F | 0xA0..=0xFF) => x as u8,
            _ => CP1252
                .iter()
                .position(|x| *x == Some(c))
                .map_or(b'?', |i| 0x80 + i as u8),
        })
        .collect()
}

// ---------- Offene Posten, Debitoren/Kreditoren and Belegpaket (#216) ----------
// kb accounting/datev-format-export-und-import.md, sections "Fälligkeit und Zahlungsbedingungen im
// Buchungsstapel", "Debitoren/Kreditoren: Feldpositionen für die Übernahme von Kontakten" and "Was
// Quellprogramme für Belege und Kontakte ausgeben" (read 2026-11-27); cases datev-opos-*,
// datev-stamm-*, datev-beleg-*.

/// The GUID in a Beleglink (`BEDI "<guid>"`, quotes already undoubled), lower case: GUIDs compare
/// without regard to case (RFC 4122, section 3).
pub fn guid(link: &str) -> Option<String> {
    let g = link.split('"').nth(1).unwrap_or(link).trim();
    let teile: Vec<usize> = g.split('-').map(str::len).collect();
    (teile == [8, 4, 4, 4, 12] && g.chars().all(|c| c == '-' || c.is_ascii_hexdigit())).then(|| g.to_ascii_lowercase())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Partnerart {
    Debitor,
    Kreditor,
}

/// Debitor or Kreditor by the number of a Personenkonto: only with Sachkontenlänge 4 are the ranges
/// known (Debitoren 10000 to 69999, Kreditoren 70000 to 99999); otherwise `None`, the product asks.
pub fn partnerart(konto: &str, laenge: usize) -> Option<Partnerart> {
    (laenge == 4 && konto.len() == 5 && ziffern(konto) && konto >= "10000").then(|| {
        if konto < "70000" {
            Partnerart::Debitor
        } else {
            Partnerart::Kreditor
        }
    })
}

/// What Belegfeld 2 of a line on a Personenkonto means.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Belegfeld2 {
    Leer,
    /// A due date (six digits, day, month, year).
    Faelligkeit,
    /// Field 117 is filled: Belegfeld 2 does not count for the due date.
    NichtGenutzt,
    /// A key of one to four digits (payment term, bank): no due date without its payment term.
    Zahlungssteuerung,
    /// `9`: excluded from payments and dunning.
    Ausschluss,
    /// Neither a date nor a key.
    Ungueltig,
    /// On a payment or credit line: a document number.
    Belegnummer,
}

/// A line on a Personenkonto: an invoice (Debitor in Soll, Kreditor in Haben) or a payment or
/// credit (the other side). A Generalumkehr turns the side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Posten {
    pub nr: usize,
    #[serde(rename = "payment")]
    pub zahlung: bool,
    pub personenkonto: String,
    pub partnerart: Partnerart,
    pub belegfeld1: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub faelligkeit: Option<NaiveDate>,
    pub belegfeld2: Belegfeld2,
}

impl Posten {
    /// An invoice whose Belegfeld 2 says something other than a due date: the product asks for it.
    pub fn frage(&self) -> bool {
        !self.zahlung
            && matches!(
                self.belegfeld2,
                Belegfeld2::Zahlungssteuerung | Belegfeld2::Ausschluss | Belegfeld2::Ungueltig
            )
    }
}

fn belegfeld2_datum(b: &str) -> Option<NaiveDate> {
    if b.len() != 6 || !ziffern(b) {
        return None;
    }
    NaiveDate::from_ymd_opt(
        2000 + b[4..].parse::<i32>().ok()?,
        b[2..4].parse().ok()?,
        b[..2].parse().ok()?,
    )
}

/// The lines of a batch on a Personenkonto of known kind, as invoice or payment.
pub fn posten(zeilen: &[Line], laenge: usize) -> Vec<Posten> {
    zeilen
        .iter()
        .filter_map(|z| {
            let (konto, art, im_soll) = [(&z.soll, true), (&z.haben, false)]
                .into_iter()
                .find_map(|(k, soll)| Some((k.clone(), partnerart(k, laenge)?, soll != z.generalumkehr)))?;
            let zahlung = im_soll != (art == Partnerart::Debitor);
            let b = z.belegfeld2.as_str();
            let (faelligkeit, belegfeld2) = match (zahlung, z.faelligkeit) {
                (true, _) if b.is_empty() => (None, Belegfeld2::Leer),
                (true, _) => (None, Belegfeld2::Belegnummer),
                (false, Some(f)) => (
                    Some(f),
                    if b.is_empty() {
                        Belegfeld2::Leer
                    } else {
                        Belegfeld2::NichtGenutzt
                    },
                ),
                (false, None) if b.is_empty() => (None, Belegfeld2::Leer),
                (false, None) => match belegfeld2_datum(b) {
                    Some(d) => (Some(d), Belegfeld2::Faelligkeit),
                    None if b == "9" => (None, Belegfeld2::Ausschluss),
                    None if b.len() <= 4 && ziffern(b) => (None, Belegfeld2::Zahlungssteuerung),
                    None => (None, Belegfeld2::Ungueltig),
                },
            };
            Some(Posten {
                nr: z.nr,
                zahlung,
                personenkonto: konto,
                partnerart: art,
                belegfeld1: z.belegfeld1.clone(),
                betrag: z.betrag,
                faelligkeit,
                belegfeld2,
            })
        })
        .collect()
}

/// What stays open per Personenkonto and Belegfeld 1: the invoices less the payments with the same
/// key (kb: Belegfeld 1 is the key of the settlement). Settled keys are left out.
pub fn offen(posten: &[Posten]) -> Vec<(String, String, Betrag, Option<NaiveDate>)> {
    let mut m: BTreeMap<(String, String), (Betrag, Option<NaiveDate>)> = BTreeMap::new();
    for p in posten.iter().filter(|p| !p.zahlung) {
        let e = m.entry((p.personenkonto.clone(), p.belegfeld1.clone())).or_default();
        e.0 += p.betrag;
        e.1 = e.1.or(p.faelligkeit);
    }
    for p in posten.iter().filter(|p| p.zahlung) {
        if let Some(e) = m.get_mut(&(p.personenkonto.clone(), p.belegfeld1.clone())) {
            e.0 -= p.betrag;
        }
    }
    m.into_iter()
        .filter(|(_, (rest, _))| *rest > Betrag::ZERO)
        .map(|((k, b), (rest, f))| (k, b, rest, f))
        .collect()
}

/// Fields of a data line of Debitoren/Kreditoren, format version 5.
pub const KONTAKT_FELDER: usize = 254;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Bankverbindung {
    pub iban: String,
    pub bic: String,
    pub haupt: bool,
}

/// A business partner of a Debitoren/Kreditoren file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Kontakt {
    pub konto: String,
    /// `None`: the file does not settle it (Sachkontenlänge other than 4); asked.
    #[serde(rename = "role")]
    pub rolle: Option<Partnerart>,
    pub name: String,
    /// Field 7: 0 none given, 1 natural person, 2 company (also when empty).
    pub adressatentyp: u8,
    pub ust_idnr: String,
    #[serde(rename = "street")]
    pub strasse: String,
    #[serde(rename = "postal_code")]
    pub plz: String,
    #[serde(rename = "city")]
    pub ort: String,
    pub land: String,
    pub email: String,
    pub kundennummer: String,
    pub steuernummer: String,
    pub bankverbindungen: Vec<Bankverbindung>,
    pub zahlungsziel_tage: Option<u32>,
    pub skonto_prozent: Option<Betrag>,
}

/// A question of the contacts import: `rolle` or `zahlungsziel` of one Konto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct KontaktFrage {
    pub konto: String,
    #[serde(rename = "question")]
    pub frage: String,
    pub en: String,
    pub de: String,
}

/// Reads a Debitoren/Kreditoren file (category 16, version 5). A line with another number of
/// fields refuses the whole file; another kind of DATEV file is refused with its name.
pub fn kontakte_lesen(datei: &str, bytes: &[u8]) -> Result<(Vec<Kontakt>, Vec<KontaktFrage>), Error> {
    let Some((inhalt, _)) = dekodieren(bytes) else {
        return Err(fehler(
            datei,
            1,
            None,
            "the text is neither UTF-8 with a byte order mark nor Windows-1252",
            "Der Text ist weder UTF-8 mit Byte-Order-Mark noch Windows-1252.",
        ));
    };
    let zeilen: Vec<&str> = inhalt
        .split('\n')
        .map(|z| z.strip_suffix('\r').unwrap_or(z))
        .filter(|z| !z.is_empty())
        .collect();
    let v = felder(zeilen.first().copied().unwrap_or_default());
    if v.len() != HEADER_FELDER || !matches!(text(v[0]).as_deref(), Some("EXTF" | "DTVF")) {
        return Err(fehler(
            datei,
            1,
            None,
            "this is no DATEV-Format file",
            "Das ist keine Datei im DATEV-Format.",
        ));
    }
    if v[2] == "21" {
        return Err(Error::new(Code::Validation, format!("{datei}: the file is a Buchungsstapel, not a list of Debitoren and Kreditoren"))
            .de(format!("{datei}: Die Datei ist ein Buchungsstapel, keine Liste von Debitoren und Kreditoren."))
            .next("Add the file to the Umstieg as Buchungen (migration.add_file), or export the master data of Kunden and Lieferanten.")
            .next_de("Verwende die Datei in der Übernahme der Buchungen oder exportiere die Stammdaten der Kunden und Lieferanten."));
    }
    if v[1] != "700" || v[2] != "16" || text(v[3]).as_deref() != Some("Debitoren/Kreditoren") || v[4] != "5" {
        return Err(fehler(
            datei,
            1,
            Some(3),
            "no Debitoren/Kreditoren file of header version 700 and format version 5",
            "Keine Datei Debitoren/Kreditoren der Vorlaufversion 700 und Formatversion 5.",
        ));
    }
    let laenge: usize = v[13].parse().unwrap_or(0);
    if v[13].len() != 1 || !(4..=8).contains(&laenge) {
        return Err(fehler(
            datei,
            1,
            Some(14),
            &format!("Sachkontenlänge {} outside 4 to 8", v[13]),
            &format!("Sachkontenlänge {} liegt nicht zwischen 4 und 8.", v[13]),
        ));
    }
    let (mut out, mut fragen) = (vec![], vec![]);
    for (i, z) in zeilen.iter().enumerate().skip(2) {
        let nr = i + 1;
        let f = felder(z);
        if f.len() != KONTAKT_FELDER {
            return Err(fehler(
                datei,
                nr,
                None,
                &format!(
                    "{} fields; format version 5 has 254; no contact was taken over",
                    f.len()
                ),
                &format!(
                    "{} Felder; die Formatversion 5 hat 254. Kein Kontakt wurde übernommen.",
                    f.len()
                ),
            ));
        }
        let t = |n: usize| text(f[n - 1]).unwrap_or_default().trim().to_string();
        let konto = f[0].to_string();
        if konto.len() != laenge + 1 || !ziffern(&konto) || konto.bytes().all(|b| b == b'0') {
            return Err(fehler(
                datei,
                nr,
                Some(1),
                "Konto is no Personenkonto (Sachkontenlänge plus one digit)",
                "Konto ist kein Personenkonto (Sachkontenlänge plus eine Stelle).",
            ));
        }
        let typ = t(7);
        let name = match typ.as_str() {
            "1" => [t(5), t(4)]
                .into_iter()
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            "0" => t(6),
            _ => t(2),
        };
        let rolle = partnerart(&konto, laenge);
        if rolle.is_none() {
            fragen.push(KontaktFrage {
                konto: konto.clone(),
                frage: "rolle".into(),
                en: format!("Personenkonto {konto}: with Sachkontenlänge {laenge} the file does not say whether it is a Kunde or a Lieferant"),
                de: format!("Personenkonto {konto}: Bei Sachkontenlänge {laenge} sagt die Datei nicht, ob es ein Kunde oder ein Lieferant ist."),
            });
        }
        let zahl = |n: usize| f[n - 1].trim_matches('"').parse::<u32>().ok().filter(|x| *x > 0);
        let prozent = |n: usize| {
            f[n - 1]
                .trim_matches('"')
                .replace(',', ".")
                .parse::<Betrag>()
                .ok()
                .filter(|x| !x.is_zero())
        };
        let bedingung = zahl(109);
        let (mut ziel, mut skonto) = (None, None);
        let mut frage_ziel = |en: String, de: String| {
            fragen.push(KontaktFrage {
                konto: konto.clone(),
                frage: "zahlungsziel".into(),
                en,
                de,
            })
        };
        if let Some(b) = bedingung {
            frage_ziel(
                format!(
                    "Konto {konto}: payment term {b} is defined in a file of payment terms that was not added; give the payment term"
                ),
                format!(
                    "Konto {konto}: Die Zahlungsbedingung {b} steht in einer Datei Zahlungsbedingungen, die nicht vorliegt; gib das Zahlungsziel an."
                ),
            );
        } else if rolle == Some(Partnerart::Debitor) {
            ziel = zahl(110);
            skonto = prozent(111);
        } else if (112..=120).any(|n| zahl(n).is_some()) {
            frage_ziel(
                format!("Konto {konto}: the file gives several payment targets of a Kreditor; give the payment term"),
                format!(
                    "Konto {konto}: Die Datei nennt mehrere Zahlungsziele eines Kreditors; gib das Zahlungsziel an."
                ),
            );
        }
        let mut banken = vec![];
        for start in (41..=85).step_by(11).chain((165..=209).step_by(11)) {
            let iban = t(start + 4);
            if !iban.is_empty() {
                banken.push(Bankverbindung {
                    iban,
                    bic: t(start + 6),
                    haupt: t(start + 8) == "1",
                });
            }
        }
        let land = t(20);
        out.push(Kontakt {
            konto,
            rolle,
            name,
            adressatentyp: match typ.as_str() {
                "0" => 0,
                "1" => 1,
                _ => 2,
            },
            ust_idnr: if t(10).is_empty() { String::new() } else { t(9) + &t(10) },
            strasse: t(16),
            plz: t(18),
            ort: t(19),
            land: if land.is_empty() { "DE".into() } else { land },
            email: t(33),
            kundennummer: t(99),
            steuernummer: t(100),
            bankverbindungen: banken,
            zahlungsziel_tage: ziel,
            skonto_prozent: skonto,
        });
    }
    Ok((out, fragen))
}

/// A document of a Belegpaket: its GUID (lower case; empty: the document carries none), file name and bytes.
pub type Paketdokument = (String, String, Vec<u8>);

fn kein_paket(datei: &str) -> Error {
    Error::new(
        Code::Validation,
        format!("{datei}: the ZIP file is no Belegpaket and carries no link to Buchungen"),
    )
    .de(format!(
        "{datei}: Die ZIP-Datei ist kein Belegpaket und trägt keine Zuordnung zu Buchungen."
    ))
    .next("Unpack the file and add each Beleg on its own.")
    .next_de("Entpacke die Datei und füge jeden Beleg einzeln hinzu.")
}

/// Reads a Belegpaket: a ZIP file without folders with exactly one `document.xml` at its top
/// (Document_v060.xsd; kb accounting/datev-format-export-und-import.md, "Aufbau der document.xml").
/// The Beleg files are the `extension` elements of type `File` (attribute `name`) of each
/// `content/document`; every File of a document goes with that document's `guid` (empty: a document
/// without one, which goes to the Eingang). The `guid` of `archive`, the names of
/// `repository/level` and a `datafile` are never Beleg files. Any other ZIP file is refused.
pub fn belegpaket(datei: &str, bytes: &[u8]) -> Result<Vec<Paketdokument>, Error> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| kein_paket(datei))?;
    let namen: Vec<String> = zip.file_names().filter_map(|n| n.ok().map(|n| n.to_string())).collect();
    if namen.iter().any(|n| n.contains('/') || n.contains('\\'))
        || namen.iter().filter(|n| *n == "document.xml").count() != 1
    {
        return Err(kein_paket(datei));
    }
    let mut lies = |n: &str| -> Result<Vec<u8>, Error> {
        let mut b = vec![];
        zip.by_name(n)
            .map_err(|_| kein_paket(datei))?
            .take(20 * 1024 * 1024 + 1)
            .read_to_end(&mut b)
            .map_err(|_| kein_paket(datei))?;
        Ok(b)
    };
    let xml = lies("document.xml")?;
    let mut r = quick_xml::Reader::from_reader(xml.as_slice());
    // The path of open elements (local names) and the GUID of the open content/document.
    let mut buf: Vec<u8> = vec![];
    let mut out: Vec<(String, String)> = vec![];
    let mut pfad: Vec<Vec<u8>> = vec![];
    let mut aktuell: Option<String> = None;
    loop {
        let ev = r.read_event_into(&mut buf).map_err(|_| kein_paket(datei))?;
        let (e, leer) = match &ev {
            quick_xml::events::Event::Start(e) => (e.clone(), false),
            quick_xml::events::Event::Empty(e) => (e.clone(), true),
            quick_xml::events::Event::End(e) => {
                if e.local_name().as_ref() == b"document" {
                    aktuell = None;
                }
                pfad.pop();
                buf.clear();
                continue;
            }
            quick_xml::events::Event::Eof => break,
            _ => {
                buf.clear();
                continue;
            }
        };
        let attr = |k: &[u8]| {
            e.attributes()
                .flatten()
                .find(|a| a.key.local_name().as_ref().eq_ignore_ascii_case(k))
                .map(|a| String::from_utf8_lossy(&a.value).to_string())
        };
        let name = e.local_name().as_ref().to_vec();
        let eltern = pfad.last().map(Vec::as_slice);
        if name == b"document" && eltern == Some(b"content".as_slice()) && !leer {
            aktuell = Some(attr(b"guid").and_then(|g| guid(&g)).unwrap_or_default());
        } else if name == b"extension"
            && eltern == Some(b"document".as_slice())
            && attr(b"type").is_some_and(|t| t.rsplit(':').next() == Some("File"))
            && let (Some(g), Some(n)) = (&aktuell, attr(b"name"))
            && namen.contains(&n)
            && !out.iter().any(|x: &(String, String)| x.1 == n)
        {
            out.push((g.clone(), n));
        }
        if !leer {
            pfad.push(name);
        }
        buf.clear();
    }
    out.into_iter()
        .map(|(g, n)| {
            let b = lies(&n)?;
            if b.len() > 20 * 1024 * 1024 {
                return Err(kein_paket(datei));
            }
            Ok((g, n, b))
        })
        .collect()
}

/// How a document came to a Buchung.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Belegzuordnung {
    /// (file name, Belegfeld 1 of the Buchung, `guid` or `dateiname`, line number of the Buchung).
    pub zuordnung: Vec<(String, String, &'static str, usize)>,
    /// Files that go to the Eingang with a question.
    pub eingang: Vec<String>,
    /// Belegfeld 1 of Buchungen whose Beleglink names a GUID no document of the package carries.
    pub ohne_beleg: Vec<String>,
}

/// Lines that carry a Belegfeld 1 a single document belongs to: the one invoice with that number
/// and the payments of it, or the one line with it. Two invoices (or two lines without a
/// Personenkonto) with the number: none (the document goes to the Eingang).
pub fn zeilen_zum_beleg<'a>(zeilen: &'a [Line], laenge: usize, belegfeld1: &str) -> Vec<&'a Line> {
    let treffer: Vec<&Line> = zeilen
        .iter()
        .filter(|z| !belegfeld1.is_empty() && z.belegfeld1 == belegfeld1)
        .collect();
    let zahlungen: BTreeSet<usize> = posten(&treffer.iter().map(|z| (*z).clone()).collect::<Vec<_>>(), laenge)
        .into_iter()
        .filter(|p| p.zahlung)
        .map(|p| p.nr)
        .collect();
    if treffer.iter().filter(|z| !zahlungen.contains(&z.nr)).count() == 1 || treffer.len() == 1 {
        treffer
    } else {
        vec![]
    }
}

/// Links documents to the lines of a batch: those of a package by the GUID of the Beleglink, single
/// files by their name without extension equal to Belegfeld 1 (`zeilen_zum_beleg`).
pub fn belege_zuordnen(
    zeilen: &[Line],
    laenge: usize,
    paket: &[(String, String)],
    einzeln: &[String],
) -> Belegzuordnung {
    let mut z = Belegzuordnung {
        zuordnung: vec![],
        eingang: vec![],
        ohne_beleg: vec![],
    };
    for (g, datei) in paket {
        // A document without a GUID belongs to no Buchung.
        let t: Vec<&Line> = zeilen
            .iter()
            .filter(|x| !g.is_empty() && &x.beleglink_guid == g)
            .collect();
        if t.is_empty() {
            z.eingang.push(datei.clone());
        }
        z.zuordnung
            .extend(t.iter().map(|x| (datei.clone(), x.belegfeld1.clone(), "guid", x.nr)));
    }
    z.ohne_beleg = zeilen
        .iter()
        .filter(|x| !x.beleglink_guid.is_empty() && !paket.iter().any(|p| p.0 == x.beleglink_guid))
        .map(|x| x.belegfeld1.clone())
        .collect();
    for datei in einzeln {
        let stamm = datei.rsplit_once('.').map_or(datei.as_str(), |x| x.0);
        let t = zeilen_zum_beleg(zeilen, laenge, stamm);
        if t.is_empty() {
            z.eingang.push(datei.clone());
        }
        z.zuordnung.extend(
            t.iter()
                .map(|x| (datei.clone(), x.belegfeld1.clone(), "dateiname", x.nr)),
        );
    }
    z
}

#[cfg(test)]
mod skonto_feld {
    // Field 13 by its own pattern (kb datev-format-export-und-import.md): below 1,00, a leading 0,
    // nine digits or a dot are refused.
    #[test]
    fn eigenes_pruefmuster() {
        use super::skonto;
        assert_eq!(skonto(""), Some(None));
        assert_eq!(skonto("1,00"), Some(Some("1.00".parse().unwrap())));
        assert_eq!(skonto("99999999,99"), Some(Some("99999999.99".parse().unwrap())));
        for x in ["0,99", "0,50", "01,00", "123456789,00", "1,0", "1.00", "-1,00"] {
            assert_eq!(skonto(x), None, "{x}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The writer's bytes read back by the reader: one gross line with a key, a Generalumkehr.
    #[test]
    fn hin_und_zurueck() {
        let zu = Zuordnung {
            schluessel: [(
                "9".to_string(),
                Eintrag::Fest(Behandlung {
                    schluessel: "VST_19".into(),
                    satz: Betrag::from(19),
                    betrag: Betragsart::Brutto,
                    ohne_vorsteuer: false,
                }),
            )]
            .into(),
            ..Default::default()
        };
        let satz = |betrag: &str, gu: bool| Satz {
            datum: NaiveDate::from_ymd_opt(2026, 3, 15).unwrap(),
            betrag: betrag.parse().unwrap(),
            soll: "4930".into(),
            haben: "70000".into(),
            steuerschluessel: (!gu).then(|| "VST_19".into()),
            belegnummer: "RE2026-001".into(),
            text: "Büro \"A\"; 50 €".into(),
            generalumkehr: gu,
            saldenvortrag: false,
            bu: None,
            bezug: "Buchung 1".into(),
        };
        let a = Ausfuhr {
            stammdaten: Stammdaten {
                beraternummer: Some(1001),
                mandantennummer: Some(1),
                wirtschaftsjahr_beginn: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
                sachkontenlaenge: 4,
                kontenrahmen: Some("SKR04".into()),
            },
            von: NaiveDate::from_ymd_opt(2026, 3, 1).unwrap(),
            bis: NaiveDate::from_ymd_opt(2026, 3, 31).unwrap(),
            bezeichnung: "Journal 03/2026".into(),
            festschreibung: false,
            erzeugt_am: NaiveDate::from_ymd_opt(2026, 11, 24)
                .unwrap()
                .and_hms_opt(12, 0, 0)
                .unwrap(),
            saetze: vec![satz("119.00", false), satz("50.00", true)],
            eroeffnung: None,
            zuordnung: &zu,
        };
        let d = schreiben(&a).unwrap();
        let s = lesen(&d[0].name, &d[0].bytes).unwrap();
        assert_eq!(s.vorlauf.sachkontenrahmen.as_deref(), Some("04"));
        assert_eq!(
            (s.zeilen[0].bu.as_str(), s.zeilen[0].text.as_str()),
            ("9", "Büro \"A\"; 50 €")
        );
        let st = steuer(&s.zeilen[0], &zu, 4, None).unwrap().unwrap();
        assert_eq!(
            (st.netto, st.steuer),
            ("100.00".parse().unwrap(), "19.00".parse().unwrap())
        );
        assert!(s.zeilen[1].generalumkehr);
    }

    /// A text field that a spreadsheet would read as a formula (`=`, `+`, `-`, `@`, tab, CR first)
    /// starts with an apostrophe; another text, the amount and the date stay as they are.
    #[test]
    fn a_text_a_spreadsheet_reads_as_a_formula_starts_with_an_apostrophe() {
        for (text, feld) in [
            ("=HYPERLINK(1)", "\"'=HYPERLINK(1)\""),
            ("+1", "\"'+1\""),
            ("-50,00", "\"'-50,00\""),
            ("@A1", "\"'@A1\""),
            ("Miete - März", "\"Miete - März\""),
        ] {
            assert_eq!(textfeld(text).0, feld, "{text}");
        }
        assert_eq!(
            textfeld(&format!("={}", "x".repeat(59))),
            (format!("\"'={}\"", "x".repeat(58)), true)
        );
        let zu = Zuordnung::default();
        let a = Ausfuhr {
            stammdaten: Stammdaten {
                beraternummer: Some(1001),
                mandantennummer: Some(1),
                wirtschaftsjahr_beginn: NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
                sachkontenlaenge: 4,
                kontenrahmen: Some("SKR04".into()),
            },
            von: NaiveDate::from_ymd_opt(2026, 3, 1).unwrap(),
            bis: NaiveDate::from_ymd_opt(2026, 3, 31).unwrap(),
            bezeichnung: "=Journal".into(),
            festschreibung: false,
            erzeugt_am: NaiveDate::from_ymd_opt(2026, 11, 24)
                .unwrap()
                .and_hms_opt(12, 0, 0)
                .unwrap(),
            saetze: vec![Satz {
                datum: NaiveDate::from_ymd_opt(2026, 3, 15).unwrap(),
                betrag: "119.00".parse().unwrap(),
                soll: "4930".into(),
                haben: "1800".into(),
                steuerschluessel: None,
                belegnummer: "-17".into(),
                text: "-Gutschrift".into(),
                generalumkehr: false,
                saldenvortrag: false,
                bu: None,
                bezug: "Buchung 1".into(),
            }],
            eroeffnung: None,
            zuordnung: &zu,
        };
        let d = schreiben(&a).unwrap();
        let text = String::from_utf8_lossy(&d[0].bytes).to_string();
        let zeilen: Vec<&str> = text.split("\r\n").collect();
        assert_eq!(felder(zeilen[0])[16], "\"'=Journal\"");
        let f = felder(zeilen[2]);
        assert_eq!(
            (f[0], f[9], f[10], f[13]),
            ("119,00", "1503", "\"-17\"", "\"'-Gutschrift\"")
        );
    }
}
