//! Tax estimate of the running year for a single natürliche Person with Betriebe (#207): the
//! Einkommensteuer, the Solidaritätszuschlag and the Gewerbesteuer from the profit of each Betrieb to
//! date, converted to twelve months, plus the income the person states. An estimate, never a
//! Bescheid: each step names its norm and the assumptions are stated by the caller.
//!
//! Order of R 2 EStR (kb `einkommensteuer/ueberblick-und-veranlagung.md`, "Rechenschema"), the
//! Gewerbesteuer and § 35 EStG of kb `einkommensteuer/anlage-s-g-aus-euer.md`, the Freibetrag of kb
//! `einkommensteuer/vorauszahlungen-natuerliche-person.md`. Only the building blocks of the
//! Veranlagung are used; the rule data of the year is the one of `veranlagung`.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::anlagen::{self as an, Gewerbesteuer};
use crate::veranlagung::{Betrieb, Einkunftsart};
use crate::{Fehlt, Offen, OffenArt, Parameter, abzuege, euro_ab, offen, tarif};

const Z: Decimal = Decimal::ZERO;

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EstimateInput {
    pub year: i32,
    /// Months of the year the profit to date covers (1 to 12).
    pub months: u32,
    /// Each Betrieb with its profit to date (`gewinn`), its Einkunftsart and the Hebesatz.
    pub betriebe: Vec<Betrieb>,
    /// Einkünfte outside the books for the whole year, as the person states them; none: not asked.
    #[serde(default)]
    pub other_income: Option<Decimal>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct BetriebEstimate {
    pub bezeichnung: String,
    pub einkunftsart: Einkunftsart,
    pub profit_to_date: Decimal,
    pub profit_year: Decimal,
    pub gewerbesteuer: Option<Gewerbesteuer>,
}

/// One step of the estimate with the norm it applies.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Step {
    pub key: &'static str,
    pub label: &'static str,
    pub label_en: &'static str,
    pub norm: &'static str,
    pub amount: Decimal,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Estimate {
    pub betriebe: Vec<BetriebEstimate>,
    pub summe_der_einkuenfte: Decimal,
    pub sonderausgaben_pauschbetrag: Decimal,
    pub zu_versteuerndes_einkommen: Decimal,
    pub tarifliche_einkommensteuer: Decimal,
    pub ermaessigung_35: Decimal,
    pub festzusetzende_einkommensteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub gewerbesteuer: Decimal,
    /// Einkommensteuer, Solidaritätszuschlag and Gewerbesteuer of the year.
    pub total: Decimal,
    pub steps: Vec<Step>,
}

pub const ACTIVITY: Offen = offen(
    "estimate_activity",
    OffenArt::Rueckfrage,
    "Für einen Betrieb fehlt, ob er ein Gewerbe oder ein freier Beruf ist; davon hängt die Gewerbesteuer ab. Trage es beim Betrieb ein (betrieb.set_activity).",
    "A Betrieb has no kind of activity (Gewerbe or freier Beruf); the Gewerbesteuer depends on it. Enter it on the Betrieb (betrieb.set_activity).",
);
pub const HEBESATZ: Offen = offen(
    "estimate_hebesatz",
    OffenArt::Rueckfrage,
    "Für den Gewerbebetrieb fehlt der Hebesatz der Gemeinde; ohne ihn gibt es keine Gewerbesteuer und keine Ermäßigung nach § 35 EStG. Trage ihn ein (closing.set_input, hebesatz).",
    "The Gewerbebetrieb has no Hebesatz of its municipality; without it there is no Gewerbesteuer and no reduction under § 35 EStG. Enter it (closing.set_input, hebesatz).",
);
pub const MARRIED: Offen = offen(
    "estimate_married",
    OffenArt::Rueckfrage,
    "Ihr seid zwei Personen im Haushalt: Ob ihr zusammen oder einzeln veranlagt werdet, wählt ihr selbst; die Schätzung rechnet nur eine Person allein. Rechne die Erklärung des Jahres mit beiden Personen.",
    "There are two persons in the household: whether you are assessed jointly or separately is your choice; the estimate computes one person alone. Compute the return of the year with both persons.",
);
pub const NEGATIVE_INCOME: Offen = offen(
    "estimate_negative_income",
    OffenArt::Rueckfrage,
    "Weitere Einkünfte gibst du als Betrag ab null an; Verluste außerhalb der Bücher rechnet die Schätzung nicht.",
    "State other income as an amount of zero or more; the estimate does not compute losses outside the books.",
);

fn step(key: &'static str, label: &'static str, label_en: &'static str, norm: &'static str, amount: Decimal) -> Step {
    Step {
        key,
        label,
        label_en,
        norm,
        amount,
    }
}

/// The estimate, or the open point that withholds it.
pub fn estimate(p: &Parameter, e: &EstimateInput) -> Result<Result<Estimate, Offen>, Fehlt> {
    if e.other_income.is_some_and(|x| x < Z) {
        return Ok(Err(NEGATIVE_INCOME));
    }
    let freibetrag = p.d("gewerbe", "freibetrag")?;
    let monate = Decimal::from(e.months.clamp(1, 12));
    let mut betriebe = vec![];
    for b in &e.betriebe {
        let Some(art) = b.einkunftsart else {
            return Ok(Err(ACTIVITY));
        };
        let jahr = (b.gewinn * Decimal::from(12) / monate).round_dp(2);
        // Gewerbeertrag = profit, without Hinzurechnungen and Kürzungen (an assumption of the estimate).
        let gewerbesteuer = match (art, b.hebesatz) {
            (Einkunftsart::Gewerbebetrieb, Some(h)) => Some(an::gewerbesteuer(p, jahr, h)?),
            // A Freibetrag, not a threshold: up to it the Messbetrag is zero whatever the Hebesatz.
            (Einkunftsart::Gewerbebetrieb, None) if jahr <= freibetrag => None,
            (Einkunftsart::Gewerbebetrieb, None) => return Ok(Err(HEBESATZ)),
            _ => None,
        };
        betriebe.push(BetriebEstimate {
            bezeichnung: b.bezeichnung.clone(),
            einkunftsart: art,
            profit_to_date: b.gewinn,
            profit_year: jahr,
            gewerbesteuer,
        });
    }
    let von = |a: Einkunftsart| -> Decimal {
        betriebe
            .iter()
            .filter(|b| b.einkunftsart == a)
            .map(|b| b.profit_year)
            .sum()
    };
    let (gewerbe, selbst) = (
        von(Einkunftsart::Gewerbebetrieb),
        von(Einkunftsart::SelbstaendigeArbeit),
    );
    let weitere = e.other_income.unwrap_or(Z);
    let summe = gewerbe + selbst + weitere;
    let pausch = abzuege::sonderausgaben_pauschbetrag(p, false)?;
    let zve = euro_ab((summe - pausch).max(Z));
    let tariflich = tarif::grundtarif(p, zve)?;
    let gew: Vec<(Decimal, Decimal)> = betriebe
        .iter()
        .filter_map(|b| b.gewerbesteuer.as_ref().map(|g| (g.messbetrag, g.gewerbesteuer)))
        .collect();
    let erm = if gewerbe > Z && !gew.is_empty() {
        let alle = gewerbe.max(Z) + selbst.max(Z) + weitere;
        an::ermaessigung_35(p, &gew, tariflich, gewerbe, alle)?.ermaessigung
    } else {
        Z
    };
    let fest = tariflich - erm;
    let solz = tarif::solz(p, fest, false)?;
    let gewst: Decimal = gew.iter().map(|g| g.1).sum();
    let total = fest + solz + gewst;
    let steps = vec![
        step(
            "summe_der_einkuenfte",
            "Summe der Einkünfte",
            "Total income",
            "§ 2 Abs. 1 bis 3 EStG",
            summe,
        ),
        step(
            "sonderausgaben_pauschbetrag",
            "Sonderausgaben-Pauschbetrag",
            "Flat-rate special expenses",
            "§ 10c EStG",
            pausch,
        ),
        step(
            "zu_versteuerndes_einkommen",
            "Zu versteuerndes Einkommen",
            "Taxable income",
            "§ 2 Abs. 4 und 5 EStG",
            zve,
        ),
        step(
            "tarifliche_einkommensteuer",
            "Tarifliche Einkommensteuer (Grundtarif)",
            "Income tax by the tariff",
            "§ 32a Abs. 1 EStG",
            tariflich,
        ),
        step(
            "ermaessigung_35",
            "Ermäßigung für Gewerbesteuer",
            "Reduction for Gewerbesteuer",
            "§ 35 Abs. 1 EStG",
            erm,
        ),
        step(
            "festzusetzende_einkommensteuer",
            "Einkommensteuer",
            "Einkommensteuer",
            "§ 2 Abs. 6 EStG",
            fest,
        ),
        step(
            "solidaritaetszuschlag",
            "Solidaritätszuschlag",
            "Solidaritätszuschlag",
            "§§ 3, 4 SolzG",
            solz,
        ),
        step(
            "gewerbesteuer",
            "Gewerbesteuer",
            "Gewerbesteuer",
            "§ 11 Abs. 1 Satz 3 Nr. 1, Abs. 2, § 16 GewStG",
            gewst,
        ),
    ];
    Ok(Ok(Estimate {
        betriebe,
        summe_der_einkuenfte: summe,
        sonderausgaben_pauschbetrag: pausch,
        zu_versteuerndes_einkommen: zve,
        tarifliche_einkommensteuer: tariflich,
        ermaessigung_35: erm,
        festzusetzende_einkommensteuer: fest,
        solidaritaetszuschlag: solz,
        gewerbesteuer: gewst,
        total,
        steps,
    }))
}
