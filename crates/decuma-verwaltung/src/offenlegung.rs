//! Around the Jahresabschluss as pure functions over `verwaltung offenlegung` (kb
//! verwaltung/offenlegung-feststellung-transparenzregister.md): what is disclosed or deposited by
//! size class, the order aufgestellt, festgestellt, offengelegt, the Ordnungsgeld after an
//! Androhung with its costs, the wirtschaftlich Berechtigten of direct holdings.

use chrono::{Days, NaiveDate};
use decuma_commands::{Code, Error};
use decuma_core::Betrag;
use serde::Serialize;

use crate::zahlung::Werte;

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Umfang {
    pub bestandteile: Vec<String>,
    /// Hinterlegung instead of publication (§ 326 Abs. 2 HGB), with the notice on the criteria.
    pub hinterlegung_waehlbar: bool,
    pub gewinn_und_verlustrechnung: bool,
}

/// What a Kleinst or small company files (§§ 325, 326 HGB); none for the others (not covered).
pub fn umfang(groessenklasse: &str) -> Option<Umfang> {
    match groessenklasse {
        "kleinst" => Some(Umfang {
            bestandteile: vec!["Bilanz".into()],
            hinterlegung_waehlbar: true,
            gewinn_und_verlustrechnung: false,
        }),
        "klein" => Some(Umfang {
            bestandteile: vec![
                "Bilanz".into(),
                "Anhang ohne die Angaben zur Gewinn- und Verlustrechnung".into(),
            ],
            hinterlegung_waehlbar: false,
            gewinn_und_verlustrechnung: false,
        }),
        _ => None,
    }
}

/// The disclosure follows the Feststellung (§ 325 Abs. 1 Satz 1 Nr. 1 HGB; § 46 Nr. 1 GmbHG).
pub fn offenlegung_pruefen(festgestellt: bool) -> Result<(), Error> {
    if festgestellt {
        return Ok(());
    }
    Err(Error::new(
        Code::Conflict,
        "the Jahresabschluss is not adopted yet; it is disclosed after the Feststellung",
    )
    .de("Der Jahresabschluss ist noch nicht festgestellt; offengelegt wird erst danach.")
    .next("Record the Feststellungsbeschluss first.")
    .next_de("Feststellungsbeschluss erfassen"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Erfuellt {
    /// Within the six weeks after the Androhung arrived.
    InDerNachfrist,
    /// Later, before the decision: deposited (Kleinst) or published.
    Hinterlegt,
    Veroeffentlicht,
    Nicht,
}

/// The Ordnungsgeld after an Androhung of `angedroht` (§ 335 Abs. 4 HGB): none within the six
/// weeks, the reduced amounts after them, the threatened one when not fulfilled.
pub fn ordnungsgeld(w: &Werte, angedroht: Betrag, groessenklasse: &str, e: Erfuellt) -> Betrag {
    let herab = |k: &str| w.betrag(k).min(angedroht);
    match (e, groessenklasse) {
        (Erfuellt::InDerNachfrist, _) => Betrag::ZERO,
        (Erfuellt::Hinterlegt, "kleinst") => herab("herabgesetzt_kleinst_hinterlegt"),
        (Erfuellt::Hinterlegt | Erfuellt::Veroeffentlicht, "kleinst" | "klein") => herab("herabgesetzt_klein"),
        (Erfuellt::Hinterlegt | Erfuellt::Veroeffentlicht, _) => herab("herabgesetzt_uebrige"),
        (Erfuellt::Nicht, _) => angedroht,
    }
}

/// The costs of the procedure: (fee plus service, after a reminder).
pub fn kosten(w: &Werte) -> (Betrag, Betrag) {
    let k = w.betrag("kosten_gebuehr") + w.betrag("kosten_zustellung");
    (k, k + w.betrag("kosten_mahngebuehr"))
}

/// The last day of the six weeks from the Androhung's arrival, unshifted (whether a weekend moves
/// it is not settled: the earlier day).
pub fn nachfrist(w: &Werte, zugang: NaiveDate) -> NaiveDate {
    zugang + Days::new(7 * u64::from(w.ganz("nachfrist_wochen")))
}

/// The natural persons holding directly more than the share of § 3 Abs. 2 GwG. Indirect holdings,
/// voting agreements and trusts are never derived.
pub fn wirtschaftlich_berechtigte<'a>(w: &Werte, anteile: &'a [(String, Betrag)]) -> Vec<&'a str> {
    let ab = w.betrag("wirtschaftlich_berechtigt_ab_prozent");
    anteile
        .iter()
        .filter(|(_, p)| *p > ab)
        .map(|(n, _)| n.as_str())
        .collect()
}
