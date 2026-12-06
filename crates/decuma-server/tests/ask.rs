//! Model ports are asked with no chain lock and no transaction open, once per question, and the
//! answer is metered once (`decuma_commands::ask`).
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use decuma_commands::ask::{Limit, OnUnused};
use decuma_commands::{Actor, Call, Error, Executor, Sprache, Target};
use decuma_core::{MandantId, Uuid};
use decuma_ports::{
    Antwort, BoxFuture, Entscheiden, Entscheidung, Frage, Lesen, Lesergebnis, Lesung, MandantContext, ReadError, Seite,
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};

use crate::common;

/// The statements of one delivery that is read, at most (what it costs today: 62, counted). It was 56
/// with 54 used; the context of the reading port now reads the own names of the Mandant in six
/// statements instead of two, in each of the two runs, so eight more: the Mandant with its brands and
/// address, the Betriebe with their Steuernummern, the Gesellschafter and persons, the senders of the
/// own invoices, the persons with their Betriebe, the persons (instead of the Mandant's name and the
/// Betriebe alone).
const MAX_STATEMENTS: usize = 62;
/// What a delivery costs more that waited for its turn: it looks for an answer and runs once more.
const MAX_WAITING: usize = 35;

type During = Box<dyn Fn(usize) -> BoxFuture<'static, ()> + Send + Sync>;

/// Reads every page as nothing, decides nothing; `during` runs inside the call.
struct Port {
    calls: AtomicUsize,
    during: Mutex<Option<Arc<During>>>,
    /// What the port says it is; none: it never answers.
    version: Mutex<Option<Value>>,
    /// The first page of each call.
    pages: Mutex<Vec<String>>,
    /// Every call fails.
    fails: std::sync::atomic::AtomicBool,
}

impl Lesen for Port {
    fn lesen<'a>(&'a self, s: &'a [Seite]) -> BoxFuture<'a, Result<Lesergebnis, ReadError>> {
        Box::pin(async move {
            let n = self.calls.fetch_add(1, SeqCst) + 1;
            self.pages.lock().unwrap().extend(s.first().map(|p| p.hash.clone()));
            let d = self.during.lock().unwrap().clone();
            if let Some(d) = d {
                d(n).await;
            }
            if self.fails.load(SeqCst) {
                return Err(ReadError::Final("nothing read".into()));
            }
            Ok(Lesergebnis::default())
        })
    }
    fn read_with_context<'a>(
        &'a self,
        s: &'a [Seite],
        _: &'a MandantContext,
    ) -> BoxFuture<'a, Result<Lesergebnis, ReadError>> {
        self.lesen(s)
    }
    fn metering(&self) -> Option<Value> {
        Some(json!({ "cost": "figure-4711" }))
    }
    fn version(&self) -> Option<Value> {
        self.version.lock().unwrap().clone()
    }
}

impl Entscheiden for Port {
    fn entscheiden<'a>(&'a self, _: &'a Frage) -> BoxFuture<'a, Result<Antwort, String>> {
        Box::pin(async move {
            if Lesen::version(self).is_none() {
                return Err("never answers".into());
            }
            let _ = self.lesen(&[]).await;
            Ok(Antwort::default())
        })
    }
    fn metering(&self) -> Option<Value> {
        Lesen::metering(self)
    }
    fn version(&self) -> Option<Value> {
        Lesen::version(self)
    }
}

struct I {
    o: common::Opened,
    exec: Executor,
    port: Arc<Port>,
    unused: Arc<AtomicUsize>,
    target: Target,
    account: Uuid,
    hash: Value,
}

impl I {
    fn call(&self, name: &str, payload: Value, key: Option<&str>) -> Call {
        Call {
            actor: Actor::Human {
                account_id: decuma_core::AccountId(self.account),
            },
            session: None,
            address: None,
            sprache: Sprache::En,
            target: self.target,
            name: name.into(),
            payload,
            idempotency_key: key.map(String::from),
            begruendung: None,
            origin: None,
        }
    }
    async fn file(&self, media_type: &str, content: &str) -> Value {
        use base64::Engine;
        let b = base64::engine::general_purpose::STANDARD.encode(content);
        let c = self.call("file.store", json!({ "media_type": media_type, "content": b }), None);
        self.exec.execute(c).await.unwrap()["hash"].clone()
    }
    async fn pdf(&self, n: usize) -> Call {
        let h = self.file("application/pdf", &format!("%PDF-1.4\n% {n}\n%%EOF\n")).await;
        self.call("beleg.deliver", json!({ "pages": [h] }), None)
    }
    /// The decision about the open debit without Beleg of the seed.
    async fn decide(&self) -> Result<Value, Error> {
        let u: Uuid = sqlx::query_scalar(
            "select bv.umsatz_id from bankumsatz_vorgang bv join rueckfrage r on r.vorgang_id = bv.vorgang_id
             join bankumsatz u on u.id = bv.umsatz_id and u.betrag < 0
             where r.art = 'bankumsatz_ohne_beleg' and r.zustand = 'offen' order by bv.umsatz_id limit 1",
        )
        .fetch_one(&mut self.admin().await)
        .await
        .unwrap();
        let name = "bank_transaction.propose_category";
        let mut c = self.call(name, json!({ "bank_transaction_id": u }), None);
        c.actor = Actor::System {
            name: "entscheidung".into(),
        };
        self.exec.execute(c).await
    }
    async fn deliver(&self, key: Option<&str>) -> Result<Value, Error> {
        let c = self.call("beleg.deliver", json!({ "pages": [self.hash] }), key);
        self.exec.execute(c).await
    }
    fn during(&self, f: impl Fn(usize) -> BoxFuture<'static, ()> + Send + Sync + 'static) {
        *self.port.during.lock().unwrap() = Some(Arc::new(Box::new(f)));
    }
    fn counts(&self) -> (usize, usize) {
        (self.port.calls.load(SeqCst), self.unused.load(SeqCst))
    }
    async fn admin(&self) -> PgConnection {
        PgConnection::connect_with(&self.o.db.admin).await.unwrap()
    }
    async fn ende(self) {
        let _ = std::fs::remove_dir_all(&self.o.ablage_dir);
        self.exec.pool.close().await;
        self.o.db.drop().await.unwrap();
    }
}

