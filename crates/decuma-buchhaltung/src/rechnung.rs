//! Books 3: the Rechnung. An Entwurf has no number and lives outside the Journal;
//! `invoice.issue` gives it the next number of its Nummernkreis, renders and stores the PDF
//! as its Beleg and posts the Buchung against Forderungen through the capture of Books 1, so the
//! Offener Posten of Books 2 arises. An issued Rechnung never changes (a trigger refuses it);
//! Storno- and Korrekturrechnung are new Rechnungen that name it. Own and delivered Rechnungen keep
//! their numbers, judged per source (ADR 0029).

use std::collections::BTreeSet;

use chrono::{Datelike, Duration, NaiveDate};
use decuma_belege::Ablage;
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache, Target};
use decuma_core::{Betrag, Uuid};
use decuma_ports::{Anhang, Nachricht, Postausgang};
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::erfassung::{BelegdatenEingabe, Bezahlt, Erfassung, ZeileErfassung};
use crate::partner::{self, EFormat, Geschaeftspartner, Kundenart, ProduktArt, Sitz};
use crate::pdf::{self, BREITE, Dokument, RAND};
use crate::regeln::{self, KategorieRegel, satz_text, steuer_aus_netto};
use crate::{actor_json, betrieb, internal, json, not_found, validation};

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PositionEingabe {
    #[serde(default)]
    #[serde(rename = "product_id", alias = "produkt_id")]
    pub produkt_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "name")]
    pub bezeichnung: Option<String>,
    #[serde(default = "eins")]
    #[serde(rename = "quantity", alias = "menge")]
    pub menge: Betrag,
    #[serde(default)]
    #[serde(rename = "unit", alias = "einheit")]
    pub einheit: Option<String>,
    #[serde(default)]
    #[serde(rename = "net_price", alias = "preis_netto")]
    pub preis_netto: Option<Betrag>,
    #[serde(default)]
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    /// The kind of service, for the place of a service to a Kunde abroad without a chosen Kategorie
    /// (§ 3a UStG); without it such a position asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_kind: Option<ServiceKind>,
    /// on_site: where the service is performed; property: where the Grundstück lies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performed_in: Option<Sitz>,
}

// Internal: kb umsatzsteuer/leistungsort-dienstleistungen-ausland.md, "Folgen für die Software".
/// The kind of a service as far as its place depends on it: the fixed list the person chooses
/// from; the product never classifies a service itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    /// A service of the catalog of § 3a Abs. 4 Satz 2 Nr. 1 to 10 UStG (consulting, translation,
    /// advertising, rights, data processing, information, ...).
    Catalog,
    /// Teaching, a lecture, a cultural or scientific service performed on site (§ 3a Abs. 3 Nr. 3
    /// Satz 1 UStG); `performed_in` says where.
    OnSite,
    /// The same streamed or otherwise made available virtually (§ 3a Abs. 3 Nr. 3 Satz 2 UStG).
    Streamed,
    /// A service connected with a Grundstück (§ 3a Abs. 3 Nr. 1 UStG); `performed_in` says where
    /// it lies.
    Property,
    /// A service supplied electronically, automated (§ 3a Abs. 5 UStG).
    Electronic,
    /// None of these.
    Other,
}

fn eins() -> Betrag {
    Betrag::ONE
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Leistungszeitraum {
    pub von: NaiveDate,
    pub bis: NaiveDate,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RechnungEingabe {
    /// Only for invoice.update_draft.
    #[serde(default)]
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Option<Uuid>,
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "customer_id")]
    pub kunde_id: Uuid,
    #[serde(rename = "line_items", alias = "positionen")]
    pub positionen: Vec<PositionEingabe>,
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
    #[serde(default)]
    #[serde(rename = "supply_period", alias = "leistungszeitraum")]
    pub leistungszeitraum: Option<Leistungszeitraum>,
    #[serde(default)]
    pub zahlungsziel_tage: Option<i32>,
    /// Markdown: paragraphs, # headings, - lists, **bold**; no HTML, nothing fetched.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    #[serde(rename = "quote_id")]
    pub angebot_id: Option<Uuid>,
    /// The Entgelt is agreed per month (Teilleistungen): the period is split per month, each part
    /// executed at its month's end (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 2 und 3 UStG).
    #[serde(default)]
    pub teilleistungen: bool,
    /// The due date is agreed as a calendar date (§ 286 Abs. 2 Nr. 1 BGB): Verzug from the day after.
    #[serde(default)]
    pub zahlungstermin_vereinbart: bool,
    /// rechnung (default), anzahlung (an Anzahlungsrechnung: `leistungsdatum` or
    /// `leistungszeitraum` is the expected time of the supply, § 31 Abs. 4 UStDV) or schluss (a
    /// Schlussrechnung deducting the Anzahlungen received on `anzahlungen`, § 14 Abs. 5 UStG).
    /// invoice.update_draft keeps the kind unless one is given.
    #[serde(default)]
    #[serde(rename = "kind")]
    pub art: Option<Rechnungsart>,
    /// schluss: the Anzahlungsrechnungen of this order.
    #[serde(default)]
    pub anzahlungen: Vec<Uuid>,
    /// anzahlung: the time of the supply is not agreed yet (Abschnitt 14.8 Abs. 4 UStAE).
    #[serde(default)]
    pub service_time_not_agreed: bool,
    /// anzahlung: the payment it bills was already received on this day (§ 14 Abs. 4 Satz 1 Nr. 6
    /// UStG): before the invoice date it stands in the Rechnung and in BT-7; the payment itself is
    /// recorded as usual (payment.record, Bankumsatz).
    #[serde(default)]
    pub received_on: Option<NaiveDate>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Rechnungsart {
    Rechnung,
    Anzahlung,
    Schluss,
}

impl Rechnungsart {
    pub fn as_str(self) -> &'static str {
        match self {
            Rechnungsart::Rechnung => "rechnung",
            Rechnungsart::Anzahlung => "anzahlung",
            Rechnungsart::Schluss => "schluss",
        }
    }
}

/// The title of a document of this kind.
pub fn titel(art: &str) -> &'static str {
    match art {
        "storno" => "Stornorechnung",
        "korrektur" => "Korrekturrechnung",
        "berichtigung" => "Rechnungsberichtigung",
        "anzahlung" => "Anzahlungsrechnung",
        "schluss" => "Schlussrechnung",
        _ => "Rechnung",
    }
}

