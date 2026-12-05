//! The day an incoming invoice came into the Unternehmer's possession when Belege of past months
//! are caught up (#141; kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag des
//! Rechnungsbesitzes beim Nacherfassen"; § 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG, Abschnitt 15.2
//! Abs. 2 UStAE). The day is a fact only the person knows: the Belegdatum is offered as the
//! proposal and counts only once the person confirms it, one confirmation may cover many Belege
//! when the list shows each with the period that results. A resulting period already transmitted
//! names the berichtigte Voranmeldung or the Jahreserklärung as the next step.
//!
//! The Mandant's standing declaration "Rechnungen liegen mir in der Regel am Rechnungsdatum vor"
//! (inbox.settings `invoice_held_from_invoice_date`, on by default; kb Nummer 7 and 8): while it is
//! on, the Belegdatum is the day without a question, recorded as given by the setting, except where
//! the period that results is transmitted or the possible periods lie in two calendar years.

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::eingang::Leer;
use crate::regeln::{self, ReceiptAsked};
use crate::{DE, actor_json, validation};

/// The confirmed day of a Beleg, the newest confirmation counting.
pub(crate) async fn bestaetigt(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<NaiveDate>, Error> {
    Ok(sqlx::query_scalar(
        "select erhalten_am from rechnungsbesitz where beleg_id = $1 and erhalten_am is not null order by erfasst_am desc, nr desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?)
}

/// The confirmed day of the supply of a Beleg that names none, the newest confirmation counting.
pub(crate) async fn supply_confirmed(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<NaiveDate>, Error> {
    let t: Option<NaiveDate> = sqlx::query_scalar(
        "select supply_date from rechnungsbesitz where beleg_id = $1 and supply_date is not null order by erfasst_am desc, nr desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?;
    if t.is_some() {
        return Ok(t);
    }
    // The day confirmed in the list before the close of the year (closing.set_input
    // `leistungstage`, the newest answer of the Belegdatum's year): the one day of supply of the
    // Beleg, read again when its key later switches to Vorsteuer (kb belegfunktion-und-
    // aufbewahrung.md, "Belege ohne Buchung am Jahresende", Nummer 7; re-lesen-005).
    let r: Option<(i64, Option<String>, Option<String>)> = sqlx::query_as(
        "select b.nummer, d.felder->'belegdatum'->>'wert',
                (select a.wert::text from abschluss_angabe a where a.schluessel = 'leistungstage' and (a.wert->>'confirmed')::boolean
                   and a.jahr = extract(year from (d.felder->'belegdatum'->>'wert')::date) order by a.nr desc limit 1)
           from beleg b join lateral (select felder from belegdaten x where x.beleg_id = b.id order by x.erfasst_am desc, x.nr desc limit 1) d on true
          where b.id = $1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?;
    let Some((nr, Some(datum), Some(antwort))) = r else {
        return Ok(None);
    };
    let antwort: serde_json::Value = serde_json::from_str(&antwort).map_err(crate::internal)?;
    let tag = antwort["days"][nr.to_string()].as_str().unwrap_or(&datum);
    Ok(tag.parse().ok())
}

/// The Mandant's standing declaration that invoices are held from their invoice date (default on).
pub(crate) async fn held_from_invoice_date(ctx: &mut Ctx) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("select invoice_held_from_invoice_date from eingang_einstellung")
            .fetch_optional(ctx.db())
            .await?
            .unwrap_or(true),
    )
}

/// What the setting does for a Beleg without a day given by a person: the Belegdatum (`issued`),
/// asked (Nummer 8, off), decided otherwise (Nummer 1, 4) or doubtful (kb Nummer 7 and 8).
pub(crate) async fn by_setting(
    ctx: &mut Ctx,
    supply: NaiveDate,
    issued: NaiveDate,
    eingang: NaiveDate,
    proven: Option<NaiveDate>,
    paid: Option<NaiveDate>,
) -> Result<regeln::SettingDay, Error> {
    let on = held_from_invoice_date(ctx).await?;
    let (_, transmitted) = zeitraum_und_schritt(ctx, regeln::vorsteuer_day(supply, issued, paid)).await?;
    Ok(regeln::setting_day(
        on,
        supply,
        issued,
        eingang,
        proven,
        paid,
        transmitted.is_some(),
    ))
}

/// The newest recorded day of possession of a Beleg and whether the setting gave it.
pub(crate) async fn newest(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<(NaiveDate, bool)>, Error> {
    Ok(sqlx::query_as(
        "select erhalten_am, by_setting from rechnungsbesitz where beleg_id = $1 and erhalten_am is not null
         order by erfasst_am desc, nr desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?)
}

/// Records the Belegdatum as the day of possession given by the setting: a fact of the Beleg like an
/// answer, marked as the setting's, which a later answer replaces visibly (GoBD Rz. 111).
pub(crate) async fn record_by_setting(ctx: &mut Ctx, beleg: Uuid, day: NaiveDate) -> Result<(), Error> {
    sqlx::query(
        "insert into rechnungsbesitz (mandant_id, id, beleg_id, erhalten_am, vorschlag, actor, erfasst_am, by_setting)
         values ($1, $2, $3, $4, true, $5, $6, true)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(beleg)
    .bind(day)
    .bind(actor_json(ctx)?)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// The day of possession that counts for a Beleg, as its detail shows it.
#[derive(Serialize, schemars::JsonSchema)]
pub struct ReceiptDay {
    pub day: NaiveDate,
    /// Given by the setting `invoice_held_from_invoice_date`, not by an answer of a person.
    pub by_setting: bool,
    /// The day that counted before it was changed; it stays visible.
    pub earlier: Option<NaiveDate>,
    /// The period of the Vorsteuer with this day.
    pub period: String,
}

/// The day of possession of a Beleg: the day its current Buchung was captured with, else the newest
/// recorded one (an answer or the setting); none where nothing decided it.
pub(crate) async fn receipt_day(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<ReceiptDay>, Error> {
    let rows: Vec<(NaiveDate, bool)> = sqlx::query_as(
        "select erhalten_am, by_setting from rechnungsbesitz where beleg_id = $1 and erhalten_am is not null
         order by erfasst_am desc, nr desc limit 2",
    )
    .bind(beleg)
    .fetch_all(ctx.db())
    .await?;
    let booked: Option<NaiveDate> = sqlx::query_scalar::<_, Option<NaiveDate>>(
        "select (x.erfassung->'belegdaten'->>'rechnung_erhalten_am')::date from buchung_beleg bb join buchung x on x.id = bb.buchung_id
          where bb.beleg_id = $1 and x.storno_von is null and not exists(select 1 from buchung s where s.storno_von = x.id)
          order by x.nummer desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?
    .flatten();
    let (day, by_setting, earlier) = match (booked, rows.first()) {
        (Some(d), Some(r)) => (d, false, Some(r.0).filter(|e| *e != d)),
        (Some(d), None) => (d, false, None),
        (None, Some(r)) => (r.0, r.1, rows.get(1).map(|x| x.0).filter(|e| *e != r.0)),
        (None, None) => return Ok(None),
    };
    let supply = crate::journal::belegtage(ctx, beleg).await?.leistung.unwrap_or(day);
    let (period, _) = zeitraum_und_schritt(ctx, regeln::vorsteuer_day(supply, day, None)).await?;
    Ok(Some(ReceiptDay {
        day,
        by_setting,
        earlier,
        period,
    }))
}

/// The Voranmeldungszeitraum of a day (`monat`, `quartal`, `befreit`) from the master data.
pub(crate) async fn vaz(ctx: &mut Ctx, tag: NaiveDate) -> Result<String, Error> {
    let v: Option<Option<String>> = sqlx::query_scalar(
        "select wert #>> '{}' from stammdaten_stand where feld = 'voranmeldungszeitraum' and gueltig_ab <= $1
         order by gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    Ok(v.flatten().unwrap_or_else(|| "monat".into()))
}

/// The period of a day as the Meldungen name it: `2026-03`, `2026-Q1`, or the year.
pub fn kennung(vaz: &str, tag: NaiveDate) -> String {
    match vaz {
        "quartal" => format!("{}-Q{}", tag.year(), tag.month0() / 3 + 1),
        "befreit" => tag.year().to_string(),
        _ => format!("{}-{:02}", tag.year(), tag.month()),
    }
}

/// The period of a day as a person reads it: Mai 2026, 2. Quartal 2026, or the year.
fn kennung_text(vaz: &str, tag: NaiveDate) -> String {
    match vaz {
        "quartal" => format!("{}. Quartal {}", tag.month0() / 3 + 1, tag.year()),
        "befreit" => tag.year().to_string(),
        _ => format!("{} {}", crate::rechnung::MONATE[tag.month0() as usize], tag.year()),
    }
}

/// The period of a Vorsteuer day and, when it is transmitted already, the step that follows (kb
/// umsatzsteuer/berichtigte-voranmeldung-und-153-ao.md): a berichtigte Voranmeldung of that period
/// or the Jahreserklärung, the person decides; never the current period.
pub(crate) async fn zeitraum_und_schritt(ctx: &mut Ctx, tag: NaiveDate) -> Result<(String, Option<String>), Error> {
    let vaz = vaz(ctx, tag).await?;
    let (z, name) = (kennung(&vaz, tag), kennung_text(&vaz, tag));
    let jahr: bool = sqlx::query_scalar(
        "select exists(select 1 from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
          where u.meldungsart = 'umsatzsteuererklaerung' and extract(year from u.von) = $1)",
    )
    .bind(tag.year() as f64)
    .fetch_one(ctx.db())
    .await?;
    let schritt = if jahr {
        Some(format!(
            "Die Umsatzsteuererklärung {} ist schon übermittelt; die Vorsteuer gehört in diesen Zeitraum, nicht in den laufenden. Wie die Erklärung berichtigt wird, entscheidest du.",
            tag.year()
        ))
    } else if !crate::journal::festgeschrieben(ctx, &[tag]).await?.is_empty() {
        Some(format!(
            "Der Zeitraum {name} ist schon übermittelt: die Vorsteuer gehört in eine berichtigte Voranmeldung {name} oder in die Umsatzsteuererklärung {}, nicht in den laufenden Zeitraum. Welchen Weg du nimmst, entscheidest du.",
            tag.year()
        ))
    } else {
        None
    };
    Ok((z, schritt))
}

/// One Beleg whose day of receipt decides its period.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Offener {
    pub beleg_id: Uuid,
    #[serde(rename = "issuer", alias = "aussteller")]
    pub aussteller: Option<String>,
    pub rechnungsnummer: Option<String>,
    pub belegdatum: NaiveDate,
    pub leistungsdatum: Option<NaiveDate>,
    /// The day the Beleg came into Decuma.
    pub eingang: NaiveDate,
    /// The proposal: the Belegdatum, valid only once confirmed.
    #[serde(rename = "proposal")]
    pub vorschlag: NaiveDate,
    /// The day the Vorsteuer counts on with the proposal (the later of Leistung and receipt).
    pub vorsteuer_tag: NaiveDate,
    /// The period that results from the proposal.
    #[serde(rename = "period")]
    pub zeitraum: String,
    /// When that period is transmitted already: the corrected Voranmeldung or the Jahreserklärung.
    #[serde(rename = "next_step")]
    pub naechster_schritt: Option<String>,
    /// The day of receipt decides the period and is asked (else only the day of the supply is).
    pub receipt_asked: bool,
    /// Why it is asked: the setting `invoice_held_from_invoice_date` is off, the period that results
    /// is transmitted, or the possible periods lie in two calendar years.
    pub asked_because: Option<ReceiptAsked>,
    /// A Kleinbetragsrechnung or Fahrausweis that names no day of the supply: the Belegdatum as the
    /// proposal for that day, valid only once confirmed (`supply_date`).
    pub supply_date_proposal: Option<NaiveDate>,
    // Internal: kb buchfuehrung/belegfunktion-und-aufbewahrung.md, rules 6 and 7
    /// Paid with the card to the Bankkonto (the Vorschlag's `paid` is `card`): the Belegdatum as
    /// the day of payment, confirmed with this list; a payment before the supply moves the
    /// Vorsteuer to it. Nothing else is asked.
    pub card_payment_day: Option<NaiveDate>,
}

/// Whether the Vorschlag of the Beleg's Vorgang says it was paid with the card to the Bankkonto.
async fn mit_karte(ctx: &mut Ctx, beleg: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select coalesce(v.vorschlag->'erfassung'->>'paid' = 'card', false) from beleg b join vorgang v on v.id = b.vorgang_id where b.id = $1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?
    .unwrap_or(false))
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct OffeneListe {
    pub belege: Vec<Offener>,
}

type Line = (Uuid, Value, DateTime<Utc>);

/// `invoice_receipt.pending`.
pub struct Offen;

impl Command for Offen {
    const NAME: &'static str = "invoice_receipt.pending";
    const DESCRIPTION: &'static str = "The Belege not booked yet whose Belegdatum and inbox in Decuma lie in different months, so the day the invoice reached the Unternehmer decides the period of the Vorsteuer (§ 15 Abs. 1 Satz 1 Nr. 1 UStG), and which the setting invoice_held_from_invoice_date (inbox.settings) does not decide (it is off, the period is transmitted, or the possible periods lie in two calendar years: asked_because): each with the Belegdatum as the proposal, the period that results and, when that period is transmitted already, the next step; also a Kleinbetragsrechnung or Fahrausweis that names no day of the supply (supply_date_proposal). Confirm with invoice_receipt.confirm.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = OffeneListe;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<OffeneListe, Error> {
        let rows: Vec<Line> = sqlx::query_as(
            "select b.id, d.felder, b.eingang_am from beleg b
               join vorgang v on v.id = b.vorgang_id
               join lateral (select felder from belegdaten where beleg_id = b.id order by erfasst_am desc, nr desc limit 1) d on true
              where b.eigenbeleg is null and v.zustand not in ('gebucht', 'erledigt_ohne_buchung')
                and not exists (select 1 from buchung_beleg bb where bb.beleg_id = b.id)
                and not exists (select 1 from rechnungsbesitz r where r.beleg_id = b.id)
              order by b.eingang_am, b.id",
        )
        .fetch_all(ctx.db())
        .await?;
        let mut belege = vec![];
        for (beleg_id, felder, eingang) in rows {
            let f: crate::eingang::Felder = serde_json::from_value(felder).map_err(crate::internal)?;
            if crate::rechnungspruefung::keine_rechnung(f.belegart.as_ref().map(|x| x.wert)) {
                continue;
            }
            let Some(belegdatum) = f.belegdatum.as_ref().map(|x| x.wert) else {
                continue;
            };
            let leistung = f.leistungsdatum.as_ref().map(|x| x.wert);
            let eingang = ctx.zeitzone().tag(eingang);
            let tage = crate::regeln::Tage {
                leistung: leistung.or(Some(belegdatum)),
                rechnung: Some(belegdatum),
                erhalten: None,
                eingang: Some(eingang),
            };
            // The rule of the Vorsteuer keys: a question only where the bounds disagree; the day of
            // the supply of a small Beleg that names none is asked in the same list.
            let mut receipt_asked = crate::regeln::besitz_entscheidet(&tage);
            let karte = mit_karte(ctx, beleg_id).await?.then_some(belegdatum);
            // The setting gives the Belegdatum where nothing else asks (kb Nummer 7 and 8).
            let mut asked_because = None;
            if receipt_asked {
                match by_setting(ctx, leistung.unwrap_or(belegdatum), belegdatum, eingang, None, karte).await? {
                    regeln::SettingDay::Belegdatum => receipt_asked = false,
                    regeln::SettingDay::Asked(a) => asked_because = Some(a),
                    regeln::SettingDay::Decided | regeln::SettingDay::Doubtful => {}
                }
            }
            let supply = (leistung.is_none()
                && supply_confirmed(ctx, beleg_id).await?.is_none()
                && !crate::supply_date::question(
                    belegdatum,
                    f.belegart.as_ref().map(|x| x.wert),
                    f.brutto_gesamt(),
                    crate::rechnungspruefung::kleinbetrag_grenze(ctx, belegdatum).await?,
                )
                .only_same_month)
                .then_some(belegdatum);
            if !receipt_asked && supply.is_none() {
                continue;
            }
            // Paid by card on the Belegdatum: the Vorsteuer once invoice and payment are given.
            let tag = leistung
                .map_or(belegdatum, |l| l.max(belegdatum))
                .min(karte.unwrap_or(NaiveDate::MAX));
            let (zeitraum, naechster_schritt) = zeitraum_und_schritt(ctx, tag).await?;
            belege.push(Offener {
                beleg_id,
                aussteller: f.aussteller.map(|x| x.wert),
                rechnungsnummer: f.rechnungsnummer.map(|x| x.wert),
                belegdatum,
                leistungsdatum: leistung,
                eingang,
                vorschlag: belegdatum,
                vorsteuer_tag: tag,
                zeitraum,
                naechster_schritt,
                receipt_asked,
                asked_because,
                supply_date_proposal: supply,
                card_payment_day: karte,
            });
        }
        Ok(OffeneListe { belege })
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Besitz {
    pub beleg_id: Uuid,
    /// The day the invoice reached the Unternehmer: the proposal (Belegdatum) or another day up to
    /// the Eingang in Decuma. Absent when only the day of the supply is confirmed.
    #[serde(default)]
    pub rechnung_erhalten_am: Option<NaiveDate>,
    /// The day of the supply of a Beleg that names none: the proposal (Belegdatum) or another day.
    #[serde(default)]
    pub supply_date: Option<NaiveDate>,
    /// The Belegdatum, where no Belegdaten are recorded yet (a capture refused for the missing day).
    #[serde(default)]
    pub belegdatum: Option<NaiveDate>,
    /// The Leistungsdatum, likewise.
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BestaetigenPayload {
    /// Every Beleg the person confirms, with its day.
    pub belege: Vec<Besitz>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bestaetigter {
    pub beleg_id: Uuid,
    pub rechnung_erhalten_am: Option<NaiveDate>,
    pub supply_date: Option<NaiveDate>,
    /// The Belegdatum was confirmed as proposed.
    pub vorschlag_bestaetigt: bool,
    pub vorsteuer_tag: NaiveDate,
    #[serde(rename = "period")]
    pub zeitraum: String,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bestaetigt {
    pub belege: Vec<Bestaetigter>,
}

/// `invoice_receipt.confirm`.
pub struct Bestaetigen;

impl Command for Bestaetigen {
    const NAME: &'static str = "invoice_receipt.confirm";
    const DESCRIPTION: &'static str = "Confirm the day of receipt (and, for a Beleg that names none, the day of the supply: supply_date) of one or many Belege (the proposal of invoice_receipt.pending or another day; the day of receipt between Belegdatum and inbox in Decuma). The capture of each Beleg then takes that day; the result lists each Beleg with the period of its Vorsteuer and, for a period transmitted already, the berichtigte Voranmeldung or the Jahreserklärung as the next step.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = BestaetigenPayload;
    type Output = Bestaetigt;
    async fn handle(p: BestaetigenPayload, ctx: &mut Ctx) -> Result<Bestaetigt, Error> {
        if p.belege.is_empty() {
            return Err(validation("name at least one Beleg", "Nenne mindestens einen Beleg."));
        }
        let mut belege = vec![];
        for b in p.belege {
            let mut tage = crate::journal::belegtage(ctx, b.beleg_id).await?;
            if crate::erfassung::beleg_ist_eigen(ctx, b.beleg_id).await? {
                tage.rechnung = None;
            } else {
                tage.rechnung = tage.rechnung.or(b.belegdatum);
            }
            tage.leistung = b.supply_date.or(tage.leistung).or(b.leistungsdatum);
            if b.rechnung_erhalten_am.is_none() && b.supply_date.is_none() {
                return Err(validation(
                    format!("Beleg {}: give rechnung_erhalten_am or supply_date", b.beleg_id),
                    format!(
                        "Beleg {}: Gib den Tag des Rechnungseingangs oder den Tag der Leistung an.",
                        b.beleg_id
                    ),
                ));
            }
            let Some(belegdatum) = tage.rechnung else {
                return Err(validation(
                    format!("Beleg {}: give the belegdatum; an Eigenbeleg is no invoice", b.beleg_id),
                    format!(
                        "Beleg {}: Gib das Belegdatum an; ein Eigenbeleg ist keine Rechnung.",
                        b.beleg_id
                    ),
                ));
            };
            let erhalten = b.rechnung_erhalten_am;
            if let Some(d) = erhalten
                && (d < belegdatum || tage.eingang.is_some_and(|g| d > g))
            {
                let g = tage.eingang.map_or("-".into(), |g| DE.tag(g));
                return Err(validation(
                    format!(
                        "Beleg {}: the day of receipt {d} lies outside the Belegdatum {belegdatum} and the Eingang",
                        b.beleg_id
                    ),
                    format!(
                        "Beleg {}: Der Tag {} liegt nicht zwischen Belegdatum {} und Eingang in Decuma {g}.",
                        b.beleg_id,
                        DE.tag(d),
                        DE.tag(belegdatum)
                    ),
                ));
            }
            let vorschlag = erhalten.is_none_or(|d| d == belegdatum) && b.supply_date.is_none_or(|d| d == belegdatum);
            sqlx::query(
                "insert into rechnungsbesitz (mandant_id, id, beleg_id, erhalten_am, vorschlag, actor, erfasst_am, supply_date)
                 values ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(b.beleg_id)
            .bind(erhalten)
            .bind(vorschlag)
            .bind(actor_json(ctx)?)
            .bind(ctx.now)
            .bind(b.supply_date)
            .execute(ctx.db())
            .await?;
            // Without a day of receipt confirmed now: the one confirmed before, else the Belegdatum.
            let d = match erhalten {
                Some(d) => d,
                None => bestaetigt(ctx, b.beleg_id).await?.unwrap_or(belegdatum),
            };
            let mut tag = tage.leistung.map_or(d, |l| l.max(d));
            if mit_karte(ctx, b.beleg_id).await? {
                tag = tag.min(d.max(belegdatum));
            }
            let (zeitraum, naechster_schritt) = zeitraum_und_schritt(ctx, tag).await?;
            belege.push(Bestaetigter {
                beleg_id: b.beleg_id,
                rechnung_erhalten_am: erhalten,
                supply_date: b.supply_date,
                vorschlag_bestaetigt: vorschlag,
                vorsteuer_tag: tag,
                zeitraum,
                naechster_schritt,
            });
        }
        Ok(Bestaetigt { belege })
    }
}