async fn start() -> I {
    let o = common::open("2026-04-02T09:00:00Z", Some("muster-gmbh")).await;
    let port = Arc::new(Port {
        calls: 0.into(),
        during: Mutex::new(None),
        version: Mutex::new(Some(json!(1))),
        pages: Mutex::new(vec![]),
        fails: false.into(),
    });
    let unused = Arc::new(AtomicUsize::new(0));
    let m = unused.clone();
    let mut exec = o.app.exec.clone();
    exec.services = Arc::new(
        (*exec.services)
            .clone()
            .with(Lesung(port.clone()))
            .with(Entscheidung {
                port: port.clone(),
                schwelle: 0.8,
            })
            .with(Limit::new(4))
            .with(OnUnused(Arc::new(move |_, _, _| {
                m.fetch_add(1, SeqCst);
                Box::pin(async { Ok(()) })
            }))),
    );
    let mut i = I {
        target: Target::Mandant(MandantId(o.vars["mandant"].parse().unwrap())),
        account: o.vars["account"].parse().unwrap(),
        hash: Value::Null,
        o,
        exec,
        port,
        unused,
    };
    i.hash = i.file("application/pdf", "%PDF-1.4\n% ask\n%%EOF\n").await;
    i
}

async fn lock_free(pool: &PgPool, target: Target) -> bool {
    let mut tx = pool.begin().await.unwrap();
    let free: bool = sqlx::query_scalar("select pg_try_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("mandant:{}", target.id()))
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    free
}

/// The guard: while a model port is asked, the chain lock is free and the Command holds no
/// connection.
#[tokio::test(flavor = "multi_thread")]
async fn no_lock_and_no_connection_while_a_port_is_asked() {
    let i = start().await;
    let seen = Arc::new(Mutex::new(vec![]));
    let (s, pool, target) = (seen.clone(), i.exec.pool.clone(), i.target);
    i.during(move |_| {
        let (s, pool) = (s.clone(), pool.clone());
        Box::pin(async move {
            let free = lock_free(&pool, target).await;
            let open: i64 = sqlx::query_scalar(
                "select count(*) from pg_stat_activity where datname = current_database() and state like 'idle in transaction%'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            s.lock().unwrap().push((free, open));
        })
    });
    i.deliver(None).await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, 0)], "the reading");
    i.decide().await.unwrap();
    assert_eq!(*seen.lock().unwrap(), [(true, 0), (true, 0)], "the decision");
    i.ende().await;
}

/// Two deliveries of the same file under one key at the same time, and a retry after: one Beleg,
/// one reading, metered once. Without a key the second is the known duplicate.
#[tokio::test(flavor = "multi_thread")]
async fn slow_concurrent_deliveries_and_a_retry_read_once() {
    for key in [Some("k-1"), None] {
        let i = start().await;
        let pool = i.exec.pool.clone();
        // Long enough that the second asks while the first is being answered.
        i.during(move |_| {
            let pool = pool.clone();
            Box::pin(async move {
                sqlx::query("select pg_sleep(0.3)").execute(&pool).await.unwrap();
            })
        });
        let (a, b) = tokio::join!(i.deliver(key), i.deliver(key));
        let (a, b, c) = (a.unwrap(), b.unwrap(), i.deliver(key).await.unwrap());
        assert_eq!((&a["beleg_id"], &a["beleg_id"]), (&b["beleg_id"], &c["beleg_id"]));
        assert_eq!(i.counts(), (1, 0), "{key:?}");
        i.ende().await;
    }
}

impl I {
    /// This instance with a limit of its own, as another process has.
    fn with_limit(&self, limit: Limit) -> Executor {
        let mut e = self.exec.clone();
        e.services = Arc::new((*e.services).clone().with(limit));
        e
    }
    /// Waits until `n` backends wait for an advisory lock.
    async fn waiting(&self, n: i64) {
        let mut c = self.admin().await;
        let sql = "select count(*) from pg_locks l join pg_database d on d.oid = l.database
                   where d.datname = current_database() and l.locktype = 'advisory' and not l.granted";
        while sqlx::query_scalar::<_, i64>(sql).fetch_one(&mut c).await.unwrap() < n {
            tokio::task::yield_now().await;
        }
    }
    /// The port waits at its `n`th call until the gate opens.
    fn gate(&self, at: usize) -> Arc<tokio::sync::Semaphore> {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let g = gate.clone();
        self.during(move |n| {
            let g = g.clone();
            Box::pin(async move {
                if n == at {
                    let _ = g.acquire().await;
                }
            })
        });
        gate
    }
    async fn asked(&self, n: usize) {
        while self.counts().0 < n {
            tokio::task::yield_now().await;
        }
    }
}

fn spawn(e: &Executor, c: Call) -> tokio::task::JoinHandle<Result<Value, Error>> {
    let e = e.clone();
    tokio::spawn(async move { e.execute(c).await })
}

