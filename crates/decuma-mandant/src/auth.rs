//! Authentication of REST calls: a session token (`ds.<account>.<session>.<secret>`) or an
//! API-Schlüssel (`dk.<mandant>.<key>.<secret>`) as bearer token, or the session cookie of the
//! web app, which counts only on a request with `X-Decuma-Client: web`.

use std::sync::Arc;

use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use decuma_api::{Authenticate, Caller, MANDANT_HEADER, is_web, session_cookie};
use decuma_commands::{Actor, BoxFuture, Code, Error, Scope, Sprache, Target};
use decuma_core::{AccountId, Clock, MandantId, Uuid};
use sqlx::PgPool;

use crate::{parse_token, sha256};

/// The remote MCP endpoint `/mcp` (`DECUMA_MCP`): `aus` (default), `an` (with an API-Schlüssel),
/// `oauth` (also apps a person connects over OAuth, with this installation as authorization server).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mcp {
    #[default]
    Aus,
    An,
    Oauth,
}

impl Mcp {
    pub fn from_env() -> Result<Self, String> {
        match std::env::var("DECUMA_MCP").unwrap_or_default().trim() {
            "" | "aus" => Ok(Mcp::Aus),
            "an" => Ok(Mcp::An),
            "oauth" => Ok(Mcp::Oauth),
            v => Err(format!("DECUMA_MCP: {v:?} is aus, an or oauth")),
        }
    }
}

pub struct Zugang {
    pub pool: PgPool,
    pub clock: Arc<dyn Clock>,
}

fn session_refused() -> Error {
    Error::new(Code::NotAuthenticated, "the session is unknown, expired or ended")
        .de("Die Sitzung ist unbekannt, abgelaufen oder beendet.")
        .next("Sign in again.")
        .next_de("Melde dich neu an.")
}

fn key_refused() -> Error {
    Error::new(
        Code::NotAuthenticated,
        "the API-Schlüssel is unknown, expired or revoked",
    )
    .de("Der API-Schlüssel ist unbekannt, abgelaufen oder widerrufen.")
    .next("Create a new key (api_key.create) and use it.")
    .next_de("neuen Schlüssel erstellen")
}

/// The caller's address as the server's limiter layer resolved it (`ratenbegrenzung::adresse`:
/// the peer, or the last hop a trusted proxy added); behind it the header holds only that.
fn address(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .map(|v| v.trim().to_string())
}

/// A key `k` is valid at `$3`: not revoked, not expired, and its creator still has their Zugriff
/// (read-only limits it through the policy).
macro_rules! key_gilt {
    () => {
        "k.widerrufen_am is null and (k.gueltig_bis is null or k.gueltig_bis > $3)
    and (k.erstellt_von is null
         or exists(select 1 from mandant where inhaber_account_id = k.erstellt_von)
         or exists(select 1 from zugriff z where z.mitglied = k.erstellt_von and z.zustand = 'erteilt'))"
    };
}

fn app_token_refused() -> Error {
    Error::new(Code::NotAuthenticated, "the token is unknown, expired or revoked")
        .de("Das Token ist unbekannt, abgelaufen oder widerrufen.")
        .next("Connect the app again.")
        .next_de("Verbinde die App neu.")
}

impl Zugang {
    /// The caller of the MCP endpoint: an API-Schlüssel (`dk.`) or the access token of an app
    /// connected over OAuth (`do.`), which counts as the key of that connection. Never a session:
    /// whoever acts through MCP is a program.
    pub async fn mcp(&self, headers: &HeaderMap, scope: Scope) -> Result<Caller, Error> {
        let bearer = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .unwrap_or_default();
        if bearer.starts_with("dk.") {
            return self.authenticate(headers, scope, false).await;
        }
        let Some((mandant, id, secret)) = parse_token(bearer, "do") else {
            return Err(
                Error::new(Code::NotAuthenticated, "give an API-Schlüssel or connect the app")
                    .de("Gib einen API-Schlüssel an oder verbinde die App."),
            );
        };
        if scope != Scope::Mandant {
            return Err(app_token_refused());
        }
        let mut tx = decuma_store::begin_mandant(&self.pool, MandantId(mandant))
            .await
            .map_err(crate::internal)?;
        let row: Option<(bool, Uuid)> = sqlx::query_as(concat!(
            "select t.token_hash = $2 and t.art = 'access' and t.laeuft_ab_am > $3 and ",
            key_gilt!(),
            ", k.id from oauth_token t join api_schluessel k on k.id = t.schluessel_id where t.id = $1"
        ))
        .bind(id)
        .bind(sha256(secret.as_bytes()))
        .bind(self.clock.now())
        .fetch_optional(&mut *tx)
        .await?;
        match row {
            Some((true, key)) => Ok(Caller {
                actor: Actor::ApiSchluessel { id: key },
                target: Target::Mandant(MandantId(mandant)),
                session: None,
                address: address(headers),
                sprache: None,
            }),
            _ => Err(app_token_refused()),
        }
    }

