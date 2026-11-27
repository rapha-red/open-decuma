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

/// Whether the Abgleich offers to waive the rest of a Posten (`open_item.write_off_remainder`): a positive
/// rest up to the Kleindifferenz parameter (a product value, rule data `grenze` `kleindifferenz`).
/// The offer never books anything; the waiver itself takes any amount and a person's answer.
pub fn rest_erlassen_anbieten(rest: Betrag, grenze: Betrag) -> bool {
    rest > Betrag::ZERO && rest <= grenze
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

/// The Konten (SKR04) and key of an unentgeltliche Wertabgabe of an Einzelunternehmer (§ 3 Abs. 9a
/// Nr. 1 UStG): Soll 2131, Haben the Konto of the rate's Verwendung (19 percent 4640, 7 percent 4630;
/// kb gemischte-nutzung-und-unentgeltliche-wertabgabe.md, "Konten in SKR04 und SKR03") with the key of
/// that rate, which puts the base in the Kennzahl of the taxable turnover of the rate in every period
/// of use (no own Kennzahl). Refused for a company and for any other rate.
pub fn wertabgabe(
    natuerliche_person: bool,
    satz: Betrag,
) -> Result<(&'static str, &'static str, &'static str), &'static str> {
    if !natuerliche_person {
        return Err("the private use of an asset of a company is not booked by this product");
    }
    match satz {
        s if s == Betrag::from(19) => Ok(("2131", "4640", "UST_19_WERTABGABE")),
        s if s == Betrag::from(7) => Ok(("2131", "4630", "UST_7_WERTABGABE")),
        _ => Err("a Wertabgabe at another rate than 19 or 7 percent is not booked by this product"),
    }
}

// Internal: kb umsatzsteuer/gemischte-nutzung-und-unentgeltliche-wertabgabe.md, "Zwei Arten von Eingangsleistungen"
/// What is used partly privately.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Nutzungsart {
    /// A service or a consumable (telephone contract, electricity, fuel): only the business share
    /// is supplied for the business (Aufteilungsgebot, Abschnitt 15.2c Abs. 2 Satz 1 Nr. 1 UStAE).
    Laufend,
    /// One object (notebook, telephone system): the Zuordnungswahlrecht (Abschnitt 15.2c Abs. 2
    /// Satz 1 Nr. 2 Buchst. b UStAE).
    Gegenstand,
}

/// The assignment of an object used partly privately to the business.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "MitbenutzungZuordnung")]
pub enum Zuordnung {
    /// Wholly to the business: full Vorsteuer, the private use is an unentgeltliche Wertabgabe.
    Ganz,
    /// To the extent of the business use: Vorsteuer for that share, no Wertabgabe.
    Anteilig,
    /// Not at all: no Vorsteuer.
    Keine,
}

/// How a line used partly privately is booked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mitbenutzung {
    /// The business share in percent of the net amount and of the Vorsteuer; the rest is a
    /// withdrawal (Entnahme) of the Einzelunternehmer or of the Gesellschafter.
    Anteilig(Betrag),
    /// No Vorsteuer, the gross amount is the cost or expense (business use under 10 percent).
    OhneVorsteuer,
    /// No Vorsteuer and nothing for the business: the whole amount is a withdrawal.
    Privat,
    /// Wholly assigned: full Vorsteuer, the private share in percent is an unentgeltliche
    /// Wertabgabe in every period of the distribution (`Wertabgabe`).
    Ganz(Betrag),
}

/// Who uses privately (kb gemischte-nutzung-und-unentgeltliche-wertabgabe.md, "Personengesellschaft").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wer {
    Einzelunternehmer,
    /// A Gesellschafter of a Personengesellschaft: named, whether a natürliche Person (the
    /// person's answer), whether he pays for the use.
    Gesellschafter {
        natuerliche_person: Option<bool>,
        entgelt: bool,
    },
    /// A Personengesellschaft without the Gesellschafter named.
    OhneGesellschafter,
    /// A Kapitalgesellschaft (or a Personengesellschaft whose private accounts are not booked here).
    Gesellschaft,
}

