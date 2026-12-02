//! Umsatzsteuer nicht fällig (Istversteuerung): the tax of an open Ist Forderung per Konto, which the
//! year-end checks against the Konten „nicht fällig“, and the Command that moves the open tax of a
//! Rechnung posted before these Konten were used off the Umsatzsteuer Konto (kb
//! jahresabschluss/abschlussbuchungen.md, Abschnitt 8, Istversteuerung Nummer 1 to 3).

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::journal::{self, Neu, Seite, Zeile};
use crate::zahlung::{self, Art};
use crate::{betrieb, regeln};

/// The tax of an open Ist Forderung not yet due on a day, per Konto „nicht fällig“.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct OffeneSteuer {
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    /// The Konto „Umsatzsteuer nicht fällig“ of its rate.
    pub konto: String,
    /// The tax of the Rechnung less the shares moved with the payments up to the day.
    pub steuer: Betrag,
    /// The tax still stands on the Umsatzsteuer Konto (posted before the Konten „nicht fällig“
    /// were used and not moved yet).
    pub auf_umsatzsteuerkonto: bool,
}

/// The open Ist Forderung was moved by [`Umbuchen`].
pub(crate) async fn umgebucht(ctx: &mut Ctx, posten: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from buchung b where b.erfassung ->> 'nicht_faellig_von' = $1::text
           and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id))",
    )
    .bind(posten.to_string())
    .fetch_one(ctx.db())
    .await?)
}

fn haben(seite: &str, b: Betrag) -> Betrag {
    if seite == "haben" { b } else { -b }
}

