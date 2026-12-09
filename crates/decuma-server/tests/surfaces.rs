//! Foundation 3: REST with OpenAPI, CLI and MCP generated from the registry; feature flags.
//! Needs DECUMA_DEV_POSTGRES_URL; no network.

use std::collections::BTreeSet;
use std::sync::Arc;

use decuma_api::Authenticate;
use decuma_cli::Client;
use decuma_commands::{
    Actor, BoxFuture, Code, Command, Ctx, Entry, Error, Flag, Freigabeklasse, Kind, Registry, Scope, Target, entry,
};
use decuma_core::{AccountId, MandantId, SettableClock, Uuid};
use decuma_server::App;
use decuma_store::DevDatabase;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::Connection;

const MUSTER: MandantId = MandantId(Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001));

// ---------- sample Commands ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct BuchenPayload {
    /// Amount in euro, as a decimal string.
    #[serde(rename = "amount")]
    betrag: decuma_core::Betrag,
    /// Booking text.
    text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct Echo {
    #[serde(rename = "amount")]
    betrag: decuma_core::Betrag,
    text: String,
}

struct Buchen;
impl Command for Buchen {
    const NAME: &'static str = "beispiel.buchen";
    const DESCRIPTION: &'static str = "Sample ledger write.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = BuchenPayload;
    type Output = Echo;
    async fn handle(p: BuchenPayload, ctx: &mut Ctx) -> Result<Echo, Error> {
        if p.betrag >= decuma_core::Betrag::from(1000) {
            ctx.warn(
                "beispiel.hoher_betrag",
                "The amount is unusually high; check it.",
                "Der Betrag ist ungewöhnlich hoch; prüfe ihn.",
            );
        }
        Ok(Echo {
            betrag: p.betrag,
            text: p.text,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Leer {}

struct Markiert;
impl Command for Markiert {
    const NAME: &'static str = "beispiel.markiert";
    const DESCRIPTION: &'static str = "Sample Command behind the flag beispiel.";
    const FLAG: Option<&'static str> = Some("beispiel");
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, _: &mut Ctx) -> Result<Value, Error> {
        Ok(json!({}))
    }
}

struct Lesen;
impl Command for Lesen {
    const NAME: &'static str = "beispiel.lesen";
    const DESCRIPTION: &'static str = "Sample query.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Value;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Value, Error> {
        ctx.warn(
            "beispiel.nur_gelesen",
            "Nothing was changed; change it with beispiel.buchen.",
            "Nichts wurde geändert; ändere es mit beispiel.buchen.",
        );
        Ok(json!({ "read": true }))
    }
}

const BEISPIEL: Flag = Flag {
    name: "beispiel",
    description: "Sample flag.",
};

fn registry(on: &[&str]) -> Registry {
    let mut entries: Vec<Entry> = decuma_server::entries();
    entries.extend([entry::<Buchen>(), entry::<Markiert>(), entry::<Lesen>()]);
    let mut flags = decuma_server::declared_flags();
    flags.push(BEISPIEL);
    Registry::new(entries, &flags, on)
}

/// Test-only authentication: the bearer token is `test:<Actor as JSON>`; the Mandant is the seed's.
struct TestAuth;
impl Authenticate for TestAuth {
    fn authenticate<'a>(
        &'a self,
        headers: &'a axum::http::HeaderMap,
        scope: Scope,
        _public: bool,
    ) -> BoxFuture<'a, Result<decuma_api::Caller, Error>> {
        Box::pin(async move {
            let token = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer test:"))
                .ok_or_else(|| Error::new(Code::NotAuthenticated, "no test token"))?;
            let actor: Actor =
                serde_json::from_str(token).map_err(|e| Error::new(Code::NotAuthenticated, e.to_string()))?;
            let target = match scope {
                Scope::Mandant => Target::Mandant(MUSTER),
                Scope::Account => Target::Account(AccountId(Uuid::from_u128(7))),
                Scope::Installation => Target::Installation,
            };
            Ok(decuma_api::Caller {
                actor,
                target,
                session: None,
                address: None,
                sprache: None,
            })
        })
    }
}

fn token(actor: Actor) -> String {
    format!("test:{}", serde_json::to_string(&actor).unwrap())
}

fn human() -> String {
    token(Actor::Human {
        account_id: AccountId(Uuid::from_u128(7)),
    })
}

struct Instance {
    db: DevDatabase,
    url: String,
    pool: sqlx::PgPool,
}

async fn start(db: Option<DevDatabase>, on: &[&str]) -> Instance {
    let db = match db {
        Some(db) => db,
        None => {
            let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").expect("DECUMA_DEV_POSTGRES_URL"))
                .await
                .unwrap();
            // The test Mandant the test authentication acts on, written directly.
            let mut admin = sqlx::PgConnection::connect_with(&db.admin).await.unwrap();
            sqlx::query(
                "insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart) values ($1, 'Muster GmbH', now(), 'juristische_person')",
            )
            .bind(MUSTER.0)
            .execute(&mut admin)
            .await
            .unwrap();
            db
        }
    };
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new("2026-01-10T09:00:00Z".parse().unwrap()));
    let app = App::with(
        pool.clone(),
        clock,
        registry(on),
        Arc::new(TestAuth),
        Arc::new(decuma_commands::HumansOnly),
        Default::default(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = decuma_server::router(app);
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    Instance { db, url, pool }
}

async fn post(url: &str, path: &str, token: &str, body: Value, key: Option<&str>) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .post(format!("{url}{path}"))
        .bearer_auth(token)
        .json(&body);
    if let Some(k) = key {
        req = req.header("idempotency-key", k);
    }
    let r = req.send().await.unwrap();
    (r.status().as_u16(), r.json().await.unwrap())
}

fn names(it: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    it.into_iter().collect()
}

