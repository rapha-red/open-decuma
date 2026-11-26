//! Web push by the browser standard (ADR 0030): message encryption of RFC 8291 (ECDH P-256,
//! HKDF-SHA-256, AES-128-GCM, content coding aes128gcm of RFC 8188) and VAPID of RFC 8292 (ES256),
//! with `ring`. The push service is the browser vendor's, so the port is behind the flag
//! `web_push`, off by default.

use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use decuma_commands::BoxFuture;
use decuma_core::Clock;
use ring::rand::{SecureRandom, SystemRandom};
use ring::{aead, agreement, hkdf, signature};

use crate::webhook::{Netz, ziel};

/// A browser's subscription.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Abo {
    pub endpoint: String,
    /// base64url of the browser's P-256 public key (uncompressed, 65 bytes).
    pub p256dh: String,
    /// base64url of the 16-byte authentication secret.
    pub auth: String,
}

pub trait Push: Send + Sync {
    fn senden<'a>(&'a self, abo: &'a Abo, nachricht: &'a [u8]) -> BoxFuture<'a, Result<(), String>>;
    /// The VAPID public key the browser subscribes with (base64url).
    fn schluessel(&self) -> String;
}

/// The push port of the installation, as a service.
#[derive(Clone)]
pub struct PushDienst(pub Arc<dyn Push>);

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn expand(prk: &hkdf::Prk, info: &[u8], n: usize) -> Result<Vec<u8>, String> {
    let mut out = vec![0; n];
    prk.expand(&[info], Len(n))
        .and_then(|o| o.fill(&mut out))
        .map_err(|_| "hkdf".to_string())?;
    Ok(out)
}

/// RFC 8291 section 3.4: content encryption key and nonce from the shared secret.
pub fn ableiten(
    ecdh: &[u8],
    auth: &[u8],
    ua_pub: &[u8],
    as_pub: &[u8],
    salt: &[u8],
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let prk_key = hkdf::Salt::new(hkdf::HKDF_SHA256, auth).extract(ecdh);
    let mut info = b"WebPush: info\0".to_vec();
    info.extend_from_slice(ua_pub);
    info.extend_from_slice(as_pub);
    let ikm = expand(&prk_key, &info, 32)?;
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(&ikm);
    Ok((
        expand(&prk, b"Content-Encoding: aes128gcm\0", 16)?,
        expand(&prk, b"Content-Encoding: nonce\0", 12)?,
    ))
}

/// The aes128gcm body for one subscription: salt, record size, the server's public key, the
/// encrypted record.
pub fn verschluesseln(abo: &Abo, klartext: &[u8]) -> Result<Vec<u8>, String> {
    let rng = SystemRandom::new();
    let ua_pub = B64.decode(&abo.p256dh).map_err(|_| "p256dh".to_string())?;
    let auth = B64.decode(&abo.auth).map_err(|_| "auth".to_string())?;
    let eigen = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).map_err(|_| "key")?;
    let as_pub = eigen.compute_public_key().map_err(|_| "key")?.as_ref().to_vec();
    let ecdh = agreement::agree_ephemeral(
        eigen,
        &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &ua_pub),
        |s| s.to_vec(),
    )
    .map_err(|_| "the browser key is not a P-256 point".to_string())?;
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| "rng")?;
    let (cek, nonce) = ableiten(&ecdh, &auth, &ua_pub, &as_pub, &salt)?;
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).map_err(|_| "cek")?);
    let mut record = klartext.to_vec();
    record.push(2);
    key.seal_in_place_append_tag(
        aead::Nonce::try_assume_unique_for_key(&nonce).map_err(|_| "nonce")?,
        aead::Aad::empty(),
        &mut record,
    )
    .map_err(|_| "seal")?;
    let mut out = salt.to_vec();
    out.extend_from_slice(&4096u32.to_be_bytes());
    out.push(as_pub.len() as u8);
    out.extend_from_slice(&as_pub);
    out.extend_from_slice(&record);
    Ok(out)
}

/// The real port: VAPID key from `DECUMA_VAPID_PRIVATE_KEY` (base64url of the PKCS#8 DER of a
/// P-256 key) and `DECUMA_VAPID_SUBJECT` (`mailto:` or `https:` of the operator).
pub struct WebPush {
    pub key: signature::EcdsaKeyPair,
    pub subject: String,
    pub netz: Arc<Netz>,
    pub clock: Arc<dyn Clock>,
}