/// Every Forderung open on `stichtag` whose Rechnung carries own tax under Istversteuerung, with its
/// tax not yet due per Konto „nicht fällig“ (kb abschlussbuchungen.md, Abschnitt 8, Nummer 3: the tax
/// of the Rechnung less the shares moved up to the day).
pub async fn offen(ctx: &mut Ctx, stichtag: NaiveDate) -> Result<Vec<OffeneSteuer>, Error> {
    let ist: bool = sqlx::query_scalar(
        "select exists(select 1 from stammdaten_stand where feld = 'besteuerungsart' and wert = '\"ist\"'::jsonb)",
    )
    .fetch_one(ctx.db())
    .await?;
    if !ist {
        return Ok(vec![]);
    }
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, stichtag, false).await?;
    let paare = journal::nicht_faellig(&plan);
    let mut out = vec![];
    for p in zahlung::alle(ctx, stichtag, None).await? {
        if p.art != Art::Forderung || p.rest <= Betrag::ZERO || p.datum > stichtag {
            continue;
        }
        let rows: Vec<(String, String, Betrag, String, Option<NaiveDate>)> = sqlx::query_as(
            "select konto, seite, betrag, steuerschluessel, coalesce(meldedatum, leistung_meldedatum) from buchungszeile
             where buchung_id = $1 and rolle = 'steuer' and steuerschluessel is not null and not bei_zahlung order by pos",
        )
        .bind(p.buchung_id)
        .fetch_all(ctx.db())
        .await?;
        let umgebucht = umgebucht(ctx, p.posten_id).await?;
        let mut je: BTreeMap<String, (Betrag, bool)> = BTreeMap::new();
        for (konto, seite, betrag, key, md) in rows {
            let Some(md) = md else { continue };
            if !plan.regel(&key).is_ok_and(|r| r.eigene_steuer()) || !regeln::status(ctx, md).await?.ist {
                continue;
            }
            let (nf, alt) = match paare.iter().find(|(n, u)| **n == konto || **u == konto) {
                Some((n, _)) => (n.clone(), *n != konto && !umgebucht),
                None => continue,
            };
            let e = je.entry(nf).or_default();
            e.0 += haben(&seite, betrag);
            e.1 |= alt;
        }
        for (nf, (mut steuer, alt)) in je {
            let ust = &paare[&nf];
            for z in p.zahlungen.iter().filter(|z| !z.storniert && z.datum <= stichtag) {
                // A payment moves its share to the Umsatzsteuer Konto; the Verrechnung of a
                // Schlussrechnung lowers „nicht fällig“ by the tax of the Anzahlungen it deducts (kb
                // anzahlung-und-schlussrechnung-sonderfaelle.md, Abschnitt 1, Regel 6).
                let bewegt: Vec<(String, Betrag)> = sqlx::query_as(
                    "select case when konto = $2 then seite when seite = 'soll' then 'haben' else 'soll' end, betrag
                     from buchungszeile where buchung_id = $1 and rolle in ('steuer', 'nachsteuer')
                       and ((konto = $2 and (bei_zahlung or rolle = 'nachsteuer')) or (konto = $3 and $4))",
                )
                .bind(z.buchung_id)
                .bind(ust)
                .bind(&nf)
                .bind(z.weg == "verrechnung")
                .fetch_all(ctx.db())
                .await?;
                steuer -= bewegt.iter().map(|(s, x)| haben(s, *x)).sum::<Betrag>();
            }
            out.push(OffeneSteuer {
                posten_id: p.posten_id,
                nummer: p.nummer,
                datum: p.datum,
                text: p.text.clone(),
                konto: nf,
                steuer,
                auf_umsatzsteuerkonto: alt,
            });
        }
    }
    Ok(out)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UmbuchenPayload {}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Umgebucht {
    /// One Buchung per Forderung: its open tax from the Umsatzsteuer Konto to „nicht fällig“.
    pub buchungen: Vec<UmbuchungEintrag>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct UmbuchungEintrag {
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    pub konto: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
}

/// `umsatzsteuer.reclassify_not_due`.
pub struct Umbuchen;

impl Command for Umbuchen {
    const NAME: &'static str = "umsatzsteuer.reclassify_not_due";
    const DESCRIPTION: &'static str = "Istversteuerung: moves the tax of every open Forderung that still stands on the Umsatzsteuer Konto (posted before Decuma used the Konten „Umsatzsteuer nicht fällig“) to „nicht fällig“ of its rate, dated the Rechnung or its last payment, without a Meldedatum; a later payment moves its share back with the day of the payment. Forderungen already on „nicht fällig“ are left alone, so it can run again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = UmbuchenPayload;
    type Output = Umgebucht;
    async fn handle(_: UmbuchenPayload, ctx: &mut Ctx) -> Result<Umgebucht, Error> {
        let b = betrieb(ctx, None).await?;
        let heute = ctx.heute();
        let mut buchungen = vec![];
        for o in offen(ctx, heute).await? {
            if !o.auf_umsatzsteuerkonto || o.steuer <= Betrag::ZERO {
                continue;
            }
            let p = zahlung::einer(ctx, o.posten_id).await?;
            let datum = p
                .zahlungen
                .iter()
                .filter(|z| !z.storniert)
                .map(|z| z.datum)
                .fold(p.datum, NaiveDate::max);
            let plan = journal::plan(ctx, b, datum, false).await?;
            let ust = journal::nicht_faellig(&plan)[&o.konto].clone();
            let zeile = |konto: &str, seite| Zeile {
                konto: konto.into(),
                seite,
                betrag: o.steuer,
                steuerschluessel: None,
                steuerschluessel_ab: None,
                rolle: None,
                meldedatum: None,
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: None,
            };
            let (buchung_id, nummer) = journal::buchen(
                ctx,
                &plan,
                Neu {
                    betrieb: b,
                    datum,
                    text: format!("Umsatzsteuer nicht fällig {}", p.text),
                    zeilen: vec![zeile(&ust, Seite::Soll), zeile(&o.konto, Seite::Haben)],
                    belege: p.beleg_ids.clone(),
                    vorgang: None,
                    storno_von: None,
                    korrektur_von: None,
                    erfassung: Some(json!({ "nicht_faellig_von": o.posten_id })),
                },
            )
            .await?;
            buchungen.push(UmbuchungEintrag {
                posten_id: o.posten_id,
                buchung_id,
                nummer,
                konto: o.konto,
                betrag: o.steuer,
            });
        }
        Ok(Umgebucht { buchungen })
    }
}
