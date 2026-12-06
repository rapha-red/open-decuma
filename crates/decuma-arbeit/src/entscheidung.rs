//! The decision port (ADR 0045): a consumer of the outbox that runs after the Regeln. On
//! `case.ready`, and once more on `beleg_data.corrected` (a person corrected the Belegdaten
//! and a line has no Kategorie), and on `question.opened` beside a question on the day of the supply, the
//! recipient or an invoice defect (the Kategorie is proposed while the case waits), it asks `case.propose_category` unless a Kontierungsregel
//! acted on the Event (it booked, asked for a confirmation, or was refused); on `bank_transaction.received` it
//! asks `bank_transaction.propose_category` for each Bankumsatz whose Rückfrage
//! `bankumsatz_ohne_beleg` is still open and was not asked about (a Regel that matched the line
//! closed it first). It is registered only when the installation has a decision port, so without
//! one nothing changes.

use decuma_commands::outbox::{Consumer, Event};
use decuma_commands::{Actor, BoxFuture, Call, Error, Executor, Sprache, Target};
use decuma_core::Uuid;
use serde_json::json;

pub struct Entscheider {
    pub exec: Executor,
}

/// The Events a question to the decision port may follow.
fn asks(event_type: &str) -> bool {
    [
        "case.ready",
        "beleg_data.corrected",
        "question.opened",
        "bank_transaction.received",
    ]
    .contains(&event_type)
}

impl Entscheider {
    async fn verarbeiten(&self, event: &Event) -> Result<(), Error> {
        let Target::Mandant(_) = event.target else {
            return Ok(());
        };
        match event.event_type.as_str() {
            "case.ready" | "beleg_data.corrected" => self.beleg(event).await,
            // Beside a question on the day, the recipient or an invoice defect.
            "question.opened"
                if [
                    decuma_buchhaltung::reading::QUESTION,
                    decuma_buchhaltung::rechnungspruefung::EMPFAENGER_RUECKFRAGE,
                ]
                .contains(&event.payload["art"].as_str().unwrap_or_default()) =>
            {
                let q = event.payload["rueckfrage_id"]
                    .as_str()
                    .and_then(|s| s.parse::<Uuid>().ok());
                let mut tx = decuma_commands::begin(&self.exec.pool, event.target).await?;
                let open: bool =
                    sqlx::query_scalar("select exists(select 1 from rueckfrage where id = $1 and zustand = 'offen')")
                        .bind(q)
                        .fetch_one(&mut *tx)
                        .await?;
                tx.rollback().await?;
                if open { self.beleg(event).await } else { Ok(()) }
            }
            "bank_transaction.received" => self.bankumsaetze(event).await,
            _ => Ok(()),
        }
    }

    async fn beleg(&self, event: &Event) -> Result<(), Error> {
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
        let proposed = self
            .fragen(event, "case.propose_category", json!({ "case_id": vorgang }))
            .await?;
        // Under "Automatisch buchen ab Konfidenz" the proposal may book alone (ADR 0062).
        if proposed.is_some_and(|o| o["result"] == "vorgeschlagen") {
            self.fragen(event, "case.book_automatically", json!({ "case_id": vorgang }))
                .await?;
        }
        Ok(())
    }

    async fn bankumsaetze(&self, event: &Event) -> Result<(), Error> {
        let mut tx = decuma_commands::begin(&self.exec.pool, event.target).await?;
        let umsaetze: Vec<Uuid> = sqlx::query_scalar(
            "select bv.umsatz_id from bankumsatz_vorgang bv join rueckfrage r on r.vorgang_id = bv.vorgang_id
             join bankumsatz u on u.id = bv.umsatz_id and u.betrag < 0
             where r.art = 'bankumsatz_ohne_beleg' and r.zustand = 'offen' and r.bezug->>'entschieden' is null
             order by r.erstellt_am, bv.umsatz_id",
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.rollback().await?;
        for u in umsaetze {
            self.fragen(
                event,
                "bank_transaction.propose_category",
                json!({ "bank_transaction_id": u }),
            )
            .await?;
        }
        Ok(())
    }

    async fn fragen(
        &self,
        event: &Event,
        name: &str,
        payload: serde_json::Value,
    ) -> Result<Option<serde_json::Value>, Error> {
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
                name: name.into(),
                payload,
                idempotency_key: None,
                begruendung: Some(format!("Ereignis {}", event.id)),
                origin: None,
            })
            .await;
        match res {
            // A refusal means the case is none for the question; only a fault or a busy Mandant (or too
            // many questions at once) is retried.
            Err(e) if e.code.transient() => Err(e),
            Err(_) => Ok(None),
            Ok(v) => Ok(Some(v)),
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
    fn waits(&self, event: &Event) -> bool {
        asks(&event.event_type)
    }
}
