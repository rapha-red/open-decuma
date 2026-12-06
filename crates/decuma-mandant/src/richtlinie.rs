//! The Freigaberichtlinie as data, and the policy of execution step 1 (who may act on a target)
//! and step 4 (allow or ask).
//!
//! Fixed in code, not in data: a human Inhaber is always allowed; a Command marked "human
//! Inhaber only" ignores the policy (checked by the executor); the Agent is always asked for
//! money and external communication; an API-Schlüssel never acts outside its Freigabeklassen,
//! and one without any runs no Command (ADR 0047).

use std::collections::BTreeSet;

use decuma_commands::bedingung::{Bedingung, Feldtyp, Op};
use decuma_commands::{
    Access, Actor, BoxFuture, Code, Command, Ctx, Decision, Entry, Error, Freigabeklasse, KONTO_MIT_SCHLUESSEL, Kind,
    Policy, Sprache, Target,
};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;

use crate::schluessel::klasse_str;

/// The open policy. `rechtstexte`: the legal texts of the installation; while one is open for a
/// person, their Commands on a Mandant wait (reading, exporting and deleting stay).
#[derive(Default)]
pub struct Richtlinie {
    pub rechtstexte: Vec<crate::rechtstexte::Rechtstext>,
}

/// Administration Commands the Agent runs without asking (default policy, ADR 0058): starting a
/// Bankzugang (the account holder still confirms at the bank) and reading it; revoking one stays a
/// person's decision (the Agent asks).
pub const AGENT_DARF: &[&str] = &["bank_connection.start", "bank_connection.sync"];

/// What a person may still do on a Mandant while a legal text waits for their acceptance.
const OHNE_RECHTSTEXTE: &[&str] = &["mandant.export", "beleg.export_zip", "mandant.delete"];

fn nur_mit_sitzung(entry: &Entry) -> Error {
    Error::new(
        Code::NotAllowed,
        format!("{} of the Account needs a session, not an API-Schlüssel", entry.name),
    )
    .de(format!(
        "{} des Accounts braucht eine Sitzung, keinen API-Schlüssel.",
        entry.name
    ))
}

