//! Steuerzahlungen as pure functions over the rule data `verwaltung zahlungen` (kb
//! verwaltung/steuerzahlungen-und-vorauszahlungen.md): Vorauszahlungen per Termin, the day a
//! payment counts as made (§ 224 Abs. 2 AO), Säumniszuschlag (§ 240 AO), interest on a late
//! assessment (§§ 233a, 238, 239 AO), Verspätungszuschlag of a yearly return (§ 152 AO).

use chrono::{Days, Months, NaiveDate};
use decuma_commands::{Code, Error};
use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;
use serde::Serialize;
use serde_json::Value;

/// The entries of a rule set of art `verwaltung`, by key.
pub struct Werte(Vec<Value>);

impl Werte {
    pub fn aus(eintraege: &Value) -> Self {
        Self(eintraege.as_array().cloned().unwrap_or_default())
    }
    /// The entries of two versions together (a kennung split off another one).
    pub fn mit(mut self, andere: Werte) -> Self {
        self.0.extend(andere.0);
        self
    }
    fn eintrag(&self, k: &str) -> Option<&Value> {
        self.0.iter().find(|e| e["schluessel"] == k)
    }
    pub fn betrag(&self, k: &str) -> Betrag {
        self.eintrag(k)
            .and_then(|e| e["wert"].as_str())
            .and_then(|w| w.parse().ok())
            .unwrap_or_else(|| panic!("rule data verwaltung lack {k}"))
    }
    /// The norm and the source URL of an entry.
    pub fn norm(&self, k: &str) -> (String, String) {
        let e = self.eintrag(k);
        (
            e.and_then(|e| e["norm"].as_str()).unwrap_or_default().into(),
            e.and_then(|e| e["quelle"]["url"].as_str()).unwrap_or_default().into(),
        )
    }
    /// The day an entry was read at its source.
    pub fn abgerufen(&self, k: &str) -> Option<String> {
        self.eintrag(k)
            .and_then(|e| e["quelle"]["abgerufen_am"].as_str().map(String::from))
    }
    pub fn text_opt(&self, k: &str) -> Option<String> {
        self.eintrag(k).and_then(|e| e["wert"].as_str()).map(String::from)
    }
    pub fn text(&self, k: &str) -> String {
        self.eintrag(k)
            .and_then(|e| e["wert"].as_str())
            .unwrap_or_else(|| panic!("rule data verwaltung lack {k}"))
            .to_string()
    }
    pub fn ganz(&self, k: &str) -> u32 {
        use rust_decimal::prelude::ToPrimitive;
        self.betrag(k)
            .to_u32()
            .unwrap_or_else(|| panic!("rule data verwaltung: {k} is no whole number"))
    }
    /// A text field of an entry other than `wert` (e.g. version).
    pub fn feld(&self, k: &str, feld: &str) -> Option<String> {
        self.eintrag(k).and_then(|e| e[feld].as_str()).map(String::from)
    }
    /// A list of texts of an entry (`feld`, e.g. abschnitte).
    pub fn liste(&self, k: &str, feld: &str) -> Vec<String> {
        self.eintrag(k)
            .and_then(|e| e[feld].as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect())
            .unwrap_or_default()
    }
    pub fn tage(&self, k: &str) -> Vec<String> {
        self.eintrag(k)
            .and_then(|e| e["tage"].as_array())
            .map(|a| a.iter().filter_map(|t| t.as_str().map(String::from)).collect())
            .unwrap_or_default()
    }
}

fn prozent(x: Betrag, satz: Betrag) -> Betrag {
    x * satz / Betrag::from(100)
}

fn abrunden_auf(x: Betrag, schritt: Betrag) -> Betrag {
    (x / schritt).floor() * schritt
}

fn volle_euro_ab(x: Betrag) -> Betrag {
    x.floor()
}

