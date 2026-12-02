//! Year-end 1 (issue #131, ADR 0042): Anlagenverzeichnis and Abschreibung, the workbook of the
//! year-end with its checks, the Abschlussbuchungen (computed, asked, flagged), the Jahresabschluss
//! in the form of the size class, Feststellung and Offenlegung by hand, Saldenvortrag, the year lock
//! and the Berichtigung of a closed year. The computations are pure modules; the Commands read the
//! Journal and record the states. Contract: `https://decuma.de/en/docs/developers/app-contract`, section "Year-end 1".

pub mod afa;
pub mod befehle;
pub mod buchungen;
pub mod fristen;
pub mod groesse;
pub mod pruefen;
pub mod regeln;
pub mod steuern;
pub mod verzeichnis;
pub mod vortrag;

use std::future::Future;
use std::pin::Pin;

use decuma_commands::{Ctx, Entry, Error};
use decuma_core::Betrag;

/// The remaining loss carried forward (Körperschaftsteuer, Gewerbesteuer) of the yearly returns of a
/// year as Decuma computes them, None for a tax whose return is not computed (kb
/// jahresabschluss/abschlussbuchungen.md, Abschnitt 9, Verlustvortrag Nummer 3). A service: the
/// returns build on this crate, so the binary provides the function; without it nothing is proposed.
pub type Vortrag<'a> = Pin<Box<dyn Future<Output = Result<(Option<Betrag>, Option<Betrag>), Error>> + Send + 'a>>;
pub type VortragFn = for<'a> fn(&'a mut Ctx, i32) -> Vortrag<'a>;

pub struct VortragAusErklaerung(pub VortragFn);

/// An amount with exactly two places (and no negative zero), as results show it.
pub fn zwei(b: Betrag) -> Betrag {
    let mut x = b.round_dp(2);
    if x.is_zero() {
        x = Betrag::ZERO;
    }
    x.rescale(2);
    x
}

/// An amount as German text with two places: 2.400,00.
pub fn euro(b: Betrag) -> String {
    let mut b = b.round_dp(2);
    b.rescale(2);
    let s = b.abs().to_string();
    let (ganz, rest) = s.split_once('.').unwrap_or((&s, "00"));
    let mut g = String::new();
    for (i, c) in ganz.chars().enumerate() {
        if i > 0 && (ganz.len() - i) % 3 == 0 {
            g.push('.');
        }
        g.push(c);
    }
    format!("{}{g},{rest}", if b < Betrag::ZERO { "-" } else { "" })
}

/// A month as German text: Januar 2027.
pub fn monat(jahr: i32, monat: u32) -> String {
    const M: [&str; 12] = [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ];
    format!("{} {jahr}", M[(monat.clamp(1, 12) - 1) as usize])
}

pub fn commands() -> Vec<Entry> {
    use befehle::*;
    use decuma_commands::entry;
    vec![
        entry::<AnlageListe>(),
        entry::<AnlageAnlegen>(),
        entry::<AnlageNutzungsdauerAendern>(),
        entry::<AnlageAbgangErfassen>(),
        entry::<AnlageFertigstellen>(),
        entry::<AnlageArten>(),
        entry::<DarlehenAnlegen>(),
        entry::<AbschlussAngabe>(),
        entry::<AbschlussVorschlaege>(),
        entry::<AbschlussArbeitsmappe>(),
        entry::<AbschlussbuchungUebernehmen>(),
        entry::<AbschlussbuchungAnpassen>(),
        entry::<JahresabschlussLesen>(),
        entry::<JahresabschlussAufstellen>(),
        entry::<FeststellungVermerken>(),
        entry::<OffenlegungVermerken>(),
        entry::<JahrSaldenvortrag>(),
        entry::<JahrFestschreiben>(),
        entry::<JahrBerichtigungBeginnen>(),
        entry::<JahrBerichtigungAbschliessen>(),
    ]
}
