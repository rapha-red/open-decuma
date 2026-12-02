//! Asking a slow port (a model, the object storage) without holding the chain lock: the handler runs
//! up to its question, its transaction is rolled back (lock and connection released), the port is
//! asked, and the handler runs again from the start under the lock with the answer. Every check is
//! thus made again by the handler itself. The answer of a model port is kept in `port_answer` under
//! the key of the question, so a rerun, a retry or a second caller of the same question asks nobody;
//! it is used once.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use decuma_core::Uuid;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{BoxFuture, Code, Ctx, Error, Executor, Target, begin, internal};

/// All questions of one Command together; a port that is still silent then counts as failed.
pub const BUDGET: Duration = Duration::from_secs(60);
/// How often one Command asks a port about the same thing: once more when a fact changed while it
/// was asked, then it counts as failed.
pub const MAX_SAME: usize = 2;
/// The most runs of one Command that end at a question.
pub const MAX_RUNS: usize = 64;
/// The most questions asked between two runs ([`Ctx::ask_all`]), one after the other.
pub const CHUNK: usize = 8;
/// Files that took longer than this were a wait: the handler looks again before it asks.
const SLOW: Duration = Duration::from_secs(1);
/// How long an answer nobody used may still be used.
pub const UNUSED: chrono::Duration = chrono::Duration::hours(1);

/// How many questions of one kind one Mandant may have open at the same time
/// (`DECUMA_ASKS_PER_MANDANT`, default 4); a further one waits its turn, holding nothing. Readings
/// and decisions do not wait for each other.
pub struct Limit {
    max: usize,
    /// All questions of one Command together ([`BUDGET`]; shorter in tests).
    pub budget: Duration,
    /// The turns of this process, first come first served. The claims in the database keep the
    /// limit across processes.
    // ponytail: one small entry per Mandant and kind for the life of the process.
    turns: Mutex<HashMap<(Uuid, &'static str), Arc<Semaphore>>>,
    /// The questions out at the same time in this process, over all Mandanten
    /// (`DECUMA_ASKS_TOTAL`, default 16); a place is waited for like a turn.
    places: Arc<Semaphore>,
}

fn number(var: &str, default: usize) -> Result<usize, String> {
    match std::env::var(var) {
        Ok(v) => match v.parse() {
            Ok(n) if n > 0 && n <= 1000 => Ok(n),
            _ => Err(format!("{var}: {v:?} is no number from 1 to 1000")),
        },
        Err(_) => Ok(default),
    }
}

impl Limit {
    pub fn new(max: usize) -> Self {
        Self {
            max,
            budget: BUDGET,
            turns: Default::default(),
            places: Arc::new(Semaphore::new(16)),
        }
    }

    /// With this many questions out at the same time over all Mandanten.
    pub fn total(mut self, n: usize) -> Self {
        self.places = Arc::new(Semaphore::new(n));
        self
    }

    pub fn from_env() -> Result<Self, String> {
        Ok(Self::new(number("DECUMA_ASKS_PER_MANDANT", 4)?).total(number("DECUMA_ASKS_TOTAL", 16)?))
    }

    fn turns(&self, mandant: Uuid, kind: &'static str) -> Arc<Semaphore> {
        let mut t = self.turns.lock().expect("lock");
        t.entry((mandant, kind))
            .or_insert_with(|| Arc::new(Semaphore::new(self.max)))
            .clone()
    }
}

/// What the port said and what the call consumed, in the port's own form.
#[derive(Clone, Debug)]
pub struct Reply {
    /// An answer is kept (`Ok`); a failure serves this call only.
    pub answer: Result<Value, Value>,
    pub metering: Option<Value>,
}

/// For the embedding product: an answer nobody used (its Command was refused, or the state it
/// rested on changed and it is too old now), with what the call consumed. Once per answer, in the
/// transaction that drops it.
pub struct OnUnused(
    #[allow(clippy::type_complexity)]
    pub  Arc<dyn for<'a> Fn(&'a mut PgConnection, Target, &'a Value) -> BoxFuture<'a, Result<(), Error>> + Send + Sync>,
);

/// What a question does when others take every turn of its kind, or ask the same.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Busy {
    /// The Command is refused at once ([`busy`]): its caller comes again.
    Refuse,
    /// Waits for the rest of [`BUDGET`], then the Command is refused.
    WaitThenRefuse,
    /// Waits for the rest of [`BUDGET`], then counts as out of time.
    WaitThenLate,
}

