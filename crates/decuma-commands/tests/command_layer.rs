//! Foundation 2: command layer against a local instance. Needs DECUMA_DEV_POSTGRES_URL.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

use decuma_commands::outbox::{Consumer, Dispatcher, Event};
use decuma_commands::*;
use decuma_core::{AccountId, Betrag, Clock, MandantId, SettableClock, Uuid};
use decuma_store::DevDatabase;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Connection, Executor as _, PgConnection};

const SECRET: &str = "Geheim-4711-Muster";

// ---------- sample Commands ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Buchen {
    #[serde(rename = "amount")]
    betrag: Betrag,
    text: String,
    #[serde(default)]
    scheitern: bool,
    #[serde(default)]
    secret: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct Gebucht {
    #[serde(rename = "number")]
    nummer: i64,
    secret: Option<String>,
}

struct BeispielBuchen;
impl Command for BeispielBuchen {
    const NAME: &'static str = "beispiel.buchen";
    const DESCRIPTION: &'static str = "Sample ledger write.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["secret"];
    type Payload = Buchen;
    type Output = Gebucht;
    async fn handle(p: Buchen, ctx: &mut Ctx) -> Result<Gebucht, Error> {
        let mandant = ctx.target.id();
        let nummer: i64 = sqlx::query_scalar(
            "insert into beispiel_buchung (mandant_id, betrag, text) values ($1, $2, $3) returning nummer",
        )
        .bind(mandant)
        .bind(p.betrag)
        .bind(&p.text)
        .fetch_one(ctx.db())
        .await?;
        ctx.emit("beispiel.gebucht", json!({ "number": nummer }));
        if p.scheitern {
            return Err(Error::new(Code::Conflict, "handler failed on purpose"));
        }
        Ok(Gebucht {
            nummer,
            secret: p.secret,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Leer {}

struct BeispielVertraulich;
impl Command for BeispielVertraulich {
    const NAME: &'static str = "beispiel.vertraulich";
    const DESCRIPTION: &'static str = "Sample Command for the human Inhaber only.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({}))
    }
}

struct BeispielKonto;
impl Command for BeispielKonto {
    const NAME: &'static str = "beispiel.konto";
    const DESCRIPTION: &'static str = "Sample Command in Account scope.";
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({ "ok": true }))
    }
}

struct BeispielInstallation;
impl Command for BeispielInstallation {
    const NAME: &'static str = "beispiel.installation";
    const DESCRIPTION: &'static str = "Sample Command run by the installation only.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const RUN_BY: RunBy = RunBy::Installation;
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({ "lief": true }))
    }
}

/// A query run by the installation only, with no guard of its own in the handler.
struct BeispielInstallationAbfrage;
impl Command for BeispielInstallationAbfrage {
    const NAME: &'static str = "beispiel.installation_abfrage";
    const DESCRIPTION: &'static str = "Sample query run by the installation only.";
    const KIND: Kind = Kind::Query;
    const RUN_BY: RunBy = RunBy::Installation;
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({ "lief": true }))
    }
}

/// Runs `beispiel.installation` inside itself (Ctx::ausfuehren).
struct BeispielInnen;
impl Command for BeispielInnen {
    const NAME: &'static str = "beispiel.innen";
    const DESCRIPTION: &'static str = "Sample Command that runs another inside.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Value, Error> {
        ctx.ausfuehren("beispiel.installation", json!({}), None).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Frei {
    data: Value,
}

/// Takes any JSON; `data.inner` (text) is passed as a number to the same Command inside itself.
struct BeispielFrei;
impl Command for BeispielFrei {
    const NAME: &'static str = "beispiel.frei";
    const DESCRIPTION: &'static str = "Sample Command with a free payload.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Frei;
    type Output = Value;
    async fn handle(p: Frei, ctx: &mut Ctx) -> Result<Value, Error> {
        match p.data["inner"].as_str() {
            Some(n) => {
                let n: i64 = n.parse().unwrap();
                ctx.ausfuehren("beispiel.frei", json!({ "data": { "n": n } }), None)
                    .await
            }
            None => Ok(json!({})),
        }
    }
}

/// Whether the Actor could run `beispiel.buchen` here (Ctx::darf).
struct BeispielDarf;
impl Command for BeispielDarf {
    const NAME: &'static str = "beispiel.darf";
    const DESCRIPTION: &'static str = "Sample Command that asks whether another could run.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Leer;
    type Output = bool;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<bool, Error> {
        ctx.darf("beispiel.buchen").await
    }
}

/// A critical Command (ADR 0036).
struct BeispielKritisch;
impl Command for BeispielKritisch {
    const NAME: &'static str = "beispiel.kritisch";
    const DESCRIPTION: &'static str = "Sample Command that needs the second factor.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const ZWEITER_FAKTOR: bool = true;
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({ "ok": true }))
    }
}

/// A read-only Command whose output is the effect (an export).
struct BeispielLesen;
impl Command for BeispielLesen {
    const NAME: &'static str = "beispiel.lesen";
    const DESCRIPTION: &'static str = "Sample read-only Command.";
    const READ_ONLY: bool = true;
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({ "export": "alle Zeilen" }))
    }
}

/// A query over both Mandanten, like the Kanzlei list: it switches `ctx.target` and memoises a
/// value per Mandant.
struct BeispielMemo;
impl Command for BeispielMemo {
    const NAME: &'static str = "beispiel.memo";
    const DESCRIPTION: &'static str = "Sample query that switches its target.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = Vec<String>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<String>, Error> {
        let mut out = vec![];
        for m in [A, B] {
            ctx.target = Target::Mandant(m);
            if ctx.memo::<String>("stand").is_none() {
                ctx.memo_put("stand".into(), m.to_string());
            }
            out.push((*ctx.memo::<String>("stand").unwrap()).clone());
        }
        Ok(out)
    }
}

/// A question to a port that answers with `n`; its calls are counted by `text`.
fn fragt(text: String, n: usize) -> ask::Asking {
    ask::Asking {
        question: ask::Question {
            kind: "sample",
            about: json!([text, n]),
            facts: json!({}),
            version: json!({ "model": SECRET }),
            busy: ask::Busy::WaitThenRefuse,
        },
        out_of_time: json!("late"),
        port: Box::new(move || {
            *PORT_CALLS.lock().unwrap().entry(text).or_default() += 1;
            Box::pin(async move {
                Ok(ask::Reply {
                    answer: Ok(json!(n)),
                    metering: Some(json!({ "cost": 1 })),
                })
            })
        }),
    }
}

/// Asks 30 questions at once.
struct BeispielViele;
impl Command for BeispielViele {
    const NAME: &'static str = "beispiel.viele";
    const DESCRIPTION: &'static str = "Sample Command that asks many questions.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Value, Error> {
        *PORT_CALLS.lock().unwrap().entry("runs".into()).or_default() += 1;
        let a = ctx.ask_all((0..30).map(|n| fragt("many".into(), n)).collect()).await?;
        let a: Result<Vec<Value>, Value> = a.into_iter().collect();
        Ok(json!([a.unwrap_or_default(), ctx.take_metering().len()]))
    }
}

/// Asks two questions at once; refused after the answers while `scheitern`.
struct BeispielZwei;
impl Command for BeispielZwei {
    const NAME: &'static str = "beispiel.zwei";
    const DESCRIPTION: &'static str = "Sample Command that asks two questions.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Buchen;
    type Output = usize;
    async fn handle(p: Buchen, ctx: &mut Ctx) -> Result<usize, Error> {
        for a in ctx.ask_all((0..2).map(|n| fragt(p.text.clone(), n)).collect()).await? {
            a.map_err(|e| internal(e.to_string()))?;
        }
        if p.scheitern {
            return Err(Error::new(Code::Conflict, "handler failed on purpose"));
        }
        Ok(ctx.take_metering().len())
    }
}

/// Reads a file that takes long and asks in the same wait.
struct BeispielDatei;
impl Command for BeispielDatei {
    const NAME: &'static str = "beispiel.datei";
    const DESCRIPTION: &'static str = "Sample Command that reads a slow file.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Leer;
    type Output = usize;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<usize, Error> {
        let file: ask::Fetch<u8> = Box::new(|| {
            Box::pin(async {
                tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
                Ok(1)
            })
        });
        let f = ctx.fetch(vec![("f".into(), file)], |_| false).await;
        if !ctx.awaits_files() {
            f?;
        }
        // The run in which the question is put: with it, asked.
        let runs = PORT_CALLS
            .lock()
            .unwrap()
            .entry("file runs".into())
            .or_default()
            .to_owned();
        PORT_CALLS.lock().unwrap().insert("file runs".into(), runs + 1);
        ctx.ask(fragt("file".into(), runs))
            .await?
            .map_err(|e| internal(e.to_string()))?;
        Ok(runs)
    }
}

