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
use crate::ebilanz_teile::{Anlagenspiegel, Bvv, MUSS, WURZEL, spalten};

const GCD: &str = "http://www.xbrl.de/taxonomies/de-gcd-2025-04-01";
const GAAP: &str = "http://www.xbrl.de/taxonomies/de-gaap-ci-2025-04-01";
const ST13: &str = "http://www.rzf-nrw.de/Steuernummer";
pub const SCHEMA_GCD: &str = "http://www.xbrl.de/taxonomies/de-gcd-2025-04-01/de-gcd-2025-04-01-shell.xsd";
pub const SCHEMA_GAAP: &str =
    "http://www.xbrl.de/taxonomies/de-gaap-ci-2025-04-01/de-gaap-ci-2025-04-01-shell-fiscal.xsd";
/// The taxonomy version this writer produces.
pub const VERSION: &str = "6.9";
const D: &str = "D-AKTJAHR";
const I: &str = "I-AKTJAHR";

/// The master data of the GCD module.
pub struct Stammdaten<'a> {
    pub name: &'a str,
    pub strasse: &'a str,
    pub plz: &'a str,
    pub ort: &'a str,
    /// The 13-digit Steuernummer (ELSTER format), also for an Eröffnungsbilanz: the Leitfaden lets it
    /// name the Bundesfinanzamtsnummer instead (B.14.3.1.18) but fixes no entity identifier for that
    /// case (B.14.7), so this writer does not (kb jahresabschluss/e-bilanz-xbrl-instanz.md, ja-ebilanz-040).
    pub steuernummer: &'a str,
    /// GMBH or UG.
    pub rechtsform: &'a str,
    /// The W-IdNr. with its Unterscheidungsmerkmal (17 characters), if recorded.
    pub w_idnr: Option<&'a str>,
    /// The kind of the business, if recorded.
    pub art_des_unternehmens: Option<&'a str>,
    /// The Wirtschaftsjahr before, if there was one.
    pub vorjahr: Option<(NaiveDate, NaiveDate)>,
}

/// "Musterstraße 1" as street and house number; a line whose last word is no number stays the street
/// (Leitfaden B.14.3.1.16; the same split as the Fragebogen).
pub fn strasse_und_nummer(s: &str) -> (&str, Option<&str>) {
    let s = s.trim();
    match s.rsplit_once(' ') {
        Some((str_, nr)) if nr.starts_with(|c: char| c.is_ascii_digit()) => (str_.trim(), Some(nr)),
        _ => (s, None),
    }
}

/// The kind of balance sheet (GCD Bilanzart).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bilanzart {
    Jahresabschluss,
    /// At the start of the business (§ 242 Abs. 1 HGB, § 5b Abs. 1 Satz 4 EStG): only the Bilanz
    /// and its Kontennachweis; no GuV, Betriebsvermögensvergleich or Anlagenspiegel (Leitfaden
    /// B.14.3.1.10; kb jahresabschluss/e-bilanz-xbrl-instanz.md, "Eröffnungsbilanz").
    Eroeffnungsbilanz,
}

