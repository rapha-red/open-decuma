//! Books 4 (#124, ADR 0031): reading a structured incoming E-Rechnung into Belegdaten without any
//! model: XRechnung in UBL (Invoice, CreditNote) or CII, and the CII embedded as `factur-x.xml`
//! in a ZUGFeRD PDF. The element paths are those of kb accounting/e-rechnung-erzeugen-xrechnung-und-zugferd.md
//! (section 2, "Herkunft der Pfade"), the same the writers of `erechnung` use. A file whose
//! specification identifier (BT-24) is not one of the identifiers of a format the BMF names as an
//! E-Rechnung (kb section 1, Rn. 25 and 30: XRechnung, ZUGFeRD from 2.0.1 except MINIMUM and
//! BASIC-WL) is no E-Rechnung for the product: read as an ordinary document with a note.

use std::io::Read;

use chrono::NaiveDate;
use decuma_core::Betrag;
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::eingang::{Belegart, Feld, Felder, ZeileFelder, Zustand};

/// BT-24 identifiers of formats that meet the standard, from the kb tables (sections 1.1 and 1.3).
/// The identifiers of MINIMUM and BASIC WL are not in the kb; any identifier not listed here is
/// not read as an E-Rechnung.
pub const KENNUNGEN: [&str; 4] = [
    "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0",
    "urn:cen.eu:en16931:2017",
    "urn:cen.eu:en16931:2017#compliant#urn:factur-x.eu:1p0:basic",
    "urn:cen.eu:en16931:2017#conformant#urn:factur-x.eu:1p0:extended",
];

/// What the file is.
#[derive(Debug, Clone, PartialEq)]
pub enum Gelesen {
    /// An E-Rechnung: its Belegdaten, every field `gelesen`.
    ERechnung {
        syntax: &'static str,
        kennung: String,
        felder: Box<Felder>,
    },
    /// A structured file of a profile that does not meet the standard: an ordinary document.
    KeinStandard { kennung: String },
    /// An invoice file that fails the syntax or schema check: no E-Rechnung but a "sonstige
    /// Rechnung" (kb accounting/e-rechnung-erzeugen-xrechnung-und-zugferd.md, section 6
    /// "Validierung"; BMF vom 15.10.2025, Rn. 6a, 6b, 35a; catalog re-eingang-015 Datei 1).
    Fehlerhaft { findings: Vec<String> },
    /// No structured invoice data.
    Keine,
}

/// The E-Rechnung status of a Beleg (`beleg.get` `e_invoice`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct EInvoice {
    pub is_e_invoice: bool,
    pub classification: EInvoiceClass,
    /// The specification identifier (BT-24) of a structured file, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Kept with the Beleg when its invoice file failed the syntax or schema check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_report: Option<ValidationReport>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EInvoiceClass {
    /// Read from structured data of a standard profile (§ 14 Abs. 1 Satz 6 UStG).
    ERechnung,
    /// Any other invoice: paper, PDF, picture, another profile, a malformed file.
    SonstigeRechnung,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ValidationReport {
    /// SHA-256 of the checked file, hex.
    pub file_hash: String,
    pub findings: Vec<String>,
}

impl EInvoice {
    /// The status of a file read as `g` (hash hex); None when it carries no invoice data.
    pub fn of(g: &Gelesen, file_hash: &str) -> Option<EInvoice> {
        let sonstige = |profile, validation_report| EInvoice {
            is_e_invoice: false,
            classification: EInvoiceClass::SonstigeRechnung,
            profile,
            validation_report,
        };
        match g {
            Gelesen::ERechnung { kennung, .. } => Some(EInvoice {
                is_e_invoice: true,
                classification: EInvoiceClass::ERechnung,
                profile: Some(kennung.clone()),
                validation_report: None,
            }),
            Gelesen::KeinStandard { kennung } => Some(sonstige(Some(kennung.clone()), None)),
            Gelesen::Fehlerhaft { findings } => Some(sonstige(
                None,
                Some(ValidationReport {
                    file_hash: file_hash.into(),
                    findings: findings.clone(),
                }),
            )),
            Gelesen::Keine => None,
        }
    }

    /// A Beleg without structured invoice data.
    pub fn none() -> EInvoice {
        EInvoice {
            is_e_invoice: false,
            classification: EInvoiceClass::SonstigeRechnung,
            profile: None,
            validation_report: None,
        }
    }
}

