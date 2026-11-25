//! Gründung (Verwaltung 1, block 8; kb verwaltung/gruendung-steuerliche-erfassung.md): a Mandant
//! "in Gründung" with the three days (Beurkundung, Eintragung, Beginn der Tätigkeit; each may be
//! missing) and the checklist with its dates from `pflichten::checkliste`. The month for the
//! notification and the Fragebogen runs from the earliest event, named as the method.

use chrono::NaiveDate;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use decuma_mandant::fristen;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pflichten::{self as p, Schritt};
use crate::zahlung::Werte;
use crate::{internal, validation};

#[derive(Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "GruendungTage")]
pub struct Tage {
    #[serde(default)]
    pub beurkundung: Option<NaiveDate>,
    #[serde(default)]
    pub eintragung: Option<NaiveDate>,
    #[serde(default)]
    pub beginn: Option<NaiveDate>,
    /// Employees from the start: the Betriebsnummer comes before the first notice.
    #[serde(default)]
    pub erste_einstellung: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Gruendungscheckliste")]
pub struct Checkliste {
    /// Whether the Mandant is in Gründung.
    pub in_gruendung: bool,
    pub tage: Tage,
    pub schritte: Vec<Schritt>,
    /// How the month of the notification is counted.
    pub methode: String,
}

async fn schreiben(ctx: &mut Ctx, schluessel: &str, wert: Option<Value>) -> Result<(), Error> {
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(schluessel)
    .bind(wert)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub async fn checkliste(ctx: &mut Ctx) -> Result<Checkliste, Error> {
    let wert: Option<Option<Value>> =
        sqlx::query_scalar("select wert from pflicht_angabe where schluessel = 'gruendung' order by nr desc limit 1")
            .fetch_optional(ctx.db())
            .await?;
    let tage: Option<Tage> = wert.flatten().and_then(|v| serde_json::from_value(v).ok());
    let sp = ctx.sprache;
    let Some(tage) = tage else {
        return Ok(Checkliste {
            in_gruendung: false,
            tage: Tage::default(),
            schritte: vec![],
            methode: String::new(),
        });
    };
    let tag = [tage.beurkundung, tage.eintragung, tage.beginn]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(ctx.heute());
    let v: Option<Value> = sqlx::query_scalar(
        "select inhalt from regelwerk_version where art = 'verwaltung' and kennung = 'pflichten' and gueltig_ab <= $1
          order by gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    let w = Werte::aus(&v.ok_or_else(|| {
        validation(
            "no rule data of the founding are loaded for these days",
            "Für diese Tage sind keine Regeldaten der Gründung geladen.",
        )
    })?);
    let g = p::Gruendung {
        beurkundung: tage.beurkundung,
        eintragung: tage.eintragung,
        beginn: tage.beginn,
        personal: tage.erste_einstellung.is_some(),
    };
    // Past weekends only: never later than the day with the holidays.
    let mut schritte = p::checkliste(&w, &g, |d| fristen::verschieben(d, None).0);
    schritte.extend(p::betriebsnummer(tage.erste_einstellung));
    Ok(Checkliste {
        in_gruendung: true,
        tage,
        schritte,
        methode: sp
            .pick(
                "The month for the notification and the Fragebogen is counted from the earliest of the three days.",
                "Die Monatsfrist für Anzeige und Fragebogen ist ab dem frühesten der drei Tage gerechnet.",
            )
            .into(),
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "GruendungLeer")]
pub struct Leer {}

pub struct ChecklisteLesen;

impl Command for ChecklisteLesen {
    const NAME: &'static str = "gruendung.checkliste";
    const DESCRIPTION: &'static str = "The founding checklist of a Mandant in Gründung: each step with its day or last day from the three days (Beurkundung, Eintragung, Beginn der Tätigkeit), and how the month is counted.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Checkliste;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Checkliste, Error> {
        checkliste(ctx).await
    }
}

pub struct Beginnen;

impl Command for Beginnen {
    const NAME: &'static str = "gruendung.beginnen";
    const DESCRIPTION: &'static str = "Puts the Mandant in Gründung with the days known (Beurkundung, Eintragung, Beginn der Tätigkeit, first employment); called again it changes them.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Tage;
    type Output = Checkliste;
    async fn handle(t: Tage, ctx: &mut Ctx) -> Result<Checkliste, Error> {
        schreiben(ctx, "gruendung", Some(serde_json::to_value(&t).map_err(internal)?)).await?;
        checkliste(ctx).await
    }
}

pub struct Abschliessen;

impl Command for Abschliessen {
    const NAME: &'static str = "gruendung.abschliessen";
    const DESCRIPTION: &'static str = "Ends the Gründung of the Mandant: the checklist is done.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Leer;
    type Output = Checkliste;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Checkliste, Error> {
        schreiben(ctx, "gruendung", None).await?;
        checkliste(ctx).await
    }
}
