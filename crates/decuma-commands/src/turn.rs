//! The turn of a Command: writing Commands of one Mandant or Account run one after the other
//! ([`crate::chain::lock`]). Who waits for it does so here first, without a connection of the pool,
//! so a long Command (a transmission) never takes the connections of the other Mandanten.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;

use crate::{Error, Services, Target, Uuid};

/// How long a Command waits for its turn, here and for another process of the installation: 30
/// seconds, or what a service of this type says (tests).
#[derive(Clone, Copy)]
pub struct TurnWait(pub Duration);

pub(crate) fn limit(services: &Services) -> Duration {
    services.get::<TurnWait>().map_or(Duration::from_secs(30), |w| w.0)
}

// ponytail: of this process; a second server process on the database holds one connection per
// waiting Mandant, for that time at most.
static TURNS: Mutex<Option<HashMap<Uuid, Weak<tokio::sync::Mutex<()>>>>> = Mutex::new(None);

pub(crate) fn busy() -> Error {
    crate::conflict(
        "another change of this Mandant is still running; nothing was done",
        "Eine andere Änderung dieses Mandanten läuft noch; es wurde nichts getan.",
        "Try again in a few minutes; a transmission to ELSTER takes that long at most.",
        "in ein paar Minuten noch einmal versuchen",
    )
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
        assert_eq!(within(a, short).await.err().unwrap().code, crate::Code::Conflict);
        assert!(within(b, short).await.unwrap().is_some());
        drop(held);
        assert!(within(a, short).await.unwrap().is_some());
        assert!(within(Target::Installation, short).await.unwrap().is_none());
        let _ = within(b, short).await.unwrap();
        let mut turns = TURNS.lock().unwrap();
        assert!(!turns.get_or_insert_default().contains_key(&a.id()));
    }
}
