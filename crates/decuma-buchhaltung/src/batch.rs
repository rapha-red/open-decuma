//! What of the books may stand in a batch (ADR 0056), each item checked when it runs, and the open
//! questions one answer fits. Closed lists: a question of another kind, a case something holds, a
//! proposal that was changed and a bank match that is not the only one are decided one by one.

use std::collections::BTreeMap;

use decuma_commands::batch::{Checked, excluded, seen};
use decuma_commands::{Command, Ctx, Error, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::Serialize;
use serde_json::{Value, json};

use crate::eingang::{AntwortPayload, Felder, Leer, Schritt, Vorschlag};
use crate::erfassung::Erfassung;
use crate::kategorie_vorschlag::{SEAT_CHANGE, steuerschuld_antwort};
use crate::reading::{QUESTION, QuestionKind, flag_gates, stored_flags};

const CATEGORY: &str = "kategorie_waehlen";

/// What a person sees of a case's proposal (`v` the vorgang), hashed as `seen` by inbox.list and
/// compared when an item of a batch books it.
pub(crate) const SEEN: &str = "case when v.zustand = 'vorgeschlagen' then jsonb_build_object('proposal', v.vorschlag,
    'belegdaten', (select d.id from beleg b join belegdaten d on d.beleg_id = b.id
       where b.vorgang_id = v.id order by d.erfasst_am desc, d.nr desc limit 1)) end";

/// A Beleg of the case (`v`) that came by a mail whose sender is not authenticated: nothing of it is
/// decided in a batch, as no Regel handles it alone.
const UNVERIFIED: &str = "exists(select 1 from beleg b join email_nachricht e on e.einlieferung_id = b.einlieferung_id
    where b.vorgang_id = v.id and not e.absender_geprueft)";

/// An open question with what decides whether one answer fits it and others.
struct Open {
    id: Uuid,
    case: Uuid,
    kind: String,
    answers: Vec<String>,
    about: Value,
    held: Vec<String>,
    /// Open questions of its case.
    open: i64,
    data: Felder,
    /// The Belegdaten record and the proposal the person saw.
    shown: Value,
    unverified: bool,
}

type OpenRow = (
    Uuid,
    Uuid,
    String,
    Value,
    Option<Value>,
    Option<Value>,
    i64,
    Option<Value>,
    Value,
    bool,
);

async fn open_questions(ctx: &mut Ctx, id: Option<Uuid>) -> Result<Vec<Open>, Error> {
    let rows: Vec<OpenRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select r.id, r.vorgang_id, r.art, r.antworten, r.bezug, v.held,
                (select count(*) from rueckfrage o where o.vorgang_id = r.vorgang_id and o.zustand = 'offen'),
                (select d.felder from beleg b join belegdaten d on d.beleg_id = b.id
                  where b.vorgang_id = r.vorgang_id order by d.erfasst_am desc, d.nr desc limit 1),
                jsonb_build_object('proposal', v.vorschlag, 'belegdaten', (select d.id from beleg b
                  join belegdaten d on d.beleg_id = b.id
                  where b.vorgang_id = r.vorgang_id order by d.erfasst_am desc, d.nr desc limit 1)),
                {UNVERIFIED}
           from rueckfrage r join vorgang v on v.id = r.vorgang_id
          where r.zustand = 'offen' and ($1::uuid is null or r.id = $1) order by r.erstellt_am, r.id"
    )))
    .bind(id)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, case, kind, answers, about, held, open, data, shown, unverified)| Open {
                id,
                case,
                kind,
                answers: serde_json::from_value(answers).unwrap_or_default(),
                about: about.unwrap_or_default(),
                held: held.and_then(|h| serde_json::from_value(h).ok()).unwrap_or_default(),
                open,
                data: data.and_then(|d| serde_json::from_value(d).ok()).unwrap_or_default(),
                shown,
                unverified,
            },
        )
        .collect())
}

