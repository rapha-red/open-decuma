//! Verwaltung 1 (#134): what a company does besides its Meldungen. Einreichungen filed by hand in
//! an official portal (D-255), and the pure calculators of the Verwaltung (payments, distribution,
//! disclosure, calendar, founding) read by the case catalog `tests/cases/katalog-verwaltung`.
//! The Antrag auf Dauerfristverlängerung is a Meldung and lives in `decuma_meldung::dauerfrist`.

use decuma_commands::{Code, Entry, Error, entry};

pub mod androhung;
pub mod anteile;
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
pub mod offenlegung_datei;
pub mod pflichten;
pub mod steuerbescheinigung;
pub mod zahlung;
pub mod zahlungsplan;

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<gruendung::ChecklisteLesen>(),
        entry::<gruendung::Beginnen>(),
        entry::<gruendung::Abschliessen>(),
        entry::<gruendung::FragebogenVorbereiten>(),
        entry::<gruendung::EroeffnungsbilanzBuchen>(),
        entry::<androhung::Erfassen>(),
        entry::<androhung::Liste>(),
        entry::<anteile::Erfassen>(),
        entry::<anteile::StandLesen>(),
        entry::<anteile::VertragErfassen>(),
        entry::<anteile::ListeEingereicht>(),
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
        entry::<bescheide::VergleichLesen>(),
        entry::<bescheide::Liste>(),
        entry::<bescheide::Bestaetigen>(),
        entry::<bescheide::EinspruchVorbereiten>(),
        entry::<zahlungsplan::PlanLesen>(),
        entry::<zahlungsplan::Vermerken>(),
        entry::<zahlungsplan::Abgleichen>(),
        entry::<zahlungsplan::EmpfaengerSetzen>(),
        entry::<zahlungsplan::AusblickLesen>(),
        entry::<kalender::KalenderLesen>(),
        entry::<kalender::AngabenSetzen>(),
        entry::<kalender::Zuruecklegen>(),
        entry::<kalender::Aufnehmen>(),
        entry::<kalender::KuenstlerMarkieren>(),
        entry::<kalender::KuenstlerLesen>(),
        entry::<beschluss::RahmenLesen>(),
        entry::<beschluss::Beschliessen>(),
        entry::<beschluss::Unterschrieben>(),
        entry::<beschluss::BeschlussLesen>(),
        entry::<beschluss::FeststellungsbeschlussLesen>(),
        entry::<ausschuettungen::Buchen>(),
        entry::<ausschuettungen::AnmeldungLesen>(),
        entry::<ausschuettungen::AnmeldungFreigeben>(),
        entry::<ausschuettungen::AnmeldungUebermitteln>(),
        entry::<ausschuettungen::AnmeldungVermerken>(),
        entry::<ausschuettungen::AnmeldungExtern>(),
        entry::<ausschuettungen::Bescheinigungsdaten>(),
        entry::<steuerbescheinigung::Ausstellen>(),
        entry::<steuerbescheinigung::Liste>(),
        entry::<offenlegung_datei::VorschlagLesen>(),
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

/// Warning `formularname_alt`: the name of a form in the catalogue was read longer ago than the
/// span the installation sets (DECUMA_FORMULARNAME_TAGE, default 365 days); the portal may list it
/// under another name by now.
pub(crate) fn formularname_alt(ctx: &mut decuma_commands::Ctx, name: &str, abgerufen_am: &str) {
    let tage: i64 = std::env::var("DECUMA_FORMULARNAME_TAGE")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(365);
    let Ok(am) = abgerufen_am.parse::<chrono::NaiveDate>() else {
        return;
    };
    if (ctx.heute() - am).num_days() > tage {
        let tag = decuma_commands::Sprache::De.tag(am);
        ctx.warn(
            "formularname_alt",
            &format!("The name of the form \"{name}\" was read on {am}; the portal may list it under another name by now."),
            &format!("Den Namen des Formulars „{name}“ hat Decuma am {tag} gelesen; im Portal kann es inzwischen anders heißen."),
        );
    }
}
