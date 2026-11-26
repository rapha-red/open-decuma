//! The year values of payroll as rule data (`regelwerk/lohn-*.toml`, art `lohn`): one value per
//! entry with its status. A calculation reads every value through [`Werte::d`], which refuses a
//! value that is missing or not final; an open point of the knowledge base is an entry with status
//! `offen` that the calling check refuses on ([`Werte::offen`]); a parameter whose worst case is a
//! rounding difference has status `vorbehalt` (the internal reservation list, ADR 0039 and
//! D-262): it is used silently and listed by [`Werte::vorbehalte`] for the guarding test.

use std::collections::BTreeMap;

use decuma_commands::{Code, Error};
use rust_decimal::Decimal;
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Statute, ordinance or official determination in force.
    Endgueltig,
    /// A draft; never used for a calculation.
    Entwurf,
    /// Not published yet.
    NichtVeroeffentlicht,
    /// An open point the product refuses on.
    Offen,
    /// A parameter on the reservation list: used, never shown as such.
    Vorbehalt,
    /// A value proposed to the person: used only after the person confirmed it (or another one)
    /// for the year ([`Werte::bestaetigen`]).
    Vorschlag,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Eintrag {
    #[serde(rename = "key")]
    pub schluessel: String,
    #[serde(default)]
    pub wert: Option<String>,
    pub status: Status,
    #[serde(default)]
    pub norm: Option<String>,
}

/// The payroll values valid for one year, merged from the rule sets of that year.
#[derive(Debug, Default)]
pub struct Werte {
    pub jahr: i32,
    pub eintraege: BTreeMap<String, Eintrag>,
    /// The keys a calculation read, for the coverage matrix of the case suite.
    pub gelesen: std::sync::Mutex<std::collections::BTreeSet<String>>,
}

impl Clone for Werte {
    fn clone(&self) -> Self {
        Werte {
            jahr: self.jahr,
            eintraege: self.eintraege.clone(),
            gelesen: Default::default(),
        }
    }
}

/// The rule set a key belongs to, by name for a person (no internal key in user text, D-262).
fn satz(schluessel: &str) -> (&'static str, &'static str) {
    match schluessel.split('.').next().unwrap_or_default() {
        "pap" | "lohnsteuer" => ("Lohnsteuer (Programmablaufplan)", "Lohnsteuer (Programmablaufplan)"),
        "kirchensteuer" => ("Kirchensteuer", "Kirchensteuer"),
        "sv" => ("Sozialversicherung", "Sozialversicherung"),
        "minijob" | "midijob" => ("Minijob and Übergangsbereich", "Minijob und Übergangsbereich"),
        "konto" => ("Konten of payroll", "Konten der Lohnabrechnung"),
        "lohnsteuer_anmeldung" => ("Lohnsteuer-Anmeldung", "Lohnsteuer-Anmeldung"),
        _ => ("payroll", "Lohnabrechnung"),
    }
}

pub fn fehlt(jahr: i32, schluessel: &str) -> Error {
    let (en, de) = satz(schluessel);
    Error::new(
        Code::Conflict,
        format!("The rule data {en} for {jahr} are not complete yet; nothing falls back to another year."),
    )
    .de(format!(
        "Das Regelwerk {de} für {jahr} ist noch nicht vollständig; es wird nicht mit Werten eines anderen Jahres gerechnet."
    ))
    .next("Update the Regelwerk (a newer release of the product), then run again.")
    .next_de("Regelwerk aktualisieren")
}

impl Werte {
    /// From the entries of the rule sets (`inhalt` of each loaded version).
    pub fn aus(jahr: i32, saetze: &[&serde_json::Value]) -> Result<Self, String> {
        let mut eintraege = BTreeMap::new();
        for s in saetze {
            let liste: Vec<Eintrag> = serde_json::from_value((*s).clone()).map_err(|e| e.to_string())?;
            for e in liste {
                if eintraege.insert(e.schluessel.clone(), e).is_some() {
                    return Err("a payroll value is defined twice for one year".into());
                }
            }
        }
        Ok(Werte {
            jahr,
            eintraege,
            gelesen: Default::default(),
        })
    }

    /// A value for a calculation: final, or a parameter of the reservation list.
    fn merken(&self, schluessel: &str) {
        if let Ok(mut g) = self.gelesen.lock() {
            g.insert(schluessel.to_string());
        }
    }

    /// The keys read since the last call, emptied.
    pub fn nehmen(&self) -> std::collections::BTreeSet<String> {
        self.gelesen
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }

    pub fn d(&self, schluessel: &str) -> Result<Decimal, Error> {
        self.merken(schluessel);
        match self.eintraege.get(schluessel) {
            Some(e) if matches!(e.status, Status::Endgueltig | Status::Vorbehalt) => e
                .wert
                .as_deref()
                .and_then(|w| w.parse().ok())
                .ok_or_else(|| fehlt(self.jahr, schluessel)),
            _ => Err(fehlt(self.jahr, schluessel)),
        }
    }

    /// A text value (a key or a choice), with the same rule as [`Werte::d`].
    pub fn s(&self, schluessel: &str) -> Result<String, Error> {
        self.merken(schluessel);
        match self.eintraege.get(schluessel) {
            Some(e) if matches!(e.status, Status::Endgueltig | Status::Vorbehalt) => {
                e.wert.clone().ok_or_else(|| fehlt(self.jahr, schluessel))
            }
            _ => Err(fehlt(self.jahr, schluessel)),
        }
    }

    /// The proposed value of an entry with status `vorschlag`.
    pub fn vorschlag(&self, schluessel: &str) -> Option<Decimal> {
        self.eintraege
            .get(schluessel)
            .filter(|e| e.status == Status::Vorschlag)
            .and_then(|e| e.wert.as_deref())
            .and_then(|w| w.parse().ok())
    }

    /// The value a person confirmed for a proposed entry: from now on it is used like a final one.
    pub fn bestaetigen(&mut self, schluessel: &str, wert: Decimal) {
        if let Some(e) = self
            .eintraege
            .get_mut(schluessel)
            .filter(|e| e.status == Status::Vorschlag)
        {
            e.wert = Some(wert.to_string());
            e.status = Status::Endgueltig;
        }
    }

    /// True when the point is an open point of the rule data (the caller refuses).
    pub fn ist_offen(&self, schluessel: &str) -> bool {
        self.merken(schluessel);
        self.eintraege.get(schluessel).is_none_or(|e| e.status == Status::Offen)
    }

    /// The single check of an open point: refuses with the neutral wording of the caller.
    pub fn offen(&self, schluessel: &str, en: &str, de: &str) -> Result<(), Error> {
        if self.ist_offen(schluessel) {
            return Err(Error::new(Code::Validation, en)
                .de(de)
                .next("Settle this month outside the product with whoever advises you on payroll; the case is not supported yet.")
                .next_de("Diesen Fall außerhalb des Produkts mit deiner Beratung für die Lohnabrechnung klären; er wird noch nicht unterstützt."));
        }
        Ok(())
    }

    /// The parameters of the reservation list (status `vorbehalt`).
    pub fn vorbehalte(&self) -> Vec<&str> {
        self.eintraege
            .values()
            .filter(|e| e.status == Status::Vorbehalt)
            .map(|e| e.schluessel.as_str())
            .collect()
    }
}
