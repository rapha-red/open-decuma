//! Entry or exit inside a month (kb lohn/teilmonat-eintritt-und-austritt.md): the contributions
//! follow the Sozialversicherungstage (`sv::sv_tage`, `sv::grenze`); the Lohnsteuer of the days
//! rests on four open points of the kb, each refused by its own check until the rule data settle it.

use decuma_commands::Error;

use crate::werte::Werte;

#[derive(Clone, Copy, Debug)]
pub enum Fall {
    /// How the days of the Lohnsteuer are counted (R 39b.5 Abs. 2 LStR).
    Lohnsteuertage,
    /// How the Tageslohn is rounded (§ 39b Abs. 2 Satz 10 EStG).
    Tageslohn,
    /// Kirchensteuer per day or on the sum.
    KirchensteuerJeTag,
    /// A daily Freibetrag from a monthly one (R 39b.5 Abs. 3 LStR).
    Tagesfreibetrag,
}

pub fn pruefen(w: &Werte, f: &Fall) -> Result<(), Error> {
    let (k, was_en, was_de) = match f {
        Fall::Lohnsteuertage => (
            "lohnsteuer.teilmonat_tage",
            "the days of the Lohnsteuer",
            "die Tage der Lohnsteuer",
        ),
        Fall::Tageslohn => (
            "lohnsteuer.teilmonat_tageslohn_rundung",
            "the daily wage",
            "der Tageslohn",
        ),
        Fall::KirchensteuerJeTag => (
            "kirchensteuer.teilmonat_je_tag",
            "the Kirchensteuer of the days",
            "die Kirchensteuer der Tage",
        ),
        Fall::Tagesfreibetrag => (
            "lohnsteuer.teilmonat_tagesfreibetrag",
            "a daily Freibetrag",
            "ein Tagesfreibetrag",
        ),
    };
    w.offen(
        k,
        &format!("Entry or exit inside a month is not settled yet: {was_en} cannot be computed."),
        &format!("Eintritt oder Austritt im Lauf des Monats wird noch nicht abgerechnet: {was_de} lässt sich nicht berechnen."),
    )
}

/// All checks of a partial month, in the order a run needs them.
pub fn alle(w: &Werte, freibetrag: bool, kirchensteuer: bool) -> Result<(), Error> {
    pruefen(w, &Fall::Lohnsteuertage)?;
    pruefen(w, &Fall::Tageslohn)?;
    if kirchensteuer {
        pruefen(w, &Fall::KirchensteuerJeTag)?;
    }
    if freibetrag {
        pruefen(w, &Fall::Tagesfreibetrag)?;
    }
    Ok(())
}
