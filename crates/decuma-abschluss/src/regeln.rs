//! The rule data of the year-end (art `abschluss`): what a Wirtschaftsjahr needs to be closed. A
//! year whose Stichtag no version covers cannot be closed: every Command of this crate refuses and
//! names the year and the missing entry.

use chrono::{Datelike, NaiveDate};
use decuma_buchhaltung::anlage::Rundung;
use decuma_commands::{Code, Ctx, Error};
use serde_json::Value;

use crate::afa::Vorschlag;
use crate::groesse::Schwellen;
use crate::steuern::Saetze;

/// The Konten of the closing entries (SKR04 numbers; `Plan::konto_der_regel` maps them).
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Konten {
    pub abschreibung_sachanlagen: String,
    pub rechnungsabgrenzung_aktiv: String,
    pub rechnungsabgrenzung_passiv: String,
    pub zinsaufwand_darlehen: String,
    pub umsatzsteuer_jahr: String,
    pub gewerbesteuer: String,
    pub gewerbesteuer_rueckstellung: String,
    pub koerperschaftsteuer: String,
    pub koerperschaftsteuer_rueckstellung: String,
    pub solidaritaetszuschlag: String,
    pub solidaritaetszuschlag_rueckstellung: String,
    pub saldenvortrag: String,
    pub ergebnisvortrag_gewinn: String,
    pub ergebnisvortrag_verlust: String,
    pub einzelwertberichtigung: String,
    pub einzelwertberichtigung_bildung: String,
    pub einzelwertberichtigung_aufloesung: String,
    pub forderungsverlust_19: String,
    pub forderungsverlust_7: String,
    pub forderungsverlust_ohne: String,
    pub erstattung_koerperschaftsteuer: String,
    pub erstattung_gewerbesteuer: String,
}

/// A kind of Rückstellung the Kontenrahmen provides.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct RueckstellungArt {
    #[serde(rename = "key")]
    pub schluessel: String,
    pub rueckstellung: String,
    pub aufwand: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
}

/// Everything the year-end reads, for one Wirtschaftsjahr.
#[derive(Clone)]
pub struct Regeln {
    pub jahr: i32,
    pub saetze: Saetze,
    pub schwellen: Schwellen,
    pub nutzungsdauer: Vec<Vorschlag>,
    pub eintraege: Vec<Value>,
    pub konten: Konten,
    pub rueckstellungen: Vec<RueckstellungArt>,
    pub rundung: Rundung,
    /// The rounding of the quarter of the UG reserve (a parameter).
    pub rundung_viertel: Rundung,
    /// (art, kennung, gueltig_ab) of every version read: stored with a Jahresabschluss.
    pub versionen: Vec<(String, String, NaiveDate)>,
}

impl Regeln {
    fn eintrag(&self, s: &str) -> Option<&Value> {
        self.eintraege.iter().find(|e| e["key"] == s)
    }
    /// Months after the Stichtag of a Frist entry (aufstellung, feststellung_klein, ...).
    pub fn monate(&self, s: &str) -> Option<u32> {
        self.eintrag(s)?["monate"].as_u64().map(|m| m as u32)
    }
    /// Years and kind of start of a retention entry.
    pub fn aufbewahrung(&self, s: &str) -> Option<(Option<i32>, String, String)> {
        let e = self.eintrag(&format!("aufbewahrung_{s}"))?;
        Some((
            e["years"].as_i64().map(|j| j as i32),
            e["start"].as_str()?.to_string(),
            e["norm"].as_str().unwrap_or_default().to_string(),
        ))
    }
    pub fn vorschlag(&self, s: &str) -> Option<&Vorschlag> {
        self.nutzungsdauer.iter().find(|v| v.schluessel == s)
    }