impl Open {
    /// The facts all questions of one answer share: kind, issuer, text and answers (the issuer by name and by what
    /// identifies it). A refusal for
    /// every other kind (the recipient of an invoice among them), for a Beleg from an unauthenticated
    /// mail and where more than this question is open on the case: those need a look at the page or
    /// are a judgement of their own.
    fn facts(&self) -> Result<Value, Error> {
        let single = || {
            excluded(
                "this question needs a look at its Beleg",
                "diese Frage braucht einen Blick auf den Beleg.",
            )
        };
        let own: &[&str] = match self.kind.as_str() {
            // The seat decides the answer: a look at the Beleg.
            CATEGORY if self.about["seat_unknown"] == true => return Err(single()),
            CATEGORY if !self.answers.iter().any(|a| steuerschuld_antwort(a)) => &[],
            QUESTION
                if self.about["question_kind"] == json!(QuestionKind::Category)
                    && self.about["free_text"] != true
                    && self.about["invoice_defect"] != true =>
            {
                &["reading_question"]
            }
            _ => return Err(single()),
        };
        if self.unverified || self.open != 1 || self.held.iter().any(|h| !own.contains(&h.as_str())) {
            return Err(single());
        }
        let issuer = self
            .data
            .aussteller
            .as_ref()
            .map(|a| a.wert.trim())
            .filter(|a| !a.is_empty());
        let mut answers: Vec<&str> = self.answers.iter().map(String::as_str).collect();
        answers.sort_unstable();
        Ok(json!({
            "kind": self.kind,
            "issuer": issuer.ok_or_else(single)?,
            "issuer_key": crate::reading::issuer_key(&self.data),
            "issuer_ust_idnr": self.data.issuer_ust_idnr.as_ref().map(|x| &x.wert),
            "question": self.about["frage_en"],
            "answers": answers,
        }))
    }

    async fn decision(&self, ctx: &mut Ctx) -> Result<OpenDecision, Error> {
        let s = ctx.sprache;
        let (line, amount) = case_item(ctx, self.case).await?;
        let v = &self.about["vorschlag"];
        let proposal = v["antwort"]
            .as_str()
            .or(self.about["proposed"].as_str())
            .map(String::from);
        // The decision port's stored answer for the line the question asks about (ADR 0062).
        let confidence = match (self.about["zeile"].as_u64(), &proposal) {
            (Some(line), Some(p)) => crate::auto_booking::confidence(ctx, self.case, line as usize, p).await?,
            _ => None,
        };
        let mut reason_codes = self.held.clone();
        reason_codes.extend(serde_json::from_value::<Vec<String>>(v["gruende"].clone()).unwrap_or_default());
        Ok(OpenDecision {
            question_id: self.id,
            case_id: self.case,
            kind: self.kind.clone(),
            decided_by: decided_by(
                &self.kind,
                &self.about,
                ctx.personal(crate::eingang::answered_by(&self.kind)),
            ),
            question: self.about[s.pick("frage_en", "frage_de")]
                .as_str()
                .unwrap_or_default()
                .into(),
            answers: self
                .answers
                .iter()
                .map(|a| Schritt {
                    code: a.clone(),
                    text: crate::eingang::answer_text(a, &self.about, s),
                })
                .collect(),
            proposal,
            confidence,
            reason_codes,
            command: crate::eingang::answered_by(&self.kind).into(),
            line,
            amount,
            source: source(&self.kind),
            settled_by: settled_by(ctx, &self.kind, self.case).await?,
        })
    }

    /// What the person saw of it, hashed (question.groups `seen`).
    fn seen(&self, facts: &Value) -> Value {
        json!({ "facts": facts, "about": self.about, "shown": self.shown })
    }
}

