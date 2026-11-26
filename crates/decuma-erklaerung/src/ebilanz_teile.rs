//! The two report parts of the E-Bilanz besides Bilanz, GuV and Kontennachweis (kb
//! jahresabschluss/e-bilanz-betriebsvermoegensvergleich-und-anlagenspiegel.md): the steuerlicher
//! Betriebsvermögensvergleich of a Körperschaft and the Anlagenspiegel (brutto). Pure; the Commands
//! feed it the books and the person's answers, the writer (`ebilanz_xbrl`) puts it into the instance.
//! Element names are identifiers of the official taxonomy 6.9. Nothing here balances: where the
//! parts do not add up the caller asks, with the difference.

use std::collections::BTreeMap;

use decuma_abschluss::regeln::Regeln;
use decuma_abschluss::verzeichnis::{Anlage, Spiegelzeile, spiegel};
use decuma_buchhaltung::anlage::{Behandlung, Rundung};
use decuma_core::Betrag;
use serde::Serialize;

use crate::ebilanz::Position;

/// A value, or NIL when there is none: a Mussfeld without a value is NIL, never 0,00.
fn wert(b: Betrag) -> Option<Betrag> {
    (!b.is_zero()).then_some(b)
}

/// What the Betriebsvermögensvergleich is computed from.
pub struct BvvEingabe {
    /// Eigenkapital of the Schlussbilanz less the Fehlbetrag not covered by equity.
    pub ende: Betrag,
    /// Jahresüberschuss (Jahresfehlbetrag negative) of the GuV.
    pub jahresueberschuss: Betrag,
    /// Betriebsvermögen at the end of the previous year (books, or the person's answer).
    pub vorjahr: Betrag,
    /// The person's Kapitalanpassung (zero: none).
    pub kapitalanpassung: Betrag,
    /// Open distributions resolved in the year, as a positive amount.
    pub ausschuettung: Betrag,
    /// Contributions of the year booked on an equity Konto, as a positive amount.
    pub einlage: Betrag,
}

/// The seven positions of a Körperschaft (`BVV.profitLoss.EStG6b` never: it is foreign to the legal
/// form). `None` is NIL.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Bvv {
    #[serde(rename = "result")]
    pub ergebnis: Betrag,
    #[serde(rename = "end")]
    pub ende: Betrag,
    pub vorjahr_summe: Option<Betrag>,
    #[serde(rename = "prior_year")]
    pub vorjahr: Option<Betrag>,
    pub kapitalanpassung: Option<Betrag>,
    pub ausschuettung: Option<Betrag>,
    pub einlage: Option<Betrag>,
}