async fn key_klassen(db: &mut PgConnection, id: Uuid) -> Result<Option<Vec<String>>, Error> {
    Ok(
        sqlx::query_scalar("select freigabeklassen from api_schluessel where id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?,
    )
}

/// Whether a key with these classes may run a Command of class `k` (a Sammelkorrektur is a ledger
/// write in scope; its own row decides after).
fn in_klassen(klassen: &[String], k: Freigabeklasse) -> bool {
    let noetig = if k == Freigabeklasse::Sammelkorrektur {
        Freigabeklasse::LedgerWrite
    } else {
        k
    };
    klassen.iter().any(|x| x == klasse_str(k) || x == klasse_str(noetig))
}

/// The refusal of any Command to a key without Freigabeklassen (ADR 0047).
fn nur_lesen(app: bool, entry: &Entry) -> Error {
    if app {
        return Error::new(Code::NotAllowed, "this app is connected read only")
            .de("Diese App ist nur zum Lesen verbunden.")
            .next("Connect the app again with the rights it needs.")
            .next_de("Verbinde die App neu mit den Rechten, die sie braucht.");
    }
    let (next, next_de) = match entry.freigabeklasse {
        Some(k) => (
            format!(
                "Create an API-Schlüssel that may \"{}\" for this.",
                k.bezeichnung(Sprache::En)
            ),
            format!(
                "Leg dafür einen API-Schlüssel an, der „{}“ darf.",
                k.bezeichnung(Sprache::De)
            ),
        ),
        None => (
            "Create an API-Schlüssel with a Freigabeklasse for this.".to_string(),
            "Leg dafür einen API-Schlüssel mit einer Freigabeklasse an.".to_string(),
        ),
    };
    Error::new(
        Code::NotAllowed,
        format!(
            "this API-Schlüssel only reads: it has no Freigabeklasse ({})",
            entry.name
        ),
    )
    .de("Dieser API-Schlüssel darf nur lesen: er hat keine Freigabeklasse.")
    .next(next)
    .next_de(next_de)
}

/// The row of an API-Schlüssel the policy needs, in one read: its Freigabeklassen, whether it is
/// the grant of a connected app, and the team member who created it. Empty for an unknown key.
async fn schluessel(db: &mut PgConnection, id: Uuid) -> Result<(Vec<String>, bool, Option<Uuid>), Error> {
    Ok(sqlx::query_as(
        "select freigabeklassen, oauth_client_id is not null, erstellt_von from api_schluessel where id = $1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .unwrap_or_default())
}

/// The rights of a team member (a person, or the creator of a key) on the Mandant of the target,
/// as they are now; none for the Inhaber and outside a Mandant.
async fn rechte_von(db: &mut PgConnection, ersteller: Option<Uuid>, target: Target) -> Result<Option<Rechte>, Error> {
    match (ersteller, target) {
        (Some(account), Target::Mandant(m)) if !ist_inhaber(db, m.0, account).await? => {
            Ok(Some(zugriff_rechte(db, account).await?.unwrap_or_default()))
        }
        _ => Ok(None),
    }
}

fn not_found() -> Error {
    Error::new(Code::NotFound, "no such Mandant or Account").de("Diesen Mandanten oder Account gibt es nicht.")
}

// Internal: ADR 0030, prototype version 10 "team right Verwalten"
/// The rights of a team member. Seeing and working on the books (Belege, Buchungen, Rechnungen,
/// exports) is always part of a Zugriff; "Nur lesen" switches it off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Rechte {
    /// Everything the Inhaber does in bookkeeping and administration (Bankkonten, settings,
    /// Kategorien, Regeln, webhooks, imports, the team, own API-Schlüssel), except deleting the
    /// Mandant, transferring it, the Zugriff of the Inhaber and opening the Freigabe to further
    /// people. Not the Freigabe itself.
    #[serde(default)]
    pub verwalten: bool,
    /// "Darf Meldungen freigeben": its own explicit switch.
    #[serde(default)]
    #[serde(rename = "release")]
    pub freigabe: bool,
    /// "Sieht Lohn".
    #[serde(default)]
    pub lohn: bool,
    /// "Nur lesen" is in effect (not part of the payload).
    #[serde(skip)]
    pub nur_lesen: bool,
    /// The Zugriff is a Berater's (not part of the payload).
    #[serde(skip)]
    pub berater: bool,
}

impl Rechte {
    /// What an invitation grants unless it says otherwise: Verwalten on, the Freigabe off.
    pub const STANDARD: Rechte = Rechte {
        verwalten: true,
        freigabe: false,
        lohn: false,
        nur_lesen: false,
        berater: false,
    };
    pub const ALLE: Rechte = Rechte {
        verwalten: true,
        freigabe: true,
        lohn: true,
        nur_lesen: false,
        berater: false,
    };
    pub fn hat(&self, recht: &str) -> bool {
        // A Berater records a Prüfvermerk also under "Nur lesen": it changes nothing in the books.
        if recht == "berater" {
            return self.berater;
        }
        !self.nur_lesen
            && match recht {
                "bearbeiten" => true,
                "verwalten" => self.verwalten,
                "freigabe" => self.freigabe,
                "lohn" => self.lohn,
                _ => false,
            }
    }
}

/// Whether a Command or query belongs to payroll (crate decuma-lohn names them this way; its test
/// `befehle::tests` checks the registry against this rule).
pub fn ist_lohn(name: &str) -> bool {
    name.starts_with("lohn")
        || name.starts_with("payroll")
        || name.starts_with("elstam.")
        || name.starts_with("sv_meldung.")
        || name.starts_with("krankenkasse.")
        || name.starts_with("employee.")
        // Entries of the Command-Log keep the name of their day (ADR 0048).
        || name.starts_with("arbeitnehmer.")
        || name.starts_with("entgeltbescheinigung.")
        || name.starts_with("contribution_estimate.")
}

/// The capabilities an entry needs from a team member, all of them: `lohn` ("Sieht Lohn") for
/// every payroll entry, Commands and queries alike (Lohn 1, ADR 0040), and for a Command the
/// right of its class: `freigabe` for the class filing, `verwalten` for administration,
/// `bearbeiten` (the books) for everything else. The rights combine; none decides alone. What
/// stays the Inhaber's is marked `NUR_INHABER` and refused by the executor.
pub fn rechte_fuer(entry: &Entry) -> Vec<&'static str> {
    let mut r = vec![];
    if ist_lohn(entry.name) {
        r.push("lohn");
    }
    if entry.kind == Kind::Query {
        return r;
    }
    // A Prüfvermerk changes nothing in the books; a Berater can always record one,
    // nobody else.
    if entry.name.starts_with("pruefvermerk.") {
        r.push("berater");
        return r;
    }
    match entry.freigabeklasse {
        // Preparing an Einreichung is administration; its release and "eingereicht am" the Freigabe.
        Some(Freigabeklasse::Einreichung) if vorbereitung(entry) => r.push("verwalten"),
        Some(Freigabeklasse::Filing | Freigabeklasse::Einreichung) => r.push("freigabe"),
        Some(Freigabeklasse::Administration) => r.push("verwalten"),
        Some(_) => r.push("bearbeiten"),
        // Exports belong to the books.
        None if entry.name.contains("export") => r.push("bearbeiten"),
        None if entry.fuer_team => {}
        None => r.push("verwalten"),
    }
    r
}

/// A Command of class submission that only prepares an Einreichung (ADR 0052): no row of the
/// Freigaberichtlinie; its release and "eingereicht am" follow the row.
fn vorbereitung(entry: &Entry) -> bool {
    entry.freigabeklasse == Some(Freigabeklasse::Einreichung)
        && !(entry.name.ends_with(".release") || entry.name.ends_with(".mark_as_submitted"))
}

/// The active Zugriff of an Account on the Mandant of the transaction: (rights in effect). A
/// Berater never holds the Freigabe, whatever the stored switches say.
pub(crate) async fn zugriff_rechte(db: &mut PgConnection, account: Uuid) -> Result<Option<Rechte>, Error> {
    let row: Option<(serde_json::Value, bool, String)> =
        sqlx::query_as("select rechte, nur_lesen, art from zugriff where mitglied = $1 and zustand = 'erteilt'")
            .bind(account)
            .fetch_optional(db)
            .await?;
    Ok(row.map(|(r, nur_lesen, art)| {
        let r: Rechte = serde_json::from_value(r).unwrap_or_default();
        Rechte {
            nur_lesen,
            freigabe: r.freigabe && art != "berater",
            berater: art == "berater",
            ..r
        }
    }))
}

async fn ist_inhaber(db: &mut PgConnection, m: Uuid, account: Uuid) -> Result<bool, Error> {
    let inhaber: Option<Option<Uuid>> =
        sqlx::query_scalar("select inhaber_account_id from mandant where mandant_id = $1")
            .bind(m)
            .fetch_optional(db)
            .await?;
    Ok(inhaber.flatten() == Some(account))
}

fn recht_fehlt(recht: Option<&str>) -> Error {
    if recht == Some("berater") {
        return Error::new(
            Code::NotAllowed,
            "a Prüfvermerk is recorded by a Berater of the Mandant",
        )
        .de("Einen Prüfvermerk hält ein Berater des Mandanten fest.")
        .next("The Inhaber invites the reviewing person as Berater in Konto > Team.")
        .next_de("Der Inhaber lädt die prüfende Person unter Konto > Team als Berater ein.");
    }
    // Plain words: the right by the name the team screen gives it, never the Command (D-262).
    let (en, de) = match recht {
        Some(r) => {
            let (en, de) = match r {
                "lohn" => ("Sees payroll", "Sieht Lohn"),
                "freigabe" => ("May give the Freigabe for Meldungen", "Darf Meldungen freigeben"),
                "verwalten" => ("Manage", "Verwalten"),
                _ => ("Edit", "Bearbeiten"),
            };
            (
                format!("this needs the right \"{en}\", which your Zugriff does not include"),
                format!("Dafür braucht dein Zugriff das Recht „{de}“; er enthält es nicht."),
            )
        }
        None => (
            "only the Inhaber of the Mandant may do this".to_string(),
            "Das darf nur der Inhaber.".to_string(),
        ),
    };
    Error::new(Code::NotAllowed, en)
        .de(de)
        .next("Ask the Inhaber for the right.")
        .next_de("Bitte den Inhaber um das Recht.")
}

/// A team member may run the entry with these rights (`not_allowed` naming the capability).
fn recht_pruefen(entry: &Entry, rechte: &Rechte) -> Result<(), Error> {
    // "Nur lesen" switches off working, not seeing: a query keeps "Sieht Lohn".
    let rechte = Rechte {
        nur_lesen: rechte.nur_lesen && entry.kind == Kind::Command,
        ..*rechte
    };
    match rechte_fuer(entry).into_iter().find(|r| !rechte.hat(r)) {
        None => Ok(()),
        Some(r) => Err(recht_fehlt(Some(r))),
    }
}

/// The rights that limit an Actor on a Mandant: a team member's Zugriff, or that of the member who
/// created the API-Schlüssel (none when revoked), or those a Regel acts for
/// ([`eigentuemer_rechte`]), or those of the Account an Agent acts for (a team member's standard
/// rights without "Sieht Lohn" when it acts for none: fails closed; an Agent `without_payroll` holds
/// them minus "Sieht Lohn", the Inhaber's too). None when nothing limits it: the Inhaber, his keys,
/// Regeln and Agents, the installation.
async fn grenze(db: &mut PgConnection, actor: &Actor, target: Target) -> Result<Option<Rechte>, Error> {
    let account = match actor {
        Actor::Human { account_id } => Some(account_id.0),
        Actor::ApiSchluessel { id } if matches!(target, Target::Mandant(_)) => schluessel(db, *id).await?.2,
        Actor::Regel { id } if matches!(target, Target::Mandant(_)) => return regel_rechte(db, *id, target).await,
        Actor::Agent {
            on_behalf_of,
            without_payroll,
            ..
        } if matches!(target, Target::Mandant(_)) => {
            let rechte = match on_behalf_of {
                Some(a) => rechte_von(db, Some(a.0), target).await?,
                None => Some(Rechte::STANDARD),
            };
            return Ok(match (*without_payroll, rechte) {
                (false, r) => r,
                // The Inhaber's unlimited rights, all but payroll.
                (true, r) => Some(Rechte {
                    lohn: false,
                    ..r.unwrap_or(Rechte::ALLE)
                }),
            });
        }
        _ => None,
    };
    rechte_von(db, account, target).await
}

/// The rights of the people a Regel or a webhook acts for: the lesser of those who created it and
/// who changed it last (each a co-owner). None for the Inhaber alone; without a known creator a
/// team member's standard rights without "Sieht Lohn" (fails closed).
pub async fn eigentuemer_rechte(
    db: &mut PgConnection,
    erstellt_von: Option<Uuid>,
    geaendert_von: Option<Uuid>,
    target: Target,
) -> Result<Option<Rechte>, Error> {
    let Some(ersteller) = erstellt_von else {
        return Ok(Some(Rechte::STANDARD));
    };
    let a = rechte_von(db, Some(ersteller), target).await?;
    let b = match geaendert_von {
        Some(g) => rechte_von(db, Some(g), target).await?,
        None => None,
    };
    Ok(match (a, b) {
        (Some(a), Some(b)) => Some(Rechte {
            verwalten: a.verwalten && b.verwalten,
            freigabe: a.freigabe && b.freigabe,
            lohn: a.lohn && b.lohn,
            nur_lesen: a.nur_lesen || b.nur_lesen,
            berater: a.berater && b.berater,
        }),
        (a, b) => a.or(b),
    })
}

async fn regel_rechte(db: &mut PgConnection, regel: Uuid, target: Target) -> Result<Option<Rechte>, Error> {
    let (e, g): (Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("select erstellt_von, geaendert_von from regel where id = $1")
            .bind(regel)
            .fetch_optional(&mut *db)
            .await?
            .unwrap_or_default();
    eigentuemer_rechte(db, e, g, target).await
}

/// The Account the Actor of the context acts for, stored with what it creates or changes for
/// later (a Regel, a webhook): a person, the creator of an API-Schlüssel, or the Account an Agent
/// acts for; none otherwise. An Agent `without_payroll` sets up nothing that acts later: it would act
/// with the Account's rights, payroll included.
pub async fn handelnder(ctx: &mut Ctx) -> Result<Option<Uuid>, Error> {
    Ok(match ctx.actor.clone() {
        Actor::Agent {
            without_payroll: true, ..
        } => {
            return Err(Error::new(
                Code::NotAllowed,
                "an Agent running without payroll sets up no Regel or webhook",
            )
            .de("Ein Agent ohne Lohn richtet keine Regel und keinen Webhook ein.")
            .next("Ask a person of the Mandant to set it up.")
            .next_de("Bitte einen Menschen des Mandanten, es einzurichten."));
        }
        Actor::Human { account_id } => Some(account_id.0),
        Actor::ApiSchluessel { id } => schluessel(ctx.db(), id).await?.2,
        Actor::Agent { on_behalf_of, .. } => on_behalf_of.map(|a| a.0),
        _ => None,
    })
}

/// Whether the Actor of the context may see payroll ("Sieht Lohn"); "Nur lesen" keeps the view.
pub async fn sieht_lohn(ctx: &mut Ctx) -> Result<bool, Error> {
    let (actor, target) = (ctx.actor.clone(), ctx.target);
    sieht_lohn_fuer(ctx.db(), &actor, target).await
}

/// [`sieht_lohn`] for an Actor outside a Command (the download of an export).
pub async fn sieht_lohn_fuer(db: &mut PgConnection, actor: &Actor, target: Target) -> Result<bool, Error> {
    Ok(grenze(db, actor, target).await?.is_none_or(|r| r.lohn))
}

/// An export that holds every Buchung of a period (`datev.export`, `check.export`) is refused to an
/// Actor without "Sieht Lohn" when the period holds payroll: the receiver adds the rows up and
/// nothing in the format says that some are missing, so there is no such file in part. A period
/// without payroll rows exports complete.
pub async fn export_ohne_lohn_pruefen(
    ctx: &mut Ctx,
    betrieb: Uuid,
    von: chrono::NaiveDate,
    bis: chrono::NaiveDate,
) -> Result<(), Error> {
    let verborgen: Vec<Uuid> = lohn_verborgen(ctx).await?.into_keys().collect();
    if verborgen.is_empty() {
        return Ok(());
    }
    let lohn: bool = sqlx::query_scalar(
        "select exists(select 1 from buchung b where b.betrieb_id = $1 and b.datum between $2 and $3
           and (b.id = any($4) or exists (select 1 from buchung_beleg x where x.buchung_id = b.id and x.beleg_id = any($4))))",
    )
    .bind(betrieb)
    .bind(von)
    .bind(bis)
    .bind(&verborgen)
    .fetch_one(ctx.db())
    .await?;
    if !lohn {
        return Ok(());
    }
    Err(Error::new(
        Code::NotAllowed,
        "this period holds payroll Buchungen, which your Zugriff does not include (the right \"Sees payroll\"); without them the balances of the file would not add up, so it is not made in part",
    )
    .de("Dieser Zeitraum enthält Lohn-Buchungen; dein Zugriff enthält das Recht „Sieht Lohn“ nicht. Ohne sie gingen die Salden der Datei nicht auf, deshalb gibt es sie nicht in Teilen.")
    .next("Ask the Inhaber for this export or for the right, choose a period without payroll, or use the data export (mandant.export): it leaves payroll out and says so.")
    .next_de("Bitte den Inhaber um diesen Export oder um das Recht, wähle einen Zeitraum ohne Lohn oder nimm den Datenexport: Er lässt den Lohn weg und sagt es."))
}

/// A payroll row hidden from an Actor without "Sieht Lohn": its payroll month, its kind (`lauf`
/// for the Buchungen and the Eigenbeleg of a run, else the payment group: `nettolohn`,
/// `beitraege`, `lohnsteuer`, ...; `bank` for a Bankumsatz linked to one) and the payment day of
/// the month's run, the day its neutral line stands on.
#[derive(Clone, Debug)]
pub struct Lohnzeile {
    pub monat: chrono::NaiveDate,
    pub art: String,
    pub tag: chrono::NaiveDate,
}

/// The payroll rows the Actor of the context may not read one by one (ADR 0040); empty with
/// "Sieht Lohn". The one filter of every read and of every write by id of Buchungen, Belege and
/// Bankumsätze: the Buchungen of a payroll run, the payroll payments, their Stornos and
/// Korrekturen (transitively), the Eigenbelege of the runs, the Belege that belong to payroll
/// Buchungen only (no bank document), the cases that hold nothing else, and the Bankumsätze linked to
/// one of these Buchungen with the case of such a Bankumsatz and the Rückfragen of that case, and the
/// Rückfragen about a payroll Beleg.
/// Aggregates (Salden, reports) count them all. It hides, it never decides: what a Command stores is
/// made from all rows, whoever runs it.
pub async fn lohn_verborgen(ctx: &mut Ctx) -> Result<std::collections::BTreeMap<Uuid, Lohnzeile>, Error> {
    // Once per query (its transaction reads one state); a Command changes the books, so reads again.
    type Verborgen = std::collections::BTreeMap<Uuid, Lohnzeile>;
    if let Some(v) = ctx.memo::<Verborgen>("lohn_verborgen") {
        return Ok((*v).clone());
    }
    let (actor, target) = (ctx.actor.clone(), ctx.target);
    let v = lohn_verborgen_fuer(ctx.db(), &actor, target).await?;
    ctx.memo_put("lohn_verborgen".into(), v.clone());
    Ok(v)
}

/// [`lohn_verborgen`] for an Actor outside a Command (the webhook of a team member).
pub async fn lohn_verborgen_fuer(
    db: &mut PgConnection,
    actor: &Actor,
    target: Target,
) -> Result<std::collections::BTreeMap<Uuid, Lohnzeile>, Error> {
    if grenze(db, actor, target).await?.is_none_or(|r| r.lohn) {
        return Ok(Default::default());
    }
    lohn_zeilen(db).await
}

/// Every payroll row of the Mandant, whatever the Actor may see: the filter for a recipient
/// without "Sieht Lohn" whose rows are not read through a context (a webhook). Bank lines count
/// when linked to a payroll Buchung or when their other side is the account an employee's net
/// wages go to or went to (a debit or a credit, such as wages that came back; any IBAN stored for an
/// employee that is no own account, compared without spaces and case; also before it is linked).
pub async fn lohn_zeilen(db: &mut PgConnection) -> Result<std::collections::BTreeMap<Uuid, Lohnzeile>, Error> {
    let rows: Vec<(Uuid, chrono::NaiveDate, String, chrono::NaiveDate)> = sqlx::query_as(
        "with recursive l(id, monat, art) as (
           select unnest(buchungen), monat, 'lauf' from lohnlauf
           union all select buchung_id, monat, split_part(schluessel, '-', 1) from lohn_zahlung
         ), h(id, monat, art) as (
           select id, monat, art from l
           union
           select x.id, h.monat, h.art from h cross join lateral (
             select b.id from buchung b where b.storno_von = h.id
             union all select b.id from buchung b where b.korrektur_von = h.id) x
         ), u(id, monat) as (
           select z.umsatz_id, h.monat from zuordnung z join h on h.id = z.buchung_id
             where not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = z.id)
           union
           select b.id, date_trunc('month', b.buchungstag)::date from bankumsatz b
             where upper(replace(b.iban, ' ', '')) in
                   (select upper(replace(k.iban, ' ', '')) from arbeitnehmer_bankverbindung k where k.iban is not null
                    except select upper(replace(k.iban, ' ', '')) from bankkonto k where k.iban is not null)
         ), e(id, monat, art) as (
           select id, min(monat), min(art) from h group by id
         ), nur(id, monat, art) as (
           select bb.beleg_id, min(e.monat), min(e.art) from buchung_beleg bb left join e on e.id = bb.buchung_id
             where not exists (select 1 from bankumsatz v where v.beleg_id = bb.beleg_id)
             group by bb.beleg_id having bool_and(e.id is not null)
         ), teil(fall, lohn, monat, art) as (
           select b.vorgang_id, e.id is not null, e.monat, e.art from buchung b left join e on e.id = b.id
             where b.vorgang_id is not null
           union all
           select y.vorgang_id, n.id is not null, n.monat, n.art from beleg y
             left join (select id, monat, art from nur union select beleg_id, monat, 'lauf' from lohnlauf) n on n.id = y.id
             where y.vorgang_id is not null and not exists (select 1 from bankumsatz v where v.beleg_id = y.id)
         ), fall(id, monat, art) as (
           -- A case is payroll when everything in it is: its Buchungen and the Belege delivered to it.
           select fall, min(monat), min(art) from teil group by fall having bool_and(lohn)
         ), alle(id, monat, art) as (
           select id, monat, art from h
           union all select beleg_id, monat, 'lauf' from lohnlauf
           union all select id, monat, art from nur
           union all select id, monat, art from fall
           union all select id, monat, 'bank' from u
           union all select v.vorgang_id, u.monat, 'bank' from bankumsatz_vorgang v join u on u.id = v.umsatz_id
           union all select r.id, u.monat, 'bank' from rueckfrage r
             join bankumsatz_vorgang v on v.vorgang_id = r.vorgang_id join u on u.id = v.umsatz_id
           -- A question about a payroll Beleg (its reading), also in a case that holds more.
           union all select r.id, n.monat, n.art from rueckfrage r
             join (select id, monat, art from nur union all select beleg_id, monat, 'lauf' from lohnlauf) n
               on n.id::text = r.bezug->>'beleg_id'
         )
         select a.id, a.monat, a.art,
                coalesce((select max(r.lohnzahlung) from lohnlauf r where r.monat = a.monat), a.monat)
         from alle a",
    )
    .fetch_all(&mut *db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, monat, art, tag)| (id, Lohnzeile { monat, art, tag }))
        .collect())
}

