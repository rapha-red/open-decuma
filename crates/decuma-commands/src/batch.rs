//! A batch of one Command (ADR 0056): every item runs as a Command of its own, with its Actor,
//! rationale, idempotency key, log entry, policy decision, limit and transaction. What a batch may
//! hold is closed: a Command opts in with [`crate::Command::BATCH`] and a check of the item
//! ([`crate::Command::batch_check`]); everything else is refused.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Mutex;

use crate::{
    Actor, Call, Code, Command, Ctx, Error, Executor, Freigabeklasse, Kind, Uuid, Warnung, internal, validation,
};

pub const NAME: &str = "command.batch";
pub const MAX_ITEMS: usize = 100;
/// Of the items as JSON; the body limit of the surfaces is larger.
pub const MAX_BYTES: usize = 256 * 1024;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BatchItem")]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub payload: Value,
    /// `seen` of the list the item was chosen from (`inbox.list`, `question.groups`): the item runs
    /// only while that still holds. Required of a person for `buchung.record` and `question.answer`.
    #[serde(default)]
    pub seen: Option<String>,
    /// Stored with this item's log entry; an Agent gives one per item. Without it the rationale of
    /// the call counts (a person's or an API-Schlüssel's).
    #[serde(default)]
    pub rationale: Option<String>,
    /// Without it the key of the call counts, with the item's position.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BatchPayload")]
#[serde(deny_unknown_fields)]
pub struct Payload {
    /// One Command for all items.
    pub command: String,
    /// 1 to 100 items, at most 256 KiB together.
    pub items: Vec<Item>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, schemars::JsonSchema)]
#[schemars(rename = "BatchStatus")]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Done,
    /// The Freigaberichtlinie asks a person; nothing ran (a confirmation may wait, see next_step).
    NeedsHuman,
    Refused,
    /// The batch stopped at a fault of the installation before this item; send it again.
    NotRun,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BatchResult")]
pub struct Outcome {
    /// Of the item in the batch, from 0.
    pub position: usize,
    pub status: Status,
    /// The batch its log entry names: this one, or of an item run before (a repeated key) the one it
    /// ran in; absent when it ran in none or did not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<Uuid>,
    /// Run before under its idempotency key: its first result, nothing ran now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replayed: bool,
    /// Of the result: its ids and state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_command: Option<String>,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BatchWarning")]
pub struct SharedWarning {
    pub code: String,
    pub text: String,
    /// The items it holds for.
    pub positions: Vec<usize>,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BatchOutput")]
pub struct Output {
    /// In the history of every item that ran now (`history.list`, filter batch_id); `results` names
    /// the batch of each item.
    pub batch_id: Uuid,
    pub done: usize,
    pub not_done: usize,
    /// One per item, in order.
    pub results: Vec<Outcome>,
    /// Each once, with the items it holds for.
    pub shared_warnings: Vec<SharedWarning>,
}

/// The refusal of an item that is decided on its own.
pub fn excluded(en: &str, de: &str) -> Error {
    Error::new(Code::NotAllowed, format!("not in a batch: {en}"))
        .de(format!("Nicht gesammelt möglich: {de}"))
        .next("Open it and decide it on its own.")
        .next_de("Öffne es und entscheide es einzeln.")
}

/// What [`Command::batch_check`] answers for an item.
#[derive(Default)]
pub struct Checked {
    /// All items of one batch share it.
    pub group: Value,
    /// What the caller has to have seen of the item, where a list shows it ([`seen`] of it).
    pub seen: Option<Value>,
}

/// The fingerprint of what a list shows of an item.
pub fn seen(v: &Value) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(serde_jcs::to_vec(v).expect("canonical JSON")))
}

/// One running batch: what its items have to share, and what the current item says it saw.
pub(crate) struct Batch {
    pub id: Uuid,
    group: Mutex<Option<Value>>,
    current: Mutex<(Option<String>, Option<Option<Uuid>>)>,
}

/// The Mandanten with a running batch, and those with a running dry run of one: one of each at a time, so that a batch is no way to take the
/// installation's whole capacity or around its rate limit.
// ponytail: of this process, as the rate limiter; several servers on one database each allow one.
static RUNNING: Mutex<BTreeSet<(Uuid, bool)>> = Mutex::new(BTreeSet::new());

