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

// Internal: domain model, Mandant; D-273; GmbH & Co. KG: a KG, kb jahresabschluss/gliederung-bilanz-und-guv.md
/// The Rechtsform of a Mandant that is not a natürliche Person, from one fixed list (domain model,
/// Mandant). GmbH (§ 13 Abs. 1 GmbHG), UG (§ 5a GmbHG), AG (§ 1 Abs. 1 AktG), eG (§ 17 Abs. 1 GenG)
/// and eingetragener Verein (§ 21 BGB) are juristische Personen; the others are
/// Personengesellschaften (GmbH & Co. KG: a KG).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Rechtsform {
    Gmbh,
    Ug,
    Gbr,
    Partg,
    PartgMbb,
    Ohg,
    Kg,
    GmbhCoKg,
    Ag,
    Eg,
    Ev,
}

impl Rechtsform {
    pub const ALLE: [Rechtsform; 11] = [
        Rechtsform::Gmbh,
        Rechtsform::Ug,
        Rechtsform::Gbr,
        Rechtsform::Partg,
        Rechtsform::PartgMbb,
        Rechtsform::Ohg,
        Rechtsform::Kg,
        Rechtsform::GmbhCoKg,
        Rechtsform::Ag,
        Rechtsform::Eg,
        Rechtsform::Ev,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Rechtsform::Gmbh => "gmbh",
            Rechtsform::Ug => "ug",
            Rechtsform::Gbr => "gbr",
            Rechtsform::Partg => "partg",
            Rechtsform::PartgMbb => "partg_mbb",
            Rechtsform::Ohg => "ohg",
            Rechtsform::Kg => "kg",
            Rechtsform::GmbhCoKg => "gmbh_co_kg",
            Rechtsform::Ag => "ag",
            Rechtsform::Eg => "eg",
            Rechtsform::Ev => "ev",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALLE.into_iter().find(|r| r.as_str() == s)
    }

    /// The name as the law writes it.
    pub fn bezeichnung(self) -> &'static str {
        match self {
            Rechtsform::Gmbh => "GmbH",
            Rechtsform::Ug => "UG (haftungsbeschränkt)",
            Rechtsform::Gbr => "GbR",
            Rechtsform::Partg => "PartG",
            Rechtsform::PartgMbb => "PartG mbB",
            Rechtsform::Ohg => "OHG",
            Rechtsform::Kg => "KG",
            Rechtsform::GmbhCoKg => "GmbH & Co. KG",
            Rechtsform::Ag => "AG",
            Rechtsform::Eg => "eG",
            Rechtsform::Ev => "eingetragener Verein",
        }
    }

    pub fn personengesellschaft(self) -> bool {
        !matches!(
            self,
            Rechtsform::Gmbh | Rechtsform::Ug | Rechtsform::Ag | Rechtsform::Eg | Rechtsform::Ev
        )
    }

    /// GmbH and UG: the built track of a juristische Person (Bilanz of § 266 HGB, books by law, the
    /// Gesellschafter Konto of "privat ausgelegt"; kb jahresabschluss/euer-und-anlage-aveuer.md). The
    /// other juristische Personen are refused at creation (D-154) and where their own rules apply.
    pub fn kapitalgesellschaft(self) -> bool {
        matches!(self, Rechtsform::Gmbh | Rechtsform::Ug)
    }

    /// The Rechtsformen that can be chosen today (D-154): GmbH, UG, GbR, PartG. The others stay on
    /// the list for later and are refused at creation and in `legal_form.set`.
    pub fn angeboten(self) -> bool {
        matches!(
            self,
            Rechtsform::Gmbh | Rechtsform::Ug | Rechtsform::Gbr | Rechtsform::Partg
        )
    }
}

/// The side of a Buchungszeile held as the stored word (`soll`, `haben`), named `debit` and
/// `credit` on the API: `#[serde(with = "decuma_core::side")]` on a `String` field.
pub mod side {
    use serde::{Deserialize, Deserializer, Serializer};

    /// The schema of the field: debit or credit.
    #[derive(schemars::JsonSchema)]
    #[serde(rename_all = "snake_case")]
    #[allow(dead_code)]
    pub enum Side {
        Debit,
        Credit,
    }

    #[allow(clippy::ptr_arg)] // serialize_with passes the field itself
    pub fn serialize<S: Serializer>(s: &String, ser: S) -> Result<S::Ok, S::Error> {
        ser.serialize_str(if s == "soll" { "debit" } else { "credit" })
    }

    /// Accepts both names: stored records keep `soll` and `haben`.
    pub fn deserialize<'de, D: Deserializer<'de>>(de: D) -> Result<String, D::Error> {
        match String::deserialize(de)?.as_str() {
            "debit" | "soll" => Ok("soll".into()),
            "credit" | "haben" => Ok("haben".into()),
            x => Err(serde::de::Error::custom(format!("side is debit or credit, not {x}"))),
        }
    }
}
