//! The unentgeltliche Wertabgabe of an object wholly assigned to the business and used privately
//! (Books 6; § 3 Abs. 9a Nr. 1, § 10 Abs. 4 Satz 1 Nr. 2 UStG; kb umsatzsteuer/gemischte-nutzung-und-
//! unentgeltliche-wertabgabe.md, "Laufende Wertabgabe je Voranmeldungszeitraum"): the distribution
//! recorded with the capture (`ausgaben::Wertabgabe`), one Buchung per month of use on its last day,
//! the Privatkonto (or the Gesellschafter's) against the Ertragskonto of the Wertabgabe and the
//! Umsatzsteuer, with the own key that the Voranmeldung reports in Kennzahl 81 and the
//! Jahreserklärung in Zeile 26.

use chrono::{Months, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::journal::{self, EigenbelegEingabe, Neu, Seite, Zeile};
use crate::regeln::Tage;
use crate::{DE, betrieb};

#[derive(Serialize, schemars::JsonSchema)]
pub struct WertabgabeZeile {
    pub wertabgabe_id: Uuid,
    pub buchung_id: Uuid,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub netto: Betrag,
    pub privat: Betrag,
    #[serde(rename = "months")]
    pub monate: u32,
    pub erster_monat: NaiveDate,
    pub je_monat: Betrag,
    pub gegenkonto: String,
    /// Months booked, first days.
    #[serde(rename = "posted")]
    pub gebucht: Vec<NaiveDate>,
    /// The rate of the object: decides the Konto and key of each month.
    #[serde(skip)]
    satz: Betrag,
}

type Row = (Uuid, Uuid, String, Betrag, Betrag, i32, NaiveDate, String, Betrag);

/// The Wertabgaben of a Betrieb, or of every Betrieb of the Mandant.
async fn alle(ctx: &mut Ctx, betrieb: Option<Uuid>) -> Result<Vec<WertabgabeZeile>, Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "select id, buchung_id, bezeichnung, netto, privat, monate, erster_monat, gegenkonto, satz from wertabgabe
          where $1::uuid is null or betrieb_id = $1 order by erster_monat, erfasst_am",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for (id, buchung_id, bezeichnung, netto, privat, monate, erster_monat, gegenkonto, satz) in rows {
        let gebucht: Vec<NaiveDate> =
            sqlx::query_scalar("select monat from wertabgabe_monat where wertabgabe_id = $1 order by monat")
                .bind(id)
                .fetch_all(ctx.db())
                .await?;
        let w = crate::ausgaben::Wertabgabe {
            netto,
            privat,
            monate: monate as u32,
            erster_monat,
        };
        out.push(WertabgabeZeile {
            wertabgabe_id: id,
            buchung_id,
            bezeichnung,
            netto,
            privat,
            monate: w.monate,
            erster_monat,
            je_monat: w.je_monat(),
            gegenkonto,
            gebucht,
            satz,
        });
    }
    Ok(out)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Leer {}

pub struct WertabgabeListe;

