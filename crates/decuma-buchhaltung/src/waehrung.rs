//! Foreign currency on a Beleg (Books 4, #124, ADR 0031): the BMF monthly rates as rule data
//! (art `kurs`), rates a person enters from the official publication, and the conversion record
//! of a Buchung. The arithmetic is `ausgaben` (pure).

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{actor_json, internal, validation};

#[derive(Deserialize)]
struct KursRegel {
    waehrung: String,
    monat: String,
    kurs: Betrag,
    fundstelle: String,
}

/// A rate found for a currency and month.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Kurs {
    pub waehrung: String,
    /// YYYY-MM.
    #[serde(rename = "month")]
    pub monat: String,
    /// Units of the currency per euro.
    #[serde(rename = "exchange_rate")]
    pub kurs: Betrag,
    /// regelwerk or person.
    pub quelle: String,
    pub fundstelle: String,
    pub quelle_url: Option<String>,
    pub veroeffentlicht_am: Option<NaiveDate>,
}

fn monat_text(m: NaiveDate) -> String {
    format!("{:04}-{:02}", m.year(), m.month())
}

async fn aus_regeln(ctx: &mut Ctx, monat: NaiveDate) -> Result<Vec<Kurs>, Error> {
    // One version per run of scripts/bmf-kurse.py (kennung `bmf_<jahr>_<monat>`); the newest
    // publication first, so its value wins where two list the same month.
    let rows: Vec<(String, String, serde_json::Value)> = sqlx::query_as(
        "select kennung, quelle_url, inhalt from regelwerk_version where art = 'kurs' and kennung like 'bmf\\_%' and gueltig_ab <= $1
         and (gueltig_bis is null or gueltig_bis >= $1) order by kennung desc",
    )
    .bind(monat)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for (_, url, inhalt) in rows {
        let e: Vec<KursRegel> = serde_json::from_value(inhalt).map_err(internal)?;
        out.extend(e.into_iter().map(|k| Kurs {
            waehrung: k.waehrung,
            monat: k.monat,
            kurs: k.kurs,
            quelle: "regelwerk".into(),
            fundstelle: k.fundstelle,
            quelle_url: Some(url.clone()),
            veroeffentlicht_am: None,
        }));
    }
    Ok(out)
}

type EingabeRow = (String, NaiveDate, Betrag, NaiveDate, String);

async fn eingaben(ctx: &mut Ctx) -> Result<Vec<Kurs>, Error> {
    let rows: Vec<EingabeRow> = sqlx::query_as(
        "select waehrung, monat, kurs, veroeffentlicht_am, fundstelle from kurs_eingabe order by monat, waehrung",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(w, m, k, v, f)| Kurs {
            waehrung: w,
            monat: monat_text(m),
            kurs: k.normalize(),
            quelle: "person".into(),
            fundstelle: f,
            quelle_url: None,
            veroeffentlicht_am: Some(v),
        })
        .collect())
}

/// The rate of a currency for a month: the rule data first, then what a person entered.
pub(crate) async fn finden(ctx: &mut Ctx, waehrung: &str, monat: NaiveDate) -> Result<Option<Kurs>, Error> {
    let m = monat_text(monat);
    if let Some(k) = aus_regeln(ctx, monat)
        .await?
        .into_iter()
        .find(|k| k.waehrung == waehrung && k.monat == m)
    {
        return Ok(Some(k));
    }
    Ok(eingaben(ctx)
        .await?
        .into_iter()
        .find(|k| k.waehrung == waehrung && k.monat == m))
}

/// One day of the euro reference rates of the ECB (rule data `kurs` `ezb_<last day>`).
#[derive(Clone, Debug, Deserialize)]
pub struct EzbTag {
    pub tag: NaiveDate,
    pub kurse: std::collections::BTreeMap<String, Betrag>,
}

