//! Delegated decisions (ADR 0061): what an API-Schlüssel decides for the person once the Inhaber
//! granted it the class `decision`, where a decision stays the person's (the amount limit, a
//! Berichtigung of a transmitted Meldung), and the standing approval of the Voranmeldung. What stays
//! with a person whatever is granted is fixed in code (`HUMAN_INHABER_ONLY`, `NUR_INHABER`,
//! `RunBy::Person`, the Commands of an Account): the Account and its second factor, the ELSTER
//! certificate, ownership, the team and its rights, deleting the Mandant, the legal texts, creating
//! API-Schlüssel and granting classes, these settings themselves.

use chrono::{DateTime, Utc};
use decuma_commands::{Actor, Code, Command, Ctx, Delegate, Error, Kind, Target};
use decuma_core::{AccountId, Betrag, Uuid};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;

/// A decision above this gross amount stays the person's unless the Inhaber sets another limit.
pub const DEFAULT_AMOUNT_LIMIT: Betrag = Betrag::from_parts(100_000, 0, 0, false, 2);

const PERSONAL: (&str, &str) = (
    "what an API-Schlüssel may decide for the person is set by the Inhaber himself",
    "was ein API-Schlüssel für die Person entscheiden darf, legt der Inhaber selbst fest.",
);

#[derive(Serialize, schemars::JsonSchema)]
pub struct StandingApproval {
    pub granted_by: Uuid,
    pub granted_at: DateTime<Utc>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DelegationSettings {
    /// A decision for the person on an item above this gross amount (or with a Vorsteuer or
    /// Umsatzsteuer effect above it) stays the person's; null: no limit.
    pub amount_limit: Option<Betrag>,
    /// A Berichtigung of a transmitted Meldung keeps the person's Freigabe, also under a standing
    /// approval.
    pub correction_keeps_release: bool,
    /// The standing approval of the Voranmeldung: an API-Schlüssel with the class filing releases it
    /// without a Freigabe per filing. Null: none.
    pub standing_approval: Option<StandingApproval>,
    /// The Commands whose decision stays the person's whatever the amount (the major decisions), as
    /// in force: those declared major (the tax status, a payment provider's contract and facts),
    /// without those the Inhaber took off, with those he added.
    pub major_commands: Vec<String>,
    /// Stored: the Inhaber's changes to the declared list (a Command declared major later is on it).
    #[serde(skip)]
    removed: Vec<String>,
    #[serde(skip)]
    added: Vec<String>,
}

type Row = (
    Option<Betrag>,
    bool,
    Option<Uuid>,
    Option<DateTime<Utc>>,
    Vec<String>,
    Vec<String>,
);

/// The settings of the Mandant of the transaction, the defaults without a row.
pub async fn settings(db: &mut PgConnection) -> Result<DelegationSettings, Error> {
    let row: Option<Row> = sqlx::query_as(
        "select amount_limit, correction_keeps_release, standing_approval_by, standing_approval_at, major_removed, major_added from delegation_setting",
    )
    .fetch_optional(db)
    .await?;
    Ok(match row {
        None => DelegationSettings {
            amount_limit: Some(DEFAULT_AMOUNT_LIMIT),
            correction_keeps_release: true,
            standing_approval: None,
            major_commands: vec![],
            removed: vec![],
            added: vec![],
        },
        Some((amount_limit, correction_keeps_release, by, at, removed, added)) => DelegationSettings {
            amount_limit,
            correction_keeps_release,
            standing_approval: by
                .zip(at)
                .map(|(granted_by, granted_at)| StandingApproval { granted_by, granted_at }),
            major_commands: vec![],
            removed,
            added,
        },
    })
}

/// An active key of the Mandant: its classes and the person who created it.
async fn key(db: &mut PgConnection, id: Uuid) -> Result<Option<(Vec<String>, Option<Uuid>, DateTime<Utc>)>, Error> {
    Ok(sqlx::query_as(
        "select freigabeklassen, erstellt_von, erstellt_am from api_schluessel where id = $1 and widerrufen_am is null",
    )
    .bind(id)
    .fetch_optional(db)
    .await?)
}

async fn inhaber(db: &mut PgConnection) -> Result<Option<Uuid>, Error> {
    Ok(
        sqlx::query_scalar::<_, Option<Uuid>>("select inhaber_account_id from mandant")
            .fetch_optional(db)
            .await?
            .flatten(),
    )
}

/// The key decides for the person: it holds the class `decision`, the Inhaber of now created it,
/// and the row `decision` of the Freigaberichtlinie (for this key, else for keys) does not ask.
pub(crate) async fn delegate(db: &mut PgConnection, actor: &Actor, target: Target) -> Result<Option<Delegate>, Error> {
    let (Actor::ApiSchluessel { id }, Target::Mandant(_)) = (actor, target) else {
        return Ok(None);
    };
    let Some((klassen, Some(by), at)) = key(db, *id).await? else {
        return Ok(None);
    };
    if !klassen.iter().any(|k| k == "decision") || inhaber(db).await? != Some(by) {
        return Ok(None);
    }
    let asks: bool = sqlx::query_scalar(
        "select coalesce((select entscheidung <> 'allow' from freigaberichtlinie
           where freigabeklasse = 'decision' and ((actor_id = $1) or (actor_id is null and actor_kind = 'api_schluessel'))
           order by actor_id nulls last limit 1), false)",
    )
    .bind(id)
    .fetch_one(&mut *db)
    .await?;
    if asks {
        return Ok(None);
    }
    let s = settings(db).await?;
    Ok(Some(Delegate {
        key_id: *id,
        granted_by: AccountId(by),
        granted_at: at,
        amount_limit: s.amount_limit,
        major_removed: s.removed,
        major_added: s.added,
    }))
}

