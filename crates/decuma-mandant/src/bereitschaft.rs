//! Readiness: per filing, which master data it still needs. Each requirement cites its primary
//! source; a requirement without one is not built.
//!
//! Umsatzsteuer-Voranmeldung:
//! - Steuernummer: a field of the official form USt 1 A (BMF, Vordruckmuster für das
//!   Umsatzsteuer-Voranmeldungsverfahren 2026, BMF-Schreiben vom 29.12.2025).
//! - Finanzamt: the Voranmeldung goes to the competent Finanzamt (§ 21 Abs. 1 AO,
//!   https://www.gesetze-im-internet.de/ao_1977/__21.html, retrieved 2026-11-22), and its deadline moves by the public
//!   holidays at its seat (§ 108 Abs. 3 AO, https://www.gesetze-im-internet.de/ao_1977/__108.html).
//! - Besteuerungsart valid today: the tax arises with the period of the performance (soll) or of
//!   the payment (ist), § 13 Abs. 1 Nr. 1 and § 20 UStG
//!   (https://www.gesetze-im-internet.de/ustg_1980/__13.html, .../__20.html).
//! - Voranmeldungszeitraum valid today: Kalendermonat or Kalendervierteljahr, or befreit by the
//!   Finanzamt, § 18 Abs. 2 UStG (https://www.gesetze-im-internet.de/ustg_1980/__18.html).
//!
//! The other sources retrieved 2026-11-11.
//!
//! Jahresabschluss of a Kapitalgesellschaft (GmbH, UG): its heading states Firma, Sitz,
//! Registergericht and Handelsregisternummer (§ 264 Abs. 1a HGB,
//! https://www.gesetze-im-internet.de/hgb/__264.html, retrieved 2026-11-24; kb
//! jahresabschluss/bestandteile-und-fristen.md). Firma is the name the Mandant has; the Sitz is not
//! master data here yet, so only Registergericht and Registernummer are checked.
//!
//! Who files a Voranmeldung at all (kb umsatzsteuer/wer-muss-eine-voranmeldung-abgeben.md and
//! umsatzsteuer/kleinunternehmer-19-ustg.md, section "Erklärungspflichten des Kleinunternehmers"):
//! - The Unternehmer files (§ 18 Abs. 1 Satz 1 UStG); a Mandant without a Betrieb records no
//!   gewerbliche or berufliche Tätigkeit here (§ 2 Abs. 1 UStG,
//!   https://www.gesetze-im-internet.de/ustg_1980/__2.html, retrieved 2026-11-23): no Voranmeldung,
//!   with the exceptions named in the text (§ 14c Abs. 2, § 18 Abs. 4b UStG; a juristische Person
//!   under § 18 Abs. 4a UStG, kb table "Pflicht je Art von Mandant").
//! - A Kleinunternehmer (§ 19 Abs. 1 Satz 2 UStG, https://www.gesetze-im-internet.de/ustg_1980/__19.html,
//!   retrieved 2026-11-23) files none for his own turnover, except for the periods in which he owes
//!   tax under § 13b Abs. 5 UStG or for an innergemeinschaftlicher Erwerb (§ 18 Abs. 4a UStG). Both
//!   are detected from the Journal: lines with a Steuerschlüssel whose rule data mark
//!   `erklaerung_auch_kleinunternehmer` (the reverse-charge and Erwerb keys).
//!
//! Open points, not built: the filing route of tax under § 14c Abs. 1 UStG on an invoice of a
//! Kleinunternehmer ([nicht verifiziert] in the kb, StB-Frage); the monthly duty in 2027 for a
//! business started in 2026 (§ 18 Abs. 2 Satz 4 and 6 UStG, application by the administration
//! [nicht verifiziert]); § 25b Abs. 2 UStG (no Steuerschlüssel for the Dreiecksgeschäft yet); a
//! request of the Finanzamt (§ 149 Abs. 1 Satz 2 AO) and the turnover limits of § 19 Abs. 1 UStG
//! (the Kleinunternehmer status is master data the person sets).

use decuma_commands::{Command, Ctx, Error, Kind};
use serde::Serialize;
use serde_json::Value;

