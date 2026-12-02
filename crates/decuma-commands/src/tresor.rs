//! Secrets at rest (ADR 0030): webhook signing secrets are stored encrypted with the instance key `DECUMA_SECRET_KEY` (AES-256-GCM,
//! the Mandant, kind and id as associated data, so a value cannot be moved to another row) in the
//! Mandant table `geheimnis`, which the Mandant export leaves out.

use base64::Engine;
use ring::aead;
use ring::rand::{SecureRandom, SystemRandom};
use sqlx::PgConnection;

use crate::{Code, Ctx, Error};

pub const VAR: &str = "DECUMA_SECRET_KEY";

/// The instance key; absent when the installation has none (the features that need it refuse).
#[derive(Clone)]
pub struct Tresor(Option<[u8; 32]>);

fn fehlt() -> Error {
    Error::new(
        Code::Conflict,
        format!("this installation has no key for secrets: FIX set {VAR} (32 random bytes, base64url) in the environment of the installation and restart; https://decuma.de/en/docs/self-hosting"),
    )
    .de(format!("Diese Installation hat keinen Schlüssel für Geheimnisse: der Betreiber setzt {VAR} (32 zufällige Bytes, base64url) und startet neu."))
    .next("Ask the operator of the installation to set the key.")
    .next_de("Bitte den Betreiber der Installation, den Schlüssel zu setzen.")
}

impl Tresor {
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
    pub fn mit(k: [u8; 32]) -> Self {
        Self(Some(k))
    }

    fn key(&self) -> Result<aead::LessSafeKey, Error> {
        let k = self.0.ok_or_else(fehlt)?;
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
    pub fn verschluesseln(&self, klartext: &[u8], aad: &[u8]) -> Result<Vec<u8>, Error> {
        let key = self.key()?;
        let mut nonce = [0u8; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Error::new(Code::Internal, "random"))?;
        let mut v = klartext.to_vec();
        key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad), &mut v)
            .map_err(|_| Error::new(Code::Internal, "seal"))?;
        let mut out = nonce.to_vec();
        out.extend(v);
        Ok(out)
    }

    pub fn entschluesseln(&self, blob: &[u8], aad: &[u8]) -> Result<Vec<u8>, Error> {
        let key = self.key()?;
        let kaputt = || Error::new(Code::Internal, "a stored secret does not open with the instance key");
        if blob.len() < 12 {
            return Err(kaputt());
        }
        let (n, c) = blob.split_at(12);
        let mut c = c.to_vec();
        let p = key
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(n).map_err(|_| kaputt())?,
                aead::Aad::from(aad),
                &mut c,
            )
            .map_err(|_| kaputt())?;
        Ok(p.to_vec())
    }
}

fn aad(mandant: decuma_core::Uuid, art: &str, id: decuma_core::Uuid) -> Vec<u8> {
    format!("{mandant}/{art}/{id}").into_bytes()
}

fn tresor(ctx: &Ctx) -> Tresor {
    ctx.services
        .get::<Tresor>()
        .map(|t| (*t).clone())
        .unwrap_or(Tresor(None))
}

/// Refuses with the FIX message when the installation has no key.
pub fn pruefen(ctx: &Ctx) -> Result<(), Error> {
    tresor(ctx).key().map(|_| ())
}

/// Stores (or replaces) a secret of the Mandant of the transaction.
pub async fn speichern(ctx: &mut Ctx, art: &str, id: decuma_core::Uuid, wert: &str) -> Result<(), Error> {
    let m = ctx.target.id();
    let blob = tresor(ctx).verschluesseln(wert.as_bytes(), &aad(m, art, id))?;
    sqlx::query(
        "insert into geheimnis (mandant_id, art, ref_id, wert) values ($1, $2, $3, $4)
         on conflict (mandant_id, art, ref_id) do update set wert = $4",
    )
    .bind(m)
    .bind(art)
    .bind(id)
    .bind(blob)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub async fn loeschen(db: &mut PgConnection, art: &str, id: decuma_core::Uuid) -> Result<(), Error> {
    sqlx::query("delete from geheimnis where art = $1 and ref_id = $2")
        .bind(art)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Reads a secret of the Mandant `mandant` (the transaction acts for it).
pub async fn lesen(
    t: &Tresor,
    db: &mut PgConnection,
    mandant: decuma_core::Uuid,
    art: &str,
    id: decuma_core::Uuid,
) -> Result<Option<String>, Error> {
    let blob: Option<Vec<u8>> = sqlx::query_scalar("select wert from geheimnis where art = $1 and ref_id = $2")
        .bind(art)
        .bind(id)
        .fetch_optional(db)
        .await?;
    blob.map(|b| {
        t.entschluesseln(&b, &aad(mandant, art, id))
            .and_then(|p| String::from_utf8(p).map_err(|_| Error::new(Code::Internal, "secret")))
    })
    .transpose()
}

/// `lesen` inside a Command or query.
pub async fn lesen_ctx(ctx: &mut Ctx, art: &str, id: decuma_core::Uuid) -> Result<Option<String>, Error> {
    let (t, m) = (tresor(ctx), ctx.target.id());
    lesen(&t, ctx.db(), m, art, id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_opens_only_with_its_key_and_its_row() {
        let t = Tresor::mit([1; 32]);
        let b = t.verschluesseln(b"whsec_x", b"a").unwrap();
        assert!(!b.windows(7).any(|w| w == b"whsec_x"));
        assert_eq!(t.entschluesseln(&b, b"a").unwrap(), b"whsec_x");
        assert!(t.entschluesseln(&b, b"b").is_err(), "another row");
        assert!(Tresor::mit([2; 32]).entschluesseln(&b, b"a").is_err(), "another key");
        assert_eq!(
            Tresor(None).verschluesseln(b"x", b"a").unwrap_err().code,
            Code::Conflict
        );
    }
}
