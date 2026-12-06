//! An advance received as a Kleinunternehmer for a turnover under regular taxation (kb
//! umsatzsteuer/kleinunternehmer-19-ustg.md, "Anzahlung vor dem Übergang zur Regelbesteuerung"; catalog
//! ustva-ku-025). From an earlier calendar year than the supply: its tax is Nachsteuer, Kennzahl 65 of the period of
//! the supply, under Soll and Ist (Anleitung USt 1 E 2026 zu Zeile 46). The limit crossed within the year, Soll,
//! supply and rest after it: the period of the supply, Kennzahl 81 (Abschnitt 19.7 Abs. 1 Satz 4 UStAE). Else the
//! period is asked without a proposal, and the periods of regular taxation among the answers wait; a period wholly
//! under § 19 Abs. 1 UStG never waits.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::journal::{self, KLEINUNTERNEHMER, Line, Neu, Rolle, Seite};
use crate::zahlung::{self, Zaehlt, faellig, faellig_basis};
use crate::{DE, not_found, regeln};

/// Where a person says the advance counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "KuAdvanceCounts")]
pub enum Counts {
    /// The period of its receipt.
    Receipt,
    /// The period in which the limit was crossed.
    Crossing,
    /// The period of the supply.
    Supply,
    /// The period of the rest payment.
    Rest,
    /// The turnover is not taxed (everything was received before the crossing).
    NotTaxable,
}

/// What decides an advance.
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    pub paid: NaiveDate,
    pub supply: NaiveDate,
    /// The first day under regular taxation after the receipt.
    pub change: NaiveDate,
    /// The change is the crossing of a limit within the year, not the turn of the year.
    pub by_limit: bool,
    /// Istversteuerung for the supply.
    pub ist: bool,
    /// The first payment from the change on.
    pub rest: Option<NaiveDate>,
    /// Everything was received before the change.
    pub full: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Kennzahl 65 of the period of the supply.
    Nachsteuer,
    /// With the supply, Kennzahl 81 or 86.
    WithSupply,
    /// Asked; the periods of these days wait.
    Ask(Vec<Counts>, Vec<NaiveDate>),
}

impl Facts {
    /// None: the turnover stays under § 19 Abs. 1 UStG.
    pub fn verdict(&self) -> Option<Verdict> {
        use Counts::*;
        if self.supply >= self.change {
            return Some(if self.paid.year() < self.supply.year() {
                Verdict::Nachsteuer
            } else if self.full {
                let mut answers = vec![Receipt, Supply, NotTaxable];
                let mut days = vec![self.supply];
                if self.ist {
                    answers.insert(1, Crossing);
                    days.insert(0, self.change);
                }
                Verdict::Ask(answers, days)
            } else if self.ist {
                let days = [Some(self.change), Some(self.supply), self.rest];
                Verdict::Ask(
                    vec![Receipt, Crossing, Supply, Rest],
                    days.into_iter().flatten().collect(),
                )
            } else {
                Verdict::WithSupply
            });
        }
        // Supplied under § 19: taxed only when the limit is crossed before a rest is received (Abschnitt 19.7
        // Abs. 1 Satz 1 to 4 UStAE), not by the turn of the year.
        let rest = self.rest.filter(|_| self.by_limit)?;
        Some(Verdict::Ask(
            vec![Receipt, Crossing, Supply, Rest],
            vec![self.change, rest],
        ))
    }
    fn day(&self, c: Counts) -> NaiveDate {
        match c {
            Counts::Receipt => self.paid,
            Counts::Crossing => self.change,
            Counts::Rest => self.rest.unwrap_or(self.supply),
            Counts::Supply | Counts::NotTaxable => self.supply,
        }
    }
    /// The answer leads to a period under § 19: declared by hand.
    pub fn by_hand(&self, c: Counts) -> bool {
        c != Counts::NotTaxable && self.day(c) < self.change
    }
}

/// The Kleinunternehmer status over time.
pub struct Status {
    /// Days from which it applies or not, ascending.
    ku: Vec<(NaiveDate, bool)>,
    limits: Vec<(NaiveDate, String)>,
}