/// The note of an Anzahlungsrechnung that it bills an Anzahlung, with the expected time of the
/// supply or that it is not agreed (Abschnitt 14.8 Abs. 1 and 4 UStAE, § 31 Abs. 4 UStDV).
pub fn anzahlung_hinweis(datum: Option<NaiveDate>, zeitraum: Option<Leistungszeitraum>) -> String {
    const MONATE: [&str; 12] = [
        "Januar",
        "Februar",
        "März",
        "April",
        "Mai",
        "Juni",
        "Juli",
        "August",
        "September",
        "Oktober",
        "November",
        "Dezember",
    ];
    // A period of one whole calendar month is the Kalendermonat of § 31 Abs. 4 UStDV.
    let ganzer_monat = zeitraum.filter(|z| {
        z.von.day() == 1
            && z.von.year() == z.bis.year()
            && z.von.month() == z.bis.month()
            && (z.bis + Duration::days(1)).day() == 1
    });
    match (datum, zeitraum) {
        (_, Some(_)) if let Some(z) = ganzer_monat => format!(
            "Anzahlung vor Ausführung der Leistung; Leistung voraussichtlich im {} {}.",
            MONATE[z.von.month0() as usize],
            z.von.year()
        ),
        (_, Some(z)) => format!(
            "Anzahlung vor Ausführung der Leistung; Leistung voraussichtlich im Zeitraum {} bis {}.",
            datum_text(z.von),
            datum_text(z.bis)
        ),
        (Some(d), None) => format!(
            "Anzahlung vor Ausführung der Leistung; Leistung voraussichtlich am {}.",
            datum_text(d)
        ),
        _ => "Anzahlung vor Ausführung der Leistung; der Zeitpunkt der Leistung ist noch nicht vereinbart.".into(),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Position {
    pub pos: u32,
    #[serde(rename = "product_id", alias = "produkt_id")]
    pub produkt_id: Option<Uuid>,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "quantity", alias = "menge")]
    pub menge: Betrag,
    #[serde(rename = "unit", alias = "einheit")]
    pub einheit: String,
    #[serde(rename = "net_price", alias = "preis_netto")]
    pub preis_netto: Betrag,
    pub netto: Betrag,
    #[serde(rename = "category")]
    pub kategorie: String,
    pub steuersatz: Betrag,
    pub steuerschluessel: String,
    #[serde(rename = "treatment", alias = "behandlung")]
    pub behandlung: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_kind: Option<ServiceKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performed_in: Option<Sitz>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct RechnungHinweis {
    pub code: String,
    pub text: String,
    pub norm: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Absender {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    #[serde(rename = "street")]
    pub strasse: Option<String>,
    #[serde(default)]
    #[serde(rename = "postal_code")]
    pub plz: Option<String>,
    #[serde(default)]
    #[serde(rename = "city")]
    pub ort: Option<String>,
    #[serde(default)]
    pub land: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    #[serde(rename = "phone")]
    pub telefon: Option<String>,
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub bic: Option<String>,
    #[serde(default)]
    pub steuernummer: Option<String>,
    #[serde(default)]
    pub ust_idnr: Option<String>,
    /// Register court and number ("Amtsgericht Musterstadt HRB 12345"): BT-30 of an e-invoice.
    #[serde(default)]
    pub handelsregister: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct SteuerZeile {
    pub satz: Betrag,
    pub netto: Betrag,
    pub steuer: Betrag,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Summen {
    pub netto: Betrag,
    pub steuer: Vec<SteuerZeile>,
    pub brutto: Betrag,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RechnungDatei {
    #[serde(rename = "kind")]
    pub art: String,
    pub hash: String,
    #[serde(rename = "media_type")]
    pub medientyp: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RechnungZustellung")]
pub struct Zustellung {
    #[serde(rename = "dispatch_id")]
    pub zustellung_id: Uuid,
    pub weg: String,
    pub an: Option<String>,
    pub am: chrono::DateTime<chrono::Utc>,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "reason")]
    pub grund: Option<String>,
    pub von: Value,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct FehlendeAngabe {
    pub feld: String,
    pub text: String,
    /// The Command that takes it, where one does.
    pub next_command: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct RechnungSchritt {
    pub code: String,
    pub text: String,
}

/// The Rechnung a Storno, Korrektur or Berichtigung refers to, as its document names it.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct RechnungBezug {
    #[serde(rename = "number")]
    pub nummer: String,
    #[serde(rename = "invoice_date", alias = "rechnungsdatum")]
    pub rechnungsdatum: NaiveDate,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Rechnung {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    pub betrieb_id: Uuid,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    pub quelle: Option<String>,
    pub eigene_nummer: bool,
    #[serde(rename = "invoice_date", alias = "rechnungsdatum")]
    pub rechnungsdatum: Option<NaiveDate>,
    #[serde(rename = "due_on")]
    pub faellig_am: Option<NaiveDate>,
    pub leistungsdatum: Option<NaiveDate>,
    #[serde(rename = "supply_period", alias = "leistungszeitraum")]
    pub leistungszeitraum: Option<Leistungszeitraum>,
    #[serde(rename = "customer")]
    pub kunde: Geschaeftspartner,
    #[serde(rename = "sender")]
    pub absender: Absender,
    #[serde(rename = "line_items", alias = "positionen")]
    pub positionen: Vec<Position>,
    #[serde(rename = "totals")]
    pub summen: Summen,
    #[serde(rename = "notices")]
    pub hinweise: Vec<RechnungHinweis>,
    pub text: Option<String>,
    pub zahlungsziel_tage: Option<i32>,
    pub storno_von: Option<Uuid>,
    pub korrektur_von: Option<Uuid>,
    pub storniert_durch: Option<Uuid>,
    pub korrigiert_durch: Option<Uuid>,
    #[serde(rename = "quote_id")]
    pub angebot_id: Option<Uuid>,
    #[serde(rename = "recurring_invoice_id")]
    pub serie_id: Option<Uuid>,
    pub buchung_id: Option<Uuid>,
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Option<Uuid>,
    pub offen: Betrag,
    #[serde(rename = "paid")]
    pub gezahlt: Betrag,
    #[serde(rename = "files")]
    pub dateien: Vec<RechnungDatei>,
    #[serde(rename = "deliveries")]
    pub zustellungen: Vec<Zustellung>,
    #[serde(rename = "missing")]
    pub fehlend: Vec<FehlendeAngabe>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: RechnungSchritt,
    #[serde(rename = "created_at")]
    pub erstellt_am: chrono::DateTime<chrono::Utc>,
    pub ausgestellt_am: Option<chrono::DateTime<chrono::Utc>>,
    pub ausgestellt_von: Option<Value>,
    /// pdf, zugferd or xrechnung: the file issued (for an Entwurf: the file it would get).
    pub format: EFormat,
    pub teilleistungen: bool,
    pub zahlungstermin_vereinbart: bool,
    /// Storno, Korrektur, Berichtigung: the reason given (invoice.storno) and its day.
    #[serde(rename = "reason")]
    pub grund: Option<String>,
    #[serde(rename = "effective_on", alias = "wirksam_am")]
    pub wirksam_am: Option<NaiveDate>,
    /// steuer_zu_hoch: the recipient is an Unternehmer (§ 14c Abs. 1, Abschnitt 14c.1 Abs. 1a UStAE).
    pub empfaenger_unternehmer: Option<bool>,
    /// schluss: the Anzahlungsrechnungen named; anzahlung: the Schlussrechnung that settled it.
    pub anzahlungen: Vec<Uuid>,
    pub settled_by: Option<Uuid>,
    pub service_time_not_agreed: bool,
    pub received_on: Option<NaiveDate>,
    /// An Entwurf of a Rechnung: the Anzahlungsrechnungen of its Kunde with money received and not
    /// settled; issuing asks whether one belongs to this supply (`unrelated_anzahlungen`).
    pub unsettled_anzahlungen: Vec<String>,
    /// schluss: the Anzahlungen deducted (received up to the Rechnungsdatum, an Entwurf: today).
    pub deductions: Vec<crate::erechnung::Abzug>,
    /// The gross less the Anzahlungen deducted.
    pub amount_due: Betrag,
    /// Storno, Korrektur, Berichtigung: number and date of the original, as the document names it
    /// (in an e-invoice BT-25 and BT-26).
    pub bezug: Option<RechnungBezug>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Rechnungszeile {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "customer_id")]
    pub kunde_id: Uuid,
    #[serde(rename = "customer")]
    pub kunde: String,
    #[serde(rename = "invoice_date", alias = "rechnungsdatum")]
    pub rechnungsdatum: Option<NaiveDate>,
    #[serde(rename = "due_on")]
    pub faellig_am: Option<NaiveDate>,
    pub netto: Betrag,
    pub brutto: Betrag,
    pub offen: Betrag,
    pub quelle: Option<String>,
}

fn rund(b: Betrag) -> Betrag {
    b.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

// ---------- treatment and content ----------

const RC_HINWEIS: &str = "Steuerschuldnerschaft des Leistungsempfängers";

pub fn hinweis_der_kategorie(k: &str) -> Option<RechnungHinweis> {
    let (code, text, norm) = match k {
        "erloes_kleinunternehmer" => (
            "kleinunternehmer",
            "Steuerfrei nach § 19 UStG (Kleinunternehmer)",
            "§ 34a UStDV; Abschnitt 14.7a Abs. 1 UStAE",
        ),
        "erloes_eu_unternehmer" => ("steuerschuldnerschaft", RC_HINWEIS, "§ 14a Abs. 1 UStG"),
        "erloes_kunde_schuldet_steuer" => ("steuerschuldnerschaft", RC_HINWEIS, "§ 14a Abs. 5 UStG"),
        // § 14 Abs. 4 Satz 1 Nr. 8 UStG: a tax-free position needs a note that an exemption
        // applies; Abschnitt 14.5 Abs. 20 Satz 4 to 6 UStAE: no norm needed, the reason in plain
        // words ("Ausfuhr", "innergemeinschaftliche Lieferung").
        "erloes_igl" => (
            "steuerbefreiung",
            "Steuerfreie innergemeinschaftliche Lieferung",
            "§ 14 Abs. 4 Satz 1 Nr. 8, § 14a Abs. 3 UStG; Abschnitt 14.5 Abs. 20 UStAE",
        ),
        "erloes_ausfuhr" => (
            "steuerbefreiung",
            "Steuerfreie Ausfuhrlieferung",
            "§ 14 Abs. 4 Satz 1 Nr. 8 UStG; Abschnitt 14.5 Abs. 20 UStAE",
        ),
        "erloes_steuerfrei" => (
            "steuerbefreiung",
            "Steuerfreie Leistung",
            "§ 14 Abs. 4 Satz 1 Nr. 8 UStG; Abschnitt 14.5 Abs. 20 UStAE",
        ),
        // kb rechnungsanforderungen-vorsteuer.md, "Pflichthinweise je Fall": no statutory note;
        // the kb's neutral sentence, never "steuerfrei" and never a tax.
        "erloes_drittland_unternehmer" => (
            "nicht_steuerbar",
            "Nicht im Inland steuerbare Leistung (Leistungsort nach § 3a Abs. 2 UStG beim Leistungsempfänger)",
            "§ 3a Abs. 2 UStG; Abschnitt 14.1 Abs. 20 Satz 1 UStAE",
        ),
        // The same reasoning for a place outside the EU by § 3a Abs. 3 or 4 UStG: no statutory
        // note, never "steuerfrei" and never a tax; the place named without the paragraph.
        "erloes_drittland_nicht_steuerbar" => (
            "nicht_steuerbar",
            "Nicht im Inland steuerbare Leistung (Leistungsort außerhalb der EU)",
            "§ 3a Abs. 3 und 4 UStG; Abschnitt 14.1 Abs. 20 Satz 1 UStAE",
        ),
        _ => return None,
    };
    Some(RechnungHinweis {
        code: code.into(),
        text: text.into(),
        norm: norm.into(),
    })
}

fn nicht_ableitbar(n: usize, warum_en: &str, warum_de: &str) -> Error {
    validation(
        format!("position {n}: the treatment is not derived: {warum_en}; choose the kind of service or the Kategorie of the position"),
        format!(
            "Position {n}: Die Behandlung lässt sich nicht ableiten: {warum_de}. Wähle die Art der Leistung oder die Kategorie der Position."
        ),
    )
    .next("Choose the kind of service (service_kind) or the Kategorie of the position (category.list, richtung einnahme).")
    .next_de("Art der Leistung oder Kategorie der Position wählen")
}

fn ku_steuer() -> Error {
    validation(
        "a Kleinunternehmer shows no tax on a Rechnung (§ 19 UStG, § 34a UStDV)",
        "Ein Kleinunternehmer weist auf der Rechnung keine Steuer aus (§ 19 UStG, § 34a UStDV).",
    )
    .next("Create the position without tax (Kleinunternehmer).")
    .next_de("Position ohne Steuer (Kleinunternehmer) anlegen")
}

/// What the treatment of a position without a chosen Kategorie depends on.
#[derive(Clone, Debug, Deserialize)]
pub struct Ableitung {
    pub kleinunternehmer: bool,
    pub sitz: Sitz,
    pub kundenart: Option<Kundenart>,
    pub ust_idnr: bool,
    pub art: ProduktArt,
    pub produkt_kategorie: Option<String>,
    pub satz: Option<String>,
    #[serde(default)]
    pub service_kind: Option<ServiceKind>,
    #[serde(default)]
    pub performed_in: Option<Sitz>,
    /// A Kunde outside the EU stated as `unternehmer` has its proof stored (business_status_proof).
    #[serde(default)]
    pub nachweis: bool,
}

type Frage = (&'static str, &'static str);

/// The Kategorie by the rule of the contract table (kb umsatzsteuer/saas-erloese-und-stripe.md,
/// leistungsort-dienstleistungen-ausland.md, rechnungsanforderungen-vorsteuer.md,
/// kleinunternehmer-19-ustg.md); the reason (en, de) when the rule does not decide, worded as the
/// question to the person. Cases: tests/cases/einnahmen/behandlung.toml, the catalog cases
/// ustva-ort-* (tests/cases/katalog/leistungsort-ausland.toml).
pub fn kategorie_ableiten(a: &Ableitung) -> Result<String, Frage> {
    let ort = leistungsort(a);
    if a.kleinunternehmer {
        // § 19 Abs. 1 UStG frees only turnover at home; the place does not depend on the status of
        // the supplier, a place outside the EU stays not taxable (kb leistungsort-dienstleistungen-
        // ausland.md, "Kleinunternehmer"). Anything else keeps the Kleinunternehmer's Kategorie.
        // A service to a business in another EU state has its place there (§ 3a Abs. 2 UStG): not
        // taxable at home, so no Kleinunternehmer turnover, the note on the recipient's liability
        // (§ 14a Abs. 1 UStG, § 19 Abs. 1 Satz 2 excludes only Satz 3; re-ausgang-019).
        return Ok(match ort {
            Ok(k) if k.starts_with("erloes_drittland_") || k == "erloes_eu_unternehmer" => k,
            _ => "erloes_kleinunternehmer".into(),
        });
    }
    ort
}

/// The place of a service (§ 3a UStG) in the order of the kb's table: the special rules of Abs. 3
/// (Grundstück, place of performance), then Abs. 5 (electronic), then the status of the Kunde
/// (Abs. 2, or Abs. 1 and 4). A Kunde in the EU without USt-IdNr. counts as no business
/// (Abschnitt 3a.2 Abs. 9 Satz 9 UStAE); a Kunde outside the EU stated as `unternehmer` is one
/// whose status is shown (Abschnitt 3a.2 Abs. 11 UStAE).
fn leistungsort(a: &Ableitung) -> Result<String, Frage> {
    use ServiceKind as S;
    let inland = || match (&a.produkt_kategorie, a.satz.as_deref()) {
        (Some(k), _) => Ok(k.clone()),
        // A free line in Germany: the inland Kategorie of the rate (rule data keys).
        (None, Some(s @ ("19" | "7"))) => Ok(format!("erloes_inland_{s}")),
        (None, _) => Err((
            "a free line without Produkt and rate",
            "freie Zeile ohne Produkt und Steuersatz",
        )),
    };
    const NICHT_STEUERBAR: &str = "erloes_drittland_nicht_steuerbar";
    let eu_ort: Frage = (
        "the place lies in another EU state; what applies there depends on the case",
        "der Leistungsort liegt in einem anderen EU-Staat; was dort gilt, hängt vom Fall ab",
    );
    let wo: Frage = (
        "say where the service is performed or the Grundstück lies (performed_in)",
        "gib an, wo die Leistung erbracht wird oder das Grundstück liegt",
    );
    if a.sitz == Sitz::Inland {
        return inland();
    }
    if a.art == ProduktArt::Lieferung {
        return Err(("a Lieferung abroad", "Lieferung ins Ausland"));
    }
    // A juristische Person with a USt-IdNr. counts as a business for the place (§ 3a Abs. 2 Satz 3
    // UStG); outside the EU only a business whose proof is stored (Abschnitt 3a.2 Abs. 11 UStAE).
    let b2b = match (a.sitz, a.kundenart, a.ust_idnr) {
        (Sitz::Eu, Some(Kundenart::Unternehmer | Kundenart::JuristischePersonOhneUnternehmen), true) => {
            Some("erloes_eu_unternehmer")
        }
        (Sitz::Drittland, Some(Kundenart::Unternehmer), _) if a.nachweis => Some("erloes_drittland_unternehmer"),
        _ => None,
    };
    // Stated as no business, or a business outside the EU without its proof (until it is stored).
    let kein_unternehmen = match a.kundenart {
        Some(Kundenart::Unternehmer) => a.sitz == Sitz::Drittland && !a.nachweis,
        Some(Kundenart::Unbekannt) | None => false,
        Some(_) => true,
    };
    match (a.service_kind, b2b) {
        (Some(S::Property), _) => match a.performed_in {
            Some(Sitz::Inland) => inland(),
            Some(Sitz::Drittland) => Ok(NICHT_STEUERBAR.into()),
            Some(Sitz::Eu) => Err(eu_ort),
            None => Err(wo),
        },
        (Some(S::OnSite), Some(_)) => Err((
            "for a business the place of a service on site depends on whether it is the admission to an event (§ 3a Abs. 3 Nr. 5 UStG)",
            "bei einem Unternehmen hängt der Ort einer Leistung vor Ort davon ab, ob sie die Eintrittsberechtigung zu einer Veranstaltung ist (§ 3a Abs. 3 Nr. 5 UStG)",
        )),
        (_, Some(k)) => Ok(k.into()),
        (None, None) => Err((
            "the place of a service to a Kunde abroad who is no business shown as such depends on the kind of service (§ 3a Abs. 1, 3, 4 and 5 UStG)",
            "der Ort einer Leistung an einen Kunden im Ausland, der nicht als Unternehmen ausgewiesen ist, hängt von der Art der Leistung ab (§ 3a Abs. 1, 3, 4 und 5 UStG)",
        )),
        (Some(S::OnSite), None) => match a.performed_in {
            Some(Sitz::Drittland) => Ok(NICHT_STEUERBAR.into()),
            // Place at home; whether teaching is tax-free (§ 4 Nr. 21 UStG) the rule does not decide.
            Some(Sitz::Inland) => Err((
                "whether teaching performed at home is tax-free (§ 4 Nr. 21 UStG) depends on the case",
                "ob Unterricht im Inland steuerfrei ist (§ 4 Nr. 21 UStG), hängt vom Fall ab",
            )),
            Some(Sitz::Eu) => Err(eu_ort),
            None => Err(wo),
        },
        (Some(S::Streamed), None) if a.sitz == Sitz::Drittland => Ok(NICHT_STEUERBAR.into()),
        (Some(S::Streamed), None) => Err(eu_ort),
        (Some(S::Electronic), None) => Err((
            "the place of an electronic service to a consumer abroad depends on the 10,000 euro threshold of § 3a Abs. 5 UStG",
            "der Ort einer elektronischen Leistung an einen Verbraucher im Ausland hängt von der 10.000-Euro-Schwelle des § 3a Abs. 5 UStG ab",
        )),
        // § 3a Abs. 4 UStG: outside the EU at the Kunde, whatever its status (Abschnitt 3a.2
        // Abs. 12 UStAE); inside the EU § 3a Abs. 1 UStG (Abschnitt 3a.8 Nr. 2 UStAE).
        (Some(S::Catalog), None) if a.sitz == Sitz::Drittland => Ok(NICHT_STEUERBAR.into()),
        (Some(S::Catalog), None) => inland(),
        // § 3a Abs. 1 UStG for a Kunde who is no business; a Kunde outside the EU of unstated
        // status is asked, never assumed.
        (Some(S::Other), None) if a.sitz == Sitz::Eu || kein_unternehmen => inland(),
        (Some(S::Other), None) => Err((
            "state whether the Kunde is a business with its status shown (Abschnitt 3a.2 Abs. 11 UStAE)",
            "gib an, ob der Kunde ein Unternehmen mit Nachweis ist (Abschnitt 3a.2 Abs. 11 UStAE)",
        )),
    }
}

/// Resolves the positions: Produkt values of the day, the treatment by the rule (the table of the
/// contract), the rate and key of the Kategorie, the net amount to the cent. Returns the notes
/// the treatments require.
pub(crate) async fn behandeln(
    ctx: &mut Ctx,
    kunde: &Geschaeftspartner,
    eingabe: &[PositionEingabe],
    tag: NaiveDate,
) -> Result<(Vec<Position>, Vec<RechnungHinweis>), Error> {
    if eingabe.is_empty() {
        return Err(validation(
            "a Rechnung has at least one position",
            "Eine Rechnung hat mindestens eine Position.",
        ));
    }
    let ku = regeln::status(ctx, tag).await?.kleinunternehmer;
    let (_, kategorien) = regeln::kategorien(ctx, tag).await?;
    let mut out = vec![];
    let mut hinweise: Vec<RechnungHinweis> = vec![];
    for (i, e) in eingabe.iter().enumerate() {
        let n = i + 1;
        let produkt = match e.produkt_id {
            Some(id) => {
                let p = partner::produkt(ctx, id).await?;
                if p.archiviert_am.is_some() {
                    return Err(validation(
                        format!("position {n}: Produkt {} is archived", p.name),
                        format!("Position {n}: Das Produkt {} ist archiviert.", p.name),
                    ));
                }
                Some(p)
            }
            None => None,
        };
        let bezeichnung = bezeichnung_von(n, e.bezeichnung.as_deref(), produkt.as_ref().map(|p| p.name.as_str()))?;
        let art = produkt.as_ref().map_or(ProduktArt::Leistung, |p| p.art);
        let satz_gegeben = e.steuersatz.or(produkt.as_ref().and_then(|p| p.steuersatz));
        let kname = match &e.kategorie {
            Some(k) => k.clone(),
            None => kategorie_ableiten(&Ableitung {
                kleinunternehmer: ku,
                sitz: kunde.sitz,
                kundenart: kunde.kundenart,
                ust_idnr: kunde.ust_idnr.is_some(),
                art,
                produkt_kategorie: produkt.as_ref().map(|p| p.kategorie.clone()),
                satz: satz_gegeben.map(|s| satz_text(Some(s))),
                service_kind: e.service_kind,
                performed_in: e.performed_in,
                nachweis: kunde.business_status_proof.is_some(),
            })
            .map_err(|(en, de)| nicht_ableitbar(n, en, de))?,
        };
        // kb leistungsort-dienstleistungen-ausland.md, "Folgen für die Software" (ustva-ort-011).
        if e.kategorie.is_none()
            && kunde.sitz == Sitz::Drittland
            && kunde.kundenart == Some(Kundenart::Unternehmer)
            && kunde.business_status_proof.is_none()
            && kname.starts_with("erloes_inland_")
        {
            ctx.warn(
                "business_status_proof_missing",
                "The Kunde outside the EU is recorded as a business, but no proof of its status is stored: until it is, the service counts as one to a non-business and is taxed at home. Store the proof (kind, date, Beleg) with the Kunde, then issue the Rechnung.",
                "Der Kunde außerhalb der EU ist als Unternehmen erfasst, aber ein Nachweis dafür ist nicht gespeichert: bis dahin gilt die Leistung als an einen Nichtunternehmer und ist im Inland steuerpflichtig. Hinterlege den Nachweis (Art, Datum, Beleg) beim Kunden und stelle dann die Rechnung aus.",
            );
        }
        let k: &KategorieRegel = kategorien
            .iter()
            .find(|k| k.schluessel == kname && k.richtung == "einnahme")
            .ok_or_else(|| {
                validation(
                    format!("position {n}: {kname:?} is no revenue Kategorie valid on {tag}"),
                    format!("Position {n}: {kname:?} ist am {tag} keine Kategorie für Einnahmen."),
                )
                .next("Choose a Kategorie from category.list with richtung einnahme.")
                .next_de("Wähle eine Kategorie für Einnahmen.")
            })?;
        let satz_key = if k.steuerschluessel.len() == 1 {
            k.steuerschluessel.keys().next().cloned().unwrap_or_default()
        } else {
            let s = satz_text(satz_gegeben);
            if !k.steuerschluessel.contains_key(&s) {
                return Err(validation(
                    format!("position {n}: Kategorie {kname} needs a steuersatz"),
                    format!("Position {n}: Die Kategorie {kname} braucht einen Steuersatz."),
                ));
            }
            s
        };
        let satz: Betrag = satz_key.parse().map_err(internal)?;
        if ku
            && (satz > Betrag::ZERO
                || e.steuersatz.is_some_and(|s| s > Betrag::ZERO)
                || !matches!(
                    kname.as_str(),
                    "erloes_kleinunternehmer"
                        | "erloes_drittland_unternehmer"
                        | "erloes_drittland_nicht_steuerbar"
                        | "erloes_eu_unternehmer"
                ))
        {
            return Err(ku_steuer());
        }
        let preis = e
            .preis_netto
            .or(produkt.as_ref().map(|p| p.preis_netto))
            .ok_or_else(|| {
                validation(
                    format!("position {n} needs a net price"),
                    format!("Position {n} braucht einen Nettopreis."),
                )
            })?;
        if let Some(h) = hinweis_der_kategorie(&kname)
            && !hinweise.contains(&h)
        {
            hinweise.push(h);
        }
        out.push(Position {
            pos: n as u32,
            produkt_id: e.produkt_id,
            bezeichnung,
            menge: e.menge,
            einheit: e
                .einheit
                .clone()
                .or(produkt.as_ref().map(|p| p.einheit.clone()))
                .unwrap_or_default(),
            preis_netto: preis,
            netto: rund(e.menge * preis),
            kategorie: kname.clone(),
            steuersatz: satz,
            steuerschluessel: k.steuerschluessel[&satz_key].clone(),
            behandlung: k.satz.clone(),
            service_kind: e.service_kind,
            performed_in: e.performed_in,
        });
    }
    Ok((out, hinweise))
}

/// Net per key and rate, the tax of each sum to the cent (Abschnitt 14.5 Abs. 20 UStAE: lines
/// with the same key share the tax of their sum, as the Journal computes it).
pub(crate) fn summen(pos: &[Position]) -> Summen {
    let mut gruppen: Vec<(String, Betrag, Betrag)> = vec![];
    for p in pos {
        match gruppen.iter_mut().find(|g| g.0 == p.steuerschluessel) {
            Some(g) => g.2 += p.netto,
            None => gruppen.push((p.steuerschluessel.clone(), p.steuersatz, p.netto)),
        }
    }
    let netto: Betrag = pos.iter().map(|p| p.netto).sum();
    let steuer: Vec<SteuerZeile> = gruppen
        .iter()
        .filter(|g| g.1 > Betrag::ZERO)
        .map(|g| SteuerZeile {
            satz: g.1,
            netto: g.2,
            steuer: steuer_aus_netto(g.2, g.1),
        })
        .collect();
    let brutto = netto + steuer.iter().map(|s| s.steuer).sum::<Betrag>();
    Summen { netto, steuer, brutto }
}

/// What § 14 Abs. 4 Satz 1 UStG (§ 34a UStDV for a Kleinunternehmer, § 14a Abs. 1 Satz 3 UStG
/// for an EU business) needs and the Rechnung lacks; the product sets date, number, amounts and
/// notes itself. A Kleinunternehmer needs no time of the service (§ 34a UStDV; Abschnitt 14.7a
/// Abs. 1 Satz 2, 14.5 Abs. 14 UStAE; kb rechnungsanforderungen-vorsteuer.md).
pub fn fehlend(
    a: &Absender,
    k: &Geschaeftspartner,
    pos: &[Position],
    leistung: bool,
    ku: bool,
    en: bool,
) -> Vec<FehlendeAngabe> {
    let mut f = vec![];
    let mut fehlt = |feld: String, de: String, eng: String| {
        let next_command = Some(
            if feld == "sender.steuernummer" || feld == "sender.ust_idnr" {
                "master_data.set"
            } else if feld.starts_with("sender.") {
                "invoice_details.set"
            } else if feld.starts_with("customer.") {
                "business_partner.update"
            } else {
                "invoice.update_draft"
            }
            .into(),
        );
        f.push(FehlendeAngabe {
            feld,
            text: if en { eng } else { de },
            next_command,
        })
    };
    let leer = |s: &Option<String>| s.as_deref().is_none_or(|s| s.trim().is_empty());
    // `feld`: the path of the payload field that takes it (invoice_details.set, business_partner.update).
    for (feld, wert, de, eng) in [
        ("name", &a.name, "Name", "name"),
        ("street", &a.strasse, "Straße", "street"),
        ("postal_code", &a.plz, "Postleitzahl", "postcode"),
        ("city", &a.ort, "Ort", "town"),
    ] {
        if leer(wert) {
            fehlt(
                format!("sender.{feld}"),
                format!("{de} des Unternehmens (Rechnungsangaben)"),
                format!("{eng} of the company (Rechnungsangaben)"),
            );
        }
    }
    // A Wirtschafts-Identifikationsnummer fills neither (§ 14 Abs. 4 Satz 1 Nr. 2 UStG; BZSt; kb
    // foundation/steuerliche-identifikationsmerkmale.md, vw-idm-003): it counts as missing.
    let w_idnr = |s: &Option<String>| s.as_deref().is_some_and(decuma_mandant::merkmale::w_idnr_ok);
    if (leer(&a.steuernummer) || w_idnr(&a.steuernummer)) && (leer(&a.ust_idnr) || w_idnr(&a.ust_idnr)) {
        fehlt(
            "sender.steuernummer".into(),
            "Steuernummer oder USt-IdNr. des Unternehmens (Konto > Unternehmen); die Wirtschafts-Identifikationsnummer ersetzt sie auf der Rechnung nicht".into(),
            "Steuernummer or USt-IdNr. of the company (Konto > Unternehmen); the Wirtschafts-Identifikationsnummer does not replace them on a Rechnung".into(),
        );
    }
    for (feld, wert, de, eng) in [
        ("street", &k.strasse, "Straße", "street"),
        ("postal_code", &k.plz, "Postleitzahl", "postcode"),
        ("city", &k.ort, "Ort", "town"),
    ] {
        if leer(wert) {
            fehlt(
                format!("customer.{feld}"),
                format!("{de} des Kunden (Formular des Kunden)"),
                format!("{eng} of the Kunde (form of the Kunde)"),
            );
        }
    }
    for p in pos {
        if p.einheit.trim().is_empty() {
            fehlt(
                format!("line_items.{}.unit", p.pos),
                format!("Einheit der Position {}", p.pos),
                format!("unit of position {}", p.pos),
            );
        }
        if p.menge.is_zero() {
            fehlt(
                format!("line_items.{}.quantity", p.pos),
                format!("Menge der Position {}", p.pos),
                format!("quantity of position {}", p.pos),
            );
        }
    }
    if !leistung && !ku {
        fehlt(
            "leistungsdatum".into(),
            "Leistungsdatum oder Leistungszeitraum (Entwurf)".into(),
            "date or period of the service (Entwurf)".into(),
        );
    }
    // Both USt-IdNr.: § 14a Abs. 1 Satz 3 (EU service) and Abs. 3 Satz 2 UStG (igL).
    if pos
        .iter()
        .any(|p| matches!(p.kategorie.as_str(), "erloes_eu_unternehmer" | "erloes_igl"))
    {
        if leer(&k.ust_idnr) {
            fehlt(
                "customer.ust_idnr".into(),
                "USt-IdNr. des Kunden".into(),
                "USt-IdNr. of the Kunde".into(),
            );
        }
        if leer(&a.ust_idnr) {
            fehlt(
                "sender.ust_idnr".into(),
                "USt-IdNr. des Unternehmens (Konto > Unternehmen)".into(),
                "USt-IdNr. of the company (Konto > Unternehmen)".into(),
            );
        }
    }
    f
}

// ---------- storage ----------

/// A stored Rechnung before its state is derived.
#[derive(Clone)]
pub(crate) struct Roh {
    pub id: Uuid,
    pub betrieb_id: Uuid,
    pub art: String,
    pub quelle: Option<String>,
    pub nummer: Option<String>,
    pub rechnungsdatum: Option<NaiveDate>,
    pub faellig_am: Option<NaiveDate>,
    pub leistungsdatum: Option<NaiveDate>,
    pub leistungszeitraum: Option<Leistungszeitraum>,
    pub kunde_id: Uuid,
    pub kunde: Option<Geschaeftspartner>,
    pub absender: Option<Absender>,
    pub positionen: Vec<Position>,
    pub text: Option<String>,
    pub zahlungsziel_tage: Option<i32>,
    pub hinweise: Vec<RechnungHinweis>,
    pub storno_von: Option<Uuid>,
    pub korrektur_von: Option<Uuid>,
    pub angebot_id: Option<Uuid>,
    pub serie_id: Option<Uuid>,
    pub buchung_id: Option<Uuid>,
    pub datei: Option<Vec<u8>>,
    pub erstellt_am: chrono::DateTime<chrono::Utc>,
    pub ausgestellt_am: Option<chrono::DateTime<chrono::Utc>>,
    pub ausgestellt_von: Option<Value>,
    pub teilleistungen: bool,
    pub zahlungstermin_vereinbart: bool,
    pub grund: Option<String>,
    pub wirksam_am: Option<NaiveDate>,
    pub empfaenger_unternehmer: Option<bool>,
    pub format: EFormat,
    pub xml: Option<Vec<u8>>,
    pub anzahlungen: Vec<Uuid>,
    pub service_time_not_agreed: bool,
    pub received_on: Option<NaiveDate>,
}

impl Roh {
    /// The Offener Posten of an issued Rechnung: its Buchung, an Anzahlungsrechnung itself.
    pub(crate) fn posten_id(&self) -> Option<Uuid> {
        match self.art.as_str() {
            "anzahlung" => self.nummer.as_ref().map(|_| self.id),
            "storno" => None,
            _ => self.buchung_id,
        }
    }
    /// The day that decides treatment and Meldezeitraum: the Leistungsdatum, or the end of the
    /// period. A service over a period is dated at its end [nicht verifiziert]: the kb names no
    /// rule for a Leistungszeitraum (open point of ADR 0029).
    pub(crate) fn leistungstag(&self) -> Option<NaiveDate> {
        self.leistungsdatum.or(self.leistungszeitraum.map(|z| z.bis))
    }
}

const ROH_SQL: &str =
    "select id, betrieb_id, art, quelle, nummer, rechnungsdatum, faellig_am, leistungsdatum, leistung_von,
  leistung_bis, kunde_id, kunde, absender, positionen, text, zahlungsziel_tage, hinweise, storno_von, korrektur_von,
  angebot_id, serie_id, buchung_id, datei, erstellt_am, ausgestellt_am, ausgestellt_von, teilleistungen,
  zahlungstermin_vereinbart, grund, wirksam_am, empfaenger_unternehmer, format, xml, anzahlungen,
  service_time_not_agreed, received_on from rechnung";

fn aus(r: sqlx::postgres::PgRow) -> Result<Roh, Error> {
    use sqlx::Row;
    fn von<T: serde::de::DeserializeOwned>(v: Option<Value>) -> Result<Option<T>, Error> {
        v.map(serde_json::from_value).transpose().map_err(internal)
    }
    let von_d: Option<NaiveDate> = r.try_get("leistung_von")?;
    let bis_d: Option<NaiveDate> = r.try_get("leistung_bis")?;
    Ok(Roh {
        id: r.try_get("id")?,
        betrieb_id: r.try_get("betrieb_id")?,
        art: r.try_get("art")?,
        quelle: r.try_get("quelle")?,
        nummer: r.try_get("nummer")?,
        rechnungsdatum: r.try_get("rechnungsdatum")?,
        faellig_am: r.try_get("faellig_am")?,
        leistungsdatum: r.try_get("leistungsdatum")?,
        leistungszeitraum: von_d.zip(bis_d).map(|(von, bis)| Leistungszeitraum { von, bis }),
        kunde_id: r.try_get("kunde_id")?,
        kunde: von(r.try_get("kunde")?)?,
        absender: von(r.try_get("absender")?)?,
        positionen: serde_json::from_value(r.try_get("positionen")?).map_err(internal)?,
        text: r.try_get("text")?,
        zahlungsziel_tage: r.try_get("zahlungsziel_tage")?,
        hinweise: serde_json::from_value(r.try_get("hinweise")?).map_err(internal)?,
        storno_von: r.try_get("storno_von")?,
        korrektur_von: r.try_get("korrektur_von")?,
        angebot_id: r.try_get("angebot_id")?,
        serie_id: r.try_get("serie_id")?,
        buchung_id: r.try_get("buchung_id")?,
        datei: r.try_get("datei")?,
        erstellt_am: r.try_get("erstellt_am")?,
        ausgestellt_am: r.try_get("ausgestellt_am")?,
        ausgestellt_von: r.try_get("ausgestellt_von")?,
        teilleistungen: r.try_get("teilleistungen")?,
        zahlungstermin_vereinbart: r.try_get("zahlungstermin_vereinbart")?,
        grund: r.try_get("grund")?,
        wirksam_am: r.try_get("wirksam_am")?,
        empfaenger_unternehmer: r.try_get("empfaenger_unternehmer")?,
        format: partner::aus_text(&r.try_get::<String, _>("format")?)?,
        xml: r.try_get("xml")?,
        anzahlungen: r.try_get("anzahlungen")?,
        service_time_not_agreed: r.try_get("service_time_not_agreed")?,
        received_on: r.try_get("received_on")?,
    })
}

pub(crate) async fn alle_roh(ctx: &mut Ctx) -> Result<Vec<Roh>, Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{ROH_SQL} order by erstellt_am, id")))
        .fetch_all(ctx.db())
        .await?;
    rows.into_iter().map(aus).collect()
}

pub(crate) async fn roh(ctx: &mut Ctx, id: Uuid) -> Result<Roh, Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{ROH_SQL} where id = $1")))
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    aus(row.ok_or_else(|| not_found("Rechnung", "Diese Rechnung"))?)
}

/// The sender: the stored Rechnungsangaben, filled from the Mandant's master data.
pub(crate) async fn absender(ctx: &mut Ctx, betrieb: Uuid) -> Result<Absender, Error> {
    let gespeichert: Option<Value> = sqlx::query_scalar("select absender from rechnungsangaben where betrieb_id = $1")
        .bind(betrieb)
        .fetch_optional(ctx.db())
        .await?;
    let mut a: Absender = gespeichert
        .map(serde_json::from_value)
        .transpose()
        .map_err(internal)?
        .unwrap_or_default();
    type Stamm = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let (name, stnr, ustid, gericht, nummer, strasse, plz, ort): Stamm = sqlx::query_as(
        "select anzeigename, steuernummer, ust_idnr, registergericht, registernummer, strasse, plz, ort from mandant where mandant_id = $1",
    )
    .bind(ctx.target.id())
    .fetch_one(ctx.db())
    .await?;
    // The Steuernummer of the Betrieb (betrieb.set_tax_ids) before the one of the Mandant (#215).
    let stnr_betrieb: Option<String> = sqlx::query_scalar("select steuernummer from betrieb where id = $1")
        .bind(betrieb)
        .fetch_optional(ctx.db())
        .await?
        .flatten();
    let stnr = stnr_betrieb.or(stnr);
    a.name = a.name.filter(|s| !s.is_empty()).or(Some(name));
    a.steuernummer = a.steuernummer.filter(|s| !s.is_empty()).or(stnr);
    a.ust_idnr = a.ust_idnr.filter(|s| !s.is_empty()).or(ustid);
    // The Anschrift of the master data, unless the Rechnungsangaben give their own.
    a.strasse = a.strasse.filter(|s| !s.is_empty()).or(strasse);
    a.plz = a.plz.filter(|s| !s.is_empty()).or(plz);
    a.ort = a.ort.filter(|s| !s.is_empty()).or(ort);
    // BT-30 from the register entry of the master data ("Amtsgericht Musterstadt HRB 12345").
    let register = match (gericht, nummer) {
        (Some(g), Some(n)) if !n.trim().is_empty() => Some(format!("{} {}", g.trim(), n.trim()).trim().to_string()),
        (None, Some(n)) if !n.trim().is_empty() => Some(n.trim().to_string()),
        _ => None,
    };
    a.handelsregister = a.handelsregister.filter(|s| !s.is_empty()).or(register);
    Ok(a)
}

type ZustellungRow = (
    Uuid,
    Option<Uuid>,
    Option<Uuid>,
    String,
    Option<String>,
    chrono::DateTime<chrono::Utc>,
    NaiveDate,
    String,
    Option<String>,
    Value,
);

/// Every delivery: (Rechnung, Mahnung, delivery); Rechnung null for a Mahnung.
pub(crate) async fn zustellungen(ctx: &mut Ctx) -> Result<Vec<(Option<Uuid>, Option<Uuid>, Zustellung)>, Error> {
    let rows: Vec<ZustellungRow> = sqlx::query_as(
        "select id, rechnung_id, mahnung_id, weg, an, am, datum, zustand, grund, von from zustellung order by am, id",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.1,
                r.2,
                Zustellung {
                    zustellung_id: r.0,
                    weg: r.3,
                    an: r.4,
                    am: r.5,
                    datum: r.6,
                    zustand: r.7,
                    grund: r.8,
                    von: r.9,
                },
            )
        })
        .collect())
}

/// Everything needed to derive the states of all Rechnungen at once.
pub(crate) struct Lage {
    pub roh: Vec<Roh>,
    posten: Vec<crate::zahlung::OffenerPosten>,
    zustellungen: Vec<(Option<Uuid>, Option<Uuid>, Zustellung)>,
    reversed: Vec<Uuid>,
    heute: NaiveDate,
}

pub(crate) async fn lage(ctx: &mut Ctx) -> Result<Lage, Error> {
    let heute = ctx.heute();
    let roh = alle_roh(ctx).await?;
    let posten = crate::zahlung::alle(ctx, heute, None).await?;
    let zustellungen = zustellungen(ctx).await?;
    let reversed: Vec<Uuid> = sqlx::query_scalar("select storno_von from buchung where storno_von is not null")
        .fetch_all(ctx.db())
        .await?;
    Ok(Lage {
        roh,
        posten,
        zustellungen,
        reversed,
        heute,
    })
}

pub(crate) struct Stand {
    pub zustand: &'static str,
    pub offen: Betrag,
    pub gezahlt: Betrag,
    pub storniert_durch: Option<Uuid>,
    pub korrigiert_durch: Option<Uuid>,
    pub settled_by: Option<Uuid>,
    pub zustellungen: Vec<Zustellung>,
}

impl Lage {
    pub(crate) fn stand(&self, r: &Roh) -> Stand {
        let ausgegeben = |f: &dyn Fn(&Roh) -> Option<Uuid>| {
            self.roh
                .iter()
                .find(|x| f(x) == Some(r.id) && x.ausgestellt_am.is_some())
                .map(|x| x.id)
        };
        let storniert_durch = ausgegeben(&|x| x.storno_von);
        let korrigiert_durch = ausgegeben(&|x| x.korrektur_von.filter(|_| x.art == "korrektur"));
        let zustellungen: Vec<Zustellung> = self
            .zustellungen
            .iter()
            .filter(|z| z.0 == Some(r.id))
            .map(|z| z.2.clone())
            .collect();
        let gesendet = zustellungen.last().is_some_and(|z| z.zustand != "zurueckgewiesen");
        let settled_by = self
            .roh
            .iter()
            .find(|s| {
                s.art == "schluss"
                    && s.ausgestellt_am.is_some()
                    && s.anzahlungen.contains(&r.id)
                    && !self
                        .roh
                        .iter()
                        .any(|x| x.storno_von == Some(s.id) && x.ausgestellt_am.is_some())
            })
            .map(|s| s.id);
        let posten = r
            .posten_id()
            .and_then(|b| self.posten.iter().find(|p| p.posten_id == b));
        // The Verrechnung of a Schlussrechnung's Anzahlungen is no payment of the Kunde.
        let (offen, gezahlt) = match (posten, r.buchung_id.is_some_and(|b| self.reversed.contains(&b))) {
            (Some(p), false) => (
                p.rest,
                p.zahlungen
                    .iter()
                    .filter(|z| !z.storniert && z.weg != "verrechnung")
                    .map(|z| z.betrag)
                    .sum(),
            ),
            _ => (Betrag::ZERO, Betrag::ZERO),
        };
        let zustand = if r.ausgestellt_am.is_none() {
            "entwurf"
        } else if storniert_durch.is_some() || korrigiert_durch.is_some() {
            "storniert"
        } else if settled_by.is_some() {
            "settled"
        } else if r.art != "storno"
            && posten.is_some_and(|p| p.ausfall.is_some() && p.gezahlt < p.betrag)
            && offen <= Betrag::ZERO
        {
            // Closed by receivable.write_off, not by a payment.
            "written_off"
        } else if r.art != "storno" && posten.is_some() && offen <= Betrag::ZERO {
            "bezahlt"
        } else if zustellungen.last().is_some_and(|z| z.zustand == "zurueckgewiesen") {
            "nicht_zugestellt"
        } else if gesendet && r.art != "storno" && r.faellig_am.is_some_and(|f| f < self.heute) && offen > Betrag::ZERO
        {
            "ueberfaellig"
        } else if gezahlt > Betrag::ZERO {
            "teilweise_bezahlt"
        } else if gesendet {
            "gesendet"
        } else {
            "ausgestellt"
        };
        Stand {
            zustand,
            offen,
            gezahlt,
            storniert_durch,
            korrigiert_durch,
            settled_by,
            zustellungen,
        }
    }
}

pub(crate) async fn zeilen(ctx: &mut Ctx) -> Result<Vec<Rechnungszeile>, Error> {
    let l = lage(ctx).await?;
    let partner = partner::alle(ctx).await?;
    Ok(l.roh
        .iter()
        .map(|r| {
            let s = l.stand(r);
            let sum = summen(&r.positionen);
            Rechnungszeile {
                rechnung_id: r.id,
                nummer: r.nummer.clone(),
                art: r.art.clone(),
                zustand: s.zustand.into(),
                kunde_id: r.kunde_id,
                kunde: r
                    .kunde
                    .as_ref()
                    .map(|k| k.name.clone())
                    .or_else(|| {
                        partner
                            .iter()
                            .find(|p| p.geschaeftspartner_id == r.kunde_id)
                            .map(|p| p.name.clone())
                    })
                    .unwrap_or_default(),
                rechnungsdatum: r.rechnungsdatum,
                faellig_am: r.faellig_am,
                netto: sum.netto,
                brutto: sum.brutto,
                offen: s.offen,
                quelle: r.quelle.clone(),
            }
        })
        .collect())
}

pub(crate) async fn lesen(ctx: &mut Ctx, id: Uuid) -> Result<Rechnung, Error> {
    let l = lage(ctx).await?;
    let r = l
        .roh
        .iter()
        .find(|r| r.id == id)
        .cloned()
        .ok_or_else(|| not_found("Rechnung", "Diese Rechnung"))?;
    let s = l.stand(&r);
    let kunde = match &r.kunde {
        Some(k) => k.clone(),
        None => partner::einer(ctx, r.kunde_id).await?,
    };
    let absender = match &r.absender {
        Some(a) => a.clone(),
        None => absender(ctx, r.betrieb_id).await?,
    };
    let en = ctx.sprache == Sprache::En;
    let format = format_von(ctx, &r, &kunde, r.leistungstag().unwrap_or(ctx.heute())).await?;
    let mut fehlend_ = if r.ausgestellt_am.is_none() {
        let ku = regeln::status(ctx, r.leistungstag().unwrap_or(ctx.heute()))
            .await?
            .kleinunternehmer;
        fehlend(
            &absender,
            &kunde,
            &r.positionen,
            r.leistungstag().is_some() || r.service_time_not_agreed,
            ku,
            en,
        )
    } else {
        vec![]
    };
    let angaben = if r.art == "schluss" {
        let bis = r.rechnungsdatum.unwrap_or(ctx.heute());
        crate::anzahlung::angaben(ctx, &r, bis).await?
    } else {
        Default::default()
    };
    let deductions = angaben.deductions.clone();
    let unsettled_anzahlungen = if r.art == "rechnung" && r.ausgestellt_am.is_none() {
        crate::anzahlung::erhaltene_des_kunden(ctx, r.kunde_id, r.id).await?
    } else {
        vec![]
    };
    // A Storno or Korrektur names the Rechnung it corrects (BG-3) from its original.
    let bezug = bezug_von(ctx, r.storno_von.or(r.korrektur_von)).await?;
    // What the e-invoice of the Entwurf would still need (refused on issuing otherwise).
    if r.ausgestellt_am.is_none() && format != EFormat::Pdf {
        let heute = ctx.heute();
        let beleg = beleg_aus(&r, &kunde, &absender, "ENTWURF", heute, heute, bezug.clone(), &angaben);
        let syntax = if format == EFormat::Zugferd {
            crate::erechnung::Syntax::Zugferd
        } else {
            crate::erechnung::Syntax::XrechnungUbl
        };
        if let Err(e) = crate::erechnung::pruefen(&beleg, syntax) {
            // One entry per payload field the e-invoice still needs, by the names the check quotes,
            // with the Command that takes it; anything else stays one entry of the whole check.
            let felder: Vec<(&str, &str)> = [
                ("sender.phone", "sender.phone)", "invoice_details.set"),
                ("sender.email", "email)", "invoice_details.set_sender_identity"),
                ("sender.iban", "iban)", "invoice_details.set_sender_identity"),
            ]
            .into_iter()
            .filter(|(_, q, _)| e.message.contains(&format!("Rechnungsangaben, {q}")))
            .map(|(f, _, c)| (f, c))
            .collect();
            let text = e.detail(ctx.sprache).to_string();
            if felder.is_empty() {
                fehlend_.push(FehlendeAngabe {
                    feld: "e_rechnung".into(),
                    text,
                    next_command: e.next_command().map(Into::into),
                });
            } else {
                for (f, c) in felder {
                    fehlend_.push(FehlendeAngabe {
                        feld: f.into(),
                        text: text.clone(),
                        next_command: Some(c.into()),
                    });
                }
            }
        }
    }
    let schritt = |code: &str, en_t: &str, de_t: &str| RechnungSchritt {
        code: code.into(),
        text: if en { en_t.into() } else { de_t.into() },
    };
    let naechster_schritt = match s.zustand {
        "entwurf" if !fehlend_.is_empty() => {
            schritt("ergaenzen", "Complete the missing data.", "Fehlende Angaben ergänzen.")
        }
        "entwurf" => schritt("ausstellen", "Issue the Rechnung.", "Rechnung ausstellen."),
        "ausgestellt" => schritt("senden", "Send the Rechnung.", "Rechnung senden."),
        "nicht_zugestellt" => schritt(
            "zustellung_pruefen",
            "The delivery failed: check the address and send again, or mark it as sent another way.",
            "Die Zustellung ist fehlgeschlagen: Adresse prüfen und erneut senden, oder als anders gesendet markieren.",
        ),
        "ueberfaellig" => schritt("mahnen", "Overdue: see the Mahnung case.", "Überfällig: zum Mahnfall."),
        "gesendet" | "teilweise_bezahlt" => schritt("zahlung_abwarten", "Wait for the payment.", "Zahlung abwarten."),
        _ => schritt("keiner", "Nothing to do.", "Nichts zu tun."),
    };
    let dateien = r
        .datei
        .as_ref()
        .map(|h| RechnungDatei {
            art: if r.format == EFormat::Zugferd { "zugferd" } else { "pdf" }.into(),
            hash: hex::encode(h),
            medientyp: "application/pdf".into(),
            name: format!("{}.pdf", r.nummer.clone().unwrap_or_else(|| "rechnung".into())),
        })
        .into_iter()
        .chain(r.xml.as_ref().map(|h| RechnungDatei {
            art: "xrechnung".into(),
            hash: hex::encode(h),
            medientyp: "application/xml".into(),
            name: format!("{}.xml", r.nummer.clone().unwrap_or_else(|| "rechnung".into())),
        }))
        .collect();
    Ok(Rechnung {
        rechnung_id: r.id,
        betrieb_id: r.betrieb_id,
        art: r.art.clone(),
        zustand: s.zustand.into(),
        nummer: r.nummer.clone(),
        quelle: r.quelle.clone(),
        eigene_nummer: r.quelle.is_some(),
        rechnungsdatum: r.rechnungsdatum,
        faellig_am: r.faellig_am,
        leistungsdatum: r.leistungsdatum,
        leistungszeitraum: r.leistungszeitraum,
        kunde,
        absender,
        summen: summen(&r.positionen),
        positionen: r.positionen.clone(),
        hinweise: r.hinweise.clone(),
        text: r.text.clone(),
        zahlungsziel_tage: r.zahlungsziel_tage,
        storno_von: r.storno_von,
        korrektur_von: r.korrektur_von,
        storniert_durch: s.storniert_durch,
        korrigiert_durch: s.korrigiert_durch,
        angebot_id: r.angebot_id,
        serie_id: r.serie_id,
        buchung_id: r.buchung_id,
        posten_id: r.posten_id(),
        format,
        teilleistungen: r.teilleistungen,
        zahlungstermin_vereinbart: r.zahlungstermin_vereinbart,
        grund: r.grund.clone(),
        wirksam_am: r.wirksam_am,
        empfaenger_unternehmer: r.empfaenger_unternehmer,
        bezug: bezug.map(|(nummer, rechnungsdatum)| RechnungBezug { nummer, rechnungsdatum }),
        offen: s.offen,
        gezahlt: s.gezahlt,
        amount_due: summen(&r.positionen).brutto - deductions.iter().map(|a| a.net + a.tax).sum::<Betrag>(),
        deductions,
        anzahlungen: r.anzahlungen.clone(),
        settled_by: s.settled_by,
        service_time_not_agreed: r.service_time_not_agreed,
        received_on: r.received_on,
        unsettled_anzahlungen,
        dateien,
        zustellungen: s.zustellungen,
        fehlend: fehlend_,
        naechster_schritt,
        erstellt_am: r.erstellt_am,
        ausgestellt_am: r.ausgestellt_am,
        ausgestellt_von: r.ausgestellt_von.clone(),
    })
}

fn unveraenderlich(nummer: &str) -> Error {
    Error::new(Code::Conflict, format!("Rechnung {nummer} is issued and never changes"))
        .de(format!(
            "Die Rechnung {nummer} ist ausgestellt und lässt sich nicht mehr ändern."
        ))
        .next("Create a Stornorechnung or Korrekturrechnung.")
        .next_de("Stornorechnung oder Korrekturrechnung erstellen")
}

/// Writes an Entwurf (new or replaced) after resolving its positions. `bezug`: Storno of,
/// Korrektur of, series.
pub(crate) async fn entwurf_schreiben(
    ctx: &mut Ctx,
    e: RechnungEingabe,
    art: &str,
    bezug: (Option<Uuid>, Option<Uuid>, Option<Uuid>),
) -> Result<Uuid, Error> {
    let betrieb = betrieb(ctx, e.betrieb_id).await?;
    let kunde = partner::einer(ctx, e.kunde_id).await?;
    if kunde.archiviert_am.is_some() || !kunde.ist_kunde() {
        return Err(validation(
            format!("{} is no active Kunde", kunde.name),
            format!("{} ist kein aktiver Kunde.", kunde.name),
        ));
    }
    if let Some(z) = e.leistungszeitraum
        && z.bis < z.von
    {
        return Err(validation(
            "the period ends before it begins",
            "Der Leistungszeitraum endet vor seinem Beginn.",
        ));
    }
    let tag = e
        .leistungsdatum
        .or(e.leistungszeitraum.map(|z| z.bis))
        .unwrap_or_else(|| ctx.heute());
    let (positionen, hinweise) = behandeln(ctx, &kunde, &e.positionen, tag).await?;
    if !e.anzahlungen.is_empty() && art != "schluss" {
        return Err(validation(
            "only a Schlussrechnung names Anzahlungsrechnungen",
            "Nur eine Schlussrechnung nennt Anzahlungsrechnungen.",
        ));
    }
    let (storno_von, korrektur_von, serie_id) = bezug;
    let id = e.rechnung_id.unwrap_or_else(Uuid::new_v4);
    sqlx::query(
        "insert into rechnung (mandant_id, id, betrieb_id, art, kunde_id, positionen, leistungsdatum, leistung_von, leistung_bis,
           zahlungsziel_tage, text, hinweise, storno_von, korrektur_von, angebot_id, serie_id, erstellt_am, erstellt_von,
           teilleistungen, zahlungstermin_vereinbart, anzahlungen, service_time_not_agreed, received_on)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23)
         on conflict (id) do update set betrieb_id = $3, art = $4, kunde_id = $5, positionen = $6, leistungsdatum = $7,
           leistung_von = $8, leistung_bis = $9, zahlungsziel_tage = $10, text = $11, hinweise = $12, angebot_id = $15,
           teilleistungen = $19, zahlungstermin_vereinbart = $20, anzahlungen = $21, service_time_not_agreed = $22,
           received_on = $23",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(betrieb)
    .bind(art)
    .bind(kunde.geschaeftspartner_id)
    .bind(json(&positionen)?)
    .bind(e.leistungsdatum)
    .bind(e.leistungszeitraum.map(|z| z.von))
    .bind(e.leistungszeitraum.map(|z| z.bis))
    .bind(e.zahlungsziel_tage)
    .bind(&e.text)
    .bind(json(&hinweise)?)
    .bind(storno_von)
    .bind(korrektur_von)
    .bind(e.angebot_id)
    .bind(serie_id)
    .bind(ctx.now)
    .bind(actor_json(ctx)?)
    .bind(e.teilleistungen)
    .bind(e.zahlungstermin_vereinbart)
    .bind(&e.anzahlungen)
    .bind(e.service_time_not_agreed && matches!(art, "anzahlung" | "storno"))
    .bind(e.received_on.filter(|_| art == "anzahlung"))
    .execute(ctx.db())
    .await?;
    Ok(id)
}

