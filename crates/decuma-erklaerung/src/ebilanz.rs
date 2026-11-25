//! The run of the E-Bilanz over a stored Jahresabschluss (kb jahresabschluss/e-bilanz-taxonomie.md,
//! "Regeln für den Lauf"): every Sachkonto with a balance has exactly one target position or the run
//! is refused naming the Konten; values sit at the deepest level and every position above is
//! computed by the calculation weights; a Mussfeld without a value is NIL, never zero; Aktiva equals
//! Passiva and the result of the GuV equals the position in the Bilanz; the Kontennachweis comes from
//! the same assignment, and the share of catch-all positions is returned. The positions (tree,
//! weights, sides, requirements) are read from the official taxonomy at build time, never edited.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use decuma_core::Betrag;
use serde::Serialize;

/// One taxonomy version and the Wirtschaftsjahre it serves (kb, table "Welche Taxonomieversion").
#[derive(Clone, Debug)]
pub struct Version {
    pub kennung: String,
    /// Regular case: Wirtschaftsjahre that begin after this day.
    pub regel_beginn_nach: NaiveDate,
    /// Not objected to for Wirtschaftsjahre that begin after this day.
    pub auch_beginn_nach: NaiveDate,
    /// Last used for Wirtschaftsjahre that end before this day.
    pub letztmalig_ende_vor: NaiveDate,
    /// From this day real cases can be transmitted.
    pub echtfaelle_ab: NaiveDate,
}

/// The allowed versions of a Wirtschaftsjahr and the proposal: of two allowed the older one while
/// the newer accepts test cases only on the day of the run.
pub fn versionen(alle: &[Version], beginn: NaiveDate, ende: NaiveDate, am: NaiveDate) -> (Vec<String>, Option<String>) {
    let ok: Vec<&Version> = alle
        .iter()
        .filter(|v| beginn > v.auch_beginn_nach && ende < v.letztmalig_ende_vor)
        .collect();
    let vorschlag = ok
        .iter()
        .rev()
        .find(|v| am >= v.echtfaelle_ab)
        .or(ok.first())
        .map(|v| v.kennung.clone());
    (ok.iter().map(|v| v.kennung.clone()).collect(), vorschlag)
}

const GUV: &str = "is.netIncome";
const BILANZ_ERGEBNIS: &str = "bs.eqLiab.equity.netIncome";

/// A position of the taxonomy as the run needs it.
#[derive(Clone, Debug)]
pub struct Position {
    pub name: String,
    pub eltern: Option<String>,
    pub gewicht: i32,
    /// true: debit (Soll) side.
    pub soll: bool,
    pub mussfeld: bool,
    /// "nicht zuordenbar" or "ohne Zuordnung".
    pub auffang: bool,
    /// Period type instant (Bilanz) or duration (GuV).
    pub stichtag: bool,
}

/// The sign of a Konto balance in the Kontennachweis (parameter `vorzeichen_kontennachweis`):
/// neither the Leitfaden nor the official examples settle it; the value of the position is the
/// same either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vorzeichen {
    /// The balance as added into the position (Leitfaden A.13): the sum of the balances of a
    /// position equals its value.
    Position,
    /// The balance as the books carry it (Soll positive).
    Buchfuehrung,
}

/// The rule data `abschluss ebilanz` of a year for one Kontenrahmen.
pub struct Regeldaten {
    pub versionen: Vec<Version>,
    pub zuordnung: Vec<Zuordnung>,
    pub positionen: Vec<Position>,
    pub vorzeichen: Vorzeichen,
    /// Kind of Abschreibung of an immediate write-off and a pool release (reservation list).
    pub sofortart: crate::ebilanz_teile::Sofortart,
    /// Whether a GWG written off at once also shows as a disposal in its year (reservation list).
    pub gwg_abgang: bool,
}