/// Asks a port, writes what it got and passes over an error (a caller that swallows it); refused
/// after the answer while `scheitern`.
struct BeispielFragen;
static PORT_CALLS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());
impl Command for BeispielFragen {
    const NAME: &'static str = "beispiel.fragen";
    const DESCRIPTION: &'static str = "Sample Command that asks a port and swallows an error.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Buchen;
    type Output = Value;
    async fn handle(p: Buchen, ctx: &mut Ctx) -> Result<Value, Error> {
        let text = p.text.clone();
        let a = ctx.ask(fragt(text, 0)).await;
        let got = if a.is_ok() { "answered" } else { "swallowed" };
        sqlx::query("insert into beispiel_buchung (mandant_id, betrag, text) values ($1, $2, $3)")
            .bind(ctx.target.id())
            .bind(p.betrag)
            .bind(got)
            .execute(ctx.db())
            .await?;
        ctx.emit("beispiel.gefragt", json!({ "got": got }));
        if p.scheitern {
            return Err(Error::new(Code::Conflict, "handler failed on purpose"));
        }
        Ok(json!(got))
    }
}

/// Allows everything for everyone; only a human is the Inhaber.
struct AllowAll;
impl Policy for AllowAll {
    fn admit<'a>(&'a self, d: &'a mut PgConnection, a: &'a Actor, t: Target) -> BoxFuture<'a, Result<Access, Error>> {
        HumansOnly.admit(d, a, t)
    }
    fn decide<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
        _: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        Box::pin(async { Ok(Decision::Allow) })
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }
    fn limit<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

/// Lets an Agent act only for the origin `lauf-1` (an approval bound to one process of a caller)
/// and keeps the Command and origin of every decision.
#[derive(Default)]
struct Herkunft(Mutex<Vec<(&'static str, Option<String>)>>);
impl Policy for Herkunft {
    fn admit<'a>(&'a self, d: &'a mut PgConnection, a: &'a Actor, t: Target) -> BoxFuture<'a, Result<Access, Error>> {
        HumansOnly.admit(d, a, t)
    }
    fn decide<'a>(
        &'a self,
        _: &'a mut PgConnection,
        a: &'a Actor,
        _: Target,
        e: &'a Entry,
        _: &'a serde_json::Value,
        o: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        let id = o.map(|o| o.id.clone());
        self.0.lock().unwrap().push((e.name, id.clone()));
        let d = if !matches!(a, Actor::Agent { .. }) || id.as_deref() == Some("lauf-1") {
            Decision::Allow
        } else {
            Decision::AskHuman
        };
        Box::pin(async move { Ok(d) })
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }
    fn limit<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

// ---------- harness ----------

static LOG: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();

struct Buf(Arc<Mutex<Vec<u8>>>);
impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Captures the server log of the whole test run at the most verbose level.
fn server_log() -> Arc<Mutex<Vec<u8>>> {
    LOG.get_or_init(|| {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let b = buf.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || Buf(b.clone()))
            .init();
        buf
    })
    .clone()
}

const A: MandantId = MandantId(Uuid::from_u128(0xa));
const B: MandantId = MandantId(Uuid::from_u128(0xb));
const KONTO: AccountId = AccountId(Uuid::from_u128(0xc));

struct H {
    db: DevDatabase,
    exec: Executor,
    clock: Arc<SettableClock>,
    admin: PgConnection,
}

async fn setup(policy: Arc<dyn Policy>) -> H {
    server_log();
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").expect("DECUMA_DEV_POSTGRES_URL"))
        .await
        .unwrap();
    let mut admin = PgConnection::connect_with(&db.admin).await.unwrap();
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "set role decuma_owner;
             create table beispiel_buchung (nummer bigserial primary key, mandant_id uuid not null references mandant, betrag numeric not null, text text not null);
             select decuma_mandant_table('beispiel_buchung');
             grant usage on sequence beispiel_buchung_nummer_seq to decuma_app;
             reset role;
             insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart)
               values ('{}', 'Muster GmbH', now(), 'juristische_person'), ('{}', 'Beispiel KG', now(), 'personengesellschaft');",
            A, B
        )))
        .await
        .unwrap();
    let clock = Arc::new(SettableClock::new("2026-01-10T09:00:00Z".parse().unwrap()));
    let mut entries = commands();
    entries.extend([
        entry::<BeispielBuchen>(),
        entry::<BeispielVertraulich>(),
        entry::<BeispielKonto>(),
        entry::<BeispielInstallation>(),
        entry::<BeispielInstallationAbfrage>(),
        entry::<BeispielInnen>(),
        entry::<BeispielFrei>(),
        entry::<BeispielDarf>(),
        entry::<BeispielKritisch>(),
        entry::<BeispielLesen>(),
        entry::<BeispielMemo>(),
        entry::<BeispielFragen>(),
        entry::<BeispielViele>(),
        entry::<BeispielDatei>(),
        entry::<BeispielZwei>(),
    ]);
    let exec = Executor {
        registry: Arc::new(Registry::new(entries, &[], &[])),
        pool: decuma_store::connect_with(db.app.clone()).await.unwrap(),
        clock: clock.clone(),
        policy,
        services: Arc::new(
            Services::default()
                .with(DryRunServices(|s| s.clone()))
                .with(ask::Limit::new(4)),
        ),
    };
    H { db, exec, clock, admin }
}

fn human() -> Actor {
    Actor::Human { account_id: KONTO }
}

fn call(actor: Actor, target: Target, name: &str, payload: Value) -> Call {
    Call {
        actor,
        session: None,
        address: None,
        sprache: Default::default(),
        target,
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: Some("Test".into()),
        origin: None,
    }
}

fn buchen(mandant: MandantId, betrag: &str) -> Call {
    call(
        human(),
        Target::Mandant(mandant),
        "beispiel.buchen",
        json!({ "amount": betrag, "text": "Büromaterial" }),
    )
}

async fn count(h: &mut H, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_string()))
        .fetch_one(&mut h.admin)
        .await
        .unwrap()
}

async fn verify(h: &H, target: Target) -> Value {
    h.exec
        .query(call(
            human(),
            target,
            if matches!(target, Target::Mandant(_)) {
                "history.check"
            } else {
                "account.history.check"
            },
            json!({}),
        ))
        .await
        .unwrap()
}

// ---------- tests ----------

#[tokio::test]
async fn idempotency_key_runs_the_handler_once_and_refuses_another_payload() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    let mut c = buchen(A, "100.00");
    c.idempotency_key = Some("k1".into());
    let first = h.exec.execute(c.clone()).await.unwrap();
    let mut second = h.exec.execute(c.clone()).await.unwrap();
    let w = second.as_object_mut().unwrap().remove("warnings").unwrap();
    assert_eq!(
        (first, w[0]["code"].as_str()),
        (second, Some("dublette")),
        "the first result, marked"
    );
    assert_eq!(count(&mut h, "select count(*) from beispiel_buchung").await, 1);
    c.payload = json!({ "amount": "200.00", "text": "Büromaterial" });
    assert_eq!(
        h.exec.execute(c.clone()).await.unwrap_err().code,
        Code::IdempotencyConflict
    );
    // A secret field is redacted in the log, yet another secret under the same key is another payload.
    c.idempotency_key = Some("k2".into());
    c.payload = json!({ "amount": "100.00", "text": "Büromaterial", "secret": "erstes" });
    h.exec.execute(c.clone()).await.unwrap();
    c.payload["secret"] = json!(SECRET);
    assert_eq!(h.exec.execute(c).await.unwrap_err().code, Code::IdempotencyConflict);
    assert_eq!(count(&mut h, "select count(*) from beispiel_buchung").await, 2);
    h.db.drop().await.unwrap();
}

/// A repeated key is answered only after the checks: an Actor the policy no longer lets through
/// gets no stored result.
#[tokio::test]
async fn idempotency_replay_comes_after_the_policy() {
    let mut h = setup(Arc::new(AllowAll)).await;
    let mut c = buchen(A, "100.00");
    (c.actor, c.idempotency_key) = (
        Actor::Agent {
            id: Uuid::new_v4(),
            on_behalf_of: None,
            without_payroll: false,
        },
        Some("k1".into()),
    );
    h.exec.execute(c.clone()).await.unwrap();
    h.exec.policy = Arc::new(HumansOnly);
    assert_eq!(h.exec.execute(c).await.unwrap_err().code, Code::NeedsHuman);
    h.db.drop().await.unwrap();
}

/// `access` decides; `limit` refuses a sample booking once the Mandant has `max` (below 0: also
/// the Command run inside another).
struct Kontingent {
    access: Arc<dyn Policy>,
    max: i64,
}
impl Policy for Kontingent {
    fn admit<'a>(&'a self, d: &'a mut PgConnection, a: &'a Actor, t: Target) -> BoxFuture<'a, Result<Access, Error>> {
        self.access.admit(d, a, t)
    }
    fn decide<'a>(
        &'a self,
        d: &'a mut PgConnection,
        a: &'a Actor,
        t: Target,
        e: &'a Entry,
        p: &'a serde_json::Value,
        o: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        self.access.decide(d, a, t, e, p, o)
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }
    fn limit<'a>(
        &'a self,
        d: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        e: &'a Entry,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            let used: i64 = sqlx::query_scalar("select count(*) from beispiel_buchung")
                .fetch_one(d)
                .await?;
            if e.name.starts_with("beispiel.")
                && !["beispiel.innen", "beispiel.darf"].contains(&e.name)
                && used >= self.max
            {
                return Err(Error::new(Code::NotAllowed, "limit reached"));
            }
            Ok(())
        })
    }
}

fn kontingent(access: impl Policy + 'static, max: i64) -> Arc<dyn Policy> {
    Arc::new(Kontingent {
        access: Arc::new(access),
        max,
    })
}

