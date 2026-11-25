//! The writer of the E-Bilanz instance (XBRL 2.1, taxonomy 6.9) behind one function, and the own
//! pre-check of the rules a general XBRL processor does not test (kb
//! jahresabschluss/e-bilanz-xbrl-instanz.md, "Syntax des Rahmens", "GCD-Modul", "Kontennachweis in
//! der Instanz", "Was ein allgemeiner XBRL-Prozessor prüft"). Element names are identifiers of the
//! official taxonomy, version 6.9. The file is checked against the fetched taxonomy with Arelle in
//! the local oracle run; neither that check nor this pre-check is the official one, and the product
//! never says the file passed it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use chrono::NaiveDate;
use decuma_core::Betrag;

use crate::ebilanz::{Lauf, Position};

const GCD: &str = "http://www.xbrl.de/taxonomies/de-gcd-2025-04-01";
const GAAP: &str = "http://www.xbrl.de/taxonomies/de-gaap-ci-2025-04-01";
const ST13: &str = "http://www.rzf-nrw.de/Steuernummer";
pub const SCHEMA_GCD: &str = "http://www.xbrl.de/taxonomies/de-gcd-2025-04-01/de-gcd-2025-04-01-shell.xsd";
pub const SCHEMA_GAAP: &str =
    "http://www.xbrl.de/taxonomies/de-gaap-ci-2025-04-01/de-gaap-ci-2025-04-01-shell-fiscal.xsd";
const D: &str = "D-AKTJAHR";
const I: &str = "I-AKTJAHR";

/// The master data of the GCD module.
pub struct Stammdaten<'a> {
    pub name: &'a str,
    pub strasse: &'a str,
    pub plz: &'a str,
    pub ort: &'a str,
    /// The 13-digit Steuernummer (ELSTER format).
    pub steuernummer: &'a str,
    /// GMBH or UG.
    pub rechtsform: &'a str,
}

pub struct Instanz<'a> {
    pub stammdaten: Stammdaten<'a>,
    pub beginn: NaiveDate,
    pub ende: NaiveDate,
    /// Bilanzstichtag; equals the end of the Wirtschaftsjahr for a Jahresabschluss.
    pub stichtag: NaiveDate,
    /// The day the file is made: the Stichtag must lie before it.
    pub am: NaiveDate,
    pub lauf: &'a Lauf,
    pub positionen: &'a [Position],
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn geld(b: Betrag) -> String {
    format!("{:.2}", b.round_dp(2))
}

/// The refusals that prevent a final data set (Leitfaden B.14.3.1; ja-ebilanz-015).
pub fn hindernisse(i: &Instanz) -> Vec<String> {
    let mut v = vec![];
    let s = i.stammdaten.steuernummer;
    if s.len() != 13 || !s.bytes().all(|b| b.is_ascii_digit()) {
        v.push("Die Steuernummer fehlt oder hat nicht 13 Ziffern.".into());
    }
    if i.stichtag >= i.am {
        v.push("Der Bilanzstichtag liegt nicht vor dem Tag der Übermittlung.".into());
    }
    if i.ende != i.stichtag {
        v.push("Das Ende des Wirtschaftsjahres ist nicht der Bilanzstichtag.".into());
    }
    for (k, x) in [
        ("Name", i.stammdaten.name),
        ("Straße", i.stammdaten.strasse),
        ("Postleitzahl", i.stammdaten.plz),
        ("Ort", i.stammdaten.ort),
    ] {
        if x.trim().is_empty() {
            v.push(format!("{k} des Unternehmens fehlt."));
        }
    }
    v
}

