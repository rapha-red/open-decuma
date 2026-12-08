//! Belegablage: every file is stored unchanged under the SHA-256 of its content, once per
//! Mandant (object key `<mandant id>/<hex of hash>`), with an insert-only metadata row. The
//! back end is the local file system or S3-compatible object storage, chosen by configuration
//! (ADR 0019). Retrieval verifies the hash and never serves an object that does not match.

pub mod prepare;
#[doc(hidden)]
pub mod synthetic;

use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use base64::Engine;
use chrono::{DateTime, Utc};
use decuma_commands::{Code, Command, Ctx, Entry, Error, Kind, Target, entry};
use decuma_core::MandantId;
use futures::{StreamExt, TryStreamExt};
use object_store::client::{
    ClientOptions, HttpClient, HttpConnector, HttpError, HttpRequest, HttpResponse, HttpService, ReqwestConnector,
};
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;

/// SHA-256 of a Beleg's content.
pub type Hash = [u8; 32];

/// The object storage of the installation.
pub struct Ablage {
    store: Arc<dyn ObjectStore>,
}

/// The metadata row of a stored Beleg.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema, sqlx::FromRow)]
pub struct Beleg {
    /// SHA-256 of the content, hex.
    pub hash: String,
    /// Size in bytes.
    #[serde(rename = "size")]
    pub groesse: i64,
    #[serde(rename = "media_type")]
    pub medientyp: String,
    pub eingang_am: DateTime<Utc>,
}

use decuma_commands::internal;

fn key(mandant: MandantId, hash: &Hash) -> Path {
    Path::from(format!("{mandant}/{}", hex::encode(hash)))
}

impl Ablage {
    /// From the configuration `DECUMA_STORAGE`: `file:/absolute/path` or `s3://bucket`; the S3
    /// settings come from the standard `AWS_*` variables (`AWS_ENDPOINT_URL`, `AWS_ALLOW_HTTP`, `AWS_VIRTUAL_HOSTED_STYLE_REQUEST`; path-style by default).
    pub fn new(config: &str) -> anyhow::Result<Self> {
        let store: Arc<dyn ObjectStore> = if let Some(dir) = config.strip_prefix("file:") {
            if !std::path::Path::new(dir).is_absolute() {
                bail!("DECUMA_STORAGE: {dir:?} is not an absolute path");
            }
            std::fs::create_dir_all(dir).with_context(|| format!("DECUMA_STORAGE: cannot create {dir}"))?;
            Arc::new(object_store::local::LocalFileSystem::new_with_prefix(dir)?)
        } else if let Some(bucket) = config.strip_prefix("s3://") {
            Arc::new(s3(
                object_store::aws::AmazonS3Builder::from_env().with_bucket_name(bucket)
            )?)
        } else {
            bail!("DECUMA_STORAGE must be file:/absolute/path or s3://bucket, not {config:?}");
        };
        Ok(Self { store })
    }

    /// Stores a Beleg for the Mandant of the Command, inside its transaction: the metadata row
    /// if absent, the object if absent. Returns the hash.
    pub async fn ablegen(&self, ctx: &mut Ctx, bytes: Vec<u8>, medientyp: &str) -> Result<Hash, Error> {
        self.store(ctx, bytes, medientyp, None).await
    }

    /// Stores a file that may be a page of a Beleg: a picture (`prepare::PREPARED_TYPES`) is
    /// measured and prepared first, the prepared copy stored as a file of its own and named in the
    /// original's row with the measurements (ADR 0053). Returns the hash of the original and, for a
    /// picture, the content hash of the prepared copy (none when it could not be decoded) and the
    /// measurements.
    pub async fn store_page(
        &self,
        ctx: &mut Ctx,
        bytes: Vec<u8>,
        medientyp: &str,
    ) -> Result<(Hash, Option<(Option<Hash>, prepare::Quality)>), Error> {
        if !prepare::PREPARED_TYPES.contains(&medientyp) {
            return Ok((self.ablegen(ctx, bytes, medientyp).await?, None));
        }
        let (bytes, result) = tokio::task::spawn_blocking(move || {
            let r = prepare::prepare(&bytes);
            (bytes, r)
        })
        .await
        .map_err(internal)?;
        let (prepared, quality) = match result {
            Ok(p) => {
                let h = self.ablegen(ctx, p.bytes, prepare::PREPARED_MEDIA_TYPE).await?;
                (Some(h), p.quality)
            }
            Err(q) => (None, q),
        };
        let hash = self
            .store(ctx, bytes, medientyp, Some((prepared.as_ref(), &quality)))
            .await?;
        Ok((hash, Some((prepared, quality))))
    }

