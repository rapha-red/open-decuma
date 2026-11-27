//! The file for the Unternehmensregister (kb verwaltung/offenlegung-feststellung-transparenzregister.md,
//! "Inhalt und Format der Datei für das Unternehmensregister"): what a small or Kleinst GmbH files,
//! the proposal Hinterlegung or Veröffentlichung, and the XBRL instance after the HGB taxonomy 6.9 of
//! XBRL Deutschland behind one writer. The product never transmits: the person uploads with an own
//! access and records the day (jahresabschluss.record_disclosure).
//!
//! Protective default of the kb: while the file is not checked against the taxonomy AND the
//! footnote rules of the platform (whose XHTML schema is available only after activation), the
//! product offers the documents as PDF, never the XBRL file. The writer and its Arelle check (local
//! oracle run, scripts/orakel/offenlegung-pruefen.sh) exist so that the switch is one decision.

use std::fmt::Write;

use chrono::NaiveDate;
use decuma_core::Betrag;
use serde::Serialize;

const GCD: &str = "http://www.xbrl.de/taxonomies/de-gcd-2025-04-01";
const GAAP: &str = "http://www.xbrl.de/taxonomies/de-gaap-ci-2025-04-01";
pub const SCHEMA_GCD: &str = "http://www.xbrl.de/taxonomies/de-gcd-2025-04-01/de-gcd-2025-04-01-shell.xsd";
/// The shell of the HGB taxonomy for a small company and the one with the reliefs of the MicroBilG.
pub const SCHEMA_KLEIN: &str = "http://www.xbrl.de/taxonomies/de-gaap-ci-2025-04-01/de-gaap-ci-2025-04-01-shell.xsd";
pub const SCHEMA_KLEINST: &str =
    "http://www.xbrl.de/taxonomies/de-gaap-ci-2025-04-01/de-gaap-ci-2025-04-01-shell-microbilg.xsd";

/// What the file holds and leaves out, and the proposed way.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "OffenlegungUmfang")]
pub struct Umfang {
    pub bestandteile: Vec<String>,
    pub nicht_enthalten: Vec<String>,
    /// veroeffentlichung or hinterlegung (the way of jahresabschluss.record_disclosure).
    pub vorschlag: String,
    /// Hinterlegung needs the declaration of § 326 Abs. 2 Satz 2 HGB, which the person confirms.
    pub erklaerung_zu_den_merkmalen: bool,
}

/// `kleinst_an_beiden_stichtagen`: the size class Kleinst holds on both Stichtage of § 267 Abs. 4
/// HGB as the books show; None when the books cannot tell (the first year in the product).
pub fn umfang(groessenklasse: &str, kleinst_an_beiden_stichtagen: Option<bool>) -> Option<Umfang> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let kopf = ["Firma, Sitz, Registergericht, Registernummer", "Datum der Feststellung"];
    match groessenklasse {
        "klein" => Some(Umfang {
            bestandteile: s(&[
                kopf[0],
                kopf[1],
                "Bilanz mit Buchstaben und römischen Zahlen",
                "Anhang ohne die Angaben zur Gewinn- und Verlustrechnung",
            ]),
            nicht_enthalten: s(&[
                "Gewinn- und Verlustrechnung",
                "Ergebnisverwendungsbeschluss",
                "Lagebericht",
            ]),
            vorschlag: "veroeffentlichung".into(),
            erklaerung_zu_den_merkmalen: false,
        }),
        "kleinst" => {
            let hinterlegen = kleinst_an_beiden_stichtagen == Some(true);
            Some(Umfang {
                bestandteile: s(&[
                    kopf[0],
                    kopf[1],
                    "Bilanz mit Buchstaben",
                    "Angaben unter der Bilanz (§ 268 Abs. 7, § 285 Nr. 9 Buchst. c HGB)",
                ]),
                nicht_enthalten: s(&["Gewinn- und Verlustrechnung", "Anhang", "Ergebnisverwendungsbeschluss"]),
                vorschlag: if hinterlegen {
                    "hinterlegung"
                } else {
                    "veroeffentlichung"
                }
                .into(),
                erklaerung_zu_den_merkmalen: hinterlegen,
            })
        }
        _ => None,
    }
}

