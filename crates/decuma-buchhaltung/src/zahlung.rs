//! Books 2 (issue #115, ADR 0028): Offene Posten derived from the Journal, the payment Buchung
//! that settles them (by hand or through the Abgleich), and under Istversteuerung the share of
//! Bemessungsgrundlage and tax that a payment makes due (kb banking/zahlungsabgleich-und-offene-posten.md,
//! umsatzsteuer/soll-und-istversteuerung.md).

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

use crate::journal::{self, Buchung, Line, Neu, Rolle, Seite};
use crate::regeln;
use crate::{DE, betrieb, not_found, validation};

/// The Konten of the roles of every Kontenplan (betrieb_id, rolle, konto), as a query to put in a
/// `with rolle as (...)`: code never names a Konto number.
// A Personenkonto (own Konto of five digits: Debitoren below 70000, Kreditoren from it; kb
// jahresabschluss/gliederung-bilanz-und-guv.md, Personenkonten) is an OP account like the
// Forderungen and Verbindlichkeiten of the Kontenrahmen (#216).
macro_rules! rollen {
    () => {
        "select kp.betrieb_id, k->>'rolle' as rolle, k->>'schluessel' as konto
           from kontenplan kp
           join regelwerk_version r on r.art = 'kontenrahmen' and r.kennung = kp.kontenrahmen
             and r.gueltig_ab = kp.kontenrahmen_ab
           cross join jsonb_array_elements(r.inhalt) k where k ? 'rolle'
         union all
         select betrieb_id, case when nummer < '70000' then 'forderungen' else 'verbindlichkeiten' end, nummer
           from konto_eigen where length(nummer) = 5"
    };
}
pub(crate) use rollen;

/// The Konto of a role in the Kontenplan of the Betrieb (rolle: forderungen, verbindlichkeiten,
/// bank, kasse, gesellschafter, privateinlage).
pub(crate) async fn rollen_konto(ctx: &mut Ctx, datum: NaiveDate, rolle: &str) -> Result<String, Error> {
    let b = betrieb(ctx, None).await?;
    journal::plan(ctx, b, datum, false).await?.konto_der_rolle(rolle)
}

/// The Konto of the Betrieb's Kontenplan for a Konto the code names in SKR04.
pub(crate) async fn regel_konto(ctx: &mut Ctx, datum: NaiveDate, skr04: &str) -> Result<String, Error> {
    let b = betrieb(ctx, None).await?;
    journal::plan(ctx, b, datum, false).await?.konto_der_regel(skr04)
}

use decuma_commands::konflikt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ZahlungArt")]
#[serde(rename_all = "snake_case")]
pub enum Art {
    Forderung,
    Verbindlichkeit,
    /// An Anzahlung requested by an Anzahlungsrechnung: no Buchung before it is received;
    /// posten_id is the Rechnung.
    Anzahlung,
}

impl Art {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Art::Forderung => "forderung",
            Art::Verbindlichkeit => "verbindlichkeit",
            Art::Anzahlung => "anzahlung",
        }
    }
    pub(crate) fn rolle(self) -> &'static str {
        match self {
            Art::Forderung | Art::Anzahlung => "forderungen",
            Art::Verbindlichkeit => "verbindlichkeiten",
        }
    }
    /// Money comes in on it.
    pub(crate) fn eingang(self) -> bool {
        self != Art::Verbindlichkeit
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ZahlungWeg")]
#[serde(rename_all = "snake_case")]
pub enum Weg {
    Bank,
    Bar,
    PrivatAusgelegt,
    /// The customer's payment arrived at a payment provider; the payout to the bank follows.
    PaymentProvider,
}

impl Weg {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Weg::Bank => "bank",
            Weg::Bar => "bar",
            Weg::PrivatAusgelegt => "privat_ausgelegt",
            Weg::PaymentProvider => "payment_provider",
        }
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "Zahlung")]
pub struct Zahlung {
    #[serde(rename = "payment_id")]
    pub zahlung_id: Uuid,
    /// The payment Buchung.
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// Negative for a returned payment.
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub weg: String,
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Option<Uuid>,
    /// The Bankumsätze linked to the payment Buchung.
    #[serde(rename = "bank_transaction_ids", alias = "umsatz_ids")]
    pub umsatz_ids: Vec<Uuid>,
    /// Its Buchung was reversed; it no longer counts.
    pub storniert: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct OffenerPosten {
    /// The buchung_id of the Buchung that created it.
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
    #[serde(rename = "kind")]
    pub art: Art,
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    pub rechnungsnummer: Option<String>,
    pub leistungsdatum: Option<NaiveDate>,
    /// The day the Rechnung was held (Vorsteuer paid before the performance).
    #[serde(skip)]
    pub rechnung_erhalten: Option<NaiveDate>,
    /// The day the supply counts with, when it is not `leistungsdatum` (credit: the end of its month).
    #[serde(skip)]
    pub counts_with: Option<NaiveDate>,
    /// The supply is a section (a period with a last day, not one day), or the month of a credit.
    #[serde(skip)]
    pub section: bool,
    /// What the Belegdaten say about its period ([`crate::supply_date::Span`]).
    #[serde(skip)]
    pub span: crate::supply_date::Span,
    /// Due date, where the source carried one (an imported invoice).
    #[serde(rename = "due_date")]
    pub faellig_am: Option<NaiveDate>,
    pub beleg_ids: Vec<Uuid>,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    #[serde(rename = "paid")]
    pub gezahlt: Betrag,
    #[serde(rename = "remainder")]
    pub rest: Betrag,
    /// offen, ausgeglichen, guthaben.
    #[serde(rename = "state")]
    pub zustand: String,
    pub alter_tage: i64,
    /// bis_30, 31_60, 61_90, ueber_90 (a classification of the product).
    pub altersklasse: String,
    #[serde(rename = "payments")]
    pub zahlungen: Vec<Zahlung>,
    // Internal: Books 4
    /// The write-off of the remainder: {buchung_id, datum, grund, betrag}, else null.
    pub ausfall: Option<serde_json::Value>,
    /// A Verbindlichkeit: the debtor's correction of the Vorsteuer for uncollectability
    /// (payable.write_off; the debt stays open): {buchung_id, datum, grund, betrag}.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vorsteuer_berichtigt: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buchung: Option<Buchung>,
    /// The issuer of its Beleg, for matching by name.
    #[serde(skip)]
    pub aussteller: Option<String>,
    #[serde(skip)]
    pub vorgang: Option<Uuid>,
    /// An Anzahlungsrechnung settled by a Schlussrechnung: that Schlussrechnung's Posten and
    /// number, so a later payment quoting the Anzahlungsrechnung is matched to it.
    #[serde(skip)]
    pub abgerechnet_mit: Option<(Uuid, String)>,
}

type PostenRow = (
    Uuid,
    i64,
    NaiveDate,
    String,
    Option<Uuid>,
    String,
    Betrag,
    Vec<Uuid>,
    Option<serde_json::Value>,
    Option<NaiveDate>,
    Option<String>,
);
type ZahlungRow = (
    Uuid,
    Uuid,
    Uuid,
    i64,
    NaiveDate,
    Betrag,
    String,
    Option<Uuid>,
    bool,
    Vec<Uuid>,
);

fn altersklasse(tage: i64) -> &'static str {
    match tage {
        ..=30 => "bis_30",
        31..=60 => "31_60",
        61..=90 => "61_90",
        _ => "ueber_90",
    }
}

/// The money side of Buchungen, per Buchung: Soll and Haben on Bank, Kasse, Forderungen,
/// Verbindlichkeiten, Gesellschafter or Privateinlage (the larger is the amount the Beleg was
/// about), and whether it touched Bank, Kasse or a Gesellschafter (paid at once, without a Posten).
pub(crate) async fn geldseite(
    ctx: &mut Ctx,
    buchungen: &[Uuid],
) -> Result<std::collections::HashMap<Uuid, (Betrag, Betrag, bool)>, Error> {
    let zeilen: Vec<(Uuid, String, String, Betrag)> = sqlx::query_as(concat!(
        "with rolle as (",
        rollen!(),
        ") select l.buchung_id, ro.rolle, l.seite, sum(l.betrag) from buchungszeile l
           join buchung x on x.id = l.buchung_id join rolle ro on ro.betrieb_id = x.betrieb_id and ro.konto = l.konto
           where l.buchung_id = any($1)
             and ro.rolle in ('bank', 'kasse', 'forderungen', 'verbindlichkeiten', 'gesellschafter', 'privateinlage')
           group by 1, 2, 3",
    ))
    .bind(buchungen)
    .fetch_all(ctx.db())
    .await?;
    let mut geld = std::collections::HashMap::new();
    for (b, rolle, seite, betrag) in zeilen {
        let e = geld.entry(b).or_insert((Betrag::ZERO, Betrag::ZERO, false));
        if seite == "soll" {
            e.0 += betrag
        } else {
            e.1 += betrag
        }
        e.2 |= !matches!(rolle.as_str(), "forderungen" | "verbindlichkeiten");
    }
    Ok(geld)
}