/// A delivery about to ask while another one of the same file is read and recorded looks again
/// instead of asking.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_question_whose_answer_was_used_meanwhile_is_not_asked() {
    let i = start().await;
    let gate = i.gate(1);
    let deliver = || i.call("beleg.deliver", json!({ "pages": [i.hash] }), None);
    let a = spawn(&i.exec, deliver());
    i.asked(1).await;
    // The second stands before its claim until the first is recorded.
    let mut c = i.admin().await;
    let lock = format!(
        "select pg_advisory_lock(hashtextextended('port_answer:{}', 0))::text",
        i.target.id()
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(lock)).execute(&mut c).await.unwrap();
    let b = spawn(&i.exec, deliver());
    i.waiting(1).await;
    gate.add_permits(1);
    let a = a.await.unwrap().unwrap();
    drop(c);
    let b = b.await.unwrap().unwrap();
    assert_eq!(a["beleg_id"], b["beleg_id"]);
    assert_eq!(i.counts(), (1, 0));
    i.ende().await;
}

/// The final run is refused: nothing of it is recorded, the answer stays. The retry uses it: no
/// second reading, no second metering.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_refused_final_run_keeps_the_answer_for_the_retry() {
    let i = start().await;
    let (admin, hash) = (i.o.db.admin.clone(), i.hash.as_str().unwrap().to_string());
    i.during(move |_| {
        let (admin, hash) = (admin.clone(), hash.clone());
        Box::pin(async move {
            let mut c = PgConnection::connect_with(&admin).await.unwrap();
            sqlx::query("create table weg as select * from datei where hash = decode($1, 'hex')")
                .bind(&hash)
                .execute(&mut c)
                .await
                .unwrap();
            sqlx::raw_sql(
                "alter table datei disable trigger user; delete from datei where hash in (select hash from weg)",
            )
            .execute(&mut c)
            .await
            .unwrap();
        })
    });
    let e = i.deliver(Some("k")).await.unwrap_err();
    assert_eq!(e.code, decuma_commands::Code::Validation, "{e:?}");
    let mut c = i.admin().await;
    sqlx::query("insert into datei select * from weg")
        .execute(&mut c)
        .await
        .unwrap();
    i.deliver(Some("k")).await.unwrap();
    assert_eq!(i.counts(), (1, 0));
    let used: (i64, i64, i64) =
        sqlx::query_as("select count(*), count(used_at), (select count(*) from port_usage) from port_answer")
            .fetch_one(&mut c)
            .await
            .unwrap();
    assert_eq!(used, (1, 1, 0));
    i.ende().await;
}

/// A Command that uses an answer and the job that drops it lock its row before what it cost, so
/// neither waits for the other in a circle.
#[tokio::test(flavor = "multi_thread")]
async fn use_and_drop_lock_the_answer_before_what_it_cost() {
    let i = start().await;
    let admin = i.o.db.admin.clone();
    i.during(move |_| {
        let admin = admin.clone();
        Box::pin(async move {
            let mut c = PgConnection::connect_with(&admin).await.unwrap();
            sqlx::raw_sql(
                "alter table datei disable trigger user; create table weg as select * from datei; delete from datei;",
            )
            .execute(&mut c)
            .await
            .unwrap();
        })
    });
    i.deliver(None).await.unwrap_err();
    let mut c = i.admin().await;
    sqlx::query("insert into datei select * from weg")
        .execute(&mut c)
        .await
        .unwrap();
    let mut holder = i.admin().await;
    let mut tx = holder.begin().await.unwrap();
    sqlx::query("select 1 from port_answer for update")
        .execute(&mut *tx)
        .await
        .unwrap();
    let waiting = async |n: i64| {
        let mut c = i.admin().await;
        let sql =
            "select count(*) from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'";
        while sqlx::query_scalar::<_, i64>(sql).fetch_one(&mut c).await.unwrap() < n {
            tokio::task::yield_now().await;
        }
    };
    // The use first: it is in time, the drop comes when the answer is too old; it passes over a row
    // somebody holds.
    let (e, call) = (
        i.exec.clone(),
        i.call("beleg.deliver", json!({ "pages": [i.hash] }), None),
    );
    let used = tokio::spawn(async move { e.execute(call).await });
    waiting(1).await;
    i.o.clock.set("2026-04-02T10:30:00Z".parse().unwrap());
    assert_eq!(i.exec.drop_unused(i.target).await.unwrap(), 0);
    let kept: Vec<i32> = sqlx::query_scalar("select 1 from port_usage for update nowait")
        .fetch_all(&mut *tx)
        .await
        .expect("neither holds what it cost while the answer is held");
    assert_eq!(kept.len(), 1);
    tx.rollback().await.unwrap();
    used.await.unwrap().unwrap();
    assert_eq!(i.counts(), (1, 0));
    i.ende().await;
}

/// The access of the caller ends while the port is asked: nothing of the Command is recorded; and
/// while he waits for his turn: his document is not sent at all.
#[tokio::test(flavor = "multi_thread")]
async fn slow_an_access_that_ends_during_the_question_records_and_sends_nothing() {
    for limit in [Limit::new(1), Limit::new(4).total(1)] {
        access_ends(limit).await;
    }
}