/// What was asked: the closed kind, what it is about, every other fact the answer depends on, and
/// the version of the port. Nothing a run makes new (an id, a time) belongs in it.
#[derive(Clone, Debug)]
pub struct Question {
    pub kind: &'static str,
    pub about: Value,
    pub facts: Value,
    /// Of the installation, not of the target: kept as its hash only.
    pub version: Value,
    pub busy: Busy,
}

/// A question, the failure that counts as its answer when there is no time left, and how its port
/// is asked.
pub struct Asking {
    pub question: Question,
    pub out_of_time: Value,
    pub port: Port,
}

impl Question {
    fn content(&self) -> Value {
        let version = Sha256::digest(serde_jcs::to_vec(&self.version).expect("canonical JSON"));
        json!({ "about": self.about, "facts": self.facts, "port": hex::encode(version) })
    }
    pub fn key(&self) -> Vec<u8> {
        let v = json!({ "kind": self.kind, "question": self.content() });
        Sha256::digest(serde_jcs::to_vec(&v).expect("canonical JSON")).to_vec()
    }
}

/// What a port gives within [`BUDGET`], else none.
pub async fn in_time<T>(port: impl Future<Output = T>) -> Option<T> {
    tokio::time::timeout(BUDGET, port).await.ok()
}

/// An error is none of the port's (a file that cannot be read): the Command fails with it.
pub type Port = Box<dyn FnOnce() -> BoxFuture<'static, Result<Reply, Error>> + Send>;
pub type Fetch<T> = Box<dyn FnOnce() -> BoxFuture<'static, Result<T, Error>> + Send>;
type Fetched = Arc<dyn Any + Send + Sync>;
type Answered = Box<dyn Fn(&[Fetched]) -> bool + Send>;

struct Ask {
    asking: Asking,
    /// The answers to this question used so far, read under the lock.
    used: i64,
}

enum Pending {
    Ask(Vec<Ask>),
    Fetch {
        names: Vec<String>,
        missing: Vec<(String, Fetch<Fetched>)>,
        /// Whether what was fetched leaves nothing to ask.
        answered: Answered,
        /// Asked after the fetch, in the same wait, unless `answered`.
        then: Option<Box<Ask>>,
    },
}

