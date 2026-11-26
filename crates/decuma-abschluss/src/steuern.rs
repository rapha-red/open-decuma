//! The calculation core of the Steuerrückstellungen (kb jahresabschluss/abschlussbuchungen.md,
//! section 9, Rechenweg): from the result before income taxes, Gewerbesteuer by the Hebesatz of the
//! Gemeinde, Körperschaftsteuer and Solidaritätszuschlag, less the Vorauszahlungen booked in the
//! year; a negative amount is a claim. Rates and rounding are rule data (`abschluss`
//! `ertragsteuern`). The optional inputs (corrections outside the balance sheet, additions,
//! reductions) stay empty in Year-end 1; the schemes of Year-end 2 fill them. The loss carried
//! forward is an Angabe of the last Feststellungsbescheid (§ 10d Abs. 4 EStG, § 10a Satz 6 GewStG);
//! while it is not known a tax it could change is not computed.

use decuma_core::Betrag;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The rates of one year (rule data `abschluss` `ertragsteuern`).
#[derive(Clone, Debug)]
pub struct Saetze {
    pub koerperschaftsteuer: Betrag,
    pub solidaritaetszuschlag: Betrag,
    pub steuermesszahl: Betrag,
    pub gewerbeertrag_rundung: Betrag,
    pub mindesthebesatz: Betrag,
    pub hinzurechnung: Hinzurechnung,
    /// § 10d Abs. 2 Satz 1 EStG (with § 8 Abs. 1 KStG).
    pub verlustabzug: Mindestbesteuerung,
    /// § 10a Satz 1 und 2 GewStG.
    pub gewerbeverlust: Mindestbesteuerung,
}

/// A loss carried forward is deducted in full up to the base, above it up to a share of the rest.
#[derive(Clone, Copy, Debug)]
pub struct Mindestbesteuerung {
    pub sockel: Betrag,
    pub prozent: Betrag,
}

/// § 8 Nr. 1 GewStG: the share of each kind of expense, the allowance and the quarter.
#[derive(Clone, Debug, Deserialize)]
pub struct Hinzurechnung {
    pub freibetrag: Betrag,
    pub anteil: Betrag,
    pub zinsen: Betrag,
    pub renten: Betrag,
    pub stille_gesellschaft: Betrag,
    pub miete_beweglich: Betrag,
    pub miete_unbeweglich: Betrag,
    #[serde(rename = "permissions")]
    pub rechte: Betrag,
}

fn prozent(e: &[Value], s: &str) -> Option<Betrag> {
    let e = e.iter().find(|e| e["key"] == s)?;
    e["percent"].as_str().or(e["amount"].as_str())?.parse().ok()
}

fn mindest(e: &[Value], s: &str) -> Option<Mindestbesteuerung> {
    let e = e.iter().find(|e| e["key"] == s)?;
    let f = |k: &str| e[k].as_str()?.parse().ok();
    Some(Mindestbesteuerung {
        sockel: f("sockel")?,
        prozent: f("prozent")?,
    })
}

impl Saetze {
    /// From the entries of the rule data version.
    pub fn aus(e: &[Value]) -> Option<Self> {
        let h = e.iter().find(|e| e["key"] == "hinzurechnung")?;
        Some(Saetze {
            koerperschaftsteuer: prozent(e, "koerperschaftsteuer")?,
            solidaritaetszuschlag: prozent(e, "solidaritaetszuschlag")?,
            steuermesszahl: prozent(e, "steuermesszahl")?,
            gewerbeertrag_rundung: prozent(e, "gewerbeertrag_rundung")?,
            mindesthebesatz: prozent(e, "mindesthebesatz")?,
            hinzurechnung: serde_json::from_value(h.clone()).ok()?,
            verlustabzug: mindest(e, "mindestbesteuerung")?,
            gewerbeverlust: mindest(e, "gewerbeverlust")?,
        })
    }
}

/// The expenses § 8 Nr. 1 GewStG adds back, as booked (Year-end 2 reads them from the Konten).
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Finanzierungsentgelte {
    #[serde(default)]
    pub zinsen: Betrag,
    #[serde(default)]
    pub renten: Betrag,
    #[serde(default)]
    pub stille_gesellschaft: Betrag,
    #[serde(default)]
    pub miete_beweglich: Betrag,
    #[serde(default)]
    pub miete_unbeweglich: Betrag,
    #[serde(default)]
    #[serde(rename = "permissions")]
    pub rechte: Betrag,
}

/// The Vorauszahlungen booked in the year, per tax.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Vorauszahlungen {
    pub koerperschaftsteuer: Betrag,
    pub solidaritaetszuschlag: Betrag,
    pub gewerbesteuer: Betrag,
}

