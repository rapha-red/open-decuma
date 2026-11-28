//! The Körperschaftsteuer-, Gewerbesteuererklärung, Einnahmenüberschussrechnung and E-Bilanz as
//! Meldungen (domain model I-12), in the pattern of the Umsatzsteuererklärung: the values the
//! scheme computes plus the Angaben of the Mandant are the Meldungsstand and its hash; a human of
//! the Mandant releases exactly that hash with the second factor; the input sheet goes to the
//! portal in the order of the scheme and the Transferticket locks the version; "extern abgegeben"
//! records a return filed elsewhere; a change after the Übermittlung is the next version (a
//! Berichtigung). No year is refused as such: a year without rule data answers neutrally.
//!
//! The E-Bilanz has no portal form (kb jahresabschluss/e-bilanz-xbrl-instanz.md, "Einbettung"): it
//! is released here and recorded with its day and Transferticket once handed in with a program
//! that has the official interface.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_buchhaltung::regeln;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_meldung::angaben::{self, Fakten};
use decuma_meldung::{Verlauf, tx};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ertrag_befehle;

/// The Meldungsarten of this module, indexed by the const parameter of the Commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Art {
    Kst,
    Gewst,
    Euer,
    Ebilanz,
    Feststellung,
    /// The E-Bilanz of the Eröffnungsbilanz (§ 5b Abs. 1 Satz 4 EStG), a Meldung of the year of its day.
    Eroeffnung,
}

pub const ARTEN: [Art; 6] = [
    Art::Kst,
    Art::Gewst,
    Art::Euer,
    Art::Ebilanz,
    Art::Feststellung,
    Art::Eroeffnung,
];
pub const EUER: &str = "einnahmenueberschussrechnung";
pub const EBILANZ: &str = "ebilanz";
pub const EROEFFNUNG: &str = "eroeffnungsbilanz";

impl Art {
    pub const fn meldungsart(self) -> &'static str {
        match self {
            Art::Kst => ertrag_befehle::KST,
            Art::Gewst => ertrag_befehle::GEWST,
            Art::Euer => EUER,
            Art::Ebilanz => EBILANZ,
            Art::Feststellung => crate::feststellung_befehle::FESTSTELLUNG,
            Art::Eroeffnung => EROEFFNUNG,
        }
    }
    pub const fn kurz(self) -> &'static str {
        match self {
            Art::Kst => "kst",
            Art::Gewst => "gewst",
            Art::Euer => "euer",
            Art::Ebilanz => "ebilanz",
            Art::Feststellung => "feststellung",
            Art::Eroeffnung => EROEFFNUNG,
        }
    }
    pub fn titel(self) -> &'static str {
        match self {
            Art::Kst => "Körperschaftsteuererklärung",
            Art::Gewst => "Gewerbesteuererklärung",
            Art::Euer => "Einnahmenüberschussrechnung",
            Art::Ebilanz => "E-Bilanz",
            Art::Feststellung => "Feststellungserklärung",
            Art::Eroeffnung => "E-Bilanz der Eröffnungsbilanz",
        }
    }
    /// The Meldung: one per year; an Einnahmenüberschussrechnung of a Betrieb other than the main
    /// one carries its id (one Anlage EÜR per Betrieb).
    fn name(self, jahr: i32, betrieb: Option<Uuid>) -> String {
        match betrieb {
            Some(b) => format!("{}-{jahr}-{b}", self.kurz()),
            None => format!("{}-{jahr}", self.kurz()),
        }
    }
    /// The E-Bilanz of a year or of the Eröffnungsbilanz: no portal form, handed in with a program.
    pub const fn ebilanz(self) -> bool {
        matches!(self, Art::Ebilanz | Art::Eroeffnung)
    }
    /// The KSt and GewSt input sheets follow the order of the scheme: the line numbers of the
    /// official forms are not part of the definition yet; the Feststellungserklärung has them for
    /// the forms of 2025 only.
    fn ohne_formularzeilen(self) -> bool {
        matches!(self, Art::Kst | Art::Gewst | Art::Feststellung)
    }
}

use decuma_commands::conflict;

use decuma_commands::validation;

/// One line of a scheme as shown and as entered.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungZeile")]
pub struct Zeile {
    pub schluessel: String,
    /// The number in the scheme (R 7.1 KStR, the Rechenweg of the Gewerbesteuer, the line of the
    /// Anlage EÜR); none for a position of the E-Bilanz.
    pub nr: Option<u32>,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// The line of the official form, where known for the year (rule data `abschluss`
    /// `formularzeilen`), e.g. "Anlage GK, Zeile 11".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formularzeile: Option<String>,
    /// Each line of the official form the value fills, with the amount it takes there
    /// (`ertrag_befehle::formular`); the input sheet is built from it.
    #[serde(skip)]
    pub formular: Vec<(String, Betrag)>,
    /// berechnet, angabe, markierung or rechenschritt.
    #[serde(rename = "origin")]
    pub herkunft: String,
    /// None: the line does not apply ("entfällt"), or NIL in the E-Bilanz.
    pub wert: Option<Betrag>,
}

/// A required Angabe that is missing, with its question: it blocks the Freigabe.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Frage {
    pub schluessel: String,
    #[serde(rename = "question")]
    pub frage: String,
    pub norm: String,
}

/// A question of judgement the person confirms having seen before the Freigabe.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungMarkierung")]
pub struct Markierung {
    pub schluessel: String,
    #[serde(rename = "title")]
    pub titel: String,
    pub norm: String,
    #[serde(rename = "trigger")]
    pub ausloeser: Vec<String>,
}

