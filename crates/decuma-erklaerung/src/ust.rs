//! The Umsatzsteuererklärung for the calendar year (kb jahresabschluss/umsatzsteuererklaerung-jahr.md):
//! the form itself is a Formulardefinition (`regelwerk/formulardefinition-ust2a-*.toml`) computed
//! by the interpreter of the Voranmeldung over the lines of the year. This module adds what lies
//! outside the lines: the Vorauszahlungssoll and the Abstimmung against the Voranmeldungen as they
//! went out, the tax Konten and the Zusammenfassende Meldungen. Nothing is balanced: every
//! difference is named with its period, field and amount.

use std::collections::BTreeMap;

use decuma_core::Betrag;
use decuma_meldung::formular::{Definition, Ergebnis};
use serde::Serialize;

/// Line 125: the sum of Kennzahl 83 of the Voranmeldungen as transmitted (any way, filed elsewhere
/// included) plus the Sondervorauszahlung declared for the year, never the payments (Anleitung
/// USt 2 E 2026 zu den Zeilen 124 bis 126). In a berichtigte Erklärung the tax assessed so far
/// takes its place (the caller passes it).
pub fn vorauszahlungssoll(kz83: impl IntoIterator<Item = Betrag>, sondervorauszahlung: Betrag) -> Betrag {
    kz83.into_iter().sum::<Betrag>() + sondervorauszahlung
}

/// Kennzahl 133 from the Besteuerungsart: 1 vereinbarte, 2 vereinnahmte Entgelte.
pub fn kz133(ist: bool) -> Betrag {
    if ist { Betrag::TWO } else { Betrag::ONE }
}

/// One named difference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "UstDifferenz")]
pub struct Differenz {
    /// `2026-09`, `2026-Q4` or `2026`.
    #[serde(rename = "period")]
    pub zeitraum: String,
    /// The field of the Voranmeldung (`66`, `z13.steuer`) or `zm`, `steuerkonten`.
    pub feld: String,
    /// As it went out (transmitted, or the sum of the Zusammenfassenden Meldungen).
    pub gemeldet: Betrag,
    /// From the books today.
    pub buecher: Betrag,
    #[serde(rename = "difference")]
    pub differenz: Betrag,
}

/// A month of the year: its values from the books today and, once transmitted (or recorded as
/// filed elsewhere), the values that went out.
#[derive(Clone, Debug)]
pub struct Monat {
    pub zeitraum: String,
    pub buecher: BTreeMap<String, Betrag>,
    pub gemeldet: Option<BTreeMap<String, Betrag>>,
    /// The cent-exact values of the books ([`exakt`]): the pairs compare these.
    pub exakt: BTreeMap<String, Betrag>,
}

/// The cent-exact value of every field of a computed form, by field.
pub fn exakt(e: &Ergebnis) -> BTreeMap<String, Betrag> {
    e.werte.iter().map(|w| (w.feld.schluessel.clone(), w.exakt)).collect()
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Abstimmung {
    // Internal: kb umsatzsteuererklaerung-jahr.md, "Harte Abstimmung"
    /// Per field of the yearly form with a Voranmeldung pair: (field, cent-exact value of the year,
    /// cent-exact sum of the same Buchungen over the Voranmeldungen). Both sides are cent-exact:
    /// the cents each Voranmeldung drops are no difference; a Voranmeldung that went out
    /// differently is in `differenzen`.
    pub paare: Vec<(String, Betrag, Betrag)>,
    /// Every field of every transmitted Voranmeldung that differs from the books today.
    pub differenzen: Vec<Differenz>,
    /// The periods neither transmitted nor recorded as filed elsewhere.
    pub offen: Vec<String>,
}

/// Abstimmung of the year against the Voranmeldungen: the pairs of the definition and, per month,
/// the fields that went out differently from what the books say today.
pub fn abstimmung(d: &Definition, jahr: &Ergebnis, monate: &[Monat]) -> Abstimmung {
    let mut a = Abstimmung::default();
    for m in monate {
        let Some(g) = &m.gemeldet else {
            a.offen.push(m.zeitraum.clone());
            continue;
        };
        let felder: std::collections::BTreeSet<&String> = g.keys().chain(m.buecher.keys()).collect();
        for f in felder {
            let (x, y) = (
                g.get(f).copied().unwrap_or_default(),
                m.buecher.get(f).copied().unwrap_or_default(),
            );
            if x != y {
                a.differenzen.push(Differenz {
                    zeitraum: m.zeitraum.clone(),
                    feld: f.clone(),
                    gemeldet: x,
                    buecher: y,
                    differenz: y - x,
                });
            }
        }
    }
    for f in d.felder.iter().filter(|f| f.voranmeldung.is_some()) {
        let va = f.voranmeldung.as_deref().unwrap_or_default();
        let summe = monate
            .iter()
            .filter(|m| m.gemeldet.is_some())
            .filter_map(|m| m.exakt.get(va).copied())
            .sum::<Betrag>();
        let wert = jahr.wert(&f.schluessel).map_or(Betrag::ZERO, |w| w.exakt);
        a.paare.push((f.schluessel.clone(), wert, summe));
    }
    a
}

/// Kennzahl 721 against the Zusammenfassenden Meldungen as transmitted, per quarter against
/// Kennzahl 21 of its months in the books (§ 18a UStG; kb "Folgen für die Software", harte
/// Abstimmung). `kz21` maps a month `2026-02` to its value.
pub fn zm_abstimmung(jahr: i32, kz21: &BTreeMap<String, Betrag>, zm: &BTreeMap<u32, Betrag>) -> Vec<Differenz> {
    (1..=4)
        .filter_map(|q| {
            let buecher: Betrag = (3 * q - 2..=3 * q)
                .map(|m| kz21.get(&format!("{jahr}-{m:02}")).copied().unwrap_or_default())
                .sum();
            let gemeldet = zm.get(&q).copied().unwrap_or_default();
            (buecher != gemeldet).then(|| Differenz {
                zeitraum: format!("{jahr}-Q{q}"),
                feld: "zm".into(),
                gemeldet,
                buecher,
                differenz: buecher - gemeldet,
            })
        })
        .collect()
}

/// The tax of the year (line 124) against the movement of the tax Konten in the year (output tax
/// and Erwerb/§ 13b tax on the Haben side, Vorsteuer on the Soll side, signed by the caller).
pub fn konten_probe(jahr: i32, kz816: Betrag, steuerkonten: Betrag) -> Option<Differenz> {
    (kz816 != steuerkonten).then(|| Differenz {
        zeitraum: jahr.to_string(),
        feld: "steuerkonten".into(),
        gemeldet: kz816,
        buecher: steuerkonten,
        differenz: steuerkonten - kz816,
    })
}

/// Due date of a final payment: one month after the return reached the Finanzamt (§ 18 Abs. 4 Satz 1
/// UStG), moved past a weekend or holiday (§ 108 Abs. 3 AO). None for a berichtigte Erklärung: the
/// date in the notice of the Finanzamt counts.
pub fn faellig(
    eingang: chrono::NaiveDate,
    berichtigt: bool,
    kalender: Option<(&decuma_mandant::fristen::Kalender, decuma_mandant::fristen::Land)>,
) -> Option<chrono::NaiveDate> {
    if berichtigt {
        return None;
    }
    Some(decuma_mandant::fristen::verschieben(eingang.checked_add_months(chrono::Months::new(1))?, kalender).0)
}
