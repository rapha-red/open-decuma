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

/// Places whose VAT territory is not the one of the state in the address (Regel 5): the state decides
/// nothing there. Büsingen is third country although its address is German.
const OWN_TERRITORY: [&str; 22] = [
    "helgoland",
    "freihafen",
    "gran canaria",
    "canarias",
    "kanarische",
    "las palmas",
    "tenerife",
    "teneriffa",
    "fuerteventura",
    "lanzarote",
    "ceuta",
    "melilla",
    "livigno",
    "campione d",
    "åland",
    "mariehamn",
    "mount athos",
    "berg athos",
    "nordzypern",
    "northern cyprus",
    "akrotiri",
    "dhekelia",
];

fn address_names(f: &Felder, places: &[&str]) -> bool {
    f.aussteller_anschrift.as_ref().is_some_and(|a| {
        let a = a.wert.to_lowercase();
        places.iter().any(|t| a.contains(t))
    })
}

fn country(f: &Felder, formats: &Formats) -> Option<Seat> {
    f.issuer_country
        .as_ref()
        .and_then(|c| seat_of_country(&c.wert, formats))
}

/// The valid USt-IdNr. of another member state, of Northern Ireland, or a German one.
fn number(f: &Felder, formats: &Formats) -> Option<Seat> {
    let n = normalisieren(&f.issuer_ust_idnr.as_ref()?.wert);
    if n.starts_with("XI") {
        Some(Seat::NorthernIreland)
    } else if n.starts_with("DE") {
        Some(Seat::Domestic)
    } else {
        format_gueltig(&n, formats).then_some(Seat::Eu)
    }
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
/// Steuernummer.
pub fn seat_of(f: &Felder, formats: &Formats) -> Seat {
    let country = country(f, formats);
    match number(f, formats) {
        Some(s @ (Seat::Eu | Seat::NorthernIreland)) => return s,
        _ if foreign_number(f).is_some() => return Seat::Abroad,
        Some(Seat::Domestic) if !foreign_currency(f) || country == Some(Seat::Domestic) => return Seat::Domestic,
        None => {
            if let Some(s) = country {
                return s;
            }
        }
        _ => {}
    }
    if foreign_currency(f) {
        Seat::Abroad
    } else if f.aussteller_steuernummer.is_some() {
        Seat::Domestic
    } else {
        Seat::Unknown
    }
}

/// The seat that decides which Kategorien a line without German tax is offered. Stricter than
/// `seat_of`: the currency decides nothing (kb "Rückfragen bei einer Rechnung aus dem Ausland"), a
/// number against the printed state leaves it unknown, and a number that is none of a member state
/// in its format does not count, not even its country code.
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
    if address_names(f, &OWN_TERRITORY) {
        return unknown;
    }
    if address_names(f, &["büsingen"]) {
        return if f.issuer_ust_idnr.is_some() {
            unknown
        } else {
            (Abroad, Basis::Address)
        };
    }
    let stated = f.issuer_country.is_some();
    let note = f.reverse_charge_note.as_ref().is_some_and(|n| n.wert);
    match (number(f, formats), country(f, formats)) {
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
        (None, Some(Domestic)) => (Domestic, Basis::Number),
        (None, Some(s @ (Eu | Abroad))) if note && foreign_number(f).is_none() => (s, Basis::Number),
        (None, Some(s)) => (s, Basis::Address),
        (None, None)
            if !stated
                && !note
                && f.aussteller_steuernummer.is_some()
                && foreign_number(f).is_none()
                && !foreign_currency(f) =>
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
pub fn key_for<'a>(k: &'a KategorieRegel, rate: Option<Betrag>, owes: impl Fn(&str) -> bool) -> Option<&'a String> {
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
    ("miete_ohne_ust", "Miete eines Grundstücks im Ausland"),
    ("beitraege", "Mitgliedsbeitrag ohne Gegenleistung"),
];

/// The Kategorie of an insurance, without tax whatever the seat (Regel 8, § 4 Nr. 10 Buchst. a UStG).
pub const INSURANCE: &str = "versicherung";

/// Whether the description is plainly an insurance: not the Kautionsversicherung (Abschnitt 4.10.1
/// Abs. 2 UStAE), a guarantee or maintenance package, brokerage or claims handling, nor with a note on
/// a waiver or the recipient's liability. Rent is asked: the Beleg does not say who owns the Grundstück.
pub fn insurance(f: &Felder) -> bool {
    const NOT: [&str; 18] = [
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
    ];
    let Some(text) = f.leistung.as_ref().map(|l| l.wert.to_lowercase()) else {
        return false;
    };
    !f.reverse_charge_note.as_ref().is_some_and(|n| n.wert)
        && ["versicherung", "insurance"].iter().any(|w| text.contains(w))
        && !NOT.iter().any(|w| text.contains(w))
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
        .filter(|w| !w.is_empty() && !w.chars().any(|c| c.is_ascii_digit()) && !MONTHS.contains(w) && *w != "dec")
        .map(String::from)
        .collect()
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
    let same_service = mine.is_some_and(|w| rows.iter().filter_map(|r| r.leistung.as_deref()).any(|l| words(l) == w));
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