/// Cent fractions of the Solidaritätszuschlag stay out (it is cut, not rounded: vw-aus-007).
pub fn cent_ab(x: Betrag) -> Betrag {
    x.round_dp_with_strategy(2, RoundingStrategy::ToZero)
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Vorauszahlung {
    pub koerperschaftsteuer: Betrag,
    pub solidaritaetszuschlag: Betrag,
}

/// The Körperschaftsteuer per Termin from the tax of the last assessment: a quarter in full euros
/// down (§ 31 Abs. 1 Satz 2 KStG), none below the minimums of § 37 Abs. 5 EStG; the
/// Solidaritätszuschlag on it (§ 1 Abs. 4 SolzG: without those minimums).
pub fn vorauszahlung_kst(w: &Werte, jahressteuer: Betrag) -> Vorauszahlung {
    let termin = volle_euro_ab(jahressteuer / Betrag::from(4));
    let kst = if jahressteuer < w.betrag("kst_vorauszahlung_mindestens_jahr")
        || termin < w.betrag("kst_vorauszahlung_mindestens_termin")
    {
        Betrag::ZERO
    } else {
        termin
    };
    Vorauszahlung {
        koerperschaftsteuer: kst,
        solidaritaetszuschlag: cent_ab(prozent(kst, w.betrag("solidaritaetszuschlag_satz"))),
    }
}

/// The Gewerbesteuer per Termin: a quarter in full euros down, none below the minimum (§ 19 Abs. 2
/// and 5 GewStG).
pub fn vorauszahlung_gewst(w: &Werte, jahressteuer: Betrag) -> Betrag {
    let t = volle_euro_ab(jahressteuer / Betrag::from(4));
    if t < w.betrag("gewst_vorauszahlung_mindestens_termin") {
        Betrag::ZERO
    } else {
        t
    }
}

/// The statutory days of the prepayments of a year: (Steuer, Nr, day). `steuern` names the taxes
/// of the Mandant: gewerbesteuer, koerperschaftsteuer or einkommensteuer.
pub fn termine<'a>(w: &Werte, jahr: i32, steuern: &[&'a str]) -> Vec<(&'a str, usize, NaiveDate)> {
    let mut out = vec![];
    for steuer in steuern {
        let k = match *steuer {
            "gewerbesteuer" => "gewst_termine",
            "koerperschaftsteuer" => "kst_termine",
            _ => "est_termine",
        };
        for (i, t) in w.tage(k).iter().enumerate() {
            if let Ok(d) = NaiveDate::parse_from_str(&format!("{jahr}-{t}"), "%Y-%m-%d") {
                out.push((*steuer, i + 1, d));
            }
        }
    }
    out.sort_by_key(|x| x.2);
    out
}

/// The day a payment reminder goes out at the latest (vw-zahl-017; kb "Folgen für die Software",
/// Zahlungsweg): the lead time before the due day; without a SEPA-Lastschriftmandat no later than the
/// start of the second business day before it (§ 675s Abs. 1 BGB: one day to execute, one for the
/// cut-off or a paper order), also when the lead time is shorter.
pub fn erinnerung_am(
    faellig: NaiveDate,
    lastschrift: bool,
    vorlauf_tage: u64,
    geschaeftstag: impl Fn(NaiveDate) -> bool,
) -> NaiveDate {
    let vorlauf = faellig - Days::new(vorlauf_tage);
    match lastschrift {
        true => vorlauf,
        false => vorlauf.min(zweiter_geschaeftstag_vor(faellig, geschaeftstag)),
    }
}

/// The second business day before `faellig`.
pub fn zweiter_geschaeftstag_vor(faellig: NaiveDate, geschaeftstag: impl Fn(NaiveDate) -> bool) -> NaiveDate {
    let (mut d, mut n) = (faellig, 0);
    while n < 2 {
        d = d - Days::new(1);
        n += usize::from(geschaeftstag(d));
    }
    d
}

/// A Bankumsatz as the payment check reads it: day, signed amount, reference text, end-to-end
/// reference and the return reason the bank delivered (camt `RtrInf`).
pub struct Umsatz<'a> {
    pub tag: NaiveDate,
    pub betrag: Betrag,
    pub text: &'a str,
    pub ende_zu_ende: Option<&'a str>,
    pub rueckgabegrund: Option<&'a str>,
}

/// Where a payment by SEPA-Lastschrift stands.
#[derive(Debug, PartialEq, Eq)]
pub enum Lastschrift {
    /// No debit found and none confirmed: open, also after the due day (a rejected debit leaves no
    /// movement on the account).
    Offen,
    /// Debited on or after the due day, or confirmed by the person: made on the due day.
    Erledigt,
    /// A later credit brought the amount back: open again, with the bank's reason when given.
    Zurueck(Option<String>),
}