impl Status {
    pub async fn load(ctx: &mut Ctx) -> Result<Status, Error> {
        let rows: Vec<(String, NaiveDate, serde_json::Value)> = sqlx::query_as(
            "select feld, gueltig_ab, wert from stammdaten_stand
             where feld in ('kleinunternehmer', 'kleinunternehmer_wechsel') order by gueltig_ab",
        )
        .fetch_all(ctx.db())
        .await?;
        let (mut ku, mut limits) = (vec![], vec![]);
        for (field, ab, v) in rows {
            match (field.as_str(), v.as_bool(), v.as_str()) {
                ("kleinunternehmer", Some(x), _) => ku.push((ab, x)),
                (_, _, Some(x)) => limits.push((ab, x.to_string())),
                _ => {}
            }
        }
        Ok(Status { ku, limits })
    }
    /// Whether a change to regular taxation is recorded at all.
    fn changes(&self) -> bool {
        self.ku.iter().any(|x| x.1) && self.ku.iter().any(|x| !x.1)
    }
    /// The change after a day under § 19 and whether a limit was crossed; none: not under it, or none after.
    pub fn change_after(&self, day: NaiveDate) -> Option<(NaiveDate, bool)> {
        self.ku.iter().rfind(|(ab, _)| *ab <= day).filter(|x| x.1)?;
        let (change, _) = self.ku.iter().find(|(ab, ku)| *ab > day && !ku)?;
        let cause = self.limits.iter().find(|(ab, _)| ab == change);
        let by_limit = cause.map_or(change.ordinal() != 1, |(_, c)| c == "grenze");
        Some((*change, by_limit))
    }
}

/// A supply of a Posten and its lines with own tax or KLEINUNTERNEHMER, with their own day.
struct Supplied {
    supply: NaiveDate,
    /// The lines, their key's rule under own tax.
    lines: Vec<Line>,
    kleinunternehmer: bool,
}

/// How a line counts for a payment of an advance as a Kleinunternehmer.
pub fn zaehlt(v: &Verdict, ist: bool) -> Zaehlt {
    match v {
        Verdict::Nachsteuer => Zaehlt::Nachsteuer,
        // With the supply: only what exceeds the gross. Asked: nothing until the answer.
        _ if ist => Zaehlt::Nein,
        _ => Zaehlt::Mehrbetrag,
    }
}

/// The day a line was supplied on: its own, else the day of the header when a Korrektur after the crossing moved the
/// line to the rest payment (Abschnitt 19.7 Abs. 1 Satz 6 UStAE).
pub fn supplied(md: NaiveDate, header: Option<NaiveDate>, change: NaiveDate, rest: Option<NaiveDate>) -> NaiveDate {
    match header {
        Some(h) if h < change && rest == Some(md) => h,
        _ => md,
    }
}

/// The verdict on a payment of `betrag` on `paid` for a line of `p` that counts with `md`.
pub(crate) async fn of_line(
    ctx: &mut Ctx,
    st: &Status,
    p: &zahlung::OffenerPosten,
    md: NaiveDate,
    paid: NaiveDate,
    betrag: Betrag,
    new: bool,
) -> Result<Option<(Facts, Verdict)>, Error> {
    let Some((change, by_limit)) = st.change_after(paid) else {
        return Ok(None);
    };
    let real = || p.zahlungen.iter().filter(|z| !z.storniert && z.betrag > Betrag::ZERO);
    let rest = real().map(|z| z.datum).filter(|d| *d >= change).min();
    let before: Betrag = real().filter(|z| z.datum < change).map(|z| z.betrag).sum();
    let supply = supplied(md, p.leistungsdatum, change, rest);
    let f = Facts {
        paid,
        supply,
        change,
        by_limit,
        ist: regeln::status(ctx, md).await?.ist,
        rest,
        full: before + if new { betrag } else { Betrag::ZERO } >= p.betrag,
    };
    Ok((paid < supply).then(|| f.verdict()).flatten().map(|v| (f, v)))
}

/// An advance of [`open`], as a person sees it.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct KuAdvance {
    /// The payment (its buchung_id).
    pub payment_id: Uuid,
    pub open_item_id: Uuid,
    pub invoice_number: Option<String>,
    pub paid_on: NaiveDate,
    pub supplied_on: NaiveDate,
    pub amount: Betrag,
    /// What the amount contains.
    pub net: Betrag,
    pub tax: Betrag,
    pub state: AdvanceState,
    /// The answers possible, while it is asked or answered.
    pub answers: Vec<Counts>,
    pub counts: Option<Counts>,
    /// The days whose periods wait.
    #[serde(skip)]
    pub days: Vec<NaiveDate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "KuAdvanceState")]