pub fn regeldaten(e: &[serde_json::Value], kontenrahmen: &str) -> Option<Regeldaten> {
    let d = |v: &serde_json::Value, k: &str| v[k].as_str()?.parse::<NaiveDate>().ok();
    let typ = |t: &'static str| e.iter().filter(move |x| x["typ"] == t);
    let mut versionen = vec![];
    for x in typ("version") {
        versionen.push(Version {
            kennung: x["schluessel"].as_str()?.into(),
            regel_beginn_nach: d(x, "regel_beginn_nach")?,
            auch_beginn_nach: d(x, "auch_beginn_nach")?,
            letztmalig_ende_vor: d(x, "letztmalig_ende_vor")?,
            echtfaelle_ab: d(x, "echtfaelle_ab")?,
        });
    }
    let mut zuordnung = vec![];
    for x in typ("zuordnung").filter(|x| x["kontenrahmen"] == kontenrahmen) {
        zuordnung.push(Zuordnung {
            konto: x["konto"].as_str()?.into(),
            steuerschluessel: x["steuerschluessel"].as_str().map(Into::into),
            soll: x["soll"].as_str()?.into(),
            haben: x["haben"].as_str()?.into(),
        });
    }
    let mut positionen = vec![];
    for x in typ("position") {
        positionen.push(Position {
            name: x["schluessel"].as_str()?.into(),
            eltern: x["eltern"].as_str().map(Into::into),
            gewicht: x["gewicht"].as_i64().unwrap_or(1) as i32,
            soll: x["seite"] == "soll",
            mussfeld: x["mussfeld"].as_bool() == Some(true),
            auffang: x["auffang"].as_bool() == Some(true),
            stichtag: x["stichtag"].as_bool() == Some(true),
        });
    }
    let vorzeichen =
        match typ("parameter").find(|x| x["schluessel"] == "vorzeichen_kontennachweis")?["wert"].as_str()? {
            "buchfuehrung" => Vorzeichen::Buchfuehrung,
            _ => Vorzeichen::Position,
        };
    let param = |k: &str| {
        typ("parameter").find(|x| x["schluessel"] == k)?["wert"]
            .as_str()
            .map(String::from)
    };
    Some(Regeldaten {
        versionen,
        zuordnung,
        positionen,
        vorzeichen,
        sofortart: crate::ebilanz_teile::Sofortart::aus(&param("abschreibungsart_sofort_und_aufloesung")?),
        gwg_abgang: param("gwg_abgang_im_zugangsjahr")? == "abgang",
    })
}

/// A Sachkonto with its balance (Soll positive) and, where the taxonomy is finer than the Konto,
/// the Steuerschlüssel of its lines (a Konto with lines of two keys comes as two balances).
#[derive(Clone, Debug)]
pub struct Saldo {
    pub konto: String,
    pub bezeichnung: String,
    pub saldo: Betrag,
    pub steuerschluessel: Option<String>,
}

/// A mapping row: Konto (or range `4400-4499`), optional key, the position for a debit and for a
/// credit balance.
#[derive(Clone, Debug)]
pub struct Zuordnung {
    pub konto: String,
    pub steuerschluessel: Option<String>,
    pub soll: String,
    pub haben: String,
}

