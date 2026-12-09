//! The Einkommensteuerbescheid (#203) under the Commands of the Einkommensteuer, so a tier file
//! places them with the Erklärung, apart from the Verwaltung group: each is the Bescheid Command of
//! decuma-verwaltung for the Steuerart einkommensteuer, on a natürliche Person only. Reading a
//! Bescheid of any Steuerart stays `bescheid.get` / `bescheid.list`.

use chrono::NaiveDate;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use decuma_verwaltung::bescheid::Bekanntgabeweg;
use decuma_verwaltung::bescheide::{self as v, Angaben, EST};
use serde::Deserialize;

use crate::{natuerlich, validation};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EstBescheidErfassen {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// jahresbescheid, geaendert, vorauszahlungsbescheid or zinsbescheid.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub bekanntgabeweg: Bekanntgabeweg,
    /// The document in the Belegablage.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    /// rows by the keys of `est.bescheid_lines`; erklaert for an Erklärung filed elsewhere; person
    /// (a or b) for the Bescheid of one spouse under Einzelveranlagung.
    #[serde(default)]
    pub angaben: Angaben,
}

/// An Einkommensteuerbescheid of this Mandant, or the refusal.
async fn eigener(ctx: &mut Ctx, id: Uuid) -> Result<(), Error> {
    natuerlich(ctx).await?;
    if v::laden(ctx, id).await?.steuerart != EST {
        return Err(validation(
            "this is no Einkommensteuerbescheid; use bescheid.confirm or einspruch.prepare",
            "Das ist kein Einkommensteuerbescheid.",
        ));
    }
    Ok(())
}

pub struct Erfassen;

impl Command for Erfassen {
    const NAME: &'static str = "est.record_bescheid";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Records an Einkommensteuerbescheid typed or from its document: year, kind, date, way of Bekanntgabe, the lines (keys of est.bescheid_lines). Returns the Einspruchsfrist step by step and the comparison with the transmitted Einkommensteuererklärung; without a released or recorded Erklärung it is recorded with its Einspruchsfrist and the comparison is refused with the next step.";
    type Payload = EstBescheidErfassen;
    type Output = v::Bescheid;
    async fn handle(p: EstBescheidErfassen, ctx: &mut Ctx) -> Result<v::Bescheid, Error> {
        natuerlich(ctx).await?;
        if p.art == "gemeinde" {
            return Err(validation(
                "kind is jahresbescheid, geaendert, vorauszahlungsbescheid or zinsbescheid",
                "Die Art ist Jahresbescheid, geänderter Bescheid, Vorauszahlungsbescheid oder Zinsbescheid.",
            ));
        }
        let x = serde_json::json!({
            "steuerart": EST, "year": p.jahr, "kind": p.art, "date": p.datum,
            "bekanntgabeweg": p.bekanntgabeweg, "beleg_id": p.beleg_id, "angaben": p.angaben,
        });
        let payload = serde_json::from_value(x).map_err(crate::internal)?;
        <v::Erfassen as Command>::handle(payload, ctx).await
    }
}

pub struct Vergleich;

impl Command for Vergleich {
    const NAME: &'static str = "est.bescheid_comparison";
    const KIND: Kind = Kind::Query;
    const DESCRIPTION: &'static str = "The comparison of an Einkommensteuerbescheid with the transmitted Einkommensteuererklärung, one row per line, a difference marked as own or as following from another line; refused without a released or recorded Erklärung.";
    type Payload = v::IdPayload;
    type Output = v::Vergleich;
    async fn handle(p: v::IdPayload, ctx: &mut Ctx) -> Result<v::Vergleich, Error> {
        eigener(ctx, p.id).await?;
        <v::VergleichLesen as Command>::handle(p, ctx).await
    }
}

pub struct Bestaetigen;

impl Command for Bestaetigen {
    const NAME: &'static str = "est.confirm_bescheid";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Confirms an Einkommensteuerbescheid (\"Passt\"): closes the check and its Einspruchsfrist in the calendar. Allowed with open deviations, which the warning names.";
    type Payload = v::IdPayload;
    type Output = v::Bescheid;
    async fn handle(p: v::IdPayload, ctx: &mut Ctx) -> Result<v::Bescheid, Error> {
        eigener(ctx, p.id).await?;
        <v::Bestaetigen as Command>::handle(p, ctx).await
    }
}

pub struct Einspruch;

impl Command for Einspruch {
    const NAME: &'static str = "est.prepare_einspruch";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Einreichung);
    const DESCRIPTION: &'static str = "Prepares an Einspruch against an Einkommensteuerbescheid as an Einreichung with the fields the open layer never fills (Umfang, Begründung, Beweismittel). Whether to object depends on the case; the product decides nothing.";
    type Payload = v::EinspruchPayload;
    type Output = v::Einspruch;
    async fn handle(p: v::EinspruchPayload, ctx: &mut Ctx) -> Result<v::Einspruch, Error> {
        eigener(ctx, p.bescheid_id).await?;
        <v::EinspruchVorbereiten as Command>::handle(p, ctx).await
    }
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct EstBescheidZeile {
    /// The key in angaben.rows.
    pub key: String,
    pub name: String,
    /// One line per Person under Zusammenveranlagung: key_person_a, key_person_b.
    pub per_person: bool,
}

pub struct Zeilen;

impl Command for Zeilen {
    const NAME: &'static str = "est.bescheid_lines";
    const KIND: Kind = Kind::Query;
    const DESCRIPTION: &'static str =
        "The lines of an Einkommensteuerbescheid of a year that the comparison knows, in the order of the Bescheid.";
    type Payload = crate::befehle::Jahr;
    type Output = Vec<EstBescheidZeile>;
    async fn handle(p: crate::befehle::Jahr, ctx: &mut Ctx) -> Result<Vec<EstBescheidZeile>, Error> {
        let ende = NaiveDate::from_ymd_opt(p.jahr, 12, 31).ok_or_else(|| crate::internal("year"))?;
        let est = decuma_regelwerk::gueltig_lesen(ctx, EST, "bescheidvergleich", ende)
            .await?
            .and_then(|v| decuma_verwaltung::bescheid::Est::aus(&v.inhalt))
            .ok_or_else(|| {
                validation(
                    format!("no Bescheid lines for {}", p.jahr),
                    format!("Für {} gibt es keine Bescheidzeilen.", p.jahr),
                )
            })?;
        Ok(est
            .zeilen
            .into_iter()
            .map(|z| EstBescheidZeile {
                key: z.schluessel,
                name: z.bezeichnung,
                per_person: z.je_person,
            })
            .collect())
    }
}
