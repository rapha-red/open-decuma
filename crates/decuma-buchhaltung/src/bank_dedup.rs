//! The one-off repair for Bankumsätze stored twice before the pairing rule of ADR 0060 covered a
//! file line and a fetched line of one payment (amended 2026-12-04): `bank_transaction.list_duplicates`
//! lists (a query: it writes nothing, not even a log entry), `bank_transaction.mark_duplicates`
//! applies, `bank_transaction.unmark_duplicate` takes a mark back; `bank_transaction.retire_duplicate`
//! marks one line a person found read twice (Rückfrage `bankumsatz_doppelt`, issue #44). A Bankumsatz is insert-only and
//! stays with its Beleg (ADR 0027), so the later line is marked, never removed: a deletion mark with
//! its log keeps the original content and the fact of the change recognisable (§ 146 Abs. 4 AO, GoBD
//! Rz. 59 and 110, kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Unveränderbarkeit und
//! Protokollierung"). The mark hides the line from the operational reads of the application, not from
//! the data access export (migration `bankumsatz_duplicate`); its untouched Vorgang is closed with the reason, as a
//! Beleg closed without Buchung for being a Doppel (same kb document, "Belege ohne Buchung am
//! Jahresende", number 2). A line the rule does not decide is held back for the person like a line of
//! an import (`bankumsaetze_vorgelegt`, kb banking/kontoauszugsformate-camt-und-mt940.md,
//! "CSV-Profile"): marked, so neither counted nor booked, until the answer.

use std::collections::HashSet;

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bank::{Gehalten, bankkonto, gehalten_laden, hinweis, per_gegenueber, vorlegen};
use crate::bankformat::{Auszug, Line};
use crate::{DE, not_found};

/// The reason a Vorgang of a line read twice, or held back as maybe read twice, is closed with.
pub const CLOSED_AS_DUPLICATE: &str = "bankumsatz_doppelt";