/// Whether the last reading of a Beleg of the case flagged what decides a booking, also beside its
/// question: that needs a look at the page.
async fn flagged(ctx: &mut Ctx, case: Uuid) -> Result<bool, Error> {
    let belege: Vec<Uuid> = sqlx::query_scalar("select id from beleg where vorgang_id = $1")
        .bind(case)
        .fetch_all(ctx.db())
        .await?;
    for b in belege {
        if stored_flags(ctx, b).await?.into_iter().any(flag_gates) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn needs_a_look() -> Error {
    excluded(
        "the reading flagged something on the Beleg",
        "beim Lesen ist am Beleg etwas aufgefallen.",
    )
}

/// `question.answer` in a batch: the facts of the question, and one answer without details.
pub(crate) async fn answer(p: AntwortPayload, ctx: &mut Ctx) -> Result<Checked, Error> {
    // Not open any more: the handler says so, as outside a batch.
    let Some(q) = open_questions(ctx, Some(p.rueckfrage_id)).await?.pop() else {
        crate::eingang::offene_rueckfrage(ctx, p.rueckfrage_id).await?;
        return Err(crate::internal("a question neither open nor closed"));
    };
    let facts = q.facts()?;
    if flagged(ctx, q.case).await? {
        return Err(needs_a_look());
    }
    if !p.inputs.is_empty() || p.antwort == SEAT_CHANGE.0 {
        return Err(excluded(
            "an answer with details of its own",
            "eine Antwort mit eigenen Angaben.",
        ));
    }
    Ok(Checked {
        seen: Some(q.seen(&facts)),
        group: json!({ "answer": p.antwort, "facts": facts }),
    })
}

/// `buchung.record` in a batch: the proposal of a case, unchanged; nothing holds the case, nothing is
/// asked about it and no Beleg of it came by an unauthenticated mail.
pub(crate) async fn record(p: Erfassung, ctx: &mut Ctx) -> Result<Checked, Error> {
    let case = p
        .vorgang_id
        .ok_or_else(|| excluded("a capture without a case", "eine Erfassung ohne Vorgang."))?;
    type Row = (String, Option<Value>, Option<Value>, bool, Option<Value>, bool);
    let row: Option<Row> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select v.zustand, v.vorschlag, v.held,
                    exists(select 1 from rueckfrage r where r.vorgang_id = v.id and r.zustand = 'offen'), {SEEN}, {UNVERIFIED}
             from vorgang v where v.id = $1"
        )))
        .bind(case)
        .fetch_optional(ctx.db())
        .await?;
    let (state, proposal, held, asked, shown, unverified) =
        row.ok_or_else(|| crate::not_found("Vorgang", "Diesen Vorgang"))?;
    let held = held.is_some_and(|h| h.as_array().is_none_or(|a| !a.is_empty()));
    if state != "vorgeschlagen" || held || asked || unverified {
        return Err(excluded(
            "the case is no proposal, or something holds it",
            "der Vorgang ist kein Vorschlag, oder etwas hält ihn an.",
        ));
    }
    if flagged(ctx, case).await? {
        return Err(needs_a_look());
    }
    let of_case = |e: &Erfassung| {
        crate::json(&Erfassung {
            vorgang_id: Some(case),
            ..e.clone()
        })
    };
    let same = match proposal.and_then(|v| serde_json::from_value::<Vorschlag>(v).ok()) {
        Some(v) => of_case(&v.erfassung)? == of_case(&p)?,
        None => false,
    };
    if !same {
        return Err(excluded(
            "this differs from the proposal",
            "das weicht vom Vorschlag ab.",
        ));
    }
    Ok(Checked {
        group: Value::Null,
        seen: shown,
    })
}

// ---------- the groups one answer fits ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct QuestionGroupItem {
    pub question_id: Uuid,
    pub case_id: Uuid,
    /// For `seen` of its item of command.batch.
    pub seen: String,
    /// Issuer, date and invoice number of its Beleg.
    pub line: String,
    pub amount: Option<Betrag>,
    /// ISO 4217, when not EUR.
    pub currency: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct QuestionGroup {
    #[serde(rename = "kind")]
    pub kind: String,
    pub question: String,
    pub issuer: String,
    pub answers: Vec<Schritt>,
    pub count: usize,
    /// The sum of the EUR amounts.
    pub total: Betrag,
    /// Items with another currency or no amount, not in `total`.
    pub without_total: usize,
    pub items: Vec<QuestionGroupItem>,
}

