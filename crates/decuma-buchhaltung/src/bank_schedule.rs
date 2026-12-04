//! When a Bankzugang is read unattended, and what it reminds of (ADR 0058, "Scheduler"): one pure
//! function over the health fields with the clock passed in, and one round of the in-process
//! runner of a self-hosted installation. Any other runner calls the same function and the same
//! Command (`bank_connection.sync` as the installation, without the headers of a person).

use chrono::{DateTime, Duration, NaiveDate, Utc};
use std::sync::Arc;

use decuma_commands::{
    Access, Actor, BoxFuture, Call, Code, Decision, Entry, Error, Executor, Origin, Policy, Sprache, Target,
};
use decuma_core::{MandantId, Uuid};
use serde_json::json;

/// The name of the runner's actor (`Actor::System`).
pub(crate) const RUNNER: &str = "bank_sync";
/// One unattended read a day.
const DAILY: Duration = Duration::hours(24);
/// No unattended read sooner than this after the last attempt, failed ones included (the bank
/// counts them too); the backoff retries of one day are the exception.
const GUARD: Duration = Duration::hours(20);
/// Retries after the first and the second failure of a day; the third waits for the next day.
const BACKOFF: [Duration; 2] = [Duration::hours(1), Duration::hours(4)];
/// After the provider or the bank limited the reads.
const RATE_LIMIT: Duration = Duration::hours(6);
/// Failing since this long at the last attempt: three days with failed reads (the first attempt
/// of day one, of day two after at least 20 hours, of day three after at least 40 more).
const FAILING: Duration = Duration::hours(48);
/// Reminders before `valid_until`, each once.
pub const REMINDER_DAYS: [i64; 2] = [14, 7];
/// A person or a program reads a Bankzugang at most this often.
pub const MANUAL_EVERY: Duration = Duration::minutes(5);

