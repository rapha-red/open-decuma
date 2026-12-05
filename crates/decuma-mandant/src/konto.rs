//! What belongs to the person: reading and changing name and language, the recovery codes and
//! switching off of the second factor, and signing out everywhere.

use decuma_commands::{Code, Command, Ctx, Error, Kind, Scope, Sprache};
use decuma_core::AccountId;
use serde::{Deserialize, Serialize};

use crate::account::{Leer, NurPasswort, Ok_, account_of, passwort_bestaetigen};
use crate::{random_secret, sha256};

/// Recovery codes per set.
pub const CODES: usize = 8;

#[derive(Serialize, schemars::JsonSchema)]
pub struct AccountInfo {
    pub account_id: AccountId,
    pub email: String,
    #[serde(rename = "display_name")]
    pub anzeigename: Option<String>,
    /// de or en; null: not chosen, the browser decides.
    #[serde(rename = "language")]
    pub sprache: Option<Sprache>,
    /// What Decuma is used for (unternehmen, haushalt, mehrere); null: not answered, the app speaks
    /// of "dein Unternehmen". It decides the wording only, never what exists.
    #[serde(rename = "usage")]
    pub nutzung: Option<Nutzung>,
    pub email_bestaetigt: bool,
    pub zweiter_faktor_aktiv: bool,
    /// The legal texts accepted, newest version of each, with the time.
    pub rechtstexte: Vec<crate::rechtstexte::Annahme>,
    /// The texts whose current version waits for acceptance (`account.accept_legal_texts`);
    /// until then Commands on a Mandant are refused.
    pub rechtstexte_offen: Vec<crate::rechtstexte::Rechtstext>,
}

async fn lesen(ctx: &mut Ctx) -> Result<AccountInfo, Error> {
    let account = account_of(&ctx.actor)?;
    let (email, anzeigename, sprache, nutzung, email_bestaetigt, zweiter_faktor_aktiv): (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
        bool,
    ) = sqlx::query_as(
        "select email, anzeigename, sprache, nutzung, email_bestaetigt_am is not null, totp_aktiv from account where account_id = $1",
    )
    .bind(account.0)
    .fetch_one(ctx.db())
    .await?;
    let texte = ctx
        .services
        .get::<crate::Einstellungen>()
        .map(|e| e.rechtstexte.clone())
        .unwrap_or_default();
    let geschaeftlich = !texte.is_empty() && crate::rechtstexte::inhaber_geschaeftlich(ctx.db(), account).await?;
    let rechtstexte_offen = crate::rechtstexte::offen(ctx.db(), &texte, account, geschaeftlich).await?;
    Ok(AccountInfo {
        rechtstexte: crate::rechtstexte::angenommen(ctx.db(), account).await?,
        rechtstexte_offen,
        account_id: account,
        email,
        anzeigename,
        sprache: sprache.as_deref().and_then(Sprache::from_tag),
        nutzung: nutzung.as_deref().and_then(Nutzung::from_tag),
        email_bestaetigt,
        zweiter_faktor_aktiv,
    })
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "account.get";
    const DESCRIPTION: &'static str =
        "Read your Account: e-mail, name, language, whether the address is confirmed and the second factor on.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = AccountInfo;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<AccountInfo, Error> {
        lesen(ctx).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatenPayload {
    #[serde(default)]
    #[serde(rename = "display_name")]
    pub anzeigename: Option<String>,
    /// de or en.
    #[serde(default)]
    #[serde(rename = "language")]
    pub sprache: Option<Sprache>,
}

pub struct DatenSetzen;

impl Command for DatenSetzen {
    const NAME: &'static str = "account.set_data";
    const DESCRIPTION: &'static str = "Set your name or your language; fields left out stay.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = DatenPayload;
    type Output = AccountInfo;
    async fn handle(p: DatenPayload, ctx: &mut Ctx) -> Result<AccountInfo, Error> {
        let account = account_of(&ctx.actor)?;
        sqlx::query(
            "update account set anzeigename = coalesce($2, anzeigename), sprache = coalesce($3, sprache) where account_id = $1",
        )
        .bind(account.0)
        .bind(&p.anzeigename)
        .bind(p.sprache.map(Sprache::as_str))
        .execute(ctx.db())
        .await?;
        lesen(ctx).await
    }
}

/// What the person uses Decuma for; chosen once in the onboarding, changeable in Konto > Du.
#[derive(Serialize, Deserialize, schemars::JsonSchema, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Nutzung {
    Unternehmen,
    Haushalt,
    Mehrere,
}

impl Nutzung {
    fn from_tag(t: &str) -> Option<Self> {
        [Nutzung::Unternehmen, Nutzung::Haushalt, Nutzung::Mehrere]
            .into_iter()
            .find(|n| n.as_str() == t)
    }

