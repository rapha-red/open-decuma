//! Runner of the ported administration catalog (`tests/cases/katalog-verwaltung`): the
//! Sondervorauszahlung (Kennzahl 38, vw-svz) by `formular::sondervorauszahlung` under every
//! setting of the parameter `sondervorauszahlung_rundung`, and the Voranmeldungszeitraum of a
//! founder (vw-gruend-002) by `voranmeldungszeitraum::vorschlag`. Cases the product has no rule or
//! input for are listed in `abweichungen.toml`.

use decuma_core::Betrag;
use decuma_mandant::mandant::Voranmeldungszeitraum;
use decuma_mandant::voranmeldungszeitraum::vorschlag;
use decuma_meldung::formular::{self, Definition};
use toml::Value;

use crate::regeln::Regeln;

fn s<'a>(v: &'a Value, pfad: &[&str]) -> Option<&'a str> {
    pfad.iter().try_fold(v, |v, k| v.get(k))?.as_str()
}

fn b(v: &Value, pfad: &[&str]) -> Result<Betrag, String> {
    s(v, pfad)
        .ok_or(format!("{pfad:?}"))?
        .parse()
        .map_err(|_| format!("{pfad:?}: no amount"))
}

/// The Definition with the rounding of Kennzahl 38 set to `wert`.
fn mit(r: &Regeln, wert: &str) -> Definition {
    let mut d = r.def.clone();
    for p in d
        .parameter
        .iter_mut()
        .filter(|p| p.schluessel == "sondervorauszahlung_rundung")
    {
        p.wert = wert.into();
    }
    d
}

/// Kz 83 of December: line 48 less the deduction (the fields 83, z48 and 39 of the rule data).
fn kz83(d: &Definition, z48: Betrag, kz39: Betrag) -> Result<Betrag, String> {
    let f = d.felder.iter().find(|f| f.schluessel == "83").ok_or("no field 83")?;
    if f.plus != ["z48"] || f.minus != ["39"] {
        return Err(format!("field 83 is {:?} - {:?}", f.plus, f.minus));
    }
    Ok(z48 - kz39)
}

fn svz(r: &Regeln, f: &Value) -> Result<(), String> {
    let g = f.get("gegeben").ok_or("gegeben")?;
    let e = f.get("erwartet").ok_or("erwartet")?;
    // The base of each reading of the previous year (§ 47 Abs. 1 Satz 2 UStDV): Kz 83 of the year
    // plus the Sondervorauszahlung deducted in Kz 39.
    let vorjahr = |d: &Definition, v: &Value| -> Result<Betrag, String> {
        let kz39 = b(v, &["kz39"])?;
        let summe83 = match s(v, &["summe_kz83"]) {
            Some(_) => b(v, &["summe_kz83"])?,
            None => b(v, &["summe_kz83_januar_bis_november"])? + kz83(d, b(v, &["dezember_zeile_48"])?, kz39)?,
        };
        Ok(summe83 + kz39)
    };
    let pruefen = |d: &Definition, e: &Value, v: &Value| -> Result<(), String> {
        let basis = vorjahr(d, v)?;
        let kz38 = formular::sondervorauszahlung(d, basis);
        let mut diff = vec![];
        let mut gleich = |name: &str, ist: Betrag| {
            if let Some(soll) = s(e, &[name])
                && soll.parse::<Betrag>().ok() != Some(ist)
            {
                diff.push(format!("{name}: got {ist}, expected {soll}"));
            }
        };
        if s(e, &["bemessungsgrundlage"]).is_some() {
            gleich("bemessungsgrundlage", basis);
        }
        gleich("kz38", kz38);
        if let Some(dez) = s(v, &["dezember_zeile_48"]) {
            gleich(
                "dezember_kz83",
                kz83(d, dez.parse().map_err(|_| "z48")?, b(v, &["kz39"])?)?,
            );
        }
        // The year in which the Sondervorauszahlung is deducted: December deducts the stored Kz 38.
        if let (Ok(z48), Ok(bis_nov)) = (
            b(g, &["zeile_48_dezember_2027"]),
            b(g, &["summe_zeile_48_januar_bis_november_2027"]),
        ) {
            gleich("dezember_kz39", kz38);
            let dez = kz83(d, z48, kz38)?;
            gleich("dezember_kz83", dez);
            gleich("gezahlt_im_jahr", bis_nov + kz38 + dez);
        }
        if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
    };
    let lesarten: Vec<&Value> = match g.get("vorjahr") {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v) => vec![v],
        None => return Err("no previous year".into()),
    };
    for (wert, variante) in [
        ("kaufmaennisch", "variante_kaufmaennisch"),
        ("abgerundet", "variante_abgerundet"),
    ] {
        let d = mit(r, wert);
        let e = e.get(variante).unwrap_or(e);
        for v in &lesarten {
            pruefen(&d, e, v).map_err(|x| format!("{wert}: {x}"))?;
        }
    }
    Ok(())
}

fn gruendung(f: &Value) -> Result<(), String> {
    let g = f["gegeben"]["gesellschaften"].as_array().ok_or("gesellschaften")?;
    let e = f["erwartet"]["voranmeldungszeitraum"]
        .as_array()
        .ok_or("voranmeldungszeitraum")?;
    let mut diff = vec![];
    for (x, soll) in g.iter().zip(e) {
        let jahr = x["besteuerungszeitraum"].as_integer().ok_or("besteuerungszeitraum")? as i32;
        let start = x["aufnahme_der_taetigkeit"].as_integer().ok_or("aufnahme")? as i32;
        let steuer = [
            "voraussichtliche_steuer_des_jahres",
            "auf_ein_jahr_umgerechnete_steuer_2025",
        ]
        .iter()
        .find_map(|k| s(x, &[k]))
        .map_or(Ok(Betrag::ZERO), |v| v.parse().map_err(|_| "steuer"))?;
        let (vaz, _, _) = vorschlag(jahr, chrono::NaiveDate::from_ymd_opt(start, 1, 1), steuer);
        let ist = match vaz {
            Voranmeldungszeitraum::Monat => "Kalendermonat",
            Voranmeldungszeitraum::Quartal => "Kalendervierteljahr",
            _ => "anderer",
        };
        if Some(ist) != s(soll, &["zeitraum"]) {
            diff.push(format!("nr {}: {ist}, expected {:?}", x["nr"], s(soll, &["zeitraum"])));
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

pub fn fall(r: &Regeln, f: &Value) -> Result<(), String> {
    match s(f, &["id"]).unwrap_or_default() {
        "vw-svz-001" | "vw-svz-002" | "vw-svz-003" | "vw-svz-004" => svz(r, f),
        "vw-gruend-002" => gruendung(f),
        _ => Err("no runner for this case".into()),
    }
}