/// Every Offener Posten with its payments as of `stichtag` (payments dated later do not count).
/// A Posten is a Buchung, neither a Storno nor reversed nor a payment Buchung, with lines on
/// Forderungen (Soll) or Verbindlichkeiten (Haben).
pub(crate) async fn alle(ctx: &mut Ctx, stichtag: NaiveDate, nur: Option<Uuid>) -> Result<Vec<OffenerPosten>, Error> {
    let gelesen = alle_lesen(ctx, nur).await?;
    let (rows, zahlungen, ausfaelle) = (*gelesen).clone();
    let bezug = if stichtag == NaiveDate::MAX {
        ctx.heute()
    } else {
        stichtag
    };
    let mut out = Vec::new();
    for (id, nummer, datum, text, vorgang, rolle, betrag, beleg_ids, felder, faellig_am, belegfeld1) in rows {
        let art = if rolle == "forderungen" {
            Art::Forderung
        } else {
            Art::Verbindlichkeit
        };
        let zs: Vec<Zahlung> = zahlungen
            .iter()
            .filter(|z| z.1 == id && z.4 <= stichtag)
            .map(|z| Zahlung {
                zahlung_id: z.0,
                buchung_id: z.2,
                nummer: z.3,
                datum: z.4,
                betrag: z.5,
                weg: z.6.clone(),
                bankkonto_id: z.7,
                storniert: z.8,
                umsatz_ids: z.9.clone(),
            })
            .collect();
        let gezahlt: Betrag = zs.iter().filter(|z| !z.storniert).map(|z| z.betrag).sum();
        let ausfall = ausfaelle.iter().find(|a| a.0 == id && a.2 <= stichtag);
        // On a Verbindlichkeit the row is the debtor's Vorsteuer correction: the debt stays.
        let (ausfall, berichtigt) = if art == Art::Forderung {
            (ausfall, None)
        } else {
            (None, ausfall)
        };
        // Written off: closed; a later payment is recorded but reopens nothing.
        let rest = if ausfall.is_some() {
            Betrag::new(0, 2)
        } else {
            betrag - gezahlt
        };
        let f = felder.unwrap_or_default();
        let wert = |k: &str| f[k]["wert"].as_str().map(str::to_string);
        let credit = crate::supply_date::credit_day(&f);
        let span = crate::supply_date::stored_span(&f);
        let tage = (bezug - datum).num_days();
        out.push(OffenerPosten {
            posten_id: id,
            art,
            buchung_id: id,
            nummer,
            datum,
            text,
            rechnungsnummer: wert("rechnungsnummer").or(belegfeld1),
            leistungsdatum: wert("leistungsdatum").and_then(|d| d.parse().ok()),
            rechnung_erhalten: wert("rechnung_erhalten_am").and_then(|d| d.parse().ok()),
            counts_with: credit,
            section: credit.is_some() || span != crate::supply_date::Span::Day,
            span,
            faellig_am,
            beleg_ids,
            betrag,
            gezahlt,
            rest,
            ausfall: ausfall
                .map(|a| serde_json::json!({ "buchung_id": a.1, "datum": a.2, "grund": a.3, "betrag": a.4 })),
            vorsteuer_berichtigt: berichtigt
                .map(|a| serde_json::json!({ "buchung_id": a.1, "datum": a.2, "grund": a.3, "betrag": a.4 })),
            zustand: if ausfall.is_some() {
                "ausgebucht"
            } else if rest > Betrag::ZERO {
                "offen"
            } else if rest.is_zero() {
                "ausgeglichen"
            } else {
                "guthaben"
            }
            .into(),
            alter_tage: tage,
            altersklasse: altersklasse(tage).into(),
            zahlungen: zs,
            buchung: None,
            aussteller: wert("aussteller"),
            vorgang,
            abgerechnet_mit: None,
        });
    }
    out.extend(anzahlungen(ctx, stichtag, nur, &zahlungen, bezug).await?);
    Ok(out)
}

type Ausfall = (Uuid, Uuid, NaiveDate, String, Betrag);

/// The rows [`alle`] reads, whatever its Stichtag: read once per query, as the Voranmeldungen, the
/// Fristen and the year-end of one query each ask for the Offene Posten (#31).
#[allow(clippy::type_complexity)]
async fn alle_lesen(
    ctx: &mut Ctx,
    nur: Option<Uuid>,
) -> Result<std::sync::Arc<(Vec<PostenRow>, Vec<ZahlungRow>, Vec<Ausfall>)>, Error> {
    let key = format!("decuma_buchhaltung::zahlung::alle {nur:?}");
    if let Some(r) = ctx.memo::<std::sync::Arc<(Vec<PostenRow>, Vec<ZahlungRow>, Vec<Ausfall>)>>(&key) {
        return Ok((*r).clone());
    }
    let rows: Vec<PostenRow> = sqlx::query_as(concat!(
        "with rolle as (",
        rollen!(),
        ") select b.id, b.nummer, b.datum, b.text, b.vorgang_id, ro.rolle, sum(l.betrag),
           coalesce((select array_agg(bb.beleg_id order by bb.hinzugefuegt_am) from buchung_beleg bb where bb.buchung_id = b.id), '{}'),
           (select d.felder from buchung_beleg bb join belegdaten d on d.beleg_id = bb.beleg_id where bb.buchung_id = b.id
             order by bb.hinzugefuegt_am, d.erfasst_am desc, d.nr desc limit 1),
           (b.erfassung->'umstieg'->'open_item'->>'due_date')::date,
           nullif(b.erfassung->'umstieg'->>'belegfeld1', '')
         from buchung b join buchungszeile l on l.buchung_id = b.id
         join rolle ro on ro.betrieb_id = b.betrieb_id and ro.konto = l.konto
         where ($1::uuid is null or b.id = $1) and b.storno_von is null
           and not exists (select 1 from buchung s where s.storno_von = b.id)
           and not exists (select 1 from zahlung z where z.buchung_id = b.id)
           and ((ro.rolle = 'forderungen' and l.seite = 'soll') or (ro.rolle = 'verbindlichkeiten' and l.seite = 'haben'))
         group by b.id, ro.rolle order by b.datum, b.nummer",
    ))
    .bind(nur)
    .fetch_all(ctx.db())
    .await?;
    let zahlungen: Vec<ZahlungRow> = sqlx::query_as(
        "select z.id, z.posten_id, z.buchung_id, b.nummer, z.datum, z.betrag, z.weg, z.bankkonto_id,
           exists(select 1 from buchung s where s.storno_von = b.id),
           coalesce((select array_agg(o.umsatz_id) from zuordnung o where o.buchung_id = b.id
             and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id)), '{}')
         from zahlung z join buchung b on b.id = z.buchung_id
         where z.posten_id <> z.buchung_id order by z.datum, b.nummer",
    )
    .fetch_all(ctx.db())
    .await?;
    let ausfaelle: Vec<(Uuid, Uuid, NaiveDate, String, Betrag)> = sqlx::query_as(
        "select a.posten_id, a.buchung_id, a.datum, a.grund, a.betrag from forderungsausfall a
         where not exists (select 1 from buchung s where s.storno_von = a.buchung_id)",
    )
    .fetch_all(ctx.db())
    .await?;
    let r = std::sync::Arc::new((rows, zahlungen, ausfaelle));
    ctx.memo_put(key, r.clone());
    Ok(r)
}

type AnzahlungRow = (
    Uuid,
    String,
    NaiveDate,
    String,
    Option<NaiveDate>,
    serde_json::Value,
    Option<Uuid>,
    Option<Uuid>,
    Option<String>,
);

/// The Offene Posten of the issued Anzahlungsrechnungen not reversed (crate::anzahlung): the gross
/// requested less what was received; a Schlussrechnung that names it settles the rest.
async fn anzahlungen(
    ctx: &mut Ctx,
    stichtag: NaiveDate,
    nur: Option<Uuid>,
    zahlungen: &[ZahlungRow],
    bezug: NaiveDate,
) -> Result<Vec<OffenerPosten>, Error> {
    let rows: Vec<AnzahlungRow> = sqlx::query_as(
        "select a.id, a.nummer, a.rechnungsdatum, coalesce(a.kunde->>'name', ''), a.leistungsdatum, a.positionen, a.beleg_id,
           s.buchung_id, s.nummer
         from rechnung a
         left join lateral (select s.buchung_id, s.nummer from rechnung s
           where s.art = 'schluss' and s.nummer is not null and a.id = any(s.anzahlungen)
             and not exists (select 1 from rechnung x where x.storno_von = s.id and x.nummer is not null) limit 1) s on true
         where a.art = 'anzahlung' and a.nummer is not null and ($1::uuid is null or a.id = $1)
           and not exists (select 1 from rechnung x where x.storno_von = a.id and x.nummer is not null)
         order by a.rechnungsdatum, a.nummer",
    )
    .bind(nur)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for (id, nummer, datum, kunde, leistung, positionen, beleg, schluss, schluss_nr) in rows {
        let abgerechnet = schluss_nr.map(|n| (schluss.unwrap_or_default(), n));
        let positionen: Vec<crate::rechnung::Position> = serde_json::from_value(positionen).map_err(crate::internal)?;
        let betrag = crate::rechnung::summen(&positionen).brutto;
        let zs: Vec<Zahlung> = zahlungen
            .iter()
            .filter(|z| z.1 == id && z.4 <= stichtag)
            .map(|z| Zahlung {
                zahlung_id: z.0,
                buchung_id: z.2,
                nummer: z.3,
                datum: z.4,
                betrag: z.5,
                weg: z.6.clone(),
                bankkonto_id: z.7,
                storniert: z.8,
                umsatz_ids: z.9.clone(),
            })
            .collect();
        let gezahlt: Betrag = zs.iter().filter(|z| !z.storniert).map(|z| z.betrag).sum();
        let rest = if abgerechnet.is_some() {
            Betrag::new(0, 2)
        } else {
            betrag - gezahlt
        };
        let tage = (bezug - datum).num_days();
        out.push(OffenerPosten {
            posten_id: id,
            art: Art::Anzahlung,
            buchung_id: id,
            nummer: 0,
            datum,
            text: format!("Anzahlungsrechnung {nummer} an {kunde}"),
            rechnungsnummer: Some(nummer),
            leistungsdatum: leistung,
            rechnung_erhalten: None,
            counts_with: None,
            section: false,
            span: crate::supply_date::Span::Day,
            faellig_am: None,
            beleg_ids: beleg.into_iter().collect(),
            betrag,
            gezahlt,
            rest,
            zustand: if abgerechnet.is_some() {
                "settled"
            } else if rest > Betrag::ZERO {
                "offen"
            } else {
                "ausgeglichen"
            }
            .into(),
            alter_tage: tage,
            altersklasse: altersklasse(tage).into(),
            zahlungen: zs,
            ausfall: None,
            vorsteuer_berichtigt: None,
            buchung: None,
            aussteller: Some(kunde),
            vorgang: None,
            abgerechnet_mit: abgerechnet,
        });
    }
    Ok(out)
}

pub(crate) async fn einer(ctx: &mut Ctx, id: Uuid) -> Result<OffenerPosten, Error> {
    alle(ctx, NaiveDate::MAX, Some(id))
        .await?
        .pop()
        .ok_or_else(|| not_found("Offener Posten", "Diesen Offenen Posten"))
}

/// An incoming invoice that is here while its supply or section ends after a Voranmeldungszeitraum,
/// with no payment recorded in or before it.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct UnpaidSection {
    pub open_item_id: Uuid,
    pub text: String,
    pub invoice_number: Option<String>,
    /// The invoice date.
    pub date: NaiveDate,
    /// The last day of the supply or section.
    pub supply_to: Option<NaiveDate>,
    pub remainder: Betrag,
}

/// Their list at the end of a Voranmeldungszeitraum: a payment in it would move the tax of the paid
/// part into it (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Abschnitt, Zahlung und
/// offener Posten"; § 13b Abs. 4 Satz 2, § 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG).
pub async fn unpaid_sections(ctx: &mut Ctx, bis: NaiveDate) -> Result<Vec<UnpaidSection>, Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "select distinct b.id from buchung b join buchungszeile l on l.buchung_id = b.id
         where b.datum <= $1 and l.meldedatum > $1 and b.storno_von is null
           and not exists (select 1 from buchung s where s.storno_von = b.id)",
    )
    .bind(bis)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for id in ids {
        out.extend(
            alle(ctx, bis, Some(id))
                .await?
                .into_iter()
                .filter(|p| p.art == Art::Verbindlichkeit && p.rest > Betrag::ZERO)
                .filter(|p| p.leistungsdatum.is_some_and(|l| l > bis))
                .map(|p| UnpaidSection {
                    open_item_id: p.posten_id,
                    text: p.text,
                    invoice_number: p.rechnungsnummer,
                    date: p.datum,
                    supply_to: p.leistungsdatum,
                    remainder: p.rest,
                }),
        );
    }
    out.sort_by_key(|x| (x.date, x.open_item_id));
    Ok(out)
}

