//! Werbungskosten of the Arbeitnehmer (kb `einkommensteuer/anlage-n-arbeitnehmer.md`),
//! Sonderausgaben, außergewöhnliche Belastungen, § 35a EStG, Kinder and the Entlastungsbetrag
//! (kb `einkommensteuer/sonderausgaben-vorsorge-kinder.md`).

use rust_decimal::Decimal;
use serde::Serialize;

use crate::{Fehlt, Parameter, cent, dec, euro_ab, tarif};

const Z: Decimal = Decimal::ZERO;

// --- Anlage N ---------------------------------------------------------------------------------

/// Entfernungspauschale: Arbeitstage times full kilometres, 2025 0,30 for the first 20 and 0,38
/// from the 21st, 2026 0,38 throughout; capped at 4.500 Euro unless an own or provided Kraftwagen
/// is used (§ 9 Abs. 1 Satz 3 Nr. 4 EStG).
pub fn entfernungspauschale(p: &Parameter, km: i64, tage: i64, kraftwagen: bool) -> Result<Decimal, Fehlt> {
    let a = |f| p.d("arbeitnehmer", f);
    let je_tag = dec(km.min(20)) * a("km_bis_20")? + dec((km - 20).max(0)) * a("km_ab_21")?;
    let summe = dec(tage) * je_tag;
    Ok(if kraftwagen {
        summe
    } else {
        summe.min(a("hoechstbetrag_ohne_kraftwagen")?)
    })
}

/// Public transport: the actual cost where it exceeds the Pauschale (§ 9 Abs. 2 Satz 2 EStG).
pub fn wege_angesetzt(pauschale: Decimal, ticketkosten: Decimal) -> Decimal {
    pauschale.max(ticketkosten)
}

/// Tagespauschale: 6 Euro per day, at most 1.260 Euro (§ 4 Abs. 5 Satz 1 Nr. 6c EStG).
pub fn tagespauschale(p: &Parameter, tage: i64) -> Result<Decimal, Fehlt> {
    Ok((dec(tage) * p.d("arbeitnehmer", "tagespauschale")?).min(p.d("arbeitnehmer", "tagespauschale_hoechstens")?))
}

/// Werbungskosten as deducted: the proven ones or the Arbeitnehmer-Pauschbetrag, the latter only up
/// to the wages (§ 9a Satz 1 Nr. 1 Buchst. a, Satz 2 EStG). Union dues (§ 9 Abs. 1 Satz 3 Nr. 3
/// EStG) are proven Werbungskosten; where the rule data of the year says so (§ 9a Satz 3 EStG, from
/// 2026) they are deducted besides the Pauschbetrag, the limit of Satz 2 not applying to them.
pub fn werbungskosten_n(
    p: &Parameter,
    arbeitslohn: Decimal,
    nachgewiesen: Decimal,
    union_dues: Decimal,
) -> Result<Decimal, Fehlt> {
    let pb = p.d("arbeitnehmer", "pauschbetrag")?.min(arbeitslohn);
    let neben = p
        .wert("werbungskosten_9a", "gewerkschaft_neben_pauschbetrag")?
        .as_bool()
        .ok_or_else(|| Fehlt("werbungskosten_9a.gewerkschaft_neben_pauschbetrag".into()))?;
    Ok(if neben {
        nachgewiesen.max(pb) + union_dues
    } else {
        (nachgewiesen + union_dues).max(pb)
    })
}

// --- Vorsorge ---------------------------------------------------------------------------------

/// Altersvorsorge: contributions with the employer's share up to the Höchstbetrag (doubled for
/// spouses assessed together), minus the tax-free employer's share (§ 10 Abs. 3 EStG).
pub fn altersvorsorge(
    p: &Parameter,
    arbeitnehmer: Decimal,
    arbeitgeber: Decimal,
    weitere: Decimal,
    zusammen: bool,
) -> Result<(Decimal, Decimal, Decimal), Fehlt> {
    let hb = p.d("altersvorsorge", "hoechstbetrag")? * if zusammen { dec(2) } else { dec(1) };
    let summe = arbeitnehmer + arbeitgeber + weitere;
    Ok((summe, hb, (summe.min(hb) - arbeitgeber).max(Z)))
}