/// The four surfaces of an instance: OpenAPI paths, REST routes that answer, CLI subcommands, MCP tools.
async fn surfaces(i: &Instance, r: &Registry) -> [BTreeSet<String>; 4] {
    let doc: Value = reqwest::get(format!("{}/v1/openapi.json", i.url))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let openapi = names(
        doc["paths"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|p| !p.starts_with("/v1/files"))
            .map(|p| p.rsplit('/').next().unwrap().to_string()),
    );
    let mut rest = BTreeSet::new();
    // One client for the probes (a client per call costs ~30 ms of set-up each).
    let client = reqwest::Client::new();
    for e in registry(&["beispiel"]).iter() {
        let kind = if e.kind == Kind::Command { "commands" } else { "queries" };
        // A body that is no envelope: a known name is refused as invalid after its lookup, an unknown
        // one as unknown_command, and nothing executes.
        let body: Value = client
            .post(format!("{}/v1/{kind}/{}", i.url, e.name))
            .bearer_auth(human())
            .json(&json!("x"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if body["code"] != "unknown_command" {
            rest.insert(e.name.to_string());
        }
    }
    let cli = names(decuma_cli::subcommands(r).iter().map(|c| c.get_name().to_string()));
    let client = Client::new(&i.url, Some(human()), None);
    let listed = decuma_mcp::handle(
        r,
        &client,
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await
    .unwrap();
    let mcp = names(
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["title"].as_str().unwrap().to_string()),
    );
    for t in listed["result"]["tools"].as_array().unwrap() {
        let name = t["name"].as_str().unwrap();
        assert!(
            r.iter().any(|e| decuma_mcp::tool_name(e.name) == name),
            "MCP tool {name} is not in the registry"
        );
    }
    [openapi, rest, cli, mcp]
}

#[tokio::test]
async fn every_registry_entry_exists_on_every_surface_and_a_flag_removes_it_everywhere() {
    let off = start(None, &[]).await;
    let r = registry(&[]);
    let all = names(r.iter().map(|e| e.name.to_string()));
    let mandant = names(
        r.iter()
            // MCP never offers what only a person may do (ADR 0046); it offers the installation's
            // reference queries.
            .filter(|e| {
                (e.scope == Scope::Mandant || (e.scope == Scope::Installation && e.kind == Kind::Query))
                    // A Freigabe a standing approval gives is offered; the policy decides per key.
                    && (e.standing_approval
                        || e.run_by == decuma_commands::RunBy::Decision
                        || (!e.human_inhaber_only && !e.zweiter_faktor))
                    && !e.fuer_team
                    && matches!(e.run_by, decuma_commands::RunBy::Anyone | decuma_commands::RunBy::Decision)
            })
            .map(|e| e.name.to_string()),
    );
    let [openapi, rest, cli, mcp] = surfaces(&off, &r).await;
    assert_eq!(openapi, all);
    assert_eq!(rest, all);
    assert_eq!(cli, all);
    assert_eq!(mcp, mandant);
    assert!(!all.contains("beispiel.markiert"));
    // A call to the flagged Command is answered exactly like a call to an unknown one.
    let (s1, b1) = post(&off.url, "/v1/commands/beispiel.markiert", &human(), json!({}), None).await;
    let (s2, b2) = post(&off.url, "/v1/commands/beispiel.unbekannt", &human(), json!({}), None).await;
    assert_eq!(
        (s1, b1["code"].clone(), b1["type"].clone()),
        (s2, b2["code"].clone(), b2["type"].clone())
    );
    assert_eq!(
        b1["detail"].as_str().unwrap().replace("markiert", "X"),
        b2["detail"].as_str().unwrap().replace("unbekannt", "X")
    );
    let r_help = decuma_server::cli(&r).render_long_help().to_string();
    assert!(!r_help.contains("beispiel.markiert"));

    // Same build, configuration changed, restarted.
    let on = start(Some(off.db), &["beispiel"]).await;
    let r = registry(&["beispiel"]);
    let [openapi, rest, cli, mcp] = surfaces(&on, &r).await;
    for set in [&openapi, &rest, &cli, &mcp] {
        assert!(set.contains("beispiel.markiert"), "{set:?}");
    }
    assert!(
        decuma_server::cli(&r)
            .render_long_help()
            .to_string()
            .contains("beispiel.markiert")
    );
    on.db.drop().await.unwrap();
}

/// An installation's hidden entries: here every `beispiel.lesen` and `beispiel.buchen`, seen by the
/// Account 9 only.
struct Verborgen;
impl decuma_commands::Hidden for Verborgen {
    fn hides(&self, name: &str) -> bool {
        matches!(name, "beispiel.lesen" | "beispiel.buchen")
    }
    fn admits<'a>(&'a self, _: &'a sqlx::PgPool, actor: &'a Actor) -> BoxFuture<'a, bool> {
        let ja = matches!(actor, Actor::Human { account_id } if account_id.0 == Uuid::from_u128(9));
        Box::pin(async move { ja })
    }
}

/// A second server on the instance's database, with [`Verborgen`] and `policy`; its URL.
async fn with_hidden(i: &Instance, policy: Arc<dyn decuma_commands::Policy>) -> String {
    let app = App::with(
        i.pool.clone(),
        Arc::new(SettableClock::new("2026-01-10T09:00:00Z".parse().unwrap())),
        registry(&[]),
        Arc::new(TestAuth),
        policy,
        decuma_commands::Services::default().with(decuma_commands::HiddenEntries(Arc::new(Verborgen))),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, decuma_server::router(app)).await.unwrap() });
    url
}

