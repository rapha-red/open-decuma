//! Pausing and resuming everything that fires by itself, in one step each: the Regeln, the
//! series of recurring Rechnungen, the Fixkosten series and the automatic Mahnwesen. A pause
//! carries a reason, deletes and changes nothing, and is one notice; the resume switches on exactly
//! what that reason paused, so what a person paused before stays paused. What fell due meanwhile
//! is listed, never caught up. The hosted product calls the pause at the end of the grace period
//! after a downgrade and gates the resume; this layer knows only the reason.

use chrono::{DateTime, Utc};
use decuma_buchhaltung::automatik::{Ausgelassen, Posten, grund_pruefen};
use decuma_buchhaltung::{fixkosten, mahnung, serie};
use decuma_commands::{Command, Ctx, Error, Kind};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GrundPayload {
    /// Why: a short key such as `downgrade`.
    #[serde(rename = "reason")]
    pub grund: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AutomatikListePayload")]
#[serde(deny_unknown_fields)]
pub struct ListePayload {
    /// Only what this reason paused; all reasons when left out.
    #[serde(default)]
    #[serde(rename = "reason")]
    pub grund: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Pausiert {
    #[serde(rename = "reason")]
    pub grund: String,
    pub posten: Vec<Posten>,
}

/// The active Regeln, paused with the reason.
async fn regeln_pausieren(ctx: &mut Ctx, grund: &str) -> Result<Vec<Posten>, Error> {
    let rows: Vec<(decuma_core::Uuid, String)> = sqlx::query_as(
        "update regel set aktiv = false, pausiert_durch = $1, pausiert_durch_am = $2, geaendert_am = $2
         where aktiv returning id, name",
    )
    .bind(grund)
    .bind(ctx.now)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name)| Posten {
            art: "regel".into(),
            id: Some(id),
            name,
            ausgelassen: vec![],
        })
        .collect())
}

/// The Regeln paused with the reason; what would have run: the events of their trigger since the
/// pause (the condition is not evaluated: the Regel may have skipped some).
async fn regeln_pausierte(ctx: &mut Ctx, grund: Option<&str>) -> Result<Vec<Posten>, Error> {
    let rows: Vec<(decuma_core::Uuid, String, String, DateTime<Utc>)> = sqlx::query_as(
        "select id, name, ausloeser, pausiert_durch_am from regel
         where pausiert_durch is not null and ($1::text is null or pausiert_durch = $1) order by erstellt_am",
    )
    .bind(grund)
    .fetch_all(ctx.db())
    .await?;
    let tz = ctx.zeitzone();
    let mut out = vec![];
    for (id, name, ausloeser, seit) in rows {
        let ereignisse: Vec<(decuma_core::Uuid, DateTime<Utc>)> =
            sqlx::query_as("select id, at from event where type = $1 and at >= $2 order by seq")
                .bind(&ausloeser)
                .bind(seit)
                .fetch_all(ctx.db())
                .await?;
        out.push(Posten {
            art: "regel".into(),
            id: Some(id),
            name,
            ausgelassen: ereignisse
                .into_iter()
                .map(|(e, at)| Ausgelassen {
                    datum: tz.tag(at),
                    bezug: Some(e),
                })
                .collect(),
        });
    }
    Ok(out)
}

async fn pausierte(ctx: &mut Ctx, grund: Option<&str>) -> Result<Vec<Posten>, Error> {
    let mut p = regeln_pausierte(ctx, grund).await?;
    p.extend(serie::pausierte(ctx, grund).await?);
    p.extend(fixkosten::pausierte(ctx, grund).await?);
    p.extend(mahnung::pausierte(ctx, grund).await?);
    Ok(p)
}

pub struct Pausieren;

impl Command for Pausieren {
    const NAME: &'static str = "automation.pause";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Pause everything that fires by itself in one step, with a reason: the Regeln, the series of recurring Rechnungen, the recurring expenses and the automatic Mahnwesen. Nothing is deleted or changed; what a person paused before is left alone. One notice lists what was paused.";
    type Payload = GrundPayload;
    type Output = Pausiert;
    async fn handle(p: GrundPayload, ctx: &mut Ctx) -> Result<Pausiert, Error> {
        grund_pruefen(&p.grund)?;
        let mut posten = regeln_pausieren(ctx, &p.grund).await?;
        posten.extend(serie::pausieren_alle(ctx, &p.grund).await?);
        posten.extend(fixkosten::pausieren_alle(ctx, &p.grund).await?);
        posten.extend(mahnung::pausieren_alle(ctx, &p.grund).await?);
        if !posten.is_empty() {
            let namen = |art: &str| -> Vec<&str> {
                posten
                    .iter()
                    .filter(|x| x.art == art)
                    .map(|x| x.name.as_str())
                    .collect()
            };
            ctx.emit(
                "automation.paused",
                json!({ "grund": p.grund, "regeln": namen("regel"), "serien": namen("serie"),
                    "fixkosten": namen("fixkosten"), "mahnwesen": !namen("mahnwesen").is_empty() }),
            );
        }
        Ok(Pausiert { grund: p.grund, posten })
    }
}

