//! The rule data of this block, read from the loaded Regelwerk versions: the Kontenrahmen, the
//! Steuerschlüssel and the Kategorien, typed. The tax arithmetic that the keys need (tax of a
//! line, the day that decides the Meldezeitraum) lives here too.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Kind, Scope};
use decuma_core::Betrag;
use decuma_regelwerk::Art;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::internal;

/// The rule sets this block uses (`kennung` within their `art`).
pub const KONTENRAHMEN: &str = "skr04";
pub const STEUERSCHLUESSEL: &str = "standard";
pub const KATEGORIEN: &str = "dienstleistung";

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Quelle {
    pub url: String,
    pub abgerufen_am: NaiveDate,
}

/// A loaded version: its range, source and entries.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RegelnVersion")]
pub struct Version {
    pub kennung: String,
    pub gueltig_ab: NaiveDate,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
    /// Internal (ADR 0039): kept, never serialised.
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub verifikation: Value,
    #[serde(skip)]
    pub inhalt: Vec<Value>,
}

impl Version {
    pub fn eintraege<T: serde::de::DeserializeOwned>(&self) -> Result<Vec<T>, Error> {
        self.inhalt
            .iter()
            .map(|v| serde_json::from_value(v.clone()).map_err(internal))
            .collect()
    }
}

pub async fn version(ctx: &mut Ctx, art: &str, kennung: &str, datum: NaiveDate) -> Result<Version, Error> {
    let r = decuma_regelwerk::gueltig_lesen(ctx, art, kennung, datum)
        .await?
        .ok_or_else(|| {
            Error::new(Code::Validation, format!("no {art} {kennung} is valid on {datum}"))
                .de(format!(
                    "Für den {} gilt kein Regelwerk {art} {kennung}.",
                    crate::DE.tag(datum)
                ))
                .next("Choose a date inside the range of the loaded rule data (rule_data.versions).")
                .next_de("Wähle ein Datum, für das Regeln geladen sind.")
        })?;
    Ok(Version {
        kennung: kennung.into(),
        gueltig_ab: r.gueltig_ab,
        quelle_url: r.quelle_url,
        abgerufen_am: r.abgerufen_am,
        verifikation: r.verifikation,
        inhalt: serde_json::from_value(r.inhalt).map_err(internal)?,
    })
}

pub use decuma_regelwerk::{NACHTRAG, nachtrag_anwenden};

/// The exact version a Kontenplan started from.
pub(crate) async fn version_ab(ctx: &mut Ctx, art: &str, kennung: &str, ab: NaiveDate) -> Result<Version, Error> {
    let v = version(ctx, art, kennung, ab).await?;
    if v.gueltig_ab != ab {
        return Err(internal(format!("{art} {kennung} {ab} is not loaded")));
    }
    Ok(v)
}

/// A Konto of the Kontenrahmen.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KontoRegel {
    #[serde(rename = "schluessel")]
    pub nummer: String,
    pub bezeichnung: String,
    pub klasse: u8,
    pub art: String,
    pub posten: String,
    /// The key of the Gliederung position the Konto is anchored to.
    pub position: String,
    /// The position for a balance on the other side, where the publisher's list names one.
    #[serde(default)]
    pub position_gegenseite: Option<String>,
    pub norm: String,
    #[serde(default)]
    pub steuerschluessel: Option<String>,
    /// The number was checked against the publisher's list; false: only its range is documented.
    pub nummer_geprueft: bool,
    /// The function code asks the Kontenplan for (forderungen, verbindlichkeiten, bank, kasse,
    /// gesellschafter, privateinlage); at most one Konto per role.
    #[serde(default)]
    pub rolle: Option<String>,
    /// Another Kontenrahmen: the SKR04 Konto of the same content. Steuerschlüssel and Kategorien
    /// name their Konten in SKR04.
    #[serde(default)]
    pub skr04: Option<String>,
    /// Where the side of a Konto with `position_gegenseite` is decided: je_posten, je_bankkonto,
    /// je_gesellschafter (per claim or debt), saldiert_finanzamt (the tax Konten of one Finanzamt
    /// and year as one amount); none: by the balance of the Konto.
    #[serde(default)]
    pub seitenwechsel: Option<String>,
    /// The part of the equity of an Einzelunternehmen the Konto feeds: kapital, einlage, entnahme.
    #[serde(default)]
    pub eigenkapital: Option<String>,
    #[serde(default)]
    pub quelle: Option<Quelle>,
}

/// A position of the Gliederung (§§ 266, 275 HGB) with its number ranges per Kontenrahmen.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PositionRegel {
    pub schluessel: String,
    #[serde(default)]
    pub eltern: Option<String>,
    pub ebene: u8,
    pub bezeichnung: String,
    pub norm: String,
    #[serde(default)]
    pub bereiche: BTreeMap<String, Vec<String>>,
    /// A line the statute computes; no Konto.
    #[serde(default)]
    pub summe: bool,
    #[serde(default)]
    pub kleinst: Option<String>,
    #[serde(default)]
    pub kleinst_gegenseite: Option<String>,
    #[serde(default)]
    pub klein: Option<String>,
    /// Shown only in this form (klein, kleinst, keine).
    #[serde(default)]
    pub nur_form: Option<String>,
    /// The other-side position of the Personenkonten (five digits) in this position: a Debitor in
    /// credit, a Kreditor in debit.
    #[serde(default)]
    pub personenkonten_gegenseite: Option<String>,
    #[serde(default, skip_serializing)]
    pub quelle: Option<Quelle>,
}

