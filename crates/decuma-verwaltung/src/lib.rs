//! Verwaltung 1 (#134): what a company does besides its Meldungen. Einreichungen filed by hand in
//! an official portal (D-255), and the pure calculators of the Verwaltung (payments, distribution,
//! disclosure, calendar, founding) read by the case catalog `tests/cases/katalog-verwaltung`.
//! The Antrag auf Dauerfristverlängerung is a Meldung and lives in `decuma_meldung::dauerfrist`.

use decuma_commands::{Code, Entry, Error, entry};

pub mod antrag;
pub mod ausschuettung;
pub mod ausschuettungen;
pub mod bescheid;
pub mod bescheide;
pub mod beschluss;
pub mod einreichung;
pub mod gruendung;
pub mod kalender;
pub mod offenlegung;
pub mod pflichten;
pub mod zahlung;
pub mod zahlungsplan;

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<gruendung::ChecklisteLesen>(),
        entry::<gruendung::Beginnen>(),
        entry::<gruendung::Abschliessen>(),
        entry::<antrag::Vorbereiten>(),
        entry::<antrag::Katalog>(),
        entry::<einreichung::Vorbereiten>(),
        entry::<einreichung::Aendern>(),
        entry::<einreichung::Freigeben>(),
        entry::<einreichung::Eingereicht>(),
        entry::<einreichung::Antwort>(),
        entry::<einreichung::Lesen>(),
        entry::<einreichung::Liste>(),
        entry::<bescheide::Erfassen>(),
        entry::<bescheide::Lesen>(),
        entry::<bescheide::Liste>(),
        entry::<bescheide::Bestaetigen>(),
        entry::<bescheide::EinspruchVorbereiten>(),
        entry::<zahlungsplan::PlanLesen>(),
        entry::<zahlungsplan::Vermerken>(),
        entry::<zahlungsplan::Abgleichen>(),
        entry::<kalender::KalenderLesen>(),
        entry::<kalender::AngabenSetzen>(),
        entry::<kalender::Zuruecklegen>(),
        entry::<kalender::Aufnehmen>(),
        entry::<beschluss::RahmenLesen>(),
        entry::<beschluss::Beschliessen>(),
        entry::<beschluss::Unterschrieben>(),
        entry::<beschluss::BeschlussLesen>(),
        entry::<ausschuettungen::Buchen>(),
        entry::<ausschuettungen::AnmeldungLesen>(),
        entry::<ausschuettungen::AnmeldungFreigeben>(),
        entry::<ausschuettungen::AnmeldungUebermitteln>(),
        entry::<ausschuettungen::AnmeldungVermerken>(),
        entry::<ausschuettungen::AnmeldungExtern>(),
        entry::<ausschuettungen::Bescheinigungsdaten>(),
    ]
}

pub(crate) fn internal(e: impl std::fmt::Display) -> Error {
    Error::new(Code::Internal, e.to_string())
}

pub(crate) fn validation(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Validation, en).de(de)
}

pub(crate) fn conflict(en: impl Into<String>, de: impl Into<String>, next: &str, next_de: &str) -> Error {
    Error::new(Code::Conflict, en).de(de).next(next).next_de(next_de)
}
