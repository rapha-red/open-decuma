//! The closed set of Kategorien of a line by the issuer's seat, the seat the signs of a Beleg tell,
//! and the Kategorie persons booked for the issuer before (kb umsatzsteuer/reverse-charge-
//! eingangsleistungen.md, "Keine deutsche Steuer ausgewiesen", "Frühere Kategorie als Vorschlag"). Pure.

use decuma_core::Betrag;

use crate::eingang::{Felder, ZeileFelder, Zustand};
use crate::kategorie_vorschlag::{Seat, vorschlagbar};
use crate::partner::{format_gueltig, normalisieren};
use crate::regeln::{KategorieRegel, SchluesselRegel, satz_text};

/// What a seat rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    /// A valid USt-IdNr. of another member state the printed state does not contradict, or a printed
    /// state abroad with the note on the recipient's liability (§ 14a Abs. 5 Satz 1 UStG); or at home.
    Number,
    /// The state of the printed address: it narrows the answers, it proves no seat (Abschnitt 3a.1
    /// Abs. 1 Satz 6 UStAE).
    Address,
    /// A person's answer on an earlier Beleg of that name.
    Kept,
    Unknown,
}

impl Basis {
    /// Whether the decision port is asked for an issuer abroad; else every choice is the person's,
    /// none preselected.
    pub fn proposes(self) -> bool {
        self == Basis::Number
    }
}

/// ISO 3166-1 codes outside the Gemeinschaftsgebiet: states, and the areas of kb "Keine deutsche
/// Steuer ausgewiesen", Regel 5 (§ 1 Abs. 2a UStG, Abschnitt 1.10 UStAE). Any other area: unknown.
const THIRD: &str = "AD AE AF AG AL AM AO AR AU AW AX AZ BA BB BD BF BH BI BJ BL BN BO BQ BR BS BT BW BY BZ CA CD CF CG CH CI CL CM CN CO CR CU CV CW DJ DM DO DZ EC EG ER ET FJ FM FO GA GB GD GE GF GG GH GI GL GM GN GP GQ GT GW GY HN HT ID IL IM IN IQ IR IS JE JM JO JP KE KG KH KI KM KN KP KR KW KZ LA LB LC LI LK LR LS LY MA MD ME MF MG MH MK ML MM MN MQ MR MU MV MW MX MY MZ NA NE NG NI NP NR NZ OM PA PE PG PH PK PS PW PY QA RE RS RU RW SA SB SC SD SG SL SM SN SO SR SS ST SV SX SY SZ TD TG TH TJ TL TM TN TO TR TT TV TW TZ UA UG US UY UZ VA VC VE VN VU WS YE YT ZA ZM ZW";

type Formats = [(String, Vec<String>)];

/// The seat a two-letter state code names; none for a code that is no state or an area to ask about.
pub fn seat_of_country(code: &str, formats: &Formats) -> Option<Seat> {
    let c = code.trim().to_uppercase();
    // Greece's USt-IdNr. has the prefix EL; Monaco belongs to France (§ 1 Abs. 2a Satz 2 UStG).
    let c = match c.as_str() {
        "GR" => "EL",
        "MC" => "FR",
        c => c,
    };
    match c {
        "DE" => Some(Seat::Domestic),
        "XI" => Some(Seat::NorthernIreland),
        _ if c.len() == 2 && THIRD.split(' ').any(|t| t == c) => Some(Seat::Abroad),
        _ if formats.iter().any(|(k, _)| k == c) => Some(Seat::Eu),
        _ => None,
    }
}

/// A place whose VAT territory is not the one of the state in the address (Regel 5): the state decides
/// nothing there. `postal` are the beginnings of its postal codes; a five-digit code of the state
/// outside them is the mainland, whatever street or village bears the name.
struct Territory {
    /// The states an address there may be read with (as in `country_code`).
    states: &'static [&'static str],
    postal: &'static [&'static str],
    names: &'static [&'static str],
}