/// The state of one Command across its runs.
pub(crate) struct Asks {
    exec: Executor,
    target: Target,
    budget: Duration,
    replies: Mutex<HashMap<Vec<u8>, Reply>>,
    fetched: Mutex<HashMap<String, Fetched>>,
    /// The metering of the replies this run used, and their questions.
    taken: Mutex<Vec<Value>>,
    used: Mutex<HashSet<Vec<u8>>>,
    pending: Mutex<Option<Pending>>,
    /// The runs that ended at a question.
    runs: Mutex<usize>,
    /// How often a port was asked, by what it was about.
    asked: Mutex<HashMap<Vec<u8>, usize>>,
    /// The turn of this Command, kept until it ends: after a wait the next run looks at everything
    /// again and then asks at once, and the next in line sees what this Command changed.
    turn: Mutex<Option<(&'static str, OwnedSemaphorePermit)>>,
    /// The place waited for, for the next run; given back once the port has answered.
    place: Mutex<Option<OwnedSemaphorePermit>>,
    /// When the first question was put.
    start: Mutex<Option<Instant>>,
}

fn subject(q: &Question) -> Vec<u8> {
    serde_jcs::to_vec(&json!([q.kind, q.about])).expect("canonical JSON")
}

impl Asks {
    pub(crate) fn new(exec: &Executor, target: Target) -> Self {
        Self {
            budget: exec.services.get::<Limit>().map_or(BUDGET, |l| l.budget),
            exec: exec.clone(),
            target,
            replies: Default::default(),
            fetched: Default::default(),
            taken: Default::default(),
            used: Default::default(),
            pending: Default::default(),
            runs: Default::default(),
            asked: Default::default(),
            turn: Default::default(),
            place: Default::default(),
            start: Default::default(),
        }
    }
    /// Takes what the failed calls consumed that no Command used: every one of a Command that ended
    /// without its effect, else those its last run did not use. An answer that came is kept instead
    /// ([`Executor::drop_unused`] once it is too old).
    fn lost(&self, effect: bool) -> Vec<Value> {
        let used = self.used.lock().expect("lock");
        let mut r = self.replies.lock().expect("lock");
        r.drain()
            .filter(|(k, r)| r.answer.is_err() && !(effect && used.contains(k)))
            .filter_map(|(_, r)| r.metering)
            .collect()
    }
    fn rest(&self) -> Option<Duration> {
        let start = *self.start.lock().expect("lock").get_or_insert_with(Instant::now);
        self.budget.checked_sub(start.elapsed()).filter(|d| !d.is_zero())
    }
    /// Whether a run may end at this question.
    fn may_ask(&self, q: &Question) -> bool {
        self.rest().is_some()
            && *self.runs.lock().expect("lock") < MAX_RUNS
            && self
                .asked
                .lock()
                .expect("lock")
                .get(&subject(q))
                .is_none_or(|n| *n < MAX_SAME)
    }
    fn was_asked(&self, q: &Question) -> bool {
        self.asked.lock().expect("lock").contains_key(&subject(q))
    }
    /// Keeps the turn for the next question or run of this Command.
    fn keep(&self, kind: &'static str, turn: Option<OwnedSemaphorePermit>) {
        *self.turn.lock().expect("lock") = turn.map(|t| (kind, t));
    }
    /// The Command ended: what it changed (a debit, a limit) is there for whoever gets the turn.
    pub(crate) fn release(&self) {
        self.turn.lock().expect("lock").take();
        self.place.lock().expect("lock").take();
    }
    pub(crate) fn pending(&self) -> bool {
        self.pending.lock().expect("lock").is_some()
    }
    pub(crate) fn run(&self) {
        self.taken.lock().expect("lock").clear();
        self.used.lock().expect("lock").clear();
    }
}

/// The caller hung up (or the handler panicked): the last one to hold the questions, the call still
/// running perhaps, records what its failed calls consumed.
impl Drop for Asks {
    fn drop(&mut self) {
        let lost = self.lost(false);
        if !lost.is_empty()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            let (exec, target) = (self.exec.clone(), self.target);
            rt.spawn(async move { exec.record_lost(target, lost).await });
        }
    }
}

/// The handler ended at a question; the executor runs it again.
pub(crate) fn suspended() -> Error {
    Error::new(Code::Internal, "waits for a port")
}

const BUSY: &str = "too many questions are being asked already";

/// Whether the Command was refused because its questions waited too long for others: later it may
/// succeed. Its code is [`Code::Busy`]: nothing was done, whoever works through a queue tries again.
pub fn busy(e: &Error) -> bool {
    e.code == Code::Busy && e.message == BUSY
}

fn busy_refusal() -> Error {
    Error::new(Code::Busy, BUSY)
        .de("Es laufen gerade zu viele Anfragen dieser Art.")
        .next("Repeat the call in a minute.")
        .next_de("Versuch es in einer Minute noch einmal.")
}

impl Ctx {
    /// The answer of a port to one question ([`Ctx::ask_all`]).
    pub async fn ask(&mut self, asking: Asking) -> Result<Result<Value, Value>, Error> {
        let mut a = self.ask_all(vec![asking]).await?;
        a.pop().ok_or_else(|| internal("no answer"))
    }

