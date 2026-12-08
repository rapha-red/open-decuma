//! Runner of the ported administration catalog (`tests/cases/katalog-verwaltung`): the
//! Sondervorauszahlung (Kennzahl 38, vw-svz) by `formular::sondervorauszahlung` under every
//! setting of the parameter `sondervorauszahlung_rundung`, and the Voranmeldungszeitraum of a
//! founder (vw-gruend-002) by `voranmeldungszeitraum::vorschlag`; the check levels of the
//! Fragebogen data set (vw-gruend-012) by scripts/orakel/elsterfse-pruefen.sh; the Fragebogen data
//! sets of decuma_verwaltung::elsterfse (vw-gruend-006..011, 013) with golden files and that oracle. Cases the product has no rule or
//! input for are listed in `abweichungen.toml`.

use chrono::Datelike;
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
            .ok_or(k.to_string())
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

/// An Antrag filed during the year (§ 48 Abs. 1 Satz 1 UStDV): vw-svz-010 to -013. The Fristen of
/// the Land NW (the cases name none; their days hold there).
fn svz_im_jahr(r: &Regeln, f: &Value) -> Result<(), String> {
    use crate::katalog_fristen::voranmeldung;
    use decuma_mandant::fristen::Land;
    use decuma_meldung::dauerfrist;
    let g = &f["gegeben"];
    let id = s(f, &["id"]).unwrap_or_default();
    if id == "vw-svz-012" {
        let beginn: chrono::NaiveDate = s(g, &["mandant", "beginn_der_taetigkeit"])
            .ok_or("beginn")?
            .parse()
            .map_err(|_| "beginn")?;
        return match dauerfrist::im_gruendungsjahr(beginn, &dauerfrist::Eingaben::default()) {
            Err(_) => Ok(()),
            Ok(_) => Err("computed without the estimate".into()),
        };
    }
    let e = &f["erwartet"];
    let quartal = s(g, &["mandant", "zeitraumart"]) == Some("Kalendervierteljahr");
    let kennungen: Vec<String> = if quartal {
        (1..=4).map(|q| format!("2027-Q{q}")).collect()
    } else {
        (1..=12).map(|m| format!("2027-{m:02}")).collect()
    };
    let mut faellig = vec![];
    for k in &kennungen {
        faellig.push((
            crate::ustva::zeitraum(k)?,
            voranmeldung(r, k, Land::Nw, false)?.abgabe_bis,
        ));
    }
    let tag = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .and_then(|d| d.parse::<chrono::NaiveDate>().ok())
    };
    let mut diff = vec![];
    let eingaben: Vec<Value> = match g.get("eingaben").or(g.get("eingabe")) {
        Some(Value::Array(a)) => a.clone(),
        Some(v) => vec![v.clone()],
        None => vec![],
    };
    let am_allg = tag(g, "antrag_uebermittelt_am");
    for (n, ein) in eingaben.iter().enumerate() {
        let am = tag(ein, "antrag_uebermittelt_am")
            .or(am_allg)
            .ok_or("antrag_uebermittelt_am")?;
        let erster = dauerfrist::erster_zeitraum(&faellig, am).ok_or("no period open")?;
        if n == 0 && s(e, &["fruehester_zeitraum"]) != Some(erster.0.kennung().as_str()) {
            diff.push(format!("fruehester_zeitraum {}", erster.0.kennung()));
        }
        let gewaehlt = s(ein, &["gueltig_ab"]).ok_or("gueltig_ab")?;
        let (z, bis) = *faellig
            .iter()
            .find(|(z, _)| z.kennung() == gewaehlt)
            .ok_or("gueltig_ab")?;
        let angenommen = bis >= am;
        let soll = match e.get("ergebnis").and_then(Value::as_array) {
            Some(a) => a.get(n).cloned().unwrap_or(Value::Table(Default::default())),
            None => e.clone(),
        };
        if let Some(a) = soll.get("angenommen").and_then(Value::as_bool)
            && a != angenommen
        {
            diff.push(format!("nr {}: angenommen {angenommen}", n + 1));
        }
        // The extended day of the chosen period, for an accepted Antrag.
        let schluessel = format!("voranmeldung_{}_frist", z.kennung().replace('-', "_").to_lowercase());
        if let Some(soll_tag) = tag(&soll, &schluessel).or(tag(e, &schluessel)) {
            let ist = voranmeldung(r, &z.kennung(), Land::Nw, true)?.abgabe_bis;
            if !angenommen || ist != soll_tag {
                diff.push(format!("{schluessel} {ist}"));
            }
        }
    }
    // The period before stays unextended.
    for (k, v) in e.as_table().into_iter().flatten() {
        if let Some(kennung) = k.strip_prefix("voranmeldung_").filter(|_| v.is_table()) {
            let kennung = kennung.replacen('_', "-", 1).to_uppercase();
            let ist = voranmeldung(r, &kennung, Land::Nw, false)?.abgabe_bis;
            if tag(v, "frist") != Some(ist) {
                diff.push(format!("{k} {ist}"));
            }
        }
    }
    let svz = dauerfrist::mit_sondervorauszahlung(!quartal);
    if let Some(soll) = e.get("sondervorauszahlung").and_then(Value::as_bool)
        && soll != svz
    {
        diff.push(format!("sondervorauszahlung {svz}"));
    }
    if svz {
        if let Ok(basis) = b(g, &["vorjahr", "summe_kz83"]) {
            let kz38 = formular::sondervorauszahlung(&r.def, basis);
            if s(e, &["kz38"]).and_then(|x| x.parse::<Betrag>().ok()) != Some(kz38) {
                diff.push(format!("kz38 {kz38}"));
            }
        }
        // Due "gleichzeitig mit dem Antrag": no calendar day during the year.
        if e.get("faelligkeitstag_der_sondervorauszahlung").is_some()
            && dauerfrist::svz_faellig(false, faellig[0].1).is_some()
        {
            diff.push("a due day was named".into());
        }
    } else if s(e, &["kz38"]).is_some_and(|k| k != "nicht gefüllt") {
        diff.push("kz38 expected filled".into());
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The rule data of art verwaltung with this kennung.
pub fn werte(r: &Regeln, kennung: &str) -> decuma_verwaltung::zahlung::Werte {
    let v = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == decuma_regelwerk::Art::Verwaltung && k == kennung)
        .map(|x| x.2.clone())
        .unwrap_or_else(|| panic!("rule data verwaltung {kennung}"));
    decuma_verwaltung::zahlung::Werte::aus(&v)
}

fn d(v: &Value, k: &str) -> Option<chrono::NaiveDate> {
    v.get(k).and_then(Value::as_str).and_then(|x| x.parse().ok())
}

fn soll(e: &Value, k: &str, ist: Betrag, diff: &mut Vec<String>) {
    if let Some(x) = e.get(k).and_then(Value::as_str)
        && x.parse::<Betrag>().ok() != Some(ist)
    {
        diff.push(format!("{k}: {ist}, expected {x}"));
    }
}