/// What the instance states.
pub struct Datei<'a> {
    pub firma: &'a str,
    pub sitz: &'a str,
    pub registergericht: &'a str,
    pub registernummer: &'a str,
    /// GMBH or UG.
    pub rechtsform: &'a str,
    pub kleinst: bool,
    pub beginn: NaiveDate,
    pub ende: NaiveDate,
    pub feststellung_am: NaiveDate,
    /// The Bilanz as drawn up: concept of de-gaap-ci, amount on the Stichtag, amount of the
    /// previous year where one was drawn up.
    pub bilanz: &'a [(String, Betrag, Option<Betrag>)],
    /// Small company: the Anhang without the Angaben on the GuV (§ 326 Abs. 1 Satz 2 HGB) as
    /// (heading, text) in the order of the Anhang; each part one XBRL footnote on the Bilanzsumme,
    /// paragraphs split at blank lines. Left out for a Kleinst company.
    pub anhang: &'a [(String, String)],
    /// Kleinst company without Anhang: the Angaben unter der Bilanz (§ 264 Abs. 1 Satz 5 HGB).
    pub unter_der_bilanz: Option<UnterDerBilanz<'a>>,
}

/// The Angaben unter der Bilanz of a Kleinst company (kb jahresabschluss/anhang-kleine-
/// kapitalgesellschaft.md, "Kleinstkapitalgesellschaft: Angaben unter der Bilanz statt Anhang").
pub struct UnterDerBilanz<'a> {
    /// Haftungsverhältnisse (§ 268 Abs. 7, § 251 HGB) on the Stichtag and the previous one; 0 is
    /// the Fehlanzeige.
    pub haftungsverhaeltnisse: (Betrag, Option<Betrag>),
    /// Vorschüsse und Kredite an Organmitglieder (§ 285 Nr. 9 Buchst. c HGB) as worded.
    pub organkredite: Option<&'a str>,
    /// Further Angaben unter der Bilanz (§ 253 Abs. 6 Satz 3, § 264 Abs. 2 Satz 4 HGB).
    pub weitere: Option<&'a str>,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The XBRL instance (XBRL 2.1, HGB taxonomy 6.9): the one writer of the format, golden file