struct Running((Uuid, bool));

impl Running {
    fn start(target: Uuid, dry: bool) -> Result<Self, Error> {
        if RUNNING.lock().expect("the running batches").insert((target, dry)) {
            return Ok(Running((target, dry)));
        }
        Err(crate::conflict(
            "another batch of this Mandant is running",
            "Für diesen Mandanten läuft schon eine Sammelausführung.",
            "Wait for its answer, then send this one again.",
            "Warte, bis sie fertig ist, und sende dann noch einmal.",
        ))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.lock().expect("the running batches").remove(&self.0);
    }
}

impl Batch {
    fn new() -> Self {
        Batch {
            id: Uuid::new_v4(),
            group: Mutex::new(None),
            current: Mutex::default(),
        }
    }

    fn item(&self, seen: Option<String>) {
        *self.current.lock().expect("the current item") = (seen, None);
    }

    pub(crate) fn replayed(&self, of: Option<Uuid>) {
        self.current.lock().expect("the current item").1 = Some(of);
    }

    /// The batch of the entry the current item repeated, if it did.
    fn repeated(&self) -> Option<Option<Uuid>> {
        self.current.lock().expect("the current item").1
    }

    /// The item as the caller saw it (a person always says what that was), and of the batch's group.
    pub(crate) fn check(&self, c: Checked, person: bool) -> Result<(), Error> {
        let given = self.current.lock().expect("the current item").0.clone();
        match (c.seen.as_ref().map(seen), given) {
            (Some(now), Some(then)) if now != then => {
                return Err(crate::conflict(
                    "it changed since the list was read",
                    "Das hat sich geändert, seit die Liste geladen wurde.",
                    "Read the list again and look at it.",
                    "Lade die Liste neu und sieh es dir an.",
                ));
            }
            (Some(_), None) if person => {
                return Err(validation("seen is missing", "Es fehlt, was du gesehen hast (seen).")
                    .next("Send seen of the list the item was chosen from.")
                    .next_de("Sende seen aus der Liste, aus der du ausgewählt hast."));
            }
            _ => {}
        }
        self.same(c.group)
    }

    /// The first item's group is the batch's; another group is refused.
    fn same(&self, group: Value) -> Result<(), Error> {
        let mut first = self.group.lock().expect("the lock of a batch's group");
        if *first.get_or_insert_with(|| group.clone()) == group {
            return Ok(());
        }
        Err(excluded(
            "its facts differ from the first item",
            "die Angaben weichen vom ersten Eintrag ab.",
        ))
    }
}

pub struct CommandBatch;

impl Command for CommandBatch {
    const NAME: &'static str = NAME;
    const DESCRIPTION: &'static str = "Run one Command for up to 100 items (question.answer of one kind with one answer, buchung.record of proposals unchanged, bank_transaction.assign to the only match, confirmation.accept and .reject). Each item runs on its own, with its own rationale, policy decision and log entry; what is refused is listed per item and the others run. dry_run checks the items without executing them.";
    // The policy decides the batch by this class and each item by its own; every Command a program can batch is of this one.
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    // Its items book; a policy that reads what a Command books sees each item as its own call.
    const BOOKS_BELEGE: bool = true;
    type Payload = Payload;
    type Output = Output;
    async fn handle(_: Payload, _: &mut Ctx) -> Result<Output, Error> {
        Err(
            Error::new(Code::NotAllowed, "a batch does not run inside another Command")
                .de("Eine Sammelausführung läuft nicht innerhalb eines anderen Befehls."),
        )
    }
}

