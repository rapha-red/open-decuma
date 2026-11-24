//! Year-end 1 (issue #131, ADR 0042): Anlagenverzeichnis and Abschreibung, the workbook of the
//! year-end with its checks, the Abschlussbuchungen (computed, asked, flagged), the Jahresabschluss
//! in the form of the size class, Feststellung and Offenlegung by hand, Saldenvortrag, the year lock
//! and the Berichtigung of a closed year. The computations are pure modules; the Commands read the
//! Journal and record the states. Contract: `docs/app-contract.md`, section "Year-end 1".

pub mod afa;
pub mod buchungen;
pub mod fristen;
pub mod groesse;
pub mod regeln;
pub mod steuern;
pub mod vortrag;

use decuma_commands::Entry;

pub fn commands() -> Vec<Entry> {
    vec![]
}
