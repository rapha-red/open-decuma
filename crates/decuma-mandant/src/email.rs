//! Links by e-mail: confirmation of the address and password reset. A link is single-use,
//! expires by the instance clock, and only the SHA-256 of its secret is stored. A request answers
//! the same whether the address exists or not, and is throttled per Account without saying so.
//! Also the installation's settings for both and its legal links.

use std::sync::OnceLock;

use chrono::{DateTime, Duration, Utc};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Scope, Sprache, Target};
use decuma_core::{AccountId, Uuid};
use decuma_ports::{Nachricht, Postausgang};
use serde::{Deserialize, Serialize};

use crate::account::{Ok_, normalise_email, passwort_regel};
use crate::{parse_token, passwort_hash, random_secret, sha256, token};

/// Requests of one kind of link per Account within an hour; more send nothing.
pub const ANFRAGEN_PRO_STUNDE: i64 = 5;

/// Settings of the installation for Accounts, from the environment.
pub struct Einstellungen {
    basis: OnceLock<String>,
    pub bestaetigung_gueltig: Duration,
    pub reset_gueltig: Duration,
    pub links: Links,
    /// The ceiling of persons per Mandant, the Inhaber and open invitations included
    /// (`DECUMA_TEAM_MAX`; unset: none).
    pub personen_max: Option<i64>,
    /// The hosted edition (`DECUMA_EDITION=gehostet`): texts name the operator as "uns".
    pub gehostet: bool,
    /// The legal texts an Account accepts, with their versions; empty: no acceptance asked.
    pub rechtstexte: Vec<crate::rechtstexte::Rechtstext>,
}

/// The legal documents of the installation; unset ones are null and hidden by the app.
#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Links {
    pub agb: Option<String>,
    pub datenschutz: Option<String>,
    pub impressum: Option<String>,
    /// The data processing agreement (`DECUMA_LINK_AVV`).
    pub avv: Option<String>,
}

impl Default for Einstellungen {
    fn default() -> Self {
        Self {
            basis: OnceLock::new(),
            bestaetigung_gueltig: Duration::hours(24),
            reset_gueltig: Duration::hours(1),
            links: Links::default(),
            personen_max: None,
            gehostet: false,
            rechtstexte: vec![],
        }
    }
}

impl Einstellungen {
    /// `DECUMA_PUBLIC_URL` (the address the links in mail point to), `DECUMA_CONFIRMATION_MINUTES`
    /// (default 1440), `DECUMA_RESET_MINUTES` (default 60), `DECUMA_LINK_AGB`,
    /// `DECUMA_LINK_DATENSCHUTZ`, `DECUMA_LINK_IMPRESSUM`, `DECUMA_LINK_AVV`, and the versions of the
    /// texts to accept (`rechtstexte::aus_umgebung`).
    pub fn from_env() -> Result<Self, String> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let minuten = |k: &str, default: i64| -> Result<Duration, String> {
            var(k).map_or(Ok(Duration::minutes(default)), |v| {
                v.parse::<i64>()
                    .ok()
                    .filter(|m| *m > 0)
                    .map(Duration::minutes)
                    .ok_or(format!("{k}: {v:?} is no positive number of minutes"))
            })
        };
        let e = Self {
            basis: OnceLock::new(),
            bestaetigung_gueltig: minuten("DECUMA_CONFIRMATION_MINUTES", 24 * 60)?,
            reset_gueltig: minuten("DECUMA_RESET_MINUTES", 60)?,
            links: Links {
                agb: var("DECUMA_LINK_AGB"),
                datenschutz: var("DECUMA_LINK_DATENSCHUTZ"),
                impressum: var("DECUMA_LINK_IMPRESSUM"),
                avv: var("DECUMA_LINK_AVV"),
            },
            personen_max: var("DECUMA_TEAM_MAX")
                .map(|v| {
                    v.trim()
                        .parse()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or(format!("DECUMA_TEAM_MAX: {v:?} is no positive number"))
                })
                .transpose()?,
            gehostet: match var("DECUMA_EDITION").as_deref() {
                None | Some("selbst") => false,
                Some("gehostet") => true,
                Some(v) => return Err(format!("DECUMA_EDITION: {v:?} is selbst or gehostet")),
            },
            rechtstexte: crate::rechtstexte::aus_umgebung(var)?,
        };
        if let Some(url) = var("DECUMA_PUBLIC_URL") {
            e.basis_setzen(&url);
        }
        Ok(e)
    }
    /// Sets the address of the links once: `DECUMA_PUBLIC_URL`, else the address the instance
    /// listens on (set when it starts).
    pub fn basis_setzen(&self, url: &str) {
        let _ = self.basis.set(url.trim_end_matches('/').to_string());
    }
    pub fn basis(&self) -> &str {
        self.basis.get().map_or("http://127.0.0.1:8080", String::as_str)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Art {
    Bestaetigung,
    Passwort,
}

impl Art {
    fn as_str(self) -> &'static str {
        match self {
            Art::Bestaetigung => "bestaetigung",
            Art::Passwort => "passwort",
        }
    }
    /// The route of the app that redeems the link.
    fn route(self) -> &'static str {
        match self {
            Art::Bestaetigung => "registrieren/bestaetigen",
            Art::Passwort => "anmelden/passwort/neu",
        }
    }
    fn gueltig(self, e: &Einstellungen) -> Duration {
        match self {
            Art::Bestaetigung => e.bestaetigung_gueltig,
            Art::Passwort => e.reset_gueltig,
        }
    }
}

