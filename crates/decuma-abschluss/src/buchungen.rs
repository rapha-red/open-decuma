//! The Abschlussbuchungen as pure computations (kb jahresabschluss/abschlussbuchungen.md): each
//! kind a function of recorded facts, returning its Buchungssatz in Konten of the SKR04 numbering
//! of the rule data (`Plan::konto_der_regel` maps them to the Mandant's Kontenrahmen). Three kinds,
//! never mixed: `berechnet` follows from a rule, `gefragt` needs the person's amount or decision,
//! `markiert` is a question of judgement the product never decides.

use chrono::{Datelike, NaiveDate};
use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BuchungenArt")]
#[serde(rename_all = "snake_case")]
pub enum Art {
    /// Follows from a rule; posted after one confirmation.
    Berechnet,
    /// Needs the person's amount or decision (a computed suggestion where the data carry one).
    Gefragt,
    /// A question of judgement: candidates and a reminder, never an amount from the product.
    Markiert,
}

/// A question of judgement the product flags and never decides (the text is the Command's).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BuchungenMarkierung")]
#[serde(rename_all = "snake_case")]
pub enum Markierung {
    /// Interest and terms of a loan from a Gesellschafter: arm's length or a hidden distribution.
    Fremdueblichkeit,
    /// No written contract for a balance with a Gesellschafter.
    VertragFehlt,
    /// A debit balance on a Konto of a Gesellschafter (§ 42 Abs. 3, § 30 GmbHG, § 8 Abs. 3 KStG).
    SollSaldoGesellschafter,
    /// A deferral up to the tax limit may be left out uniformly; in the commercial balance sheet
    /// that is the person's decision.
    VerzichtKleinbetrag,
    /// Inventories and unfinished services at the Stichtag.
    Bestaende,
    /// Whether expenses are a time-limited transfer of rights (§ 8 Nr. 1 Buchst. f GewStG).
    Rechteueberlassung,
    /// Receivables overdue at the Stichtag: whether and how much to write down.
    Forderungsbewertung,
    /// A gain from the conversion of a foreign-currency balance at the Stichtag: the tax balance
    /// sheet differs from the commercial one (§ 256a Satz 2 HGB has no counterpart in the EStG).
    SteuerbilanzWaehrung,
}

/// One line of a Buchungssatz.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BuchungenZeile")]
pub struct Zeile {
    pub konto: String,
    /// debit or credit (stored as soll or haben).
    #[serde(
        rename = "side",
        serialize_with = "decuma_core::side::serialize",
        deserialize_with = "decuma_core::side::deserialize"
    )]
    #[schemars(with = "decuma_core::side::Side")]
    pub seite: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
}

pub fn soll(konto: &str, betrag: Betrag) -> Zeile {
    Zeile {
        konto: konto.into(),
        seite: "soll".into(),
        betrag: crate::zwei(betrag),
    }
}

pub fn haben(konto: &str, betrag: Betrag) -> Zeile {
    Zeile {
        konto: konto.into(),
        seite: "haben".into(),
        betrag: crate::zwei(betrag),
    }
}

/// The conversion of the balance of a Bankkonto in another currency at the Stichtag (§ 256a HGB; kb
/// umsatzsteuer/waehrungsumrechnung.md, "Bankkonto in fremder Währung", Regel Nr. 6 and 7): the
/// balance in its currency at the reference rate of the Stichtag against the euro balance of the
/// account; a gain to `ertrag` (with the question on the tax balance sheet), a loss to `aufwand`.
/// Returns (value at the Stichtag, lines, gain).
pub fn waehrung_bewertung(
    bestand: Betrag,
    kurs: Betrag,
    euro_saldo: Betrag,
    bank: &str,
    ertrag: &str,
    aufwand: &str,
) -> (Betrag, Vec<Zeile>, bool) {
    let wert = crate::zwei(bestand / kurs);
    let d = wert - euro_saldo;
    let zeilen = if d > Betrag::ZERO {
        vec![soll(bank, d), haben(ertrag, d)]
    } else if d < Betrag::ZERO {
        vec![soll(aufwand, -d), haben(bank, -d)]
    } else {
        vec![]
    };
    (wert, zeilen, d > Betrag::ZERO)
}

