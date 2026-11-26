//! Gewerblicher Minijob with Verdienstgrenze and the Übergangsbereich (Midijob), 2026
//! (kb lohn/minijob-und-midijob.md).

use decuma_commands::{Code, Error};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::sv::{self, runden};
use crate::werte::Werte;

fn pz(x: Decimal) -> Decimal {
    x / Decimal::ONE_HUNDRED
}

#[derive(Clone, Debug)]
pub struct Minijob {
    pub arbeitsentgelt: Decimal,
    /// Gesetzlich krankenversichert (the 13 percent Pauschalbeitrag falls due only then).
    pub gesetzlich_krankenversichert: bool,
    pub von_rv_befreit: bool,
    pub u1_pflichtig: bool,
}

#[derive(Clone, Debug, Default, Serialize, schemars::JsonSchema)]
pub struct MinijobErgebnis {
    pub krankenversicherung_pauschal: Decimal,
    pub rentenversicherung_gesamt: Decimal,
    pub rentenversicherung_arbeitgeber: Decimal,
    pub rentenversicherung_arbeitnehmer: Decimal,
    pub umlage_u1: Decimal,
    pub umlage_u2: Decimal,
    pub insolvenzgeldumlage: Decimal,
    pub pauschsteuer: Decimal,
    pub summe_arbeitgeber: Decimal,
    pub auszahlung: Decimal,
    pub an_die_minijob_zentrale: Decimal,
    pub gesamtkosten: Decimal,
    pub beitragsgruppe: String,
    pub personengruppe: String,
}

pub fn minijob(w: &Werte, m: &Minijob) -> Result<MinijobErgebnis, Error> {
    let grenze = w.d("minijob.geringfuegigkeitsgrenze")?;
    if m.arbeitsentgelt > grenze {
        return Err(Error::new(
            Code::Validation,
            format!("The pay lies above the Geringfügigkeitsgrenze of {grenze} euro; choose the kind Midijob or Angestellte."),
        )
        .de(format!(
            "Das Entgelt liegt über der Geringfügigkeitsgrenze von {grenze} Euro; wähle die Art Midijob oder Angestellte."
        ))
        .next("Change the kind of the Beschäftigung.")
        .next_de("Art der Beschäftigung ändern"));
    }
    let ae = m.arbeitsentgelt;
    let kv = if m.gesetzlich_krankenversichert {
        runden(ae * pz(w.d("minijob.kv_pauschal")?))
    } else {
        Decimal::ZERO
    };
    let rv_ag = runden(ae * pz(w.d("minijob.rv_arbeitgeber")?));
    // § 163 Abs. 8 SGB VI, § 2 Abs. 1 Satz 5 BVV: the whole rate on at least 175 euro, minus the
    // employer's share.
    let (rv_gesamt, rv_an) = if m.von_rv_befreit {
        (rv_ag, Decimal::ZERO)
    } else {
        let g = runden(ae.max(w.d("minijob.rv_mindestbemessung")?) * pz(w.d("sv.rv_satz")?));
        (g, g - rv_ag)
    };
    let u1 = if m.u1_pflichtig {
        runden(ae * pz(w.d("minijob.u1")?))
    } else {
        Decimal::ZERO
    };
    let u2 = runden(ae * pz(w.d("minijob.u2")?));
    let ins = runden(ae * pz(w.d("sv.insolvenzgeld_satz")?));
    let st = runden(ae * pz(w.d("minijob.pauschsteuer")?));
    let summe_ag = kv + rv_ag + u1 + u2 + ins + st;
    Ok(MinijobErgebnis {
        krankenversicherung_pauschal: kv,
        rentenversicherung_gesamt: rv_gesamt,
        rentenversicherung_arbeitgeber: rv_ag,
        rentenversicherung_arbeitnehmer: rv_an,
        umlage_u1: u1,
        umlage_u2: u2,
        insolvenzgeldumlage: ins,
        pauschsteuer: st,
        summe_arbeitgeber: summe_ag,
        auszahlung: ae - rv_an,
        an_die_minijob_zentrale: summe_ag + rv_an,
        gesamtkosten: ae + summe_ag,
        beitragsgruppe: beitragsgruppe(m.gesetzlich_krankenversichert, m.von_rv_befreit),
        personengruppe: w.s("minijob.personengruppe")?,
    })
}

