//! The hash chain of the Command-Log; format in `https://decuma.de/en/docs/developers/architecture#command-log-format-version-1`.

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;

use crate::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind, Origin, Scope, Target};

pub const FORMAT_VERSION: u32 = 1;

/// Serialises writing Commands of one Mandant or Account until the transaction ends.
pub(crate) async fn lock(db: &mut PgConnection, target: Target, limit: std::time::Duration) -> Result<(), Error> {
    // Evaluated in this order; the bound is for this lock only, then the one of the role holds again.
    sqlx::query(
        "with role as materialized (select current_setting('lock_timeout') as bound)
         select set_config('lock_timeout', $2, true), pg_advisory_xact_lock(hashtextextended($1, 0)),
                set_config('lock_timeout', role.bound, true) from role",
    )
    .bind(format!("{}:{}", target.scope_name(), target.id()))
    // Zero would be no bound.
    .bind(limit.as_millis().max(1).to_string())
    .execute(db)
    .await
    .map_err(|e| match &e {
        // lock_not_available: another process holds it for longer than a Command waits; deadlock_detected:
        // two wait for each other.
        sqlx::Error::Database(d) if matches!(d.code().as_deref(), Some("55P03" | "40P01")) => crate::turn::busy(),
        _ => Error::from(e),
    })?;
    Ok(())
}

pub struct Fields<'a> {
    pub at: DateTime<Utc>,
    pub actor: &'a Actor,
    pub command: &'a str,
    pub payload: &'a Value,
    pub result: &'a Value,
    pub freigabeklasse: Option<Freigabeklasse>,
    pub begruendung: Option<&'a str>,
    pub origin: Option<&'a Origin>,
    /// The batch the Command was an item of (ADR 0056).
    pub batch: Option<decuma_core::Uuid>,
}

/// SHA-256 over the RFC 8785 canonical JSON of the entry object.
pub fn hash(target: Target, seq: i64, f: &Fields, prev: &[u8]) -> Vec<u8> {
    let (_, col, _) = target.sql();
    let mut entry = json!({
        "v": FORMAT_VERSION,
        col: target.id(),
        "seq": seq,
        "at": f.at.to_rfc3339_opts(SecondsFormat::Micros, true),
        "actor": f.actor,
        "command": f.command,
        "payload": f.payload,
        "result": f.result,
        "freigabeklasse": f.freigabeklasse,
        "begruendung": f.begruendung,
        "prev": hex::encode(prev),
    });
    // Only when set: an entry without one hashes as before the key existed.
    if let Some(o) = f.origin {
        entry["origin"] = json!(o);
    }
    if let Some(b) = f.batch {
        entry["batch_id"] = json!(b);
    }
    let canonical = serde_jcs::to_vec(&entry).expect("canonical JSON");
    Sha256::digest(&canonical).to_vec()
}

/// Appends the entry after the current head of the chain; the caller holds the lock. With an
/// idempotency key, its payload hash ([`crate::payload_hash`]) is stored next to it.
pub(crate) async fn append(
    db: &mut PgConnection,
    target: Target,
    f: &Fields<'_>,
    idempotency: Option<(&str, Vec<u8>)>,
) -> Result<i64, Error> {
    let (prefix, col, _) = target.sql();
    let head: Option<(i64, Vec<u8>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select seq, hash from {prefix}command_log where {col} = $1 order by seq desc limit 1"
    )))
    .bind(target.id())
    .fetch_optional(&mut *db)
    .await?;
    let (seq, prev) = match head {
        Some((s, h)) => (s + 1, h),
        None => (1, vec![0u8; 32]),
    };
    let h = hash(target, seq, f, &prev);
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "insert into {prefix}command_log
           ({col}, seq, at, actor, command, payload, result, freigabeklasse, begruendung, idempotency_key, prev_hash, hash, origin, payload_hash, batch_id)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)"
    )))
    .bind(target.id())
    .bind(seq)
    .bind(f.at)
    .bind(sqlx::types::Json(f.actor))
    .bind(f.command)
    .bind(f.payload)
    .bind(f.result)
    .bind(f.freigabeklasse.map(|k| serde_json::to_value(k).unwrap().as_str().unwrap().to_string()))
    .bind(f.begruendung)
    .bind(idempotency.as_ref().map(|(k, _)| *k))
    .bind(&prev)
    .bind(&h)
    .bind(f.origin.map(sqlx::types::Json))
    .bind(idempotency.map(|(_, h)| h))
    .bind(f.batch)
    .execute(&mut *db)
    .await?;
    Ok(seq)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FaultKind {
    /// The stored hash does not match the content.
    Content,
    /// The previous hash does not match the hash of the entry before.
    Previous,
    /// A sequence number is missing.
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Fault {
    pub seq: i64,
    pub kind: FaultKind,
}

#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Verification {
    pub entries: i64,
    /// The first broken link, if any.
    pub fault: Option<Fault>,
}

type Row = (
    i64,
    DateTime<Utc>,
    sqlx::types::Json<Actor>,
    String,
    Value,
    Value,
    Option<String>,
    Option<String>,
    Vec<u8>,
    Vec<u8>,
    Option<sqlx::types::Json<Origin>>,
    Option<decuma_core::Uuid>,
);

/// Walks the chain of the target and reports the first broken link.
pub async fn verify(db: &mut PgConnection, target: Target) -> Result<Verification, Error> {
    let (prefix, col, _) = target.sql();
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select seq, at, actor, command, payload, result, freigabeklasse, begruendung, prev_hash, hash, origin, batch_id
         from {prefix}command_log where {col} = $1 order by seq"
    )))
    .bind(target.id())
    .fetch_all(db)
    .await?;
    let mut prev = vec![0u8; 32];
    for (i, (seq, at, actor, command, payload, result, klasse, begruendung, prev_hash, stored, origin, batch)) in
        rows.iter().enumerate()
    {
        let fault = |kind| {
            Ok(Verification {
                entries: rows.len() as i64,
                fault: Some(Fault { seq: *seq, kind }),
            })
        };
        if *seq != i as i64 + 1 {
            return fault(FaultKind::Gap);
        }
        if *prev_hash != prev {
            return fault(FaultKind::Previous);
        }
        let freigabeklasse = klasse
            .as_deref()
            .map(|k| serde_json::from_value(Value::String(k.into())))
            .transpose()
            .map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        let f = Fields {
            at: *at,
            actor,
            command,
            payload,
            result,
            freigabeklasse,
            begruendung: begruendung.as_deref(),
            origin: origin.as_ref().map(|o| &o.0),
            batch: *batch,
        };
        if hash(target, *seq, &f, prev_hash) != *stored {
            return fault(FaultKind::Content);
        }
        prev = stored.clone();
    }
    Ok(Verification {
        entries: rows.len() as i64,
        fault: None,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Leer {}

/// Query: verify the Command-Log of the Mandant.
pub struct VerlaufPruefen;

impl Command for VerlaufPruefen {
    const NAME: &'static str = "history.check";
    const DESCRIPTION: &'static str =
        "Verify the hash chain of the Mandant's Command-Log and report the first broken link.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Verification;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Verification, Error> {
        let target = ctx.target;
        verify(ctx.db(), target).await
    }
}

/// Query: verify the Command-Log of the Account.
pub struct KontoVerlaufPruefen;

impl Command for KontoVerlaufPruefen {
    const NAME: &'static str = "account.history.check";
    const DESCRIPTION: &'static str =
        "Verify the hash chain of the Account's Command-Log and report the first broken link.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = Verification;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Verification, Error> {
        let target = ctx.target;
        verify(ctx.db(), target).await
    }
}
