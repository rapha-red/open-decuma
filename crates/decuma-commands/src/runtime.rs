//! The agent-runtime port wired to the command layer (ADR 0051): the [`Toolbox`] of one Agent on
//! one Mandant over the [`Executor`], and the outbox consumer that hands a registered runtime the
//! Events of the Mandanten. Every call is the Agent's: admitted, decided and logged exactly like
//! one over REST or MCP. The open build registers no runtime.

use std::sync::Arc;

use decuma_core::{AccountId, Uuid};
use decuma_ports::runtime::{AgentRuntime, Outcome, Refusal, RuntimeEvent, ToolCall, Toolbox, Verdict};
use serde_json::{Value, json};

use crate::outbox::{Consumer, Event};
use crate::{Actor, BoxFuture, Call, Code, Error, Executor, Sprache, Target};

fn refusal(e: Error) -> Refusal {
    Refusal {
        code: e.code.as_str().into(),
        detail: e.detail(Sprache::En).into(),
        next_step: Some(e.next_step(Sprache::En).to_string()).filter(|s| !s.is_empty()),
    }
}

/// The tools of the Agent `agent` on `target`, acting for the Account `on_behalf_of`: its calls hold
/// that Account's rights on the Mandant ("Sieht Lohn" included) and are refused `not_found` where it
/// has no access. Without one, a team member's standard rights without "Sieht Lohn". With
/// `without_payroll`, the same rights minus "Sieht Lohn" (an unattended run all members see).
pub struct AgentToolbox {
    pub exec: Executor,
    pub agent: Uuid,
    pub on_behalf_of: Option<AccountId>,
    pub without_payroll: bool,
    pub target: Target,
}

impl AgentToolbox {
    fn call(&self, name: &str, payload: Value, rationale: Option<String>, key: Option<String>) -> Call {
        Call {
            actor: Actor::Agent {
                id: self.agent,
                on_behalf_of: self.on_behalf_of,
                without_payroll: self.without_payroll,
            },
            session: None,
            address: None,
            sprache: Sprache::En,
            target: self.target,
            name: name.into(),
            payload,
            idempotency_key: key,
            begruendung: rationale,
            origin: None,
        }
    }
}

impl Toolbox for AgentToolbox {
    fn tools(&self) -> BoxFuture<'_, Result<Vec<Value>, Refusal>> {
        Box::pin(async move {
            let v = self.exec.query(self.call("access.tools", json!({}), None, None)).await;
            v.map(|v| v.as_array().cloned().unwrap_or_default()).map_err(refusal)
        })
    }
    fn query<'a>(&'a self, name: &'a str, payload: Value) -> BoxFuture<'a, Result<Value, Refusal>> {
        Box::pin(async move {
            self.exec
                .query(self.call(name, payload, None, None))
                .await
                .map_err(refusal)
        })
    }
    fn check<'a>(&'a self, c: &'a ToolCall) -> BoxFuture<'a, Result<Verdict, Refusal>> {
        Box::pin(async move {
            let p = json!({
                "command": c.command, "payload": c.payload, "rationale": c.rationale,
                "idempotency_key": c.idempotency_key, "origin": c.origin,
            });
            let r = self
                .exec
                .query(self.call("command.check", p, None, None))
                .await
                .map_err(refusal)?;
            let why = || Refusal {
                code: r["code"].as_str().unwrap_or_default().into(),
                detail: r["detail"].as_str().unwrap_or_default().into(),
                next_step: r["next_step"].as_str().map(String::from),
            };
            Ok(match r["result"].as_str() {
                Some("ausfuehrbar") => Verdict::Executable,
                Some("braucht_menschen") => Verdict::NeedsHuman(why()),
                _ => Verdict::Refused(why()),
            })
        })
    }
    fn execute<'a>(&'a self, c: &'a ToolCall) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let call = Call {
                origin: c.origin.clone(),
                ..self.call(
                    &c.command,
                    c.payload.clone(),
                    Some(c.rationale.clone()),
                    c.idempotency_key.clone(),
                )
            };
            match self.exec.execute(call).await {
                Ok(output) => Outcome::Executed { output },
                Err(e) if e.code == Code::NeedsHuman => Outcome::NeedsHuman(refusal(e)),
                Err(e) => Outcome::Refused(refusal(e)),
            }
        })
    }
}

/// Hands every Event of a Mandant to a runtime, with the toolbox of its Agent there. Register it
/// with the outbox [`crate::outbox::Dispatcher`]; delivery is at least once.
pub struct RuntimeConsumer {
    pub name: &'static str,
    pub exec: Executor,
    pub runtime: Arc<dyn AgentRuntime>,
    pub agent: Uuid,
    /// The Account the Agent acts for on every Mandant ([`AgentToolbox`]).
    pub on_behalf_of: Option<AccountId>,
    /// The Agent acts without "Sieht Lohn" ([`AgentToolbox`]).
    pub without_payroll: bool,
}

impl Consumer for RuntimeConsumer {
    fn name(&self) -> &'static str {
        self.name
    }
    fn deliver<'a>(&'a self, event: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let Target::Mandant(m) = event.target else {
                return Ok(());
            };
            let e = RuntimeEvent {
                mandant_id: m.0.to_string(),
                id: event.id.to_string(),
                event_type: event.event_type.clone(),
                data: event.payload.clone(),
                at: event.at,
            };
            let tools = AgentToolbox {
                exec: self.exec.clone(),
                agent: self.agent,
                on_behalf_of: self.on_behalf_of,
                without_payroll: self.without_payroll,
                target: event.target,
            };
            // Only what the Agent may read: nothing of a Mandant it is not admitted to, and no Event
            // naming a payroll row without "Sieht Lohn" (as `event.poll` and webhooks).
            let actor = tools.call("", Value::Null, None, None).actor;
            let policy = &self.exec.policy;
            let mut tx = crate::begin(&self.exec.pool, event.target)
                .await
                .map_err(|e| e.to_string())?;
            match policy.admit(&mut tx, &actor, event.target).await {
                Err(e) if e.code == Code::NotFound => return Ok(()),
                Err(e) => return Err(e.to_string()),
                Ok(_) => {}
            }
            let sichtbar = policy
                .event_visible(&mut tx, &actor, event.target, &event.payload)
                .await
                .map_err(|e| e.to_string())?;
            drop(tx);
            if !sichtbar {
                return Ok(());
            }
            self.runtime.on_event(&e, &tools).await
        })
    }
}