#[tokio::test]
async fn a_hidden_entry_answers_lists_and_suggests_like_an_unknown_name_to_whom_the_hook_does_not_admit() {
    let i = start(None, &[]).await;
    let url = with_hidden(&i, Arc::new(decuma_commands::HumansOnly)).await;
    let client = reqwest::Client::new();
    // The raw answer, status and body, with the name asked for replaced by X.
    let roh = async |path: &str, token: Option<String>, body: Value| {
        let mut r = client.post(format!("{url}{path}")).json(&body);
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let r = r.send().await.unwrap();
        let name = path.rsplit('/').next().unwrap().to_string();
        (r.status().as_u16(), r.text().await.unwrap().replace(&name, "X"))
    };
    let neun = token(Actor::Human {
        account_id: AccountId(Uuid::from_u128(9)),
    });
    for wer in [Some(human()), None] {
        // Signed in but not admitted, or signed out; a body that is no envelope is not even read.
        for body in [json!({}), json!("x")] {
            let unbekannt = roh("/v1/queries/beispiel.nichtda", wer.clone(), body.clone()).await;
            assert_eq!(unbekannt.0, 404, "{unbekannt:?}");
            assert_eq!(
                roh("/v1/queries/beispiel.lesen", wer.clone(), body.clone()).await,
                unbekannt
            );
            // Nor does the other kind's path name it.
            assert_eq!(
                roh("/v1/commands/beispiel.lesen", wer.clone(), body.clone()).await,
                unbekannt
            );
        }
    }
    // "Did you mean" names the same area without the hidden entries.
    let (_, r) = post(&url, "/v1/commands/beispiel.nichtda", &human(), json!({}), None).await;
    assert!(
        !r.to_string().contains("beispiel.buchen") && !r.to_string().contains("beispiel.lesen"),
        "{r}"
    );
    // The OpenAPI document leaves them out.
    let doc: Value = reqwest::get(format!("{url}/v1/openapi.json"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let paths = doc["paths"].as_object().unwrap();
    assert!(paths.len() > 10);
    assert!(
        paths
            .keys()
            .all(|p| !p.ends_with("beispiel.lesen") && !p.ends_with("beispiel.buchen"))
    );
    // The admitted caller uses them as any entry.
    let (s, r) = post(&url, "/v1/queries/beispiel.lesen", &neun, json!({}), None).await;
    assert_eq!((s, r["read"].as_bool()), (200, Some(true)), "{r}");
    i.db.drop().await.unwrap();
}

/// Over `decuma mcp` (stdio, through REST) a hidden tool answers as an unknown one whatever its
/// arguments, before the bridge checks any (#68).
#[tokio::test]
async fn a_hidden_tool_over_stdio_answers_like_an_unknown_one() {
    let i = start(None, &[]).await;
    let url = with_hidden(&i, Arc::new(decuma_commands::HumansOnly)).await;
    let r = registry(&[]);
    let call = async |wer: String, name: &str, arguments: Value| {
        let res = decuma_mcp::handle(
            &r,
            &Client::new(&url, Some(wer), None),
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments } }),
        )
        .await
        .unwrap();
        res["result"].to_string().replace(name, "X")
    };
    let voll = json!({ "payload": { "amount": "10.00", "text": "Stift" }, "rationale": "Test" });
    for arguments in [json!({}), json!({ "wrong": 1 }), voll.clone()] {
        let unbekannt = call(human(), "beispiel_nichtda", arguments.clone()).await;
        assert!(unbekannt.contains("unknown_command"), "{unbekannt}");
        assert_eq!(call(human(), "beispiel_buchen", arguments).await, unbekannt);
    }
    let neun = token(Actor::Human {
        account_id: AccountId(Uuid::from_u128(9)),
    });
    let r9 = call(neun, "beispiel_buchen", voll).await;
    assert!(r9.contains(r#""isError":false"#), "{r9}");
    i.db.drop().await.unwrap();
}

/// A policy that refuses every Command, `command.batch` included.
struct Refuses;
impl decuma_commands::Policy for Refuses {
    fn admit<'a>(
        &'a self,
        db: &'a mut sqlx::PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<decuma_commands::Access, Error>> {
        decuma_commands::HumansOnly.admit(db, actor, target)
    }
    fn decide<'a>(
        &'a self,
        _: &'a mut sqlx::PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a Value,
        _: Option<&'a decuma_commands::Origin>,
    ) -> BoxFuture<'a, Result<decuma_commands::Decision, Error>> {
        Box::pin(async { Err(Error::new(Code::NotAllowed, "refused")) })
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut sqlx::PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }
    fn limit<'a>(
        &'a self,
        _: &'a mut sqlx::PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

/// A refused batch records a hidden Command as it records an unknown name (#68).
#[tokio::test]
async fn a_refused_batch_records_a_hidden_command_like_an_unknown_one() {
    let i = start(None, &[]).await;
    let url = with_hidden(&i, Arc::new(Refuses)).await;
    for name in ["beispiel.nichtda", "beispiel.buchen"] {
        let batch = json!({ "payload": { "command": name, "items": [{ "payload": {} }] }, "rationale": "Test" });
        let (s, b) = post(&url, "/v1/commands/command.batch", &human(), batch, None).await;
        assert_eq!((s, b["code"].as_str()), (403, Some("not_allowed")), "{b}");
    }
    let mut tx = decuma_store::begin_mandant(&i.pool, MUSTER).await.unwrap();
    let tried: Vec<Value> = sqlx::query_scalar("select payload from command_attempt")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    let leer = json!({ "command": null, "items": 1 });
    assert_eq!(tried, [leer.clone(), leer]);
    drop(tx);
    i.db.drop().await.unwrap();
}

#[tokio::test]
async fn unknown_flag_stops_the_start() {
    let err = decuma_server::registry("eric,nonsense").err().unwrap().to_string();
    assert!(
        err.contains("unknown feature flag \"nonsense\"") && err.contains("eric"),
        "{err}"
    );
    assert!(decuma_server::registry("eric").is_ok());
}

#[tokio::test]
async fn needs_human_on_every_surface_executes_nothing_and_records_attempts() {
    let i = start(None, &[]).await;
    let r = registry(&[]);
    let regel = token(Actor::Regel { id: Uuid::from_u128(9) });
    let payload = json!({ "amount": "100.00", "text": "Miete" });

    let (status, body) = post(
        &i.url,
        "/v1/commands/beispiel.buchen",
        &regel,
        json!({ "payload": payload }),
        None,
    )
    .await;
    assert_eq!((status, body["code"].as_str()), (403, Some("needs_human")));

    let m = decuma_server::cli(&r)
        .try_get_matches_from([
            "decuma",
            "beispiel.buchen",
            "--url",
            &i.url,
            "--amount",
            "100.00",
            "--text",
            "Miete",
            "--output",
            "json",
        ])
        .unwrap();
    let (name, sub) = m.subcommand().unwrap();
    assert_eq!(decuma_cli::run(&r, name, sub, Some(regel.clone())).await, 6);

    let client = Client::new(&i.url, Some(regel), None);
    let res = decuma_mcp::handle(
        &r,
        &client,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "beispiel_buchen", "arguments": { "payload": payload, "rationale": "Test" } } }),
    )
    .await
    .unwrap();
    assert_eq!(res["result"]["isError"], true);
    assert_eq!(res["result"]["structuredContent"]["code"], "needs_human");

    let mut tx = decuma_store::begin_mandant(&i.pool, MUSTER).await.unwrap();
    let (log, attempts): (i64, i64) = sqlx::query_as(
        "select (select count(*) from command_log), (select count(*) from command_attempt where code = 'needs_human')",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!((log, attempts), (0, 3));
    drop(tx);
    i.db.drop().await.unwrap();
}