/// Who decides an open question: `personal` stays a person's whatever is granted;
/// `delegable` is the person's or an API-Schlüssel's the Inhaber granted the class decision; a
/// `program` with the class of its Command answers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecidedBy {
    Personal,
    Delegable,
    Program,
}

/// One open question with what an agent needs to decide it or hand it to the person.
#[derive(Serialize, schemars::JsonSchema)]
pub struct OpenDecision {
    pub question_id: Uuid,
    pub case_id: Uuid,
    pub kind: String,
    pub decided_by: DecidedBy,
    pub question: String,
    pub answers: Vec<Schritt>,
    /// The answer proposed beside the question (by the reading, the decision port or a program's
    /// earlier answer), to preselect; null without one.
    pub proposal: Option<String>,
    /// The confidence the decision port gave the proposal, from its stored answer; null otherwise.
    pub confidence: Option<f64>,
    /// Codes of what holds the case and what the proposal rests on.
    pub reason_codes: Vec<String>,
    /// The Command that answers it.
    pub command: String,
    /// Issuer, date and invoice number of its Beleg.
    pub line: String,
    pub amount: Option<Betrag>,
    /// The document of the knowledge base the question rests on, where one is named.
    pub source: Option<&'static str>,
    /// Another Command that settles it instead of its answers: a bank line at the tax office is a
    /// tax payment of the payment plan. Null otherwise.
    pub settled_by: Option<SettledBy>,
}

/// A Command beside the answers, with the payload as far as the question knows it.
#[derive(Serialize, schemars::JsonSchema)]
pub struct SettledBy {
    pub command: &'static str,
    pub payload: Value,
    /// The query whose row completes the payload.
    pub find_with: &'static str,
    pub next_step: String,
}

/// The tax payment route of a bank line without Beleg at the tax office (kb verwaltung/
/// steuerzahlungen-und-vorauszahlungen.md).
async fn settled_by(ctx: &mut Ctx, kind: &str, case: Uuid) -> Result<Option<SettledBy>, Error> {
    if kind != "bankumsatz_ohne_beleg" {
        return Ok(None);
    }
    let line: Option<(Uuid, Option<String>, String, chrono::NaiveDate)> = sqlx::query_as(
        "select u.id, u.name, u.verwendungszweck, u.buchungstag from bankumsatz_vorgang bv
           join bankumsatz u on u.id = bv.umsatz_id where bv.vorgang_id = $1 order by u.buchungstag, u.id limit 1",
    )
    .bind(case)
    .fetch_optional(ctx.db())
    .await?;
    let Some((u, name, text, day)) = line else {
        return Ok(None);
    };
    let stnr: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?;
    if !crate::abgleich::tax_office_line(name.as_deref(), &text, stnr.as_deref().unwrap_or_default()) {
        return Ok(None);
    }
    use chrono::Datelike;
    Ok(Some(SettledBy {
        command: "tax_payment.reconcile",
        payload: json!({ "year": day.year(), "bank_transaction_id": u }),
        find_with: "tax_payment.plan",
        next_step: ctx.sprache.pick(
            "The row of tax_payment.plan for that year whose candidate is this bank line gives the schluessel; then tax_payment.reconcile (or tax_payment.record for a row not paid yet). A payment the plan does not list is answered here.",
            "Die Zeile des Zahlungsplans (tax_payment.plan) dieses Jahres, deren Kandidat dieser Bankumsatz ist, nennt den Schlüssel; dann tax_payment.reconcile (oder tax_payment.record für eine noch nicht bezahlte Zeile). Eine Zahlung, die der Plan nicht führt, wird hier beantwortet.",
        ).into(),
    }))
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct QuestionGroups {
    /// Two or more questions one answer fits, the largest first.
    pub groups: Vec<QuestionGroup>,
    /// Every open question one by one, oldest first, with who decides it.
    pub open: Vec<OpenDecision>,
}

/// Whether a question is the person's to answer (or her delegate's): every check of the answer that
/// keeps it with a person.
pub(crate) fn decided_by(kind: &str, about: &Value, personal: bool) -> DecidedBy {
    use crate::reading::{DATE_READINGS, HANDWRITTEN, RECORD_ONLY, TIP_RECIPIENT};
    // Answered by a Command only a person runs: never delegated.
    if personal {
        return DecidedBy::Personal;
    }
    let person = kind == crate::anlage::ASSET_QUESTION
        || about[crate::kategorie_vorschlag::SEAT_QUESTION] == true
        || about.get(DATE_READINGS).is_some()
        || about[RECORD_ONLY] == true
        || about[HANDWRITTEN] == true
        || about[TIP_RECIPIENT] == true;
    if person {
        DecidedBy::Delegable
    } else {
        DecidedBy::Program
    }
}

/// The document of the knowledge base a kind of question rests on.
fn source(kind: &str) -> Option<&'static str> {
    Some(match kind {
        crate::anlage::ASSET_QUESTION => "buchfuehrung/hardware-gwg-nutzungsdauer.md",
        "anfangssaldo" => "jahresabschluss/jahreswechsel-eroeffnung-und-festschreibung.md",
        "bankumsatz_ohne_beleg" | QUESTION => "buchfuehrung/belegfunktion-und-aufbewahrung.md",
        _ => return None,
    })
}

