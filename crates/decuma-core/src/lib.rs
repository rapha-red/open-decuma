//! Domain primitives shared by every crate: money, typed ids, and the clock.
//!
//! Domain code never reads the system clock; it receives a [`Clock`]. The workspace
//! `clippy.toml` forbids the system-clock functions, so a violation fails the lint.

use std::sync::RwLock;

pub use chrono::{DateTime, Utc};
/// Money and every other amount: a decimal, never a float.
pub use rust_decimal::Decimal as Betrag;
pub use uuid::Uuid;

macro_rules! id {
    ($name:ident) => {
        #[derive(
            Clone,
            Copy,
            Debug,
            PartialEq,
            Eq,
            Hash,
            PartialOrd,
            Ord,
            serde::Serialize,
            serde::Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

id!(MandantId);
id!(AccountId);

/// The source of "now" for domain code.
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

/// A clock that stands still until it is set. Used by `decuma dev` and tests.
pub struct SettableClock(RwLock<DateTime<Utc>>);

impl SettableClock {
    pub fn new(at: DateTime<Utc>) -> Self {
        Self(RwLock::new(at))
    }

    pub fn set(&self, at: DateTime<Utc>) {
        *self.0.write().unwrap() = at;
    }
}

impl Clock for SettableClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.read().unwrap()
    }
}
