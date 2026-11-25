//! The decision port for the Kategorie of a read Beleg (ADR 0045): a consumer of the outbox that,
//! after the Regeln had their turn on `vorgang.bereit`, asks `vorgang.kategorie_vorschlagen`. A
//! Kontierungsregel that acted on the Event (it booked, asked for a confirmation, or was refused)
//! decides; then the port is not asked. It is registered only when the installation has a decision
//! port, so without one nothing changes.

use decuma_commands::outbox::{Consumer, Event};
use decuma_commands::{Actor, BoxFuture, Call, Code, Error, Executor, Sprache, Target};
use decuma_core::Uuid;
use serde_json::json;

pub struct Entscheider {
    pub exec: Executor,
}

impl Entscheider {
    async fn verarbeiten(&self, event: &Event) -> Result<(), Error> {
        let (Target::Mandant(_), "vorgang.bereit") = (event.target, event.event_type.as_str()) else {
            return Ok(());
        };
        let Some(vorgang) = event.payload["vorgang_id"]
            .as_str()
            .and_then(|s| s.parse::<Uuid>().ok())
        else {
            return Ok(());
        };
        // The Regel engine writes "Regel {id}: Event {event}, Tiefe {n}" on everything it issues.
        let mut tx = decuma_commands::begin(&self.exec.pool, event.target).await?;
        let regel_handelte: bool = sqlx::query_scalar(
            "select exists(select 1 from regel r where r.art = 'kontierungsregel' and (
                exists(select 1 from command_log l where l.begruendung like 'Regel ' || r.id || ': Event ' || $1 || ',%')
                or exists(select 1 from bestaetigung b where b.begruendung like 'Regel ' || r.id || ': Event ' || $1 || ',%')
                or exists(select 1 from command_attempt a where a.begruendung like 'Regel ' || r.id || ': Event ' || $1 || ',%')))",
        )
        .bind(event.id.to_string())
        .fetch_one(&mut *tx)
        .await?;
        tx.rollback().await?;
        if regel_handelte {
            return Ok(());
        }
        let res = self
            .exec
            .execute(Call {
                actor: Actor::System {
                    name: "entscheidung".into(),
                },
                session: None,
                address: None,
                sprache: Sprache::De,
                target: event.target,
                name: "vorgang.kategorie_vorschlagen".into(),
                payload: json!({ "vorgang_id": vorgang }),
                idempotency_key: None,
                begruendung: Some(format!("Ereignis {}", event.id)),
            })
            .await;
        match res {
            // A refusal means the Vorgang is no case for the question; only a fault is retried.
            Err(e) if e.code == Code::Internal => Err(e),
            _ => Ok(()),
        }
    }
}

impl Consumer for Entscheider {
    fn name(&self) -> &'static str {
        "entscheidung"
    }
    fn deliver<'a>(&'a self, event: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.verarbeiten(event).await.map_err(|e| e.to_string()) })
    }
}
