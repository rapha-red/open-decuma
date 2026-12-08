//! Bescheide as pure functions (kb verwaltung/steuerbescheid-pruefen-und-einspruch.md, kb
//! fristen/feiertage-und-fristverschiebung.md): the Bekanntgabe and the end of the
//! Einspruchsfrist step by step, and the comparison of a Bescheid with the declared values.

use chrono::{Datelike, Days, Months, NaiveDate, Weekday};
use decuma_commands::{Code, Error};
use decuma_core::Betrag;
use decuma_mandant::fristen::{self, Kalender, Land};
use std::collections::BTreeMap;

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

/// The due day of an Abschlusszahlung (vw-zahl-022): the day the Bescheid names wins; only without it
/// one month after the presumed Bekanntgabe (§ 36 Abs. 4 Satz 1 EStG, § 122 Abs. 2 Nr. 1 AO), which is
/// rather too early (the Finanzamt counts from the day it posted the Bescheid).
pub fn abschluss_faellig(
    laut_bescheid: Option<NaiveDate>,
    bekanntgabe: Option<NaiveDate>,
    o: &Orte,
) -> Option<NaiveDate> {
    laut_bescheid.or(bekanntgabe.map(|b| ein_monat_nach(b, o)))
}

/// One line of the comparison.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BescheidZeile")]
pub struct Line {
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
    /// A function of the sum (the Tarif of the Einkommensteuer, the Solidaritätszuschlag with its
    /// Freigrenze); None where it cannot be computed.
    Funktion(Funktion),
}

#[derive(Clone)]
pub struct Funktion(pub std::sync::Arc<dyn Fn(Betrag) -> Option<Betrag> + Send + Sync>);

