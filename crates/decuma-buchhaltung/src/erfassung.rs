//! Capture: the Belegdaten of a Beleg (or the fields of an Eigenbeleg) with one line per tax rate
//! and its Kategorie, "Wie bezahlt?", become the Vorgang, a Belegdaten record and the Buchung.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::eingang::{self, Belegart, Feld, Felder, Vorschlag, ZeileFelder, Zustand};
use crate::journal::{self, Basis, EigenbelegEingabe, Line, Neu, Seite, Teil};
use crate::regeln::{self, Tage, satz_text};
use crate::zahlung::{self, Art, Weg};
use crate::{DE, betrieb, internal, json, not_found, validation};

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZeileErfassung {
    #[serde(default)]
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    #[serde(default)]
    pub netto: Option<Betrag>,
    /// Percent; required where the Kategorie has a key per rate.
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    /// The tax as the invoice shows it. Absent: computed per line to the cent, with a warning above
    /// the small-amount limit.
    #[serde(default)]
    pub steuer: Option<Betrag>,
    #[serde(default)]
    pub brutto: Option<Betrag>,
    /// Profi-Ansicht: overrides the Kategorie's key (same direction).
    #[serde(default)]
    pub steuerschluessel: Option<String>,
    /// The Kostenstelle of the line.
    #[serde(default)]
    #[serde(rename = "cost_center_id")]
    pub kostenstelle_id: Option<Uuid>,
    /// A line performed on a day of its own; default the Leistungsdatum of the Beleg.
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
    /// The period of the line; default day: its last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_from: Option<NaiveDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_to: Option<NaiveDate>,
    /// A service over a period: its last day counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_service: Option<bool>,
    /// Goods over a period: the day delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_on: Option<NaiveDate>,
    // Internal: kb umsatzsteuer/gemischte-nutzung-und-unentgeltliche-wertabgabe.md
    /// Also used privately (an Einzelunternehmer only).
    #[serde(default)]
    pub mitbenutzung: Option<MitbenutzungEingabe>,
    // Internal: kb buchfuehrung/hardware-gwg-nutzungsdauer.md
    /// The purchase of a movable asset: booked by its cost and the choice of the year (expense, GWG,
    /// Sammelposten, Anlagenverzeichnis).
    #[serde(default)]
    pub wirtschaftsgut: Option<WirtschaftsgutEingabe>,
    /// The Vorsteuer is only partly deductible (the purchase also serves tax-free turnover without
    /// deduction): refused until the deductible amount is decided.
    #[serde(default)]
    pub partly_deductible: bool,
    /// A foreign VAT the issuer shows on an invoice whose tax the recipient owes (§ 13b UStG):
    /// never Vorsteuer; the base of the line is asked.
    #[serde(default)]
    pub foreign_vat: Option<Betrag>,
    // Internal: kb umsatzsteuer/bewirtung-und-gemischt-genutzte-kosten.md, "Tankstelle ohne Firmenwagen"
    /// A running cost of a vehicle (fuel): whose it is.
    #[serde(default)]
    pub vehicle: Option<Vehicle>,
    /// With `vehicle`: the business trip is documented (date, destination, occasion, km).
    #[serde(default)]
    pub trip_documented: bool,
}

/// Whose vehicle a fuel or vehicle cost is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Vehicle {
    /// A vehicle of the business.
    Company,
    /// The private vehicle of the Unternehmer (a natural person).
    Owner,
    /// Someone else's vehicle (a managing director's or an employee's own car).
    Other,
}

/// The deciding day of a refund line (`erstattung`): the change of the base counts in the period in
/// which the money goes back (§ 17 Abs. 1 Satz 8 UStG, Abschnitt 17.1 Abs. 2 Satz 3 UStAE; a
/// turnover of Kennzahl 21 sinngemäß, Abschnitt 17.1 Abs. 1 UStAE). None: a key without a period.
/// Refused: without that day; for a tax-free or non-taxable turnover (Kennzahl 43, 45, 48, 60),
/// whose period of a change the sources leave open (kb storno-und-14c.md, ustva-kor-rueckzahlung-frei-001).
pub fn erstattung_tag(
    n: usize,
    regel: &regeln::SchluesselRegel,
    refunded_on: Option<NaiveDate>,
) -> Result<Option<NaiveDate>, Error> {
    if regel.meldezeitraum == "keine" {
        return Ok(None);
    }
    // The keys of Kennzahl 43, 45, 48 and 60 carry the marker (steuerschluessel standard_nachtrag_2).
    if regel.merkmal("erstattung_zeitraum_offen") {
        return Err(validation(
            format!("line {n}: in which period a refund on a tax-free or non-taxable turnover ({}) is declared is not decided by Decuma", regel.schluessel),
            format!("Zeile {n}: In welchem Zeitraum eine Rückzahlung zu einem steuerfreien oder nicht steuerbaren Umsatz („{}“) angemeldet wird, entscheidet Decuma nicht.", regel.bezeichnung),
        )
        .next("That depends on your case. Decuma does not decide it. Book it by hand (buchung.post) in the period you decided.")
        .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche sie von Hand im Zeitraum, den du festgelegt hast."));
    }
    match refunded_on {
        Some(d) => Ok(Some(d)),
        None => Err(validation(
            format!("line {n}: a refund changes the tax base in the period in which the money is paid back (§ 17 Abs. 1 Satz 8 UStG, Abschnitt 17.1 Abs. 2 Satz 3 UStAE); give that day"),
            format!("Zeile {n}: Eine Erstattung ändert die Bemessungsgrundlage im Zeitraum der Rückzahlung (§ 17 Abs. 1 Satz 8 UStG, Abschnitt 17.1 Abs. 2 Satz 3 UStAE); gib diesen Tag an."),
        )
        .next("Give refunded_on, the day the money went back.")
        .next_de("Gib den Tag an, an dem das Geld zurückgezahlt wurde.")),
    }
}

/// The facts of a Vorsteuer line the capture does not decide on its own (D-262: whether and how
/// much Vorsteuer is declared): a partly deductible Vorsteuer, a foreign VAT on a § 13b invoice,
/// fuel for a vehicle that is not the business's. Each is a neutral refusal with the next step;
/// nothing is booked until the person decides. `natuerliche_person`: the Mandant is one.
pub fn zeile_pruefen(
    n: usize,
    z: &ZeileErfassung,
    regel: &regeln::SchluesselRegel,
    natuerliche_person: bool,
) -> Result<(), Error> {
    let vorsteuer = regel.richtung == "eingang"
        && (regel.vorsteuer_aus_rechnung() || regel.steuer_schuldet.as_deref() == Some("empfaenger"));
    if z.partly_deductible && vorsteuer {
        return Err(validation(
            format!("line {n}: a partly deductible Vorsteuer needs the deductible amount or a share you set with its documented measure (§ 15 Abs. 4 UStG); Decuma does not derive it"),
            format!("Zeile {n}: Ist die Vorsteuer nur teilweise abziehbar, braucht es den abziehbaren Betrag oder einen von dir festgelegten Anteil mit seinem Maßstab (§ 15 Abs. 4 UStG); Decuma leitet ihn nicht selbst ab."),
        )
        .next("That depends on your case. Decuma does not decide it. Book the deductible part by hand (buchung.post) once it is decided.")
        .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche den abziehbaren Teil von Hand, sobald er feststeht."));
    }
    if z.foreign_vat.is_some_and(|x| !x.is_zero()) {
        if regel.steuer_schuldet.as_deref() != Some("empfaenger") {
            return Err(validation(
                format!("line {n}: foreign_vat is for an invoice whose tax you owe as the recipient (§ 13b UStG)"),
                format!(
                    "Zeile {n}: Eine ausländische Umsatzsteuer gibt es hier nur bei einer Rechnung, deren Steuer du als Empfänger schuldest (§ 13b UStG)."
                ),
            ));
        }
        return Err(validation(
            format!("line {n}: the foreign VAT on the invoice is never Vorsteuer here; whether the base of the tax you owe is the net amount or the amount paid is yours to state"),
            format!("Zeile {n}: Die ausländische Umsatzsteuer auf der Rechnung ist hier nie Vorsteuer; ob die Bemessungsgrundlage deiner Steuer der Nettobetrag oder der gezahlte Betrag ist, gibst du an."),
        )
        .next("Ask the issuer for a corrected invoice without the foreign VAT, or book the base you decided by hand (buchung.post). That depends on your case. Decuma does not decide it.")
        .next_de("Bitte den Aussteller um eine berichtigte Rechnung ohne die ausländische Steuer, oder buche die Bemessungsgrundlage, die du festgelegt hast, von Hand. Das hängt von deinem Fall ab. Decuma entscheidet das nicht."));
    }
    match z.vehicle {
        Some(Vehicle::Other) | Some(Vehicle::Owner) if !natuerliche_person && vorsteuer => Err(validation(
            format!("line {n}: fuel for a vehicle that is not the company's: whether the company may deduct the Vorsteuer is not decided by Decuma"),
            format!("Zeile {n}: Kraftstoff für ein Fahrzeug, das nicht der Gesellschaft gehört: ob die Gesellschaft die Vorsteuer abziehen darf, entscheidet Decuma nicht."),
        )
        .next("Book it without Vorsteuer (Kategorie without tax) or by hand once it is decided. That depends on your case. Decuma does not decide it.")
        .next_de("Buche den Beleg ohne Vorsteuer oder von Hand, sobald es entschieden ist. Das hängt von deinem Fall ab. Decuma entscheidet das nicht.")),
        Some(Vehicle::Other) if vorsteuer => Err(validation(
            format!("line {n}: fuel for someone else's vehicle: whether you may deduct the Vorsteuer is not decided by Decuma"),
            format!("Zeile {n}: Kraftstoff für ein fremdes Fahrzeug: ob du die Vorsteuer abziehen darfst, entscheidet Decuma nicht."),
        )
        .next("Book it without Vorsteuer or by hand once it is decided. That depends on your case. Decuma does not decide it.")
        .next_de("Buche den Beleg ohne Vorsteuer oder von Hand, sobald es entschieden ist. Das hängt von deinem Fall ab. Decuma entscheidet das nicht.")),
        Some(Vehicle::Owner) if vorsteuer && !z.trip_documented => Err(validation(
            format!("line {n}: fuel for your private vehicle counts only for a documented business trip (date, destination, occasion, km; Abschnitt 15.2c Abs. 3 Satz 3 UStAE)"),
            format!("Zeile {n}: Kraftstoff für dein privates Fahrzeug zählt nur für eine nachgewiesene betriebliche Fahrt (Datum, Ziel, Anlass, Kilometer; Abschnitt 15.2c Abs. 3 Satz 3 UStAE)."),
        )
        .next("Document the trip and give trip_documented, or book it as private.")
        .next_de("Halte die Fahrt fest und gib an, dass sie nachgewiesen ist, oder buche den Beleg als privat.")),
        _ => Ok(()),
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MitbenutzungEingabe {
    #[serde(rename = "kind")]
    pub art: crate::ausgaben::Nutzungsart,
    /// Business use in percent.
    pub unternehmensanteil: Betrag,
    /// For an object: ganz, anteilig or keine.
    #[serde(default)]
    #[serde(rename = "assignment")]
    pub zuordnung: Option<crate::ausgaben::Zuordnung>,
    /// A Personengesellschaft: the Gesellschafter who uses privately (gesellschafter.list).
    #[serde(default)]
    pub gesellschafter_id: Option<Uuid>,
    /// A Personengesellschaft: whether that Gesellschafter is a natürliche Person.
    #[serde(default)]
    pub natuerliche_person: Option<bool>,
    /// A Personengesellschaft: the Gesellschafter pays for the use.
    #[serde(default)]
    pub entgelt: bool,
    /// Wholly assigned: the day of the first use (default the Leistungsdatum).
    #[serde(default)]
    pub erstmals_verwendet: Option<NaiveDate>,
    /// Wholly assigned: the months the cost is spread over, as confirmed (Berichtigungszeitraum, at most 60).
    #[serde(default)]
    #[serde(rename = "months")]
    pub monate: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WirtschaftsgutEingabe {
    /// Usable on its own (§ 6 Abs. 2 Satz 2 EStG); else part of the Anlage in `gehoert_zu`.
    pub selbstaendig_nutzbar: bool,
    /// The kind (asset.kinds): decides Konto, balance sheet item and Abschreibung.
    #[serde(default)]
    #[serde(rename = "kind")]
    pub art: Option<String>,
    /// Not usable on its own: the Anlage it belongs to (its nachträgliche Anschaffungskosten).
    #[serde(default)]
    pub gehoert_zu: Option<Uuid>,
    /// With `gehoert_zu`: that Anlage's remaining useful life at the start of the year (R 7.4 Abs. 9 EStR).
    #[serde(default)]
    pub restnutzungsdauer: Option<u32>,
    /// Useful life in years, required for a kind without `years` (§ 7 Abs. 1 EStG).
    #[serde(default)]
    pub useful_life_years: Option<u32>,
    /// Line without a rate: the tax the invoice shows.
    // The GWG limits count the price without it (R 9b Abs. 2 Satz 1 und 2 EStR); asked when they
    // depend on it.
    #[serde(default)]
    pub invoice_tax: Option<Betrag>,
    /// Land: what the notarised contract says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub land_purchase: Option<LandPurchase>,
}

// A purchase of land under the GrEStG (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Alle Fälle des § 13b
// UStG: Zeile und Kennzahl"; § 13b Abs. 2 Nr. 3, § 4 Nr. 9 Buchst. a, § 9 Abs. 3, § 1 Abs. 1a UStG; catalog
// ustva-rc-grestg-002). taxed_by_option: the seller opted in the notarised contract (in a Zwangsversteigerung before
// the bids were called for) and it is no Geschäftsveräußerung im Ganzen, Kennzahl 73 and 74; no_option: tax-free;
// whole_business: a Geschäftsveräußerung im Ganzen, also with an option as a precaution; incidental_cost: no
// purchase price (Grunderwerbsteuer, notary, Grundbuch), the line's own key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LandPurchase {
    TaxedByOption,
    NoOption,
    WholeBusiness,
    IncidentalCost,
}

/// The kinds of assets bought under the GrEStG. Buildings too: protective until it is settled that a building is part
/// of the Grundstück here (question open; D-262).
const LAND: [&str; 4] = ["grund_und_boden", "grundstueck_unbebaut", "geschaeftsbau", "wohnbau"];

/// The key of a purchase of land: by the person's answer only, never Kennzahl 84 and 85. None: the line's own key.
pub fn land_key(n: usize, kind: Option<&str>, answer: Option<LandPurchase>) -> Result<Option<&'static str>, Error> {
    if !kind.is_some_and(|k| LAND.contains(&k)) {
        return Ok(None);
    }
    match answer {
        Some(LandPurchase::TaxedByOption) => Ok(Some("RC_GRESTG")),
        Some(LandPurchase::NoOption | LandPurchase::WholeBusiness) => Ok(Some("VST_KEINE")),
        Some(LandPurchase::IncidentalCost) => Ok(None),
        None => Err(validation(
            format!("line {n}: a purchase of land: whether you owe Umsatzsteuer depends on the notarised contract (option of the seller, Geschäftsveräußerung im Ganzen); nothing is booked without the answer"),
            format!("Zeile {n}: Grundstückskauf: Hat der Verkäufer im notariellen Vertrag zur Umsatzsteuer optiert (in der Zwangsversteigerung vor der Aufforderung zu Geboten), und ist es eine Geschäftsveräußerung im Ganzen? Ohne Antwort wird nichts gebucht."),
        )
        .next("Give wirtschaftsgut.land_purchase: taxed_by_option (opted, no Geschäftsveräußerung), no_option, whole_business, or incidental_cost (Grunderwerbsteuer, notary). The notarised contract can be the invoice: its day is then the Belegdatum.")
        .next_de("Gib an, was der Vertrag sagt, oder dass es Nebenkosten sind (Grunderwerbsteuer, Notar). Enthält der notarielle Vertrag die Angaben einer Rechnung, ist sein Tag das Belegdatum.")),
    }
}

/// The Rückfrage for the choice of the year between Sofortabzug and Sammelposten.
pub const GWG_RUECKFRAGE: &str = "gwg_wahl_des_jahres";

/// The Belegdaten as a person or a caller types them.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BelegdatenEingabe {
    #[serde(default)]
    pub belegart: Option<Belegart>,
    #[serde(default)]
    #[serde(rename = "issuer", alias = "aussteller")]
    pub aussteller: Option<String>,
    #[serde(default)]
    pub belegdatum: Option<NaiveDate>,
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
    /// The period printed; default Leistungsdatum: its last day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_from: Option<NaiveDate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_to: Option<NaiveDate>,
    // A period given here is days unless it is the one read from the Beleg (keep_printed).
    /// As printed; default days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supply_precision: Option<crate::supply_date::SupplyPrecision>,
    /// The time of the supply in the words of the Beleg.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub supply_text: Option<String>,
    /// Month printed: true all of it, false one day (leistungsdatum).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whole_month: Option<bool>,
    /// The Beleg bills before the supply: the period is the planned one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub advance_invoice: Option<bool>,
    /// Credit taxed with its purchase; leistungsdatum: the day credited, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepaid_credit: Option<bool>,
    /// The time of the supply comes from an earlier answer for the issuer (its question_id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(skip)]
    pub issuer_answer: Option<Uuid>,
    #[serde(default)]
    pub rechnungsnummer: Option<String>,
    /// Vorsteuer: the day the invoice reached the Unternehmer, needed where invoice date and
    /// Eingang in Decuma lie in different months.
    #[serde(default)]
    pub rechnung_erhalten_am: Option<NaiveDate>,
    /// Instead of the day of receipt, when it is not known: the latest provable one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_latest: Option<ReceivedLatest>,
    /// The gross total of the Beleg.
    #[serde(default)]
    pub brutto: Option<Betrag>,
    /// ISO 4217 code of every amount of the Beleg; absent is EUR. The capture converts each line
    /// with the BMF monthly rate before any sum.
    #[serde(default)]
    #[serde(rename = "currency", alias = "waehrung")]
    pub waehrung: Option<String>,
    // Internal: Books 4
    /// Full address of the issuer.
    #[serde(default)]
    #[serde(rename = "issuer_postal_address", alias = "aussteller_anschrift")]
    pub aussteller_anschrift: Option<String>,
    // Internal: Books 4
    /// The issuer's Steuernummer.
    #[serde(default)]
    #[serde(rename = "issuer_steuernummer", alias = "aussteller_steuernummer")]
    pub aussteller_steuernummer: Option<String>,
    /// The issuer's USt-IdNr.; one without the format of its member state is a warning, never a refusal.
    #[serde(default)]
    pub issuer_ust_idnr: Option<String>,
    /// The number printed as the recipient's (USt-IdNr. or Steuernummer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_ust_idnr: Option<String>,
    /// State of the issuer's address, ISO alpha-2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_country: Option<String>,
    // Internal: Books 4
    /// The recipient's name.
    #[serde(default)]
    pub empfaenger: Option<String>,
    // Internal: Books 4
    /// The recipient's address.
    #[serde(default)]
    #[serde(rename = "recipient_postal_address", alias = "empfaenger_anschrift")]
    pub empfaenger_anschrift: Option<String>,
    // Internal: Books 4
    /// Quantity and kind of the goods, or extent and kind of the service.
    #[serde(default)]
    pub leistung: Option<String>,
    /// The agreed cash discount of the invoice (Zahlungsbedingung).
    #[serde(default)]
    pub skonto: Option<crate::skonto::Skonto>,
    #[serde(default)]
    #[serde(rename = "rows")]
    pub zeilen: Vec<ZeileErfassung>,
    /// The itemised positions of the Beleg (each dish and drink of a restaurant bill); absent keeps
    /// those of the record before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub positions: Option<Vec<PositionEingabe>>,
    /// Sections under one total.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supply_sections: Vec<eingang::SupplySection>,
    /// Internal: the end of a period whose beginning the Beleg does not state.
    #[serde(skip)]
    pub(crate) read_period_end: Option<NaiveDate>,
    /// Internal: only the beginning of a period is stated.
    #[serde(skip)]
    pub(crate) read_period_open: bool,
    /// Internal: every period read.
    #[serde(skip)]
    pub(crate) read_sections: Vec<(NaiveDate, NaiveDate)>,
    /// Internal: the periods read are billed by time, as the record itself says (supply_date::billed_by_time).
    #[serde(skip)]
    pub(crate) read_by_time: bool,
    /// Internal: the units of the positions as read.
    #[serde(skip)]
    pub(crate) read_units: Vec<String>,
}

/// The latest provable day an invoice was in possession, with its evidence.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReceivedLatest {
    pub on: NaiveDate,
    pub evidence: ReceiptEvidence,
    /// Where the evidence is found.
    pub reference: String,
    /// Confirms this day where several periods of one year are possible.
    #[serde(default)]
    pub latest_confirmed: bool,
}

/// What shows the recipient's possession; a direct debit or card charge of the supplier is none (the
/// supplier writes its text).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptEvidence {
    /// The own transfer that quotes the invoice number; recording it confirms the possession.
    OwnTransfer,
    EmailTime,
    ReceiptStamp,
    PortalLog,
    /// An own letter about this invoice.
    OwnLetter,
}

impl ReceivedLatest {
    /// The day to take as the receipt, or the refusal that asks.
    fn day(&self, supply: NaiveDate, issued: NaiveDate, paid: Option<NaiveDate>) -> Result<NaiveDate, Error> {
        use regeln::LatestPossession as L;
        if self.reference.trim().is_empty() || self.on < issued {
            return Err(validation(
                "received_latest needs a day not before the invoice date and the reference of its evidence",
                "„Spätestens am“ braucht einen Tag nicht vor dem Rechnungsdatum und die Fundstelle des Nachweises.",
            ));
        }
        match regeln::latest_possession(supply, issued, self.on, paid) {
            L::Decided => Ok(self.on),
            L::LatestMayBeConfirmed if self.latest_confirmed => Ok(self.on),
            L::LatestMayBeConfirmed => Err(validation(
                format!("the invoice was in possession between {issued} and {}: several periods are possible", self.on),
                format!("Die Rechnung lag zwischen dem {} und dem {} vor: Mehrere Zeiträume sind möglich.", DE.tag(issued), DE.tag(self.on)),
            )
            .next("Give the day of receipt (rechnung_erhalten_am); if it is not known, confirm the latest day (retry_payload).")
            .next_de("Gib den Tag an, an dem du die Rechnung bekommen hast; kennst du ihn nicht, bestätige den spätesten Tag.")
            .retry(serde_json::json!({ "belegdaten": { "received_latest": {
                "on": self.on, "evidence": self.evidence, "reference": self.reference, "latest_confirmed": true } } }))),
            L::DayNeeded => Err(validation(
                format!("the invoice was in possession between {issued} and {}: the possible days lie in different years, so the day itself is needed", self.on),
                format!("Die Rechnung lag zwischen dem {} und dem {} vor: Die möglichen Tage liegen in verschiedenen Jahren, deshalb braucht es den Tag selbst.", DE.tag(issued), DE.tag(self.on)),
            )
            .next("Give the day of receipt (rechnung_erhalten_am), or book it without Vorsteuer until the day is known.")
            .next_de("Gib den Tag an, an dem du die Rechnung bekommen hast, oder buche ohne Vorsteuer, bis er feststeht.")),
        }
    }
}

/// One itemised position as the person states it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BelegPositionInput")]
#[serde(deny_unknown_fields)]
pub struct PositionEingabe {
    pub text: String,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    #[serde(default)]
    pub brutto: Option<Betrag>,
    /// True when the position is a drink or anything but a dish, false when it is a dish.
    #[serde(default)]
    pub drink: Option<bool>,
}

fn feld<T>(v: &Option<T>) -> Option<Feld<T>>
where
    T: Clone,
{
    v.clone().map(|wert| Feld {
        wert,
        zustand: Zustand::Gelesen,
    })
}

impl BelegdatenEingabe {
    /// The period of a supply gives its day, the last one (kb buchfuehrung/belegfunktion-und-
    /// aufbewahrung.md, "Tag der Leistung", Nummer 1); a day stated beside it stays.
    fn days_from_periods(&mut self) -> Result<(), Error> {
        match (self.whole_month, self.leistungsdatum, self.supply_to) {
            // A single day other than the last one says the opposite of the whole month (kb Nummer 3a).
            (Some(true), Some(d), Some(to)) if d != to => {
                return Err(validation(
                    format!("whole_month true contradicts the leistungsdatum {d}: a supply over the whole month counts with its last day ({to})"),
                    format!(
                        "„Ganzer Monat“ widerspricht dem Tag der Leistung {}: Eine Leistung über den ganzen Monat zählt mit seinem letzten Tag ({}).",
                        DE.tag(d),
                        DE.tag(to)
                    ),
                )
                .next("Send whole_month true without that day when the supply covers the month, or the day without whole_month when it was made on that day.")
                .next_de("Lass den Tag weg, wenn die Leistung den ganzen Monat betrifft, oder nimm „ganzer Monat“ weg, wenn sie an diesem Tag erbracht wurde."));
            }
            (Some(true), _, Some(to)) => self.leistungsdatum = Some(to),
            (Some(true), _, None) => {
                return Err(validation(
                    "whole_month needs the month (supply_from and supply_to)",
                    "Für eine Leistung über den ganzen Monat fehlt der Monat.",
                )
                .next("Give its first and last day as supply_from and supply_to.")
                .next_de("Gib den ersten und den letzten Tag des Monats an."));
            }
            (Some(false), None, _) => {
                return Err(validation(
                    "whole_month false needs the day of the supply (leistungsdatum)",
                    "Für eine Leistung an einem Tag fehlt der Tag der Leistung.",
                )
                .next("Give the day as leistungsdatum.")
                .next_de("Trag den Tag der Leistung ein."));
            }
            _ => {}
        }
        let day = |from: Option<NaiveDate>, to: Option<NaiveDate>, day: &mut Option<NaiveDate>| {
            if let (Some(a), Some(b)) = (from, to)
                && a > b
            {
                return Err(validation(
                    format!("the period of the supply ends ({b}) before it begins ({a})"),
                    format!(
                        "Der Leistungszeitraum endet ({}) vor seinem Beginn ({}).",
                        DE.tag(b),
                        DE.tag(a)
                    ),
                ));
            }
            *day = day.or(to);
            Ok(())
        };
        day(self.supply_from, self.supply_to, &mut self.leistungsdatum)?;
        for z in &mut self.zeilen {
            day(z.supply_from, z.supply_to, &mut z.leistungsdatum)?;
        }
        if self.leistungsdatum.is_none() && self.zeilen.iter().all(|z| z.leistungsdatum.is_some()) {
            self.leistungsdatum = self.zeilen.iter().filter_map(|z| z.leistungsdatum).max();
        }
        Ok(())
    }

    /// Keeps what the Beleg prints about the time of the supply (kb, Nummer 3a): the precision and the
    /// words; the period too, where it is a calendar month and the day given is its last one, so that a
    /// computed day is not taken for a printed one. A period typed here that is not the read one is days.
    fn keep_printed(&mut self, read: Option<&Felder>) {
        use crate::supply_date::{SupplyPrecision, calendar_month};
        fn sure<T: Clone>(x: &Option<Feld<T>>) -> Option<T> {
            x.as_ref()
                .filter(|x| x.zustand == Zustand::Gelesen)
                .map(|x| x.wert.clone())
        }
        if let Some(r) = read {
            // The day given confirms a period that still needed a look.
            let (from, to) = (
                r.supply_from.as_ref().map(|x| x.wert),
                r.supply_to.as_ref().map(|x| x.wert),
            );
            self.supply_text = self.supply_text.take().or_else(|| sure(&r.supply_text));
            self.advance_invoice = self.advance_invoice.or_else(|| sure(&r.advance_invoice));
            let last = match (from, to) {
                (Some(a), Some(b)) if calendar_month(a, b) => Some(b),
                _ => None,
            };
            let as_read = self.leistungsdatum == last || self.whole_month.is_some();
            if last.is_some() && as_read && self.supply_from.is_none() && self.supply_to.is_none() {
                (self.supply_from, self.supply_to) = (from, to);
            }
            if (self.supply_from, self.supply_to) == (from, to) {
                self.supply_precision = self.supply_precision.or(r.supply_precision.as_ref().map(|x| x.wert));
                if last.is_some() && self.leistungsdatum.is_none_or(|d| Some(d) == last) {
                    self.whole_month = self.whole_month.or_else(|| sure(&r.whole_month));
                }
                return;
            }
        }
        if self.supply_from.is_some() && self.supply_to.is_some() {
            self.supply_precision = self.supply_precision.or(Some(SupplyPrecision::Days));
        }
    }

    /// What the stored record says about the period, beside the fields a capture takes over: every way to a Buchung
    /// asks by it (erfassen).
    pub(crate) fn periods_read(&mut self, read: &Felder) {
        self.read_units = read.units.clone().unwrap_or_default();
        self.read_sections = std::iter::once((&read.supply_from, &read.supply_to))
            .chain(read.zeilen.iter().map(|z| (&z.supply_from, &z.supply_to)))
            .filter_map(|(a, b)| Some((a.as_ref()?.wert, b.as_ref()?.wert)))
            .collect();
        self.read_by_time = crate::supply_date::billed_by_time(read);
        let half = read.leistungsdatum.is_none();
        self.read_period_end = read
            .supply_to
            .as_ref()
            .filter(|_| half && read.supply_from.is_none())
            .map(|x| x.wert);
        self.read_period_open = half && read.supply_from.is_some() && read.supply_to.is_none();
    }