fn trifft(z: &Zuordnung, s: &Saldo) -> bool {
    let im = match z.konto.split_once('-') {
        Some((a, b)) => s.konto.as_str() >= a && s.konto.as_str() <= b && s.konto.len() == a.len(),
        None => z.konto == s.konto,
    };
    im && (z.steuerschluessel.is_none() || z.steuerschluessel == s.steuerschluessel)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Nachweis {
    pub position: String,
    pub konto: String,
    pub bezeichnung: String,
    pub saldo: Betrag,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Lauf {
    /// Every position with a value, leaves and computed sums.
    pub werte: BTreeMap<String, Betrag>,
    /// Mussfelder beside a position with a value that have none: NIL.
    pub nil: Vec<String>,
    pub kontennachweis: Vec<Nachweis>,
    /// Konten on catch-all positions and their share of the absolute amounts.
    pub auffang_konten: Vec<String>,
    pub auffang_anteil: Betrag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fehler {
    OhneZuordnung(Vec<String>),
    AktivaPassiva { aktiva: Betrag, passiva: Betrag },
    Jahresergebnis { guv: Betrag, bilanz: Betrag },
}

/// The checks of the Bilanz (kb Regel 4).
pub fn pruefen(aktiva: Betrag, passiva: Betrag, guv: Betrag, bilanz: Betrag) -> Result<(), Fehler> {
    if aktiva != passiva {
        return Err(Fehler::AktivaPassiva { aktiva, passiva });
    }
    if guv != bilanz {
        return Err(Fehler::Jahresergebnis { guv, bilanz });
    }
    Ok(())
}

/// The run. Personenkonten are not passed (they are not transmitted); every Sachkonto stays its own
/// line of the Kontennachweis (unverdichtet).
pub fn lauf(
    salden: &[Saldo],
    zuordnung: &[Zuordnung],
    positionen: &[Position],
    vorzeichen: Vorzeichen,
) -> Result<Lauf, Fehler> {
    let pos: BTreeMap<&str, &Position> = positionen.iter().map(|p| (p.name.as_str(), p)).collect();
    let mut ohne = vec![];
    let mut blatt: Vec<(&Saldo, &Position)> = vec![];
    for s in salden.iter().filter(|s| !s.saldo.is_zero()) {
        // The most specific row wins: a key before the plain Konto before a range.
        let z = zuordnung
            .iter()
            .filter(|z| trifft(z, s))
            .max_by_key(|z| (z.steuerschluessel.is_some(), !z.konto.contains('-')));
        let ziel = z.map(|z| if s.saldo > Betrag::ZERO { &z.soll } else { &z.haben });
        match ziel.and_then(|n| pos.get(n.as_str())) {
            Some(p) => blatt.push((s, p)),
            None => ohne.push(s.konto.clone()),
        }
    }
    if !ohne.is_empty() {
        ohne.sort();
        ohne.dedup();
        return Err(Fehler::OhneZuordnung(ohne));
    }
    let mut werte: BTreeMap<String, Betrag> = BTreeMap::new();
    let mut nachweis = vec![];
    let (mut auffang, mut gesamt) = (Betrag::ZERO, Betrag::ZERO);
    let mut auffang_konten = vec![];
    for (s, p) in &blatt {
        // Added when the side of the Konto is the side of the position, else times -1 (A.13).
        let v = if p.soll { s.saldo } else { -s.saldo };
        *werte.entry(p.name.clone()).or_default() += v;
        nachweis.push(Nachweis {
            position: p.name.clone(),
            konto: s.konto.clone(),
            bezeichnung: s.bezeichnung.clone(),
            saldo: match vorzeichen {
                Vorzeichen::Position => v,
                Vorzeichen::Buchfuehrung => s.saldo,
            },
        });
        gesamt += s.saldo.abs();
        if p.auffang {
            auffang += s.saldo.abs();
            auffang_konten.push(s.konto.clone());
        }
    }
    // Sums upward by the weights, each value once per ancestor.
    let hoch = |werte: &mut BTreeMap<String, Betrag>, name: &str, v: Betrag| {
        let mut n = name.to_string();
        let mut x = v;
        while let Some(p) = pos.get(n.as_str()).and_then(|p| Some((p.eltern.as_ref()?, p.gewicht))) {
            x *= Betrag::from(p.1);
            *werte.entry(p.0.clone()).or_default() += x;
            n = p.0.clone();
        }
    };
    let leaves: Vec<(String, Betrag)> = werte.iter().map(|(k, v)| (k.clone(), *v)).collect();
    for (name, v) in leaves {
        hoch(&mut werte, &name, v);
    }
    // The result of the GuV stands in the Eigenkapital of the Bilanz (no Konto carries it before
    // the resolution).
    if let (Some(e), true) = (werte.get(GUV).copied(), pos.contains_key(BILANZ_ERGEBNIS)) {
        *werte.entry(BILANZ_ERGEBNIS.into()).or_default() += e;
        hoch(&mut werte, BILANZ_ERGEBNIS, e);
    }
    let w = |k: &str| werte.get(k).copied().unwrap_or_default();
    if pos.contains_key("bs.ass") {
        pruefen(w("bs.ass"), w("bs.eqLiab"), w(GUV), w(BILANZ_ERGEBNIS))?;
    }
    let mit: BTreeSet<&str> = werte.keys().map(String::as_str).collect();
    let nil = positionen
        .iter()
        .filter(|p| {
            p.mussfeld && !mit.contains(p.name.as_str()) && p.eltern.as_deref().is_some_and(|e| mit.contains(e))
        })
        .map(|p| p.name.clone())
        .collect();
    Ok(Lauf {
        werte,
        nil,
        kontennachweis: nachweis,
        auffang_konten,
        auffang_anteil: if gesamt.is_zero() {
            Betrag::ZERO
        } else {
            (auffang / gesamt).round_dp(4)
        },
    })
}