    /// From the entries of the four rule sets (the case runner reads them from the build).
    pub fn aus(
        jahr: i32,
        ertragsteuern: &[Value],
        groessenklassen: &[Value],
        nutzungsdauer: &[Value],
        jahresabschluss: &[Value],
    ) -> Result<Self, String> {
        let wert = |s: &str| {
            jahresabschluss
                .iter()
                .find(|e| e["key"] == s)
                .and_then(|e| e["wert"].as_str())
                .ok_or(format!("abschluss jahresabschluss {s}"))
        };
        let konten = jahresabschluss
            .iter()
            .find(|e| e["key"] == "konten")
            .ok_or("abschluss jahresabschluss konten")?;
        Ok(Regeln {
            jahr,
            saetze: Saetze::aus(ertragsteuern).ok_or("abschluss ertragsteuern")?,
            schwellen: Schwellen::aus(groessenklassen).ok_or("abschluss groessenklassen")?,
            nutzungsdauer: nutzungsdauer
                .iter()
                .map(|v| serde_json::from_value(v.clone()))
                .collect::<Result<_, _>>()
                .map_err(|e| format!("abschluss nutzungsdauer: {e}"))?,
            eintraege: jahresabschluss.to_vec(),
            konten: serde_json::from_value(konten.clone()).map_err(|e| format!("konten: {e}"))?,
            rueckstellungen: jahresabschluss
                .iter()
                .filter(|e| {
                    e["key"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("rueckstellung_"))
                })
                .map(|v| serde_json::from_value(v.clone()))
                .collect::<Result<_, _>>()
                .map_err(|e| format!("rueckstellung: {e}"))?,
            rundung: Rundung::aus(wert("rundung_zwoelftel")?).ok_or("rundung_zwoelftel")?,
            rundung_viertel: Rundung::aus(wert("rundung_viertel")?).ok_or("rundung_viertel")?,
            versionen: vec![],
        })
    }

    /// The rule data valid for the Wirtschaftsjahr `jahr` (`beginn` and `stichtag` its first and
    /// last day). Refused with the year and the missing entry when a set is not loaded.
    pub async fn laden(ctx: &mut Ctx, jahr: i32, beginn: NaiveDate, stichtag: NaiveDate) -> Result<Self, Error> {
        let mut versionen = vec![];
        let mut teile = vec![];
        // The size classes go by the first day of the Geschäftsjahr, the taxes by the
        // Veranlagungszeitraum (the calendar year of the Stichtag), the rest by the Stichtag.
        let veranlagung = NaiveDate::from_ymd_opt(stichtag.year(), 12, 31).expect("date");
        for (kennung, tag) in [
            ("ertragsteuern", veranlagung),
            ("groessenklassen", beginn),
            ("nutzungsdauer", stichtag),
            ("jahresabschluss", stichtag),
        ] {
            let v = decuma_buchhaltung::regeln::version(ctx, "abschluss", kennung, tag)
                .await
                .map_err(|_| ohne_regeln(jahr, kennung))?;
            versionen.push(("abschluss".to_string(), kennung.to_string(), v.gueltig_ab));
            teile.push(v.inhalt);
        }
        let mut r = Regeln::aus(jahr, &teile[0], &teile[1], &teile[2], &teile[3])
            .map_err(|e| Error::new(Code::Internal, format!("rule data of the year-end: {e}")))?;
        r.versionen = versionen;
        Ok(r)
    }
}

/// A Wirtschaftsjahr without the rule data of its year-end.
pub fn ohne_regeln(jahr: i32, kennung: &str) -> Error {
    Error::new(
        Code::Conflict,
        format!("the year-end of {jahr} cannot be prepared yet: the rules for {kennung} of that year are not loaded"),
    )
    .de(format!(
        "Den Jahresabschluss {jahr} kann Decuma noch nicht vorbereiten: Die Regeln für {kennung} dieses Jahres sind nicht geladen."
    ))
    .next("Update Decuma to a release that carries the rules of this year.")
    .next_de("Aktualisiere Decuma auf eine Version mit den Regeln dieses Jahres.")
}