/// The two messages, in German and English.
fn nachricht(art: Art, sprache: Sprache, an: &str, link: &str, bis: DateTime<Utc>) -> Nachricht {
    let (betreff, text) = match (art, sprache) {
        (Art::Bestaetigung, Sprache::De) => (
            "Bestätige deine E-Mail-Adresse".to_string(),
            format!(
                "Hallo,\n\nbestätige deine E-Mail-Adresse für Decuma mit diesem Link:\n\n{link}\n\nDer Link gilt einmal und bis {} Uhr (UTC). Wenn du dich nicht registriert hast, ignoriere diese Nachricht.\n",
                bis.format("%d.%m.%Y, %H:%M")
            ),
        ),
        (Art::Bestaetigung, Sprache::En) => (
            "Confirm your e-mail address".to_string(),
            format!(
                "Hello,\n\nconfirm your e-mail address for Decuma with this link:\n\n{link}\n\nThe link works once and until {} UTC. If you did not register, ignore this message.\n",
                bis.format("%Y-%m-%d %H:%M")
            ),
        ),
        (Art::Passwort, Sprache::De) => (
            "Neues Passwort für Decuma".to_string(),
            format!(
                "Hallo,\n\nmit diesem Link setzt du ein neues Passwort:\n\n{link}\n\nDer Link gilt einmal und bis {} Uhr (UTC). Danach bist du überall abgemeldet. Wenn du kein neues Passwort angefordert hast, ignoriere diese Nachricht; dein Passwort bleibt, wie es ist.\n",
                bis.format("%d.%m.%Y, %H:%M")
            ),
        ),
        (Art::Passwort, Sprache::En) => (
            "New password for Decuma".to_string(),
            format!(
                "Hello,\n\nwith this link you set a new password:\n\n{link}\n\nThe link works once and until {} UTC. Afterwards you are signed out everywhere. If you did not ask for a new password, ignore this message; your password stays as it is.\n",
                bis.format("%Y-%m-%d %H:%M")
            ),
        ),
    };
    Nachricht {
        an: an.to_string(),
        betreff,
        text,
        link: Some(link.to_string()),
        ..Default::default()
    }
}

