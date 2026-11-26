//! Beitragsschätzung (#133 block 6; kb lohn/sozialversicherung-beitraege.md, "Einzugsstelle,
//! Fälligkeit, Beitragsnachweis"): the contributions of a month are due on its third-last
//! Bankarbeitstag in the expected amount (§ 23 Abs. 1 Satz 2 SGB IV) or in the amount of the
//! previous month (Satz 3); what remains between that and the settled run is the Restbeitrag, due
//! on the third-last Bankarbeitstag of the following month. Both procedures are a setting
//! (`contribution_estimate`). The expected amount is what the engine computes from the states of the
//! persons valid on the day the Beitragsnachweis is due: a change recorded for a later day of the
//! month is not expected.

use std::collections::BTreeMap;

use chrono::{Months, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Kind};
use decuma_core::Uuid;
use decuma_mandant::fristen;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::befehle::{MonatPayload, aktiver_lauf, betrieb, erwartete_beitraege, monat_parse, monatsende};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "ContributionEstimateProcedure")]
pub enum Verfahren {
    /// § 23 Abs. 1 Satz 2 SGB IV: the voraussichtliche Höhe der Beitragsschuld.
    ExpectedAmount,
    /// § 23 Abs. 1 Satz 3 SGB IV: the contributions of the previous month.
    PreviousMonth,
}

/// The Gesamtsumme of each Beitragsnachweis.
pub fn gesamtsummen(bn: &BTreeMap<String, Vec<(String, Decimal)>>) -> BTreeMap<String, Decimal> {
    bn.iter()
        .filter_map(|(k, f)| f.iter().find(|x| x.0 == "Gesamtsumme").map(|x| (k.clone(), x.1)))
        .collect()
}

/// The Gesamtsummen of the settled run of a month, as stored.
async fn tatsaechlich(ctx: &mut Ctx, b: Uuid, m: NaiveDate) -> Result<Option<BTreeMap<String, Decimal>>, Error> {
    let Some((_, e, _)) = aktiver_lauf(ctx, b, m).await? else {
        return Ok(None);
    };
    let d = |v: &Value| v.as_str().and_then(|x| x.parse().ok()).unwrap_or(Decimal::ZERO);
    Ok(Some(
        e["beitragsnachweise"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, f)| {
                f.as_array()?
                    .iter()
                    .find(|x| x[0] == "Gesamtsumme")
                    .map(|x| (k.clone(), d(&x[1])))
            })
            .collect(),
    ))
}