/// Basis-Kranken- und Pflegeversicherung: the health insurance contribution minus 4 Prozent where
/// it gives a right to Krankengeld, plus the Pflegeversicherung (§ 10 Abs. 1 Nr. 3 Buchst. a Satz 4).
pub fn basisbeitraege(p: &Parameter, kv: Decimal, krankengeld: bool, pv: Decimal) -> Result<Decimal, Fehlt> {
    let k = if krankengeld {
        kv - cent(kv * p.d("vorsorge", "krankengeld_kuerzung")?)
    } else {
        kv
    };
    Ok(k + pv)
}

/// Höchstbetrag of § 10 Abs. 4 Satz 1 and 2 EStG for one person: 1.900 Euro with tax-free employer
/// or pension-fund payments towards the health insurance, else 2.800 Euro.
pub fn vorsorge_hoechstbetrag(p: &Parameter, mit_zuschuss: bool) -> Result<Decimal, Fehlt> {
    p.d(
        "vorsorge",
        if mit_zuschuss {
            "hoechstbetrag_mit_zuschuss"
        } else {
            "hoechstbetrag"
        },
    )
}

/// The Höchstbetrag for a person (#130 clarification, kb sonderausgaben-vorsorge-kinder.md): 1.900
/// Euro with wages (employer share), with a subsidy or contribution share of the gesetzliche
/// Rentenversicherung, Beihilfe, or family insurance without own contributions, also for part of
/// the year (`zuschuss`); otherwise 2.800 Euro. Unknown facts: a Rückfrage when the answer changes
/// the deduction.
pub fn vorsorge_hoechstbetrag_fuer(
    p: &Parameter,
    mit_lohn: bool,
    zuschuss: Option<bool>,
    basis: Decimal,
    sonstige: Decimal,
) -> Result<Result<Decimal, crate::Offen>, Fehlt> {
    match (mit_lohn, zuschuss) {
        (true, _) => Ok(Ok(vorsorge_hoechstbetrag(p, true)?)),
        (false, Some(z)) => Ok(Ok(vorsorge_hoechstbetrag(p, z)?)),
        (false, None) => {
            let (h1, h2) = (vorsorge_hoechstbetrag(p, true)?, vorsorge_hoechstbetrag(p, false)?);
            if vorsorge(basis, sonstige, h1).0 == vorsorge(basis, sonstige, h2).0 {
                Ok(Ok(h1))
            } else {
                Ok(Err(crate::veranlagung::VORSORGE_ZUSCHUSS_FRAGE))
            }
        }
    }
}

/// Kranken-, Pflege- and sonstige Vorsorge: the Basisbeiträge always in full; sonstige Vorsorge only
/// as far as the sum stays within the Höchstbetrag (§ 10 Abs. 4 Satz 4 EStG). Returns the deduction
/// and the part of the sonstige Vorsorge that has an effect.
pub fn vorsorge(basis: Decimal, sonstige: Decimal, hoechstbetrag: Decimal) -> (Decimal, Decimal) {
    let abzug = basis.max((basis + sonstige).min(hoechstbetrag));
    (abzug, abzug - basis)
}

// --- Sonderausgaben ---------------------------------------------------------------------------

/// Kinderbetreuungskosten per child: 80 Prozent, at most 4.800 Euro, only with an invoice and a
/// payment to the provider's account (§ 10 Abs. 1 Nr. 5 EStG).
pub fn kinderbetreuung(p: &Parameter, aufwendungen: Decimal, ueberweisung: bool) -> Result<Decimal, Fehlt> {
    if !ueberweisung {
        return Ok(Z);
    }
    Ok(cent(aufwendungen * p.d("sonderausgaben", "kinderbetreuung_satz")?)
        .min(p.d("sonderausgaben", "kinderbetreuung_hoechstens")?))
}