async fn access_ends(limit: Limit) {
    let i = start().await;
    let exec = i.with_limit(limit);
    let gate = i.gate(1);
    let a = spawn(&exec, i.call("beleg.deliver", json!({ "pages": [i.hash] }), None));
    i.asked(1).await;
    // Held at its look for an answer, which comes after its first run; then it waits for the turn (or
    // has it and waits for a place).
    let mut c = i.admin().await;
    let before: i64 = sqlx::query_scalar("select count(*) from beleg")
        .fetch_one(&mut c)
        .await
        .unwrap();
    let mut lock = i.admin().await;
    let sql = format!(
        "select pg_advisory_lock(hashtextextended('port_answer:{}', 0))::text",
        i.target.id()
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut lock)
        .await
        .unwrap();
    let b = spawn(&exec, i.pdf(1).await);
    i.waiting(1).await;
    drop(lock);
    sqlx::query("update mandant set inhaber_account_id = null")
        .execute(&mut c)
        .await
        .unwrap();
    gate.add_permits(1);
    for r in [a, b] {
        assert_eq!(r.await.unwrap().unwrap_err().code, decuma_commands::Code::NotFound);
    }
    let after: i64 = sqlx::query_scalar("select count(*) from beleg")
        .fetch_one(&mut c)
        .await
        .unwrap();
    assert_eq!((i.counts().0, after), (1, before));
    i.ende().await;
}

/// The places are of all Mandanten and kinds: without one a decision is refused to come again and
/// nobody is asked; one is free once the port has answered, before the answer is even written.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_place_a_decision_comes_again() {
    let mut i = start().await;
    i.exec.services = Arc::new((*i.exec.services).clone().with(Limit::new(4).total(1)));
    let gate = i.gate(1);
    let a = spawn(&i.exec, i.call("beleg.deliver", json!({ "pages": [i.hash] }), None));
    i.asked(1).await;
    let e = i.decide().await.unwrap_err();
    assert!(decuma_commands::ask::busy(&e), "{e:?}");
    assert_eq!(i.counts().0, 1);
    // The answer of the reading waits to be written: its row is held.
    let mut c = i.admin().await;
    let mut held = c.begin().await.unwrap();
    sqlx::query("select id from port_answer where answer is null for update")
        .fetch_all(&mut *held)
        .await
        .unwrap();
    gate.add_permits(1);
    let mut w = i.admin().await;
    let blocked =
        "select count(*) from pg_stat_activity where datname = current_database() and wait_event_type = 'Lock'";
    while sqlx::query_scalar::<_, i64>(blocked).fetch_one(&mut w).await.unwrap() < 1 {
        tokio::task::yield_now().await;
    }
    i.decide().await.unwrap();
    assert_eq!(i.counts().0, 2);
    held.rollback().await.unwrap();
    a.await.unwrap().unwrap();
    i.ende().await;
}

/// What a failed call consumed is not recorded while a deletion of the Mandant may be under way
/// (`lock_questions`), nor is an old answer dropped.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_recorded_or_dropped_while_the_questions_are_locked() {
    let i = start().await;
    i.port.fails.store(true, SeqCst);
    let gate = i.gate(1);
    let t = spawn(&i.exec, i.call("beleg.deliver", json!({ "pages": [i.hash] }), None));
    i.asked(1).await;
    t.abort();
    assert!(t.await.unwrap_err().is_cancelled());
    let mut c = i.admin().await;
    let mut tx = c.begin().await.unwrap();
    decuma_commands::ask::lock_questions(&mut tx, i.target.id())
        .await
        .unwrap();
    gate.add_permits(1);
    i.waiting(1).await;
    let (e, target) = (i.exec.clone(), i.target);
    let dropped = tokio::spawn(async move { e.drop_unused(target).await });
    i.waiting(2).await;
    assert_eq!(i.counts(), (1, 0));
    tx.rollback().await.unwrap();
    dropped.await.unwrap().unwrap();
    for _ in 0..500 {
        if i.counts().1 == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(i.counts(), (1, 1));
    i.ende().await;
}

/// No turn in the time of the Command: a delivery is received unread, a reading asked for by hand is
/// refused and may be repeated; nobody is asked.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_turn_a_delivery_is_received_unread_and_a_reading_again_is_refused() {
    let i = start().await;
    let mut limit = Limit::new(1);
    limit.budget = std::time::Duration::from_millis(300);
    let exec = i.with_limit(limit);
    let gate = i.gate(1);
    let a = spawn(&exec, i.call("beleg.deliver", json!({ "pages": [i.hash] }), None));
    i.asked(1).await;
    let b = exec.execute(i.pdf(1).await).await.unwrap();
    assert_eq!(b["warnings"][0]["code"], "not_read", "{b}");
    let again = i.call("beleg.read_again", json!({ "beleg_id": b["beleg_id"] }), None);
    let e = exec.execute(again).await.unwrap_err();
    assert!(decuma_commands::ask::busy(&e), "{e:?}");
    assert_eq!(i.counts().0, 1);
    gate.add_permits(1);
    a.await.unwrap().unwrap();
    i.ende().await;
}

/// Deliveries that wait for their turn get it in the order they came.
#[tokio::test(flavor = "multi_thread")]
async fn those_who_wait_get_their_turn_in_order() {
    let i = start().await;
    let exec = i.with_limit(Limit::new(1));
    let gate = i.gate(1);
    let first = spawn(&exec, i.call("beleg.deliver", json!({ "pages": [i.hash] }), None));
    i.asked(1).await;
    let key = format!("(hashtextextended('port_answer:{}', 0))::text", i.target.id());
    let (lock, unlock) = (
        format!("select pg_advisory_lock{key}"),
        format!("select pg_advisory_unlock{key}"),
    );
    let mut c = i.admin().await;
    let mut sql = async |q: &String| {
        sqlx::raw_sql(sqlx::AssertSqlSafe(q.clone()))
            .execute(&mut c)
            .await
            .unwrap();
    };
    let (mut waiting, mut order) = (vec![], vec![i.hash.clone()]);
    for k in 0..4 {
        let call = i.pdf(k).await;
        order.push(call.payload["pages"][0].clone());
        // Let through to its look and behind it: in line before the next one comes.
        sql(&lock).await;
        waiting.push(spawn(&exec, call));
        i.waiting(1).await;
        sql(&unlock).await;
        sql(&lock).await;
        sql(&unlock).await;
    }
    gate.add_permits(1);
    first.await.unwrap().unwrap();
    for w in waiting {
        w.await.unwrap().unwrap();
    }
    assert_eq!(json!(*i.port.pages.lock().unwrap()), json!(order));
    i.ende().await;
}