pub struct Groups;

impl Command for Groups {
    const NAME: &'static str = "question.groups";
    const DESCRIPTION: &'static str = "The open decisions: the questions one answer fits (same kind, issuer, facts and answers) with count, total and their questions, for command.batch with question.answer (a question that needs a look at its Beleg is in no group); and every open question one by one (open) with who decides it (personal, delegable, program), the proposal, reason codes, the answering Command, its line, amount and source. Investigate with case.get, beleg.get, question.precedents, report.trial_balance and filing.get.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = QuestionGroups;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<QuestionGroups, Error> {
        let hidden = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let teil = mixed_cases(ctx, &hidden).await?;
        let s = ctx.sprache;
        let mut by: BTreeMap<String, QuestionGroup> = BTreeMap::new();
        let mut open = vec![];
        for q in open_questions(ctx, None).await? {
            // A case with a payroll Beleg or a hidden statement is listed for nobody who cannot see it.
            if hidden.contains_key(&q.case) || hidden.contains_key(&q.id) || teil.contains(&q.case) {
                continue;
            }
            open.push(q.decision(ctx).await?);
            let Ok(facts) = q.facts() else { continue };
            if flagged(ctx, q.case).await? {
                continue;
            }
            let issuer = facts["issuer"].as_str().unwrap_or_default().to_string();
            let g = by.entry(facts.to_string()).or_insert_with(|| QuestionGroup {
                kind: q.kind.clone(),
                question: q.about[s.pick("frage_en", "frage_de")]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                issuer: issuer.clone(),
                answers: q
                    .answers
                    .iter()
                    .filter(|a| *a != SEAT_CHANGE.0)
                    .map(|a| Schritt {
                        code: a.clone(),
                        text: crate::eingang::answer_text(a, &q.about, s),
                    })
                    .collect(),
                count: 0,
                total: Betrag::ZERO,
                without_total: 0,
                items: vec![],
            });
            let currency = q.data.waehrung.as_ref().map(|w| w.wert.clone()).filter(|w| w != "EUR");
            let amount = q.data.brutto_gesamt();
            match amount.filter(|_| currency.is_none()) {
                Some(b) => g.total += b,
                None => g.without_total += 1,
            }
            g.count += 1;
            g.items.push(QuestionGroupItem {
                question_id: q.id,
                case_id: q.case,
                seen: seen(&q.seen(&facts)),
                line: line(&q.data, s),
                amount,
                currency,
            });
        }
        let mut groups: Vec<QuestionGroup> = by.into_values().filter(|g| g.count > 1).collect();
        groups.sort_by(|a, b| b.count.cmp(&a.count).then(a.issuer.cmp(&b.issuer)));
        Ok(QuestionGroups { groups, open })
    }
}

