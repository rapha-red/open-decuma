//! Self-hosting without SMTP (ADR 0036): the registration policy of the installation, the
//! one-time Einrichtungscode that creates an Account while registration is closed, the password
//! reset link the operator makes on the server, and what the installation tells the app about
//! itself (mail delivery, registration, whether any Account exists).

use chrono::{DateTime, Duration, Utc};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Kind, Scope, Target};
use decuma_core::{AccountId, Uuid};
use decuma_ports::{Postausgang, Sammler};
use serde::{Deserialize, Serialize};

use crate::account::normalise_email;
use crate::email::{Art, Einstellungen, Links};
use crate::sha256;

/// Who may register with `account.register`. Invitations (`invitation.register`) and an
/// Einrichtungscode work under both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Registrierung {
    Offen,
    Geschlossen,
}

impl Registrierung {
    /// `DECUMA_REGISTRATION` (`offen` or `geschlossen`), else the default of the build.
    pub fn from_env(default: Self) -> Result<Self, String> {
        match std::env::var("DECUMA_REGISTRATION").unwrap_or_default().trim() {
            "" => Ok(default),
            "offen" => Ok(Self::Offen),
            "geschlossen" => Ok(Self::Geschlossen),
            other => Err(format!("DECUMA_REGISTRATION={other:?}: use offen or geschlossen")),
        }
    }
}

/// Lifetime of an Einrichtungscode.
pub const CODE_GUELTIG: Duration = Duration::minutes(10);
/// Wrong codes within the window that lock the redemption for the rest of it.
pub const FEHLER_SPERRE: i64 = 5;
pub const FEHLER_FENSTER: Duration = Duration::minutes(5);
/// 32 characters without 0, O, 1 and I; 12 of them carry 60 bits.
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

fn neuer_code() -> String {
    // 256 is a multiple of 32, so every character is equally likely.
    Uuid::new_v4().as_bytes()[..12]
        .iter()
        .map(|b| ALPHABET[(*b % 32) as usize] as char)
        .collect()
}

