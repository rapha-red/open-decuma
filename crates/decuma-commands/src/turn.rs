//! The turn of a Command: writing Commands of one Mandant or Account run one after the other
//! ([`crate::chain::lock`]). Who waits for it does so here first, without a connection of the pool,
//! so a long Command (a transmission) never takes the connections of the other Mandanten.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;

use crate::{Code, Error, Services, Target, Uuid};

/// How long a Command waits for its turn, here and for another process of the installation: 30
/// seconds, or what a service of this type says (tests).
#[derive(Clone, Copy)]
pub struct TurnWait(pub Duration);

tokio::task_local! {
    static PATIENCE: Duration;
}

/// Every Command that `f` runs waits for the turn of its Mandant (or Account) `at_most` this long, then
/// answers [`Code::Busy`] (nothing was done; the same call again later). For whoever works through a
/// queue of many Mandanten (the outbox consumers, a job or worker of an embedding build): the busy one
/// comes again, the others do not wait behind it. It only shortens: the installation's [`TurnWait`]
/// stays the upper bound, and outside of it that wait holds. Task-local: a task that `f` spawns waits
/// the [`TurnWait`].
///
/// ```no_run
/// # async fn step() -> Result<(), decuma_commands::Error> { Ok(()) }
/// # async fn x() {
/// use std::time::Duration;
/// match decuma_commands::turn::patient(Duration::from_secs(2), step()).await {
///     Err(e) if e.code == decuma_commands::Code::Busy => { /* again later */ }
///     other => { other.unwrap(); }
/// }
/// # }
/// ```
pub async fn patient<F: Future>(at_most: Duration, f: F) -> F::Output {
    PATIENCE.scope(at_most, f).await
}

pub(crate) fn limit(services: &Services) -> Duration {
    let limit = services.get::<TurnWait>().map_or(Duration::from_secs(30), |w| w.0);
    PATIENCE.try_with(|p| limit.min(*p)).unwrap_or(limit)
}

// ponytail: of this process; a second server process on the database holds one connection per
// waiting Mandant, for that time at most.
static TURNS: Mutex<Option<HashMap<Uuid, Weak<tokio::sync::Mutex<()>>>>> = Mutex::new(None);

pub(crate) fn busy() -> Error {
    Error::new(
        Code::Busy,
        "another change of this Mandant is still running; nothing was done",
    )
    .de("Eine andere Änderung dieses Mandanten läuft noch; es wurde nichts getan.")
}

/// None for what has no chain: the installation, and an anonymous call.
pub(crate) async fn within(target: Target, limit: Duration) -> Result<Option<OwnedMutexGuard<()>>, Error> {
    if target.id().is_nil() {
        return Ok(None);
    }
    let turn = {
        let mut turns = TURNS.lock().expect("the turns");
        let turns = turns.get_or_insert_default();
        match turns.get(&target.id()).and_then(Weak::upgrade) {
            Some(t) => t,
            None => {
                turns.retain(|_, t| t.strong_count() > 0);
                let t = Arc::new(tokio::sync::Mutex::new(()));
                turns.insert(target.id(), Arc::downgrade(&t));
                t
            }
        }
    };
    match tokio::time::timeout(limit, turn.lock_owned()).await {
        Ok(t) => Ok(Some(t)),
        Err(_) => Err(busy()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One at a time per Mandant; the wait is bounded; another Mandant does not wait; nothing is kept.
    #[tokio::test]
    async fn one_at_a_time_and_a_bounded_wait() {
        let (a, b) = (
            Target::Mandant(decuma_core::MandantId(Uuid::new_v4())),
            Target::Mandant(decuma_core::MandantId(Uuid::new_v4())),
        );
        let short = Duration::from_millis(20);
        let held = within(a, short).await.unwrap();
        assert_eq!(within(a, short).await.err().unwrap().code, Code::Busy);
        assert!(within(b, short).await.unwrap().is_some());
        drop(held);
        assert!(within(a, short).await.unwrap().is_some());
        assert!(within(Target::Installation, short).await.unwrap().is_none());
        let _ = within(b, short).await.unwrap();
        let mut turns = TURNS.lock().unwrap();
        assert!(!turns.get_or_insert_default().contains_key(&a.id()));
    }
}
