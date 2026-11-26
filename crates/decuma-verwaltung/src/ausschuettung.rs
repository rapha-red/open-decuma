//! The Gewinnausschüttung of a GmbH as pure functions over the rule data `verwaltung ausschuettung`
//! (kb verwaltung/gewinnausschuettung-gmbh.md): what may be distributed and the checks before the
//! resolution, the day the income counts as received, the Steuerabzug per Gesellschafter with
//! Kirchensteuer by the Kirchensteuerabzugsmerkmal, the Buchungen by the function of their Konten,
//! and the data of the Steuerbescheinigung. Judgment topics are refused with "hängt von deinem
//! Fall ab", never decided.

use chrono::{Datelike, Days, Months, NaiveDate};
use decuma_commands::{Code, Error, Sprache};
use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;
use serde::Serialize;

use crate::zahlung::{Werte, cent_ab};

fn fall(en: &str, de: &str, next: &str, next_de: &str) -> Error {
    Error::new(Code::Conflict, en).de(de).next(next).next_de(next_de)
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Rahmen {
    /// Jahresüberschuss plus Gewinnvortrag less Verlustvortrag (§ 29 Abs. 1 GmbHG), less the reserve of a UG.
    #[serde(rename = "available")]
    pub verfuegbar: Betrag,
    pub gedeckt: bool,
    pub eigenkapital_danach: Betrag,
    pub stammkapital_erhalten: bool,
    /// The last day of the resolution (§ 42a Abs. 2 GmbHG).
    pub frist_des_beschlusses: NaiveDate,
}

pub struct Grundlagen {
    pub jahresueberschuss: Betrag,
    pub gewinnvortrag: Betrag,
    pub verlustvortrag: Betrag,
    /// The statutory reserve a UG posted for the year (§ 5a Abs. 3 GmbHG): not distributable; zero otherwise.
    pub einstellung_ug: Betrag,
    pub eigenkapital: Betrag,
    pub stammkapital: Betrag,
    pub steuerliches_einlagekonto: Betrag,
    pub geschaeftsjahr: i32,
    /// kleinst or klein count as small (§ 267 Abs. 1, § 267a HGB).
    pub klein: bool,
}

/// The checks before the resolution. Refused: an amount above what may be distributed or into the
/// Stammkapital (`validation`, both figures), and an Einlagekonto in use, whose use depends on the
/// case (`conflict`).
pub fn rahmen(w: &Werte, g: &Grundlagen, betrag: Betrag) -> Result<Rahmen, Error> {
    let verfuegbar = g.jahresueberschuss + g.gewinnvortrag - g.verlustvortrag - g.einstellung_ug;
    let danach = g.eigenkapital - betrag;
    // A distribution wished in a year with a Jahresfehlbetrag (kb verwaltung/offenlegung-feststellung-
    // transparenzregister.md, "Feststellung"): no amount is proposed, whatever the older Gewinnvortrag.
    if betrag > Betrag::ZERO && g.jahresueberschuss < Betrag::ZERO {
        return Err(fall(
            "the year closes with a Jahresfehlbetrag; whether and how much of an older Gewinnvortrag may be distributed depends on your case",
            "Das Jahr schließt mit einem Jahresfehlbetrag. Ob und wie viel aus einem älteren Gewinnvortrag ausgeschüttet werden darf, hängt von deinem Fall ab.",
            "Adopt the year with the Jahresfehlbetrag carried forward (closing.feststellungsbeschluss) and clarify a distribution with your adviser.",
            "Den Beschluss mit Vortrag auf neue Rechnung nehmen und eine Ausschüttung mit deiner Beraterin oder deinem Berater klären",
        ));
    }
    if betrag > Betrag::ZERO && (betrag > verfuegbar || danach < g.stammkapital) {
        return Err(Error::new(
            Code::Validation,
            format!("{betrag} exceeds what may be distributed ({verfuegbar}) or touches the Stammkapital ({})", g.stammkapital),
        )
        .de(format!(
            "Der Betrag übersteigt, was ausgeschüttet werden darf, oder greift das Stammkapital an: verfügbar {}, Eigenkapital danach {}, Stammkapital {}.",
            Sprache::De.eur(verfuegbar),
            Sprache::De.eur(danach),
            Sprache::De.eur(g.stammkapital)
        ))
        .next("Lower the amount.")
        .next_de("Betrag senken"));
    }
    if g.steuerliches_einlagekonto > Betrag::ZERO {
        return Err(fall(
            "the steuerliches Einlagekonto holds an amount; whether it counts as used depends on your case",
            "Das steuerliche Einlagekonto weist einen Betrag aus; ob es als verwendet gilt, hängt von deinem Fall ab.",
            "Clarify the use of the Einlagekonto (§ 27 KStG) before the resolution.",
            "Die Verwendung des Einlagekontos vor dem Beschluss klären",
        ));
    }
    let monate = w.ganz(if g.klein {
        "beschlussfrist_monate_klein"
    } else {
        "beschlussfrist_monate"
    });
    let frist = NaiveDate::from_ymd_opt(g.geschaeftsjahr + 1, 1, 1)
        .map(|d| d + Months::new(monate) - Days::new(1))
        .ok_or_else(|| Error::new(Code::Validation, "no such year").de("Dieses Jahr gibt es nicht."))?;
    Ok(Rahmen {
        verfuegbar,
        gedeckt: true,
        eigenkapital_danach: danach,
        stammkapital_erhalten: true,
        frist_des_beschlusses: frist,
    })
}

/// Half of the Stammkapital lost (§ 49 Abs. 3 GmbHG, as the kb reads it): the equity of the balance
/// sheet below half the subscribed capital; a deficit not covered by equity counts as negative equity.
pub fn haelfte_verloren(eigenkapital: Betrag, gezeichnetes_kapital: Betrag) -> bool {
    eigenkapital < gezeichnetes_kapital / Betrag::from(2)
}

/// The day the income counts as received: the day of payment of the resolution, else the day
/// after it (§ 44 Abs. 2 EStG). Anmeldung and payment to the Finanzamt fall on it.
pub fn zufluss(beschluss: NaiveDate, auszahlungstag: Option<NaiveDate>) -> NaiveDate {
    auszahlungstag.unwrap_or(beschluss + Days::new(1))
}

/// Who receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Empfaenger {
    /// A natural person with the Kirchensteuer rate of the Merkmal valid for the year of the
    /// receipt (none: not kirchensteuerpflichtig, Nullwert, or no Merkmal for that year).
    Person { kirchensteuer_satz: Option<Betrag> },
    /// A domestic Kapitalgesellschaft: the same withholding, no Kirchensteuer.
    Kapitalgesellschaft,
}

