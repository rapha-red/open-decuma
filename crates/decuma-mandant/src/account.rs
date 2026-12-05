//! Accounts and sessions: registration, sign-in with password and optional second factor,
//! sessions as server-side rows, throttling of failed sign-ins, re-confirmation of the password.

use chrono::{DateTime, Duration, Utc};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Kind, Scope, Target};
use decuma_core::{AccountId, MandantId, Uuid};
use serde::{Deserialize, Serialize};

use crate::{internal, passwort_hash, passwort_passt, random_secret, sha256, token};

/// A session ends after this long without use; each use extends it to this long from the use.
pub const SESSION_IDLE_LIMIT: Duration = Duration::days(30);
/// A session ends at the latest this long after the sign-in, however often it is used.
pub const SESSION_ABSOLUTE_LIMIT: Duration = Duration::days(90);
/// A use writes the extension only when it moves the end by at least this much, so a session
/// is written at most once per interval and not on every request.
pub const SESSION_RENEWAL_INTERVAL: Duration = Duration::hours(1);
/// Failed sign-ins tolerated per source address across Accounts inside `FEHLER_FENSTER`.
pub const FEHLER_PRO_ADRESSE: i64 = 20;
pub const FEHLER_FENSTER: Duration = Duration::minutes(15);
/// Failed sign-ins tolerated per e-mail address and source inside `FEHLER_FENSTER`, whether the
/// address has an Account or not; then that source backs off until its failures leave the window.
/// A source that is not the owner's cannot lock the owner out elsewhere, and one source guesses at
/// most 5 passwords of an Account per 15 minutes (480 a day), 20 across addresses
/// (`FEHLER_PRO_ADRESSE`). A source is an IPv4 address or an IPv6 /64 (`source_key`).
pub const FAILURES_PER_SOURCE: i64 = 5;
/// Failed sign-ins of an Account from all sources inside `CEILING_WINDOW`. Above it a source the
/// Account never had a session from gets in only with password and code in one call, and any
/// failure reads as a wrong password; without the second factor (or after
/// `CODE_FAILURES_PER_ACCOUNT`) the owner resets the password by mail, and the source that completes
/// the reset counts as theirs. Guessing spread over many sources so stays bounded at 50 an hour.
/// A completed password reset (link or recovery code) lifts both counts.
pub const FAILURES_PER_ACCOUNT: i64 = 50;
pub const CEILING_WINDOW: Duration = Duration::hours(1);
/// Wrong codes of the second factor (after the right password) per Account inside `CEILING_WINDOW`,
/// across sources. Above it no code is checked, at sign-in or step-up (`session.confirm_second_factor`),
/// from any source, until they leave the window; a new source gets in only through a reset by mail,
/// as above the ceiling without the second factor. Guessing a code (about 3 in a million each)
/// stays at 10 an hour.
pub const CODE_FAILURES_PER_ACCOUNT: i64 = 10;
const MIN_PASSWORT: usize = 12;

/// At least 12 characters and at least one that is neither letter nor digit; the refusal names
/// what is missing.
pub(crate) fn passwort_regel(p: &str) -> Result<(), Error> {
    let lang = p.chars().count() >= MIN_PASSWORT;
    let sonder = p.chars().any(|c| !c.is_alphanumeric());
    let (en, de) = match (lang, sonder) {
        (true, true) => return Ok(()),
        (false, true) => (
            format!("the password has fewer than {MIN_PASSWORT} characters"),
            format!("Das Passwort hat weniger als {MIN_PASSWORT} Zeichen."),
        ),
        (true, false) => (
            "the password has no special character (neither letter nor digit)".to_string(),
            "Dem Passwort fehlt ein Sonderzeichen (weder Buchstabe noch Ziffer).".to_string(),
        ),
        (false, false) => (
            format!("the password has fewer than {MIN_PASSWORT} characters and no special character"),
            format!("Das Passwort hat weniger als {MIN_PASSWORT} Zeichen und kein Sonderzeichen."),
        ),
    };
    Err(Error::new(Code::Validation, en)
        .de(de)
        .next(format!(
            "Choose at least {MIN_PASSWORT} characters with at least one special character (neither letter nor digit)."
        ))
        .next_de(format!(
            "Wähle mindestens {MIN_PASSWORT} Zeichen mit mindestens einem Sonderzeichen (weder Buchstabe noch Ziffer)."
        )))
}

pub(crate) fn normalise_email(e: &str) -> String {
    e.trim().to_lowercase()
}

fn wrong() -> Error {
    Error::new(Code::NotAuthenticated, "e-mail or password wrong")
        .de("E-Mail oder Passwort stimmt nicht.")
        .next("Check both and try again; if it keeps failing, set a new password (account.forgot_password), after that you can sign in on this device. If you registered just now, first confirm your address with the link in the confirmation mail (account.request_email_confirmation sends a new one).")
        .next_de("Prüfe beides und versuche es noch einmal; klappt es weiter nicht, setze ein neues Passwort (account.forgot_password), danach kannst du dich auf diesem Gerät anmelden. Hast du dich gerade registriert, bestätige zuerst deine E-Mail-Adresse mit dem Link aus der Bestätigungsmail (account.request_email_confirmation schickt einen neuen).")
}

fn code_wrong() -> Error {
    Error::new(Code::NotAuthenticated, "the code is wrong or used")
        .de("Der Code stimmt nicht oder wurde schon benutzt.")
        .next("Enter the current code of your authenticator app or an unused recovery code.")
        .next_de("Gib den aktuellen Code deiner Authenticator-App oder einen unbenutzten Wiederherstellungscode ein.")
}

