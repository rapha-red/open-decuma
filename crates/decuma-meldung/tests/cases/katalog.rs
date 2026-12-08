// Serde reads every field of the catalog format; not all of them are inputs of the product.
#![allow(dead_code)]

//! Runner of the ported case catalog of the knowledge base (`tests/cases/katalog`, format of the
//! catalog kept: `mandant`, `vorgaenge` in domain terms, `erwartet.zeitraum` per period, named
//! rounding variants). The treatments are mapped to Steuerschlüssel here and nowhere else; the
//! expected values are never touched. A case the engine disagrees with is listed with our
//! derivation in `tests/cases/katalog/abweichungen.toml` and does not fail the run until it passes.

use decuma_buchhaltung::zahlungsdienstleister::{
    Advance, PayoutDays, ProviderContract, Supply, Terms, Unsettled, receipt_day,
};
use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, NaiveDate};
use decuma_buchhaltung::kleinunternehmer::{Lage, lage};
use decuma_buchhaltung::regeln::steuer_aus_netto;
use decuma_buchhaltung::supply_date::{MonthPayment, Span};
use decuma_core::{Betrag, Uuid};
use decuma_meldung::formular;
use serde::Deserialize;

use crate::Gedeckt;
use crate::regeln::Regeln;
use crate::ustva::{self, Buchung, Gegeben, Zahlung};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KFall {
    id: String,
    #[serde(default)]
    #[allow(dead_code)]
    klasse: Option<String>,
    quelle_kb: String,
    norm: String,
    gegeben: KGegeben,
    #[serde(default)]
    erwartet: BTreeMap<String, toml::Value>,
    #[serde(default)]
    erwartet_status: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    grund: Option<String>,
    #[serde(default)]
    erwartet_ablehnung: Option<bool>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct KGegeben {
    #[serde(default)]
    mandant: Mandant,
    #[serde(default)]
    vorgaenge: Vec<Vorgang>,
    /// One invoice asked about (ustva-rc-ohne-ausweis-001).
    #[serde(default)]
    vorgang: Option<toml::Value>,
    #[serde(default)]
    nur_arithmetik: bool,
    /// Several inputs of one rule, each with its own result (`erwartet.ergebnisse`).
    #[serde(default)]
    eingaben: Vec<toml::Value>,
    #[serde(default)]
    uebermittelt: Option<EinOderViele<Uebermittelt>>,
    /// A Buchung that was wrong from the start, reversed later (kb berichtigte-voranmeldung-und-153-ao.md,
    /// "Fehlerhafte Buchung in einem übermittelten Zeitraum").
    #[serde(default)]
    fehlbuchungen: Vec<Fehlbuchung>,
    #[serde(default)]
    jahreserklaerung: Option<Jahreserklaerung>,
    #[serde(default)]
    laufender_zeitraum: Option<String>,
    #[serde(default)]
    sondervorauszahlung: Option<Svz>,
    /// Values the person assigned by hand in a period (a journal line with a key): the Kennzahl
    /// and its amount.
    #[serde(default)]
    eingetragen: Option<Eingetragen>,
    // § 14c Abs. 2 UStG: the steps towards a correction (no input of the product).
    #[serde(default)]
    storno_dem_rechnungsempfaenger_zugegangen_am: Option<NaiveDate>,
    #[serde(default)]
    antrag_nach_14c_abs_2_satz_5_gestellt_am: Option<NaiveDate>,
    #[serde(default)]
    zustimmung_des_finanzamts: Option<toml::Value>,
    /// A document the case asks about (a credit note, own invoices): no Vorgang of the Voranmeldung;
    /// such cases are compared with the database (abweichungen.toml).
    #[serde(default)]
    dokument: Option<toml::Value>,
    #[serde(default)]
    dokumente: Option<toml::Value>,
    #[serde(default)]
    vorsteuerabzug_beim_rechnungsempfaenger: Option<bool>,
    #[serde(default)]
    vorsteuer_vom_rechnungsempfaenger_zurueckgezahlt_am: Option<NaiveDate>,
    /// The Buchung the product makes of the events (a split by private share, a partner's Konto).
    #[serde(default)]
    buchung_erwartet: Option<toml::Value>,
    /// "keine": the rule data of 2027 are not released (ustva-zr-005), the runner's year stays 2026 and
    /// the Meldung of a 2027 period refuses; "angelegt und freigegeben" (ustva-zr-006): the rule data
    /// valid in 2027.
    #[serde(default)]
    regeldaten_vordruck_2027: Option<String>,
    /// Periods named without events (the line 55 case of the 2025 catalog).
    #[serde(default)]
    zeitraeume: Vec<String>,
    /// Events of the master data over the years (a Verzicht and its revocations, ustva-ku-024).
    #[serde(default)]
    ereignisse: Vec<toml::Value>,
    #[serde(default)]
    warenbezuege: Vec<toml::Value>,
    /// Payments through a provider counted on the day of the payout so far (ustva-ist-014).
    #[serde(default)]
    zahlungen: Vec<ProviderPayment>,
    /// Credits asked which payment they refund (ustva-rc-erstattung-003).
    #[serde(default)]
    kontoumsaetze: Vec<toml::Value>,
    /// Belege of an issuer asked or not (ustva-rc-ohne-zeitpunkt-004), credit by its day (-guthaben-005).
    #[serde(default)]
    belege: Vec<toml::Value>,
    /// Answers about an Organschaft (ustva-organ-001).
    #[serde(default)]
    lagen: Vec<toml::Value>,
    // Stated once for every row (ustva-ist-019).
    #[serde(default)]
    angabe_einer_person: Option<String>,
    #[serde(default)]
    verbindung_seit: Option<NaiveDate>,
    #[serde(default)]
    auszahlung: Option<NaiveDate>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ProviderPayment {
    nr: u32,
    netto: Betrag,
    steuer: Betrag,
    kunde: NaiveDate,
    bank: NaiveDate,
}

#[derive(Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Mandant {
    #[serde(default)]
    art: String,
    /// "Rechnungen liegen mir in der Regel am Rechnungsdatum vor": the Voranmeldung cases state it
    /// off, so a Beleg caught up later is asked (on: re-eingang-049 of the invoice catalog).
    #[serde(default)]
    einstellung_rechnung_am_rechnungsdatum: Option<bool>,
    #[serde(default)]
    vorsteuerabzug: Option<String>,
    #[serde(default)]
    besteuerung: String,
    #[serde(default)]
    zeitraumart: String,
    #[serde(default)]
    dauerfristverlaengerung: bool,
    #[serde(default)]
    gesamtumsatz_vorjahr: Option<String>,
    #[serde(default)]
    gesamtumsatz_laufendes_jahr_vor_dem_vorgang: Option<String>,
    #[serde(default)]
    kleinunternehmer_im_vorjahr: bool,
    #[serde(default)]
    verzicht_nach_19_abs_3: Option<String>,
    #[serde(default)]
    kennzahl_70_bereits_gemeldet_in: Option<String>,
    #[serde(default)]
    dauerfristverlaengerung_gilt_letztmals_fuer: Option<String>,
    #[serde(default)]
    betrieb_eingestellt_am: Option<NaiveDate>,
    #[serde(default)]
    antrag_nach_20_ustg: Option<String>,
    #[serde(default)]
    umrechnung: Option<String>,
    #[serde(default)]
    schwelle_3a_abs_5: Option<String>,
    #[serde(default)]
    taetigkeit_seit: Option<String>,
    /// Recipient of Bauleistungen with a certificate: the treatment is a given of the event.
    #[serde(default)]
    taetigkeit: Option<String>,
    /// A Kleinunternehmer's facts on the Erwerbsschwelle (§ 1a Abs. 3 to 5 UStG).
    #[serde(default)]
    erwerbe_vorjahr: Option<Betrag>,
    #[serde(default)]
    erwerbe_laufendes_jahr_erwartet: Option<Betrag>,
    #[serde(default)]
    ust_idnr_gegenueber_lieferer_verwendet: Option<bool>,
    #[serde(default)]
    verzicht_auf_erwerbsschwelle: Option<bool>,
    /// What the contract with the payment provider says, and the day counted before.
    #[serde(default)]
    dienstleister: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    bisheriger_tag: Option<String>,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Vorgang {
    nr: u32,
    /// The kind of supply (a fee of a payment provider, of a platform or intermediary) and the
    /// Kategorie the capture uses, by its sentence: given facts of the catalog.
    #[serde(default)]
    leistungsart: Option<String>,
    #[serde(default)]
    kategorie: Option<String>,
    #[serde(default)]
    gegenpartei: Option<String>,
    /// The place of a service on site and the location of a Grundstück (§ 3a Abs. 3 UStG).
    #[serde(default)]
    ort_der_taetigkeit: Option<String>,
    #[serde(default)]
    grundstueck: Option<String>,
    richtung: String,
    #[serde(default)]
    behandlung: Option<String>,
    #[serde(default)]
    steuersatz: Option<String>,
    #[serde(default)]
    netto: Option<Betrag>,
    #[serde(default)]
    brutto: Option<Betrag>,
    #[serde(default)]
    steuer: Option<Betrag>,
    #[serde(default)]
    leistungsdatum: Option<NaiveDate>,
    /// The Rechnung names only the calendar month of the supply (`YYYY-MM`, § 31 Abs. 4 UStDV).
    #[serde(default)]
    leistungszeitraum: Option<String>,
    /// The time of the supply in the words of the Beleg (ustva-rc-monat-*).
    #[serde(default)]
    leistungszeitpunkt_auf_dem_beleg: Option<String>,
    /// A service performed over a span (§ 13b Abs. 3 UStG).
    #[serde(default)]
    leistung_von: Option<NaiveDate>,
    #[serde(default)]
    leistung_bis: Option<NaiveDate>,
    /// Refunds of a payment without an invoice (ustva-rc-erstattung-*).
    #[serde(default)]
    erstattungen: Vec<Refund>,
    // Prepaid credits (catalog ustva-rc-guthaben-*): what they are for, the day credited, their
    // use; and what a person confirmed once per issuer. No input of the product yet.
    #[serde(default)]
    guthaben_fuer: Option<String>,
    #[serde(default)]
    gutschrift: Option<NaiveDate>,
    #[serde(default)]
    verbrauch: Vec<toml::Value>,
    #[serde(default)]
    bestaetigt_je_aussteller: Option<String>,
    #[serde(default)]
    rechnungsdatum: Option<NaiveDate>,
    /// The day the Rechnung was received; `false`: no Rechnung is ever issued; a text: not recorded.
    #[serde(default)]
    rechnung_erhalten: Option<Erhalten>,
    /// Where the day of receipt came from (a proposal the person confirmed): prose, the day counts.
    #[serde(default)]
    #[allow(dead_code)]
    rechnung_erhalten_herkunft: Option<String>,
    /// The day the Beleg came into Decuma (catching up on past months).
    #[serde(default)]
    eingang_in_decuma: Option<NaiveDate>,
    /// The sale of an asset of the Anlagevermögen (§ 19 Abs. 2 Satz 2 UStG).
    #[serde(default)]
    anlagevermoegen: bool,
    #[serde(default)]
    zahlungen: Vec<KZahlung>,
    #[serde(default)]
    vorsteuerabzug: Option<String>,
    /// Mixed use: the assignment of an asset to the business (no input of the product).
    #[serde(default)]
    zuordnung: Option<String>,
    #[serde(default)]
    zu_vorgang: Option<u32>,
    #[serde(default)]
    wirksam_am: Option<NaiveDate>,
    /// What the customer owes after an objection to a self-billing credit note (the database
    /// proves the objection: credit_note.record_objection).
    #[serde(default)]
    #[allow(dead_code)]
    gesamtbetrag_danach: Option<Betrag>,
    /// The same per rate (not built: refused, ustva-kor-gutschrift-14-2-012).
    #[serde(default)]
    #[allow(dead_code)]
    gesamtbetrag_danach_je_steuersatz: Option<BTreeMap<String, Betrag>>,
    #[serde(default)]
    vereinbart_am: Option<NaiveDate>,
    #[serde(default)]
    gebucht_am: Option<NaiveDate>,
    #[serde(default)]
    erkannt_am: Option<NaiveDate>,
    #[serde(default)]
    betrag_fremdwaehrung: Option<String>,
    #[serde(default)]
    kurs: Option<String>,
    #[serde(default)]
    anzahlung: bool,
    #[serde(default)]
    unternehmerischer_anteil_prozent: Option<Betrag>,
    #[serde(default)]
    eust_entstanden_am: Option<NaiveDate>,
    /// Kleinunternehmer cases: the amount of a Rechnung and the Skonto deducted at payment.
    #[serde(default)]
    #[allow(dead_code)]
    betrag: Option<Betrag>,
    #[serde(default)]
    #[allow(dead_code)]
    skonto: Option<Betrag>,
    /// What the contract with the payment provider says.
    #[serde(default)]
    dienstleister: Option<String>,
    /// The order of a direct debit: never the receipt.
    #[serde(default)]
    #[allow(dead_code)]
    auftrag_der_lastschrift: Option<NaiveDate>,
    #[serde(default)]
    zahlung_des_kunden_an_zahlungsdienstleister: Option<KZahlung>,
    /// The payout of a payment through a provider.
    #[serde(default)]
    gutschrift_der_auszahlung_auf_bankkonto: Option<Auszahlung>,
    #[serde(default)]
    auslaendische_steuer: Option<Betrag>,
    #[serde(default)]
    steuer_gesetzlich: Option<Betrag>,
    #[serde(default)]
    steuer_ausgewiesen: Option<Betrag>,
    /// A net amount the invoice shows at a wrong rate (§ 14c cases); the base follows from brutto.
    #[serde(default)]
    #[allow(dead_code)]
    netto_ausgewiesen: Option<Betrag>,
    // The correction of a § 14c amount: Abs. 1 receipt and repayment, Abs. 2 the period named.
    #[serde(default)]
    berichtigte_rechnung_zugegangen_am: Option<NaiveDate>,
    #[serde(default)]
    rueckzahlung_noetig: Option<bool>,
    #[serde(default)]
    rueckzahlung_am: Option<NaiveDate>,
    #[serde(default)]
    fuer_zeitraum: Option<String>,
    /// Fuel and vehicle costs: whose vehicle (ustva-vst-011) and whether the trip is documented.
    #[serde(default)]
    fahrzeug: Option<String>,
    #[serde(default)]
    fahrt_nachgewiesen: Option<bool>,
    /// The items of a Beleg with their own rates (a restaurant Beleg: Speisen, Getränke).
    #[serde(default)]
    posten: Vec<Posten>,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Refund {
    datum: NaiveDate,
    #[serde(default)]
    betrag: Option<Betrag>,
    #[serde(default)]
    betrag_fremdwaehrung: Option<String>,
    #[serde(default)]
    bankgutschrift: Option<Betrag>,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Posten {
    art: String,
    steuersatz: String,
    netto: Betrag,
    steuer: Betrag,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct KZahlung {
    datum: NaiveDate,
    #[serde(alias = "betrag")]
    brutto: Betrag,
    /// A refund to the customer (Kleinunternehmer cases).
    #[serde(default)]
    #[allow(dead_code)]
    art: Option<String>,
    /// How it was paid ("Betriebskarte": a card to the Bankkonto of the business, ustva-vst-027).
    #[serde(default)]
    weg: Option<String>,
    /// The booking day of the later bank movement of a card payment: it moves nothing.
    #[serde(default)]
    kontoumsatz_buchungstag: Option<NaiveDate>,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Auszahlung {
    datum: NaiveDate,
    betrag: Betrag,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(untagged)]
enum EinOderViele<T> {
    Ein(T),
    Viele(Vec<T>),
}

impl<T> EinOderViele<T> {
    fn alle(&self) -> &[T] {
        match self {
            EinOderViele::Ein(x) => std::slice::from_ref(x),
            EinOderViele::Viele(v) => v,
        }
    }
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Fehlbuchung {
    zu_vorgang: u32,
    gebucht_am: NaiveDate,
    gebucht_als: String,
    #[serde(default)]
    vorsteuer: Option<Betrag>,
    #[serde(default)]
    netto: Option<Betrag>,
    #[serde(default)]
    steuer: Option<Betrag>,
    #[serde(default)]
    brutto: Option<Betrag>,
    storno_erfasst_am: NaiveDate,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Jahreserklaerung {
    jahr: String,
    uebermittelt_am: NaiveDate,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Uebermittelt {
    zeitraum: String,
    uebermittelt_am: NaiveDate,
    kennzahlen: BTreeMap<String, String>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Eingetragen {
    zeitraum: String,
    kennzahlen: BTreeMap<String, Betrag>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Svz {
    fuer_jahr: i32,
    angemeldet_kennzahl_38: Betrag,
    #[serde(default)]
    angemeldet_und_gezahlt_am: Option<NaiveDate>,
    #[serde(default)]
    angemeldet_am: Option<NaiveDate>,
    #[serde(default)]
    gezahlt: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Periode {
    zeitraum: String,
    #[allow(dead_code)]
    vorgaenge: Vec<u32>,
    #[serde(default)]
    kennzahlen: Vec<Kz>,
    #[serde(default)]
    #[allow(dead_code)]
    ergebnis: Option<String>,
    #[serde(default)]
    abgabe: Option<bool>,
    /// The Meldung is computed and warns (no refusal).
    #[serde(default)]
    warnung: Option<String>,
    /// false: the transmitted Voranmeldung of the period stays as it is (no corrected one).
    #[serde(default)]
    berichtigung: Option<bool>,
    /// The data set written for the period: Datenart version, namespace, version, Jahr, Zeitraum.
    #[serde(default)]
    datensatz: Option<BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Kz {
    #[serde(default)]
    kz: Option<String>,
    #[serde(default)]
    feld: Option<String>,
    #[allow(dead_code)]
    zeile: u32,
    #[serde(default)]
    gemeldet: Option<String>,
    #[serde(default)]
    exakt: Option<Betrag>,
    #[serde(default)]
    datum: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    grund: Option<String>,
    /// For an open field: true, the engine must ask (block the period); false, open but harmless,
    /// the field is not compared.
    #[serde(default)]
    rueckfrage: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Abweichungen {
    #[serde(default)]
    pub abweichung: Vec<Abweichung>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Abweichung {
    pub id: String,
    /// fix_engine, rueckfrage, produktentscheidung, nicht_gebaut or nicht_vergleichbar.
    pub urteil: String,
    /// Our derivation of what the engine does and why.
    pub herleitung: String,
}

#[derive(Clone, Copy, Deserialize, serde::Serialize)]
#[serde(untagged)]
enum Erhalten {
    Am(NaiveDate),
    Nie(bool),
    /// "nicht erfasst": the day is not known.
    Offen(Unbekannt),
}

/// The text of a day not recorded ("nicht erfasst").
#[derive(Clone, Copy, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
enum Unbekannt {
    #[serde(rename = "nicht erfasst")]
    NichtErfasst,
}

impl Vorgang {
    /// The day of the supply: as given, or the last day of the month the Rechnung names.
    fn leistung(&self) -> Option<NaiveDate> {
        self.leistungsdatum.or_else(|| {
            self.leistungszeitraum
                .as_deref()
                .and_then(decuma_buchhaltung::supply_date::month_end)
        })
    }
    fn erhalten(&self) -> Option<NaiveDate> {
        match self.rechnung_erhalten {
            Some(Erhalten::Am(d)) => Some(d),
            _ => None,
        }
    }
}

/// The time of the supply as a reader gives it by its contract (eingang::Felder): a month with or
/// without its year, printed days, or the fields BT-73 and BT-74 of an E-Rechnung, which do not say
/// which of both they are; completed by the product (supply_date::from_reading).
pub(crate) fn gedruckt(text: &str) -> decuma_buchhaltung::eingang::Felder {
    use decuma_buchhaltung::eingang::{Feld, Felder, Zustand};
    use decuma_buchhaltung::supply_date::{SupplyPrecision, from_reading};
    fn g<T>(wert: T) -> Option<Feld<T>> {
        Some(Feld {
            wert,
            zustand: Zustand::Gelesen,
        })
    }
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
    let mut f = Felder::default();
    if let Some((a, b)) = text.strip_prefix("BT-73 ").and_then(|x| x.split_once(", BT-74 ")) {
        (f.supply_from, f.supply_to) = (g(tag(a)), g(tag(b)));
        f.leistungsdatum = g(tag(b));
        return f;
    }
    f.supply_text = g(text.to_string());
    if let Some((a, b)) = text.split_once(" bis ") {
        (f.supply_from, f.supply_to) = (g(tag(a)), g(tag(b)));
        f.supply_precision = g(SupplyPrecision::Days);
    } else {
        let (month, year) = text.split_once(' ').unwrap_or((text, "-"));
        match MONATE.iter().position(|m| *m == month) {
            Some(m) => f.supply_period = g(format!("{year}-{:02}", m + 1)),
            None => f.leistungsdatum = g(tag(text)),
        }
    }
    from_reading(&mut f, false);
    f
}

/// A fact the product has no input for: the engine cannot be asked, so the case disagrees.
fn nicht_abbildbar(was: &str) -> String {
    format!("not expressible: {was}")
}

/// The Steuerschlüssel of a treatment in domain terms (vocabulary of the catalog's README).
fn schluessel(v: &Vorgang) -> Result<Option<String>, String> {
    let satz = v.steuersatz.as_deref();
    let je_satz = |a: &str, b: &str| match satz {
        Some("19") => Ok(a.to_string()),
        Some("7") => Ok(b.to_string()),
        s => Err(format!("rate {s:?}")),
    };
    let Some(b) = v.behandlung.as_deref() else {
        // The treatment is the question of the case: own revenue showing tax is booked with the
        // taxed key it shows; anything else carries no key.
        return match (v.richtung.as_str(), v.netto, v.steuer) {
            ("Ausgang", Some(n), Some(s)) if s == steuer_aus_netto(n, Betrag::from(19)) => Ok(Some("UST_19".into())),
            ("Ausgang", Some(n), Some(s)) if s == steuer_aus_netto(n, Betrag::from(7)) => Ok(Some("UST_7".into())),
            // German tax shown on an incoming invoice without a basis: the question who owes it
            // (kategorie_vorschlag::answers_by_seat); an issuer at home stated a Kleinunternehmer
            // answers "may not show tax" (gross without Vorsteuer, Regel 3); without an answer
            // nothing is booked (Regel 4).
            ("Eingang", Some(_), Some(s)) if !s.is_zero() => {
                use decuma_buchhaltung::kategorie_vorschlag::{ISSUER_MAY_NOT_SHOW_TAX, Seat, answers_by_seat};
                let gp = v.gegenpartei.as_deref().unwrap_or_default();
                let antwort = (gp.contains("Inland") && gp.contains("Kleinunternehmer"))
                    .then_some(ISSUER_MAY_NOT_SHOW_TAX)
                    .filter(|a| answers_by_seat(Seat::Domestic).iter().any(|x| x.0 == *a));
                match antwort {
                    Some(_) => Ok(Some("VST_KEINE".into())),
                    None => Err("refused: who owes the tax shown is not answered".into()),
                }
            }
            (_, _, Some(_)) => Err(nicht_abbildbar("tax shown at no rate of the rule data")),
            _ => Ok(None),
        };
    };
    Ok(Some(match b {
        "steuerpflichtige Inlandsleistung" => je_satz("UST_19", "UST_7")?,
        "steuerfrei mit Vorsteuerabzug" => "FREI_MIT_VST".into(),
        "steuerfrei ohne Vorsteuerabzug" => "FREI_OHNE_VST".into(),
        "steuerfrei als Kleinunternehmer" => "KLEINUNTERNEHMER".into(),
        "innergemeinschaftliche Lieferung" => "FREI_IGL".into(),
        "sonstige Leistung an EU-Unternehmer, Leistungsort dort" => "NSTB_EU_B2B".into(),
        "nicht steuerbar, Leistungsort im Ausland" => "NSTB_AUSLAND".into(),
        "Inlandsumsatz mit Steuerschuld des Leistungsempfängers" => "UST_13B_AUSGANG".into(),
        "im Inland nicht steuerbar" => "NSTB_INLAND".into(),
        "Vorsteuer aus Rechnung" => je_satz("VST_19", "VST_7")?,
        "kein Vorsteuerabzug" => "VST_KEINE".into(),
        "innergemeinschaftlicher Erwerb" => je_satz("IGE_19", "IGE_7")?,
        "steuerfreier innergemeinschaftlicher Erwerb" => "IGE_FREI".into(),
        "§ 13b Abs. 1 UStG" => je_satz("RC_EU_19", "RC_EU_7")?,
        "§ 13b Abs. 2 Nr. 1 UStG" => je_satz("RC_AUSLAND_19", "RC_AUSLAND_7")?,
        "§ 13b Abs. 2 Nr. 3 UStG" => "RC_GRESTG".into(),
        "§ 13b Abs. 2 Nr. 4 UStG" => "RC_INLAND_SONST".into(),
        // No key in the rule data: the capture refuses it (https://decuma.de/en/docs/reference/coverage).
        "Einfuhr" => "EUST".into(),
        // The line of § 14c is the tax itself (Kz 69): the excess (Abs. 1) or the whole amount (Abs. 2).
        "unrichtiger Steuerausweis (§ 14c Abs. 1 UStG)" | "unberechtigter Steuerausweis (§ 14c Abs. 2 UStG)" => {
            "UST_14C".into()
        }
        "Änderung der Bemessungsgrundlage (§ 17 UStG)" => {
            return Err(nicht_abbildbar(
                "a change of the base (§ 17 UStG) is no event of the product",
            ));
        }
        x => return Err(format!("unknown treatment {x}")),
    }))
}

/// The key of own revenue whose treatment is the question of the case (the place of a service,
/// ustva-ort-*): the given Kunde and kind of service as the master data and the position state
/// them, decided by the rule of the invoice (rechnung::kategorie_ableiten). A Kunde outside the EU
/// without proof of its status is stated as no business (Abschnitt 3a.2 Abs. 11 UStAE).
fn ort_schluessel(r: &Regeln, ku: bool, v: &Vorgang) -> Result<Option<String>, String> {
    use decuma_buchhaltung::partner::{Kundenart, ProduktArt, Sitz};
    use decuma_buchhaltung::rechnung::{Ableitung, ServiceKind as S, kategorie_ableiten};
    let (Some(l), Some(gp), None, None, "Ausgang") = (
        v.leistungsart.as_deref(),
        v.gegenpartei.as_deref(),
        &v.behandlung,
        &v.kategorie,
        v.richtung.as_str(),
    ) else {
        return Ok(None);
    };
    let service_kind = match l {
        "" => None,
        "sonstige" => Some(S::Other),
        "Unterricht vor Ort" => Some(S::OnSite),
        "Unterricht, virtuell verfügbar gemacht" => Some(S::Streamed),
        "Leistung im Zusammenhang mit einem Grundstück" => Some(S::Property),
        x if x.contains("(§ 3a Abs. 4 Satz 2 Nr.") => Some(S::Catalog),
        x => return Err(format!("kind of service {x:?} not mapped")),
    };
    let land = |x: &str| match x {
        "Inland" => Some(Sitz::Inland),
        "Frankreich" | "Österreich" | "Italien" => Some(Sitz::Eu),
        "Schweiz" | "USA" | "Kanada" | "Japan" | "Norwegen" => Some(Sitz::Drittland),
        _ => None,
    };
    let sitz = gp
        .split([',', ' '])
        .find_map(land)
        .ok_or(format!("no country in {gp:?}"))?;
    let kundenart = if gp.starts_with("Privatperson") || gp.contains("kein Unternehmernachweis") {
        Some(Kundenart::Verbraucher)
    } else if gp.starts_with("Unternehmer") || gp.contains("als Unternehmer erfasst") {
        Some(Kundenart::Unternehmer)
    } else {
        None
    };
    let performed_in = match v.ort_der_taetigkeit.as_deref().or(v.grundstueck.as_deref()) {
        Some(x) => Some(land(x).ok_or(format!("country {x:?} not mapped"))?),
        None => None,
    };
    let kat = kategorie_ableiten(&Ableitung {
        kleinunternehmer: ku,
        sitz,
        kundenart,
        ust_idnr: gp.contains("USt-IdNr. verwendet") && !gp.contains("keine USt-IdNr."),
        art: ProduktArt::Leistung,
        produkt_kategorie: None,
        satz: v.steuersatz.clone(),
        service_kind,
        performed_in,
        // The proof of the status of a Kunde outside the EU as stored (ustva-ort-011).
        nachweis: gp.contains("Nachweis gespeichert") && !gp.contains("kein Nachweis")
            || gp.contains("Unternehmerbescheinigung liegt vor"),
    })
    .map_err(|(en, _)| format!("refused: {en}"))?;
    let e = r
        .roh
        .iter()
        .filter(|(a, _, _)| *a == decuma_regelwerk::Art::Kategorie)
        .flat_map(|(_, _, e)| e.as_array().cloned().unwrap_or_default())
        .find(|e| e["schluessel"] == kat.as_str())
        .ok_or(format!("no Kategorie {kat}"))?;
    let keys = e["steuerschluessel"].as_object().ok_or("steuerschluessel")?;
    let key = match keys.len() {
        1 => keys.values().next(),
        _ => keys.get(v.steuersatz.as_deref().unwrap_or_default()),
    };
    key.and_then(|k| k.as_str())
        .map(|k| Some(k.to_string()))
        .ok_or(format!("{kat}: no key at rate {:?}", v.steuersatz))
}

fn je_satz_ust(satz: Option<&str>) -> Result<String, String> {
    match satz {
        Some("19") => Ok("UST_19".into()),
        Some("7") => Ok("UST_7".into()),
        s => Err(format!("rate {s:?}")),
    }
}

fn betrag(s: &str) -> Betrag {
    s.split_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .expect("an amount")
}

fn tag(s: &str) -> NaiveDate {
    let d = s.trim_start_matches("ab ");
    d.parse()
        .or_else(|_| NaiveDate::parse_from_str(d, "%d.%m.%Y"))
        .expect("a date dd.mm.yyyy or ISO")
}

/// The master data and Buchungen of the product for the case.
fn abbilden(r: &Regeln, k: &KFall) -> Result<Gegeben, String> {
    let m = &k.gegeben.mandant;
    let mut g = Gegeben {
        zeitraum: String::new(),
        besteuerungsart: m.besteuerung.contains("Istversteuerung").then(|| "ist".into()),
        ist_ab: None,
        kleinunternehmer: m.besteuerung.starts_with("Kleinunternehmer"),
        regelbesteuerung_ab: None,
        wechsel: None,
        berichtigt: false,
        sondervorauszahlung: None,
        buchung: vec![],
    };
    let mut nr_index: BTreeMap<u32, usize> = BTreeMap::new();
    for v in &k.gegeben.vorgaenge {
        // Under Ist a repayment of a paid Entgelt is a returned payment of that Posten on its day
        // (§ 17 Abs. 1 Satz 8 UStG, Abschnitt 17.1 Abs. 2 Satz 3 UStAE).
        if let (Some(zu), Some(am), Some(n), Some(s), Some("ist")) = (
            v.zu_vorgang,
            v.wirksam_am,
            v.netto,
            v.steuer,
            g.besteuerungsart.as_deref(),
        ) && n < Betrag::ZERO
            && let Some(b) = nr_index.get(&zu).and_then(|i| g.buchung.get_mut(*i))
            && !b.zahlung.is_empty()
        {
            b.zahlung.push(Zahlung {
                storniert: None,
                datum: am,
                betrag: Some(n + s),
            });
            continue;
        }
        // The reduction of a § 14c amount (kb storno-und-14c.md, "Minderung der Kennzahl 69"): its own
        // line of the key in the period the Commands decide.
        let b = v.behandlung.as_deref().unwrap_or_default();
        let ziel = v
            .zu_vorgang
            .and_then(|zu| k.gegeben.vorgaenge.iter().find(|x| x.nr == zu));
        let tag_14c = if b.starts_with("Berichtigung des Steuerausweises (§ 14c Abs. 1") {
            use decuma_buchhaltung::rechnung::{Rueckzahlung, minderung_14c_tag};
            let r = match (v.rueckzahlung_noetig, v.rueckzahlung_am) {
                (Some(false), _) => Rueckzahlung::Keine,
                (_, Some(d)) => Rueckzahlung::Am(d),
                _ => Rueckzahlung::Offen,
            };
            Some(
                minderung_14c_tag(v.berichtigte_rechnung_zugegangen_am, r)
                    .map_err(|e| format!("refused: {}", e.message))?,
            )
        } else if b.starts_with("Berichtigung des Steuerausweises (§ 14c Abs. 2") {
            let (tag, _) = match minderung_14c(k) {
                Some(Ok(x)) => x,
                _ => return Err("refused: no consent of the Finanzamt with period and amount".into()),
            };
            Some(tag)
        } else {
            None
        };
        if let Some(tag) = tag_14c {
            g.buchung.push(Buchung {
                schluessel: "UST_14C".into(),
                netto: v.steuer,
                rechnung: Some(tag),
                ..Default::default()
            });
            continue;
        }
        // A change of the base together with a § 14c Abs. 1 correction (the Korrekturrechnung lowers
        // the amount): a line of the corrected rate on the day the reduction counts.
        if b == "Änderung der Bemessungsgrundlage (§ 17 UStG)"
            && let (Some(z), Some(am)) = (ziel, v.wirksam_am)
            && z.behandlung.as_deref() == Some("unrichtiger Steuerausweis (§ 14c Abs. 1 UStG)")
        {
            g.buchung.push(Buchung {
                schluessel: je_satz_ust(v.steuersatz.as_deref())?,
                netto: v.netto,
                steuer: v.steuer,
                tag: Some(am),
                ..Default::default()
            });
            continue;
        }
        // A change of the base (§ 17 UStG) of an earlier line as the product books it for a Skonto or
        // a Forderungsausfall: a line with the same key on the day of the change (Books 4).
        // Only the changes the product books are expressed: a Skonto (payment.record and
        // bank_transaction.assign with differenz skonto) and a Forderungsausfall (receivable.write_off
        // and the later payment). A refund or a credit note is no such event yet.
        const SKONTO_ODER_AUSFALL: [&str; 5] = [
            "ustva-kor-skonto-001",
            "ustva-kor-uneinbringlich-001",
            "ustva-kor-uneinbringlich-003",
            "ustva-vst-008",
            "ustva-rund-006",
        ];
        // The write-off for uncollectability (receivable.write_off, payable.write_off) marks
        // its lines for Kennzahl 50 and 37; the later payment does not.
        const UNEINBRINGLICH: [&str; 2] = ["ustva-kor-uneinbringlich-001", "ustva-kor-uneinbringlich-003"];
        if let (true, Some(zu), Some(am), Some("Änderung der Bemessungsgrundlage (§ 17 UStG)")) = (
            SKONTO_ODER_AUSFALL.contains(&k.id.as_str()),
            v.zu_vorgang,
            v.wirksam_am,
            v.behandlung.as_deref(),
        ) && let Some(key) = nr_index
            .get(&zu)
            .and_then(|i| g.buchung.get(*i))
            .map(|b| b.schluessel.clone())
            && let Some(n) = v.netto
        {
            g.buchung.push(Buchung {
                schluessel: key,
                netto: Some(n.abs()),
                steuer: v.steuer.map(|x| x.abs()),
                tag: Some(am),
                minderung: n < Betrag::ZERO,
                uneinbringlich: n < Betrag::ZERO && UNEINBRINGLICH.contains(&k.id.as_str()),
                ..Default::default()
            });
            continue;
        }
        // A refund or credit note on an earlier line (capture with erstattung and refunded_on): the
        // minus line of the original key on the day the money went back (erfassung::erstattung_tag).
        if let (Some(zu), Some(am), Some("Änderung der Bemessungsgrundlage (§ 17 UStG)"), Some(n)) =
            (v.zu_vorgang, v.wirksam_am, v.behandlung.as_deref(), v.netto)
            && n < Betrag::ZERO
            && let Some(key) = nr_index
                .get(&zu)
                .and_then(|i| g.buchung.get(*i))
                .map(|b| b.schluessel.clone())
            && let Some(regel) = r.regel(&key)
        {
            let tag = decuma_buchhaltung::erfassung::erstattung_tag(v.nr as usize, regel, Some(am))
                .map_err(|e| format!("refused: {}", e.message))?;
            g.buchung.push(Buchung {
                schluessel: key,
                netto: Some(n.abs()),
                steuer: v.steuer.map(|x| x.abs()),
                tag,
                minderung: true,
                ..Default::default()
            });
            continue;
        }
        // Private use of an object (verdict 5c, ausgaben::wertabgabe): for an Einzelunternehmer an
        // unentgeltliche Wertabgabe with the key of its rate; for a company refused. The ported facts
        // of ustva-vst-015 omit the description: its second event is that private use.
        let natuerlich = m.art.starts_with("Einzelunternehm");
        if b == "unentgeltliche Wertabgabe (§ 3 Abs. 9a Nr. 1 UStG)" || k.id == "ustva-vst-015" && v.nr == 2 {
            // A company is refused before the rate is read (-015 states none).
            let satz = v.steuersatz.as_deref().and_then(|x| x.parse().ok()).unwrap_or_default();
            let (_, _, key) =
                decuma_buchhaltung::ausgaben::wertabgabe(natuerlich, satz).map_err(|x| format!("refused: {x}"))?;
            g.buchung.push(Buchung {
                schluessel: key.into(),
                netto: v.netto,
                tag: v.leistung(),
                ..Default::default()
            });
            continue;
        }
        // A second invoice for the same performance (§ 14c Abs. 1 UStG): only the shown tax, on its
        // own date; the performance itself is not declared again.
        let zweite_rechnung = b == "unrichtiger Steuerausweis (§ 14c Abs. 1 UStG)" && v.wirksam_am.is_none();
        if !zweite_rechnung && (v.zu_vorgang.is_some() || v.wirksam_am.is_some() && v.behandlung.is_some()) {
            return Err(nicht_abbildbar(
                "a change of the base (§ 17 UStG) is no event of the product",
            ));
        }
        // A supplier's Anzahlungsrechnung (ustva-vst-007): booked as captured, its payment decides
        // the Vorsteuer (zahlung::zaehlt); the Endrechnung carries the rest.
        let receipt = match (
            &v.zahlung_des_kunden_an_zahlungsdienstleister,
            &v.gutschrift_der_auszahlung_auf_bankkonto,
        ) {
            (Some(paid), Some(a)) => Some(provider_receipt(
                v.dienstleister.as_deref(),
                Supply {
                    day: v.leistung(),
                    on_receipt: g.besteuerungsart.as_deref() == Some("ist"),
                    ku_until: None,
                },
                paid.datum,
                a.datum,
            )?),
            _ => None,
        };
        let ort = ort_schluessel(r, g.kleinunternehmer, v)?;
        let Some(mut key) = (if ort.is_some() { ort } else { schluessel(v)? }) else {
            continue;
        };
        let anteilig = v.vorsteuerabzug.as_deref() == Some("anteilig");
        // A share of business use of a running cost (ustva-vst-009): decided by the mixed use of the
        // capture, which refuses a company (verdict 5c).
        if let (true, Some(anteil)) = (anteilig, v.unternehmerischer_anteil_prozent) {
            use decuma_buchhaltung::ausgaben::{Nutzungsart, Wer, mitbenutzung};
            let wer = if natuerlich {
                Wer::Einzelunternehmer
            } else {
                Wer::Gesellschaft
            };
            mitbenutzung(wer, Nutzungsart::Laufend, anteil, None).map_err(|x| format!("refused: {x}"))?;
            return Err(nicht_abbildbar(
                "a running cost of a sole proprietor used partly privately outside wertabgabe_fall",
            ));
        }
        // The facts the capture refuses to decide on its own (erfassung::zeile_pruefen).
        let zeile = decuma_buchhaltung::erfassung::ZeileErfassung {
            partly_deductible: anteilig,
            foreign_vat: v.auslaendische_steuer,
            vehicle: v.fahrzeug.as_deref().map(|f| {
                use decuma_buchhaltung::erfassung::Vehicle;
                if f.contains("Firmenwagen") || f.contains("des Unternehmens") {
                    Vehicle::Company
                } else if f.starts_with("privat") && !f.contains("Geschäftsführer") {
                    Vehicle::Owner
                } else {
                    Vehicle::Other
                }
            }),
            trip_documented: v.fahrt_nachgewiesen.unwrap_or(false),
            ..Default::default()
        };
        if let Some(regel) = r.regel(&key) {
            decuma_buchhaltung::erfassung::zeile_pruefen(v.nr as usize, &zeile, regel, natuerlich)
                .map_err(|e| format!("refused: {}", e.message))?;
        }
        // An object used partly privately (verdict 5c): the deduction by the share of business use.
        if let Some(anteil) = v.unternehmerischer_anteil_prozent
            && v.vorsteuerabzug.as_deref() != Some("anteilig")
        {
            if v.zuordnung.as_deref().is_some_and(|z| z != "ganz zum Unternehmen") {
                return Err(nicht_abbildbar("an assignment other than wholly to the business"));
            }
            let voll = decuma_buchhaltung::ausgaben::vorsteuer_bei_mitbenutzung(natuerlich, anteil)
                .map_err(|x| format!("refused: {x}"))?;
            if !voll {
                key = "VST_KEINE".into();
            }
        }
        // A service over more than a year (§ 13b Abs. 3 UStG): one line per calendar year, the
        // part of a year the person's answer (none given here: the Rückfrage).
        if let (Some(von), Some(bis), Some(n)) = (v.leistung_von, v.leistung_bis, v.netto)
            && let Some(regel) = r.schluessel.iter().find(|x| x.schluessel == key)
            && let Some(teile) =
                decuma_buchhaltung::regeln::dauerleistung_13b(regel, n, von, bis, v.rechnungsdatum, &BTreeMap::new())
                    .map_err(|e| format!("refused: {}", e.message))?
        {
            for (tag, netto) in teile {
                g.buchung.push(Buchung {
                    schluessel: key.clone(),
                    netto: Some(netto),
                    leistung: Some(tag),
                    rechnung: Some(tag),
                    eingang: Some(tag),
                    ..Default::default()
                });
            }
            continue;
        }
        // A Kleinunternehmer has no Vorsteuerabzug: the capture refuses VST_19 and VST_7 and
        // names VST_KEINE, which the person then books (journal::zulassen).
        if g.kleinunternehmer && key.starts_with("VST_") {
            key = "VST_KEINE".into();
        }
        let ohne_vst =
            key == "VST_KEINE" || key.starts_with("FREI") || key.starts_with("NSTB") || key == "KLEINUNTERNEHMER";
        let (netto, brutto, steuer) = if key == "UST_14C" {
            // The amount of the line is the tax of § 14c itself.
            (v.steuer, None, None)
        } else if key == "EUST" {
            // The line of the Einfuhrumsatzsteuer is the tax itself, from the customs notice.
            (None, v.steuer, None)
        } else if key == "VST_KEINE" && v.steuer.is_some() {
            // The gross of an expense without deduction is the cost.
            (None, v.netto.zip(v.steuer).map(|(n, s)| n + s), None)
        } else if ohne_vst {
            (v.netto, v.brutto, None)
        } else {
            // German tax shown where the recipient owes it: dropped while unpaid, as the capture does.
            let regel = r.schluessel.iter().find(|x| x.schluessel == key);
            let bezahlt = !v.zahlungen.is_empty();
            // A tax the catalog states as 0.00 on a line whose tax the recipient owes is no tax shown
            // (the corrected invoice without German tax, ustva-rc-falscher-ausweis-004).
            let typed = v.steuer.filter(|s| {
                !(s.is_zero() && regel.is_some_and(|x| x.steuer_schuldet.as_deref() == Some("empfaenger")))
            });
            let steuer = regel.map_or(typed, |x| {
                decuma_buchhaltung::journal::ausgewiesen_beim_empfaenger(x, typed, bezahlt)
            });
            (v.netto, v.brutto, steuer)
        };
        nr_index.insert(v.nr, g.buchung.len());
        // Paid in advance without an invoice (bank_transaction.clarify, paid_in_advance): the payment
        // is the day of the supply and, without one, of the invoice.
        let paid_on = v
            .zahlungen
            .first()
            .filter(|_| v.leistung().is_none() && v.rechnungsdatum.is_none())
            .map(|z| z.datum);
        let fx = |s: &str| s.split(' ').next().map(betrag);
        let mut refund = vec![];
        for e in &v.erstattungen {
            let x = match (e.betrag, &e.betrag_fremdwaehrung, &v.betrag_fremdwaehrung, netto) {
                (Some(x), ..) => x,
                (_, Some(r), Some(p), Some(n)) => {
                    decuma_buchhaltung::refund::base(n, fx(p).ok_or("currency")?, fx(r).ok_or("currency")?)
                }
                _ => return Err(nicht_abbildbar("a refund without an amount")),
            };
            if let (Some(bank), Some(kurs)) = (e.bankgutschrift, k.erwartet.get("kursertrag").and_then(|x| x.as_str()))
                && bank - x != betrag(kurs)
            {
                return Err(format!("exchange gain {}", bank - x));
            }
            refund.push(Zahlung {
                storniert: None,
                datum: e.datum,
                betrag: Some(x),
            });
        }
        g.buchung.push(Buchung {
            schluessel: key,
            netto,
            brutto,
            steuer,
            leistung: v.leistung().or(v.eust_entstanden_am).or(paid_on),
            rechnung: v.rechnungsdatum.or(paid_on),
            section: v.leistung_von.is_some()
                || v.leistungszeitpunkt_auf_dem_beleg
                    .as_deref()
                    .is_some_and(|t| gespannt(t) != Span::Day),
            refund,
            erhalten: v.erhalten(),
            eingang: v
                .eingang_in_decuma
                .or(v.erhalten())
                .or(v.gebucht_am)
                .or(v.rechnungsdatum)
                .or(v.leistung()),
            vorsteuer_abziehbar: (v.vorsteuerabzug.as_deref() == Some("keiner")).then_some(false),
            zahlung: v
                .zahlungen
                .iter()
                .map(|z| Zahlung {
                    storniert: None,
                    datum: z.datum,
                    betrag: Some(z.brutto),
                })
                .chain(receipt.map(|datum| Zahlung {
                    storniert: None,
                    datum,
                    betrag: None,
                }))
                .collect(),
            ..Default::default()
        });
    }
    // A Buchung wrong from the start, reversed by buchung.storno (journal::storno: the Storno
    // keeps the deciding day of each line); the right Buchung of the Vorgang stays as given.
    for f in &k.gegeben.fehlbuchungen {
        let v = k
            .gegeben
            .vorgaenge
            .iter()
            .find(|x| x.nr == f.zu_vorgang)
            .ok_or("fehlbuchung of no Vorgang")?;
        if let Some(d) = f.gebucht_als.strip_prefix("Zahlungseingang am ") {
            // A payment on a wrong day: a payment of the same Posten, reversed.
            let i = *nr_index.get(&f.zu_vorgang).ok_or("payment of no Buchung")?;
            g.buchung[i].zahlung.insert(
                0,
                Zahlung {
                    datum: tag(d.split_whitespace().next().unwrap_or_default()),
                    betrag: f.brutto,
                    storniert: Some(f.storno_erfasst_am),
                },
            );
            continue;
        }
        // A revenue line booked with a wrong Leistungsdatum: the day it was booked with.
        let mut leistung = v.leistung();
        let (schluessel, netto, steuer) = if let Some(d) = f.gebucht_als.strip_prefix("Erlös mit Leistungsdatum ") {
            leistung = Some(tag(d.split_whitespace().next().unwrap_or_default()));
            (je_satz_ust(v.steuersatz.as_deref())?, f.netto, f.steuer)
        } else if f.gebucht_als.starts_with("Vorsteuer aus Rechnung") {
            (
                je_satz_ust(v.steuersatz.as_deref())?.replace("UST", "VST"),
                v.netto,
                f.vorsteuer,
            )
        } else if f
            .gebucht_als
            .starts_with("steuerpflichtige Inlandsleistung zu 7 Prozent")
        {
            ("UST_7".into(), f.netto, f.steuer)
        } else if f.gebucht_als.starts_with("steuerpflichtige Inlandsleistung") {
            (je_satz_ust(v.steuersatz.as_deref())?, f.netto, f.steuer)
        } else {
            return Err(format!("unknown wrong Buchung {}", f.gebucht_als));
        };
        g.buchung.push(Buchung {
            schluessel,
            netto,
            steuer,
            leistung,
            rechnung: v.rechnungsdatum,
            // The Beleg of a wrong Buchung was received by the day it was booked at the latest
            // (a second capture of the same Rechnung arrives with its copy).
            erhalten: v.erhalten().max(Some(f.gebucht_am)),
            eingang: Some(f.gebucht_am),
            storniert: Some(f.storno_erfasst_am),
            ..Default::default()
        });
    }
    // The Kleinunternehmer status and its change, as the threshold watch and the person's answer
    // set them.
    if let Some(d) = &m.verzicht_nach_19_abs_3 {
        g.kleinunternehmer = true;
        g.regelbesteuerung_ab = Some(tag(d));
        g.wechsel = Some("verzicht".into());
    } else if m.kleinunternehmer_im_vorjahr
        && m.gesamtumsatz_vorjahr
            .as_deref()
            .is_some_and(|v| lage(betrag(v), r.grenzen.vorjahr, None).is_some())
    {
        g.kleinunternehmer = true;
        g.regelbesteuerung_ab = NaiveDate::from_ymd_opt(2026, 1, 1);
        g.wechsel = Some("vorjahr".into());
    } else if m.besteuerung.contains("bis zum Wechsel") {
        let (grenze, _) = r.grenzen.des_jahres(m.gesamtumsatz_vorjahr.is_none());
        let mut summe = m
            .gesamtumsatz_laufendes_jahr_vor_dem_vorgang
            .as_deref()
            .map_or(Betrag::ZERO, betrag);
        let mut zahlungen: Vec<(NaiveDate, Betrag)> = vec![];
        for v in &k.gegeben.vorgaenge {
            for z in &v.zahlungen {
                // The Entgelt of the payment (§ 19 Abs. 2, § 10 Abs. 1 Satz 2 UStG).
                let anteil = match (v.netto, v.steuer) {
                    (Some(n), Some(s)) => z.brutto * n / (n + s),
                    _ => z.brutto,
                };
                zahlungen.push((z.datum, anteil));
            }
        }
        zahlungen.sort();
        for (d, x) in zahlungen {
            summe += x;
            if lage(summe, grenze, None) == Some(Lage::Ueberschritten) {
                g.regelbesteuerung_ab = Some(d);
                g.wechsel = Some("grenze".into());
                break;
            }
        }
    }
    Ok(g)
}

/// The period of the deduction as the person enters it (sondervorauszahlung.record:
/// December, or the last period with Dauerfristverlängerung, here also the month of closure).
fn abzug_in(k: &KFall) -> Option<(String, Betrag)> {
    let s = k.gegeben.sondervorauszahlung.as_ref()?;
    let m = &k.gegeben.mandant;
    let z = m
        .dauerfristverlaengerung_gilt_letztmals_fuer
        .clone()
        .or(m
            .betrieb_eingestellt_am
            .map(|d| format!("{}-{:02}", d.year(), d.month())))
        .unwrap_or(format!("{}-12", s.fuer_jahr));
    Some((z, s.angemeldet_kennzahl_38))
}

fn feld(name: &str) -> Option<&'static str> {
    Some(match name {
        "Steuer Zeile 13" => "z13.steuer",
        "Steuer Zeile 14" => "z14.steuer",
        "Steuer Zeile 25" => "z25.steuer",
        "Steuer Zeile 26" => "z26.steuer",
        "Zeile 37" => "z37",
        "Zeile 45" => "z45",
        "Zeile 48" => "z48",
        _ => return None,
    })
}

/// The variant of the open rounding questions our rule data choose (parameters of the
/// Formulardefinition).
fn variante(r: &Regeln, erwartet: &BTreeMap<String, toml::Value>) -> Option<(String, Vec<Periode>)> {
    let p = |n: &str| {
        r.def
            .parameter
            .iter()
            .find(|p| p.schluessel == n)
            .map(|p| p.wert.as_str())
    };
    let basis = match p("steuer_basis") {
        Some("exakte_summe") => "summe_centgenau",
        _ => "volle_euro_basis",
    };
    let richtung = match p("bemessungsgrundlage") {
        Some("abschneiden") => "abgeschnitten",
        _ => "kaufmaennisch",
    };
    let (name, wert) = [
        "zeitraum".to_string(),
        format!("variante_{basis}_{richtung}"),
        format!("variante_{basis}"),
    ]
    .into_iter()
    .find_map(|n| erwartet.get(&n).map(|v| (n, v.clone())))?;
    let liste = if name == "zeitraum" {
        wert
    } else {
        wert.get("zeitraum")?.clone()
    };
    // An expectation the runner cannot read (a data set of a form year not built) is no period.
    Some((name, liste.try_into().ok()?))
}

fn kennung(d: NaiveDate, quartal: bool) -> String {
    if quartal {
        format!("{}-Q{}", d.year(), d.month0() / 3 + 1)
    } else {
        format!("{}-{:02}", d.year(), d.month())
    }
}

/// The receipt of a payment through a provider, as bank_transaction.assign decides it.
pub(crate) fn provider_receipt(
    contract: Option<&str>,
    supply: Supply,
    paid: NaiveDate,
    credit: NaiveDate,
) -> Result<NaiveDate, String> {
    let terms = Terms {
        contract: contract
            .is_some_and(|c| c.starts_with("zieht die Entgelte"))
            .then_some(ProviderContract::Collects),
        ..Default::default()
    };
    let d = PayoutDays {
        credit,
        customer_paid_on: Some(paid),
        stated: None,
        advance: None,
        not_paid_until: None,
    };
    receipt_day("the payment provider", &terms, &[supply], d, &month_of).map_err(|e| format!("refused: {}", e.message))
}

/// The calendar month of a day (the cases of payments through a provider file monthly).
fn month_of(d: NaiveDate) -> (NaiveDate, NaiveDate) {
    ustva::zeitraum(&kennung(d, false)).map_or((d, d), |z| (z.von, z.bis))
}

/// When the day of a payment through a provider is asked, which periods wait, and where a known day counts
/// (ustva-soll-anzahlung-004, ustva-ist-017): the days asked and held as bank_transaction.assign and the
/// Voranmeldung decide them.
fn possible_days_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    let change = k.id == "ustva-ist-017";
    let months: Vec<String> = if change {
        ["2026-10", "2026-11", "2026-12", "2027-01", "2027-02", "2027-03"]
            .map(String::from)
            .into()
    } else {
        // Stated once for all rows in the remark of the catalog: every period from February is open.
        (2..=7).map(|m| format!("2026-{m:02}")).collect()
    };
    let mut diff = vec![];
    for (l, e) in k
        .gegeben
        .lagen
        .iter()
        .zip(k.erwartet["ergebnis"].as_array().ok_or("ergebnis")?)
    {
        let s = |f: &str| l.get(f).and_then(|x| x.as_str());
        let day = |f: &str| s(f).map(tag);
        let contract = match s("vertrag") {
            None => Some(ProviderContract::Collects),
            Some(c) if c.starts_with("zieht") => Some(ProviderContract::Collects),
            Some(c) if c.starts_with("kauft") => Some(ProviderContract::BuysClaim),
            Some(_) => None,
        };
        let terms = Terms {
            contract,
            never_before_supply: s("angabe_einer_person").map(|_| true),
            connected_since: day("fruehester_tag").or(day("verbindung_seit")),
            buyer_bears_risk: s("vertrag").map(|c| c.contains("übernimmt das Ausfallrisiko")),
            ist_recorded_until: None,
        };
        // Payout of every row of -004: 02.04.2026 (remark of the catalog).
        let credit = day("auszahlung").unwrap_or(tag("2026-04-02"));
        let performed = day("leistungsdatum");
        let on_receipt =
            performed.is_some_and(|d| change && (d < tag("2027-01-01")) == (s("wechsel") == Some("Ist zu Soll")));
        let taxed = s("behandlung").is_none();
        if !taxed && r.regel("FREI_OHNE_VST").is_some_and(|x| x.eigene_steuer()) {
            diff.push("tax-free turnover counts as own tax".into());
        }
        let supplies: Vec<Supply> = performed
            .filter(|_| taxed)
            .map(|d| Supply {
                day: Some(d),
                on_receipt,
                ku_until: None,
            })
            .into_iter()
            .collect();
        let at = |paid: Option<NaiveDate>| PayoutDays {
            credit: paid.filter(|_| s("auszahlung").is_none() && change).unwrap_or(credit),
            customer_paid_on: paid,
            stated: None,
            advance: None,
            not_paid_until: None,
        };
        let unlinked = l.get("zugeordnet").and_then(|x| x.as_bool()) == Some(false);
        let mut open = Unsettled {
            umsatz_id: Uuid::nil(),
            payment_provider_id: Uuid::nil(),
            provider_name: "P".into(),
            credit,
            linked: (!unlinked).then_some(Betrag::ONE),
            contract_known: contract.is_some(),
            statement_open: false,
            days: vec![],
            advance: None,
            not_paid_until: None,
            ist_unconfirmed: None,
        };
        let question = if unlinked {
            let may_be_ist = l.get("offene_leistung_unter_ist").and_then(|x| x.as_bool()) == Some(true);
            open.days.extend(terms.unlinked(credit, may_be_ist));
            (!open.days.is_empty()).then_some("Zuordnung der Auszahlung")
        } else if l.get("zahlungen").is_some() {
            // Each payment with its day, counted below.
            None
        } else {
            let d = at(day("kunde"));
            match receipt_day("P", &terms, &supplies, d, &month_of) {
                Ok(x) => {
                    let p = supplies.iter().map(|s| kennung(s.counts(x), false)).next();
                    if let Some(z) = e.get("zeitraum").and_then(|x| x.as_str())
                        && p.as_deref() != Some(z)
                    {
                        diff.push(format!("{l}: counts in {p:?}"));
                    }
                    None
                }
                Err(x) => {
                    let next = x.next_step.unwrap_or_default();
                    open.days = days_held(&terms, &d, &supplies);
                    Some(if next.contains("question about the contract") {
                        "Vertrag"
                    } else if next.contains("receipt_day") {
                        "Tag der Vereinnahmung"
                    } else {
                        "Tag der Kundenzahlung"
                    })
                }
            }
        };
        if e.get("frage").and_then(|x| x.as_str()) != question {
            diff.push(format!("{l}: asks {question:?}"));
        }
        let mut waits = vec![];
        for m in &months {
            let z = ustva::zeitraum(m)?;
            if question.is_some() && open.holds(z.von, z.bis, false) {
                waits.push(toml::Value::from(m.as_str()));
            }
        }
        let expected = e.get("wartet").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        if waits != expected {
            diff.push(format!("{l}: waits {waits:?}"));
        }
        // Known days: what counts in each period.
        if let Some(periods) = e.get("zeitraeume").and_then(|x| x.as_array()) {
            let net = |v: &toml::Value| v.get("netto").and_then(|x| x.as_str()).map(betrag).unwrap_or_default();
            let payments: Vec<(Option<NaiveDate>, Betrag)> = match l.get("zahlungen").and_then(|x| x.as_array()) {
                Some(v) => v
                    .iter()
                    .map(|p| (p.get("kunde").and_then(|x| x.as_str()).map(tag), net(p)))
                    .collect(),
                None => vec![(day("kunde"), net(l))],
            };
            let mut sums: BTreeMap<String, Betrag> = BTreeMap::new();
            for (paid, netto) in payments {
                let x = receipt_day("P", &terms, &supplies, at(paid), &month_of).map_err(|e| e.message.clone())?;
                *sums.entry(kennung(supplies[0].counts(x), false)).or_default() += netto;
            }
            let expected: BTreeMap<String, Betrag> = periods
                .iter()
                .filter_map(|p| {
                    let f = |n: &str| p.get(n).and_then(|x| x.as_str());
                    Some((f("zeitraum")?.to_string(), betrag(f("kz_81")?)))
                })
                .collect();
            let tax_fits = periods.iter().all(|p| {
                let f = |n: &str| p.get(n).and_then(|x| x.as_str()).map(betrag).unwrap_or_default();
                f("steuer") == f("kz_81") * Betrag::new(19, 2)
            });
            if sums != expected || !tax_fits {
                diff.push(format!("{l}: counts {sums:?}"));
            }
        }
    }
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

/// The days a payout linked without a settled day holds, as zahlungsdienstleister::unsettled reads them.
fn days_held(
    terms: &Terms,
    d: &PayoutDays,
    supplies: &[Supply],
) -> Vec<decuma_buchhaltung::zahlungsdienstleister::Days> {
    let led = supplies.iter().flat_map(|s| s.led(terms.possible(d, s)));
    led.map(|(days, _)| days).collect()
}

fn unsettled_row(credit: NaiveDate, linked: bool) -> Unsettled {
    Unsettled {
        umsatz_id: Uuid::nil(),
        payment_provider_id: Uuid::nil(),
        provider_name: "P".into(),
        credit,
        linked: linked.then_some(Betrag::ONE),
        contract_known: true,
        statement_open: false,
        days: vec![],
        advance: None,
        not_paid_until: None,
        ist_unconfirmed: None,
    }
}

/// The months from `from` to `to`.
fn months(from: &str, to: &str) -> Vec<String> {
    let mut d = tag(&format!("{from}-01"));
    let mut out = vec![];
    while kennung(d, false).as_str() <= to {
        out.push(kennung(d, false));
        d = d.checked_add_months(chrono::Months::new(1)).expect("a month");
    }
    out
}

fn strings(v: &toml::Value, f: &str) -> Vec<String> {
    let list = v.get(f).and_then(|x| x.as_array()).cloned().unwrap_or_default();
    list.iter().filter_map(|x| x.as_str().map(String::from)).collect()
}

fn ergebnis(k: &KFall) -> Result<&Vec<toml::Value>, String> {
    Ok(k.erwartet
        .get("ergebnis")
        .and_then(|x| x.as_array())
        .ok_or("ergebnis")?)
}

fn abweichung(diff: Vec<String>) -> Result<Gedeckt, String> {
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

/// Claims sold under Istversteuerung (ustva-ist-018): the customer's payment to a buyer who bears the risk, its
/// amount and day; what is asked and which periods wait.
fn sold_claim_fall(k: &KFall) -> Result<Gedeckt, String> {
    let mut diff = vec![];
    for (l, e) in k.gegeben.lagen.iter().zip(ergebnis(k)?) {
        let s = |f: &str| l.get(f).and_then(|x| x.as_str());
        let day = |f: &str| s(f).map(tag);
        let price = l.get("kaufpreis").ok_or("kaufpreis")?;
        let credit = tag(price["datum"].as_str().ok_or("datum")?);
        let customer = l.get("kunde").filter(|c| c.is_table());
        let paid = customer.and_then(|c| c["datum"].as_str()).map(tag);
        let risk = s("vertrag").is_some_and(|c| c.contains("übernimmt das Ausfallrisiko"));
        let terms = Terms {
            contract: Some(ProviderContract::BuysClaim),
            buyer_bears_risk: risk.then_some(true),
            connected_since: day("fruehester_tag"),
            ..Default::default()
        };
        let supply = Supply {
            day: day("leistungsdatum"),
            on_receipt: true,
            ku_until: None,
        };
        let d = PayoutDays {
            credit,
            customer_paid_on: paid,
            stated: None,
            advance: None,
            not_paid_until: day("bestaetigt_nicht_gezahlt_bis"),
        };
        let (question, waits) = match receipt_day("P", &terms, &[supply], d, &month_of) {
            Ok(x) => {
                let gross = customer
                    .and_then(|c| c["brutto"].as_str())
                    .map(betrag)
                    .unwrap_or_default();
                let net = gross - decuma_buchhaltung::regeln::steuer_aus_brutto(gross, Betrag::from(19));
                let expected = &e["zeitraeume"][0];
                let want = |f: &str| expected[f].as_str().unwrap_or_default();
                let got = kennung(supply.counts(x), false);
                if got != want("zeitraum") || net != betrag(want("kz_81")) || gross - net != betrag(want("steuer")) {
                    diff.push(format!("{l}: counts {net} in {got}"));
                }
                (None, vec![])
            }
            Err(x) => {
                let next = x.next_step.unwrap_or_default();
                let mut open = unsettled_row(credit, true);
                open.days = days_held(&terms, &d, &[supply]);
                let filed = strings(l, "uebermittelt");
                let waits = months("2026-02", s("geprueft_bei").unwrap_or("2027-03"))
                    .into_iter()
                    .filter(|m| !filed.contains(m))
                    .filter(|m| ustva::zeitraum(m).is_ok_and(|z| open.holds(z.von, z.bis, false)))
                    .collect();
                let stated = next.contains("receipt_day");
                (
                    Some(if stated {
                        "Tag der Vereinnahmung"
                    } else {
                        "Tag der Kundenzahlung"
                    }),
                    waits,
                )
            }
        };
        if e.get("frage").and_then(|x| x.as_str()) != question || strings(e, "wartet") != waits {
            diff.push(format!("{l}: asks {question:?}, waits {waits:?}"));
        }
    }
    abweichung(diff)
}

/// Payouts not linked after the change to Sollversteuerung (ustva-ist-019).
fn unlinked_after_ist_fall(k: &KFall) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::zahlungsdienstleister::{Receipt, may_pay_ist};
    let last = tag("2026-12-31");
    let credit = k.gegeben.auszahlung.ok_or("auszahlung")?;
    let terms = Terms {
        contract: Some(ProviderContract::Collects),
        never_before_supply: k.gegeben.angabe_einer_person.as_ref().map(|_| true),
        connected_since: k.gegeben.verbindung_seit,
        ..Default::default()
    };
    let mut diff = vec![];
    for (l, e) in k.gegeben.lagen.iter().zip(ergebnis(k)?) {
        let flag = |f: &str| l.get(f).and_then(|x| x.as_bool()) == Some(true);
        let filed = l
            .get("uebermittelt_bis")
            .and_then(|x| x.as_str())
            .ok_or("uebermittelt_bis")?;
        let open_ist = strings(l, "offene_leistungen_unter_ist");
        let linked = flag("zugeordnet");
        let mut open = unsettled_row(credit, linked);
        let confirmed = flag("alle_leistungen_unter_ist_erfasst").then_some(last);
        let question = if linked {
            let supply = Supply {
                day: open_ist.first().map(|d| tag(d)),
                on_receipt: true,
                ku_until: None,
            };
            let d = PayoutDays {
                credit,
                customer_paid_on: None,
                stated: None,
                advance: None,
                not_paid_until: None,
            };
            open.days = days_held(&terms, &d, &[supply]);
            receipt_day("P", &terms, &[supply], d, &month_of)
                .is_err()
                .then_some("Tag der Kundenzahlung")
        } else {
            let receipt = may_pay_ist(Some(last), credit, filed >= "2026-12", !open_ist.is_empty(), confirmed);
            open.days.extend(terms.unlinked(credit, receipt != Receipt::No));
            (!open.days.is_empty()).then_some("Zuordnung der Auszahlung")
        };
        let reports = strings(l, "berichte");
        let waits: Vec<String> = months("2026-09", "2027-03")
            .into_iter()
            .filter(|m| m.as_str() > filed)
            .filter(|m| ustva::zeitraum(m).is_ok_and(|z| open.holds(z.von, z.bis, reports.contains(m))))
            .collect();
        if e.get("frage").and_then(|x| x.as_str()) != question || strings(e, "wartet") != waits {
            diff.push(format!("{l}: asks {question:?}, waits {waits:?}"));
        }
    }
    abweichung(diff)
}

/// An advance received as a Kleinunternehmer for a turnover under regular taxation (ustva-ku-025): Kennzahl 65, with
/// the supply, or asked, the periods that wait, and what is left for the answer.
fn ku_advance_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::ku_advance::{self, Counts, Verdict};
    let mut diff = vec![];
    let mut gedeckt = Gedeckt::new();
    for (l, e) in k.gegeben.lagen.iter().zip(ergebnis(k)?) {
        let row = match l.get("wie").and_then(|x| x.as_integer()) {
            Some(n) => k
                .gegeben
                .lagen
                .iter()
                .find(|x| x.get("nr").and_then(|x| x.as_integer()) == Some(n)),
            None => Some(l),
        }
        .ok_or("wie")?;
        let s = |f: &str| row.get(f).and_then(|x| x.as_str());
        let day = |f: &str| s(f).map(tag);
        let until = day("unter_19_bis").ok_or("unter_19_bis")?;
        let change = until.succ_opt().ok_or("day")?;
        let cause = match s("uebergang").unwrap_or_default() {
            x if x.starts_with("Grenze") => "grenze",
            x if x.starts_with("Verzicht") => "verzicht",
            _ => "vorjahr",
        };
        let supply = day("leistungsdatum").ok_or("leistungsdatum")?;
        let advance = s("anzahlung_betrag").map(betrag).unwrap_or(betrag("2380.00"));
        // A day not known: asked when it decides; else any possible day.
        let paid = day("anzahlung").or(day("fruehester_tag")).ok_or("anzahlung")?;
        let exempt = supply < change && cause != "grenze";
        let mut g = Gegeben {
            zeitraum: String::new(),
            besteuerungsart: (s("besteuerung") == Some("Istversteuerung")).then(|| "ist".into()),
            ist_ab: None,
            kleinunternehmer: true,
            regelbesteuerung_ab: Some(change),
            wechsel: Some(cause.into()),
            berichtigt: false,
            sondervorauszahlung: None,
            buchung: vec![],
        };
        let mut payments = vec![ustva::Zahlung {
            datum: paid,
            betrag: Some(advance),
            storniert: None,
        }];
        payments.extend(day("restzahlung").map(|datum| ustva::Zahlung {
            datum,
            betrag: None,
            storniert: None,
        }));
        g.buchung.push(Buchung {
            schluessel: if exempt { "KLEINUNTERNEHMER" } else { "UST_19" }.into(),
            netto: Some(betrag(if exempt { "5950.00" } else { "5000.00" })),
            leistung: Some(supply),
            rechnung: Some(supply),
            zahlung: payments,
            ..Default::default()
        });
        let ist = g.besteuerungsart.is_some();
        let mut buchungen = ustva::buchen(r, &g).map_err(|e| format!("{row}: {}", e.message))?;
        let brutto = betrag("5950.00");
        let b = &g.buchung[0];
        let md = if supply < change {
            day("restzahlung").unwrap_or(supply)
        } else {
            supply
        };
        let facts = (!exempt)
            .then(|| ustva::ku_facts(&g, md, Some(supply), &b.zahlung, paid, brutto))
            .flatten();
        let verdict = facts.and_then(|f| f.verdict());
        let ganz_unter_19 = |m: &String| ustva::zeitraum(m).is_ok_and(|z| z.bis <= until);
        let (mut question, mut waits) = (None, vec![]);
        if day("anzahlung").is_none() {
            let terms = Terms {
                contract: Some(ProviderContract::Collects),
                connected_since: Some(paid),
                ..Default::default()
            };
            let supplies = [Supply {
                day: Some(supply),
                on_receipt: ist,
                ku_until: Some(until),
            }];
            let credit = day("auszahlung").ok_or("auszahlung")?;
            let d = PayoutDays {
                credit,
                customer_paid_on: None,
                stated: None,
                advance: None,
                not_paid_until: None,
            };
            if receipt_day("P", &terms, &supplies, d, &month_of).is_err() {
                question = Some("Tag der Kundenzahlung");
                let mut open = unsettled_row(credit, true);
                open.days = days_held(&terms, &d, &supplies);
                waits = months("2026-01", "2027-06")
                    .into_iter()
                    .filter(|m| !ganz_unter_19(m))
                    .filter(|m| ustva::zeitraum(m).is_ok_and(|z| open.holds(z.von, z.bis, false)))
                    .collect();
            }
        } else if let (Some(f), Some(Verdict::Ask(answers, days))) = (facts, &verdict) {
            match l.get("antwort_einer_person").and_then(|x| x.as_str()) {
                None => {
                    question = Some(if answers.contains(&Counts::NotTaxable) {
                        "Steuerpflicht und Zeitraum der Anzahlung"
                    } else {
                        "Zeitraum der Anzahlung"
                    });
                    waits = days
                        .iter()
                        .map(|d| kennung(*d, false))
                        .filter(|m| !ganz_unter_19(m))
                        .collect();
                    waits.sort();
                    waits.dedup();
                }
                Some(x) => {
                    let counts = match x {
                        "Zeitraum der Vereinnahmung" => Counts::Receipt,
                        x => return Err(format!("answer {x}")),
                    };
                    let invoice: Vec<_> = buchungen
                        .last()
                        .map(|b| b.1.iter().filter(|z| z.steuerschluessel.is_some()).cloned().collect())
                        .unwrap_or_default();
                    let moved = ku_advance::lines(
                        &invoice,
                        &f,
                        counts,
                        (Betrag::ZERO, advance, brutto),
                        &Default::default(),
                    )
                    .map_err(|e| e.message)?;
                    let by_hand = &e["von_hand"];
                    let want = |f: &str| by_hand[f].as_str().unwrap_or_default();
                    let sum = |role: decuma_buchhaltung::journal::Rolle| -> Betrag {
                        let there = moved
                            .iter()
                            .filter(|z| z.rolle == Some(role) && z.meldedatum == Some(f.paid));
                        there.map(|z| z.betrag).sum()
                    };
                    use decuma_buchhaltung::journal::Rolle;
                    if !f.by_hand(counts)
                        || want("zeitraum") != kennung(f.paid, false)
                        || betrag(want("entgelt")) != sum(Rolle::Basis)
                        || betrag(want("steuer")) != sum(Rolle::Steuer)
                    {
                        diff.push(format!("{l}: by hand {} {}", sum(Rolle::Basis), sum(Rolle::Steuer)));
                    }
                    buchungen.push((paid, moved));
                }
            }
        }
        if e.get("frage").and_then(|x| x.as_str()) != question || strings(e, "wartet") != waits {
            diff.push(format!("{l}: asks {question:?}, waits {waits:?}"));
        }
        let Some(periods) = e.get("zeitraeume").and_then(|x| x.as_array()) else {
            continue;
        };
        for m in months("2026-01", "2027-03").iter().filter(|m| !ganz_unter_19(m)) {
            let z = ustva::zeitraum(m)?;
            let lines = ustva::lesen(r, &g, &z, &buchungen);
            let result = ustva::rechnen(r, &g, &z, &lines);
            let got = |f: &str| result.wert(f).map_or(Betrag::ZERO, |w| w.gemeldet);
            let row = periods.iter().find(|p| p["zeitraum"].as_str() == Some(m));
            let want = |f: &str| row.and_then(|p| p.get(f)?.as_str()).map(betrag).unwrap_or_default();
            for (field, kz) in [("81", "kz_81"), ("z13.steuer", "steuer"), ("65", "kz_65")] {
                if got(field) != want(kz) {
                    diff.push(format!("{l}: {m} {field} {}", got(field)));
                }
            }
        }
        gedeckt.extend(ustva::gebucht(&buchungen));
    }
    abweichung(diff).map(|_| gedeckt)
}

/// A purchase of land (ustva-rc-grestg-002): the key follows the answer, without one nothing is booked.
fn land_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::erfassung::{LandPurchase, land_key};
    let mut diff = vec![];
    let mut gedeckt = Gedeckt::new();
    for (l, e) in k.gegeben.lagen.iter().zip(ergebnis(k)?) {
        let s = |f: &str| l.get(f).and_then(|x| x.as_str());
        let day = |f: &str| s(f).filter(|d| *d != "keine").map(tag);
        let answer = match (s("option"), l.get("geschaeftsveraeusserung").and_then(|x| x.as_bool())) {
            (_, Some(true)) => Some(LandPurchase::WholeBusiness),
            (Some("keine"), _) => Some(LandPurchase::NoOption),
            (Some(x), Some(false)) if x.starts_with("im notariellen Vertrag") => Some(LandPurchase::TaxedByOption),
            _ => None,
        };
        let key = match land_key(1, Some("grundstueck_unbebaut"), answer) {
            Ok(Some(key)) => key,
            Ok(None) => return Err("no land".into()),
            Err(_) => {
                if e.get("gebucht").and_then(|x| x.as_bool()) != Some(false) {
                    diff.push(format!("{l}: refused"));
                }
                continue;
            }
        };
        if land_key(1, Some("grund_und_boden"), Some(LandPurchase::IncidentalCost)).ok() != Some(None) {
            diff.push("the Nebenkosten take the key of the purchase".into());
        }
        let payments = l
            .get("zahlungen")
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default();
        let g = Gegeben {
            zeitraum: String::new(),
            besteuerungsart: None,
            ist_ab: None,
            kleinunternehmer: false,
            regelbesteuerung_ab: None,
            wechsel: None,
            berichtigt: false,
            sondervorauszahlung: None,
            buchung: vec![Buchung {
                schluessel: key.into(),
                netto: Some(betrag("100000.00")),
                leistung: day("leistungsdatum"),
                rechnung: day("rechnungsdatum"),
                vorsteuer_abziehbar: (s("vorsteuerabzug") == Some("keiner")).then_some(false),
                zahlung: payments
                    .iter()
                    .filter_map(|p| {
                        Some(ustva::Zahlung {
                            datum: tag(p["datum"].as_str()?),
                            betrag: Some(betrag(p["betrag"].as_str()?)),
                            storniert: None,
                        })
                    })
                    .collect(),
                ..Default::default()
            }],
        };
        let buchungen = ustva::buchen(r, &g).map_err(|e| format!("{l}: {}", e.message))?;
        let periods = e
            .get("zeitraeume")
            .and_then(|x| x.as_array())
            .cloned()
            .unwrap_or_default();
        for m in months("2026-01", "2026-12") {
            let z = ustva::zeitraum(&m)?;
            let lines = ustva::lesen(r, &g, &z, &buchungen);
            let result = ustva::rechnen(r, &g, &z, &lines);
            let row = periods.iter().find(|p| p["zeitraum"].as_str() == Some(&m));
            for kz in ["73", "74", "67", "84", "85", "66"] {
                let got = result.wert(kz).map_or(Betrag::ZERO, |w| w.gemeldet);
                let want = row
                    .and_then(|p| p.get(format!("kz_{kz}"))?.as_str())
                    .map(betrag)
                    .unwrap_or_default();
                if got != want {
                    diff.push(format!("{l}: {m} Kennzahl {kz} {got}"));
                }
            }
        }
        gedeckt.extend(ustva::gebucht(&buchungen));
    }
    abweichung(diff).map(|_| gedeckt)
}

/// Answers about an Organschaft (ustva-organ-001): open until a person answers, no proposal; from its
/// day the Organträger files; a changed answer names the transmitted periods it concerns.
fn organ_fall(k: &KFall) -> Result<Gedeckt, String> {
    use decuma_commands::{Actor, Command};
    use decuma_meldung::OrgankreisStand;
    let month = |m: &str| ustva::zeitraum(m);
    let stand = |antwort: &str, ab: Option<NaiveDate>| OrgankreisStand {
        antwort: antwort.into(),
        ab,
        bis: None,
    };
    let mut diff = vec![];
    for (l, e) in k
        .gegeben
        .lagen
        .iter()
        .zip(k.erwartet["ergebnis"].as_array().ok_or("ergebnis")?)
    {
        let s = |v: &toml::Value, f: &str| v.get(f).and_then(|x| x.as_str()).map(str::to_string);
        let seit = s(l, "seit").map(|d| tag(&d));
        let antwort = s(l, "antwort").unwrap_or_default();
        let ja = antwort.contains("ja, Organgesellschaft");
        let now = match antwort.as_str() {
            "keine" => stand("offen", None),
            _ if ja => stand("ja", seit),
            _ => stand("nein", None),
        };
        // Only a person answers: no other Actor ever runs the Command.
        let program = Actor::ApiSchluessel { id: Uuid::nil() };
        let person = s(l, "von").as_deref() == Some("Person");
        let accepted = person || decuma_meldung::befehle::Organkreis::RUN_BY.admits(&program);
        if e.get("angenommen")
            .and_then(|x| x.as_bool())
            .is_some_and(|x| x != accepted)
        {
            diff.push(format!("{antwort}: accepted {accepted}"));
        }
        let z = month(seit.map_or("2026-04".into(), |d| kennung(d, false)).as_str())?;
        if let Some(f) = e.get("frage").and_then(|x| x.as_bool())
            && f != (now.im_zeitraum(&z) == "offen")
        {
            diff.push(format!("{antwort}: question"));
        }
        match s(e, "eigene_voranmeldung").as_deref() {
            Some("ja") if now.im_zeitraum(&z) != "nein" => diff.push(format!("{antwort}: no own Voranmeldung")),
            Some(own) if own != "ja" => {
                let text = now.wechsel_text(decuma_commands::Sprache::De, &z);
                let next = month(&kennung(z.bis.succ_opt().ok_or("day")?, false))?;
                if now.im_zeitraum(&z) != "wechsel" || !text.contains(own) || now.im_zeitraum(&next) != "ja" {
                    diff.push(format!("{antwort}: {text}"));
                }
            }
            _ => {}
        }
        if let Some(named) = e.get("genannte_zeitraeume").and_then(|x| x.as_array()) {
            let mut filed = vec![];
            for m in l.get("uebermittelt").and_then(|x| x.as_array()).into_iter().flatten() {
                let m = m.as_str().unwrap_or_default();
                if now.changes(&stand("nein", None), &month(m)?) {
                    filed.push(toml::Value::from(m));
                }
            }
            if &filed != named {
                diff.push(format!("{antwort}: names {filed:?}"));
            }
        }
    }
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

/// Payments counted on the day of the payout, linked again on their day at the provider (the
/// reversal keeps the deciding day, journal::storno): each period as transmitted, as it is now, and
/// the difference a person releases (ustva-ist-014).
fn payout_day_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    let mut g = abbilden(r, k)?;
    let mut vorher = g.clone();
    for z in &k.gegeben.zahlungen {
        let tag = provider_receipt(
            k.gegeben.mandant.dienstleister.as_deref(),
            Supply {
                day: Some(z.kunde),
                on_receipt: true,
                ku_until: None,
            },
            z.kunde,
            z.bank,
        )?;
        let buchung = |zahlung| Buchung {
            schluessel: "UST_19".into(),
            netto: Some(z.netto),
            tag: Some(z.kunde),
            zahlung,
            ..Default::default()
        };
        let pay = |datum, storniert| Zahlung {
            storniert,
            datum,
            betrag: Some(z.netto + z.steuer),
        };
        vorher.buchung.push(buchung(vec![pay(z.bank, None)]));
        g.buchung.push(buchung(vec![
            pay(z.bank, NaiveDate::from_ymd_opt(2026, 4, 10)),
            pay(tag, None),
        ]));
    }
    let mut diff = vec![];
    for e in k.erwartet["ergebnis"].as_array().ok_or("ergebnis")? {
        let s = |n: &str| e.get(n).and_then(|x| x.as_str());
        let p = s("zeitraum").ok_or("zeitraum")?;
        let wert = |g: &Gegeben, f: &str| -> Result<Betrag, String> {
            Ok(melden(r, k, g, p)?
                .and_then(|l| l.ergebnis.wert(f).map(|w| w.gemeldet))
                .unwrap_or_default())
        };
        let jetzt = wert(&g, "81")?;
        if s("kz_81_richtig").map(betrag) != Some(jetzt) {
            diff.push(format!("{p}: Kz 81 {jetzt}"));
        }
        if let Some(u) = s("kz_81_uebermittelt") {
            let unterschied = wert(&g, "83")? - wert(&vorher, "83")?;
            if betrag(u) != wert(&vorher, "81")? || s("steuer_unterschied").map(betrag) != Some(unterschied) {
                diff.push(format!(
                    "{p}: transmitted {} difference {unterschied}",
                    wert(&vorher, "81")?
                ));
            }
        }
    }
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

/// Which periods not transmitted yet wait for an open payout or an advance (ustva-ist-016). The notice of
/// a correction after the link (number 4) is proved by the database runner (payouts_to_review).
fn open_payout_fall(k: &KFall) -> Result<Gedeckt, String> {
    let mut diff = vec![];
    for (l, e) in k
        .gegeben
        .lagen
        .iter()
        .zip(k.erwartet["wartet"].as_array().ok_or("wartet")?)
    {
        let s = |f: &str| l.get(f).and_then(|x| x.as_str());
        let list = |v: &toml::Value, f: &str| -> Vec<String> {
            let x = v.get(f).and_then(|x| x.as_array());
            x.into_iter()
                .flatten()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect()
        };
        let advance = s("vorschuss");
        let o = Unsettled {
            umsatz_id: Uuid::nil(),
            payment_provider_id: Uuid::nil(),
            provider_name: "P".into(),
            credit: tag(advance.or(s("auszahlung")).ok_or("auszahlung")?),
            linked: None,
            contract_known: s("vertrag").is_none(),
            statement_open: false,
            not_paid_until: None,
            ist_unconfirmed: None,
            days: vec![(
                s("posten_fruehester_tag").map(tag),
                Some(tag(advance.or(s("auszahlung")).ok_or("auszahlung")?)),
            )],
            advance: advance.map(|_| Advance {
                customer_paid_on: s("eingang").filter(|d| *d != "unbekannt").map(tag),
            }),
        };
        let (reports, filed) = (list(l, "berichte"), list(l, "uebermittelt"));
        let mut waits = vec![];
        // A person's answer settles the day: the payout is open no more.
        if s("antwort_einer_person").is_none() {
            // Periods before the first transmitted one are out of the case.
            let first = filed.first().cloned().unwrap_or_default();
            for m in (1..=6)
                .map(|m| format!("2026-{m:02}"))
                .filter(|m| *m > first && !filed.contains(m))
            {
                let z = ustva::zeitraum(&m)?;
                if o.holds(z.von, z.bis, reports.contains(&m)) {
                    waits.push(m);
                }
            }
        }
        if waits != list(e, "zeitraeume") {
            diff.push(format!("{l}: waits {waits:?}"));
        }
    }
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

/// Credit (ustva-rc-guthaben-005): the period and the rate month of the day, the deduction by the day
/// itself; the last day of the month is computed only.
fn credit_day_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::supply_date::{IssuerAnswer, credit_counts_with};
    let mut diff = vec![];
    for (b, e) in k
        .gegeben
        .belege
        .iter()
        .zip(k.erwartet["ergebnis"].as_array().ok_or("ergebnis")?)
    {
        let day = |f: &str| b.get(f).and_then(|x| x.as_str()).map(tag);
        let s = |f: &str| e.get(f).and_then(|x| x.as_str()).unwrap_or_default();
        let credited = day("gutschrift").ok_or("gutschrift")?;
        let invoice = credited;
        let recorded = IssuerAnswer::PrepaidOwnServices
            .day(invoice, Some(credited))
            .ok_or("day")?;
        if recorded != credited {
            diff.push(format!("{credited}: recorded as {recorded}"));
        }
        let mut g = Gegeben {
            besteuerungsart: Some("soll".into()),
            kleinunternehmer: day("uebergang_zur_regelbesteuerung").is_some(),
            regelbesteuerung_ab: day("uebergang_zur_regelbesteuerung"),
            ..Default::default()
        };
        let counts = credit_counts_with(recorded);
        g.buchung = vec![Buchung {
            schluessel: "RC_EU_19".into(),
            netto: Some("50.00".parse().unwrap()),
            leistung: Some(counts),
            rechnung: Some(invoice),
            // erfassung takes the status of the recorded day.
            vorsteuer_abziehbar: Some(!ustva::Stammdaten(&g).kleinunternehmer(recorded)),
            ..Default::default()
        }];
        let l = melden(r, k, &g, s("zeitraum"))?.ok_or("no Meldung")?;
        for f in ["46", "47", "67"] {
            let ist = l.ergebnis.wert(f).map(|w| w.gemeldet).unwrap_or_default();
            if betrag(s(&format!("kz_{f}"))) != ist {
                diff.push(format!("{credited}: Kz {f} {ist}"));
            }
        }
        if counts.format("%Y-%m").to_string() != s("kursmonat") {
            diff.push(format!("{credited}: rate month of {counts}"));
        }
    }
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

/// No German tax shown (ustva-rc-ohne-ausweis-*): the seat of the offer and what it may propose
/// (category_offer), the Kennzahlen of an answer in its period.
fn ohne_ausweis_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::category_offer as offer;
    use decuma_buchhaltung::eingang::{Feld, Felder, ZeileFelder, Zustand};
    use decuma_buchhaltung::kategorie_vorschlag::Seat;
    let formats = crate::ausgaben::formats(r)?;
    let kategorien = crate::ausgaben::kategorien();
    let s = |v: &toml::Value, f: &str| v.get(f).and_then(|x| x.as_str()).map(String::from);
    let b = |v: &toml::Value, f: &str| v.get(f).and_then(|x| x.as_bool());
    fn feld<T>(wert: T) -> Option<Feld<T>> {
        Some(Feld {
            wert,
            zustand: Zustand::Gelesen,
        })
    }
    let line = ZeileFelder {
        steuersatz: feld(Betrag::ZERO),
        ..Default::default()
    };
    let invoice = |v: &toml::Value| {
        let state = |a: &str| {
            [
                ("Wien", "AT"),
                ("Hamburg", "DE"),
                ("Monaco", "MC"),
                ("Las Palmas", "ES"),
                ("Insel Man", "IM"),
                ("Paris", "FR"),
                ("Zürich", "CH"),
                ("Büsingen", "DE"),
                ("Belfast", "GB"),
                ("Luxemburg", "LU"),
                ("Dublin", "IE"),
                ("Basel", "CH"),
            ]
            .iter()
            .find(|x| a.starts_with(x.0))
            .map(|x| x.1.to_string())
        };
        let address = s(v, "anschrift").filter(|a| a != "keine");
        // A number in the first format of its member state, or not in it.
        let number = s(v, "nummer").and_then(|n| match n.split_once(", ") {
            Some(("gültig", c)) => formats.iter().find(|f| f.0 == c).map(|f| {
                let digits: String = f.1[0]
                    .chars()
                    .map(|m| match m {
                        '9' | 'N' => '1',
                        'L' | 'X' | 'S' => 'A',
                        m => m,
                    })
                    .collect();
                format!("{c}{digits}")
            }),
            Some((_, c)) => Some(format!("{c}1234567")),
            None if n.starts_with("EU-") => Some("EU123456789".into()),
            None => None,
        });
        Felder {
            issuer_ust_idnr: number.and_then(feld),
            issuer_country: address.as_deref().and_then(state).and_then(feld),
            aussteller_anschrift: address.and_then(feld),
            leistung: s(v, "beschreibung")
                .or(Some("Software-Abonnement".into()))
                .and_then(feld),
            reverse_charge_note: b(v, "hinweis_auf_steuerschuld_des_empfaengers").and_then(feld),
            positions: v
                .get("positionen")
                .and_then(|p| p.as_array())
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str())
                .map(|p| decuma_buchhaltung::eingang::PositionFelder {
                    text: Feld {
                        wert: p.into(),
                        zustand: Zustand::Gelesen,
                    },
                    steuersatz: None,
                    brutto: None,
                    drink: None,
                })
                .collect(),
            ..Default::default()
        }
    };
    let offered = |seat: Seat| -> Vec<&decuma_buchhaltung::regeln::KategorieRegel> {
        kategorien
            .iter()
            .filter(|k| {
                k.steuerschluessel
                    .values()
                    .filter_map(|x| r.regel(x))
                    .any(|x| offer::offered(k, x, seat, &line))
            })
            .collect()
    };
    let owes = |s: &str| r.regel(s).is_some_and(offer::recipient_owes);
    // The set of the question.
    let closed = |seat: Seat, f: &Felder| {
        let mut set: Vec<_> = offered(seat).into_iter().cloned().collect();
        offer::complete_set(
            &mut set,
            &kategorien,
            owes,
            (seat, offer::german_number(f, &formats)),
            &line,
        );
        set
    };
    // The Kennzahlen of one answer in its period, and nothing in the months around it.
    let answer = |key: &str, netto: &str, supply: &str, invoice: &str, e: &toml::Value| -> Result<(), String> {
        let g = Gegeben {
            besteuerungsart: Some("soll".into()),
            buchung: vec![Buchung {
                schluessel: key.into(),
                netto: Some(betrag(netto)),
                leistung: Some(tag(supply)),
                rechnung: Some(tag(invoice)),
                ..Default::default()
            }],
            ..Default::default()
        };
        for m in ["2026-10", "2026-11"] {
            let l = melden(r, k, &g, m)?.ok_or("no Meldung")?;
            for f in ["46", "47", "67", "84", "85", "66"] {
                let soll = if s(e, "zeitraum").as_deref() == Some(m) {
                    s(e, &format!("kz_{f}")).map(|x| betrag(&x)).unwrap_or_default()
                } else {
                    Betrag::ZERO
                };
                let ist = l.ergebnis.wert(f).map(|w| w.gemeldet).unwrap_or_default();
                if ist != soll {
                    return Err(format!("{key} {m}: Kz {f} {ist}, expected {soll}"));
                }
            }
        }
        Ok(())
    };
    let e = |f: &str| k.erwartet.get(f).ok_or_else(|| format!("no {f}"));
    let mut diff = vec![];
    if let Some(v) = &k.gegeben.vorgang {
        let f = invoice(v);
        let (seat, basis) = offer::offer_seat(&f, &formats);
        if basis.proposes() || seat != Seat::Eu {
            diff.push(format!("{seat:?} {basis:?}"));
        }
        for (key, x) in [
            ("RC_EU_19", e("antwort_eu")?),
            ("RC_AUSLAND_19", e("antwort_drittland")?),
        ] {
            answer(key, "500.00", "2026-10-12", "2026-11-05", x)?;
            // Both answers are reachable: every seat is offered once the presumed one is wrong.
            if !closed(Seat::Unknown, &f)
                .iter()
                .any(|k| k.steuerschluessel.values().any(|y| y == key))
            {
                diff.push(format!("{key} not reachable"));
            }
        }
    }
    let results = k
        .erwartet
        .get("ergebnis")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    for (v, x) in k.gegeben.belege.iter().zip(&results) {
        let nr = v.get("nr").and_then(|n| n.as_integer()).unwrap_or_default();
        let f = invoice(v);
        let (seat, basis) = offer::offer_seat(&f, &formats);
        if let Some(soll) = s(x, "sitz").or(s(x, "antworten_von")) {
            let ist = match seat {
                Seat::Eu => "übriges Gemeinschaftsgebiet",
                Seat::Abroad => "Drittland",
                Seat::NorthernIreland => "Drittland (sonstige Leistung) und Ware aus Nordirland",
                Seat::Domestic => "Inland",
                Seat::Unknown => "unbekannt",
            };
            if ist != soll {
                diff.push(format!("{nr}: {ist}, expected {soll}"));
            }
        }
        if let Some(soll) = b(x, "vorschlag") {
            let set = offered(seat);
            let goods = f.leistung.as_ref().is_some_and(|l| l.wert == "Ware");
            let k = set.iter().find(|k| {
                if goods {
                    k.schluessel == "wareneinkauf_eu"
                } else {
                    k.schluessel.starts_with("software_")
                }
            });
            let proposes = basis.proposes() && !offer::event_indicated(&f);
            let ist = proposes && k.is_some_and(|k| offer::proposable_abroad(k));
            let preselected = proposes && k.is_some_and(|k| offer::preselects_abroad(k));
            if ist != soll || b(x, "vorwahl").is_some_and(|w| w != preselected) {
                diff.push(format!("{nr}: proposal {ist}, preselected {preselected}"));
            }
        }
        // "Zulässig" allows a proposal; none may be made where it is not.
        if let Some(allowed) = b(x, "vorschlag_zulaessig") {
            let ist = offer::insurance(&f) || (basis.proposes() && seat != Seat::Domestic);
            if ist && !allowed || (s(x, "antwort_versicherung").is_some() && !offer::insurance(&f)) {
                diff.push(format!("{nr}: proposal {ist}"));
            }
        }
        // kb "Eintritt zu einer Veranstaltung: wann die Software fragt": the question on the event
        // for a line whose tax the recipient may owe, and the Kennzahlen of each answer.
        if let Some(soll) = b(x, "frage_veranstaltung") {
            let ist = seat != Seat::Domestic && offer::event_indicated(&f);
            if ist != soll {
                diff.push(format!("{nr}: event question {ist}"));
            }
        }
        for (field, code) in [
            ("antwort_veranstalter_schuldet", "event_organiser_owes"),
            ("antwort_ich_schulde_vor_ort", "event_recipient_owes"),
            ("antwort_ich_schulde_virtuell", "event_recipient_owes"),
            ("antwort_im_ausland_vor_ort", "event_abroad_on_site"),
        ] {
            if x.get(field).is_some() && !decuma_buchhaltung::kategorie_vorschlag::event_answer(code) {
                diff.push(format!("{nr}: no answer {code}"));
            }
        }
        let on_v = |k: &str| s(v, k).unwrap_or_default();
        let virtual_key = if seat == Seat::Eu { "RC_EU_19" } else { "RC_AUSLAND_19" };
        for (field, key) in [
            ("antwort_veranstalter_schuldet", decuma_buchhaltung::regeln::VST_KEINE),
            ("antwort_im_ausland_vor_ort", decuma_buchhaltung::regeln::VST_KEINE),
            ("antwort_ich_schulde_vor_ort", "RC_AUSLAND_19"),
            ("antwort_ich_schulde_virtuell", virtual_key),
            ("antwort_eu", "RC_EU_19"),
            ("antwort_drittland", "RC_AUSLAND_19"),
        ] {
            if let Some(e) = x.get(field) {
                answer(key, &on_v("netto"), &on_v("leistungsdatum"), &on_v("rechnungsdatum"), e)?;
            }
        }
        for (f, category) in [
            ("antwort_steuerfrei", "bankgebuehren"),
            ("antwort_miete", "miete_ohne_ust"),
            ("antwort_versicherung", offer::INSURANCE),
        ] {
            if s(x, f).is_some() {
                let key = kategorien
                    .iter()
                    .find(|k| k.schluessel == category)
                    .and_then(|k| offer::key_for(k, Some(Betrag::ZERO), |_| false));
                answer(
                    key.ok_or("key")?,
                    "100.00",
                    "2026-10-12",
                    "2026-11-05",
                    &toml::Value::Table(Default::default()),
                )?;
            }
        }
        if x.get("angeboten").is_some() {
            let set = closed(seat, &f);
            let owed = |k: &decuma_buchhaltung::regeln::KategorieRegel| k.steuerschluessel.values().any(|s| owes(s));
            let free = |t: &str| set.iter().any(|k| k.satz.starts_with(t) && !owed(k));
            let preselected = set.iter().any(|k| !owed(k) && offer::preselects_abroad(k));
            if !set.iter().any(owed)
                || set.iter().any(|k| k.schluessel == "ohne_steuerausweis")
                || !free("Bank- oder Zahlungsleistung, steuerfrei")
                || !free("Miete eines Grundstücks im Ausland")
                || b(x, "vorwahl") == Some(false) && (basis.proposes() || preselected)
            {
                diff.push(format!("{nr}: offered {}", set.len()));
            }
        }
    }
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

/// How far an answer for an issuer reaches (ustva-rc-ohne-zeitpunkt-004): the first Beleg of a
/// software service, 46/47, is answered "in the month of the invoice"; a later one of 04.05.2026.
fn remembered_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::supply_date::{IssuerAnswer as A, IssuerFacts, Remembered, remembered};
    let facts = IssuerFacts {
        ust_idnr: Some("a".into()),
        name: Some("muster".into()),
        seat: "eu".into(),
        treatment: "46".into(),
        categories: vec!["software_eu".into()],
    };
    let mut diff = vec![];
    for (b, e) in k
        .gegeben
        .belege
        .iter()
        .zip(k.erwartet["ergebnis"].as_array().ok_or("ergebnis")?)
    {
        let s = |f: &str| b.get(f).and_then(|x| x.as_str());
        let nr = b.get("nr").and_then(|x| x.as_integer()).unwrap_or_default();
        // Only a person's answer stands.
        let mut standing = vec![];
        if s("antwort_von") == Some("Person") {
            standing.push((facts.clone(), A::SuppliedInInvoiceMonth));
        }
        if s("weitere_geltende_antwort").is_some() {
            standing.push((facts.clone(), A::PrepaidOther));
        }
        let mut later = facts.clone();
        // ustva-rc-ohne-zeitpunkt-005: the Kategorie by what persons booked for the issuer.
        if let Some(booked) = b.get("gebuchte_kategorien_des_ausstellers").and_then(|x| x.as_array()) {
            let key = |x: &str| if x == "Software" { "software_eu" } else { "werbung_eu" };
            let booked: Vec<&str> = booked
                .iter()
                .filter(|_| s("gebucht_von") != Some("Programm"))
                .filter_map(|x| x.as_str())
                .map(key)
                .collect();
            later.categories = match s("gelesene_kategorie") {
                Some("keine") => decuma_buchhaltung::supply_date::category_by_booking(&booked)
                    .into_iter()
                    .collect(),
                Some(x) => vec![key(x).into()],
                None => vec![],
            };
            standing.push((facts.clone(), A::SuppliedInInvoiceMonth));
            if e.get("kategorie_vorschlag")
                .is_some_and(|x| x.as_str() != Some("Software"))
                || e.get("kategorie_vorschlag").is_some() && later.categories != ["software_eu"]
            {
                diff.push(format!("{nr}: {:?}", later.categories));
            }
        }
        if s("kategorie").is_some() {
            later.categories = vec!["werbung_eu".into()];
        }
        if s("ust_idnr_des_ausstellers").is_some() {
            later.ust_idnr = Some("b".into());
        }
        if s("behandlung").is_some() {
            later.treatment = "84".into();
        }
        let invoice = tag("2026-05-04");
        let stated = s("beleg_nennt")
            .and_then(|z| z.split_once(" bis "))
            .map(|(_, to)| tag(to));
        let answer = remembered(&standing, &later, s("vorsteuerabzug") != Some("keiner"));
        let day = stated.or(match answer {
            Remembered::Holds(a) => a.day(invoice, None),
            _ => None,
        });
        if e.get("frage").and_then(|x| x.as_bool()) != Some(day.is_none()) {
            diff.push(format!("{nr}: {answer:?}"));
            continue;
        }
        if e.get("vorschlag").is_some() && answer != Remembered::Proposal(A::SuppliedInInvoiceMonth) {
            diff.push(format!("{nr}: proposal {answer:?}"));
        }
        if let (Some(p), Some(day)) = (e.get("zeitraum").and_then(|x| x.as_str()), day) {
            let g = Gegeben {
                besteuerungsart: Some("soll".into()),
                buchung: vec![Buchung {
                    schluessel: "RC_EU_19".into(),
                    netto: Some("80.00".parse().unwrap()),
                    leistung: Some(day),
                    section: stated.is_some(),
                    rechnung: Some(invoice),
                    zahlung: vec![Zahlung {
                        storniert: None,
                        datum: tag(s("bezahlt").unwrap_or("2026-06-10")),
                        betrag: None,
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            };
            for m in ["2026-04", "2026-05", "2026-06"] {
                let kz = melden(r, k, &g, m)?
                    .and_then(|l| l.ergebnis.wert("46").map(|w| w.gemeldet))
                    .unwrap_or_default();
                let soll = if m == p { betrag("80") } else { Betrag::ZERO };
                if kz != soll {
                    diff.push(format!("{nr}: {m} Kz 46 {kz}"));
                }
            }
        }
    }
    if diff.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(diff.join("; "))
    }
}

fn gespannt(text: &str) -> Span {
    let f = gedruckt(text);
    decuma_buchhaltung::supply_date::span(
        f.supply_from.map(|x| x.wert),
        f.supply_to.map(|x| x.wert),
        f.leistungsdatum.map(|x| x.wert),
        f.supply_precision.map(|x| x.wert),
        None,
    )
}

/// What the payments of a Vorgang raise where the Beleg names only the month of the supply
/// (supply_date::month_payment, as zahlung asks it per payment).
fn month_payment(r: &Regeln, v: &Vorgang, quartal: bool) -> Result<MonthPayment, String> {
    let key = schluessel(v)?.ok_or("no key")?;
    let regel = r.regel(&key).ok_or("no rule")?;
    let md = decuma_buchhaltung::regeln::meldedatum(
        regel,
        &decuma_buchhaltung::regeln::Tage {
            leistung: v.leistung(),
            rechnung: v.rechnungsdatum,
            erhalten: v.rechnungsdatum,
            eingang: v.rechnungsdatum,
        },
    )
    .map_err(|e| format!("missing {e}"))?
    .ok_or("no deciding day")?;
    let text = v.leistungszeitpunkt_auf_dem_beleg.as_deref().unwrap_or_default();
    let voll = v.vorsteuerabzug.as_deref() == Some("voll");
    let each = v.zahlungen.iter().map(|z| {
        let same = kennung(z.datum, quartal) == kennung(md, quartal);
        decuma_buchhaltung::supply_date::month_payment(regel, gespannt(text), v.leistung(), z.datum, md, same, voll)
    });
    Ok(each.fold(MonthPayment::Same, |a, b| if b == MonthPayment::Same { a } else { b }))
}

/// ustva-rc-monat-002, -003: asked or not, the period proposed, and the Kennzahlen of every answer.
fn month_asked_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    let quartal = k.gegeben.mandant.zeitraumart == "Kalendervierteljahr";
    let mut diff = vec![];
    let mut gedeckt = Gedeckt::new();
    // One event alone; the partly deductible one is only asked, the capture books no share of it.
    let mapped = |i: usize| -> Result<Gegeben, String> {
        let v = toml::Value::try_from(&k.gegeben).map_err(|e| e.to_string())?;
        let mut k: KGegeben = v.try_into().map_err(|e: toml::de::Error| e.to_string())?;
        k.vorgaenge = vec![k.vorgaenge.swap_remove(i)];
        abbilden(
            r,
            &KFall {
                id: "ustva-rc-monat".into(),
                klasse: None,
                quelle_kb: String::new(),
                norm: String::new(),
                gegeben: k,
                erwartet: Default::default(),
                erwartet_status: None,
                grund: None,
                erwartet_ablehnung: None,
            },
        )
    };
    let mut gebucht = Gedeckt::new();
    // The Kennzahlen of the event, in the period `want` names.
    let mut check = |nr: i64, one: Gegeben, want: &toml::Value| -> Result<Option<String>, String> {
        let s = |f: &str| want.get(f).and_then(|x| x.as_str());
        let zeitraum = s("zeitraum").ok_or("zeitraum")?;
        let l = melden(r, k, &one, zeitraum)?.ok_or("no Meldung due")?;
        for kz in ["46", "47", "84", "85", "67"] {
            let soll = s(&format!("kz_{kz}"))
                .filter(|x| *x != "keine")
                .map(betrag)
                .unwrap_or_default();
            let ist = l.ergebnis.wert(kz).map(|w| w.gemeldet).unwrap_or_default();
            if ist != soll {
                return Ok(Some(format!("{nr}: {zeitraum} Kz {kz} {ist}, expected {soll}")));
            }
        }
        gedeckt.extend(ustva::gemeldet(r, &l.ergebnis, &l.werte));
        gebucht.extend(ustva::gebucht(&ustva::buchen(r, &one).map_err(|e| e.message)?));
        Ok(None)
    };
    for e in k.erwartet["ergebnis"].as_array().ok_or("ergebnis")? {
        let nr = e.get("nr").and_then(|x| x.as_integer()).ok_or("nr")?;
        let i = k
            .gegeben
            .vorgaenge
            .iter()
            .position(|v| v.nr as i64 == nr)
            .ok_or("no Vorgang")?;
        let v = &k.gegeben.vorgaenge[i];
        let asked = month_payment(r, v, quartal)? == MonthPayment::Ask;
        if e.get("frage_nach_dem_tag").and_then(|x| x.as_bool()) != Some(asked) {
            diff.push(format!("{nr}: asked {asked}"));
            continue;
        }
        match e.get("vorschlag_zeitraum").and_then(|x| x.as_str()) {
            Some(p) if p != kennung(v.zahlungen[0].datum, quartal) => diff.push(format!("{nr}: proposal")),
            Some(_) => {}
            None => diff.extend(check(nr, mapped(i)?, e)?),
        }
    }
    for a in k
        .erwartet
        .get("antworten")
        .and_then(|x| x.as_array())
        .into_iter()
        .flatten()
    {
        let nr = a.get("nr").and_then(|x| x.as_integer()).ok_or("nr")?;
        let i = k
            .gegeben
            .vorgaenge
            .iter()
            .position(|v| v.nr as i64 == nr)
            .ok_or("no Vorgang")?;
        // An answer the product offers no counterpart for (a status such as nicht_berechenbar) is a
        // difference, never skipped.
        if let Some(s) = a.get("status") {
            diff.push(format!("{nr}: answer with status {s} not mapped"));
            continue;
        }
        let f = gedruckt(
            k.gegeben.vorgaenge[i]
                .leistungszeitpunkt_auf_dem_beleg
                .as_deref()
                .unwrap_or_default(),
        );
        let (from, to) = (f.supply_from.map(|x| x.wert), f.supply_to.map(|x| x.wert));
        let day = a.get("tag").and_then(|x| x.as_str()).map(tag);
        let span = decuma_buchhaltung::supply_date::span(
            from,
            to,
            day.or(to),
            f.supply_precision.map(|x| x.wert),
            Some(day.is_none()),
        );
        let mut one = mapped(i)?;
        (one.buchung[0].leistung, one.buchung[0].section) = (day.or(to), span != Span::Day);
        diff.extend(check(nr, one, a)?);
    }
    if diff.is_empty() {
        gedeckt.extend(gebucht);
        Ok(gedeckt)
    } else {
        Err(diff.join("; "))
    }
}

struct Lauf {
    werte: BTreeMap<String, String>,
    ergebnis: formular::Ergebnis,
}

/// The Meldung of one period: None when none is due (Kleinunternehmer).
fn melden(r: &Regeln, k: &KFall, g: &Gegeben, periode: &str) -> Result<Option<Lauf>, String> {
    let mut g = g.clone();
    g.zeitraum = periode.into();
    g.sondervorauszahlung = abzug_in(k).filter(|(z, _)| z == periode).map(|(_, b)| b);
    let z = ustva::zeitraum(periode)?;
    if z.von > r.def_bis {
        return Err(format!(
            "refused: no Formulardefinition of the Voranmeldung is loaded for {}",
            z.von
        ));
    }
    let b = ustva::buchen(r, &g).map_err(|e| format!("refused: {}", e.message))?;
    let st = ustva::Stammdaten(&g);
    let mut zeilen = ustva::lesen(r, &g, &z, &b);
    for (kz, betrag) in k
        .gegeben
        .eingetragen
        .iter()
        .filter(|e| e.zeitraum == periode)
        .flat_map(|e| &e.kennzahlen)
    {
        // Kz 61 by hand: the Vorsteuer line of an acquisition key, without the acquisition.
        if kz != "61" {
            return Err(nicht_abbildbar("a Kennzahl other than 61 entered by hand"));
        }
        zeilen.push(formular::Line {
            buchung_id: Uuid::from_u128(999),
            nummer: 999,
            datum: z.von,
            text: "IGE_19".into(),
            pos: 1,
            konto: "Vorsteuer".into(),
            seite: "soll".into(),
            betrag: *betrag,
            steuerschluessel: Some("IGE_19".into()),
            rolle: Some("vorsteuer".into()),
            meldedatum: Some(z.von),
            betrieb_id: Uuid::nil(),
            beleg_ids: vec![],
            bei_zahlung: false,
            uneinbringlich: false,
            satz: None,
            ist_bei_zahlung: false,
            ist: false,
        });
    }
    if !decuma_meldung::meldet(
        st.kleinunternehmer(z.von) && st.kleinunternehmer(z.bis),
        &z,
        &zeilen,
        &r.schluessel,
    ) {
        return Ok(None);
    }
    let mut ergebnis = ustva::rechnen(r, &g, &z, &zeilen);
    gebuehren_pruefen(k, &z, &mut ergebnis);
    let mut werte = formular::werte(&r.def, &ergebnis, None);
    // A transmitted period: a new version (Kennzahl 10) when the values differ (meldung::stand).
    if let Some(u) = k
        .gegeben
        .uebermittelt
        .iter()
        .flat_map(|u| u.alle())
        .find(|u| u.zeitraum == periode)
    {
        let jetzt = decuma_meldung::kennzahlwerte(&r.def, &werte);
        let vorher: BTreeMap<String, String> = u.kennzahlen.clone().into_iter().filter(|(k, _)| k != "10").collect();
        if jetzt != vorher {
            g.berichtigt = true;
            ergebnis = ustva::rechnen(r, &g, &z, &zeilen);
            werte = formular::werte(&r.def, &ergebnis, Some(&u.kennzahlen));
        }
    }
    Ok(Some(Lauf { werte, ergebnis }))
}

/// An expense without treatment and without tax from an Unternehmer in another EU member state is
/// the fee a payment provider kept (ustva-rc-zahlungsgebuehr-001): the product books it as a cost
/// and asks how it is taxed, blocking Kennzahl 46, 47 and 67 of its period (formular::gebuehr_offen).
fn gebuehren_pruefen(k: &KFall, z: &decuma_mandant::fristen::Zeitraum, e: &mut formular::Ergebnis) {
    for v in &k.gegeben.vorgaenge {
        let eu = v
            .gegenpartei
            .as_deref()
            .is_some_and(|g| g.starts_with("Unternehmer, ") && !g.ends_with("Inland") && !g.ends_with("Drittland"));
        if let (true, None, None, Some(n), Some(d)) = (
            v.richtung == "Eingang" && eu,
            &v.behandlung,
            v.steuer,
            v.netto,
            v.leistung(),
        ) && (z.von..=z.bis).contains(&d)
        {
            e.pruefungen
                .extend(formular::gebuehr_offen(decuma_commands::Sprache::De, d, n));
        }
    }
}

fn vergleichen(r: &Regeln, id: &str, p: &Periode, lauf: &Lauf) -> Vec<String> {
    let mut diff = vec![];
    let kz_feld = |kz: &str| r.def.felder.iter().find(|f| f.kennzahl.as_deref() == Some(kz));
    let ist_kz: BTreeMap<String, String> = lauf
        .werte
        .iter()
        .filter(|(k, _)| r.def.felder.iter().any(|f| &f.schluessel == *k && f.kennzahl.is_some()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut soll_kz: BTreeMap<String, String> = BTreeMap::new();
    let offen_ist: BTreeSet<String> = lauf
        .ergebnis
        .pruefungen
        .iter()
        .filter(|x| !x.ok)
        .filter_map(|x| x.kennzahl.clone())
        .collect();
    for e in &p.kennzahlen {
        if let Some(kz) = &e.kz {
            if e.status.as_deref() == Some("nicht_berechenbar") {
                if e.rueckfrage == Some(false) {
                    // Open in the source but harmless: not compared.
                    soll_kz.insert(kz.clone(), ist_kz.get(kz).cloned().unwrap_or_default());
                    continue;
                }
                if !offen_ist.contains(kz) {
                    diff.push(format!(
                        "Kz {kz}: open in the source, the engine reports {:?} without blocking",
                        ist_kz.get(kz)
                    ));
                }
                soll_kz.insert(kz.clone(), ist_kz.get(kz).cloned().unwrap_or_default());
                continue;
            }
            let v = e.datum.clone().or(e.gemeldet.clone()).unwrap_or_default();
            soll_kz.insert(kz.clone(), v);
            if let (Some(x), Some(f)) = (e.exakt, kz_feld(kz)) {
                match lauf.ergebnis.wert(&f.schluessel) {
                    Some(w) if w.exakt == x => {}
                    w => diff.push(format!("Kz {kz} exakt: got {:?}, expected {x}", w.map(|w| w.exakt))),
                }
            }
        } else if let Some(name) = &e.feld {
            let Some(s) = feld(name) else {
                diff.push(format!("unknown field {name}"));
                continue;
            };
            let ist = lauf.ergebnis.wert(s).map(formular::text).unwrap_or_default();
            if Some(&ist) != e.gemeldet.as_ref() {
                diff.push(format!(
                    "{name}: got {ist}, expected {}",
                    e.gemeldet.as_deref().unwrap_or("-")
                ));
            }
        }
    }
    if p.warnung.as_deref().is_some_and(|w| w.contains("Kennzahl 61")) && !formular::kz61_ohne_erwerb(&lauf.ergebnis) {
        diff.push("expected the warning about Kz 61 without an acquisition".into());
    }
    let satz = match offen_ist.is_empty() {
        true => crate::struktur::meldungsstand_pruefen(&r.def, id, &p.zeitraum, &lauf.werte).unwrap_or_else(|x| {
            diff.push(x);
            None
        }),
        false => None,
    };
    if let Some(soll) = &p.datensatz {
        let ist = satz.map(|d| {
            let wurzel = d.xml.split_once("<Anmeldungssteuern ").map_or("", |x| x.1);
            let teil = |a: &str, b: &str| {
                wurzel
                    .split_once(a)
                    .and_then(|x| x.1.split_once(b))
                    .map_or("", |x| x.0)
                    .to_string()
            };
            BTreeMap::from([
                ("datenartversion".to_string(), d.datenart.clone()),
                ("namensraum".into(), teil("xmlns=\"", "\"")),
                ("version".into(), teil(" version=\"", "\"")),
                ("jahr".into(), teil("<Jahr>", "<")),
                ("zeitraum".into(), teil("<Zeitraum>", "<")),
            ])
        });
        if ist.as_ref() != Some(soll) {
            diff.push(format!("data set: got {ist:?}, expected {soll:?}"));
        }
    }
    let alle: BTreeSet<&String> = ist_kz.keys().chain(soll_kz.keys()).collect();
    for k in alle {
        let (a, b) = (ist_kz.get(k), soll_kz.get(k));
        // A Kennzahl the catalog states as 0.00 (nothing to declare, kz 66 of ustva-rc-steuerschuldner-*)
        // is one the engine leaves empty; only Kennzahl 83 is always reported.
        let leer = |x: &String| x.is_empty() || (x == "0.00" && k != "83");
        if a != b && !(a.is_none() && b.is_some_and(leer)) {
            diff.push(format!(
                "Kz {k}: got {}, expected {}",
                a.map_or("-", |s| s),
                b.map_or("-", |s| s)
            ));
        }
    }
    diff
}

/// § 14c Abs. 2: the reduction of Kennzahl 69 after a Storno, as the Command decides it
/// (rechnung::zustimmung_pruefen): the period and amount the Finanzamt names.
fn minderung_14c(k: &KFall) -> Option<Result<(NaiveDate, Betrag), decuma_commands::Error>> {
    let g = &k.gegeben;
    g.storno_dem_rechnungsempfaenger_zugegangen_am?;
    let z = g.zustimmung_des_finanzamts.as_ref().and_then(|v| {
        let zeitraum = ustva::zeitraum(v.get("berichtigungszeitraum")?.as_str()?).ok()?;
        let betrag: Betrag = v.get("betrag")?.as_str()?.parse().ok()?;
        Some((zeitraum.von, betrag))
    });
    Some(decuma_buchhaltung::rechnung::zustimmung_pruefen(z))
}

/// The status of the next year by the Gesamtumsatz of a year (§ 19 Abs. 1 Satz 1 UStG): over the
/// limit of the previous year, Regelbesteuerung from 1 January.
fn folgejahr_pruefen(r: &Regeln, e: &toml::Value, summe: Betrag) -> Result<(), String> {
    let ueber = lage(summe, r.grenzen.vorjahr, None) == Some(Lage::Ueberschritten);
    if let Some(x) = e.get("grenze_vorjahr_ueberschritten").and_then(|x| x.as_bool())
        && x != ueber
    {
        return Err(format!("{summe}: over the limit {ueber}, expected {x}"));
    }
    if let Some(b) = e
        .get("status_folgejahr")
        .and_then(|x| x.get("besteuerung"))
        .and_then(|x| x.as_str())
        && (b == "Regelbesteuerung") != ueber
    {
        return Err(format!("{summe}: next year expected {b}"));
    }
    Ok(())
}

/// Gesamtumsatz of a Kleinunternehmer (ustva-ku-012 to -019): the Entgelte received per year
/// (§ 19 Abs. 2 Satz 1 UStG), as decuma_buchhaltung::kleinunternehmer::vereinnahmt computes them.
/// The sale of an asset of the Anlagevermögen does not count (§ 19 Abs. 2 Satz 2 UStG): the product
/// has no event of such a sale, the person excludes it in the Rückfrage of the limit
/// (kleinunternehmer.beantworten, umsatz_ausnahme).
fn gesamtumsatz_fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    let laufend = |e: &toml::Value| -> Result<(), String> {
        let netto: Betrag = e.get("entgelt").and_then(|x| x.as_str()).map(betrag).ok_or("entgelt")?;
        let vorher = k
            .gegeben
            .mandant
            .gesamtumsatz_laufendes_jahr_vor_dem_vorgang
            .as_deref()
            .map_or(Betrag::ZERO, betrag);
        let summe = vorher + netto;
        let ueber = lage(summe, r.grenzen.laufendes_jahr, None) == Some(Lage::Ueberschritten);
        let soll = |n: &str| e.get(n).and_then(|x| x.as_bool());
        for n in [
            "grenze_laufendes_jahr_ueberschritten",
            "umsatz_steuerpflichtig",
            "voranmeldung",
        ] {
            if soll(n).is_some_and(|x| x != ueber) {
                return Err(format!("{summe}: {n} {ueber}"));
            }
        }
        if e.get("gesamtumsatz")
            .and_then(|x| x.as_str())
            .is_some_and(|x| betrag(x) != summe)
        {
            return Err(format!("Gesamtumsatz {summe}"));
        }
        // The day of the change is the day of the crossing payment, which the given facts of the
        // catalog name only in prose: not compared.
        if let Some(st) = e.get("steuer").and_then(|x| x.as_str())
            && steuer_aus_netto(netto, Betrag::from(19)) != betrag(st)
        {
            return Err(format!("tax of {netto}"));
        }
        Ok(())
    };
    if !k.gegeben.eingaben.is_empty() {
        let ergebnisse = k
            .erwartet
            .get("ergebnisse")
            .and_then(|v| v.as_array())
            .ok_or("ergebnisse")?;
        for (ein, e) in k.gegeben.eingaben.iter().zip(ergebnisse) {
            if let Some(s) = ein.get("gesamtumsatz_2026").and_then(|x| x.as_str()) {
                folgejahr_pruefen(r, e, betrag(s))?;
            } else {
                laufend(&toml::Value::Table(
                    ein.as_table()
                        .into_iter()
                        .chain(e.as_table())
                        .flatten()
                        .map(|(a, b)| (a.clone(), b.clone()))
                        .collect(),
                ))?;
            }
        }
        return Ok(Gedeckt::new());
    }
    let zahlungen: Vec<(NaiveDate, Betrag)> = k
        .gegeben
        .vorgaenge
        .iter()
        .filter(|v| !v.anlagevermoegen)
        .flat_map(|v| v.zahlungen.iter().map(|z| (z.datum, z.brutto)))
        .collect();
    let (jahre, offen) = decuma_buchhaltung::kleinunternehmer::vereinnahmt(&zahlungen);
    for (n, v) in &k.erwartet {
        let Some(jahr) = n.strip_prefix("gesamtumsatz_").and_then(|j| j.parse::<i32>().ok()) else {
            continue;
        };
        let soll_offen = v.get("status").and_then(|x| x.as_str()) == Some("nicht_berechenbar");
        if soll_offen != offen.contains(&jahr) {
            return Err(format!(
                "{jahr}: open {}, expected open {soll_offen}",
                offen.contains(&jahr)
            ));
        }
    }
    let erwartet = k
        .erwartet
        .get("gesamtumsatz")
        .and_then(|v| v.as_array())
        .ok_or("gesamtumsatz")?;
    for e in erwartet {
        let jahr = e.get("jahr").and_then(|x| x.as_integer()).ok_or("jahr")? as i32;
        let betrag: Betrag = e
            .get("betrag")
            .and_then(|x| x.as_str())
            .ok_or("betrag")?
            .parse()
            .map_err(|_| "betrag")?;
        let ist = jahre.get(&jahr).copied().unwrap_or_default();
        if ist != betrag {
            return Err(format!("{jahr}: {ist}, expected {betrag}"));
        }
        if jahr == 2026 {
            folgejahr_pruefen(r, &toml::Value::Table(k.erwartet.clone().into_iter().collect()), ist)?;
        }
    }
    Ok(Gedeckt::new())
}

/// Private use (Books 6, ustva-vst-018 to -023, Books 7 -026 at 7 percent; kb gemischte-nutzung-und-unentgeltliche-wertabgabe.md,
/// "Laufende Wertabgabe je Voranmeldungszeitraum und Konten des privaten Anteils"): the first month and
/// the amount of the distribution, its key in Kennzahl 81, the split of a running cost, the Konto of
/// the Gesellschafter, the refusals.
/// The Voranmeldung of 2025 (kb umsatzsteuer/ustva-2025-vordruck.md): the rule data valid in the
/// period of the case; a restaurant Beleg is captured under the Kategorie of its year (its items each
/// with the key of their rate, a rate the Kategorie asks about refused); line 55 by the Vordruck of
/// each year; no Formulardefinition before 2025.
fn jahr_2025_fall(k: &KFall) -> Result<Gedeckt, String> {
    let tag = |z: &str| NaiveDate::parse_from_str(&format!("{}-15", &z[..7]), "%Y-%m-%d").map_err(|e| e.to_string());
    if k.id == "ustva-2025-004" {
        for (z, soll) in k.gegeben.zeitraeume.iter().zip(
            k.erwartet
                .get("vordruck_zeile_55")
                .and_then(|x| x.as_array())
                .ok_or("vordruck_zeile_55")?,
        ) {
            let r = Regeln::am(Some(tag(z)?));
            let kz = soll.get("kz").and_then(|x| x.as_str()).ok_or("kz")?;
            if !r
                .def
                .vordruck
                .kennzahlen
                .iter()
                .any(|v| v.kennzahl == kz && v.zeilen == "55")
            {
                return Err(format!(
                    "{z}: line 55 is not Kennzahl {kz} in the Vordruck of {}",
                    r.def.gueltig_ab
                ));
            }
        }
        return Ok(Gedeckt::new());
    }
    let erster = k.gegeben.vorgaenge.first().ok_or("vorgang")?;
    let am = erster.leistungsdatum.ok_or("leistungsdatum")?;
    if k.id == "ustva-2025-005" {
        // No version of the form is valid in the period: the Meldung refuses (decuma_meldung::definition).
        let gilt = crate::inhalte()
            .iter()
            .any(|v| v.0 == decuma_regelwerk::Art::Formulardefinition && v.1 == "ustva" && v.2 <= am);
        return if gilt || k.erwartet_ablehnung != Some(true) {
            Err(format!("a Formulardefinition of the Voranmeldung covers {am}"))
        } else {
            Ok(Gedeckt::new())
        };
    }
    let r = Regeln::am(Some(am));
    let mut k2 = KFall {
        id: k.id.clone(),
        klasse: None,
        quelle_kb: k.quelle_kb.clone(),
        norm: k.norm.clone(),
        gegeben: serde_json::from_value(serde_json::to_value(&k.gegeben).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?,
        erwartet: k.erwartet.clone(),
        erwartet_status: k.erwartet_status.clone(),
        grund: None,
        erwartet_ablehnung: k.erwartet_ablehnung,
    };
    if let Some(satz) = &erster.kategorie {
        // The Kategorien valid on the day of the supply (each rule set's newest version up to it).
        let alle = crate::inhalte();
        let kat = alle
            .iter()
            .filter(|v| v.0 == decuma_regelwerk::Art::Kategorie && v.2 <= am)
            .filter(|v| !alle.iter().any(|w| w.0 == v.0 && w.1 == v.1 && w.2 > v.2 && w.2 <= am))
            .flat_map(|v| v.3.as_array().cloned().unwrap_or_default())
            .find(|e| e["satz"] == satz.as_str())
            .ok_or(format!("no Kategorie {satz}"))?;
        let mut vorgaenge = vec![];
        for (i, p) in erster.posten.iter().enumerate() {
            if kat["rueckfrage_je_satz"].get(&p.steuersatz).is_some() {
                return if k.erwartet_ablehnung == Some(true) {
                    Ok(Gedeckt::new())
                } else {
                    Err(format!("{}: the Kategorie asks about rate {}", p.art, p.steuersatz))
                };
            }
            if kat["steuerschluessel"].get(&p.steuersatz).is_none() {
                return Err(format!("{}: the Kategorie has no rate {}", p.art, p.steuersatz));
            }
            let mut v = erster.clone();
            (v.nr, v.kategorie, v.posten) = (i as u32 + 1, None, vec![]);
            v.behandlung = Some("Vorsteuer aus Rechnung".into());
            (v.steuersatz, v.netto, v.steuer) = (Some(p.steuersatz.clone()), Some(p.netto), Some(p.steuer));
            vorgaenge.push(v);
        }
        if let Some(z) = k2.erwartet.get_mut("zeitraum").and_then(|x| x.as_array_mut()) {
            for z in z {
                z.as_table_mut().ok_or("zeitraum")?.insert(
                    "vorgaenge".into(),
                    toml::Value::Array((1..=vorgaenge.len() as i64).map(toml::Value::Integer).collect()),
                );
            }
        }
        k2.gegeben.vorgaenge = vorgaenge;
    }
    fall(
        &r,
        &KFall {
            id: format!("{}.{}", k.id, r.def.gueltig_ab),
            ..k2
        },
    )
}

fn wertabgabe_fall(r: &Regeln, k: &KFall) -> Option<Result<Gedeckt, String>> {
    let n: u32 = k.id.strip_prefix("ustva-vst-")?.parse().ok()?;
    if !(18..=23).contains(&n) && n != 26 {
        return None;
    }
    use decuma_buchhaltung::ausgaben::{self as a, Mitbenutzung as M, Nutzungsart, Wer, Zuordnung};
    let v = &k.gegeben.vorgaenge;
    let art = &k.gegeben.mandant.art;
    let erwartet = |x: &toml::Value, key: &str| x.get(key).and_then(|y| y.as_str()).map(str::to_string);
    let r_ = || -> Result<Gedeckt, String> {
        match n {
            18 | 19 | 22 | 26 => {
                let (kauf, wa) = (v.first().ok_or("vorgang 1")?, v.get(1).ok_or("vorgang 2")?);
                let netto = kauf.netto.ok_or("netto")?;
                let monatlich = wa.netto.ok_or("netto")?;
                // The private share as the second event states it (the catalog names it in its prose).
                let privat = (monatlich * Betrag::from(60) * Betrag::ONE_HUNDRED / netto).round_dp(2);
                let wer = if n == 22 {
                    Wer::Gesellschafter {
                        natuerliche_person: Some(true),
                        entgelt: false,
                    }
                } else {
                    Wer::Einzelunternehmer
                };
                let mb = a::mitbenutzung(
                    wer,
                    Nutzungsart::Gegenstand,
                    Betrag::ONE_HUNDRED - privat,
                    Some(Zuordnung::Ganz),
                )
                .map_err(|x| format!("refused: {x}"))?;
                if mb != M::Ganz(privat) {
                    return Err(format!("{mb:?}"));
                }
                let w = a::Wertabgabe::neu(netto, privat, 60, kauf.leistungsdatum.ok_or("leistungsdatum")?);
                let tag = wa.leistungsdatum.ok_or("leistungsdatum")?;
                if w.erster_monat != tag.with_day(1).unwrap() || w.je_monat() != monatlich {
                    return Err(format!("first month {} at {}", w.erster_monat, w.je_monat()));
                }
                // The Buchung of the month in the Voranmeldung with the key and Konto of its rate: Kennzahl
                // 81 at 19 percent, 86 at 7 percent.
                let satz: Betrag = wa
                    .steuersatz
                    .as_deref()
                    .and_then(|x| x.parse().ok())
                    .ok_or("steuersatz")?;
                let (_, haben, key) = a::wertabgabe(true, satz).map_err(|x| format!("refused: {x}"))?;
                let g = Gegeben {
                    zeitraum: String::new(),
                    besteuerungsart: None,
                    ist_ab: None,
                    kleinunternehmer: false,
                    regelbesteuerung_ab: None,
                    wechsel: None,
                    berichtigt: false,
                    sondervorauszahlung: None,
                    buchung: vec![crate::ustva::Buchung {
                        schluessel: key.into(),
                        netto: Some(monatlich),
                        tag: Some(tag),
                        ..Default::default()
                    }],
                };
                let l = melden(r, k, &g, &kennung(tag, false))?.ok_or("no Meldung")?;
                let kz = decuma_meldung::kennzahlwerte(&r.def, &l.werte);
                let steuer = decuma_buchhaltung::regeln::steuer_aus_netto(monatlich, satz);
                let feld = if satz == Betrag::from(19) { "81" } else { "86" };
                if kz.get(feld).map(String::as_str) != Some(&monatlich.trunc().to_string()) {
                    return Err(format!("Kennzahl {feld} {kz:?}"));
                }
                let mut gedeckt = Gedeckt::from([format!("steuerschluessel.{key}")]);
                if let Some(e) = k.gegeben.buchung_erwartet.as_ref() {
                    // The Ertragskonto of the rate (4640 / 4630), never the Entnahme.
                    let h = e.get("haben").map(|x| x.to_string()).unwrap_or_default();
                    if !h.contains(&format!("{haben} / ")) || !h.contains(&steuer.to_string()) {
                        return Err(format!("Konto {haben} and tax {steuer}, expected {h}"));
                    }
                }
                if n == 18 {
                    gedeckt.insert("grenze.wertabgabe.monate_hoechstens".into());
                }
                if n == 22 {
                    let e = k.gegeben.buchung_erwartet.as_ref().ok_or("buchung_erwartet")?;
                    let soll = erwartet(e, "soll").unwrap_or_default();
                    let gegen = (2100 + 30, 1800 + 80);
                    if !soll.contains(&format!("{} / {}", gegen.0, gegen.1))
                        || !soll.ends_with(&(monatlich + steuer).to_string())
                    {
                        return Err(format!(
                            "Konto of the Gesellschafter {gegen:?} {}, expected {soll}",
                            monatlich + steuer
                        ));
                    }
                }
                Ok(gedeckt)
            }
            20 => {
                // Below the limit of the rule data the period is not settled: refused (asked).
                let grenze: Betrag = r
                    .roh
                    .iter()
                    .find(|(x, kennung, _)| *x == decuma_regelwerk::Art::Grenze && kennung == "wertabgabe")
                    .and_then(|(_, _, e)| {
                        e.as_array()?.iter().find(|e| e["schluessel"] == "verteilung_ab")?["betrag"]
                            .as_str()?
                            .parse()
                            .ok()
                    })
                    .ok_or("grenze wertabgabe")?;
                if v.first().and_then(|x| x.netto).is_some_and(|x| x < grenze) {
                    Ok(Gedeckt::from(["grenze.wertabgabe.verteilung_ab".to_string()]))
                } else {
                    Err(format!("distributed above {grenze}"))
                }
            }
            21 => {
                let x = v.first().ok_or("vorgang")?;
                let anteil = x.unternehmerischer_anteil_prozent.ok_or("anteil")?;
                let mb = a::mitbenutzung(Wer::Einzelunternehmer, Nutzungsart::Laufend, anteil, None)
                    .map_err(|e| format!("refused: {e}"))?;
                let M::Anteilig(p) = mb else {
                    return Err(format!("{mb:?}"));
                };
                let (aufwand, vst, privat) = a::anteil_aufteilen(x.netto.ok_or("netto")?, x.steuer.ok_or("steuer")?, p);
                let e = k.gegeben.buchung_erwartet.as_ref().ok_or("buchung_erwartet")?;
                let pr = e.get("privat").ok_or("privat")?;
                let ok = erwartet(e, "aufwand") == Some(aufwand.to_string())
                    && erwartet(e, "vorsteuer") == Some(vst.to_string())
                    && erwartet(pr, "betrag") == Some(privat.to_string())
                    && erwartet(pr, "skr04").as_deref() == Some("2101");
                if ok {
                    Ok(Gedeckt::new())
                } else {
                    Err(format!("{aufwand} {vst} {privat}"))
                }
            }
            23 => {
                // A GmbH & Co. KG: not booked; without the Gesellschafter: asked.
                let wer = if art.contains("GmbH & Co. KG") {
                    Wer::Gesellschaft
                } else {
                    Wer::OhneGesellschafter
                };
                match a::mitbenutzung(wer, Nutzungsart::Laufend, Betrag::from(60), None) {
                    Err(_) => Ok(Gedeckt::new()),
                    Ok(x) => Err(format!("booked {x:?}, expected a refusal")),
                }
            }
            _ => Err("not run".into()),
        }
    };
    Some(r_())
}

/// A restaurant Beleg from 2026 with 19 percent on everything (the catalog names it in its prose):
/// the Kategorie bewirtung valid on the day of the supply asks instead of booking (rule data
/// kategorie ausgaben_nachtrag_2, `rueckfrage_einziger_satz`; erfassung::einziger_satz).
fn bewirtung_fall(k: &KFall) -> Result<Gedeckt, String> {
    let v = k.gegeben.vorgaenge.first().ok_or("vorgang")?;
    let am = v.leistungsdatum.ok_or("leistungsdatum")?;
    let alle = crate::inhalte();
    let kat: decuma_buchhaltung::regeln::KategorieRegel = alle
        .iter()
        .filter(|x| x.0 == decuma_regelwerk::Art::Kategorie && x.2 <= am)
        .filter(|x| !alle.iter().any(|w| w.0 == x.0 && w.1 == x.1 && w.2 > x.2 && w.2 <= am))
        .flat_map(|x| x.3.as_array().cloned().unwrap_or_default())
        .find(|e| e["schluessel"] == "bewirtung")
        .map(serde_json::from_value)
        .ok_or("no Kategorie bewirtung")?
        .map_err(|e| e.to_string())?;
    let saetze: Vec<String> = k
        .gegeben
        .vorgaenge
        .iter()
        .filter_map(|x| x.steuersatz.clone())
        .collect();
    match (
        decuma_buchhaltung::erfassung::einziger_satz(&kat, &saetze),
        k.erwartet_ablehnung,
    ) {
        (Some(_), Some(true)) => Ok(Gedeckt::new()),
        (x, _) => Err(format!(
            "the Kategorie asks: {}, refusal expected: {:?}",
            x.is_some(),
            k.erwartet_ablehnung
        )),
    }
}

/// A Kleinunternehmer's purchase of goods from another member state (kb kleinunternehmer-19-
/// ustg.md, "Folgen für die Software" Nr. 8): the answers of master_data.set_from `erwerbsschwelle`
/// as the given facts state them decide (Erwerbsschwelle::erwerb). A treatment "innergemeinschaftlicher
/// Erwerb" stated by the case is the person's yes (ustva-ku-003) and runs as a Voranmeldung case;
/// no answer is a refusal (ustva-ku-023); all no is the gross amount as expense, no Kennzahl
/// (ustva-ku-022).
fn erwerb_ku_fall(k: &KFall) -> Option<Result<Gedeckt, String>> {
    use decuma_mandant::mandant::Erwerbsschwelle;
    let m = &k.gegeben.mandant;
    let v = k.gegeben.vorgaenge.iter().find(|v| {
        v.kategorie.as_deref() == Some("Wareneinkauf aus einem anderen Mitgliedstaat")
            || v.behandlung.as_deref() == Some("innergemeinschaftlicher Erwerb")
    })?;
    if !m.besteuerung.starts_with("Kleinunternehmer") {
        return None;
    }
    // § 1a Abs. 3 Nr. 2 UStG: 12.500 Euro (kb kleinunternehmer-19-ustg.md, Nr. 8).
    let grenze = Betrag::from(12500);
    let antwort = match (m.ust_idnr_gegenueber_lieferer_verwendet, m.verzicht_auf_erwerbsschwelle) {
        (None, None) if v.behandlung.is_some() => Some(Erwerbsschwelle {
            ust_idnr_used_or_waiver: true,
            new_vehicle_or_excise_goods: false,
            above_threshold: false,
            waiver_revoked: false,
        }),
        (None, None) => None,
        (a, b) => Some(Erwerbsschwelle {
            ust_idnr_used_or_waiver: a.unwrap_or(false) || b.unwrap_or(false),
            new_vehicle_or_excise_goods: false,
            above_threshold: m.erwerbe_vorjahr.is_some_and(|x| x > grenze)
                || m.erwerbe_laufendes_jahr_erwartet.is_some_and(|x| x > grenze),
            waiver_revoked: false,
        }),
    };
    let jahr = 2026;
    let eintraege: Vec<_> = antwort.into_iter().map(|a| (jahr, a)).collect();
    Some(match Erwerbsschwelle::erwerb(jahr, &eintraege) {
        Some(true) => return None,
        None if k.erwartet_ablehnung == Some(true) => Ok(Gedeckt::new()),
        None => Err("refused: no answers on the Erwerbsschwelle".into()),
        Some(false) => {
            let aufwand = v.netto.unwrap_or_default() + v.auslaendische_steuer.unwrap_or_default();
            let e = |n: &str| k.erwartet.get(n).and_then(|x| x.as_str()).map(str::to_owned);
            let soll = (e("aufwand"), e("vorsteuer"), e("kennzahlen"));
            if soll == (Some(aufwand.to_string()), Some("0.00".into()), Some("keine".into()))
                && k.erwartet
                    .get("innergemeinschaftlicher_erwerb")
                    .and_then(|x| x.as_bool())
                    == Some(false)
            {
                Ok(Gedeckt::new())
            } else {
                Err(format!(
                    "no Erwerb: expense {aufwand} without Vorsteuer and Kennzahl, the case expects {soll:?}"
                ))
            }
        }
    })
}

/// A Verzicht on the Erwerbsschwelle over the years (ustva-ku-024): each event is a
/// master_data.set_from `erwerbsschwelle` of the year it takes effect (a use of the USt-IdNr. in
/// its own year, a revocation in the year of its effect, checked by
/// Erwerbsschwelle::earliest_revocation); each purchase is an Erwerb by Erwerbsschwelle::erwerb.
/// The other answers of a year are no (the case states every purchase below the threshold).
fn verzicht_fall(k: &KFall) -> Result<Gedeckt, String> {
    use chrono::Datelike;
    use decuma_mandant::mandant::Erwerbsschwelle;
    let g = &k.gegeben;
    let s = |v: &toml::Value, f: &str| v.get(f).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    let n = |v: &toml::Value| v.get("nr").and_then(|x| x.as_integer());
    let tag =
        |v: &toml::Value, f: &str| NaiveDate::parse_from_str(&s(v, f), "%Y-%m-%d").map_err(|e| format!("{f}: {e}"));
    let erwartet = |f: &str, nr: Option<i64>| {
        k.erwartet
            .get(f)
            .and_then(|x| x.as_array())
            .and_then(|a| a.iter().find(|x| n(x) == nr).cloned())
    };
    let leer = Erwerbsschwelle {
        ust_idnr_used_or_waiver: false,
        new_vehicle_or_excise_goods: false,
        above_threshold: false,
        waiver_revoked: false,
    };
    let mut eintraege: Vec<(i32, Erwerbsschwelle)> = vec![];
    for e in &g.ereignisse {
        let art = s(e, "art");
        let (jahr, x) = if art.starts_with("Widerruf") {
            let ab = art.rsplit(' ').next().unwrap_or_default();
            let ab = NaiveDate::parse_from_str(ab, "%Y-%m-%d").map_err(|e| format!("Wirkung: {e}"))?;
            (
                ab.year(),
                Erwerbsschwelle {
                    waiver_revoked: true,
                    ..leer
                },
            )
        } else {
            (
                tag(e, "datum")?.year(),
                Erwerbsschwelle {
                    ust_idnr_used_or_waiver: true,
                    ..leer
                },
            )
        };
        let mut mit = eintraege.clone();
        mit.retain(|y| y.0 != jahr);
        mit.push((jahr, x));
        let ok = !x.waiver_revoked || Erwerbsschwelle::earliest_revocation(jahr, &mit).is_ok();
        if let Some(soll) = erwartet("ereignisse", n(e))
            && soll.get("angenommen").and_then(|x| x.as_bool()) != Some(ok)
        {
            return Err(format!("event {:?}: accepted {ok}, the case expects {soll}", n(e)));
        }
        if ok {
            eintraege = mit;
        }
    }
    for w in &g.warenbezuege {
        let jahr = tag(w, "datum")?.year();
        let mut mit = eintraege.clone();
        if w.get("ust_idnr_verwendet").and_then(|x| x.as_bool()) == Some(true) && !mit.iter().any(|x| x.0 == jahr) {
            mit.push((
                jahr,
                Erwerbsschwelle {
                    ust_idnr_used_or_waiver: true,
                    ..leer
                },
            ));
        }
        let ist = Erwerbsschwelle::erwerb(jahr, &mit).unwrap_or(false);
        let soll = erwartet("warenbezuege", n(w)).ok_or("warenbezug without expectation")?;
        if soll.get("erwerb").and_then(|x| x.as_bool()) != Some(ist) {
            return Err(format!("purchase {:?}: Erwerb {ist}, the case expects {soll}", n(w)));
        }
        if ist {
            let netto: Betrag = s(w, "netto").parse().map_err(|_| "netto")?;
            let steuer = decuma_buchhaltung::regeln::steuer_aus_netto(netto, Betrag::from(19));
            if s(&soll, "steuer") != format!("{steuer:.2}") {
                return Err(format!("purchase {:?}: tax {steuer}, the case expects {soll}", n(w)));
            }
        }
    }
    Ok(Gedeckt::new())
}

/// What a person answered for an issuer (supply_date::IssuerAnswer), as the product applies it to a
/// Beleg without a time of the supply: the day, or the overview of the use as its own Belege.
fn issuer_answers(k: &mut KFall) -> Result<(), String> {
    use decuma_buchhaltung::supply_date::IssuerAnswer as A;
    let mut out = vec![];
    for v in std::mem::take(&mut k.gegeben.vorgaenge) {
        let a = match (v.guthaben_fuer.as_deref(), v.bestaetigt_je_aussteller.as_deref()) {
            (Some(g), _) if g.starts_with("nur eigene sonstige Leistungen") => Some(A::PrepaidOwnServices),
            (Some(g), _) if g.starts_with("auch Leistungen anderer Anbieter") => Some(A::PrepaidOther),
            (None, Some("nicht vor dem Vormonat der Rechnung erbracht")) => Some(A::SuppliedInInvoiceMonth),
            (Some("unbekannt") | None, None) => None,
            x => return Err(nicht_abbildbar(&format!("an answer per issuer {x:?}"))),
        };
        match (a, v.rechnungsdatum) {
            (Some(a), Some(b)) => match a.day(b, v.gutschrift).or(a.credit().then_some(b)) {
                Some(d) => out.push(Vorgang {
                    leistungsdatum: Some(if a.credit() {
                        decuma_buchhaltung::supply_date::credit_counts_with(d)
                    } else {
                        d
                    }),
                    ..v
                }),
                None => {
                    for x in &v.verbrauch {
                        let feld = |n: &str| x[n].as_str().unwrap_or_default().to_string();
                        out.push(Vorgang {
                            netto: feld("netto").parse().ok(),
                            leistungsdatum: feld("bis").parse().ok(),
                            rechnungsdatum: feld("bis").parse().ok(),
                            zahlungen: vec![],
                            ..v.clone()
                        });
                    }
                }
            },
            _ => out.push(v),
        }
    }
    k.gegeben.vorgaenge = out;
    Ok(())
}

fn fall(r: &Regeln, k: &KFall) -> Result<Gedeckt, String> {
    let jahr_2027;
    let r = if k.gegeben.regeldaten_vordruck_2027.as_deref() == Some("angelegt und freigegeben") {
        jahr_2027 = Regeln::am(NaiveDate::from_ymd_opt(2027, 1, 1));
        &jahr_2027
    } else {
        r
    };
    if k.gegeben.dokument.is_some() || k.gegeben.dokumente.is_some() {
        return Err(nicht_abbildbar(
            "a document asked about, no Vorgang of the Voranmeldung",
        ));
    }
    if let Some(x) = wertabgabe_fall(r, k) {
        return x;
    }
    if k.id.starts_with("ustva-rc-ohne-ausweis-") || k.id.starts_with("ustva-rc-veranstaltung-") {
        return ohne_ausweis_fall(r, k);
    }
    if k.id == "ustva-vst-028" {
        return bewirtung_fall(k);
    }
    // The Storno of a declared excess after its Voranmeldungszeitraum (gutschrift::storno_guard).
    if k.id == "ustva-kor-gutschrift-14-2-009" {
        let vaz = if k.gegeben.mandant.zeitraumart == "Kalendervierteljahr" {
            "quartal"
        } else {
            "monat"
        };
        let tag = |n: usize| k.gegeben.vorgaenge[n].rechnungsdatum.ok_or("rechnungsdatum");
        let gesperrt = decuma_buchhaltung::gutschrift::excess_storno_blocked(vaz, tag(0)?, tag(1)?);
        return match (gesperrt, k.erwartet_ablehnung) {
            (true, Some(true)) => Ok(Gedeckt::new()),
            x => Err(format!("Storno blocked {x:?}")),
        };
    }
    if k.id.starts_with("ustva-2025-") && !k.id.contains('.') {
        return jahr_2025_fall(k);
    }
    if !k.gegeben.ereignisse.is_empty() {
        return verzicht_fall(k);
    }
    if !k.gegeben.zahlungen.is_empty() {
        return payout_day_fall(r, k);
    }
    if k.id == "ustva-ist-017" || k.id == "ustva-soll-anzahlung-004" {
        return possible_days_fall(r, k);
    }
    if k.id == "ustva-ist-016" {
        return open_payout_fall(k);
    }
    match k.id.as_str() {
        "ustva-ist-018" => return sold_claim_fall(k),
        "ustva-ist-019" => return unlinked_after_ist_fall(k),
        "ustva-ku-025" => return ku_advance_fall(r, k),
        "ustva-rc-grestg-002" => return land_fall(r, k),
        _ => {}
    }
    if k.id.starts_with("ustva-organ-") && !k.gegeben.lagen.is_empty() {
        return organ_fall(k);
    }
    if !k.gegeben.belege.is_empty() {
        return if k.gegeben.belege[0].get("gutschrift").is_some() {
            credit_day_fall(r, k)
        } else {
            remembered_fall(r, k)
        };
    }
    if k.id.starts_with("ustva-rc-monat-") && k.erwartet.contains_key("ergebnis") {
        return month_asked_fall(r, k);
    }
    // The periods that are assumptions, and none asked (ustva-rc-monat-001).
    if let Some(soll) = k.erwartet.get("als_annahme_gezeigt").and_then(|x| x.as_array()) {
        let quartal = k.gegeben.mandant.zeitraumart == "Kalendervierteljahr";
        let mut ist = vec![];
        for v in &k.gegeben.vorgaenge {
            match month_payment(r, v, quartal)? {
                MonthPayment::Same => {}
                MonthPayment::Assumed => ist.push(toml::Value::Integer(v.nr.into())),
                MonthPayment::Ask => return Err(format!("{}: asked", v.nr)),
            }
        }
        if &ist != soll {
            return Err(format!("assumed {ist:?}, expected {soll:?}"));
        }
    }
    // A credit refunds a payment in these books, within it (refund::check); else it is asked.
    if !k.gegeben.kontoumsaetze.is_empty() {
        let amount = |v: &toml::Value, f: &str| v.get(f).and_then(|x| x.as_str()).map(betrag);
        for u in &k.gegeben.kontoumsaetze {
            let paid = u
                .get("fruehere_zahlungen")
                .and_then(|x| x.as_array())
                .and_then(|x| x.first());
            let e = decuma_buchhaltung::refund::check(
                paid.and_then(|p| amount(p, "betrag")),
                paid.and_then(|p| amount(p, "schon_erstattet")).unwrap_or_default(),
                amount(u, "betrag").ok_or("betrag")?,
            );
            if !e.is_err_and(|e| e.next_step_de.is_some()) {
                return Err(format!("expected the question which payment is refunded: {u}"));
            }
        }
        return Ok(Gedeckt::new());
    }
    if let Some(x) = erwerb_ku_fall(k) {
        return x;
    }
    // A fee captured under its Kategorie (the given sentence, rule data kategorie) at the rate given:
    // the Kategorie says what the fee is (payment_or_platform_fee), the capture refuses 7 percent and
    // asks for the kind of service (ustva-rc-satz-002, ustva-rc-satz-003).
    if let Some(v) = k.gegeben.vorgaenge.first()
        && let Some(satz) = &v.kategorie
    {
        let kat = r
            .roh
            .iter()
            .filter(|(a, _, _)| *a == decuma_regelwerk::Art::Kategorie)
            .flat_map(|(_, _, e)| e.as_array().cloned().unwrap_or_default())
            .find(|e| e["satz"] == satz.as_str())
            .ok_or(format!("no Kategorie {satz}"))?;
        // An issuer in Northern Ireland (XI) under an EU service Kategorie (ustva-rc-steuerschuldner-008).
        let xi = v.gegenpartei.as_deref().is_some_and(|g| g.contains("(XI)"));
        let key = v
            .steuersatz
            .as_deref()
            .and_then(|r| kat["steuerschluessel"][r].as_str())
            .unwrap_or_default();
        if let Err(e) = decuma_buchhaltung::erfassung::eu_service_for_xi(1, key, xi) {
            return match (e.next_step_de.is_some(), k.erwartet_ablehnung) {
                (true, Some(true)) => Ok(Gedeckt::new()),
                _ => Err(format!("refused: {}", e.message)),
            };
        }
        let gebuehr = kat["payment_or_platform_fee"] == true;
        if gebuehr != v.leistungsart.as_deref().is_some_and(|l| l.starts_with("Gebühr")) {
            return Err(format!(
                "Kategorie {satz}: fee flag {gebuehr} against the kind of supply {:?}",
                v.leistungsart
            ));
        }
        return match decuma_buchhaltung::zahlungsdienstleister::gebuehr_satz_pruefen(
            1,
            gebuehr,
            v.steuersatz.as_deref().and_then(|s| s.parse().ok()),
            None,
        ) {
            Err(e) if e.next_step_de.is_some() && k.erwartet_ablehnung == Some(true) => Ok(Gedeckt::new()),
            x => Err(format!("expected a refusal with a next step, the capture gives {x:?}")),
        };
    }
    if k.erwartet.contains_key("gesamtumsatz") || !k.gegeben.eingaben.is_empty() {
        return gesamtumsatz_fall(r, k);
    }
    let g = match abbilden(r, k) {
        // A refusal of the product is what a case that expects one or a blocked period asks for.
        Err(x)
            if x.starts_with("refused")
                && (k.erwartet_ablehnung.is_some() || k.erwartet_status.as_deref() == Some("nicht_berechenbar")) =>
        {
            return Ok(Gedeckt::new());
        }
        g => g?,
    };
    let quartal = k.gegeben.mandant.zeitraumart == "Kalendervierteljahr";
    if let Some(Err(_)) = minderung_14c(k)
        && k.erwartet_ablehnung.is_some()
    {
        return Ok(Gedeckt::new());
    }
    // A Buchung wrong from the start in a year whose Jahreserklärung is transmitted: no berichtigte
    // Voranmeldung on its own, a Rückfrage (decuma_meldung::berichtigung).
    if k.erwartet_ablehnung.is_some() && !k.gegeben.fehlbuchungen.is_empty() {
        for f in &k.gegeben.fehlbuchungen {
            let v = k
                .gegeben
                .vorgaenge
                .iter()
                .find(|x| x.nr == f.zu_vorgang)
                .ok_or("fehlbuchung of no Vorgang")?;
            let d = v.leistung().or(v.rechnungsdatum).ok_or("a day of the Vorgang")?;
            let periode = kennung(d, quartal);
            let va = k
                .gegeben
                .uebermittelt
                .iter()
                .flat_map(|u| u.alle())
                .any(|u| u.zeitraum == periode);
            let jahr = k
                .gegeben
                .jahreserklaerung
                .as_ref()
                .is_some_and(|j| j.jahr == d.year().to_string());
            if decuma_meldung::berichtigung(va, jahr) != decuma_meldung::Berichtigung::Jahreserklaerung {
                return Err(format!(
                    "expected a Rückfrage, the engine asks for a berichtigte Voranmeldung of {periode}"
                ));
            }
        }
        return Ok(Gedeckt::new());
    }
    // A period without a loaded form (ustva-zr-005): the Meldung refuses, the Buchungen stand.
    if k.erwartet_ablehnung.is_some()
        && k.gegeben
            .vorgaenge
            .iter()
            .filter_map(|v| v.leistung().or(v.rechnungsdatum))
            .any(|d| {
                melden(r, k, &g, &kennung(d, quartal)).is_err_and(|e| e.starts_with("refused: no Formulardefinition"))
            })
    {
        return Ok(Gedeckt::new());
    }
    if k.erwartet_ablehnung.is_some() {
        if k.gegeben.mandant.einstellung_rechnung_am_rechnungsdatum == Some(true) {
            return Err("the setting on is run by re-eingang-049, not here".into());
        }
        return match ustva::buchen(r, &g) {
            // A Beleg caught up in a later month without the day of receipt: the Rückfrage offers the
            // Belegdatum as the proposal the person confirms (kb belegfunktion-und-aufbewahrung.md,
            // "Tag des Rechnungsbesitzes beim Nacherfassen", Regel 2).
            Err(e) => match k
                .gegeben
                .vorgaenge
                .iter()
                .find(|v| matches!(v.rechnung_erhalten, Some(Erhalten::Offen(_))) && v.eingang_in_decuma.is_some())
            {
                Some(v) => {
                    let tag = v.rechnungsdatum.ok_or("rechnungsdatum")?.format("%d.%m.%Y").to_string();
                    let next = e.next_step_de.unwrap_or_default();
                    if next.contains(&format!("Vorschlag: {tag}")) {
                        Ok(Gedeckt::new())
                    } else {
                        Err(format!("the Rückfrage does not offer the Belegdatum {tag}: {next}"))
                    }
                }
                None => Ok(Gedeckt::new()),
            },
            Ok(_) => Err("expected a refusal or a question, the engine books the events".into()),
        };
    }
    if k.erwartet_status.as_deref() == Some("nicht_berechenbar") {
        if ustva::buchen(r, &g).is_err() {
            return Ok(Gedeckt::new());
        }
        // Every period an event touches must be blocked somewhere.
        let mut perioden = BTreeSet::new();
        for v in &k.gegeben.vorgaenge {
            for d in [v.leistung(), v.rechnungsdatum]
                .into_iter()
                .flatten()
                .chain(v.zahlungen.iter().map(|z| z.datum))
            {
                perioden.insert(kennung(d, quartal));
            }
        }
        for p in &perioden {
            if let Some(l) = melden(r, k, &g, p)?
                && l.ergebnis.pruefungen.iter().any(|x| !x.ok)
            {
                return Ok(Gedeckt::new());
            }
        }
        return Err(format!(
            "open in the source, the engine computes {perioden:?} without blocking"
        ));
    }
    let (_, perioden) = variante(r, &k.erwartet).ok_or("no expected period")?;
    let mut diff = vec![];
    let mut gedeckt = Gedeckt::new();
    for p in &perioden {
        let lauf = melden(r, k, &g, &p.zeitraum)?;
        match (lauf, p.abgabe) {
            (None, Some(false)) => {}
            (None, _) => diff.push(format!("{}: no Meldung due", p.zeitraum)),
            (Some(_), Some(false)) => diff.push(format!("{}: a Meldung is due, expected none", p.zeitraum)),
            (Some(l), _) if p.berichtigung == Some(false) => {
                let jetzt = decuma_meldung::kennzahlwerte(&r.def, &l.werte);
                let u = k
                    .gegeben
                    .uebermittelt
                    .iter()
                    .flat_map(|u| u.alle())
                    .find(|u| u.zeitraum == p.zeitraum);
                if u.is_none_or(|u| u.kennzahlen != jetzt) {
                    diff.push(format!(
                        "{}: expected no corrected Voranmeldung, the engine computes {jetzt:?}",
                        p.zeitraum
                    ));
                }
            }
            (Some(l), _) => {
                let mut d = vergleichen(r, &k.id, p, &l);
                if let Some(soll) = k.erwartet.get("abweichung").and_then(|x| x.as_array()) {
                    let ist = formular::tax_by_sum(&l.ergebnis);
                    let same = soll.len() == ist.len()
                        && soll.iter().zip(&ist).all(|(s, i)| {
                            let x = |f: &str| s.get(f).and_then(|x| x.as_str()).unwrap_or_default();
                            (
                                x("kz"),
                                betrag(x("gebucht")),
                                betrag(x("gemeldet")),
                                betrag(x("differenz")),
                            ) == (i.kennzahl.as_str(), i.booked, i.declared, i.difference)
                        });
                    if !same {
                        d.push(format!("tax by sum {ist:?}, expected {soll:?}"));
                    }
                }
                // A Vorgang without a Rechnung on a key whose tax the recipient owes: the capture warns.
                if p.warnung.as_deref().is_some_and(|w| w.contains("keine Rechnung"))
                    && !k.gegeben.vorgaenge.iter().any(|v| {
                        matches!(v.rechnung_erhalten, Some(Erhalten::Nie(false)))
                            && schluessel(v)
                                .ok()
                                .flatten()
                                .and_then(|key| r.schluessel.iter().find(|x| x.schluessel == key))
                                .is_some_and(decuma_buchhaltung::journal::ohne_rechnung_warnen)
                    })
                {
                    d.push("expected the warning about the missing Rechnung".into());
                }
                // A declared Sondervorauszahlung not paid: deducted all the same, with the warning.
                if let Some(w) = p.warnung.as_deref().filter(|w| w.contains("Sondervorauszahlung")) {
                    let s = k.gegeben.sondervorauszahlung.as_ref();
                    let warnt = s.zip(ustva::zeitraum(&p.zeitraum).ok()).and_then(|(s, z)| {
                        formular::sondervorauszahlung_unbezahlt(
                            s.angemeldet_kennzahl_38,
                            s.gezahlt.unwrap_or(true),
                            z.von,
                        )
                    });
                    if warnt.as_ref().is_none_or(|(_, de)| {
                        !w.starts_with(de.split(" von ").next().unwrap_or_default()) || !de.contains("nicht gezahlt")
                    }) {
                        d.push(format!("expected the warning {w:?}, the engine warns {warnt:?}"));
                    }
                }
                if d.is_empty() {
                    gedeckt.extend(ustva::gemeldet(r, &l.ergebnis, &l.werte));
                }
                diff.extend(d.into_iter().map(|x| format!("{}: {x}", p.zeitraum)));
            }
        }
    }
    if diff.is_empty() {
        gedeckt.extend(ustva::gebucht(&ustva::buchen(r, &g).map_err(|e| e.message)?));
        Ok(gedeckt)
    } else {
        Err(diff.join("; "))
    }
}

pub struct Ergebnis {
    /// Runs of the cases with rounding variants under the other settings of the parameters.
    pub varianten: (usize, usize),
    pub n: usize,
    pub bestanden: usize,
    pub abweichend: Vec<String>,
    pub fehler: Vec<String>,
    pub gedeckt: BTreeMap<String, Vec<String>>,
}

pub fn alle(r: &Regeln) -> Ergebnis {
    let dir = crate::wurzel().join("tests/cases/katalog");
    let liste: Abweichungen =
        toml::from_str(&std::fs::read_to_string(dir.join("abweichungen.toml")).unwrap_or_default())
            .expect("abweichungen.toml");
    let bekannt: BTreeMap<&str, &str> = liste
        .abweichung
        .iter()
        .map(|a| (a.id.as_str(), a.herleitung.as_str()))
        .collect();
    let mut fehler_liste = crate::urteile_pruefen(
        liste
            .abweichung
            .iter()
            .map(|a| (a.id.as_str(), a.urteil.as_str(), a.herleitung.as_str())),
    );
    let mut e = Ergebnis {
        varianten: (0, 0),
        n: 0,
        bestanden: 0,
        abweichend: vec![],
        fehler: std::mem::take(&mut fehler_liste),
        gedeckt: BTreeMap::new(),
    };
    let mut dateien: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|x| x.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "toml") && !p.to_string_lossy().ends_with("abweichungen.toml")
            // the name fields of the data sets: their own runner (katalog_name.rs)
            && !p.ends_with("datensatz-name.toml")
        })
        .collect();
    dateien.sort();
    let mut ids = BTreeSet::new();
    let mut gegeben = BTreeMap::new();
    // Every setting of the two rounding parameters, the shipped one first; a case with named
    // variants is checked against the variant matching each setting.
    let einstellungen: Vec<Regeln> = [
        ("exakte_summe", "abschneiden"),
        ("gerundete_bmg", "kaufmaennisch"),
        ("gerundete_bmg", "abschneiden"),
        ("exakte_summe", "kaufmaennisch"),
    ]
    .into_iter()
    .map(|(basis, richtung)| {
        let mut x = Regeln::laden();
        for p in &mut x.def.parameter {
            match p.schluessel.as_str() {
                "steuer_basis" => p.wert = basis.into(),
                "bemessungsgrundlage" => p.wert = richtung.into(),
                _ => {}
            }
        }
        x
    })
    .filter(|x| {
        let w = |n: &str| {
            x.def
                .parameter
                .iter()
                .find(|p| p.schluessel == n)
                .map(|p| p.wert.clone())
        };
        let v = |n: &str| {
            r.def
                .parameter
                .iter()
                .find(|p| p.schluessel == n)
                .map(|p| p.wert.clone())
        };
        (w("steuer_basis"), w("bemessungsgrundlage")) != (v("steuer_basis"), v("bemessungsgrundlage"))
    })
    .collect();
    for pfad in dateien {
        let d: toml::Table = match toml::from_str(&std::fs::read_to_string(&pfad).unwrap()) {
            Ok(d) => d,
            Err(x) => {
                e.fehler.push(format!("{}: {x}", pfad.display()));
                continue;
            }
        };
        for v in d["fall"].as_array().into_iter().flatten() {
            e.n += 1;
            let id = v.get("id").and_then(|x| x.as_str()).unwrap_or_default().to_string();
            let mut k: KFall = match v.clone().try_into() {
                Ok(k) => k,
                // Facts the runner does not know: only of a case known as not built.
                Err(_) if bekannt.contains_key(id.as_str()) => {
                    ids.insert(id.clone());
                    e.abweichend.push(id);
                    continue;
                }
                Err(x) => {
                    e.fehler.push(format!("{id}: {x}"));
                    continue;
                }
            };
            // A Rechnung naming only a month (§ 31 Abs. 4 UStDV, ustva-vst-024): the person enters a
            // day of that month as the Leistungsdatum; every day gives the same period.
            for v in &mut k.gegeben.vorgaenge {
                if let (None, Some(t)) = (v.leistungsdatum, &v.leistungszeitpunkt_auf_dem_beleg) {
                    v.leistungsdatum = gedruckt(t).leistungsdatum.map(|x| x.wert);
                }
                if let (None, Some(m)) = (v.leistungsdatum, &v.leistungszeitraum) {
                    v.leistungsdatum = NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").ok();
                }
            }
            let mut res = issuer_answers(&mut k).and_then(|()| fall(r, &k));
            if !ids.insert(k.id.clone()) {
                res = Err("duplicate id".into());
            }
            if let Some(a) = gegeben.insert(serde_json::to_string(&k.gegeben).unwrap(), k.id.clone()) {
                res = Err(format!("same given as {a}"));
            }
            if !bekannt.contains_key(k.id.as_str()) && k.erwartet.keys().any(|n| n.starts_with("variante_")) {
                for x in &einstellungen {
                    e.varianten.0 += 1;
                    match fall(x, &k) {
                        Ok(_) => e.varianten.1 += 1,
                        Err(d) => e.fehler.push(format!(
                            "{} (rounding variant {:?}): {d}",
                            k.id,
                            x.def.parameter.iter().map(|p| p.wert.as_str()).collect::<Vec<_>>()
                        )),
                    }
                }
            }
            match (res, bekannt.get(k.id.as_str())) {
                (Ok(g), None) => {
                    e.bestanden += 1;
                    for i in g {
                        e.gedeckt.entry(i).or_default().push(k.id.clone());
                    }
                }
                (Err(_), Some(_)) => e.abweichend.push(k.id.clone()),
                (Ok(_), Some(_)) => e
                    .fehler
                    .push(format!("{}: passes now; remove it from abweichungen.toml", k.id)),
                (Err(x), None) => e.fehler.push(format!("{} [{} | {}]: {x}", k.id, k.quelle_kb, k.norm)),
            }
        }
    }
    for id in bekannt.keys().filter(|i| !ids.contains(**i)) {
        e.fehler.push(format!("abweichungen.toml names {id}, which is no case"));
    }
    e
}