/// The Kirchensteuer rate that applies: only from a Merkmal of the year of the receipt
/// (§ 51a Abs. 2c EStG); the seat of the GmbH plays no part.
pub fn kirchensteuer_satz(merkmal: Option<(Betrag, i32)>, zufluss: NaiveDate) -> Option<Betrag> {
    merkmal
        .filter(|(s, j)| *j == zufluss.year() && *s > Betrag::ZERO)
        .map(|(s, _)| s)
}

#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Abzug {
    pub brutto: Betrag,
    pub kapitalertragsteuer: Betrag,
    /// After the full-euro step of § 44 Abs. 1 Satz 6 EStG.
    pub kapitalertragsteuer_abzufuehren: Betrag,
    pub solidaritaetszuschlag: Betrag,
    pub kirchensteuer: Betrag,
    pub summe_abzug: Betrag,
    pub auszahlung: Betrag,
    pub einbehalten_nicht_abgefuehrt: Betrag,
}

fn cent(x: Betrag, kaufmaennisch: bool) -> Betrag {
    x.round_dp_with_strategy(
        2,
        if kaufmaennisch {
            RoundingStrategy::MidpointAwayFromZero
        } else {
            RoundingStrategy::ToZero
        },
    )
}

/// The Steuerabzug on `brutto` (§§ 43, 43a, 44, 51a EStG; §§ 3, 4 SolzG), by the parameters
/// `kirchensteuer_rundung` and `volle_euro` of the rule data (or `lesart` given).
pub fn abzug(w: &Werte, brutto: Betrag, e: Empfaenger, lesart: Option<(&str, &str)>) -> Abzug {
    let wert = |k: &str| {
        lesart
            .map(|(r, v)| if k == "kirchensteuer_rundung" { r } else { v }.to_string())
            .unwrap_or_else(|| w.text(k))
    };
    let kaufm = wert("kirchensteuer_rundung") == "kaufmaennisch";
    let einbehalt_ab = wert("volle_euro") == "einbehalt_abgerundet";
    let satz = w.betrag("kapitalertragsteuer_satz") / Betrag::from(100);
    let k = match e {
        Empfaenger::Person {
            kirchensteuer_satz: Some(s),
        } => Some(s / Betrag::from(100)),
        _ => None,
    };
    let roh = match k {
        Some(k) => brutto / (Betrag::ONE / satz + k),
        None => brutto * satz,
    };
    let mut kest = cent(roh, true);
    if einbehalt_ab {
        kest = kest.floor();
    }
    let soli = cent_ab(kest * w.betrag("solidaritaetszuschlag_satz") / Betrag::from(100));
    let kist = k.map_or(Betrag::ZERO, |k| cent(kest * k, kaufm));
    let summe = kest + soli + kist;
    let abzufuehren = kest.floor();
    Abzug {
        brutto,
        kapitalertragsteuer: kest,
        kapitalertragsteuer_abzufuehren: abzufuehren,
        solidaritaetszuschlag: soli,
        kirchensteuer: kist,
        summe_abzug: summe,
        auszahlung: brutto - summe,
        einbehalten_nicht_abgefuehrt: kest - abzufuehren,
    }
}