    /// Completes the Belegdaten of a capture from the stored ones (the reading, or a person's
    /// correction of it): a field the payload leaves out is taken over, and the overrides are
    /// returned as (field, read, given). A value that still needs a look is not taken over; the two
    /// dates that decide a period are refused with it as the proposal. The lines come over whole
    /// (rows empty), or the amounts of a row that names none. A foreign currency only with amounts
    /// that are the read ones.
    pub fn complete_from(
        &mut self,
        read: &Felder,
        amounts: bool,
    ) -> Result<Vec<(&'static str, String, String)>, Error> {
        let mut overrides = vec![];
        // The day read of the whole invoice, as the app sends it, is none of merged rows.
        let header = self
            .leistungsdatum
            .is_some_and(|d| read.leistungsdatum.as_ref().is_some_and(|r| r.wert == d));
        let day_given = self.supply_to.is_some() || self.leistungsdatum.is_some() && !header;
        if self.supply_sections.is_empty() && self.leistungsdatum.is_none() && self.zeilen.len() < 2 {
            self.supply_sections = read.supply_sections.clone();
        }
        // Positions with periods of their own, captured in other rows: no day of the whole invoice, each row needs
        // its section (kb Nummer 1a).
        let sections: Vec<eingang::SupplySection> = read
            .zeilen
            .iter()
            .filter_map(|z| {
                Some(eingang::SupplySection {
                    from: z.supply_from.as_ref()?.wert,
                    to: z.supply_to.as_ref()?.wert,
                })
            })
            .collect();
        let apart = !day_given
            && !self.zeilen.is_empty()
            && self.zeilen.len() != read.zeilen.len()
            && sections.windows(2).any(|s| s[0].to != s[1].to);
        if apart {
            self.leistungsdatum = None;
            if self.supply_sections.is_empty() {
                self.supply_sections = sections;
            }
        }
        fn take<T: Clone + PartialEq + std::fmt::Debug>(
            field: &'static str,
            mine: &mut Option<T>,
            read: &Option<Feld<T>>,
            text: impl Fn(&T) -> String,
            same: impl Fn(&T, &T) -> bool,
            overrides: &mut Vec<(&'static str, String, String)>,
        ) {
            let Some(r) = read else { return };
            match mine {
                Some(m) if !same(m, &r.wert) => overrides.push((field, text(&r.wert), text(m))),
                None if r.zustand == Zustand::Gelesen => *mine = Some(r.wert.clone()),
                _ => {}
            }
        }
        let plain = |s: &str| {
            s.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        };
        for (field, mine, read) in [
            ("belegdatum", self.belegdatum, &read.belegdatum),
            (
                "leistungsdatum",
                self.leistungsdatum.or(self.supply_to),
                &read.leistungsdatum,
            ),
        ] {
            if let (None, Some(r)) = (mine, read)
                && r.zustand == Zustand::BittePruefen
            {
                let refused = validation(
                    format!("{field} was read as {} and needs a look before it is booked", r.wert),
                    format!(
                        "{} wurde als {} gelesen und braucht einen Blick auf den Beleg, bevor gebucht wird.",
                        if field == "belegdatum" {
                            "Das Belegdatum"
                        } else {
                            "Der Tag der Leistung"
                        },
                        DE.tag(r.wert)
                    ),
                )
                .next(
                    "Check it on the Beleg and send it (retry_payload holds the value read, unless it reads two ways).",
                )
                .next_de("Prüfe es am Beleg und bestätige oder ändere es.");
                // ponytail: "reads two ways" from the digits alone, also for a doubt of a check on
                // such a day (then no value either); the kept reader marks would be exact.
                return Err(match crate::reading::readings(r.wert).len() {
                    1 => refused.retry(serde_json::json!({ "belegdaten": { (field): r.wert } })),
                    _ => refused,
                });
            }
        }
        macro_rules! text {
            ($mine:ident, $read:ident) => {
                take(
                    stringify!($read),
                    &mut self.$mine,
                    &read.$read,
                    |x| x.clone(),
                    |a, b| plain(a) == plain(b),
                    &mut overrides,
                );
            };
        }
        macro_rules! value {
            ($f:ident) => {
                take(
                    stringify!($f),
                    &mut self.$f,
                    &read.$f,
                    |x| format!("{x:?}"),
                    |a, b| a == b,
                    &mut overrides,
                );
            };
        }
        let day = |x: &NaiveDate| x.to_string();
        // A period in the payload is the day. Half a period of the structured part (no day was read with
        // it) is none: its end is the proposal of the question (kb Nummer 1c).
        self.periods_read(read);
        let half = read.leistungsdatum.is_none() && (read.supply_from.is_none() || read.supply_to.is_none());
        if self.supply_to.is_none() && self.leistungsdatum.is_none() && !half && !apart {
            (self.supply_from, self.supply_to) = (
                read.supply_from
                    .as_ref()
                    .filter(|x| x.zustand == Zustand::Gelesen)
                    .map(|x| x.wert),
                read.supply_to
                    .as_ref()
                    .filter(|x| x.zustand == Zustand::Gelesen)
                    .map(|x| x.wert),
            );
        }
        let stated = self.leistungsdatum.is_some();
        self.keep_printed(Some(read));
        if !apart && (stated || self.supply_to.is_none()) {
            take(
                "leistungsdatum",
                &mut self.leistungsdatum,
                &read.leistungsdatum,
                day,
                |a, b| a == b,
                &mut overrides,
            );
        }
        take(
            "belegdatum",
            &mut self.belegdatum,
            &read.belegdatum,
            day,
            |a, b| a == b,
            &mut overrides,
        );
        value!(belegart);
        value!(prepaid_credit);
        value!(issuer_answer);
        text!(aussteller, aussteller);
        text!(aussteller_anschrift, aussteller_anschrift);
        text!(aussteller_steuernummer, aussteller_steuernummer);
        text!(issuer_ust_idnr, issuer_ust_idnr);
        text!(recipient_ust_idnr, recipient_ust_idnr);
        text!(issuer_country, issuer_country);
        text!(empfaenger, empfaenger);
        text!(empfaenger_anschrift, empfaenger_anschrift);
        text!(leistung, leistung);
        text!(rechnungsnummer, rechnungsnummer);
        value!(skonto);
        // Amounts: the lines whole, or the amounts of a row that names none.
        let sure = |z: &ZeileFelder| {
            [&z.netto, &z.steuersatz, &z.steuer, &z.brutto]
                .iter()
                .all(|f| f.as_ref().is_none_or(|f| f.zustand == Zustand::Gelesen))
                && (z.netto.is_some() || z.brutto.is_some())
        };
        let row = |z: &ZeileFelder| ZeileErfassung {
            kategorie: z.kategorie.as_ref().map(|k| k.wert.clone()),
            netto: z.netto.as_ref().map(|x| x.wert),
            steuersatz: z.steuersatz.as_ref().map(|x| x.wert),
            steuer: z.steuer.as_ref().map(|x| x.wert),
            brutto: z.brutto.as_ref().map(|x| x.wert),
            leistungsdatum: z.leistungsdatum.as_ref().map(|x| x.wert),
            supply_from: z.supply_from.as_ref().map(|x| x.wert),
            supply_to: z.supply_to.as_ref().map(|x| x.wert),
            ..Default::default()
        };
        // A customer's self-billing credit note: its total gives the amounts (gutschrift::gross_per_line).
        if !amounts {
            return Ok(overrides);
        }
        if self.zeilen.is_empty() && read.zeilen.iter().all(sure) {
            self.zeilen = read.zeilen.iter().map(row).collect();
        } else if self.zeilen.len() == read.zeilen.len() {
            for (z, r) in self.zeilen.iter_mut().zip(&read.zeilen) {
                let none = z.netto.is_none() && z.brutto.is_none() && z.steuer.is_none();
                if none && sure(r) {
                    let mut x = row(r);
                    x.kategorie = z.kategorie.clone().or(x.kategorie);
                    x.steuersatz = z.steuersatz.or(x.steuersatz);
                    x.steuerschluessel = z.steuerschluessel.clone();
                    x.leistungsdatum = z.leistungsdatum.or(z.supply_to).or(x.leistungsdatum);
                    x.kostenstelle_id = z.kostenstelle_id;
                    x.mitbenutzung = z.mitbenutzung.clone();
                    x.wirtschaftsgut = z.wirtschaftsgut.clone();
                    x.partly_deductible = z.partly_deductible;
                    x.foreign_vat = z.foreign_vat;
                    x.vehicle = z.vehicle;
                    x.trip_documented = z.trip_documented;
                    *z = x;
                } else if z.leistungsdatum.is_none() && z.supply_to.is_none() {
                    z.leistungsdatum = r
                        .leistungsdatum
                        .as_ref()
                        .filter(|d| d.zustand == Zustand::Gelesen)
                        .map(|d| d.wert);
                    // The end of the row's period stays one.
                    if z.leistungsdatum.is_some() && r.supply_to.as_ref().map(|d| d.wert) == z.leistungsdatum {
                        (z.supply_from, z.supply_to) = (r.supply_from.as_ref().map(|d| d.wert), z.leistungsdatum);
                    }
                }
            }
        }
        // The amounts are the read ones: then they are in the read currency, and the total holds.
        let as_read = self.zeilen.len() == read.zeilen.len()
            && self.zeilen.iter().zip(&read.zeilen).all(|(z, r)| {
                let same =
                    |a: &Option<Betrag>, b: &Option<Feld<Betrag>>| a.is_none() || b.as_ref().map(|x| x.wert) == *a;
                (z.netto.is_some() || z.brutto.is_some()) && same(&z.netto, &r.netto) && same(&z.brutto, &r.brutto)
            });
        let foreign = read.waehrung.as_ref().is_some_and(|w| w.wert != "EUR");
        if as_read {
            take(
                "waehrung",
                &mut self.waehrung,
                &read.waehrung,
                |x| x.clone(),
                |a, b| a == b,
                &mut overrides,
            );
        }
        if as_read || !foreign {
            take(
                "brutto",
                &mut self.brutto,
                &read.brutto,
                |x| x.to_string(),
                |a, b| a == b,
                &mut overrides,
            );
        }
        Ok(overrides)
    }

    pub fn felder(&self) -> Felder {
        Felder {
            belegart: feld(&self.belegart),
            aussteller: feld(&self.aussteller),
            belegdatum: feld(&self.belegdatum),
            leistungsdatum: feld(&self.leistungsdatum),
            rechnungsnummer: feld(&self.rechnungsnummer),
            brutto: feld(&self.brutto),
            waehrung: feld(&self.waehrung),
            skonto: feld(&self.skonto),
            aussteller_anschrift: feld(&self.aussteller_anschrift),
            aussteller_steuernummer: feld(&self.aussteller_steuernummer),
            issuer_ust_idnr: feld(&self.issuer_ust_idnr.as_deref().map(crate::partner::normalisieren)),
            recipient_ust_idnr: feld(&self.recipient_ust_idnr.as_deref().map(crate::partner::normalisieren)),
            issuer_country: feld(&self.issuer_country.as_deref().map(|c| c.trim().to_uppercase())),
            empfaenger: feld(&self.empfaenger),
            empfaenger_anschrift: feld(&self.empfaenger_anschrift),
            leistung: feld(&self.leistung),
            zeilen: self
                .zeilen
                .iter()
                .map(|z| ZeileFelder {
                    kategorie: feld(&z.kategorie),
                    netto: feld(&z.netto),
                    steuersatz: feld(&z.steuersatz),
                    steuer: feld(&z.steuer),
                    brutto: feld(&z.brutto),
                    leistungsdatum: feld(&z.leistungsdatum),
                    supply_from: feld(&z.supply_from),
                    supply_to: feld(&z.supply_to),
                })
                .collect(),
            positions: self
                .positions
                .iter()
                .flatten()
                .map(|p| eingang::PositionFelder {
                    text: Feld {
                        wert: p.text.clone(),
                        zustand: Zustand::Gelesen,
                    },
                    steuersatz: feld(&p.steuersatz),
                    brutto: feld(&p.brutto),
                    drink: p.drink,
                })
                .collect(),
            supply_sections: self.supply_sections.clone(),
            dispatched_on: None,
            dispatch: None,
            order_email: None,
            tip: None,
            tip_evidence: None,
            amount_charged: None,
            service_charge: vec![],
            occasion: None,
            participants: None,
            lohnsteuerbescheinigung: Default::default(),
            supply_from: feld(&self.supply_from),
            supply_to: feld(&self.supply_to),
            supply_precision: feld(&self.supply_precision),
            supply_text: feld(&self.supply_text),
            whole_month: feld(&self.whole_month),
            advance_invoice: feld(&self.advance_invoice),
            prepaid_credit: feld(&self.prepaid_credit),
            issuer_answer: feld(&self.issuer_answer),
            units: None,
            supply_period: None,
            supply_date_as_invoice_date: None,
            reverse_charge_note: None,
            corrects_invoice_number: None,
            invoice_type_code: None,
            tax_total_euro: None,
        }
    }
}

/// The proposal for the month the newest record of the Beleg names without its year.
async fn read_open_month(ctx: &mut Ctx, beleg: Option<Uuid>) -> Result<Option<(NaiveDate, NaiveDate)>, Error> {
    let Some(b) = beleg else { return Ok(None) };
    Ok(eingang::verlauf(ctx, b)
        .await?
        .iter()
        .find(|d| d.quelle != "person")
        .and_then(|d| crate::supply_date::open_month(&d.felder)))
}

/// The Belegdaten a person booked for this issuer: the same USt-IdNr., else the same name.
pub(crate) async fn booked_by_person(
    ctx: &mut Ctx,
    ust_idnr: Option<&str>,
    name: Option<&str>,
) -> Result<Vec<serde_json::Value>, Error> {
    let rows = booked_for_issuer(ctx, ust_idnr, name, false).await?;
    Ok(rows
        .into_iter()
        .filter(|v| match (v["issuer_ust_idnr"].as_str(), ust_idnr) {
            (Some(x), Some(u)) => letters(x) == letters(u),
            _ => name.is_some_and(|n| v["issuer"].as_str().is_some_and(|y| letters(y) == letters(n))),
        })
        .collect())
}

fn letters(x: &str) -> String {
    x.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The Belegdaten a person booked under this number or under this name (with any number); `plain`:
/// no Bewirtung and no gift, whose Kategorie the single Beleg decides.
pub(crate) async fn booked_for_issuer(
    ctx: &mut Ctx,
    ust_idnr: Option<&str>,
    name: Option<&str>,
    plain: bool,
) -> Result<Vec<serde_json::Value>, Error> {
    // The database narrows (its letters depend on its locale), the comparison here decides.
    let rows: Vec<serde_json::Value> = sqlx::query_scalar(
        "select b.erfassung->'belegdaten' from buchung b
         where b.erfassung ? 'belegdaten' and b.actor->>'kind' = 'human' and b.storno_von is null
           and (lower(regexp_replace(b.erfassung->'belegdaten'->>'issuer_ust_idnr', '[^[:alnum:]]', '', 'g'))
                  = lower(regexp_replace($1, '[^[:alnum:]]', '', 'g'))
             or lower(regexp_replace(b.erfassung->'belegdaten'->>'issuer', '[^[:alnum:]]', '', 'g'))
                  = lower(regexp_replace($2, '[^[:alnum:]]', '', 'g')))
           and (not $3 or coalesce(b.erfassung->>'bewirtung', b.erfassung->>'gift') is null)
           and not exists (select 1 from buchung s where s.storno_von = b.id)",
    )
    .bind(ust_idnr)
    .bind(name)
    .bind(plain)
    .fetch_all(ctx.db())
    .await?;
    let same = |v: &serde_json::Value, f: &str, x: Option<&str>| {
        x.is_some_and(|x| v[f].as_str().is_some_and(|y| letters(y) == letters(x)))
    };
    Ok(rows
        .into_iter()
        .filter(|v| same(v, "issuer_ust_idnr", ust_idnr) || same(v, "issuer", name))
        .collect())
}

/// Whether the answers a person gave before for lines of this issuer and Kategorie all say a service (kb, Nummer 1c).
async fn service_before(ctx: &mut Ctx, d: &BelegdatenEingabe, kategorie: &str) -> Result<bool, Error> {
    let booked = booked_by_person(ctx, d.issuer_ust_idnr.as_deref(), d.aussteller.as_deref()).await?;
    let mut answers = booked
        .iter()
        .flat_map(|v| v["rows"].as_array().into_iter().flatten())
        .filter(|z| z["category"] == kategorie && (z["is_service"] == true || z["delivered_on"].is_string()))
        .map(|z| z["is_service"] == true)
        .peekable();
    Ok(answers.peek().is_some() && answers.all(|s| s))
}

/// The period of the Vorsteuer of a Beleg paid before its supply in a later month.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrepaidPeriod {
    /// With payment and Beleg.
    Payment,
    /// With the supply.
    Supply,
}

/// "Wie bezahlt?": the counter-account of the Buchung.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Bezahlt {
    /// Against Verbindlichkeiten (an expense) or Forderungen (revenue); settled by the bank reconciliation.
    NochOffen,
    Bank,
    // Internal: kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag der Leistung, wenn der Beleg keinen nennt", rule 7
    /// With a card to the Bankkonto (debit card): paid on the Belegdatum; the later bank
    /// movement confirms it and moves nothing.
    Card,
    /// With a credit card settled by a monthly statement: the day of payment is asked.
    CreditCard,
    Bar,
    /// Paid by the owner or a Gesellschafter from private money.
    PrivatAusgelegt,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Erfassung {
    /// The document; or `eigenbeleg` for an entry without one.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    #[serde(default)]
    pub eigenbeleg: Option<EigenbelegEingabe>,
    #[serde(default)]
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub belegdaten: BelegdatenEingabe,
    /// Money back from the issuer, or back to the customer (a refund, a credit note): the Buchung has
    /// the opposite sign.
    #[serde(default)]
    #[serde(rename = "refund", alias = "erstattung")]
    pub erstattung: bool,
    /// With `erstattung`: the day the money went back, which decides the period of the change of
    /// the base; asked when absent.
    #[serde(default)]
    pub refunded_on: Option<NaiveDate>,
    /// Without it the Buchung is booked as noch offen, with a warning.
    #[serde(default)]
    #[serde(rename = "paid")]
    pub bezahlt: Option<Bezahlt>,
    #[serde(default)]
    pub text: Option<String>,
    // Internal: Books 3
    /// The Kunde or Lieferant of the Buchung, optional.
    #[serde(default)]
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Option<Uuid>,
    /// Occasion and participants of a Bewirtung (Kategorie `bewirtung`); stored with the Buchung.
    #[serde(default)]
    pub bewirtung: Option<Bewirtung>,
    /// A gift (Kategorie `geschenk`): its recipient, or the mark of low-value give-aways booked
    /// together; stored with the Buchung for the Freigrenze per recipient.
    #[serde(default)]
    pub gift: Option<GiftCapture>,
    /// Clothing (Kategorie `kleidung`): the person's answer whether it is typical work clothing
    /// that cannot be worn privately; without it the capture asks.
    #[serde(default)]
    pub typical_work_clothing: Option<bool>,
    /// Personengesellschaft, privat ausgelegt: the Gesellschafter who paid, and the answer to "Wird
    /// der Betrag erstattet?" (false: Einlage; true is refused).
    #[serde(default)]
    pub gesellschafter_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "refunded", alias = "erstattet")]
    pub erstattet: Option<bool>,
    /// Paid before a supply in a later month: the Vorsteuer's period (payment's or supply's); asked when absent.
    #[serde(default)]
    pub prepaid_period: Option<PrepaidPeriod>,
    /// A bank line without a Beleg whose service was not over when it was paid: the payment of the
    /// Belegdatum decides the period of tax the recipient owes (bank_transaction.clarify).
    #[serde(skip)]
    pub paid_in_advance: bool,
    /// Waiting for the corrected invoice (a mandatory detail lacks): booked gross, without Vorsteuer,
    /// in no Voranmeldung, until incoming_invoice.receive_amendment.
    #[serde(default)]
    #[serde(rename = "wait_for_amendment", alias = "auf_berichtigung_warten")]
    pub auf_berichtigung_warten: bool,
    /// Set by incoming_invoice.receive_amendment when the correction does not work back: the
    /// day it arrived, from which the Vorsteuer counts.
    #[serde(default)]
    #[serde(rename = "amendment_received_on", alias = "berichtigung_zugang")]
    pub berichtigung_zugang: Option<NaiveDate>,
    // Internal: kb buchfuehrung/anzahlung-und-schlussrechnung-sonderfaelle.md, Abschnitt 5, Regel 1
    /// A supplier's Anzahlungsrechnung (before the supply): what was ordered; booked on the Anzahlung
    /// Konto of that kind.
    #[serde(default)]
    pub prepayment_for: Option<crate::anzahlung::PrepaymentFor>,
    /// The own Anzahlungen (Buchungen of their Anzahlungsrechnungen) a supplier's Endrechnung settles;
    /// empty: no payment made before belongs to it. Asked when absent.
    #[serde(default)]
    pub prepayments: Option<Vec<Uuid>>,
    /// Not the invoice of an expense booked before it, when asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_paid_before: bool,
    /// The gross the invoice itself deducts as paid in advance (BT-113), if any.
    #[serde(default)]
    pub deducted_on_invoice: Option<Betrag>,
    /// An invoice that should have been an e-invoice: the way the Vorsteuer rests on (BMF vom
    /// 15.10.2024, Rn. 58 or 59); without it a capture with Vorsteuer is refused.
    #[serde(default)]
    pub e_rechnung_weg: Option<crate::rechnungspruefung::FormWeg>,
    /// A self-billing credit note that shows more tax than you owe: object, or declare the excess in
    /// Kennzahl 69 (a Kleinunternehmer can only object); asked when absent.
    #[serde(default)]
    pub self_billing_tax: Option<crate::gutschrift::Choice>,
    /// How much of the tax you owe is deducted, when asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tax_share: Option<regeln::InputTaxShare>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bewirtung {
    #[serde(rename = "occasion", alias = "anlass")]
    pub anlass: String,
    #[serde(rename = "participants", alias = "teilnehmer")]
    pub teilnehmer: Vec<String>,
    /// The person states that only drinks were served: a 2026 Beleg at 19 percent alone is then
    /// no case of Speisen at the wrong rate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_drinks: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GiftCapture {
    #[serde(default)]
    pub recipient: String,
    #[serde(default)]
    pub scatter_items: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErfassungErfasst")]
pub struct Erfasst {
    /// None when the capture became a Rückfrage (a duplicate by content).
    pub buchung_id: Option<Uuid>,
    #[serde(rename = "number")]
    pub nummer: Option<i64>,
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
    pub beleg_id: Uuid,
    pub belegdaten_id: Uuid,
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
}

fn unstimmig(ctx: &mut Ctx, en: String, de: String) {
    ctx.warn("amounts_inconsistent", &en, &de);
}