    /// The answers of a port to questions that do not depend on each other, in their order. In a
    /// Command the first run ends here: the handler passes the error on, the executor asks the port
    /// outside the transaction and runs the handler again, which then gets the answers. `out_of_time`
    /// is the failure answered when the budget of the Command is used up.
    pub async fn ask_all(&mut self, all: Vec<Asking>) -> Result<Vec<Result<Value, Value>>, Error> {
        let Some(asks) = self.asks.clone() else {
            let mut out = vec![];
            for a in all {
                out.push((a.port)().await?.answer);
            }
            return Ok(out);
        };
        if asks.pending() {
            // Beside a fetch the handler goes on after (`awaits_files`), one question.
            if let Some(a) = all.into_iter().next()
                && asks.may_ask(&a.question)
            {
                let used = used(&mut self.tx, self.target, &a.question.key()).await?;
                if let Some(Pending::Fetch { then, .. }) = &mut *asks.pending.lock().expect("lock")
                    && then.is_none()
                {
                    *then = Some(Box::new(Ask { asking: a, used }));
                }
            }
            return Err(suspended());
        }
        let known = |a: &Asking| asks.replies.lock().expect("lock").get(&a.question.key()).cloned();
        if all.iter().any(|a| known(a).is_none() && asks.may_ask(&a.question)) {
            let open = |a: &Asking| known(a).is_none() && asks.may_ask(&a.question);
            return self.suspend(&asks, all.into_iter().filter(open)).await;
        }
        let (mut out, mut gone) = (vec![], vec![]);
        for a in all {
            let Some(r) = known(&a) else {
                // Asked for by hand and the time went by in line: refused, not a failure of the port.
                if a.question.busy == Busy::WaitThenRefuse && !asks.was_asked(&a.question) {
                    return Err(busy_refusal());
                }
                out.push(Err(a.out_of_time));
                continue;
            };
            let key = a.question.key();
            if r.answer.is_ok() {
                // In the Command's transaction: a refused or failed Command leaves it unused. What
                // the call consumed goes to the Command. Taken by someone else meanwhile (it
                // expired, say): asked again.
                let n: i64 = sqlx::query_scalar(
                    "with a as (update port_answer set used_at = $3
                       where mandant_id = $1 and key = $2 and used_at is null and answer is not null returning id),
                     u as (delete from port_usage using a where answer_id = a.id)
                     select count(*) from a",
                )
                .bind(self.target.id())
                .bind(&key)
                .bind(self.now)
                .fetch_one(self.db())
                .await?;
                if n == 0 {
                    asks.replies.lock().expect("lock").remove(&key);
                    if asks.may_ask(&a.question) {
                        gone.push(a);
                    } else {
                        out.push(Err(a.out_of_time));
                    }
                    continue;
                }
            }
            if let Some(m) = r.metering {
                asks.taken.lock().expect("lock").push(m);
            }
            asks.used.lock().expect("lock").insert(key);
            out.push(r.answer);
        }
        if !gone.is_empty() {
            return self.suspend(&asks, gone.into_iter()).await;
        }
        Ok(out)
    }

    async fn suspend<T>(&mut self, asks: &Asks, open: impl Iterator<Item = Asking>) -> Result<T, Error> {
        *asks.runs.lock().expect("lock") += 1;
        let mut v = vec![];
        for asking in open.take(CHUNK) {
            let used = used(&mut self.tx, self.target, &asking.question.key()).await?;
            v.push(Ask { asking, used });
        }
        *asks.pending.lock().expect("lock") = Some(Pending::Ask(v));
        Err(suspended())
    }

    /// What the calls consumed whose replies this run used (`ask`) and nobody took yet, in the ports'
    /// own form: for metering in the Command's transaction, once (an inner Command takes its own; one
    /// rolled back to a savepoint must not have used an answer, its metering would stay here).
    pub fn take_metering(&self) -> Vec<Value> {
        self.asks
            .as_ref()
            .map(|a| std::mem::take(&mut *a.taken.lock().expect("lock")))
            .unwrap_or_default()
    }

    /// The metering of every reply the Command has so far, used by this run or not yet (also one an
    /// inner Command took already in this run).
    pub fn metering_so_far(&self) -> Vec<Value> {
        self.asks
            .as_ref()
            .map(|a| {
                let r = a.replies.lock().expect("lock");
                r.values().filter_map(|r| r.metering.clone()).collect()
            })
            .unwrap_or_default()
    }

    /// What is made of files, by name, outside the transaction (read from the storage, parsed); kept
    /// for the Command's further runs only. As with `ask`, the first run ends here; but a handler
    /// that will ask a port next unless the files give the answer (`answered`) may go on to its
    /// question first ([`Ctx::awaits_files`]): both happen in one wait.
    pub async fn fetch<T: Any + Send + Sync>(
        &mut self,
        wanted: Vec<(String, Fetch<T>)>,
        answered: impl Fn(&[Arc<T>]) -> bool + Send + 'static,
    ) -> Result<Vec<Arc<T>>, Error> {
        let Some(asks) = self.asks.clone() else {
            let mut out = vec![];
            for (_, f) in wanted {
                out.push(Arc::new(f().await?));
            }
            return Ok(out);
        };
        if asks.pending() {
            return Err(suspended());
        }
        let typed = |v: &[Fetched]| -> Vec<Arc<T>> {
            v.iter()
                .map(|f| f.clone().downcast::<T>().expect("one type per name"))
                .collect()
        };
        let names: Vec<String> = wanted.iter().map(|w| w.0.clone()).collect();
        let have = asks.fetched.lock().expect("lock").clone();
        let mut missing: Vec<(String, Fetch<Fetched>)> = vec![];
        for (n, f) in wanted {
            if !have.contains_key(&n) {
                missing.push((
                    n,
                    Box::new(move || Box::pin(async move { Ok(Arc::new(f().await?) as Fetched) })),
                ));
            }
        }
        if !missing.is_empty() {
            *asks.runs.lock().expect("lock") += 1;
            *asks.pending.lock().expect("lock") = Some(Pending::Fetch {
                names,
                missing,
                answered: Box::new(move |v| answered(&typed(v))),
                then: None,
            });
            return Err(suspended());
        }
        Ok(typed(&names.iter().map(|n| have[n].clone()).collect::<Vec<_>>()))
    }

    /// The run ended at [`Ctx::fetch`]; what it still does is rolled back, its next question is
    /// asked after the fetch.
    pub fn awaits_files(&self) -> bool {
        self.asks.as_ref().is_some_and(|a| a.pending())
    }
}

