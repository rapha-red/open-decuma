//! Work 1 (ADR 0030): the Regel engine with pending confirmations, outbound and inbound
//! webhooks, the e-mail receiver and the notifications. Everything here consumes the outbox or
//! talks to the network; Zugriffe live in `decuma-mandant`.

use std::sync::Arc;

use decuma_commands::outbox::Consumer;
use decuma_commands::{Entry, Executor, entry};

pub mod attention;
pub mod automatik;
pub mod basis;
pub mod benachrichtigung;
pub mod eingang;
pub mod entscheidung;
pub mod ereignisse;
pub mod mime;
pub mod regel;
pub mod ruecknahme;
pub mod smtp;
pub mod webhook;
pub mod webpush;

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<attention::List>(),
        entry::<basis::Basis>(),
        entry::<automatik::Pausieren>(),
        entry::<automatik::Fortsetzen>(),
        entry::<automatik::Liste>(),
        entry::<ereignisse::Typen>(),
        entry::<ereignisse::EreignisListe>(),
        entry::<ereignisse::Holen>(),
        entry::<regel::Anlegen>(),
        entry::<regel::Aendern>(),
        entry::<regel::Aktivieren>(),
        entry::<regel::Pausieren>(),
        entry::<regel::Lesen>(),
        entry::<regel::RegelListe>(),
        entry::<regel::Testen>(),
        entry::<regel::Verlauf>(),
        entry::<regel::EntwurfAusVorgang>(),
        entry::<regel::Vorlagen>(),
        entry::<regel::Vormerken>(),
        entry::<regel::BestaetigungListe>(),
        entry::<regel::Annehmen>(),
        entry::<regel::Ablehnen>(),
        entry::<ruecknahme::VorschauLesen>(),
        entry::<ruecknahme::Zuruecknehmen>(),
        entry::<ruecknahme::Vormerken>(),
        entry::<ruecknahme::RuecknahmenLesen>(),
        entry::<ruecknahme::ErneutAnwenden>(),
        entry::<webhook::Anlegen>(),
        entry::<webhook::Aendern>(),
        entry::<webhook::Rotieren>(),
        entry::<webhook::Pausieren>(),
        entry::<webhook::Aktivieren>(),
        entry::<webhook::Loeschen>(),
        entry::<webhook::WebhookListe>(),
        entry::<webhook::Zustellungen>(),
        entry::<webhook::Senden>(),
        entry::<eingang::WebhookAnlegen>(),
        entry::<eingang::WebhookLesen>(),
        entry::<eingang::WebhookEinliefern>(),
        entry::<eingang::EmailLesen>(),
        entry::<eingang::AdresseAnlegen>(),
        entry::<eingang::AbsenderSetzen>(),
        entry::<eingang::EmailEmpfangen>(),
        entry::<benachrichtigung::BListe>(),
        entry::<benachrichtigung::BZaehler>(),
        entry::<benachrichtigung::BGelesen>(),
        entry::<benachrichtigung::ELesen>(),
        entry::<benachrichtigung::ESetzen>(),
        entry::<benachrichtigung::PSchluessel>(),
        entry::<benachrichtigung::Abonnieren>(),
        entry::<benachrichtigung::Abbestellen>(),
        entry::<benachrichtigung::FristenFaellig>(),
        entry::<benachrichtigung::FristenPruefen>(),
    ]
}

pub(crate) use decuma_mandant::richtlinie::schluessel_klasse;

/// The outbox consumers of Work 1, in the order they see an Event.
pub fn consumers(exec: &Executor) -> Vec<Arc<dyn Consumer>> {
    let netz = exec.services.get::<webhook::Netz>().unwrap_or_default();
    let mut c: Vec<Arc<dyn Consumer>> = vec![Arc::new(regel::Engine { exec: exec.clone() })];
    // After the Regeln, and only with a decision port: a Regel decides first (ADR 0045).
    if exec.services.get::<decuma_ports::Entscheidung>().is_ok() {
        c.push(Arc::new(entscheidung::Entscheider { exec: exec.clone() }));
    }
    c.push(Arc::new(webhook::Zusteller {
        exec: exec.clone(),
        netz,
    }));
    c.push(Arc::new(benachrichtigung::Benachrichtiger { exec: exec.clone() }));
    c
}

/// The feature flags of Work 1.
pub fn flags() -> Vec<decuma_commands::Flag> {
    vec![benachrichtigung::WEB_PUSH]
}
