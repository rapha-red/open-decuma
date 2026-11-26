//! What fires by itself can be paused with a reason and resumed by that reason (D-285): the shared
//! shape of the four kinds (Regeln, series of Rechnungen, Fixkosten series, the automatic Mahnwesen).
//! Nothing is deleted or changed by a pause; what fell due meanwhile is listed, never caught up.

use chrono::NaiveDate;
use decuma_core::Uuid;
use serde::Serialize;

/// What would have run while paused: the due day and what it concerns (an event, a Rechnung).
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Ausgelassen {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub bezug: Option<Uuid>,
}

/// One paused function.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Posten {
    /// regel, serie, fixkosten or mahnwesen.
    #[serde(rename = "kind")]
    pub art: String,
    pub id: Option<Uuid>,
    pub name: String,
    pub ausgelassen: Vec<Ausgelassen>,
}

/// The reason is a short key (`downgrade`), never empty.
pub fn grund_pruefen(grund: &str) -> Result<(), decuma_commands::Error> {
    if grund.is_empty() || grund.len() > 40 || !grund.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
        return Err(crate::validation(
            "grund is a key of lower-case letters and underscores, at most 40",
            "grund ist ein Schlüssel aus Kleinbuchstaben und Unterstrichen, höchstens 40 Zeichen.",
        ));
    }
    Ok(())
}
