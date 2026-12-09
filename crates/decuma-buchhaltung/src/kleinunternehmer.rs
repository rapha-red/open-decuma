//! Books 2 (issue #115, ADR 0028): the Kleinunternehmer status as the knowledge base documents it
//! (kb umsatzsteuer/kleinunternehmer-19-ustg.md): the Gesamtumsatz from the payments received
//! (§ 19 Abs. 2 UStG: vereinnahmte Entgelte), the limits as rule data (art `grenze`), the warning
//! near a limit, and the Rückfragen when a limit is exceeded. A payment never switches the status
//! by itself: a person answers.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::eingang::Rueckfrage;
use crate::{DE, betrieb, internal, regeln, validation};

/// The limits valid in a year, with the version they come from.
pub struct Grenzen {
    pub werte: Grenzwerte,
    pub version: regeln::Version,
}

/// The amounts of the limits (rule data of art `grenze`, kennung `kleinunternehmer`).
#[derive(Clone, Copy, Debug)]
pub struct Grenzwerte {
    pub vorjahr: Betrag,
    pub laufendes_jahr: Betrag,
    pub gruendungsjahr: Betrag,
}

#[derive(Deserialize)]
struct Eintrag {
    schluessel: String,
    betrag: Betrag,
}

impl Grenzwerte {
    pub fn aus(inhalt: &[Value]) -> Result<Self, String> {
        let e: Vec<Eintrag> = inhalt
            .iter()
            .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        let get = |k: &str| {
            e.iter()
                .find(|x| x.schluessel == k)
                .map(|x| x.betrag)
                .ok_or_else(|| format!("grenze kleinunternehmer has no {k}"))
        };
        Ok(Self {
            vorjahr: get("vorjahr")?,
            laufendes_jahr: get("laufendes_jahr")?,
            gruendungsjahr: get("gruendungsjahr")?,
        })
    }

    /// The limit of the running year and its entry: the lower one in the year of foundation
    /// (Abschnitt 19.1 Abs. 3 UStAE).
    pub fn des_jahres(&self, gruendung: bool) -> (Betrag, &'static str) {
        if gruendung {
            (self.gruendungsjahr, "gruendungsjahr")
        } else {
            (self.laufendes_jahr, "laufendes_jahr")
        }
    }
}

/// Where a Gesamtumsatz stands against a limit: above it, or at least `warnung` percent of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lage {
    Nah,
    Ueberschritten,
}

pub fn lage(summe: Betrag, grenze: Betrag, warnung: Option<Betrag>) -> Option<Lage> {
    if summe > grenze {
        Some(Lage::Ueberschritten)
    } else if warnung.is_some_and(|p| summe * Betrag::ONE_HUNDRED >= grenze * p) {
        Some(Lage::Nah)
    } else {
        None
    }
}

pub async fn grenzen(ctx: &mut Ctx, jahr: i32) -> Result<Grenzen, Error> {
    let tag = NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| internal("year"))?;
    let version = regeln::version(ctx, "grenze", "kleinunternehmer", tag).await?;
    Ok(Grenzen {
        werte: Grenzwerte::aus(&version.inhalt).map_err(internal)?,
        version,
    })
}

/// The payments received in a year for revenue Buchungen (vereinnahmte Entgelte), without those a
/// person answered do not count. Entgelt is net of the Umsatzsteuer (§ 10 Abs. 1 Satz 2 UStG), so
/// each payment counts with the share of its Posten that is Bemessungsgrundlage of a revenue key;
/// a Forderung without revenue lines counts nothing. A Skonto granted at payment was not received
/// and is taken off (kb umsatzsteuer/kleinunternehmer-19-ustg.md, "Gesamtumsatz: Skonto,
/// Erstattung, Forderungsausfall"); a written-off rest was never received.
pub async fn gesamtumsatz(ctx: &mut Ctx, jahr: i32) -> Result<Betrag, Error> {
    gesamtumsatz_von(ctx, jahr, None, true).await
}

/// The same sum for one Betrieb for § 141 Abs. 1 Satz 1 Nr. 1 AO: the limits are per Betrieb, and
/// the payments a person answered do not count for the Kleinunternehmer limit (sales of
/// Anlagevermögen, § 19 Abs. 2 Satz 2 UStG) count here, since § 141 refers to Satz 1 only (kb
/// jahresabschluss/euer-und-anlage-aveuer.md, "Hinweis, wenn eine Grenze des § 141 AO überschritten
/// ist", Regel 1).
pub async fn gesamtumsatz_des_betriebs(ctx: &mut Ctx, jahr: i32, betrieb: Uuid) -> Result<Betrag, Error> {
    gesamtumsatz_von(ctx, jahr, Some(betrieb), false).await
}