pub const GLIEDERUNG: &str = "hgb";

/// The Gliederung valid on a day.
pub async fn gliederung(ctx: &mut Ctx, datum: NaiveDate) -> Result<(Version, Vec<PositionRegel>), Error> {
    let v = version(ctx, "gliederung", GLIEDERUNG, datum).await?;
    let e = v.eintraege()?;
    Ok((v, e))
}

/// A number range of rule data ("0500-0699", "1950", optionally ":soll" or ":haben").
pub fn im_bereich(bereich: &str, nummer: &str) -> bool {
    let b = bereich.split(':').next().unwrap_or(bereich);
    let (von, bis) = b.split_once('-').unwrap_or((b, b));
    // Sachkonten have four digits, Personenkonten five; a range holds numbers of its own length.
    nummer.len() == von.len() && von <= nummer && nummer <= bis
}

/// The position whose ranges of `kennung` hold the number (an own Konto's position).
pub fn position_der_nummer<'a>(g: &'a [PositionRegel], kennung: &str, nummer: &str) -> Option<&'a PositionRegel> {
    g.iter().find(|p| {
        p.bereiche
            .get(kennung)
            .is_some_and(|b| b.iter().any(|b| im_bereich(b, nummer)))
    })
}

/// A Steuerschlüssel: the treatment a Buchungszeile states.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SchluesselRegel {
    pub schluessel: String,
    pub bezeichnung: String,
    /// ausgang or eingang.
    pub richtung: String,
    /// Percent; none: no tax.
    #[serde(default)]
    pub satz: Option<Betrag>,
    pub behandlung: String,
    /// leistender or empfaenger; none: no tax.
    #[serde(default)]
    pub steuer_schuldet: Option<String>,
    /// The Konto of the tax owed.
    #[serde(default)]
    pub konto_steuer: Option<String>,
    /// The Konto of the Vorsteuer.
    #[serde(default)]
    pub konto_vorsteuer: Option<String>,
    /// leistung, leistung_und_rechnung, rechnung (the issue of the invoice, § 13 Abs. 1 Nr. 3
    /// UStG), rechnung_spaetestens_folgemonat, keine, or offen
    /// (the period is not documented in the sources: no deciding day is stored, the Buchung warns).
    pub meldezeitraum: String,
    /// The period rule holds under Istversteuerung too (§ 18b Satz 2 and 3 UStG do not tell Soll
    /// from Ist); without it an own tax-free or non-taxable turnover is refused under Ist.
    #[serde(default)]
    pub zeitraum_auch_bei_ist: bool,
    /// A payment before the performance decides the period instead (Anzahlung): § 13 Abs. 1 Nr. 1
    /// Buchst. a Satz 4, § 13b Abs. 4 Satz 2, § 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG.
    #[serde(default)]
    pub anzahlung_bei_zahlung: bool,
    // Internal: ADR 0039 gate
    /// Whether a payment before the performance decides the period is open in the sources: such a
    /// payment is refused.
    #[serde(default)]
    pub anzahlung_offen: bool,
    pub zusammenfassende_meldung: bool,
    /// Allowed on a Beleg without an invoice under §§ 14, 14a UStG (an Eigenbeleg).
    pub eigenbeleg_zulaessig: bool,
    /// The tax must be declared by a Kleinunternehmer too (§ 18 Abs. 4a UStG).
    pub erklaerung_auch_kleinunternehmer: bool,
    pub norm: String,
    #[serde(default)]
    pub hinweis: Option<String>,
    /// Markers a Nachtrag can add to a key (a list, ADR 0019 amendment): `erstattung_zeitraum_offen`,
    /// the period of a change of the base of this turnover (a refund) is open in the sources.
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub merkmale: Vec<String>,
    #[serde(default, skip_serializing)]
    pub quelle: Option<Quelle>,
}

impl SchluesselRegel {
    pub fn merkmal(&self, m: &str) -> bool {
        self.merkmale.iter().any(|x| x == m)
    }
    /// Vorsteuer is part of the treatment.
    pub fn vorsteuer(&self) -> bool {
        self.konto_vorsteuer.is_some()
    }
    /// Own turnover whose tax the Unternehmer owes: under Istversteuerung it arises at payment
    /// (§ 13 Abs. 1 Nr. 1 Buchst. b UStG).
    pub fn eigene_steuer(&self) -> bool {
        self.richtung == "ausgang"
            && self.steuer_schuldet.as_deref() == Some("leistender")
            && !self.zeitraum_auch_bei_ist
    }
    /// Vorsteuer that needs the invoice (§ 15 Abs. 1 Satz 1 Nr. 1 UStG): the period rule of
    /// performance and possession of the invoice.
    pub fn vorsteuer_aus_rechnung(&self) -> bool {
        self.vorsteuer() && self.meldezeitraum == "leistung_und_rechnung"
    }
    /// The line is the tax itself, without a Bemessungsgrundlage (§ 14c UStG): a tax Konto and no rate.
    pub fn nur_steuer(&self) -> bool {
        self.satz.is_none() && self.konto_steuer.is_some()
    }
}

