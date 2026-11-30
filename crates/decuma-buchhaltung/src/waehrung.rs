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
    #[serde(rename = "currency", alias = "waehrung")]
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

/// One day of the euro reference rates (the ECB's, or the rates a person recorded).
#[derive(Clone, Debug, Deserialize)]
pub struct EzbTag {
    pub tag: NaiveDate,
    pub kurse: std::collections::BTreeMap<String, Betrag>,
}

/// The rate of a currency for a booking day: the day's, else the last one published before it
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

/// The euro reference rates in the XML the ECB publishes (the daily, the 90-day and the historical
/// file: `<Cube time="...">` holding `<Cube currency="..." rate="..."/>`): (day, currency, rate as
/// published). A DOCTYPE is refused (nothing is resolved or fetched).
pub fn ezb_xml(text: &str) -> Result<Vec<(NaiveDate, String, Betrag)>, String> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_str(text);
    let (mut tag, mut out) = (None, vec![]);
    loop {
        match r.read_event().map_err(|e| e.to_string())? {
            Event::DocType(_) => return Err("a DOCTYPE is not read".into()),
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"Cube" => {
                let mut a = std::collections::BTreeMap::new();
                for x in e.attributes() {
                    let x = x.map_err(|e| e.to_string())?;
                    let v = std::str::from_utf8(&x.value).map_err(|e| e.to_string())?.to_string();
                    a.insert(String::from_utf8_lossy(x.key.local_name().as_ref()).into_owned(), v);
                }
                if let Some(t) = a.get("time") {
                    tag = Some(t.parse::<NaiveDate>().map_err(|_| format!("time {t} is no day"))?);
                }
                if let (Some(w), Some(k)) = (a.get("currency"), a.get("rate")) {
                    let t = tag.ok_or("a rate outside a day")?;
                    let k: Betrag = k.parse().map_err(|_| format!("rate {k} of {w} is no number"))?;
                    if waehrung_pruefen(w).is_err() || k <= Betrag::ZERO {
                        return Err(format!("{w} {k} is no rate"));
                    }
                    out.push((t, w.clone(), k));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if out.is_empty() {
        return Err("no rate in the file".into());
    }
    Ok(out)
}

/// The reference rate of a currency for a booking day (kb waehrungsumrechnung.md, "Bankkonto in
/// fremder Währung", Nr. 3 and 6): the rate a person recorded from a document for the day or the
/// last day before it (it wins on the same day), else the ECB's of the feed (`referenzkurs`).
/// None while no rate covers the day: a day after the newest rate known may still get its own.
/// Returns (day of the rate, rate, `angabe` or `ezb`).
pub async fn referenzkurs(
    ctx: &mut Ctx,
    waehrung: &str,
    tag: NaiveDate,
) -> Result<Option<(NaiveDate, Betrag, &'static str)>, Error> {
    // ponytail: a week back is longer than any closing of the TARGET calendar; a longer gap (the
    // feed was down) has no rate and asks.
    let rows: Vec<(NaiveDate, Betrag, bool)> = sqlx::query_as(
        "select tag, kurs, true from referenzkurs_eingabe where waehrung = $1 and tag between $2 - 7 and $2
         union all
         select tag, kurs, false from referenzkurs where waehrung = $1 and tag between $2 - 7 and $2",
    )
    .bind(waehrung)
    .bind(tag)
    .fetch_all(ctx.db())
    .await?;
    let bis: Option<NaiveDate> = sqlx::query_scalar(
        "select greatest((select max(tag) from referenzkurs), (select max(tag) from referenzkurs_eingabe where waehrung = $1))",
    )
    .bind(waehrung)
    .fetch_one(ctx.db())
    .await?;
    let Some(bis) = bis else { return Ok(None) };
    let tage = |person: bool| -> Vec<EzbTag> {
        rows.iter()
            .filter(|r| r.2 == person)
            .map(|r| EzbTag {
                tag: r.0,
                kurse: [(waehrung.to_string(), r.1)].into(),
            })
            .collect()
    };
    let person = ezb_kurs(&tage(true), waehrung, tag, bis);
    let ezb = ezb_kurs(&tage(false), waehrung, tag, bis);
    Ok(match (person, ezb) {
        (Some(p), Some(e)) if e.0 > p.0 => Some((e.0, e.1, "ezb")),
        (Some(p), _) => Some((p.0, p.1, "angabe")),
        (None, Some(e)) => Some((e.0, e.1, "ezb")),
        (None, None) => None,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenceRateInput {
    /// ISO 4217, not EUR.
    pub currency: String,
    /// The day the rate is for.
    pub day: NaiveDate,
    /// Units of the currency per euro, as the document states it.
    pub rate: Betrag,
    /// What documents it: the ECB's publication of the day, the bank's notice.
    pub evidence: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ReferenceRate {
    pub currency: String,
    pub day: NaiveDate,
    pub rate: Betrag,
    /// ecb (the feed of the installation) or recorded (by a person, with its evidence).
    pub source: String,
    pub evidence: Option<String>,
}

/// `reference_rate.record`: a day's rate of a currency recorded by a person from a document, for a
/// Bankkonto in that currency and the conversion at the Stichtag. Without the feed (an installation
/// offline) it is the way in; with it, it replaces the ECB's rate of that day.
pub struct ReferenceRateRecord;

impl Command for ReferenceRateRecord {
    const NAME: &'static str = "reference_rate.record";
    const DESCRIPTION: &'static str = "Record the exchange rate of a currency for a day from a document (the ECB's publication, the bank's notice): a Bankkonto in that currency converts its lines of that day with it, and of the following days until a newer rate; the conversion at the Stichtag reads it.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ReferenceRateInput;
    type Output = ReferenceRate;
    async fn handle(p: ReferenceRateInput, ctx: &mut Ctx) -> Result<ReferenceRate, Error> {
        waehrung_pruefen(&p.currency)?;
        if p.currency == "EUR" {
            return Err(validation("EUR needs no rate", "Für EUR gibt es keinen Kurs."));
        }
        if p.rate <= Betrag::ZERO {
            return Err(validation(
                "the rate must be above zero",
                "Der Kurs muss über null liegen.",
            ));
        }
        if p.day > ctx.heute() {
            return Err(validation(
                "a rate is recorded for a past day or today",
                "Ein Kurs wird für einen vergangenen Tag oder heute erfasst.",
            ));
        }
        if p.evidence.trim().is_empty() {
            return Err(validation("evidence is required", "Der Nachweis fehlt.")
                .next("Name the document the rate comes from (the ECB's publication of the day, the bank's notice).")
                .next_de("Nenne den Beleg des Kurses (Veröffentlichung der EZB für den Tag, Mitteilung der Bank)."));
        }
        let da: Option<Betrag> =
            sqlx::query_scalar("select kurs from referenzkurs_eingabe where waehrung = $1 and tag = $2")
                .bind(&p.currency)
                .bind(p.day)
                .fetch_optional(ctx.db())
                .await?;
        if let Some(k) = da {
            return Err(Error::new(
                Code::Conflict,
                format!(
                    "a rate of {} for {} is recorded already ({})",
                    p.currency,
                    p.day,
                    k.normalize()
                ),
            )
            .de(format!(
                "Für {} am {} ist schon ein Kurs erfasst ({}).",
                p.currency,
                crate::DE.tag(p.day),
                k.normalize().to_string().replace('.', ",")
            ))
            .next("Use the rate that is there (reference_rate.list).")
            .next_de("Nimm den erfassten Kurs."));
        }
        sqlx::query(
            "insert into referenzkurs_eingabe (mandant_id, id, waehrung, tag, kurs, nachweis, erfasst_am, actor)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(&p.currency)
        .bind(p.day)
        .bind(p.rate)
        .bind(p.evidence.trim())
        .bind(ctx.now)
        .bind(actor_json(ctx)?)
        .execute(ctx.db())
        .await?;
        Ok(ReferenceRate {
            currency: p.currency,
            day: p.day,
            rate: p.rate,
            source: "recorded".into(),
            evidence: Some(p.evidence.trim().to_string()),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenceRateListPayload {
    #[serde(default)]
    pub currency: Option<String>,
    /// The first day listed; default 31 days before today.
    #[serde(default)]
    pub since: Option<NaiveDate>,
}

/// `reference_rate.list`: the day rates known for a currency: the ECB's from the feed of the
/// installation and those a person recorded.
pub struct ReferenceRateList;

impl Command for ReferenceRateList {
    const NAME: &'static str = "reference_rate.list";
    const DESCRIPTION: &'static str = "The exchange rates per day a Bankkonto in another currency converts with: the ECB's reference rates the installation fetched and the rates a person recorded, newest first.";
    const KIND: Kind = Kind::Query;
    type Payload = ReferenceRateListPayload;
    type Output = Vec<ReferenceRate>;
    async fn handle(p: ReferenceRateListPayload, ctx: &mut Ctx) -> Result<Vec<ReferenceRate>, Error> {
        let since = p.since.unwrap_or(ctx.heute() - chrono::Duration::days(31));
        let rows: Vec<(String, NaiveDate, Betrag, String, Option<String>)> = sqlx::query_as(
            "select waehrung, tag, kurs, 'recorded', nachweis from referenzkurs_eingabe where tag >= $1 and ($2::text is null or waehrung = $2)
             union all
             select waehrung, tag, kurs, 'ecb', null from referenzkurs where tag >= $1 and ($2::text is null or waehrung = $2)
             order by 2 desc, 1, 4 desc",
        )
        .bind(since)
        .bind(&p.currency)
        .fetch_all(ctx.db())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(currency, day, rate, source, evidence)| ReferenceRate {
                currency,
                day,
                rate: rate.normalize(),
                source,
                evidence,
            })
            .collect())
    }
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
        json!({ "currency": w, "monat": monat_text(m), "kurs": k.normalize().to_string(), "quelle": q,
                "fundstelle": f, "quelle_url": u, "betraege": b })
    }))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KursEingabe {
    #[serde(rename = "currency", alias = "waehrung")]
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
    #[serde(rename = "currency", alias = "waehrung")]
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
    const DESCRIPTION: &'static str = "Enter the BMF monthly exchange rate of a currency and month as the official publication states it (stored as entered by a person); with rueckfrage_id the waiting proposal is booked with it.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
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

/// The amounts of one captured line as the invoice states them in its currency.
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "CurrencyRow")]
#[serde(deny_unknown_fields)]
pub struct CurrencyRow {
    /// The Entgelt.
    pub netto: Betrag,
    /// The tax, where the line was captured with tax.
    #[serde(default)]
    pub steuer: Option<Betrag>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CurrencyAdd {
    pub buchung_id: Uuid,
    /// ISO 4217 code of the invoice.
    pub currency: String,
    /// The month whose rate converts the invoice (YYYY-MM), § 16 Abs. 6 UStG.
    pub month: String,
    /// One per captured line, in their order.
    pub rows: Vec<CurrencyRow>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CurrencyAdded {
    pub buchung_id: Uuid,
    pub currency: String,
    pub month: String,
    pub exchange_rate: Betrag,
}

/// Whether Entgelt and tax of an invoice, each divided by the rate, give the booked euro amounts to
/// the cent (kb umsatzsteuer/waehrungsumrechnung.md, "Kursdifferenz bei der Zahlung"; catalog
/// op-waehrung-021).
pub fn gives_booked(row: CurrencyRow, rate: Betrag, net_euro: Betrag, tax_euro: Option<Betrag>) -> bool {
    crate::ausgaben::umrechnen(row.netto, rate) == net_euro
        && row.steuer.map(|s| crate::ausgaben::umrechnen(s, rate)) == tax_euro.filter(|t| !t.is_zero())
}

/// `buchung.add_currency`: the currency of an invoice that was captured in euro.
pub struct CurrencyAddCommand;

impl Command for CurrencyAddCommand {
    const NAME: &'static str = "buchung.add_currency";
    const DESCRIPTION: &'static str = "Add the currency, amounts and rate month of an invoice in a foreign currency that was captured in euro, when Entgelt and tax divided by the rate give the booked amounts to the cent (else correct the capture). The payment may then leave an exchange difference (bank_transaction.assign, difference kursdifferenz). Nothing is booked.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = CurrencyAdd;
    type Output = CurrencyAdded;
    async fn handle(p: CurrencyAdd, ctx: &mut Ctx) -> Result<CurrencyAdded, Error> {
        waehrung_pruefen(&p.currency)?;
        let monat: NaiveDate = format!("{}-01", p.month)
            .parse()
            .map_err(|_| validation("month is YYYY-MM", "Der Monat hat die Form JJJJ-MM."))?;
        let captured: Option<Option<Value>> = sqlx::query_scalar(
            "select erfassung from buchung b where id = $1 and storno_von is null
               and not exists (select 1 from buchung s where s.storno_von = b.id)",
        )
        .bind(p.buchung_id)
        .fetch_optional(ctx.db())
        .await?;
        let captured = captured.ok_or_else(|| crate::not_found("Buchung", "Diese Buchung"))?;
        let captured = captured.and_then(|v| serde_json::from_value::<crate::erfassung::Erfassung>(v).ok());
        let Some(captured) = captured.filter(|e| e.belegdaten.waehrung.as_deref().is_none_or(|w| w == "EUR")) else {
            return Err(validation(
                "only a Buchung captured in euro takes the currency of its invoice later",
                "Nur eine in Euro erfasste Buchung nimmt die Währung ihrer Rechnung nachträglich auf.",
            ));
        };
        if der_buchung(ctx, p.buchung_id).await?.is_some() {
            return Err(Error::new(Code::Conflict, "this Buchung has its currency already")
                .de("Diese Buchung hat ihre Währung schon."));
        }
        let Some(k) = finden(ctx, &p.currency, monat).await? else {
            return Err(validation(
                format!("no rate for {} {}", p.currency, p.month),
                format!("Für {} im {} fehlt der Kurs.", p.currency, crate::DE.monat(monat)),
            )
            .next("Enter the published rate (exchange_rate.record), then add the currency again.")
            .next_de("Trag den veröffentlichten Kurs ein und ergänze die Währung dann erneut."));
        };
        let zeilen = &captured.belegdaten.zeilen;
        let euro = |z: &crate::erfassung::ZeileErfassung| match (z.netto, z.brutto, z.steuer, z.steuersatz) {
            (Some(n), _, t, _) => Some((n, t)),
            (None, Some(b), Some(t), _) => Some((b - t, Some(t))),
            (None, Some(b), None, Some(r)) if !r.is_zero() => {
                let t = crate::regeln::steuer_aus_brutto(b, r);
                Some((b - t, Some(t)))
            }
            (None, Some(b), None, _) => Some((b, None)),
            _ => None,
        };
        let fits = zeilen.len() == p.rows.len()
            && zeilen
                .iter()
                .zip(&p.rows)
                .all(|(z, r)| euro(z).is_some_and(|(n, t)| gives_booked(*r, k.kurs, n, t)));
        if !fits {
            return Err(validation(
                format!("the amounts at the rate {} do not give the booked euro amounts", k.kurs.normalize()),
                format!(
                    "Die Beträge ergeben mit dem Kurs {} nicht die gebuchten Eurobeträge.",
                    k.kurs.normalize().to_string().replace('.', ",")
                ),
            )
            .next("Correct the capture with the currency of the invoice (beleg_data.correct with korrektur_buchen: true); the amount the card was charged is no base.")
            .next_de("Korrigiere die Erfassung mit der Währung der Rechnung; der abgebuchte Betrag ist keine Bemessungsgrundlage."));
        }
        let betraege: Vec<Value> = p
            .rows
            .iter()
            .zip(zeilen)
            .enumerate()
            .map(|(i, (r, z))| {
                let (n, t) = euro(z).unwrap_or_default();
                json!({ "zeile": i + 1, "netto": r.netto, "steuer": r.steuer, "netto_euro": n, "steuer_euro": t,
                        "monat": k.monat, "kurs": k.kurs.normalize().to_string() })
            })
            .collect();
        eintragen(ctx, p.buchung_id, &k, Value::Array(betraege)).await?;
        Ok(CurrencyAdded {
            buchung_id: p.buchung_id,
            currency: p.currency,
            month: p.month,
            exchange_rate: k.kurs,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KursListePayload {
    #[serde(default)]
    #[serde(rename = "currency", alias = "waehrung")]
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

#[test]
fn the_ecb_xml_is_read_per_day() {
    let x = r#"<?xml version="1.0"?><gesmes:Envelope xmlns:gesmes="http://www.gesmes.org/xml/2002-08-01" xmlns="http://www.ecb.int/vocabulary/2002-08-01/eurofxref"><Cube><Cube time='2026-11-25'><Cube currency='USD' rate='1.0512'/><Cube currency='JPY' rate='163.2'/></Cube><Cube time='2026-11-24'><Cube currency='USD' rate='1.05'/></Cube></Cube></gesmes:Envelope>"#;
    let k = ezb_xml(x).unwrap();
    assert_eq!(k.len(), 3);
    assert_eq!(
        k[0],
        ("2026-11-25".parse().unwrap(), "USD".into(), "1.0512".parse().unwrap())
    );
    assert_eq!(k[2].0, "2026-11-24".parse::<NaiveDate>().unwrap());
    assert!(ezb_xml("<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]><Cube/>").is_err());
    assert!(ezb_xml("<html>maintenance</html>").is_err());
}
