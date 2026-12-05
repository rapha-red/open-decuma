//! The isolation and immutability suite. Every table in schema `public` must be exactly one of:
//! a Mandant table, an Account-scoped table, or a global table on the allowlist of `tables.toml`.
//! Each Mandant and Account-scoped table is probed with real rows: the suite cannot pass on
//! empty tables, because an unseeded table is itself a finding unless it is listed as not seeded.
//!
//! [`findings`] needs a superuser connection (it counts rows across Mandanten and switches to
//! the application role for the probes). Everything it does is rolled back, so it can run
//! inside a caller's transaction that added a table.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use sqlx::{Acquire, PgConnection, Row};

use crate::APP_ROLE;

struct Scope {
    column: &'static str,
    setting: &'static str,
    policy: &'static str,
    expr: &'static str,
}

const MANDANT: Scope = Scope {
    column: "mandant_id",
    setting: "decuma.mandant_id",
    policy: "mandant_isolation",
    expr: "(mandant_id = decuma_current_mandant())",
};
const ACCOUNT: Scope = Scope {
    column: "account_id",
    setting: "decuma.account_id",
    policy: "account_isolation",
    expr: "(account_id = decuma_current_account())",
};

fn section(toml: &toml::Table, name: &str) -> BTreeSet<String> {
    toml.get(name)
        .and_then(|v| v.as_table())
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default()
}

