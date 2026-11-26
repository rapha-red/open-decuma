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
    /// The key of the line in the Bescheid (the formulas read these).
    #[serde(skip)]
    pub bescheid_schluessel: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub erklaert: Betrag,
    pub bescheid: Betrag,
    #[serde(rename = "deviation")]
    pub abweichung: Betrag,
    /// The lines a difference follows from ("folgt aus Zeile ..."): the formula of the line,
    /// applied to the lines of the same Bescheid, gives exactly its amount. Empty for an own
    /// difference.
    pub folgt_aus: Vec<String>,
    /// What the formula of the line gives over the lines of the Bescheid when that is not the
    /// amount of the Bescheid ("nicht aus den Zeilen des Bescheids nachvollziehbar"; no tolerance).
    pub formula_result: Option<Betrag>,
}

/// How the result of a formula is rounded, by the norm of the line.
#[derive(Clone, Copy, Debug)]
pub enum Rundung {
    Keine,
    /// Down to full Euro, never below 0 (§ 31 Abs. 1 Satz 2 KStG; § 11 Abs. 2 GewStG with R 14.1).
    EuroAb,
    /// Fractions of a cent dropped (§ 4 Satz 3 SolzG).
    CentAb,
    /// Down to a multiple, never below 0 (§ 11 Abs. 1 Satz 3 GewStG: 100 Euro).
    Vielfaches(Betrag),
}

/// The factor a sum is multiplied by.
#[derive(Clone, Debug)]
pub enum Faktor {
    Eins,
    Prozent(Betrag),
    /// The percent stated on another line (the Hebesatz).
    ProzentAus(String),
}

/// A formula of a comparison line: the sum of `plus` less the sum of `minus`, times the factor,
/// rounded. The keys are keys of the Bescheid lines.
#[derive(Clone, Debug)]
pub struct Formel {
    pub schluessel: String,
    pub plus: Vec<String>,
    pub minus: Vec<String>,
    pub faktor: Faktor,
    pub rundung: Rundung,
}

impl Formel {
    pub fn summe(schluessel: &str, plus: &[&str], minus: &[&str]) -> Self {
        Self::mit(schluessel, plus, minus, Faktor::Eins, Rundung::Keine)
    }
    pub fn mit(schluessel: &str, plus: &[&str], minus: &[&str], faktor: Faktor, rundung: Rundung) -> Self {
        let v = |x: &[&str]| x.iter().map(|k| k.to_string()).collect();
        Self {
            schluessel: schluessel.into(),
            plus: v(plus),
            minus: v(minus),
            faktor,
            rundung,
        }
    }
    fn eingaben(&self) -> impl Iterator<Item = &String> {
        let f = match &self.faktor {
            Faktor::ProzentAus(k) => Some(k),
            _ => None,
        };
        self.plus.iter().chain(&self.minus).chain(f)
    }
    pub fn wert(&self, w: &dyn Fn(&str) -> Option<Betrag>) -> Option<Betrag> {
        let summe = |v: &[String]| v.iter().map(|k| w(k)).sum::<Option<Betrag>>();
        let basis = summe(&self.plus)? - summe(&self.minus)?;
        let x = match &self.faktor {
            Faktor::Eins => basis,
            Faktor::Prozent(p) => basis * p / Betrag::ONE_HUNDRED,
            Faktor::ProzentAus(k) => basis * w(k)? / Betrag::ONE_HUNDRED,
        };
        Some(match self.rundung {
            Rundung::Keine => x,
            Rundung::EuroAb => x.max(Betrag::ZERO).floor(),
            Rundung::CentAb => x.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::ToZero),
            Rundung::Vielfaches(m) => (x.max(Betrag::ZERO) / m).floor() * m,
        })
    }
}

/// The lines of a Körperschaftsteuerbescheid compared with the declaration (kb, "Vergleichszeilen je
/// Steuerart"): label, key of the Bescheid, key of the declared values.
pub const KST_ZEILEN: [(&str, &str, &str); 7] = [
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
    (
        "Abschlusszahlung Körperschaftsteuer",
        "abschlusszahlung_koerperschaftsteuer",
        "abschlusszahlung_koerperschaftsteuer",
    ),
    (
        "Abschlusszahlung Solidaritätszuschlag",
        "abschlusszahlung_solidaritaetszuschlag",
        "abschlusszahlung_solidaritaetszuschlag",
    ),
];

/// The formulas of the Körperschaftsteuerbescheid by the rates of the year (rule data `abschluss
/// ertragsteuern`): § 23 Abs. 1, § 31 Abs. 1 Satz 2 KStG; § 4 SolzG; § 36 Abs. 4 EStG.
pub fn kst_formeln(s: &decuma_abschluss::steuern::Saetze) -> Vec<Formel> {
    vec![
        Formel::mit(
            "koerperschaftsteuer",
            &["zu_versteuerndes_einkommen"],
            &[],
            Faktor::Prozent(s.koerperschaftsteuer),
            Rundung::EuroAb,
        ),
        Formel::mit(
            "solidaritaetszuschlag",
            &["koerperschaftsteuer"],
            &[],
            Faktor::Prozent(s.solidaritaetszuschlag),
            Rundung::CentAb,
        ),
        Formel::summe(
            "abschlusszahlung_koerperschaftsteuer",
            &["koerperschaftsteuer"],
            &["angerechnete_vorauszahlungen_koerperschaftsteuer"],
        ),
        Formel::summe(
            "abschlusszahlung_solidaritaetszuschlag",
            &["solidaritaetszuschlag"],
            &["angerechnete_vorauszahlungen_solidaritaetszuschlag"],
        ),
    ]
}