/// The role of the Konto of "privat ausgelegt", as the capture of Books 1 books it: the Gesellschafter
/// of a Kapitalgesellschaft is owed the refund, the Einzelunternehmer makes a Privateinlage (kb
/// buchfuehrung/zahlungsstand-eines-belegs.md). eG and eingetragener Verein: refused, no rule here.
pub(crate) async fn privat_rolle(ctx: &mut Ctx) -> Result<&'static str, Error> {
    match decuma_mandant::mandant::rechtsform(ctx).await? {
        Some(rf) if rf.kapitalgesellschaft() => Ok("gesellschafter"),
        Some(rf) if !rf.personengesellschaft() => Err(decuma_mandant::mandant::nicht_fuer(
            rf,
            "booking an amount paid privately",
            "Das Buchen eines privat ausgelegten Betrags",
        )),
        _ => Ok("privateinlage"),
    }
}

/// The share of `betrag` (a line of the Rechnung) that is due once `bezahlt` of `brutto` is paid,
/// to the cent half away from zero; the payment that settles the Posten takes the rest
/// (kb banking/zahlungsabgleich-und-offene-posten.md; no official rounding rule [nicht verifiziert]).
pub(crate) fn faellig(betrag: Betrag, bezahlt: Betrag, brutto: Betrag) -> Betrag {
    if bezahlt == brutto {
        betrag
    } else if bezahlt > brutto && brutto > Betrag::ZERO {
        // An overpayment is Entgelt too (Abschnitt 10.1 Abs. 3 Satz 6 UStAE): the line in full
        // and the excess pro rata.
        betrag + faellig(betrag, bezahlt - brutto, brutto)
    } else {
        (betrag * bezahlt / brutto).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
    }
}

/// The due Bemessungsgrundlage of a line with tax `steuer`: the paid part of the line's gross
/// minus the rounded tax share, so that the two add up to the paid part (app contract; kb example
/// 1,000.00 = 840.34 + 159.66).
pub(crate) fn faellig_basis(basis: Betrag, steuer: Betrag, bezahlt: Betrag, brutto: Betrag) -> Betrag {
    faellig(basis + steuer, bezahlt, brutto) - faellig(steuer, bezahlt, brutto)
}

/// What a payment Buchung pays: a Posten and the amount (negative returns a payment).
pub(crate) struct Teil<'a> {
    pub posten: &'a OffenerPosten,
    pub betrag: Betrag,
}

pub(crate) struct Gezahlt {
    pub buchung_id: Uuid,
    pub nummer: i64,
}

type OpZeile = (
    String,
    String,
    Betrag,
    String,
    Option<NaiveDate>,
    String,
    Option<NaiveDate>,
);

/// [`crate::supply_date::month_payment`] of a payment of `p` on a line of `regel` whose deciding day is
/// `meldedatum`. The deduction is full when the lines of the key deduct what they owe, and the Mandant is
/// no Kleinunternehmer on the day of the payment.
async fn month_payment(
    ctx: &mut Ctx,
    p: &OffenerPosten,
    regel: &regeln::SchluesselRegel,
    rows: &[OpZeile],
    meldedatum: NaiveDate,
    datum: NaiveDate,
) -> Result<crate::supply_date::MonthPayment, Error> {
    let sum = |rolle: &str| -> Betrag {
        rows.iter()
            .filter(|x| x.3 == regel.schluessel && x.5 == rolle)
            .map(|x| x.2)
            .sum()
    };
    let same = crate::zahlungsdienstleister::same_period(ctx, datum, meldedatum).await?;
    let full = sum("vorsteuer") == sum("steuer") && !regeln::status(ctx, datum).await?.kleinunternehmer;
    Ok(crate::supply_date::month_payment(
        regel,
        p.span,
        p.leistungsdatum,
        datum,
        meldedatum,
        same,
        full,
    ))
}

async fn keyed_rows(ctx: &mut Ctx, buchung: Uuid) -> Result<Vec<OpZeile>, Error> {
    Ok(sqlx::query_as(
        "select konto, seite, betrag, steuerschluessel, steuerschluessel_ab, rolle, coalesce(meldedatum, leistung_meldedatum)
         from buchungszeile
         where buchung_id = $1 and steuerschluessel is not null and rolle in ('basis', 'steuer', 'vorsteuer') and not bei_zahlung
         order by pos",
    )
    .bind(buchung)
    .fetch_all(ctx.db())
    .await?)
}