/// A code as typed or pasted: separators and case do not matter.
fn code_norm(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Whether any Account exists on this installation.
pub async fn eingerichtet(ctx: &mut Ctx) -> Result<bool, Error> {
    Ok(sqlx::query_scalar("select exists(select 1 from login_email)")
        .fetch_one(ctx.db())
        .await?)
}

/// How the operator runs a `decuma` subcommand on the server, for the texts that name one: a
/// template with `{}` for the subcommand. The open build's default is its compose setup
/// (https://decuma.de/en/docs/self-hosting); a build that runs otherwise puts its own into the services.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCommand(pub String);

impl Default for ServerCommand {
    fn default() -> Self {
        Self("docker compose exec decuma decuma {}".into())
    }
}

impl ServerCommand {
    /// The command line for `sub` (`setup-link`).
    pub fn line(&self, sub: &str) -> String {
        self.0.replace("{}", sub)
    }
    pub(crate) fn of(ctx: &Ctx) -> Self {
        ctx.services
            .get::<ServerCommand>()
            .map(|s| (*s).clone())
            .unwrap_or_default()
    }
}

fn code_ungueltig(ctx: &Ctx) -> Error {
    let befehl = ServerCommand::of(ctx).line("setup-link");
    Error::new(Code::Conflict, "the Einrichtungscode is wrong, used or expired")
        .de("Der Einrichtungscode stimmt nicht, wurde schon benutzt oder ist abgelaufen.")
        .next(format!("Make a new link on the server: {befehl}"))
        .next_de(format!("Mach auf dem Server einen neuen Link: {befehl}"))
}

async fn gesperrt(ctx: &mut Ctx) -> Result<(), Error> {
    let fehler: i64 = sqlx::query_scalar("select count(*) from einrichtungscode_fehler where at > $1")
        .bind(ctx.now - FEHLER_FENSTER)
        .fetch_one(ctx.db())
        .await?;
    if fehler >= FEHLER_SPERRE {
        return Err(Error::new(Code::NotAllowed, "too many wrong Einrichtungscodes")
            .de("Zu viele falsche Einrichtungscodes.")
            .next("Wait 5 minutes, then open the link again.")
            .next_de("Warte 5 Minuten und öffne den Link dann noch einmal."));
    }
    Ok(())
}

/// Counts a wrong code outside the transaction, which fails.
async fn fehler_merken(ctx: &Ctx) {
    if let Err(e) = sqlx::query("insert into einrichtungscode_fehler (at) values ($1)")
        .bind(ctx.now)
        .execute(&ctx.pool)
        .await
    {
        tracing::warn!(error = %e, "wrong Einrichtungscode not recorded");
    }
}

/// Uses up an Einrichtungscode.
async fn code_einloesen(ctx: &mut Ctx, code: &str) -> Result<(), Error> {
    gesperrt(ctx).await?;
    let n = sqlx::query(
        "update einrichtungscode set eingeloest_am = $2
         where code_hash = $1 and eingeloest_am is null and gueltig_bis > $2",
    )
    .bind(sha256(code_norm(code).as_bytes()))
    .bind(ctx.now)
    .execute(ctx.db())
    .await?
    .rows_affected();
    if n == 1 {
        return Ok(());
    }
    fehler_merken(ctx).await;
    Err(code_ungueltig(ctx))
}

/// Whether mail reaches an address on this installation (SMTP, or the sink of a dev instance).
pub(crate) fn mail_delivered(ctx: &Ctx) -> bool {
    ctx.services.get::<Sammler>().is_ok() || ctx.services.get::<Postausgang>().is_ok_and(|p| p.0.zustellt())
}

/// The registration policy, checked by `account.register` and nothing else. Returns whether
/// the address counts as confirmed (an Einrichtungscode reached the operator, not the address,
/// but the operator vouches for the first Account). Registration through an invitation
/// (`invitation.register`) does not come here, so it works while registration is closed.
pub async fn registrierung_pruefen(ctx: &mut Ctx, einrichtungscode: Option<&str>) -> Result<bool, Error> {
    if let Some(code) = einrichtungscode {
        code_einloesen(ctx, code).await?;
        return Ok(true);
    }
    let r = ctx.services.get::<Registrierung>().map_or(Registrierung::Offen, |r| *r);
    if r == Registrierung::Offen {
        // Opened by the operator and no mail can reach the address: nobody could ever confirm it.
        return Ok(!mail_delivered(ctx));
    }
    Err(if eingerichtet(ctx).await? {
        Error::new(Code::NotAllowed, "registration on this installation is closed")
            .de("Auf dieser Installation ist die Registrierung geschlossen.")
            .next("Ask the Inhaber of a Mandant here for an invitation.")
            .next_de("Bitte den Inhaber eines Mandanten hier um eine Einladung.")
    } else {
        Error::new(
            Code::NotAllowed,
            "this installation has no Account yet; the first one needs an Einrichtungslink",
        )
        .de("Diese Installation hat noch kein Konto; das erste braucht einen Einrichtungslink.")
        .next(format!(
            "Make the link on the server: {}",
            ServerCommand::of(ctx).line("setup-link")
        ))
        .next_de(format!(
            "Mach den Link auf dem Server: {}",
            ServerCommand::of(ctx).line("setup-link")
        ))
    })
}

fn nur_installation(actor: &Actor) -> Result<(), Error> {
    match actor {
        Actor::System { .. } => Ok(()),
        _ => Err(Error::new(
            Code::NotAllowed,
            "only the installation itself, on the server, does this",
        )
        .de("Das macht nur die Installation selbst, auf dem Server.")
        .next("Run the command on the server (see https://decuma.de/en/docs/self-hosting).")
        .next_de("Führ den Befehl auf dem Server aus (siehe https://decuma.de/docs/self-hosting).")),
    }
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct Einmallink {
    /// The link; shown once, never logged.
    pub link: String,
    /// The code inside the link, in groups of four (Einrichtungscode only).
    pub code: Option<String>,
    #[serde(rename = "valid_until")]
    pub gueltig_bis: DateTime<Utc>,
}

/// `decuma setup-link`: a one-time code to create an Account while registration is closed.
pub struct CodeErzeugen;

impl Command for CodeErzeugen {
    const NAME: &'static str = "installation.generate_setup_code";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "Make a one-time Einrichtungscode (10 minutes) and its link. Only the installation itself (decuma setup-link on the server).";
    const SCOPE: Scope = Scope::Account;
    const SECRET: &'static [&'static str] = &["link", "code"];
    type Payload = Leer;
    type Output = Einmallink;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Einmallink, Error> {
        nur_installation(&ctx.actor)?;
        let code = neuer_code();
        let gueltig_bis = ctx.now + CODE_GUELTIG;
        sqlx::query("insert into einrichtungscode (id, code_hash, erstellt_am, gueltig_bis) values ($1, $2, $3, $4)")
            .bind(Uuid::new_v4())
            .bind(sha256(code.as_bytes()))
            .bind(ctx.now)
            .bind(gueltig_bis)
            .execute(ctx.db())
            .await?;
        let basis = ctx.services.get::<Einstellungen>()?.basis().to_string();
        Ok(Einmallink {
            link: format!("{basis}/#/einrichtung?code={code}"),
            code: Some(format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..])),
            gueltig_bis,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CodePayload {
    pub code: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CodeStand {
    /// offen, abgelaufen, benutzt or unbekannt (a mistyped or made-up code; counts as a wrong one).
    #[serde(rename = "state")]
    pub zustand: String,
}

/// What the page behind an Einrichtungslink shows before anything is typed.
pub struct CodeLesen;

impl Command for CodeLesen {
    const NAME: &'static str = "installation.get_setup_code";
    const DESCRIPTION: &'static str = "The state of an Einrichtungscode: offen, abgelaufen, benutzt or unbekannt. An unknown code counts toward the lock after five wrong ones.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    const SECRET: &'static [&'static str] = &["code"];
    type Payload = CodePayload;
    type Output = CodeStand;
    async fn handle(p: CodePayload, ctx: &mut Ctx) -> Result<CodeStand, Error> {
        gesperrt(ctx).await?;
        let row: Option<(DateTime<Utc>, Option<DateTime<Utc>>)> =
            sqlx::query_as("select gueltig_bis, eingeloest_am from einrichtungscode where code_hash = $1")
                .bind(sha256(code_norm(&p.code).as_bytes()))
                .fetch_optional(ctx.db())
                .await?;
        let zustand = match row {
            None => {
                fehler_merken(ctx).await;
                "unbekannt"
            }
            Some((_, Some(_))) => "benutzt",
            Some((bis, None)) if bis <= ctx.now => "abgelaufen",
            Some(_) => "offen",
        };
        Ok(CodeStand {
            zustand: zustand.into(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EinrichtungEmailPayload")]
#[serde(deny_unknown_fields)]
pub struct EmailPayload {
    pub email: String,
}

/// `decuma reset-access`: the password reset link of an Account, for the operator's
/// terminal instead of the mail. The second factor and the recovery codes stay.
pub struct ZugangZuruecksetzen;

impl Command for ZugangZuruecksetzen {
    const NAME: &'static str = "account.reset_access";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "Make a one-time password reset link for an Account, returned instead of mailed. Only the installation itself (decuma reset-access on the server).";
    const SCOPE: Scope = Scope::Account;
    const SECRET: &'static [&'static str] = &["link"];
    type Payload = EmailPayload;
    type Output = Einmallink;
    async fn handle(p: EmailPayload, ctx: &mut Ctx) -> Result<Einmallink, Error> {
        nur_installation(&ctx.actor)?;
        let id: Option<Uuid> = sqlx::query_scalar("select account_id from login_email where email = $1")
            .bind(normalise_email(&p.email))
            .fetch_optional(ctx.db())
            .await?;
        let id = id.map(AccountId).ok_or_else(|| {
            Error::new(Code::NotFound, "no Account with this e-mail address")
                .de("Kein Konto mit dieser E-Mail-Adresse.")
                .next("Check the address the person signs in with.")
                .next_de("Prüf die Adresse, mit der sich die Person anmeldet.")
        })?;
        ctx.set_target(Target::Account(id)).await?;
        let (link, gueltig_bis) = crate::email::link_anlegen(ctx, id, Art::Passwort)
            .await?
            .ok_or_else(|| {
                Error::new(Code::NotAllowed, "too many links for this Account within the hour")
                    .de("Zu viele Links für dieses Konto in der letzten Stunde.")
                    .next("Wait an hour, or use one of the links made before.")
                    .next_de("Warte eine Stunde oder nimm einen der Links von vorhin.")
            })?;
        Ok(Einmallink {
            link,
            code: None,
            gueltig_bis,
        })
    }
}

/// How mail leaves this installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EinrichtungZustellung")]
#[serde(rename_all = "snake_case")]
pub enum Zustellung {
    /// An SMTP server delivers.
    Smtp,
    /// `decuma dev`: mail is collected at /dev/post.
    DevPost,
    /// No SMTP server: links go to the server log; the operator makes them with a server command.
    Protokoll,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Installation {
    #[serde(flatten)]
    pub links: Links,
    #[serde(rename = "dispatch")]
    pub zustellung: Zustellung,
    pub registrierung: Registrierung,
    /// Whether any Account exists; false means the first one needs an Einrichtungslink.
    pub eingerichtet: bool,
    /// The hosted edition (`DECUMA_EDITION=gehostet`): the app shows hosted texts and never the
    /// commands of a self-hosted installation.
    pub gehostet: bool,
    // Internal: ADR 0045
    /// Whether a reading port for Belege is configured: Belege are read on arrival.
    pub lesung: bool,
    /// Whether a provider of the consent port is configured: Bankzugänge can be started
    /// (`bank_connection.*`); without one the app offers only the file import.
    pub bank_connection: bool,
    /// The remote MCP endpoint `/mcp`: aus, an (API-Schlüssel) or oauth (also connected apps).
    pub mcp: crate::Mcp,
    /// Address of an ES module that adds pages to the app (a build with more crates serves it);
    /// null in the open build. See `Erweiterung`.
    pub erweiterung: Option<String>,
    /// Areas of the app this installation does not offer (e.g. `lohn`): the app hides their
    /// screens and navigation. Empty in the open build.
    pub nicht_angeboten: Vec<String>,
    /// The legal texts a person accepts here, with their current versions (empty: none asked).
    pub rechtstexte: Vec<crate::rechtstexte::Rechtstext>,
}

/// A service a build with more crates adds: the address of the ES module the app loads to show the
/// pages of that build (Konto tabs, public pages). The open build has none.
#[derive(Clone, Debug)]
pub struct Erweiterung(pub String);

/// A service a build adds: the areas of the app it does not offer (`Installation::nicht_angeboten`).
#[derive(Clone, Debug, Default)]
pub struct NichtAngeboten(pub Vec<String>);

pub struct InstallationLesen;

impl Command for InstallationLesen {
    const NAME: &'static str = "installation.links";
    const DESCRIPTION: &'static str = "What this installation tells the app: links to terms, privacy notice and legal notice (null where unset), how mail is delivered, whether registration is open, whether any Account exists, whether Belege are read on arrival, whether Bankzugänge can be started.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = Leer;
    type Output = Installation;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Installation, Error> {
        let s = &ctx.services;
        let zustellung = if s.get::<Sammler>().is_ok() {
            Zustellung::DevPost
        } else if s.get::<Postausgang>().is_ok_and(|p| p.0.zustellt()) {
            Zustellung::Smtp
        } else {
            Zustellung::Protokoll
        };
        let gehostet = s.get::<Einstellungen>().is_ok_and(|e| e.gehostet);
        let lesung = s.get::<decuma_ports::Lesung>().is_ok();
        let bank_connection = s.get::<decuma_ports::bank::Consent>().is_ok();
        let mcp = s.get::<crate::Mcp>().map_or(crate::Mcp::Aus, |m| *m);
        let erweiterung = s.get::<Erweiterung>().ok().map(|e| e.0.clone());
        let nicht_angeboten = s.get::<NichtAngeboten>().map(|n| n.0.clone()).unwrap_or_default();
        let rechtstexte = s
            .get::<Einstellungen>()
            .map(|e| e.rechtstexte.clone())
            .unwrap_or_default();
        Ok(Installation {
            links: s.get::<Einstellungen>().map(|e| e.links.clone()).unwrap_or_default(),
            zustellung,
            registrierung: s.get::<Registrierung>().map_or(Registrierung::Offen, |r| *r),
            eingerichtet: eingerichtet(ctx).await?,
            gehostet,
            lesung,
            bank_connection,
            mcp,
            erweiterung,
            nicht_angeboten,
            rechtstexte,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn code_has_twelve_characters_of_the_alphabet_without_confusables() {
        let c = super::neuer_code();
        assert_eq!(c.len(), 12);
        assert!(c.chars().all(|x| super::ALPHABET.contains(&(x as u8))));
        assert!(!c.contains(['0', 'O', '1', 'I']));
        assert_eq!(super::code_norm("ab2c-d3ef 4ghj"), "AB2CD3EF4GHJ");
    }
}