/// Books a capture. `korrektur_von` names the Buchung it replaces; `belegdaten_id` a record the
/// caller wrote already.
pub(crate) async fn erfassen(
    ctx: &mut Ctx,
    mut e: Erfassung,
    korrektur_von: Option<Uuid>,
    belegdaten_id: Option<Uuid>,
    bank: Option<(String, Option<Uuid>)>,
) -> Result<Erfasst, Error> {
    ctx.check_books_belege()?;
    // The amount an amount limit decided on, before the document's own amounts replace the rows.
    let entschieden = <Erfassen as Command>::betrag(&e);
    let betrieb = betrieb(ctx, e.betrieb_id).await?;
    match (&e.beleg_id, &e.eigenbeleg) {
        (None, None) => return Err(journal::ohne_beleg()),
        (Some(_), Some(_)) => {
            return Err(validation(
                "give either beleg_id or eigenbeleg",
                "Gib entweder beleg_id oder eigenbeleg an.",
            ));
        }
        _ => {}
    }
    // The case the capture names is the Beleg's own (the gate below reads the Beleg's reading and
    // its own case's answers, not those of the case named).
    if let (Some(b), Some(v)) = (e.beleg_id, e.vorgang_id) {
        journal::beleg_im_vorgang(ctx, b, v).await?;
    }
    // A gating flag of the reading holds every capture of the Beleg, also the replacement of a
    // correction unless it is the corrected Buchung's own Beleg read before it.
    if let Some(b) = e.beleg_id
        && let Some(halt) =
            crate::reading::flag_hold(ctx, b, crate::reading::Booking::Capture(&e), korrektur_von).await?
    {
        return Err(halt);
    }
    if let Some(halt) = crate::anlage::hold_capture(ctx, &e, korrektur_von).await? {
        return Err(halt);
    }
    if let Some(halt) = crate::reading::hold_date(ctx, e.vorgang_id, e.beleg_id.as_slice()).await? {
        return Err(halt);
    }
    // The supplier's Anzahlungsrechnung of an own Anzahlung booked gross before it (bank_transaction.clarify,
    // beleg_folgt with prepayment_for): captured into that Vorgang, it is paid by the Anzahlung.
    // A correction clears again: the Storno of the Buchung it replaces released the payment.
    let vorab = match (e.vorgang_id, e.beleg_id) {
        (Some(v), _) => Some(v),
        (None, Some(b)) => sqlx::query_scalar::<_, Option<Uuid>>("select vorgang_id from beleg where id = $1")
            .bind(b)
            .fetch_optional(ctx.db())
            .await?
            .flatten(),
        _ => None,
    };
    let mut vorab = match vorab {
        Some(v) => crate::anzahlung::vorab(ctx, v).await?,
        None => None,
    };
    // A set-off in a closed year stays: then the correction does not set off again (as a payment there, zahlung).
    let mut set_off_kept: Vec<(i64, NaiveDate)> = vec![];
    if let (Some(alt), Some(v)) = (korrektur_von, &vorab) {
        let set_off: Vec<(i64, NaiveDate)> = sqlx::query_as(
            "select b.nummer, z.datum from zahlung z join buchung b on b.id = z.buchung_id
             where z.posten_id = $1 and z.konto = $2 and z.buchung_id <> z.posten_id
               and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)",
        )
        .bind(alt)
        .bind(&v.konto)
        .fetch_all(ctx.db())
        .await?;
        for (n, tag) in set_off {
            if !crate::sperre::offen_am(ctx, betrieb, tag, alt).await? {
                set_off_kept.push((n, tag));
            }
        }
        if !set_off_kept.is_empty() {
            vorab = None;
        }
    }
    if let Some(v) = &vorab {
        e.prepayment_for = e.prepayment_for.or(v.kind);
        e.bezahlt = Some(Bezahlt::NochOffen);
    }
    // Every way here (a capture, an answer, a correction, an amendment) asks about the period the Beleg was read with.
    if let Some(b) = e.beleg_id
        && let Some(read) = eingang::verlauf(ctx, b).await?.into_iter().next()
    {
        e.belegdaten.periods_read(&read.felder);
    }
    let day_stated =
        e.belegdaten.leistungsdatum.is_some() || e.belegdaten.zeilen.iter().any(|z| z.leistungsdatum.is_some());
    e.belegdaten.days_from_periods()?;
    // The day of the supply a person confirmed for this Beleg (invoice_receipt.confirm).
    if e.belegdaten.leistungsdatum.is_none()
        && let Some(b) = e.beleg_id
    {
        e.belegdaten.leistungsdatum = crate::rechnungsbesitz::supply_confirmed(ctx, b).await?;
    }
    let mut d = e.belegdaten.clone();
    let belegdatum = d.belegdatum.ok_or_else(|| {
        validation("the Belegdatum is required", "Das Belegdatum fehlt.")
            .next("Enter the date of the Beleg.")
            .next_de("Trag das Belegdatum ein.")
    })?;
    if d.zeilen.is_empty() {
        return Err(validation(
            "a capture has one line per tax rate",
            "Eine Erfassung hat eine Zeile je Steuersatz.",
        ));
    }
    for z in &mut d.zeilen {
        z.leistungsdatum = z.delivered_on.or(z.leistungsdatum);
    }
    if d.zeilen.iter().all(|z| z.delivered_on.is_some()) {
        d.leistungsdatum = d.zeilen.iter().filter_map(|z| z.delivered_on).max();
    }
    // Another day than the earlier answer gives is the person's own.
    if d.issuer_answer.is_some() && d.leistungsdatum.is_some_and(|l| l != belegdatum) {
        d.issuer_answer = None;
    }
    let credit = d.prepaid_credit == Some(true);
    let credit_month = credit.then(|| d.leistungsdatum.unwrap_or(belegdatum));
    if credit && d.leistungsdatum.is_none() {
        // The day decides the deduction when the taxation changes inside the month.
        let last = crate::supply_date::credit_counts_with(belegdatum);
        let first = chrono::Datelike::with_day(&belegdatum, 1).unwrap_or(belegdatum);
        if regeln::status(ctx, first).await?.kleinunternehmer != regeln::status(ctx, last).await?.kleinunternehmer {
            return Err(validation(
                "the taxation changes in the month of the credit: the day it was credited decides whether the tax you owe is deducted",
                "In dem Monat ändert sich die Besteuerung: Der Tag der Gutschrift entscheidet, ob du die geschuldete Steuer abziehst.",
            )
            .next("Give the day the credit was credited as leistungsdatum.")
            .next_de("Trag den Tag der Gutschrift als Leistungsdatum ein."));
        }
    }
    // The Kategorie version of the day of the supply (its rate), the Belegdatum without one.
    let (_, kategorien) = regeln::kategorien(ctx, d.leistungsdatum.unwrap_or(belegdatum)).await?;
    let plan = journal::plan(ctx, betrieb, belegdatum, true).await?;
    let eingang = match e.beleg_id {
        Some(b) => journal::belegtage(ctx, b).await?.eingang,
        None => None,
    };
    if e.auf_berichtigung_warten && e.eigenbeleg.is_some() {
        return Err(validation(
            "an Eigenbeleg is no invoice: there is no corrected invoice to wait for",
            "Ein Eigenbeleg ist keine Rechnung: Es gibt keine berichtigte Rechnung, auf die du warten kannst.",
        ));
    }
    let rechnung_tag = if e.eigenbeleg.is_some() { None } else { Some(belegdatum) };
    let tage = Tage {
        leistung: credit_month
            .map(crate::supply_date::credit_counts_with)
            .or(d.leistungsdatum),
        // An Eigenbeleg is no invoice (§ 14 Abs. 1 UStG; kb buchfuehrung/eigenbeleg.md).
        rechnung: rechnung_tag,
        erhalten: match (d.rechnung_erhalten_am, e.beleg_id) {
            // The day the person confirmed for this Beleg (invoice_receipt.confirm). A day the setting
            // gave is "the Belegdatum", not a fixed date: after a corrected Belegdatum it is derived
            // again below (kb Nummer 7).
            (None, Some(b)) => match crate::rechnungsbesitz::newest(ctx, b).await? {
                Some((day, true)) if Some(day) != rechnung_tag => None,
                x => x.map(|(day, _)| day),
            },
            (x, _) => x,
        },
        eingang,
    };
    // The Mandant's standing declaration that invoices are held from their invoice date: where
    // neither the bounds nor a latest provable day decide the period, the order of the days is not
    // contradictory and nothing else asks, the Belegdatum, recorded as the setting's once booked (kb
    // belegfunktion-und-aufbewahrung.md, "Tag des Rechnungsbesitzes beim Nacherfassen", Nummer 7, 8).
    let mut setting_row = None;
    let tage = match (tage.erhalten, tage.leistung, tage.rechnung, tage.eingang, e.beleg_id) {
        (None, Some(supply), Some(issued), Some(eingang), Some(b))
            if e.berichtigung_zugang.is_none() && !e.auf_berichtigung_warten =>
        {
            let paid = e.paid_on_capture().then_some(belegdatum);
            let proven = d.received_latest.as_ref().map(|l| l.on);
            match crate::rechnungsbesitz::by_setting(ctx, supply, issued, eingang, proven, paid).await? {
                regeln::SettingDay::Belegdatum => {
                    if crate::rechnungsbesitz::newest(ctx, b).await? != Some((issued, true)) {
                        setting_row = Some((b, issued));
                    }
                    Tage {
                        erhalten: Some(issued),
                        ..tage
                    }
                }
                _ => tage,
            }
        }
        _ => tage,
    };
    let tage = match (&d.received_latest, tage.erhalten, d.leistungsdatum) {
        (Some(l), None, Some(supply)) => Tage {
            erhalten: Some(l.day(supply, belegdatum, e.paid_on_capture().then_some(belegdatum))?),
            ..tage
        },
        _ => tage,
    };
    let tage = match (e.berichtigung_zugang, e.auf_berichtigung_warten) {
        // A correction that does not work back: possession of a proper invoice from its arrival.
        (Some(z), _) => Tage {
            rechnung: Some(z),
            erhalten: Some(z),
            eingang: Some(z),
            ..tage
        },
        // Waiting: no Vorsteuer, so the day of possession decides nothing; the days are cleared below.
        (None, true) => Tage {
            erhalten: tage.rechnung,
            eingang: None,
            ..tage
        },
        (None, false) => tage,
    };
    // The status of the day of the performance (Abschnitt 13.6 Abs. 3 UStAE: on a change the
    // conditions at the performance decide); without a Leistungsdatum only keys without a period
    // reach this, and the Belegdatum stands in.
    let status = regeln::status(ctx, d.leistungsdatum.unwrap_or(belegdatum)).await?;
    // Revenue performed as a Kleinunternehmer but received after the change by the limit is taxed.
    let (status_einnahme, meldetag_einnahme) = crate::kleinunternehmer::status_umsatz(
        ctx,
        status,
        d.leistungsdatum.unwrap_or(belegdatum),
        matches!(
            e.bezahlt,
            Some(Bezahlt::Bank | Bezahlt::Card | Bezahlt::Bar | Bezahlt::PrivatAusgelegt)
        )
        .then_some(belegdatum),
        korrektur_von,
    )
    .await?;
    let umrechnung = match umrechnen(ctx, &e, &mut d, &kategorien, &plan, status.ist, betrieb).await? {
        Umgerechnet::Euro(u) => u,
        Umgerechnet::KursFehlt(x) => return Ok(x),
    };
    // An invoice made out to someone other than the Mandant (verdict 7a): asked, never decided.
    let own = crate::rechnungspruefung::own_signs(ctx).await?;
    let befund = if e.eigenbeleg.is_none() {
        crate::rechnungspruefung::recipient_finding(
            d.empfaenger.as_deref(),
            d.empfaenger_anschrift.as_deref(),
            d.recipient_ust_idnr.as_deref(),
            &own,
        )
    } else {
        crate::rechnungspruefung::EmpfaengerBefund::Passt
    };
    // An answer counts also when the reading asked it (a reader that saw another recipient).
    let empfaenger_antwort = empfaenger_antwort(ctx, &e).await?;
    let heute = ctx.heute();
    // A credit card with a monthly statement: which day counts as paid is not settled, so the day
    // is asked without a proposal (kb belegfunktion-und-aufbewahrung.md, rule 7).
    if e.bezahlt == Some(Bezahlt::CreditCard) {
        return Err(validation(
            "paid by credit card with a monthly statement: give the day of payment yourself",
            "Mit Kreditkarte und monatlicher Abrechnung bezahlt: den Tag der Zahlung gibst du selbst an.",
        )
        .next("Capture it as noch_offen and record the payment with its day (payment.record).")
        .next_de("Erfasse den Beleg als noch offen und trage die Zahlung mit ihrem Tag ein."));
    }
    // Mixed use: an Einzelunternehmer, or a Gesellschafter of a Personengesellschaft (verdict 5c,
    // kb "Personengesellschaft"); a Kapitalgesellschaft is refused.
    let rechtsform = if d.zeilen.iter().any(|z| z.mitbenutzung.is_some() || z.vehicle.is_some()) {
        Some(decuma_mandant::mandant::rechtsform(ctx).await?)
    } else {
        None
    };
    let wer = |m: &MitbenutzungEingabe| {
        use crate::ausgaben::Wer;
        use decuma_core::Rechtsform as R;
        match rechtsform {
            Some(None) => Wer::Einzelunternehmer,
            Some(Some(R::Gbr | R::Partg | R::Ohg | R::Kg)) => match m.gesellschafter_id {
                Some(_) => Wer::Gesellschafter {
                    natuerliche_person: m.natuerliche_person,
                    entgelt: m.entgelt,
                },
                None => Wer::OhneGesellschafter,
            },
            _ => Wer::Gesellschaft,
        }
    };
    let grenze_wa = if d.zeilen.iter().any(|z| {
        z.mitbenutzung
            .as_ref()
            .is_some_and(|m| m.zuordnung == Some(crate::ausgaben::Zuordnung::Ganz))
    }) {
        Some(regeln::version(ctx, "grenze", "wertabgabe", belegdatum).await?.inhalt)
    } else {
        None
    };
    let mut wertabgaben: Vec<(String, crate::ausgaben::Wertabgabe, Betrag, String, Option<Uuid>)> = vec![];
    // Assets: the limits and the choice of the Wirtschaftsjahr of the delivery.
    let anschaffung = d.leistungsdatum.unwrap_or(belegdatum);
    let gwg = if d.zeilen.iter().any(|z| z.wirtschaftsgut.is_some()) {
        Some(gwg_jahr(ctx, betrieb, anschaffung).await?)
    } else {
        None
    };
    let mut gwg_frage: Option<i32> = None;
    // The kinds of assets of the rule data, where a line is an asset (Books 6).
    let arten = match &gwg {
        Some(_) => regeln::version(ctx, "abschluss", "anlagearten", anschaffung)
            .await
            .map(|v| crate::anlage::arten(&v.inhalt))
            .unwrap_or_default(),
        None => vec![],
    };
    let month = match (d.supply_from, d.supply_to) {
        (Some(a), Some(b))
            if crate::supply_date::span(Some(a), Some(b), d.leistungsdatum, d.supply_precision, d.whole_month)
                == crate::supply_date::Span::Month =>
        {
            Some((a, b))
        }
        _ => None,
    };
    let mut nachtraege: Vec<(Uuid, Betrag, u32)> = vec![];
    let bezahlt_sofort = matches!(
        e.bezahlt,
        Some(Bezahlt::Bank | Bezahlt::Card | Bezahlt::Bar | Bezahlt::PrivatAusgelegt)
    );
    let mut richtung: Option<String> = None;
    let mut zeilen: Vec<Line> = vec![];
    let mut brutto_summe = Betrag::ZERO;
    let mut satz_erster = None;
    let mut teile: Vec<Teil> = vec![];
    let mut zusatz = vec![];
    let mut ohne_rechnung = false;
    // A customer's self-billing credit note is the invoice: its total gives the amounts, the
    // lines the Kategorie and rate (gutschrift::gross_per_line).
    let gutschrift = match (e.beleg_id, e.erstattung) {
        (Some(b), false) => crate::gutschrift::self_billing(ctx, b).await?,
        _ => None,
    };
    if let Some(f) = &gutschrift {
        let gross = crate::gutschrift::gross_per_line(f, d.zeilen.len())?;
        for (z, g) in d.zeilen.iter_mut().zip(gross) {
            (z.brutto, z.netto, z.steuer) = (Some(g), None, None);
        }
    }
    // The finding of a dish at 19 percent first: "only drinks" does not lift it.
    let einzeln = bewirtung_von_hand(ctx, &e, &d.zeilen, &kategorien).await?;
    einziger_satz_pruefen(&e, &d.zeilen, &kategorien, einzeln)?;
    // An issuer with a USt-IdNr. of Northern Ireland, as captured or as read.
    let gelesen = match e.beleg_id {
        Some(b) => eingang::verlauf(ctx, b)
            .await?
            .into_iter()
            .find_map(|x| x.felder.issuer_ust_idnr.map(|u| u.wert)),
        None => None,
    };
    let xi = d
        .issuer_ust_idnr
        .clone()
        .or(gelesen)
        .is_some_and(|u| crate::partner::normalisieren(&u).starts_with("XI"));
    for (i, z) in d.zeilen.iter().enumerate() {
        let n = i + 1;
        let Some(kname) = z.kategorie.as_deref().filter(|k| !k.trim().is_empty()) else {
            return Err(validation(
                format!("line {n}: choose a Kategorie"),
                format!("Zeile {n}: Wähle eine Kategorie."),
            )
            .next("Choose a Kategorie from category.list.")
            .next_de("Wähle eine Kategorie aus der Liste."));
        };
        let k = kategorien.iter().find(|k| k.schluessel == kname).ok_or_else(|| {
            validation(
                format!("line {n}: no Kategorie {kname:?} is valid on {belegdatum}"),
                format!(
                    "Zeile {n}: Die Kategorie {kname:?} gibt es am {} nicht.",
                    DE.tag(belegdatum)
                ),
            )
            .next("Choose a Kategorie from category.list.")
            .next_de("Wähle eine Kategorie aus der Liste.")
        })?;
        if richtung.get_or_insert(k.richtung.clone()) != &k.richtung {
            return Err(validation(
                "one capture is either an expense or revenue; split it",
                "Eine Erfassung ist entweder Ausgabe oder Einnahme; teile sie auf.",
            ));
        }
        satz_erster.get_or_insert(k.satz.clone());
        // An Erwerb Kategorie: the answers on the Erwerbsschwelle decide it (erwerb_pruefen below).
        let erwerb = !k.steuerschluessel.is_empty() && k.steuerschluessel.values().all(|s| s.starts_with("IGE_"));
        if let Some(frage) = k
            .rueckfrage_kleinunternehmer
            .as_ref()
            .filter(|_| status.kleinunternehmer && !erwerb)
        {
            return Err(validation(
                format!("line {n}: Kategorie {kname} is not booked for a Kleinunternehmer; the Beleg is asked about"),
                format!("Zeile {n}: {frage}"),
            )
            .next("That depends on your case. Decuma does not decide it. Book it by hand (buchung.post) once it is decided.")
            .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche den Beleg von Hand, sobald es entschieden ist."));
        }
        // A Kategorie that asks: the person states what the Beleg shows, nothing is assumed.
        if let (Some(frage), None, None) = (&k.nachfrage, &z.steuerschluessel, z.steuersatz) {
            let saetze: Vec<_> = k.steuerschluessel.keys().cloned().collect();
            return Err(validation(
                format!(
                    "line {n}: {kname} needs the tax the Beleg shows (steuersatz {})",
                    saetze.join(", ")
                ),
                format!("Zeile {n}: {frage}"),
            )
            .next(format!(
                "Give steuersatz ({}) as the Beleg shows it.",
                saetze.join(", ")
            ))
            .next_de(format!(
                "Steuersatz angeben, wie er auf dem Beleg steht ({})",
                saetze.join(", ")
            )));
        }
        crate::zahlungsdienstleister::gebuehr_satz_pruefen(
            n,
            k.payment_or_platform_fee,
            z.steuersatz,
            z.steuerschluessel.as_deref(),
        )?;
        let key = match (&z.steuerschluessel, z.steuersatz) {
            (Some(s), _) => s.clone(),
            (None, Some(satz)) => crate::category_offer::key_for(k, Some(satz), |key| {
                plan.regel(key).is_ok_and(crate::category_offer::recipient_owes)
            })
            .cloned()
            .ok_or_else(|| {
                if let Some(frage) = k.rueckfrage_je_satz.get(&satz_text(Some(satz))) {
                    return validation(
                        format!(
                            "line {n}: Kategorie {kname} books no rate {} on this day; the Beleg is asked about, no proposal",
                            satz_text(Some(satz))
                        ),
                        format!("Zeile {n}: {frage}"),
                    )
                    .next("Answer what the Beleg covers or attach a corrected Beleg, then capture it again.")
                    .next_de("Kläre, was der Beleg umfasst, oder lege einen berichtigten Beleg bei; dann erfasse ihn erneut.");
                }
                let saetze: Vec<_> = k.steuerschluessel.keys().cloned().collect();
                validation(
                    format!(
                        "line {n}: Kategorie {kname} has no rate {}; rates: {}",
                        satz_text(Some(satz)),
                        saetze.join(", ")
                    ),
                    format!(
                        "Zeile {n}: Die Kategorie {kname} hat keinen Satz {}; Sätze: {}",
                        satz_text(Some(satz)),
                        saetze.join(", ")
                    ),
                )
            })?,
            (None, None) if k.steuerschluessel.len() == 1 => {
                k.steuerschluessel.values().next().cloned().unwrap_or_default()
            }
            (None, None) => {
                let saetze: Vec<_> = k.steuerschluessel.keys().cloned().collect();
                return Err(validation(
                    format!(
                        "line {n}: give steuersatz; Kategorie {kname} has the rates {}",
                        saetze.join(", ")
                    ),
                    format!(
                        "Zeile {n}: Gib den Steuersatz an; die Kategorie {kname} hat die Sätze {}.",
                        saetze.join(", ")
                    ),
                ));
            }
        };
        let land = z.wirtschaftsgut.as_ref();
        let key = match land_key(
            n,
            land.and_then(|w| w.art.as_deref()),
            land.and_then(|w| w.land_purchase),
        )? {
            Some(k) => k.to_string(),
            None => key,
        };
        let regel = plan.regel(&key)?.clone();
        // Only the month is printed and the day decides something within it (kb belegfunktion-und-
        // aufbewahrung.md, "Tag der Leistung", Nummer 3a, "Wechsel im Monat").
        if let Some((a, b)) = month
            && z.leistungsdatum.is_none_or(|l| l == b)
            && !e.erstattung
            && crate::supply_date::changes_inside(ctx, a, b, std::slice::from_ref(&key)).await?
        {
            return Err(crate::supply_date::day_of_month_error(a));
        }
        eu_service_for_xi(n, &key, xi)?;
        if status.kleinunternehmer && key.starts_with("IGE_") {
            crate::kleinunternehmer::erwerb_pruefen(ctx, n, d.leistungsdatum.unwrap_or(belegdatum)).await?;
        }
        let passt = (k.richtung == "ausgabe") == (regel.richtung == "eingang");
        if !passt {
            return Err(validation(
                format!(
                    "line {n}: Steuerschlüssel {key} does not fit a Kategorie of kind {}",
                    k.richtung
                ),
                format!(
                    "Zeile {n}: Der Steuerschlüssel {key} passt nicht zu einer Kategorie der Art {}.",
                    k.richtung
                ),
            ));
        }
        if e.eigenbeleg.is_some() {
            journal::eigenbeleg_pruefen(&plan, &key)?;
            ohne_rechnung |= journal::ohne_rechnung_warnen(&regel);
        }
        let status = if k.richtung == "ausgabe" {
            status
        } else {
            status_einnahme
        };
        // A tip of a Bewirtung has no Vorsteuer to wait for; it stays with the bill it belongs to.
        let tip = key == regeln::VST_KEINE && z.kategorie.as_deref() == Some("bewirtung");
        if e.auf_berichtigung_warten && !tip && !(regel.richtung == "eingang" && regel.vorsteuer_aus_rechnung()) {
            return Err(validation(
                format!(
                    "line {n}: waiting for a corrected invoice is for Vorsteuer from an invoice; {key} does not depend on the invoice"
                ),
                format!(
                    "Zeile {n}: Warten auf die berichtigte Rechnung gibt es nur für Vorsteuer aus einer Rechnung; „{}“ hängt nicht von der Rechnung ab.",
                    regel.bezeichnung
                ),
            ));
        }
        zeile_pruefen(n, z, &regel, rechtsform == Some(None))?;
        let mb = z
            .mitbenutzung
            .as_ref()
            .map(|m| crate::ausgaben::mitbenutzung(wer(m), m.art, m.unternehmensanteil, m.zuordnung))
            .transpose()
            .map_err(|c| mitbenutzung_abgelehnt(n, c))?;
        let abziehbar = journal::zulassen(&regel, status, &plan.schluessel)?
            && !matches!(
                mb,
                Some(crate::ausgaben::Mitbenutzung::OhneVorsteuer | crate::ausgaben::Mitbenutzung::Privat)
            )
            && !e.auf_berichtigung_warten
            && empfaenger_antwort != Some(crate::rechnungspruefung::EmpfaengerAntwort::FuerUnsAndererEmpfaenger);
        // A refund or credit note: the minus line of the key on the day the money went back.
        let erstattet = if e.erstattung {
            erstattung_tag(n, &regel, e.refunded_on)?
        } else {
            None
        };
        let bezahlt = matches!(
            e.bezahlt,
            Some(Bezahlt::Bank | Bezahlt::Card | Bezahlt::Bar | Bezahlt::PrivatAusgelegt)
        );
        // Paid on the Beleg (cash or privately, a ticket or receipt bought in advance): the Vorsteuer
        // belongs to the period in which Beleg and payment are first both given, not to the later
        // performance (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG; kb buchfuehrung/belegfunktion-und-
        // aufbewahrung.md, Regel Nummer 6); the Leistungsdatum is still asked. By bank the day of the
        // payment is not captured: as before.
        let vorab = regel.vorsteuer_aus_rechnung()
            && matches!(e.bezahlt, Some(Bezahlt::Bar | Bezahlt::PrivatAusgelegt | Bezahlt::Card));
        let empfaenger = regel.steuer_schuldet.as_deref() == Some("empfaenger") && regel.richtung == "eingang";
        let supply = z.leistungsdatum.or(tage.leistung);
        // Paid by card, in cash or privately on the Belegdatum, before the last day of the section:
        // the payment decides (§ 13b Abs. 4 Satz 2 UStG; kb umsatzsteuer/reverse-charge-
        // eingangsleistungen.md, "Abschnitt, Zahlung und offener Posten").
        let paid_before = empfaenger
            && regel.anzahlung_bei_zahlung
            && (e.paid_in_advance
                || matches!(e.bezahlt, Some(Bezahlt::Bar | Bezahlt::PrivatAusgelegt | Bezahlt::Card))
                    && supply.is_some_and(|l| {
                        use crate::supply_date::{PaidBefore, paid_before_supply};
                        belegdatum < l
                            || z.supply_from
                                .or(d.supply_from)
                                .is_some_and(|f| paid_before_supply(Some(f), l, belegdatum) == PaidBefore::Yes)
                    }));
        if empfaenger
            && regel.anzahlung_bei_zahlung
            && e.bezahlt == Some(Bezahlt::Bank)
            && !paid_before
            && supply.is_some_and(|l| belegdatum < l && DE.monat(belegdatum) != DE.monat(l))
        {
            return Err(validation(
                format!("line {n}: whether this was paid before the last day of the supply decides the period of {key} (§ 13b Abs. 4 Satz 2 UStG); paid by bank, the bank line gives that day"),
                format!("Zeile {n}: Ob vor dem letzten Tag der Leistung bezahlt wurde, bestimmt den Zeitraum für {key} (§ 13b Abs. 4 Satz 2 UStG); bei Bankzahlung zeigt das der Bankumsatz."),
            )
            .next("Capture it as noch_offen (retry_payload) and link the bank line; a payment before that day moves the paid part into its period.")
            .next_de("Erfasse sie als noch offen und ordne den Bankumsatz zu; eine Zahlung vor diesem Tag rückt den gezahlten Teil in ihren Zeitraum.")
            .retry(serde_json::json!({ "paid": "noch_offen" })));
        }
        if regel.anzahlung_bei_zahlung
            && bezahlt
            && !vorab
            && !paid_before
            && !credit
            && supply.is_some_and(|l| l > heute)
        {
            return Err(validation(
                format!("line {n}: paid before the performance: for an Anzahlung the payment decides the period of {key} (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4, § 13b Abs. 4 Satz 2, § 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG), and the capture does not record its day"),
                format!("Zeile {n}: Vor der Leistung bezahlt: Bei einer Anzahlung bestimmt die Zahlung den Zeitraum für {key} (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4, § 13b Abs. 4 Satz 2, § 15 Abs. 1 Satz 1 Nr. 1 Satz 3 UStG), und deren Tag erfasst die Erfassung nicht."),
            )
            .next("Capture it as noch_offen if it is not paid yet; Anzahlungen come with the matching of payments, until then book them by hand (buchung.post). That depends on your case. Decuma does not decide it.")
            .next_de("Ist sie noch nicht bezahlt, erfasse sie als noch offen; Anzahlungen kommen mit dem Zahlungsabgleich, buche sie bis dahin von Hand. Das hängt von deinem Fall ab. Decuma entscheidet das nicht."));
        }
        // § 13b Abs. 3 UStG: more than a year without billing in between.
        // The app sends the last day of the period read, without the period.
        let section = z
            .supply_from
            .or(d.supply_from)
            .zip(z.supply_to.or(d.supply_to))
            .or_else(|| {
                let day = z.leistungsdatum.or(d.leistungsdatum);
                d.read_sections.iter().find(|p| Some(p.1) == day).copied()
            });
        if empfaenger && let Some((from, to)) = section {
            let net = z.netto.or(z.brutto).unwrap_or_default();
            regeln::dauerleistung_13b(&regel, net, from, to, tage.rechnung, &Default::default())?;
            // Without a full deduction a section over the turn of the year is not booked unasked.
            // The app sends the last day read as the day: that states nothing of the share.
            let last_day = d.leistungsdatum == Some(to) && z.leistungsdatum.is_none_or(|l| l == to);
            let turn = if chrono::Datelike::year(&from) != chrono::Datelike::year(&to) && (!day_stated || last_day) {
                let ku = status.kleinunternehmer
                    || regeln::status(ctx, from).await?.kleinunternehmer
                    || regeln::status(ctx, to).await?.kleinunternehmer;
                let exempt: Option<bool> = sqlx::query_scalar::<_, Value>(
                    "select wert from stammdaten_stand where feld = 'exempt_turnover' and gueltig_ab <= $1 order by gueltig_ab desc limit 1",
                )
                .bind(to)
                .fetch_optional(ctx.db())
                .await?
                .and_then(|v| v.as_bool());
                let booked: bool = sqlx::query_scalar(
                    "select exists(select 1 from buchungszeile l join buchung b on b.id = l.buchung_id
                      where l.steuerschluessel = 'FREI_OHNE_VST' and b.storno_von is null
                        and not exists (select 1 from buchung s where s.storno_von = b.id))",
                )
                .fetch_one(ctx.db())
                .await?;
                // Stated as the last day: confirmed.
                match regeln::year_turn(ku, mb.is_some() || !abziehbar, exempt, booked, e.input_tax_share) {
                    regeln::YearTurn::LastDay if day_stated => regeln::YearTurn::Nothing,
                    t => t,
                }
            } else {
                regeln::YearTurn::Nothing
            };
            match turn {
                regeln::YearTurn::MasterDatum => {
                    return Err(validation(
                        "tax-free turnovers without the deduction of Vorsteuer are booked, but the master data do not say that you have such turnovers",
                        "Es sind steuerfreie Umsätze ohne Vorsteuerabzug gebucht, in den Stammdaten steht aber nicht, dass du solche Umsätze hast.",
                    )
                    .next("State it (master_data.set_from, exempt_turnover true), or reverse those Buchungen if they are wrong; then capture again.")
                    .next_de("Gib es an, oder storniere diese Buchungen, wenn sie falsch sind; erfasse dann erneut."));
                }
                regeln::YearTurn::Share => {
                    return Err(validation(
                        format!("line {n}: how much of the tax of this service you deduct is not stated"),
                        format!(
                            "Zeile {n}: Es ist nicht angegeben, wie viel der Steuer auf diese Leistung du abziehst."
                        ),
                    )
                    .next("Give input_tax_share: full, partial or none.")
                    .next_de("Gib an, ob du die Steuer voll, anteilig oder nicht abziehst."));
                }
                _ => {}
            }
            if turn == regeln::YearTurn::LastDay {
                return Err(validation(
                    format!("line {n}: the section from {from} to {to} runs over the turn of the year and you do not deduct the tax you owe: confirm the day that counts"),
                    format!("Zeile {n}: Der Abschnitt vom {} bis {} reicht über den Jahreswechsel, und du ziehst die geschuldete Steuer nicht ab: Bestätige den Tag, der zählt.", DE.tag(from), DE.tag(to)),
                )
                .next(format!("Proposal: {to}, the last day of the section; confirm it as leistungsdatum. If a part belongs to the old year, capture two rows with your own amounts, each with its leistungsdatum."))
                .next_de(format!("Vorschlag: {}, der letzte Tag des Abschnitts; bestätige ihn als Leistungsdatum. Gehört ein Teil in das alte Jahr, erfasse zwei Zeilen mit deinen Beträgen, jede mit ihrem Leistungsdatum.", DE.tag(to)))
                .retry(serde_json::json!({ "belegdaten": { "leistungsdatum": to } })));
            }
        }
        let steuer_getippt = journal::ausgewiesen_beim_empfaenger(&regel, z.steuer, bezahlt_sofort);
        if steuer_getippt != z.steuer {
            let (code, en, de) = journal::TAX_SHOWN_RECIPIENT_OWES;
            ctx.warn(code, en, de);
        }
        let (betrag, ist_brutto) = match (z.netto, z.brutto) {
            (Some(net), _) => (net, false),
            (None, Some(b)) => (b, !empfaenger),
            (None, None) => {
                return Err(validation(
                    format!("line {n}: give netto or brutto"),
                    format!("Zeile {n}: Gib netto oder brutto an."),
                ));
            }
        };
        let seite = match (k.richtung == "ausgabe", e.erstattung) {
            (true, false) | (false, true) => Seite::Soll,
            _ => Seite::Haben,
        };
        // The day of the supply decides the period of the Vorsteuer: a Beleg that names none is
        // asked with the Belegdatum as the proposal; one paid before a supply in a later month
        // waits for the person's choice of the period (kb belegfunktion-und-aufbewahrung.md, "Tag
        // der Leistung, wenn der Beleg keinen nennt", rules 4 to 6).
        let mut leistung = meldetag_einnahme
            .filter(|_| k.richtung != "ausgabe")
            .or(z.leistungsdatum)
            .or(tage.leistung);
        // Several sections under one total (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Mehrere
        // Abschnitte auf einer Rechnung", Nummer 3; catalog ustva-rc-mehrere-003): never split by days,
        // the last day of all only when every section leads to the same period and month of the rate.
        if leistung.is_none() && k.richtung == "ausgabe" && d.supply_sections.len() > 1 {
            let mut periods = std::collections::BTreeSet::new();
            for s in &d.supply_sections {
                let a = journal::ableiten(
                    &plan,
                    &Basis {
                        konto: plan.konto_der_regel(k.konto_fuer(&key))?,
                        seite,
                        betrag,
                        ist_brutto,
                        steuer: steuer_getippt,
                        schluessel: key.clone(),
                        vorsteuer_abziehbar: abziehbar,
                        kostenstelle_id: None,
                    },
                    &Tage {
                        leistung: Some(if paid_before { s.to.min(belegdatum) } else { s.to }),
                        rechnung: if paid_before { Some(belegdatum) } else { tage.rechnung },
                        ..tage
                    },
                )?;
                periods.insert(a.zeilen.iter().find_map(|z| z.meldedatum).map(|m| DE.monat(m)));
            }
            if periods.len() > 1 {
                let list: Vec<String> = d
                    .supply_sections
                    .iter()
                    .map(|s| format!("{} bis {}", DE.tag(s.from), DE.tag(s.to)))
                    .collect();
                return Err(validation(
                    format!("line {n}: one total for several sections that lead to different periods ({})", list.join(", ")),
                    format!("Zeile {n}: Ein Gesamtbetrag für mehrere Abschnitte, die in verschiedene Zeiträume fallen ({}).", list.join(", ")),
                )
                .next("Give one row per section with its amount, supply_from and supply_to.")
                .next_de("Welcher Betrag entfällt auf welchen Abschnitt? Erfasse je Abschnitt eine Zeile mit Betrag und Zeitraum."));
            }
            leistung = d.supply_sections.iter().map(|s| s.to).max();
        }
        // Goods have a day of their own per delivery; a service counts with the last day of its period. Asked where
        // the days lead to different periods of the Vorsteuer (kb Nummer 1c; catalog re-lesen-021, -022, -024): for
        // the period of the row, of the Beleg, or the one read whose last day stands as the day.
        let stated = |a: Option<NaiveDate>, b: Option<NaiveDate>| a.zip(b);
        let day = leistung;
        let read = || {
            let on = |x: NaiveDate| d.read_sections.iter().find(|p| p.0 <= x && x <= p.1);
            match z.delivered_on {
                Some(x) => on(x).or(d.read_sections.first()),
                None => d.read_sections.iter().find(|p| day.is_none_or(|l| l == p.1)),
            }
            .copied()
        };
        let period = stated(z.supply_from, z.supply_to)
            .or(stated(d.supply_from, d.supply_to))
            .or_else(read);
        if let (Some(day), Some((from, to))) = (z.delivered_on, period)
            && !(from..=to).contains(&day)
        {
            return Err(validation(
                format!("line {n}: delivered_on {day} lies outside the period of the Beleg, {from} to {to}"),
                format!(
                    "Zeile {n}: Der Tag der Lieferung ({}) liegt nicht im Zeitraum des Belegs ({} bis {}).",
                    DE.tag(day),
                    DE.tag(from),
                    DE.tag(to)
                ),
            ));
        }
        if let (true, None, None) = (abziehbar && regel.vorsteuer_aus_rechnung(), erstattet, e.prepayment_for)
            && e.beleg_id.is_some()
            && let Some((from, to)) = period
            && z.is_service != Some(true)
            // Another day than the last one was stated: it answers the question.
            && z.delivered_on.is_none()
            && day.is_none_or(|l| l == to)
            // Read as billed by time or by the kilowatt hour.
            && !(d.read_by_time && d.read_sections.contains(&(from, to)))
        {
            let period = crate::supply_date::SupplyPeriod {
                from,
                to,
                held: tage.erhalten.or(tage.eingang).unwrap_or(belegdatum),
                paid: vorab.then_some(belegdatum),
            };
            let kind = crate::supply_date::supply_kind(Some(kname), &d.read_units);
            let same =
                crate::zahlungsdienstleister::same_period(ctx, period.vorsteuer(from), period.vorsteuer(to)).await?;
            if period.asks(kind, same) {
                if kind == crate::supply_date::SupplyKind::Open && service_before(ctx, &d, kname).await? {
                    ctx.warn(
                        "supply_kind_remembered",
                        "A service, as you answered for this issuer and Kategorie before.",
                        "Dienstleistung, wie du es für diesen Aussteller und diese Kategorie schon beantwortet hast.",
                    );
                } else {
                    return Err(validation(
                            format!("line {n}: goods or a service? The period {from} to {to} gives different periods of the Vorsteuer for goods"),
                            format!("Zeile {n}: Ware oder Dienstleistung? Der Zeitraum {} bis {} führt bei Ware zu verschiedenen Zeiträumen der Vorsteuer.", DE.tag(from), DE.tag(to)),
                        )
                        .retry(serde_json::json!({ "belegdaten": { "rows": [{ "is_service": true }] } }))
                        .next("Give is_service true for the line (its last day counts; a person's answer holds for the issuer and Kategorie), or delivered_on, the day the goods were delivered (several deliveries: one line per day).")
                        .next_de("Gib für die Zeile an, dass es eine Dienstleistung ist (dann zählt der letzte Tag), oder den Tag der Lieferung der Ware (mehrere Lieferungen: eine Zeile je Tag)."));
                }
            }
        }
        // Tax the recipient owes hangs on the supply, not on the printed date (kb umsatzsteuer/
        // reverse-charge-eingangsleistungen.md, "Rechnung ohne Leistungszeitpunkt").
        if let (None, None, Some((a, b))) = (
            leistung,
            erstattet,
            read_open_month(ctx, e.beleg_id.filter(|_| leistung.is_none())).await?,
        ) && (empfaenger || regel.meldezeitraum == "leistung_und_rechnung" && !e.auf_berichtigung_warten)
        {
            return Err(crate::supply_date::open_month_error(n, a, b));
        }
        if empfaenger && leistung.is_none() && erstattet.is_none() {
            if d.read_period_open {
                return Err(crate::supply_date::only_beginning(n, &regel.bezeichnung));
            }
            let proposal = d.read_period_end.unwrap_or(belegdatum);
            let (when, when_de) = match d.read_period_end {
                Some(_) => ("the end of the period stated", "das angegebene Ende des Zeitraums"),
                None => (
                    "when the service was supplied then",
                    "wenn die Leistung im Monat der Rechnung erbracht wurde",
                ),
            };
            return Err(validation(
                format!("line {n}: no day of the supply was found on the Beleg; it decides the period of {key}"),
                format!("Zeile {n}: Auf dem Beleg wurde kein Tag der Leistung gefunden; er bestimmt den Zeitraum für „{}“.", regel.bezeichnung),
            )
            .next(format!("Proposal: {proposal}, {when}; confirm it (retry_payload), or give the day, or the last day of the period (supply_from, supply_to)."))
            .next_de(format!("Vorschlag: {}, {when_de}; bestätige ihn, oder gib den Tag oder den Zeitraum der Leistung an.", DE.tag(proposal)))
            .retry(serde_json::json!({ "belegdaten": { "leistungsdatum": proposal } })));
        }
        if regel.meldezeitraum == "leistung_und_rechnung" && erstattet.is_none() {
            match (leistung, tage.rechnung) {
                // Waiting for the corrected invoice: no Vorsteuer now, the day comes with the
                // correction (kb Regel 5, "Wartet die Person, gilt der Tag aus der Berichtigung"),
                // which captures again; until then the gross expense stands on the Belegdatum.
                (None, Some(r)) if e.auf_berichtigung_warten => leistung = Some(r),
                (None, Some(r)) => {
                    let brutto = d.felder().brutto_gesamt();
                    let grenze = crate::rechnungspruefung::kleinbetrag_grenze(ctx, r).await?;
                    // Only the end of a period is stated: that day is the proposal (kb Nummer 1c).
                    let mut q = crate::supply_date::question(r, d.belegart, brutto, grenze);
                    if let Some(end) = d.read_period_end {
                        q.proposal = end;
                        q.period_end = true;
                    }
                    q.open = d.read_period_open;
                    return Err(q.error(n, &regel.bezeichnung));
                }
                // Paid in cash or privately on the Beleg: kb rule 6 decides the period (no question; the
                // Tage below cap the supply at the day Beleg and payment are both given).
                (Some(l), Some(r)) if bezahlt_sofort && !vorab && crate::supply_date::prepaid_open(l, r) => {
                    match e.prepaid_period {
                        Some(PrepaidPeriod::Payment) => leistung = Some(r),
                        Some(PrepaidPeriod::Supply) => {}
                        None => {
                            let (zr, zl) = (DE.monat(r), DE.monat(l));
                            return Err(validation(
                            format!("line {n}: paid on {r} before the supply on {l}; whether the Vorsteuer counts with the payment or with the supply is yours to decide"),
                            format!("Zeile {n}: Bezahlt am {} vor der Leistung am {}; ob die Vorsteuer mit der Zahlung ({zr}) oder mit der Leistung ({zl}) zählt, entscheidest du.", DE.tag(r), DE.tag(l)),
                        )
                        .next("Choose prepaid_period: payment or supply.")
                        .next_de(format!("Wähle den Zeitraum: Zahlung ({zr}) oder Leistung ({zl}).")));
                        }
                    }
                }
                _ => {}
            }
        }
        let a = journal::ableiten(
            &plan,
            &Basis {
                konto: match e.prepayment_for.filter(|_| k.richtung == "ausgabe") {
                    Some(p) => plan.konto_der_regel(p.skr04())?,
                    None => plan.konto_der_regel(k.konto_fuer(&key))?,
                },
                seite,
                betrag,
                ist_brutto,
                steuer: steuer_getippt,
                schluessel: key.clone(),
                vorsteuer_abziehbar: abziehbar,
                kostenstelle_id: z.kostenstelle_id,
            },
            &match erstattet {
                // A refund: every deciding day is the day the money went back.
                Some(d) => Tage {
                    leistung: Some(d),
                    rechnung: Some(d),
                    erhalten: Some(d),
                    eingang: Some(d),
                },
                None => Tage {
                    // Paid in advance: no later than the day Beleg and payment are both given.
                    leistung: leistung.map(|l| match (vorab, tage.erhalten.or(tage.rechnung)) {
                        (true, Some(b)) => l.min(b),
                        _ if paid_before => l.min(belegdatum),
                        _ => l,
                    }),
                    // The payment before the supply decides also without an invoice (§ 13b Abs. 4
                    // Satz 2 UStG), not the month after it.
                    rechnung: if paid_before { Some(belegdatum) } else { tage.rechnung },
                    ..tage
                },
            },
        )?;
        // The cost of an asset: net, plus the Vorsteuer that is not deductible (§ 9b Abs. 1 EStG).
        let anlage: Option<(crate::anlage::Behandlung, String)> = match (&z.wirtschaftsgut, &gwg) {
            (Some(w), Some((jahr, g, wahl))) => {
                let ak = a.netto + if abziehbar { Betrag::ZERO } else { a.steuer };
                let art = match &w.art {
                    Some(s) => Some(
                        arten
                            .iter()
                            .find(|x| &x.schluessel == s)
                            .ok_or_else(|| art_fehlt(n, &arten, Some(s)))?,
                    ),
                    None => None,
                };
                // The limits on the Nettowert (R 9b Abs. 2 Satz 1 und 2 EStR): without a rate the
                // line holds the tax the invoice shows; unknown and deciding, it is asked.
                let kosten = crate::anlage::Kosten {
                    nettowert: a.netto,
                    anschaffungskosten: ak,
                };
                let kosten = match (regel.satz, w.invoice_tax) {
                    (Some(_), Some(_)) => {
                        return Err(validation(
                            format!("line {n}: invoice_tax is for a line without a rate; this line has its tax"),
                            format!(
                                "Zeile {n}: Die ausgewiesene Steuer gibt es nur bei einer Zeile ohne Steuersatz; diese Zeile hat ihre Steuer."
                            ),
                        ));
                    }
                    (Some(_), None) => kosten,
                    (None, s) => crate::anlage::ohne_satz(kosten, s, crate::anlage::hoechster_satz(&plan), art, g)
                        .map_err(|e| crate::anlage::steuerangabe_fehler(Some(n), "wirtschaftsgut.invoice_tax", e))?,
                };
                if !w.selbstaendig_nutzbar && kosten.nettowert > g.aufwand {
                    // A part of another asset: its nachträgliche Anschaffungskosten (kb anlagenverzeichnis-und-afa.md).
                    let (konto, id, rest) = teil_von(ctx, n, w, anschaffung).await?;
                    nachtraege.push((id, ak, rest));
                    Some((crate::anlage::Behandlung::Anlage, konto))
                } else {
                    let b = match art {
                        Some(x) => crate::anlage::einordnen_art(x, kosten, *wahl, g),
                        None => crate::anlage::einordnen(kosten, *wahl, g),
                    };
                    match b {
                        Ok(crate::anlage::Behandlung::Anlage) => {
                            let x = art.ok_or_else(|| art_fehlt(n, &arten, None))?;
                            Some((crate::anlage::Behandlung::Anlage, plan.konto_der_regel(&x.konto)?))
                        }
                        Ok(crate::anlage::Behandlung::Aufwand) => None,
                        Ok(b) => Some((b, plan.konto_der_regel(b.konten().map(|k| k.0).unwrap_or("0690"))?)),
                        Err(_) => {
                            gwg_frage = Some(*jahr);
                            None
                        }
                    }
                }
            }
            _ => None,
        };
        teile.push(Teil {
            schluessel: key.clone(),
            ist_brutto,
            getippt: steuer_getippt.is_some(),
            betrag,
            a,
        });
        zusatz.push((n, z.clone(), regel.clone(), empfaenger, mb, anlage));
    }
    if ohne_rechnung {
        journal::warnen_ohne_rechnung(ctx);
    }
    journal::je_rechnung(&plan, &mut teile)?;
    for (a, (n, z, regel, empfaenger, mb, anlage)) in teile.into_iter().map(|t| t.a).zip(zusatz) {
        // Consistency of what was typed: net, tax and gross against each other and the rate.
        if let Some(satz) = regel.satz {
            let soll_steuer = regeln::steuer_aus_netto(a.netto, satz);
            if z.steuer.is_some_and(|s| s != soll_steuer) {
                unstimmig(
                    ctx,
                    format!(
                        "line {n}: the tax {} does not fit {}% of {} ({soll_steuer})",
                        a.steuer,
                        satz_text(Some(satz)),
                        a.netto
                    ),
                    format!(
                        "Zeile {n}: Die Steuer {} passt nicht zu {} % von {} ({}).",
                        DE.eur(a.steuer),
                        satz_text(Some(satz)),
                        DE.eur(a.netto),
                        DE.eur(soll_steuer)
                    ),
                );
            }
        }
        let zeile_brutto = if empfaenger { a.netto } else { a.netto + a.steuer };
        if let (Some(_), Some(b)) = (z.netto, z.brutto)
            && b != zeile_brutto
        {
            unstimmig(
                ctx,
                format!(
                    "line {n}: net {} and tax {} make {zeile_brutto}, not the gross {b}",
                    a.netto, a.steuer
                ),
                format!(
                    "Zeile {n}: Netto {} und Steuer {} ergeben {}, nicht brutto {}.",
                    DE.eur(a.netto),
                    DE.eur(a.steuer),
                    DE.eur(zeile_brutto),
                    DE.eur(b)
                ),
            );
        }
        brutto_summe += zeile_brutto;
        let mut a = a;
        if z.kategorie.as_deref() == Some("bewirtung") {
            let name_missing = match e.beleg_id.filter(|_| e.auf_berichtigung_warten) {
                Some(b) => {
                    crate::reading::tip_recipient_answer(ctx, b).await?.as_deref()
                        == Some(crate::reading::NAME_NOT_ON_INVOICE)
                }
                None => false,
            };
            bewirtung_aufteilen(&e, &mut a.zeilen, plan.konto_der_regel("6644")?, name_missing)?;
        }
        begrenzt_pruefen(&e, z.kategorie.as_deref())?;
        if z.kategorie.as_deref() == Some("geschenk") {
            geschenk_vorsteuer(
                ctx,
                &e,
                betrieb,
                &plan,
                d.leistungsdatum.unwrap_or(belegdatum),
                &mut a.zeilen,
            )
            .await?;
        }
        if let Some((_, konto)) = anlage {
            // kb hardware-gwg-nutzungsdauer.md, "Konten und Buchung": the stock Konto of the treatment;
            // an activated asset the Konto of its kind (anlagenverzeichnis-und-afa.md).
            for x in &mut a.zeilen {
                if matches!(x.rolle, Some(journal::Rolle::Basis | journal::Rolle::NichtAbziehbar)) {
                    x.konto = konto.clone();
                }
            }
        }
        if let (Some(m), Some(eingabe)) = (mb, z.mitbenutzung.as_ref()) {
            // The private share of a Personengesellschaft goes to the Gesellschafter's Konto (kb
            // "Personengesellschaft"); of an Einzelunternehmer to Privatentnahmen allgemein.
            let entnahme = match crate::gesellschafter::privatkonto(ctx, eingabe.gesellschafter_id, false).await? {
                Some(k) => k,
                None => plan.konto_der_regel("2101")?,
            };
            if let crate::ausgaben::Mitbenutzung::Ganz(privat) = m {
                let w = wertabgabe_pruefen(
                    n,
                    eingabe,
                    z.wirtschaftsgut.as_ref(),
                    &arten,
                    grenze_wa.as_deref().unwrap_or_default(),
                    regel.satz,
                    a.netto,
                    privat,
                    d.leistungsdatum.unwrap_or(belegdatum),
                )?;
                let gegen = wertabgabe_konto(ctx, &plan, betrieb, eingabe.gesellschafter_id).await?;
                let satz = regel.satz.unwrap_or_default();
                wertabgaben.push((
                    e.text
                        .clone()
                        .or(d.aussteller.clone())
                        .unwrap_or_else(|| "Gegenstand".into()),
                    w,
                    satz,
                    gegen,
                    eingabe.gesellschafter_id,
                ));
            }
            mitbenutzung_aufteilen(&mut a.zeilen, m, entnahme);
        }
        zeilen.extend(a.zeilen);
    }
    // Not more than an amount limit saw: what a program, a Regel or an Agent sends is what it books
    // (a cent of rounding per line aside).
    if !matches!(
        ctx.actor,
        decuma_commands::Actor::Human { .. } | decuma_commands::Actor::System { .. }
    ) && let Some(x) = entschieden
        && brutto_summe.abs() > x + Betrag::new(d.zeilen.len() as i64, 2)
    {
        return Err(validation(
            format!("the capture books {brutto_summe} gross, its payload says {x}"),
            format!(
                "Die Erfassung bucht {} brutto, angegeben sind {}.",
                DE.eur(brutto_summe),
                DE.eur(x)
            ),
        )
        .next("Give the amounts as the Beleg states them.")
        .next_de("Gib die Beträge an, wie sie auf dem Beleg stehen."));
    }
    if e.auf_berichtigung_warten {
        for z in &mut zeilen {
            z.meldedatum = None;
        }
    }
    // A correction booked in part (up to the open rest, gutschrift::correction_proposal) keeps
    // the gross of the document.
    let teil_einer_korrektur = e.erstattung && d.belegart == Some(Belegart::CreditNote);
    if let Some(b) = d.brutto
        && b != brutto_summe
        && !(teil_einer_korrektur && b > brutto_summe)
    {
        unstimmig(
            ctx,
            format!("the lines make {brutto_summe} gross, the Beleg says {b}"),
            format!(
                "Die Zeilen ergeben {} brutto, der Beleg nennt {}.",
                DE.eur(brutto_summe),
                DE.eur(b)
            ),
        );
    }
    // A supplier's Endrechnung and the own Anzahlungen to the supplier (kb anzahlung-und-
    // schlussrechnung-sonderfaelle.md, Abschnitt 5, Regel 2 to 5).
    let mut anzahlung_frage: Option<Vec<crate::anzahlung::Geleistet>> = None;
    if richtung.as_deref() == Some("ausgabe") && e.prepayment_for.is_none() && !e.erstattung {
        // Paid before, the invoice to follow: captured into its case, never as a second expense (kb "Ausgabe bezahlt,
        // Rechnung folgt", 2).
        if vorab.is_none()
            && korrektur_von.is_none()
            && !e.not_paid_before
            && let Some(f) = crate::anzahlung::follows_candidate(ctx, d.aussteller.as_deref(), brutto_summe).await?
        {
            return Err(validation(
                format!("a payment of {} on {} is booked already as an expense whose invoice follows: is this its invoice?", f.betrag, f.datum),
                format!("Eine Zahlung über {} vom {} ist schon als Ausgabe gebucht, deren Rechnung folgt: Ist das ihre Rechnung?", DE.eur(f.betrag), DE.tag(f.datum)),
            )
            .next("If it is, capture it into that case (retry_payload, case_id); if not, capture it with not_paid_before: true.")
            .next_de("Wenn ja, erfasse sie in diesem Vorgang; wenn nicht, erfasse sie als eigene Ausgabe.")
            .retry(serde_json::json!({ "case_id": f.vorgang })));
        }
        let offen =
            crate::anzahlung::geleistete(ctx, d.aussteller.as_deref(), e.geschaeftspartner_id, korrektur_von).await?;
        let abgesetzt = e.deducted_on_invoice.unwrap_or_default();
        match &e.prepayments {
            None if !offen.is_empty() => anzahlung_frage = Some(offen),
            None if abgesetzt > Betrag::ZERO => {
                return Err(validation(
                    format!("the invoice deducts an Anzahlung of {abgesetzt} for which no payment to this supplier is recorded; no Vorsteuer is booked from it until the payment is linked"),
                    format!(
                        "Die Rechnung setzt eine Anzahlung von {} ab, zu der keine Zahlung an diesen Lieferanten erfasst ist. Die Vorsteuer wird nicht gebucht, bis die Zahlung zugeordnet ist; fehlt die Anzahlungsrechnung, zählt die Vorsteuer der Anzahlung erst mit ihr.",
                        DE.eur(abgesetzt)
                    ),
                )
                .next("Capture the supplier's Anzahlungsrechnung (prepayment_for) and link its payment, then this invoice with prepayments.")
                .next_de("Erfasse die Anzahlungsrechnung des Lieferanten und ordne ihre Zahlung zu, dann diese Rechnung mit der Anzahlung."));
            }
            None => {}
            Some(ids) => {
                let mut verknuepft = vec![];
                for id in ids {
                    let g = offen.iter().find(|g| g.buchung_id == *id).ok_or_else(|| {
                        validation(
                            "a linked Anzahlung is no open own Anzahlung to this supplier",
                            "Eine verknüpfte Anzahlung ist keine offene eigene Anzahlung an diesen Lieferanten.",
                        )
                        .next("Choose from the open Anzahlungen of this supplier.")
                        .next_de("Wähle aus den offenen Anzahlungen dieses Lieferanten.")
                    })?;
                    verknuepft.push(g.clone());
                }
                crate::anzahlung::endrechnung_verrechnen(&mut zeilen, &verknuepft)?;
                let summe: Betrag = verknuepft.iter().map(|g| g.brutto()).sum();
                if !summe.is_zero() && abgesetzt != summe {
                    let fordert = brutto_summe - abgesetzt;
                    ctx.warn(
                        "anzahlung_nicht_abgesetzt",
                        &format!(
                            "The invoice asks for {fordert}; after the Anzahlung {} is open.",
                            brutto_summe - summe
                        ),
                        &format!(
                            "Die Rechnung fordert {}; offen sind nach der Anzahlung {}.",
                            DE.eur(fordert),
                            DE.eur(brutto_summe - summe)
                        ),
                    );
                }
            }
        }
    }
    // Cash goes through the Kassenbuch of a Kasse (D-279): "bar" needs one.
    let kasse_bar = match e.bezahlt {
        Some(Bezahlt::Bar) => Some(crate::kasse::fuer_bar(ctx, bank.as_ref().map(|(k, _)| k.as_str())).await?),
        _ => None,
    };
    let ausgabe = richtung.as_deref() == Some("ausgabe");
    let gegenkonto = match e.bezahlt {
        None | Some(Bezahlt::NochOffen | Bezahlt::CreditCard) => {
            plan.konto_der_rolle(if ausgabe { "verbindlichkeiten" } else { "forderungen" })?
        }
        Some(Bezahlt::Bank | Bezahlt::Card) => match &bank {
            Some((k, _)) => k.clone(),
            None => plan.konto_der_rolle("bank")?,
        },
        Some(Bezahlt::Bar) => match &kasse_bar {
            Some(k) => k.konto.clone(),
            None => plan.konto_der_rolle("kasse")?,
        },
        Some(Bezahlt::PrivatAusgelegt) => {
            if !ausgabe {
                return Err(validation(
                    "revenue is not paid out privately; choose noch_offen, bank or bar",
                    "Eine Einnahme wird nicht privat ausgelegt; wähle noch offen, Bank oder bar.",
                ));
            }
            // kb buchfuehrung/zahlungsstand-eines-belegs.md: a Gesellschafter of a GmbH is owed the
            // refund (SKR04 3510); the Einzelunternehmer makes a Privateinlage (2181); the
            // Gesellschafter of a Personengesellschaft an Einlage on their own Konto (verdict 11).
            match crate::gesellschafter::auslage(ctx, e.gesellschafter_id, e.erstattet).await? {
                Some(k) => k,
                None => {
                    let rolle = crate::zahlung::privat_rolle(ctx).await?;
                    plan.konto_der_rolle(rolle)?
                }
            }
        }
    };
    if e.bezahlt.is_none() {
        ctx.warn(
            "counter_konto_missing",
            "\"Wie bezahlt?\" was not answered; booked as noch offen (Verbindlichkeiten or Forderungen).",
            "„Wie bezahlt?“ fehlt; gebucht als noch offen (Verbindlichkeiten oder Forderungen).",
        );
    }
    // Istversteuerung: revenue paid at once is due with its date (Abschnitt 13.6 Abs. 1 UStAE: the
    // receipt decides); the lines whose tax the Unternehmer owes are posted as paid (ADR 0028).
    let sofort = matches!(e.bezahlt, Some(Bezahlt::Bank | Bezahlt::Card | Bezahlt::Bar));
    if sofort && !ausgabe && !e.erstattung && d.leistungsdatum.is_some_and(|l| l > belegdatum) {
        ctx.warn(
            "payment_before_supply",
            "Received before the performance: the tax arises with the receipt already (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG); book this payment by hand (buchung.post). That depends on your case. Decuma does not decide it.",
            "Vor der Leistung vereinnahmt: die Steuer entsteht schon mit der Vereinnahmung (§ 13 Abs. 1 Nr. 1 Buchst. a Satz 4 UStG); buche diese Zahlung von Hand. Das hängt von deinem Fall ab. Decuma entscheidet das nicht.",
        );
    }
    if status.ist && sofort && !ausgabe {
        bei_zahlung(&plan, &mut zeilen, belegdatum);
    }
    // A customer's self-billing credit note showing more tax than owed (kb skonto-anzahlung-
    // forderungsausfall.md, "Erhaltene Gutschrift", Nummer 5): the excess in Kennzahl 69 on the
    // day of its issue (§ 13 Abs. 1 Nr. 3 UStG), or the objection.
    if let (Some(f), false) = (&gutschrift, ausgabe) {
        let owed = zeilen
            .iter()
            .filter(|z| z.rolle == Some(journal::Rolle::Steuer))
            .map(|z| z.betrag)
            .sum();
        if let Some(mehr) =
            crate::gutschrift::excess_at_capture(ctx, f, owed, status_einnahme.kleinunternehmer, e.self_billing_tax)?
        {
            let a = journal::ableiten(
                &plan,
                &Basis {
                    konto: String::new(),
                    seite: Seite::Haben,
                    betrag: mehr,
                    ist_brutto: false,
                    steuer: None,
                    schluessel: "UST_14C".into(),
                    vorsteuer_abziehbar: false,
                    kostenstelle_id: None,
                },
                &Tage {
                    rechnung: Some(belegdatum),
                    ..tage
                },
            )?;
            zeilen.extend(a.zeilen);
            // The Entgelt is the total less the tax owed, so the receivable stays the total: the
            // excess is no revenue, a line without key on the revenue Konto takes it out (no
            // Kennzahl). ponytail: one Konto, the first base line's.
            let erloes = zeilen
                .iter()
                .find(|z| z.rolle == Some(journal::Rolle::Basis))
                .map(|z| z.konto.clone())
                .ok_or_else(|| crate::internal("credit note without base line"))?;
            zeilen.push(Line {
                konto: erloes,
                seite: Seite::Soll,
                betrag: mehr,
                steuerschluessel: None,
                steuerschluessel_ab: None,
                rolle: None,
                meldedatum: None,
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: None,
            });
        }
    }
    let s = journal::saldo(&zeilen);
    let (seite, betrag) = if s > Betrag::ZERO {
        (Seite::Haben, s)
    } else {
        (Seite::Soll, -s)
    };
    zeilen.push(Line {
        konto: gegenkonto.clone(),
        seite,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    });

    // The Vorgang and the Beleg.
    let (beleg, vorgang) = match (&e.beleg_id, &e.eigenbeleg) {
        (Some(b), _) => {
            let v: Option<Option<Uuid>> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
                .bind(b)
                .fetch_optional(ctx.db())
                .await?;
            let v = v.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?;
            let vorgang = match e.vorgang_id.or(v) {
                Some(x) => x,
                None => eingang::vorgang_anlegen(ctx, betrieb).await?,
            };
            (*b, vorgang)
        }
        (None, Some(eb)) => {
            let vorgang = match e.vorgang_id {
                Some(x) => x,
                None => eingang::vorgang_anlegen(ctx, betrieb).await?,
            };
            let b = journal::eigenbeleg_anlegen(ctx, eb, belegdatum, brutto_summe, Some(vorgang)).await?;
            (b, vorgang)
        }
        (None, None) => unreachable!("checked above"),
    };
    let zustand: Option<String> = sqlx::query_scalar("select zustand from vorgang where id = $1")
        .bind(vorgang)
        .fetch_optional(ctx.db())
        .await?;
    match zustand.as_deref() {
        None => return Err(not_found("Vorgang", "Diesen Vorgang")),
        Some("gebucht" | "erledigt_ohne_buchung") => {
            return Err(Error::new(Code::Conflict, "this Vorgang is booked or closed already")
                .de("Dieser Vorgang ist schon gebucht oder erledigt.")
                .next("Correct the Buchung with buchung.correct, or the Belegdaten with beleg_data.correct.")
                .next_de("Korrigiere die Buchung oder die Belegdaten."));
        }
        _ => {}
    }
    e.beleg_id = Some(beleg);
    e.eigenbeleg = None;
    e.vorgang_id = Some(vorgang);
    // The Belegdaten keep the amounts in the Beleg's own currency.
    let mut felder = e.belegdaten.felder();
    // What a capture cannot state stays from the record before it: a credit note's reference and
    // its type code (gutschrift::lage reads them again).
    if let Some(vor) = eingang::verlauf(ctx, beleg).await?.into_iter().next() {
        keep_printed(&mut felder, &vor.felder);
        keep_periods(&mut felder, &vor.felder);
        felder.corrects_invoice_number = vor.felder.corrects_invoice_number;
        felder.invoice_type_code = vor.felder.invoice_type_code;
        if e.belegdaten.positions.is_none() {
            felder.positions = vor.felder.positions;
        }
    }
    ust_idnr_format(ctx, &felder).await?;
    // The check of the invoice requirements for Vorsteuer from an invoice (Books 4).
    let vorsteuer_aus_rechnung = zeilen.iter().any(|z| {
        z.rolle == Some(journal::Rolle::Vorsteuer) && matches!(z.steuerschluessel.as_deref(), Some("VST_19" | "VST_7"))
    });
    if vorsteuer_aus_rechnung {
        if crate::rechnungspruefung::keine_rechnung(d.belegart) {
            return Err(validation(
                "this document is no invoice; Vorsteuer needs an invoice (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG)",
                "Dieses Dokument ist keine Rechnung; Vorsteuer setzt eine Rechnung voraus (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG).",
            )
            .next("Book it without Vorsteuer (VST_KEINE), or ask the supplier for the invoice.")
            .next_de("Buche ohne Vorsteuer (VST_KEINE) oder fordere die Rechnung beim Lieferanten an."));
        }
        let grenze = crate::rechnungspruefung::kleinbetrag_grenze(ctx, d.leistungsdatum.unwrap_or(belegdatum)).await?;
        if let Some((en, de)) =
            crate::rechnungspruefung::warnung(&crate::rechnungspruefung::pruefen(&felder, brutto_summe, grenze))
        {
            ctx.warn("invoice_detail_missing", &en, &de);
        }
        if let Some((en, de)) = crate::rechnungspruefung::kleinbetrag_ueberschritten(d.belegart, brutto_summe, grenze) {
            ctx.warn("small_amount_exceeded", &en, &de);
        }
    }
    if beleg_ist_eigen(ctx, beleg).await? {
        felder.belegart = Some(Feld {
            wert: Belegart::Eigenbeleg,
            zustand: Zustand::Gelesen,
        });
    }
    let begruendung = ctx.begruendung().map(str::to_owned);
    let belegdaten_id = match belegdaten_id {
        Some(id) => id,
        None => eingang::belegdaten_schreiben(ctx, beleg, "person", &felder, begruendung.as_deref()).await?,
    };
    abweichung_vom_gelesenen(ctx, beleg, &felder, brutto_summe).await?;

    // A duplicate by content is never booked: it becomes the Rückfrage, unless it was answered.
    let beantwortet: bool = sqlx::query_scalar(
        "select exists(select 1 from rueckfrage where vorgang_id = $1 and art = 'dublette_inhalt' and antwort = 'nicht_derselbe')",
    )
    .bind(vorgang)
    .fetch_one(ctx.db())
    .await?;
    if !beantwortet
        && korrektur_von.is_none()
        && let Some(andere) = eingang::inhaltsdublette(ctx, beleg, &felder).await?
    {
        let satz = eingang::satz(d.aussteller.as_deref(), Some(brutto_summe), None);
        sqlx::query("update vorgang set vorschlag = $2 where id = $1")
            .bind(vorgang)
            .bind(json(&Vorschlag {
                herkunft: vec![],
                belegdaten_id: None,
                satz,
                grund: None,
                erfassung: e.clone(),
            })?)
            .execute(ctx.db())
            .await?;
        let r = eingang::rueckfrage_dublette(ctx, vorgang, andere).await?;
        return Ok(Erfasst {
            buchung_id: None,
            nummer: None,
            vorgang_id: vorgang,
            beleg_id: beleg,
            belegdaten_id,
            rueckfrage_id: Some(r),
        });
    }

    if let Some(offen) = anzahlung_frage {
        let liste: Vec<String> = offen
            .iter()
            .map(|g| format!("{} ({})", DE.eur(g.brutto()), g.nummer))
            .collect();
        let liste = liste.join(", ");
        sqlx::query("update vorgang set vorschlag = $2 where id = $1")
            .bind(vorgang)
            .bind(json(&Vorschlag {
                satz: format!("{}, {brutto_summe} brutto", d.aussteller.as_deref().unwrap_or("Beleg")),
                grund: None,
                erfassung: e.clone(),
                herkunft: vec![],
                belegdaten_id: None,
            })?)
            .execute(ctx.db())
            .await?;
        let r = eingang::rueckfrage_anlegen(
            ctx,
            vorgang,
            crate::anzahlung::ZUGEHOERIG,
            &["anzahlung_gehoert_dazu", "anzahlung_gehoert_nicht_dazu"],
            serde_json::json!({
                "frage_de": format!("Gehört die Anzahlung über {liste} an diesen Lieferanten zu dieser Rechnung?"),
                "frage_en": format!("Does the Anzahlung of {liste} to this supplier belong to this invoice?"),
                "kandidaten": offen.iter().map(|g| g.buchung_id).collect::<Vec<_>>(),
            }),
        )
        .await?;
        return Ok(Erfasst {
            buchung_id: None,
            nummer: None,
            vorgang_id: vorgang,
            beleg_id: beleg,
            belegdaten_id,
            rueckfrage_id: Some(r),
        });
    }
    if vorsteuer_aus_rechnung {
        use crate::rechnungspruefung::EmpfaengerBefund as B;
        let wer = d.empfaenger.clone().unwrap_or_default();
        match befund {
            B::AnschriftWeichtAb => ctx.warn(
                "recipient_inexact",
                &format!("The address of the recipient \"{wer}\" differs from yours; the invoice still names you, Vorsteuer is taken."),
                &format!("Die Anschrift des Empfängers „{wer}“ weicht von deiner ab; die Rechnung nennt dich trotzdem, die Vorsteuer wird abgezogen."),
            ),
            B::NameUngenau => ctx.warn(
                "recipient_inexact",
                &format!("The name of the recipient \"{wer}\" is incomplete; at your address it names you, Vorsteuer is taken."),
                &format!("Der Name des Empfängers „{wer}“ ist unvollständig; mit deiner Anschrift nennt er dich, die Vorsteuer wird abgezogen."),
            ),
            B::OwnNumber => ctx.warn(
                "recipient_inexact",
                &format!("The invoice names \"{wer}\" beside your own number; it still names you, Vorsteuer is taken. Ask the issuer to correct the name."),
                &format!("Die Rechnung nennt „{wer}“ mit deiner eigenen Nummer; sie nennt dich trotzdem, die Vorsteuer wird abgezogen. Lass den Namen vom Aussteller berichtigen."),
            ),
            _ => {}
        }
    }
    // First who owes the tax, then the recipient (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md,
    // "Falscher oder ungenauer Rechnungsempfänger").
    if vorsteuer_aus_rechnung
        && befund.asks()
        && empfaenger_antwort.is_none()
        && crate::rechnungspruefung::ausland_moeglich(&felder)
        && let Some(r) = aussteller_pruefen(ctx, &e, &d, &felder, vorgang, beleg, belegdatum, brutto_summe).await?
    {
        return Ok(Erfasst {
            buchung_id: None,
            nummer: None,
            vorgang_id: vorgang,
            beleg_id: beleg,
            belegdaten_id,
            rueckfrage_id: Some(r),
        });
    }
    let expense = richtung.as_deref() == Some("ausgabe");
    if expense && e.eigenbeleg.is_none() {
        use crate::rechnungspruefung::{self as rp, EmpfaengerAntwort as A, RecipientAsk};
        let wer = d.empfaenger.clone().unwrap_or_default();
        let grenze = rp::kleinbetrag_grenze(ctx, d.leistungsdatum.unwrap_or(belegdatum)).await?;
        let ask = rp::recipient_ask(
            &felder,
            Some(brutto_summe),
            grenze,
            !vorsteuer_aus_rechnung,
            false,
            d.empfaenger.as_deref(),
            &own,
        );
        match empfaenger_antwort {
            None => {
                if let RecipientAsk::Ask(q) = ask {
                    sqlx::query("update vorgang set vorschlag = $2 where id = $1")
                        .bind(vorgang)
                        .bind(json(&Vorschlag {
                            herkunft: vec![],
                            belegdaten_id: None,
                            grund: None,
                            satz: eingang::satz(d.aussteller.as_deref(), Some(brutto_summe), None),
                            erfassung: e.clone(),
                        })?)
                        .execute(ctx.db())
                        .await?;
                    let r = rp::open_recipient_question(ctx, vorgang, Some(beleg), d.empfaenger.as_deref(), q).await?;
                    return Ok(Erfasst {
                        buchung_id: None,
                        nummer: None,
                        vorgang_id: vorgang,
                        beleg_id: beleg,
                        belegdaten_id,
                        rueckfrage_id: Some(r),
                    });
                }
            }
            Some(A::ForUs) => {}
            Some(A::WirSindGemeint) => ctx.warn(
                "empfaenger_weicht_ab",
                &format!("The invoice names \"{wer}\" as recipient; you answered that you are meant. Vorsteuer is taken."),
                &format!("Die Rechnung nennt „{wer}“ als Empfänger; du hast geantwortet, dass du gemeint bist. Die Vorsteuer wird abgezogen."),
            ),
            Some(A::FuerUnsAndererEmpfaenger) => ctx.warn(
                "empfaenger_weicht_ab",
                &format!("The invoice is made out to \"{wer}\": booked without Vorsteuer. Request a corrected invoice from the issuer; when it arrives, record it (beleg_data.correct)."),
                &format!("Die Rechnung ist auf „{wer}“ ausgestellt: ohne Vorsteuer gebucht. Fordere beim Aussteller eine berichtigte Rechnung an."),
            ),
            Some(A::NichtFuerUns) => {
                return Err(validation(
                    "the performance was not for this business: no Beleg of the business, nothing is booked",
                    "Die Leistung war nicht für diesen Betrieb: kein Beleg des Betriebs, es wird nichts gebucht.",
                ));
            }
        }
    }

    if let Some(jahr) = gwg_frage {
        sqlx::query("update vorgang set vorschlag = $2 where id = $1")
            .bind(vorgang)
            .bind(json(&Vorschlag {
                herkunft: vec![],
                belegdaten_id: None,
                grund: None,
                satz: format!("{}, {brutto_summe} brutto", d.aussteller.as_deref().unwrap_or("Beleg")),
                erfassung: e.clone(),
            })?)
            .execute(ctx.db())
            .await?;
        let g = gwg.as_ref().map(|x| x.1).expect("limits read with the asset");
        let r = eingang::rueckfrage_anlegen(
            ctx,
            vorgang,
            GWG_RUECKFRAGE,
            &["sofortabzug", "sammelposten"],
            serde_json::json!({
                "frage_de": format!("Wirtschaftsgüter über {} bis {} netto: Sofortabzug (bis {}) oder Sammelposten für {jahr}? Die Wahl gilt für alle Wirtschaftsgüter des Jahres.", DE.eur(g.aufwand), DE.eur(g.sammelposten), DE.eur(g.gwg)),
                "frage_en": format!("Assets above {} up to {} net: immediate write-off (up to {}) or Sammelposten for {jahr}? The choice holds for every asset of the year.", g.aufwand, g.sammelposten, g.gwg),
                "betrieb_id": betrieb,
                "jahr": jahr,
            }),
        )
        .await?;
        return Ok(Erfasst {
            buchung_id: None,
            nummer: None,
            vorgang_id: vorgang,
            beleg_id: beleg,
            belegdaten_id,
            rueckfrage_id: Some(r),
        });
    }
    if vorsteuer_aus_rechnung
        && felder.belegart.as_ref().map(|x| x.wert) != Some(Belegart::Eigenbeleg)
        && let Some(r) = aussteller_pruefen(ctx, &e, &d, &felder, vorgang, beleg, belegdatum, brutto_summe).await?
    {
        return Ok(Erfasst {
            buchung_id: None,
            nummer: None,
            vorgang_id: vorgang,
            beleg_id: beleg,
            belegdaten_id,
            rueckfrage_id: Some(r),
        });
    }

    let text = e.text.clone().unwrap_or_else(|| {
        let mut t = d.aussteller.clone().unwrap_or_default();
        if let Some(n) = &d.rechnungsnummer {
            t = format!("{t} {n}");
        }
        if t.trim().is_empty() {
            satz_erster.clone().unwrap_or_default()
        } else {
            t.trim().to_string()
        }
    });
    let (buchung_id, nummer) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb,
            datum: belegdatum,
            text,
            zeilen,
            belege: vec![beleg],
            vorgang: Some(vorgang),
            storno_von: None,
            korrektur_von,
            erfassung: Some(json(&e)?),
        },
    )
    .await?;
    if let Some((b, day)) = setting_row {
        crate::rechnungsbesitz::record_by_setting(ctx, b, day).await?;
    }
    eingang::mark_booked(ctx, vorgang).await?;
    // The recipient was checked above: a question left would have stopped the booking.
    eingang::settle_questions(ctx, vorgang, true).await?;
    eingang::close_own_case(ctx, beleg, vorgang, &format!("Buchung {nummer}")).await?;
    // A supplier's correction left open reduces the open rest of the invoice it corrects (kb
    // skonto-anzahlung-forderungsausfall.md, "Erhaltene Gutschrift", Nummer 3).
    if e.erstattung && ausgabe && gegenkonto == plan.konto_der_rolle("verbindlichkeiten")? {
        let tag = e.refunded_on.unwrap_or(belegdatum);
        crate::gutschrift::reduce_original(ctx, beleg, buchung_id, brutto_summe, tag, &gegenkonto).await?;
    }
    for (text, w, satz, gegen, gesellschafter) in wertabgaben {
        sqlx::query(
            "insert into wertabgabe (mandant_id, id, betrieb_id, buchung_id, bezeichnung, netto, privat, satz, monate, erster_monat, gegenkonto, gesellschafter_id, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(betrieb)
        .bind(buchung_id)
        .bind(text)
        .bind(w.netto)
        .bind(w.privat)
        .bind(satz)
        .bind(w.monate as i32)
        .bind(w.erster_monat)
        .bind(gegen)
        .bind(gesellschafter)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        ctx.warn(
            "wertabgabe_geplant",
            &format!("The private use is an unentgeltliche Wertabgabe of {} per month from {} for {} months (wertabgabe.post books each month).", w.je_monat(), w.erster_monat.format("%Y-%m"), w.monate),
            &format!("Die private Nutzung ist eine unentgeltliche Wertabgabe von {} je Monat ab {} für {} Monate; sie wird je Monat gebucht.", DE.eur(w.je_monat()), DE.monat(w.erster_monat), w.monate),
        );
    }
    for (anlage, betrag, rest) in nachtraege {
        sqlx::query(
            "insert into anlage_nachtrag (mandant_id, id, anlage_id, buchung_id, datum, betrag, restnutzungsdauer, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(anlage)
        .bind(buchung_id)
        .bind(anschaffung)
        .bind(betrag)
        .bind(rest as i32)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    if e.auf_berichtigung_warten {
        crate::rechnungspruefung::warten(ctx, beleg, buchung_id, &felder, brutto_summe).await?;
    }
    // A capture "bar" from outside the Kassenbuch writes its entry; cash_book.enter writes its own.
    if let Some(k) = kasse_bar.as_ref().filter(|_| bank.is_none()) {
        let t: String = sqlx::query_scalar("select text from buchung where id = $1")
            .bind(buchung_id)
            .fetch_one(ctx.db())
            .await?;
        crate::kasse::nach_buchung(ctx, k, belegdatum, &t, Some(beleg), buchung_id).await?;
    }
    if let Some((k, betraege)) = umrechnung {
        crate::waehrung::eintragen(ctx, buchung_id, &k, betraege).await?;
        if k.quelle == "person" {
            ctx.warn(
                "exchange_rate_manual",
                &format!(
                    "Converted at the rate {} for {} {} entered by a person ({}).",
                    k.kurs, k.waehrung, k.monat, k.fundstelle
                ),
                &format!(
                    "Umgerechnet mit dem von Hand erfassten Kurs {} für {} im {} ({}).",
                    k.kurs.to_string().replace('.', ","),
                    k.waehrung,
                    format!("{}-01", k.monat)
                        .parse()
                        .map_or(k.monat.clone(), |m| DE.monat(m)),
                    k.fundstelle
                ),
            );
        }
    }
    // A capture paid at once is its own payment: for the Abgleich and the Gesamtumsatz.
    let weg = match e.bezahlt {
        Some(Bezahlt::Bank | Bezahlt::Card) => Some(Weg::Bank),
        Some(Bezahlt::Bar) => Some(Weg::Bar),
        Some(Bezahlt::PrivatAusgelegt) => Some(Weg::PrivatAusgelegt),
        _ => None,
    };
    if let Some(weg) = weg {
        let art = if ausgabe { Art::Verbindlichkeit } else { Art::Forderung };
        let b = if e.erstattung { -betrag } else { betrag };
        let bankkonto = bank.as_ref().and_then(|(_, b)| *b);
        zahlung::zahlung_eintragen(
            ctx,
            buchung_id,
            buchung_id,
            art,
            b,
            belegdatum,
            weg,
            &gegenkonto,
            bankkonto,
        )
        .await?;
        if !ausgabe && !e.erstattung {
            crate::kleinunternehmer::nach_zahlung(ctx, buchung_id, belegdatum).await?;
        }
    }
    if let Some(alt) = korrektur_von {
        // The old set-off goes; the payment is set off below with the corrected amount.
        if let Some(v) = &vorab {
            let set_off: Vec<(Uuid, NaiveDate)> = sqlx::query_as(
                "select z.buchung_id, z.datum from zahlung z where z.posten_id = $1 and z.konto = $2 and z.buchung_id <> z.posten_id
                   and not exists (select 1 from buchung s where s.storno_von = z.buchung_id)",
            )
            .bind(alt)
            .bind(&v.konto)
            .fetch_all(ctx.db())
            .await?;
            for (b, tag) in set_off {
                journal::stornieren_zum(ctx, b, tag).await?;
            }
        }
        zahlung::nach_korrektur(ctx, alt, buchung_id).await?;
        zahlung::not_moved(ctx, &set_off_kept, nummer);
    }
    if let Some(v) = vorab {
        let p = zahlung::einer(ctx, buchung_id).await?;
        // An expense of the same books: taken off with the Buchung of the invoice.
        let tag = match v.kind {
            Some(_) => v.datum.max(d.rechnung_erhalten_am.unwrap_or(belegdatum)),
            None => v.datum.max(belegdatum),
        };
        zahlung::buchen(
            ctx,
            &[zahlung::Teil {
                posten: &p,
                betrag: v.betrag.min(p.rest),
            }],
            tag,
            Weg::Bank,
            &v.konto,
            None,
            vec![],
            vec![],
            match v.kind {
                Some(_) => format!("Anzahlung verrechnet mit {}", p.text),
                None => format!("Zahlung vor der Rechnung verrechnet mit {}", p.text),
            },
        )
        .await?;
        // Paid more than the invoice: the difference stays open (kb "Ausgabe bezahlt, Rechnung folgt", 3). A
        // correction's question (moved to this Buchung, journal::buchen) shows the current difference, or ends.
        let more = v.betrag - v.betrag.min(p.rest);
        let moved: Option<Uuid> = sqlx::query_scalar(
            "select vorgang_id from rueckfrage where zustand = 'offen' and bezug->>'over_payment_of' = $1",
        )
        .bind(buchung_id.to_string())
        .fetch_optional(ctx.db())
        .await?;
        let invoice = [&d.aussteller, &d.rechnungsnummer]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        let (en, de) = (
            format!("{more} more was paid than the invoice {invoice} asks. What is it?"),
            format!(
                "Es wurden {} mehr bezahlt, als die Rechnung {invoice} verlangt. Was ist es?",
                DE.eur(more)
            ),
        );
        // The same difference answered for a Buchung this one corrects is not asked again.
        let answered: bool = sqlx::query_scalar(
            "with recursive kette(id) as (select korrektur_von from buchung where id = $2 and korrektur_von is not null
               union select b.korrektur_von from buchung b join kette k on b.id = k.id where b.korrektur_von is not null)
             select exists(select 1 from rueckfrage where zustand = 'beantwortet' and bezug->>'frage_de' = $1
               and bezug->>'over_payment_of' in (select id::text from kette))",
        )
        .bind(&de)
        .bind(buchung_id)
        .fetch_one(ctx.db())
        .await?;
        let ask = v.kind.is_none() && more > Betrag::ZERO;
        if let Some(q) = moved {
            if ask {
                sqlx::query(
                    "update rueckfrage set bezug = bezug || jsonb_build_object('frage_en', $2::text, 'frage_de', $3::text)
                     where vorgang_id = $1 and zustand = 'offen'",
                )
                .bind(q)
                .bind(&en)
                .bind(&de)
                .execute(ctx.db())
                .await?;
            } else {
                eingang::erledigen(ctx, q, "sonstiges", Some(&format!("Korrektur, Buchung {nummer}"))).await?;
            }
        } else if ask && !answered {
            let question = eingang::vorgang_anlegen(ctx, betrieb).await?;
            crate::reading::ask(
                ctx,
                question,
                (&en, &de),
                &[
                    (
                        "further_invoice",
                        "Another invoice follows",
                        "Eine weitere Rechnung folgt",
                    ),
                    ("credit", "A credit with the supplier", "Ein Guthaben beim Lieferanten"),
                    ("other", "Something else", "Etwas anderes"),
                ],
                None,
            )
            .await?;
            sqlx::query("update rueckfrage set bezug = bezug || jsonb_build_object('over_payment_of', $2::text) where vorgang_id = $1")
                .bind(question)
                .bind(buchung_id.to_string())
                .execute(ctx.db())
                .await?;
        }
    }
    if e.beleg_id.is_some() {
        ersetzt_original(ctx, beleg, buchung_id).await?;
    }
    if let Some(g) = e.geschaeftspartner_id {
        crate::partner::einer(ctx, g).await?;
        sqlx::query("insert into buchung_partner (mandant_id, buchung_id, geschaeftspartner_id) values ($1, $2, $3)")
            .bind(ctx.target.id())
            .bind(buchung_id)
            .bind(g)
            .execute(ctx.db())
            .await?;
    }
    Ok(Erfasst {
        buchung_id: Some(buchung_id),
        nummer: Some(nummer),
        vorgang_id: vorgang,
        beleg_id: beleg,
        belegdaten_id,
        rueckfrage_id: None,
    })
}

/// The issuer's seat and the e-invoice format before German tax from an invoice is taken as
/// Vorsteuer (#124). The seat: the Geschäftspartner's, else the answer to `lieferant_sitz`, else
/// at home unless the invoice shows signs of an issuer abroad, which raise the Rückfrage (its id is
/// returned). An issuer abroad is refused: German tax shown by him is no Vorsteuer and the recipient
/// owes the tax (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rückfragen bei einer
/// Rechnung aus dem Ausland"). An issuer at home who had to send an e-invoice and did not: refused
/// unless the person waits for the e-invoice or names the way of Rn. 58 or 59 (kb
/// accounting/e-rechnung.md, "Vorsteuerabzug bei falschem Format").
#[allow(clippy::too_many_arguments)]
async fn aussteller_pruefen(
    ctx: &mut Ctx,
    e: &Erfassung,
    d: &BelegdatenEingabe,
    felder: &Felder,
    vorgang: Uuid,
    beleg: Uuid,
    belegdatum: NaiveDate,
    brutto: Betrag,
) -> Result<Option<Uuid>, Error> {
    use crate::partner::Sitz;
    use crate::rechnungspruefung::{self as rp, Formbefund, SitzAntwort};
    let partner: Option<String> = match e.geschaeftspartner_id {
        Some(g) => {
            sqlx::query_scalar("select sitz from geschaeftspartner where id = $1")
                .bind(g)
                .fetch_optional(ctx.db())
                .await?
        }
        None => None,
    };
    // The answer that the issuer owes the German tax shown (a warehouse or an establishment at
    // home) to the question on who owes it (kategorie_vorschlag::steuerschuld_fragen).
    let im_inland = crate::kategorie_vorschlag::issuer_owes_confirmed(ctx, beleg).await?;
    let sitz = match partner.as_deref() {
        Some("eu") => Sitz::Eu,
        Some("drittland") => Sitz::Drittland,
        Some(_) => Sitz::Inland,
        None if im_inland => Sitz::Inland,
        None => match antwort(ctx, vorgang, rp::SITZ_RUECKFRAGE)
            .await?
            .as_deref()
            .and_then(SitzAntwort::aus)
        {
            Some(SitzAntwort::Inland) => Sitz::Inland,
            Some(SitzAntwort::Eu) => Sitz::Eu,
            Some(SitzAntwort::Drittland) => Sitz::Drittland,
            None if rp::ausland_moeglich(felder) => {
                let wer = d.aussteller.clone().unwrap_or_else(|| "der Aussteller".into());
                sqlx::query("update vorgang set vorschlag = $2 where id = $1")
                    .bind(vorgang)
                    .bind(json(&Vorschlag {
                        herkunft: vec![],
                        belegdaten_id: None,
                        grund: None,
                        satz: format!("{}, {brutto} brutto", d.aussteller.as_deref().unwrap_or("Beleg")),
                        erfassung: e.clone(),
                    })?)
                    .execute(ctx.db())
                    .await?;
                let r = eingang::rueckfrage_anlegen(
                    ctx,
                    vorgang,
                    rp::SITZ_RUECKFRAGE,
                    &SitzAntwort::CODES,
                    serde_json::json!({
                        "frage_de": format!("Die Rechnung weist deutsche Umsatzsteuer aus, könnte aber aus dem Ausland kommen. Wo ist {wer} für diese Leistung ansässig?"),
                        "frage_en": format!("The invoice shows German tax but may come from abroad. Where is {wer} established for this service?"),
                    }),
                )
                .await?;
                return Ok(Some(r));
            }
            None => Sitz::Inland,
        },
    };
    if sitz != Sitz::Inland {
        let (wo, wo_de) = if sitz == Sitz::Eu {
            ("another member state", "in einem anderen EU-Staat")
        } else {
            ("a third country", "außerhalb der EU")
        };
        return Err(validation(
            format!("the issuer sits in {wo}: German tax on its invoice is no Vorsteuer (§ 15 Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt 15.2 Abs. 1 Satz 2 UStAE); you owe the tax as the recipient (§ 13b UStG)"),
            format!("Der Aussteller ist {wo_de} ansässig: Deutsche Steuer auf seiner Rechnung ist keine Vorsteuer (§ 15 Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt 15.2 Abs. 1 Satz 2 UStAE); die Steuer schuldest du als Leistungsempfänger (§ 13b UStG)."),
        )
        .next(format!("Choose the Kategorie for a service from {wo}; if the invoice shows German tax, ask the issuer for an invoice without it."))
        .next_de(format!("Wähle die Kategorie für eine Leistung von {wo_de}; weist die Rechnung deutsche Steuer aus, fordere eine Rechnung ohne sie an.")));
    }
    if e.auf_berichtigung_warten {
        return Ok(None);
    }
    let strukturiert: bool =
        sqlx::query_scalar("select exists(select 1 from belegdaten where beleg_id = $1 and quelle = 'struktur')")
            .bind(beleg)
            .fetch_one(ctx.db())
            .await?;
    let u = crate::rechnung::uebergang(ctx, belegdatum).await?;
    let leistung = d.leistungsdatum.unwrap_or(belegdatum);
    let jahr = chrono::Datelike::year(&leistung);
    match (
        rp::format_befund(&u, true, d.belegart, strukturiert, leistung, belegdatum, brutto),
        e.e_rechnung_weg,
    ) {
        (Formbefund::Pflicht, None) => Err(validation(
            format!("this invoice is no e-invoice although the issuer had to send one (service of {jahr}, § 14 Abs. 2 Satz 2 Nr. 1, § 27 Abs. 38 UStG); in principle it gives no Vorsteuer (BMF of 15.10.2024, Rn. 56)"),
            format!("Diese Rechnung ist keine E-Rechnung, obwohl der Aussteller eine schicken musste (Leistung aus {jahr}, § 14 Abs. 2 Satz 2 Nr. 1, § 27 Abs. 38 UStG); dem Grunde nach gibt sie keinen Vorsteuerabzug (BMF vom 15.10.2024, Rn. 56)."),
        )
        .next("Request the e-invoice and book with auf_berichtigung_warten until it arrives, book without Vorsteuer, or name the way: e_rechnung_weg objektiver_nachweis (Rn. 58) or uebergangsregel_angenommen (Rn. 59).")
        .next_de("Fordere die E-Rechnung an und buche bis dahin mit „auf berichtigte Rechnung warten“, buche ohne Vorsteuer, oder gib an, dass die Voraussetzungen des Abzugs anders nachgewiesen sind oder du von einer Übergangsregel des Ausstellers ausgehen konntest.")),
        (Formbefund::Pflicht, Some(w)) => {
            let (en, de) = match w {
                rp::FormWeg::ObjektiverNachweis => (
                    "the material conditions are proven otherwise (BMF of 15.10.2024, Rn. 58)",
                    "die Voraussetzungen des Abzugs sind anders nachgewiesen (BMF vom 15.10.2024, Rn. 58)",
                ),
                rp::FormWeg::UebergangsregelAngenommen => (
                    "you could assume a transition of § 27 Abs. 38 UStG for the issuer (BMF of 15.10.2024, Rn. 59)",
                    "du konntest von einer Übergangsregel des § 27 Abs. 38 UStG für den Aussteller ausgehen (BMF vom 15.10.2024, Rn. 59)",
                ),
            };
            ctx.warn(
                "e_rechnung_fehlt",
                &format!("The invoice is no e-invoice although one was due; Vorsteuer taken because {en}. Keep the evidence with the Beleg."),
                &format!("Die Rechnung ist keine E-Rechnung, obwohl eine fällig war; Vorsteuer abgezogen, weil {de}. Bewahre den Nachweis beim Beleg auf."),
            );
            Ok(None)
        }
        (Formbefund::Umsatzgrenze, _) => {
            rp::warn_umsatzgrenze(ctx, &u, jahr);
            Ok(None)
        }
        (Formbefund::Frei, _) => Ok(None),
    }
}

/// The latest answer to a Rückfrage of kind `art` on a Vorgang.
async fn antwort(ctx: &mut Ctx, vorgang: Uuid, art: &str) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar(
        "select antwort from rueckfrage where vorgang_id = $1 and art = $2 and zustand = 'beantwortet' order by beantwortet_am desc limit 1",
    )
    .bind(vorgang)
    .bind(art)
    .fetch_optional(ctx.db())
    .await?)
}