/// With `ausnahmen` (the Kleinunternehmer limit) not taxable receipts (keys NSTB_*: place of the
/// service abroad) do not count: § 19 Abs. 2 UStG sums the steuerbare Umsätze (kb
/// umsatzsteuer/leistungsort-dienstleistungen-ausland.md, "Kleinunternehmer"; ustva-ort-008, re-ausgang-019).
async fn gesamtumsatz_von(ctx: &mut Ctx, jahr: i32, betrieb: Option<Uuid>, ausnahmen: bool) -> Result<Betrag, Error> {
    // Read once per query: the Voranmeldungen, the Fristen and the year-end of one query ask for
    // the same year (#31).
    let key = format!("decuma_buchhaltung::gesamtumsatz {jahr} {betrieb:?} {ausnahmen}");
    if let Some(s) = ctx.memo::<Betrag>(&key) {
        return Ok(*s);
    }
    let s = gesamtumsatz_lesen(ctx, jahr, betrieb, ausnahmen).await?;
    ctx.memo_put(key, s);
    Ok(s)
}

async fn gesamtumsatz_lesen(ctx: &mut Ctx, jahr: i32, betrieb: Option<Uuid>, ausnahmen: bool) -> Result<Betrag, Error> {
    let summe: Betrag = sqlx::query_scalar(concat!(
        "with rolle as (",
        crate::zahlung::rollen!(),
        ") select coalesce(sum(case when z.art = 'anzahlung' then a.entgelt when z.posten_id = z.buchung_id then e.entgelt
                                  else z.betrag * e.entgelt / nullif(e.brutto, 0) end), 0)
              - coalesce((select sum(l.betrag) from zahlung z2 join buchungszeile l on l.buchung_id = z2.buchung_id
                 where z2.art = 'forderung' and z2.weg <> 'verrechnung' and z2.posten_id <> z2.buchung_id and extract(year from z2.datum) = $1
                   and l.seite = 'soll' and l.rolle = 'basis' and l.steuerschluessel in (
                     select k->>'schluessel' from regelwerk_version r, jsonb_array_elements(r.inhalt) k
                     where r.art = 'steuerschluessel' and k->>'richtung' = 'ausgang' and (not $3 or k->>'schluessel' not like 'NSTB%'))
                   and not exists (select 1 from buchung s where s.storno_von = z2.buchung_id)
                   and ($2::uuid is null or exists (select 1 from buchung pb where pb.id = z2.posten_id and pb.betrieb_id = $2))), 0)
         from zahlung z
         cross join lateral (
           select coalesce(sum(case when l.seite = 'haben' then l.betrag else -l.betrag end)
                    filter (where l.rolle = 'basis' and l.steuerschluessel in (
                      select k->>'schluessel' from regelwerk_version r, jsonb_array_elements(r.inhalt) k
                      where r.art = 'steuerschluessel' and k->>'richtung' = 'ausgang' and (not $3 or k->>'schluessel' not like 'NSTB%'))), 0) as entgelt,
                  coalesce(sum(l.betrag) filter (where l.seite = 'soll' and exists (
                    select 1 from rolle ro join buchung pb on pb.betrieb_id = ro.betrieb_id
                    where pb.id = l.buchung_id and ro.rolle = 'forderungen' and ro.konto = l.konto)), 0) as brutto
           from buchungszeile l where l.buchung_id = z.posten_id) e
         -- An Anzahlung counts at its receipt (Abschnitt 19.2 Abs. 1 Satz 2 UStAE) with the Entgelt of
         -- its own payment Buchung; the Verrechnung in a Schlussrechnung is no receipt.
         cross join lateral (
           select coalesce(sum(case when l.seite = 'haben' then l.betrag else -l.betrag end)
                    filter (where l.rolle = 'basis' and l.steuerschluessel in (
                      select k->>'schluessel' from regelwerk_version r, jsonb_array_elements(r.inhalt) k
                      where r.art = 'steuerschluessel' and k->>'richtung' = 'ausgang' and (not $3 or k->>'schluessel' not like 'NSTB%'))), 0) as entgelt
           from buchungszeile l where l.buchung_id = z.buchung_id) a
         where z.art in ('forderung', 'anzahlung') and z.weg <> 'verrechnung' and extract(year from z.datum) = $1
           and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)
           and (not $3 or not exists (select 1 from umsatz_ausnahme a where a.buchung_id = z.buchung_id))
           and ($2::uuid is null or exists (select 1 from buchung pb
             where pb.id = case when z.art = 'anzahlung' then z.buchung_id else z.posten_id end and pb.betrieb_id = $2))",
    ))
    .bind(jahr)
    .bind(betrieb)
    .bind(ausnahmen)
    .fetch_one(ctx.db())
    .await?;
    Ok(summe.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero))
}

/// The Gesamtumsatz of the year before `jahr` as recorded in the master data (master_data.set_from
/// `gesamtumsatz_vorjahr`, valid from 1 January of `jahr`); none when not recorded.
pub async fn gesamtumsatz_erfasst(ctx: &mut Ctx, jahr: i32) -> Result<Option<Betrag>, Error> {
    let w: Option<serde_json::Value> = sqlx::query_scalar(
        "select wert from stammdaten_stand where feld = 'gesamtumsatz_vorjahr' and gueltig_ab = make_date($1, 1, 1)
         order by erfasst_am desc limit 1",
    )
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    Ok(w.and_then(|v| serde_json::from_value(v).ok()))
}