impl Command for WertabgabeListe {
    const NAME: &'static str = "wertabgabe.liste";
    const DESCRIPTION: &'static str = "The unentgeltliche Wertabgaben of objects used privately: cost, private share, months, the amount per month and the months booked.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<WertabgabeZeile>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<WertabgabeZeile>, Error> {
        let b = betrieb(ctx, None).await?;
        alle(ctx, Some(b)).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Buchen {
    /// Book every month due up to this day (default today).
    #[serde(default)]
    pub bis: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gebucht {
    /// (month, Buchung) per month booked now.
    #[serde(rename = "posted")]
    pub gebucht: Vec<(NaiveDate, Uuid)>,
}

/// The months of a distribution that end on or before `bis` and are not booked.
pub fn faellig(w: &crate::ausgaben::Wertabgabe, gebucht: &[NaiveDate], bis: NaiveDate) -> Vec<NaiveDate> {
    w.monate()
        .into_iter()
        .filter(|m| monatsende(*m) <= bis && !gebucht.contains(m))
        .collect()
}

pub fn monatsende(m: NaiveDate) -> NaiveDate {
    m.checked_add_months(Months::new(1))
        .expect("month")
        .pred_opt()
        .expect("day")
}

pub struct WertabgabeBuchen;

impl Command for WertabgabeBuchen {
    const NAME: &'static str = "wertabgabe.buchen";
    const DESCRIPTION: &'static str = "Book the unentgeltliche Wertabgabe of every month that has ended up to bis (default today) and is not booked: one Buchung per month on its last day, with the calculation as Eigenbeleg.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Buchen;
    type Output = Gebucht;
    async fn handle(p: Buchen, ctx: &mut Ctx) -> Result<Gebucht, Error> {
        let b = betrieb(ctx, None).await?;
        let bis = p.bis.unwrap_or_else(|| ctx.heute());
        let mut out = vec![];
        for z in alle(ctx, Some(b)).await? {
            let w = crate::ausgaben::Wertabgabe {
                netto: z.netto,
                privat: z.privat,
                monate: z.monate,
                erster_monat: z.erster_monat,
            };
            // Recorded only at 19 or 7 percent (erfassung), so the Konto is known.
            let (_, haben, schluessel) = crate::ausgaben::wertabgabe(true, z.satz).map_err(crate::internal)?;
            for m in faellig(&w, &z.gebucht, bis) {
                let tag = monatsende(m);
                let netto = w.je_monat();
                let plan = journal::plan(ctx, b, tag, false).await?;
                let a = journal::ableiten(
                    &plan,
                    &journal::Basis {
                        konto: plan.konto_der_regel(haben)?,
                        seite: Seite::Haben,
                        betrag: netto,
                        ist_brutto: false,
                        steuer: None,
                        schluessel: schluessel.into(),
                        vorsteuer_abziehbar: false,
                        kostenstelle_id: None,
                    },
                    &Tage {
                        leistung: Some(tag),
                        rechnung: None,
                        erhalten: None,
                        eingang: None,
                    },
                )?;
                let brutto = a.netto + a.steuer;
                let mut zeilen = vec![Zeile {
                    konto: z.gegenkonto.clone(),
                    seite: Seite::Soll,
                    betrag: brutto,
                    steuerschluessel: None,
                    steuerschluessel_ab: None,
                    rolle: None,
                    meldedatum: None,
                    bei_zahlung: false,
                    leistung_meldedatum: None,
                    kostenstelle_id: None,
                }];
                zeilen.extend(a.zeilen);
                let beleg = journal::eigenbeleg_anlegen(
                    ctx,
                    &EigenbelegEingabe {
                        begruendung: format!("Unentgeltliche Wertabgabe {}, {}", z.bezeichnung, DE.monat(m)),
                        empfaenger: "-".into(),
                        zweck: format!(
                            "{} / {} Monate x {} % = {} (§ 10 Abs. 4 Satz 1 Nr. 2 UStG)",
                            DE.eur(z.netto),
                            z.monate,
                            z.privat.normalize().to_string().replace('.', ","),
                            DE.eur(netto)
                        ),
                    },
                    tag,
                    brutto,
                    None,
                )
                .await?;
                let (id, _) = journal::buchen(
                    ctx,
                    &plan,
                    Neu {
                        betrieb: b,
                        datum: tag,
                        text: format!("Unentgeltliche Wertabgabe {}", z.bezeichnung),
                        zeilen,
                        belege: vec![beleg],
                        vorgang: None,
                        storno_von: None,
                        korrektur_von: None,
                        erfassung: Some(serde_json::json!({ "wertabgabe": z.wertabgabe_id, "monat": m })),
                    },
                )
                .await?;
                sqlx::query("insert into wertabgabe_monat (mandant_id, wertabgabe_id, monat, buchung_id) values ($1, $2, $3, $4)")
                    .bind(ctx.target.id())
                    .bind(z.wertabgabe_id)
                    .bind(m)
                    .bind(id)
                    .execute(ctx.db())
                    .await?;
                out.push((m, id));
            }
        }
        Ok(Gebucht { gebucht: out })
    }
}

/// The months of every Wertabgabe that ended up to `bis` and are not booked, for the checks of a
/// Voranmeldung (a period with such a month is not complete).
pub async fn offen_bis(ctx: &mut Ctx, bis: NaiveDate) -> Result<Vec<(String, NaiveDate)>, Error> {
    Ok(alle(ctx, None)
        .await?
        .into_iter()
        .flat_map(|z| {
            let w = crate::ausgaben::Wertabgabe {
                netto: z.netto,
                privat: z.privat,
                monate: z.monate,
                erster_monat: z.erster_monat,
            };
            faellig(&w, &z.gebucht, bis)
                .into_iter()
                .map(move |m| (z.bezeichnung.clone(), m))
        })
        .collect())
}