use crate::mandant::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct Fehlend {
    /// steuernummer, finanzamt, besteuerungsart, voranmeldungszeitraum, registergericht or registernummer.
    pub feld: String,
    /// What is missing and why the filing needs it, in the caller's language.
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bereitschaft {
    /// The filing: umsatzsteuer_voranmeldung (always first) or jahresabschluss.
    pub meldung: String,
    /// Whether the Mandant files it at all.
    #[serde(rename = "to_file", alias = "abzugeben")]
    pub abzugeben: bool,
    /// Why it is or is not filed, where that is not the plain rule; one sentence.
    #[serde(rename = "reason")]
    pub grund: Option<String>,
    #[serde(rename = "ready")]
    pub bereit: bool,
    #[serde(rename = "missing")]
    pub fehlend: Vec<Fehlend>,
    /// One sentence: the first missing value, or that nothing is missing.
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
    /// The Command that takes the first missing value.
    pub next_command: Option<String>,
}

/// (field, missing text en, de, next step en, de)
const VORANMELDUNG: [(&str, &str, &str, &str, &str); 4] = [
    (
        "steuernummer",
        "The Steuernummer is missing; the Voranmeldung is filed under it.",
        "Die Steuernummer fehlt; unter ihr wird die Voranmeldung abgegeben.",
        "Enter the Steuernummer (master_data.set).",
        "Trag die Steuernummer ein.",
    ),
    (
        "finanzamt",
        "The Finanzamt is missing; the Voranmeldung goes to it, and its seat decides the holidays of the deadline.",
        "Das Finanzamt fehlt; an es geht die Voranmeldung, und sein Sitz bestimmt die Feiertage der Frist.",
        "Enter the Finanzamt (master_data.set).",
        "Trag das Finanzamt ein.",
    ),
    (
        "besteuerungsart",
        "The Besteuerungsart (soll or ist) for today is missing; it decides in which period a sale counts.",
        "Die Besteuerungsart (Soll oder Ist) für heute fehlt; sie bestimmt, in welchem Zeitraum ein Umsatz zählt.",
        "Choose the Besteuerungsart (master_data.set_from).",
        "Wähle die Besteuerungsart.",
    ),
    (
        "voranmeldungszeitraum",
        "The Voranmeldungszeitraum (month or quarter) for today is missing; it decides which period you file for.",
        "Der Voranmeldungszeitraum (Monat oder Quartal) für heute fehlt; er bestimmt, für welchen Zeitraum du anmeldest.",
        "Choose the Voranmeldungszeitraum (master_data.set_from).",
        "Wähle den Voranmeldungszeitraum.",
    ),
];

/// (field, missing text en, de, next step en, de)
const JAHRESABSCHLUSS: [(&str, &str, &str, &str, &str); 2] = [
    (
        "registergericht",
        "The Registergericht is missing; the Jahresabschluss names it in its heading (§ 264 Abs. 1a HGB).",
        "Das Registergericht fehlt; der Jahresabschluss nennt es in seinem Kopf (§ 264 Abs. 1a HGB).",
        "Enter the Registergericht (master_data.set).",
        "Trag das Registergericht ein.",
    ),
    (
        "registernummer",
        "The Registernummer is missing; the Jahresabschluss names it in its heading (§ 264 Abs. 1a HGB).",
        "Die Registernummer fehlt; der Jahresabschluss nennt sie in seinem Kopf (§ 264 Abs. 1a HGB).",
        "Enter the Registernummer (master_data.set).",
        "Trag die Registernummer ein.",
    ),
];

/// The readiness of the Jahresabschluss of a Kapitalgesellschaft; none for other Mandanten.
async fn jahresabschluss(ctx: &mut Ctx) -> Result<Option<Bereitschaft>, Error> {
    let (rechtsform, gericht, nummer): (Option<String>, Option<String>, Option<String>) =
        sqlx::query_as("select rechtsform, registergericht, registernummer from mandant where mandant_id = $1")
            .bind(ctx.target.id())
            .fetch_one(ctx.db())
            .await?;
    if !rechtsform
        .as_deref()
        .and_then(decuma_core::Rechtsform::parse)
        .is_some_and(decuma_core::Rechtsform::kapitalgesellschaft)
    {
        return Ok(None);
    }
    let leer = |x: &Option<String>| x.as_deref().is_none_or(|x| x.trim().is_empty());
    let s = ctx.sprache;
    let fehlt: Vec<_> = JAHRESABSCHLUSS
        .iter()
        .filter(|(f, ..)| leer(if *f == "registergericht" { &gericht } else { &nummer }))
        .collect();
    Ok(Some(Bereitschaft {
        next_command: fehlt
            .first()
            .and_then(|(_, _, _, en, _)| decuma_commands::named_command(en))
            .map(Into::into),
        meldung: "jahresabschluss".into(),
        abzugeben: true,
        grund: None,
        bereit: fehlt.is_empty(),
        naechster_schritt: fehlt
            .first()
            .map_or(
                s.pick(
                    "Nothing is missing for the Jahresabschluss.",
                    "Für den Jahresabschluss fehlt nichts.",
                ),
                |(_, _, _, en, de)| s.pick(en, de),
            )
            .into(),
        fehlend: fehlt
            .iter()
            .map(|(feld, en, de, ..)| Fehlend {
                feld: (*feld).into(),
                text: s.pick(en, de).into(),
            })
            .collect(),
    }))
}

pub struct Abfrage;

impl Command for Abfrage {
    const NAME: &'static str = "mandant.readiness";
    const DESCRIPTION: &'static str = "Per filing, which master data it still needs and the one next step (Umsatzsteuer-Voranmeldung first; the Jahresabschluss of a GmbH or UG).";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Bereitschaft>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Bereitschaft>, Error> {
        let mut r = vec![voranmeldung(ctx).await?];
        r.extend(jahresabschluss(ctx).await?);
        Ok(r)
    }
}