/// Creates a link for the Account (the transaction acts for it): the link and its expiry, or
/// none when the Account asked for too many within the hour.
pub(crate) async fn link_anlegen(
    ctx: &mut Ctx,
    account: AccountId,
    art: Art,
) -> Result<Option<(String, DateTime<Utc>)>, Error> {
    let einstellungen = ctx.services.get::<Einstellungen>()?;
    let n: i64 = sqlx::query_scalar(
        "select count(*) from email_link where account_id = $1 and art = $2 and angefordert_am > $3",
    )
    .bind(account.0)
    .bind(art.as_str())
    .bind(ctx.now - Duration::hours(1))
    .fetch_one(ctx.db())
    .await?;
    if n >= ANFRAGEN_PRO_STUNDE {
        return Ok(None);
    }
    let id = Uuid::new_v4();
    let secret = random_secret();
    let bis = ctx.now + art.gueltig(&einstellungen);
    sqlx::query(
        "insert into email_link (account_id, id, art, token_hash, angefordert_am, gueltig_bis) values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(account.0)
    .bind(id)
    .bind(art.as_str())
    .bind(sha256(secret.as_bytes()))
    .bind(ctx.now)
    .bind(bis)
    .execute(ctx.db())
    .await?;
    let link = format!(
        "{}/#/{}?token={}",
        einstellungen.basis(),
        art.route(),
        token("dl", account.0, id, &secret)
    );
    Ok(Some((link, bis)))
}

/// Creates a link for the Account and mails it. Throttled quietly; a failed delivery is logged,
/// never answered, so a request reads the same.
pub(crate) async fn senden(
    ctx: &mut Ctx,
    account: AccountId,
    email: &str,
    art: Art,
    sprache: Sprache,
) -> Result<(), Error> {
    let post = ctx.services.get::<Postausgang>()?;
    let Some((link, bis)) = link_anlegen(ctx, account, art).await? else {
        return Ok(());
    };
    if let Err(e) = post.0.senden(&nachricht(art, sprache, email, &link, bis)).await {
        tracing::warn!(error = %e, "mail to an Account not delivered");
    }
    Ok(())
}

fn link_ungueltig() -> Error {
    Error::new(Code::Conflict, "the link is used, expired or unknown")
        .de("Der Link wurde schon benutzt, ist abgelaufen oder unbekannt.")
        .next("Request a new link.")
        .next_de("neuen Link anfordern")
}

/// Uses up a link; returns its Account and sets the transaction to it.
async fn einloesen(ctx: &mut Ctx, token: &str, art: Art) -> Result<AccountId, Error> {
    let (account, id, secret) = parse_token(token.trim(), "dl").ok_or_else(link_ungueltig)?;
    let account = AccountId(account);
    ctx.set_target(Target::Account(account)).await?;
    let n = sqlx::query(
        "update email_link set eingeloest_am = $5
         where id = $1 and art = $2 and token_hash = $3 and eingeloest_am is null and gueltig_bis > $4 and account_id = $6",
    )
    .bind(id)
    .bind(art.as_str())
    .bind(sha256(secret.as_bytes()))
    .bind(ctx.now)
    .bind(ctx.now)
    .bind(account.0)
    .execute(ctx.db())
    .await?
    .rows_affected();
    if n == 1 { Ok(account) } else { Err(link_ungueltig()) }
}

/// The Account of an address and its stored language; sets the transaction to it. None (and no
/// log entry) for an unknown address.
async fn account_zu(ctx: &mut Ctx, email: &str) -> Result<Option<(AccountId, Sprache, bool)>, Error> {
    let id: Option<Uuid> = sqlx::query_scalar("select account_id from login_email where email = $1")
        .bind(normalise_email(email))
        .fetch_optional(ctx.db())
        .await?;
    let Some(id) = id.map(AccountId) else {
        ctx.log = false;
        return Ok(None);
    };
    ctx.set_target(Target::Account(id)).await?;
    let (sprache, bestaetigt): (Option<String>, bool) =
        sqlx::query_as("select sprache, email_bestaetigt_am is not null from account where account_id = $1")
            .bind(id.0)
            .fetch_one(ctx.db())
            .await?;
    let sprache = sprache.as_deref().and_then(Sprache::from_tag).unwrap_or(ctx.sprache);
    Ok(Some((id, sprache, bestaetigt)))
}

/// Mails a reset link to the address if it has an Account (quietly throttled), else nothing. Also
/// what a registration with an address that has an Account does, so it answers as for a new one.
pub(crate) async fn reset_link_senden(ctx: &mut Ctx, email: &str) -> Result<(), Error> {
    if let Some((id, sprache, _)) = account_zu(ctx, email).await? {
        senden(ctx, id, &normalise_email(email), Art::Passwort, sprache).await?;
    }
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EmailPayload")]
#[serde(deny_unknown_fields)]
pub struct EmailPayload {
    pub email: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EmailTokenPayload")]
#[serde(deny_unknown_fields)]
pub struct TokenPayload {
    /// The token from the link.
    pub token: String,
}

pub struct BestaetigungAnfordern;

impl Command for BestaetigungAnfordern {
    const NAME: &'static str = "account.request_email_confirmation";
    const DESCRIPTION: &'static str =
        "Send a new confirmation link to the address. Answers the same whether the address has an Account or not.";
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    type Payload = EmailPayload;
    type Output = Ok_;
    async fn handle(p: EmailPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        if let Some((id, sprache, bestaetigt)) = account_zu(ctx, &p.email).await? {
            if bestaetigt {
                ctx.log = false;
            } else {
                senden(ctx, id, &normalise_email(&p.email), Art::Bestaetigung, sprache).await?;
            }
        }
        Ok(Ok_ { ok: true })
    }
}

pub struct Bestaetigen;

impl Command for Bestaetigen {
    const NAME: &'static str = "account.confirm_email";
    const DESCRIPTION: &'static str = "Confirm the e-mail address with the token of the confirmation link.";
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    const SECRET: &'static [&'static str] = &["token"];
    type Payload = TokenPayload;
    type Output = Ok_;
    async fn handle(p: TokenPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let account = einloesen(ctx, &p.token, Art::Bestaetigung).await?;
        bestaetigt_setzen(ctx, account).await?;
        crate::team::bei_bestaetigung(ctx, account).await?;
        Ok(Ok_ { ok: true })
    }
}

pub(crate) async fn bestaetigt_setzen(ctx: &mut Ctx, account: AccountId) -> Result<(), Error> {
    sqlx::query("update account set email_bestaetigt_am = coalesce(email_bestaetigt_am, $2) where account_id = $1")
        .bind(account.0)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    Ok(())
}

pub struct PasswortVergessen;

impl Command for PasswortVergessen {
    const NAME: &'static str = "account.forgot_password";
    const DESCRIPTION: &'static str =
        "Send a link to set a new password. Answers the same whether the address has an Account or not.";
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    type Payload = EmailPayload;
    type Output = Ok_;
    async fn handle(p: EmailPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        reset_link_senden(ctx, &p.email).await?;
        Ok(Ok_ { ok: true })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZuruecksetzenPayload {
    /// The token from the link.
    pub token: String,
    #[serde(rename = "new_password")]
    pub neues_passwort: String,
}

pub struct PasswortZuruecksetzen;

impl Command for PasswortZuruecksetzen {
    const NAME: &'static str = "account.reset_password";
    const DESCRIPTION: &'static str =
        "Set a new password with the token of the reset link; ends every session of the Account.";
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    const SECRET: &'static [&'static str] = &["token", "new_password"];
    type Payload = ZuruecksetzenPayload;
    type Output = Ok_;
    async fn handle(p: ZuruecksetzenPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let account = einloesen(ctx, &p.token, Art::Passwort).await?;
        passwort_regel(&p.neues_passwort)?;
        sqlx::query("update account set passwort_hash = $2 where account_id = $1")
            .bind(account.0)
            .bind(passwort_hash(&p.neues_passwort)?)
            .execute(ctx.db())
            .await?;
        // The link reached the address, so it is confirmed.
        bestaetigt_setzen(ctx, account).await?;
        crate::account::zugaenge_beenden(ctx, account).await?;
        Ok(Ok_ { ok: true })
    }
}

pub use decuma_commands::chain::Leer;

/// The installation marks an address as confirmed: the seed, and an operator's own job. No
/// REST credential is the installation, so a person cannot use it.
pub struct BestaetigtMarkieren;

impl Command for BestaetigtMarkieren {
    const NAME: &'static str = "account.mark_email_confirmed";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str =
        "Mark the e-mail address of the Account as confirmed. Only the installation itself (seed, operator jobs).";
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = Ok_;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Ok_, Error> {
        if !matches!(ctx.actor, Actor::System { .. }) {
            return Err(Error::new(
                Code::NotAllowed,
                "only the installation itself marks an address as confirmed",
            )
            .de("Nur die Installation selbst kann eine Adresse als bestätigt markieren.")
            .next("Confirm the address with the link (account.request_email_confirmation).")
            .next_de("E-Mail-Adresse bestätigen; Link erneut senden"));
        }
        let account = AccountId(ctx.target.id());
        bestaetigt_setzen(ctx, account).await?;
        // As the link would: an invitation the Account registered through is accepted.
        crate::team::bei_bestaetigung(ctx, account).await?;
        Ok(Ok_ { ok: true })
    }
}