/// The Gesamtumsatz of the year before `jahr`: as recorded, else from the books.
async fn vorjahresumsatz(ctx: &mut Ctx, jahr: i32) -> Result<Betrag, Error> {
    match gesamtumsatz_erfasst(ctx, jahr).await? {
        Some(b) => Ok(b),
        None => gesamtumsatz(ctx, jahr - 1).await,
    }
}

/// The Entgelte received per calendar year (§ 19 Abs. 2 Satz 1 UStG, kb
/// umsatzsteuer/kleinunternehmer-19-ustg.md, "Gesamtumsatz: Skonto, Erstattung,
/// Forderungsausfall"): a payment counts in the year it arrives, a refund in the same year
/// reduces it. A refund in a later year than the payment it returns leaves the earlier year as it
/// was (Abschnitt 19.7 Abs. 3 Satz 2 UStAE); whether it reduces the year of the refund the sources
/// leave open: that year is returned as open, the product asks once a limit depends on it.
pub fn vereinnahmt(
    zahlungen: &[(NaiveDate, Betrag)],
) -> (std::collections::BTreeMap<i32, Betrag>, std::collections::BTreeSet<i32>) {
    let (mut jahre, mut offen) = (std::collections::BTreeMap::new(), std::collections::BTreeSet::new());
    for (d, b) in zahlungen {
        if *b < Betrag::ZERO
            && !zahlungen
                .iter()
                .any(|(d2, b2)| *b2 > Betrag::ZERO && d2.year() == d.year())
        {
            offen.insert(d.year());
            continue;
        }
        *jahre.entry(d.year()).or_insert(Betrag::ZERO) += *b;
    }
    (jahre, offen)
}

/// The limit of the running year: the lower one in the year of foundation (Abschnitt 19.1 Abs. 3 UStAE).
async fn grenze_des_jahres(ctx: &mut Ctx, jahr: i32) -> Result<(Betrag, &'static str, Grenzen), Error> {
    let g = grenzen(ctx, jahr).await?;
    // The stated Beginn only: the year of foundation decides whether a turnover is taxable, so it
    // is never taken from the first Buchung (ADR 0039 gate; KU keeps ADR 0028).
    let gruendung = crate::taetigkeit_beginn(ctx).await?.is_some_and(|d| d.year() == jahr);
    let (betrag, art) = g.werte.des_jahres(gruendung);
    Ok((betrag, art, g))
}

fn warnung_prozent(ctx: &Ctx) -> Betrag {
    ctx.services
        .get::<crate::Grenzen>()
        .map(|g| g.ku_warnung_prozent)
        .unwrap_or_else(|_| Betrag::from(90))
}

/// The status of an own turnover performed while a Kleinunternehmer: after the change by the limit
/// on `wechsel`, a turnover whose Entgelt is received on or after that day is taxable, the
/// crossing one included (Abschnitt 19.1 Abs. 2 Satz 4 and 19.7 Abs. 1 UStAE, kb
/// kleinunternehmer-19-ustg.md). Its tax belongs to the Voranmeldungszeitraum of the receipt, not of
/// the earlier performance (Abschnitt 19.7 Abs. 1 Satz 6 UStAE, Abschnitt 19.1 Abs. 7 Satz 3 UStAE):
/// the second value is that day, which decides the period in place of the Leistungsdatum.
pub fn status_nach_grenze(
    st: regeln::Status,
    leistung: NaiveDate,
    wechsel: Option<NaiveDate>,
    erhalten: Option<NaiveDate>,
) -> (regeln::Status, Option<NaiveDate>) {
    let (Some(w), Some(e)) = (wechsel, erhalten) else {
        return (st, None);
    };
    if !st.kleinunternehmer || e < w || leistung >= w {
        return (st, None);
    }
    (
        regeln::Status {
            kleinunternehmer: false,
            ..st
        },
        Some(e),
    )
}

/// [`status_nach_grenze`] with the day of the change by the limit from the master data and the
/// receipt: `sofort` (paid on capture) or the first payment of the Posten a Korrektur replaces.
pub(crate) async fn status_umsatz(
    ctx: &mut Ctx,
    st: regeln::Status,
    leistung: NaiveDate,
    sofort: Option<NaiveDate>,
    korrektur_von: Option<Uuid>,
) -> Result<(regeln::Status, Option<NaiveDate>), Error> {
    if !st.kleinunternehmer {
        return Ok((st, None));
    }
    let wechsel: Option<NaiveDate> = sqlx::query_scalar(
        "select min(gueltig_ab) from stammdaten_stand where feld = 'kleinunternehmer_wechsel'
           and wert = '\"grenze\"'::jsonb and gueltig_ab > $1 and extract(year from gueltig_ab) = $2",
    )
    .bind(leistung)
    .bind(leistung.year())
    .fetch_one(ctx.db())
    .await?;
    let Some(w) = wechsel else { return Ok((st, None)) };
    let erhalten = match (sofort, korrektur_von) {
        (Some(d), _) => Some(d),
        (None, Some(p)) => {
            sqlx::query_scalar(
                "select min(z.datum) from zahlung z where z.posten_id = $1 and z.betrag > 0 and z.datum >= $2
               and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)",
            )
            .bind(p)
            .bind(w)
            .fetch_one(ctx.db())
            .await?
        }
        _ => None,
    };
    Ok(status_nach_grenze(st, leistung, Some(w), erhalten))
}