async fn voranmeldung(ctx: &mut Ctx) -> Result<Bereitschaft, Error> {
    let (steuernummer, finanzamt, mandantenart): (Option<String>, Option<String>, String) =
        sqlx::query_as("select steuernummer, finanzamt, mandantenart from mandant where mandant_id = $1")
            .bind(ctx.target.id())
            .fetch_one(ctx.db())
            .await?;
    let heute: Vec<(String, Value)> = sqlx::query_as(
            "select distinct on (feld) feld, wert from stammdaten_stand where gueltig_ab <= $1 order by feld, gueltig_ab desc",
        )
        .bind(ctx.heute())
        .fetch_all(ctx.db())
        .await?;
    let s = ctx.sprache;
    let betriebe: i64 = sqlx::query_scalar("select count(*) from betrieb")
        .fetch_one(ctx.db())
        .await?;
    let klein = heute
        .iter()
        .any(|(k, v)| k == "kleinunternehmer" && v.as_bool() == Some(true));
    let mut grund = None;
    if betriebe == 0 && mandantenart == "juristische_person" {
        grund = Some(s.pick(
                "Without a Betrieb no business activity is recorded here. As a juristische Person you still file a Voranmeldung for the periods in which you owe tax as recipient of a service (§ 13b Abs. 5 UStG) or for an innergemeinschaftlicher Erwerb (§ 18 Abs. 4a UStG); without a Journal Decuma cannot see that.",
                "Ohne Betrieb ist hier keine unternehmerische Tätigkeit erfasst. Als juristische Person gibst du trotzdem eine Voranmeldung für die Zeiträume ab, in denen du Steuer als Leistungsempfänger (§ 13b Abs. 5 UStG) oder für einen innergemeinschaftlichen Erwerb schuldest (§ 18 Abs. 4a UStG); ohne Journal erkennt Decuma das nicht.",
            ));
    } else if betriebe == 0 {
        grund = Some(s.pick(
                "Without a Betrieb no business activity is recorded here; who is no Unternehmer (§ 2 Abs. 1 UStG) files no Voranmeldung. Whether an exception applies, such as tax stated on an invoice without right (§ 14c Abs. 2 UStG), depends on your case. Decuma does not decide that. If you work self-employed, add your Betrieb in the Konto under Betriebe.",
                "Ohne Betrieb ist hier keine unternehmerische Tätigkeit erfasst; wer kein Unternehmer ist (§ 2 Abs. 1 UStG), gibt keine Voranmeldung ab. Ob eine Ausnahme wie ein unberechtigter Steuerausweis (§ 14c Abs. 2 UStG) vorliegt, hängt von deinem Fall ab. Decuma entscheidet das nicht. Bist du selbständig tätig, lege deinen Betrieb im Konto unter Betriebe an.",
            ));
    } else if klein {
        // Only lines since the Kleinunternehmer status began count (§ 18 Abs. 4a Satz 2 UStG:
        // only the periods in which such tax is to be declared).
        let ausnahme: bool = sqlx::query_scalar(
            "select exists(select 1 from buchungszeile z where z.meldedatum >= (
                   select max(gueltig_ab) from stammdaten_stand where feld = 'kleinunternehmer' and gueltig_ab <= $1)
                 and z.steuerschluessel in (
                   select e->>'schluessel' from regelwerk_version r, jsonb_array_elements(r.inhalt) e
                   where r.art = 'steuerschluessel' and (e->>'erklaerung_auch_kleinunternehmer')::boolean))",
        )
        .bind(ctx.heute())
        .fetch_one(ctx.db())
        .await?;
        if !ausnahme {
            grund = Some(s.pick(
                "As a Kleinunternehmer you file no Voranmeldung for your own turnover.",
                "Als Kleinunternehmer gibst du für deine eigenen Umsätze keine Voranmeldung ab.",
            ));
        } else {
            let g = s.pick(
                    "As a Kleinunternehmer you file a Voranmeldung only for the periods in which you owe tax as recipient of a service (§ 13b) or for an innergemeinschaftlicher Erwerb; your Journal has such Buchungen.",
                    "Als Kleinunternehmer gibst du eine Voranmeldung nur für die Zeiträume ab, in denen du Steuer als Leistungsempfänger (§ 13b) oder für einen innergemeinschaftlichen Erwerb schuldest; dein Journal enthält solche Buchungen.",
                );
            return Ok(bereitschaft(Some(g.into()), &steuernummer, &finanzamt, &heute, s));
        }
    }
    if let Some(g) = grund {
        return Ok(Bereitschaft {
            meldung: "umsatzsteuer_voranmeldung".into(),
            abzugeben: false,
            grund: Some(g.into()),
            bereit: false,
            fehlend: vec![],
            naechster_schritt: g.into(),
            next_command: None,
        });
    }
    Ok(bereitschaft(None, &steuernummer, &finanzamt, &heute, s))
}

