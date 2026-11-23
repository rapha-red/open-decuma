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

use decuma_commands::{Command, Ctx, Error, Kind};
use serde::Serialize;
use serde_json::Value;

use crate::mandant::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct Fehlend {
    /// steuernummer, finanzamt, besteuerungsart or voranmeldungszeitraum.
    pub feld: String,
    /// What is missing and why the filing needs it, in the caller's language.
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bereitschaft {
    /// The filing: umsatzsteuer_voranmeldung.
    pub meldung: String,
    pub bereit: bool,
    pub fehlend: Vec<Fehlend>,
    /// One sentence: the first missing value, or that nothing is missing.
    pub naechster_schritt: String,
}

/// (field, missing text en, de, next step en, de)
const VORANMELDUNG: [(&str, &str, &str, &str, &str); 4] = [
    (
        "steuernummer",
        "The Steuernummer is missing; the Voranmeldung is filed under it.",
        "Die Steuernummer fehlt; unter ihr wird die Voranmeldung abgegeben.",
        "Enter the Steuernummer.",
        "Trag die Steuernummer ein.",
    ),
    (
        "finanzamt",
        "The Finanzamt is missing; the Voranmeldung goes to it, and its seat decides the holidays of the deadline.",
        "Das Finanzamt fehlt; an es geht die Voranmeldung, und sein Sitz bestimmt die Feiertage der Frist.",
        "Enter the Finanzamt.",
        "Trag das Finanzamt ein.",
    ),
    (
        "besteuerungsart",
        "The Besteuerungsart (soll or ist) for today is missing; it decides in which period a sale counts.",
        "Die Besteuerungsart (Soll oder Ist) für heute fehlt; sie bestimmt, in welchem Zeitraum ein Umsatz zählt.",
        "Choose the Besteuerungsart.",
        "Wähle die Besteuerungsart.",
    ),
    (
        "voranmeldungszeitraum",
        "The Voranmeldungszeitraum (month or quarter) for today is missing; it decides which period you file for.",
        "Der Voranmeldungszeitraum (Monat oder Quartal) für heute fehlt; er bestimmt, für welchen Zeitraum du anmeldest.",
        "Choose the Voranmeldungszeitraum.",
        "Wähle den Voranmeldungszeitraum.",
    ),
];

pub struct Abfrage;

impl Command for Abfrage {
    const NAME: &'static str = "mandant.bereitschaft";
    const DESCRIPTION: &'static str =
        "Per filing, which master data it still needs and the one next step (Umsatzsteuer-Voranmeldung).";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Bereitschaft>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Bereitschaft>, Error> {
        let (steuernummer, finanzamt): (Option<String>, Option<String>) =
            sqlx::query_as("select steuernummer, finanzamt from mandant where mandant_id = $1")
                .bind(ctx.target.id())
                .fetch_one(ctx.db())
                .await?;
        let heute: Vec<(String, Value)> = sqlx::query_as(
            "select distinct on (feld) feld, wert from stammdaten_verlauf where gueltig_ab <= $1 order by feld, gueltig_ab desc",
        )
        .bind(ctx.now.date_naive())
        .fetch_all(ctx.db())
        .await?;
        let gesetzt = |feld: &str| match feld {
            "steuernummer" => steuernummer.as_deref().is_some_and(|s| !s.trim().is_empty()),
            "finanzamt" => finanzamt.as_deref().is_some_and(|s| !s.trim().is_empty()),
            f => heute.iter().any(|(k, v)| k == f && !v.is_null()),
        };
        let s = ctx.sprache;
        let fehlt: Vec<_> = VORANMELDUNG.iter().filter(|(f, ..)| !gesetzt(f)).collect();
        let naechster_schritt = fehlt.first().map_or(
            s.pick(
                "Nothing is missing for the Umsatzsteuer-Voranmeldung.",
                "Für die Umsatzsteuer-Voranmeldung fehlt nichts.",
            ),
            |(_, _, _, en, de)| s.pick(en, de),
        );
        Ok(vec![Bereitschaft {
            meldung: "umsatzsteuer_voranmeldung".into(),
            bereit: fehlt.is_empty(),
            naechster_schritt: naechster_schritt.into(),
            fehlend: fehlt
                .iter()
                .map(|(feld, en, de, ..)| Fehlend {
                    feld: (*feld).into(),
                    text: s.pick(en, de).into(),
                })
                .collect(),
        }])
    }
}
