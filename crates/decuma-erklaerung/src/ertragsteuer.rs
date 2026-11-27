//! The calculation schemes of the Körperschaftsteuer- and Gewerbesteuererklärung (kb
//! jahresabschluss/koerperschaftsteuer-erklaerung.md, "Rechenweg nach R 7.1 Abs. 1 KStR 2022";
//! jahresabschluss/gewerbesteuer-erklaerung.md, "Rechenweg"), top to bottom from the
//! Jahresüberschuss to the tax. Every line carries its norm and its origin: computed from the books,
//! an Angabe of the person, or a flag (a question of judgement the product never decides). The
//! Gewerbesteuer starts from the Summe der Einkünfte of the Körperschaftsteuer (R 7.1 Nr. 31, before
//! donations and loss deduction, R 7.1 Abs. 4 GewStR 2009); nothing is circular because neither tax
//! is deductible (§ 10 Nr. 2 KStG, § 4 Abs. 5b EStG). Rates and rounding: decuma_abschluss::steuern.

use decuma_abschluss::steuern::{self, Finanzierungsentgelte, Saetze, mindestabzug};
use decuma_core::Betrag;
use serde::Serialize;
use serde_json::Value;

/// The rules of the schemes of one year (rule data `abschluss` `erklaerung`).
#[derive(Clone, Debug)]
pub struct Regeln {
    pub saetze: Saetze,
    pub mindest_sockel: Betrag,
    /// None: the rate of the year is not in the rule data; a deduction above the base is refused.
    pub mindest_prozent: Option<Betrag>,
    pub ruecktrag: Betrag,
    pub gewerbeverlust_sockel: Betrag,
    pub gewerbeverlust_prozent: Betrag,
    pub bewirtung: Betrag,
    pub aufsichtsrat: Betrag,
    pub quote_kst: Betrag,
    pub quote_gewst: Betrag,
    pub nicht_abziehbar_8b: Betrag,
    pub zuwendungen_prozent: Betrag,
    pub zuwendungen_promille: Betrag,
}

fn feld(e: &[Value], s: &str, k: &str) -> Option<Betrag> {
    e.iter().find(|e| e["schluessel"] == s)?[k].as_str()?.parse().ok()
}

impl Regeln {
    /// From the rates of the year (`ertragsteuern`) and the entries of `erklaerung` valid for it;
    /// a year without both versions has no scheme (refused for that Meldungsart).
    pub fn aus(saetze: Saetze, e: &[Value]) -> Option<Self> {
        let p = |s, k| feld(e, s, k);
        Some(Regeln {
            mindest_sockel: saetze.verlustabzug.sockel,
            mindest_prozent: Some(saetze.verlustabzug.prozent),
            ruecktrag: p("verlustruecktrag", "betrag")?,
            gewerbeverlust_sockel: saetze.gewerbeverlust.sockel,
            gewerbeverlust_prozent: saetze.gewerbeverlust.prozent,
            saetze,
            bewirtung: p("nicht_abziehbar", "bewirtung")?,
            aufsichtsrat: p("nicht_abziehbar", "aufsichtsrat")?,
            quote_kst: p("beteiligung", "quote_koerperschaftsteuer")?,
            quote_gewst: p("beteiligung", "quote_gewerbesteuer")?,
            nicht_abziehbar_8b: p("beteiligung", "nicht_abziehbar")?,
            zuwendungen_prozent: p("zuwendungen", "prozent_einkommen")?,
            zuwendungen_promille: p("zuwendungen", "promille_umsaetze_und_loehne")?,
        })
    }
}