/// A Kategorie: the sentence a user sees, standing for a Konto and a Steuerschlüssel per rate.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KategorieRegel {
    pub schluessel: String,
    pub satz: String,
    /// ausgabe or einnahme.
    pub richtung: String,
    pub konto: String,
    /// Rate ("19", "7", "0" without tax) to Steuerschlüssel.
    pub steuerschluessel: BTreeMap<String, String>,
    /// The question a capture must answer before it books (whether and what tax the Beleg
    /// shows): no rate is taken by default, not even the only one.
    #[serde(default)]
    pub nachfrage: Option<String>,
    /// The rate a capture form preselects for such a Kategorie (never booked without the answer).
    #[serde(default)]
    pub vorschlag: Option<String>,
    /// A Konto other than `konto` for the answer with this Steuerschlüssel (a platform fee that is
    /// a tax-free payment service books like a bank fee).
    #[serde(default)]
    pub konto_je_schluessel: BTreeMap<String, String>,
    /// A fee of a payment provider, a platform or intermediary, or a bank: never 7 percent (§ 12
    /// Abs. 2 UStG reduces none of these services; Nachtrag dienstleistung_nachtrag_1).
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub payment_or_platform_fee: bool,
    /// A rate the Beleg may show but the Kategorie does not book on its days: the Rückfrage asked
    /// instead of a proposal (a restaurant Beleg of 2025 with 7 percent for Speisen, #193).
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub rueckfrage_je_satz: BTreeMap<String, String>,
    /// A rate that, when every line of the Kategorie on the Beleg shows it and no other, is asked
    /// about instead of booked (a restaurant Beleg from 2026 with 19 percent on everything:
    /// Speisen at 19 percent or a flat "Speisen und Getränke"; nothing in Kennzahl 66).
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub rueckfrage_einziger_satz: Vec<SatzFrage>,
    /// Asked instead of booked when the Mandant is a Kleinunternehmer on the day (an
    /// intra-Community acquisition: whether a Kleinunternehmer owes the tax is not settled here).
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub rueckfrage_kleinunternehmer: Option<String>,
    /// Help texts shown with the Kategorie (where it applies and where not).
    #[serde(default)]
    pub help: Vec<String>,
    /// The knowledge base document the tax treatment rests on. Internal (ADR 0039).
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub kb: String,
    #[serde(default, skip_serializing)]
    pub quelle: Option<Quelle>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SatzFrage {
    pub satz: String,
    pub frage: String,
}

impl KategorieRegel {
    /// The Konto of a line booked with this Steuerschlüssel.
    pub fn konto_fuer(&self, schluessel: &str) -> &str {
        self.konto_je_schluessel.get(schluessel).unwrap_or(&self.konto)
    }
}

/// How far the tax of a supply the Mandant owes is deducted (the Merkmal of the single supply).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputTaxShare {
    Full,
    Partial,
    None,
}

/// What an unpaid section over the turn of the year asks before it is booked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YearTurn {
    /// Full deduction: the last day counts unasked.
    Nothing,
    /// Not full: proposal the last day.
    LastDay,
    /// Whether the Mandant has exempt turnovers, first.
    MasterDatum,
    /// The share of this supply, first.
    Share,
}

/// Judged per supply, not per Mandant (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Voller
/// Vorsteuerabzug"; § 13b Abs. 3, § 15 Abs. 1a, 1b, 2, 4 UStG; catalog ustva-rc-abschnitt-007): a
/// Kleinunternehmer in either year, a cut line, or with exempt turnovers a share that is not full.
pub fn year_turn(
    kleinunternehmer: bool,
    cut: bool,
    exempt_turnover: Option<bool>,
    exempt_booked: bool,
    share: Option<InputTaxShare>,
) -> YearTurn {
    if kleinunternehmer || cut {
        return YearTurn::LastDay;
    }
    match (exempt_turnover == Some(true), exempt_booked, share) {
        (false, true, _) => YearTurn::MasterDatum,
        (false, false, Some(InputTaxShare::None)) => YearTurn::LastDay,
        (false, false, _) | (true, _, Some(InputTaxShare::Full)) => YearTurn::Nothing,
        (true, _, None) => YearTurn::Share,
        (true, _, Some(_)) => YearTurn::LastDay,
    }
}

/// The keys valid on a day.
pub async fn schluessel(ctx: &mut Ctx, datum: NaiveDate) -> Result<(Version, Vec<SchluesselRegel>), Error> {
    let v = version(ctx, "steuerschluessel", STEUERSCHLUESSEL, datum).await?;
    let e = v.eintraege()?;
    Ok((v, e))
}

pub async fn kategorien(ctx: &mut Ctx, datum: NaiveDate) -> Result<(Version, Vec<KategorieRegel>), Error> {
    let v = version(ctx, "kategorie", KATEGORIEN, datum).await?;
    let mut e: Vec<KategorieRegel> = v.eintraege()?;
    // Further Kategorien in their own rule sets (Books 4: `ausgaben`).
    for kennung in WEITERE_KATEGORIEN {
        if let Ok(w) = version(ctx, "kategorie", kennung, datum).await {
            e.extend(w.eintraege::<KategorieRegel>()?);
        }
    }
    Ok((v, e))
}

