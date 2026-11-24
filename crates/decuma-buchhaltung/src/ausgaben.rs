//! Books 4 (#124, ADR 0031): the pure rules of expenses and of payments with a difference, without
//! a database: conversion of foreign currency, the month whose rate decides, the split of a
//! deduction (Skonto, Forderungsausfall) into Entgelt and tax per rate, the split of a Bewirtung.
//! The Commands read the database and call these.

use chrono::{Datelike, NaiveDate};
use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;

fn cent(b: Betrag) -> Betrag {
    b.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// Euro of an amount in a foreign currency at a BMF monthly rate (1 euro = `kurs` units):
/// amount / rate to the cent (kb umsatzsteuer/waehrungsumrechnung.md, Beispiel 100,00 / 1,1202 =
/// 89,27). Per line, before any sum.
pub fn umrechnen(betrag: Betrag, kurs: Betrag) -> Betrag {
    cent(betrag / kurs)
}

/// First day of the month of a day.
pub fn monat(t: NaiveDate) -> NaiveDate {
    t.with_day(1).expect("first of a month")
}

/// Why the month of the rate cannot be decided by the product.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OhneKursmonat {
    /// Own revenue under Istversteuerung: the month of receipt decides (§ 16 Abs. 6 Satz 2 UStG),
    /// and the capture does not know it yet.
    IstOhneVereinnahmung,
    /// Tax the recipient owes (§ 13b) under Istversteuerung: which sentence of § 16 Abs. 6 applies
    /// is an open question of the kb.
    IstEmpfaengerSchuldet,
}

/// The month whose BMF rate converts a Beleg (§ 16 Abs. 6 Satz 1 and 2 UStG; Abschnitt 13.5
/// Abs. 7 UStAE).
/// - `einnahme` with `ist`: the month of receipt (`zahlung`), else not decidable.
/// - paid before the performance (`zahlung` before `leistung`): the month of the payment.
/// - `ist` and the recipient owes the tax: not decidable.
/// - otherwise the month of the performance.
pub fn kursmonat(
    einnahme: bool,
    ist: bool,
    empfaenger_schuldet: bool,
    leistung: NaiveDate,
    zahlung: Option<NaiveDate>,
) -> Result<NaiveDate, OhneKursmonat> {
    if einnahme && ist {
        return zahlung.map(monat).ok_or(OhneKursmonat::IstOhneVereinnahmung);
    }
    if let Some(z) = zahlung.filter(|z| *z < leistung) {
        return Ok(monat(z));
    }
    if ist && empfaenger_schuldet {
        return Err(OhneKursmonat::IstEmpfaengerSchuldet);
    }
    Ok(monat(leistung))
}

/// The exchange difference when a Posten booked from a foreign currency is settled by another euro
/// amount (kb umsatzsteuer/waehrungsumrechnung.md, "Kursdifferenz bei der Zahlung"; accounts from
/// kb accounting/konten-je-funktion-skr03-skr04.md): less received or more paid is Kursaufwand
/// (6881), else Kursertrag (4847). No Steuerschlüssel: the tax stays as converted.
pub fn kursdifferenz(posten: Betrag, geld: Betrag, forderung: bool) -> (&'static str, Betrag) {
    let verlust = if forderung { geld < posten } else { geld > posten };
    (if verlust { "6881" } else { "4847" }, (posten - geld).abs())
}

/// One line of the Rechnung a deduction refers to: its gross amount and rate (None: no tax).
#[derive(Debug, Clone, Copy)]
pub struct Anteil {
    pub brutto: Betrag,
    pub satz: Option<Betrag>,
}

/// A deduction from a Rechnung (Skonto, a written-off remainder) split over its lines in
/// proportion to their gross amounts (the last line takes the rest), and each part into tax and
/// Entgelt: the tax share is rounded to the cent, the Entgelt is the rest (kb
/// buchfuehrung/skonto-anzahlung-forderungsausfall.md, "Folgen für die Software" and Beispiel 2).
/// Returns (Entgelt, tax) per line.
pub fn aufteilen(abzug: Betrag, zeilen: &[Anteil]) -> Vec<(Betrag, Betrag)> {
    let summe: Betrag = zeilen.iter().map(|z| z.brutto).sum();
    let mut rest = abzug;
    zeilen
        .iter()
        .enumerate()
        .map(|(i, z)| {
            let teil = if i + 1 == zeilen.len() || summe.is_zero() {
                rest
            } else {
                cent(abzug * z.brutto / summe)
            };
            rest -= teil;
            let steuer = z
                .satz
                .map_or(Betrag::ZERO, |s| cent(teil * s / (Betrag::ONE_HUNDRED + s)));
            (teil - steuer, steuer)
        })
        .collect()
}

/// The cash discount the terms allow: percent of the gross amount, to the cent.
pub fn skonto(brutto: Betrag, prozent: Betrag) -> Betrag {
    cent(brutto * prozent / Betrag::ONE_HUNDRED)
}