/// The ECB rate of a currency for a booking day: the day's, else the last one published before it
/// (weekend, TARGET closing day; kb waehrungsumrechnung.md, "Bankkonto in fremder Währung", Nr. 3).
/// `bis`: the last day the table covers (a later day may have a rate not in it yet: none).
pub fn ezb_kurs(tage: &[EzbTag], waehrung: &str, tag: NaiveDate, bis: NaiveDate) -> Option<(NaiveDate, Betrag)> {
    if tag > bis {
        return None;
    }
    tage.iter()
        .filter(|t| t.tag <= tag)
        .filter_map(|t| Some((t.tag, *t.kurse.get(waehrung)?)))
        .max_by_key(|x| x.0)
}

/// The ECB rates of the newest run of scripts/ezb-kurse.py valid for `tag` (kennung `ezb_<day>`)
/// and the last day it covers: the day before its retrieval (the rate of a day is published that
/// afternoon).
pub async fn ezb_tage(ctx: &mut Ctx, tag: NaiveDate) -> Result<(Vec<EzbTag>, NaiveDate), Error> {
    let row: Option<(NaiveDate, Value)> = sqlx::query_as(
        "select abgerufen_am, inhalt from regelwerk_version where art = 'kurs' and kennung like 'ezb\\_%' and gueltig_ab <= $1
         and (gueltig_bis is null or gueltig_bis >= $1) order by kennung desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    Ok(match row {
        Some((am, inhalt)) => (
            serde_json::from_value(inhalt).map_err(internal)?,
            am.pred_opt().unwrap_or(am),
        ),
        None => (vec![], NaiveDate::MIN),
    })
}

/// A currency code of the form ISO 4217 uses (three capitals); EUR needs no rate.
pub(crate) fn waehrung_pruefen(w: &str) -> Result<(), Error> {
    if w.len() == 3 && w.chars().all(|c| c.is_ascii_uppercase()) {
        Ok(())
    } else {
        Err(validation(
            format!("{w} is no currency code (three capital letters, ISO 4217)"),
            format!("{w} ist kein Währungscode (drei Großbuchstaben, ISO 4217)."),
        ))
    }
}

/// Records the conversion of a Buchung.
pub(crate) async fn eintragen(ctx: &mut Ctx, buchung: Uuid, k: &Kurs, betraege: Value) -> Result<(), Error> {
    let monat: NaiveDate = format!("{}-01", k.monat).parse().map_err(internal)?;
    sqlx::query(
        "insert into umrechnung (mandant_id, buchung_id, waehrung, monat, kurs, quelle, fundstelle, quelle_url, betraege)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(ctx.target.id())
    .bind(buchung)
    .bind(&k.waehrung)
    .bind(monat)
    .bind(k.kurs)
    .bind(&k.quelle)
    .bind(&k.fundstelle)
    .bind(&k.quelle_url)
    .bind(betraege)
    .execute(ctx.db())
    .await?;
    Ok(())
}

type UmrechnungRow = (String, NaiveDate, Betrag, String, String, Option<String>, Value);

/// The conversion of a Buchung, for case.get.
pub(crate) async fn der_buchung(ctx: &mut Ctx, buchung: Uuid) -> Result<Option<Value>, Error> {
    let row: Option<UmrechnungRow> = sqlx::query_as(
        "select waehrung, monat, kurs, quelle, fundstelle, quelle_url, betraege from umrechnung where buchung_id = $1",
    )
    .bind(buchung)
    .fetch_optional(ctx.db())
    .await?;
    Ok(row.map(|(w, m, k, q, f, u, b)| {
        json!({ "waehrung": w, "monat": monat_text(m), "kurs": k.normalize().to_string(), "quelle": q,
                "fundstelle": f, "quelle_url": u, "betraege": b })
    }))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KursEingabe {
    pub waehrung: String,
    /// YYYY-MM.
    #[serde(rename = "month")]
    pub monat: String,
    /// Units of the currency per euro, as the official publication states it.
    #[serde(rename = "exchange_rate")]
    pub kurs: Betrag,
    pub veroeffentlicht_am: NaiveDate,
    /// Title or reference of the publication.
    pub fundstelle: String,
    /// The Rückfrage `kurs_fehlt` whose Vorschlag is booked with this rate.
    #[serde(default)]
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KursErfasst {
    pub waehrung: String,
    #[serde(rename = "month")]
    pub monat: String,
    #[serde(rename = "exchange_rate")]
    pub kurs: Betrag,
    pub buchung_id: Option<Uuid>,
}

/// `exchange_rate.record`: a monthly rate entered by a person from the official publication.
pub struct KursErfassen;

impl Command for KursErfassen {
    const NAME: &'static str = "exchange_rate.record";
    const DESCRIPTION: &'static str = "Enter the BMF monthly exchange rate of a currency and month as the official publication states it (stored as entered by a person); with rueckfrage_id the waiting Vorschlag is booked with it.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KursEingabe;
    type Output = KursErfasst;
    async fn handle(p: KursEingabe, ctx: &mut Ctx) -> Result<KursErfasst, Error> {
        waehrung_pruefen(&p.waehrung)?;
        let monat: NaiveDate = format!("{}-01", p.monat)
            .parse()
            .map_err(|_| validation("monat is YYYY-MM", "monat hat die Form JJJJ-MM."))?;
        if p.waehrung == "EUR" {
            return Err(validation("EUR needs no rate", "Für EUR gibt es keinen Kurs."));
        }
        if p.kurs <= Betrag::ZERO {
            return Err(validation(
                "the rate must be above zero",
                "Der Kurs muss über null liegen.",
            ));
        }
        if monat > crate::ausgaben::monat(ctx.heute()) || p.veroeffentlicht_am > ctx.heute() {
            return Err(validation(
                "a rate is published for a past month",
                "Ein Kurs wird für einen vergangenen Monat veröffentlicht.",
            ));
        }
        if p.fundstelle.trim().is_empty() {
            return Err(validation("fundstelle is required", "Die Fundstelle fehlt.")
                .next("Name the publication the rate comes from.")
                .next_de("Nenne die Veröffentlichung, aus der der Kurs stammt."));
        }
        if let Some(k) = finden(ctx, &p.waehrung, monat).await? {
            return Err(Error::new(
                Code::Conflict,
                format!(
                    "a rate for {} {} exists already ({}, {})",
                    p.waehrung, p.monat, k.kurs, k.fundstelle
                ),
            )
            .de(format!(
                "Für {} im {} gibt es schon einen Kurs ({}, {}).",
                p.waehrung,
                crate::DE.monat(monat),
                k.kurs.to_string().replace('.', ","),
                k.fundstelle
            ))
            .next("Use the rate that is there (exchange_rate.list).")
            .next_de("Nimm den vorhandenen Kurs (exchange_rate.list)."));
        }
        sqlx::query(
            "insert into kurs_eingabe (mandant_id, id, waehrung, monat, kurs, veroeffentlicht_am, fundstelle, erfasst_am, actor)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(&p.waehrung)
        .bind(monat)
        .bind(p.kurs)
        .bind(p.veroeffentlicht_am)
        .bind(p.fundstelle.trim())
        .bind(ctx.now)
        .bind(actor_json(ctx)?)
        .execute(ctx.db())
        .await?;
        let buchung_id = match p.rueckfrage_id {
            Some(r) => crate::eingang::kurs_rueckfrage_beantworten(ctx, r).await?,
            None => None,
        };
        Ok(KursErfasst {
            waehrung: p.waehrung,
            monat: p.monat,
            kurs: p.kurs,
            buchung_id,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KursListePayload {
    #[serde(default)]
    pub waehrung: Option<String>,
}

/// `exchange_rate.list`: the rates of the rule data and those entered by a person.
pub struct KursListe;

impl Command for KursListe {
    const NAME: &'static str = "exchange_rate.list";
    const DESCRIPTION: &'static str =
        "The monthly exchange rates available for the conversion: from the rule data (BMF) and entered by a person.";
    const KIND: Kind = Kind::Query;
    type Payload = KursListePayload;
    type Output = Vec<Kurs>;
    async fn handle(p: KursListePayload, ctx: &mut Ctx) -> Result<Vec<Kurs>, Error> {
        let heute = ctx.heute();
        let mut alle = aus_regeln(ctx, heute).await?;
        alle.extend(eingaben(ctx).await?);
        alle.retain(|k| p.waehrung.as_ref().is_none_or(|w| &k.waehrung == w));
        Ok(alle)
    }
}