// ---------- rendering ----------

pub fn betrag_text(b: Betrag) -> String {
    let b = rund(b);
    let s = format!("{:.2}", b.abs());
    let (ganz, cent) = s.split_once('.').unwrap_or((&s, "00"));
    let mut g = String::new();
    for (i, c) in ganz.chars().enumerate() {
        if i > 0 && (ganz.len() - i) % 3 == 0 {
            g.push('.');
        }
        g.push(c);
    }
    format!("{}{g},{cent}", if b < Betrag::ZERO { "-" } else { "" })
}

pub(crate) fn datum_text(d: NaiveDate) -> String {
    d.format("%d.%m.%Y").to_string()
}

fn menge_text(m: Betrag) -> String {
    m.normalize().to_string().replace('.', ",")
}

/// The sender and the recipient block, shared by Rechnung and Mahnung.
pub(crate) fn kopf(d: &mut Dokument, a: &Absender, k: &Geschaeftspartner, rechts: &[(String, String)]) {
    let name = a.name.clone().unwrap_or_default();
    if !d.logo(RAND, RAND, 170.0, 60.0) {
        d.text(RAND, RAND + 18.0, 16.0, true, &name);
    }
    let ort = format!(
        "{} {}",
        a.plz.clone().unwrap_or_default(),
        a.ort.clone().unwrap_or_default()
    );
    let zeile: Vec<String> = [Some(name), a.strasse.clone(), Some(ort)]
        .into_iter()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    d.text(RAND, 150.0, 7.0, false, &zeile.join(" · "));
    let mut empf = vec![k.name.clone()];
    empf.extend(k.strasse.clone());
    empf.push(
        format!(
            "{} {}",
            k.plz.clone().unwrap_or_default(),
            k.ort.clone().unwrap_or_default()
        )
        .trim()
        .to_string(),
    );
    if k.land != "DE" {
        empf.push(k.land.clone());
    }
    for (i, z) in empf.iter().enumerate() {
        d.text(RAND, 166.0 + 13.0 * i as f32, 10.0, false, z);
    }
    for (i, (l, w)) in rechts.iter().enumerate() {
        let y = 166.0 + 13.0 * i as f32;
        d.text(360.0, y, 9.0, false, l);
        d.rechts(BREITE - RAND, y, 9.0, false, w);
    }
    d.y = 270.0;
}

pub(crate) fn fuss(a: &Absender) -> Vec<String> {
    let ort = format!(
        "{} {}",
        a.plz.clone().unwrap_or_default(),
        a.ort.clone().unwrap_or_default()
    );
    let z1 = vec![a.name.clone(), a.strasse.clone(), Some(ort)];
    let z2 = vec![
        a.steuernummer.as_ref().map(|s| format!("Steuernummer {s}")),
        a.ust_idnr.as_ref().map(|s| format!("USt-IdNr. {s}")),
        a.email.clone(),
    ];
    let z3 = vec![
        a.iban.as_ref().map(|s| format!("IBAN {s}")),
        a.bic.as_ref().map(|s| format!("BIC {s}")),
    ];
    [z1, z2, z3]
        .into_iter()
        .map(|z| {
            z.into_iter()
                .flatten()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .filter(|z| !z.is_empty())
        .collect()
}

/// Draws the free text (safe Markdown subset).
pub(crate) fn freitext(d: &mut Dokument, text: &str) {
    for (fett, z) in pdf::markdown(text) {
        for l in pdf::umbrechen(&z, 9.0, fett, BREITE - 2.0 * RAND) {
            d.weiter(12.0, 60.0);
            d.text(RAND, d.y, 9.0, fett, &l);
        }
    }
}

pub(crate) struct Darstellung<'a> {
    pub art: &'a str,
    pub nummer: &'a str,
    pub rechnungsdatum: NaiveDate,
    pub faellig_am: NaiveDate,
    pub leistungsdatum: Option<NaiveDate>,
    pub leistungszeitraum: Option<Leistungszeitraum>,
    pub bezug: Option<(String, NaiveDate)>,
    pub absender: &'a Absender,
    pub kunde: &'a Geschaeftspartner,
    pub positionen: &'a [Position],
    pub hinweise: &'a [RechnungHinweis],
    pub text: Option<&'a str>,
    pub logo: Option<pdf::Bild>,
    /// ZUGFeRD: the invoice XML the PDF/A-3 embeds.
    pub anhang: Option<pdf::Anhang>,
    /// Lines under the title (an Anzahlungsrechnung: the expected time of the supply).
    pub notizen: &'a [String],
    /// A Schlussrechnung: the Anzahlungen deducted below the total.
    pub deductions: &'a [crate::erechnung::Abzug],
}

/// The Darstellung fields of a kind: an Anzahlungsrechnung shows no date of a supply done, but the
/// note with the expected time.
pub(crate) fn anzeige(
    art: &str,
    datum: Option<NaiveDate>,
    zeitraum: Option<Leistungszeitraum>,
    received_on: Option<NaiveDate>,
    rechnungsdatum: NaiveDate,
    angaben: &crate::anzahlung::Angaben,
) -> (Option<NaiveDate>, Option<Leistungszeitraum>, Vec<String>) {
    if art == "anzahlung" {
        let mut n = vec![anzahlung_hinweis(datum, zeitraum)];
        // § 14 Abs. 4 Satz 1 Nr. 6 UStG: the day of the receipt where it differs from the invoice date.
        if let Some(d) = received_on.filter(|d| *d < rechnungsdatum) {
            n.push(format!("Die Zahlung wurde am {} vereinnahmt.", datum_text(d)));
        }
        (None, None, n)
    } else {
        (datum, zeitraum, angaben.notes.clone())
    }
}

/// The one template: the same fields always give the same bytes.
pub(crate) fn rendern(r: &Darstellung) -> Vec<u8> {
    let mut d = Dokument::neu(r.logo.clone(), fuss(r.absender));
    d.pdfa = r.anhang.is_some();
    let mut rechts = vec![
        ("Rechnungsnummer".to_string(), r.nummer.to_string()),
        ("Rechnungsdatum".into(), datum_text(r.rechnungsdatum)),
    ];
    match (r.leistungsdatum, r.leistungszeitraum) {
        (_, Some(z)) => rechts.push((
            "Leistungszeitraum".into(),
            format!("{} bis {}", datum_text(z.von), datum_text(z.bis)),
        )),
        (Some(t), None) => rechts.push(("Leistungsdatum".into(), datum_text(t))),
        _ => {}
    }
    if let Some(n) = &r.kunde.nummer {
        rechts.push(("Kundennummer".into(), n.clone()));
    }
    if let Some(u) = r.kunde.ust_idnr.as_ref().filter(|_| r.kunde.sitz != Sitz::Inland) {
        rechts.push(("USt-IdNr. Kunde".into(), u.clone()));
    }
    kopf(&mut d, r.absender, r.kunde, &rechts);
    d.text(RAND, d.y, 14.0, true, &format!("{} {}", titel(r.art), r.nummer));
    for n in r.notizen {
        d.weiter(16.0, 60.0);
        d.text(RAND, d.y, 9.0, false, n);
    }
    if let Some((nr, datum)) = &r.bezug {
        d.weiter(16.0, 60.0);
        // kb umsatzsteuer/storno-und-14c.md: the document names the original by number and date
        // (Abschnitt 14.11 Abs. 1 UStAE) and shows the amounts with a minus sign.
        let satz = match r.art {
            "storno" => format!(
                "Stornierung der Rechnung {nr} vom {}; die Rechnung wird in voller Höhe storniert.",
                datum_text(*datum)
            ),
            "berichtigung" => format!(
                "Berichtigung der Rechnung {nr} vom {}: es gelten die folgenden Angaben, die Beträge bleiben unverändert.",
                datum_text(*datum)
            ),
            _ => format!(
                "Diese Rechnung korrigiert und ersetzt die Rechnung {nr} vom {}.",
                datum_text(*datum)
            ),
        };
        d.text(RAND, d.y, 9.0, false, &satz);
    }
    d.weiter(26.0, 60.0);
    let steuer_spalte = r.positionen.iter().any(|p| p.steuersatz > Betrag::ZERO);
    let (x_menge, x_preis, x_ust, x_betrag) = (330.0, 420.0, 470.0, BREITE - RAND);
    d.text(RAND, d.y, 8.0, true, "Pos.");
    d.text(RAND + 28.0, d.y, 8.0, true, "Bezeichnung");
    d.rechts(x_menge, d.y, 8.0, true, "Menge");
    d.rechts(x_preis, d.y, 8.0, true, "Einzelpreis");
    if steuer_spalte {
        d.rechts(x_ust, d.y, 8.0, true, "USt");
    }
    d.rechts(x_betrag, d.y, 8.0, true, "Betrag (EUR)");
    d.weiter(5.0, 60.0);
    d.linie(RAND, BREITE - RAND, d.y);
    for p in r.positionen {
        d.weiter(14.0, 80.0);
        d.text(RAND, d.y, 9.0, false, &p.pos.to_string());
        d.rechts(
            x_menge,
            d.y,
            9.0,
            false,
            &format!("{} {}", menge_text(p.menge), p.einheit),
        );
        d.rechts(x_preis, d.y, 9.0, false, &betrag_text(p.preis_netto));
        if steuer_spalte && p.steuersatz > Betrag::ZERO {
            d.rechts(x_ust, d.y, 9.0, false, &format!("{} %", satz_text(Some(p.steuersatz))));
        }
        d.rechts(x_betrag, d.y, 9.0, false, &betrag_text(p.netto));
        for (i, z) in pdf::umbrechen(&p.bezeichnung, 9.0, false, 220.0).iter().enumerate() {
            if i > 0 {
                d.weiter(11.0, 80.0);
            }
            d.text(RAND + 28.0, d.y, 9.0, false, z);
        }
    }
    d.weiter(8.0, 80.0);
    d.linie(300.0, BREITE - RAND, d.y);
    let s = summen(r.positionen);
    let summe = |d: &mut Dokument, l: &str, b: Betrag, fett: bool| {
        d.weiter(14.0, 60.0);
        d.text(300.0, d.y, 9.0, fett, l);
        d.rechts(x_betrag, d.y, 9.0, fett, &betrag_text(b));
    };
    if !s.steuer.is_empty() {
        summe(&mut d, "Summe netto", s.netto, false);
        for st in &s.steuer {
            summe(
                &mut d,
                &format!(
                    "Umsatzsteuer {} % auf {}",
                    satz_text(Some(st.satz)),
                    betrag_text(st.netto)
                ),
                st.steuer,
                false,
            );
        }
    }
    summe(&mut d, "Gesamtbetrag (EUR)", s.brutto, true);
    // § 14 Abs. 5 Satz 2 UStG: each Anzahlung with its tax, then what remains to pay.
    let mut amount_due = s.brutto;
    for a in r.deductions {
        summe(
            &mut d,
            &format!("Abzüglich Anzahlung {}", a.number),
            -(a.net + a.tax),
            false,
        );
        d.weiter(11.0, 60.0);
        d.text(
            300.0,
            d.y,
            7.5,
            false,
            &format!(
                "vereinnahmt bis {}; Entgelt {}, Umsatzsteuer {}",
                datum_text(a.received_until),
                betrag_text(a.net),
                betrag_text(a.tax)
            ),
        );
        amount_due -= a.net + a.tax;
    }
    if !r.deductions.is_empty() {
        summe(&mut d, "Zahlbetrag (EUR)", amount_due, true);
    }
    d.weiter(10.0, 60.0);
    for h in r.hinweise {
        d.weiter(13.0, 60.0);
        d.text(RAND, d.y, 9.0, true, &h.text);
    }
    if r.art != "storno" && amount_due > Betrag::ZERO {
        d.weiter(18.0, 60.0);
        let mut z = format!("Zahlbar bis {} ohne Abzug.", datum_text(r.faellig_am));
        if let Some(i) = &r.absender.iban {
            z += &format!(" Bitte überweisen Sie auf IBAN {i} mit der Rechnungsnummer als Verwendungszweck.");
        }
        for l in pdf::umbrechen(&z, 9.0, false, BREITE - 2.0 * RAND) {
            d.text(RAND, d.y, 9.0, false, &l);
            d.weiter(12.0, 60.0);
        }
    }
    if let Some(t) = r.text.filter(|t| !t.trim().is_empty()) {
        d.weiter(10.0, 60.0);
        freitext(&mut d, t);
    }
    match &r.anhang {
        Some(a) => d.fertig_pdfa(a),
        None => d.fertig(),
    }
}

/// The ZUGFeRD file of a Beleg: the XML of the profile EN 16931 and the PDF/A-3 drawn from the same
/// values with that XML embedded (kb e-rechnung-erzeugen-xrechnung-und-zugferd.md, 5.3).
pub fn zugferd(
    b: &crate::erechnung::Beleg,
    formate: &[crate::erechnung::Format],
    hinweise: &[RechnungHinweis],
    text: Option<&str>,
    logo: Option<pdf::Bild>,
) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let xml = crate::erechnung::schreiben(b, formate, crate::erechnung::Syntax::Zugferd)?.into_bytes();
    let k = &b.kaeufer;
    let kunde = Geschaeftspartner {
        geschaeftspartner_id: Uuid::nil(),
        rollen: vec![partner::PartnerRolle::Kunde],
        name: k.name.clone(),
        nummer: k.referenz.clone(),
        strasse: k.strasse.clone(),
        plz: k.plz.clone(),
        ort: k.ort.clone(),
        land: k.land.clone(),
        sitz: if k.land == "DE" { Sitz::Inland } else { Sitz::Eu },
        email_rechnung: k.email.clone(),
        ust_idnr: k.ust_idnr.clone(),
        steuernummer: None,
        zahlungsziel_tage: None,
        kundennummer: None,
        skonto_prozent: None,
        iban: None,
        bic: None,
        kundenart: Some(Kundenart::Unternehmer),
        business_status_proof: None,
        ustid_pruefung: None,
        leitweg_id: None,
        e_rechnung: None,
        beziehung: None,
        erstellt_am: chrono::DateTime::UNIX_EPOCH,
        archiviert_am: None,
    };
    let positionen: Vec<Position> = b
        .zeilen
        .iter()
        .enumerate()
        .map(|(i, z)| Position {
            pos: i as u32 + 1,
            produkt_id: None,
            bezeichnung: z.bezeichnung.clone(),
            menge: z.menge,
            einheit: z.einheit.clone(),
            preis_netto: z.preis_netto,
            netto: rund(z.menge * z.preis_netto),
            kategorie: String::new(),
            steuersatz: z.steuersatz,
            steuerschluessel: z.steuerschluessel.clone(),
            behandlung: String::new(),
            service_kind: None,
            performed_in: None,
        })
        .collect();
    let art = match b.typ.as_str() {
        "384" if b.bezug.is_some() && positionen.iter().all(|p| p.menge < Betrag::ZERO) => "storno",
        "384" => "korrektur",
        "386" => "anzahlung",
        _ if !b.deductions.is_empty() => "schluss",
        _ => "rechnung",
    };
    let pdf = rendern(&Darstellung {
        art,
        nummer: &b.nummer,
        rechnungsdatum: b.rechnungsdatum,
        faellig_am: b.faellig_am,
        leistungsdatum: b.leistungsdatum,
        leistungszeitraum: b.leistungszeitraum.map(|(von, bis)| Leistungszeitraum { von, bis }),
        bezug: b.bezug.clone(),
        absender: &b.absender,
        kunde: &kunde,
        positionen: &positionen,
        hinweise,
        text,
        logo,
        anhang: Some(pdf::Anhang {
            xml: xml.clone(),
            datum: b.rechnungsdatum,
            profil: "EN 16931".into(),
            titel: format!(
                "{} {}",
                if matches!(art, "anzahlung" | "schluss") {
                    titel(art)
                } else {
                    "Rechnung"
                },
                b.nummer
            ),
        }),
        notizen: &b.notizen,
        deductions: &b.deductions,
    });
    Ok((pdf, xml))
}

pub(crate) async fn logo(ctx: &mut Ctx, betrieb: Uuid) -> Result<Option<pdf::Bild>, Error> {
    let hash: Option<Option<Vec<u8>>> = sqlx::query_scalar("select logo from rechnungsangaben where betrieb_id = $1")
        .bind(betrieb)
        .fetch_optional(ctx.db())
        .await?;
    let Some(hash) = hash.flatten() else { return Ok(None) };
    let bytes = datei_lesen(ctx, &hash).await?;
    Ok(pdf::bild(&bytes))
}

pub async fn datei_lesen(ctx: &mut Ctx, hash: &[u8]) -> Result<Vec<u8>, Error> {
    let Target::Mandant(m) = ctx.target else {
        return Err(internal("files belong to a Mandant"));
    };
    let ablage = ctx.services.get::<Ablage>()?;
    let h: [u8; 32] = hash.try_into().map_err(internal)?;
    Ok(ablage.lesen(ctx.db(), m, &h).await?.1)
}

pub(crate) async fn ablegen(ctx: &mut Ctx, bytes: Vec<u8>) -> Result<Vec<u8>, Error> {
    ablegen_als(ctx, bytes, "application/pdf").await
}

async fn ablegen_als(ctx: &mut Ctx, bytes: Vec<u8>, medientyp: &str) -> Result<Vec<u8>, Error> {
    let ablage = ctx.services.get::<Ablage>()?;
    Ok(ablage.ablegen(ctx, bytes, medientyp).await?.to_vec())
}

/// The e-invoice formats of the rule data valid on a day.
async fn formate(ctx: &mut Ctx, tag: NaiveDate) -> Result<Vec<crate::erechnung::Format>, Error> {
    let v = regeln::version(ctx, "e_rechnung", "formate", tag).await?;
    let e: Vec<Value> = v.eintraege()?;
    Ok(e.into_iter().filter_map(|x| serde_json::from_value(x).ok()).collect())
}