/// Kategorien kept in rule sets of their own, beside `KATEGORIEN`.
/// The Steuerschlüssel of an expense without Vorsteuer.
pub const VST_KEINE: &str = "VST_KEINE";

pub const WEITERE_KATEGORIEN: [&str; 1] = ["ausgaben"];

pub(crate) fn konten(v: &Version) -> Result<Vec<KontoRegel>, Error> {
    v.eintraege()
}

/// The rate as a Kategorie names it: "19", "7", "0".
pub fn satz_text(satz: Option<Betrag>) -> String {
    satz.map(|s| s.normalize().to_string()).unwrap_or_else(|| "0".into())
}

/// Tax of a net amount to the cent, rounded half away from zero (kaufmännisch).
pub fn steuer_aus_netto(netto: Betrag, satz: Betrag) -> Betrag {
    (netto * satz / Betrag::ONE_HUNDRED).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// Tax contained in a gross amount to the cent, rounded half away from zero.
pub fn steuer_aus_brutto(brutto: Betrag, satz: Betrag) -> Betrag {
    (brutto * satz / (Betrag::ONE_HUNDRED + satz)).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// Whether the recipient owes the tax of this Kategorie (§ 13b UStG, an Erwerb), by the rule data of
/// the build: such an invoice shows no German tax, its net amount is what is paid.
pub fn recipient_owes(kategorie: &str) -> bool {
    static OWED: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
        let mut files = decuma_regelwerk::eingebaut();
        files.retain(|f| f.name.starts_with("kategorie-") || f.name.starts_with("steuerschluessel-"));
        let alle = decuma_regelwerk::inhalte(&files);
        let entries = |art| {
            alle.iter()
                .filter(move |v| v.0 == art)
                .flat_map(|v| v.3.as_array().into_iter().flatten())
        };
        let keys: BTreeSet<&str> = entries(Art::Steuerschluessel)
            .filter(|k| k["richtung"] == "eingang" && k["steuer_schuldet"] == "empfaenger")
            .filter_map(|k| k["schluessel"].as_str())
            .collect();
        entries(Art::Kategorie)
            .filter(|k| {
                let mut x = k["steuerschluessel"].as_object().into_iter().flat_map(|o| o.values());
                x.any(|s| s.as_str().is_some_and(|s| keys.contains(s)))
            })
            .filter_map(|k| k["schluessel"].as_str().map(String::from))
            .collect()
    });
    OWED.contains(kategorie)
}

fn monatsende_danach(tag: NaiveDate) -> NaiveDate {
    let (j, m) = if tag.month() >= 11 {
        (tag.year() + 1, tag.month() - 10)
    } else {
        (tag.year(), tag.month() + 2)
    };
    NaiveDate::from_ymd_opt(j, m, 1)
        .expect("first of a month")
        .pred_opt()
        .expect("a day before")
}

/// The days of a Beleg that can decide the Meldezeitraum of its lines.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tage {
    pub leistung: Option<NaiveDate>,
    /// The Ausstellungsdatum of the invoice; none for an Eigenbeleg, which is no invoice.
    pub rechnung: Option<NaiveDate>,
    /// The day the invoice came into the Unternehmer's possession, as the person states it.
    pub erhalten: Option<NaiveDate>,
    /// The day the Beleg came into Decuma: in possession at the latest then.
    pub eingang: Option<NaiveDate>,
}

fn monat(t: NaiveDate) -> (i32, u32) {
    (t.year(), t.month())
}

/// Whether the stated day of receipt decides the period of the Vorsteuer: without it the invoice
/// date and the Eingang in Decuma (the bounds of possession) give different calendar months, or a
/// bound is missing (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag des
/// Rechnungsbesitzes beim Nacherfassen", Regel 1).
pub fn besitz_entscheidet(t: &Tage) -> bool {
    match (t.leistung, t.rechnung, t.eingang) {
        (Some(l), Some(r), Some(g)) => monat(l.max(r)) != monat(l.max(g)),
        _ => true,
    }
}

/// What a latest provable day of possession decides (kb buchfuehrung/belegfunktion-und-
/// aufbewahrung.md, "Tag des Rechnungsbesitzes beim Nacherfassen", Nummer 4 and 6; catalog
/// re-eingang-033).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatestPossession {
    /// Every possible day gives the same period: nothing is asked.
    Decided,
    /// Several periods of one calendar year: a person who does not know the day may confirm the latest.
    LatestMayBeConfirmed,
    /// Several calendar years: the day is needed.
    DayNeeded,
}

/// The possible days run from the issue of the invoice to `latest`; each counts with the later of
/// supply and possession, for what was paid before the supply with the later of payment and
/// possession (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG).
pub fn latest_possession(
    supply: NaiveDate,
    issued: NaiveDate,
    latest: NaiveDate,
    paid: Option<NaiveDate>,
) -> LatestPossession {
    let (first, last) = (vorsteuer_day(supply, issued, paid), vorsteuer_day(supply, latest, paid));
    if monat(first) == monat(last) {
        LatestPossession::Decided
    } else if first.year() == last.year() {
        LatestPossession::LatestMayBeConfirmed
    } else {
        LatestPossession::DayNeeded
    }
}

