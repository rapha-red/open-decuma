//! The Veranlagung of a household in the order of R 2 EStR (kb
//! `einkommensteuer/ueberblick-und-veranlagung.md`, "Rechenschema nach R 2 EStR"), for the
//! Zusammenveranlagung and for each Person alone (kb `einkommensteuer/zusammenveranlagung.md`).
//! Input: the household's Angaben (`Haushalt`); output: both computations, the lines of the
//! Anlagen, Pflicht or Antrag with the Frist, and the open points the Angaben touch.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::abzuege::{self as ab, Guenstigerpruefung};
use crate::anlagen::{self as an, Massnahme};
use crate::kapital as kap;
use crate::{Fehlt, Offen, OffenArt, Parameter, cent, cent_ab, dec, euro_ab, offen, tarif};

const Z: Decimal = Decimal::ZERO;

// --- Angaben ----------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Veranlagungsart {
    /// One Person, or spouses who do not meet § 26 Abs. 1 EStG.
    Einzelveranlagung,
    Zusammenveranlagung,
    /// § 26a EStG: each spouse alone.
    EinzelveranlagungEhegatten,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Haushalt {
    pub jahr: i32,
    /// The household's choice; none: the statute's default (§ 26 Abs. 3 EStG).
    #[serde(default)]
    pub veranlagungsart: Option<Veranlagungsart>,
    /// Person A first (order of the form).
    pub personen: Vec<Person>,
    #[serde(default)]
    pub ehe: Option<Ehe>,
    #[serde(default)]
    pub kinder: Vec<Kind>,
    #[serde(default)]
    pub aufwendungen: Vec<Aufwand>,
    /// Übereinstimmender Antrag: joint costs half each under Einzelveranlagung (§ 26a Abs. 2 Satz 2).
    #[serde(default)]
    pub haelftig: bool,
    /// Under Einzelveranlagung of spouses: the share of the § 35a ceilings for Person A that both
    /// notified jointly (fraction); none: half each.
    #[serde(default)]
    pub aufteilung_35a_a: Option<Decimal>,
    #[serde(default)]
    pub mietobjekte: Vec<Mietobjekt>,
    /// Cases outside the scope the household answered with yes (keys of `AUSSERHALB`).
    #[serde(default)]
    pub ausserhalb: Vec<String>,
    /// The person's own entries on the lines of a topic Decuma does not compute (`NOT_COMPUTED`):
    /// they go into the Erklärung as entered and stay out of the estimate.
    #[serde(default)]
    pub own_entries: Vec<OwnEntry>,
}