/// Whoever gets the turn of a Command sees what it changed: the turn is given back after the end of
/// the Command, not after its answer.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_turn_is_kept_until_the_command_ended() {
    let i = start().await;
    let exec = i.with_limit(Limit::new(1));
    let gate = i.gate(1);
    let a = spawn(&exec, i.call("beleg.deliver", json!({ "pages": [i.hash] }), None));
    i.asked(1).await;
    let mut c = i.admin().await;
    let mut lock = async |what: &str, name: &str| {
        let sql = format!(
            "select pg_advisory_{what}(hashtextextended('{name}:{}', 0))::text",
            i.target.id()
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&mut c).await.unwrap();
    };
    // The second through its look and behind it: in line for the turn.
    lock("lock", "port_answer").await;
    let b = spawn(&exec, i.pdf(1).await);
    i.waiting(1).await;
    lock("unlock", "port_answer").await;
    lock("lock", "port_answer").await;
    lock("unlock", "port_answer").await;
    // The first has its answer and waits to be recorded: the second does not run meanwhile.
    lock("lock", "mandant").await;
    gate.add_permits(1);
    i.waiting(1).await;
    let more = tokio::time::timeout(std::time::Duration::from_millis(700), i.waiting(2)).await;
    assert!(more.is_err(), "the second has the turn");
    lock("unlock", "mandant").await;
    a.await.unwrap().unwrap();
    b.await.unwrap().unwrap();
    assert_eq!(i.counts().0, 2);
    i.ende().await;
}

/// Two processes ask for the same Mandant: the limit holds over both.
#[tokio::test(flavor = "multi_thread")]
async fn the_limit_holds_across_processes() {
    let i = start().await;
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (m, pool) = (most.clone(), i.exec.pool.clone());
    i.during(move |_| {
        let (n, m, pool) = (now.clone(), m.clone(), pool.clone());
        Box::pin(async move {
            m.fetch_max(n.fetch_add(1, SeqCst) + 1, SeqCst);
            sqlx::query("select pg_sleep(0.3)").execute(&pool).await.unwrap();
            n.fetch_sub(1, SeqCst);
        })
    });
    let (one, two) = (i.with_limit(Limit::new(1)), i.with_limit(Limit::new(1)));
    let (a, b) = (i.pdf(1).await, i.pdf(2).await);
    let (a, b) = tokio::join!(one.execute(a), two.execute(b));
    a.unwrap();
    b.unwrap();
    assert_eq!((most.load(SeqCst), i.counts().0), (1, 2));
    i.ende().await;
}