const OWN_TERRITORY: [Territory; 10] = [
    Territory {
        states: &["ES"],
        postal: &["35", "38", "51", "52"],
        names: &[
            "canarias",
            "canary islands",
            "kanarische inseln",
            "kanaren",
            "gran canaria",
            "las palmas",
            "tenerife",
            "teneriffa",
            "santa cruz de tenerife",
            "fuerteventura",
            "lanzarote",
            "la palma",
            "la gomera",
            "el hierro",
            "ceuta",
            "melilla",
        ],
    },
    Territory {
        // Also areas the table does not name (975, 986 to 988): seat unknown.
        states: &["FR"],
        postal: &[
            "971", "972", "973", "974", "975", "976", "977", "978", "986", "987", "988",
        ],
        names: &[
            "guadeloupe",
            "martinique",
            "guyane",
            "französisch guyana",
            "french guiana",
            "réunion",
            "la reunion",
            "mayotte",
            "saint martin",
            "st martin",
            "saint barthélemy",
            "saint barthelemy",
            "saint pierre et miquelon",
            "nouvelle calédonie",
            "polynésie française",
            "wallis et futuna",
        ],
    },
    Territory {
        states: &["IT"],
        postal: &["22061", "23030", "23041", "4789", "00120"],
        names: &[
            "livigno",
            "campione d italia",
            "san marino",
            "vatican",
            "vatikan",
            "vatikanstadt",
            "città del vaticano",
        ],
    },
    Territory {
        states: &["NL"],
        postal: &[],
        names: &[
            "aruba",
            "curaçao",
            "curacao",
            "sint maarten",
            "st maarten",
            "bonaire",
            "saba",
            "sint eustatius",
        ],
    },
    Territory {
        states: &["DK"],
        postal: &[],
        names: &[
            "grönland",
            "greenland",
            "grønland",
            "kalaallit nunaat",
            "nuuk",
            "färöer",
            "faroe islands",
            "føroyar",
            "færøerne",
            "tórshavn",
            "torshavn",
        ],
    },
    Territory {
        states: &["FI"],
        postal: &["22"],
        names: &[
            "åland",
            "aland",
            "åland inseln",
            "ahvenanmaa",
            "mariehamn",
            "maarianhamina",
        ],
    },
    Territory {
        states: &["EL"],
        postal: &["63086", "63087"],
        names: &[
            "mount athos",
            "berg athos",
            "agion oros",
            "agio oros",
            "άγιον όρος",
            "άγιο όρος",
        ],
    },
    Territory {
        states: &["CY"],
        postal: &[],
        names: &[
            "nordzypern",
            "north cyprus",
            "northern cyprus",
            "kktc",
            "trnc",
            "kuzey kıbrıs",
            "lefkoşa",
            "girne",
            "gazimağusa",
            "akrotiri",
            "dhekelia",
        ],
    },
    Territory {
        states: &["ES", "FR", "GB"],
        postal: &[],
        names: &["andorra la vella", "principat d andorra", "gibraltar"],
    },
    Territory {
        // Helgoland and the free ports.
        states: &["DE"],
        postal: &["27498"],
        names: &["helgoland", "heligoland"],
    },
];
const FREE_PORT: [&str; 4] = ["freihafen", "free port", "freeport", "freihafengebiet"];
const BUESINGEN: [&str; 4] = ["büsingen", "buesingen", "busingen", "büsingen am hochrhein"];
const NORTHERN_IRELAND: [&str; 4] = ["northern ireland", "nordirland", "belfast", "north ireland"];

/// The words of the printed address, between single spaces: names match whole words only.
fn address_words(f: &Felder) -> String {
    let a = f
        .aussteller_anschrift
        .as_ref()
        .map(|a| a.wert.to_lowercase())
        .unwrap_or_default();
    let w: Vec<&str> = a
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    format!(" {} ", w.join(" "))
}

fn names(words: &str, places: &[&str]) -> bool {
    places.iter().any(|p| words.contains(&format!(" {p} ")))
}

fn postal_codes(words: &str) -> impl Iterator<Item = &str> {
    words
        .split(' ')
        .filter(|w| w.len() == 5 && w.bytes().all(|b| b.is_ascii_digit()))
}

fn address_printed(f: &Felder) -> bool {
    f.aussteller_anschrift
        .as_ref()
        .is_some_and(|a| !a.wert.trim().is_empty())
}

/// The state code as the rule data names it.
fn country_code(f: &Felder) -> Option<String> {
    let c = f.issuer_country.as_ref()?.wert.trim().to_uppercase();
    Some(if c == "GR" { "EL".into() } else { c })
}

