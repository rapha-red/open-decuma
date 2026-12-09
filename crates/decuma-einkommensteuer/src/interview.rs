//! The interview map of the Einkommensteuererklärung (issue #65, D-423 (2)): a person's situation, in
//! fifteen Merkmale, decides which Merkmal is asked next and which sections, questions, Anlagen,
//! documents and Werbungskosten items apply. Deterministic: a lookup in the tables of kb
//! `einkommensteuer/interview-merkmale-und-fragen.md` (Merkmale 1 to 15) and
//! `einkommensteuer/werbungskosten-nach-berufsgruppe.md` (Grundkatalog and the eleven job groups);
//! nothing is computed beyond the Merkmal rules the kb states. Labels are the wording of the kb and
//! the forms (German). Cases: `tests/cases/katalog/einkommensteuer/interview.toml`.
//!
//! A field of the situation left out (null) is not settled yet; an empty list is "no".

use chrono::{Months, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{Fehlt, Offen, OffenArt, Parameter, offen};

pub const KB_MAP: &str = "einkommensteuer/interview-merkmale-und-fragen.md";
pub const KB_WK: &str = "einkommensteuer/werbungskosten-nach-berufsgruppe.md";

// --- The situation --------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstSituation")]
pub struct Situation {
    /// Merkmal 1: Haushalt und Familienstand.
    #[serde(default)]
    pub household: Option<Household>,
    /// Merkmale 2 to 6 per Person (Person A first, Person B second).
    #[serde(default)]
    pub persons: Vec<PersonSituation>,
    /// Merkmal 7: the children; empty: none.
    #[serde(default)]
    pub children: Option<Vec<Child>>,
    /// Merkmal 8: Unterhalt paid to other persons; empty: none.
    #[serde(default)]
    pub supported_persons: Option<Vec<SupportedPerson>>,
    /// Merkmal 9: Gesundheit, Behinderung, Pflege; empty: none.
    #[serde(default)]
    pub health: Option<Vec<Health>>,
    /// Merkmal 10: Wohnen und Umzug; empty: none.
    #[serde(default)]
    pub housing: Option<Vec<Housing>>,
    /// Merkmal 11: Kapitalvermögen und private Veräußerungen; empty: none.
    #[serde(default)]
    pub capital: Option<Vec<Capital>>,
    /// Merkmal 12: Vermietung; empty: none.
    #[serde(default)]
    pub letting: Option<Vec<Letting>>,
    /// Merkmal 13: Vorsorge, Versicherungen, Kirche, Spenden; empty: none.
    #[serde(default)]
    pub provision: Option<Vec<Provision>>,
    /// Merkmal 14: Auslandsbezug; empty: none.
    #[serde(default)]
    pub abroad: Option<Vec<Abroad>>,
    /// Merkmal 15: events in the year; each opens the Merkmale it touches.
    #[serde(default)]
    pub events: Option<Vec<Event>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstMaritalStatus")]
pub enum MaritalStatus {
    Single,
    /// Verheiratet oder verpartnert.
    Married,
    /// Dauernd getrennt.
    Separated,
    Divorced,
    Widowed,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstHousehold")]
pub struct Household {
    pub status: MaritalStatus,
    /// Married: living apart only for a while, e.g. for work elsewhere (no dauernde Trennung).
    #[serde(default)]
    pub apart_for_work: bool,
    /// Married: the Veranlagungsart was chosen; false: Zusammenveranlagung by default.
    #[serde(default)]
    pub assessment_chosen: bool,
    /// Widowed: the return is also made for the deceased person.
    #[serde(default)]
    pub return_for_deceased: bool,
    /// Separated or divorced: Unterhalt to or from the former spouse.
    #[serde(default)]
    pub maintenance: Option<MaintenanceRole>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstMaintenanceRole")]
pub enum MaintenanceRole {
    Paid,
    Received,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstPersonSituation")]
pub struct PersonSituation {
    /// Merkmal 2 (and 4 per Dienstverhältnis): the sources of income; empty: none.
    #[serde(default)]
    pub income: Option<Vec<Income>>,
    /// Merkmal 3: own education or studies in the year; empty: none.
    #[serde(default)]
    pub education: Option<Vec<Education>>,
    /// Merkmal 5: Homeoffice and Arbeitszimmer.
    #[serde(default)]
    pub home_office: Option<HomeOffice>,
    /// Merkmal 6: doppelte Haushaltsführung.
    #[serde(default)]
    pub second_household: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstIncomeKind")]
pub enum IncomeKind {
    /// Arbeitnehmer, one entry per Dienstverhältnis.
    Employee,
    /// Beamter, Richter, Soldat.
    Beamter,
    /// Versorgungsbezüge with a Lohnsteuerbescheinigung.
    Pensioner,
    /// Rente.
    Retiree,
    Minijob,
    /// Lohnersatz: Arbeitslosengeld, Krankengeld, Elterngeld, Kurzarbeitergeld.
    WageReplacement,
    /// Nebenberuflich Übungsleiter, Ausbilder, Betreuer, Künstler, Pflege or Ehrenamt.
    SideActivity,
    /// Selbständig oder gewerblich.
    SelfEmployed,
    /// Gelegentliche Leistungen (Vermittlung, Vermietung beweglicher Sachen).
    Occasional,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstWorkplace")]
pub enum Workplace {
    /// Erste Tätigkeitsstätte.
    FirstPlace,
    /// Sammelpunkt (Busdepot, Betrieb as meeting point) without erste Tätigkeitsstätte.
    CollectionPoint,
    /// Weiträumiges Tätigkeitsgebiet (Zustellung, Forst).
    WideArea,
    /// No erste Tätigkeitsstätte: changing sites or work on a vehicle.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstJobGroup")]
pub enum JobGroup {
    /// 1. Büro, Verwaltung und IT.
    Office,
    /// 2. Außendienst und Vertrieb.
    FieldSales,
    /// 3. Bau, Montage, Handwerk und Kundendienst on changing sites.
    ConstructionSite,
    /// 4. Fahrpersonal: Lkw, Bus, Seeleute.
    Driver,
    /// 5. Flugpersonal.
    Aircrew,
    /// 6. Pflege, Rettungsdienst und Gesundheit.
    Care,
    /// 7. Lehrkräfte und Hochschule.
    Teacher,
    /// 8. Polizei, Feuerwehr, Bundeswehr, Justiz und Verwaltung.
    PublicService,
    /// 9. Zustellung, Forst und andere weiträumige Gebiete.
    DeliveryForestry,
    /// 10. Musik, Kunst und Medien.
    ArtsMedia,
    /// 11. Betriebe mit Dienst- oder Schutzkleidung.
    WorkClothing,
}

impl JobGroup {
    fn nr(self) -> u8 {
        self as u8 + 1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstWageReplacementKind")]
pub enum WageReplacementKind {
    Unemployment,
    SickPay,
    ParentalAllowance,
    ShortTimeWork,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstCareSetting")]
pub enum CareSetting {
    Stationary,
    Ambulant,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstIncome")]
pub struct Income {
    pub kind: IncomeKind,
    /// Employee, Beamter: Merkmal 4, the kind of workplace of this Dienstverhältnis.
    #[serde(default)]
    pub workplace: Option<Workplace>,
    /// Employee, Beamter: the job group whose Werbungskosten are asked.
    #[serde(default)]
    pub job_group: Option<JobGroup>,
    /// Employee, Beamter: the employer assigned a place of work (dienst- oder arbeitsrechtliche
    /// Zuordnung).
    #[serde(default)]
    pub assigned_place: Option<bool>,
    /// The person drives regularly to the Betrieb or a depot and starts from there.
    #[serde(default)]
    pub meets_at_depot: Option<bool>,
    /// By the employer's instruction that place is to be visited permanently, typically every
    /// working day (not only on driving days).
    #[serde(default)]
    pub daily_by_instruction: Option<bool>,
    /// Several-day assignments far away were planned from the start.
    #[serde(default)]
    pub multi_day_planned: Option<bool>,
    /// First place plus business trips.
    #[serde(default)]
    pub business_trips: Option<bool>,
    /// Trips or rotations abroad.
    #[serde(default)]
    pub trips_abroad: Option<bool>,
    /// Teacher: Klassenfahrten with own costs.
    #[serde(default)]
    pub class_trips: Option<bool>,
    /// Care: stationary or ambulant employer.
    #[serde(default)]
    pub care_setting: Option<CareSetting>,
    /// Ambulant care: the same persons are cared for every working day until further notice.
    #[serde(default)]
    pub same_patients_daily: Option<bool>,
    /// Employee: the Lohnsteuerbescheinigung is transmitted electronically.
    #[serde(default)]
    pub lohnsteuerbescheinigung_transmitted: Option<bool>,
    /// Employee: entries in Zeilen 10, 18, 19 or 21 to 26 of Anlage N.
    #[serde(default)]
    pub special_lines: Option<bool>,
    /// Employee: the Werbungskosten the person expects (to compare with the Pauschbetrag).
    #[serde(default)]
    pub werbungskosten: Option<Decimal>,
    /// Beamter: Beihilfe or another claim to reimbursement of medical costs.
    #[serde(default)]
    pub beihilfe: Option<bool>,
    /// Minijob: the employer taxed it at a flat rate.
    #[serde(default)]
    pub flat_taxed: Option<bool>,
    /// Wage replacement: its kind.
    #[serde(default)]
    pub benefit: Option<WageReplacementKind>,
    /// Wage replacement: it stands on the Lohnsteuerbescheinigung (Kurzarbeitergeld).
    #[serde(default)]
    pub on_lohnsteuerbescheinigung: Option<bool>,
    /// Wage replacement: the amount of the year.
    #[serde(default)]
    pub amount: Option<Decimal>,
    /// Side activity: paid as an employee.
    #[serde(default)]
    pub as_employee: Option<bool>,
}

impl Income {
    pub fn new(kind: IncomeKind) -> Self {
        Self {
            kind,
            workplace: None,
            job_group: None,
            assigned_place: None,
            meets_at_depot: None,
            daily_by_instruction: None,
            multi_day_planned: None,
            business_trips: None,
            trips_abroad: None,
            class_trips: None,
            care_setting: None,
            same_patients_daily: None,
            lohnsteuerbescheinigung_transmitted: None,
            special_lines: None,
            werbungskosten: None,
            beihilfe: None,
            flat_taxed: None,
            benefit: None,
            on_lohnsteuerbescheinigung: None,
            amount: None,
            as_employee: None,
        }
    }
    /// A Dienstverhältnis whose workplace decides the Werbungskosten (Merkmal 4).
    fn job(&self) -> bool {
        matches!(self.kind, IncomeKind::Employee | IncomeKind::Beamter)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstEducation")]
pub struct Education {
    /// The education takes place in a Dienstverhältnis (Azubi, Beamtenanwärter, Referendar).
    #[serde(default)]
    pub in_employment: bool,
    /// Full-time studies outside a Dienstverhältnis.
    #[serde(default)]
    pub full_time_study: bool,
    /// An earlier education, if any.
    #[serde(default)]
    pub earlier: Option<EarlierEducation>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstEarlierEducation")]
pub struct EarlierEducation {
    /// Months of the earlier education.
    #[serde(default)]
    pub months: Option<u32>,
    #[serde(default)]
    pub full_time: Option<bool>,
    #[serde(default)]
    pub final_exam: Option<bool>,
    /// Completed: a Berufsausbildung or Studium (with the other facts unknown, this alone counts).
    #[serde(default)]
    pub completed: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstHomeOfficeKind")]
pub enum HomeOfficeKind {
    /// No work at home.
    No,
    /// Days mostly at home without visiting the first place (Tagespauschale).
    Days,
    /// No other workplace permanently available (Tagespauschale also on days at the first place).
    NoOtherWorkplace,
    /// The Arbeitszimmer is the centre of the whole professional activity.
    Center,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstHomeOffice")]
pub struct HomeOffice {
    pub kind: HomeOfficeKind,
    #[serde(default)]
    pub days_home: Option<u32>,
    #[serde(default)]
    pub days_first_place: Option<u32>,
    #[serde(default)]
    pub working_days: Option<u32>,
    /// Desk, computer and other Arbeitsmittel used at home.
    #[serde(default)]
    pub equipment: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstChild")]
pub struct Child {
    /// Age at the end of the year.
    #[serde(default)]
    pub age: Option<u32>,
    #[serde(default)]
    pub disability: bool,
    /// Childcare costs (under 14).
    #[serde(default)]
    pub childcare: bool,
    /// Away from home for education (of age).
    #[serde(default)]
    pub away_for_education: bool,
    #[serde(default)]
    pub private_school: bool,
    /// The parents pay the child's health and care insurance.
    #[serde(default)]
    pub insurance_paid: bool,
    /// The child is registered with or lives with the other parent.
    #[serde(default)]
    pub with_other_parent: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstSupportedPerson")]
pub struct SupportedPerson {
    /// The person lives abroad.
    #[serde(default)]
    pub abroad: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstHealthKind")]
pub enum HealthKind {
    Disability,
    /// Hinterbliebenenbezüge.
    Survivor,
    /// Care of a relative without pay.
    CareOfRelative,
    /// Krankheits-, Kur-, Pflegeheim-, Bestattungskosten.
    Costs,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstHealth")]
pub struct Health {
    pub kind: HealthKind,
    /// Disability: the highest Grad der Behinderung of the year.
    #[serde(default)]
    pub degree: Option<u32>,
    /// Disability: Merkzeichen (G, aG, Bl, TBl, H).
    #[serde(default)]
    pub marks: Vec<String>,
    /// Disability: Pflegegrad 4 or 5.
    #[serde(default)]
    pub pflegegrad_4_5: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstHousing")]
pub enum Housing {
    Tenant,
    Owner,
    EnergyRenovation,
    /// A move for work (first job, change of employer, required by the employer).
    MoveForWork,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstCapitalKind")]
pub enum CapitalKind {
    /// Income in Germany with Abgeltungsteuer withheld.
    DomesticWithheld,
    /// Income without German tax deduction (broker abroad, private loans).
    WithoutDeduction,
    /// A holding of at least 1 percent with professional influence, or of 25 percent.
    Holding,
    Sale,
    /// Staking, lending, airdrops of Kryptowerte.
    CryptoYield,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstSaleAsset")]
pub enum SaleAsset {
    Land,
    Crypto,
    Other,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstCapital")]
pub struct Capital {
    pub kind: CapitalKind,
    #[serde(default)]
    pub asset: Option<SaleAsset>,
    #[serde(default)]
    pub acquired: Option<NaiveDate>,
    #[serde(default)]
    pub sold: Option<NaiveDate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstLetting")]
pub enum Letting {
    /// A let property (one entry per Objekt).
    Property,
    HolidayFlat,
    Subletting,
    /// An Arbeitszimmer let to the employer.
    OfficeToEmployer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstProvision")]
pub enum Provision {
    /// Privately insured, self-employed or Beamter.
    PrivateInsurance,
    Riester,
    Basisrente,
    ChurchMember,
    Donations,
    /// Vermögenswirksame Leistungen.
    Vl,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstAbroad")]
pub struct Abroad {
    pub kind: AbroadKind,
    /// The state (wages abroad).
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstAbroadKind")]
pub enum AbroadKind {
    WagesAbroad,
    /// Grenzgänger to France, Austria or Switzerland.
    CrossBorderCommuter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstEvent")]
pub enum Event {
    Marriage,
    Separation,
    Divorce,
    DeathOfPartner,
    Birth,
    /// A child turns 18 or 25 or ends its education.
    ChildMilestone,
    /// A new job or a change of employer one after the other.
    JobChange,
    /// A change of employer with a move.
    JobChangeWithMove,
    /// A second Dienstverhältnis at the same time.
    SecondJobConcurrent,
    /// Unemployment, parental leave, sick pay.
    WageReplacement,
    /// Start of a Rente or Pension.
    RetirementStart,
    Move,
    /// Buying a house, an inheritance, a sale.
    PropertyChange,
    /// A disability or Pflegegrad established.
    DisabilityEstablished,
}

// --- The plan -------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstItemKind")]
pub enum ItemKind {
    Form,
    Question,
    Document,
    Werbungskosten,
}

/// One entry of the tables: a form with lines, a question, a document or a Werbungskosten item.
#[derive(Clone, Copy, Debug)]
pub struct Def {
    pub code: &'static str,
    pub kind: ItemKind,
    pub label: &'static str,
    /// Merkmal 1 to 15 of the map, or 100 + job group (100: Grundkatalog) of the Werbungskosten.
    pub merkmal: u8,
}

const fn f(code: &'static str, label: &'static str, merkmal: u8) -> Def {
    Def {
        code,
        kind: ItemKind::Form,
        label,
        merkmal,
    }
}
const fn q(code: &'static str, label: &'static str, merkmal: u8) -> Def {
    Def {
        code,
        kind: ItemKind::Question,
        label,
        merkmal,
    }
}
const fn d(code: &'static str, label: &'static str, merkmal: u8) -> Def {
    Def {
        code,
        kind: ItemKind::Document,
        label,
        merkmal,
    }
}
const fn w(code: &'static str, label: &'static str, merkmal: u8) -> Def {
    Def {
        code,
        kind: ItemKind::Werbungskosten,
        label,
        merkmal,
    }
}

/// Every item the map knows, from the tables of the two kb documents.
#[rustfmt::skip]
pub const ITEMS: &[Def] = &[
    // 1. Haushalt und Familienstand
    f("hv", "Hauptvordruck", 1),
    q("marital_status", "Familienstand", 1),
    f("hv_z18_19", "Hauptvordruck Zeilen 18, 19", 1),
    f("hv_z18", "Hauptvordruck Zeile 18", 1),
    f("sa_z29_36", "Anlage Sonderausgaben Zeilen 29 bis 36", 1),
    q("marriage_date", "Datum der Eheschließung", 1),
    q("assessment_kind", "Zusammen- oder Einzelveranlagung", 1),
    q("separation_date", "Tag der Trennung", 1),
    q("maintenance", "Unterhalt gezahlt oder erhalten", 1),
    q("maintenance_consent", "Zustimmung zum Sonderausgabenabzug (Anlage U)", 1),
    q("children_live_with", "bei wem leben die Kinder", 1),
    q("death_date", "Sterbedatum", 1),
    d("anlage_u", "Anlage U", 1),
    d("transfers", "Überweisungen", 1),
    d("heirs", "Aufstellung der Erben oder Erbschein", 1),
    // 2. Einkunftsquellen und Beschäftigungsart
    f("n", "Anlage N", 2),
    q("income", "Einkunftsquellen und Beschäftigungsart", 2),
    f("n_z4_17", "Anlage N Zeilen 4 bis 17", 2),
    f("n_z19", "Anlage N Zeile 19", 2),
    f("n_z20", "Anlage N Zeile 20", 2),
    f("vorsorgeaufwand", "Anlage Vorsorgeaufwand", 2),
    f("r", "Anlage R", 2),
    f("r_av", "Anlage R-AV/bAV", 2),
    f("hv_z35", "Hauptvordruck Zeile 35", 2),
    f("s_so", "Anlage S/SO", 2),
    f("s_or_g", "Anlage S oder G", 2),
    f("euer", "Anlage EÜR", 2),
    f("so", "Anlage SO", 2),
    q("jobs_count", "Zahl der Dienstverhältnisse, nebeneinander oder nacheinander", 2),
    q("workplace_per_job", "Arbeitsort je Dienstverhältnis", 2),
    q("beihilfe", "Beihilfeanspruch", 2),
    q("private_insurance", "private Kranken- und Pflegeversicherung", 2),
    q("pension_start", "Beginn der Versorgung", 2),
    q("rente_start", "Rentenbeginn", 2),
    q("rente_kind", "Art der Rente", 2),
    q("minijob_flat", "ob der Arbeitgeber pauschal (2 Prozent) versteuert hat", 2),
    q("benefit", "Art, Zeitraum und Betrag der Leistung", 2),
    q("applications", "Bewerbungen", 2),
    q("side_activity", "Auftraggeber, Einnahmen, Ausgaben", 2),
    q("occasional", "Einnahmen und Kosten", 2),
    d("lohnsteuerbescheinigung", "Lohnsteuerbescheinigung je Arbeitgeber", 2),
    d("insurance_certificate", "Beitragsbescheinigung der Versicherung", 2),
    d("rentenanpassung", "Rentenanpassungsmitteilung", 2),
    d("payslip", "Abrechnung", 2),
    d("notice_unemployment", "Bescheid der Agentur für Arbeit", 2),
    d("notice_sick_pay", "Bescheid der Krankenkasse", 2),
    d("notice_parental", "Bescheid der Elterngeldstelle", 2),
    d("club_certificate", "Bescheinigung des Vereins", 2),
    // 3. Ausbildung und Studium
    f("sa_z13_14", "Anlage Sonderausgaben Zeilen 13, 14", 3),
    q("education", "Ausbildung oder Studium im Jahr", 3),
    f("n_z60", "Anlage N Zeile 60", 3),
    q("earlier_education", "Abschluss einer früheren Ausbildung (welche, wie lange, mit Prüfung)", 3),
    q("education_employment", "Dienstverhältnis während der Ausbildung", 3),
    q("study_kind", "Studienart (Vollzeit)", 3),
    q("education_costs", "Kosten (Gebühren, Fachliteratur, Fahrten, Miete am Studienort)", 3),
    q("education_refunds", "Erstattungen (BAföG-Zuschuss, Aufstiegs-BAföG, SGB III)", 3),
    // 4. Arbeitsort je Dienstverhältnis
    f("n_z27_50", "Anlage N Zeilen 27 bis 50", 4),
    f("n_z65_77", "Anlage N Zeilen 65 bis 77", 4),
    f("n_z66", "Anlage N Zeile 66", 4),
    q("workplace", "Arbeitsort: erste Tätigkeitsstätte, Sammelpunkt, weiträumiges Tätigkeitsgebiet oder wechselnde Einsatzstellen", 4),
    q("address", "Adresse", 4),
    q("distance", "Entfernung in vollen Kilometern", 4),
    q("days_there", "Tage dort", 4),
    q("transport", "Verkehrsmittel", 4),
    q("ticket_costs", "Ticketkosten", 4),
    q("car_pool", "Fahrgemeinschaft", 4),
    q("company_car", "Firmenwagen", 4),
    q("instruction", "Weisung des Arbeitgebers zum Treffpunkt", 4),
    q("place", "Ort", 4),
    q("days_both_ways", "Tage mit Hin- und Rückweg", 4),
    q("days_one_way", "Tage mit nur einem Weg", 4),
    q("multi_day_planned", "ob mehrtägige Einsätze von Anfang an vorgesehen waren", 4),
    q("access", "Zugang", 4),
    q("km_in_area", "gefahrene Kilometer im Gebiet", 4),
    q("absence_days", "Abwesenheitstage nach Dauer", 4),
    q("overnight_stays", "Übernachtungen", 4),
    q("meals_provided", "gestellte Mahlzeiten", 4),
    q("tax_free_refunds", "steuerfreie Erstattungen", 4),
    q("trip_days", "Reisetage", 4),
    q("trip_destinations", "Ziele", 4),
    q("trip_duration", "Dauer", 4),
    q("distance_before_after_move", "Entfernung vor und nach dem Umzug", 4),
    d("tickets", "Ticketbelege", 4),
    d("trip_log", "Fahrtenaufstellung", 4),
    d("travel_statement", "Reisekostenabrechnung des Arbeitgebers", 4),
    // 5. Homeoffice und Arbeitszimmer
    f("n_z54_56", "Anlage N Zeilen 54 bis 56", 5),
    f("n_z57", "Anlage N Zeile 57", 5),
    f("n_z58", "Anlage N Zeile 58", 5),
    f("n_z59", "Anlage N Zeile 59", 5),
    q("home_office", "Homeoffice oder Arbeitszimmer", 5),
    q("home_days", "Zahl der Tage (zusammen mit Tagen im Betrieb höchstens die Arbeitstage)", 5),
    q("other_workplace", "ob ein anderer Arbeitsplatz zur Verfügung steht", 5),
    q("study_room", "Monate, Fläche, Kosten der Wohnung", 5),
    q("equipment", "Kaufdatum, Preis, beruflicher Anteil", 5),
    d("employer_certificate", "Bescheinigung des Arbeitgebers als Indiz", 5),
    // 6. Doppelte Haushaltsführung
    f("n_dhf", "Anlage N-Doppelte Haushaltsführung", 6),
    q("second_household", "doppelte Haushaltsführung", 6),
    q("main_home", "Hauptwohnung und Kostenbeteiligung (Eigentum oder Miete)", 6),
    q("second_home", "Zweitwohnung (Miete, Nebenkosten, Einrichtung)", 6),
    q("home_trips", "Zahl der Heimfahrten", 6),
    q("home_distance", "Entfernung", 6),
    q("dhf_start", "Beginn", 6),
    q("dhf_refunds", "Erstattungen", 6),
    // 7. Kinder
    f("kind_z4_15", "Anlage Kind Zeilen 4 bis 15", 7),
    f("kind_z16_25", "Anlage Kind Zeilen 16 bis 25", 7),
    f("kind_z21", "Anlage Kind Zeile 21", 7),
    f("kind_z27_38", "Anlage Kind Zeilen 27 bis 38", 7),
    f("kind_z39_44", "Anlage Kind Zeilen 39 bis 44", 7),
    f("kind_z45_51", "Anlage Kind Zeilen 45 bis 51", 7),
    f("kind_z52_55", "Anlage Kind Zeilen 52 bis 55", 7),
    f("kind_z56_58", "Anlage Kind Zeilen 56 bis 58", 7),
    f("kind_z59_65", "Anlage Kind Zeilen 59 bis 65", 7),
    f("kind_z67_73", "Anlage Kind Zeilen 67 bis 73", 7),
    q("children", "Kinder", 7),
    q("child_id", "Identifikationsnummer des Kindes", 7),
    q("child_birth", "Geburtsdatum", 7),
    q("child_relation", "Kindschaftsverhältnis", 7),
    q("child_residence", "Wohnort", 7),
    q("child_benefit_claim", "Kindergeldanspruch", 7),
    q("family_office", "Familienkasse", 7),
    q("child_education", "Ausbildung oder Studium, Übergangszeit, Freiwilligendienst, arbeitsuchend (bis 21)", 7),
    q("child_work", "Erwerbstätigkeit und Wochenstunden nach der Erstausbildung", 7),
    q("degree", "Grad", 7),
    q("marks", "Merkzeichen", 7),
    q("before_25", "Eintritt vor 25", 7),
    q("care_kind", "Art der Betreuung", 7),
    q("care_costs", "Kosten der Betreuung", 7),
    q("care_refunds", "Erstattungen", 7),
    q("child_away", "Wohnort des Kindes", 7),
    q("school", "Schule, Entgelt ohne Beherbergung, Betreuung, Verpflegung", 7),
    q("policy_holder", "wer Versicherungsnehmer ist", 7),
    q("other_adult", "Haushaltsgemeinschaft mit anderer volljähriger Person", 7),
    q("months", "Monate", 7),
    q("child_maintenance", "Unterhalt gezahlt", 7),
    q("child_registration", "Meldung des Kindes", 7),
    d("child_benefit_notice", "Kindergeldbescheid", 7),
    d("study_certificate", "Studien- oder Ausbildungsbescheinigung", 7),
    d("disability_notice", "Feststellungsbescheid über die Behinderung (bei erstmaliger Beantragung oder Änderung)", 7),
    d("invoice", "Rechnung", 7),
    d("transfer", "Überweisung", 7),
    d("school_certificate", "Bescheinigung der Schule", 7),
    d("contribution_certificate", "Beitragsbescheinigung", 7),
    d("registration_data", "Meldedaten", 7),
    // 8. Unterhalt an andere Personen
    f("unterhalt", "Anlage Unterhalt", 8),
    q("supported", "Unterhalt an andere Personen", 8),
    q("supported_person", "Person", 8),
    q("relationship", "Verwandtschaft", 8),
    q("supported_household", "Haushalt", 8),
    q("own_income", "eigene Einkünfte und Vermögen", 8),
    q("payments", "Zahlungen mit Datum", 8),
    // 9. Gesundheit, Behinderung, Pflege
    f("agb_z4_9", "Anlage Außergewöhnliche Belastungen Zeilen 4 bis 9", 9),
    f("agb_z10", "Anlage Außergewöhnliche Belastungen Zeile 10", 9),
    f("agb_z11_20", "Anlage Außergewöhnliche Belastungen Zeilen 11 bis 20", 9),
    f("agb_z21_22", "Anlage Außergewöhnliche Belastungen Zeilen 21, 22", 9),
    f("agb_z23_41", "Anlage Außergewöhnliche Belastungen Zeilen 23 bis 41", 9),
    q("health", "Behinderung, Pflege oder Krankheitskosten", 9),
    d("care_notice", "Pflegegradbescheid", 9),
    d("cared_id", "Identifikationsnummer der gepflegten Person", 9),
    d("prescriptions", "Verordnungen", 9),
    d("invoices", "Rechnungen", 9),
    d("insurer_refunds", "Erstattungen der Kasse", 9),
    // 10. Wohnen und Umzug
    f("haushaltsnahe", "Anlage Haushaltsnahe Aufwendungen", 10),
    f("energetisch", "Anlage Energetische Maßnahmen", 10),
    f("n_z61_64", "Anlage N Zeilen 61 bis 64", 10),
    q("housing", "Mieter oder Eigentümer, Umzug", 10),
    q("service_charges", "Nebenkostenabrechnung", 10),
    q("craftsmen", "Handwerkerrechnungen mit Arbeitskosten", 10),
    q("household_help", "Haushaltshilfe", 10),
    q("care_service", "Pflegedienst", 10),
    q("measure", "Maßnahme", 10),
    q("move_reason", "Anlass", 10),
    q("move_date", "Datum", 10),
    q("move_costs", "Kosten", 10),
    q("move_persons", "Personen im Haushalt", 10),
    d("contractor_certificate", "Bescheinigung des Fachunternehmens", 10),
    // 11. Kapitalvermögen und private Veräußerungen
    f("kap_z18_26a", "Anlage KAP Zeilen 18 bis 26a", 11),
    f("kap_inv", "Anlage KAP-INV", 11),
    f("aus", "Anlage AUS", 11),
    f("kap_z31_32f", "Anlage KAP Zeilen 31 bis 32f", 11),
    f("so_z14_21", "Anlage SO Zeilen 14 bis 21", 11),
    q("capital", "Kapitalerträge oder Verkäufe", 11),
    q("lower_rate", "Günstigerprüfung (niedriger Steuersatz)", 11),
    q("exemption_orders", "Freistellungsaufträge", 11),
    q("church_tax_withheld", "Kirchensteuer einbehalten", 11),
    q("depots_abroad", "Depots im Ausland", 11),
    q("withholding_abroad", "Quellensteuer", 11),
    q("sale_dates", "Kauf- und Verkaufsdatum und -preis", 11),
    // 12. Vermietung
    f("v", "Anlage V", 12),
    f("v_fewo", "Anlage V-FeWo", 12),
    q("letting", "Vermietung", 12),
    // 13. Vorsorge, Versicherungen, Kirche, Spenden
    f("av", "Anlage AV", 13),
    f("sa", "Anlage Sonderausgaben", 13),
    f("sa_z5_12", "Anlage Sonderausgaben Zeilen 5 bis 12", 13),
    f("hv_z34", "Hauptvordruck Zeile 34", 13),
    q("provision", "Vorsorge, Kirche, Spenden", 13),
    q("religion_change", "Änderung der Religionszugehörigkeit im Jahr", 13),
    d("provider_certificate", "Bescheinigung des Anbieters", 13),
    // 14. Auslandsbezug
    f("n_z21_24", "Anlage N Zeilen 21 bis 24", 14),
    f("n_aus", "Anlage N-AUS", 14),
    f("n_z26", "Anlage N Zeile 26", 14),
    q("abroad", "Arbeitslohn aus dem Ausland oder Grenzgänger", 14),
    // Werbungskosten: Grundkatalog (100)
    w("commute", "Fahrten zur ersten Tätigkeitsstätte (Entfernungspauschale)", 100),
    w("union", "Gewerkschafts- und Berufsverbandsbeiträge", 100),
    w("training", "Fortbildung", 100),
    w("literature", "Fachliteratur", 100),
    w("work_equipment", "Arbeitsmittel", 100),
    w("telecom", "Telekommunikation", 100),
    w("account_fees", "Kontoführung", 100),
    w("application_costs", "Bewerbung", 100),
    w("move", "Umzug aus beruflichem Anlass", 100),
    w("accident", "Unfall auf dem Arbeitsweg", 100),
    w("home_office_day_rate", "Homeoffice (Tagespauschale)", 100),
    w("travel_km", "Fahrtkosten der Auswärtstätigkeit je gefahrenem Kilometer", 102),
    w("per_diem", "Verpflegungspauschalen", 102),
    w("lodging", "Übernachtung", 102),
    w("travel_extras", "Reisenebenkosten (Parken, Gepäck, Telefon)", 102),
    // 1. Büro, Verwaltung und IT
    w("computer", "Computerhardware und Software (Nutzungsdauer ein Jahr)", 101),
    w("desk", "Schreibtisch und andere Arbeitsmittel neben der Tagespauschale", 101),
    w("internet_phone", "Internet und Telefon anteilig", 101),
    w("courses", "Fachbücher, Kurse und Zertifikate", 101),
    q("g1_office_days", "Bürotage", 101),
    q("g1_home_days", "Homeoffice-Tage", 101),
    q("g1_devices", "Geräte mit Kaufdatum, Preis und privatem Anteil", 101),
    q("g1_internet", "Internet- und Telefonkosten", 101),
    q("g1_courses", "Kurse", 101),
    // 2. Außendienst und Vertrieb
    w("hospitality", "Bewirtung von Kunden", 102),
    w("gifts", "Werbegeschenke an Kunden", 102),
    q("g2_assignment", "Zuordnung zu einem Betrieb", 102),
    q("g2_trip_days", "Reisetage mit Abwesenheitsdauer", 102),
    q("g2_km", "gefahrene Kilometer im Privatwagen", 102),
    q("g2_overnight", "Übernachtungen", 102),
    q("g2_refunds", "Erstattungen", 102),
    q("g2_hospitality", "Bewirtungsbelege", 102),
    q("g2_pay", "Vergütungsform", 102),
    // 3. Bau, Montage, Handwerk und Kundendienst
    w("tools", "Werkzeug", 103),
    w("protective_clothing", "Arbeitsschutzkleidung und ihre Reinigung", 103),
    w("per_diem_site", "Verpflegungspauschalen für drei Monate je Baustelle", 103),
    w("lodging_assembly", "Übernachtung bei Montage", 103),
    q("g3_instruction", "Weisung des Arbeitgebers zum Treffpunkt", 103),
    q("g3_multi_day", "ob mehrtägige Fernbaustellen von Anfang an vorgesehen waren", 103),
    q("g3_both_ways", "Tage mit Hin- und Rückweg", 103),
    q("g3_one_way", "Tage mit nur einem Weg", 103),
    q("g3_sites", "Baustellen mit Zeitraum", 103),
    q("g3_absence", "Abwesenheit je Tag", 103),
    q("g3_overnight", "Übernachtungen", 103),
    q("g3_tools", "Werkzeug und Schutzkleidung mit Preis", 103),
    q("g3_refunds", "Erstattungen (Auslöse) des Arbeitgebers", 103),
    // 4. Fahrpersonal
    w("per_diem_vehicle", "Verpflegungspauschalen ohne Dreimonatsfrist", 104),
    w("vehicle_night", "Übernachtung im Fahrzeug (Pauschale je Kalendertag)", 104),
    q("g4_depot", "Depot oder Treffpunkt", 104),
    q("g4_tours", "Touren mit Tagen und Übernachtungen im Fahrzeug", 104),
    q("g4_expenses", "Spesen des Arbeitgebers", 104),
    // 5. Flugpersonal
    w("per_diem_abroad", "Verpflegung nach Auslandspauschalen", 105),
    w("uniform", "Uniform als typische Berufskleidung", 105),
    w("pilot_licence", "Verkehrsflugzeugführerschein mit Musterberechtigung", 105),
    q("g5_base", "Basisflughafen", 105),
    q("g5_one_way", "Tage mit einfachen Wegen", 105),
    q("g5_rotations", "Umläufe mit Ländern", 105),
    q("g5_refunds", "Erstattungen", 105),
    // 6. Pflege, Rettungsdienst und Gesundheit
    w("service_clothing", "Dienstkleidung und ihre Reinigung", 106),
    w("patient_trips", "Fahrten zwischen Patienten", 106),
    w("occupational_illness", "Kosten einer typischen Berufskrankheit", 106),
    q("g6_setting", "Arbeitgeber stationär oder ambulant", 106),
    q("g6_assignment", "Zuordnung", 106),
    q("g6_tours", "Touren mit Kilometern", 106),
    q("g6_clothing", "Dienstkleidung gestellt oder selbst gekauft", 106),
    q("g6_cleaning", "Reinigung zu Hause", 106),
    // 7. Lehrkräfte und Hochschule
    w("teaching_literature", "Fachliteratur, auch für die Unterrichtsvorbereitung", 107),
    w("desk_living_room", "Schreibtisch im Wohnraum", 107),
    w("instrument", "Musikinstrument", 107),
    w("school_dog", "Schulhund", 107),
    w("sport_courses", "Sportkurse mit konkretem Berufsbezug", 107),
    w("day_rate_teaching_days", "Tagespauschale auch an Unterrichtstagen ohne anderen Arbeitsplatz", 107),
    q("g7_workplace", "anderer Arbeitsplatz in der Schule", 107),
    q("g7_home_days", "Tage mit Arbeit zu Hause", 107),
    q("g7_books", "Bücher", 107),
    q("g7_material", "Material", 107),
    q("g7_class_trips", "Fahrten zu Klassenfahrten mit Erstattung", 107),
    // 8. Polizei, Feuerwehr, Bundeswehr, Justiz und Verwaltung
    w("uniform_service", "Uniform als typische Berufskleidung", 108),
    w("service_dog", "Diensthund", 108),
    w("legal_costs", "Rechtsverfolgungskosten im Disziplinarverfahren", 108),
    q("g8_office", "Dienststelle und Einsatzorte", 108),
    q("g8_clothing", "Dienstkleidung selbst beschafft", 108),
    q("g8_dog", "Diensthund", 108),
    q("g8_proceedings", "Verfahren", 108),
    q("g8_beihilfe", "Beihilfe", 108),
    // 9. Zustellung, Forst
    w("area_trips", "Fahrten im Tätigkeitsgebiet je Kilometer", 109),
    w("area_clothing_tools", "Schutzkleidung und Werkzeug", 109),
    q("g9_area", "Gebiet und Zugang", 109),
    q("g9_km", "Kilometer im Gebiet", 109),
    q("g9_centre", "Arbeit im Zustellzentrum", 109),
    q("g9_clothing", "Schutzkleidung und Werkzeug", 109),
    // 10. Musik, Kunst und Medien
    w("instruments", "Instrumente und Technik als Arbeitsmittel", 110),
    q("g10_instruments", "Instrumente und Technik mit Preis und Kaufjahr", 110),
    q("g10_clothing", "Kleidung (typisch oder bürgerlich)", 110),
    q("g10_side_income", "Nebeneinnahmen", 110),
    // 11. Betriebe mit Dienst- oder Schutzkleidung
    w("work_clothing", "Kleidung mit Firmenemblem, uniformartige Kleidung oder Schutzkleidung und ihre Reinigung", 111),
    w("tools_plant", "Werkzeug", 111),
    q("g11_clothing", "Kleidung gestellt oder selbst gekauft", 111),
    q("g11_emblem", "Emblem oder Schutzfunktion", 111),
    q("g11_washing", "Waschen zu Hause", 111),
    q("g11_tools", "Werkzeug", 111),
];

pub fn def(code: &str) -> &'static Def {
    ITEMS
        .iter()
        .find(|d| d.code == code)
        .unwrap_or_else(|| panic!("interview item {code}"))
}

/// The kb section of a Merkmal or job group (for the reference of each item).
pub fn section(merkmal: u8) -> &'static str {
    match merkmal {
        1 => "1. Haushalt und Familienstand",
        2 => "2. Einkunftsquellen und Beschäftigungsart",
        3 => "3. Ausbildung und Studium (eigene)",
        4 => "4. Arbeitsort je Dienstverhältnis",
        5 => "5. Homeoffice und Arbeitszimmer",
        6 => "6. Doppelte Haushaltsführung",
        7 => "7. Kinder",
        8 => "8. Unterhalt an andere Personen",
        9 => "9. Gesundheit, Behinderung, Pflege",
        10 => "10. Wohnen und Umzug",
        11 => "11. Kapitalvermögen und private Veräußerungen",
        12 => "12. Vermietung",
        13 => "13. Vorsorge, Versicherungen, Kirche, Spenden",
        14 => "14. Auslandsbezug",
        15 => "15. Ereignisse im Jahr",
        100 => "Grundkatalog 2025",
        101 => "1. Büro, Verwaltung und IT (Innendienst, Homeoffice)",
        102 => "2. Außendienst und Vertrieb",
        103 => "3. Bau, Montage, Handwerk und Kundendienst auf wechselnden Einsatzstellen",
        104 => "4. Fahrpersonal: Lkw, Bus, Seeleute",
        105 => "5. Flugpersonal (Piloten, Flugbegleiter)",
        106 => "6. Pflege, Rettungsdienst und Gesundheit",
        107 => "7. Lehrkräfte und Hochschule",
        108 => "8. Polizei, Feuerwehr, Bundeswehr, Justiz und Verwaltung (öffentlicher Dienst)",
        109 => "9. Zustellung, Forst und andere weiträumige Gebiete",
        110 => "10. Musik, Kunst und Medien (angestellt und nebenberuflich)",
        _ => "11. Betriebe mit Dienst- oder Schutzkleidung (Gastronomie, Handel, Industrie, Labor)",
    }
}

/// An applicable item with its source.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstItem")]
pub struct Item {
    pub code: &'static str,
    /// The wording of the knowledge base and the forms (German), with the instance ("für Person A").
    pub label: String,
    /// The Person (index) it belongs to; none: the household.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<usize>,
    pub merkmal: u8,
    /// The source document (path) and its section.
    pub source: &'static str,
    pub section: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "EstMerkmalState")]
pub enum MerkmalState {
    /// It applies: its block of questions, forms and documents is open.
    Applies,
    /// Answered no: closed.
    NotApplicable,
    /// Not settled: asked with one question (`next`).
    Open,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstMerkmalStatus")]
pub struct MerkmalStatus {
    pub merkmal: u8,
    pub name: &'static str,
    pub state: MerkmalState,
}

/// A fact the map decides from the situation, by its rule.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstFact")]
pub struct Fact {
    /// joint_assessment, permanently_separated, first_education_completed, study_place_first_place,
    /// first_place, collection_point, wide_area, three_month_limit, home_office_center,
    /// capital_return_required, private_sale, progression_proviso, mandatory_assessment,
    /// retirement_ceiling_reduced.
    pub code: &'static str,
    pub value: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<usize>,
    pub merkmal: u8,
    pub source: &'static str,
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstPlan")]
pub struct Plan {
    /// The next Merkmal to settle, with its question; none when every Merkmal is settled.
    pub next: Option<Item>,
    /// Merkmale 1 to 14 with their state (15, the events, opens the others).
    pub merkmale: Vec<MerkmalStatus>,
    pub forms: Vec<Item>,
    pub questions: Vec<Item>,
    pub documents: Vec<Item>,
    /// The Werbungskosten items to ask, the job group's first, then the Grundkatalog.
    pub werbungskosten: Vec<Item>,
    pub facts: Vec<Fact>,
    /// Points the map does not decide: a question first, or a topic entered by the person herself.
    pub open: Vec<Offen>,
    /// Sections of the interview the situation rules out (the app keeps a way to open them).
    pub sections_not_applicable: Vec<crate::veranlagung::SectionRef>,
}

const NAMES: [&str; 14] = [
    "Haushalt und Familienstand",
    "Einkunftsquellen und Beschäftigungsart",
    "Ausbildung und Studium",
    "Arbeitsort je Dienstverhältnis",
    "Homeoffice und Arbeitszimmer",
    "Doppelte Haushaltsführung",
    "Kinder",
    "Unterhalt an andere Personen",
    "Gesundheit, Behinderung, Pflege",
    "Wohnen und Umzug",
    "Kapitalvermögen und private Veräußerungen",
    "Vermietung",
    "Vorsorge, Versicherungen, Kirche, Spenden",
    "Auslandsbezug",
];

// --- Open points (neutral wording, D-262) ----------------------------------------------------------

const fn rueckfrage(code: &'static str, de: &'static str, en: &'static str) -> Offen {
    offen(code, OffenArt::Rueckfrage, de, en)
}
const fn selbst(code: &'static str, de: &'static str, en: &'static str) -> Offen {
    offen(code, OffenArt::NotComputed, de, en)
}

pub const COLLECTION_POINT_INSTRUCTION: Offen = rueckfrage(
    "collection_point_instruction",
    "Du fährst meist zum Betrieb und von dort weiter. Ob die Fahrten dorthin mit der Entfernungspauschale oder als Reisekosten zählen, hängt an der Weisung deines Arbeitgebers: Sollst du den Betrieb dauerhaft an jedem Arbeitstag aufsuchen, und waren mehrtägige Einsätze von Anfang an vorgesehen? Bis zur Antwort rechnet Decuma keine Fahrtkosten.",
    "You mostly drive to the Betrieb and on from there. Whether these trips count with the commuting allowance or as travel costs depends on your employer's instruction: are you to go to the Betrieb permanently every working day, and were several-day assignments planned from the start? Until you answer, Decuma computes no travel costs.",
);
pub const HOME_OFFICE_DAYS_EXCEED: Offen = rueckfrage(
    "home_office_days_exceed",
    "Tage zu Hause und Tage im Betrieb sind zusammen mehr als deine Arbeitstage. Gib an, an welchen Tagen du nur zu Hause gearbeitet hast; Tage ohne Fahrt zur ersten Tätigkeitsstätte zählen nicht für die Entfernungspauschale.",
    "Days at home and days at the Betrieb together exceed your working days. State on which days you worked only at home; days without a trip to the first place of work do not count for the commuting allowance.",
);
pub const SECOND_HOUSEHOLD_SINGLE: Offen = selbst(
    "second_household_single",
    "Decuma rechnet die doppelte Haushaltsführung ohne Ehepartner noch nicht. Trag sie selbst in die Anlage N-Doppelte Haushaltsführung ein.",
    "Decuma does not compute a second household without a spouse yet. Enter it yourself in Anlage N-Doppelte Haushaltsführung.",
);
pub const MAINTENANCE_ABROAD: Offen = selbst(
    "maintenance_abroad",
    "Decuma rechnet Unterhalt an Personen im Ausland noch nicht. Trag ihn selbst in die Anlage Unterhalt ein.",
    "Decuma does not compute maintenance to persons abroad yet. Enter it yourself in Anlage Unterhalt.",
);
pub const ENERGY_RENOVATION: Offen = selbst(
    "energy_renovation",
    "Decuma rechnet die Steuerermäßigung für energetische Maßnahmen noch nicht. Trag sie mit der Bescheinigung des Fachunternehmens selbst in die Anlage Energetische Maßnahmen ein.",
    "Decuma does not compute the reduction for energy renovation yet. Enter it yourself with the contractor's certificate in Anlage Energetische Maßnahmen.",
);
pub const PER_DIEM_ABROAD: Offen = selbst(
    "per_diem_abroad",
    "Decuma rechnet die Verpflegungspauschalen für Tage im Ausland noch nicht. Trag sie selbst in die Anlage N ein.",
    "Decuma does not compute the meal allowances for days abroad yet. Enter them yourself in Anlage N.",
);
pub const CLASS_TRIPS: Offen = selbst(
    "class_trips",
    "Decuma rechnet die Kosten von Klassenfahrten einer Lehrkraft noch nicht. Trag sie selbst in die Anlage N ein.",
    "Decuma does not compute a teacher's costs of class trips yet. Enter them yourself in Anlage N.",
);

// --- The rules ------------------------------------------------------------------------------------

struct B<'a> {
    plan: Plan,
    persons: usize,
    p: &'a Parameter,
}

impl B<'_> {
    fn add(&mut self, code: &'static str, person: Option<usize>, suffix: Option<String>) {
        let d = def(code);
        let source = if d.merkmal >= 100 { KB_WK } else { KB_MAP };
        let mut label = d.label.to_string();
        if let Some(s) = suffix {
            label = format!("{label} für {s}");
        } else if let (Some(i), true) = (person, self.persons > 1 && d.kind == ItemKind::Form) {
            label = format!("{label} für Person {}", if i == 0 { "A" } else { "B" });
        }
        let item = Item {
            code,
            label,
            person,
            merkmal: d.merkmal,
            source,
            section: section(d.merkmal),
        };
        let list = match d.kind {
            ItemKind::Form => &mut self.plan.forms,
            ItemKind::Question => &mut self.plan.questions,
            ItemKind::Document => &mut self.plan.documents,
            ItemKind::Werbungskosten => &mut self.plan.werbungskosten,
        };
        if !list.contains(&item) {
            list.push(item);
        }
    }
    fn all(&mut self, codes: &[&'static str], person: Option<usize>) {
        for c in codes {
            self.add(c, person, None);
        }
    }
    fn fact(&mut self, code: &'static str, value: bool, person: Option<usize>, merkmal: u8) {
        self.plan.facts.push(Fact {
            code,
            value,
            person,
            merkmal,
            source: if merkmal >= 100 { KB_WK } else { KB_MAP },
        });
    }
    fn open(&mut self, o: Offen, person: Option<usize>) {
        let o = match person {
            Some(i) => o.fuer(i),
            None => o,
        };
        if !self.plan.open.contains(&o) {
            self.plan.open.push(o);
        }
    }
}

/// Applies `Some(non-empty)`, not applicable `Some(empty)`, open `None`.
fn state<T>(v: &Option<Vec<T>>) -> MerkmalState {
    match v {
        None => MerkmalState::Open,
        Some(x) if x.is_empty() => MerkmalState::NotApplicable,
        Some(_) => MerkmalState::Applies,
    }
}

/// The plan of a situation. `p` gives the amounts the Merkmal rules compare with (Arbeitnehmer-
/// Pauschbetrag, the limit of § 46 Abs. 2 Nr. 1 EStG); section titles are English when `english`.
pub fn plan(p: &Parameter, s: &Situation, english: bool) -> Result<Plan, Fehlt> {
    let mut b = B {
        plan: Plan::default(),
        persons: s.persons.len().max(1),
        p,
    };
    let mut st: St = [None; 15];
    household(&mut b, s, &mut st);
    for (i, ps) in s.persons.iter().enumerate() {
        person(&mut b, s, i, ps, &mut st)?;
    }
    children(&mut b, s, &mut st);
    rest(&mut b, s, &mut st);
    events(&mut b, s, &mut st);
    b.plan.merkmale = (1..=14)
        .map(|m| MerkmalStatus {
            merkmal: m,
            name: NAMES[m as usize - 1],
            state: st[m as usize - 1].unwrap_or(MerkmalState::Open),
        })
        .collect();
    b.plan.next = next(s).map(|(code, person)| {
        let d = def(code);
        Item {
            code,
            label: d.label.into(),
            person,
            merkmal: d.merkmal,
            source: KB_MAP,
            section: section(d.merkmal),
        }
    });
    b.plan.sections_not_applicable = sections_not_applicable(s)
        .into_iter()
        .map(|a| crate::veranlagung::SectionRef::new(a, english))
        .collect();
    Ok(b.plan)
}

fn household(b: &mut B, s: &Situation, st: &mut St) {
    let Some(h) = &s.household else { return };
    merge(st, 1, MerkmalState::Applies);
    b.add("hv", None, None);
    use MaritalStatus::*;
    match h.status {
        Single => {}
        Married => {
            // "Leben Sie nur vorübergehend nicht zusammen ... liegt keine dauernde Trennung vor" [A].
            b.fact("permanently_separated", false, None, 1);
            b.add("hv_z18_19", None, None);
            b.add("marriage_date", None, None);
            b.add("assessment_kind", None, None);
            b.fact("joint_assessment", !h.assessment_chosen, None, 1);
        }
        Separated | Divorced => {
            b.add("hv_z18", None, None);
            b.all(
                &[
                    "separation_date",
                    "maintenance",
                    "maintenance_consent",
                    "children_live_with",
                ],
                None,
            );
            if h.maintenance == Some(MaintenanceRole::Paid) {
                b.add("sa_z29_36", None, None);
                b.all(&["anlage_u", "transfers"], None);
            }
            if h.maintenance == Some(MaintenanceRole::Received) {
                b.add("so", None, None);
            }
        }
        Widowed => {
            b.add("hv_z18", None, None);
            b.add("death_date", None, None);
            if h.return_for_deceased {
                b.add("heirs", None, None);
            }
        }
    }
}

fn person(b: &mut B, s: &Situation, i: usize, ps: &PersonSituation, st: &mut St) -> Result<(), Fehlt> {
    let pi = Some(i);
    let single = s.household.as_ref().is_some_and(|h| h.status != MaritalStatus::Married);
    merge(st, 2, state(&ps.income));
    let incomes = ps.income.as_deref().unwrap_or_default();
    let jobs: Vec<&Income> = incomes.iter().filter(|x| x.job()).collect();
    let mut wage_replacement = Decimal::ZERO;
    let (mut needs_n, mut without_n) = (false, false);
    for inc in incomes {
        use IncomeKind::*;
        match inc.kind {
            Employee | Beamter => {
                b.all(&["jobs_count", "workplace_per_job"], None);
                b.add("lohnsteuerbescheinigung", pi, None);
                // Anlage N entfällt: transmitted, the lines empty, Werbungskosten not above the
                // Pauschbetrag [A Anlage N, Vorbemerkung; § 9a EStG].
                let pb = b.p.d("arbeitnehmer", "pauschbetrag")?;
                let entfaellt = inc.kind == Employee
                    && inc.lohnsteuerbescheinigung_transmitted == Some(true)
                    && inc.special_lines == Some(false)
                    && inc.werbungskosten.is_some_and(|w| w <= pb);
                if entfaellt {
                    without_n = true;
                } else {
                    needs_n = true;
                }
                if inc.kind == Beamter {
                    b.add("vorsorgeaufwand", pi, None);
                    b.all(&["beihilfe", "private_insurance"], pi);
                    b.add("insurance_certificate", pi, None);
                    b.fact("retirement_ceiling_reduced", true, pi, 2);
                }
            }
            Pensioner => {
                b.add("n_z4_17", pi, None);
                b.add("pension_start", pi, None);
                b.add("lohnsteuerbescheinigung", pi, None);
            }
            Retiree => {
                b.all(&["r", "r_av"], pi);
                b.all(&["rente_start", "rente_kind"], pi);
                b.add("rentenanpassung", pi, None);
            }
            Minijob => {
                b.add("minijob_flat", pi, None);
                b.add("payslip", pi, None);
                if inc.flat_taxed == Some(false) {
                    b.add("n", pi, None);
                }
            }
            WageReplacement => {
                b.fact("progression_proviso", true, pi, 2);
                wage_replacement += inc.amount.unwrap_or_default();
                if inc.on_lohnsteuerbescheinigung == Some(true) {
                    b.add("n_z20", pi, None);
                } else {
                    b.add("hv_z35", pi, None);
                    b.add("n_z61_64", pi, None);
                    b.all(&["benefit", "applications"], pi);
                    let doc = match inc.benefit {
                        Some(WageReplacementKind::SickPay) => Some("notice_sick_pay"),
                        Some(WageReplacementKind::ParentalAllowance) => Some("notice_parental"),
                        Some(WageReplacementKind::Unemployment) => Some("notice_unemployment"),
                        _ => None,
                    };
                    if let Some(d) = doc {
                        b.add(d, pi, None);
                    }
                }
            }
            SideActivity => {
                b.add(if inc.as_employee == Some(true) { "n_z19" } else { "s_so" }, pi, None);
                b.add("side_activity", pi, None);
                b.add("club_certificate", pi, None);
            }
            SelfEmployed => {
                b.all(&["s_or_g", "euer"], pi);
                b.add("vorsorgeaufwand", pi, None);
            }
            Occasional => {
                b.add("so", pi, None);
                b.add("occasional", pi, None);
            }
        }
    }
    // Lohnersatz over the limit of § 46 Abs. 2 Nr. 1 EStG makes the Veranlagung a Pflicht.
    if wage_replacement > b.p.d("veranlagung", "nebeneinkuenfte_grenze")? {
        b.fact("mandatory_assessment", true, pi, 2);
    }
    for j in &jobs {
        workplace(b, i, j, st);
    }
    if needs_n {
        b.add("n", pi, None);
    } else if without_n {
        // Anlage N entfällt: none of its lines either.
        b.plan
            .forms
            .retain(|f| f.person != pi || !f.label.starts_with("Anlage N"));
    }
    if ps.income.is_some() && jobs.is_empty() {
        for m in [4, 5, 6] {
            merge(st, m, MerkmalState::NotApplicable);
        }
    }
    // 3. Ausbildung und Studium
    merge(st, 3, state(&ps.education));
    for e in ps.education.iter().flatten() {
        b.all(
            &[
                "earlier_education",
                "education_employment",
                "study_kind",
                "education_costs",
                "education_refunds",
            ],
            pi,
        );
        // Erstausbildung: geordnet, at least 12 months full-time, with a final exam [§ 9 Abs. 6 Satz 2 EStG].
        let erst = e.earlier.as_ref().is_some_and(|x| {
            x.completed == Some(true)
                && x.months.is_none_or(|m| m >= 12)
                && x.full_time != Some(false)
                && x.final_exam != Some(false)
        });
        if e.earlier.is_some() {
            b.fact("first_education_completed", erst, pi, 3);
        }
        if e.in_employment || erst {
            b.add("n_z60", pi, None);
        } else {
            b.add("sa_z13_14", pi, None);
        }
        if e.full_time_study {
            // The Bildungseinrichtung counts as erste Tätigkeitsstätte [§ 9 Abs. 4 Satz 8 EStG].
            b.fact("study_place_first_place", true, pi, 3);
            b.add("commute", pi, None);
        }
    }
    // 5. Homeoffice und Arbeitszimmer
    if let Some(h) = &ps.home_office {
        let teacher = jobs.iter().any(|j| j.job_group == Some(JobGroup::Teacher));
        match h.kind {
            HomeOfficeKind::No => merge(st, 5, MerkmalState::NotApplicable),
            k => {
                merge(st, 5, MerkmalState::Applies);
                // Lehrkräfte: the Arbeitszimmer is regularly not the centre [B19 Rn. 16].
                let center = k == HomeOfficeKind::Center && !teacher;
                if k == HomeOfficeKind::Center {
                    b.fact("home_office_center", center, pi, 5);
                }
                if center {
                    b.add("n_z57", pi, None);
                    b.add("study_room", pi, None);
                } else if k == HomeOfficeKind::NoOtherWorkplace || k == HomeOfficeKind::Center {
                    b.add("n_z59", pi, None);
                    b.add("other_workplace", pi, None);
                    b.add("employer_certificate", pi, None);
                } else {
                    b.add("n_z58", pi, None);
                    b.add("home_days", pi, None);
                }
                if h.equipment {
                    b.add("n_z54_56", pi, None);
                    b.add("equipment", pi, None);
                }
                if let (Some(a), Some(f), Some(w)) = (h.days_home, h.days_first_place, h.working_days)
                    && a + f > w
                {
                    b.open(HOME_OFFICE_DAYS_EXCEED, pi);
                }
                if !center {
                    b.add("home_office_day_rate", pi, None);
                }
            }
        }
    }
    // 6. Doppelte Haushaltsführung
    match ps.second_household {
        Some(true) => {
            merge(st, 6, MerkmalState::Applies);
            b.add("n_dhf", pi, None);
            b.all(
                &[
                    "main_home",
                    "second_home",
                    "home_trips",
                    "home_distance",
                    "dhf_start",
                    "dhf_refunds",
                ],
                pi,
            );
            if single {
                b.open(SECOND_HOUSEHOLD_SINGLE, pi);
            }
        }
        Some(false) => merge(st, 6, MerkmalState::NotApplicable),
        None => {}
    }
    Ok(())
}

/// Merkmal 4 and the job group of one Dienstverhältnis.
/// The workplace of a Dienstverhältnis as stated, or as the job group's rules settle it
/// [B25 Beispiel 23, Rz. 7]: ambulant care with the same persons every day has its first place at
/// the nearest one, else none; a place assigned by the employer is the first place; a depot visited
/// regularly is checked as a Sammelpunkt.
fn settled_workplace(j: &Income) -> Option<Workplace> {
    match (j.workplace, j.job_group) {
        (Some(w), _) => Some(w),
        (None, Some(JobGroup::Care)) if j.care_setting == Some(CareSetting::Ambulant) => j
            .same_patients_daily
            .map(|x| if x { Workplace::FirstPlace } else { Workplace::None }),
        (None, _) if j.assigned_place == Some(true) => Some(Workplace::FirstPlace),
        (None, _) if j.meets_at_depot == Some(true) => Some(Workplace::None),
        _ => None,
    }
}

fn workplace(b: &mut B, i: usize, j: &Income, st: &mut St) {
    let pi = Some(i);
    let g = j.job_group;
    if j.trips_abroad == Some(true) {
        b.open(PER_DIEM_ABROAD, pi);
    }
    if j.class_trips == Some(true) {
        b.open(CLASS_TRIPS, pi);
    }
    let Some(mut wp) = settled_workplace(j) else {
        // Not settled: asked next; the job group's items are known already.
        merge(st, 4, MerkmalState::Open);
        group(b, g, pi);
        b.all(
            &[
                "union",
                "training",
                "literature",
                "work_equipment",
                "telecom",
                "account_fees",
                "application_costs",
                "move",
                "accident",
            ],
            pi,
        );
        return;
    };
    merge(st, 4, MerkmalState::Applies);
    // A depot or meeting point counts as Sammelpunkt only when the employer's instruction says
    // "dauerhaft typischerweise arbeitstäglich" and several-day assignments were not planned from
    // the start [§ 9 Abs. 1 Satz 3 Nr. 4a Satz 3 EStG; BFH VI R 6/19].
    if wp == Workplace::CollectionPoint || (wp == Workplace::None && j.meets_at_depot == Some(true)) {
        match (j.daily_by_instruction, j.multi_day_planned) {
            (Some(true), Some(false)) => wp = Workplace::CollectionPoint,
            (Some(false), _) | (_, Some(true)) => wp = Workplace::None,
            _ => b.open(COLLECTION_POINT_INSTRUCTION, pi),
        }
        b.fact("collection_point", wp == Workplace::CollectionPoint, pi, 4);
        b.all(
            &[
                "instruction",
                "place",
                "days_both_ways",
                "days_one_way",
                "multi_day_planned",
            ],
            pi,
        );
    }
    if g == Some(JobGroup::Care) || g == Some(JobGroup::PublicService) {
        b.fact("first_place", wp == Workplace::FirstPlace, pi, 4);
    }
    if g == Some(JobGroup::Care) {
        // Mobile Pflegekräfte have no weiträumiges Tätigkeitsgebiet [B25 Rz. 42].
        b.fact("wide_area", false, pi, 4);
    }
    let travel = |b: &mut B| {
        b.add("n_z65_77", pi, None);
        b.all(
            &["absence_days", "overnight_stays", "meals_provided", "tax_free_refunds"],
            pi,
        );
        b.add("travel_statement", pi, None);
        b.all(&["travel_km", "per_diem", "lodging", "travel_extras"], pi);
    };
    match wp {
        Workplace::FirstPlace => {
            b.add("n_z27_50", pi, None);
            b.all(
                &[
                    "address",
                    "distance",
                    "days_there",
                    "transport",
                    "ticket_costs",
                    "car_pool",
                    "company_car",
                ],
                pi,
            );
            b.add("tickets", pi, None);
            if j.business_trips == Some(true) {
                b.all(&["trip_days", "trip_destinations", "trip_duration"], pi);
                travel(b);
            }
        }
        Workplace::CollectionPoint => {
            b.add("n_z27_50", pi, None);
            travel(b);
        }
        Workplace::WideArea => {
            b.add("n_z27_50", pi, None);
            b.add("n_z66", pi, None);
            b.all(&["access", "km_in_area"], pi);
            b.add("trip_log", pi, None);
            // No three-month limit in a weiträumiges Tätigkeitsgebiet [B25 Rz. 56].
            b.fact("three_month_limit", false, pi, 4);
        }
        Workplace::None => travel(b),
    }
    if matches!(g, Some(JobGroup::Driver | JobGroup::Aircrew)) {
        // Vehicles and aircraft are no ortsfeste Einrichtung [B25 Rz. 56].
        b.fact("three_month_limit", false, pi, 4);
    }
    group(b, g, pi);
    if wp != Workplace::None {
        b.add("commute", pi, None);
    }
    b.all(
        &[
            "union",
            "training",
            "literature",
            "work_equipment",
            "telecom",
            "account_fees",
            "application_costs",
            "move",
            "accident",
        ],
        pi,
    );
}

/// The Werbungskosten items and questions of a job group [werbungskosten-nach-berufsgruppe.md].
fn group(b: &mut B, g: Option<JobGroup>, pi: Option<usize>) {
    let Some(g) = g else { return };
    let n = 100 + g.nr();
    let codes: Vec<&'static str> = ITEMS.iter().filter(|d| d.merkmal == n).map(|d| d.code).collect();
    // Field sales and construction share the travel items of group 2 in the kb.
    if g == JobGroup::FieldSales {
        b.all(&["travel_km", "per_diem", "lodging", "travel_extras"], pi);
    }
    if g == JobGroup::Office || g == JobGroup::Teacher {
        b.add("home_office_day_rate", pi, None);
    }
    b.all(&codes, pi);
}

fn children(b: &mut B, s: &Situation, st: &mut St) {
    merge(st, 7, state(&s.children));
    let kids = s.children.as_deref().unwrap_or_default();
    let alone = s.household.as_ref().is_some_and(|h| h.status != MaritalStatus::Married);
    for (n, c) in kids.iter().enumerate() {
        let sx = (kids.len() > 1).then(|| format!("Kind {}", n + 1));
        let add = |b: &mut B, code| b.add(code, None, sx.clone());
        add(b, "kind_z4_15");
        for q in [
            "child_id",
            "child_birth",
            "child_relation",
            "child_residence",
            "child_benefit_claim",
            "family_office",
            "child_benefit_notice",
        ] {
            add(b, q);
        }
        let age = c.age.unwrap_or(0);
        if (18..25).contains(&age) {
            for q in ["kind_z16_25", "child_education", "child_work", "study_certificate"] {
                add(b, q);
            }
        }
        if c.disability {
            for q in [
                "kind_z21",
                "kind_z59_65",
                "degree",
                "marks",
                "before_25",
                "disability_notice",
            ] {
                add(b, q);
            }
        }
        if c.childcare && age < 14 {
            for q in [
                "kind_z67_73",
                "care_kind",
                "care_costs",
                "care_refunds",
                "invoice",
                "transfer",
            ] {
                add(b, q);
            }
        }
        if c.away_for_education && age >= 18 {
            add(b, "kind_z52_55");
            add(b, "child_away");
        }
        if c.private_school {
            for q in ["kind_z56_58", "school", "school_certificate"] {
                add(b, q);
            }
        }
        if c.insurance_paid {
            for q in ["kind_z27_38", "policy_holder", "contribution_certificate"] {
                add(b, q);
            }
        }
        if c.with_other_parent {
            for q in ["kind_z39_44", "child_maintenance", "child_registration"] {
                add(b, q);
            }
        }
    }
    // Alleinerziehend: Entlastungsbetrag, checked for every parent not living as a couple.
    if alone && !kids.is_empty() {
        for q in ["kind_z45_51", "other_adult", "months", "registration_data"] {
            b.add(q, None, None);
        }
    }
}

fn rest(b: &mut B, s: &Situation, st: &mut St) {
    // 8. Unterhalt
    merge(st, 8, state(&s.supported_persons));
    for x in s.supported_persons.iter().flatten() {
        b.add("unterhalt", None, None);
        b.all(
            &[
                "supported_person",
                "relationship",
                "supported_household",
                "own_income",
                "payments",
            ],
            None,
        );
        if x.abroad {
            b.open(MAINTENANCE_ABROAD, None);
        }
    }
    // 9. Gesundheit, Behinderung, Pflege
    merge(st, 9, state(&s.health));
    for h in s.health.iter().flatten() {
        match h.kind {
            HealthKind::Disability => {
                b.add("agb_z4_9", None, None);
                b.add("disability_notice", None, None);
                let deg = h.degree.unwrap_or(0);
                let m = |x: &str| h.marks.iter().any(|k| k == x);
                // Fahrtkostenpauschale: Grad ab 80, or ab 70 with G; aG, Bl, TBl, H, Pflegegrad 4/5 [§ 33 Abs. 2a EStG via A].
                if deg >= 80
                    || (deg >= 70 && m("G"))
                    || ["aG", "Bl", "TBl", "H"].iter().any(|x| m(x))
                    || h.pflegegrad_4_5
                {
                    b.add("agb_z21_22", None, None);
                }
            }
            HealthKind::Survivor => b.add("agb_z10", None, None),
            HealthKind::CareOfRelative => {
                b.add("agb_z11_20", None, None);
                b.all(&["care_notice", "cared_id"], None);
            }
            HealthKind::Costs => {
                b.add("agb_z23_41", None, None);
                b.all(&["prescriptions", "invoices", "insurer_refunds"], None);
            }
        }
    }
    // 10. Wohnen und Umzug
    merge(st, 10, state(&s.housing));
    for h in s.housing.iter().flatten() {
        match h {
            Housing::Tenant | Housing::Owner => {
                b.add("haushaltsnahe", None, None);
                b.all(
                    &["service_charges", "craftsmen", "household_help", "care_service"],
                    None,
                );
            }
            Housing::EnergyRenovation => {
                b.add("energetisch", None, None);
                b.add("measure", None, None);
                b.add("contractor_certificate", None, None);
                b.open(ENERGY_RENOVATION, None);
            }
            Housing::MoveForWork => {
                b.add("n_z61_64", None, None);
                b.all(&["move_reason", "move_date", "move_costs", "move_persons"], None);
            }
        }
    }
    // 11. Kapitalvermögen und private Veräußerungen
    merge(st, 11, state(&s.capital));
    for c in s.capital.iter().flatten() {
        match c.kind {
            CapitalKind::DomesticWithheld => {
                b.all(&["lower_rate", "exemption_orders", "church_tax_withheld"], None);
                b.fact("capital_return_required", false, None, 11);
            }
            CapitalKind::WithoutDeduction => {
                b.all(&["kap_z18_26a", "kap_inv", "aus"], None);
                b.all(&["depots_abroad", "withholding_abroad"], None);
                b.fact("capital_return_required", true, None, 11);
            }
            CapitalKind::Holding => b.add("kap_z31_32f", None, None),
            CapitalKind::CryptoYield => b.add("so_z14_21", None, None),
            CapitalKind::Sale => {
                // Not more than 10 years (land) or one year (other assets) between purchase and
                // sale [§ 23 Abs. 1 Satz 1 Nr. 1, 2 EStG].
                let years = if c.asset == Some(SaleAsset::Land) { 10 } else { 1 };
                let privat = match (c.acquired, c.sold) {
                    (Some(a), Some(v)) => a.checked_add_months(Months::new(12 * years)).is_some_and(|g| v <= g),
                    _ => true,
                };
                b.fact("private_sale", privat, None, 11);
                if privat {
                    b.add("so", None, None);
                    b.add("sale_dates", None, None);
                }
            }
        }
    }
    // 12. Vermietung
    merge(st, 12, state(&s.letting));
    let objekte = s.letting.iter().flatten().filter(|l| **l == Letting::Property).count();
    let mut n = 0;
    for l in s.letting.iter().flatten() {
        match l {
            Letting::Property => {
                n += 1;
                b.add("v", None, (objekte > 1).then(|| format!("Objekt {n}")));
            }
            Letting::HolidayFlat => b.add("v_fewo", None, None),
            Letting::Subletting | Letting::OfficeToEmployer => b.add("v", None, None),
        }
    }
    // 13. Vorsorge, Versicherungen, Kirche, Spenden
    merge(st, 13, state(&s.provision));
    for x in s.provision.iter().flatten() {
        match x {
            Provision::PrivateInsurance | Provision::Basisrente => b.add("vorsorgeaufwand", None, None),
            Provision::Riester => b.all(&["av", "vorsorgeaufwand"], None),
            Provision::ChurchMember => {
                b.add("sa", None, None);
                b.add("religion_change", None, None);
            }
            Provision::Donations => b.add("sa_z5_12", None, None),
            Provision::Vl => b.add("hv_z34", None, None),
        }
    }
    // 14. Auslandsbezug
    merge(st, 14, state(&s.abroad));
    for a in s.abroad.iter().flatten() {
        match a.kind {
            AbroadKind::WagesAbroad => {
                b.add("n_z21_24", None, None);
                b.add("n_aus", None, a.state.clone());
            }
            AbroadKind::CrossBorderCommuter => b.add("n_z26", None, None),
        }
    }
}

/// Merkmal 15: each event opens the Merkmale it touches.
fn events(b: &mut B, s: &Situation, st: &mut St) {
    for e in s.events.iter().flatten() {
        use Event::*;
        let m: &[u8] = match e {
            Marriage | Separation | Divorce | DeathOfPartner => &[1, 7],
            Birth | ChildMilestone => &[7],
            JobChange | SecondJobConcurrent => &[2, 4],
            JobChangeWithMove => &[2, 4, 10],
            WageReplacement | RetirementStart => &[2],
            Move => &[10, 4],
            PropertyChange => &[10, 11, 12],
            DisabilityEstablished => &[9],
        };
        for x in m {
            merge(st, *x, MerkmalState::Applies);
        }
        match e {
            // Mehrere Arbeitgeber nebeneinander: Pflichtveranlagung [§ 46 Abs. 2 Nr. 2 EStG].
            SecondJobConcurrent => b.fact("mandatory_assessment", true, None, 15),
            // Lohnersatz: steuerfrei mit Progressionsvorbehalt [§ 32b EStG].
            WageReplacement => b.fact("progression_proviso", true, None, 15),
            Move | JobChangeWithMove => b.add("distance_before_after_move", None, None),
            _ => {}
        }
    }
}

/// The state of a Merkmal across Persons: Applies beats Open beats NotApplicable; untouched is Open.
fn merge(st: &mut [Option<MerkmalState>; 15], m: u8, s: MerkmalState) {
    use MerkmalState::*;
    let x = &mut st[m as usize - 1];
    *x = Some(match (*x, s) {
        (None, s) => s,
        (Some(Applies), _) | (_, Applies) => Applies,
        (Some(Open), _) | (_, Open) => Open,
        _ => NotApplicable,
    });
}

type St = [Option<MerkmalState>; 15];

/// The order of the conversation (product choice, the kb's suggestion): Haushalt and income first,
/// then per Dienstverhältnis the workplace; with an erste Tätigkeitsstätte Homeoffice comes next,
/// without one the travel questions of Merkmal 4 are the large items and Homeoffice comes after
/// the others (kb: "zuerst die großen Posten ... erst danach Kleinbeträge"); then family, health,
/// housing and assets.
fn next(s: &Situation) -> Option<(&'static str, Option<usize>)> {
    if s.household.is_none() {
        return Some(("marital_status", None));
    }
    if s.persons.is_empty() {
        return Some(("income", Some(0)));
    }
    for (i, ps) in s.persons.iter().enumerate() {
        if ps.income.is_none() {
            return Some(("income", Some(i)));
        }
    }
    for (i, ps) in s.persons.iter().enumerate() {
        let jobs: Vec<&Income> = ps.income.iter().flatten().filter(|j| j.job()).collect();
        if jobs.iter().any(|j| settled_workplace(j).is_none()) {
            return Some(("workplace", Some(i)));
        }
        let first = jobs.iter().any(|j| settled_workplace(j) == Some(Workplace::FirstPlace));
        let order: &[u8] = match (jobs.is_empty(), first) {
            (true, _) => &[3],
            (false, true) => &[5, 6, 3],
            (false, false) => &[6, 3, 5],
        };
        for m in order {
            let open = match m {
                3 => ps.education.is_none(),
                5 => ps.home_office.is_none(),
                _ => ps.second_household.is_none(),
            };
            if open {
                return Some((
                    ["", "", "education", "", "home_office", "second_household"][*m as usize - 1],
                    Some(i),
                ));
            }
        }
    }
    [
        (s.children.is_none(), "children"),
        (s.supported_persons.is_none(), "supported"),
        (s.health.is_none(), "health"),
        (s.housing.is_none(), "housing"),
        (s.capital.is_none(), "capital"),
        (s.letting.is_none(), "letting"),
        (s.provision.is_none(), "provision"),
        (s.abroad.is_none(), "abroad"),
    ]
    .into_iter()
    .find(|x| x.0)
    .map(|x| (x.1, None))
}

/// How a client answers the question `next` names: where the answer goes in the situation (a JSON
/// pointer), one option or several, and the options as the value written there (with `multiple`, a
/// list of the chosen values; the empty list is "none of these"). Every option settles the question.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstAnswer")]
pub struct Answer {
    pub pointer: String,
    pub multiple: bool,
    pub options: Vec<AnswerOption>,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstAnswerOption")]
pub struct AnswerOption {
    pub value: serde_json::Value,
    pub description: Option<String>,
}

/// The values of a string enum with their doc comments, each wrapped by `wrap`.
fn options<T: schemars::JsonSchema>(wrap: impl Fn(serde_json::Value) -> serde_json::Value) -> Vec<AnswerOption> {
    let s = serde_json::to_value(schemars::schema_for!(T)).unwrap_or_default();
    let alle = s["oneOf"].as_array().cloned().unwrap_or_else(|| vec![s]);
    alle.iter()
        .flat_map(|v| {
            let d = v["description"].as_str().map(String::from);
            let werte = v["enum"].as_array().cloned().unwrap_or_default();
            werte
                .into_iter()
                .chain(v.get("const").cloned())
                .map(move |x| (x, d.clone()))
        })
        .map(|(x, description)| AnswerOption {
            value: wrap(x),
            description,
        })
        .collect()
}

/// The answer to the question `code` of `next` for Person `person`.
pub fn answer(s: &Situation, code: &str, person: Option<usize>) -> Option<Answer> {
    use serde_json::{Value, json};
    let i = person.unwrap_or(0);
    let kind = |v: Value| json!({ "kind": v });
    let same = |v: Value| v;
    let ja_nein = |a: Value, b: Value| {
        vec![
            AnswerOption {
                value: a,
                description: Some("no".into()),
            },
            AnswerOption {
                value: b,
                description: Some("yes".into()),
            },
        ]
    };
    let (pointer, multiple, options) = match code {
        "marital_status" => (
            "/household".into(),
            false,
            options::<MaritalStatus>(|v| json!({ "status": v })),
        ),
        "income" => (format!("/persons/{i}/income"), true, options::<IncomeKind>(kind)),
        "workplace" => {
            let j = s
                .persons
                .get(i)?
                .income
                .as_ref()?
                .iter()
                .position(|j| j.job() && settled_workplace(j).is_none())?;
            (
                format!("/persons/{i}/income/{j}/workplace"),
                false,
                options::<Workplace>(same),
            )
        }
        "education" => (
            format!("/persons/{i}/education"),
            false,
            ja_nein(json!([]), json!([{}])),
        ),
        "home_office" => (
            format!("/persons/{i}/home_office"),
            false,
            options::<HomeOfficeKind>(kind),
        ),
        "second_household" => (
            format!("/persons/{i}/second_household"),
            false,
            ja_nein(json!(false), json!(true)),
        ),
        "children" => ("/children".into(), false, ja_nein(json!([]), json!([{}]))),
        "supported" => ("/supported_persons".into(), false, ja_nein(json!([]), json!([{}]))),
        "health" => ("/health".into(), true, options::<HealthKind>(kind)),
        "housing" => ("/housing".into(), true, options::<Housing>(same)),
        "capital" => ("/capital".into(), true, options::<CapitalKind>(kind)),
        "letting" => ("/letting".into(), true, options::<Letting>(same)),
        "provision" => ("/provision".into(), true, options::<Provision>(same)),
        "abroad" => ("/abroad".into(), true, options::<AbroadKind>(kind)),
        _ => return None,
    };
    Some(Answer {
        pointer,
        multiple,
        options,
    })
}

fn worker(x: &Income) -> bool {
    use IncomeKind::*;
    matches!(x.kind, Employee | Beamter | Pensioner | Minijob | WageReplacement)
}

impl PersonSituation {
    /// Income the work sections (Anlage N, Werbungskosten) apply to is stated.
    pub fn works(&self) -> bool {
        self.income.iter().flatten().any(worker)
    }

    /// A Lohnsteuerbescheinigung is expected: Arbeitnehmer, Beamter or Pensionär (Merkmal 2,
    /// Unterlagen "Lohnsteuerbescheinigung").
    pub fn expects_lohnsteuerbescheinigung(&self) -> bool {
        use IncomeKind::*;
        self.income
            .iter()
            .flatten()
            .any(|x| matches!(x.kind, Employee | Beamter | Pensioner))
    }
}

/// Sections of the interview the situation rules out: only on an explicit "no".
pub fn sections_not_applicable(s: &Situation) -> Vec<&'static str> {
    let mut v = vec![];
    if !s.persons.is_empty()
        && s.persons
            .iter()
            .all(|p| p.income.as_ref().is_some_and(|i| !i.iter().any(worker)))
    {
        v.extend(["arbeit", "wege", "arbeitsmittel"]);
    }
    let none = |x: bool, sec| if x { Some(sec) } else { None };
    v.extend(none(s.children.as_ref().is_some_and(Vec::is_empty), "kinder"));
    v.extend(none(
        s.provision.as_ref().is_some_and(|p| {
            !p.iter()
                .any(|x| matches!(x, Provision::ChurchMember | Provision::Donations))
        }),
        "spenden",
    ));
    v.extend(none(
        s.housing
            .as_ref()
            .is_some_and(|h| !h.iter().any(|x| matches!(x, Housing::Tenant | Housing::Owner))),
        "haushalt",
    ));
    v.extend(none(s.health.as_ref().is_some_and(Vec::is_empty), "agb"));
    v.extend(none(s.capital.as_ref().is_some_and(Vec::is_empty), "kapital"));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parameter() -> Parameter {
        let f = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../regelwerk/einkommensteuer-veranlagung-2025-01-01.toml"
        );
        let t: toml::Table = std::fs::read_to_string(f).unwrap().parse().unwrap();
        Parameter::aus_inhalt(2025, &serde_json::to_value(&t["eintrag"]).unwrap())
    }

    fn worker(workplace: Workplace, group: JobGroup) -> Plan {
        let mut job = Income::new(IncomeKind::Employee);
        job.workplace = Some(workplace);
        job.job_group = Some(group);
        let s = Situation {
            household: Some(Household {
                status: MaritalStatus::Single,
                apart_for_work: false,
                assessment_chosen: false,
                return_for_deceased: false,
                maintenance: None,
            }),
            persons: vec![PersonSituation {
                income: Some(vec![job]),
                ..Default::default()
            }],
            ..Default::default()
        };
        plan(&parameter(), &s, false).unwrap()
    }

    /// Every option of every question `next` asks, added where `answer` points (JSON Patch "add",
    /// the Person padded with `{}`), makes a situation that settles that question: a client of a
    /// choice card never writes an answer the map cannot read or that asks the same again.
    #[test]
    fn every_answer_settles_its_question() {
        use serde_json::{Value, json};
        let p = parameter();
        // Along the first options, then along the last ones (married: two Persons).
        for letzte in [false, true] {
            let mut s = json!({});
            let mut gefragt = 0;
            while let Some(n) = plan(&p, &serde_json::from_value(s.clone()).unwrap(), false)
                .unwrap()
                .next
            {
                let a = answer(&serde_json::from_value(s.clone()).unwrap(), n.code, n.person)
                    .unwrap_or_else(|| panic!("no answer for {}", n.code));
                let mut gesetzt = vec![];
                for o in &a.options {
                    let mut t = s.clone();
                    if let Some(i) = n.person {
                        let ps = t["persons"].as_array().cloned().unwrap_or_default();
                        let n = ps.len().max(i + 1);
                        t["persons"] =
                            Value::Array(ps.into_iter().chain(std::iter::repeat(json!({}))).take(n).collect());
                    }
                    let (eltern, schluessel) = a.pointer.rsplit_once('/').unwrap();
                    let v = if a.multiple { json!([o.value]) } else { o.value.clone() };
                    t.pointer_mut(eltern).unwrap()[schluessel] = v;
                    let neu: Situation =
                        serde_json::from_value(t.clone()).unwrap_or_else(|e| panic!("{} {o:?}: {e}", n.code));
                    let m = plan(&p, &neu, false).unwrap().next;
                    assert_ne!(
                        m.map(|m| (m.code, m.person)),
                        Some((n.code, n.person)),
                        "{} {o:?}",
                        n.code
                    );
                    gesetzt.push(t);
                }
                assert!(!gesetzt.is_empty(), "{}", n.code);
                s = if letzte {
                    gesetzt.pop().unwrap()
                } else {
                    gesetzt.swap_remove(0)
                };
                gefragt += 1;
                assert!(gefragt < 60, "the questions never end");
            }
            assert!(gefragt >= 11, "{gefragt}");
        }
    }

    fn codes(v: &[Item]) -> Vec<&str> {
        v.iter().map(|i| i.code).collect()
    }

    /// Acceptance of #65 (kb werbungskosten-nach-berufsgruppe.md, groups 1 and 3; interview-merkmale-
    /// und-fragen.md, Merkmal 4): changing building sites are asked about Verpflegung and travel,
    /// Homeoffice is not next; an office worker is asked about Homeoffice next and gets Arbeitsmittel.
    #[test]
    fn building_site_travel_first_office_home_office() {
        let bau = worker(Workplace::None, JobGroup::ConstructionSite);
        let wk = codes(&bau.werbungskosten);
        assert_eq!(&wk[..2], ["travel_km", "per_diem"], "travel items first: {wk:?}");
        assert!(!wk.contains(&"commute"));
        let q = codes(&bau.questions);
        assert!(q.contains(&"absence_days") && q.contains(&"meals_provided"));
        assert!(!q.contains(&"home_days"));
        assert_ne!(bau.next.as_ref().map(|n| n.code), Some("home_office"));

        let buero = worker(Workplace::FirstPlace, JobGroup::Office);
        assert_eq!(buero.next.as_ref().map(|n| n.code), Some("home_office"));
        let wk = codes(&buero.werbungskosten);
        assert!(wk.contains(&"home_office_day_rate") && wk.contains(&"work_equipment") && wk.contains(&"commute"));
        assert!(codes(&buero.questions).contains(&"g1_home_days"));
        assert!(!wk.contains(&"per_diem"));
    }
}
