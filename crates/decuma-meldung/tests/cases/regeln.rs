//! The rule data of the build, loaded once: what the engine reads from the database in production.

use chrono::NaiveDate;
use decuma_buchhaltung::journal::Plan;
use decuma_buchhaltung::kleinunternehmer::Grenzwerte;
use decuma_buchhaltung::regeln::{SchluesselRegel, Version};
use decuma_core::Uuid;
use decuma_mandant::fristen::{Kalender, Regel};
use decuma_meldung::formular::Definition;
use decuma_regelwerk::Art;
use serde_json::Value;

pub struct Regeln {
    pub def: Definition,
    /// The last day of the Formulardefinition of the Voranmeldung (its `gueltig_bis`): a later
    /// period has no form, the Meldung refuses (decuma_meldung::definition).
    pub def_bis: NaiveDate,
    pub schluessel: Vec<SchluesselRegel>,
    pub schluessel_ab: NaiveDate,
    pub frist: Regel,
    pub kalender: Kalender,
    pub grenzen: Grenzwerte,
    /// Payroll values of 2026; 2025 is not rule data (Märzklausel cases).
    pub lohn: decuma_lohn::werte::Werte,
    pub lohn_2025: Option<decuma_lohn::werte::Werte>,
    pub frist_lsta: Regel,
    /// The raw entries per (art, kennung), for the coverage matrix.
    pub roh: Vec<(Art, String, Value)>,
}

impl Regeln {
    /// The rule data of 2026: the newest version of each rule set, the Formulardefinition of 2026 (a
    /// period of 2027 refuses as long as the rule data of 2027 are not released, ustva-zr-005).
    pub fn laden() -> Self {
        Self::am(None)
    }

    /// The rule data valid on a day: per rule set the newest version starting on or before it (the
    /// newest of all without a day, or when the rule set starts later; ponytail: a rule set without
    /// a version of that year falls back to its newest one, enough for the Voranmeldung runner).
    pub fn am(tag: Option<NaiveDate>) -> Self {
        let alle = crate::inhalte();
        let eine = |art: Art, kennung: &str| {
            let v: Vec<_> = alle.iter().filter(|v| v.0 == art && v.1 == kennung).collect();
            let passend = v.iter().filter(|v| tag.is_none_or(|t| v.2 <= t)).max_by_key(|v| v.2);
            (*passend
                .or(v.iter().max_by_key(|v| v.2))
                .unwrap_or_else(|| panic!("{art:?} {kennung}")))
            .clone()
        };
        let ustva_am = tag.unwrap_or(NaiveDate::from_ymd_opt(2026, 12, 31).expect("day"));
        let (_, kennung, ab, inhalt) = (*alle
            .iter()
            .filter(|v| v.0 == Art::Formulardefinition && v.1 == "ustva" && v.2 <= ustva_am)
            .max_by_key(|v| v.2)
            .expect("ustva"))
        .clone();
        let def = Definition::aus_eintraegen(&kennung, ab, inhalt.as_array().unwrap()).unwrap();
        let (_, _, schluessel_ab, s) = eine(Art::Steuerschluessel, "standard");
        let (_, _, _, f) = eine(Art::Frist, "umsatzsteuer_voranmeldung");
        let (_, _, k_ab, k) = eine(Art::Frist, "feiertage");
        let (_, _, _, g) = eine(Art::Grenze, "kleinunternehmer");
        let (_, _, _, fl) = eine(Art::Frist, "lohnsteuer_anmeldung");
        // A file states its end itself (gueltig_bis); the loader keeps it out of `inhalte`.
        let bis_von = |prefix: &str| -> NaiveDate {
            crate::eingebaut()
                .iter()
                .find(|d| d.name.contains(prefix))
                .and_then(|d| {
                    d.text
                        .lines()
                        .find_map(|l| l.strip_prefix("gueltig_bis = ")?.parse().ok())
                })
                .unwrap_or_else(|| panic!("gueltig_bis of {prefix}"))
        };
        let bis = bis_von("frist-feiertage-");
        Regeln {
            def,
            def_bis: bis_von(&format!("formulardefinition-ustva-{ab}.toml")),
            schluessel: serde_json::from_value(s).unwrap(),
            schluessel_ab,
            frist: Regel {
                quelle_url: String::new(),
                eintraege: serde_json::from_value(f).unwrap(),
            },
            kalender: Kalender {
                ab: k_ab,
                bis,
                eintraege: serde_json::from_value(k).unwrap(),
            },
            grenzen: Grenzwerte::aus(g.as_array().unwrap()).unwrap(),
            lohn: crate::katalog_lohn::lohn_werte(2026).expect("payroll rule data 2026"),
            lohn_2025: crate::katalog_lohn::lohn_werte(2025),
            frist_lsta: Regel {
                quelle_url: String::new(),
                eintraege: serde_json::from_value(fl).unwrap(),
            },
            // Newest version first: a lookup by art and kennung finds the version in force now (a
            // rule set with an older version, such as the Kleinbetrag limit of 2007, keeps it after).
            roh: {
                let mut alle = alle.to_vec();
                alle.sort_by_key(|x| std::cmp::Reverse(x.2));
                alle.into_iter().map(|(a, k, _, v)| (a, k, v)).collect()
            },
        }
    }

    pub fn regel(&self, key: &str) -> Option<&SchluesselRegel> {
        self.schluessel.iter().find(|s| s.schluessel == key)
    }

    /// A Kontenplan in SKR04 numbers without Konten: the derivation of lines needs only the keys.
    pub fn plan(&self) -> Plan {
        Plan {
            betrieb: Uuid::nil(),
            version: Version {
                kennung: "skr04".into(),
                gueltig_ab: self.schluessel_ab,
                quelle_url: String::new(),
                abgerufen_am: self.schluessel_ab,
                verifikation: Value::Null,
                inhalt: vec![],
            },
            gliederung: vec![],
            konten: Default::default(),
            schluessel_ab: self.schluessel_ab,
            schluessel: self.schluessel.clone(),
        }
    }
}