impl Executor {
    /// Does what the handler waits for, for its next run.
    pub(crate) async fn settle(&self, target: Target, asks: &Arc<Asks>) -> Result<(), Error> {
        let pending = asks.pending.lock().expect("lock").take();
        let open = match pending {
            None => return Ok(()),
            Some(Pending::Ask(a)) => a,
            Some(Pending::Fetch {
                names,
                missing,
                answered,
                then,
            }) => {
                let begun = Instant::now();
                for (n, f) in missing {
                    let v = in_time(f()).await.ok_or_else(|| internal("a file took too long"))??;
                    asks.fetched.lock().expect("lock").insert(n, v);
                }
                let files: Vec<Fetched> = {
                    let have = asks.fetched.lock().expect("lock");
                    names.iter().map(|n| have[n].clone()).collect()
                };
                match then {
                    // Not after a wait: what the run saw (access, balance, time) may be no more.
                    Some(a) if !answered(&files) && begun.elapsed() < SLOW => vec![*a],
                    _ => return Ok(()),
                }
            }
        };
        for a in open {
            // Nothing new once the time is up: the handler hears it.
            if asks.rest().is_none() {
                break;
            }
            let key = a.asking.question.key();
            // A task of its own: a caller that hangs up loses the response, not a paid answer, nor
            // what a failed call consumed (`Asks::drop`).
            let (exec, asks2) = (self.clone(), asks.clone());
            let replied = tokio::spawn(async move {
                let r = exec.reply(target, a, &asks2).await?;
                let replied = r.is_some();
                asks2.replies.lock().expect("lock").extend(r.map(|r| (key, r)));
                Ok::<_, Error>(replied)
            })
            .await
            .map_err(internal)??;
            // It waited, or another Command used an answer to this question meanwhile; the handler
            // looks again, with the turn.
            if !replied {
                return Ok(());
            }
        }
        Ok(())
    }

