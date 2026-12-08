//! Queries the generated surfaces ask the instance: its feature flags, and which Commands and
//! queries a caller may use.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::area::Area;
use crate::chain::Leer;
use crate::{Call, Code, Command, Ctx, Entry, Error, Freigabeklasse, Kind, Scope, inline_schema};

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

/// Query: the feature flags as they apply to the signed-in caller. Here the installation's; a
/// build whose flags depend on the caller replaces this entry. The app reads it after sign-in.
pub struct AccessFlags;

impl Command for AccessFlags {
    const NAME: &'static str = "access.flags";
    const DESCRIPTION: &'static str = "List the feature flags as they apply to you, and whether each is on.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = Vec<FlagState>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<FlagState>, Error> {
        Flags::handle(Leer {}, ctx).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AccessCommandsPayload")]
#[serde(deny_unknown_fields)]
pub struct BefehlePayload {
    /// Exactly these areas (core only when named).
    #[serde(default)]
    pub areas: Vec<Area>,
}

/// Query: the names of the Commands and queries the caller can use on this Mandant.
pub struct Befehle;

impl Command for Befehle {
    const NAME: &'static str = "access.commands";
    const DESCRIPTION: &'static str =
        "List the Commands and queries you can use on this Mandant (MCP tools follow it).";
    const KIND: Kind = Kind::Query;
    type Payload = BefehlePayload;
    type Output = Vec<String>;
    async fn handle(p: BefehlePayload, ctx: &mut Ctx) -> Result<Vec<String>, Error> {
        let names = sichtbar(ctx).await.into_iter();
        Ok(names
            .filter(|n| p.areas.is_empty() || p.areas.contains(&Area::of(n)))
            .map(String::from)
            .collect())
    }
}

/// The Commands and queries the caller can use on this Mandant: what `access.commands` names.
async fn sichtbar(ctx: &mut Ctx) -> Vec<&'static str> {
    let registry = ctx.registry.clone();
    let policy = ctx.policy.clone();
    let (actor, target) = (ctx.actor.clone(), ctx.target);
    // An API-Schlüssel also reaches the few Account queries opened to it (the Kanzlei view); every
    // caller reaches the installation's reference queries (Kategorien, Steuerschlüssel, Event types).
    let schluessel = matches!(actor, crate::Actor::ApiSchluessel { .. });
    let entries = registry
        .iter()
        .filter(|e| {
            e.scope == Scope::Mandant
                || (e.scope == Scope::Installation && e.kind == Kind::Query)
                || (schluessel && crate::KONTO_MIT_SCHLUESSEL.contains(&e.name))
        })
        .collect();
    let mut names = policy.visible(ctx.db(), &actor, target, entries).await;
    // Hidden entries only for the callers the installation's hook admits.
    if let Ok(h) = ctx.services.get::<crate::HiddenEntries>()
        && names.iter().any(|n| h.0.hides(n))
        && !h.0.admits(&ctx.pool, &actor).await
    {
        names.retain(|n| !h.0.hides(n));
    }
    names
}

/// One tool of the catalogue: a Command or query with its schemas and marks.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Werkzeug {
    pub name: String,
    #[serde(rename = "kind")]
    pub art: Kind,
    #[serde(rename = "description")]
    pub beschreibung: String,
    /// Its area: a part of the tools a client may load alone (`/mcp?areas=`); no right.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// The row of the Freigaberichtlinie that decides a Command; none for queries and
    /// administration.
    #[serde(rename = "approval_class")]
    pub freigabeklasse: Option<Freigabeklasse>,
    /// Only a human (the Inhaber, for a Freigabe an allowed team member) may execute it.
    #[serde(rename = "human_only")]
    pub nur_mensch: bool,
    /// Accepts an idempotency key.
    pub idempotent: bool,
    /// A Begründung is required when an Agent issues it (every Command).
    #[serde(rename = "rationale_required")]
    pub begruendung_pflicht: bool,
    pub payload_schema: Value,
    pub output_schema: Value,
}

