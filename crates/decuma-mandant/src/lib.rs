//! Parties and access: Accounts and sessions, the Mandant with its master data, API-Schlüssel,
//! the Freigaberichtlinie, and the authentication of REST calls.

use chrono::{DateTime, Utc};
use decuma_commands::{Entry, Error, entry};
use decuma_core::Uuid;
use sha2::{Digest, Sha256};

pub mod account;
pub mod auth;
pub mod bereitschaft;
pub mod delegation;
pub mod einrichtung;
pub mod elster_name;
pub mod email;
pub mod fristen;
pub mod konto;
pub mod mandant;
pub mod merkmale;
pub mod rechtstexte;
pub mod richtlinie;
pub mod schluessel;
pub mod sitzverlegung;
pub mod steuernummer;
pub mod team;
pub mod voranmeldungszeitraum;

pub use auth::{Mcp, Zugang};
pub use einrichtung::{Erweiterung, NichtAngeboten, Registrierung, ServerCommand};
pub use email::Einstellungen;
pub use richtlinie::Richtlinie;

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<account::Registrieren>(),
        entry::<account::Anmelden>(),
        entry::<account::Abmelden>(),
        entry::<account::Sitzungen>(),
        entry::<account::ConfirmSecondFactor>(),
        entry::<account::SitzungBeenden>(),
        entry::<account::PasswortAendern>(),
        entry::<account::ZweiterFaktorEinrichten>(),
        entry::<account::ZweiterFaktorBestaetigen>(),
        entry::<account::AccountLoeschen>(),
        entry::<account::PasswortMitCode>(),
        entry::<email::BestaetigungAnfordern>(),
        entry::<email::Bestaetigen>(),
        entry::<email::PasswortVergessen>(),
        entry::<email::PasswortZuruecksetzen>(),
        entry::<email::BestaetigtMarkieren>(),
        entry::<einrichtung::InstallationLesen>(),
        entry::<einrichtung::CodeErzeugen>(),
        entry::<einrichtung::CodeLesen>(),
        entry::<einrichtung::ZugangZuruecksetzen>(),
        entry::<konto::Lesen>(),
        entry::<konto::DatenSetzen>(),
        entry::<konto::NutzungSetzen>(),
        entry::<konto::CodesErzeugen>(),
        entry::<konto::FaktorAusschalten>(),
        entry::<konto::AlleBeenden>(),
        entry::<rechtstexte::Annehmen>(),
        entry::<mandant::Anlegen>(),
        entry::<mandant::Liste>(),
        entry::<mandant::Lesen>(),
        entry::<bereitschaft::Abfrage>(),
        entry::<steuernummer::TaxOfficeList>(),
        entry::<fristen::Liste>(),
        entry::<voranmeldungszeitraum::VorschlagLesen>(),
        entry::<mandant::StammdatenSetzen>(),
        entry::<mandant::StammdatenAbSetzen>(),
        entry::<mandant::StammdatenGueltig>(),
        entry::<mandant::StammdatenVerlauf>(),
        entry::<mandant::PersonAnlegen>(),
        entry::<mandant::BetriebAnlegen>(),
        entry::<mandant::TaetigkeitSetzen>(),
        entry::<mandant::BrandsSet>(),
        entry::<mandant::ClientSetzen>(),
        entry::<mandant::IdnrSetzen>(),
        entry::<mandant::BetriebMerkmaleSetzen>(),
        entry::<mandant::BuchfuehrungspflichtMitteilung>(),
        entry::<mandant::RechtsformSetzen>(),
        entry::<mandant::MandantLoeschen>(),
        entry::<schluessel::Anlegen>(),
        entry::<schluessel::Liste>(),
        entry::<schluessel::Widerrufen>(),
        entry::<delegation::Get>(),
        entry::<delegation::SetMajor>(),
        entry::<delegation::SetStanding>(),
        entry::<team::TeamListe>(),
        entry::<team::ZugriffLesen>(),
        entry::<team::RechteSetzen>(),
        entry::<team::NurLesen>(),
        entry::<team::Entziehen>(),
        entry::<team::Verlassen>(),
        entry::<team::InhaberschaftUebertragen>(),
        entry::<team::ZugriffMeiner>(),
        entry::<team::BerufAendern>(),
        entry::<team::FreigabeAnfragen>(),
        entry::<team::Einladen>(),
        entry::<team::Zurueckziehen>(),
        entry::<team::ErneutSenden>(),
        entry::<team::LinkLesen>(),
        entry::<team::EinladungLesen>(),
        entry::<team::Annehmen>(),
        entry::<team::EinladungRegistrieren>(),
        entry::<richtlinie::Lesen>(),
        entry::<richtlinie::Setzen>(),
        entry::<richtlinie::TabelleLesen>(),
        entry::<richtlinie::ZelleSetzen>(),
    ]
}