/// The address names a place of OWN_TERRITORY of the state read (of any state when none was read).
fn own_territory(f: &Felder) -> bool {
    let words = address_words(f);
    let state = country_code(f);
    names(&words, &FREE_PORT)
        || OWN_TERRITORY
            .iter()
            .filter(|t| state.as_deref().is_none_or(|s| t.states.contains(&s)))
            .any(|t| {
                let mut codes = postal_codes(&words).peekable();
                match &state {
                    Some(_) if !t.postal.is_empty() && codes.peek().is_some() => {
                        codes.any(|c| t.postal.iter().any(|p| c.starts_with(p)))
                    }
                    _ => names(&words, t.names),
                }
            })
}

/// Büsingen is third country although its address is German.
fn buesingen(f: &Felder) -> bool {
    let words = address_words(f);
    let state = country_code(f);
    state.as_deref().is_none_or(|s| s == "DE" || s == "CH")
        && (names(&words, &BUESINGEN) || (state.as_deref() == Some("DE") && postal_codes(&words).any(|c| c == "78266")))
}

fn country(f: &Felder, formats: &Formats) -> Option<Seat> {
    f.issuer_country
        .as_ref()
        .and_then(|c| seat_of_country(&c.wert, formats))
}

/// The USt-IdNr. of another member state in its format, or one of Northern Ireland or Germany
/// (`valid`: only in its format, Regel 4: else not even its country code counts).
fn number(f: &Felder, formats: &Formats, valid: bool) -> Option<Seat> {
    let n = normalisieren(&f.issuer_ust_idnr.as_ref()?.wert);
    let in_format = format_gueltig(&n, formats);
    if n.starts_with("XI") {
        (in_format || !valid).then_some(Seat::NorthernIreland)
    } else if n.starts_with("DE") {
        (in_format || !valid).then_some(Seat::Domestic)
    } else {
        in_format.then_some(Seat::Eu)
    }
}

/// A Steuernummer in the form of a German Finanzamt (10 to 13 digits, only with separators): any
/// other text in that field (an EIN, a Turkish or Indian number) is no sign of a seat.
fn german_steuernummer(f: &Felder) -> bool {
    f.aussteller_steuernummer.as_ref().is_some_and(|n| {
        let n: Vec<char> = n.wert.chars().filter(|c| !matches!(c, ' ' | '/' | '-' | '.')).collect();
        (10..=13).contains(&n.len()) && n.iter().all(char::is_ascii_digit)
    })
}

/// The Beleg prints a German number (USt-IdNr. in its format or Steuernummer): it proves no seat
/// (Abschnitt 13b.11 Abs. 2 Satz 5, 6 UStAE), beside an address abroad the answer "at home" names
/// what it rests on (Regel 3).
pub fn german_number(f: &Felder, formats: &Formats) -> bool {
    number(f, formats, true) == Some(Seat::Domestic) || german_steuernummer(f)
}

/// The second number of the Beleg is one of another state than the USt-IdNr.: a contradiction.
fn second_number(f: &Felder) -> bool {
    let Some(n) = f.aussteller_steuernummer.as_ref().map(|n| normalisieren(&n.wert)) else {
        return false;
    };
    let Some(first) = f.issuer_ust_idnr.as_ref().map(|n| normalisieren(&n.wert)) else {
        return false;
    };
    let state = |x: &str| -> String { x.chars().take(2).collect() };
    n.chars().take(2).all(|c| c.is_ascii_alphabetic())
        && n.chars().filter(char::is_ascii_digit).count() >= 5
        && state(&n) != state(&first)
}

fn foreign_currency(f: &Felder) -> bool {
    f.waehrung
        .as_ref()
        .is_some_and(|w| !w.wert.trim().eq_ignore_ascii_case("EUR"))
}

fn foreign_number(f: &Felder) -> Option<String> {
    let of = |x: &Option<crate::eingang::Feld<String>>| x.as_ref().map(|x| normalisieren(&x.wert));
    [of(&f.issuer_ust_idnr), of(&f.aussteller_steuernummer)]
        .into_iter()
        .flatten()
        .find(|id| {
            id.chars().take(2).all(|c| c.is_ascii_alphabetic())
                && !id.starts_with("DE")
                && id.chars().filter(char::is_ascii_digit).count() >= 5
        })
}

