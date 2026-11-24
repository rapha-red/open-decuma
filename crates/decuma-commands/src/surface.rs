//! Queries the generated surfaces ask the instance: its feature flags, and which Commands and
//! queries a caller may use.

use serde::Serialize;

use crate::chain::Leer;
use crate::{Command, Ctx, Error, Kind, Scope};

#[derive(Serialize, schemars::JsonSchema)]
pub struct FlagState {
    pub name: String,
    pub description: String,
    pub on: bool,
}

/// Query: the feature flags of the installation.
pub struct Flags;

impl Command for Flags {
    const NAME: &'static str = "installation.flags";
    const DESCRIPTION: &'static str = "List the feature flags of this installation and whether each is on.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = Leer;
    type Output = Vec<FlagState>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<FlagState>, Error> {
        Ok(ctx
            .registry
            .flags()
            .iter()
            .map(|(f, on)| FlagState {
                name: f.name.into(),
                description: f.description.into(),
                on: *on,
            })
            .collect())
    }
}

/// Query: the names of the Commands and queries the caller can use on this Mandant.
pub struct Befehle;

impl Command for Befehle {
    const NAME: &'static str = "zugang.befehle";
    const DESCRIPTION: &'static str =
        "List the Commands and queries you can use on this Mandant (MCP tools follow it).";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<String>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<String>, Error> {
        let registry = ctx.registry.clone();
        let policy = ctx.policy.clone();
        let (actor, target) = (ctx.actor.clone(), ctx.target);
        let mut names = Vec::new();
        // An API-Schlüssel also reaches the few Account queries opened to it (the Kanzlei view).
        let schluessel = matches!(actor, crate::Actor::ApiSchluessel { .. });
        for e in registry
            .iter()
            .filter(|e| e.scope == Scope::Mandant || (schluessel && crate::KONTO_MIT_SCHLUESSEL.contains(&e.name)))
        {
            if policy.visible(ctx.db(), &actor, target, e).await {
                names.push(e.name.to_string());
            }
        }
        Ok(names)
    }
}