/// Refuses everything in `decide`, as a policy written before `limit` existed refuses a limit.
struct Verweigert;
impl Policy for Verweigert {
    fn admit<'a>(&'a self, d: &'a mut PgConnection, a: &'a Actor, t: Target) -> BoxFuture<'a, Result<Access, Error>> {
        HumansOnly.admit(d, a, t)
    }
    fn decide<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
        _: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        Box::pin(async { Err(Error::new(Code::NotAllowed, "no right")) })
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }
    fn limit<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

/// Admits no one, as for a revoked Zugriff.
struct Fremd;
impl Policy for Fremd {
    fn admit<'a>(&'a self, _: &'a mut PgConnection, _: &'a Actor, _: Target) -> BoxFuture<'a, Result<Access, Error>> {
        Box::pin(async { Err(Error::new(Code::NotFound, "no such Mandant")) })
    }
    fn decide<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
        _: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        Box::pin(async { Ok(Decision::Allow) })
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }
    fn limit<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

fn grund(r: Result<Value, Error>) -> (Code, String) {
    let e = r.unwrap_err();
    (e.code, e.message)
}

/// ADR 0054: the first result of a stored Command comes back at the limit, uses nothing of it, and
/// is bound to Actor, Mandant, key and payload; everything else hears the limit as before.
#[tokio::test]
async fn a_replay_passes_the_limit_and_nothing_else_does() {
    let mut h = setup(kontingent(AllowAll, 1)).await;
    let limit = (Code::NotAllowed, "limit reached".to_string());
    let mut c = buchen(A, "100.00");
    c.idempotency_key = Some("k1".into());
    let first = h.exec.execute(c.clone()).await.unwrap();
    h.exec.policy = kontingent(AllowAll, 0);
    for _ in 0..2 {
        let again = h.exec.execute(c.clone()).await.unwrap();
        assert_eq!(
            (&again["number"], again["warnings"][0]["code"].as_str()),
            (&first["number"], Some("dublette"))
        );
    }
    let mut other_mandant = c.clone();
    other_mandant.target = Target::Mandant(B);
    let mut other_actor = c.clone();
    other_actor.actor = Actor::ApiSchluessel { id: Uuid::new_v4() };
    let mut other_key = c.clone();
    other_key.idempotency_key = Some("k2".into());
    let mut no_key = c.clone();
    no_key.idempotency_key = None;
    // At the limit another payload under the key hears the limit, not that the key is in use.
    let mut other_payload = c.clone();
    other_payload.payload["amount"] = json!("200.00");
    for x in [&other_mandant, &other_actor, &other_key, &no_key, &other_payload] {
        assert_eq!(grund(h.exec.execute(x.clone()).await), limit, "{x:?}");
    }
    // A key whose call was refused is no replay: refused again, and it runs once there is room.
    assert_eq!(grund(h.exec.execute(other_key.clone()).await), limit);
    h.exec.policy = kontingent(AllowAll, 2);
    assert_eq!(
        h.exec.execute(other_payload).await.unwrap_err().code,
        Code::IdempotencyConflict
    );
    h.exec.execute(other_key).await.unwrap();
    assert_eq!(count(&mut h, "select count(*) from beispiel_buchung").await, 2);
    // Both bookings (k1, k2) used it up, the replays nothing.
    assert_eq!(grund(h.exec.execute(no_key).await), limit);
    h.db.drop().await.unwrap();
}

/// Access stays strict: not admitted, a refusal of `decide` (also a limit an older policy refuses
/// there) and a person's confirmation all come before the replay.
#[tokio::test]
async fn a_replay_passes_no_access_refusal() {
    let mut h = setup(kontingent(AllowAll, 9)).await;
    let mut c = buchen(A, "100.00");
    (c.actor, c.idempotency_key) = (
        Actor::Agent {
            id: Uuid::new_v4(),
            on_behalf_of: None,
            without_payroll: false,
        },
        Some("k1".into()),
    );
    h.exec.execute(c.clone()).await.unwrap();
    for (policy, code) in [
        (kontingent(Fremd, 9), Code::NotFound),
        (kontingent(Verweigert, 9), Code::NotAllowed),
        (Arc::new(Verweigert) as Arc<dyn Policy>, Code::NotAllowed),
        (kontingent(HumansOnly, 9), Code::NeedsHuman),
    ] {
        h.exec.policy = policy;
        let e = h.exec.execute(c.clone()).await.unwrap_err();
        assert_eq!(e.code, code);
        assert!(e.retry_payload.is_none() && !e.message.contains("number"));
    }
    // What a person would have to confirm hears the limit first: no confirmation that cannot run.
    h.exec.policy = kontingent(HumansOnly, 0);
    assert_eq!(h.exec.execute(c).await.unwrap_err().code, Code::NotAllowed);
    h.db.drop().await.unwrap();
}

/// The second factor is asked again on a replay.
#[tokio::test]
async fn a_replay_needs_the_second_factor_as_it_is_now() {
    let mut h = setup(kontingent(AllowAll, 1)).await;
    let konto = format!(
        "insert into account (account_id, email, passwort_hash, totp_aktiv, erstellt_am)
         values ('{KONTO}', 'muster@example.com', 'x', true, now())"
    );
    h.admin.execute(sqlx::AssertSqlSafe(konto)).await.unwrap();
    // A session that showed a code a minute ago (the clock of the setup).
    let sitzung = Uuid::new_v4();
    let s = format!(
        "insert into sitzung (account_id, id, token_hash, erstellt_am, laeuft_ab_am, second_factor_at)
         values ('{KONTO}', '{sitzung}', 'x', '2026-01-10T08:00:00Z', '2026-02-10T08:00:00Z', '2026-01-10T08:59:00Z')"
    );
    h.admin.execute(sqlx::AssertSqlSafe(s)).await.unwrap();
    let mut c = call(human(), Target::Mandant(A), "beispiel.kritisch", json!({}));
    (c.session, c.idempotency_key) = (Some(sitzung), Some("k1".into()));
    h.exec.execute(c.clone()).await.unwrap();
    h.exec.policy = kontingent(AllowAll, 0);
    h.exec.execute(c.clone()).await.unwrap();
    h.admin.execute("update account set totp_aktiv = false").await.unwrap();
    assert_eq!(h.exec.execute(c).await.unwrap_err().code, Code::SecondFactorRequired);
    h.db.drop().await.unwrap();
}

/// On an Account as on a Mandant: the replay passes the limit, the same key of another Account or
/// Actor does not.
#[tokio::test]
async fn a_replay_on_an_account_passes_the_limit() {
    let mut h = setup(kontingent(AllowAll, 1)).await;
    let mut c = call(human(), Target::Account(KONTO), "beispiel.konto", json!({}));
    c.idempotency_key = Some("k1".into());
    h.exec.execute(c.clone()).await.unwrap();
    h.exec.policy = kontingent(AllowAll, 0);
    let again = h.exec.execute(c.clone()).await.unwrap();
    assert_eq!(again["warnings"][0]["code"], "dublette", "{again}");
    let other = AccountId(Uuid::from_u128(0xd));
    let mut other_account = c.clone();
    other_account.target = Target::Account(other);
    let mut other_actor = c;
    other_actor.actor = Actor::Human { account_id: other };
    let mut both = other_account.clone();
    both.actor = other_actor.actor.clone();
    for x in [other_account, other_actor, both] {
        assert_eq!(
            grund(h.exec.execute(x).await),
            (Code::NotAllowed, "limit reached".into())
        );
    }
    h.db.drop().await.unwrap();
}

/// The limit holds wherever a Command is checked: inside another Command, in the dry run and in
/// `command.check`; a dry run stores nothing a later call could replay.
#[tokio::test]
async fn the_limit_holds_inside_another_command_and_in_the_dry_run() {
    let mut h = setup(kontingent(AllowAll, 9)).await;
    let mut c = buchen(A, "100.00");
    c.idempotency_key = Some("k1".into());
    h.exec.dry_run(c.clone()).await.unwrap();
    h.exec.policy = kontingent(AllowAll, 0);
    let dry = h.exec.dry_run(c.clone()).await.unwrap();
    assert_eq!(
        (&dry["result"], &dry["code"]),
        (&json!("abgelehnt"), &json!("not_allowed")),
        "{dry}"
    );
    let pruefen = call(
        human(),
        Target::Mandant(A),
        "command.check",
        json!({ "command": c.name, "payload": c.payload, "rationale": "Test", "idempotency_key": "k1" }),
    );
    let check = h.exec.query(pruefen.clone()).await.unwrap();
    assert_eq!(check["code"], "not_allowed", "{check}");
    let darf = call(human(), Target::Mandant(A), "beispiel.darf", json!({}));
    assert_eq!(h.exec.execute(darf.clone()).await.unwrap(), json!(false));
    let system = Actor::System { name: "test".into() };
    let innen = call(system, Target::Mandant(A), "beispiel.innen", json!({}));
    assert_eq!(h.exec.execute(innen).await.unwrap_err().code, Code::NotAllowed);
    // Stored, the dry run and command.check answer what executing answers: the first result.
    h.exec.policy = kontingent(AllowAll, 1);
    assert_eq!(h.exec.execute(darf).await.unwrap(), json!(true));
    let first = h.exec.execute(c.clone()).await.unwrap();
    let dry = h.exec.dry_run(c).await.unwrap();
    assert_eq!(dry["output"]["number"], first["number"], "{dry}");
    let check = h.exec.query(pruefen).await.unwrap();
    assert_eq!(check["result"], "ausfuehrbar", "{check}");
    assert!(check.get("output").is_none(), "the verdict only: {check}");
    h.db.drop().await.unwrap();
}

