//! The checks before a year is closed (kb jahresabschluss/abschlussbuchungen.md, Abschnitt 1 "Form
//! jeder Prüfung" and Abschnitt 8; jahresabschluss/anlagenverzeichnis-und-afa.md, "Folgen für die
//! Software"; buchfuehrung/belegfunktion-und-aufbewahrung.md, "Belege ohne Buchung am
//! Jahresende"; jahresabschluss/jahreswechsel-eroeffnung-und-festschreibung.md, "Abschluss mit
//! offener Prüfung"). Tolerance zero: one cent is a difference. A check lists the differing items
//! with the next step; it never books and never blocks by itself. Only the close of the year asks
//! for the person's confirmation with a reason while a check is open.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_buchhaltung::anlage::{Behandlung, Rundung};
use decuma_core::Betrag;
use serde::Serialize;

use crate::regeln::Regeln;
use crate::verzeichnis::Anlage;

/// One Konto of a reconciliation; `differenz` is the Journal minus the subledger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Abstimmung {
    pub konto: String,
    pub verzeichnis: Betrag,
    pub journal: Betrag,
    #[serde(rename = "difference")]
    pub differenz: Betrag,
}

/// An entry of the Anlagenverzeichnis as the check reads it: its Konto, the Konto of its expense,
/// its book value at the Stichtag and its expense of the year.
#[derive(Clone, Debug)]
pub struct Eintrag {
    pub konto: String,
    pub aufwand: String,
    pub buchwert: Betrag,
    pub afa: Betrag,
}

impl Eintrag {
    /// A recorded Anlage: an Abgang up to the Stichtag leaves no book value (R 5.4 Abs. 4 Satz 1
    /// Nr. 3 EStR); a Sammelposten is not reduced by an Abgang (§ 6 Abs. 2a Satz 3 EStG).
    pub fn von(
        a: &Anlage,
        jahr: i32,
        stichtag: NaiveDate,
        r: &Regeln,
        wj_monat: u32,
        f: Rundung,
        aufwand: &str,
    ) -> Self {
        let weg = a.behandlung() != Behandlung::Sammelposten && a.abgang.is_some_and(|t| t <= stichtag);
        Eintrag {
            konto: a.konto_am(stichtag).into(),
            // A GWG or Sammelposten is written off on its own expense Konto, whatever its kind.
            aufwand: match a.behandlung() {
                Behandlung::Gwg | Behandlung::Sammelposten => aufwand.into(),
                _ => a.afa_konto.clone().unwrap_or_else(|| aufwand.into()),
            },
            buchwert: if weg {
                Betrag::ZERO
            } else {
                a.ak_bis(jahr, wj_monat) - a.kumuliert(jahr, r, wj_monat, f)
            },
            afa: a.afa(jahr, r, wj_monat, f),
        }
    }
}

/// Anlagenverzeichnis equals Journal: per Anlagekonto the balance against the sum of the book
/// values, per expense Konto the balance against the expense of the year (R 5.4 Abs. 1 Satz 4,
/// Abs. 4 Satz 2 EStR). `salden`: Soll minus Haben at the Stichtag.
pub fn anlagen(eintraege: &[Eintrag], salden: &BTreeMap<String, Betrag>) -> Vec<Abstimmung> {
    let mut summe: BTreeMap<String, Betrag> = BTreeMap::new();
    for e in eintraege {
        *summe.entry(e.konto.clone()).or_default() += e.buchwert;
        *summe.entry(e.aufwand.clone()).or_default() += e.afa;
    }
    summe
        .into_iter()
        .map(|(konto, verzeichnis)| {
            let journal = salden.get(&konto).copied().unwrap_or_default();
            Abstimmung {
                differenz: journal - verzeichnis,
                konto,
                verzeichnis,
                journal,
            }
        })
        .collect()
}

/// Why a Beleg without a Buchung belongs to the open items of the year.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffenerBeleg {
    /// Dated in the year (rule 1): book it or close it without a Buchung with a reason.
    ImJahr,
    /// Dated or received after the Stichtag for a Leistung of the year (rule 4): the expense
    /// belongs to the year; the Vorsteuer to the period in which Leistung and Rechnung are first
    /// both there (Abschnitt 15.2 Abs. 2 Satz 6 UStAE).
    NachStichtag { vorsteuer: (i32, u32) },
    /// Dated after the Stichtag without a recorded Leistung (rule 5): asked, listed until answered.
    OhneLeistung,
}

/// Classifies a Beleg that has neither a Buchung nor a recorded close without one. None: it does
/// not belong to the year (rule 3, or dated before the year).
pub fn beleg(
    beginn: NaiveDate,
    stichtag: NaiveDate,
    belegdatum: Option<NaiveDate>,
    eingang: NaiveDate,
    leistung: Option<(NaiveDate, NaiveDate)>,
) -> Option<OffenerBeleg> {
    let datum = belegdatum.unwrap_or(eingang);
    if datum < beginn {
        return None;
    }
    if datum <= stichtag {
        return Some(OffenerBeleg::ImJahr);
    }
    match leistung {
        None => Some(OffenerBeleg::OhneLeistung),
        Some((von, bis)) if von <= stichtag => {
            let beide = bis.max(eingang).max(datum);
            Some(OffenerBeleg::NachStichtag {
                vorsteuer: (beide.year(), beide.month()),
            })
        }
        Some(_) => None,
    }
}