/// The open Rückfrage of the threshold watch, if any: (rueckfrage_id, vorgang_id).
pub(crate) async fn offene(ctx: &mut Ctx) -> Result<Option<(Uuid, Uuid)>, Error> {
    Ok(sqlx::query_as(
        "select id, vorgang_id from rueckfrage where art like 'kleinunternehmer_%' and zustand = 'offen' order by erstellt_am limit 1",
    )
    .fetch_optional(ctx.db())
    .await?)
}

async fn rueckfrage(ctx: &mut Ctx, art: &str, antworten: &[&str], bezug: Value) -> Result<Uuid, Error> {
    let b = betrieb(ctx, None).await?;
    let v = crate::eingang::vorgang_anlegen(ctx, b).await?;
    crate::eingang::rueckfrage_anlegen(ctx, v, art, antworten, bezug).await
}

/// At the first revenue Buchung or payment of a year: the previous year above the `vorjahr` limit
/// raises the Rückfrage that regular taxation applies from 1 January (§ 19 Abs. 1 Satz 1 UStG,
/// Abschnitt 19.1 Abs. 2 Satz 2 UStAE), once per year.
pub(crate) async fn vorjahr_pruefen(ctx: &mut Ctx, tag: NaiveDate) -> Result<(), Error> {
    if !regeln::status(ctx, tag).await?.kleinunternehmer {
        return Ok(());
    }
    let jahr = tag.year();
    let schon: bool = sqlx::query_scalar(
        "select exists(select 1 from rueckfrage where art = 'kleinunternehmer_vorjahr' and (bezug->>'jahr')::int = $1)",
    )
    .bind(jahr)
    .fetch_one(ctx.db())
    .await?;
    if schon {
        return Ok(());
    }
    let Ok(g) = grenzen(ctx, jahr).await else { return Ok(()) };
    let vorjahr = vorjahresumsatz(ctx, jahr).await?;
    let vorjahr_de = DE.eur(vorjahr);
    if lage(vorjahr, g.werte.vorjahr, None).is_none() {
        return Ok(());
    }
    rueckfrage(
        ctx,
        "kleinunternehmer_vorjahr",
        &["regelbesteuerung", "nicht_ueberschritten"],
        json!({
            "jahr": jahr,
            "betrag": vorjahr.to_string(),
            "grenze": g.werte.vorjahr.to_string(),
            "zeile": format!("Gesamtumsatz {} über {}", jahr - 1, DE.eur(g.werte.vorjahr)),
            "frage_de": format!("Der Gesamtumsatz {} betrug {vorjahr_de} und liegt über {}. Gilt ab 1. Januar {jahr} die Regelbesteuerung (§ 19 Abs. 1 Satz 1 UStG)?", jahr - 1, DE.eur(g.werte.vorjahr)),
            "frage_en": format!("The Gesamtumsatz of {} was {vorjahr}, above {}. Does regular taxation apply from 1 January {jahr} (§ 19 Abs. 1 Satz 1 UStG)?", jahr - 1, g.werte.vorjahr),
        }),
    )
    .await?;
    ctx.warn(
        "kleinunternehmer_vorjahr",
        &format!("The Gesamtumsatz of {} exceeds {}: answer the question in the inbox (question.answer); until then no revenue with KLEINUNTERNEHMER is booked.", jahr - 1, g.werte.vorjahr),
        &format!("Der Gesamtumsatz {} liegt über {}: beantworte die Rückfrage im Eingang; bis dahin wird keine Einnahme als Kleinunternehmer gebucht.", jahr - 1, DE.eur(g.werte.vorjahr)),
    );
    Ok(())
}