/// What the calculation reads.
#[derive(Clone, Debug, Default)]
pub struct Eingaben {
    /// Saldo of the Erfolgskonten without the income taxes, after every other closing entry.
    pub ergebnis_vor_ertragsteuern: Betrag,
    /// Percent; None: no Gewerbesteuer is computed (the Hebesatz is asked, never assumed).
    pub hebesatz: Option<Betrag>,
    pub vorauszahlungen: Vorauszahlungen,
    /// Year-end 2: corrections outside the balance sheet (KSt), additions and reductions (GewSt).
    /// Empty here.
    pub korrekturen_koerperschaftsteuer: Betrag,
    pub finanzierungsentgelte: Finanzierungsentgelte,
    pub kuerzungen_gewerbesteuer: Betrag,
    /// The remaining loss carried forward of the Körperschaftsteuer and the Gewerbeverlust of the
    /// last Feststellungsbescheid. None: not known.
    pub verlustvortrag: Option<Betrag>,
    pub fehlbetrag: Option<Betrag>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Gewerbesteuer {
    pub summe_finanzierungsanteile: Betrag,
    pub hinzurechnung: Betrag,
    /// Rounded down to full 100 euro (§ 11 Abs. 1 Satz 3 GewStG).
    pub gewerbeertrag: Betrag,
    /// Rounded down to full euro (R 14.1 Satz 3 GewStR 2009).
    pub steuermessbetrag: Betrag,
    /// None without a Hebesatz.
    pub steuer: Option<Betrag>,
}

/// None stands for "not computed": the Gewerbesteuer while the Gewerbeverlust is not known and the
/// Gewerbeertrag before it is positive, the Körperschaftsteuer likewise with the loss carried forward.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Ergebnis {
    pub gewerbesteuer: Option<Gewerbesteuer>,
    pub kuerzung_gewerbeverlust: Option<Betrag>,
    pub verlustabzug: Option<Betrag>,
    pub zu_versteuerndes_einkommen: Option<Betrag>,
    /// Full euro, rounded down (§ 31 Abs. 1 Satz 2 KStG).
    pub koerperschaftsteuer: Option<Betrag>,
    /// Fractions of a cent dropped (§ 4 Satz 3 SolzG).
    pub solidaritaetszuschlag: Option<Betrag>,
    /// Steuer minus Vorauszahlung; negative is a claim (sonstige Vermögensgegenstände).
    pub rueckstellung_gewerbesteuer: Option<Betrag>,
    pub rueckstellung_koerperschaftsteuer: Option<Betrag>,
    pub rueckstellung_solidaritaetszuschlag: Option<Betrag>,
}

fn ab(b: Betrag, auf: Betrag) -> Betrag {
    (b / auf).floor() * auf
}

/// A Hebesatz below the minimum of the Erhebungszeitraum does not exist by statute: it is an input
/// error, refused and asked again, never computed with nor silently raised (kb gewerbesteuer-
/// erklaerung.md, "Hebesatz, Zerlegung").
pub fn hebesatz_pruefen(hebesatz: Betrag, s: &Saetze) -> Result<(), Betrag> {
    if hebesatz < s.mindesthebesatz {
        Err(s.mindesthebesatz)
    } else {
        Ok(())
    }
}

/// The loss deduction with the minimum taxation: min(Vortrag; Sockel + Prozent of the rest).
/// None when the rate is needed and not given.
pub fn mindestabzug(vortrag: Betrag, gesamtbetrag: Betrag, sockel: Betrag, prozent: Option<Betrag>) -> Option<Betrag> {
    let g = gesamtbetrag.max(Betrag::ZERO);
    if vortrag <= sockel || g <= sockel {
        return Some(vortrag.min(g));
    }
    let p = prozent?;
    Some(vortrag.min(sockel + (g - sockel) * p / Betrag::ONE_HUNDRED))
}

/// The deduction of a loss carried forward from a base (kb koerperschaftsteuer-erklaerung.md and
/// gewerbesteuer-erklaerung.md, the formulas): nothing from a base of zero or less, whatever the
/// Vortrag; otherwise None while the Vortrag is not known.
pub fn verlustabzug(vortrag: Option<Betrag>, basis: Betrag, m: &Mindestbesteuerung) -> Option<Betrag> {
    if basis <= Betrag::ZERO {
        return Some(Betrag::ZERO);
    }
    mindestabzug(vortrag?, basis, m.sockel, Some(m.prozent))
}