/// Spenden up to 20 Prozent of the Gesamtbetrag der Einkünfte; the rest is carried forward
/// (§ 10b Abs. 1 Satz 1, 9 und 10 EStG). Returns (deduction, carried forward).
pub fn spenden(p: &Parameter, gde: Decimal, spenden: Decimal) -> Result<(Decimal, Decimal), Fehlt> {
    let grenze = cent(gde.max(Z) * p.d("sonderausgaben", "spenden_satz")?);
    let abzug = spenden.min(grenze);
    Ok((abzug, spenden - abzug))
}

/// Sonderausgaben-Pauschbetrag: 36 Euro, 72 Euro for spouses assessed together, unless the
/// Sonderausgaben it covers are higher (§ 10c EStG; not for Vorsorge).
pub fn sonderausgaben_pauschbetrag(p: &Parameter, zusammen: bool) -> Result<Decimal, Fehlt> {
    Ok(p.d("sonderausgaben", "pauschbetrag")? * if zusammen { dec(2) } else { dec(1) })
}

// --- Außergewöhnliche Belastungen -------------------------------------------------------------

/// Zumutbare Belastung, staggered (H 33.1 bis 33.4 EStH, BFH VI R 75/14): the amount per step and
/// the sum rounded down to full euro (§ 33 Abs. 3 EStG; rounding a versioned parameter).
pub fn zumutbare_belastung(
    p: &Parameter,
    gde: Decimal,
    kinder: usize,
    splitting_verfahren: bool,
) -> Result<(Vec<Decimal>, Decimal), Fehlt> {
    let zeile = match (kinder, splitting_verfahren) {
        (0, false) => "grundtarif",
        (0, true) => "splitting",
        (1 | 2, _) => "kinder_1_2",
        _ => "kinder_3",
    };
    let s = p.liste("zumutbare_belastung", zeile)?;
    let grenzen = [
        p.d("zumutbare_belastung", "stufe1_bis")?,
        p.d("zumutbare_belastung", "stufe2_bis")?,
    ];
    let g = gde.max(Z);
    let teile = [
        g.min(grenzen[0]),
        (g.min(grenzen[1]) - grenzen[0]).max(Z),
        (g - grenzen[1]).max(Z),
    ];
    let stufen: Vec<Decimal> = teile
        .iter()
        .zip(&s)
        .filter(|(t, _)| **t > Z)
        .map(|(t, prozent)| cent(*t * *prozent / dec(100)))
        .collect();
    let summe: Decimal = stufen.iter().sum();
    let gerundet = match p.wert("zumutbare_belastung_rundung", "")?.as_str() {
        Some("abrunden_euro") => euro_ab(summe),
        _ => return Err(Fehlt("zumutbare_belastung_rundung".into())),
    };
    Ok((stufen, gerundet))
}

pub fn belastung_abzug(aufwendungen: Decimal, zumutbar: Decimal) -> Decimal {
    (aufwendungen - zumutbar).max(Z)
}

// --- § 35a EStG -------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Haushaltsnahe {
    pub minijob: Decimal,
    pub dienstleistungen: Decimal,
    pub handwerker: Decimal,
}

impl Haushaltsnahe {
    pub fn summe(&self) -> Decimal {
        self.minijob + self.dienstleistungen + self.handwerker
    }
}

/// Steuerermäßigung for haushaltsnahe Leistungen, 20 Prozent of the Arbeitskosten with the caps of
/// § 35a Abs. 1 bis 3 EStG; Abs. 2 and 3 only with an invoice and payment to the provider's
/// account (Abs. 5 Satz 3).
pub fn haushaltsnahe(
    p: &Parameter,
    minijob: Decimal,
    dienstleistungen: Decimal,
    handwerker: Decimal,
    ueberweisung: bool,
) -> Result<Haushaltsnahe, Fehlt> {
    let h = |f| p.d("haushaltsnahe", f);
    let satz = h("satz")?;
    let ab = |b: Decimal, cap: Decimal| cent(b * satz).min(cap);
    Ok(Haushaltsnahe {
        minijob: ab(minijob, h("minijob_hoechstens")?),
        dienstleistungen: if ueberweisung {
            ab(dienstleistungen, h("dienstleistung_hoechstens")?)
        } else {
            Z
        },
        handwerker: if ueberweisung {
            ab(handwerker, h("handwerker_hoechstens")?)
        } else {
            Z
        },
    })
}

