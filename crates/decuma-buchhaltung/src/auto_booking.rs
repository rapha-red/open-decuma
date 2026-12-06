//! Automatic booking from a confidence (ADR 0062): a read case books alone, as the engine proposes
//! it, when the Mandant's switch is on and every Kategorie of it rests on an answer of the decision
//! port at or above the threshold of its question kind (or on what persons booked for the issuer
//! before), and nothing holds it. The confidence is read from the port's stored answer
//! (`port_answer`), never from a caller; only the installation runs it, after the proposal.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Kind};
use decuma_core::{Betrag, Uuid};
use decuma_ports::{Calibration, Entscheid, Entscheidung};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::eingang::{self, Herkunft, Vorschlag};
use crate::erfassung::{Erfassen, Erfasst};
use crate::kategorie_vorschlag::{FRAGE, VorgangPayload};

/// The Kategorie of a line of a Beleg.
pub const CATEGORY: &str = "category";
/// The question kinds the open layer marks inferable, with the question the decision port gets.
pub const KINDS: [(&str, &str); 1] = [(CATEGORY, FRAGE)];

const PERSONAL: (&str, &str) = (
    "whether Decuma books alone is set by the Inhaber himself",
    "ob Decuma allein bucht, legt der Inhaber selbst fest.",
);

fn waits(en: &str, de: &str) -> Error {
    Error::new(Code::Conflict, format!("the case waits for the person: {en}"))
        .de(format!("Der Vorgang wartet auf die Person: {de}"))
}

struct Setting {
    /// As in force: off when the person who set it is no longer Inhaber.
    enabled: bool,
    default_threshold: Option<f64>,
    thresholds: BTreeMap<String, f64>,
    changed_by: Option<Uuid>,
    changed_at: Option<DateTime<Utc>>,
}

type Row = (bool, Option<f64>, Value, Option<Uuid>, DateTime<Utc>);

async fn setting(ctx: &mut Ctx) -> Result<Setting, Error> {
    let row: Option<Row> = sqlx::query_as(
        "select enabled, default_threshold, thresholds, changed_by, changed_at from auto_booking_setting",
    )
    .fetch_optional(ctx.db())
    .await?;
    let Some((enabled, default_threshold, thresholds, changed_by, changed_at)) = row else {
        return Ok(Setting {
            enabled: false,
            default_threshold: None,
            thresholds: BTreeMap::new(),
            changed_by: None,
            changed_at: None,
        });
    };
    let inhaber: Option<Uuid> = sqlx::query_scalar::<_, Option<Uuid>>("select inhaber_account_id from mandant")
        .fetch_optional(ctx.db())
        .await?
        .flatten();
    Ok(Setting {
        enabled: enabled && changed_by.is_some_and(|b| Some(b) == inhaber),
        default_threshold,
        thresholds: serde_json::from_value(thresholds).unwrap_or_default(),
        changed_by,
        changed_at: Some(changed_at),
    })
}

fn calibration(ctx: &Ctx) -> Vec<Calibration> {
    ctx.services
        .get::<Entscheidung>()
        .map(|e| e.port.calibration())
        .unwrap_or_default()
        .into_iter()
        .filter(|c| c.threshold.is_finite() && c.threshold > 0.0 && c.threshold <= 1.0)
        .collect()
}

/// Precision first (D-413 (2)): a calibration gives the threshold only with a Wilson lower bound of at
/// least 99 % over at least one case.
pub const MIN_WILSON_LOWER: f64 = 0.99;

fn precision_first(c: &Calibration) -> bool {
    c.wilson_lower >= MIN_WILSON_LOWER && c.cases > 0
}

/// The threshold of a kind: the Inhaber's for it, his default, else the calibrated one that is
/// precision first; none: the kind never books alone.
fn threshold(s: &Setting, kind: &str, cal: &[Calibration]) -> Option<f64> {
    s.thresholds.get(kind).copied().or(s.default_threshold).or_else(|| {
        cal.iter()
            .find(|c| c.kind == kind && precision_first(c))
            .map(|c| c.threshold)
    })
}