/// The Steuerschlüssel each line of a capture is booked with, as `erfassen` resolves it: its own
/// key, else its Kategorie's key for its rate, else the Kategorie's only key; None where none
/// resolves.
pub(crate) async fn zeilen_regeln(
    ctx: &mut Ctx,
    datum: NaiveDate,
    zeilen: &[ZeileErfassung],
) -> Result<Vec<Option<regeln::SchluesselRegel>>, Error> {
    let (_, kategorien) = regeln::kategorien(ctx, datum).await?;
    let (_, alle) = regeln::schluessel(ctx, datum).await?;
    Ok(row_rules(&kategorien, &alle, zeilen))
}

/// `zeilen_regeln` with the rule data of the day at hand.
pub(crate) fn row_rules(
    kategorien: &[regeln::KategorieRegel],
    alle: &[regeln::SchluesselRegel],
    zeilen: &[ZeileErfassung],
) -> Vec<Option<regeln::SchluesselRegel>> {
    zeilen
        .iter()
        .map(|z| {
            let key = z.steuerschluessel.clone().or_else(|| {
                let k = kategorien
                    .iter()
                    .find(|k| z.kategorie.as_ref() == Some(&k.schluessel))?;
                crate::category_offer::key_for(k, z.steuersatz, |key| {
                    alle.iter()
                        .any(|r| r.schluessel == key && crate::category_offer::recipient_owes(r))
                })
                .cloned()
            })?;
            alle.iter().find(|r| r.schluessel == key).cloned()
        })
        .collect()
}