pub enum AdvanceState {
    /// The period is asked (kleinunternehmer.set_advance_period).
    Asked,
    /// Answered with a period under § 19: declared by hand, not confirmed yet.
    ByHand,
    /// The invoice still stands as that of a Kleinunternehmer and needs its correction.
    InvoiceToCorrect,
    /// The payment was booked before the change was known and is booked anew.
    PaymentToRebook,
}

struct Item {
    posten: zahlung::OffenerPosten,
    facts: Facts,
    supplied: Supplied,
    vorher: Betrag,
    shown: KuAdvance,
    verdict: Verdict,
    posted: Option<Uuid>,
}

/// The advances a person has to act on.
pub async fn open(ctx: &mut Ctx) -> Result<Vec<KuAdvance>, Error> {
    let mut out = vec![];
    for (item, done) in items(ctx, None).await? {
        if !done {
            out.push(item.shown);
        }
    }
    Ok(out)
}

/// The advances of all payments (or one) with a verdict; done: nothing is left to do.
async fn items(ctx: &mut Ctx, payment: Option<Uuid>) -> Result<Vec<(Item, bool)>, Error> {
    let st = Status::load(ctx).await?;
    let mut out = vec![];
    type Payment = (Uuid, Uuid, NaiveDate, Betrag, bool);
    let nachsteuer =
        "exists(select 1 from buchungszeile l where l.buchung_id = z.buchung_id and l.rolle = 'nachsteuer')";
    let rows: Vec<Payment> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select z.buchung_id, z.posten_id, z.datum, z.betrag, {nachsteuer} from zahlung z
         where z.art = 'forderung' and z.betrag > 0 and z.weg not in ('verrechnung', 'erlass')
           and ($1::uuid is null or z.buchung_id = $1) and ({nachsteuer} or $2 and exists (select 1 from buchungszeile l where l.buchung_id = z.posten_id
             and l.steuerschluessel is not null and coalesce(l.meldedatum, l.leistung_meldedatum) > z.datum))
           and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)
         order by z.datum, z.angelegt_am"
    )))
    .bind(payment)
    .bind(st.changes())
    .fetch_all(ctx.db())
    .await?;
    for (payment_id, posten, paid, amount, has) in rows {
        if st.change_after(paid).is_none() && !has {
            continue;
        }
        let p = zahlung::einer(ctx, posten).await?;
        let vorher: Betrag = p
            .zahlungen
            .iter()
            .filter(|z| !z.storniert && z.buchung_id != payment_id && z.datum < paid)
            .map(|z| z.betrag)
            .sum();
        let answered: Option<(String, bool, Option<Uuid>)> = sqlx::query_as(
            "select counts, declared, buchung_id from ku_advance where zahlung_buchung_id = $1 order by nr desc limit 1",
        )
        .bind(payment_id)
        .fetch_optional(ctx.db())
        .await?;
        let mut found = false;
        for s in supplies(ctx, &p, st.change_after(paid).map(|c| c.0)).await? {
            let md = s.lines[0].meldedatum.unwrap_or(s.supply);
            let Some((facts, verdict)) = of_line(ctx, &st, &p, md, paid, amount, false).await? else {
                continue;
            };
            found = true;
            let share = |rolle: Rolle| -> Betrag {
                s.lines
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.rolle == Some(rolle))
                    .map(|(i, l)| {
                        let steuer = s
                            .lines
                            .get(i + 1)
                            .filter(|n| n.rolle == Some(Rolle::Steuer))
                            .map(|n| n.betrag);
                        let part = |x| match (rolle, steuer) {
                            (Rolle::Basis, Some(t)) => faellig_basis(l.betrag, t, x, p.betrag),
                            _ => faellig(l.betrag, x, p.betrag),
                        };
                        part(vorher + amount) - part(vorher)
                    })
                    .sum()
            };
            let counts: Option<Counts> = answered.as_ref().and_then(|a| serde_json::from_value(json!(a.0)).ok());
            let (state, answers, days) = match &verdict {
                _ if s.kleinunternehmer => {
                    let days = match &verdict {
                        Verdict::Ask(_, d) => d.clone(),
                        _ => vec![s.supply],
                    };
                    (Some(AdvanceState::InvoiceToCorrect), vec![], days)
                }
                Verdict::Nachsteuer => (
                    (!has).then_some(AdvanceState::PaymentToRebook),
                    vec![],
                    vec![facts.supply],
                ),
                Verdict::WithSupply => (has.then_some(AdvanceState::PaymentToRebook), vec![], vec![facts.supply]),
                Verdict::Ask(a, d) => match (counts, &answered) {
                    _ if has => (Some(AdvanceState::PaymentToRebook), vec![], d.clone()),
                    (Some(c), Some((_, declared, _))) if a.contains(&c) => (
                        (facts.by_hand(c) && !declared).then_some(AdvanceState::ByHand),
                        a.clone(),
                        vec![],
                    ),
                    _ => (Some(AdvanceState::Asked), a.clone(), d.clone()),
                },
            };
            let shown = KuAdvance {
                payment_id,
                open_item_id: posten,
                invoice_number: p.rechnungsnummer.clone(),
                paid_on: paid,
                supplied_on: facts.supply,
                amount,
                net: share(Rolle::Basis),
                tax: share(Rolle::Steuer),
                state: state.unwrap_or(AdvanceState::Asked),
                answers,
                counts,
                days,
            };
            out.push((
                Item {
                    posten: p.clone(),
                    facts,
                    supplied: s,
                    vorher,
                    shown,
                    verdict,
                    posted: answered.as_ref().and_then(|a| a.2),
                },
                state.is_none(),
            ));
        }
        // Booked as Nachsteuer, and by the facts of today no advance of a Kleinunternehmer (a Verzicht that reaches
        // back, kb Regel 5): booked anew.
        if has && !found {
            let days: Vec<NaiveDate> = sqlx::query_scalar(
                "select distinct meldedatum from buchungszeile where buchung_id = $1 and rolle = 'nachsteuer'",
            )
            .bind(payment_id)
            .fetch_all(ctx.db())
            .await?;
            let supply = days.iter().max().copied().unwrap_or(paid);
            let facts = Facts {
                paid,
                supply,
                change: paid,
                by_limit: false,
                ist: false,
                rest: None,
                full: false,
            };
            out.push((
                Item {
                    facts,
                    supplied: Supplied {
                        supply,
                        lines: vec![],
                        kleinunternehmer: false,
                    },
                    vorher,
                    shown: KuAdvance {
                        payment_id,
                        open_item_id: posten,
                        invoice_number: p.rechnungsnummer.clone(),
                        paid_on: paid,
                        supplied_on: supply,
                        amount,
                        net: Betrag::ZERO,
                        tax: Betrag::ZERO,
                        state: AdvanceState::PaymentToRebook,
                        answers: vec![],
                        counts: None,
                        days: days.into_iter().chain([paid]).collect(),
                    },
                    posten: p,
                    verdict: Verdict::WithSupply,
                    posted: None,
                },
                false,
            ));
        }
    }
    Ok(out)
}