/// The day the Vorsteuer counts on with a day of possession: the later of supply and possession,
/// for what was paid before the supply the later of payment and possession (§ 15 Abs. 1 Satz 1
/// Nr. 1 Satz 3 UStG).
pub fn vorsteuer_day(supply: NaiveDate, possession: NaiveDate, paid: Option<NaiveDate>) -> NaiveDate {
    paid.filter(|p| *p < supply).unwrap_or(supply).max(possession)
}

// kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag des Rechnungsbesitzes beim Nacherfassen",
// Nummer 2, 7 and 8; catalog re-eingang-049.
/// Why the day of possession is asked although neither its bounds nor a latest provable day decide
/// the period.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptAsked {
    /// The Mandant switched off "invoices are held from their invoice date".
    SettingOff,
    /// The period that results with the invoice date is transmitted: the invoice date would mean a
    /// berichtigte Voranmeldung, which the person decides.
    PeriodTransmitted,
    /// The possible periods lie in two calendar years.
    TwoCalendarYears,
}

/// Whether the invoice date counts as the day of possession by the Mandant's standing declaration
/// that invoices are held from their invoice date (`on`), with the latest possible day and whether
/// the period that results with the invoice date is transmitted. The invoice date is the earliest
/// possible day, so it never lies after a latest provable one.
pub fn invoice_date_counts(
    on: bool,
    supply: NaiveDate,
    issued: NaiveDate,
    latest: NaiveDate,
    paid: Option<NaiveDate>,
    transmitted: bool,
) -> Result<(), ReceiptAsked> {
    if !on {
        Err(ReceiptAsked::SettingOff)
    } else if latest_possession(supply, issued, latest, paid) == LatestPossession::DayNeeded {
        Err(ReceiptAsked::TwoCalendarYears)
    } else if transmitted {
        Err(ReceiptAsked::PeriodTransmitted)
    } else {
        Ok(())
    }
}

// kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag des Rechnungsbesitzes beim Nacherfassen",
// Nummer 1, 4, 7 and 8; catalog re-eingang-049, -051, -052.
/// What the setting "invoices are held from their invoice date" does for a Beleg without a day of
/// possession given by a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingDay {
    /// The bounds (Nummer 1) or a latest provable day (Nummer 4) decide the period: no day needed.
    Decided,
    /// The Belegdatum lies after the day the Beleg is proven to have been there (the latest provable
    /// day or the Eingang in Decuma): the date is doubtful and asked first, never taken.
    Doubtful,
    /// The day is asked although the setting exists (Nummer 8 or the setting is off).
    Asked(ReceiptAsked),
    /// The Belegdatum is the day of possession.
    Belegdatum,
}

/// The decision of the setting for a Beleg: `eingang` is the Eingang in Decuma, `proven` a latest
/// provable day of possession, `transmitted` whether the period of the Vorsteuer with the Belegdatum
/// as the day is transmitted. The setting never overrides Nummer 4 or a contradicting order of days.
#[allow(clippy::too_many_arguments)]
pub fn setting_day(
    on: bool,
    supply: NaiveDate,
    issued: NaiveDate,
    eingang: NaiveDate,
    proven: Option<NaiveDate>,
    paid: Option<NaiveDate>,
    transmitted: bool,
) -> SettingDay {
    let latest = proven.unwrap_or(eingang);
    if latest < issued || eingang < issued {
        return SettingDay::Doubtful;
    }
    let bounds = Tage {
        leistung: Some(supply),
        rechnung: Some(issued),
        erhalten: None,
        eingang: Some(eingang),
    };
    if !besitz_entscheidet(&bounds)
        || proven.is_some_and(|l| latest_possession(supply, issued, l, paid) == LatestPossession::Decided)
    {
        return SettingDay::Decided;
    }
    match invoice_date_counts(on, supply, issued, latest, paid, transmitted) {
        Ok(()) => SettingDay::Belegdatum,
        Err(a) => SettingDay::Asked(a),
    }
}

/// The day that decides the Meldezeitraum of a line, by the rule of its key. The Buchung date
/// never decides. Err names the missing (or contradictory) date.
///
/// - `leistung`: the day of the performance (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 1, § 13b Abs. 1,
///   § 18b Satz 3 UStG).
/// - `rechnung_spaetestens_folgemonat`: the invoice, at the latest the last day of the month
///   after the performance (§ 13 Abs. 1 Nr. 6, § 13b Abs. 2, § 18b Satz 2 UStG); without an
///   invoice (Eigenbeleg) that last day.
/// - `leistung_und_rechnung` (Vorsteuer): the period in which performance and possession of the
///   invoice are first both given (§ 15 Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt 15.2 Abs. 2 Satz 6
///   UStAE, kb umsatzsteuer/soll-und-istversteuerung.md). Possession lies between the invoice date
///   and the Eingang in Decuma; without the stated day of receipt the rule decides only when both
///   bounds give the same calendar month (the shortest Voranmeldungszeitraum, § 18 Abs. 2 UStG).
/// - `keine`, `offen`: no day.
pub fn meldedatum(regel: &SchluesselRegel, t: &Tage) -> Result<Option<NaiveDate>, &'static str> {
    match regel.meldezeitraum.as_str() {
        "keine" | "offen" => Ok(None),
        "leistung" => t.leistung.map(Some).ok_or("leistungsdatum"),
        "leistung_und_rechnung" => {
            let l = t.leistung.ok_or("leistungsdatum")?;
            let r = t.rechnung.ok_or("belegdatum")?;
            if let Some(e) = t.erhalten {
                if e < r || t.eingang.is_some_and(|g| e > g) {
                    return Err("rechnung_erhalten_am");
                }
                return Ok(Some(l.max(e)));
            }
            if besitz_entscheidet(t) {
                Err("rechnung_erhalten_am")
            } else {
                Ok(Some(l.max(r)))
            }
        }
        "rechnung" => t.rechnung.map(Some).ok_or("belegdatum"),
        "rechnung_spaetestens_folgemonat" => {
            let ende = monatsende_danach(t.leistung.ok_or("leistungsdatum")?);
            Ok(Some(t.rechnung.map_or(ende, |b| b.min(ende))))
        }
        _ => Err("meldezeitraum"),
    }
}