/// The files that hold payroll: of payroll documents and of Belege of payroll (`ids`, the rows of
/// [`lohn_zeilen`]), once the Mandant has payroll (`hat_lohn`) every bank delivery and statement (it
/// also holds lines that became no Bankumsatz), the e-mails that brought one of these, and their
/// prepared copies. Not given out, nor exported, without "Sieht Lohn".
pub async fn lohn_dateien(
    db: &mut PgConnection,
    ids: &[Uuid],
    hat_lohn: bool,
) -> Result<std::collections::BTreeSet<Vec<u8>>, Error> {
    Ok(sqlx::query_scalar::<_, Vec<u8>>(
        "with b(id) as (
           select beleg_id from buchung_beleg where buchung_id = any($1)
           union select id from beleg where id = any($1)
           union select beleg_id from bankumsatz where $2
           union select beleg_id from belegdaten where $2 and felder->'belegart'->>'wert' = 'kontoauszug'
         ), nie(hash) as (
           select hash from lohn_dokument
           union select unnest(y.seiten) from beleg y join b on b.id = y.id
           union select unnest(e.seiten) from einlieferung e where $2 and (e.kanal = 'datei_import'
             or exists (select 1 from rueckfrage r where r.bezug->>'einlieferung_id' = e.id::text and r.bezug ? 'bankkonto_id'))
           union select unnest(e.seiten) from einlieferung e join beleg y on y.einlieferung_id = e.id
             join b on b.id = y.id where not exists (select 1 from beleg z where z.einlieferung_id = e.id and z.id not in (select id from b))
           union select m.datei from email_nachricht m where m.datei is not null
             and (m.beleg_ids && array(select id from b)
               or m.einlieferung_id in (select y.einlieferung_id from beleg y join b on b.id = y.id))
         )
         select hash from nie union select d.prepared_hash from datei d join nie on nie.hash = d.hash where d.prepared_hash is not null",
    )
    .bind(ids)
    .bind(hat_lohn)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect())
}

/// Refuses a file that holds payroll ([`lohn_dateien`]) to an Actor without "Sieht Lohn": one of
/// payroll itself does not exist, a bank statement, whose Beleg they see, says whom to ask.
pub async fn datei_pruefen(ctx: &mut Ctx, hash: &[u8]) -> Result<(), Error> {
    if sieht_lohn(ctx).await? {
        return Ok(());
    }
    let ids: Vec<Uuid> = lohn_verborgen(ctx).await?.into_keys().collect();
    dateien_pruefen(ctx.db(), &ids, &[hash.to_vec()]).await
}