/// One Einzugsstelle of a month under the procedure.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ContributionEstimateLine")]
pub struct Zeile {
    /// The key of the Beitragsnachweis (Betriebsnummer of the Krankenkasse, or Minijob-Zentrale).
    pub einzugsstelle: String,
    pub name: String,
    /// The day the Beitragsnachweis is due at the seat of the Einzugsstelle.
    pub beitragsnachweis_due: Option<NaiveDate>,
    /// What is due on the third-last Bankarbeitstag of the month before the run settles it; None
    /// when it cannot be computed (`note`).
    pub estimate: Option<Decimal>,
    /// The Gesamtsumme of the settled run; None while the month is not settled.
    pub actual: Option<Decimal>,
    /// `actual - estimate`, due with the next month (negative: paid too much).
    pub restbeitrag: Option<Decimal>,
    /// The Restbeitrag of the previous month, due on the third-last Bankarbeitstag of this month.
    pub restbeitrag_previous_month: Decimal,
    pub note: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ContributionEstimate")]
pub struct Schaetzung {
    #[serde(rename = "month")]
    pub monat: String,
    /// None: nothing is estimated; the settled run is what is due.
    pub procedure: Option<Verfahren>,
    pub lines: Vec<Zeile>,
}

struct Roh {
    name: String,
    due: Option<NaiveDate>,
    estimate: Option<Decimal>,
    actual: Option<Decimal>,
    note: Option<String>,
}

/// The estimate and the actual amount per Einzugsstelle of one month under the procedure valid at
/// its end; empty without a procedure.
async fn monat(ctx: &mut Ctx, b: Uuid, m: NaiveDate) -> Result<(Option<Verfahren>, BTreeMap<String, Roh>), Error> {
    let ende = monatsende(m);
    let es = crate::zahlung::einstellungen(ctx, b, ende).await?;
    let Some(v) = es.as_ref().and_then(|e| e.contribution_estimate) else {
        return Ok((None, BTreeMap::new()));
    };
    let sp = ctx.sprache;
    let ym = m.format("%Y-%m").to_string();
    let actual = tatsaechlich(ctx, b, m).await?;
    let w = crate::befehle::werte(ctx, ende).await?;
    let kalender = fristen::kalender(ctx).await?;
    // The Einzugsstellen of the month: of the run, else of the month as it stands at its end.
    let mut keys: Vec<String> = match &actual {
        Some(a) => a.keys().cloned().collect(),
        None => erwartete_beitraege(ctx, b, &ym, ende)
            .await
            .map(|x| x.into_keys().collect())
            .unwrap_or_default(),
    };
    let vormonat = match v {
        Verfahren::PreviousMonth => tatsaechlich(ctx, b, m - Months::new(1)).await?,
        Verfahren::ExpectedAmount => None,
    };
    if let Some(vm) = &vormonat {
        keys.extend(vm.keys().cloned());
    }
    keys.sort();
    keys.dedup();
    let mut erwartet: BTreeMap<NaiveDate, BTreeMap<String, Decimal>> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for key in keys {
        let st = crate::zahlung::einzugsstelle(ctx, &key, &w, ende, false).await?;
        let due = st
            .sitz
            .and_then(|l| fristen::sv_termine(m, &kalender, l).ok())
            .map(|t| t.beitragsnachweis_bis);
        let (estimate, note) = match (v, due) {
            (Verfahren::PreviousMonth, _) => match &vormonat {
                Some(vm) => (Some(vm.get(&key).copied().unwrap_or_default()), None),
                None => (
                    None,
                    Some(sp.pick(
                        "The previous month is not settled: the contributions of the previous month are not known.",
                        "Der Vormonat ist nicht abgerechnet: die Beiträge des Vormonats sind nicht bekannt.",
                    )),
                ),
            },
            (Verfahren::ExpectedAmount, Some(t)) => {
                let x = match erwartet.entry(t) {
                    std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::btree_map::Entry::Vacant(e) => e.insert(erwartete_beitraege(ctx, b, &ym, t).await?),
                };
                (Some(x.get(&key).copied().unwrap_or_default()), None)
            }
            (Verfahren::ExpectedAmount, None) => (
                None,
                Some(sp.pick(
                    "The day of the Beitragsnachweis at the seat of this Einzugsstelle cannot be computed; take it from its published dates.",
                    "Der Tag des Beitragsnachweises am Sitz dieser Einzugsstelle lässt sich nicht berechnen; übernimm ihn aus ihren veröffentlichten Terminen.",
                )),
            ),
        };
        out.insert(
            key.clone(),
            Roh {
                name: st.name,
                due,
                estimate,
                actual: actual.as_ref().map(|a| a.get(&key).copied().unwrap_or_default()),
                note: note.map(String::from),
            },
        );
    }
    Ok((Some(v), out))
}

/// The Beitragsschätzung of a month with the Restbeitrag of the previous one; warns of the Restbeitrag.
pub(crate) async fn schaetzung(ctx: &mut Ctx, b: Uuid, m: NaiveDate) -> Result<Schaetzung, Error> {
    let s = berechnen(ctx, b, m).await?;
    if s.lines.iter().any(|l| !l.restbeitrag_previous_month.is_zero()) {
        ctx.warn(
            "restbeitrag_from_previous_month",
            "A Restbeitrag of the previous month is due with this month's contributions on its third-last Bankarbeitstag (§ 23 Abs. 1 Satz 2 SGB IV).",
            "Ein Restbeitrag aus dem Vormonat ist mit den Beiträgen dieses Monats am drittletzten Bankarbeitstag fällig (§ 23 Abs. 1 Satz 2 SGB IV).",
        );
    }
    Ok(s)
}

/// The Beitragsschätzung of a month with the Restbeitrag of the previous one.
pub(crate) async fn berechnen(ctx: &mut Ctx, b: Uuid, m: NaiveDate) -> Result<Schaetzung, Error> {
    let (procedure, jetzt) = monat(ctx, b, m).await?;
    let (_, vorher) = monat(ctx, b, m - Months::new(1)).await?;
    let rest = |r: &Roh| r.actual.zip(r.estimate).map(|(a, e)| a - e);
    let mut lines: Vec<Zeile> = jetzt
        .into_iter()
        .map(|(k, r)| Zeile {
            restbeitrag: rest(&r),
            restbeitrag_previous_month: vorher.get(&k).and_then(rest).unwrap_or_default(),
            einzugsstelle: k,
            name: r.name,
            beitragsnachweis_due: r.due,
            estimate: r.estimate,
            actual: r.actual,
            note: r.note,
        })
        .collect();
    // A Restbeitrag of an Einzugsstelle the month no longer has.
    for (k, r) in vorher {
        if let Some(x) = rest(&r).filter(|x| !x.is_zero())
            && !lines.iter().any(|l| l.einzugsstelle == k)
        {
            lines.push(Zeile {
                einzugsstelle: k,
                name: r.name,
                beitragsnachweis_due: None,
                estimate: Some(Decimal::ZERO),
                actual: None,
                restbeitrag: None,
                restbeitrag_previous_month: x,
                note: None,
            });
        }
    }
    Ok(Schaetzung {
        monat: m.format("%Y-%m").to_string(),
        procedure,
        lines,
    })
}

pub struct SchaetzungLesen;

impl Command for SchaetzungLesen {
    const NAME: &'static str = "contribution_estimate.get";
    const DESCRIPTION: &'static str = "The Beitragsschätzung of a payroll month per Einzugsstelle under the procedure of the payroll settings (§ 23 Abs. 1 SGB IV: expected amount, or the contributions of the previous month): what is due before the run, what the run yields, the Restbeitrag carried into the next month and the one carried in from the previous month.";
    const KIND: Kind = Kind::Query;
    type Payload = MonatPayload;
    type Output = Schaetzung;
    async fn handle(p: MonatPayload, ctx: &mut Ctx) -> Result<Schaetzung, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = monat_parse(&p.monat)?;
        schaetzung(ctx, b, m).await
    }
}