/// A record of a person keeps what the reading found printed and its payload does not name: the state
/// of the issuer's address while the address is the same, and the note on the recipient's liability.
fn keep_printed(f: &mut Felder, before: &Felder) {
    let address = |x: &Felder| x.aussteller_anschrift.as_ref().map(|a| letters(&a.wert));
    if f.issuer_country.is_none() && (f.aussteller_anschrift.is_none() || address(f) == address(before)) {
        f.issuer_country = before.issuer_country.clone();
    }
    f.reverse_charge_note = f
        .reverse_charge_note
        .take()
        .or_else(|| before.reverse_charge_note.clone());
}

/// A rate 0 that was read, not stated, does not answer the question of a Kategorie whose tax the
/// recipient may owe or that is tax-free (a platform fee): an invoice under § 13b UStG shows no tax
/// either. Dropped from these lines, so that the capture asks (`nachfrage`).
pub(crate) async fn ask_fee_or_tax_free(
    ctx: &mut Ctx,
    datum: NaiveDate,
    zeilen: &mut [ZeileErfassung],
    read: &[usize],
) -> Result<(), Error> {
    let (_, kategorien) = regeln::kategorien(ctx, datum).await?;
    let (_, alle) = regeln::schluessel(ctx, datum).await?;
    for (i, z) in zeilen.iter_mut().enumerate() {
        let asks = kategorien.iter().any(|k| {
            z.kategorie.as_ref() == Some(&k.schluessel)
                && k.nachfrage.is_some()
                && k.steuerschluessel.values().any(|s| {
                    alle.iter()
                        .any(|r| &r.schluessel == s && crate::category_offer::recipient_owes(r))
                })
        });
        if asks && read.contains(&i) && z.steuerschluessel.is_none() && z.steuersatz.is_some_and(|s| s.is_zero()) {
            z.steuersatz = None;
        }
    }
    Ok(())
}

