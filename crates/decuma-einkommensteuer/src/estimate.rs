//! Tax estimate of the running year for a natürliche Person with Betriebe, alone or assessed
//! together with the spouse (#207, #32, kb
//! einkommensteuer/steuerschaetzung-und-ruecklage.md): the profit of each Betrieb for the year
//! (`project_profit`), the Einkommensteuer with Vorsorge, Solidaritätszuschlag, Kirchensteuer and
//! Gewerbesteuer (`estimate`) and the monthly reserve beside the Vorauszahlungen (`reserve`). An
//! estimate, never a Bescheid: each step names its norm, each product rule is a note.
//!
//! Order of R 2 EStR (kb `einkommensteuer/ueberblick-und-veranlagung.md`, "Rechenschema"), the
//! Gewerbesteuer and § 35 EStG of kb `einkommensteuer/anlage-s-g-aus-euer.md`, the Freibetrag of kb
//! `einkommensteuer/vorauszahlungen-natuerliche-person.md`. Only the building blocks of the
//! Veranlagung are used; the rule data of the year is the one of `veranlagung`.

use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::anlagen::{self as an, Gewerbesteuer};
use crate::veranlagung::{Betrieb, Einkunftsart};
use crate::{Fehlt, Offen, OffenArt, Parameter, abzuege, euro_ab, offen, tarif};

const Z: Decimal = Decimal::ZERO;

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EstimateInput {
    pub year: i32,
    /// Each Betrieb with its profit of the year (`gewinn`, from `project_profit`), its Einkunftsart
    /// and the Hebesatz.
    pub betriebe: Vec<Betrieb>,
    /// Income outside the books for the year, by kind, as the person states it.
    #[serde(default)]
    pub other_income: OtherIncome,
    /// Contributions of the year; none: not stated (only the Pauschbetrag, the estimate errs high).
    #[serde(default)]
    pub vorsorge: Option<VorsorgeInput>,
    #[serde(default)]
    pub church: Church,
    /// Kinder with a claim for the whole year (one parent's Freibeträge each, for the Kirchensteuer).
    #[serde(default)]
    pub children: u32,
    /// A household of two: without `spouse` the estimate asks first.
    #[serde(default)]
    pub joint: bool,
    /// The spouse under Zusammenveranlagung (§ 26b EStG); read only with `joint`.
    #[serde(default)]
    pub spouse: Option<Spouse>,
    #[serde(default)]
    pub gewerbe: GewerbeFacts,
}

/// Facts of the Gewerbebetriebe beside their profit (kb, "Gewerbeertrag gleich Gewinn als Annahme").
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GewerbeFacts {
    /// The full Finanzierungsentgelte of the year (interest, rents, leases, licences), or a sum known
    /// to be at least as high.
    #[serde(default)]
    pub financing_upper_bound: Decimal,
    /// Shares in corporations or partnerships in the business assets.
    #[serde(default)]
    pub holdings: bool,
    /// Real estate in the business assets.
    #[serde(default)]
    pub real_estate: bool,
}

/// The spouse assessed together with the person (kb einkommensteuer/steuerschaetzung-und-
/// ruecklage.md, "Andere Einkünfte der Person"; kb einkommensteuer/zusammenveranlagung.md): income,
/// contributions and church membership; the Betriebe of the books count for the couple.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Spouse {
    #[serde(default)]
    pub income: OtherIncome,
    /// Contributions of the year; none: not stated (the lower Höchstbetrag, the estimate errs high).
    #[serde(default)]
    pub vorsorge: Option<VorsorgeInput>,
    /// Member of a church that levies Kirchensteuer; none: not stated.
    #[serde(default)]
    pub church_member: Option<bool>,
    /// Both spouses belong to the same church; otherwise no Kirchensteuer is estimated.
    #[serde(default)]
    pub same_church: bool,
}