/// A Voranmeldung of the year: Kennzahl 83 of its last transmitted version (by today's books when
/// not transmitted), Kennzahl 83 by today's books, the day its payment is due, and the payment a
/// steuerzahlung record links to it (booked on the Vorauszahlungen by the Stichtag).
#[derive(Clone, Debug)]
pub struct Voranmeldung {
    pub meldung: String,
    pub kz83: Betrag,
    pub kz83_heute: Betrag,
    pub faellig: Option<NaiveDate>,
    pub uebermittelt: bool,
    pub gezahlt: Option<Betrag>,
}

/// The Umsatzsteuer check including the Vorauszahlungen (kb abschlussbuchungen.md, Abschnitt 8,
/// "Prüfregel einschließlich der Vorauszahlungen"; § 18 Abs. 1 Satz 1 und 4, Abs. 4 UStG).
#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Umsatzsteuer {
    pub vorauszahlungssoll: Betrag,
    pub saldo_steuerkonten: Betrag,
    pub differenz_angemeldet: Betrag,
    pub saldo_vorauszahlungskonten: Betrag,
    pub schuld_laut_buechern: Betrag,
    pub am_stichtag_noch_nicht_faellig: Betrag,
    pub faellig_ohne_gebuchte_zahlung: Betrag,
    /// Voranmeldungen whose Kennzahl 83 by today's books differs from the transmitted one.
    pub abweichend: Vec<(String, Betrag, Betrag)>,
    /// Voranmeldungen (or "sondervorauszahlung") due before the Stichtag without a payment booked
    /// in full, with the amount not covered.
    pub ohne_zahlung: Vec<(String, Betrag)>,
    /// Not transmitted and not yet due on the day of the check: part of the debt, no difference.
    pub noch_nicht_abgegeben: Vec<(String, Betrag)>,
    /// Not transmitted and due on the day of the check: a difference until it is transmitted.
    pub nicht_abgegeben: Vec<(String, Betrag)>,
    /// A Voranmeldung of the year shows a refund: whether it was paid out by the Stichtag is not
    /// checked here (asked).
    #[serde(rename = "refund", alias = "erstattung")]
    pub erstattung: bool,
    pub stimmt: bool,
}

/// `steuerkonten`: Soll minus Haben of the Umsatzsteuer and Vorsteuer Konten; `vorauszahlungen`
/// and `sondervorauszahlung_konto`: of the Konten of the Vorauszahlungen (3820) and of the
/// Sondervorauszahlung (3830); `sondervorauszahlung`: the one anmeldet for the year. A payment a
/// record links to its Voranmeldung covers that one; the rest on 3820 is matched to the
/// Voranmeldungen due before the Stichtag in the order of their due day. A Voranmeldung not
/// transmitted counts with its amount by the books while it is not due on `heute`; once due it is
/// left out of the Soll and listed as a difference.
// ponytail: payments without a record are matched by sum in due order, not to a single
// Voranmeldung; tax_payment.record names the exact one.
pub fn umsatzsteuer(
    stichtag: NaiveDate,
    heute: NaiveDate,
    steuerkonten: Betrag,
    vorauszahlungen: Betrag,
    sondervorauszahlung_konto: Betrag,
    meldungen: &[Voranmeldung],
    sondervorauszahlung: Option<Betrag>,
) -> Umsatzsteuer {
    let svz = sondervorauszahlung.unwrap_or_default();
    let (meldungen, faellig_offen): (Vec<Voranmeldung>, Vec<Voranmeldung>) = meldungen
        .iter()
        .filter(|m| m.uebermittelt || !m.kz83_heute.is_zero())
        .map(|m| Voranmeldung {
            kz83: if m.uebermittelt { m.kz83 } else { m.kz83_heute },
            ..m.clone()
        })
        .partition(|m| m.uebermittelt || m.faellig.is_some_and(|f| f > heute));
    let meldungen = &meldungen[..];
    let summe: Betrag = meldungen.iter().map(|m| m.kz83).sum();
    let mut u = Umsatzsteuer {
        vorauszahlungssoll: summe + svz,
        saldo_steuerkonten: -steuerkonten,
        saldo_vorauszahlungskonten: vorauszahlungen + sondervorauszahlung_konto,
        erstattung: meldungen.iter().any(|m| m.kz83 < Betrag::ZERO),
        noch_nicht_abgegeben: meldungen
            .iter()
            .filter(|m| !m.uebermittelt)
            .map(|m| (m.meldung.clone(), m.kz83))
            .collect(),
        nicht_abgegeben: faellig_offen
            .iter()
            .map(|m| (m.meldung.clone(), m.kz83_heute))
            .collect(),
        ..Default::default()
    };
    u.differenz_angemeldet = u.saldo_steuerkonten - u.vorauszahlungssoll;
    u.schuld_laut_buechern = u.saldo_steuerkonten - u.saldo_vorauszahlungskonten;
    u.abweichend = meldungen
        .iter()
        .filter(|m| m.kz83 != m.kz83_heute)
        .map(|m| (m.meldung.clone(), m.kz83, m.kz83_heute))
        .collect();
    let mut faellig: Vec<&Voranmeldung> = vec![];
    for m in meldungen {
        match m.faellig {
            Some(f) if f <= stichtag => faellig.push(m),
            _ => u.am_stichtag_noch_nicht_faellig += m.kz83,
        }
    }
    faellig.sort_by_key(|m| m.faellig);
    let mut gezahlt = vorauszahlungen - meldungen.iter().filter_map(|m| m.gezahlt).sum::<Betrag>();
    for m in faellig.into_iter().filter(|m| m.kz83 > Betrag::ZERO) {
        let gedeckt = match m.gezahlt {
            Some(g) => g.clamp(Betrag::ZERO, m.kz83),
            None => {
                let g = gezahlt.clamp(Betrag::ZERO, m.kz83);
                gezahlt -= g;
                g
            }
        };
        if gedeckt < m.kz83 {
            u.ohne_zahlung.push((m.meldung.clone(), m.kz83 - gedeckt));
        }
    }
    if sondervorauszahlung_konto < svz {
        u.ohne_zahlung.push((
            "sondervorauszahlung".into(),
            svz - sondervorauszahlung_konto.max(Betrag::ZERO),
        ));
    }
    u.faellig_ohne_gebuchte_zahlung = u.ohne_zahlung.iter().map(|x| x.1).sum();
    u.stimmt = u.differenz_angemeldet.is_zero()
        && u.schuld_laut_buechern == u.am_stichtag_noch_nicht_faellig
        && u.ohne_zahlung.is_empty()
        && u.nicht_abgegeben.is_empty()
        && !u.erstattung;
    u
}