/// The standing approval of the Voranmeldung holds for this key: given by the Inhaber of now, and
/// the key holds the class filing (which only the Inhaber grants).
pub(crate) async fn standing_approval(db: &mut PgConnection, actor: &Actor, target: Target) -> Result<bool, Error> {
    let (Actor::ApiSchluessel { id }, Target::Mandant(_)) = (actor, target) else {
        return Ok(false);
    };
    let Some(given) = settings(db).await?.standing_approval else {
        return Ok(false);
    };
    let Some((klassen, _, _)) = key(db, *id).await? else {
        return Ok(false);
    };
    Ok(klassen.iter().any(|k| k == "filing") && inhaber(db).await? == Some(given.granted_by))
}

/// The settings as in force: the declared major Commands with the Inhaber's changes.
async fn in_force(ctx: &mut Ctx) -> Result<DelegationSettings, Error> {
    let mut s = settings(ctx.db()).await?;
    let mut l: Vec<String> = ctx
        .declared_major()
        .into_iter()
        .filter(|c| !s.removed.contains(c))
        .collect();
    l.extend(s.added.iter().cloned());
    l.sort();
    l.dedup();
    s.major_commands = l;
    Ok(s)
}

async fn write(
    ctx: &mut Ctx,
    amount_limit: Option<Betrag>,
    keeps: bool,
    standing: Option<(Uuid, DateTime<Utc>)>,
    (removed, added): (Vec<String>, Vec<String>),
) -> Result<DelegationSettings, Error> {
    let Actor::Human { account_id } = ctx.actor else {
        return Err(Error::new(Code::NotAllowed, "only the Inhaber sets this").de("Das legt nur der Inhaber fest."));
    };
    sqlx::query(
        "insert into delegation_setting (mandant_id, amount_limit, correction_keeps_release, standing_approval_by, standing_approval_at, changed_by, changed_at, major_removed, major_added)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         on conflict (mandant_id) do update set amount_limit = $2, correction_keeps_release = $3,
           standing_approval_by = $4, standing_approval_at = $5, changed_by = $6, changed_at = $7, major_removed = $8, major_added = $9",
    )
    .bind(ctx.target.id())
    .bind(amount_limit)
    .bind(keeps)
    .bind(standing.map(|s| s.0))
    .bind(standing.map(|s| s.1))
    .bind(account_id.0)
    .bind(ctx.now)
    .bind(removed)
    .bind(added)
    .execute(ctx.db())
    .await?;
    in_force(ctx).await
}

pub struct Get;