/// The seat the Belegdaten tell: the USt-IdNr., then the printed state, then the currency and the
/// Steuernummer; and whether it rests on the printed address alone.
pub fn seat_of(f: &Felder, formats: &Formats) -> (Seat, bool) {
    let country = if buesingen(f) {
        Some(Seat::Abroad)
    } else if own_territory(f) {
        None
    } else {
        country(f, formats)
    };
    match number(f, formats, false) {
        Some(s @ (Seat::Eu | Seat::NorthernIreland)) => return (s, false),
        _ if foreign_number(f).is_some() => return (Seat::Abroad, false),
        Some(Seat::Domestic) if !foreign_currency(f) || country == Some(Seat::Domestic) => {
            return (Seat::Domestic, false);
        }
        None => {
            if let Some(s) = country {
                return (s, true);
            }
        }
        _ => {}
    }
    if foreign_currency(f) {
        (Seat::Abroad, false)
    } else if f.aussteller_steuernummer.is_some() {
        (Seat::Domestic, false)
    } else {
        (Seat::Unknown, false)
    }
}

/// No sign of a seat on the Beleg: then an earlier answer for the issuer narrows the answers.
pub fn no_sign(f: &Felder) -> bool {
    f.issuer_ust_idnr.is_none()
        && f.issuer_country.is_none()
        && f.aussteller_steuernummer.is_none()
        && !f.reverse_charge_note.as_ref().is_some_and(|n| n.wert)
        && !foreign_currency(f)
        && !own_territory(f)
        && !buesingen(f)
}

/// The seat that decides which Kategorien a line without German tax is offered. Stricter than
/// `seat_of`: the currency decides nothing (kb "Rückfragen bei einer Rechnung aus dem Ausland"), a
/// number against the printed state leaves it unknown, an address whose state was not read too (it
/// may be the contradiction), and a number that is none of a member state in its format does not
/// count, not even its country code.
pub fn offer_seat(f: &Felder, formats: &Formats) -> (Seat, Basis) {
    let (seat, basis) = signs(f, formats);
    let doubt = |z: Option<Zustand>| z == Some(Zustand::BittePruefen);
    let doubtful = doubt(f.issuer_ust_idnr.as_ref().map(|x| x.zustand))
        || doubt(f.issuer_country.as_ref().map(|x| x.zustand))
        || doubt(f.reverse_charge_note.as_ref().map(|x| x.zustand));
    if basis == Basis::Number && seat != Seat::Domestic && doubtful {
        // A value that needs a look carries no proposal.
        return (seat, Basis::Address);
    }
    (seat, basis)
}

fn signs(f: &Felder, formats: &Formats) -> (Seat, Basis) {
    use Seat::*;
    let unknown = (Unknown, Basis::Unknown);
    if own_territory(f) || second_number(f) {
        return unknown;
    }
    if buesingen(f) {
        return if f.issuer_ust_idnr.is_some() || german_steuernummer(f) {
            unknown
        } else {
            (Abroad, Basis::Address)
        };
    }
    let stated = f.issuer_country.is_some();
    if address_printed(f) && !stated {
        return unknown;
    }
    let note = f.reverse_charge_note.as_ref().is_some_and(|n| n.wert);
    match (number(f, formats, true), country(f, formats)) {
        (Some(Eu), None) if !stated => (Eu, Basis::Number),
        (Some(Eu), Some(Eu)) => (Eu, Basis::Number),
        (Some(NorthernIreland), None) if !stated => (NorthernIreland, Basis::Address),
        (Some(NorthernIreland), Some(Abroad | NorthernIreland)) => (NorthernIreland, Basis::Address),
        // The note that the recipient owes the tax is a doubt (§ 13b Abs. 7 Satz 5 UStG).
        (Some(Domestic), _) if note => unknown,
        (Some(Domestic), None) if !stated => (Domestic, Basis::Number),
        (Some(Domestic), Some(Domestic)) => (Domestic, Basis::Number),
        (Some(_), _) => unknown,
        (None, Some(Domestic)) if note || foreign_number(f).is_some() => unknown,
        (None, Some(Domestic)) if german_steuernummer(f) => (Domestic, Basis::Number),
        // The address alone, also a German one, proves no seat (Regel 1; Abschnitt 3a.1 Abs. 1 Satz 6
        // UStAE): it narrows the answers, no proposal.
        (None, Some(Domestic)) => (Domestic, Basis::Address),
        // A German Steuernummer against an address abroad (Regel 3).
        (None, Some(_)) if german_steuernummer(f) => unknown,
        (None, Some(Abroad))
            if country_code(f).as_deref() == Some("GB") && names(&address_words(f), &NORTHERN_IRELAND) =>
        {
            (NorthernIreland, Basis::Address)
        }
        (None, Some(s @ (Eu | Abroad))) if note && foreign_number(f).is_none() => (s, Basis::Number),
        (None, Some(s)) => (s, Basis::Address),
        (None, None)
            if !stated && !note && german_steuernummer(f) && foreign_number(f).is_none() && !foreign_currency(f) =>
        {
            (Domestic, Basis::Number)
        }
        (None, None) => unknown,
    }
}