/// Two first calls at once: one key books once and both get its result; of two keys one fits.
#[tokio::test]
async fn concurrent_first_calls_never_pass_the_limit() {
    let mut h = setup(kontingent(AllowAll, 1)).await;
    let mut c = buchen(A, "100.00");
    c.idempotency_key = Some("k1".into());
    let (a, b) = tokio::join!(h.exec.execute(c.clone()), h.exec.execute(c.clone()));
    assert_eq!(a.unwrap()["number"], b.unwrap()["number"]);
    h.exec.policy = kontingent(AllowAll, 2);
    let mut d = c.clone();
    (c.idempotency_key, d.idempotency_key) = (Some("k2".into()), Some("k3".into()));
    let (a, b) = tokio::join!(h.exec.execute(c), h.exec.execute(d));
    assert!(a.is_ok() != b.is_ok());
    assert_eq!(count(&mut h, "select count(*) from beispiel_buchung").await, 2);
    h.db.drop().await.unwrap();
}

/// A dry run never hands out what executing would log: a read-only Command's output is its effect
/// (an export), and a Command the policy holds for a person shows the verdict only.
#[tokio::test]
async fn dry_run_hands_out_no_output_of_a_read_only_or_held_command() {
    let h = setup(Arc::new(HumansOnly)).await;
    let a = Target::Mandant(A);
    let e = h
        .exec
        .dry_run(call(human(), a, "beispiel.lesen", json!({})))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::Validation, "{e:?}");
    assert!(!e.next_step(Default::default()).is_empty());
    let agent = Actor::Agent {
        id: Uuid::new_v4(),
        on_behalf_of: None,
        without_payroll: false,
    };
    let mut c = buchen(A, "100.00");
    c.actor = agent;
    let p = h.exec.dry_run(c).await.unwrap();
    assert_eq!(p["result"], "braucht_menschen", "{p}");
    assert!(p.get("output").is_none(), "{p}");
    h.db.drop().await.unwrap();
}

/// Ctx::memo is per Mandant: a query that switches its target never reads another Mandant's value.
#[tokio::test]
async fn memo_of_a_query_over_two_mandanten_is_per_mandant() {
    let h = setup(Arc::new(HumansOnly)).await;
    let r = h
        .exec
        .query(call(human(), Target::Account(KONTO), "beispiel.memo", json!({})))
        .await
        .unwrap();
    assert_eq!(r, json!([A.to_string(), B.to_string()]));
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn failing_handler_leaves_only_an_attempt() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    let mut c = buchen(A, "100.00");
    c.payload["scheitern"] = json!(true);
    assert_eq!(h.exec.execute(c).await.unwrap_err().code, Code::Conflict);
    for t in ["beispiel_buchung", "command_log", "event", "pending_event"] {
        assert_eq!(count(&mut h, &format!("select count(*) from {t}")).await, 0, "{t}");
    }
    assert_eq!(
        count(&mut h, "select count(*) from command_attempt where code = 'conflict'").await,
        1
    );
    h.db.drop().await.unwrap();
}

fn fragen(text: &str, scheitern: bool) -> Call {
    let p = json!({ "amount": "1.00", "text": text, "scheitern": scheitern });
    call(human(), Target::Mandant(A), "beispiel.fragen", p)
}

/// A run that ended at a question counts for nothing, also when a caller inside it passed over the
/// error and went on to a result.
#[tokio::test]
async fn a_suspended_run_that_swallows_the_error_is_rolled_back() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    assert_eq!(h.exec.execute(fragen("swallow", false)).await.unwrap(), "answered");
    assert_eq!(count(&mut h, "select count(*) from beispiel_buchung").await, 1);
    for t in ["command_log", "event"] {
        assert_eq!(count(&mut h, &format!("select count(*) from {t}")).await, 1, "{t}");
    }
    let ev: Value = sqlx::query_scalar("select payload from event")
        .fetch_one(&mut h.admin)
        .await
        .unwrap();
    assert_eq!(ev["got"], "answered");
    assert_eq!(PORT_CALLS.lock().unwrap()["swallow"], 1);
    h.db.drop().await.unwrap();
}

/// Many questions of one Command: every one is answered and metered once, a chunk of them between
/// two runs.
#[tokio::test]
async fn thirty_questions_are_answered_in_a_few_runs() {
    let h = setup(Arc::new(HumansOnly)).await;
    let c = call(human(), Target::Mandant(A), "beispiel.viele", json!({}));
    let r = h.exec.execute(c).await.unwrap();
    let all: Vec<usize> = (0..30).collect();
    assert_eq!(r, json!([all, 30]));
    let calls = PORT_CALLS.lock().unwrap().clone();
    assert_eq!((calls["many"], calls["runs"]), (30, 30usize.div_ceil(ask::CHUNK) + 1));
    h.db.drop().await.unwrap();
}

/// A kept answer gone in the last moment is asked for again; what the run before it took is not
/// metered a second time.
#[tokio::test]
async fn a_run_that_asks_again_meters_each_answer_once() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    let zwei = |scheitern: bool| {
        let p = json!({ "amount": "1.00", "text": "zwei", "scheitern": scheitern });
        call(human(), Target::Mandant(A), "beispiel.zwei", p)
    };
    h.exec.execute(zwei(true)).await.unwrap_err();
    let mut gate = PgConnection::connect_with(&h.db.admin).await.unwrap();
    let lock = "select pg_advisory_lock(hashtextextended($1, 0))";
    let release = "select pg_advisory_unlock(hashtextextended($1, 0))";
    let (claim, chain) = (format!("port_answer:{}", A.0), format!("mandant:{}", A.0));
    sqlx::query(lock).bind(&claim).execute(&mut gate).await.unwrap();
    let e = h.exec.clone();
    let c = zwei(false);
    let t = tokio::spawn(async move { e.execute(c).await });
    // It looks for the kept answers, then waits with them for its second run.
    wartend(&mut h, &claim, 1).await;
    sqlx::query(lock).bind(&chain).execute(&mut gate).await.unwrap();
    sqlx::query(release).bind(&claim).execute(&mut gate).await.unwrap();
    wartend(&mut h, &chain, 1).await;
    let gone = "update port_answer set used_at = now() where question->'about'->>1 = '1'";
    assert_eq!(sqlx::query(gone).execute(&mut gate).await.unwrap().rows_affected(), 1);
    sqlx::query(release).bind(&chain).execute(&mut gate).await.unwrap();
    assert_eq!(t.await.unwrap().unwrap(), json!(2));
    assert_eq!(PORT_CALLS.lock().unwrap()["zwei"], 3);
    h.db.drop().await.unwrap();
}

/// An answer nobody used within the hour is asked for again.
#[tokio::test]
async fn an_answer_that_is_too_old_is_not_used() {
    let h = setup(Arc::new(HumansOnly)).await;
    for (text, minutes, calls) in [("fresh", 59, 1), ("stale", 61, 2)] {
        h.exec.execute(fragen(text, true)).await.unwrap_err();
        h.clock.set(h.clock.now() + chrono::Duration::minutes(minutes));
        h.exec.execute(fragen(text, false)).await.unwrap();
        assert_eq!(PORT_CALLS.lock().unwrap()[text], calls, "{text}");
    }
    h.db.drop().await.unwrap();
}

/// The time of the Command is over before anybody was asked: refused, to come again; that is no
/// failure of the port.
#[tokio::test]
async fn out_of_time_before_the_question_is_a_refusal() {
    let h = setup(Arc::new(HumansOnly)).await;
    let mut limit = ask::Limit::new(1);
    limit.budget = std::time::Duration::ZERO;
    let mut exec = h.exec.clone();
    exec.services = Arc::new((*exec.services).clone().with(limit));
    let p = json!({ "amount": "1.00", "text": "late" });
    let c = call(human(), Target::Mandant(A), "beispiel.zwei", p);
    let e = exec.execute(c).await.unwrap_err();
    assert!(ask::busy(&e), "{e:?}");
    h.db.drop().await.unwrap();
}

/// A file that took long was a wait: the question put before it is not asked, the next run puts it
/// again. A kept question does not name the version of its port.
#[tokio::test]
async fn after_a_slow_file_the_handler_looks_again_before_it_asks() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    let c = call(human(), Target::Mandant(A), "beispiel.datei", json!({}));
    let _ = h.exec.execute(c).await;
    let asked = "select count(*) from port_answer where question->'about'->>1 = ";
    assert_eq!(count(&mut h, &format!("{asked}'0'")).await, 0);
    assert_eq!(count(&mut h, &format!("{asked}'1'")).await, 1);
    let named = format!("select count(*) from port_answer p where row_to_json(p)::text like '%{SECRET}%'");
    assert_eq!(count(&mut h, &named).await, 0);
    h.db.drop().await.unwrap();
}

/// Waits until `n` backends wait for the advisory lock `name`.
async fn wartend(h: &mut H, name: &str, n: i64) {
    let sql = format!(
        "select count(*) from pg_locks l join pg_database d on d.oid = l.database
         where d.datname = current_database() and l.locktype = 'advisory' and not l.granted
           and (l.classid::bigint << 32) | l.objid::bigint = hashtextextended('{name}', 0)"
    );
    while count(h, &sql).await < n {
        tokio::task::yield_now().await;
    }
}