impl Bvv {
    /// The facts in the order of the taxonomy.
    pub fn fakten(&self) -> [(&'static str, Option<Betrag>); 7] {
        [
            ("BVV.profitLoss", Some(self.ergebnis)),
            ("BVV.profitLoss.assetsCurrentYear", Some(self.ende)),
            ("BVV.profitLoss.assetsPreviousYear", self.vorjahr_summe),
            ("BVV.profitLoss.assetsPreviousYear.assets", self.vorjahr),
            (
                "BVV.profitLoss.assetsPreviousYear.capAdjustments",
                self.kapitalanpassung,
            ),
            ("BVV.profitLoss.withdrawalDistrib", self.ausschuettung),
            ("BVV.profitLoss.contribution", self.einlage),
        ]
    }
}

/// The result by the rule of the taxonomy: end, less previous year and Kapitalanpassung, plus
/// distributions, less contributions. Err: the difference to the Jahresüberschuss of the GuV; no
/// amount is set to balance it.
pub fn bvv(e: &BvvEingabe) -> Result<Bvv, Betrag> {
    let ergebnis = e.ende - (e.vorjahr + e.kapitalanpassung) + e.ausschuettung - e.einlage;
    if ergebnis != e.jahresueberschuss {
        return Err(ergebnis - e.jahresueberschuss);
    }
    let (vorjahr, kapitalanpassung) = (wert(e.vorjahr), wert(e.kapitalanpassung));
    Ok(Bvv {
        ergebnis,
        ende: e.ende,
        vorjahr_summe: (vorjahr.is_some() || kapitalanpassung.is_some()).then_some(e.vorjahr + e.kapitalanpassung),
        vorjahr,
        kapitalanpassung,
        ausschuettung: wert(e.ausschuettung),
        einlage: wert(e.einlage),
    })
}

/// The row of the table that holds the whole Anlagevermögen.
pub const WURZEL: &str = "bs.ass.fixAss";

/// The 17 columns every reported row carries, with a value or as NIL (4 Summenmussfelder, 13
/// Mussfelder).
pub const MUSS: [&str; 17] = [
    "all",
    "gross",
    "grossCost.beginning",
    "gross.addition",
    "gross.movements",
    "accDepr",
    "accDepr.beginning",
    "accDepr.DeprPeriod",
    "accDepr.DeprPeriod.regular",
    "accDepr.DeprPeriod.extraordinary",
    "accDepr.DeprPeriod.impairment",
    "accDepr.DeprPeriod.EStG7g_2",
    "accDepr.DeprPeriod.EStG6b_3",
    "accDepr.addition",
    "accDepr.release",
    "accDepr.movements",
    "revaluation",
];

/// Columns written only with a value.
const OPTIONAL: [&str; 3] = ["gross.release", "accDepr.DeprPeriod.misc", "all_Prev_period"];

/// All columns in the order of the instance.
pub fn spalten() -> impl Iterator<Item = &'static str> {
    [
        "all",
        "gross",
        "grossCost.beginning",
        "gross.addition",
        "gross.release",
        "gross.movements",
        "accDepr",
        "accDepr.beginning",
        "accDepr.DeprPeriod",
        "accDepr.DeprPeriod.regular",
        "accDepr.DeprPeriod.extraordinary",
        "accDepr.DeprPeriod.impairment",
        "accDepr.DeprPeriod.EStG7g_2",
        "accDepr.DeprPeriod.EStG6b_3",
        "accDepr.DeprPeriod.misc",
        "accDepr.addition",
        "accDepr.release",
        "accDepr.movements",
        "revaluation",
        "all_Prev_period",
    ]
    .into_iter()
}

/// The column of the Abschreibung of an immediate write-off and of the release of a pool (rule data
/// parameter `abschreibungsart_sofort_und_aufloesung`, default regular, one choice for the whole
/// data set): the taxonomy names only linear and degressive depreciation under regular, and misc
/// is the catch-all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sofortart {
    Regular,
    Misc,
}

impl Sofortart {
    pub fn aus(s: &str) -> Self {
        if s == "misc" { Self::Misc } else { Self::Regular }
    }
    fn spalte(self) -> &'static str {
        match self {
            Self::Regular => "accDepr.DeprPeriod.regular",
            Self::Misc => "accDepr.DeprPeriod.misc",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Zeile {
    /// The member of the row axis: a position of the Anlagevermögen.
    pub position: String,
    /// Column to value; None is NIL; a column not listed is not in the data set.
    #[serde(rename = "columns")]
    pub spalten: BTreeMap<&'static str, Option<Betrag>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Anlagenspiegel {
    #[serde(rename = "rows")]
    pub zeilen: Vec<Zeile>,
}

/// The columns of a position with stock or movement.
fn blatt(s: &Spiegelzeile, art: Sofortart) -> BTreeMap<&'static str, Betrag> {
    let mut m = BTreeMap::new();
    let mut put = |k: &'static str, v: Betrag| {
        if !v.is_zero() {
            m.insert(k, v);
        }
    };
    put("grossCost.beginning", s.anschaffungskosten_beginn);
    put("gross.addition", s.zugaenge);
    put("gross.release", s.abgaenge);
    put("accDepr.beginning", s.abschreibungen_beginn);
    put(art.spalte(), s.abschreibungen_jahr);
    put("accDepr.DeprPeriod", s.abschreibungen_jahr);
    put("accDepr.release", s.abschreibungen_abgaenge);
    if !(s.anschaffungskosten_beginn.is_zero() && s.zugaenge.is_zero() && s.abgaenge.is_zero()) {
        m.insert("gross", s.anschaffungskosten_ende);
    }
    if !(s.abschreibungen_beginn.is_zero() && s.abschreibungen_jahr.is_zero() && s.abschreibungen_abgaenge.is_zero()) {
        m.insert("accDepr", s.abschreibungen_ende);
    }
    m.insert("all", s.buchwert_ende);
    if !s.anschaffungskosten_beginn.is_zero() {
        m.insert("all_Prev_period", s.buchwert_vorjahr);
    }
    m
}