/// The line shows no German tax.
pub fn untaxed(z: &ZeileFelder) -> bool {
    let positive = |x: &Option<crate::eingang::Feld<Betrag>>| x.as_ref().is_some_and(|x| x.wert > Betrag::ZERO);
    !positive(&z.steuersatz) && !positive(&z.steuer)
}

/// Whether the recipient owes the tax of an input key.
pub fn recipient_owes(r: &SchluesselRegel) -> bool {
    r.richtung == "eingang" && r.steuer_schuldet.as_deref() == Some("empfaenger")
}

/// Whether a key whose tax the recipient owes fits an issuer of this seat (§ 13b Abs. 1 and Abs. 2
/// Nr. 1, § 1a, § 30 UStG; an Erwerb only for a line that shows no German tax).
pub fn key_by_seat(r: &SchluesselRegel, seat: Seat, untaxed: bool) -> bool {
    let acquisition = r.schluessel.starts_with("IGE_") && untaxed;
    let eu = r.schluessel.starts_with("RC_EU_") || acquisition;
    let abroad = r.schluessel.starts_with("RC_AUSLAND_");
    recipient_owes(r)
        && match seat {
            Seat::Eu => eu,
            Seat::Abroad => abroad,
            Seat::NorthernIreland => abroad || acquisition,
            Seat::Domestic => false,
            Seat::Unknown => eu || abroad,
        }
}

/// The key of a Kategorie for a line with this rate (none: the only one). A line without tax (rate
/// 0) takes the only key of a Kategorie whose tax the recipient owes: the invoice rightly shows none.
pub fn key_for(k: &KategorieRegel, rate: Option<Betrag>, owes: impl Fn(&str) -> bool) -> Option<&String> {
    let only = || {
        k.steuerschluessel
            .values()
            .next()
            .filter(|_| k.steuerschluessel.len() == 1)
    };
    match rate {
        Some(s) => k
            .steuerschluessel
            .get(&satz_text(Some(s)))
            .or_else(|| only().filter(|key| s.is_zero() && owes(key))),
        None => only(),
    }
}

/// Whether a line may be offered the Kategorie with this key of it. German tax shown, or an issuer
/// at home: as `vorschlagbar`. No German tax and an issuer abroad: the Kategorien of his seat whose
/// tax the recipient owes, none of an issuer at home (catalog kat-aus-019). Seat unknown: both.
pub fn offered(k: &KategorieRegel, r: &SchluesselRegel, seat: Seat, z: &ZeileFelder) -> bool {
    let rate = z.steuersatz.as_ref().map(|s| s.wert);
    let by_rate = || key_for(k, rate, |_| false) == Some(&r.schluessel) && vorschlagbar(k, r, false, rate.is_some());
    if seat == Seat::Domestic || !untaxed(z) {
        return by_rate();
    }
    (k.richtung == "ausgabe" && key_by_seat(r, seat, true)) || (seat == Seat::Unknown && by_rate())
}

/// Whether a choice of the decision port among the Kategorien of an issuer abroad may be a
/// Vorschlag: a service with one key that needs no further fact. Goods are never the default.
pub fn proposable_abroad(k: &KategorieRegel) -> bool {
    k.nachfrage.is_none() && k.steuerschluessel.len() == 1 && k.steuerschluessel.values().all(|s| s.starts_with("RC_"))
}

