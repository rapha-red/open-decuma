//! API-Schlüssel: credentials for programs, bound to one Mandant and a set of Freigabeklassen.
//! The secret is shown once and stored as a hash.

use chrono::{DateTime, Utc};
use decuma_commands::liste::{Liste as Liste_, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};

use crate::{random_secret, sha256, token};

pub(crate) fn klasse_str(k: Freigabeklasse) -> &'static str {
    match k {
        Freigabeklasse::LedgerWrite => "ledger_write",
        Freigabeklasse::Filing => "filing",
        Freigabeklasse::Money => "money",
        Freigabeklasse::ExternalCommunication => "external_communication",
        Freigabeklasse::Sammelkorrektur => "bulk_correction",
        Freigabeklasse::Einreichung => "submission",
        Freigabeklasse::Administration => "administration",
        Freigabeklasse::Decision => "decision",
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SchluesselAnlegenPayload")]
#[serde(deny_unknown_fields)]
pub struct AnlegenPayload {
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// What the key may do on its own; queries of the Mandant are always allowed.
    #[serde(rename = "approval_classes")]
    pub freigabeklassen: Vec<Freigabeklasse>,
    #[serde(default)]
    #[serde(rename = "valid_until")]
    pub gueltig_bis: Option<DateTime<Utc>>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Neu {
    pub id: Uuid,
    /// The secret, shown once. Give it as bearer token or in DECUMA_API_KEY.
    pub token: String,
}

/// A human issues keys: the Inhaber, or a team member with Verwalten within the capabilities; a
/// key cannot issue another.
pub struct Anlegen;

fn nur_menschen(ctx: &Ctx) -> Result<Uuid, Error> {
    match &ctx.actor {
        Actor::Human { account_id } => Ok(account_id.0),
        _ => Err(Error::new(Code::NotAllowed, "only a person manages API-Schlüssel")
            .de("API-Schlüssel verwaltet nur ein Mensch.")
            .next("Sign in as a person of the Mandant.")
            .next_de("Melde dich als Mensch an.")),
    }
}

/// The rights of a team member (None for the Inhaber).
async fn mitglied_rechte(ctx: &mut Ctx, account: Uuid) -> Result<Option<crate::richtlinie::Rechte>, Error> {
    let inhaber: Option<Uuid> = sqlx::query_scalar("select inhaber_account_id from mandant")
        .fetch_one(ctx.db())
        .await?;
    if inhaber == Some(account) {
        return Ok(None);
    }
    Ok(Some(
        crate::richtlinie::zugriff_rechte(ctx.db(), account)
            .await?
            .unwrap_or_default(),
    ))
}

impl Command for Anlegen {
    const NAME: &'static str = "api_key.create";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str =
        "Create an API-Schlüssel for this Mandant with a set of Freigabeklassen; the secret is shown once.";
    const FUER_TEAM: bool = true;
    const SECRET: &'static [&'static str] = &["token"];
    type Payload = AnlegenPayload;
    type Output = Neu;
    async fn handle(p: AnlegenPayload, ctx: &mut Ctx) -> Result<Neu, Error> {
        let (id, secret) = anlegen(&p, None, ctx).await?;
        Ok(Neu {
            id,
            token: token("dk", ctx.target.id(), id, &secret),
        })
    }
}

/// Creates a key for the person who calls, within their capabilities; `app` is the client_id of
/// an app connected over OAuth. Returns the id and the secret.
pub async fn anlegen(p: &AnlegenPayload, app: Option<&str>, ctx: &mut Ctx) -> Result<(Uuid, String), Error> {
    let account = nur_menschen(ctx)?;
    if let Some(r) = mitglied_rechte(ctx, account).await? {
        // Keys are administration: a team member needs Verwalten (existing keys stay).
        if !r.hat("verwalten") {
            return Err(Error::new(
                Code::NotAllowed,
                "creating an API-Schlüssel needs the capability verwalten",
            )
            .de("Einen API-Schlüssel anzulegen braucht das Recht „Verwalten“.")
            .next("Ask the Inhaber for the capability Verwalten.")
            .next_de("Bitte den Inhaber um das Recht „Verwalten“."));
        }
        for k in &p.freigabeklassen {
            let ok = match k {
                Freigabeklasse::LedgerWrite | Freigabeklasse::Money => r.hat("bearbeiten"),
                Freigabeklasse::ExternalCommunication | Freigabeklasse::Sammelkorrektur => r.hat("bearbeiten"),
                // The Freigabe and deciding for the person are the Inhaber's to grant (D-414).
                Freigabeklasse::Filing | Freigabeklasse::Decision => false,
                Freigabeklasse::Einreichung => r.hat("freigabe"),
                Freigabeklasse::Administration => true,
            };
            if !ok {
                return Err(Error::new(
                    Code::NotAllowed,
                    format!("\"{}\" lies outside your capabilities", k.bezeichnung(Sprache::En)),
                )
                .de(format!(
                    "„{}“ liegt außerhalb deiner Rechte.",
                    k.bezeichnung(Sprache::De)
                ))
                .next("Ask the Inhaber for the capability.")
                .next_de("Bitte den Inhaber um das Recht."));
            }
        }
    }
    let id = Uuid::new_v4();
    let secret = random_secret();
    let mandant = ctx.target.id();
    let klassen: Vec<&str> = p.freigabeklassen.iter().map(|k| klasse_str(*k)).collect();
    sqlx::query(
        "insert into api_schluessel (mandant_id, id, bezeichnung, token_hash, freigabeklassen, gueltig_bis, erstellt_am, erstellt_von, oauth_client_id)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(mandant)
    .bind(id)
    .bind(&p.bezeichnung)
    .bind(sha256(secret.as_bytes()))
    .bind(&klassen)
    .bind(p.gueltig_bis)
    .bind(ctx.now)
    .bind(account)
    .bind(app)
    .execute(ctx.db())
    .await?;
    Ok((id, secret))
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct Info {
    pub id: Uuid,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "approval_classes")]
    pub freigabeklassen: Vec<String>,
    #[serde(rename = "valid_until")]
    pub gueltig_bis: Option<DateTime<Utc>>,
    pub widerrufen_am: Option<DateTime<Utc>>,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    /// aktiv, widerrufen or abgelaufen.
    pub status: String,
    /// The app connected over OAuth (its client_id); none for a key created by hand.
    pub app: Option<String>,
}

const SPALTEN: Spalten = Spalten {
    text: &["name"],
    datum: Some("created_at"),
    kategorien: &["status"],
    sortierbar: &["name", "created_at", "valid_until"],
    csv: None,
};

type Row = (
    Uuid,
    String,
    Vec<String>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    DateTime<Utc>,
    Option<String>,
);

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "api_key.list";
    const DESCRIPTION: &'static str =
        "List the API-Schlüssel of this Mandant (without secrets): filter, sort, page; no CSV export.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&SPALTEN);
    type Payload = Listenabfrage;
    type Output = Liste_<Info>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste_<Info>, Error> {
        // A team member (or their key) sees only their own keys; the Inhaber sees every key.
        let person = match ctx.actor.clone() {
            Actor::Human { account_id } => Some(account_id.0),
            Actor::ApiSchluessel { id } => {
                sqlx::query_scalar::<_, Option<Uuid>>("select erstellt_von from api_schluessel where id = $1")
                    .bind(id)
                    .fetch_optional(ctx.db())
                    .await?
                    .flatten()
            }
            _ => None,
        };
        let nur_von = match person {
            Some(a) if mitglied_rechte(ctx, a).await?.is_some() => Some(a),
            _ => None,
        };
        let rows: Vec<Row> = sqlx::query_as(
            "select id, bezeichnung, freigabeklassen, gueltig_bis, widerrufen_am, erstellt_am, oauth_client_id from api_schluessel
             where $1::uuid is null or erstellt_von = $1 order by erstellt_am",
        )
        .bind(nur_von)
        .fetch_all(ctx.db())
        .await?;
        let now = ctx.now;
        let rows = rows
            .into_iter()
            .map(
                |(id, bezeichnung, freigabeklassen, gueltig_bis, widerrufen_am, erstellt_am, app)| Info {
                    app,
                    status: if widerrufen_am.is_some() {
                        "widerrufen"
                    } else if gueltig_bis.is_some_and(|b| b <= now) {
                        "abgelaufen"
                    } else {
                        "aktiv"
                    }
                    .into(),
                    id,
                    bezeichnung,
                    freigabeklassen,
                    gueltig_bis,
                    widerrufen_am,
                    erstellt_am,
                },
            )
            .collect();
        q.anwenden(rows, &SPALTEN)
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "SchluesselIdPayload")]
#[serde(deny_unknown_fields)]
pub struct IdPayload {
    pub id: Uuid,
}

pub struct Widerrufen;

impl Command for Widerrufen {
    const NAME: &'static str = "api_key.revoke";
    const DESCRIPTION: &'static str =
        "Revoke an API-Schlüssel; it is refused from now on (a team member: only their own).";
    const FUER_TEAM: bool = true;
    type Payload = IdPayload;
    type Output = IdPayload;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<IdPayload, Error> {
        let account = nur_menschen(ctx)?;
        let nur_eigene = mitglied_rechte(ctx, account).await?.is_some();
        let n = sqlx::query(
            "update api_schluessel set widerrufen_am = $2 where id = $1 and widerrufen_am is null
             and (not $3 or erstellt_von = $4)",
        )
        .bind(p.id)
        .bind(ctx.now)
        .bind(nur_eigene)
        .bind(account)
        .execute(ctx.db())
        .await?
        .rows_affected();
        if n == 0 {
            return Err(Error::new(Code::NotFound, "no active API-Schlüssel with this id")
                .de("Einen aktiven API-Schlüssel mit dieser Kennung gibt es nicht."));
        }
        Ok(p)
    }
}