fn line(f: &Felder, s: Sprache) -> String {
    [
        f.aussteller.as_ref().map(|a| a.wert.clone()),
        f.belegdatum.as_ref().map(|d| s.tag(d.wert)),
        f.rechnungsnummer.as_ref().map(|n| n.wert.clone()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

/// What a decision on a case concerns, for its audit and the amount limit of a delegated decision:
/// the line of its newest Belegdaten and their gross amount, else its Bankumsatz.
pub(crate) async fn case_item(ctx: &mut Ctx, case: Uuid) -> Result<(String, Option<Betrag>), Error> {
    let data: Option<Value> = sqlx::query_scalar(
        "select d.felder from beleg b join belegdaten d on d.beleg_id = b.id
          where b.vorgang_id = $1 order by d.erfasst_am desc, d.nr desc limit 1",
    )
    .bind(case)
    .fetch_optional(ctx.db())
    .await?;
    // A case with Belegdaten counts their euro gross only; without one (another currency, none read)
    // it is not known, the limit counts it as major.
    if let Some(d) = data {
        return Ok(match serde_json::from_value::<Felder>(d) {
            Ok(f) => {
                let eur = f.waehrung.as_ref().is_none_or(|w| w.wert.eq_ignore_ascii_case("EUR"));
                (line(&f, ctx.sprache), f.brutto_gesamt().filter(|_| eur))
            }
            Err(_) => (case.to_string(), None),
        });
    }
    // Without Belegdaten: its bank lines (linked, or the one its question is about), their absolute
    // euro amounts summed (`bankumsatz.betrag` is in euro). None: not known.
    let bank: Vec<(String, Betrag)> = sqlx::query_as(
        "select concat_ws(', ', u.name, u.buchungstag::text, u.verwendungszweck), abs(u.betrag) from bankumsatz u
          where u.id in (select umsatz_id from bankumsatz_vorgang where vorgang_id = $1
                         union select (bezug->>'bankumsatz_id')::uuid from rueckfrage
                          where vorgang_id = $1 and bezug ? 'bankumsatz_id')
          order by u.buchungstag, u.id",
    )
    .bind(case)
    .fetch_all(ctx.db())
    .await?;
    let amount = (!bank.is_empty()).then(|| bank.iter().map(|b| b.1).sum());
    let text = bank.first().map_or_else(|| case.to_string(), |b| b.0.clone());
    Ok((text, amount))
}

/// The counterparty of a case: the issuer of its newest Belegdaten, else the payer or payee of its
/// Bankumsatz, normalised.
async fn counterparty(ctx: &mut Ctx, case: Uuid) -> Result<Option<String>, Error> {
    let data: Option<Value> = sqlx::query_scalar(
        "select d.felder from beleg b join belegdaten d on d.beleg_id = b.id
          where b.vorgang_id = $1 order by d.erfasst_am desc, d.nr desc limit 1",
    )
    .bind(case)
    .fetch_optional(ctx.db())
    .await?;
    if let Some(f) = data.and_then(|d| serde_json::from_value::<Felder>(d).ok()) {
        return Ok(crate::reading::issuer_key(&f));
    }
    let bank: Option<Option<String>> = sqlx::query_scalar(
        "select coalesce(nullif(u.iban, ''), u.name) from bankumsatz_vorgang bv join bankumsatz u on u.id = bv.umsatz_id
          where bv.vorgang_id = $1 limit 1",
    )
    .bind(case)
    .fetch_optional(ctx.db())
    .await?;
    Ok(bank
        .flatten()
        .map(|k| crate::reading::plain(&k))
        .filter(|k| !k.is_empty()))
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrecedentsPayload {
    pub question_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct QuestionPrecedent {
    pub question_id: Uuid,
    pub case_id: Uuid,
    pub answer: Option<String>,
    pub answered_at: Option<chrono::DateTime<chrono::Utc>>,
    pub line: String,
    pub amount: Option<Betrag>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Precedents {
    /// Answered questions of the same kind on the same counterparty, newest first (at most 20).
    pub precedents: Vec<QuestionPrecedent>,
}

/// The cases with a payroll Beleg or a hidden bank statement beside others: their questions are
/// listed for nobody who cannot see that Beleg.
async fn mixed_cases(
    ctx: &mut Ctx,
    hidden: &BTreeMap<Uuid, decuma_mandant::richtlinie::Lohnzeile>,
) -> Result<Vec<Uuid>, Error> {
    let belege: Vec<Uuid> = hidden
        .keys()
        .copied()
        .chain(decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?)
        .collect();
    Ok(
        sqlx::query_scalar("select distinct vorgang_id from beleg where id = any($1) and vorgang_id is not null")
            .bind(&belege)
            .fetch_all(ctx.db())
            .await?,
    )
}

/// How the Mandant answered the same question for the same counterparty before.
pub struct PrecedentsQuery;

impl Command for PrecedentsQuery {
    const NAME: &'static str = "question.precedents";
    const DESCRIPTION: &'static str = "The Mandant's earlier answers to the same kind of question for the same counterparty (issuer of the Beleg, else payer or payee of the Bankumsatz), newest first: to reason on a question before deciding it.";
    const KIND: Kind = Kind::Query;
    type Payload = PrecedentsPayload;
    type Output = Precedents;
    async fn handle(p: PrecedentsPayload, ctx: &mut Ctx) -> Result<Precedents, Error> {
        let hidden = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let teil = mixed_cases(ctx, &hidden).await?;
        let shown = |c: &Uuid, q: &Uuid| !hidden.contains_key(c) && !hidden.contains_key(q) && !teil.contains(c);
        let q: Option<(Uuid, String)> = sqlx::query_as("select vorgang_id, art from rueckfrage where id = $1")
            .bind(p.question_id)
            .fetch_optional(ctx.db())
            .await?;
        let Some((case, kind)) = q.filter(|(c, _)| shown(c, &p.question_id)) else {
            return Err(crate::not_found("Rückfrage", "Diese Rückfrage"));
        };
        let Some(key) = counterparty(ctx, case).await? else {
            return Ok(Precedents { precedents: vec![] });
        };
        type Row = (Uuid, Uuid, Option<String>, Option<chrono::DateTime<chrono::Utc>>);
        let rows: Vec<Row> = sqlx::query_as(
            "select id, vorgang_id, antwort, beantwortet_am from rueckfrage
              where art = $1 and zustand = 'beantwortet' and id <> $2 order by beantwortet_am desc nulls last, id",
        )
        .bind(&kind)
        .bind(p.question_id)
        .fetch_all(ctx.db())
        .await?;
        let mut precedents = vec![];
        // ponytail: two queries per answered question of the kind until 20 match; one SQL on the
        // counterparty if a Mandant's answered questions of one kind grow into the thousands.
        for (id, c, answer, answered_at) in rows {
            if precedents.len() == 20 {
                break;
            }
            if !shown(&c, &id) || counterparty(ctx, c).await?.as_deref() != Some(&key) {
                continue;
            }
            let (line, amount) = case_item(ctx, c).await?;
            precedents.push(QuestionPrecedent {
                question_id: id,
                case_id: c,
                answer,
                answered_at,
                line,
                amount,
            });
        }
        Ok(Precedents { precedents })
    }
}