    fn as_str(self) -> &'static str {
        match self {
            Nutzung::Unternehmen => "unternehmen",
            Nutzung::Haushalt => "haushalt",
            Nutzung::Mehrere => "mehrere",
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NutzungPayload {
    #[serde(rename = "usage")]
    pub nutzung: Nutzung,
}

pub struct NutzungSetzen;

impl Command for NutzungSetzen {
    const NAME: &'static str = "account.set_usage";
    const DESCRIPTION: &'static str = "Say what you use Decuma for (unternehmen, haushalt, mehrere). It only decides how the app addresses you: \"your business\", \"your household\" or \"client\" (Mandant) for several.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = NutzungPayload;
    type Output = AccountInfo;
    async fn handle(p: NutzungPayload, ctx: &mut Ctx) -> Result<AccountInfo, Error> {
        let account = account_of(&ctx.actor)?;
        sqlx::query("update account set nutzung = $2 where account_id = $1")
            .bind(account.0)
            .bind(p.nutzung.as_str())
            .execute(ctx.db())
            .await?;
        lesen(ctx).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Codes {
    /// Shown once; each works once in place of the code of the second factor.
    pub codes: Vec<String>,
}

pub struct CodesErzeugen;

impl Command for CodesErzeugen {
    const NAME: &'static str = "account.generate_recovery_codes";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str =
        "Create 8 recovery codes for the second factor; the earlier codes stop working. Needs your password.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    const SECRET: &'static [&'static str] = &["password", "codes"];
    type Payload = NurPasswort;
    type Output = Codes;
    async fn handle(p: NurPasswort, ctx: &mut Ctx) -> Result<Codes, Error> {
        let account = account_of(&ctx.actor)?;
        passwort_bestaetigen(ctx, account, &p.passwort).await?;
        let aktiv: bool = sqlx::query_scalar("select totp_aktiv from account where account_id = $1")
            .bind(account.0)
            .fetch_one(ctx.db())
            .await?;
        if !aktiv {
            return Err(Error::new(Code::Conflict, "the second factor is off")
                .de("Der zweite Faktor ist aus.")
                .next("Switch the second factor on first (account.second_factor.set_up).")
                .next_de("Schalte zuerst den zweiten Faktor ein."));
        }
        sqlx::query("delete from wiederherstellungscode where account_id = $1")
            .bind(account.0)
            .execute(ctx.db())
            .await?;
        let mut codes = Vec::with_capacity(CODES);
        for _ in 0..CODES {
            // 40 random bits, as two groups of five; failed sign-ins are throttled.
            let s = random_secret();
            let code = format!("{}-{}", &s[..5], &s[5..10]);
            sqlx::query("insert into wiederherstellungscode (account_id, code_hash, erzeugt_am) values ($1, $2, $3)")
                .bind(account.0)
                .bind(sha256(crate::account::code_norm(&code).as_bytes()))
                .bind(ctx.now)
                .execute(ctx.db())
                .await?;
            codes.push(code);
        }
        Ok(Codes { codes })
    }
}

pub struct FaktorAusschalten;

impl Command for FaktorAusschalten {
    const NAME: &'static str = "account.second_factor.disable";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str =
        "Switch the second factor off and remove the recovery codes; your other sessions end. Needs your password.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    const SECRET: &'static [&'static str] = &["password"];
    type Payload = NurPasswort;
    type Output = Ok_;
    async fn handle(p: NurPasswort, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let account = account_of(&ctx.actor)?;
        passwort_bestaetigen(ctx, account, &p.passwort).await?;
        sqlx::query("update account set totp_aktiv = false, totp_geheimnis = null where account_id = $1")
            .bind(account.0)
            .execute(ctx.db())
            .await?;
        sqlx::query("delete from wiederherstellungscode where account_id = $1")
            .bind(account.0)
            .execute(ctx.db())
            .await?;
        // Whoever signed in with the factor elsewhere keeps no session; this one stays.
        crate::account::andere_sitzungen_beenden(ctx, account).await?;
        Ok(Ok_ { ok: true })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AlleBeendet {
    /// Sessions ended, this one included.
    #[serde(rename = "ended")]
    pub beendet: u64,
}

pub struct AlleBeenden;

impl Command for AlleBeenden {
    const NAME: &'static str = "session.end_all";
    const DESCRIPTION: &'static str = "Sign out everywhere: end every session of your Account, this one included.";
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = AlleBeendet;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<AlleBeendet, Error> {
        account_of(&ctx.actor)?;
        let beendet = sqlx::query("update sitzung set beendet_am = $1 where beendet_am is null")
            .bind(ctx.now)
            .execute(ctx.db())
            .await?
            .rows_affected();
        Ok(AlleBeendet { beendet })
    }
}