/// Whether the decision port's choice among the Kategorien of an issuer abroad is preselected in the
/// question: never goods (§ 1a, § 25b UStG) or a Kategorie without tax (Regel 7).
pub fn preselects_abroad(k: &KategorieRegel) -> bool {
    k.steuerschluessel.values().any(|s| s.starts_with("RC_"))
}

/// Kategorien without tax that fit an issuer abroad under their condition (Regel 7; § 4 Nr. 8 and 10,
/// § 3a Abs. 3 Nr. 1 UStG; § 13b Abs. 1 UStG: only taxable supplies).
pub const TAX_FREE_ABROAD: [(&str, &str); 4] = [
    (
        "bankgebuehren",
        "Bank- oder Zahlungsleistung, steuerfrei (§ 4 Nr. 8 UStG)",
    ),
    ("versicherung", "Versicherung (§ 4 Nr. 10 UStG)"),
    (RENT, "Miete eines Grundstücks im Ausland"),
    ("beitraege", "Mitgliedsbeitrag ohne Gegenleistung"),
];

/// Completes the closed set of a line by the seat: the Kategorien without tax beside those of an
/// issuer abroad (Regel 7), and at an unknown seat the seat each answer presumes (`owed`: the keys
/// whose tax the recipient owes; `german_number`: the answer "at home" names what it rests on, Regel 3).
pub fn complete_set(
    set: &mut Vec<KategorieRegel>,
    all: &[KategorieRegel],
    owed: impl Fn(&str) -> bool,
    (seat, german_number): (Seat, bool),
    z: &ZeileFelder,
) {
    if !untaxed(z) || set.is_empty() {
        return;
    }
    match seat {
        Seat::Domestic => {}
        Seat::Unknown => {
            for k in set {
                let free = TAX_FREE_ABROAD.iter().find(|t| t.0 == k.schluessel);
                match free {
                    Some((RENT, _)) => k.satz.push_str(" (Aussteller in Deutschland, oder Grundstück im Ausland)"),
                    Some((_, text)) => k.satz = text.to_string(),
                    None if k.steuerschluessel.values().any(|s| owed(s)) || k.satz.contains("aus Deutschland") => {}
                    None if german_number => k
                        .satz
                        .push_str(" (Aussteller in Deutschland: Kleinunternehmer, steuerfrei oder mit Bescheinigung seines Finanzamts)"),
                    None => k.satz.push_str(" (Aussteller in Deutschland)"),
                }
            }
        }
        _ => {
            for (key, text) in TAX_FREE_ABROAD {
                if let Some(mut k) = all.iter().find(|k| k.schluessel == key).cloned() {
                    k.satz = text.into();
                    set.push(k);
                }
            }
        }
    }
}

const RENT: &str = "miete_ohne_ust";

/// The Kategorie of an insurance, without tax whatever the seat (Regel 8, § 4 Nr. 10 Buchst. a UStG).
pub const INSURANCE: &str = "versicherung";

/// Whether the description is plainly an insurance: not the Kautionsversicherung (Abschnitt 4.10.1
/// Abs. 2 UStAE), a guarantee or maintenance package, brokerage or claims handling, nor with a note on
/// a waiver or the recipient's liability. Rent is asked: the Beleg does not say who owns the Grundstück.
pub fn insurance(f: &Felder) -> bool {
    const NOT: [&str; 25] = [
        "kaution",
        "bürg",
        "garantie",
        "wartung",
        "vermittl",
        "makler",
        "schaden",
        "regulierung",
        "verzicht",
        "gutacht",
        "beratung",
        "service",
        "guarantee",
        "warranty",
        "maintenance",
        "broker",
        "claim",
        "surety",
        "assistance",
        "schutzbrief",
        "gewährleistung",
        "software",
        "prüf",
        "abwicklung",
        "handling",
    ];
    let Some(text) = f.leistung.as_ref().map(|l| l.wert.to_lowercase()) else {
        return false;
    };
    !f.reverse_charge_note.as_ref().is_some_and(|n| n.wert)
        && ["versicherung", "insurance"].iter().any(|w| text.contains(w))
        && !NOT.iter().any(|w| text.contains(w))
}

