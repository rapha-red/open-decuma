//! `bank_transaction.mark_duplicates`: the one-off repair for Bankumsätze stored twice before the
//! pairing rule of ADR 0060 covered a file line and a fetched line of one payment (amended
//! 2026-12-04). A Bankumsatz is insert-only and stays with its Beleg (ADR 0027), so the later line is
//! marked, never removed: a deletion mark with its log keeps the original content and the fact of
//! the change recognisable (§ 146 Abs. 4 AO, GoBD Rz. 59 and 110, kb
//! buchfuehrung/belegfunktion-und-aufbewahrung.md, "Unveränderbarkeit und Protokollierung"). The mark
//! hides the line from every read of the application (migration 0172); its untouched Vorgang is
//! closed with the reason, as a Beleg closed without Buchung for being a Doppel (same kb document,
//! "Belege ohne Buchung am Jahresende", number 2).

use chrono::NaiveDate;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};

use crate::bank::{Gehalten, bankkonto, gehalten_laden, per_gegenueber};
use crate::bankformat::{Auszug, Line};

/// The reason a Vorgang of a line read twice is closed with.
pub const CLOSED_AS_DUPLICATE: &str = "bankumsatz_doppelt";

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MarkDuplicates {
    pub bank_account_id: Uuid,
    /// false (the default): a dry run that only lists. true: marks every row listed with action `mark`.
    #[serde(default)]
    pub apply: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DuplicateRow {
    /// The later line, stored a second time.
    pub bank_transaction_id: Uuid,
    pub posting_date: NaiveDate,
    pub counterparty: Option<String>,
    /// The earlier line of the other source it repeats (with `ambiguous`: the one it may repeat).
    pub original_id: Uuid,
    pub original_posting_date: NaiveDate,
    /// `file` or `api`: how the earlier line came, and the day its delivery arrived.
    pub original_source: &'static str,
    pub original_received_on: Option<NaiveDate>,
    /// The Vorgänge of the later line.
    pub case_ids: Vec<Uuid>,
    /// `mark`, or why the line is left: `ambiguous` (no rule decides which line it is), `booked`,
    /// `assigned` (an assignment, a tax payment or a payout names it), `proposed`, `answered`, `closed`.
    pub action: &'static str,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DuplicatesMarked {
    pub bank_account_id: Uuid,
    pub applied: bool,
    /// Rows with action `mark`: marked (applied) or to be marked (dry run).
    pub marked: usize,
    pub left: usize,
    pub rows: Vec<DuplicateRow>,
}

pub struct BankTransactionMarkDuplicates;

impl Command for BankTransactionMarkDuplicates {
    const NAME: &'static str = "bank_transaction.mark_duplicates";
    const DESCRIPTION: &'static str = "One-off repair, run per Mandant and Bankkonto by an operator after the owner saw the dry run: finds Bankumsätze of a later delivery that repeat lines of an earlier delivery from another source (a fetch after a file, or the reverse) by the pairing rule of bank_transaction.deliver, and lists them (apply false, the default). With apply true it marks each pair the rule decides whose later line is untouched (no Buchung, no assignment, no proposal, no answered question): the line leaves balances, lists and matching and its Vorgang is closed; nothing is deleted. A line no rule decides is listed as ambiguous and left.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MarkDuplicates;
    type Output = DuplicatesMarked;
    async fn handle(p: MarkDuplicates, ctx: &mut Ctx) -> Result<DuplicatesMarked, Error> {
        let k = bankkonto(ctx, p.bank_account_id).await?;
        let alle: Vec<Gehalten> = gehalten_laden(ctx, k.bankkonto_id)
            .await?
            .into_iter()
            .filter(|g| g.id.is_some())
            .collect();
        // Deliveries in the order they came, each against the lines kept before it.
        let mut frueher: Vec<Gehalten> = vec![];
        let mut paare: Vec<(Gehalten, Gehalten, bool)> = vec![];
        for lieferung in alle.chunk_by(|x, y| x.einlieferung == y.einlieferung) {
            let n = lieferung.len();
            let a = Auszug {
                format: if lieferung[0].aus_datei { "csv" } else { "api" },
                iban: None,
                konto: None,
                nummer: None,
                salden: None,
                anfangsdatum_fehlt: false,
                zeilen: lieferung.iter().map(zeile).collect(),
                waehrung: None,
                abgerufen: false,
            };
            let pg = per_gegenueber(&frueher, &a, &vec![vec![]; n], &vec![false; n]);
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
        let mut out = DuplicatesMarked {
            bank_account_id: k.bankkonto_id,
            applied: p.apply,
            marked: 0,
            left: 0,
            rows: vec![],
        };
        for (spaet, frueh, entschieden) in paare {
            let id = spaet.id.expect("a stored line");
            let faelle: Vec<(Uuid, Option<String>)> = sqlx::query_as(
                "select v.id, case when v.zustand = 'gebucht' or v.gebucht_am is not null then 'booked'
                                   when v.vorschlag is not null then 'proposed'
                                   when exists(select 1 from rueckfrage r where r.vorgang_id = v.id and r.zustand <> 'offen') then 'answered'
                                   when v.zustand not in ('neu', 'gelesen', 'rueckfrage') then 'closed' end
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
            let action = match (entschieden, zugeordnet, faelle.iter().find_map(|(_, g)| g.as_deref())) {
                (false, _, _) => "ambiguous",
                (_, _, Some("booked")) => "booked",
                (_, true, _) => "assigned",
                (_, _, Some("proposed")) => "proposed",
                (_, _, Some("answered")) => "answered",
                (_, _, Some(_)) => "closed",
                _ => "mark",
            };
            if action == "mark" {
                out.marked += 1;
                if p.apply {
                    markieren(ctx, &spaet, &frueh, &faelle).await?;
                }
            } else {
                out.left += 1;
            }
            out.rows.push(DuplicateRow {
                bank_transaction_id: id,
                posting_date: spaet.buchungstag,
                counterparty: spaet.name.clone(),
                original_id: frueh.id.expect("a stored line"),
                original_posting_date: frueh.buchungstag,
                original_source: if frueh.aus_datei { "file" } else { "api" },
                original_received_on: frueh.eingegangen,
                case_ids: faelle.iter().map(|(v, _)| *v).collect(),
                action,
            });
        }
        if p.apply && out.marked > 0 {
            ctx.emit(
                "bank_transaction.duplicates_marked",
                serde_json::json!({ "bankkonto_id": k.bankkonto_id, "anzahl": out.marked }),
            );
        }
        Ok(out)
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

/// Marks `spaet` as `frueh` read again and closes its Vorgänge.
async fn markieren(
    ctx: &mut Ctx,
    spaet: &Gehalten,
    frueh: &Gehalten,
    faelle: &[(Uuid, Option<String>)],
) -> Result<(), Error> {
    let line = serde_json::json!({
        "posting_date": spaet.buchungstag, "amount": spaet.betrag, "name": spaet.name, "iban": spaet.iban,
        "remittance_info": spaet.text, "bank_reference": spaet.bankreferenz,
    });
    sqlx::query(
        "insert into bankumsatz_duplicate (mandant_id, umsatz_id, original_id, line, marked_at, actor) values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(ctx.target.id())
    .bind(spaet.id)
    .bind(frueh.id)
    .bind(line)
    .bind(ctx.now)
    .bind(crate::actor_json(ctx)?)
    .execute(ctx.db())
    .await?;
    let notiz = format!(
        "Derselbe Bankumsatz wie der vom {} aus {} (doppelt eingelesen).",
        crate::DE.tag(frueh.buchungstag),
        if frueh.aus_datei {
            "der Datei"
        } else {
            "einer früheren Lieferung"
        }
    );
    for (v, _) in faelle {
        crate::eingang::erledigen(ctx, *v, CLOSED_AS_DUPLICATE, Some(&notiz)).await?;
    }
    Ok(())
}