/// The same key runs a Command once; a key that cannot work is refused before anything runs, and
/// the refusal says what is wrong with it and names the header (https://decuma.de/en/docs/developers/sdks, Idempotency).
#[tokio::test]
async fn idempotency_key_over_rest_runs_once() {
    let i = start(None, &["beispiel"]).await;
    let body = json!({ "payload": { "amount": "100.00", "text": "Miete" }, "rationale": "Monatsmiete" });
    let a = post(
        &i.url,
        "/v1/commands/beispiel.buchen",
        &human(),
        body.clone(),
        Some("k-1"),
    )
    .await;
    let b = post(&i.url, "/v1/commands/beispiel.buchen", &human(), body, Some("k-1")).await;
    assert_eq!(a, (200, json!({ "amount": "100.00", "text": "Miete" })));
    assert_eq!(
        (b.0, &b.1["amount"], &b.1["warnings"][0]["code"]),
        (200, &json!("100.00"), &json!("dublette")),
        "the first result, marked as a repeat: {b:?}"
    );
    let mut tx = decuma_store::begin_mandant(&i.pool, MUSTER).await.unwrap();
    let n: i64 = sqlx::query_scalar("select count(*) from command_log")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(n, 1);
    drop(tx);
    let lang = "k".repeat(256);
    for (path, key, detail) in [
        ("/v1/commands/beispiel.buchen", "", "is empty"),
        ("/v1/commands/beispiel.buchen", lang.as_str(), "256 characters"),
    ] {
        let (s, r) = post(&i.url, path, &human(), json!({ "payload": {} }), Some(key)).await;
        assert_eq!((s, r["code"].as_str()), (422, Some("validation")), "{r}");
        assert!(
            r["detail"].as_str().unwrap().contains(detail)
                && r["next_step"].as_str().unwrap().contains("Idempotency-Key"),
            "{r}"
        );
    }
    // Every Command takes a key (od-ext item 4): a repeat returns the first result.
    let h = human();
    let mut r = vec![];
    for _ in 0..2 {
        let body = json!({ "payload": {} });
        r.push(post(&i.url, "/v1/commands/beispiel.markiert", &h, body, Some("k-2")).await);
    }
    let (erst, wieder) = (&r[0], &r[1]);
    assert_eq!((erst.0, wieder.0), (200, 200), "{erst:?} {wieder:?}");
    i.db.drop().await.unwrap();
}

fn snapshot(name: &str, actual: &str) {
    let path = format!("{}/tests/snapshots/{name}.txt", env!("CARGO_MANIFEST_DIR"));
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::write(&path, actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        actual, expected,
        "snapshot {name} differs; rerun with UPDATE_SNAPSHOTS=1 and review the diff"
    );
}

/// The CLI and MCP references of the docs (`docs/src/generated/`), from the same open build with
/// every flag on as openapi.json: one entry per subcommand with its long help, and the MCP tool
/// catalogue as `tools/list` answers it. `scripts/docs-gen.sh` rewrites them (UPDATE_OPENAPI=1).
#[test]
fn committed_cli_and_mcp_references_are_current() {
    let declared = decuma_server::declared_flags();
    let on: Vec<&str> = declared.iter().map(|f| f.name).collect();
    let r = Registry::new(decuma_server::entries(), &declared, &on);
    let mut root = decuma_server::cli(&r).term_width(100);
    root.build();
    let cli: Vec<Value> = root
        .get_subcommands()
        .filter(|c| !c.is_hide_set() && c.get_name() != "help")
        .map(|c| {
            json!({
                "name": c.get_name(),
                "about": c.get_about().map(|s| s.to_string()).unwrap_or_default(),
                "help": c.clone().render_long_help().to_string(),
            })
        })
        .collect();
    let root_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    for (file, v) in [
        ("cli.json", json!(cli)),
        ("mcp.json", json!(decuma_mcp::tools(&r, None))),
    ] {
        let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
        let path = format!("{root_dir}/docs/src/generated/{file}");
        if std::env::var("UPDATE_OPENAPI").is_ok() {
            std::fs::write(&path, &text).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            text,
            "docs/src/generated/{file} is out of date; run scripts/docs-gen.sh (UPDATE_OPENAPI=1)"
        );
    }
}

#[test]
fn cli_help_snapshots() {
    let r = registry(&["beispiel"]);
    let mut root = decuma_server::cli(&r).term_width(100);
    snapshot("root", &root.render_help().to_string());
    for name in ["beispiel.buchen", "beispiel.lesen"] {
        let sub = root.find_subcommand_mut(name).unwrap();
        snapshot(name, &sub.clone().term_width(100).render_help().to_string());
    }
}

#[test]
fn committed_openapi_document_is_current_and_valid() {
    // The committed document describes the open build with every flag on.
    let declared = decuma_server::declared_flags();
    let on: Vec<&str> = declared.iter().map(|f| f.name).collect();
    let doc = decuma_api::openapi(&Registry::new(decuma_server::entries(), &declared, &on));
    let text = serde_json::to_string_pretty(&doc).unwrap() + "\n";
    // Two types with one name get a number from the generator (`Zeile2`), which moves when the
    // registry grows and leaks into the SDK types: name such a type with #[schemars(rename = "..")].
    let schemas = doc["components"]["schemas"].as_object().unwrap();
    let numbered: Vec<&String> = schemas
        .keys()
        .filter(|k| {
            let base = k.trim_end_matches(|c: char| c.is_ascii_digit());
            base.len() < k.len() && schemas.contains_key(base)
        })
        .collect();
    assert!(
        numbered.is_empty(),
        "schema names numbered by the generator: {numbered:?}"
    );
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let path = format!("{root}/openapi/openapi.json");
    if std::env::var("UPDATE_OPENAPI").is_ok() {
        std::fs::write(&path, &text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap_or_default(),
        text,
        "openapi/openapi.json is out of date; run the tests with UPDATE_OPENAPI=1"
    );
    let schema: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{root}/openapi/schema/oas-3.1-2022-10-07.json")).unwrap(),
    )
    .unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(
        !validator.is_valid(&json!({ "openapi": "3.1.0", "paths": {} })),
        "the validator must reject a document without info"
    );
    for d in [doc, decuma_api::openapi(&registry(&["beispiel"]))] {
        let errors: Vec<String> = validator.iter_errors(&d).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }
}

