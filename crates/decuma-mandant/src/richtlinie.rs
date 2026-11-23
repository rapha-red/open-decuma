//! The Freigaberichtlinie as data, and the policy of execution step 1 (who may act on a target)
//! and step 4 (allow or ask).
//!
//! Fixed in code, not in data: a human Inhaber is always allowed; a Command marked "human
//! Inhaber only" ignores the policy (checked by the executor); the Agent is always asked for
//! money and external communication; an API-Schlüssel never acts outside its Freigabeklassen.

use decuma_commands::{
    Access, Actor, BoxFuture, Code, Command, Ctx, Decision, Entry, Error, Freigabeklasse, Kind, Policy, Target,
};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;

use crate::schluessel::klasse_str;

pub struct Richtlinie;

async fn key_klassen(db: &mut PgConnection, id: Uuid) -> Result<Option<Vec<String>>, Error> {
    Ok(
        sqlx::query_scalar("select freigabeklassen from api_schluessel where id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?,
    )
}

fn not_found() -> Error {
    Error::new(Code::NotFound, "no such Mandant or Account")
}

impl Policy for Richtlinie {
    fn admit<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<Access, Error>> {
        Box::pin(async move {
            match (actor, target) {
                (Actor::Human { account_id }, Target::Mandant(m)) => {
                    let inhaber: Option<Option<Uuid>> =
                        sqlx::query_scalar("select inhaber_account_id from mandant where mandant_id = $1")
                            .bind(m.0)
                            .fetch_optional(db)
                            .await?;
                    if inhaber.flatten() == Some(account_id.0) {
                        Ok(Access::Inhaber)
                    } else {
                        Err(not_found())
                    }
                }
                (Actor::Human { account_id }, Target::Account(a)) if *account_id == a => Ok(Access::Inhaber),
                (Actor::ApiSchluessel { id }, Target::Mandant(_)) => {
                    // The row is visible only under the key's own Mandant.
                    if key_klassen(db, *id).await?.is_some() {
                        Ok(Access::Other)
                    } else {
                        Err(not_found())
                    }
                }
                (Actor::Regel { .. } | Actor::Agent { .. }, Target::Mandant(_)) => Ok(Access::Other),
                (Actor::System { .. }, _) => Ok(Access::Other),
                (Actor::Anonymous, Target::Account(_) | Target::Installation) => Ok(Access::Other),
                (_, Target::Installation) => Ok(Access::Other),
                _ => Err(not_found()),
            }
        })
    }

    fn decide<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        _target: Target,
        entry: &'a Entry,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        Box::pin(async move {
            let (kind, id) = match actor {
                // The installation's own jobs and verified provider webhooks; "human Inhaber only"
                // still refuses them (checked by the executor before the policy).
                Actor::Human { .. } | Actor::System { .. } => return Ok(Decision::Allow),
                Actor::Anonymous => {
                    return Ok(if entry.public {
                        Decision::Allow
                    } else {
                        Decision::AskHuman
                    });
                }
                Actor::ApiSchluessel { id } => ("api_schluessel", *id),
                Actor::Regel { id } => ("regel", *id),
                Actor::Agent { id } => ("agent", *id),
            };
            let Some(klasse) = entry.freigabeklasse else {
                // Administration (master data and the like): within an API-Schlüssel's Mandant;
                // a Regel or the Agent asks.
                return Ok(if kind == "api_schluessel" {
                    Decision::Allow
                } else {
                    Decision::AskHuman
                });
            };
            if kind == "api_schluessel" {
                let klassen = key_klassen(db, id).await?.unwrap_or_default();
                if !klassen.iter().any(|k| k == klasse_str(klasse)) {
                    return Err(Error::new(
                        Code::NotAllowed,
                        "outside the Freigabeklassen of this API-Schlüssel",
                    ));
                }
            }
            if kind == "agent" && matches!(klasse, Freigabeklasse::Money | Freigabeklasse::ExternalCommunication) {
                return Ok(Decision::AskHuman);
            }
            let row: Option<String> = sqlx::query_scalar(
                "select entscheidung from freigaberichtlinie
                 where freigabeklasse = $3 and ((actor_id = $2) or (actor_id is null and actor_kind = $1))
                 order by actor_id nulls last limit 1",
            )
            .bind(kind)
            .bind(id)
            .bind(klasse_str(klasse))
            .fetch_optional(db)
            .await?;
            Ok(if row.as_deref() == Some("allow") {
                Decision::Allow
            } else {
                Decision::AskHuman
            })
        })
    }

    fn visible<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        _: Target,
        entry: &'a Entry,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            if entry.human_inhaber_only && !matches!(actor, Actor::Human { .. }) {
                return false;
            }
            match (actor, entry.freigabeklasse) {
                (Actor::ApiSchluessel { id }, Some(k)) if entry.kind == Kind::Command => key_klassen(db, *id)
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|ks| ks.iter().any(|x| x == klasse_str(k))),
                _ => true,
            }
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Regel {
    /// api_schluessel, regel or agent; a human Inhaber is always allowed.
    pub actor_kind: String,
    /// A specific Actor of that kind; none means every Actor of the kind.
    #[serde(default)]
    pub actor_id: Option<Uuid>,
    pub freigabeklasse: Freigabeklasse,
    /// allow or ask.
    pub entscheidung: String,
    /// Conditions come with the Regel engine; until then only unconditional rows.
    #[serde(default)]
    pub bedingung: Option<serde_json::Value>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Leer {}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "freigaberichtlinie.lesen";
    const DESCRIPTION: &'static str = "Read the Freigaberichtlinie of the Mandant: which Actor may do what alone.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Regel>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Regel>, Error> {
        let rows: Vec<(String, Option<Uuid>, String, String)> = sqlx::query_as(
            "select actor_kind, actor_id, freigabeklasse, entscheidung from freigaberichtlinie
             order by actor_kind, actor_id nulls first, freigabeklasse",
        )
        .fetch_all(ctx.db())
        .await?;
        rows.into_iter()
            .map(|(actor_kind, actor_id, k, entscheidung)| {
                Ok(Regel {
                    actor_kind,
                    actor_id,
                    freigabeklasse: serde_json::from_value(serde_json::Value::String(k)).map_err(crate::internal)?,
                    entscheidung,
                    bedingung: None,
                })
            })
            .collect()
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetzenPayload {
    /// The complete new policy; it replaces the rows.
    pub regeln: Vec<Regel>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gesetzt {
    pub regeln: usize,
}

pub struct Setzen;

impl Command for Setzen {
    const NAME: &'static str = "freigaberichtlinie.setzen";
    const DESCRIPTION: &'static str = "Replace the Freigaberichtlinie of the Mandant (Inhaber only).";
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = SetzenPayload;
    type Output = Gesetzt;
    async fn handle(p: SetzenPayload, ctx: &mut Ctx) -> Result<Gesetzt, Error> {
        for r in &p.regeln {
            if r.bedingung.is_some() {
                return Err(Error::new(
                    Code::Validation,
                    "conditions come with the Regel engine; only unconditional rows",
                ));
            }
            if !["api_schluessel", "regel", "agent"].contains(&r.actor_kind.as_str()) {
                return Err(Error::new(
                    Code::Validation,
                    "actor_kind is api_schluessel, regel or agent",
                ));
            }
            if !["allow", "ask"].contains(&r.entscheidung.as_str()) {
                return Err(Error::new(Code::Validation, "entscheidung is allow or ask"));
            }
        }
        let mandant = ctx.target.id();
        sqlx::query("delete from freigaberichtlinie").execute(ctx.db()).await?;
        for r in &p.regeln {
            sqlx::query(
                "insert into freigaberichtlinie (mandant_id, id, actor_kind, actor_id, freigabeklasse, entscheidung)
                 values ($1, $2, $3, $4, $5, $6)",
            )
            .bind(mandant)
            .bind(Uuid::new_v4())
            .bind(&r.actor_kind)
            .bind(r.actor_id)
            .bind(klasse_str(r.freigabeklasse))
            .bind(&r.entscheidung)
            .execute(ctx.db())
            .await
            .map_err(|e| Error::new(Code::Validation, format!("duplicate or invalid row: {e}")))?;
        }
        Ok(Gesetzt { regeln: p.regeln.len() })
    }
}