/// An amount the person enters herself on a line of a topic Decuma does not compute yet.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OwnEntry {
    /// Key of the form (`EntryLine::form`).
    pub form: String,
    /// The line as printed: `19`, `26a`.
    pub line: String,
    pub amount: Decimal,
    /// The Person (index, A first).
    pub person: usize,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ehe {
    pub verheiratet_am: NaiveDate,
    #[serde(default)]
    pub dauernd_getrennt_seit: Option<NaiveDate>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Person {
    #[serde(default)]
    pub geburtsdatum: Option<NaiveDate>,
    /// Two-letter code of the Land of residence (BY, BW, ...).
    #[serde(default)]
    pub land: Option<String>,
    /// Member of a religious community that levies Kirchensteuer.
    #[serde(default)]
    pub kirchensteuerpflichtig: bool,
    #[serde(default)]
    pub lohn: Vec<Lohnsteuerbescheinigung>,
    #[serde(default)]
    pub wege: Option<Wege>,
    #[serde(default)]
    pub tage_zu_hause: i64,
    #[serde(default)]
    pub arbeitsmittel: Decimal,
    #[serde(default)]
    pub fortbildung: Decimal,
    #[serde(default)]
    pub kontofuehrung: Decimal,
    #[serde(default)]
    pub weitere_werbungskosten: Decimal,
    /// Gewerkschaftsbeiträge (§ 9 Abs. 1 Satz 3 Nr. 3 EStG).
    #[serde(default)]
    pub union_dues: Decimal,
    /// Own contributions besides the Lohnsteuerbescheinigung.
    #[serde(default)]
    pub vorsorge: Vorsorge,
    #[serde(default)]
    pub renten: Vec<Rente>,
    #[serde(default)]
    pub betriebe: Vec<Betrieb>,
    #[serde(default)]
    pub kirchensteuer_gezahlt: Decimal,
    #[serde(default)]
    pub kirchensteuer_erstattet: Decimal,
    /// Answer to the Rückfrage whether wages were drawn from more than one employer at the same
    /// time (asked when the certificates have no dates).
    #[serde(default)]
    pub zeitgleich_mehrere_arbeitgeber: Option<bool>,
    /// Lives with another adult who is no child of the household (§ 24b Abs. 3 EStG).
    #[serde(default)]
    pub haushaltsgemeinschaft: bool,
    /// Kapitalerträge: Steuerbescheinigungen, income abroad, Anträge of the Anlage KAP.
    #[serde(default)]
    pub kapital: kap::Kapital,
    /// Questions of her Angaben outside this engine (the home-office days shared with a Betrieb).
    #[serde(skip)]
    pub offen: Vec<Offen>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lohnsteuerbescheinigung {
    /// Nr. 3.
    pub bruttoarbeitslohn: Decimal,
    /// Nr. 4.
    #[serde(default)]
    pub lohnsteuer: Decimal,
    /// Nr. 5.
    #[serde(default)]
    pub solidaritaetszuschlag: Decimal,
    /// Nr. 6.
    #[serde(default)]
    pub kirchensteuer: Decimal,
    /// Nr. 17 and 18: employer payments that reduce the Entfernungspauschale.
    #[serde(default)]
    pub arbeitgeber_fahrten: Decimal,
    /// Nr. 22a.
    #[serde(default)]
    pub rv_arbeitgeber: Decimal,
    /// Nr. 23a.
    #[serde(default)]
    pub rv_arbeitnehmer: Decimal,
    /// Nr. 25.
    #[serde(default)]
    pub kv: Decimal,
    /// Nr. 26.
    #[serde(default)]
    pub pv: Decimal,
    /// Nr. 27.
    #[serde(default)]
    pub av: Decimal,
    #[serde(default)]
    pub von: Option<NaiveDate>,
    #[serde(default)]
    pub bis: Option<NaiveDate>,
    /// Steuerklasse of the deduction ("I" to "VI"), with Faktor.
    #[serde(default)]
    pub steuerklasse: Option<String>,
    #[serde(default)]
    pub faktor: bool,
    /// The employer added up the wages of earlier employments (§ 38 Abs. 3a Satz 7 EStG).
    #[serde(default)]
    pub zusammengerechnet: bool,
    /// A Freibetrag was entered for the Lohnsteuerabzug (§ 39a EStG).
    #[serde(default)]
    pub freibetrag: bool,
    /// The Teilbeträge der Vorsorgepauschale of the deduction, where stated (§ 46 Abs. 2 Nr. 3).
    #[serde(default)]
    pub vorsorgepauschale: Option<Decimal>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Wege {
    pub entfernung_km: i64,
    pub arbeitstage: i64,
    /// Own or provided Kraftwagen (no cap of 4.500 Euro).
    #[serde(default = "wahr")]
    pub kraftwagen: bool,
    #[serde(default)]
    pub ticketkosten: Decimal,
}

fn wahr() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vorsorge {
    #[serde(default)]
    pub basisrente: Decimal,
    /// Health insurance paid besides the Lohnsteuerbescheinigung (pensioner, self-employed).
    #[serde(default)]
    pub kv: Decimal,
    #[serde(default)]
    pub krankengeldanspruch: bool,
    #[serde(default)]
    pub pv: Decimal,
    /// Tax-free subsidies towards the health insurance (employer or pension fund); none: derived
    /// from wages or a gesetzliche Rente (§ 10 Abs. 4 Satz 2 EStG).
    #[serde(default)]
    pub zuschuss: Option<bool>,
    /// The Höchstbetrag of the Altersvorsorge is reduced (pension promise without own contributions).
    #[serde(default)]
    pub ohne_eigene_beitraege: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "art", rename_all = "snake_case", deny_unknown_fields)]
pub enum Rente {
    Basis(an::Basisrente),
    Privat { beginn: NaiveDate, jahresbetrag: Decimal },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Einkunftsart {
    Gewerbebetrieb,
    SelbstaendigeArbeit,
    NichtselbstaendigeArbeit,
    VermietungUndVerpachtung,
    SonstigeEinkuenfte,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Betrieb {
    pub bezeichnung: String,
    /// Recorded once per Betrieb; never decided by the software.
    #[serde(default)]
    pub einkunftsart: Option<Einkunftsart>,
    /// Profit or loss of the Gewinnermittlung (Anlage EÜR Zeile 97).
    pub gewinn: Decimal,
    #[serde(default)]
    pub hebesatz: Option<Decimal>,
    /// From the Bescheide, once recorded; they replace the own calculation.
    /// Hinzurechnungen or Kürzungen of the Gewerbesteuer apply (asked when no Bescheide exist).
    #[serde(default)]
    pub hinzurechnungen: Option<bool>,
    /// Gewerbeertrag of the Gewerbesteuererklärung, asked when Hinzurechnungen or Kürzungen apply.
    #[serde(default)]
    pub gewerbeertrag: Option<Decimal>,
    #[serde(default)]
    pub messbetrag_bescheid: Option<Decimal>,
    #[serde(default)]
    pub gewerbesteuer_bescheid: Option<Decimal>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Kind {
    #[serde(default)]
    pub geburtsdatum: Option<NaiveDate>,
    /// Months with Kindergeldanspruch in the year.
    #[serde(default = "zwoelf")]
    pub monate: i64,
    /// Child of both spouses.
    #[serde(default = "wahr")]
    pub zu_beiden: bool,
    #[serde(default = "wahr")]
    pub im_haushalt: bool,
    /// A transfer of the Freibeträge was applied for (§ 32 Abs. 6 Satz 6 ff. EStG).
    #[serde(default)]
    pub uebertragung: bool,
}

fn zwoelf() -> i64 {
    12
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AufwandArt {
    Kinderbetreuung,
    Spende,
    Krankheitskosten,
    Handwerker,
    HaushaltsnaheDienstleistung,
    Minijob,
    SonstigeVorsorge,
}

/// Who bore a cost: Person 0 or 1, or both together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Traeger {
    A,
    B,
    Gemeinsam,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Aufwand {
    pub art: AufwandArt,
    pub betrag: Decimal,
    #[serde(default = "gemeinsam")]
    pub getragen: Traeger,
    /// Invoice and payment to the provider's account (needed by § 10 Abs. 1 Nr. 5, § 35a Abs. 5).
    #[serde(default = "wahr")]
    pub ueberweisung: bool,
    /// The child a Kinderbetreuung is for (index into `kinder`).
    #[serde(default)]
    pub kind: Option<usize>,
    /// Spende: who received it; decides the line of the Anlage Sonderausgaben.
    #[serde(default)]
    pub recipient: Option<DonationRecipient>,
    /// Weitere sonstige Vorsorgeaufwendungen: the kind of insurance; decides the line of the Anlage
    /// Vorsorgeaufwand.
    #[serde(default)]
    pub insurance: Option<InsuranceKind>,
}

/// Recipient of a Spende or Mitgliedsbeitrag (Anlage Sonderausgaben 2025, lines 5 to 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DonationRecipient {
    /// Steuerbegünstigte Zwecke, recipient in Germany.
    Germany,
    /// Steuerbegünstigte Zwecke, recipient in another EU or EEA state.
    EuEea,
    /// Politische Partei (§§ 34g, 10b EStG).
    PoliticalParty,
    /// Unabhängige Wählervereinigung (§ 34g EStG).
    VotersAssociation,
}

/// Kind of a further insurance (Anlage Vorsorgeaufwand 2025, lines 44 to 48).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InsuranceKind {
    /// Versicherung gegen Arbeitslosigkeit (not on the Lohnsteuerbescheinigung).
    Unemployment,
    /// Freiwillige eigenständige Erwerbs- und Berufsunfähigkeitsversicherung.
    Disability,
    /// Unfall- und Haftpflichtversicherung, Risikoversicherung nur für den Todesfall.
    AccidentLiabilityRisk,
    /// Rentenversicherung mit Kapitalwahlrecht or Kapitallebensversicherung, started before 2005.
    PensionWithCapitalOptionBefore2005,
    /// Rentenversicherung ohne Kapitalwahlrecht, started before 2005.
    PensionBefore2005,
}

fn gemeinsam() -> Traeger {
    Traeger::Gemeinsam
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mietobjekt {
    pub bezeichnung: String,
    pub fertigstellung: i32,
    /// Übergang von Besitz, Nutzen und Lasten.
    pub uebergang: NaiveDate,
    #[serde(default)]
    pub vermietung_ende: Option<NaiveDate>,
    /// Acquisition cost of the building (the Gebäudeanteil, from the contract or the BMF Arbeitshilfe).
    pub gebaeudeanteil: Decimal,
    /// Vorsteuer is deductible (letting subject to Umsatzsteuer): Herstellungskosten count net.
    #[serde(default)]
    pub vorsteuerabzug: bool,
    /// Share of Person A in percent; the rest is Person B's.
    pub anteil_a_prozent: Decimal,
    #[serde(default)]
    pub miete: Decimal,
    #[serde(default)]
    pub umlagen: Decimal,
    /// Settlement of the previous year: payment of the tenant plus, refund to the tenant minus.
    #[serde(default)]
    pub nachzahlung: Decimal,
    #[serde(default)]
    pub zinsen: Decimal,
    #[serde(default)]
    pub erhaltung: Vec<Erhaltung>,
    #[serde(default)]
    pub umgelegte_kosten: Decimal,
    #[serde(default)]
    pub nicht_umgelegte_kosten: Decimal,
    #[serde(default)]
    pub sonstige_kosten: Decimal,
    #[serde(default)]
    pub fahrten: Option<Fahrten>,
    /// Monthly agreed and local rent, when the rent may lie below the local rent.
    #[serde(default)]
    pub vergleichsmiete: Option<Vergleichsmiete>,
}

// No deny_unknown_fields: serde does not support it together with flatten.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Erhaltung {
    #[serde(flatten)]
    pub massnahme: Massnahme,
    /// Year of payment.
    pub bezahlt: i32,
    /// § 82b EStDV: spread over 2 to 5 years; none: in the year of payment.
    #[serde(default)]
    pub verteilung_jahre: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Fahrten {
    pub anzahl: i64,
    pub einfache_km: i64,
    #[serde(default)]
    pub regelmaessig: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vergleichsmiete {
    pub miete: Decimal,
    pub umlagen: Decimal,
    pub ortsuebliche_kaltmiete: Decimal,
    pub umlagefaehige_kosten: Decimal,
}

// --- Open points the Angaben can touch ----------------------------------------------------------

pub const AUSSERHALB: &[(&str, &str)] = &[
    (
        "kapitalertraege",
        "Andere Kapitalerträge: Fonds im Ausland, Erträge im Inland ohne Steuerabzug, Prozess- und Verzugszinsen",
    ),
    (
        "lohnersatzleistungen",
        "Lohnersatzleistungen wie Elterngeld, Krankengeld oder Arbeitslosengeld",
    ),
    ("versorgungsbezuege", "Pensionen und andere Versorgungsbezüge"),
    (
        "betriebsrente_riester",
        "Betriebsrenten, Riester-Renten und Renten aus dem Ausland",
    ),
    (
        "behinderung_unterhalt",
        "Pauschbeträge für Menschen mit Behinderung oder Pflege und Unterhalt an Angehörige",
    ),
    ("verlustabzug", "Verluste aus anderen Jahren"),
    ("ausland", "Einkünfte oder Wohnsitz im Ausland"),
    (
        "veraeusserung",
        "Verkauf von Grundstücken, Wertpapieren oder eines Betriebs",
    ),
    (
        "beteiligung",
        "Beteiligungen an Personengesellschaften, Land- und Forstwirtschaft",
    ),
    (
        "ferienwohnung",
        "Ferienwohnungen, Untervermietung und Grundstücksgemeinschaften",
    ),
    ("energetisch", "Energetische Maßnahmen am selbst genutzten Haus"),
];

/// A line that takes the person's own entry for a topic Decuma does not compute yet.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct EntryLine {
    /// Key of the form in the values of the Erklärung: `kap`, `n`, `est1a`, `rav`.
    pub form: &'static str,
    /// The line as printed: `19`, `26a`.
    pub line: &'static str,
    /// The wording of the line on the form.
    pub label: &'static str,
    /// The line takes a negative amount (a loss or a refund).
    pub negative: bool,
}

// Forms and lines from kb `einkommensteuer/interview-merkmale-und-fragen.md`, `anlage-kap.md`
// (Ergebnis, Zeilen), `anlage-r-renten.md` (R-AV/bAV) and `anlage-s-g-aus-euer.md`; the wording of
// single lines from the Jahresdokumentation E10 2025. A topic whose lines are not named takes no own
// entry yet.
/// A topic Decuma does not compute yet: the form and lines where it goes, the next step, and the
/// lines that take the person's own entry.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct NotComputed {
    /// Key of `AUSSERHALB`.
    pub topic: &'static str,
    /// The forms as printed.
    pub form: &'static str,
    /// The lines in words; empty where they are not named.
    pub lines: &'static str,
    pub next_step: &'static str,
    pub next_step_en: &'static str,
    pub entry_lines: &'static [EntryLine],
}

const fn el(form: &'static str, line: &'static str, label: &'static str, negative: bool) -> EntryLine {
    EntryLine {
        form,
        line,
        label,
        negative,
    }
}

pub const NOT_COMPUTED: &[NotComputed] = &[
    NotComputed {
        topic: "kapitalertraege",
        form: "Anlage KAP",
        lines: "17 bis 26a, 41",
        next_step: "Das rechnet Decuma noch nicht. Trag es in Anlage KAP, Zeilen 18 bis 26a, ein: Erträge im Inland ohne Steuerabzug, Prozess- und Verzugszinsen. Dazu kommen der verbrauchte Sparer-Pauschbetrag in Zeile 17 und ausländische Steuern in Zeile 41. Fonds im Ausland gehören in die Anlage KAP-INV. Steuerbescheinigungen und Zinsen, Dividenden und Verkäufe bei einem Broker im Ausland rechnet Decuma: trag sie unter Kapitalvermögen ein.",
        next_step_en: "Decuma does not compute this yet. Enter it in Anlage KAP, lines 18 to 26a: income in Germany without tax withheld, interest on court awards and late payment. Add the Sparer-Pauschbetrag used in line 17 and foreign taxes in line 41. Funds held abroad belong in Anlage KAP-INV. Decuma computes Steuerbescheinigungen and interest, dividends and sales at a broker abroad: enter them under Kapitalvermögen.",
        entry_lines: &[
            el(
                "kap",
                "17",
                "In Anspruch genommener Sparer-Pauschbetrag auf die in der Anlage KAP nicht erklärten Kapitalerträge",
                false,
            ),
            el(
                "kap",
                "18",
                "Inländische Kapitalerträge ohne Steuerabzug (ohne Zeilen 26 und 26a)",
                true,
            ),
            el(
                "kap",
                "19",
                "Ausländische Kapitalerträge ohne inländischen Steuerabzug (ohne Zeilen 26a und 52)",
                true,
            ),
            el(
                "kap",
                "20",
                "In den Zeilen 18 und 19 enthaltene Gewinne aus Aktienveräußerungen",
                false,
            ),
            el(
                "kap",
                "22",
                "In den Zeilen 18 und 19 enthaltene Verluste ohne Verluste aus der Veräußerung von Aktien",
                false,
            ),
            el(
                "kap",
                "23",
                "In den Zeilen 18 und 19 enthaltene Verluste aus der Veräußerung von Aktien",
                false,
            ),
            el(
                "kap",
                "26",
                "Zinsen, die vom Finanzamt für Steuererstattungen gezahlt wurden",
                false,
            ),
            // Jahresdokumentation E10 2025, "KAP - Felder", E1902602, Vordruckzeile 26a. A line with a
            // letter names itself: the values of the Erklärung number lines with digits only.
            el("kap", "26a", "Prozess- und Verzugszinsen", false),
            el(
                "kap",
                "41",
                "Anrechenbare noch nicht angerechnete ausländische Steuern",
                true,
            ),
        ],
    },
    NotComputed {
        topic: "lohnersatzleistungen",
        form: "Hauptvordruck, Anlage N",
        lines: "Hauptvordruck Zeile 35, Anlage N Zeile 20",
        next_step: "Das rechnet Decuma noch nicht. Trag Leistungen wie Elterngeld, Krankengeld oder Arbeitslosengeld im Hauptvordruck, Zeile 35, ein, Kurzarbeitergeld laut Lohnsteuerbescheinigung in Anlage N, Zeile 20.",
        next_step_en: "Decuma does not compute this yet. Enter benefits such as Elterngeld, Krankengeld or Arbeitslosengeld in the Hauptvordruck, line 35, and Kurzarbeitergeld from the Lohnsteuerbescheinigung in Anlage N, line 20.",
        entry_lines: &[
            el(
                "est1a",
                "35",
                "Einkommensersatzleistungen, die dem Progressionsvorbehalt unterliegen, z. B. Arbeitslosengeld, Elterngeld, Krankengeld",
                false,
            ),
            el(
                "n",
                "20",
                "Kurzarbeitergeld, Zuschuss zum Mutterschaftsgeld und andere Leistungen laut Nr. 15 der Lohnsteuerbescheinigung",
                false,
            ),
        ],
    },
    NotComputed {
        topic: "versorgungsbezuege",
        form: "Anlage N",
        lines: "4 bis 17",
        next_step: "Das rechnet Decuma noch nicht. Trag die Versorgungsbezüge laut Lohnsteuerbescheinigung in Anlage N, Zeilen 11 bis 16, ein.",
        next_step_en: "Decuma does not compute this yet. Enter the Versorgungsbezüge from the Lohnsteuerbescheinigung in Anlage N, lines 11 to 16.",
        entry_lines: &[
            el(
                "n",
                "11",
                "Steuerbegünstigte Versorgungsbezüge laut Nr. 8 der Lohnsteuerbescheinigung (im Bruttoarbeitslohn laut Zeile 5 enthalten)",
                false,
            ),
            el(
                "n",
                "12",
                "Bemessungsgrundlage für den Versorgungsfreibetrag laut Nr. 29 der Lohnsteuerbescheinigung",
                false,
            ),
            el(
                "n",
                "15",
                "Sterbegeld, Kapitalauszahlungen, Abfindungen und Nachzahlungen von Versorgungsbezügen laut Nr. 32 der Lohnsteuerbescheinigung",
                false,
            ),
            el(
                "n",
                "16",
                "Versorgungsbezüge für mehrere Kalenderjahre laut Nr. 9 der Lohnsteuerbescheinigung",
                false,
            ),
        ],
    },
    NotComputed {
        topic: "betriebsrente_riester",
        form: "Anlage R-AV/bAV, Anlage R-AUS",
        lines: "Anlage R-AV/bAV Zeilen 4 bis 26",
        next_step: "Das rechnet Decuma noch nicht. Trag die Beträge der Leistungsmitteilung in Anlage R-AV/bAV ein; Renten aus dem Ausland gehören in die Anlage R-AUS.",
        next_step_en: "Decuma does not compute this yet. Enter the amounts of the Leistungsmitteilung in Anlage R-AV/bAV; pensions from abroad belong in Anlage R-AUS.",
        entry_lines: &[
            el(
                "rav",
                "4",
                "Leistungen aus einem Altersvorsorgevertrag, einem Pensionsfonds, einer Pensionskasse oder aus einer Direktversicherung laut Nummer 1 der Leistungsmitteilung",
                false,
            ),
            el(
                "rav",
                "9",
                "Leistungen zur Abfindung einer Kleinbetragsrente laut Nummer 3 der Leistungsmitteilung",
                false,
            ),
            el(
                "rav",
                "26",
                "Nachzahlungen für mehrere vorangegangene Jahre laut Nummer 11 der Leistungsmitteilung",
                false,
            ),
        ],
    },
    NotComputed {
        topic: "behinderung_unterhalt",
        form: "Anlage Außergewöhnliche Belastungen, Anlage Unterhalt",
        lines: "Anlage Außergewöhnliche Belastungen Zeilen 4 bis 22",
        next_step: "Das rechnet Decuma noch nicht. Trag Behinderung und Pflege in Mein ELSTER in die Anlage Außergewöhnliche Belastungen, Zeilen 4 bis 22, ein und Unterhalt in die Anlage Unterhalt.",
        next_step_en: "Decuma does not compute this yet. Enter disability and care in Mein ELSTER in Anlage Außergewöhnliche Belastungen, lines 4 to 22, and maintenance in Anlage Unterhalt.",
        entry_lines: &[],
    },
    NotComputed {
        topic: "verlustabzug",
        form: "Anlage Sonstiges",
        lines: "",
        next_step: "Das rechnet Decuma noch nicht. Trag den Verlustabzug in Mein ELSTER in die Anlage Sonstiges ein.",
        next_step_en: "Decuma does not compute this yet. Enter the loss deduction in Mein ELSTER in Anlage Sonstiges.",
        entry_lines: &[],
    },
    NotComputed {
        topic: "ausland",
        form: "Anlage N, Anlage N-AUS, Anlage AUS",
        lines: "Anlage N Zeilen 21 bis 24",
        next_step: "Das rechnet Decuma noch nicht. Trag steuerfreien Arbeitslohn aus dem Ausland in Anlage N, Zeilen 21 bis 23, ein; je Staat gehört eine Anlage N-AUS dazu, ausländische Einkünfte gehören in die Anlage AUS.",
        next_step_en: "Decuma does not compute this yet. Enter tax-free wages from abroad in Anlage N, lines 21 to 23; each state needs an Anlage N-AUS, foreign income belongs in Anlage AUS.",
        entry_lines: &[
            el(
                "n",
                "21",
                "Steuerfreier Arbeitslohn nach Doppelbesteuerungsabkommen oder sonstigen zwischenstaatlichen Übereinkommen",
                false,
            ),
            el(
                "n",
                "22",
                "Steuerfreier Arbeitslohn nach Auslandstätigkeitserlass",
                false,
            ),
            el(
                "n",
                "23",
                "Steuerfreie Einkünfte (besondere Lohnbestandteile) nach Doppelbesteuerungsabkommen, zwischenstaatlichen Übereinkommen oder Auslandstätigkeitserlass",
                false,
            ),
        ],
    },
    NotComputed {
        topic: "veraeusserung",
        form: "Anlage SO, Anlage G, Anlage S",
        lines: "Anlage G Zeilen 58 bis 98, Anlage S Zeilen 32 bis 55",
        next_step: "Das rechnet Decuma noch nicht. Trag den Verkauf eines Grundstücks oder von Kryptowerten in Mein ELSTER in die Anlage SO ein, den Verkauf eines Betriebs in die Anlage G oder S.",
        next_step_en: "Decuma does not compute this yet. Enter the sale of land or crypto assets in Mein ELSTER in Anlage SO, the sale of a Betrieb in Anlage G or S.",
        entry_lines: &[],
    },
    NotComputed {
        topic: "beteiligung",
        form: "Anlage G, Anlage S, Anlage KAP, Anlage L",
        lines: "Anlage G Zeilen 14 bis 16, Anlage S Zeilen 13 bis 16, Anlage KAP Zeilen 31 bis 32f",
        next_step: "Das rechnet Decuma noch nicht. Trag die Beteiligung in Mein ELSTER ein, mit den Werten der gesonderten und einheitlichen Feststellung.",
        next_step_en: "Decuma does not compute this yet. Enter the participation in Mein ELSTER, with the values of the separate and uniform determination.",
        entry_lines: &[],
    },
    NotComputed {
        topic: "ferienwohnung",
        form: "Anlage V-FeWo, Anlage V-Sonstige",
        lines: "",
        next_step: "Das rechnet Decuma noch nicht. Trag es in Mein ELSTER in die Anlage V-FeWo oder V-Sonstige ein.",
        next_step_en: "Decuma does not compute this yet. Enter it in Mein ELSTER in Anlage V-FeWo or V-Sonstige.",
        entry_lines: &[],
    },
    NotComputed {
        topic: "energetisch",
        form: "Anlage Energetische Maßnahmen",
        lines: "",
        next_step: "Das rechnet Decuma noch nicht. Trag es in Mein ELSTER in die Anlage Energetische Maßnahmen ein, mit der Bescheinigung des Fachunternehmens.",
        next_step_en: "Decuma does not compute this yet. Enter it in Mein ELSTER in Anlage Energetische Maßnahmen, with the certificate of the specialist company.",
        entry_lines: &[],
    },
];

/// Whether a topic is not computed for the household: answered with yes, or for the Kapitalerträge a
/// partial sale from several purchase lots abroad (kb anlage-kap.md, "Rückfrage statt Rechnung").
pub fn topic_not_computed(h: &Haushalt, topic: &str) -> bool {
    h.ausserhalb.iter().any(|a| a == topic)
        || (topic == "kapitalertraege"
            && h.personen
                .iter()
                .flat_map(|p| &p.kapital.foreign)
                .any(|f| f.teilverkauf_aus_mehreren_kaufposten))
}

/// The topic a line belongs to, and the line.
pub fn entry_line(form: &str, line: &str) -> Option<(&'static NotComputed, &'static EntryLine)> {
    NOT_COMPUTED.iter().find_map(|n| {
        n.entry_lines
            .iter()
            .find(|l| l.form == form && l.line == line)
            .map(|l| (n, l))
    })
}

// --- Topics that depend on the case: flagged where the Angabe touches them, never decided --------
// The Angabe is computed as entered (OffenArt::Fachlich withholds nothing). Texts follow the trust
// rule: what depends on the case, that the program does not decide it, the next step.

const fn fachlich(code: &'static str, de: &'static str, en: &'static str) -> Offen {
    offen(code, OffenArt::Fachlich, de, en)
}
pub const ERSTE_TAETIGKEITSSTAETTE: Offen = fachlich(
    "erste_taetigkeitsstaette",
    "Die Entfernungspauschale gilt für den Weg zur ersten Tätigkeitsstätte. Welche das ist, hängt von deinem Fall ab. Decuma entscheidet das nicht; gerechnet ist mit deinen Angaben. Nächster Schritt: Lies in der Anleitung zur Anlage N nach, wie sie bestimmt wird.",
    "The commuting allowance applies to the way to the first place of work. Which place that is depends on your case. Decuma does not decide this; computed as you entered it. Next step: read in the instructions for Anlage N how it is determined.",
);
pub const ARBEITSZIMMER: Offen = fachlich(
    "arbeitszimmer",
    "Für Tage zu Hause und für ein Arbeitszimmer gelten verschiedene Regeln, beides zusammen für dieselbe Wohnung gibt es nicht. Ob ein Arbeitszimmer abziehbar ist, hängt von deinem Fall ab. Decuma entscheidet das nicht; gerechnet ist mit deinen Angaben. Nächster Schritt: Kläre es mit dem Finanzamt, bevor du abgibst.",
    "Days at home and a home office follow different rules, and not both for the same flat. Whether a home office is deductible depends on your case. Decuma does not decide this; computed as you entered it. Next step: settle it with the tax office before you file.",
);
pub const DOPPELTE_HAUSHALTSFUEHRUNG: Offen = fachlich(
    "doppelte_haushaltsfuehrung",
    "Unter den weiteren Werbungskosten können Kosten einer doppelten Haushaltsführung stehen. Ob ein eigener Hausstand und ein beruflicher Anlass vorliegen, hängt von deinem Fall ab. Decuma entscheidet das nicht; gerechnet ist mit deinen Angaben. Nächster Schritt: Kläre es mit dem Finanzamt, bevor du abgibst.",
    "The further Werbungskosten may include the costs of a second household. Whether you keep your own household and the reason is professional depends on your case. Decuma does not decide this; computed as you entered it. Next step: settle it with the tax office before you file.",
);
pub const AGB: Offen = fachlich(
    "aussergewoehnliche_belastungen",
    "Ob Krankheitskosten als außergewöhnliche Belastung zählen, hängt von deinem Fall ab. Decuma entscheidet das nicht; gerechnet ist mit deinen Angaben und der zumutbaren Belastung. Nächster Schritt: Halte die Belege bereit und kläre Zweifel mit dem Finanzamt.",
    "Whether medical costs count as extraordinary burdens depends on your case. Decuma does not decide this; computed as you entered it, after the reasonable burden. Next step: keep the receipts ready and settle doubts with the tax office.",
);
pub const KAUFPREISAUFTEILUNG: Offen = fachlich(
    "kaufpreisaufteilung",
    "Die Aufteilung des Kaufpreises in Gebäude und Grund und Boden bestimmt die Abschreibung. Ob sie die Wertverhältnisse trifft, hängt von deinem Fall ab. Decuma entscheidet das nicht; gerechnet ist mit dem Gebäudeanteil, den du eingetragen hast. Nächster Schritt: Vergleiche ihn mit der Aufteilung im Kaufvertrag oder mit der Arbeitshilfe des Bundesfinanzministeriums.",
    "The split of the purchase price into building and land decides the depreciation. Whether it reflects the values depends on your case. Decuma does not decide this; computed with the building share you entered. Next step: compare it with the split in the purchase contract or with the worksheet of the Federal Ministry of Finance.",
);
pub const ERHALTUNG_HERSTELLUNG: Offen = fachlich(
    "erhaltung_oder_herstellung",
    "Ob eine Maßnahme an der Wohnung Erhaltungsaufwand oder Herstellungsaufwand ist, hängt von deinem Fall ab. Decuma entscheidet das nicht; gerechnet ist mit der Einordnung, die du eingetragen hast, und der Grenze für Maßnahmen kurz nach dem Kauf. Nächster Schritt: Kläre Zweifel mit dem Finanzamt.",
    "Whether a measure on the flat is maintenance or construction cost depends on your case. Decuma does not decide this; computed with the classification you entered and the limit for measures soon after the purchase. Next step: settle doubts with the tax office.",
);
pub const FREIER_BERUF_GEWERBE: Offen = fachlich(
    "freier_beruf_oder_gewerbe",
    "Du hast die Einkunftsart eines Betriebs angegeben. Ob eine Tätigkeit ein freier Beruf oder ein Gewerbe ist, hängt von deinem Fall ab. Decuma entscheidet das nicht; gerechnet ist mit deiner Angabe. Nächster Schritt: Kläre es mit dem Finanzamt, bevor du abgibst.",
    "You entered the type of income of a Betrieb. Whether an activity is a liberal profession or a trade depends on your case. Decuma does not decide this; computed with your entry. Next step: settle it with the tax office before you file.",
);
pub const NEBENBETRIEB_VERLUST: Offen = fachlich(
    "nebenbetrieb_verlust",
    "Ein Betrieb hat einen Verlust. Ob er steuerlich anerkannt wird, hängt von deinem Fall ab, besonders wenn der Verlust mehrere Jahre anhält. Decuma entscheidet das nicht; gerechnet ist mit deinen Angaben. Nächster Schritt: Kläre es mit dem Finanzamt, bevor du abgibst.",
    "A Betrieb shows a loss. Whether it is recognised depends on your case, especially when the loss lasts several years. Decuma does not decide this; computed as you entered it. Next step: settle it with the tax office before you file.",
);
pub const DAUERNDES_GETRENNTLEBEN: Offen = fachlich(
    "dauerndes_getrenntleben",
    "Du hast ein Datum des dauernden Getrenntlebens eingetragen. Ob die Ehegatten dauernd getrennt leben, hängt von deinem Fall ab; ein nur vorübergehendes Getrenntleben, etwa wegen auswärtiger Arbeit, zählt nicht. Decuma entscheidet das nicht; gerechnet ist mit deiner Angabe. Nächster Schritt: Kläre es mit dem Finanzamt, bevor du abgibst.",
    "You entered a date of permanent separation. Whether the spouses live permanently apart depends on your case; a merely temporary separation, for example for work away from home, does not count. Decuma does not decide this; computed with your entry. Next step: settle it with the tax office before you file.",
);

/// The flags the household's Angaben touch (kb sections "Zur fachlichen Beurteilung markieren").
pub fn fachliche_punkte(h: &Haushalt) -> Vec<Offen> {
    let mut v = vec![];
    if h.ehe.as_ref().is_some_and(|e| e.dauernd_getrennt_seit.is_some()) {
        v.push(DAUERNDES_GETRENNTLEBEN);
    }
    for (pi, p) in h.personen.iter().enumerate() {
        if p.wege.is_some() {
            v.push(ERSTE_TAETIGKEITSSTAETTE.fuer(pi));
        }
        if p.tage_zu_hause > 0 || p.weitere_werbungskosten > Z {
            v.push(ARBEITSZIMMER.fuer(pi));
        }
        if p.weitere_werbungskosten > Z {
            v.push(DOPPELTE_HAUSHALTSFUEHRUNG.fuer(pi));
        }
        for b in &p.betriebe {
            if b.einkunftsart.is_some() {
                v.push(FREIER_BERUF_GEWERBE.fuer(pi));
            }
            if b.gewinn < Z {
                v.push(NEBENBETRIEB_VERLUST.fuer(pi));
            }
        }
    }
    if h.aufwendungen.iter().any(|a| a.art == AufwandArt::Krankheitskosten) {
        v.push(AGB);
    }
    if !h.mietobjekte.is_empty() {
        v.push(KAUFPREISAUFTEILUNG);
    }
    if h.mietobjekte.iter().any(|m| !m.erhaltung.is_empty()) {
        v.push(ERHALTUNG_HERSTELLUNG);
    }
    v
}

pub const AUSSERHALB_UMFANG: Offen = offen(
    "ausserhalb_des_umfangs",
    OffenArt::NotComputed,
    "Deine Angaben enthalten etwas, das Decuma noch nicht rechnet. Die Schätzung lässt es aus; was du dafür selbst einträgst, geht so in die Erklärung.",
    "Your entries contain something Decuma does not compute yet. The estimate leaves it out; what you enter for it yourself goes into the return as entered.",
);
pub const EINKUNFTSART_FEHLT: Offen = offen(
    "einkunftsart_fehlt",
    OffenArt::Freigabe,
    "Für einen Betrieb fehlt die Einkunftsart (Gewerbebetrieb oder selbständige Arbeit). Trage sie beim Betrieb ein.",
    "A Betrieb has no Einkunftsart (Gewerbebetrieb or selbständige Arbeit). Enter it on the Betrieb.",
);
pub const HEBESATZ_FEHLT: Offen = offen(
    "hebesatz_fehlt",
    OffenArt::Freigabe,
    "Für den Gewerbebetrieb fehlt der Hebesatz der Gemeinde; ohne ihn fehlen die Angaben zur Anrechnung der Gewerbesteuer. Trage ihn beim Betrieb ein.",
    "The Gewerbebetrieb has no Hebesatz of its municipality; without it the entries for the Gewerbesteuer credit are missing. Enter it on the Betrieb.",
);
pub const GUENSTIGER_MEHRERE: Offen = offen(
    "guenstigerpruefung_mehrere_kinder",
    OffenArt::Schaetzung,
    "Mit mehreren Kindern prüft das Finanzamt Kindergeld und Freibeträge für jedes Kind einzeln; die Schätzung prüft alle Kinder zusammen.",
    "With several children the tax office compares Kindergeld and allowances child by child; the estimate compares them for all children together.",
);
pub const UEBERTRAGUNG: Offen = offen(
    "freibetraege_uebertragung",
    OffenArt::Freigabe,
    "Für ein Kind ist eine Übertragung der Freibeträge beantragt. Das rechnet das Programm nicht; trage sie in Mein ELSTER ein.",
    "A transfer of the child allowances was applied for. The program does not compute it; enter it in Mein ELSTER.",
);
pub const HOECHSTBETRAG_35_KINDER: Offen = offen(
    "hoechstbetrag_35_kinder",
    OffenArt::Schaetzung,
    "Die Anrechnung der Gewerbesteuer ist durch den Anteil der gewerblichen Einkünfte begrenzt, und es gibt Kinder; das Finanzamt kann Kindergeld und Freibeträge dann anders gegeneinander abwägen.",
    "The Gewerbesteuer credit is limited and there are children; the tax office may weigh Kindergeld and allowances differently then.",
);
pub const HAERTEAUSGLEICH: Offen = offen(
    "haerteausgleich",
    OffenArt::Schaetzung,
    "Deine Einkünfte neben dem Arbeitslohn liegen zwischen 410 und 820 Euro; das Finanzamt mildert ihre Besteuerung. Die Schätzung rechnet sie voll.",
    "Your income besides wages lies between 410 and 820 euros; the tax office taxes it partly. The estimate counts it in full.",
);
pub const ALTERSENTLASTUNG: Offen = offen(
    "altersentlastungsbetrag",
    OffenArt::Schaetzung,
    "Du warst zu Beginn des Jahres mindestens 64 und hast Einkünfte außer Renten; das Finanzamt zieht davon einen Altersentlastungsbetrag ab. Die Schätzung rechnet ohne ihn.",
    "You were 64 or older at the start of the year and have income besides pensions; the tax office deducts an old-age relief amount from it. The estimate leaves it out.",
);
pub const KIRCHENSTEUER_VERSCHIEDEN: Offen = offen(
    "kirchensteuer_verschieden",
    OffenArt::Schaetzung,
    "Nur eine Person gehört einer Kirchensteuer erhebenden Religionsgemeinschaft an; die Kirchensteuer setzt das Finanzamt nach dem Recht des Landes fest. Die Schätzung nennt sie nicht.",
    "Only one person belongs to a church that levies church tax; the tax office sets it by the law of the Land. The estimate leaves it out.",
);
pub const ALTERSVORSORGE_GEKUERZT: Offen = offen(
    "altersvorsorge_gekuerzt",
    OffenArt::Freigabe,
    "Du erwirbst eine Altersversorgung ohne eigene Beiträge; der Höchstbetrag der Altersvorsorge wird dann gekürzt. Trage die Beiträge in Mein ELSTER ein.",
    "You acquire a pension without own contributions; the maximum for retirement contributions is reduced. Enter the contributions in Mein ELSTER.",
);
pub const VERLUST: Offen = offen(
    "verlust_uebrig",
    OffenArt::Freigabe,
    "Die Summe deiner Einkünfte ist negativ. Der Rest wird in andere Jahre übertragen; das rechnet das Programm nicht.",
    "The sum of your income is negative. The rest is carried to other years; the program does not compute that.",
);
pub const PFLICHT_NR3: Offen = offen(
    "pflicht_nicht_bestimmbar",
    OffenArt::Schaetzung,
    "Ob eine Erklärung Pflicht ist, hängt hier an der Vorsorgepauschale des Lohnsteuerabzugs. Die Frist ist vorsichtshalber die der Pflichterklärung.",
    "Whether a return is mandatory depends here on the provision for pension and health insurance in the payroll deduction; the deadline shown is the earlier one.",
);
pub const MEHRERE_ARBEITGEBER: Offen = offen(
    "mehrere_arbeitgeber_zeitgleich",
    OffenArt::Rueckfrage,
    "Hast du 2025 zeitgleich von mehr als einem Arbeitgeber Arbeitslohn bezogen?",
    "Did you draw wages from more than one employer at the same time in 2025?",
);
pub const VORSORGE_ZUSCHUSS_FRAGE: Offen = offen(
    "vorsorge_zuschuss_frage",
    OffenArt::Rueckfrage,
    "Bekommst du einen Zuschuss zur Krankenversicherung (zum Beispiel von der Rentenversicherung) oder trägt jemand einen Teil deiner Beiträge? Davon hängt ab, wie viel der weiteren Versicherungsbeiträge zählt.",
    "Do you receive a subsidy towards your health insurance (for example from the pension insurance), or does someone carry part of the contributions? How much of the further insurance counts depends on it.",
);
pub const KINDERBETREUUNG_ALTER: Offen = offen(
    "kinderbetreuung_alter",
    OffenArt::Rueckfrage,
    "Kinderbetreuungskosten zählen für ein Kind unter 14 Jahren oder ein Kind mit einer vor dem 25. Lebensjahr eingetretenen Behinderung. Das Kind ist im Jahr 14 geworden oder älter: Gib an, welche Kosten bis zum 14. Geburtstag angefallen sind oder ob eine Behinderung vorliegt.",
    "Childcare counts for a child under 14 or with a disability that began before 25. The child turned 14 or is older: state the costs up to the 14th birthday or whether a disability applies.",
);
pub const KINDERBETREUUNG_OHNE_KIND: Offen = offen(
    "kinderbetreuung_ohne_kind",
    OffenArt::Rueckfrage,
    "Für Kinderbetreuungskosten fehlt das Kind, für das sie bezahlt wurden. Ordne die Kosten einem Kind zu.",
    "Childcare costs have no child they were paid for. Assign the costs to a child.",
);
pub const HEBESATZ_UNTER_MINDEST: Offen = offen(
    "hebesatz_unter_mindesthebesatz",
    OffenArt::Freigabe,
    "Der Hebesatz liegt unter dem Mindesthebesatz von 200 Prozent; prüfe ihn im Bescheid der Gemeinde.",
    "The Hebesatz is below the minimum of 200 percent; check it in the municipality's notice.",
);
pub const ZUSAMMEN_NICHT_MOEGLICH: Offen = offen(
    "zusammenveranlagung_nicht_moeglich",
    OffenArt::Freigabe,
    "Die Zusammenveranlagung setzt eine Ehe voraus, in der die Ehegatten nicht das ganze Jahr dauernd getrennt lebten.",
    "Joint assessment needs a marriage in which the spouses did not live permanently apart for the whole year.",
);

// --- Result ------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Einkuenfte {
    pub nichtselbstaendig: Decimal,
    pub werbungskosten_n: Decimal,
    pub selbstaendig: Decimal,
    pub gewerbe: Decimal,
    pub vermietung: Decimal,
    pub sonstige: Decimal,
    /// Einkünfte aus Kapitalvermögen in the tariff: only when the Günstigerprüfung applies them
    /// (§ 32d Abs. 6 EStG); else they stay outside the Summe der Einkünfte (§ 2 Abs. 5b EStG).
    pub kapital: Decimal,
    pub summe: Decimal,
}

impl Einkuenfte {
    fn arten(&self) -> [Decimal; 6] {
        [
            self.nichtselbstaendig,
            self.selbstaendig,
            self.gewerbe,
            self.vermietung,
            self.sonstige,
            self.kapital,
        ]
    }
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Sonderausgaben {
    pub altersvorsorge: Decimal,
    pub vorsorge: Decimal,
    /// Part of the sonstige Vorsorge that has an effect (0: it has none).
    pub sonstige_vorsorge_wirkung: Decimal,
    pub sonstige_vorsorge: Decimal,
    pub kirchensteuer: Decimal,
    pub kinderbetreuung: Decimal,
    pub spenden: Decimal,
    pub pauschbetrag: Decimal,
    pub summe: Decimal,
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstRechnung")]
pub struct Rechnung {
    /// Indices of the Personen in this computation.
    pub personen: Vec<usize>,
    pub splitting: bool,
    pub einkuenfte: Vec<Einkuenfte>,
    pub summe_der_einkuenfte: Decimal,
    pub entlastungsbetrag: Decimal,
    pub gesamtbetrag_der_einkuenfte: Decimal,
    pub sonderausgaben: Sonderausgaben,
    pub krankheitskosten: Decimal,
    pub zumutbare_belastung: Decimal,
    pub aussergewoehnliche_belastungen: Decimal,
    pub haerteausgleich: Decimal,
    pub einkommen: Decimal,
    pub guenstigerpruefung: Option<Guenstigerpruefung>,
    pub zu_versteuerndes_einkommen: Decimal,
    pub tarifliche_einkommensteuer: Decimal,
    pub ermaessigung_35: Option<an::Ermaessigung35>,
    pub ermaessigung_35a: Decimal,
    /// Under Einzelveranlagung of spouses: this spouse's ceiling for Handwerkerleistungen.
    pub hoechstbetrag_handwerker: Option<Decimal>,
    pub hinzurechnung_kindergeld: Decimal,
    pub festzusetzende_einkommensteuer: Decimal,
    pub bemessungsgrundlage_solz: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub kirchensteuer: Option<Decimal>,
    pub lohnsteuer: Decimal,
    pub solz_einbehalten: Decimal,
    pub kirchensteuer_einbehalten: Decimal,
    /// Credited minus assessed: positive is an Erstattung, negative a Nachzahlung.
    pub erstattung: Decimal,
    /// The Anlage KAP of the Personen; none without Kapitalerträge.
    pub kapital: Option<kap::KapErgebnis>,
    /// The Günstigerprüfung of § 32d Abs. 6 EStG, when applied for.
    pub kapital_guenstigerpruefung: Option<KapGuenstiger>,
    pub offen: Vec<Offen>,
}

/// The Günstigerprüfung of § 32d Abs. 6 EStG: Einkommensteuer with Solidaritätszuschlag with the
/// Kapitaleinkünfte in the tariff and with the tax of § 32d Abs. 1 EStG; the lower applies.
#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct KapGuenstiger {
    pub tariflich_gesamt: Decimal,
    pub abgeltend_gesamt: Decimal,
    /// The tariff is lower: the Kapitaleinkünfte are taxed in it.
    pub tariflich: bool,
    /// Foreign tax credited on the tariff: at most the additional tariff tax (§ 32d Abs. 6 Satz 2).
    pub hoechstbetrag_quellensteuer: Decimal,
    pub angerechnete_quellensteuer: Decimal,
}

impl Rechnung {
    pub fn steuer_gesamt(&self) -> Decimal {
        self.festzusetzende_einkommensteuer + self.solidaritaetszuschlag + self.kirchensteuer.unwrap_or(Z)
    }
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct AnlageV {
    pub objekt: usize,
    pub zeilen: BTreeMap<u32, Decimal>,
    pub ueberschuss: Decimal,
    pub zurechnung: [Decimal; 2],
    pub abschreibung_basis: Decimal,
    pub anschaffungsnah: an::Anschaffungsnah,
    pub nicht_abgezogen: Vec<String>,
    /// Earlier years whose Bescheid changes (15-Prozent-Regel), as a notice.
    pub hinweise: Vec<String>,
    pub verbilligt: Option<an::Verbilligt>,
    pub offen: Vec<Offen>,
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct Renteneinkuenfte {
    pub renten: Vec<an::Rentenergebnis>,
    pub einnahmen: Decimal,
    pub pauschbetrag: Decimal,
    pub einkuenfte: Decimal,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct BetriebErgebnis {
    pub person: usize,
    pub bezeichnung: String,
    pub einkunftsart: Option<Einkunftsart>,
    pub gewinn: Decimal,
    pub gewerbesteuer: Option<an::Gewerbesteuer>,
    /// Messbetrag and Gewerbesteuer come from the Bescheide.
    pub aus_bescheid: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PflichtArt {
    Pflicht,
    Antrag,
    NichtBestimmbar,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Pflicht {
    pub art: PflichtArt,
    /// The case that triggers it (norm).
    pub fall: String,
    /// None while the duty cannot be determined: until the Rückfrage is answered neither a duty nor
    /// a deadline is shown.
    pub frist: Option<NaiveDate>,
    pub elektronisch_pflicht: bool,
    /// Income without Lohnsteuerabzug (§ 46 Abs. 2 Nr. 1 EStG).
    pub nebeneinkuenfte: Decimal,
}

/// One Meldung the household files: the Person (Einzelveranlagung of spouses) or none, the codes
/// of the open points that block its Freigabe, and its duty with the Frist.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct MeldungStand {
    pub person: Option<usize>,
    pub sperrt: Vec<&'static str>,
    pub pflicht: Pflicht,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "VeranlagungErgebnis")]
pub struct Ergebnis {
    pub jahr: i32,
    pub gewaehlt: Veranlagungsart,
    /// The Zusammenveranlagung, when two Personen may be assessed together.
    pub zusammen: Option<Rechnung>,
    /// Each Person alone (Einzelveranlagung of spouses, or the one Person).
    pub einzeln: Vec<Rechnung>,
    pub anlagen_v: Vec<AnlageV>,
    pub renten: Vec<Renteneinkuenfte>,
    pub betriebe: Vec<BetriebErgebnis>,
    pub pflicht: Pflicht,
    /// Sum of the separate assessments minus the joint one (positive: joint is lower).
    pub unterschied: Option<Decimal>,
    pub offen: Vec<Offen>,
    pub meldungen: Vec<MeldungStand>,
    /// The sums over `einzeln` (the Einzelveranlagung of both spouses); none without one.
    pub individually_total: Option<IndividualTotal>,
    /// The one figure per Anlage: the surplus of Anlage V, the profit of Anlage S and G, the
    /// Renteneinkünfte of Anlage R; none for an Anlage without entries.
    pub anlage_totals: AnlageTotals,
    /// The topics answered with yes that Decuma does not compute: the estimate leaves them out.
    pub not_computed: Vec<NotComputed>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct IndividualTotal {
    pub zve: Decimal,
    pub to_be_assessed_einkommensteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    /// To be assessed plus Solidaritätszuschlag.
    pub tax: Decimal,
    pub refund: Decimal,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct AnlageTotals {
    pub anlage_v: Option<Decimal>,
    pub anlage_s: Option<Decimal>,
    pub anlage_g: Option<Decimal>,
    pub anlage_r: Option<Decimal>,
    /// The Kapitaleinkünfte after loss offsetting and Sparer-Pauschbetrag (§ 20 Abs. 6, 9 EStG) of
    /// the chosen Veranlagungsart.
    pub anlage_kap: Option<Decimal>,
}

fn individually_total(einzeln: &[Rechnung]) -> Option<IndividualTotal> {
    let sum = |f: fn(&Rechnung) -> Decimal| einzeln.iter().map(f).sum::<Decimal>();
    (!einzeln.is_empty()).then(|| IndividualTotal {
        zve: sum(|r| r.zu_versteuerndes_einkommen),
        to_be_assessed_einkommensteuer: sum(|r| r.festzusetzende_einkommensteuer),
        solidaritaetszuschlag: sum(|r| r.solidaritaetszuschlag),
        tax: sum(|r| r.festzusetzende_einkommensteuer + r.solidaritaetszuschlag),
        refund: sum(|r| r.erstattung),
    })
}

fn anlage_totals(anlagen_v: &[AnlageV], renten: &[Renteneinkuenfte], betriebe: &[BetriebErgebnis]) -> AnlageTotals {
    let gewinn = |art: Einkunftsart| {
        let b: Vec<Decimal> = betriebe
            .iter()
            .filter(|b| b.einkunftsart == Some(art))
            .map(|b| b.gewinn)
            .collect();
        (!b.is_empty()).then(|| b.iter().sum())
    };
    AnlageTotals {
        anlage_v: (!anlagen_v.is_empty()).then(|| anlagen_v.iter().map(|a| a.ueberschuss).sum()),
        anlage_s: gewinn(Einkunftsart::SelbstaendigeArbeit),
        anlage_g: gewinn(Einkunftsart::Gewerbebetrieb),
        anlage_r: renten
            .iter()
            .any(|r| !r.renten.is_empty())
            .then(|| renten.iter().map(|r| r.einkuenfte).sum()),
        anlage_kap: None,
    }
}

impl Ergebnis {
    /// The computation of the chosen Veranlagungsart (for Einzelveranlagung of spouses: none).
    pub fn gewaehlte(&self) -> Option<&Rechnung> {
        match self.gewaehlt {
            Veranlagungsart::Zusammenveranlagung => self.zusammen.as_ref(),
            Veranlagungsart::Einzelveranlagung => self.einzeln.first(),
            Veranlagungsart::EinzelveranlagungEhegatten => None,
        }
    }
    pub fn sperrt(&self) -> Vec<&Offen> {
        self.offen.iter().filter(|o| o.sperrt()).collect()
    }
}

fn push(v: &mut Vec<Offen>, o: Offen) {
    if !v.contains(&o) {
        v.push(o);
    }
}

/// The open points of the Günstigerprüfung for `kinder` children (kb sonderausgaben-vorsorge-kinder.md,
/// zusammenveranlagung.md): several children, and spouses assessed separately.
pub fn guenstiger_offen(kinder: usize, einzel_ehegatten: bool) -> Vec<Offen> {
    let mut v = vec![];
    if kinder > 1 {
        v.push(GUENSTIGER_MEHRERE);
    }
    let _ = einzel_ehegatten; // settled: per parent, single Freibeträge against half the Kindergeld
    v
}

/// § 35 EStG and the Günstigerprüfung for children (#130 clarification, case est-sg-021): the
/// Höchstbetrag uses the tax after the Freibeträge when they are deducted, the Kindergeld is added
/// afterwards. Open is only whether the comparison with the Kindergeld takes the tax before or
/// after the credit; true when the two readings give different results (est-offen-004).
pub fn guenstiger_35_kippt(
    p: &Parameter,
    g: &Guenstigerpruefung,
    betriebe: &[(Decimal, Decimal)],
    positive_gewerbliche: Decimal,
    alle_positiven: Decimal,
) -> Result<bool, Fehlt> {
    let e_a = an::ermaessigung_35(p, betriebe, g.steuer_a, positive_gewerbliche, alle_positiven)?.ermaessigung;
    let e_b = an::ermaessigung_35(p, betriebe, g.steuer_b, positive_gewerbliche, alle_positiven)?.ermaessigung;
    let nach = (g.steuer_a - e_a) - (g.steuer_b - e_b);
    Ok((g.entlastung > g.kindergeld) != (nach > g.kindergeld))
}

pub const HINZURECHNUNGEN_FRAGE: Offen = offen(
    "gewerbesteuer_hinzurechnungen",
    OffenArt::Rueckfrage,
    "Liegen Gewerbesteuermessbescheid und Gewerbesteuerbescheid noch nicht vor: Gibt es bei der Gewerbesteuer Hinzurechnungen oder Kürzungen? Bis zur Antwort zeigt die Schätzung keine Anrechnung der Gewerbesteuer; die Erklärung bleibt möglich.",
    "Without the notices: do Hinzurechnungen or Kürzungen apply to the Gewerbesteuer? Until answered the estimate shows no credit for it; the return can still be filed.",
);
pub const GEWERBEERTRAG_FRAGE: Offen = offen(
    "gewerbeertrag_fehlt",
    OffenArt::Rueckfrage,
    "Es gibt Hinzurechnungen oder Kürzungen: Trage den Gewerbeertrag laut Gewerbesteuererklärung ein, oder den Messbetrag laut Gewerbesteuermessbescheid und die Gewerbesteuer laut Gewerbesteuerbescheid. Bis dahin zeigt die Schätzung keine Anrechnung aus dem Gewinn.",
    "Hinzurechnungen or Kürzungen apply: enter the Gewerbeertrag of the Gewerbesteuer return, or the Messbetrag of the Gewerbesteuermessbescheid and the Gewerbesteuer of the Gewerbesteuerbescheid. Until then the estimate shows no credit from the profit.",
);

/// The basis of the Gewerbesteueranrechnung of a Gewerbebetrieb (kb anlage-s-g-aus-euer.md; #130
/// clarification): the Bescheide when recorded; else, without Hinzurechnungen and Kürzungen, an
/// estimate from profit and Hebesatz; with them the Gewerbeertrag of the return; otherwise a
/// Rückfrage and no credit. Never a block. Returns (basis, from the Bescheide, open point).
pub fn gewerbe_grundlage(
    p: &Parameter,
    b: &Betrieb,
) -> Result<(Option<an::Gewerbesteuer>, bool, Option<Offen>), Fehlt> {
    if let (Some(mb), Some(gs)) = (b.messbetrag_bescheid, b.gewerbesteuer_bescheid) {
        let g = an::Gewerbesteuer {
            gewerbeertrag: euro_ab(b.gewerbeertrag.unwrap_or(b.gewinn) / dec(100)) * dec(100),
            freibetrag: p.d("gewerbe", "freibetrag")?,
            messbetrag: mb,
            hebesatz: b.hebesatz.unwrap_or(Z),
            gewerbesteuer: gs,
        };
        return Ok((Some(g), true, None));
    }
    let Some(hs) = b.hebesatz else {
        return Ok((None, false, Some(HINZURECHNUNGEN_FRAGE)));
    };
    if hs < p.d("gewerbe", "mindesthebesatz")? {
        return Ok((None, false, Some(HEBESATZ_UNTER_MINDEST)));
    }
    match (b.hinzurechnungen, b.gewerbeertrag) {
        (Some(false), _) => Ok((Some(an::gewerbesteuer(p, b.gewinn, hs)?), false, None)),
        (Some(true), Some(e)) => Ok((Some(an::gewerbesteuer(p, e, hs)?), false, None)),
        (Some(true), None) => Ok((None, false, Some(GEWERBEERTRAG_FRAGE))),
        (None, _) => Ok((None, false, Some(HINZURECHNUNGEN_FRAGE))),
    }
}

/// Kirchensteuer at the plain rate of the Land on its Bemessungsgrundlage (§ 51a Abs. 2 EStG: the
/// tax with Freibeträge for children, without § 35 EStG), fractions of a cent dropped.
pub fn kirchensteuer(p: &Parameter, bemessungsgrundlage: Decimal, land: Option<&str>) -> Result<Decimal, Fehlt> {
    let satz = if land.is_some_and(|l| l == "BY" || l == "BW") {
        p.d("kirchensteuer", "satz_by_bw")?
    } else {
        p.d("kirchensteuer", "satz")?
    };
    Ok(cent_ab(bemessungsgrundlage * satz))
}

/// Expected Vorauszahlungen after this Veranlagung (§ 37 Abs. 1, 3, 5 EStG): the remaining tax over
/// the four dates when at least the yearly and the per-date minimum, rounded by `rundung.vorauszahlung`.
pub fn vorauszahlungen(
    p: &Parameter,
    festzusetzende: Decimal,
    anrechnung: Decimal,
) -> Result<Option<(Decimal, Vec<String>)>, Fehlt> {
    let rest = festzusetzende - anrechnung;
    let je = crate::runde(p, "vorauszahlung", rest / dec(4))?;
    if rest < p.d("veranlagung", "vorauszahlung_jahr_mindestens")?
        || je < p.d("veranlagung", "vorauszahlung_termin_mindestens")?
    {
        return Ok(None);
    }
    let termine = p
        .wert("veranlagung", "vorauszahlung_termine")?
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();
    Ok(Some((je, termine)))
}

/// R 2 Abs. 2 EStR: tarifliche Einkommensteuer minus § 35, minus § 35a, plus the Kindergeld where
/// the Freibeträge were deducted (Zeile 19), not below zero.
pub fn festzusetzende(tarifliche: Decimal, e35: Decimal, e35a: Decimal, kindergeld: Decimal) -> Decimal {
    (tarifliche - e35 - e35a + kindergeld).max(Z)
}

/// Who is Person A on the form (kb zusammenveranlagung.md, "Gemeinsame Erklärung": the husband;
/// in a marriage of two women or two men, or with a partner "divers", the one whose Nachname
/// comes first, then the Vorname, then the older). Input per Person: (Vorname, Nachname, Geschlecht, Geburtsdatum); returns the
/// index of Person A, none while a Geschlechtseintrag is missing (the rule needs both; the names
/// alone never decide). The person can correct the assignment.
pub fn person_a(personen: &[(&str, &str, Option<&str>, Option<NaiveDate>)]) -> Option<usize> {
    if personen.len() < 2 {
        return Some(0);
    }
    if personen.iter().any(|p| p.2.is_none()) {
        return None;
    }
    // The husband only in a marriage of a man and a woman; with "divers" the names decide.
    Some(match (personen[0].2, personen[1].2) {
        (Some("männlich"), Some("weiblich")) => 0,
        (Some("weiblich"), Some("männlich")) => 1,
        _ => {
            let schluessel = |i: usize| {
                (
                    personen[i].1.to_lowercase(),
                    personen[i].0.to_lowercase(),
                    personen[i].3.unwrap_or(NaiveDate::MAX),
                )
            };
            if schluessel(1) < schluessel(0) { 1 } else { 0 }
        }
    })
}

// --- Engine ------------------------------------------------------------------------------------

/// May the two Personen be assessed together (§ 26 Abs. 1 EStG)?
pub fn zusammen_moeglich(h: &Haushalt) -> bool {
    h.personen.len() == 2 && h.ehe.as_ref().is_some_and(|e| ehe_im_jahr(h.jahr, e))
}

/// Married at some time in the year and not permanently separated from its start (§ 26 Abs. 1 EStG).
pub fn ehe_im_jahr(jahr: i32, e: &Ehe) -> bool {
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap_or_default();
    let anfang = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap_or_default();
    e.verheiratet_am <= ende && e.dauernd_getrennt_seit.is_none_or(|g| g > anfang)
}

#[derive(Clone)]
struct Personenwerte {
    einkuenfte: Einkuenfte,
    lohn: Decimal,
    nebeneinkuenfte: Decimal,
}

pub fn veranlagen(p: &Parameter, h: &Haushalt) -> Result<Ergebnis, Fehlt> {
    let mut offen_alle = vec![];
    if !h.ausserhalb.is_empty() {
        push(&mut offen_alle, AUSSERHALB_UMFANG);
    }
    let moeglich = zusammen_moeglich(h);
    let gewaehlt = match h.veranlagungsart {
        // Two Personen never share one Einzelveranlagung: each files her own (§ 25, § 26a EStG).
        Some(Veranlagungsart::Einzelveranlagung) if h.personen.len() == 2 => {
            Veranlagungsart::EinzelveranlagungEhegatten
        }
        Some(a) => a,
        None if moeglich => Veranlagungsart::Zusammenveranlagung,
        None if h.personen.len() == 2 => Veranlagungsart::EinzelveranlagungEhegatten,
        None => Veranlagungsart::Einzelveranlagung,
    };
    if gewaehlt == Veranlagungsart::Zusammenveranlagung && !moeglich {
        push(&mut offen_alle, ZUSAMMEN_NICHT_MOEGLICH);
    }

    // Anlage V per object, attributed by shares.
    let mut anlagen_v = vec![];
    for (i, m) in h.mietobjekte.iter().enumerate() {
        let v = anlage_v(p, h.jahr, i, m)?;
        let eigentuemer = if m.anteil_a_prozent == dec(100) {
            Some(0)
        } else if m.anteil_a_prozent == Z && h.personen.len() == 2 {
            Some(1)
        } else {
            None
        };
        for o in &v.offen {
            push(
                &mut offen_alle,
                Offen {
                    person: eigentuemer,
                    ..o.clone()
                },
            );
        }
        anlagen_v.push(v);
    }
    // Renten per Person.
    let mut renten = vec![];
    for (pi, person) in h.personen.iter().enumerate() {
        let mut r = Renteneinkuenfte::default();
        for rente in &person.renten {
            let e = match rente {
                Rente::Basis(b) => match an::basisrente(p, h.jahr, b)? {
                    Ok(e) => e,
                    Err(o) => {
                        push(&mut offen_alle, o.fuer(pi));
                        continue;
                    }
                },
                Rente::Privat { beginn, jahresbetrag } => {
                    let Some(geb) = person.geburtsdatum else {
                        push(&mut offen_alle, an::RENTE_FEHLT.fuer(pi));
                        continue;
                    };
                    let prozent = an::ertragsanteil(p, an::lebensjahr(geb, *beginn))?;
                    an::Rentenergebnis {
                        besteuerungsanteil_prozent: prozent,
                        steuerfreier_teil: None,
                        steuerpflichtig: cent(*jahresbetrag * prozent / dec(100)),
                        vermerke: vec![],
                    }
                }
            };
            for o in &e.vermerke {
                push(&mut offen_alle, o.clone().fuer(pi));
            }
            r.einnahmen += e.steuerpflichtig;
            r.renten.push(e);
        }
        if !r.renten.is_empty() {
            r.pauschbetrag = an::renten_pauschbetrag(p, r.einnahmen, Z)?;
            r.einkuenfte = r.einnahmen - r.pauschbetrag;
        }
        renten.push(r);
    }
    // Betriebe.
    let mut betriebe = vec![];
    for (pi, person) in h.personen.iter().enumerate() {
        for b in &person.betriebe {
            if b.einkunftsart.is_none() {
                push(&mut offen_alle, EINKUNFTSART_FEHLT.fuer(pi));
            }
            let mut g = None;
            let mut aus_bescheid = false;
            if b.einkunftsart == Some(Einkunftsart::Gewerbebetrieb)
                && b.hebesatz.is_none()
                && b.gewerbesteuer_bescheid.is_none()
                && b.gewinn > p.d("gewerbe", "freibetrag")?
            {
                push(&mut offen_alle, HEBESATZ_FEHLT.fuer(pi));
            }
            if b.einkunftsart == Some(Einkunftsart::Gewerbebetrieb) {
                let (x, bescheid, vermerk) = gewerbe_grundlage(p, b)?;
                g = x;
                aus_bescheid = bescheid;
                if let Some(o) = vermerk {
                    push(&mut offen_alle, o.fuer(pi));
                }
            }
            betriebe.push(BetriebErgebnis {
                person: pi,
                bezeichnung: b.bezeichnung.clone(),
                einkunftsart: b.einkunftsart,
                gewinn: b.gewinn,
                gewerbesteuer: g,
                aus_bescheid,
            });
        }
    }
    for k in &h.kinder {
        if k.uebertragung {
            push(&mut offen_alle, UEBERTRAGUNG);
        }
    }
    for o in fachliche_punkte(h) {
        push(&mut offen_alle, o);
    }
    for (pi, person) in h.personen.iter().enumerate() {
        if person.vorsorge.ohne_eigene_beitraege {
            push(&mut offen_alle, ALTERSVORSORGE_GEKUERZT.fuer(pi));
        }
    }

    // Income per Person.
    let mut werte = vec![];
    for (pi, person) in h.personen.iter().enumerate() {
        let lohn: Decimal = person.lohn.iter().map(|l| l.bruttoarbeitslohn).sum();
        let mut e = Einkuenfte::default();
        if lohn > Z || !person.lohn.is_empty() {
            let wege = match &person.wege {
                Some(w) => {
                    let pausch = ab::entfernungspauschale(p, w.entfernung_km, w.arbeitstage, w.kraftwagen)?;
                    let angesetzt = if w.kraftwagen {
                        pausch
                    } else {
                        ab::wege_angesetzt(pausch, w.ticketkosten)
                    };
                    let ag: Decimal = person.lohn.iter().map(|l| l.arbeitgeber_fahrten).sum();
                    (angesetzt - ag).max(Z)
                }
                None => Z,
            };
            let nachgewiesen = wege
                + ab::tagespauschale(p, person.tage_zu_hause)?
                + person.arbeitsmittel
                + person.fortbildung
                + person.kontofuehrung
                + person.weitere_werbungskosten;
            e.werbungskosten_n = ab::werbungskosten_n(p, lohn, nachgewiesen, person.union_dues)?;
            e.nichtselbstaendig = lohn - e.werbungskosten_n;
        }
        for b in betriebe.iter().filter(|b| b.person == pi) {
            match b.einkunftsart {
                Some(Einkunftsart::Gewerbebetrieb) => e.gewerbe += b.gewinn,
                Some(Einkunftsart::SelbstaendigeArbeit) => e.selbstaendig += b.gewinn,
                _ => {}
            }
        }
        e.vermietung = anlagen_v.iter().map(|v| v.zurechnung[pi]).sum();
        e.sonstige = renten[pi].einkuenfte;
        e.summe = e.arten().iter().sum();
        let nebeneinkuenfte = e.summe - e.nichtselbstaendig;
        if let Some(g) = person.geburtsdatum
            && an::lebensjahr(g, NaiveDate::from_ymd_opt(h.jahr, 1, 1).unwrap_or(g)) >= 64
            && (e.nichtselbstaendig > Z || e.selbstaendig > Z || e.gewerbe > Z || e.vermietung > Z)
        {
            push(&mut offen_alle, ALTERSENTLASTUNG.fuer(pi));
        }
        werte.push(Personenwerte {
            einkuenfte: e,
            lohn,
            nebeneinkuenfte,
        });
    }

    let zusammen = if moeglich {
        Some(rechnung(p, h, &werte, &betriebe, &[0, 1], true)?)
    } else {
        None
    };
    let einzeln: Vec<Rechnung> = (0..h.personen.len())
        .map(|i| rechnung(p, h, &werte, &betriebe, &[i], false))
        .collect::<Result<_, _>>()?;
    let unterschied = zusammen
        .as_ref()
        .filter(|_| einzeln.len() == 2)
        .map(|z| einzeln.iter().map(Rechnung::steuer_gesamt).sum::<Decimal>() - z.steuer_gesamt());
    for r in zusammen
        .iter()
        .filter(|_| gewaehlt == Veranlagungsart::Zusammenveranlagung)
        .chain(
            einzeln
                .iter()
                .filter(|_| gewaehlt != Veranlagungsart::Zusammenveranlagung),
        )
    {
        for o in &r.offen {
            push(&mut offen_alle, o.clone());
        }
    }
    let einzeln_zwei = gewaehlt == Veranlagungsart::EinzelveranlagungEhegatten && h.personen.len() == 2;
    let mut meldungen = vec![];
    if einzeln_zwei {
        for i in 0..2 {
            let pf = pflicht(
                p,
                h,
                &werte,
                &zusammen,
                &einzeln,
                &betriebe,
                gewaehlt,
                &mut offen_alle,
                Some(i),
            )?;
            meldungen.push((Some(i), pf));
        }
    }
    let pflicht = pflicht(
        p,
        h,
        &werte,
        &zusammen,
        &einzeln,
        &betriebe,
        gewaehlt,
        &mut offen_alle,
        None,
    )?;
    if !einzeln_zwei {
        meldungen.push((None, pflicht.clone()));
    }
    let meldungen = meldungen
        .into_iter()
        .map(|(person, pflicht)| MeldungStand {
            person,
            sperrt: offen_alle
                .iter()
                .filter(|o| o.sperrt() && (person.is_none() || o.person.is_none() || o.person == person))
                .map(|o| o.code)
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            pflicht,
        })
        .collect();
    let mut e = Ergebnis {
        individually_total: individually_total(&einzeln),
        anlage_totals: anlage_totals(&anlagen_v, &renten, &betriebe),
        jahr: h.jahr,
        gewaehlt,
        zusammen,
        einzeln,
        anlagen_v,
        renten,
        betriebe,
        pflicht,
        unterschied,
        offen: offen_alle,
        meldungen,
        not_computed: NOT_COMPUTED
            .iter()
            .filter(|n| topic_not_computed(h, n.topic))
            .copied()
            .collect(),
    };
    let gewaehlte: Vec<&Rechnung> = e.gewaehlte().map_or(e.einzeln.iter().collect(), |r| vec![r]);
    let kap: Vec<Decimal> = gewaehlte
        .iter()
        .filter_map(|r| r.kapital.as_ref().map(|k| k.einkuenfte))
        .collect();
    e.anlage_totals.anlage_kap = (!kap.is_empty()).then(|| kap.iter().sum());
    Ok(e)
}

/// Share of a cost for the Personen of a computation: all for the Zusammenveranlagung; alone, the
/// own costs, the joint ones by half with the Antrag, else by half too (kb zusammenveranlagung.md:
/// "Ohne Angabe rechnet das Programm hälftig und sagt das").
fn anteil(t: Traeger, personen: &[usize], zwei: bool) -> Decimal {
    if personen.len() == 2 || !zwei {
        return dec(1);
    }
    match (t, personen[0]) {
        (Traeger::Gemeinsam, _) => Decimal::new(5, 1),
        (Traeger::A, 0) | (Traeger::B, 1) => dec(1),
        _ => Z,
    }
}

/// The Kirchensteuer rate of a Person as a fraction; zero without Kirchensteuerpflicht.
pub fn kirchensteuersatz(p: &Parameter, x: &Person) -> Result<Decimal, Fehlt> {
    if !x.kirchensteuerpflichtig {
        return Ok(Z);
    }
    p.d(
        "kirchensteuer",
        if x.land.as_deref().is_some_and(|l| l == "BY" || l == "BW") {
            "satz_by_bw"
        } else {
            "satz"
        },
    )
}

/// One computation with the Anlage KAP (kb anlage-kap.md): the tax of § 32d Abs. 1 EStG added to
/// the tariff, or with the Günstigerprüfung the lower of that and the Kapitaleinkünfte in the tariff.
fn rechnung(
    p: &Parameter,
    h: &Haushalt,
    werte: &[Personenwerte],
    betriebe: &[BetriebErgebnis],
    personen: &[usize],
    splitting: bool,
) -> Result<Rechnung, Fehlt> {
    let ks: Vec<&kap::Kapital> = personen.iter().map(|i| &h.personen[*i].kapital).collect();
    if ks.iter().all(|k| k.leer()) {
        return rechnung_tarif(p, h, werte, betriebe, personen, splitting, Z);
    }
    let saetze = personen
        .iter()
        .map(|i| kirchensteuersatz(p, &h.personen[*i]))
        .collect::<Result<Vec<_>, _>>()?;
    let k = kap::rechnen(p, &ks, personen, &saetze, splitting)?;
    let mut abg = rechnung_tarif(p, h, werte, betriebe, personen, splitting, Z)?;
    let kist = abg.kirchensteuer.map(|_| k.kirchensteuer).unwrap_or(Z);
    abg.festzusetzende_einkommensteuer += k.einkommensteuer;
    abg.solidaritaetszuschlag += k.solidaritaetszuschlag;
    abg.kirchensteuer = abg.kirchensteuer.map(|x| x + kist);
    abg.erstattung += k.anrechnung() - k.einkommensteuer - k.solidaritaetszuschlag - kist;
    for o in &k.offen {
        push(&mut abg.offen, o.clone());
    }
    if !k.guenstigerpruefung || saetze.iter().any(|s| *s > Z) {
        if k.guenstigerpruefung {
            push(&mut abg.offen, kap::GUENSTIGER_KIRCHENSTEUER);
        }
        abg.kapital = Some(k);
        return Ok(abg);
    }
    // § 32d Abs. 6 EStG: the Kapitaleinkünfte added to the Einkünfte; the foreign tax credited on
    // the tariff tax they add (BMF vom 14.05.2025 Rn. 151).
    let mut w = werte.to_vec();
    for kp in &k.personen {
        let e = &mut w[kp.person].einkuenfte;
        e.kapital = kp.einkuenfte;
        e.summe = e.arten().iter().sum();
    }
    let ohne_anrechnung = rechnung_tarif(p, h, &w, betriebe, personen, splitting, Z)?;
    let hoechst = (ohne_anrechnung.tarifliche_einkommensteuer - abg.tarifliche_einkommensteuer).max(Z);
    let angerechnet = k.quellensteuer_anrechenbar.min(hoechst);
    let mut tar = rechnung_tarif(p, h, &w, betriebe, personen, splitting, angerechnet)?;
    tar.erstattung += k.anrechnung();
    for o in &k.offen {
        push(&mut tar.offen, o.clone());
    }
    let g = KapGuenstiger {
        tariflich_gesamt: tar.festzusetzende_einkommensteuer + tar.solidaritaetszuschlag,
        abgeltend_gesamt: abg.festzusetzende_einkommensteuer + abg.solidaritaetszuschlag,
        tariflich: false,
        hoechstbetrag_quellensteuer: hoechst,
        angerechnete_quellensteuer: angerechnet,
    };
    // "wenn dies zu einer niedrigeren Einkommensteuer einschließlich Zuschlagsteuern führt";
    // otherwise the Antrag counts as not made (BMF vom 14.05.2025 Rn. 150).
    let mut r = if g.tariflich_gesamt < g.abgeltend_gesamt {
        let mut kt = k;
        for kp in kt.personen.iter_mut() {
            kp.einkommensteuer = Z;
            kp.solidaritaetszuschlag = Z;
            kp.kirchensteuer = Z;
        }
        kt.einkommensteuer = Z;
        kt.solidaritaetszuschlag = Z;
        kt.kirchensteuer = Z;
        tar.kapital = Some(kt);
        tar.kapital_guenstigerpruefung = Some(KapGuenstiger { tariflich: true, ..g });
        return Ok(tar);
    } else {
        abg
    };
    r.kapital = Some(k);
    r.kapital_guenstigerpruefung = Some(g);
    Ok(r)
}

#[allow(clippy::too_many_arguments)]
fn rechnung_tarif(
    p: &Parameter,
    h: &Haushalt,
    werte: &[Personenwerte],
    betriebe: &[BetriebErgebnis],
    personen: &[usize],
    splitting: bool,
    quellensteuer: Decimal,
) -> Result<Rechnung, Fehlt> {
    let zwei = h.personen.len() == 2;
    let mut r = Rechnung {
        personen: personen.to_vec(),
        splitting,
        ..Default::default()
    };
    let ps: Vec<&Person> = personen.iter().map(|i| &h.personen[*i]).collect();
    r.einkuenfte = personen.iter().map(|i| werte[*i].einkuenfte.clone()).collect();
    r.summe_der_einkuenfte = r.einkuenfte.iter().map(|e| e.summe).sum();
    if r.summe_der_einkuenfte < Z {
        push(&mut r.offen, VERLUST);
    }
    for o in ps.iter().flat_map(|p| &p.offen) {
        push(&mut r.offen, o.clone());
    }
    let kinder: Vec<&Kind> = h.kinder.iter().filter(|k| k.monate > 0).collect();
    // § 24b EStG: one Person alone who does not meet the conditions of the Splitting-Verfahren.
    if !zwei && !ps[0].haushaltsgemeinschaft {
        let im_haushalt: Vec<&&Kind> = kinder.iter().filter(|k| k.im_haushalt).collect();
        let monate = im_haushalt.iter().map(|k| k.monate).max().unwrap_or(0);
        r.entlastungsbetrag = ab::entlastungsbetrag(p, im_haushalt.len(), monate)?;
    }
    r.gesamtbetrag_der_einkuenfte = r.summe_der_einkuenfte - r.entlastungsbetrag;

    // Sonderausgaben.
    let lohn = |f: fn(&Lohnsteuerbescheinigung) -> Decimal| -> Decimal { ps.iter().flat_map(|x| &x.lohn).map(f).sum() };
    let (_, _, av) = ab::altersvorsorge(
        p,
        lohn(|l| l.rv_arbeitnehmer),
        lohn(|l| l.rv_arbeitgeber),
        ps.iter().map(|x| x.vorsorge.basisrente).sum(),
        splitting,
    )?;
    let mut basis = Z;
    let mut hb = Z;
    let mut hb_alternativ = Z;
    // The Personen (index) whose subsidy is not known.
    let mut zuschuss_unbekannt = vec![];
    for (x, pi) in ps.iter().zip(personen) {
        let kv: Decimal = x.lohn.iter().map(|l| l.kv).sum();
        let pv: Decimal = x.lohn.iter().map(|l| l.pv).sum();
        basis += ab::basisbeitraege(p, kv, !x.lohn.is_empty(), pv)?;
        basis += ab::basisbeitraege(p, x.vorsorge.kv, x.vorsorge.krankengeldanspruch, x.vorsorge.pv)?;
        // With wages the employer pays towards the health insurance (1.900 Euro); without wages it
        // depends on a subsidy (for example of the Rentenversicherung): stated, or asked when the
        // answer changes the deduction.
        let zuschuss = match (x.lohn.is_empty(), x.vorsorge.zuschuss) {
            (false, _) => true,
            (true, Some(z)) => z,
            (true, None) => {
                zuschuss_unbekannt.push(*pi);
                hb_alternativ += ab::vorsorge_hoechstbetrag(p, false)?;
                hb += ab::vorsorge_hoechstbetrag(p, true)?;
                continue;
            }
        };
        hb += ab::vorsorge_hoechstbetrag(p, zuschuss)?;
        hb_alternativ += ab::vorsorge_hoechstbetrag(p, zuschuss)?;
    }
    let aufw = |art: AufwandArt| -> Decimal {
        h.aufwendungen
            .iter()
            .filter(|a| a.art == art)
            .map(|a| a.betrag * anteil(a.getragen, personen, zwei))
            .sum()
    };
    let sonstige = lohn(|l| l.av) + aufw(AufwandArt::SonstigeVorsorge);
    let (vorsorge, wirkung) = ab::vorsorge(basis, sonstige, hb);
    if !zuschuss_unbekannt.is_empty() && ab::vorsorge(basis, sonstige, hb_alternativ).0 != vorsorge {
        // Asked of the one Person it concerns; of the household when both are open.
        let o = match zuschuss_unbekannt[..] {
            [pi] => VORSORGE_ZUSCHUSS_FRAGE.fuer(pi),
            _ => VORSORGE_ZUSCHUSS_FRAGE,
        };
        push(&mut r.offen, o);
    }
    let kist_sa: Decimal = ps
        .iter()
        .map(|x| x.kirchensteuer_gezahlt - x.kirchensteuer_erstattet)
        .sum::<Decimal>()
        + lohn(|l| l.kirchensteuer);
    if h.aufwendungen
        .iter()
        .any(|a| a.art == AufwandArt::Kinderbetreuung && kind_von(a, h.kinder.len()).is_none())
    {
        push(&mut r.offen, KINDERBETREUUNG_OHNE_KIND);
    }
    // Kinderbetreuung: the capped amount per child, then the share of the Personen.
    let mut kb = Z;
    for (ki, _) in h.kinder.iter().enumerate() {
        let mut summe = Z;
        let mut anteil_summe = Z;
        for a in h
            .aufwendungen
            .iter()
            .filter(|a| a.art == AufwandArt::Kinderbetreuung && kind_von(a, h.kinder.len()) == Some(ki))
        {
            // § 10 Abs. 1 Nr. 5 EStG: a child who has not completed the 14th year.
            let ende = NaiveDate::from_ymd_opt(h.jahr, 12, 31).unwrap_or_default();
            if h.kinder[ki].geburtsdatum.is_some_and(|g| an::lebensjahr(g, ende) >= 14) {
                push(&mut r.offen, KINDERBETREUUNG_ALTER);
                continue;
            }
            let abz = ab::kinderbetreuung(p, a.betrag, a.ueberweisung)?;
            summe += abz;
            anteil_summe += abz * anteil(a.getragen, personen, zwei);
        }
        let gedeckelt = summe.min(p.d("sonderausgaben", "kinderbetreuung_hoechstens")?);
        if summe > Z {
            kb += cent(gedeckelt * anteil_summe / summe);
        }
    }
    let (spenden, _vortrag) = ab::spenden(p, r.gesamtbetrag_der_einkuenfte, aufw(AufwandArt::Spende))?;
    let andere = kist_sa.max(Z) + kb + spenden;
    let pausch = ab::sonderausgaben_pauschbetrag(p, splitting)?;
    r.sonderausgaben = Sonderausgaben {
        altersvorsorge: av,
        vorsorge,
        sonstige_vorsorge_wirkung: wirkung,
        sonstige_vorsorge: sonstige,
        kirchensteuer: kist_sa.max(Z),
        kinderbetreuung: kb,
        spenden,
        pauschbetrag: if andere < pausch { pausch } else { Z },
        summe: av + vorsorge + andere.max(pausch),
    };

    // Außergewöhnliche Belastungen.
    r.krankheitskosten = aufw(AufwandArt::Krankheitskosten);
    let (_, zb) = ab::zumutbare_belastung(p, r.gesamtbetrag_der_einkuenfte, kinder.len(), splitting)?;
    r.zumutbare_belastung = zb;
    r.aussergewoehnliche_belastungen = ab::belastung_abzug(r.krankheitskosten, zb);

    // Härteausgleich (§ 46 Abs. 3 EStG): an Arbeitnehmer with up to 410 Euro other income.
    let arbeitnehmer = personen.iter().any(|i| werte[*i].lohn > Z);
    let neben: Decimal = personen.iter().map(|i| werte[*i].nebeneinkuenfte).sum();
    if arbeitnehmer && neben > Z {
        if neben <= p.d("veranlagung", "nebeneinkuenfte_grenze")? {
            r.haerteausgleich = neben;
        } else if neben <= p.d("veranlagung", "haerteausgleich_bis")? {
            push(&mut r.offen, HAERTEAUSGLEICH);
        }
    }
    // Erstattungsüberhang of the Kirchensteuer is added (§ 10 Abs. 4b Satz 3 EStG; R 2 Abs. 1 Zeile 12).
    let ueberhang = (-kist_sa).max(Z);
    r.einkommen = r.gesamtbetrag_der_einkuenfte - r.sonderausgaben.summe - r.aussergewoehnliche_belastungen + ueberhang;
    let basis_zve = (r.einkommen - r.haerteausgleich).max(Z);

    // Kinder: Günstigerprüfung.
    if kinder.is_empty() {
        r.zu_versteuerndes_einkommen = euro_ab(basis_zve);
        r.tarifliche_einkommensteuer = tarif::tarif(p, basis_zve, splitting)?;
    } else {
        let mut fb = Z;
        let mut kg = Z;
        for k in &kinder {
            fb += ab::freibetraege_kind(p, k.monate, splitting && k.zu_beiden)?;
            let voll = ab::kindergeld(p, k.monate)?;
            // § 31 Satz 4 EStG: parents not assessed together count the Kindergeld in the measure of
            // the Kinderfreibetrag, also a child of one spouse only under the Zusammenveranlagung.
            kg += if splitting && k.zu_beiden { voll } else { voll / dec(2) };
        }
        for o in guenstiger_offen(kinder.len(), zwei && !splitting) {
            push(&mut r.offen, o);
        }
        let g = ab::guenstigerpruefung(p, basis_zve, fb, kg, splitting)?;
        r.zu_versteuerndes_einkommen = g.zve(basis_zve).max(Z);
        r.tarifliche_einkommensteuer = g.tarifliche();
        r.hinzurechnung_kindergeld = g.hinzurechnung();
        r.guenstigerpruefung = Some(g);
    }

    // § 35 EStG before § 35a EStG (BMF vom 03.11.2016 Rn. 4).
    let mut erm35 = Z;
    let gewerbe: Vec<(Decimal, Decimal)> = betriebe
        .iter()
        .filter(|b| personen.contains(&b.person) && werte[b.person].einkuenfte.gewerbe > Z)
        .filter_map(|b| b.gewerbesteuer.as_ref().map(|g| (g.messbetrag, g.gewerbesteuer)))
        .collect();
    if !gewerbe.is_empty() {
        let pos_gew: Decimal = personen.iter().map(|i| werte[*i].einkuenfte.gewerbe.max(Z)).sum();
        let pos_alle: Decimal = personen
            .iter()
            .map(|i| {
                werte[*i]
                    .einkuenfte
                    .arten()
                    .iter()
                    .map(|x| (*x).max(Z))
                    .sum::<Decimal>()
            })
            .sum();
        let e = an::ermaessigung_35(p, &gewerbe, r.tarifliche_einkommensteuer, pos_gew, pos_alle)?;
        if let Some(g) = &r.guenstigerpruefung
            && guenstiger_35_kippt(p, g, &gewerbe, pos_gew, pos_alle)?
        {
            push(&mut r.offen, HOECHSTBETRAG_35_KINDER);
        }
        for o in &e.vermerke {
            push(&mut r.offen, o.clone());
        }
        erm35 = e.ermaessigung;
        r.ermaessigung_35 = Some(e);
    }
    // § 35a EStG (kb sonderausgaben-vorsorge-kinder.md, #130 clarification): the Höchstbeträge
    // hold for the household. Under Einzelveranlagung of spouses each gets 20 Prozent of the costs
    // she bore, capped at half the household ceiling per type, or at the share both notified
    // jointly; with the joint Antrag on halves (§ 26a Abs. 2 Satz 2 EStG) each gets half the credit
    // of the household. Abs. 2 and 3 only with payment to the provider's account (Abs. 5 Satz 3).
    use AufwandArt::{Handwerker, HaushaltsnaheDienstleistung as Dienst, Minijob};
    let kosten = |art: AufwandArt, eigene: Option<usize>| -> Decimal {
        h.aufwendungen
            .iter()
            .filter(|a| a.art == art && (a.ueberweisung || art == Minijob))
            .map(|a| match (eigene, a.getragen) {
                (None, _) => a.betrag,
                (Some(_), Traeger::Gemeinsam) => a.betrag / dec(2),
                (Some(0), Traeger::A) | (Some(1), Traeger::B) => a.betrag,
                _ => Z,
            })
            .sum()
    };
    let haushalt = ab::haushaltsnahe(
        p,
        kosten(Minijob, None),
        kosten(Dienst, None),
        kosten(Handwerker, None),
        true,
    )?;
    let einzeln_ehegatte = (zwei && personen.len() == 1).then(|| personen[0]);
    let hn = match einzeln_ehegatte {
        None => haushalt,
        Some(_) if h.haelftig => ab::Haushaltsnahe {
            minijob: cent(haushalt.minijob / dec(2)),
            dienstleistungen: cent(haushalt.dienstleistungen / dec(2)),
            handwerker: cent(haushalt.handwerker / dec(2)),
        },
        Some(i) => {
            let anteil_a = h.aufteilung_35a_a.unwrap_or(Decimal::new(5, 1));
            let anteil = if i == 0 { anteil_a } else { dec(1) - anteil_a };
            let satz = p.d("haushaltsnahe", "satz")?;
            let je = |art, cap: &str| -> Result<Decimal, Fehlt> {
                Ok(cent(kosten(art, Some(i)) * satz).min(cent(p.d("haushaltsnahe", cap)? * anteil)))
            };
            r.hoechstbetrag_handwerker = Some(cent(p.d("haushaltsnahe", "handwerker_hoechstens")? * anteil));
            ab::Haushaltsnahe {
                minijob: je(Minijob, "minijob_hoechstens")?,
                dienstleistungen: je(Dienst, "dienstleistung_hoechstens")?,
                handwerker: je(Handwerker, "handwerker_hoechstens")?,
            }
        }
    };
    let (e35a, _) = ab::ermaessigung_begrenzt(r.tarifliche_einkommensteuer - erm35, hn.summe());
    r.ermaessigung_35a = e35a;
    r.festzusetzende_einkommensteuer =
        festzusetzende(r.tarifliche_einkommensteuer, erm35, e35a, r.hinzurechnung_kindergeld);
    // Foreign tax on Kapitaleinkünfte in the tariff (§ 32d Abs. 6 Satz 2 EStG).
    r.festzusetzende_einkommensteuer = (r.festzusetzende_einkommensteuer - quellensteuer).max(Z);

    // Zuschlagsteuern: with the Freibeträge in every case (§ 3 Abs. 2 SolZG, § 51a Abs. 2 EStG).
    let mit_fb = r
        .guenstigerpruefung
        .as_ref()
        .map_or(r.tarifliche_einkommensteuer, |g| g.steuer_b);
    r.bemessungsgrundlage_solz = (mit_fb - erm35 - e35a - quellensteuer).max(Z);
    r.solidaritaetszuschlag = tarif::solz(p, r.bemessungsgrundlage_solz, splitting)?;
    let mitglieder = ps.iter().filter(|x| x.kirchensteuerpflichtig).count();
    r.kirchensteuer = if mitglieder == 0 {
        Some(Z)
    } else if mitglieder < ps.len() {
        push(&mut r.offen, KIRCHENSTEUER_VERSCHIEDEN);
        None
    } else {
        Some(kirchensteuer(p, (mit_fb - e35a).max(Z), ps[0].land.as_deref())?)
    };
    r.lohnsteuer = lohn(|l| l.lohnsteuer);
    r.solz_einbehalten = lohn(|l| l.solidaritaetszuschlag);
    r.kirchensteuer_einbehalten = lohn(|l| l.kirchensteuer);
    r.erstattung = r.lohnsteuer + r.solz_einbehalten + r.kirchensteuer_einbehalten - r.steuer_gesamt();
    if zwei && personen.len() == 1 {
        for o in r.offen.iter_mut() {
            o.person = Some(personen[0]);
        }
    }
    Ok(r)
}

/// The child a Kinderbetreuung is for: as stated, or the only child.
fn kind_von(a: &Aufwand, kinder: usize) -> Option<usize> {
    match a.kind {
        Some(k) if k < kinder => Some(k),
        Some(_) => None,
        None if kinder == 1 => Some(0),
        None => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn pflicht(
    p: &Parameter,
    h: &Haushalt,
    werte: &[Personenwerte],
    zusammen: &Option<Rechnung>,
    einzeln: &[Rechnung],
    betriebe: &[BetriebErgebnis],
    gewaehlt: Veranlagungsart,
    offen_alle: &mut Vec<Offen>,
    nur: Option<usize>,
) -> Result<Pflicht, Fehlt> {
    // Under Einzelveranlagung of spouses the duty of each Meldung (`nur`); Nr. 1 counts the other
    // income of both spouses.
    let eigene = |i: usize| nur.is_none_or(|n| n == i);
    let v = |f| p.d("veranlagung", f);
    let datum = |f| -> Result<NaiveDate, Fehlt> {
        p.wert("veranlagung", f)?
            .as_str()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Fehlt(format!("veranlagung.{f}")))
    };
    let arbeitnehmer = werte.iter().enumerate().any(|(i, w)| eigene(i) && w.lohn > Z);
    let neben: Decimal = werte.iter().map(|w| w.nebeneinkuenfte).sum();
    let gewinn = betriebe.iter().any(|b| b.gewinn != Z);
    let rechnung = zusammen
        .as_ref()
        .filter(|_| gewaehlt == Veranlagungsart::Zusammenveranlagung);
    let gde: Decimal = match nur {
        Some(i) => einzeln.get(i).map_or(Z, |r| r.gesamtbetrag_der_einkuenfte),
        None => rechnung
            .map(|r| r.gesamtbetrag_der_einkuenfte)
            .unwrap_or_else(|| einzeln.iter().map(|r| r.gesamtbetrag_der_einkuenfte).sum()),
    };
    let mut fall = None;
    let mut nicht_bestimmbar = false;
    let mut frage_arbeitgeber = false;
    if arbeitnehmer {
        if neben > v("nebeneinkuenfte_grenze")? {
            fall = Some("§ 46 Abs. 2 Nr. 1 EStG");
        }
        for (_, person) in h.personen.iter().enumerate().filter(|(i, _)| eigene(*i)) {
            // § 46 Abs. 2 Nr. 2 EStG: wages from several employers for the same time, unless the
            // last employer added them up (§ 38 Abs. 3a Satz 7 EStG); the Steuerklasse decides nothing.
            let mit_zeit: Vec<_> = person.lohn.iter().filter_map(|l| Some((l.von?, l.bis?))).collect();
            if person.lohn.len() > 1 && !person.lohn.iter().all(|l| l.zusammengerechnet) {
                let nebeneinander = if mit_zeit.len() == person.lohn.len() {
                    Some(
                        mit_zeit
                            .iter()
                            .enumerate()
                            .any(|(i, a)| mit_zeit.iter().skip(i + 1).any(|b| a.0 <= b.1 && b.0 <= a.1)),
                    )
                } else {
                    person.zeitgleich_mehrere_arbeitgeber
                };
                match nebeneinander {
                    Some(true) => fall = fall.or(Some("§ 46 Abs. 2 Nr. 2 EStG")),
                    Some(false) => {}
                    None => frage_arbeitgeber = true,
                }
            }
            if gewaehlt == Veranlagungsart::Zusammenveranlagung
                && werte.iter().all(|w| w.lohn > Z)
                && person
                    .lohn
                    .iter()
                    .any(|l| matches!(l.steuerklasse.as_deref(), Some("V" | "VI")) || l.faktor)
            {
                fall = fall.or(Some("§ 46 Abs. 2 Nr. 3a EStG"));
            }
            if person.lohn.iter().any(|l| l.freibetrag) {
                let pb = p.d("tarif", "grundfreibetrag")? + p.d("arbeitnehmer", "pauschbetrag")?;
                let sp = p.d("sonderausgaben", "pauschbetrag")?;
                // "bei Ehegatten, die die Voraussetzungen des § 26 Absatz 1 erfüllen", whatever they choose.
                let grenze = if zusammen_moeglich(h) {
                    dec(2) * p.d("tarif", "grundfreibetrag")? + p.d("arbeitnehmer", "pauschbetrag")? + dec(2) * sp
                } else {
                    pb + sp
                };
                let lohn: Decimal = werte
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| eigene(*i))
                    .map(|(_, w)| w.lohn)
                    .sum();
                if lohn > grenze {
                    fall = fall.or(Some("§ 46 Abs. 2 Nr. 4 EStG"));
                }
            }
            for l in &person.lohn {
                if let Some(vp) = l.vorsorgepauschale {
                    let abziehbar = ab::basisbeitraege(p, l.kv, true, l.pv)?;
                    if vp > abziehbar {
                        nicht_bestimmbar = true;
                    }
                }
            }
        }
    } else {
        let grenze = p.d("tarif", "grundfreibetrag")?
            * if gewaehlt == Veranlagungsart::Zusammenveranlagung {
                dec(2)
            } else {
                dec(1)
            };
        if gde > grenze {
            fall = Some("§ 56 Satz 1 EStDV");
        }
    }
    // Anlage KAP (kb anlage-kap.md, "Ergebnis"): income without withholding obliges whatever § 46
    // says (§ 32d Abs. 3 Satz 3), so does Kirchensteuer not withheld (§ 51a Abs. 2e Satz 3 EStG).
    for (_, x) in h.personen.iter().enumerate().filter(|(i, _)| eigene(*i)) {
        let k = &x.kapital;
        if k.foreign.iter().any(|f| f.kind != kap::ForeignKind::InvestmentFund) {
            fall = fall.or(Some("§ 32d Abs. 3 EStG"));
        }
        if x.kirchensteuerpflichtig
            && k.steuerbescheinigungen
                .iter()
                .any(|b| b.kapitalertragsteuer > Z && b.kirchensteuer.is_zero())
        {
            fall = fall.or(Some("§ 51a Abs. 2e Satz 3 EStG"));
        }
    }
    let art = match (fall, nicht_bestimmbar, frage_arbeitgeber) {
        (Some(_), _, _) => PflichtArt::Pflicht,
        (None, false, false) => PflichtArt::Antrag,
        (None, nr3, arbeitgeber) => {
            if nr3 {
                push(
                    offen_alle,
                    Offen {
                        person: nur,
                        ..PFLICHT_NR3
                    },
                );
            }
            if arbeitgeber {
                push(
                    offen_alle,
                    Offen {
                        person: nur,
                        ..MEHRERE_ARBEITGEBER
                    },
                );
            }
            PflichtArt::NichtBestimmbar
        }
    };
    Ok(Pflicht {
        art,
        fall: fall
            .unwrap_or(if nicht_bestimmbar {
                "§ 46 Abs. 2 Nr. 2 und 3 EStG"
            } else {
                "§ 46 Abs. 2 Nr. 8 EStG"
            })
            .to_string(),
        frist: match art {
            PflichtArt::Antrag => Some(datum("frist_antrag")?),
            PflichtArt::Pflicht => Some(datum("frist_pflicht")?),
            PflichtArt::NichtBestimmbar => None,
        },
        elektronisch_pflicht: gewinn && !(arbeitnehmer && neben <= v("nebeneinkuenfte_grenze")?),
        nebeneinkuenfte: neben,
    })
}

/// An amount as German text, "10.710,00".
fn euro_text(b: Decimal) -> String {
    let mut x = b;
    x.rescale(2);
    let t = x.to_string();
    let (ganz, cent) = t.split_once('.').unwrap_or((&t, "00"));
    let mut g = String::new();
    for (i, c) in ganz.chars().enumerate() {
        if i > 0 && (ganz.len() - i) % 3 == 0 {
            g.push('.');
        }
        g.push(c);
    }
    format!("{g},{cent}")
}

/// The Anlage V of one object for `jahr`: every line in full euro, the checks and the attribution.
pub fn anlage_v(p: &Parameter, jahr: i32, objekt: usize, m: &Mietobjekt) -> Result<AnlageV, Fehlt> {
    let mut v = AnlageV {
        objekt,
        ..Default::default()
    };
    let z = an::zeile;
    let massnahmen: Vec<Massnahme> = m.erhaltung.iter().map(|e| e.massnahme.clone()).collect();
    v.anschaffungsnah = an::anschaffungsnah(p, m.gebaeudeanteil, m.uebergang, &massnahmen)?;
    let im_zeitraum = |e: &Erhaltung| {
        !e.massnahme.nicht_mitzuzaehlen
            && e.massnahme.leistung >= m.uebergang
            && e.massnahme.leistung <= v.anschaffungsnah.zeitraum_bis
    };
    // Above the limit every counted measure is Herstellungskosten (BMF vom 26.01.2026): it raises
    // the base (gross where no Vorsteuer is deductible) as if spent on 1 January; amounts deducted
    // in earlier years are named, closed years are not recomputed.
    v.abschreibung_basis = m.gebaeudeanteil;
    if v.anschaffungsnah.ueberschritten {
        for e in m.erhaltung.iter().filter(|e| im_zeitraum(e) && e.bezahlt <= jahr) {
            let betrag = match (m.vorsteuerabzug, e.massnahme.brutto) {
                (false, Some(b)) => b,
                _ => e.massnahme.netto,
            };
            v.abschreibung_basis += betrag;
            if e.bezahlt < jahr && e.verteilung_jahre.is_none() {
                v.hinweise.push(format!(
                    "Die {j} sofort abgezogenen {b} Euro sind ebenfalls Herstellungskosten; der Bescheid {j} ist zu ändern. Das ist Sache des Nutzers gegenüber dem Finanzamt, das Programm rechnet {j} nicht neu.",
                    j = e.bezahlt,
                    b = euro_text(betrag)
                ));
            }
        }
    }
    let ganzes_jahr = m.uebergang <= NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap_or(m.uebergang)
        && m.vermietung_ende.is_none_or(|e| e.year() > jahr);
    let jahre_bisher = (jahr - m.uebergang.year()) as i64;
    let afa = match an::afa(p, v.abschreibung_basis, m.fertigstellung, ganzes_jahr, jahre_bisher)? {
        Ok(a) => a,
        Err(o) => {
            v.offen.push(o);
            Z
        }
    };
    let ende = m.vermietung_ende.map(|e| e.year());
    let mut sofort = Z;
    let mut verteilt_neu = (Z, Z);
    let mut anteile: BTreeMap<u32, Decimal> = BTreeMap::new();
    for e in &m.erhaltung {
        if v.anschaffungsnah.ueberschritten && im_zeitraum(e) {
            continue; // Herstellungskosten: only through the depreciation.
        }
        match e.verteilung_jahre {
            None if e.bezahlt == jahr => sofort += e.massnahme.netto,
            None => {}
            Some(n) => {
                let a = an::verteilter_anteil(p, e.massnahme.netto, n, e.bezahlt, jahr, ende)?;
                if e.bezahlt == jahr {
                    verteilt_neu.0 += e.massnahme.netto;
                    verteilt_neu.1 += a;
                } else if a != Z {
                    // Lines 63, 66, 69, 72 for the four previous years.
                    let zeile = 72 - 3 * (jahr - 1 - e.bezahlt) as i64;
                    *anteile.entry(zeile.max(63) as u32).or_default() += a;
                }
            }
        }
    }
    let fahrten = match &m.fahrten {
        Some(f) => {
            let (_, b, vermerk) = an::fahrten_mietobjekt(p, f.anzahl, f.einfache_km, f.regelmaessig)?;
            v.offen.extend(vermerk);
            b
        }
        None => Z,
    };
    let mut zeilen: BTreeMap<u32, Decimal> = BTreeMap::new();
    let mut setze = |n: u32, b: Decimal| {
        if b != Z {
            zeilen.insert(n, z(b));
        }
    };
    setze(15, m.miete);
    setze(20, m.umlagen);
    setze(21, m.nachzahlung);
    setze(35, afa);
    setze(48, m.zinsen);
    setze(55, sofort);
    setze(57, verteilt_neu.0);
    setze(60, verteilt_neu.1);
    for (n, b) in &anteile {
        setze(*n, *b);
    }
    setze(75, m.umgelegte_kosten);
    setze(78, m.nicht_umgelegte_kosten);
    setze(82, m.sonstige_kosten + fahrten);
    let einnahmen: Decimal = [15, 20, 21].iter().filter_map(|n| zeilen.get(n)).sum();
    let wk: Decimal = [35, 48, 55, 60, 63, 66, 69, 72, 75, 78, 82]
        .iter()
        .filter_map(|n| zeilen.get(n))
        .sum();
    zeilen.insert(32, einnahmen);
    zeilen.insert(83, wk);
    if let Some(vm) = &m.vergleichsmiete {
        match an::verbilligt(
            p,
            vm.miete,
            vm.umlagen,
            vm.ortsuebliche_kaltmiete,
            vm.umlagefaehige_kosten,
            wk,
        )? {
            Ok(x) => {
                if let Some(k) = x.kuerzung_prozent {
                    zeilen.insert(87, k);
                }
                v.verbilligt = Some(x);
            }
            Err(o) => v.offen.push(o),
        }
    }
    v.ueberschuss = einnahmen - wk;
    zeilen.insert(85, v.ueberschuss);
    // The Finanzamt reduces by line 87; the attribution uses the reduced Werbungskosten.
    let ergebnis = match v.verbilligt.as_ref().and_then(|x| x.kuerzung_prozent.map(|_| x)) {
        Some(x) => einnahmen - x.abziehbare_werbungskosten.unwrap_or(wk),
        None => v.ueberschuss,
    };
    let a = z(ergebnis * m.anteil_a_prozent / dec(100));
    v.zurechnung = [a, z(ergebnis) - a];
    zeilen.insert(86, z(ergebnis));
    v.zeilen = zeilen;
    v.nicht_abgezogen = vec![];
    Ok(v)
}

/// Sections of the interview and the Angaben each holds, for the effect of a section.
pub const ABSCHNITTE: &[&str] = &[
    "personen",
    "arbeit",
    "wege",
    "arbeitsmittel",
    "vorsorge",
    "kinder",
    "spenden",
    "haushalt",
    "agb",
    "vermietung",
    "renten",
    "betriebe",
    "kapital",
    "pruefung",
];

/// The app's strings of the interview: the one source of the section titles (`es.s.<section>`).
const APP_STRINGS: &str = include_str!("../../../app/src/lib/strings/est.ts");

/// The title of a section of the interview as the app shows it, German or English.
pub fn section_title(section: &str, english: bool) -> Option<&'static str> {
    let line = APP_STRINGS.lines().find_map(|l| {
        l.trim()
            .strip_prefix("'es.s.")?
            .strip_prefix(section)?
            .strip_prefix("': {")
    })?;
    let tag = if english { "en: '" } else { "de: '" };
    let rest = &line[line.find(tag)? + tag.len()..];
    rest.find('\'').map(|e| &rest[..e])
}

/// A section of the interview with its title in the caller's language.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstSectionRef")]
pub struct SectionRef {
    pub section: &'static str,
    pub title: &'static str,
}

impl SectionRef {
    pub fn new(section: &'static str, english: bool) -> Self {
        let title = section_title(section, english).unwrap_or(section);
        Self { section, title }
    }
}

/// The household without the Angaben of one section (the effect of a section is the result with
/// them minus the result without them: two full computations).
pub fn ohne(h: &Haushalt, abschnitt: &str) -> Haushalt {
    let mut h = h.clone();
    let weg = |h: &mut Haushalt, arten: &[AufwandArt]| h.aufwendungen.retain(|a| !arten.contains(&a.art));
    match abschnitt {
        "wege" => h.personen.iter_mut().for_each(|p| {
            p.wege = None;
            p.tage_zu_hause = 0;
        }),
        "arbeitsmittel" => h.personen.iter_mut().for_each(|p| {
            p.arbeitsmittel = Z;
            p.fortbildung = Z;
            p.kontofuehrung = Z;
            p.weitere_werbungskosten = Z;
        }),
        "vorsorge" => {
            h.personen.iter_mut().for_each(|p| p.vorsorge = Vorsorge::default());
            weg(&mut h, &[AufwandArt::SonstigeVorsorge]);
        }
        "kinder" => {
            h.kinder.clear();
            weg(&mut h, &[AufwandArt::Kinderbetreuung]);
        }
        "spenden" => weg(&mut h, &[AufwandArt::Spende]),
        "haushalt" => weg(
            &mut h,
            &[
                AufwandArt::Handwerker,
                AufwandArt::HaushaltsnaheDienstleistung,
                AufwandArt::Minijob,
            ],
        ),
        "agb" => weg(&mut h, &[AufwandArt::Krankheitskosten]),
        "vermietung" => h.mietobjekte.clear(),
        "renten" => h.personen.iter_mut().for_each(|p| p.renten.clear()),
        "betriebe" => h.personen.iter_mut().for_each(|p| p.betriebe.clear()),
        "kapital" => h.personen.iter_mut().for_each(|p| p.kapital = kap::Kapital::default()),
        _ => {}
    }
    h
}

/// The outcome of the chosen Veranlagungsart: credited minus assessed (Erstattung positive); for
/// Einzelveranlagung of spouses the sum of both.
pub fn ausgang(e: &Ergebnis) -> Decimal {
    match e.gewaehlte() {
        Some(r) => r.erstattung,
        None => e.einzeln.iter().map(|r| r.erstattung).sum(),
    }
}

/// The declared side of the comparison with the Einkommensteuerbescheid (kb
/// einkommensteuer/einkommensteuerbescheid-vergleich.md, "Vergleichszeilen des
/// Einkommensteuerbescheids"): the values of one computation by the keys of the rule data
/// `einkommensteuer bescheidvergleich`. A line per Person carries `_person_a` or `_person_b` when the
/// computation holds two Personen. The credited Lohnsteuer is the sum of its certificates per Person
/// rounded up to full euro (§ 36 Abs. 3 EStG); the credited Zuschläge are rounded up too when
/// `zuschlaege_aufrunden` (the configured rule). The Abrechnung is computed by the comparison.
pub fn bescheidvergleich(h: &Haushalt, r: &Rechnung, zuschlaege_aufrunden: bool) -> BTreeMap<String, Decimal> {
    let auf = |x: Decimal| x.round_dp_with_strategy(0, rust_decimal::RoundingStrategy::ToPositiveInfinity);
    let zuschlag = |x: Decimal| if zuschlaege_aufrunden { auf(x) } else { x };
    let mut w = BTreeMap::new();
    let zwei = r.personen.len() == 2;
    for (j, i) in r.personen.iter().enumerate() {
        let s = match (zwei, i) {
            (false, _) => "",
            (true, 0) => "_person_a",
            (true, _) => "_person_b",
        };
        let e = r.einkuenfte.get(j).cloned().unwrap_or_default();
        let lohn = |f: fn(&Lohnsteuerbescheinigung) -> Decimal| -> Decimal {
            h.personen.get(*i).into_iter().flat_map(|p| &p.lohn).map(f).sum()
        };
        for (k, v) in [
            ("einkuenfte_nichtselbstaendige_arbeit", e.nichtselbstaendig),
            ("einkuenfte_selbstaendige_arbeit", e.selbstaendig),
            ("einkuenfte_gewerbebetrieb", e.gewerbe),
            ("einkuenfte_vermietung_verpachtung", e.vermietung),
            ("sonstige_einkuenfte", e.sonstige),
            ("anzurechnende_lohnsteuer", auf(lohn(|l| l.lohnsteuer))),
            (
                "anzurechnender_solidaritaetszuschlag",
                zuschlag(lohn(|l| l.solidaritaetszuschlag)),
            ),
            (
                "anzurechnende_kirchensteuer_zur_lohnsteuer",
                zuschlag(lohn(|l| l.kirchensteuer)),
            ),
        ] {
            w.insert(format!("{k}{s}"), v);
        }
    }
    let freibetraege = r
        .guenstigerpruefung
        .as_ref()
        .filter(|g| g.freibetraege_abgezogen)
        .map_or(Z, |g| g.freibetraege);
    for (k, v) in [
        ("entlastungsbetrag_alleinerziehende", r.entlastungsbetrag),
        ("sonderausgaben", r.sonderausgaben.summe),
        ("aussergewoehnliche_belastungen", r.aussergewoehnliche_belastungen),
        ("freibetraege_kinder", freibetraege),
        ("zu_versteuerndes_einkommen", r.zu_versteuerndes_einkommen),
        ("tarifliche_einkommensteuer", r.tarifliche_einkommensteuer),
        (
            "steuerermaessigung_35",
            r.ermaessigung_35.as_ref().map_or(Z, |e| e.ermaessigung),
        ),
        ("weitere_steuerermaessigungen", r.ermaessigung_35a),
        ("hinzurechnung_kindergeld", r.hinzurechnung_kindergeld),
        ("festzusetzende_einkommensteuer", r.festzusetzende_einkommensteuer),
        ("solidaritaetszuschlag", r.solidaritaetszuschlag),
    ] {
        w.insert(k.into(), v);
    }
    if let Some(k) = r.kirchensteuer {
        w.insert("kirchensteuer".into(), k);
    }
    w
}

#[cfg(test)]
mod section_title_tests {
    /// Every section a card or a question names has its title in German and English.
    #[test]
    fn every_section_has_a_title_in_both_languages() {
        for s in super::ABSCHNITTE {
            for english in [false, true] {
                let t = super::section_title(s, english);
                assert!(
                    t.is_some_and(|t| !t.is_empty() && !t.contains('\\')),
                    "{s} english={english}"
                );
            }
        }
    }
}
