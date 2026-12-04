//! The basis of a proposed Command (`command.basis`): what in the Mandant's own records already
//! stands behind it. A caller that proposes a Command for a person (an automation, an
//! integration) reads whether an active Regel would issue exactly this Command, whether a person
//! booked an identical case before, and for a Bankumsatz whether the deterministic Abgleich has
//! exactly this one candidate. Read only; it decides nothing.

use chrono::{DateTime, Utc};
use decuma_buchhaltung::abgleich::{self, BankMatch, ZuordnenPayload};
use decuma_commands::{Code, Command, Ctx, Error, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{ereignisse, regel};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BasisPayload {
    /// A Mandant Command of the registry.
    pub command: String,
    /// Its payload, as it would be sent.
    #[serde(default)]
    pub payload: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BasisRule {
    pub rule_id: Uuid,
    pub name: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Precedent {
    /// The entry of the Command-Log (`history.get`).
    pub seq: i64,
    pub time: DateTime<Utc>,
    pub buchung_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CommandBasis {
    /// An active Regel of the Mandant that issues exactly this Command with this payload for a
    /// stored Event of its trigger, its condition holding for that Event's values.
    pub rule: Option<BasisRule>,
    /// For `buchung.record`: the latest capture a person booked (or confirmed) with the same
    /// Geschäftspartner (else Aussteller), the same Kategorien and Steuersätze, not reversed.
    pub precedent: Option<Precedent>,
    /// For `bank_transaction.assign`: what the deterministic Abgleich says about it.
    pub bank_match: Option<BankMatch>,
}

pub struct Basis;

impl Command for Basis {
    const NAME: &'static str = "command.basis";
    const DESCRIPTION: &'static str = "The basis of a proposed Command in the Mandant's records: an active Regel that would issue exactly it, an identical earlier capture a person booked (same Geschäftspartner, Kategorie and Steuersatz), and for a Bankumsatz whether the Abgleich has exactly this one candidate. Read only, within the caller's rights.";
    const KIND: Kind = Kind::Query;
    type Payload = BasisPayload;
    type Output = CommandBasis;
    async fn handle(p: BasisPayload, ctx: &mut Ctx) -> Result<CommandBasis, Error> {
        let registry = ctx.registry.clone();
        let entry = registry
            .get(&p.command)
            .filter(|e| e.kind == Kind::Command && e.scope == ctx.target.scope())
            .ok_or_else(|| {
                Error::new(Code::UnknownCommand, format!("unknown command: {}", p.command))
                    .de(format!("Unbekannter Befehl: {}", p.command))
                    .next("List your tools with access.tools.")
                    .next_de("Deine Werkzeuge listet access.tools.")
            })?;
        // Only for a Command the caller may run, with the rights of running it: a team member's
        // capabilities, "Sieht Lohn" for a payroll Command and for a payroll row it names
        // (`not_found`, as its read).
        decuma_mandant::richtlinie::im_rahmen(ctx, entry, &p.payload).await?;
        entry.validate_payload(&p.payload)?;
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let rule = regel_dafuer(ctx, &p.command, &p.payload).await?;
        let precedent = match p.command.as_str() {
            "buchung.record" => vorbild(ctx, &p.payload, &verborgen).await?,
            _ => None,
        };
        let bank_match = match p.command.as_str() {
            "bank_transaction.assign" => {
                let z: ZuordnenPayload = serde_json::from_value(p.payload).map_err(decuma_commands::aus_serde)?;
                Some(abgleich::bank_match(ctx, z).await?)
            }
            _ => None,
        };
        Ok(CommandBasis {
            rule,
            precedent,
            bank_match,
        })
    }
}

/// The first active Regel that would issue the proposal itself: a stored Event of its trigger, whose
/// own values (the Event's and the Belegdaten's, never the proposal's) fill its action to exactly
/// the proposal, and its condition holds for them; not where the Command-Log holds exactly this
/// Command already. The values read back from the proposal only
/// choose the Events to look at. Not for a Beleg the Regel itself leaves to a person (an unverified
/// sender).
async fn regel_dafuer(ctx: &mut Ctx, command: &str, payload: &Value) -> Result<Option<BasisRule>, Error> {
    let rows: Vec<regel::Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select {} from regel where aktiv and aktion->>'command' = $1 order by erstellt_am",
        regel::SPALTEN_SQL
    )))
    .bind(command)
    .fetch_all(ctx.db())
    .await?;
    let vorschlag = ohne_null(payload);
    // What was done once (by the Regel, a person or an Agent, also if it was reversed since) is no
    // standing instruction to do it again: a person decides.
    let schon: bool = sqlx::query_scalar(
        "select exists(select 1 from command_log where command = $1 and jsonb_strip_nulls(payload) = $2)",
    )
    .bind(command)
    .bind(&vorschlag)
    .fetch_one(ctx.db())
    .await?;
    if schon {
        return Ok(None);
    }
    // A payroll Regel is payroll (as rule.list keeps its template).
    let lohn = decuma_mandant::richtlinie::sieht_lohn(ctx).await?;
    for r in rows {
        let r = regel::aus_zeile(r, ctx.sprache)?;
        if !lohn && decuma_mandant::richtlinie::ist_lohn(&r.regel.aktion.command) {
            continue;
        }
        let Some(typ) = ereignisse::typ(&r.regel.ausloeser) else {
            continue;
        };
        let mut w = Map::new();
        if !binden(&r.regel.aktion.payload, payload, &mut w) {
            continue;
        }
        // ponytail: the newest 50 Events with the proposal's ids; a Regel without an id in its
        // action and an older matching Event is no basis (a person decides).
        let events: Vec<Value> = sqlx::query_scalar(
            "select payload from event where type = $1
               and not exists (select 1 from jsonb_each(payload) e where $2::jsonb ? e.key and $2::jsonb -> e.key <> e.value)
             order by seq desc limit 50",
        )
        .bind(&r.regel.ausloeser)
        .bind(Value::Object(w))
        .fetch_all(ctx.db())
        .await?;
        for event in events {
            let w = ereignisse::werte(ctx.db(), typ, &event).await?;
            if ohne_null(&regel::einsetzen(&r.regel.aktion.payload, &w)) == vorschlag
                && r.regel.gilt(typ, &w)
                && !regel::absender_ungeprueft(ctx.db(), &event).await?
            {
                return Ok(Some(BasisRule {
                    rule_id: r.regel_id,
                    name: r.regel.name,
                }));
            }
        }
    }
    Ok(None)
}

/// Reads the values of the placeholders (`"{{feld}}"`) of a template from a payload; false when
/// one placeholder would take two values.
fn binden(vorlage: &Value, v: &Value, w: &mut Map<String, Value>) -> bool {
    match (vorlage, v) {
        (Value::String(s), _) => {
            let t = s.trim();
            if t.starts_with("{{") && t.ends_with("}}") && t.matches("{{").count() == 1 && !v.is_null() {
                let k = t[2..t.len() - 2].trim().to_string();
                return match w.get(&k) {
                    Some(x) => x == v,
                    None => {
                        w.insert(k, v.clone());
                        true
                    }
                };
            }
            true
        }
        (Value::Object(o), Value::Object(p)) => o.iter().all(|(k, x)| binden(x, p.get(k).unwrap_or(&Value::Null), w)),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| binden(x, y, w)),
        _ => true,
    }
}