/// An expense against a balance Konto; a negative amount turns the sides (a claim, a release).
pub fn aufwand_an(aufwand: &str, gegen: &str, betrag: Betrag) -> Vec<Zeile> {
    if betrag < Betrag::ZERO {
        vec![soll(gegen, -betrag), haben(aufwand, -betrag)]
    } else {
        vec![soll(aufwand, betrag), haben(gegen, betrag)]
    }
}

/// The line of the calculation sheet of one Abschreibung (the AfA-Plan as Eigenbeleg): "Server
/// 3.000,00 / 3 x 6/12 = 500,00", without the months in a full year.
pub fn afa_rechnung(bezeichnung: &str, ak: Betrag, jahre: u32, zwoelftel: u32, betrag: Betrag) -> String {
    let teil = if zwoelftel == 12 {
        String::new()
    } else {
        format!(" x {zwoelftel}/12")
    };
    format!(
        "{bezeichnung} {} / {jahre}{teil} = {}",
        crate::euro(ak),
        crate::euro(betrag)
    )
}

/// Closing of the Umsatzsteuer Konten of the year onto the Konto of the current year (§ 16 Abs. 1
/// and 2 UStG): every Konto with its balance turned, the rest on `ziel`. `salden`: Soll minus Haben.
pub fn umsatzsteuer_abschluss(salden: &[(String, Betrag)], ziel: &str) -> (Vec<Zeile>, Betrag) {
    let mut z = vec![];
    let mut summe = Betrag::ZERO;
    for (k, s) in salden.iter().filter(|(k, s)| !s.is_zero() && k != ziel) {
        summe += *s;
        z.push(if *s < Betrag::ZERO { soll(k, -*s) } else { haben(k, *s) });
    }
    // The rest: a debt (the Soll of the tax Konten exceeds) or a claim.
    if summe < Betrag::ZERO {
        z.push(haben(ziel, -summe));
    } else if summe > Betrag::ZERO {
        z.push(soll(ziel, summe));
    }
    // Soll lines first, as the worked example writes it.
    z.sort_by_key(|l| l.seite != "soll");
    (z, -summe)
}

fn monatsindex(d: NaiveDate) -> i32 {
    d.year() * 12 + d.month() as i32
}

/// Aktive Rechnungsabgrenzung of an expense paid before the Stichtag for a Leistungszeitraum over
/// it, by months (§ 250 Abs. 1 HGB): (months after the Stichtag, total months, amount). None when
/// nothing of the period lies after the Stichtag.
pub fn rechnungsabgrenzung(
    netto: Betrag,
    von: NaiveDate,
    bis: NaiveDate,
    stichtag: NaiveDate,
) -> Option<(i32, i32, Betrag)> {
    if bis <= stichtag || von > bis {
        return None;
    }
    let gesamt = monatsindex(bis) - monatsindex(von) + 1;
    let nach = monatsindex(bis) - monatsindex(stichtag.max(von - chrono::Duration::days(1)));
    let nach = nach.min(gesamt);
    if nach <= 0 {
        return None;
    }
    let betrag = (netto * Betrag::from(nach) / Betrag::from(gesamt))
        .round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    Some((nach, gesamt, betrag))
}

