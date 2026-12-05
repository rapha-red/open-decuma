//! Secrets at rest (ADR 0030): webhook signing secrets are stored encrypted with the instance key `DECUMA_SECRET_KEY` (AES-256-GCM,
//! the Mandant, kind and id as associated data, so a value cannot be moved to another row) in the
//! Mandant table `secret`, which the Mandant export leaves out.

use base64::Engine;
use ring::aead;
use ring::rand::{SecureRandom, SystemRandom};
use sqlx::PgConnection;

use crate::{Code, Ctx, Error};

pub const VAR: &str = "DECUMA_SECRET_KEY";

/// The instance key; absent when the installation has none (the features that need it refuse).
#[derive(Clone)]
pub struct SecretStore(Option<[u8; 32]>);

fn missing_key() -> Error {
    Error::new(
        Code::Conflict,
        format!("this installation has no key for secrets: FIX set {VAR} (32 random bytes, base64url) in the environment of the installation and restart; https://decuma.de/en/docs/self-hosting"),
    )
    .de(format!("Diese Installation hat keinen Schlüssel für Geheimnisse: der Betreiber setzt {VAR} (32 zufällige Bytes, base64url) und startet neu."))
    .next("Ask the operator of the installation to set the key.")
    .next_de("Bitte den Betreiber der Installation, den Schlüssel zu setzen.")
}

impl SecretStore {
    /// From the environment; `decuma dev` takes a random key of its own when none is set.
    pub fn from_env(dev: bool) -> Result<Self, String> {
        match std::env::var(VAR).ok().filter(|v| !v.trim().is_empty()) {
            Some(v) => {
                let b = base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(v.trim().trim_end_matches('='))
                    .map_err(|_| format!("{VAR} is no base64url; FIX: 32 random bytes, for example `openssl rand -base64 32 | tr '+/' '-_'`"))?;
                let k: [u8; 32] = b
                    .try_into()
                    .map_err(|_| format!("{VAR} must hold 32 bytes; FIX: `openssl rand -base64 32 | tr '+/' '-_'`"))?;
                Ok(Self(Some(k)))
            }
            None if dev => {
                let mut k = [0u8; 32];
                SystemRandom::new().fill(&mut k).map_err(|_| "random")?;
                Ok(Self(Some(k)))
            }
            None => Ok(Self(None)),
        }
    }
    pub fn with_key(k: [u8; 32]) -> Self {
        Self(Some(k))
    }
    /// Whether the installation has a key (the start checks it for the features that need one).
    pub fn has_key(&self) -> bool {
        self.0.is_some()
    }

    fn key(&self) -> Result<aead::LessSafeKey, Error> {
        let k = self.0.ok_or_else(missing_key)?;
        Ok(aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, &k).expect("32 bytes"),
        ))
    }

    /// HMAC-SHA256 under a key derived from the instance key for this one purpose; none without one.
    pub(crate) fn mac(&self, purpose: &str, data: &[u8]) -> Option<Vec<u8>> {
        let root = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &self.0?);
        let key = ring::hmac::Key::new(
            ring::hmac::HMAC_SHA256,
            ring::hmac::sign(&root, purpose.as_bytes()).as_ref(),
        );
        Some(ring::hmac::sign(&key, data).as_ref().to_vec())
    }

    /// Nonce (12 bytes) followed by the ciphertext with its tag.
    pub fn encrypt(&self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, Error> {
        let key = self.key()?;
        let mut nonce = [0u8; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Error::new(Code::Internal, "random"))?;
        let mut v = plaintext.to_vec();
        key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad), &mut v)
            .map_err(|_| Error::new(Code::Internal, "seal"))?;
        let mut out = nonce.to_vec();
        out.extend(v);
        Ok(out)
    }

    pub fn decrypt(&self, blob: &[u8], aad: &[u8]) -> Result<Vec<u8>, Error> {
        let key = self.key()?;
        let broken = || Error::new(Code::Internal, "a stored secret does not open with the instance key");
        if blob.len() < 12 {
            return Err(broken());
        }
        let (n, c) = blob.split_at(12);
        let mut c = c.to_vec();
        let p = key
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(n).map_err(|_| broken())?,
                aead::Aad::from(aad),
                &mut c,
            )
            .map_err(|_| broken())?;
        Ok(p.to_vec())
    }
}

fn aad(mandant: decuma_core::Uuid, kind: &str, id: decuma_core::Uuid) -> Vec<u8> {
    format!("{mandant}/{kind}/{id}").into_bytes()
}

fn secret_store(ctx: &Ctx) -> SecretStore {
    ctx.services
        .get::<SecretStore>()
        .map(|t| (*t).clone())
        .unwrap_or(SecretStore(None))
}

