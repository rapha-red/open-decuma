//! Tarif (§ 32a EStG) and Solidaritätszuschlag (§§ 3, 4 SolZG); kb
//! `einkommensteuer/ueberblick-und-veranlagung.md`, sections "Tarif, § 32a EStG" and
//! "Solidaritätszuschlag".

use rust_decimal::Decimal;

use crate::{Fehlt, Parameter, cent_ab, dec, euro_ab};

/// Grundtarif: the tax on the zu versteuerndes Einkommen rounded down to full euro, the result
/// rounded down to full euro (§ 32a Abs. 1 Satz 1 und 6 EStG).
pub fn grundtarif(p: &Parameter, zve: Decimal) -> Result<Decimal, Fehlt> {
    let t = |f| p.d("tarif", f);
    let x = euro_ab(zve);
    let zehntausend = dec(10_000);
    let s = if x <= t("grundfreibetrag")? {
        Decimal::ZERO
    } else if x <= t("zone2_bis")? {
        let y = (x - t("grundfreibetrag")?) / zehntausend;
        (t("zone2_a")? * y + t("zone2_b")?) * y
    } else if x <= t("zone3_bis")? {
        let z = (x - t("zone2_bis")?) / zehntausend;
        (t("zone3_a")? * z + t("zone3_b")?) * z + t("zone3_c")?
    } else if x <= t("zone4_bis")? {
        t("zone4_satz")? * x - t("zone4_abzug")?
    } else {
        t("zone5_satz")? * x - t("zone5_abzug")?
    };
    Ok(euro_ab(s).max(Decimal::ZERO))
}

/// Splitting-Verfahren: twice the Grundtarif on half the income, the half rounded down to full
/// euro (§ 32a Abs. 5 EStG).
pub fn splitting(p: &Parameter, zve: Decimal) -> Result<Decimal, Fehlt> {
    Ok(dec(2) * grundtarif(p, euro_ab(euro_ab(zve) / dec(2)))?)
}

pub fn tarif(p: &Parameter, zve: Decimal, splitting_verfahren: bool) -> Result<Decimal, Fehlt> {
    if splitting_verfahren {
        splitting(p, zve)
    } else {
        grundtarif(p, zve)
    }
}

/// Solidaritätszuschlag on its Bemessungsgrundlage: nothing up to the Freigrenze, else the smaller
/// of 5,5 Prozent and 11,9 Prozent of the excess, fractions of a cent dropped (§ 3 Abs. 3, § 4 SolZG).
pub fn solz(p: &Parameter, bemessungsgrundlage: Decimal, splitting_verfahren: bool) -> Result<Decimal, Fehlt> {
    let grenze = p.d(
        "solz",
        if splitting_verfahren {
            "freigrenze_splitting"
        } else {
            "freigrenze"
        },
    )?;
    if bemessungsgrundlage <= grenze {
        return Ok(Decimal::ZERO);
    }
    let voll = p.d("solz", "satz")? * bemessungsgrundlage;
    let mild = p.d("solz", "milderung")? * (bemessungsgrundlage - grenze);
    Ok(cent_ab(voll.min(mild)))
}