/// The Ermäßigung lowers the tax only down to zero; the rest is lost (§ 35a Abs. 1 EStG,
/// "vermindert um die sonstigen Steuerermäßigungen"). Returns (applied, lost).
pub fn ermaessigung_begrenzt(steuer: Decimal, ermaessigung: Decimal) -> (Decimal, Decimal) {
    let a = ermaessigung.min(steuer.max(Z));
    (a, ermaessigung - a)
}

// --- Kinder -----------------------------------------------------------------------------------

/// Freibeträge for one child for the months with the conditions (§ 32 Abs. 6 Satz 1, 2 und 5 EStG):
/// doubled for spouses assessed together with the child of both.
pub fn freibetraege_kind(p: &Parameter, monate: i64, doppelt: bool) -> Result<Decimal, Fehlt> {
    let je = p.d("kinder", "kinderfreibetrag")? + p.d("kinder", "bea_freibetrag")?;
    Ok(cent(je * if doppelt { dec(2) } else { dec(1) } * dec(monate) / dec(12)))
}

/// Kindergeld claimed for the months (§ 66 Abs. 1 EStG); the claim counts, not the payment.
pub fn kindergeld(p: &Parameter, monate: i64) -> Result<Decimal, Fehlt> {
    Ok(p.d("kinder", "kindergeld_monat")? * dec(monate))
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Guenstigerpruefung {
    /// Steuer A, without Freibeträge.
    pub steuer_a: Decimal,
    /// Steuer B, with Freibeträge.
    pub steuer_b: Decimal,
    pub entlastung: Decimal,
    /// The Kindergeld held against the Entlastung (half for parents not assessed together).
    pub kindergeld: Decimal,
    pub freibetraege: Decimal,
    /// true: the Freibeträge are deducted and the Kindergeld added to the tax.
    pub freibetraege_abgezogen: bool,
}

impl Guenstigerpruefung {
    pub fn zve(&self, einkommen: Decimal) -> Decimal {
        euro_ab(if self.freibetraege_abgezogen {
            einkommen - self.freibetraege
        } else {
            einkommen
        })
    }
    pub fn tarifliche(&self) -> Decimal {
        if self.freibetraege_abgezogen {
            self.steuer_b
        } else {
            self.steuer_a
        }
    }
    pub fn hinzurechnung(&self) -> Decimal {
        if self.freibetraege_abgezogen {
            self.kindergeld
        } else {
            Z
        }
    }
}

/// Günstigerprüfung (§ 31 Satz 4 EStG, H 31 EStH): Steuer A on the Einkommen, Steuer B on the
/// Einkommen minus the Freibeträge; the Freibeträge count when A - B exceeds the Kindergeld.
pub fn guenstigerpruefung(
    p: &Parameter,
    einkommen: Decimal,
    freibetraege: Decimal,
    kindergeld: Decimal,
    splitting_verfahren: bool,
) -> Result<Guenstigerpruefung, Fehlt> {
    let a = tarif::tarif(p, einkommen, splitting_verfahren)?;
    let b = tarif::tarif(p, einkommen - freibetraege, splitting_verfahren)?;
    Ok(Guenstigerpruefung {
        steuer_a: a,
        steuer_b: b,
        entlastung: a - b,
        kindergeld,
        freibetraege,
        freibetraege_abgezogen: a - b > kindergeld,
    })
}

// --- Entlastungsbetrag für Alleinerziehende -----------------------------------------------------

/// 4.260 Euro plus 240 Euro per further child, one twelfth less per full month without the
/// conditions (§ 24b Abs. 2 und 4 EStG).
pub fn entlastungsbetrag(p: &Parameter, kinder: usize, monate: i64) -> Result<Decimal, Fehlt> {
    if kinder == 0 {
        return Ok(Z);
    }
    let jahr = p.d("entlastungsbetrag", "erstes_kind")?
        + dec(kinder as i64 - 1) * p.d("entlastungsbetrag", "weiteres_kind")?;
    Ok(cent(jahr * dec(monate) / dec(12)))
}