/// The answer given to `empfaenger_weicht_ab` on the Vorgang of this capture.
async fn empfaenger_antwort(
    ctx: &mut Ctx,
    e: &Erfassung,
) -> Result<Option<crate::rechnungspruefung::EmpfaengerAntwort>, Error> {
    let vorgang = match (e.vorgang_id, e.beleg_id) {
        (Some(v), _) => Some(v),
        (None, Some(b)) => sqlx::query_scalar::<_, Option<Uuid>>("select vorgang_id from beleg where id = $1")
            .bind(b)
            .fetch_optional(ctx.db())
            .await?
            .flatten(),
        _ => None,
    };
    let Some(v) = vorgang else { return Ok(None) };
    let a: Option<String> = sqlx::query_scalar(
        "select antwort from rueckfrage where vorgang_id = $1 and art = $2 and zustand = 'beantwortet' order by beantwortet_am desc limit 1",
    )
    .bind(v)
    .bind(crate::rechnungspruefung::EMPFAENGER_RUECKFRAGE)
    .fetch_optional(ctx.db())
    .await?;
    Ok(a.as_deref().and_then(crate::rechnungspruefung::EmpfaengerAntwort::aus))
}

pub(crate) async fn beleg_ist_eigen(ctx: &mut Ctx, beleg: Uuid) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("select eigenbeleg is not null from beleg where id = $1")
            .bind(beleg)
            .fetch_one(ctx.db())
            .await?,
    )
}

