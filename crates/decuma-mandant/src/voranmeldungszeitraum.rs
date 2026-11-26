//! Which Voranmeldungszeitraum the rule gives, for a person who does not know what the Finanzamt
//! set, and where a stated period disagrees with the rule (D-274).
//!
//! kb: umsatzsteuer/wer-muss-eine-voranmeldung-abgeben.md, "Folgen für die Software" step 5;
//! umsatzsteuer/voranmeldungszeitraum-und-fristen.md, "Voranmeldungszeitraum, § 18 Abs. 2 UStG"
//! and "Anwendung auf eine junge GmbH" (§ 18 Abs. 2 UStG,
//! https://www.gesetze-im-internet.de/ustg_1980/__18.html, retrieved 2026-11-11; Abschnitt 18.7
//! Abs. 5 UStAE):
//! - Satz 1 and 2: the calendar quarter; the month when the tax of the previous year is more than
//!   9.000 Euro.
//! - Satz 4: a business that takes up its activity files monthly in that year and the next.
//! - Satz 6: for the years 2021 to 2026 Satz 4 does not apply; in the year of the start the
//!   expected tax of that year decides, in the next year the actual tax of the start year
//!   converted to a full year.
//! - The exemption (Satz 3) is never derived; at most 2.000 Euro only a hint that the Finanzamt
//!   can grant it.
//!
//! Open point, not built: a Vorratsgesellschaft (Satz 5 Nr. 1), for which Satz 6 does not apply.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Kind};
use decuma_core::Betrag;
use serde::{Deserialize, Serialize};

use crate::mandant::Voranmeldungszeitraum;

/// The last year of the suspension of Satz 4 by Satz 6.
const AUSSETZUNG_BIS: i32 = 2026;

fn grenze() -> Betrag {
    Betrag::from(9000)
}

/// The rule's period for `jahr`, with the reason in plain words (en, de) and, at a tax of at most
/// 2.000 Euro, the hint that an exemption is possible. `steuer` is the expected tax of `jahr` when
/// the activity began in `jahr`, else the tax of the previous year (converted to a full year when
/// the activity began in it).
pub fn vorschlag(jahr: i32, beginn: Option<NaiveDate>, steuer: Betrag) -> (Voranmeldungszeitraum, String, String) {
    let start = beginn.map(|b| b.year());
    let gruender = start.is_some_and(|s| s == jahr || s + 1 == jahr);
    if gruender && jahr > AUSSETZUNG_BIS {
        return (
            Voranmeldungszeitraum::Monat,
            format!(
                "The activity began in {}: in that year and the next the Voranmeldung is monthly (§ 18 Abs. 2 Satz 4 UStG).",
                start.unwrap_or(jahr)
            ),
            format!(
                "Die Tätigkeit begann {}: in diesem und im folgenden Jahr ist die Voranmeldung monatlich (§ 18 Abs. 2 Satz 4 UStG).",
                start.unwrap_or(jahr)
            ),
        );
    }
    let (en_basis, de_basis) = match start {
        Some(s) if s == jahr => (
            "the expected tax of this year",
            "die voraussichtliche Steuer dieses Jahres",
        ),
        Some(s) if s + 1 == jahr => (
            "the tax of the previous year, converted to a full year",
            "die Steuer des Vorjahres, auf ein Jahr umgerechnet",
        ),
        _ => ("the tax of the previous year", "die Steuer des Vorjahres"),
    };
    let monat = steuer > grenze();
    let mut en = format!(
        "Decisive is {en_basis}: {} 9.000 Euro, so {} (§ 18 Abs. 2 UStG).",
        if monat { "more than" } else { "not more than" },
        if monat { "monthly" } else { "quarterly" }
    );
    let mut de = format!(
        "Maßgebend ist {de_basis}: {} 9.000 Euro, also {} (§ 18 Abs. 2 UStG).",
        if monat { "mehr als" } else { "nicht mehr als" },
        if monat { "monatlich" } else { "vierteljährlich" }
    );
    if steuer <= Betrag::from(2000) {
        en.push_str(
            " At not more than 2.000 Euro the Finanzamt can exempt you from the Voranmeldungen; only its notice does.",
        );
        de.push_str(" Bei nicht mehr als 2.000 Euro kann dich das Finanzamt von den Voranmeldungen befreien; das gilt nur mit seiner Mitteilung.");
    }
    let vaz = if monat {
        Voranmeldungszeitraum::Monat
    } else {
        Voranmeldungszeitraum::Quartal
    };
    (vaz, en, de)
}