/// The amount per Gesellschafter by Geschäftsanteil in percent (§ 29 Abs. 3 GmbHG).
pub fn verteilen(betrag: Betrag, anteile_prozent: &[Betrag]) -> Vec<Betrag> {
    anteile_prozent
        .iter()
        .map(|p| (betrag * p / Betrag::from(100)).round_dp(2))
        .collect()
}

/// A Kapitalgesellschaft as Gesellschafterin: the Bezüge stay out except the share treated as
/// non-deductible (§ 8b Abs. 1 and 5 KStG); the withheld tax is credited with the Steuerbescheinigung.
pub fn bei_kapitalgesellschaft(w: &Werte, a: &Abzug) -> (Betrag, Betrag, Betrag) {
    let nab = a.brutto * w.betrag("8b_nicht_abziehbar_prozent") / Betrag::from(100);
    (a.brutto - nab, nab, a.kapitalertragsteuer + a.solidaritaetszuschlag)
}

/// No withholding, an exemption or the Abstandnahme vom Steuerabzug for a Gesellschafterin: never
/// assumed (§§ 43b, 44a, 50c EStG).
pub fn ohne_abzug() -> Error {
    fall(
        "withholding is always made; an exemption depends on your case and needs its certificate",
        "Der Steuerabzug wird vorgenommen; eine Freistellung hängt von deinem Fall ab und braucht ihre Bescheinigung.",
        "Withhold as computed, or clarify the exemption first.",
        "Wie berechnet einbehalten oder die Freistellung vorher klären",
    )
}

/// One Buchung of the distribution by the function of its Konten.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Buchung {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub vorgang: String,
    pub soll: String,
    pub haben: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
}

const VERB: &str = "Verbindlichkeiten gegenüber Gesellschaftern für offene Ausschüttungen";