impl Executor {
    /// Runs the items one after the other ([`CommandBatch`]). No transaction and no lock of the
    /// Mandant spans two items. `dry`: each item's dry run.
    pub(crate) async fn batch(&self, call: Call, dry: bool) -> Result<Value, Error> {
        if !matches!(
            call.actor,
            Actor::Human { .. } | Actor::ApiSchluessel { .. } | Actor::Agent { .. }
        ) {
            return Err(Error::new(Code::NotAllowed, "only a person or a program sends a batch")
                .de("Gesammelt führt nur ein Mensch oder ein Programm aus."));
        }
        if let Some(o) = &call.origin {
            crate::check_origin(o)?;
        }
        // Who has no access to the Mandant hears that, and nothing of it is taken (a slot least of all).
        let mut tx = crate::begin(&self.pool, call.target).await?;
        self.policy.admit(&mut tx, &call.actor, call.target).await?;
        // The policy refuses the batch as a whole here; what it would ask a person, it asks per item.
        // The payload stays out: the rows of an item are judged with the item.
        let own = self.lookup(&call, Kind::Command)?;
        // A name hidden from the sender is recorded and answered as one that does not exist.
        let asked = call.payload.get("command").and_then(Value::as_str);
        let hidden = match asked {
            Some(c) => crate::hidden_from(&self.services, &self.pool, &call.actor, c).await,
            None => false,
        };
        let decided = self
            .policy
            .decide(
                &mut tx,
                &call.actor,
                call.target,
                own,
                &Value::Null,
                call.origin.as_ref(),
            )
            .await;
        tx.rollback().await?;
        if let Err(e) = decided {
            if !dry && !matches!(e.code, Code::NotFound | Code::NotAuthenticated) {
                tracing::info!(
                    command = own.name,
                    actor = call.actor.kind(),
                    outcome = e.code.as_str(),
                    "command"
                );
                // What was tried and how much of it; not the items, which hold what their own Commands keep secret.
                let payload = json!({
                    "command": asked.filter(|c| !hidden && self.registry.get(c).is_some()),
                    "items": call.payload.get("items").and_then(Value::as_array).map_or(0, Vec::len),
                });
                let short = Call {
                    payload,
                    ..call.clone()
                };
                self.record_attempt(own, &short, crate::truncate(self.clock.now()), &e)
                    .await;
            }
            return Err(e);
        }
        let p: Payload = serde_json::from_value(call.payload.clone()).map_err(crate::aus_serde)?;
        if p.items.is_empty() || p.items.len() > MAX_ITEMS {
            return Err(validation(
                format!("a batch has 1 to {MAX_ITEMS} items"),
                format!("Es sind 1 bis {MAX_ITEMS} Einträge auf einmal möglich."),
            ));
        }
        if call.payload.to_string().len() > MAX_BYTES {
            return Err(validation(
                "a batch is at most 256 KiB",
                "Es sind höchstens 256 KiB auf einmal möglich.",
            ));
        }
        let entry = self
            .registry
            .get(&p.command)
            .filter(|e| !hidden && e.kind == Kind::Command && e.batch.is_some());
        if entry.is_none() {
            return Err(excluded(&p.command, &p.command));
        }
        // Every key valid and used once, before anything runs.
        let keys: Vec<Option<String>> = p
            .items
            .iter()
            .enumerate()
            .map(|(n, i)| match (&i.idempotency_key, &call.idempotency_key) {
                (Some(k), _) => Some(k.clone()),
                (None, Some(k)) => Some(format!("{k}/{n}")),
                _ => None,
            })
            .collect();
        let mut once = BTreeSet::new();
        for k in keys.iter().flatten() {
            if k.trim().is_empty() || k.len() > 255 || !k.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
                return Err(validation(
                    "an idempotency key has 1 to 255 visible ASCII characters (the key of the call with the position of the item)",
                    "Ein Idempotency-Key hat 1 bis 255 sichtbare ASCII-Zeichen (der des Aufrufs mit der Position des Eintrags).",
                ));
            }
            if !once.insert(k) {
                return Err(validation(
                    "two items have the same idempotency key",
                    "Zwei Einträge haben denselben Idempotency-Key.",
                ));
            }
        }
        let _running = Running::start(call.target.id(), dry)?;
        let batch = Batch::new();
        let mut results = Vec::with_capacity(p.items.len());
        let mut shared: Vec<SharedWarning> = vec![];
        let mut stopped = false;
        for ((position, item), key) in p.items.into_iter().enumerate().zip(keys) {
            let mut o = Outcome {
                position,
                status: Status::NotRun,
                batch_id: None,
                replayed: false,
                result: None,
                code: None,
                detail: None,
                next_step: None,
                next_command: None,
            };
            if stopped {
                results.push(o);
                continue;
            }
            let own = matches!(call.actor, Actor::Agent { .. });
            batch.item(item.seen);
            let one = Call {
                name: p.command.clone(),
                payload: item.payload,
                begruendung: item.rationale.or(call.begruendung.clone().filter(|_| !own)),
                idempotency_key: key,
                ..call.clone()
            };
            let r = if dry {
                // Every item against the state as it is: nothing of an item before it.
                self.dry_run_item(one, &batch)
                    .await
                    .and_then(|v| serde_json::from_value(v).map_err(internal))
            } else {
                self.execute_item(one, &batch).await.map(|v| crate::surface::Pruefung {
                    ergebnis: crate::surface::Ergebnis::Ausfuehrbar,
                    handler_ran: true,
                    freigabeklasse: None,
                    code: None,
                    detail: None,
                    next_step: None,
                    output: Some(v),
                })
            };
            match r {
                Ok(v) => {
                    o.status = match v.ergebnis {
                        crate::surface::Ergebnis::Ausfuehrbar => Status::Done,
                        crate::surface::Ergebnis::BrauchtMenschen => Status::NeedsHuman,
                        crate::surface::Ergebnis::Abgelehnt => Status::Refused,
                    };
                    if !dry && o.status == Status::Done {
                        o.replayed = batch.repeated().is_some();
                        o.batch_id = batch.repeated().unwrap_or(Some(batch.id));
                    }
                    (o.code, o.detail, o.next_step) = (v.code, v.detail, v.next_step);
                    if let Some(out) = v.output {
                        collect(&mut shared, &out, position);
                        o.result = Some(short(&out));
                    }
                }
                Err(e) => {
                    stopped = e.code.transient();
                    o.status = if e.code == Code::NeedsHuman {
                        Status::NeedsHuman
                    } else {
                        Status::Refused
                    };
                    let (detail, next) = e.texte(call.sprache, matches!(call.actor, Actor::Human { .. }));
                    o.code = Some(e.code.as_str().into());
                    o.detail = Some(detail.into());
                    o.next_step = Some(next.to_string()).filter(|n| !n.is_empty());
                    o.next_command = e.next_command().map(Into::into);
                }
            }
            results.push(o);
        }
        let done = results.iter().filter(|r| r.status == Status::Done).count();
        let out = serde_json::to_value(Output {
            batch_id: batch.id,
            done,
            not_done: results.len() - done,
            results,
            shared_warnings: shared,
        })
        .map_err(internal)?;
        if !dry {
            return Ok(out);
        }
        // The shape of every dry run; what each item would answer stands in the output.
        serde_json::to_value(crate::surface::Pruefung {
            ergebnis: crate::surface::Ergebnis::Ausfuehrbar,
            handler_ran: true,
            freigabeklasse: None,
            code: None,
            detail: None,
            next_step: None,
            output: Some(out),
        })
        .map_err(internal)
    }
}

/// The ids and the state of a result.
fn short(out: &Value) -> Value {
    let o = out.as_object().into_iter().flatten();
    Value::Object(
        o.filter(|(k, v)| (k.ends_with("_id") || *k == "state") && !v.is_null())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}

fn collect(shared: &mut Vec<SharedWarning>, out: &Value, position: usize) {
    let w: Vec<Warnung> = serde_json::from_value(out.get("warnings").cloned().unwrap_or(json!([]))).unwrap_or_default();
    for w in w {
        match shared.iter_mut().find(|s| s.code == w.code && s.text == w.text) {
            Some(s) => s.positions.push(position),
            None => shared.push(SharedWarning {
                code: w.code,
                text: w.text,
                positions: vec![position],
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_batch_and_one_dry_run_of_a_mandant_at_a_time() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let run = Running::start(a, false).unwrap();
        assert_eq!(Running::start(a, false).err().unwrap().code, Code::Conflict);
        let _dry = Running::start(a, true).unwrap();
        let _other = Running::start(b, false).unwrap();
        drop(run);
        assert!(Running::start(a, false).is_ok());
    }
}