/// Beitragsgruppenschlüssel of a gewerblicher Minijob: KV 6 (Pauschalbeitrag) or 0, RV 1 or 5
/// (exempt, Pauschalbeitrag), ALV and PV 0.
pub fn beitragsgruppe(gesetzlich_krankenversichert: bool, von_rv_befreit: bool) -> String {
    format!(
        "{}-{}-0-0",
        if gesetzlich_krankenversichert { 6 } else { 0 },
        if von_rv_befreit { 5 } else { 1 }
    )
}

/// Beitragspflichtige Einnahmen in the Übergangsbereich (§ 20 Abs. 2a SGB IV): (BE, BE_AN).
/// None when the rules do not apply (apprentice, or a month above the upper limit: actual pay).
pub fn uebergangsbereich(w: &Werte, ae: Decimal, auszubildender: bool) -> Result<(Decimal, Decimal, bool), Error> {
    let g = w.d("minijob.geringfuegigkeitsgrenze")?;
    let o = w.d("midijob.obergrenze")?;
    let f = w.d("midijob.faktor_f")?;
    if auszubildender || ae > o {
        return Ok((ae, ae, false));
    }
    if ae <= g {
        // A month at or below the Geringfügigkeitsgrenze inside a Midijob: BE = F x AE, the
        // employer bears the whole contribution.
        return Ok((runden(f * ae), Decimal::ZERO, true));
    }
    let be = f * g + (o / (o - g) - g / (o - g) * f) * (ae - g);
    let be_an = o / (o - g) * (ae - g);
    Ok((runden(be), runden(be_an), true))
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct MidiZeile {
    pub zweig: sv::Zweig,
    #[serde(rename = "total")]
    pub gesamt: Decimal,
    #[serde(rename = "employee")]
    pub arbeitnehmer: Decimal,
    pub arbeitgeber: Decimal,
}

/// Split of the contributions in the Übergangsbereich (§ 2 Abs. 2 BVV): total per branch from BE
/// (half rate, rounded, doubled), the employee's share from BE_AN, the employer the rest.
pub fn midijob_beitraege(w: &Werte, m: &sv::Merkmale, be: Decimal, be_an: Decimal) -> Result<Vec<MidiZeile>, Error> {
    let half = |b: Decimal, satz: Decimal| runden(b * pz(satz) / Decimal::TWO);
    let mut out = Vec::new();
    let mut zweig = |zweig, satz: Decimal, an_satz: Decimal| {
        let gesamt = half(be, satz) * Decimal::TWO;
        let an = runden(be_an * pz(an_satz));
        out.push(MidiZeile {
            zweig,
            gesamt,
            arbeitnehmer: an,
            arbeitgeber: gesamt - an,
        });
    };
    let kv = w.d("sv.kv_satz")?;
    zweig(sv::Zweig::Krankenversicherung, kv, kv / Decimal::TWO);
    zweig(
        sv::Zweig::Zusatzbeitrag,
        m.zusatzbeitragssatz,
        m.zusatzbeitragssatz / Decimal::TWO,
    );
    let rv = w.d("sv.rv_satz")?;
    zweig(sv::Zweig::Rentenversicherung, rv, rv / Decimal::TWO);
    let alv = w.d("sv.alv_satz")?;
    zweig(sv::Zweig::Arbeitslosenversicherung, alv, alv / Decimal::TWO);
    if m.pv_abschlaege() > 0 {
        return Err(Error::new(
            Code::Validation,
            "A Midijob with Beitragsabschläge for children is not supported yet.",
        )
        .de("Ein Midijob mit Beitragsabschlägen für Kinder wird noch nicht unterstützt.")
        .next("Settle this Beschäftigung outside the product for now.")
        .next_de("Diese Beschäftigung vorerst außerhalb des Produkts abrechnen"));
    }
    let pv = w.d("sv.pv_satz")?;
    // Sachsen: the employee's share in the Übergangsbereich is the half rate plus 0.5 points on
    // BE_AN (kb minijob-und-midijob.md, Aufteilung Nr. 9; § 58 Abs. 3 SGB XI).
    let pv_an = if m.sachsen {
        pv / Decimal::TWO + "0.5".parse::<Decimal>().unwrap()
    } else {
        pv / Decimal::TWO
    };
    zweig(sv::Zweig::Pflegeversicherung, pv, pv_an);
    // The Zuschlag on BE, borne by the employee alone, also in a month at or below the
    // Geringfügigkeitsgrenze (BE = F x pay, the employer bears everything else; Nr. 5).
    if m.kinderlos_ueber_23 {
        let z = runden(be * pz(w.d("sv.pv_zuschlag")?));
        out.push(MidiZeile {
            zweig: sv::Zweig::ZuschlagKinderlose,
            gesamt: z,
            arbeitnehmer: z,
            arbeitgeber: Decimal::ZERO,
        });
    }
    Ok(out)
}

/// Umlagen U1, U2 and Insolvenzgeldumlage of a Midijob on the reduced beitragspflichtige Einnahme
/// BE (§ 7 Abs. 2 AAG, § 358 Abs. 2 SGB III, § 163 Abs. 7 SGB VI; kb Aufteilung Nr. 8).
pub fn midijob_umlagen(w: &Werte, u: &sv::Umlagen, be: Decimal) -> Result<(Decimal, Decimal, Decimal), Error> {
    let u1 = if u.u1_pflichtig {
        runden(be * pz(u.satz_u1))
    } else {
        Decimal::ZERO
    };
    Ok((
        u1,
        runden(be * pz(u.satz_u2)),
        runden(be * pz(w.d("sv.insolvenzgeld_satz")?)),
    ))
}

/// Months of the Zeitjahr up to `monat` (the twelve calendar months ending with it) whose Minijob
/// pay lies above the Geringfügigkeitsgrenze, and whether one lies above twice the limit
/// (§ 8 Abs. 1b SGB IV; kb minijob-und-midijob.md, "Geringfügigkeitsgrenze"). `entgelte` are the
/// states by their first day, ordered; the state at a month's end holds for the month.
// The Zeitjahr: the twelve months ending with the month assessed (Geringfügigkeits-Richtlinien vom
// 05.01.2026, 3.1.3; case lohn-mini-006).
pub fn ueberschreitungen(
    entgelte: &[(chrono::NaiveDate, Decimal)],
    monat: chrono::NaiveDate,
    grenze: Decimal,
) -> (u32, bool) {
    let (mut n, mut zu_hoch) = (0, false);
    for k in 0..12 {
        let m = monat - chrono::Months::new(k);
        let ende = (m + chrono::Months::new(1)).pred_opt().unwrap();
        let Some((_, x)) = entgelte.iter().rev().find(|(ab, _)| *ab <= ende) else {
            continue;
        };
        if *x > grenze {
            n += 1;
            zu_hoch |= *x > grenze * Decimal::TWO;
        }
    }
    (n, zu_hoch)
}

#[test]
fn drei_monate_im_zeitjahr() {
    let d = |s: &str| s.parse::<chrono::NaiveDate>().unwrap();
    let e = |s: &str| s.parse::<Decimal>().unwrap();
    let g = e("603");
    // 700 in March, June and September 2026, 500 otherwise; 1300 (above twice the limit) once.
    let mut v = vec![(d("2026-01-01"), e("500"))];
    for (m, back) in [("03", "04"), ("06", "07"), ("09", "10")] {
        v.push((d(&format!("2026-{m}-01")), e("700")));
        v.push((d(&format!("2026-{back}-01")), e("500")));
    }
    assert_eq!(ueberschreitungen(&v, d("2026-06-01"), g), (2, false));
    assert_eq!(ueberschreitungen(&v, d("2026-09-01"), g), (3, false));
    // The window moves: in February 2027 March 2026 is the twelfth month back; in March 2027 it has
    // left the Zeitjahr.
    assert_eq!(ueberschreitungen(&v, d("2027-02-01"), g), (3, false));
    assert_eq!(ueberschreitungen(&v, d("2027-03-01"), g), (2, false));
    let v = vec![(d("2026-01-01"), e("1300"))];
    assert_eq!(ueberschreitungen(&v, d("2026-01-01"), g), (1, true));
}