/// A decision asked by the dispatcher: no transaction waits for the port. With no place the delivery
/// ends at once, to come again, and keeps no other Event.
#[tokio::test(flavor = "multi_thread")]
async fn the_dispatcher_holds_no_transaction_while_a_decision_is_asked() {
    let i = start().await;
    let dispatcher = decuma_commands::outbox::Dispatcher::new(
        i.exec.pool.clone(),
        i.o.clock.clone(),
        vec![Arc::new(decuma_arbeit::entscheidung::Entscheider {
            exec: i.exec.clone(),
        })],
    );
    // A decision refused as busy is no failure: with a single attempt allowed it is not given up.
    let mut dispatcher = dispatcher;
    dispatcher.max_failures = 1;
    let mut c = i.admin().await;
    // Four questions of another process.
    sqlx::query(
        "insert into port_answer (mandant_id, id, kind, key, question, asked_at, claimed_until)
         select $1, gen_random_uuid(), 'decision', decode(to_hex(n + 16), 'hex'), '{}', now(), '2027-01-01'
           from generate_series(1, 4) n",
    )
    .bind(i.target.id())
    .execute(&mut c)
    .await
    .unwrap();
    let once = tokio::time::timeout(std::time::Duration::from_secs(20), dispatcher.run_once());
    once.await.expect("does not wait for a place").unwrap();
    assert_eq!(i.counts().0, 0);
    let (dead, failures): (i64, i32) = sqlx::query_as(
        "select (select count(*) from dead_letter), (select failures from consumer_cursor where consumer = 'entscheidung')",
    )
    .fetch_one(&mut c)
    .await
    .unwrap();
    assert_eq!((dead, failures), (0, 0), "comes again, not given up");
    sqlx::query("delete from port_answer").execute(&mut c).await.unwrap();
    let (seen, pool) = (Arc::new(Mutex::new(vec![])), i.exec.pool.clone());
    let s = seen.clone();
    i.during(move |_| {
        let (s, pool) = (s.clone(), pool.clone());
        Box::pin(async move {
            let open: i64 = sqlx::query_scalar(
                "select count(*) from pg_stat_activity where datname = current_database() and state like 'idle in transaction%'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            s.lock().unwrap().push(open);
        })
    });
    i.o.clock.set("2026-04-02T09:10:00Z".parse().unwrap());
    dispatcher.run_once().await.unwrap();
    let all = seen.lock().unwrap().drain(..).collect::<Vec<_>>();
    assert!(!all.is_empty() && all.iter().all(|n| *n == 0), "{all:?}");

    // The same for a reading question opened beside a case: its decision waits for the chain lock of
    // the Mandant, held here, and meanwhile no transaction of the dispatcher is open.
    let xml = include_str!("../../../tests/fixtures/e-rechnung/rechnung-ubl.xml");
    let h = i.file("application/xml", xml).await;
    let r = i
        .exec
        .execute(i.call("beleg.deliver", json!({ "pages": [h] }), None))
        .await
        .unwrap();
    let case = r["case_id"]
        .as_str()
        .unwrap_or_else(|| panic!("{r}"))
        .parse::<Uuid>()
        .unwrap();
    let q = Uuid::new_v4();
    sqlx::query(
        "with s as (select max(seq) as seq from event where mandant_id = $1)
         update consumer_cursor set delivered_seq = s.seq, failures = 0, next_attempt_at = null
           from s where mandant_id = $1 and consumer = 'entscheidung'",
    )
    .bind(i.target.id())
    .execute(&mut c)
    .await
    .unwrap();
    sqlx::query(
        "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am)
         values ($1, $2, $3, $4, '[]', 'offen', now())",
    )
    .bind(i.target.id())
    .bind(q)
    .bind(case)
    .bind(decuma_buchhaltung::reading::QUESTION)
    .execute(&mut c)
    .await
    .unwrap();
    sqlx::query(
        "insert into event (mandant_id, seq, id, type, payload, at, log_seq)
         select $1, max(seq) + 1, gen_random_uuid(), 'question.opened', $2, now(),
                (select max(seq) from command_log where mandant_id = $1)
           from event where mandant_id = $1",
    )
    .bind(i.target.id())
    .bind(json!({ "art": decuma_buchhaltung::reading::QUESTION, "rueckfrage_id": q, "vorgang_id": case }))
    .execute(&mut c)
    .await
    .unwrap();
    sqlx::query(
        "insert into pending_event (scope, id) values ('mandant', $1)
         on conflict (scope, id) do update set version = pending_event.version + 1",
    )
    .bind(i.target.id())
    .execute(&mut c)
    .await
    .unwrap();
    let chain = format!("mandant:{}", i.target.id());
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(&chain)
        .execute(&mut c)
        .await
        .unwrap();
    let d = tokio::spawn(async move { dispatcher.run_once().await });
    i.waiting(1).await;
    let open: i64 = sqlx::query_scalar(
        "select count(*) from pg_stat_activity where datname = current_database() and state like 'idle in transaction%'",
    )
    .fetch_one(&mut c)
    .await
    .unwrap();
    sqlx::query("select pg_advisory_unlock(hashtextextended($1, 0))")
        .bind(&chain)
        .execute(&mut c)
        .await
        .unwrap();
    d.await.unwrap().unwrap();
    assert_eq!(
        open, 0,
        "the decision of a question.opened waits with no transaction open"
    );
    i.ende().await;
}

/// A kept answer belongs to the version of the port that gave it: another version asks again; a port
/// that never answers (switched off) neither uses it nor loses what it cost.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_kept_answer_is_used_under_the_version_that_gave_it() {
    let i = start().await;
    let mut c = i.admin().await;
    // The final run of a decision fails.
    sqlx::raw_sql(
        "create function kaputt() returns trigger language plpgsql as $$ begin raise exception 'test'; end $$;
         create trigger kaputt before update on rueckfrage for each row execute function kaputt();",
    )
    .execute(&mut c)
    .await
    .unwrap();
    i.decide().await.unwrap_err();
    sqlx::raw_sql("drop trigger kaputt on rueckfrage")
        .execute(&mut c)
        .await
        .unwrap();
    let kept = async || -> (i64, i64) {
        sqlx::query_as(
            "select (select count(*) from port_answer where used_at is null), (select count(*) from port_usage)",
        )
        .fetch_one(&mut i.admin().await)
        .await
        .unwrap()
    };
    assert_eq!((i.counts().0, kept().await), (1, (1, 1)));
    *i.port.version.lock().unwrap() = None;
    i.decide().await.unwrap();
    assert_eq!((i.counts().0, kept().await), (1, (1, 1)), "no answer, no loss");
    sqlx::query("update rueckfrage set bezug = bezug - 'entschieden'")
        .execute(&mut c)
        .await
        .unwrap();
    *i.port.version.lock().unwrap() = Some(json!(2));
    i.decide().await.unwrap();
    assert_eq!((i.counts().0, kept().await), (2, (1, 1)), "asked again");
    i.ende().await;
}

/// What an answer nobody used yet cost: in no table with a `mandant_id` (so in no export), for no
/// other Mandant to see, and gone with the Mandant.
#[tokio::test(flavor = "multi_thread")]
async fn what_an_unused_answer_cost_is_no_row_of_the_mandant_and_goes_with_him() {
    let i = start().await;
    let admin = i.o.db.admin.clone();
    i.during(move |_| {
        let admin = admin.clone();
        Box::pin(async move {
            let mut c = PgConnection::connect_with(&admin).await.unwrap();
            sqlx::raw_sql("alter table datei disable trigger user; delete from datei;")
                .execute(&mut c)
                .await
                .unwrap();
        })
    });
    i.deliver(None).await.unwrap_err();
    let mut c = i.admin().await;
    let tables: Vec<String> = sqlx::query_scalar(
        "select table_name::text from information_schema.columns where table_schema = 'public' and column_name = 'mandant_id'",
    )
    .fetch_all(&mut c)
    .await
    .unwrap();
    assert!(tables.iter().any(|t| t == "port_answer") && tables.len() > 50);
    for t in tables {
        let sql = format!("select count(*) from {t} x where row_to_json(x)::text like '%figure-4711%'");
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(&mut c)
            .await
            .unwrap();
        assert_eq!(n, 0, "{t}");
    }
    let visible = |target| {
        let pool = i.exec.pool.clone();
        async move {
            let mut tx = decuma_commands::begin(&pool, target).await.unwrap();
            let n: i64 = sqlx::query_scalar("select count(*) from port_usage")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            n
        }
    };
    let other = Target::Mandant(MandantId(Uuid::new_v4()));
    assert_eq!((visible(i.target).await, visible(other).await), (1, 0));
    let mut tx = decuma_commands::begin(&i.exec.pool, i.target).await.unwrap();
    sqlx::query("select decuma_delete('mandant', $1, '{}', now())")
        .bind(i.target.id())
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let left: i64 = sqlx::query_scalar("select count(*) from port_usage")
        .fetch_one(&mut c)
        .await
        .unwrap();
    assert_eq!(left, 0);
    i.ende().await;
}

