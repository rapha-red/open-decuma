//! The legal texts an Account accepts (terms, privacy notice and, for a business, the data
//! processing agreement): links and versions are configuration, never content of this repository.
//! Each acceptance is recorded per Account with the version and the time. Off when no version is
//! configured (the default of a self-hosted installation).

use chrono::{DateTime, Utc};
use decuma_commands::{Code, Command, Ctx, Error, Scope};
use decuma_core::{AccountId, Uuid};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;

use crate::account::account_of;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RechtstexteArt")]
#[serde(rename_all = "snake_case")]
pub enum Art {
    /// Allgemeine Geschäftsbedingungen (terms of use).
    Agb,
    /// Datenschutzerklärung (privacy notice).
    Datenschutz,
    /// Vertrag zur Auftragsverarbeitung (Art. 28 DSGVO): for an Inhaber of a business Mandant.
    Avv,
}

impl Art {
    pub fn as_str(self) -> &'static str {
        match self {
            Art::Agb => "agb",
            Art::Datenschutz => "datenschutz",
            Art::Avv => "avv",
        }
    }
    fn parse(s: &str) -> Option<Art> {
        [Art::Agb, Art::Datenschutz, Art::Avv]
            .into_iter()
            .find(|a| a.as_str() == s)
    }
}

/// A text to accept as the installation configures it.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Rechtstext {
    #[serde(rename = "kind")]
    pub art: Art,
    pub version: String,
    pub link: String,
}

/// The texts from the environment: `DECUMA_AGB_VERSION`, `DECUMA_DATENSCHUTZ_VERSION`,
/// `DECUMA_AVV_VERSION`, each with its link (`DECUMA_LINK_AGB`, `DECUMA_LINK_DATENSCHUTZ`,
/// `DECUMA_LINK_AVV`). A version without its link is a configuration error.
pub fn aus_umgebung(var: impl Fn(&str) -> Option<String>) -> Result<Vec<Rechtstext>, String> {
    let mut out = vec![];
    for (art, v, l) in [
        (Art::Agb, "DECUMA_AGB_VERSION", "DECUMA_LINK_AGB"),
        (
            Art::Datenschutz,
            "DECUMA_DATENSCHUTZ_VERSION",
            "DECUMA_LINK_DATENSCHUTZ",
        ),
        (Art::Avv, "DECUMA_AVV_VERSION", "DECUMA_LINK_AVV"),
    ] {
        if let Some(version) = var(v) {
            let link = var(l).ok_or(format!("{v} is set but {l} is not"))?;
            out.push(Rechtstext {
                art,
                version: version.trim().into(),
                link,
            });
        }
    }
    Ok(out)
}

/// The versions the Account has accepted, newest per text.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Annahme {
    #[serde(rename = "kind")]
    pub art: Art,
    pub version: String,
    #[serde(rename = "accepted_at")]
    pub angenommen_am: DateTime<Utc>,
}

/// Every acceptance of the Account, newest first; under the Account's setting, then the setting
/// the transaction had is restored.
async fn alle(db: &mut PgConnection, account: AccountId) -> Result<Vec<Annahme>, Error> {
    let vorher: Option<String> = sqlx::query_scalar("select current_setting('decuma.account_id', true)")
        .fetch_one(&mut *db)
        .await?;
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(account.to_string())
        .execute(&mut *db)
        .await?;
    let rows: Vec<(String, String, DateTime<Utc>)> = sqlx::query_as(
        "select art, version, angenommen_am from rechtstext_annahme where account_id = $1 order by angenommen_am desc",
    )
    .bind(account.0)
    .fetch_all(&mut *db)
    .await?;
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(vorher.unwrap_or_default())
        .execute(&mut *db)
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(a, version, angenommen_am)| {
            Some(Annahme {
                art: Art::parse(&a)?,
                version,
                angenommen_am,
            })
        })
        .collect())
}

/// The versions the Account has accepted, newest per text.
pub async fn angenommen(db: &mut PgConnection, account: AccountId) -> Result<Vec<Annahme>, Error> {
    let mut out: Vec<Annahme> = vec![];
    for a in alle(db, account).await? {
        if !out.iter().any(|o| o.art == a.art) {
            out.push(a);
        }
    }
    Ok(out)
}

/// The configured texts whose current version the Account has not accepted. The AV-Vertrag only
/// with `geschaeftlich`: the Account is Inhaber of a business Mandant.
pub async fn offen(
    db: &mut PgConnection,
    texte: &[Rechtstext],
    account: AccountId,
    geschaeftlich: bool,
) -> Result<Vec<Rechtstext>, Error> {
    if texte.is_empty() {
        return Ok(vec![]);
    }
    let da = alle(db, account).await?;
    Ok(texte
        .iter()
        .filter(|t| geschaeftlich || t.art != Art::Avv)
        .filter(|t| !da.iter().any(|a| a.art == t.art && a.version == t.version))
        .cloned()
        .collect())
}

/// Whether the Mandant the transaction is set to is a business: not a natürliche Person, or one
/// with a Betrieb.
pub async fn geschaeftlich(db: &mut PgConnection, mandant: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select mandantenart <> 'natuerliche_person' or exists (select 1 from betrieb where mandant_id = $1)
         from mandant where mandant_id = $1",
    )
    .bind(mandant)
    .fetch_optional(&mut *db)
    .await?
    .unwrap_or(false))
}