/// The threshold watch after a payment received (its Buchung, its day).
pub(crate) async fn nach_zahlung(ctx: &mut Ctx, buchung: Uuid, tag: NaiveDate) -> Result<(), Error> {
    if !regeln::status(ctx, tag).await?.kleinunternehmer {
        return Ok(());
    }
    vorjahr_pruefen(ctx, tag).await?;
    let jahr = tag.year();
    let Ok((grenze, _, g)) = grenze_des_jahres(ctx, jahr).await else {
        return Ok(());
    };
    let summe = gesamtumsatz(ctx, jahr).await?;
    let (summe_de, grenze_de, tag_de) = (DE.eur(summe), DE.eur(grenze), DE.tag(tag));
    // Without a stated Beginn (and no revenue Buchung of an earlier year) the year of foundation is never
    // assumed: where its lower limit would decide (domain review 2026-11-24, ADR 0039 gate), the date is asked and nothing is
    // computed on a guess; revenue with KLEINUNTERNEHMER waits (sperre).
    // A revenue Buchung (Umsatz) of an earlier year proves the activity began before: then no
    // question, and the previous-year limit is checked as usual. An expense alone does not
    // settle it (requirements 2026-11-24).
    let frueher: bool = sqlx::query_scalar(
        "select exists(select 1 from buchung b join buchungszeile l on l.buchung_id = b.id
           where b.datum < make_date($1, 1, 1) and b.storno_von is null
             and not exists (select 1 from buchung s where s.storno_von = b.id)
             and l.seite = 'haben' and l.rolle = 'basis' and l.steuerschluessel in (
               select k->>'schluessel' from regelwerk_version r, jsonb_array_elements(r.inhalt) k
               where r.art = 'steuerschluessel' and k->>'richtung' = 'ausgang'))",
    )
    .bind(jahr)
    .fetch_one(ctx.db())
    .await?;
    if !frueher
        && crate::taetigkeit_beginn(ctx).await?.is_none()
        && summe > g.werte.gruendungsjahr
        && summe <= g.werte.laufendes_jahr
    {
        let (klein, gross) = (g.werte.gruendungsjahr, g.werte.laufendes_jahr);
        let (klein_de, gross_de) = (DE.eur(klein), DE.eur(gross));
        if offene(ctx).await?.is_none() {
            rueckfrage(
                ctx,
                "kleinunternehmer_beginn",
                &["beginn_eingetragen"],
                json!({
                    "jahr": jahr,
                    "buchung_id": buchung,
                    "datum": tag,
                    "betrag": summe.to_string(),
                    "zeile": format!("Gesamtumsatz {jahr} zwischen {klein_de} und {gross_de}"),
                    "frage_de": format!("Der Gesamtumsatz {jahr} liegt bei {summe_de}. Ob {jahr} das Jahr der Gründung ist, entscheidet, ob die Grenze von {klein_de} oder von {gross_de} gilt. Wann hat die Tätigkeit begonnen? Trag den Beginn der Tätigkeit des Betriebs ein."),
                    "frage_en": format!("The Gesamtumsatz of {jahr} is {summe}. Whether {jahr} is the year of foundation decides whether the limit is {klein} or {gross}. When did the activity begin? Enter the Beginn der Tätigkeit of the Betrieb."),
                }),
            )
            .await?;
        }
        ctx.warn(
            "kleinunternehmer_start_missing",
            &format!("Gesamtumsatz {jahr}: {summe}. Enter the Beginn der Tätigkeit and answer the question in the inbox (question.answer); until then no revenue with KLEINUNTERNEHMER is booked."),
            &format!("Gesamtumsatz {jahr}: {summe_de}. Trag den Beginn der Tätigkeit ein und beantworte die Rückfrage im Eingang; bis dahin wird keine Einnahme als Kleinunternehmer gebucht."),
        );
        return Ok(());
    }
    let l = lage(summe, grenze, Some(warnung_prozent(ctx)));
    if l == Some(Lage::Ueberschritten) {
        if offene(ctx).await?.is_none() {
            rueckfrage(
                ctx,
                "kleinunternehmer_grenze",
                &["regelbesteuerung", "zaehlt_nicht"],
                json!({
                    "jahr": jahr,
                    "buchung_id": buchung,
                    "datum": tag,
                    "betrag": summe.to_string(),
                    "grenze": grenze.to_string(),
                    "zeile": format!("Gesamtumsatz {jahr} über {grenze_de}"),
                    "frage_de": format!("Mit dem Zahlungseingang vom {tag_de} liegt der Gesamtumsatz {jahr} bei {summe_de}, über der Grenze von {grenze_de}. Schon dieser Umsatz ist dann steuerpflichtig (Abschnitt 19.1 Abs. 2 Satz 4 UStAE)."),
                    "frage_en": format!("With the payment of {tag} the Gesamtumsatz of {jahr} is {summe}, above the limit of {grenze}. This turnover is then taxable already (Abschnitt 19.1 Abs. 2 Satz 4 UStAE)."),
                }),
            )
            .await?;
        }
        ctx.warn(
            "kleinunternehmer_limit_exceeded",
            &format!("Gesamtumsatz {jahr}: {summe}, above the limit of {grenze}. Answer the question in the inbox (question.answer); until then no revenue with KLEINUNTERNEHMER is booked."),
            &format!("Gesamtumsatz {jahr}: {summe_de}, über der Grenze von {grenze_de}. Beantworte die Rückfrage im Eingang; bis dahin wird keine Einnahme als Kleinunternehmer gebucht."),
        );
    } else if l == Some(Lage::Nah) {
        ctx.warn(
            "kleinunternehmer_limit_near",
            &format!("Gesamtumsatz {jahr}: {summe} of the limit of {grenze} (§ 19 Abs. 1 UStG)."),
            &format!("Gesamtumsatz {jahr}: {summe_de} von der Grenze {grenze_de} (§ 19 Abs. 1 UStG)."),
        );
    }
    Ok(())
}

