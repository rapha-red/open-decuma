//! The one Rückfrage when the stated Voranmeldungszeitraum and the rule disagree (D-274): a
//! quarterly period of a business that began in 2026 or later, for the year after the start from
//! 2027, or with a previous-year tax over 9.000 Euro (`decuma_mandant::voranmeldungszeitraum`).
//! The stated period stays until the person changes it; the answers change nothing.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Command, Ctx, Error};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::mandant::Voranmeldungszeitraum;
use decuma_mandant::voranmeldungszeitraum::abweichung;
use serde::Serialize;
use serde_json::{Value, json};

pub const ART: &str = "voranmeldungszeitraum";

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct Geprueft {
    /// The Rückfrage raised now, if the stated period disagrees with the rule and none was asked
    /// for that year yet.
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
}

/// Checks the stated Voranmeldungszeitraum of this year and the next against the rule.
pub struct Pruefen;

impl Command for Pruefen {
    const NAME: &'static str = "voranmeldungszeitraum.check";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Check the stated Voranmeldungszeitraum of this year and the next against § 18 Abs. 2 UStG; where they disagree, raise one Rückfrage. The stated period stays.";
    type Payload = Leer;
    type Output = Geprueft;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Geprueft, Error> {
        let offen: bool =
            sqlx::query_scalar("select exists(select 1 from rueckfrage where art = $1 and zustand = 'offen')")
                .bind(ART)
                .fetch_one(ctx.db())
                .await?;
        if offen {
            return Ok(Geprueft { rueckfrage_id: None });
        }
        let verlauf: Vec<(String, NaiveDate, Value)> =
            sqlx::query_as("select feld, gueltig_ab, wert from stammdaten_stand order by gueltig_ab desc")
                .fetch_all(ctx.db())
                .await?;
        let am = |feld: &str, d: NaiveDate| {
            verlauf
                .iter()
                .find(|(f, ab, _)| f == feld && *ab <= d)
                .map(|(_, ab, w)| (*ab, w.clone()))
        };
        let beginn = decuma_buchhaltung::taetigkeit_ab(ctx).await?;
        let heute = ctx.heute().year();
        for jahr in [heute, heute + 1] {
            let ende = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap_or(NaiveDate::MAX);
            let Some(angegeben) = am("voranmeldungszeitraum", ende)
                .and_then(|(_, w)| serde_json::from_value::<Voranmeldungszeitraum>(w).ok())
            else {
                continue;
            };
            let steuer = am("steuer_vorjahr", ende)
                .filter(|(ab, _)| ab.year() == jahr)
                .and_then(|(_, w)| serde_json::from_value::<Betrag>(w).ok());
            let bis = decuma_mandant::voranmeldungszeitraum::aussetzung_bis(ctx, ende).await?;
            let Some((en, de)) = abweichung(jahr, angegeben, beginn, steuer, bis) else {
                continue;
            };
            let schon: bool = sqlx::query_scalar(
                "select exists(select 1 from rueckfrage where art = $1 and (bezug->>'jahr')::int = $2)",
            )
            .bind(ART)
            .bind(jahr)
            .fetch_one(ctx.db())
            .await?;
            if schon {
                continue;
            }
            let id = decuma_buchhaltung::eingang::rueckfrage_ohne_beleg(
                ctx,
                ART,
                &["finanzamt_vierteljaehrlich", "wird_geaendert"],
                json!({ "jahr": jahr, "frage_en": en, "frage_de": de }),
            )
            .await?;
            return Ok(Geprueft { rueckfrage_id: id });
        }
        Ok(Geprueft { rueckfrage_id: None })
    }
}