pub(crate) fn account_of(actor: &Actor) -> Result<AccountId, Error> {
    match actor {
        Actor::Human { account_id } => Ok(*account_id),
        _ => Err(
            Error::new(Code::NotAllowed, "only a person signed in to the Account can do this")
                .de("Das kann nur eine Person, die im Account angemeldet ist."),
        ),
    }
}

/// The reusable re-confirmation: fails unless `passwort` is the Account's current password.
/// Works in any transaction; it sets the Account setting for the lookup.
pub async fn passwort_bestaetigen(ctx: &mut Ctx, account: AccountId, passwort: &str) -> Result<(), Error> {
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(account.to_string())
        .execute(ctx.db())
        .await?;
    let hash: Option<String> = sqlx::query_scalar("select passwort_hash from account where account_id = $1")
        .bind(account.0)
        .fetch_optional(ctx.db())
        .await?;
    if hash.is_some_and(|h| passwort_passt(passwort, &h)) {
        Ok(())
    } else {
        Err(Error::new(Code::NotAllowed, "the password is wrong")
            .de("Das Passwort stimmt nicht.")
            .next("Re-confirm with your current password.")
            .next_de("Bestätige mit deinem aktuellen Passwort."))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AccountRegistrierenPayload")]
#[serde(deny_unknown_fields)]
pub struct RegistrierenPayload {
    pub email: String,
    /// At least 12 characters with one that is neither letter nor digit.
    #[serde(rename = "password")]
    pub passwort: String,
    #[serde(default)]
    #[serde(rename = "display_name")]
    pub anzeigename: Option<String>,
    /// The code of an Einrichtungslink (`decuma setup-link`): creates the Account while
    /// registration is closed, with the address counted as confirmed.
    #[serde(default)]
    pub einrichtungscode: Option<String>,
    /// The person accepts the terms and has read the privacy notice of the installation
    /// (`installation.links`); required where the installation configures their versions.
    #[serde(default)]
    pub rechtstexte_angenommen: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AccountRef {
    pub account_id: AccountId,
}

/// Registration under the policy of the installation (`einrichtung::registrierung_pruefen`);
/// sends the confirmation link unless an Einrichtungscode vouched for the address. A Mandant needs
/// a confirmed address, and so does signing in. An address that has an Account gets the same answer
/// (with an id that names nothing) and a reset link by mail.
pub struct Registrieren;

impl Command for Registrieren {
    const NAME: &'static str = "account.register";
    const DESCRIPTION: &'static str = "Register an Account with e-mail and password.";
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    const SECRET: &'static [&'static str] = &["password", "einrichtungscode"];
    type Payload = RegistrierenPayload;
    type Output = AccountRef;
    async fn handle(p: RegistrierenPayload, ctx: &mut Ctx) -> Result<AccountRef, Error> {
        let email = normalise_email(&p.email);
        if !email.contains('@') {
            return Err(
                Error::new(Code::Validation, "e-mail address without @").de("Die E-Mail-Adresse braucht ein @.")
            );
        }
        passwort_regel(&p.passwort)?;
        let bestaetigt = crate::einrichtung::registrierung_pruefen(ctx, p.einrichtungscode.as_deref()).await?;
        let taken: bool = sqlx::query_scalar("select exists(select 1 from login_email where email = $1)")
            .bind(&email)
            .fetch_one(ctx.db())
            .await?;
        if p.einrichtungscode.is_some() {
            // Only the operator holds an Einrichtungscode; it is not used up for nothing.
            if taken {
                return Err(Error::new(Code::Conflict, "an Account with this e-mail address exists")
                    .de("Zu dieser E-Mail-Adresse gibt es schon einen Account."));
            }
        } else {
            crate::rechtstexte::check_acceptance(ctx, p.rechtstexte_angenommen)?;
        }
        let hash = passwort_hash(&p.passwort)?;
        if taken {
            // Answers as for a new address, at the same cost, so the answer does not tell whether
            // the address has an Account; its owner gets a reset link instead of a confirmation.
            if !bestaetigt {
                crate::email::reset_link_senden(ctx, &email).await?;
            }
            ctx.log = false;
            return Ok(AccountRef {
                account_id: AccountId::new(),
            });
        }
        let id = AccountId::new();
        ctx.set_target(Target::Account(id)).await?;
        sqlx::query(
            "insert into account (account_id, email, anzeigename, passwort_hash, erstellt_am) values ($1, $2, $3, $4, $5)",
        )
        .bind(id.0)
        .bind(&email)
        .bind(&p.anzeigename)
        .bind(hash)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        sqlx::query("insert into login_email (email, account_id) values ($1, $2)")
            .bind(&email)
            .bind(id.0)
            .execute(ctx.db())
            .await?;
        // The operator's first Account through an Einrichtungslink accepts at the first sign-in.
        if p.einrichtungscode.is_none() {
            crate::rechtstexte::bei_registrierung(ctx, id, p.rechtstexte_angenommen).await?;
        }
        if bestaetigt {
            crate::email::bestaetigt_setzen(ctx, id).await?;
        } else {
            let sprache = ctx.sprache;
            crate::email::senden(ctx, id, &email, crate::email::Art::Bestaetigung, sprache).await?;
        }
        ctx.emit("account.registered", serde_json::json!({ "account_id": id }));
        Ok(AccountRef { account_id: id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnmeldenPayload {
    pub email: String,
    #[serde(rename = "password")]
    pub passwort: String,
    /// The six-digit code, if the second factor is on.
    #[serde(default)]
    pub code: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SitzungNeu {
    pub account_id: AccountId,
    #[serde(rename = "session_id")]
    pub sitzung_id: Uuid,
    /// Bearer token for REST, CLI and the browser cookie. Shown once.
    pub token: String,
    /// When the session ends unless used before; each use moves it to `SESSION_IDLE_LIMIT` from then.
    #[serde(rename = "expires_at", alias = "laeuft_ab_am")]
    pub laeuft_ab_am: DateTime<Utc>,
    /// When the session ends at the latest, however often it is used.
    pub ends_at_latest: DateTime<Utc>,
}

/// The source of `fehler_merken` when the call names none (in-process callers).
const NO_SOURCE: &str = "-";

/// The source a failed sign-in counts for: an IPv4 address, or the /64 of an IPv6 address (the
/// prefix of one connection; privacy addresses rotate inside it); an IPv4-mapped address as IPv4.
pub fn source_key(address: &str) -> String {
    use std::net::IpAddr;
    match address.trim().parse::<IpAddr>() {
        Ok(IpAddr::V6(a)) => match a.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = a.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        },
        Ok(a) => a.to_string(),
        Err(_) => address.to_string(),
    }
}

/// Records a failed sign-in for the address (by its hash) and source, and for the Account if the
/// address has one; deletes the source rows the throttle no longer needs.
async fn fehler_merken(ctx: &Ctx, account: Option<AccountId>, email: &str, code: bool) {
    let res = async {
        let mut tx = ctx.pool.begin().await?;
        if let Some(a) = account {
            sqlx::query("select set_config('decuma.account_id', $1, true)")
                .bind(a.to_string())
                .execute(&mut *tx)
                .await?;
            sqlx::query("insert into anmeldefehler (account_id, at, code) values ($1, $2, $3)")
                .bind(a.0)
                .bind(ctx.now)
                .bind(code)
                .execute(&mut *tx)
                .await?;
        }
        let source = ctx.address.as_deref().map_or(NO_SOURCE.to_string(), source_key);
        sqlx::query("insert into anmeldefehler_adresse (adresse, at, email_hash) values ($1, $2, $3)")
            .bind(source)
            .bind(ctx.now)
            .bind(sha256(email.as_bytes()))
            .execute(&mut *tx)
            .await?;
        sqlx::query("delete from anmeldefehler_adresse where at < $1")
            .bind(ctx.now - FEHLER_FENSTER)
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }
    .await;
    if let Err(e) = res {
        eprintln!("failed sign-in not recorded: {e}");
    }
}

/// A recovery code without separators and case, as it is hashed.
pub(crate) fn code_norm(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Uses up a recovery code of the Account; false if it is unknown or used.
async fn code_einloesen(ctx: &mut Ctx, account: AccountId, code: &str) -> Result<bool, Error> {
    let n = sqlx::query(
        "update wiederherstellungscode set verwendet_am = $3
         where account_id = $1 and code_hash = $2 and verwendet_am is null",
    )
    .bind(account.0)
    .bind(sha256(code_norm(code).as_bytes()))
    .bind(ctx.now)
    .execute(ctx.db())
    .await?
    .rows_affected();
    Ok(n == 1)
}

fn gedrosselt() -> Error {
    Error::new(Code::NotAllowed, "too many failed sign-ins")
        .de("Zu viele fehlgeschlagene Anmeldungen.")
        .next("Wait 15 minutes, then try again, or set a new password (account.forgot_password).")
        .next_de("Warte 15 Minuten und versuche es dann noch einmal, oder setze ein neues Passwort.")
}

/// What sign-in and the reset with a recovery code check before any secret, alike whether the
/// address has an Account: the Account of the address (the transaction set to it), and whether the
/// source backs off: 20 failures across addresses, or `FAILURES_PER_SOURCE` for this address since
/// the window began or the last completed reset.
async fn vorpruefen(ctx: &mut Ctx, email: &str) -> Result<(Option<AccountId>, bool), Error> {
    let id: Option<AccountId> = sqlx::query_scalar("select account_id from login_email where email = $1")
        .bind(email)
        .fetch_optional(ctx.db())
        .await?
        .map(AccountId);
    let fenster = ctx.now - FEHLER_FENSTER;
    let mut seit = fenster;
    if let Some(id) = id {
        ctx.set_target(Target::Account(id)).await?;
        let reset: Option<DateTime<Utc>> =
            sqlx::query_scalar("select sign_in_failures_cleared_at from account where account_id = $1")
                .bind(id.0)
                .fetch_one(ctx.db())
                .await?;
        seit = reset.map_or(fenster, |r| r.max(fenster));
    }
    let source = ctx.address.as_deref().map(source_key);
    let (alle, diese): (i64, i64) = sqlx::query_as(
        "select count(*) filter (where at > $2), count(*) filter (where email_hash = $3 and at > $4)
         from anmeldefehler_adresse where adresse = $1",
    )
    .bind(source.as_deref().unwrap_or(NO_SOURCE))
    .bind(fenster)
    .bind(sha256(email.as_bytes()))
    .bind(seit)
    .fetch_one(ctx.db())
    .await?;
    Ok((
        id,
        (source.is_some() && alle >= FEHLER_PRO_ADRESSE) || diese >= FAILURES_PER_SOURCE,
    ))
}

/// Whether the Account is closed to the caller's source: `FAILURES_PER_ACCOUNT` failures or
/// `CODE_FAILURES_PER_ACCOUNT` wrong codes within `CEILING_WINDOW` since the last completed reset,
/// and the source is neither one the Account had a session from nor the one that completed the
/// reset. Returns (closed, codes used up); codes used up hold for every source, the owner's too:
/// no code of the second factor is checked until they leave the window.
async fn above_ceiling(ctx: &mut Ctx, id: AccountId) -> Result<(bool, bool), Error> {
    let (alle, codes, reset_quelle): (i64, i64, Option<String>) = sqlx::query_as(
        "with f as (select f.code from anmeldefehler f, account a
                    where f.account_id = $1 and a.account_id = $1
                      and f.at > greatest($2, coalesce(a.sign_in_failures_cleared_at, '-infinity')))
         select (select count(*) from f), (select count(*) from f where code),
                (select sign_in_cleared_source from account where account_id = $1)",
    )
    .bind(id.0)
    .bind(ctx.now - CEILING_WINDOW)
    .fetch_one(ctx.db())
    .await?;
    let codes_aus = codes >= CODE_FAILURES_PER_ACCOUNT;
    if alle < FAILURES_PER_ACCOUNT && !codes_aus {
        return Ok((false, false));
    }
    let Some(source) = ctx.address.as_deref().map(source_key) else {
        return Ok((true, codes_aus));
    };
    if reset_quelle.as_deref() == Some(source.as_str()) {
        return Ok((false, codes_aus));
    }
    let sitzungen: Vec<String> =
        sqlx::query_scalar("select distinct adresse from sitzung where account_id = $1 and adresse is not null")
            .bind(id.0)
            .fetch_all(ctx.db())
            .await?;
    let bekannt = sitzungen.iter().any(|a| source_key(a) == source);
    Ok((!bekannt, codes_aus))
}

/// The refusal while the Account's codes are used up (`CODE_FAILURES_PER_ACCOUNT` per
/// `CEILING_WINDOW`): no code is checked, a right one neither. Not a sign-out.
fn codes_gesperrt() -> Error {
    Error::new(Code::NotAllowed, "too many wrong codes of the second factor")
        .de("Zu viele falsche Codes des zweiten Faktors.")
        .next("Wait an hour, then enter a current code again.")
        .next_de("Warte eine Stunde, dann gib wieder einen aktuellen Code ein.")
}

/// An Argon2 hash of no Account's password: an unknown address costs the same verification as a
/// known one, so the answer time does not tell whether the address has an Account.
fn no_account_hash() -> &'static str {
    static H: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    H.get_or_init(|| passwort_hash("no Account has this password").expect("argon2 with default parameters"))
}

pub struct Anmelden;

impl Command for Anmelden {
    const NAME: &'static str = "session.sign_in";
    const DESCRIPTION: &'static str =
        "Sign in with e-mail, password and, if on, the second factor; returns a session token.";
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    const SECRET: &'static [&'static str] = &["password", "code", "token"];
    type Payload = AnmeldenPayload;
    type Output = SitzungNeu;
    async fn handle(p: AnmeldenPayload, ctx: &mut Ctx) -> Result<SitzungNeu, Error> {
        let email = normalise_email(&p.email);
        let (id, zurueck) = vorpruefen(ctx, &email).await?;
        // Every refusal below costs one verification, as an address without an Account does.
        if zurueck {
            let _ = passwort_passt(&p.passwort, no_account_hash());
            return Err(gedrosselt());
        }
        let Some(id) = id else {
            let _ = passwort_passt(&p.passwort, no_account_hash());
            fehler_merken(ctx, None, &email, false).await;
            return Err(wrong());
        };
        let (geschlossen, codes_aus) = above_ceiling(ctx, id).await?;
        let (hash, totp, aktiv, bestaetigt): (String, Option<String>, bool, bool) = sqlx::query_as(
            "select passwort_hash, totp_geheimnis, totp_aktiv, email_bestaetigt_am is not null from account where account_id = $1",
        )
        .bind(id.0)
        .fetch_one(ctx.db())
        .await?;
        if !passwort_passt(&p.passwort, &hash) {
            fehler_merken(ctx, Some(id), &email, false).await;
            return Err(wrong());
        }
        // No usable Account before its address is confirmed (owner decision 2026-12-02): the answer
        // of a wrong password, at the same cost, so registering an address and signing in tells
        // nobody whether it had an Account. The setup code and an installation without mail confirm
        // at registration.
        if !bestaetigt {
            // Counted as a failure too, so the backoff does not tell either.
            fehler_merken(ctx, Some(id), &email, false).await;
            return Err(wrong());
        }
        // Closed to this source: password and code in one call, and every failure reads as a
        // wrong password, so no answer tells whether the password was right. Without the second
        // factor, or with its codes used up, the owner's way in is a reset by mail; the source that
        // completes it counts as theirs (`zugaenge_beenden`).
        if geschlossen && (!aktiv || codes_aus || p.code.is_none()) {
            return Err(wrong());
        }
        // From a source the Account knows: the same limit on codes, said as it is.
        if aktiv && codes_aus {
            return Err(codes_gesperrt());
        }
        if aktiv {
            let Some(code) = p.code.as_deref() else {
                return Err(Error::new(Code::Validation, "the second factor is on: give the code")
                    .de("Der zweite Faktor ist an: Gib den Code ein.")
                    .next("Repeat the sign-in with the code of your authenticator app or a recovery code in code.")
                    .next_de("Gib den Code deiner Authenticator-App oder einen Wiederherstellungscode ein."));
            };
            // A code signs in once (RFC 6238 section 5.2): its step must lie after the last used.
            let schritt = totp.as_deref().and_then(|s| crate::totp_schritt_ctx(ctx, s, code));
            let frisch = match schritt {
                Some(s) => sqlx::query(
                    "update account set totp_schritt = $2 where account_id = $1 and coalesce(totp_schritt, -1) < $2",
                )
                .bind(id.0)
                .bind(s)
                .execute(ctx.db())
                .await?
                .rows_affected()
                    == 1,
                None => false,
            };
            let ok = frisch || code_einloesen(ctx, id, code).await?;
            if !ok {
                fehler_merken(ctx, Some(id), &email, true).await;
                return Err(if geschlossen { wrong() } else { code_wrong() });
            }
        }
        let sitzung = Uuid::new_v4();
        let secret = random_secret();
        let laeuft_ab_am = ctx.now + SESSION_IDLE_LIMIT;
        // A sign-in with the code counts as the session's first step-up (ADR 0036).
        sqlx::query(
            "insert into sitzung (account_id, id, token_hash, erstellt_am, laeuft_ab_am, adresse, second_factor_at)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id.0)
        .bind(sitzung)
        .bind(sha256(secret.as_bytes()))
        .bind(ctx.now)
        .bind(laeuft_ab_am)
        .bind(&ctx.address)
        .bind(aktiv.then_some(ctx.now))
        .execute(ctx.db())
        .await?;
        Ok(SitzungNeu {
            account_id: id,
            sitzung_id: sitzung,
            token: token("ds", id.0, sitzung, &secret),
            laeuft_ab_am,
            ends_at_latest: ctx.now + SESSION_ABSOLUTE_LIMIT,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MitCodePayload {
    pub email: String,
    /// An unused recovery code of the second factor.
    pub code: String,
    #[serde(rename = "new_password")]
    pub neues_passwort: String,
}

/// A new password with the e-mail address and a recovery code, for an installation that cannot
/// mail a reset link. The code is used up; every session ends; the second factor stays. Unknown
/// address and wrong code read alike and count as failed sign-ins.
pub struct PasswortMitCode;

/// After a reset of the password (link or recovery code), whoever held the Account before holds
/// nothing of it: every session ends, every API-Schlüssel the Account created (and with it every
/// OAuth connection) is revoked, every open reset link expires, earlier failed sign-ins stop
/// counting. The target stays the Account.
pub(crate) async fn zugaenge_beenden(ctx: &mut Ctx, account: AccountId) -> Result<(), Error> {
    // The reset proves the owner: earlier failed sign-ins no longer throttle the Account, and the
    // source it was completed from counts as the owner's above the ceiling.
    sqlx::query(
        "update account set sign_in_failures_cleared_at = $2, sign_in_cleared_source = $3 where account_id = $1",
    )
    .bind(account.0)
    .bind(ctx.now)
    .bind(ctx.address.as_deref().map(source_key))
    .execute(ctx.db())
    .await?;
    sqlx::query("update sitzung set beendet_am = $2 where account_id = $1 and beendet_am is null")
        .bind(account.0)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    sqlx::query(
        "update email_link set gueltig_bis = $2 where account_id = $1 and art = 'passwort' and eingeloest_am is null and gueltig_bis > $2",
    )
    .bind(account.0)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    let mandanten: Vec<Uuid> = sqlx::query_scalar("select mandant from account_mandant where account_id = $1")
        .bind(account.0)
        .fetch_all(ctx.db())
        .await?;
    // Each revocation stands in the Mandant's Command-Log as one by hand would, by the person.
    let zurueck = std::mem::replace(&mut ctx.actor, Actor::Human { account_id: account });
    for m in mandanten {
        sqlx::query("select set_config('decuma.mandant_id', $1, true)")
            .bind(m.to_string())
            .execute(ctx.db())
            .await?;
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "update api_schluessel set widerrufen_am = $2 where erstellt_von = $1 and widerrufen_am is null returning id",
        )
        .bind(account.0)
        .bind(ctx.now)
        .fetch_all(ctx.db())
        .await?;
        for id in ids {
            let id = serde_json::json!({ "id": id });
            ctx.log_in(Target::Mandant(MandantId(m)), "api_key.revoke", &id, &id)
                .await?;
        }
    }
    ctx.actor = zurueck;
    Ok(())
}

impl Command for PasswortMitCode {
    const NAME: &'static str = "account.reset_password_with_recovery_code";
    const DESCRIPTION: &'static str =
        "Set a new password with your e-mail address and an unused recovery code; ends every session.";
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    const SECRET: &'static [&'static str] = &["code", "new_password"];
    type Payload = MitCodePayload;
    type Output = Ok_;
    async fn handle(p: MitCodePayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        passwort_regel(&p.neues_passwort)?;
        let email = normalise_email(&p.email);
        let (id, zurueck) = vorpruefen(ctx, &email).await?;
        if zurueck {
            return Err(gedrosselt());
        }
        let Some(id) = id else {
            fehler_merken(ctx, None, &email, false).await;
            return Err(code_wrong());
        };
        if !code_einloesen(ctx, id, &p.code).await? {
            fehler_merken(ctx, Some(id), &email, false).await;
            return Err(code_wrong());
        }
        sqlx::query("update account set passwort_hash = $2 where account_id = $1")
            .bind(id.0)
            .bind(passwort_hash(&p.neues_passwort)?)
            .execute(ctx.db())
            .await?;
        zugaenge_beenden(ctx, id).await?;
        Ok(Ok_ { ok: true })
    }
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AccountBeendet")]
pub struct Beendet {
    #[serde(rename = "session_id")]
    pub sitzung_id: Uuid,
}

pub struct Abmelden;

impl Command for Abmelden {
    const NAME: &'static str = "session.sign_out";
    const DESCRIPTION: &'static str = "Sign out: end the session this call comes with.";
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = Beendet;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Beendet, Error> {
        let id = ctx.session.ok_or_else(|| {
            Error::new(Code::Validation, "this call carries no session").de("Dieser Aufruf hat keine Sitzung.")
        })?;
        beenden(ctx, id).await?;
        Ok(Beendet { sitzung_id: id })
    }
}

async fn beenden(ctx: &mut Ctx, id: Uuid) -> Result<(), Error> {
    let n = sqlx::query("update sitzung set beendet_am = $2 where id = $1 and beendet_am is null")
        .bind(id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?
        .rows_affected();
    if n == 0 {
        return Err(Error::new(Code::NotFound, "no open session with this id").de("Diese Sitzung ist nicht offen."));
    }
    Ok(())
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SitzungInfo {
    #[serde(rename = "session_id")]
    pub sitzung_id: Uuid,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "expires_at", alias = "laeuft_ab_am")]
    pub laeuft_ab_am: DateTime<Utc>,
    #[serde(rename = "address")]
    pub adresse: Option<String>,
    pub diese: bool,
}

pub struct Sitzungen;

impl Command for Sitzungen {
    const NAME: &'static str = "session.list";
    const DESCRIPTION: &'static str = "List the open sessions of your Account: filter, sort, page; no CSV export.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&SITZUNGEN);
    type Payload = Listenabfrage;
    type Output = Liste<SitzungInfo>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<SitzungInfo>, Error> {
        type Row = (Uuid, DateTime<Utc>, DateTime<Utc>, Option<String>);
        let rows: Vec<Row> = sqlx::query_as(
            "select id, erstellt_am, laeuft_ab_am, adresse from sitzung
             where beendet_am is null and laeuft_ab_am > $1 order by erstellt_am",
        )
        .bind(ctx.now)
        .fetch_all(ctx.db())
        .await?;
        let rows = rows
            .into_iter()
            .map(|(id, erstellt_am, laeuft_ab_am, adresse)| SitzungInfo {
                sitzung_id: id,
                erstellt_am,
                laeuft_ab_am,
                adresse,
                diese: ctx.session == Some(id),
            })
            .collect();
        q.anwenden(rows, &SITZUNGEN)
    }
}

const SITZUNGEN: Spalten = Spalten {
    text: &["address"],
    datum: Some("created_at"),
    kategorien: &[],
    sortierbar: &["created_at", "expires_at"],
    csv: None,
};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SitzungId {
    #[serde(rename = "session_id")]
    pub sitzung_id: Uuid,
}

pub struct SitzungBeenden;

impl Command for SitzungBeenden {
    const NAME: &'static str = "session.end";
    const DESCRIPTION: &'static str = "End one of your sessions, for example on a lost device.";
    const SCOPE: Scope = Scope::Account;
    type Payload = SitzungId;
    type Output = Beendet;
    async fn handle(p: SitzungId, ctx: &mut Ctx) -> Result<Beendet, Error> {
        beenden(ctx, p.sitzung_id).await?;
        Ok(Beendet {
            sitzung_id: p.sitzung_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PasswortAendernPayload {
    #[serde(rename = "password")]
    pub passwort: String,
    #[serde(rename = "new_password")]
    pub neues_passwort: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AccountOk")]
pub struct Ok_ {
    pub ok: bool,
}

pub struct PasswortAendern;

impl Command for PasswortAendern {
    const NAME: &'static str = "account.update_password";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str = "Change your password; needs the current one.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    const SECRET: &'static [&'static str] = &["password", "new_password"];
    type Payload = PasswortAendernPayload;
    type Output = Ok_;
    async fn handle(p: PasswortAendernPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let account = account_of(&ctx.actor)?;
        passwort_bestaetigen(ctx, account, &p.passwort).await?;
        passwort_regel(&p.neues_passwort)?;
        sqlx::query("update account set passwort_hash = $2 where account_id = $1")
            .bind(account.0)
            .bind(passwort_hash(&p.neues_passwort)?)
            .execute(ctx.db())
            .await?;
        // Whoever knew the old password keeps no session; this one stays.
        andere_sitzungen_beenden(ctx, account).await?;
        Ok(Ok_ { ok: true })
    }
}

/// Ends every session of the Account except the calling one (after a change of the password or
/// of the second factor).
pub(crate) async fn andere_sitzungen_beenden(ctx: &mut Ctx, account: AccountId) -> Result<(), Error> {
    sqlx::query(
        "update sitzung set beendet_am = $2 where account_id = $1 and beendet_am is null and id is distinct from $3",
    )
    .bind(account.0)
    .bind(ctx.now)
    .bind(ctx.session)
    .execute(ctx.db())
    .await?;
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NurPasswort {
    #[serde(rename = "password")]
    pub passwort: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ZweiterFaktor {
    /// Base32 secret for the authenticator app. Shown once.
    pub secret: String,
    pub otpauth_url: String,
}

/// The set-up link of an authenticator app: issuer Decuma, the e-mail address as the label,
/// percent-encoded.
fn otpauth_url(email: &str, secret: &str) -> String {
    let label: String = email
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("otpauth://totp/Decuma:{label}?secret={secret}&issuer=Decuma")
}

#[test]
fn the_otpauth_label_is_the_percent_encoded_address() {
    assert_eq!(
        otpauth_url("erika+1&x@müller.example", "ABC"),
        "otpauth://totp/Decuma:erika%2B1%26x%40m%C3%BCller.example?secret=ABC&issuer=Decuma"
    );
}

pub struct ZweiterFaktorEinrichten;

impl Command for ZweiterFaktorEinrichten {
    const NAME: &'static str = "account.second_factor.set_up";
    const DESCRIPTION: &'static str =
        "Start the second factor: returns a secret for an authenticator app; confirm it with a code.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    const SECRET: &'static [&'static str] = &["password", "secret", "otpauth_url"];
    type Payload = NurPasswort;
    type Output = ZweiterFaktor;
    async fn handle(p: NurPasswort, ctx: &mut Ctx) -> Result<ZweiterFaktor, Error> {
        let account = account_of(&ctx.actor)?;
        passwort_bestaetigen(ctx, account, &p.passwort).await?;
        // A new secret switches the factor off: replacing it goes through the switch-off, which
        // needs the factor (D-256), not through the password alone.
        let aktiv: bool = sqlx::query_scalar("select totp_aktiv from account where account_id = $1")
            .bind(account.0)
            .fetch_one(ctx.db())
            .await?;
        if aktiv {
            return Err(Error::new(Code::Conflict, "the second factor is on already")
                .de("Der zweite Faktor ist schon an.")
                .next("To replace it, switch it off first (account.second_factor.disable), then set it up again.")
                .next_de("Zum Ersetzen zuerst ausschalten (account.second_factor.disable), dann neu einrichten."));
        }
        let raw: Vec<u8> = Uuid::new_v4()
            .as_bytes()
            .iter()
            .chain(Uuid::new_v4().as_bytes())
            .take(20)
            .copied()
            .collect();
        let secret = data_encoding::BASE32_NOPAD.encode(&raw);
        sqlx::query("update account set totp_geheimnis = $2, totp_aktiv = false where account_id = $1")
            .bind(account.0)
            .bind(&secret)
            .execute(ctx.db())
            .await?;
        let email: String = sqlx::query_scalar("select email from account where account_id = $1")
            .bind(account.0)
            .fetch_one(ctx.db())
            .await?;
        let otpauth_url = otpauth_url(&email, &secret);
        Ok(ZweiterFaktor { secret, otpauth_url })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Code6 {
    pub code: String,
}

pub struct ZweiterFaktorBestaetigen;

impl Command for ZweiterFaktorBestaetigen {
    const NAME: &'static str = "account.second_factor.confirm";
    const DESCRIPTION: &'static str = "Switch the second factor on with a code from the authenticator app.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    const SECRET: &'static [&'static str] = &["code"];
    type Payload = Code6;
    type Output = Ok_;
    async fn handle(p: Code6, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let account = account_of(&ctx.actor)?;
        let (secret, aktiv, letzter): (Option<String>, bool, Option<i64>) =
            sqlx::query_as("select totp_geheimnis, totp_aktiv, totp_schritt from account where account_id = $1")
                .bind(account.0)
                .fetch_one(ctx.db())
                .await?;
        // Only a factor being set up is confirmed here: once it is on, a code is checked by the
        // sign-in or the step-up (session.confirm_second_factor), which count wrong codes and lock.
        if aktiv {
            return Err(Error::new(Code::Conflict, "the second factor is on already")
                .de("Der zweite Faktor ist schon an.")
                .next("To confirm a code for this session: session.confirm_second_factor.")
                .next_de("Einen Code für diese Sitzung bestätigen: session.confirm_second_factor."));
        }
        // The code is used up as at sign-in: its step is the last used of the new secret.
        let schritt = secret
            .and_then(|g| crate::totp_schritt_ctx(ctx, &g, &p.code))
            .filter(|s| letzter.is_none_or(|l| *s > l));
        let Some(schritt) = schritt else {
            return Err(Error::new(Code::Validation, "the code does not match").de("Der Code stimmt nicht."));
        };
        sqlx::query("update account set totp_aktiv = true, totp_schritt = $2 where account_id = $1 and not totp_aktiv")
            .bind(account.0)
            .bind(schritt)
            .execute(ctx.db())
            .await?;
        // A session that never presented the factor must not pass a marked Command: every other
        // session of the Account ends; signing in again asks for the code. This one showed it.
        andere_sitzungen_beenden(ctx, account).await?;
        sqlx::query("update sitzung set second_factor_at = $2 where id = $1")
            .bind(ctx.session)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        Ok(Ok_ { ok: true })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SecondFactorConfirmed {
    /// Until when marked Commands of this session pass without another code.
    pub valid_until: DateTime<Utc>,
}

/// The step-up of a session (ADR 0036): a current code of the authenticator app, or an unused
/// recovery code, opens the marked Commands of this session for `STEP_UP_VALIDITY`. A wrong code is
/// a refusal, never a sign-out, and counts with the wrong codes at sign-in
/// (`CODE_FAILURES_PER_ACCOUNT` per `CEILING_WINDOW`).
pub struct ConfirmSecondFactor;

impl Command for ConfirmSecondFactor {
    const NAME: &'static str = "session.confirm_second_factor";
    const DESCRIPTION: &'static str = "Confirm a code of your second factor (authenticator app or recovery code) for this session: Commands that need the second factor pass for the next 15 minutes.";
    const SCOPE: Scope = Scope::Account;
    const SECRET: &'static [&'static str] = &["code"];
    type Payload = Code6;
    type Output = SecondFactorConfirmed;
    async fn handle(p: Code6, ctx: &mut Ctx) -> Result<SecondFactorConfirmed, Error> {
        let account = account_of(&ctx.actor)?;
        let session = ctx.session.ok_or_else(|| {
            Error::new(Code::Validation, "this call carries no session").de("Dieser Aufruf hat keine Sitzung.")
        })?;
        // The limit on codes of the sign-in, whatever the source.
        if above_ceiling(ctx, account).await?.1 {
            return Err(codes_gesperrt());
        }
        let (email, totp, aktiv): (String, Option<String>, bool) =
            sqlx::query_as("select email, totp_geheimnis, totp_aktiv from account where account_id = $1")
                .bind(account.0)
                .fetch_one(ctx.db())
                .await?;
        if !aktiv {
            return Err(Error::new(Code::Validation, "the second factor is not on")
                .de("Der zweite Faktor ist nicht eingerichtet.")
                .next("Set up the second factor (account.second_factor.set_up).")
                .next_de("Richte den zweiten Faktor ein."));
        }
        // A code counts once (RFC 6238 section 5.2), as at sign-in.
        let schritt = totp.as_deref().and_then(|s| crate::totp_schritt_ctx(ctx, s, &p.code));
        let frisch =
            match schritt {
                Some(s) => sqlx::query(
                    "update account set totp_schritt = $2 where account_id = $1 and coalesce(totp_schritt, -1) < $2",
                )
                .bind(account.0)
                .bind(s)
                .execute(ctx.db())
                .await?
                .rows_affected()
                    == 1,
                None => false,
            };
        if !(frisch || code_einloesen(ctx, account, &p.code).await?) {
            fehler_merken(ctx, Some(account), &email, true).await;
            return Err(Error::new(Code::Validation, "the code is wrong or used")
                .de("Der Code stimmt nicht oder wurde schon benutzt.")
                .next("Enter the current code of your authenticator app or an unused recovery code.")
                .next_de("Gib den aktuellen Code deiner Authenticator-App oder einen unbenutzten Wiederherstellungscode ein."));
        }
        sqlx::query("update sitzung set second_factor_at = $2 where id = $1")
            .bind(session)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        Ok(SecondFactorConfirmed {
            valid_until: ctx.now + decuma_commands::STEP_UP_VALIDITY,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Geloescht {
    pub tombstone: Uuid,
    pub mandanten: Vec<Uuid>,
}

/// Deletes the Account with every Mandant it owns; a Zugriff to another's Mandant ends as by
/// `access.revoke`. Its own chain goes with it; the tombstone keeps the last hash.
pub struct AccountLoeschen;

impl Command for AccountLoeschen {
    const NAME: &'static str = "account.delete";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str =
        "Delete your Account and every Mandant you own, with their Belege. Needs your password. Cannot be undone.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    const SECRET: &'static [&'static str] = &["password"];
    type Payload = NurPasswort;
    type Output = Geloescht;
    async fn handle(p: NurPasswort, ctx: &mut Ctx) -> Result<Geloescht, Error> {
        let account = account_of(&ctx.actor)?;
        passwort_bestaetigen(ctx, account, &p.passwort).await?;
        let zeilen: Vec<(Uuid, String)> =
            sqlx::query_as("select mandant, art from account_mandant where account_id = $1 order by mandant")
                .bind(account.0)
                .fetch_all(ctx.db())
                .await?;
        // All of them, those of others too, before the first object goes; each is held until the end, so
        // nothing waits after it and no transmission begins.
        for (m, art) in &zeilen {
            ctx.set_target(Target::Mandant(MandantId(*m))).await?;
            if art == "inhaber" {
                crate::mandant::none_transmitting(ctx).await?;
            }
        }
        ctx.set_target(Target::Account(account)).await?;
        let mut mandanten = vec![];
        for (m, art) in zeilen {
            // A Mandant the Account only has a Zugriff to stays; the Zugriff ends.
            if art != "inhaber" {
                crate::team::zugriff_beenden(ctx, MandantId(m), account).await?;
                continue;
            }
            mandanten.push(m);
            let m = MandantId(m);
            if !crate::mandant::export_heute(ctx, m).await? {
                let name = crate::mandant::anzeigename(ctx, m).await?;
                crate::mandant::kein_export(ctx, &name);
            }
            crate::mandant::loeschen(ctx, m, account).await?;
        }
        let tombstone: Uuid = sqlx::query_scalar("select decuma_delete('account', $1, $2, $3)")
            .bind(account.0)
            .bind(serde_json::to_string(&ctx.actor).map_err(internal)?)
            .bind(ctx.now)
            .fetch_one(ctx.db())
            .await?;
        ctx.log = false;
        Ok(Geloescht { tombstone, mandanten })
    }
}