/// The refusal of [`datei_pruefen`] for any of these files; `ids`: the hidden rows.
async fn dateien_pruefen(db: &mut PgConnection, ids: &[Uuid], hashes: &[Vec<u8>]) -> Result<(), Error> {
    let hat = hat_lohn(db).await?;
    let lohn = lohn_dateien(db, ids, hat).await?;
    let Some(hash) = hashes.iter().find(|h| lohn.contains(*h)) else {
        return Ok(());
    };
    let sichtbar: bool =
        sqlx::query_scalar("select exists(select 1 from beleg where $1 = any(seiten) and not id = any($2))")
            .bind(hash)
            .bind(ids)
            .fetch_one(&mut *db)
            .await?;
    if !sichtbar {
        return Err(Error::new(Code::NotFound, "no such file").de("Diese Datei gibt es nicht."));
    }
    Err(Error::new(
        Code::NotAllowed,
        "this document may hold payroll, which your Zugriff does not include (the right \"Sees payroll\")",
    )
    .de("Dieses Dokument kann Lohn enthalten; dein Zugriff enthält das Recht „Sieht Lohn“ nicht.")
    .next("Ask the Inhaber for the document or for the right; the lines of a bank statement are in bank_transaction.list.")
    .next_de("Bitte den Inhaber um das Dokument oder um das Recht; die Zeilen eines Kontoauszugs stehen bei den Bankumsätzen."))
}

/// The Belege ever read as a bank statement (also when a person changed the kind later), once the
/// Mandant has employees, and the questions their reading asked: what was read from one may hold
/// payroll lines, as its file does ([`lohn_dateien`]).
pub async fn auszuege(db: &mut PgConnection) -> Result<BTreeSet<Uuid>, Error> {
    Ok(sqlx::query_scalar(
        "with a(id) as (select beleg_id from belegdaten where felder->'belegart'->>'wert' = 'kontoauszug'
           and exists (select 1 from arbeitnehmer))
         select id from a
         union select r.id from a join beleg y on y.id = a.id join rueckfrage r on r.vorgang_id = y.vorgang_id and r.art = 'reading_question'",
    )
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect())
}

/// [`auszuege`] kept from the Actor of the context; empty with "Sieht Lohn". Once per query.
pub async fn auszuege_verborgen(ctx: &mut Ctx) -> Result<BTreeSet<Uuid>, Error> {
    if let Some(v) = ctx.memo::<BTreeSet<Uuid>>("auszuege_verborgen") {
        return Ok((*v).clone());
    }
    let v = if sieht_lohn(ctx).await? {
        BTreeSet::new()
    } else {
        auszuege(ctx.db()).await?
    };
    ctx.memo_put("auszuege_verborgen".into(), v.clone());
    Ok(v)
}

/// Whether a payload or result names one of [`auszuege`] as its Beleg or its question, anywhere in it.
pub fn nennt_auszug(v: &serde_json::Value, auszuege: &BTreeSet<Uuid>) -> bool {
    match v {
        _ if auszuege.is_empty() => false,
        serde_json::Value::Object(o) => {
            ["beleg_id", "question_id", "rueckfrage_id"].iter().any(|k| {
                o.get(*k)
                    .and_then(|x| x.as_str()?.parse().ok())
                    .is_some_and(|id: Uuid| auszuege.contains(&id))
            }) || o.values().any(|x| nennt_auszug(x, auszuege))
        }
        serde_json::Value::Array(a) => a.iter().any(|x| nennt_auszug(x, auszuege)),
        _ => false,
    }
}

/// Whether an Event is kept from a recipient without "Sieht Lohn": it names a payroll row, or tells
/// what the reading of a bank statement reported. One that holds the ids of a statement only stays.
pub fn ereignis_verborgen(
    payload: &serde_json::Value,
    verborgen: &std::collections::BTreeMap<Uuid, Lohnzeile>,
    auszuege: &BTreeSet<Uuid>,
) -> bool {
    nennt(payload, verborgen) || (payload.get("outcome").is_some() && nennt_auszug(payload, auszuege))
}

/// Whether a stored payload or result holds, anywhere, the Belegdaten of a bank statement.
pub fn kontoauszug_darin(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Object(o) => {
            o.get("belegart")
                .is_some_and(|b| b == "kontoauszug" || b["wert"] == "kontoauszug")
                || o.values().any(kontoauszug_darin)
        }
        serde_json::Value::Array(a) => a.iter().any(kontoauszug_darin),
        _ => false,
    }
}

/// Whether the Mandant has (or had) employees.
async fn hat_lohn(db: &mut PgConnection) -> Result<bool, Error> {
    Ok(sqlx::query_scalar("select exists(select 1 from arbeitnehmer)")
        .fetch_one(&mut *db)
        .await?)
}

/// The accounts stored for employees, now or earlier (without spaces, upper case), any movement of
/// which is payroll; empty with "Sieht Lohn". For a bank line that is no Bankumsatz yet (held back by an
/// import): the part of [`lohn_verborgen`] that can judge it already.
pub async fn lohn_ibans_verborgen(ctx: &mut Ctx) -> Result<std::collections::BTreeSet<String>, Error> {
    if sieht_lohn(ctx).await? {
        return Ok(Default::default());
    }
    Ok(sqlx::query_scalar::<_, String>(
        "select upper(replace(iban, ' ', '')) from arbeitnehmer_bankverbindung where iban is not null
         except select upper(replace(iban, ' ', '')) from bankkonto where iban is not null",
    )
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .collect())
}

/// The repeated answer of such an export is the stored file: only with "Sieht Lohn", because whether
/// its period held payroll is not told by it. The export itself only reads, so running it anew
/// costs nothing.
pub async fn export_wiederholt(ctx: &mut Ctx, out: serde_json::Value) -> Result<serde_json::Value, Error> {
    if sieht_lohn(ctx).await? {
        return Ok(out);
    }
    Err(Error::new(
        Code::NotAllowed,
        "the file of the first request may hold payroll, which your Zugriff does not include (the right \"Sees payroll\")",
    )
    .de("Die Datei der ersten Anfrage kann Lohn enthalten; dein Zugriff enthält das Recht „Sieht Lohn“ nicht.")
    .next("Run the export again with a new idempotency key.")
    .next_de("Starte den Export neu, mit einem neuen Idempotency-Key."))
}

fn uuids(v: &serde_json::Value, f: &mut impl FnMut(Uuid) -> bool) -> bool {
    match v {
        serde_json::Value::String(s) => s.parse::<Uuid>().is_ok_and(f),
        serde_json::Value::Array(a) => a.iter().any(|x| uuids(x, f)),
        serde_json::Value::Object(o) => o.values().any(|x| uuids(x, f)),
        _ => false,
    }
}

/// Whether a payload or result names (in any string, spaces and case aside) one of these accounts
/// ([`lohn_ibans_verborgen`]): a bank line paying an employee that has no id in it.
pub fn nennt_iban(v: &serde_json::Value, ibans: &std::collections::BTreeSet<String>) -> bool {
    match v {
        _ if ibans.is_empty() => false,
        serde_json::Value::String(s) => {
            let s: String = s
                .chars()
                .filter(|c| !c.is_whitespace())
                .flat_map(char::to_uppercase)
                .collect();
            ibans.iter().any(|i| s.contains(i))
        }
        serde_json::Value::Array(a) => a.iter().any(|x| nennt_iban(x, ibans)),
        serde_json::Value::Object(o) => o.values().any(|x| nennt_iban(x, ibans)),
        _ => false,
    }
}

fn nennt_ids(v: &serde_json::Value) -> bool {
    uuids(v, &mut |_| true)
}

/// Whether a payload, result or Event names (any id anywhere in it) a hidden payroll row.
pub fn nennt(v: &serde_json::Value, verborgen: &std::collections::BTreeMap<Uuid, Lohnzeile>) -> bool {
    !verborgen.is_empty() && uuids(v, &mut |i| verborgen.contains_key(&i))
}

/// Whether the payload of a Command a Regel, confirmation or log entry names is payroll: of a
/// payroll Command, or naming a hidden payroll row.
pub fn lohnvorlage(
    command: &str,
    payload: &serde_json::Value,
    verborgen: &std::collections::BTreeMap<Uuid, Lohnzeile>,
) -> bool {
    ist_lohn(command) || nennt(payload, verborgen)
}

/// A stored payload or result without the payroll templates in it (`{command, payload}` anywhere,
/// see [`lohnvorlage`]), unless the Actor of the context has "Sieht Lohn".
pub async fn ohne_lohnvorlagen(ctx: &mut Ctx, mut v: serde_json::Value) -> Result<serde_json::Value, Error> {
    fn leeren(v: &mut serde_json::Value, verborgen: &std::collections::BTreeMap<Uuid, Lohnzeile>) {
        match v {
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| leeren(x, verborgen)),
            serde_json::Value::Object(o) => {
                if let (Some(c), Some(p)) = (o.get("command").and_then(|c| c.as_str()), o.get("payload"))
                    && lohnvorlage(c, p, verborgen)
                {
                    o.insert("payload".into(), serde_json::Value::Null);
                }
                o.values_mut().for_each(|x| leeren(x, verborgen));
            }
            _ => {}
        }
    }
    if !sieht_lohn(ctx).await? {
        let verborgen = lohn_verborgen(ctx).await?;
        leeren(&mut v, &verborgen);
    }
    Ok(v)
}