/// A Kleinunternehmer books an innergemeinschaftlicher Erwerb only after the answers of
/// `master_data.set_from` `erwerbsschwelle` for the year (kb umsatzsteuer/kleinunternehmer-19-ustg.md,
/// "Folgen für die Software" Nr. 8; § 1a Abs. 3 to 5 UStG): no answer, no booking (ustva-ku-023);
/// all no, no Erwerb: the gross amount is an expense without Kennzahl (ustva-ku-022).
pub(crate) async fn erwerb_pruefen(ctx: &mut Ctx, n: usize, tag: NaiveDate) -> Result<(), Error> {
    use decuma_mandant::mandant::Erwerbsschwelle;
    let alle = decuma_mandant::mandant::erwerbsschwellen(ctx).await?;
    let jahr = tag.year();
    match Erwerbsschwelle::erwerb(jahr, &alle) {
        Some(true) => Ok(()),
        Some(false) => Err(Error::new(
            Code::Validation,
            format!("line {n}: by your answers for {jahr} this purchase is no innergemeinschaftlicher Erwerb (§ 1a Abs. 3 UStG)"),
        )
        .de(format!("Zeile {n}: Nach deinen Angaben für {jahr} ist dieser Einkauf kein innergemeinschaftlicher Erwerb (§ 1a Abs. 3 UStG)."))
        .next("Book the gross amount including the tax shown as expense without Vorsteuer (Steuerschlüssel VST_KEINE); no Kennzahl, no Voranmeldung.")
        .next_de("Buche den Bruttobetrag einschließlich der ausgewiesenen Steuer als Aufwand ohne Vorsteuer; keine Kennzahl, keine Voranmeldung.")),
        None => Err(Error::new(
            Code::Validation,
            format!("line {n}: whether a purchase from another member state is an Erwerb for a Kleinunternehmer depends on three answers for {jahr}"),
        )
        .de(format!("Zeile {n}: Ob ein Einkauf aus einem anderen Mitgliedstaat für einen Kleinunternehmer ein Erwerb ist, hängt von drei Angaben für {jahr} ab."))
        .next(format!("Answer them with master_data.set_from (valid_from {jahr}-01-01, erwerbsschwelle: ust_idnr_used_or_waiver, new_vehicle_or_excise_goods, above_threshold: Erwerbe above 12,500 euro last year or expected this year), then capture again."))
        .next_de(format!("Beantworte sie unter Steuern > Einstellungen für {jahr}: eigene USt-IdNr. verwendet oder Verzicht erklärt, neue Fahrzeuge oder verbrauchsteuerpflichtige Waren, Erwerbe über 12.500 Euro im Vorjahr oder voraussichtlich in diesem Jahr; dann erfasse erneut."))),
    }
}

/// Refuses revenue with KLEINUNTERNEHMER while a Rückfrage of the threshold watch is open.
pub(crate) async fn sperre(ctx: &mut Ctx) -> Result<(), Error> {
    if let Some((r, v)) = offene(ctx).await? {
        return Err(Error::new(
            Code::Conflict,
            "a Rückfrage about the Kleinunternehmer limit is open; revenue with KLEINUNTERNEHMER waits for its answer",
        )
        .de("Eine Rückfrage zur Kleinunternehmergrenze ist offen; Einnahmen mit KLEINUNTERNEHMER warten auf ihre Antwort.")
        .next(format!("Answer the Rückfrage {r} first (#/eingang/{v})."))
        .next_de(format!("Beantworte zuerst die Rückfrage {r} (#/eingang/{v}).")));
    }
    Ok(())
}