/// Warns when an amount of the capture differs from what the reading port read.
async fn abweichung_vom_gelesenen(ctx: &mut Ctx, beleg: Uuid, f: &Felder, brutto_summe: Betrag) -> Result<(), Error> {
    let gelesen: Option<Value> = sqlx::query_scalar(
        "select felder from belegdaten where beleg_id = $1 and quelle in ('port', 'struktur') order by erfasst_am desc, nr desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?;
    let Some(g) = gelesen else { return Ok(()) };
    let g: Felder = serde_json::from_value(g).map_err(internal)?;
    // Read in a foreign currency and captured in another one: converted amounts differ by nature.
    let currency = |f: &Felder| f.waehrung.as_ref().map_or("EUR".into(), |w| w.wert.clone());
    if currency(&g) != currency(f) {
        return Ok(());
    }
    let mut paare: Vec<(String, String, Betrag, Betrag)> = vec![];
    if let Some(gb) = &g.brutto {
        paare.push((
            "Betrag brutto".into(),
            "gross amount".into(),
            gb.wert,
            f.brutto.as_ref().map_or(brutto_summe, |b| b.wert),
        ));
    }
    for (i, (gz, z)) in g.zeilen.iter().zip(&f.zeilen).enumerate() {
        for (de, en, a, b) in [
            ("Betrag netto", "net amount", &gz.netto, &z.netto),
            ("Steuerbetrag", "tax", &gz.steuer, &z.steuer),
            ("Betrag brutto", "gross amount", &gz.brutto, &z.brutto),
        ] {
            if let (Some(a), Some(b)) = (a, b) {
                paare.push((
                    format!("{de}, Zeile {}", i + 1),
                    format!("{en}, line {}", i + 1),
                    a.wert,
                    b.wert,
                ));
            }
        }
    }
    for (de, en, gelesen, gebucht) in paare {
        if gelesen != gebucht {
            ctx.warn(
                "amount_differs_from_beleg",
                &format!("The {en} differs from the Beleg: read {gelesen}, booked {gebucht}."),
                &format!("{de} weicht vom Beleg ab: gelesen {gelesen}, gebucht {gebucht}."),
            );
        }
    }
    Ok(())
}

/// Capture a Beleg (or an entry without one, as an Eigenbeleg) into a Buchung.
pub struct Erfassen;

impl Command for Erfassen {
    const NAME: &'static str = "buchung.record";
    const DESCRIPTION: &'static str = "Capture a Beleg (what a payload of a read Beleg leaves out comes from its stored Belegdaten; a value that differs from them is a warning read_value_overridden): its Belegdaten with one line per tax rate and a Kategorie, and \"Wie bezahlt?\", become the case, a Belegdaten record and a balanced Buchung with the derived tax lines. Without a document: an Eigenbeleg with a Begründung.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    const BATCH: bool = true;
    type Payload = Erfassung;
    type Output = Erfasst;
    async fn batch_check(p: Erfassung, ctx: &mut Ctx) -> Result<decuma_commands::batch::Checked, Error> {
        crate::batch::record(p, ctx).await
    }
    async fn handle(mut p: Erfassung, ctx: &mut Ctx) -> Result<Erfasst, Error> {
        let read = match p.beleg_id {
            Some(b) => eingang::verlauf(ctx, b).await?.into_iter().next().map(|d| d.felder),
            None => None,
        };
        // A period typed without a reading (also without a Beleg) is days.
        if read.is_none() {
            p.belegdaten.keep_printed(None);
        }
        if let Some(b) = p.beleg_id
            && let Some(f) = read
        {
            let amounts = crate::gutschrift::self_billing(ctx, b).await?.is_none();
            let rates = p.belegdaten.zeilen.iter().map(|z| z.steuersatz).collect::<Vec<_>>();
            for (field, read, given) in p.belegdaten.complete_from(&f, amounts)? {
                ctx.warn(
                    "read_value_overridden",
                    &format!("{field}: the Beleg was read as {read}, captured is {given}; both stay in its history."),
                    &format!(
                        "{field}: Der Beleg wurde als {read} gelesen, erfasst ist {given}; beides bleibt im Verlauf."
                    ),
                );
            }
            if let Some(d) = p.belegdaten.belegdatum {
                let read: Vec<usize> = (0..p.belegdaten.zeilen.len())
                    .filter(|i| rates.get(*i).is_none_or(Option::is_none))
                    .collect();
                ask_fee_or_tax_free(ctx, d, &mut p.belegdaten.zeilen, &read).await?;
            }
        }
        erfassen(ctx, p, None, None, None).await
    }
    /// What the capture can book at most: the gross total of the Beleg or of its lines, the larger
    /// one (the lines are booked, the total only compared). None, so that a limit asks, for a
    /// currency other than EUR, a line without an amount and a net line whose rate it does not name.
    fn betrag(p: &Erfassung) -> Option<Betrag> {
        let d = &p.belegdaten;
        if d.waehrung.as_deref().is_some_and(|w| w != "EUR") {
            return None;
        }
        let zeilen: Option<Betrag> = d
            .zeilen
            .iter()
            .map(|z| {
                let Some(n) = z.netto else {
                    return z.brutto.map(|b| b.abs());
                };
                // An explicit key decides the rate, not `steuersatz`.
                let satz = z.steuersatz.filter(|_| z.steuerschluessel.is_none())?;
                let n = n + z.foreign_vat.unwrap_or_default();
                let mit_steuer = n + n * satz / Betrag::ONE_HUNDRED;
                let groesster = mit_steuer.abs().max((n + z.steuer.unwrap_or_default()).abs());
                Some(groesster.max(z.brutto.unwrap_or_default().abs()))
            })
            .sum();
        // No line at all: the total alone.
        zeilen
            .filter(|_| !d.zeilen.is_empty() || d.brutto.is_some())
            .map(|z| z.max(d.brutto.unwrap_or_default().abs()).round_dp(2))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KorrekturPayload {
    pub beleg_id: Uuid,
    /// The fields to correct: a field left out (or null) keeps its recorded value. `rows` replace
    /// the recorded lines as a whole; a line that names no amount keeps the amounts of the recorded
    /// one when the number of lines is the same.
    pub belegdaten: BelegdatenEingabe,
    /// The fields whose recorded value is removed (the Beleg does not state it).
    #[serde(default)]
    pub clear: Vec<ClearField>,
    /// On a booked Beleg: post the Korrektur (Storno and new Buchung). Without it the Command is
    /// refused, so that the person is asked first.
    #[serde(default)]
    pub korrektur_buchen: bool,
}

/// A field of the Belegdaten that `beleg_data.correct` can remove, by its name in `belegdaten`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BelegdatenClearField")]
#[serde(rename_all = "snake_case")]
pub enum ClearField {
    Belegart,
    Issuer,
    Belegdatum,
    Leistungsdatum,
    SupplyFrom,
    SupplyTo,
    PrepaidCredit,
    Rechnungsnummer,
    RechnungErhaltenAm,
    ReceivedLatest,
    Brutto,
    Currency,
    IssuerPostalAddress,
    IssuerSteuernummer,
    IssuerUstIdnr,
    RecipientUstIdnr,
    Empfaenger,
    RecipientPostalAddress,
    Leistung,
    Skonto,
    Rows,
    Positions,
}

impl ClearField {
    /// Its key in a capture (`BelegdatenEingabe`) and in the record (`Felder`).
    fn keys(self) -> Result<(String, String), Error> {
        let key = json(&self)?.as_str().unwrap_or_default().to_string();
        let record = match self {
            Self::Issuer => "aussteller",
            Self::Currency => "waehrung",
            Self::IssuerPostalAddress => "aussteller_anschrift",
            Self::IssuerSteuernummer => "aussteller_steuernummer",
            Self::RecipientPostalAddress => "empfaenger_anschrift",
            Self::Rows => "zeilen",
            _ => key.as_str(),
        }
        .to_string();
        Ok((key, record))
    }
}

/// `given` laid over `recorded`, whose fields `gone` are removed first; `rows` is the key of the
/// lines. An absent, null or empty value is not given.
fn over(recorded: Value, given: Value, rows: &str, gone: &[String]) -> Value {
    let given_value = |v: &Value| !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty());
    let (Value::Object(mut out), Value::Object(given)) = (recorded, given) else {
        return Value::Null;
    };
    out.retain(|k, _| !gone.contains(k));
    for (k, mut v) in given.into_iter().filter(|(_, v)| given_value(v)) {
        if k == rows
            && let (Some(old), Some(new)) = (out.get(&k).and_then(Value::as_array), v.as_array_mut())
            && old.len() == new.len()
        {
            for (o, n) in old.iter().zip(new) {
                // A line that names no amount: those of the recorded one.
                if ["netto", "steuer", "brutto"].iter().all(|a| n[a].is_null())
                    && let (Some(o), Some(m)) = (o.as_object(), n.as_object_mut())
                {
                    m.retain(|_, x| !x.is_null() && *x != Value::Bool(false));
                    for (k, x) in o {
                        m.entry(k.clone()).or_insert_with(|| x.clone());
                    }
                }
            }
        }
        out.insert(k, v);
    }
    Value::Object(out)
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErfassungKorrigiert")]
pub struct Korrigiert {
    pub belegdaten_id: Uuid,
    pub storno_id: Option<Uuid>,
    pub buchung_id: Option<Uuid>,
}

/// "Korrektur speichern": a new Belegdaten record; on a booked Beleg also the Korrektur.
///
/// A field the correction leaves out keeps its recorded value, as everywhere else where Belegdaten
/// are given beside recorded ones: `buchung.record` completes a capture from the reading
/// ([`BelegdatenEingabe::complete_from`]), `incoming_invoice.receive_amendment` and
/// `business_partner.update` change only the fields sent. A whole replacement erased the number, the
/// issuer and the addresses of a Beleg without a word when a caller named only what was wrong. Null
/// is no removal, unlike in `business_partner.update`: a stored proposal carries a null for every
/// field not read, and callers send it back. So a removal is named (`clear`). The record before
/// stays readable (GoBD, the records are append-only), and a kept field keeps its state: an unsure
/// value nobody looked at stays to be checked.
pub struct BelegdatenKorrigieren;

impl Command for BelegdatenKorrigieren {
    const NAME: &'static str = "beleg_data.correct";
    const DESCRIPTION: &'static str = "Correct what was read from a Beleg (Belegdaten korrigieren: a wrong amount, date, issuer or number): send only the fields to change, the others keep their recorded value (rows replace the lines as a whole; clear removes a field). A new record, the earlier stays readable; on a booked Beleg (with korrektur_buchen) also a Storno and a new Buchung from the corrected values. On a Beleg booked by hand the record only completes the Beleg; no Buchung changes. A correction by a program is saved and logged; only a person releases a Beleg held because its picture differs from its data or shows a dish at 19 percent.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = KorrekturPayload;
    type Output = Korrigiert;
    async fn handle(p: KorrekturPayload, ctx: &mut Ctx) -> Result<Korrigiert, Error> {
        let da: bool = sqlx::query_scalar("select exists(select 1 from beleg where id = $1)")
            .bind(p.beleg_id)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(not_found("Beleg", "Diesen Beleg"));
        }
        // The captured Buchung first: a payment cites the Beleg of its invoice too (zahlung::buchen).
        let aktiv: Option<(Uuid, Option<Value>, Option<Uuid>)> = sqlx::query_as(
            "select x.id, x.erfassung, x.vorgang_id from buchung_beleg bb join buchung x on x.id = bb.buchung_id
             where bb.beleg_id = $1 and x.storno_von is null and not exists(select 1 from buchung s where s.storno_von = x.id)
             order by x.erfassung is null, x.nummer desc limit 1",
        )
        .bind(p.beleg_id)
        .fetch_optional(ctx.db())
        .await?;
        // Posted by hand (no capture behind it): the Belegdaten complete the Beleg and change no
        // Buchung, so nothing is asked and nothing is posted.
        let von_hand = aktiv.as_ref().is_some_and(|a| a.1.is_none());
        if aktiv.is_some() && !von_hand && !p.korrektur_buchen {
            return Err(Error::new(
                Code::Conflict,
                "this Beleg is booked: saving the correction posts a Korrektur (Storno and new Buchung)",
            )
            .de("Dieser Beleg ist gebucht: Die Korrektur wird als Storno und neue Buchung gebucht.")
            .next("Confirm with korrektur_buchen: true.")
            .next_de("Bestätige mit korrektur_buchen: true."));
        }
        let mut p = p;
        let vorher = eingang::verlauf(ctx, p.beleg_id)
            .await?
            .into_iter()
            .next()
            .map(|d| d.felder);
        p.belegdaten.keep_printed(vorher.as_ref());
        p.belegdaten.days_from_periods()?;
        let d = &p.belegdaten;
        let given = json(d)?;
        let mut gone: Vec<String> = vec![];
        for c in &p.clear {
            let (key, record) = c.keys()?;
            if !given[&key].is_null() && given[&key].as_array().is_none_or(|a| !a.is_empty()) {
                return Err(validation(
                    format!("{key} is given and cleared at once"),
                    format!("„{key}“ ist zugleich angegeben und zum Entfernen genannt."),
                )
                .next("Give the field in belegdaten, or name it in clear.")
                .next_de("Gib das Feld an oder entferne es."));
            }
            gone.extend([key, record]);
        }
        let mut drop = |fields: &[&str]| gone.extend(fields.iter().map(|f| f.to_string()));
        // Another time of the supply replaces the recorded one as a whole.
        let recorded_day = vorher.as_ref().and_then(|f| f.leistungsdatum.as_ref()).map(|x| x.wert);
        if p.clear.contains(&ClearField::Leistungsdatum) || d.leistungsdatum.is_some_and(|x| Some(x) != recorded_day) {
            drop(&[
                "supply_from",
                "supply_to",
                "supply_period",
                "supply_date_as_invoice_date",
                "issuer_answer",
            ]);
        }
        if d.rechnung_erhalten_am.is_some() {
            drop(&["received_latest"]);
        }
        if d.received_latest.is_some() {
            drop(&["rechnung_erhalten_am"]);
        }
        if d.positions.is_some() {
            drop(&["positions"]);
        }
        // The end of half a period read is no day stated (kb Nummer 1c): left out, the period stays open as read.
        let day = |x: &Option<Feld<NaiveDate>>| x.as_ref().map(|x| x.wert);
        if d.leistungsdatum.is_none()
            && vorher.as_ref().is_some_and(|v| {
                v.supply_from.is_none() && v.supply_to.is_some() && day(&v.leistungsdatum) == day(&v.supply_to)
            })
        {
            drop(&["leistungsdatum"]);
        }
        let rows_given = !d.zeilen.is_empty();
        if rows_given || d.brutto.is_some() {
            drop(&["tax_total_euro"]);
        }
        let mut felder: Felder = serde_json::from_value(over(
            json(&vorher.clone().unwrap_or_default())?,
            json(&d.felder())?,
            "zeilen",
            &gone,
        ))
        .map_err(internal)?;
        // New lines without a total: the recorded total holds only if they make it.
        // A total alone: the lines are what is booked, so they have to make it.
        if let Some(b) = d.brutto.filter(|_| !rows_given)
            && let Some(lines) = (Felder {
                brutto: None,
                ..felder.clone()
            })
            .brutto_gesamt()
            && lines != b
        {
            return Err(validation(
                format!("brutto {b} is not the total of the recorded rows ({lines})"),
                format!("Der Gesamtbetrag {b} ist nicht die Summe der erfassten Zeilen ({lines})."),
            )
            .next("Give the rows with the corrected amounts.")
            .next_de("Gib die Zeilen mit den richtigen Beträgen an."));
        }
        if rows_given && d.brutto.is_none() {
            felder.brutto = felder.brutto.take().and_then(|b| {
                (felder.brutto_gesamt() == Some(b.wert)).then_some(Feld {
                    zustand: Zustand::Gelesen,
                    ..b
                })
            });
        }
        if let Some(before) = &vorher {
            // What is left out stays as recorded (`over`), what `clear` names is gone; the state printed
            // at the issuer's address stays only with that address: another or a cleared one leaves it
            // unknown unless the correction states it.
            let address = |x: &Felder| x.aussteller_anschrift.as_ref().map(|a| letters(&a.wert));
            if d.issuer_country.is_none() && address(&felder) != address(before) {
                felder.issuer_country = None;
            }
            keep_periods(&mut felder, before);
        }
        if aktiv.is_none() {
            ust_idnr_format(ctx, &felder).await?;
        }
        if beleg_ist_eigen(ctx, p.beleg_id).await? {
            felder.belegart = Some(Feld {
                wert: Belegart::Eigenbeleg,
                zustand: Zustand::Gelesen,
            });
        }
        let begruendung = ctx.begruendung().map(str::to_owned);
        let belegdaten_id =
            eingang::belegdaten_schreiben(ctx, p.beleg_id, "person", &felder, begruendung.as_deref()).await?;
        crate::reading::holds_after_correction(ctx, p.beleg_id, &felder, vorher.and_then(|f| f.belegart)).await?;
        // The day the correction states answers the open question on that date (as question.answer).
        if let Some((q, bezug)) = crate::reading::open_date_question_of(ctx, p.beleg_id).await?
            && let Some(day) = match bezug["field"].as_str() {
                Some("belegdatum") => p.belegdaten.belegdatum,
                Some("leistungsdatum") => p.belegdaten.leistungsdatum,
                _ => None,
            }
            && let Some(vorgang) = sqlx::query_scalar::<_, Uuid>("select vorgang_id from rueckfrage where id = $1")
                .bind(q)
                .fetch_optional(ctx.db())
                .await?
        {
            crate::reading::answer(ctx, q, vorgang, &day.to_string(), &Default::default()).await?;
            if aktiv.is_none() {
                return Ok(Korrigiert {
                    belegdaten_id,
                    storno_id: None,
                    buchung_id: None,
                });
            }
        }
        let Some((alt, erfassung, vorgang)) = aktiv.filter(|_| !von_hand) else {
            vorschlag_nach_korrektur(ctx, p.beleg_id, &felder).await?;
            return Ok(Korrigiert {
                belegdaten_id,
                storno_id: None,
                buchung_id: None,
            });
        };
        let mut e: Erfassung = erfassung.and_then(|v| serde_json::from_value(v).ok()).ok_or_else(|| {
            validation(
                "this Buchung was posted by hand, not captured; correct it with buchung.correct",
                "Diese Buchung wurde von Hand gebucht, nicht erfasst; korrigiere die Buchung selbst.",
            )
        })?;
        e.belegdaten = serde_json::from_value(over(json(&e.belegdaten)?, given, "rows", &gone)).map_err(internal)?;
        e.belegdaten.brutto = felder.brutto.as_ref().map(|b| b.wert);
        e.vorgang_id = vorgang;
        let s = journal::stornieren(ctx, alt).await?;
        let neu = erfassen(ctx, e, Some(alt), Some(belegdaten_id), None).await?;
        Ok(Korrigiert {
            belegdaten_id,
            storno_id: Some(s.storno_id),
            buchung_id: neu.buchung_id,
        })
    }
}

/// A new record keeps what was read of the period, of the header and of each line, where it states none and its day
/// is none or the last one of it: the questions on the period come as before (kb buchfuehrung/belegfunktion-und-
/// aufbewahrung.md, "Tag der Leistung", 1 and 1c).
fn keep_periods(new: &mut Felder, before: &Felder) {
    type Day = Option<Feld<NaiveDate>>;
    fn keep(day: &Day, (from, to): (&mut Day, &mut Day), (f, t): (&Day, &Day)) {
        let end = t.as_ref().map(|t| t.wert);
        if from.is_none() && to.is_none() && day.as_ref().is_none_or(|d| Some(d.wert) == end) {
            (*from, *to) = (f.clone(), t.clone());
        }
    }
    new.units = before.units.clone();
    keep(
        &new.leistungsdatum,
        (&mut new.supply_from, &mut new.supply_to),
        (&before.supply_from, &before.supply_to),
    );
    if new.zeilen.len() == before.zeilen.len() {
        for (z, b) in new.zeilen.iter_mut().zip(&before.zeilen) {
            keep(
                &z.leistungsdatum,
                (&mut z.supply_from, &mut z.supply_to),
                (&b.supply_from, &b.supply_to),
            );
        }
    }
}

/// The offline format check of the issuer's USt-IdNr. (kb umsatzsteuer/ust-idnr-pruefung.md,
/// "Folgen für die Software"): a number without the format of its member state is a warning.
async fn ust_idnr_format(ctx: &mut Ctx, f: &Felder) -> Result<(), Error> {
    let Some(n) = f.issuer_ust_idnr.as_ref().map(|x| x.wert.clone()) else {
        return Ok(());
    };
    let formate = crate::partner::ustid_formate(ctx).await?;
    if !crate::partner::format_gueltig(&n, &formate) {
        ctx.warn(
            "ust_idnr_format",
            &format!("USt-IdNr. {n} does not have the format of its member state."),
            &format!("Die USt-IdNr. {n} hat nicht das Format ihres Mitgliedstaats."),
        );
    }
    Ok(())
}

/// A corrected invoice without the German tax shown replaces its original that was never booked
/// because of that tax (reading flag tax_shown_without_basis): one supply, one capture (kb
/// umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rückfragen bei einer Rechnung aus dem
/// Ausland", tax shown and paid at capture; catalog ustva-rc-falscher-ausweis-004). The original
/// Beleg, found by the number the correction names and the same issuer, is linked to the new
/// Buchung and its case closed as booked, so it is not captured a second time.
async fn ersetzt_original(ctx: &mut Ctx, beleg: Uuid, buchung_id: Uuid) -> Result<(), Error> {
    // The number as read: a capture writes its own record without it (BelegdatenEingabe).
    let verlauf = eingang::verlauf(ctx, beleg).await?;
    let Some(nr) = verlauf
        .iter()
        .find_map(|d| d.felder.corrects_invoice_number.as_ref())
        .map(|n| n.wert.trim().to_string())
    else {
        return Ok(());
    };
    let aussteller = verlauf
        .iter()
        .find_map(|d| d.felder.aussteller.as_ref())
        .map(|a| a.wert.clone())
        .unwrap_or_default();
    let kandidaten: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "select b.id, b.vorgang_id from beleg b
          where b.id <> $1 and not exists (select 1 from buchung_beleg bb where bb.beleg_id = b.id)
            and (select d.felder->'rechnungsnummer'->>'wert' from belegdaten d where d.beleg_id = b.id order by d.erfasst_am desc, d.nr desc limit 1) = $2
            and (select d.felder->'aussteller'->>'wert' from belegdaten d where d.beleg_id = b.id order by d.erfasst_am desc, d.nr desc limit 1) = $3",
    )
    .bind(beleg)
    .bind(&nr)
    .bind(&aussteller)
    .fetch_all(ctx.db())
    .await?;
    for (original, vorgang) in kandidaten {
        if !crate::reading::stored_flags(ctx, original)
            .await?
            .contains(&crate::reading::FlagCode::TaxShownWithoutBasis)
        {
            continue;
        }
        sqlx::query(
            "insert into buchung_beleg (mandant_id, buchung_id, beleg_id, hinzugefuegt_am) values ($1, $2, $3, $4)",
        )
        .bind(ctx.target.id())
        .bind(buchung_id)
        .bind(original)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        if let Some(v) = vorgang {
            eingang::zustand_setzen(ctx, v, "gebucht").await?;
        }
        ctx.warn(
            "original_replaced",
            "The corrected invoice replaces the original invoice; the original is kept with this Buchung.",
            "Die berichtigte Rechnung ersetzt die ursprüngliche; die ursprüngliche wird bei dieser Buchung aufbewahrt.",
        );
    }
    Ok(())
}

/// An unbooked Vorgang waiting with its Belegdaten (gelesen or vorgeschlagen, or with a proposal beside
/// its question) follows the corrected record: the Vorschlag from it when every line has a Kategorie; else none, and the Event
/// `beleg_data.corrected` lets the decision port answer the lines without one, once per correction.
pub(crate) async fn vorschlag_nach_korrektur(ctx: &mut Ctx, beleg: Uuid, felder: &Felder) -> Result<(), Error> {
    let Some((vorgang, asked)): Option<(Uuid, bool)> = sqlx::query_as(
        "select v.id, v.zustand = 'rueckfrage' from beleg b join vorgang v on v.id = b.vorgang_id
         where b.id = $1 and v.zustand in ('gelesen', 'vorgeschlagen', 'rueckfrage')",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?
    else {
        return Ok(());
    };
    if asked {
        // What was proposed beside the question rested on the record before: asked again.
        if crate::kategorie_vorschlag::drop_beside(ctx, vorgang).await? {
            ctx.emit(
                "beleg_data.corrected",
                serde_json::json!({ "vorgang_id": vorgang, "beleg_id": beleg }),
            );
        }
        return Ok(());
    }
    let mut vs = eingang::vorschlag_aus(beleg, felder);
    if let Some(v) = vs.as_mut() {
        eingang::ohne_vorsteuer_fuer_ku(ctx, felder, v).await?;
    }
    sqlx::query("update vorgang set vorschlag = $2 where id = $1")
        .bind(vorgang)
        .bind(vs.as_ref().map(json).transpose()?)
        .execute(ctx.db())
        .await?;
    let zustand = if vs.is_some() {
        eingang::zustand_mit_vorschlag(felder)
    } else {
        "gelesen"
    };
    eingang::zustand_setzen(ctx, vorgang, zustand).await?;
    crate::anlage::asset_guard(ctx, vorgang).await?;
    if felder.zeilen.iter().any(|z| z.kategorie.is_none()) {
        ctx.emit(
            "beleg_data.corrected",
            serde_json::json!({ "vorgang_id": vorgang, "beleg_id": beleg }),
        );
    }
    Ok(())
}

/// Revenue paid at once under Istversteuerung: the lines whose tax the Unternehmer owes are due
/// on the day of payment (Abschnitt 13.6 Abs. 1 UStAE) and remember their Soll deciding day.
pub fn bei_zahlung(plan: &journal::Plan, zeilen: &mut [Line], tag: NaiveDate) {
    for z in zeilen {
        let schuldet = z
            .steuerschluessel
            .as_deref()
            .and_then(|k| plan.regel(k).ok())
            .is_some_and(|r| r.eigene_steuer());
        if schuldet {
            z.bei_zahlung = true;
            z.leistung_meldedatum = z.meldedatum;
            z.meldedatum = Some(tag);
        }
    }
}

impl Erfassung {
    /// Paid as captured (bank, card, cash, privately), not left open.
    pub(crate) fn paid_on_capture(&self) -> bool {
        matches!(
            self.bezahlt,
            Some(Bezahlt::Bank | Bezahlt::Card | Bezahlt::Bar | Bezahlt::PrivatAusgelegt)
        )
    }
}

/// The Vorsteuer from the invoice a captured line states or implies by its rate, in the line's currency.
fn captured_vorsteuer(
    z: &ZeileErfassung,
    kategorien: &[regeln::KategorieRegel],
    plan: &journal::Plan,
) -> Option<Betrag> {
    let k = kategorien
        .iter()
        .find(|k| Some(&k.schluessel) == z.kategorie.as_ref())?;
    let key = match (&z.steuerschluessel, z.steuersatz) {
        (Some(s), _) => s,
        (None, Some(x)) => k.steuerschluessel.get(&satz_text(Some(x)))?,
        (None, None) => k.steuerschluessel.values().next()?,
    };
    let r = plan.regel(key).ok().filter(|r| r.vorsteuer_aus_rechnung())?;
    z.steuer.or_else(|| match (z.netto, z.brutto) {
        (Some(n), Some(b)) => Some(b - n),
        (Some(n), None) => Some(regeln::steuer_aus_netto(n, r.satz?)),
        (None, Some(b)) => Some(regeln::steuer_aus_brutto(b, r.satz?)),
        _ => None,
    })
}

enum Umgerechnet {
    /// The amounts are in euro now; the rate and the original amounts per line, or None for EUR.
    Euro(Option<(crate::waehrung::Kurs, Value)>),
    /// No rate for the month: the capture waits with the Rückfrage `kurs_fehlt`.
    KursFehlt(Erfasst),
}

/// Converts the amounts of a capture in a foreign currency to euro, line by line before any sum,
/// with the BMF monthly rate of the month § 16 Abs. 6 UStG names (ausgaben::kursmonat).
async fn umrechnen(
    ctx: &mut Ctx,
    e: &Erfassung,
    d: &mut BelegdatenEingabe,
    kategorien: &[regeln::KategorieRegel],
    plan: &journal::Plan,
    ist: bool,
    betrieb: Uuid,
) -> Result<Umgerechnet, Error> {
    let Some(w) = d.waehrung.clone().filter(|w| w != "EUR") else {
        return Ok(Umgerechnet::Euro(None));
    };
    crate::waehrung::waehrung_pruefen(&w)?;
    if e.eigenbeleg.is_some() {
        return Err(validation(
            "an Eigenbeleg is written in euro",
            "Ein Eigenbeleg wird in Euro geschrieben.",
        )
        .next("Enter the amounts in euro, or capture the Beleg of the foreign supplier.")
        .next_de("Gib die Beträge in Euro an oder erfasse den Beleg des ausländischen Anbieters."));
    }
    let leistung = d.leistungsdatum.ok_or_else(|| {
        validation(
            "a Beleg in a foreign currency needs the Leistungsdatum: its month decides the rate (§ 16 Abs. 6 Satz 1 UStG)",
            "Ein Beleg in fremder Währung braucht das Leistungsdatum: dessen Monat bestimmt den Kurs (§ 16 Abs. 6 Satz 1 UStG).",
        )
        .next("Enter the Leistungsdatum.")
        .next_de("Trag das Leistungsdatum ein.")
    })?;
    let ks: Vec<&regeln::KategorieRegel> = d
        .zeilen
        .iter()
        .filter_map(|z| kategorien.iter().find(|k| Some(&k.schluessel) == z.kategorie.as_ref()))
        .collect();
    let einnahme = ks.iter().any(|k| k.richtung == "einnahme");
    let belegdatum = d.belegdatum.unwrap_or(leistung);
    let gezahlt = e.paid_on_capture();
    let rate_month = |supply: NaiveDate| {
        // Revenue not received yet under Istversteuerung: booked at the rate of the supply, its tax is
        // noted only; the payment takes the rate of its own month (zahlung::convert_at_payment).
        crate::ausgaben::kursmonat(einnahme, ist && gezahlt, supply, gezahlt.then_some(belegdatum))
            .map_err(|x| crate::internal(format!("{x:?}")))
    };
    let mut rates: Vec<crate::waehrung::Kurs> = vec![];
    for z in &d.zeilen {
        let monat = rate_month(z.leistungsdatum.unwrap_or(leistung))?;
        let Some(k) = crate::waehrung::finden(ctx, &w, monat).await? else {
            if let Some(b) = e.beleg_id {
                let tax = d
                    .zeilen
                    .iter()
                    .filter_map(|z| captured_vorsteuer(z, kategorien, plan))
                    .sum();
                crate::reading::ceiling_in_currency(ctx, b, &w, tax).await?;
            }
            return kurs_fehlt(ctx, e, betrieb, &w, monat).await.map(Umgerechnet::KursFehlt);
        };
        rates.push(k);
    }
    let um = |b: &mut Option<Betrag>, k: &crate::waehrung::Kurs| {
        if let Some(x) = b {
            *x = crate::ausgaben::umrechnen(*x, k.kurs);
        }
    };
    let mut betraege = vec![];
    for (i, (z, k)) in d.zeilen.iter_mut().zip(&rates).enumerate() {
        let vorher = (z.netto, z.steuer, z.brutto);
        um(&mut z.netto, k);
        um(&mut z.steuer, k);
        um(&mut z.brutto, k);
        betraege.push(serde_json::json!({
            "zeile": i + 1, "netto": vorher.0, "steuer": vorher.1, "brutto": vorher.2,
            "netto_euro": z.netto, "steuer_euro": z.steuer, "brutto_euro": z.brutto,
            "monat": k.monat, "kurs": k.kurs.normalize().to_string(),
        }));
    }
    let k = rates.first().cloned().ok_or_else(|| {
        validation(
            "a capture has one line per tax rate",
            "Eine Erfassung hat eine Zeile je Steuersatz.",
        )
    })?;
    // Lines of several sections have rates of their own: the total is their sum.
    if rates.iter().all(|r| r.kurs == k.kurs) {
        um(&mut d.brutto, &k);
    } else {
        d.brutto = None;
    }
    d.waehrung = None;
    Ok(Umgerechnet::Euro(Some((k, Value::Array(betraege)))))
}

/// A Beleg in a currency and month without a rate: the capture becomes the Vorschlag and the
/// Vorgang waits with the Rückfrage `kurs_fehlt`, answered by `exchange_rate.record`.
async fn kurs_fehlt(
    ctx: &mut Ctx,
    e: &Erfassung,
    betrieb: Uuid,
    w: &str,
    monat: chrono::NaiveDate,
) -> Result<Erfasst, Error> {
    let beleg = e.beleg_id.ok_or_else(journal::ohne_beleg)?;
    let v: Option<Option<Uuid>> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
        .bind(beleg)
        .fetch_optional(ctx.db())
        .await?;
    let v = v.ok_or_else(|| not_found("Beleg", "Diesen Beleg"))?;
    let vorgang = match e.vorgang_id.or(v) {
        Some(x) => x,
        None => eingang::vorgang_anlegen(ctx, betrieb).await?,
    };
    let (monat_text, monat_de) = (Sprache::En.monat(monat), DE.monat(monat));
    let offen: Option<Uuid> = sqlx::query_scalar(
        "select id from rueckfrage where vorgang_id = $1 and art = 'kurs_fehlt' and zustand = 'offen'",
    )
    .bind(vorgang)
    .fetch_optional(ctx.db())
    .await?;
    if let Some(r) = offen {
        return Err(Error::new(
            Code::Conflict,
            format!("no rate for {w} {monat_text}; the Vorgang waits for it"),
        )
        .de(format!(
            "Für {w} im {monat_de} fehlt der Kurs; der Vorgang wartet darauf."
        ))
        .next(format!(
            "Enter the rate of the official publication with exchange_rate.record (rueckfrage_id {r})."
        ))
        .next_de("Trag den Kurs der amtlichen Veröffentlichung in der offenen Rückfrage dieses Vorgangs ein."));
    }
    let begruendung = ctx.begruendung().map(str::to_owned);
    let belegdaten_id =
        eingang::belegdaten_schreiben(ctx, beleg, "person", &e.belegdaten.felder(), begruendung.as_deref()).await?;
    let mut vs = e.clone();
    vs.vorgang_id = Some(vorgang);
    sqlx::query("update vorgang set vorschlag = $2 where id = $1")
        .bind(vorgang)
        .bind(json(&Vorschlag {
            herkunft: vec![],
            belegdaten_id: None,
            grund: None,
            satz: format!("{}, {w}", e.belegdaten.aussteller.as_deref().unwrap_or("Beleg")),
            erfassung: vs,
        })?)
        .execute(ctx.db())
        .await?;
    let r = eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        "kurs_fehlt",
        &[],
        serde_json::json!({
            "frage_de": format!("Für {w} im {monat_de} ist kein Umrechnungskurs vorhanden. Trag den Monatsdurchschnittskurs des BMF ein."),
            "frage_en": format!("There is no exchange rate for {w} in {monat_text}. Enter the BMF monthly average rate."),
            "waehrung": w,
            "monat": format!("{:04}-{:02}", chrono::Datelike::year(&monat), chrono::Datelike::month(&monat)),
        }),
    )
    .await?;
    Ok(Erfasst {
        buchung_id: None,
        nummer: None,
        vorgang_id: vorgang,
        beleg_id: beleg,
        belegdaten_id,
        rueckfrage_id: Some(r),
    })
}

/// A Bewirtung: occasion and participants are required; the net amount splits into 70 percent
/// deductible (the Kategorie's Konto) and 30 percent not deductible (6644), the Vorsteuer stays in
/// full (§ 4 Abs. 5 Satz 1 Nr. 2, Abs. 7 EStG; § 15 Abs. 1a Satz 2 UStG; Abschnitt 15.6 Abs. 6 UStAE).
/// The Wirtschaftsjahr of the delivery, the GWG limits of its day and the choice of that year.
pub(crate) async fn gwg_jahr(
    ctx: &mut Ctx,
    betrieb: Uuid,
    tag: NaiveDate,
) -> Result<(i32, crate::anlage::Grenzen, Option<crate::anlage::Wahl>), Error> {
    use crate::anlage::{Grenzen, Rundung, Wahl};
    let jahr = crate::sperre::wj_jahr(tag, crate::sperre::wj_monat(ctx, tag).await?);
    let v = regeln::version(ctx, "grenze", "gwg", tag).await?;
    let wert = |s: &str, f: &str| {
        v.inhalt
            .iter()
            .find(|e| e["schluessel"] == s)
            .and_then(|e| e[f].as_str())
            .map(str::to_string)
    };
    let zahl = |s: &str| -> Result<Betrag, Error> {
        wert(s, "betrag")
            .and_then(|x| x.parse().ok())
            .ok_or_else(|| internal(format!("grenze gwg {s}")))
    };
    let g = Grenzen {
        aufwand: zahl("aufwand")?,
        gwg: zahl("gwg")?,
        sammelposten: zahl("sammelposten")?,
        rundung: wert("rundung_fuenftel", "wert")
            .as_deref()
            .and_then(Rundung::aus)
            .unwrap_or(Rundung::Kaufmaennisch),
    };
    let w: Option<String> = sqlx::query_scalar("select wahl from gwg_wahl where betrieb_id = $1 and jahr = $2")
        .bind(betrieb)
        .bind(jahr)
        .fetch_optional(ctx.db())
        .await?;
    let wahl = match w.as_deref() {
        Some("sofortabzug") => Some(Wahl::Sofortabzug),
        Some("sammelposten") => Some(Wahl::Sammelposten),
        _ => None,
    };
    Ok((jahr, g, wahl))
}

/// An object wholly assigned and used privately: the distribution of its cost (kb "Laufende
/// Wertabgabe je Voranmeldungszeitraum"). Refused: a vehicle or land (no automatic Wertabgabe), the
/// a rate other than 19 or 7 percent, a cost below the limit (the period is not settled: asked),
/// the months not confirmed. The kind of the asset is required: it decides those refusals and the
/// proposal of the months.
#[allow(clippy::too_many_arguments)]
fn wertabgabe_pruefen(
    n: usize,
    m: &MitbenutzungEingabe,
    w: Option<&WirtschaftsgutEingabe>,
    arten: &[crate::anlage::Anlageart],
    grenze: &[Value],
    satz: Option<Betrag>,
    netto: Betrag,
    privat: Betrag,
    leistung: NaiveDate,
) -> Result<crate::ausgaben::Wertabgabe, Error> {
    let zahl = |k: &str, f: &str| {
        grenze
            .iter()
            .find(|e| e["schluessel"] == k)
            .and_then(|e| e[f].as_str().map(String::from).or(e[f].as_i64().map(|x| x.to_string())))
    };
    let ab: Betrag = zahl("verteilung_ab", "betrag")
        .and_then(|x| x.parse().ok())
        .ok_or_else(|| internal("grenze wertabgabe"))?;
    let hoechstens: u32 = zahl("monate_hoechstens", "wert")
        .and_then(|x| x.parse().ok())
        .ok_or_else(|| internal("grenze wertabgabe"))?;
    let art = w
        .and_then(|w| w.art.as_deref())
        .and_then(|s| arten.iter().find(|a| a.schluessel == s));
    let Some(art) = art else {
        return Err(art_fehlt(n, arten, None).de(format!("Zeile {n}: Für die private Nutzung eines ganz zugeordneten Gegenstands braucht es die Art des Wirtschaftsguts.")));
    };
    if matches!(art.schluessel.as_str(), "pkw" | "lkw" | "transportmittel") || !matches!(art.afa.as_str(), "linear") {
        return Err(validation(
            format!("line {n}: the private use of a vehicle or of land is not computed by Decuma (§ 15 Abs. 1b UStG for land)"),
            format!("Zeile {n}: Die private Nutzung eines Fahrzeugs oder eines Grundstücks berechnet Decuma nicht selbst (bei Grundstücken § 15 Abs. 1b UStG)."),
        )
        .next("That depends on your case. Book the private use by hand (buchung.post) and keep the calculation.")
        .next_de("Das hängt von deinem Fall ab. Buche die private Nutzung von Hand und bewahre die Berechnung auf."));
    }
    if satz.is_none_or(|s| crate::ausgaben::wertabgabe(true, s).is_err()) {
        return Err(validation(
            format!("line {n}: the Wertabgabe of an object at another rate than 19 or 7 percent is not booked by Decuma"),
            format!("Zeile {n}: Die Wertabgabe eines Gegenstands zu einem anderen Satz als 19 oder 7 Prozent bucht Decuma nicht selbst."),
        )
        .next("Book the private use by hand (buchung.post) with the key of the Wertabgabe.")
        .next_de("Buche die private Nutzung von Hand mit dem Steuerschlüssel der Wertabgabe."));
    }
    if netto < ab {
        return Err(validation(
            format!("line {n}: below {ab} euro the cost is not spread over the use (§ 10 Abs. 4 Satz 1 Nr. 2 Satz 3 UStG); in which period the private share counts is your decision"),
            format!("Zeile {n}: Unter {} werden die Anschaffungskosten nicht auf die Nutzung verteilt (§ 10 Abs. 4 Satz 1 Nr. 2 Satz 3 UStG); in welchem Zeitraum der private Anteil zählt, entscheidest du.", DE.eur(ab)),
        )
        .next("That depends on your case. Book the Wertabgabe by hand (buchung.post) in the period you choose, or assign the object to the business only in part (zuordnung anteilig).")
        .next_de("Das hängt von deinem Fall ab. Buche die Wertabgabe von Hand im Zeitraum deiner Wahl, oder ordne den Gegenstand nur anteilig zu."));
    }
    // The proposal: the Berichtigungszeitraum, shorter for a shorter useful life; none for a
    // useful life of one year (whether it shortens the period depends on the case).
    let vorschlag = art
        .jahre
        .filter(|j| *j > 1)
        .map(|j| (j * 12).min(hoechstens))
        .or(art.jahre.is_none().then_some(hoechstens));
    match m.monate {
        Some(x) if x > 0 && x <= hoechstens => Ok(crate::ausgaben::Wertabgabe::neu(netto, privat, x, m.erstmals_verwendet.unwrap_or(leistung))),
        _ => Err(match vorschlag {
            Some(v) => validation(
                format!("line {n}: confirm the months the cost is spread over; proposal {v}"),
                format!("Zeile {n}: Bestätige die Monate, auf die die Anschaffungskosten verteilt werden; Vorschlag {v}."),
            )
            .next(format!("Give mitbenutzung.monate, e.g. {v}."))
            .next_de(format!("Monate angeben, Vorschlag {v}")),
            None => validation(
                format!("line {n}: whether the useful life of one year shortens the period of the Wertabgabe depends on your case; give the months (at most {hoechstens})"),
                format!("Zeile {n}: Ob die Nutzungsdauer von einem Jahr den Zeitraum der Wertabgabe verkürzt, hängt von deinem Fall ab; gib die Monate an (höchstens {hoechstens})."),
            )
            .next("Give mitbenutzung.monate.")
            .next_de("Monate angeben"),
        }),
    }
}

/// The Konto of the Wertabgabe: Unentgeltliche Wertabgaben of the Einzelunternehmer (2131 / 1881),
/// or of the Gesellschafter in the block 2130 / 1880, the Konto at the place of his Entnahme Konto
/// in the block 2100 / 1800 (kb "Personengesellschaft"; created as an own Konto when missing).
async fn wertabgabe_konto(
    ctx: &mut Ctx,
    plan: &journal::Plan,
    betrieb: Uuid,
    gesellschafter: Option<Uuid>,
) -> Result<String, Error> {
    let Some(g) = gesellschafter else {
        return plan.konto_der_regel("2131");
    };
    let (entnahme, name): (String, String) =
        sqlx::query_as("select entnahme_konto, name from gesellschafter where id = $1")
            .bind(g)
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(|| not_found("Gesellschafter", "Diesen Gesellschafter"))?;
    let nr: u32 = entnahme.parse().map_err(internal)?;
    let konto = (nr
        + if plan.version.kennung == regeln::KONTENRAHMEN {
            30
        } else {
            80
        })
    .to_string();
    if !plan.konten.contains_key(&konto) {
        sqlx::query(
            "insert into konto_eigen (mandant_id, betrieb_id, nummer, art, bezeichnung, angelegt_am) values ($1, $2, $3, 'eigenkapital', $4, $5)",
        )
        .bind(ctx.target.id())
        .bind(betrieb)
        .bind(&konto)
        .bind(format!("Unentgeltliche Wertabgaben {name}"))
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    Ok(konto)
}

/// The kind of an activated asset is asked: it decides the Konto, the balance sheet item and the
/// Abschreibung (kb anlagenverzeichnis-und-afa.md, "Folgen für die Software"); nothing is booked
/// on an Anlagekonto without it.
fn art_fehlt(n: usize, arten: &[crate::anlage::Anlageart], falsch: Option<&str>) -> Error {
    let liste: Vec<&str> = arten.iter().map(|a| a.schluessel.as_str()).collect();
    let (en, de) = match falsch {
        Some(s) => (
            format!("line {n}: {s} is no kind of asset"),
            format!("Zeile {n}: {s} ist keine Art eines Anlageguts."),
        ),
        None => (
            format!(
                "line {n}: the asset is activated; its kind decides the Konto, the balance sheet item and the Abschreibung"
            ),
            format!(
                "Zeile {n}: Das Wirtschaftsgut wird aktiviert; seine Art entscheidet über Konto, Bilanzposten und Abschreibung."
            ),
        ),
    };
    validation(en, de)
        .next(format!("Give wirtschaftsgut.art, one of: {}", liste.join(", ")))
        .next_de(format!("Gib die Art an, eine von: {}", liste.join(", ")))
}

/// A part not usable on its own: the Anlage it belongs to and its remaining useful life at the
/// beginning of the year, which the person confirms (proposal from the plan). Returns the Konto
/// of that Anlage, its id and the remaining years.
async fn teil_von(
    ctx: &mut Ctx,
    n: usize,
    w: &WirtschaftsgutEingabe,
    tag: NaiveDate,
) -> Result<(String, Uuid, u32), Error> {
    let Some(id) = w.gehoert_zu else {
        return Err(validation(
            format!("line {n}: a part not usable on its own belongs to the asset it is used with; name that asset"),
            format!("Zeile {n}: Ein Teil, das nicht selbständig nutzbar ist, gehört zu dem Anlagegut, mit dem es genutzt wird; nenne dieses Anlagegut."),
        )
        .next("Give wirtschaftsgut.gehoert_zu: the anlage_id (asset.list).")
        .next_de("Wähle das Anlagegut aus dem Anlagenverzeichnis"));
    };
    let row: Option<(String, NaiveDate, Option<i32>)> = sqlx::query_as(
        "select coalesce((select x.konto from anlage_aenderung x where x.anlage_id = a.id and x.art = 'fertigstellung' order by x.nr desc limit 1), a.konto),
                coalesce((select x.fertig_am from anlage_aenderung x where x.anlage_id = a.id and x.art = 'fertigstellung' order by x.nr desc limit 1), a.lieferung),
                coalesce((select x.jahre from anlage_aenderung x where x.anlage_id = a.id and x.art in ('nutzungsdauer', 'fertigstellung') order by x.nr desc limit 1), a.jahre)
           from anlage a where a.id = $1 and a.behandlung = 'anlage'
            and not exists (select 1 from anlage_aenderung x where x.anlage_id = a.id and x.art = 'abgang')",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    let Some((konto, lieferung, Some(jahre))) = row else {
        return Err(validation(
            format!("line {n}: the asset named is no Anlage of the Verzeichnis with a useful life (or it has left)"),
            format!(
                "Zeile {n}: Das genannte Anlagegut ist keine Anlage des Verzeichnisses mit Nutzungsdauer (oder ist abgegangen)."
            ),
        ));
    };
    let monat = crate::sperre::wj_monat(ctx, tag).await?;
    let vergangen = crate::sperre::wj_jahr(tag, monat) - crate::sperre::wj_jahr(lieferung, monat);
    let vorschlag = (jahre - vergangen).max(1);
    match w.restnutzungsdauer {
        Some(r) if r > 0 => Ok((konto, id, r)),
        _ => Err(validation(
            format!("line {n}: confirm the remaining useful life of the asset at the beginning of the year; proposal {vorschlag} years"),
            format!("Zeile {n}: Bestätige die Restnutzungsdauer des Anlageguts zu Beginn des Jahres; Vorschlag {vorschlag} Jahre."),
        )
        .next(format!("Give wirtschaftsgut.restnutzungsdauer, e.g. {vorschlag}."))
        .next_de(format!("Restnutzungsdauer angeben, Vorschlag {vorschlag} Jahre"))),
    }
}

/// The refusal of a line used partly privately, by the code of [`crate::ausgaben::mitbenutzung`].
fn mitbenutzung_abgelehnt(n: usize, code: &str) -> Error {
    match code {
        "gesellschaft" => validation(
            format!("line {n}: the private use at a company is not booked by Decuma: whether it is Entgelt, Arbeitslohn or a verdeckte Gewinnausschüttung is a person's decision"),
            format!("Zeile {n}: Die private Nutzung bei einer Gesellschaft bucht Decuma nicht selbst: ob Entgelt, Arbeitslohn oder verdeckte Gewinnausschüttung, entscheidet eine Person."),
        )
        .next("Book the Beleg without mitbenutzung and record the private use separately.")
        .next_de("Buche den Beleg ohne Angabe zur privaten Nutzung und halte die private Nutzung gesondert fest."),
        "gesellschafter" => validation(
            format!("line {n}: a private share of a Personengesellschaft is booked for the Gesellschafter who uses privately; name him"),
            format!("Zeile {n}: Der private Anteil einer Personengesellschaft wird für den Gesellschafter gebucht, der privat nutzt; nenne ihn."),
        )
        .next("Give mitbenutzung.gesellschafter_id (gesellschafter.list).")
        .next_de("Wähle den Gesellschafter, der privat nutzt"),
        "natuerliche_person" => validation(
            format!("line {n}: say whether the Gesellschafter who uses privately is a natürliche Person"),
            format!("Zeile {n}: Gib an, ob der Gesellschafter, der privat nutzt, eine natürliche Person ist."),
        )
        .next("Give mitbenutzung.natuerliche_person.")
        .next_de("Angeben, ob er eine natürliche Person ist"),
        "keine_natuerliche_person" | "entgelt" => validation(
            format!("line {n}: a use by a Gesellschafter who is no natürliche Person or who pays for it is not booked by Decuma (Mindestbemessungsgrundlage, § 10 Abs. 5 Satz 1 Nr. 1 UStG)"),
            format!("Zeile {n}: Die Nutzung durch einen Gesellschafter, der keine natürliche Person ist oder dafür zahlt, bucht Decuma nicht selbst (Mindestbemessungsgrundlage, § 10 Abs. 5 Satz 1 Nr. 1 UStG)."),
        )
        .next("That depends on your case. Decuma does not decide it. Book it by hand (buchung.post).")
        .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche es von Hand."),
        "zuordnung" => validation(
            format!("line {n}: say how the object is assigned to the business: ganz, anteilig or keine"),
            format!("Zeile {n}: Gib an, wie der Gegenstand dem Unternehmen zugeordnet ist: ganz, anteilig oder gar nicht."),
        ),
        _ => validation(
            format!("line {n}: the business share is a percentage from 0 to 100"),
            format!("Zeile {n}: Der unternehmerische Anteil liegt zwischen 0 und 100 Prozent."),
        ),
    }
}

/// Splits the lines of a capture used partly privately: the business share stays on its Konto and
/// as Vorsteuer, the rest is a withdrawal on `entnahme` (kb gemischte-nutzung, "Fragt nach").
fn mitbenutzung_aufteilen(zeilen: &mut Vec<Line>, m: crate::ausgaben::Mitbenutzung, entnahme: String) {
    use crate::ausgaben::Mitbenutzung as M;
    use journal::Rolle as R;
    let privat = |x: &mut Line| {
        x.konto = entnahme.clone();
        x.rolle = None;
        x.steuerschluessel = None;
        x.steuerschluessel_ab = None;
        x.meldedatum = None;
        x.kostenstelle_id = None;
    };
    match m {
        M::OhneVorsteuer | M::Ganz(_) => {}
        M::Privat => {
            for x in zeilen
                .iter_mut()
                .filter(|x| matches!(x.rolle, Some(R::Basis | R::NichtAbziehbar)))
            {
                privat(x);
            }
        }
        M::Anteilig(p) => {
            let Some(i) = zeilen.iter().position(|x| x.rolle == Some(R::Basis)) else {
                return;
            };
            let j = zeilen
                .iter()
                .position(|x| matches!(x.rolle, Some(R::Vorsteuer | R::NichtAbziehbar)));
            let (n, v, rest) =
                crate::ausgaben::anteil_aufteilen(zeilen[i].betrag, j.map_or(Betrag::ZERO, |j| zeilen[j].betrag), p);
            zeilen[i].betrag = n;
            if let Some(j) = j {
                zeilen[j].betrag = v;
            }
            if rest > Betrag::ZERO {
                let mut x = zeilen[i].clone();
                privat(&mut x);
                x.betrag = rest;
                zeilen.push(x);
            }
        }
    }
}

/// Vorsteuer of a gift (§ 15 Abs. 1a UStG, Abschnitt 15.6 Abs. 4 and 5 UStAE; kb
/// betriebsausgaben-abzugsbeschraenkungen.md, "Folgen für die Software"; case est-ba-017): when this
/// gift takes the net sum of the gifts to its recipient in the calendar year above the Freigrenze,
/// its Vorsteuer is not deductible and the Vorsteuer still deducted for the earlier gifts is reduced
/// in this Buchung (negative Kennzahl 66 in this period; earlier periods stay unchanged); the gifts
/// of the recipient move to the Konto of gifts not deductible. Low-value give-aways without a
/// recipient are not summed per recipient.
async fn geschenk_vorsteuer(
    ctx: &mut Ctx,
    e: &Erfassung,
    betrieb: Uuid,
    plan: &journal::Plan,
    tag: NaiveDate,
    zeilen: &mut Vec<Line>,
) -> Result<(), Error> {
    use decuma_einkommensteuer::betriebsausgaben::{GiftVat, gift_vorsteuer};
    use journal::Rolle as R;
    let Some(empfaenger) = e.gift.as_ref().map(|g| g.recipient.trim()).filter(|r| !r.is_empty()) else {
        return Ok(());
    };
    let Some(vi) = zeilen.iter().position(|x| x.rolle == Some(R::Vorsteuer)) else {
        return Ok(());
    };
    let Some(bi) = zeilen.iter().position(|x| x.rolle == Some(R::Basis)) else {
        return Ok(());
    };
    let regeln = crate::regeln::version(ctx, "einkommensteuer", "betriebsausgaben", tag).await?;
    let p = decuma_einkommensteuer::Parameter::aus_inhalt(tag.year(), &serde_json::Value::Array(regeln.inhalt));
    // The earlier gifts to the recipient in the year: their net, the Vorsteuer still deducted (an
    // earlier reduction already counted), the first day, and what still stands on the Konto of
    // deductible gifts (moved to the Konto of gifts not deductible, est-ba-019). ponytail: by the day
    // of the Buchung.
    let abziehbar_konto = plan.konto_der_regel("6610")?;
    let (netto, vorsteuer, erster, auf_abziehbar): (Option<Betrag>, Option<Betrag>, Option<NaiveDate>, Option<Betrag>) = sqlx::query_as(
        "select sum(case when l.rolle = 'basis' then (case when l.seite = 'soll' then l.betrag else -l.betrag end) end),
                sum(case when l.rolle = 'vorsteuer' then (case when l.seite = 'soll' then l.betrag else -l.betrag end) end),
                min(b.datum),
                sum(case when l.konto = $4 then (case when l.seite = 'soll' then l.betrag else -l.betrag end) end)
           from buchung b join buchungszeile l on l.buchung_id = b.id
          where b.betrieb_id = $1 and b.datum between make_date($2, 1, 1) and make_date($2, 12, 31)
            and lower(trim(b.erfassung->'gift'->>'recipient')) = lower($3)
            and b.storno_von is null and not exists(select 1 from buchung s where s.storno_von = b.id)",
    )
    .bind(betrieb)
    .bind(tag.year())
    .bind(empfaenger)
    .bind(&abziehbar_konto)
    .fetch_one(ctx.db())
    .await?;
    let vorsteuer_frueher = vorsteuer.unwrap_or_default();
    let fehlt = |f: decuma_einkommensteuer::Fehlt| internal(f.to_string());
    let r = gift_vorsteuer(
        &p,
        &[
            GiftVat {
                recipient: empfaenger.into(),
                given: erster.unwrap_or(tag).min(tag),
                net: netto.unwrap_or_default(),
                vat: vorsteuer_frueher,
            },
            GiftVat {
                recipient: empfaenger.into(),
                given: tag,
                net: zeilen[bi].betrag,
                vat: zeilen[vi].betrag,
            },
        ],
    )
    .map_err(fehlt)?;
    if !r[1].deductible.is_zero() {
        return Ok(());
    }
    let nicht = plan.konto_der_regel("6620")?;
    let vk = zeilen[vi].konto.clone();
    zeilen[vi].konto = nicht.clone();
    zeilen[vi].rolle = Some(R::NichtAbziehbar);
    zeilen[bi].konto = nicht.clone();
    let korrektur = -r[1].correction;
    if korrektur > Betrag::ZERO {
        let mut haben = zeilen[vi].clone();
        haben.konto = vk;
        haben.rolle = Some(R::Vorsteuer);
        haben.seite = journal::Seite::Haben;
        haben.betrag = korrektur;
        haben.kostenstelle_id = None;
        let mut soll = haben.clone();
        soll.konto = nicht.clone();
        soll.seite = journal::Seite::Soll;
        soll.rolle = None;
        soll.steuerschluessel = None;
        soll.steuerschluessel_ab = None;
        soll.meldedatum = None;
        zeilen.push(soll);
        zeilen.push(haben);
    }
    let umbuchen = auf_abziehbar.unwrap_or_default();
    if umbuchen > Betrag::ZERO {
        let mut soll = zeilen[bi].clone();
        soll.rolle = None;
        soll.steuerschluessel = None;
        soll.steuerschluessel_ab = None;
        soll.meldedatum = None;
        soll.kostenstelle_id = None;
        soll.konto = nicht;
        soll.seite = journal::Seite::Soll;
        soll.betrag = umbuchen;
        let mut haben = soll.clone();
        haben.konto = abziehbar_konto;
        haben.seite = journal::Seite::Haben;
        zeilen.push(soll);
        zeilen.push(haben);
    }
    Ok(())
}

/// After the Storno of a gift (est-ba-020): when the recipient's gifts of the year had crossed the
/// Freigrenze and the remaining ones no longer do, the counter-entries are proposed, never booked
/// silently, and the Voranmeldungen to correct are named.
pub(crate) async fn geschenk_storno_hinweis(ctx: &mut Ctx, id: Uuid) -> Result<(), Error> {
    let row: Option<(Uuid, NaiveDate, Option<String>)> =
        sqlx::query_as("select betrieb_id, datum, erfassung->'gift'->>'recipient' from buchung where id = $1")
            .bind(id)
            .fetch_optional(ctx.db())
            .await?;
    let Some((betrieb, datum, Some(empfaenger))) = row.filter(|r| r.2.as_deref().is_some_and(|e| !e.trim().is_empty()))
    else {
        return Ok(());
    };
    // The gifts left: their net, and whether a crossing booked a reduction or a reclass (a line
    // without a role) among them; the periods of their Vorsteuer lines.
    let (netto, gekreuzt, perioden): (Option<Betrag>, bool, Vec<String>) = sqlx::query_as(
        "select sum(case when l.rolle = 'basis' then (case when l.seite = 'soll' then l.betrag else -l.betrag end) end),
                coalesce(bool_or(l.rolle is null and l.seite = 'haben' or l.rolle = 'vorsteuer' and l.seite = 'haben'), false),
                coalesce(array_agg(distinct to_char(l.meldedatum, 'YYYY-MM')) filter (where l.meldedatum is not null), '{}')
           from buchung b join buchungszeile l on l.buchung_id = b.id
          where b.betrieb_id = $1 and b.datum between make_date($2, 1, 1) and make_date($2, 12, 31)
            and lower(trim(b.erfassung->'gift'->>'recipient')) = lower(trim($3))
            and b.storno_von is null and not exists(select 1 from buchung s where s.storno_von = b.id)",
    )
    .bind(betrieb)
    .bind(datum.year())
    .bind(&empfaenger)
    .fetch_one(ctx.db())
    .await?;
    let regeln = crate::regeln::version(ctx, "einkommensteuer", "betriebsausgaben", datum).await?;
    let p = decuma_einkommensteuer::Parameter::aus_inhalt(datum.year(), &serde_json::Value::Array(regeln.inhalt));
    let grenze = p.d("geschenke", "freigrenze").map_err(|f| internal(f.to_string()))?;
    if !gekreuzt || netto.unwrap_or_default() > grenze {
        return Ok(());
    }
    let mut perioden = perioden;
    perioden.push(format!("{:04}-{:02}", datum.year(), datum.month()));
    perioden.sort();
    perioden.dedup();
    let liste = perioden.join(", ");
    ctx.warn(
        "gift_storno_correction",
        &format!(
            "The gifts to {e} left in the year no longer exceed the Freigrenze: their Vorsteuer is deductible again and they belong on the Konto of deductible gifts. Proposed counter-entry: move them back from the Konto of gifts not deductible and book back the reduced Vorsteuer (buchung.post). Correct the Voranmeldungen of {liste} where already filed.",
            e = empfaenger.trim()
        ),
        &format!(
            "Die verbliebenen Geschenke an {e} im Jahr liegen nicht mehr über der Freigrenze: ihre Vorsteuer ist wieder abziehbar und sie gehören auf das Konto der abziehbaren Geschenke. Vorschlag für die Gegenbuchung: vom Konto der nicht abziehbaren Geschenke zurückbuchen und die geminderte Vorsteuer zurückbuchen. Berichtige die Voranmeldungen {liste}, soweit schon übermittelt.",
            e = empfaenger.trim()
        ),
    );
    Ok(())
}

/// Gifts and clothing (kb einkommensteuer/betriebsausgaben-abzugsbeschraenkungen.md, "Folgen für die
/// Software"): a gift names its recipient or is marked as give-aways booked together (§ 4 Abs. 7 EStG,
/// R 4.11 Abs. 2 EStR); clothing books only as typical work clothing, civil clothing is private
/// (§ 12 Nr. 1 EStG, H 12.1 EStH).
fn begrenzt_pruefen(e: &Erfassung, kategorie: Option<&str>) -> Result<(), Error> {
    match kategorie {
        Some("geschenk") if !e.gift.as_ref().is_some_and(|g| !g.recipient.trim().is_empty() || g.scatter_items) => Err(validation(
            "a gift needs its recipient (gift: recipient), or the mark of low-value give-aways booked together (gift: scatter_items)",
            "Ein Geschenk braucht seinen Empfänger (gift: recipient) oder die Kennzeichnung geringwertiger Streuartikel als Sammelbuchung (gift: scatter_items).",
        )
        .next("Enter the recipient; a gift without a recipient is not deductible.")
        .next_de("Trag den Empfänger ein; ein Geschenk ohne Empfänger ist nicht abziehbar.")),
        Some("kleidung") => match e.typical_work_clothing {
            Some(true) => Ok(()),
            Some(false) => Err(validation(
                "civil clothing is a private expense, even when worn only at work (§ 12 Nr. 1 EStG)",
                "Bürgerliche Kleidung ist privat, auch wenn du sie nur bei der Arbeit trägst (§ 12 Nr. 1 EStG).",
            )
            .next("Close the Vorgang with grund privat; paid from the business account it is an Entnahme.")
            .next_de("Erledige den Vorgang mit grund privat; vom Geschäftskonto gezahlt ist es eine Entnahme.")),
            None => Err(validation(
                "state whether it is typical work clothing that cannot be worn privately (typical_work_clothing)",
                "Gib an, ob es typische Berufskleidung ist, die nicht auch privat getragen werden kann (typical_work_clothing).",
            )
            .next("Answer typical_work_clothing with true or false.")
            .next_de("typical_work_clothing mit true oder false beantworten")),
        },
        _ => Ok(()),
    }
}

/// A service of an issuer in Northern Ireland (USt-IdNr. XI) is no service of another member
/// state: Northern Ireland belongs to the Gemeinschaftsgebiet only for goods (§ 13b Abs. 7 Satz 2
/// UStG; Abschnitt 1.10 Abs. 2 Satz 2 UStAE; kb reverse-charge-eingangsleistungen.md, Regel 5;
/// catalog ustva-rc-steuerschuldner-008): a line of § 13b Abs. 1 (RC_EU_, Kennzahl 46/47) for
/// such an issuer is refused, the outside-EU Kategorie (Kennzahl 84/85) is the next step.
pub fn eu_service_for_xi(n: usize, key: &str, xi: bool) -> Result<(), Error> {
    if !(xi && key.starts_with("RC_EU_")) {
        return Ok(());
    }
    Err(validation(
        format!("line {n}: the issuer has a USt-IdNr. of Northern Ireland (XI); a service from there is no service from another EU member state"),
        format!("Zeile {n}: Der Aussteller hat eine USt-IdNr. aus Nordirland (XI); eine sonstige Leistung von dort ist keine Leistung aus einem anderen EU-Staat."),
    )
    .next("Capture the line with the Kategorie for a service from outside the EU (the tax is yours to owe there too).")
    .next_de("Erfasse die Zeile mit der Kategorie für eine Leistung von außerhalb der EU; auch dort schuldest du die Steuer."))
}

/// A Kategorie whose lines all show one rate it asks about (`rueckfrage_einziger_satz`): a
/// restaurant Beleg from 2026 with 19 percent on Speisen or a flat "Speisen und Getränke" (kb
/// umsatzsteuer/bewirtung-und-gemischt-genutzte-kosten.md, "Ergebnis", Restaurant; § 12 Abs. 2
/// Nr. 15, § 14c Abs. 1 UStG; catalog ustva-vst-028): no proposal, nothing in Kennzahl 66, the
/// next step is a corrected invoice. The person's statement that only drinks were served lifts it.
/// The question of `rueckfrage_einziger_satz` when every rate of the Kategorie's lines is its rate.
pub fn einziger_satz<'a>(k: &'a regeln::KategorieRegel, saetze: &[String]) -> Option<&'a regeln::SatzFrage> {
    k.rueckfrage_einziger_satz
        .iter()
        .find(|f| !saetze.is_empty() && saetze.iter().all(|s| *s == f.satz))
}