/// The lines of the Gewerbesteuermessbescheid.
pub const GEWST_MESS_ZEILEN: [(&str, &str); 5] = [
    ("Gewinn aus Gewerbebetrieb", "gewinn_aus_gewerbebetrieb"),
    ("Hinzurechnungen", "hinzurechnungen"),
    ("Kürzungen", "kuerzungen"),
    ("Gewerbeertrag, abgerundet", "gewerbeertrag_abgerundet"),
    ("Steuermessbetrag", "steuermessbetrag"),
];

/// The lines of the Gewerbesteuerbescheid of the Gemeinde: the Steuermessbetrag is the one of the
/// Messbescheid (its Grundlagenbescheid, § 351 Abs. 2, § 184 AO), compared there; here it only
/// carries the mark. Own line is the Hebesatz.
pub const GEWST_GEMEINDE_ZEILEN: [(&str, &str); 3] = [
    ("Steuermessbetrag des Messbescheids", "steuermessbetrag"),
    ("Hebesatz", "hebesatz_prozent"),
    ("Gewerbesteuer", "gewerbesteuer"),
];

/// § 11 Abs. 1 Satz 3 and Abs. 2, § 16 GewStG, by the rates of the year.
pub fn gewst_formeln(s: &decuma_abschluss::steuern::Saetze) -> Vec<Formel> {
    vec![
        Formel::mit(
            "gewerbeertrag_abgerundet",
            &["gewinn_aus_gewerbebetrieb", "hinzurechnungen"],
            &["kuerzungen", "gewerbeverlust"],
            Faktor::Eins,
            Rundung::Vielfaches(s.gewerbeertrag_rundung),
        ),
        Formel::mit(
            "steuermessbetrag",
            &["gewerbeertrag_abgerundet"],
            &[],
            Faktor::Prozent(s.steuermesszahl),
            Rundung::EuroAb,
        ),
        Formel::mit(
            "gewerbesteuer",
            &["steuermessbetrag"],
            &[],
            Faktor::ProzentAus("hebesatz_prozent".into()),
            Rundung::CentAb,
        ),
    ]
}

/// Every line present on both sides of a Körperschaftsteuerbescheid, with its difference.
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

/// The comparison over the lines (label, key of the Bescheid, key of the declared value); a line
/// present on one side only is not compared.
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
                bescheid_schluessel: b.clone(),
                bezeichnung: label.clone(),
                erklaert: x,
                bescheid: y,
                abweichung: y - x,
                folgt_aus: vec![],
                formula_result: None,
            })
        })
        .collect()
}

/// The rule "folgt aus Zeile" (kb verwaltung/steuerbescheid-pruefen-und-einspruch.md): a deviating
/// line with a formula whose result over the lines of the same Bescheid is exactly its amount
/// follows from the deviating lines it is computed from; a result that differs makes it an own
/// difference with `formula_result` (no tolerance). Lines without a formula are always own
/// differences. A line the Bescheid does not state is computed by its own formula, else it is the
/// declared value (`erklaert`, by key of the Bescheid).
pub fn markieren(
    zeilen: &mut [Zeile],
    formeln: &[Formel],
    bescheid: &dyn Fn(&str) -> Option<Betrag>,
    erklaert: &dyn Fn(&str) -> Option<Betrag>,
) {
    use std::collections::BTreeMap;
    let verglichen: BTreeMap<String, (String, bool)> = zeilen
        .iter()
        .map(|z| {
            (
                z.bescheid_schluessel.clone(),
                (z.bezeichnung.clone(), !z.abweichung.is_zero()),
            )
        })
        .collect();
    fn formel<'a>(fs: &'a [Formel], k: &str) -> Option<&'a Formel> {
        fs.iter().find(|f| f.schluessel == k)
    }
    fn wert(
        k: &str,
        tiefe: u8,
        fs: &[Formel],
        bescheid: &dyn Fn(&str) -> Option<Betrag>,
        erklaert: &dyn Fn(&str) -> Option<Betrag>,
    ) -> Option<Betrag> {
        bescheid(k).or_else(|| match formel(fs, k) {
            Some(f) if tiefe < 32 => f.wert(&|i| wert(i, tiefe + 1, fs, bescheid, erklaert)),
            _ => erklaert(k),
        })
    }
    // The nearest deviating compared lines, through lines that are not compared.
    fn ursachen(
        f: &Formel,
        tiefe: u8,
        fs: &[Formel],
        verglichen: &BTreeMap<String, (String, bool)>,
        out: &mut Vec<String>,
    ) {
        for i in f.eingaben() {
            match (verglichen.get(i), formel(fs, i)) {
                (Some((name, true)), _) if !out.contains(name) => out.push(name.clone()),
                (None, Some(g)) if tiefe < 32 => ursachen(g, tiefe + 1, fs, verglichen, out),
                _ => {}
            }
        }
    }
    for z in zeilen.iter_mut().filter(|z| !z.abweichung.is_zero()) {
        let Some(f) = formel(formeln, &z.bescheid_schluessel) else {
            continue;
        };
        let Some(x) = f.wert(&|i| wert(i, 0, formeln, bescheid, erklaert)) else {
            continue;
        };
        if x != z.bescheid {
            z.formula_result = Some(x);
            continue;
        }
        let mut von = vec![];
        ursachen(f, 0, formeln, &verglichen, &mut von);
        z.folgt_aus = von;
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
        let f = Formel::summe;
        markieren(
            &mut v,
            &[
                f("summe", &["a", "b"], &[]),
                f("rest", &["summe"], &["steuer_minus"]),
                f("zahl", &["rest"], &[]),
            ],
            &bes,
            &erkl,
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
        markieren(&mut w, &[], &bes, &erkl);
        assert!(w.iter().all(|z| z.folgt_aus.is_empty()));
    }
}