/// A stored result without the list entries that name a payroll row, unless the Actor of the
/// context has "Sieht Lohn".
pub async fn ohne_lohnzeilen(ctx: &mut Ctx, mut v: serde_json::Value) -> Result<serde_json::Value, Error> {
    fn weg(v: &mut serde_json::Value, verborgen: &std::collections::BTreeMap<Uuid, Lohnzeile>) {
        match v {
            serde_json::Value::Array(a) => {
                a.retain(|x| !nennt(x, verborgen));
                a.iter_mut().for_each(|x| weg(x, verborgen));
            }
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| weg(x, verborgen)),
            _ => {}
        }
    }
    let verborgen = lohn_verborgen(ctx).await?;
    if !verborgen.is_empty() {
        weg(&mut v, &verborgen);
    }
    Ok(v)
}

/// The file hashes (SHA-256, hex) in a payload.
fn hashes(v: &serde_json::Value, out: &mut Vec<Vec<u8>>) {
    match v {
        serde_json::Value::String(s) if s.len() == 64 => out.extend(hex::decode(s).ok()),
        serde_json::Value::Array(a) => a.iter().for_each(|x| hashes(x, out)),
        serde_json::Value::Object(o) => o.values().for_each(|x| hashes(x, out)),
        _ => {}
    }
}

/// For a team member without "Sieht Lohn": a payload naming a hidden payroll row (any id in it)
/// is refused as `not_found`, as its read is, and one naming a file kept from them (any hash in it)
/// as `file.get` refuses it; every Command taking a Buchung, Beleg or Bankumsatz by id, or a stored
/// file, passes here (step 4 of the executor).
async fn lohn_ids_pruefen(
    db: &mut PgConnection,
    actor: &Actor,
    target: Target,
    payload: &serde_json::Value,
) -> Result<(), Error> {
    let mut dateien = vec![];
    hashes(payload, &mut dateien);
    if dateien.is_empty() && !nennt_ids(payload) {
        return Ok(());
    }
    let v = lohn_verborgen_fuer(db, actor, target).await?;
    if nennt(payload, &v) {
        return Err(Error::new(Code::NotFound, "no such object").de("Das gibt es nicht."));
    }
    if dateien.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = v.into_keys().collect();
    dateien_pruefen(db, &ids, &dateien).await
}

/// Whether the Actor of the context may give a Freigabe: a human of the Mandant who is the
/// Inhaber or holds "Darf Meldungen freigeben".
pub async fn darf_freigeben(ctx: &mut Ctx) -> Result<bool, Error> {
    if !matches!(ctx.actor, Actor::Human { .. }) {
        return Ok(false);
    }
    let (actor, target) = (ctx.actor.clone(), ctx.target);
    Ok(grenze(ctx.db(), &actor, target)
        .await?
        .is_none_or(|r| r.hat("freigabe")))
}

/// Whether the Actor of the context could run the entry itself (`not_allowed` naming the
/// capability): what a team member sets up to run later (a Regel) stays within their rights.
pub async fn im_rahmen(ctx: &mut Ctx, entry: &Entry, payload: &serde_json::Value) -> Result<(), Error> {
    let (actor, target) = (ctx.actor.clone(), ctx.target);
    match grenze(ctx.db(), &actor, target).await? {
        Some(rechte) => {
            recht_pruefen(entry, &rechte)?;
            // Nor a payroll row it names, without "Sieht Lohn" (as its own Command).
            if !rechte.lohn {
                lohn_ids_pruefen(ctx.db(), &actor, target, payload).await?;
            }
            Ok(())
        }
        None => Ok(()),
    }
}

/// Values of the condition of a Freigaberichtlinie row: the amount of the Command and its name.
pub const POLICY_FELDER: &[(&str, Feldtyp)] = &[("betrag", Feldtyp::Betrag), ("command", Feldtyp::Text)];

/// Whether the Mandant narrowed the Agent column of `klasse` for this Command (a cell a person set
/// that asks, or whose condition does not hold for the payload): what a program does alone under a
/// standing setting of the Mandant stops there (ADR 0062). The shipped default narrows nothing.
pub async fn agent_narrowed(
    db: &mut PgConnection,
    klasse: Freigabeklasse,
    entry: &Entry,
    payload: &serde_json::Value,
) -> Result<bool, Error> {
    let own: bool = sqlx::query_scalar(
        "select exists(select 1 from freigaberichtlinie
           where actor_kind = 'agent' and actor_id is null and freigabeklasse = $1 and own)",
    )
    .bind(klasse_str(klasse))
    .fetch_one(&mut *db)
    .await?;
    Ok(own
        && !matches!(
            zeile(db, "agent", None, klasse, entry, payload).await?,
            Some(Decision::Allow)
        ))
}

async fn zeile(
    db: &mut PgConnection,
    kind: &str,
    id: Option<Uuid>,
    klasse: Freigabeklasse,
    entry: &Entry,
    payload: &serde_json::Value,
) -> Result<Option<Decision>, Error> {
    let row: Option<(String, Option<serde_json::Value>)> = sqlx::query_as(
        "select entscheidung, bedingung from freigaberichtlinie
         where freigabeklasse = $3 and ((actor_id = $2) or (actor_id is null and actor_kind = $1))
         order by actor_id nulls last limit 1",
    )
    .bind(kind)
    .bind(id)
    .bind(klasse_str(klasse))
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(entscheidung, bedingung)| {
        let gilt = match bedingung.map(serde_json::from_value::<Bedingung>) {
            None => true,
            Some(Ok(b)) => {
                let betrag = (entry.betrag)(payload);
                // A condition on the amount never holds for a Command without one, also not
                // under `nicht` or `eines` (where a missing value would make it true): it asks.
                if betrag.is_none() && b.nennt("betrag") {
                    false
                } else {
                    let mut w = serde_json::Map::new();
                    if let Some(betrag) = betrag {
                        w.insert("betrag".into(), betrag.to_string().into());
                    }
                    w.insert("command".into(), entry.name.into());
                    b.gilt(&w, POLICY_FELDER)
                }
            }
            Some(Err(_)) => false,
        };
        // `freigabe` (class filing only) allows as well, and also the Freigabe itself (D-260).
        if (entscheidung == "allow" || entscheidung == "freigabe") && gilt {
            Decision::Allow
        } else {
            Decision::AskHuman
        }
    }))
}

impl Policy for Richtlinie {
    fn admit<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<Access, Error>> {
        Box::pin(async move {
            match (actor, target) {
                (Actor::Human { account_id }, Target::Mandant(m)) => {
                    if ist_inhaber(db, m.0, account_id.0).await? {
                        return Ok(Access::Inhaber);
                    }
                    // A Zugriff in state erteilt; a revoked one answers like a Mandant that does
                    // not exist.
                    match zugriff_rechte(db, account_id.0).await? {
                        Some(r) => Ok(Access::Zugriff {
                            freigabe: r.hat("freigabe"),
                            verwalten: r.hat("verwalten"),
                        }),
                        None => Err(not_found()),
                    }
                }
                (Actor::Human { account_id }, Target::Account(a)) if *account_id == a => Ok(Access::Inhaber),
                // Only authentication sets this pair: the key's creator (KONTO_MIT_SCHLUESSEL).
                (Actor::ApiSchluessel { .. }, Target::Account(_)) => Ok(Access::Other),
                (Actor::ApiSchluessel { id }, Target::Mandant(_)) => {
                    // The row is visible only under the key's own Mandant.
                    if key_klassen(db, *id).await?.is_some() {
                        Ok(Access::Other)
                    } else {
                        Err(not_found())
                    }
                }
                (Actor::Regel { .. } | Actor::Agent { on_behalf_of: None, .. }, Target::Mandant(_)) => {
                    Ok(Access::Other)
                }
                // An Agent enters only where the Account it acts for does (its rights: `grenze`).
                (
                    Actor::Agent {
                        on_behalf_of: Some(a), ..
                    },
                    Target::Mandant(m),
                ) => {
                    if ist_inhaber(db, m.0, a.0).await? || zugriff_rechte(db, a.0).await?.is_some() {
                        Ok(Access::Other)
                    } else {
                        Err(not_found())
                    }
                }
                (Actor::System { .. }, _) => Ok(Access::Other),
                (Actor::Anonymous, Target::Account(_) | Target::Installation) => Ok(Access::Other),
                (_, Target::Installation) => Ok(Access::Other),
                _ => Err(not_found()),
            }
        })
    }

