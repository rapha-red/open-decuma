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

/// A business that did not run the whole previous year (§ 47 Abs. 2 and 3 UStDV), the change of
/// the Voranmeldungszeitraum (§ 47 Abs. 1 Satz 1), and the wished lowering that the product never
/// computes (Abschnitt 18.4 Abs. 4 UStAE): vw-svz-005 to -009.
fn svz_neu(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_meldung::dauerfrist;
    use formular::SvzGrundlage;
    let g = &f["gegeben"];
    let e = f.get("erwartet");
    let datum = |k: &str| {
        s(g, &[k])
            .and_then(|d| d.parse::<chrono::NaiveDate>().ok())
            .ok_or(format!("{k}"))
    };
    let pruefe = |svz: &formular::Svz, e: &Value| -> Result<(), String> {
        let mut diff = vec![];
        if s(e, &["kz38"]).map(|x| x.parse::<Betrag>().ok()) != Some(Some(svz.kz38)) {
            diff.push(format!("kz38 {} expected {:?}", svz.kz38, s(e, &["kz38"])));
        }
        if let Some(m) = e.get("monate").and_then(Value::as_integer)
            && svz.monate != Some(m as u32)
        {
            diff.push(format!("monate {:?} expected {m}", svz.monate));
        }
        for (k, ist) in [
            ("jahressumme", svz.bemessungsgrundlage),
            ("durchschnitt_je_monat", svz.durchschnitt_je_monat),
        ] {
            if let Some(soll) = s(e, &[k])
                && soll.parse::<Betrag>().ok() != ist
            {
                diff.push(format!("{k} {ist:?} expected {soll}"));
            }
        }
        let erlaeutern = ["erlaeuterung_an_das_finanzamt", "erlaeuterung_der_berechnung_beifuegen"]
            .iter()
            .find_map(|k| e.get(k).and_then(Value::as_bool));
        if erlaeutern.is_some_and(|x| x != svz.schaetzung) {
            diff.push(format!("explanation {} expected {erlaeutern:?}", svz.schaetzung));
        }
        if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
    };
    match s(f, &["id"]).unwrap_or_default() {
        "vw-svz-005" => {
            let beginn = datum("beginn_der_taetigkeit")?;
            let g2 = SvzGrundlage::TeilDesVorjahres {
                summe: b(g, &["summe_der_vorauszahlungen_2026"])?,
                monate: dauerfrist::angefangene_monate(beginn),
            };
            pruefe(&formular::sondervorauszahlung_aus(&r.def, g2), e.ok_or("erwartet")?)
        }
        "vw-svz-006" | "vw-svz-007" => {
            let beginn = datum("beginn_der_taetigkeit")?;
            let g2 = SvzGrundlage::LaufendesJahr {
                erwartet: b(g, &["erwartete_vorauszahlungen_des_jahres"])?,
                monate: dauerfrist::monate_mit_vorauszahlung(beginn, None).map_err(|x| x.message)?,
            };
            pruefe(&formular::sondervorauszahlung_aus(&r.def, g2), e.ok_or("erwartet")?)
        }
        "vw-svz-008" => {
            let mut diff = vec![];
            for (u, soll) in g["unternehmer"]
                .as_array()
                .ok_or("unternehmer")?
                .iter()
                .zip(e.and_then(|e| e["ergebnis"].as_array()).ok_or("ergebnis")?)
            {
                let monatlich = s(u, &["jahr"]) == Some("Kalendermonat");
                let ist = dauerfrist::mit_sondervorauszahlung(monatlich).then(|| {
                    formular::sondervorauszahlung(
                        &r.def,
                        b(u, &["summe_der_vorauszahlungen_vorjahr"]).unwrap_or_default(),
                    )
                });
                let soll_svz = soll["sondervorauszahlung"].as_bool();
                let soll_kz = s(soll, &["kz38"]).and_then(|x| x.parse::<Betrag>().ok());
                if soll_svz != Some(ist.is_some()) || (soll_kz.is_some() && soll_kz != ist) {
                    diff.push(format!("nr {}: {ist:?}", u["nr"]));
                }
            }
            if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
        }
        // The lowering for a one-time turnover is the Finanzamt's (Abschnitt 18.4 Abs. 4 UStAE):
        // refused with the next step, never computed.
        "vw-svz-009" => match dauerfrist::herabsetzung(Some(b(g, &["vorjahr", "darin_einmaliger_umsatz_steuer"])?)) {
            Err(_) => Ok(()),
            Ok(()) => Err("not refused".into()),
        },
        _ => Err("no runner for this case".into()),
    }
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
        "vw-svz-005" | "vw-svz-006" | "vw-svz-007" | "vw-svz-008" | "vw-svz-009" => svz_neu(r, f),
        "vw-gruend-002" => gruendung(f),
        _ => Err("no runner for this case".into()),
    }
}