/// What a Meldungsart computes for a year.
#[derive(Default)]
pub struct Berechnung {
    /// The return waits for the stored Jahresabschluss (or another precondition): the refusal of
    /// its Freigabe.
    pub wartet: Option<Error>,
    /// A case this version does not support: shown, and the refusal of the Freigabe.
    pub nicht_unterstuetzt: Option<Error>,
    pub zeilen: Vec<Zeile>,
    pub rueckfragen: Vec<Frage>,
    pub markierungen: Vec<Markierung>,
    /// Positive: to pay; negative: a refund; None: no amount (EÜR, E-Bilanz).
    pub abschluss: Option<Betrag>,
    /// The detail of the Meldungsart (scheme, run of the E-Bilanz, Anlage AVEÜR).
    pub bericht: Value,
    /// Values that belong to the Meldungsstand beside the lines (Kontennachweis, master data).
    pub zusatz: Value,
    pub warnungen: Vec<(&'static str, String, String)>,
}

impl Berechnung {
    pub fn leer(wartet: Error) -> Self {
        Self {
            wartet: Some(wartet),
            ..Default::default()
        }
    }
}

/// The Betrieb a yearly return is about, None for the main Betrieb. The Einnahmenüberschussrechnung
/// is per Betrieb ("Für jeden Betrieb ist eine separate Anlage EÜR zu übermitteln", Anleitung zur
/// Anlage EÜR 2025; kb legal/unternehmer-mehrere-betriebe.md); the other returns here are computed
/// for the main Betrieb and refuse another one.
async fn betrieb_der(ctx: &mut Ctx, art: Art, id: Option<Uuid>) -> Result<Option<Uuid>, Error> {
    let Some(id) = id else { return Ok(None) };
    let b = decuma_buchhaltung::betrieb(ctx, Some(id)).await?;
    if b == decuma_buchhaltung::betrieb(ctx, None).await? {
        return Ok(None);
    }
    if art != Art::Euer {
        return Err(validation(
            format!(
                "the {} is computed for the main Betrieb; per Betrieb there is the Einnahmenüberschussrechnung",
                art.titel()
            ),
            format!(
                "Die {} wird für den Hauptbetrieb berechnet; je Betrieb gibt es die Einnahmenüberschussrechnung.",
                art.titel()
            ),
        ));
    }
    Ok(Some(b))
}

async fn berechnen(ctx: &mut Ctx, art: Art, jahr: i32, betrieb: Option<Uuid>) -> Result<Berechnung, Error> {
    match art {
        Art::Kst | Art::Gewst => ertrag_befehle::als_meldung(ctx, art, jahr).await,
        Art::Euer => crate::euer_befehle::als_meldung(ctx, jahr, betrieb).await,
        Art::Ebilanz => crate::ebilanz_befehle::als_meldung(ctx, jahr).await,
        Art::Feststellung => crate::feststellung_befehle::als_meldung(ctx, jahr).await,
        Art::Eroeffnung => crate::eroeffnung::als_meldung(ctx, jahr).await,
    }
}

struct Stand {
    art: Art,
    jahr: i32,
    name: String,
    b: Berechnung,
    werte: BTreeMap<String, String>,
    angaben: BTreeMap<String, Value>,
    stand: Value,
    hash: Vec<u8>,
    f: Fakten,
    frist: Option<NaiveDate>,
}

impl Stand {
    fn zustand(&self) -> &'static str {
        if self.f.bereits_uebermittelt() {
            "uebermittelt"
        } else if self.b.wartet.is_some() && self.art == Art::Eroeffnung {
            // The file is not made yet (no Steuernummer, master data, the day itself).
            "nicht_erzeugt"
        } else if self.b.wartet.is_some() {
            "wartet_auf_jahresabschluss"
        } else if self.f.gueltige(&self.hash).is_some() {
            "freigegeben"
        } else if !self.f.gesendet.is_empty() {
            "berichtigung_noetig"
        } else {
            "entwurf"
        }
    }
    fn berichtigung(&self) -> bool {
        self.f.version > 1
    }
}

fn zeitraum(jahr: i32) -> Result<(NaiveDate, NaiveDate), Error> {
    match (
        NaiveDate::from_ymd_opt(jahr, 1, 1),
        NaiveDate::from_ymd_opt(jahr, 12, 31),
    ) {
        (Some(a), Some(b)) => Ok((a, b)),
        _ => Err(validation("no such year", "Dieses Jahr gibt es nicht.")),
    }
}

/// The Abgabefrist of the yearly returns (rule data `frist jahreserklaerung`); the E-Bilanz has
/// none of its own and shows the one of the tax return.
pub(crate) async fn frist(ctx: &mut Ctx, jahr: i32) -> Result<Option<NaiveDate>, Error> {
    let (_, bis) = zeitraum(jahr)?;
    let v = Verlauf::laden(ctx).await?;
    let land = v.am("finanzamt_land", bis);
    let beraten = v.am::<bool>("berater_fuer_erklaerungen", bis).unwrap_or(false);
    let kalender = decuma_mandant::fristen::kalender(ctx).await?;
    Ok(match regeln::version(ctx, "frist", "jahreserklaerung", bis).await {
        Ok(r) => {
            let k = land.and_then(|l| kalender.iter().find(|k| k.ab <= bis).map(|k| (k, l)));
            crate::fristen::abgabe(&r.inhalt, jahr, beraten, k).map(|x| x.0)
        }
        Err(_) => None,
    })
}

/// The newest Angabe per line of a Meldungsart and year.
pub(crate) async fn angaben_lesen(ctx: &mut Ctx, art: &str, jahr: i32) -> Result<BTreeMap<String, Value>, Error> {
    let rows: Vec<(String, Value)> = sqlx::query_as(
        "select distinct on (zeile) zeile, wert from meldung_angabe where meldungsart = $1 and jahr = $2
          order by zeile, nr desc",
    )
    .bind(art)
    .bind(jahr)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows.into_iter().collect())
}

async fn stand(ctx: &mut Ctx, art: Art, jahr: i32, betrieb_id: Option<Uuid>) -> Result<Stand, Error> {
    zeitraum(jahr)?;
    let betrieb = betrieb_der(ctx, art, betrieb_id).await?;
    let name = art.name(jahr, betrieb);
    let b = berechnen(ctx, art, jahr, betrieb).await?;
    let werte: BTreeMap<String, String> = b
        .zeilen
        .iter()
        .filter_map(|z| Some((z.schluessel.clone(), z.wert?.to_string())))
        .collect();
    let angaben = angaben_lesen(ctx, art.meldungsart(), jahr).await?;
    let steuernummer: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?;
    let gesendet = angaben::gesendet(ctx, &name).await?;
    let version = angaben::version(&gesendet, &json!(werte));
    let mut stand = json!({
        "v": 1,
        "meldungsart": art.meldungsart(),
        "steuernummer": steuernummer.filter(|s| !s.trim().is_empty()),
        "jahr": jahr,
        "version": version,
        "berichtigung": version > 1,
        "werte": werte,
        "angaben": angaben,
        "zusatz": b.zusatz,
    });
    if let Some(b) = betrieb {
        stand["betrieb_id"] = json!(b);
    }
    let hash = decuma_meldung::hash(&stand);
    let f = Fakten::laden(ctx, &name, gesendet, version, &hash).await?;
    // § 242 HGB and § 5b EStG name no Frist for the Eröffnungsbilanz (kb verwaltung/gruendung-steuerliche-erfassung.md,
    // open point there): none is shown.
    let frist = if art == Art::Eroeffnung {
        None
    } else {
        frist(ctx, jahr).await?
    };
    Ok(Stand {
        art,
        jahr,
        name,
        b,
        werte,
        angaben,
        stand,
        hash,
        f,
        frist,
    })
}

