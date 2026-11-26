//! Payroll engines of Lohn 1 (ADR 0040), pure: the Programmablaufplan of the year, Kirchensteuer,
//! Sozialversicherung with Umlagen, Minijob and Übergangsbereich, one month of a Betrieb with its
//! Buchungssätze. Every year value is rule data (`regelwerk/lohn-*.toml`, [`werte::Werte`]).

pub mod anmeldung;
pub mod befehle;
pub mod checkliste;
pub mod dokumente;
pub mod elstam;
pub mod fristen;

pub mod jahresende;
pub mod jahreswechsel;
pub mod lohnsteuer;
pub mod minijob;
pub mod monat;
pub mod nicht_unterstuetzt;
pub mod pap2026;
pub mod schaetzung;
pub mod schluessel;
pub mod sepa;
pub mod sv;
pub mod teilmonat;
pub mod werte;
pub mod zahlung;
