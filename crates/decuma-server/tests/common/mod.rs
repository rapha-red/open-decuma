//! The start shared by the server tests: a database (empty, or a copy of the seeded template of a
//! seed), the Regelwerk loaded at the test's clock, a Belegablage of its own, the App, and its router
//! on a free local port. Needs DECUMA_DEV_POSTGRES_URL.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use decuma_core::{Clock, SettableClock, Uuid};
use decuma_regelwerk::Datei;
use decuma_server::App;
use decuma_store::DevDatabase;

/// The password of the Accounts the tests register.
pub const PASSWORT: &str = "Muster-Passwort-4711";

/// The clock a seeded template is built at: one template per seed and test run, whatever the
/// test's own clock (the seed replays at its own times; loading rule data is idempotent).
const SEED_AT: &str = "2026-01-01T00:00:00Z";

pub struct Opened {
    pub db: DevDatabase,
    pub ablage_dir: PathBuf,
    pub clock: Arc<SettableClock>,
    pub app: App,
    /// The variables of the seed (empty without one).
    pub vars: BTreeMap<String, String>,
}

pub fn admin_url() -> String {
    std::env::var("DECUMA_DEV_POSTGRES_URL").expect("DECUMA_DEV_POSTGRES_URL")
}

/// The App at `zeit` with the built-in rule data, on an empty database or a copy of `seed`.
pub async fn open(zeit: &str, seed: Option<&str>) -> Opened {
    open_with(zeit, seed, &decuma_regelwerk::eingebaut()).await
}

/// [`open`] with the rule files `dateien`.
pub async fn open_with(zeit: &str, seed: Option<&str>, dateien: &[Datei]) -> Opened {
    let (db, ablage_dir, vars) = match seed {
        Some(name) => decuma_server::seeded_database(&admin_url(), name, SEED_AT.parse().unwrap())
            .await
            .unwrap(),
        None => (
            DevDatabase::create(&admin_url()).await.unwrap(),
            std::env::temp_dir().join(format!("decuma-test-ablage-{}", Uuid::new_v4().simple())),
            BTreeMap::new(),
        ),
    };
    let pool = decuma_store::connect_with(db.app.clone()).await.unwrap();
    let clock = Arc::new(SettableClock::new(zeit.parse().unwrap()));
    decuma_regelwerk::laden(&pool, dateien, clock.now()).await.unwrap();
    let ablage = decuma_belege::Ablage::new(&format!("file:{}", ablage_dir.display())).unwrap();
    let app = App::open(pool, clock.clone(), decuma_server::registry("").unwrap(), ablage, true).unwrap();
    Opened {
        db,
        ablage_dir,
        clock,
        app,
        vars,
    }
}

/// Serves `app` on a free local port; its base URL.
pub async fn serve(app: &App) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let router = decuma_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}
