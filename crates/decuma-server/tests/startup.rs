//! #237: an installation registers its own outbox consumers at start-up (`Build::consumers`).
//! The block between the markers is the example of the docs page Ports and hooks (de and en), kept identical by a test.

// docs ports-hooks example: begin
use std::sync::Arc;

use decuma_commands::outbox::Consumer;
use decuma_commands::runtime::RuntimeConsumer;
use decuma_ports::runtime::AgentRuntime;
use decuma_server::{App, Build, Open};

/// The open build plus a runtime of your own.
struct MyBuild {
    runtime: Arc<dyn AgentRuntime>,
    agent: decuma_core::Uuid,
    /// The Account the Agent acts for: its rights, "Sieht Lohn" included, on every Mandant.
    on_behalf_of: Option<decuma_core::AccountId>,
}

impl Build for MyBuild {
    fn consumers(&self, app: &App) -> Vec<Arc<dyn Consumer>> {
        vec![Arc::new(RuntimeConsumer {
            name: "my_runtime",
            exec: app.exec.clone(),
            runtime: self.runtime.clone(),
            agent: self.agent,
            on_behalf_of: self.on_behalf_of,
            // True for a run no person watches whose results every member sees.
            without_payroll: false,
        })]
    }
    // Everything else as the open build has it.
    fn entries(&self) -> Vec<decuma_commands::Entry> {
        Open.entries()
    }
    fn flags(&self) -> Vec<decuma_commands::Flag> {
        Open.flags()
    }
    fn migrator(&self) -> decuma_store::Migrator {
        Open.migrator()
    }
    fn registrierung(&self) -> decuma_mandant::Registrierung {
        Open.registrierung()
    }
    fn open(
        &self,
        db: sqlx::PgPool,
        clock: Arc<dyn decuma_core::Clock>,
        registry: decuma_commands::Registry,
        ablage: decuma_belege::Ablage,
        dev: bool,
    ) -> anyhow::Result<(App, axum::Router)> {
        Open.open(db, clock, registry, ablage, dev)
    }
}
// docs ports-hooks example: end

use std::sync::Mutex;

use decuma_commands::{Actor, Call, Target};
use decuma_core::{AccountId, Clock as _, MandantId, Uuid};
use decuma_ports::runtime::{RuntimeEvent, Toolbox};
use serde_json::json;

use crate::common;

#[derive(Default)]
struct Recorder(Mutex<Vec<RuntimeEvent>>);

impl AgentRuntime for Recorder {
    fn on_event<'a>(
        &'a self,
        event: &'a RuntimeEvent,
        _: &'a dyn Toolbox,
    ) -> decuma_ports::BoxFuture<'a, Result<(), String>> {
        self.0.lock().unwrap().push(event.clone());
        Box::pin(async { Ok(()) })
    }
}

/// A consumer of the build, served by `serve`, receives the Event of a Command after the
/// earlier Events of its Mandant; the open build adds none; two consumers under one name stop the start.
#[tokio::test]
async fn a_consumer_of_the_build_receives_the_events_of_a_command() {
    let mut o = common::open("2026-12-15T09:00:00Z", Some("muster-gmbh")).await;
    // Webhook targets of the seed resolve to a closed local port: no network.
    let netz = decuma_arbeit::webhook::Netz {
        erlaubt: decuma_arbeit::webhook::netze_lesen("127.0.0.1/32").unwrap(),
        aufloesen: Arc::new(|_, port| {
            Box::pin(async move { Ok(vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))]) })
        }),
    };
    o.app.exec.services = Arc::new((*o.app.exec.services).clone().with(netz));
    assert!(Open.consumers(&o.app).is_empty());
    let seen = Arc::new(Recorder::default());
    let build = MyBuild {
        runtime: seen.clone(),
        agent: Uuid::from_u128(0xa6),
        on_behalf_of: None,
    };
    let listen: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
    let c = build.consumers(&o.app).remove(0);
    let doppelt = decuma_server::serve(
        o.app.clone(),
        axum::Router::new(),
        vec![],
        vec![c.clone(), c],
        listen,
        |_| {},
    );
    assert!(doppelt.await.unwrap_err().to_string().contains("my_runtime"));
    let server = tokio::spawn(decuma_server::serve(
        o.app.clone(),
        axum::Router::new(),
        vec![],
        build.consumers(&o.app),
        listen,
        |_| {},
    ));
    let mandant = &o.vars["mandant"];
    // Later than every Event already held, so that the order can be read off the times.
    o.clock.set(o.clock.now() + chrono::Duration::minutes(30));
    o.app
        .exec
        .execute(Call {
            actor: Actor::Human {
                account_id: AccountId(o.vars["account"].parse().unwrap()),
            },
            session: None,
            address: None,
            sprache: Default::default(),
            target: Target::Mandant(MandantId(mandant.parse().unwrap())),
            name: "master_data.set".into(),
            payload: json!({ "finanzamt": "Finanzamt Beispielstadt" }),
            idempotency_key: None,
            begruendung: None,
            origin: None,
        })
        .await
        .unwrap();
    let ours = |e: &RuntimeEvent| e.event_type == "master_data.changed" && e.at == o.clock.now();
    for _ in 0..300 {
        if seen.0.lock().unwrap().iter().any(ours) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let seen = seen.0.lock().unwrap().clone();
    let i = seen.iter().position(ours).expect("the Event of the Command");
    assert!(i > 0, "the earlier Events of the Mandant first");
    assert!(seen[..i].iter().all(|e| e.at <= seen[i].at), "in order");
    assert_eq!(&seen[i].mandant_id, mandant);
    server.abort();
    o.db.drop().await.unwrap();
    let _ = std::fs::remove_dir_all(&o.ablage_dir);
}

#[test]
fn the_example_of_the_docs_page_ports_and_hooks_is_this_file() {
    let file = include_str!("startup.rs");
    let begin = "// docs ports-hooks example: begin\n";
    let example =
        &file[file.find(begin).unwrap() + begin.len()..file.find("// docs ports-hooks example: end").unwrap()];
    for (page, docs) in [
        (
            "de",
            include_str!("../../../docs/src/content/docs/de/entwickler/ports-hooks.md"),
        ),
        (
            "en",
            include_str!("../../../docs/src/content/docs/en/entwickler/ports-hooks.md"),
        ),
    ] {
        assert!(
            docs.contains(&format!("```rust\n{example}```")),
            "the {page} page Ports and hooks (docs/src/content/docs/{page}/entwickler/ports-hooks.md) differs from tests/startup.rs"
        );
    }
}

/// `decuma dev --seed <name> --until-step <n>` replays the first n steps only (an eval task cuts a
/// seed there); a step past the last is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_seed_stops_at_its_step() {
    let o = common::open("2026-01-01T00:00:00Z", None).await;
    let v = decuma_server::seed_until(&o.app, "muster-gmbh", Some(3)).await.unwrap();
    assert!(v.contains_key("account") && !v.contains_key("mandant"), "{v:?}");
    let e = decuma_server::seed_until(&o.app, "muster-gmbh", Some(100_000))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("--until-step"), "{e}");
    o.db.drop().await.unwrap();
}