/// Interest of a loan that ran the whole Wirtschaftsjahr at its rate (the terms of the record). A
/// loan that began or ended in the year is asked: the kb gives no day count for interest.
pub fn zinsen(betrag: Betrag, prozent: Betrag) -> Betrag {
    (betrag * prozent / Betrag::ONE_HUNDRED).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// The statutory reserve of an Unternehmergesellschaft: a quarter of the Jahresüberschuss reduced
/// by a loss carried forward from the previous year (§ 5a Abs. 3 Satz 1 GmbHG). The quarter to the
/// cent: no rule names a rounding; cut and commercial agree on the worked example (rounding only).
pub fn ug_ruecklage(
    jahresueberschuss: Betrag,
    verlustvortrag: Betrag,
    rundung: decuma_buchhaltung::anlage::Rundung,
) -> (Betrag, Betrag) {
    // A Gewinnvortrag does not raise the base; a base of zero or below gives none.
    let basis = jahresueberschuss - verlustvortrag.abs();
    if basis <= Betrag::ZERO {
        return (basis, Betrag::ZERO);
    }
    (basis, crate::afa::runden(basis / Betrag::from(4), rundung))
}

/// The Einstellung in the two readings when a Buchung other than the Saldenvortrag moved the
/// Verlustvortrag vor Verwendung in the year (kb abschlussbuchungen.md, section 10, "Rückfrage statt
/// Rechnung"): (by the Verlustvortrag on the Stichtag, by the Verlustvortrag at the beginning of the
/// year with the Ausgleich as an Entnahme of the year). None when nothing else moved it; both
/// Vortrag amounts already netted with a Gewinnvortrag.
pub fn ug_lesarten(
    jahresueberschuss: Betrag,
    verlustvortrag_beginn: Betrag,
    verlustvortrag_stichtag: Betrag,
    rundung: decuma_buchhaltung::anlage::Rundung,
) -> Option<(Betrag, Betrag)> {
    (verlustvortrag_beginn != verlustvortrag_stichtag).then(|| {
        (
            ug_ruecklage(jahresueberschuss, verlustvortrag_stichtag, rundung).1,
            ug_ruecklage(jahresueberschuss, verlustvortrag_beginn, rundung).1,
        )
    })
}

/// The closing entries of the UG reserve that cannot be declined: the reserve "ist zu bilden" (§ 5a
/// Abs. 3 Satz 1 GmbHG; kb abschlussbuchungen.md, section 10, "Keine Wahl").
pub const UG_OHNE_VERZICHT: [&str; 2] = ["ug_gewinnvortrag", "ug_ruecklage"];

/// The Konten of the transfer of the UG reserve (SKR04 numbers of the rule data).
pub struct UgKonten<'a> {
    pub einstellung: &'a str,
    pub ruecklage: &'a str,
    pub gewinnvortrag_vor: &'a str,
    pub gewinnvortrag_nach: &'a str,
    pub verlustvortrag_vor: &'a str,
    pub verlustvortrag_nach: &'a str,
}

/// The two closing entries of a UG with a statutory reserve (kb abschlussbuchungen.md, section 10):
/// the Vortrag from earlier years is rebooked in full, Gewinnvortrag vor Verwendung an Gewinnvortrag
/// nach Verwendung and Verlustvortrag nach Verwendung an Verlustvortrag vor Verwendung (a Vortrag
/// of zero gives no line); the Einstellung goes from the Konto of the Ergebnisverwendung to the
/// gesetzliche Rücklage. Each entry is empty when it has nothing to book.
pub fn ug_buchungen(
    einstellung: Betrag,
    gewinnvortrag: Betrag,
    verlustvortrag: Betrag,
    k: &UgKonten,
) -> (Vec<Zeile>, Vec<Zeile>) {
    if einstellung <= Betrag::ZERO {
        return (vec![], vec![]);
    }
    let mut vortrag = vec![];
    if gewinnvortrag > Betrag::ZERO {
        vortrag.extend([
            soll(k.gewinnvortrag_vor, gewinnvortrag),
            haben(k.gewinnvortrag_nach, gewinnvortrag),
        ]);
    }
    if verlustvortrag > Betrag::ZERO {
        vortrag.extend([
            soll(k.verlustvortrag_nach, verlustvortrag),
            haben(k.verlustvortrag_vor, verlustvortrag),
        ]);
    }
    (
        vortrag,
        vec![soll(k.einstellung, einstellung), haben(k.ruecklage, einstellung)],
    )
}