/// Whether the description of the Beleg or of a position names an event admission (kb umsatzsteuer/
/// reverse-charge-eingangsleistungen.md, "Eintritt zu einer Veranstaltung: wann die Software fragt").
/// The words of the sources (§ 3a Abs. 3 Nr. 5, § 13b Abs. 6 Nr. 4 UStG; Abschnitt 3a.7a Abs. 2,
/// 13b.10 Abs. 2 UStAE) and those the rule adds count as a word or a part of a compound (Messeticket,
/// Fachkongress); a few English ones only as a word. A word an event word only begins is no event.
/// ponytail: a word list, it asks too often rather than too seldom ("Nichts davon" leads back).
pub fn event_indicated(f: &Felder) -> bool {
    const PART: [&str; 12] = [
        "messe",
        "kongress",
        "konferenz",
        "seminar",
        "teilnehmer",
        "teilnahme",
        "veranstaltung",
        "eintritt",
        "workshop",
        "fortbildung",
        "schulung",
        "ticket",
    ];
    // Ausstellung only at the start: "Rechnungsausstellung" is no exhibition.
    const START: [&str; 1] = ["ausstellung"];
    const WORD: [&str; 8] = [
        "conference",
        "conferences",
        "congress",
        "exhibition",
        "event",
        "events",
        "admission",
        "tickets",
    ];
    const NOT: [&str; 4] = ["messenger", "videokonferenz", "webkonferenz", "ticketsystem"];
    let texts = f
        .leistung
        .iter()
        .map(|l| &l.wert)
        .chain(f.positions.iter().map(|p| &p.text.wert));
    texts.map(|t| t.to_lowercase()).any(|t| {
        t.contains("trade fair")
            || t.split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty() && !NOT.iter().any(|n| w.starts_with(n)))
                .any(|w| {
                    PART.iter().any(|p| w.starts_with(p) || w.ends_with(p))
                        || START.iter().any(|p| w.starts_with(p))
                        || WORD.contains(&w)
                })
    })
}

/// A row persons booked for an issuer.
#[derive(Clone, Debug)]
pub struct BookedRow {
    pub ust_idnr: Option<String>,
    pub steuernummer: Option<String>,
    pub address: Option<String>,
    pub leistung: Option<String>,
    pub category: String,
    pub key: String,
    /// The lines of its Beleg: one description says nothing of a line that came on top.
    pub lines: usize,
}

/// The Kategorie persons booked for the issuer before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsBooked {
    pub category: String,
    pub key: String,
    /// A Beleg of it names the same service, apart from numbers and months.
    pub same_service: bool,
    /// Whether those Belege print the address of this one; None when one of them prints none.
    pub same_address: Option<bool>,
}

/// The words of a description of a service without numbers and months, so that the invoices of one
/// subscription compare as equal.
fn words(s: &str) -> Vec<String> {
    const MONTHS: [&str; 33] = [
        "januar",
        "februar",
        "märz",
        "april",
        "mai",
        "juni",
        "juli",
        "august",
        "september",
        "oktober",
        "november",
        "dezember",
        "january",
        "february",
        "march",
        "may",
        "june",
        "july",
        "october",
        "december",
        "jan",
        "feb",
        "mar",
        "mrz",
        "apr",
        "jun",
        "jul",
        "aug",
        "sep",
        "okt",
        "oct",
        "nov",
        "dez",
    ];
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .map(|w| w.chars().filter(|c| !c.is_ascii_digit()).collect::<String>())
        .filter(|w| !w.is_empty() && !MONTHS.contains(&w.as_str()) && w != "dec")
        .collect()
}

/// Whether a description lets the kind of the supply be seen: more than the name of the document.
pub fn described(f: &Felder) -> bool {
    const NOTHING: [&str; 14] = [
        "rechnung",
        "invoice",
        "beleg",
        "receipt",
        "quittung",
        "leistung",
        "leistungen",
        "service",
        "services",
        "nr",
        "no",
        "vom",
        "artikel",
        "position",
    ];
    f.leistung
        .as_ref()
        .is_some_and(|l| words(&l.wert).iter().any(|w| !NOTHING.contains(&w.as_str())))
}

