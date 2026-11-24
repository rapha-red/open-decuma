//! Runner of the ported Fristen catalog (`tests/cases/katalog-fristen`) and of the ported catalog
//! of Offene Posten (`tests/cases/katalog-offene-posten`). Only the rules the product has are run:
//! the Voranmeldung (filing and payment), the bare shift of § 108 Abs. 3 AO and the holiday data;
//! the Ist share of a payment. Every other case is listed with our derivation in the catalog's
//! `abweichungen.toml` ("no rule in the product"), never counted as passed.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use decuma_commands::Sprache;
use decuma_mandant::fristen::{self, Feiertagspruefung, Kalender, Land};
use toml::Value;

use crate::regeln::Regeln;

pub struct Ergebnis {
    pub n: usize,
    pub bestanden: usize,
    pub abweichend: Vec<String>,
    /// Disagreements because the product has no rule or input for the case.
    pub nicht_abbildbar: usize,
    /// Cases whose oracle did not run (no `DECUMA_ORAKEL=1`).
    pub uebersprungen: usize,
    pub fehler: Vec<String>,
    /// Coverage items of passing cases (the payroll rule data a case read).
    pub gedeckt: BTreeMap<String, Vec<String>>,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn tag(v: &Value, k: &str) -> Option<NaiveDate> {
    s(v, k).and_then(|x| x.parse().ok())
}

fn land(x: &str) -> Result<Land, String> {
    serde_json::from_value(serde_json::Value::String(x.into())).map_err(|e| format!("land {x}: {e}"))
}

fn ohne(k: &Kalender, name: &str) -> Kalender {
    Kalender {
        ab: k.ab,
        bis: k.bis,
        eintraege: k
            .eintraege
            .iter()
            .map(|e| fristen::Eintrag {
                schluessel: e.schluessel.clone(),
                name: e.name.clone(),
                tage: e
                    .tage
                    .iter()
                    .filter(|t| t.name != name)
                    .map(|t| fristen::Tag {
                        datum: t.datum,
                        name: t.name.clone(),
                    })
                    .collect(),
                ..Default::default()
            })
            .collect(),
    }
}

/// The Frist of the Voranmeldung for one period and Land.
fn voranmeldung(r: &Regeln, z: &str, land: Land, dfv: bool) -> Result<fristen::Frist, String> {
    let z = crate::ustva::zeitraum(z)?;
    fristen::berechnen(
        fristen::UMSATZSTEUER_VORANMELDUNG,
        z,
        &r.frist,
        std::slice::from_ref(&r.kalender),
        Some(land),
        dfv,
        r.kalender.ab,
        Sprache::De,
    )
    .map_err(|e| e.message)
}

fn fristen_fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let g = f.get("gegeben").ok_or("gegeben")?;
    let e = f.get("erwartet");
    let offen = s(f, "erwartet_status") == Some("nicht_berechenbar");
    let regel = s(g, "regel").unwrap_or_default();
    // A Dauerfristverlängerung whose status is not proven counts as none (the master data are unset).
    let dfv = g
        .get("dauerfristverlaengerung")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let datum = |e: Option<&Value>| e.and_then(|e| tag(e, "datum"));
    // A key of the expectation the runner does not compare must not pass silently.
    let bekannt = [
        "datum",
        "kennzeichnung",
        "daten",
        "beispiel",
        "gilt",
        "karfreitag",
        "ostermontag",
        "christi_himmelfahrt",
        "pfingstmontag",
        "fronleichnam",
        "uhrzeit",
    ];
    if let Some(k) = e
        .and_then(Value::as_table)
        .and_then(|t| t.keys().find(|k| !bekannt.contains(&k.as_str())))
    {
        return Err(match k.as_str() {
            "moeglicher_spaeterer_tag" => format!(
                "the engine shows the earlier day but does not name {} as a possible later day",
                e.and_then(|e| s(e, k)).unwrap_or_default()
            ),
            _ => format!("not expressible: the product gives no \"{k}\""),
        });
    }
    match regel {
        "Voranmeldung, Abgabe" | "Voranmeldung, Zahlung" => {
            let zahlung = regel.ends_with("Zahlung");
            if let (Some(zs), Some(ls)) = (g.get("zeitraeume"), g.get("laender")) {
                let daten = e
                    .and_then(|e| e.get("daten"))
                    .and_then(Value::as_array)
                    .ok_or("daten")?;
                for (z, d) in zs.as_array().unwrap().iter().zip(daten) {
                    for l in ls.as_array().unwrap() {
                        let fr = voranmeldung(r, z.as_str().unwrap(), land(l.as_str().unwrap())?, dfv)?;
                        if fr.abgabe_bis.to_string() != d.as_str().unwrap() {
                            return Err(format!("{z} {l}: {} instead of {d}", fr.abgabe_bis));
                        }
                    }
                }
                return Ok(());
            }
            let fr = voranmeldung(
                r,
                s(g, "zeitraum").ok_or("zeitraum")?,
                land(s(g, "land").ok_or("land")?)?,
                dfv,
            )?;
            let ist = if zahlung {
                fr.zahlung_bis.unwrap_or(fr.abgabe_bis)
            } else {
                fr.abgabe_bis
            };
            if offen {
                return Err(format!("open in the source; the engine shows {ist}"));
            }
            if Some(ist) != datum(e) {
                return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
            }
            match e.and_then(|e| s(e, "kennzeichnung")) {
                None => Ok(()),
                Some("ohne Feiertagsprüfung") if fr.feiertagspruefung == Feiertagspruefung::OhneFeiertagspruefung => {
                    Ok(())
                }
                Some(k) => Err(format!(
                    "mark \"{k}\" expected, the engine shows {:?}",
                    fr.feiertagspruefung
                )),
            }
        }
        "Fristende einer Erklärungsfrist" => {
            if let Some(b) = g.get("beispiel") {
                let l = land(s(b, "land").ok_or("land")?)?;
                let roh = tag(b, "fristende").ok_or("fristende")?;
                let weg = ohne(&r.kalender, s(b, "entfernter_feiertag").ok_or("entfernter_feiertag")?);
                let mit = fristen::verschieben(roh, Some((&r.kalender, l))).0;
                let ohne = fristen::verschieben(roh, Some((&weg, l))).0;
                let soll = e.and_then(|e| e.get("beispiel")).ok_or("beispiel")?;
                return if Some(mit) == tag(soll, "mit_feiertag")
                    && Some(ohne) == tag(soll, "ohne_feiertag")
                    && ohne <= mit
                {
                    Ok(())
                } else {
                    Err(format!("with {mit}, without {ohne}"))
                };
            }
            let l = land(s(g, "land").ok_or("land")?)?;
            let (ist, _) = fristen::verschieben(tag(g, "fristende").ok_or("fristende")?, Some((&r.kalender, l)));
            if Some(ist) != datum(e) {
                return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
            }
            match e.and_then(|e| s(e, "kennzeichnung")) {
                None => Ok(()),
                Some(k) => Err(format!(
                    "mark \"{k}\" expected; the bare shift carries no mark in the product"
                )),
            }
        }
        "bewegliche Feiertage" => {
            let e = e.ok_or("erwartet")?;
            let namen = [
                ("karfreitag", "Karfreitag"),
                ("ostermontag", "Ostermontag"),
                ("christi_himmelfahrt", "Christi Himmelfahrt"),
                ("pfingstmontag", "Pfingstmontag"),
                ("fronleichnam", "Fronleichnam"),
            ];
            for (k, name) in namen {
                let d = tag(e, k).ok_or(k)?;
                let in_daten = r
                    .kalender
                    .eintraege
                    .iter()
                    .flat_map(|x| &x.tage)
                    .any(|t| t.name == name && t.datum == d);
                if !in_daten {
                    return Err(format!("{name} {d} is not in the holiday data"));
                }
            }
            Ok(())
        }
        "Lohnsteuer-Anmeldung" => {
            // A Dauerfristverlängerung of the Umsatzsteuer does not move it (rule data monate = 0).
            let ist = crate::katalog_lohn::lsta_frist(r, s(g, "anmeldungszeitraum").unwrap())?;
            if Some(ist) != datum(e) {
                return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
            }
            Ok(())
        }
        "Sozialversicherungsbeiträge" | "Beitragsnachweis" | "Sozialversicherungsbeiträge, Restbeitrag" => {
            let mut monat: NaiveDate = format!("{}-01", s(g, "monat").ok_or("monat")?).parse().unwrap();
            if regel.ends_with("Restbeitrag") {
                monat = monat + chrono::Months::new(1);
            }
            let sitz = land(s(g, "sitz_einzugsstelle").ok_or("sitz_einzugsstelle")?)?;
            let t = fristen::sv_termine(monat, std::slice::from_ref(&r.kalender), sitz);
            match (t, f.get("erwartet_ablehnung").is_some()) {
                (Err(_), true) => Ok(()),
                (Ok(t), true) => Err(format!("computed {} instead of refusing", t.faellig)),
                (Err(x), false) => Err(x.message),
                (Ok(t), false) => {
                    let ist = if regel == "Beitragsnachweis" {
                        t.beitragsnachweis_bis
                    } else {
                        t.faellig
                    };
                    let uhr = e.and_then(|e| s(e, "uhrzeit"));
                    if Some(ist) != datum(e) || uhr.is_some_and(|u| u != "24:00" || regel != "Beitragsnachweis") {
                        return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
                    }
                    Ok(())
                }
            }
        }
        x => Err(format!("not expressible: the product has no rule \"{x}\"")),
    }
}

