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
//! - Satz 5: a Vorratsgesellschaft from the start of its activity and a Firmenmantel from the
//!   takeover file monthly in that year and the next; Satz 6 does not reach them (kb
//!   verwaltung/gruendung-steuerliche-erfassung.md, a1960c6). Whether a purchase is a Firmenmantel
//!   is the person's answer, never derived.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Kind};
use decuma_core::Betrag;
use serde::{Deserialize, Serialize};

use crate::mandant::Voranmeldungszeitraum;

/// The last year of the suspension of Satz 4 by Satz 6: rule data `verwaltung gruendung`
/// (`neugruender_aussetzung_bis`), because the suspension is limited in time: the version valid on
/// the day, for a day before every version the earliest one (the suspension covers those years).
/// Missing rule data is a refusal, never an assumed year.
pub async fn aussetzung_bis(ctx: &mut Ctx, tag: NaiveDate) -> Result<i32, Error> {
    let v: Option<String> = sqlx::query_scalar(
        "select e->>'wert' from regelwerk_version r, jsonb_array_elements(r.inhalt) e
          where r.art = 'verwaltung' and r.kennung = 'gruendung' and e->>'schluessel' = 'neugruender_aussetzung_bis'
          order by (r.gueltig_ab <= $1) desc, r.gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    v.and_then(|w| w.parse().ok()).ok_or_else(|| {
        Error::new(
            decuma_commands::Code::Validation,
            "no rule data for the Voranmeldungszeitraum of a founder are loaded for this year",
        )
        .de("Für dieses Jahr sind keine Regeldaten zum Voranmeldungszeitraum von Gründern geladen.")
    })
}

fn grenze() -> Betrag {
    Betrag::from(9000)
}

/// The rule's period for `jahr`, with the reason in plain words (en, de) and, at a tax of at most
/// 2.000 Euro, the hint that an exemption is possible. `steuer` is the expected tax of `jahr` when
/// the activity began in `jahr`, else the tax of the previous year (converted to a full year when
/// the activity began in it).
pub fn vorschlag(
    jahr: i32,
    beginn: Option<NaiveDate>,
    steuer: Betrag,
    aussetzung_bis: i32,
) -> (Voranmeldungszeitraum, String, String) {
    let start = beginn.map(|b| b.year());
    let gruender = start.is_some_and(|s| s == jahr || s + 1 == jahr);
    if gruender && jahr > aussetzung_bis {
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

// Internal: kb verwaltung/gruendung-steuerliche-erfassung.md, "Folgen für die Software": the question the product asks
/// How the activity of a new company began.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StartKind {
    /// Newly founded.
    New,
    /// A Vorratsgesellschaft bought; the start is the day its activity began.
    Vorratsgesellschaft,
    /// An existing company taken over that was dormant or barely active; the start is the takeover.
    Firmenmantel,
    // Internal: kb verwaltung/gruendung-einzelunternehmen.md.
    /// Einzelunternehmen: a Betrieb taken over from its owner.
    Takeover,
    /// Einzelunternehmen: the Betrieb moved; the Unternehmer was one before.
    Relocation,
}

/// A period with its reason (en, de).
pub type Begruendet = (Voranmeldungszeitraum, String, String);

/// The tax figures a proposal reads, each its own input (vw-gruend-020): the founder's expected tax
/// of the year of the start, and, for an Einzelunternehmer who was an Unternehmer before, the tax of
/// the previous year of the whole enterprise (all Betriebe, per its Umsatzsteuererklärung) and the day
/// the earlier activity began.
#[derive(Clone, Copy, Debug, Default)]
pub struct Steuern {
    pub voraussichtlich: Option<Betrag>,
    pub vorjahr: Option<Betrag>,
    pub fruehere_taetigkeit: Option<NaiveDate>,
}

/// The proposal of the Voranmeldungszeitraum of a new company for `jahr`, for the person to
/// confirm: the notice of the Finanzamt first; a Vorratsgesellschaft or Firmenmantel monthly in the
/// year of the start and the next (Satz 5); a new company by `vorschlag`. Ok(None) while the expected
/// tax it depends on is missing; Err with the question (en, de) while the kind of start is not given.
/// `vorher_unternehmer` (an Einzelunternehmen; a company passes Some(false)): a start or takeover by
/// someone who was no Unternehmer before is a Neugründung (§ 18 Abs. 2 Satz 4 UStG); one who was, or
/// a relocation, follows the tax of the previous year of the whole enterprise (Satz 2, never the
/// expected tax), or monthly when the earlier activity began in the previous year (Satz 4, the
/// "folgende Kalenderjahr"); unanswered or without that tax, it is asked and nothing is proposed
/// (vw-gruend-019, -020).
pub fn gruendung_vorschlag(
    art: Option<StartKind>,
    vorher_unternehmer: Option<bool>,
    start: NaiveDate,
    jahr: i32,
    st: Steuern,
    aussetzung_bis: i32,
    mitteilung: Option<(Voranmeldungszeitraum, NaiveDate)>,
) -> Result<Option<Begruendet>, (String, String)> {
    let Some(art) = art else {
        return Err((
            "How did the activity start: newly founded, a Vorratsgesellschaft bought, or an existing company taken over?".into(),
            "Wie hat die Tätigkeit begonnen: neu gegründet, Vorratsgesellschaft erworben oder bestehende Gesellschaft übernommen?".into(),
        ));
    };
    if mitteilung.is_none() && matches!(art, StartKind::New | StartKind::Takeover) && vorher_unternehmer.is_none() {
        return Err((
            "Were you an Unternehmer before this start (another self-employed activity)?".into(),
            "Warst du vor diesem Beginn schon Unternehmer (andere selbständige Tätigkeit)?".into(),
        ));
    }
    if let Some((v, am)) = mitteilung {
        return Ok(Some((
            v,
            format!("The notice of the Finanzamt of {am} sets the period."),
            format!(
                "Die Mitteilung des Finanzamts vom {} legt den Zeitraum fest.",
                am.format("%d.%m.%Y")
            ),
        )));
    }
    let s = start.year();
    if matches!(art, StartKind::Vorratsgesellschaft | StartKind::Firmenmantel) && (jahr == s || jahr == s + 1) {
        let (en, de) = if art == StartKind::Vorratsgesellschaft {
            (
                "the activity of the Vorratsgesellschaft began",
                "die Tätigkeit der Vorratsgesellschaft begann",
            )
        } else {
            ("the Firmenmantel was taken over", "der Firmenmantel wurde übernommen")
        };
        let ab = start.format("%m/%Y");
        return Ok(Some((
            Voranmeldungszeitraum::Monat,
            format!("{en} in {ab}: in that year and the next the Voranmeldung is monthly (§ 18 Abs. 2 Satz 5 UStG)."),
            format!(
                "{} {ab}: in diesem und im folgenden Jahr ist die Voranmeldung monatlich (§ 18 Abs. 2 Satz 5 UStG).",
                capitalize(de)
            ),
        )));
    }
    let neu = matches!(art, StartKind::New | StartKind::Takeover) && vorher_unternehmer == Some(false);
    // A Vorratsgesellschaft or Firmenmantel after its two years follows its own previous year (Ok(None)
    // below); an Einzelunternehmer who was an Unternehmer before, or relocated, that of his enterprise.
    if !neu && matches!(art, StartKind::New | StartKind::Takeover | StartKind::Relocation) {
        // The enterprise began with the earlier activity: in the year after, Satz 4 still holds.
        let frueher = st.fruehere_taetigkeit.filter(|f| f.year() + 1 >= jahr);
        return match st.vorjahr {
            _ if frueher.is_some() && jahr > aussetzung_bis => {
                Ok(Some(vorschlag(jahr, frueher, Betrag::ZERO, aussetzung_bis)))
            }
            Some(t) => Ok(Some(vorschlag(jahr, frueher, t, aussetzung_bis))),
            None => Err((
                "How much was the Umsatzsteuer of the previous year for all Betriebe together (per the Umsatzsteuererklärung)?".into(),
                "Wie hoch war die Umsatzsteuer des Vorjahres für alle Betriebe zusammen (laut Umsatzsteuererklärung)?".into(),
            )),
        };
    }
    let beginn = neu.then_some(start);
    let gruender = neu && (jahr == s || jahr == s + 1);
    match st.voraussichtlich {
        _ if gruender && jahr > aussetzung_bis => Ok(Some(vorschlag(jahr, beginn, Betrag::ZERO, aussetzung_bis))),
        Some(t) => Ok(Some(vorschlag(jahr, beginn, t, aussetzung_bis))),
        None => Ok(None),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// A stated quarterly period that the rule makes monthly for `jahr`: the founder of 2026 or later
/// in the year after the start (from 2027), or a previous-year tax over 9.000 Euro. The question
/// in plain words (en, de); the stated period stays until the person changes it.
pub fn abweichung(
    jahr: i32,
    angegeben: Voranmeldungszeitraum,
    beginn: Option<NaiveDate>,
    steuer_vorjahr: Option<Betrag>,
    aussetzung_bis: i32,
) -> Option<(String, String)> {
    if angegeben != Voranmeldungszeitraum::Quartal {
        return None;
    }
    let gruender = beginn.is_some_and(|b| b.year() == jahr || b.year() + 1 == jahr);
    if gruender && jahr > aussetzung_bis {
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
        let bis = aussetzung_bis(ctx, NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap_or(ctx.heute())).await?;
        let (vaz, en, de) = vorschlag(jahr, p.taetigkeit_beginn, p.steuer, bis);
        Ok(Vorschlag {
            jahr,
            voranmeldungszeitraum: vaz,
            grund: ctx.sprache.pick(&en, &de).to_string(),
        })
    }
}