    async fn store(
        &self,
        ctx: &mut Ctx,
        bytes: Vec<u8>,
        medientyp: &str,
        prepared: Option<(Option<&Hash>, &prepare::Quality)>,
    ) -> Result<Hash, Error> {
        let Target::Mandant(mandant) = ctx.target else {
            return Err(internal("a Beleg is stored for a Mandant"));
        };
        let hash: Hash = Sha256::digest(&bytes).into();
        let groesse = i64::try_from(bytes.len()).map_err(internal)?;
        let now = ctx.now;
        let quality = prepared
            .map(|(_, q)| serde_json::to_string(q))
            .transpose()
            .map_err(internal)?;
        sqlx::query(
            "insert into datei (mandant_id, hash, groesse, medientyp, eingang_am, prepared_hash, quality)
             values ($1, $2, $3, $4, $5, $6, $7::text::jsonb)
             on conflict do nothing",
        )
        .bind(mandant.0)
        .bind(&hash[..])
        .bind(groesse)
        .bind(medientyp)
        .bind(now)
        .bind(prepared.and_then(|(h, _)| h).map(|h| h.to_vec()))
        .bind(quality)
        .execute(ctx.db())
        .await?;
        // A dry run rolls the row back; its object is not written either.
        if ctx.dry_run {
            return Ok(hash);
        }
        let key = key(mandant, &hash);
        match retry(|| self.store.head(&key)).await {
            Ok(_) => {}
            Err(object_store::Error::NotFound { .. }) => {
                // The key is the content's hash: writing it again is idempotent.
                let payload = object_store::PutPayload::from(bytes);
                retry(|| self.store.put(&key, payload.clone()))
                    .await
                    .map_err(internal)?;
            }
            Err(e) => return Err(internal(e)),
        }
        Ok(hash)
    }

    /// Reads a Beleg of the Mandant. The metadata is read through row-level security (`db` acts
    /// for the Mandant), so another Mandant's Beleg is `not_found`. The content is verified
    /// against its hash; a mismatch is an error and the bytes are not returned.
    pub async fn lesen(
        &self,
        db: &mut PgConnection,
        mandant: MandantId,
        hash: &Hash,
    ) -> Result<(Beleg, Vec<u8>), Error> {
        let beleg = self.metadata(db, mandant, hash).await?;
        Ok((beleg, self.content(mandant, hash).await?))
    }

    /// The metadata row of a Beleg of the Mandant ([`Ablage::lesen`] without the object).
    pub async fn metadata(&self, db: &mut PgConnection, mandant: MandantId, hash: &Hash) -> Result<Beleg, Error> {
        sqlx::query_as(
            "select encode(hash, 'hex') as hash, groesse, medientyp, eingang_am from datei where mandant_id = $1 and hash = $2",
        )
        .bind(mandant.0)
        .bind(&hash[..])
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::new(Code::NotFound, "no such file").de("Diese Datei gibt es nicht."))
    }

    /// The object, verified against its hash, without a connection; only for a hash whose metadata
    /// was read for this Mandant.
    pub async fn content(&self, mandant: MandantId, hash: &Hash) -> Result<Vec<u8>, Error> {
        let key = key(mandant, hash);
        let bytes = retry(|| async { self.store.get(&key).await?.bytes().await })
            .await
            .map_err(internal)?;
        if Sha256::digest(&bytes)[..] != hash[..] {
            return Err(internal(format!(
                "the stored object of Beleg {} does not match its hash; it is not served",
                hex::encode(hash)
            )));
        }
        Ok(bytes.to_vec())
    }

    /// Deletes every object of the Mandant (called when the Mandant is deleted).
    pub async fn mandant_loeschen(&self, mandant: MandantId) -> Result<(), Error> {
        let prefix = Path::from(mandant.to_string());
        // Listing and deleting again deletes the same objects: the whole step is idempotent.
        retry(|| async {
            let keys = self.store.list(Some(&prefix)).map_ok(|m| m.location).boxed();
            self.store.delete_stream(keys).try_collect::<Vec<_>>().await
        })
        .await
        .map_err(internal)?;
        Ok(())
    }
}

