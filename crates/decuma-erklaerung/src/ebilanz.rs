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

/// The versions an Eröffnungsbilanz may use: those of the closing Bilanz of the first
/// Wirtschaftsjahr and the one before the oldest of them (Leitfaden 6.9, B.18; kb
/// jahresabschluss/e-bilanz-xbrl-instanz.md, "Eröffnungsbilanz"). `alle` in the order of the rule data.
pub fn versionen_eroeffnung(alle: &[Version], beginn: NaiveDate, ende: NaiveDate) -> Vec<String> {
    let (mut ok, _) = versionen(alle, beginn, ende, beginn);
    if let Some(i) = alle.iter().position(|v| ok.first() == Some(&v.kennung))
        && i > 0
    {
        ok.insert(0, alle[i - 1].kennung.clone());
    }
    ok
}

const GUV: &str = "is.netIncome";
const BILANZ_ERGEBNIS: &str = "bs.eqLiab.equity.netIncome";
/// The report part Ergebnisverwendung (kb e-bilanz-kontenzuordnung-und-ergebnisverwendung.md,
/// "Bilanzgewinn der UG mit gesetzlicher Rücklage"): a Konto on one of its positions means the Bilanz
/// shows the Bilanzgewinn.
pub const EV: &str = "incomeUse.";
const EV_ERGEBNIS: &str = "incomeUse.gainLoss.netIncome";
pub const EV_BILANZGEWINN: &str = "incomeUse.gainLoss";
pub const BILANZGEWINN: &str = "bs.eqLiab.equity.profitLoss";
const VORTRAG: &str = "bs.eqLiab.equity.retainedEarnings";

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
}

/// The rule data of a Körperschaft (the E-Bilanz of the product).
pub fn regeldaten(e: &[serde_json::Value], kontenrahmen: &str) -> Option<Regeldaten> {
    let mut r = regeldaten_alle(e, kontenrahmen)?;
    // The exact row stays (it wins over a range) but names no position: "Konto zuordnen".
    for z in r.zuordnung.iter_mut().filter(|z| z.nur_personenunternehmen) {
        z.soll.clear();
        z.haben.clear();
    }
    Some(r)
}