/// Two Commands hold the same kept answer and only one uses it: the other asks again.
#[tokio::test]
async fn a_kept_answer_held_by_two_commands_is_used_once() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    h.exec.execute(fragen("twice", true)).await.unwrap_err();
    let mut gate = PgConnection::connect_with(&h.db.admin).await.unwrap();
    let lock = "select pg_advisory_lock(hashtextextended($1, 0))";
    let release = "select pg_advisory_unlock(hashtextextended($1, 0))";
    let (claim, chain) = (format!("port_answer:{}", A.0), format!("mandant:{}", A.0));
    sqlx::query(lock).bind(&claim).execute(&mut gate).await.unwrap();
    let run = || {
        let e = h.exec.clone();
        tokio::spawn(async move { e.execute(fragen("twice", false)).await })
    };
    let (a, b) = (run(), run());
    // Both wait to look for a kept answer, then, with it, for their second run: one for the chain lock,
    // the other for the turn of this process before it, once both looked (no claim left).
    wartend(&mut h, &claim, 2).await;
    sqlx::query(lock).bind(&chain).execute(&mut gate).await.unwrap();
    sqlx::query(release).bind(&claim).execute(&mut gate).await.unwrap();
    wartend(&mut h, &chain, 1).await;
    let claims = format!(
        "select count(*) from pg_locks l join pg_database d on d.oid = l.database
         where d.datname = current_database() and l.locktype = 'advisory'
           and (l.classid::bigint << 32) | l.objid::bigint = hashtextextended('{claim}', 0)"
    );
    while count(&mut h, &claims).await > 0 {
        tokio::task::yield_now().await;
    }
    sqlx::query(release).bind(&chain).execute(&mut gate).await.unwrap();
    a.await.unwrap().unwrap();
    b.await.unwrap().unwrap();
    assert_eq!(PORT_CALLS.lock().unwrap()["twice"], 2);
    let n = count(&mut h, "select count(*) from port_answer where used_at is not null").await;
    assert_eq!(n, 2);
    h.db.drop().await.unwrap();
}

/// Security review of api-fix: RUN_BY holds inside another Command too, whatever the policy.
#[tokio::test]
async fn run_by_holds_for_a_command_run_inside_another() {
    let h = setup(Arc::new(AllowAll)).await;
    let e = h
        .exec
        .execute(call(human(), Target::Mandant(A), "beispiel.innen", json!({})))
        .await
        .unwrap_err();
    assert_eq!(e.code, Code::NotAllowed, "{e:?}");
    assert!(e.message.contains("run by the installation only"), "{e:?}");
    h.db.drop().await.unwrap();
}

/// An integer beyond 2^53 - 1 deep in a payload is refused with its field, in execute, with an
/// idempotency key, in command.check, in the dry run and inside another Command: RFC 8785 has no form for
/// it and the log entry cannot be hashed.
#[tokio::test]
async fn an_integer_beyond_the_safe_range_is_refused() {
    let h = setup(Arc::new(AllowAll)).await;
    let a = Target::Mandant(A);
    let frei = |n: Value| call(human(), a, "beispiel.frei", json!({ "data": { "tief": [{ "n": n }] } }));
    let ok = |e: Error| {
        assert_eq!(e.code, Code::Validation, "{e:?}");
        assert!(e.message.contains("n: "), "{e:?}");
    };
    for n in [9_007_199_254_740_993_i64, -9_007_199_254_740_993] {
        let e = h.exec.execute(frei(json!(n))).await.unwrap_err();
        assert!(e.message.starts_with("data.tief[0].n"), "{e:?}");
        ok(e);
        let mut c = frei(json!(n));
        c.idempotency_key = Some("k".into());
        ok(h.exec.execute(c).await.unwrap_err());
        let r = h.exec.dry_run(frei(json!(n))).await.unwrap();
        assert_eq!(r["code"], "validation", "{r}");
        let r = h
            .exec
            .query(call(
                human(),
                a,
                "command.check",
                json!({ "command": "beispiel.frei", "payload": { "data": { "n": n } } }),
            ))
            .await;
        // Refused as the payload of command.check itself.
        ok(r.unwrap_err());
        let inner = json!({ "data": { "inner": n.to_string() } });
        ok(h.exec
            .execute(call(human(), a, "beispiel.frei", inner))
            .await
            .unwrap_err());
    }
    h.exec.execute(frei(json!(9_007_199_254_740_991_i64))).await.unwrap();
    h.db.drop().await.unwrap();
}

/// Review of fix33: RUN_BY holds for a query too, refused by the executor before the handler (which
/// has no guard here), whatever the policy.
#[tokio::test]
async fn run_by_holds_for_a_query() {
    let h = setup(Arc::new(AllowAll)).await;
    for actor in [human(), Actor::ApiSchluessel { id: Uuid::new_v4() }] {
        let e = h
            .exec
            .query(call(
                actor,
                Target::Mandant(A),
                "beispiel.installation_abfrage",
                json!({}),
            ))
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::NotAllowed, "{e:?}");
        assert!(e.message.contains("run by the installation only"), "{e:?}");
    }
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn human_inhaber_only_is_refused_to_every_other_actor_even_if_the_policy_allows() {
    let mut h = setup(Arc::new(AllowAll)).await;
    let id = Uuid::new_v4();
    for actor in [
        Actor::ApiSchluessel { id },
        Actor::Regel { id },
        Actor::Agent {
            id,
            on_behalf_of: None,
            without_payroll: false,
        },
    ] {
        let e = h
            .exec
            .execute(call(actor, Target::Mandant(A), "beispiel.vertraulich", json!({})))
            .await
            .unwrap_err();
        assert_eq!(e.code, Code::NeedsHuman);
    }
    h.exec
        .execute(call(human(), Target::Mandant(A), "beispiel.vertraulich", json!({})))
        .await
        .unwrap();
    assert_eq!(count(&mut h, "select count(*) from command_log").await, 1);
    assert_eq!(count(&mut h, "select count(*) from command_attempt").await, 3);
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn regel_refused_by_the_policy_needs_a_human_and_leaves_its_attempt() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    let mut c = buchen(A, "100.00");
    c.actor = Actor::Regel { id: Uuid::new_v4() };
    assert_eq!(h.exec.execute(c).await.unwrap_err().code, Code::NeedsHuman);
    assert_eq!(count(&mut h, "select count(*) from beispiel_buchung").await, 0);
    assert_eq!(count(&mut h, "select count(*) from command_log").await, 0);
    let p: Value = sqlx::query_scalar("select payload from command_attempt where code = 'needs_human'")
        .fetch_one(&mut h.admin)
        .await
        .unwrap();
    assert_eq!(p, json!({ "amount": "100.00", "text": "Büromaterial" }));
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn secret_field_is_in_no_log_no_attempt_and_no_server_log() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    let mut c = buchen(A, "100.00");
    c.payload["secret"] = json!(SECRET);
    let out = h.exec.execute(c.clone()).await.unwrap();
    assert_eq!(out["secret"], SECRET, "the caller gets the result itself");
    c.payload["scheitern"] = json!(true);
    h.exec.execute(c).await.unwrap_err();
    let stored: String = sqlx::query_scalar(
        "select (select coalesce(string_agg(l::text, ''), '') from command_log l) || (select string_agg(a::text, '') from command_attempt a)",
    )
    .fetch_one(&mut h.admin)
    .await
    .unwrap();
    assert!(stored.contains("[secret]") && !stored.contains(SECRET), "{stored}");
    let log = String::from_utf8_lossy(&server_log().lock().unwrap()).to_string();
    assert!(log.contains("beispiel.buchen") && !log.contains(SECRET));
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn log_is_insert_only_and_a_change_by_the_owner_is_found() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    for b in ["100.00", "200.00", "300.00"] {
        h.exec.execute(buchen(A, b)).await.unwrap();
    }
    assert_eq!(
        verify(&h, Target::Mandant(A)).await,
        json!({ "entries": 3, "fault": null })
    );
    let mut app = PgConnection::connect_with(&h.db.app).await.unwrap();
    app.execute(sqlx::AssertSqlSafe(format!(
        "select set_config('decuma.mandant_id', '{A}', false)"
    )))
    .await
    .unwrap();
    for sql in ["update command_log set begruendung = 'x'", "delete from command_log"] {
        let e = app.execute(sql).await.unwrap_err();
        assert_eq!(e.as_database_error().unwrap().code().as_deref(), Some("42501"), "{sql}");
    }
    h.admin
        .execute(sqlx::AssertSqlSafe(format!(
            "set role decuma_owner; select set_config('decuma.mandant_id', '{A}', false);
             alter table command_log disable trigger insert_only;
             update command_log set payload = jsonb_set(payload, '{{betrag}}', '\"999.00\"') where seq = 2;
             alter table command_log enable trigger insert_only; reset role;"
        )))
        .await
        .unwrap();
    assert_eq!(
        verify(&h, Target::Mandant(A)).await,
        json!({ "entries": 3, "fault": { "seq": 2, "kind": "content" } })
    );
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn chains_are_independent_per_mandant_and_account_and_match_the_independent_script() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    for (m, b) in [(A, "100.00"), (B, "50.00"), (A, "200.00")] {
        h.exec.execute(buchen(m, b)).await.unwrap();
    }
    // An origin the caller sets is stored and hashed with its entry (od-ext 2); a malformed one is refused.
    let origin = decuma_commands::Origin {
        kind: "integration".into(),
        id: "shop-7".into(),
        display_name: "Shop-Anbindung".into(),
    };
    let mut c = buchen(A, "300.00");
    c.origin = Some(decuma_commands::Origin {
        kind: "Integration!".into(),
        ..origin.clone()
    });
    assert_eq!(h.exec.execute(c.clone()).await.unwrap_err().code, Code::Validation);
    c.origin = Some(origin.clone());
    h.exec.execute(c).await.unwrap();
    let stored: Value = sqlx::query_scalar("select origin from command_log where mandant_id = $1 and seq = 3")
        .bind(A.0)
        .fetch_one(&mut h.admin)
        .await
        .unwrap();
    assert_eq!(stored, json!(origin));
    h.exec
        .execute(call(human(), Target::Account(KONTO), "beispiel.konto", json!({})))
        .await
        .unwrap();
    assert_eq!(
        verify(&h, Target::Mandant(A)).await,
        json!({ "entries": 3, "fault": null })
    );
    assert_eq!(verify(&h, Target::Mandant(B)).await["entries"], 1);
    assert_eq!(
        verify(&h, Target::Account(KONTO)).await,
        json!({ "entries": 1, "fault": null })
    );
    assert_eq!(
        count(
            &mut h,
            "select count(*) from command_log where command = 'beispiel.konto'"
        )
        .await,
        0
    );
    // Under B's setting A's entries are invisible.
    let mut app = PgConnection::connect_with(&h.db.app).await.unwrap();
    app.execute(sqlx::AssertSqlSafe(format!(
        "select set_config('decuma.mandant_id', '{B}', false)"
    )))
    .await
    .unwrap();
    let seen: i64 = sqlx::query_scalar("select count(*) from command_log")
        .fetch_one(&mut app)
        .await
        .unwrap();
    assert_eq!(seen, 1);

    // The independent script recomputes every stored hash.
    let lines: Vec<String> = sqlx::query_scalar(
        "select json_build_object('mandant_id', mandant_id, 'seq', seq, 'at', at, 'actor', actor, 'command', command,
           'payload', payload, 'result', result, 'freigabeklasse', freigabeklasse, 'begruendung', begruendung,
           'prev_hash', encode(prev_hash, 'hex'), 'hash', encode(hash, 'hex'), 'origin', origin)::text
         from command_log where mandant_id = $1 order by seq",
    )
    .bind(A.0)
    .fetch_all(&mut h.admin)
    .await
    .unwrap();
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/verify_chain.py");
    let mut child = std::process::Command::new("python3")
        .arg(root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(lines.join("\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    let stored: Vec<String> =
        sqlx::query_scalar("select encode(hash, 'hex') from command_log where mandant_id = $1 order by seq")
            .bind(A.0)
            .fetch_all(&mut h.admin)
            .await
            .unwrap();
    let computed: Vec<String> = text.lines().map(|l| l.split(' ').nth(1).unwrap().to_string()).collect();
    assert_eq!(computed, stored);
    h.db.drop().await.unwrap();
}

/// Records deliveries; deduplicates by event id.
#[derive(Default)]
struct Sammler {
    seen: Mutex<Vec<(Uuid, i64)>>,
    ids: Mutex<BTreeSet<Uuid>>,
    deliveries: Mutex<usize>,
    block_first: Mutex<bool>,
}

impl Consumer for Sammler {
    fn name(&self) -> &'static str {
        "sammler"
    }
    fn deliver<'a>(&'a self, e: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            *self.deliveries.lock().unwrap() += 1;
            if self.ids.lock().unwrap().insert(e.id) {
                self.seen.lock().unwrap().push((e.target.id(), e.seq));
            }
            let block = std::mem::take(&mut *self.block_first.lock().unwrap());
            if block {
                std::future::pending::<()>().await; // stopped here: delivered, not acknowledged
            }
            Ok(())
        })
    }
}

