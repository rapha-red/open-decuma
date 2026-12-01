//! Events in the outbox and the dispatcher that delivers them per consumer and Mandant in order,
//! at least once. Consumers deduplicate by event id.

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use decuma_core::{AccountId, Clock, MandantId, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};

use crate::{BoxFuture, Code, Command, Ctx, Error, Kind, Target, begin, chain::Leer};

pub(crate) async fn insert(
    db: &mut PgConnection,
    target: Target,
    log_seq: i64,
    at: DateTime<Utc>,
    events: Vec<(String, Value)>,
) -> Result<(), Error> {
    if events.is_empty() {
        return Ok(());
    }
    let (prefix, col, _) = target.sql();
    let mut seq: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select coalesce(max(seq), 0) from {prefix}event where {col} = $1"
    )))
    .bind(target.id())
    .fetch_one(&mut *db)
    .await?;
    for (event_type, payload) in events {
        seq += 1;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "insert into {prefix}event ({col}, seq, id, type, payload, at, log_seq) values ($1, $2, $3, $4, $5, $6, $7)"
        )))
        .bind(target.id())
        .bind(seq)
        .bind(Uuid::new_v4())
        .bind(event_type)
        .bind(payload)
        .bind(at)
        .bind(log_seq)
        .execute(&mut *db)
        .await?;
    }
    sqlx::query(
        "insert into pending_event (scope, id) values ($1, $2)
         on conflict (scope, id) do update set version = pending_event.version + 1",
    )
    .bind(target.scope_name())
    .bind(target.id())
    .execute(&mut *db)
    .await?;
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    #[serde(skip)]
    pub target: Target,
    pub seq: i64,
    pub id: Uuid,
    #[serde(rename = "type")]
    pub event_type: String,
    pub payload: Value,
    pub at: DateTime<Utc>,
}

/// A receiver of Events (Regel engine, webhooks, notifications). Delivery is at least once: an error
/// delivers the Event again later, [`Dispatcher::max_failures`] times; one of [`Code::Busy`] (its text
/// is that code, alone or before a colon, as [`Error`] shows itself) as often as it takes.
pub trait Consumer: Send + Sync {
    /// Stable name; the delivery state is kept under it.
    fn name(&self) -> &'static str;
    fn deliver<'a>(&'a self, event: &'a Event) -> BoxFuture<'a, Result<(), String>>;
    /// Whether the delivery of this Event may wait long for something outside: it then holds no
    /// transaction, the cursor is leased for [`LEASE_MINUTES`] instead.
    fn waits(&self, _: &Event) -> bool {
        false
    }
}

/// How long the Commands of consumers wait for a busy Mandant, once per pass: the Events of every other
/// one wait meanwhile, and a busy delivery comes again. After so many busy passes in a row it waits
/// longer: a Mandant under steady writes frees its turn only for who stands in the queue.
const PATIENCE: Duration = Duration::from_secs(2);
const BUSY_PASSES: u32 = 4;
const LONGER: u32 = 5;

/// How long a delivery of a consumer that waits keeps others away; after a process that died the
/// Event comes again then.
// ponytail: not renewed; a longer delivery may overlap with a second one (at least once anyway).
pub const LEASE_MINUTES: i64 = 5;

pub struct Dispatcher {
    pub pool: PgPool,
    pub clock: Arc<dyn Clock>,
    pub consumers: Vec<Arc<dyn Consumer>>,
    /// After this many failed deliveries of one Event it goes to the dead letters of the consumer.
    pub max_failures: i32,
    /// Wait after the first failure; doubled after each further one.
    pub backoff: chrono::Duration,
    /// How long the Commands of the consumers wait for a busy Mandant, together and once per pass.
    pub patience: Duration,
    /// Passes in a row in which a Mandant or Account was busy; gone when it caught up.
    busy: std::sync::Mutex<std::collections::HashMap<Uuid, u32>>,
}