/// The model of the e-invoice from the stored Rechnung (the same values the PDF shows).
#[allow(clippy::too_many_arguments)]
fn beleg_aus(
    r: &Roh,
    kunde: &Geschaeftspartner,
    a: &Absender,
    nummer: &str,
    datum: NaiveDate,
    faellig: NaiveDate,
    bezug: Option<(String, NaiveDate)>,
    angaben: &crate::anzahlung::Angaben,
) -> crate::erechnung::Beleg {
    // An Anzahlungsrechnung (386) names the expected time of the supply in a note, not as the
    // delivery date (BT-72) of a supply done; a payment received before the invoice date in BT-7.
    let anzahlung = r.art == "anzahlung";
    crate::erechnung::Beleg {
        typ: match r.art.as_str() {
            "rechnung" | "schluss" => "380",
            "anzahlung" => "386",
            _ => "384",
        }
        .into(),
        nummer: nummer.into(),
        rechnungsdatum: datum,
        faellig_am: faellig,
        leistungsdatum: r.leistungsdatum.filter(|_| !anzahlung),
        leistungszeitraum: r.leistungszeitraum.filter(|_| !anzahlung).map(|z| (z.von, z.bis)),
        notizen: anzeige(
            &r.art,
            r.leistungsdatum,
            r.leistungszeitraum,
            r.received_on,
            datum,
            angaben,
        )
        .2,
        deductions: angaben.deductions.clone(),
        preceding: angaben.preceding.clone(),
        tax_point_date: r.received_on.filter(|d| anzahlung && *d < datum),
        absender: a.clone(),
        kaeufer: crate::erechnung::Kaeufer {
            name: kunde.name.clone(),
            strasse: kunde.strasse.clone(),
            plz: kunde.plz.clone(),
            ort: kunde.ort.clone(),
            land: kunde.land.clone(),
            ust_idnr: kunde.ust_idnr.clone(),
            email: kunde.email_rechnung.clone(),
            referenz: kunde.leitweg_id.clone().or(kunde.nummer.clone()),
        },
        zeilen: r
            .positionen
            .iter()
            .map(|p| crate::erechnung::Line {
                bezeichnung: p.bezeichnung.clone(),
                menge: p.menge,
                einheit: p.einheit.clone(),
                preis_netto: p.preis_netto,
                steuerschluessel: p.steuerschluessel.clone(),
                steuersatz: p.steuersatz,
            })
            .collect(),
        bezug,
    }
}

/// The format a Rechnung gets: a Storno, Korrektur or Berichtigung keeps the original's.
async fn format_von(ctx: &mut Ctx, r: &Roh, kunde: &Geschaeftspartner, tag: NaiveDate) -> Result<EFormat, Error> {
    if let Some(o) = r.storno_von.or(r.korrektur_von) {
        // An Entwurf stores pdf until it is issued; "als E-Rechnung berichtigen" stores the
        // e-invoice on it, which wins over the original's format.
        if r.format != EFormat::Pdf {
            return Ok(r.format);
        }
        return Ok(roh(ctx, o).await?.format);
    }
    if r.nummer.is_some() {
        return Ok(r.format);
    }
    let ku = regeln::status(ctx, tag).await?.kleinunternehmer;
    Ok(e_format(
        kunde.e_rechnung,
        kunde.leitweg_id.is_some(),
        kunde.sitz,
        kunde.kundenart,
        ku,
    ))
}

pub(crate) fn hash_hex(h: &str) -> Result<Vec<u8>, Error> {
    hex::decode(h).ok().filter(|b| b.len() == 32).ok_or_else(|| {
        validation(
            "a file is a SHA-256 in hex",
            "Eine RechnungDatei ist ein SHA-256 in Hex.",
        )
    })
}

async fn zahlungsziel(ctx: &mut Ctx, k: &Geschaeftspartner, eigen: Option<i32>, betrieb: Uuid) -> Result<i32, Error> {
    let standard: Option<Option<i32>> =
        sqlx::query_scalar("select zahlungsziel_tage from rechnungsangaben where betrieb_id = $1")
            .bind(betrieb)
            .fetch_optional(ctx.db())
            .await?;
    Ok(eigen.or(k.zahlungsziel_tage).or(standard.flatten()).unwrap_or(14))
}

async fn bezug_von(ctx: &mut Ctx, id: Option<Uuid>) -> Result<Option<(String, NaiveDate)>, Error> {
    let Some(id) = id else { return Ok(None) };
    let o = roh(ctx, id).await?;
    Ok(o.nummer.zip(o.rechnungsdatum))
}

// ---------- Commands ----------

pub struct EntwurfAnlegen;

impl Command for EntwurfAnlegen {
    const NAME: &'static str = "invoice.create_draft";
    const DESCRIPTION: &'static str = "Create the Entwurf of a Rechnung: Kunde, positions (Produkt or free line), service date or period, payment term, free text in Markdown. No number, outside the Journal; the treatment of each position and the notes are derived by the rule.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = RechnungEingabe;
    type Output = Rechnung;
    async fn handle(mut e: RechnungEingabe, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        e.rechnung_id = None;
        let art = e.art.unwrap_or(Rechnungsart::Rechnung).as_str();
        let id = entwurf_schreiben(ctx, e, art, (None, None, None)).await?;
        lesen(ctx, id).await
    }
}

pub struct EntwurfAendern;

