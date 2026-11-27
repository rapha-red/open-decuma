//! The guided steps before the first report to the Sozialversicherung (kb
//! lohn/meldungen-zur-sozialversicherung.md, "Anwendung" and "Betriebsnummer"; kb
//! lohn/geschaeftsfuehrer-gmbh.md, "Statusfeststellungsverfahren"): each step names who does it,
//! where, and what the product prepared; its state is stored, and a number it yields lands in the
//! payroll settings. Texts and order only from the kb.

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Kind, Sprache};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::befehle::{Ok_, betrieb, internal};

/// (key, title en/de, where en/de, prepared en/de, note en/de, settings field of its result).
type Schritt = (
    &'static str,
    [&'static str; 2],
    [&'static str; 2],
    [&'static str; 2],
    [&'static str; 2],
    Option<&'static str>,
);

const SCHRITTE: [Schritt; 5] = [
    (
        "unfallversicherung",
        [
            "Unternehmensnummer and access data of the Unfallversicherung",
            "Unternehmensnummer und Zugangsdaten der Unfallversicherung",
        ],
        [
            "your Unfallversicherungsträger (Berufsgenossenschaft or Unfallkasse)",
            "dein Unfallversicherungsträger (Berufsgenossenschaft oder Unfallkasse)",
        ],
        [
            "keeps the number for the UV-Jahresmeldung and the Lohnnachweis",
            "legt die Nummer für UV-Jahresmeldung und Lohnnachweis ab",
        ],
        [
            "Members receive Betriebsnummer of the Träger, Unternehmensnummer and PIN in writing after admission; the Betriebsnummer needs the Unternehmensnummer first.",
            "Mitglieder erhalten Betriebsnummer des Trägers, Unternehmensnummer und PIN schriftlich nach der Aufnahme; die Betriebsnummer setzt die Unternehmensnummer voraus.",
        ],
        Some("uv_unternehmensnummer"),
    ),
    (
        "betriebsnummer",
        ["Apply for the Betriebsnummer", "Betriebsnummer beantragen"],
        [
            "online application of the Betriebsnummern-Service of the Bundesagentur für Arbeit",
            "Online-Antrag beim Betriebsnummern-Service der Bundesagentur für Arbeit",
        ],
        [
            "lists the company data the application asks for",
            "listet die Firmendaten, die der Antrag abfragt",
        ],
        [
            "Needed from the first employee on, Minijob included; eight digits, assigned automatically (§ 18i SGB IV).",
            "Nötig ab dem ersten Beschäftigten, auch für Minijobs; acht Ziffern, automatisch vergeben (§ 18i SGB IV).",
        ],
        Some("betriebsnummer"),
    ),
    (
        "sv_meldeportal",
        ["Register for the SV-Meldeportal", "Im SV-Meldeportal registrieren"],
        [
            "Mein Unternehmenskonto (ELSTER-Organisationszertifikat), then the SV-Meldeportal",
            "Mein Unternehmenskonto (ELSTER-Organisationszertifikat), dann das SV-Meldeportal",
        ],
        [
            "prepares every report as a sheet to type in",
            "bereitet jede Meldung als Blatt zum Abtippen vor",
        ],
        [
            "Registration needs the ELSTER-Organisationszertifikat and the Betriebsnummer and ends with a release code sent by post; plan for the lead time. Fee for one Betriebsnummer: 36 euro net for 36 months. The portal may be filled by hand only.",
            "Die Registrierung braucht das ELSTER-Organisationszertifikat und die Betriebsnummer und endet mit einem Freischaltcode per Post; plane die Vorlaufzeit ein. Nutzungsentgelt für eine Betriebsnummer: 36 Euro netto für 36 Monate. Das Portal darf nur von Hand befüllt werden.",
        ],
        None,
    ),
    (
        "statusfeststellung",
        [
            "Statusfeststellung of the Geschäftsführer",
            "Statusfeststellung des Geschäftsführers",
        ],
        [
            "Deutsche Rentenversicherung, Clearingstelle (§ 7a SGB IV)",
            "Deutsche Rentenversicherung, Clearingstelle (§ 7a SGB IV)",
        ],
        [
            "keeps the status with its source on the person",
            "führt den Status mit seiner Quelle an der Person",
        ],
        [
            "The Bescheid settles whether the Geschäftsführer is a Beschäftigter; until then the status rests on your own statement.",
            "Der Bescheid klärt, ob der Geschäftsführer Beschäftigter ist; bis dahin beruht der Status auf deiner eigenen Angabe.",
        ],
        None,
    ),
    (
        "lastschriftmandat",
        [
            "Direct debit mandate for the contributions",
            "Lastschriftmandat für die Beiträge",
        ],
        [
            "your Einzugsstelle (Krankenkasse or Minijob-Zentrale)",
            "deine Einzugsstelle (Krankenkasse oder Minijob-Zentrale)",
        ],
        [
            "leaves the contributions out of the transfer file once the mandate is recorded",
            "lässt die Beiträge aus der Überweisungsdatei, sobald das Mandat vermerkt ist",
        ],
        [
            "Record a Krankenkasse's mandate with the Krankenkasse; the answer minijob_zentrale records the mandate of the Minijob-Zentrale in the settings.",
            "Das Mandat einer Krankenkasse trägst du bei der Krankenkasse ein; die Antwort minijob_zentrale vermerkt das Mandat der Minijob-Zentrale in den Einstellungen.",
        ],
        Some("minijob_lastschriftmandat"),
    ),
];

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChecklistPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Step {
    pub step: String,
    pub title: String,
    /// Always the person: the product does none of these steps.
    pub who: String,
    pub r#where: String,
    pub prepared: String,
    pub note: String,
    pub done: bool,
    /// The value it yielded (a number), when recorded.
    pub value: Option<String>,
    /// The payroll setting the value lands in.
    pub setting: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Checklist {
    pub steps: Vec<Step>,
}

async fn zustand(ctx: &mut Ctx, b: Uuid, schritt: &str) -> Result<Option<(bool, Option<String>)>, Error> {
    Ok(sqlx::query_as(
        "select erledigt, wert from lohn_checkliste where betrieb_id = $1 and schritt = $2 order by angelegt_am desc limit 1",
    )
    .bind(b)
    .bind(schritt)
    .fetch_optional(ctx.db())
    .await?)
}

pub struct ChecklistQuery;

impl Command for ChecklistQuery {
    const NAME: &'static str = "payroll.checklist";
    const DESCRIPTION: &'static str = "The guided steps before the first report to the Sozialversicherung (Unfallversicherung, Betriebsnummer, registration in the SV-Meldeportal, Statusfeststellung of a Geschäftsführer, direct debit mandate): who does each, where, what the product prepared, and its recorded state.";
    const KIND: Kind = Kind::Query;
    type Payload = ChecklistPayload;
    type Output = Checklist;
    async fn handle(p: ChecklistPayload, ctx: &mut Ctx) -> Result<Checklist, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let gf: bool = sqlx::query_scalar(
            "select exists(select 1 from arbeitnehmer a join lateral (select daten from arbeitnehmer_stand
               where arbeitnehmer_id = a.id order by gueltig_ab desc, nr desc limit 1) s on true
               where a.betrieb_id = $1 and s.daten->>'kind' = 'geschaeftsfuehrer')",
        )
        .bind(b)
        .fetch_one(ctx.db())
        .await?;
        let i = usize::from(matches!(ctx.sprache, Sprache::De));
        let mut steps = vec![];
        for (k, title, wo, prepared, note, setting) in SCHRITTE {
            if k == "statusfeststellung" && !gf {
                continue;
            }
            let z = zustand(ctx, b, k).await?;
            steps.push(Step {
                step: k.into(),
                title: title[i].into(),
                who: ctx.sprache.pick("you, by hand", "machst du von Hand").into(),
                r#where: wo[i].into(),
                prepared: prepared[i].into(),
                note: note[i].into(),
                done: z.as_ref().is_some_and(|z| z.0),
                value: z.and_then(|z| z.1),
                setting: setting.map(String::from),
            });
        }
        Ok(Checklist { steps })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordStepPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub step: String,
    pub done: bool,
    /// The number the step yielded (Unternehmensnummer, Betriebsnummer) or, for the mandate,
    /// `minijob_zentrale`; it lands in the payroll settings.
    #[serde(default)]
    pub value: Option<String>,
}

pub struct RecordStep;

impl Command for RecordStep {
    const NAME: &'static str = "payroll.record_checklist_step";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Record the state of a step of the payroll checklist (done or open again) with the number it yielded; the number lands in the payroll settings (Unternehmensnummer of the Unfallversicherung, Betriebsnummer, mandate of the Minijob-Zentrale) from today.";
    type Payload = RecordStepPayload;
    type Output = Ok_;
    async fn handle(p: RecordStepPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let Some((_, _, _, _, _, setting)) = SCHRITTE.iter().find(|s| s.0 == p.step) else {
            return Err(Error::new(
                Code::Validation,
                format!("{} is no step of the payroll checklist", p.step),
            )
            .de(format!("{} ist kein Schritt der Lohn-Checkliste.", p.step)));
        };
        let wert = p.value.as_deref().map(str::trim).filter(|v| !v.is_empty());
        if let (Some(feld), Some(w), true) = (setting, wert, p.done) {
            let neu = match *feld {
                "betriebsnummer" if !(w.len() == 8 && w.bytes().all(|c| c.is_ascii_digit())) => {
                    return Err(Error::new(Code::Validation, "the Betriebsnummer has eight digits")
                        .de("Die Betriebsnummer hat acht Ziffern."));
                }
                "minijob_lastschriftmandat" if w != "minijob_zentrale" => {
                    return Err(Error::new(Code::Validation, "the mandate of a Krankenkasse is recorded with the Krankenkasse; give minijob_zentrale or no value")
                        .de("Das Mandat einer Krankenkasse trägst du bei der Krankenkasse ein; gib minijob_zentrale oder keinen Wert an."));
                }
                "minijob_lastschriftmandat" => Value::Bool(true),
                _ => Value::String(w.into()),
            };
            einstellung_setzen(ctx, b, feld, neu).await?;
        }
        sqlx::query(
            "insert into lohn_checkliste (mandant_id, id, betrieb_id, schritt, erledigt, wert, actor, angelegt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(b)
        .bind(&p.step)
        .bind(p.done)
        .bind(wert)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Ok_ { ok: true })
    }
}

/// A new state of the payroll settings with one field changed, valid from today (or the day after
/// the newest state, which holds one state per day).
async fn einstellung_setzen(ctx: &mut Ctx, b: Uuid, feld: &str, wert: Value) -> Result<(), Error> {
    let r: Option<(NaiveDate, Value)> = sqlx::query_as(
        "select gueltig_ab, daten from lohn_einstellung where betrieb_id = $1 order by gueltig_ab desc limit 1",
    )
    .bind(b)
    .fetch_optional(ctx.db())
    .await?;
    let Some((ab, mut daten)) = r else {
        return Err(
            Error::new(Code::Validation, "the payroll settings of the Betrieb are missing")
                .de("Die Lohneinstellungen des Betriebs fehlen.")
                .next("Set them with payroll.set_settings (Land, Umlage U1), then record the step.")
                .next_de("Lohneinstellungen setzen (Land, Umlage U1), dann den Schritt vermerken"),
        );
    };
    daten[feld] = wert;
    let heute = ctx.heute();
    let neu_ab = if ab >= heute {
        ab.succ_opt().unwrap_or(ab)
    } else {
        heute
    };
    sqlx::query("insert into lohn_einstellung (mandant_id, betrieb_id, gueltig_ab, daten, angelegt_am) values ($1, $2, $3, $4, $5)")
        .bind(ctx.target.id())
        .bind(b)
        .bind(neu_ab)
        .bind(daten)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    Ok(())
}
