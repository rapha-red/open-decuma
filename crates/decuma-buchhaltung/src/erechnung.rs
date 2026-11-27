//! Books 3: the structured e-invoice (kb accounting/e-rechnung-erzeugen-xrechnung-und-zugferd.md).
//! One model of the EN 16931 from the issued Rechnung, written as XRechnung in UBL (Invoice and
//! CreditNote) or as CII (XRechnung, or the ZUGFeRD profile EN 16931 that `pdf` embeds in a
//! PDF/A-3). Totals by BR-CO-10 to 16, the tax per category and rate by BR-CO-17 exactly
//! (no tolerance). One writer per syntax, golden files and the KoSIT validator in the case suite.

use chrono::NaiveDate;
use decuma_commands::Error;
use decuma_core::Betrag;
use serde::Deserialize;

use crate::rechnung::Absender;
use crate::regeln::steuer_aus_netto;
use crate::validation;

/// Identifiers of the formats from the rule data (art `e_rechnung`).
#[derive(Clone, Debug, Deserialize)]
pub struct Format {
    pub schluessel: String,
    pub kennung: String,
    #[serde(default)]
    pub prozess: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    /// XRechnung in UBL 2.1.
    XrechnungUbl,
    /// XRechnung in CII.
    XrechnungCii,
    /// ZUGFeRD, profile EN 16931 (CII), for the PDF/A-3.
    Zugferd,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Kaeufer {
    pub name: String,
    #[serde(default)]
    pub strasse: Option<String>,
    #[serde(default)]
    pub plz: Option<String>,
    #[serde(default)]
    pub ort: Option<String>,
    pub land: String,
    #[serde(default)]
    pub ust_idnr: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    /// BT-10: the Leitweg-ID, the Kunde's reference or the Kundennummer.
    #[serde(default)]
    pub referenz: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Zeile {
    pub bezeichnung: String,
    pub menge: Betrag,
    pub einheit: String,
    pub preis_netto: Betrag,
    pub steuerschluessel: String,
    pub steuersatz: Betrag,
}

/// An Anzahlung a Schlussrechnung deducts (§ 14 Abs. 5 Satz 2 UStG; Abschnitt 14.8 Abs. 7 UStAE):
/// the Anzahlungsrechnung, the day of the last receipt, the Entgelt and the tax received.
#[derive(Clone, Debug, Deserialize, serde::Serialize, schemars::JsonSchema)]
#[schemars(rename = "AnzahlungAbzug")]
pub struct Abzug {
    pub number: String,
    // Internal: kb e-rechnung-erzeugen-xrechnung-und-zugferd.md 4.5, Regel 2
    /// The date of the Anzahlungsrechnung: in CII only the first one fits BG-3, so BT-22 names each
    /// with number and date.
    pub issued_on: NaiveDate,
    pub received_until: NaiveDate,
    pub net: Betrag,
    pub tax: Betrag,
}

impl Abzug {
    /// The text of BT-22 and of the page: the gross deducted with the tax it contains (Abschnitt
    /// 14.8 Abs. 7 Satz 4 UStAE; BMF vom 15.10.2026, Rn. 3: the sum in BT-113, the details in BT-22).
    pub fn text(&self) -> String {
        let d = |b: Betrag| crate::rechnung::betrag_text(b);
        // Without tax shown on the Anzahlungsrechnung (Kleinunternehmer, steuerfrei, nicht steuerbar)
        // there is no tax to deduct (Abschnitt 14.8 Abs. 7 Satz 1 UStAE).
        if self.tax.is_zero() {
            return format!(
                "Abzüglich Anzahlung gemäß Anzahlungsrechnung {} vom {}, vereinnahmt bis {}: {} EUR.",
                self.number,
                self.issued_on.format("%d.%m.%Y"),
                self.received_until.format("%d.%m.%Y"),
                d(self.net)
            );
        }
        format!(
            "Abzüglich Anzahlung gemäß Anzahlungsrechnung {} vom {}, vereinnahmt bis {}: {} EUR, darin Entgelt {} EUR und Umsatzsteuer {} EUR.",
            self.number,
            self.issued_on.format("%d.%m.%Y"),
            self.received_until.format("%d.%m.%Y"),
            d(self.net + self.tax),
            d(self.net),
            d(self.tax)
        )
    }
}

/// The issued document as the writers need it.
#[derive(Clone, Debug, Deserialize)]
pub struct Beleg {
    /// BT-3: 380 Rechnung (also the Schlussrechnung), 384 Storno or Korrektur (kb 4.4), 381
    /// Gutschrift, 386 Anzahlungsrechnung (kb 4.4: a warning of BR-DE-17 in an XRechnung).
    pub typ: String,
    pub nummer: String,
    pub rechnungsdatum: NaiveDate,
    pub faellig_am: NaiveDate,
    #[serde(default)]
    pub leistungsdatum: Option<NaiveDate>,
    #[serde(default)]
    pub leistungszeitraum: Option<(NaiveDate, NaiveDate)>,
    pub absender: Absender,
    pub kaeufer: Kaeufer,
    pub zeilen: Vec<Zeile>,
    /// BG-3: the Rechnung a 384 refers to (number, date).
    #[serde(default)]
    pub bezug: Option<(String, NaiveDate)>,
    /// Notes of the document in BT-22 (a 386: the expected time of the supply, § 31 Abs. 4 UStDV).
    #[serde(default)]
    pub notizen: Vec<String>,
    /// A Schlussrechnung (380): the Anzahlungen deducted, in BT-113 and BT-22.
    #[serde(default)]
    pub deductions: Vec<Abzug>,
    /// A Schlussrechnung: one BG-3 (BT-25, BT-26) per Anzahlungsrechnung it names, paid or not
    /// (kb e-rechnung-erzeugen-xrechnung-und-zugferd.md, 4.5 Regel 2; XRechnung 3.0.2, BG-3).
    #[serde(default)]
    pub preceding: Vec<(String, NaiveDate)>,
    /// BT-7: the day the payment an Anzahlungsrechnung bills was received, when before the
    /// invoice date (§ 14 Abs. 4 Satz 1 Nr. 6 UStG; kb 2.3; BR-CO-03 excludes BT-8, never written).
    #[serde(default)]
    pub tax_point_date: Option<NaiveDate>,
}

impl Beleg {
    /// BT-113: the gross of the Anzahlungen deducted.
    pub fn vorausbezahlt(&self) -> Betrag {
        self.deductions.iter().map(|a| a.net + a.tax).sum()
    }
}

/// VAT category of the EN 16931 (kb 3.1, 3.2): code, exemption text, VATEX code.
fn kategorie(key: &str) -> Option<(&'static str, Option<&'static str>, Option<&'static str>)> {
    const RC: &str = "Steuerschuldnerschaft des Leistungsempfängers";
    Some(match key {
        "UST_19" | "UST_7" => ("S", None, None),
        "KLEINUNTERNEHMER" => (
            "E",
            Some("Kein Ausweis von Umsatzsteuer, da Kleinunternehmer gemäß § 19 UStG"),
            None,
        ),
        "NSTB_EU_B2B" | "UST_13B_AUSGANG" => ("AE", Some(RC), Some("VATEX-EU-AE")),
        "FREI_IGL" => (
            "K",
            Some("Steuerfreie innergemeinschaftliche Lieferung"),
            Some("VATEX-EU-IC"),
        ),
        "FREI_MIT_VST" => ("G", Some(AUSFUHR), Some("VATEX-EU-G")),
        // Not taxable at home, a business abroad (kb 3.2: O with VATEX-EU-O, no VAT identifiers).
        "NSTB_AUSLAND" => ("O", Some("nicht steuerbar"), Some("VATEX-EU-O")),
        _ => return None,
    })
}

/// The fixed text of an export (kb 3.2).
const AUSFUHR: &str = "Steuerfreie Ausfuhrlieferung";

/// The category of a line of this Beleg: an export without the seller's USt-IdNr. is E with the
/// same text and no code (BR-G-02 asks for BT-31; kb 3.2, "Ausfuhrlieferung, G oder E").
fn kategorie_der_zeile(b: &Beleg, z: &Zeile) -> Option<(&'static str, Option<&'static str>, Option<&'static str>)> {
    match kategorie(&z.steuerschluessel)? {
        ("G", _, _) if leer(&b.absender.ust_idnr) => Some(("E", Some(AUSFUHR), None)),
        k => Some(k),
    }
}

/// A line of category O carries no rate (BR-O-05); the VAT breakdown keeps its rate 0 (BR-DE-14).
fn mit_satz(kat: &str) -> bool {
    kat != "O"
}

struct Gruppe {
    kat: &'static str,
    satz: Betrag,
    basis: Betrag,
    steuer: Betrag,
    grund: Option<&'static str>,
    code: Option<&'static str>,
}

fn rund(b: Betrag) -> Betrag {
    b.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
}

fn leer(s: &Option<String>) -> bool {
    s.as_deref().is_none_or(|s| s.trim().is_empty())
}

fn fehlt(was: &[&str]) -> Error {
    let l = was.join("; ");
    // The Command that takes the first missing field (next_command): the sender's with
    // invoice_details.set, its IBAN with invoice_details.set_sender_identity, the customer's with
    // business_partner.update.
    let wo = if l.contains("sender.") {
        " (invoice_details.set)"
    } else if l.contains("IBAN des Unternehmens") || l.contains("E-Mail des Unternehmens") {
        " (invoice_details.set_sender_identity)"
    } else if l.contains("des Kunden") {
        " (business_partner.update)"
    } else {
        ""
    };
    validation(
        format!("the e-invoice cannot be written without: {l}"),
        format!("Für die E-Rechnung fehlt: {l}"),
    )
    .next(format!("Enter: {l}{wo}; or issue this Rechnung as PDF."))
    .next_de(format!("Eintragen: {l}; oder diese Rechnung als PDF ausstellen"))
}

/// The checks of kb "Folgen für die Software" before a file is written, and the VAT breakdown.
fn gruppen(b: &Beleg, x: bool) -> Result<Vec<Gruppe>, Error> {
    let mut g: Vec<Gruppe> = vec![];
    for z in &b.zeilen {
        let Some((kat, grund, code)) = kategorie_der_zeile(b, z) else {
            return Err(validation(
                format!("no e-invoice for the treatment {}", z.steuerschluessel),
                "Für diese Behandlung erstellt Decuma keine E-Rechnung.".to_string(),
            )
            .next("Issue this Rechnung as PDF (Format pdf).")
            .next_de("Diese Rechnung als PDF ausstellen (Format pdf)"));
        };
        let satz = if kat == "S" { z.steuersatz } else { Betrag::ZERO };
        let netto = rund(z.menge * z.preis_netto);
        match g.iter_mut().find(|x| x.kat == kat && x.satz == satz) {
            Some(x) => x.basis += netto,
            None => g.push(Gruppe {
                kat,
                satz,
                basis: netto,
                steuer: Betrag::ZERO,
                grund,
                code,
            }),
        }
    }
    for x in &mut g {
        x.steuer = steuer_aus_netto(x.basis, x.satz);
    }
    let a = &b.absender;
    let k = &b.kaeufer;
    let mut f: Vec<&str> = vec![];
    if leer(&a.name) || leer(&a.strasse) || leer(&a.plz) || leer(&a.ort) {
        f.push("Name und Anschrift des Unternehmens");
    }
    if leer(&k.strasse) || leer(&k.plz) || leer(&k.ort) {
        f.push("Anschrift des Kunden");
    }
    let kats: Vec<&str> = g.iter().map(|x| x.kat).collect();
    // BR-O-11 to 14: a non-taxable line makes the whole Rechnung category O.
    if kats.contains(&"O") && kats.len() > 1 {
        return Err(validation(
            "a non-taxable position (category O) cannot share an e-invoice with other categories (BR-O-11)",
            "Eine nicht steuerbare Position (Kategorie O) kann nicht mit anderen Positionen in einer E-Rechnung stehen.",
        )
        .next("Issue two Rechnungen: one for the non-taxable positions, one for the others.")
        .next_de("Zwei Rechnungen ausstellen: eine für die nicht steuerbaren Positionen, eine für die übrigen"));
    }
    // BR-O-02: no VAT identifier in category O; the Steuernummer in BT-32 and BT-29 (BR-CO-26).
    if kats.contains(&"O") && leer(&a.steuernummer) {
        return Err(validation(
            "an e-invoice for a service not taxable at home (category O) carries no USt-IdNr. and needs the company's Steuernummer",
            "Eine E-Rechnung über eine im Inland nicht steuerbare Leistung (Kategorie O) enthält keine USt-IdNr. und braucht die Steuernummer des Unternehmens; trage die Steuernummer ein oder stelle die Rechnung als PDF aus (für einen Kunden im Ausland besteht keine Pflicht zur E-Rechnung).",
        )
        .next("Enter the company's Steuernummer, or issue this Rechnung as PDF.")
        .next_de("Steuernummer des Unternehmens eintragen oder diese Rechnung als PDF ausstellen"));
    }
    // BR-CO-26: without a VAT identifier the Steuernummer stands in BT-29 (kb 7.4).
    if leer(&a.ust_idnr) && leer(&a.steuernummer) {
        f.push("Steuernummer oder USt-IdNr. des Unternehmens");
    }
    // BR-IC-2: the seller's VAT identifier; BR-AE-2, BR-IC-2: the buyer's.
    if kats.contains(&"K") && leer(&a.ust_idnr) {
        f.push("USt-IdNr. des Unternehmens");
    }
    if kats.iter().any(|k| matches!(*k, "K" | "AE")) && leer(&k.ust_idnr) {
        f.push("USt-IdNr. des Kunden");
    }
    // BR-IC-11, BR-IC-12: date of the supply and the country of destination.
    if kats.contains(&"K") && b.leistungsdatum.is_none() && b.leistungszeitraum.is_none() {
        f.push("Leistungsdatum");
    }
    if kats.contains(&"K") && k.land.trim().is_empty() {
        f.push("Land des Kunden (Bestimmungsland)");
    }
    // kb 4.4: a 384 names the Rechnung it corrects (BG-3).
    if b.typ == "384" && b.bezug.is_none() {
        f.push("Bezug auf die ursprüngliche Rechnung (Nummer und Datum)");
    }
    // BR-CO-16: BT-115 = BT-112 - BT-113; only a 380 deducts, and never more than its total.
    let brutto: Betrag = g.iter().map(|x| x.basis + x.steuer).sum();
    if !b.deductions.is_empty() && (b.typ != "380" || b.vorausbezahlt() > brutto) {
        return Err(validation(
            "the Anzahlungen deducted exceed the total of the Schlussrechnung",
            "Die abgezogenen Anzahlungen übersteigen den Gesamtbetrag der Schlussrechnung.",
        )
        .next("Check the positions and the Anzahlungsrechnungen named.")
        .next_de("Positionen und genannte Anzahlungsrechnungen prüfen"));
    }
    if x {
        // XRechnung: BR-DE-15, BR-DE-2 to 9, BR-DE-1, PEPPOL R010 and R020 (kb 2.2).
        if leer(&k.referenz) {
            f.push("Leitweg-ID oder Kundennummer des Kunden");
        }
        if leer(&a.telefon) {
            f.push("Telefon des Unternehmens (Rechnungsangaben, sender.phone)");
        }
        if leer(&a.email) {
            f.push("E-Mail des Unternehmens (Rechnungsangaben, email)");
        }
        if leer(&k.email) {
            f.push("E-Mail-Adresse für Rechnungen des Kunden");
        }
        if leer(&a.iban) {
            f.push("IBAN des Unternehmens (Rechnungsangaben, iban)");
        }
    }
    if !f.is_empty() {
        return Err(fehlt(&f));
    }
    Ok(g)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn betrag(b: Betrag) -> String {
    format!("{:.2}", rund(b))
}

fn zahl(b: Betrag) -> String {
    b.normalize().to_string()
}

fn preis(b: Betrag) -> String {
    if b.normalize().scale() <= 2 { betrag(b) } else { zahl(b) }
}

/// UN/ECE Rec. 20: hours as HUR, everything else as C62 ("one") with the unit in the name (kb 7.2
/// names only these two codes).
fn einheit(z: &Zeile) -> (&'static str, String) {
    let e = z.einheit.trim().to_lowercase();
    if matches!(e.as_str(), "std" | "std." | "stunde" | "stunden" | "h") {
        ("HUR", z.bezeichnung.clone())
    } else if matches!(e.as_str(), "" | "stk" | "stk." | "stück" | "x") {
        ("C62", z.bezeichnung.clone())
    } else {
        ("C62", format!("{} ({})", z.bezeichnung, z.einheit.trim()))
    }
}

struct W(String);

impl W {
    fn el(&mut self, tag: &str, wert: &str) {
        self.0 += &format!("<{tag}>{}</{tag}>", esc(wert));
    }
    fn attr(&mut self, tag: &str, a: &str, v: &str, wert: &str) {
        self.0 += &format!("<{tag} {a}=\"{}\">{}</{tag}>", esc(v), esc(wert));
    }
    fn auf(&mut self, tag: &str) {
        self.0 += &format!("<{tag}>");
    }
    fn zu(&mut self, tag: &str) {
        self.0 += &format!("</{tag}>");
    }
}

struct Summen {
    netto: Betrag,
    steuer: Betrag,
    brutto: Betrag,
}

fn summen(g: &[Gruppe]) -> Summen {
    let netto: Betrag = g.iter().map(|x| x.basis).sum();
    let steuer: Betrag = g.iter().map(|x| x.steuer).sum();
    Summen {
        netto,
        steuer,
        brutto: netto + steuer,
    }
}

fn notizen(b: &Beleg) -> Vec<String> {
    let mut n = vec![];
    if let Some((nr, d)) = &b.bezug {
        n.push(format!("Bezug auf die Rechnung {nr} vom {}.", d.format("%d.%m.%Y")));
    }
    n.extend(b.notizen.iter().cloned());
    n.extend(b.deductions.iter().map(Abzug::text));
    n
}

fn zahlungsbedingung(b: &Beleg) -> String {
    format!("Zahlbar bis {} ohne Abzug.", b.faellig_am.format("%d.%m.%Y"))
}

/// XRechnung in UBL 2.1: Invoice for 380 and 384, CreditNote for 381 (kb 4.4, 7.3).
/// The Beleg as written: in category O without the seller's VAT identifier (BR-O-02).
fn fuer_datei(b: &Beleg, g: &[Gruppe]) -> Beleg {
    let mut b = b.clone();
    if g.iter().any(|x| x.kat == "O") {
        b.absender.ust_idnr = None;
    }
    b
}

pub fn ubl(b: &Beleg, f: &Format) -> Result<String, Error> {
    let g = gruppen(b, true)?;
    let b = &fuer_datei(b, &g);
    let s = summen(&g);
    let gut = b.typ == "381";
    let (root, ns) = if gut {
        (
            "CreditNote",
            "urn:oasis:names:specification:ubl:schema:xsd:CreditNote-2",
        )
    } else {
        ("Invoice", "urn:oasis:names:specification:ubl:schema:xsd:Invoice-2")
    };
    let a = &b.absender;
    let k = &b.kaeufer;
    let mut w = W(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<ubl:{root} xmlns:ubl=\"{ns}\" xmlns:cac=\"urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2\" xmlns:cbc=\"urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2\">"
    ));
    w.el("cbc:CustomizationID", &f.kennung);
    w.el("cbc:ProfileID", f.prozess.as_deref().unwrap_or_default());
    w.el("cbc:ID", &b.nummer);
    w.el("cbc:IssueDate", &b.rechnungsdatum.to_string());
    if !gut {
        w.el("cbc:DueDate", &b.faellig_am.to_string());
        w.el("cbc:InvoiceTypeCode", &b.typ);
    } else {
        w.el("cbc:CreditNoteTypeCode", &b.typ);
    }
    for n in notizen(b) {
        w.el("cbc:Note", &n);
    }
    if let Some(d) = b.tax_point_date {
        w.el("cbc:TaxPointDate", &d.to_string());
    }
    w.el("cbc:DocumentCurrencyCode", "EUR");
    w.el("cbc:BuyerReference", k.referenz.as_deref().unwrap_or_default());
    if let Some((von, bis)) = b.leistungszeitraum {
        w.auf("cac:InvoicePeriod");
        w.el("cbc:StartDate", &von.to_string());
        w.el("cbc:EndDate", &bis.to_string());
        w.zu("cac:InvoicePeriod");
    }
    for (nr, d) in b.bezug.iter().chain(&b.preceding) {
        w.auf("cac:BillingReference");
        w.auf("cac:InvoiceDocumentReference");
        w.el("cbc:ID", nr);
        w.el("cbc:IssueDate", &d.to_string());
        w.zu("cac:InvoiceDocumentReference");
        w.zu("cac:BillingReference");
    }
    let partei = |w: &mut W,
                  rolle: &str,
                  name: &str,
                  strasse: &Option<String>,
                  plz: &Option<String>,
                  ort: &Option<String>,
                  land: &str,
                  email: &Option<String>| {
        w.auf(rolle);
        w.auf("cac:Party");
        w.attr("cbc:EndpointID", "schemeID", "EM", email.as_deref().unwrap_or_default());
        let _ = name;
        w.auf("cac:PostalAddress");
        w.el("cbc:StreetName", strasse.as_deref().unwrap_or_default());
        w.el("cbc:CityName", ort.as_deref().unwrap_or_default());
        w.el("cbc:PostalZone", plz.as_deref().unwrap_or_default());
        w.auf("cac:Country");
        w.el("cbc:IdentificationCode", land);
        w.zu("cac:Country");
        w.zu("cac:PostalAddress");
    };
    let steuer_schema = |w: &mut W, id: &str, schema: &str| {
        w.auf("cac:PartyTaxScheme");
        w.el("cbc:CompanyID", id);
        w.auf("cac:TaxScheme");
        w.el("cbc:ID", schema);
        w.zu("cac:TaxScheme");
        w.zu("cac:PartyTaxScheme");
    };
    let name = a.name.clone().unwrap_or_default();
    let ku = g.iter().any(|x| x.kat == "E");
    // Seller: BT-34, BT-29 (Steuernummer without a VAT id), address, BT-31, BT-32, BT-27, BT-33, BG-6.
    {
        w.auf("cac:AccountingSupplierParty");
        w.auf("cac:Party");
        w.attr(
            "cbc:EndpointID",
            "schemeID",
            "EM",
            a.email.as_deref().unwrap_or_default(),
        );
        if leer(&a.ust_idnr) {
            w.auf("cac:PartyIdentification");
            w.el("cbc:ID", a.steuernummer.as_deref().unwrap_or_default());
            w.zu("cac:PartyIdentification");
        }
        w.auf("cac:PostalAddress");
        w.el("cbc:StreetName", a.strasse.as_deref().unwrap_or_default());
        w.el("cbc:CityName", a.ort.as_deref().unwrap_or_default());
        w.el("cbc:PostalZone", a.plz.as_deref().unwrap_or_default());
        w.auf("cac:Country");
        w.el("cbc:IdentificationCode", a.land.as_deref().unwrap_or("DE"));
        w.zu("cac:Country");
        w.zu("cac:PostalAddress");
        if let Some(u) = a.ust_idnr.as_deref().filter(|s| !s.is_empty()) {
            steuer_schema(&mut w, u, "VAT");
        } else if let Some(n) = a.steuernummer.as_deref() {
            steuer_schema(&mut w, n, "FC");
        }
        w.auf("cac:PartyLegalEntity");
        w.el("cbc:RegistrationName", &name);
        if let Some(h) = a.handelsregister.as_deref().filter(|s| !s.trim().is_empty()) {
            w.el("cbc:CompanyID", h);
        }
        if ku {
            w.el(
                "cbc:CompanyLegalForm",
                "Kein Ausweis von Umsatzsteuer, da Kleinunternehmer gemäß § 19 UStG",
            );
        }
        w.zu("cac:PartyLegalEntity");
        w.auf("cac:Contact");
        w.el("cbc:Name", &name);
        w.el("cbc:Telephone", a.telefon.as_deref().unwrap_or_default());
        w.el("cbc:ElectronicMail", a.email.as_deref().unwrap_or_default());
        w.zu("cac:Contact");
        w.zu("cac:Party");
        w.zu("cac:AccountingSupplierParty");
    }
    partei(
        &mut w,
        "cac:AccountingCustomerParty",
        &k.name,
        &k.strasse,
        &k.plz,
        &k.ort,
        &k.land,
        &k.email,
    );
    if let Some(u) = k
        .ust_idnr
        .as_deref()
        .filter(|_| g.iter().any(|x| matches!(x.kat, "AE" | "K")))
    {
        steuer_schema(&mut w, u, "VAT");
    }
    w.auf("cac:PartyLegalEntity");
    w.el("cbc:RegistrationName", &k.name);
    w.zu("cac:PartyLegalEntity");
    w.zu("cac:Party");
    w.zu("cac:AccountingCustomerParty");
    if b.leistungsdatum.is_some() || g.iter().any(|x| x.kat == "K") {
        w.auf("cac:Delivery");
        if let Some(d) = b.leistungsdatum {
            w.el("cbc:ActualDeliveryDate", &d.to_string());
        }
        if g.iter().any(|x| x.kat == "K") {
            // BT-80 with city and post code of the buyer (BR-DE-10, BR-DE-11).
            w.auf("cac:DeliveryLocation");
            w.auf("cac:Address");
            w.el("cbc:CityName", k.ort.as_deref().unwrap_or_default());
            w.el("cbc:PostalZone", k.plz.as_deref().unwrap_or_default());
            w.auf("cac:Country");
            w.el("cbc:IdentificationCode", &k.land);
            w.zu("cac:Country");
            w.zu("cac:Address");
            w.zu("cac:DeliveryLocation");
        }
        w.zu("cac:Delivery");
    }
    w.auf("cac:PaymentMeans");
    w.el("cbc:PaymentMeansCode", "58");
    w.el("cbc:PaymentID", &b.nummer);
    w.auf("cac:PayeeFinancialAccount");
    w.el("cbc:ID", a.iban.as_deref().unwrap_or_default());
    w.zu("cac:PayeeFinancialAccount");
    w.zu("cac:PaymentMeans");
    w.auf("cac:PaymentTerms");
    w.el("cbc:Note", &zahlungsbedingung(b));
    w.zu("cac:PaymentTerms");
    let kat_xml = |w: &mut W, tag: &str, x: &Gruppe, mit_grund: bool| {
        w.auf(tag);
        w.el("cbc:ID", x.kat);
        if mit_grund || mit_satz(x.kat) {
            w.el("cbc:Percent", &zahl(x.satz));
        }
        if mit_grund {
            if let Some(c) = x.code {
                w.el("cbc:TaxExemptionReasonCode", c);
            }
            if let Some(t) = x.grund {
                w.el("cbc:TaxExemptionReason", t);
            }
        }
        w.auf("cac:TaxScheme");
        w.el("cbc:ID", "VAT");
        w.zu("cac:TaxScheme");
        w.zu(tag);
    };
    w.auf("cac:TaxTotal");
    w.attr("cbc:TaxAmount", "currencyID", "EUR", &betrag(s.steuer));
    for x in &g {
        w.auf("cac:TaxSubtotal");
        w.attr("cbc:TaxableAmount", "currencyID", "EUR", &betrag(x.basis));
        w.attr("cbc:TaxAmount", "currencyID", "EUR", &betrag(x.steuer));
        kat_xml(&mut w, "cac:TaxCategory", x, true);
        w.zu("cac:TaxSubtotal");
    }
    w.zu("cac:TaxTotal");
    w.auf("cac:LegalMonetaryTotal");
    w.attr("cbc:LineExtensionAmount", "currencyID", "EUR", &betrag(s.netto));
    w.attr("cbc:TaxExclusiveAmount", "currencyID", "EUR", &betrag(s.netto));
    w.attr("cbc:TaxInclusiveAmount", "currencyID", "EUR", &betrag(s.brutto));
    if !b.deductions.is_empty() {
        w.attr("cbc:PrepaidAmount", "currencyID", "EUR", &betrag(b.vorausbezahlt()));
    }
    w.attr(
        "cbc:PayableAmount",
        "currencyID",
        "EUR",
        &betrag(s.brutto - b.vorausbezahlt()),
    );
    w.zu("cac:LegalMonetaryTotal");
    let (zeile, menge) = if gut {
        ("cac:CreditNoteLine", "cbc:CreditedQuantity")
    } else {
        ("cac:InvoiceLine", "cbc:InvoicedQuantity")
    };
    for (i, z) in b.zeilen.iter().enumerate() {
        let (code, bez) = einheit(z);
        let x = g
            .iter()
            .find(|x| kategorie_der_zeile(b, z).is_some_and(|k| k.0 == x.kat))
            .expect("group");
        w.auf(zeile);
        w.el("cbc:ID", &(i + 1).to_string());
        w.attr(menge, "unitCode", code, &zahl(z.menge));
        w.attr(
            "cbc:LineExtensionAmount",
            "currencyID",
            "EUR",
            &betrag(z.menge * z.preis_netto),
        );
        w.auf("cac:Item");
        w.el("cbc:Name", &bez);
        let x = Gruppe {
            kat: x.kat,
            satz: if x.kat == "S" { z.steuersatz } else { Betrag::ZERO },
            basis: Betrag::ZERO,
            steuer: Betrag::ZERO,
            grund: None,
            code: None,
        };
        kat_xml(&mut w, "cac:ClassifiedTaxCategory", &x, false);
        w.zu("cac:Item");
        w.auf("cac:Price");
        w.attr("cbc:PriceAmount", "currencyID", "EUR", &preis(z.preis_netto));
        w.zu("cac:Price");
        w.zu(zeile);
    }
    w.0 += &format!("</ubl:{root}>\n");
    Ok(w.0)
}

fn datum102(w: &mut W, tag: &str, d: NaiveDate) {
    w.auf(tag);
    w.attr("udt:DateTimeString", "format", "102", &d.format("%Y%m%d").to_string());
    w.zu(tag);
}

/// CII (D16B, as XRechnung or the ZUGFeRD profile EN 16931); the element order of the schema.
pub fn cii(b: &Beleg, f: &Format, syntax: Syntax) -> Result<String, Error> {
    let x = syntax == Syntax::XrechnungCii;
    let g = gruppen(b, x)?;
    let b = &fuer_datei(b, &g);
    let s = summen(&g);
    let a = &b.absender;
    let k = &b.kaeufer;
    let mut w = W("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rsm:CrossIndustryInvoice xmlns:rsm=\"urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100\" xmlns:ram=\"urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100\" xmlns:qdt=\"urn:un:unece:uncefact:data:standard:QualifiedDataType:100\" xmlns:udt=\"urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100\">".into());
    w.auf("rsm:ExchangedDocumentContext");
    if let Some(p) = f.prozess.as_deref().filter(|_| x) {
        w.auf("ram:BusinessProcessSpecifiedDocumentContextParameter");
        w.el("ram:ID", p);
        w.zu("ram:BusinessProcessSpecifiedDocumentContextParameter");
    }
    w.auf("ram:GuidelineSpecifiedDocumentContextParameter");
    w.el("ram:ID", &f.kennung);
    w.zu("ram:GuidelineSpecifiedDocumentContextParameter");
    w.zu("rsm:ExchangedDocumentContext");
    w.auf("rsm:ExchangedDocument");
    w.el("ram:ID", &b.nummer);
    w.el("ram:TypeCode", &b.typ);
    datum102(&mut w, "ram:IssueDateTime", b.rechnungsdatum);
    for n in notizen(b) {
        w.auf("ram:IncludedNote");
        w.el("ram:Content", &n);
        w.zu("ram:IncludedNote");
    }
    w.zu("rsm:ExchangedDocument");
    w.auf("rsm:SupplyChainTradeTransaction");
    for (i, z) in b.zeilen.iter().enumerate() {
        let (code, bez) = einheit(z);
        let kat = kategorie_der_zeile(b, z).expect("checked").0;
        w.auf("ram:IncludedSupplyChainTradeLineItem");
        w.auf("ram:AssociatedDocumentLineDocument");
        w.el("ram:LineID", &(i + 1).to_string());
        w.zu("ram:AssociatedDocumentLineDocument");
        w.auf("ram:SpecifiedTradeProduct");
        w.el("ram:Name", &bez);
        w.zu("ram:SpecifiedTradeProduct");
        w.auf("ram:SpecifiedLineTradeAgreement");
        w.auf("ram:NetPriceProductTradePrice");
        w.el("ram:ChargeAmount", &preis(z.preis_netto));
        w.zu("ram:NetPriceProductTradePrice");
        w.zu("ram:SpecifiedLineTradeAgreement");
        w.auf("ram:SpecifiedLineTradeDelivery");
        w.attr("ram:BilledQuantity", "unitCode", code, &zahl(z.menge));
        w.zu("ram:SpecifiedLineTradeDelivery");
        w.auf("ram:SpecifiedLineTradeSettlement");
        w.auf("ram:ApplicableTradeTax");
        w.el("ram:TypeCode", "VAT");
        w.el("ram:CategoryCode", kat);
        if mit_satz(kat) {
            w.el(
                "ram:RateApplicablePercent",
                &zahl(if kat == "S" { z.steuersatz } else { Betrag::ZERO }),
            );
        }
        w.zu("ram:ApplicableTradeTax");
        w.auf("ram:SpecifiedTradeSettlementLineMonetarySummation");
        w.el("ram:LineTotalAmount", &betrag(z.menge * z.preis_netto));
        w.zu("ram:SpecifiedTradeSettlementLineMonetarySummation");
        w.zu("ram:SpecifiedLineTradeSettlement");
        w.zu("ram:IncludedSupplyChainTradeLineItem");
    }
    let ku = g.iter().any(|x| x.kat == "E");
    let reg = |w: &mut W, schema: &str, id: &str| {
        w.auf("ram:SpecifiedTaxRegistration");
        w.attr("ram:ID", "schemeID", schema, id);
        w.zu("ram:SpecifiedTaxRegistration");
    };
    let adresse = |w: &mut W, strasse: &Option<String>, plz: &Option<String>, ort: &Option<String>, land: &str| {
        w.auf("ram:PostalTradeAddress");
        w.el("ram:PostcodeCode", plz.as_deref().unwrap_or_default());
        w.el("ram:LineOne", strasse.as_deref().unwrap_or_default());
        w.el("ram:CityName", ort.as_deref().unwrap_or_default());
        w.el("ram:CountryID", land);
        w.zu("ram:PostalTradeAddress");
    };
    w.auf("ram:ApplicableHeaderTradeAgreement");
    if let Some(r) = k.referenz.as_deref().filter(|s| !s.is_empty()) {
        w.el("ram:BuyerReference", r);
    }
    w.auf("ram:SellerTradeParty");
    if leer(&a.ust_idnr) {
        w.el("ram:ID", a.steuernummer.as_deref().unwrap_or_default());
    }
    w.el("ram:Name", a.name.as_deref().unwrap_or_default());
    if ku {
        w.el(
            "ram:Description",
            "Kein Ausweis von Umsatzsteuer, da Kleinunternehmer gemäß § 19 UStG",
        );
    }
    if let Some(h) = a.handelsregister.as_deref().filter(|s| !s.trim().is_empty()) {
        w.auf("ram:SpecifiedLegalOrganization");
        w.el("ram:ID", h);
        w.zu("ram:SpecifiedLegalOrganization");
    }
    if x {
        w.auf("ram:DefinedTradeContact");
        w.el("ram:PersonName", a.name.as_deref().unwrap_or_default());
        w.auf("ram:TelephoneUniversalCommunication");
        w.el("ram:CompleteNumber", a.telefon.as_deref().unwrap_or_default());
        w.zu("ram:TelephoneUniversalCommunication");
        w.auf("ram:EmailURIUniversalCommunication");
        w.el("ram:URIID", a.email.as_deref().unwrap_or_default());
        w.zu("ram:EmailURIUniversalCommunication");
        w.zu("ram:DefinedTradeContact");
    }
    adresse(&mut w, &a.strasse, &a.plz, &a.ort, a.land.as_deref().unwrap_or("DE"));
    if let Some(e) = a.email.as_deref().filter(|s| !s.is_empty()) {
        w.auf("ram:URIUniversalCommunication");
        w.attr("ram:URIID", "schemeID", "EM", e);
        w.zu("ram:URIUniversalCommunication");
    }
    if let Some(n) = a.steuernummer.as_deref().filter(|s| !s.is_empty()) {
        reg(&mut w, "FC", n);
    }
    if let Some(u) = a.ust_idnr.as_deref().filter(|s| !s.is_empty()) {
        reg(&mut w, "VA", u);
    }
    w.zu("ram:SellerTradeParty");
    w.auf("ram:BuyerTradeParty");
    w.el("ram:Name", &k.name);
    adresse(&mut w, &k.strasse, &k.plz, &k.ort, &k.land);
    if let Some(e) = k.email.as_deref().filter(|s| !s.is_empty()) {
        w.auf("ram:URIUniversalCommunication");
        w.attr("ram:URIID", "schemeID", "EM", e);
        w.zu("ram:URIUniversalCommunication");
    }
    if let Some(u) = k
        .ust_idnr
        .as_deref()
        .filter(|_| g.iter().any(|x| matches!(x.kat, "AE" | "K")))
    {
        reg(&mut w, "VA", u);
    }
    w.zu("ram:BuyerTradeParty");
    w.zu("ram:ApplicableHeaderTradeAgreement");
    w.auf("ram:ApplicableHeaderTradeDelivery");
    if g.iter().any(|x| x.kat == "K") {
        w.auf("ram:ShipToTradeParty");
        w.auf("ram:PostalTradeAddress");
        w.el("ram:PostcodeCode", k.plz.as_deref().unwrap_or_default());
        w.el("ram:CityName", k.ort.as_deref().unwrap_or_default());
        w.el("ram:CountryID", &k.land);
        w.zu("ram:PostalTradeAddress");
        w.zu("ram:ShipToTradeParty");
    }
    if let Some(d) = b.leistungsdatum {
        w.auf("ram:ActualDeliverySupplyChainEvent");
        datum102(&mut w, "ram:OccurrenceDateTime", d);
        w.zu("ram:ActualDeliverySupplyChainEvent");
    }
    w.zu("ram:ApplicableHeaderTradeDelivery");
    w.auf("ram:ApplicableHeaderTradeSettlement");
    w.el("ram:PaymentReference", &b.nummer);
    w.el("ram:InvoiceCurrencyCode", "EUR");
    if let Some(i) = a.iban.as_deref().filter(|s| !s.is_empty()) {
        w.auf("ram:SpecifiedTradeSettlementPaymentMeans");
        w.el("ram:TypeCode", "58");
        w.auf("ram:PayeePartyCreditorFinancialAccount");
        w.el("ram:IBANID", i);
        w.zu("ram:PayeePartyCreditorFinancialAccount");
        w.zu("ram:SpecifiedTradeSettlementPaymentMeans");
    }
    for x in &g {
        w.auf("ram:ApplicableTradeTax");
        w.el("ram:CalculatedAmount", &betrag(x.steuer));
        w.el("ram:TypeCode", "VAT");
        if let Some(t) = x.grund {
            w.el("ram:ExemptionReason", t);
        }
        w.el("ram:BasisAmount", &betrag(x.basis));
        w.el("ram:CategoryCode", x.kat);
        if let Some(c) = x.code {
            w.el("ram:ExemptionReasonCode", c);
        }
        if let Some(d) = b.tax_point_date {
            w.auf("ram:TaxPointDate");
            w.attr("udt:DateString", "format", "102", &d.format("%Y%m%d").to_string());
            w.zu("ram:TaxPointDate");
        }
        w.el("ram:RateApplicablePercent", &zahl(x.satz));
        w.zu("ram:ApplicableTradeTax");
    }
    if let Some((von, bis)) = b.leistungszeitraum {
        w.auf("ram:BillingSpecifiedPeriod");
        datum102(&mut w, "ram:StartDateTime", von);
        datum102(&mut w, "ram:EndDateTime", bis);
        w.zu("ram:BillingSpecifiedPeriod");
    }
    w.auf("ram:SpecifiedTradePaymentTerms");
    w.el("ram:Description", &zahlungsbedingung(b));
    if b.typ != "381" {
        datum102(&mut w, "ram:DueDateDateTime", b.faellig_am);
    }
    w.zu("ram:SpecifiedTradePaymentTerms");
    w.auf("ram:SpecifiedTradeSettlementHeaderMonetarySummation");
    w.el("ram:LineTotalAmount", &betrag(s.netto));
    w.el("ram:TaxBasisTotalAmount", &betrag(s.netto));
    w.attr("ram:TaxTotalAmount", "currencyID", "EUR", &betrag(s.steuer));
    w.el("ram:GrandTotalAmount", &betrag(s.brutto));
    if !b.deductions.is_empty() {
        w.el("ram:TotalPrepaidAmount", &betrag(b.vorausbezahlt()));
    }
    w.el("ram:DuePayableAmount", &betrag(s.brutto - b.vorausbezahlt()));
    w.zu("ram:SpecifiedTradeSettlementHeaderMonetarySummation");
    // The CII schema (D16B) takes one InvoiceReferencedDocument in the header (KoSIT:
    // cvc-complex-type.2.4.a on a second): the first Anzahlungsrechnung; every one is named in BT-22.
    if let Some((nr, d)) = b.bezug.iter().chain(&b.preceding).next() {
        w.auf("ram:InvoiceReferencedDocument");
        w.el("ram:IssuerAssignedID", nr);
        w.auf("ram:FormattedIssueDateTime");
        w.attr("qdt:DateTimeString", "format", "102", &d.format("%Y%m%d").to_string());
        w.zu("ram:FormattedIssueDateTime");
        w.zu("ram:InvoiceReferencedDocument");
    }
    w.zu("ram:ApplicableHeaderTradeSettlement");
    w.zu("rsm:SupplyChainTradeTransaction");
    w.0 += "</rsm:CrossIndustryInvoice>\n";
    Ok(w.0)
}

/// The checks of a format without writing (what an Entwurf still lacks).
pub fn pruefen(b: &Beleg, syntax: Syntax) -> Result<(), Error> {
    gruppen(b, syntax != Syntax::Zugferd).map(|_| ())
}

/// The one function per format: the file of a Beleg.
pub fn schreiben(b: &Beleg, formate: &[Format], syntax: Syntax) -> Result<String, Error> {
    let name = if syntax == Syntax::Zugferd {
        "zugferd_en16931"
    } else {
        "xrechnung"
    };
    let f = formate
        .iter()
        .find(|f| f.schluessel == name)
        .ok_or_else(|| crate::internal(format!("rule data e_rechnung has no {name}")))?;
    match syntax {
        Syntax::XrechnungUbl => ubl(b, f),
        _ => cii(b, f, syntax),
    }
}
