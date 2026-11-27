//! Beitragsgruppenschlüssel and Personengruppenschlüssel of a person, derived from the answers by
//! the tables of kb lohn/sozialversicherung-beitraege.md ("Beitragsgruppenschlüssel",
//! "Personengruppenschlüssel") and lohn/minijob-und-midijob.md; shown, never typed. A case the
//! tables do not cover gets none.

use serde::Serialize;

use crate::befehle::Stand;
use crate::monat::Art;
use crate::sv::Krankenversicherung;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct SvKeys {
    pub beitragsgruppe: String,
    pub person_group: String,
    /// The Personengruppe 101 is a proposal the person confirms: it applies only when no other
    /// group fits.
    pub person_group_proposal: bool,
}

/// The keys of a state; `minijob_gruppe` is the Personengruppe of a Minijob from the rule data.
/// None for a person without a duty to report (a Geschäftsführer who is no Beschäftigter, no branch
/// insured).
pub fn keys(s: &Stand, minijob_gruppe: Option<&str>) -> Option<SvKeys> {
    if s.art == Art::Minijob {
        let kv = if s.sv.krankenversicherung == Krankenversicherung::Privat {
            0
        } else {
            6
        };
        return Some(SvKeys {
            beitragsgruppe: format!("{kv}-{}-0-0", if s.von_rv_befreit { 5 } else { 1 }),
            person_group: minijob_gruppe?.to_string(),
            person_group_proposal: false,
        });
    }
    let mut m = s.sv.clone();
    m.geschaeftsfuehrer = s.art == Art::Geschaeftsfuehrer;
    if m.ohne_sv()
        || (m.krankenversicherung == Krankenversicherung::Keine && !m.rentenversicherung && !m.arbeitslosenversicherung)
    {
        return None;
    }
    Some(SvKeys {
        beitragsgruppe: crate::sv::beitragsgruppe(&m),
        person_group: s.personengruppe.clone().unwrap_or_else(|| "101".into()),
        person_group_proposal: s.personengruppe.is_none(),
    })
}