/// The readiness of a Mandant that files: what master data is missing.
fn bereitschaft(
    grund: Option<String>,
    steuernummer: &Option<String>,
    finanzamt: &Option<String>,
    heute: &[(String, Value)],
    s: decuma_commands::Sprache,
) -> Bereitschaft {
    let gesetzt = |feld: &str| match feld {
        "steuernummer" => steuernummer.as_deref().is_some_and(|s| !s.trim().is_empty()),
        "finanzamt" => finanzamt.as_deref().is_some_and(|s| !s.trim().is_empty()),
        f => heute.iter().any(|(k, v)| k == f && !v.is_null()),
    };
    let fehlt: Vec<_> = VORANMELDUNG.iter().filter(|(f, ..)| !gesetzt(f)).collect();
    let naechster_schritt = fehlt.first().map_or(
        s.pick(
            "Nothing is missing for the Umsatzsteuer-Voranmeldung.",
            "Für die Umsatzsteuer-Voranmeldung fehlt nichts.",
        ),
        |(_, _, _, en, de)| s.pick(en, de),
    );
    let next_command = fehlt
        .first()
        .and_then(|(_, _, _, en, _)| decuma_commands::named_command(en))
        .map(Into::into);
    Bereitschaft {
        next_command,
        meldung: "umsatzsteuer_voranmeldung".into(),
        abzugeben: true,
        grund,
        bereit: fehlt.is_empty(),
        naechster_schritt: naechster_schritt.into(),
        fehlend: fehlt
            .iter()
            .map(|(feld, en, de, ..)| Fehlend {
                feld: (*feld).into(),
                text: s.pick(en, de).into(),
            })
            .collect(),
    }
}
