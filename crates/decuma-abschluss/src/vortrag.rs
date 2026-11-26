//! Saldenvortrag (kb jahresabschluss/jahreswechsel-eroeffnung-und-festschreibung.md, "Bilanzidentität
//! und Saldenvortrag"; § 252 Abs. 1 Nr. 1 HGB): every Bestandskonto opens with its closing balance,
//! every Erfolgskonto with zero, the result of the year as Ergebnisvortrag until the resolution on
//! its use. Derived, never typed.

use std::collections::BTreeMap;

use decuma_core::Betrag;
use serde::Serialize;

/// One line of the opening values: the balance (Soll positive) a Konto opens with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Vortragszeile {
    pub konto: String,
    pub saldo: Betrag,
    /// The result of the closed year, carried until the resolution.
    pub ergebnisvortrag: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Saldenvortrag {
    #[serde(rename = "rows")]
    pub zeilen: Vec<Vortragszeile>,
    pub summe_soll: Betrag,
    pub summe_haben: Betrag,
    /// The result of the year (positive: Jahresüberschuss).
    #[serde(rename = "result")]
    pub ergebnis: Betrag,
}

/// The opening values from the closing balances (`salden`: Soll minus Haben per Konto). `erfolg`
/// tells an Erfolgskonto, `ohne` a Konto that is never carried (the Saldenvortrag Konten).
/// `ergebnis_konto`: the Konto of the Ergebnisvortrag for a profit and for a loss.
pub fn ableiten(
    salden: &BTreeMap<String, Betrag>,
    erfolg: impl Fn(&str) -> bool,
    ohne: impl Fn(&str) -> bool,
    ergebnis_konto: (&str, &str),
) -> Saldenvortrag {
    let mut zeilen = vec![];
    let mut ergebnis = Betrag::ZERO;
    for (k, s) in salden {
        if erfolg(k) {
            ergebnis -= *s;
        } else if !s.is_zero() && !ohne(k) {
            zeilen.push(Vortragszeile {
                konto: k.clone(),
                saldo: *s,
                ergebnisvortrag: false,
            });
        }
    }
    // The result goes onto the Gewinnvortrag (or Verlustvortrag) Konto (verdict 2 of 2026-11-25):
    // added to its line if the Konto carries a balance already, so the Konto opens once.
    let ziel = if ergebnis > Betrag::ZERO {
        ergebnis_konto.0
    } else {
        ergebnis_konto.1
    };
    if let Some(z) = zeilen.iter_mut().find(|z| z.konto == ziel) {
        z.saldo -= ergebnis;
        z.ergebnisvortrag = true;
    } else if !ergebnis.is_zero() {
        zeilen.push(Vortragszeile {
            konto: if ergebnis > Betrag::ZERO {
                ergebnis_konto.0
            } else {
                ergebnis_konto.1
            }
            .into(),
            saldo: -ergebnis,
            ergebnisvortrag: true,
        });
    }
    let summe_soll = zeilen.iter().filter(|z| z.saldo > Betrag::ZERO).map(|z| z.saldo).sum();
    let summe_haben = -zeilen
        .iter()
        .filter(|z| z.saldo < Betrag::ZERO)
        .map(|z| z.saldo)
        .sum::<Betrag>();
    Saldenvortrag {
        zeilen,
        summe_soll,
        summe_haben,
        ergebnis,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Property: for random balanced books the Saldenvortrag balances and every Bestandskonto keeps
    /// its closing balance.
    #[test]
    fn the_carry_forward_balances() {
        let mut x: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..500 {
            let mut salden = BTreeMap::new();
            let mut summe = Betrag::ZERO;
            for i in 0..(next() % 20 + 1) {
                let k = format!("{}{:03}", next() % 8, i);
                let s = Betrag::new((next() % 2_000_000) as i64 - 1_000_000, 2);
                *salden.entry(k).or_insert(Betrag::ZERO) += s;
                summe += s;
            }
            *salden.entry("1800".into()).or_insert(Betrag::ZERO) -= summe;
            let v = ableiten(
                &salden,
                |k| k.starts_with(['4', '5', '6', '7']),
                |_| false,
                ("2970", "2978"),
            );
            assert_eq!(v.summe_soll, v.summe_haben);
            for z in v.zeilen.iter().filter(|z| !z.ergebnisvortrag) {
                assert_eq!(salden[&z.konto], z.saldo);
            }
        }
    }
}