impl Werkzeug {
    pub fn aus(e: &Entry) -> Self {
        Werkzeug {
            name: e.name.into(),
            art: e.kind,
            beschreibung: e.description.into(),
            area: Some(Area::of(e.name).name().into()),
            freigabeklasse: e.freigabeklasse,
            nur_mensch: e.human_inhaber_only || e.run_by == crate::RunBy::Person,
            idempotent: e.idempotent,
            begruendung_pflicht: e.kind == Kind::Command,
            payload_schema: inline_schema(e.payload_schema),
            output_schema: inline_schema(e.output_schema),
        }
    }
}

/// Query: the tool catalogue for agents, generated from the registry.
pub struct Werkzeuge;

impl Command for Werkzeuge {
    const NAME: &'static str = "access.tools";
    const DESCRIPTION: &'static str = "List the Commands and queries you can use on this Mandant as tools: payload and output schema, Freigabeklasse and marks. Check a concrete call with command.check.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Werkzeug>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Werkzeug>, Error> {
        let names = sichtbar(ctx).await;
        Ok(names
            .into_iter()
            .filter_map(|n| ctx.registry.get(n))
            .map(Werkzeug::aus)
            .collect())
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BefehlPruefenPayload")]
#[serde(deny_unknown_fields)]
pub struct CheckPayload {
    /// The Command, for example `buchung.record`.
    #[serde(rename = "command")]
    pub befehl: String,
    pub payload: Value,
    #[serde(default)]
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
    /// The origin the Command would be executed with: checked as executing checks it, and the
    /// Freigaberichtlinie decides with it as it would then.
    #[serde(default)]
    pub origin: Option<crate::Origin>,
    /// The idempotency key the call would carry: a replay is checked as one.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BefehlPruefenErgebnis")]
#[serde(rename_all = "snake_case")]
pub enum Ergebnis {
    /// You may execute it now without anyone's confirmation; with `handler_ran` it would succeed.
    Ausfuehrbar,
    /// A human must confirm or give it; executing it would answer `needs_human`.
    BrauchtMenschen,
    /// It would be refused; `code`, `detail` and `next_step` say why and what to do.
    Abgelehnt,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BefehlPruefung")]
pub struct Pruefung {
    #[serde(rename = "result")]
    pub ergebnis: Ergebnis,
    #[serde(rename = "approval_class")]
    pub freigabeklasse: Option<Freigabeklasse>,
    pub code: Option<String>,
    pub detail: Option<String>,
    pub next_step: Option<String>,
    /// Whether the Command itself ran (its dry run, rolled back): false in command.check, which
    /// checks permission only.
    pub handler_ran: bool,
    /// Only in the dry run of a Command (`dry_run: true`): what its handler returned, with its
    /// `warnings`, in a transaction rolled back after it; absent when it was refused or needs a
    /// person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
}

/// Query: the dry run of a Command. Runs the same checks as executing it (payload, the mark
/// "human Inhaber only", second factor, Freigaberichtlinie, the Agent's Begründung) without its
/// handler: nothing changes, nothing is logged, no confirmation is queued. The handler's own
/// refusals (a closed period, a missing Beleg) show in the dry run of the Command itself
/// (`dry_run: true`, [`crate::Executor::dry_run`]), which runs these checks first.
pub struct CommandCheck;

impl Command for CommandCheck {
    const NAME: &'static str = "command.check";
    const DESCRIPTION: &'static str = "May I run this Command? Checks, without executing it, whether a Command with this payload would execute for you now, needs a human, or is refused: your rights, the Freigaberichtlinie and the form of the payload. It does not run the Command's own checks (handler_ran: false: a closed period, a missing Beleg, a wrong amount): for these send the Command itself with dry_run: true.";
    const KIND: Kind = Kind::Query;
    type Payload = CheckPayload;
    type Output = Pruefung;
    async fn handle(p: CheckPayload, ctx: &mut Ctx) -> Result<Pruefung, Error> {
        if let Some(o) = &p.origin {
            crate::check_origin(o)?;
        }
        let sichtbar = sichtbar(ctx).await;
        let registry = ctx.registry.clone();
        // A hidden Command the hook does not admit this caller to answers as an unknown name.
        let versteckt = ctx.hides(&p.befehl).await;
        // A Command the caller cannot use is checked like executing it, so the dry run answers with
        // the same refusal (ADR 0047); only one that does not exist here is unknown.
        let entry = registry
            .get(&p.befehl)
            .filter(|e| e.name != crate::batch::NAME)
            .filter(|e| e.kind == Kind::Command && e.scope == ctx.target.scope() && !versteckt)
            .ok_or_else(|| {
                // Its items are decided one by one: no one verdict holds for all.
                if p.befehl == crate::batch::NAME {
                    return crate::validation(
                        "a batch has no verdict of its own",
                        "Eine Sammelausführung hat kein eigenes Ergebnis der Prüfung.",
                    )
                    .next("Send command.batch with dry_run: it answers per item.")
                    .next_de("Sende command.batch mit dry_run: das antwortet je Eintrag.");
                }
                Error::new(Code::UnknownCommand, format!("unknown command: {}", p.befehl))
                    .de(format!("Unbekannter Befehl: {}", p.befehl))
                    .next("List your tools with access.tools.")
                    .next_de("Deine Werkzeuge listet access.tools.")
            });
        let policy = ctx.policy.clone();
        let (actor, target, pool) = (ctx.actor.clone(), ctx.target, ctx.pool.clone());
        let res = match entry {
            Err(e) => Err(e),
            Ok(entry) => match policy.admit(ctx.db(), &actor, target).await {
                Err(e) => Err(e),
                Ok(access) => {
                    let call = Call {
                        actor,
                        session: ctx.session,
                        address: None,
                        sprache: ctx.sprache,
                        target,
                        name: p.befehl.clone(),
                        payload: p.payload,
                        idempotency_key: p.idempotency_key,
                        begruendung: p.begruendung,
                        origin: p.origin,
                    };
                    // The origin's name as executing checks it.
                    let reserviert = match &call.origin {
                        Some(o) => crate::origin_reserviert(ctx.db(), target, o).await,
                        None => Ok(()),
                    };
                    let geprueft = match reserviert {
                        Ok(()) => {
                            let now = ctx.now;
                            crate::pruefen(
                                policy.as_ref(),
                                &pool,
                                &ctx.services.clone(),
                                ctx.db(),
                                access,
                                &call,
                                entry,
                                now,
                            )
                            .await
                        }
                        Err(e) => Err(e),
                    };
                    match geprueft.and_then(|d| match d {
                        crate::Geprueft::Fragen => Err(crate::needs_confirmation(entry, &call.payload)),
                        crate::Geprueft::Frei | crate::Geprueft::Wiederholung(_) => Ok(()),
                    }) {
                        Ok(()) if !sichtbar.contains(&entry.name) => Err(Error::new(
                            Code::NotAllowed,
                            format!("{} is not one of your tools", entry.name),
                        )
                        .de(format!("{} kannst du hier nicht ausführen.", entry.name))
                        .next("List your tools with access.tools.")
                        .next_de("Deine Werkzeuge listet access.tools.")),
                        r => r,
                    }
                }
            },
        };
        let freigabeklasse = registry
            .get(&p.befehl)
            .filter(|_| !versteckt)
            .and_then(|e| e.freigabeklasse);
        let sprache = ctx.sprache;
        Ok(match res {
            Ok(()) => Pruefung {
                ergebnis: Ergebnis::Ausfuehrbar,
                freigabeklasse,
                code: None,
                detail: None,
                next_step: None,
                handler_ran: false,
                output: None,
            },
            Err(e) => Pruefung {
                ergebnis: if e.code == Code::NeedsHuman {
                    Ergebnis::BrauchtMenschen
                } else {
                    Ergebnis::Abgelehnt
                },
                freigabeklasse,
                code: Some(e.code.as_str().into()),
                detail: Some(e.detail(sprache).into()),
                next_step: Some(e.next_step(sprache).into()).filter(|s: &String| !s.is_empty()),
                handler_ran: false,
                output: None,
            },
        })
    }
}