fn op_fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let g = f.get("gegeben").ok_or("gegeben")?;
    let ist = g
        .get("mandant")
        .and_then(|m| s(m, "besteuerung"))
        .is_some_and(|b| b.contains("Istversteuerung (genehmigt"));
    let posten = g.get("posten").and_then(Value::as_array).cloned().unwrap_or_default();
    let ereignisse = g
        .get("ereignisse")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let nach = f
        .get("erwartet")
        .and_then(|e| e.get("nach_ereignis"))
        .and_then(Value::as_array);
    // Only the tax effect of payments under Ist on one Forderung at 19 % is run without a
    // database; Posten states, bookings, matching, import and Verzug need the database runner.
    let (Some(nach), true, [p]) = (nach, ist, posten.as_slice()) else {
        return Err("not expressible without the database: Posten, bookings, matching, statements, Verzug".into());
    };
    if s(p, "art") != Some("Forderung")
        || ereignisse.iter().any(|x| s(x, "art") != Some("Zahlungseingang"))
        || nach.iter().any(|x| x.get("umsatzsteuer").is_none())
    {
        return Err("not expressible without the database: events other than payments of one Forderung".into());
    }
    let b = |v: &Value, k: &str| s(v, k).and_then(|x| x.parse::<decuma_core::Betrag>().ok());
    let netto = b(p, "netto").ok_or("netto")?;
    let leistung = tag(p, "leistungsdatum").or(tag(p, "datum")).ok_or("datum")?;
    let zahlungen: Vec<crate::ustva::Zahlung> = ereignisse
        .iter()
        .map(|x| {
            Ok(crate::ustva::Zahlung {
                datum: tag(x, "buchungsdatum").or(tag(x, "datum")).ok_or("datum")?,
                betrag: b(x, "betrag"),
            })
        })
        .collect::<Result<_, &str>>()?;
    let mut g = crate::ustva::Gegeben {
        zeitraum: String::new(),
        besteuerungsart: Some("ist".into()),
        ist_ab: None,
        kleinunternehmer: false,
        regelbesteuerung_ab: None,
        wechsel: None,
        berichtigt: false,
        sondervorauszahlung: None,
        buchung: vec![crate::ustva::Buchung {
            schluessel: "UST_19".into(),
            netto: Some(netto),
            tag: Some(leistung),
            zahlung: zahlungen,
            ..Default::default()
        }],
    };
    let mut diff = vec![];
    let mut perioden = BTreeMap::new();
    for x in nach {
        for u in x.get("umsatzsteuer").and_then(Value::as_array).into_iter().flatten() {
            let z = s(u, "zeitraum").ok_or("zeitraum")?.to_string();
            let e: &mut (decuma_core::Betrag, decuma_core::Betrag) = perioden.entry(z).or_default();
            e.0 += b(u, "bemessungsgrundlage").unwrap_or_default();
            e.1 += b(u, "steuer").unwrap_or_default();
        }
    }
    for (z, (bmg, st)) in &perioden {
        g.zeitraum = z.clone();
        let zr = crate::ustva::zeitraum(z)?;
        let bu = crate::ustva::buchen(r, &g).map_err(|e| format!("refused: {}", e.message))?;
        let e = crate::ustva::rechnen(r, &g, &zr, &crate::ustva::lesen(r, &g, &zr, &bu));
        let w = |k: &str| e.wert(k).map_or(decuma_core::Betrag::ZERO, |w| w.exakt);
        if (w("81"), w("z13.steuer")) != (*bmg, *st) {
            diff.push(format!(
                "{z}: Kz 81 {} and tax {}, expected {bmg} and {st}",
                w("81"),
                w("z13.steuer")
            ));
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

pub fn alle(r: &Regeln, verzeichnis: &str) -> Ergebnis {
    let dir = crate::wurzel().join("tests/cases").join(verzeichnis);
    let lauf: fn(&Regeln, &Value) -> Result<(), String> = match verzeichnis {
        "katalog-fristen" => fristen_fall,
        "katalog-lohn" => crate::katalog_lohn::fall,
        "katalog-rechnungen" => crate::katalog_rechnungen::fall,
        _ => op_fall,
    };
    let eintraege: Vec<Value> = std::fs::read_to_string(dir.join("abweichungen.toml"))
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .map(Value::Table)
        .and_then(|v| v.get("abweichung").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let urteil_fehler = crate::urteile_pruefen(eintraege.iter().map(|a| {
        (
            s(a, "id").unwrap_or_default(),
            s(a, "urteil").unwrap_or_default(),
            s(a, "herleitung").unwrap_or_default(),
        )
    }));
    let bekannt: BTreeMap<String, String> = std::fs::read_to_string(dir.join("abweichungen.toml"))
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .map(Value::Table)
        .and_then(|v| v.get("abweichung").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|a| Some((s(a, "id")?.to_string(), s(a, "herleitung")?.to_string())))
        .collect();
    let mut e = Ergebnis {
        n: 0,
        bestanden: 0,
        abweichend: vec![],
        nicht_abbildbar: 0,
        uebersprungen: 0,
        fehler: urteil_fehler,
        gedeckt: BTreeMap::new(),
    };
    let mut dateien: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|x| x.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml") && !p.ends_with("abweichungen.toml"))
        .collect();
    dateien.sort();
    let mut ids = BTreeSet::new();
    for pfad in dateien {
        let d: Value = match toml::from_str::<toml::Table>(&std::fs::read_to_string(&pfad).unwrap()) {
            Ok(d) => Value::Table(d),
            Err(x) => {
                e.fehler.push(format!("{}: {x}", pfad.display()));
                continue;
            }
        };
        for f in d.get("fall").and_then(Value::as_array).into_iter().flatten() {
            e.n += 1;
            let id = s(f, "id").unwrap_or_default().to_string();
            r.lohn.nehmen();
            let mut res = lauf(r, f);
            let gelesen = r.lohn.nehmen();
            if !ids.insert(id.clone()) {
                res = Err("duplicate id".into());
            }
            match (res, bekannt.get(&id)) {
                (Err(x), None) if x == crate::katalog_rechnungen::OHNE_ORAKEL => e.uebersprungen += 1,
                (Ok(()), None) => {
                    e.bestanden += 1;
                    for k in gelesen {
                        e.gedeckt.entry(format!("lohn.{k}")).or_default().push(id.clone());
                    }
                }
                (Err(_), Some(h)) if h.starts_with("Not expressible") || h.starts_with("Not built") => {
                    e.nicht_abbildbar += 1
                }
                (Err(_), Some(_)) => e.abweichend.push(id),
                (Ok(()), Some(_)) => e
                    .fehler
                    .push(format!("{id}: passes now; remove it from abweichungen.toml")),
                (Err(x), None) => e
                    .fehler
                    .push(format!("{id} [{}]: {x}", s(f, "quelle_kb").unwrap_or_default())),
            }
        }
    }
    for id in bekannt.keys().filter(|i| !ids.contains(*i)) {
        e.fehler.push(format!("abweichungen.toml names {id}, which is no case"));
    }
    e
}