/// A payment by SEPA-Lastschrift (vw-zahl-017; kb "Folgen für die Software", Zahlungsweg) counts as
/// made on the due day (§ 224 Abs. 2 Nr. 3 AO) only once it was effectively collected: the debit of
/// the amount on or after the due day with the Steuernummer in its text, or the person's
/// confirmation. A later credit of the amount with the Steuernummer, or with a return reason and the
/// end-to-end reference of that debit, opens it again (AEAO zu § 224). `stnr` is normalized (`norm`).
pub fn lastschrift(
    faellig: NaiveDate,
    betrag: Betrag,
    stnr: &str,
    umsaetze: &[Umsatz],
    bestaetigt: bool,
) -> Lastschrift {
    let mit_stnr = |u: &Umsatz| !stnr.is_empty() && norm(u.text).contains(stnr);
    let abbuchung = umsaetze
        .iter()
        .find(|u| u.tag >= faellig && u.betrag == -betrag && mit_stnr(u));
    let zurueck = umsaetze.iter().find(|u| {
        u.tag >= abbuchung.map_or(faellig, |a| a.tag)
            && u.betrag == betrag
            && (mit_stnr(u)
                || u.rueckgabegrund.is_some()
                    && u.ende_zu_ende.is_some()
                    && u.ende_zu_ende == abbuchung.and_then(|a| a.ende_zu_ende))
    });
    match (zurueck, abbuchung.is_some() || bestaetigt) {
        (Some(u), _) => Lastschrift::Zurueck(u.rueckgabegrund.map(String::from)),
        (None, true) => Lastschrift::Erledigt,
        (None, false) => Lastschrift::Offen,
    }
}

/// Letters and digits in lower case: how a Steuernummer is found in a reference text.
pub fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Rows of the payment plan that are Fristen of their own (vw-zahl-019): Vorauszahlungen and the
/// payments a Bescheid sets with its own due day (Abschlusszahlung, increase of a Vorauszahlung); the
/// Sondervorauszahlung and the Kapitalertragsteuer of a distribution have the Frist of their Anmeldung.
pub fn eigene_zahlungsfrist(art: &str) -> bool {
    matches!(art, "vorauszahlung" | "bescheid")
}

/// Vorauszahlungen exist only with a Bescheid (vw-zahl-018; § 37 Abs. 3 Satz 1 EStG): without a
/// recorded one, one hint per Steuerart and year "record the Vorauszahlungsbescheid or confirm there is
/// none" instead of four Fristen without an amount, due the lead time before the first statutory day;
/// none once a Bescheid is recorded or its absence confirmed.
/// Who gets it (vw-zahl-021): every company for its Steuerarten with Vorauszahlungen; a natürliche
/// Person only with a Betrieb (Einkommensteuer, the Gewerbesteuer with a Gewerbebetrieb), see
/// `bescheid_hinweis_steuern`.
pub fn bescheid_hinweis_am(
    bescheid_erfasst: bool,
    keiner_bestaetigt: bool,
    erster_termin: NaiveDate,
    vorlauf_tage: u64,
) -> Option<NaiveDate> {
    (!bescheid_erfasst && !keiner_bestaetigt).then(|| erster_termin - Days::new(vorlauf_tage))
}

/// The Steuerarten that get the hint of `bescheid_hinweis_am` (vw-zahl-018, -021): of `steuern` (the
/// Steuerarten of the Mandant) those with Vorauszahlungen; for a natürliche Person (Einkommensteuer
/// among them) none without a Betrieb: Vorauszahlungen are the exception there (§ 37 Abs. 3 Satz 2
/// EStG), a yearly hint would have no cause.
pub fn bescheid_hinweis_steuern<'a>(steuern: &[&'a str], betrieb: bool) -> Vec<&'a str> {
    if steuern.contains(&"einkommensteuer") && !betrieb {
        return vec![];
    }
    steuern.iter().copied().filter(|s| *s != "umsatzsteuer").collect()
}

/// The Einkommensteuer per Termin of a natürliche Person from a yearly amount: a quarter, none
/// below the minimums of § 37 Abs. 5 Satz 1 EStG (the same entries the Körperschaftsteuer reads).
/// The plan takes the amount of the Bescheid; this checks a Bescheid and a forecast.
pub fn vorauszahlung_est(w: &Werte, jahressteuer: Betrag) -> Betrag {
    let termin = jahressteuer / Betrag::from(4);
    if jahressteuer < w.betrag("kst_vorauszahlung_mindestens_jahr")
        || termin < w.betrag("kst_vorauszahlung_mindestens_termin")
    {
        Betrag::ZERO
    } else {
        termin
    }
}

