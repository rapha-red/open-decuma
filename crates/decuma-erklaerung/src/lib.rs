//! Year-end 2 (issue #132): the yearly returns from the Journal. Pure modules compute each
//! return from the same Buchungen as everything else; the Meldung engine of Filing 1 binds the
//! Freigabe of a person to the hash of exactly what is shown.

pub mod befehle;
pub mod car_private_use;
pub mod ebilanz;
pub mod ebilanz_befehle;
pub mod ebilanz_teile;
pub mod ebilanz_xbrl;
pub mod eroeffnung;
pub mod ertrag_befehle;
pub mod ertragsteuer;
pub mod euer;
pub mod euer_abzug;
pub mod euer_befehle;
pub mod feststellung;
pub mod feststellung_befehle;
pub mod fristen;
pub mod jahr_meldung;
pub mod ust;

pub fn commands() -> Vec<decuma_commands::Entry> {
    use befehle::*;
    use decuma_commands::entry;
    let mut v = vec![
        entry::<Lesen>(),
        entry::<Freigeben>(),
        entry::<Uebermitteln>(),
        entry::<Vermerken>(),
        entry::<ExternErfassen>(),
        entry::<ertrag_befehle::AngabeSetzen>(),
        entry::<ertrag_befehle::ErtragsteuernLesen>(),
    ];
    v.extend(jahr_meldung::commands());
    v.push(entry::<feststellung_befehle::SonderbereichRecord>());
    v.push(entry::<feststellung_befehle::SonderbereichCancel>());
    v.push(entry::<feststellung_befehle::SonderbereichList>());
    v.push(entry::<ebilanz_befehle::DateiLesen>());
    v.push(entry::<car_private_use::CarPostPrivateUse>());
    v.push(entry::<eroeffnung::OpeningBalanceSheetGet>());
    v.push(entry::<eroeffnung::OpeningBalanceSheetExportEbilanz>());
    v
}