/// The treatment of a line used partly privately, from the kb's table "Fragt nach (Rückfrage), mit
/// Wirkung jeder Antwort". Refused: a company (verdict 5c: no booking without a person's decision on
/// Entgelt, Arbeitslohn or verdeckte Gewinnausschüttung); a Personengesellschaft without the
/// Gesellschafter, with one who is no natürliche Person or pays for the use (§ 10 Abs. 5 Satz 1 Nr. 1
/// UStG); an object without its assignment; a share outside 0 to 100.
pub fn mitbenutzung(
    wer: Wer,
    art: Nutzungsart,
    anteil: Betrag,
    zuordnung: Option<Zuordnung>,
) -> Result<Mitbenutzung, &'static str> {
    match wer {
        Wer::Gesellschaft => return Err("gesellschaft"),
        Wer::OhneGesellschafter => return Err("gesellschafter"),
        Wer::Gesellschafter { entgelt: true, .. } => return Err("entgelt"),
        Wer::Gesellschafter {
            natuerliche_person: None,
            ..
        } => return Err("natuerliche_person"),
        Wer::Gesellschafter {
            natuerliche_person: Some(false),
            ..
        } => return Err("keine_natuerliche_person"),
        _ => {}
    }
    if anteil < Betrag::ZERO || anteil > Betrag::ONE_HUNDRED {
        return Err("anteil");
    }
    match art {
        Nutzungsart::Laufend => Ok(Mitbenutzung::Anteilig(anteil)),
        Nutzungsart::Gegenstand if !vorsteuer_bei_mitbenutzung(true, anteil)? => Ok(Mitbenutzung::OhneVorsteuer),
        Nutzungsart::Gegenstand => match zuordnung.ok_or("zuordnung")? {
            Zuordnung::Anteilig => Ok(Mitbenutzung::Anteilig(anteil)),
            Zuordnung::Keine => Ok(Mitbenutzung::Privat),
            Zuordnung::Ganz => Ok(Mitbenutzung::Ganz(Betrag::ONE_HUNDRED - anteil)),
        },
    }
}

/// The distribution of the cost of an object wholly assigned and used privately (§ 10 Abs. 4 Satz 1
/// Nr. 2 Satz 3 UStG; Abschnitte 10.6 Abs. 3, 15a.3 Abs. 1 and 6 UStAE with § 45 UStDV; kb
/// "Laufende Wertabgabe je Voranmeldungszeitraum", Verteilung Nr. 1 to 3): the first month is the
/// month of the first use when it lies before the 16th, else the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wertabgabe {
    /// The cost without Vorsteuer.
    pub netto: Betrag,
    /// The private share in percent.
    pub privat: Betrag,
    pub monate: u32,
    /// The first day of the first month.
    pub erster_monat: NaiveDate,
}

impl Wertabgabe {
    pub fn neu(netto: Betrag, privat: Betrag, monate: u32, erstmals: NaiveDate) -> Self {
        let erster = erstmals.with_day(1).expect("day 1");
        let erster_monat = if erstmals.day() <= 15 {
            erster
        } else {
            erster.checked_add_months(chrono::Months::new(1)).expect("month")
        };
        Wertabgabe {
            netto,
            privat,
            monate,
            erster_monat,
        }
    }
    /// The months of the distribution, first days.
    pub fn monate(&self) -> Vec<NaiveDate> {
        (0..self.monate)
            .filter_map(|i| self.erster_monat.checked_add_months(chrono::Months::new(i)))
            .collect()
    }
    /// The base of one month to the cent (cost / months x private share; the cent of a month is a
    /// rounding question only).
    pub fn je_monat(&self) -> Betrag {
        cent(self.netto / Betrag::from(self.monate.max(1)) * self.privat / Betrag::ONE_HUNDRED)
    }
}

/// The business share of a net amount and its Vorsteuer at `anteil` percent, each to the cent;
/// returns (net for the business, Vorsteuer, withdrawal), the withdrawal taking the rest of the gross.
pub fn anteil_aufteilen(netto: Betrag, vorsteuer: Betrag, anteil: Betrag) -> (Betrag, Betrag, Betrag) {
    let n = cent(netto * anteil / Betrag::ONE_HUNDRED);
    let v = cent(vorsteuer * anteil / Betrag::ONE_HUNDRED);
    (n, v, netto + vorsteuer - n - v)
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

    /// ustva-vst-018, -019: the first month by the 15th (§ 45 UStDV analog), 1.200,00 / 60 x 30 %.
    #[test]
    fn wertabgabe_ab_dem_monat_der_verwendung() {
        let w = Wertabgabe::neu(b("1200.00"), b("30"), 60, d("2026-03-20"));
        assert_eq!((w.erster_monat, w.je_monat()), (d("2026-04-01"), b("6.00")));
        assert_eq!(
            Wertabgabe::neu(b("1200.00"), b("30"), 60, d("2026-03-10")).erster_monat,
            d("2026-03-01")
        );
        assert_eq!(w.monate().last(), Some(&d("2031-03-01")));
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