impl Command for EntwurfAendern {
    const NAME: &'static str = "invoice.update_draft";
    const DESCRIPTION: &'static str = "Replace an Entwurf (rechnung_id and the whole draft). An issued Rechnung is refused with conflict: create a Storno- or Korrekturrechnung.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = RechnungEingabe;
    type Output = Rechnung;
    async fn handle(e: RechnungEingabe, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        let id = e
            .rechnung_id
            .ok_or_else(|| validation("rechnung_id is missing", "rechnung_id fehlt."))?;
        let r = roh(ctx, id).await?;
        if let Some(n) = &r.nummer {
            return Err(unveraenderlich(n));
        }
        // The type switch of the editor: an Entwurf of the three own kinds may change kind.
        let art = match e.art {
            Some(a) if matches!(r.art.as_str(), "rechnung" | "anzahlung" | "schluss") => a.as_str().to_string(),
            _ => r.art.clone(),
        };
        entwurf_schreiben(ctx, e, &art, (r.storno_von, r.korrektur_von, r.serie_id)).await?;
        lesen(ctx, id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RechnungId {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct RechnungGeloescht {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
}

pub struct EntwurfLoeschen;

impl Command for EntwurfLoeschen {
    const NAME: &'static str = "invoice.delete_draft";
    const DESCRIPTION: &'static str =
        "Delete an Entwurf; it had no number, so no gap arises. An issued Rechnung is refused with conflict.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = RechnungId;
    type Output = RechnungGeloescht;
    async fn handle(p: RechnungId, ctx: &mut Ctx) -> Result<RechnungGeloescht, Error> {
        let r = roh(ctx, p.rechnung_id).await?;
        if let Some(n) = &r.nummer {
            return Err(unveraenderlich(n));
        }
        sqlx::query("delete from rechnung where id = $1")
            .bind(p.rechnung_id)
            .execute(ctx.db())
            .await?;
        Ok(RechnungGeloescht {
            rechnung_id: p.rechnung_id,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "RechnungInhalt")]
pub struct Inhalt {
    #[serde(rename = "media_type")]
    pub medientyp: String,
    /// base64.
    #[serde(rename = "content")]
    pub inhalt: String,
}

pub struct Vorschau;

impl Command for Vorschau {
    const NAME: &'static str = "invoice.preview";
    const DESCRIPTION: &'static str = "The page of an Entwurf as it would be issued (PDF, base64), with ENTWURF for the number; for an issued Rechnung its stored file.";
    const KIND: Kind = Kind::Query;
    type Payload = RechnungId;
    type Output = Inhalt;
    async fn handle(p: RechnungId, ctx: &mut Ctx) -> Result<Inhalt, Error> {
        use base64::Engine;
        let r = lesen(ctx, p.rechnung_id).await?;
        let bytes = match r.dateien.first() {
            Some(d) => datei_lesen(ctx, &hash_hex(&d.hash)?).await?,
            None => {
                let datum = ctx.heute();
                let ziel = zahlungsziel(ctx, &r.kunde, r.zahlungsziel_tage, r.betrieb_id).await?;
                let bezug = bezug_von(ctx, r.storno_von.or(r.korrektur_von)).await?;
                let logo = logo(ctx, r.betrieb_id).await?;
                let o = roh(ctx, r.rechnung_id).await?;
                let angaben = if o.art == "schluss" {
                    crate::anzahlung::angaben(ctx, &o, datum).await?
                } else {
                    Default::default()
                };
                let (leistungsdatum, leistungszeitraum, notizen) = anzeige(
                    &r.art,
                    r.leistungsdatum,
                    r.leistungszeitraum,
                    r.received_on,
                    datum,
                    &angaben,
                );
                rendern(&Darstellung {
                    art: &r.art,
                    nummer: "ENTWURF",
                    rechnungsdatum: datum,
                    faellig_am: datum + Duration::days(ziel.into()),
                    leistungsdatum,
                    leistungszeitraum,
                    notizen: &notizen,
                    deductions: &r.deductions,
                    bezug,
                    absender: &r.absender,
                    kunde: &r.kunde,
                    positionen: &r.positionen,
                    hinweise: &r.hinweise,
                    text: r.text.as_deref(),
                    logo,
                    anhang: None,
                })
            }
        };
        Ok(Inhalt {
            medientyp: "application/pdf".into(),
            inhalt: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }
}

/// The next number of the product's Nummernkreis of a Betrieb; the counter moves on.
async fn naechste_nummer(ctx: &mut Ctx, betrieb: Uuid, jahr: i32) -> Result<(String, i64), Error> {
    sqlx::query("insert into rechnungsangaben (mandant_id, betrieb_id) values ($1, $2) on conflict do nothing")
        .bind(ctx.target.id())
        .bind(betrieb)
        .execute(ctx.db())
        .await?;
    // The row lock makes two callers wait for each other (the chain lock of the Mandant does too).
    let (muster, n): (String, i64) =
        sqlx::query_as("select muster, naechste from rechnungsangaben where betrieb_id = $1 for update")
            .bind(betrieb)
            .fetch_one(ctx.db())
            .await?;
    sqlx::query("update rechnungsangaben set naechste = naechste + 1 where betrieb_id = $1")
        .bind(betrieb)
        .execute(ctx.db())
        .await?;
    Ok((nummer_nach(&muster, jahr, n), n))
}

pub(crate) fn nummer_nach(muster: &str, jahr: i32, n: i64) -> String {
    let mut s = muster.replace("{jahr}", &jahr.to_string());
    if let Some(i) = s.find("{nummer:") {
        let ende = s[i..].find('}').map_or(s.len() - 1, |e| i + e);
        let breite: usize = s[i + 8..ende].parse().unwrap_or(1);
        s.replace_range(i..=ende, &format!("{n:0breite$}"));
    }
    s.replace("{nummer}", &n.to_string())
}

/// Whether two days lie in one Voranmeldungszeitraum (`monat`, `quartal`; `befreit`: the year).
pub fn ein_zeitraum(vaz: &str, a: NaiveDate, b: NaiveDate) -> bool {
    a.year() == b.year()
        && match vaz {
            "befreit" => true,
            "quartal" => a.month0() / 3 == b.month0() / 3,
            _ => a.month() == b.month(),
        }
}

/// The last day to issue a Rechnung for an EU § 3a Abs. 2 service or an innergemeinschaftliche
/// Lieferung: the 15th of the month after the performance (§ 14a Abs. 1 Satz 2, Abs. 3 Satz 1
/// UStG; kb rechnungsanforderungen-vorsteuer.md, "Pflichthinweise je Fall").
pub fn frist_14a(leistung: NaiveDate) -> NaiveDate {
    let n = leistung.checked_add_months(chrono::Months::new(1)).expect("date");
    NaiveDate::from_ymd_opt(n.year(), n.month(), 15).expect("date")
}

/// The notice for a Rechnung issued after the day of § 14a UStG (en, de); none when in time.
pub fn frist_14a_warnung(leistung: NaiveDate, rechnungsdatum: NaiveDate) -> Option<(String, String)> {
    let frist = frist_14a(leistung);
    (rechnungsdatum > frist).then(|| {
        (
            format!("This Rechnung was due by {} (§ 14a Abs. 1 Satz 2, Abs. 3 Satz 1 UStG; the 15th, not moved for a weekend or holiday). Issued later it stays valid and the turnover keeps its period; missing the day is no administrative offence (Abschnitt 14a.1 Abs. 3 Satz 4 UStAE).", datum_text(frist)),
            format!("Diese Rechnung war bis {} auszustellen (§ 14a Abs. 1 Satz 2, Abs. 3 Satz 1 UStG; der 15., ohne Verschiebung bei Wochenende oder Feiertag). Später ausgestellt bleibt sie gültig, der Umsatz behält seinen Zeitraum; das Versäumen ist keine Ordnungswidrigkeit (Abschnitt 14a.1 Abs. 3 Satz 4 UStAE).", datum_text(frist)),
        )
    })
}

/// The last day of § 14 Abs. 2 Satz 2 UStG: six months after the supply, the day with the same
/// number (§ 108 Abs. 1 AO with §§ 187 Abs. 1, 188 Abs. 2 BGB; kb rechnungsanforderungen-vorsteuer.md,
/// "Ergebnis"), not moved for a weekend or holiday: the earlier, safe day (case re-frist-006). A
/// month without that day gives its last day, again the earlier one.
pub fn frist_14_abs_2(leistung: NaiveDate) -> NaiveDate {
    leistung.checked_add_months(chrono::Months::new(6)).expect("date")
}

/// Whether § 14 Abs. 2 Satz 2 UStG obliges to issue this Rechnung within six months: a turnover not
/// tax-free under § 4 Nr. 8 bis 29 UStG to a business (Nr. 1), a taxable Werklieferung or service
/// connected with a Grundstück to anyone (Nr. 3). Not taxable at home: whether a duty exists is
/// open (re-frist-008), so no notice; the EU cases have the earlier day of § 14a UStG. `unternehmer`: the
/// recipient falls under Nr. 1 or 2 (Kundenart::rechnungspflicht).
pub fn pflicht_14_abs_2(unternehmer: bool, pos: &[Position]) -> bool {
    pos.iter().any(|p| match p.steuerschluessel.as_str() {
        "UST_19" | "UST_7" => unternehmer || p.service_kind == Some(ServiceKind::Property),
        "UST_13B_AUSGANG" | "FREI_MIT_VST" | "KLEINUNTERNEHMER" => unternehmer,
        _ => false,
    })
}

/// The notice for a Rechnung issued after the day of § 14 Abs. 2 Satz 2 UStG (en, de); none when
/// in time. Missing the day is the offence of § 26a Abs. 2 Nr. 1 UStG (re-frist-007).
pub fn frist_14_abs_2_warnung(leistung: NaiveDate, rechnungsdatum: NaiveDate) -> Option<(String, String)> {
    let frist = frist_14_abs_2(leistung);
    (rechnungsdatum > frist).then(|| {
        (
            format!("This Rechnung was due by {} (§ 14 Abs. 2 Satz 2 UStG: six months after the service; not moved for a weekend or holiday). It is issued all the same; issuing it late is an administrative offence under § 26a Abs. 2 Nr. 1 UStG.", datum_text(frist)),
            format!("Diese Rechnung war bis {} auszustellen (§ 14 Abs. 2 Satz 2 UStG: sechs Monate nach der Leistung; ohne Verschiebung bei Wochenende oder Feiertag). Sie wird trotzdem ausgestellt; das verspätete Ausstellen ist eine Ordnungswidrigkeit nach § 26a Abs. 2 Nr. 1 UStG.", datum_text(frist)),
        )
    })
}

/// Teilleistungen with an Entgelt agreed per month (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 2 und 3
/// UStG; Abschnitt 13.1 Abs. 4 Satz 2, 13.4 UStAE; kb soll-und-istversteuerung.md): a period of
/// whole months, the net amount an equal price per month to the cent; one part per month,
/// executed at its last day. Anything else is refused, never spread by assumption.
pub fn teilleistungen(von: NaiveDate, bis: NaiveDate, netto: Betrag) -> Result<Vec<(NaiveDate, Betrag)>, Error> {
    let monatsende = |d: NaiveDate| {
        d.with_day(1)
            .and_then(|e| e.checked_add_months(chrono::Months::new(1)))
            .and_then(|e| e.pred_opt())
            .expect("date")
    };
    let ganz = von.day() == 1 && bis == monatsende(bis) && bis > von;
    let monate = (bis.year() - von.year()) * 12 + bis.month() as i32 - von.month() as i32 + 1;
    let anteil = netto / Betrag::from(monate.max(1));
    if !ganz || rund(anteil) != anteil {
        return Err(validation(
            "Teilleistungen need a period of whole months and a net amount that is the same price for each month to the cent",
            "Teilleistungen brauchen einen Zeitraum aus ganzen Monaten und einen Nettobetrag, der für jeden Monat derselbe Preis auf den Cent ist.",
        )
        .next("Give the period from the first to the last day of the months and the monthly price as the price of the position, the number of months as its quantity.")
        .next_de("Zeitraum vom Ersten bis zum Letzten der Monate angeben, den Monatspreis als Preis und die Zahl der Monate als Menge"));
    }
    Ok((0..monate)
        .map(|i| {
            (
                monatsende(von.checked_add_months(chrono::Months::new(i as u32)).expect("date")),
                anteil,
            )
        })
        .collect())
}

/// A sonstige Leistung is executed when completed, a Dauerleistung at its end, unless parts with
/// prices of their own were agreed (Teilleistungen: § 13 Abs. 1 Nr. 1 Buchst. a Satz 2 und 3 UStG,
/// Abschnitt 13.1 Abs. 3 Satz 2 UStAE). The product does not hold that fact, so a period over
/// more than one Voranmeldungszeitraum is refused (gate, D-262); within one both readings meet.
async fn zeitraum_pruefen(ctx: &mut Ctx, r: &Roh) -> Result<(), Error> {
    let (None, Some(z)) = (r.leistungsdatum, r.leistungszeitraum) else {
        return Ok(());
    };
    let mut vaz = vec![];
    for tag in [z.von, z.bis] {
        let v: Option<String> = sqlx::query_scalar(
            "select wert #>> '{}' from stammdaten_stand where feld = 'voranmeldungszeitraum' and gueltig_ab <= $1
             order by gueltig_ab desc limit 1",
        )
        .bind(tag)
        .fetch_optional(ctx.db())
        .await?
        .flatten();
        vaz.push(v.unwrap_or_else(|| "monat".into()));
    }
    if vaz[0] == vaz[1] && ein_zeitraum(&vaz[0], z.von, z.bis) {
        return Ok(());
    }
    let (von, bis) = (datum_text(z.von), datum_text(z.bis));
    Err(validation(
        format!("the period {von} to {bis} spans more than one Voranmeldungszeitraum; whether it is one service completed at its end or parts with prices of their own decides when the tax arises (§ 13 Abs. 1 Nr. 1 Buchst. a UStG)"),
        format!("Der Leistungszeitraum {von} bis {bis} reicht über mehr als einen Voranmeldungszeitraum; ob es eine an seinem Ende vollendete Leistung ist oder Teile mit eigenem Preis, entscheidet, wann die Steuer entsteht (§ 13 Abs. 1 Nr. 1 Buchst. a UStG)."),
    )
    .next("Create one Rechnung per Voranmeldungszeitraum, or give a Leistungsdatum instead of the period when it is one service completed on that day.")
    .next_de("Je Voranmeldungszeitraum eine Rechnung erstellen, oder statt des Zeitraums ein Leistungsdatum angeben, wenn es eine an diesem Tag vollendete Leistung ist"))
}

/// One capture line per Kategorie and rate, "noch offen" against Forderungen, the given Beleg.
#[allow(clippy::too_many_arguments)]
async fn buchen_mit_beleg(
    ctx: &mut Ctx,
    r: &Roh,
    kunde: &Geschaeftspartner,
    nummer: &str,
    datum: NaiveDate,
    beleg: Uuid,
    korrektur: Option<Uuid>,
    am: Option<NaiveDate>,
) -> Result<Uuid, Error> {
    if !r.teilleistungen && am.is_none() {
        zeitraum_pruefen(ctx, r).await?;
    }
    let mut zeilen: Vec<ZeileErfassung> = vec![];
    for p in &r.positionen {
        match zeilen
            .iter_mut()
            .find(|z| z.kategorie.as_deref() == Some(&p.kategorie) && z.steuersatz == Some(p.steuersatz))
        {
            Some(z) => z.netto = Some(z.netto.unwrap_or_default() + p.netto),
            None => zeilen.push(ZeileErfassung {
                kategorie: Some(p.kategorie.clone()),
                netto: Some(p.netto),
                steuersatz: Some(p.steuersatz),
                ..Default::default()
            }),
        }
    }
    // Teilleistungen: one line per month and Kategorie, executed at the month's end.
    if r.teilleistungen && am.is_none() {
        let z = r
            .leistungszeitraum
            .filter(|_| r.leistungsdatum.is_none())
            .ok_or_else(|| {
                validation(
                    "Teilleistungen need a Leistungszeitraum (and no Leistungsdatum)",
                    "Teilleistungen brauchen einen Leistungszeitraum (und kein Leistungsdatum).",
                )
            })?;
        let mut je_monat = vec![];
        for g in zeilen {
            for (tag, netto) in teilleistungen(z.von, z.bis, g.netto.unwrap_or_default())? {
                je_monat.push(ZeileErfassung {
                    netto: Some(netto),
                    leistungsdatum: Some(tag),
                    ..g.clone()
                });
            }
        }
        zeilen = je_monat;
    }
    let e = Erfassung {
        auf_berichtigung_warten: false,
        berichtigung_zugang: None,
        prepayment_for: None,
        prepayments: None,
        deducted_on_invoice: None,
        e_rechnung_weg: None,
        self_billing_tax: None,
        input_tax_share: None,
        not_paid_before: false,
        beleg_id: Some(beleg),
        eigenbeleg: None,
        vorgang_id: None,
        betrieb_id: Some(r.betrieb_id),
        belegdaten: BelegdatenEingabe {
            belegart: Some(crate::eingang::Belegart::Rechnung),
            aussteller: Some(kunde.name.clone()),
            belegdatum: Some(datum),
            // A change of the base (§ 17 UStG) decides on its own day.
            leistungsdatum: am.or(r.leistungstag()),
            rechnungsnummer: Some(nummer.into()),
            brutto: Some(summen(&r.positionen).brutto),
            zeilen,
            ..Default::default()
        },
        erstattung: false,
        refunded_on: None,
        bezahlt: Some(Bezahlt::NochOffen),
        text: Some(format!("Rechnung {nummer} an {}", kunde.name)),
        geschaeftspartner_id: Some(kunde.geschaeftspartner_id),
        bewirtung: None,
        gift: None,
        typical_work_clothing: None,
        gesellschafter_id: None,
        erstattet: None,
        prepaid_period: None,
        paid_in_advance: false,
    };
    crate::erfassung::erfassen(ctx, e, korrektur, None, None)
        .await
        .map_err(Error::without_retry)?
        .buchung_id
        .ok_or_else(|| {
            validation(
                "this Rechnung looks like one booked already (same content); see the Rückfrage in the Eingang",
                "Diese Rechnung sieht aus wie eine schon gebuchte (gleicher Inhalt); sieh die Rückfrage im Eingang.",
            )
        })
}

#[allow(clippy::too_many_arguments)]
async fn buchen(
    ctx: &mut Ctx,
    r: &Roh,
    kunde: &Geschaeftspartner,
    nummer: &str,
    datum: NaiveDate,
    seiten: &[Vec<u8>],
    korrektur: Option<Uuid>,
    am: Option<NaiveDate>,
) -> Result<Uuid, Error> {
    let beleg = crate::journal::neuer_beleg(ctx, seiten, None, None, None, &[], None).await?;
    buchen_mit_beleg(ctx, r, kunde, nummer, datum, beleg, korrektur, am).await
}

/// Refuses a Storno or Korrektur of a Rechnung whose Posten has payments.
async fn ohne_zahlungen(ctx: &mut Ctx, o: &Roh) -> Result<(), Error> {
    let nr = o.nummer.clone().unwrap_or_default();
    let n: i64 = sqlx::query_scalar(
        "select count(*) from zahlung z where z.posten_id = $1 and z.weg <> 'verrechnung'
           and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)",
    )
    .bind(o.posten_id())
    .fetch_one(ctx.db())
    .await?;
    if n > 0 {
        return Err(
            Error::new(Code::Conflict, format!("payments are linked to Rechnung {nr}"))
                .de(format!("Mit der Rechnung {nr} sind Zahlungen verbunden."))
                .next("Reverse the payment first (buchung.storno or Zuordnung lösen).")
                .next_de("Zahlung zuerst zurückbuchen"),
        );
    }
    Ok(())
}

/// The file a Rechnung gets (kb e-rechnung-erzeugen-xrechnung-und-zugferd.md, 1.4): the Kunde's
/// stated format; XRechnung for a public buyer (Leitweg-ID); ZUGFeRD EN 16931 for a business at
/// home; a PDF otherwise (no obligation: abroad, consumers, a Kleinunternehmer, § 34a Satz 4 UStDV).
pub fn e_format(
    wunsch: Option<EFormat>,
    leitweg_id: bool,
    sitz: Sitz,
    kundenart: Option<Kundenart>,
    kleinunternehmer: bool,
) -> EFormat {
    match (wunsch, leitweg_id) {
        (Some(w), _) => w,
        (None, true) => EFormat::Xrechnung,
        _ if sitz == Sitz::Inland && kundenart == Some(Kundenart::Unternehmer) && !kleinunternehmer => EFormat::Zugferd,
        _ => EFormat::Pdf,
    }
}

/// What § 27 Abs. 38 UStG allows for a Rechnung that is no e-invoice, to a business at home that
/// would need one (kb accounting/e-rechnung.md, "Stichtage"): both the service and the day of
/// transmission count, and an electronic file other than an e-invoice needs consent.
#[derive(Debug, PartialEq, Eq)]
pub enum ERechnungLage {
    /// Paper within Nr. 1.
    Zulaessig,
    /// Nr. 1, electronic: with the recipient's consent.
    Zustimmung,
    /// Nr. 2: only with a Gesamtumsatz of the previous year of at most 800,000 euro.
    Umsatzgrenze,
    /// No transition applies.
    Pflicht,
}

impl ERechnungLage {
    pub fn code(&self) -> &'static str {
        match self {
            ERechnungLage::Zulaessig => "zulaessig",
            ERechnungLage::Zustimmung => "zustimmung",
            ERechnungLage::Umsatzgrenze => "umsatzgrenze",
            ERechnungLage::Pflicht => "e_rechnung_pflicht",
        }
    }
}

/// One Nummer of § 27 Abs. 38 UStG as rule data (`e_rechnung uebergang`).
#[derive(Clone, Debug, Deserialize)]
pub struct Nummer {
    pub leistung_ab: NaiveDate,
    pub leistung_bis: NaiveDate,
    pub uebermittelt_bis: NaiveDate,
    #[serde(default)]
    pub umsatz_vorjahr_bis: Option<Betrag>,
}

/// The transition of the e-invoice duty and the Kleinbetrag limit (rule data `e_rechnung
/// uebergang`; kb accounting/e-rechnung.md, "Stichtage der Ausstellungspflicht").
#[derive(Clone, Debug)]
pub struct Uebergang {
    pub nr_1: Nummer,
    pub nr_2: Nummer,
    pub kleinbetrag: Betrag,
}

impl Uebergang {
    pub fn aus(eintraege: &[Value]) -> Result<Self, Error> {
        let e = |k: &str| {
            eintraege
                .iter()
                .find(|x| x["schluessel"] == k)
                .cloned()
                .ok_or_else(|| internal(format!("rule data e_rechnung uebergang has no {k}")))
        };
        let kb: Value = e("kleinbetrag")?;
        Ok(Uebergang {
            nr_1: serde_json::from_value(e("nr_1")?).map_err(internal)?,
            nr_2: serde_json::from_value(e("nr_2")?).map_err(internal)?,
            kleinbetrag: serde_json::from_value(kb["betrag_bis"].clone()).map_err(internal)?,
        })
    }
}

pub(crate) async fn uebergang(ctx: &mut Ctx, tag: NaiveDate) -> Result<Uebergang, Error> {
    let v = regeln::version(ctx, "e_rechnung", "uebergang", tag).await?;
    Uebergang::aus(&v.eintraege::<Value>()?)
}

pub fn e_rechnung_lage(
    u: &Uebergang,
    leistung: NaiveDate,
    uebermittelt: NaiveDate,
    elektronisch: bool,
) -> ERechnungLage {
    let gilt = |n: &Nummer| (n.leistung_ab..=n.leistung_bis).contains(&leistung) && uebermittelt <= n.uebermittelt_bis;
    if gilt(&u.nr_1) {
        if elektronisch {
            ERechnungLage::Zustimmung
        } else {
            ERechnungLage::Zulaessig
        }
    } else if gilt(&u.nr_2) {
        ERechnungLage::Umsatzgrenze
    } else {
        ERechnungLage::Pflicht
    }
}

/// Whether a plain PDF may go to a business at home for a service of 2027 (§ 27 Abs. 38 Nr. 2
/// UStG; owner decision 2026-11-24): only with the Gesamtumsatz of the previous year recorded and
/// at most 800,000 euro, and the recipient's consent. The structured Rechnung is always allowed.
pub fn pdf_pruefen(
    u: &Uebergang,
    lage: &ERechnungLage,
    vorjahr: Option<Betrag>,
    zustimmung: bool,
) -> Result<(), Error> {
    let strukturiert = |en: &str, de: &str| {
        validation(en.to_string(), de.to_string())
            .next("Issue the structured Rechnung (ZUGFeRD or XRechnung for the Kunde).")
            .next_de("Die strukturierte Rechnung ausstellen")
    };
    match lage {
        ERechnungLage::Pflicht => {
            return Err(strukturiert(
                "no transition of § 27 Abs. 38 UStG covers this Rechnung (service and day of transmission): a business at home gets the structured Rechnung",
                "Für diese Rechnung gilt keine Übergangsregel des § 27 Abs. 38 UStG (Leistung und Tag der Übermittlung): ein Unternehmen im Inland bekommt die strukturierte Rechnung.",
            ));
        }
        ERechnungLage::Umsatzgrenze => {}
        _ => return Ok(()),
    }
    let grenze = u.nr_2.umsatz_vorjahr_bis.unwrap_or_default();
    match vorjahr {
        None => Err(validation(
            "for a service of 2027 a Rechnung other than the structured one is allowed only with a Gesamtumsatz of the previous year of at most 800,000 euro (§ 27 Abs. 38 Nr. 2 UStG); it is not recorded",
            "Für eine Leistung aus 2027 ist eine andere als die strukturierte Rechnung nur zulässig, wenn der Gesamtumsatz des Vorjahres höchstens 800.000 Euro betrug (§ 27 Abs. 38 Nr. 2 UStG); er ist nicht erfasst.",
        )
        .next("Record the previous year's turnover or issue the structured Rechnung.")
        .next_de("Vorjahresumsatz erfassen oder die strukturierte Rechnung ausstellen")),
        Some(v) if v > grenze => Err(strukturiert(
            "the Gesamtumsatz of the previous year exceeds 800,000 euro: a service of 2027 needs the structured Rechnung (§ 27 Abs. 38 Nr. 2 UStG)",
            "Der Gesamtumsatz des Vorjahres liegt über 800.000 Euro: eine Leistung aus 2027 braucht die strukturierte Rechnung (§ 27 Abs. 38 Nr. 2 UStG).",
        )),
        Some(_) if !zustimmung => Err(strukturiert(
            "a PDF for a service of 2027 needs the recipient's consent (§ 27 Abs. 38 Nr. 2 UStG)",
            "Eine PDF-Rechnung für eine Leistung aus 2027 braucht die Zustimmung des Empfängers (§ 27 Abs. 38 Nr. 2 UStG).",
        )),
        Some(_) => Ok(()),
    }
}

/// The description of position `n`: its own, else the Produkt's; an empty one is refused
/// (§ 14 Abs. 4 Satz 1 Nr. 5 UStG).
pub fn bezeichnung_von(n: usize, eigene: Option<&str>, produkt: Option<&str>) -> Result<String, Error> {
    eigene
        .filter(|s| !s.trim().is_empty())
        .or(produkt)
        .map(String::from)
        .ok_or_else(|| {
            validation(
                format!("position {n} needs a Produkt or a bezeichnung"),
                format!("Position {n} braucht ein Produkt oder eine Bezeichnung."),
            )
        })
}

/// A description that says nothing about the kind and scope of the service (§ 14 Abs. 4 Satz 1
/// Nr. 5 UStG): no letter at all, or one of a few generic phrases without a reference. A notice,
/// never a refusal (owner decision 2026-11-24); an empty one is refused when the position is made.
pub fn beschreibung_vage(b: &str) -> bool {
    // ponytail: a fixed list of phrases; widen it when the notice misses real cases.
    const ALLGEMEIN: [&str; 10] = [
        "leistung",
        "leistungen",
        "dienstleistung",
        "dienstleistungen",
        "leistungen laut vereinbarung",
        "leistung laut vereinbarung",
        "leistungen lt. vereinbarung",
        "wie besprochen",
        "diverses",
        "sonstiges",
    ];
    let t: String = b
        .trim()
        .trim_end_matches('.')
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    !t.chars().any(char::is_alphabetic) || ALLGEMEIN.contains(&t.as_str())
}

/// Whether the e-invoice obligation reaches this Rechnung at all: between businesses at home, not
/// for a Kleinunternehmer (§ 34a Satz 4 UStDV), not up to 250 euro (Abschnitt 14.6 Abs. 4 UStAE),
/// not for turnovers tax-free under § 4 Nr. 8 to 29 UStG (§ 14 Abs. 2 Satz 2 Nr. 1 UStG), and only
/// for services after 31.12.2024 (§ 27 Abs. 38 UStG).
pub fn e_pflicht(
    u: &Uebergang,
    k: &Geschaeftspartner,
    pos: &[Position],
    leistung: NaiveDate,
    brutto: Betrag,
    ku: bool,
) -> bool {
    k.sitz == Sitz::Inland
        && k.kundenart == Some(Kundenart::Unternehmer)
        && !ku
        && brutto > u.kleinbetrag
        && !pos.iter().all(|p| p.kategorie == "erloes_steuerfrei")
        && leistung >= u.nr_1.leistung_ab
}

/// The hint or warning for a Rechnung that goes out as PDF where an e-invoice may be due.
fn e_rechnung_warnen(
    ctx: &mut Ctx,
    u: &Uebergang,
    leistung: NaiveDate,
    uebermittelt: NaiveDate,
    elektronisch: bool,
) -> Vec<RechnungHinweis> {
    match e_rechnung_lage(u, leistung, uebermittelt, elektronisch) {
        ERechnungLage::Zulaessig => vec![],
        ERechnungLage::Zustimmung => vec![RechnungHinweis {
            code: "e_rechnung_zustimmung".into(),
            text: "Für eine Leistung bis 31.12.2026, übermittelt bis 31.12.2026, ist eine PDF-Rechnung an einen inländischen Unternehmer mit seiner Zustimmung zulässig.".into(),
            norm: "§ 27 Abs. 38 Nr. 1 UStG".into(),
        }],
        ERechnungLage::Umsatzgrenze => {
            ctx.warn(
                "e_rechnung",
                "For a service of 2027 a Rechnung other than an e-invoice is allowed only if your Gesamtumsatz 2026 was at most 800,000 euro, and as an electronic file only with the recipient's consent (§ 27 Abs. 38 Nr. 2 UStG). Choose ZUGFeRD or XRechnung for the Kunde otherwise.",
                "Für eine Leistung aus 2027 ist eine andere Rechnung als eine E-Rechnung nur zulässig, wenn dein Gesamtumsatz 2026 höchstens 800.000 Euro betrug, und als elektronische Datei nur mit Zustimmung des Empfängers (§ 27 Abs. 38 Nr. 2 UStG). Sonst beim Kunden ZUGFeRD oder XRechnung wählen.",
            );
            vec![]
        }
        ERechnungLage::Pflicht => {
            ctx.warn(
                "e_rechnung",
                &format!("This Kunde needs an e-invoice: the transition of § 27 Abs. 38 UStG does not cover a Rechnung transmitted on {uebermittelt} for a service of {}. Choose ZUGFeRD or XRechnung for the Kunde.", leistung.year()),
                &format!("Dieser Kunde braucht eine E-Rechnung: die Übergangsregel des § 27 Abs. 38 UStG gilt nicht für eine am {} übermittelte Rechnung über eine Leistung aus {}. Beim Kunden ZUGFeRD oder XRechnung wählen.", datum_text(uebermittelt), leistung.year()),
            );
            vec![]
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AusstellenPayload {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    #[serde(default)]
    #[serde(rename = "invoice_date", alias = "rechnungsdatum")]
    pub rechnungsdatum: Option<NaiveDate>,
    /// The answer to the question of a Rechnung to a Kunde with Anzahlungen received and not
    /// settled: none of them belongs to this supply.
    #[serde(default)]
    pub unrelated_anzahlungen: bool,
}

pub(crate) async fn ausstellen(ctx: &mut Ctx, p: AusstellenPayload) -> Result<Rechnung, Error> {
    let r = roh(ctx, p.rechnung_id).await?;
    if let Some(n) = &r.nummer {
        return Err(unveraenderlich(n));
    }
    let kunde = partner::einer(ctx, r.kunde_id).await?;
    let a = absender(ctx, r.betrieb_id).await?;
    let datum = p.rechnungsdatum.unwrap_or_else(|| ctx.heute());
    let tag = r.leistungstag().unwrap_or(datum);
    // The rule again on the day: the status may have changed since the Entwurf.
    let eingabe: Vec<PositionEingabe> = r
        .positionen
        .iter()
        .map(|p| PositionEingabe {
            produkt_id: None,
            bezeichnung: Some(p.bezeichnung.clone()),
            menge: p.menge,
            einheit: Some(p.einheit.clone()),
            preis_netto: Some(p.preis_netto),
            kategorie: Some(p.kategorie.clone()),
            steuersatz: Some(p.steuersatz),
            service_kind: p.service_kind,
            performed_in: p.performed_in,
        })
        .collect();
    let (_, mut hinweise) = behandeln(ctx, &kunde, &eingabe, tag).await?;
    let ku = regeln::status(ctx, tag).await?.kleinunternehmer;
    let f = fehlend(
        &a,
        &kunde,
        &r.positionen,
        r.leistungstag().is_some() || r.service_time_not_agreed,
        ku,
        ctx.sprache == Sprache::En,
    );
    if !f.is_empty() {
        let liste = f.iter().map(|x| x.text.clone()).collect::<Vec<_>>().join("; ");
        return Err(validation(
            format!("the Rechnung lacks mandatory content (§ 14 Abs. 4 UStG): {liste}"),
            format!("Der Rechnung fehlen Pflichtangaben (§ 14 Abs. 4 UStG): {liste}"),
        )
        .next(format!("Enter: {liste}"))
        .next_de(format!("Eintragen: {liste}")));
    }
    // § 34a UStDV: a Kleinunternehmer's Rechnung needs no time of the service; the books take the
    // Rechnungsdatum, the Rechnung prints none (kb rechnungsanforderungen-vorsteuer.md).
    let zum_buchen = if ku && r.leistungstag().is_none() {
        ctx.warn(
            "supply_date_missing_or_future",
            "Without a date of the service the books take the Rechnungsdatum as the day of the service; enter the date of the service if it lies in another month.",
            "Ohne Leistungsdatum nimmt die Buchführung das Rechnungsdatum als Tag der Leistung; trage das Leistungsdatum ein, wenn die Leistung in einem anderen Monat erbracht wurde.",
        );
        Roh {
            leistungsdatum: Some(datum),
            ..r.clone()
        }
    } else {
        r.clone()
    };
    let original = match r.storno_von.or(r.korrektur_von) {
        Some(o) => {
            let o = roh(ctx, o).await?;
            ohne_zahlungen(ctx, &o).await?;
            Some(o)
        }
        None => None,
    };
    // Anzahlungsrechnung and Schlussrechnung (crate::anzahlung).
    let angaben = match r.art.as_str() {
        "anzahlung" => {
            crate::anzahlung::pruefen(ctx, &r.positionen, datum).await?;
            if let Some(d) = r.received_on.filter(|d| *d > datum) {
                return Err(validation(
                    format!("the payment is received on {d}, after the invoice date"),
                    format!(
                        "Die Zahlung ist am {} eingegangen, nach dem Rechnungsdatum.",
                        datum_text(d)
                    ),
                )
                .next("Leave the day of receipt out; the payment is recorded when it arrives.")
                .next_de("Lass den Tag der Vereinnahmung weg; die Zahlung wird erfasst, wenn sie eingeht."));
            }
            Default::default()
        }
        "schluss" => {
            crate::anzahlung::schluss_pruefen(ctx, &r, tag, datum).await?;
            crate::anzahlung::angaben(ctx, &r, datum).await?
        }
        _ => Default::default(),
    };
    let deductions = angaben.deductions.clone();
    // A Rechnung to a Kunde with Anzahlungen received and not settled: whether one belongs to
    // this supply decides whether it is deducted (§ 14 Abs. 5 Satz 2 UStG, otherwise its tax is
    // owed again, § 14c Abs. 1 UStG): asked, not assumed (ADR 0039).
    if r.art == "rechnung" && !p.unrelated_anzahlungen {
        let l = crate::anzahlung::erhaltene_des_kunden(ctx, r.kunde_id, r.id)
            .await?
            .join(", ");
        if !l.is_empty() {
            return Err(Error::new(
                Code::Conflict,
                format!("Anzahlungen were received from this Kunde on {l}: does one of them belong to this supply?"),
            )
            .de(format!("Auf {l} sind Anzahlungen dieses Kunden eingegangen: Gehört eine davon zu dieser Leistung?"))
            .next("If yes, make this Entwurf a Schlussrechnung naming them (invoice.update_draft with art schluss and anzahlungen); if no, issue it with unrelated_anzahlungen true.")
            .next_de("Wenn ja, mach den Entwurf zur Schlussrechnung, die sie nennt; wenn nein, stelle ihn mit der Antwort „gehört nicht dazu“ aus."));
        }
    }
    let (nummer, zaehler) = naechste_nummer(ctx, r.betrieb_id, datum.year()).await?;
    // The number identifies the Rechnung of the Unternehmer, over all its Betriebe and sources
    // (§ 14 Abs. 4 Satz 1 Nr. 4 UStG; Abschnitt 14.5 Abs. 11 Satz 4 UStAE).
    let vergeben: bool = sqlx::query_scalar("select exists(select 1 from rechnung where nummer = $1 and id <> $2)")
        .bind(&nummer)
        .bind(r.id)
        .fetch_one(ctx.db())
        .await?;
    if vergeben {
        return Err(Error::new(
            Code::Conflict,
            format!("the number {nummer} is given already (another Nummernkreis or an uploaded Rechnung)"),
        )
        .de(format!(
            "Die Nummer {nummer} ist schon vergeben (in einem anderen Nummernkreis oder bei einer hochgeladenen Rechnung)."
        ))
        .next("Give this Betrieb a pattern of its own in the Rechnungsangaben (for example a prefix).")
        .next_de("Diesem Betrieb in den Rechnungsangaben ein eigenes Muster geben (etwa ein Präfix)"));
    }
    let ziel = zahlungsziel(ctx, &kunde, r.zahlungsziel_tage, r.betrieb_id).await?;
    let faellig = datum + Duration::days(ziel.into());
    let format = format_von(ctx, &r, &kunde, tag).await?;
    // The deducted Anzahlungen in BT-22 of an e-invoice are accepted up to the end of the rule set
    // e_rechnung endrechnung (BMF vom 15.10.2026, Rn. 3: until 30.06.2030).
    if format != EFormat::Pdf
        && !deductions.is_empty()
        && regeln::version(ctx, "e_rechnung", "endrechnung", datum).await.is_err()
    {
        return Err(validation(
            "a Schlussrechnung with deducted Anzahlungen cannot be issued as an e-invoice with this invoice date",
            "Eine Schlussrechnung mit abgezogenen Anzahlungen kann mit diesem Rechnungsdatum nicht als E-Rechnung ausgestellt werden.",
        )
        .next("Issue a Restrechnung over the amount still open instead (BMF-Schreiben vom 15.10.2024, Rn. 48).")
        .next_de("Stattdessen eine Restrechnung über den offenen Betrag ausstellen (BMF-Schreiben vom 15.10.2024, Rn. 48)"));
    }
    let brutto = summen(&r.positionen).brutto;
    let u = uebergang(ctx, tag).await?;
    if kunde.kundenart == Some(Kundenart::Unbekannt)
        && !r.positionen.iter().all(|p| {
            partner::unknown_allowed(
                kunde.sitz,
                brutto,
                u.kleinbetrag,
                &p.kategorie,
                p.service_kind == Some(ServiceKind::Property),
            )
        })
    {
        return Err(validation(
            format!("this invoice depends on whether {} is a business: above the small-amount limit, and for a supply whose tax a business owes or that is taxable only by a waiver, the kind of the Kunde is needed", kunde.name),
            format!("Für diese Rechnung kommt es darauf an, ob {} Unternehmer ist: Über der Kleinbetragsgrenze und bei einer Leistung, deren Steuer ein Unternehmer schuldet oder die nur durch Verzicht steuerpflichtig ist, braucht es die Kundenart.", kunde.name),
        )
        .next("Ask the Kunde and set kundenart to unternehmer or verbraucher (business_partner.update).")
        .next_de("Frag den Kunden und setze die Kundenart auf Unternehmer oder Verbraucher."));
    }
    if format == EFormat::Pdf && e_pflicht(&u, &kunde, &r.positionen, tag, brutto, ku) {
        let lage = e_rechnung_lage(&u, tag, datum, true);
        if matches!(lage, ERechnungLage::Umsatzgrenze | ERechnungLage::Pflicht) {
            let vorjahr = crate::kleinunternehmer::gesamtumsatz_erfasst(ctx, tag.year()).await?;
            pdf_pruefen(&u, &lage, vorjahr, kunde.e_rechnung == Some(EFormat::Pdf))?;
        } else {
            hinweise.extend(e_rechnung_warnen(ctx, &u, tag, datum, true));
        }
    }
    for p in r.positionen.iter().filter(|p| beschreibung_vage(&p.bezeichnung)) {
        ctx.warn(
            "supply_description_unclear",
            &format!("Position {}: the description does not say the kind and scope of the service, or refer clearly to another document that does (§ 14 Abs. 4 Satz 1 Nr. 5 UStG).", p.pos),
            &format!("Position {}: Die Bezeichnung nennt weder Art und Umfang der Leistung noch verweist sie eindeutig auf ein anderes Dokument, das sie nennt (§ 14 Abs. 4 Satz 1 Nr. 5 UStG).", p.pos),
        );
    }
    // kb e-rechnung-erzeugen 3.2: without the seller's USt-IdNr. an export is category E, said so.
    if format != EFormat::Pdf
        && a.ust_idnr.as_deref().is_none_or(|u| u.trim().is_empty())
        && r.positionen.iter().any(|p| p.kategorie == "erloes_ausfuhr")
    {
        ctx.warn(
            "export_of_goods_without_ust_idnr",
            "Without the company's USt-IdNr. the export stands in the e-invoice as a tax-free supply (category E) instead of an export (category G); with the USt-IdNr. in the company data it is category G.",
            "Ohne USt-IdNr. des Unternehmens steht die Ausfuhr in der E-Rechnung als steuerfreie Leistung (Kategorie E) statt als Ausfuhr (Kategorie G); mit der USt-IdNr. in den Unternehmensdaten wird es Kategorie G.",
        );
    }
    // kb umsatzsteuer/ust-idnr-pruefung.md: warn for an igL and a § 3a Abs. 2 service, never block;
    // kb rechnungsanforderungen-vorsteuer.md: such a Rechnung is due by the 15th of the next month.
    if r.positionen
        .iter()
        .any(|p| matches!(p.kategorie.as_str(), "erloes_eu_unternehmer" | "erloes_igl"))
    {
        partner::warnen_ustid_am(ctx, &kunde, tag);
        if let Some((en, de)) = frist_14a_warnung(tag, datum) {
            ctx.warn("rechnung_nach_frist_14a", &en, &de);
        }
    } else if let Some(l) = r.leistungstag()
        && pflicht_14_abs_2(Kundenart::rechnungspflicht(kunde.kundenart), &r.positionen)
        && let Some((en, de)) = frist_14_abs_2_warnung(l, datum)
    {
        // kb rechnungsanforderungen-vorsteuer.md, "Ergebnis": a notice, never a refusal; only from
        // the day of the service the Rechnung names, never assumed.
        ctx.warn("invoice_after_six_month_limit", &en, &de);
    }
    let wirkung = match (r.art.as_str(), r.grund.as_deref()) {
        ("rechnung" | "anzahlung" | "schluss", _) => None,
        (art, g) => Some(storno_wirkung(&grund_aus(g)?, art != "storno", r.wirksam_am)?),
    };
    // kb storno-und-14c.md (Fall d, e): the new document keeps Empfänger, Entgelt and tax; if
    // they change, it is another case.
    if let Some(o) = &original
        && (r.art == "berichtigung" || (r.art == "korrektur" && r.grund.as_deref() == Some("neu_ausstellen")))
    {
        gleich_wie(o, &r)?;
    }
    // § 286 Abs. 3 Satz 1 BGB: towards a consumer the 30-day rule needs this note (Mandant setting).
    if matches!(r.art.as_str(), "rechnung" | "schluss")
        && kunde.kundenart == Some(Kundenart::Verbraucher)
        && crate::mahnung::einstellungen(ctx).await?.hinweis_30_tage
    {
        hinweise.push(RechnungHinweis {
            code: "verzug_30_tage".into(),
            text: "Zahlen Sie nicht innerhalb von 30 Tagen nach Fälligkeit und Zugang dieser Rechnung, kommen Sie ohne Mahnung in Verzug (§ 286 Abs. 3 BGB).".into(),
            norm: "§ 286 Abs. 3 Satz 1 BGB".into(),
        });
    }
    let gedruckt: Vec<RechnungHinweis> = hinweise
        .iter()
        .filter(|h| h.code != "e_rechnung_zustimmung")
        .cloned()
        .collect();
    let logo = logo(ctx, r.betrieb_id).await?;
    let bezug = original.as_ref().and_then(|o| o.nummer.clone().zip(o.rechnungsdatum));
    let (leistungsdatum, leistungszeitraum, notizen) = anzeige(
        &r.art,
        r.leistungsdatum,
        r.leistungszeitraum,
        r.received_on,
        datum,
        &angaben,
    );
    let darstellung = Darstellung {
        art: &r.art,
        nummer: &nummer,
        rechnungsdatum: datum,
        faellig_am: faellig,
        leistungsdatum,
        leistungszeitraum,
        notizen: &notizen,
        deductions: &deductions,
        bezug: bezug.clone(),
        absender: &a,
        kunde: &kunde,
        positionen: &r.positionen,
        hinweise: &gedruckt,
        text: r.text.as_deref(),
        logo: logo.clone(),
        anhang: None,
    };
    let (bytes, xml) = match format {
        EFormat::Pdf => (rendern(&darstellung), None),
        EFormat::Zugferd => {
            let beleg = beleg_aus(&r, &kunde, &a, &nummer, datum, faellig, bezug, &angaben);
            let f = formate(ctx, datum).await?;
            zugferd(&beleg, &f, &gedruckt, r.text.as_deref(), logo).map(|(pdf, _)| (pdf, None))?
        }
        EFormat::Xrechnung => {
            let beleg = beleg_aus(&r, &kunde, &a, &nummer, datum, faellig, bezug, &angaben);
            let f = formate(ctx, datum).await?;
            let x = crate::erechnung::schreiben(&beleg, &f, crate::erechnung::Syntax::XrechnungUbl)?;
            (rendern(&darstellung), Some(x.into_bytes()))
        }
    };
    let hash = ablegen(ctx, bytes).await?;
    let xml_hash = match xml {
        Some(x) => Some(ablegen_als(ctx, x, "application/xml").await?),
        None => None,
    };
    let mut seiten = vec![hash.clone()];
    seiten.extend(xml_hash.clone());
    let am = match wirkung {
        Some(StornoWirkung::AmTag(t)) => Some(t),
        _ => None,
    };
    let mut beleg_id = None;
    // An Anzahlungsrechnung and its Storno post nothing; the document is a Beleg of its own.
    let ohne_buchung = r.art == "anzahlung" || original.as_ref().is_some_and(|o| o.art == "anzahlung");
    let buchung_id = match (r.art.as_str(), &original) {
        _ if ohne_buchung => {
            beleg_id = Some(crate::journal::neuer_beleg(ctx, &seiten, None, None, None, &[], None).await?);
            None
        }
        ("schluss", None) => {
            let beleg = crate::journal::neuer_beleg(ctx, &seiten, None, None, None, &[], None).await?;
            let neu = buchen_mit_beleg(ctx, &zum_buchen, &kunde, &nummer, datum, beleg, None, None).await?;
            crate::anzahlung::verrechnen(ctx, &r, neu, beleg, datum, tag, &nummer).await?;
            Some(neu)
        }
        ("storno", Some(o)) => {
            // A Schlussrechnung's Verrechnung of the Anzahlungen goes with it.
            if o.art == "schluss" {
                for v in crate::anzahlung::verrechnungen(ctx, o.buchung_id.unwrap_or_default()).await? {
                    original_stornieren(ctx, v, am).await?;
                }
            }
            let s = original_stornieren(
                ctx,
                o.buchung_id.ok_or_else(|| internal("original without Buchung"))?,
                am,
            )
            .await?;
            let beleg = crate::journal::neuer_beleg(ctx, &seiten, None, None, None, &[], None).await?;
            sqlx::query(
                "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am) values ($1, $2, $3, $4)",
            )
            .bind(ctx.target.id())
            .bind(s.storno_id)
            .bind(beleg)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
            if r.grund.as_deref() == Some("unberechtigter_steuerausweis") {
                let alt = o.buchung_id.ok_or_else(|| internal("original without Buchung"))?;
                let steuer = summe(&keyed(ctx, alt).await?, "steuer");
                let aufwand = aufwandskonto_14c(ctx)
                    .await?
                    .ok_or_else(|| internal("no expense Konto for § 14c"))?;
                ausweis_14c_buchen(ctx, o, steuer, &aufwand, beleg, datum, &nummer).await?;
            }
            Some(s.storno_id)
        }
        ("korrektur", Some(o)) => {
            let alt = o.buchung_id.ok_or_else(|| internal("original without Buchung"))?;
            original_stornieren(ctx, alt, am).await?;
            let neu = buchen(ctx, &zum_buchen, &kunde, &nummer, datum, &seiten, Some(alt), am).await?;
            if r.grund.as_deref() == Some("steuer_zu_hoch") {
                steuer_zu_hoch_buchen(ctx, o, &r, alt, neu, datum, &nummer).await?;
            }
            Some(neu)
        }
        // § 31 Abs. 5 UStDV: a document that corrects the details only; no Buchung.
        ("berichtigung", Some(_)) => None,
        _ => Some(buchen(ctx, &zum_buchen, &kunde, &nummer, datum, &seiten, None, None).await?),
    };
    sqlx::query(
        "update rechnung set nummer = $2, zaehler = $3, rechnungsdatum = $4, faellig_am = $5, kunde = $6, absender = $7,
           hinweise = $8, buchung_id = $9, datei = $10, ausgestellt_am = $11, ausgestellt_von = $12, format = $13, xml = $14,
           beleg_id = $15
         where id = $1",
    )
    .bind(r.id)
    .bind(&nummer)
    .bind(zaehler)
    .bind(datum)
    .bind(faellig)
    .bind(json(&kunde)?)
    .bind(json(&a)?)
    .bind(json(&hinweise)?)
    .bind(buchung_id)
    .bind(&hash)
    .bind(ctx.now)
    .bind(actor_json(ctx)?)
    .bind(partner::text_von(&format))
    .bind(&xml_hash)
    .bind(beleg_id)
    .execute(ctx.db())
    .await?;
    lesen(ctx, r.id).await
}

/// The keyed base and tax lines of a Buchung: (konto, seite, betrag, key, key version, rolle, meldedatum).
type Keyed = (
    String,
    String,
    Betrag,
    String,
    Option<NaiveDate>,
    String,
    Option<NaiveDate>,
);

async fn keyed(ctx: &mut Ctx, buchung: Uuid) -> Result<Vec<Keyed>, Error> {
    Ok(sqlx::query_as(
        "select konto, seite, betrag, steuerschluessel, steuerschluessel_ab, rolle, meldedatum from buchungszeile
         where buchung_id = $1 and steuerschluessel is not null and rolle in ('basis', 'steuer') order by pos",
    )
    .bind(buchung)
    .fetch_all(ctx.db())
    .await?)
}

/// Haben minus Soll of the lines with `rolle`.
fn summe(z: &[Keyed], rolle: &str) -> Betrag {
    z.iter()
        .filter(|x| x.5 == rolle)
        .map(|x| if x.1 == "haben" { x.2 } else { -x.2 })
        .sum()
}

/// An amount that counts on `von` and is taken back on `nach`: two lines on the same Konto, the
/// Journal unchanged, the Meldung moved (kb storno-und-14c.md, "Minderung der Kennzahl 69").
fn hin_und_zurueck(
    konto: &str,
    betrag: Betrag,
    key: &str,
    ab: Option<NaiveDate>,
    rolle: crate::journal::Rolle,
    von: Option<NaiveDate>,
    nach: NaiveDate,
) -> [crate::journal::Line; 2] {
    use crate::journal::{Line, Seite};
    let (hin, zurueck) = if betrag > Betrag::ZERO {
        (Seite::Haben, Seite::Soll)
    } else {
        (Seite::Soll, Seite::Haben)
    };
    let z = |seite, meldedatum| Line {
        konto: konto.into(),
        seite,
        betrag: betrag.abs(),
        steuerschluessel: Some(key.into()),
        steuerschluessel_ab: ab,
        rolle: Some(rolle),
        meldedatum,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    };
    [z(hin, von), z(zurueck, Some(nach))]
}

async fn neu_buchen(
    ctx: &mut Ctx,
    plan: &crate::journal::Plan,
    o: &Roh,
    datum: NaiveDate,
    text: String,
    zeilen: Vec<crate::journal::Line>,
    beleg: Uuid,
) -> Result<(), Error> {
    crate::journal::buchen(
        ctx,
        plan,
        crate::journal::Neu {
            betrieb: o.betrieb_id,
            datum,
            text,
            zeilen,
            belege: vec![beleg],
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    Ok(())
}

/// The Konto of § 14c UStG (kb accounting/konten-je-funktion-skr03-skr04.md: SKR04 3851).
fn konto_14c(plan: &crate::journal::Plan) -> Result<String, Error> {
    plan.regel("UST_14C")?
        .konto_steuer
        .clone()
        .ok_or_else(|| internal("UST_14C without Konto"))
}

/// Fall c at the Storno: the whole tax shown is owed from the issue of the Rechnung `o` (§ 14c Abs. 2
/// Satz 1, § 13 Abs. 1 Nr. 3 UStG). No turnover stands behind it, so it is an expense on the Konto
/// the person chose, never a revenue Konto (kb storno-und-14c.md, "Buchung der Steuer nach § 14c UStG").
async fn ausweis_14c_buchen(
    ctx: &mut Ctx,
    o: &Roh,
    betrag: Betrag,
    aufwand: &str,
    beleg: Uuid,
    datum: NaiveDate,
    nummer: &str,
) -> Result<(), Error> {
    if betrag <= Betrag::ZERO {
        return Ok(());
    }
    let plan = crate::journal::plan(ctx, o.betrieb_id, datum, true).await?;
    let [haben, _] = hin_und_zurueck(
        &konto_14c(&plan)?,
        betrag,
        "UST_14C",
        Some(plan.schluessel_ab),
        crate::journal::Rolle::Steuer,
        o.rechnungsdatum,
        datum,
    );
    let soll = crate::journal::Line {
        konto: aufwand.into(),
        seite: crate::journal::Seite::Soll,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    };
    let text = format!(
        "§ 14c Abs. 2 UStG: ausgewiesene Steuer aus {}, Beleg {nummer}",
        o.nummer.clone().unwrap_or_default()
    );
    neu_buchen(ctx, &plan, o, datum, text, vec![haben, soll], beleg).await
}

/// Fall b1: the original `o` showed more tax than owed; the Korrekturrechnung `r` (Buchung `neu`)
/// states the tax owed. In the period of the original the base is its gross less the tax owed and
/// the excess counts in Kennzahl 69 (§ 10 Abs. 1 Satz 2, § 14c Abs. 1 Satz 1, § 13 Abs. 1 Nr. 3
/// UStG); in the period the reduction is due (minderung_14c_tag) the excess and, for a lowered
/// amount, the change of the base and its tax are taken back. Towards a final consumer no excess
/// is owed (Abschnitt 14c.1 Abs. 1a UStAE). kb storno-und-14c.md, "Minderung der Kennzahl 69" and
/// "Buchung der Steuer nach § 14c UStG" (Beispiel 1).
async fn steuer_zu_hoch_buchen(
    ctx: &mut Ctx,
    o: &Roh,
    r: &Roh,
    alt: Uuid,
    neu: Uuid,
    datum: NaiveDate,
    nummer: &str,
) -> Result<(), Error> {
    let vorher = keyed(ctx, alt).await?;
    let jetzt = keyed(ctx, neu).await?;
    let gezeigt = summe(&vorher, "steuer");
    let brutto_alt = summe(&vorher, "basis") + gezeigt;
    let (basis_neu, steuer_neu) = (summe(&jetzt, "basis"), summe(&jetzt, "steuer"));
    let keys: BTreeSet<&str> = jetzt.iter().filter(|x| x.5 == "basis").map(|x| x.3.as_str()).collect();
    let [key] = keys.into_iter().collect::<Vec<_>>()[..] else {
        return Err(validation(
            "a Korrekturrechnung for a tax shown too high carries one rate; correct each rate with its own Rechnung",
            "Eine Korrekturrechnung wegen zu hoch ausgewiesener Steuer hat einen Steuersatz; korrigiere jeden Satz mit einer eigenen Rechnung.",
        ));
    };
    if basis_neu + steuer_neu > brutto_alt {
        return Err(validation(
            "the Korrekturrechnung asks for more than the original; a higher amount is a change of the Entgelt (entgelt_geaendert), a tax shown too low is steuer_zu_niedrig",
            "Die Korrekturrechnung verlangt mehr als das Original; ein höherer Betrag ist eine Änderung des Entgelts (entgelt_geaendert), eine zu niedrige Steuer steuer_zu_niedrig.",
        ));
    }
    let plan = crate::journal::plan(ctx, o.betrieb_id, datum, true).await?;
    let regel = plan.regel(key)?.clone();
    // The tax owed on the original: taken out of its gross at the rate owed (§ 10 Abs. 1 Satz 2 UStG).
    let steuer_alt = regel
        .satz
        .map_or(Betrag::ZERO, |s| regeln::steuer_aus_brutto(brutto_alt, s));
    let mehr = gezeigt - steuer_alt;
    if mehr <= Betrag::ZERO {
        return Err(validation(
            "the original does not show more tax than owed at the rate of the Korrekturrechnung; for a tax shown too low use steuer_zu_niedrig",
            "Das Original weist nicht mehr Steuer aus, als zum Satz der Korrekturrechnung geschuldet ist; für einen zu niedrigen Steuerausweis gilt steuer_zu_niedrig.",
        ));
    }
    let zugang = r.wirksam_am.ok_or_else(|| internal("steuer_zu_hoch without datum"))?;
    if zugang < datum {
        return Err(validation(
            "the corrected Rechnung cannot reach the recipient before it is issued (datum)",
            "Die berichtigte Rechnung kann den Empfänger nicht vor ihrer Ausstellung erreichen (datum).",
        ));
    }
    let (d_basis, d_steuer) = (brutto_alt - steuer_alt - basis_neu, steuer_alt - steuer_neu);
    let gesenkt = basis_neu + steuer_neu != brutto_alt;
    // A lowered amount moves the base: under Ist it counts at payment, and for a rate without tax
    // (Kleinunternehmer, exempt) the base of the unchanged invoice is open in the kb.
    if gesenkt && (regel.satz.is_none() || regeln::status(ctx, datum).await?.ist) {
        return Err(Error::new(
            Code::Conflict,
            "a Korrekturrechnung that lowers the amount for this turnover is not booked by Decuma (Istversteuerung or a turnover without tax)",
        )
        .de("Eine Korrekturrechnung, die den Betrag dieses Umsatzes senkt, bucht Decuma nicht (Istversteuerung oder ein Umsatz ohne Steuer).")
        .next("That depends on your case. Decuma does not decide it. Keep the amount of the Rechnung and correct only the tax, or book the correction by hand (buchung.post).")
        .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Behalte den Rechnungsbetrag bei und berichtige nur die Steuer, oder buche die Berichtigung von Hand."));
    }
    // Korrekturen are refused while payments are linked (ohne_zahlungen): nothing was collected, so
    // nothing is to be repaid and the reduction counts on the day of receipt.
    let tag = minderung_14c_tag(Some(zugang), Rueckzahlung::Keine)?;
    let mut zeilen = vec![];
    use crate::journal::Rolle;
    for (rolle, betrag, r_name) in [(Rolle::Basis, d_basis, "basis"), (Rolle::Steuer, d_steuer, "steuer")] {
        if let Some(l) = jetzt.iter().find(|x| x.5 == r_name).filter(|_| !betrag.is_zero()) {
            zeilen.extend(hin_und_zurueck(&l.0, betrag, key, l.4, rolle, l.6, tag));
        }
    }
    if r.empfaenger_unternehmer != Some(false) {
        zeilen.extend(hin_und_zurueck(
            &konto_14c(&plan)?,
            mehr,
            "UST_14C",
            Some(plan.schluessel_ab),
            Rolle::Steuer,
            o.rechnungsdatum,
            tag,
        ));
    }
    if zeilen.is_empty() {
        return Ok(());
    }
    let beleg: Uuid = sqlx::query_scalar("select beleg_id from buchung_beleg where buchung_id = $1 limit 1")
        .bind(neu)
        .fetch_one(ctx.db())
        .await?;
    let text = format!(
        "§ 14c Abs. 1 UStG: {} berichtigt durch {nummer}, Zugang am {zugang}",
        o.nummer.clone().unwrap_or_default()
    );
    neu_buchen(ctx, &plan, o, datum, text, zeilen, beleg).await
}

/// The expense Konto for tax shown without right, asked once and kept (stammdaten_verlauf).
async fn aufwandskonto_14c(ctx: &mut Ctx) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar(
        "select wert #>> '{}' from stammdaten_stand where feld = 'aufwandskonto_14c' order by gueltig_ab desc, erfasst_am desc limit 1",
    )
    .fetch_optional(ctx.db())
    .await?)
}

/// Tax shown without right is an expense, never a revenue (kb storno-und-14c.md, "Buchung der Steuer
/// nach § 14c UStG"); which expense Konto is the person's choice, asked once and kept.
async fn aufwandskonto_festlegen(ctx: &mut Ctx, gewaehlt: Option<&str>) -> Result<(), Error> {
    let gespeichert = aufwandskonto_14c(ctx).await?;
    let Some(k) = gewaehlt else {
        return match gespeichert {
            Some(_) => Ok(()),
            None => Err(validation(
                "tax shown without right is an expense until the Finanzamt agrees to its correction: which expense Konto carries it (aufwandskonto, for example 7650 or 6300)",
                "Unberechtigt ausgewiesene Steuer ist Aufwand, bis das Finanzamt der Berichtigung zustimmt: Auf welchem Aufwandskonto soll sie stehen (aufwandskonto, zum Beispiel 7650 oder 6300)?",
            )
            .next("Give aufwandskonto; it is kept for later cases.")
            .next_de("aufwandskonto angeben; es gilt dann auch für spätere Fälle")),
        };
    };
    if gespeichert.as_deref() == Some(k) {
        return Ok(());
    }
    let b = crate::betrieb(ctx, None).await?;
    let heute = ctx.heute();
    let plan = crate::journal::plan(ctx, b, heute, true).await?;
    if !plan
        .konten
        .get(k)
        .is_some_and(|x| x.art == "aufwand" && x.steuerschluessel.is_none())
    {
        return Err(validation(
            format!("{k} is no expense Konto without a tax function"),
            format!("{k} ist kein Aufwandskonto ohne Steuerfunktion."),
        ));
    }
    sqlx::query(
        "insert into stammdaten_verlauf (mandant_id, feld, gueltig_ab, wert, erfasst_am) select $1, 'aufwandskonto_14c', $2, $3, $4
         where not exists (select 1 from stammdaten_stand where feld = 'aufwandskonto_14c' and gueltig_ab = $2)",
    )
    .bind(ctx.target.id())
    .bind(ctx.heute())
    .bind(serde_json::Value::from(k))
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    if aufwandskonto_14c(ctx).await?.as_deref() != Some(k) {
        return Err(validation(
            "the expense Konto was chosen today already; a change takes effect from tomorrow",
            "Das Aufwandskonto wurde heute schon gewählt; eine Änderung gilt ab morgen.",
        ));
    }
    Ok(())
}

async fn berichtigung_vormerken(
    ctx: &mut Ctx,
    rechnung: Uuid,
    tag: NaiveDate,
    betrag: Betrag,
    mitgeteilt_am: NaiveDate,
) -> Result<(), Error> {
    sqlx::query(
        "insert into steuerausweis_berichtigung (mandant_id, id, rechnung_id, absatz, tag, betrag, mitgeteilt_am, actor, erfasst_am)
         values ($1, $2, $3, 2, $4, $5, $6, $7, $8)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(rechnung)
    .bind(tag)
    .bind(betrag)
    .bind(mitgeteilt_am)
    .bind(actor_json(ctx)?)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// Fall b1: whether a collected excess must be repaid before the reduction counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rueckzahlung {
    /// Nothing collected, or the amount of the Rechnung is unchanged (Abschnitt 14c.1 Abs. 5 Satz 4
    /// and Beispiel UStAE).
    Keine,
    /// The difference was repaid on this day.
    Am(NaiveDate),
    /// To be repaid, the day is not known yet.
    Offen,
}

/// Fall b1: the day whose Voranmeldungszeitraum carries the reduction of the excess (§ 14c Abs. 1
/// Satz 2 with § 17 Abs. 1 Satz 8 UStG, Abschnitt 14c.1 Abs. 5 Satz 3 and 4, 17.1 Abs. 10 Satz 2
/// UStAE; kb storno-und-14c.md, "Minderung der Kennzahl 69", Regel Nr. 1): the later of the receipt
/// of the corrected Rechnung and the repayment; never retroactive. Without either answer nothing is
/// reduced: a Rückfrage.
pub fn minderung_14c_tag(zugang: Option<NaiveDate>, rueckzahlung: Rueckzahlung) -> Result<NaiveDate, Error> {
    let frage = |en: &str, de: &str| Error::new(Code::Conflict, en.to_string()).de(de.to_string());
    let zugang = zugang.ok_or_else(|| {
        frage(
            "the excess shown is reduced only once the corrected Rechnung has reached the recipient: on which day did it",
            "Der zu viel ausgewiesene Betrag wird erst gemindert, wenn die berichtigte Rechnung beim Empfänger ist: an welchem Tag war das?",
        )
        .next("Give datum, the day the corrected Rechnung reached the recipient.")
        .next_de("Tag des Zugangs der berichtigten Rechnung angeben")
    })?;
    match rueckzahlung {
        Rueckzahlung::Keine => Ok(zugang),
        Rueckzahlung::Am(d) => Ok(d.max(zugang)),
        Rueckzahlung::Offen => Err(frage(
            "the excess was collected: it is reduced only in the period the difference is repaid; on which day was it repaid",
            "Der zu viel ausgewiesene Betrag wurde vereinnahmt: Er wird erst im Zeitraum der Rückzahlung des Unterschieds gemindert; an welchem Tag wurde zurückgezahlt?",
        )
        .next("Give the day of the repayment.")
        .next_de("Tag der Rückzahlung angeben")),
    }
}

/// Fall c: the reduction of Kennzahl 69 needs the Finanzamt's consent with its period and amount
/// (§ 14c Abs. 2 Satz 5 UStG, Abschnitt 14c.2 Abs. 5 Satz 4 UStAE); without it none is possible.
pub fn zustimmung_pruefen(zustimmung: Option<(NaiveDate, Betrag)>) -> Result<(NaiveDate, Betrag), Error> {
    zustimmung.filter(|(_, b)| *b > Betrag::ZERO).ok_or_else(|| {
        Error::new(
            Code::Conflict,
            "tax shown without right stays owed in full until the Finanzamt agrees to the correction (§ 14c Abs. 2 Satz 3 bis 5 UStG); without its consent with period and amount nothing is reduced",
        )
        .de("Unberechtigt ausgewiesene Steuer bleibt in voller Höhe geschuldet, bis das Finanzamt der Berichtigung zustimmt (§ 14c Abs. 2 Satz 3 bis 5 UStG); ohne seine Zustimmung mit Zeitraum und Betrag wird nichts gemindert.")
        .next("Apply to the Finanzamt in writing; record its consent with the period and amount it names.")
        .next_de("Schriftlich beim Finanzamt beantragen; seine Zustimmung mit dem genannten Zeitraum und Betrag erfassen")
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZustimmungPayload {
    /// The Rechnung reversed for tax shown without right (grund unberechtigter_steuerausweis).
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    /// The day of the Finanzamt's notice.
    pub mitgeteilt_am: NaiveDate,
    /// A day of the Besteuerungszeitraum the Finanzamt names for the correction.
    #[serde(rename = "period_day")]
    pub zeitraum_tag: NaiveDate,
    /// The amount the Finanzamt names.
    #[serde(rename = "amount")]
    pub betrag: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ZustimmungErfasst {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    #[serde(rename = "period_day")]
    pub zeitraum_tag: NaiveDate,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
}

/// Records the Finanzamt's consent to the correction of tax shown without right (kb
/// storno-und-14c.md, Fall c) and books the reduction in the period it names.
pub struct ZustimmungErfassen;

impl Command for ZustimmungErfassen {
    const NAME: &'static str = "invoice.record_consent_14c";
    const DESCRIPTION: &'static str = "Record the Finanzamt's consent to the correction of tax shown without right (§ 14c Abs. 2 UStG) for a Rechnung reversed with grund unberechtigter_steuerausweis: the day of the notice, a day of the period it names and the amount. Kennzahl 69 keeps the tax until then; the reduction counts with a minus in Kennzahl 69 of that period (a Berichtigung where it is filed).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZustimmungPayload;
    type Output = ZustimmungErfasst;
    async fn handle(p: ZustimmungPayload, ctx: &mut Ctx) -> Result<ZustimmungErfasst, Error> {
        let (tag, betrag) = zustimmung_pruefen(Some((p.zeitraum_tag, p.betrag)))?;
        let storno: Option<Uuid> = sqlx::query_scalar(
            "select buchung_id from rechnung where storno_von = $1 and grund = 'unberechtigter_steuerausweis' and ausgestellt_am is not null",
        )
        .bind(p.rechnung_id)
        .fetch_optional(ctx.db())
        .await?;
        if storno.is_none() {
            return Err(Error::new(
                Code::Conflict,
                "this Rechnung is not reversed for tax shown without right",
            )
            .de("Diese Rechnung ist nicht wegen unberechtigten Steuerausweises storniert.")
            .next("Reverse it first with invoice.storno, grund unberechtigter_steuerausweis.")
            .next_de("Erst mit dem Grund unberechtigter Steuerausweis stornieren"));
        }
        let o = roh(ctx, p.rechnung_id).await?;
        let alt = o.buchung_id.ok_or_else(|| internal("original without Buchung"))?;
        let gezeigt = summe(&keyed(ctx, alt).await?, "steuer");
        let frueher: Option<Betrag> = sqlx::query_scalar(
            "select sum(betrag) from steuerausweis_berichtigung where rechnung_id = $1 and absatz = 2",
        )
        .bind(p.rechnung_id)
        .fetch_one(ctx.db())
        .await?;
        let frueher = frueher.unwrap_or_default();
        if frueher + betrag > gezeigt {
            return Err(validation(
                format!(
                    "the Rechnung showed {gezeigt} tax, {frueher} of it corrected already; the consent cannot correct {betrag} more"
                ),
                format!(
                    "Die Rechnung wies {} Steuer aus, davon sind {} schon berichtigt; die Zustimmung kann nicht weitere {} berichtigen.",
                    crate::DE.eur(gezeigt),
                    crate::DE.eur(frueher),
                    crate::DE.eur(betrag)
                ),
            ));
        }
        let aufwand = aufwandskonto_14c(ctx)
            .await?
            .ok_or_else(|| internal("no expense Konto for § 14c"))?;
        let datum = ctx.heute();
        let plan = crate::journal::plan(ctx, o.betrieb_id, datum, true).await?;
        // The reduction counts in the period the Finanzamt names, also one filed already (then a
        // Berichtigung of that period); minus in Kennzahl 69 (kb storno-und-14c.md, "Minderung der
        // Kennzahl 69", Regel Nr. 2 to 4). ponytail: back to the expense Konto; to an income Konto
        // once the year of the Rechnung is closed, when the Jahresabschluss exists.
        let [_, soll] = hin_und_zurueck(
            &konto_14c(&plan)?,
            betrag,
            "UST_14C",
            Some(plan.schluessel_ab),
            crate::journal::Rolle::Steuer,
            None,
            tag,
        );
        let haben = crate::journal::Line {
            konto: aufwand,
            seite: crate::journal::Seite::Haben,
            betrag,
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        };
        let beleg: Uuid = sqlx::query_scalar("select beleg_id from buchung_beleg where buchung_id = $1 limit 1")
            .bind(storno)
            .fetch_one(ctx.db())
            .await?;
        let text = format!(
            "§ 14c Abs. 2 UStG: Zustimmung des Finanzamts vom {} zu {}",
            crate::DE.tag(p.mitgeteilt_am),
            o.nummer.clone().unwrap_or_default()
        );
        neu_buchen(ctx, &plan, &o, datum, text, vec![soll, haben], beleg).await?;
        berichtigung_vormerken(ctx, p.rechnung_id, tag, betrag, p.mitgeteilt_am).await?;
        Ok(ZustimmungErfasst {
            rechnung_id: p.rechnung_id,
            zeitraum_tag: tag,
            betrag,
        })
    }
}

pub struct Ausstellen;

impl Command for Ausstellen {
    const NAME: &'static str = "invoice.issue";
    const DESCRIPTION: &'static str = "Issue a Rechnung (the point of no return): the next number of its Nummernkreis, the check of the mandatory content, the PDF stored as the Beleg, the Buchung against Forderungen and the Offener Posten, in one transaction. Sending is a second step (invoice.send).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = AusstellenPayload;
    type Output = Rechnung;
    async fn handle(p: AusstellenPayload, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        ausstellen(ctx, p).await
    }
}

// Internal: kb storno-und-14c.md, "Wirkungszeitraum von Storno und Berichtigung einer
// Ausgangsrechnung" (Fälle a to e).
/// Why an issued Rechnung is reversed or corrected: the one question that decides when the
/// Storno or the Berichtigung takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RechnungGrund")]
#[serde(rename_all = "snake_case")]
pub enum Grund {
    /// a: price or service changed afterwards (§ 17 UStG); needs the day of the change.
    EntgeltGeaendert,
    /// b1: the tax shown was too high from the start (§ 14c Abs. 1 UStG).
    SteuerZuHoch,
    /// b2: the tax shown was too low from the start.
    SteuerZuNiedrig,
    /// c: the Rechnung should not have existed with tax (§ 14c Abs. 2 UStG).
    UnberechtigterSteuerausweis,
    /// d: only details are wrong or missing, the amounts are right (§ 31 Abs. 5 UStDV).
    AngabenFalsch,
    /// e: issued again unchanged.
    NeuAusstellen,
}

/// Where the reversal or correction counts.
#[derive(Debug, PartialEq, Eq)]
pub enum StornoWirkung {
    /// In the period of this day (Fall a).
    AmTag(NaiveDate),
    /// In the period of the original (Fall b2, e).
    Ursprung,
    /// No Buchung, no Voranmeldung changes (Fall d).
    KeineBuchung,
}

/// The decision table of the kb; what it leaves to the Finanzamt or to a check outside the product
/// is refused with the next step (b1, c), never booked by assumption.
pub fn storno_wirkung(g: &Grund, korrektur: bool, datum: Option<NaiveDate>) -> Result<StornoWirkung, Error> {
    let nur_korrektur = |was: &str| {
        validation(
            format!("{was}: this is corrected, not reversed"),
            format!("{was}: Das wird berichtigt, nicht storniert."),
        )
        .next("Use invoice.correct with the same reason.")
        .next_de("Rechnung korrigieren statt stornieren")
    };
    match (g, korrektur) {
        (Grund::EntgeltGeaendert, _) => datum.map(StornoWirkung::AmTag).ok_or_else(|| {
            validation(
                "a change of the price or the service counts in the period it happens in (§ 17 Abs. 1 Satz 8 UStG): give its day (datum)",
                "Eine Änderung von Preis oder Leistung wirkt im Zeitraum, in dem sie eintritt (§ 17 Abs. 1 Satz 8 UStG): gib ihr Datum an.",
            )
            .next("Give datum, the day of the change.")
            .next_de("Datum der Änderung angeben")
        }),
        // b1: corrected by a Korrekturrechnung with the tax owed; the excess shown is owed from the
        // issue of the original (Kz 69) and its reduction falls in the period the corrected
        // invoice reaches the recipient (§ 14c Abs. 1 Satz 2 UStG; kb Fall b1).
        (Grund::SteuerZuHoch, false) => Err(nur_korrektur("Tax too high")),
        (Grund::SteuerZuHoch, true) => Ok(StornoWirkung::Ursprung),
        // c: reversed; the turnover leaves its period, the whole tax shown stays owed in Kz 69
        // until the Finanzamt agrees (§ 14c Abs. 2 Satz 3 bis 5 UStG; kb Fall c).
        (Grund::UnberechtigterSteuerausweis, false) => Ok(StornoWirkung::Ursprung),
        (Grund::UnberechtigterSteuerausweis, true) => Err(validation(
            "tax shown without right: the Rechnung is reversed, not corrected",
            "Unberechtigter Steuerausweis: Die Rechnung wird storniert, nicht korrigiert.",
        )
        .next("Use invoice.storno with the same reason.")
        .next_de("Rechnung stornieren statt korrigieren")),
        (Grund::SteuerZuNiedrig, false) => Err(nur_korrektur("Tax too low")),
        (Grund::AngabenFalsch, false) => Err(nur_korrektur("Wrong details")),
        (Grund::SteuerZuNiedrig, true) | (Grund::NeuAusstellen, _) => Ok(StornoWirkung::Ursprung),
        (Grund::AngabenFalsch, true) => Ok(StornoWirkung::KeineBuchung),
    }
}

fn grund_aus(g: Option<&str>) -> Result<Grund, Error> {
    // Drafts from before the question: an unchanged reissue, as the Journal reversed them.
    partner::aus_text(g.unwrap_or("neu_ausstellen"))
}

/// Fall d and e: Empfänger, Entgelt and tax stay the same.
fn gleich_wie(o: &Roh, r: &Roh) -> Result<(), Error> {
    let (a, b) = (summen(&o.positionen), summen(&r.positionen));
    let steuer = |s: &Summen| s.steuer.iter().map(|x| (x.satz, x.netto, x.steuer)).collect::<Vec<_>>();
    if o.kunde_id != r.kunde_id || a.brutto != b.brutto || steuer(&a) != steuer(&b) {
        return Err(validation(
            "the new document changes the recipient, the Entgelt or the tax: that is another reason than the one given",
            "Das neue Dokument ändert Empfänger, Entgelt oder Steuer: Das ist ein anderer Grund als der angegebene.",
        )
        .next("Keep recipient and amounts, or start again with the reason that fits.")
        .next_de("Empfänger und Beträge beibehalten oder mit dem passenden Grund neu beginnen"));
    }
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StornoPayload {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    /// Warum wird die Rechnung storniert? Required.
    #[serde(rename = "reason")]
    pub grund: Grund,
    /// entgelt_geaendert: the day of the change (or of the repayment). steuer_zu_hoch: the day
    /// the corrected Rechnung reaches the recipient.
    #[serde(default)]
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
    /// steuer_zu_hoch: whether the recipient is an Unternehmer for its business; towards a final
    /// consumer no tax under § 14c Abs. 1 UStG arises (Abschnitt 14c.1 Abs. 1a UStAE). Required.
    #[serde(default)]
    pub empfaenger_unternehmer: Option<bool>,
    /// unberechtigter_steuerausweis: the expense Konto that carries the tax owed (for example 7650
    /// Sonstige Betriebssteuern or 6300 Sonstige betriebliche Aufwendungen). Asked once, then kept.
    #[serde(default)]
    pub aufwandskonto: Option<String>,
}

async fn ableiten_von(ctx: &mut Ctx, p: StornoPayload, art: &str) -> Result<Rechnung, Error> {
    let id = p.rechnung_id;
    let wirkung = storno_wirkung(&p.grund, art != "storno", p.datum)?;
    if p.grund == Grund::SteuerZuHoch && (p.empfaenger_unternehmer.is_none() || p.datum.is_none()) {
        return Err(validation(
            "a tax shown too high needs two answers: is the recipient an Unternehmer for its business (empfaenger_unternehmer), and on which day does the corrected Rechnung reach it (datum)",
            "Eine zu hoch ausgewiesene Steuer braucht zwei Antworten: Ist der Empfänger Unternehmer für sein Unternehmen (empfaenger_unternehmer), und an welchem Tag erhält er die berichtigte Rechnung (datum)?",
        )
        .next("Give empfaenger_unternehmer and datum.")
        .next_de("empfaenger_unternehmer und datum angeben"));
    }
    if p.grund == Grund::UnberechtigterSteuerausweis {
        aufwandskonto_festlegen(ctx, p.aufwandskonto.as_deref()).await?;
    }
    let art = if wirkung == StornoWirkung::KeineBuchung {
        "berichtigung"
    } else {
        art
    };
    let o = roh(ctx, id).await?;
    let nr = o.nummer.clone().ok_or_else(|| {
        Error::new(Code::Conflict, "an Entwurf is changed or deleted, not reversed")
            .de("Ein Entwurf wird geändert oder gelöscht, nicht storniert.")
    })?;
    if o.art == "storno" {
        return Err(Error::new(Code::Conflict, format!("{nr} is a Stornorechnung"))
            .de(format!("{nr} ist eine Stornorechnung.")));
    }
    let l = lage(ctx).await?;
    let s = l.stand(&o);
    let wartend = l
        .roh
        .iter()
        .find(|x| (x.storno_von == Some(id) || x.korrektur_von == Some(id)) && x.ausgestellt_am.is_none());
    if let Some(x) = s.settled_by {
        return Err(Error::new(
            Code::Conflict,
            format!("Anzahlungsrechnung {nr} is settled by the Schlussrechnung {x}"),
        )
        .de(format!(
            "Die Anzahlungsrechnung {nr} ist mit einer Schlussrechnung abgerechnet."
        ))
        .next("Reverse the Schlussrechnung first.")
        .next_de("Zuerst die Schlussrechnung stornieren"));
    }
    if let Some(x) = s.storniert_durch.or(s.korrigiert_durch).or(wartend.map(|x| x.id)) {
        return Err(Error::new(
            Code::Conflict,
            format!("Rechnung {nr} is reversed or corrected already ({x})"),
        )
        .de(format!("Die Rechnung {nr} ist schon storniert oder korrigiert ({x}).")));
    }
    if art != "storno" && matches!(o.art.as_str(), "anzahlung" | "schluss") {
        return Err(Error::new(
            Code::Conflict,
            format!("{nr} is a {}: it is reversed, not corrected", titel(&o.art)),
        )
        .de(format!(
            "{nr} ist eine {}: sie wird storniert, nicht korrigiert.",
            titel(&o.art)
        ))
        .next("Reverse it (invoice.storno) and issue it anew.")
        .next_de("Stornieren und neu ausstellen"));
    }
    if art != "berichtigung" {
        ohne_zahlungen(ctx, &o).await?;
    }
    let positionen = o
        .positionen
        .iter()
        .map(|p| PositionEingabe {
            produkt_id: None,
            bezeichnung: Some(p.bezeichnung.clone()),
            menge: if art == "storno" { -p.menge } else { p.menge },
            einheit: Some(p.einheit.clone()),
            preis_netto: Some(p.preis_netto),
            kategorie: Some(p.kategorie.clone()),
            steuersatz: Some(p.steuersatz),
            service_kind: p.service_kind,
            performed_in: p.performed_in,
        })
        .collect();
    let e = RechnungEingabe {
        rechnung_id: None,
        betrieb_id: Some(o.betrieb_id),
        kunde_id: o.kunde_id,
        positionen,
        leistungsdatum: o.leistungsdatum,
        leistungszeitraum: o.leistungszeitraum,
        zahlungsziel_tage: o.zahlungsziel_tage,
        text: if art == "storno" { None } else { o.text.clone() },
        angebot_id: None,
        teilleistungen: o.teilleistungen,
        zahlungstermin_vereinbart: o.zahlungstermin_vereinbart,
        art: None,
        anzahlungen: vec![],
        service_time_not_agreed: o.service_time_not_agreed,
        received_on: o.received_on,
    };
    let bezug = if art == "storno" {
        (Some(id), None, None)
    } else {
        (None, Some(id), None)
    };
    let neu = entwurf_schreiben(ctx, e, art, bezug).await?;
    sqlx::query("update rechnung set grund = $2, wirksam_am = $3, empfaenger_unternehmer = $4 where id = $1")
        .bind(neu)
        .bind(partner::text_von(&p.grund))
        .bind(p.datum)
        .bind(p.empfaenger_unternehmer)
        .execute(ctx.db())
        .await?;
    lesen(ctx, neu).await
}

/// The Buchung of the Rechnung a Storno- or Korrekturrechnung replaces, reversed. Unlike a Storno
/// of a Buchung alone, the document's Vorgang does not go back to the Eingang: the Rechnung and the
/// document replacing it are both booked, so it stays gebucht, by whom and since when it was (no
/// new booking of the case answers any of its questions).
async fn original_stornieren(
    ctx: &mut Ctx,
    buchung: Uuid,
    am: Option<NaiveDate>,
) -> Result<crate::journal::Storniert, Error> {
    let before: Option<(Option<Value>, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        "select v.gebucht_von, v.gebucht_am from vorgang v join buchung b on b.vorgang_id = v.id where b.id = $1",
    )
    .bind(buchung)
    .fetch_optional(ctx.db())
    .await?;
    let s = crate::journal::stornieren_am(ctx, buchung, am).await?;
    if let Some(v) = s.vorgang_id {
        crate::eingang::mark_booked(ctx, v).await?;
        if let Some((von, gebucht_am)) = before {
            sqlx::query("update vorgang set gebucht_von = coalesce($2, gebucht_von), gebucht_am = coalesce($3, gebucht_am) where id = $1")
                .bind(v)
                .bind(von)
                .bind(gebucht_am)
                .execute(ctx.db())
                .await?;
        }
    }
    Ok(s)
}

pub struct Stornieren;

impl Command for Stornieren {
    const NAME: &'static str = "invoice.storno";
    const DESCRIPTION: &'static str = "Create the Entwurf of a Stornorechnung that names an issued Rechnung (positions negated), with the reason (grund) that decides the period: entgelt_geaendert counts on its datum (§ 17 UStG), neu_ausstellen in the original's period; the reasons of § 14c UStG are refused with the next step. Issuing it reverses the original Buchung and closes the Offener Posten.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = StornoPayload;
    type Output = Rechnung;
    async fn handle(p: StornoPayload, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        ableiten_von(ctx, p, "storno").await
    }
}

pub struct Korrigieren;

impl Command for Korrigieren {
    const NAME: &'static str = "invoice.correct";
    const DESCRIPTION: &'static str = "Create the Entwurf of a Korrekturrechnung that names an issued Rechnung, with the reason (grund): entgelt_geaendert books the difference on its datum, steuer_zu_niedrig and neu_ausstellen in the original's period, angaben_falsch is a Berichtigung of the details without a Buchung (§ 31 Abs. 5 UStDV); the reasons of § 14c UStG are refused with the next step.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = StornoPayload;
    type Output = Rechnung;
    async fn handle(p: StornoPayload, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        ableiten_von(ctx, p, "korrektur").await
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RechnungEinliefern {
    /// The source system ("Shop"); default hochgeladen (an own Rechnung uploaded).
    #[serde(default)]
    pub quelle: Option<String>,
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "customer_id")]
    pub kunde_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: String,
    #[serde(rename = "invoice_date", alias = "rechnungsdatum")]
    pub rechnungsdatum: NaiveDate,
    #[serde(default)]
    #[serde(rename = "due_on")]
    pub faellig_am: Option<NaiveDate>,
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
    #[serde(default)]
    #[serde(rename = "supply_period", alias = "leistungszeitraum")]
    pub leistungszeitraum: Option<Leistungszeitraum>,
    #[serde(default)]
    #[serde(rename = "line_items", alias = "positionen")]
    pub positionen: Option<Vec<PositionEingabe>>,
    #[serde(default)]
    pub netto: Option<Betrag>,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    #[serde(default)]
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    /// The document's files (POST /v1/files); without them the PDF is rendered from the fields.
    #[serde(default)]
    #[serde(rename = "pages")]
    pub seiten: Option<Vec<String>>,
    #[serde(default)]
    pub text: Option<String>,
}

/// The numeric tail of an invoice number and what comes before it.
fn schwanz(n: &str) -> (&str, Option<u64>) {
    let i = n.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    (&n[..i], n[i..].parse().ok())
}

/// A number against the numbers the Unternehmer has given (kb rechnungsanforderungen-vorsteuer.md,
/// "Rechnungsnummer"): a number given before is refused (§ 14 Abs. 4 Satz 1 Nr. 4 UStG, in any
/// Nummernkreis); otherwise the numbers missing in its series (the same text before the numeric
/// tail), a notice only (Abschnitt 14.5 Abs. 10 Satz 4 UStAE).
pub fn nummer_pruefen(bestand: &[String], nummer: &str) -> Result<Vec<String>, Error> {
    if bestand.iter().any(|b| b == nummer) {
        return Err(Error::new(Code::Conflict, format!("the number {nummer} is given already"))
            .de(format!("Die Rechnungsnummer {nummer} ist schon vergeben; eine zweite Rechnung mit dieser Nummer wird nicht gespeichert."))
            .next("Check whether this Rechnung is in Decuma already; otherwise give it its own number.")
            .next_de("Prüfen, ob die Rechnung schon in Decuma ist; sonst ihre eigene Nummer angeben"));
    }
    let (vor, Some(n)) = schwanz(nummer) else {
        return Ok(vec![]);
    };
    let da: std::collections::BTreeSet<u64> = bestand
        .iter()
        .map(|x| schwanz(x))
        .filter(|(v, _)| *v == vor)
        .filter_map(|(_, m)| m)
        .chain([n])
        .collect();
    let (Some(&von), Some(&bis)) = (da.first(), da.last()) else {
        return Ok(vec![]);
    };
    let breite = nummer.len() - vor.len();
    // ponytail: capped at 11; the notice names ten and "...".
    Ok((von..bis)
        .filter(|x| !da.contains(x))
        .take(11)
        .map(|x| format!("{vor}{x:0breite$}"))
        .collect())
}

/// Whether the pattern of a Nummernkreis can be told apart from the other Nummernkreise of the
/// Unternehmer (Abschnitt 14.5 Abs. 11 UStAE): not when it reads the same apart from the width of
/// the number.
pub fn muster_unterscheidbar(muster: &str, andere: &[String]) -> bool {
    let form = |m: &str| {
        let mut s = m.to_string();
        while let Some(i) = s.find("{nummer:") {
            let ende = s[i..].find('}').map_or(s.len() - 1, |e| i + e);
            s.replace_range(i..=ende, "{nummer}");
        }
        s
    };
    !andere.iter().any(|a| form(a) == form(muster))
}

pub struct Einliefern;

impl Command for Einliefern {
    const NAME: &'static str = "invoice.deliver";
    const DESCRIPTION: &'static str = "An own Rechnung uploaded (seiten) or a Rechnung of another system (quelle) with its own number: stored, booked against Forderungen with its Offener Posten. A number given before is refused (any source); a gap in the series warns.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = RechnungEinliefern;
    type Output = Rechnung;
    async fn handle(p: RechnungEinliefern, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        let quelle = p
            .quelle
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .unwrap_or("hochgeladen")
            .to_string();
        let nummer = p.nummer.trim().to_string();
        if nummer.is_empty() {
            return Err(validation("the number is missing", "Die Rechnungsnummer fehlt."));
        }
        let positionen = match (&p.positionen, p.netto) {
            (Some(ps), None) if !ps.is_empty() => ps.clone(),
            (None, Some(netto)) => vec![PositionEingabe {
                produkt_id: None,
                bezeichnung: Some(format!("Rechnung {nummer}")),
                menge: Betrag::ONE,
                einheit: Some("pauschal".into()),
                preis_netto: Some(netto),
                kategorie: p.kategorie.clone(),
                steuersatz: p.steuersatz,
                service_kind: None,
                performed_in: None,
            }],
            _ => {
                return Err(validation(
                    "give either positionen or netto with steuersatz",
                    "Gib entweder positionen oder netto mit steuersatz an.",
                ));
            }
        };
        let heute = ctx.heute();
        if p.leistungsdatum
            .or(p.leistungszeitraum.map(|z| z.bis))
            .is_none_or(|t| t > heute)
        {
            ctx.warn(
                "supply_date_missing_or_future",
                "The date of the service is missing or lies in the future; it decides the Meldezeitraum.",
                "Das Leistungsdatum fehlt oder liegt in der Zukunft; es entscheidet über den Meldezeitraum.",
            );
        }
        let bestand: Vec<String> = alle_roh(ctx).await?.into_iter().filter_map(|r| r.nummer).collect();
        let fehlen = nummer_pruefen(&bestand, &nummer)?;
        if !fehlen.is_empty() {
            let mehr = if fehlen.len() > 10 { " ..." } else { "" };
            let liste = fehlen.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
            ctx.warn(
                "gap_in_number_sequence",
                &format!("missing in the series of {quelle}: {liste}{mehr}"),
                &format!("In der Folge von {quelle} fehlen: {liste}{mehr}"),
            );
        }
        let e = RechnungEingabe {
            rechnung_id: None,
            betrieb_id: p.betrieb_id,
            kunde_id: p.kunde_id,
            positionen,
            leistungsdatum: p.leistungsdatum,
            leistungszeitraum: p.leistungszeitraum,
            zahlungsziel_tage: None,
            text: p.text.clone(),
            angebot_id: None,
            teilleistungen: false,
            zahlungstermin_vereinbart: false,
            art: None,
            anzahlungen: vec![],
            service_time_not_agreed: false,
            received_on: None,
        };
        let id = entwurf_schreiben(ctx, e, "rechnung", (None, None, None)).await?;
        let r = roh(ctx, id).await?;
        let kunde = partner::einer(ctx, r.kunde_id).await?;
        let a = absender(ctx, r.betrieb_id).await?;
        let ziel = zahlungsziel(ctx, &kunde, None, r.betrieb_id).await?;
        let faellig = p.faellig_am.unwrap_or(p.rechnungsdatum + Duration::days(ziel.into()));
        let mut seiten: Vec<Vec<u8>> = p
            .seiten
            .iter()
            .flatten()
            .map(|h| hash_hex(h))
            .collect::<Result<_, _>>()?;
        for h in &seiten {
            let da: bool = sqlx::query_scalar("select exists(select 1 from datei where hash = $1)")
                .bind(h)
                .fetch_one(ctx.db())
                .await?;
            if !da {
                return Err(validation(
                    "no stored file with this hash",
                    "Keine abgelegte RechnungDatei mit diesem Hash.",
                )
                .next("Upload the file first (POST /v1/files).")
                .next_de("Lade die RechnungDatei zuerst hoch (POST /v1/files)."));
            }
        }
        if seiten.is_empty() {
            let logo = logo(ctx, r.betrieb_id).await?;
            let bytes = rendern(&Darstellung {
                art: "rechnung",
                nummer: &nummer,
                rechnungsdatum: p.rechnungsdatum,
                faellig_am: faellig,
                leistungsdatum: r.leistungsdatum,
                leistungszeitraum: r.leistungszeitraum,
                bezug: None,
                absender: &a,
                kunde: &kunde,
                positionen: &r.positionen,
                hinweise: &r.hinweise,
                text: r.text.as_deref(),
                logo,
                anhang: None,
                notizen: &[],
                deductions: &[],
            });
            seiten.push(ablegen(ctx, bytes).await?);
        }
        let buchung_id = buchen(ctx, &r, &kunde, &nummer, p.rechnungsdatum, &seiten, None, None).await?;
        sqlx::query(
            "update rechnung set quelle = $2, nummer = $3, rechnungsdatum = $4, faellig_am = $5, kunde = $6, absender = $7,
               buchung_id = $8, datei = $9, ausgestellt_am = $10, ausgestellt_von = $11 where id = $1",
        )
        .bind(id)
        .bind(&quelle)
        .bind(&nummer)
        .bind(p.rechnungsdatum)
        .bind(faellig)
        .bind(json(&kunde)?)
        .bind(json(&a)?)
        .bind(buchung_id)
        .bind(&seiten[0])
        .bind(ctx.now)
        .bind(actor_json(ctx)?)
        .execute(ctx.db())
        .await?;
        lesen(ctx, id).await
    }
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "invoice.get";
    const DESCRIPTION: &'static str =
        "One Rechnung with its state, positions, sums, notes, files, deliveries, what is missing and the next step.";
    const KIND: Kind = Kind::Query;
    type Payload = RechnungId;
    type Output = Rechnung;
    async fn handle(p: RechnungId, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        lesen(ctx, p.rechnung_id).await
    }
}

const RECHNUNGEN: Spalten = Spalten {
    text: &["number", "customer"],
    datum: Some("invoice_date"),
    kategorien: &["state", "customer_id", "kind"],
    sortierbar: &["invoice_date", "number", "brutto", "due_on"],
    csv: Some(&[
        "number",
        "kind",
        "state",
        "customer",
        "invoice_date",
        "due_on",
        "netto",
        "brutto",
        "offen",
        "quelle",
    ]),
};

#[derive(Serialize, schemars::JsonSchema)]
pub struct RechnungListe {
    #[serde(flatten)]
    pub liste: Liste<Rechnungszeile>,
    #[serde(rename = "total_open")]
    pub summe_offen: Betrag,
    pub summe_ueberfaellig: Betrag,
}

pub struct ListeAbfrage;

impl Command for ListeAbfrage {
    const NAME: &'static str = "invoice.list";
    const DESCRIPTION: &'static str = "Rechnungen with state (entwurf, ausgestellt, gesendet, nicht_zugestellt, ueberfaellig, teilweise_bezahlt, bezahlt, written_off, settled, storniert), Kunde, dates, amounts and the open remainder, Entwürfe first and then the newest, unless sorted; sums of open and overdue over the filtered rows.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&RECHNUNGEN);
    type Payload = Listenabfrage;
    type Output = RechnungListe;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<RechnungListe, Error> {
        let mut zeilen = zeilen(ctx).await?;
        if q.sortierung.is_none() {
            // Entwürfe first, then the newest Rechnung; the later one wins a tie on the day.
            zeilen.reverse();
            zeilen.sort_by_key(|z| (z.zustand != "entwurf", std::cmp::Reverse(z.rechnungsdatum)));
        }
        let (_, idx) = q.auswahl(&zeilen, &RECHNUNGEN)?;
        let summe_offen = idx.iter().map(|i| zeilen[*i].offen).sum();
        let summe_ueberfaellig = idx
            .iter()
            .filter(|i| zeilen[**i].zustand == "ueberfaellig")
            .map(|i| zeilen[*i].offen)
            .sum();
        Ok(RechnungListe {
            liste: q.anwenden(zeilen, &RECHNUNGEN)?,
            summe_offen,
            summe_ueberfaellig,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Dateien {
    #[serde(rename = "files")]
    pub dateien: Vec<RechnungDatei>,
}

pub struct Ausgeben;

impl Command for Ausgeben {
    const NAME: &'static str = "invoice.files";
    const DESCRIPTION: &'static str = "The files of an issued Rechnung as stored at issuing (download at GET /v1/files/{hash}). This build renders PDF.";
    const KIND: Kind = Kind::Query;
    type Payload = RechnungId;
    type Output = Dateien;
    async fn handle(p: RechnungId, ctx: &mut Ctx) -> Result<Dateien, Error> {
        let r = lesen(ctx, p.rechnung_id).await?;
        if r.nummer.is_none() {
            return Err(Error::new(Code::Conflict, "an Entwurf has no files yet")
                .de("Ein Entwurf hat noch keine Dateien.")
                .next("Issue it first, or use invoice.preview.")
                .next_de("Erst ausstellen, oder die Vorschau nutzen (invoice.preview)."));
        }
        Ok(Dateien { dateien: r.dateien })
    }
}

/// Whether the e-invoice duty applied to a Rechnung that went out as a sonstige Rechnung (kb
/// accounting/e-rechnung.md, "Stichtage der Ausstellungspflicht"): `reicht` is [`e_pflicht`] (a
/// business at home, above the Kleinbetrag, ...), then the transition of § 27 Abs. 38 UStG for the
/// service and the day of transmission. Under Nr. 2 the previous year's Gesamtumsatz decides; not
/// recorded, it is asked for (it decides whether the XML is the same Rechnung or a Berichtigung).
pub fn e_pflicht_bestand(
    u: &Uebergang,
    reicht: bool,
    leistung: NaiveDate,
    uebermittelt: NaiveDate,
    vorjahr: Option<Betrag>,
) -> Result<bool, Error> {
    if !reicht {
        return Ok(false);
    }
    match e_rechnung_lage(u, leistung, uebermittelt, true) {
        ERechnungLage::Pflicht => Ok(true),
        ERechnungLage::Umsatzgrenze => match vorjahr {
            Some(v) => Ok(v > u.nr_2.umsatz_vorjahr_bis.unwrap_or_default()),
            None => Err(validation(
                "whether this Rechnung had to be an e-invoice depends on the Gesamtumsatz of the previous year (§ 27 Abs. 38 Nr. 2 UStG); it is not recorded",
                "Ob diese Rechnung eine E-Rechnung sein musste, hängt vom Gesamtumsatz des Vorjahres ab (§ 27 Abs. 38 Nr. 2 UStG); er ist nicht erfasst.",
            )
            .next("Record the previous year's turnover, then try again.")
            .next_de("Vorjahresumsatz erfassen, dann erneut versuchen")),
        },
        ERechnungLage::Zulaessig | ERechnungLage::Zustimmung => Ok(false),
    }
}

/// The XML of a Rechnung issued as a sonstige Rechnung (kb accounting/e-rechnung.md, "Nachträglich
/// erzeugte E-Rechnung zu einer ausgestellten sonstigen Rechnung"): without the e-invoice duty a
/// content-identical Mehrstück of the same Rechnung, from the stored Rechnung (`b`: its number,
/// date, type 380 and every detail as issued, never today's master data; Abschnitt 14c.1 Abs. 4
/// Satz 6 und 7, Abs. 4a UStAE: no tax under § 14c UStG, no number, no Buchung). With the duty the
/// e-invoice is the Berichtigung of the Rechnung, a step of its own; a detail the XML needs and the
/// issued Rechnung lacks makes it another Rechnung: both are refused with the next step.
pub fn xml_kopie(
    b: &crate::erechnung::Beleg,
    formate: &[crate::erechnung::Format],
    pflicht: bool,
) -> Result<String, Error> {
    if pflicht {
        return Err(Error::new(
            Code::Conflict,
            "an e-invoice was due for this Rechnung: the XML is its Berichtigung (type 384 referring to it), not a copy of the same Rechnung",
        )
        .de("Für diese Rechnung war eine E-Rechnung Pflicht: Das XML ist ihre Berichtigung (mit Bezug auf die ursprüngliche Rechnung), keine Kopie derselben Rechnung.")
        .next("Use invoice.amend_as_e_invoice, then issue the Entwurf.")
        .next_de("Als E-Rechnung berichtigen und den Entwurf ausstellen"));
    }
    if b.typ != "380" {
        return Err(
            Error::new(Code::Conflict, "only a Rechnung (type 380) gets an XML copy")
                .de("Nur eine Rechnung bekommt eine XML-Kopie, keine Storno- oder Korrekturrechnung."),
        );
    }
    crate::erechnung::schreiben(b, formate, crate::erechnung::Syntax::XrechnungUbl).map_err(|e| {
        Error::new(
            Code::Conflict,
            format!("the issued Rechnung lacks what the XML needs ({}); an XML with other details would be another Rechnung", e.message),
        )
        .de(format!(
            "Der ausgestellten Rechnung fehlt, was das XML braucht ({}); ein XML mit anderen Angaben wäre eine weitere Rechnung.",
            e.detail(Sprache::De)
        ))
        .next("Add missing contact or account details in the Rechnungsangaben; if a mandatory detail of the issued Rechnung is missing, correct the Rechnung (invoice.correct, grund angaben_falsch).")
        .next_de("Fehlende Kontakt- oder Kontoangaben in den Rechnungsangaben ergänzen; fehlt eine Pflichtangabe der ausgestellten Rechnung, die Rechnung berichtigen (Angaben falsch)")
    })
}

/// The issued PDF Rechnung, the e-invoice duty for it and the model of its XML.
async fn als_xml(ctx: &mut Ctx, id: Uuid) -> Result<(Roh, bool, crate::erechnung::Beleg), Error> {
    let r = lesen(ctx, id).await?;
    let (Some(nummer), Some(datum)) = (r.nummer.clone(), r.rechnungsdatum) else {
        return Err(Error::new(Code::Conflict, "an Entwurf has no XML yet")
            .de("Ein Entwurf hat noch kein XML.")
            .next("Issue it first.")
            .next_de("Erst ausstellen"));
    };
    if r.format != EFormat::Pdf {
        return Err(Error::new(
            Code::Conflict,
            "this Rechnung was issued as an e-invoice; its XML is among its files",
        )
        .de("Diese Rechnung ist als E-Rechnung ausgestellt; ihr XML liegt bei ihren Dateien.")
        .next("Use invoice.files.")
        .next_de("Dateien der Rechnung herunterladen"));
    }
    let o = roh(ctx, id).await?;
    let tag = o.leistungstag().unwrap_or(datum);
    // The day the PDF went out decides the transition (§ 27 Abs. 38 UStG); not sent yet: today.
    let uebermittelt = r.zustellungen.iter().map(|z| z.datum).min().unwrap_or(ctx.heute());
    let ku = regeln::status(ctx, tag).await?.kleinunternehmer;
    let u = uebergang(ctx, tag).await?;
    let reicht = e_pflicht(&u, &r.kunde, &r.positionen, tag, r.summen.brutto, ku);
    let vorjahr = if reicht {
        crate::kleinunternehmer::gesamtumsatz_erfasst(ctx, tag.year()).await?
    } else {
        None
    };
    let pflicht = e_pflicht_bestand(&u, reicht, tag, uebermittelt, vorjahr)?;
    let faellig = r.faellig_am.unwrap_or(datum);
    // What only the XRechnung asks for and § 14 Abs. 4 UStG does not (the buyer's reference, the
    // seller's contact and account) comes from today's data where the issued Rechnung has none (kb
    // accounting/e-rechnung.md, Regel 1); every detail of § 14 Abs. 4 stays as issued.
    let heute = absender(ctx, o.betrieb_id).await?;
    let mut a = r.absender.clone();
    a.email = a.email.or(heute.email);
    a.telefon = a.telefon.or(heute.telefon);
    a.iban = a.iban.or(heute.iban);
    a.bic = a.bic.or(heute.bic);
    let mut k = r.kunde.clone();
    let jetzt = partner::einer(ctx, o.kunde_id).await?;
    k.leitweg_id = k.leitweg_id.or(jetzt.leitweg_id);
    k.nummer = k.nummer.or(jetzt.nummer);
    k.email_rechnung = k.email_rechnung.or(jetzt.email_rechnung);
    let angaben = if o.art == "schluss" {
        crate::anzahlung::angaben(ctx, &o, datum).await?
    } else {
        Default::default()
    };
    let b = beleg_aus(&o, &k, &a, &nummer, datum, faellig, None, &angaben);
    Ok((o, pflicht, b))
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct XmlDatei {
    pub name: String,
    #[serde(rename = "media_type")]
    pub medientyp: String,
    /// The XRechnung (UBL) of the same Rechnung.
    #[serde(rename = "content")]
    pub inhalt: String,
}

pub struct XmlKopie;

impl Command for XmlKopie {
    const NAME: &'static str = "invoice.xml_copy";
    const DESCRIPTION: &'static str = "The XRechnung of a Rechnung issued as PDF, as a content-identical copy of the same Rechnung: same number, date and type 380, every detail as issued (not today's master data); no new number, no Buchung. Refused when an e-invoice was due for it (then invoice.amend_as_e_invoice) or when the issued Rechnung lacks a detail the XML needs.";
    const KIND: Kind = Kind::Query;
    type Payload = RechnungId;
    type Output = XmlDatei;
    async fn handle(p: RechnungId, ctx: &mut Ctx) -> Result<XmlDatei, Error> {
        let (o, pflicht, b) = als_xml(ctx, p.rechnung_id).await?;
        let formate = formate(ctx, b.rechnungsdatum).await?;
        if o.art != "rechnung" {
            return Err(Error::new(Code::Conflict, "only a Rechnung gets an XML copy")
                .de("Nur eine Rechnung bekommt eine XML-Kopie, keine Storno- oder Korrekturrechnung."));
        }
        let inhalt = xml_kopie(&b, &formate, pflicht)?;
        Ok(XmlDatei {
            name: format!("{}.xml", b.nummer),
            medientyp: "application/xml".into(),
            inhalt,
        })
    }
}

pub struct AlsERechnungBerichtigen;

impl Command for AlsERechnungBerichtigen {
    const NAME: &'static str = "invoice.amend_as_e_invoice";
    const DESCRIPTION: &'static str = "A Rechnung issued as PDF although an e-invoice was due (§ 14 Abs. 2 Satz 2 Nr. 1, § 27 Abs. 38 UStG): the Entwurf of its Berichtigung as XRechnung, type 384 referring to the number and date of the original (BT-25, BT-26), the same positions, no Buchung and no change of the tax. Issue it with invoice.issue. Refused when no e-invoice was due (then invoice.xml_copy).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = RechnungId;
    type Output = Rechnung;
    async fn handle(p: RechnungId, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        let (o, pflicht, _) = als_xml(ctx, p.rechnung_id).await?;
        if !pflicht || o.art != "rechnung" {
            return Err(Error::new(
                Code::Conflict,
                "no e-invoice was due for this Rechnung: its XML is a copy of the same Rechnung, not a Berichtigung",
            )
            .de("Für diese Rechnung war keine E-Rechnung Pflicht: Ihr XML ist eine Kopie derselben Rechnung, keine Berichtigung.")
            .next("Use invoice.xml_copy.")
            .next_de("XML-Kopie herunterladen"));
        }
        let neu = ableiten_von(
            ctx,
            StornoPayload {
                rechnung_id: p.rechnung_id,
                grund: Grund::AngabenFalsch,
                datum: None,
                empfaenger_unternehmer: None,
                aufwandskonto: None,
            },
            "korrektur",
        )
        .await?;
        sqlx::query("update rechnung set format = 'xrechnung' where id = $1")
            .bind(neu.rechnung_id)
            .execute(ctx.db())
            .await?;
        lesen(ctx, neu.rechnung_id).await
    }
}

// ---------- Rechnungsangaben ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Rechnungsangaben {
    pub betrieb_id: Uuid,
    #[serde(rename = "sender")]
    pub absender: Absender,
    pub logo: Option<String>,
    #[serde(rename = "sample")]
    pub muster: String,
    #[serde(rename = "next_number")]
    pub naechste_nummer: i64,
    #[serde(rename = "example")]
    pub beispiel: String,
    pub zahlungsziel_tage: Option<i32>,
    pub mail_konfiguriert: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BetriebPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

async fn angaben(ctx: &mut Ctx, betrieb: Uuid) -> Result<Rechnungsangaben, Error> {
    type Angaben = (Option<Vec<u8>>, String, i64, Option<i32>);
    let row: Option<Angaben> =
        sqlx::query_as("select logo, muster, naechste, zahlungsziel_tage from rechnungsangaben where betrieb_id = $1")
            .bind(betrieb)
            .fetch_optional(ctx.db())
            .await?;
    let (logo, muster, naechste, ziel) = row.unwrap_or((None, "RE-{jahr}-{nummer:4}".into(), 1, None));
    let absender = absender(ctx, betrieb).await?;
    let jahr = ctx.heute().year();
    Ok(Rechnungsangaben {
        betrieb_id: betrieb,
        absender,
        logo: logo.map(hex::encode),
        beispiel: nummer_nach(&muster, jahr, naechste),
        muster,
        naechste_nummer: naechste,
        zahlungsziel_tage: ziel,
        mail_konfiguriert: mail_konfiguriert(ctx),
    })
}

pub(crate) fn mail_konfiguriert(ctx: &Ctx) -> bool {
    ctx.services.get::<Postausgang>().is_ok_and(|p| p.0.zustellt())
}

pub struct AngabenLesen;

impl Command for AngabenLesen {
    const NAME: &'static str = "invoice_details.get";
    const DESCRIPTION: &'static str = "The Rechnungsangaben of a Betrieb: sender, logo, the pattern and the next number of the Nummernkreis, the default payment term, whether mail can be sent.";
    const KIND: Kind = Kind::Query;
    type Payload = BetriebPayload;
    type Output = Rechnungsangaben;
    async fn handle(p: BetriebPayload, ctx: &mut Ctx) -> Result<Rechnungsangaben, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        angaben(ctx, b).await
    }
}

fn doppelt<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::deserialize(d)?))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AngabenSetzen {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// Merged field by field: fields left out stay. The bank details and tax numbers of the sender
    /// are set with invoice_details.set_sender_identity.
    #[serde(default)]
    #[serde(rename = "sender")]
    pub absender: Option<AbsenderEingabe>,
    /// A stored file (POST /v1/files); null removes the logo.
    #[serde(default, deserialize_with = "doppelt")]
    pub logo: Option<Option<String>>,
    #[serde(default)]
    #[serde(rename = "sample")]
    pub muster: Option<String>,
    #[serde(default)]
    #[serde(rename = "next_number")]
    pub naechste_nummer: Option<i64>,
    #[serde(default)]
    pub zahlungsziel_tage: Option<i32>,
}

/// The sender of invoice_details.set: the fields of [`Absender`] but the bank details, tax
/// numbers, register entry and e-mail (the Reply-To of a sent Rechnung), which are administration (security review of api-fix: an invoice's IBAN is where the
/// customer pays). Sent anyway, they are refused with the Command that takes them.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AbsenderEingabe {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    #[serde(rename = "street")]
    pub strasse: Option<String>,
    #[serde(default)]
    #[serde(rename = "postal_code")]
    pub plz: Option<String>,
    #[serde(default)]
    #[serde(rename = "city")]
    pub ort: Option<String>,
    #[serde(default)]
    pub land: Option<String>,
    #[serde(default)]
    #[serde(rename = "phone")]
    pub telefon: Option<String>,
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub email: Option<String>,
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub handelsregister: Option<String>,
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub iban: Option<String>,
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub bic: Option<String>,
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub steuernummer: Option<String>,
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub ust_idnr: Option<String>,
}

/// Who the sender of the Rechnungen of a Betrieb is: bank details, tax numbers, register entry and
/// the e-mail answers go to.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BankUndSteuerSetzen {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// The address replies to a sent Rechnung or Mahnung go to (Reply-To); also BT-43.
    #[serde(default)]
    pub email: Option<String>,
    /// Register court and number ("Amtsgericht Musterstadt HRB 12345"): BT-30 of an e-invoice.
    #[serde(default)]
    pub handelsregister: Option<String>,
    /// The account customers pay to (BT-84).
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub bic: Option<String>,
    #[serde(default)]
    pub steuernummer: Option<String>,
    #[serde(default)]
    pub ust_idnr: Option<String>,
}

pub struct BankUndSteuerSetzenCmd;

impl Command for BankUndSteuerSetzenCmd {
    const NAME: &'static str = "invoice_details.set_sender_identity";
    const DESCRIPTION: &'static str = "Set who sends the Rechnungen of a Betrieb: bank details (IBAN, BIC), Steuernummer, USt-IdNr., Handelsregister and the e-mail replies go to; fields left out stay. Administration: the IBAN is where customers pay, the e-mail where they answer.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    type Payload = BankUndSteuerSetzen;
    type Output = Rechnungsangaben;
    async fn handle(p: BankUndSteuerSetzen, ctx: &mut Ctx) -> Result<Rechnungsangaben, Error> {
        for (feld, v) in [("steuernummer", &p.steuernummer), ("ust_idnr", &p.ust_idnr)] {
            if v.as_deref().is_some_and(decuma_mandant::merkmale::w_idnr_ok) {
                return Err(decuma_mandant::merkmale::w_idnr_statt(feld));
            }
        }
        let b = betrieb(ctx, p.betrieb_id).await?;
        sqlx::query("insert into rechnungsangaben (mandant_id, betrieb_id) values ($1, $2) on conflict do nothing")
            .bind(ctx.target.id())
            .bind(b)
            .execute(ctx.db())
            .await?;
        let teil = serde_json::json!({ "iban": p.iban, "bic": p.bic, "steuernummer": p.steuernummer, "ust_idnr": p.ust_idnr,
            "email": p.email, "handelsregister": p.handelsregister });
        sqlx::query(
            "update rechnungsangaben set absender = coalesce(absender, '{}'::jsonb) || jsonb_strip_nulls($2) where betrieb_id = $1",
        )
        .bind(b)
        .bind(teil)
        .execute(ctx.db())
        .await?;
        if p.ust_idnr.is_some() {
            decuma_mandant::mandant::warn_own_ust_idnr(ctx).await?;
        }
        angaben(ctx, b).await
    }
}

pub struct AngabenSetzenCmd;

impl Command for AngabenSetzenCmd {
    const NAME: &'static str = "invoice_details.set";
    const DESCRIPTION: &'static str = "Set the Rechnungsangaben of a Betrieb: sender, logo (JPEG or PNG; null removes it), the pattern ({jahr}, {nummer} or {nummer:4}) and the next number (both only before the first Rechnung of the Nummernkreis), the default payment term.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AngabenSetzen;
    type Output = Rechnungsangaben;
    async fn handle(p: AngabenSetzen, ctx: &mut Ctx) -> Result<Rechnungsangaben, Error> {
        if let Some(a) = &p.absender
            && [
                &a.iban,
                &a.bic,
                &a.steuernummer,
                &a.ust_idnr,
                &a.email,
                &a.handelsregister,
            ]
            .iter()
            .any(|x| x.is_some())
        {
            return Err(validation(
                "the bank details, tax numbers, register entry and e-mail of the sender are set by their own Command",
                "Bankverbindung, Steuernummern, Handelsregister und E-Mail des Absenders setzt ein eigener Befehl.",
            )
            .next("Set iban, bic, steuernummer, ust_idnr, handelsregister and email with invoice_details.set_sender_identity (Freigabeklasse administration).")
            .next_de("Bankverbindung, Steuernummern, Handelsregister und E-Mail unter Rechnungsangaben eintragen."));
        }
        let b = betrieb(ctx, p.betrieb_id).await?;
        sqlx::query("insert into rechnungsangaben (mandant_id, betrieb_id) values ($1, $2) on conflict do nothing")
            .bind(ctx.target.id())
            .bind(b)
            .execute(ctx.db())
            .await?;
        if p.muster.is_some() || p.naechste_nummer.is_some() {
            let ausgestellt: bool = sqlx::query_scalar(
                "select exists(select 1 from rechnung where betrieb_id = $1 and quelle is null and nummer is not null)",
            )
            .bind(b)
            .fetch_one(ctx.db())
            .await?;
            if ausgestellt {
                return Err(Error::new(
                    Code::Conflict,
                    "the Nummernkreis has issued Rechnungen; its pattern and next number stay (gapless)",
                )
                .de(
                    "Im Nummernkreis gibt es ausgestellte Rechnungen; Muster und nächste Nummer bleiben (lückenlos).",
                ));
            }
        }
        if let Some(m) = &p.muster
            && !(m.contains("{nummer}") || m.contains("{nummer:"))
        {
            return Err(validation(
                "the pattern needs {nummer} or {nummer:4}",
                "Das Muster braucht {nummer} oder {nummer:4}.",
            ));
        }
        if let Some(m) = &p.muster {
            let andere: Vec<String> = sqlx::query_scalar("select muster from rechnungsangaben where betrieb_id <> $1")
                .bind(b)
                .fetch_all(ctx.db())
                .await?;
            if !muster_unterscheidbar(m, &andere) {
                return Err(validation(
                    "another Betrieb's Nummernkreis has this pattern; their Rechnungen could not be told apart (Abschnitt 14.5 Abs. 11 UStAE)",
                    "Ein anderer Betrieb hat dieses Muster schon; die Rechnungen beider Nummernkreise ließen sich nicht unterscheiden (Abschnitt 14.5 Abs. 11 UStAE).",
                )
                .next("Add a distinguishing mark to the pattern, for example a prefix.")
                .next_de("Dem Muster ein unterscheidendes Merkmal geben, etwa ein Präfix"));
            }
        }
        if p.naechste_nummer.is_some_and(|n| n < 1) {
            return Err(validation(
                "the next number is 1 or more",
                "Die nächste Nummer ist 1 oder größer.",
            ));
        }
        let logo = match &p.logo {
            Some(Some(h)) => {
                let hash = hash_hex(h)?;
                let bytes = datei_lesen(ctx, &hash).await?;
                if pdf::bild(&bytes).is_none() {
                    return Err(validation(
                        "the logo is a JPEG or a PNG with 8 bit RGB or grey, without transparency, not interlaced",
                        "Das Logo ist ein JPEG oder ein PNG mit 8 Bit RGB oder Graustufen, ohne Transparenz, nicht interlaced.",
                    ));
                }
                Some(Some(hash))
            }
            Some(None) => Some(None),
            None => None,
        };
        sqlx::query(
            "update rechnungsangaben set absender = coalesce(coalesce(absender, '{}'::jsonb) || jsonb_strip_nulls($2), absender), muster = coalesce($3, muster),
               naechste = coalesce($4, naechste), zahlungsziel_tage = coalesce($5, zahlungsziel_tage),
               logo = case when $6 then $7 else logo end where betrieb_id = $1",
        )
        .bind(b)
        .bind(p.absender.as_ref().map(json).transpose()?)
        .bind(&p.muster)
        .bind(p.naechste_nummer)
        .bind(p.zahlungsziel_tage)
        .bind(logo.is_some())
        .bind(logo.flatten())
        .execute(ctx.db())
        .await?;
        angaben(ctx, b).await
    }
}

// ---------- sending ----------

pub(crate) fn ohne_mailserver() -> Error {
    Error::new(Code::Conflict, "no mail server is configured; nothing was sent")
        .de("Es ist kein Mailserver eingerichtet; nichts wurde gesendet.")
        .next("Enter the mail server in the settings of the installation (DECUMA_SMTP_HOST); issuing and downloading work regardless.")
        .next_de("Mailserver in den Einstellungen der Installation eintragen (DECUMA_SMTP_HOST)")
}

/// Sends one message through the mail port and records the delivery; a rejection is a result.
pub(crate) async fn zustellen(
    ctx: &mut Ctx,
    bezug: (Option<Uuid>, Option<Uuid>),
    an: &str,
    betreff: String,
    text: String,
    a: &Absender,
    datei: (String, Vec<u8>),
) -> Result<Zustellung, Error> {
    let post = ctx.services.get::<Postausgang>()?;
    let n = Nachricht {
        an: an.into(),
        betreff,
        text,
        link: None,
        absender_name: Some(format!("{} über Decuma", a.name.clone().unwrap_or_default())),
        antwort_an: a.email.clone(),
        anhaenge: vec![Anhang {
            medientyp: if datei.0.ends_with(".xml") {
                "application/xml"
            } else {
                "application/pdf"
            }
            .into(),
            name: datei.0,
            groesse: datei.1.len(),
            inhalt: datei.1,
        }],
    };
    // ponytail: the mail leaves before the commit; a failing commit after a sent mail leaves no
    // record (rare; an outbox consumer takes this over when the receiver of Work 1 arrives).
    let (zustand, grund) = match post.0.senden(&n).await {
        Ok(()) => ("uebergeben", None),
        Err(e) => ("zurueckgewiesen", Some(e)),
    };
    let z = Zustellung {
        zustellung_id: Uuid::new_v4(),
        weg: "email".into(),
        an: Some(an.into()),
        am: ctx.now,
        datum: ctx.heute(),
        zustand: zustand.into(),
        grund,
        von: actor_json(ctx)?,
    };
    zustellung_schreiben(ctx, bezug, &z).await?;
    Ok(z)
}

pub(crate) async fn zustellung_schreiben(
    ctx: &mut Ctx,
    bezug: (Option<Uuid>, Option<Uuid>),
    z: &Zustellung,
) -> Result<(), Error> {
    sqlx::query(
        "insert into zustellung (mandant_id, id, rechnung_id, mahnung_id, weg, an, am, datum, zustand, grund, von)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(ctx.target.id())
    .bind(z.zustellung_id)
    .bind(bezug.0)
    .bind(bezug.1)
    .bind(&z.weg)
    .bind(&z.an)
    .bind(z.am)
    .bind(z.datum)
    .bind(&z.zustand)
    .bind(&z.grund)
    .bind(&z.von)
    .execute(ctx.db())
    .await?;
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RechnungSenden {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    /// Default: the Kunde's e-mail for invoices.
    #[serde(default)]
    pub an: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gesendet {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "dispatch")]
    pub zustellung: Zustellung,
}

/// § 27 Abs. 38 UStG counts the day of transmission: a PDF to a business at home is judged again
/// when it goes out (kb accounting/e-rechnung.md). Sending is refused where no transition covers
/// it (`ablehnen`); a delivery recorded afterwards (marked as sent) only warns.
async fn pdf_uebermittlung(
    ctx: &mut Ctx,
    r: &Rechnung,
    am: NaiveDate,
    elektronisch: bool,
    ablehnen: bool,
) -> Result<(), Error> {
    let Some(tag) = r.leistungsdatum.or(r.leistungszeitraum.map(|z| z.bis)) else {
        return Ok(());
    };
    if r.format != EFormat::Pdf || r.art != "rechnung" {
        return Ok(());
    }
    let ku = regeln::status(ctx, tag).await?.kleinunternehmer;
    let u = uebergang(ctx, tag).await?;
    if e_pflicht(&u, &r.kunde, &r.positionen, tag, r.summen.brutto, ku) {
        let lage = e_rechnung_lage(&u, tag, am, elektronisch);
        if ablehnen && matches!(lage, ERechnungLage::Umsatzgrenze | ERechnungLage::Pflicht) {
            let vorjahr = crate::kleinunternehmer::gesamtumsatz_erfasst(ctx, tag.year()).await?;
            pdf_pruefen(&u, &lage, vorjahr, r.kunde.e_rechnung == Some(EFormat::Pdf))?;
        } else {
            e_rechnung_warnen(ctx, &u, tag, am, elektronisch);
        }
    }
    Ok(())
}

pub(crate) async fn senden(ctx: &mut Ctx, p: RechnungSenden) -> Result<Gesendet, Error> {
    let r = lesen(ctx, p.rechnung_id).await?;
    let Some(nummer) = r.nummer.clone() else {
        return Err(Error::new(Code::Conflict, "an Entwurf is not sent")
            .de("Ein Entwurf wird nicht gesendet.")
            .next("Issue it first.")
            .next_de("erst ausstellen"));
    };
    if !mail_konfiguriert(ctx) {
        return Err(ohne_mailserver());
    }
    let an = p.an.clone().or(r.kunde.email_rechnung.clone()).ok_or_else(|| {
        validation(
            "the Kunde has no e-mail for invoices",
            "Der Kunde hat keine E-Mail-Adresse für Rechnungen.",
        )
        .next("Enter the e-mail address of the Kunde.")
        .next_de("E-Mail-Adresse beim Kunden eintragen")
    })?;
    // XRechnung: the XML is the Rechnung; ZUGFeRD and PDF: the PDF.
    let datei = r
        .dateien
        .iter()
        .find(|d| d.art == "xrechnung")
        .unwrap_or(&r.dateien[0])
        .clone();
    let bytes = datei_lesen(ctx, &hash_hex(&datei.hash)?).await?;
    let heute = ctx.heute();
    pdf_uebermittlung(ctx, &r, heute, true, true).await?;
    let name = r.absender.name.clone().unwrap_or_default();
    let titel = titel(&r.art);
    let datum = r.rechnungsdatum.map(datum_text).unwrap_or_default();
    let frist = r
        .faellig_am
        .filter(|_| r.art != "storno")
        .map(|f| format!(", zahlbar bis {}", datum_text(f)))
        .unwrap_or_default();
    let text = format!(
        "Guten Tag,\n\nanbei erhalten Sie die {titel} {nummer} vom {datum} über {} EUR{frist}.\n\nMit freundlichen Grüßen\n{name}\n",
        betrag_text(r.summen.brutto)
    );
    let z = zustellen(
        ctx,
        (Some(r.rechnung_id), None),
        &an,
        format!("{titel} {nummer} von {name}"),
        text,
        &r.absender,
        (datei.name.clone(), bytes),
    )
    .await?;
    let r = lesen(ctx, p.rechnung_id).await?;
    Ok(Gesendet {
        rechnung_id: r.rechnung_id,
        zustand: r.zustand,
        zustellung: z,
    })
}

pub struct Senden;

impl Command for Senden {
    const NAME: &'static str = "invoice.send";
    const DESCRIPTION: &'static str = "Send an issued Rechnung by e-mail with its PDF (from \"<Absender> über Decuma\", Reply-To the Absender). A rejection by the mail server is a result: the Rechnung reads nicht_zugestellt.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::ExternalCommunication);
    const FREIGABE_ORT: Option<&'static str> = Some("#/einnahmen/rechnungen/{invoice_id}");
    type Payload = RechnungSenden;
    type Output = Gesendet;
    async fn handle(p: RechnungSenden, ctx: &mut Ctx) -> Result<Gesendet, Error> {
        senden(ctx, p).await
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AndererWeg {
    Post,
    EigenesMailprogramm,
    Persoenlich,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RechnungMarkieren {
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub weg: AndererWeg,
}

pub(crate) fn anders_gesendet(
    ctx: &Ctx,
    datum: NaiveDate,
    weg: AndererWeg,
    frueheste: Option<NaiveDate>,
) -> Result<Zustellung, Error> {
    if datum > ctx.heute() || frueheste.is_some_and(|f| datum < f) {
        return Err(validation(
            "the day of sending lies before the document or after today",
            "Der Versandtag liegt vor dem Dokument oder nach heute.",
        ));
    }
    Ok(Zustellung {
        zustellung_id: Uuid::new_v4(),
        weg: partner::text_von(&weg),
        an: None,
        am: ctx.now,
        datum,
        zustand: "uebergeben".into(),
        grund: None,
        von: actor_json(ctx)?,
    })
}

pub struct AlsGesendetMarkieren;

impl Command for AlsGesendetMarkieren {
    const NAME: &'static str = "invoice.mark_as_sent";
    const DESCRIPTION: &'static str =
        "Mark an issued Rechnung as sent outside the product, with day and way (post, own mail program, in person).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = RechnungMarkieren;
    type Output = Rechnung;
    async fn handle(p: RechnungMarkieren, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        let r = roh(ctx, p.rechnung_id).await?;
        if r.nummer.is_none() {
            return Err(Error::new(Code::Conflict, "an Entwurf is not sent").de("Ein Entwurf wird nicht gesendet."));
        }
        let papier = matches!(p.weg, AndererWeg::Post | AndererWeg::Persoenlich);
        let z = anders_gesendet(ctx, p.datum, p.weg, r.rechnungsdatum)?;
        zustellung_schreiben(ctx, (Some(r.id), None), &z).await?;
        let gelesen = lesen(ctx, r.id).await?;
        pdf_uebermittlung(ctx, &gelesen, p.datum, !papier, false).await?;
        Ok(gelesen)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn number_patterns() {
        assert_eq!(super::nummer_nach("RE-{jahr}-{nummer:4}", 2026, 7), "RE-2026-0007");
        assert_eq!(super::nummer_nach("{nummer}", 2026, 12), "12");
        assert_eq!(super::schwanz("A-0012"), ("A-", Some(12)));
        assert_eq!(super::betrag_text("-1234567.5".parse().unwrap()), "-1.234.567,50");
    }
}