/// A stated quarterly period that the rule makes monthly for `jahr`: the founder of 2026 or later
/// in the year after the start (from 2027), or a previous-year tax over 9.000 Euro. The question
/// in plain words (en, de); the stated period stays until the person changes it.
pub fn abweichung(
    jahr: i32,
    angegeben: Voranmeldungszeitraum,
    beginn: Option<NaiveDate>,
    steuer_vorjahr: Option<Betrag>,
) -> Option<(String, String)> {
    if angegeben != Voranmeldungszeitraum::Quartal {
        return None;
    }
    let gruender = beginn.is_some_and(|b| b.year() == jahr || b.year() + 1 == jahr);
    if gruender && jahr > AUSSETZUNG_BIS {
        let s = beginn.map(|b| b.year()).unwrap_or(jahr);
        return Some((
            format!(
                "Your Voranmeldung is quarterly. The activity began in {s}, so in {jahr} the law gives monthly (§ 18 Abs. 2 Satz 4 UStG). Did the Finanzamt set monthly for {jahr}?"
            ),
            format!(
                "Deine Voranmeldung ist vierteljährlich. Die Tätigkeit begann {s}, deshalb sieht das Gesetz für {jahr} monatlich vor (§ 18 Abs. 2 Satz 4 UStG). Hat das Finanzamt für {jahr} monatlich festgelegt?"
            ),
        ));
    }
    if !gruender && steuer_vorjahr.is_some_and(|s| s > grenze()) {
        return Some((
            format!(
                "Your Voranmeldung is quarterly. The tax of {} was more than 9.000 Euro, so in {jahr} the law gives monthly (§ 18 Abs. 2 Satz 2 UStG). Did the Finanzamt set monthly for {jahr}?",
                jahr - 1
            ),
            format!(
                "Deine Voranmeldung ist vierteljährlich. Die Steuer {} lag über 9.000 Euro, deshalb sieht das Gesetz für {jahr} monatlich vor (§ 18 Abs. 2 Satz 2 UStG). Hat das Finanzamt für {jahr} monatlich festgelegt?",
                jahr - 1
            ),
        ));
    }
    None
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "VoranmeldungszeitraumVorschlagPayload")]
#[serde(deny_unknown_fields)]
pub struct VorschlagPayload {
    /// The year the period is for; default this year.
    #[serde(default)]
    #[serde(rename = "year")]
    pub jahr: Option<i32>,
    /// The day the activity began, if known.
    #[serde(default)]
    pub taetigkeit_beginn: Option<NaiveDate>,
    /// The expected tax of `jahr` when the activity began in it, else the tax of the previous
    /// year (converted to a full year when the activity began in it), in Euro.
    pub steuer: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "VoranmeldungszeitraumVorschlag")]
pub struct Vorschlag {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub voranmeldungszeitraum: Voranmeldungszeitraum,
    /// Why, in the caller's language; with the hint on the exemption where it applies.
    #[serde(rename = "reason")]
    pub grund: String,
}

/// For "Weiß ich noch nicht": the rule's period, never an exemption.
pub struct VorschlagLesen;

impl Command for VorschlagLesen {
    const NAME: &'static str = "voranmeldungszeitraum.proposal";
    const DESCRIPTION: &'static str = "The Voranmeldungszeitraum the law gives for a year (§ 18 Abs. 2 UStG), from the start of the activity and the tax; for a person who does not know what the Finanzamt set. Never an exemption.";
    const KIND: Kind = Kind::Query;
    type Payload = VorschlagPayload;
    type Output = Vorschlag;
    async fn handle(p: VorschlagPayload, ctx: &mut Ctx) -> Result<Vorschlag, Error> {
        let jahr = p.jahr.unwrap_or(ctx.heute().year());
        let (vaz, en, de) = vorschlag(jahr, p.taetigkeit_beginn, p.steuer);
        Ok(Vorschlag {
            jahr,
            voranmeldungszeitraum: vaz,
            grund: ctx.sprache.pick(&en, &de).to_string(),
        })
    }
}