/// What the question rests on changes during the reading: it is asked again, with the new state.
/// A state that changes every time ends in an unread Beleg, not in an endless Command.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_changed_state_asks_again_and_is_bounded() {
    let i = start().await;
    let (admin, forever) = (
        i.o.db.admin.clone(),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    );
    let f = forever.clone();
    i.during(move |n| {
        let (admin, f) = (admin.clone(), f.clone());
        Box::pin(async move {
            if n == 1 || f.load(SeqCst) {
                let mut c = PgConnection::connect_with(&admin).await.unwrap();
                sqlx::query("update mandant set anzeigename = $1")
                    .bind(format!("Muster {n} GmbH"))
                    .execute(&mut c)
                    .await
                    .unwrap();
            }
        })
    });
    i.deliver(None).await.unwrap();
    assert_eq!(i.counts(), (2, 0));
    // The answer to the state that was: kept while it may be used, dropped once too old, once.
    assert_eq!(i.exec.drop_unused(i.target).await.unwrap(), 0);
    i.o.clock.set("2026-04-02T10:30:00Z".parse().unwrap());
    assert_eq!(i.exec.drop_unused(i.target).await.unwrap(), 1);
    assert_eq!(i.exec.drop_unused(i.target).await.unwrap(), 0);
    assert_eq!(i.counts(), (2, 1));
    i.ende().await;

    let i = start().await;
    forever.store(true, SeqCst);
    let (admin, f) = (i.o.db.admin.clone(), forever);
    i.during(move |n| {
        let admin = admin.clone();
        assert!(f.load(SeqCst));
        Box::pin(async move {
            let mut c = PgConnection::connect_with(&admin).await.unwrap();
            sqlx::query("update mandant set anzeigename = $1")
                .bind(format!("Muster {n} GmbH"))
                .execute(&mut c)
                .await
                .unwrap();
        })
    });
    let r = i.deliver(None).await.unwrap();
    assert_eq!(r["warnings"][0]["code"], "not_read", "{r}");
    assert_eq!(i.counts().0, decuma_commands::ask::MAX_SAME);
    i.ende().await;
}

/// What a failed call consumed is recorded once, whatever becomes of its Command: used by it (then
/// it is the Command's), refused, or a newer question took its place.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_failed_call_consumed_is_not_lost() {
    let i = start().await;
    i.port.fails.store(true, SeqCst);
    i.deliver(None).await.unwrap();
    assert_eq!(i.counts(), (1, 0), "used by the Command");

    let i = {
        i.ende().await;
        start().await
    };
    i.port.fails.store(true, SeqCst);
    let admin = i.o.db.admin.clone();
    i.during(move |n| {
        let admin = admin.clone();
        Box::pin(async move {
            let mut c = PgConnection::connect_with(&admin).await.unwrap();
            sqlx::query("update mandant set anzeigename = $1")
                .bind(format!("Muster {n} GmbH"))
                .execute(&mut c)
                .await
                .unwrap();
        })
    });
    i.deliver(None).await.unwrap();
    assert_eq!(i.counts(), (2, 2), "a newer question, then none");
    i.ende().await;
}

/// The caller hangs up while the port is asked: an answer is kept and the next one uses it; what a
/// failed call consumed is recorded. The turn is free again.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_caller_who_hangs_up_loses_no_answer_and_no_figure() {
    for fails in [false, true] {
        let mut i = start().await;
        i.exec.services = Arc::new((*i.exec.services).clone().with(Limit::new(1)));
        i.port.fails.store(fails, SeqCst);
        let gate = i.gate(1);
        let t = spawn(&i.exec, i.call("beleg.deliver", json!({ "pages": [i.hash] }), None));
        i.asked(1).await;
        t.abort();
        assert!(t.await.unwrap_err().is_cancelled());
        gate.add_permits(1);
        // Over when the claim is gone or answered.
        let mut c = i.admin().await;
        let open = "select count(*) from port_answer where answer is null";
        while sqlx::query_scalar::<_, i64>(open).fetch_one(&mut c).await.unwrap() > 0 {
            tokio::task::yield_now().await;
        }
        for _ in 0..500 {
            if i.counts().1 == usize::from(fails) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(i.counts(), (1, usize::from(fails)));
        i.port.fails.store(false, SeqCst);
        i.deliver(None).await.unwrap();
        assert_eq!(i.counts().0, if fails { 2 } else { 1 });
        i.ende().await;
    }
}

/// A process that died while asking: its claim expires and the question is asked once more.
#[tokio::test(flavor = "multi_thread")]
async fn slow_a_dead_claim_is_taken_over() {
    let i = start().await;
    let e = i.exec.clone();
    let call = i.call("beleg.deliver", json!({ "pages": [i.hash] }), None);
    i.during(|n| {
        Box::pin(async move {
            if n == 1 {
                std::future::pending::<()>().await;
            }
        })
    });
    // Dies after the claim, before the answer.
    let t = tokio::spawn(async move { e.execute(call).await });
    while i.counts().0 == 0 {
        tokio::task::yield_now().await;
    }
    t.abort();
    i.o.clock.set("2026-04-02T09:02:00Z".parse().unwrap());
    i.deliver(None).await.unwrap();
    assert_eq!(i.counts(), (2, 0));
    i.ende().await;
}