/// § 13b Abs. 3 UStG: a service under § 13b Abs. 1 or Abs. 2 Nr. 1 UStG performed continuously
/// over more than one year (`von` to `bis`): the tax arises at the latest at the end of each
/// calendar year in which it is performed (Abschnitt 13b.12 Abs. 2 UStAE), never only with the
/// final invoice (kb umsatzsteuer/steuerschluessel-und-kennzahlen.md, "Meldezeitraum je
/// Kennzahl"). Which part of the Entgelt falls on a year follows from no source: the person
/// answers it per year but the last (`je_jahr`), the last year takes the rest of `netto`. Returns
/// the deciding day and base per year, None when the rule does not apply; Err is the Rückfrage
/// naming the first year without an answer.
pub fn dauerleistung_13b(
    regel: &SchluesselRegel,
    netto: Betrag,
    von: NaiveDate,
    bis: NaiveDate,
    rechnung: Option<NaiveDate>,
    je_jahr: &BTreeMap<i32, Betrag>,
) -> Result<Option<Vec<(NaiveDate, Betrag)>>, Error> {
    // ponytail: the paragraph read from the key's norm; a field of the rule data if a third key needs it.
    let absatz = regel.norm.starts_with("§ 13b Abs. 1 ") || regel.norm.starts_with("§ 13b Abs. 2 Nr. 1 ");
    if !absatz || von.checked_add_months(chrono::Months::new(12)).is_none_or(|j| bis < j) {
        return Ok(None);
    }
    let mut out = vec![];
    let mut rest = netto;
    for jahr in von.year()..bis.year() {
        let Some(b) = je_jahr.get(&jahr) else {
            return Err(Error::new(
                Code::Validation,
                format!("the service runs from {von} to {bis}: the tax for the part performed in {jahr} is due with the end of {jahr}, not with the final invoice; which part of the Entgelt falls on {jahr} is not stated"),
            )
            .de(format!("Die Leistung läuft vom {} bis {}: Die Steuer für den {jahr} erbrachten Teil entsteht mit Ablauf des Jahres {jahr}, nicht erst mit der Schlussrechnung; welcher Teil des Entgelts auf {jahr} entfällt, ist nicht angegeben.", von.format("%d.%m.%Y"), bis.format("%d.%m.%Y")))
            .next(format!("Answer: which part of the Entgelt falls on the service actually performed in {jahr}, and what is it based on?"))
            .next_de(format!("Beantworte: Welcher Teil des Entgelts entfällt auf die {jahr} tatsächlich erbrachte Leistung, und worauf stützt sich die Angabe?")));
        };
        out.push((NaiveDate::from_ymd_opt(jahr, 12, 31).expect("a day"), *b));
        rest -= *b;
    }
    let ende = NaiveDate::from_ymd_opt(bis.year(), 12, 31).expect("a day");
    let t = Tage {
        leistung: Some(bis),
        rechnung,
        ..Default::default()
    };
    let tag = meldedatum(regel, &t).ok().flatten().map_or(ende, |d| d.min(ende));
    out.push((tag, rest));
    Ok(Some(out))
}

/// The Umsatzsteuer status of a Mandant on a day, from its master data.
#[derive(Clone, Copy, Debug, Default)]
pub struct Status {
    pub kleinunternehmer: bool,
    /// Besteuerung nach vereinnahmten Entgelten (§ 20 UStG). Unset counts as Soll: Ist needs the
    /// Finanzamt's permission (kb umsatzsteuer/soll-und-istversteuerung.md, "Bis zur Klärung
    /// Sollversteuerung anwenden").
    pub ist: bool,
}

pub async fn status(ctx: &mut Ctx, tag: NaiveDate) -> Result<Status, Error> {
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "select distinct on (feld) feld, wert from stammdaten_stand
         where gueltig_ab <= $1 and feld in ('kleinunternehmer', 'besteuerungsart') order by feld, gueltig_ab desc",
    )
    .bind(tag)
    .fetch_all(ctx.db())
    .await?;
    let wert = |f: &str| rows.iter().find(|(k, _)| k == f).map(|(_, v)| v.clone());
    Ok(Status {
        kleinunternehmer: wert("kleinunternehmer").and_then(|v| v.as_bool()) == Some(true),
        ist: wert("besteuerungsart").and_then(|v| v.as_str().map(|s| s == "ist")) == Some(true),
    })
}