/// A type named like the refusal schema of every route (Problem) is never replaced silently: the
/// document refuses to build (train34, a capture problem type named Problem).
#[test]
fn a_schema_named_problem_fails_the_document() {
    #[derive(Serialize, schemars::JsonSchema)]
    struct Problem {
        reason: String,
    }
    struct Zeigt;
    impl Command for Zeigt {
        const NAME: &'static str = "beispiel.zeigt";
        const DESCRIPTION: &'static str = "Sample query with an output named Problem.";
        const KIND: Kind = Kind::Query;
        type Payload = Leer;
        type Output = Problem;
        async fn handle(_: Leer, _: &mut Ctx) -> Result<Problem, Error> {
            Ok(Problem { reason: String::new() })
        }
    }
    let r = Registry::new(vec![entry::<Zeigt>()], &[], &[]);
    let x = std::panic::catch_unwind(|| decuma_api::openapi(&r));
    assert!(x.is_err(), "the document must not replace a schema named Problem");
}

#[tokio::test]
async fn warnings_reach_rest_cli_and_mcp_without_blocking() {
    let i = start(None, &[]).await;
    let r = registry(&[]);
    let hoch = json!({ "amount": "5000.00", "text": "Server" });
    let (status, body) = post(
        &i.url,
        "/v1/commands/beispiel.buchen",
        &human(),
        json!({ "payload": hoch }),
        None,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["warnings"][0]["code"], "beispiel.hoher_betrag");
    let client = Client::new(&i.url, Some(human()), None);
    let res = decuma_mcp::handle(
        &r,
        &client,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "beispiel_buchen", "arguments": { "payload": hoch, "rationale": "Test" } } }),
    )
    .await
    .unwrap();
    assert_eq!(res["result"]["isError"], false);
    assert_eq!(
        res["result"]["structuredContent"]["result"]["warnings"][0]["code"],
        "beispiel.hoher_betrag"
    );
    let out = client
        .call(Kind::Command, "beispiel.buchen", hoch, None, None)
        .await
        .unwrap();
    assert_eq!(
        out["warnings"].as_array().unwrap().len(),
        1,
        "the CLI's JSON output is this body"
    );
    let (_, plain) = post(
        &i.url,
        "/v1/commands/beispiel.buchen",
        &human(),
        json!({ "payload": { "amount": "10.00", "text": "Stift" } }),
        None,
    )
    .await;
    assert!(plain.get("warnings").is_none());
    // A query carries its warnings the same way, by the one mechanism of the executor, with the
    // Command its text names.
    let expected = json!([{ "code": "beispiel.nur_gelesen", "text": "Nothing was changed; change it with beispiel.buchen.", "next_command": "beispiel.buchen" }]);
    let (status, body) = post(&i.url, "/v1/queries/beispiel.lesen", &human(), json!({}), None).await;
    assert_eq!((status, &body["warnings"]), (200, &expected), "{body}");
    let res = decuma_mcp::handle(
        &r,
        &client,
        &json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "beispiel_lesen", "arguments": { "payload": {} } } }),
    )
    .await
    .unwrap();
    assert_eq!(
        res["result"]["structuredContent"]["result"]["warnings"], expected,
        "{res}"
    );
    i.db.drop().await.unwrap();
}

/// `--help` names allowed values, the shape of nested fields, required fields and exit code 11;
/// a boolean flag can be set to false.
#[test]
fn cli_help_names_values_and_a_boolean_can_be_false() {
    let r = registry(&[]);
    let mut root = decuma_server::cli(&r);
    let help = root
        .find_subcommand_mut("bank_profile.create")
        .unwrap()
        .render_help()
        .to_string();
    for part in [
        "(required)",
        "TT-MM-JJJJ",
        "encoding: utf-8 | iso-8859-1",
        "11 second factor required",
    ] {
        assert!(help.contains(part), "{part} missing in:\n{help}");
    }
    let m = decuma_server::cli(&r)
        .try_get_matches_from([
            "decuma",
            "master_data.set_from",
            "--valid-from",
            "2026-01-01",
            "--kleinunternehmer=false",
            "--dauerfristverlaengerung",
        ])
        .unwrap();
    let (name, sub) = m.subcommand().unwrap();
    assert_eq!(
        decuma_cli::payload(&r, name, sub).unwrap(),
        json!({ "valid_from": "2026-01-01", "kleinunternehmer": false, "dauerfristverlaengerung": true })
    );
}

/// D-262: a person never reads a Command name; the Verlauf names every write Command in words.
#[test]
fn every_write_command_has_a_label() {
    let fehlt: Vec<&str> = decuma_server::entries()
        .iter()
        .filter(|e| e.kind == decuma_commands::Kind::Command)
        .map(|e| e.name)
        .filter(|n| decuma_commands::bezeichnung::bezeichnung(n, decuma_commands::Sprache::De).is_none())
        .collect();
    assert!(fehlt.is_empty(), "write Commands without a label: {fehlt:?}");
}