/// A transmitted version of a yearly return (by hand with its Transferticket, or recorded as filed elsewhere).
#[derive(Serialize, schemars::JsonSchema)]
pub struct Abgegeben {
    pub version: i32,
    pub weg: String,
    pub transferticket: Option<String>,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: Option<NaiveDate>,
}

pub fn abgegeben(g: &[angaben::Gesendet]) -> Vec<Abgegeben> {
    g.iter()
        .map(|g| Abgegeben {
            version: g.version,
            weg: g.weg.clone(),
            transferticket: g.transferticket.clone(),
            uebermittelt_am: g.uebermittelt_am,
        })
        .collect()
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Jahresmeldung {
    pub meldung: String,
    pub meldungsart: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    /// wartet_auf_jahresabschluss, entwurf, freigegeben, uebermittelt or berichtigung_noetig.
    #[serde(rename = "state")]
    pub zustand: String,
    pub version: i32,
    pub berichtigung: bool,
    #[serde(rename = "rows")]
    pub zeilen: Vec<Zeile>,
    #[serde(rename = "questions")]
    pub rueckfragen: Vec<Frage>,
    #[serde(rename = "markers")]
    pub markierungen: Vec<Markierung>,
    /// Positive: to pay, negative: refund; none where the Meldung carries no amount.
    pub abschluss: Option<Betrag>,
    /// The Angaben of the Mandant that are part of the Meldungsstand, by line.
    pub angaben: Value,
    pub frist: Option<NaiveDate>,
    /// What the Frist is (the E-Bilanz has the one of the tax return).
    pub frist_bezeichnung: String,
    /// A case this version does not support, in one sentence.
    pub nicht_unterstuetzt: Option<String>,
    /// How the Meldung is handed in, in one sentence.
    pub abgabe: String,
    pub bericht: Value,
    pub stand_hash: String,
    pub stand: Value,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
    /// Every transmitted version, oldest first.
    #[serde(rename = "transmitted")]
    pub uebermittelt: Vec<Abgegeben>,
    /// The warnings of the reading (the ten-day rule, buchfuehrungsgrenze_ueberschritten); they
    /// block nothing.
    #[serde(rename = "warnings")]
    pub warnungen: Vec<decuma_commands::Warnung>,
}

fn text(e: &Error, sp: Sprache) -> String {
    match sp {
        Sprache::De => e.message_de.clone().unwrap_or_else(|| e.message.clone()),
        Sprache::En => e.message.clone(),
    }
}

fn naechster(e: &Error, sp: Sprache) -> String {
    match sp {
        Sprache::De => e.next_step_de.clone().or(e.next_step.clone()).unwrap_or_default(),
        Sprache::En => e.next_step.clone().unwrap_or_default(),
    }
}

fn ausgabe(s: &Stand, sp: Sprache) -> Jahresmeldung {
    let zustand = s.zustand();
    // A case outside the core path keeps the Freigabe like a wait: its next step, not "release".
    let naechster_schritt = match (
        zustand,
        &s.b.wartet.as_ref().or(s.b.nicht_unterstuetzt.as_ref()),
        s.b.rueckfragen.first(),
    ) {
        ("uebermittelt", _, _) => tx(
            sp,
            "Nothing to do; the return is transmitted.",
            "Nichts zu tun; die Erklärung ist übermittelt.",
        ),
        (_, Some(w), _) => naechster(w, sp),
        ("freigegeben", _, _) if s.art.ebilanz() => tx(
            sp,
            "Hand in the E-Bilanz with a program that has the official interface and record the Transferticket.",
            "E-Bilanz mit einem Programm mit amtlicher Schnittstelle abgeben und das Transferticket festhalten",
        ),
        ("freigegeben", _, _) => tx(
            sp,
            "Enter it in Mein ELSTER with the input sheet and record the Transferticket.",
            "Mit dem Eingabeblatt in Mein ELSTER eintragen und das Transferticket festhalten",
        ),
        (_, _, Some(q)) => tx(sp, format!("Answer: {}", q.frage), format!("Beantworten: {}", q.frage)),
        _ if !s.b.markierungen.is_empty() => tx(
            sp,
            "Look at the flags, then release.",
            "Markierungen ansehen, dann freigeben",
        ),
        _ => tx(sp, "Check the values and release.", "Werte prüfen und freigeben"),
    };
    let abgabe = match s.art {
        Art::Eroeffnung => tx(
            sp,
            "The E-Bilanz of the Eröffnungsbilanz has no form in Mein ELSTER; it is handed in with a program that has the official interface.",
            "Für die E-Bilanz der Eröffnungsbilanz gibt es kein Formular in Mein ELSTER; sie wird mit einem Programm mit amtlicher Schnittstelle abgegeben.",
        ),
        Art::Ebilanz => tx(
            sp,
            "The E-Bilanz cannot be entered in Mein ELSTER; it is handed in with a program that has the official interface.",
            "Die E-Bilanz lässt sich nicht in Mein ELSTER eintragen; sie wird mit einem Programm mit amtlicher Schnittstelle abgegeben.",
        ),
        _ => tx(
            sp,
            "By hand in Mein ELSTER with the input sheet; then record the Transferticket.",
            "Von Hand in Mein ELSTER mit dem Eingabeblatt; danach das Transferticket festhalten.",
        ),
    };
    let frist_bezeichnung = match s.art {
        Art::Eroeffnung => String::new(),
        Art::Ebilanz => tx(
            sp,
            "The Frist of the Körperschaftsteuererklärung",
            "Frist der Körperschaftsteuererklärung",
        ),
        a => tx(
            sp,
            format!("Frist of the {}", a.titel()),
            format!("Frist der {}", a.titel()),
        ),
    };
    Jahresmeldung {
        meldung: s.name.clone(),
        meldungsart: s.art.meldungsart().into(),
        jahr: s.jahr,
        zustand: zustand.into(),
        version: s.f.version,
        berichtigung: s.berichtigung(),
        zeilen: s.b.zeilen.clone(),
        rueckfragen: s.b.rueckfragen.clone(),
        markierungen: s.b.markierungen.clone(),
        abschluss: s.b.abschluss,
        angaben: json!(s.angaben),
        frist: s.frist,
        frist_bezeichnung,
        nicht_unterstuetzt: s.b.nicht_unterstuetzt.as_ref().map(|e| text(e, sp)),
        abgabe,
        bericht: s.b.bericht.clone(),
        stand_hash: hex::encode(&s.hash),
        stand: s.stand.clone(),
        naechster_schritt,
        uebermittelt: abgegeben(&s.f.gesendet),
        warnungen: s
            .b
            .warnungen
            .iter()
            .map(|(code, en, de)| decuma_commands::Warnung {
                code: code.to_string(),
                text: sp.pick(en, de).to_string(),
                next_command: decuma_commands::named_command(en).map(Into::into),
            })
            .collect(),
    }
}

const fn art(a: usize) -> Art {
    ARTEN[a]
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungJahrPayload")]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// The Betrieb of an Einnahmenüberschussrechnung (one per Betrieb); default the main Betrieb.
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

pub struct Lesen<const A: usize>;

impl<const A: usize> Command for Lesen<A> {
    const NAME: &'static str = [
        "koerperschaftsteuererklaerung.get",
        "gewerbesteuererklaerung.get",
        "euer.get",
        "ebilanz.get",
        "feststellungserklaerung.get",
        "opening_ebilanz.get",
    ][A];
    const DESCRIPTION: &'static str = [
        "The Körperschaftsteuererklärung of a year as a Meldung: the scheme from the stored Jahresabschluss to the tax with norm and origin per line, the Angaben, the open Rückfragen and the flags, the final payment or refund, the Frist, the state and the hash to release. Before the Jahresabschluss is aufgestellt: wartet_auf_jahresabschluss.",
        "The Gewerbesteuererklärung of a year as a Meldung: the scheme from the Summe der Einkünfte to the Gewerbesteuer with norm and origin per line, the Angaben, the open Rückfragen and the flags, the final payment or refund, the Frist, the state and the hash to release. Before the Jahresabschluss is aufgestellt: wartet_auf_jahresabschluss.",
        "The Einnahmenüberschussrechnung (Anlage EÜR and Anlage AVEÜR) of a year as a Meldung, from the payments of the Journal: lines with their payments, the effect of the Umsatzsteuer, the ten-day rule, the Frist, the state and the hash to release. Refused for a Betrieb that keeps a balance sheet.",
        "The E-Bilanz of a year as a Meldung over the stored Jahresabschluss: the positions of the official taxonomy with their values (NIL where a Mussfeld has none), the checks (Aktiva equals Passiva, the result of the GuV equals the Bilanz), the Kontennachweis with the labels that reach the Finanzamt, the share of catch-all positions, the state and the hash to release.",
        "The Feststellungserklärung of a Personengesellschaft (GbR, OHG, KG) of a year as a Meldung: the laufende Einkünfte of the company (Einnahmenüberschussrechnung or stored Jahresabschluss), Vorab first and the rest by the key, the Sonderbereich per Gesellschafter (Sondervergütungen booked as expense come back as Sonderbetriebseinnahme), Zeilen 103 to 106 of the Anlage FE-G or 73 to 76 of the Anlage FE-S per Beteiligter, the sum equal to the company, the share of the Gewerbesteuer-Messbetrag in percent and the Messbetrag and Gewerbesteuer from the recorded Bescheide; the open questions (filing.set_input: gewinnverteilung, zahlung.<buchung_id>, schuldzinsen, ergaenzungsbilanz, gesellschafterwechsel) and every case outside the core path as nicht_unterstuetzt with its next step.",
        "The E-Bilanz of the Eröffnungsbilanz as a Meldung of the year of its day: the positions of the official taxonomy with their values, the Kontennachweis with the labels that reach the Finanzamt, the Stichtag, the state and the hash to release. nicht_erzeugt while the file cannot be made yet (no Steuernummer: transmit after receiving it; master data; the day itself); a case the file is not made for (fixed assets, Erfolgskonten) as nicht_unterstuetzt with its next step. The file: opening_balance_sheet.export_ebilanz.",
    ][A];
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Jahresmeldung;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Jahresmeldung, Error> {
        let s = stand(ctx, art(A), p.jahr, p.betrieb_id).await?;
        for (c, en, de) in &s.b.warnungen {
            ctx.warn(c, en, de);
        }
        Ok(ausgabe(&s, ctx.sprache))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungFreigebenPayload")]
#[serde(deny_unknown_fields)]
pub struct FreigebenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// `stand_hash` of the Meldung the person saw.
    pub hash: String,
    /// "Ich habe die Werte geprüft".
    #[serde(rename = "checked")]
    pub geprueft: bool,
    /// The person saw every flag with its triggers.
    #[serde(default)]
    pub markierungen_gesehen: bool,
    /// The Betrieb of an Einnahmenüberschussrechnung; default the main Betrieb.
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungFreigegeben")]
pub struct Freigegeben {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub hash: String,
}

fn gesperrt(a: Art) -> Error {
    conflict(
        format!("this {} is transmitted and locked", a.titel()),
        format!("Diese {} ist übermittelt und gesperrt.", a.titel()),
        "A change in the books or an Angabe makes the next version, a Berichtigung.",
        "Eine Änderung in den Büchern oder einer Angabe ergibt die nächste Version, eine Berichtigung.",
    )
}

pub struct Freigeben<const A: usize>;

impl<const A: usize> Command for Freigeben<A> {
    const NAME: &'static str = [
        "koerperschaftsteuererklaerung.release",
        "gewerbesteuererklaerung.release",
        "euer.release",
        "ebilanz.release",
        "feststellungserklaerung.release",
        "opening_ebilanz.release",
    ][A];
    const DESCRIPTION: &'static str = "Gives the Freigabe for exactly the yearly return the person saw (its hash): a human of the Mandant with the second factor; never an API-Schlüssel, a Regel or the Agent. Refused while the Jahresabschluss it rests on is not aufgestellt, while a required Angabe is missing (names the line and its question), while a flag is not confirmed as seen (markierungen_gesehen), and for a case this version does not support.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const FREIGABE_ORT: Option<&'static str> = Some("#/steuern/meldungen");
    type Payload = FreigebenPayload;
    type Output = Freigegeben;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<Freigegeben, Error> {
        let a = art(A);
        let s = stand(ctx, a, p.jahr, p.betrieb_id).await?;
        if s.zustand() == "uebermittelt" {
            return Err(gesperrt(a));
        }
        if let Some(e) = s.b.wartet.clone().or(s.b.nicht_unterstuetzt.clone()) {
            return Err(e);
        }
        if let Some(q) = s.b.rueckfragen.first() {
            return Err(conflict(
                format!("the line {} needs an Angabe: {}", q.schluessel, q.frage),
                format!("Die Zeile {} braucht eine Angabe: {}", q.schluessel, q.frage),
                "State it with filing.set_input.",
                "Angabe eintragen",
            ));
        }
        if !s.b.markierungen.is_empty() && !p.markierungen_gesehen {
            let t: Vec<&str> = s.b.markierungen.iter().map(|m| m.titel.as_str()).collect();
            return Err(conflict(
                format!("confirm that you saw the flags: {}", t.join(", ")),
                format!("Bestätige, dass du die Markierungen gesehen hast: {}.", t.join(", ")),
                "Look at each flag with its triggers, then release with markierungen_gesehen.",
                "Jede Markierung mit ihren Auslösern ansehen, dann freigeben",
            ));
        }
        if p.hash != hex::encode(&s.hash) {
            return Err(angaben::hash_geaendert());
        }
        if !p.geprueft {
            return Err(validation(
                "confirm that you checked the values (geprueft: true)",
                "Bestätige, dass du die Werte geprüft hast.",
            ));
        }
        if s.frist.is_some_and(|f| ctx.heute() > f) {
            ctx.warn(
                "frist_expired",
                "The Frist of this return has passed.",
                "Die Frist dieser Erklärung ist abgelaufen.",
            );
        }
        let (_, bis) = zeitraum(s.jahr)?;
        let id = angaben::freigabe_speichern(
            ctx,
            angaben::NeueFreigabe {
                meldung: &s.name,
                version: s.f.version,
                hash: &s.hash,
                stand: &s.stand,
                werte: json!(s.werte),
                formular: a.meldungsart(),
                formular_ab: bis,
                stammdaten: json!({ "markierungen": s.b.markierungen.iter().map(|m| &m.schluessel).collect::<Vec<_>>() }),
            },
        )
        .await?;
        Ok(Freigegeben {
            freigabe_id: id,
            meldung: s.name.clone(),
            hash: p.hash,
        })
    }
}

/// One entry of the input sheet: the line of the scheme, its label and the value.
#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungBlattzeile")]
pub struct Blattzeile {
    pub nr: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formularzeile: Option<String>,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub wert: String,
}

/// The input sheet of the rows of a Meldung: one entry per line of an official form, in the order
/// of the forms and their lines; a line several rows fill takes their sum (Anlage GK 90: Bewirtung
/// and Geschenke; 201: Zeile 160 minus Zeile 156). The rows without a line follow in the order of
/// the scheme, with their own value.
pub fn blatt(zeilen: &[Zeile]) -> Vec<Blattzeile> {
    const VORDRUCKE: [&str; 9] = [
        "KSt 1",
        "Anlage GK",
        "Anlage ZVE",
        "Anlage Z",
        "Anlage Verluste",
        "Anlage KSt 1 F",
        "GewSt 1 A",
        "Anlage FE-G",
        "Anlage FE-S",
    ];
    let mut mit: Vec<(String, Betrag, Blattzeile)> = vec![];
    let mut ohne = vec![];
    for z in zeilen {
        let Some(w) = z.wert else { continue };
        if z.formular.is_empty() {
            ohne.push(Blattzeile {
                nr: z.nr,
                formularzeile: None,
                bezeichnung: z.bezeichnung.clone(),
                wert: w.to_string(),
            });
        }
        for (linie, v) in &z.formular {
            match mit.iter_mut().find(|m| m.0 == *linie) {
                Some(m) => {
                    m.1 += *v;
                    m.2.bezeichnung = format!("{} + {}", m.2.bezeichnung, z.bezeichnung);
                }
                None => mit.push((
                    linie.clone(),
                    *v,
                    Blattzeile {
                        nr: z.nr,
                        formularzeile: Some(linie.clone()),
                        bezeichnung: z.bezeichnung.clone(),
                        wert: String::new(),
                    },
                )),
            }
        }
    }
    let ordnung = |linie: &str| {
        let (vordruck, zeile) = linie.split_once(", Zeile ").unwrap_or((linie, ""));
        let ziffern: String = zeile.chars().take_while(char::is_ascii_digit).collect();
        (
            VORDRUCKE.iter().position(|v| *v == vordruck).unwrap_or(VORDRUCKE.len()),
            ziffern.parse::<u32>().unwrap_or(u32::MAX),
            zeile[ziffern.len()..].to_string(),
        )
    };
    mit.sort_by_key(|m| ordnung(&m.0));
    mit.into_iter()
        .map(|(_, v, b)| Blattzeile {
            wert: zwei(v).to_string(),
            ..b
        })
        .chain(ohne)
        .collect()
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungBegonnen")]
pub struct Begonnen {
    pub uebermittlung_id: Uuid,
    /// What to enter in the portal, in the order of the scheme.
    pub eingabeblatt: Vec<Blattzeile>,
}

pub struct Uebermitteln<const A: usize>;

impl<const A: usize> Command for Uebermitteln<A> {
    const NAME: &'static str = [
        "koerperschaftsteuererklaerung.transmit",
        "gewerbesteuererklaerung.transmit",
        "euer.transmit",
        "",
        "feststellungserklaerung.transmit",
        "",
    ][A];
    const DESCRIPTION: &'static str = "Starts the Übermittlung of the released yearly return by hand in Mein ELSTER: returns the input sheet in the order of the scheme; it waits for the Transferticket.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = JahrPayload;
    type Output = Begonnen;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Begonnen, Error> {
        let a = art(A);
        let s = stand(ctx, a, p.jahr, p.betrieb_id).await?;
        if s.f.bereits_uebermittelt() {
            return Err(gesperrt(a));
        }
        let f = s.f.gueltige(&s.hash).ok_or_else(angaben::keine_gueltige)?;
        let blatt = blatt(&s.b.zeilen);
        if a.ohne_formularzeilen() {
            if blatt.iter().any(|z| z.formularzeile.is_some()) {
                ctx.warn(
                    "without_form_lines",
                    "The input sheet lists the lines of the official forms in their order; the values without a line follow in the order of the scheme.",
                    "Das Eingabeblatt nennt die Zeilen der amtlichen Vordrucke in ihrer Reihenfolge; die Werte ohne Zeile folgen in der Reihenfolge des Rechenschemas.",
                );
            } else {
                ctx.warn(
                    "without_form_lines",
                    "The input sheet follows the order of the scheme, without the line numbers of the official form.",
                    "Das Eingabeblatt folgt dem Rechenschema, ohne Zeilennummern des amtlichen Formulars.",
                );
            }
        }
        let (von, bis) = zeitraum(s.jahr)?;
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &s.name,
                meldungsart: a.meldungsart(),
                von,
                bis,
                version: s.f.version,
                freigabe_id: Some(f.id),
                weg: "von_hand",
                hash: &s.hash,
                stand: &s.stand,
                stammdaten: &f.stammdaten,
                protokoll: Some(json!(blatt)),
            },
        )
        .await?;
        Ok(Begonnen {
            uebermittlung_id: id,
            eingabeblatt: blatt,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungVermerkt")]
pub struct Vermerkt {
    pub meldung: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub abschluss: Option<Betrag>,
    #[serde(rename = "notice")]
    pub hinweis: String,
}

fn wirkung(s: &Stand, am: NaiveDate, sp: Sprache) -> Vermerkt {
    let a = s.b.abschluss.unwrap_or_default();
    let betrag = if a > Betrag::ZERO {
        tx(
            sp,
            format!("{} to pay; due one month after the notice is received.", sp.eur(a)),
            format!(
                "{} zu zahlen; fällig einen Monat nach Bekanntgabe des Bescheids.",
                sp.eur(a)
            ),
        )
    } else if a < Betrag::ZERO {
        tx(
            sp,
            format!("Refund of {} after the notice.", sp.eur(-a)),
            format!("Erstattung von {} nach dem Bescheid.", sp.eur(-a)),
        )
    } else {
        tx(sp, "Nothing to pay.", "Nichts zu zahlen.")
    };
    let hinweis = match s.art {
        // § 184 AO, § 14 GewStG; § 20 Abs. 2 GewStG (kb gewerbesteuer-erklaerung.md).
        Art::Gewst => tx(
            sp,
            format!(
                "Two notices follow: the Finanzamt sets the Steuermessbetrag, the Gemeinde the Gewerbesteuer. {betrag}"
            ),
            format!(
                "Es folgen zwei Bescheide: Das Finanzamt setzt den Steuermessbetrag fest, die Gemeinde die Gewerbesteuer. {betrag}"
            ),
        ),
        // § 36 Abs. 4 EStG über § 31 Abs. 1 KStG.
        Art::Kst => betrag,
        Art::Euer => tx(
            sp,
            "The profit goes into the Einkommensteuererklärung.",
            "Der Gewinn geht in die Einkommensteuererklärung ein.",
        ),
        Art::Ebilanz | Art::Eroeffnung => tx(
            sp,
            "The E-Bilanz is recorded as handed in.",
            "Die E-Bilanz ist als abgegeben vermerkt.",
        ),
        // § 182 Abs. 1, § 183 Abs. 1 AO (kb feststellungserklaerung-personengesellschaft.md).
        Art::Feststellung => tx(
            sp,
            "The Finanzamt sends the Feststellungsbescheid to the company; each Beteiligter's share goes into their own Einkommensteuererklärung.",
            "Das Finanzamt gibt den Feststellungsbescheid der Gesellschaft bekannt; der Anteil jedes Beteiligten geht in seine Einkommensteuererklärung ein.",
        ),
    };
    Vermerkt {
        meldung: s.name.clone(),
        uebermittelt_am: am,
        abschluss: s.b.abschluss,
        hinweis,
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungVermerkenPayload")]
#[serde(deny_unknown_fields)]
pub struct VermerkenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub transferticket: String,
    /// The Betrieb of an Einnahmenüberschussrechnung; default the main Betrieb.
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

pub struct Vermerken<const A: usize>;

impl<const A: usize> Command for Vermerken<A> {
    const NAME: &'static str = [
        "koerperschaftsteuererklaerung.mark_as_transmitted",
        "gewerbesteuererklaerung.mark_as_transmitted",
        "euer.mark_as_transmitted",
        "",
        "feststellungserklaerung.mark_as_transmitted",
        "",
    ][A];
    const DESCRIPTION: &'static str = "Records the Transferticket of the yearly return typed into Mein ELSTER: the version is transmitted and locked; returns what follows (the notice, the amount).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let a = art(A);
        let ticket = angaben::transferticket(&p.transferticket)?;
        let s = stand(ctx, a, p.jahr, p.betrieb_id).await?;
        if s.f.bereits_uebermittelt() {
            return Err(gesperrt(a));
        }
        let f = s.f.freigabe.as_ref().ok_or_else(angaben::nicht_freigegeben)?;
        if s.f.gueltige(&s.hash).is_none() {
            return Err(angaben::verfallen());
        }
        let u = angaben::begonnene(ctx, f.id)
            .await?
            .ok_or_else(angaben::nicht_begonnen)?;
        let heute = ctx.heute();
        angaben::angenommen(ctx, u, &s.name, s.f.version, &ticket, heute).await?;
        Ok(wirkung(&s, heute, ctx.sprache))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungExternPayload")]
#[serde(deny_unknown_fields)]
pub struct ExternPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub transferticket: String,
    /// The values as filed, by line of the scheme (a year without rule data); default
    /// the values computed now.
    #[serde(default)]
    pub werte: Option<BTreeMap<String, String>>,
    /// The Betrieb of an Einnahmenüberschussrechnung; default the main Betrieb.
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "JahrMeldungExternErfasst")]
pub struct ExternErfasst {
    pub meldung: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub version: i32,
}

pub struct ExternErfassen<const A: usize>;

impl<const A: usize> Command for ExternErfassen<A> {
    const NAME: &'static str = [
        "koerperschaftsteuererklaerung.record_external",
        "gewerbesteuererklaerung.record_external",
        "euer.record_external",
        "ebilanz.record_external",
        "feststellungserklaerung.record_external",
        "opening_ebilanz.record_external",
    ][A];
    const DESCRIPTION: &'static str = "Records a yearly return filed outside the product (extern abgegeben): day, Transferticket and, for a year without rule data, the values as filed. Locks that version as transmitted; nothing is recomputed for such a year.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ExternPayload;
    type Output = ExternErfasst;
    async fn handle(p: ExternPayload, ctx: &mut Ctx) -> Result<ExternErfasst, Error> {
        let a = art(A);
        let ticket = angaben::transferticket(&p.transferticket)?;
        if p.uebermittelt_am > ctx.heute() {
            return Err(validation(
                format!("uebermittelt_am {} lies in the future", p.uebermittelt_am),
                format!("Das Datum {} liegt in der Zukunft.", Sprache::De.tag(p.uebermittelt_am)),
            ));
        }
        let betrieb = betrieb_der(ctx, a, p.betrieb_id).await?;
        let meldung = a.name(p.jahr, betrieb);
        let (von, bis) = zeitraum(p.jahr)?;
        let (stand, hash, version) = match &p.werte {
            Some(w) => {
                let g = angaben::gesendet(ctx, &meldung).await?;
                let version = g.last().map_or(1, |g| g.version + 1);
                let mut stand =
                    json!({ "v": 1, "meldungsart": a.meldungsart(), "jahr": p.jahr, "version": version, "werte": w });
                if let Some(b) = betrieb {
                    stand["betrieb_id"] = json!(b);
                }
                let hash = decuma_meldung::hash(&stand);
                (stand, hash, version)
            }
            None => {
                let s = stand(ctx, a, p.jahr, p.betrieb_id).await?;
                if s.f.bereits_uebermittelt() {
                    return Err(gesperrt(a));
                }
                (s.stand, s.hash, s.f.version)
            }
        };
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &meldung,
                meldungsart: a.meldungsart(),
                von,
                bis,
                version,
                freigabe_id: None,
                weg: "extern",
                hash: &hash,
                stand: &stand,
                stammdaten: &json!({}),
                protokoll: None,
            },
        )
        .await?;
        angaben::angenommen(ctx, id, &meldung, version, &ticket, p.uebermittelt_am).await?;
        Ok(ExternErfasst {
            meldung,
            uebermittelt_am: p.uebermittelt_am,
            version,
        })
    }
}