/// The one Kategorie of all rows persons booked for this issuer, with one key. `rows` are those of
/// his number and of his name; two issuers of one name teach nothing.
pub fn as_booked(rows: &[BookedRow], f: &Felder) -> Option<AsBooked> {
    let plain = |x: &str| normalisieren(x);
    let mine = |x: &Option<crate::eingang::Feld<String>>| x.as_ref().map(|x| plain(&x.wert)).filter(|x| !x.is_empty());
    let one = |own: Option<String>, theirs: &mut dyn Iterator<Item = &String>| {
        let mut all: Vec<String> = theirs.map(|x| plain(x)).filter(|x| !x.is_empty()).chain(own).collect();
        all.sort();
        all.dedup();
        all.len() <= 1
    };
    if !one(
        mine(&f.issuer_ust_idnr),
        &mut rows.iter().filter_map(|r| r.ust_idnr.as_ref()),
    ) || !one(
        mine(&f.aussteller_steuernummer),
        &mut rows.iter().filter_map(|r| r.steuernummer.as_ref()),
    ) {
        return None;
    }
    let categories: Vec<&str> = rows.iter().map(|r| r.category.as_str()).collect();
    let category = crate::supply_date::category_by_booking(&categories)?;
    let key = rows.first()?.key.clone();
    if rows.iter().any(|r| r.key != key) {
        return None;
    }
    let mine = f.leistung.as_ref().map(|l| words(&l.wert)).filter(|w| !w.is_empty());
    let lines = f.zeilen.len().max(1);
    let same_service = mine.is_some_and(|w| {
        rows.iter()
            .filter(|r| r.lines == lines)
            .filter_map(|r| r.leistung.as_deref())
            .any(|l| words(l) == w)
    });
    let letters = |x: &str| -> String {
        x.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let here = f
        .aussteller_anschrift
        .as_ref()
        .map(|a| letters(&a.wert))
        .filter(|a| !a.is_empty());
    let there: Option<Vec<String>> = rows.iter().map(|r| r.address.as_deref().map(letters)).collect();
    let same_address = here.zip(there).map(|(h, t)| t.iter().all(|a| *a == h));
    Some(AsBooked {
        category,
        key,
        same_service,
        same_address,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eingang::Feld;

    /// The words of an event, also in a compound or a position; not a word they only begin.
    #[test]
    fn an_event_is_named_by_its_words() {
        let of = |text: &str, position: Option<&str>| Felder {
            leistung: Some(Feld {
                wert: text.into(),
                zustand: Zustand::Gelesen,
            }),
            positions: position
                .map(|p| crate::eingang::PositionFelder {
                    text: Feld {
                        wert: p.into(),
                        zustand: Zustand::Gelesen,
                    },
                    steuersatz: None,
                    brutto: None,
                    drink: None,
                })
                .into_iter()
                .collect(),
            ..Default::default()
        };
        for yes in [
            "Seminargebühr München",
            "Messeticket Fachmesse Köln",
            "Conference ticket, Berlin",
            "Online-Kongress, virtuelle Teilnahme",
            "Trade fair admission",
            "Ausstellungsfläche",
        ] {
            assert!(event_indicated(&of(yes, None)), "{yes}");
        }
        assert!(event_indicated(&of(
            "Rechnung",
            Some("Teilnehmerentgelt Kongress Hamburg")
        )));
        for no in [
            "Software-Abonnement Oktober",
            "Beratung zur Einführung einer Buchhaltungssoftware",
            "Messenger Business Plan",
            "Videokonferenz Pro",
            "Prevent Security Suite",
            "Software für Rechnungsausstellung",
        ] {
            assert!(!event_indicated(&of(no, None)), "{no}");
        }
    }

    /// A number that still needs a look narrows the answers and proposes nothing.
    #[test]
    fn a_doubtful_number_carries_no_proposal() {
        let formats = vec![("AT".to_string(), vec!["U99999999".to_string()])];
        let of = |zustand| Felder {
            issuer_ust_idnr: Some(Feld {
                wert: "ATU12345678".into(), // leakguard: allow
                zustand,
            }),
            ..Default::default()
        };
        let basis = |z| offer_seat(&of(z), &formats);
        assert_eq!(basis(Zustand::Gelesen), (Seat::Eu, Basis::Number));
        assert_eq!(basis(Zustand::BittePruefen), (Seat::Eu, Basis::Address));
    }
}