impl Dispatcher {
    pub fn new(pool: PgPool, clock: Arc<dyn Clock>, consumers: Vec<Arc<dyn Consumer>>) -> Self {
        Self {
            pool,
            clock,
            consumers,
            max_failures: 5,
            backoff: chrono::Duration::seconds(30),
            patience: PATIENCE,
            busy: Default::default(),
        }
    }

    /// Polls for pending Events until the task is dropped.
    pub async fn run(self, poll: Duration) {
        loop {
            if let Err(e) = self.run_once().await {
                tracing::warn!(error = %e, "dispatcher");
            }
            tokio::time::sleep(poll).await;
        }
    }

    /// Delivers everything that is due now; returns the number of deliveries attempted.
    pub async fn run_once(&self) -> Result<usize, Error> {
        let pending: Vec<(String, Uuid, i64)> = sqlx::query_as("select scope, id, version from pending_event")
            .fetch_all(&self.pool)
            .await?;
        let mut attempted = 0;
        for (scope, id, version) in pending {
            let target = if scope == "mandant" {
                Target::Mandant(MandantId(id))
            } else {
                Target::Account(AccountId(id))
            };
            let mut done = true;
            let passes = self.busy.lock().expect("the busy").get(&id).copied().unwrap_or(0);
            let mut patience = self.patience * if passes >= BUSY_PASSES { LONGER } else { 1 };
            for c in &self.consumers {
                let (n, caught_up) = self.drain(target, c.as_ref(), &mut patience).await?;
                attempted += n;
                done &= caught_up;
            }
            match &mut *self.busy.lock().expect("the busy") {
                b if patience.is_zero() => drop(b.insert(id, passes + 1)),
                b if done => drop(b.remove(&id)),
                _ => {}
            }
            if done {
                sqlx::query("delete from pending_event where scope = $1 and id = $2 and version = $3")
                    .bind(&scope)
                    .bind(id)
                    .bind(version)
                    .execute(&self.pool)
                    .await?;
            }
        }
        Ok(attempted)
    }

