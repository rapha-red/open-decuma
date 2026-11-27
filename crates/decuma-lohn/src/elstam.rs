//! ELStAM by hand (kb lohn/lohnsteuer-anmeldung-und-bescheinigungen.md, "ELStAM"): the person reads
//! the Lohnsteuerabzugsmerkmale in the official portal and records them with the day of the
//! retrieval and the source; every retrieval stays in the history, a change becomes a new state of
//! the Arbeitnehmer from its day. The employer asks for the changes monthly (§ 39e Abs. 5 EStG):
//! a run warns when the last retrieval of a person is older than one month.

use chrono::{Months, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::befehle::{Stand, internal};
use crate::lohnsteuer::{self, Merkmale};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordPayload {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    /// The day the Merkmale were read in the official portal.
    pub retrieved_on: NaiveDate,
    /// Where they were read, for example "Mein ELSTER, Arbeitgeberfunktionen" or "Bescheinigung für
    /// den Lohnsteuerabzug".
    pub source: String,
    /// The Lohnsteuerabzugsmerkmale as read.
    pub lohnsteuer: Merkmale,
    /// The day the Merkmale apply from; default the day of the retrieval.
    #[serde(default)]
    pub valid_from: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Recorded {
    pub retrieval_id: Uuid,
    /// The Merkmale differ from the state they apply to: a new state of the Arbeitnehmer from `valid_from`.
    pub changed: bool,
}

pub struct Record;

impl Command for Record {
    const NAME: &'static str = "elstam.record";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Record the Lohnsteuerabzugsmerkmale of an Arbeitnehmer as read by hand in the official portal (ELStAM), with the day it was read and the source. Every reading stays in the history; changed Merkmale become a new state from their day (refused inside a settled month).";
    type Payload = RecordPayload;
    type Output = Recorded;
    async fn handle(p: RecordPayload, ctx: &mut Ctx) -> Result<Recorded, Error> {
        lohnsteuer::pruefen(&p.lohnsteuer)?;
        if p.source.trim().is_empty() {
            return Err(
                Error::new(Code::Validation, "source names where the Merkmale were read")
                    .de("source nennt, wo die Merkmale abgerufen wurden."),
            );
        }
        if p.retrieved_on > ctx.heute() {
            return Err(
                Error::new(Code::Validation, "the retrieval lies in the future").de("Der Abruf liegt in der Zukunft.")
            );
        }
        let ab = p.valid_from.unwrap_or(p.retrieved_on);
        let staende = crate::befehle::staende(ctx, p.arbeitnehmer_id).await?;
        let Some((_, aktuell)) = staende.iter().rev().find(|(d, _)| *d <= ab).or(staende.first()) else {
            return Err(Error::new(Code::NotFound, "no such Arbeitnehmer").de("Diesen Arbeitnehmer gibt es nicht."));
        };
        let neu = serde_json::to_value(&p.lohnsteuer).map_err(internal)?;
        let changed = serde_json::to_value(&aktuell.lohnsteuer).map_err(internal)? != neu;
        if changed {
            let s = Stand {
                lohnsteuer: p.lohnsteuer.clone(),
                elstam_abgerufen_am: p.retrieved_on,
                ..aktuell.clone()
            };
            crate::befehle::stand_eintragen(ctx, p.arbeitnehmer_id, ab, &s).await?;
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into elstam_abruf (mandant_id, id, arbeitnehmer_id, abgerufen_am, quelle, gueltig_ab, merkmale, geaendert, actor, angelegt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(p.arbeitnehmer_id)
        .bind(p.retrieved_on)
        .bind(p.source.trim())
        .bind(ab)
        .bind(&neu)
        .bind(changed)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Recorded {
            retrieval_id: id,
            changed,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListPayload {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Retrieval {
    pub retrieval_id: Uuid,
    pub retrieved_on: NaiveDate,
    pub source: String,
    pub valid_from: NaiveDate,
    pub lohnsteuer: Value,
    pub changed: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Retrievals {
    /// Newest first.
    pub retrievals: Vec<Retrieval>,
}

pub struct List;

impl Command for List {
    const NAME: &'static str = "elstam.list";
    const DESCRIPTION: &'static str = "The history of the ELStAM readings of an Arbeitnehmer, newest first: day, source, the Merkmale and the day they apply from.";
    const KIND: Kind = Kind::Query;
    type Payload = ListPayload;
    type Output = Retrievals;
    async fn handle(p: ListPayload, ctx: &mut Ctx) -> Result<Retrievals, Error> {
        let rows: Vec<(Uuid, NaiveDate, String, NaiveDate, Value, bool)> = sqlx::query_as(
            "select id, abgerufen_am, quelle, gueltig_ab, merkmale, geaendert from elstam_abruf
              where arbeitnehmer_id = $1 order by abgerufen_am desc, angelegt_am desc",
        )
        .bind(p.arbeitnehmer_id)
        .fetch_all(ctx.db())
        .await?;
        Ok(Retrievals {
            retrievals: rows
                .into_iter()
                .map(
                    |(retrieval_id, retrieved_on, source, valid_from, lohnsteuer, changed)| Retrieval {
                        retrieval_id,
                        retrieved_on,
                        source,
                        valid_from,
                        lohnsteuer,
                        changed,
                    },
                )
                .collect(),
        })
    }
}

/// The day of the last retrieval of a person: the newest recorded one, or the day of the state.
pub(crate) async fn zuletzt(ctx: &mut Ctx, id: Uuid, stand: &Stand) -> Result<NaiveDate, Error> {
    let d: Option<NaiveDate> =
        sqlx::query_scalar("select max(abgerufen_am) from elstam_abruf where arbeitnehmer_id = $1")
            .bind(id)
            .fetch_one(ctx.db())
            .await?;
    Ok(d.map_or(stand.elstam_abgerufen_am, |d| d.max(stand.elstam_abgerufen_am)))
}

/// Warns for each person whose last retrieval lies more than one month before `tag`.
pub(crate) async fn warnen(ctx: &mut Ctx, personen: &[(Uuid, String, Stand)], tag: NaiveDate) -> Result<(), Error> {
    for (id, name, s) in personen {
        let z = zuletzt(ctx, *id, s).await?;
        if z + Months::new(1) < tag {
            ctx.warn(
                "elstam_older_than_one_month",
                &format!("{name}: the Lohnsteuerabzugsmerkmale were last retrieved on {z}; the employer asks for the changes monthly (§ 39e Abs. 5 EStG). Retrieve them in the official portal and record them (elstam.record)."),
                &format!(
                    "{name}: Die Lohnsteuerabzugsmerkmale wurden zuletzt am {} abgerufen; der Arbeitgeber fragt die Änderungen monatlich ab (§ 39e Abs. 5 EStG). Ruf sie im amtlichen Portal ab und trag sie ein.",
                    z.format("%d.%m.%Y")
                ),
            );
        }
    }
    Ok(())
}