/// The days of payments of the Beleg whose period is an assumption, because it prints only the month of
/// the supply (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, Nummer 3a; ustva-rc-monat-001).
pub(crate) async fn assumed_periods(ctx: &mut Ctx, buchungen: &[Uuid]) -> Result<Vec<NaiveDate>, Error> {
    let mut out = vec![];
    for b in buchungen {
        for p in alle(ctx, NaiveDate::MAX, Some(*b)).await? {
            if p.span != crate::supply_date::Span::Month {
                continue;
            }
            let rows = keyed_rows(ctx, *b).await?;
            for z in p.zahlungen.iter().filter(|z| !z.storniert && z.betrag > Betrag::ZERO) {
                for (_, _, _, key, ab, rolle, md) in &rows {
                    let (Some(ab), Some(md), "basis") = (ab, md, rolle.as_str()) else {
                        continue;
                    };
                    let (_, keys) = regeln::schluessel(ctx, *ab).await?;
                    if let Some(r) = keys.iter().find(|r| &r.schluessel == key)
                        && month_payment(ctx, &p, r, &rows, *md, z.datum).await?
                            == crate::supply_date::MonthPayment::Assumed
                    {
                        out.push(z.datum);
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// The lines a payment of a Forderung makes due under Istversteuerung: per line of the Rechnung
/// whose tax the Unternehmer owes and whose Soll deciding day lies under Ist, the share as a pair
/// on the same Konto (the key on one side), dated the payment day.
async fn ist_anteile(ctx: &mut Ctx, p: &OffenerPosten, betrag: Betrag, datum: NaiveDate) -> Result<Vec<Line>, Error> {
    // A tax line on „Umsatzsteuer nicht fällig“ keeps its Soll deciding day in leistung_meldedatum.
    let rows = keyed_rows(ctx, p.buchung_id).await?;
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, datum, false).await?;
    let faellig = journal::nicht_faellig(&plan);
    // A Rechnung posted before the Konten „nicht fällig“ whose open tax was moved there
    // (umsatzsteuer.reclassify_not_due): its tax line is read as standing there.
    let umgebucht = crate::nicht_faellig::umgebucht(ctx, p.posten_id).await?;
    let ku_status = crate::ku_advance::Status::load(ctx).await?;
    let mut zeilen = Vec::with_capacity(rows.len());
    let mut assumed = false;
    for (mut konto, seite, b, key, ab, rolle, md) in rows.clone() {
        if umgebucht
            && rolle == "steuer"
            && let Some((nf, _)) = faellig.iter().find(|(_, u)| **u == konto)
        {
            konto = nf.clone();
        }
        // Own tax of the key's version: in full under Ist on the Soll deciding day, else the excess.
        let mut zaehlt = Zaehlt::Nein;
        if let (Some(ab), Some(md)) = (ab, md) {
            let (_, regeln_ab) = regeln::schluessel(ctx, ab).await?;
            if let Some(r) = regeln_ab.iter().find(|r| r.schluessel == key) {
                vor_leistung_pruefen(r, Some(md), datum, betrag)?;
                if rolle == "basis" && betrag > Betrag::ZERO && p.span == crate::supply_date::Span::Month {
                    use crate::supply_date::MonthPayment;
                    match month_payment(ctx, p, r, &rows, md, datum).await? {
                        MonthPayment::Same => {}
                        MonthPayment::Assumed => assumed = true,
                        MonthPayment::Ask => {
                            return Err(crate::supply_date::month_payment_error(
                                datum,
                                p.leistungsdatum.unwrap_or(datum),
                            ));
                        }
                    }
                }
                if rolle == "basis" {
                    let vorher = p
                        .zahlungen
                        .iter()
                        .filter(|z| !z.storniert)
                        .map(|z| z.betrag)
                        .sum::<Betrag>();
                    let (ist_r, ist_z) = (
                        regeln::status(ctx, md).await?.ist,
                        regeln::status(ctx, datum).await?.ist,
                    );
                    zahlung_pruefen(r, ist_r, ist_z, vorher, betrag, p.betrag)?;
                }
            }
            if let Some(r) = regeln_ab.iter().find(|r| r.schluessel == key) {
                let ist = regeln::status(ctx, md).await?.ist;
                let ku = regeln::status(ctx, datum).await?.kleinunternehmer;
                // Vorsteuer of an invoice paid before the supply: deductible once invoice and
                // payment exist (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG; Abschnitt 15.3 Abs. 1 Satz 2
                // UStAE; catalog op-anzahlung-007, ustva-vst-007).
                let besitz = if r.vorsteuer_aus_rechnung() {
                    rechnungsbesitz(ctx, p).await?
                } else {
                    p.rechnung_erhalten
                };
                let advance = crate::ku_advance::of_line(ctx, &ku_status, p, md, datum, betrag, true).await?;
                zaehlt = self::zaehlt(
                    r,
                    Some(md),
                    p.counts_with.or(p.leistungsdatum),
                    p.section,
                    besitz,
                    datum,
                    ist,
                    ku,
                    advance.as_ref().map(|a| &a.1),
                    betrag,
                );
            }
        }
        let zeile = Line {
            konto,
            seite: if seite == "haben" { Seite::Haben } else { Seite::Soll },
            betrag: b,
            steuerschluessel: Some(key),
            steuerschluessel_ab: ab,
            rolle: Some(match rolle.as_str() {
                "basis" => Rolle::Basis,
                "vorsteuer" => Rolle::Vorsteuer,
                _ => Rolle::Steuer,
            }),
            meldedatum: md,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        };
        zeilen.push((zeile, zaehlt));
    }
    if assumed {
        let (en, de) = crate::supply_date::assumed_period_text(datum);
        ctx.warn("supply_period_assumed", &en, &de);
    }
    // A credit note reduced by an objection (kb skonto-anzahlung-forderungsausfall.md, Nummer 5,
    // Punkt 5c): the reduction is no payment, every payment is taxed out of the new total.
    let reduced = crate::gutschrift::reduced_item(ctx, p.posten_id)
        .await?
        .filter(|r| r.1 > Betrag::ZERO);
    let vorher = p
        .zahlungen
        .iter()
        .filter(|z| !z.storniert && reduced.as_ref().is_none_or(|r| r.0 != z.buchung_id))
        .map(|z| z.betrag)
        .sum::<Betrag>();
    let mut brutto = p.betrag;
    if let Some((_, after, tax)) = reduced {
        brutto = after;
        let mut rest = [(Rolle::Basis, after - tax), (Rolle::Steuer, tax)].into_iter();
        let mut next = rest.next();
        zeilen.retain_mut(|(z, _)| match next {
            Some((r, b)) if z.rolle == Some(r) && z.steuerschluessel.as_deref() != Some("UST_14C") => {
                z.betrag = b;
                next = rest.next();
                true
            }
            _ => false,
        });
    }
    let mut lines = ist_anteile_aus(&zeilen, vorher, betrag, brutto, datum, &faellig)?;
    if p.art == Art::Forderung
        && lines.iter().any(|z| z.bei_zahlung)
        && let Some(u) = crate::waehrung::der_buchung(ctx, p.buchung_id).await?
    {
        let diff = at_payment_month(ctx, &mut lines, &u, datum).await?;
        if !diff.is_zero() {
            lines.push(Line {
                konto: plan.konto_der_regel(if diff > Betrag::ZERO { "4847" } else { "6881" })?,
                seite: if diff > Betrag::ZERO { Seite::Haben } else { Seite::Soll },
                betrag: diff.abs(),
                steuerschluessel: None,
                steuerschluessel_ab: None,
                rolle: None,
                meldedatum: None,
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: None,
            });
        }
    }
    Ok(lines)
}

/// The factor from the booked euro to the euro of the month of receipt: foreign sum over booked euro
/// sum over the rate of that month.
#[derive(Clone, Copy, Debug)]
pub struct AtPayment {
    pub net: Betrag,
    pub tax: Betrag,
}

impl AtPayment {
    pub fn new(foreign: (Betrag, Betrag), booked: (Betrag, Betrag), rate: Betrag) -> Self {
        let f = |x: Betrag, y: Betrag| if y.is_zero() { Betrag::ZERO } else { x / y / rate };
        AtPayment {
            net: f(foreign.0, booked.0),
            tax: f(foreign.1, booked.1),
        }
    }
}

/// Own revenue in a foreign currency under Istversteuerung: what is due with the payment is converted
/// at the rate of its month (§ 16 Abs. 6 Satz 2 UStG; kb umsatzsteuer/waehrungsumrechnung.md, "Nach
/// Gewinnermittlung und Besteuerung"; catalog op-waehrung-022). The tax noted is released as noted;
/// the difference (positive: a gain) is neither Entgelt nor tax.
pub fn convert_at_payment(lines: &mut [Line], f: AtPayment) -> Betrag {
    let mut diff = Betrag::ZERO;
    // Each due line follows the line that takes it off its Konto (ist_anteile_aus).
    for i in 1..lines.len() {
        if !lines[i].bei_zahlung {
            continue;
        }
        let basis = lines[i].rolle == Some(Rolle::Basis);
        let neu = (lines[i].betrag * if basis { f.net } else { f.tax }).round_dp(2);
        if basis {
            lines[i - 1].betrag = neu;
        } else {
            let d = lines[i].betrag - neu;
            diff += if lines[i].seite == Seite::Haben { d } else { -d };
        }
        lines[i].betrag = neu;
    }
    diff
}

/// Applies [`convert_at_payment`] with the recorded conversion of the invoice.
async fn at_payment_month(
    ctx: &mut Ctx,
    lines: &mut [Line],
    umrechnung: &serde_json::Value,
    datum: NaiveDate,
) -> Result<Betrag, Error> {
    let w = umrechnung["currency"].as_str().unwrap_or_default();
    let monat = NaiveDate::from_ymd_opt(datum.year(), datum.month(), 1).expect("date");
    let Some(k) = crate::waehrung::finden(ctx, w, monat).await? else {
        return Err(validation(
            format!("no rate for {w} in the month of the payment; under Istversteuerung it decides the tax"),
            format!("Für {w} fehlt der Kurs des Zahlungsmonats; bei Istversteuerung bestimmt er die Steuer."),
        )
        .next("Enter the published rate (exchange_rate.record), then record the payment again.")
        .next_de("Trag den veröffentlichten Kurs ein und erfasse die Zahlung dann erneut."));
    };
    let sum = |k: &str| -> Betrag {
        umrechnung["betraege"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r[k].as_str()?.parse::<Betrag>().ok())
            .sum()
    };
    let gross = |net: Betrag, tax: Betrag, brutto: Betrag| {
        if tax.is_zero() && net.is_zero() {
            (brutto, tax)
        } else {
            (net, tax)
        }
    };
    // Captured gross: the tax is not stated apart, both parts share one factor.
    let (mut foreign, mut booked) = (
        gross(sum("netto"), sum("steuer"), sum("brutto")),
        gross(sum("netto_euro"), sum("steuer_euro"), sum("brutto_euro")),
    );
    if foreign.1.is_zero() || booked.1.is_zero() {
        (foreign.1, booked.1) = (foreign.0, booked.0);
    }
    Ok(convert_at_payment(lines, AtPayment::new(foreign, booked, k.kurs)))
}

/// A payment of a Forderung before the performance of a line whose key leaves open whether the
/// payment decides the period (`anzahlung_offen`, Kennzahl 60: kb steuerschluessel-und-kennzahlen.md,
/// Meldezeitraum je Kennzahl) is refused: it could move the turnover to another period (ADR 0039).
pub fn vor_leistung_pruefen(
    regel: &regeln::SchluesselRegel,
    leistung: Option<NaiveDate>,
    datum: NaiveDate,
    betrag: Betrag,
) -> Result<(), Error> {
    if regel.anzahlung_offen && betrag > Betrag::ZERO && leistung.is_some_and(|l| datum < l) {
        let k = &regel.schluessel;
        return Err(validation(
            format!("this payment arrives before the performance of a turnover with {k}; Decuma does not determine whether it moves the turnover into the period of the payment, so it is not booked"),
            format!("Diese Zahlung geht vor der Leistung eines Umsatzes mit {k} ein; ob sie den Umsatz in den Zeitraum der Zahlung zieht, bestimmt Decuma nicht, deshalb wird sie nicht gebucht."),
        )
        .next("File the Voranmeldungen of these periods by hand in Mein ELSTER and record them here as filed elsewhere; the Bankumsatz stays open.")
        .next_de("Gib die Voranmeldungen dieser Zeiträume von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben; der Bankumsatz bleibt offen."));
    }
    Ok(())
}

/// Payments the sources leave without a period (ADR 0039 gate, audit 2026-11-24), per keyed base
/// line of the Rechnung: under Ist a returned payment on a line counted by § 18b UStG
/// (`zeitraum_auch_bei_ist`: FREI_IGL, NSTB_EU_B2B) would be a change of the base reported in the
/// period it happens (§ 18b Satz 4 with § 17 UStG), which has no event here; an overpayment received
/// under Ist of own turnover whose deciding day lies under Soll is settled for neither (kb
/// soll-und-istversteuerung.md). `ist_rechnung`, `ist_zahlung`: Istversteuerung on the line's
/// deciding day and on the payment day.
pub fn zahlung_pruefen(
    regel: &regeln::SchluesselRegel,
    ist_rechnung: bool,
    ist_zahlung: bool,
    vorher: Betrag,
    betrag: Betrag,
    brutto: Betrag,
) -> Result<(), Error> {
    let von_hand = |e: Error| {
        e.next("File the Voranmeldung of this period by hand in Mein ELSTER and record it here as filed elsewhere; the payment is not booked.")
            .next_de("Gib die Voranmeldung dieses Zeitraums von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben; die Zahlung wird nicht gebucht.")
    };
    let k = &regel.schluessel;
    if ist_zahlung && regel.zeitraum_auch_bei_ist && betrag < Betrag::ZERO {
        return Err(von_hand(validation(
            format!(
                "a returned payment on a turnover with {k} changes its base in the period of the return (§ 18b Satz 4 with § 17 UStG); Decuma does not book this change under Istversteuerung"
            ),
            format!(
                "Eine zurückgezahlte Zahlung auf einen Umsatz mit {k} ändert dessen Bemessungsgrundlage im Zeitraum der Rückzahlung (§ 18b Satz 4 mit § 17 UStG); diese Änderung bucht Decuma bei Istversteuerung nicht."
            ),
        )));
    }
    if ist_zahlung && !ist_rechnung && regel.eigene_steuer() && vorher + betrag > brutto {
        return Err(von_hand(validation(
            "this payment exceeds the Rechnung, which was taxed under Sollversteuerung; it is received under Istversteuerung, and in which period and how the excess is declared after that change Decuma does not determine",
            "Diese Zahlung übersteigt die Rechnung, die nach vereinbarten Entgelten versteuert wurde; sie geht unter Istversteuerung ein, und wann und wie der Mehrbetrag nach diesem Wechsel anzumelden ist, bestimmt Decuma nicht.",
        )));
    }
    Ok(())
}

/// Whether an overpayment of a Rechnung with a line of this key blocks the Meldung of its period:
/// the excess of own tax is computed ([`Zaehlt`]); for a key without own tax that has a Kennzahl
/// (41, 21, 43, 48, 45, 60) the kb names no period of the excess (steuerschluessel-und-kennzahlen.md,
/// Meldezeitraum je Kennzahl), so it is gated (ADR 0039).
pub fn ueberzahlung_sperrt(regel: &regeln::SchluesselRegel) -> bool {
    !regel.eigene_steuer() && regel.richtung == "ausgang" && regel.meldezeitraum != "keine"
}

/// [`ueberzahlung_sperrt`] for any keyed line of the Rechnung of `p`.
pub(crate) async fn ueberzahlung_sperrt_posten(ctx: &mut Ctx, p: &OffenerPosten) -> Result<bool, Error> {
    let rows: Vec<(String, Option<NaiveDate>)> = sqlx::query_as(
        "select steuerschluessel, steuerschluessel_ab from buchungszeile
         where buchung_id = $1 and steuerschluessel is not null and rolle = 'basis' and not bei_zahlung",
    )
    .bind(p.buchung_id)
    .fetch_all(ctx.db())
    .await?;
    for (key, ab) in rows {
        let (_, regeln_ab) = regeln::schluessel(ctx, ab.unwrap_or(p.datum)).await?;
        if regeln_ab.iter().any(|r| r.schluessel == key && ueberzahlung_sperrt(r)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the Rechnung of `p` was booked with tax the recipient owes on the net amount while the
/// issuer showed German tax (a Beleg read with tax_shown_without_basis): a payment above it may
/// contain the tax shown, which is no Vorsteuer, no expense and no change of the base until it is
/// clear whether it is refunded (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rückfragen
/// bei einer Rechnung aus dem Ausland", later payment with the tax amount; catalog
/// ustva-rc-falscher-ausweis-003).
pub(crate) async fn tax_shown_overpaid(ctx: &mut Ctx, p: &OffenerPosten) -> Result<bool, Error> {
    let rc: bool = sqlx::query_scalar(
        "select exists(select 1 from buchungszeile where buchung_id = $1 and rolle = 'basis'
           and (steuerschluessel like 'RC_%' or steuerschluessel like 'IGE_%'))",
    )
    .bind(p.buchung_id)
    .fetch_one(ctx.db())
    .await?;
    if !rc {
        return Ok(false);
    }
    for b in p.beleg_ids.clone() {
        if crate::reading::stored_flags(ctx, b)
            .await?
            .contains(&crate::reading::FlagCode::TaxShownWithoutBasis)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How a line of the Rechnung becomes due at a payment.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zaehlt {
    /// No own tax: the payment changes nothing in the Meldung.
    Nein,
    /// Istversteuerung: the paid share, in the period of the payment.
    Ist,
    /// Sollversteuerung: only what is paid beyond the gross. An overpayment is Entgelt of the
    /// period in which it is paid and its repayment reduces in the period of the repayment
    /// (Abschnitt 10.1 Abs. 3 Satz 6, 17.1 Abs. 2 Satz 3 and 4 UStAE; kb
    /// soll-und-istversteuerung.md, Überzahlung und Rückzahlung).
    Mehrbetrag,
    /// Paid before the performance (Anzahlung, Books 4): the paid share of the line is due in the
    /// period of the payment and taken off again on the line's own deciding day (§ 13 Abs. 1 Nr. 1
    /// Buchst. a Satz 4, § 13b Abs. 4 Satz 2 UStG; kb buchfuehrung/skonto-anzahlung-forderungsausfall.md,
    /// Beispiel 3). Not under Ist, where the payment decides anyway.
    Anzahlung,
    /// An advance received as a Kleinunternehmer in an earlier calendar year than the supply under regular taxation:
    /// its tax is due as Nachsteuer (Kennzahl 65) on the line's own day, in place of the paid share of the line
    /// (kb kleinunternehmer-19-ustg.md, "Anzahlung vor dem Übergang zur Regelbesteuerung").
    Nachsteuer,
    /// Vorsteuer of an invoice paid before its deciding day: like [`Zaehlt::Anzahlung`], due on the
    /// day both invoice and payment exist.
    VorsteuerAm(NaiveDate),
}

/// The day the invoice of a Verbindlichkeit was in the Mandant's possession: as stated, as
/// confirmed (invoice_receipt.confirm), else its date (the capture accepted it only when date
/// and Eingang fall in one month, so the month is right).
async fn rechnungsbesitz(ctx: &mut Ctx, p: &OffenerPosten) -> Result<Option<NaiveDate>, Error> {
    let felder: Option<serde_json::Value> = sqlx::query_scalar(
        "select d.felder from buchung_beleg bb join belegdaten d on d.beleg_id = bb.beleg_id where bb.buchung_id = $1
         order by bb.hinzugefuegt_am, d.erfasst_am desc, d.nr desc limit 1",
    )
    .bind(p.buchung_id)
    .fetch_optional(ctx.db())
    .await?
    .flatten();
    let f = felder.unwrap_or_default();
    let tag = |k: &str| f[k]["wert"].as_str().and_then(|d| d.parse::<NaiveDate>().ok());
    if let Some(t) = tag("rechnung_erhalten_am") {
        return Ok(Some(t));
    }
    if let Some(b) = p.beleg_ids.first()
        && let Some(t) = crate::rechnungsbesitz::bestaetigt(ctx, *b).await?
    {
        return Ok(Some(t));
    }
    Ok(tag("belegdatum"))
}

/// How a keyed line of a Rechnung counts for a payment on `datum`: [`Zaehlt::Anzahlung`] when the
/// key moves the tax to an earlier payment (`anzahlung_bei_zahlung`, own tax under Soll or tax the
/// recipient owes) and the payment comes before the performance (`leistung`, else the line's
/// deciding day): a payment after the performance never moves the period forward (§ 13 Abs. 1
/// Nr. 1 Buchst. a Satz 4, § 13b Abs. 4 Satz 2 UStG); else the Ist/Soll rule.
/// A payment received while a Kleinunternehmer (`ku_am_zahltag`) is no Anzahlung of own tax; `ku`: the verdict on it
/// as an advance for a turnover taxed after the change (crate::ku_advance).
/// Vorsteuer from a Rechnung paid before the performance (a ticket bought in advance): deductible in
/// the period in which Rechnung and payment are first both given (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 3
/// UStG; kb buchfuehrung/belegfunktion-und-aufbewahrung.md, Regel Nummer 6), so an Anzahlung when
/// the Rechnung was held (`erhalten`) by the payment day; unknown possession keeps the later day.
#[allow(clippy::too_many_arguments)]
pub fn zaehlt(
    regel: &regeln::SchluesselRegel,
    meldedatum: Option<NaiveDate>,
    leistung: Option<NaiveDate>,
    section: bool,
    erhalten: Option<NaiveDate>,
    datum: NaiveDate,
    ist_am_tag: bool,
    ku_am_zahltag: bool,
    ku: Option<&crate::ku_advance::Verdict>,
    betrag: Betrag,
) -> Zaehlt {
    if let Some(v) = ku.filter(|_| regel.eigene_steuer() && regel.anzahlung_bei_zahlung && betrag > Betrag::ZERO) {
        return crate::ku_advance::zaehlt(v, ist_am_tag);
    }
    let empfaenger = regel.steuer_schuldet.as_deref() == Some("empfaenger") && regel.richtung == "eingang";
    // A section ends with its last day: a payment on that day still comes before the supply (kb
    // reverse-charge-eingangsleistungen.md, "Abschnitt, Zahlung und offener Posten"; Art. 64 Abs. 1
    // of the Directive; catalog ustva-rc-ohne-beleg-001).
    // The deciding day of a line with own tax is the day it was performed, whatever the header says.
    let performed = if regel.eigene_steuer() {
        meldedatum.or(leistung)
    } else {
        leistung.or(meldedatum)
    };
    let vorher = performed.is_some_and(|m| datum < m || section && empfaenger && datum == m) && betrag > Betrag::ZERO;
    // § 13b Abs. 2 UStG: the paid part counts on the earlier day of payment and issue of the invoice
    // (kb reverse-charge-eingangsleistungen.md, "Abschnitt, Zahlung und offener Posten", 73/74 and
    // 84/85): a payment after the invoice's day moves nothing.
    let vorher = vorher
        && !(empfaenger
            && regel.meldezeitraum == "rechnung_spaetestens_folgemonat"
            && meldedatum.is_some_and(|m| m <= datum));
    // Vorsteuer of an invoice paid before its deciding day: due on the day invoice and payment
    // both exist (an Anzahlungsrechnung included, catalog ustva-vst-007, op-anzahlung-007).
    if regel.vorsteuer_aus_rechnung()
        && regel.anzahlung_bei_zahlung
        && betrag > Betrag::ZERO
        && let Some(t) = erhalten.map(|e| e.max(datum))
        && meldedatum.is_some_and(|m| t < m)
    {
        return if t == datum {
            Zaehlt::Anzahlung
        } else {
            Zaehlt::VorsteuerAm(t)
        };
    }
    if regel.anzahlung_bei_zahlung && vorher && (empfaenger || (regel.eigene_steuer() && !ist_am_tag && !ku_am_zahltag))
    {
        return Zaehlt::Anzahlung;
    }
    match (regel.eigene_steuer(), ist_am_tag) {
        (true, true) => Zaehlt::Ist,
        (true, false) => Zaehlt::Mehrbetrag,
        _ => Zaehlt::Nein,
    }
}

/// The pure part of [`ist_anteile`]: `zeilen` are the base and tax lines of the Rechnung in order,
/// each with how it counts; `vorher` was paid before, `betrag` is this payment of the gross
/// `brutto`; `nicht_faellig` maps each Konto „Umsatzsteuer nicht fällig“ to the Umsatzsteuer Konto the
/// due share goes to under Ist ([`journal::nicht_faellig`]).
pub fn ist_anteile_aus(
    zeilen: &[(Line, Zaehlt)],
    vorher: Betrag,
    betrag: Betrag,
    brutto: Betrag,
    datum: NaiveDate,
    nicht_faellig: &BTreeMap<String, String>,
) -> Result<Vec<Line>, Error> {
    let mut out = Vec::new();
    // The tax line that follows a Bemessungsgrundlage line of the same key belongs to it.
    let steuer_danach = |i: usize| {
        let (z, n) = (&zeilen[i].0, &zeilen.get(i + 1)?.0);
        (z.rolle == Some(Rolle::Basis) && n.rolle == Some(Rolle::Steuer) && n.steuerschluessel == z.steuerschluessel)
            .then_some(n.betrag)
    };
    for (i, (z, zaehlt)) in zeilen.iter().enumerate() {
        if *zaehlt == Zaehlt::Nein {
            continue;
        }
        let vorab = match zaehlt {
            Zaehlt::Anzahlung => Some(datum),
            Zaehlt::VorsteuerAm(t) => Some(*t),
            _ => None,
        };
        if let Some(tag) = vorab {
            let anteil = match steuer_danach(i) {
                Some(t) => {
                    faellig_basis(z.betrag, t, vorher + betrag, brutto) - faellig_basis(z.betrag, t, vorher, brutto)
                }
                None => faellig(z.betrag, vorher + betrag, brutto) - faellig(z.betrag, vorher, brutto),
            };
            if !anteil.is_zero() {
                // Due with the payment, taken off on the line's own day: a pair on the same Konto.
                out.push(Line {
                    betrag: anteil,
                    meldedatum: Some(tag),
                    bei_zahlung: false,
                    // The method on the day of the supply decides, not on the day of the payment
                    // (Abschnitt 13.6 Abs. 3 UStAE): an advance received while Istversteuerung applied.
                    leistung_meldedatum: z.meldedatum.filter(|_| *zaehlt == Zaehlt::Anzahlung),
                    ..z.clone()
                });
                out.push(Line {
                    seite: z.seite.gegen(),
                    betrag: anteil,
                    bei_zahlung: false,
                    leistung_meldedatum: None,
                    ..z.clone()
                });
            }
            continue;
        }
        if *zaehlt == Zaehlt::Nachsteuer {
            let anteil = match steuer_danach(i) {
                Some(t) => {
                    faellig_basis(z.betrag, t, vorher + betrag, brutto) - faellig_basis(z.betrag, t, vorher, brutto)
                }
                None => faellig(z.betrag, vorher + betrag, brutto) - faellig(z.betrag, vorher, brutto),
            };
            if anteil.is_zero() {
                continue;
            }
            // The paid share leaves the line on its own day; its tax is due there as Nachsteuer, its base stays as
            // turnover without a key. One shape under Soll and Ist: under Ist the line itself never counts.
            out.push(Line {
                seite: z.seite.gegen(),
                betrag: anteil,
                bei_zahlung: false,
                leistung_meldedatum: None,
                ..z.clone()
            });
            let tax = z.rolle == Some(Rolle::Steuer);
            out.push(Line {
                konto: nicht_faellig.get(&z.konto).filter(|_| tax).unwrap_or(&z.konto).clone(),
                betrag: anteil,
                steuerschluessel: z.steuerschluessel.clone().filter(|_| tax),
                steuerschluessel_ab: z.steuerschluessel_ab.filter(|_| tax),
                rolle: tax.then_some(Rolle::Nachsteuer),
                meldedatum: z.meldedatum.filter(|_| tax),
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: None,
                ..z.clone()
            });
            continue;
        }
        let bezahlt = |x: Betrag| match zaehlt {
            Zaehlt::Mehrbetrag => (x - brutto).max(Betrag::ZERO),
            _ => x,
        };
        let (von, bis) = (bezahlt(vorher), bezahlt(vorher + betrag));
        let anteil = match steuer_danach(i) {
            Some(t) => faellig_basis(z.betrag, t, bis, brutto) - faellig_basis(z.betrag, t, von, brutto),
            None => faellig(z.betrag, bis, brutto) - faellig(z.betrag, von, brutto),
        };
        if anteil.is_zero() {
            continue;
        }
        // A returned payment reduces the base in the period of the return (§ 17 Abs. 1 Satz 8
        // UStG, Abschnitt 17.1 Abs. 2 Satz 3 UStAE): the same lines on the other side.
        let (gegen, eigen) = if anteil > Betrag::ZERO {
            (z.seite.gegen(), z.seite)
        } else {
            (z.seite, z.seite.gegen())
        };
        out.push(Line {
            konto: z.konto.clone(),
            seite: gegen,
            betrag: anteil.abs(),
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        });
        // Under Soll the excess is a line of its own period, not one posted at payment.
        let ist = *zaehlt == Zaehlt::Ist;
        // Under Ist the tax moves from „Umsatzsteuer nicht fällig“ to the Umsatzsteuer Konto of its
        // rate (kb jahresabschluss/abschlussbuchungen.md, Abschnitt 8, Istversteuerung Nummer 2).
        let konto = nicht_faellig.get(&z.konto).filter(|_| ist).unwrap_or(&z.konto).clone();
        out.push(Line {
            konto,
            seite: eigen,
            betrag: anteil.abs(),
            meldedatum: Some(datum),
            bei_zahlung: ist,
            leistung_meldedatum: z.meldedatum.filter(|_| ist),
            kostenstelle_id: None,
            ..z.clone()
        });
    }
    Ok(out)
}

/// Posts the payment Buchung of one or several Posten: the money Konto against Forderungen or
/// Verbindlichkeiten, one line per Posten, plus `extra` (a Bankgebühr) and under Ist the due
/// shares; it cites the Belege of what it pays and `belege`. Records a `zahlung` per Posten.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn buchen(
    ctx: &mut Ctx,
    teile: &[Teil<'_>],
    datum: NaiveDate,
    weg: Weg,
    konto: &str,
    bankkonto: Option<Uuid>,
    extra: Vec<Line>,
    belege: Vec<Uuid>,
    text: String,
) -> Result<Gezahlt, Error> {
    let betrieb = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, betrieb, datum, true).await?;
    let mut zeilen = Vec::new();
    let mut alle_belege = belege;
    let mut ist = Vec::new();
    for t in teile {
        let p = t.posten;
        if p.art == Art::Anzahlung {
            if t.betrag <= Betrag::ZERO {
                return Err(validation(
                    "a payment on an Anzahlungsrechnung is not returned here; reverse its Buchung (buchung.storno)",
                    "Eine Zahlung auf eine Anzahlungsrechnung wird hier nicht zurückgezahlt; storniere ihre Buchung.",
                ));
            }
            let r = crate::rechnung::roh(ctx, p.posten_id).await?;
            zeilen.extend(crate::anzahlung::zahlungszeilen(ctx, &r.positionen, p.gezahlt, t.betrag, datum).await?);
            for b in &p.beleg_ids {
                if !alle_belege.contains(b) {
                    alle_belege.push(*b);
                }
            }
            continue;
        }
        let seite = match (p.art, t.betrag > Betrag::ZERO) {
            (Art::Forderung, true) | (Art::Verbindlichkeit, false) => Seite::Haben,
            _ => Seite::Soll,
        };
        zeilen.push(Line {
            konto: plan.konto_der_rolle(p.art.rolle())?,
            seite,
            betrag: t.betrag.abs(),
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        });
        for b in &p.beleg_ids {
            if !alle_belege.contains(b) {
                alle_belege.push(*b);
            }
        }
        if p.art == Art::Verbindlichkeit {
            ist.extend(ist_anteile(ctx, p, t.betrag, datum).await?);
            // Paid after the debtor's correction: the Vorsteuer of the share paid again (§ 17
            // Abs. 2 Nr. 1 Satz 2 UStG; Abschnitt 17.1 Abs. 5 Satz 14 UStAE), on the payment day.
            if p.vorsteuer_berichtigt.is_some() && t.betrag > Betrag::ZERO {
                ist.extend(crate::ausfall::vorsteuer_zeilen(ctx, p, t.betrag, datum, Seite::Soll).await?);
            }
        }
        if p.art == Art::Forderung {
            ist.extend(ist_anteile(ctx, p, t.betrag, datum).await?);
            // After the limit was exceeded, an Entgelt received later for a turnover performed
            // before is taxed too (Abschnitt 19.7 Abs. 1 UStAE, kb kleinunternehmer-19-ustg.md).
            let ku_status = crate::ku_advance::Status::load(ctx).await?;
            if t.betrag > Betrag::ZERO
                && !regeln::status(ctx, datum).await?.kleinunternehmer
                && ku_status
                    .change_after(p.leistungsdatum.unwrap_or(p.datum))
                    .is_none_or(|(_, by_limit)| by_limit)
            {
                let ku: bool = sqlx::query_scalar(
                    "select exists(select 1 from buchungszeile where buchung_id = $1 and steuerschluessel = $2)",
                )
                .bind(p.buchung_id)
                .bind(journal::KLEINUNTERNEHMER)
                .fetch_one(ctx.db())
                .await?;
                if ku {
                    ctx.warn(
                        "kleinunternehmer_nachversteuerung",
                        &format!("Offener Posten {} was booked with KLEINUNTERNEHMER, but on {datum} regular taxation applies: an Entgelt received after the change is taxable (Abschnitt 19.7 Abs. 1 UStAE). The Buchung needs a Korrektur with the taxed key; that depends on your case and Decuma does not decide it; book the Korrektur by hand (buchung.post).", p.nummer),
                        &format!("Der Offene Posten {} wurde mit KLEINUNTERNEHMER gebucht, am {} gilt aber die Regelbesteuerung: ein nach dem Wechsel vereinnahmtes Entgelt ist steuerpflichtig (Abschnitt 19.7 Abs. 1 UStAE). Die Buchung braucht eine Korrektur mit dem steuerpflichtigen Schlüssel; das hängt von deinem Fall ab und Decuma entscheidet das nicht; buche die Korrektur von Hand.", p.nummer, DE.tag(datum)),
                    );
                }
            }
            if t.betrag > Betrag::ZERO
                && p.leistungsdatum.is_some_and(|l| datum < l)
                && !regeln::status(ctx, datum).await?.kleinunternehmer
            {
                ctx.warn(
                    "payment_before_supply",
                    "Received before the performance: the tax of the share received arises with the receipt (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG) and is booked in the period of this payment as an Anzahlung.",
                    "Vor der Leistung vereinnahmt: die Steuer auf den vereinnahmten Teil entsteht mit der Vereinnahmung (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG) und wird als Anzahlung im Zeitraum dieser Zahlung gebucht.",
                );
            }
        }
    }
    zeilen.extend(extra);
    let s = journal::saldo(&zeilen);
    if !s.is_zero() {
        zeilen.push(Line {
            konto: konto.into(),
            seite: if s > Betrag::ZERO { Seite::Haben } else { Seite::Soll },
            betrag: s.abs(),
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        });
    }
    zeilen.extend(ist);
    let (buchung_id, nummer) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb,
            datum,
            text,
            zeilen,
            belege: alle_belege,
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    for t in teile {
        zahlung_eintragen(
            ctx,
            buchung_id,
            t.posten.posten_id,
            t.posten.art,
            t.betrag,
            datum,
            weg,
            konto,
            bankkonto,
        )
        .await?;
    }
    if teile
        .iter()
        .any(|t| t.posten.art == Art::Forderung && t.betrag > Betrag::ZERO)
    {
        crate::kleinunternehmer::nach_zahlung(ctx, buchung_id, datum).await?;
    }
    Ok(Gezahlt { buchung_id, nummer })
}

/// A correction is paid by what paid the Buchung it replaces (`alt`): each standing payment of it is reversed on its
/// own day and posted again, same lines, Belege and bank link, paying `neu` instead. A payment with tax lines (Ist,
/// Skonto) carries the shares of the old Buchung; it is recorded again by hand, with a warning.
pub(crate) async fn nach_korrektur(ctx: &mut Ctx, alt: Uuid, neu: Uuid) -> Result<(), Error> {
    let Some(p) = alle(ctx, NaiveDate::MAX, Some(neu)).await?.pop() else {
        return Ok(());
    };
    let rows: Vec<(Uuid, i64, NaiveDate, String, bool)> = sqlx::query_as(
        "select distinct b.id, b.nummer, b.datum, b.text, exists(select 1 from buchungszeile l where l.buchung_id = b.id
           and (l.steuerschluessel is not null or l.rolle is not null))
         from zahlung z join buchung b on b.id = z.buchung_id
         where z.posten_id = $1 and z.buchung_id <> z.posten_id and z.art = $2
           and not exists (select 1 from buchung s where s.storno_von = b.id) order by b.nummer",
    )
    .bind(alt)
    .bind(p.art.as_str())
    .fetch_all(ctx.db())
    .await?;
    let mut skipped = vec![];
    let betrieb = betrieb(ctx, None).await?;
    for (id, nummer, datum, text, taxed) in rows {
        if taxed || !crate::sperre::offen_am(ctx, betrieb, datum, alt).await? {
            skipped.push((nummer, datum));
            continue;
        }
        let storno = journal::stornieren_zum(ctx, id, datum).await?.storno_id;
        let zeilen: Vec<(String, String, Betrag, Option<Uuid>)> = sqlx::query_as(
            "select konto, seite, betrag, kostenstelle_id from buchungszeile where buchung_id = $1 order by pos",
        )
        .bind(id)
        .fetch_all(ctx.db())
        .await?;
        let mut belege: Vec<Uuid> =
            sqlx::query_scalar("select beleg_id from buchung_beleg where buchung_id = $1 order by hinzugefuegt_am")
                .bind(id)
                .fetch_all(ctx.db())
                .await?;
        belege.extend(
            p.beleg_ids
                .iter()
                .filter(|b| !belege.contains(b))
                .copied()
                .collect::<Vec<_>>(),
        );
        let plan = journal::plan(ctx, betrieb, datum, true).await?;
        let (neu_zahlung, _) = journal::buchen(
            ctx,
            &plan,
            Neu {
                betrieb,
                datum,
                text,
                zeilen: zeilen
                    .into_iter()
                    .map(|(konto, seite, betrag, kostenstelle_id)| Line {
                        konto,
                        seite: Seite::parse(&seite),
                        betrag,
                        steuerschluessel: None,
                        steuerschluessel_ab: None,
                        rolle: None,
                        meldedatum: None,
                        bei_zahlung: false,
                        leistung_meldedatum: None,
                        kostenstelle_id,
                    })
                    .collect(),
                belege,
                vorgang: None,
                storno_von: None,
                korrektur_von: Some(id),
                erfassung: None,
            },
        )
        .await?;
        sqlx::query(
            "insert into zahlung (mandant_id, id, buchung_id, posten_id, art, betrag, datum, weg, konto, bankkonto_id, angelegt_am)
             select mandant_id, gen_random_uuid(), $2, case when posten_id = $3 then $4 else posten_id end, art, betrag, datum,
               weg, konto, bankkonto_id, $5 from zahlung where buchung_id = $1",
        )
        .bind(id)
        .bind(neu_zahlung)
        .bind(alt)
        .bind(neu)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        // The bank link moves: ended with the Storno, linked to the new payment.
        let live = "o.buchung_id = $1 and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id)";
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "insert into zuordnung (mandant_id, id, umsatz_id, buchung_id, betrag, eigene_buchung, angelegt_am)
             select o.mandant_id, gen_random_uuid(), o.umsatz_id, $2, o.betrag, o.eigene_buchung, $3 from zuordnung o where {live}"
        )))
        .bind(id)
        .bind(neu_zahlung)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "insert into zuordnung_loesung (mandant_id, zuordnung_id, storno_id, geloest_am)
             select o.mandant_id, o.id, $2, $3 from zuordnung o where {live}"
        )))
        .bind(id)
        .bind(storno)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    not_moved(ctx, &skipped, p.nummer);
    Ok(())
}

/// The payments a correction leaves with the Buchung it replaces (number, day): they carry its tax, or their year is
/// closed. Recorded again on their own day the tax stays in its period (kb umsatzsteuer/storno-und-14c.md).
pub(crate) fn not_moved(ctx: &mut Ctx, payments: &[(i64, NaiveDate)], neu: i64) {
    for (n, day) in payments {
        ctx.warn(
            "payment_record_again",
            &format!(
                "Payment Buchung {n} of {day} still pays the replaced Buchung (it carries its tax, or its year is closed): reverse it and record the payment of Buchung {neu} again on its own day, {day}; in a closed year through the year's Berichtigung."
            ),
            &format!(
                "Die Zahlungsbuchung {n} vom {} zahlt noch die ersetzte Buchung (sie trägt deren Steuer, oder ihr Jahr ist abgeschlossen): Storniere sie und erfasse die Zahlung zu Buchung {neu} mit ihrem eigenen Datum, dem {}, neu; in einem abgeschlossenen Jahr über dessen Berichtigung.",
                DE.tag(*day),
                DE.tag(*day)
            ),
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn zahlung_eintragen(
    ctx: &mut Ctx,
    buchung: Uuid,
    posten: Uuid,
    art: Art,
    betrag: Betrag,
    datum: NaiveDate,
    weg: Weg,
    konto: &str,
    bankkonto: Option<Uuid>,
) -> Result<(), Error> {
    sqlx::query(
        "insert into zahlung (mandant_id, id, buchung_id, posten_id, art, betrag, datum, weg, konto, bankkonto_id, angelegt_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(buchung)
    .bind(posten)
    .bind(art.as_str())
    .bind(betrag)
    .bind(datum)
    .bind(weg.as_str())
    .bind(konto)
    .bind(bankkonto)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// The Konto of a Bankkonto: the one given, the only open one, or the bank Konto of the
/// Kontenplan when there is none.
pub async fn bank_konto(ctx: &mut Ctx, id: Option<Uuid>) -> Result<(String, Option<Uuid>), Error> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "select id, konto from bankkonto where ($1::uuid is null or id = $1) and ($1::uuid is not null or geschlossen_am is null)",
    )
    .bind(id)
    .fetch_all(ctx.db())
    .await?;
    match (id, rows.as_slice()) {
        (Some(_), [(i, k)]) => Ok((k.clone(), Some(*i))),
        (Some(_), _) => Err(not_found("Bankkonto", "Dieses Bankkonto")),
        (None, []) => Ok((rollen_konto(ctx, ctx.heute(), "bank").await?, None)),
        (None, [(i, k)]) => Ok((k.clone(), Some(*i))),
        (None, _) => Err(validation(
            "this Mandant has several Bankkonten; give bankkonto_id",
            "Es gibt mehrere Bankkonten; gib bankkonto_id an.",
        )),
    }
}

// ---------- Commands ----------

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PostenBetrag {
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
    /// Defaults to the remainder.
    #[serde(default)]
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZahlungEingabe {
    pub posten: Vec<PostenBetrag>,
    /// The day the money moved (for a receipt the day of the credit; weg payment_provider: the day
    /// the customer's payment arrived at the provider by its report).
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub weg: Weg,
    #[serde(default)]
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Option<Uuid>,
    /// With weg payment_provider.
    #[serde(default)]
    pub payment_provider_id: Option<Uuid>,
    #[serde(default)]
    pub text: Option<String>,
    /// `skonto`: the one Posten's remainder less `betrag` is the Skonto its Beleg's terms allow,
    /// paid within their period; the Posten is settled and the Skonto booked with its tax.
    #[serde(default)]
    #[serde(rename = "difference")]
    pub differenz: Option<crate::abgleich::Differenz>,
    /// Personengesellschaft, privat_ausgelegt: the Gesellschafter and the answer to "Wird der Betrag
    /// erstattet?" (false: Einlage; true is refused).
    #[serde(default)]
    pub gesellschafter_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "refunded", alias = "erstattet")]
    pub erstattet: Option<bool>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PostenStand {
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    #[serde(rename = "remainder")]
    pub rest: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ZahlungErfasst {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    pub posten: Vec<PostenStand>,
}

pub(crate) fn schon_ausgeglichen(p: &OffenerPosten) -> Error {
    konflikt(
        format!(
            "Offener Posten {} ({}) is settled already (remainder {})",
            p.nummer, p.text, p.rest
        ),
        format!(
            "Der Offene Posten {} ({}) ist schon ausgeglichen (Rest {}).",
            p.nummer,
            p.text,
            DE.eur(p.rest)
        ),
    )
    .next("Look at the Offene Posten (open_item.list).")
    .next_de("Offene Posten ansehen")
}

pub(crate) async fn staende(ctx: &mut Ctx, ids: &[Uuid]) -> Result<Vec<PostenStand>, Error> {
    let mut out = Vec::new();
    for id in ids {
        let p = einer(ctx, *id).await?;
        out.push(PostenStand {
            posten_id: *id,
            betrag: p.betrag,
            rest: p.rest,
        });
    }
    Ok(out)
}

pub struct ZahlungErfassen;

impl Command for ZahlungErfassen {
    const NAME: &'static str = "payment.record";
    const DESCRIPTION: &'static str = "Record a payment by hand on one or several Offene Posten (date, amount, way: bank, bar, privat_ausgelegt, payment_provider): posts the payment Buchung and reduces the remainders. No bank file needed; a payment the bank statement already shows is linked from its Bankumsatz instead (bank_transaction.assign), and a warning names an open Bankumsatz of the same amount.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZahlungEingabe;
    type Output = ZahlungErfasst;
    /// The sum of the amounts when every one is given (a remainder is known only in the handler).
    fn betrag(p: &ZahlungEingabe) -> Option<Betrag> {
        p.posten.iter().map(|x| x.betrag).sum()
    }
    async fn handle(p: ZahlungEingabe, ctx: &mut Ctx) -> Result<ZahlungErfasst, Error> {
        betrieb(ctx, None).await?;
        if p.posten.is_empty() {
            return Err(validation(
                "name at least one Offener Posten",
                "Nenne mindestens einen Offenen Posten.",
            ));
        }
        let mut posten: Vec<(OffenerPosten, Betrag)> = Vec::new();
        if let [pb] = p.posten.as_slice() {
            let op = einer(ctx, pb.posten_id).await?;
            if op.ausfall.is_some() {
                let betrag = pb.betrag.filter(|b| *b > Betrag::ZERO).ok_or_else(|| {
                    validation(
                        "a payment on a written-off Forderung needs its betrag",
                        "Eine Zahlung auf eine ausgebuchte Forderung braucht den Betrag.",
                    )
                })?;
                let (konto, bankkonto) = match p.weg {
                    Weg::Bank => bank_konto(ctx, p.bankkonto_id).await?,
                    Weg::Bar => (crate::kasse::fuer_bar(ctx, None).await?.konto, None),
                    Weg::PaymentProvider => (
                        crate::zahlungsdienstleister::payment_konto(
                            ctx,
                            p.payment_provider_id,
                            p.datum,
                            &[op.posten_id],
                        )
                        .await?,
                        None,
                    ),
                    Weg::PrivatAusgelegt => {
                        return Err(validation(
                            "revenue is not paid out privately; choose bank or bar",
                            "Eine Einnahme wird nicht privat ausgelegt; wähle Bank oder bar.",
                        ));
                    }
                };
                let (buchung_id, nummer) =
                    crate::ausfall::nachzahlung(ctx, &op, betrag, p.datum, p.weg, &konto, bankkonto, vec![]).await?;
                if p.weg == Weg::Bar {
                    let k = crate::kasse::fuer_bar(ctx, Some(&konto)).await?;
                    crate::kasse::nach_buchung(ctx, &k, p.datum, &op.text, None, buchung_id).await?;
                }
                let st = staende(ctx, &[op.posten_id]).await?;
                return Ok(ZahlungErfasst {
                    buchung_id,
                    nummer,
                    posten: st,
                });
            }
        }
        for pb in &p.posten {
            let op = einer(ctx, pb.posten_id).await?;
            if op.rest <= Betrag::ZERO {
                return Err(schon_ausgeglichen(&op));
            }
            let b = pb.betrag.unwrap_or(op.rest);
            if b <= Betrag::ZERO || b > op.rest || b.round_dp(2) != b {
                return Err(validation(
                    format!(
                        "{b} is no payment of Offener Posten {}: positive, at most the remainder {}",
                        op.nummer, op.rest
                    ),
                    format!(
                        "{} ist keine Zahlung auf den Offenen Posten {}: positiv, höchstens der Rest {}.",
                        DE.eur(b),
                        op.nummer,
                        DE.eur(op.rest)
                    ),
                ));
            }
            posten.push((op, b));
        }
        let art = posten[0].0.art;
        if art == Art::Anzahlung && posten.len() > 1 {
            return Err(validation(
                "a payment on an Anzahlungsrechnung pays that one alone",
                "Eine Zahlung auf eine Anzahlungsrechnung begleicht nur diese.",
            ));
        }
        if posten.iter().any(|(o, _)| o.art != art) {
            return Err(validation(
                "one payment pays either Forderungen or Verbindlichkeiten",
                "Eine Zahlung begleicht entweder Forderungen oder Verbindlichkeiten.",
            ));
        }
        let ids: Vec<Uuid> = posten.iter().map(|(o, _)| o.posten_id).collect();
        let (konto, bankkonto) = match p.weg {
            Weg::Bank => bank_konto(ctx, p.bankkonto_id).await?,
            Weg::Bar => (crate::kasse::fuer_bar(ctx, None).await?.konto, None),
            Weg::PaymentProvider if art.eingang() => (
                crate::zahlungsdienstleister::payment_konto(ctx, p.payment_provider_id, p.datum, &ids).await?,
                None,
            ),
            Weg::PaymentProvider => {
                return Err(validation(
                    "weg payment_provider is for a payment received",
                    "Über einen Zahlungsdienstleister erfasst du hier nur Einnahmen.",
                ));
            }
            Weg::PrivatAusgelegt if art.eingang() => {
                return Err(validation(
                    "revenue is not paid out privately; choose bank or bar",
                    "Eine Einnahme wird nicht privat ausgelegt; wähle Bank oder bar.",
                ));
            }
            Weg::PrivatAusgelegt => {
                match crate::gesellschafter::auslage(ctx, p.gesellschafter_id, p.erstattet).await? {
                    Some(k) => (k, None),
                    None => {
                        let rolle = privat_rolle(ctx).await?;
                        (rollen_konto(ctx, p.datum, rolle).await?, None)
                    }
                }
            }
        };
        let mut extra = vec![];
        match (p.differenz, posten.as_mut_slice()) {
            (None, [(o, b)]) if *b < o.rest && o.art != Art::Anzahlung => {
                let (o, b) = (o.clone(), *b);
                crate::skonto::ausserhalb(ctx, &o, b, p.datum).await?;
            }
            (None, _) => {}
            (Some(crate::abgleich::Differenz::Skonto), [(o, b)]) => {
                let o2 = o.clone();
                extra = crate::skonto::pruefen_und_zeilen(ctx, &o2, *b, p.datum).await?;
                *b = o.rest;
            }
            (Some(_), _) => {
                return Err(validation(
                    "a payment by hand takes differenz skonto on one Posten only",
                    "Eine Zahlung von Hand nimmt differenz skonto nur für einen Posten.",
                ));
            }
        }
        let teile: Vec<Teil> = posten.iter().map(|(o, b)| Teil { posten: o, betrag: *b }).collect();
        let text = p.text.clone().unwrap_or_else(|| {
            let t: Vec<_> = posten.iter().map(|(o, _)| o.text.clone()).collect();
            format!("Zahlung {}", t.join(", "))
        });
        let g = buchen(
            ctx,
            &teile,
            p.datum,
            p.weg,
            &konto,
            bankkonto,
            extra,
            vec![],
            text.clone(),
        )
        .await?;
        if p.weg == Weg::Bar {
            let k = crate::kasse::fuer_bar(ctx, Some(&konto)).await?;
            crate::kasse::nach_buchung(ctx, &k, p.datum, &text, None, g.buchung_id).await?;
        }
        let ids: Vec<Uuid> = posten.iter().map(|(o, _)| o.posten_id).collect();
        if let [id] = ids.as_slice() {
            crate::ausfall::rest_offen_melden(ctx, *id, p.datum).await?;
        }
        let mut st = staende(ctx, &ids).await?;
        for (s, (_, b)) in st.iter_mut().zip(&posten) {
            s.betrag = *b;
        }
        crate::abgleich::open_bank_transaction_warn(ctx, g.buchung_id).await?;
        Ok(ZahlungErfasst {
            buchung_id: g.buchung_id,
            nummer: g.nummer,
            posten: st,
        })
    }
}

const POSTEN: Spalten = Spalten {
    text: &["text", "rechnungsnummer"],
    datum: Some("date"),
    kategorien: &["kind", "state", "altersklasse"],
    sortierbar: &["date", "remainder", "alter_tage"],
    csv: Some(&[
        "number",
        "date",
        "due_date",
        "kind",
        "text",
        "rechnungsnummer",
        "amount",
        "paid",
        "remainder",
        "state",
        "alter_tage",
        "altersklasse",
    ]),
};

#[derive(Serialize, schemars::JsonSchema)]
pub struct Altersklasse {
    pub klasse: String,
    #[serde(rename = "count")]
    pub anzahl: usize,
    #[serde(rename = "total")]
    pub summe: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PostenListe {
    #[serde(flatten)]
    pub liste: Liste<OffenerPosten>,
    pub summe_forderungen: Betrag,
    pub summe_verbindlichkeiten: Betrag,
    pub altersklassen: Vec<Altersklasse>,
}

pub struct OffenePostenListe;

impl Command for OffenePostenListe {
    const NAME: &'static str = "open_item.list";
    const DESCRIPTION: &'static str = "The Offene Posten (Forderungen and Verbindlichkeiten from the Journal) as of a day (bis, default today) with remainder, age class and payments; sums and age classes over the filtered rows.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&POSTEN);
    type Payload = Listenabfrage;
    type Output = PostenListe;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<PostenListe, Error> {
        // Payroll rows only with "Sieht Lohn", out of the rows and their sums.
        let ohne = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        posten_liste(q, ctx, &ohne).await
    }
}

/// `open_item.list` without the Buchungen `ohne`; complete for what adds the rows up (empty `ohne`),
/// which shows none of them.
pub async fn posten_liste(
    q: Listenabfrage,
    ctx: &mut Ctx,
    ohne: &BTreeMap<Uuid, decuma_mandant::richtlinie::Lohnzeile>,
) -> Result<PostenListe, Error> {
    betrieb(ctx, None).await?;
    let stichtag = q.bis.unwrap_or_else(|| ctx.heute());
    let mut zeilen = alle(ctx, stichtag, None).await?;
    zeilen.retain(|p| !ohne.contains_key(&p.buchung_id));
    let (_, idx) = q.auswahl(&zeilen, &POSTEN)?;
    let (mut f, mut v) = (Betrag::ZERO, Betrag::ZERO);
    let mut klassen: BTreeMap<String, (usize, Betrag)> = BTreeMap::new();
    for i in idx {
        let p = &zeilen[i];
        if p.rest.is_zero() {
            continue;
        }
        match p.art {
            Art::Forderung | Art::Anzahlung => f += p.rest,
            Art::Verbindlichkeit => v += p.rest,
        }
        let k = klassen.entry(p.altersklasse.clone()).or_default();
        k.0 += 1;
        k.1 += p.rest;
    }
    Ok(PostenListe {
        liste: q.anwenden(zeilen, &POSTEN)?,
        summe_forderungen: f,
        summe_verbindlichkeiten: v,
        altersklassen: ["bis_30", "31_60", "61_90", "ueber_90"]
            .into_iter()
            .map(|k| {
                let (anzahl, summe) = klassen.get(k).copied().unwrap_or_default();
                Altersklasse {
                    klasse: k.into(),
                    anzahl,
                    summe,
                }
            })
            .collect(),
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PostenId {
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
}

pub struct OffenerPostenLesen;

impl Command for OffenerPostenLesen {
    const NAME: &'static str = "open_item.get";
    const DESCRIPTION: &'static str = "One Offener Posten with its Buchung, Belege and payments.";
    const KIND: Kind = Kind::Query;
    type Payload = PostenId;
    type Output = OffenerPosten;
    async fn handle(p: PostenId, ctx: &mut Ctx) -> Result<OffenerPosten, Error> {
        betrieb(ctx, None).await?;
        let mut op = einer(ctx, p.posten_id).await?;
        if decuma_mandant::richtlinie::lohn_verborgen(ctx)
            .await?
            .contains_key(&op.buchung_id)
        {
            return Err(not_found("Offener Posten", "Diesen Offenen Posten"));
        }
        op.buchung = journal::buchungen(ctx, Some(op.buchung_id)).await?.pop();
        Ok(op)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faellig_wie_im_kb() {
        // kb banking/zahlungsabgleich-und-offene-posten.md: RE 2,380.00 gross (2,000.00 + 380.00), paid 1,000.00 then 1,380.00.
        let b = |s: &str| s.parse::<Betrag>().unwrap();
        assert_eq!(faellig(b("380.00"), b("1000.00"), b("2380.00")), b("159.66"));
        assert_eq!(faellig(b("2000.00"), b("1000.00"), b("2380.00")), b("840.34"));
        assert_eq!(
            faellig(b("380.00"), b("2380.00"), b("2380.00")) - b("159.66"),
            b("220.34")
        );
        assert_eq!(
            faellig_basis(b("2000.00"), b("380.00"), b("1000.00"), b("2380.00")),
            b("840.34")
        );
        // Two positions (100.00 + 19.00 and 100.00 + 7.00), 1.00 paid: the first position's part is
        // 0.53 (0.5265...), its tax 0.08, so its base is 0.45, not 0.44 rounded on its own.
        assert_eq!(
            faellig_basis(b("100.00"), b("19.00"), b("1.00"), b("226.00")),
            b("0.45")
        );
    }
}