pub struct Fortsetzen;

impl Command for Fortsetzen {
    const NAME: &'static str = "automation.resume";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Switch on again exactly what a reason paused (automation.pause), in one step; what a person paused stays paused. Without the right \"Sieht Lohn\" the payroll Regeln stay paused (warning payroll_rules_stay_paused). What fell due meanwhile is listed in the result and not caught up: everything runs from today on.";
    type Payload = GrundPayload;
    type Output = Pausiert;
    async fn handle(p: GrundPayload, ctx: &mut Ctx) -> Result<Pausiert, Error> {
        grund_pruefen(&p.grund)?;
        // The hook of an installation that limits functions (a downgrade gate): it may refuse.
        if let Ok(h) = ctx.services.get::<FortsetzenPruefen>() {
            (h.0)(ctx, &p.grund).await?;
        }
        // A key switches on only Regeln whose action is within its classes, as rule.activate.
        let ids: Vec<decuma_core::Uuid> = sqlx::query_scalar("select id from regel where pausiert_durch = $1")
            .bind(&p.grund)
            .fetch_all(ctx.db())
            .await?;
        let registry = ctx.registry.clone();
        // A payroll Regel only with "Sieht Lohn", as rule.activate: it stays paused.
        let mut bleiben = vec![];
        for id in ids {
            let r = crate::regel::lesen(ctx, id).await?;
            if crate::regel::lohn_verwehrt(ctx, &r.regel).await? {
                bleiben.push(id);
                continue;
            }
            crate::schluessel_klasse(ctx, r.regel.klasse(&registry)).await?;
        }
        if !bleiben.is_empty() {
            let n = bleiben.len();
            ctx.warn(
                "payroll_rules_stay_paused",
                &format!("{n} Regeln for payroll stay paused: switching them on needs the right \"Sees payroll\"."),
                &if n == 1 {
                    "Eine Regel für den Lohn bleibt pausiert: Sie einzuschalten braucht das Recht „Sieht Lohn“."
                        .to_string()
                } else {
                    format!(
                        "{n} Regeln für den Lohn bleiben pausiert: Sie einzuschalten braucht das Recht „Sieht Lohn“."
                    )
                },
            );
        }
        let mut posten = pausierte(ctx, Some(&p.grund)).await?;
        posten.retain(|x| x.art != "regel" || x.id.is_none_or(|id| !bleiben.contains(&id)));
        sqlx::query(
            "update regel set aktiv = true, pausiert_durch = null, pausiert_durch_am = null, geaendert_am = $2
             where pausiert_durch = $1 and id <> all($3)",
        )
        .bind(&p.grund)
        .bind(ctx.now)
        .bind(&bleiben)
        .execute(ctx.db())
        .await?;
        serie::fortsetzen_alle(ctx, &p.grund).await?;
        fixkosten::fortsetzen_alle(ctx, &p.grund).await?;
        mahnung::fortsetzen_alle(ctx, &p.grund).await?;
        Ok(Pausiert { grund: p.grund, posten })
    }
}

/// A service an installation may register (ADR 0052): run before automation.resume switches on
/// what a reason paused, with that reason; an error refuses the resume.
pub struct FortsetzenPruefen(pub for<'a> fn(&'a mut Ctx, &'a str) -> decuma_commands::BoxFuture<'a, Result<(), Error>>);

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "automation.list";
    const DESCRIPTION: &'static str =
        "What is paused by a reason, with what would have run since (listed, not caught up).";
    const KIND: Kind = Kind::Query;
    type Payload = ListePayload;
    type Output = Vec<Posten>;
    async fn handle(p: ListePayload, ctx: &mut Ctx) -> Result<Vec<Posten>, Error> {
        pausierte(ctx, p.grund.as_deref()).await
    }
}