/// The supplies of a Posten with own tax (or as a Kleinunternehmer), by day. A turnover that is exempt otherwise, or
/// whose tax the customer owes, is none.
async fn supplies(
    ctx: &mut Ctx,
    p: &zahlung::OffenerPosten,
    change: Option<NaiveDate>,
) -> Result<Vec<Supplied>, Error> {
    type Row = (String, String, Betrag, String, NaiveDate, String, NaiveDate);
    let rows: Vec<Row> = sqlx::query_as(
        "select konto, seite, betrag, steuerschluessel, steuerschluessel_ab, rolle,
           coalesce(meldedatum, leistung_meldedatum, $2) from buchungszeile
         where buchung_id = $1 and steuerschluessel is not null and steuerschluessel_ab is not null
           and rolle in ('basis', 'steuer') and not bei_zahlung order by pos",
    )
    .bind(p.buchung_id)
    .bind(p.leistungsdatum.unwrap_or(p.datum))
    .fetch_all(ctx.db())
    .await?;
    let rest = change.and_then(|c| {
        let real = p.zahlungen.iter().filter(|z| !z.storniert && z.betrag > Betrag::ZERO);
        real.map(|z| z.datum).filter(|d| *d >= c).min()
    });
    let mut out: Vec<Supplied> = vec![];
    for (konto, seite, betrag, key, ab, rolle, md) in rows {
        let ku = key == KLEINUNTERNEHMER;
        let (_, rules) = regeln::schluessel(ctx, ab).await?;
        let own = rules
            .iter()
            .any(|r| r.schluessel == key && r.eigene_steuer() && r.anzahlung_bei_zahlung);
        if !ku && !own {
            continue;
        }
        let line = Line {
            konto,
            seite: if seite == "haben" { Seite::Haben } else { Seite::Soll },
            betrag,
            steuerschluessel: Some(key),
            steuerschluessel_ab: Some(ab),
            rolle: Some(if rolle == "basis" { Rolle::Basis } else { Rolle::Steuer }),
            meldedatum: Some(md),
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        };
        let supply = change.map_or(md, |c| supplied(md, p.leistungsdatum, c, rest));
        match out.iter_mut().find(|s| s.kleinunternehmer == ku && s.supply == supply) {
            Some(s) => s.lines.push(line),
            None => out.push(Supplied {
                supply,
                lines: vec![line],
                kleinunternehmer: ku,
            }),
        }
    }
    Ok(out)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdvancePeriodPayload {
    /// payment_id of kleinunternehmer.status, advances.
    pub payment_id: Uuid,
    /// One of its answers.
    pub counts: Counts,
    /// The amount of a period under § 19 was declared by hand.
    #[serde(default)]
    pub declared: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "KuAdvancePeriod")]