impl std::fmt::Debug for Funktion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Funktion")
    }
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
            Faktor::Funktion(f) => (f.0)(basis)?,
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
) -> Vec<Line> {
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
) -> Vec<Line> {
    zeilen
        .iter()
        .filter_map(|(label, b, e)| {
            let (x, y) = (erklaert(e)?, bescheid(b)?);
            Some(Line {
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
    zeilen: &mut [Line],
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
pub fn vergleich(erklaert: &dyn Fn(&str) -> Option<Betrag>, bescheid: &dyn Fn(&str) -> Option<Betrag>) -> Vec<Line> {
    let mut z = vergleich_alle(erklaert, bescheid);
    z.retain(|z| !z.abweichung.is_zero());
    z
}

/// One comparison line of the Einkommensteuerbescheid (rule data `einkommensteuer
/// bescheidvergleich`, schema at the top of its file).
#[derive(Clone, Debug, serde::Deserialize)]
pub struct EstZeile {
    pub schluessel: String,
    pub bezeichnung: String,
    #[serde(default)]
    pub je_person: bool,
    #[serde(default)]
    pub formel: Option<EstFormel>,
    #[serde(default)]
    pub nur_ohne: Vec<String>,
    #[serde(default)]
    pub erklaert_aus_formel: bool,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct EstFormel {
    #[serde(default)]
    pub plus: Vec<String>,
    #[serde(default)]
    pub minus: Vec<String>,
    #[serde(default)]
    pub funktion: Option<String>,
}

/// The rule data of the comparison of the Einkommensteuerbescheid.
#[derive(Clone, Debug)]
pub struct Est {
    pub zeilen: Vec<EstZeile>,
    /// The credited Solidaritätszuschlag and Kirchensteuer rounded up to full euro (configured rule).
    pub zuschlaege_aufrunden: bool,
}

impl Est {
    /// From the `inhalt` of the rule data version (the array of its entries).
    pub fn aus(inhalt: &serde_json::Value) -> Option<Self> {
        let eintraege = inhalt.as_array()?;
        let zeilen = eintraege
            .iter()
            .filter(|e| e.get("bezeichnung").is_some())
            .map(|e| serde_json::from_value(e.clone()).ok())
            .collect::<Option<Vec<EstZeile>>>()?;
        let rundung = eintraege
            .iter()
            .find(|e| e["schluessel"] == "rundung_anrechnung_zuschlaege")?;
        Some(Self {
            zeilen,
            zuschlaege_aufrunden: rundung["wert"] == "aufgerundet",
        })
    }
    /// Every line with its keys: a line per Person three times (one Person, Person A, Person B).
    fn erweitert(&self) -> Vec<(String, String, &EstZeile)> {
        self.zeilen
            .iter()
            .flat_map(|z| {
                let mut v = vec![(z.bezeichnung.clone(), z.schluessel.clone(), z)];
                if z.je_person {
                    for (k, l) in [("a", "A"), ("b", "B")] {
                        v.push((
                            format!("{} Person {l}", z.bezeichnung),
                            format!("{}_person_{k}", z.schluessel),
                            z,
                        ));
                    }
                }
                v
            })
            .collect()
    }
    /// The keys an input stands for (all lines of a line per Person).
    fn eingabe(&self, k: &str) -> Vec<String> {
        match self.zeilen.iter().find(|z| z.schluessel == k && z.je_person) {
            Some(_) => vec![k.into(), format!("{k}_person_a"), format!("{k}_person_b")],
            None => vec![k.into()],
        }
    }
}

/// What the formulas of the Einkommensteuer need beyond the lines: the rule data of the year, the
/// Splitting-Verfahren, the Land of the Kirchensteuer.
pub struct EstKontext<'a> {
    pub parameter: &'a decuma_einkommensteuer::Parameter,
    pub splitting: bool,
    pub land: Option<String>,
}

/// The comparison of an Einkommensteuerbescheid.
#[derive(Clone, Debug)]
pub struct EstVergleich {
    pub zeilen: Vec<Line>,
    /// Lines the Bescheid states without a declared value (Kirchensteuer per Person, Zinsen, a line
    /// the Erklärung does not hold): shown, not recomputed (label, amount).
    pub nur_im_bescheid: Vec<(String, Betrag)>,
}

/// The comparison of an Einkommensteuerbescheid with the declared values by the lines of the rule
/// data, marked by the rule "folgt aus Zeile" (kb einkommensteuer/einkommensteuerbescheid-vergleich.md).
/// A formula whose condition (`nur_ohne`) fails is dropped: the line is then an own comparison line
/// and a difference is never explained by another line. A declared Abrechnung missing from the
/// Erklärung is computed by its formula over the declared values, unless the Bescheid states an
/// input the declared side lacks (then it stays uncompared).
pub fn est_vergleich(
    est: &Est,
    k: &EstKontext,
    erklaert: &BTreeMap<String, Betrag>,
    bescheid: &BTreeMap<String, Betrag>,
) -> EstVergleich {
    let formeln = est_formeln(est, k, erklaert, bescheid);
    let erkl = est_erklaert(est, &formeln, erklaert, bescheid);
    let zeilen: Vec<(String, String, String)> =
        est.erweitert().into_iter().map(|(l, s, _)| (l, s.clone(), s)).collect();
    let b = |x: &str| bescheid.get(x).copied();
    let e = |x: &str| erkl.get(x).copied();
    let mut v = vergleich_zeilen(&zeilen, &e, &b);
    markieren(&mut v, &formeln, &b, &|x| Some(e(x).unwrap_or_default()));
    let nur_im_bescheid = zeilen
        .iter()
        .filter(|(_, s, _)| !erkl.contains_key(s))
        .filter_map(|(l, s, _)| Some((l.clone(), b(s)?)))
        .collect();
    EstVergleich {
        zeilen: v,
        nur_im_bescheid,
    }
}

/// The formulas of the lines that hold for this Bescheid.
pub fn est_formeln(
    est: &Est,
    k: &EstKontext,
    erklaert: &BTreeMap<String, Betrag>,
    bescheid: &BTreeMap<String, Betrag>,
) -> Vec<Formel> {
    let gesetzt = |x: &str| {
        [erklaert, bescheid]
            .iter()
            .any(|m| m.get(x).is_some_and(|b| !b.is_zero()))
    };
    est.zeilen
        .iter()
        .filter(|z| !z.nur_ohne.iter().any(|x| gesetzt(x)))
        .filter_map(|z| {
            let f = z.formel.as_ref()?;
            let ein = |v: &[String]| v.iter().flat_map(|x| est.eingabe(x)).collect::<Vec<_>>();
            // An input stated on neither side counts 0, but only beside one the Bescheid states or
            // computes: a formula over nothing explains nothing.
            let traegt = |x: &String| {
                bescheid.contains_key(x) || est.zeilen.iter().any(|y| &y.schluessel == x && y.formel.is_some())
            };
            if !ein(&f.plus).iter().chain(&ein(&f.minus)).any(traegt) {
                return None;
            }
            let p = k.parameter.clone();
            let (splitting, land) = (k.splitting, k.land.clone());
            let faktor = match f.funktion.as_deref() {
                None => Faktor::Eins,
                Some("tarif") => Faktor::Funktion(Funktion(std::sync::Arc::new(move |x| {
                    decuma_einkommensteuer::tarif::tarif(&p, x, splitting).ok()
                }))),
                Some("solidaritaetszuschlag") => Faktor::Funktion(Funktion(std::sync::Arc::new(move |x| {
                    decuma_einkommensteuer::tarif::solz(&p, x, splitting).ok()
                }))),
                Some("kirchensteuer") => Faktor::Funktion(Funktion(std::sync::Arc::new(move |x| {
                    decuma_einkommensteuer::veranlagung::kirchensteuer(&p, x, land.as_deref()).ok()
                }))),
                Some(_) => return None,
            };
            Some(Formel {
                schluessel: z.schluessel.clone(),
                plus: ein(&f.plus),
                minus: ein(&f.minus),
                faktor,
                rundung: Rundung::Keine,
            })
        })
        .collect()
}

/// The declared values completed by the lines computed from them (`erklaert_aus_formel`).
pub fn est_erklaert(
    est: &Est,
    formeln: &[Formel],
    erklaert: &BTreeMap<String, Betrag>,
    bescheid: &BTreeMap<String, Betrag>,
) -> BTreeMap<String, Betrag> {
    let mut erkl = erklaert.clone();
    for z in est.zeilen.iter().filter(|z| z.erklaert_aus_formel) {
        let Some(f) = formeln.iter().find(|f| f.schluessel == z.schluessel) else {
            continue;
        };
        let fehlt = f
            .plus
            .iter()
            .chain(&f.minus)
            .any(|x| bescheid.contains_key(x) && !erklaert.contains_key(x));
        if erkl.contains_key(&z.schluessel) || fehlt {
            continue;
        }
        if let Some(b) = f.wert(&|x| Some(erklaert.get(x).copied().unwrap_or_default())) {
            erkl.insert(z.schluessel.clone(), b);
        }
    }
    erkl
}

/// The payments of an Abrechnung line (`abrechnung_<steuer>` of the Einkommensteuer, positive an
/// Abschlusszahlung, negative an Erstattung; `abschlusszahlung_<steuer>` of the other taxes):
/// (Steuerart, label, amount as a positive number).
pub fn abrechnungen(zeilen: &BTreeMap<String, Betrag>) -> Vec<(String, String, Betrag)> {
    zeilen
        .iter()
        .filter_map(|(k, b)| {
            let (s, erstattung) = match (k.strip_prefix("abrechnung_"), k.strip_prefix("abschlusszahlung_")) {
                (Some(s), _) => (s, b.is_sign_negative()),
                (_, Some(s)) => (s, false),
                _ => return None,
            };
            if b.is_zero() {
                return None;
            }
            let art = if erstattung { "Erstattung" } else { "Abschlusszahlung" };
            Some((s.to_string(), format!("{art} {}", steuer_name(s)), b.abs()))
        })
        .collect()
}

/// The German name of a Steuerart key.
pub fn steuer_name(s: &str) -> String {
    match s {
        "koerperschaftsteuer" => "Körperschaftsteuer".into(),
        "gewerbesteuer" => "Gewerbesteuer".into(),
        "umsatzsteuer" => "Umsatzsteuer".into(),
        "solidaritaetszuschlag" => "Solidaritätszuschlag".into(),
        "einkommensteuer" => "Einkommensteuer".into(),
        "kirchensteuer" => "Kirchensteuer".into(),
        x => x.into(),
    }
}

/// Recording an Einkommensteuerbescheid for a year without a released or recorded Erklärung (an
/// estimate, § 162 AO): it stays recorded with its Einspruchsfrist, the comparison is refused.
pub fn ohne_erklaerung(jahr: i32, fristende: Option<NaiveDate>) -> Error {
    let tag = fristende.map(|d| decuma_commands::Sprache::De.tag(d));
    let (frist_en, frist_de) = match (&tag, fristende) {
        (Some(t), Some(d)) => (
            format!(" The Bescheid stays recorded and the end of the Einspruchsfrist ({d}) is in the calendar."),
            format!(" Der Bescheid bleibt erfasst, und das Ende der Einspruchsfrist ({t}) steht im Kalender."),
        ),
        _ => (String::new(), String::new()),
    };
    Error::new(
        Code::Conflict,
        format!("no comparison: no Einkommensteuererklärung for {jahr} is released or recorded.{frist_en}"),
    )
    .de(format!(
        "Ein Vergleich ist nicht möglich, weil für {jahr} keine Einkommensteuererklärung freigegeben oder erfasst ist.{frist_de}"
    ))
    .next("Release and file the Erklärung, or record the values of the Erklärung filed elsewhere with the Bescheid (angaben.erklaert).")
    .next_de("Erklärung freigeben und abgeben oder die Werte der anderswo abgegebenen Erklärung beim Bescheid eintragen")
}

/// The lines of one Bescheid kind in the order of the form, with their German labels: (Steuerart,
/// valid from, key, label).
type Zeilen = Vec<(&'static str, NaiveDate, Vec<(String, String)>)>;

/// The lines of every Bescheid kind in their order, newest version first: Körperschaftsteuer and Gewerbesteuer
/// by the lines above (kb, "Vergleichszeilen je Steuerart"), the Einkommensteuer by its rule data
/// `einkommensteuer bescheidvergleich`, the Umsatzsteuer by the fields of the Formulardefinition
/// USt 2 A in the wording of the form (`bezeichnung`), ordered by their line (`zeile`; a Nachtrag may
/// move a field). Read once from the rule files of the build.
fn alle_zeilen() -> &'static Zeilen {
    static Z: std::sync::LazyLock<Zeilen> = std::sync::LazyLock::new(|| {
        let feste = |l: &[(&str, &str)]| l.iter().map(|(l, k)| (k.to_string(), l.to_string())).collect();
        let kst: Vec<(&str, &str)> = KST_ZEILEN.iter().map(|(l, b, _)| (*l, *b)).collect();
        let gewst: Vec<(&str, &str)> = GEWST_MESS_ZEILEN
            .iter()
            .chain(&GEWST_GEMEINDE_ZEILEN)
            .copied()
            .collect();
        let mut v: Zeilen = vec![
            ("koerperschaftsteuer", NaiveDate::MIN, feste(&kst)),
            ("gewerbesteuer", NaiveDate::MIN, feste(&gewst)),
        ];
        for (art, kennung, ab, inhalt) in decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut()) {
            match (art.as_str(), kennung.as_str()) {
                ("einkommensteuer", "bescheidvergleich") => {
                    if let Some(est) = Est::aus(&inhalt) {
                        let z = est.erweitert().into_iter().map(|(l, k, _)| (k, l)).collect();
                        v.push(("einkommensteuer", ab, z));
                    }
                }
                ("formulardefinition", "ust2a") => {
                    let felder = inhalt
                        .as_array()
                        .and_then(|a| decuma_meldung::formular::Definition::aus_eintraegen("ust2a", ab, a).ok());
                    if let Some(mut d) = felder {
                        d.felder.sort_by_key(|f| f.zeile);
                        let z = d.felder.into_iter().map(|f| (f.schluessel, f.bezeichnung)).collect();
                        v.push(("umsatzsteuer", ab, z));
                    }
                }
                _ => {}
            }
        }
        v.sort_by_key(|a| std::cmp::Reverse(a.1));
        v
    });
    &Z
}

/// The German label of a Bescheid line by its key, of the Steuerart where known: the version of the
/// year, else the newest version holding the key (the values of a return filed elsewhere stand by
/// Kennzahl, and the Kennzahlen stay between years). None for a key no Bescheid kind has.
pub fn zeile_de(steuerart: Option<&str>, jahr: Option<i32>, key: &str) -> Option<String> {
    zeile(steuerart, jahr, key).map(|(_, l)| l.to_string())
}

/// The place of a Bescheid line in the order of the form, from the same lines as its label
/// ([`zeile_de`]); None for a key no Bescheid kind has.
pub fn zeile_rang(steuerart: Option<&str>, jahr: Option<i32>, key: &str) -> Option<usize> {
    zeile(steuerart, jahr, key).map(|(n, _)| n)
}

fn zeile(steuerart: Option<&str>, jahr: Option<i32>, key: &str) -> Option<(usize, &'static str)> {
    let ende = jahr
        .and_then(|j| NaiveDate::from_ymd_opt(j, 12, 31))
        .unwrap_or(NaiveDate::MAX);
    let passt = |(s, _, _): &&(&str, NaiveDate, Vec<(String, String)>)| steuerart.is_none_or(|x| x == *s);
    let finde = |z: &'static (&str, NaiveDate, Vec<(String, String)>)| {
        z.2.iter().position(|(k, _)| k == key).map(|n| (n, z.2[n].1.as_str()))
    };
    let alle = alle_zeilen();
    alle.iter()
        .filter(passt)
        .filter(|z| z.1 <= ende)
        .find_map(finde)
        .or_else(|| alle.iter().filter(passt).find_map(finde))
}

/// A German line label in the caller's language: English from [`ZEILEN_EN`], a line per Person
/// with its suffix; the German label where none is listed (the check below fails then).
pub fn zeile_lokal(de: &str, sp: decuma_commands::Sprache) -> String {
    if sp == decuma_commands::Sprache::De {
        return de.into();
    }
    let (basis, person) = [(" Person A", ", person A"), (" Person B", ", person B")]
        .iter()
        .find_map(|(d, e)| Some((de.strip_suffix(d)?, *e)))
        .unwrap_or((de, ""));
    ZEILEN_EN
        .iter()
        .find(|(d, _)| *d == basis)
        .map_or_else(|| de.to_string(), |(_, e)| format!("{e}{person}"))
}

/// The label of a Bescheid line by its key in the caller's language; a key no Bescheid kind has in
/// words.
pub fn zeile_name(steuerart: Option<&str>, jahr: Option<i32>, key: &str, sp: decuma_commands::Sprache) -> String {
    zeile_de(steuerart, jahr, key).map_or_else(|| key.replace('_', " "), |de| zeile_lokal(&de, sp))
}

/// The English labels of the Bescheid lines by their German label (the wording of the form or of
/// the kb table); terms of German tax law stay German (ADR 0048).
pub const ZEILEN_EN: &[(&str, &str)] = &[
    // Körperschaftsteuer
    (
        "zu versteuerndes Einkommen",
        "Taxable income (zu versteuerndes Einkommen)",
    ),
    ("Körperschaftsteuer", "Körperschaftsteuer"),
    ("Solidaritätszuschlag", "Solidaritätszuschlag"),
    (
        "angerechnete Vorauszahlungen Körperschaftsteuer",
        "Credited Vorauszahlungen of Körperschaftsteuer",
    ),
    (
        "angerechnete Vorauszahlungen Solidaritätszuschlag",
        "Credited Vorauszahlungen of Solidaritätszuschlag",
    ),
    (
        "Abschlusszahlung Körperschaftsteuer",
        "Final payment of Körperschaftsteuer",
    ),
    (
        "Abschlusszahlung Solidaritätszuschlag",
        "Final payment of Solidaritätszuschlag",
    ),
    // Gewerbesteuer
    ("Gewinn aus Gewerbebetrieb", "Profit from the Gewerbebetrieb"),
    ("Hinzurechnungen", "Hinzurechnungen (additions)"),
    ("Kürzungen", "Kürzungen (reductions)"),
    ("Gewerbeertrag, abgerundet", "Gewerbeertrag, rounded down"),
    ("Steuermessbetrag", "Steuermessbetrag"),
    (
        "Steuermessbetrag des Messbescheids",
        "Steuermessbetrag of the Messbescheid",
    ),
    ("Hebesatz", "Hebesatz (municipal rate)"),
    ("Gewerbesteuer", "Gewerbesteuer"),
    // Einkommensteuer
    ("Einkünfte aus nichtselbständiger Arbeit", "Income from employment"),
    ("Einkünfte aus selbständiger Arbeit", "Income from self-employment"),
    ("Einkünfte aus Gewerbebetrieb", "Income from a Gewerbebetrieb"),
    ("Einkünfte aus Kapitalvermögen", "Income from capital"),
    (
        "Einkünfte aus Vermietung und Verpachtung",
        "Income from letting and leasing",
    ),
    ("sonstige Einkünfte", "Other income (sonstige Einkünfte)"),
    ("Altersentlastungsbetrag", "Altersentlastungsbetrag (old-age relief)"),
    (
        "Entlastungsbetrag für Alleinerziehende",
        "Entlastungsbetrag for single parents",
    ),
    ("Sonderausgaben", "Sonderausgaben (special expenses)"),
    (
        "außergewöhnliche Belastungen",
        "Extraordinary burdens (außergewöhnliche Belastungen)",
    ),
    ("Verlustabzug", "Loss deduction (Verlustabzug)"),
    ("Freibeträge für Kinder", "Allowances for children"),
    (
        "nach § 3 Nr. 40 EStG steuerfreie Teile",
        "Parts tax-free under § 3 Nr. 40 EStG",
    ),
    ("tarifliche Einkommensteuer", "Einkommensteuer by the tariff"),
    (
        "Steuerermäßigung bei Einkünften aus Gewerbebetrieb",
        "Tax reduction for income from a Gewerbebetrieb",
    ),
    ("weitere Steuerermäßigungen", "Further tax reductions"),
    (
        "Steuer nach § 32d Abs. 3 und 4 EStG",
        "Tax under § 32d Abs. 3 and 4 EStG",
    ),
    ("Hinzurechnung Kindergeld", "Kindergeld added back"),
    ("festzusetzende Einkommensteuer", "Einkommensteuer to be assessed"),
    (
        "Bemessungsgrundlage Solidaritätszuschlag",
        "Bemessungsgrundlage of the Solidaritätszuschlag",
    ),
    (
        "Bemessungsgrundlage Kirchensteuer",
        "Bemessungsgrundlage of the Kirchensteuer",
    ),
    ("Kirchensteuer", "Kirchensteuer"),
    ("anzurechnende Lohnsteuer", "Lohnsteuer to be credited"),
    (
        "anzurechnender Solidaritätszuschlag zur Lohnsteuer",
        "Solidaritätszuschlag on the Lohnsteuer to be credited",
    ),
    (
        "anzurechnende Kirchensteuer zur Lohnsteuer",
        "Kirchensteuer on the Lohnsteuer to be credited",
    ),
    (
        "anzurechnende Kapitalertragsteuer",
        "Kapitalertragsteuer to be credited",
    ),
    (
        "anzurechnender Solidaritätszuschlag zur Kapitalertragsteuer",
        "Solidaritätszuschlag on the Kapitalertragsteuer to be credited",
    ),
    (
        "anzurechnende Kirchensteuer zur Kapitalertragsteuer",
        "Kirchensteuer on the Kapitalertragsteuer to be credited",
    ),
    (
        "angerechnete Vorauszahlungen Einkommensteuer",
        "Credited Vorauszahlungen of Einkommensteuer",
    ),
    (
        "angerechnete Vorauszahlungen Kirchensteuer",
        "Credited Vorauszahlungen of Kirchensteuer",
    ),
    (
        "Abschlusszahlung oder Erstattung Einkommensteuer",
        "Final payment or refund of Einkommensteuer",
    ),
    (
        "Abschlusszahlung oder Erstattung Solidaritätszuschlag",
        "Final payment or refund of Solidaritätszuschlag",
    ),
    (
        "Abschlusszahlung oder Erstattung Kirchensteuer",
        "Final payment or refund of Kirchensteuer",
    ),
    ("Zinsen nach § 233a AO", "Interest under § 233a AO"),
    ("Verspätungszuschlag", "Late filing surcharge (Verspätungszuschlag)"),
    // Umsatzsteuer, Vordruck USt 2 A
    ("Berichtigte Steuererklärung (1 = Ja)", "Corrected return (1 = yes)"),
    (
        "Besteuerung der Entgelte: 1 vereinbarte, 2 vereinnahmte Entgelte",
        "Taxation of the Entgelte: 1 agreed, 2 received Entgelte",
    ),
    (
        "Lieferungen und sonstige Leistungen zu 19 Prozent, Bemessungsgrundlage",
        "Supplies and other services at 19 percent, Bemessungsgrundlage",
    ),
    (
        "Lieferungen und sonstige Leistungen zu 7 Prozent, Bemessungsgrundlage",
        "Supplies and other services at 7 percent, Bemessungsgrundlage",
    ),
    (
        "Sonstige Leistungen nach § 3 Absatz 9a UStG zu 19 Prozent, Bemessungsgrundlage",
        "Other services under § 3 Absatz 9a UStG at 19 percent, Bemessungsgrundlage",
    ),
    (
        "Sonstige Leistungen nach § 3 Absatz 9a UStG zu 7 Prozent, Bemessungsgrundlage",
        "Other services under § 3 Absatz 9a UStG at 7 percent, Bemessungsgrundlage",
    ),
    ("Steuer zu Kennzahl 177", "Tax on Kennzahl 177"),
    ("Steuer zu Kennzahl 275", "Tax on Kennzahl 275"),
    ("Steuer zu Kennzahl 179", "Tax on Kennzahl 179"),
    ("Steuer zu Kennzahl 196", "Tax on Kennzahl 196"),
    ("Steuer zu Kennzahl 781", "Tax on Kennzahl 781"),
    ("Steuer zu Kennzahl 793", "Tax on Kennzahl 793"),
    ("Steuer zu Kennzahl 846", "Tax on Kennzahl 846"),
    ("Steuer zu Kennzahl 873", "Tax on Kennzahl 873"),
    ("Steuer zu Kennzahl 877", "Tax on Kennzahl 877"),
    (
        "Nachsteuer auf versteuerte Anzahlungen und ähnliche Beträge, Steuer infolge Wechsels der Besteuerungsform",
        "Additional tax on taxed prepayments and similar amounts, tax from a change of the form of taxation",
    ),
    ("Summe der Steuer Abschnitt B", "Total tax of section B"),
    ("Summe der Steuer Abschnitt D", "Total tax of section D"),
    ("Summe der Steuer Abschnitt G", "Total tax of section G"),
    (
        "Steuerfreie innergemeinschaftliche Lieferungen",
        "Tax-free intra-Community supplies",
    ),
    ("Umsätze nach § 19 Abs. 1 UStG", "Sales under § 19 Abs. 1 UStG"),
    (
        "Innergemeinschaftliche Erwerbe zu 19 Prozent, Bemessungsgrundlage",
        "Intra-Community acquisitions at 19 percent, Bemessungsgrundlage",
    ),
    (
        "Innergemeinschaftliche Erwerbe zu 7 Prozent, Bemessungsgrundlage",
        "Intra-Community acquisitions at 7 percent, Bemessungsgrundlage",
    ),
    (
        "Sonstige Leistungen eines im übrigen Gemeinschaftsgebiet ansässigen Unternehmers (§ 13b Abs. 1 UStG), Bemessungsgrundlage",
        "Other services of a business established elsewhere in the Community (§ 13b Abs. 1 UStG), Bemessungsgrundlage",
    ),
    (
        "Umsätze, die unter das Grunderwerbsteuergesetz fallen, Bemessungsgrundlage",
        "Sales under the Grunderwerbsteuergesetz, Bemessungsgrundlage",
    ),
    (
        "Andere Leistungen (§ 13b Abs. 2 UStG), Bemessungsgrundlage",
        "Other services (§ 13b Abs. 2 UStG), Bemessungsgrundlage",
    ),
    (
        "Steuerpflichtige Umsätze, für die der Leistungsempfänger die Steuer schuldet",
        "Taxable sales for which the recipient owes the tax",
    ),
    (
        "Nicht steuerbare sonstige Leistungen (§ 18b Satz 1 Nr. 2 UStG)",
        "Other services not taxable in Germany (§ 18b Satz 1 Nr. 2 UStG)",
    ),
    (
        "Übrige nicht steuerbare Umsätze (Leistungsort nicht im Inland)",
        "Other sales not taxable in Germany (place of supply abroad)",
    ),
    (
        "Vorsteuerbeträge aus Rechnungen von anderen Unternehmern",
        "Input VAT from invoices of other businesses",
    ),
    (
        "Vorsteuerbeträge aus dem innergemeinschaftlichen Erwerb von Gegenständen",
        "Input VAT from intra-Community acquisitions of goods",
    ),
    (
        "Entstandene Einfuhrumsatzsteuer",
        "Einfuhrumsatzsteuer incurred (import VAT)",
    ),
    (
        "Vorsteuerbeträge aus Leistungen im Sinne des § 13b UStG",
        "Input VAT from services under § 13b UStG",
    ),
    ("Summe der Vorsteuerbeträge", "Total input VAT"),
    ("Umsatzsteuer aus Zeile 41", "Umsatzsteuer from line 41"),
    ("Umsatzsteuer aus Zeile 62", "Umsatzsteuer from line 62"),
    (
        "Umsatzsteuer nach § 13b UStG aus Zeile 74",
        "Umsatzsteuer under § 13b UStG from line 74",
    ),
    ("Zwischensumme", "Subtotal"),
    (
        "Abziehbare Vorsteuerbeträge aus Zeile 93",
        "Deductible input VAT from line 93",
    ),
    ("Verbleibender Betrag", "Remaining amount"),
    (
        "In Rechnungen unrichtig oder unberechtigt ausgewiesene Steuerbeträge (§ 14c UStG)",
        "Tax amounts shown wrongly or without entitlement in invoices (§ 14c UStG)",
    ),
    ("Umsatzsteuer", "Umsatzsteuer"),
    (
        "Verbleibende Umsatzsteuer oder verbleibender Überschuss",
        "Remaining Umsatzsteuer or remaining surplus",
    ),
    (
        "Vorauszahlungssoll (in einer berichtigten Erklärung: die bisher festgesetzte Umsatzsteuer)",
        "Vorauszahlungssoll (in a corrected return: the Umsatzsteuer assessed so far)",
    ),
    (
        "Abschlusszahlung oder Erstattungsanspruch",
        "Final payment or refund claim",
    ),
];

/// The Meldungsart of the Erklärung a Bescheid of the Steuerart answers.
pub fn meldungsart(steuerart: &str) -> Option<&'static str> {
    Some(match steuerart {
        "koerperschaftsteuer" => "koerperschaftsteuererklaerung",
        "umsatzsteuer" => "umsatzsteuererklaerung",
        "gewerbesteuer" => "gewerbesteuererklaerung",
        "einkommensteuer" => "einkommensteuer",
        _ => return None,
    })
}

/// A filed Meldung a Bescheid can belong to: transmitted, or recorded as filed elsewhere.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BescheidFiled")]
pub struct Filed {
    pub meldung: String,
    pub steuerart: String,
    pub year: i32,
    /// The Steuernummer it was filed under, where known.
    pub steuernummer: Option<String>,
    /// For an Einkommensteuererklärung of one spouse: a or b (`angaben.person` of `bescheid.record`).
    pub person: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BescheidAssignment")]
#[serde(rename_all = "snake_case")]
pub enum Assignment {
    /// One filed Meldung of the tax and year.
    Proposed,
    /// No filed Meldung of the tax and year.
    NoMatch,
    /// More than one: the person chooses.
    Ambiguous,
    /// The one filed Meldung of the tax and year was filed under another Steuernummer.
    SteuernummerDiffers,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BescheidAssigned")]
pub struct Assigned {
    pub outcome: Assignment,
    pub proposed: Option<Filed>,
}

/// The filed Meldung a Bescheid belongs to by Steuerart and year, and the Steuernummer where both
/// sides know it (kb verwaltung/steuerbescheid-pruefen-und-einspruch.md, Prüfliste 1). Only one
/// candidate is proposed; the Steuernummer is compared by its digits, so its notation does not
/// matter, and one without digits counts as unknown.
pub fn assign(steuerart: &str, year: i32, steuernummer: Option<&str>, filed: &[Filed]) -> Assigned {
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    let c: Vec<&Filed> = filed
        .iter()
        .filter(|f| f.steuerart == steuerart && f.year == year)
        .collect();
    let (outcome, proposed) = match c.as_slice() {
        [] => (Assignment::NoMatch, None),
        [f] if steuernummer
            .map(digits)
            .zip(f.steuernummer.as_deref().map(digits))
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && a != b) =>
        {
            (Assignment::SteuernummerDiffers, None)
        }
        [f] => (Assignment::Proposed, Some((*f).clone())),
        _ => (Assignment::Ambiguous, None),
    };
    Assigned { outcome, proposed }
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

    /// Every line of every Bescheid kind has a label in German and English, and every English
    /// label belongs to a line (#69): a key without one fails here.
    #[test]
    fn every_bescheid_line_has_a_german_and_an_english_label() {
        let mut fehlt = vec![];
        let mut benutzt = std::collections::BTreeSet::new();
        for (steuerart, ab, zeilen) in alle_zeilen() {
            for (k, de) in zeilen {
                let basis = de.trim_end_matches(" Person A").trim_end_matches(" Person B");
                match ZEILEN_EN.iter().find(|(d, _)| *d == basis) {
                    _ if de.trim().is_empty() || k == de => {
                        fehlt.push(format!("{steuerart} {ab} {k}: no German label"))
                    }
                    Some((d, e)) if !e.trim().is_empty() && !e.contains(['—', '!']) => {
                        benutzt.insert(*d);
                    }
                    _ => fehlt.push(format!("{steuerart} {ab} {k}: no English label for \"{de}\"")),
                }
            }
        }
        for (d, _) in ZEILEN_EN.iter().filter(|(d, _)| !benutzt.contains(d)) {
            fehlt.push(format!("English label of no line: {d}"));
        }
        assert!(
            [
                "koerperschaftsteuer",
                "gewerbesteuer",
                "einkommensteuer",
                "umsatzsteuer"
            ]
            .iter()
            .all(|s| alle_zeilen().iter().any(|z| z.0 == *s))
        );
        assert!(fehlt.is_empty(), "{}", fehlt.join("\n"));
        let sp = decuma_commands::Sprache::En;
        assert_eq!(
            zeile_name(Some("umsatzsteuer"), Some(2025), "820", sp),
            "Final payment or refund claim"
        );
        assert_eq!(
            zeile_name(Some("umsatzsteuer"), Some(2026), "z93", decuma_commands::Sprache::De),
            "Summe der Vorsteuerbeträge"
        );
        assert_eq!(
            zeile_name(None, None, "kirchensteuer_person_b", sp),
            "Kirchensteuer, person B"
        );
        // The order of the form: line 24 (177 before its tax), 93, 124 (816), 125, 126 (820).
        let mut keys = ["820", "z93", "z125", "z24.steuer", "816", "177"];
        keys.sort_by_key(|k| zeile_rang(Some("umsatzsteuer"), Some(2026), k));
        assert_eq!(keys, ["177", "z24.steuer", "z93", "816", "z125", "820"]);
    }

    fn filed(meldung: &str, steuerart: &str, year: i32, steuernummer: Option<&str>) -> Filed {
        Filed {
            meldung: meldung.into(),
            steuerart: steuerart.into(),
            year,
            steuernummer: steuernummer.map(Into::into),
            person: None,
        }
    }

    const STNR: &str = "12/345/67890"; // leakguard: allow (synthetic)

    fn list() -> Vec<Filed> {
        vec![
            filed("kst-2025", "koerperschaftsteuer", 2025, Some(STNR)),
            filed("gewst-2025", "gewerbesteuer", 2025, Some(STNR)),
            filed("kst-2024", "koerperschaftsteuer", 2024, Some(STNR)),
        ]
    }

    /// #58 assignment, unique match (kb verwaltung/steuerbescheid-pruefen-und-einspruch.md,
    /// Prüfliste 1: Steuerart, Jahr, Steuernummer): tax and year name one filed Meldung; the same
    /// Steuernummer in another notation still matches, another one proposes nothing.
    #[test]
    fn tax_and_year_name_one_filed_meldung() {
        let a = assign("koerperschaftsteuer", 2025, Some(&STNR.replace('/', " ")), &list());
        assert_eq!(a.proposed.as_ref().map(|f| f.meldung.as_str()), Some("kst-2025"));
        assert_eq!(a.outcome, Assignment::Proposed);
        let other = "98/765/43210"; // leakguard: allow (synthetic)
        let a = assign("koerperschaftsteuer", 2025, Some(other), &list());
        assert_eq!((a.proposed, a.outcome), (None, Assignment::SteuernummerDiffers));
    }

    #[test]
    fn no_filed_meldung_of_the_tax_and_year_proposes_nothing() {
        let a = assign("umsatzsteuer", 2025, None, &list());
        assert_eq!((a.proposed, a.outcome), (None, Assignment::NoMatch));
    }

    /// Two Erklärungen of the year (spouses under Einzelveranlagung): none is guessed.
    #[test]
    fn two_candidates_propose_nothing() {
        let mut l = list();
        l.push(filed("est-2025-a", "einkommensteuer", 2025, None));
        l.push(filed("est-2025-b", "einkommensteuer", 2025, None));
        let a = assign("einkommensteuer", 2025, None, &l);
        assert_eq!((a.proposed, a.outcome), (None, Assignment::Ambiguous));
    }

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