/// The S3 store with the client's own retry loop off: it resends the same signed request and gives
/// up on a refusal that a fresh request would pass, so [`retry`] is the one retry policy.
fn s3(builder: object_store::aws::AmazonS3Builder) -> object_store::Result<object_store::aws::AmazonS3> {
    builder
        .with_http_connector(RetryAfterConnector)
        .with_retry(object_store::RetryConfig {
            max_retries: 0,
            ..Default::default()
        })
        .build()
}

const TRIES: u32 = 3;
/// The longest wait a 429's `Retry-After` gets.
const RETRY_AFTER_CAP: Duration = Duration::from_secs(5);

tokio::task_local! {
    /// The `Retry-After` of a 429 answer within the current try of [`retry`].
    static RETRY_AFTER: Cell<Option<Duration>>;
}

/// The default HTTP client, noting a 429's `Retry-After` (in seconds) for [`retry`]; the client's
/// errors carry no headers.
#[derive(Debug)]
struct RetryAfterConnector;

impl HttpConnector for RetryAfterConnector {
    fn connect(&self, options: &ClientOptions) -> object_store::Result<HttpClient> {
        Ok(HttpClient::new(NoteRetryAfter(
            ReqwestConnector::default().connect(options)?,
        )))
    }
}

#[derive(Debug)]
struct NoteRetryAfter(HttpClient);

#[async_trait::async_trait]
impl HttpService for NoteRetryAfter {
    async fn call(&self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
        let res = self.0.execute(req).await?;
        if res.status() == 429 {
            let after = res
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()?.trim().parse().ok());
            // Outside a `retry` there is nobody to tell.
            let _ = RETRY_AFTER.try_with(|c| c.set(after.map(Duration::from_secs)));
        }
        Ok(res)
    }
}

/// Runs an idempotent storage operation (GET, HEAD, PUT of a content-addressed key, DELETE) up to
/// [`TRIES`] times while it fails transiently; each try is a new, newly signed request. A short
/// backoff with jitter lies between tries.
async fn retry<T, F: Future<Output = object_store::Result<T>>>(mut op: impl FnMut() -> F) -> object_store::Result<T> {
    let mut tried = 1;
    loop {
        let (result, after) = RETRY_AFTER
            .scope(Cell::new(None), async { (op().await, RETRY_AFTER.with(Cell::get)) })
            .await;
        match result {
            Err(e) if tried < TRIES && transient(&e) => {
                use std::hash::BuildHasher;
                let jitter = std::collections::hash_map::RandomState::new().hash_one(tried) % 100;
                let backoff = Duration::from_millis(100 * u64::from(tried) + jitter);
                tokio::time::sleep(after.map_or(backoff, |a| a.min(RETRY_AFTER_CAP))).await;
                tried += 1;
            }
            r => return r,
        }
    }
}