pub struct AdvancePeriod {
    pub payment_id: Uuid,
    pub counts: Counts,
    /// The Buchung that moves the advance; null: it counts there already.
    pub buchung_id: Option<Uuid>,
    /// What is left to declare by hand.
    pub by_hand: Option<ByHand>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "KuAdvanceByHand")]
pub struct ByHand {
    pub day: NaiveDate,
    pub net: Betrag,
    pub tax: Betrag,
}

const REASON: (&str, &str) = (
    "the answer decides the period in which tax is declared, which the sources leave open",
    "die Antwort bestimmt den Zeitraum einer Steuer, den die Quellen offen lassen.",
);

pub struct SetAdvancePeriod;

impl Command for SetAdvancePeriod {
    const NAME: &'static str = "kleinunternehmer.set_advance_period";
    // It changes the tax status: a major decision unless the Inhaber takes it off the list.
    const DECISION_AMOUNT: decuma_commands::DecisionAmount = decuma_commands::DecisionAmount::Major;
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Decision;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(REASON);
    const DESCRIPTION: &'static str = "Say in which period an advance counts that was received as a Kleinunternehmer (§ 19 UStG) before the limit was crossed, for a turnover taxed after it, where the sources name none (kleinunternehmer.status lists them with their answers, without a proposal; ask a tax adviser or the Finanzamt). A period under § 19 is declared by hand: the result names the amount, and the point stays open until declared is true. Can be changed. A decision of the person: run by a person, or by an API-Schlüssel the Inhaber granted the class decision.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AdvancePeriodPayload;
    type Output = AdvancePeriod;
    async fn handle(x: AdvancePeriodPayload, ctx: &mut Ctx) -> Result<AdvancePeriod, Error> {
        ctx.require_person_decision(Self::NAME)?;
        let items: Vec<Item> = items(ctx, Some(x.payment_id))
            .await?
            .into_iter()
            .map(|i| i.0)
            .filter(|i| {
                matches!(&i.verdict, Verdict::Ask(a, _) if a.contains(&x.counts)) && !i.supplied.kleinunternehmer
            })
            .collect();
        let Some(first) = items.first() else {
            return Err(
                not_found("advance with this answer", "Eine Anzahlung mit dieser Antwort")
                    .next("kleinunternehmer.status lists the advances and their answers.")
                    .next_de("Wähle eine der angebotenen Antworten."),
            );
        };
        let changed = first.shown.counts != Some(x.counts);
        let mut posted = first.posted.filter(|_| !changed);
        if changed {
            if let Some(b) = first.posted {
                journal::stornieren(ctx, b).await?;
            }
            posted = post(ctx, &items, x.counts).await?;
        }
        let by_hand = first.facts.by_hand(x.counts).then(|| ByHand {
            day: first.facts.day(x.counts),
            net: items.iter().map(|i| i.shown.net).sum(),
            tax: items.iter().map(|i| i.shown.tax).sum(),
        });
        let declared = x.declared && by_hand.is_some();
        sqlx::query(
            "insert into ku_advance (mandant_id, id, zahlung_buchung_id, counts, declared, buchung_id, recorded_at, actor)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(x.payment_id)
        .bind(json!(x.counts).as_str())
        .bind(declared)
        .bind(posted)
        .bind(ctx.now)
        .bind(crate::actor_json(ctx)?)
        .execute(ctx.db())
        .await?;
        if let Some(h) = by_hand.as_ref().filter(|_| !declared) {
            let (en, de) = (
                format!(
                    "Declare {} net and {} tax by hand for the period of {} (Mein ELSTER), then confirm it here (declared).",
                    h.net, h.tax, h.day
                ),
                format!(
                    "Melde {} netto und {} Steuer für den Zeitraum des {} von Hand in Mein ELSTER an und bestätige es dann hier.",
                    DE.eur(h.net),
                    DE.eur(h.tax),
                    DE.tag(h.day)
                ),
            );
            ctx.warn("advance_to_declare_by_hand", &en, &de);
        }
        if x.counts == Counts::NotTaxable {
            ctx.warn(
                "invoice_shows_tax",
                "An invoice of yours that shows tax makes you owe it (§ 14c Abs. 1 UStG): correct it.",
                "Weist deine Rechnung Steuer aus, schuldest du sie (§ 14c Abs. 1 UStG): berichtige sie.",
            );
        }
        Ok(AdvancePeriod {
            payment_id: x.payment_id,
            counts: x.counts,
            buchung_id: posted,
            by_hand: by_hand.filter(|_| !declared),
        })
    }
}

/// The lines that move an advance into the period of the answer: none when it counts there by the invoice. Under
/// Sollversteuerung a pair like an Anzahlung, under Istversteuerung the share due like a payment of that day.
pub fn lines(
    supplied: &[Line],
    facts: &Facts,
    counts: Counts,
    (vorher, betrag, brutto): (Betrag, Betrag, Betrag),
    nicht_faellig: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<Line>, Error> {
    let day = facts.day(counts);
    if counts == Counts::NotTaxable {
        // Taken off the taxed turnover and put into that of § 19, gross.
        let mut out = vec![];
        let mut gross = Betrag::ZERO;
        for l in supplied {
            gross += l.betrag;
            out.push(Line {
                seite: l.seite.gegen(),
                ..l.clone()
            });
        }
        if let Some(l) = supplied.iter().find(|l| l.rolle == Some(Rolle::Basis)) {
            out.push(Line {
                betrag: gross,
                steuerschluessel: Some(KLEINUNTERNEHMER.into()),
                ..l.clone()
            });
        }
        return Ok(out);
    }
    let zaehlt = if facts.ist { Zaehlt::Ist } else { Zaehlt::Anzahlung };
    if !facts.ist && supplied.iter().all(|l| l.meldedatum == Some(day)) {
        return Ok(vec![]);
    }
    let with: Vec<(Line, Zaehlt)> = supplied.iter().map(|l| (l.clone(), zaehlt)).collect();
    zahlung::ist_anteile_aus(&with, vorher, betrag, brutto, day, nicht_faellig)
}

async fn post(ctx: &mut Ctx, items: &[Item], counts: Counts) -> Result<Option<Uuid>, Error> {
    let b = crate::betrieb(ctx, None).await?;
    let heute = ctx.heute();
    let plan = journal::plan(ctx, b, heute, true).await?;
    let pairs = journal::nicht_faellig(&plan);
    let mut zeilen = vec![];
    for i in items {
        let paid = (i.vorher, i.shown.amount, i.posten.betrag);
        zeilen.extend(lines(&i.supplied.lines, &i.facts, counts, paid, &pairs)?);
    }
    if zeilen.is_empty() {
        return Ok(None);
    }
    let p = &items[0].posten;
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum: heute,
            text: format!(
                "Anzahlung als Kleinunternehmer {}",
                p.rechnungsnummer.clone().unwrap_or_default()
            )
            .trim()
            .into(),
            zeilen,
            belege: p.beleg_ids.clone(),
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    Ok(Some(id))
}
