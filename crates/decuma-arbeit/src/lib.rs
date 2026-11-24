//! Work 1 (ADR 0030): the Regel engine with pending confirmations, outbound and inbound
//! webhooks, the e-mail receiver and the notifications. Everything here consumes the outbox or
//! talks to the network; Zugriffe live in `decuma-mandant`.

use std::sync::Arc;

use decuma_commands::outbox::Consumer;
use decuma_commands::{Entry, Executor, entry};

pub mod benachrichtigung;
pub mod eingang;
pub mod ereignisse;
pub mod mime;
pub mod regel;
pub mod smtp;
pub mod webhook;
pub mod webpush;

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<ereignisse::Typen>(),
        entry::<ereignisse::EreignisListe>(),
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

/// The outbox consumers of Work 1, in the order they see an Event.
pub fn consumers(exec: &Executor) -> Vec<Arc<dyn Consumer>> {
    let netz = exec.services.get::<webhook::Netz>().unwrap_or_default();
    vec![
        Arc::new(regel::Engine { exec: exec.clone() }),
        Arc::new(webhook::Zusteller {
            exec: exec.clone(),
            netz,
        }),
        Arc::new(benachrichtigung::Benachrichtiger { exec: exec.clone() }),
    ]
}

/// The feature flags of Work 1.
pub fn flags() -> Vec<decuma_commands::Flag> {
    vec![benachrichtigung::WEB_PUSH]
}
