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

#[derive(Serialize, schemars::JsonSchema)]
pub struct QuestionGroups {
    /// Two or more questions one answer fits, the largest first.
    pub groups: Vec<QuestionGroup>,
}

pub struct Groups;

impl Command for Groups {
    const NAME: &'static str = "question.groups";
    const DESCRIPTION: &'static str = "The open questions one answer fits (same kind, issuer, facts and answers): count, total and the questions of each group, for command.batch with question.answer. A question that needs a look at its Beleg is in no group.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = QuestionGroups;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<QuestionGroups, Error> {
        let hidden = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        // Nor of a case with a payroll Beleg or a bank statement beside others: one by one.
        let belege: Vec<Uuid> = hidden
            .keys()
            .copied()
            .chain(decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?)
            .collect();
        let teil: Vec<Uuid> =
            sqlx::query_scalar("select distinct vorgang_id from beleg where id = any($1) and vorgang_id is not null")
                .bind(&belege)
                .fetch_all(ctx.db())
                .await?;
        let s = ctx.sprache;
        let mut by: BTreeMap<String, QuestionGroup> = BTreeMap::new();
        for q in open_questions(ctx, None).await? {
            if hidden.contains_key(&q.case) || hidden.contains_key(&q.id) || teil.contains(&q.case) {
                continue;
            }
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
        Ok(QuestionGroups { groups })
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
