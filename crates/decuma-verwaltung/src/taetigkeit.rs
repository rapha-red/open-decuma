//! `betrieb.activity_guide` (#208): before a person chooses Gewerbe or freier Beruf for a Betrieb,
//! what the sources say about the activity she names and what each answer entails, with the
//! Finanzamt each answer points to. The person answers (betrieb.create, betrieb.set_activity) and
//! confirms the Finanzamt (master_data.set); nothing is preselected. kb
//! einkommensteuer/abgrenzung-freier-beruf-und-gewerbe.md, verwaltung/gruendung-einzelunternehmen.md.

use decuma_commands::{Command, Ctx, Error, Kind, Scope};
use decuma_einkommensteuer::taetigkeit::{self, Folge, Hinweis};
use serde::{Deserialize, Serialize};

use crate::validation;

pub const GEWERBEBETRIEB: &str = "gewerbebetrieb";
pub const FREIBERUFLICH: &str = "freiberuflich";

/// The Finanzamt to propose for a new Einzelunternehmen by the answer of the person: the
/// Wohnsitzfinanzamt for a freier Beruf (§ 138 Abs. 1 Satz 3, § 19 Abs. 1 AO), the Finanzamt at the
/// place of management for a Gewerbe (§ 138 Abs. 1 Satz 1 with § 22 Abs. 1, § 18 Abs. 1 Nr. 2 AO);
/// none without an answer (vw-gruend-014). The person confirms or chooses another.
pub fn finanzamt_vorschlag<'a>(
    art: Option<&str>,
    wohnsitz: Option<&'a str>,
    geschaeftsleitung: Option<&'a str>,
) -> Option<(&'a str, &'static str)> {
    match art? {
        FREIBERUFLICH => Some((wohnsitz?, "Wohnsitzfinanzamt (§ 138 Abs. 1 Satz 3, § 19 Abs. 1 AO)")),
        GEWERBEBETRIEB => Some((
            geschaeftsleitung?,
            "Betriebsfinanzamt, Ort der Geschäftsleitung (§ 138 Abs. 1 Satz 1, § 18 Abs. 1 Nr. 2, § 22 Abs. 1 AO)",
        )),
        _ => None,
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ActivityGuidePayload")]
pub struct GuidePayload {
    /// The activity in the person's words ("Übersetzung", "Pilot").
    pub activity: String,
    /// The Finanzamt of the person's home.
    #[serde(default)]
    pub home_tax_office: Option<String>,
    /// The Finanzamt of the place the business is managed from.
    #[serde(default)]
    pub management_tax_office: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct TaxOfficeProposal {
    pub tax_office: String,
    pub reason: String,
}

/// One possible answer, never preselected.
#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ActivityAnswer")]
pub struct Answer {
    /// gewerbebetrieb or freiberuflich, the value of taetigkeitsart.
    pub activity_kind: String,
    pub consequences: Vec<Folge>,
    pub tax_office_proposal: Option<TaxOfficeProposal>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ActivityGuide")]
pub struct Guide {
    pub activity: String,
    /// What the sources say about it; empty when none names it.
    pub hints: Vec<Hinweis>,
    /// Some source classifies the activity.
    pub classified: bool,
    /// Said when no source classifies it: both answers stay open.
    pub notice: Option<String>,
    /// Both answers in a fixed order; the person chooses.
    pub answers: Vec<Answer>,
}

pub struct Leitfaden;

impl Command for Leitfaden {
    const NAME: &'static str = "betrieb.activity_guide";
    const DESCRIPTION: &'static str = "Before choosing Gewerbebetrieb or freiberuflich (taetigkeitsart of betrieb.create): what H 15.6 EStH and the BMF letter on Heilberufe say about the activity named, with the source, and what each answer entails (Gewerbeanzeige, Gewerbesteuer, IHK, § 141 AO, Istversteuerung, Anlage S or G, § 35 EStG) with the Finanzamt it points to. Never classifies the activity and never preselects an answer.";
    const KIND: Kind = Kind::Query;
    // Rule data only: a reference query, also before the first Mandant exists (the onboarding).
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = GuidePayload;
    type Output = Guide;
    async fn handle(p: GuidePayload, ctx: &mut Ctx) -> Result<Guide, Error> {
        let heute = ctx.heute();
        let v = decuma_regelwerk::gueltig_lesen(ctx, "einkommensteuer", "taetigkeit", heute)
            .await?
            .ok_or_else(|| {
                validation(
                    "no rule data einkommensteuer taetigkeit for today",
                    "Für heute sind keine Regeldaten geladen.",
                )
            })?;
        let e = v.inhalt.as_array().cloned().unwrap_or_default();
        let hints = taetigkeit::hinweise(&e, &p.activity);
        let classified = taetigkeit::eingeordnet(&hints);
        let notice = (!classified).then(|| {
            ctx.sprache
                .pick(
                    "No source read (H 15.6 EStH 2025, BMF letter of 20.11.2019) classifies this activity; both answers are open to you, it depends on your case.",
                    "Keine der gelesenen Quellen (H 15.6 EStH 2025, BMF-Schreiben vom 20.11.2019) ordnet diese Tätigkeit ein; beide Antworten stehen dir offen, das hängt von deinem Fall ab.",
                )
                .to_string()
        });
        let answers = [GEWERBEBETRIEB, FREIBERUFLICH]
            .into_iter()
            .map(|art| Answer {
                activity_kind: art.into(),
                consequences: taetigkeit::folgen(&e, art),
                tax_office_proposal: finanzamt_vorschlag(
                    Some(art),
                    p.home_tax_office.as_deref(),
                    p.management_tax_office.as_deref(),
                )
                .map(|(fa, grund)| TaxOfficeProposal {
                    tax_office: fa.into(),
                    reason: grund.into(),
                }),
            })
            .collect();
        Ok(Guide {
            activity: p.activity,
            hints,
            classified,
            notice,
            answers,
        })
    }
}