/// Every row, also those for Einzelunternehmen and Personengesellschaften only.
pub fn regeldaten_alle(e: &[serde_json::Value], kontenrahmen: &str) -> Option<Regeldaten> {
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
            auffang: x["auffang"].as_bool() == Some(true),
            unzulaessig: false,
            vermerk: x["vermerk"].as_str().map(Into::into),
            nur_personenunternehmen: x["nur_personenunternehmen"].as_bool() == Some(true),
        });
    }
    // Posten not permitted for tax (kb, Regel 3): a balance in their range is refused.
    for x in typ("unzulaessig").filter(|x| x["kontenrahmen"] == kontenrahmen) {
        let p: String = x["position"].as_str()?.into();
        zuordnung.push(Zuordnung {
            konto: x["konto"].as_str()?.into(),
            steuerschluessel: None,
            soll: p.clone(),
            haben: p,
            auffang: false,
            unzulaessig: true,
            vermerk: None,
            nur_personenunternehmen: false,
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
    /// The side the Bilanz of the program placed this balance on (true: Aktiva), where a row names
    /// two positions; None: by the sign of the balance (kb, Regeln der Zuordnung, Regel 1).
    pub aktiv: Option<bool>,
}

/// A mapping row: Konto (or range `4400-4499`), optional key, the position for a debit and for a
/// credit balance, and whether the row itself is a catch-all.
#[derive(Clone, Debug)]
pub struct Zuordnung {
    pub konto: String,
    pub steuerschluessel: Option<String>,
    pub soll: String,
    pub haben: String,
    pub auffang: bool,
    /// The row names a Posten not permitted for tax (`notPermittedFor` steuerlich): a balance
    /// there needs a tax balance sheet that differs, which is not supported.
    pub unzulaessig: bool,
    /// A Davon-Vermerk without calculation relation (cashRequGmbh): the value the Konto adds to its
    /// position is added to this position as well, never upward.
    pub vermerk: Option<String>,
    /// The position is permitted for Einzelunternehmen and Personengesellschaften only
    /// (privateUseVehicles): [`regeldaten`] for a Körperschaft keeps the row without a position, so its
    /// balance refuses with "Konto zuordnen".
    pub nur_personenunternehmen: bool,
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
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub saldo: Betrag,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Lauf {
    /// Every position with a value, leaves and computed sums.
    pub werte: BTreeMap<String, Betrag>,
    /// Mussfelder of the report parts that have no value: NIL.
    pub nil: Vec<String>,
    pub kontennachweis: Vec<Nachweis>,
    /// Konten on catch-all positions and their share of the absolute amounts.
    pub auffang_konten: Vec<String>,
    pub auffang_anteil: Betrag,
    /// The Bilanz shows the Bilanzgewinn (a Konto of the Ergebnisverwendung has a balance): the GCD
    /// says so and the report part Ergebnisverwendung is announced.
    pub bilanzgewinn: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fehler {
    OhneZuordnung(Vec<String>),
    /// Konten with a balance on a Posten not permitted for tax.
    SteuerlichUnzulaessig(Vec<String>),
    AktivaPassiva {
        aktiva: Betrag,
        passiva: Betrag,
    },
    Jahresergebnis {
        guv: Betrag,
        bilanz: Betrag,
    },
    /// A Gewinn- or Verlustvortrag beside the Bilanzgewinn: the Vortrag was not rebooked.
    VortragNebenBilanzgewinn(Betrag),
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
    let mut unzulaessig = vec![];
    let mut blatt: Vec<(&Saldo, &Position, bool)> = vec![];
    let mut vermerke: Vec<(&str, &Saldo, &Position)> = vec![];
    for s in salden.iter().filter(|s| !s.saldo.is_zero()) {
        // The most specific row wins: a key before the plain Konto before a range, a narrower range
        // before a wider one (5300-5309 inside 5000-5899).
        let breite = |k: &str| {
            k.split_once('-')
                .and_then(|(a, b)| b.parse::<u32>().ok()?.checked_sub(a.parse().ok()?))
                .unwrap_or(0)
        };
        let z = zuordnung.iter().filter(|z| trifft(z, s)).max_by_key(|z| {
            (
                z.steuerschluessel.is_some(),
                !z.konto.contains('-'),
                std::cmp::Reverse(breite(&z.konto)),
            )
        });
        let ziel = z.map(|z| match s.aktiv {
            Some(a) if z.soll != z.haben => {
                if z.soll.starts_with("bs.ass") == a {
                    &z.soll
                } else {
                    &z.haben
                }
            }
            _ if s.saldo > Betrag::ZERO => &z.soll,
            _ => &z.haben,
        });
        if z.is_some_and(|z| z.unzulaessig) {
            unzulaessig.push(s.konto.clone());
            continue;
        }
        match ziel.and_then(|n| pos.get(n.as_str())) {
            Some(p) => {
                if let Some(v) = z.and_then(|z| z.vermerk.as_deref()).filter(|v| pos.contains_key(v)) {
                    vermerke.push((v, s, p));
                }
                blatt.push((s, p, z.is_some_and(|z| z.auffang)))
            }
            None => ohne.push(s.konto.clone()),
        }
    }
    if !unzulaessig.is_empty() {
        unzulaessig.sort();
        unzulaessig.dedup();
        return Err(Fehler::SteuerlichUnzulaessig(unzulaessig));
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
    for (s, p, zeile_auffang) in &blatt {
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
        if p.auffang || *zeile_auffang {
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
    for (v, s, p) in vermerke {
        *werte.entry(v.into()).or_default() += if p.soll { s.saldo } else { -s.saldo };
    }
    // The result of the GuV stands in the Eigenkapital of the Bilanz (no Konto carries it before
    // the resolution). With a Konto of the Ergebnisverwendung it enters the Ergebnisverwendung, and
    // its result, the Bilanzgewinn, stands in the Bilanz in place of result and Vortrag (Leitfaden
    // B.9.1.1, B.14.3.2.3.4.2).
    let bilanzgewinn = werte.keys().any(|k| k.starts_with(EV));
    let e = werte.get(GUV).copied().unwrap_or_default();
    let (ergebnis, bilanz) = if bilanzgewinn {
        (EV_ERGEBNIS, BILANZGEWINN)
    } else {
        (BILANZ_ERGEBNIS, BILANZ_ERGEBNIS)
    };
    if pos.contains_key(ergebnis) && (werte.contains_key(GUV) || bilanzgewinn) {
        *werte.entry(ergebnis.into()).or_default() += e;
        hoch(&mut werte, ergebnis, e);
    }
    if bilanzgewinn && pos.contains_key(bilanz) {
        let g = werte.get(EV_BILANZGEWINN).copied().unwrap_or_default();
        *werte.entry(bilanz.into()).or_default() += g;
        hoch(&mut werte, bilanz, g);
    }
    let w = |k: &str| werte.get(k).copied().unwrap_or_default();
    if bilanzgewinn && werte.contains_key(VORTRAG) {
        return Err(Fehler::VortragNebenBilanzgewinn(w(VORTRAG)));
    }
    if pos.contains_key("bs.ass") {
        if bilanzgewinn {
            pruefen(w("bs.ass"), w("bs.eqLiab"), w(GUV), w(EV_ERGEBNIS))?;
            pruefen(Betrag::ZERO, Betrag::ZERO, w(EV_BILANZGEWINN), w(BILANZGEWINN))?;
        } else {
            pruefen(w("bs.ass"), w("bs.eqLiab"), w(GUV), w(BILANZ_ERGEBNIS))?;
        }
    }
    let mit: BTreeSet<&str> = werte.keys().map(String::as_str).collect();
    // Every Mussfeld of the announced report parts without a value is in the data set as NIL (Leitfaden
    // B.14.2.2, B.14.2.3): Bilanz and GuV always (the writer of an Eröffnungsbilanz leaves the GuV out),
    // the Ergebnisverwendung with the Bilanzgewinn.
    let nil = positionen
        .iter()
        .filter(|p| p.mussfeld && !mit.contains(p.name.as_str()) && (bilanzgewinn || !p.name.starts_with(EV)))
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
        bilanzgewinn,
    })
}