pub fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

/// 244 random bits from the operating system, hex-encoded.
pub fn random_secret() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

pub(crate) use decuma_commands::internal;

/// A bearer token: `<prefix>.<owner id>.<own id>.<secret>`; only the hash of the secret is stored.
pub fn token(prefix: &str, owner: Uuid, id: Uuid, secret: &str) -> String {
    format!("{prefix}.{owner}.{id}.{secret}")
}

pub fn parse_token<'a>(token: &'a str, prefix: &str) -> Option<(Uuid, Uuid, &'a str)> {
    let mut parts = token.splitn(4, '.');
    if parts.next()? != prefix {
        return None;
    }
    let owner = parts.next()?.parse().ok()?;
    let id = parts.next()?.parse().ok()?;
    Some((owner, id, parts.next()?))
}

pub(crate) fn passwort_hash(passwort: &str) -> Result<String, Error> {
    use argon2::PasswordHasher;
    argon2::Argon2::default()
        .hash_password(passwort.as_bytes())
        .map(|h| h.to_string())
        .map_err(internal)
}

#[cfg(any(test, feature = "test-hooks"))]
thread_local! {
    static VERIFICATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Password verifications run on this thread so far: lets a test compare the work two answers
/// cost instead of their wall-clock time. Only with the feature `test-hooks`.
#[cfg(any(test, feature = "test-hooks"))]
pub fn password_verifications() -> u64 {
    VERIFICATIONS.get()
}

pub(crate) fn passwort_passt(passwort: &str, hash: &str) -> bool {
    use argon2::PasswordVerifier;
    #[cfg(any(test, feature = "test-hooks"))]
    VERIFICATIONS.set(VERIFICATIONS.get() + 1);
    argon2::PasswordHash::new(hash).is_ok_and(|h| {
        argon2::Argon2::default()
            .verify_password(passwort.as_bytes(), &h)
            .is_ok()
    })
}

/// RFC 6238 time-based one-time code: HMAC-SHA1, 30 s steps, 6 digits.
pub(crate) fn totp(secret: &[u8], at: DateTime<Utc>) -> u32 {
    use hmac::{KeyInit, Mac};
    let step = (at.timestamp() / 30) as u64;
    let mut mac = hmac::Hmac::<sha1::Sha1>::new_from_slice(secret).expect("any key length");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let o = (h[19] & 0x0f) as usize;
    let bin = u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]]);
    bin % 1_000_000
}

/// The code an authenticator app shows for a base32 secret at a time (tests, scripted sign-in).
pub fn totp_code(secret_b32: &str, at: DateTime<Utc>) -> Option<String> {
    let secret = data_encoding::BASE32_NOPAD.decode(secret_b32.as_bytes()).ok()?;
    Some(format!("{:06}", totp(&secret, at)))
}

/// The real clock, a service of `decuma dev` only: its instance time may stand still (`--clock`),
/// while an authenticator app shows the code of the real time.
pub struct TotpEchtzeit(pub std::sync::Arc<dyn decuma_core::Clock>);

/// The time step (30 s) whose code `code` is, within one step of `now`.
pub(crate) fn totp_schritt(secret_b32: &str, code: &str, now: DateTime<Utc>) -> Option<i64> {
    let secret = data_encoding::BASE32_NOPAD.decode(secret_b32.as_bytes()).ok()?;
    let code = code.trim().parse::<u32>().ok()?;
    [-30, 0, 30]
        .iter()
        .map(|d| now + chrono::Duration::seconds(*d))
        .find(|t| totp(&secret, *t) == code)
        .map(|t| t.timestamp().div_euclid(30))
}

/// [`totp_schritt`] at the instance clock, or (dev) the real time.
pub(crate) fn totp_schritt_ctx(ctx: &decuma_commands::Ctx, secret_b32: &str, code: &str) -> Option<i64> {
    totp_schritt(secret_b32, code, ctx.now).or_else(|| {
        ctx.services
            .get::<TotpEchtzeit>()
            .ok()
            .and_then(|uhr| totp_schritt(secret_b32, code, uhr.0.now()))
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn totp_matches_rfc_6238_vector() {
        // RFC 6238 appendix B, SHA-1, T = 59 s: 94287082 (8 digits), so 287082 with 6.
        let at = chrono::DateTime::from_timestamp(59, 0).unwrap();
        assert_eq!(super::totp(b"12345678901234567890", at), 287082);
    }
}