/// The Commands of the four Meldungsarten (the E-Bilanz has no input sheet and no Transferticket
/// of a portal entry: it is released and recorded as handed in elsewhere).
pub fn commands() -> Vec<decuma_commands::Entry> {
    use decuma_commands::entry;
    vec![
        entry::<Lesen<0>>(),
        entry::<Freigeben<0>>(),
        entry::<Uebermitteln<0>>(),
        entry::<Vermerken<0>>(),
        entry::<ExternErfassen<0>>(),
        entry::<Lesen<1>>(),
        entry::<Freigeben<1>>(),
        entry::<Uebermitteln<1>>(),
        entry::<Vermerken<1>>(),
        entry::<ExternErfassen<1>>(),
        entry::<Lesen<2>>(),
        entry::<Freigeben<2>>(),
        entry::<Uebermitteln<2>>(),
        entry::<Vermerken<2>>(),
        entry::<ExternErfassen<2>>(),
        entry::<Lesen<3>>(),
        entry::<Freigeben<3>>(),
        entry::<ExternErfassen<3>>(),
        entry::<Lesen<4>>(),
        entry::<Freigeben<4>>(),
        entry::<Uebermitteln<4>>(),
        entry::<Vermerken<4>>(),
        entry::<ExternErfassen<4>>(),
        entry::<Lesen<5>>(),
        entry::<Freigeben<5>>(),
        entry::<ExternErfassen<5>>(),
    ]
}