    /// The Command ended: what its failed calls consumed and nobody used is recorded as unused.
    pub(crate) async fn abandoned(&self, asks: &Asks, effect: bool) {
        let lost = asks.lost(effect);
        if !lost.is_empty() {
            let (exec, target) = (self.clone(), asks.target);
            // A task of its own: a caller that hangs up now loses no figure either.
            let _ = tokio::spawn(async move { exec.record_lost(target, lost).await }).await;
        }
    }

    async fn record_lost(&self, target: Target, lost: Vec<Value>) {
        let r = async {
            let mut tx = begin(&self.pool, target).await?;
            lock_questions(&mut tx, target.id()).await?;
            for m in &lost {
                self.unused(&mut tx, target, m).await?;
            }
            tx.commit().await?;
            Ok::<_, Error>(())
        };
        if let Err(e) = r.await {
            tracing::error!("what failed calls consumed is not recorded: {}", e.message);
        }
    }

    async fn unused(&self, db: &mut PgConnection, target: Target, metering: &Value) -> Result<(), Error> {
        match self.services.get::<OnUnused>() {
            Ok(h) => (h.0)(db, target, metering).await,
            Err(_) => Ok(()),
        }
    }

    async fn reply(&self, target: Target, ask: Ask, asks: &Asks) -> Result<Option<Reply>, Error> {
        let Ask { asking, used } = ask;
        let Asking {
            question: q,
            out_of_time,
            port,
        } = asking;
        let (key, until) = (q.key(), Instant::now() + asks.rest().unwrap_or_default());
        let limit = self.services.get::<Limit>()?;
        let turns = limit.turns(target.id(), q.kind);
        let kept = asks.turn.lock().expect("lock").take();
        let mut turn = kept.filter(|t| t.0 == q.kind).map(|t| t.1);
        let mut place = asks.place.lock().expect("lock").take();
        let mut waited = false;
        let id = loop {
            if turn.is_none() {
                turn = turns.clone().try_acquire_owned().ok();
            }
            // A place only with a turn: nobody holds one while waiting for the other.
            if turn.is_none() {
                place = None;
            } else if place.is_none() {
                place = limit.places.clone().try_acquire_owned().ok();
            }
            let take = turn.is_some() && place.is_some() && !waited;
            let found = self.claim(target, &q, &key, used, limit.max as i64, take).await?;
            match found {
                Claim::Kept(answer, metering) => {
                    asks.keep(q.kind, turn);
                    return Ok(Some(Reply {
                        answer: Ok(answer),
                        metering,
                    }));
                }
                Claim::Used => {
                    asks.keep(q.kind, turn);
                    return Ok(None);
                }
                Claim::Mine(id) => break id,
                // Free after a wait: what the run saw (access, balance, time) may be no more.
                Claim::Free if turn.is_some() && place.is_some() => {
                    asks.keep(q.kind, turn);
                    *asks.place.lock().expect("lock") = place;
                    return Ok(None);
                }
                _ if q.busy == Busy::Refuse => return Err(busy_refusal()),
                _ if Instant::now() >= until && q.busy == Busy::WaitThenRefuse => return Err(busy_refusal()),
                _ if Instant::now() >= until => {
                    return Ok(Some(Reply {
                        answer: Err(out_of_time),
                        metering: None,
                    }));
                }
                // No turn of this process: in line for one, the database is left alone.
                Claim::Free | Claim::Full if turn.is_none() => {
                    let left = until.saturating_duration_since(Instant::now());
                    if let Ok(t) = tokio::time::timeout(left, turns.clone().acquire_owned()).await {
                        asks.keep(q.kind, Some(t.map_err(internal)?));
                        return Ok(None);
                    }
                }
                // With a turn and no place: in line for one, the same way.
                Claim::Free => {
                    let left = until.saturating_duration_since(Instant::now());
                    if let Ok(p) = tokio::time::timeout(left, limit.places.clone().acquire_owned()).await {
                        asks.keep(q.kind, turn);
                        *asks.place.lock().expect("lock") = Some(p.map_err(internal)?);
                        return Ok(None);
                    }
                }
                // Someone else asks this very question: the turn is for a question nobody asks.
                Claim::Asked => {
                    (turn, place) = (None, None);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                // Another process asks as many as allowed.
                Claim::Full => {
                    place = None;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            waited = true;
        };
        *asks.asked.lock().expect("lock").entry(subject(&q)).or_default() += 1;
        let reply = port().await;
        drop(place);
        let mut tx = begin(&self.pool, target).await?;
        let reply = match reply {
            Ok(r) => r,
            Err(e) => {
                sqlx::query("delete from port_answer where mandant_id = $1 and id = $2 and answer is null")
                    .bind(target.id())
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
                return Err(e);
            }
        };
        let n: i64 = match &reply.answer {
            Ok(a) => sqlx::query_scalar(
                "with a as (update port_answer set answer = $3, answered_at = $5
                   where mandant_id = $1 and id = $2 and answer is null returning id),
                 u as (insert into port_usage (answer_id, usage) select id, $4 from a where $4 is not null)
                 select count(*) from a",
            )
            .bind(target.id())
            .bind(id)
            .bind(a)
            .bind(&reply.metering)
            .bind(self.clock.now()),
            Err(_) => sqlx::query_scalar(
                "with a as (delete from port_answer where mandant_id = $1 and id = $2 and answer is null returning id)
                 select count(*) from a",
            )
            .bind(target.id())
            .bind(id),
        }
        .fetch_one(&mut *tx)
        .await?;
        let mine = n == 1;
        if !mine && let Some(m) = &reply.metering {
            // The claim had expired and someone else asked again, or the Mandant was deleted.
            lock_questions(&mut tx, target.id()).await?;
            self.unused(&mut tx, target, m).await?;
        }
        tx.commit().await?;
        asks.keep(q.kind, turn);
        Ok(mine.then_some(reply))
    }

    #[allow(clippy::too_many_arguments)]
    async fn claim(
        &self,
        target: Target,
        q: &Question,
        key: &[u8],
        used_before: i64,
        limit: i64,
        // Else it only looks.
        take: bool,
    ) -> Result<Claim, Error> {
        let now = self.clock.now();
        let until = now + chrono::Duration::from_std(BUDGET).map_err(internal)? + chrono::Duration::seconds(5);
        let mut tx = begin(&self.pool, target).await?;
        // Held for these few statements only: the count below is exact.
        lock_questions(&mut tx, target.id()).await?;
        let s: State = sqlx::query_as(
            "select (select count(*) from port_answer where mandant_id = $1 and key = $2 and used_at is not null) as used,
               (select count(*) from port_answer where mandant_id = $1 and used_at is null and answer is null
                 and kind = $3 and claimed_until > $4) as open,
               p.id is not null as there, p.answer, u.usage,
               coalesce((p.answer is null and p.claimed_until <= $4) or p.answered_at < $5, false) as old
             from (select) x left join port_answer p on p.mandant_id = $1 and p.key = $2 and p.used_at is null
             left join port_usage u on u.answer_id = p.id",
        )
        .bind(target.id())
        .bind(key)
        .bind(q.kind)
        .bind(now)
        .bind(now - UNUSED)
        .fetch_one(&mut *tx)
        .await?;
        // Used since this Command looked (a commit in between): nobody asks, the handler looks again.
        if s.used != used_before {
            return Ok(Claim::Used);
        }
        if s.old {
            for m in take_unused(&mut tx, target, now, Some(key)).await? {
                self.unused(&mut tx, target, &m).await?;
            }
        }
        let claim = match s.answer {
            Some(a) if !s.old => Claim::Kept(a, s.usage),
            None if s.there && !s.old => Claim::Asked,
            _ => {
                if s.open >= limit {
                    Claim::Full
                } else if !take {
                    Claim::Free
                } else {
                    let id = Uuid::new_v4();
                    sqlx::query(
                        "insert into port_answer (mandant_id, id, kind, key, question, asked_at, claimed_until)
                         values ($1, $2, $3, $4, $5, $6, $7)",
                    )
                    .bind(target.id())
                    .bind(id)
                    .bind(q.kind)
                    .bind(key)
                    .bind(q.content())
                    .bind(now)
                    .bind(until)
                    .execute(&mut *tx)
                    .await?;
                    Claim::Mine(id)
                }
            }
        };
        tx.commit().await?;
        Ok(claim)
    }

    /// Drops the answers of the target nobody used in time, with `OnUnused` for each.
    pub async fn drop_unused(&self, target: Target) -> Result<usize, Error> {
        let mut tx = begin(&self.pool, target).await?;
        lock_questions(&mut tx, target.id()).await?;
        let v = take_unused(&mut tx, target, self.clock.now(), None).await?;
        for m in &v {
            self.unused(&mut tx, target, m).await?;
        }
        tx.commit().await?;
        Ok(v.len())
    }
}

/// No claim of the Mandant is made or dropped and no figure of one recorded until this transaction ends: before he is deleted.
pub async fn lock_questions(db: &mut PgConnection, mandant: Uuid) -> Result<(), Error> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("port_answer:{mandant}"))
        .execute(db)
        .await?;
    Ok(())
}