/// A payment day is inside the terms: at most `tage` days after the Belegdatum (no `tage`: the
/// terms state no period).
pub fn in_frist(belegdatum: NaiveDate, tage: Option<i64>, zahltag: NaiveDate) -> bool {
    tage.is_none_or(|t| (zahltag - belegdatum).num_days() <= t)
}

/// A Bewirtung: of the net amount `anteil` percent is deductible, the rest not (§ 4 Abs. 5 Satz 1
/// Nr. 2 EStG). The non-deductible share is rounded to the cent, the deductible share is the
/// rest. Returns (deductible, not deductible).
// ponytail: rounding of the share is the product's (a cent at most); reservation list in ADR 0031.
pub fn bewirtung(netto: Betrag, anteil: Betrag) -> (Betrag, Betrag) {
    let nicht = cent(netto * (Betrag::ONE_HUNDRED - anteil) / Betrag::ONE_HUNDRED);
    (netto - nicht, nicht)
}

/// The limit of a Kleindifferenz per Posten: a product parameter, no statute or administrative
/// instruction gives one (verdict 5b of the requirements session; kb
/// buchfuehrung/skonto-anzahlung-forderungsausfall.md, "Folgen für die Software" (Kleindifferenzen)).
pub const KLEINDIFFERENZ_GRENZE: Betrag = Betrag::from_parts(200, 0, 0, false, 2);

/// The rest of a Posten a final waiver clears as a change of the base (§ 17 Abs. 1 UStG): the
/// whole rest when it is positive, at most `grenze`, and the waiver is confirmed (own Forderung: the
/// person's answer; Verbindlichkeit: the supplier's waiver the person confirms). Otherwise None and
/// the rest stays open; above the limit never.
pub fn kleindifferenz(rest: Betrag, grenze: Betrag, verzicht_bestaetigt: bool) -> Option<Betrag> {
    (verzicht_bestaetigt && rest > Betrag::ZERO && rest <= grenze).then_some(rest)
}

/// The least business use of an object for which it counts as supplied for the business: "zu
/// weniger als 10 Prozent" is not (§ 15 Abs. 1 Satz 2 UStG; kb
/// umsatzsteuer/gemischte-nutzung-und-unentgeltliche-wertabgabe.md, verdict 5c).
pub const MINDESTANTEIL_UNTERNEHMEN: Betrag = Betrag::from_parts(10, 0, 0, false, 0);

/// Whether the Vorsteuer of an object an Einzelunternehmer uses partly privately and assigns wholly
/// to the business is deductible: in full from 10 percent business use, none below. The private
/// use is then an unentgeltliche Wertabgabe (`wertabgabe`). Anything for a company is refused
/// (verdict 5c), as are vehicles, land and § 15a corrections, which have no input here.
pub fn vorsteuer_bei_mitbenutzung(natuerliche_person: bool, anteil_prozent: Betrag) -> Result<bool, &'static str> {
    if !natuerliche_person {
        return Err("the private use of an asset of a company is not booked by this product");
    }
    Ok(anteil_prozent >= MINDESTANTEIL_UNTERNEHMEN)
}

/// The Konten (SKR04) of an unentgeltliche Wertabgabe of an Einzelunternehmer (§ 3 Abs. 9a Nr. 1
/// UStG): Soll 2131, Haben 4640 with the key of its rate, which puts the base in the Kennzahl of the
/// taxable turnover of that rate in every period of use (no own Kennzahl). Refused for a company.
pub fn wertabgabe(natuerliche_person: bool) -> Result<(&'static str, &'static str), &'static str> {
    if !natuerliche_person {
        return Err("the private use of an asset of a company is not booked by this product");
    }
    Ok(("2131", "4640"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> Betrag {
        s.parse().unwrap()
    }
    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn rechnet_um_und_waehlt_den_monat() {
        assert_eq!(umrechnen(b("100.00"), b("1.1202")), b("89.27"));
        assert_eq!(
            kursmonat(false, false, true, d("2026-10-15"), None),
            Ok(d("2026-10-01"))
        );
        assert_eq!(
            kursmonat(false, false, true, d("2026-10-15"), Some(d("2026-09-20"))),
            Ok(d("2026-09-01"))
        );
        assert_eq!(
            kursmonat(true, true, false, d("2026-06-15"), None),
            Err(OhneKursmonat::IstOhneVereinnahmung)
        );
    }

    #[test]
    fn teilt_skonto_und_bewirtung() {
        let z = [Anteil {
            brutto: b("1190.00"),
            satz: Some(b("19")),
        }];
        assert_eq!(skonto(b("1190.00"), b("3")), b("35.70"));
        assert_eq!(aufteilen(b("35.70"), &z), vec![(b("30.00"), b("5.70"))]);
        assert_eq!(bewirtung(b("100.00"), b("70")), (b("70.00"), b("30.00")));
        assert!(in_frist(d("2027-02-24"), Some(10), d("2027-03-06")));
        assert!(!in_frist(d("2027-02-24"), Some(10), d("2027-03-07")));
    }
}