/// Where the value of a line comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErtragsteuerHerkunft")]
#[serde(rename_all = "snake_case")]
pub enum Herkunft {
    /// From the Journal (the Konten are named on the line).
    Berechnet,
    /// A fact only the Mandant knows.
    Angabe,
    /// A question of judgement: triggers shown, never computed; the person may state an amount.
    Markierung,
    /// A sum or step of the scheme.
    Rechenschritt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErtragsteuerZeile")]
pub struct Zeile {
    pub schluessel: &'static str,
    /// The number of the step in R 7.1 Abs. 1 KStR 2022 (Körperschaftsteuer) or in the Rechenweg.
    pub nr: Option<u8>,
    pub norm: &'static str,
    #[serde(rename = "origin")]
    pub herkunft: Herkunft,
    /// None: the line does not apply ("entfällt").
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
}

/// A question of judgement with what triggered it and, where the result depends on it, the
/// results of each reading.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErtragsteuerMarkierung")]
pub struct Markierung {
    pub schluessel: &'static str,
    pub norm: &'static str,
    #[serde(rename = "trigger")]
    pub ausloeser: Vec<String>,
    /// (reading, amount of the line under it).
    pub varianten: Vec<(&'static str, Betrag)>,
}

/// A required Angabe that is missing: the line is a Rückfrage and blocks the Freigabe.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErtragsteuerRueckfrage")]
pub struct Rueckfrage {
    pub schluessel: &'static str,
    pub norm: &'static str,
    /// For a shareholding: its index in the input.
    pub index: Option<usize>,
}

/// One shareholding with its dividend of the year.
#[derive(Clone, Debug, Default)]
pub struct Beteiligung {
    pub dividende: Betrag,
    /// Percent held directly at the beginning of the calendar year (§ 8b Abs. 4 KStG; an acquisition
    /// of at least 10 percent in the year counts as at its beginning, Satz 6). None: asked.
    pub quote_kalenderjahr: Option<Betrag>,
    /// Percent at the beginning of the Erhebungszeitraum (§ 9 Nr. 2a GewStG has no such fiction).
    pub quote_erhebungszeitraum: Option<Betrag>,
    /// Acquired in the year with a distribution in the same year: flagged.
    pub erwerb_im_jahr: bool,
    /// Withheld Kapitalertragsteuer and its Solidaritätszuschlag, credited only with a certificate.
    pub kapitalertragsteuer: Betrag,
    pub solidaritaetszuschlag: Betrag,
    pub bescheinigung: bool,
}

/// What the Körperschaftsteuer scheme reads. Booked amounts come from the Konten of the Journal;
/// the rest are Angaben.
#[derive(Clone, Debug, Default)]
pub struct Eingaben {
    pub jahresueberschuss: Betrag,
    /// Income taxes booked as expense in the year (Vorauszahlungen and provisions).
    pub koerperschaftsteuer: Betrag,
    pub solidaritaetszuschlag: Betrag,
    pub gewerbesteuer: Betrag,
    /// The non-deductible Nebenleistungen on their own Konten (to the Körperschaftsteuer, the
    /// Solidaritätszuschlag, the Kapitalertragsteuer and the Gewerbesteuer) less the refunded
    /// Nachzahlungszinsen (`ertrag_befehle::nebenleistungen`); Anlage GK Zeile 88.
    pub nebenleistungen: Betrag,
    /// Bewirtung on its own Konto (30 percent not deductible).
    pub bewirtung: Betrag,
    /// Gifts above the limit on their own Konto (in full).
    pub geschenke: Betrag,
    pub aufsichtsrat: Betrag,
    /// Donations booked (with Zuwendungsbestätigung).
    pub zuwendungen: Betrag,
    pub umsaetze: Betrag,
    pub loehne: Betrag,
    pub beteiligungen: Vec<Beteiligung>,
    /// Angaben: Investitionsabzugsbeträge deducted in the year (§ 7g Abs. 1 EStG) and added back in
    /// the year of acquisition (§ 7g Abs. 2 Satz 1 EStG), both as positive amounts; Einlagen of the
    /// year, other tax-free income, the person's own amount on the flag of a verdeckte
    /// Gewinnausschüttung.
    pub investitionsabzug_deducted: Betrag,
    pub investitionsabzug_added_back: Betrag,
    pub einlagen: Betrag,
    pub steuerfrei: Betrag,
    pub vga: Betrag,
    /// From the last assessment notice; None: asked.
    pub verlustvortrag: Option<Betrag>,
    pub zuwendungsvortrag: Betrag,
    /// The Gesamtbetrag der Einkünfte of the previous year (for a carry-back).
    pub gesamtbetrag_vorjahr: Option<Betrag>,
    /// The same of the second previous year, which takes the rest (§ 10d Abs. 1 Satz 2 EStG).
    pub gesamtbetrag_vorvorjahr: Option<Betrag>,
    /// The person's answer to the Rückfrage `verlustruecktrag_hoechstbetrag`: the carry-back into
    /// the second previous year, between the results of both readings.
    pub ruecktrag_vorvorjahr: Option<Betrag>,
    pub verzicht_ruecktrag: bool,
    /// Triggers of a verdeckte Gewinnausschüttung found in Buchungen with Gesellschafter, managing
    /// directors and related persons (text with the Buchung).
    pub vga_ausloeser: Vec<String>,
    /// Shares transferred in the year (asked once per year; §§ 8c, 8d KStG).
    pub anteilsuebertragung: bool,
    pub vorauszahlungen_kst: Betrag,
    pub vorauszahlungen_soli: Betrag,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Steuer {
    pub koerperschaftsteuer: Betrag,
    pub solidaritaetszuschlag: Betrag,
    pub anrechnung_kapitalertragsteuer: Betrag,
    pub anrechnung_solidaritaetszuschlag: Betrag,
    /// Positive: to pay; negative: refund.
    pub abschluss_kst: Betrag,
    pub abschluss_soli: Betrag,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ErtragsteuerErgebnis")]
pub struct Ergebnis {
    #[serde(rename = "rows")]
    pub zeilen: Vec<Zeile>,
    #[serde(rename = "markers")]
    pub markierungen: Vec<Markierung>,
    #[serde(rename = "questions")]
    pub rueckfragen: Vec<Rueckfrage>,
    /// R 7.1 Nr. 31: the start of the Gewerbesteuer.
    pub summe_der_einkuenfte: Betrag,
    pub abziehbare_zuwendungen: Betrag,
    pub zuwendungsvortrag: Betrag,
    pub gesamtbetrag_der_einkuenfte: Betrag,
    pub verlustabzug: Betrag,
    pub ruecktrag: Betrag,
    /// Into the second previous year; zero while its Rückfrage is open.
    #[serde(rename = "ruecktrag_second_prior_year")]
    pub ruecktrag_vorvorjahr: Betrag,
    /// Carried to the next year as a proposal the person confirms against the notice.
    pub verlustvortrag: Betrag,
    pub einkommen: Betrag,
    /// None while a Rückfrage is open.
    pub steuer: Option<Steuer>,
}

fn z(s: &'static str, nr: u8, norm: &'static str, h: Herkunft, b: Betrag) -> Zeile {
    Zeile {
        schluessel: s,
        nr: Some(nr),
        norm,
        herkunft: h,
        betrag: Some(b),
    }
}

/// The share of a dividend that stays out of account (§ 8b Abs. 1 KStG), or None when the quota is
/// asked.
fn befreit(b: &Beteiligung, r: &Regeln) -> Option<bool> {
    Some(b.quote_kalenderjahr? >= r.quote_kst)
}

/// The Körperschaftsteuer scheme (R 7.1 Abs. 1 KStR 2022, the lines of a GmbH without foreign
/// income, Organschaft or partnership interests).
pub fn koerperschaftsteuer(e: &Eingaben, r: &Regeln) -> Ergebnis {
    use Herkunft::{Angabe, Berechnet, Rechenschritt};
    let mut zeilen = vec![z(
        "jahresueberschuss",
        1,
        "§ 60 Abs. 2 EStDV; § 5b Abs. 1 EStG",
        Berechnet,
        e.jahresueberschuss,
    )];
    let mut rueckfragen = vec![];
    let mut markierungen = vec![];
    if !e.investitionsabzug_deducted.is_zero() {
        zeilen.push(z(
            "investitionsabzug_deducted",
            9,
            "§ 7g Abs. 1 EStG",
            Angabe,
            -e.investitionsabzug_deducted,
        ));
    }
    if !e.investitionsabzug_added_back.is_zero() {
        zeilen.push(z(
            "investitionsabzug_added_back",
            9,
            "§ 7g Abs. 2 Satz 1 EStG",
            Angabe,
            e.investitionsabzug_added_back,
        ));
    }
    if !e.vga_ausloeser.is_empty() || !e.vga.is_zero() {
        markierungen.push(Markierung {
            schluessel: "verdeckte_gewinnausschuettung",
            norm: "§ 8 Abs. 3 Satz 2 KStG; R 8.5 KStR 2022",
            ausloeser: e.vga_ausloeser.clone(),
            varianten: vec![],
        });
        zeilen.push(z(
            "verdeckte_gewinnausschuettung",
            10,
            "§ 8 Abs. 3 Satz 2 KStG",
            Herkunft::Markierung,
            e.vga,
        ));
    }
    if !e.einlagen.is_zero() {
        zeilen.push(z("einlagen", 13, "§ 8 Abs. 3 Satz 3 bis 6 KStG", Angabe, -e.einlagen));
    }
    let bewirtung = (e.bewirtung * r.bewirtung).round_dp(2);
    let aufsichtsrat = (e.aufsichtsrat * r.aufsichtsrat).round_dp(2);
    for (s, norm, b) in [
        ("koerperschaftsteuer", "§ 10 Nr. 2 KStG", e.koerperschaftsteuer),
        ("solidaritaetszuschlag", "§ 10 Nr. 2 KStG", e.solidaritaetszuschlag),
        ("gewerbesteuer", "§ 4 Abs. 5b EStG", e.gewerbesteuer),
        ("bewirtung", "§ 4 Abs. 5 Satz 1 Nr. 2 EStG", bewirtung),
        ("geschenke", "§ 4 Abs. 5 Satz 1 Nr. 1 EStG", e.geschenke),
        ("aufsichtsrat", "§ 10 Nr. 4 KStG", aufsichtsrat),
    ] {
        zeilen.push(z(s, 14, norm, Berechnet, b));
    }
    if !e.nebenleistungen.is_zero() {
        zeilen.push(z(
            "nebenleistungen_konten",
            14,
            "§ 10 Nr. 2 KStG; § 4 Abs. 5b EStG; R 10.1 Abs. 2 KStR 2022",
            Berechnet,
            e.nebenleistungen,
        ));
    }
    zeilen.push(z("zuwendungen", 15, "§ 9 Abs. 1 Nr. 2 KStG", Berechnet, e.zuwendungen));
    if !e.steuerfrei.is_zero() {
        zeilen.push(z("steuerfreie_einnahmen", 16, "Einzelgesetze", Angabe, -e.steuerfrei));
    }
    // § 8b KStG: each dividend with the quota at the beginning of the calendar year.
    let mut kuerzung_8b = Betrag::ZERO;
    let mut anrechnung = (Betrag::ZERO, Betrag::ZERO);
    for (i, b) in e.beteiligungen.iter().enumerate() {
        match befreit(b, r) {
            None => rueckfragen.push(Rueckfrage {
                schluessel: "beteiligungsquote",
                norm: "§ 8b Abs. 1, 4 und 5 KStG",
                index: Some(i),
            }),
            Some(true) => kuerzung_8b += b.dividende * (Betrag::ONE - r.nicht_abziehbar_8b),
            Some(false) => {}
        }
        if b.bescheinigung {
            anrechnung.0 += b.kapitalertragsteuer;
            anrechnung.1 += b.solidaritaetszuschlag;
        } else if !b.kapitalertragsteuer.is_zero() {
            rueckfragen.push(Rueckfrage {
                schluessel: "steuerbescheinigung",
                norm: "§ 36 Abs. 2 Nr. 2 EStG; § 45a EStG",
                index: Some(i),
            });
        }
    }
    if !e.beteiligungen.is_empty() {
        let dividenden: Betrag = e
            .beteiligungen
            .iter()
            .filter(|b| befreit(b, r) == Some(true))
            .map(|b| b.dividende)
            .sum();
        zeilen.push(z("dividenden_8b_abs_1", 20, "§ 8b Abs. 1 KStG", Berechnet, -dividenden));
        zeilen.push(z(
            "nicht_abziehbar_8b_abs_5",
            20,
            "§ 8b Abs. 5 KStG",
            Rechenschritt,
            dividenden - kuerzung_8b,
        ));
    }
    let summe = e.jahresueberschuss - e.investitionsabzug_deducted + e.investitionsabzug_added_back + e.vga
        - e.einlagen
        - e.steuerfrei
        + e.koerperschaftsteuer
        + e.solidaritaetszuschlag
        + e.gewerbesteuer
        + e.nebenleistungen
        + bewirtung
        + e.geschenke
        + aufsichtsrat
        + e.zuwendungen
        - kuerzung_8b;
    zeilen.push(z(
        "summe_der_einkuenfte",
        31,
        "R 7.1 Abs. 1 KStR 2022",
        Rechenschritt,
        summe,
    ));
    // Donations: all added back (Nr. 15), the deductible part taken off (Nr. 32), the rest carried
    // forward (§ 9 Abs. 1 Nr. 2 Satz 9 KStG).
    let hoechst = (summe * r.zuwendungen_prozent / Betrag::ONE_HUNDRED)
        .max((e.umsaetze + e.loehne) * r.zuwendungen_promille / Betrag::ONE_THOUSAND)
        .max(Betrag::ZERO);
    let pool = e.zuwendungen + e.zuwendungsvortrag;
    let abziehbar = pool.min(hoechst).round_dp(2);
    zeilen.push(z(
        "abziehbare_zuwendungen",
        32,
        "§ 9 Abs. 1 Nr. 2 KStG",
        Rechenschritt,
        -abziehbar,
    ));
    let gesamt = summe - abziehbar;
    zeilen.push(z(
        "gesamtbetrag_der_einkuenfte",
        40,
        "§ 10d EStG",
        Rechenschritt,
        gesamt,
    ));
    if e.anteilsuebertragung && e.verlustvortrag.is_some_and(|v| v > Betrag::ZERO) {
        let v = e.verlustvortrag.unwrap_or_default();
        markierungen.push(Markierung {
            schluessel: "anteilsuebertragung",
            norm: "§§ 8c, 8d KStG; § 10a Satz 10 GewStG",
            ausloeser: vec![],
            varianten: vec![
                ("vortrag_bleibt", v.min(gesamt.max(Betrag::ZERO))),
                ("vortrag_entfaellt", Betrag::ZERO),
            ],
        });
    }
    let (mut abzug, mut ruecktrag, mut rest) = (Betrag::ZERO, Betrag::ZERO, Betrag::ZERO);
    let mut ruecktrag2 = Betrag::ZERO;
    let mut blockiert = !rueckfragen.is_empty();
    match e.verlustvortrag {
        None => {
            rueckfragen.push(Rueckfrage {
                schluessel: "verlustvortrag",
                norm: "§ 10d Abs. 4 EStG",
                index: None,
            });
            blockiert = true;
        }
        Some(v) if gesamt < Betrag::ZERO => {
            // Carry-back without an application, only waived in full (§ 10d Abs. 1 EStG).
            let verlust = -gesamt;
            let positiv = |x: Option<Betrag>| x.unwrap_or_default().max(Betrag::ZERO);
            // An unknown Gesamtbetrag of a previous year caps the carry-back: asked, never zero
            // (gate D-262).
            let mut frag = |schluessel| {
                rueckfragen.push(Rueckfrage {
                    schluessel,
                    norm: "§ 10d Abs. 1 EStG",
                    index: None,
                });
            };
            if !e.verzicht_ruecktrag && e.gesamtbetrag_vorjahr.is_none() {
                frag("gesamtbetrag_vorjahr");
                blockiert = true;
            } else if !e.verzicht_ruecktrag {
                ruecktrag = verlust.min(r.ruecktrag).min(positiv(e.gesamtbetrag_vorjahr));
                if e.gesamtbetrag_vorvorjahr.is_none() && verlust > ruecktrag {
                    frag("gesamtbetrag_second_prior_year");
                    blockiert = true;
                }
                // The rest goes into the second previous year (Satz 2). Whether the Höchstbetrag
                // holds for both years together or again for the second is open (kb
                // koerperschaftsteuer-erklaerung.md, Offene Punkte; gate D-262): equal results
                // are computed, different ones asked (ja-steuer-054, -055).
                let zweites = (verlust - ruecktrag).min(positiv(e.gesamtbetrag_vorvorjahr));
                let (insgesamt, je_jahr) = (zweites.min(r.ruecktrag - ruecktrag), zweites.min(r.ruecktrag));
                ruecktrag2 = match e.ruecktrag_vorvorjahr {
                    _ if insgesamt == je_jahr => insgesamt,
                    Some(x) if insgesamt <= x && x <= je_jahr => x,
                    _ => {
                        markierungen.push(Markierung {
                            schluessel: "verlustruecktrag_hoechstbetrag",
                            norm: "§ 10d Abs. 1 Satz 1 und 2 EStG",
                            ausloeser: vec![],
                            varianten: vec![
                                ("hoechstbetrag_insgesamt", insgesamt),
                                ("hoechstbetrag_je_jahr", je_jahr),
                            ],
                        });
                        rueckfragen.push(Rueckfrage {
                            schluessel: "verlustruecktrag_hoechstbetrag",
                            norm: "§ 10d Abs. 1 Satz 1 und 2 EStG",
                            index: None,
                        });
                        blockiert = true;
                        Betrag::ZERO
                    }
                };
            }
            rest = v + verlust - ruecktrag - ruecktrag2;
        }
        Some(v) => match mindestabzug(v, gesamt, r.mindest_sockel, r.mindest_prozent) {
            Some(a) => {
                abzug = a;
                rest = v - a;
            }
            None => {
                rueckfragen.push(Rueckfrage {
                    schluessel: "mindestbesteuerung",
                    norm: "§ 10d Abs. 2 Satz 1 EStG",
                    index: None,
                });
                blockiert = true;
            }
        },
    }
    zeilen.push(z("verlustabzug", 41, "§ 10d EStG; § 8d KStG", Angabe, -abzug));
    let einkommen = (gesamt - abzug).max(Betrag::ZERO);
    zeilen.push(z("einkommen", 42, "§ 8 Abs. 1 KStG", Rechenschritt, einkommen));
    zeilen.push(Zeile {
        schluessel: "freibetraege",
        nr: Some(43),
        norm: "§§ 24, 25 KStG",
        herkunft: Rechenschritt,
        betrag: None,
    });
    zeilen.push(z(
        "zu_versteuerndes_einkommen",
        45,
        "§ 7 Abs. 2 KStG",
        Rechenschritt,
        einkommen,
    ));
    let steuer = (!blockiert).then(|| {
        let (kst, soli) = steuern::koerperschaftsteuer(einkommen, &r.saetze);
        Steuer {
            koerperschaftsteuer: kst,
            solidaritaetszuschlag: soli,
            anrechnung_kapitalertragsteuer: anrechnung.0,
            anrechnung_solidaritaetszuschlag: anrechnung.1,
            abschluss_kst: kst - e.vorauszahlungen_kst - anrechnung.0,
            abschluss_soli: soli - e.vorauszahlungen_soli - anrechnung.1,
        }
    });
    Ergebnis {
        zeilen,
        markierungen,
        rueckfragen,
        summe_der_einkuenfte: summe,
        abziehbare_zuwendungen: abziehbar,
        zuwendungsvortrag: pool - abziehbar,
        gesamtbetrag_der_einkuenfte: gesamt,
        verlustabzug: abzug,
        ruecktrag,
        ruecktrag_vorvorjahr: ruecktrag2,
        verlustvortrag: rest,
        einkommen,
        steuer,
    }
}

/// What the Gewerbesteuer scheme reads besides the Summe der Einkünfte.
#[derive(Clone, Debug, Default)]
pub struct GewEingaben {
    /// R 7.1 Nr. 31 of the Körperschaftsteuer (§ 7 Satz 1 GewStG, R 7.1 Abs. 4 GewStR 2009).
    pub gewinn: Betrag,
    pub finanzierungsentgelte: Finanzierungsentgelte,
    /// Software, cloud and mixed contracts on flagged Konten: whether they are Rechte of § 8 Nr. 1
    /// Buchst. f is a question of judgement. None: not stated (changes nothing, both results shown).
    pub rechte_fraglich: Betrag,
    pub rechte_einordnung: Option<bool>,
    /// Deductible Säumniszuschläge to operating taxes (SKR04 7303, SKR03 2103): no Entgelte für
    /// Schulden (kb gewerbesteuer-erklaerung.md, "Steuerliche Nebenleistungen in Zeile 50"), left out
    /// of `finanzierungsentgelte`; a Rückfrage only when they would lift the sum of the
    /// Finanzierungsanteile over the Freibetrag (`saeumniszuschlaege_ueber_freibetrag`).
    pub saeumniszuschlaege: Betrag,
    pub beteiligungen: Vec<Beteiligung>,
    /// Grundsteuer booked for own Grundbesitz (§ 9 Nr. 1 Satz 1 GewStG).
    pub grundsteuer: Betrag,
    pub zuwendungen: Betrag,
    pub umsaetze: Betrag,
    pub loehne: Betrag,
    /// The Zuwendungsvortrag of the last Feststellungsbescheid zum Gewerbesteuermessbetrag (§ 9 Nr. 5
    /// Satz 13 GewStG with § 10d Abs. 4 EStG); its own amount beside the one of the Körperschaftsteuer.
    pub zuwendungsvortrag: Betrag,
    /// From the last Feststellungsbescheid; None: asked.
    pub fehlbetrag: Option<Betrag>,
    /// Percent; None: asked.
    pub hebesatz: Option<Betrag>,
    pub vorauszahlungen: Betrag,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct GewErgebnis {
    #[serde(rename = "rows")]
    pub zeilen: Vec<Zeile>,
    #[serde(rename = "markers")]
    pub markierungen: Vec<Markierung>,
    #[serde(rename = "questions")]
    pub rueckfragen: Vec<Rueckfrage>,
    pub summe_finanzierungsanteile: Betrag,
    pub hinzurechnung_8_nr_1: Betrag,
    pub hinzurechnung_8_nr_5: Betrag,
    pub kuerzungen: Betrag,
    /// § 9 Nr. 5 GewStG: the Kürzung of the year and the Zuwendungsvortrag left (no line; the
    /// Finanzamt computes them).
    pub kuerzung_zuwendungen: Betrag,
    pub verbleibender_zuwendungsvortrag: Betrag,
    pub massgebender_gewerbeertrag: Betrag,
    pub kuerzung_gewerbeverlust: Betrag,
    pub fehlbetrag: Betrag,
    pub gewerbeertrag: Betrag,
    pub steuermessbetrag: Betrag,
    /// None while a Rückfrage is open.
    pub steuer: Option<Betrag>,
    pub abschluss: Option<Betrag>,
}

/// § 9 Nr. 5 GewStG for a Körperschaft (kb gewerbesteuer-erklaerung.md, "Zuwendungen und
/// Zuwendungsvortrag", Rechnung 1 to 4): the two Höchstbeträge, 20 percent of the Gewinn of GewSt 1 A
/// Zeile 39 (none of a negative Gewinn) and 4 per mille of turnover and wages; the Kürzung is the
/// Zuwendungen of the year plus the Vortrag up to the higher one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zuwendungsabzug {
    pub hoechst_prozent: Betrag,
    pub hoechst_promille: Betrag,
    pub kuerzung: Betrag,
}

pub fn zuwendungsabzug(gewinn: Betrag, umsaetze_und_loehne: Betrag, summe: Betrag, r: &Regeln) -> Zuwendungsabzug {
    let hoechst_prozent = (gewinn.max(Betrag::ZERO) * r.zuwendungen_prozent / Betrag::ONE_HUNDRED).round_dp(2);
    let hoechst_promille = (umsaetze_und_loehne * r.zuwendungen_promille / Betrag::ONE_THOUSAND).round_dp(2);
    Zuwendungsabzug {
        hoechst_prozent,
        hoechst_promille,
        kuerzung: summe.min(hoechst_prozent.max(hoechst_promille)).max(Betrag::ZERO),
    }
}

/// The Gewerbesteuer scheme (kb "Rechenweg", Nr. 1 to 11).
/// Whether the deductible Säumniszuschläge decide if the sum of the Finanzierungsanteile exceeds the
/// Freibetrag (kb gewerbesteuer-erklaerung.md, "Steuerliche Nebenleistungen in Zeile 50", Schutzregel,
/// Gate D-262): without them at or below it, with them above it. Then GewSt 1 A Zeile 50 is asked.
pub fn saeumniszuschlaege_ueber_freibetrag(e: &GewEingaben, h: &steuern::Hinzurechnung) -> bool {
    let mit = Finanzierungsentgelte {
        zinsen: e.finanzierungsentgelte.zinsen + e.saeumniszuschlaege,
        ..e.finanzierungsentgelte.clone()
    };
    !e.saeumniszuschlaege.is_zero()
        && steuern::hinzurechnung(&e.finanzierungsentgelte, h).0 <= h.freibetrag
        && steuern::hinzurechnung(&mit, h).0 > h.freibetrag
}

pub fn gewerbesteuer(e: &GewEingaben, r: &Regeln) -> GewErgebnis {
    use Herkunft::{Angabe, Berechnet, Rechenschritt};
    let h = &r.saetze.hinzurechnung;
    let mut f = e.finanzierungsentgelte.clone();
    let mut markierungen = vec![];
    let mut rueckfragen = vec![];
    if !e.rechte_fraglich.is_zero() {
        let mit = Finanzierungsentgelte {
            rechte: f.rechte + e.rechte_fraglich,
            ..f.clone()
        };
        markierungen.push(Markierung {
            schluessel: "rechteueberlassung",
            norm: "§ 8 Nr. 1 Buchst. f GewStG",
            ausloeser: vec![],
            varianten: vec![
                ("als_rechte", steuern::hinzurechnung(&mit, h).1),
                ("nicht_als_rechte", steuern::hinzurechnung(&f, h).1),
            ],
        });
        if e.rechte_einordnung == Some(true) {
            f = mit;
        }
    }
    if saeumniszuschlaege_ueber_freibetrag(e, h) {
        rueckfragen.push(Rueckfrage {
            schluessel: "saeumniszuschlaege",
            norm: "§ 8 Nr. 1 Buchst. a GewStG",
            index: None,
        });
    }
    let (summe, nr1) = steuern::hinzurechnung(&f, h);
    let mut zeilen = vec![
        z(
            "gewinn",
            1,
            "§ 7 Satz 1 GewStG; R 7.1 Abs. 4 GewStR 2009",
            Rechenschritt,
            e.gewinn,
        ),
        z("summe_finanzierungsanteile", 2, "§ 8 Nr. 1 GewStG", Berechnet, summe),
        z("hinzurechnung_8_nr_1", 2, "§ 8 Nr. 1 GewStG", Rechenschritt, nr1),
    ];
    // Dividends: from 10 percent (KSt) but below 15 percent at the beginning of the
    // Erhebungszeitraum the exempt 95 percent are added back (§ 8 Nr. 5 GewStG); an acquisition in
    // the year is flagged (the reference dates differ).
    let mut nr5 = Betrag::ZERO;
    for (i, b) in e.beteiligungen.iter().enumerate() {
        if befreit(b, r) != Some(true) {
            continue;
        }
        let befreit = b.dividende * (Betrag::ONE - r.nicht_abziehbar_8b);
        if b.erwerb_im_jahr {
            markierungen.push(Markierung {
                schluessel: "beteiligungserwerb_im_jahr",
                norm: "§ 8b Abs. 4 Satz 6 KStG; § 9 Nr. 2a GewStG",
                ausloeser: vec![],
                varianten: vec![("hinzurechnung_8_nr_5", befreit), ("keine_hinzurechnung", Betrag::ZERO)],
            });
            continue;
        }
        match b.quote_erhebungszeitraum {
            None => rueckfragen.push(Rueckfrage {
                schluessel: "beteiligungsquote_erhebungszeitraum",
                norm: "§ 9 Nr. 2a GewStG",
                index: Some(i),
            }),
            Some(q) if q < r.quote_gewst => nr5 += befreit,
            Some(_) => {}
        }
    }
    if !e.beteiligungen.is_empty() {
        zeilen.push(z("hinzurechnung_8_nr_5", 2, "§ 8 Nr. 5 GewStG", Berechnet, nr5));
    }
    let vor_spenden = e.gewinn + nr1 + nr5 - e.grundsteuer;
    let za = zuwendungsabzug(e.gewinn, e.umsaetze + e.loehne, e.zuwendungen + e.zuwendungsvortrag, r);
    // A Kürzung that would make or raise a Fehlbetrag is not settled for the Gewerbesteuer (kb
    // gewerbesteuer-erklaerung.md, "Zuwendungen und Zuwendungsvortrag", Offene Punkte): neither
    // Kürzung nor Fehlbetrag, a Rückfrage (ja-steuer-052).
    let spenden = if !za.kuerzung.is_zero() && (e.gewinn < Betrag::ZERO || za.kuerzung > vor_spenden) {
        rueckfragen.push(Rueckfrage {
            schluessel: "zuwendungen_fehlbetrag",
            norm: "§ 9 Nr. 5 Satz 1 GewStG; § 10a GewStG",
            index: None,
        });
        Betrag::ZERO
    } else {
        za.kuerzung
    };
    let vortrag_rest = e.zuwendungen + e.zuwendungsvortrag - spenden;
    let kuerzungen = e.grundsteuer + spenden;
    if !e.grundsteuer.is_zero() {
        zeilen.push(z(
            "kuerzung_grundbesitz",
            3,
            "§ 9 Nr. 1 Satz 1 GewStG",
            Berechnet,
            -e.grundsteuer,
        ));
    }
    if !spenden.is_zero() {
        zeilen.push(z(
            "kuerzung_zuwendungen",
            3,
            "§ 9 Nr. 5 GewStG",
            Rechenschritt,
            -spenden,
        ));
    }
    if !vortrag_rest.is_zero() {
        zeilen.push(z(
            "verbleibender_zuwendungsvortrag",
            3,
            "§ 9 Nr. 5 Satz 8 und 13 GewStG",
            Rechenschritt,
            vortrag_rest,
        ));
    }
    let massgebend = e.gewinn + nr1 + nr5 - kuerzungen;
    zeilen.push(z(
        "massgebender_gewerbeertrag",
        4,
        "§ 10 GewStG",
        Rechenschritt,
        massgebend,
    ));
    let (kuerzung, rest) = match e.fehlbetrag {
        None => {
            rueckfragen.push(Rueckfrage {
                schluessel: "fehlbetrag",
                norm: "§ 10a Satz 6 GewStG",
                index: None,
            });
            (Betrag::ZERO, Betrag::ZERO)
        }
        Some(v) if massgebend < Betrag::ZERO => (Betrag::ZERO, v - massgebend),
        Some(v) => {
            let k = mindestabzug(v, massgebend, r.gewerbeverlust_sockel, Some(r.gewerbeverlust_prozent))
                .unwrap_or_default();
            (k, v - k)
        }
    };
    zeilen.push(z("gewerbeverlust", 5, "§ 10a GewStG", Angabe, -kuerzung));
    let (ertrag, mess, _) = steuern::gewerbesteuer(massgebend - kuerzung, None, &r.saetze);
    zeilen.push(z(
        "gewerbeertrag",
        6,
        "§ 11 Abs. 1 Satz 3 GewStG",
        Rechenschritt,
        ertrag,
    ));
    zeilen.push(Zeile {
        schluessel: "freibetrag",
        nr: Some(7),
        norm: "§ 11 Abs. 1 Satz 3 Nr. 1 und 2 GewStG",
        herkunft: Rechenschritt,
        betrag: None,
    });
    zeilen.push(z(
        "steuermessbetrag",
        8,
        "§ 11 Abs. 2 GewStG; R 14.1 Satz 3 GewStR 2009",
        Rechenschritt,
        mess,
    ));
    if e.hebesatz.is_none() {
        rueckfragen.push(Rueckfrage {
            schluessel: "hebesatz",
            norm: "§ 16 GewStG",
            index: None,
        });
    }
    let steuer = if rueckfragen.is_empty() {
        steuern::gewerbesteuer(massgebend - kuerzung, e.hebesatz, &r.saetze).2
    } else {
        None
    };
    if let Some(s) = steuer {
        zeilen.push(z("gewerbesteuer", 10, "§ 16 GewStG", Rechenschritt, s));
        zeilen.push(z("vorauszahlungen", 11, "§ 20 GewStG", Berechnet, -e.vorauszahlungen));
    }
    GewErgebnis {
        zeilen,
        markierungen,
        rueckfragen,
        summe_finanzierungsanteile: summe,
        hinzurechnung_8_nr_1: nr1,
        hinzurechnung_8_nr_5: nr5,
        kuerzungen,
        kuerzung_zuwendungen: spenden,
        verbleibender_zuwendungsvortrag: vortrag_rest,
        massgebender_gewerbeertrag: massgebend,
        kuerzung_gewerbeverlust: kuerzung,
        fehlbetrag: rest.max(Betrag::ZERO),
        gewerbeertrag: ertrag,
        steuermessbetrag: mess,
        steuer,
        abschluss: steuer.map(|s| s - e.vorauszahlungen),
    }
}