/// The health of a Bankzugang as the scheduler sees it (the columns of `bank_connection`).
#[derive(Clone, Debug, Default)]
pub struct Health {
    pub state: String,
    pub valid_until: Option<DateTime<Utc>>,
    pub last_attempt_at: Option<DateTime<Utc>>,
    /// Consecutive failed attempts; 0 after a success.
    pub failure_count: i32,
    /// The first failed attempt since the last success.
    pub failing_since: Option<DateTime<Utc>>,
    pub next_attempt_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reminder {
    /// `valid_until` is this many days away or less (14 or 7).
    Expiring(i64),
    /// Reads have failed on three days, since this attempt.
    Failing(DateTime<Utc>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Due {
    pub sync: bool,
    pub next_attempt_at: Option<DateTime<Utc>>,
    /// What is due to be told, whether or not it was told already (the runner remembers).
    pub reminders: Vec<Reminder>,
}

/// Whether a Bankzugang is read now, and what it reminds of. The days each read asks for are the
/// loader's, per Bankkonto (`bank_connection::range`: all history the first time, then from the
/// last delivered day minus 7).
pub fn due(h: &Health, now: DateTime<Utc>) -> Due {
    if h.state != "active" {
        return Due::default();
    }
    let mut reminders = vec![];
    if let Some(v) = h.valid_until {
        if now >= v {
            // The read ends it without asking the bank (`bank_connection.sync`). An ending that
            // failed waits a day (`reads`): the only next attempt set a day or more after `v`, since
            // every other is set before `v` and at most a day ahead.
            let next = h.next_attempt_at.filter(|n| *n - DAILY >= v).unwrap_or(now);
            return Due {
                sync: now >= next,
                next_attempt_at: Some(next),
                ..Due::default()
            };
        }
        if let Some(d) = REMINDER_DAYS.iter().rev().find(|d| v - now <= Duration::days(**d)) {
            reminders.push(Reminder::Expiring(*d));
        }
    }
    if let (Some(s), Some(a)) = (h.failing_since, h.last_attempt_at)
        && a - s >= FAILING
    {
        reminders.push(Reminder::Failing(s));
    }
    let guarded = h.last_attempt_at.map(|a| a + GUARD);
    let mut next = h.next_attempt_at.or(guarded).unwrap_or(now);
    // A retry of the day (failure 1 or 2 of a day) is not held by the guard.
    if h.failure_count % 3 == 0 {
        next = next.max(guarded.unwrap_or(next));
    }
    Due {
        sync: now >= next,
        next_attempt_at: Some(next),
        reminders,
    }
}

/// The next unattended attempt after one at `now`: the next day after a success; after the
/// `failures`-th consecutive failure +1 h, +4 h, then the next day (at the earliest the guard
/// allows); +6 h when the reads were limited.
pub fn next_attempt(now: DateTime<Utc>, failures: i32, rate_limited: bool) -> DateTime<Utc> {
    now + match failures {
        0 => DAILY,
        _ if rate_limited => RATE_LIMIT,
        n => BACKOFF.get((n - 1) as usize % 3).copied().unwrap_or(GUARD),
    }
}

/// The Events of the reminders: one per occasion and Bankzugang (`days` 14 and 7, or the start of
/// the failing run); the caller emits those not in the Event table yet. `last_day` is the day of
/// `valid_until` in the time zone of the installation (the day a person reads as the end).
pub fn events(
    id: Uuid,
    aspsp_name: &str,
    last_day: Option<NaiveDate>,
    due: &Due,
) -> Vec<(&'static str, serde_json::Value)> {
    due.reminders
        .iter()
        .map(|r| match r {
            Reminder::Expiring(days) => (
                "bank_connection.expiring",
                json!({ "bank_connection_id": id, "aspsp_name": aspsp_name, "valid_until": last_day, "days": days }),
            ),
            Reminder::Failing(since) => (
                "bank_connection.failing",
                json!({ "bank_connection_id": id, "aspsp_name": aspsp_name, "since": since }),
            ),
        })
        .collect()
}

type HealthRow = (
    Uuid,
    String,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    i32,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
);

/// The health of a Bankzugang from its row.
pub async fn health(db: &mut sqlx::PgConnection, id: Uuid) -> Result<Health, Error> {
    let r: HealthRow = sqlx::query_as(
        "select id, state, valid_until, last_attempt_at, failure_count, failing_since, next_attempt_at
         from bank_connection where id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await?;
    Ok(of(r))
}

fn of((_, state, valid_until, last_attempt_at, failure_count, failing_since, next_attempt_at): HealthRow) -> Health {
    Health {
        state,
        valid_until,
        last_attempt_at,
        failure_count,
        failing_since,
        next_attempt_at,
    }
}

/// One round of the in-process runner: under an advisory lock of the database (one runner per
/// installation, however many processes serve it), every active Bankzugang that is due is read
/// by `bank_connection.sync` as the installation, which also ends a start abandoned at the bank.
/// Returns how many reads succeeded. Reminders go out with the read (the Command emits them), so
/// the round needs no other Command. Without a provider of live bank access it does nothing (no
/// Bankzugang can be read).
/// ponytail: one lock for the whole installation and one Bankzugang after the other; per-Mandant
/// locks and parallel reads if a single runner cannot keep up.
pub async fn round(exec: &Executor) -> Result<usize, Error> {
    if exec.services.get::<decuma_ports::bank::Consent>().is_err() {
        return Ok(0);
    }
    // A session-level lock on a connection of its own, outside the pool: no transaction stays open
    // while the provider answers, and a runner that dies or is aborted mid-round drops the
    // connection, which releases the lock.
    let mut lock = exec.pool.acquire().await?.detach();
    let held: bool = sqlx::query_scalar("select pg_try_advisory_lock(hashtextextended('decuma.bank_sync', 0))")
        .fetch_one(&mut lock)
        .await?;
    if !held {
        return Ok(0);
    }
    let read = reads(exec).await;
    let unlocked = sqlx::query("select pg_advisory_unlock(hashtextextended('decuma.bank_sync', 0))")
        .execute(&mut lock)
        .await;
    drop(lock);
    let n = read?;
    unlocked?;
    Ok(n)
}

/// The reads of one round, Mandant by Mandant: a database error of one is logged and the round goes
/// on with the next.
async fn reads(exec: &Executor) -> Result<usize, Error> {
    let now = exec.clock.now();
    let mandanten: Vec<Uuid> = sqlx::query_scalar("select id from mandant_verzeichnis")
        .fetch_all(&exec.pool)
        .await?;
    let mut n = 0;
    for m in mandanten {
        match mandant_reads(exec, m, now).await {
            Ok(k) => n += k,
            Err(e) => {
                tracing::error!(mandant = %m, code = e.code.as_str(), "the bank reads of a Mandant failed: {}", e.message)
            }
        }
    }
    Ok(n)
}

/// The reads of one Mandant: its active Bankzugänge and its starts past their 30 minutes in a short
/// transaction of their own, then each one due through the Command (its own transaction; it checks
/// again under the row lock). The Command ends such a start as a late callback would.
async fn mandant_reads(exec: &Executor, m: Uuid, now: DateTime<Utc>) -> Result<usize, Error> {
    let mut n = 0;
    let target = Target::Mandant(MandantId(m));
    let mut tx = decuma_commands::begin(&exec.pool, target).await?;
    let rows: Vec<HealthRow> = sqlx::query_as(
        "select id, state, valid_until, last_attempt_at, failure_count, failing_since, next_attempt_at
         from bank_connection
         where state = 'active' or (state = 'pending' and coalesce(state_expires_at < $1, true))",
    )
    .bind(now)
    .fetch_all(&mut *tx)
    .await?;
    tx.rollback().await?;
    for r in rows {
        let (id, abandoned) = (r.0, r.1 == "pending");
        let ended = abandoned || r.2.is_some_and(|v| now >= v);
        if !abandoned && !due(&of(r), now).sync {
            continue;
        }
        let why = if abandoned {
            "Einrichtung nicht abgeschlossen"
        } else {
            "Täglicher Bankabruf"
        };
        match exec.execute(sync(target, id, why)).await {
            // Read: accounts came back. A transient failure (recorded in the health fields) or a
            // skip (no longer due under the row lock) answers without accounts.
            Ok(v) if v["accounts"].as_array().is_some_and(|a| !a.is_empty()) => n += 1,
            Ok(_) => {}
            // The installation refuses the read (its policy's decision or a counted limit): an
            // attempt, but no failure (the bank was not asked), the next one a day later. A
            // consent past its end, or a start past its 30 minutes, still ends: a change of the
            // record, no read; when that fails too, it is tried again a day later.
            Err(e) if e.code == Code::NotAllowed => {
                if ended {
                    let why = if abandoned { why } else { "Einwilligung abgelaufen" };
                    let Err(e) = ending(exec).execute(sync(target, id, why)).await else {
                        continue;
                    };
                    tracing::error!(bank_connection = %id, code = e.code.as_str(), "ending an expired bank connection failed; next attempt in a day");
                } else {
                    tracing::info!(bank_connection = %id, "unattended bank read refused by the installation; next attempt in a day");
                }
                let mut tx = decuma_commands::begin(&exec.pool, target).await?;
                sqlx::query("update bank_connection set next_attempt_at = $2 where id = $1")
                    .bind(id)
                    .bind(next_attempt(now, 0, false))
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            }
            // The Command records nothing when it fails as a whole: the operator reads it here.
            Err(e) => tracing::error!(bank_connection = %id, code = e.code.as_str(), "unattended bank read failed"),
        }
    }
    Ok(n)
}

/// `bank_connection.sync` of one Bankzugang as the installation.
fn sync(target: Target, id: Uuid, begruendung: &str) -> Call {
    Call {
        actor: Actor::System { name: RUNNER.into() },
        session: None,
        address: None,
        sprache: Sprache::De,
        target,
        name: "bank_connection.sync".into(),
        payload: json!({ "id": id }),
        idempotency_key: None,
        begruendung: Some(begruendung.into()),
        origin: None,
    }
}

/// The executor that ends a Bankzugang past `valid_until`, or a start past its 30 minutes, whose
/// reads the installation's policy refuses: without the consent port, `bank_connection.sync` can
/// only end it (no read, no call to the provider), logged and with its Event like any expiry.
/// Public for its guard test only.
#[doc(hidden)]
pub fn ending(exec: &Executor) -> Executor {
    Executor {
        policy: Arc::new(Ending(exec.policy.clone())),
        services: Arc::new((*exec.services).clone().without::<decuma_ports::bank::Consent>()),
        ..exec.clone()
    }
}

/// The policy of [`ending`]. It exists because an expiry is a change of the record that the
/// installation must make even where its policy refuses bank reads, and a Command is the only way
/// to write it with its log entry and Event. It must never allow anything but `bank_connection.sync`
/// by the runner (`Actor::System` named `bank_sync`): every other Command, every query and every
/// other actor is refused here, never handed to the installation's policy, and no tool list names
/// anything. Its executor has no consent port, so even that sync cannot read (the handler refuses
/// after the expiry branch). Guarded by `the_ending_executor_allows_only_the_runners_sync`.
struct Ending(Arc<dyn Policy>);

fn only_the_runners_sync() -> Error {
    Error::new(Code::NotAllowed, "this executor only ends an expired Bankzugang")
        .de("Hier wird nur ein abgelaufener Bankzugang beendet.")
}

impl Policy for Ending {
    fn admit<'a>(
        &'a self,
        db: &'a mut sqlx::PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<Access, Error>> {
        self.0.admit(db, actor, target)
    }
    fn decide<'a>(
        &'a self,
        _: &'a mut sqlx::PgConnection,
        actor: &'a Actor,
        _: Target,
        entry: &'a Entry,
        _: &'a serde_json::Value,
        _: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        let runner = matches!(actor, Actor::System { name } if name == RUNNER);
        let r = if runner && entry.kind == decuma_commands::Kind::Command && entry.name == "bank_connection.sync" {
            Ok(Decision::Allow)
        } else {
            Err(only_the_runners_sync())
        };
        Box::pin(async move { r })
    }
    fn limit<'a>(
        &'a self,
        db: &'a mut sqlx::PgConnection,
        actor: &'a Actor,
        target: Target,
        entry: &'a Entry,
        payload: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        self.0.limit(db, actor, target, entry, payload)
    }
    fn abfrage_erlaubt<'a>(
        &'a self,
        _: &'a mut sqlx::PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Err(only_the_runners_sync()) })
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut sqlx::PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(false) })
    }
    fn visible<'a>(
        &'a self,
        _: &'a mut sqlx::PgConnection,
        _: &'a Actor,
        _: Target,
        _: Vec<&'a Entry>,
    ) -> BoxFuture<'a, Vec<&'static str>> {
        Box::pin(async { vec![] })
    }
}

