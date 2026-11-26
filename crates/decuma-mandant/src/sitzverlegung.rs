//! The move of seat or management of a Körperschaft (§ 137 AO; kb verwaltung/antraege-ueber-elster.md,
//! "Verlegung von Sitz oder Geschäftsleitung einer GmbH"): two events, each with its own one-month
//! Frist (the day the management works at the new place, § 10 AO; the day the new seat is entered in
//! the Handelsregister, § 11 AO with § 54 Abs. 3 GmbHG). The shareholders' resolution starts none.
//! Pure; `stammdaten.setzen` records the days, `antrag.vorbereiten` (formular adresse) drafts the notice.

use chrono::{Months, NaiveDate};
use decuma_commands::{Code, Error};
use serde::{Deserialize, Serialize};

/// The days of a move as given in `stammdaten.setzen`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sitzverlegung {
    /// The day the Gesellschafter resolved to move the seat. It starts no Frist: the change of the
    /// Gesellschaftsvertrag takes effect only with its entry (§ 54 Abs. 3 GmbHG).
    #[serde(default)]
    pub beschlossen_am: Option<NaiveDate>,
    /// The day the management actually works at the new Anschrift (§ 10 AO).
    #[serde(default)]
    pub geschaeftsleitung_verlegt_am: Option<NaiveDate>,
    /// The day the new seat was entered in the Handelsregister.
    #[serde(default)]
    pub sitz_eingetragen_am: Option<NaiveDate>,
    /// The new seat (town) as in the Gesellschaftsvertrag.
    #[serde(default)]
    pub neuer_sitz: Option<String>,
    /// The Finanzamt at the new place of management, when known.
    #[serde(default)]
    pub neues_finanzamt: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Ereignis {
    Geschaeftsleitung,
    Sitz,
    /// Both on the same day: one Frist.
    Beide,
}

impl Ereignis {
    pub fn name(self) -> &'static str {
        match self {
            Ereignis::Geschaeftsleitung => "Verlegung der Geschäftsleitung",
            Ereignis::Sitz => "Verlegung des Sitzes",
            Ereignis::Beide => "Verlegung von Geschäftsleitung und Sitz",
        }
    }
    /// The events it reports (`geschaeftsleitung`, `sitz`).
    pub fn teile(self) -> &'static [&'static str] {
        match self {
            Ereignis::Geschaeftsleitung => &["geschaeftsleitung"],
            Ereignis::Sitz => &["sitz"],
            Ereignis::Beide => &["geschaeftsleitung", "sitz"],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frist {
    pub ereignis: Ereignis,
    pub am: NaiveDate,
    pub bis: NaiveDate,
}

/// One Frist per event day (§ 137 Abs. 2 AO, § 108 Abs. 1 AO with §§ 187, 188 BGB), moved by
/// `verschieben` (§ 108 Abs. 3 AO), the earlier first. Only the resolution known: refused with the
/// question for the day of the move or of the entry.
pub fn fristen(v: &Sitzverlegung, verschieben: impl Fn(NaiveDate) -> NaiveDate) -> Result<Vec<Frist>, Error> {
    let f = |ereignis, am: NaiveDate| Frist {
        ereignis,
        am,
        bis: verschieben(am + Months::new(1)),
    };
    let mut out = match (v.geschaeftsleitung_verlegt_am, v.sitz_eingetragen_am) {
        (Some(g), Some(s)) if g == s => vec![f(Ereignis::Beide, g)],
        (g, s) => g
            .map(|g| f(Ereignis::Geschaeftsleitung, g))
            .into_iter()
            .chain(s.map(|s| f(Ereignis::Sitz, s)))
            .collect(),
    };
    if out.is_empty() && v.beschlossen_am.is_some() {
        return Err(Error::new(
            Code::Validation,
            "the resolution to move the seat takes effect only with its entry in the Handelsregister; the Frist of the notice runs from the day the management actually moved or from the day of the entry",
        )
        .de("Der Beschluss über die Sitzverlegung wird erst mit der Eintragung im Handelsregister wirksam. Die Frist der Anzeige läuft ab der tatsächlichen Verlegung der Geschäftsleitung oder ab der Eintragung.")
        .next("Give the day the management moved (geschaeftsleitung_verlegt_am) or the day of the entry (sitz_eingetragen_am).")
        .next_de("Gib den Tag an, an dem die Geschäftsleitung tatsächlich umgezogen ist, oder den Tag der Eintragung."));
    }
    out.sort_by_key(|x| x.bis);
    Ok(out)
}

/// Whether the competent Finanzamt changes: only with the management (§ 20 Abs. 1 AO); from the day
/// one of the two offices learns of it (§ 26 Satz 1 AO).
pub fn zustaendigkeitswechsel(v: &Sitzverlegung) -> bool {
    v.geschaeftsleitung_verlegt_am.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    /// kb: both events on one day give one Frist.
    #[test]
    fn ein_tag_eine_frist() {
        let v = Sitzverlegung {
            geschaeftsleitung_verlegt_am: Some(d("2027-03-15")),
            sitz_eingetragen_am: Some(d("2027-03-15")),
            ..Default::default()
        };
        let f = fristen(&v, |x| x).unwrap();
        assert_eq!(
            f,
            vec![Frist {
                ereignis: Ereignis::Beide,
                am: d("2027-03-15"),
                bis: d("2027-04-15")
            }]
        );
    }
}