/// The final loss of a receivable that carries an Einzelwertberichtigung (verdict 1 of
/// 2026-11-25; kb abschlussbuchungen.md, section 5): N the net of the defaulting rest, its tax,
/// E the Wertberichtigung; V = min(E, N) is taken from it, N - V is a Forderungsverlust, the tax is
/// corrected in full; the excess E - V is released in the same step. Konten in SKR04 numbers:
/// (Wertberichtigung, Forderungsverlust, Umsatzsteuer, Forderung, release).
pub fn ausfall_mit_wertberichtigung(
    netto: Betrag,
    steuer: Betrag,
    wertberichtigung: Betrag,
    k: (&str, &str, &str, &str, &str),
) -> (Vec<Zeile>, Vec<Zeile>) {
    let (v, _, rest) = decuma_buchhaltung::ausfall::wertberichtigung_teilen(netto, wertberichtigung);
    let mut aus = vec![];
    if v > Betrag::ZERO {
        aus.push(soll(k.0, v));
    }
    if netto - v > Betrag::ZERO {
        aus.push(soll(k.1, netto - v));
    }
    if steuer > Betrag::ZERO {
        aus.push(soll(k.2, steuer));
    }
    aus.push(haben(k.3, netto + steuer));
    let aufl = if rest > Betrag::ZERO {
        vec![soll(k.0, rest), haben(k.4, rest)]
    } else {
        vec![]
    };
    (aus, aufl)
}

/// The resolution on the result (§ 29 GmbHG): what may be used is the Jahresüberschuss plus the
/// Gewinnvortrag minus a Verlustvortrag; distribution and reserves come out of it, the rest is
/// carried forward. Err when the uses exceed it or are negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Verwendung {
    pub verwendbar: Betrag,
    pub ausschuettung: Betrag,
    pub einstellung_gewinnruecklagen: Betrag,
    /// Gewinnvortrag (negative: Verlustvortrag) after the resolution.
    pub vortrag: Betrag,
}

pub fn verwendung(
    jahresergebnis: Betrag,
    vortrag_vorjahre: Betrag,
    ausschuettung: Betrag,
    ruecklage: Betrag,
) -> Result<Verwendung, Betrag> {
    let verwendbar = jahresergebnis + vortrag_vorjahre;
    if ausschuettung < Betrag::ZERO
        || ruecklage < Betrag::ZERO
        || ausschuettung + ruecklage > verwendbar.max(Betrag::ZERO)
    {
        return Err(verwendbar);
    }
    Ok(Verwendung {
        verwendbar,
        ausschuettung,
        einstellung_gewinnruecklagen: ruecklage,
        vortrag: verwendbar - ausschuettung - ruecklage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verlustvortrag (the kb names the pair, no catalog case has one): both Vorträge are moved in
    /// full; no reserve, no entry (ja-abschluss-026 nr 1).
    #[test]
    fn ug_vortrag_both_ways() {
        let k = UgKonten {
            einstellung: "7765",
            ruecklage: "2930",
            gewinnvortrag_vor: "2970",
            gewinnvortrag_nach: "7700",
            verlustvortrag_vor: "2978",
            verlustvortrag_nach: "7720",
        };
        let (v, e) = ug_buchungen(Betrag::from(100), Betrag::ZERO, Betrag::from(20), &k);
        assert_eq!(
            (v, e),
            (
                vec![soll("7720", Betrag::from(20)), haben("2978", Betrag::from(20))],
                vec![soll("7765", Betrag::from(100)), haben("2930", Betrag::from(100))]
            )
        );
        assert_eq!(
            ug_buchungen(Betrag::ZERO, Betrag::from(5), Betrag::ZERO, &k),
            (vec![], vec![])
        );
    }

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn deferral_by_months() {
        let r = rechnungsabgrenzung(Betrag::from(2400), d("2026-10-01"), d("2027-09-30"), d("2026-12-31"));
        assert_eq!(r, Some((9, 12, Betrag::from(1800))));
        assert_eq!(
            rechnungsabgrenzung(Betrag::from(100), d("2026-01-01"), d("2026-12-31"), d("2026-12-31")),
            None
        );
        // Wholly after the Stichtag: the whole amount.
        assert_eq!(
            rechnungsabgrenzung(Betrag::from(600), d("2027-01-01"), d("2027-06-30"), d("2026-12-31")),
            Some((6, 6, Betrag::from(600)))
        );
    }
}