/// The label of a line of the schemes (de, en).
const BEZEICHNUNGEN: &[(&str, &str, &str)] = &[
    ("jahresueberschuss", "Jahresüberschuss", "Net income for the year"),
    (
        "einlagen_kapitalruecklage",
        "Einlagen in die Kapitalrücklage",
        "Contributions to the capital reserve",
    ),
    (
        "investitionsabzug_deducted",
        "Investitionsabzugsbeträge des Jahres",
        "Investitionsabzugsbeträge deducted in the year",
    ),
    (
        "investitionsabzug_added_back",
        "Hinzurechnung von Investitionsabzugsbeträgen",
        "Investitionsabzugsbeträge added back",
    ),
    (
        "nebenleistungen",
        "Nebenleistungen zu den Steuern",
        "Nebenleistungen on the taxes",
    ),
    (
        "verlustvortrag",
        "Verlustvortrag laut letztem Feststellungsbescheid",
        "Loss carried forward per the last notice",
    ),
    (
        "verzicht_ruecktrag",
        "Verzicht auf den Verlustrücktrag",
        "Loss carry-back waived",
    ),
    (
        "umsaetze_und_loehne",
        "Summe der Umsätze und der Löhne und Gehälter",
        "Sum of turnover and wages",
    ),
    (
        "eigenkapital",
        "Eigenkapital laut Steuerbilanz zum Schluss des Vorjahres",
        "Equity per the tax balance sheet at the end of the previous year",
    ),
    ("nennkapital", "Nennkapital", "Nominal capital"),
    (
        "einlagekonto_vorjahr",
        "Positiver Bestand des steuerlichen Einlagekontos zum Schluss des Vorjahres",
        "Positive Steuerliches Einlagekonto at the end of the previous year",
    ),
    (
        "ausschuettbarer_gewinn",
        "Ausschüttbarer Gewinn zum Schluss des Vorjahres",
        "Distributable profit at the end of the previous year",
    ),
    (
        "einlagekonto",
        "Steuerliches Einlagekonto zum Schluss des Vorjahres",
        "Steuerliches Einlagekonto at the end of the previous year",
    ),
    (
        "einlagekonto_endbestand",
        "Steuerliches Einlagekonto zum Schluss des Jahres",
        "Steuerliches Einlagekonto at the end of the year",
    ),
    (
        "entgelte_fuer_schulden",
        "Entgelte für Schulden in voller Höhe",
        "Interest on debts in full",
    ),
    (
        "miete_bewegliche_wirtschaftsgueter",
        "Miet- und Pachtzinsen für bewegliche Wirtschaftsgüter",
        "Rent and leases of movable assets",
    ),
    (
        "miete_unbewegliche_wirtschaftsgueter",
        "Miet- und Pachtzinsen für unbewegliche Wirtschaftsgüter",
        "Rent and leases of immovable assets",
    ),
    (
        "fehlbetrag_vorjahr",
        "Vortragsfähiger Gewerbeverlust laut letztem Feststellungsbescheid",
        "Trade loss carried forward per the last notice",
    ),
    ("zuwendungsvortrag", "Zuwendungsvortrag", "Donations carried forward"),
    (
        "verdeckte_gewinnausschuettung",
        "Verdeckte Gewinnausschüttung",
        "Verdeckte Gewinnausschüttung",
    ),
    ("einlagen", "Verdeckte Einlagen", "Hidden contributions"),
    (
        "koerperschaftsteuer",
        "Körperschaftsteuer (Hinzurechnung)",
        "Körperschaftsteuer (added back)",
    ),
    (
        "solidaritaetszuschlag",
        "Solidaritätszuschlag (Hinzurechnung)",
        "Solidaritätszuschlag (added back)",
    ),
    ("gewerbesteuer", "Gewerbesteuer", "Gewerbesteuer"),
    (
        "bewirtung",
        "Nicht abziehbare Bewirtungskosten",
        "Non-deductible entertainment",
    ),
    ("geschenke", "Geschenke über der Grenze", "Gifts above the limit"),
    (
        "aufsichtsrat",
        "Hälfte der Aufsichtsratsvergütungen",
        "Half of supervisory board fees",
    ),
    ("zuwendungen", "Spenden und Zuwendungen", "Donations"),
    ("steuerfreie_einnahmen", "Steuerfreie Einnahmen", "Tax-free income"),
    (
        "dividenden_8b_abs_1",
        "Steuerfreie Beteiligungserträge",
        "Tax-free income from shareholdings",
    ),
    (
        "nicht_abziehbar_8b_abs_5",
        "Nicht abziehbare Betriebsausgaben (5 Prozent)",
        "Non-deductible expenses (5 percent)",
    ),
    ("summe_der_einkuenfte", "Summe der Einkünfte", "Sum of income"),
    (
        "abziehbare_zuwendungen",
        "Abziehbare Zuwendungen",
        "Deductible donations",
    ),
    (
        "gesamtbetrag_der_einkuenfte",
        "Gesamtbetrag der Einkünfte",
        "Total income",
    ),
    ("verlustabzug", "Verlustabzug", "Loss deduction"),
    ("einkommen", "Einkommen", "Income"),
    ("freibetraege", "Freibeträge", "Allowances"),
    (
        "zu_versteuerndes_einkommen",
        "Zu versteuerndes Einkommen",
        "Taxable income",
    ),
    (
        "festzusetzende_koerperschaftsteuer",
        "Festzusetzende Körperschaftsteuer",
        "Körperschaftsteuer assessed",
    ),
    (
        "festzusetzender_solidaritaetszuschlag",
        "Festzusetzender Solidaritätszuschlag",
        "Solidaritätszuschlag assessed",
    ),
    (
        "anrechnung_kapitalertragsteuer",
        "Anzurechnende Kapitalertragsteuer",
        "Kapitalertragsteuer credited",
    ),
    (
        "anrechnung_solidaritaetszuschlag",
        "Anzurechnender Solidaritätszuschlag",
        "Solidaritätszuschlag credited",
    ),
    (
        "abschluss_koerperschaftsteuer",
        "Abschlusszahlung oder Erstattung Körperschaftsteuer",
        "Final payment or refund, Körperschaftsteuer",
    ),
    (
        "abschluss_solidaritaetszuschlag",
        "Abschlusszahlung oder Erstattung Solidaritätszuschlag",
        "Final payment or refund, Solidaritätszuschlag",
    ),
    ("gewinn", "Gewinn aus Gewerbebetrieb", "Trade profit"),
    (
        "summe_finanzierungsanteile",
        "Summe der Finanzierungsanteile",
        "Sum of financing shares",
    ),
    (
        "hinzurechnung_8_nr_1",
        "Hinzurechnung Finanzierungsanteile",
        "Addition of financing shares",
    ),
    (
        "hinzurechnung_8_nr_5",
        "Hinzurechnung Streubesitzdividenden",
        "Addition of portfolio dividends",
    ),
    (
        "kuerzung_grundbesitz",
        "Kürzung für Grundbesitz",
        "Reduction for real estate",
    ),
    ("kuerzung_zuwendungen", "Kürzung für Spenden", "Reduction for donations"),
    (
        "verbleibender_zuwendungsvortrag",
        "Verbleibender Zuwendungsvortrag",
        "Donations carried forward remaining",
    ),
    (
        "massgebender_gewerbeertrag",
        "Maßgebender Gewerbeertrag",
        "Relevant trade income",
    ),
    (
        "gewerbeverlust",
        "Gewerbeverlust aus Vorjahren",
        "Trade loss of earlier years",
    ),
    ("gewerbeertrag", "Gewerbeertrag", "Trade income"),
    ("freibetrag", "Freibetrag", "Allowance"),
    ("steuermessbetrag", "Steuermessbetrag", "Base amount"),
    ("vorauszahlungen", "Vorauszahlungen", "Prepayments"),
    (
        "abschluss_gewerbesteuer",
        "Abschlusszahlung oder Erstattung Gewerbesteuer",
        "Final payment or refund, Gewerbesteuer",
    ),
];

/// An amount with two decimals, without a negative zero.
pub fn zwei(b: Betrag) -> Betrag {
    let mut x = b.round_dp(2);
    if x.is_zero() {
        x = Betrag::ZERO;
    }
    x.rescale(2);
    x
}

pub fn bezeichnung(k: &str, sp: Sprache) -> String {
    match BEZEICHNUNGEN.iter().find(|x| x.0 == k) {
        Some((_, de, en)) => tx(sp, *en, *de),
        None => k.to_string(),
    }
}