/// Umsatzsteuer nicht fällig against the open Forderungen under Istversteuerung (kb
/// jahresabschluss/abschlussbuchungen.md, Abschnitt 8, Istversteuerung Nummer 3), tolerance zero:
/// per Konto „nicht fällig“ its Haben balance (`konten`) and the tax of the open Forderungen on it
/// (`offen`). Returns every Konto with a balance or an open item: (Konto, balance, tax of the items).
pub fn nicht_faellig(konten: &[(String, Betrag)], offen: &[(String, Betrag)]) -> Vec<(String, Betrag, Betrag)> {
    let mut je: BTreeMap<&str, (Betrag, Betrag)> = BTreeMap::new();
    for (k, s) in konten {
        je.entry(k).or_default().0 += *s;
    }
    for (k, s) in offen {
        je.entry(k).or_default().1 += *s;
    }
    je.into_iter()
        .filter(|(_, (a, b))| !a.is_zero() || !b.is_zero())
        .map(|(k, (a, b))| (k.to_string(), a, b))
        .collect()
}

/// Why the close of a year with open checks is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verweigert {
    /// A check is open and the person did not confirm.
    Offen,
    /// Confirmed without a reason.
    OhneGrund,
}

/// The close of a year (ja-wechsel-019): without an open check it needs nothing; with one, the
/// person's confirmation and a reason. Ok(true): closed with the confirmation stored.
pub fn abschliessen(offene: usize, bestaetigt: bool, grund: Option<&str>) -> Result<bool, Verweigert> {
    if offene == 0 {
        return Ok(false);
    }
    if !bestaetigt {
        return Err(Verweigert::Offen);
    }
    if grund.is_none_or(|g| g.trim().is_empty()) {
        return Err(Verweigert::OhneGrund);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Voranmeldung not transmitted: not yet due on the day of the check, it explains the debt;
    /// overdue, it is a difference (domain review; catalog ja-abschluss-038).
    #[test]
    fn nicht_abgegeben_faellig_oder_noch_nicht() {
        let d = |m, t| NaiveDate::from_ymd_opt(2027, m, t).unwrap();
        let va = |meldung: &str, faellig| Voranmeldung {
            meldung: meldung.into(),
            kz83: Betrag::ZERO,
            kz83_heute: Betrag::from(100),
            faellig: Some(faellig),
            uebermittelt: false,
            gezahlt: None,
        };
        let u = umsatzsteuer(
            NaiveDate::from_ymd_opt(2026, 12, 31).unwrap(),
            d(1, 20),
            Betrag::from(-200),
            Betrag::ZERO,
            Betrag::ZERO,
            &[va("2026-11", d(1, 11)), va("2026-12", d(2, 10))],
            None,
        );
        let ids = |v: &[(String, Betrag)]| v.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
        assert_eq!(
            (
                ids(&u.noch_nicht_abgegeben),
                ids(&u.nicht_abgegeben),
                u.differenz_angemeldet,
                u.stimmt
            ),
            (
                vec!["2026-12".to_string()],
                vec!["2026-11".to_string()],
                Betrag::from(100),
                false
            )
        );
    }
}