/// What only a person does, by design, among the operations of the web app: never a tool of a
/// program (ADR 0046, 0047). Every other operation of the app is open to an API-Schlüssel with
/// the Freigabeklasse it needs, over REST, the CLI and MCP alike. A name ending in `.` covers every
/// operation with that prefix.
const HUMAN_ONLY: &[(&str, &str)] = &[
    // A program acts for one Mandant, never as a person.
    (
        "account.",
        "the person's own Account: registration, sign-in data, password, second factor, legal texts, deletion",
    ),
    ("session.", "sessions are a person's sign-in; a program holds a key"),
    (
        "access.flags",
        "the flags as they apply to a signed-in person; a program reads the installation's (installation.flags)",
    ),
    ("invitation.accept", "the invited person accepts for themselves"),
    ("invitation.get", "the invited person reads their invitation"),
    ("invitation.register", "the invited person registers"),
    ("notification.settings", "a person's own notification channels"),
    ("notification.set_settings", "a person's own notification channels"),
    ("notification.mark_read", "a person's own inbox"),
    ("push.subscribe", "a person's browser or device"),
    (
        "oauth.request",
        "the consent screen of a connecting app is the person's",
    ),
    ("oauth.consent", "a person grants an app access, with the second factor"),
    (
        "mandant.create",
        "a key belongs to one existing Mandant; a person creates Mandanten",
    ),
    (
        "mandant.list",
        "the Mandanten of a person's Account; a key sees its own (mandant.get)",
    ),
    (
        "mandant.overview",
        "the Mandanten of a person's Account; a key sees its own (mandant.get, advisor_firm.list)",
    ),
    (
        "access.leave",
        "a person gives up their own Zugriff; a program never ends the access of the person it acts for",
    ),
    (
        "mandant.set_client",
        "the client label orders the Mandanten of the Inhaber's own Account, a list only a person's session sees",
    ),
    // Credentials, rights and ownership: a program never widens its own access.
    (
        "api_key.create",
        "a person creates keys, with the second factor; the secret is shown to them once",
    ),
    ("api_key.revoke", "a person manages the keys"),
    (
        "approval_policy.set_cell",
        "the Freigaberichtlinie decides what a program may do alone",
    ),
    (
        "auto_booking.set",
        "whether Decuma books alone is the Inhaber's, with the second factor",
    ),
    (
        "delegation.set_major_decisions",
        "what a key decides for the person is the Inhaber's, with the second factor",
    ),
    (
        "access.invite",
        "who may see and change the books is the Inhaber's decision",
    ),
    (
        "access.revoke",
        "who may see and change the books is the Inhaber's decision",
    ),
    (
        "access.set_read_only",
        "who may see and change the books is the Inhaber's decision",
    ),
    (
        "access.set_permissions",
        "who may see and change the books is the Inhaber's decision",
    ),
    ("invitation.send_again", "team invitations are the Inhaber's"),
    ("invitation.link", "team invitations are the Inhaber's"),
    ("invitation.withdraw", "team invitations are the Inhaber's"),
    ("ownership.transfer", "transferring the Mandant, with the second factor"),
    ("release.request", "a team member asks the Inhaber for a Freigabe"),
    (
        "confirmation.accept",
        "the confirmation the Freigaberichtlinie asks of a person",
    ),
    (
        "confirmation.reject",
        "the confirmation the Freigaberichtlinie asks of a person",
    ),
    ("mandant.delete", "irreversible; password and second factor"),
    // The Freigabe of a filing: a person releases exactly the values shown, bound to their hash.
    ("filing.release", "Freigabe of a Meldung, bound to its hash"),
    (
        "zusammenfassende_meldung.release",
        "Freigabe of a Meldung, bound to its hash",
    ),
    (
        "lohnsteuer_anmeldung.release",
        "Freigabe of a Meldung, bound to its hash",
    ),
    (
        "dauerfristverlaengerung.release",
        "Freigabe of a Meldung, bound to its hash",
    ),
    (
        "umsatzsteuererklaerung.release",
        "Freigabe of a Meldung, bound to its hash",
    ),
    (
        "koerperschaftsteuererklaerung.release",
        "Freigabe of a Meldung, bound to its hash",
    ),
    (
        "gewerbesteuererklaerung.release",
        "Freigabe of a Meldung, bound to its hash",
    ),
    ("euer.release", "Freigabe of a Meldung, bound to its hash"),
    ("ebilanz.release", "Freigabe of a Meldung, bound to its hash"),
    ("opening_ebilanz.release", "Freigabe of a Meldung, bound to its hash"),
    (
        "feststellungserklaerung.release",
        "Freigabe of a Meldung, bound to its hash",
    ),
    ("est.release", "Freigabe of a Meldung, bound to its hash"),
    (
        "migration.apply",
        "a person applies the takeover of earlier books, bound to the hash of its analysis",
    ),
    (
        "sv_meldung.record",
        "the SV-Meldeportal is filled by a person by hand only",
    ),
    (
        "bank_transaction.mark_duplicates",
        "the Inhaber marks Bankumsätze read twice after seeing the list, bound to its digest (ADR 0060)",
    ),
    (
        "question.settle_booked",
        "a one-off repair over all booked cases of the Mandant; the Inhaber runs it after its dry run",
    ),
];

/// What only a person releases, by design, through Commands a program may otherwise use: its call is
/// executed, saved and logged, the hold of the Beleg stays (warning `hold_needs_person`; proved by
/// work1 an_agent_correction_leaves_*). The reason of all three: checking what was read against
/// the Beleg works only independently of the reading, which the product cannot establish for a
/// program. The description of each Command says it.
const HUMAN_ONLY_RELEASE: &[(&str, &str)] = &[
    (
        "beleg_data.correct",
        "a picture differing from the data of the invoice; a dish at 19 percent on a Bewirtungsbeleg",
    ),
    ("question.answer", "an amount changed by hand: who changed it and why"),
    ("beleg.read_again", "a new reading lifts no hold of the earlier one"),
];

/// The Commands and queries the web app calls: every quoted registry name in `app/src` (the
/// strings files aside), names built as `${prefix}.verb` from a quoted prefix of the same file, and
/// `file.get` for the file route `GET /v1/files/{hash}`. Other `/v1/` paths are refused.
fn app_operations(known: &BTreeSet<&str>) -> BTreeSet<String> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
            let (p, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            if p.is_dir() && name != "strings" {
                walk(&p, out);
            } else if (name.ends_with(".ts") || name.ends_with(".svelte"))
                && name != "api.gen.ts"
                && !name.starts_with("strings")
            {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src"),
        &mut files,
    );
    let mut used = BTreeSet::new();
    for f in files {
        let s = std::fs::read_to_string(&f).unwrap();
        let b = s.as_bytes();
        let (mut quoted, mut suffixes) = (vec![], vec![]);
        let mut i = 0;
        while i < b.len() {
            let j = i + b[i..]
                .iter()
                .take_while(|c| c.is_ascii_lowercase() || **c == b'_' || **c == b'.')
                .count();
            if j == i {
                i += 1;
                continue;
            }
            let (vor, nach) = (i.checked_sub(1).map(|k| b[k]), b.get(j).copied());
            if vor.is_some_and(|q| matches!(q, b'\'' | b'"' | b'`')) && nach == vor {
                quoted.push(&s[i..j]);
            } else if vor == Some(b'}') && nach == Some(b'`') && b[i] == b'.' {
                suffixes.push(&s[i..j]);
            }
            i = j;
        }
        for t in &quoted {
            if known.contains(t) {
                used.insert(t.to_string());
            }
        }
        for v in suffixes {
            for p in &quoted {
                if known.contains(format!("{p}{v}").as_str()) {
                    used.insert(format!("{p}{v}"));
                }
            }
        }
        // `bank_logo`: an image copy of the logo address bank_connection.banks gives a key as well.
        for (k, _) in s.match_indices("/v1/") {
            let rest = &s[k + 4..];
            assert!(
                [
                    "commands/",
                    "queries/",
                    "files",
                    "openapi.json",
                    "${kind}/",
                    "${K}/",
                    "bank_logo"
                ]
                .iter()
                .any(|p| rest.starts_with(p)),
                "{}: the app calls a route outside the registry: {}",
                f.display(),
                &rest[..rest.len().min(40)]
            );
            if rest.starts_with("dateien/") {
                used.insert("file.get".into());
            }
        }
    }
    used
}