/// Whether the Account is Inhaber of a business Mandant; the Mandant setting is restored.
pub async fn inhaber_geschaeftlich(db: &mut PgConnection, account: AccountId) -> Result<bool, Error> {
    let ids: Vec<Uuid> =
        sqlx::query_scalar("select mandant from account_mandant where account_id = $1 and art = 'inhaber'")
            .bind(account.0)
            .fetch_all(&mut *db)
            .await?;
    let vorher: Option<String> = sqlx::query_scalar("select current_setting('decuma.mandant_id', true)")
        .fetch_one(&mut *db)
        .await?;
    let mut ja = false;
    for id in ids {
        sqlx::query("select set_config('decuma.mandant_id', $1, true)")
            .bind(id.to_string())
            .execute(&mut *db)
            .await?;
        if geschaeftlich(db, id).await? {
            ja = true;
            break;
        }
    }
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(vorher.unwrap_or_default())
        .execute(&mut *db)
        .await?;
    Ok(ja)
}

/// Records the acceptance of these texts now; the transaction must have the Account's setting.
pub(crate) async fn speichern(ctx: &mut Ctx, account: AccountId, texte: &[Rechtstext]) -> Result<(), Error> {
    for t in texte {
        sqlx::query(
            "insert into rechtstext_annahme (account_id, art, version, angenommen_am) values ($1, $2, $3, $4)
             on conflict do nothing",
        )
        .bind(account.0)
        .bind(t.art.as_str())
        .bind(&t.version)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    Ok(())
}

fn konfiguriert(ctx: &Ctx) -> Vec<Rechtstext> {
    ctx.services
        .get::<crate::Einstellungen>()
        .map(|e| e.rechtstexte.clone())
        .unwrap_or_default()
}

/// At registration: the terms and the privacy notice, when configured, must be accepted; they are
/// recorded with the new Account. The AV-Vertrag follows with the first business Mandant.
pub(crate) async fn bei_registrierung(ctx: &mut Ctx, account: AccountId, angenommen: bool) -> Result<(), Error> {
    let texte = check_acceptance(ctx, angenommen)?;
    if texte.is_empty() {
        return Ok(());
    }
    speichern(ctx, account, &texte).await
}

/// The refusal of `bei_registrierung` without storing anything, for a registration that creates no
/// Account (its address has one) but must answer alike; the texts to record otherwise.
pub(crate) fn check_acceptance(ctx: &Ctx, angenommen: bool) -> Result<Vec<Rechtstext>, Error> {
    let texte: Vec<Rechtstext> = konfiguriert(ctx).into_iter().filter(|t| t.art != Art::Avv).collect();
    if !texte.is_empty() && !angenommen {
        return Err(Error::new(
            Code::Validation,
            "accept the terms and confirm the privacy notice: rechtstexte_angenommen",
        )
        .de("Bitte akzeptiere die Nutzungsbedingungen und bestätige die Datenschutzerklärung.")
        .next("Read the texts (installation.links) and register again with rechtstexte_angenommen: true.")
        .next_de("Lies die Texte und setze das Häkchen."));
    }
    Ok(texte)
}

/// The refusal while a text is open: everything but reading, exporting and deleting waits.
pub fn offen_fehler(texte: &[Rechtstext]) -> Error {
    let namen: Vec<&str> = texte.iter().map(|t| t.art.as_str()).collect();
    Error::new(
        Code::NotAllowed,
        format!("accept the current version of the legal texts first: {}", namen.join(", ")),
    )
    .de("Bitte bestätige zuerst die aktuelle Fassung der Nutzungsbedingungen, der Datenschutzerklärung oder des AV-Vertrags.")
    .next("Read account.get (rechtstexte_offen) and accept with account.accept_legal_texts.")
    .next_de("Lies die Texte und nimm sie an; danach geht es weiter.")
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RechtstexteGelesen")]
#[serde(deny_unknown_fields)]
pub struct Gelesen {
    #[serde(rename = "kind")]
    pub art: Art,
    /// The version the person read (from `account.get` `rechtstexte_offen`).
    pub version: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RechtstexteAnnehmenPayload")]
#[serde(deny_unknown_fields)]
pub struct AnnehmenPayload {
    #[serde(rename = "texts")]
    pub texte: Vec<Gelesen>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "RechtstexteAngenommen")]
pub struct Angenommen {
    pub rechtstexte: Vec<Annahme>,
}

/// Accepts the current versions the person read; a version that is no longer current is refused.
pub struct Annehmen;

impl Command for Annehmen {
    const NAME: &'static str = "account.accept_legal_texts";
    const DESCRIPTION: &'static str = "Accept the current version of the installation's legal texts (terms, privacy notice, data processing agreement), recorded with version and time.";
    const SCOPE: Scope = Scope::Account;
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = AnnehmenPayload;
    type Output = Angenommen;
    async fn handle(p: AnnehmenPayload, ctx: &mut Ctx) -> Result<Angenommen, Error> {
        let account = account_of(&ctx.actor)?;
        let konfig = konfiguriert(ctx);
        let mut texte = vec![];
        for g in &p.texte {
            let Some(t) = konfig.iter().find(|t| t.art == g.art) else {
                return Err(Error::new(
                    Code::Validation,
                    format!("this installation has no {} to accept", g.art.as_str()),
                )
                .de("Diesen Text gibt es hier nicht."));
            };
            if t.version != g.version.trim() {
                return Err(Error::new(
                    Code::Conflict,
                    format!("{} is now at version {}", g.art.as_str(), t.version),
                )
                .de("Inzwischen gibt es eine neuere Fassung.")
                .next("Read account.get again and accept the current version.")
                .next_de("Lade die Seite neu und lies die aktuelle Fassung."));
            }
            texte.push(t.clone());
        }
        speichern(ctx, account, &texte).await?;
        Ok(Angenommen {
            rechtstexte: angenommen(ctx.db(), account).await?,
        })
    }
}