fn leer(s: &Spiegelzeile) -> bool {
    [
        s.anschaffungskosten_beginn,
        s.zugaenge,
        s.abgaenge,
        s.abschreibungen_beginn,
        s.abschreibungen_jahr,
        s.abschreibungen_abgaenge,
        s.buchwert_ende,
    ]
    .iter()
    .all(Betrag::is_zero)
}

/// The Anlagenspiegel from the rows per position: every position with stock or movement and every
/// position above it up to the Anlagevermögen as the sum of its rows; each row with the 17 columns
/// as a value or NIL. Without any row: the one row of the whole Anlagevermögen with book value 0,00
/// and 16 NIL (kb "Gesellschaft ohne Anlagevermögen").
pub fn anlagenspiegel(zeilen: &[(String, Spiegelzeile)], positionen: &[Position], art: Sofortart) -> Anlagenspiegel {
    let eltern: BTreeMap<&str, &str> = positionen
        .iter()
        .filter_map(|p| Some((p.name.as_str(), p.eltern.as_deref()?)))
        .collect();
    let mut summen: BTreeMap<String, BTreeMap<&'static str, Betrag>> = BTreeMap::new();
    for (pos, s) in zeilen.iter().filter(|(_, s)| !leer(s)) {
        let b = blatt(s, art);
        let mut p = pos.as_str();
        loop {
            let z = summen.entry(p.to_string()).or_default();
            for (k, v) in &b {
                *z.entry(*k).or_default() += *v;
            }
            match eltern.get(p) {
                Some(e) if p != WURZEL => p = e,
                _ => break,
            }
        }
    }
    if summen.is_empty() {
        summen.insert(WURZEL.into(), BTreeMap::from([("all", Betrag::ZERO)]));
    }
    Anlagenspiegel {
        zeilen: summen
            .into_iter()
            .map(|(position, m)| Zeile {
                position,
                spalten: MUSS
                    .iter()
                    .copied()
                    .chain(OPTIONAL)
                    .filter_map(|k| match m.get(k) {
                        Some(v) => Some((k, Some(*v))),
                        None if MUSS.contains(&k) => Some((k, None)),
                        None => None,
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// The assets as rows per position of the taxonomy: the position of a Konto is the one the Konto
/// has in the Bilanz (same mapping), so the row ties to it. A pool does not show a disposal (§ 6
/// Abs. 2a Satz 3 EStG), and a GWG as a disposal in the year of its write-off only with
/// `gwg_abgang` (the setting of the Mandant for both Anlagenspiegel, default none;
/// decuma_abschluss::befehle::gwg_als_abgang). Err: the Konten
/// without a position.
pub fn anlagen_zeilen(
    anlagen: &[Anlage],
    position_von: impl Fn(&str) -> Option<String>,
    jahr: i32,
    r: &Regeln,
    wj_monat: u32,
    rundung: Rundung,
    gwg_abgang: bool,
) -> Result<Vec<(String, Spiegelzeile)>, Vec<String>> {
    let mut je: BTreeMap<String, Vec<Anlage>> = BTreeMap::new();
    let mut ohne = vec![];
    for a in anlagen {
        let mut a = a.clone();
        if a.behandlung() == Behandlung::Sammelposten {
            a.abgang = None;
        }
        match position_von(&a.konto) {
            Some(p) if p.starts_with(WURZEL) => je.entry(p).or_default().push(a),
            _ => ohne.push(a.konto.clone()),
        }
    }
    if !ohne.is_empty() {
        ohne.sort();
        ohne.dedup();
        return Err(ohne);
    }
    Ok(je
        .into_iter()
        .map(|(p, a)| {
            let s = spiegel(&p, &a, jahr, r, wj_monat, rundung, gwg_abgang);
            (p, s)
        })
        .collect())
}

/// A row whose book value differs from the position in the Bilanz: (position, `all`, Bilanz).
pub type Abweichung = (String, Betrag, Betrag);

/// The rows against the Bilanz: for every row the book value must equal the value of the position
/// (no value counts as nil). An asset not shown in the books, or books without the asset, differ.
pub fn abgleich(sp: &Anlagenspiegel, bilanz: &BTreeMap<String, Betrag>) -> Vec<Abweichung> {
    sp.zeilen
        .iter()
        .filter_map(|z| {
            let all = z.spalten.get("all").copied().flatten().unwrap_or_default();
            let b = bilanz.get(&z.position).copied().unwrap_or_default();
            (all != b).then(|| (z.position.clone(), all, b))
        })
        .collect()
}