/// Parity guard (owner 2026-11-26): an agent runs all administration and bookkeeping over the API.
/// Every Command and query the web app uses is a tool for a program (an API-Schlüssel with every
/// Freigabeklasse: MCP `tools/list`, and so REST and the CLI), unless it is on [`HUMAN_ONLY`] with
/// its reason; nothing on that list is offered to programs.
#[test]
fn every_operation_of_the_app_is_open_to_an_api_schluessel_or_human_by_design() {
    let entries = decuma_server::entries();
    let known: BTreeSet<&str> = entries.iter().map(|e| e.name).collect();
    let used = app_operations(&known);
    assert!(
        used.len() > 300 && used.contains("file.store") && used.contains("umsatzsteuererklaerung.get"),
        "{used:?}"
    );
    let covers = |h: &str, n: &str| if h.ends_with('.') { n.starts_with(h) } else { n == h };
    // A Command marked RunBy::Person carries its reason in the mark (the year lock, ADR 0042).
    let human = |n: &str| {
        HUMAN_ONLY.iter().any(|(h, _)| covers(h, n))
            || entries
                .iter()
                .any(|e| e.name == n && e.run_by == decuma_commands::RunBy::Person)
    };
    let offered = |n: &str| entries.iter().any(|e| e.name == n && decuma_mcp::offered(e));
    let gaps: Vec<&String> = used.iter().filter(|n| !human(n) && !offered(n)).collect();
    assert!(
        gaps.is_empty(),
        "the app uses these, but no API-Schlüssel can: make them programmatic or add them to HUMAN_ONLY with the reason: {gaps:?}"
    );
    for (h, reason) in HUMAN_ONLY {
        let covered: Vec<&str> = known.iter().copied().filter(|n| covers(h, n)).collect();
        assert!(
            !reason.is_empty() && covered.iter().any(|n| used.contains(*n)),
            "{h}: no reason, or the app does not use it"
        );
        // Under a standing approval the policy, not the tool list, keeps the Freigabe a person's.
        let standing = |n: &str| {
            entries
                .iter()
                .any(|e| e.name == n && (e.standing_approval || e.run_by == decuma_commands::RunBy::Decision))
        };
        assert!(
            !covered.iter().any(|n| offered(n) && !standing(n)),
            "{h} is on HUMAN_ONLY but offered to programs"
        );
    }
    for (n, reason) in HUMAN_ONLY_RELEASE {
        let e = entries.iter().find(|e| e.name == *n).unwrap_or_else(|| panic!("{n}"));
        assert!(
            !reason.is_empty() && decuma_mcp::offered(e) && e.description.contains("only a person releases"),
            "{n}: a program uses it, and its description says what only a person releases"
        );
    }
}

/// The internal reference a text carries (kb paths, decision and ticket ids, ADRs, code paths,
/// verification state), if any; ADR 0039.
fn intern(text: &str) -> Option<String> {
    let t = text.replace('\n', " ");
    let woerter: Vec<&str> = t.split(|c: char| c.is_whitespace() || "(),;:\"".contains(c)).collect();
    for (i, w) in woerter.iter().enumerate() {
        let next = woerter.get(i + 1).copied().unwrap_or_default();
        let zahl = |s: &str| s.chars().next().is_some_and(|c| c.is_ascii_digit());
        let treffer = *w == "kb"
            || w.ends_with(".md")
            || w.starts_with("docs/")
            || w.starts_with("regelwerk/")
            || w.contains("::")
            || (w.starts_with("D-") && zahl(&w[2..]))
            || (w.starts_with('#') && w.len() > 2 && zahl(&w[1..]))
            || (*w == "ADR" && zahl(next))
            || ([
                "Books",
                "Reports",
                "Work",
                "Filing",
                "Migration",
                "Foundation",
                "Lohn",
                "Verwaltung",
                "Privat",
                "Year-end",
                "SDKs",
            ]
            .contains(w)
                && zahl(next));
        if treffer {
            return Some(format!("{w} {next}"));
        }
    }
    [
        "Verifikationsstatus",
        "nicht verifiziert",
        "StB-Frage",
        "nicht amtlich belegt",
        // A path in the code.
        "::",
    ]
    .into_iter()
    .find(|x| t.contains(x))
    .map(String::from)
}

fn texte_pruefen(v: &Value, wo: &str, funde: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                if let (true, Value::String(s)) = (["description", "title", "summary"].contains(&k.as_str()), x)
                    && let Some(f) = intern(s)
                {
                    funde.push(format!("{wo}: {f}: {}", s.chars().take(120).collect::<String>()));
                }
                texte_pruefen(x, wo, funde);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| texte_pruefen(x, wo, funde)),
        _ => {}
    }
}

/// Trust rule (ADR 0039, api-run H9): no agent-facing text of a schema, Command or tool names an
/// internal reference: the OpenAPI document and the MCP tool list.
#[test]
fn no_schema_or_tool_text_names_an_internal_reference() {
    assert!(intern("leaves the Finanzamt out (kb foundation/steuernummer-elster-format.md).").is_some());
    assert!(intern("(Books 4)").is_some() && intern("§ 14 Abs. 4 Satz 1 Nr. 8 UStG").is_none());
    // Every flag on: a flagged Command's texts count too.
    let flags = decuma_server::declared_flags();
    let on: Vec<&str> = flags.iter().map(|f| f.name).collect();
    let r = Registry::new(decuma_server::entries(), &flags, &on);
    let mut funde = vec![];
    texte_pruefen(&decuma_api::openapi(&r), "openapi", &mut funde);
    for t in decuma_mcp::tools(&r, None) {
        texte_pruefen(&t, t["name"].as_str().unwrap_or_default(), &mut funde);
    }
    assert!(funde.is_empty(), "{} texts:\n{}", funde.len(), funde.join("\n"));
}

