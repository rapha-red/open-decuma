//! A name as the ELSTER data sets take it. Character set Standard_E_V2 (188 characters, a subset of
//! ISO 8859-15), no line break, no space at either end, length in characters (kb
//! foundation/name-des-unternehmers-im-elster-datensatz.md, "Zeichensatz Standard_E_V2" and "Folgen
//! für die Software" Nr. 3 and 4; schema UStVA-2026.xsd, type StringZUBaseSType, documentation
//! package of ERiC 45.2.6.0, https://download.elster.de/download/eric/eric_45/ERiC-45.2.6.0-Dokumentation.zip,
//! retrieved 2026-12-02). Nothing is replaced silently: a refusal proposes a spelling the person confirms.

use decuma_commands::{Code, Error};
use serde_json::json;

/// A character of Standard_E_V2 other than a line break.
pub fn allowed(c: char) -> bool {
    matches!(c as u32, 0x20..=0x7e | 0xa1..=0xa3 | 0xa5 | 0xa7 | 0xaa..=0xac | 0xae..=0xb3 | 0xb5 | 0xb9..=0xbb
        | 0xbf..=0xff | 0x152..=0x153 | 0x160..=0x161 | 0x178 | 0x17d..=0x17e | 0x20ac)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    Empty,
    LineBreak,
    Edge,
    TooLong,
    Char(char),
}

/// Whether `s` fits a name field of `max` characters as it is.
pub fn check(s: &str, max: usize) -> Result<(), Fault> {
    if s.is_empty() {
        return Err(Fault::Empty);
    }
    if s.contains(['\n', '\r']) {
        return Err(Fault::LineBreak);
    }
    if s.trim() != s {
        return Err(Fault::Edge);
    }
    if s.chars().count() > max {
        return Err(Fault::TooLong);
    }
    match s.chars().find(|c| !allowed(*c)) {
        Some(c) => Err(Fault::Char(c)),
        None => Ok(()),
    }
}

/// The spelling proposed for typographic quotes, dashes and spaces; none where the set has no plain
/// counterpart (a letter outside Latin-1 such as Ł: no source names a transliteration).
pub fn proposal(s: &str) -> Option<String> {
    let p: String = s
        .chars()
        .filter(|c| *c != '\u{ad}')
        .map(|c| match c {
            '‘' | '’' | '‚' | '‛' | '′' => '\'',
            '“' | '”' | '„' | '‟' | '″' => '"',
            '–' | '—' | '‐' | '‑' | '−' => '-',
            '\u{a0}' | '\u{2009}' | '\u{202f}' => ' ',
            c => c,
        })
        .collect();
    (p != s && p.chars().all(allowed)).then_some(p)
}

/// The refusal of master data `field` (legal_name, short_name) for `s` (trimmed), if it does not fit.
pub fn refusal(field: &str, s: &str, max: usize) -> Option<Error> {
    let e = match check(s, max) {
        Ok(()) => return None,
        Err(Fault::Char(c)) => Error::new(
            Code::Validation,
            format!("{field}: ELSTER does not accept the character „{c}“"),
        )
        .de(format!("ELSTER nimmt das Zeichen „{c}“ im Namen nicht an.")),
        Err(Fault::LineBreak) => Error::new(Code::Validation, format!("{field}: a name has no line break"))
            .de("Ein Name hat keinen Zeilenumbruch."),
        Err(_) => Error::new(
            Code::Validation,
            format!("{field}: a name here has 1 to {max} characters"),
        )
        .de(format!("Ein Name hat hier 1 bis {max} Zeichen.")),
    };
    Some(match proposal(s).filter(|p| check(p, max).is_ok()) {
        Some(p) => e
            .next(format!("Confirm this spelling: {p}"))
            .next_de(format!("Bestätige diese Schreibweise: {p}"))
            .retry(json!({ field: p })),
        None if matches!(check(s, max), Err(Fault::Char(_))) => e
            .next("Write it with letters and signs ELSTER accepts.")
            .next_de("Schreibe ihn mit Zeichen, die ELSTER annimmt."),
        None => e
            .next("Shorten it, or set a short name for the short fields.")
            .next_de("Kürze ihn oder gib einen Kurznamen an."),
    })
}