/// A Vorgang of a line: id, why the repair leaves it (if it does), state, Rückfragen.
type Fall = (Uuid, Option<String>, String, serde_json::Value);

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Duplicates {
    pub bank_account_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DuplicateRow {
    /// The later line, stored a second time.
    pub bank_transaction_id: Uuid,
    pub posting_date: NaiveDate,
    pub counterparty: Option<String>,
    /// The earlier line of the other source it repeats (with `hold`: the one it may repeat).
    pub original_id: Uuid,
    pub original_posting_date: NaiveDate,
    /// `file` or `api`: how the earlier line came, and the day its delivery arrived.
    pub original_source: &'static str,
    pub original_received_on: Option<NaiveDate>,
    /// The Vorgänge of the later line, with their Rückfragen and what the repair does to each.
    pub cases: Vec<DuplicateCase>,
    /// `mark` (the rule decides it is the earlier line), `hold` (the rule does not decide: held back
    /// for the person), or why the line is left: `booked`, `assigned` (an assignment, a tax payment or
    /// a payout names it), `proposed`, `answered`, `closed`.
    pub action: &'static str,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DuplicateCase {
    pub case_id: Uuid,
    /// The Vorgang's state before the repair.
    pub state: String,
    /// Its Rückfragen: `{question_id, kind, state}`.
    pub questions: serde_json::Value,
    /// `closed_bankumsatz_doppelt` (rows `mark` and `hold`: the Vorgang is closed with that reason,
    /// its open Rückfragen withdrawn) or `unchanged`.
    pub on_apply: &'static str,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DuplicatesMarked {
    pub bank_account_id: Uuid,
    /// false: the list (`bank_transaction.list_duplicates`); true: done.
    pub applied: bool,
    /// Rows with action `mark` and `hold`.
    pub marked: usize,
    pub held: usize,
    pub left: usize,
    pub rows: Vec<DuplicateRow>,
    /// sha256 (hex) over the rows in order, each `bank_transaction_id`, `original_id` and `action`:
    /// `bank_transaction.mark_duplicates` applies only while it is still the same (review D1).
    pub digest: String,
    /// The Rückfrage `bankumsaetze_vorgelegt` of the rows held back (applied only).
    pub question_ids: Vec<Uuid>,
}

pub struct BankTransactionListDuplicates;

impl Command for BankTransactionListDuplicates {
    const NAME: &'static str = "bank_transaction.list_duplicates";
    const DESCRIPTION: &'static str = "The dry run of bank_transaction.mark_duplicates: the Bankumsätze of a later delivery that repeat lines of an earlier delivery from another source (a fetch after a file, or the reverse) by the pairing rule of bank_transaction.deliver, on the same day only, each with the earlier line and what the repair would do. Writes nothing.";
    const KIND: Kind = Kind::Query;
    type Payload = Duplicates;
    type Output = DuplicatesMarked;
    async fn handle(p: Duplicates, ctx: &mut Ctx) -> Result<DuplicatesMarked, Error> {
        reparatur(ctx, p.bank_account_id, None).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkDuplicates {
    pub bank_account_id: Uuid,
    /// The `digest` of the bank_transaction.list_duplicates the person saw.
    pub digest: String,
}

pub struct BankTransactionMarkDuplicates;

impl Command for BankTransactionMarkDuplicates {
    const NAME: &'static str = "bank_transaction.mark_duplicates";
    const DESCRIPTION: &'static str = "One-off repair, run per Mandant and Bankkonto by the Inhaber alone (not Verwalten) after seeing bank_transaction.list_duplicates: or by an API-Schlüssel the Inhaber granted the class decision (a decision of the person, with a rationale; the sum of the lines it marks or holds back counts against the amount limit): marks each row of that list with action mark (the line leaves balances, lists and matching, its Vorgang is closed; nothing is deleted) and holds back each row with action hold the same way, in one Rückfrage bankumsaetze_vorgelegt with the earlier line as hint (bank_transaction.decide_held_back). It takes the digest of that list and marks nothing when the list is no longer the same (conflict). A mark is taken back with bank_transaction.unmark_duplicate. A second run marks nothing new.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const HUMAN_INHABER_ONLY: bool = true;
    // Not Verwalten: a bulk change of the recorded bank data stays with the Inhaber (ADR 0060);
    // Verwalten still runs the dry run.
    const NUR_INHABER: bool = true;
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    type Payload = MarkDuplicates;
    type Output = DuplicatesMarked;
    async fn replayed(out: serde_json::Value, ctx: &mut Ctx) -> Result<serde_json::Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: MarkDuplicates, ctx: &mut Ctx) -> Result<DuplicatesMarked, Error> {
        reparatur(ctx, p.bank_account_id, Some(&p.digest)).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Unmark {
    pub bank_transaction_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Unmarked {
    pub bank_transaction_id: Uuid,
}

pub struct BankTransactionUnmarkDuplicate;

impl Command for BankTransactionUnmarkDuplicate {
    const NAME: &'static str = "bank_transaction.unmark_duplicate";
    const DESCRIPTION: &'static str = "Takes back the mark bank_transaction.mark_duplicates set on a Bankumsatz: the line is a payment of its own and counts again, with a Vorgang. The mark stays recorded with its revocation; nothing is deleted. A line no longer marked is not_found. A decision of the person: run by the Inhaber alone (not Verwalten), or by an API-Schlüssel the Inhaber granted the class decision, with a rationale.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const HUMAN_INHABER_ONLY: bool = true;
    // The same access as the mark it takes back (ADR 0060): not Verwalten.
    const NUR_INHABER: bool = true;
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    type Payload = Unmark;
    type Output = Unmarked;
    async fn handle(p: Unmark, ctx: &mut Ctx) -> Result<Unmarked, Error> {
        // Its amount counts for the limit; its text is named by id only (it may be a payroll line).
        let amount: Option<decuma_core::Betrag> = sqlx::query_scalar("select betrag from bankumsatz where id = $1")
            .bind(p.bank_transaction_id)
            .fetch_optional(ctx.db())
            .await?;
        ctx.decision_item(format!("Bankumsatz {}", p.bank_transaction_id), amount);
        ctx.require_person_decision(Self::NAME)?;
        let id = aufheben(ctx, p.bank_transaction_id).await?;
        crate::abgleich::nach_import(ctx, &[id]).await?;
        Ok(Unmarked {
            bank_transaction_id: id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RetireDuplicate {
    /// The line stored a second time.
    pub bank_transaction_id: Uuid,
    /// The line it repeats: same Bankkonto and amount; it stays and counts.
    pub original_id: Uuid,
    /// Why both lines are one payment; kept with the mark.
    pub reason: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Retired {
    pub bank_transaction_id: Uuid,
    /// The Vorgänge of the line closed with reason `bankumsatz_doppelt`.
    pub closed_case_ids: Vec<Uuid>,
}

pub struct BankTransactionRetireDuplicate;

impl Command for BankTransactionRetireDuplicate {
    const NAME: &'static str = "bank_transaction.retire_duplicate";
    const DESCRIPTION: &'static str = "Retires one Bankumsatz stored a second time for the same payment (for example after the Rückfrage bankumsatz_doppelt was answered dieselbe_zahlung), with the line it repeats (same Bankkonto and amount) and the reason: the line leaves balances, lists and matching, and its open Vorgänge are closed with reason bankumsatz_doppelt. Nothing is deleted: the line stays in the data access export with its mark and the reason. Refused while a Buchung, an assignment, a tax payment or a payout names the line (reverse it first). Taken back with bank_transaction.unmark_duplicate. A decision of the person: run by the Inhaber alone (not Verwalten), or by an API-Schlüssel the Inhaber granted the class decision, with a rationale.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const HUMAN_INHABER_ONLY: bool = true;
    // The access of bank_transaction.unmark_duplicate, which takes it back (ADR 0060): not Verwalten.
    const NUR_INHABER: bool = true;
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    type Payload = RetireDuplicate;
    type Output = Retired;
    async fn handle(p: RetireDuplicate, ctx: &mut Ctx) -> Result<Retired, Error> {
        let reason = p.reason.trim();
        if reason.is_empty() || p.bank_transaction_id == p.original_id {
            return Err(decuma_commands::validation(
                "name the line it repeats (another line) and the reason",
                "Nenne den Umsatz, den er wiederholt (einen anderen), und den Grund.",
            ));
        }
        // Both lines as the lists show them: a line retired already, or payroll hidden from the
        // caller, is not found.
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let zeilen: Vec<(Uuid, Uuid, decuma_core::Betrag, NaiveDate)> =
            sqlx::query_as("select id, bankkonto_id, betrag, buchungstag from bankumsatz where id = any($1)")
                .bind(vec![p.bank_transaction_id, p.original_id])
                .fetch_all(ctx.db())
                .await?;
        let zeile = |id: Uuid| {
            zeilen
                .iter()
                .find(|z| z.0 == id && !verborgen.contains_key(&id))
                .copied()
                .ok_or_else(|| not_found("Bankumsatz", "Diesen Bankumsatz"))
        };
        let (doppelt, original) = (zeile(p.bank_transaction_id)?, zeile(p.original_id)?);
        if (doppelt.1, doppelt.2) != (original.1, original.2) {
            return Err(decuma_commands::validation(
                "the line it repeats is on another Bankkonto or has another amount",
                "Der wiederholte Umsatz steht auf einem anderen Bankkonto oder hat einen anderen Betrag.",
            ));
        }
        let zugeordnet: bool = sqlx::query_scalar(
            "select exists(select 1 from zuordnung z where z.umsatz_id = $1
                             and not exists (select 1 from zuordnung_loesung l where l.zuordnung_id = z.id))
                 or exists(select 1 from steuerzahlung where bankumsatz_id = $1)
                 or exists(select 1 from auszahlung where umsatz_id = $1)",
        )
        .bind(doppelt.0)
        .fetch_one(ctx.db())
        .await?;
        if zugeordnet {
            return Err(decuma_commands::conflict(
                "an assignment, a tax payment or a payout names this Bankumsatz; nothing was retired",
                "Dieser Bankumsatz ist zugeordnet (einer Buchung, einer Steuerzahlung oder einer Auszahlung); nichts wurde stillgelegt.",
                "Undo the assignment first (bank_transaction.unassign), then retire the line.",
                "Löse zuerst die Zuordnung, dann lege den Umsatz still.",
            ));
        }
        ctx.decision_item(format!("Bankumsatz {}", doppelt.0), Some(doppelt.2.abs()));
        ctx.require_person_decision(Self::NAME)?;
        merken(ctx, doppelt.0, original.0, Some(reason)).await?;
        // A booked Vorgang refuses with its next step (reverse the Buchung first); a closed one stays.
        let faelle: Vec<Uuid> = sqlx::query_scalar(
            "select v.id from bankumsatz_vorgang bv join vorgang v on v.id = bv.vorgang_id
              where bv.umsatz_id = $1 and v.zustand <> 'erledigt_ohne_buchung' order by v.erstellt_am",
        )
        .bind(doppelt.0)
        .fetch_all(ctx.db())
        .await?;
        let notiz = format!("Derselbe Bankumsatz wie der vom {}: {reason}", DE.tag(original.3));
        for v in &faelle {
            crate::eingang::erledigen(ctx, *v, CLOSED_AS_DUPLICATE, Some(&notiz)).await?;
        }
        ctx.emit(
            "bank_transaction.duplicates_marked",
            serde_json::json!({ "bankkonto_id": doppelt.1, "anzahl": 1, "zurueckgehalten": 0 }),
        );
        Ok(Retired {
            bank_transaction_id: doppelt.0,
            closed_case_ids: faelle,
        })
    }
}

/// Revokes the mark of a Bankumsatz (insert-only: a row of its own); `not_found` without one.
pub(crate) async fn aufheben(ctx: &mut Ctx, umsatz: Uuid) -> Result<Uuid, Error> {
    let mark: Option<Uuid> = sqlx::query_scalar(
        "select d.id from bankumsatz_duplicate d where d.umsatz_id = $1
            and not exists (select 1 from bankumsatz_duplicate_revoked r where r.duplicate_id = d.id)",
    )
    .bind(umsatz)
    .fetch_optional(ctx.db())
    .await?;
    let mark = mark.ok_or_else(|| not_found("Markierung", "Diese Markierung"))?;
    sqlx::query(
        "insert into bankumsatz_duplicate_revoked (mandant_id, duplicate_id, revoked_at, actor) values ($1, $2, $3, $4)",
    )
    .bind(ctx.target.id())
    .bind(mark)
    .bind(ctx.now)
    .bind(crate::actor_json(ctx)?)
    .execute(ctx.db())
    .await?;
    ctx.emit(
        "bank_transaction.duplicate_unmarked",
        serde_json::json!({ "umsatz_id": umsatz }),
    );
    Ok(umsatz)
}

/// As `aufheben`, for a line whose mark was taken back already (by the Command): nothing to do.
pub(crate) async fn aufheben_falls_markiert(ctx: &mut Ctx, umsatz: Uuid) -> Result<Uuid, Error> {
    match aufheben(ctx, umsatz).await {
        Err(e) if e.code == Code::NotFound => Ok(umsatz),
        r => r,
    }
}

/// The list; with the `digest` of the list shown (`anwenden`) also its apply.
async fn reparatur(ctx: &mut Ctx, bankkonto_id: Uuid, anwenden: Option<&str>) -> Result<DuplicatesMarked, Error> {
    let k = bankkonto(ctx, bankkonto_id).await?;
    // Every line a mark names, revoked or not, is decided: the marked line is done, its earlier line
    // is consumed (it is no second payment's), and a revoked pair is two payments by the person's
    // word. None of them takes part again, so a second run marks nothing new.
    let marken: Vec<(Uuid, Uuid)> = sqlx::query_as("select umsatz_id, original_id from bankumsatz_duplicate")
        .fetch_all(ctx.db())
        .await?;
    let entschieden: HashSet<Uuid> = marken.iter().flat_map(|&(a, b)| [a, b]).collect();
    let alle: Vec<Gehalten> = gehalten_laden(ctx, k.bankkonto_id)
        .await?
        .into_iter()
        .filter(|g| !g.offen && g.id.is_some_and(|i| !entschieden.contains(&i)))
        .collect();
    // Deliveries in the order they came, each against the lines kept before it. Without a balance to
    // confirm it a shifted day is never a pair here: such a line, like any the rule does not decide,
    // is held back for the person.
    let mut frueher: Vec<Gehalten> = vec![];
    let mut paare: Vec<(Gehalten, Gehalten, bool)> = vec![];
    for lieferung in alle.chunk_by(|x, y| x.einlieferung == y.einlieferung) {
        let n = lieferung.len();
        let a = auszug(lieferung);
        let pg = per_gegenueber(&frueher, &a, &vec![vec![]; n], &vec![false; n], false);
        let mut weg = vec![false; frueher.len()];
        for (x, g) in lieferung.iter().enumerate() {
            if let Some(o) = pg.paar[x] {
                paare.push((g.clone(), frueher[o].clone(), true));
                weg[o] = true;
            } else if let Some(o) = pg.hinweis[x] {
                paare.push((g.clone(), frueher[o].clone(), false));
            }
        }
        let mut w = weg.into_iter();
        frueher.retain(|_| !w.next().unwrap_or(false));
        frueher.extend(
            lieferung
                .iter()
                .enumerate()
                .filter(|(x, _)| pg.paar[*x].is_none())
                .map(|(_, g)| g.clone()),
        );
    }
    // A payroll line is neither listed nor touched for a person without "Sieht Lohn".
    // ponytail: such a pair waits for a run of someone who sees payroll.
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    paare.retain(|(s, f, _)| ![s.id, f.id].iter().flatten().any(|i| verborgen.contains_key(i)));
    let mut out = DuplicatesMarked {
        bank_account_id: k.bankkonto_id,
        applied: anwenden.is_some(),
        marked: 0,
        held: 0,
        left: 0,
        rows: vec![],
        digest: String::new(),
        question_ids: vec![],
    };
    // The whole list first, then the apply: a delivery or a booking since the dry run marks nothing.
    let mut anwendbar: Vec<(Gehalten, Gehalten, Vec<Fall>, bool)> = vec![];
    for (spaet, frueh, eindeutig) in paare {
        let id = spaet.id.expect("a stored line");
        let faelle: Vec<Fall> = sqlx::query_as(
            "select v.id, case when v.zustand = 'gebucht' or v.gebucht_am is not null then 'booked'
                               when v.vorschlag is not null then 'proposed'
                               when exists(select 1 from rueckfrage r where r.vorgang_id = v.id and r.zustand <> 'offen') then 'answered'
                               when v.zustand not in ('neu', 'gelesen', 'rueckfrage') then 'closed' end,
                    v.zustand,
                    (select coalesce(jsonb_agg(jsonb_build_object('question_id', r.id, 'kind', r.art, 'state', r.zustand) order by r.erstellt_am), '[]')
                       from rueckfrage r where r.vorgang_id = v.id)
               from bankumsatz_vorgang bv join vorgang v on v.id = bv.vorgang_id where bv.umsatz_id = $1 order by v.erstellt_am",
        )
        .bind(id)
        .fetch_all(ctx.db())
        .await?;
        let zugeordnet: bool = sqlx::query_scalar(
            "select exists(select 1 from zuordnung where umsatz_id = $1) or exists(select 1 from steuerzahlung where bankumsatz_id = $1)
                 or exists(select 1 from auszahlung where umsatz_id = $1)",
        )
        .bind(id)
        .fetch_one(ctx.db())
        .await?;
        let action = match (
            faelle.iter().find_map(|(_, g, _, _)| g.as_deref()),
            zugeordnet,
            eindeutig,
        ) {
            (Some("booked"), _, _) => "booked",
            (_, true, _) => "assigned",
            (Some("proposed"), _, _) => "proposed",
            (Some("answered"), _, _) => "answered",
            (Some(_), _, _) => "closed",
            (None, false, true) => "mark",
            (None, false, false) => "hold",
        };
        match action {
            "mark" => out.marked += 1,
            "hold" => out.held += 1,
            _ => out.left += 1,
        }
        out.rows.push(DuplicateRow {
            bank_transaction_id: id,
            posting_date: spaet.buchungstag,
            counterparty: spaet.name.clone(),
            original_id: frueh.id.expect("a stored line"),
            original_posting_date: frueh.buchungstag,
            original_source: if frueh.aus_datei { "file" } else { "api" },
            original_received_on: frueh.eingegangen,
            cases: faelle
                .iter()
                .map(|(v, _, zustand, fragen)| DuplicateCase {
                    case_id: *v,
                    state: zustand.clone(),
                    questions: fragen.clone(),
                    on_apply: if matches!(action, "mark" | "hold") {
                        "closed_bankumsatz_doppelt"
                    } else {
                        "unchanged"
                    },
                })
                .collect(),
            action,
        });
        if matches!(action, "mark" | "hold") {
            anwendbar.push((spaet, frueh, faelle, action == "hold"));
        }
    }
    out.digest = hex::encode(Sha256::digest(
        out.rows
            .iter()
            .map(|r| format!("{} {} {}\n", r.bank_transaction_id, r.original_id, r.action))
            .collect::<String>(),
    ));
    let Some(gesehen) = anwenden else {
        return Ok(out);
    };
    if gesehen != out.digest {
        return Err(decuma_commands::conflict(
            "The duplicates changed since the dry run; nothing was marked.",
            "Seit der Prüfung hat sich etwas geändert. Bitte neu prüfen.",
            "Run bank_transaction.list_duplicates again and apply with its digest.",
            "Sieh dir die neue Liste an und bestätige dann noch einmal.",
        ));
    }
    // A decision of the person: the sum of the lines it marks or holds back counts against the
    // amount limit (both leave balances, lists and matching).
    let summe: decuma_core::Betrag = anwendbar.iter().map(|a| a.0.betrag.abs()).sum();
    ctx.decision_item(format!("{} Bankumsätze", out.marked + out.held), Some(summe));
    ctx.require_person_decision(BankTransactionMarkDuplicates::NAME)?;
    let mut zurueck: Vec<(Gehalten, Gehalten)> = vec![];
    for (spaet, frueh, faelle, halten) in anwendbar {
        markieren(ctx, &spaet, &frueh, &faelle, halten).await?;
        if halten {
            zurueck.push((spaet, frueh));
        }
    }
    if !zurueck.is_empty() {
        out.question_ids.push(zurueckhalten(ctx, &k, &zurueck).await?);
    }
    if out.marked + out.held > 0 {
        ctx.emit(
            "bank_transaction.duplicates_marked",
            serde_json::json!({ "bankkonto_id": k.bankkonto_id, "anzahl": out.marked, "zurueckgehalten": out.held }),
        );
    }
    Ok(out)
}

/// The lines of one delivery as the statement they came in.
fn auszug(lieferung: &[Gehalten]) -> Auszug {
    Auszug {
        format: if lieferung[0].aus_datei { "csv" } else { "api" },
        iban: None,
        konto: None,
        nummer: None,
        salden: None,
        anfangsdatum_fehlt: false,
        zeilen: lieferung.iter().map(zeile).collect(),
        waehrung: None,
        abgerufen: false,
    }
}

fn zeile(g: &Gehalten) -> Line {
    Line {
        buchungstag: g.buchungstag,
        betrag: g.betrag,
        name: g.name.clone(),
        iban: g.iban.clone(),
        verwendungszweck: g.text.clone(),
        bankreferenz: g.bankreferenz.clone(),
        ..Default::default()
    }
}

/// Marks `spaet` as `frueh` read again, with the row as it was, and closes its Vorgänge.
async fn markieren(
    ctx: &mut Ctx,
    spaet: &Gehalten,
    frueh: &Gehalten,
    faelle: &[Fall],
    zurueckgehalten: bool,
) -> Result<(), Error> {
    let (spaet_id, frueh_id) = (spaet.id.expect("a stored line"), frueh.id.expect("a stored line"));
    merken(ctx, spaet_id, frueh_id, None).await?;
    let quelle = if frueh.aus_datei {
        "der Datei"
    } else {
        "einer früheren Lieferung"
    };
    let notiz = if zurueckgehalten {
        format!(
            "Vielleicht derselbe Bankumsatz wie der vom {} aus {quelle}: zurückgehalten, bis du in der Rückfrage entscheidest.",
            DE.tag(frueh.buchungstag)
        )
    } else {
        format!(
            "Derselbe Bankumsatz wie der vom {} aus {quelle} (doppelt eingelesen).",
            DE.tag(frueh.buchungstag)
        )
    };
    for (v, ..) in faelle {
        crate::eingang::erledigen(ctx, *v, CLOSED_AS_DUPLICATE, Some(&notiz)).await?;
    }
    Ok(())
}

/// The mark: `umsatz` is `original` read again, with the row as it was and the person's reason.
async fn merken(ctx: &mut Ctx, umsatz: Uuid, original: Uuid, reason: Option<&str>) -> Result<(), Error> {
    sqlx::query(
        "insert into bankumsatz_duplicate (mandant_id, id, umsatz_id, original_id, line, marked_at, actor, reason)
         select $1, $2, u.id, $3, to_jsonb(u), $4, $5, $7 from bankumsatz u where u.id = $6",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(original)
    .bind(ctx.now)
    .bind(crate::actor_json(ctx)?)
    .bind(umsatz)
    .bind(reason)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// One Rückfrage `bankumsaetze_vorgelegt` for the lines held back, each with its earlier line as hint.
async fn zurueckhalten(
    ctx: &mut Ctx,
    k: &crate::bank::Bankkonto,
    paare: &[(Gehalten, Gehalten)],
) -> Result<Uuid, Error> {
    let spaete: Vec<Gehalten> = paare.iter().map(|(s, _)| s.clone()).collect();
    let mut zeilen = vorlegen(&auszug(&spaete), &(0..spaete.len()).collect::<Vec<_>>());
    for (z, (s, f)) in zeilen.iter_mut().zip(paare) {
        z.bank_transaction_id = s.id;
        z.possible_duplicate_of = f.id;
        z.hint = Some(hinweis(f));
    }
    // The statement of the first line, as a Rückfrage of an import names its file.
    crate::bank::mit_markierten(ctx, true).await?;
    let (einlieferung, beleg): (Uuid, Uuid) =
        sqlx::query_as("select einlieferung_id, beleg_id from bankumsatz where id = $1")
            .bind(paare[0].0.id)
            .fetch_one(ctx.db())
            .await?;
    crate::bank::mit_markierten(ctx, false).await?;
    let hinweise: String = zeilen
        .iter()
        .filter_map(|z| z.hint.as_ref().map(|h| format!(" Nr. {}: {h}", z.nr)))
        .collect();
    let n = zeilen.len();
    let v = crate::eingang::vorgang_anlegen(ctx, k.betrieb_id).await?;
    crate::eingang::rueckfrage_anlegen(
        ctx,
        v,
        "bankumsaetze_vorgelegt",
        &[],
        serde_json::json!({
            "bankkonto_id": k.bankkonto_id, "einlieferung_id": einlieferung, "beleg_id": beleg, "zeilen": zeilen,
            "zeile": format!("{n} {} zur Entscheidung, {}", if n == 1 { "Umsatz" } else { "Umsätze" }, k.name),
            "frage_de": format!("{n} gespeicherte Umsätze von {} gleichen Umsätzen aus einer anderen Quelle, ohne dass sich entscheiden lässt, ob es dieselben Zahlungen sind. Sind es neue Zahlungen? Entscheide je Umsatz; bis dahin werden sie weder gebucht noch gezählt.{hinweise}", k.name),
            "frage_en": format!("{n} stored lines of {} equal lines of another source, and no rule decides whether they are the same payments. Are they new payments? Decide per line; until then they are neither booked nor counted.", k.name),
        }),
    )
    .await
}
