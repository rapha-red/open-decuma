//! Authentication of REST calls: a session token (`ds.<account>.<session>.<secret>`) or an
//! API-Schlüssel (`dk.<mandant>.<key>.<secret>`) as bearer token.

use std::sync::Arc;

use axum::http::HeaderMap;
use decuma_api::{Authenticate, Caller, MANDANT_HEADER};
use decuma_commands::{Actor, BoxFuture, Code, Entry, Error, Scope, Target};
use decuma_core::{AccountId, Clock, MandantId, Uuid};
use sqlx::PgPool;

use crate::{parse_token, sha256};

pub struct Zugang {
    pub pool: PgPool,
    pub clock: Arc<dyn Clock>,
}

fn refused() -> Error {
    Error::new(Code::NotAuthenticated, "the token is unknown, expired or revoked")
}

/// The caller's address: the first hop of X-Forwarded-For as the reverse proxy sets it.
fn address(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|v| v.trim().to_string())
}

impl Zugang {
    async fn session(&self, account: Uuid, id: Uuid, secret: &str) -> Result<(), Error> {
        let mut tx = decuma_store::begin_account(&self.pool, AccountId(account))
            .await
            .map_err(crate::internal)?;
        let ok: Option<bool> = sqlx::query_scalar(
            "select token_hash = $2 and beendet_am is null and laeuft_ab_am > $3 from sitzung where id = $1",
        )
        .bind(id)
        .bind(sha256(secret.as_bytes()))
        .bind(self.clock.now())
        .fetch_optional(&mut *tx)
        .await?;
        if ok == Some(true) { Ok(()) } else { Err(refused()) }
    }

    async fn key(&self, mandant: Uuid, id: Uuid, secret: &str) -> Result<(), Error> {
        let mut tx = decuma_store::begin_mandant(&self.pool, MandantId(mandant))
            .await
            .map_err(crate::internal)?;
        let ok: Option<bool> = sqlx::query_scalar(
            "select token_hash = $2 and widerrufen_am is null and (gueltig_bis is null or gueltig_bis > $3)
             from api_schluessel where id = $1",
        )
        .bind(id)
        .bind(sha256(secret.as_bytes()))
        .bind(self.clock.now())
        .fetch_optional(&mut *tx)
        .await?;
        if ok == Some(true) { Ok(()) } else { Err(refused()) }
    }
}

impl Authenticate for Zugang {
    fn authenticate<'a>(&'a self, headers: &'a HeaderMap, entry: &'a Entry) -> BoxFuture<'a, Result<Caller, Error>> {
        Box::pin(async move {
            let address = address(headers);
            let bearer = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .map(str::trim);
            let Some(bearer) = bearer else {
                return if entry.public && entry.scope == Scope::Account {
                    Ok(Caller {
                        actor: Actor::Anonymous,
                        target: Target::Account(AccountId(Uuid::nil())),
                        session: None,
                        address,
                    })
                } else {
                    Err(Error::new(Code::NotAuthenticated, "sign in or give an API-Schlüssel"))
                };
            };
            if let Some((account, id, secret)) = parse_token(bearer, "ds") {
                self.session(account, id, secret).await?;
                let target = match entry.scope {
                    Scope::Account => Target::Account(AccountId(account)),
                    _ => {
                        let m = headers
                            .get(MANDANT_HEADER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.parse().ok())
                            .ok_or_else(|| {
                                Error::new(Code::Validation, "name the Mandant in the Decuma-Mandant header")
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
                });
            }
            if let Some((mandant, id, secret)) = parse_token(bearer, "dk") {
                self.key(mandant, id, secret).await?;
                if entry.scope == Scope::Account {
                    return Err(Error::new(
                        Code::NotAllowed,
                        "Account Commands need a session, not an API-Schlüssel",
                    ));
                }
                return Ok(Caller {
                    actor: Actor::ApiSchluessel { id },
                    target: Target::Mandant(MandantId(mandant)),
                    session: None,
                    address,
                });
            }
            Err(refused())
        })
    }
}