struct Kaputt;
impl Consumer for Kaputt {
    fn name(&self) -> &'static str {
        "kaputt"
    }
    fn deliver<'a>(&'a self, _: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Err("endpoint down".to_string()) })
    }
}

#[tokio::test]
async fn events_arrive_in_commit_order_per_mandant_also_after_a_stop_between_delivery_and_ack() {
    let h = setup(Arc::new(HumansOnly)).await;
    for (m, b) in [(A, "1.00"), (B, "2.00"), (A, "3.00"), (B, "4.00"), (A, "5.00")] {
        h.exec.execute(buchen(m, b)).await.unwrap();
    }
    let sammler = Arc::new(Sammler {
        block_first: Mutex::new(true),
        ..Default::default()
    });
    let d = Dispatcher::new(h.exec.pool.clone(), h.clock.clone(), vec![sammler.clone()]);
    let stopped = tokio::spawn(async move { d.run_once().await });
    while *sammler.deliveries.lock().unwrap() == 0 {
        tokio::task::yield_now().await;
    }
    stopped.abort();
    let _ = stopped.await;
    // Restart: the first Event is delivered again and deduplicated.
    let d = Dispatcher::new(h.exec.pool.clone(), h.clock.clone(), vec![sammler.clone()]);
    d.run_once().await.unwrap();
    assert_eq!(*sammler.deliveries.lock().unwrap(), 6);
    let seen = sammler.seen.lock().unwrap().clone();
    for m in [A, B] {
        let seqs: Vec<i64> = seen.iter().filter(|(t, _)| *t == m.0).map(|(_, s)| *s).collect();
        let n = seqs.len() as i64;
        assert_eq!(seqs, (1..=n).collect::<Vec<_>>());
    }
    assert_eq!(seen.len(), 5);
    let pending: i64 = sqlx::query_scalar("select count(*) from pending_event")
        .fetch_one(&h.exec.pool)
        .await
        .unwrap();
    assert_eq!(pending, 0);
    h.db.drop().await.unwrap();
}

/// The Mandant the busy test keeps busy: its own, since the turns of a Mandant are of the process and the
/// other tests of this binary write to A at the same time.
const BUSY: MandantId = MandantId(Uuid::from_u128(0xb054));

/// Writes to Mandant BUSY on every Event of it, and counts those of B.
struct Schreiber(&'static str, Executor, Arc<Mutex<usize>>);
impl Consumer for Schreiber {
    fn name(&self) -> &'static str {
        self.0
    }
    fn deliver<'a>(&'a self, e: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if e.target.id() == B.0 {
                *self.2.lock().unwrap() += 1;
                return Ok(());
            }
            match self.1.execute(buchen(BUSY, "1.00")).await {
                Err(e) => Err(e.to_string()),
                Ok(_) => panic!("BUSY is locked"),
            }
        })
    }
}

/// A Mandant that stays busy costs the consumers of one pass two seconds together, however long a
/// Command waits for its turn; the Events of the others arrive in that pass.
#[tokio::test]
async fn slow_a_busy_mandant_holds_the_events_of_the_others_up_for_two_seconds() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    h.exec.services = Arc::new(
        (*h.exec.services)
            .clone()
            .with(decuma_commands::turn::TurnWait(std::time::Duration::from_secs(5))),
    );
    h.admin
        .execute(sqlx::AssertSqlSafe(format!(
            "insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart) values ('{BUSY}', 'Muster AG', now(), 'juristische_person')"
        )))
        .await
        .unwrap();
    h.exec.execute(buchen(BUSY, "1.00")).await.unwrap();
    h.exec.execute(buchen(B, "1.00")).await.unwrap();
    let mut other = PgConnection::connect_with(&h.db.app).await.unwrap();
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(format!("mandant:{BUSY}"))
        .execute(&mut other)
        .await
        .unwrap();
    let count = Arc::new(Mutex::new(0));
    let consumers: Vec<Arc<dyn Consumer>> = ["s1", "s2", "s3"]
        .map(|n| Arc::new(Schreiber(n, h.exec.clone(), count.clone())) as Arc<dyn Consumer>)
        .into();
    let d = Dispatcher::new(h.exec.pool.clone(), h.clock.clone(), consumers);
    let from = std::time::Instant::now();
    d.run_once().await.unwrap();
    let took = from.elapsed();
    println!("R3-a one pass: {took:?}, of B {}", count.lock().unwrap());
    assert_eq!(*count.lock().unwrap(), 3);
    // Two seconds together; each consumer waiting its own would take at least three times that (a timer
    // never fires early), so the bound leaves four seconds for a loaded host.
    assert!(took < std::time::Duration::from_secs(6), "{took:?}");
    // It stays busy: after some passes whoever writes for it waits five times as long. A long pass takes at
    // least that; a short one stays below it with 1.6 s to spare.
    let mut d = d;
    d.patience = std::time::Duration::from_millis(400);
    for n in 2..=6 {
        let t = h.clock.now() + chrono::Duration::seconds(31);
        h.clock.set(t);
        let from = std::time::Instant::now();
        d.run_once().await.unwrap();
        println!("R4-3 pass {n}: {:?}", from.elapsed());
        assert_eq!(from.elapsed() >= d.patience * 5, n > 4, "pass {n}");
    }
    other.close().await.unwrap();
    h.db.drop().await.unwrap();
}