    fn abfrage_erlaubt<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entry: &'a Entry,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async move {
            if matches!((actor, target), (Actor::ApiSchluessel { .. }, Target::Account(_)))
                && !KONTO_MIT_SCHLUESSEL.contains(&entry.name)
            {
                return Err(nur_mit_sitzung(entry));
            }
            match grenze(db, actor, target).await? {
                Some(rechte) => recht_pruefen(entry, &rechte),
                None => Ok(()),
            }
        })
    }

    fn decide<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entry: &'a Entry,
        payload: &'a serde_json::Value,
        _origin: Option<&'a decuma_commands::Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        Box::pin(async move {
            let (kind, id) = match actor {
                Actor::Human { account_id } => {
                    let Target::Mandant(m) = target else {
                        return Ok(Decision::Allow);
                    };
                    let inhaber = ist_inhaber(db, m.0, account_id.0).await?;
                    if !self.rechtstexte.is_empty() && !OHNE_RECHTSTEXTE.contains(&entry.name) {
                        let geschaeftlich = inhaber && crate::rechtstexte::geschaeftlich(db, m.0).await?;
                        let offen =
                            crate::rechtstexte::offen(db, &self.rechtstexte, *account_id, geschaeftlich).await?;
                        if !offen.is_empty() {
                            return Err(crate::rechtstexte::offen_fehler(&offen));
                        }
                    }
                    if inhaber {
                        return Ok(Decision::Allow);
                    }
                    let Some(rechte) = zugriff_rechte(db, account_id.0).await? else {
                        return Err(not_found());
                    };
                    recht_pruefen(entry, &rechte)?;
                    if !rechte.lohn {
                        lohn_ids_pruefen(db, actor, target, payload).await?;
                    }
                    // The team member column: without a row, the capabilities decide.
                    return Ok(match entry.freigabeklasse {
                        Some(k) => zeile(db, "teammitglied", None, k, entry, payload)
                            .await?
                            .unwrap_or(Decision::Allow),
                        None => Decision::Allow,
                    });
                }
                // The installation's own jobs and verified provider webhooks; "human Inhaber only"
                // still refuses them (checked by the executor before the policy).
                Actor::System { .. } => return Ok(Decision::Allow),
                Actor::Anonymous => {
                    return Ok(if entry.public {
                        Decision::Allow
                    } else {
                        Decision::AskHuman
                    });
                }
                Actor::ApiSchluessel { .. } if matches!(target, Target::Account(_)) => {
                    return Err(nur_mit_sitzung(entry));
                }
                Actor::ApiSchluessel { id } => ("api_schluessel", *id),
                Actor::Regel { id } => ("regel", *id),
                Actor::Agent { id, .. } => ("agent", *id),
            };
            // Least privilege (ADR 0047): a key without Freigabeklassen (also the grant of an app
            // connected read only, ADR 0046) runs no Command at all; queries do not come here.
            let mut klassen = vec![];
            if kind == "api_schluessel" {
                let (ks, app, ersteller) = schluessel(db, id).await?;
                // An export only reads (READ_ONLY, no Freigabeklasse).
                if ks.is_empty() && !entry.read_only {
                    return Err(nur_lesen(app, entry));
                }
                klassen = ks;
                // A key a team member created acts within that member's capabilities as they are.
                if let Some(rechte) = rechte_von(db, ersteller, target).await? {
                    recht_pruefen(entry, &rechte)?;
                    if !rechte.lohn {
                        lohn_ids_pruefen(db, actor, target, payload).await?;
                    }
                }
            }
            // A Regel acts within the rights of those it acts for, as a key does; an Agent within those
            // of the Account it acts for.
            let rechte = match kind {
                "regel" => regel_rechte(db, id, target).await?,
                "agent" => grenze(db, actor, target).await?,
                _ => None,
            };
            if let Some(rechte) = rechte {
                recht_pruefen(entry, &rechte)?;
                if !rechte.lohn {
                    lohn_ids_pruefen(db, actor, target, payload).await?;
                }
            }
            // A key runs only the Commands of its classes (ADR 0052): one without a class is a
            // person's or the installation's (or an export, allowed above); a Regel or the Agent asks.
            let Some(klasse) = entry.freigabeklasse else {
                return if kind == "api_schluessel" && !entry.read_only {
                    Err(Error::new(Code::NotAllowed, "only a person runs this Command")
                        .de("Diesen Befehl führt nur ein Mensch aus.")
                        .with_reason(entry)
                        .next("Ask a person of the Mandant to do it in the app.")
                        .next_de("Bitte einen Menschen des Mandanten, es in der App zu tun."))
                } else if kind == "api_schluessel" {
                    Ok(Decision::Allow)
                } else {
                    Ok(Decision::AskHuman)
                };
            };
            // The cell Regel of Sammelkorrektur is fixed: a Regel never takes back Regeln.
            if kind == "regel" && klasse == Freigabeklasse::Sammelkorrektur {
                return Err(Error::new(Code::NotAllowed, "a Regel never runs a Sammelkorrektur")
                    .de("Eine Regel führt nie eine Sammelkorrektur aus."));
            }
            // Nor does a Regel ever release or file an Einreichung.
            if kind == "regel" && klasse == Freigabeklasse::Einreichung {
                return Err(Error::new(Code::NotAllowed, "a Regel never releases an Einreichung")
                    .de("Eine Regel gibt nie eine Einreichung frei."));
            }
            if kind == "api_schluessel" && !in_klassen(&klassen, klasse) {
                return Err(
                    Error::new(Code::NotAllowed, "outside the Freigabeklassen of this API-Schlüssel")
                        .de("Das liegt außerhalb der Freigabeklassen dieses API-Schlüssels.")
                        .next(format!(
                            "Use an API-Schlüssel that may \"{}\".",
                            klasse.bezeichnung(Sprache::En)
                        ))
                        .next_de(format!(
                            "Nimm einen API-Schlüssel, der „{}“ darf.",
                            klasse.bezeichnung(Sprache::De)
                        )),
                );
            }
            if kind == "agent" && matches!(klasse, Freigabeklasse::Money | Freigabeklasse::ExternalCommunication) {
                return Ok(Decision::AskHuman);
            }
            if kind == "agent" && AGENT_DARF.contains(&entry.name) {
                return Ok(Decision::Allow);
            }
            // Administration and preparing an Einreichung have no cell: within its class a key runs
            // it, a Regel or the Agent asks.
            if klasse == Freigabeklasse::Administration || vorbereitung(entry) {
                return Ok(if kind == "api_schluessel" {
                    Decision::Allow
                } else {
                    Decision::AskHuman
                });
            }
            Ok(zeile(db, kind, Some(id), klasse, entry, payload)
                .await?
                .unwrap_or(Decision::AskHuman))
        })
    }

    /// The open installation counts nothing.
    fn limit<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }

    fn freigabe_ohne_menschen<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        _target: Target,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async move {
            let (kind, id) = match actor {
                Actor::ApiSchluessel { id } => ("api_schluessel", *id),
                Actor::Regel { id } => ("regel", *id),
                Actor::Agent { id, .. } => ("agent", *id),
                _ => return Ok(false),
            };
            // The row "Freigabe": entscheidung `freigabe` in the Freigabeklasse filing. The
            // shipped policy has none and no Command of the open layer writes one.
            Ok(sqlx::query_scalar(
                "select exists(select 1 from freigaberichtlinie where freigabeklasse = 'filing'
                   and entscheidung = 'freigabe' and ((actor_id = $2) or (actor_id is null and actor_kind = $1)))",
            )
            .bind(kind)
            .bind(id)
            .fetch_one(db)
            .await?)
        })
    }

    fn delegate<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<Option<decuma_commands::Delegate>, Error>> {
        Box::pin(crate::delegation::delegate(db, actor, target))
    }

    fn standing_approval<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(crate::delegation::standing_approval(db, actor, target))
    }

    /// As `event.poll` decides: without "Sieht Lohn" no Event naming a payroll row or telling what
    /// was read from a bank statement.
    fn event_visible<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        payload: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async move {
            if sieht_lohn_fuer(db, actor, target).await? {
                return Ok(true);
            }
            let (v, a) = (lohn_zeilen(db).await?, auszuege(db).await?);
            Ok(!ereignis_verborgen(payload, &v, &a))
        })
    }

    fn visible<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entries: Vec<&'a Entry>,
    ) -> BoxFuture<'a, Vec<&'static str>> {
        Box::pin(async move {
            // Read once per list: a key's row and its creator's rights, or a person's Zugriff.
            let (klassen, grenze) = match actor {
                Actor::ApiSchluessel { id } => {
                    let (ks, _, ersteller) = schluessel(db, *id).await.unwrap_or_default();
                    (Some(ks), rechte_von(db, ersteller, target).await.ok().flatten())
                }
                _ => (None, grenze(db, actor, target).await.ok().flatten()),
            };
            let access = self.admit(db, actor, target).await.ok();
            entries
                .into_iter()
                .filter(|e| {
                    // Within the rights that limit the Actor, as decide checks them: a team
                    // member's, a key's creator's as they are now, those a Regel or an Agent acts for.
                    if grenze.is_some_and(|r| recht_pruefen(e, &r).is_err()) {
                        return false;
                    }
                    // "Human Inhaber only" as the executor checks it: never a program.
                    if e.human_inhaber_only && !access.is_some_and(|a| a.human_inhaber_only_passes(actor, e)) {
                        return false;
                    }
                    // FUER_TEAM Commands are for persons (their handlers refuse programs).
                    if e.fuer_team && !matches!(actor, Actor::Human { .. }) {
                        return false;
                    }
                    if !e.run_by.admits(actor) {
                        return false;
                    }
                    // A key lists what it can run: the exports and the Commands of its classes
                    // (ADR 0047, 0052).
                    match &klassen {
                        Some(ks) if e.kind == Kind::Command => {
                            e.read_only || e.freigabeklasse.is_some_and(|k| in_klassen(ks, k))
                        }
                        _ => true,
                    }
                })
                .map(|e| e.name)
                .collect()
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Regel {
    /// api_schluessel, regel, agent or teammitglied; a human Inhaber is always allowed.
    pub actor_kind: String,
    /// A specific Actor of that kind; none means every Actor of the kind.
    #[serde(default)]
    pub actor_id: Option<Uuid>,
    #[serde(rename = "approval_class")]
    pub freigabeklasse: Freigabeklasse,
    /// allow or ask.
    pub entscheidung: String,
    /// The row decides only when this holds (fields `betrag`, `command`); otherwise it asks.
    #[serde(default)]
    #[serde(rename = "condition")]
    pub bedingung: Option<Bedingung>,
}

pub use decuma_commands::chain::Leer;

async fn zeilen(ctx: &mut Ctx) -> Result<Vec<Regel>, Error> {
    zeilen_von(ctx, true).await
}

/// The rows; without `own`, only those of the shipped default (none a person wrote).
async fn zeilen_von(ctx: &mut Ctx, own: bool) -> Result<Vec<Regel>, Error> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(String, Option<Uuid>, String, String, Option<serde_json::Value>)> = sqlx::query_as(
        "select actor_kind, actor_id, freigabeklasse, entscheidung, bedingung from freigaberichtlinie
         where $1 or not own order by actor_kind, actor_id nulls first, freigabeklasse",
    )
    .bind(own)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|(actor_kind, actor_id, k, entscheidung, b)| {
            Ok(Regel {
                actor_kind,
                actor_id,
                freigabeklasse: serde_json::from_value(serde_json::Value::String(k)).map_err(crate::internal)?,
                entscheidung,
                bedingung: b.map(serde_json::from_value).transpose().map_err(crate::internal)?,
            })
        })
        .collect()
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "approval_policy.get";
    const DESCRIPTION: &'static str = "Read the Freigaberichtlinie of the Mandant: which Actor may do what alone.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Regel>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Regel>, Error> {
        zeilen(ctx).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RichtlinieSetzenPayload")]
#[serde(deny_unknown_fields)]
pub struct SetzenPayload {
    /// The complete new policy; it replaces the rows (allow or ask; the Freigabe itself stays
    /// with a human of the Mandant whatever a row of filing says).
    #[serde(rename = "rules")]
    pub regeln: Vec<Regel>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gesetzt {
    #[serde(rename = "rules")]
    pub regeln: usize,
}

fn fest() -> Error {
    Error::new(
        Code::Validation,
        "the rows of Freigabeklasse filing are fixed: only a human of the Mandant gives a Freigabe",
    )
    .de("Die Zeile Übermittlung ist fest: nur ein Mensch gibt eine Freigabe.")
    .next("Leave the rows of filing out; they cannot be changed.")
    .next_de("Lass die Zeile Übermittlung weg; sie lässt sich nicht ändern.")
}

fn nie() -> Error {
    Error::new(
        Code::Validation,
        "the cell Regel of Sammelkorrektur and Einreichung is fixed: a Regel never takes back Regeln and never releases an Einreichung",
    )
    .de("Die Zelle Regel der Sammelkorrektur und der Einreichung ist fest: eine Regel nimmt nie Regeln zurück und gibt nie eine Einreichung frei.")
    .next("Leave this cell out; it cannot be changed.")
    .next_de("Lass diese Zelle weg; sie lässt sich nicht ändern.")
}

/// Deciding for the person has one settable cell: the column API-Schlüssel. A Regel never decides
/// for the person, the Agent proposes a card, a team member is a person (D-381, D-414).
fn decision_fest() -> Error {
    Error::new(
        Code::Validation,
        "the row decision is set only in the column API-Schlüssel: a Regel never decides for the person, the Agent proposes",
    )
    .de("Die Zeile Entscheidungen wird nur in der Spalte API-Schlüssel gesetzt: eine Regel entscheidet nie für die Person, der Agent schlägt vor.")
    .next("Set the cell of the column api_schluessel.")
    .next_de("Setze die Zelle der Spalte API-Schlüssel.")
}

fn regel_pruefen(r: &Regel) -> Result<(), Error> {
    if !["api_schluessel", "regel", "agent", "teammitglied"].contains(&r.actor_kind.as_str()) {
        return Err(Error::new(
            Code::Validation,
            "actor_kind is api_schluessel, regel, agent or teammitglied",
        )
        .de("Die Art des Akteurs ist api_schluessel, regel, agent oder teammitglied."));
    }
    if r.actor_kind == "regel"
        && matches!(
            r.freigabeklasse,
            Freigabeklasse::Sammelkorrektur | Freigabeklasse::Einreichung
        )
    {
        return Err(nie());
    }
    if r.freigabeklasse == Freigabeklasse::Decision && r.actor_kind != "api_schluessel" {
        return Err(decision_fest());
    }
    if r.freigabeklasse == Freigabeklasse::Administration {
        return Err(Error::new(
            Code::Validation,
            "administration has no row: a key with the class runs it, a Regel or the Agent asks",
        )
        .de("Verwaltung hat keine Zeile: ein Schlüssel mit der Klasse führt sie aus, eine Regel oder der Agent fragt nach.")
        .next("Leave the rows of administration out.")
        .next_de("Lass die Zeilen der Verwaltung weg."));
    }
    if !["allow", "ask"].contains(&r.entscheidung.as_str()) {
        return Err(Error::new(Code::Validation, "entscheidung is allow or ask")
            .de("Die Entscheidung ist allow (erlauben) oder ask (nachfragen)."));
    }
    if let Some(b) = &r.bedingung {
        b.pruefen(POLICY_FELDER)?;
    }
    Ok(())
}

/// Replaces the rows; a row `freigabe` (D-260) is data no Command writes and stays. Every row is
/// the Mandant's own (`own`) but one that is exactly a row of the shipped default still unchanged;
/// the row at `zelle` a person set as one cell, which is the Mandant's own whatever it says (an
/// explicit "fragt nach" is no default).
async fn schreiben(ctx: &mut Ctx, regeln: &[Regel], zelle: Option<usize>) -> Result<(), Error> {
    let mandant = ctx.target.id();
    let default: Vec<serde_json::Value> = zeilen_von(ctx, false)
        .await?
        .iter()
        .map(|r| serde_json::to_value(r).expect("serialises"))
        .collect();
    sqlx::query("delete from freigaberichtlinie where entscheidung <> 'freigabe'")
        .execute(ctx.db())
        .await?;
    for (i, r) in regeln.iter().enumerate() {
        let own = zelle == Some(i) || !default.contains(&serde_json::to_value(r).expect("serialises"));
        sqlx::query(
            "insert into freigaberichtlinie (mandant_id, id, actor_kind, actor_id, freigabeklasse, entscheidung, bedingung, own)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(mandant)
        .bind(Uuid::new_v4())
        .bind(&r.actor_kind)
        .bind(r.actor_id)
        .bind(klasse_str(r.freigabeklasse))
        .bind(&r.entscheidung)
        .bind(r.bedingung.as_ref().map(|b| serde_json::to_value(b).expect("serialises")))
        .bind(own)
        .execute(ctx.db())
        .await
        .map_err(|e| {
            // The database's text names relations and constraints: it stays in the server log.
            tracing::warn!(error = %e, "approval policy row");
            Error::new(Code::Validation, "a row is duplicated or not valid").de("Diese Zeile ist doppelt oder ungültig.")
        })?;
    }
    Ok(())
}

/// Why no program changes the Freigaberichtlinie: it sets what programs may do alone.
const LIMITS: (&str, &str) = (
    "the Freigaberichtlinie sets what programs may do alone, and no program changes its own limits",
    "die Freigaberichtlinie legt fest, was Programme allein tun dürfen, und kein Programm ändert seine eigenen Grenzen.",
);

pub struct Setzen;

impl Command for Setzen {
    const NAME: &'static str = "approval_policy.set";
    const DESCRIPTION: &'static str = "Replace the Freigaberichtlinie of the Mandant (Inhaber only); the Freigabe of a Meldung stays with a human of the Mandant. Run by a person only: the Freigaberichtlinie sets what programs may do alone, and no program changes its own limits.";
    const HUMAN_INHABER_ONLY: bool = true;
    // Not Verwalten: what a program may do alone is the Inhaber's to set.
    const NUR_INHABER: bool = true;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(LIMITS);
    type Payload = SetzenPayload;
    type Output = Gesetzt;
    async fn handle(p: SetzenPayload, ctx: &mut Ctx) -> Result<Gesetzt, Error> {
        p.regeln.iter().try_for_each(regel_pruefen)?;
        // A person with Verwalten changes every row but those of Meldungen.
        let (actor, target) = (ctx.actor.clone(), ctx.target);
        if grenze(ctx.db(), &actor, target).await?.is_some() {
            let filing = |rs: &[Regel]| {
                let mut v: Vec<String> = rs
                    .iter()
                    .filter(|r| r.freigabeklasse == Freigabeklasse::Filing && r.entscheidung != "freigabe")
                    .map(|r| serde_json::to_string(r).expect("serialises"))
                    .collect();
                v.sort();
                v
            };
            if filing(&p.regeln) != filing(&zeilen(ctx).await?) {
                return Err(Error::new(
                    Code::NotAllowed,
                    "only the Inhaber changes the rows of Meldungen in the Freigaberichtlinie",
                )
                .de("Die Zeilen für Meldungen ändert nur der Inhaber.")
                .next("The Inhaber decides this.")
                .next_de("Das legt der Inhaber fest."));
            }
        }
        schreiben(ctx, &p.regeln, None).await?;
        Ok(Gesetzt { regeln: p.regeln.len() })
    }
}

// ---------- the table of the screen ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Spalte {
    Teammitglied,
    Regel,
    Agent,
    ApiSchluessel,
}

impl Spalte {
    const ALLE: [Spalte; 4] = [
        Spalte::Teammitglied,
        Spalte::Regel,
        Spalte::Agent,
        Spalte::ApiSchluessel,
    ];
    fn kind(self) -> &'static str {
        match self {
            Spalte::Teammitglied => "teammitglied",
            Spalte::Regel => "regel",
            Spalte::Agent => "agent",
            Spalte::ApiSchluessel => "api_schluessel",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Entscheidung {
    DarfAllein,
    FragtNach,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zelle {
    pub entscheidung: Entscheidung,
    /// "darf allein bis": above it the Actor asks.
    #[serde(rename = "until_amount")]
    pub bis_betrag: Option<decuma_core::Betrag>,
    /// The row Übermittlung: "nur ein Mensch", not changeable.
    pub fest: bool,
    pub text: Option<String>,
    /// Set by the Mandant (approval_policy.set_cell, approval_policy.set); false: the shipped
    /// default, or no row.
    pub own: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Tabellenzeile {
    #[serde(rename = "approval_class")]
    pub freigabeklasse: Freigabeklasse,
    #[serde(rename = "cells")]
    pub zellen: std::collections::BTreeMap<String, Zelle>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Tabelle {
    #[serde(rename = "rows")]
    pub zeilen: Vec<Tabellenzeile>,
}

const KLASSEN: [Freigabeklasse; 7] = [
    Freigabeklasse::LedgerWrite,
    Freigabeklasse::Money,
    Freigabeklasse::ExternalCommunication,
    Freigabeklasse::Sammelkorrektur,
    Freigabeklasse::Einreichung,
    Freigabeklasse::Decision,
    Freigabeklasse::Filing,
];

fn bis_betrag(b: &Option<Bedingung>) -> Option<decuma_core::Betrag> {
    match b {
        Some(Bedingung::Vergleich {
            feld,
            op: Op::KleinerGleich,
            wert,
        }) if feld == "betrag" => wert.as_str().and_then(|w| w.parse().ok()),
        _ => None,
    }
}

async fn tabelle(ctx: &mut Ctx) -> Result<Tabelle, Error> {
    let rows = zeilen(ctx).await?;
    let default = zeilen_von(ctx, false).await?;
    let zeilen = KLASSEN
        .iter()
        .map(|k| Tabellenzeile {
            freigabeklasse: *k,
            zellen: Spalte::ALLE
                .iter()
                .map(|s| {
                    let row = rows
                        .iter()
                        .find(|r| r.actor_id.is_none() && r.actor_kind == s.kind() && r.freigabeklasse == *k);
                    let zelle = if *k == Freigabeklasse::Filing {
                        Zelle {
                            entscheidung: Entscheidung::FragtNach,
                            bis_betrag: None,
                            fest: true,
                            text: Some(ctx.sprache.pick("only a human of the Mandant", "nur ein Mensch").into()),
                            own: false,
                        }
                    } else if *k == Freigabeklasse::Decision && *s != Spalte::ApiSchluessel {
                        let (en, de) = match s {
                            Spalte::Regel => ("never", "nie"),
                            Spalte::Agent => ("proposes", "schlägt vor"),
                            _ => ("a person decides", "entscheidet selbst"),
                        };
                        Zelle {
                            entscheidung: if *s == Spalte::Teammitglied {
                                Entscheidung::DarfAllein
                            } else {
                                Entscheidung::FragtNach
                            },
                            bis_betrag: None,
                            fest: true,
                            text: Some(ctx.sprache.pick(en, de).into()),
                            own: false,
                        }
                    } else if matches!(k, Freigabeklasse::Sammelkorrektur | Freigabeklasse::Einreichung)
                        && *s == Spalte::Regel
                    {
                        Zelle {
                            entscheidung: Entscheidung::FragtNach,
                            bis_betrag: None,
                            fest: true,
                            text: Some(ctx.sprache.pick("never", "nie").into()),
                            own: false,
                        }
                    } else {
                        // Without a row a team member works within the capabilities; the others ask. A
                        // key granted the class decision decides (the grant is the Inhaber's own act).
                        let allein = match row {
                            Some(r) => r.entscheidung == "allow",
                            None => *s == Spalte::Teammitglied || *k == Freigabeklasse::Decision,
                        };
                        Zelle {
                            entscheidung: if allein {
                                Entscheidung::DarfAllein
                            } else {
                                Entscheidung::FragtNach
                            },
                            bis_betrag: row.and_then(|r| bis_betrag(&r.bedingung)),
                            fest: false,
                            text: None,
                            own: row.is_some_and(|r| {
                                !default.iter().any(|d| {
                                    d.actor_id.is_none()
                                        && d.actor_kind == r.actor_kind
                                        && d.freigabeklasse == r.freigabeklasse
                                })
                            }),
                        }
                    };
                    (s.kind().to_string(), zelle)
                })
                .collect(),
        })
        .collect();
    Ok(Tabelle { zeilen })
}

pub struct TabelleLesen;

impl Command for TabelleLesen {
    const NAME: &'static str = "approval_policy.table";
    const DESCRIPTION: &'static str = "The Freigaberichtlinie as the table of its screen: rows Buchung, Zahlung, externe Kommunikation, Sammelkorrektur, Einreichung, Übermittlung; columns team member, Regel, Agent, API-Schlüssel.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Tabelle;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Tabelle, Error> {
        tabelle(ctx).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZellePayload {
    #[serde(rename = "approval_class")]
    pub freigabeklasse: Freigabeklasse,
    #[serde(rename = "column")]
    pub spalte: Spalte,
    pub entscheidung: Entscheidung,
    /// With darf_allein: up to this amount; above it the Actor asks.
    #[serde(default)]
    #[serde(rename = "until_amount")]
    pub bis_betrag: Option<decuma_core::Betrag>,
}

pub struct ZelleSetzen;

impl Command for ZelleSetzen {
    const NAME: &'static str = "approval_policy.set_cell";
    const DESCRIPTION: &'static str = "Set one cell of the Freigaberichtlinie (Inhaber only): darf allein (optionally up to an amount) or fragt nach. The row Übermittlung is fixed. Run by a person only: the Freigaberichtlinie sets what programs may do alone, and no program changes its own limits.";
    const HUMAN_INHABER_ONLY: bool = true;
    // Not Verwalten: what a program may do alone is the Inhaber's to set.
    const NUR_INHABER: bool = true;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(LIMITS);
    type Payload = ZellePayload;
    type Output = Tabelle;
    async fn handle(p: ZellePayload, ctx: &mut Ctx) -> Result<Tabelle, Error> {
        if p.freigabeklasse == Freigabeklasse::Filing {
            return Err(fest());
        }
        if matches!(
            p.freigabeklasse,
            Freigabeklasse::Sammelkorrektur | Freigabeklasse::Einreichung
        ) && p.spalte == Spalte::Regel
        {
            return Err(nie());
        }
        if p.freigabeklasse == Freigabeklasse::Decision && p.spalte != Spalte::ApiSchluessel {
            return Err(decision_fest());
        }
        let mut rows: Vec<Regel> = zeilen(ctx)
            .await?
            .into_iter()
            .filter(|r| {
                r.entscheidung != "freigabe"
                    && !(r.actor_id.is_none()
                        && r.actor_kind == p.spalte.kind()
                        && r.freigabeklasse == p.freigabeklasse)
            })
            .collect();
        rows.push(Regel {
            actor_kind: p.spalte.kind().into(),
            actor_id: None,
            freigabeklasse: p.freigabeklasse,
            entscheidung: if p.entscheidung == Entscheidung::DarfAllein {
                "allow"
            } else {
                "ask"
            }
            .into(),
            bedingung: match (p.entscheidung, p.bis_betrag) {
                (Entscheidung::DarfAllein, Some(b)) => Some(Bedingung::Vergleich {
                    feld: "betrag".into(),
                    op: Op::KleinerGleich,
                    wert: b.to_string().into(),
                }),
                _ => None,
            },
        });
        // The same checks as approval_policy.set (administration has no row).
        regel_pruefen(rows.last().expect("pushed"))?;
        schreiben(ctx, &rows, Some(rows.len() - 1)).await?;
        tabelle(ctx).await
    }
}

/// An API-Schlüssel sets up automation only within its own Freigabeklassen: a Regel, a webhook
/// or an inbound channel acts later in another name (Regel, installation), so without this a key
/// would reach beyond its classes, and so would a series that issues and sends later. Persons and other Actors pass (the policy decides for them).
pub async fn schluessel_klasse(ctx: &mut Ctx, klasse: Option<Freigabeklasse>) -> Result<(), Error> {
    let Actor::ApiSchluessel { id } = &ctx.actor else {
        return Ok(());
    };
    // An action without a class is a person's or the installation's: never set up by a key.
    let Some(k) = klasse else {
        return Err(
            Error::new(Code::NotAllowed, "this sets up work no API-Schlüssel may set up")
                .de("Das richtet Arbeit ein, die kein API-Schlüssel einrichten darf.")
                .next("Set it up as a person of the Mandant.")
                .next_de("Richte es als Mensch des Mandanten ein."),
        );
    };
    let id = *id;
    let klassen: Vec<String> = sqlx::query_scalar("select freigabeklassen from api_schluessel where id = $1")
        .bind(id)
        .fetch_optional(ctx.db())
        .await?
        .unwrap_or_default();
    let name = serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    if klassen.contains(&name) {
        return Ok(());
    }
    Err(Error::new(
        Code::NotAllowed,
        format!(
            "this sets up work of \"{}\", outside the Freigabeklassen of this API-Schlüssel",
            k.bezeichnung(Sprache::En)
        ),
    )
    .de(format!(
        "Das richtet Arbeit für „{}“ ein, außerhalb der Freigabeklassen dieses API-Schlüssels.",
        k.bezeichnung(Sprache::De)
    ))
    .next("Use a key with this Freigabeklasse, or set it up as the Inhaber.")
    .next_de("einen Schlüssel mit dieser Freigabeklasse nehmen oder es als Inhaber einrichten"))
}