/// The Buchungen in the two moments of the kb table: the resolution on its day; withholding,
/// payout and payment to the Finanzamt on the day of receipt.
pub fn buchungen(beschluss: NaiveDate, zufluss: NaiveDate, a: &Abzug) -> Vec<Buchung> {
    let b = |datum, vorgang: &str, soll: &str, haben: &str, betrag| Buchung {
        datum,
        vorgang: vorgang.into(),
        soll: soll.into(),
        haben: haben.into(),
        betrag,
    };
    let mut v = vec![
        b(beschluss, "Beschluss", "Gewinnvortrag", VERB, a.brutto),
        b(
            zufluss,
            "Einbehalt Kapitalertragsteuer",
            VERB,
            "Verbindlichkeiten aus einbehaltener Kapitalertragsteuer",
            a.kapitalertragsteuer,
        ),
        b(
            zufluss,
            "Einbehalt Solidaritätszuschlag",
            VERB,
            "Verbindlichkeiten aus einbehaltenem Solidaritätszuschlag",
            a.solidaritaetszuschlag,
        ),
    ];
    if a.kirchensteuer > Betrag::ZERO {
        v.push(b(
            zufluss,
            "Einbehalt Kirchensteuer",
            VERB,
            "Verbindlichkeiten aus einbehaltener Kirchensteuer",
            a.kirchensteuer,
        ));
    }
    v.push(b(zufluss, "Auszahlung", VERB, "Bank", a.auszahlung));
    v.push(b(
        zufluss,
        "Abführung an das Finanzamt",
        "Verbindlichkeiten aus einbehaltener Kapitalertragsteuer und aus einbehaltenem Solidaritätszuschlag",
        "Bank",
        a.summe_abzug,
    ));
    v
}

/// The data of the Steuerbescheinigung, available once the tax is paid (§ 45a Abs. 2 EStG).
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Bescheinigungsdaten {
    pub ausstellbar_ab: NaiveDate,
    pub beschluss_vom: NaiveDate,
    pub zahlungstag: NaiveDate,
    #[serde(rename = "period")]
    pub zeitraum: i32,
    pub kapitalertraege: Betrag,
    pub kapitalertragsteuer: Betrag,
    pub solidaritaetszuschlag: Betrag,
    pub kirchensteuer: Betrag,
    pub leistungen_aus_dem_einlagekonto: Betrag,
}

pub fn bescheinigungsdaten(
    beschluss: NaiveDate,
    zufluss: NaiveDate,
    geschaeftsjahr: i32,
    a: &Abzug,
    abgefuehrt_am: Option<NaiveDate>,
) -> Result<Bescheinigungsdaten, Error> {
    let am = abgefuehrt_am.ok_or_else(|| {
        fall(
            "the Steuerbescheinigung follows the payment of the withheld tax",
            "Die Steuerbescheinigung folgt erst auf die Zahlung der einbehaltenen Steuer.",
            "Record the payment to the Finanzamt first.",
            "Erst die Zahlung an das Finanzamt festhalten",
        )
    })?;
    Ok(Bescheinigungsdaten {
        ausstellbar_ab: am,
        beschluss_vom: beschluss,
        zahlungstag: zufluss,
        zeitraum: geschaeftsjahr,
        kapitalertraege: a.brutto,
        kapitalertragsteuer: a.kapitalertragsteuer,
        solidaritaetszuschlag: a.solidaritaetszuschlag,
        kirchensteuer: a.kirchensteuer,
        leistungen_aus_dem_einlagekonto: Betrag::ZERO,
    })
}

/// What is declared and paid over for one day of receipt with several Gesellschafter.
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Tag {
    /// Each Gesellschafter's withholding to the cent: the amounts of the Steuerbescheinigungen.
    pub je_gesellschafter: Vec<Abzug>,
    /// The Kapitalertragsteuer withheld on the day, to the cent.
    pub kapitalertragsteuer_einbehalten: Betrag,
    /// Declared and paid over: the sum of the day down to full euros (§ 44 Abs. 1 Satz 6 EStG:
    /// "die zu demselben Zeitpunkt abzuführen ist").
    pub kapitalertragsteuer_abzufuehren: Betrag,
    /// The rest on one named line: "einbehalten, nicht abgeführt". No source splits the rounded
    /// sum back to the Gesellschafter, so it is not split.
    pub einbehalten_nicht_abgefuehrt: Betrag,
}