/// A Bescheid sets Einkommensteuer-Vorauszahlungen below the minimums of § 37 Abs. 5 Satz 1 EStG
/// (per Termin or in the year): the Finanzamt sets none such, so the Bescheid is to be checked.
pub fn est_unter_mindestbetrag(w: &Werte, je_termin: &[Betrag]) -> bool {
    let jahr: Betrag = je_termin.iter().sum();
    je_termin
        .iter()
        .any(|b| *b > Betrag::ZERO && *b < w.betrag("kst_vorauszahlung_mindestens_termin"))
        || (jahr > Betrag::ZERO && jahr < w.betrag("kst_vorauszahlung_mindestens_jahr"))
}

/// An increase of the Einkommensteuer-Vorauszahlungen is set only from a minimum (§ 37 Abs. 5
/// Satz 2 EStG): per Termin within the year, 5.000 Euro in all after its end.
pub fn erhoehung_zulaessig(w: &Werte, nach_ablauf: bool, betrag: Betrag) -> bool {
    betrag
        >= w.betrag(if nach_ablauf {
            "est_erhoehung_nach_ablauf_mindestens"
        } else {
            "kst_vorauszahlung_mindestens_termin"
        })
}

/// An increase after the end of the year adjusts its last Termin and is due one month after the
/// Bekanntgabe (§ 37 Abs. 4 EStG, § 108 Abs. 1 AO with § 188 Abs. 2 BGB), moved past weekends and
/// holidays by `verschieben`: (adjusted Termin, due day).
pub fn erhoehung_nach_ablauf(
    w: &Werte,
    jahr: i32,
    bekanntgabe: NaiveDate,
    verschieben: impl Fn(NaiveDate) -> NaiveDate,
) -> Option<(NaiveDate, NaiveDate)> {
    let letzter = termine(w, jahr, &["einkommensteuer"]).last()?.2;
    Some((letzter, verschieben(bekanntgabe + Months::new(1))))
}

/// The Solidaritätszuschlag on Einkommensteuer-Vorauszahlungen of a single assessment: none while
/// the year's sum stays within the Freigrenze (§ 3 Abs. 3 SolzG). Above it, whether the limit applies
/// to the year or the Termin turns the result: None, the amount of the Bescheid holds.
pub fn solidaritaetszuschlag_vorauszahlung(w: &Werte, je_termin: Betrag) -> Option<Betrag> {
    (je_termin * Betrag::from(4) <= w.betrag("solidaritaetszuschlag_freigrenze_einzel")).then_some(Betrag::ZERO)
}

/// Sonderausgaben and außergewöhnliche Belastungen of a forecast count only above the limit of § 37
/// Abs. 3 Satz 4 EStG, then in full (`summe`: of both spouses with Einzelveranlagung, R 37 EStR).
/// Vorsorgeaufwendungen are outside the sum and always count.
pub fn ansatz_satz_4(w: &Werte, summe: Betrag) -> Betrag {
    if summe > w.betrag("est_grenze_satz_4") {
        summe
    } else {
        Betrag::ZERO
    }
}