/// At the limit a further question of the kind waits for a free place, holding nothing; a question
/// of the other kind does not wait for it.
#[tokio::test(flavor = "multi_thread")]
async fn slow_at_most_the_limit_of_a_kind_is_asked_at_the_same_time() {
    let mut i = start().await;
    i.exec.services = Arc::new((*i.exec.services).clone().with(Limit::new(1)));
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (n, m, pool) = (now, most.clone(), i.exec.pool.clone());
    i.during(move |_| {
        let (n, m, pool) = (n.clone(), m.clone(), pool.clone());
        Box::pin(async move {
            m.fetch_max(n.fetch_add(1, SeqCst) + 1, SeqCst);
            sqlx::query("select pg_sleep(0.3)").execute(&pool).await.unwrap();
            n.fetch_sub(1, SeqCst);
        })
    });
    let mut calls = vec![];
    for k in 0..3 {
        calls.push(i.pdf(k).await);
    }
    let r = futures_util::future::join_all(calls.into_iter().map(|c| i.exec.execute(c))).await;
    assert!(r.iter().all(Result::is_ok), "{r:?}");
    assert_eq!((most.load(SeqCst), i.counts().0), (1, 3));

    // A reading that ends only after the decision.
    let decided = Arc::new(tokio::sync::Semaphore::new(0));
    let (d, reads) = (decided.clone(), Arc::new(AtomicUsize::new(0)));
    let started = reads.clone();
    i.during(move |n| {
        let (d, s) = (d.clone(), started.clone());
        Box::pin(async move {
            if n == 4 {
                s.store(1, SeqCst);
                let _ = d.acquire().await;
            }
        })
    });
    let c = i.pdf(9).await;
    let (a, b) = tokio::join!(i.exec.execute(c), async {
        while reads.load(SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        let b = i.decide().await;
        decided.add_permits(1);
        b
    });
    a.unwrap();
    b.unwrap();
    i.ende().await;
}

/// Counts the statements the Commands of this thread send (sqlx logs each) and the runs of the
/// last one.
#[derive(Clone, Default)]
struct Work(Arc<AtomicUsize>, Arc<AtomicUsize>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Work {
    fn on_event(&self, e: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if e.metadata().target() == "sqlx::query" {
            self.0.fetch_add(1, SeqCst);
        }
        e.record(&mut |f: &tracing::field::Field, v: &dyn std::fmt::Debug| {
            if f.name() == "runs" {
                self.1.store(format!("{v:?}").parse().unwrap(), SeqCst);
            }
        });
    }
}

/// What a delivery costs the database, counted: a file that is read runs the handler twice (the
/// file and the question in one wait), so does one that carries its data, which asks nobody; a
/// further delivery that waits its turn costs one run more, however long it waits.
#[tokio::test]
async fn slow_a_delivery_runs_twice_and_a_waiting_one_three_times() {
    use tracing_subscriber::layer::SubscriberExt;
    let mut i = start().await;
    i.exec.services = Arc::new((*i.exec.services).clone().with(Limit::new(1)));
    let w = Work::default();
    // A second subscriber: with one only, a callsite first met on another test's thread stays off.
    let _second = tracing::Dispatch::new(tracing_subscriber::registry());
    let _g = tracing::subscriber::set_default(tracing_subscriber::registry().with(w.clone()));
    let mut cost = vec![];
    for k in 0..2 {
        let c = i.pdf(k).await;
        w.0.store(0, SeqCst);
        i.exec.execute(c).await.unwrap();
        cost.push((w.1.load(SeqCst), w.0.load(SeqCst)));
    }
    let (runs, statements) = cost[1];
    assert_eq!((runs, i.counts().0), (2, 2));
    assert!(statements <= MAX_STATEMENTS, "{statements} statements");

    // The same however long it waits: in line, not in a loop.
    let mut waits = vec![];
    for (k, secs) in [(2, "0.5"), (4, "2")] {
        let (pool, sql) = (i.exec.pool.clone(), format!("select pg_sleep({secs})"));
        i.during(move |_| {
            let (pool, sql) = (pool.clone(), sql.clone());
            Box::pin(async move {
                sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&pool).await.unwrap();
            })
        });
        let (a, b) = (i.pdf(k).await, i.pdf(k + 1).await);
        w.0.store(0, SeqCst);
        let (a, b) = tokio::join!(i.exec.execute(a), i.exec.execute(b));
        a.unwrap();
        b.unwrap();
        // The second to end is the one that waited.
        waits.push((w.1.load(SeqCst), w.0.load(SeqCst)));
    }
    assert_eq!(waits[0], waits[1]);
    assert_eq!(waits[0].0, 3, "runs of the one that waited");
    // The sleeps of the port are statements too.
    assert!(
        waits[0].1 <= 2 * (statements + 1) + MAX_WAITING,
        "{waits:?}, {statements} without waiting"
    );
    *i.port.during.lock().unwrap() = None;

    let asked = i.counts().0;
    let xml = include_str!("../../../tests/fixtures/e-rechnung/rechnung-ubl.xml");
    let h = i.file("application/xml", xml).await;
    let c = i.call("beleg.deliver", json!({ "pages": [h] }), None);
    let r = i.exec.execute(c).await.unwrap();
    assert!(!r["belegdaten"].is_null(), "{r}");
    assert_eq!((w.1.load(SeqCst), i.counts().0), (2, asked));
    drop(_g);
    i.ende().await;
}