async fn amount_limit(ctx: &mut Ctx) -> Result<Option<Betrag>, Error> {
    Ok(decuma_mandant::delegation::settings(ctx.db()).await?.amount_limit)
}

/// The decision port's answer this Command used for line `line` of the Beleg: its id, the question,
/// the answer and the hash of the port's version.
struct Stored {
    id: Uuid,
    frage: decuma_ports::Frage,
    antwort: decuma_ports::Antwort,
    port: Value,
}

async fn stored(ctx: &mut Ctx, beleg: Uuid, line: usize) -> Result<Option<Stored>, Error> {
    let row: Option<(Uuid, Value, Value)> = sqlx::query_as(
        "select id, question, answer from port_answer
          where kind = 'decision' and question->'about' = $1 and used_at is not null and answer is not null
          order by used_at desc limit 1",
    )
    .bind(json!({ "beleg_id": beleg, "line": line }))
    .fetch_optional(ctx.db())
    .await?;
    Ok(row.and_then(|(id, q, a)| {
        Some(Stored {
            id,
            frage: serde_json::from_value(q["facts"]["question"].clone()).ok()?,
            antwort: serde_json::from_value(a).ok()?,
            port: q["port"].clone(),
        })
    }))
}

/// The confidence the decision port gave `option` for line `line` of the case's Beleg (question.groups).
pub(crate) async fn confidence(ctx: &mut Ctx, case: Uuid, line: usize, option: &str) -> Result<Option<f64>, Error> {
    let belege: Vec<Uuid> = sqlx::query_scalar("select id from beleg where vorgang_id = $1")
        .bind(case)
        .fetch_all(ctx.db())
        .await?;
    let [beleg] = belege.as_slice() else {
        return Ok(None);
    };
    Ok(stored(ctx, *beleg, line)
        .await?
        .and_then(|s| s.antwort.wahrscheinlichkeiten.get(option).copied()))
}

/// The facts the question gave the port (`case.propose_category`) are those of the Belegdaten the
/// proposal rests on: issuer, text, gross amount, date, and the line's amount and rate.
fn asked_on(k: &Value, f: &eingang::Felder, line: usize) -> bool {
    let s = |x: Option<String>| x.map_or(Value::Null, Value::String);
    let same = k["aussteller"] == s(f.aussteller.as_ref().map(|a| a.wert.clone()))
        && k["text"] == s(f.leistung.as_ref().map(|l| l.wert.clone()))
        && k["betrag"] == s(f.brutto_gesamt().map(|b| b.to_string()))
        && k["datum"] == s(f.belegdatum.as_ref().map(|d| d.wert.to_string()));
    let z = &k["zeile"];
    let row = f.zeilen.get(line);
    let line_same = (z.is_null() && f.zeilen.len() == 1)
        || (z["nr"] == line + 1
            && z["von"] == f.zeilen.len()
            && z["brutto"] == s(row.and_then(|r| r.brutto.as_ref()).map(|b| b.wert.to_string()))
            && z["steuersatz"] == s(row.and_then(|r| r.steuersatz.as_ref()).map(|b| b.wert.to_string())));
    same && line_same
}

// ---------- the setting ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct KindThreshold {
    pub kind: String,
    /// The threshold in force: the Inhaber's, else the calibrated one; null: this kind never books alone.
    pub threshold: Option<f64>,
    /// What the provider of the decision port measured; null without one.
    pub calibration: Option<Calibration>,
    /// The calibration is precision first (Wilson lower bound at least 99 %, at least one case) and
    /// gives the threshold where the Inhaber set none; false: without his threshold the kind never books alone.
    pub precision_first: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AutoBooking {
    /// "Automatisch buchen ab Konfidenz", as in force (off when the person who set it is no longer Inhaber).
    pub enabled: bool,
    pub default_threshold: Option<f64>,
    /// The Inhaber's threshold per question kind.
    pub thresholds: BTreeMap<String, f64>,
    /// Gross amount per Beleg above which nothing books alone (delegation.set_major_decisions); null: no limit.
    pub amount_limit: Option<Betrag>,
    pub kinds: Vec<KindThreshold>,
    /// Who set it last and when; null: the default.
    pub changed_by: Option<Uuid>,
    pub changed_at: Option<DateTime<Utc>>,
}