impl WebPush {
    pub fn from_env(netz: Arc<Netz>, clock: Arc<dyn Clock>) -> Result<Self, String> {
        let k = std::env::var("DECUMA_VAPID_PRIVATE_KEY").map_err(|_| "web_push needs DECUMA_VAPID_PRIVATE_KEY")?;
        let subject = std::env::var("DECUMA_VAPID_SUBJECT").map_err(|_| "web_push needs DECUMA_VAPID_SUBJECT")?;
        let der = B64
            .decode(k.trim())
            .map_err(|_| "DECUMA_VAPID_PRIVATE_KEY is no base64url")?;
        let key = signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &der,
            &SystemRandom::new(),
        )
        .map_err(|_| "DECUMA_VAPID_PRIVATE_KEY is no P-256 PKCS#8 key")?;
        Ok(Self {
            key,
            subject,
            netz,
            clock,
        })
    }

    fn jwt(&self, aud: &str) -> Result<String, String> {
        let h = B64.encode(br#"{"type":"JWT","alg":"ES256"}"#);
        let exp = self.clock.now().timestamp() + 12 * 3600;
        let c = B64.encode(serde_json::json!({ "aud": aud, "exp": exp, "sub": self.subject }).to_string());
        let input = format!("{h}.{c}");
        let sig = self
            .key
            .sign(&SystemRandom::new(), input.as_bytes())
            .map_err(|_| "sign")?;
        Ok(format!("{input}.{}", B64.encode(sig.as_ref())))
    }
}

impl Push for WebPush {
    fn schluessel(&self) -> String {
        use ring::signature::KeyPair;
        B64.encode(self.key.public_key().as_ref())
    }
    fn senden<'a>(&'a self, abo: &'a Abo, nachricht: &'a [u8]) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let (u, addr) = ziel(&self.netz, &abo.endpoint).await.map_err(|e| e.message)?;
            let aud = u.origin().ascii_serialization();
            let body = verschluesseln(abo, nachricht)?;
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(10))
                .resolve(u.host_str().unwrap_or_default(), addr)
                .build()
                .map_err(|e| e.to_string())?;
            let r = client
                .post(u)
                .header("ttl", "86400")
                .header("content-encoding", "aes128gcm")
                .header("content-type", "application/octet-stream")
                .header(
                    "authorization",
                    format!("vapid t={}, k={}", self.jwt(&aud)?, self.schluessel()),
                )
                .body(body)
                .send()
                .await
                .map_err(|_| "no connection".to_string())?;
            if r.status().is_success() {
                Ok(())
            } else {
                Err(format!("push service answered {}", r.status().as_u16()))
            }
        })
    }
}

/// The fake of `decuma dev` and the tests: collects what would be pushed.
#[derive(Default)]
pub struct PushSammler(pub Mutex<Vec<(Abo, Vec<u8>)>>);

impl Push for PushSammler {
    fn schluessel(&self) -> String {
        "dev".into()
    }
    fn senden<'a>(&'a self, abo: &'a Abo, nachricht: &'a [u8]) -> BoxFuture<'a, Result<(), String>> {
        self.0.lock().expect("lock").push((abo.clone(), nachricht.to_vec()));
        Box::pin(async { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The browser's side decrypts what the server encrypted (RFC 8291 key schedule both ways).
    #[test]
    fn a_browser_decrypts_the_message() {
        let rng = SystemRandom::new();
        let ua = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let ua_pub = ua.compute_public_key().unwrap().as_ref().to_vec();
        let auth = [7u8; 16];
        let abo = Abo {
            endpoint: String::new(),
            p256dh: B64.encode(&ua_pub),
            auth: B64.encode(auth),
        };
        let body = verschluesseln(&abo, b"Frist naht").unwrap();
        let (salt, rest) = body.split_at(16);
        assert_eq!(&rest[..4], &4096u32.to_be_bytes());
        let as_pub = &rest[5..5 + rest[4] as usize];
        let mut record = rest[5 + as_pub.len()..].to_vec();
        let ecdh = agreement::agree_ephemeral(
            ua,
            &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, as_pub),
            |s| s.to_vec(),
        )
        .unwrap();
        let (cek, nonce) = ableiten(&ecdh, &auth, &ua_pub, as_pub, salt).unwrap();
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).unwrap());
        let plain = key
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(&nonce).unwrap(),
                aead::Aad::empty(),
                &mut record,
            )
            .unwrap();
        assert_eq!(plain, b"Frist naht\x02");
    }
}