    /// Checks the session and slides it: a use moves its end to `SESSION_IDLE_LIMIT` from now, never
    /// past `SESSION_ABSOLUTE_LIMIT` after the sign-in, written only when that gains at least
    /// `SESSION_RENEWAL_INTERVAL`. Returns the Account's stored language.
    async fn session(&self, account: Uuid, id: Uuid, secret: &str) -> Result<Option<Sprache>, Error> {
        use crate::account::{SESSION_ABSOLUTE_LIMIT, SESSION_IDLE_LIMIT, SESSION_RENEWAL_INTERVAL};
        let mut tx = decuma_store::begin_account(&self.pool, AccountId(account))
            .await
            .map_err(crate::internal)?;
        let now = self.clock.now();
        // valid, the Account's language, the session's end, its sign-in
        type Row = (bool, Option<String>, DateTime<Utc>, DateTime<Utc>);
        let row: Option<Row> = sqlx::query_as(
            "select s.token_hash = $2 and s.beendet_am is null and s.laeuft_ab_am > $3, a.sprache,
                    s.laeuft_ab_am, s.erstellt_am
             from sitzung s join account a using (account_id) where s.id = $1",
        )
        .bind(id)
        .bind(sha256(secret.as_bytes()))
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((true, sprache, ende, erstellt)) = row else {
            return Err(session_refused());
        };
        let neu = (now + SESSION_IDLE_LIMIT).min(erstellt + SESSION_ABSOLUTE_LIMIT);
        if neu - ende >= SESSION_RENEWAL_INTERVAL {
            sqlx::query("update sitzung set laeuft_ab_am = $2 where id = $1 and laeuft_ab_am < $2")
                .bind(id)
                .bind(neu)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        Ok(sprache.as_deref().and_then(Sprache::from_tag))
    }

    /// Checks a key; returns the Account that created it, if a person did.
    async fn key(&self, mandant: Uuid, id: Uuid, secret: &str) -> Result<Option<Uuid>, Error> {
        let mut tx = decuma_store::begin_mandant(&self.pool, MandantId(mandant))
            .await
            .map_err(crate::internal)?;
        let row: Option<(bool, Option<Uuid>)> = sqlx::query_as(
            // A key ends with its creator's Zugriff (read-only limits it through the policy).
            concat!(
                "select token_hash = $2 and ",
                key_gilt!(),
                ", erstellt_von from api_schluessel k where id = $1"
            ),
        )
        .bind(id)
        .bind(sha256(secret.as_bytes()))
        .bind(self.clock.now())
        .fetch_optional(&mut *tx)
        .await?;
        match row {
            Some((true, von)) => Ok(von),
            _ => Err(key_refused()),
        }
    }
}

impl Authenticate for Zugang {
    fn authenticate<'a>(
        &'a self,
        headers: &'a HeaderMap,
        scope: Scope,
        public: bool,
    ) -> BoxFuture<'a, Result<Caller, Error>> {
        Box::pin(async move {
            let address = address(headers);
            // A public Command (registration, sign-in, the links by e-mail) is anonymous even when
            // the browser still sends a cookie of an ended session.
            if public && scope == Scope::Account {
                return Ok(Caller {
                    actor: Actor::Anonymous,
                    target: Target::Account(AccountId(Uuid::nil())),
                    session: None,
                    address,
                    sprache: None,
                });
            }
            let bearer = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .map(str::trim)
                .or_else(|| session_cookie(headers));
            let Some(bearer) = bearer else {
                if headers.contains_key("authorization") {
                    return Err(Error::new(
                        Code::NotAuthenticated,
                        "the Authorization header is not of the form `Bearer <token>`",
                    )
                    .de("Der Authorization-Header hat nicht die Form `Bearer <Token>`.")
                    .next("Send the API-Schlüssel or session token as `Authorization: Bearer <token>`.")
                    .next_de("Sende den API-Schlüssel oder das Sitzungs-Token als `Authorization: Bearer <Token>`."));
                }
                return Err(Error::new(Code::NotAuthenticated, "sign in or give an API-Schlüssel")
                    .de("Melde dich an oder gib einen API-Schlüssel an."));
            };
            if let Some((account, id, secret)) = parse_token(bearer, "ds") {
                let sprache = self.session(account, id, secret).await?;
                let target = match scope {
                    Scope::Account => Target::Account(AccountId(account)),
                    _ => {
                        let m = headers
                            .get(MANDANT_HEADER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.parse().ok())
                            .ok_or_else(|| {
                                if is_web(headers) {
                                    // The app sends the header once a Mandant is chosen.
                                    Error::new(Code::Validation, "no company chosen yet")
                                        .de("Noch kein Unternehmen gewählt.")
                                        .next("Choose your company first or create it.")
                                        .next_de("Wähle zuerst dein Unternehmen oder leg es an.")
                                } else {
                                    Error::new(Code::Validation, "name the Mandant in the Decuma-Mandant header")
                                        .de("Nenne den Mandanten im Header Decuma-Mandant.")
                                }
                            })?;
                        Target::Mandant(MandantId(m))
                    }
                };
                return Ok(Caller {
                    actor: Actor::Human {
                        account_id: AccountId(account),
                    },
                    target,
                    session: Some(id),
                    address,
                    sprache,
                });
            }
            if let Some((mandant, id, secret)) = parse_token(bearer, "dk") {
                let von = self.key(mandant, id, secret).await?;
                // A key a person created reaches that person's Account for the few queries the
                // policy opens to it (the Kanzlei view); everything else of an Account
                // needs a session.
                let target = match (scope, von) {
                    (Scope::Account, Some(a)) => Target::Account(AccountId(a)),
                    (Scope::Account, None) => {
                        return Err(Error::new(
                            Code::NotAllowed,
                            "Account Commands need a session, not an API-Schlüssel",
                        )
                        .de("Befehle des Accounts brauchen eine Sitzung, keinen API-Schlüssel."));
                    }
                    _ => Target::Mandant(MandantId(mandant)),
                };
                return Ok(Caller {
                    actor: Actor::ApiSchluessel { id },
                    target,
                    session: None,
                    address,
                    sprache: None,
                });
            }
            Err(
                Error::new(Code::NotAuthenticated, "the token is not a session or an API-Schlüssel")
                    .de("Das Token ist weder eine Sitzung noch ein API-Schlüssel."),
            )
        })
    }
}
