//! Conformance of the Belegablage: the same checks for every back end, against a local instance.
//! Needs DECUMA_DEV_POSTGRES_URL. The S3 run needs DECUMA_TEST_S3=s3://<bucket> and the AWS_*
//! settings of a local S3-compatible server; without them it is skipped with a notice, except
//! in CI (env CI set), where it fails.

use std::io::Write;
use std::sync::Arc;

use decuma_belege::Ablage;
use decuma_commands::*;
use decuma_core::{AccountId, MandantId, SettableClock, Uuid};
use decuma_store::DevDatabase;
use futures::TryStreamExt;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};

#[derive(Deserialize, schemars::JsonSchema)]
struct Datei {
    #[serde(rename = "content")]
    inhalt: String,
    #[serde(rename = "media_type")]
    medientyp: String,
}

/// Stands in for the upload Command of the Eingang ticket.
struct Ablegen;
impl Command for Ablegen {
    const NAME: &'static str = "beispiel.ablegen";
    const DESCRIPTION: &'static str = "Sample upload.";
    type Payload = Datei;
    type Output = String;
    async fn handle(p: Datei, ctx: &mut Ctx) -> Result<String, Error> {
        let ablage = ctx.services.get::<Ablage>()?;
        Ok(hex::encode(
            ablage.ablegen(ctx, p.inhalt.into_bytes(), &p.medientyp).await?,
        ))
    }
}

fn call(mandant: MandantId, name: &str, payload: Value) -> Call {
    Call {
        actor: Actor::Human {
            account_id: AccountId(Uuid::from_u128(7)),
        },
        session: None,
        address: None,
        sprache: Default::default(),
        target: Target::Mandant(mandant),
        name: name.into(),
        payload,
        idempotency_key: None,
        begruendung: None,
        origin: None,
    }
}

async fn objects(raw: &dyn ObjectStore, mandant: MandantId) -> usize {
    let prefix = Path::from(mandant.to_string());
    raw.list(Some(&prefix)).try_collect::<Vec<_>>().await.unwrap().len()
}

/// `config` configures the Ablage; `raw` is the same back end opened directly, as the oracle.
async fn conformance(config: &str, raw: Arc<dyn ObjectStore>) {
    let db = DevDatabase::create(&std::env::var("DECUMA_DEV_POSTGRES_URL").expect("DECUMA_DEV_POSTGRES_URL"))
        .await
        .unwrap();
    let (a, b) = (MandantId::new(), MandantId::new());
    let mut admin = PgConnection::connect_with(&db.admin).await.unwrap();
    sqlx::query(
        "insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart)
         values ($1, 'Muster GmbH', now(), 'juristische_person'), ($2, 'Beispiel KG', now(), 'personengesellschaft')",
    )
    .bind(a.0)
    .bind(b.0)
    .execute(&mut admin)
    .await
    .unwrap();
    let mut entries = decuma_belege::commands();
    entries.push(entry::<Ablegen>());
    let exec = Executor {
        registry: Arc::new(Registry::new(entries, &[], &[])),
        pool: decuma_store::connect_with(db.app.clone()).await.unwrap(),
        clock: Arc::new(SettableClock::new("2026-01-10T09:00:00Z".parse().unwrap())),
        policy: Arc::new(HumansOnly),
        services: Arc::new(Services::default().with(Ablage::new(config).unwrap())),
    };
    let datei = json!({ "content": "Rechnung 1, Muster GmbH, 100.00 EUR", "media_type": "text/plain" });

    // The same file stored twice in one Mandant: one object, one row.
    let h1 = exec.execute(call(a, "beispiel.ablegen", datei.clone())).await.unwrap();
    let h2 = exec.execute(call(a, "beispiel.ablegen", datei.clone())).await.unwrap();
    assert_eq!(h1, h2);
    assert_eq!(objects(&*raw, a).await, 1);
    let rows: i64 = sqlx::query_scalar("select count(*) from datei where mandant_id = $1")
        .bind(a.0)
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(rows, 1);
    let read = exec.query(call(a, "file.get", json!({ "hash": h1 }))).await.unwrap();
    assert_eq!(read["content"], "UmVjaG51bmcgMSwgTXVzdGVyIEdtYkgsIDEwMC4wMCBFVVI=");
    assert_eq!(
        (&read["hash"], &read["size"], &read["media_type"]),
        (&h1, &json!(35), &json!("text/plain"))
    );

    // A second Mandant cannot retrieve it by hash; storing the same file gives it its own object.
    let err = exec
        .query(call(b, "file.get", json!({ "hash": h1 })))
        .await
        .unwrap_err();
    assert_eq!(err.code, Code::NotFound);
    exec.execute(call(b, "beispiel.ablegen", datei)).await.unwrap();
    assert_eq!(objects(&*raw, b).await, 1);

    // An object altered in the back end is detected on retrieval and not served.
    let key = Path::from(format!("{a}/{}", h1.as_str().unwrap()));
    raw.put(&key, b"Rechnung 1, Muster GmbH, 900.00 EUR".to_vec().into())
        .await
        .unwrap();
    let err = exec
        .query(call(a, "file.get", json!({ "hash": h1 })))
        .await
        .unwrap_err();
    assert_eq!(err.code, Code::Internal);
    assert!(err.message.contains("does not match its hash"), "{err}");

    // Deleting a Mandant's objects leaves the other Mandant's.
    let ablage = exec.services.get::<Ablage>().unwrap();
    ablage.mandant_loeschen(a).await.unwrap();
    assert_eq!((objects(&*raw, a).await, objects(&*raw, b).await), (0, 1));
    ablage.mandant_loeschen(b).await.unwrap();
    db.drop().await.unwrap();
}

#[tokio::test]
async fn file_system_backend_passes_conformance() {
    let dir = std::env::temp_dir().join(format!("decuma-ablage-{}", Uuid::new_v4()));
    let config = format!("file:{}", dir.display());
    std::fs::create_dir_all(&dir).unwrap();
    let raw = Arc::new(object_store::local::LocalFileSystem::new_with_prefix(&dir).unwrap());
    conformance(&config, raw).await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn s3_backend_passes_conformance() {
    let Ok(config) = std::env::var("DECUMA_TEST_S3") else {
        assert!(
            std::env::var_os("CI").is_none(),
            "DECUMA_TEST_S3 is not set: CI must run the S3 conformance tests against its local S3 server"
        );
        // Written past the test harness's capture, so the skip is visible in a normal run.
        writeln!(
            std::io::stderr(),
            "NOTICE: S3 conformance skipped; set DECUMA_TEST_S3=s3://<bucket> and AWS_* for a local S3-compatible server"
        )
        .unwrap();
        return;
    };
    let bucket = config.strip_prefix("s3://").expect("DECUMA_TEST_S3=s3://<bucket>");
    let raw = Arc::new(
        object_store::aws::AmazonS3Builder::from_env()
            .with_bucket_name(bucket)
            .build()
            .unwrap(),
    );
    conformance(&config, raw).await;
}
