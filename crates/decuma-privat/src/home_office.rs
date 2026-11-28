//! The home-office days of one Person and year (#231; case est-az-014; kb
//! einkommensteuer/arbeitszimmer-und-tagespauschale.md, "Folgen für die Software", Tagespauschale bei
//! Anstellung und Betrieb): one input for both sides, so a shared day is never counted twice. The
//! Anlage N takes her employment days from it (`laden`), the Einnahmenüberschussrechnung of her Betrieb
//! the business days (decuma-erklaerung, euer_abzug). Above the cap neither side gets a Tagespauschale
//! until she names the side to cut.

use chrono::NaiveDate;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use decuma_einkommensteuer::betriebsausgaben::{CutSide, DaysSplit, DaysSplitResult, days_split};
use serde::{Deserialize, Serialize};

use crate::{internal, natuerlich, parameter, validation};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Assigned {
    pub business: i64,
    pub employment: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetDays {
    pub person_id: Uuid,
    pub year: i32,
    /// Days mainly at home for the employment alone.
    pub only_employment: i64,
    /// Days mainly at home for her Betrieb alone.
    pub only_business: i64,
    /// Days mainly at home with both activities.
    pub shared: i64,
    /// How the shared days are assigned; they add up to `shared`.
    #[serde(default)]
    pub assigned: Option<Assigned>,
    /// Above the cap: the side whose days are cut.
    #[serde(default)]
    pub cut: Option<CutSide>,
    pub reason: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetDays {
    pub person_id: Uuid,
    pub year: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct HomeOfficeDays {
    pub person_id: Uuid,
    pub year: i32,
    /// The stored input; None: not stated.
    pub input: Option<DaysSplit>,
    /// Both sides from it: the days of the Anlage N and the EÜR, the Tagespauschale of each or the
    /// question that holds both back.
    pub result: Option<DaysSplitResult>,
    /// The Person has a Betrieb: without one only the days of the employment are asked.
    pub has_betrieb: bool,
}

/// The newest stored input of a Person for a year.
pub async fn stored(ctx: &mut Ctx, person: Uuid, jahr: i32) -> Result<Option<DaysSplit>, Error> {
    let w: Option<serde_json::Value> = sqlx::query_scalar(
        "select werte from home_office_days where person_id = $1 and jahr = $2 order by nr desc limit 1",
    )
    .bind(person)
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    w.map(serde_json::from_value).transpose().map_err(internal)
}

async fn lesen(ctx: &mut Ctx, person: Uuid, jahr: i32) -> Result<HomeOfficeDays, Error> {
    let input = stored(ctx, person, jahr).await?;
    let result = match &input {
        Some(x) => Some(days_split(&parameter(ctx, jahr).await?, x).map_err(internal)?),
        None => None,
    };
    let has_betrieb: bool = sqlx::query_scalar("select exists(select 1 from betrieb where person_id = $1)")
        .bind(person)
        .fetch_one(ctx.db())
        .await?;
    Ok(HomeOfficeDays {
        person_id: person,
        year: jahr,
        input,
        result,
        has_betrieb,
    })
}

pub struct HomeOfficeSetDays;

impl Command for HomeOfficeSetDays {
    const NAME: &'static str = "home_office.set_days";
    const DESCRIPTION: &'static str = "Stores the home-office days of one Person and year for both sides of the Tagespauschale: days mainly at home for the employment alone, for her Betrieb alone and with both activities, how the shared days are assigned (business, employment) and, above the cap per person, the side to cut (employment or business). The Anlage N and the Einnahmenüberschussrechnung of her Betrieb both read it; it replaces home_office.days and the Homeoffice days of input.set for that Person and year. The newest statement holds. Returns both sides, or the question that holds the Tagespauschale back on both.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SetDays;
    type Output = HomeOfficeDays;
    async fn handle(p: SetDays, ctx: &mut Ctx) -> Result<HomeOfficeDays, Error> {
        natuerlich(ctx).await?;
        if p.reason.trim().is_empty() {
            return Err(validation("give a reason", "Gib einen Grund an."));
        }
        let da: bool = sqlx::query_scalar("select exists(select 1 from person where id = $1)")
            .bind(p.person_id)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(validation(
                "person_id: no Person of this Mandant",
                "person_id: keine Person dieses Mandanten",
            ));
        }
        let betriebe: i64 = sqlx::query_scalar("select count(*) from betrieb where person_id = $1")
            .bind(p.person_id)
            .fetch_one(ctx.db())
            .await?;
        if betriebe > 1 {
            // ponytail: one Betrieb per input; several Betriebe state the amount per Betrieb.
            return Err(validation(
                "this Person has more than one Betrieb: state the Tagespauschale per Betrieb with filing.set_input (home_office.share)",
                "Diese Person hat mehr als einen Betrieb: Gib die Tagespauschale je Betrieb in der Einnahmenüberschussrechnung an.",
            ));
        }
        let tage_im_jahr = if NaiveDate::from_ymd_opt(p.year, 2, 29).is_some() {
            366
        } else {
            365
        };
        let a = p.assigned.map(|a| (a.business, a.employment));
        if [p.only_employment, p.only_business, p.shared].iter().any(|d| *d < 0)
            || a.is_some_and(|(b, e)| b < 0 || e < 0)
        {
            return Err(validation("no negative days", "keine negativen Tage"));
        }
        if p.only_employment + p.only_business + p.shared > tage_im_jahr {
            return Err(validation(
                format!("the days together exceed the {tage_im_jahr} days of the year"),
                format!("Die Tage zusammen sind mehr als die {tage_im_jahr} Tage des Jahres."),
            ));
        }
        if a.is_some_and(|(b, e)| b + e != p.shared) {
            return Err(validation(
                "assigned: business and employment add up to the shared days",
                "Die zugeordneten Tage ergeben zusammen die Tage mit beiden Tätigkeiten.",
            ));
        }
        let werte = DaysSplit {
            only_employment: p.only_employment,
            only_business: p.only_business,
            shared: p.shared,
            assigned: a,
            cut: p.cut,
        };
        sqlx::query(
            "insert into home_office_days (mandant_id, id, person_id, jahr, werte, grund, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.person_id)
        .bind(p.year)
        .bind(serde_json::to_value(&werte).map_err(internal)?)
        .bind(p.reason.trim())
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        lesen(ctx, p.person_id, p.year).await
    }
}

pub struct HomeOfficeGetDays;

impl Command for HomeOfficeGetDays {
    const NAME: &'static str = "home_office.get_days";
    const DESCRIPTION: &'static str = "The stored home-office days of one Person and year with both sides of the Tagespauschale: the days for the Anlage N and the Einnahmenüberschussrechnung, the amount of each, or the open question.";
    const KIND: Kind = Kind::Query;
    type Payload = GetDays;
    type Output = HomeOfficeDays;
    async fn handle(p: GetDays, ctx: &mut Ctx) -> Result<HomeOfficeDays, Error> {
        lesen(ctx, p.person_id, p.year).await
    }
}