/// tests/cases/golden/offenlegung-*.xml. No GuV, no Ergebnisverwendung. The footnotes are plain
/// XHTML paragraphs; the platform's own footnote schema is not checked (kb open point).
pub fn instanz(d: &Datei) -> String {
    let mut x = String::new();
    let w = &mut x;
    let vorjahr = d.bilanz.iter().any(|b| b.2.is_some());
    let _ = writeln!(w, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        w,
        r#"<xbrli:xbrl xmlns:xbrli="http://www.xbrl.org/2003/instance" xmlns:link="http://www.xbrl.org/2003/linkbase" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:iso4217="http://www.xbrl.org/2003/iso4217" xmlns:xhtml="http://www.w3.org/1999/xhtml" xmlns:de-gcd="{GCD}" xmlns:de-gaap-ci="{GAAP}">"#
    );
    for s in [SCHEMA_GCD, if d.kleinst { SCHEMA_KLEINST } else { SCHEMA_KLEIN }] {
        let _ = writeln!(w, r#"  <link:schemaRef xlink:type="simple" xlink:href="{s}"/>"#);
    }
    let entity = format!(
        r#"<xbrli:entity><xbrli:identifier scheme="http://www.handelsregister.de">{}</xbrli:identifier></xbrli:entity>"#,
        esc(d.registernummer)
    );
    let _ = writeln!(
        w,
        r#"  <xbrli:context id="D-AKTJAHR">{entity}<xbrli:period><xbrli:startDate>{}</xbrli:startDate><xbrli:endDate>{}</xbrli:endDate></xbrli:period></xbrli:context>"#,
        d.beginn, d.ende
    );
    let _ = writeln!(
        w,
        r#"  <xbrli:context id="I-AKTJAHR">{entity}<xbrli:period><xbrli:instant>{}</xbrli:instant></xbrli:period></xbrli:context>"#,
        d.ende
    );
    let vj_ende = d.beginn.pred_opt().unwrap_or(d.beginn);
    if vorjahr {
        let _ = writeln!(
            w,
            r#"  <xbrli:context id="I-VORJAHR">{entity}<xbrli:period><xbrli:instant>{vj_ende}</xbrli:instant></xbrli:period></xbrli:context>"#
        );
    }
    let _ = writeln!(
        w,
        r#"  <xbrli:unit id="EUR"><xbrli:measure>iso4217:EUR</xbrli:measure></xbrli:unit>"#
    );
    let wahl = |w: &mut String, tupel: &str, kinder: &[&str]| {
        let _ = write!(w, "  <de-gcd:{tupel}>");
        for k in kinder {
            let _ = write!(w, r#"<de-gcd:{tupel}.{k} contextRef="D-AKTJAHR"/>"#);
        }
        let _ = writeln!(w, "</de-gcd:{tupel}>");
    };
    let wert = |w: &mut String, n: &str, v: &str| {
        let _ = writeln!(w, r#"  <de-gcd:{n} contextRef="D-AKTJAHR">{}</de-gcd:{n}>"#, esc(v));
    };
    wahl(w, "genInfo.report.id.reportStatus", &["reportStatus.E"]);
    wert(
        w,
        "genInfo.report.id.reportStatus.reportStatus.dateofapproval",
        &d.feststellung_am.to_string(),
    );
    let unter = d.unter_der_bilanz.as_ref().filter(|_| d.kleinst);
    let anhang = if d.kleinst { &[][..] } else { d.anhang };
    wahl(
        w,
        "genInfo.report.id.reportElement",
        if unter.is_some() {
            &["reportElements.B", "reportElements.H"]
        } else {
            &["reportElements.B"]
        },
    );
    wahl(w, "genInfo.report.id.statementType", &["statementType.E"]);
    wahl(w, "genInfo.report.id.accountingStandard", &["accountingStandard.HGBM"]);
    wert(w, "genInfo.report.period.fiscalYearBegin", &d.beginn.to_string());
    wert(w, "genInfo.report.period.fiscalYearEnd", &d.ende.to_string());
    wert(w, "genInfo.report.period.balSheetClosingDate", &d.ende.to_string());
    if vorjahr {
        wert(
            w,
            "genInfo.report.period.balSheetClosingDatePreviousYear",
            &vj_ende.to_string(),
        );
    }
    wert(w, "genInfo.company.id.name", d.firma);
    wahl(
        w,
        "genInfo.company.id.legalStatus",
        &[&format!("legalStatus.{}", d.rechtsform)],
    );
    let _ = writeln!(
        w,
        r#"  <de-gcd:genInfo.company.id.idNo><de-gcd:genInfo.company.id.idNo.type.companyId.HRN contextRef="D-AKTJAHR">{}</de-gcd:genInfo.company.id.idNo.type.companyId.HRN></de-gcd:genInfo.company.id.idNo>"#,
        esc(d.registernummer)
    );
    wert(w, "genInfo.company.id.location.city", d.sitz);
    wert(w, "genInfo.company.id.Incorporation.court", d.registergericht);
    let betrag = |w: &mut String, n: &str, c: &str, x: Betrag, id: &str| {
        let _ = writeln!(
            w,
            r#"  <de-gaap-ci:{n}{id} contextRef="{c}" unitRef="EUR" decimals="2">{:.2}</de-gaap-ci:{n}>"#,
            x.round_dp(2)
        );
    };
    for (n, b, v) in d.bilanz {
        let id = if n == "bs.ass" && !anhang.is_empty() {
            r#" id="F-BILANZSUMME""#
        } else {
            ""
        };
        betrag(w, n, "I-AKTJAHR", *b, id);
        if let Some(v) = v {
            betrag(w, n, "I-VORJAHR", *v, "");
        }
    }
    if let Some(u) = unter {
        betrag(w, "bs.contingLiab", "I-AKTJAHR", u.haftungsverhaeltnisse.0, "");
        if let Some(v) = u.haftungsverhaeltnisse.1.filter(|_| vorjahr) {
            betrag(w, "bs.contingLiab", "I-VORJAHR", v, "");
        }
        for (n, t) in [
            ("nt.relationships.creditsToMembers", u.organkredite),
            ("ntmi.other", u.weitere),
        ] {
            if let Some(t) = t.map(str::trim).filter(|t| !t.is_empty()) {
                let _ = writeln!(
                    w,
                    r#"  <de-gaap-ci:{n} contextRef="D-AKTJAHR">{}</de-gaap-ci:{n}>"#,
                    esc(t)
                );
            }
        }
    }
    if !anhang.is_empty() {
        let _ = writeln!(
            w,
            r#"  <link:footnoteLink xlink:type="extended" xlink:role="http://www.xbrl.org/2003/role/link">"#
        );
        let _ = writeln!(
            w,
            r##"    <link:loc xlink:type="locator" xlink:href="#F-BILANZSUMME" xlink:label="bilanzsumme"/>"##
        );
        for (i, (kopf, text)) in anhang.iter().enumerate() {
            let _ = write!(
                w,
                r#"    <link:footnote xlink:type="resource" xlink:label="anhang-{}" xlink:role="http://www.xbrl.org/2003/role/footnote" xml:lang="de"><xhtml:p>{}</xhtml:p>"#,
                i + 1,
                esc(kopf.trim())
            );
            for absatz in text.split("\n\n").map(str::trim).filter(|a| !a.is_empty()) {
                let _ = write!(w, "<xhtml:p>{}</xhtml:p>", esc(absatz));
            }
            let _ = writeln!(w, "</link:footnote>");
            let _ = writeln!(
                w,
                r#"    <link:footnoteArc xlink:type="arc" xlink:arcrole="http://www.xbrl.org/2003/arcrole/fact-footnote" xlink:from="bilanzsumme" xlink:to="anhang-{0}" order="{0}"/>"#,
                i + 1
            );
        }
        let _ = writeln!(w, "  </link:footnoteLink>");
    }
    let _ = writeln!(w, "</xbrli:xbrl>");
    x
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[schemars(rename = "OffenlegungVorschlagPayload")]
#[serde(deny_unknown_fields)]
pub struct VorschlagPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "OffenlegungVorschlag")]
pub struct Vorschlag {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub feststellung_am: NaiveDate,
    #[serde(flatten)]
    pub umfang: Umfang,
    /// pdf: the documents to upload. The XBRL file is not offered while it is not checked against
    /// every rule of the platform.
    pub format: String,
    pub hinweis: String,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

pub struct VorschlagLesen;

impl decuma_commands::Command for VorschlagLesen {
    const NAME: &'static str = "disclosure.proposal";
    const DESCRIPTION: &'static str = "What a small or Kleinst GmbH files with the Unternehmensregister for a festgestellt Jahresabschluss: the parts and what stays out (no GuV, no Ergebnisverwendung), the proposed way (Hinterlegung for a Kleinst company whose class holds on both Stichtage, else Veröffentlichung) and the format to upload. Decuma never transmits: the person uploads and records the day with jahresabschluss.record_disclosure.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = VorschlagPayload;
    type Output = Vorschlag;
    async fn handle(p: VorschlagPayload, ctx: &mut decuma_commands::Ctx) -> Result<Vorschlag, decuma_commands::Error> {
        use decuma_abschluss::befehle::stand;
        use decuma_abschluss::groesse::Klasse;
        let s = stand(ctx, p.jahr).await?.ok_or_else(|| {
            crate::validation(
                "no Jahresabschluss for this year",
                "Für dieses Jahr gibt es keinen Jahresabschluss.",
            )
        })?;
        crate::offenlegung::offenlegung_pruefen(s.festgestellt_am.is_some())?;
        let klasse = match s.groessenklasse {
            Some(Klasse::Kleinst) => "kleinst",
            Some(Klasse::Klein) => "klein",
            _ => {
                return Err(decuma_commands::Error::new(
                    decuma_commands::Code::NotAllowed,
                    "the disclosure of a medium-sized or large company is not covered",
                )
                .de("Die Offenlegung einer mittelgroßen oder großen Gesellschaft deckt Decuma nicht ab.")
                .next("Prepare it outside Decuma and record the day with jahresabschluss.record_disclosure.")
                .next_de("Außerhalb von Decuma vorbereiten und den Tag danach festhalten"));
            }
        };
        let vorjahr = stand(ctx, p.jahr - 1).await?.and_then(|v| v.groessenklasse);
        let beide = (klasse == "kleinst")
            .then_some(())
            .and(vorjahr.map(|v| v == Klasse::Kleinst));
        let umfang = umfang(klasse, beide).ok_or_else(|| crate::validation("no size class", "Keine Größenklasse."))?;
        let sp = ctx.sprache;
        Ok(Vorschlag {
            jahr: p.jahr,
            feststellung_am: s.festgestellt_am.unwrap_or(s.stichtag),
            format: "pdf".into(),
            hinweis: sp
                .pick(
                    "Upload the documents as PDF; the platform converts them into its format for a fee.",
                    "Lade die Unterlagen als PDF hoch; die Plattform wandelt sie gegen ein Entgelt in ihr Format um.",
                )
                .into(),
            naechster_schritt: sp
                .pick(
                    if umfang.vorschlag == "hinterlegung" {
                        "Export the Bilanz as PDF (jahresabschluss.get with format pdf), upload it on the Publikations-Plattform with your own access, choose Hinterlegen with the declaration on the size marks, then record the day."
                    } else {
                        "Export the documents as PDF (jahresabschluss.get with format pdf), upload them on the Publikations-Plattform with your own access, choose Veröffentlichen, then record the day."
                    },
                    if umfang.vorschlag == "hinterlegung" {
                        "Bilanz als PDF ausgeben, mit deinem eigenen Zugang auf der Publikations-Plattform hochladen, Hinterlegen mit der Erklärung zu den Merkmalen wählen, dann den Tag festhalten"
                    } else {
                        "Unterlagen als PDF ausgeben, mit deinem eigenen Zugang auf der Publikations-Plattform hochladen, Veröffentlichen wählen, dann den Tag festhalten"
                    },
                )
                .into(),
            umfang,
        })
    }
}