async fn stammdatum(ctx: &mut Ctx, feld: &str, ab: NaiveDate, wert: Value) -> Result<(), Error> {
    sqlx::query(
        "insert into stammdaten_verlauf (mandant_id, feld, gueltig_ab, wert, erfasst_am) select $1, $2, $3, $4, $5
         where not exists (select 1 from stammdaten_stand where feld = $2 and gueltig_ab = $3)",
    )
    .bind(ctx.target.id())
    .bind(feld)
    .bind(ab)
    .bind(wert)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// An answer to a Rückfrage of the threshold watch (called by `question.answer`).
pub(crate) async fn beantworten(ctx: &mut Ctx, id: Uuid, art: &str, antwort: &str) -> Result<(), Error> {
    let bezug: Value = sqlx::query_scalar("select bezug from rueckfrage where id = $1")
        .bind(id)
        .fetch_one(ctx.db())
        .await?;
    let jahr = bezug["jahr"].as_i64().unwrap_or_default() as i32;
    match antwort {
        "beginn_eingetragen" => {
            if crate::taetigkeit_beginn(ctx).await?.is_none() {
                return Err(validation(
                    "the Beginn der Tätigkeit is still missing",
                    "Der Beginn der Tätigkeit fehlt noch.",
                )
                .next("Enter it (betrieb.set_activity), then answer again.")
                .next_de("Beginn der Tätigkeit eintragen, dann noch einmal antworten"));
            }
        }
        "regelbesteuerung" => {
            let (ab, grund) = if art == "kleinunternehmer_grenze" {
                let d = bezug["datum"]
                    .as_str()
                    .and_then(|d| d.parse().ok())
                    .ok_or_else(|| internal("datum"))?;
                (d, "grenze")
            } else {
                (
                    NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| internal("year"))?,
                    "vorjahr",
                )
            };
            stammdatum(ctx, "kleinunternehmer", ab, json!(false)).await?;
            stammdatum(ctx, "kleinunternehmer_wechsel", ab, json!(grund)).await?;
            if grund == "grenze" {
                // The Leistungsdatum of the crossing turnover, for Kennzahl 70 (Meldung: gated when
                // it is not the day of the receipt).
                let posten: Option<Uuid> = sqlx::query_scalar(
                    "select posten_id from zahlung where buchung_id = $1 and art = 'forderung' order by betrag desc limit 1",
                )
                .bind(bezug["buchung_id"].as_str().and_then(|s| s.parse::<Uuid>().ok()))
                .fetch_optional(ctx.db())
                .await?;
                let leistung = match posten {
                    Some(p) => crate::zahlung::einer(ctx, p).await.ok().and_then(|o| o.leistungsdatum),
                    None => None,
                };
                if let Some(l) = leistung {
                    sqlx::query("update rueckfrage set bezug = bezug || jsonb_build_object('leistungsdatum', $2::text) where id = $1")
                        .bind(id)
                        .bind(l.to_string())
                        .execute(ctx.db())
                        .await?;
                }
            }
            let ab_de = DE.tag(ab);
            let (en, de) = if grund == "grenze" {
                (
                    format!(
                        "Regular taxation from {ab}. The turnover whose receipt exceeded the limit is taxable in full (Abschnitt 19.1 Abs. 2 Satz 4 UStAE), and so is every Entgelt received from that day, also for a turnover performed before (Abschnitt 19.7 Abs. 1 UStAE): their Buchungen with KLEINUNTERNEHMER need a Korrektur with the taxed key; that depends on your case and Decuma does not decide it; book the Korrektur by hand (buchung.post)."
                    ),
                    format!(
                        "Regelbesteuerung ab {ab_de}. Der Umsatz, mit dessen Vereinnahmung die Grenze überschritten wurde, ist in voller Höhe steuerpflichtig (Abschnitt 19.1 Abs. 2 Satz 4 UStAE), ebenso jedes ab diesem Tag vereinnahmte Entgelt, auch für einen früher ausgeführten Umsatz (Abschnitt 19.7 Abs. 1 UStAE): ihre Buchungen als Kleinunternehmer brauchen eine Korrektur mit dem steuerpflichtigen Schlüssel; das hängt von deinem Fall ab und Decuma entscheidet das nicht; buche die Korrektur von Hand."
                    ),
                )
            } else {
                (
                    format!(
                        "Regular taxation from {ab}. A Buchung of revenue taxed from that day with KLEINUNTERNEHMER needs a Korrektur with the taxed key; that depends on your case and Decuma does not decide it; book the Korrektur by hand (buchung.post)."
                    ),
                    format!(
                        "Regelbesteuerung ab {ab_de}. Eine Einnahme, die ab diesem Tag steuerpflichtig ist und als Kleinunternehmer gebucht wurde, braucht eine Korrektur mit dem steuerpflichtigen Schlüssel; das hängt von deinem Fall ab und Decuma entscheidet das nicht; buche die Korrektur von Hand."
                    ),
                )
            };
            ctx.warn("regelbesteuerung_from", &en, &de);
        }
        _ => {
            let grund = ctx
                .begruendung()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .ok_or_else(|| {
                    validation(
                        "say why in the begruendung of the Command",
                        "Nenne den Grund in der Begründung des Commands.",
                    )
                    .next("Send the answer again with a begruendung.")
                    .next_de("Schick die Antwort noch einmal mit Begründung.")
                })?;
            let buchung: Option<Uuid> = bezug["buchung_id"].as_str().and_then(|s| s.parse().ok());
            sqlx::query(
                "insert into umsatz_ausnahme (mandant_id, id, buchung_id, jahr, grund, rueckfrage_id, actor, erfasst_am)
                 values ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(buchung)
            .bind(if buchung.is_none() { Some(jahr) } else { None })
            .bind(grund)
            .bind(id)
            .bind(crate::actor_json(ctx)?)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
    }
    Ok(())
}

// ---------- the status query ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Wechsel {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// grenze, verzicht or vorjahr.
    #[serde(rename = "reason")]
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Verzicht {
    #[serde(rename = "from_year")]
    pub ab_jahr: i32,
    pub widerruf_ab_jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Umsatz {
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub grenze: Betrag,
    /// laufendes_jahr or gruendungsjahr.
    pub grenze_art: String,
    #[serde(rename = "warning_from")]
    pub warnung_ab: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vorjahr {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub grenze: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct GrenzenQuelle {
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Folge {
    pub text: String,
    pub norm: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KleinunternehmerStatus {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub kleinunternehmer: bool,
    pub wechsel: Option<Wechsel>,
    pub verzicht: Option<Verzicht>,
    pub gruendungsjahr: bool,
    pub taetigkeit_beginn: Option<NaiveDate>,
    pub gesamtumsatz: Umsatz,
    #[serde(rename = "prior_year")]
    pub vorjahr: Vorjahr,
    pub grenzen: GrenzenQuelle,
    #[serde(rename = "question")]
    pub rueckfrage: Option<Rueckfrage>,
    pub folgen: Vec<Folge>,
    /// Advances received as a Kleinunternehmer for a turnover under regular taxation that a person has to act on.
    pub advances: Vec<crate::ku_advance::KuAdvance>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "KleinunternehmerJahrPayload")]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    #[serde(default)]
    #[serde(rename = "year")]
    pub jahr: Option<i32>,
}

pub struct Status;

impl Command for Status {
    const NAME: &'static str = "kleinunternehmer.status";
    const DESCRIPTION: &'static str = "The Kleinunternehmer status of a year (§ 19 UStG): status, change, Verzicht, Gesamtumsatz from the payments received against the limits of the rule data, an open question, and its consequences.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = KleinunternehmerStatus;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<KleinunternehmerStatus, Error> {
        let heute = ctx.heute();
        let jahr = p.jahr.unwrap_or(heute.year());
        let tag = if jahr < heute.year() {
            NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or_else(|| internal("year"))?
        } else {
            heute
        };
        let st = regeln::status(ctx, tag).await?;
        let wechsel: Option<(NaiveDate, Value)> = sqlx::query_as(
            "select gueltig_ab, wert from stammdaten_stand where feld = 'kleinunternehmer_wechsel'
               and extract(year from gueltig_ab) = $1 order by gueltig_ab desc limit 1",
        )
        .bind(jahr)
        .fetch_optional(ctx.db())
        .await?;
        let verzicht: Option<NaiveDate> = sqlx::query_scalar(
            "select max(gueltig_ab) from stammdaten_stand where feld = 'kleinunternehmer_verzicht' and wert = 'true'::jsonb",
        )
        .fetch_one(ctx.db())
        .await?;
        let beginn = crate::taetigkeit_beginn(ctx).await?;
        let (grenze, art, g) = grenze_des_jahres(ctx, jahr).await?;
        let summe = gesamtumsatz(ctx, jahr).await?;
        let vorjahr = vorjahresumsatz(ctx, jahr).await?;
        let rueckfrage = match offene(ctx).await? {
            Some((_, v)) => crate::eingang::vorgang(ctx, v)
                .await?
                .rueckfragen
                .into_iter()
                .find(|r| r.zustand == "offen"),
            None => None,
        };
        let s = ctx.sprache;
        let f = |en: &str, de: &str, norm: &str| Folge {
            text: s.pick(en, de).into(),
            norm: norm.into(),
        };
        let mut folgen = vec![
            f(
                "Your turnover is tax-free; an invoice states no tax and says that the exemption for Kleinunternehmer applies.",
                "Deine Umsätze sind steuerfrei; eine Rechnung weist keine Steuer aus und nennt die Steuerbefreiung für Kleinunternehmer.",
                "§ 19 Abs. 1 Satz 1 UStG; § 34a UStDV",
            ),
            f(
                "No Vorsteuerabzug: the gross amount of an expense is the cost.",
                "Kein Vorsteuerabzug: bei Ausgaben ist der Bruttobetrag der Aufwand.",
                "§ 15 Abs. 2 Satz 1 Nr. 1 UStG",
            ),
            f(
                "No Voranmeldung and no yearly return for your own turnover, except for periods with tax you owe as recipient of a service (§ 13b) or for an innergemeinschaftlicher Erwerb.",
                "Keine Voranmeldung und keine Jahreserklärung für deine eigenen Umsätze, außer für Zeiträume mit Steuer, die du als Leistungsempfänger (§ 13b) oder für einen innergemeinschaftlichen Erwerb schuldest.",
                "§ 19 Abs. 1 Satz 2, § 18 Abs. 4a UStG",
            ),
            f(
                "No Zusammenfassende Meldung.",
                "Keine Zusammenfassende Meldung.",
                "§ 18a Abs. 4 UStG",
            ),
            f(
                "An invoice that states tax makes you owe it.",
                "Weist eine Rechnung Steuer aus, schuldest du sie.",
                "§ 14c Abs. 1 UStG",
            ),
        ];
        if beginn.is_none() {
            folgen.push(f(
                "The day the business began is missing in the master data; the year is checked against the limit of a year that is not the year of foundation.",
                "Der Beginn der Tätigkeit fehlt in den Stammdaten; geprüft wird gegen die Grenze eines Jahres, das nicht das Gründungsjahr ist.",
                "Abschnitt 19.1 Abs. 3 UStAE",
            ));
        }
        Ok(KleinunternehmerStatus {
            jahr,
            kleinunternehmer: st.kleinunternehmer,
            wechsel: wechsel.map(|(datum, w)| Wechsel {
                datum,
                grund: w.as_str().unwrap_or_default().into(),
            }),
            verzicht: verzicht.map(|d| Verzicht {
                ab_jahr: d.year(),
                widerruf_ab_jahr: d.year() + 5,
            }),
            gruendungsjahr: art == "gruendungsjahr",
            taetigkeit_beginn: beginn,
            gesamtumsatz: Umsatz {
                betrag: summe,
                grenze,
                grenze_art: art.into(),
                warnung_ab: (grenze * warnung_prozent(ctx) / Betrag::ONE_HUNDRED).round_dp(2),
            },
            vorjahr: Vorjahr {
                jahr: jahr - 1,
                betrag: vorjahr,
                grenze: g.werte.vorjahr,
            },
            grenzen: GrenzenQuelle {
                gueltig_ab: g.version.gueltig_ab,
                quelle_url: g.version.quelle_url.clone(),
                abgerufen_am: g.version.abgerufen_am,
            },
            rueckfrage,
            folgen,
            advances: crate::ku_advance::open(ctx).await?,
        })
    }
}