/// A failure a new request may pass: the connection failed, or the server answered 5xx, 408, 429, 400 with
/// an empty body, or 403 `SignatureDoesNotMatch` (some S3-compatible services refuse a fraction of
/// valid requests so; a HEAD answer has no body to tell, so a 403 without one counts too). Never a
/// 404 or any other 4xx. A 429 waits for its `Retry-After`, at most [`RETRY_AFTER_CAP`].
fn transient(e: &object_store::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(s) = source {
        if s.is::<HttpError>() {
            return true;
        }
        source = s.source();
    }
    // ponytail: the client exposes a refused answer only as text ("... status code: <status>: <body>");
    // the test against a fake server pins that wording, a client update that changes it fails there.
    let text = e.to_string();
    let Some((_, answer)) = text.rsplit_once("status code: ") else {
        return false;
    };
    let (status, body) = answer.split_once(": ").unwrap_or((answer, ""));
    status.starts_with('5')
        || status.starts_with("408 ")
        || status.starts_with("429 ")
        || (status.starts_with("400 ") && body.trim().is_empty())
        || (status.starts_with("403 ") && (body.contains("SignatureDoesNotMatch") || body.trim().is_empty()))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HashPayload {
    /// SHA-256 of the content, hex.
    pub hash: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BelegMitInhalt {
    #[serde(flatten)]
    pub beleg: Beleg,
    /// The content, base64.
    #[serde(rename = "content")]
    pub inhalt: String,
}

/// Query: a Beleg of the Mandant by its hash, with its content.
pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "file.get";
    const DESCRIPTION: &'static str = "Read a stored file of this Mandant by its SHA-256, with its content (base64).";
    const KIND: Kind = Kind::Query;
    type Payload = HashPayload;
    type Output = BelegMitInhalt;
    async fn handle(p: HashPayload, ctx: &mut Ctx) -> Result<BelegMitInhalt, Error> {
        let hash: Hash = hex::decode(&p.hash)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| {
                Error::new(Code::Validation, "hash must be 64 hex digits")
                    .de("Der Hash besteht aus 64 Hexadezimalziffern.")
            })?;
        let Target::Mandant(mandant) = ctx.target else {
            return Err(internal("beleg.get acts on a Mandant"));
        };
        // Kept from whoever may not see payroll: a payroll document, the Beleg of a payroll
        // Buchung, and a bank statement once the Mandant has payroll.
        decuma_mandant::richtlinie::datei_pruefen(ctx, &hash).await?;
        let ablage = ctx.services.get::<Ablage>()?;
        let (beleg, bytes) = ablage.lesen(ctx.db(), mandant, &hash).await?;
        Ok(BelegMitInhalt {
            beleg,
            inhalt: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }
}

/// The Commands and queries of the Belegablage.
pub fn commands() -> Vec<Entry> {
    vec![entry::<Lesen>()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// An Ablage on a fake S3 endpoint that gives `refusals` in order (each with `Retry-After: 1`;
    /// an OK among them is the object) and then the object `body`; with the number of requests it got.
    async fn fake(refusals: Vec<(StatusCode, &'static str)>, body: &'static [u8]) -> (Ablage, Arc<AtomicUsize>) {
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        let app = axum::Router::new().fallback(move || {
            let answer = refusals.get(count.fetch_add(1, Ordering::SeqCst)).copied();
            async move {
                match answer {
                    Some((status, text)) if status != StatusCode::OK => {
                        (status, [(header::RETRY_AFTER, "1")], text).into_response()
                    }
                    _ => (
                        [
                            (header::ETAG, "\"1\""),
                            (header::LAST_MODIFIED, "Tue, 08 Dec 2026 12:00:00 GMT"),
                        ],
                        body,
                    )
                        .into_response(),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let store = s3(object_store::aws::AmazonS3Builder::new()
            .with_endpoint(format!("http://{addr}"))
            .with_allow_http(true)
            .with_bucket_name("belege")
            .with_region("test")
            .with_access_key_id("key")
            .with_secret_access_key("secret"))
        .unwrap();
        (Ablage { store: Arc::new(store) }, requests)
    }

    #[tokio::test]
    async fn a_read_refused_twice_at_random_succeeds_on_the_third_try() {
        let body = b"beleg";
        let (ablage, requests) = fake(
            vec![
                (StatusCode::BAD_REQUEST, ""),
                (
                    StatusCode::FORBIDDEN,
                    "<Error><Code>SignatureDoesNotMatch</Code></Error>",
                ),
                (StatusCode::OK, ""),
                (StatusCode::REQUEST_TIMEOUT, ""),
                (StatusCode::TOO_MANY_REQUESTS, ""),
            ],
            body,
        )
        .await;
        let hash: Hash = Sha256::digest(body).into();
        assert_eq!(ablage.content(MandantId::new(), &hash).await.unwrap(), body);
        assert_eq!(requests.load(Ordering::SeqCst), 3);
        // Again, refused with 408 and then 429: the 429's Retry-After is waited for.
        let started = std::time::Instant::now();
        assert_eq!(ablage.content(MandantId::new(), &hash).await.unwrap(), body);
        assert_eq!(requests.load(Ordering::SeqCst), 6);
        assert!(started.elapsed() >= Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_missing_object_is_not_retried() {
        let (ablage, requests) = fake(
            vec![(StatusCode::NOT_FOUND, "<Error><Code>NoSuchKey</Code></Error>")],
            b"beleg",
        )
        .await;
        assert!(ablage.content(MandantId::new(), &[0; 32]).await.is_err());
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }
}