/// `turn::patient` is the open way for a worker of many Mandanten (a job, a queue of the embedding build)
/// to wait shortly for a busy one: inside it a Command waits for its turn that long at most and is
/// `busy`; it never waits longer than the installation's TurnWait; outside it the TurnWait holds.
#[tokio::test]
async fn slow_patient_shortens_the_wait_for_a_busy_mandant_and_never_lengthens_it() {
    use decuma_commands::turn::{TurnWait, patient};
    use std::time::{Duration, Instant};
    let mut h = setup(Arc::new(HumansOnly)).await;
    h.exec.services = Arc::new((*h.exec.services).clone().with(TurnWait(Duration::from_secs(3))));
    h.admin
        .execute(sqlx::AssertSqlSafe(format!(
            "insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart) values ('{BUSY}', 'Muster AG', now(), 'juristische_person')"
        )))
        .await
        .unwrap();
    let mut other = PgConnection::connect_with(&h.db.app).await.unwrap();
    sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
        .bind(format!("mandant:{BUSY}"))
        .execute(&mut other)
        .await
        .unwrap();
    let waited = |r: Result<Value, Error>, from: Instant| {
        assert_eq!(r.err().map(|e| e.code), Some(Code::Busy));
        from.elapsed()
    };
    // Shortens: busy after the patience, long before the TurnWait.
    let from = Instant::now();
    let short = waited(
        patient(Duration::from_millis(200), h.exec.execute(buchen(BUSY, "1.00"))).await,
        from,
    );
    assert!(short < Duration::from_millis(1500), "{short:?}");
    // Never lengthens: a patience above the TurnWait still ends at the TurnWait.
    let from = Instant::now();
    let capped = waited(
        patient(Duration::from_secs(60), h.exec.execute(buchen(BUSY, "1.00"))).await,
        from,
    );
    assert!(
        capped >= Duration::from_secs(3) && capped < Duration::from_secs(20),
        "{capped:?}"
    );
    // Outside it the TurnWait holds, and another Mandant does not wait at all.
    let from = Instant::now();
    assert!(waited(h.exec.execute(buchen(BUSY, "1.00")).await, from) >= Duration::from_secs(3));
    patient(Duration::from_millis(200), h.exec.execute(buchen(B, "1.00")))
        .await
        .unwrap();
    other.close().await.unwrap();
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn failing_consumer_ends_in_dead_letters_without_blocking_another() {
    let h = setup(Arc::new(HumansOnly)).await;
    h.exec.execute(buchen(A, "1.00")).await.unwrap();
    h.exec.execute(buchen(A, "2.00")).await.unwrap();
    let sammler = Arc::new(Sammler::default());
    let mut d = Dispatcher::new(
        h.exec.pool.clone(),
        h.clock.clone(),
        vec![Arc::new(Kaputt), sammler.clone()],
    );
    d.max_failures = 3;
    d.run_once().await.unwrap();
    assert_eq!(
        sammler.seen.lock().unwrap().len(),
        2,
        "the second consumer is not blocked"
    );
    // Each run without moving the clock finds the failing consumer in backoff.
    d.run_once().await.unwrap();
    for _ in 0..10 {
        let t = h.clock.now() + chrono::Duration::hours(1);
        h.clock.set(t);
        d.run_once().await.unwrap();
    }
    let dead = h
        .exec
        .query(call(human(), Target::Mandant(A), "event.list_undeliverable", json!({})))
        .await
        .unwrap();
    let dead = dead.as_array().unwrap();
    assert_eq!(dead.len(), 2);
    assert_eq!(dead[0]["consumer"], "kaputt");
    assert_eq!(dead[0]["event_type"], "beispiel.gebucht");
    let pending: i64 = sqlx::query_scalar("select count(*) from pending_event")
        .fetch_one(&h.exec.pool)
        .await
        .unwrap();
    assert_eq!(pending, 0);
    h.db.drop().await.unwrap();
}

/// Waits long: each delivery takes its script, `Some` result or none (until the gate opens, then ok).
struct Langsam {
    script: Mutex<std::collections::VecDeque<Option<Result<(), String>>>>,
    deliveries: Mutex<usize>,
    gate: tokio::sync::Semaphore,
}
impl Consumer for Langsam {
    fn name(&self) -> &'static str {
        "langsam"
    }
    fn deliver<'a>(&'a self, _: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            *self.deliveries.lock().unwrap() += 1;
            let next = self.script.lock().unwrap().pop_front();
            match next {
                Some(Some(r)) => r,
                Some(None) => {
                    let _ = self.gate.acquire().await;
                    Ok(())
                }
                None => Ok(()),
            }
        })
    }
    fn waits(&self, _: &Event) -> bool {
        true
    }
}

/// The lease of a consumer that waits: during it a second dispatcher delivers nothing to it and
/// everything to others; after it the Event comes again; a delivery that outlives it changes nothing
/// of what the second one recorded; after a process that died the Event comes once, when it is over.
#[tokio::test]
async fn a_lease_keeps_a_second_dispatcher_away_until_it_is_over() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    h.exec.execute(buchen(A, "1.00")).await.unwrap();
    let langsam = Arc::new(Langsam {
        // Blocks; fails for the second dispatcher (not as busy, which is no failure); ok; blocks (and dies); ok.
        script: Mutex::new([None, Some(Err("failed".into())), Some(Ok(())), None, Some(Ok(()))].into()),
        deliveries: Mutex::new(0),
        gate: tokio::sync::Semaphore::new(0),
    });
    let sammler = Arc::new(Sammler::default());
    let dispatcher =
        |consumers: Vec<Arc<dyn Consumer>>| Dispatcher::new(h.exec.pool.clone(), h.clock.clone(), consumers);
    let first = dispatcher(vec![langsam.clone()]);
    let second = dispatcher(vec![langsam.clone(), sammler.clone()]);
    let third = dispatcher(vec![langsam.clone()]);
    let deliveries = || *langsam.deliveries.lock().unwrap();
    let later = |m: i64| h.clock.set(h.clock.now() + chrono::Duration::minutes(m));
    let cursor = async |admin: &mut PgConnection| -> (i64, i32, Option<chrono::DateTime<chrono::Utc>>) {
        sqlx::query_as(
            "select delivered_seq, failures, next_attempt_at from consumer_cursor where consumer = 'langsam'",
        )
        .fetch_one(admin)
        .await
        .unwrap()
    };
    let running = tokio::spawn(async move { first.run_once().await });
    while deliveries() == 0 {
        tokio::task::yield_now().await;
    }
    second.run_once().await.unwrap();
    assert_eq!((deliveries(), sammler.seen.lock().unwrap().len()), (1, 1));
    later(6);
    second.run_once().await.unwrap();
    let of_second = cursor(&mut h.admin).await;
    assert_eq!((deliveries(), of_second.0, of_second.1), (2, 0, 1));
    langsam.gate.add_permits(1);
    running.await.unwrap().unwrap();
    assert_eq!(cursor(&mut h.admin).await, of_second, "the late one changes nothing");
    later(1);
    second.run_once().await.unwrap();
    assert_eq!((deliveries(), cursor(&mut h.admin).await), (3, (1, 0, None)));

    h.exec.execute(buchen(A, "2.00")).await.unwrap();
    langsam.gate.acquire().await.unwrap().forget();
    let dies = tokio::spawn(async move { third.run_once().await });
    while deliveries() == 3 {
        tokio::task::yield_now().await;
    }
    dies.abort();
    let _ = dies.await;
    second.run_once().await.unwrap();
    assert_eq!((deliveries(), cursor(&mut h.admin).await.0), (4, 1), "leased");
    later(6);
    second.run_once().await.unwrap();
    second.run_once().await.unwrap();
    assert_eq!((deliveries(), cursor(&mut h.admin).await), (5, (2, 0, None)));
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn tool_catalogue_and_dry_run_answer_like_execution_and_change_nothing() {
    let mut h = setup(Arc::new(HumansOnly)).await;
    let agent = Actor::Agent {
        id: Uuid::new_v4(),
        on_behalf_of: None,
        without_payroll: false,
    };
    let a = Target::Mandant(A);
    let katalog = h
        .exec
        .query(call(agent.clone(), a, "access.tools", json!({})))
        .await
        .unwrap();
    let werkzeug = katalog
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "beispiel.buchen")
        .unwrap();
    assert_eq!(
        (
            &werkzeug["approval_class"],
            &werkzeug["human_only"],
            &werkzeug["rationale_required"]
        ),
        (&json!("ledger_write"), &json!(false), &json!(true))
    );
    assert!(
        werkzeug["payload_schema"]["properties"]["amount"].is_object(),
        "{werkzeug}"
    );
    assert!(
        !katalog.to_string().contains("beispiel.vertraulich"),
        "a human-only Command is no tool of an Agent"
    );
    let pruefen = |actor: Actor, payload: Value| {
        call(
            actor,
            a,
            "command.check",
            json!({ "command": "beispiel.buchen", "payload": payload, "rationale": "Test" }),
        )
    };
    let gut = json!({ "amount": "100.00", "text": "Büromaterial" });
    let cases = [
        (human(), gut.clone(), "ausfuehrbar", None),
        (agent.clone(), gut.clone(), "braucht_menschen", Some("needs_human")),
        (human(), json!({ "amount": "x" }), "abgelehnt", Some("validation")),
    ];
    for (actor, payload, ergebnis, code) in cases {
        let r = h.exec.query(pruefen(actor.clone(), payload.clone())).await.unwrap();
        assert_eq!(
            (r["result"].as_str(), r["code"].as_str()),
            (Some(ergebnis), code),
            "{actor:?} {payload}: {r}"
        );
        // The dry run says what execution does.
        let mut c = buchen(A, "1");
        (c.actor, c.payload) = (actor, payload);
        let echt = h.exec.execute(c).await.err().map(|e| e.code.as_str());
        assert_eq!(echt, code);
    }
    // One execution by the human; the dry runs left nothing.
    assert_eq!(count(&mut h, "select count(*) from beispiel_buchung").await, 1);
    assert_eq!(count(&mut h, "select count(*) from command_log").await, 1);
    h.db.drop().await.unwrap();
}