fn ohne_null(v: &Value) -> Value {
    match v {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(_, x)| !x.is_null())
                .map(|(k, x)| (k.clone(), ohne_null(x)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(ohne_null).collect()),
        x => x.clone(),
    }
}

/// What makes two captures the same case: the Geschäftspartner (else the Aussteller) and the
/// Kategorie and Steuersatz of every line, normalised as [`FALL_SQL`] does.
fn fall(p: &Value) -> (String, Vec<String>) {
    let s = |v: &Value| match v {
        Value::Null => String::new(),
        Value::String(t) => t.trim_matches(' ').to_lowercase(),
        x => x.to_string(),
    };
    let d = &p["belegdaten"];
    let partner = match &p["business_partner_id"] {
        Value::Null => format!(
            "issuer:{}",
            s(if d["issuer"].is_null() {
                &d["aussteller"]
            } else {
                &d["issuer"]
            })
        ),
        id => format!("partner:{}", s(id)),
    };
    let mut zeilen: Vec<String> = d["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|z| format!("{}|{}", s(&z["category"]), s(&z["steuersatz"])))
        .collect();
    zeilen.sort();
    (partner, zeilen)
}

/// [`fall`] of a logged payload in SQL (byte order, as Rust sorts).
const FALL_SQL: &str = "case when l.payload->>'business_partner_id' is not null
        then 'partner:' || lower(l.payload->>'business_partner_id')
        else 'issuer:' || lower(btrim(coalesce(l.payload->'belegdaten'->>'issuer', l.payload->'belegdaten'->>'aussteller', ''))) end = $1
    and coalesce((select array_agg(x order by x collate \"C\") from (select lower(btrim(coalesce(z->>'category', '')))
        || '|' || lower(btrim(coalesce(z->>'steuersatz', ''))) as x from jsonb_array_elements(l.payload->'belegdaten'->'rows') z) t),
        '{}') = $2";

async fn vorbild(
    ctx: &mut Ctx,
    payload: &Value,
    verborgen: &std::collections::BTreeMap<Uuid, decuma_mandant::richtlinie::Lohnzeile>,
) -> Result<Option<Precedent>, Error> {
    let (partner, zeilen) = fall(payload);
    if zeilen.is_empty() {
        return Ok(None);
    }
    // A person's own capture, or one a person confirmed (its entry is the person's); only the
    // matching ones, newest first.
    let rows: Vec<(i64, DateTime<Utc>, Value, Value)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select l.seq, l.at, l.payload, l.result from command_log l
         where l.command = 'buchung.record' and l.actor->>'kind' = 'human'
           and not exists (select 1 from buchung s where s.storno_von = (l.result->>'buchung_id')::uuid)
           and {FALL_SQL}
         order by l.seq desc"
    )))
    .bind(partner)
    .bind(zeilen)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .find(|(_, _, p, r)| {
            !decuma_mandant::richtlinie::nennt(p, verborgen) && !decuma_mandant::richtlinie::nennt(r, verborgen)
        })
        .map(|(seq, time, _, r)| Precedent {
            seq,
            time,
            buchung_id: r["buchung_id"].as_str().and_then(|s| s.parse().ok()),
        }))
}