/// Deletes dead claims and answers that are too old; what the answers consumed.
async fn take_unused(
    db: &mut PgConnection,
    target: Target,
    now: DateTime<Utc>,
    key: Option<&[u8]>,
) -> Result<Vec<Value>, Error> {
    // The rows locked first: a Command that uses one of them locks in the same order. Of several, one
    // that somebody holds is left for the next time: a Command locks them in the order of its questions.
    let skip = if key.is_none() { "skip locked" } else { "" };
    let ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select id from port_answer where mandant_id = $1 and used_at is null and ($2::bytea is null or key = $2)
           and ((answer is null and claimed_until <= $3) or answered_at < $4) for update {skip}"
    )))
    .bind(target.id())
    .bind(key)
    .bind(now)
    .bind(now - UNUSED)
    .fetch_all(&mut *db)
    .await?;
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let v = sqlx::query_scalar("delete from port_usage where answer_id = any($1) returning usage")
        .bind(&ids)
        .fetch_all(&mut *db)
        .await?;
    sqlx::query("delete from port_answer where mandant_id = $1 and id = any($2)")
        .bind(target.id())
        .bind(&ids)
        .execute(db)
        .await?;
    Ok(v)
}

/// What [`Executor::claim`] finds for a question.
#[derive(sqlx::FromRow)]
struct State {
    used: i64,
    open: i64,
    there: bool,
    answer: Option<Value>,
    usage: Option<Value>,
    /// The claim is dead or the answer too old.
    old: bool,
}

enum Claim {
    Mine(Uuid),
    /// Nobody asks it and there is a place; looked at only.
    Free,
    /// The same question is being asked.
    Asked,
    /// As many of its kind as allowed are being asked.
    Full,
    Kept(Value, Option<Value>),
    Used,
}

async fn used(db: &mut PgConnection, target: Target, key: &[u8]) -> Result<i64, Error> {
    Ok(sqlx::query_scalar(
        "select count(*) from port_answer where mandant_id = $1 and key = $2 and used_at is not null",
    )
    .bind(target.id())
    .bind(key)
    .fetch_one(db)
    .await?)
}