/// The instance. Err: the refusals of [`hindernisse`]; nothing is written then.
pub fn instanz(i: &Instanz) -> Result<String, Vec<String>> {
    let h = hindernisse(i);
    if !h.is_empty() {
        return Err(h);
    }
    let st = &i.stammdaten;
    let mut x = String::new();
    let w = &mut x;
    let _ = writeln!(w, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        w,
        r#"<xbrli:xbrl xmlns:xbrli="http://www.xbrl.org/2003/instance" xmlns:link="http://www.xbrl.org/2003/linkbase" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:iso4217="http://www.xbrl.org/2003/iso4217" xmlns:de-gcd="{GCD}" xmlns:de-gaap-ci="{GAAP}">"#
    );
    for s in [SCHEMA_GCD, SCHEMA_GAAP] {
        let _ = writeln!(w, r#"  <link:schemaRef xlink:type="simple" xlink:href="{s}"/>"#);
    }
    let entity = format!(
        r#"<xbrli:entity><xbrli:identifier scheme="{ST13}">{}</xbrli:identifier></xbrli:entity>"#,
        st.steuernummer
    );
    let _ = writeln!(
        w,
        r#"  <xbrli:context id="{D}">{entity}<xbrli:period><xbrli:startDate>{}</xbrli:startDate><xbrli:endDate>{}</xbrli:endDate></xbrli:period></xbrli:context>"#,
        i.beginn, i.ende
    );
    let pos: BTreeMap<&str, &Position> = i.positionen.iter().map(|p| (p.name.as_str(), p)).collect();
    let bilanz = i
        .lauf
        .werte
        .keys()
        .chain(&i.lauf.nil)
        .any(|n| pos.get(n.as_str()).is_some_and(|p| p.stichtag));
    if bilanz {
        let _ = writeln!(
            w,
            r#"  <xbrli:context id="{I}">{entity}<xbrli:period><xbrli:instant>{}</xbrli:instant></xbrli:period></xbrli:context>"#,
            i.stichtag
        );
    }
    let _ = writeln!(
        w,
        r#"  <xbrli:unit id="EUR"><xbrli:measure>iso4217:EUR</xbrli:measure></xbrli:unit>"#
    );
    // GCD: a choice is a tuple with its chosen value as an empty child.
    let wahl = |w: &mut String, tupel: &str, kinder: &[&str]| {
        let _ = write!(w, "  <de-gcd:{tupel}>");
        for k in kinder {
            let _ = write!(w, r#"<de-gcd:{tupel}.{k} contextRef="{D}"/>"#);
        }
        let _ = writeln!(w, "</de-gcd:{tupel}>");
    };
    let wert = |w: &mut String, n: &str, v: &str| {
        let _ = writeln!(w, r#"  <de-gcd:{n} contextRef="{D}">{}</de-gcd:{n}>"#, esc(v));
    };
    wahl(w, "genInfo.report.id.reportStatus", &["reportStatus.E"]);
    wahl(w, "genInfo.report.id.revisionStatus", &["revisionStatus.E"]);
    wahl(
        w,
        "genInfo.report.id.reportElement",
        &["reportElements.B", "reportElements.GuV", "reportElements.KS"],
    );
    wahl(w, "genInfo.report.id.statementType", &["statementType.E"]);
    let _ = writeln!(
        w,
        r#"  <de-gcd:genInfo.report.id.statementType.tax><de-gcd:genInfo.report.id.statementType.tax.statementTypeTax.GHB contextRef="{D}" xsi:nil="true"/></de-gcd:genInfo.report.id.statementType.tax>"#
    );
    wert(w, "genInfo.report.id.incomeStatementendswithBalProfit", "false");
    wahl(w, "genInfo.report.id.accountingStandard", &["accountingStandard.HAOE"]);
    wahl(w, "genInfo.report.id.specialAccountingStandard", &["K"]);
    wahl(
        w,
        "genInfo.report.id.incomeStatementFormat",
        &["incomeStatementFormat.GKV"],
    );
    wahl(w, "genInfo.report.id.consolidationRange", &["consolidationRange.EA"]);
    wert(w, "genInfo.report.period.fiscalYearBegin", &i.beginn.to_string());
    wert(w, "genInfo.report.period.fiscalYearEnd", &i.ende.to_string());
    wert(w, "genInfo.report.period.balSheetClosingDate", &i.stichtag.to_string());
    wert(w, "genInfo.company.id.name", st.name);
    wahl(
        w,
        "genInfo.company.id.legalStatus",
        &[&format!("legalStatus.{}", st.rechtsform)],
    );
    let _ = writeln!(
        w,
        r#"  <de-gcd:genInfo.company.id.idNo><de-gcd:genInfo.company.id.idNo.type.companyId.ST13 contextRef="{D}">{}</de-gcd:genInfo.company.id.idNo.type.companyId.ST13></de-gcd:genInfo.company.id.idNo>"#,
        st.steuernummer
    );
    wert(w, "genInfo.company.id.location.street", st.strasse);
    wert(w, "genInfo.company.id.location.zipCode", st.plz);
    wert(w, "genInfo.company.id.location.city", st.ort);
    wahl(w, "genInfo.company.id.incomeClassification", &["trade"]);
    // GAAP: every position with a value, every Mussfeld beside one as NIL; in the order of the
    // rule data (the tree as derived from the taxonomy).
    for p in i.positionen {
        let c = if p.stichtag { I } else { D };
        if let Some(v) = i.lauf.werte.get(&p.name) {
            let _ = writeln!(
                w,
                r#"  <de-gaap-ci:{n} contextRef="{c}" unitRef="EUR" decimals="2">{}</de-gaap-ci:{n}>"#,
                geld(*v),
                n = p.name
            );
        } else if i.lauf.nil.contains(&p.name) {
            let _ = writeln!(
                w,
                r#"  <de-gaap-ci:{n} contextRef="{c}" unitRef="EUR" xsi:nil="true"/>"#,
                n = p.name
            );
        }
    }
    // Kontennachweis: one tuple per Sachkonto, in the Zeitraumkontext.
    for k in &i.lauf.kontennachweis {
        let _ = writeln!(
            w,
            r#"  <de-gaap-ci:detailedInformation.accountBalances><de-gaap-ci:detailedInformation.accountbalances.positionName contextRef="{D}">de-gaap-ci:{}</de-gaap-ci:detailedInformation.accountbalances.positionName><de-gaap-ci:detailedInformation.accountbalances.accountNumber contextRef="{D}">{}</de-gaap-ci:detailedInformation.accountbalances.accountNumber><de-gaap-ci:detailedInformation.accountbalances.accountDescription contextRef="{D}">{}</de-gaap-ci:detailedInformation.accountbalances.accountDescription><de-gaap-ci:detailedInformation.accountbalances.amount contextRef="{D}" unitRef="EUR" decimals="2">{}</de-gaap-ci:detailedInformation.accountbalances.amount></de-gaap-ci:detailedInformation.accountBalances>"#,
            k.position,
            esc(&k.konto),
            esc(&k.bezeichnung),
            geld(k.saldo)
        );
    }
    let _ = writeln!(w, "</xbrli:xbrl>");
    Ok(x)
}

/// The GCD Mussfelder of a GmbH the pre-check requires (Leitfaden B.14.3.1; ja-ebilanz-014).
const GCD_MUSS: &[&str] = &[
    "genInfo.report.id.reportStatus",
    "genInfo.report.id.revisionStatus",
    "genInfo.report.id.statementType",
    "genInfo.report.period.balSheetClosingDate",
    "genInfo.report.period.fiscalYearBegin",
    "genInfo.report.period.fiscalYearEnd",
    "genInfo.report.id.incomeStatementendswithBalProfit",
    "genInfo.report.id.consolidationRange",
    "genInfo.company.id.incomeClassification",
    "genInfo.report.id.statementType.tax",
    "genInfo.report.id.accountingStandard",
    "genInfo.report.id.specialAccountingStandard",
    "genInfo.report.id.incomeStatementFormat",
    "genInfo.company.id.legalStatus",
    "genInfo.company.id.name",
    "genInfo.company.id.location.street",
    "genInfo.company.id.location.zipCode",
    "genInfo.company.id.location.city",
    "genInfo.company.id.idNo",
    "genInfo.report.id.reportElement",
];

/// The own pre-check of an instance against the rules of the Leitfaden that a general XBRL
/// processor does not test: duplicates, unused contexts, one entity, the GCD Mussfelder, Euro with
/// decimals 2 and no decimals at a NIL, the announced report components (each with a fact of
/// value, none beside them; a GuV needs the Betriebsvermögensvergleich), Aktiva = Passiva and the
/// result of GuV and Bilanz. Returns the findings; empty: none found.
pub fn vorabpruefung(xml: &str) -> Vec<String> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_str(xml);
    let mut befunde = BTreeSet::new();
    let (mut kontexte, mut benutzt, mut entities) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut fakten: BTreeMap<(String, String), u32> = BTreeMap::new();
    let mut namen = BTreeSet::new();
    let mut werte: BTreeMap<String, String> = BTreeMap::new();
    let mut tiefe = 0usize;
    let mut im_identifier = false;
    let mut letzter: Option<String> = None;
    let mut einheiten = BTreeSet::new();
    let mut im_measure = false;
    loop {
        let (e, leer) = match r.read_event() {
            Ok(Event::Start(e)) => (e.into_owned(), false),
            Ok(Event::Empty(e)) => (e.into_owned(), true),
            Ok(Event::Text(t)) => {
                let t = t.decode().map(|c| c.into_owned()).unwrap_or_default();
                if im_identifier {
                    entities.insert(t.trim().to_string());
                }
                if im_measure {
                    einheiten.insert(t.trim().to_string());
                }
                if let Some(n) = &letzter {
                    werte.insert(n.clone(), t.trim().to_string());
                }
                continue;
            }
            Ok(Event::End(_)) => {
                tiefe = tiefe.saturating_sub(1);
                im_identifier = false;
                im_measure = false;
                letzter = None;
                continue;
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                befunde.insert(format!("kein wohlgeformtes XML: {e}"));
                break;
            }
            _ => continue,
        };
        let name = String::from_utf8_lossy(e.name().as_ref()).to_string();
        let attr = |k: &str| {
            e.attributes()
                .flatten()
                .find(|a| a.key.as_ref() == k.as_bytes())
                .map(|a| String::from_utf8_lossy(&a.value).to_string())
        };
        if !leer {
            tiefe += 1;
        }
        match name.as_str() {
            "xbrli:context" => {
                kontexte.insert(attr("id").unwrap_or_default());
            }
            "xbrli:identifier" => im_identifier = true,
            "xbrli:measure" => im_measure = true,
            _ => {}
        }
        let lokal = name.split_once(':').map_or(name.as_str(), |x| x.1).to_string();
        if name.starts_with("de-gcd:") || name.starts_with("de-gaap-ci:") {
            namen.insert(lokal.clone());
            if let Some(c) = attr("contextRef") {
                benutzt.insert(c.clone());
                // A fact at the top level (depth 2 under the root) counts for duplicates.
                if tiefe <= 2 {
                    *fakten.entry((lokal.clone(), c)).or_default() += 1;
                }
                let nil = attr("xsi:nil").as_deref() == Some("true");
                if attr("unitRef").is_some() {
                    match (nil, attr("decimals").as_deref()) {
                        (true, Some(_)) => {
                            befunde.insert(format!("{lokal}: decimals an einem NIL-Fakt"));
                        }
                        (false, d) if d != Some("2") => {
                            befunde.insert(format!("{lokal}: Geldbetrag nicht mit decimals 2"));
                        }
                        _ => {}
                    }
                }
                if !nil && !leer {
                    letzter = Some(lokal.clone());
                }
            }
        }
    }
    for ((n, _), z) in &fakten {
        if *z > 1 {
            befunde.insert(format!("{n}: doppelt berichtet"));
        }
    }
    for c in kontexte.difference(&benutzt) {
        befunde.insert(format!("Kontext {c}: von keinem Fakt referenziert"));
    }
    if entities.len() > 1 {
        befunde.insert("entity: mehr als ein Wert".into());
    }
    if einheiten.iter().any(|u| u != "iso4217:EUR") {
        befunde.insert("Einheit: nur Euro zulässig".into());
    }
    for m in GCD_MUSS {
        if !namen.contains(*m) {
            befunde.insert(format!("{m}: GCD-Mussfeld fehlt"));
        }
    }
    let angekuendigt = |k: &str| namen.contains(&format!("genInfo.report.id.reportElement.reportElements.{k}"));
    let werthaltig = |p: &str| werte.iter().any(|(n, v)| n.starts_with(p) && !v.is_empty());
    for (k, p) in [
        ("B", "bs."),
        ("GuV", "is."),
        ("KS", "detailedInformation.accountbalances.amount"),
    ] {
        match (angekuendigt(k), werthaltig(p)) {
            (true, false) => {
                befunde.insert(format!("Berichtsbestandteil {k} angekündigt ohne werthaltige Position"));
            }
            (false, true) => {
                befunde.insert(format!("Berichtsbestandteil {k} nicht angekündigt, aber übermittelt"));
            }
            _ => {}
        }
    }
    if angekuendigt("GuV") && !angekuendigt("BVV") {
        befunde.insert("Berichtsbestandteil BVV fehlt neben der GuV".into());
    }
    if !angekuendigt("KS") && !werthaltig("genInfo.report.id.reportElement.reportElements.transmissionNotYetPossible") {
        befunde.insert("ohne Kontensalden fehlt die Erläuterung (transmissionNotYetPossible)".into());
    }
    let b = |n: &str| werte.get(n).and_then(|v| v.parse::<Betrag>().ok());
    if b("bs.ass") != b("bs.eqLiab") {
        befunde.insert("Summe Aktiva ungleich Summe Passiva".into());
    }
    if b("is.netIncome") != b("bs.eqLiab.equity.netIncome") {
        befunde.insert("Jahresergebnis der GuV ungleich Bilanzposten".into());
    }
    befunde.into_iter().collect()
}