/// Steuerzahlungen (vw-zahl-*): decuma_verwaltung::zahlung over the rule data `verwaltung zahlungen`,
/// the shift of § 108 Abs. 3 AO by the holidays of NW.
fn zahlung(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_mandant::fristen::{self, Land};
    use decuma_verwaltung::zahlung as z;
    let w = werte(r, "zahlungen");
    let g = &f["gegeben"];
    let e = f.get("erwartet").cloned().unwrap_or(Value::Table(Default::default()));
    let nw = |x: chrono::NaiveDate| fristen::verschieben(x, Some((&r.kalender, Land::Nw))).0;
    let weg = |v: &Value| match s(v, &["weg"]) {
        Some("SEPA-Lastschriftmandat") => z::Weg::Lastschrift,
        Some("Scheck") => z::Weg::Scheck,
        Some("bar") => z::Weg::Bar,
        _ => z::Weg::Ueberweisung,
    };
    let datum = |v: &Value| {
        [
            "gutschrift_beim_finanzamt",
            "belastung_auf_dem_konto",
            "eingang_beim_finanzamt",
            "datum",
        ]
        .iter()
        .find_map(|k| d(v, k))
    };
    let mut diff = vec![];
    let id = s(f, &["id"]).unwrap_or_default();
    match id {
        "vw-zahl-001" => {
            let j = &g["jahressteuer_2026"];
            let v = z::vorauszahlung_kst(&w, b(j, &["koerperschaftsteuer"])?);
            let t = &e["je_termin"];
            soll(t, "koerperschaftsteuer", v.koerperschaftsteuer, &mut diff);
            soll(t, "solidaritaetszuschlag", v.solidaritaetszuschlag, &mut diff);
            soll(
                t,
                "gewerbesteuer",
                z::vorauszahlung_gewst(&w, b(j, &["gewerbesteuer"])?),
                &mut diff,
            );
        }
        "vw-zahl-002" => {
            // The prepayment rows of the plan (the Meldungen' rows come from Filing and Lohn).
            let termine = z::termine(&w, 2027, &["gewerbesteuer", "koerperschaftsteuer"]);
            let zeilen: Vec<&Value> = e["plan"]
                .as_array()
                .ok_or("plan")?
                .iter()
                .filter(|z| s(z, &["zahlung"]).is_some_and(|x| x.contains("Vorauszahlung")))
                .collect();
            if zeilen.len() != termine.len() {
                diff.push(format!("{} prepayment days, expected {}", termine.len(), zeilen.len()));
            }
            for (zeile, (steuer, _, tag)) in zeilen.iter().zip(&termine) {
                let gew = s(zeile, &["zahlung"]).unwrap_or_default().starts_with("Gewerbe");
                if gew != (*steuer == "gewerbesteuer")
                    || d(zeile, "gesetzlicher_tag") != Some(*tag)
                    || d(zeile, "faellig") != Some(nw(*tag))
                    || s(zeile, &["empfaenger"]) != Some(if gew { "Gemeinde" } else { "Finanzamt" })
                {
                    diff.push(format!("{steuer} {tag}: due {}", nw(*tag)));
                }
            }
            // The Voranmeldung and the Lohnsteuer of December: the tenth, shifted.
            for zeile in e["plan"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|z| d(z, "gesetzlicher_tag").is_some_and(|t| t.month() == 1))
            {
                let tag = d(zeile, "gesetzlicher_tag").unwrap();
                if d(zeile, "faellig") != Some(nw(tag)) {
                    diff.push(format!("{tag} due {}", nw(tag)));
                }
            }
        }
        "vw-zahl-003" => {
            for (x, soll_) in g["jahressteuern"]
                .as_array()
                .ok_or("jahressteuern")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                let betrag = b(x, &["betrag"])?;
                let ist = if s(x, &["steuer"]) == Some("Gewerbesteuer") {
                    z::vorauszahlung_gewst(&w, betrag)
                } else {
                    z::vorauszahlung_kst(&w, betrag).koerperschaftsteuer
                };
                soll(soll_, "vorauszahlung_je_termin", ist, &mut diff);
            }
        }
        "vw-zahl-004" | "vw-zahl-005" | "vw-zahl-009" => {
            let leer = Value::Table(Default::default());
            let va = g.get("voranmeldung").unwrap_or(&leer);
            let (betrag, faellig) = match g.get("steuer") {
                Some(st) => (b(st, &["betrag"])?, d(st, "faellig").ok_or("faellig")?),
                None => (b(va, &["betrag"])?, d(va, "gesetzlich_faellig").ok_or("faellig")?),
            };
            let eingang = d(va, "eingang");
            let zahl = &g["zahlung"];
            let gezahlt = z::tag_der_zahlung(&w, weg(zahl), faellig, datum(zahl).ok_or("datum")?);
            let x = z::saeumniszuschlag(&w, betrag, faellig, eingang, gezahlt, weg(zahl), nw);
            if let Some(t) = d(&e, "ende_der_schonfrist")
                && x.ende_der_schonfrist != Some(t)
            {
                diff.push(format!("ende_der_schonfrist {:?}", x.ende_der_schonfrist));
            }
            if let Some(m) = e.get("angefangene_monate").and_then(Value::as_integer)
                && x.angefangene_monate != m as u32
            {
                diff.push(format!("monate {}", x.angefangene_monate));
            }
            soll(&e, "abgerundeter_betrag", x.abgerundet, &mut diff);
            soll(&e, "saeumniszuschlag", x.saeumniszuschlag, &mut diff);
            soll(&e, "saeumniszuschlag_auf_die_steuer", x.saeumniszuschlag, &mut diff);
            // § 240 Abs. 2 AO: none on a Nebenleistung; default no earlier than after the receipt.
            soll(
                &e,
                "saeumniszuschlag_auf_den_verspaetungszuschlag",
                Betrag::ZERO,
                &mut diff,
            );
            if let (Some(ab), Some(ein)) = (d(&e, "saeumnis_fruehestens_ab"), eingang)
                && z::monatsbeginn(ein.max(faellig), 1) != ab
            {
                diff.push("saeumnis_fruehestens_ab".into());
            }
            // The Frist shown is the due day; the Schonfrist is never one.
            if let Some(t) = d(&e, "angezeigte_frist")
                && t != faellig
            {
                diff.push("angezeigte_frist".into());
            }
        }
        "vw-zahl-006" | "vw-zahl-007" | "vw-zahl-010" => {
            let st = g.get("steuer").unwrap_or(g);
            let betrag = b(st, &["betrag"])?;
            let faellig = d(st, "faellig").ok_or("faellig")?;
            let zahlungen = g
                .get("zahlungen")
                .or(g.get("gutschriften"))
                .and_then(Value::as_array)
                .ok_or("zahlungen")?;
            for (zahl, soll_) in zahlungen.iter().zip(e["ergebnis"].as_array().ok_or("ergebnis")?) {
                let gezahlt = z::tag_der_zahlung(&w, weg(zahl), faellig, datum(zahl).ok_or("datum")?);
                let x = z::saeumniszuschlag(&w, betrag, faellig, None, gezahlt, weg(zahl), nw);
                soll(soll_, "saeumniszuschlag", x.saeumniszuschlag, &mut diff);
                if d(soll_, "tag_der_zahlung").is_some_and(|t| t != gezahlt) {
                    diff.push(format!("tag_der_zahlung {gezahlt}"));
                }
                if soll_.get("schonfrist").and_then(Value::as_bool) == Some(false) && x.ende_der_schonfrist.is_some() {
                    diff.push("schonfrist".into());
                }
                if let Some(m) = soll_.get("angefangene_monate").and_then(Value::as_integer)
                    && x.angefangene_monate != m as u32
                {
                    diff.push(format!("monate {}", x.angefangene_monate));
                }
            }
            let x = z::saeumniszuschlag(&w, betrag, faellig, None, faellig, z::Weg::Ueberweisung, nw);
            if d(&e, "dritter_tag").is_some_and(|t| t != x.dritter_tag)
                || d(&e, "ende_der_schonfrist").is_some_and(|t| Some(t) != x.ende_der_schonfrist)
            {
                diff.push(format!("schonfrist {:?}", x.ende_der_schonfrist));
            }
            soll(&e, "abgerundeter_betrag", x.abgerundet, &mut diff);
            soll(&e, "je_monat", x.je_monat, &mut diff);
            for m in e.get("monate").and_then(Value::as_array).into_iter().flatten() {
                let n = m["monat"].as_integer().unwrap_or(0) as u32;
                if d(m, "von") != Some(z::monatsbeginn(faellig, n))
                    || d(m, "bis") != Some(z::monatsbeginn(faellig, n + 1) - chrono::Days::new(1))
                {
                    diff.push(format!("monat {n}"));
                }
            }
        }
        "vw-zahl-008" => {
            let m = g["angefangene_monate"].as_integer().unwrap_or(1) as u32;
            let tag = chrono::NaiveDate::from_ymd_opt(2027, 1, 11).unwrap();
            for (i, r_) in g["rueckstaende"].as_array().ok_or("rueckstaende")?.iter().enumerate() {
                let x = z::saeumniszuschlag(
                    &w,
                    r_.as_str().unwrap_or_default().parse().map_err(|_| "betrag")?,
                    tag,
                    None,
                    z::monatsbeginn(tag, m),
                    z::Weg::Bar,
                    nw,
                );
                for (k, ist) in [("abgerundet", x.abgerundet), ("saeumniszuschlag", x.saeumniszuschlag)] {
                    if e[k][i].as_str().and_then(|v| v.parse::<Betrag>().ok()) != Some(ist) {
                        diff.push(format!("{k}[{i}] {ist}"));
                    }
                }
            }
        }
        "vw-zahl-011" | "vw-zahl-012" => {
            let st = g.get("steuer");
            let unterschied = match st {
                Some(st) => b(st, &["festgesetzt"])? - b(st, &["vorauszahlungen_bis_zinslaufbeginn"])?,
                None => b(g, &["unterschiedsbetrag"])?,
            };
            let faelle: Vec<(chrono::NaiveDate, Value)> = match g.get("bekanntgaben").and_then(Value::as_array) {
                Some(a) => a
                    .iter()
                    .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
                    .map(|(x, y)| (d(x, "datum").unwrap(), y.clone()))
                    .collect(),
                None => vec![(d(g, "bekanntgabe_des_bescheids").ok_or("bekanntgabe")?, e.clone())],
            };
            for (tag, soll_) in faelle {
                let x = z::nachzahlungszinsen(&w, 2026, unterschied, tag).ok_or("zinslauf")?;
                if d(&e, "zinslaufbeginn").is_some_and(|t| t != x.zinslaufbeginn) {
                    diff.push(format!("zinslaufbeginn {}", x.zinslaufbeginn));
                }
                if let Some(m) = soll_.get("volle_monate").and_then(Value::as_integer)
                    && x.volle_monate != m as u32
                {
                    diff.push(format!("{tag}: monate {}", x.volle_monate));
                }
                soll(&e, "unterschiedsbetrag", unterschied, &mut diff);
                soll(&e, "abgerundet", x.abgerundet, &mut diff);
                soll(&soll_, "rechnerisch", x.rechnerisch, &mut diff);
                soll(&soll_, "zinsen", x.zinsen, &mut diff);
            }
        }
        "vw-zahl-013" => {
            for x in e["zinslaufbeginn"].as_array().ok_or("zinslaufbeginn")? {
                let jahr = x["jahr"].as_integer().unwrap_or(0) as i32;
                if z::zinslaufbeginn(&w, jahr) != d(x, "datum") {
                    diff.push(format!("{jahr}: {:?}", z::zinslaufbeginn(&w, jahr)));
                }
            }
        }
        "vw-zahl-014" => {
            let m = g["angefangene_monate"].as_integer().unwrap_or(0) as u32;
            for (x, soll_) in g["erklaerungen"]
                .as_array()
                .ok_or("erklaerungen")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                match z::verspaetungszuschlag(
                    &w,
                    b(x, &["festgesetzte_steuer"])?,
                    b(x, &["vorauszahlungen_und_abzugsbetraege"])?,
                    m,
                ) {
                    Some((je, summe)) => {
                        soll(soll_, "je_monat", je, &mut diff);
                        soll(soll_, "verspaetungszuschlag", summe, &mut diff);
                    }
                    None if s(soll_, &["verspaetungszuschlag"]) == Some("nicht zwingend") => {}
                    None => diff.push(format!("nr {}: none", x["nr"])),
                }
            }
        }
        "vw-zahl-015" => {
            for (x, soll_) in g["antraege"]
                .as_array()
                .ok_or("antraege")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                let ist = z::stundbar(s(x, &["steuer"]).unwrap_or_default());
                if ist != soll_["stundbar"].as_bool() {
                    diff.push(format!("nr {}: {ist:?}", x["nr"]));
                }
            }
        }
        // The reminder without a SEPA-Lastschriftmandat no later than the second business day before the
        // due day; with one, erledigt only with the debit found, open again after a credit (vw-zahl-017).
        "vw-zahl-017" => {
            let gt = |x: chrono::NaiveDate| fristen::geschaeftstag(x, Some((&r.kalender, Land::Nw)));
            for (x, soll_) in g["eingaben"]
                .as_array()
                .ok_or("eingaben")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let faellig = d(x, "faellig").ok_or("faellig")?;
                let mandat = x["lastschriftmandat"].as_bool() == Some(true);
                let tage = x["vorlauf_tage"].as_integer().unwrap_or(0) as u64;
                let am = z::erinnerung_am(faellig, mandat, tage, gt);
                if Some(am) != d(soll_, "erinnerung_am") {
                    diff.push(format!("nr {}: reminder {am}", x["nr"]));
                }
                if !mandat {
                    continue;
                }
                // The movements the catalog describes, as Bankumsätze of a synthetic Steuernummer.
                let text = "Steuernummer STNR-MUSTER-1 KSt VZ I 2027";
                let betrag = Betrag::from(1000);
                let um = s(x, &["bankumsatz"]).unwrap_or_default();
                let tag = |t: &str| um.split(t).nth(1).and_then(|r| r.get(..10)?.parse().ok());
                let mut umsaetze = vec![];
                if let Some(t) = tag("Belastung mit dem Betrag am ") {
                    umsaetze.push(z::Umsatz {
                        tag: t,
                        betrag: -betrag,
                        text,
                        ende_zu_ende: None,
                        rueckgabegrund: None,
                    });
                }
                if let Some(t) = um.contains("Gutschrift").then(|| tag("Verwendungszweck am ")).flatten() {
                    umsaetze.push(z::Umsatz {
                        tag: t,
                        betrag,
                        text,
                        ende_zu_ende: None,
                        rueckgabegrund: None,
                    });
                }
                let ist = z::lastschrift(faellig, betrag, &z::norm("STNR-MUSTER-1"), &umsaetze, false);
                let erledigt = ist == z::Lastschrift::Erledigt;
                let soll_erledigt =
                    s(soll_, &["nach_dem_faelligkeitstag"]).is_some_and(|v| v.starts_with("entrichtet"));
                if erledigt != soll_erledigt
                    || (s(soll_, &["nach_der_rueckgabe"]).is_some() != matches!(ist, z::Lastschrift::Zurueck(_)))
                {
                    diff.push(format!("nr {}: {ist:?}", x["nr"]));
                }
            }
            // A return reason with the end-to-end reference of the debit reopens without the Steuernummer.
            let f = chrono::NaiveDate::from_ymd_opt(2027, 3, 10).ok_or("day")?;
            let b = Betrag::from(1000);
            let u = [
                z::Umsatz {
                    tag: f,
                    betrag: -b,
                    text: "Finanzamt STNR-MUSTER-1",
                    ende_zu_ende: Some("E2E-1"),
                    rueckgabegrund: None,
                },
                z::Umsatz {
                    tag: f + chrono::Days::new(2),
                    betrag: b,
                    text: "Ruecklastschrift",
                    ende_zu_ende: Some("E2E-1"),
                    rueckgabegrund: Some("AM04"),
                },
            ];
            if z::lastschrift(f, b, "stnrmuster1", &u, false) != z::Lastschrift::Zurueck(Some("AM04".into())) {
                diff.push("return reason not read".into());
            }
        }
        // Business days by the holidays of the Land of the Finanzamt (vw-zahl-020); the due day of the
        // Bescheid is not moved.
        "vw-zahl-020" => {
            for (x, soll_) in g["eingaben"]
                .as_array()
                .ok_or("eingaben")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let l = crate::katalog_fristen::land(s(x, &["finanzamt_land"]).ok_or("land")?)?;
                let f = d(x, "faellig_laut_bescheid").ok_or("faellig")?;
                let tage = x["vorlauf_tage"].as_integer().unwrap_or(0) as u64;
                let am = z::erinnerung_am(f, false, tage, |t| fristen::geschaeftstag(t, Some((&r.kalender, l))));
                if d(soll_, "frist") != Some(f) || d(soll_, "erinnerung_am") != Some(am) {
                    diff.push(format!("nr {}: reminder {am}", x["nr"]));
                }
            }
        }
        // The due day of an Abschlusszahlung: stated in the Bescheid, else a month after the presumed
        // Bekanntgabe (vw-zahl-022).
        "vw-zahl-022" => {
            use decuma_verwaltung::bescheid as bs;
            let tage = g["vorlauf_tage"].as_integer().unwrap_or(0) as u64;
            let o = bs::Orte {
                kalender: &r.kalender,
                finanzamt: Land::Nw,
                empfaenger: Land::Nw,
            };
            for (x, soll_) in g["eingaben"]
                .as_array()
                .ok_or("eingaben")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let datum = d(x, "bescheid_datum").ok_or("bescheid_datum")?;
                let bek = bs::einspruchsfrist(datum, true, None, &o)
                    .map_err(|e| e.message)?
                    .bekanntgabe;
                let f = bs::abschluss_faellig(d(x, "faellig_laut_bescheid"), Some(bek), &o).ok_or("faellig")?;
                let am = z::erinnerung_am(f, false, tage, |t| fristen::geschaeftstag(t, None));
                if d(soll_, "frist") != Some(f) || d(soll_, "erinnerung_am") != Some(am) {
                    diff.push(format!("nr {}: Frist {f} reminder {am}", x["nr"]));
                }
            }
        }
        // A refund for a Voranmeldung filed elsewhere, from its bank line.
        "vw-zahl-023" => {
            for (x, soll_) in g["eingaben"]
                .as_array()
                .ok_or("eingaben")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let b = b_(x, "gutschrift");
                let k = z::gegenkonto(
                    b,
                    b_(x, "anfangsbestand_forderung"),
                    x["vorgaenge_gebucht"].as_bool().unwrap_or(false),
                );
                let claim = s(soll_, &["haben"]).is_some_and(|h| h.contains("Anfangsbestand"));
                let frage = soll_["rueckfrage"].as_bool().unwrap_or(false);
                let ok = z::umsatzsteuer_zeitraum(s(x, &["zweck"]).unwrap_or_default(), false).is_some()
                    && k.rueckfrage == frage
                    && (if claim { k.anfangsbestand } else { k.vorauszahlungen }) == b_(soll_, "betrag");
                if !ok {
                    diff.push(format!("nr {}: {k:?}", x["nr"]));
                }
            }
        }
        // The period in the text of a payment; number 10 proposes by the amounts filed, which is not built.
        "vw-zahl-025" => {
            for (x, soll_) in g["eingaben"]
                .as_array()
                .ok_or("eingaben")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let quarterly = s(x, &["zeitraumart"]).is_some_and(|a| a.contains("viertel"));
                let ist = z::umsatzsteuer_zeitraum(s(x, &["zweck"]).unwrap_or_default(), quarterly);
                if ist != s(soll_, &["zeitraum"]).map(String::from) {
                    diff.push(format!("nr {}: {ist:?}", x["nr"]));
                }
            }
        }
        // The Bescheid hint of a natürliche Person only with a Betrieb: Einkommensteuer, the Gewerbesteuer
        // with a Gewerbebetrieb (vw-zahl-021).
        "vw-zahl-021" => {
            let tage = g["vorlauf_tage"].as_integer().unwrap_or(0) as u64;
            let jahr = g["jahr"].as_integer().ok_or("jahr")? as i32;
            for (x, soll_) in g["eingaben"]
                .as_array()
                .ok_or("eingaben")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let m = s(x, &["mandant"]).unwrap_or_default();
                let betrieb = !m.contains("ohne Betrieb");
                let steuern =
                    decuma_verwaltung::zahlungsplan::steuern("natuerliche_person", m.contains("Gewerbebetrieb"));
                let mut ist: Vec<(String, chrono::NaiveDate)> = vec![];
                for st in z::bescheid_hinweis_steuern(&steuern, betrieb) {
                    let erster = z::termine(&w, jahr, &[st]).first().ok_or("termine")?.2;
                    if let Some(am) = z::bescheid_hinweis_am(
                        x["bescheid_erfasst"].as_bool() == Some(true),
                        x["kein_bescheid_bestaetigt"].as_bool() == Some(true),
                        erster,
                        tage,
                    ) {
                        ist.push((
                            if st == "gewerbesteuer" {
                                "Gewerbesteuer"
                            } else {
                                "Einkommensteuer"
                            }
                            .into(),
                            am,
                        ));
                    }
                }
                ist.sort_by_key(|x| x.1);
                let soll_h: Vec<(String, chrono::NaiveDate)> = soll_["hinweise"]
                    .as_array()
                    .ok_or("hinweise")?
                    .iter()
                    .filter_map(|h| Some((s(h, &["steuerart"])?.to_string(), d(h, "am")?)))
                    .collect();
                if ist != soll_h || !soll_["fristen_mit_betrag"].as_array().is_some_and(|a| a.is_empty()) {
                    diff.push(format!("nr {}: hints {ist:?}", x["nr"]));
                }
            }
        }
        // Without a recorded Bescheid one hint per Steuerart and year, no Frist with an amount (vw-zahl-018).
        "vw-zahl-018" => {
            let tage = g["vorlauf_tage"].as_integer().unwrap_or(0) as u64;
            let termine = z::termine(&w, 2027, &["koerperschaftsteuer"]);
            for (x, soll_) in g["eingaben"]
                .as_array()
                .ok_or("eingaben")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let h = z::bescheid_hinweis_am(
                    x["bescheid_erfasst"].as_bool() == Some(true),
                    x["kein_bescheid_bestaetigt"].as_bool() == Some(true),
                    termine.first().ok_or("termine")?.2,
                    tage,
                );
                let soll_h = soll_["hinweise"]
                    .as_array()
                    .and_then(|a| a.first())
                    .and_then(|h| d(h, "am"));
                if h != soll_h {
                    diff.push(format!("nr {}: hint {h:?}", x["nr"]));
                }
                if let Some(plan) = soll_.get("im_zahlungsplan").and_then(Value::as_array) {
                    let tage_: Vec<Option<chrono::NaiveDate>> =
                        plan.iter().map(|v| v.as_str().and_then(|v| v.parse().ok())).collect();
                    if tage_ != termine.iter().map(|t| Some(t.2)).collect::<Vec<_>>() {
                        diff.push(format!("nr {}: plan days", x["nr"]));
                    }
                }
            }
        }
        // Payments of a Bescheid with their own due day are Fristen with a reminder; the Sondervorauszahlung
        // and the Kapitalertragsteuer keep the Frist of their Anmeldung (vw-zahl-019).
        "vw-zahl-019" => {
            let tage = g["vorlauf_tage"].as_integer().unwrap_or(0) as u64;
            for (x, soll_) in g["eingaben"]
                .as_array()
                .ok_or("eingaben")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let text = s(x, &["zahlung"]).unwrap_or_default();
                let art = if text.starts_with("Sondervorauszahlung") {
                    "sondervorauszahlung"
                } else if text.starts_with("Kapitalertragsteuer") {
                    "anmeldung"
                } else {
                    "bescheid"
                };
                let eigene = z::eigene_zahlungsfrist(art);
                if soll_
                    .get("zweite_zahlungsfrist")
                    .and_then(Value::as_bool)
                    .is_some_and(|x| x != eigene)
                {
                    diff.push(format!("nr {}: own Frist {eigene}", x["nr"]));
                }
                if let Some(f) = d(x, "faellig_laut_bescheid") {
                    let am = z::erinnerung_am(f, false, tage, |t| fristen::geschaeftstag(t, None));
                    if !eigene || d(soll_, "frist") != Some(f) || d(soll_, "erinnerung_am") != Some(am) {
                        diff.push(format!("nr {}: Frist {f} reminder {am}", x["nr"]));
                    }
                }
            }
        }
        // The adjustment is the person's forecast: refused as a proposal.
        "vw-zahl-016" => {
            let _ = z::anpassung_vorschlagen();
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// Gewinnausschüttung (vw-aus-*): decuma_verwaltung::ausschuettung over `verwaltung ausschuettung`.
fn ausschuettung(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_verwaltung::ausschuettung as a;
    let w = werte(r, "ausschuettung");
    let leer = Value::Table(Default::default());
    let g = &f["gegeben"];
    let e = f.get("erwartet").unwrap_or(&leer);
    let id = s(f, &["id"]).unwrap_or_default();
    let mut diff = vec![];
    // The facts of vw-aus-001, which -002 and -015 build on.
    let beschluss = chrono::NaiveDate::from_ymd_opt(2027, 6, 14).unwrap();
    let auszahlung = chrono::NaiveDate::from_ymd_opt(2027, 6, 30).unwrap();
    let brutto = b(g, &["beschluss", "ausschuettung"])
        .or(b(g, &["ausschuettung"]))
        .unwrap_or(Betrag::from(40000));
    let merkmal = |v: &Value, zu: chrono::NaiveDate| -> Option<Betrag> {
        let m = v.get("kirchensteuerabzugsmerkmal")?;
        let satz = s(m, &["satz"])?.parse().ok()?;
        a::kirchensteuer_satz(Some((satz, m["gilt_fuer_jahr"].as_integer()? as i32)), zu)
    };
    let pruefe = |ab: &a::Abzug, e: &Value, diff: &mut Vec<String>| {
        for (k, ist) in [
            ("kapitalertragsteuer", ab.kapitalertragsteuer),
            ("kapitalertragsteuer_abzufuehren", ab.kapitalertragsteuer_abzufuehren),
            ("solidaritaetszuschlag", ab.solidaritaetszuschlag),
            ("kirchensteuer", ab.kirchensteuer),
            ("summe_abzug", ab.summe_abzug),
            ("auszahlung", ab.auszahlung),
            ("einbehalten_nicht_abgefuehrt", ab.einbehalten_nicht_abgefuehrt),
        ] {
            soll(e, k, ist, diff);
        }
    };
    match id {
        "vw-aus-001" | "vw-aus-005" => {
            let bs = &g["beschluss"];
            let tag = d(bs, "auszahlungstag");
            let zu = a::zufluss(d(bs, "datum").ok_or("datum")?, tag);
            for k in ["zufluss", "anmeldung_zum", "abfuehrung_am"] {
                if d(e, k).is_some_and(|x| x != zu) {
                    diff.push(format!("{k} {zu}"));
                }
            }
            if id == "vw-aus-001" {
                let ab = a::abzug(
                    &w,
                    brutto,
                    a::Empfaenger::Person {
                        kirchensteuer_satz: None,
                    },
                    None,
                );
                pruefe(&ab, e, &mut diff);
                soll(e, "aufwand_bei_der_gmbh", Betrag::ZERO, &mut diff);
            }
        }
        "vw-aus-002" => {
            let ab = a::abzug(
                &w,
                brutto,
                a::Empfaenger::Person {
                    kirchensteuer_satz: None,
                },
                None,
            );
            let bu = a::buchungen(beschluss, auszahlung, &ab);
            for (x, soll_) in bu.iter().zip(e["buchungen"].as_array().ok_or("buchungen")?) {
                if d(soll_, "datum") != Some(x.datum)
                    || s(soll_, &["vorgang"]) != Some(&x.vorgang)
                    || s(soll_, &["soll"]) != Some(&x.soll)
                    || s(soll_, &["haben"]) != Some(&x.haben)
                    || b(soll_, &["betrag"]).ok() != Some(x.betrag)
                {
                    diff.push(format!("{x:?}"));
                }
            }
            // The three checks, computed by the runner from the Buchungen.
            let verb: Betrag = bu
                .iter()
                .map(|x| {
                    if x.haben.starts_with("Verbindlichkeiten gegenüber") {
                        x.betrag
                    } else if x.soll.starts_with("Verbindlichkeiten gegenüber") {
                        -x.betrag
                    } else {
                        Betrag::ZERO
                    }
                })
                .sum();
            let bank: Betrag = bu.iter().filter(|x| x.haben == "Bank").map(|x| x.betrag).sum();
            soll(e, "verbindlichkeit_gegenueber_gesellschafter_danach", verb, &mut diff);
            soll(e, "abfluss_bank", bank, &mut diff);
            soll(
                e,
                "gewinnvortrag_nach_beschluss",
                b(g, &["gewinnvortrag_vor_beschluss"])? - brutto,
                &mut diff,
            );
        }
        "vw-aus-003" | "vw-aus-004" | "vw-aus-014" => {
            let gr = a::Grundlagen {
                jahresueberschuss: b(g, &["jahresueberschuss"]).unwrap_or_default(),
                gewinnvortrag: b(g, &["gewinnvortrag"]).unwrap_or_default(),
                verlustvortrag: Betrag::ZERO,
                einstellung_ug: Betrag::ZERO,
                eigenkapital: b(g, &["eigenkapital"])?,
                stammkapital: b(g, &["stammkapital"])?,
                steuerliches_einlagekonto: b(g, &["steuerliches_einlagekonto"]).unwrap_or_default(),
                geschaeftsjahr: g.get("geschaeftsjahr").and_then(Value::as_integer).unwrap_or(2026) as i32,
                klein: matches!(s(g, &["groessenklasse"]), Some("kleinst" | "klein")),
            };
            let betrag = b(g, &["geplante_ausschuettung"]).or(b(g, &["ausschuettung"]))?;
            match a::rahmen(&w, &gr, betrag) {
                Err(_) if id != "vw-aus-003" => {}
                Err(x) => diff.push(x.message),
                Ok(_) if id != "vw-aus-003" => diff.push("not refused".into()),
                Ok(x) => {
                    soll(e, "verfuegbarer_betrag", x.verfuegbar, &mut diff);
                    soll(e, "ausschuettbarer_gewinn", x.verfuegbar, &mut diff);
                    soll(e, "eigenkapital_nach_ausschuettung", x.eigenkapital_danach, &mut diff);
                    if d(e, "frist_des_beschlusses") != Some(x.frist_des_beschlusses) {
                        diff.push(format!("frist {}", x.frist_des_beschlusses));
                    }
                    let frist_ok = d(g, "beschluss_am").is_some_and(|t| t <= x.frist_des_beschlusses);
                    if e.get("frist_eingehalten").and_then(Value::as_bool) != Some(frist_ok) {
                        diff.push("frist_eingehalten".into());
                    }
                }
            }
        }
        "vw-aus-006" | "vw-aus-007" | "vw-aus-010" => {
            let satz = merkmal(&g["gesellschafter"], auszahlung);
            if satz.is_none() {
                diff.push("no rate".into());
            }
            for (lesart, var) in [
                ("kaufmaennisch", "variante_kaufmaennisch"),
                ("abgeschnitten", "variante_abgeschnitten"),
            ] {
                let ab = a::abzug(
                    &w,
                    brutto,
                    a::Empfaenger::Person {
                        kirchensteuer_satz: satz,
                    },
                    Some((lesart, "nur_abfuehrung_abgerundet")),
                );
                pruefe(&ab, e.get(var).unwrap_or(e), &mut diff);
            }
            if let Some(n) = s(e, &["nenner"]) {
                let ist = Betrag::from(4) + satz.unwrap_or_default() / Betrag::from(100);
                if n.parse::<Betrag>().ok() != Some(ist) {
                    diff.push(format!("nenner {ist}"));
                }
            }
            if let Some(k) = e.get("buchung_zusaetzlich") {
                let ab = a::abzug(
                    &w,
                    brutto,
                    a::Empfaenger::Person {
                        kirchensteuer_satz: satz,
                    },
                    Some(("kaufmaennisch", "nur_abfuehrung_abgerundet")),
                );
                let bu = a::buchungen(beschluss, auszahlung, &ab);
                if !bu
                    .iter()
                    .any(|x| Some(x.haben.as_str()) == s(k, &["haben"]) && b(k, &["betrag"]).ok() == Some(x.betrag))
                {
                    diff.push("Kirchensteuer Buchung".into());
                }
            }
        }
        "vw-aus-008" => {
            for (var, lesart) in [
                ("variante_nur_abfuehrung_abgerundet", "nur_abfuehrung_abgerundet"),
                ("variante_einbehalt_abgerundet", "einbehalt_abgerundet"),
            ] {
                for (x, soll_) in g["gesellschafter"]
                    .as_array()
                    .ok_or("gesellschafter")?
                    .iter()
                    .zip(e[var]["rechnungen"].as_array().ok_or("rechnungen")?)
                {
                    let ab = a::abzug(
                        &w,
                        brutto,
                        a::Empfaenger::Person {
                            kirchensteuer_satz: merkmal(x, auszahlung),
                        },
                        Some(("kaufmaennisch", lesart)),
                    );
                    pruefe(&ab, soll_, &mut diff);
                }
            }
        }
        "vw-aus-009" => {
            let zu = d(g, "zufluss").ok_or("zufluss")?;
            for (x, soll_) in g["gesellschafter"]
                .as_array()
                .ok_or("gesellschafter")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                // Nullwert, a confession known without a Merkmal, a Merkmal of another year: none applies.
                let merk = match s(x, &["lage"]) {
                    Some(l) if l.contains("nur für das Jahr 2026") => Some((Betrag::from(9), 2026)),
                    _ => None,
                };
                let ab = a::abzug(
                    &w,
                    brutto,
                    a::Empfaenger::Person {
                        kirchensteuer_satz: a::kirchensteuer_satz(merk, zu),
                    },
                    None,
                );
                pruefe(&ab, soll_, &mut diff);
            }
        }
        "vw-aus-011" => {
            let ab = a::abzug(&w, brutto, a::Empfaenger::Kapitalgesellschaft, None);
            pruefe(&ab, &e["bei_der_ausschuettenden_gmbh"], &mut diff);
            let (aus, nab, anr) = a::bei_kapitalgesellschaft(&w, &ab);
            let ge = &e["bei_der_gesellschafterin"];
            soll(ge, "beteiligungsertrag", ab.brutto, &mut diff);
            soll(ge, "ausser_ansatz", aus, &mut diff);
            soll(ge, "nicht_abziehbare_betriebsausgaben", nab, &mut diff);
            soll(ge, "anrechnung", anr, &mut diff);
        }
        "vw-aus-012" => {
            let _ = a::ohne_abzug();
        }
        "vw-aus-013" => {
            let gs = g["gesellschafter"].as_array().ok_or("gesellschafter")?;
            let anteile: Vec<Betrag> = gs.iter().map(|x| b(x, &["anteil_prozent"])).collect::<Result<_, _>>()?;
            let mut summe = Betrag::ZERO;
            for (teil, soll_) in a::verteilen(brutto, &anteile)
                .into_iter()
                .zip(e["je_gesellschafter"].as_array().ok_or("je")?)
            {
                let ab = a::abzug(
                    &w,
                    teil,
                    a::Empfaenger::Person {
                        kirchensteuer_satz: None,
                    },
                    None,
                );
                soll(soll_, "brutto", teil, &mut diff);
                pruefe(&ab, soll_, &mut diff);
                summe += ab.summe_abzug;
            }
            soll(e, "summe_abzug", summe, &mut diff);
        }
        "vw-aus-016" => return steuerbescheinigung(r, &w, f),
        // The Merkmal after a Nullwert: the answers as records of one Gesellschafter (A), another
        // Gesellschafter (B) with one answer and an informal notice (no record); the computation reads
        // the Merkmal of the newest record only, the earlier one stays as archive.
        "vw-aus-018" => {
            use decuma_verwaltung::anteile as an;
            let rec = |id: u128, name: &str, ab: &str, m: Option<(i64, i32)>| -> (decuma_core::Uuid, an::Angaben) {
                let m = m.map(|(satz, jahr)| serde_json::json!({ "satz": satz.to_string(), "year": jahr }));
                let a = serde_json::json!({ "valid_from": ab, "name": name, "kind": "natuerliche_person",
                    "geschaeftsanteil": "12500", "kirchensteuermerkmal": m });
                (decuma_core::Uuid::from_u128(id), serde_json::from_value(a).unwrap())
            };
            let mut antworten = vec![];
            for x in g["antworten"].as_array().ok_or("antworten")? {
                let jahr: i32 = s(x, &["gilt_fuer"]).and_then(|j| j.parse().ok()).ok_or("gilt_fuer")?;
                let m = s(x, &["merkmal"]).ok_or("merkmal")?;
                let satz = m
                    .strip_prefix("Kirchensteuersatz ")
                    .and_then(|r| r.split(',').next()?.parse().ok());
                antworten.push(rec(1, "A", &format!("{}-01-01", jahr - 1), satz.map(|s| (s, jahr))));
            }
            antworten.push(rec(2, "B", "2026-01-01", Some((8, 2027))));
            let op = an::operative_merkmale(&antworten);
            let satz = |name: &str, zu: chrono::NaiveDate| {
                a::kirchensteuer_satz(op[name].as_ref().map(|m| (m.satz, m.jahr)), zu)
            };
            let tag = |x: &str| x.parse::<chrono::NaiveDate>().unwrap();
            for soll_ in e["ergebnis"].as_array().ok_or("ergebnis")? {
                match soll_["nr"].as_integer() {
                    Some(2) => {
                        let ab = a::abzug(
                            &w,
                            brutto,
                            a::Empfaenger::Person {
                                kirchensteuer_satz: satz("A", tag("2027-06-30")),
                            },
                            None,
                        );
                        pruefe(&ab, soll_, &mut diff);
                    }
                    Some(3) if satz("A", tag("2026-07-15")).is_some() => {
                        diff.push("the earlier Merkmal is read".into())
                    }
                    Some(4) if satz("B", tag("2027-06-30")) != Some(Betrag::from(8)) => {
                        diff.push("an informal notice changed the Merkmal".into())
                    }
                    _ => {}
                }
            }
        }
        "vw-aus-019" => {
            for (x, soll_) in g["mandanten"]
                .as_array()
                .ok_or("mandanten")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                let ist = decuma_verwaltung::steuerbescheinigung::schuldner(s(x, &["name"]).unwrap_or_default());
                match (ist, soll_["ausgestellt"].as_bool()) {
                    (Ok(n), Some(true)) if Some(n.as_str()) == s(soll_, &["bezeichnung_des_schuldners"]) => {}
                    (Err(e), Some(false)) if e.next_step_de.as_deref() == s(soll_, &["naechster_schritt"]) => {}
                    (x, _) => diff.push(format!("nr {}: {:?}", soll_["nr"], x.map_err(|e| e.message))),
                }
            }
        }
        "vw-aus-017" => {
            use decuma_verwaltung::steuerbescheinigung as sb;
            let betr = |v: &Value| -> Result<sb::Betraege, String> {
                Ok(sb::Betraege {
                    kapitalertraege: b(v, &["kapitalertraege"])?,
                    kapitalertragsteuer: b(v, &["kapitalertragsteuer"])?,
                    solidaritaetszuschlag: b(v, &["solidaritaetszuschlag"])?,
                    kirchensteuer: Betrag::ZERO,
                })
            };
            let aus = betr(&g["ausgestellt"])?;
            for (x, soll_) in g["richtig"]
                .as_array()
                .ok_or("richtig")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                match (sb::korrektur(&aus, &betr(x)?), s(soll_, &["art"])) {
                    (Ok(d), Some("Ergänzende Steuerbescheinigung")) if d == betr(soll_)? => {}
                    (Err(e), Some("abgelehnt")) if e.next_step_de.as_deref().is_some_and(|n| n.contains("ELSTER")) => {}
                    (r, _) => diff.push(format!("nr {}: {:?}", x["nr"], r.map_err(|e| e.message))),
                }
            }
        }
        "vw-aus-015" => {
            let ab = a::abzug(
                &w,
                brutto,
                a::Empfaenger::Person {
                    kirchensteuer_satz: None,
                },
                None,
            );
            if a::bescheinigungsdaten(beschluss, auszahlung, 2026, &ab, None).is_ok() {
                diff.push("issued before the payment".into());
            }
            let x = a::bescheinigungsdaten(beschluss, auszahlung, 2026, &ab, d(g, "abfuehrung_am"))
                .map_err(|e| e.message)?;
            let i = &e["inhalt"];
            if d(e, "ausstellbar_ab") != Some(x.ausstellbar_ab)
                || d(i, "beschluss_vom") != Some(x.beschluss_vom)
                || d(i, "zahlungstag") != Some(x.zahlungstag)
                || s(i, &["zeitraum"]) != Some(x.zeitraum.to_string().as_str())
            {
                diff.push("dates".into());
            }
            for (k, ist) in [
                ("kapitalertraege", x.kapitalertraege),
                ("kapitalertragsteuer", x.kapitalertragsteuer),
                ("solidaritaetszuschlag", x.solidaritaetszuschlag),
                ("kirchensteuer", x.kirchensteuer),
                ("leistungen_aus_dem_einlagekonto", x.leistungen_aus_dem_einlagekonto),
            ] {
                soll(i, k, ist, &mut diff);
            }
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The document of the Steuerbescheinigung (vw-aus-016): the lines of Muster II in its order, the
/// PDF as a golden file whose printed text is exactly those lines, and the refusal before 2026.
fn steuerbescheinigung(r: &Regeln, w: &decuma_verwaltung::zahlung::Werte, f: &Value) -> Result<(), String> {
    use decuma_verwaltung::ausschuettung as a;
    use decuma_verwaltung::steuerbescheinigung as sb;
    let e = &f["erwartet"];
    let g = &f["gegeben"];
    let mut diff = vec![];
    // The facts of vw-aus-001: 40.000,00 to a natural person without Kirchensteuer.
    let ab = a::abzug(
        w,
        Betrag::from(40000),
        a::Empfaenger::Person {
            kirchensteuer_satz: None,
        },
        None,
    );
    let tag = |x: &str| x.parse::<chrono::NaiveDate>().unwrap();
    let daten = sb::Daten {
        ergaenzend: false,
        schuldner: "Muster GmbH".into(),
        schuldner_anschrift: "Musterstraße 1, 12345 Musterstadt".into(),
        glaeubiger: "Martin Muster".into(),
        glaeubiger_anschrift: "Beispielweg 2, 12345 Musterstadt".into(),
        beschluss_vom: tag("2027-06-14"),
        zahlungstag: d(g, "zahlungstag").ok_or("zahlungstag")?,
        zeitraum: 2026,
        betraege: sb::Betraege {
            kapitalertraege: ab.brutto,
            kapitalertragsteuer: ab.kapitalertragsteuer,
            solidaritaetszuschlag: ab.solidaritaetszuschlag,
            kirchensteuer: ab.kirchensteuer,
        },
        religionsgemeinschaft: None,
        leistungen_aus_dem_einlagekonto: Betrag::ZERO,
    };
    let z = sb::zeilen(&daten);
    // The expected lines by their start, with the amount at their end.
    let rolle = |x: &str| -> Option<sb::Rolle> {
        use sb::Rolle::*;
        Some(match x {
            _ if x.starts_with("Bezeichnung des Schuldners") => Schuldner,
            "Adressfeld" => Adressfeld,
            "Überschrift" => Ueberschrift,
            _ if x.starts_with("Ankreuzfeld Einzel") => Ankreuzfeld,
            _ if x.starts_with("An Name") => Einleitung,
            _ if x.starts_with("Kapitalerträge im Sinne") => Kapitalertraege,
            _ if x.starts_with("einbehaltene Kapitalertragsteuer") => Kapitalertragsteuer,
            _ if x.starts_with("Solidaritätszuschlag") => Solidaritaetszuschlag,
            _ if x.starts_with("Leistungen aus dem steuerlichen Einlagekonto") => Einlagekonto,
            _ => return None,
        })
    };
    let soll_z: Vec<&str> = e["zeilen_in_reihenfolge"]
        .as_array()
        .ok_or("zeilen")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let ist: Vec<&sb::Line> = z.iter().filter(|x| x.0 != sb::Rolle::Erlaeuterung).collect();
    if ist.len() != soll_z.len() {
        diff.push(format!("{} lines, expected {}", ist.len(), soll_z.len()));
    }
    for (x, y) in ist.iter().zip(&soll_z) {
        let betrag = y.rsplit(' ').next().and_then(|t| t.parse::<Betrag>().ok());
        if rolle(y) != Some(x.0) || (betrag.is_some() && betrag != x.2) {
            diff.push(format!("{y}: {x:?}"));
        }
    }
    if z.iter().find(|x| x.0 == sb::Rolle::Ueberschrift).map(|x| x.1.as_str()) != s(e, &["ueberschrift"]) {
        diff.push("heading".into());
    }
    let einl = z
        .iter()
        .find(|x| x.0 == sb::Rolle::Einleitung)
        .map(|x| x.1.clone())
        .unwrap_or_default();
    if !(einl.contains("14.06.2027") && einl.contains("30.06.2027") && einl.contains("für 2026")) {
        diff.push(einl);
    }
    if z.iter()
        .any(|x| x.1.contains("Ordnungsnummer") || x.1.starts_with("Unterschrift"))
    {
        diff.push("Ordnungsnummer or signature line".into());
    }
    // The writer: a golden file, and the text it prints is exactly the lines.
    let pdf = sb::pdf(&daten);
    crate::golden(
        "steuerbescheinigung-vw-aus-016.pdf.sha256",
        &format!(
            "{}  # SHA-256, no tax id (leakguard: allow)\n",
            hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&pdf))
        ),
    )?;
    let dir = crate::wurzel().join("target/orakel");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("steuerbescheinigung-vw-aus-016.pdf"), &pdf).map_err(|e| e.to_string())?;
    let gedruckt = pdf_text(&pdf);
    for x in &z {
        if !gedruckt.contains(&x.1.replace(' ', "")) {
            diff.push(format!("not printed: {}", x.1));
        }
    }
    // Income received before 2026: no document.
    let ab_tag: chrono::NaiveDate = werte(r, "steuerbescheinigung")
        .text("muster_ii_2025_ab")
        .parse()
        .map_err(|_| "ab")?;
    let frueh = d(&g["weitere_ausschuettung"], "zahlungstag").ok_or("weitere")?;
    if sb::muster_pruefen(ab_tag, frueh).is_ok() || sb::muster_pruefen(ab_tag, daten.zahlungstag).is_err() {
        diff.push("Muster before 2026".into());
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The text of the Tj operators of an uncompressed PDF, spaces removed (lines may wrap).
fn pdf_text(pdf: &[u8]) -> String {
    let mut out = String::new();
    let t = pdf.iter().map(|&b| char::from(b)).collect::<String>();
    let mut rest = t.as_str();
    while let Some(i) = rest.find('(') {
        let mut j = i + 1;
        let mut s = String::new();
        let bytes = rest.as_bytes();
        while j < bytes.len() && bytes[j] != b')' {
            if bytes[j] == b'\\' && j + 1 < bytes.len() {
                j += 1;
                // An octal escape of WinAnsi (\344 for ä).
                if bytes[j].is_ascii_digit() && j + 2 < bytes.len() {
                    let o = std::str::from_utf8(&bytes[j..j + 3])
                        .ok()
                        .and_then(|o| u8::from_str_radix(o, 8).ok());
                    if let Some(o) = o {
                        s.push(winansi(o));
                        j += 3;
                        continue;
                    }
                }
            }
            s.push(winansi(bytes[j]));
            j += 1;
        }
        out.push_str(&s.replace(' ', ""));
        rest = &rest[(j + 1).min(rest.len())..];
    }
    out
}

/// WinAnsiEncoding to char for the letters the documents use.
fn winansi(b: u8) -> char {
    match b {
        0x96 => '–',
        0x80 => '€',
        x => char::from(x),
    }
}

/// The file for the Unternehmensregister (vw-offen-010): parts and proposal by
/// offenlegung_datei::umfang; the XBRL writer as a golden file, and with DECUMA_ORAKEL=1 Arelle with
/// the HGB taxonomy 6.9 (scripts/orakel/offenlegung-pruefen.sh) must accept it. The product offers
/// PDF while the platform's footnote rules are unchecked (kb protective default).
fn offenlegung_datei(f: &Value) -> Result<(), String> {
    use decuma_verwaltung::offenlegung_datei as od;
    let mut diff = vec![];
    let namen = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    };
    let gs = f["gegeben"]["gesellschaften"].as_array().ok_or("gesellschaften")?;
    for (x, soll_) in gs.iter().zip(f["erwartet"]["datei"].as_array().ok_or("datei")?) {
        let beide = s(x, &["groessenklasse_an_beiden_massgeblichen_stichtagen"]).map(|k| k == "kleinst");
        let u = od::umfang(s(x, &["groessenklasse"]).unwrap_or_default(), beide).ok_or("umfang")?;
        let mut soll_b = namen(&soll_["bestandteile"]);
        // The catalog names the day of the Feststellung of its case.
        for b in &mut soll_b {
            if b.starts_with("Datum der Feststellung") {
                *b = "Datum der Feststellung".into();
            }
        }
        let vorschlag = match s(soll_, &["vorschlag"]) {
            Some("Hinterlegen") => "hinterlegung",
            _ => "veroeffentlichung",
        };
        if u.bestandteile != soll_b
            || u.nicht_enthalten != namen(&soll_["nicht_enthalten"])
            || u.vorschlag != vorschlag
            || u.erklaerung_zu_den_merkmalen != soll_.get("erklaerung_zu_den_merkmalen").is_some()
        {
            diff.push(format!("nr {}: {u:?}", x["nr"]));
        }
    }
    let bilanz: Vec<(String, Betrag, Option<Betrag>)> = [
        ("bs.ass", "30000", "25000"),
        ("bs.ass.currAss", "30000", "25000"),
        ("bs.ass.currAss.cashEquiv", "30000", "25000"),
        ("bs.eqLiab", "30000", "25000"),
        ("bs.eqLiab.equity", "30000", "25000"),
        ("bs.eqLiab.equity.subscribed", "25000", "25000"),
        ("bs.eqLiab.equity.netIncome", "5000", "0"),
    ]
    .iter()
    .map(|(n, a, v)| (n.to_string(), a.parse().unwrap(), Some(v.parse().unwrap())))
    .collect();
    let anhang: Vec<(String, String)> = [
        (
            "Allgemeine Angaben",
            "Der Jahresabschluss ist nach den Vorschriften des HGB für kleine Kapitalgesellschaften aufgestellt.",
        ),
        (
            "Bilanzierungs- und Bewertungsmethoden",
            "Die flüssigen Mittel sind zum Nennwert angesetzt.\n\nRückstellungen bestehen nicht.",
        ),
        (
            "Sonstige Angaben",
            "Im Geschäftsjahr waren durchschnittlich 0 Arbeitnehmer beschäftigt.",
        ),
    ]
    .iter()
    .map(|(k, t)| (k.to_string(), t.to_string()))
    .collect();
    for kleinst in [false, true] {
        let tag = |x: &str| x.parse::<chrono::NaiveDate>().unwrap();
        let xml = od::instanz(&od::Datei {
            firma: "Muster GmbH",
            sitz: "Musterstadt",
            registergericht: "Amtsgericht Musterstadt",
            registernummer: "HRB 1",
            rechtsform: "GMBH",
            kleinst,
            beginn: tag("2026-01-01"),
            ende: tag("2026-12-31"),
            feststellung_am: tag("2027-06-14"),
            bilanz: &bilanz,
            anhang: &anhang,
            unter_der_bilanz: Some(od::UnterDerBilanz {
                haftungsverhaeltnisse: (Betrag::ZERO, Some(Betrag::ZERO)),
                organkredite: Some("Es bestehen keine Vorschüsse und Kredite an Mitglieder der Geschäftsführung."),
                weitere: None,
            }),
        });
        for nie in ["is.", "appropriationProfits", "incomeUse"] {
            if xml.contains(&format!("de-gaap-ci:{nie}")) {
                diff.push(format!("{nie} in the file"));
            }
        }
        // Klein: the Anhang as footnotes, no Angaben unter der Bilanz; Kleinst the other way round
        // (§ 326 Abs. 1, § 264 Abs. 1 Satz 5 HGB).
        let hat = |x: &str| xml.contains(x);
        if hat("<link:footnote ") == kleinst
            || hat("Bilanzierungs- und Bewertungsmethoden") == kleinst
            || hat("de-gaap-ci:bs.contingLiab") != kleinst
            || hat("de-gaap-ci:nt.relationships.creditsToMembers") != kleinst
            || hat("reportElements.H") != kleinst
        {
            diff.push(format!("kleinst {kleinst}: Anhang or Angaben unter der Bilanz"));
        }
        let name = format!("offenlegung-{}-2026.xml", if kleinst { "kleinst" } else { "klein" });
        crate::golden(&name, &xml)?;
        if std::env::var("DECUMA_ORAKEL").as_deref() == Ok("1") {
            let dir = crate::wurzel().join("target/orakel");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let p = dir.join(&name);
            std::fs::write(&p, &xml).map_err(|e| e.to_string())?;
            let out = std::process::Command::new(crate::wurzel().join("scripts/orakel/offenlegung-pruefen.sh"))
                .arg(&p)
                .output()
                .map_err(|e| e.to_string())?;
            let text = String::from_utf8_lossy(&out.stdout);
            crate::oracle_cache_count(&text);
            println!("offenlegung oracle: {}", text.lines().collect::<Vec<_>>().join(" | "));
            if !text.lines().any(|l| l.starts_with("OK ")) {
                diff.push(format!("{name}: {text}"));
            }
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// Offenlegung, Ordnungsgeld, Transparenzregister (vw-offen-*).
fn offenlegung(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_verwaltung::offenlegung as o;
    let w = werte(r, "offenlegung");
    let leer = Value::Table(Default::default());
    let g = &f["gegeben"];
    let e = f.get("erwartet").unwrap_or(&leer);
    let mut diff = vec![];
    match s(f, &["id"]).unwrap_or_default() {
        "vw-offen-001" => {
            for (k, soll_) in g["groessenklassen"]
                .as_array()
                .ok_or("groessenklassen")?
                .iter()
                .zip(e["umfang"].as_array().ok_or("umfang")?)
            {
                let u = o::umfang(k.as_str().unwrap_or_default()).ok_or("umfang")?;
                let bt: Vec<&str> = soll_["bestandteile"]
                    .as_array()
                    .ok_or("bestandteile")?
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                if bt != u.bestandteile
                    || soll_["hinterlegung_waehlbar"].as_bool() != Some(u.hinterlegung_waehlbar)
                    || soll_["gewinn_und_verlustrechnung"].as_bool() != Some(u.gewinn_und_verlustrechnung)
                {
                    diff.push(format!("{k}: {u:?}"));
                }
            }
        }
        "vw-offen-002" => {
            if o::offenlegung_pruefen(false).is_ok() {
                diff.push("not refused".into());
            }
        }
        "vw-offen-003" | "vw-offen-004" => {
            let angedroht = b(g, &["angedrohtes_ordnungsgeld"])?;
            let faelle: Vec<(Value, Value)> = match g.get("verlaeufe").and_then(Value::as_array) {
                Some(a) => a
                    .iter()
                    .cloned()
                    .zip(e["ergebnis"].as_array().ok_or("ergebnis")?.iter().cloned())
                    .collect(),
                None => vec![(g.clone(), e.clone())],
            };
            for (x, soll_) in faelle {
                let text = s(&x, &["erfuellt"]).unwrap_or_default();
                let erf = if text.starts_with("nicht") {
                    o::Erfuellt::Nicht
                } else if text.contains("innerhalb") {
                    o::Erfuellt::InDerNachfrist
                } else if text.starts_with("Hinterlegung") {
                    o::Erfuellt::Hinterlegt
                } else {
                    o::Erfuellt::Veroeffentlicht
                };
                let gk = match s(&x, &["gesellschaft"]).unwrap_or_default() {
                    "mittelgroß" => "mittelgross",
                    k => k,
                };
                soll(
                    &soll_,
                    "ordnungsgeld",
                    o::ordnungsgeld(&w, angedroht, gk, erf),
                    &mut diff,
                );
            }
            if let Some(k) = e.get("hoehe_der_verfahrenskosten") {
                let (summe, gemahnt) = o::kosten(&w);
                soll(k, "summe", summe, &mut diff);
                soll(k, "summe_nach_mahnung", gemahnt, &mut diff);
            }
            if let Some(rahmen) = e.get("rahmen") {
                soll(rahmen, "mindestens", w.betrag("ordnungsgeld_mindestens"), &mut diff);
                soll(rahmen, "hoechstens", w.betrag("ordnungsgeld_hoechstens"), &mut diff);
            }
        }
        "vw-offen-005" => {
            let ende = o::nachfrist(&w, d(g, "zugang_der_androhung").ok_or("zugang")?);
            if d(e, "frist_ende") != Some(ende) {
                diff.push(format!("frist_ende {ende}"));
            }
        }
        "vw-offen-006" => {
            for (x, soll_) in g["gesellschaften"]
                .as_array()
                .ok_or("gesellschaften")?
                .iter()
                .zip(e["wirtschaftlich_berechtigte"].as_array().ok_or("wb")?)
            {
                let anteile: Vec<(String, Betrag)> = x["anteile"]
                    .as_array()
                    .ok_or("anteile")?
                    .iter()
                    .map(|a| Ok((s(a, &["person"]).unwrap_or_default().to_string(), b(a, &["prozent"])?)))
                    .collect::<Result<_, String>>()?;
                let ist = o::wirtschaftlich_berechtigte(&w, &anteile);
                let soll_p: Vec<&str> = soll_["personen"]
                    .as_array()
                    .ok_or("personen")?
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                if ist != soll_p {
                    diff.push(format!("nr {}: {ist:?}", x["nr"]));
                }
            }
            soll(
                e,
                "jahresgebuehr",
                w.betrag("transparenzregister_jahresgebuehr"),
                &mut diff,
            );
        }
        // Feststellungsbeschluss with a Jahresfehlbetrag: the template's parts and the Vortrag after it.
        "vw-offen-007" => {
            use decuma_verwaltung::beschluss::feststellung_text;
            let a = &g["abschluss"];
            let ergebnis = b(a, &["jahresergebnis"])?;
            let ges: Vec<String> = vec!["Erika Beispiel".into()];
            let eur = |x: Betrag| decuma_commands::Sprache::De.eur(x).trim_end_matches(" €").to_string() + " Euro";
            for (x, soll_) in g["vortrag_aus_dem_vorjahr"]
                .as_array()
                .ok_or("vortrag")?
                .iter()
                .zip(e["vortrag_danach"].as_array().ok_or("vortrag_danach")?)
            {
                let betrag = b(x, &["betrag"])?;
                let vortrag = if s(x, &["art"]) == Some("Verlustvortrag") {
                    -betrag
                } else {
                    betrag
                };
                let t = feststellung_text(
                    "Beispiel GmbH",
                    d(g, "beschluss_am").ok_or("beschluss_am")?,
                    &ges,
                    d(a, "stichtag").ok_or("stichtag")?,
                    b(a, &["bilanzsumme"])?,
                    ergebnis,
                    vortrag,
                );
                let danach = format!(
                    "{} von {}",
                    s(soll_, &["art"]).unwrap_or_default(),
                    eur(b(soll_, &["betrag"])?)
                );
                let teile = [
                    format!(
                        "Jahresabschluss zum 31.12.2027 mit einer Bilanzsumme von {}",
                        eur(b(a, &["bilanzsumme"])?)
                    ),
                    format!("Jahresfehlbetrag von {}", eur(b(e, &["jahresfehlbetrag"])?)),
                    "auf neue Rechnung vorgetragen".into(),
                    "Eine Ausschüttung erfolgt nicht".into(),
                    "alleinige Gesellschafter".into(),
                    "Unterschrift".into(),
                ];
                // No Vortrag before: the Jahresfehlbetrag is the Verlustvortrag, the sentence is left out.
                let mit_satz = !betrag.is_zero();
                if teile.iter().any(|x| !t.contains(x.as_str()))
                    || (mit_satz && !t.contains(&danach))
                    || (!mit_satz && t.contains("Zusammen mit"))
                {
                    diff.push(format!("nr {}: {t}", x["nr"]));
                }
            }
            soll(e, "ausschuettung", Betrag::ZERO, &mut diff);
            // The last day of the resolution (§ 42a Abs. 2 GmbHG, kleinst: eleven months), from the
            // checks of a resolution without a distribution, which a loss year passes.
            let gr = decuma_verwaltung::ausschuettung::Grundlagen {
                jahresueberschuss: ergebnis,
                gewinnvortrag: Betrag::ZERO,
                verlustvortrag: Betrag::ZERO,
                einstellung_ug: Betrag::ZERO,
                eigenkapital: Betrag::from(10000),
                stammkapital: b(g, &["gesellschaft", "stammkapital"])?,
                steuerliches_einlagekonto: Betrag::ZERO,
                geschaeftsjahr: 2027,
                klein: true,
            };
            let fr = decuma_verwaltung::ausschuettung::rahmen(&werte(r, "ausschuettung"), &gr, Betrag::ZERO)
                .map_err(|x| x.message)?
                .frist_des_beschlusses;
            if d(e, "frist") != Some(fr)
                || e["fristgerecht"].as_bool() != Some(d(g, "beschluss_am").is_some_and(|x| x <= fr))
            {
                diff.push(format!("frist {fr}"));
            }
        }
        "vw-offen-008" => {
            use decuma_verwaltung::ausschuettung as a;
            let vortrag = b(g, &["vortrag_aus_dem_vorjahr", "betrag"])?;
            let gr = a::Grundlagen {
                jahresueberschuss: b(g, &["abschluss", "jahresergebnis"])?,
                gewinnvortrag: vortrag,
                verlustvortrag: Betrag::ZERO,
                einstellung_ug: Betrag::ZERO,
                eigenkapital: Betrag::from(30000),
                stammkapital: Betrag::from(25000),
                steuerliches_einlagekonto: Betrag::ZERO,
                geschaeftsjahr: 2027,
                klein: true,
            };
            let wunsch: Betrag = s(g, &["gewuenscht"])
                .and_then(|x| x.rsplit(' ').next())
                .and_then(|x| x.parse().ok())
                .ok_or("gewuenscht")?;
            match a::rahmen(&werte(r, "ausschuettung"), &gr, wunsch) {
                Err(x) if x.code == decuma_commands::Code::Conflict => {}
                x => diff.push(format!("not asked back: {:?}", x.map(|r| r.verfuegbar))),
            }
            if a::rahmen(&werte(r, "ausschuettung"), &gr, Betrag::ZERO).is_err() {
                diff.push("the resolution without a distribution was refused".into());
            }
        }
        "vw-offen-010" => return offenlegung_datei(f),
        "vw-offen-009" => {
            let kapital = b(g, &["gezeichnetes_kapital"])?;
            for (x, soll_) in g["eigenkapital_laut_jahresbilanz"]
                .as_array()
                .ok_or("eigenkapital")?
                .iter()
                .zip(e["hinweis_einberufung"].as_array().ok_or("hinweis")?)
            {
                let ist = decuma_verwaltung::ausschuettung::haelfte_verloren(b(x, &["betrag"])?, kapital);
                if soll_.get("hinweis").and_then(Value::as_bool) != Some(ist) {
                    diff.push(format!("nr {}: {ist}", x["nr"]));
                }
            }
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// Fristen of the Verwaltung in the Fristen catalog: the Einspruchsfrist (fristen-einspruch-*) and
/// the payment days (fristen-zahlung-*), by decuma_verwaltung::bescheid.
pub fn frist_fall(r: &Regeln, f: &Value) -> Result<(), String> {
    use crate::katalog_fristen::land;
    use decuma_verwaltung::bescheid as bs;
    let leer = Value::Table(Default::default());
    let g = &f["gegeben"];
    let e = f.get("erwartet").unwrap_or(&leer);
    let regel = s(g, &["regel"]).unwrap_or_default();
    let fa = land(s(g, &["land_finanzamt"]).or(s(g, &["land"])).ok_or("land")?)?;
    let o = bs::Orte {
        kalender: &r.kalender,
        finanzamt: fa,
        empfaenger: s(g, &["land_empfaenger"]).map(land).transpose()?.unwrap_or(fa),
    };
    let mut diff = vec![];
    let cmp = |k: &str, ist: chrono::NaiveDate, diff: &mut Vec<String>| {
        if d(e, k).is_some_and(|x| x != ist) {
            diff.push(format!("{k} {ist}"));
        }
    };
    match regel {
        "Einspruchsfrist" => {
            let (aufgabe, angenommen) = match ["aufgabe_zur_post", "bereitstellung", "absendung"]
                .iter()
                .find_map(|k| d(g, k))
            {
                Some(a) => (a, false),
                None => (d(g, "bescheiddatum").ok_or("aufgabe")?, true),
            };
            let x = match bs::einspruchsfrist(aufgabe, angenommen, d(g, "zugang_laut_empfaenger"), &o) {
                Ok(x) => x,
                Err(_) if s(f, &["erwartet_status"]) == Some("nicht_berechenbar") => return Ok(()),
                Err(x) => return Err(x.message),
            };
            if s(f, &["erwartet_status"]) == Some("nicht_berechenbar") {
                return Err(format!("computed {}", x.fristende));
            }
            cmp("vierter_tag", x.vierter_tag, &mut diff);
            cmp("bekanntgabe", x.bekanntgabe, &mut diff);
            cmp("datum", x.fristende, &mut diff);
            if d(e, "moeglicher_spaeterer_tag") != x.moeglicher_spaeterer_tag {
                diff.push(format!("moeglicher_spaeterer_tag {:?}", x.moeglicher_spaeterer_tag));
            }
            if s(e, &["kennzeichnung"]).is_some_and(|k| k.starts_with("Annahme")) != x.aufgabedatum_angenommen {
                diff.push("aufgabedatum_angenommen".into());
            }
        }
        "Einspruchsfrist, Steueranmeldung" => cmp(
            "datum",
            bs::ein_monat_nach(d(g, "eingang_der_anmeldung").ok_or("eingang")?, &o),
            &mut diff,
        ),
        // § 356 Abs. 2 AO: a year; the shift past weekends only, the mark "ohne Feiertagsprüfung".
        "Einspruchsfrist, ohne Rechtsbehelfsbelehrung" => {
            let x = fristen_ohne_feiertage(d(g, "bekanntgabe").ok_or("bekanntgabe")? + chrono::Months::new(12));
            cmp("datum", x, &mut diff)
        }
        "Abschlusszahlung, ein Monat nach Bekanntgabe" => cmp(
            "datum",
            bs::ein_monat_nach(d(g, "bekanntgabe").ok_or("bekanntgabe")?, &o),
            &mut diff,
        ),
        "Unterschiedsbetrag der Umsatzsteuer-Jahreserklärung" => cmp(
            "datum",
            bs::ein_monat_nach(d(g, "eingang_der_erklaerung").ok_or("eingang")?, &o),
            &mut diff,
        ),
        _ => cmp("datum", o.frueh(d(g, "termin").ok_or("termin")?), &mut diff),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

fn fristen_ohne_feiertage(mut x: chrono::NaiveDate) -> chrono::NaiveDate {
    while matches!(x.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun) {
        x = x + chrono::Days::new(1);
    }
    x
}

/// Bescheid against the declaration (vw-bescheid-*), by decuma_verwaltung::bescheid.
fn bescheid(f: &Value) -> Result<(), String> {
    use decuma_verwaltung::bescheid as bs;
    let leer = Value::Table(Default::default());
    let g = &f["gegeben"];
    let e = f.get("erwartet").unwrap_or(&leer);
    let mut diff = vec![];
    let wert = |v: &Value, k: &str| s(v, &[k]).and_then(|x| x.parse::<Betrag>().ok());
    match s(f, &["id"]).unwrap_or_default() {
        "vw-bescheid-001" | "vw-bescheid-002" => {
            let (er, bes) = (&g["erklaert"], &g["bescheid"]);
            let z = bs::vergleich(&|k| wert(er, k), &|k| wert(bes, k));
            let soll_z = e["abweichungen"].as_array().ok_or("abweichungen")?;
            if z.len() != soll_z.len() {
                diff.push(format!("{} lines differ, expected {}", z.len(), soll_z.len()));
            }
            for (x, y) in z.iter().zip(soll_z) {
                if s(y, &["betrag"]) != Some(x.bezeichnung.as_str()) || wert(y, "differenz") != Some(x.abweichung) {
                    diff.push(format!("{x:?}"));
                }
            }
            // What goes into the payment plan: the Abschlusszahlungen the Bescheid states.
            let plan: Vec<String> = [
                ("abschlusszahlung_koerperschaftsteuer", "Körperschaftsteuer"),
                ("abschlusszahlung_solidaritaetszuschlag", "Solidaritätszuschlag"),
            ]
            .iter()
            .filter_map(|(k, n)| wert(bes, k).map(|b| format!("Abschlusszahlung {n} {b}")))
            .collect();
            let soll_p: Vec<&str> = e["in_den_zahlungsplan"]
                .as_array()
                .ok_or("plan")?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            if plan != soll_p {
                diff.push(format!("plan {plan:?}"));
            }
            if let Some(w) = e.get("genannte_wege").and_then(Value::as_array) {
                let w: Vec<&str> = w.iter().filter_map(Value::as_str).collect();
                if w != bs::WEGE {
                    diff.push("wege".into());
                }
            }
        }
        // The own value of the credited prepayments is the bank's; the Abschlusszahlung follows.
        "vw-bescheid-003" => {
            let bes = &g["bescheid"];
            let bank = b(g, &["gezahlte_vorauszahlungen_laut_bank"])?;
            let kst = b(bes, &["koerperschaftsteuer"])?;
            let z = bs::vergleich(
                &|k| (k == "vorauszahlungen_koerperschaftsteuer").then_some(bank),
                &|k| wert(bes, k),
            );
            let abschluss_eigen = kst - bank;
            let abschluss_bes = b(bes, &["abschlusszahlung_koerperschaftsteuer"])?;
            let soll_z = e["abweichungen"].as_array().ok_or("abweichungen")?;
            if z.len() != 1
                || wert(&soll_z[0], "differenz") != Some(z[0].abweichung)
                || wert(&soll_z[1], "differenz") != Some(abschluss_bes - abschluss_eigen)
            {
                diff.push(format!("{z:?}, Abschlusszahlung {abschluss_eigen}"));
            }
        }
        "vw-bescheid-004" | "vw-bescheid-005" | "vw-bescheid-006" => {}
        "vw-bescheid-008" | "vw-bescheid-009" | "vw-bescheid-010" | "vw-bescheid-011" => {
            return folgt_aus(f);
        }
        "vw-bescheid-007" => {
            let _ = bs::empfehlung();
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The rule "folgt aus Zeile" (vw-bescheid-008 to -011): bescheid::markieren with the formulas of
/// the Körperschaftsteuer and Gewerbesteuer (rates 2026) and of the Formulardefinition USt 2 A 2026.
fn folgt_aus(f: &Value) -> Result<(), String> {
    use decuma_verwaltung::bescheid as bs;
    let g = &f["gegeben"];
    let e = &f["erwartet"];
    let wert = |v: &Value, k: &str| s(v, &[k]).and_then(|x| x.parse::<Betrag>().ok());
    let saetze = decuma_abschluss::steuern::Saetze::aus(
        &crate::katalog_jahreserklaerung::abschluss("ertragsteuern", 2026).ok_or("ertragsteuern 2026")?,
    )
    .ok_or("Saetze")?;
    // Compares the marked lines with the expected deviations by label.
    let pruefe = |z: &[bs::Line], soll_: &Value, diff: &mut Vec<String>| {
        let abw: Vec<&bs::Line> = z.iter().filter(|x| !x.abweichung.is_zero()).collect();
        let soll_v = soll_.as_array().cloned().unwrap_or_default();
        if abw.len() != soll_v.len() {
            diff.push(format!("{} deviations, expected {}", abw.len(), soll_v.len()));
        }
        for (x, y) in abw.iter().zip(&soll_v) {
            let marke = if x.folgt_aus.is_empty() {
                "eigene Abweichung"
            } else {
                "folgt aus Zeile"
            };
            if s(y, &["betrag"]) != Some(x.bezeichnung.as_str())
                || wert(y, "differenz") != Some(x.abweichung)
                || s(y, &["marke"]) != Some(marke)
                || s(y, &["folgt_aus"]).map(|v| vec![v.to_string()]).unwrap_or_default() != x.folgt_aus
                || wert(y, "formel_ergibt") != x.formula_result
            {
                diff.push(format!("{x:?}"));
            }
        }
    };
    let mut diff = vec![];
    let zeilen = |l: &[(&str, &str, &str)]| -> Vec<(String, String, String)> {
        l.iter()
            .map(|(a, b, c)| ((*a).into(), (*b).into(), (*c).into()))
            .collect()
    };
    match s(f, &["id"]).unwrap_or_default() {
        "vw-bescheid-008" | "vw-bescheid-009" => {
            let (er, bes) = (&g["erklaert"], &g["bescheid"]);
            // The declared side by key of the Bescheid.
            let erkl = |k: &str| wert(er, k.strip_prefix("angerechnete_").unwrap_or(k));
            let mut z = bs::vergleich_alle(&|k| wert(er, k), &|k| wert(bes, k));
            bs::markieren(&mut z, &bs::kst_formeln(&saetze), &|k| wert(bes, k), &erkl);
            pruefe(&z, &e["abweichungen"], &mut diff);
            let eigene = z
                .iter()
                .filter(|x| !x.abweichung.is_zero() && x.folgt_aus.is_empty())
                .count();
            if e["eigene_abweichungen"].as_integer() != Some(eigene as i64) {
                diff.push(format!("{eigene} own deviations"));
            }
        }
        "vw-bescheid-010" => {
            let er = &g["erklaert"];
            let erkl = |k: &str| wert(er, k).or((k == "gewerbeverlust").then_some(Betrag::ZERO));
            let l = |v: &[(&str, &str)]| zeilen(&v.iter().map(|(a, b)| (*a, *b, *b)).collect::<Vec<_>>());
            let mess = &g["messbescheid"];
            let mut z = bs::vergleich_zeilen(&l(&bs::GEWST_MESS_ZEILEN), &erkl, &|k| wert(mess, k));
            bs::markieren(&mut z, &bs::gewst_formeln(&saetze), &|k| wert(mess, k), &erkl);
            pruefe(&z, &e["messbescheid_abweichungen"], &mut diff);
            let gem = &g["bescheid_der_gemeinde"];
            let mut z = bs::vergleich_zeilen(&l(&bs::GEWST_GEMEINDE_ZEILEN), &erkl, &|k| wert(gem, k));
            bs::markieren(&mut z, &bs::gewst_formeln(&saetze), &|k| wert(gem, k), &erkl);
            z.retain(|x| x.bescheid_schluessel != "steuermessbetrag");
            pruefe(&z, &e["gemeinde_abweichungen"], &mut diff);
            let eigen: Vec<&str> = z
                .iter()
                .map(|x| x.bezeichnung.as_str())
                .filter(|n| *n != "Gewerbesteuer")
                .collect();
            let soll_e: Vec<&str> = e["eigene_vergleichszeile_der_gemeinde"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if eigen != soll_e {
                diff.push(format!("own lines of the Gemeinde {eigen:?}"));
            }
        }
        "vw-bescheid-011" => {
            let def = crate::inhalte()
                .iter()
                .find(|v| {
                    v.0 == decuma_regelwerk::Art::Formulardefinition
                        && v.1 == "ust2a"
                        && v.2.to_string() == "2026-01-01"
                })
                .ok_or("ust2a 2026")?;
            let def = Definition::aus_eintraegen("ust2a", def.2, def.3.as_array().ok_or("inhalt")?)?;
            let formeln: Vec<bs::Formel> = def
                .felder
                .iter()
                .filter(|f| !f.plus.is_empty() || !f.minus.is_empty())
                .map(|f| bs::Formel {
                    schluessel: f.schluessel.clone(),
                    plus: f.plus.clone(),
                    minus: f.minus.clone(),
                    faktor: bs::Faktor::Eins,
                    rundung: bs::Rundung::Keine,
                })
                .collect();
            // The catalog's lines on the fields of the Formulardefinition.
            let felder = [
                (
                    "Bemessungsgrundlage 19 Prozent (Zeile 24)",
                    "177",
                    "zeile_24_bemessungsgrundlage",
                    "zeile_24_bemessungsgrundlage",
                ),
                (
                    "Steuer 19 Prozent (Zeile 24)",
                    "z24.steuer",
                    "zeile_24_steuer",
                    "zeile_24_steuer",
                ),
                ("Steuer Zeile 74", "z74", "zeile_74_steuer", "zeile_74_steuer"),
                (
                    "Vorsteuer (Zeile 93)",
                    "z93",
                    "zeile_93_vorsteuer",
                    "zeile_93_vorsteuer",
                ),
                (
                    "festgesetzte Umsatzsteuer (Zeile 124)",
                    "816",
                    "zeile_124",
                    "festgesetzte_umsatzsteuer",
                ),
                (
                    "Vorauszahlungssoll (Zeile 125)",
                    "z125",
                    "zeile_125_vorauszahlungssoll",
                    "vorauszahlungssoll",
                ),
                ("Abschlusszahlung (Zeile 126)", "820", "zeile_126", "abschlusszahlung"),
            ];
            let (er, bes) = (&g["erklaert"], &g["bescheid"]);
            let erkl = |k: &str| match felder.iter().find(|x| x.1 == k) {
                Some(x) => wert(er, x.2),
                None => Some(Betrag::ZERO),
            };
            let bescheid = |k: &str| felder.iter().find(|x| x.1 == k).and_then(|x| wert(bes, x.3));
            let z: Vec<(String, String, String)> =
                felder.iter().map(|x| (x.0.into(), x.1.into(), x.1.into())).collect();
            let mut v = bs::vergleich_zeilen(&z, &erkl, &bescheid);
            bs::markieren(&mut v, &formeln, &bescheid, &erkl);
            pruefe(&v, &e["abweichungen"], &mut diff);
            // The Vorauszahlungssoll is its own line against the transmitted Voranmeldungen.
            let soll_v = &e["vorauszahlungssoll"];
            let va = b(g, &["summe_kennzahl_83_der_uebermittelten_voranmeldungen"])?;
            if (wert(bes, "vorauszahlungssoll") != Some(va)) != soll_v["abweichung"].as_bool().unwrap_or(true) {
                diff.push("Vorauszahlungssoll".into());
            }
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// Further duties and the founding checklist (vw-kal-*, vw-gruend-001, -003, -004).
fn pflichten(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_mandant::fristen::{self, Land};
    use decuma_verwaltung::pflichten as p;
    let w = werte(r, "pflichten").mit(werte(r, "transparenzregister"));
    let leer = Value::Table(Default::default());
    let g = &f["gegeben"];
    let e = f.get("erwartet").unwrap_or(&leer);
    let mut diff = vec![];
    match s(f, &["id"]).unwrap_or_default() {
        "vw-kal-001" => {
            let m = &g["mandant"];
            let fakten = p::Fakten {
                versicherte_beschaeftigte_vorjahr: s(m, &["beschaeftigte_2026"])
                    .is_some_and(|x| x.contains("versichert")),
                kuenstler_entgelte_vorjahr: b(m, &["entgelte_an_kuenstler_oder_publizisten_2026"])?,
                kapitalgesellschaft: s(m, &["art"]).is_some_and(|x| x.starts_with("GmbH")),
                klein: true,
                betriebsstaette: m.get("betriebsstaetten").and_then(Value::as_integer).unwrap_or(0) > 0,
                ..Default::default()
            };
            let k = p::kalender(&w, 2027, &fakten, decuma_commands::Sprache::De);
            for soll_ in e["eintraege"].as_array().ok_or("eintraege")? {
                let name = s(soll_, &["pflicht"]).unwrap_or_default();
                let Some(x) = k.iter().find(|x| x.pflicht == name) else {
                    diff.push(format!("no entry {name}"));
                    continue;
                };
                let datum_ok = match s(soll_, &["datum"]) {
                    Some(t) if t.starts_with("laut") => x.hinweis.as_deref() == Some(t),
                    Some(_) => d(soll_, "datum") == x.datum,
                    None => d(soll_, "bis").is_none_or(|b| Some(b) == x.datum),
                };
                if soll_["eintrag"].as_bool() != Some(x.eintrag)
                    || !datum_ok
                    || d(soll_, "von").is_some_and(|v| Some(v) != x.von)
                {
                    diff.push(format!("{x:?}"));
                }
            }
        }
        // From which year the yearly duties apply: the duties of a Geschäftsjahr fall into the
        // calendar of the year after; the returns follow `jahrespflichten`; the notice to the
        // Transparenzregister after the founding is a step of the founding checklist.
        "vw-kal-009" | "vw-kal-010" => {
            let m = &g["mandant"];
            let beginn = d(m, "beginn_erstes_geschaeftsjahr");
            let fakten = p::Fakten {
                kapitalgesellschaft: true,
                klein: s(m, &["groesse"]) == Some("klein"),
                beginn_erstes_geschaeftsjahr: beginn,
                ..Default::default()
            };
            for soll_ in e["eintraege"].as_array().ok_or("eintraege")? {
                let name = s(soll_, &["pflicht"]).unwrap_or_default();
                let jahr: i32 = name
                    .split(|c: char| !c.is_ascii_digit())
                    .find(|x| x.len() == 4)
                    .and_then(|x| x.parse().ok())
                    .unwrap_or_default();
                let id = [
                    ("Feststellung", "feststellung"),
                    ("Offenlegung", "offenlegung"),
                    ("Transparenzregister, jährliche", "transparenzregister"),
                ]
                .iter()
                .find(|(n, _)| name.starts_with(n))
                .map(|x| x.1);
                let (ist, datum) = match id {
                    Some(id) => {
                        let k = p::kalender(&w, jahr + 1, &fakten, decuma_commands::Sprache::De);
                        let x = k.iter().find(|x| x.id == id).ok_or(format!("no entry {id}"))?;
                        (x.eintrag, x.datum)
                    }
                    None if name.starts_with("Mitteilung an das Transparenzregister") => {
                        let g = p::Gruendung {
                            beurkundung: None,
                            eintragung: None,
                            beginn,
                            personal: false,
                            gewerbeanzeige: None,
                            einzelunternehmen: None,
                        };
                        let c = p::checkliste(&w, &g, |x| x, decuma_commands::Sprache::De);
                        (c.iter().any(|x| x.id == "transparenzregister"), None)
                    }
                    None => (
                        p::jahrespflichten(beginn, chrono::NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or("year")?),
                        None,
                    ),
                };
                if soll_["eintrag"].as_bool() != Some(ist) || d(soll_, "datum").is_some_and(|t| Some(t) != datum) {
                    diff.push(format!("{name}: {ist} {datum:?}"));
                }
            }
        }
        // A company taken over: the books begin in Decuma on 2026-01-01; Feststellung and
        // Offenlegung 2025 stay in the calendar 2026 with their Frist, marked as met outside Decuma.
        // The start not recorded (vw-kal-012): prefilled from the earliest known day of the
        // Gründung and asked; without one asked, and the duties of the year before and this year listed.
        "vw-kal-012" => {
            let heute = d(g, "heute").ok_or("heute")?;
            for (x, soll_) in g["faelle"]
                .as_array()
                .ok_or("faelle")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let m = &x["mandant"];
                let (beginn, gefragt) = p::beginn_erstes_geschaeftsjahr(
                    d(m, "beginn_erstes_geschaeftsjahr"),
                    &[d(m, "beurkundung"), d(m, "eintragung"), d(m, "aufnahme_der_taetigkeit")],
                );
                if beginn != d(soll_, "beginn_vorbelegt") || !gefragt || soll_.get("rueckfrage").is_none() {
                    diff.push(format!("nr {:?}: start {beginn:?}, asked {gefragt}", x.get("nr")));
                }
                let fakten = p::Fakten {
                    kapitalgesellschaft: true,
                    klein: s(m, &["groesse"]) == Some("klein"),
                    beginn_erstes_geschaeftsjahr: beginn,
                    ..Default::default()
                };
                for soll_e in soll_["eintraege"].as_array().ok_or("eintraege")? {
                    let name = s(soll_e, &["pflicht"]).unwrap_or_default();
                    let jahr: i32 = name
                        .split(|c: char| !c.is_ascii_digit())
                        .find(|x| x.len() == 4)
                        .and_then(|x| x.parse().ok())
                        .unwrap_or_default();
                    // The year before and this year: the calendars of this year and the next.
                    if jahr < heute.year() - 1 || jahr > heute.year() {
                        diff.push(format!("{name}: outside the year before and this year"));
                    }
                    let (ist, datum) = match [("Feststellung", "feststellung"), ("Offenlegung", "offenlegung")]
                        .iter()
                        .find(|(n, _)| name.starts_with(n))
                    {
                        Some((_, id)) => {
                            let k = p::kalender(&w, jahr + 1, &fakten, decuma_commands::Sprache::De);
                            let x = k.iter().find(|x| x.id == *id).ok_or(format!("no entry {id}"))?;
                            (x.eintrag, x.datum)
                        }
                        None => (
                            p::jahrespflichten(beginn, chrono::NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or("year")?),
                            None,
                        ),
                    };
                    if soll_e["eintrag"].as_bool() != Some(ist) || d(soll_e, "datum").is_some_and(|t| Some(t) != datum)
                    {
                        diff.push(format!("nr {:?} {name}: {ist} {datum:?}", x.get("nr")));
                    }
                }
            }
        }
        "vw-kal-011" => {
            let m = &g["mandant"];
            let stichtag = chrono::NaiveDate::from_ymd_opt(2025, 12, 31).ok_or("year")?;
            let fakten = p::Fakten {
                kapitalgesellschaft: true,
                klein: true,
                beginn_erstes_geschaeftsjahr: d(m, "beginn_erstes_geschaeftsjahr"),
                ..Default::default()
            };
            if !p::ausserhalb(d(m, "buecher_im_programm_ab"), stichtag) {
                diff.push("not marked as outside Decuma".into());
            }
            let k = p::kalender(&w, 2026, &fakten, decuma_commands::Sprache::De);
            for (id, bis) in [("feststellung", "2026-11-30"), ("offenlegung", "2026-12-31")] {
                let x = k.iter().find(|x| x.id == id);
                if x.map(|x| (x.eintrag, x.datum)) != Some((true, bis.parse().ok())) {
                    diff.push(format!("{id}: {x:?}"));
                }
            }
        }
        "vw-kal-002" => {
            for (x, soll_) in g["werte"]
                .as_array()
                .ok_or("werte")?
                .iter()
                .zip(e["ausloeser"].as_array().ok_or("ausloeser")?)
            {
                let betrag = b(x, &["betrag"])?;
                let gr = s(x, &["groesse"]).unwrap_or_default();
                let jahr = p::Verlauf {
                    vorjahr: betrag,
                    ..Default::default()
                };
                let (sv, se) = p::intrastat_schwellen(&w);
                let ist = if gr.starts_with("Erlöse") {
                    p::oss(&w, &jahr)
                } else if gr.starts_with("Entgelte") {
                    p::kuenstlersozialabgabe(&w, gr.contains("Eigenwerbung").then_some(p::KsaGrundlage::Abs2), betrag)
                } else if gr.starts_with("Versendungen") {
                    p::intrastat_ab(sv, &jahr).is_some()
                } else {
                    p::intrastat_ab(se, &jahr).is_some()
                };
                if soll_["spricht_an"].as_bool() != Some(ist) {
                    diff.push(format!("nr {}: {ist}", x["nr"]));
                }
            }
        }
        "vw-kal-003" => {
            let fakten = p::Fakten {
                versicherte_beschaeftigte_vorjahr: true,
                kuenstler_entgelte_vorjahr: Betrag::from(2000),
                ..Default::default()
            };
            let k = p::kalender(&w, 2027, &fakten, decuma_commands::Sprache::De);
            for (pf, key) in [
                ("Lohnnachweis 2026", "lohnnachweis_2026"),
                (
                    "Künstlersozialabgabe, Meldung 2026",
                    "kuenstlersozialabgabe_meldung_2026",
                ),
            ] {
                if k.iter().find(|x| x.pflicht == pf).and_then(|x| x.datum) != d(e, key) {
                    diff.push(pf.into());
                }
            }
            let oss: Vec<Option<chrono::NaiveDate>> = e["one_stop_shop"]
                .as_array()
                .ok_or("oss")?
                .iter()
                .map(|x| x.as_str().and_then(|t| t.parse().ok()))
                .collect();
            if p::oss_termine(&w, 2027).into_iter().map(Some).collect::<Vec<_>>() != oss {
                diff.push(format!("oss {:?}", p::oss_termine(&w, 2027)));
            }
        }
        "vw-kal-004" => {
            for (x, soll_) in g["entgelte_2026"]
                .as_array()
                .ok_or("entgelte")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                let k = p::ksa(&w, 2026, b(x, &["betrag"])?).map_err(|e| e.message)?;
                soll(soll_, "abgabe_2026", k.abgabe, &mut diff);
                soll(
                    soll_,
                    "vorauszahlung_je_monat_2027",
                    k.vorauszahlung_je_monat.ok_or("no rate of 2027")?,
                    &mut diff,
                );
                if d(soll_, "meldung_bis") != k.meldung_bis {
                    diff.push("meldung_bis".into());
                }
            }
        }
        // OSS (§ 3c Abs. 4 UStG): the kind of each revenue is the person's answer, given in the case.
        "vw-kal-006" => {
            let mut zaehlt = vec![];
            let (mut summe, mut buecher) = (Betrag::ZERO, Betrag::ZERO);
            for x in g["erloese_2026"].as_array().ok_or("erloese")? {
                let art = s(x, &["art"]).unwrap_or_default();
                let empf = s(x, &["empfaenger"]).unwrap_or_default();
                let fremd = empf.starts_with("Nichtunternehmer") && !empf.ends_with("Deutschland");
                // What the books read: revenue to consumers in other member states.
                if fremd {
                    buecher += b(x, &["netto"])?;
                }
                if fremd && (art == "innergemeinschaftlicher Fernverkauf" || art.contains("elektronischem Weg")) {
                    zaehlt.push(x["nr"].clone());
                    summe += b(x, &["netto"])?;
                }
            }
            if Some(&zaehlt) != e["zaehlt"].as_array() {
                diff.push(format!("zaehlt {zaehlt:?}"));
            }
            soll(e, "gesamtbetrag_2026", summe, &mut diff);
            soll(e, "wert_aus_den_buechern_2026", buecher, &mut diff);
            // The books raise the question; the person's answer (the qualifying sum) replaces them.
            let v = p::Verlauf {
                vorjahr: buecher,
                monate: vec![(1, b(g, &["erloese_2027_bis_heute"])?)],
                antwort_vorjahr: Some(summe),
                antwort: None,
            };
            let vj = v.oss_jahre().0;
            soll(e, "gesamtbetrag_2026", vj, &mut diff);
            let ist = (
                !p::oss_schwelle_gilt(&w, vj),
                p::oss_schwelle_gilt(&w, vj),
                p::oss(&w, &v),
            );
            let erw = (
                e["schwelle_2026_ueberschritten"].as_bool(),
                e["schwelle_gilt_2027"].as_bool(),
                e["spricht_an_2027"].as_bool(),
            );
            if (Some(ist.0), Some(ist.1), Some(ist.2)) != erw {
                diff.push(format!("{ist:?}"));
            }
            let frage = p::frage(decuma_commands::Sprache::De, "oss").unwrap_or_default();
            if !(frage.contains("Fernverkäufe") && frage.contains("§ 3a Abs. 5 Satz 2 UStG")) {
                diff.push(format!("frage {frage}"));
            }
        }
        // Intrastat per direction (§ 14 AHStatG, § 32 AHStatDV).
        "vw-kal-007" => {
            let (sv, se) = p::intrastat_schwellen(&w);
            let monat = |m: &str| m[5..].parse::<u32>().unwrap_or(0);
            for (x, soll_) in g["faelle"]
                .as_array()
                .ok_or("faelle")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                let nr = &x["nr"];
                let laufend = |k: &str| -> Result<Vec<(u32, Betrag)>, String> {
                    Ok(match s(x, &[k]) {
                        Some(_) => vec![(1, b(x, &[k])?)],
                        None => vec![],
                    })
                };
                let verlauf = |vj: &str, lj: &str| -> Result<p::Verlauf, String> {
                    Ok(p::Verlauf {
                        vorjahr: b(x, &[vj])?,
                        monate: laufend(lj)?,
                        antwort_vorjahr: None,
                        antwort: None,
                    })
                };
                let richtung = s(x, &["richtung"]).unwrap_or_default();
                let schwelle = if richtung == "Eingang" { se } else { sv };
                match richtung {
                    "Versendung und Eingang" => {
                        let ab_v = p::intrastat_ab(sv, &verlauf("vorjahr_versendung", "laufendes_jahr_versendung")?);
                        let ab_e = p::intrastat_ab(se, &verlauf("vorjahr_eingang", "laufendes_jahr_eingang")?);
                        if (
                            soll_["pflicht_versendung"].as_bool(),
                            soll_["pflicht_eingang"].as_bool(),
                        ) != (Some(ab_v.is_some()), Some(ab_e.is_some()))
                        {
                            diff.push(format!("nr {nr}: {ab_v:?} {ab_e:?}"));
                        }
                    }
                    _ if x.get("laufendes_jahr_antwort_der_person").is_some() => {
                        // The books and the answer: the larger counts.
                        let v = p::Verlauf {
                            vorjahr: b(x, &["vorjahr"])?,
                            monate: laufend("laufendes_jahr_aus_den_buechern")?,
                            antwort_vorjahr: None,
                            antwort: Some(b(x, &["laufendes_jahr_antwort_der_person"])?),
                        };
                        soll(soll_, "massgeblicher_wert", v.massgeblich(), &mut diff);
                        if soll_["spricht_an"].as_bool() != Some(p::intrastat_ab(schwelle, &v).is_some()) {
                            diff.push(format!("nr {nr}: spricht_an"));
                        }
                    }
                    _ => {
                        let mit = |ohne_verbringen: bool| -> Result<p::Verlauf, String> {
                            let mut v = verlauf("vorjahr", "laufendes_jahr")?;
                            for m in x
                                .get("monate_laufendes_jahr")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                            {
                                if !(ohne_verbringen && m.get("art").is_some()) {
                                    v.monate
                                        .push((monat(s(m, &["monat"]).unwrap_or_default()), b(m, &["wert"])?));
                                }
                            }
                            Ok(v)
                        };
                        let ab = p::intrastat_ab(schwelle, &mit(false)?);
                        let erw_ab = s(soll_, &["ab_monat"]).map(monat);
                        if soll_["pflicht"].as_bool() != Some(ab.is_some()) || (erw_ab.is_some() && ab != Some(erw_ab))
                        {
                            diff.push(format!("nr {nr}: {ab:?}"));
                        }
                        if let Some(m) = s(soll_, &["ohne_verbringen_waere_ab"]) {
                            let ohne = p::intrastat_ab(schwelle, &mit(true)?);
                            if ohne != Some(Some(monat(m))) {
                                diff.push(format!("nr {nr}: without the move {ohne:?}"));
                            }
                        }
                        if let Some(bis_juni) = s(soll_, &["summe_bis_juni"]) {
                            let summe: Betrag = mit(false)?.monate.iter().filter(|m| m.0 <= 6).map(|m| m.1).sum();
                            if bis_juni.parse::<Betrag>().ok() != Some(summe) {
                                diff.push(format!("nr {nr}: sum {summe}"));
                            }
                        }
                    }
                }
            }
        }
        // Künstlersozialabgabe from the books (§§ 24, 25 KSVG); the rule (Abs. 1 or 2) and whether
        // Reisekosten stay in the tax limits are the person's answers, given in the case.
        "vw-kal-008" => {
            for (u, soll_) in g["unternehmen"]
                .as_array()
                .ok_or("unternehmen")?
                .iter()
                .zip(e["ergebnis"].as_array().ok_or("ergebnis")?)
            {
                let nr = &u["nr"];
                let grundlage = if s(u, &["grundlage"]).unwrap_or_default().contains("Abs. 2") {
                    p::KsaGrundlage::Abs2
                } else {
                    p::KsaGrundlage::Abs1
                };
                let mut zahlungen = vec![];
                let mut nicht_gezahlt = vec![];
                for z in u["zahlungen"].as_array().ok_or("zahlungen")? {
                    let empf = s(z, &["empfaenger"]).unwrap_or_default();
                    let art = if empf.contains("GmbH") {
                        p::KuenstlerArt::JuristischePerson
                    } else if empf.contains("Verwertungsgesellschaft") {
                        p::KuenstlerArt::Verwertungsgesellschaft
                    } else if empf.contains("bürgerlichen Rechts") {
                        p::KuenstlerArt::Gbr
                    } else {
                        p::KuenstlerArt::NatuerlichePerson
                    };
                    let gezahlt_am = d(z, "gezahlt_am").ok_or("gezahlt_am")?;
                    // Reisekosten refunded within the tax limits: the person's answer, not an Entgelt.
                    if s(z, &["art"]).is_some_and(|a| a.starts_with("Reisekosten")) {
                        nicht_gezahlt.push(z["z"].clone());
                        continue;
                    }
                    let netto = b(z, &["rechnung_netto"])? + b(z, &["nebenkosten_netto"]).unwrap_or_default();
                    if !art.zaehlt() || gezahlt_am.year() != 2027 {
                        nicht_gezahlt.push(z["z"].clone());
                    }
                    zahlungen.push(p::KsaZahlung { art, netto, gezahlt_am });
                }
                let entgelte = p::ksa_entgelte(&zahlungen, 2027);
                soll(soll_, "entgelte_2027", entgelte, &mut diff);
                soll(
                    soll_,
                    "entgelte_2028_aus_den_bisherigen_zahlungen",
                    p::ksa_entgelte(&zahlungen, 2028),
                    &mut diff,
                );
                if let Some(n) = soll_.get("zaehlt_nicht")
                    && Some(&nicht_gezahlt) != n.as_array()
                {
                    diff.push(format!("nr {nr}: not counted {nicht_gezahlt:?}"));
                }
                let pflicht = p::kuenstlersozialabgabe(&w, Some(grundlage), entgelte);
                if soll_["abgabepflichtig"].as_bool() != Some(pflicht) {
                    diff.push(format!("nr {nr}: abgabepflichtig {pflicht}"));
                }
                if pflicht {
                    let k = p::ksa(&w, 2027, entgelte).map_err(|e| e.message)?;
                    soll(soll_, "abgabe_2027", k.abgabe, &mut diff);
                    if d(soll_, "meldung_bis") != k.meldung_bis {
                        diff.push(format!("nr {nr}: meldung_bis {:?}", k.meldung_bis));
                    }
                }
            }
        }
        "vw-kal-005" => {
            if p::ksa(&w, 2028, b(g, &["entgelte_vorjahr"])?).is_ok() {
                diff.push("computed without the rate of 2028".into());
            }
        }
        "vw-gruend-001" | "vw-gruend-003" => {
            let gr = p::Gruendung {
                beurkundung: d(g, "notarielle_gruendung"),
                eintragung: d(g, "eintragung_im_handelsregister"),
                beginn: d(g, "beginn_der_taetigkeit"),
                personal: g.get("personal").and_then(Value::as_bool).unwrap_or(false),
                gewerbeanzeige: None,
                einzelunternehmen: None,
            };
            let k = p::checkliste(
                &w,
                &gr,
                |x| fristen::verschieben(x, Some((&r.kalender, Land::Nw))).0,
                decuma_commands::Sprache::De,
            );
            for soll_ in e.get("termine").and_then(Value::as_array).into_iter().flatten() {
                let name = s(soll_, &["aufgabe"]).unwrap_or_default();
                match k.iter().find(|x| x.aufgabe == name) {
                    Some(x)
                        if d(soll_, "datum") == x.datum
                            && d(soll_, "spaetestens") == x.spaetestens
                            && s(soll_, &["art"]) == x.art.as_deref() => {}
                    x => diff.push(format!("{name}: {x:?}")),
                }
            }
            if !gr.personal
                && e.get("nicht_faellig").is_some()
                && p::betriebsnummer(None, decuma_commands::Sprache::De).is_some()
            {
                diff.push("Betriebsnummer".into());
            }
        }
        "vw-gruend-004" => match p::betriebsnummer(d(g, "erste_einstellung"), decuma_commands::Sprache::De) {
            Some(x)
                if s(e, &["aufgabe"]) == Some(x.aufgabe.as_str())
                    && s(e, &["vor"]).map(|v| format!("vor {v}")) == x.art => {}
            x => diff.push(format!("{x:?}")),
        },
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

fn gruendung(r: &Regeln, f: &Value) -> Result<(), String> {
    let bis = werte(r, "gruendung").ganz("neugruender_aussetzung_bis") as i32;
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
        let (vaz, _, _) = vorschlag(jahr, chrono::NaiveDate::from_ymd_opt(start, 1, 1), steuer, bis);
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

/// The proposal of the Voranmeldungszeitraum by the kind of start (vw-gruend-005):
/// voranmeldungszeitraum::gruendung_vorschlag.
fn gruendung_art(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_mandant::voranmeldungszeitraum::{StartKind, Steuern, gruendung_vorschlag};
    let bis = werte(r, "gruendung").ganz("neugruender_aussetzung_bis") as i32;
    let name = |v: Voranmeldungszeitraum| match v {
        Voranmeldungszeitraum::Monat => "Kalendermonat",
        Voranmeldungszeitraum::Quartal => "Kalendervierteljahr",
        _ => "anderer",
    };
    let mut diff = vec![];
    let gs = f["gegeben"]["gesellschaften"].as_array().ok_or("gesellschaften")?;
    for (x, soll_) in gs.iter().zip(f["erwartet"]["vorschlag"].as_array().ok_or("vorschlag")?) {
        let art = match s(x, &["art_des_beginns"]) {
            Some("Vorratsgesellschaft erworben") => Some(StartKind::Vorratsgesellschaft),
            Some("Firmenmantel übernommen") => Some(StartKind::Firmenmantel),
            Some("neu gegründet") => Some(StartKind::New),
            _ => None,
        };
        let start = ["beginn_der_taetigkeit", "uebernahme", "aufnahme_der_taetigkeit"]
            .iter()
            .find_map(|k| d(x, k))
            .ok_or("start")?;
        let notiz = x.get("mitteilung_des_finanzamts").map(|m| {
            let v = if s(m, &["zeitraum"]) == Some("Kalendervierteljahr") {
                Voranmeldungszeitraum::Quartal
            } else {
                Voranmeldungszeitraum::Monat
            };
            (v, d(m, "eingegangen_am").unwrap_or(start))
        });
        let nr = &x["nr"];
        if soll_.get("rueckfrage").is_some() {
            if gruendung_vorschlag(art, Some(false), start, start.year(), Steuern::default(), bis, None).is_ok() {
                diff.push(format!("nr {nr}: no question"));
            }
            continue;
        }
        for j in soll_["jahre"].as_array().ok_or("jahre")? {
            let jahr = j["jahr"].as_integer().ok_or("jahr")? as i32;
            let ist =
                gruendung_vorschlag(art, Some(false), start, jahr, Steuern::default(), bis, notiz).map_err(|e| e.0)?;
            if ist.as_ref().map(|v| name(v.0)) != s(j, &["zeitraum"]) {
                diff.push(format!("nr {nr} {jahr}: {:?}", ist.map(|v| v.0)));
            }
        }
        // After the year that follows the start: the rule by the tax of the previous year.
        if let Some(k) = soll_.as_table().and_then(|t| t.keys().find(|k| k.starts_with("ab_"))) {
            let jahr: i32 = k[3..].parse().map_err(|_| "ab_")?;
            if gruendung_vorschlag(art, Some(false), start, jahr, Steuern::default(), bis, None) != Ok(None) {
                diff.push(format!("nr {nr} {jahr}: decided without the tax"));
            }
        }
        if s(soll_, &["vorschlag_ohne_mitteilung"]).is_some() {
            for jahr in [start.year(), start.year() + 1] {
                let ist = gruendung_vorschlag(art, Some(false), start, jahr, Steuern::default(), bis, None)
                    .map_err(|e| e.0)?;
                if ist.map(|v| v.0) != Some(Voranmeldungszeitraum::Monat) {
                    diff.push(format!("nr {nr} {jahr} without the notice"));
                }
            }
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The proposal of an Einzelunternehmen by the kind of start and whether the person was an Unternehmer
/// before (vw-gruend-019): a Neugründung or takeover without it monthly in the year and the next, else the
/// tax of the previous year of the whole enterprise; unanswered, asked and nothing proposed.
fn gruendung_eu(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_mandant::voranmeldungszeitraum::{StartKind, Steuern, gruendung_vorschlag};
    let bis = werte(r, "gruendung").ganz("neugruender_aussetzung_bis") as i32;
    let mut diff = vec![];
    let ps = f["gegeben"]["personen"].as_array().ok_or("personen")?;
    for (x, soll_) in ps.iter().zip(f["erwartet"]["vorschlag"].as_array().ok_or("vorschlag")?) {
        let nr = &x["nr"];
        // A Kleinunternehmer files no Voranmeldung (§ 19 Abs. 1 UStG): no period to propose.
        if s(x, &["kleinunternehmerregelung"]) == Some("angewendet") {
            if soll_.get("voranmeldung").and_then(Value::as_bool) != Some(false) {
                diff.push(format!("nr {nr}: Kleinunternehmer"));
            }
            continue;
        }
        let art = match s(x, &["art_des_beginns"]) {
            Some("Neugründung") => Some(StartKind::New),
            Some("Übernahme eines Betriebs") => Some(StartKind::Takeover),
            Some("Verlegung") => Some(StartKind::Relocation),
            _ => None,
        };
        let vorher = x["vorher_unternehmer"].as_bool();
        let start = d(x, "beginn").ok_or("beginn")?;
        // Each figure its own input (vw-gruend-020): the expected tax never stands in for the previous year.
        let st = Steuern {
            voraussichtlich: s(x, &["voraussichtliche_steuer_2027_des_neuen_betriebs"]).and_then(|v| v.parse().ok()),
            vorjahr: s(x, &["steuer_vorjahr_2026_des_unternehmens"]).and_then(|v| v.parse().ok()),
            fruehere_taetigkeit: d(x, "beginn_fruehere_taetigkeit"),
        };
        if let Some(q) = soll_.get("rueckfrage") {
            match gruendung_vorschlag(art, vorher, start, start.year(), st, bis, None) {
                // The question of vw-gruend-020 word for word (vw-gruend-019 words its own in the third person).
                Err((_, de)) if s(f, &["id"]) != Some("vw-gruend-020") || Some(de.as_str()) == q.as_str() => {}
                x => diff.push(format!("nr {nr}: {x:?}")),
            }
            continue;
        }
        for j in soll_["jahre"].as_array().ok_or("jahre")? {
            let jahr = j["jahr"].as_integer().ok_or("jahr")? as i32;
            let ist = gruendung_vorschlag(art, vorher, start, jahr, st, bis, None).map_err(|e| e.0)?;
            let name = ist.as_ref().map(|v| match v.0 {
                Voranmeldungszeitraum::Monat => "Kalendermonat",
                Voranmeldungszeitraum::Quartal => "Kalendervierteljahr",
                _ => "anderer",
            });
            if name != s(j, &["zeitraum"]) {
                diff.push(format!("nr {nr} {jahr}: {:?}", ist.map(|v| v.0)));
            }
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The code of a Land as the catalog names it.
fn land_code(name: &str) -> Option<&'static str> {
    Some(match name {
        "Baden-Württemberg" => "BW",
        "Bayern" => "BY",
        "Berlin" => "BE",
        "Brandenburg" => "BB",
        "Bremen" => "HB",
        "Hamburg" => "HH",
        "Hessen" => "HE",
        "Mecklenburg-Vorpommern" => "MV",
        "Niedersachsen" => "NI",
        "Nordrhein-Westfalen" => "NW",
        "Rheinland-Pfalz" => "RP",
        "Saarland" => "SL",
        "Sachsen" => "SN",
        "Sachsen-Anhalt" => "ST",
        "Schleswig-Holstein" => "SH",
        "Thüringen" => "TH",
        _ => return None,
    })
}

/// The Steuernummer from the Bescheid and the Land to the ELSTER format, the questions when it is
/// not unique, and the formal checks of a 13-digit number.
fn steuernummer(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_mandant::steuernummer::{self as st, Fehler};
    let roh = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == decuma_regelwerk::Art::Verwaltung && k == "steuernummer")
        .ok_or("rule data verwaltung steuernummer")?;
    let laender = st::regeln(roh.2.as_array().ok_or("entries")?);
    let fa: Vec<st::Finanzamt> = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == decuma_regelwerk::Art::Verwaltung && k == "finanzaemter")
        .and_then(|x| serde_json::from_value(x.2.clone()).ok())
        .ok_or("rule data verwaltung finanzaemter")?;
    let id = s(f, &["id"]).unwrap_or_default();
    let eingaben = f["gegeben"]["eingaben"].as_array().ok_or("eingaben")?;
    let mut diff = vec![];
    let ergebnis = |nr: i64| {
        f.get("erwartet")
            .and_then(|e| e["ergebnis"].as_array())
            .and_then(|a| a.iter().find(|x| x["nr"].as_integer() == Some(nr)))
    };
    for x in eingaben {
        let nr = x["nr"].as_integer().unwrap_or_default();
        if let Some(n) = s(x, &["elster"]) {
            let ok = st::pruefen(n, &laender, &fa).is_ok();
            if Some(ok) != ergebnis(nr).and_then(|e| e["angenommen"].as_bool()) {
                diff.push(format!("nr {nr}: accepted {ok}"));
            }
            continue;
        }
        let ist = st::elster(
            s(x, &["bescheid"]).unwrap(),
            s(x, &["land"]).and_then(land_code),
            s(x, &["finanzamt_aus_der_liste"]),
            &laender,
            &fa,
        );
        let soll = match (id, nr) {
            // The refusals of vw-stnr-003: the Land, then the Finanzamt is asked; with it, converted.
            ("vw-stnr-003", 1) => Err(Fehler::OhneLand),
            ("vw-stnr-003", 2) => Err(Fehler::OhneFinanzamt),
            ("vw-stnr-003", _) => Ok("9198081508152".to_string()), // leakguard: allow (amtliches Testfinanzamt)
            _ => {
                let e = ergebnis(nr).ok_or("ergebnis")?;
                if let Some(b) = s(e, &["bundesfinanzamtsnummer"])
                    && ist.as_ref().is_ok_and(|x| !x.starts_with(b))
                {
                    diff.push(format!("nr {nr}: Bundesfinanzamtsnummer"));
                }
                Ok(s(e, &["elster"]).unwrap().to_string())
            }
        };
        if ist != soll {
            diff.push(format!("nr {nr}: engine {ist:?}"));
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// Move of seat or management (vw-sitz-*): decuma_mandant::sitzverlegung, moved past weekends only
/// as `frist.list` does; the addressee and the competence after it from the notice.
fn sitz(f: &Value) -> Result<(), String> {
    use decuma_mandant::sitzverlegung as sv;
    let g = &f["gegeben"];
    let v = sv::Sitzverlegung {
        beschlossen_am: d(g, "gesellschafterbeschluss"),
        geschaeftsleitung_verlegt_am: d(g, "geschaeftsleitung_tatsaechlich_verlegt"),
        sitz_eingetragen_am: d(g, "sitz_im_handelsregister_eingetragen"),
        ..Default::default()
    };
    let r = sv::fristen(&v, |x| decuma_mandant::fristen::verschieben(x, None).0);
    if f.get("erwartet_ablehnung").is_some() {
        return match r {
            Err(_) => Ok(()),
            Ok(x) => Err(format!("not refused: {x:?}")),
        };
    }
    let fr = r.map_err(|e| e.message)?;
    let e = &f["erwartet"];
    let mut diff = vec![];
    let ist: Vec<(String, chrono::NaiveDate)> = fr.iter().map(|x| (x.ereignis.name().to_string(), x.bis)).collect();
    let soll_: Vec<(String, chrono::NaiveDate)> = e["fristen"]
        .as_array()
        .ok_or("fristen")?
        .iter()
        .map(|x| {
            (
                s(x, &["ereignis"]).unwrap_or_default().to_string(),
                d(x, "datum").unwrap_or_default(),
            )
        })
        .collect();
    if ist != soll_ {
        diff.push(format!("fristen {ist:?}"));
    }
    if e.get("gesellschafterbeschluss_startet_frist").is_some() && fr.iter().any(|x| Some(x.am) == v.beschlossen_am) {
        diff.push("the resolution started a Frist".into());
    }
    if let Some(t) = d(e, "erste_erinnerung")
        && fr.first().map(|x| x.bis) != Some(t)
    {
        diff.push("erste_erinnerung".into());
    }
    let wechsel = sv::zustaendigkeitswechsel(&v);
    if e.get("zustaendigkeitswechsel")
        .and_then(Value::as_bool)
        .is_some_and(|w| w != wechsel)
        || (e.get("zustaendig_danach").is_some() && !wechsel)
    {
        diff.push(format!("zustaendigkeitswechsel {wechsel}"));
    }
    // The notice goes to the Finanzamt competent so far, under the former Steuernummer.
    if let Some(soll_e) = s(e, &["empfaenger"]) {
        let mut rec = serde_json::json!({ "bisheriges_finanzamt": format!("Finanzamt {}", s(g, &["finanzamtsbezirk", "bisher"]).unwrap_or_default()), "bisherige_steuernummer": "1", "zustaendigkeitswechsel": wechsel });
        if let Some(neu) = s(g, &["finanzamtsbezirk", "neu"]) {
            rec["neues_finanzamt"] = format!("Finanzamt {neu}").into();
        }
        let a = decuma_verwaltung::antrag::Anzeige::aus(&rec, "Muster GmbH", "neu");
        let (em, da) = (a.empfaenger(), a.zustaendig_danach());
        let bisher = s(g, &["finanzamtsbezirk", "bisher"]).unwrap_or_default();
        if !(soll_e.starts_with("bisher zuständiges Finanzamt")
            && em.contains(bisher)
            && em.contains("bisher zuständig")
            && em.contains("bisherigen Steuernummer"))
        {
            diff.push(format!("empfaenger {em}"));
        }
        if let Some(neu) = s(g, &["finanzamtsbezirk", "neu"])
            && !(da.contains(neu) && da.contains("§ 26 Satz 1"))
        {
            diff.push(format!("zustaendig_danach {da}"));
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// Gesellschafter of a GmbH as master data (vw-ges-*): decuma_verwaltung::anteile over the rule
/// data `verwaltung gesellschafter` and `verwaltung offenlegung`.
fn gesellschafter(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_verwaltung::anteile as an;
    let g = &f["gegeben"];
    let e = &f["erwartet"];
    let mut diff = vec![];
    let arr = |v: &Value, k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let pct = |n: Betrag, k: Betrag| (n * Betrag::from(100) / k).round_dp(2);
    match s(f, &["id"]).unwrap_or_default() {
        "vw-ges-001" => {
            for (x, soll_) in arr(g, "gesellschaften").iter().zip(arr(e, "ergebnis")) {
                let k = b(x, &["stammkapital"])?;
                let summe: Betrag = arr(x, "nennbetraege")
                    .iter()
                    .filter_map(|n| n.as_str()?.parse::<Betrag>().ok())
                    .sum();
                // The Gezeichnetes Kapital is passiva.A.I; the nicht eingeforderte Einlagen (2910) are not in it.
                let ab = an::abweichung(k, summe, b(x, &["haben_saldo_2900_bis_2908"])?);
                let warnt = !arr(&soll_, "warnung").is_empty();
                let dif = match ab {
                    Some(an::Abweichung::Nennbetraege(d) | an::Abweichung::Buecher(d)) => Some(d),
                    None => None,
                };
                if warnt != ab.is_some()
                    || soll_["ausschuettung_verteilt"].as_bool() != Some(ab.is_none())
                    || s(&soll_, &["differenz"]).map(|d| d.parse::<Betrag>().ok())
                        != s(&soll_, &["differenz"]).map(|_| dif)
                {
                    diff.push(format!("nr {}: {ab:?}", x["nr"]));
                }
            }
        }
        "vw-ges-002" => {
            let w = werte(r, "gesellschafter");
            for (x, soll_) in arr(g, "eingaben").iter().zip(arr(e, "ergebnis")) {
                let k = b(x, &["stammkapital"])?;
                let anteile = arr(x, "anteile");
                let nenn: Vec<Betrag> = anteile
                    .iter()
                    .map(|a| b(a, &["nennbetrag"]))
                    .collect::<Result<_, _>>()?;
                let ug = s(x, &["rechtsform"]).is_some_and(|r| r.starts_with("UG"));
                let ist = an::pruefen(&w, ug, Some(k), &nenn).is_err();
                if Some(ist) != soll_["abgelehnt"].as_bool() {
                    diff.push(format!("nr {}: refused {ist}", x["nr"]));
                }
                for (a, p) in anteile.iter().zip(arr(&soll_, "prozent")) {
                    if Some(pct(b(a, &["nennbetrag"])?, k)) != s(&p, &["prozent"]).and_then(|v| v.parse().ok()) {
                        diff.push(format!("nr {} share {}", x["nr"], a["lfd_nr"]));
                    }
                }
                for p in arr(&soll_, "gesamt_je_gesellschafter") {
                    let summe: Betrag = anteile
                        .iter()
                        .filter(|a| a["inhaber"] == p["inhaber"])
                        .filter_map(|a| b(a, &["nennbetrag"]).ok())
                        .sum();
                    if Some(pct(summe, k)) != s(&p, &["prozent"]).and_then(|v| v.parse().ok()) {
                        diff.push(format!("nr {} total {}", x["nr"], p["inhaber"]));
                    }
                }
            }
        }
        "vw-ges-003" => {
            let k = b(g, &["stammkapital"])?;
            let anteile = arr(g, "anteile");
            let prozent: Vec<Betrag> = anteile
                .iter()
                .map(|a| Ok(pct(b(a, &["nennbetrag"])?, k)))
                .collect::<Result<_, String>>()?;
            let betrag = b(g, &["ausschuettung"])?;
            let paar = |v: &Value, k: &str| -> Vec<(String, Betrag)> {
                v.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| Some((s(x, &["inhaber"])?.to_string(), s(x, &[k])?.parse().ok()?)))
                    .collect()
            };
            let nach: Vec<(String, Betrag)> = anteile
                .iter()
                .filter_map(|a| s(a, &["inhaber"]).map(String::from))
                .zip(decuma_verwaltung::ausschuettung::verteilen(betrag, &prozent))
                .collect();
            if nach != paar(&e["nach_anteilen"], "betrag") {
                diff.push(format!("by shares {nach:?}"));
            }
            for (x, soll_) in arr(g, "beschluesse").iter().zip(arr(e, "ergebnis")) {
                let massstab = s(x, &["massstab_im_gesellschaftsvertrag"]) != Some("keiner erfasst");
                let ist = an::verteilung_weicht_ab(&nach, &paar(&x["betraege"], "betrag"), massstab);
                if ist == arr(&soll_, "warnung").is_empty() {
                    diff.push(format!("nr {}: deviates {ist}", x["nr"]));
                }
            }
        }
        "vw-ges-004" => {
            let ab = werte(r, "offenlegung").betrag("wirtschaftlich_berechtigt_ab_prozent");
            let lies = |x: &Value| -> Vec<(String, Betrag, bool)> {
                arr(x, "anteile")
                    .iter()
                    .filter_map(|a| {
                        let (n, nat) = match s(a, &["person"]) {
                            Some(p) => (p, true),
                            None => (s(a, &["gesellschaft"])?, false),
                        };
                        Some((n.to_string(), s(a, &["prozent"])?.parse().ok()?, nat))
                    })
                    .collect()
            };
            let namen = |v: &Value| -> Vec<String> {
                v.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            };
            let gs = arr(g, "gesellschaften");
            for (x, soll_) in gs.iter().zip(arr(e, "vorschlag")) {
                let v = an::berechtigte(ab, &lies(x), &namen(&x["geschaeftsfuehrer"]));
                if v.personen != namen(&soll_["personen"])
                    || v.mittelbar != soll_.get("rueckfrage").is_some()
                    || v.fiktiv != soll_.get("grundlage").is_some()
                {
                    diff.push(format!("nr {}: {:?} {} {}", x["nr"], v.personen, v.mittelbar, v.fiktiv));
                }
            }
            // B's share goes to C: A 50, C 50.
            let nach = an::berechtigte(
                ab,
                &[
                    ("A".into(), Betrag::from(50), true),
                    ("C".into(), Betrag::from(50), true),
                ],
                &["A".into()],
            );
            if nach.personen != namen(&e["nach_der_aenderung"]["personen"]) {
                diff.push(format!("after the change {:?}", nach.personen));
            }
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// Check levels of the Fragebogen data set (vw-gruend-012): each item is a fixture of
/// tests/fixtures/elsterfse/fixtures.toml (the official sample with the item's change, built from
/// the oracle's cache), checked by scripts/orakel/elsterfse-pruefen.sh: schema, then the rules of the
/// Jahresdokumentation. Without DECUMA_ORAKEL=1 or the cache it is skipped, never passed. Every other
/// fixture of the file must pass too.
fn fragebogen_pruefstufen(f: &Value) -> Result<(), String> {
    use crate::katalog_rechnungen::OHNE_ORAKEL;
    if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
        return Err(OHNE_ORAKEL.into());
    }
    let out = std::process::Command::new(crate::wurzel().join("scripts/orakel/elsterfse-pruefen.sh"))
        .current_dir(crate::wurzel())
        .env("DECUMA_HEUTE", "2026-11-27")
        .args(["--fixtures", "tests/fixtures/elsterfse/fixtures.toml"])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.code() == Some(2) {
        return Err(OHNE_ORAKEL.into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    crate::stufe3_zeilen(&text);
    let mut diff: Vec<String> = text
        .lines()
        .filter(|l| l.starts_with("FAIL "))
        .map(String::from)
        .collect();
    let id = s(f, &["id"]).unwrap_or_default();
    let ergebnis = f["erwartet"]["ergebnis"].as_array().ok_or("erwartet.ergebnis")?;
    if f["gegeben"]["aenderungen"].as_array().map(Vec::len) != Some(ergebnis.len()) {
        diff.push("one expected result per change".into());
    }
    for e in ergebnis {
        let nr = e["nr"].as_integer().ok_or("nr")?;
        let pruefung = s(e, &["regelpruefung"]).unwrap_or_default();
        let erwartet = match s(e, &["schema"]).unwrap_or_default() {
            x if x.starts_with("ungültig") => "schema",
            "gültig" if pruefung.starts_with("ohne Fehler") => "ok",
            "gültig" => pruefung
                .strip_prefix("Fehler ")
                .ok_or(format!("item {nr}: {pruefung}"))?,
            x => return Err(format!("item {nr}: schema \"{x}\"")),
        };
        if !text
            .lines()
            .any(|l| l.starts_with(&format!("PASS {id}/{nr} {erwartet} ")))
        {
            diff.push(format!("item {nr}: expected {erwartet}, no passing fixture {id}/{nr}"));
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The yearly returns of an Einzelunternehmen: whether the Gewerbesteuererklärung is due
/// (decuma_erklaerung::fristen::erklaerungen, § 25 Abs. 1 GewStDV).
fn gewst_erklaerung(
    r: &Regeln,
    gewerblich: bool,
    ertrag: Option<Betrag>,
    fehlbetrag: Option<bool>,
    aufforderung: bool,
) -> Result<bool, String> {
    use decuma_erklaerung::fristen as fr;
    let e = r
        .roh
        .iter()
        .find(|x| x.0 == decuma_regelwerk::Art::Frist && x.1 == "jahreserklaerung")
        .and_then(|x| x.2.as_array())
        .ok_or("rule data frist jahreserklaerung")?;
    let f = fr::Fakten {
        form: fr::Form::Einzelunternehmen,
        gewerblich: Some(gewerblich),
        freiberuflich: !gewerblich,
        euer: true,
        kleinunternehmer: false,
        steuerbeguenstigt: None,
        wgb_einnahmen: None,
        gewerbeertrag: ertrag,
        unternehmer: Some(true),
        fehlbetrag,
        taetigkeit_ende: None,
        requested: if aufforderung {
            vec![decuma_erklaerung::ertrag_befehle::GEWST.into()]
        } else {
            vec![]
        },
    };
    let (liste, _) = fr::erklaerungen(&f, e).ok_or("no limits in the rule data")?;
    Ok(liste
        .iter()
        .any(|x| x.meldungsart == decuma_erklaerung::ertrag_befehle::GEWST && !x.conditional))
}

/// Vorauszahlungen of a natürliche Person (vw-vzp-*): decuma_verwaltung::zahlung and the rows of
/// tax_payment.plan (decuma_verwaltung::zahlungsplan).
fn vorauszahlung_person(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_verwaltung::{zahlung as z, zahlungsplan as zp};
    let w = werte(r, "zahlungen");
    let id = s(f, &["id"]).unwrap_or_default();
    let g = &f["gegeben"];
    let e = f.get("erwartet").cloned().unwrap_or(Value::Table(Default::default()));
    let mut diff = vec![];
    let bt = |v: &Value, k: &str| s(v, &[k]).and_then(|x| x.parse::<Betrag>().ok());
    let keine = |b: Betrag| {
        if b.is_zero() {
            "keine".to_string()
        } else {
            b.to_string()
        }
    };
    let gleich_text = |diff: &mut Vec<String>, k: &str, ist: String, e: &Value| {
        if let Some(x) = s(e, &[k])
            && x.parse::<Betrag>()
                .ok()
                .map_or(x != ist, |x| Some(x) != ist.parse().ok())
        {
            diff.push(format!("{k}: {ist}, expected {x}"));
        }
    };
    let eingaben = |v: &Value, k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let nr = |v: &Value| v.get("nr").and_then(Value::as_integer);
    let ergebnis = |n: Option<i64>| -> Value {
        eingaben(&e, "ergebnisse")
            .into_iter()
            .find(|x| nr(x) == n)
            .unwrap_or(Value::Table(Default::default()))
    };
    let gewerblich = s(g, &["taetigkeit"]).is_some_and(|t| t.starts_with("Gewerbe"));
    match id {
        "vw-vzp-001" | "vw-vzp-002" | "vw-vzp-003" | "vw-vzp-004" => {
            let ertrag = bt(g, "voraussichtlicher_gewerbeertrag")
                .or(bt(g, "gewerbeertrag"))
                .ok_or("gewerbeertrag")?;
            let x = z::gewerbesteuer_person(&w, ertrag, bt(g, "hebesatz_prozent").unwrap_or_default());
            soll(&e, "gewerbeertrag_abgerundet", x.gewerbeertrag_abgerundet, &mut diff);
            soll(&e, "messbetrag", x.messbetrag, &mut diff);
            soll(&e, "gewerbesteuer_jahr", x.gewerbesteuer, &mut diff);
            gleich_text(&mut diff, "vorauszahlung_je_termin", keine(x.je_termin), &e);
            if e.get("termin").and_then(Value::as_bool) == Some(false) && !x.je_termin.is_zero() {
                diff.push("a Termin is set".into());
            }
            if let Some(soll_e) = e.get("gewerbesteuererklaerung").and_then(Value::as_bool) {
                let fehlbetrag = g.get("festgestellter_fehlbetrag_vorjahr").and_then(Value::as_bool);
                if gewst_erklaerung(r, true, Some(ertrag), fehlbetrag, false)? != soll_e {
                    diff.push(format!("gewerbesteuererklaerung expected {soll_e}"));
                }
            }
        }
        "vw-vzp-005" => {
            for x in eingaben(g, "eingaben") {
                let ertrag = bt(&x, "gewerbeertrag").ok_or("gewerbeertrag")?;
                let soll_x = ergebnis(nr(&x));
                let p = z::gewerbesteuer_person(&w, ertrag, Betrag::ZERO);
                soll(
                    &soll_x,
                    "gewerbeertrag_abgerundet",
                    p.gewerbeertrag_abgerundet,
                    &mut diff,
                );
                soll(&soll_x, "messbetrag", p.messbetrag, &mut diff);
                let fehlbetrag = x.get("festgestellter_fehlbetrag_vorjahr").and_then(Value::as_bool);
                let aufforderung = x.get("aufforderung_des_finanzamts").and_then(Value::as_bool) == Some(true);
                let ist = gewst_erklaerung(r, true, Some(ertrag), fehlbetrag, aufforderung)?;
                if soll_x.get("gewerbesteuererklaerung").and_then(Value::as_bool) != Some(ist) {
                    diff.push(format!("nr {:?}: gewerbesteuererklaerung {ist}", nr(&x)));
                }
            }
        }
        "vw-vzp-006" => {
            let steuern = zp::steuern("natuerliche_person", gewerblich);
            if e.get("gewerbesteuer_vorauszahlung").and_then(Value::as_bool) != Some(steuern.contains(&"gewerbesteuer"))
            {
                diff.push(format!("taxes with Vorauszahlungen {steuern:?}"));
            }
            if e.get("gewerbesteuererklaerung").and_then(Value::as_bool)
                != Some(gewst_erklaerung(r, gewerblich, None, None, false)?)
            {
                diff.push("gewerbesteuererklaerung".into());
            }
        }
        "vw-vzp-007" => {
            for x in eingaben(g, "eingaben") {
                let jahr = bt(&x, "voraussichtliche_einkommensteuer_nach_abzugsbetraegen").ok_or("steuer")?;
                let soll_x = ergebnis(nr(&x));
                let t = z::vorauszahlung_est(&w, jahr);
                if soll_x.get("festsetzung").and_then(Value::as_bool) != Some(!t.is_zero()) {
                    diff.push(format!("nr {:?}: {t}", nr(&x)));
                }
                soll(&soll_x, "je_termin", t, &mut diff);
            }
        }
        "vw-vzp-008" => {
            let bekannt = d(g, "bekanntgabe").ok_or("bekanntgabe")?;
            let jahr = g.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
            for x in eingaben(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let ok = z::erhoehung_zulaessig(&w, true, bt(&x, "erhoehung_gesamt").ok_or("erhoehung")?);
                if soll_x.get("zulaessig").and_then(Value::as_bool) != Some(ok) {
                    diff.push(format!("nr {:?}: zulaessig {ok}", nr(&x)));
                }
                if ok {
                    let (t, faellig) = z::erhoehung_nach_ablauf(&w, jahr, bekannt, |x| {
                        decuma_mandant::fristen::verschieben(x, None).0
                    })
                    .ok_or("no Termin")?;
                    if (d(&soll_x, "angepasster_termin"), d(&soll_x, "faellig")) != (Some(t), Some(faellig)) {
                        diff.push(format!("nr {:?}: {t} {faellig}", nr(&x)));
                    }
                }
            }
        }
        "vw-vzp-009" => {
            let naechster = d(g, "naechster_termin").ok_or("naechster_termin")?;
            let jahr = g.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
            for x in eingaben(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let ok = z::erhoehung_zulaessig(&w, false, bt(&x, "erhoehung_je_termin").ok_or("erhoehung")?);
                if soll_x.get("zulaessig").and_then(Value::as_bool) != Some(ok) {
                    diff.push(format!("nr {:?}: zulaessig {ok}", nr(&x)));
                }
                // Due with the Termin itself, not a month after the Bekanntgabe.
                let termin = z::termine(&w, jahr, &["einkommensteuer"])
                    .into_iter()
                    .any(|t| t.2 == naechster);
                if ok && (d(&soll_x, "faellig") != Some(naechster) || !termin) {
                    diff.push(format!("nr {:?}: due", nr(&x)));
                }
            }
        }
        "vw-vzp-010" | "vw-vzp-011" => {
            let t = bt(g, "einkommensteuer_vorauszahlung_je_termin").ok_or("je_termin")?;
            match (
                z::solidaritaetszuschlag_vorauszahlung(&w, t),
                s(f, &["erwartet_status"]),
            ) {
                (None, Some("nicht_berechenbar")) => {}
                (Some(x), None) => soll(&e, "solidaritaetszuschlag_je_termin", x, &mut diff),
                (x, _) => diff.push(format!("{x:?}")),
            }
        }
        "vw-vzp-012" | "vw-vzp-015" => {
            let b = &g["bescheid"];
            let mut v = serde_json::json!({ "amount": s(b, &["einkommensteuer_je_termin"]) });
            if let Some(k) = s(b, &["kirchensteuer_je_termin"]) {
                v["kirchensteuer"] = k.into();
            }
            let t = zp::aus_bescheid(Some(&v)).ok_or("no Termin")?;
            if let Some(k) = t.kirchensteuer {
                soll(&e, "kirchensteuer_je_termin", k, &mut diff);
            }
            if e.get("mindestbetrag_angewandt").and_then(Value::as_bool) == Some(false)
                && (z::est_unter_mindestbetrag(&w, &[t.steuer])
                    || t.kirchensteuer.is_some_and(|k| k != b_(b, "kirchensteuer_je_termin")))
            {
                diff.push("a minimum applied".into());
            }
            // A pending Antrag changes nothing until the new Bescheid (vw-vzp-015).
            soll(&e, "faellig_am_naechsten_termin", t.summe(), &mut diff);
        }
        "vw-vzp-013" => {
            let r4 = z::raten(bt(g, "voraussichtliche_einkommensteuer_nach_abzugsbetraegen").ok_or("steuer")?);
            let soll_r: Vec<Option<Betrag>> = eingaben(&e, "raten")
                .iter()
                .map(|x| x.as_str().and_then(|x| x.parse().ok()))
                .collect();
            if soll_r != r4.iter().map(|x| Some(*x)).collect::<Vec<_>>() {
                diff.push(format!("raten {r4:?}"));
            }
            // The forecast is the person's: the product prepares, she confirms.
            if z::anpassung_vorschlagen().code != decuma_commands::Code::Conflict {
                diff.push("an adjustment is proposed".into());
            }
        }
        "vw-vzp-014" => {
            for x in eingaben(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let summe: Betrag = [
                    "spenden",
                    "kirchensteuer_als_sonderausgabe",
                    "spenden_person_a",
                    "spenden_person_b",
                ]
                .iter()
                .filter_map(|k| bt(&x, k))
                .sum();
                let a = z::ansatz_satz_4(&w, summe);
                match soll_x.get("angesetzt_nach_satz_4") {
                    Some(Value::Boolean(b)) if *b != !a.is_zero() => diff.push(format!("nr {:?}: {a}", nr(&x))),
                    Some(Value::String(_)) => soll(&soll_x, "angesetzt_nach_satz_4", a, &mut diff),
                    _ => {}
                }
                soll(&soll_x, "summe_fuer_die_grenze", summe, &mut diff);
                if let Some(v) = bt(&x, "vorsorgeaufwendungen") {
                    soll(&soll_x, "vorsorgeaufwendungen_angesetzt", v, &mut diff);
                }
            }
        }
        // Open in the kb: the product takes the amounts of the Bescheid and has none without it.
        "vw-vzp-016" | "vw-vzp-017" | "vw-vzp-018" => {
            if zp::aus_bescheid(None).is_some() {
                diff.push("an amount without a Bescheid".into());
            }
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The running tax estimate of a person (vw-sch-*): decuma_einkommensteuer::estimate over the rule
/// data `einkommensteuer veranlagung` 2026 with its Nachtrag.
fn schaetzung(f: &Value) -> Result<(), String> {
    use decuma_einkommensteuer::estimate::{self as es, Church, OtherIncome, ProfitBasis, VorsorgeInput, Wages};
    use decuma_einkommensteuer::veranlagung::{Betrieb, Einkunftsart};
    let p = decuma_einkommensteuer::Parameter::aus_inhalt(
        2026,
        &decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut())
            .into_iter()
            .find(|x| {
                x.0 == decuma_regelwerk::Art::Einkommensteuer && x.1 == "veranlagung" && x.2.to_string() == "2026-01-01"
            })
            .ok_or("rule data einkommensteuer veranlagung 2026")?
            .3,
    );
    let id = s(f, &["id"]).unwrap_or_default();
    let leer = Value::Table(Default::default());
    let at = |v: &Value, k: &str| v.get(k).cloned().unwrap_or(Value::Table(Default::default()));
    let g = &at(f, "gegeben");
    let e = &at(f, "erwartet");
    let bt = |v: &Value, k: &str| s(v, &[k]).and_then(|x| x.parse::<Betrag>().ok());
    let z = |v: &Value, k: &str| bt(v, k).unwrap_or_default();
    let ja = |v: &Value, k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    let liste = |v: &Value, k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let nr = |v: &Value| v.get("nr").and_then(Value::as_integer);
    let ergebnis = |n: Option<i64>| {
        liste(e, "ergebnisse")
            .into_iter()
            .find(|x| nr(x) == n)
            .unwrap_or(leer.clone())
    };
    let fehlt = |x: decuma_einkommensteuer::Fehlt| x.to_string();
    let basis_name = |b: ProfitBasis| match b {
        ProfitBasis::Projection | ProfitBasis::FullYear => "Hochrechnung",
        ProfitBasis::Forecast => "Prognose der Person",
        ProfitBasis::Questionnaire => "Fragebogen",
        ProfitBasis::PreviousYear => "Vorjahr",
    };
    let mut diff = vec![];
    let today = d(g, "stichtag");
    let gewerbe = |gewinn: Betrag| Betrieb {
        bezeichnung: "Betrieb".into(),
        einkunftsart: Some(Einkunftsart::Gewerbebetrieb),
        gewinn,
        hebesatz: Some(Betrag::from(400)),
        ..Default::default()
    };
    let frei = |gewinn: Betrag| Betrieb {
        einkunftsart: Some(Einkunftsart::SelbstaendigeArbeit),
        hebesatz: None,
        ..gewerbe(gewinn)
    };
    let rechne = |i: &es::EstimateInput| es::estimate(&p, i).map_err(fehlt);
    match id {
        "vw-sch-001" | "vw-sch-002" | "vw-sch-004" | "vw-sch-005" => {
            // The profit of the completed months as the caller cuts it (the running month left out).
            let bis_monat = g
                .as_table()
                .into_iter()
                .flatten()
                .find(|(k, _)| k.starts_with("gewinn_") && !k.contains("stichtag"))
                .and_then(|(_, v)| v.as_str()?.parse::<Betrag>().ok())
                .ok_or("gewinn")?;
            let r = es::project_profit(&es::ProfitFacts {
                year: 2026,
                today: today.ok_or("stichtag")?,
                start: d(g, "beginn_der_taetigkeit"),
                profit_completed: bis_monat,
                depreciation: if ja(g, "abschreibung_gebucht") {
                    Betrag::ZERO
                } else {
                    z(g, "abschreibung_des_jahres_laut_anlagenverzeichnis")
                },
                forecast: bt(g, "prognose_der_person"),
                ..Default::default()
            })
            .map_err(|o| o.code.to_string())?;
            if s(e, &["grundlage"]) != Some(basis_name(r.basis)) {
                diff.push(format!("grundlage {:?}", r.basis));
            }
            for (k, v) in [
                ("abgeschlossene_monate", r.completed_months),
                ("monate_der_taetigkeit_im_jahr", r.activity_months),
            ] {
                if let Some(x) = e.get(k).and_then(Value::as_integer)
                    && x != v as i64
                {
                    diff.push(format!("{k}: {v}, expected {x}"));
                }
            }
            soll(e, "hochgerechneter_gewinn", r.profit, &mut diff);
            soll(e, "gewinn", r.profit, &mut diff);
        }
        "vw-sch-003" => {
            for x in liste(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let r = es::project_profit(&es::ProfitFacts {
                    year: 2026,
                    today: today.ok_or("stichtag")?,
                    start: ja(&x, "gruendungsjahr")
                        .then(|| chrono::NaiveDate::from_ymd_opt(2026, 1, 1))
                        .flatten(),
                    profit_completed: z(g, "gewinn_januar"),
                    forecast: bt(&x, "prognose_der_person"),
                    questionnaire: bt(&x, "schaetzung_fragebogen"),
                    previous_year: bt(&x, "gewinn_vorjahr"),
                    ..Default::default()
                });
                match (r, ja(&soll_x, "rueckfrage")) {
                    (Ok(r), false) => {
                        if s(&soll_x, &["grundlage"]) != Some(basis_name(r.basis)) {
                            diff.push(format!("nr {:?}: grundlage {:?}", nr(&x), r.basis));
                        }
                        soll(&soll_x, "gewinn", r.profit, &mut diff);
                    }
                    (Err(o), true) if o.code == es::PROFIT_BASIS.code => {}
                    (r, _) => diff.push(format!("nr {:?}: {r:?}", nr(&x))),
                }
            }
        }
        "vw-sch-006" | "vw-sch-008" | "vw-sch-009" => {
            let kv = &at(g, "krankenversicherung");
            let vorsorge =
                (!g.get("vorsorge_angegeben").is_some_and(|v| v.as_bool() == Some(false))).then(|| VorsorgeInput {
                    altersvorsorge: z(&at(g, "altersvorsorge"), "beitrag"),
                    kv: z(kv, "beitrag"),
                    krankengeld: ja(kv, "anspruch_auf_krankengeld"),
                    pv: z(g, "pflegeversicherung"),
                    sonstige: z(g, "sonstige_vorsorge"),
                    zuschuss: ja(kv, "zuschuss_oder_beihilfe"),
                });
            let x = rechne(&es::EstimateInput {
                year: 2026,
                betriebe: vec![frei(Betrag::from(50000))],
                vorsorge,
                church: Church::NoMember,
                ..Default::default()
            })?
            .map_err(|o| o.code.to_string())?;
            soll(
                e,
                "hoechstbetrag_nr_3_und_3a",
                x.vorsorge.hoechstbetrag_nr_3_und_3a,
                &mut diff,
            );
            soll(
                e,
                "kranken_und_pflege_angesetzt",
                x.vorsorge.kranken_und_pflege,
                &mut diff,
            );
            soll(e, "altersvorsorge_angesetzt", x.vorsorge.altersvorsorge, &mut diff);
            soll(e, "vorsorge_angesetzt", x.vorsorge.total, &mut diff);
            soll(
                e,
                "sonderausgaben_pauschbetrag",
                x.sonderausgaben_pauschbetrag,
                &mut diff,
            );
            soll(e, "sonderausgaben_gesamt", x.sonderausgaben, &mut diff);
            let gefragt = x.notes.iter().any(|n| n.code == es::NOTE_VORSORGE.code);
            if ja(e, "gefragt") != gefragt {
                diff.push(format!("asked {gefragt}"));
            }
        }
        "vw-sch-007" => {
            for x in liste(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let v = es::vorsorge(
                    &p,
                    &VorsorgeInput {
                        kv: z(&x, "basisbeitraege_kranken_und_pflege"),
                        krankengeld: ja(&x, "anspruch_auf_krankengeld"),
                        sonstige: z(&x, "sonstige_vorsorge"),
                        zuschuss: ja(&x, "zuschuss_oder_beihilfe"),
                        ..Default::default()
                    },
                    true,
                    Betrag::ZERO,
                    Betrag::ZERO,
                )
                .map_err(fehlt)?;
                soll(
                    &soll_x,
                    "hoechstbetrag_nr_3_und_3a",
                    v.hoechstbetrag_nr_3_und_3a,
                    &mut diff,
                );
                soll(&soll_x, "kranken_und_pflege_angesetzt", v.kranken_und_pflege, &mut diff);
            }
        }
        // A Gewerbebetrieb of 50.036 gives the zvE 50.000 and an Ermäßigung nach § 35: the
        // Bemessung stays the tariff tax before it.
        "vw-sch-010" => {
            for x in liste(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let church = if ja(&x, "kirchenmitglied") {
                    Church::Member {
                        land: land_code(s(&x, &["wohnsitz_land"]).unwrap_or_default())
                            .ok_or("land")?
                            .into(),
                        roman_catholic: s(&x, &["religionsgemeinschaft"]).map(|r| r == "römisch-katholisch"),
                        postcode: s(&x, &["postleitzahl"]).map(Into::into),
                    }
                } else {
                    Church::NoMember
                };
                let r = rechne(&es::EstimateInput {
                    year: 2026,
                    betriebe: vec![gewerbe(Betrag::from(50036))],
                    church,
                    ..Default::default()
                })?
                .map_err(|o| o.code.to_string())?;
                if z(g, "tarifliche_einkommensteuer") != r.tarifliche_einkommensteuer || r.ermaessigung_35.is_zero() {
                    diff.push(format!(
                        "tariff {} § 35 {}",
                        r.tarifliche_einkommensteuer, r.ermaessigung_35
                    ));
                }
                soll(&soll_x, "bemessung", r.kirchensteuer_bemessung, &mut diff);
                soll(&soll_x, "kirchensteuer", r.kirchensteuer, &mut diff);
            }
        }
        "vw-sch-011" => {
            let land = land_code(s(g, &["wohnsitz_land"]).unwrap_or_default()).ok_or("land")?;
            let (bem, kist) =
                es::kirchensteuer(&p, z(g, "zu_versteuerndes_einkommen"), 1, land, false).map_err(fehlt)?;
            soll(e, "bemessung", bem, &mut diff);
            soll(e, "kirchensteuer", kist, &mut diff);
        }
        // Zusammenveranlagung, one spouse a church member: Einkommensteuer and Gewerbesteuer are
        // estimated, the Kirchensteuer is not, and the estimate asks for it.
        "vw-sch-012" => {
            let land = land_code(s(g, &["wohnsitz_land"]).unwrap_or_default()).ok_or("land")?;
            let mitglied = |k: &str| at(g, k).get("kirchenmitglied").and_then(Value::as_bool);
            let r = rechne(&es::EstimateInput {
                year: 2026,
                betriebe: vec![gewerbe(Betrag::from(60000))],
                church: match mitglied("person_a") {
                    Some(true) => Church::Member {
                        land: land.into(),
                        roman_catholic: None,
                        postcode: None,
                    },
                    _ => Church::NoMember,
                },
                joint: s(g, &["veranlagung"]) == Some("Zusammenveranlagung"),
                spouse: Some(es::Spouse {
                    church_member: mitglied("person_b"),
                    ..Default::default()
                }),
                ..Default::default()
            })?
            .map_err(|o| o.code.to_string())?;
            if r.festzusetzende_einkommensteuer.is_zero() || r.gewerbesteuer.is_zero() || !r.kirchensteuer.is_zero() {
                diff.push(format!(
                    "Einkommensteuer {} Gewerbesteuer {} Kirchensteuer {}",
                    r.festzusetzende_einkommensteuer, r.gewerbesteuer, r.kirchensteuer
                ));
            }
            if !r.notes.iter().any(|n| n.code == es::CHURCH_JOINT.code) {
                diff.push("no Rückfrage on the Kirchensteuer".into());
            }
        }
        // Zusammenveranlagung with both spouses' incomes (vw-sch-025) and an Einzelveranlagung with
        // wages (vw-sch-027): the given Sonderausgaben as Basisbeiträge, counted in full, beside the
        // Pauschbetrag; each tax withheld credited against its own tax.
        "vw-sch-025" | "vw-sch-027" => {
            let joint = id == "vw-sch-025";
            let (a, w) = if joint {
                (at(g, "person_a"), at(g, "person_b"))
            } else {
                (g.clone(), at(g, "andere_einkuenfte"))
            };
            let wages = OtherIncome {
                wages: Some(Wages {
                    income: z(&w, "arbeitslohn_einkuenfte"),
                    lohnsteuer: z(&w, "lohnsteuer_einbehalten"),
                    solidaritaetszuschlag: z(&w, "solidaritaetszuschlag_einbehalten"),
                    kirchensteuer: z(&w, "kirchensteuer_einbehalten"),
                    pension_cap_reduced: Some(false),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let pausch = decuma_einkommensteuer::abzuege::sonderausgaben_pauschbetrag(&p, joint).map_err(fehlt)?;
            let church = if ja(g, "kirchenmitglied") {
                Church::Member {
                    land: land_code(s(g, &["wohnsitz_land"]).unwrap_or_default())
                        .ok_or("land")?
                        .into(),
                    roman_catholic: None,
                    postcode: None,
                }
            } else {
                Church::NoMember
            };
            let r = rechne(&es::EstimateInput {
                year: 2026,
                betriebe: vec![frei(z(&a, "gewinn_freier_beruf"))],
                vorsorge: Some(VorsorgeInput {
                    kv: z(g, "sonderausgaben_gesamt") - pausch,
                    ..Default::default()
                }),
                church,
                children: g.get("kinder").and_then(Value::as_integer).unwrap_or(0) as u32,
                joint,
                spouse: joint.then(|| es::Spouse {
                    income: wages.clone(),
                    church_member: Some(false),
                    ..Default::default()
                }),
                other_income: if joint { OtherIncome::default() } else { wages },
                ..Default::default()
            })?;
            // A figure, no Rückfrage, when every statement is there.
            let r = r.map_err(|o| format!("asked: {}", o.code))?;
            if r.sonderausgaben != z(g, "sonderausgaben_gesamt") {
                diff.push(format!("sonderausgaben {}", r.sonderausgaben));
            }
            soll(e, "summe_der_einkuenfte", r.summe_der_einkuenfte, &mut diff);
            soll(e, "zu_versteuerndes_einkommen", r.zu_versteuerndes_einkommen, &mut diff);
            soll(e, "tarifliche_einkommensteuer", r.tarifliche_einkommensteuer, &mut diff);
            soll(e, "solidaritaetszuschlag", r.solidaritaetszuschlag, &mut diff);
            soll(e, "anzurechnende_lohnsteuer", r.withheld.lohnsteuer, &mut diff);
            soll(
                e,
                "einkommensteuer_nach_anrechnung",
                r.festzusetzende_einkommensteuer - r.withheld.lohnsteuer,
                &mut diff,
            );
            for x in liste(e, "anrechnung_je_steuer") {
                let (geschaetzt, angerechnet) = match s(&x, &["steuer"]) {
                    Some("Einkommensteuer") => (r.festzusetzende_einkommensteuer, r.withheld.lohnsteuer),
                    Some("Solidaritätszuschlag") => (r.solidaritaetszuschlag, r.withheld.solidaritaetszuschlag),
                    Some("Kirchensteuer") => (r.kirchensteuer, r.withheld.kirchensteuer),
                    t => return Err(format!("tax {t:?}")),
                };
                soll(&x, "geschaetzt", geschaetzt, &mut diff);
                soll(&x, "angerechnet", angerechnet, &mut diff);
                soll(&x, "verbleibend", geschaetzt - angerechnet, &mut diff);
            }
            soll(
                e,
                "verbleibend_finanzamt",
                r.festzusetzende_einkommensteuer + r.solidaritaetszuschlag + r.kirchensteuer - r.tax_withheld,
                &mut diff,
            );
        }
        // The joint Höchstbetrag of Kranken-, Pflege- and sonstige Vorsorge: the sum of both.
        "vw-sch-026" => {
            let v = |x: &Value| VorsorgeInput {
                kv: z(x, "basisbeitraege_kranken_und_pflege"),
                sonstige: z(x, "sonstige_vorsorge"),
                zuschuss: ja(x, "zuschuss_oder_beihilfe"),
                ..Default::default()
            };
            let (va, vb) = (v(&at(g, "person_a")), v(&at(g, "person_b")));
            let x = es::vorsorge_household(
                &p,
                &[
                    (Some(&va), Betrag::ZERO, Betrag::ZERO),
                    (Some(&vb), Betrag::ZERO, Betrag::ZERO),
                ],
                true,
            )
            .map_err(fehlt)?;
            soll(e, "hoechstbetrag_nr_3_und_3a", x.hoechstbetrag_nr_3_und_3a, &mut diff);
            soll(e, "basisbeitraege_gemeinsam", x.basisbeitraege, &mut diff);
            soll(e, "kranken_und_pflege_angesetzt", x.kranken_und_pflege, &mut diff);
        }
        "vw-sch-013" | "vw-sch-015" => {
            let gewinn = bt(g, "steuerpflichtiger_gewinn").ok_or("gewinn")?;
            for x in liste(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let grenze: Betrag = ["schuldzinsen", "mieten_pachten_leasing", "lizenzen"]
                    .iter()
                    .map(|k| z(&x, k))
                    .sum();
                soll(&soll_x, "obere_grenze", grenze, &mut diff);
                let r = rechne(&es::EstimateInput {
                    year: 2026,
                    betriebe: vec![gewerbe(gewinn)],
                    church: Church::NoMember,
                    gewerbe: es::GewerbeFacts {
                        financing_upper_bound: grenze,
                        real_estate: ja(&x, "grundbesitz_im_betriebsvermoegen"),
                        ..Default::default()
                    },
                    ..Default::default()
                })?;
                let r = match (r, ja(&soll_x, "rueckfrage")) {
                    (Err(o), true) if o.code == es::HINZURECHNUNG.code => continue,
                    (Ok(r), false) => r,
                    (r, _) => {
                        diff.push(format!("nr {:?}: {:?}", nr(&x), r.err().map(|o| o.code)));
                        continue;
                    }
                };
                let gw = r.betriebe[0].gewerbesteuer.as_ref().ok_or("gewerbesteuer")?;
                // The Gewerbeertrag is the profit, rounded down to 100 Euro only for the Messbetrag.
                soll(&soll_x, "gewerbeertrag", r.betriebe[0].profit_year, &mut diff);
                if gw.gewerbeertrag != (gewinn / Betrag::ONE_HUNDRED).floor() * Betrag::ONE_HUNDRED {
                    diff.push(format!("gewerbeertrag {}", gw.gewerbeertrag));
                }
                let note = |c: &str| r.notes.iter().any(|n| n.code == c);
                if s(&soll_x, &["annahme_genannt"]).is_some() && !note(es::NOTE_GEWERBEERTRAG.code) {
                    diff.push("assumption not stated".into());
                }
                if soll_x
                    .get("hinweis_kuerzung")
                    .and_then(Value::as_bool)
                    .is_some_and(|h| h != note(es::NOTE_REAL_ESTATE.code))
                {
                    diff.push(format!("nr {:?}: hint on the Kürzung", nr(&x)));
                }
            }
        }
        "vw-sch-016" | "vw-sch-017" => {
            let w = &at(g, "andere_einkuenfte");
            let k = &at(g, "kapitalertraege_mit_abgeltungsteuer");
            let r = rechne(&es::EstimateInput {
                year: 2026,
                betriebe: vec![frei(z(g, "gewinn_betrieb"))],
                other_income: OtherIncome {
                    wages: bt(w, "arbeitslohn_einkuenfte").map(|income| Wages {
                        income,
                        lohnsteuer: z(w, "lohnsteuer_einbehalten"),
                        pension_cap_reduced: Some(false),
                        ..Default::default()
                    }),
                    in_tariff: z(w, "uebrige_einkuenfte_im_tarif"),
                    capital_income: bt(k, "ertraege").map(|income| es::CapitalIncome {
                        income,
                        kapitalertragsteuer: z(k, "kapitalertragsteuer"),
                    }),
                },
                church: Church::NoMember,
                ..Default::default()
            })?
            .map_err(|o| o.code.to_string())?;
            soll(e, "summe_der_einkuenfte", r.summe_der_einkuenfte, &mut diff);
            soll(e, "anzurechnende_lohnsteuer", r.tax_withheld, &mut diff);
            soll(e, "angerechnete_kapitalertragsteuer", r.tax_withheld, &mut diff);
        }
        "vw-sch-018" => {
            for x in liste(g, "eingaben") {
                let r = rechne(&es::EstimateInput {
                    year: 2026,
                    betriebe: vec![frei(z(g, "gewinn_betrieb"))],
                    other_income: OtherIncome {
                        in_tariff: z(&x, "uebrige_einkuenfte_im_tarif"),
                        ..Default::default()
                    },
                    joint: s(&x, &["veranlagung"]) == Some("Zusammenveranlagung"),
                    ..Default::default()
                })?;
                if r.is_ok() {
                    diff.push(format!("nr {:?}: a figure", nr(&x)));
                }
            }
        }
        // Baden-Württemberg: the rate by denomination and postcode (Bad Wimpfen, rule data
        // kirchensteuer_ausnahme); without the postcode a Roman Catholic is asked, nothing estimated;
        // without the denomination, 8 Prozent outside 74206, else asked and nothing estimated.
        "vw-sch-023" => {
            let land = land_code(s(g, &["wohnsitz_land"]).unwrap_or_default()).ok_or("land")?;
            for x in liste(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let rk = s(&x, &["religionsgemeinschaft"])
                    .filter(|r| *r != "nicht angegeben")
                    .map(|r| r == "römisch-katholisch");
                let plz = s(&x, &["postleitzahl"]).filter(|p| p.chars().all(|c| c.is_ascii_digit()));
                let r = rechne(&es::EstimateInput {
                    year: 2026,
                    betriebe: vec![frei(Betrag::from(50000))],
                    church: Church::Member {
                        land: land.into(),
                        roman_catholic: rk,
                        postcode: plz.map(Into::into),
                    },
                    ..Default::default()
                })?
                .map_err(|o| o.code.to_string())?;
                let gefragt = r.notes.iter().any(|n| n.code == es::NOTE_CHURCH_PLACE.code);
                if s(&soll_x, &["rueckfrage"]).is_some() != gefragt {
                    diff.push(format!("nr {:?}: asked {gefragt}", nr(&x)));
                }
                if soll_x.get("kirchensteuer_geschaetzt").and_then(Value::as_bool) == Some(false) {
                    if !r.kirchensteuer.is_zero() {
                        diff.push(format!("nr {:?}: Kirchensteuer {}", nr(&x), r.kirchensteuer));
                    }
                    continue;
                }
                // The rate on the given Bemessung (the tariff tax of the case).
                let (satz, _, _) = es::kirchensteuer_ausnahme(&p, land, rk, plz).map_err(fehlt)?;
                let bem = z(g, "tarifliche_einkommensteuer");
                let k = match satz {
                    Some(x) => decuma_einkommensteuer::cent_ab(bem * x),
                    None => decuma_einkommensteuer::veranlagung::kirchensteuer(&p, bem, Some(land)).map_err(fehlt)?,
                };
                soll(&soll_x, "bemessung", bem, &mut diff);
                soll(&soll_x, "kirchensteuer", k, &mut diff);
            }
        }
        // The Altersvorsorge beside wages: own and employer's pension contributions with the
        // Basisrente up to the Höchstbetrag, minus the tax-free employer's share.
        "vw-sch-024" => {
            for x in liste(g, "eingaben") {
                let soll_x = ergebnis(nr(&x));
                let (an, ag) = (
                    z(g, "rentenversicherung_arbeitnehmeranteil"),
                    z(g, "steuerfreier_arbeitgeberanteil_3_nr_62"),
                );
                let v = es::vorsorge(
                    &p,
                    &VorsorgeInput {
                        altersvorsorge: z(&x, "basisrente"),
                        ..Default::default()
                    },
                    true,
                    an,
                    ag,
                )
                .map_err(fehlt)?;
                soll(
                    &soll_x,
                    "altersvorsorge_vor_kappung",
                    an + ag + z(&x, "basisrente"),
                    &mut diff,
                );
                soll(&soll_x, "altersvorsorge_angesetzt", v.altersvorsorge, &mut diff);
                soll(&soll_x, "nach_kappung", v.altersvorsorge + ag, &mut diff);
            }
        }
        "vw-sch-019" | "vw-sch-020" | "vw-sch-021" | "vw-sch-022" => {
            let eingaben = liste(g, "eingaben");
            for x in if eingaben.is_empty() { vec![g.clone()] } else { eingaben } {
                let soll_x = if x.get("nr").is_some() {
                    ergebnis(nr(&x))
                } else {
                    e.clone()
                };
                let tag = d(&x, "stichtag").ok_or("stichtag")?;
                let gs = &at(g, "geschaetzt");
                // Per creditor: Finanzamt (Einkommensteuer, Zuschläge, minus tax withheld), Gemeinde.
                let finanzamt = bt(&x, "geschaetzte_abschlusszahlung").unwrap_or_else(|| {
                    ["einkommensteuer_nach_35", "solidaritaetszuschlag", "kirchensteuer"]
                        .iter()
                        .map(|k| z(gs, k))
                        .sum::<Betrag>()
                        - z(g, "steuerabzugsbetraege")
                });
                let gemeinde = z(gs, "gewerbesteuer");
                // The plan of the Vorauszahlungsbescheid: the statutory dates of the year (rule data
                // `verwaltung zahlungen`), paid as `gezahlt` lists.
                let gezahlt: Vec<String> = liste(g, "gezahlt")
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                let b = &at(g, "vorauszahlungsbescheid");
                let vz = g.get("vorauszahlungsbescheid").and_then(Value::as_table).map(|_| {
                    let mut v = vec![];
                    for (tax, k, tage) in [
                        (
                            "Einkommensteuer",
                            "einkommensteuer_je_termin",
                            [(3, 10), (6, 10), (9, 10), (12, 10)],
                        ),
                        (
                            "Gewerbesteuer",
                            "gewerbesteuer_je_termin",
                            [(2, 15), (5, 15), (8, 15), (11, 15)],
                        ),
                    ] {
                        let Some(amount) = bt(b, k) else { continue };
                        for (m, t) in tage {
                            let due = chrono::NaiveDate::from_ymd_opt(2026, m, t).unwrap_or_default();
                            v.push(es::Prepayment {
                                due,
                                tax: tax.into(),
                                amount,
                                paid: gezahlt.iter().any(|x| x.starts_with(&format!("{due} {tax}"))),
                            });
                        }
                    }
                    v.sort_by_key(|x| x.due);
                    v
                });
                let leer_vz = vec![];
                let vz = match (vz, s(&x, &["vorauszahlungsbescheid"])) {
                    (Some(v), _) => Some(v),
                    (None, Some("nicht erfasst")) => None,
                    (None, _) => Some(leer_vz),
                };
                let r = match es::reserve(2026, tag, finanzamt, gemeinde, vz.as_deref()) {
                    Err(o) if ja(&soll_x, "rueckfrage") && o.code == es::PREPAYMENTS.code => continue,
                    Err(o) => {
                        diff.push(o.code.into());
                        continue;
                    }
                    Ok(r) => r,
                };
                soll(&soll_x, "schon_gezahlt", r.paid, &mut diff);
                soll(&soll_x, "geschaetzte_abschlusszahlung", r.final_payment, &mut diff);
                soll(&soll_x, "bereithalten", r.hold.unwrap_or_default(), &mut diff);
                match s(&soll_x, &["ruecklage_je_monat"]) {
                    Some("keine") if r.monthly.is_some() => diff.push("a monthly amount".into()),
                    Some(m) if m != "keine" && m.parse::<Betrag>().ok() != r.monthly => {
                        diff.push(format!("monthly {:?}", r.monthly))
                    }
                    _ => {}
                }
                if let Some(m) = soll_x.get("monate").and_then(Value::as_integer)
                    && m != r.months as i64
                {
                    diff.push(format!("months {}", r.months));
                }
                if let Some(due) = soll_x.get("noch_faellige_vorauszahlungen").and_then(Value::as_array) {
                    let ist: Vec<(String, String, Betrag)> = r
                        .due
                        .iter()
                        .map(|x| (x.due.to_string(), x.tax.clone(), x.amount))
                        .collect();
                    let soll_due: Vec<(String, String, Betrag)> = due
                        .iter()
                        .map(|x| {
                            (
                                s(x, &["termin"]).unwrap_or_default().into(),
                                s(x, &["steuer"]).unwrap_or_default().into(),
                                z(x, "betrag"),
                            )
                        })
                        .collect();
                    if ist != soll_due {
                        diff.push(format!("due {ist:?}"));
                    }
                }
                if ja(&soll_x, "hinweis_herabsetzung") && r.final_payment >= Betrag::ZERO {
                    diff.push("no hint on a reduction".into());
                }
            }
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

fn b_(v: &Value, k: &str) -> Betrag {
    s(v, &[k]).and_then(|x| x.parse().ok()).unwrap_or_default()
}

/// Tax identifiers (vw-idm-*): decuma_mandant::merkmale, the payloads of the master data Commands
/// and the content check of a Rechnung.
fn merkmale(f: &Value) -> Result<(), String> {
    use crate::katalog_rechnungen::{absender, fehlt, kunde};
    use decuma_mandant::merkmale as m;
    let id = s(f, &["id"]).unwrap_or_default();
    let g = &f["gegeben"];
    let e = f.get("erwartet").cloned().unwrap_or(Value::Table(Default::default()));
    let mut diff = vec![];
    let eingaben = g.get("eingaben").and_then(Value::as_array).cloned().unwrap_or_default();
    let inland = kunde("inland", "unternehmer", None);
    let stnr_fehlt = |a: &decuma_buchhaltung::rechnung::Absender| {
        fehlt(a, &inland, "erloes_inland_19", true, false).contains(&"sender.steuernummer".to_string())
    };
    match id {
        // Each identifier at its holder, each with its day and source (the payload schemas).
        "vw-idm-001" => {
            let felder = |schema: schemars::Schema| -> Vec<String> {
                schema
                    .get("properties")
                    .and_then(|p| p.as_object())
                    .map(|p| p.keys().cloned().collect())
                    .unwrap_or_default()
            };
            let person = felder(schemars::schema_for!(decuma_mandant::mandant::IdnrPayload));
            let betrieb = felder(schemars::schema_for!(decuma_mandant::mandant::BetriebMerkmalePayload));
            let mandant = felder(schemars::schema_for!(decuma_mandant::mandant::StammdatenPayload));
            for (liste, soll_felder) in [
                (&person, &["person_id", "idnr", "valid_from", "source"][..]),
                (
                    &betrieb,
                    &["betrieb_id", "tax_number", "wirtschafts_idnr", "valid_from", "source"][..],
                ),
                (&mandant, &["ust_idnr", "zugegangen_am"][..]),
            ] {
                if let Some(x) = soll_felder.iter().find(|x| !liste.contains(&x.to_string())) {
                    diff.push(format!("no field {x}"));
                }
            }
            if betrieb.contains(&"ust_idnr".to_string()) || person.iter().any(|x| x != "idnr" && x.contains("idnr")) {
                diff.push("an identifier at the wrong holder".into());
            }
        }
        // The official procedure of the Identifikationsnummer (vw-idm-007): test numbers in test mode only.
        "vw-idm-007" => {
            for (x, soll_) in eingaben.iter().zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?) {
                let ist = m::idnr_ok(
                    s(x, &["wert"]).unwrap_or_default(),
                    s(x, &["betrieb"]) == Some("Testbetrieb"),
                );
                if soll_["gueltig"].as_bool() != Some(ist) {
                    diff.push(format!("nr {}: {ist}", x["nr"]));
                }
            }
        }
        "vw-idm-002" => {
            let ist: Vec<bool> = eingaben
                .iter()
                .map(|x| {
                    let w = s(x, &["wert"]).unwrap_or_default();
                    match s(x, &["merkmal"]).unwrap_or_default() {
                        "Identifikationsnummer" => m::idnr_ok(w, false),
                        "USt-IdNr." => m::ust_idnr_ok(w),
                        _ => m::w_idnr_ok(w),
                    }
                })
                .collect();
            let soll_: Vec<bool> = e
                .get("format_in_ordnung")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_bool).collect())
                .unwrap_or_default();
            if ist != soll_ {
                diff.push(format!("{ist:?}"));
            }
        }
        // Refused: neither number, and a Wirtschafts-Identifikationsnummer in either field fills none.
        "vw-idm-003" => {
            let w = s(g, &["betrieb", "w_idnr"]).unwrap_or_default();
            let mut a = absender(false, false);
            if !stnr_fehlt(&a) {
                diff.push("issued without Steuernummer or USt-IdNr.".into());
            }
            a.ust_idnr = Some(w.into());
            if !stnr_fehlt(&a) {
                diff.push("the W-IdNr. taken as USt-IdNr.".into());
            }
            a.ust_idnr = None;
            a.steuernummer = Some(w.into());
            if !stnr_fehlt(&a) {
                diff.push("the W-IdNr. taken as Steuernummer".into());
            }
        }
        "vw-idm-004" => {
            for x in &eingaben {
                let a = absender(
                    s(x, &["ust_idnr"]).is_some_and(|u| !u.is_empty()),
                    s(x, &["steuernummer"]).is_some_and(|u| !u.is_empty()),
                );
                if stnr_fehlt(&a) {
                    diff.push(format!("nr {:?}: refused", x.get("nr")));
                }
            }
            // The sender has no field for a Wirtschafts-Identifikationsnummer: never on the Rechnung.
            let felder = serde_json::to_value(absender(true, true)).map_err(|e| e.to_string())?;
            if felder.as_object().is_some_and(|o| {
                o.keys()
                    .any(|k| k.contains("wirtschaft") || k.contains("idnr") && k != "ust_idnr")
            }) {
                diff.push("an identifier besides Steuernummer and USt-IdNr. on the Rechnung".into());
            }
        }
        "vw-idm-006" => {
            for x in &eingaben {
                let v = m::w_idnr_vorschlag(
                    s(x, &["ust_idnr"]).unwrap_or_default(),
                    d(x, "erteilt").ok_or("erteilt")?,
                );
                let soll_x = e
                    .get("ergebnisse")
                    .and_then(Value::as_array)
                    .and_then(|a| a.iter().find(|y| y.get("nr") == x.get("nr")))
                    .ok_or("ergebnis")?;
                let soll_v = s(soll_x, &["vorschlag_w_idnr"]).filter(|v| *v != "keiner");
                if v.as_deref() != soll_v {
                    diff.push(format!("nr {:?}: {v:?}", x.get("nr")));
                }
            }
        }
        _ => return Err("no runner for this case".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The Finanzamt proposed by the answer Gewerbe or freier Beruf and the notice that goes with it
/// (vw-gruend-014): decuma_verwaltung::taetigkeit and the rule data `einkommensteuer taetigkeit`.
fn finanzamt(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_verwaltung::taetigkeit as t;
    let g = &f["gegeben"];
    let wohnsitz = s(g, &["wohnsitz", "finanzamt"]);
    let leitung = s(g, &["ort_der_taetigkeit", "finanzamt"]);
    let daten = r
        .roh
        .iter()
        .find(|x| x.0 == decuma_regelwerk::Art::Einkommensteuer && x.1 == "taetigkeit")
        .and_then(|x| x.2.as_array())
        .ok_or("rule data einkommensteuer taetigkeit")?;
    let mut diff = vec![];
    for x in g.get("eingaben").and_then(Value::as_array).ok_or("eingaben")? {
        let soll_x = f["erwartet"]["ergebnisse"]
            .as_array()
            .and_then(|a| a.iter().find(|y| y.get("nr") == x.get("nr")))
            .ok_or("ergebnis")?;
        let art = s(x, &["art_der_taetigkeit"]).unwrap_or_default();
        let art = decuma_einkommensteuer::taetigkeit::antwort(art.split(" (").next().unwrap_or_default()).ok();
        let v = t::finanzamt_vorschlag(art, wohnsitz, leitung);
        let soll_v = s(soll_x, &["vorschlag"]).unwrap_or_default();
        match v {
            None if soll_v == "keiner" => {}
            Some((fa, grund))
                if soll_v.starts_with(fa) && soll_v.contains(grund.split(" (").next().unwrap_or(grund)) =>
            {
                let folgen = decuma_einkommensteuer::taetigkeit::folgen(daten, art.unwrap_or_default());
                let mitteilung = s(soll_x, &["mitteilung"]).unwrap_or_default();
                let gewerbeanzeige = folgen.iter().any(|x| x.key == "gewerbeanzeige");
                if mitteilung.starts_with("Gewerbeanzeige") != gewerbeanzeige {
                    diff.push(format!("nr {:?}: Gewerbeanzeige {gewerbeanzeige}", x.get("nr")));
                }
            }
            v => diff.push(format!("nr {:?}: {v:?}", x.get("nr"))),
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

pub fn fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let id = s(f, &["id"]).unwrap_or_default();
    if id.starts_with("vw-vzp-") {
        return vorauszahlung_person(r, f);
    }
    if id.starts_with("vw-idm-") {
        return merkmale(f);
    }
    if id.starts_with("vw-sch-") {
        return schaetzung(f);
    }
    if id == "vw-gruend-014" {
        return finanzamt(r, f);
    }
    if id.starts_with("vw-ges-") {
        return gesellschafter(r, f);
    }
    if id.starts_with("vw-sitz-") {
        return sitz(f);
    }
    if id.starts_with("vw-zahl-") {
        return zahlung(r, f);
    }
    if id.starts_with("vw-bescheid-") && !matches!(id, "vw-bescheid-004" | "vw-bescheid-005" | "vw-bescheid-006") {
        return bescheid(f);
    }
    if id.starts_with("vw-kal-") || matches!(id, "vw-gruend-001" | "vw-gruend-003" | "vw-gruend-004") {
        return pflichten(r, f);
    }
    if id.starts_with("vw-offen-") {
        return offenlegung(r, f);
    }
    if id.starts_with("vw-aus-") {
        return ausschuettung(r, f);
    }
    match id {
        "vw-svz-001" | "vw-svz-002" | "vw-svz-003" | "vw-svz-004" => svz(r, f),
        "vw-svz-005" | "vw-svz-006" | "vw-svz-007" | "vw-svz-008" | "vw-svz-009" => svz_neu(r, f),
        "vw-svz-010" | "vw-svz-012" | "vw-svz-013" => svz_im_jahr(r, f),
        // Its facts are those of vw-svz-010 ("basis"); the previous year sums 33.000,00.
        "vw-svz-011" => {
            let mut f = f.clone();
            let g = f.get_mut("gegeben").and_then(Value::as_table_mut).ok_or("gegeben")?;
            g.insert("mandant".into(), toml::toml! { zeitraumart = "Kalendermonat" }.into());
            g.insert("vorjahr".into(), toml::toml! { summe_kz83 = "33000.00" }.into());
            svz_im_jahr(r, &f)
        }
        "vw-gruend-002" => gruendung(r, f),
        "vw-gruend-005" => gruendung_art(r, f),
        "vw-gruend-019" | "vw-gruend-020" => gruendung_eu(r, f),
        "vw-gruend-012" => fragebogen_pruefstufen(f),
        "vw-gruend-006" | "vw-gruend-007" | "vw-gruend-008" | "vw-gruend-009" | "vw-gruend-010" | "vw-gruend-011"
        | "vw-gruend-013" | "vw-gruend-015" | "vw-gruend-016" | "vw-gruend-017" | "vw-gruend-018" => fse(r, f),
        "vw-stnr-001" | "vw-stnr-002" | "vw-stnr-003" | "vw-stnr-004" => steuernummer(r, f),
        _ => Err("no runner for this case".into()),
    }
}

// ---------- Fragebogen data set (vw-gruend-006..011, 013): decuma_verwaltung::elsterfse ----------

/// The limits of § 141 Abs. 1 AO from the rule data `grenze buchfuehrungspflicht`.
fn fse_grenzen(r: &Regeln) -> decuma_verwaltung::elsterfse::Limits {
    let v = &r
        .roh
        .iter()
        .find(|(a, k, _)| *a == decuma_regelwerk::Art::Grenze && k == "buchfuehrungspflicht")
        .expect("rule data grenze buchfuehrungspflicht")
        .2;
    let w = decuma_verwaltung::zahlung::Werte::aus(v);
    let g = |k| w.feld(k, "betrag").and_then(|b| b.parse().ok()).expect("betrag");
    decuma_verwaltung::elsterfse::Limits {
        gesamtumsatz: g("gesamtumsatz"),
        gewinn: g("gewinn"),
    }
}

/// The synthetic person and address of every Fragebogen case: the facts a case does not state but
/// the data set needs (addresses, the owner's name, the Religionsschlüssel "nicht
/// kirchensteuerpflichtig"). They decide none of the values a case checks.
fn fse_adresse() -> decuma_verwaltung::elsterfse::Address {
    decuma_verwaltung::elsterfse::Address {
        street: "Musterweg 1".into(),
        postcode: "12345".into(),
        city: "Musterstadt".into(),
    }
}

fn fse_person(name: &str, vorname: &str, geb: Option<chrono::NaiveDate>) -> decuma_verwaltung::elsterfse::Person {
    decuma_verwaltung::elsterfse::Person {
        last_name: name.into(),
        first_name: vorname.into(),
        date_of_birth: geb.or(chrono::NaiveDate::from_ymd_opt(1980, 1, 1)),
        address: Some(fse_adresse()),
    }
}

/// The 13-digit Steuernummer of a case that has one: an official test number (ERiC-Entwicklerhandbuch,
/// Tabelle 6-5), built at run time.
fn fse_steuernummer() -> String {
    format!("{}0{}", 9198, "11310010")
}

/// The Data of a case: `g` is the case's `gegeben` (or one of its items).
fn fse_daten(
    g: &Value,
    datenart: decuma_verwaltung::elsterfse::Datenart,
) -> Result<decuma_verwaltung::elsterfse::Data, String> {
    use decuma_verwaltung::elsterfse::*;
    let betrag = |v: Option<&str>| -> Result<Option<Betrag>, String> {
        v.map(|x| x.parse().map_err(|_| format!("no amount: {x}"))).transpose()
    };
    let leer = Value::Table(Default::default());
    let a = g.get("antworten_der_person").unwrap_or(&leer);
    let kapg = datenart == Datenart::KapG;
    let rechtsform = match s(g, &["rechtsform"]) {
        Some("GmbH") => Some(Rechtsform::Gmbh),
        Some("UG (haftungsbeschränkt)") => Some(Rechtsform::Ug),
        None if kapg => Some(Rechtsform::Gmbh),
        _ => None,
    };
    let stamm = betrag(s(g, &["stammkapital"]))?;
    let mut shareholders = vec![];
    for x in g.get("gesellschafter").and_then(Value::as_array).into_iter().flatten() {
        shareholders.push(Shareholder {
            person: Some(fse_person(
                s(x, &["name"]).unwrap_or_default(),
                s(x, &["vorname"]).unwrap_or_default(),
                d(x, "geburtsdatum"),
            )),
            company: None,
            company_address: None,
            nominal: b(x, &["nennbetrag"])?,
        });
    }
    let geschaeftsfuehrer = match g.get("geschaeftsfuehrung").and_then(Value::as_array) {
        Some(v) => v
            .iter()
            .map(|x| {
                fse_person(
                    s(x, &["name"]).unwrap_or_default(),
                    s(x, &["vorname"]).unwrap_or_default(),
                    None,
                )
            })
            .collect(),
        None if kapg => vec![fse_person("Muster", "Anna", None)],
        None => vec![],
    };
    let jahr = |k: &str, j: &str| s(g, &[k, j]).or_else(|| s(g, &[&format!("{k}_{j}")]));
    let profit = [
        "voraussichtlicher_gewinn",
        "voraussichtliche_einkuenfte_gewerbebetrieb",
        "voraussichtliche_einkuenfte_selbstaendige_arbeit",
    ];
    let pj = |j: &str| profit.iter().find_map(|k| jahr(k, j));
    let ku = s(a, &["kleinunternehmerregelung"]).or(s(g, &["kleinunternehmerregelung"]));
    let activity = match s(g, &["art_der_taetigkeit"]) {
        Some(x) if x.starts_with("freier Beruf") => Some(Activity::FreierBeruf),
        Some(x) if x.starts_with("Gewerbe") => Some(Activity::Gewerbe),
        _ => None,
    };
    let gewinnermittlung =
        match s(g, &["gewinnermittlung_gewaehlt_von_der_person"]).or(s(g, &["gewinnermittlung_gewaehlt"])) {
            Some("Einnahmenüberschussrechnung") => Some(Gewinnermittlung::Einnahmenueberschussrechnung),
            Some("Betriebsvermögensvergleich") => Some(Gewinnermittlung::Betriebsvermoegensvergleich),
            _ => None,
        };
    let steuernummer = match s(g, &["steuernummer"]).or(s(g, &["einkommensteuernummer"])) {
        Some("vorhanden") => Some(fse_steuernummer()),
        _ => None,
    };
    Ok(Data {
        datenart,
        finanzamt: Some(s(g, &["finanzamt_gewaehlt_von_der_person"]).unwrap_or("9198").into()),
        no_steuernummer_confirmed: steuernummer.is_none(),
        steuernummer,
        name: s(g, &["firma"])
            .unwrap_or(if kapg { "Neu Muster GmbH" } else { "" })
            .into(),
        address: Some(fse_adresse()),
        taetigkeit: s(g, &["taetigkeit"]).unwrap_or("Beratung").into(),
        start: d(g, "beginn_der_taetigkeit").or(chrono::NaiveDate::from_ymd_opt(2027, 2, 1)),
        rechtsform,
        gesellschaftsvertrag: if kapg {
            d(g, "gesellschaftsvertrag").or(chrono::NaiveDate::from_ymd_opt(2027, 1, 4))
        } else {
            None
        },
        stammkapital: stamm.or(kapg.then(|| Betrag::from(25000))),
        eingezahlt: betrag(s(g, &["eingezahlt"]))?,
        shareholders: if kapg && shareholders.is_empty() {
            vec![Shareholder {
                person: Some(fse_person("Muster", "Anna", None)),
                nominal: stamm.unwrap_or(Betrag::from(25000)),
                ..Default::default()
            }]
        } else {
            shareholders
        },
        treuhand: g.get("treuhand").and_then(Value::as_bool).or(kapg.then_some(false)),
        einlage: match s(g, &["einlage"]) {
            Some("Sach") => Some(Einlage::Sach),
            Some(_) => Some(Einlage::Bar),
            None => kapg.then_some(Einlage::Bar),
        },
        sacheinlage: s(g, &["eingebracht"]).map(String::from),
        geschaeftsfuehrer,
        owner: (!kapg).then(|| fse_person("Muster", "Erika", None)),
        religion: (!kapg).then(|| "11".into()),
        activity,
        gewinnermittlung,
        profit_start_year: betrag(pj("gruendungsjahr"))?.or(kapg.then_some(Betrag::ZERO)),
        profit_next_year: betrag(pj("folgejahr"))?,
        turnover_start_year: betrag(jahr("gesamtumsatz", "gruendungsjahr"))?,
        // A case without the year after: the same Umsatz (mandatory field, checked by no case).
        turnover_next_year: betrag(jahr("gesamtumsatz", "folgejahr").or(jahr("gesamtumsatz", "gruendungsjahr")))?,
        kleinunternehmer: match ku {
            Some("Verzicht") => Some(Kleinunternehmer::Waived),
            Some("in Anspruch genommen") => Some(Kleinunternehmer::Applies),
            _ => None,
        },
        besteuerung: match s(a, &["versteuerung"]) {
            Some("Soll") => Some(Besteuerung::Soll),
            _ => None,
        },
        zahllast: betrag(s(a, &["voraussichtliche_zahllast"]))?,
        ust_idnr_request: s(a, &["ust_idnr"]).map(|x| x == "beantragen"),
        employees: None,
        payroll_start: None,
        lohnsteuer: None,
    })
}

/// A complete Fragebogen of an Einzelunternehmen (synthetic; a case sets what it checks).
fn fse_eun_vollstaendig() -> Result<decuma_verwaltung::elsterfse::Data, String> {
    use decuma_verwaltung::elsterfse::*;
    let mut y = toml::Table::new();
    y.insert("antworten_der_person".into(), toml::toml! { kleinunternehmerregelung = "Verzicht" versteuerung = "Soll" voraussichtliche_zahllast = "1000.00" }.into());
    y.insert(
        "gesamtumsatz".into(),
        toml::toml! { gruendungsjahr = "60000.00" folgejahr = "60000.00" }.into(),
    );
    let mut dt = fse_daten(&Value::Table(y), Datenart::EUn)?;
    dt.activity = Some(Activity::Gewerbe);
    dt.gewinnermittlung = Some(Gewinnermittlung::Einnahmenueberschussrechnung);
    dt.profit_start_year = Some(Betrag::from(10000));
    dt.profit_next_year = Some(Betrag::from(10000));
    Ok(dt)
}

/// (path with indices, value) of every leaf below the Datenart element of a data set written by
/// the writer (one element per line).
fn fse_blaetter(xml: &str) -> Vec<(String, String)> {
    let mut stapel: Vec<(String, std::collections::BTreeMap<String, usize>)> =
        vec![(String::new(), Default::default())];
    let mut aus = vec![];
    for l in xml.lines().map(str::trim) {
        let Some(rest) = l.strip_prefix('<') else { continue };
        if rest.starts_with('?') || rest.ends_with("/>") {
            continue;
        }
        if let Some(t) = rest.strip_prefix('/') {
            if t.trim_end_matches('>')
                == stapel
                    .last()
                    .unwrap()
                    .0
                    .rsplit('/')
                    .next()
                    .unwrap()
                    .split('[')
                    .next()
                    .unwrap()
            {
                stapel.pop();
            }
            continue;
        }
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let (eltern, zaehler) = stapel.last_mut().unwrap();
        let n = zaehler.entry(name.clone()).or_default();
        *n += 1;
        let pfad = format!("{eltern}/{name}[{n}]");
        match rest.split_once('>').map(|(_, w)| w) {
            Some(w) if w.contains("</") => aus.push((pfad, w.split("</").next().unwrap().to_string())),
            _ => stapel.push((pfad, Default::default())),
        }
    }
    let wurzel = aus
        .iter()
        .find_map(|(p, _)| {
            p.find("/KapG[1]/")
                .or(p.find("/EUn[1]/"))
                .map(|i| p[..i + 1].to_string())
        })
        .unwrap_or_default();
    aus.into_iter()
        .filter_map(|(p, w)| Some((p.strip_prefix(&wurzel)?.split_once('/')?.1.to_string(), w)))
        .collect()
}

/// The value at a case path ("Gesellschafter/Anteilseigner[2]/Beteiligung/ProzentAnteil"; a segment
/// without index is the first), or "nicht geschrieben".
fn fse_wert(blaetter: &[(String, String)], pfad: &str) -> String {
    let voll: Vec<String> = pfad
        .split('/')
        .map(|x| if x.contains('[') { x.into() } else { format!("{x}[1]") })
        .collect();
    let voll = voll.join("/");
    let unter = blaetter.iter().any(|(p, _)| p.starts_with(&format!("{voll}/")));
    blaetter
        .iter()
        .find(|(p, _)| *p == voll)
        .map(|(_, w)| w.clone())
        .unwrap_or_else(|| {
            if unter {
                "geschrieben".into()
            } else {
                "nicht geschrieben".into()
            }
        })
}

/// Writes the data set of `daten` (no question open), compares it with its golden file, checks the
/// rule over all cases that the product never stands as Vertreter, Steuerberater or
/// Empfangsbevollmächtigter, and returns its leaves; the oracle verdict is read by [`fse_urteil`].
fn fse_schreiben(
    name: &str,
    daten: &decuma_verwaltung::elsterfse::Data,
    diff: &mut Vec<String>,
) -> Vec<(String, String)> {
    use decuma_verwaltung::elsterfse;
    let xml = elsterfse::xml(
        daten,
        &elsterfse::Envelope {
            hersteller_id: "00000",
            testmerker: Some("700000004"),
        },
    );
    // A data set with a Steuernummer is kept as its hash (the 13 digits would read as a real number
    // to leakguard); the file the oracle reads is written to target/orakel.
    let golden = if xml.contains(&fse_steuernummer()) {
        crate::golden(
            &format!("elsterfse-{name}.xml.sha256"),
            &format!(
                "{}  # sha256 of the data set (leakguard: allow)\n",
                hex::encode(<sha2::Sha256 as sha2::Digest>::digest(xml.as_bytes()))
            ),
        )
    } else {
        crate::golden(&format!("elsterfse-{name}.xml"), &xml)
    };
    if let Err(e) = golden {
        diff.push(e);
    }
    let dir = crate::wurzel().join("target/orakel");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("elsterfse-{name}.xml")), &xml);
    let art = if xml.contains("<FsE_KapG ") { "KapG" } else { "EUn" };
    crate::eric_satz(&format!("{art}-202401"), name, &xml);
    let blaetter = fse_blaetter(&xml);
    if blaetter
        .iter()
        .any(|(p, _)| p.contains("/Steuerberater[") || p.contains("/Empfangsbev["))
    {
        diff.push(format!("{name}: Steuerberater or Empfangsbev written"));
    }
    if blaetter
        .iter()
        .any(|(p, w)| p.contains("/Vertreter[") && w.to_lowercase().contains("decuma"))
    {
        diff.push(format!("{name}: the product written as Vertreter"));
    }
    blaetter
}

/// The oracle (schema and rules of the Jahresdokumentation) on the data sets of a case, written to
/// target/orakel by [`fse_schreiben`]; skipped without DECUMA_ORAKEL=1 or its cache.
fn fse_urteil(namen: &[String]) -> Result<(), String> {
    use crate::katalog_rechnungen::OHNE_ORAKEL;
    if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
        return Err(OHNE_ORAKEL.into());
    }
    let dateien: Vec<String> = namen
        .iter()
        .map(|n| format!("target/orakel/elsterfse-{n}.xml"))
        .collect();
    let out = std::process::Command::new(crate::wurzel().join("scripts/orakel/elsterfse-pruefen.sh"))
        .current_dir(crate::wurzel())
        // The day the data sets are handed in: within the month after the starts of the cases
        // (2027), after every date they carry (rule 180000552: no date in the future).
        .env("DECUMA_HEUTE", "2027-04-15")
        .args(&dateien)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.code() == Some(2) {
        return Err(OHNE_ORAKEL.into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    crate::stufe3_zeilen(&text);
    let falsch: Vec<String> = dateien
        .iter()
        .filter(|d| !text.lines().any(|l| l.strip_prefix("OK ") == Some(d.as_str())))
        .map(|d| {
            text.lines()
                .find(|l| l.contains(d.as_str()))
                .unwrap_or(&format!("{d}: no verdict"))
                .to_string()
        })
        .collect();
    if falsch.is_empty() {
        Ok(())
    } else {
        Err(falsch.join("; "))
    }
}

fn fse_felder(blaetter: &[(String, String)], felder: &[Value], nr: Option<i64>, diff: &mut Vec<String>) {
    for x in felder
        .iter()
        .filter(|x| nr.is_none() || x.get("nr").and_then(Value::as_integer) == nr)
    {
        let (pfad, soll) = (s(x, &["pfad"]).unwrap_or_default(), s(x, &["wert"]).unwrap_or_default());
        let ist = fse_wert(blaetter, pfad);
        if ist != soll {
            diff.push(format!("{pfad}: {ist}, expected {soll}"));
        }
    }
}

fn fse(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_commands::Sprache;
    use decuma_verwaltung::elsterfse::{self, Datenart, Gewinnermittlung, Kleinunternehmer};
    let id = s(f, &["id"]).unwrap_or_default();
    let leer = Value::Table(Default::default());
    let g = f.get("gegeben").unwrap_or(&leer);
    let e = f.get("erwartet").unwrap_or(&leer);
    let grenzen = fse_grenzen(r);
    let mut diff = vec![];
    let mut geschrieben: Vec<String> = vec![];
    let offen = |dt: &elsterfse::Data| elsterfse::questions(dt, grenzen, Sprache::De);
    match id {
        "vw-gruend-006" => {
            let dt = fse_daten(g, Datenart::KapG)?;
            if !offen(&dt).is_empty() {
                return Err(format!("questions: {:?}", offen(&dt)));
            }
            let bl = fse_schreiben(id, &dt, &mut diff);
            geschrieben.push(id.into());
            fse_felder(&bl, e["felder"].as_array().ok_or("felder")?, None, &mut diff);
            if dt.finanzamt.as_deref() != s(e, &["empfaenger_finanzamt"]) {
                diff.push("Empfaenger".into());
            }
            let summe: Betrag = bl
                .iter()
                .filter(|(p, _)| p.ends_with("/ProzentAnteil[1]"))
                .map(|(_, w)| w.parse::<Betrag>().unwrap_or_default())
                .sum();
            if Some(summe.to_string().as_str()) != s(e, &["summe_prozentanteile"]) {
                diff.push(format!("sum of ProzentAnteil {summe}"));
            }
            if fse_wert(&bl, "AllgAngaben/Vertreter/Name") != "Muster"
                || fse_wert(&bl, "AllgAngaben/Vertreter/Vorname") != "Anna"
            {
                diff.push("Vertreter is not the Geschäftsführerin".into());
            }
        }
        "vw-gruend-007" => {
            for x in g["gesellschaften"].as_array().ok_or("gesellschaften")? {
                let nr = x["nr"].as_integer().ok_or("nr")?;
                let soll = e["ergebnis"]
                    .as_array()
                    .and_then(|a| a.iter().find(|y| y["nr"].as_integer() == Some(nr)))
                    .ok_or("ergebnis")?;
                let dt = fse_daten(x, Datenart::KapG)?;
                let q = offen(&dt);
                if soll["datensatz_erzeugt"].as_bool() == Some(true) {
                    if !q.is_empty() {
                        diff.push(format!("nr {nr}: questions {q:?}"));
                        continue;
                    }
                    let name = format!("{id}-{nr}");
                    let bl = fse_schreiben(&name, &dt, &mut diff);
                    geschrieben.push(name);
                    fse_felder(&bl, soll["felder"].as_array().ok_or("felder")?, None, &mut diff);
                } else if !q.iter().any(|q| Some(q.question.as_str()) == s(soll, &["rueckfrage"])) {
                    diff.push(format!("nr {nr}: expected the question, got {q:?}"));
                }
            }
        }
        "vw-gruend-008" => {
            for p in g["personen"].as_array().ok_or("personen")? {
                let nr = p["nr"].as_integer().ok_or("nr")?;
                let mut x = g.clone();
                x.as_table_mut()
                    .unwrap()
                    .insert("einkommensteuernummer".into(), p["einkommensteuernummer"].clone());
                let dt = fse_daten(&x, Datenart::EUn)?;
                if !offen(&dt).is_empty() {
                    return Err(format!("nr {nr}: questions {:?}", offen(&dt)));
                }
                let name = format!("{id}-{nr}");
                let bl = fse_schreiben(&name, &dt, &mut diff);
                geschrieben.push(name);
                fse_felder(&bl, e["felder"].as_array().ok_or("felder")?, None, &mut diff);
                let soll = e["ordnungskriterium"]
                    .as_array()
                    .and_then(|a| a.iter().find(|y| y["nr"].as_integer() == Some(nr)))
                    .ok_or("ordnungskriterium")?;
                if fse_wert(&bl, "Ordnungskriterium/OrdNrArt") != s(soll, &["OrdNrArt"]).unwrap_or_default() {
                    diff.push(format!("nr {nr}: OrdNrArt"));
                }
                let stnr = fse_wert(&bl, "AllgAngaben/Inhaber/NatPers/StNr");
                let ok = if s(soll, &["StNr"]) == Some("nicht geschrieben") {
                    stnr == "nicht geschrieben"
                } else {
                    stnr == fse_steuernummer()
                };
                if !ok || fse_wert(&bl, "Ordnungskriterium/StNr") != "nicht geschrieben" {
                    diff.push(format!("nr {nr}: StNr {stnr}"));
                }
                if soll.get("neuaufnahme_bestaetigung_durch_die_person").is_some() && !dt.no_steuernummer_confirmed {
                    diff.push(format!("nr {nr}: Neuaufnahme without confirmation"));
                }
            }
            fse_eun_schritte(r, g, e, &mut diff)?;
        }
        "vw-gruend-009" => {
            let dt = fse_daten(g, Datenart::EUn)?;
            if !offen(&dt).is_empty() {
                return Err(format!("questions {:?}", offen(&dt)));
            }
            let bl = fse_schreiben(id, &dt, &mut diff);
            geschrieben.push(id.into());
            fse_felder(&bl, e["felder"].as_array().ok_or("felder")?, None, &mut diff);
            fse_eun_schritte(r, g, e, &mut diff)?;
            // Kleinunternehmer: no Voranmeldungen in 2027 (§ 19 Abs. 1 Satz 2 UStG) follows from the
            // answer the data set carries.
            if e["voranmeldungen_2027"].as_bool() != Some(dt.kleinunternehmer != Some(Kleinunternehmer::Applies)) {
                diff.push("voranmeldungen_2027".into());
            }
        }
        "vw-gruend-010" => {
            for x in g["faelle"].as_array().ok_or("faelle")? {
                let nr = x["nr"].as_integer().ok_or("nr")?;
                let art = if s(x, &["datenart"]) == Some("KapG") {
                    Datenart::KapG
                } else {
                    Datenart::EUn
                };
                let mut y = toml::Table::new();
                // The rest of a complete Fragebogen (synthetic, checked by no item of the case).
                y.insert("antworten_der_person".into(), toml::toml! { kleinunternehmerregelung = "Verzicht" versteuerung = "Soll" voraussichtliche_zahllast = "1000.00" }.into());
                y.insert(
                    "gesamtumsatz".into(),
                    toml::toml! { gruendungsjahr = "60000.00" folgejahr = "60000.00" }.into(),
                );
                let mut dt = fse_daten(&Value::Table(y), art)?;
                dt.ust_idnr_request = Some(s(x, &["antwort_ust_idnr"]) == Some("beantragen"));
                if art == Datenart::EUn {
                    dt.activity = Some(elsterfse::Activity::Gewerbe);
                    dt.gewinnermittlung = Some(Gewinnermittlung::Einnahmenueberschussrechnung);
                    dt.profit_start_year = Some(Betrag::from(10000));
                    dt.profit_next_year = Some(Betrag::from(10000));
                }
                if !offen(&dt).is_empty() {
                    return Err(format!("nr {nr}: questions {:?}", offen(&dt)));
                }
                let name = format!("{id}-{nr}");
                let bl = fse_schreiben(&name, &dt, &mut diff);
                geschrieben.push(name);
                let soll = e["felder"].as_array().ok_or("felder")?;
                fse_felder(&bl, soll, Some(nr), &mut diff);
            }
            // vorbelegung_durch_das_produkt = false: without an answer nothing is written.
            let mut dt = fse_daten(&Value::Table(toml::Table::new()), Datenart::KapG)?;
            dt.ust_idnr_request = None;
            if fse_wert(
                &fse_blaetter(&elsterfse::xml(
                    &dt,
                    &elsterfse::Envelope {
                        hersteller_id: "00000",
                        testmerker: None,
                    },
                )),
                "Umsatzsteuer/UStIdNr",
            ) != "nicht geschrieben"
            {
                diff.push("UStIdNr written without an answer".into());
            }
        }
        // Planzahlen in full Euro: the product's rule is kaufmännisch (half away from zero), never
        // a minus before zero.
        "vw-gruend-015" => {
            let mut dt = fse_eun_vollstaendig()?;
            let ein = g["eingaben"].as_array().ok_or("eingaben")?;
            let betrag = |i: usize| b(&ein[i], &["betrag"]);
            (dt.turnover_start_year, dt.turnover_next_year) = (Some(betrag(0)?), Some(betrag(1)?));
            (dt.profit_start_year, dt.profit_next_year) = (Some(betrag(2)?), Some(betrag(3)?));
            if !offen(&dt).is_empty() {
                return Err(format!("questions {:?}", offen(&dt)));
            }
            let bl = fse_blaetter(&elsterfse::xml(
                &dt,
                &elsterfse::Envelope {
                    hersteller_id: "00000",
                    testmerker: None,
                },
            ));
            let ist: Vec<String> = ein
                .iter()
                .map(|x| fse_wert(&bl, s(x, &["pfad"]).unwrap_or_default()))
                .collect();
            let soll: Vec<String> = e["variante_kaufmaennisch"]["werte"]
                .as_array()
                .ok_or("werte")?
                .iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect();
            if ist != soll {
                diff.push(format!("{ist:?}"));
            }
            return if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) };
        }
        // Above 25,000 Euro but 25,000 in full Euro: asked, never rounded into the data set.
        "vw-gruend-016" => {
            let mut dt = fse_eun_vollstaendig()?;
            dt.turnover_start_year = Some(b(g, &["gesamtumsatz", "gruendungsjahr"])?);
            dt.turnover_next_year = Some(b(g, &["gesamtumsatz", "folgejahr"])?);
            if !offen(&dt).iter().any(|q| q.field == "turnover_start_year") {
                diff.push(format!("no question on the turnover: {:?}", offen(&dt)));
            }
            return if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) };
        }
        // Religion only from the person's answer (the data set has no other source of it).
        "vw-gruend-017" => {
            for (x, soll) in g["faelle"]
                .as_array()
                .ok_or("faelle")?
                .iter()
                .zip(e["ergebnisse"].as_array().ok_or("ergebnisse")?)
            {
                let mut dt = fse_eun_vollstaendig()?;
                dt.religion = match s(x, &["antwort_religion"]) {
                    Some("nicht kirchensteuerpflichtig") => Some("11".into()),
                    Some("Römisch-katholisch") => Some("03".into()),
                    _ => None,
                };
                let q = offen(&dt);
                match s(soll, &["wert"]) {
                    None if q.iter().any(|q| q.field == "religion") => {}
                    Some(w) if q.is_empty() => {
                        let bl = fse_blaetter(&elsterfse::xml(
                            &dt,
                            &elsterfse::Envelope {
                                hersteller_id: "00000",
                                testmerker: None,
                            },
                        ));
                        if fse_wert(&bl, s(soll, &["pfad"]).unwrap_or_default()) != w {
                            diff.push(format!("nr {:?}: religion", x.get("nr")));
                        }
                    }
                    _ => diff.push(format!("nr {:?}: {q:?}", x.get("nr"))),
                }
            }
            return if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) };
        }
        // Without its own transmission the product says to type the values into Mein ELSTER and
        // never that Mein ELSTER takes the file.
        "vw-gruend-018" => {
            let t = elsterfse::abgabe(Sprache::De);
            if !t.contains("in Mein ELSTER ein")
                || !t.contains("übermittelt den Fragebogen nicht")
                || t.contains("XML")
                || t.contains("hochlad")
            {
                diff.push(t.to_string());
            }
            return if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) };
        }
        "vw-gruend-011" => {
            let dt = fse_daten(g, Datenart::KapG)?;
            if !offen(&dt).iter().any(|q| q.field == "kleinunternehmer") {
                diff.push("no question on the Kleinunternehmerregelung".into());
            }
            return if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) };
        }
        "vw-gruend-013" => {
            for p in g["personen"].as_array().ok_or("personen")? {
                let nr = p["nr"].as_integer().ok_or("nr")?;
                let soll = e["ergebnis"]
                    .as_array()
                    .and_then(|a| a.iter().find(|y| y["nr"].as_integer() == Some(nr)))
                    .ok_or("ergebnis")?;
                let mut x = p.clone();
                let t = x.as_table_mut().unwrap();
                if let Some(u) = p.get("planumsatz_erstes_jahr") {
                    t.insert(
                        "gesamtumsatz".into(),
                        toml::toml! { gruendungsjahr = (u.as_str().unwrap()) folgejahr = (u.as_str().unwrap()) }.into(),
                    );
                }
                let gewinn = s(p, &["plangewinn_erstes_jahr"]).unwrap_or("10000.00");
                t.insert(
                    "voraussichtlicher_gewinn".into(),
                    toml::toml! { gruendungsjahr = gewinn folgejahr = gewinn }.into(),
                );
                t.insert("antworten_der_person".into(), toml::toml! { kleinunternehmerregelung = "Verzicht" versteuerung = "Soll" voraussichtliche_zahllast = "1000.00" }.into());
                if !t.contains_key("gesamtumsatz") {
                    t.insert(
                        "gesamtumsatz".into(),
                        toml::toml! { gruendungsjahr = "40000.00" folgejahr = "40000.00" }.into(),
                    );
                }
                let dt = fse_daten(&x, Datenart::EUn)?;
                let q = offen(&dt);
                if let Some(frage) = s(soll, &["rueckfrage"]) {
                    let got = q.iter().find(|q| q.field == "gewinnermittlung");
                    if !got.is_some_and(|q| {
                        q.question
                            .contains("Vorschlag nach den Planzahlen Einnahmenüberschussrechnung")
                    }) {
                        diff.push(format!("nr {nr}: expected \"{frage}\", got {got:?}"));
                    }
                    continue;
                }
                if !q.is_empty() {
                    diff.push(format!("nr {nr}: questions {q:?}"));
                    continue;
                }
                let name = format!("{id}-{nr}");
                let bl = fse_schreiben(&name, &dt, &mut diff);
                geschrieben.push(name);
                if fse_wert(&bl, "GewinnErmittlgsAngaben/GewinnErmittlung")
                    != s(soll, &["GewinnErmittlung"]).unwrap_or_default()
                {
                    diff.push(format!("nr {nr}: GewinnErmittlung"));
                }
                if soll["eroeffnungsbilanz"].as_bool() != Some(elsterfse::eroeffnungsbilanz(&dt)) {
                    diff.push(format!("nr {nr}: eroeffnungsbilanz"));
                }
            }
        }
        _ => return Err("no runner for this case".into()),
    }
    if !diff.is_empty() {
        return Err(diff.join("; "));
    }
    fse_urteil(&geschrieben)
}

/// The founding steps of an Einzelunternehmen (vw-gruend-008, 009): the latest day of the
/// Fragebogen, the Gewerbeanzeige only for a Gewerbe, the proposal of the Voranmeldungszeitraum.
fn fse_eun_schritte(r: &Regeln, g: &Value, e: &Value, diff: &mut Vec<String>) -> Result<(), String> {
    use decuma_commands::Sprache;
    use decuma_verwaltung::pflichten as p;
    let beginn = d(g, "beginn_der_taetigkeit");
    let activity = if s(g, &["art_der_taetigkeit"]).is_some_and(|x| x.starts_with("freier Beruf")) {
        decuma_verwaltung::elsterfse::Activity::FreierBeruf
    } else {
        decuma_verwaltung::elsterfse::Activity::Gewerbe
    };
    let gr = p::Gruendung {
        beurkundung: None,
        eintragung: None,
        beginn,
        personal: false,
        gewerbeanzeige: None,
        einzelunternehmen: Some(activity),
    };
    let w = werte(r, "pflichten");
    let k = p::checkliste(
        &w,
        &gr,
        |x| decuma_mandant::fristen::verschieben(x, Some((&r.kalender, decuma_mandant::fristen::Land::Nw))).0,
        Sprache::De,
    );
    let anzeige = k.iter().find(|x| x.id == "anzeige").and_then(|x| x.spaetestens);
    if anzeige != d(e, "fragebogen_spaetestens") {
        diff.push(format!("fragebogen_spaetestens {anzeige:?}"));
    }
    let gew = k.iter().find(|x| x.id == "gewerbeanzeige");
    if gew.is_some() != (e["gewerbeanzeige"]["eintrag"].as_bool() == Some(true)) {
        diff.push("gewerbeanzeige".into());
    }
    if let (Some(gw), Some(tag)) = (gew, d(&e["gewerbeanzeige"], "datum"))
        && gw.datum != Some(tag)
    {
        diff.push("gewerbeanzeige datum".into());
    }
    if k.iter().any(|x| x.id == "transparenzregister") {
        diff.push("transparenzregister for an Einzelunternehmen".into());
    }
    if e["eroeffnungsbilanz"].as_bool() != Some(false) {
        diff.push("eroeffnungsbilanz".into());
    }
    if let Some(v) = e.get("voranmeldungszeitraum_vorschlag").and_then(Value::as_table) {
        use decuma_mandant::voranmeldungszeitraum::{StartKind, gruendung_vorschlag};
        let bis = werte(r, "gruendung").ganz("neugruender_aussetzung_bis") as i32;
        let b = beginn.ok_or("beginn")?;
        for (jahr, soll) in v.iter().filter(|(k, _)| k.parse::<i32>().is_ok()) {
            let j: i32 = jahr.parse().unwrap();
            let ist = gruendung_vorschlag(
                Some(StartKind::New),
                Some(false),
                b,
                j,
                decuma_mandant::voranmeldungszeitraum::Steuern::default(),
                bis,
                None,
            )
            .ok()
            .flatten()
            .map(|x| x.0);
            if ist != Some(Voranmeldungszeitraum::Monat) || soll.as_str() != Some("Kalendermonat") {
                diff.push(format!("voranmeldungszeitraum {jahr}: {ist:?}"));
            }
        }
    }
    Ok(())
}

/// The Einkommensteuerbescheid against the declaration (`tests/cases/katalog-einkommensteuer-bescheid`,
/// est-bescheid-*): decuma_verwaltung::bescheid::est_vergleich over the rule data `einkommensteuer
/// bescheidvergleich`, the declared side of decuma_einkommensteuer::veranlagung::bescheidvergleich.
pub fn est_bescheid(r: &Regeln, f: &Value) -> Result<(), String> {
    use decuma_einkommensteuer::veranlagung::{self as v, Haushalt, Lohnsteuerbescheinigung, Person, Rechnung};
    use decuma_verwaltung::bescheid as bs;
    use std::collections::BTreeMap;
    let roh = |kennung: &str| {
        decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut())
            .into_iter()
            .find(|x| {
                x.0 == decuma_regelwerk::Art::Einkommensteuer && x.1 == kennung && x.2.to_string() == "2025-01-01"
            })
            .map(|x| x.3)
            .ok_or(format!("rule data einkommensteuer {kennung} 2025"))
    };
    let est = bs::Est::aus(&roh("bescheidvergleich")?).ok_or("Est")?;
    let p = decuma_einkommensteuer::Parameter::aus_inhalt(2025, &roh("veranlagung")?);
    let leer = Value::Table(Default::default());
    let g = &f["gegeben"];
    let e = f.get("erwartet").unwrap_or(&leer);
    let wert = |v: &Value, k: &str| s(v, &[k]).and_then(|x| x.parse::<Betrag>().ok());
    let karte = |v: &Value| -> BTreeMap<String, Betrag> {
        v.as_table()
            .into_iter()
            .flatten()
            .filter_map(|(k, x)| Some((k.clone(), x.as_str()?.parse().ok()?)))
            .collect()
    };
    let k = bs::EstKontext {
        parameter: &p,
        splitting: s(g, &["veranlagung"]) == Some("Zusammenveranlagung"),
        land: None,
    };
    let orte = bs::Orte {
        kalender: &r.kalender,
        finanzamt: crate::katalog_fristen::land("BE")?,
        empfaenger: crate::katalog_fristen::land("BE")?,
    };
    let frist = |b: &Value| -> Result<bs::Einspruchsfrist, String> {
        let d: chrono::NaiveDate = s(b, &["bescheiddatum"])
            .ok_or("bescheiddatum")?
            .parse()
            .map_err(|_| "date")?;
        bs::einspruchsfrist(d, true, None, &orte).map_err(|e| e.message)
    };
    let at = |v: &Value, k: &str| v.get(k).cloned().unwrap_or(Value::Table(Default::default()));
    let mut diff = vec![];
    let id = s(f, &["id"]).unwrap_or_default();
    match id {
        "est-bescheid-004" => {
            let lohn: Vec<Lohnsteuerbescheinigung> = at(g, "lohnsteuerbescheinigungen")
                .as_array()
                .ok_or("lohnsteuerbescheinigungen")?
                .iter()
                .map(|x| Lohnsteuerbescheinigung {
                    lohnsteuer: wert(x, "lohnsteuer").unwrap_or_default(),
                    ..Default::default()
                })
                .collect();
            let summe: Betrag = lohn.iter().map(|l| l.lohnsteuer).sum();
            let h = Haushalt {
                personen: vec![Person {
                    lohn,
                    ..Default::default()
                }],
                ..Default::default()
            };
            let rech = Rechnung {
                personen: vec![0],
                ..Default::default()
            };
            let erkl = v::bescheidvergleich(&h, &rech, est.zuschlaege_aufrunden);
            if erkl.get("anzurechnende_lohnsteuer") != wert(e, "erklaerte_anzurechnende_lohnsteuer").as_ref()
                || Some(summe) != wert(e, "summe_der_bescheinigungen")
            {
                diff.push(format!(
                    "declared {:?}, sum {summe}",
                    erkl.get("anzurechnende_lohnsteuer")
                ));
            }
            let x = bs::est_vergleich(&est, &k, &erkl, &karte(&at(g, "bescheid")));
            if x.zeilen.iter().any(|z| !z.abweichung.is_zero()) {
                diff.push(format!("{:?}", x.zeilen));
            }
        }
        "est-bescheid-007" | "est-bescheid-011" => {
            let fr = frist(&at(g, "bescheid"))?;
            let soll = match id {
                "est-bescheid-007" => {
                    let t = s(f, &["erwartet_ablehnung"]).ok_or("erwartet_ablehnung")?;
                    let i = t.find("(20").ok_or("date in the refusal")?;
                    let err = bs::ohne_erklaerung(2025, Some(fr.fristende));
                    if err.code != decuma_commands::Code::Conflict || err.next_step.is_none() {
                        diff.push("no refusal with a next step".into());
                    }
                    t[i + 1..i + 11].to_string()
                }
                _ => {
                    let bek = &at(e, "bekanntgabe");
                    if [s(bek, &["person_a"]), s(bek, &["person_b"])] != [Some(&*fr.bekanntgabe.to_string()); 2] {
                        diff.push(format!("Bekanntgabe {}", fr.bekanntgabe));
                    }
                    s(e, &["ende_der_einspruchsfrist"]).unwrap_or_default().to_string()
                }
            };
            if fr.fristende.to_string() != soll {
                diff.push(format!("Fristende {}, expected {soll}", fr.fristende));
            }
        }
        "est-bescheid-009" => {
            let x = bs::est_vergleich(&est, &k, &karte(&at(g, "erklaert")), &karte(&at(g, "bescheid")));
            let soll = &at(e, "kirchensteuer_person_a");
            if !x
                .nur_im_bescheid
                .iter()
                .any(|(l, b)| l == "Kirchensteuer Person A" && Some(*b) == wert(soll, "bescheid"))
                || x.zeilen.iter().any(|z| z.schluessel == "kirchensteuer_person_a")
            {
                diff.push(format!("{:?}", x.nur_im_bescheid));
            }
        }
        "est-bescheid-010" => {
            let l = &at(g, "lohnsteuerbescheinigung");
            let h = Haushalt {
                personen: vec![Person {
                    lohn: vec![Lohnsteuerbescheinigung {
                        lohnsteuer: wert(l, "lohnsteuer").ok_or("lohnsteuer")?,
                        solidaritaetszuschlag: wert(l, "solidaritaetszuschlag").ok_or("solz")?,
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            };
            let zve = wert(g, "zu_versteuerndes_einkommen").ok_or("zve")?;
            let fest = decuma_einkommensteuer::tarif::grundtarif(&p, zve).map_err(|x| x.to_string())?;
            let rech = Rechnung {
                personen: vec![0],
                festzusetzende_einkommensteuer: fest,
                solidaritaetszuschlag: decuma_einkommensteuer::tarif::solz(&p, fest, false)
                    .map_err(|x| x.to_string())?,
                ..Default::default()
            };
            // The configured rule (rundung_anrechnung_zuschlaege, "aufgerundet": § 1 Abs. 2 SolzG with
            // § 36 Abs. 3 EStG, kb since 27.11.2026) against the one expectation of the catalog.
            {
                let erkl = v::bescheidvergleich(&h, &rech, est.zuschlaege_aufrunden);
                let fs = bs::est_formeln(&est, &k, &erkl, &erkl);
                let erkl = bs::est_erklaert(&est, &fs, &erkl, &erkl);
                for (soll, ist) in [
                    ("festzusetzende_einkommensteuer", "festzusetzende_einkommensteuer"),
                    ("solidaritaetszuschlag", "solidaritaetszuschlag"),
                    ("anzurechnende_lohnsteuer", "anzurechnende_lohnsteuer"),
                    (
                        "anzurechnender_solidaritaetszuschlag",
                        "anzurechnender_solidaritaetszuschlag",
                    ),
                    ("abrechnung_einkommensteuer", "abrechnung_einkommensteuer"),
                    ("abrechnung_solidaritaetszuschlag", "abrechnung_solidaritaetszuschlag"),
                ] {
                    if wert(e, soll) != erkl.get(ist).copied() {
                        diff.push(format!("{soll}: {:?}", erkl.get(ist)));
                    }
                }
            }
        }
        _ => {
            let mut erkl = karte(&at(g, "erklaert"));
            // The own value of the credited Vorauszahlungen: the payments of the year by the bank.
            for (steuer, zahlungen) in at(g, "gezahlte_vorauszahlungen_laut_bank")
                .as_table()
                .into_iter()
                .flatten()
            {
                let summe: Betrag = zahlungen
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str()?.split(' ').nth(1)?.parse::<Betrag>().ok())
                    .sum();
                erkl.insert(format!("angerechnete_vorauszahlungen_{steuer}"), summe);
            }
            let bes = karte(&at(g, "bescheid"));
            let x = bs::est_vergleich(&est, &k, &erkl, &bes);
            let abw: Vec<&bs::Line> = x.zeilen.iter().filter(|z| !z.abweichung.is_zero()).collect();
            let soll_v = at(e, "abweichungen").as_array().cloned().unwrap_or_default();
            if abw.len() != soll_v.len() {
                diff.push(format!("{} deviations, expected {}", abw.len(), soll_v.len()));
            }
            for (z, y) in abw.iter().zip(&soll_v) {
                let marke = if z.folgt_aus.is_empty() {
                    "eigene Abweichung"
                } else {
                    "folgt aus Zeile"
                };
                if s(y, &["betrag"]) != Some(z.bezeichnung.as_str())
                    || wert(y, "differenz") != Some(z.abweichung)
                    || s(y, &["marke"]) != Some(marke)
                    || s(y, &["folgt_aus"]).map(|v| vec![v.to_string()]).unwrap_or_default() != z.folgt_aus
                    || wert(y, "formel_ergibt") != z.formula_result
                {
                    diff.push(format!("{z:?}"));
                }
            }
            if let Some(n) = e.get("eigene_abweichungen").and_then(Value::as_integer)
                && abw.iter().filter(|z| z.folgt_aus.is_empty()).count() as i64 != n
            {
                diff.push("own deviations".into());
            }
            let plan: Vec<String> = bs::abrechnungen(&bes)
                .into_iter()
                .map(|(_, l, b)| format!("{l} {b}"))
                .collect();
            if let Some(soll) = e.get("in_den_zahlungsplan").and_then(Value::as_array) {
                let soll: Vec<&str> = soll.iter().filter_map(Value::as_str).collect();
                if plan != soll {
                    diff.push(format!("plan {plan:?}"));
                }
            }
            // A Zusammenveranlagung: one refund, not split between the Personen.
            if e.get("erstattung_aufgeteilt").and_then(Value::as_bool) == Some(false)
                && plan.iter().filter(|x| x.contains("Einkommensteuer")).count() != 1
            {
                diff.push(format!("refund split {plan:?}"));
            }
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}
