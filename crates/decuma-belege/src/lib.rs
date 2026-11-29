//! Belegablage: every file is stored unchanged under the SHA-256 of its content, once per
//! Mandant (object key `<mandant id>/<hex of hash>`), with an insert-only metadata row. The
//! back end is the local file system or S3-compatible object storage, chosen by configuration
//! (ADR 0019). Retrieval verifies the hash and never serves an object that does not match.

pub mod prepare;
#[doc(hidden)]
pub mod synthetic;

use std::sync::Arc;

use anyhow::{Context, bail};
use base64::Engine;
use chrono::{DateTime, Utc};
use decuma_commands::{Code, Command, Ctx, Entry, Error, Kind, Target, entry};
use decuma_core::MandantId;
use futures::{StreamExt, TryStreamExt};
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
            Arc::new(
                object_store::aws::AmazonS3Builder::from_env()
                    .with_bucket_name(bucket)
                    .build()?,
            )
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
        match self.store.head(&key).await {
            Ok(_) => {}
            Err(object_store::Error::NotFound { .. }) => {
                self.store.put(&key, bytes.into()).await.map_err(internal)?;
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
        let beleg: Beleg = sqlx::query_as(
            "select encode(hash, 'hex') as hash, groesse, medientyp, eingang_am from datei where mandant_id = $1 and hash = $2",
        )
        .bind(mandant.0)
        .bind(&hash[..])
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::new(Code::NotFound, "no such file").de("Diese Datei gibt es nicht."))?;
        let bytes = self
            .store
            .get(&key(mandant, hash))
            .await
            .map_err(internal)?
            .bytes()
            .await
            .map_err(internal)?;
        if Sha256::digest(&bytes)[..] != hash[..] {
            return Err(internal(format!(
                "the stored object of Beleg {} does not match its hash; it is not served",
                hex::encode(hash)
            )));
        }
        Ok((beleg, bytes.to_vec()))
    }

    /// Deletes every object of the Mandant (called when the Mandant is deleted).
    pub async fn mandant_loeschen(&self, mandant: MandantId) -> Result<(), Error> {
        let prefix = Path::from(mandant.to_string());
        let keys = self.store.list(Some(&prefix)).map_ok(|m| m.location).boxed();
        self.store
            .delete_stream(keys)
            .try_collect::<Vec<_>>()
            .await
            .map_err(internal)?;
        Ok(())
    }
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
        // A payroll document (Entgeltbescheinigung, Lohnkonto) is read under the right of the
        // payroll queries: absent for whoever may not see payroll.
        let lohn: bool = sqlx::query_scalar("select exists(select 1 from lohn_dokument where hash = $1)")
            .bind(&hash[..])
            .fetch_one(ctx.db())
            .await?;
        let registry = ctx.registry.clone();
        if lohn && let Some(entry) = registry.get("payroll_document.list") {
            let (policy, actor, target) = (ctx.policy.clone(), ctx.actor.clone(), ctx.target);
            if policy.abfrage_erlaubt(ctx.db(), &actor, target, entry).await.is_err() {
                return Err(Error::new(Code::NotFound, "no such file").de("Diese Datei gibt es nicht."));
            }
        }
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