/// The loss carried forward of one tax for the Steuerrückstellung (kb jahresabschluss/
/// abschlussbuchungen.md, Abschnitt 9, "Verlustvortrag in der Rückstellung", Nummern 1 to 4): (used,
/// proposed). The founding year deducts nothing without a question; a recorded Feststellungsbescheid
/// of the previous year is used as it is; otherwise nothing is used (no provision) and the remaining
/// amount of the previous year's return computed in Decuma, if any, is proposed for the person to
/// confirm. The books' Jahresfehlbetrag is never proposed.
pub fn vortrag(
    gruendungsjahr: bool,
    bescheid: Option<Betrag>,
    erklaerung_vorjahr: Option<Betrag>,
) -> (Option<Betrag>, Option<Betrag>) {
    match (gruendungsjahr, bescheid) {
        (true, _) => (Some(Betrag::ZERO), None),
        (false, Some(b)) => (Some(b), None),
        (false, None) => (None, erklaerung_vorjahr),
    }
}

/// Gewerbesteuer of a Gewerbeertrag before rounding.
pub fn gewerbesteuer(vor_rundung: Betrag, hebesatz: Option<Betrag>, s: &Saetze) -> (Betrag, Betrag, Option<Betrag>) {
    let ertrag = ab(vor_rundung.max(Betrag::ZERO), s.gewerbeertrag_rundung);
    let mess = (ertrag * s.steuermesszahl / Betrag::ONE_HUNDRED).floor();
    let steuer = hebesatz.map(|h| (mess * h / Betrag::ONE_HUNDRED).round_dp_with_strategy(2, RoundingStrategy::ToZero));
    (ertrag, mess, steuer)
}

/// Körperschaftsteuer of a zu versteuerndes Einkommen and the Solidaritätszuschlag on it.
pub fn koerperschaftsteuer(zve: Betrag, s: &Saetze) -> (Betrag, Betrag) {
    let kst = (zve.max(Betrag::ZERO) * s.koerperschaftsteuer / Betrag::ONE_HUNDRED).floor();
    (kst, solidaritaetszuschlag(kst, s))
}

pub fn solidaritaetszuschlag(kst: Betrag, s: &Saetze) -> Betrag {
    (kst * s.solidaritaetszuschlag / Betrag::ONE_HUNDRED).round_dp_with_strategy(2, RoundingStrategy::ToZero)
}

/// The sum of the Finanzierungsanteile and the addition of § 8 Nr. 1 GewStG.
pub fn hinzurechnung(f: &Finanzierungsentgelte, h: &Hinzurechnung) -> (Betrag, Betrag) {
    let summe = f.zinsen * h.zinsen
        + f.renten * h.renten
        + f.stille_gesellschaft * h.stille_gesellschaft
        + f.miete_beweglich * h.miete_beweglich
        + f.miete_unbeweglich * h.miete_unbeweglich
        + f.rechte * h.rechte;
    (summe, ((summe - h.freibetrag).max(Betrag::ZERO) * h.anteil).round_dp(2))
}

/// The whole calculation. Since the income taxes are not deductible (§ 10 Nr. 2 KStG, § 4 Abs. 5b
/// EStG), the base is the result before them; no iteration is needed.
pub fn berechnen(e: &Eingaben, s: &Saetze) -> Ergebnis {
    let (summe, hinzu) = hinzurechnung(&e.finanzierungsentgelte, &s.hinzurechnung);
    let gewinn = e.ergebnis_vor_ertragsteuern + e.korrekturen_koerperschaftsteuer;
    let abzug = verlustabzug(e.verlustvortrag, gewinn, &s.verlustabzug);
    let zve = abzug.map(|a| gewinn - a);
    // The loss deduction of § 10d EStG does not reduce the Gewinn aus Gewerbebetrieb (R 7.1 Abs. 4
    // Satz 2 GewStR 2009); the Gewerbeverlust is its own deduction.
    let massgebend = gewinn + hinzu - e.kuerzungen_gewerbesteuer;
    let kuerzung = verlustabzug(e.fehlbetrag, massgebend, &s.gewerbeverlust);
    let gew = kuerzung.map(|k| {
        let (ertrag, mess, steuer) = gewerbesteuer(massgebend - k, e.hebesatz, s);
        Gewerbesteuer {
            summe_finanzierungsanteile: summe,
            hinzurechnung: hinzu,
            gewerbeertrag: ertrag,
            steuermessbetrag: mess,
            steuer,
        }
    });
    let ks = zve.map(|z| koerperschaftsteuer(z, s));
    let v = e.vorauszahlungen;
    Ergebnis {
        rueckstellung_gewerbesteuer: gew.as_ref().and_then(|g| g.steuer).map(|g| g - v.gewerbesteuer),
        gewerbesteuer: gew,
        kuerzung_gewerbeverlust: kuerzung,
        verlustabzug: abzug,
        zu_versteuerndes_einkommen: zve,
        koerperschaftsteuer: ks.map(|k| k.0),
        solidaritaetszuschlag: ks.map(|k| k.1),
        rueckstellung_koerperschaftsteuer: ks.map(|k| k.0 - v.koerperschaftsteuer),
        rueckstellung_solidaritaetszuschlag: ks.map(|k| k.1 - v.solidaritaetszuschlag),
    }
}