#[cfg(test)]
mod tests {
    //! ADR 0058, "Scheduler": one case per rule.
    use super::*;

    fn t(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }
    fn active() -> Health {
        Health {
            state: "active".into(),
            valid_until: Some(t("2026-08-01T00:00:00Z")),
            ..Health::default()
        }
    }

    #[test]
    fn the_rules_of_the_scheduler() {
        let now = t("2026-03-10T08:00:00Z");
        let h = |f: &dyn Fn(&mut Health)| {
            let mut h = active();
            f(&mut h);
            h
        };
        // (rule, health, sync?, next attempt)
        let cases: Vec<(&str, Health, bool, DateTime<Utc>)> = vec![
            ("never read: now", active(), true, now),
            (
                "daily: a day after a success",
                h(&|h| {
                    h.last_attempt_at = Some(t("2026-03-09T09:00:00Z"));
                    h.next_attempt_at = Some(t("2026-03-10T09:00:00Z"));
                }),
                false,
                t("2026-03-10T09:00:00Z"),
            ),
            (
                "20-hour guard: a manual read at 23:00 holds the daily slot of 08:00",
                h(&|h| {
                    h.last_attempt_at = Some(t("2026-03-09T23:00:00Z"));
                    h.next_attempt_at = Some(t("2026-03-10T07:00:00Z"));
                }),
                false,
                t("2026-03-10T19:00:00Z"),
            ),
            (
                "20-hour guard counts failed attempts (third failure of a day)",
                h(&|h| {
                    h.last_attempt_at = Some(t("2026-03-10T01:00:00Z"));
                    h.failure_count = 3;
                    h.next_attempt_at = Some(t("2026-03-10T07:00:00Z"));
                }),
                false,
                t("2026-03-10T21:00:00Z"),
            ),
            (
                "no next attempt stored: 20 hours after the last",
                h(&|h| h.last_attempt_at = Some(t("2026-03-09T12:00:00Z"))),
                true,
                t("2026-03-10T08:00:00Z"),
            ),
            (
                "backoff: a retry of the day is not held by the guard",
                h(&|h| {
                    h.last_attempt_at = Some(t("2026-03-10T07:00:00Z"));
                    h.failure_count = 1;
                    h.next_attempt_at = Some(next_attempt(t("2026-03-10T07:00:00Z"), 1, false));
                }),
                true,
                t("2026-03-10T08:00:00Z"),
            ),
            (
                "expired: read once more, which ends it",
                h(&|h| h.valid_until = Some(t("2026-03-10T08:00:00Z"))),
                true,
                now,
            ),
            ("not active: never", h(&|h| h.state = "revoked".into()), false, now),
        ];
        for (rule, health, sync, next) in cases {
            let d = due(&health, now);
            assert_eq!(d.sync, sync, "{rule}");
            let want = if health.state == "active" { Some(next) } else { None };
            assert_eq!(d.next_attempt_at, want, "{rule}");
        }
    }