/// A forecast of the year in four equal parts, never by the course of the profit (H 37 EStH).
pub fn raten(jahr: Betrag) -> [Betrag; 4] {
    [cent_ab(jahr / Betrag::from(4)); 4]
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct GewerbesteuerPerson {
    /// Down to full 100 Euro.
    pub gewerbeertrag_abgerundet: Betrag,
    pub messbetrag: Betrag,
    pub gewerbesteuer: Betrag,
    /// None below the minimum of § 19 Abs. 5 GewStG.
    pub je_termin: Betrag,
}

/// The Gewerbesteuer of a natürliche Person from a Gewerbeertrag and the Hebesatz in Prozent: the
/// Freibetrag is deducted (never a threshold), the Messbetrag in full euros down, a quarter per Termin
/// (§ 11 Abs. 1 Satz 3 Nr. 1 und Abs. 2, § 19 Abs. 2 und 5 GewStG). Checks a Bescheid; the plan takes
/// the amounts of the Bescheid.
pub fn gewerbesteuer_person(w: &Werte, gewerbeertrag: Betrag, hebesatz: Betrag) -> GewerbesteuerPerson {
    let e = abrunden_auf(gewerbeertrag.max(Betrag::ZERO), w.betrag("gewerbeertrag_abrundung"));
    let mess = volle_euro_ab(prozent(
        (e - w.betrag("gewerbeertrag_freibetrag_natuerliche_person")).max(Betrag::ZERO),
        w.betrag("gewerbesteuer_messzahl"),
    ));
    let steuer = cent_ab(prozent(mess, hebesatz));
    GewerbesteuerPerson {
        gewerbeertrag_abgerundet: e,
        messbetrag: mess,
        gewerbesteuer: steuer,
        je_termin: vorauszahlung_gewst(w, steuer),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weg {
    Ueberweisung,
    Lastschrift,
    Scheck,
    Bar,
}

/// The day a payment counts as made (§ 224 Abs. 2 AO): the credit, the due day with a SEPA
/// mandate, three days after a cheque arrived.
pub fn tag_der_zahlung(w: &Werte, weg: Weg, faellig: NaiveDate, datum: NaiveDate) -> NaiveDate {
    match weg {
        Weg::Lastschrift => faellig,
        Weg::Scheck => datum + Days::new(w.ganz("scheck_tage").into()),
        Weg::Ueberweisung | Weg::Bar => datum,
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Saeumnis {
    pub dritter_tag: NaiveDate,
    /// The end of the three days after the shift of § 108 Abs. 3 AO; none without a Schonfrist
    /// (cash and cheque).
    pub ende_der_schonfrist: Option<NaiveDate>,
    pub angefangene_monate: u32,
    pub abgerundet: Betrag,
    pub je_monat: Betrag,
    pub saeumniszuschlag: Betrag,
}

/// The first day of month `n` (from 1) of default: the day after the due day, counted by § 188
/// Abs. 2 and 3 BGB.
pub fn monatsbeginn(faellig: NaiveDate, n: u32) -> NaiveDate {
    (faellig + Months::new(n - 1)) + Days::new(1)
}

/// The Säumniszuschlag on `betrag` due on `faellig` and paid (§ 224 Abs. 2 AO) on `gezahlt`.
/// `verschieben` moves the end of the Schonfrist past weekends and holidays. A late Anmeldung lets
/// default begin only after its receipt (`eingang`, AEAO zu § 240).
pub fn saeumniszuschlag(
    w: &Werte,
    betrag: Betrag,
    faellig: NaiveDate,
    eingang: Option<NaiveDate>,
    gezahlt: NaiveDate,
    weg: Weg,
    verschieben: impl Fn(NaiveDate) -> NaiveDate,
) -> Saeumnis {
    let faellig = eingang.map_or(faellig, |e| e.max(faellig));
    let dritter_tag = faellig + Days::new(w.ganz("schonfrist_tage").into());
    let ende = (!matches!(weg, Weg::Scheck | Weg::Bar)).then(|| verschieben(dritter_tag));
    let abgerundet = abrunden_auf(betrag, w.betrag("saeumniszuschlag_abrundung"));
    let je_monat = prozent(abgerundet, w.betrag("saeumniszuschlag_satz"));
    let frei = gezahlt <= faellig || ende.is_some_and(|e| gezahlt <= e);
    let monate = if frei {
        0
    } else {
        (1..).take_while(|n| monatsbeginn(faellig, *n) <= gezahlt).count() as u32
    };
    Saeumnis {
        dritter_tag,
        ende_der_schonfrist: ende,
        angefangene_monate: monate,
        abgerundet,
        je_monat,
        saeumniszuschlag: je_monat * Betrag::from(monate),
    }
}

/// The start of the interest run for the tax of `jahr` (§ 233a Abs. 2 Satz 1 AO; the transition
/// of Art. 97 § 36 Abs. 3 EGAO as rule data).
pub fn zinslaufbeginn(w: &Werte, jahr: i32) -> Option<NaiveDate> {
    if let Some(d) = w.tage(&format!("zinslauf_beginn_{jahr}")).first() {
        return d.parse().ok();
    }
    NaiveDate::from_ymd_opt(jahr + 1, 1, 1).map(|d| d + Months::new(w.ganz("zinslauf_karenz_monate")))
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Zinsen {
    pub zinslaufbeginn: NaiveDate,
    pub volle_monate: u32,
    pub abgerundet: Betrag,
    pub rechnerisch: Betrag,
    /// Set only from the minimum on, in full euros in the taxpayer's favour (§ 239 Abs. 2 AO).
    pub zinsen: Betrag,
}

/// Interest on a back payment of the tax of `jahr` assessed on `bekanntgabe` (§§ 233a, 238 AO).
pub fn nachzahlungszinsen(w: &Werte, jahr: i32, unterschied: Betrag, bekanntgabe: NaiveDate) -> Option<Zinsen> {
    let beginn = zinslaufbeginn(w, jahr)?;
    let monate = (1..)
        .take_while(|n| bekanntgabe >= beginn + Months::new(*n) - Days::new(1))
        .count() as u32;
    let abgerundet = abrunden_auf(unterschied.max(Betrag::ZERO), w.betrag("zinsen_abrundung"));
    let rechnerisch = prozent(abgerundet, w.betrag("zinsen_satz_monat")) * Betrag::from(monate);
    let z = volle_euro_ab(rechnerisch);
    Some(Zinsen {
        zinslaufbeginn: beginn,
        volle_monate: monate,
        abgerundet,
        rechnerisch,
        zinsen: if z < w.betrag("zinsen_mindestens") {
            Betrag::ZERO
        } else {
            z
        },
    })
}

/// The Verspätungszuschlag of a yearly return per started month (§ 152 Abs. 5 Satz 2, Abs. 10 AO).
/// None where the tax does not exceed the prepayments: then it is not mandatory (Abs. 3 Nr. 3) and
/// the Finanzamt decides.
pub fn verspaetungszuschlag(
    w: &Werte,
    festgesetzt: Betrag,
    vorauszahlungen: Betrag,
    monate: u32,
) -> Option<(Betrag, Betrag)> {
    let rest = festgesetzt - vorauszahlungen;
    if rest <= Betrag::ZERO {
        return None;
    }
    let je =
        prozent(rest, w.betrag("verspaetungszuschlag_satz")).max(w.betrag("verspaetungszuschlag_mindestens_monat"));
    Some((
        je,
        volle_euro_ab(je * Betrag::from(monate)).min(w.betrag("verspaetungszuschlag_hoechstens")),
    ))
}

/// Whether a tax can be deferred (§ 222 Satz 3 und 4 AO): a tax a third party withholds never;
/// any other only in principle, and whether is the person's matter.
pub fn stundbar(steuer: &str) -> Option<bool> {
    let s = steuer.to_lowercase();
    if s.contains("kapitalertragsteuer") || s.contains("lohnsteuer") {
        Some(false)
    } else {
        None
    }
}

/// The adjusted Vorauszahlungen of a running year rest on a forecast: the product prepares the
/// figures the person confirms and never proposes the amount (kb, "Folgen für die Software").
pub fn anpassung_vorschlagen() -> Error {
    Error::new(
        Code::Conflict,
        "an adjustment of the Vorauszahlungen rests on your forecast of the year; that depends on your case",
    )
    .de("Eine Anpassung der Vorauszahlungen beruht auf deiner Erwartung für das Jahr; das hängt von deinem Fall ab.")
    .next("Enter the tax you expect; the Antrag is prepared from it.")
    .next_de("Die erwartete Steuer eingeben; daraus wird der Antrag vorbereitet")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monat_endet_am_monatsletzten() {
        let d = NaiveDate::from_ymd_opt(2027, 1, 31).unwrap();
        assert_eq!(monatsbeginn(d, 2), NaiveDate::from_ymd_opt(2027, 3, 1).unwrap());
    }

    /// Umsatzsteuer as a word, never inside another one, never beside the Lohnsteuer.
    #[test]
    fn a_text_names_the_umsatzsteuer_as_a_word() {
        let p = |t| umsatzsteuer_zeitraum(t, false);
        assert_eq!(p("UST 08/2026").as_deref(), Some("2026-08"));
        for t in ["LOHNSTEUER AUGUST 08/2026", "INDUSTRIE 04/2026", "LST UST 08/2026"] {
            assert_eq!(p(t), None, "{t}");
        }
        // One amount of two taxes is read by a person; a tax is a word, not a part of a name.
        for t in [
            "LOHN- UND UMSATZSTEUER 08/2026",
            "LOHN/UMSATZSTEUER 08/2026",
            "L-ST/UST 08/2026",
            "L.ST UST 08/2026",
            "UST 08/2026 SOLZ KIST",
            "VAT UST WAGE TAX 08/2026",
            "UST GEWST 08/2026",
            "UST KÖRPERSCHAFTSTEUER 08/2026",
        ] {
            assert_eq!(p(t), None, "{t}");
        }
        assert_eq!(p("UST 08/2026 FA SCHLESWIG-HOLSTEIN").as_deref(), Some("2026-08"));
    }
}

/// The period of a Voranmeldung a payment of the Finanzamt names in its text ("UMS.ST 04/2026 ERSTATT."), as
/// the Meldungen name it: a two-digit month for a monthly filer (MM/YYYY, MMYY), the quarter as 41 to 44 with
/// the year or in words for a quarterly one. Everything else is read by a person (kb verwaltung/steuerzahlungen-
/// und-vorauszahlungen.md, "Zeitraum im Verwendungszweck"; one digit may mean a month or a quarter). Only a text
/// that names the Umsatzsteuer.
pub fn umsatzsteuer_zeitraum(text: &str, quarterly: bool) -> Option<String> {
    let t = text.to_uppercase();
    // As words: "AUGUST" names no Umsatzsteuer, "HOLSTEIN" no Lohnsteuer. A text that names another tax too is read
    // by a person.
    let named = |w: &str| matches!(w, "UST" | "USTVA" | "UMS.ST" | "UMSST" | "U-ST") || w.starts_with("UMSATZST");
    let other = |w: &str| {
        matches!(
            w,
            "LST" | "L-ST" | "L.ST" | "KST" | "K-ST" | "EST" | "E-ST" | "WAGE" | "PAYROLL" | "SOLI"
        ) || [
            "LOHN",
            "SOLZ",
            "SOLIDARIT",
            "KIST",
            "KIRCHENST",
            "GEWST",
            "GEWERBEST",
            "KÖRPERSCHAFTST",
            "KOERPERSCHAFTST",
            "EINKOMMENST",
            "KAPEST",
            "KAPITALERTRAGST",
        ]
        .iter()
        .any(|x| w.starts_with(x))
    };
    let tax: Vec<&str> = t
        .split(|c: char| c.is_whitespace() || "/,;:+&".contains(c))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .collect();
    if !tax.iter().any(|w| named(w)) || tax.iter().any(|w| other(w)) {
        return None;
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    let year = |y: &str| {
        (y.len() == 4)
            .then(|| y.parse::<i32>().ok())
            .flatten()
            .filter(|y| (2000..2100).contains(y))
    };
    words.iter().enumerate().find_map(|(i, w)| {
        let digits = |x: &str| x.bytes().all(|b| b.is_ascii_digit());
        let (p, y) = match w.split_once('/') {
            Some((p, y)) if p.len() == 2 && digits(p) => (p.parse::<u32>().ok()?, year(y)?),
            None if w.len() == 4 && digits(w) && !w.starts_with("20") => {
                (w[..2].parse().ok()?, year(&format!("20{}", &w[2..]))?)
            }
            None if quarterly => {
                let q = w.strip_suffix('.').and_then(|q| q.parse::<u32>().ok())?;
                let named = words
                    .get(i + 1)
                    .is_some_and(|x| matches!(*x, "VIERTELJAHR" | "QUARTAL"));
                (named.then_some(q + 40)?, year(words.get(i + 2)?)?)
            }
            _ => return None,
        };
        match p {
            1..=12 if !quarterly => Some(format!("{y}-{p:02}")),
            41..=44 if quarterly => Some(format!("{y}-Q{}", p - 40)),
            _ => None,
        }
    })
}

/// Where an amount of the Finanzamt for a Voranmeldung filed outside the product is booked (kb
/// verwaltung/steuerzahlungen-und-vorauszahlungen.md, "Erstattung oder Zahlung zu einer außerhalb des
/// Programms abgegebenen Anmeldung"; catalog vw-zahl-023): against the opening claim up to its balance,
/// the rest on the prepayments, never income; asked when a part is covered neither by a claim nor by Vorgänge.
#[derive(Debug, PartialEq, Eq)]
pub struct Gegenkonto {
    pub anfangsbestand: Betrag,
    pub vorauszahlungen: Betrag,
    pub rueckfrage: bool,
}

pub fn gegenkonto(betrag: Betrag, anfangsbestand: Betrag, vorgaenge_gebucht: bool) -> Gegenkonto {
    let auf = betrag.min(anfangsbestand.max(Betrag::ZERO));
    Gegenkonto {
        anfangsbestand: auf,
        vorauszahlungen: betrag - auf,
        rueckfrage: betrag > auf && !vorgaenge_gebucht,
    }
}