/// (path of local names joined by '/', text) for every element with text; an amount with a currency
/// also as `path@<currency>` (a second tax total, BT-111, differs from the first only by it); a unit code
/// (BT-130) as `path@unit`; the syntax error else.
fn knoten(xml: &str) -> Result<Vec<(String, String)>, String> {
    if xml.contains("<!DOCTYPE") || xml.contains("<!ENTITY") {
        return Err("a document type declaration is not allowed".into());
    }
    let mut r = Reader::from_str(xml);
    let mut stapel: Vec<String> = vec![];
    let mut currency: Option<String> = None;
    let mut out = vec![];
    let fehler = |e: &dyn std::fmt::Display, r: &Reader<&[u8]>| {
        format!("not well-formed XML at byte {}: {e}", r.buffer_position())
    };
    loop {
        match r.read_event().map_err(|e| fehler(&e, &r))? {
            Event::Start(e) => {
                currency = e
                    .try_get_attribute("currencyID")
                    .map_err(|e| fehler(&e, &r))?
                    .map(|a| String::from_utf8_lossy(&a.value).into_owned());
                stapel.push(String::from_utf8_lossy(e.local_name().as_ref()).into_owned());
                if let Some(u) = e.try_get_attribute("unitCode").map_err(|e| fehler(&e, &r))? {
                    out.push((
                        format!("{}@unit", stapel.join("/")),
                        String::from_utf8_lossy(&u.value).into_owned(),
                    ));
                }
            }
            Event::End(_) => {
                if stapel.pop().is_none() {
                    return Err(fehler(&"closing tag without opening tag", &r));
                }
            }
            Event::Text(t) => {
                let s = t.decode().map_err(|e| fehler(&e, &r))?.trim().to_string();
                if !s.is_empty() {
                    let s = quick_xml::escape::unescape(&s)
                        .map_err(|e| fehler(&e, &r))?
                        .into_owned();
                    let pfad = stapel.join("/");
                    if let Some(c) = currency.take() {
                        out.push((format!("{pfad}@{c}"), s.clone()));
                    }
                    out.push((pfad, s));
                }
            }
            Event::Eof if !stapel.is_empty() => return Err(fehler(&"unclosed element", &r)),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}

/// Whether a text that is no well-formed XML still means to be an invoice file.
fn sieht_wie_rechnung_aus(text: &str) -> bool {
    [
        "<Invoice",
        "<CreditNote",
        "CrossIndustryInvoice",
        ":Invoice",
        ":CreditNote",
    ]
    .iter()
    .any(|m| text.contains(m))
}

fn feld<T>(wert: T) -> Option<Feld<T>> {
    Some(Feld {
        wert,
        zustand: Zustand::Gelesen,
    })
}

struct K(Vec<(String, String)>);

impl K {
    fn erst(&self, pfad: &str) -> Option<String> {
        self.0.iter().find(|(p, _)| p.ends_with(pfad)).map(|x| x.1.clone())
    }
    fn alle(&self, pfad: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|(p, _)| p.ends_with(pfad))
            .map(|x| x.1.clone())
            .collect()
    }
    fn units(&self, pfade: &[&str]) -> Vec<String> {
        let all: std::collections::BTreeSet<String> = pfade.iter().flat_map(|p| self.alle(p)).collect();
        all.into_iter().collect()
    }
    fn betrag(&self, pfad: &str) -> Option<Betrag> {
        self.erst(pfad).and_then(|x| x.parse().ok())
    }
}

fn adresse(teile: [Option<String>; 4]) -> Option<String> {
    let [strasse, plz, ort, land] = teile;
    let ort = [plz, ort].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let s: Vec<String> = [strasse, Some(ort), land]
        .into_iter()
        .flatten()
        .filter(|x| !x.is_empty())
        .collect();
    (!s.is_empty()).then(|| s.join(", "))
}

fn tag(s: Option<String>) -> Option<NaiveDate> {
    let s = s?;
    NaiveDate::parse_from_str(&s, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(&s, "%Y%m%d"))
        .ok()
}

/// BT-111, the total tax in the accounting currency, read when that currency (BT-6) is the euro and
/// the invoice is in another one (BT-5): XRechnung 3.0.2, 11.12 and BR-53.
fn tax_total_euro(k: &K, invoice: &str, accounting: &str, total: &str) -> Option<Feld<Betrag>> {
    let foreign = k.erst(invoice).is_some_and(|w| w != "EUR");
    (foreign && k.erst(accounting).as_deref() == Some("EUR"))
        .then(|| k.betrag(&format!("{total}@EUR")))
        .flatten()
        .and_then(feld)
}

/// VAT breakdown (BG-23) to lines: one per category and rate.
fn zeilen(netto: Vec<String>, steuer: Vec<String>, satz: Vec<String>) -> Vec<ZeileFelder> {
    netto
        .iter()
        .zip(steuer.iter().chain(std::iter::repeat(&String::new())))
        .zip(satz.iter().chain(std::iter::repeat(&String::new())))
        .map(|((n, s), p)| ZeileFelder {
            netto: n.parse().ok().and_then(feld),
            steuer: s.parse().ok().and_then(feld),
            steuersatz: p.parse().ok().and_then(feld),
            ..Default::default()
        })
        .collect()
}

/// The time of the supply of the structured part (§ 14 Abs. 4 Satz 1 Nr. 6 UStG, Abschnitt 14.5 Abs. 16
/// Satz 4, Nr. 4 UStAE; kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag der Leistung",
/// Nummer 1c; catalog re-lesen-021): BT-72, or the period of the lines (BT-134, BT-135), else of the
/// invoice (BT-73, BT-74) with its last day. A day and a period of different months, half a period
/// and lines whose periods end on different days leave the day open: it is asked.
fn supply_time(
    delivered: Option<NaiveDate>,
    lines: usize,
    line_periods: (Vec<String>, Vec<String>),
    header: (Option<String>, Option<String>),
) -> SupplyTime {
    let month = |d: NaiveDate| d.format("%Y-%m").to_string();
    let days = |v: Vec<String>| v.into_iter().filter_map(|x| tag(Some(x))).collect::<Vec<_>>();
    let (starts, ends) = (days(line_periods.0), days(line_periods.1));
    let header = (tag(header.0), tag(header.1));
    let (from, to) = if starts.is_empty() && ends.is_empty() {
        header
    } else if starts.len() == lines && ends.len() == lines && ends.iter().all(|e| e == &ends[0]) {
        (starts.iter().min().copied(), Some(ends[0]))
    } else {
        // Several periods, or not on every line.
        return (None, None, None);
    };
    match (delivered, from, to) {
        (Some(d), _, Some(t)) if month(d) != month(t) => (None, None, None),
        (Some(d), _, _) => (feld(d), None, None),
        (None, Some(f), Some(t)) if f <= t => (feld(t), feld(f), feld(t)),
        // Half a period: no day; the end is the proposal of the question.
        (None, None, Some(t)) => (None, None, feld(t)),
        (None, Some(f), None) => (None, feld(f), None),
        _ => (None, None, None),
    }
}

/// The positions as lines of their own where each has its period and the periods end on different days
/// (kb Nummer 1a: each position with its own price is a part supply with its own last day): net, rate,
/// beginning and end per position. None unless their nets add up to the tax breakdown per rate; the
/// tax of a rate stays the one of the breakdown, its last line takes the rest of the rounding.
fn lines_per_position(
    breakdown: &[ZeileFelder],
    net: &[String],
    rate: &[String],
    from: &[String],
    to: &[String],
) -> Option<Vec<ZeileFelder>> {
    let n = net.len();
    if n < 2 || [rate.len(), from.len(), to.len()] != [n; 3] {
        return None;
    }
    let mut lines: Vec<(Betrag, NaiveDate, NaiveDate, Betrag)> = vec![];
    for i in 0..n {
        let (a, b) = (tag(Some(from[i].clone()))?, tag(Some(to[i].clone()))?);
        let (x, r): (Betrag, Betrag) = (net[i].parse().ok()?, rate[i].parse().ok()?);
        if a > b {
            return None;
        }
        match lines.iter_mut().find(|l| (l.0, l.1, l.2) == (r, a, b)) {
            Some(l) => l.3 += x,
            None => lines.push((r, a, b, x)),
        }
    }
    if lines.iter().all(|l| l.2 == lines[0].2) {
        return None;
    }
    let mut out = vec![];
    for z in breakdown {
        let (x, t, r) = (
            z.netto.as_ref()?.wert,
            z.steuer.as_ref()?.wert,
            z.steuersatz.as_ref()?.wert,
        );
        let own: Vec<_> = lines.iter().filter(|l| l.0 == r).collect();
        if own.iter().map(|l| l.3).sum::<Betrag>() != x {
            return None;
        }
        let mut rest = t;
        for (i, l) in own.iter().enumerate() {
            let tax = if i + 1 == own.len() {
                rest
            } else {
                crate::regeln::steuer_aus_netto(l.3, r)
            };
            rest -= tax;
            out.push(ZeileFelder {
                netto: feld(l.3),
                steuer: feld(tax),
                steuersatz: feld(r),
                supply_from: feld(l.1),
                supply_to: feld(l.2),
                leistungsdatum: feld(l.2),
                ..Default::default()
            });
        }
    }
    (out.len() == lines.len()).then_some(out)
}

/// [`lines_per_position`] on the fields read, when the invoice names no day of its own.
fn per_position(mut f: Felder, net: Vec<String>, rate: Vec<String>, from: Vec<String>, to: Vec<String>) -> Felder {
    if f.leistungsdatum.is_none()
        && let Some(z) = lines_per_position(&f.zeilen, &net, &rate, &from, &to)
    {
        f.leistungsdatum = z.iter().filter_map(|z| z.leistungsdatum.clone()).max_by_key(|d| d.wert);
        f.zeilen = z;
    }
    f
}

/// The day, and the period it is the last day of.
type SupplyTime = (
    Option<Feld<NaiveDate>>,
    Option<Feld<NaiveDate>>,
    Option<Feld<NaiveDate>>,
);

fn ubl(k: &K) -> Felder {
    let line = |t: &str| {
        let mut v = k.alle(&format!("InvoiceLine/InvoicePeriod/{t}"));
        v.extend(k.alle(&format!("CreditNoteLine/InvoicePeriod/{t}")));
        v
    };
    let head = |t: &str| {
        k.erst(&format!("Invoice/InvoicePeriod/{t}"))
            .or(k.erst(&format!("CreditNote/InvoicePeriod/{t}")))
    };
    let (leistungsdatum, supply_from, supply_to) = supply_time(
        tag(k.erst("Delivery/ActualDeliveryDate")),
        k.alle("InvoiceLine/ID").len() + k.alle("CreditNoteLine/ID").len(),
        (line("StartDate"), line("EndDate")),
        (head("StartDate"), head("EndDate")),
    );
    let sp = "AccountingSupplierParty/Party/";
    let bp = "AccountingCustomerParty/Party/";
    let a = |p: &str, t: &str| k.erst(&format!("{p}PostalAddress/{t}"));
    let f = Felder {
        belegart: feld(Belegart::Rechnung),
        rechnungsnummer: k.erst("Invoice/ID").or(k.erst("CreditNote/ID")).and_then(feld),
        invoice_type_code: k
            .erst("Invoice/InvoiceTypeCode")
            .or(k.erst("CreditNote/CreditNoteTypeCode"))
            .filter(|c| c != "380")
            .and_then(feld),
        corrects_invoice_number: k.erst("BillingReference/InvoiceDocumentReference/ID").and_then(feld),
        belegdatum: tag(k.erst("Invoice/IssueDate").or(k.erst("CreditNote/IssueDate"))).and_then(feld),
        leistungsdatum,
        supply_from,
        supply_to,
        aussteller: k
            .erst(&format!("{sp}PartyLegalEntity/RegistrationName"))
            .or(k.erst(&format!("{sp}PartyName/Name")))
            .and_then(feld),
        aussteller_anschrift: adresse([
            a(sp, "StreetName"),
            a(sp, "PostalZone"),
            a(sp, "CityName"),
            a(sp, "Country/IdentificationCode"),
        ])
        .and_then(feld),
        aussteller_steuernummer: k.erst(&format!("{sp}PartyTaxScheme/CompanyID")).and_then(feld),
        recipient_ust_idnr: k
            .erst(&format!("{bp}PartyTaxScheme/CompanyID"))
            .and_then(|n| feld(crate::partner::normalisieren(&n))),
        empfaenger: k
            .erst(&format!("{bp}PartyLegalEntity/RegistrationName"))
            .or(k.erst(&format!("{bp}PartyName/Name")))
            .and_then(feld),
        empfaenger_anschrift: adresse([
            a(bp, "StreetName"),
            a(bp, "PostalZone"),
            a(bp, "CityName"),
            a(bp, "Country/IdentificationCode"),
        ])
        .and_then(feld),
        leistung: Some(k.alle("InvoiceLine/Item/Name").join("; "))
            .filter(|s| !s.is_empty())
            .or(Some(k.alle("CreditNoteLine/Item/Name").join("; ")).filter(|s| !s.is_empty()))
            .and_then(feld),
        waehrung: k.erst("DocumentCurrencyCode").filter(|w| w != "EUR").and_then(feld),
        tax_total_euro: tax_total_euro(k, "DocumentCurrencyCode", "TaxCurrencyCode", "TaxTotal/TaxAmount"),
        brutto: k.betrag("LegalMonetaryTotal/TaxInclusiveAmount").and_then(feld),
        units: Some(k.units(&[
            "InvoiceLine/InvoicedQuantity@unit",
            "CreditNoteLine/CreditedQuantity@unit",
        ])),
        zeilen: zeilen(
            k.alle("TaxTotal/TaxSubtotal/TaxableAmount"),
            k.alle("TaxTotal/TaxSubtotal/TaxAmount"),
            k.alle("TaxSubtotal/TaxCategory/Percent"),
        ),
        ..Default::default()
    };
    let net = k.alle("InvoiceLine/LineExtensionAmount");
    let rate = k.alle("InvoiceLine/Item/ClassifiedTaxCategory/Percent");
    per_position(f, net, rate, line("StartDate"), line("EndDate"))
}

fn cii(k: &K) -> Felder {
    let line = |t: &str| {
        k.alle(&format!(
            "SpecifiedLineTradeSettlement/BillingSpecifiedPeriod/{t}/DateTimeString"
        ))
    };
    let head = |t: &str| {
        k.erst(&format!(
            "ApplicableHeaderTradeSettlement/BillingSpecifiedPeriod/{t}/DateTimeString"
        ))
    };
    let (leistungsdatum, supply_from, supply_to) = supply_time(
        tag(k.erst("ActualDeliverySupplyChainEvent/OccurrenceDateTime/DateTimeString")),
        k.alle("IncludedSupplyChainTradeLineItem/AssociatedDocumentLineDocument/LineID")
            .len(),
        (line("StartDateTime"), line("EndDateTime")),
        (head("StartDateTime"), head("EndDateTime")),
    );
    let ag = "ApplicableHeaderTradeAgreement/";
    let a = |p: &str, t: &str| k.erst(&format!("{ag}{p}/PostalTradeAddress/{t}"));
    let st = "ApplicableHeaderTradeSettlement/ApplicableTradeTax/";
    let f = Felder {
        belegart: feld(Belegart::Rechnung),
        rechnungsnummer: k.erst("ExchangedDocument/ID").and_then(feld),
        invoice_type_code: k
            .erst("ExchangedDocument/TypeCode")
            .filter(|c| c != "380")
            .and_then(feld),
        corrects_invoice_number: k
            .erst("ApplicableHeaderTradeSettlement/InvoiceReferencedDocument/IssuerAssignedID")
            .and_then(feld),
        belegdatum: tag(k.erst("ExchangedDocument/IssueDateTime/DateTimeString")).and_then(feld),
        leistungsdatum,
        supply_from,
        supply_to,
        aussteller: k.erst(&format!("{ag}SellerTradeParty/Name")).and_then(feld),
        aussteller_anschrift: adresse([
            a("SellerTradeParty", "LineOne"),
            a("SellerTradeParty", "PostcodeCode"),
            a("SellerTradeParty", "CityName"),
            a("SellerTradeParty", "CountryID"),
        ])
        .and_then(feld),
        aussteller_steuernummer: k
            .erst(&format!("{ag}SellerTradeParty/SpecifiedTaxRegistration/ID"))
            .and_then(feld),
        recipient_ust_idnr: k
            .erst(&format!("{ag}BuyerTradeParty/SpecifiedTaxRegistration/ID"))
            .and_then(|n| feld(crate::partner::normalisieren(&n))),
        empfaenger: k.erst(&format!("{ag}BuyerTradeParty/Name")).and_then(feld),
        empfaenger_anschrift: adresse([
            a("BuyerTradeParty", "LineOne"),
            a("BuyerTradeParty", "PostcodeCode"),
            a("BuyerTradeParty", "CityName"),
            a("BuyerTradeParty", "CountryID"),
        ])
        .and_then(feld),
        leistung: Some(
            k.alle("IncludedSupplyChainTradeLineItem/SpecifiedTradeProduct/Name")
                .join("; "),
        )
        .filter(|s| !s.is_empty())
        .and_then(feld),
        waehrung: k
            .erst("ApplicableHeaderTradeSettlement/InvoiceCurrencyCode")
            .filter(|w| w != "EUR")
            .and_then(feld),
        tax_total_euro: tax_total_euro(
            k,
            "ApplicableHeaderTradeSettlement/InvoiceCurrencyCode",
            "ApplicableHeaderTradeSettlement/TaxCurrencyCode",
            "SpecifiedTradeSettlementHeaderMonetarySummation/TaxTotalAmount",
        ),
        brutto: k
            .betrag("SpecifiedTradeSettlementHeaderMonetarySummation/GrandTotalAmount")
            .and_then(feld),
        units: Some(k.units(&["SpecifiedLineTradeDelivery/BilledQuantity@unit"])),
        zeilen: zeilen(
            k.alle(&format!("{st}BasisAmount")),
            k.alle(&format!("{st}CalculatedAmount")),
            k.alle(&format!("{st}RateApplicablePercent")),
        ),
        ..Default::default()
    };
    let net = k.alle("SpecifiedTradeSettlementLineMonetarySummation/LineTotalAmount");
    let rate = k.alle("SpecifiedLineTradeSettlement/ApplicableTradeTax/RateApplicablePercent");
    per_position(f, net, rate, line("StartDateTime"), line("EndDateTime"))
}

/// Reads an XML file (UBL or CII). A file that is no well-formed XML, or an invoice that lacks
/// the number or the issue date the schema requires, is `Fehlerhaft`.
pub fn xml(text: &str) -> Gelesen {
    let n = match knoten(text) {
        Ok(n) => n,
        Err(e) => return Gelesen::Fehlerhaft { findings: vec![e] },
    };
    let k = K(n);
    let wurzel =
        k.0.first()
            .map(|(p, _)| p.split('/').next().unwrap_or_default().to_string())
            .unwrap_or_default();
    let (syntax, kennung) = match wurzel.as_str() {
        "Invoice" | "CreditNote" => ("ubl", k.erst(&format!("{wurzel}/CustomizationID"))),
        "CrossIndustryInvoice" => ("cii", k.erst("GuidelineSpecifiedDocumentContextParameter/ID")),
        _ => return Gelesen::Keine,
    };
    let kennung = kennung.unwrap_or_default();
    if !KENNUNGEN.contains(&kennung.as_str()) {
        return Gelesen::KeinStandard { kennung };
    }
    let mut felder = if syntax == "ubl" { ubl(&k) } else { cii(&k) };
    felder.goods_or_service_open = felder
        .units
        .as_deref()
        .is_none_or(|u| crate::supply_date::supply_kind(None, u) != crate::supply_date::SupplyKind::LastDay);
    let schema: Vec<String> = [
        (felder.rechnungsnummer.is_none(), "the invoice number (BT-1) is missing"),
        (
            felder.belegdatum.is_none(),
            "the issue date (BT-2) is missing or no date",
        ),
    ]
    .into_iter()
    .filter(|x| x.0)
    .map(|x| x.1.to_string())
    .collect();
    if !schema.is_empty() {
        return Gelesen::Fehlerhaft { findings: schema };
    }
    // A credit note, a corrected invoice or a self-billed invoice (BT-3; kb skonto-anzahlung-
    // forderungsausfall.md, "Erhaltene Gutschrift", Nummer 1): the reading classifies it.
    if felder
        .invoice_type_code
        .as_ref()
        .is_some_and(|c| matches!(c.wert.as_str(), "381" | "384" | "389"))
    {
        felder.belegart = feld(Belegart::CreditNote);
    }
    Gelesen::ERechnung {
        syntax,
        kennung,
        felder: Box::new(felder),
    }
}

/// The embedded `factur-x.xml` of a ZUGFeRD PDF: the stream whose dictionary is of
/// `/Type /EmbeddedFile`, inflated when `/FlateDecode`.
// ponytail: scans the raw PDF for the stream object; an embedded file inside an encrypted PDF
// or behind an indirect /Length is not found (read as an ordinary document).
pub fn pdf(bytes: &[u8]) -> Gelesen {
    let mut i = 0;
    while let Some(p) = find(&bytes[i..], b"/EmbeddedFile") {
        let start = i + p;
        let Some(s) = find(&bytes[start..], b"stream") else {
            break;
        };
        let dict = &bytes[start..start + s];
        let mut d = start + s + 6;
        if bytes.get(d) == Some(&b'\r') {
            d += 1;
        }
        if bytes.get(d) == Some(&b'\n') {
            d += 1;
        }
        let Some(e) = find(&bytes[d..], b"endstream") else {
            break;
        };
        let roh = &bytes[d..d + e];
        let inhalt = if find(dict, b"/FlateDecode").is_some() {
            let mut out = String::new();
            if flate2::read::ZlibDecoder::new(roh).read_to_string(&mut out).is_err() {
                i = d + e;
                continue;
            }
            out
        } else {
            String::from_utf8_lossy(roh).into_owned()
        };
        match xml(&inhalt) {
            Gelesen::Keine => {}
            Gelesen::Fehlerhaft { .. } if !sieht_wie_rechnung_aus(&inhalt) => {}
            g => return g,
        }
        i = d + e;
    }
    Gelesen::Keine
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wurzel() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// re-lesen-021: the day from BT-72, BG-14 and BG-26 of the structured part.
    #[test]
    fn the_period_of_the_structured_part_gives_its_last_day() {
        let t = std::fs::read_to_string(wurzel().join("tests/fixtures/e-rechnung/rechnung-ubl.xml")).unwrap();
        let cut = |t: &str, a: &str, e: &str| {
            let (i, j) = (t.find(a).unwrap(), t.find(e).unwrap() + e.len());
            format!("{}{}", &t[..i], &t[j..])
        };
        let without = cut(&t, "<cac:Delivery>", "</cac:Delivery>");
        let period = |a: &str, b: &str| {
            let p = |n: &str, d: &str| match d {
                "" => String::new(),
                d => format!("<cbc:{n}>{d}</cbc:{n}>"),
            };
            format!(
                "<cac:InvoicePeriod>{}{}</cac:InvoicePeriod>",
                p("StartDate", a),
                p("EndDate", b)
            )
        };
        let at = |t: &str, tag: &str, p: &str| t.replace(tag, &format!("{p}{tag}"));
        let day = |t: &str| match xml(t) {
            Gelesen::ERechnung { felder, .. } => felder.leistungsdatum.map(|d| d.wert.to_string()),
            _ => panic!("not read"),
        };
        let head = |t: &str, a: &str, b: &str| day(&at(t, "<cac:AccountingSupplierParty>", &period(a, b)));
        let line = |t: &str, a: &str, b: &str| day(&at(t, "<cac:Item>", &period(a, b)));
        assert_eq!(
            head(&without, "2026-10-15", "2026-11-14").as_deref(),
            Some("2026-11-14")
        );
        assert_eq!(
            head(&t, "2026-11-01", "2026-11-30").as_deref(),
            Some("2026-11-20"),
            "BT-72 of the same month"
        );
        assert_eq!(
            head(&t, "2026-12-01", "2026-12-31"),
            None,
            "a day and a period of other months"
        );
        // Positions with periods of their own become lines of their own (number 10).
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let breakdown = zeilen(s(&["100.00"]), s(&["19.00"]), s(&["19"]));
        let split = |net: &[&str]| {
            lines_per_position(
                &breakdown,
                &s(net),
                &s(&["19", "19.00"]),
                &s(&["2026-03-01", "2026-04-01"]),
                &s(&["2026-03-31", "2026-04-30"]),
            )
            .map(|z| {
                z.iter()
                    .map(|z| {
                        (
                            z.steuer.as_ref().unwrap().wert.to_string(),
                            z.leistungsdatum.as_ref().unwrap().wert.to_string(),
                        )
                    })
                    .collect::<Vec<_>>()
            })
        };
        let x = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            split(&["50.00", "50.00"]),
            Some(vec![x("9.50", "2026-03-31"), x("9.50", "2026-04-30")])
        );
        assert_eq!(split(&["50.00", "40.00"]), None, "not the net of the breakdown: asked");
        // What the positions bill: by time (or the kilowatt hour) a service, by the piece open.
        let open = |t: &str| match xml(t) {
            Gelesen::ERechnung { felder, .. } => felder.goods_or_service_open,
            _ => panic!("not read"),
        };
        let unit = |u: &str| {
            t.replace("\"HUR\"", &format!("\"{u}\""))
                .replace("\"C62\"", &format!("\"{u}\""))
        };
        assert_eq!(["MON", "KWH", "C62"].map(|u| open(&unit(u))), [false, false, true]);
        assert!(open(&t), "by time and by the piece");
        assert_eq!(head(&without, "", "2026-11-30"), None);
        assert_eq!(head(&without, "2026-11-01", ""), None);
        assert_eq!(
            line(&without, "2026-10-01", "2026-10-31").as_deref(),
            Some("2026-10-31")
        );
        assert_eq!(day(&without), None);
        // BT-130 (re-lesen-022): the unit codes of the positions.
        let Gelesen::ERechnung { felder, .. } = xml(&t) else {
            panic!("not read")
        };
        assert_eq!(felder.units, Some(vec!["C62".into(), "HUR".into()]));
    }

    /// The worked example of the kb (section 7.3, accepted by the KoSIT validator) read back.
    #[test]
    fn liest_die_ubl_datei_der_kb() {
        let t = std::fs::read_to_string(wurzel().join("tests/fixtures/e-rechnung/rechnung-ubl.xml")).unwrap();
        let Gelesen::ERechnung { syntax, felder: f, .. } = xml(&t) else {
            panic!("not read")
        };
        assert_eq!(syntax, "ubl");
        assert_eq!(f.rechnungsnummer.unwrap().wert, "RE-2026-0100");
        assert_eq!(f.belegdatum.unwrap().wert.to_string(), "2026-11-24");
        assert_eq!(f.leistungsdatum.unwrap().wert.to_string(), "2026-11-20");
        assert_eq!(f.aussteller.unwrap().wert, "Muster Dienste GmbH");
        assert_eq!(f.empfaenger.unwrap().wert, "Beispiel Handel GmbH");
        assert_eq!(f.brutto.unwrap().wert.to_string(), "1308.99");
        assert_eq!(f.zeilen.len(), 1);
        assert_eq!(f.zeilen[0].netto.as_ref().unwrap().wert.to_string(), "1099.99");
        assert_eq!(f.zeilen[0].steuer.as_ref().unwrap().wert.to_string(), "209.00");
        assert!(f.waehrung.is_none());
    }

    /// BT-5, BT-6 and BT-111 in both syntaxes (re-lesen-018): the tax total in euro is told from the
    /// one in the invoice currency by its currencyID, read only when BT-6 is the euro.
    #[test]
    fn reads_the_tax_total_in_euro_of_an_invoice_in_a_foreign_currency() {
        let ubl = std::fs::read_to_string(wurzel().join("tests/fixtures/e-rechnung/rechnung-ubl.xml"))
            .unwrap()
            .replace("EUR", "CHF")
            .replace(
                "</cbc:DocumentCurrencyCode>",
                "</cbc:DocumentCurrencyCode><cbc:TaxCurrencyCode>EUR</cbc:TaxCurrencyCode>",
            )
            .replace(
                "</cac:TaxTotal>",
                "</cac:TaxTotal><cac:TaxTotal><cbc:TaxAmount currencyID=\"EUR\">225.17</cbc:TaxAmount></cac:TaxTotal>",
            );
        let cii = r#"<CrossIndustryInvoice><ExchangedDocumentContext><GuidelineSpecifiedDocumentContextParameter><ID>urn:cen.eu:en16931:2017</ID></GuidelineSpecifiedDocumentContextParameter></ExchangedDocumentContext>
            <ExchangedDocument><ID>R-1</ID><IssueDateTime><DateTimeString format="102">20261012</DateTimeString></IssueDateTime></ExchangedDocument>
            <SupplyChainTradeTransaction><ApplicableHeaderTradeSettlement><TaxCurrencyCode>EUR</TaxCurrencyCode><InvoiceCurrencyCode>CHF</InvoiceCurrencyCode>
            <ApplicableTradeTax><CalculatedAmount>209.00</CalculatedAmount><BasisAmount>1100.00</BasisAmount><RateApplicablePercent>19</RateApplicablePercent></ApplicableTradeTax>
            <SpecifiedTradeSettlementHeaderMonetarySummation><TaxTotalAmount currencyID="CHF">209.00</TaxTotalAmount><TaxTotalAmount currencyID="EUR">225.17</TaxTotalAmount></SpecifiedTradeSettlementHeaderMonetarySummation>
            </ApplicableHeaderTradeSettlement></SupplyChainTradeTransaction></CrossIndustryInvoice>"#;
        for t in [ubl.as_str(), cii] {
            let Gelesen::ERechnung { felder: f, .. } = xml(t) else {
                panic!("not read")
            };
            assert_eq!(f.waehrung.unwrap().wert, "CHF");
            assert_eq!(f.zeilen.len(), 1);
            assert_eq!(f.zeilen[0].steuer.as_ref().unwrap().wert.to_string(), "209.00");
            assert_eq!(f.tax_total_euro.unwrap().wert.to_string(), "225.17");
            let other = t.replace(">EUR<", ">USD<").replace("\"EUR\"", "\"USD\"");
            let Gelesen::ERechnung { felder: f, .. } = xml(&other) else {
                panic!("not read")
            };
            assert!(f.tax_total_euro.is_none(), "BT-6 is not the euro");
        }
    }

    #[test]
    fn ein_anderes_profil_ist_keine_e_rechnung() {
        let t = std::fs::read_to_string(wurzel().join("tests/fixtures/e-rechnung/rechnung-ubl.xml"))
            .unwrap()
            .replace(
                "urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0",
                "urn:beispiel:ein-anderes-profil",
            );
        assert!(matches!(xml(&t), Gelesen::KeinStandard { .. }));
        assert_eq!(xml("<Lieferschein><Nr>1</Nr></Lieferschein>"), Gelesen::Keine);
    }

    /// catalog re-eingang-015 Datei 1: a file that fails the syntax or schema check is no
    /// E-Rechnung but a sonstige Rechnung, with its validation report.
    #[test]
    fn a_malformed_invoice_file_is_a_sonstige_rechnung() {
        let t = std::fs::read_to_string(wurzel().join("tests/fixtures/e-rechnung/rechnung-ubl.xml")).unwrap();
        let kaputt = &t[..t.len() / 2];
        for g in [
            xml(kaputt),
            xml("<!DOCTYPE x><Invoice/>"),
            xml(&t.replace("<cbc:ID>RE-2026-0100</cbc:ID>", "")),
        ] {
            let e = EInvoice::of(&g, "ab").unwrap();
            assert_eq!(
                (e.is_e_invoice, e.classification),
                (false, EInvoiceClass::SonstigeRechnung),
                "{g:?}"
            );
            assert!(!e.validation_report.unwrap().findings.is_empty());
        }
        let e = EInvoice::of(&xml(&t), "ab").unwrap();
        assert_eq!((e.is_e_invoice, e.validation_report), (true, None));
    }
}