impl Tag {
    /// Paid to the Finanzamt on the day: the Kapitalertragsteuer in full euros with the
    /// Solidaritätszuschlag and the Kirchensteuer of the day.
    pub fn abfuehrung(&self) -> Betrag {
        self.kapitalertragsteuer_abzufuehren
            + self
                .je_gesellschafter
                .iter()
                .map(|a| a.solidaritaetszuschlag + a.kirchensteuer)
                .sum::<Betrag>()
    }
    /// What stays on the liability "Verbindlichkeiten aus einbehaltener Kapitalertragsteuer" after
    /// the payment: the rest of the statutory rounding. Never booked away by the product, never
    /// carried into another day's Anmeldung; the year-end check of the clearing Konten lists it.
    pub fn rest_der_verbindlichkeit(&self) -> Betrag {
        self.je_gesellschafter.iter().map(|a| a.summe_abzug).sum::<Betrag>() - self.abfuehrung()
    }
}

/// The withholding of one day for several Gesellschafter: each to the cent, the full-euro step
/// once on the sum of the day.
pub fn tag(w: &Werte, brutto_je: &[(Betrag, Empfaenger)]) -> Tag {
    let kaufm = w.text("kirchensteuer_rundung");
    let je: Vec<Abzug> = brutto_je
        .iter()
        .map(|(b, e)| abzug(w, *b, *e, Some((&kaufm, "nur_abfuehrung_abgerundet"))))
        .collect();
    let summe: Betrag = je.iter().map(|a| a.kapitalertragsteuer).sum();
    Tag {
        kapitalertragsteuer_einbehalten: summe,
        kapitalertragsteuer_abzufuehren: summe.floor(),
        einbehalten_nicht_abgefuehrt: summe - summe.floor(),
        je_gesellschafter: je,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn werte() -> Werte {
        Werte::aus(&json!([
            { "schluessel": "kapitalertragsteuer_satz", "wert": "25" },
            { "schluessel": "solidaritaetszuschlag_satz", "wert": "5.5" },
            { "schluessel": "kirchensteuer_rundung", "wert": "kaufmaennisch" },
            { "schluessel": "volle_euro", "wert": "einbehalt_abgerundet" },
        ]))
    }

    /// Several Gesellschafter, one payment day (kb verwaltung/gewinnausschuettung-gmbh.md,
    /// "Rundung"; § 44 Abs. 1 Satz 6 EStG): the full euro is taken once from the sum of the day;
    /// the Steuerbescheinigungen add up exactly to what is declared and paid plus the named rest.
    #[test]
    fn volle_euro_auf_die_summe_des_tages() {
        let w = werte();
        let p = |s: i64| Empfaenger::Person {
            kirchensteuer_satz: Some(Betrag::from(s)),
        };
        let t = tag(&w, &[(Betrag::from(40000), p(9)), (Betrag::from(40000), p(8))]);
        assert_eq!(t.je_gesellschafter[0].kapitalertragsteuer, "9779.95".parse().unwrap());
        assert_eq!(t.je_gesellschafter[1].kapitalertragsteuer, "9803.92".parse().unwrap());
        assert_eq!(
            t.kapitalertragsteuer_abzufuehren,
            Betrag::from(19583),
            "not 9779 + 9803"
        );
        assert_eq!(t.einbehalten_nicht_abgefuehrt, "0.87".parse().unwrap());
        let bescheinigt: Betrag = t.je_gesellschafter.iter().map(|a| a.kapitalertragsteuer).sum();
        assert_eq!(
            bescheinigt,
            t.kapitalertragsteuer_abzufuehren + t.einbehalten_nicht_abgefuehrt
        );
    }
}