    #[test]
    fn backoff_one_hour_four_hours_then_the_next_day_and_six_hours_when_limited() {
        let now = t("2026-03-10T08:00:00Z");
        let cases = [
            ("success: next day", 0, false, "2026-03-11T08:00:00Z"),
            ("first failure: +1 h", 1, false, "2026-03-10T09:00:00Z"),
            ("second failure: +4 h", 2, false, "2026-03-10T12:00:00Z"),
            (
                "third failure: next day, after the guard",
                3,
                false,
                "2026-03-11T04:00:00Z",
            ),
            ("fourth (first of day two): +1 h", 4, false, "2026-03-10T09:00:00Z"),
            ("rate limit: +6 h", 1, true, "2026-03-10T14:00:00Z"),
        ];
        for (rule, failures, limited, want) in cases {
            assert_eq!(next_attempt(now, failures, limited), t(want), "{rule}");
        }
    }

    #[test]
    fn reminders_fourteen_and_seven_days_before_valid_until_and_after_three_failed_days() {
        let v = t("2026-08-01T00:00:00Z");
        let at = |s: &str, f: &dyn Fn(&mut Health)| {
            let mut h = active();
            h.valid_until = Some(v);
            f(&mut h);
            due(&h, t(s)).reminders
        };
        let none = |_: &mut Health| {};
        assert_eq!(at("2026-07-17T23:59:59Z", &none), vec![], "15 days ahead");
        assert_eq!(at("2026-07-18T00:00:00Z", &none), vec![Reminder::Expiring(14)]);
        assert_eq!(at("2026-07-24T23:59:59Z", &none), vec![Reminder::Expiring(14)]);
        assert_eq!(
            at("2026-07-25T00:00:00Z", &none),
            vec![Reminder::Expiring(7)],
            "the 7-day one replaces the 14-day one"
        );
        let since = t("2026-03-01T08:00:00Z");
        let failing = |last: &'static str| {
            move |h: &mut Health| {
                h.failing_since = Some(since);
                h.last_attempt_at = Some(t(last));
                h.failure_count = 7;
            }
        };
        assert_eq!(
            at("2026-03-03T08:00:00Z", &failing("2026-03-02T13:00:00Z")),
            vec![],
            "two failed days"
        );
        assert_eq!(
            at("2026-03-03T08:00:00Z", &failing("2026-03-03T08:00:00Z")),
            vec![Reminder::Failing(since)],
            "the first failure of day three"
        );
    }
}