/// Refuses with the FIX message when the installation has no key.
pub fn check(ctx: &Ctx) -> Result<(), Error> {
    secret_store(ctx).key().map(|_| ())
}

/// Stores (or replaces) a secret of the Mandant of the transaction.
pub async fn store(ctx: &mut Ctx, kind: &str, id: decuma_core::Uuid, value: &str) -> Result<(), Error> {
    let m = ctx.target.id();
    let blob = secret_store(ctx).encrypt(value.as_bytes(), &aad(m, kind, id))?;
    sqlx::query(
        "insert into secret (mandant_id, kind, ref_id, value) values ($1, $2, $3, $4)
         on conflict (mandant_id, kind, ref_id) do update set value = $4",
    )
    .bind(m)
    .bind(kind)
    .bind(id)
    .bind(blob)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub async fn delete(db: &mut PgConnection, kind: &str, id: decuma_core::Uuid) -> Result<(), Error> {
    sqlx::query("delete from secret where kind = $1 and ref_id = $2")
        .bind(kind)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

async fn blob(db: &mut PgConnection, kind: &str, id: decuma_core::Uuid) -> Result<Option<Vec<u8>>, Error> {
    Ok(
        sqlx::query_scalar("select value from secret where kind = $1 and ref_id = $2")
            .bind(kind)
            .bind(id)
            .fetch_optional(db)
            .await?,
    )
}

/// The secret in clear; one the instance key does not open is named to the operator by kind and
/// id, never by content.
fn open(
    t: &SecretStore,
    b: &[u8],
    mandant: decuma_core::Uuid,
    kind: &str,
    id: decuma_core::Uuid,
) -> Result<String, Error> {
    t.decrypt(b, &aad(mandant, kind, id))
        .and_then(|p| String::from_utf8(p).map_err(|_| Error::new(Code::Internal, "secret")))
        .inspect_err(|_| {
            tracing::error!(kind, ref_id = %id, "a stored secret does not open: {VAR} is not the key it was stored with (FIX: restore that key, or store the secret again)");
        })
}

/// Reads a secret of the Mandant `mandant` (the transaction acts for it).
pub async fn read(
    t: &SecretStore,
    db: &mut PgConnection,
    mandant: decuma_core::Uuid,
    kind: &str,
    id: decuma_core::Uuid,
) -> Result<Option<String>, Error> {
    blob(db, kind, id)
        .await?
        .map(|b| open(t, &b, mandant, kind, id))
        .transpose()
}

/// `read` on the way to ending what the secret belongs to (a revoke, the deletion of the Mandant):
/// a secret the key no longer opens is deleted and read as none, so the ending goes on.
pub async fn read_or_forget(
    t: &SecretStore,
    db: &mut PgConnection,
    mandant: decuma_core::Uuid,
    kind: &str,
    id: decuma_core::Uuid,
) -> Result<Option<String>, Error> {
    let Some(b) = blob(db, kind, id).await? else {
        return Ok(None);
    };
    match open(t, &b, mandant, kind, id) {
        Ok(s) => Ok(Some(s)),
        Err(_) => {
            tracing::warn!(kind, ref_id = %id, "the secret that does not open is deleted");
            delete(db, kind, id).await?;
            Ok(None)
        }
    }
}

/// `read` inside a Command or query.
pub async fn read_ctx(ctx: &mut Ctx, kind: &str, id: decuma_core::Uuid) -> Result<Option<String>, Error> {
    let (t, m) = (secret_store(ctx), ctx.target.id());
    read(&t, ctx.db(), m, kind, id).await
}

/// `read_or_forget` inside a Command.
pub async fn read_or_forget_ctx(ctx: &mut Ctx, kind: &str, id: decuma_core::Uuid) -> Result<Option<String>, Error> {
    let (t, m) = (secret_store(ctx), ctx.target.id());
    read_or_forget(&t, ctx.db(), m, kind, id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_opens_only_with_its_key_and_its_row() {
        let t = SecretStore::with_key([1; 32]);
        let b = t.encrypt(b"whsec_x", b"a").unwrap();
        assert!(!b.windows(7).any(|w| w == b"whsec_x"));
        assert_eq!(t.decrypt(&b, b"a").unwrap(), b"whsec_x");
        assert!(t.decrypt(&b, b"b").is_err(), "another row");
        assert!(SecretStore::with_key([2; 32]).decrypt(&b, b"a").is_err(), "another key");
        assert_eq!(SecretStore(None).encrypt(b"x", b"a").unwrap_err().code, Code::Conflict);
    }
}