/// A Steuerschlüssel as the queries show it, with its source.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Steuerschluessel {
    #[serde(flatten)]
    pub regel: SchluesselRegel,
    pub vorsteuer: bool,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kategorie {
    #[serde(flatten)]
    pub regel: KategorieRegel,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Gueltig{T}")]
pub struct Gueltig<T> {
    pub version: Version,
    #[serde(rename = "entries")]
    pub eintraege: Vec<T>,
}

fn quelle(eigene: &Option<Quelle>, v: &Version) -> (String, NaiveDate) {
    eigene.as_ref().map_or((v.quelle_url.clone(), v.abgerufen_am), |q| {
        (q.url.clone(), q.abgerufen_am)
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatumPayload {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
}

/// Query: the Steuerschlüssel valid on a day, with label and source.
pub struct SteuerschluesselGueltig;

impl Command for SteuerschluesselGueltig {
    const NAME: &'static str = "steuerschluessel.valid";
    const DESCRIPTION: &'static str =
        "The Steuerschlüssel valid on a day: treatment, rate, Meldezeitraum rule, tax Konten and source.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = DatumPayload;
    type Output = Gueltig<Steuerschluessel>;
    async fn handle(p: DatumPayload, ctx: &mut Ctx) -> Result<Gueltig<Steuerschluessel>, Error> {
        let (version, regeln) = schluessel(ctx, p.datum).await?;
        let eintraege = regeln
            .into_iter()
            .map(|r| {
                let (quelle_url, abgerufen_am) = quelle(&r.quelle, &version);
                Steuerschluessel {
                    vorsteuer: r.vorsteuer(),
                    regel: r,
                    quelle_url,
                    abgerufen_am,
                }
            })
            .collect();
        Ok(Gueltig { version, eintraege })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KategorienPayload {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// ausgabe or einnahme; none: both.
    #[serde(default)]
    #[serde(rename = "direction")]
    pub richtung: Option<String>,
}

/// Query: the Kategorien valid on a day.
pub struct KategorieListe;

impl Command for KategorieListe {
    const NAME: &'static str = "category.list";
    const DESCRIPTION: &'static str = "The Kategorien valid on a day: the sentence a user sees, its Konto and Steuerschlüssel per rate, and the knowledge it rests on.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = KategorienPayload;
    type Output = Gueltig<Kategorie>;
    async fn handle(p: KategorienPayload, ctx: &mut Ctx) -> Result<Gueltig<Kategorie>, Error> {
        let (version, regeln) = kategorien(ctx, p.datum).await?;
        let eintraege = regeln
            .into_iter()
            .filter(|k| p.richtung.as_ref().is_none_or(|r| *r == k.richtung))
            .map(|r| {
                let (quelle_url, abgerufen_am) = quelle(&r.quelle, &version);
                Kategorie {
                    regel: r,
                    quelle_url,
                    abgerufen_am,
                }
            })
            .collect();
        Ok(Gueltig { version, eintraege })
    }
}

pub(crate) fn quelle_konto(k: &KontoRegel, v: &Version) -> (String, NaiveDate) {
    quelle(&k.quelle, v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regel(meldezeitraum: &str) -> SchluesselRegel {
        SchluesselRegel {
            schluessel: "X".into(),
            bezeichnung: String::new(),
            richtung: "eingang".into(),
            satz: None,
            behandlung: String::new(),
            steuer_schuldet: None,
            konto_steuer: None,
            konto_vorsteuer: None,
            meldezeitraum: meldezeitraum.into(),
            zeitraum_auch_bei_ist: false,
            anzahlung_bei_zahlung: false,
            anzahlung_offen: false,
            zusammenfassende_meldung: false,
            eigenbeleg_zulaessig: true,
            erklaerung_auch_kleinunternehmer: false,
            norm: String::new(),
            hinweis: None,
            merkmale: vec![],
            quelle: None,
        }
    }

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn tage(l: Option<&str>, r: Option<&str>, erhalten: Option<&str>, eingang: Option<&str>) -> Tage {
        Tage {
            leistung: l.map(d),
            rechnung: r.map(d),
            erhalten: erhalten.map(d),
            eingang: eingang.map(d),
        }
    }

    /// § 13b Abs. 3 UStG (case ustva-rc-dauerleistung-001): 18 months from 01.07.2026, invoice
    /// 10.01.2028. Without the part of 2026 a Rückfrage, never the whole amount with the invoice;
    /// answered, the tax of each year is due on 31.12. (December Voranmeldung); a service of
    /// exactly one year and a key of § 13b Abs. 2 Nr. 3 keep their own rule.
    #[test]
    fn dauerleistung_ueber_ein_jahr() {
        let mut r = regel("rechnung_spaetestens_folgemonat");
        r.norm = "§ 13b Abs. 2 Nr. 1 und Abs. 5 Satz 1 UStG".into();
        let x = |r: &SchluesselRegel, von, bis, je: &[(i32, i64)]| {
            let m: BTreeMap<i32, Betrag> = je.iter().map(|(j, b)| (*j, Betrag::from(*b))).collect();
            dauerleistung_13b(r, Betrag::from(18000), d(von), d(bis), Some(d("2028-01-10")), &m)
        };
        let e = x(&r, "2026-07-01", "2027-12-31", &[]).unwrap_err();
        assert!(e.next_step_de.unwrap().contains("2026 tatsächlich erbrachte Leistung"));
        assert_eq!(
            x(&r, "2026-07-01", "2027-12-31", &[(2026, 6000)]).unwrap(),
            Some(vec![
                (d("2026-12-31"), Betrag::from(6000)),
                (d("2027-12-31"), Betrag::from(12000))
            ])
        );
        assert_eq!(x(&r, "2026-07-01", "2027-06-30", &[]).unwrap(), None);
        r.norm = "§ 13b Abs. 2 Nr. 3 und Abs. 5 Satz 1 UStG".into();
        assert_eq!(x(&r, "2026-07-01", "2027-12-31", &[]).unwrap(), None);
    }

    /// The deciding day of each rule, and tax to the cent rounded half away from zero.
    #[test]
    fn meldedatum_and_tax_follow_the_rule_of_the_key() {
        let r = regel("rechnung_spaetestens_folgemonat");
        let t = |l, b| meldedatum(&r, &tage(l, b, None, None));
        assert_eq!(t(Some("2026-01-20"), None), Ok(Some(d("2026-02-28"))), "no invoice");
        assert_eq!(t(Some("2026-12-05"), Some("2027-03-01")), Ok(Some(d("2027-01-31"))));
        assert_eq!(t(Some("2026-01-20"), Some("2026-01-25")), Ok(Some(d("2026-01-25"))));
        assert_eq!(meldedatum(&regel("keine"), &Tage::default()), Ok(None));
        assert_eq!(meldedatum(&regel("offen"), &Tage::default()), Ok(None));
        let b = |s: &str| s.parse::<Betrag>().unwrap();
        assert_eq!(steuer_aus_netto(b("10.05"), b("19")), b("1.91"), "1.9095 rounds up");
        assert_eq!(
            steuer_aus_netto(b("0.50"), b("7")),
            b("0.04"),
            "0.035 rounds away from zero"
        );
        assert_eq!(steuer_aus_brutto(b("119.00"), b("19")), b("19.00"));
        assert_eq!(satz_text(Some(b("19.00"))), "19");
    }

    /// Vorsteuer: the period in which performance and possession of the invoice first meet
    /// (Abschnitt 15.2 Abs. 2 Satz 6 UStAE). Possession lies between invoice date and Eingang; the
    /// rule decides alone only when both bounds fall into one month, else it asks for the day.
    #[test]
    fn vorsteuer_waits_for_performance_and_possession_of_the_invoice() {
        let r = regel("leistung_und_rechnung");
        let t = |l, b, e, g| meldedatum(&r, &tage(l, b, e, g));
        let (l, b) = (Some("2026-03-09"), Some("2026-03-10"));
        assert_eq!(
            t(l, b, None, Some("2026-03-31")),
            Ok(Some(d("2026-03-10"))),
            "same month"
        );
        assert_eq!(
            t(l, b, None, Some("2026-04-02")),
            Err("rechnung_erhalten_am"),
            "months differ"
        );
        assert_eq!(
            t(l, b, Some("2026-03-28"), Some("2026-04-02")),
            Ok(Some(d("2026-03-28")))
        );
        assert_eq!(
            t(l, b, Some("2026-03-01"), Some("2026-04-02")),
            Err("rechnung_erhalten_am"),
            "before the invoice"
        );
        assert_eq!(
            t(l, b, Some("2026-04-03"), Some("2026-04-02")),
            Err("rechnung_erhalten_am"),
            "after the Eingang"
        );
        assert_eq!(
            t(Some("2026-04-01"), b, None, Some("2026-04-02")),
            Ok(Some(d("2026-04-01"))),
            "performance last"
        );
        assert_eq!(t(None, b, None, None), Err("leistungsdatum"));
        assert_eq!(t(l, None, None, None), Err("belegdatum"), "no invoice, no Vorsteuer");
    }
}

/// The table of catalog ustva-rc-abschnitt-007 (numbers 1 to 7 and 9; 8 stays in one year).
#[test]
fn the_turn_of_the_year_is_asked_per_supply() {
    use InputTaxShare as S;
    use YearTurn as T;
    for (nr, ku, cut, exempt, booked, share, soll) in [
        (1, false, false, Some(false), false, Some(S::Full), T::Nothing),
        (2, true, false, Some(false), false, Some(S::None), T::LastDay),
        (3, true, false, Some(false), false, Some(S::Full), T::LastDay),
        (4, false, false, Some(true), false, Some(S::Full), T::Nothing),
        (5, false, false, Some(true), false, Some(S::Partial), T::LastDay),
        (6, false, false, Some(true), false, None, T::Share),
        (7, false, false, Some(false), true, Some(S::Full), T::MasterDatum),
        (9, false, true, Some(false), false, Some(S::Full), T::LastDay),
    ] {
        assert_eq!(year_turn(ku, cut, exempt, booked, share), soll, "Nr. {nr}");
    }
}
