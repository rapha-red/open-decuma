//! Work 1 (ADR 0030): the Regel engine with pending confirmations, outbound and inbound
//! webhooks, the e-mail receiver and the notifications. Everything here consumes the outbox or
//! talks to the network; Zugriffe live in `decuma-mandant`.

use std::sync::Arc;

use decuma_commands::outbox::Consumer;
use decuma_commands::{Actor, Code, Ctx, Entry, Error, Executor, Freigabeklasse, entry};

pub mod attention;
pub mod automatik;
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

/// An API-Schlüssel sets up automation only within its own Freigabeklassen: a Regel, a webhook
/// or an inbound channel acts later in another name (Regel, installation), so without this a key
/// would reach beyond its classes. Persons and other Actors pass (the policy decides for them).
pub(crate) async fn schluessel_klasse(ctx: &mut Ctx, klasse: Option<Freigabeklasse>) -> Result<(), Error> {
    let Actor::ApiSchluessel { id } = &ctx.actor else {
        return Ok(());
    };
    // An action without a class is a person's or the installation's: never set up by a key.
    let Some(k) = klasse else {
        return Err(
            Error::new(Code::NotAllowed, "this sets up work no API-Schlüssel may set up")
                .de("Das richtet Arbeit ein, die kein API-Schlüssel einrichten darf.")
                .next("Set it up as a person of the Mandant.")
                .next_de("Richte es als Mensch des Mandanten ein."),
        );
    };
    let id = *id;
    let klassen: Vec<String> = sqlx::query_scalar("select freigabeklassen from api_schluessel where id = $1")
        .bind(id)
        .fetch_optional(ctx.db())
        .await?
        .unwrap_or_default();
    let name = serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    if klassen.contains(&name) {
        return Ok(());
    }
    Err(Error::new(
        Code::NotAllowed,
        format!(
            "this sets up work of \"{}\", outside the Freigabeklassen of this API-Schlüssel",
            k.bezeichnung(decuma_commands::Sprache::En)
        ),
    )
    .de(format!(
        "Das richtet Arbeit für „{}“ ein, außerhalb der Freigabeklassen dieses API-Schlüssels.",
        k.bezeichnung(decuma_commands::Sprache::De)
    ))
    .next("Use a key with this Freigabeklasse, or set it up as the Inhaber.")
    .next_de("einen Schlüssel mit dieser Freigabeklasse nehmen oder es als Inhaber einrichten"))
}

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