/// Income outside the books (kb einkommensteuer/steuerschaetzung-und-ruecklage.md, "Andere
/// Einkünfte der Person").
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OtherIncome {
    #[serde(default)]
    pub wages: Option<Wages>,
    /// Rent, pensions and other income taxed by the tariff, after their costs.
    #[serde(default)]
    pub in_tariff: Decimal,
    /// Kapitalerträge that bore Kapitalertragsteuer: abgegolten (§ 43 Abs. 5 EStG), so neither the
    /// income nor the tax withheld enters the estimate. Kept to say so.
    #[serde(default)]
    pub capital_income: Option<CapitalIncome>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Wages {
    /// Einkünfte aus nichtselbständiger Arbeit: the wages after Werbungskosten.
    pub income: Decimal,
    #[serde(default)]
    pub lohnsteuer: Decimal,
    #[serde(default)]
    pub solidaritaetszuschlag: Decimal,
    #[serde(default)]
    pub kirchensteuer: Decimal,
    /// Own contribution to the gesetzliche Rentenversicherung (Lohnsteuerbescheinigung Nr. 23a).
    #[serde(default)]
    pub pension_employee: Decimal,
    /// Tax-free employer share to it (Nr. 22a, § 3 Nr. 62 EStG): added before the cap and deducted
    /// after it (§ 10 Abs. 1 Nr. 2 Satz 6, Abs. 3 Satz 5 EStG).
    #[serde(default)]
    pub pension_employer: Decimal,
    /// Answer to the question whether the Höchstbetrag of the Altersvorsorge is reduced for this
    /// employment (§ 10 Abs. 3 Satz 3 EStG); none: not answered.
    #[serde(default)]
    pub pension_cap_reduced: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CapitalIncome {
    pub income: Decimal,
    #[serde(default)]
    pub kapitalertragsteuer: Decimal,
}

/// Vorsorgeaufwendungen of the year (§ 10 Abs. 1 Nr. 2, 3, 3a EStG).
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VorsorgeInput {
    /// gesetzliche Rentenversicherung, Versorgungswerk or Basisrente, own contributions.
    #[serde(default)]
    pub altersvorsorge: Decimal,
    /// Basis-Krankenversicherung.
    #[serde(default)]
    pub kv: Decimal,
    /// The health insurance gives a right to Krankengeld (minus 4 Prozent).
    #[serde(default)]
    pub krankengeld: bool,
    #[serde(default)]
    pub pv: Decimal,
    /// Further insurance (unemployment, disability, liability, accident, life).
    #[serde(default)]
    pub sonstige: Decimal,
    /// A tax-free subsidy or Beihilfe towards the health insurance (1.900 instead of 2.800 Euro).
    #[serde(default)]
    pub zuschuss: bool,
}

/// Church membership as the person states it; the rate follows the Land of residence.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Church {
    #[default]
    NotStated,
    NoMember,
    /// Two-letter code of the Land of residence (BY, BW, NW, ...); in Baden-Württemberg the rate of a
    /// römisch-katholisch member depends on the postcode, so both are asked there.
    Member {
        land: String,
        #[serde(default)]
        roman_catholic: Option<bool>,
        #[serde(default)]
        postcode: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct BetriebEstimate {
    pub bezeichnung: String,
    pub einkunftsart: Einkunftsart,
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

/// What the Vorsorge adds to the Sonderausgaben (§ 10 Abs. 3, 4 EStG).
#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct VorsorgeAbzug {
    pub hoechstbetrag_nr_3_und_3a: Decimal,
    pub kranken_und_pflege: Decimal,
    pub altersvorsorge: Decimal,
    pub total: Decimal,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Estimate {
    pub betriebe: Vec<BetriebEstimate>,
    pub summe_der_einkuenfte: Decimal,
    pub vorsorge: VorsorgeAbzug,
    pub sonderausgaben_pauschbetrag: Decimal,
    pub sonderausgaben: Decimal,
    pub zu_versteuerndes_einkommen: Decimal,
    pub tarifliche_einkommensteuer: Decimal,
    pub ermaessigung_35: Decimal,
    pub festzusetzende_einkommensteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    /// The tariff tax on the income minus the Freibeträge for children, before § 35 EStG.
    pub kirchensteuer_bemessung: Decimal,
    pub kirchensteuer: Decimal,
    pub gewerbesteuer: Decimal,
    /// Lohnsteuer, Solidaritätszuschlag and (for a member) Kirchensteuer withheld from wages.
    pub tax_withheld: Decimal,
    /// Einkommensteuer, Solidaritätszuschlag, Kirchensteuer and Gewerbesteuer of the year.
    pub total: Decimal,
    pub steps: Vec<Step>,
    /// The assumptions it is computed with and the questions that would make it closer.
    pub notes: Vec<Offen>,
}

pub const ACTIVITY: Offen = offen(
    "estimate_activity",
    OffenArt::Rueckfrage,
    "Für einen Betrieb fehlt, ob er ein Gewerbe oder ein freier Beruf ist; davon hängt die Gewerbesteuer ab. Trage es in den Steuer-Einstellungen beim Betrieb ein.",
    "A Betrieb has no kind of activity (Gewerbe or freier Beruf); the Gewerbesteuer depends on it. Enter it on the Betrieb in the tax settings.",
);
pub const HEBESATZ: Offen = offen(
    "estimate_hebesatz",
    OffenArt::Rueckfrage,
    "Für den Gewerbebetrieb fehlt der Hebesatz der Gemeinde; ohne ihn gibt es keine Gewerbesteuer und keine Ermäßigung nach § 35 EStG. Trage ihn im Jahresabschluss ein.",
    "The Gewerbebetrieb has no Hebesatz of its municipality; without it there is no Gewerbesteuer and no reduction under § 35 EStG. Enter it in the Jahresabschluss.",
);
pub const MARRIED: Offen = offen(
    "estimate_married",
    OffenArt::Rueckfrage,
    "Ihr seid zwei Personen im Haushalt: Die Schätzung rechnet mit Zusammenveranlagung, sobald du die Einkünfte, Beiträge und Kirchenmitgliedschaft deines Ehegatten für das Jahr angibst. Werdet ihr einzeln veranlagt, rechne die Erklärung des Jahres mit beiden Personen.",
    "There are two persons in the household: the estimate computes a joint assessment once you state your spouse's income, contributions and church membership for the year. If you are assessed separately, compute the return of the year with both persons.",
);
pub const NEGATIVE_INCOME: Offen = offen(
    "estimate_negative_income",
    OffenArt::Rueckfrage,
    "Einen Verlust außerhalb der Bücher rechnet die Schätzung nicht: ob und wie weit er ausgeglichen wird, hängt von seiner Art ab. Gib an, welcher Art der Verlust ist, oder gib die übrigen Einkünfte ab null an.",
    "The estimate does not compute a loss outside the books: whether and how far it is offset depends on its kind. State the kind of the loss, or state the other income as zero or more.",
);
pub const PROFIT_BASIS: Offen = offen(
    "estimate_profit_basis",
    OffenArt::Rueckfrage,
    "Für eine Hochrechnung sind noch keine drei Monate abgeschlossen, und es gibt weder deine Prognose noch einen Gewinn des Vorjahrs in den Büchern. Gib deinen erwarteten Gewinn des Jahres an.",
    "Fewer than three months are completed for a projection, and there is neither your forecast nor a profit of the year before in the books. State the profit you expect for the year.",
);
pub const HINZURECHNUNG: Offen = offen(
    "estimate_hinzurechnung",
    OffenArt::Rueckfrage,
    "Zinsen, Mieten, Pachten, Leasingraten und Lizenzen des Betriebs können zusammen über 200.000 Euro liegen; dann erhöht eine Hinzurechnung die Gewerbesteuer. Gib die Summe dieser Beträge für das Jahr an.",
    "Interest, rents, leases and licence fees of the Betrieb may add up to more than 200,000 euros; then an addition raises the Gewerbesteuer. State the sum of these amounts for the year.",
);
pub const HOLDINGS: Offen = offen(
    "estimate_holdings",
    OffenArt::Rueckfrage,
    "Der Betrieb hält Beteiligungen an Kapital- oder Personengesellschaften: Dividenden und Verlustanteile werden dem Gewerbeertrag hinzugerechnet. Gib den Gewerbeertrag des Jahres an, den du erwartest, oder rechne die Gewerbesteuer mit der Erklärung.",
    "The Betrieb holds shares in corporations or partnerships: dividends and shares of losses are added to the Gewerbeertrag. State the Gewerbeertrag you expect for the year, or compute the Gewerbesteuer with the return.",
);
pub const PREPAYMENTS: Offen = offen(
    "estimate_prepayments",
    OffenArt::Rueckfrage,
    "Für das Jahr fehlt der Vorauszahlungsbescheid: ohne die festgesetzten Vorauszahlungen gibt es keine Rücklage je Monat. Erfasse den Bescheid bei der Post vom Finanzamt, oder gib an, dass keine Vorauszahlungen festgesetzt sind.",
    "The Vorauszahlungsbescheid of the year is missing: without the fixed Vorauszahlungen there is no monthly reserve. Record the Bescheid with the mail from the Finanzamt, or state that no Vorauszahlungen were fixed.",
);
pub const CHURCH_JOINT: Offen = offen(
    "estimate_church_joint",
    OffenArt::Rueckfrage,
    "Ihr gehört nicht beide derselben Kirche an, oder eure Angaben lassen das offen: das besondere Kirchgeld und die Aufteilung regelt das Land. Die Schätzung zeigt keine Kirchensteuer; rechne mit dem Kirchensteuerbetrag eures letzten Bescheids.",
    "You do not both belong to the same church, or your details leave it open: the Land rules the special church levy and the split. The estimate shows no Kirchensteuer; count on the Kirchensteuer of your last Bescheid.",
);

// Assumptions, stated beside every estimate they apply to (kb "Folgen für die Software").
pub const NOTE_ESTIMATE: Offen = offen(
    "estimate_not_bescheid",
    OffenArt::Fachlich,
    "Eine Schätzung aus deinen Buchungen, kein Bescheid: die Steuer setzen Finanzamt und Gemeinde fest.",
    "An estimate from your bookings, not a Bescheid: the Finanzamt and the Gemeinde assess the tax.",
);
pub const NOTE_VORSORGE: Offen = offen(
    "estimate_vorsorge_missing",
    OffenArt::Rueckfrage,
    "Vorsorgeaufwendungen nicht berücksichtigt, Schätzung eher zu hoch: gib deine Beiträge zu Kranken-, Pflege- und Rentenversicherung des Jahres an.",
    "Vorsorgeaufwendungen not counted, the estimate errs high: state your health, care and pension contributions of the year.",
);
pub const NOTE_PENSION_CAP: Offen = offen(
    "estimate_pension_cap",
    OffenArt::Rueckfrage,
    "Du hast Arbeitslohn: Erwirbst du dort eine Altersversorgung ohne eigene Beiträge (zum Beispiel als Beamter oder Gesellschafter-Geschäftsführer)? Dann ist der Höchstbetrag der Altersvorsorge gekürzt. Bis zu deiner Antwort zählt keine Altersvorsorge, die Schätzung fällt eher zu hoch aus.",
    "You have wages: do you earn a pension there without own contributions (for example as a civil servant or shareholder-director)? Then the Höchstbetrag of the Altersvorsorge is reduced. Until you answer no Altersvorsorge counts, the estimate errs high.",
);
pub const NOTE_PENSION_REDUCED: Offen = offen(
    "estimate_pension_reduced",
    OffenArt::Fachlich,
    "Höchstbetrag der Altersvorsorge gekürzt (§ 10 Abs. 3 Satz 3 EStG): die Schätzung setzt keine Altersvorsorge an und fällt eher zu hoch aus.",
    "Höchstbetrag of the Altersvorsorge reduced (§ 10 Abs. 3 Satz 3 EStG): the estimate counts no Altersvorsorge and errs high.",
);
pub const NOTE_CHURCH_PLACE: Offen = offen(
    "estimate_church_place",
    OffenArt::Rueckfrage,
    "In Baden-Württemberg gilt für die römisch-katholische Kirchensteuer in einem Ort ein höherer Satz (9 statt 8 Prozent); solange deine Angaben den Satz offen lassen, zeigt die Schätzung keine Kirchensteuer. Gib an, ob du römisch-katholisch bist, und deine Postleitzahl.",
    "In Baden-Württemberg one place has a higher rate for the Roman Catholic Kirchensteuer (9 instead of 8 percent); while your details leave the rate open, the estimate shows no Kirchensteuer. State whether you are Roman Catholic, and your postcode.",
);
pub const NOTE_CHURCH_MISSING: Offen = offen(
    "estimate_church_missing",
    OffenArt::Rueckfrage,
    "Ohne Kirchensteuer gerechnet: ob du Mitglied einer Kirche bist und in welchem Land du wohnst, steht nicht in deinen Angaben. Als Mitglied fällt die Steuer höher aus.",
    "Computed without Kirchensteuer: whether you belong to a church and the Land you live in are not in your details. As a member the tax is higher.",
);
pub const NOTE_CHURCH: Offen = offen(
    "estimate_church",
    OffenArt::Fachlich,
    "Kirchensteuer nach dem Satz des Landes, in dem du wohnst, auf die Einkommensteuer vor der Ermäßigung für Gewerbesteuer; ohne Kappung, ohne Mindestbetrag und ohne Abzug der gezahlten Kirchensteuer als Sonderausgabe. Bei sehr niedriger Einkommensteuer kann ein Mindestbetrag des Landes die Kirchensteuer um wenige Euro erhöhen.",
    "Kirchensteuer at the rate of the Land you live in, on the Einkommensteuer before the reduction for Gewerbesteuer; without capping, without a minimum amount and without deducting the Kirchensteuer paid as Sonderausgabe. With a very low Einkommensteuer a minimum amount of the Land can raise the Kirchensteuer by a few euros.",
);
pub const NOTE_CHILDREN: Offen = offen(
    "estimate_children",
    OffenArt::Fachlich,
    "Für deine Kinder zählt das Kindergeld; die Freibeträge für Kinder mindern nur die Bemessung der Kirchensteuer. Sind die Freibeträge günstiger, fällt die Steuer niedriger aus.",
    "For your children the Kindergeld counts; the Freibeträge for children reduce only the base of the Kirchensteuer. If the Freibeträge are more favourable, the tax is lower.",
);
pub const NOTE_GEWERBEERTRAG: Offen = offen(
    "estimate_gewerbeertrag",
    OffenArt::Fachlich,
    "Gewerbeertrag gleich Gewinn, ohne Hinzurechnungen und Kürzungen (§ 7 GewStG); als Ausgabe gebuchte Gewerbesteuer mindert den Gewinn nicht.",
    "Gewerbeertrag equal to the profit, without Hinzurechnungen and Kürzungen (§ 7 GewStG); Gewerbesteuer booked as an expense does not reduce the profit.",
);
pub const NOTE_REAL_ESTATE: Offen = offen(
    "estimate_real_estate",
    OffenArt::Fachlich,
    "Grundbesitz im Betriebsvermögen: die Kürzung um die Grundsteuer (§ 9 Nr. 1 GewStG) ist nicht abgezogen, die Gewerbesteuer fällt eher zu hoch aus.",
    "Real estate in the business assets: the reduction by the Grundsteuer (§ 9 Nr. 1 GewStG) is not deducted, the Gewerbesteuer errs high.",
);
pub const NOTE_CAPITAL: Offen = offen(
    "estimate_capital_income",
    OffenArt::Fachlich,
    "Kapitalerträge mit Abgeltungsteuer zählen nicht mit: die Steuer darauf ist mit dem Abzug abgegolten (§ 43 Abs. 5 EStG), sie wird weder angesetzt noch angerechnet.",
    "Capital income that bore Abgeltungsteuer does not count: the tax on it is settled by the deduction (§ 43 Abs. 5 EStG), it is neither added nor credited.",
);
pub const NOTE_SINGLE: Offen = offen(
    "estimate_single",
    OffenArt::Fachlich,
    "Eine Person allein (Grundtarif), ohne Verlustvortrag und ohne Sonderausgaben über die Vorsorge und den Pauschbetrag hinaus.",
    "One person alone (Grundtarif), without loss carried forward and without Sonderausgaben beyond the Vorsorge and the Pauschbetrag.",
);
pub const NOTE_JOINT: Offen = offen(
    "estimate_joint",
    OffenArt::Fachlich,
    "Zusammenveranlagung mit deinem Ehegatten (Splitting-Verfahren), ohne Verlustvortrag und ohne Sonderausgaben über die Vorsorge und den Pauschbetrag hinaus.",
    "Joint assessment with your spouse (Splitting-Verfahren), without loss carried forward and without Sonderausgaben beyond the Vorsorge and the Pauschbetrag.",
);
pub const NOTE_REDUCTION: Offen = offen(
    "estimate_reduction",
    OffenArt::Fachlich,
    "Die Vorauszahlungen sind höher als die geschätzte Steuer: es ist nichts zurückzulegen. Ob du eine Herabsetzung beantragst, entscheidest du; Decuma bereitet den Antrag nur vor.",
    "The Vorauszahlungen are higher than the estimated tax: nothing to put aside. Whether you apply for a reduction is your decision; Decuma only prepares the application.",
);
pub const NOTE_FURTHER: Offen = offen(
    "estimate_further_changes",
    OffenArt::Fachlich,
    "Das Finanzamt kann die Vorauszahlungen noch ändern und passt mit dem Bescheid meist auch die des Folgejahrs an; im Folgejahr können Abschlusszahlung und höhere Vorauszahlungen zusammenkommen. Die Umsatzsteuer ist nicht enthalten.",
    "The Finanzamt can still change the Vorauszahlungen and with the Bescheid usually adjusts those of the next year too; in the next year the final payment and higher Vorauszahlungen can come together. Umsatzsteuer is not included.",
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

// --- Profit of the year ---------------------------------------------------------------------

/// Where the profit of a Betrieb for the year comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfitBasis {
    /// The completed months converted to the months of activity in the year.
    Projection,
    /// The person's own forecast; it always wins.
    Forecast,
    /// The estimate of the Fragebogen zur steuerlichen Erfassung, in the year of the start.
    Questionnaire,
    /// The profit of the year before from the books.
    PreviousYear,
    /// The year is over: the booked profit.
    FullYear,
}

#[derive(Clone, Debug, Default)]
pub struct ProfitFacts {
    pub year: i32,
    pub today: NaiveDate,
    /// The first day of the activity; none or before the year: the whole year.
    pub start: Option<NaiveDate>,
    /// The profit of the completed months, without the depreciation of the Anlagenverzeichnis.
    pub profit_completed: Decimal,
    /// The depreciation of the year from the Anlagenverzeichnis, deducted once.
    pub depreciation: Decimal,
    pub forecast: Option<Decimal>,
    pub questionnaire: Option<Decimal>,
    pub previous_year: Option<Decimal>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct ProjectedProfit {
    pub basis: ProfitBasis,
    pub completed_months: u32,
    pub activity_months: u32,
    pub profit: Decimal,
}

/// Months completed before `today` and months of activity in the year (counting the month of the
/// start); a past year is complete.
pub fn months(year: i32, today: NaiveDate, start: Option<NaiveDate>) -> (u32, u32) {
    let erster = start.filter(|s| s.year() == year).map_or(1, |s| s.month());
    let aktiv = 13 - erster;
    let fertig = match today.year().cmp(&year) {
        std::cmp::Ordering::Greater => aktiv,
        std::cmp::Ordering::Less => 0,
        std::cmp::Ordering::Equal => today.month().saturating_sub(erster),
    };
    (fertig, aktiv)
}

/// Product rule of the kb: the person's forecast first; from three completed months the projection
/// of the completed months (the running month counts neither in the profit nor in the divisor),
/// the yearly depreciation deducted once; before that the Fragebogen in the year of the start, else
/// the year before, else a Rückfrage.
pub fn project_profit(f: &ProfitFacts) -> Result<ProjectedProfit, Offen> {
    let (fertig, aktiv) = months(f.year, f.today, f.start);
    let mit = |basis, profit| {
        Ok(ProjectedProfit {
            basis,
            completed_months: fertig,
            activity_months: aktiv,
            profit,
        })
    };
    if let Some(x) = f.forecast {
        return mit(ProfitBasis::Forecast, x);
    }
    if fertig == aktiv {
        return mit(ProfitBasis::FullYear, f.profit_completed - f.depreciation);
    }
    if fertig >= 3 {
        let x = (f.profit_completed * Decimal::from(aktiv) / Decimal::from(fertig)).round_dp(2);
        return mit(ProfitBasis::Projection, x - f.depreciation);
    }
    let gruendung = f.start.is_some_and(|s| s.year() == f.year);
    match (gruendung, f.questionnaire, f.previous_year) {
        (true, Some(x), _) => mit(ProfitBasis::Questionnaire, x),
        (false, _, Some(x)) => mit(ProfitBasis::PreviousYear, x),
        _ => Err(PROFIT_BASIS),
    }
}

// --- Sonderausgaben and Kirchensteuer -------------------------------------------------------

/// The Vorsorge of a person alone; `altersvorsorge` false while the Höchstbetrag may be reduced. The
/// pension contributions from wages count with the tax-free employer share, which is deducted again
/// after the cap (§ 10 Abs. 1 Nr. 2 Satz 6, Abs. 3 Satz 5 EStG).
pub fn vorsorge(
    p: &Parameter,
    v: &VorsorgeInput,
    altersvorsorge: bool,
    pension_employee: Decimal,
    pension_employer: Decimal,
) -> Result<VorsorgeAbzug, Fehlt> {
    vorsorge_household(p, &[(Some(v), pension_employee, pension_employer)], altersvorsorge)
}

/// The Vorsorge of one person or of two spouses assessed together, each as (contributions or none,
/// pension employee share, tax-free employer share from wages): the Basisbeiträge of both in full,
/// the sonstige Vorsorge up to the sum of both Höchstbeträge (§ 10 Abs. 4 Satz 3 EStG), the
/// Altersvorsorge up to the doubled Höchstbetrag (§ 10 Abs. 3 Satz 2). A spouse without stated
/// contributions counts with the lower Höchstbetrag (the estimate errs high).
pub fn vorsorge_household(
    p: &Parameter,
    persons: &[(Option<&VorsorgeInput>, Decimal, Decimal)],
    altersvorsorge: bool,
) -> Result<VorsorgeAbzug, Fehlt> {
    let (mut hb, mut basis, mut sonstige, mut av, mut an, mut ag) = (Z, Z, Z, Z, Z, Z);
    for (v, employee, employer) in persons {
        hb += abzuege::vorsorge_hoechstbetrag(p, v.is_none_or(|v| v.zuschuss))?;
        if let Some(v) = v {
            basis += abzuege::basisbeitraege(p, v.kv, v.krankengeld, v.pv)?;
            sonstige += v.sonstige;
            av += v.altersvorsorge;
        }
        an += employee;
        ag += employer;
    }
    let kp = abzuege::vorsorge(basis, sonstige, hb).0;
    let av = if altersvorsorge {
        abzuege::altersvorsorge(p, an, ag, av, persons.len() == 2)?.2
    } else {
        Z
    };
    Ok(VorsorgeAbzug {
        hoechstbetrag_nr_3_und_3a: hb,
        kranken_und_pflege: kp,
        altersvorsorge: av,
        total: kp + av,
    })
}

/// Bemessung (the tariff tax with the Freibeträge for children, § 51a Abs. 2 Satz 1 EStG, before
/// § 35; for spouses assessed together the doubled Freibeträge and the Splitting-Verfahren) and the
/// Kirchensteuer at the rate of the Land of residence. Teileinkünfte (§ 51a Abs. 2 Satz 2) arise only
/// with holdings, which the estimate asks about instead of computing.
pub fn kirchensteuer(
    p: &Parameter,
    zve: Decimal,
    children: u32,
    land: &str,
    joint: bool,
) -> Result<(Decimal, Decimal), Fehlt> {
    let fb = abzuege::freibetraege_kind(p, 12, joint)? * Decimal::from(children);
    let bemessung = tarif::tarif(p, euro_ab((zve - fb).max(Z)), joint)?;
    Ok((bemessung, crate::veranlagung::kirchensteuer(p, bemessung, Some(land))?))
}

/// The local exception of the rule data (`kirchensteuer_ausnahme`): Baden-Württemberg, römisch-
/// katholisch in the postcode 74206, 9 instead of 8 Prozent. Returns the rate when it applies, and
/// whether to ask, and whether the Kirchensteuer can be estimated. A postcode outside the exception
/// takes the rate of the Land for every denomination, stated or not; a Roman Catholic without the
/// postcode, and a member without the denomination in the postcode of the exception or without a
/// postcode, is asked and gets no Kirchensteuer until then (vw-sch-023).
pub fn kirchensteuer_ausnahme(
    p: &Parameter,
    land: &str,
    roman_catholic: Option<bool>,
    postcode: Option<&str>,
) -> Result<(Option<Decimal>, bool, bool), Fehlt> {
    if land != p.wert("kirchensteuer_ausnahme", "land")?.as_str().unwrap_or_default() {
        return Ok((None, false, true));
    }
    let satz = p.d("kirchensteuer_ausnahme", "satz")?;
    let plz = p.wert("kirchensteuer_ausnahme", "postleitzahlen")?;
    let im_ort = |x: &str| plz.as_array().into_iter().flatten().any(|z| z.as_str() == Some(x));
    Ok(match (roman_catholic, postcode) {
        (Some(false), _) => (None, false, true),
        (_, None) => (None, true, false),
        (Some(true), Some(x)) => (im_ort(x).then_some(satz), false, true),
        (None, Some(x)) if im_ort(x) => (None, true, false),
        (None, Some(_)) => (None, false, true),
    })
}

// --- The estimate ---------------------------------------------------------------------------

/// The estimate, or the open point that withholds it.
pub fn estimate(p: &Parameter, e: &EstimateInput) -> Result<Result<Estimate, Offen>, Fehlt> {
    // Zusammenveranlagung (§ 26b EStG): only with the spouse's statements.
    let spouse = match (e.joint, &e.spouse) {
        (true, None) => return Ok(Err(MARRIED)),
        (true, Some(s)) => Some(s),
        (false, _) => None,
    };
    let joint = spouse.is_some();
    let o = &e.other_income;
    let incomes: Vec<&OtherIncome> = std::iter::once(o).chain(spouse.map(|s| &s.income)).collect();
    if incomes
        .iter()
        .any(|o| o.in_tariff < Z || o.wages.as_ref().is_some_and(|w| w.income < Z))
    {
        return Ok(Err(NEGATIVE_INCOME));
    }
    let freibetrag = p.d("gewerbe", "freibetrag")?;
    let mut notes = vec![NOTE_ESTIMATE, if joint { NOTE_JOINT } else { NOTE_SINGLE }];
    let mut betriebe = vec![];
    for b in &e.betriebe {
        let Some(art) = b.einkunftsart else {
            return Ok(Err(ACTIVITY));
        };
        let jahr = b.gewinn;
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
            profit_year: jahr,
            gewerbesteuer,
        });
    }
    if betriebe.iter().any(|b| b.einkunftsart == Einkunftsart::Gewerbebetrieb) {
        // Upper bound of § 8 Nr. 1 GewStG: each share is at most the full amount, so full
        // Finanzierungsentgelte up to the allowance mean no addition for sure.
        if e.gewerbe.financing_upper_bound > p.d("gewerbe_hinzurechnung", "freibetrag")? {
            return Ok(Err(HINZURECHNUNG));
        }
        if e.gewerbe.holdings {
            return Ok(Err(HOLDINGS));
        }
        notes.push(NOTE_GEWERBEERTRAG);
        if e.gewerbe.real_estate {
            notes.push(NOTE_REAL_ESTATE);
        }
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
    let weitere: Decimal = incomes
        .iter()
        .map(|o| o.wages.as_ref().map_or(Z, |w| w.income) + o.in_tariff)
        .sum();
    let summe = gewerbe + selbst + weitere;
    if incomes.iter().any(|o| o.capital_income.is_some()) {
        notes.push(NOTE_CAPITAL);
    }
    // Vorsorge (§ 10 Abs. 3, 4 EStG): with wages the Höchstbetrag may be reduced, asked first.
    let caps: Vec<Option<bool>> = incomes
        .iter()
        .filter_map(|o| o.wages.as_ref().map(|w| w.pension_cap_reduced))
        .collect();
    let altersvorsorge = caps.iter().all(|c| *c == Some(false));
    if caps.contains(&None) {
        notes.push(NOTE_PENSION_CAP);
    }
    if caps.contains(&Some(true)) {
        notes.push(NOTE_PENSION_REDUCED);
    }
    let stated: Vec<Option<&VorsorgeInput>> = std::iter::once(e.vorsorge.as_ref())
        .chain(spouse.map(|s| s.vorsorge.as_ref()))
        .collect();
    if stated.iter().any(Option::is_none) {
        notes.push(NOTE_VORSORGE);
    }
    let vorsorge = if stated.iter().all(Option::is_none) {
        VorsorgeAbzug::default()
    } else {
        let persons: Vec<_> = stated
            .iter()
            .zip(&incomes)
            .map(|(v, o)| {
                let w = o.wages.as_ref();
                (
                    *v,
                    w.map_or(Z, |w| w.pension_employee),
                    w.map_or(Z, |w| w.pension_employer),
                )
            })
            .collect();
        vorsorge_household(p, &persons, altersvorsorge)?
    };
    let pausch = abzuege::sonderausgaben_pauschbetrag(p, joint)?;
    let sonderausgaben = vorsorge.total + pausch;
    let zve = euro_ab((summe - sonderausgaben).max(Z));
    let tariflich = tarif::tarif(p, zve, joint)?;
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
    let solz = tarif::solz(p, fest, joint)?;
    // Spouses: a Kirchensteuer only when both belong to the same church; one member, different
    // churches or a membership not stated: none, a Rückfrage (besonderes Kirchgeld, Aufteilung).
    let church = match (&e.church, spouse) {
        (c, None) => c.clone(),
        (Church::NotStated, _)
        | (
            Church::NoMember,
            Some(Spouse {
                church_member: None, ..
            }),
        ) => Church::NotStated,
        (
            Church::NoMember,
            Some(Spouse {
                church_member: Some(false),
                ..
            }),
        ) => Church::NoMember,
        (
            c @ Church::Member { .. },
            Some(Spouse {
                church_member: Some(true),
                same_church: true,
                ..
            }),
        ) => c.clone(),
        _ => {
            notes.push(CHURCH_JOINT);
            Church::NoMember
        }
    };
    let (kist_bem, kist, mitglied) = match &church {
        Church::Member {
            land,
            roman_catholic,
            postcode,
        } => {
            notes.push(NOTE_CHURCH);
            let (b, mut k) = kirchensteuer(p, zve, e.children, land, joint)?;
            let (satz, fragen, schaetzen) = kirchensteuer_ausnahme(p, land, *roman_catholic, postcode.as_deref())?;
            if let Some(x) = satz {
                k = crate::cent_ab(b * x);
            }
            if !schaetzen {
                k = Z;
            }
            if fragen {
                notes.push(NOTE_CHURCH_PLACE);
            }
            (b, k, schaetzen)
        }
        Church::NoMember => (Z, Z, false),
        Church::NotStated => {
            notes.push(NOTE_CHURCH_MISSING);
            (Z, Z, false)
        }
    };
    if e.children > 0 {
        notes.push(NOTE_CHILDREN);
    }
    let gewst: Decimal = gew.iter().map(|g| g.1).sum();
    // Kirchensteuer withheld is credited only against an estimated Kirchensteuer.
    let einbehalten: Decimal = incomes
        .iter()
        .filter_map(|o| o.wages.as_ref())
        .map(|w| w.lohnsteuer + w.solidaritaetszuschlag + if mitglied { w.kirchensteuer } else { Z })
        .sum();
    let total = fest + solz + kist + gewst;
    let steps = vec![
        step(
            "summe_der_einkuenfte",
            "Summe der Einkünfte",
            "Total income",
            "§ 2 Abs. 1 bis 3 EStG",
            summe,
        ),
        step(
            "vorsorge",
            "Vorsorgeaufwendungen",
            "Vorsorgeaufwendungen",
            "§ 10 Abs. 1 Nr. 2, 3, 3a, Abs. 3, 4 EStG",
            vorsorge.total,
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
        if joint {
            step(
                "tarifliche_einkommensteuer",
                "Tarifliche Einkommensteuer (Splitting-Verfahren)",
                "Income tax by the tariff (Splitting-Verfahren)",
                "§ 32a Abs. 1 und 5 EStG",
                tariflich,
            )
        } else {
            step(
                "tarifliche_einkommensteuer",
                "Tarifliche Einkommensteuer (Grundtarif)",
                "Income tax by the tariff",
                "§ 32a Abs. 1 EStG",
                tariflich,
            )
        },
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
            "kirchensteuer",
            "Kirchensteuer",
            "Kirchensteuer",
            "§ 51a Abs. 2 EStG; Kirchensteuergesetz des Landes",
            kist,
        ),
        step(
            "gewerbesteuer",
            "Gewerbesteuer",
            "Gewerbesteuer",
            "§ 11 Abs. 1 Satz 3 Nr. 1, Abs. 2, § 16 GewStG",
            gewst,
        ),
        step(
            "steuerabzug",
            "Einbehaltene Lohnsteuer und Zuschläge",
            "Tax withheld from wages",
            "§ 36 Abs. 2 Nr. 2 EStG; § 1 Abs. 2 SolzG; § 51a Abs. 1 EStG",
            einbehalten,
        ),
    ];
    Ok(Ok(Estimate {
        betriebe,
        summe_der_einkuenfte: summe,
        vorsorge,
        sonderausgaben_pauschbetrag: pausch,
        sonderausgaben,
        zu_versteuerndes_einkommen: zve,
        tarifliche_einkommensteuer: tariflich,
        ermaessigung_35: erm,
        festzusetzende_einkommensteuer: fest,
        solidaritaetszuschlag: solz,
        kirchensteuer_bemessung: kist_bem,
        kirchensteuer: kist,
        gewerbesteuer: gewst,
        tax_withheld: einbehalten,
        total,
        steps,
        notes,
    }))
}

// --- Reserve --------------------------------------------------------------------------------

/// A Vorauszahlung of the Bescheid (Einkommensteuer with its Zuschläge, Gewerbesteuer).
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Prepayment {
    pub due: NaiveDate,
    /// einkommensteuer or gewerbesteuer.
    pub tax: String,
    pub amount: Decimal,
    pub paid: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Reserve {
    pub paid: Decimal,
    /// The Vorauszahlungen still due, each on its date: not part of the monthly amount.
    pub due: Vec<Prepayment>,
    /// The estimated Abschlusszahlung to the Finanzamt (Einkommensteuer, Solidaritätszuschlag,
    /// Kirchensteuer; § 36 Abs. 4 EStG); negative: an expected refund.
    pub final_finanzamt: Decimal,
    /// The estimated Abschlusszahlung to the Gemeinde (Gewerbesteuer; § 20 Abs. 2, 3 GewStG).
    pub final_gemeinde: Decimal,
    /// Both together, as a figure only; the reserve never nets one creditor's refund against the other.
    pub final_payment: Decimal,
    /// Months to December including the running one; zero after the year.
    pub months: u32,
    /// The positive final payments spread over `months`, rounded up to the cent; none after the year.
    pub monthly: Option<Decimal>,
    /// After the year, until the Bescheide: the amount to hold ready.
    pub hold: Option<Decimal>,
}

/// Per creditor: the tax minus tax withheld minus the Vorauszahlungen paid and still due; the
/// positive rests are spread over the months to December (product rule, kb "Rücklage je Monat").
/// Without the Vorauszahlungsbescheid: a Rückfrage.
pub fn reserve(
    year: i32,
    today: NaiveDate,
    finanzamt: Decimal,
    gemeinde: Decimal,
    prepayments: Option<&[Prepayment]>,
) -> Result<Reserve, Offen> {
    let vz = prepayments.ok_or(PREPAYMENTS)?;
    let paid: Decimal = vz.iter().filter(|x| x.paid).map(|x| x.amount).sum();
    let due: Vec<Prepayment> = vz.iter().filter(|x| !x.paid).cloned().collect();
    let an = |gem: bool| -> Decimal {
        vz.iter()
            .filter(|x| x.tax.eq_ignore_ascii_case("gewerbesteuer") == gem)
            .map(|x| x.amount)
            .sum()
    };
    let (fa, gm) = (finanzamt - an(false), gemeinde - an(true));
    let positiv = fa.max(Z) + gm.max(Z);
    let laufend = today.year() == year;
    let months = if laufend { 13 - today.month() } else { 0 };
    Ok(Reserve {
        paid,
        due,
        final_finanzamt: fa,
        final_gemeinde: gm,
        final_payment: fa + gm,
        months,
        monthly: laufend.then(|| {
            (positiv / Decimal::from(months))
                .round_dp_with_strategy(2, rust_decimal::RoundingStrategy::ToPositiveInfinity)
        }),
        hold: (today.year() > year).then_some(positiv),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zusammenveranlagung (#32; kb einkommensteuer/steuerschaetzung-und-ruecklage.md, "Ergebnis"):
    /// the sonstige Vorsorge up to the sum of both Höchstbeträge, 2.800 + 1.900 for a spouse without
    /// stated contributions (§ 10 Abs. 4 Satz 3 EStG); 72 Euro Pauschbetrag (§ 10c); the
    /// Splitting-Verfahren, 2 x 6.727 on half of 76.928 (§ 32a Abs. 5); Lohnsteuer of the spouse credited.
    #[test]
    fn spouses_are_assessed_together() {
        let mut e = vec![];
        for f in [
            "einkommensteuer-veranlagung-2026-01-01.toml",
            "einkommensteuer-veranlagung_nachtrag_1-2026-01-01.toml",
        ] {
            let pfad = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../regelwerk")
                .join(f);
            let t: toml::Table = std::fs::read_to_string(pfad).unwrap().parse().unwrap();
            e.extend(serde_json::to_value(&t["eintrag"]).unwrap().as_array().unwrap().clone());
        }
        let p = Parameter::aus_inhalt(2026, &serde_json::Value::Array(e));
        let r = estimate(
            &p,
            &EstimateInput {
                year: 2026,
                betriebe: vec![Betrieb {
                    einkunftsart: Some(Einkunftsart::SelbstaendigeArbeit),
                    gewinn: Decimal::from(60000),
                    ..Default::default()
                }],
                vorsorge: Some(VorsorgeInput {
                    sonstige: Decimal::from(3000),
                    ..Default::default()
                }),
                church: Church::NoMember,
                joint: true,
                spouse: Some(Spouse {
                    income: OtherIncome {
                        wages: Some(Wages {
                            income: Decimal::from(20000),
                            lohnsteuer: Decimal::from(1000),
                            pension_cap_reduced: Some(false),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    church_member: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (
                r.summe_der_einkuenfte,
                r.vorsorge.hoechstbetrag_nr_3_und_3a,
                r.vorsorge.total,
                r.sonderausgaben_pauschbetrag,
                r.zu_versteuerndes_einkommen,
                r.tarifliche_einkommensteuer,
                r.solidaritaetszuschlag,
                r.tax_withheld,
            ),
            (
                Decimal::from(80000),
                Decimal::from(4700),
                Decimal::from(3000),
                Decimal::from(72),
                Decimal::from(76928),
                Decimal::from(13454),
                Z,
                Decimal::from(1000),
            )
        );
        let codes: Vec<&str> = r.notes.iter().map(|n| n.code).collect();
        assert!(
            codes.contains(&NOTE_JOINT.code) && codes.contains(&NOTE_VORSORGE.code),
            "{codes:?}"
        );
    }
}