pub struct Instanz<'a> {
    pub art: Bilanzart,
    pub stammdaten: Stammdaten<'a>,
    /// Beginning of the Wirtschaftsjahr; for an Eröffnungsbilanz its day.
    pub beginn: NaiveDate,
    /// End of the (first) Wirtschaftsjahr.
    pub ende: NaiveDate,
    /// Bilanzstichtag; the end of the Wirtschaftsjahr for a Jahresabschluss, its beginning for an
    /// Eröffnungsbilanz (Leitfaden B.14.3.1.6).
    pub stichtag: NaiveDate,
    /// The day the file is made: the Stichtag must lie before it.
    pub am: NaiveDate,
    pub lauf: &'a Lauf,
    pub positionen: &'a [Position],
    /// The steuerlicher Betriebsvermögensvergleich (announced with every GuV); not written for an
    /// Eröffnungsbilanz.
    pub bvv: &'a Bvv,
    /// The Anlagenspiegel (brutto): at least the one row of a company without fixed assets; not
    /// written for an Eröffnungsbilanz.
    pub anlagen: &'a Anlagenspiegel,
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
    match i.art {
        Bilanzart::Jahresabschluss if i.ende != i.stichtag => {
            v.push("Das Ende des Wirtschaftsjahres ist nicht der Bilanzstichtag.".into());
        }
        Bilanzart::Eroeffnungsbilanz => {
            if i.beginn != i.stichtag || i.ende < i.beginn {
                v.push("Der Beginn des Wirtschaftsjahres ist nicht der Tag der Eröffnungsbilanz.".into());
            }
            if i.lauf.bilanzgewinn || i.lauf.werte.keys().any(|k| k.starts_with("is.")) {
                v.push("Die Eröffnungsbilanz enthält Erfolgskonten; sie zeigt nur Vermögen und Schulden.".into());
            }
            // With fixed assets the Anlagenspiegel is due (B.14.12.1) but no document says in which
            // column assets brought in on the opening day stand (ja-ebilanz-041).
            if i.lauf.werte.get("bs.ass.fixAss").is_some_and(|b| !b.is_zero()) {
                v.push("Die Eröffnungsbilanz enthält Anlagevermögen.".into());
            }
        }
        _ => {}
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
        r#"<xbrli:xbrl xmlns:xbrli="http://www.xbrl.org/2003/instance" xmlns:link="http://www.xbrl.org/2003/linkbase" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:iso4217="http://www.xbrl.org/2003/iso4217" xmlns:xbrldi="http://xbrl.org/2006/xbrldi" xmlns:de-gcd="{GCD}" xmlns:de-gaap-ci="{GAAP}">"#
    );
    for s in [SCHEMA_GCD, SCHEMA_GAAP] {
        let _ = writeln!(w, r#"  <link:schemaRef xlink:type="simple" xlink:href="{s}"/>"#);
    }
    let entity = format!(
        r#"<xbrli:entity><xbrli:identifier scheme="{ST13}">{}</xbrli:identifier></xbrli:entity>"#,
        st.steuernummer
    );
    let eb = i.art == Bilanzart::Eroeffnungsbilanz;
    // The Zeitraum ends on the Stichtag: the end of the Wirtschaftsjahr, or the day of an
    // Eröffnungsbilanz, so that its Kontensalden are those of that day (Leitfaden A.12, B.8.1).
    let _ = writeln!(
        w,
        r#"  <xbrli:context id="{D}">{entity}<xbrli:period><xbrli:startDate>{}</xbrli:startDate><xbrli:endDate>{}</xbrli:endDate></xbrli:period></xbrli:context>"#,
        i.beginn, i.stichtag
    );
    let (bvv, anlagen) = if eb {
        (None, &Anlagenspiegel::default())
    } else {
        (Some(i.bvv), i.anlagen)
    };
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
    // One context per row of the Anlagenspiegel: the Zeitraum of the Wirtschaftsjahr and both
    // dimensions in scenario (they have no default, so both are always given).
    for (n, z) in anlagen.zeilen.iter().enumerate() {
        let _ = writeln!(
            w,
            r#"  <xbrli:context id="ANL-{n}">{entity}<xbrli:period><xbrli:startDate>{}</xbrli:startDate><xbrli:endDate>{}</xbrli:endDate></xbrli:period><xbrli:scenario><xbrldi:explicitMember dimension="de-gaap-ci:dim_changes.nt.ass.gross">de-gaap-ci:{}</xbrldi:explicitMember><xbrldi:explicitMember dimension="de-gaap-ci:dim_taxTrans">de-gaap-ci:dim_taxBal</xbrldi:explicitMember></xbrli:scenario></xbrli:context>"#,
            i.beginn, i.ende, z.position
        );
    }
    let _ = writeln!(
        w,
        r#"  <xbrli:unit id="EUR"><xbrli:measure>iso4217:EUR</xbrli:measure></xbrli:unit>"#
    );
    // GCD: a choice is a tuple with its chosen value as an empty child. Every Mussfeld of the module
    // a Körperschaft may report and without a value is NIL, of a tuple each Mussfeld inside (Leitfaden
    // A.10.1, B.14.2.1, B.14.2.3; GCD reference-fiscal linkbase; ERiC 170155092); one without
    // legalFormKSt is not written at all (B.4.2; ERiC 170185126 for statementType.tax).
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
    let nil = |n: &str| format!(r#"<de-gcd:{n} contextRef="{D}" xsi:nil="true"/>"#);
    wahl(w, "genInfo.report.id.reportStatus", &["reportStatus.E"]);
    wahl(w, "genInfo.report.id.revisionStatus", &["revisionStatus.E"]);
    // The Ergebnisverwendung is announced exactly when the Bilanz shows the Bilanzgewinn (Leitfaden
    // B.9.1.1); without it no fact of it stands in the data set (B.9.2).
    let teile = if eb {
        vec!["EB", "KS"]
    } else {
        let mut t = vec!["B", "GuV"];
        if i.lauf.bilanzgewinn {
            t.push("EV");
        }
        t.extend(["BVV", "KS", "BAL"]);
        t
    };
    const TEILE: [&str; 8] = ["B", "GuV", "EV", "BVV", "KS", "BAL", "EB", "STU"];
    const TEIL: &str = "genInfo.report.id.reportElement";
    let _ = write!(w, "  <de-gcd:{TEIL}>");
    for t in &teile {
        let _ = write!(w, r#"<de-gcd:{TEIL}.reportElements.{t} contextRef="{D}"/>"#);
    }
    for t in TEILE.iter().filter(|t| !teile.contains(t)) {
        let _ = write!(w, "{}", nil(&format!("{TEIL}.reportElements.{t}")));
    }
    let _ = writeln!(w, "</de-gcd:{TEIL}>");
    let _ = writeln!(
        w,
        "  {}",
        nil(&format!("{TEIL}.reportElements.transmissionNotYetPossible"))
    );
    wahl(
        w,
        "genInfo.report.id.statementType",
        &[if eb { "statementType.EB" } else { "statementType.E" }],
    );
    wert(
        w,
        "genInfo.report.id.incomeStatementendswithBalProfit",
        if i.lauf.bilanzgewinn { "true" } else { "false" },
    );
    wahl(w, "genInfo.report.id.accountingStandard", &["accountingStandard.HAOE"]);
    wahl(w, "genInfo.report.id.specialAccountingStandard", &["K"]);
    wahl(
        w,
        "genInfo.report.id.incomeStatementFormat",
        &["incomeStatementFormat.GKV"],
    );
    wahl(w, "genInfo.report.id.consolidationRange", &["consolidationRange.EA"]);
    // Only for a Sonder- or Ergänzungsbilanz: NIL.
    let _ = writeln!(
        w,
        "  <de-gcd:genInfo.report.id.accordingTo>{}<de-gcd:genInfo.report.id.accordingTo.idNo>{}{}</de-gcd:genInfo.report.id.accordingTo.idNo>{}</de-gcd:genInfo.report.id.accordingTo>",
        nil("genInfo.report.id.accordingTo.name"),
        nil("genInfo.company.id.idNo.type.companyId.ST13"),
        nil("genInfo.company.id.idNo.type.companyId.BF4"),
        nil("genInfo.report.id.accordingTo.yearEnd"),
    );
    wert(w, "genInfo.report.period.fiscalYearBegin", &i.beginn.to_string());
    wert(w, "genInfo.report.period.fiscalYearEnd", &i.ende.to_string());
    wert(w, "genInfo.report.period.balSheetClosingDate", &i.stichtag.to_string());
    // Master data the product holds have a value, what is missing is NIL (Leitfaden B.14.2.3; kb
    // jahresabschluss/e-bilanz-xbrl-instanz.md, "Werte statt NIL bei Stammdaten"); never for the first
    // Wirtschaftsjahr or an Eröffnungsbilanz (ERiC 170405006 to 170405010).
    let oder = |w: &mut String, n: &str, v: Option<&str>| match v.filter(|v| !v.trim().is_empty()) {
        Some(v) => wert(w, n, v),
        None => {
            let _ = writeln!(w, "  {}", nil(n));
        }
    };
    let vorjahr = st
        .vorjahr
        .filter(|v| !eb && v.0 <= v.1 && v.1 < i.beginn)
        .map(|v| (v.0.to_string(), v.1.to_string()));
    for (n, v) in [
        ("fiscalPreviousYearBegin", vorjahr.as_ref().map(|v| v.0.as_str())),
        ("fiscalPreviousYearEnd", vorjahr.as_ref().map(|v| v.1.as_str())),
        (
            "balSheetClosingDatePreviousYear",
            vorjahr.as_ref().map(|v| v.1.as_str()),
        ),
    ] {
        oder(w, &format!("genInfo.report.period.{n}"), v);
    }
    wert(w, "genInfo.company.id.name", st.name);
    wahl(
        w,
        "genInfo.company.id.legalStatus",
        &[&format!("legalStatus.{}", st.rechtsform)],
    );
    let _ = writeln!(
        w,
        r#"  <de-gcd:genInfo.company.id.idNo><de-gcd:genInfo.company.id.idNo.type.companyId.ST13 contextRef="{D}">{}</de-gcd:genInfo.company.id.idNo.type.companyId.ST13>{}</de-gcd:genInfo.company.id.idNo>"#,
        st.steuernummer,
        ["STID", "STWID", "BF4"]
            .map(|k| {
                let n = format!("genInfo.company.id.idNo.type.companyId.{k}");
                match st.w_idnr.filter(|_| k == "STWID") {
                    Some(v) => format!(r#"<de-gcd:{n} contextRef="{D}">{}</de-gcd:{n}>"#, esc(v)),
                    None => nil(&n),
                }
            })
            .concat()
    );
    let (strasse, nummer) = strasse_und_nummer(st.strasse);
    wert(w, "genInfo.company.id.location.street", strasse);
    oder(w, "genInfo.company.id.location.houseNo", nummer);
    wert(w, "genInfo.company.id.location.zipCode", st.plz);
    wert(w, "genInfo.company.id.location.city", st.ort);
    // ponytail: the recorded address has no country, a Mandant sits in Germany; a field when one does not.
    wert(w, "genInfo.company.id.location.country", "Deutschland");
    wahl(w, "genInfo.company.id.incomeClassification", &["trade"]);
    oder(w, "genInfo.company.id.business", st.art_des_unternehmens);
    for (n, kind) in [
        (
            "entityWithTaxablePurposeBusiness",
            "merchantVesselsInInternationalTraffic",
        ),
        ("domesticBranchOfForeignCompany", "other"),
    ] {
        let n = format!("genInfo.company.id.{n}");
        let _ = writeln!(w, "  <de-gcd:{n}>{}</de-gcd:{n}>", nil(&format!("{n}.{kind}")));
    }
    const G: &str = "genInfo.company.id.shareholder";
    let _ = writeln!(
        w,
        "  <de-gcd:{G}>{}<de-gcd:{G}.legalStatus>{}</de-gcd:{G}.legalStatus><de-gcd:{G}.ShareDivideKey>{}{}</de-gcd:{G}.ShareDivideKey></de-gcd:{G}>",
        ["name", "id", "taxnumber", "taxid", "WID"]
            .map(|k| nil(&format!("{G}.{k}")))
            .concat(),
        nil(&format!("{G}.legalStatus.legalStatus.NPP")),
        nil(&format!("{G}.ShareDivideKey.numerator")),
        nil(&format!("{G}.ShareDivideKey.denominator")),
    );
    // GAAP: every position with a value, every other Mussfeld of an announced part as NIL; in the order of
    // the rule data (the tree as derived from the taxonomy). An Eröffnungsbilanz announces no GuV.
    for p in i.positionen.iter().filter(|p| !eb || p.name.starts_with("bs.")) {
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
    // Betriebsvermögensvergleich and Anlagenspiegel: a Mussfeld without a value is NIL.
    let fakt = |w: &mut String, n: &str, c: &str, v: Option<Betrag>| match v {
        Some(v) => {
            let _ = writeln!(
                w,
                r#"  <de-gaap-ci:{n} contextRef="{c}" unitRef="EUR" decimals="2">{}</de-gaap-ci:{n}>"#,
                geld(v)
            );
        }
        None => {
            let _ = writeln!(
                w,
                r#"  <de-gaap-ci:{n} contextRef="{c}" unitRef="EUR" xsi:nil="true"/>"#
            );
        }
    };
    for (n, v) in bvv.iter().flat_map(|b| b.fakten()) {
        fakt(w, n, D, v);
    }
    for (n, z) in anlagen.zeilen.iter().enumerate() {
        for k in spalten() {
            if let Some(v) = z.spalten.get(k) {
                fakt(w, k, &format!("ANL-{n}"), *v);
            }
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

/// The sender of the ELSTER data set: the installation's own Hersteller-ID (ERiC needs it, also for a
/// check without sending) and, for a test case, the Testmerker.
pub struct Absender<'a> {
    pub hersteller_id: &'a str,
    pub testmerker: Option<&'a str>,
    pub datenlieferant: &'a str,
}

/// The one writer of the ELSTER envelope of the E-Bilanz (Verfahren ElsterBilanz, Datenart Bilanz;
/// kb jahresabschluss/e-bilanz-xbrl-instanz.md, "Einbettung für ERiC und Übermittlung"): the
/// Empfänger `F` is the Finanzamt of the Steuernummer, its first four digits (Regelliste 170205001),
/// and `stichtag` (YYYYMMTT) is the Bilanzstichtag of the instance (Leitfaden B.2.2); the instance
/// follows it unchanged. Golden file tests/fixtures/elster/ebilanz-huelle-eroeffnung.xml, checked by
/// scripts/orakel/elster-pruefen.sh.
pub fn huelle(a: &Absender, steuernummer: &str, stichtag: NaiveDate, instanz: &str) -> String {
    let instanz = instanz
        .strip_prefix(r#"<?xml version="1.0" encoding="UTF-8"?>"#)
        .unwrap_or(instanz)
        .trim();
    let testmerker = a
        .testmerker
        .map(|t| format!("\n    <Testmerker>{}</Testmerker>", esc(t)))
        .unwrap_or_default();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Elster xmlns="http://www.elster.de/elsterxml/schema/v11">
  <TransferHeader version="11">
    <Verfahren>ElsterBilanz</Verfahren>
    <DatenArt>Bilanz</DatenArt>
    <Vorgang>send-Auth</Vorgang>{testmerker}
    <HerstellerID>{}</HerstellerID>
    <DatenLieferant>{}</DatenLieferant>
    <Datei>
      <Verschluesselung>CMSEncryptedData</Verschluesselung>
      <Kompression>GZIP</Kompression>
      <TransportSchluessel/>
    </Datei>
    <VersionClient>Decuma</VersionClient>
  </TransferHeader>
  <DatenTeil>
    <Nutzdatenblock>
      <NutzdatenHeader version="11">
        <NutzdatenTicket>1</NutzdatenTicket>
        <Empfaenger id="F">{}</Empfaenger>
      </NutzdatenHeader>
      <Nutzdaten>
        <ebilanz:EBilanz xmlns:ebilanz="http://rzf.fin-nrw.de/RMS/EBilanz/2016/XMLSchema" version="000002">
          <ebilanz:stichtag>{}</ebilanz:stichtag>
{instanz}
        </ebilanz:EBilanz>
      </Nutzdaten>
    </Nutzdatenblock>
  </DatenTeil>
</Elster>
"#,
        esc(a.hersteller_id),
        esc(a.datenlieferant),
        steuernummer.get(..4).unwrap_or_default(),
        stichtag.format("%Y%m%d"),
    )
}

/// The GCD Mussfelder of a Körperschaft, each reported at least as NIL (Leitfaden B.14.2.1, B.14.3.1;
/// GCD reference-fiscal linkbase 6.9, legalFormKSt; ja-ebilanz-014).
pub const GCD_MUSS: &[&str] = &[
    "genInfo.report.id.reportStatus",
    "genInfo.report.id.revisionStatus",
    "genInfo.report.id.statementType",
    "genInfo.report.period.balSheetClosingDate",
    "genInfo.report.period.fiscalYearBegin",
    "genInfo.report.period.fiscalYearEnd",
    "genInfo.report.id.incomeStatementendswithBalProfit",
    "genInfo.report.id.consolidationRange",
    "genInfo.company.id.incomeClassification",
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
    "genInfo.report.id.reportElement.reportElements.B",
    "genInfo.report.id.reportElement.reportElements.GuV",
    "genInfo.report.id.reportElement.reportElements.EV",
    "genInfo.report.id.reportElement.reportElements.BVV",
    "genInfo.report.id.reportElement.reportElements.KS",
    "genInfo.report.id.reportElement.reportElements.BAL",
    "genInfo.report.id.reportElement.reportElements.EB",
    "genInfo.report.id.reportElement.reportElements.STU",
    "genInfo.report.id.reportElement.reportElements.transmissionNotYetPossible",
    "genInfo.report.id.accordingTo",
    "genInfo.report.id.accordingTo.name",
    "genInfo.report.id.accordingTo.idNo",
    "genInfo.report.id.accordingTo.yearEnd",
    "genInfo.report.period.fiscalPreviousYearBegin",
    "genInfo.report.period.fiscalPreviousYearEnd",
    "genInfo.report.period.balSheetClosingDatePreviousYear",
    "genInfo.company.id.location.houseNo",
    "genInfo.company.id.location.country",
    "genInfo.company.id.idNo.type.companyId.ST13",
    "genInfo.company.id.idNo.type.companyId.STID",
    "genInfo.company.id.idNo.type.companyId.STWID",
    "genInfo.company.id.idNo.type.companyId.BF4",
    "genInfo.company.id.business",
    "genInfo.company.id.entityWithTaxablePurposeBusiness",
    "genInfo.company.id.domesticBranchOfForeignCompany",
    "genInfo.company.id.shareholder",
    "genInfo.company.id.shareholder.name",
    "genInfo.company.id.shareholder.id",
    "genInfo.company.id.shareholder.taxnumber",
    "genInfo.company.id.shareholder.taxid",
    "genInfo.company.id.shareholder.WID",
    "genInfo.company.id.shareholder.legalStatus",
    "genInfo.company.id.shareholder.ShareDivideKey",
];

/// A context as the pre-check reads it: the kind of period and the dimension members, split by
/// where they stand.
#[derive(Default)]
struct Kontext {
    instant: bool,
    scenario: Vec<(String, String)>,
    segment: Vec<(String, String)>,
}

/// The seven positions of the Betriebsvermögensvergleich of a Körperschaft.
const BVV_MUSS: [&str; 7] = [
    "BVV.profitLoss",
    "BVV.profitLoss.assetsCurrentYear",
    "BVV.profitLoss.assetsPreviousYear",
    "BVV.profitLoss.assetsPreviousYear.assets",
    "BVV.profitLoss.assetsPreviousYear.capAdjustments",
    "BVV.profitLoss.withdrawalDistrib",
    "BVV.profitLoss.contribution",
];

const DIM_ZEILE: &str = "de-gaap-ci:dim_changes.nt.ass.gross";
const DIM_UEBERLEITUNG: &str = "de-gaap-ci:dim_taxTrans";
const STEUERBILANZ: &str = "de-gaap-ci:dim_taxBal";

/// The own pre-check of an instance against the rules of the Leitfaden that a general XBRL
/// processor does not test: duplicates, unused contexts, one entity, the GCD Mussfelder, Euro with
/// decimals 2 and no decimals at a NIL, the announced report components (each with a fact of
/// value, none beside them; a GuV needs the Betriebsvermögensvergleich), Aktiva = Passiva, the
/// result of GuV and Bilanz, the Betriebsvermögensvergleich (seven positions, none foreign to the
/// legal form, its rule and its ties to GuV and Bilanz) and the Anlagenspiegel (dimensions, the 17
/// columns, each row's own rule, the sum of the rows, the ties to the Bilanz, the previous-period
/// column). Returns the findings; empty: none found.
pub fn vorabpruefung(xml: &str) -> Vec<String> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_str(xml);
    let mut befunde = BTreeSet::new();
    let (mut kontexte, mut benutzt, mut entities) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut fakten: BTreeMap<(String, String), u32> = BTreeMap::new();
    let mut namen = BTreeSet::new();
    let mut nil_teile = BTreeSet::new();
    let mut werte: BTreeMap<String, String> = BTreeMap::new();
    // Every fact of the GAAP module with its context: the value, None for NIL.
    let mut je_kontext: BTreeMap<(String, String), Option<String>> = BTreeMap::new();
    let mut ktx: BTreeMap<String, Kontext> = BTreeMap::new();
    let (mut aktuell, mut modus, mut dim): (Option<String>, u8, Option<String>) = (None, 0, None);
    let mut tiefe = 0usize;
    let mut im_identifier = false;
    let mut letzter: Option<(String, String)> = None;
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
                if let (Some(d), Some(c)) = (dim.take(), &aktuell) {
                    let k = ktx.entry(c.clone()).or_default();
                    let paar = (d, t.trim().to_string());
                    if modus == 2 {
                        k.segment.push(paar)
                    } else {
                        k.scenario.push(paar)
                    }
                }
                if let Some((n, c)) = &letzter {
                    werte.insert(n.clone(), t.trim().to_string());
                    je_kontext.insert((n.clone(), c.clone()), Some(t.trim().to_string()));
                }
                continue;
            }
            Ok(Event::End(e)) => {
                tiefe = tiefe.saturating_sub(1);
                im_identifier = false;
                im_measure = false;
                letzter = None;
                match e.name().as_ref() {
                    b"xbrli:context" => aktuell = None,
                    b"xbrli:scenario" | b"xbrli:segment" => modus = 0,
                    _ => {}
                }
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
                let id = attr("id").unwrap_or_default();
                kontexte.insert(id.clone());
                ktx.entry(id.clone()).or_default();
                aktuell = Some(id);
            }
            "xbrli:instant" => {
                if let Some(c) = &aktuell {
                    ktx.entry(c.clone()).or_default().instant = true;
                }
            }
            "xbrli:scenario" => modus = 1,
            "xbrli:segment" => modus = 2,
            "xbrldi:explicitMember" => dim = attr("dimension"),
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
                    *fakten.entry((lokal.clone(), c.clone())).or_default() += 1;
                }
                let nil = attr("xsi:nil").as_deref() == Some("true");
                if nil && lokal.contains(".reportElements.") {
                    nil_teile.insert(lokal.clone());
                }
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
                if name.starts_with("de-gaap-ci:") && tiefe <= 2 {
                    je_kontext.entry((lokal.clone(), c.clone())).or_insert(None);
                }
                if !nil && !leer {
                    letzter = Some((lokal.clone(), c));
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
    // NIL: a component that is not announced.
    let angekuendigt = |k: &str| {
        let n = format!("genInfo.report.id.reportElement.reportElements.{k}");
        namen.contains(&n) && !nil_teile.contains(&n)
    };
    let werthaltig = |p: &str| werte.iter().any(|(n, v)| n.starts_with(p) && !v.is_empty());
    // Foreign to the legal form of a Körperschaft, so not reported, not even NIL (B.4.2, 170185126).
    if namen.contains("genInfo.report.id.statementType.tax") {
        befunde.insert("genInfo.report.id.statementType.tax: rechtsformfremd (170185126)".into());
    }
    let eb = angekuendigt_art(&namen, "EB");
    // An Eröffnungsbilanz announces the Bilanz as "Bilanz", "Eröffnungsbilanz ohne GuV" or both (rule
    // 170405021 fails only when neither is given; the official sample of an opening announces both;
    // ja-ebilanz-053); GuV and Betriebsvermögensvergleich never; the Bilanzgewinn is never shown; the
    // Wirtschaftsjahr begins on its day (Leitfaden B.14.3.1.6, B.14.3.1.7, B.14.3.1.10). "Eröffnungsbilanz
    // ohne GuV" stands in no other kind (170205028). The writer announces EB only.
    if eb {
        if !angekuendigt("B") && !angekuendigt("EB") {
            befunde.insert("Eröffnungsbilanz: weder Berichtsbestandteil B noch EB angekündigt (170405021)".into());
        }
        for k in ["GuV", "GuVMicroBilG", "BVV"] {
            if angekuendigt(k) {
                befunde.insert(format!("Eröffnungsbilanz: Berichtsbestandteil {k} unzulässig"));
            }
        }
        if werte
            .get("genInfo.report.id.incomeStatementendswithBalProfit")
            .map(String::as_str)
            != Some("false")
        {
            befunde.insert("Eröffnungsbilanz: Ausweis des Bilanzgewinns nur nein".into());
        }
        if werte.get("genInfo.report.period.fiscalYearBegin") != werte.get("genInfo.report.period.balSheetClosingDate")
        {
            befunde.insert("Eröffnungsbilanz: Beginn des Wirtschaftsjahres ungleich Bilanzstichtag".into());
        }
    } else if angekuendigt("EB") {
        befunde.insert("Berichtsbestandteil EB nur bei einer Eröffnungsbilanz".into());
    }
    for (k, p) in [
        ("B", "bs."),
        ("GuV", "is."),
        ("BVV", "BVV."),
        ("KS", "detailedInformation.accountbalances.amount"),
        ("EV", "incomeUse."),
    ] {
        let an = angekuendigt(k) || k == "B" && angekuendigt("EB");
        match (an, werthaltig(p)) {
            (true, false) => {
                befunde.insert(format!("Berichtsbestandteil {k} angekündigt ohne werthaltige Position"));
            }
            (false, true) => {
                befunde.insert(format!("Berichtsbestandteil {k} nicht angekündigt, aber übermittelt"));
            }
            _ => {}
        }
    }
    if angekuendigt("GuV") && !angekuendigt("BVV") && !eb {
        befunde.insert("Berichtsbestandteil BVV fehlt neben der GuV".into());
    }
    if !angekuendigt("KS") && !werthaltig("genInfo.report.id.reportElement.reportElements.transmissionNotYetPossible") {
        befunde.insert("ohne Kontensalden fehlt die Erläuterung (transmissionNotYetPossible)".into());
    }
    let b = |n: &str| werte.get(n).and_then(|v| v.parse::<Betrag>().ok());
    if b("bs.ass") != b("bs.eqLiab") {
        befunde.insert("Summe Aktiva ungleich Summe Passiva".into());
    }
    // Bilanzgewinn (Leitfaden B.9.1.1, B.9.1.2, B.14.3.2.3.4.2): with it the result and the Vortrag of
    // the Bilanz carry no value, the Bilanzgewinn ties to the Ergebnisverwendung and its result to the
    // GuV; without it the Bilanzgewinn carries none and the result of the GuV is the Bilanzposten.
    if werte
        .get("genInfo.report.id.incomeStatementendswithBalProfit")
        .map(String::as_str)
        == Some("true")
    {
        if !angekuendigt("EV") {
            befunde.insert("Bilanzgewinn ausgewiesen, Ergebnisverwendung nicht angekündigt".into());
        }
        for n in ["bs.eqLiab.equity.netIncome", "bs.eqLiab.equity.retainedEarnings"] {
            if werthaltig(n) {
                befunde.insert(format!("{n}: neben dem Bilanzgewinn werthaltig"));
            }
        }
        if b("bs.eqLiab.equity.profitLoss").is_none() || b("bs.eqLiab.equity.profitLoss") != b("incomeUse.gainLoss") {
            befunde.insert("Bilanzgewinn der Bilanz ungleich Bilanzgewinn der Ergebnisverwendung".into());
        }
        let mehr = b("bs.eqLiab.equity.netIncome.taxBalanceGenerally.transferDiffTaxAccounts").unwrap_or_default();
        if b("incomeUse.gainLoss.netIncome").map(|e| e + mehr) != b("is.netIncome") {
            befunde.insert("Jahresergebnis der Ergebnisverwendung ungleich Jahresergebnis der GuV".into());
        }
    } else {
        if werthaltig("bs.eqLiab.equity.profitLoss") {
            befunde.insert("bs.eqLiab.equity.profitLoss: werthaltig ohne Ausweis des Bilanzgewinns".into());
        }
        if b("is.netIncome") != b("bs.eqLiab.equity.netIncome") {
            befunde.insert("Jahresergebnis der GuV ungleich Bilanzposten".into());
        }
    }
    bvv_pruefen(&je_kontext, &ktx, &namen, &b, angekuendigt("BVV"), &mut befunde);
    anlagenspiegel_pruefen(&je_kontext, &ktx, &namen, &b, angekuendigt("BAL"), &mut befunde);
    befunde.into_iter().collect()
}

/// The Bilanzart of the GCD is the one given (statementType.<art>).
fn angekuendigt_art(namen: &BTreeSet<String>, art: &str) -> bool {
    namen.contains(&format!("genInfo.report.id.statementType.statementType.{art}"))
}

/// A value of a fact in any context, NIL and absent as zero.
fn betrag(je: &BTreeMap<(String, String), Option<String>>, n: &str, c: &str) -> Betrag {
    je.get(&(n.to_string(), c.to_string()))
        .cloned()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or_default()
}

/// The Betriebsvermögensvergleich (Leitfaden B.4.2, B.9.2, B.14.2.2, B.14.3.2.12, B.14.11).
fn bvv_pruefen(
    je: &BTreeMap<(String, String), Option<String>>,
    ktx: &BTreeMap<String, Kontext>,
    namen: &BTreeSet<String>,
    b: &dyn Fn(&str) -> Option<Betrag>,
    angekuendigt: bool,
    befunde: &mut BTreeSet<String>,
) {
    let Some(c) = je.keys().find(|(n, _)| n == "BVV.profitLoss").map(|(_, c)| c.clone()) else {
        if angekuendigt {
            befunde.insert("BVV.profitLoss: Mussfeld fehlt".into());
        }
        return;
    };
    for n in BVV_MUSS {
        if !je.contains_key(&(n.to_string(), c.clone())) {
            befunde.insert(format!("{n}: Mussfeld fehlt"));
        }
    }
    if namen.contains("BVV.profitLoss.EStG6b") {
        befunde.insert("BVV.profitLoss.EStG6b: für eine Körperschaft rechtsformfremd, auch als NIL".into());
    }
    if ktx.get(&c).is_some_and(|k| k.instant) {
        befunde.insert("Betriebsvermögensvergleich: Stichtagskontext statt Zeitraum".into());
    }
    let v = |n: &str| betrag(je, n, &c);
    let (ergebnis, ende, vorjahr) = (
        v("BVV.profitLoss"),
        v("BVV.profitLoss.assetsCurrentYear"),
        v("BVV.profitLoss.assetsPreviousYear"),
    );
    let rechnung = ende - vorjahr + v("BVV.profitLoss.withdrawalDistrib") - v("BVV.profitLoss.contribution");
    if ergebnis != rechnung {
        befunde.insert(format!(
            "BVV.profitLoss {ergebnis} ungleich Betriebsvermögen am Ende {ende} abzüglich Vorjahr {vorjahr} zuzüglich Ausschüttungen abzüglich Einlagen ({rechnung})"
        ));
    }
    let summe = v("BVV.profitLoss.assetsPreviousYear.assets") + v("BVV.profitLoss.assetsPreviousYear.capAdjustments");
    if vorjahr != summe {
        befunde.insert(format!(
            "BVV.profitLoss.assetsPreviousYear {vorjahr} ungleich Betriebsvermögen {summe} mit Kapitalanpassung"
        ));
    }
    if let Some(j) = b("is.netIncome")
        && j != ergebnis
    {
        befunde.insert(format!(
            "BVV.profitLoss {ergebnis} ungleich Jahresüberschuss der GuV {j}"
        ));
    }
    if let Some(eigen) = b("bs.eqLiab.equity") {
        let soll = eigen - b("bs.ass.deficitNotCoveredByCapital").unwrap_or_default();
        if ende != soll {
            befunde.insert(format!(
                "BVV.profitLoss.assetsCurrentYear {ende} ungleich Eigenkapital der Bilanz {soll}"
            ));
        }
    }
}

/// The Anlagenspiegel (Leitfaden A.14.2.2, B.9.2, B.14.7, B.14.11, B.14.12.1).
fn anlagenspiegel_pruefen(
    je: &BTreeMap<(String, String), Option<String>>,
    ktx: &BTreeMap<String, Kontext>,
    namen: &BTreeSet<String>,
    b: &dyn Fn(&str) -> Option<Betrag>,
    angekuendigt: bool,
    befunde: &mut BTreeSet<String>,
) {
    let zeile_von = |k: &Kontext| {
        k.scenario
            .iter()
            .chain(&k.segment)
            .find(|(d, _)| d == DIM_ZEILE)
            .map(|(_, m)| m.trim_start_matches("de-gaap-ci:").to_string())
    };
    // The contexts of the table: a dimension of it in scenario or in segment.
    let tabelle: BTreeMap<&String, &Kontext> = ktx
        .iter()
        .filter(|(_, k)| {
            k.scenario
                .iter()
                .chain(&k.segment)
                .any(|(d, _)| d == DIM_ZEILE || d == DIM_UEBERLEITUNG)
        })
        .collect();
    let einheitsbilanz = namen.contains("genInfo.report.id.accountingStandard.accountingStandard.HAOE")
        || namen.contains("genInfo.report.id.accountingStandard.accountingStandard.AO");
    let mut zeilen: BTreeMap<String, BTreeMap<String, Option<Betrag>>> = BTreeMap::new();
    for (id, k) in &tabelle {
        if !k.segment.is_empty() {
            befunde.insert(format!(
                "Kontext {id}: Dimensionen der Tabelle im segment statt im scenario"
            ));
        }
        let Some(z) = zeile_von(k) else {
            befunde.insert(format!("Kontext {id}: Dimension der Zeile fehlt"));
            continue;
        };
        if !z.starts_with(WURZEL) {
            befunde.insert(format!("Kontext {id}: Zeile {z} gehört nicht zum Anlagevermögen"));
        }
        match k.scenario.iter().find(|(d, _)| d == DIM_UEBERLEITUNG) {
            None => {
                befunde.insert(format!("Kontext {id}: Dimension der steuerlichen Überleitung fehlt"));
            }
            Some((_, m)) if einheitsbilanz && m != STEUERBILANZ => {
                befunde.insert(format!(
                    "Kontext {id}: bei Einheitsbilanz nur Steuerbilanzwerte, nicht {}",
                    m.trim_start_matches("de-gaap-ci:")
                ));
            }
            _ => {}
        }
        if k.instant {
            befunde.insert(format!("Kontext {id}: Zeile {z} im Stichtagskontext statt Zeitraum"));
        }
        let m = zeilen.entry(z).or_default();
        for ((n, _), v) in je.iter().filter(|((_, c), _)| c == *id) {
            m.insert(n.clone(), v.as_ref().and_then(|x| x.parse().ok()));
        }
    }
    let werthaltig = zeilen.values().any(|m| m.values().any(Option::is_some));
    match (angekuendigt, werthaltig, zeilen.is_empty()) {
        (true, false, _) => {
            befunde.insert("Berichtsbestandteil BAL angekündigt ohne werthaltige Position".into());
        }
        (false, _, false) => {
            befunde.insert("Berichtsbestandteil BAL nicht angekündigt, aber übermittelt".into());
        }
        _ => {}
    }
    let v = |m: &BTreeMap<String, Option<Betrag>>, k: &str| m.get(k).copied().flatten().unwrap_or_default();
    for (z, m) in &zeilen {
        if m.values().any(Option::is_some) {
            for k in MUSS {
                if !m.contains_key(k) {
                    befunde.insert(format!("Zeile {z}: Mussfeld {k} fehlt"));
                }
            }
        }
        let gleich = |befunde: &mut BTreeSet<String>, spalte: &str, ist: Betrag, soll: Betrag| {
            if ist != soll {
                befunde.insert(format!("Zeile {z}, Spalte {spalte}: {ist} ungleich {soll}"));
            }
        };
        let gross =
            v(m, "grossCost.beginning") + v(m, "gross.addition") - v(m, "gross.release") + v(m, "gross.movements");
        let abschr = v(m, "accDepr.beginning") + v(m, "accDepr.DeprPeriod") + v(m, "accDepr.addition")
            - v(m, "accDepr.release")
            + v(m, "accDepr.movements");
        let jahr: Betrag = ["regular", "extraordinary", "impairment", "EStG7g_2", "EStG6b_3", "misc"]
            .iter()
            .map(|a| v(m, &format!("accDepr.DeprPeriod.{a}")))
            .sum();
        gleich(befunde, "gross", v(m, "gross"), gross);
        gleich(befunde, "accDepr.DeprPeriod", v(m, "accDepr.DeprPeriod"), jahr);
        gleich(befunde, "accDepr", v(m, "accDepr"), abschr);
        gleich(
            befunde,
            "all",
            v(m, "all"),
            v(m, "gross") - v(m, "accDepr") + v(m, "revaluation"),
        );
        if let Some(Some(vor)) = m.get("all_Prev_period") {
            gleich(
                befunde,
                "all_Prev_period",
                *vor,
                v(m, "grossCost.beginning") - v(m, "accDepr.beginning"),
            );
        }
        // The book value ties to the position of the Bilanz where it has a value.
        if let Some(bil) = b(z) {
            gleich(befunde, "all", v(m, "all"), bil);
        }
        // Each row has its parent row, whose columns are the sums of its rows.
        if z != WURZEL {
            let eltern = z.rsplit_once('.').map_or(WURZEL, |x| x.0);
            if !zeilen.contains_key(eltern) {
                befunde.insert(format!("Zeile {z}: Oberzeile {eltern} fehlt"));
            }
        }
    }
    for (p, o) in &zeilen {
        let kinder: Vec<&BTreeMap<String, Option<Betrag>>> = zeilen
            .iter()
            .filter(|(z, _)| z.rsplit_once('.').is_some_and(|x| x.0 == p.as_str()))
            .map(|x| x.1)
            .collect();
        if kinder.is_empty() {
            continue;
        }
        let spalten: BTreeSet<&String> = kinder.iter().flat_map(|m| m.keys()).chain(o.keys()).collect();
        for k in spalten {
            let s: Betrag = kinder.iter().map(|m| v(m, k)).sum();
            if v(o, k) != s {
                befunde.insert(format!(
                    "Zeile {p}, Spalte {k}: {} ungleich Summe der Unterzeilen {s}",
                    v(o, k)
                ));
            }
        }
    }
}