/// An MCP client loads a tool whole when it finds it, and many clients load the whole list: every
/// flag on, the list and its largest tool stay within these sizes (characters of the definition as
/// listed). `MCP_TOOLS_OUT=<file>` writes the list for measuring.
#[test]
fn the_mcp_tool_list_stays_small() {
    let flags = decuma_server::declared_flags();
    let on: Vec<&str> = flags.iter().map(|f| f.name).collect();
    let r = Registry::new(decuma_server::entries(), &flags, &on);
    let tools = decuma_mcp::tools(&r, None);
    if let Ok(p) = std::env::var("MCP_TOOLS_OUT") {
        std::fs::write(p, serde_json::to_string(&tools).unwrap()).unwrap();
    }
    let size = |t: &Value| t.to_string().len();
    let total: usize = tools.iter().map(size).sum();
    let largest = tools.iter().max_by_key(|t| size(t)).unwrap();
    // 2026-11-29: 840,774 characters and 22,781 for the largest before the compaction (ADR 0018),
    // 606,337 and 17,649 (buchung_record) after. 2026-11-30, with the rules of § 14c, Bewirtung and
    // useful life in the capture: 630,000 and 17,870; with the period of supply per line, the latest
    // receipt and the currency of a euro capture: 641,000 and 19,632; under 18,000 again after the compaction
    // of nullable fields, constants, defaults and decimals and shorter texts. No shape repeats inside
    // buchung_record, so a `$defs` of its own would save next to nothing. 2026-12-02: 18,102 with the
    // tax an invoice shows on an asset line without a rate (the GWG limits on the Nettowert).
    // 2026-12-05: 659,400 with the decisions a key the Inhaber lets decide for the person may take.
    // 2026-12-08: the CSV column recognition (bank_file.recognize, bank_profile.delete, answers), and
    // the Einkommensteuererklärung on the way eric (est.release_document, weg): 668,486 together.
    // With the person's own entries for a topic not computed (input.set own_entry, result.not_computed): 668,564.
    // With tax_return.questions, whose payload is the typed situation of 15 Merkmale (13,600): 682,200.
    // Measured again with the interview showing every Merkmal and the storage retries: 682,220, no new tool.
    // With bescheid.read, the reading of a Bescheid from its files (#58): 683,785.
    // Measured again on the merge with the plain wording (#55): 683,785, no new tool.
    // With the Belegabruf (#54, prefill.fetch, prefill.list, prefill.adopt behind eric): 686,777.
    // With the cards for conversational clients (#66, tax_return.cards; tax_return.effect takes a
    // proposed Angabe): 687,901.
    // Measured again on the merge with the Bescheid labels (#69): 687,901, no new tool.
    // With bank_transaction.retire_duplicate (#44) and the case's duplicate_of: 689,532.
    // Measured on the merge with the joint estimate (#32, the spouse statement): 689,955.
    assert!(total <= 690_000, "{total}");
    assert!(size(largest) <= 18_150, "{}: {}", largest["name"], size(largest));
    // A list names the columns its filter takes; another key is refused by the schema already.
    let liste = tools.iter().find(|t| t["name"] == "bank_transaction_list").unwrap();
    let f = &liste["inputSchema"]["properties"]["payload"]["properties"]["filter"];
    assert_eq!(
        (f["properties"]["state"]["type"].as_str(), &f["additionalProperties"]),
        (Some("array"), &json!(false)),
        "{f}"
    );
}

/// Every Command and query has one area (decuma_commands::area), and the table names nothing else.
#[test]
fn every_command_has_one_area() {
    use decuma_commands::area::Area;
    let entries = decuma_server::entries();
    let without: Vec<&str> = entries
        .iter()
        .map(|e| e.name)
        .filter(|n| Area::listed(n).is_none())
        .collect();
    assert!(
        without.is_empty(),
        "no area in crates/decuma-commands/src/area.rs: {without:?}"
    );
    // No area without a row: it could not be chosen.
    let schema = schemars::schema_for!(Area);
    let named: Vec<&str> = schema.as_value()["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(named.join(", "), Area::names());
    let mut seen = std::collections::BTreeSet::new();
    for (area, n) in Area::table() {
        assert!(seen.insert(n), "{n} twice");
        assert!(
            entries
                .iter()
                .any(|e| e.name == n || e.name.split('.').next() == Some(n)),
            "{n}: no such Command"
        );
        // The name of the table is the one of the API.
        assert_eq!(json!(area), json!(area.name()));
        assert_eq!(Area::read(area.name()), Ok(vec![area]));
    }
}

/// A tool names another tool's payload only when the caller has that tool: without it the shape is
/// written out, so nothing points to a schema the caller cannot read.
#[test]
fn a_named_shape_is_a_tool_of_the_caller() {
    let flags = decuma_server::declared_flags();
    let r = Registry::new(decuma_server::entries(), &flags, &[]);
    let assign = |visible: &[&str]| {
        let v: Vec<String> = visible.iter().map(|n| n.to_string()).collect();
        let t = decuma_mcp::tools(&r, Some(&v));
        t.iter()
            .find(|t| t["name"] == "bank_transaction_assign")
            .unwrap()
            .to_string()
    };
    let both = assign(&["bank_transaction.assign", "buchung.record"]);
    assert!(both.contains("the tool buchung_record"), "{both}");
    let alone = assign(&["bank_transaction.assign"]);
    assert!(!alone.contains("buchung_record"), "{alone}");
    // The whole shape, its required fields included, as the tool itself carries it.
    let all = decuma_mcp::tools(&r, None);
    let payload = |t: &Value| t["inputSchema"]["properties"]["payload"].clone();
    let own = payload(all.iter().find(|t| t["name"] == "buchung_record").unwrap());
    let nested = payload(&serde_json::from_str(&alone).unwrap())["properties"]["erfassung"].clone();
    assert_eq!(own["required"], json!(["belegdaten"]), "{own}");
    assert_eq!(
        (
            &nested["properties"],
            &nested["required"],
            &nested["additionalProperties"]
        ),
        (&own["properties"], &own["required"], &own["additionalProperties"])
    );
}

/// Every list query names its columns (a tool schema then says what `filter` takes); that each
/// filter named is accepted is checked in books2 against an instance.
#[test]
fn every_list_query_names_its_columns() {
    for e in decuma_server::entries() {
        let mut g = schemars::SchemaGenerator::default();
        let s = (e.payload_schema)(&mut g).as_value().to_string();
        assert_eq!(s.contains("Listenabfrage"), e.columns.is_some(), "{}: {s}", e.name);
    }
}
