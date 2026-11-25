//! Authentication of REST calls: a session token (`ds.<account>.<session>.<secret>`) or an
//! API-Schlüssel (`dk.<mandant>.<key>.<secret>`) as bearer token, or the session cookie of the
//! web app, which counts only on a request with `X-Decuma-Client: web`.

use std::sync::Arc;

use axum::http::HeaderMap;
use decuma_api::{Authenticate, Caller, MANDANT_HEADER, is_web, session_cookie};
use decuma_commands::{Actor, BoxFuture, Code, Error, Scope, Sprache, Target};
use decuma_core::{AccountId, Clock, MandantId, Uuid};
use sqlx::PgPool;

use crate::{parse_token, sha256};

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
    .next("Create a new key (api_schluessel.anlegen) and use it.")
    .next_de("neuen Schlüssel erstellen")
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
    /// Checks the session; returns the Account's stored language.
    async fn session(&self, account: Uuid, id: Uuid, secret: &str) -> Result<Option<Sprache>, Error> {
        let mut tx = decuma_store::begin_account(&self.pool, AccountId(account))
            .await
            .map_err(crate::internal)?;
        let row: Option<(bool, Option<String>)> = sqlx::query_as(
            "select s.token_hash = $2 and s.beendet_am is null and s.laeuft_ab_am > $3, a.sprache
             from sitzung s join account a using (account_id) where s.id = $1",
        )
        .bind(id)
        .bind(sha256(secret.as_bytes()))
        .bind(self.clock.now())
        .fetch_optional(&mut *tx)
        .await?;
        match row {
            Some((true, sprache)) => Ok(sprache.as_deref().and_then(Sprache::from_tag)),
            _ => Err(session_refused()),
        }
    }

    /// Checks a key; returns the Account that created it, if a person did.
    async fn key(&self, mandant: Uuid, id: Uuid, secret: &str) -> Result<Option<Uuid>, Error> {
        let mut tx = decuma_store::begin_mandant(&self.pool, MandantId(mandant))
            .await
            .map_err(crate::internal)?;
        let row: Option<(bool, Option<Uuid>)> = sqlx::query_as(
            // A key ends with its creator's Zugriff (read-only limits it through the policy).
            "select token_hash = $2 and widerrufen_am is null and (gueltig_bis is null or gueltig_bis > $3)
                    and (erstellt_von is null
                         or exists(select 1 from mandant where inhaber_account_id = k.erstellt_von)
                         or exists(select 1 from zugriff z where z.mitglied = k.erstellt_von
                                   and z.zustand = 'erteilt')),
                    erstellt_von
             from api_schluessel k where id = $1",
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
                // policy opens to it (the Kanzlei view, D-282); everything else of an Account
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