/// Returns one line per violation; empty means the schema is isolated.
pub async fn findings(conn: &mut PgConnection, tables_toml: &str) -> Result<Vec<String>> {
    let classes: toml::Table = tables_toml.parse().context("tables.toml")?;
    let global = section(&classes, "global");
    let insert_only = section(&classes, "insert_only");
    let not_seeded = section(&classes, "not_seeded");
    let mut out = Vec::new();
    let mut tx = conn.begin().await?;

    let app: (bool, bool, i64) = sqlx::query_as(
        "select rolsuper, rolbypassrls, (select count(*) from pg_class where relowner = r.oid)
         from pg_roles r where rolname = $1",
    )
    .bind(APP_ROLE)
    .fetch_one(&mut *tx)
    .await?;
    if app != (false, false, 0) {
        out.push(format!(
            "{APP_ROLE}: must be no superuser, have no BYPASSRLS and own no table"
        ));
    }

    let tables = sqlx::query(
        "select c.relname::text as name, c.relrowsecurity as rls, c.relforcerowsecurity as forced,
                exists(select 1 from pg_attribute a where a.attrelid = c.oid and a.attname = 'mandant_id' and not a.attisdropped) as m,
                exists(select 1 from pg_attribute a where a.attrelid = c.oid and a.attname = 'account_id' and not a.attisdropped) as a,
                exists(select 1 from pg_trigger t where t.tgrelid = c.oid and t.tgname = 'insert_only') as io,
                exists(select 1 from pg_policy p where p.polrelid = c.oid) as pol
         from pg_class c
         where c.relnamespace = 'public'::regnamespace and c.relkind in ('r', 'p') and not c.relispartition
         order by 1",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut with_trigger = BTreeSet::new();
    for row in &tables {
        let name: String = row.get("name");
        if row.get("io") {
            with_trigger.insert(name.clone());
        }
        let scope = if global.contains(&name) {
            let (rls, forced) = (row.get::<bool, _>("rls"), row.get::<bool, _>("forced"));
            if rls && !forced {
                out.push(format!("{name}: row-level security enabled but not forced"));
            } else if row.get::<bool, _>("pol") && !rls {
                out.push(format!("{name}: has a policy but row-level security is disabled"));
            }
            // A global table may name an Account (sign-in lookup) but never holds Mandant data.
            if row.get::<bool, _>("m") {
                out.push(format!("{name}: on the global allowlist but carries mandant_id"));
            }
            continue;
        } else if row.get("m") {
            &MANDANT
        } else if row.get("a") {
            &ACCOUNT
        } else {
            out.push(format!(
                "{name}: neither a Mandant table nor an Account-scoped table nor on the allowlist"
            ));
            continue;
        };
        if !(row.get::<bool, _>("rls") && row.get::<bool, _>("forced")) {
            out.push(format!("{name}: row-level security not enabled and forced"));
        }
        probe(&mut tx, &name, scope, not_seeded.contains(&name), &mut out).await?;
    }

    for t in insert_only.symmetric_difference(&with_trigger) {
        out.push(format!(
            "{t}: listed as insert-only in tables.toml xor has the insert_only trigger"
        ));
    }
    for t in &with_trigger {
        let (upd, del, trunc): (bool, bool, bool) = sqlx::query_as(
            "select has_any_column_privilege($1, $2, 'UPDATE'), has_table_privilege($1, $2, 'DELETE'),
                    has_table_privilege($1, $2, 'TRUNCATE')",
        )
        .bind(APP_ROLE)
        .bind(t)
        .fetch_one(&mut *tx)
        .await?;
        if upd || del || trunc {
            out.push(format!(
                "{t}: insert-only, but {APP_ROLE} may update, delete or truncate"
            ));
        }
    }

    tx.rollback().await?;
    Ok(out)
}

async fn probe(conn: &mut PgConnection, t: &str, s: &Scope, unseeded_ok: bool, out: &mut Vec<String>) -> Result<()> {
    // Exactly the standard policy: an additional permissive policy would widen it. A restrictive
    // one can only narrow it (bankumsatz hides a line marked as read twice, migration `bankumsatz_duplicate`).
    let policies: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "select policyname::text, cmd, qual, with_check from pg_policies
          where schemaname = 'public' and tablename = $1 and permissive = 'PERMISSIVE'",
    )
    .bind(t)
    .fetch_all(&mut *conn)
    .await?;
    let standard = (
        s.policy.to_string(),
        "ALL".to_string(),
        Some(s.expr.to_string()),
        Some(s.expr.to_string()),
    );
    if policies != [standard] {
        out.push(format!(
            "{t}: policies are not exactly the standard {} policy",
            s.policy
        ));
    }

    let q = |sql: String| sql.replace("{t}", &format!("\"{t}\"")).replace("{c}", s.column);
    // A row of some first Mandant or Account, as the superuser sees it.
    let first: Option<(String, serde_json::Value)> = sqlx::query_as(sqlx::AssertSqlSafe(q(
        "select {c}::text, to_jsonb(decuma_probe_row) from {t} decuma_probe_row limit 1".into(),
    )))
    .fetch_optional(&mut *conn)
    .await?;
    let Some((first_id, row)) = first else {
        if !unseeded_ok {
            out.push(format!("{t}: no seeded row and not listed under not_seeded"));
        }
        return Ok(());
    };

    let mut sp = conn.begin().await?;
    sqlx::query(sqlx::AssertSqlSafe(format!("set local role {APP_ROLE}")))
        .execute(&mut *sp)
        .await?;
    let unset: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(q("select count(*) from {t}".into())))
        .fetch_one(&mut *sp)
        .await?;
    if unset != 0 {
        out.push(format!("{t}: {unset} rows visible without a {} setting", s.setting));
    }
    sqlx::query("select set_config($1, gen_random_uuid()::text, true)")
        .bind(s.setting)
        .execute(&mut *sp)
        .await?;
    let seen: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(q(
        "select count(*) from {t} where {c}::text = $1".into()
    )))
    .bind(&first_id)
    .fetch_one(&mut *sp)
    .await?;
    if seen != 0 {
        out.push(format!("{t}: a second {} reads {seen} rows of the first", s.column));
    }
    let mut ins = sp.begin().await?;
    let res = sqlx::query(sqlx::AssertSqlSafe(q(
        "insert into {t} select * from jsonb_populate_record(null::{t}, $1)".into(),
    )))
    .bind(&row)
    .execute(&mut *ins)
    .await;
    match res {
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42501") => {}
        Ok(_) => out.push(format!("{t}: a second {} inserted a row of the first", s.column)),
        Err(e) => out.push(format!(
            "{t}: insert for the first {} refused for another reason: {e}",
            s.column
        )),
    }
    ins.rollback().await?;
    sp.rollback().await?;
    Ok(())
}
