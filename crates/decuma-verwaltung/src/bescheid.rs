//! Bescheide as pure functions (kb verwaltung/steuerbescheid-pruefen-und-einspruch.md, kb
//! fristen/feiertage-und-fristverschiebung.md): the Bekanntgabe and the end of the
//! Einspruchsfrist step by step, and the comparison of a Bescheid with the declared values.

use chrono::{Datelike, Days, Months, NaiveDate, Weekday};
use decuma_commands::{Code, Error};
use decuma_core::Betrag;
use decuma_mandant::fristen::{self, Kalender, Land};
use serde::Serialize;

/// How the Bescheid was made known (§§ 122, 122a AO).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Bekanntgabeweg {
    Post,
    Elektronisch,
    Datenabruf,
}

/// The two places whose holidays may count: the seat of the Finanzamt and the recipient. A
/// holiday at only one of them is not applied for the shown day (the earlier, never too late);
/// the later candidate is named.
pub struct Orte<'a> {
    pub kalender: &'a Kalender,
    pub finanzamt: Land,
    pub empfaenger: Land,
}

impl Orte<'_> {
    fn frei(&self, d: NaiveDate, l: Land) -> bool {
        fristen::verschieben(d, Some((self.kalender, l))).0 == d
    }
    /// Past weekends and the holidays of both places.
    pub fn frueh(&self, mut d: NaiveDate) -> NaiveDate {
        while matches!(d.weekday(), Weekday::Sat | Weekday::Sun)
            || (!self.frei(d, self.finanzamt) && !self.frei(d, self.empfaenger))
        {
            d = d + Days::new(1);
        }
        d
    }
    /// Past weekends and the holidays of either place.
    pub fn spaet(&self, mut d: NaiveDate) -> NaiveDate {
        while !self.frei(d, self.finanzamt) || !self.frei(d, self.empfaenger) {
            d = d + Days::new(1);
        }
        d
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Einspruchsfrist {
    /// The day of posting, of the electronic dispatch or of the provision for retrieval.
    pub aufgabe: NaiveDate,
    /// The day of posting is the date of the Bescheid (an assumption the person can replace).
    pub aufgabedatum_angenommen: bool,
    pub vierter_tag: NaiveDate,
    /// "gilt als bekannt gegeben am" (§ 122 Abs. 2, 2a AO with § 108 Abs. 3 AO).
    pub bekanntgabe: NaiveDate,
    /// "Einspruchsfrist endet am" (§ 355 Abs. 1 AO).
    pub fristende: NaiveDate,
    /// The later end if a holiday of only one of the places counts.
    pub moeglicher_spaeterer_tag: Option<NaiveDate>,
}

/// Bekanntgabe on the fourth day after `aufgabe`, moved past a non-working day, and the end one
/// month later (§§ 187, 188 BGB: a missing day is the last of the month), moved again. A later
/// receipt the person records is not computed: the fiction does not hold then (§ 122 Abs. 2 AO
/// am Ende) and the day depends on the case.
pub fn einspruchsfrist(
    aufgabe: NaiveDate,
    aufgabedatum_angenommen: bool,
    spaeterer_zugang: Option<NaiveDate>,
    o: &Orte,
) -> Result<Einspruchsfrist, Error> {
    let vierter = aufgabe + Days::new(4);
    if spaeterer_zugang.is_some_and(|z| z > vierter) {
        return Err(Error::new(
            Code::Conflict,
            "a receipt after the fourth day: when the Einspruchsfrist ends depends on your case",
        )
        .de("Der Bescheid kam nach dem vierten Tag an: Wann die Einspruchsfrist endet, hängt von deinem Fall ab.")
        .next("Enter the last day of the Einspruchsfrist yourself.")
        .next_de("Den letzten Tag der Einspruchsfrist selbst eintragen"));
    }
    let frist = |bek: NaiveDate, shift: &dyn Fn(NaiveDate) -> NaiveDate| shift(bek + Months::new(1));
    let bek = o.frueh(vierter);
    let ende = frist(bek, &|d| o.frueh(d));
    let spaet = frist(o.spaet(vierter), &|d| o.spaet(d));
    Ok(Einspruchsfrist {
        aufgabe,
        aufgabedatum_angenommen,
        vierter_tag: vierter,
        bekanntgabe: bek,
        fristende: ende,
        moeglicher_spaeterer_tag: (spaet != ende).then_some(spaet),
    })
}

/// One month after a day, moved past a non-working day (§ 355 Abs. 1 Satz 2 AO for a
/// Steueranmeldung, the Abschlusszahlung of § 36 Abs. 4 EStG, § 18 Abs. 4 UStG).
pub fn ein_monat_nach(tag: NaiveDate, o: &Orte) -> NaiveDate {
    o.frueh(tag + Months::new(1))
}

/// One line of the comparison.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BescheidZeile")]
pub struct Zeile {
    /// The key of the declared value (a line of the Meldung or of the typed values).
    pub schluessel: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub erklaert: Betrag,
    pub bescheid: Betrag,
    #[serde(rename = "deviation")]
    pub abweichung: Betrag,
    /// The lines a difference follows from by the formulas of the Formulardefinition ("folgt aus
    /// Zeile ..."); empty for an own difference or where no formula holds.
    pub folgt_aus: Vec<String>,
}

/// A formula of a Formulardefinition: the line is the sum of `plus` less the sum of `minus`.
#[derive(Clone, Debug)]
pub struct Formel {
    pub schluessel: String,
    pub plus: Vec<String>,
    pub minus: Vec<String>,
}

/// The lines of a Körperschaftsteuerbescheid compared with the declaration (the checklist of the
/// kb, items 2 to 5): label, key of the Bescheid, key of the declared values.
pub const KST_ZEILEN: [(&str, &str, &str); 5] = [
    (
        "zu versteuerndes Einkommen",
        "zu_versteuerndes_einkommen",
        "zu_versteuerndes_einkommen",
    ),
    ("Körperschaftsteuer", "koerperschaftsteuer", "koerperschaftsteuer"),
    ("Solidaritätszuschlag", "solidaritaetszuschlag", "solidaritaetszuschlag"),
    (
        "angerechnete Vorauszahlungen Körperschaftsteuer",
        "angerechnete_vorauszahlungen_koerperschaftsteuer",
        "vorauszahlungen_koerperschaftsteuer",
    ),
    (
        "angerechnete Vorauszahlungen Solidaritätszuschlag",
        "angerechnete_vorauszahlungen_solidaritaetszuschlag",
        "vorauszahlungen_solidaritaetszuschlag",
    ),
];

/// Every line present on both sides, with its difference (zero where it agrees); a line present on one side only is not compared.
pub fn vergleich_alle(
    erklaert: &dyn Fn(&str) -> Option<Betrag>,
    bescheid: &dyn Fn(&str) -> Option<Betrag>,
) -> Vec<Zeile> {
    let z: Vec<(String, String, String)> = KST_ZEILEN
        .iter()
        .map(|(l, b, e)| ((*l).into(), (*b).into(), (*e).into()))
        .collect();
    vergleich_zeilen(&z, erklaert, bescheid)
}

/// The comparison over the lines (label, key of the Bescheid, key of the declared value).
pub fn vergleich_zeilen(
    zeilen: &[(String, String, String)],
    erklaert: &dyn Fn(&str) -> Option<Betrag>,
    bescheid: &dyn Fn(&str) -> Option<Betrag>,
) -> Vec<Zeile> {
    zeilen
        .iter()
        .filter_map(|(label, b, e)| {
            let (x, y) = (erklaert(e)?, bescheid(b)?);
            Some(Zeile {
                schluessel: e.clone(),
                bezeichnung: label.clone(),
                erklaert: x,
                bescheid: y,
                abweichung: y - x,
                folgt_aus: vec![],
            })
        })
        .collect()
}

/// Marks each difference that follows from others: a line with a formula whose inputs differ
/// and whose Bescheid value equals the formula over the Bescheid values of its inputs (the
/// declared value where the Bescheid has none) "folgt aus" those inputs; every other difference is
/// an own one. Without formulas every difference stands on its own.
pub fn markieren(zeilen: &mut [Zeile], formeln: &[Formel], bescheid: &dyn Fn(&str) -> Option<Betrag>) {
    let erklaert: std::collections::BTreeMap<String, Betrag> =
        zeilen.iter().map(|z| (z.schluessel.clone(), z.erklaert)).collect();
    let abw: std::collections::BTreeMap<String, String> = zeilen
        .iter()
        .filter(|z| !z.abweichung.is_zero())
        .map(|z| (z.schluessel.clone(), z.bezeichnung.clone()))
        .collect();
    let wert = |k: &str| bescheid(k).or_else(|| erklaert.get(k).copied());
    for z in zeilen.iter_mut().filter(|z| !z.abweichung.is_zero()) {
        let Some(f) = formeln.iter().find(|f| f.schluessel == z.schluessel) else {
            continue;
        };
        let summe = |v: &[String]| v.iter().map(|k| wert(k)).sum::<Option<Betrag>>();
        let (Some(p), Some(m)) = (summe(&f.plus), summe(&f.minus)) else {
            continue;
        };
        let von: Vec<String> = f
            .plus
            .iter()
            .chain(&f.minus)
            .filter_map(|k| abw.get(k).cloned())
            .collect();
        if !von.is_empty() && p - m == z.bescheid {
            z.folgt_aus = von;
        }
    }
}

/// The lines that differ.
pub fn vergleich(erklaert: &dyn Fn(&str) -> Option<Betrag>, bescheid: &dyn Fn(&str) -> Option<Betrag>) -> Vec<Zeile> {
    let mut z = vergleich_alle(erklaert, bescheid);
    z.retain(|z| !z.abweichung.is_zero());
    z
}

/// The ways against a Bescheid with their consequences; the product names them and chooses none.
pub const WEGE: [&str; 3] = [
    "Einspruch (Verböserung möglich, Aussetzung der Vollziehung nur hier)",
    "schlichte Änderung (Bindung an das Vorbringen)",
    "Antrag nach § 164 Abs. 2 AO, wenn der Bescheid unter Vorbehalt steht",
];

/// Whether an Einspruch is due or what it says is the person's judgment (§ 347 AO).
pub fn empfehlung() -> Error {
    Error::new(
        Code::Conflict,
        "whether to object and on what grounds depends on your case",
    )
    .de("Ob du Einspruch einlegst und womit du ihn begründest, hängt von deinem Fall ab.")
    .next("Read the comparison and the three ways; prepare the Einspruch with your own reasons if you choose it.")
    .next_de(
        "Vergleich und die drei Wege ansehen; den Einspruch mit eigener Begründung vorbereiten, wenn du ihn wählst",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #134 AC "Comparison": with a Formulardefinition that carries formulas (synthetic), one
    /// deviating line and three dependent ones are one own difference and three that follow.
    #[test]
    fn eine_eigene_abweichung_und_drei_folgende() {
        let erkl = |k: &str| match k {
            "a" => Some(Betrag::from(1000)),
            "b" => Some(Betrag::from(200)),
            "summe" => Some(Betrag::from(1200)),
            "steuer_minus" => Some(Betrag::from(100)),
            "rest" => Some(Betrag::from(1100)),
            "zahl" => Some(Betrag::from(1100)),
            _ => None,
        };
        let bes = |k: &str| match k {
            "a" => Some(Betrag::from(1500)),
            "summe" => Some(Betrag::from(1700)),
            "rest" => Some(Betrag::from(1600)),
            "zahl" => Some(Betrag::from(1600)),
            k => erkl(k),
        };
        let z: Vec<(String, String, String)> = ["a", "b", "summe", "steuer_minus", "rest", "zahl"]
            .iter()
            .map(|k| (format!("Zeile {k}"), k.to_string(), k.to_string()))
            .collect();
        let mut v = vergleich_zeilen(&z, &erkl, &bes);
        let f = |s: &str, p: &[&str], m: &[&str]| Formel {
            schluessel: s.into(),
            plus: p.iter().map(|x| x.to_string()).collect(),
            minus: m.iter().map(|x| x.to_string()).collect(),
        };
        markieren(
            &mut v,
            &[
                f("summe", &["a", "b"], &[]),
                f("rest", &["summe"], &["steuer_minus"]),
                f("zahl", &["rest"], &[]),
            ],
            &bes,
        );
        let abw: Vec<(&str, Vec<String>)> = v
            .iter()
            .filter(|z| !z.abweichung.is_zero())
            .map(|z| (z.schluessel.as_str(), z.folgt_aus.clone()))
            .collect();
        assert_eq!(
            abw,
            [
                ("a", vec![]),
                ("summe", vec!["Zeile a".to_string()]),
                ("rest", vec!["Zeile summe".to_string()]),
                ("zahl", vec!["Zeile rest".to_string()]),
            ]
        );
        // without formulas every difference stands on its own
        let mut w = vergleich_zeilen(&z, &erkl, &bes);
        markieren(&mut w, &[], &bes);
        assert!(w.iter().all(|z| z.folgt_aus.is_empty()));
    }
}