    /// Delivers the Events of one target to one consumer in order, one transaction per Event,
    /// holding the consumer's cursor row (or its lease) so that a second dispatcher skips it.
    async fn drain(
        &self,
        target: Target,
        consumer: &dyn Consumer,
        patience: &mut Duration,
    ) -> Result<(usize, bool), Error> {
        let (prefix, col, _) = target.sql();
        let mut attempted = 0;
        loop {
            let mut tx = begin(&self.pool, target).await?;
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "insert into {prefix}consumer_cursor ({col}, consumer) values ($1, $2) on conflict do nothing"
            )))
            .bind(target.id())
            .bind(consumer.name())
            .execute(&mut *tx)
            .await?;
            let cursor: Option<(i64, i32, Option<DateTime<Utc>>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "select delivered_seq, failures, next_attempt_at from {prefix}consumer_cursor
                 where {col} = $1 and consumer = $2 for update skip locked"
            )))
            .bind(target.id())
            .bind(consumer.name())
            .fetch_optional(&mut *tx)
            .await?;
            let Some((delivered, failures, next_at)) = cursor else {
                return Ok((attempted, false));
            };
            let now = self.clock.now();
            if next_at.is_some_and(|t| t > now) {
                return Ok((attempted, false));
            }
            let row: Option<(i64, Uuid, String, Value, DateTime<Utc>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "select seq, id, type, payload, at from {prefix}event where {col} = $1 and seq > $2 order by seq limit 1"
            )))
            .bind(target.id())
            .bind(delivered)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((seq, id, event_type, payload, at)) = row else {
                tx.commit().await?;
                return Ok((attempted, true));
            };
            let event = Event {
                target,
                seq,
                id,
                event_type,
                payload,
                at,
            };
            attempted += 1;
            let update = format!(
                "update {prefix}consumer_cursor set delivered_seq = $3, failures = $4, next_attempt_at = $5
                 where {col} = $1 and consumer = $2"
            );
            let lease = consumer
                .waits(&event)
                .then(|| now + chrono::Duration::minutes(LEASE_MINUTES));
            let result = if let Some(until) = lease {
                sqlx::query(sqlx::AssertSqlSafe(update.clone()))
                    .bind(target.id())
                    .bind(consumer.name())
                    .bind(delivered)
                    .bind(failures)
                    .bind(until)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                let r = crate::turn::patient(*patience, consumer.deliver(&event)).await;
                tx = begin(&self.pool, target).await?;
                let still: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                    "select delivered_seq from {prefix}consumer_cursor
                     where {col} = $1 and consumer = $2 and delivered_seq = $3 and next_attempt_at = $4 for update"
                )))
                .bind(target.id())
                .bind(consumer.name())
                .bind(delivered)
                .bind(until)
                .fetch_optional(&mut *tx)
                .await?;
                if still.is_none() {
                    // The lease ran out and another dispatcher goes on.
                    return Ok((attempted, false));
                }
                r
            } else {
                crate::turn::patient(*patience, consumer.deliver(&event)).await
            };
            match result {
                Ok(()) => {
                    sqlx::query(sqlx::AssertSqlSafe(update))
                        .bind(target.id())
                        .bind(consumer.name())
                        .bind(seq)
                        .bind(0)
                        .bind(None::<DateTime<Utc>>)
                        .execute(&mut *tx)
                        .await?;
                    tx.commit().await?;
                }
                Err(error) if failures + 1 >= self.max_failures && !busy(&error) => {
                    tracing::warn!(consumer = consumer.name(), seq, "event moved to dead letters");
                    sqlx::query(sqlx::AssertSqlSafe(format!(
                        "insert into {prefix}dead_letter ({col}, consumer, event_seq, at, error) values ($1, $2, $3, $4, $5)"
                    )))
                    .bind(target.id())
                    .bind(consumer.name())
                    .bind(seq)
                    .bind(now)
                    .bind(&error)
                    .execute(&mut *tx)
                    .await?;
                    sqlx::query(sqlx::AssertSqlSafe(update))
                        .bind(target.id())
                        .bind(consumer.name())
                        .bind(seq)
                        .bind(0)
                        .bind(None::<DateTime<Utc>>)
                        .execute(&mut *tx)
                        .await?;
                    tx.commit().await?;
                }
                Err(error) => {
                    // Nothing was tried while the Mandant was busy: no failure, and soon again.
                    let failures = failures - i32::from(busy(&error));
                    if busy(&error) {
                        *patience = Duration::ZERO;
                    }
                    let wait = self.backoff * 2i32.pow(failures.clamp(0, 16) as u32);
                    sqlx::query(sqlx::AssertSqlSafe(update))
                        .bind(target.id())
                        .bind(consumer.name())
                        .bind(delivered)
                        .bind(failures + 1)
                        .bind(Some(now + wait))
                        .execute(&mut *tx)
                        .await?;
                    tx.commit().await?;
                    return Ok((attempted, false));
                }
            }
        }
    }
}

fn busy(error: &str) -> bool {
    error.split(':').next() == Some(Code::Busy.as_str())
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DeadLetter {
    pub consumer: String,
    pub event_seq: i64,
    pub event_type: String,
    pub at: DateTime<Utc>,
    pub error: String,
}

/// Query: Events of the Mandant a consumer gave up on.
pub struct UnzustellbareEvents;

impl Command for UnzustellbareEvents {
    const NAME: &'static str = "event.list_undeliverable";
    const DESCRIPTION: &'static str =
        "List the Events of the Mandant that a consumer gave up on after repeated failures.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<DeadLetter>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<DeadLetter>, Error> {
        let rows: Vec<(String, i64, String, DateTime<Utc>, String)> = sqlx::query_as(
            "select d.consumer, d.event_seq, e.type, d.at, d.error from dead_letter d
             join event e on e.mandant_id = d.mandant_id and e.seq = d.event_seq order by d.at, d.event_seq",
        )
        .fetch_all(ctx.db())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(consumer, event_seq, event_type, at, error)| DeadLetter {
                consumer,
                event_seq,
                event_type,
                at,
                error,
            })
            .collect())
    }
}
