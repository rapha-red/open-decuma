//! The agent-runtime port (ADR 0051): how a runtime built outside this repository drives an
//! installation in process. The installation hands the runtime the Events of a Mandant; the runtime
//! acts only through a [`Toolbox`] bound to its Agent on that Mandant: the tool catalogue
//! (`access.tools`), queries, the dry run (`command.check`) and Commands, each under the
//! Freigaberichtlinie and with a Begründung (ADR 0044). No runtime, model or instruction ships
//! here; the open build registers none (docs/ports.md).

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::BoxFuture;

/// One Event of a Mandant: the body a webhook receives, with the Mandant it belongs to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RuntimeEvent {
    pub mandant_id: String,
    pub id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub data: Value,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// A Command the runtime issues. `rationale` is the Begründung stored in the Verlauf; a Command
/// without one is refused.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub command: String,
    pub payload: Value,
    pub rationale: String,
    /// For a Command that takes one: a repeated key returns the first result.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

/// A refusal as the command layer gives it: its code, detail and next step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Refusal {
    pub code: String,
    pub detail: String,
    #[serde(default)]
    pub next_step: Option<String>,
}

/// What the dry run says of a call (`command.check`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Verdict {
    /// It would execute now, for the Agent, without anyone's confirmation.
    Executable,
    /// A person must confirm or give it.
    NeedsHuman(Refusal),
    Refused(Refusal),
}

/// What executing a call came to. `NeedsHuman`: nothing changed; where the Command allows, a
/// confirmation is queued for a person (its id is in the next step).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    Executed { output: Value },
    NeedsHuman(Refusal),
    Refused(Refusal),
}

/// What the installation offers a runtime, bound to one Agent and one Mandant.
pub trait Toolbox: Send + Sync {
    /// The Commands and queries the Agent can use, as `access.tools` lists them.
    fn tools(&self) -> BoxFuture<'_, Result<Vec<Value>, Refusal>>;
    fn query<'a>(&'a self, name: &'a str, payload: Value) -> BoxFuture<'a, Result<Value, Refusal>>;
    /// The dry run: nothing changes, nothing is logged.
    fn check<'a>(&'a self, call: &'a ToolCall) -> BoxFuture<'a, Result<Verdict, Refusal>>;
    fn execute<'a>(&'a self, call: &'a ToolCall) -> BoxFuture<'a, Outcome>;
}

/// The agent-runtime port. Called at least once per Event of a Mandant the runtime serves, in
/// order; `Err` delivers the Event again later. The runtime sees the Events its own Commands cause.
pub trait AgentRuntime: Send + Sync {
    fn on_event<'a>(&'a self, event: &'a RuntimeEvent, tools: &'a dyn Toolbox) -> BoxFuture<'a, Result<(), String>>;
}

/// The fake of the tests: on an Event of a type set with `on`, dry-runs and then executes each
/// call set for it, and keeps `(command, verdict, outcome)` of every call.
#[derive(Default)]
pub struct AgentRuntimeFake {
    calls: Mutex<HashMap<String, Vec<ToolCall>>>,
    done: Mutex<Vec<(String, Verdict, Outcome)>>,
}

impl AgentRuntimeFake {
    pub fn on(&self, event_type: &str, calls: Vec<ToolCall>) {
        self.calls.lock().expect("fake lock").insert(event_type.into(), calls);
    }
    pub fn done(&self) -> Vec<(String, Verdict, Outcome)> {
        self.done.lock().expect("fake lock").clone()
    }
}

impl AgentRuntime for AgentRuntimeFake {
    fn on_event<'a>(&'a self, event: &'a RuntimeEvent, tools: &'a dyn Toolbox) -> BoxFuture<'a, Result<(), String>> {
        let calls = self
            .calls
            .lock()
            .expect("fake lock")
            .get(&event.event_type)
            .cloned()
            .unwrap_or_default();
        Box::pin(async move {
            for c in calls {
                let verdict = tools.check(&c).await.map_err(|r| r.detail)?;
                let outcome = tools.execute(&c).await;
                self.done.lock().expect("fake lock").push((c.command, verdict, outcome));
            }
            Ok(())
        })
    }
}