/// A Beleg with itemised positions is checked per position (reading::reading_checks), and a line
/// without Vorsteuer claims no deduction: neither asks.
fn einziger_satz_pruefen(
    e: &Erfassung,
    zeilen: &[ZeileErfassung],
    kategorien: &[regeln::KategorieRegel],
    einzeln: bool,
) -> Result<(), Error> {
    if einzeln || e.bewirtung.as_ref().is_some_and(|b| b.only_drinks) {
        return Ok(());
    }
    for k in kategorien.iter().filter(|k| !k.rueckfrage_einziger_satz.is_empty()) {
        let saetze: Vec<String> = zeilen
            .iter()
            .filter(|z| z.kategorie.as_deref() == Some(k.schluessel.as_str()) && !ohne_vorsteuer(z))
            .map(|z| satz_text(z.steuersatz))
            .collect();
        if let Some(f) = einziger_satz(k, &saetze) {
            return Err(validation(
                format!(
                    "Kategorie {}: every line shows {} percent; the Beleg is asked about, no proposal",
                    k.schluessel, f.satz
                ),
                f.frage.clone(),
            )
            .next("Ask the issuer for a corrected invoice; if only drinks were served, capture it again with bewirtung.only_drinks.")
            .next_de("Fordere beim Aussteller eine berichtigte Rechnung an; wurden nur Getränke abgegeben, erfasse den Beleg erneut mit dieser Angabe."));
        }
    }
    Ok(())
}

/// A restaurant Beleg from 2026 captured by hand (kb umsatzsteuer/bewirtung-und-gemischt-genutzte-
/// kosten.md, "Ergebnis", Erfassung von Hand; re-lesen-013): while its reading's finding of a dish
/// at 19 percent holds the case, no line at that rate (only the tax legally owed is Vorsteuer, §
/// 12 Abs. 2 Nr. 15 UStG, Abschnitt 15.2 Abs. 1 UStAE); both rates without itemised positions book
/// as captured with the hint of BMF vom 19.11.2025, Rn. 6. One rate alone asks (einziger_satz_pruefen).
/// A line without Vorsteuer (VST_KEINE) claims no deduction (Abschnitt 15.2 Abs. 1 Satz 1, 2 UStAE).
fn ohne_vorsteuer(z: &ZeileErfassung) -> bool {
    z.steuerschluessel.as_deref() == Some(regeln::VST_KEINE)
}

/// Returns whether the Beleg's Belegdaten name itemised positions.
async fn bewirtung_von_hand(
    ctx: &mut Ctx,
    e: &Erfassung,
    zeilen: &[ZeileErfassung],
    kategorien: &[regeln::KategorieRegel],
) -> Result<bool, Error> {
    let Some(satz) = kategorien
        .iter()
        .find(|k| k.schluessel == "bewirtung")
        .and_then(|k| k.rueckfrage_einziger_satz.first())
        .map(|f| f.satz.clone())
    else {
        return Ok(false);
    };
    let bewirtung: Vec<String> = zeilen
        .iter()
        .filter(|z| z.kategorie.as_deref() == Some("bewirtung") && !ohne_vorsteuer(z))
        .map(|z| satz_text(z.steuersatz))
        .collect();
    if bewirtung.is_empty() {
        return Ok(false);
    }
    let felder = match e.beleg_id {
        Some(b) => eingang::verlauf(ctx, b).await?.into_iter().next().map(|d| d.felder),
        None => None,
    };
    if let Some(b) = e.beleg_id
        && bewirtung.contains(&satz)
    {
        let gehalten: bool = sqlx::query_scalar(
            "select coalesce(v.held ? $2, false) from beleg b join vorgang v on v.id = b.vorgang_id where b.id = $1",
        )
        .bind(b)
        .bind(crate::reading::FindingCode::BewirtungFoodStandardRate.as_str())
        .fetch_optional(ctx.db())
        .await?
        .unwrap_or(false);
        if gehalten {
            let (en, de) = crate::reading::FindingCode::BewirtungFoodStandardRate.text();
            return Err(Error::new(Code::Conflict, en).de(de)
                .next(format!("Capture no line at {satz} percent with Vorsteuer for this Beleg until a corrected invoice is read (beleg.read_again), or correct the position in the Belegdaten if it is no dish (beleg_data.correct); a capture without Vorsteuer (VST_KEINE) is possible."))
                .next_de(format!("Erfasse für diesen Beleg keine Zeile mit {satz} Prozent mit Vorsteuer, bis eine berichtigte Rechnung gelesen ist, oder korrigiere die Position in den Belegdaten, wenn sie keine Speise ist; ohne Vorsteuer kannst du ihn erfassen.")));
        }
    }
    let einzeln = felder.is_some_and(|f| !f.positions.is_empty());
    if !einzeln && bewirtung.iter().any(|s| *s != satz) && bewirtung.contains(&satz) {
        let (en, de) = crate::reading::FindingCode::BewirtungItemsUnclear.text();
        ctx.warn(crate::reading::FindingCode::BewirtungItemsUnclear.as_str(), en, de);
    }
    Ok(einzeln)
}

/// `name_missing`: nothing is deductible until the bill with the own name is there (BMF-Schreiben vom 19.11.2025,
/// Rn. 12; catalog re-lesen-023, number 2).
fn bewirtung_aufteilen(
    e: &Erfassung,
    zeilen: &mut Vec<Line>,
    nicht_abziehbar: String,
    name_missing: bool,
) -> Result<(), Error> {
    let ok = e
        .bewirtung
        .as_ref()
        .is_some_and(|b| !b.anlass.trim().is_empty() && b.teilnehmer.iter().any(|t| !t.trim().is_empty()));
    if !ok {
        return Err(validation(
            "a Bewirtung needs its occasion and participants (bewirtung: anlass, teilnehmer)",
            "Eine Bewirtung braucht Anlass und Teilnehmer (bewirtung: anlass, teilnehmer).",
        )
        .next("Enter occasion and participants; without a business occasion it is no business expense: close the Vorgang with grund privat.")
        .next_de("Trag Anlass und Teilnehmer ein; ohne geschäftlichen Anlass ist es keine Betriebsausgabe: erledige den Vorgang mit grund privat."));
    }
    let Some(i) = zeilen.iter().position(|z| z.rolle == Some(journal::Rolle::Basis)) else {
        return Ok(());
    };
    // The whole gross: also the tax that is no Vorsteuer, which stands on the same Konto.
    if name_missing {
        let konto = zeilen[i].konto.clone();
        for z in zeilen.iter_mut().filter(|z| z.konto == konto) {
            z.konto = nicht_abziehbar.clone();
        }
        return Ok(());
    }
    let (abziehbar, nicht) = crate::ausgaben::bewirtung(zeilen[i].betrag, Betrag::from(70));
    zeilen[i].betrag = abziehbar;
    if nicht > Betrag::ZERO {
        let mut n = zeilen[i].clone();
        n.konto = nicht_abziehbar;
        n.betrag = nicht;
        zeilen.insert(i + 1, n);
    }
    Ok(())
}

/// The amount a Command that captures Belegdaten counts against the delegation limit and a
/// condition of the Freigaberichtlinie, on every route (`buchung.record`, from a bank line, in the
/// Kassenbuch): the capture's gross in euro, none for another currency or a line without amount.
pub fn capture_amount(e: &Erfassung) -> Option<Betrag> {
    <Erfassen as Command>::betrag(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// kb buchfuehrung/belegfunktion-und-aufbewahrung.md, Nummer 3a, "Wirkung des Monatsletzten" and
    /// "Wechsel im Monat" (§ 13b Abs. 4 Satz 2 UStG, § 27 Abs. 1 Satz 1 UStG): the day of a single
    /// supply decides its period, so "whole month" beside another day is refused, not booked on the
    /// last day.
    #[test]
    fn whole_month_beside_another_day_is_refused() {
        let d = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let mut e = BelegdatenEingabe {
            whole_month: Some(true),
            leistungsdatum: Some(d("2026-06-05")),
            supply_from: Some(d("2026-06-01")),
            supply_to: Some(d("2026-06-30")),
            ..Default::default()
        };
        let r = e.clone().days_from_periods();
        assert_eq!(r.map_err(|x| x.code), Err(Code::Validation));
        e.leistungsdatum = Some(d("2026-06-30"));
        e.days_from_periods().unwrap();
        assert_eq!(e.leistungsdatum, Some(d("2026-06-30")));
    }
}

#[cfg(test)]
mod correction {
    use super::*;

    /// The correction knows no list of fields: whatever the record holds and the payload does not
    /// give stays, also a field the payload type (and the app) does not know, also in a line.
    #[test]
    fn a_field_unknown_to_the_payload_stays() {
        let recorded = serde_json::json!({ "added_later": { "wert": "x" }, "leistung": { "wert": "a" },
            "zeilen": [{ "brutto": { "wert": "119.00" }, "added_later": { "wert": "y" } }] });
        let given = serde_json::json!({ "leistung": { "wert": "b" }, "added_later": null,
            "zeilen": [{ "kategorie": { "wert": "k" } }] });
        let x = over(recorded.clone(), given, "zeilen", &[]);
        assert_eq!(
            x,
            serde_json::json!({ "added_later": { "wert": "x" }, "leistung": { "wert": "b" },
                "zeilen": [{ "brutto": { "wert": "119.00" }, "kategorie": { "wert": "k" }, "added_later": { "wert": "y" } }] })
        );
        // Every field a record can hold, whatever the payload type lists: kept as it was.
        let nothing = serde_json::to_value(BelegdatenEingabe::default().felder()).unwrap();
        let schema = serde_json::to_value(schemars::schema_for!(Felder)).unwrap();
        let all: serde_json::Map<String, Value> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(|k| (k.clone(), serde_json::json!({ "wert": k })))
            .collect();
        assert!(all.len() > 20, "{all:?}");
        assert_eq!(
            over(Value::Object(all.clone()), nothing, "zeilen", &[]),
            Value::Object(all)
        );
    }
}

/// What a capture takes from the reading about the period: positions with periods of their own captured in one row
/// leave the day open with their sections; only the beginning stated proposes nothing (re-lesen-021, numbers 8, 10).
#[test]
fn the_day_of_several_sections_or_of_half_a_period_stays_open() {
    let day = |t: &str| t.parse::<NaiveDate>().unwrap();
    let feld = |t: &str| {
        Some(Feld {
            wert: day(t),
            zustand: Zustand::Gelesen,
        })
    };
    let line = |from: &str, to: &str| ZeileFelder {
        supply_from: feld(from),
        supply_to: feld(to),
        leistungsdatum: feld(to),
        ..Default::default()
    };
    let read = Felder {
        zeilen: vec![line("2026-03-01", "2026-03-31"), line("2026-04-01", "2026-04-30")],
        leistungsdatum: feld("2026-04-30"),
        ..Default::default()
    };
    let rows = |n: usize| -> BelegdatenEingabe {
        serde_json::from_value(
            serde_json::json!({ "rows": vec![serde_json::json!({ "netto": "50.00", "steuersatz": "19" }); n] }),
        )
        .unwrap()
    };
    let mut one = rows(1);
    one.complete_from(&read, true).unwrap();
    assert_eq!((one.leistungsdatum, one.supply_sections.len()), (None, 2));
    // As the app sends it: the day read of the whole invoice is none of the merged rows.
    let mut merged = rows(1);
    merged.leistungsdatum = Some(day("2026-04-30"));
    merged.complete_from(&read, true).unwrap();
    assert_eq!((merged.leistungsdatum, merged.supply_sections.len()), (None, 2));
    let mut two = rows(2);
    two.complete_from(&read, true).unwrap();
    assert_eq!(
        two.zeilen.iter().map(|z| z.leistungsdatum).collect::<Vec<_>>(),
        [Some(day("2026-03-31")), Some(day("2026-04-30"))]
    );
    let mut half = rows(1);
    half.periods_read(&Felder {
        supply_from: feld("2026-03-15"),
        ..Default::default()
    });
    assert!(half.read_period_open && half.read_period_end.is_none());
}