impl Command for Get {
    const NAME: &'static str = "delegation.get";
    const DESCRIPTION: &'static str = "What an API-Schlüssel with the class decision decides for the person: the amount limit above which a decision stays the person's, whether a Berichtigung keeps its Freigabe, and the standing approval of the Voranmeldung.";
    const KIND: Kind = Kind::Query;
    type Payload = crate::mandant::Leer;
    type Output = DelegationSettings;
    async fn handle(_: crate::mandant::Leer, ctx: &mut Ctx) -> Result<DelegationSettings, Error> {
        in_force(ctx).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MajorPayload {
    /// Gross amount above which a decision stays the person's; null: no limit.
    pub amount_limit: Option<Betrag>,
    /// A Berichtigung of a transmitted Meldung keeps the person's Freigabe.
    pub correction_keeps_release: bool,
    /// The Commands whose decision stays the person's whatever the amount, the whole list; absent:
    /// it stays as it is (by default those declared major, see delegation.get). Stored as the change
    /// to the declared list, so a Command declared major later is on it.
    #[serde(default)]
    pub major_commands: Option<Vec<String>>,
}

pub struct SetMajor;

impl Command for SetMajor {
    const NAME: &'static str = "delegation.set_major_decisions";
    const DESCRIPTION: &'static str = "Set which decisions stay the person's although an API-Schlüssel decides for her (Inhaber only): above a gross amount (null: no limit; a sum not known in euro counts as above it; a Command without a money amount never), the Commands on the list of major decisions whatever the amount (by default those that change the tax status), and a Berichtigung of a transmitted Meldung.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(PERSONAL);
    type Payload = MajorPayload;
    type Output = DelegationSettings;
    async fn handle(p: MajorPayload, ctx: &mut Ctx) -> Result<DelegationSettings, Error> {
        if p.amount_limit.is_some_and(|b| b.is_sign_negative()) {
            return Err(Error::new(Code::Validation, "amount_limit is 0 or more").de("Die Grenze ist 0 oder mehr."));
        }
        for c in p.major_commands.iter().flatten() {
            if !ctx.is_command(c) || ctx.hides(c).await {
                return Err(
                    Error::new(Code::Validation, format!("major_commands: {c} is no Command"))
                        .de(format!("„{c}“ ist kein Befehl.")),
                );
            }
        }
        let s = settings(ctx.db()).await?;
        let standing = s.standing_approval.map(|g| (g.granted_by, g.granted_at));
        let change = match p.major_commands {
            Some(l) => {
                let declared = ctx.declared_major();
                (
                    declared.iter().filter(|c| !l.contains(c)).cloned().collect(),
                    l.into_iter().filter(|c| !declared.contains(c)).collect(),
                )
            }
            None => (s.removed, s.added),
        };
        write(ctx, p.amount_limit, p.correction_keeps_release, standing, change).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StandingPayload {
    /// true gives the standing approval of the Voranmeldung, false takes it back.
    pub granted: bool,
}

pub struct SetStanding;

impl Command for SetStanding {
    const NAME: &'static str = "delegation.set_standing_approval";
    const DESCRIPTION: &'static str = "Give or take back the standing approval of the Voranmeldung (Inhaber in person): with it an API-Schlüssel with the class filing releases a Voranmeldung without a Freigabe per filing, as the Inhaber's own act with his tool; a Berichtigung keeps its Freigabe unless the Inhaber set otherwise. The values go to the Inhaber with each release (Event filing.released_under_standing_approval).";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(PERSONAL);
    type Payload = StandingPayload;
    type Output = DelegationSettings;
    async fn handle(p: StandingPayload, ctx: &mut Ctx) -> Result<DelegationSettings, Error> {
        let Actor::Human { account_id } = ctx.actor else {
            return Err(Error::new(Code::NotAllowed, "only the Inhaber sets this").de("Das legt nur der Inhaber fest."));
        };
        let s = settings(ctx.db()).await?;
        let standing = p.granted.then_some((account_id.0, ctx.now));
        write(
            ctx,
            s.amount_limit,
            s.correction_keeps_release,
            standing,
            (s.removed, s.added),
        )
        .await
    }
}
