//! Year-end 2 (issue #132): the yearly returns from the Journal. Pure modules compute each
//! return from the same Buchungen as everything else; the Meldung engine of Filing 1 binds the
//! Freigabe of a person to the hash of exactly what is shown.

pub mod ebilanz;
pub mod ertragsteuer;
pub mod euer;
pub mod fristen;
pub mod ust;