#[tokio::test]
async fn an_agent_write_without_begruendung_is_refused() {
    let mut h = setup(Arc::new(AllowAll)).await;
    let agent = Actor::Agent {
        id: Uuid::new_v4(),
        on_behalf_of: None,
        without_payroll: false,
    };
    let mut c = buchen(A, "100.00");
    (c.actor, c.begruendung) = (agent, Some("  ".into()));
    let e = h.exec.execute(c.clone()).await.unwrap_err();
    assert_eq!(e.code, Code::Validation, "{e:?}");
    c.begruendung = Some("Beleg 17 passt zur Regel Büromaterial".into());
    h.exec.execute(c).await.unwrap();
    assert_eq!(
        count(
            &mut h,
            "select count(*) from command_log where begruendung like 'Beleg 17%'"
        )
        .await,
        1
    );
    h.db.drop().await.unwrap();
}

/// Allows a booking below 1,000 and asks a human for a larger one.
struct Grenze;
impl Policy for Grenze {
    fn admit<'a>(&'a self, d: &'a mut PgConnection, a: &'a Actor, t: Target) -> BoxFuture<'a, Result<Access, Error>> {
        HumansOnly.admit(d, a, t)
    }
    fn decide<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        p: &'a serde_json::Value,
        _: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        let klein = p["amount"].as_str().and_then(|a| a.parse::<f64>().ok()) < Some(1000.0);
        Box::pin(async move { Ok(if klein { Decision::Allow } else { Decision::AskHuman }) })
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }
    fn limit<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

/// A replay passes the limit only where the policy lets this origin act: at the limit the first
/// result comes back under the origin it was stored with, another origin is asked.
#[tokio::test]
async fn a_replay_at_the_limit_is_decided_with_its_origin() {
    let mut h = setup(kontingent(Herkunft::default(), 1)).await;
    let mut c = call(
        Actor::Agent {
            id: Uuid::from_u128(0xa6),
            on_behalf_of: None,
            without_payroll: false,
        },
        Target::Mandant(A),
        "beispiel.buchen",
        json!({ "amount": "10.00", "text": "Büromaterial" }),
    );
    c.idempotency_key = Some("k1".into());
    let origin = |id: &str| Origin {
        kind: "automation".into(),
        id: id.into(),
        display_name: "Belegleser".into(),
    };
    c.origin = Some(origin("lauf-1"));
    let first = h.exec.execute(c.clone()).await.unwrap();
    h.exec.policy = kontingent(Herkunft::default(), 0);
    let again = h.exec.execute(c.clone()).await.unwrap();
    assert_eq!(again["number"], first["number"]);
    c.origin = Some(origin("lauf-2"));
    assert_eq!(
        grund(h.exec.execute(c.clone()).await),
        (Code::NotAllowed, "limit reached".into()),
        "no replay for another origin"
    );
    h.exec.policy = kontingent(Herkunft::default(), 9);
    assert_eq!(h.exec.execute(c).await.unwrap_err().code, Code::NeedsHuman);
    h.db.drop().await.unwrap();
}

/// The policy step sees the origin of the call: on executing, in the dry run (`command.check`,
/// also through the toolbox of an Agent) and, for a Command run inside another one, the outer
/// call's origin, as it is logged. So a policy can bind an approval to the process that asked.
#[tokio::test]
async fn the_policy_decides_with_the_origin_of_the_call() {
    use decuma_ports::runtime::{ToolCall, Toolbox, Verdict};
    let policy = Arc::new(Herkunft::default());
    let h = setup(policy.clone()).await;
    let lauf = |id: &str| Origin {
        kind: "automation".into(),
        id: id.into(),
        display_name: "Belegleser".into(),
    };
    let agent = Actor::Agent {
        id: Uuid::from_u128(0xa6),
        on_behalf_of: None,
        without_payroll: false,
    };
    let payload = json!({ "amount": "10.00", "text": "Büromaterial" });
    let mut c = call(agent.clone(), Target::Mandant(A), "beispiel.buchen", payload.clone());
    c.origin = Some(lauf("lauf-1"));
    h.exec.execute(c.clone()).await.unwrap();
    c.origin = Some(lauf("lauf-2"));
    assert_eq!(h.exec.execute(c).await.unwrap_err().code, Code::NeedsHuman);
    let check = |origin: Option<Origin>| {
        call(
            agent.clone(),
            Target::Mandant(A),
            "command.check",
            json!({ "command": "beispiel.buchen", "payload": payload, "rationale": "Test", "origin": origin }),
        )
    };
    let result = |v: Value| v["result"].as_str().unwrap().to_string();
    assert_eq!(
        result(h.exec.query(check(Some(lauf("lauf-1")))).await.unwrap()),
        "ausfuehrbar"
    );
    assert_eq!(result(h.exec.query(check(None)).await.unwrap()), "braucht_menschen");
    let toolbox = decuma_commands::runtime::AgentToolbox {
        exec: h.exec.clone(),
        agent: Uuid::from_u128(0xa6),
        on_behalf_of: None,
        without_payroll: false,
        target: Target::Mandant(A),
    };
    let tool = ToolCall {
        command: "beispiel.buchen".into(),
        payload: payload.clone(),
        rationale: "Test".into(),
        idempotency_key: None,
        origin: Some(lauf("lauf-1")),
    };
    assert_eq!(toolbox.check(&tool).await, Ok(Verdict::Executable));
    let mut c = call(
        Actor::System { name: "test".into() },
        Target::Mandant(A),
        "beispiel.innen",
        json!({}),
    );
    c.origin = Some(lauf("lauf-1"));
    h.exec.execute(c).await.unwrap();
    assert!(
        policy
            .0
            .lock()
            .unwrap()
            .contains(&("beispiel.installation", Some("lauf-1".into()))),
        "the Command inside sees the outer origin"
    );
    h.db.drop().await.unwrap();
}

/// ADR 0051: a runtime handed an Event acts only as its Agent through the toolbox; the dry run
/// says what executing does, the Freigaberichtlinie and the Begründung hold; the origin a call
/// carries is logged with its entry (od-ext 2).
#[tokio::test]
async fn an_agent_runtime_acts_on_an_event_only_through_the_toolbox_of_its_agent() {
    use decuma_ports::runtime::{AgentRuntimeFake, Outcome, ToolCall, Verdict};
    let mut h = setup(Arc::new(Grenze)).await;
    let fake = Arc::new(AgentRuntimeFake::default());
    let c = |amount: &str, rationale: &str| ToolCall {
        command: "beispiel.buchen".into(),
        payload: json!({ "amount": amount, "text": "Büromaterial" }),
        rationale: rationale.into(),
        idempotency_key: None,
        origin: Some(decuma_commands::Origin {
            kind: "automation".into(),
            id: "belegleser".into(),
            display_name: "Belegleser".into(),
        }),
    };
    fake.on(
        "beispiel.gebucht",
        vec![c("100.00", "Beleg 17"), c("5000.00", "Beleg 18"), c("100.00", " ")],
    );
    h.exec.execute(buchen(A, "10.00")).await.unwrap();
    let consumer = decuma_commands::runtime::RuntimeConsumer {
        name: "runtime",
        exec: h.exec.clone(),
        runtime: fake.clone(),
        agent: Uuid::from_u128(0xa6),
        on_behalf_of: None,
        without_payroll: false,
    };
    Dispatcher::new(h.exec.pool.clone(), h.clock.clone(), vec![Arc::new(consumer)])
        .run_once()
        .await
        .unwrap();
    let kinds: Vec<_> = fake
        .done()
        .into_iter()
        .map(|(_, v, o)| {
            let v = match v {
                Verdict::Executable => "executable".to_string(),
                Verdict::NeedsHuman(r) | Verdict::Refused(r) => r.code,
            };
            let o = match o {
                Outcome::Executed { .. } => "executed".to_string(),
                Outcome::NeedsHuman(r) | Outcome::Refused(r) => r.code,
            };
            (v, o)
        })
        .collect();
    let k = |v: &str, o: &str| (v.to_string(), o.to_string());
    assert_eq!(
        kinds,
        [
            k("executable", "executed"),
            k("needs_human", "needs_human"),
            k("validation", "validation")
        ]
    );
    assert_eq!(count(&mut h, "select count(*) from beispiel_buchung").await, 2);
    assert_eq!(
        count(
            &mut h,
            "select count(*) from command_log where actor->>'kind' = 'agent' and begruendung = 'Beleg 17'
               and origin->>'display_name' = 'Belegleser'"
        )
        .await,
        1
    );
    h.db.drop().await.unwrap();
}