async fn view(ctx: &mut Ctx) -> Result<AutoBooking, Error> {
    let s = setting(ctx).await?;
    let cal = calibration(ctx);
    Ok(AutoBooking {
        enabled: s.enabled,
        default_threshold: s.default_threshold,
        kinds: KINDS
            .iter()
            .map(|(k, _)| KindThreshold {
                kind: k.to_string(),
                threshold: threshold(&s, k, &cal),
                calibration: cal.iter().find(|c| c.kind == *k).cloned(),
                precision_first: cal.iter().any(|c| c.kind == *k && precision_first(c)),
            })
            .collect(),
        thresholds: s.thresholds,
        amount_limit: amount_limit(ctx).await?,
        changed_by: s.changed_by,
        changed_at: s.changed_at,
    })
}

pub struct Get;

impl Command for Get {
    const NAME: &'static str = "auto_booking.get";
    const DESCRIPTION: &'static str = "\"Automatisch buchen ab Konfidenz\" of the Mandant: whether it is on, the thresholds per question kind with the calibration the decision port's provider measured (precision, Wilson lower bound, number of cases), the amount limit per Beleg, and who set it when.";
    const KIND: Kind = Kind::Query;
    type Payload = decuma_mandant::mandant::Leer;
    type Output = AutoBooking;
    async fn handle(_: decuma_mandant::mandant::Leer, ctx: &mut Ctx) -> Result<AutoBooking, Error> {
        view(ctx).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPayload {
    pub enabled: bool,
    /// For every kind without its own; absent: the calibrated threshold.
    #[serde(default)]
    pub default_threshold: Option<f64>,
    /// Per question kind (`category`), each above 0 and at most 1.
    #[serde(default)]
    pub thresholds: BTreeMap<String, f64>,
}

pub struct Set;

impl Command for Set {
    const NAME: &'static str = "auto_booking.set";
    const DESCRIPTION: &'static str = "Switch \"Automatisch buchen ab Konfidenz\" on or off and set its thresholds (Inhaber in person, logged with person and time): a read case with a Beleg is booked as proposed when every Kategorie rests on an answer of the decision port at or above the threshold of its kind, within the amount limit, and nothing holds it. It holds while its author is Inhaber.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(PERSONAL);
    type Payload = SetPayload;
    type Output = AutoBooking;
    async fn handle(p: SetPayload, ctx: &mut Ctx) -> Result<AutoBooking, Error> {
        let Actor::Human { account_id } = ctx.actor else {
            return Err(Error::new(Code::NotAllowed, "only the Inhaber sets this").de("Das legt nur der Inhaber fest."));
        };
        let score = |x: f64| x.is_finite() && x > 0.0 && x <= 1.0;
        if p.default_threshold.is_some_and(|x| !score(x)) || p.thresholds.values().any(|x| !score(*x)) {
            return Err(Error::new(Code::Validation, "a threshold is above 0 and at most 1")
                .de("Eine Schwelle liegt über 0 und höchstens bei 1."));
        }
        if let Some(k) = p.thresholds.keys().find(|k| !KINDS.iter().any(|(x, _)| x == k)) {
            return Err(
                Error::new(Code::Validation, format!("thresholds: {k} is no question kind"))
                    .de(format!("„{k}“ ist keine Fragenart.")),
            );
        }
        sqlx::query(
            "insert into auto_booking_setting (mandant_id, enabled, default_threshold, thresholds, changed_by, changed_at)
             values ($1, $2, $3, $4, $5, $6)
             on conflict (mandant_id) do update set enabled = $2, default_threshold = $3, thresholds = $4,
               changed_by = $5, changed_at = $6",
        )
        .bind(ctx.target.id())
        .bind(p.enabled)
        .bind(p.default_threshold)
        .bind(json!(p.thresholds))
        .bind(account_id.0)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        view(ctx).await
    }
}

// ---------- the gate ----------

pub struct BookAutomatically;

impl Command for BookAutomatically {
    const NAME: &'static str = "case.book_automatically";
    const DESCRIPTION: &'static str = "Book a read case alone as proposed (the installation only, after the decision port's proposal) when \"Automatisch buchen ab Konfidenz\" is on and all hold: a Beleg with pages; every Kategorie from the decision port's stored answer at or above the threshold of its kind and in the closed set the engine asked with, or as persons booked it for the issuer; no open question, hold, mark of the reading or field to check; the invoice check ok; the gross amount within the limit; the capture warns of nothing. Event case.booked_automatically with the evidence; reversed by buchung.storno.";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const BOOKS_BELEGE: bool = true;
    type Payload = VorgangPayload;
    type Output = Erfasst;
    async fn handle(p: VorgangPayload, ctx: &mut Ctx) -> Result<Erfasst, Error> {
        if !matches!(ctx.actor, Actor::System { .. }) {
            return Err(Error::new(Code::NotAllowed, "only the installation books a case alone")
                .de("Allein bucht nur die Installation selbst."));
        }
        let case = p.vorgang_id;
        let s = setting(ctx).await?;
        if !s.enabled {
            return Err(waits("automatic booking is off", "automatisches Buchen ist aus."));
        }
        let before: bool = sqlx::query_scalar(
            "select exists(select 1 from event where type = 'case.booked_automatically' and payload->>'case_id' = $1::text)",
        )
        .bind(case)
        .fetch_one(ctx.db())
        .await?;
        if before {
            return Err(waits(
                "it was booked alone once",
                "er wurde schon einmal allein gebucht.",
            ));
        }
        let v: Option<Value> = sqlx::query_scalar("select vorschlag from vorgang where id = $1")
            .bind(case)
            .fetch_optional(ctx.db())
            .await?
            .flatten();
        let Some(v) = v.and_then(|v| serde_json::from_value::<Vorschlag>(v).ok()) else {
            return Err(waits("no proposal", "kein Vorschlag."));
        };
        let mut e = v.erfassung.clone();
        e.vorgang_id = Some(case);
        // As a batch item: a proposal, nothing holds it, no question open, an authenticated way in,
        // no gating mark of the reading.
        crate::batch::record(e.clone(), ctx)
            .await
            .map_err(|_| waits("something holds it", "etwas hält ihn an."))?;
        let Some(beleg) = e.beleg_id else {
            return Err(waits("no Beleg", "kein Beleg."));
        };
        let pages: bool = sqlx::query_scalar("select cardinality(seiten) > 0 from beleg where id = $1")
            .bind(beleg)
            .fetch_one(ctx.db())
            .await?;
        let record = eingang::verlauf(ctx, beleg).await?.into_iter().next();
        let Some(record) = record.filter(|r| pages && Some(r.id) == v.belegdaten_id) else {
            return Err(waits(
                "no Beleg with pages under the proposal",
                "kein Beleg mit Seiten unter dem Vorschlag.",
            ));
        };
        let f = record.felder;
        // ponytail: any field "bitte prüfen" in the stored record; a typed walk if Felder grows a third state.
        let doubt = serde_json::to_string(&f)
            .map_err(crate::internal)?
            .contains("\"bitte_pruefen\"");
        if doubt || !crate::reading::stored_flags(ctx, beleg).await?.is_empty() {
            return Err(waits(
                "a field to check or a mark of the reading",
                "ein Feld zu prüfen oder ein Hinweis des Lesens.",
            ));
        }
        let grenze =
            crate::rechnungspruefung::kleinbetrag_grenze(ctx, crate::rechnungspruefung::pruef_tag(&f, ctx.heute()))
                .await?;
        let invoice_ok = f
            .brutto_gesamt()
            .is_some_and(|b| crate::rechnungspruefung::pruefen(&f, b, grenze).fehlend().is_empty());
        if !invoice_ok {
            return Err(waits(
                "the invoice check names what is missing",
                "die Rechnungsprüfung nennt, was fehlt.",
            ));
        }
        let limit = amount_limit(ctx).await?;
        let amount = <Erfassen as Command>::betrag(&e);
        if amount.is_none_or(|a| limit.is_some_and(|l| a > l)) {
            return Err(waits(
                "the amount is above the limit or not known in euro",
                "der Betrag liegt über der Grenze oder ist nicht in Euro bekannt.",
            ));
        }
        let payload = crate::json(&e)?;
        let narrowed = decuma_mandant::richtlinie::agent_narrowed(
            ctx.db(),
            decuma_commands::Freigabeklasse::LedgerWrite,
            &decuma_commands::entry::<Erfassen>(),
            &payload,
        )
        .await?;
        if narrowed {
            return Err(waits(
                "the Freigaberichtlinie asks for Buchungen of the Agent",
                "die Freigaberichtlinie fragt bei Buchungen des Agenten nach.",
            ));
        }
        let cal = calibration(ctx);
        let mut questions = vec![];
        for (line, h) in v.herkunft.iter().enumerate() {
            let chosen = e.belegdaten.zeilen.get(line).and_then(|z| z.kategorie.clone());
            let (Some(chosen), true) = (chosen, v.herkunft.len() == e.belegdaten.zeilen.len()) else {
                return Err(waits("a line without its Kategorie", "eine Zeile ohne Kategorie."));
            };
            match h {
                Herkunft::AsBooked => questions.push(json!({
                    "line": line, "kind": CATEGORY, "source": "precedent", "answer": chosen, "check": "as_booked",
                })),
                Herkunft::Entscheidung { .. } => {
                    let Some(st) = stored(ctx, beleg, line).await? else {
                        return Err(waits(
                            "no stored answer of the decision port",
                            "keine gespeicherte Antwort des Entscheidungsmoduls.",
                        ));
                    };
                    if !asked_on(&st.frage.kontext, &f, line) {
                        return Err(waits(
                            "the answer rests on other Belegdaten",
                            "die Antwort beruht auf anderen Belegdaten.",
                        ));
                    }
                    let kind = KINDS.iter().find(|(_, q)| *q == st.frage.frage).map(|(k, _)| *k);
                    let t = kind.and_then(|k| threshold(&s, k, &cal));
                    let (Some(kind), Some(t)) = (kind, t) else {
                        return Err(waits(
                            "no threshold for the question kind",
                            "keine Schwelle für die Fragenart.",
                        ));
                    };
                    let agrees = matches!(decuma_ports::entscheid(&st.frage, &st.antwort, t),
                        Entscheid::Gewaehlt { option, .. } if option == chosen);
                    if !agrees {
                        return Err(waits(
                            "an answer below its threshold",
                            "eine Antwort unter ihrer Schwelle.",
                        ));
                    }
                    questions.push(json!({
                        "line": line, "kind": kind, "source": "decision_port", "answer": chosen,
                        "options": st.frage.optionen, "probabilities": st.antwort.wahrscheinlichkeiten,
                        "confidence": st.antwort.wahrscheinlichkeiten.get(&chosen), "threshold": t,
                        "check": "in_closed_set", "calibration": cal.iter().find(|c| c.kind == kind),
                        "port_answer_id": st.id, "port_version": st.port,
                    }));
                }
                _ => {
                    return Err(waits(
                        "a Kategorie not from the decision port",
                        "eine Kategorie nicht vom Entscheidungsmodul.",
                    ));
                }
            }
        }
        if questions.is_empty() {
            return Err(waits(
                "nothing the decision port answered",
                "nichts, was das Entscheidungsmodul beantwortet hat.",
            ));
        }
        let warned = ctx.warning_codes().len();
        let out = <Erfassen as Command>::handle(e, ctx).await?;
        // "Wie bezahlt?" open is the proposal's way: booked as noch offen, the payment comes with the bank match.
        let new: Vec<String> = ctx
            .warning_codes()
            .split_off(warned)
            .into_iter()
            .filter(|c| c != "counter_konto_missing")
            .collect();
        if !new.is_empty() || out.buchung_id.is_none() {
            return Err(waits(
                &format!("the capture warns ({})", new.join(", ")),
                "die Erfassung warnt.",
            ));
        }
        ctx.emit(
            "case.booked_automatically",
            json!({
                "case_id": case, "buchung_id": out.buchung_id, "basis": "autopilot_confidence",
                "amount": amount, "amount_limit": limit, "questions": questions,
                "setting": { "changed_by": s.changed_by, "changed_at": s.changed_at },
            }),
        );
        Ok(out)
    }
}
