//! Runner of the ported payroll catalog (`tests/cases/katalog-lohn`, format "Payroll catalog" of the
//! kb's testfaelle/README.md) against crates/decuma-lohn. 74 Lohnsteuer cases carry recorded
//! answers of the official BMF test interface; they are compared as recorded, the interface is
//! never called. A case or value marked `nicht_berechenbar` passes when the product refuses it.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_lohn::lohnsteuer::{self, Konfession, Merkmale};
use decuma_lohn::minijob;
use decuma_lohn::monat::{self, Art, Person};
use decuma_lohn::pap2026::Eingabe;
use decuma_lohn::sv::{self, Krankenversicherung, Umlagen};
use decuma_lohn::werte::Werte;
use decuma_mandant::fristen::{self, Land};
use rust_decimal::Decimal;
use toml::Value;

use crate::regeln::Regeln;

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}
fn dz(v: &Value, k: &str) -> Option<Decimal> {
    match v.get(k)? {
        Value::String(x) => x.parse().ok(),
        Value::Integer(i) => Some(Decimal::from(*i)),
        _ => None,
    }
}
fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}
fn tag(x: &str) -> NaiveDate {
    let x = if x.len() == 7 { format!("{x}-01") } else { x.to_string() };
    x.parse().unwrap()
}

/// Compares one expected decimal; absent expectations are not compared.
fn vergleich(diff: &mut Vec<String>, e: &Value, k: &str, ist: Decimal) {
    if let Some(soll) = dz(e, k)
        && soll != ist
    {
        diff.push(format!("{k}: expected {soll}, engine {ist}"));
    }
}

fn ergebnis(diff: Vec<String>) -> Result<(), String> {
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

pub fn fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let id = s(f, "id").unwrap_or_default();
    let g = f.get("gegeben").ok_or("gegeben")?;
    let w = &r.lohn;
    let gruppe = id.trim_start_matches("lohn-").split('-').next().unwrap_or_default();
    match gruppe {
        "lst" | "lzz" | "sb" => lohnsteuer_fall(w, g, f.get("erwartet").ok_or("erwartet")?),
        "sv" => sv_fall(&r.lohn, id, g, f),
        "2027" => jahr_2027_fall(id, g, f),
        "mini" | "midi" => minijob_fall(r, id, g, f.get("erwartet").ok_or("erwartet")?),
        "muster" => muster_fall(r, id, g, f.get("erwartet").ok_or("erwartet")?),
        "offen" => offen_fall(r, id, g, f),
        "konten" => konten_fall(r, id, f),
        "lsta" => lsta_fall(r, g, f),
        "lstav" => lstav_fall(r, id, g, f),
        "zahlung" => zahlung_fall(r, id, g, f),
        "lstb" => lstb_fall(r, g, f.get("erwartet").ok_or("erwartet")?),
        "meld" => meld_fall(r, id, g, f),
        "ebv" => ebv_fall(g, f.get("erwartet").ok_or("erwartet")?),
        "selbst" => selbst_fall(r, id, g, f),
        _ => Err(format!("no runner for {id}")),
    }
}

fn lohnsteuer_fall(w: &Werte, g: &Value, e: &Value) -> Result<(), String> {
    let pap = g.get("pap").ok_or("pap")?.clone();
    // The catalog writes amounts as integers (cent) and ZKF, KVZ, f as strings.
    let ganz = [
        "af", "AJAHR", "ALTER1", "ALV", "KRV", "LZZ", "PKV", "PVS", "PVZ", "R", "STKL", "VJAHR", "ZMVB",
    ];
    let mut json = serde_json::to_value(&pap).map_err(|x| x.to_string())?;
    for (k, v) in json.as_object_mut().ok_or("pap")?.iter_mut() {
        if !ganz.contains(&k.as_str())
            && let Some(i) = v.as_i64()
        {
            *v = serde_json::Value::String(i.to_string());
        }
    }
    let eingabe: Eingabe = serde_json::from_value(json).map_err(|x| format!("pap: {x}"))?;
    let a = lohnsteuer::pap(w, &eingabe).map_err(|x| x.message)?;
    let mut diff = vec![];
    let ks = |bk: Decimal, satz: i64| lohnsteuer::kirchensteuer(w, bk, Decimal::from(satz)).unwrap();
    for (suffix, lst, solz, bk) in [
        ("", a.LSTLZZ, a.SOLZLZZ, a.BK),
        ("_sonstiger_bezug", a.STS, a.SOLZS, a.BKS),
    ] {
        let (lst, solz, bk) = (lohnsteuer::euro(lst), lohnsteuer::euro(solz), lohnsteuer::euro(bk));
        vergleich(&mut diff, e, &format!("lohnsteuer{suffix}"), lst);
        vergleich(&mut diff, e, &format!("solidaritaetszuschlag{suffix}"), solz);
        vergleich(&mut diff, e, &format!("bemessungsgrundlage_kirchensteuer{suffix}"), bk);
        vergleich(&mut diff, e, &format!("kirchensteuer_8_prozent{suffix}"), ks(bk, 8));
        vergleich(&mut diff, e, &format!("kirchensteuer_9_prozent{suffix}"), ks(bk, 9));
    }
    ergebnis(diff)
}

pub fn sv_merkmale(a: &Value) -> sv::Merkmale {
    let berufsstaendisch = s(a, "rentenversicherung").is_some_and(|x| x.contains("berufsständisch"));
    let kv = match s(a, "krankenversicherung").unwrap_or_default() {
        "privat" => Krankenversicherung::Privat,
        k if k.contains("Firmenzahler") => Krankenversicherung::FreiwilligFirmenzahler,
        k if k.contains("Selbstzahler") => Krankenversicherung::FreiwilligSelbstzahler,
        k if k.starts_with("gesetzlich") => Krankenversicherung::Pflicht,
        _ => Krankenversicherung::Keine,
    };
    sv::Merkmale {
        krankenversicherung: kv,
        rentenversicherung: a
            .get("rentenversicherung")
            .and_then(Value::as_bool)
            .unwrap_or(!berufsstaendisch),
        arbeitslosenversicherung: a
            .get("arbeitslosenversicherung")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        zusatzbeitragssatz: dz(a, "zusatzbeitragssatz").unwrap_or_default(),
        kinderlos_ueber_23: b(a, "kinderlos_ueber_23"),
        kinder_unter_25: a.get("kinder_unter_25").and_then(Value::as_integer).unwrap_or(0) as u32,
        sachsen: false,
        beitrag_private_kv: dz(a, "beitrag_private_krankenversicherung").unwrap_or_default(),
        beitrag_private_pv: dz(a, "beitrag_private_pflegeversicherung").unwrap_or_default(),
        geschaeftsfuehrer: false,
        beschaeftigter: None,
        berufsstaendisch,
        beitrag_versorgungseinrichtung: dz(a, "beitrag_an_die_versorgungseinrichtung").unwrap_or_default(),
        versorgungswerk_firmenzahler: false,
        versorgungswerk: None,
    }
}

fn umlagen(ag: Option<&Value>) -> (Umlagen, bool) {
    let Some(ag) = ag else {
        return (Umlagen::default(), false);
    };
    (
        Umlagen {
            u1_pflichtig: b(ag, "u1_pflichtig"),
            satz_u1: dz(ag, "umlagesatz_u1").unwrap_or_default(),
            satz_u2: dz(ag, "umlagesatz_u2").unwrap_or_default(),
        },
        b(ag, "sachsen"),
    )
}

/// The expected lines (zweig, bemessungsgrundlage, arbeitnehmer, arbeitgeber) against the engine's.
fn zeilen_vergleich(diff: &mut Vec<String>, soll: &[Value], ist: &[sv::Line]) {
    for z in soll {
        let zweig = s(z, "zweig").unwrap_or_default();
        let Some(i) = ist.iter().find(|x| x.zweig.name() == zweig) else {
            diff.push(format!("{zweig}: no line"));
            continue;
        };
        for (k, v) in [
            ("bemessungsgrundlage", i.bemessungsgrundlage),
            ("arbeitnehmer", i.arbeitnehmer),
            ("arbeitgeber", i.arbeitgeber),
        ] {
            if let Some(x) = dz(z, k)
                && x != v
            {
                diff.push(format!("{zweig} {k}: expected {x}, engine {v}"));
            }
        }
    }
}

/// The year 2027 (`jahr-2027.toml`, kb lohn/werte-2027.md): what the final values compute, and that a
/// value not final yet refuses only the part it changes, naming the value.
fn jahr_2027_fall(id: &str, g: &Value, f: &Value) -> Result<(), String> {
    let w = lohn_werte(2027).ok_or("payroll rule data 2027")?;
    let a = g.get("abrechnung").ok_or("abrechnung")?;
    let ae = dz(a, "arbeitsentgelt").ok_or("arbeitsentgelt")?;
    // The open part and the word its refusal names the value by.
    let offen =
        |teile: &[decuma_lohn::werte::OpenPart], teil: &str, wert: &str| match teile.iter().find(|o| o.part == teil) {
            Some(o) if o.message_de.as_deref().is_some_and(|m| m.contains(wert)) => Ok(()),
            Some(o) => Err(format!(
                "{teil} open, but the refusal does not name {wert}: {:?}",
                o.message_de
            )),
            None => Err(format!(
                "{teil} computed, expected it refused ({:?})",
                teile.iter().map(|o| &o.part).collect::<Vec<_>>()
            )),
        };
    match id {
        "lohn-2027-003" => sv_fall(&w, id, g, f),
        "lohn-2027-004" => {
            let mut m = sv_merkmale(g.get("arbeitnehmer").ok_or("arbeitnehmer")?);
            m.zusatzbeitragssatz = Decimal::new(29, 1);
            let b = sv::beitraege(&w, &m, &Umlagen::default(), ae, 30).map_err(|x| x.message)?;
            offen(&b.offen, "Pflegeversicherung", "Pflegeversicherung")?;
            // The other branches are computed where their values allow: the Rentenversicherung
            // (7.000 below every candidate limit, rate final).
            match b.zeilen.iter().find(|z| z.zweig == sv::Zweig::Rentenversicherung) {
                Some(z) if z.arbeitnehmer == Decimal::new(65100, 2) => Ok(()),
                z => Err(format!("Rentenversicherung: {z:?}")),
            }
        }
        "lohn-2027-005" => {
            // The transition of the BMF-Schreiben vom 04.12.2026: the PAP 2026 with its 2026 values,
            // the Abrechnung marked; the Pflegeversicherung of a childless person stays open.
            let e = f.get("erwartet").ok_or("erwartet")?;
            let p: Person = serde_json::from_value(serde_json::json!({
                "nr": 1, "art": "angestellte", "arbeitslohn": ae.to_string(),
                "lohnsteuer": { "steuerklasse": 1 },
                "sv": sv_merkmale(g.get("arbeitnehmer").ok_or("arbeitnehmer")?),
                "einzugsstelle": "Muster-Kasse"
            }))
            .map_err(|x| x.to_string())?;
            let m = monat::abrechnen(&w, "NW", &[p]).map_err(|x| x.message)?;
            // The PAP inputs of the case (R = 1 for the Bemessungsgrundlage), with the 2027 rule data.
            lohnsteuer_fall(&w, g, e)?;
            let x = &m.abrechnungen[0];
            let mut diff = vec![];
            vergleich(&mut diff, e, "lohnsteuer", x.lohnsteuer);
            vergleich(&mut diff, e, "solidaritaetszuschlag", x.solidaritaetszuschlag);
            if !x
                .notes
                .iter()
                .any(|n| n.text_de.contains("PAP 2026") && n.text_de.contains("§ 41c EStG"))
            {
                diff.push(format!("no transition marker: {:?}", x.notes));
            }
            ergebnis(diff)?;
            offen(&m.offen, "Pflegeversicherung", "Kinderlose")?;
            // What the case settles anyway: the contribution per side ("Beitrag je Seite ... = 67,50"),
            // computed although the Zuschlag für Kinderlose is refused.
            let je_seite = e
                .get("pflegeversicherung")
                .and_then(|p| p.get("bestimmt"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .find(|b| b.starts_with("Beitrag je Seite"))
                .and_then(|b| b.rsplit("= ").next())
                .and_then(|x| x.replace('.', "").replace(',', ".").parse::<Decimal>().ok())
                .ok_or("pflegeversicherung.bestimmt: no contribution per side")?;
            match x
                .beitraege
                .zeilen
                .iter()
                .find(|z| z.zweig == sv::Zweig::Pflegeversicherung)
            {
                Some(z) if z.arbeitnehmer == je_seite && z.arbeitgeber == je_seite => {}
                z => {
                    return Err(format!(
                        "Pflegeversicherung per side: expected {je_seite}, engine {z:?}"
                    ));
                }
            }
            if m.offen.iter().any(|o| o.part == "Lohnsteuer") {
                return Err("Lohnsteuer left open".into());
            }
            Ok(())
        }
        "lohn-2027-006" => {
            match minijob::uebergangsbereich(&w, ae, false) {
                Err(e) if e.message_de.as_deref().is_some_and(|m| m.contains("Faktor F")) => {}
                x => return Err(format!("BE with Faktor F 2027: {x:?}")),
            }
            let be_an = minijob::einnahme_arbeitnehmeranteil(&w, ae).map_err(|x| x.message)?;
            if be_an != Decimal::new(53694, 2) {
                return Err(format!("BE_AN: expected 536.94, engine {be_an}"));
            }
            Ok(())
        }
        "lohn-2027-007" => {
            let m = minijob::minijob(
                &w,
                &minijob::Minijob {
                    arbeitsentgelt: ae,
                    gesetzlich_krankenversichert: true,
                    von_rv_befreit: false,
                    u1_pflichtig: false,
                },
            )
            .map_err(|x| x.message)?;
            offen(&m.offen, "Pauschsteuer", "Pauschsteuer")?;
            if m.krankenversicherung_pauschal != Decimal::new(8750, 2) || !m.summe_arbeitgeber.is_zero() {
                return Err(format!("expected KV 87.50 and no total: {m:?}"));
            }
            Ok(())
        }
        _ => Err(format!("no runner for {id}")),
    }
}

fn sv_fall(w: &Werte, id: &str, g: &Value, f: &Value) -> Result<(), String> {
    let mut diff = vec![];
    let e = f.get("erwartet").ok_or("erwartet")?;
    if let Some(liste) = g.get("zeitraeume").and_then(Value::as_array) {
        let soll: Vec<i64> = e
            .get("sozialversicherungstage")
            .and_then(Value::as_array)
            .ok_or("sozialversicherungstage")?
            .iter()
            .filter_map(Value::as_integer)
            .collect();
        let ist: Vec<i64> = liste
            .iter()
            .map(|z| sv::sv_tage(tag(s(z, "von").unwrap()), tag(s(z, "bis").unwrap())) as i64)
            .collect();
        return if soll == ist {
            Ok(())
        } else {
            Err(format!("expected {soll:?}, engine {ist:?}"))
        };
    }
    if let Some(tage) = g.get("sozialversicherungstage").and_then(Value::as_array) {
        for (t, soll) in tage
            .iter()
            .zip(e.get("grenzen").and_then(Value::as_array).ok_or("grenzen")?)
        {
            let gr = sv::grenzen(w, t.as_integer().unwrap() as u32).map_err(|x| x.message)?;
            vergleich(&mut diff, soll, "kranken_pflege", gr.kranken_pflege);
            vergleich(&mut diff, soll, "renten_arbeitslosen", gr.renten_arbeitslosen);
        }
        return ergebnis(diff);
    }
    let a = g.get("abrechnung").ok_or("abrechnung")?;
    let mut m = sv_merkmale(g.get("arbeitnehmer").ok_or("arbeitnehmer")?);
    let (u, sachsen) = umlagen(g.get("arbeitgeber"));
    m.sachsen = sachsen;
    if let Some(ez) = dz(a, "einmalzahlung") {
        let monat = tag(s(a, "zeitraum").unwrap());
        let seit = tag(s(a, "beschaeftigt_seit").unwrap());
        let z = sv::einmalzahlung(
            w,
            &sv::Einmalzahlung {
                monat,
                betrag: ez,
                laufend_monat: dz(a, "laufendes_entgelt_monat").unwrap_or_default(),
                bisher_kv: dz(a, "bisher_beitragspflichtig_kranken_pflege"),
                bisher_rv: dz(a, "bisher_beitragspflichtig_renten_arbeitslosen"),
                tage_im_jahr: a
                    .get("sozialversicherungstage_im_jahr")
                    .and_then(Value::as_integer)
                    .map(|x| x as u32),
                beschaeftigt_im_vorjahr: seit.year() < monat.year(),
                kv_pflichtig: m.krankenversicherung == Krankenversicherung::Pflicht,
            },
        )
        .map_err(|x| x.message)?;
        let zuordnung = format!("{}-{:02}", z.monat.year(), z.monat.month());
        if let Some(soll) = s(e, "zuordnung")
            && soll != zuordnung
        {
            diff.push(format!("zuordnung: expected {soll}, engine {zuordnung}"));
        }
        vergleich(
            &mut diff,
            e,
            "anteilige_jahresgrenze_kranken_pflege",
            z.anteilige_grenze_kv,
        );
        vergleich(
            &mut diff,
            e,
            "anteilige_jahresgrenze_renten_arbeitslosen",
            z.anteilige_grenze_rv,
        );
        vergleich(
            &mut diff,
            e,
            "anteilige_jahresgrenze_kranken_pflege_bis_februar",
            z.anteilige_grenze_kv,
        );
        vergleich(&mut diff, e, "differenz_im_laufenden_jahr", z.differenz);
        let (kv, rv) = match z.pflichtig {
            Some(p) => p,
            None => {
                // Märzklausel: the limits of the previous year decide; its rates are not rule data.
                if let Some(s) = s(e, "meldung_abgabegrund")
                    && s != "54"
                {
                    diff.push("meldung_abgabegrund".into());
                }
                let vj = Werte {
                    jahr: monat.year() - 1,
                    eintraege: [
                        ("sv.bbg_kv_pv_jahr", dz(a, "vorjahr_jahresgrenze_kranken_pflege")),
                        ("sv.bbg_rv_alv_jahr", dz(a, "vorjahr_jahresgrenze_renten_arbeitslosen")),
                    ]
                    .into_iter()
                    .filter_map(|(k, v)| {
                        Some((
                            k.to_string(),
                            decuma_lohn::werte::Eintrag {
                                schluessel: k.into(),
                                wert: Some(v?.to_string()),
                                status: decuma_lohn::werte::Status::Endgueltig,
                                norm: None,
                                kandidaten: vec![],
                                gilt_bis: None,
                            },
                        ))
                    })
                    .collect(),
                    gelesen: Default::default(),
                };
                let p = sv::einmalzahlung_vorjahr(
                    &vj,
                    ez,
                    dz(a, "vorjahr_beitragspflichtig_kranken_pflege").unwrap_or_default(),
                    dz(a, "vorjahr_beitragspflichtig_renten_arbeitslosen").unwrap_or_default(),
                )
                .map_err(|x| x.message)?;
                // The contributions themselves need the rates of December of the previous year,
                // which are no rule data: the catalog states none, the product computes none.
                if e.get("beitraege").is_some() {
                    diff.push("contributions of the previous year".into());
                }
                p
            }
        };
        vergleich(&mut diff, e, "einmalzahlung_beitragspflichtig_kranken_pflege", kv);
        vergleich(&mut diff, e, "einmalzahlung_beitragsfrei_kranken_pflege", ez - kv);
        vergleich(&mut diff, e, "einmalzahlung_beitragspflichtig_renten_arbeitslosen", rv);
        if let Some(soll) = e.get("beitraege_auf_die_einmalzahlung").and_then(Value::as_array) {
            let ist = sv::beitraege_einmalzahlung(w, &m, &u, kv, rv).map_err(|x| x.message)?;
            zeilen_vergleich(&mut diff, soll, &ist);
        }
        return ergebnis(diff);
    }
    let entgelt = dz(a, "arbeitsentgelt").ok_or("arbeitsentgelt")?;
    let tage = a
        .get("sozialversicherungstage")
        .and_then(Value::as_integer)
        .ok_or("tage")? as u32;
    let res = sv::beitraege(w, &m, &u, entgelt, tage).map_err(|x| x.message)?;
    if let Some(soll) = e.get("beitraege").and_then(Value::as_array) {
        zeilen_vergleich(&mut diff, soll, &res.zeilen);
    }
    vergleich(&mut diff, e, "summe_arbeitnehmer", res.summe_arbeitnehmer());
    vergleich(
        &mut diff,
        e,
        "summe_arbeitgeber_beitraege",
        res.summe_arbeitgeber_beitraege(),
    );
    vergleich(&mut diff, e, "summe_umlagen", res.summe_umlagen());
    vergleich(&mut diff, e, "an_die_einzugsstelle", res.an_die_einzugsstelle());
    if let Some(soll) = s(e, "beitragsgruppe")
        && soll != res.beitragsgruppe
    {
        diff.push(format!(
            "beitragsgruppe: expected {soll}, engine {}",
            res.beitragsgruppe
        ));
    }
    if let Some((z, frei)) = res.zuschuss_versorgung {
        vergleich(&mut diff, e, "zuschuss_versorgungseinrichtung", z);
        vergleich(&mut diff, e, "zuschuss_steuerfrei", frei);
        vergleich(&mut diff, e, "rentenversicherung_beitrag", Decimal::ZERO);
        let v = lohnsteuer::vorsorge(w, &m, entgelt).map_err(|x| x.message)?;
        let ein = lohnsteuer::eingabe_monat(
            &Merkmale {
                steuerklasse: 1,
                ..Default::default()
            },
            &v,
            entgelt,
            (0, 0),
        );
        if e.get("pap_KRV").and_then(Value::as_integer) != Some(ein.KRV as i64) {
            diff.push(format!("pap_KRV: engine {}", ein.KRV));
        }
        let a = lohnsteuer::pap(w, &ein).map_err(|x| x.message)?;
        vergleich(&mut diff, e, "lohnsteuer", lohnsteuer::euro(a.LSTLZZ));
    }
    if let Some(z) = &res.zuschuss {
        vergleich(&mut diff, e, "zuschuss_krankenversicherung", z.krankenversicherung);
        vergleich(&mut diff, e, "zuschuss_zusatzbeitrag", z.zusatzbeitrag);
        vergleich(&mut diff, e, "zuschuss_pflegeversicherung", z.pflegeversicherung);
        vergleich(&mut diff, e, "zuschuss_gesamt", z.gesamt);
        vergleich(&mut diff, e, "hoechstzuschuss_krankenversicherung", z.hoechst_kv);
        vergleich(&mut diff, e, "hoechstzuschuss_pflegeversicherung", z.hoechst_pv);
    }
    if let (Some(soll), Some(mi)) = (
        e.get("beitrag_des_mitglieds"),
        res.zuschuss.as_ref().and_then(|z| z.mitglied.as_ref()),
    ) {
        vergleich(&mut diff, soll, "krankenversicherung", mi.krankenversicherung);
        vergleich(&mut diff, soll, "zusatzbeitrag", mi.zusatzbeitrag);
        vergleich(
            &mut diff,
            soll,
            "pflegeversicherung_mit_zuschlag",
            mi.pflegeversicherung_mit_zuschlag,
        );
        vergleich(&mut diff, soll, "gesamt", mi.gesamt);
        vergleich(
            &mut diff,
            e,
            "verbleibt_beim_arbeitnehmer",
            mi.gesamt - res.zuschuss.as_ref().unwrap().gesamt,
        );
    }
    let _ = id;
    ergebnis(diff)
}

fn minijob_fall(r: &Regeln, id: &str, g: &Value, e: &Value) -> Result<(), String> {
    let w = &r.lohn;
    let mut diff = vec![];
    if id == "lohn-mini-006" {
        // The Zeitjahr: twelve months ending with the month assessed; a third month above the limit
        // in it ends the Geringfügigkeit (§ 8 Abs. 1b SGB IV; Geringfügigkeits-Richtlinien 3.1.3).
        let (grenze, ueber) = (Decimal::new(603, 0), Decimal::new(700, 0));
        let monate: Vec<String> = g["unvorhersehbar_ueberschritten"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().into())
            .collect();
        for (z, soll) in g["zu_beurteilen"]
            .as_array()
            .unwrap()
            .iter()
            .zip(e["ergebnis"].as_array().unwrap())
        {
            let mut alle = monate.clone();
            alle.extend(s(z, "zusaetzlich_ueberschritten").map(String::from));
            alle.sort();
            let mut entgelte = vec![(tag("2025-01-01"), grenze)];
            for m in &alle {
                let von = tag(&format!("{m}-01"));
                entgelte.push((von, ueber));
                entgelte.push((von + chrono::Months::new(1), grenze));
            }
            let (n, _) = minijob::ueberschreitungen(&entgelte, tag(&format!("{}-01", s(z, "monat").unwrap())), grenze);
            vergleich(&mut diff, soll, "monate_im_zeitjahr", Decimal::from(n));
            if soll.get("geringfuegig").and_then(Value::as_bool) != Some(n <= 2) {
                diff.push(format!("nr {}: {n} months", z["nr"]));
            }
        }
        return ergebnis(diff);
    }
    if id.starts_with("lohn-mini") {
        let ag = g.get("arbeitgeber").ok_or("arbeitgeber")?;
        let an = g.get("arbeitnehmer").ok_or("arbeitnehmer")?;
        let a = g.get("abrechnung").ok_or("abrechnung")?;
        let ae = dz(a, "arbeitsentgelt").ok_or("arbeitsentgelt")?;
        let m = minijob::minijob(
            w,
            &minijob::Minijob {
                arbeitsentgelt: ae,
                gesetzlich_krankenversichert: s(an, "krankenversicherung") == Some("gesetzlich"),
                von_rv_befreit: b(an, "von_rentenversicherungspflicht_befreit"),
                u1_pflichtig: b(ag, "u1_pflichtig"),
            },
        )
        .map_err(|x| x.message)?;
        for (k, v) in [
            ("krankenversicherung_pauschal", m.krankenversicherung_pauschal),
            ("rentenversicherung_gesamt", m.rentenversicherung_gesamt),
            ("rentenversicherung_arbeitgeber", m.rentenversicherung_arbeitgeber),
            ("rentenversicherung_arbeitnehmer", m.rentenversicherung_arbeitnehmer),
            ("umlage_u1", m.umlage_u1),
            ("umlage_u2", m.umlage_u2),
            ("insolvenzgeldumlage", m.insolvenzgeldumlage),
            ("pauschsteuer", m.pauschsteuer),
            ("summe_arbeitgeber", m.summe_arbeitgeber),
            ("auszahlung", m.auszahlung),
            ("an_die_minijob_zentrale", m.an_die_minijob_zentrale),
            ("gesamtkosten", m.gesamtkosten),
        ] {
            vergleich(&mut diff, e, k, v);
        }
        for (k, v) in [
            ("beitragsgruppe", &m.beitragsgruppe),
            ("personengruppe", &m.personengruppe),
        ] {
            if let Some(soll) = s(e, k)
                && soll != v
            {
                diff.push(format!("{k}: expected {soll}, engine {v}"));
            }
        }
        if s(e, "lohnsteuer_anmeldung").is_some() {
            // The Pauschsteuer has no Kennzahl in the Lohnsteuer-Anmeldung: a Minijob adds only to Kz 86.
            let la = monat::abrechnen(w, "NW", &[]).map_err(|x| x.message)?;
            if la.lohnsteuer_anmeldung.iter().any(|(k, v)| k != "86" && !v.is_zero()) {
                diff.push("lohnsteuer_anmeldung".into());
            }
        }
        let monat = tag(s(a, "zeitraum").unwrap());
        let sitz: Land =
            serde_json::from_value(serde_json::Value::String(w.s("sv.sitz_minijob_zentrale").unwrap())).unwrap();
        if let (Some(f), Some(n)) = (s(e, "faelligkeit_abgaben"), s(e, "beitragsnachweis_bis")) {
            let t = fristen::sv_termine(monat, std::slice::from_ref(&r.kalender), sitz).map_err(|x| x.message)?;
            if t.faellig != tag(f) || t.beitragsnachweis_bis != tag(n) {
                diff.push(format!("termine: engine {} / {}", t.faellig, t.beitragsnachweis_bis));
            }
        }
        if let Some(soll) = e.get("buchungen").and_then(Value::as_array) {
            let ist = monat::minijob_buchungen(&m, ae);
            // Payments (Nr. 4 and 5) are what is due: to the Minijob-Zentrale and the net pay.
            // The kb's Minijob example names the Konto of Buchung 2 "Gesetzliche soziale
            // Aufwendungen"; it is the Konto of the soziale Abgaben for geringfügig Beschäftigte
            // (kb lohn/lohnkonten-skr03-skr04.md), the same GuV position 6 b.
            let name = |f: monat::Funktion| match f {
                monat::Funktion::SozialeAbgabenGeringfuegig => "Gesetzliche soziale Aufwendungen".to_string(),
                f => f.name().to_string(),
            };
            let mut ist: Vec<(u32, bool, String, Decimal)> =
                ist.iter().map(|z| (z.nr, z.soll, name(z.funktion), z.betrag)).collect();
            ist.extend(zahlung(
                4,
                monat::Funktion::VerbindlichkeitenSozialeSicherheit,
                m.an_die_minijob_zentrale,
            ));
            ist.extend(zahlung(5, monat::Funktion::VerbindlichkeitenLohnGehalt, m.auszahlung));
            buchungen_vergleich(&mut diff, soll, &ist);
            // salden_nach_zahlung: every liability is balanced after the payments.
            if let Some(sal) = e.get("salden_nach_zahlung").and_then(Value::as_table) {
                for (konto, soll) in sal {
                    let saldo: Decimal = ist
                        .iter()
                        .filter(|x| x.2 == *konto)
                        .map(|x| if x.1 { -x.3 } else { x.3 })
                        .sum();
                    if soll.as_str().and_then(|x| x.parse::<Decimal>().ok()) != Some(saldo) {
                        diff.push(format!("saldo {konto}: engine {saldo}"));
                    }
                }
            }
        }
        return ergebnis(diff);
    }
    if let Some(liste) = g.get("monate").and_then(Value::as_array) {
        let (u, _) = umlagen(g.get("arbeitgeber"));
        for (mo, soll) in liste
            .iter()
            .zip(e.get("monate").and_then(Value::as_array).ok_or("monate")?)
        {
            let ae = dz(mo, "arbeitsentgelt").unwrap();
            let (be, _, _) = minijob::uebergangsbereich(w, ae, false).map_err(|x| x.message)?;
            let (u1, u2, ins) = minijob::midijob_umlagen(w, &u, be).map_err(|x| x.message)?;
            vergleich(&mut diff, soll, "bemessungsgrundlage_umlagen", be);
            vergleich(&mut diff, soll, "umlage_u1", u1);
            vergleich(&mut diff, soll, "umlage_u2", u2);
            vergleich(&mut diff, soll, "insolvenzgeldumlage", ins);
        }
        return ergebnis(diff);
    }
    if let Some(liste) = g.get("arbeitsentgelte").and_then(Value::as_array) {
        for (ae, soll) in liste
            .iter()
            .zip(e.get("einnahmen").and_then(Value::as_array).ok_or("einnahmen")?)
        {
            let ae: Decimal = ae.as_str().unwrap().parse().unwrap();
            let (be, be_an, _) = minijob::uebergangsbereich(w, ae, false).map_err(|x| x.message)?;
            vergleich(&mut diff, soll, "gesamtbeitrag", be);
            vergleich(&mut diff, soll, "arbeitnehmeranteil", be_an);
        }
        return ergebnis(diff);
    }
    let a = g.get("abrechnung").ok_or("abrechnung")?;
    let ae = dz(a, "arbeitsentgelt").ok_or("arbeitsentgelt")?;
    let an = g
        .get("arbeitnehmer")
        .cloned()
        .unwrap_or(Value::Table(Default::default()));
    let azubi = b(&an, "zur_berufsausbildung_beschaeftigt");
    let (be, be_an, anzuwenden) = minijob::uebergangsbereich(w, ae, azubi).map_err(|x| x.message)?;
    vergleich(&mut diff, e, "einnahme_gesamtbeitrag", be);
    vergleich(&mut diff, e, "einnahme_arbeitnehmeranteil", be_an);
    vergleich(&mut diff, e, "arbeitnehmeranteil", be_an);
    if let Some(x) = e.get("uebergangsbereich_anzuwenden").and_then(Value::as_bool)
        && x != anzuwenden
    {
        diff.push("uebergangsbereich_anzuwenden".into());
    }
    if let Some(soll) = e.get("beitraege").and_then(Value::as_array) {
        let ist = minijob::midijob_beitraege(w, &sv_merkmale(&an), be, be_an).map_err(|x| x.message)?;
        for z in soll {
            let zweig = s(z, "zweig").unwrap_or_default();
            if z.get("status").is_some() {
                // midi-002: Krankenversicherung and Zusatzbeitrag rest on the rounding parameter.
                diff.push(format!(
                    "{zweig}: computed with the parameter sv.rundung_kv_zusatzbeitrag"
                ));
                continue;
            }
            let Some(i) = ist.iter().find(|x| x.zweig.name() == zweig) else {
                diff.push(format!("{zweig}: no line"));
                continue;
            };
            vergleich(&mut diff, z, "gesamt", i.gesamt);
            vergleich(&mut diff, z, "arbeitnehmer", i.arbeitnehmer);
            vergleich(&mut diff, z, "arbeitgeber", i.arbeitgeber);
        }
        vergleich(
            &mut diff,
            e,
            "summe_arbeitnehmer",
            ist.iter().map(|x| x.arbeitnehmer).sum(),
        );
        vergleich(
            &mut diff,
            e,
            "summe_arbeitgeber",
            ist.iter().map(|x| x.arbeitgeber).sum(),
        );
    }
    ergebnis(diff)
}

fn zahlung(nr: u32, f: monat::Funktion, betrag: Decimal) -> [(u32, bool, String, Decimal); 2] {
    [
        (nr, true, f.name().to_string(), betrag),
        (nr, false, monat::Funktion::Bank.name().to_string(), betrag),
    ]
}

/// Buchungssätze compared per (nr, side, account) with summed amounts: the catalog writes a
/// Buchung either as split lines or as Soll/Haben pairs.
fn buchungen_vergleich(diff: &mut Vec<String>, soll: &[Value], ist: &[(u32, bool, String, Decimal)]) {
    let mut a: BTreeMap<(u32, bool, String), Decimal> = BTreeMap::new();
    for z in soll {
        let nr = z.get("nr").and_then(Value::as_integer).unwrap_or(0) as u32;
        let betrag = dz(z, "betrag").unwrap_or_default();
        if let Some(k) = s(z, "soll") {
            *a.entry((nr, true, k.into())).or_default() += betrag;
        }
        if let Some(k) = s(z, "haben") {
            *a.entry((nr, false, k.into())).or_default() += betrag;
        }
    }
    let mut i: BTreeMap<(u32, bool, String), Decimal> = BTreeMap::new();
    for (nr, so, k, b) in ist {
        *i.entry((*nr, *so, k.clone())).or_default() += *b;
    }
    // A Buchung of the catalog with one side only (muster-001 Nr. 1) is compared on that side.
    if a != i {
        diff.push(format!("buchungen: expected {a:?}, engine {i:?}"));
    }
}

fn muster_personen(g: &Value) -> Vec<Person> {
    let ag = g.get("arbeitgeber").unwrap();
    let (u, _) = umlagen(Some(ag));
    g.get("arbeitnehmer")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|p| {
            let gf = s(p, "rolle").unwrap_or_default().starts_with("Geschäftsführer");
            let mut m = sv_merkmale(p);
            if gf && !b(p, "rentenversicherung") {
                // The example's status: no Beschäftigung in the sense of the Sozialversicherung.
                m.krankenversicherung = Krankenversicherung::Keine;
                m.beschaeftigter = Some(false);
            }
            Person {
                nr: p.get("nr").and_then(Value::as_integer).unwrap() as u32,
                art: if gf { Art::Geschaeftsfuehrer } else { Art::Angestellte },
                arbeitslohn: dz(p, "arbeitslohn").unwrap(),
                lohnsteuer: Merkmale {
                    steuerklasse: p.get("steuerklasse").and_then(Value::as_integer).unwrap() as u8,
                    kinderfreibetraege: dz(p, "kinderfreibetraege").unwrap_or_default(),
                    konfession: match s(p, "kirchensteuermerkmal") {
                        Some("evangelisch") => Some(Konfession::Ev),
                        Some("römisch-katholisch") => Some(Konfession::Rk),
                        _ => None,
                    },
                    private_basisbeitraege_monat: dz(p, "private_basisbeitraege_monat").unwrap_or_default(),
                    ..Default::default()
                },
                sv: m,
                geburtsdatum: None,
                einzugsstelle: (!gf).then(|| "Muster-Krankenkasse".to_string()),
                wohnsitz_land: None,
                umlagen: u.clone(),
                von_rv_befreit: false,
            }
        })
        .collect()
}

fn muster_fall(r: &Regeln, id: &str, g: &Value, e: &Value) -> Result<(), String> {
    let w = &r.lohn;
    let mut diff = vec![];
    if id == "lohn-muster-002" {
        // Twelve months like muster-001 (catalog `verweis`).
        let datei: toml::Table = toml::from_str(
            &std::fs::read_to_string(crate::wurzel().join("tests/cases/katalog-lohn/muster-gmbh-monat.toml")).unwrap(),
        )
        .unwrap();
        let g1 = datei["fall"].as_array().unwrap()[0].get("gegeben").unwrap().clone();
        let m = monat::abrechnen(w, "NW", &muster_personen(&g1)).map_err(|x| x.message)?;
        let zwoelf = Decimal::from(12);
        let s = |f: fn(&monat::Abrechnung) -> Decimal| m.abrechnungen.iter().map(f).sum::<Decimal>() * zwoelf;
        vergleich(&mut diff, e, "loehne_und_gehaelter", s(|a| a.brutto));
        vergleich(&mut diff, e, "soziale_abgaben", s(|a| a.arbeitgeberanteil + a.umlagen));
        vergleich(&mut diff, e, "personalaufwand", s(|a| a.gesamtkosten));
        vergleich(&mut diff, e, "lohnsteuer_kz_42", s(|a| a.lohnsteuer));
        vergleich(&mut diff, e, "kirchensteuer_kz_61", s(|a| a.kirchensteuer));
        vergleich(
            &mut diff,
            e,
            "arbeitnehmeranteil_sozialversicherung",
            s(|a| a.arbeitnehmeranteil),
        );
        vergleich(
            &mut diff,
            e,
            "beitraege_und_umlagen",
            s(|a| a.arbeitnehmeranteil + a.arbeitgeberanteil + a.umlagen),
        );
        vergleich(&mut diff, e, "nettoloehne", s(|a| a.nettolohn));
        // December: the Lohnsteuer is still owed at the year end and due by the Frist of the Anmeldung.
        let kz83 = m.lohnsteuer_anmeldung.iter().find(|(k, _)| k == "83").unwrap().1;
        vergleich(
            &mut diff,
            e,
            "verbindlichkeit_lohnsteuer_und_kirchensteuer_am_2026_12_31",
            kz83,
        );
        let f = lsta_frist(r, "2026-12")?;
        if s_of(e, "lohnsteuer_dezember_faellig") != Some(f) {
            diff.push(format!("lohnsteuer_dezember_faellig: engine {f}"));
        }
        let _ = g;
        return ergebnis(diff);
    }
    let a = g.get("abrechnung").unwrap();
    let ag = g.get("arbeitgeber").unwrap();
    let land = if s(ag, "land") == Some("Nordrhein-Westfalen") {
        "NW"
    } else {
        "?"
    };
    let m = monat::abrechnen(w, land, &muster_personen(g)).map_err(|x| x.message)?;
    for soll in e
        .get("je_arbeitnehmer")
        .and_then(Value::as_array)
        .ok_or("je_arbeitnehmer")?
    {
        let nr = soll.get("nr").and_then(Value::as_integer).unwrap() as u32;
        let i = m.abrechnungen.iter().find(|x| x.nr == nr).ok_or("person")?;
        for (k, v) in [
            ("lohnsteuer", i.lohnsteuer),
            ("solidaritaetszuschlag", i.solidaritaetszuschlag),
            ("kirchensteuer", i.kirchensteuer),
            ("arbeitnehmeranteil_sozialversicherung", i.arbeitnehmeranteil),
            ("nettolohn", i.nettolohn),
            ("arbeitgeberanteil_sozialversicherung", i.arbeitgeberanteil),
            ("umlagen", i.umlagen),
            ("gesamtkosten", i.gesamtkosten),
        ] {
            vergleich(&mut diff, soll, k, v);
        }
    }
    let bn = m.beitragsnachweise.values().next().cloned().unwrap_or_default();
    for soll in e
        .get("beitragsnachweis")
        .and_then(Value::as_array)
        .ok_or("beitragsnachweis")?
    {
        let feld = s(soll, "feld").unwrap();
        let ist = bn.iter().find(|(k, _)| k == feld).map(|x| x.1).unwrap_or_default();
        vergleich(&mut diff, soll, "betrag", ist);
    }
    for soll in e
        .get("lohnsteuer_anmeldung")
        .and_then(Value::as_array)
        .ok_or("lohnsteuer_anmeldung")?
    {
        let kz = s(soll, "kz").unwrap();
        let ist = m.lohnsteuer_anmeldung.iter().find(|(k, _)| k == kz).map(|x| x.1);
        match ist {
            Some(v) => vergleich(&mut diff, soll, "wert", v),
            None => diff.push(format!("Kz {kz}: missing")),
        }
    }
    // Buchungen: the run (1, 2) and the payments of what is due (3 to 5), dated.
    let lohnzahlung = tag(s(a, "lohnzahlung").unwrap());
    let zeitraum = s(a, "zeitraum").unwrap();
    let t = fristen::sv_termine(tag(zeitraum), std::slice::from_ref(&r.kalender), Land::Nw).map_err(|x| x.message)?;
    let lsta = lsta_frist(r, zeitraum)?;
    let bn_summe = bn.last().map(|x| x.1).unwrap_or_default();
    let netto: Decimal = m.abrechnungen.iter().map(|x| x.nettolohn).sum();
    let kz83 = m.lohnsteuer_anmeldung.iter().find(|(k, _)| k == "83").unwrap().1;
    let mut ist: Vec<(u32, bool, String, Decimal)> = m
        .buchungen
        .iter()
        .map(|z| (z.nr, z.soll, z.funktion.name().to_string(), z.betrag))
        .collect();
    // The catalog's Buchung 3 to 5 carry the Soll and Haben of a payment.
    ist.extend(zahlung(
        3,
        monat::Funktion::VerbindlichkeitenSozialeSicherheit,
        bn_summe,
    ));
    ist.extend(zahlung(4, monat::Funktion::VerbindlichkeitenLohnGehalt, netto));
    ist.extend(zahlung(5, monat::Funktion::VerbindlichkeitenLohnsteuer, kz83));
    let soll = e.get("buchungen").and_then(Value::as_array).ok_or("buchungen")?;
    buchungen_vergleich(&mut diff, soll, &ist);
    let daten: BTreeMap<u32, NaiveDate> = [
        (1, lohnzahlung),
        (2, lohnzahlung),
        (3, t.faellig),
        (4, lohnzahlung),
        (5, lsta),
    ]
    .into();
    for z in soll {
        let nr = z.get("nr").and_then(Value::as_integer).unwrap() as u32;
        if s(z, "datum").map(tag) != daten.get(&nr).copied() {
            diff.push(format!("Buchung {nr}: date"));
        }
    }
    let termine = e.get("termine").ok_or("termine")?;
    if s_of(termine, "beitraege_faellig") != Some(t.faellig) || s_of(termine, "lohnsteuer_anmeldung_bis") != Some(lsta)
    {
        diff.push(format!("termine: engine {} / {lsta}", t.faellig));
    }
    let summen = e.get("summen").ok_or("summen")?;
    let su = |f: fn(&monat::Abrechnung) -> Decimal| m.abrechnungen.iter().map(f).sum::<Decimal>();
    vergleich(&mut diff, summen, "bruttoloehne", su(|a| a.brutto));
    vergleich(&mut diff, summen, "nettoloehne", su(|a| a.nettolohn));
    vergleich(&mut diff, summen, "gesamtkosten", su(|a| a.gesamtkosten));
    vergleich(&mut diff, summen, "loehne_und_gehaelter_guv_6a", su(|a| a.brutto));
    vergleich(
        &mut diff,
        summen,
        "soziale_abgaben_guv_6b",
        su(|a| a.arbeitgeberanteil + a.umlagen),
    );
    // Sum check computed by the test: the gross pay is distributed completely.
    for a in &m.abrechnungen {
        if a.lohnsteuer + a.solidaritaetszuschlag + a.kirchensteuer + a.arbeitnehmeranteil + a.nettolohn != a.brutto {
            diff.push(format!("distribution of the gross pay of {}", a.nr));
        }
    }
    ergebnis(diff)
}

fn s_of(v: &Value, k: &str) -> Option<NaiveDate> {
    s(v, k).map(tag)
}

/// The Frist of the Lohnsteuer-Anmeldung of a month (rule data `frist lohnsteuer_anmeldung`).
/// The Anmeldungszeitraum is a month (`2026-01`), a quarter (`2026-Q3`) or a year (`2026`).
pub fn lsta_frist(r: &Regeln, zeitraum: &str) -> Result<NaiveDate, String> {
    let (von, monate) = match zeitraum.split_once("-Q") {
        Some((j, q)) => (tag(&format!("{j}-{:02}", (q.parse::<u32>().unwrap() - 1) * 3 + 1)), 3),
        None if zeitraum.len() == 4 => (tag(&format!("{zeitraum}-01")), 12),
        None => (tag(zeitraum), 1),
    };
    let bis = (von + chrono::Months::new(monate)).pred_opt().unwrap();
    fristen::berechnen(
        "lohnsteuer_anmeldung",
        fristen::Zeitraum { von, bis },
        &r.frist_lsta,
        std::slice::from_ref(&r.kalender),
        Some(Land::Nw),
        false,
        von,
        decuma_commands::Sprache::De,
    )
    .map(|f| f.abgabe_bis)
    .map_err(|e| e.message)
}

/// The open points of the kb: the product refuses each with its single check, or the case states a
/// product rule that a test elsewhere proves.
fn offen_fall(r: &Regeln, id: &str, g: &Value, f: &Value) -> Result<(), String> {
    let w = &r.lohn;
    let an = g
        .get("arbeitnehmer")
        .cloned()
        .unwrap_or(Value::Table(Default::default()));
    let abgelehnt = |res: Result<(), decuma_commands::Error>| match res {
        Err(_) => Ok(()),
        Ok(()) => Err("the product computes it instead of refusing".to_string()),
    };
    match id {
        "lohn-offen-001" => abgelehnt(decuma_lohn::teilmonat::pruefen(
            w,
            &decuma_lohn::teilmonat::Fall::Lohnsteuertage,
        )),
        "lohn-offen-002" => abgelehnt(decuma_lohn::teilmonat::pruefen(
            w,
            &decuma_lohn::teilmonat::Fall::Tageslohn,
        )),
        "lohn-offen-003" => abgelehnt(decuma_lohn::teilmonat::pruefen(
            w,
            &decuma_lohn::teilmonat::Fall::KirchensteuerJeTag,
        )),
        "lohn-offen-004" => abgelehnt(decuma_lohn::teilmonat::pruefen(
            w,
            &decuma_lohn::teilmonat::Fall::Tagesfreibetrag,
        )),
        "lohn-offen-005" => {
            let e = f.get("erwartet").ok_or("erwartet")?;
            let mut diff = vec![];
            for (p, soll) in g["arbeitnehmer"]
                .as_array()
                .unwrap()
                .iter()
                .zip(e["je_arbeitnehmer"].as_array().unwrap())
            {
                let (a1, aj) = lohnsteuer::altersentlastung(w, Some(tag(s(p, "geburtsdatum").unwrap())), 2026)
                    .map_err(|x| x.message)?;
                if soll["ALTER1"].as_integer() != Some(a1 as i64)
                    || soll.get("AJAHR").is_some_and(|x| x.as_integer() != Some(aj as i64))
                {
                    diff.push(format!("{}: ALTER1 {a1}, AJAHR {aj}", s(p, "geburtsdatum").unwrap()));
                }
                if a1 == 1 {
                    let (pz, hb) = decuma_lohn::pap2026::altersentlastung_satz(aj);
                    vergleich(&mut diff, soll, "prozentsatz", pz.normalize());
                    vergleich(&mut diff, soll, "hoechstbetrag", hb);
                }
            }
            ergebnis(diff)
        }
        "lohn-offen-006" | "lohn-offen-007" | "lohn-offen-008" | "lohn-offen-009" => {
            let m = Merkmale {
                steuerklasse: an.get("steuerklasse").and_then(Value::as_integer).unwrap_or(1) as u8,
                faktor: dz(&an, "faktor"),
                kinderfreibetraege: dz(&an, "kinderfreibetraege").unwrap_or_default(),
                freibetrag_monat: dz(&an, "monatsfreibetrag").unwrap_or_default(),
                hinzurechnungsbetrag_monat: dz(&an, "hinzurechnungsbetrag_monat").unwrap_or_default(),
                ..Default::default()
            };
            abgelehnt(lohnsteuer::pruefen(&m))
        }
        "lohn-offen-020" => abgelehnt(lohnsteuer::kappung_pruefen(w)),
        "lohn-offen-021" | "lohn-offen-014" => {
            let ag = g.get("arbeitgeber");
            let (u, _) = umlagen(ag);
            let m = sv::Merkmale {
                krankenversicherung: Krankenversicherung::Keine,
                rentenversicherung: false,
                arbeitslosenversicherung: false,
                zusatzbeitragssatz: Decimal::ZERO,
                kinderlos_ueber_23: false,
                kinder_unter_25: 0,
                sachsen: false,
                beitrag_private_kv: Decimal::ZERO,
                beitrag_private_pv: Decimal::ZERO,
                geschaeftsfuehrer: true,
                beschaeftigter: an.get("beschaeftigter_im_sinne_des_7_sgb_iv").and_then(Value::as_bool),
                berufsstaendisch: false,
                beitrag_versorgungseinrichtung: Decimal::ZERO,
                versorgungswerk_firmenzahler: false,
                versorgungswerk: None,
            };
            let res = sv::beitraege(w, &m, &u, dz(&an, "arbeitslohn").unwrap_or_default(), 30);
            if id == "lohn-offen-021" {
                return abgelehnt(res.map(|_| ()));
            }
            let res = res.map_err(|x| x.message)?;
            let e = f.get("erwartet").ok_or("erwartet")?;
            let mut diff = vec![];
            for (k, z) in [
                ("umlage_u1", sv::Zweig::UmlageU1),
                ("umlage_u2", sv::Zweig::UmlageU2),
                ("insolvenzgeldumlage", sv::Zweig::Insolvenzgeldumlage),
            ] {
                let ist = res
                    .zeilen
                    .iter()
                    .find(|x| x.zweig == z)
                    .map(|x| x.arbeitgeber)
                    .ok_or(k)?;
                vergleich(&mut diff, e, k, ist);
            }
            ergebnis(diff)
        }
        "lohn-offen-010" => {
            let a = g.get("abrechnung").ok_or("abrechnung")?;
            let e = f.get("erwartet").ok_or("erwartet")?;
            let ist = lohnsteuer::kirchensteuer(
                w,
                dz(a, "bemessungsgrundlage_kirchensteuer").unwrap(),
                dz(a, "kirchensteuersatz").unwrap(),
            )
            .map_err(|x| x.message)?;
            let mut diff = vec![];
            vergleich(&mut diff, e, "kirchensteuer", ist);
            ergebnis(diff)
        }
        "lohn-offen-013" => {
            let e = f.get("erwartet").ok_or("erwartet")?;
            let mut diff = vec![];
            let (mut a, mut b6) = (Decimal::ZERO, Decimal::ZERO);
            for (soll, buchung) in e
                .get("posten")
                .and_then(Value::as_array)
                .ok_or("posten")?
                .iter()
                .zip(g.get("buchungen").and_then(Value::as_array).ok_or("buchungen")?)
            {
                let k = funktion_schluessel(s(soll, "funktion").unwrap()).ok_or("funktion")?;
                konten_vergleich(&mut diff, w, k, soll);
                let betrag = dz(buchung, "betrag").unwrap();
                if s(soll, "guv").is_some_and(|x| x.starts_with("6 a")) {
                    a += betrag
                } else {
                    b6 += betrag
                }
            }
            vergleich(&mut diff, e, "summe_guv_6a", a);
            vergleich(&mut diff, e, "summe_guv_6b", b6);
            ergebnis(diff)
        }
        // The product has no input that carries these facts (a Zuschuss paid, a promised one-off
        // payment, a Zuschuss to a Geschäftsführer, a late one-off payment, Versorgungsbezüge):
        // recorded as not expressible in abweichungen.toml, never counted as passed.
        "lohn-offen-012" | "lohn-offen-015" | "lohn-offen-016" | "lohn-offen-017" | "lohn-offen-018" => {
            Err("no input in the product".into())
        }
        // Contributions of December 2025: no rule data of 2025 in the product.
        "lohn-offen-011" => match &r.lohn_2025 {
            None => Ok(()),
            Some(_) => Err("rule data of 2025 present".into()),
        },
        // Kirchensteuer 2027 before the Bekanntmachungen: the rate of 2026 is proposed (a refusal
        // that names it), computed after one confirmation; another rate entered holds instead.
        "lohn-offen-022" => {
            let mut w = lohn_werte(2027).ok_or("no rule data 2027")?;
            let x = lohnsteuer::kirchensteuersatz(&w, "NW")
                .err()
                .ok_or("computed without a confirmation")?;
            let de = x.message_de.unwrap_or_default();
            if !de.contains("9 Prozent in Nordrhein-Westfalen") {
                return Err(format!("the Rückfrage does not propose the rate of 2026: {de}"));
            }
            let bk = Decimal::new(78241, 2);
            w.bestaetigen("kirchensteuer.satz.NW", Decimal::from(9));
            let ist =
                lohnsteuer::kirchensteuer(&w, bk, lohnsteuer::kirchensteuersatz(&w, "NW").map_err(|x| x.message)?)
                    .map_err(|x| x.message)?;
            // As lohn-offen-010: BK times rate, fractions of a cent dropped.
            if ist != Decimal::new(7041, 2) {
                return Err(format!("after the confirmation: {ist}"));
            }
            let mut w = lohn_werte(2027).unwrap();
            w.bestaetigen("kirchensteuer.satz.NW", Decimal::from(8));
            match lohnsteuer::kirchensteuersatz(&w, "NW") {
                Ok(x) if x == Decimal::from(8) => Ok(()),
                x => Err(format!("an entered rate: {x:?}")),
            }
        }
        // No code of the product calls the BMF interface: proven by the source scan in
        // crates/decuma-lohn/tests/keine_schnittstelle.rs.
        "lohn-offen-019" => Ok(()),
        _ => Err("computed with a parameter of the reservation list".into()),
    }
}

pub fn lohn_werte(jahr: i32) -> Option<Werte> {
    let alle = crate::inhalte();
    let saetze: Vec<&serde_json::Value> = alle
        .iter()
        .filter(|v| v.0 == decuma_regelwerk::Art::Lohn && v.2.year() == jahr)
        .map(|v| &v.3)
        .collect();
    (!saetze.is_empty()).then(|| Werte::aus(jahr, &saetze).unwrap())
}

/// The own payroll cases of `tests/cases/lohn` (domain `lohn`): Kirchensteuer per Land.
pub fn eigener_fall(f: &crate::Fall, r: &Regeln) -> Result<crate::Gedeckt, String> {
    let g = &f.gegeben;
    let w = &r.lohn;
    // A month run (`personen` as monat::Person) or one Lohnsteuer from Merkmale and SV status.
    let lauf = match s(g, "art") {
        Some("monat") => {
            let personen: Vec<Person> = g
                .get("personen")
                .ok_or("personen")?
                .clone()
                .try_into()
                .map_err(|x| format!("{x}"))?;
            let e = f.erwartet.as_ref();
            return match monat::abrechnen(w, s(g, "land").ok_or("land")?, &personen) {
                Err(x) => crate::ablehnung_pruefen(f, &x).map(|_| crate::Gedeckt::new()),
                Ok(_) if f.erwartet_ablehnung.is_some() => Err("computed, expected a refusal".into()),
                Ok(m) => {
                    let (e, a, mut diff) = (e.ok_or("erwartet")?, &m.abrechnungen[0], vec![]);
                    let buchung = |fu, soll| {
                        m.buchungen
                            .iter()
                            .filter(|z| z.funktion == fu && z.soll == soll)
                            .map(|z| z.betrag)
                            .sum::<Decimal>()
                    };
                    for (k, ist) in [
                        ("lohnsteuer", a.lohnsteuer),
                        ("nettolohn", a.nettolohn),
                        ("auszahlung", a.auszahlung),
                        ("gesamtkosten", a.gesamtkosten),
                        (
                            "verbindlichkeiten_lohn_gehalt",
                            buchung(monat::Funktion::VerbindlichkeitenLohnGehalt, false),
                        ),
                        (
                            "gesetzliche_soziale_aufwendungen",
                            buchung(monat::Funktion::GesetzlicheSozialeAufwendungen, true),
                        ),
                    ] {
                        vergleich(&mut diff, e, k, ist);
                    }
                    let saldo: Decimal = m
                        .buchungen
                        .iter()
                        .map(|z| if z.soll { z.betrag } else { -z.betrag })
                        .sum();
                    if !saldo.is_zero() {
                        diff.push(format!("Buchungen do not balance: {saldo}"));
                    }
                    ergebnis(diff).map(|_| crate::Gedeckt::new())
                }
            };
        }
        Some("lohnsteuer") => {
            let m: Merkmale = g
                .get("lohnsteuer")
                .ok_or("lohnsteuer")?
                .clone()
                .try_into()
                .map_err(|x| format!("{x}"))?;
            let sv_m: sv::Merkmale = g
                .get("sv")
                .ok_or("sv")?
                .clone()
                .try_into()
                .map_err(|x| format!("{x}"))?;
            let lohn = dz(g, "arbeitslohn").ok_or("arbeitslohn")?;
            Some(lohnsteuer::vorsorge(w, &sv_m, lohn).and_then(|v| {
                lohnsteuer::pap(w, &lohnsteuer::eingabe_monat(&m, &v, lohn, (0, 0))).map(|a| lohnsteuer::euro(a.LSTLZZ))
            }))
        }
        _ => None,
    };
    if let Some(l) = lauf {
        return match l {
            Err(x) => crate::ablehnung_pruefen(f, &x).map(|_| crate::Gedeckt::new()),
            Ok(_) if f.erwartet_ablehnung.is_some() => Err("computed, expected a refusal".into()),
            Ok(ist) => {
                let mut diff = vec![];
                vergleich(&mut diff, f.erwartet.as_ref().ok_or("erwartet")?, "lohnsteuer", ist);
                ergebnis(diff).map(|_| crate::Gedeckt::new())
            }
        };
    }
    let e = f.erwartet.as_ref().ok_or("erwartet")?;
    let bk = dz(g, "bemessungsgrundlage").ok_or("bemessungsgrundlage")?;
    let soll = dz(e, "kirchensteuer").ok_or("kirchensteuer")?;
    let mut gedeckt = crate::Gedeckt::new();
    for l in g.get("laender").and_then(Value::as_array).ok_or("laender")? {
        let l = l.as_str().unwrap();
        let ist = lohnsteuer::kirchensteuer(
            &r.lohn,
            bk,
            lohnsteuer::kirchensteuersatz(&r.lohn, l).map_err(|x| x.message)?,
        )
        .map_err(|x| x.message)?;
        if ist != soll {
            return Err(format!("{l}: expected {soll}, engine {ist}"));
        }
        gedeckt.insert(format!("lohn.kirchensteuer.satz.{l}"));
    }
    Ok(gedeckt)
}

/// The key of a payroll Kategorie for a function as the kb's account table names it.
fn funktion_schluessel(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    Some(match () {
        _ if n.starts_with("löhne und gehälter, sammelkonto") => "loehne_gehaelter_sammel",
        _ if n.starts_with("löhne (gewerbliche") => "loehne",
        _ if n.starts_with("gehälter (angestellte") => "gehaelter",
        _ if n.contains("geschäftsführers, der gesellschafter") => "geschaeftsfuehrergehalt",
        _ if n.contains("geschäftsführers, der nicht gesellschafter") => "geschaeftsfuehrergehalt_fremd",
        _ if n.starts_with("löhne für aushilfen") => "loehne_aushilfen",
        _ if n.starts_with("entgelt geringfügig") => "loehne_geringfuegig",
        _ if n.starts_with("einheitliche pauschsteuer") => "pauschsteuer_geringfuegig",
        _ if n.starts_with("pauschale lohnsteuer für arbeitnehmer") => "pauschale_lohnsteuer",
        _ if n.starts_with("pauschale lohnsteuer für aushilfen") => "pauschale_lohnsteuer_aushilfen",
        _ if n.starts_with("gesetzliche soziale aufwendungen") => "soziale_aufwendungen",
        _ if n.starts_with("beitrag zur gesetzlichen unfallversicherung") => "unfallversicherung",
        _ if n.starts_with("soziale abgaben für geringfügig") => "soziale_abgaben_geringfuegig",
        _ if n.starts_with("verbindlichkeiten aus lohn und gehalt") => "verbindlichkeiten_lohn_gehalt",
        _ if n.starts_with("verbindlichkeiten aus lohnsteuer") => "verbindlichkeiten_lohnsteuer",
        _ if n.starts_with("verbindlichkeiten im rahmen") => "verbindlichkeiten_soziale_sicherheit",
        _ => return None,
    })
}

fn konten_vergleich(diff: &mut Vec<String>, w: &Werte, k: &str, soll: &Value) {
    for chart in ["skr04", "skr03"] {
        let ist = w.s(&format!("konto.{chart}.lohn.{k}")).unwrap_or_default();
        if s(soll, chart).is_some_and(|x| x != ist) {
            diff.push(format!("{k} {chart}: expected {:?}, rule data {ist}", s(soll, chart)));
        }
    }
}

/// lohn-konten-001: the account table for both charts; -002: the Muster month posted in both.
fn konten_fall(r: &Regeln, id: &str, f: &Value) -> Result<(), String> {
    let w = &r.lohn;
    let e = f.get("erwartet").ok_or("erwartet")?;
    let mut diff = vec![];
    if id == "lohn-konten-001" {
        for soll in e.get("konten").and_then(Value::as_array).ok_or("konten")? {
            let name = s(soll, "funktion").unwrap();
            match funktion_schluessel(name) {
                Some(k) => konten_vergleich(&mut diff, w, k, soll),
                None => diff.push(format!("no Kategorie for {name}")),
            }
        }
        return ergebnis(diff);
    }
    if id == "lohn-konten-004" {
        return versorgungswerk_fall(r, f);
    }
    let datei: toml::Table = toml::from_str(
        &std::fs::read_to_string(crate::wurzel().join("tests/cases/katalog-lohn/muster-gmbh-monat.toml")).unwrap(),
    )
    .unwrap();
    let g1 = datei["fall"].as_array().unwrap()[0].get("gegeben").unwrap().clone();
    let m = monat::abrechnen(w, "NW", &muster_personen(&g1)).map_err(|x| x.message)?;
    let mut ist: BTreeMap<(u32, bool, String, String), Decimal> = BTreeMap::new();
    for z in &m.buchungen {
        let k = z.funktion.kategorie().trim_start_matches("lohn.");
        let k04 = w.s(&format!("konto.skr04.lohn.{k}")).map_err(|x| x.message)?;
        let k03 = w.s(&format!("konto.skr03.lohn.{k}")).map_err(|x| x.message)?;
        *ist.entry((z.nr, z.soll, k04, k03)).or_default() += z.betrag;
    }
    let mut soll: BTreeMap<(u32, bool, String, String), Decimal> = BTreeMap::new();
    for z in e.get("buchungen").and_then(Value::as_array).ok_or("buchungen")? {
        let nr = z.get("nr").and_then(Value::as_integer).unwrap() as u32;
        let betrag = dz(z, "betrag").unwrap();
        if let (Some(a), Some(b)) = (s(z, "soll_skr04"), s(z, "soll_skr03")) {
            *soll.entry((nr, true, a.into(), b.into())).or_default() += betrag;
        }
        if let (Some(a), Some(b)) = (s(z, "haben_skr04"), s(z, "haben_skr03")) {
            *soll.entry((nr, false, a.into(), b.into())).or_default() += betrag;
        }
    }
    if soll != ist {
        diff.push(format!("buchungen: expected {soll:?}, engine {ist:?}"));
    }
    let su = |f: fn(&monat::Abrechnung) -> Decimal| m.abrechnungen.iter().map(f).sum::<Decimal>();
    vergleich(&mut diff, e, "summe_guv_6a", su(|a| a.brutto));
    vergleich(&mut diff, e, "summe_guv_6b", su(|a| a.arbeitgeberanteil + a.umlagen));
    ergebnis(diff)
}

/// lohn-konten-004: the Zuschuss to a berufsständische Versorgungseinrichtung, Selbstzahler and
/// Firmenzahler, in both charts: the Zuschuss lines summed per side and Konto.
fn versorgungswerk_fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let (w, g, e) = (
        &r.lohn,
        f.get("gegeben").ok_or("gegeben")?,
        f.get("erwartet").ok_or("erwartet")?,
    );
    let personen: Vec<Person> = g["personen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            toml::from_str(&format!(
                r#"nr = {nr}
art = "angestellte"
arbeitslohn = "{lohn}"
einzugsstelle = "00000001"
lohnsteuer = {{ steuerklasse = 1 }}
sv = {{ krankenversicherung = "pflicht", rentenversicherung = false, arbeitslosenversicherung = true, zusatzbeitragssatz = "2.90", berufsstaendisch = true, beitrag_versorgungseinrichtung = "{beitrag}", versorgungswerk_firmenzahler = {firma} }}
"#,
                nr = p["nr"],
                lohn = s(g, "arbeitsentgelt").unwrap(),
                beitrag = s(g, "beitrag_versorgungswerk").unwrap(),
                firma = s(p, "zahlungsweg") == Some("Firmenzahler"),
            ))
            .unwrap()
        })
        .collect();
    let m = monat::abrechnen(w, "NW", &personen).map_err(|x| x.message)?;
    let mut diff = vec![];
    let konto = |k: &str, chart: &str| w.s(&format!("konto.{chart}.lohn.{k}")).unwrap_or_default();
    let mut ist: BTreeMap<(bool, String, String), Decimal> = BTreeMap::new();
    for z in m.buchungen.iter().filter(|z| z.text.contains("Versorgungseinrichtung")) {
        let k = z.funktion.kategorie().trim_start_matches("lohn.");
        *ist.entry((z.soll, konto(k, "skr04"), konto(k, "skr03"))).or_default() += z.betrag;
    }
    let mut soll: BTreeMap<(bool, String, String), Decimal> = BTreeMap::new();
    for z in e["buchungen"].as_array().unwrap() {
        for (seite, x) in [(true, &z["soll"]), (false, &z["haben"])] {
            *soll
                .entry((seite, s(x, "skr04").unwrap().into(), s(x, "skr03").unwrap().into()))
                .or_default() += dz(z, "betrag").unwrap();
        }
    }
    if soll != ist {
        diff.push(format!("buchungen: expected {soll:?}, engine {ist:?}"));
    }
    for (a, x) in m
        .abrechnungen
        .iter()
        .zip(e["auszahlung_mehr_als_nettolohn"].as_array().unwrap())
    {
        vergleich(&mut diff, x, "betrag", a.auszahlung - a.nettolohn);
        vergleich(
            &mut diff,
            e,
            "zuschuss",
            a.beitraege.zuschuss_versorgung.unwrap_or_default().0,
        );
    }
    for x in e["zahlungsposten_versorgungswerk"].as_array().unwrap() {
        let a = &m.abrechnungen[x["nr"].as_integer().unwrap() as usize - 1];
        vergleich(
            &mut diff,
            x,
            "betrag",
            a.versorgungswerk.as_ref().map(|v| v.betrag).unwrap_or_default(),
        );
    }
    ergebnis(diff)
}

/// The Lohnsteuer-Anmeldungszeitraum of a year (§ 41a Abs. 2 EStG).
fn lsta_fall(r: &Regeln, g: &Value, f: &Value) -> Result<(), String> {
    use decuma_lohn::monat::Grundlage;
    let grundlage = if g
        .get("betriebsstaette_bestand_im_ganzen_vorjahr")
        .and_then(Value::as_bool)
        == Some(true)
    {
        Grundlage::Vorjahr {
            lohnsteuer: dz(g, "lohnsteuer_vorjahr").unwrap(),
            monate: 12,
        }
    } else if let Some(m) = g.get("monate_des_bestehens_im_vorjahr").and_then(Value::as_integer) {
        Grundlage::Vorjahr {
            lohnsteuer: dz(g, "lohnsteuer_vorjahr").unwrap(),
            monate: m as u32,
        }
    } else {
        Grundlage::Neu {
            lohnsteuer_erster_voller_monat: dz(g, "lohnsteuer_erster_voller_kalendermonat"),
        }
    };
    let res = decuma_lohn::monat::anmeldungszeitraum(&r.lohn, &grundlage);
    let Some(e) = f.get("erwartet") else {
        return match res {
            Err(_) => Ok(()),
            Ok(x) => Err(format!("computed {x:?} instead of asking")),
        };
    };
    let (massgebend, z) = res.map_err(|x| x.message)?;
    let mut diff = vec![];
    vergleich(&mut diff, e, "massgebende_lohnsteuer", massgebend);
    let name = match z {
        decuma_lohn::befehle::Anmeldungszeitraum::Monat => "Kalendermonat",
        decuma_lohn::befehle::Anmeldungszeitraum::Vierteljahr => "Kalendervierteljahr",
        decuma_lohn::befehle::Anmeldungszeitraum::Jahr => "Kalenderjahr",
    };
    if s(e, "anmeldungszeitraum") != Some(name) {
        diff.push(format!("anmeldungszeitraum: engine {name}"));
    }
    ergebnis(diff)
}

/// The form of the Lohnsteuer-Anmeldung (lohn-lstav): its lines against the Formulardefinition
/// (rule data), Kennzahl 86 against `decuma_lohn::anmeldung::zahl_der_arbeitnehmer` (a staff
/// change is a Rückfrage with a proposal, which passes a case the catalog marks nicht_berechenbar).
fn lstav_fall(r: &Regeln, id: &str, g: &Value, f: &Value) -> Result<(), String> {
    use decuma_lohn::anmeldung::{Zahl, zahl_der_arbeitnehmer};
    use std::collections::BTreeSet;
    let mut diff = vec![];
    let e = f.get("erwartet");
    if let Some(zeilen) = e.and_then(|e| e.get("zeilen")).and_then(Value::as_array) {
        let def = r
            .roh
            .iter()
            .find(|(a, k, _)| *a == decuma_regelwerk::Art::Formulardefinition && k == "lsta")
            .ok_or("no Formulardefinition lsta")?;
        let eintraege = def.2.as_array().cloned().unwrap_or_default();
        for z in zeilen {
            let kz = s(z, "kz").unwrap_or_default();
            let Some(eintrag) = eintraege.iter().find(|x| x["schluessel"] == kz) else {
                diff.push(format!("Kennzahl {kz}: not in the Formulardefinition"));
                continue;
            };
            let zeile = z.get("zeile").and_then(Value::as_integer);
            if eintrag["zeile"].as_i64() != zeile {
                diff.push(format!(
                    "Kennzahl {kz}: zeile {} instead of {zeile:?}",
                    eintrag["zeile"]
                ));
            }
            if eintrag["bezeichnung"].as_str() != s(z, "inhalt") {
                diff.push(format!("Kennzahl {kz}: bezeichnung {}", eintrag["bezeichnung"]));
            }
        }
        return ergebnis(diff);
    }
    let personen = g
        .get("arbeitnehmer")
        .and_then(Value::as_array)
        .ok_or(format!("{id}: arbeitnehmer"))?;
    let von = tag(&format!(
        "{}-01",
        s(g, "anmeldungszeitraum").unwrap_or_default().replace("-Q1", "-01")
    ));
    let monate: Vec<BTreeSet<u32>> = (0..3)
        .map(|i| {
            let m = von + chrono::Months::new(i);
            let ende = m + chrono::Months::new(1) - chrono::Days::new(1);
            personen
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    s(p, "beschaeftigt") == Some("ganzes Vierteljahr")
                        || (s(p, "beschaeftigt_von").is_some_and(|v| tag(v) <= ende)
                            && s(p, "beschaeftigt_bis").is_none_or(|b| tag(b) >= m))
                })
                .map(|(i, p)| {
                    p.get("nr")
                        .and_then(Value::as_integer)
                        .map_or(i as u32 + 1, |n| n as u32)
                })
                .collect()
        })
        .collect();
    match (zahl_der_arbeitnehmer(&monate), s(f, "erwartet_status")) {
        (Zahl::Vorschlag(_), Some("nicht_berechenbar")) => Ok(()),
        (z, Some("nicht_berechenbar")) => Err(format!("{z:?} instead of a Rückfrage")),
        (Zahl::Bestimmt(n), _) => {
            let soll = e
                .and_then(|e| e.get("kennzahlen"))
                .and_then(Value::as_array)
                .and_then(|k| k.iter().find(|k| s(k, "kz") == Some("86")))
                .and_then(|k| s(k, "wert"))
                .ok_or(format!("{id}: Kennzahl 86"))?;
            (soll == n.to_string())
                .then_some(())
                .ok_or(format!("Kennzahl 86: {n} instead of {soll}"))
        }
        (z, _) => Err(format!("{z:?} instead of a determined number")),
    }
}

/// Payments of a payroll month (`zahlung.toml`): purpose and bank details per recipient through
/// the pure functions of `decuma_lohn::zahlung`; the due days through the Fristen of the product.
fn zahlung_fall(r: &Regeln, id: &str, g: &Value, f: &Value) -> Result<(), String> {
    use decuma_lohn::zahlung::{self as z, Einzugsstelle, Kreis, Weg};
    let jahr = g.get("jahr").and_then(Value::as_integer).unwrap_or(2026) as i32;
    let w = lohn_werte(jahr).ok_or("rule data of the year")?;
    let leer = Value::Table(Default::default());
    let ag = g.get("arbeitgeber").unwrap_or(&leer);
    let bnr = s(ag, "betriebsnummer").unwrap_or_default();
    let a = g.get("abrechnung").ok_or("abrechnung")?;
    let monat = tag(s(a, "zeitraum").unwrap());
    let kasse = |e: &Value| Einzugsstelle {
        name: s(e, "name").unwrap().into(),
        sitz: Some(Land::Nw),
        kreis: Kreis::Krankenkasse,
        // A Kasse's account as the person entered it (synthetic).
        iban: (s(e, "bankverbindung") == Some("von der Person eingetragen")).then(|| "DE79100100100000000003".into()), // leakguard: allow
        lastschriftmandat: b(e, "lastschriftmandat"),
    };
    let sv_faellig = fristen::sv_termine(monat, std::slice::from_ref(&r.kalender), Land::Nw)
        .map_err(|x| x.message)?
        .faellig;
    let mut diff = vec![];
    match id {
        "lohn-zahlung-001" => {
            let e = &g["einzugsstellen"].as_array().unwrap()[0];
            let st = kasse(e);
            let zweck = z::zweck_beitraege(bnr, st.kreis, false, monat);
            let betrag = dz(a, "beitraege_und_umlagen").unwrap();
            let Ok(Weg::Ueberweisung { empfaenger, iban }) = z::weg(&w, &st, betrag, Some(sv_faellig), Some(&zweck))
            else {
                return Err("no transfer to the Kasse".into());
            };
            let ist = [
                (empfaenger, iban == "DE79100100100000000003", zweck, betrag, sv_faellig), // leakguard: allow
                (
                    "Finanzamt".to_string(),
                    true,
                    z::zweck_lohnsteuer(s(ag, "steuernummer").unwrap(), monat),
                    dz(a, "lohnsteuer_anmeldung_kz_83").unwrap(),
                    lsta_frist(r, s(a, "zeitraum").unwrap())?,
                ),
            ];
            for (soll, (wer, konto, zweck, betrag, faellig)) in
                f["erwartet"]["zahlungen"].as_array().unwrap().iter().zip(ist)
            {
                if s(soll, "empfaenger") != Some(&wer)
                    || !konto
                    || s(soll, "verwendungszweck") != Some(&zweck)
                    || dz(soll, "betrag") != Some(betrag)
                    || s_of(soll, "faellig") != Some(faellig)
                {
                    diff.push(format!("{wer}: {zweck} {betrag} {faellig}"));
                }
            }
        }
        "lohn-zahlung-002" => {
            let mz = w.s("sv.minijob_zentrale.iban").map_err(|x| x.message)?;
            // The published account and holder are the same in both years of rule data.
            for k in ["sv.minijob_zentrale.iban", "sv.minijob_zentrale.kontoinhaber"] {
                if r.lohn.s(k).ok() != w.s(k).ok() {
                    diff.push(format!("{k} differs between 2026 and 2027"));
                }
            }
            for (v, soll) in g["varianten"]
                .as_array()
                .unwrap()
                .iter()
                .zip(f["erwartet"]["ergebnis"].as_array().unwrap())
            {
                let kreise: Vec<&str> = v["an_minijob_zentrale"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .collect();
                let beide = kreise.len() == 2;
                for (k, soll_z) in kreise.iter().zip(soll["zahlungen"].as_array().unwrap()) {
                    let (kreis, betrag) = match *k {
                        "Minijob" => (Kreis::Minijob, dz(v, "betrag_minijob").unwrap()),
                        _ => (Kreis::Knappschaft, dz(v, "betrag_knappschaft").unwrap()),
                    };
                    let st = Einzugsstelle {
                        name: "Minijob-Zentrale".into(),
                        sitz: Some(Land::Nw),
                        kreis,
                        iban: None,
                        lastschriftmandat: b(v, "lastschriftmandat"),
                    };
                    let zweck = z::zweck_beitraege(bnr, kreis, beide, monat);
                    match z::weg(&w, &st, betrag, None, Some(&zweck)) {
                        Ok(Weg::Ueberweisung { empfaenger, iban })
                            if s(soll_z, "empfaenger") == Some(&empfaenger)
                                && iban == mz
                                && s(soll_z, "verwendungszweck") == Some(&zweck)
                                && dz(soll_z, "betrag") == Some(betrag) => {}
                        _ => diff.push(format!("variant {}: {k} {zweck}", v["nr"])),
                    }
                }
            }
        }
        "lohn-zahlung-003" => {
            let st = kasse(&g["einzugsstellen"].as_array().unwrap()[0]);
            let e = &f["erwartet"];
            let ab = &e["erwartete_abbuchung"];
            // A mandate: no transfer; the item stays open and is expected as a debit on the due day.
            if !matches!(
                z::weg(&w, &st, dz(a, "beitraege_und_umlagen").unwrap(), Some(sv_faellig), None),
                Ok(Weg::Lastschrift)
            ) || s_of(ab, "tag") != Some(sv_faellig)
                || s_of(e, "tag_der_zahlung") != Some(sv_faellig)
            {
                diff.push(format!("mandate: debit expected on {sv_faellig}"));
            }
        }
        "lohn-zahlung-004" => {
            let st = kasse(&g["einzugsstellen"].as_array().unwrap()[0]);
            let zweck = z::zweck_beitraege(bnr, st.kreis, false, monat);
            return match z::weg(
                &w,
                &st,
                dz(a, "beitraege_und_umlagen").unwrap(),
                Some(sv_faellig),
                Some(&zweck),
            ) {
                Err(x) => {
                    let de = x.message_de.unwrap_or_default();
                    // The refusal shows amount, due day and purpose.
                    if ["2.277,50", "28.01.2026", "12345678 Januar 2026"]
                        .iter()
                        .all(|t| de.contains(t))
                    {
                        Ok(())
                    } else {
                        Err(format!("refusal without amount, due day or purpose: {de}"))
                    }
                }
                Ok(_) => Err("a transfer without a recorded account".into()),
            };
        }
        // Balances and open items need the books: crates/decuma-server/tests/lohn.rs (abweichungen.toml).
        _ => return Err("no runner without the books".into()),
    }
    ergebnis(diff)
}

/// The Lohnsteuerbescheinigung of a Muster GmbH person (`verweis` lohn-muster-002: twelve months
/// like lohn-muster-001) through `jahresende::nummern` over the stored form of the Abrechnungen.
fn lstb_fall(r: &Regeln, g: &Value, e: &Value) -> Result<(), String> {
    let w = &r.lohn;
    let datei: toml::Table = toml::from_str(
        &std::fs::read_to_string(crate::wurzel().join("tests/cases/katalog-lohn/muster-gmbh-monat.toml")).unwrap(),
    )
    .unwrap();
    let g1 = datei["fall"].as_array().unwrap()[0].get("gegeben").unwrap().clone();
    let personen = muster_personen(&g1);
    let nr: u32 = s(g, "verweis")
        .and_then(|v| v.rsplit(' ').next())
        .and_then(|x| x.parse().ok())
        .ok_or("verweis")?;
    let m = monat::abrechnen(w, "NW", &personen).map_err(|x| x.message)?;
    let a = m.abrechnungen.iter().find(|a| a.nr == nr).ok_or("person")?;
    let p = personen.iter().find(|p| p.nr == nr).unwrap();
    let jahr = vec![serde_json::to_value(a).unwrap(); 12];
    let (zeilen, rueckfrage) = decuma_lohn::jahresende::nummern(
        &jahr,
        p.lohnsteuer.konfession.is_some(),
        matches!(
            p.sv.krankenversicherung,
            Krankenversicherung::Pflicht | Krankenversicherung::Keine
        ),
    );
    let mut diff = vec![];
    if rueckfrage {
        diff.push("a Rückfrage in the ordinary case".to_string());
    }
    let ist: BTreeMap<&str, Option<Decimal>> = zeilen.iter().map(|z| (z.nr.as_str(), z.betrag)).collect();
    for soll in e.get("nummern").and_then(Value::as_array).ok_or("nummern")? {
        let k = s(soll, "nr").unwrap();
        if ist.get(k).copied().flatten() != dz(soll, "betrag") {
            diff.push(format!(
                "{k}: expected {:?}, engine {:?}",
                dz(soll, "betrag"),
                ist.get(k)
            ));
        }
    }
    for k in e.get("leer").and_then(Value::as_array).ok_or("leer")? {
        if ist.contains_key(k.as_str().unwrap()) {
            diff.push(format!("{k} is filled"));
        }
    }
    if let Some(x) = dz(e, "kopf_private_beitraege_monat")
        && p.lohnsteuer.private_basisbeitraege_monat != x
    {
        diff.push("private contributions in the head".into());
    }
    ergebnis(diff)
}

/// Reports to the Sozialversicherung (`meldungen.toml`): Abgabegrund, period and Frist through
/// `jahresende::personenmeldungen`, the Entgelt through the pension base of the run and
/// `entgelt_melden` (§ 5 Abs. 4 DEÜV).
/// A state of an Arbeitnehmer for the report segments: kind, start, Beitragsgruppe (KV RV ALV PV
/// digits), Personengruppe, exemption of a Minijob.
fn stand(art: &str, beginn: &str, gruppe: &str, pgr: &str, befreiung: Option<&str>) -> decuma_lohn::befehle::Stand {
    let ziffer = |i: usize| gruppe.chars().nth(i) != Some('0');
    let toml = format!(
        r#"kind = "{art}"
start = "{beginn}"
arbeitslohn = "{lohn}"
elstam_abgerufen_am = "{beginn}"
personengruppe = "{pgr}"
von_rv_befreit = {befreit}
{zugang}
lohnsteuer = {{ steuerklasse = 1 }}
sv = {{ krankenversicherung = "pflicht", rentenversicherung = {rv}, arbeitslosenversicherung = {alv}, zusatzbeitragssatz = "2.90" }}
"#,
        lohn = if art == "minijob" { "500.00" } else { "5000.00" },
        befreit = befreiung.is_some(),
        zugang = befreiung
            .map(|x| format!("rv_exemption_received_on = \"{x}\""))
            .unwrap_or_default(),
        rv = ziffer(1),
        alv = ziffer(2),
    );
    toml::from_str(&toml).unwrap()
}

/// Ab- and Anmeldung on a change (§ 12 DEÜV): the segments of the states, their keys and Frist
/// (lohn-meld-005, -006).
fn aenderung_fall(id: &str, g: &Value, e: &Value) -> Result<(), String> {
    use decuma_lohn::jahresende::{abschnitte, aenderung_frist};
    let d = |x: &str| tag(x);
    let mut diff = vec![];
    let pruefen = |diff: &mut Vec<String>, staende: Vec<(NaiveDate, decuma_lohn::befehle::Stand)>, soll: &Value| {
        let teile = abschnitte(&staende);
        let [alt, neu] = &teile[..] else {
            diff.push(format!("segments {teile:?}"));
            return;
        };
        let (ab, an) = (soll.get("abmeldung").unwrap(), soll.get("anmeldung").unwrap());
        let w = neu.anfang.unwrap();
        let tag_frist = neu.meldetag.unwrap_or(neu.von);
        let ist = [
            (s(ab, "abgabegrund"), w.grund(false).map(String::from)),
            (s(ab, "ende"), alt.bis.map(|x| x.to_string())),
            (s(an, "abgabegrund"), w.grund(true).map(String::from)),
            (s(an, "beginn"), Some(neu.von.to_string())),
            (s(ab, "beitragsgruppe"), Some(alt.beitragsgruppe.replace('-', ""))),
            (s(an, "beitragsgruppe"), Some(neu.beitragsgruppe.replace('-', ""))),
            (
                s(soll, "spaetestens"),
                Some(aenderung_frist(tag_frist, &[]).to_string()),
            ),
        ];
        for (soll, ist) in ist {
            if let Some(x) = soll
                && Some(x) != ist.as_deref()
            {
                diff.push(format!("expected {x}, engine {ist:?}"));
            }
        }
    };
    if id == "lohn-meld-007" {
        let art = |x: &Value| {
            if s(x, "art") == Some("Minijob") {
                "minijob"
            } else {
                "angestellte"
            }
        };
        for (w, soll) in g["wechsel"]
            .as_array()
            .unwrap()
            .iter()
            .zip(e["meldungen"].as_array().unwrap())
        {
            let (v, n) = (&w["vorher"], &w["nachher"]);
            let tag_ = s(w, "tag").unwrap();
            let staende = vec![
                (
                    d("2026-01-01"),
                    stand(art(v), "2026-01-01", "1111", s(v, "personengruppe").unwrap(), None),
                ),
                (
                    d(tag_),
                    stand(art(n), "2026-01-01", "1111", s(n, "personengruppe").unwrap(), None),
                ),
            ];
            if s(soll, "abmeldung") == Some("keine") {
                // Out of the Übergangsbereich: one segment, the Entgeltmeldung carries Kennzeichen 2.
                let n = abschnitte(&staende).len();
                let k = decuma_lohn::jahresende::kennzeichen_midijob(4, 8);
                if n != 1 || s(&soll["jahresmeldung_2026"], "kennzeichen_midijob") != k {
                    diff.push(format!("nr {}: {n} segments, Kennzeichen {k:?}", w["nr"]));
                }
            } else {
                pruefen(&mut diff, staende, soll);
            }
        }
        return ergebnis(diff);
    }
    if id == "lohn-meld-006" {
        let an = g.get("arbeitnehmer").ok_or("arbeitnehmer")?;
        let beginn = s(an, "beginn").unwrap();
        let st = stand("minijob", beginn, "", "109", s(g, "befreiungsantrag_zugang"));
        pruefen(&mut diff, vec![(d(beginn), st)], e);
    } else {
        for (a, soll) in g["aenderungen"]
            .as_array()
            .unwrap()
            .iter()
            .zip(e["meldungen"].as_array().unwrap())
        {
            let (v, n) = (&a["vorher"], &a["nachher"]);
            let staende = vec![
                (
                    d("2026-01-01"),
                    stand(
                        "angestellte",
                        "2026-01-01",
                        s(v, "beitragsgruppe").unwrap(),
                        s(v, "personengruppe").unwrap(),
                        None,
                    ),
                ),
                (
                    d(s(a, "tag").unwrap()),
                    stand(
                        "angestellte",
                        "2026-01-01",
                        s(n, "beitragsgruppe").unwrap(),
                        s(n, "personengruppe").unwrap(),
                        None,
                    ),
                ),
            ];
            pruefen(&mut diff, staende, soll);
        }
    }
    ergebnis(diff)
}

/// What § 1 EBV leaves open (kb, Entgeltbescheinigung, Nr. 1 to 3): Steuertage, the Kennziffer zur
/// Pflegeversicherung, the Freibetrag by year and month.
fn ebv_fall(g: &Value, e: &Value) -> Result<(), String> {
    use decuma_lohn::dokumente::{freibetrag_items, pv_kennziffer, steuertage};
    let mut diff = vec![];
    if ["abrechnung", "personen", "elstam"].iter().all(|k| g.get(*k).is_none()) {
        return Err("no input of the product for this case".into());
    }
    if let Some(a) = g.get("abrechnung") {
        let monat = tag(&format!("{}-01", s(a, "zeitraum").unwrap()));
        let bis = s(a, "beschaeftigt_bis").filter(|x| *x != "unbefristet").map(tag);
        let n = Decimal::from(steuertage(monat, tag(s(a, "beschaeftigt_von").unwrap()), bis));
        vergleich(&mut diff, e, "steuertage", n);
        vergleich(&mut diff, e, "sozialversicherungstage", n);
    }
    if let Some(ps) = g.get("personen").and_then(Value::as_array) {
        for (p, soll) in ps.iter().zip(e["kennziffer"].as_array().unwrap()) {
            let alter = p["alter"].as_integer().unwrap();
            let kinder = p["kinder_unter_25"].as_integer().unwrap() as u32;
            let kinderlos = !b(p, "elterneigenschaft_nachgewiesen") && alter >= 23;
            let ist = pv_kennziffer(kinderlos, kinder, alter < 23);
            let ok = match (s(soll, "wert"), s(soll, "angabe")) {
                (Some("keine"), Some(angabe)) => ist == angabe,
                (Some(w), _) => ist.split(' ').next() == Some(w),
                _ => false,
            };
            if !ok {
                diff.push(format!("person {}: {ist}", p["nr"]));
            }
        }
    }
    if let Some(el) = g.get("elstam") {
        let m = Merkmale {
            steuerklasse: 1,
            freibetrag_jahr: dz(el, "jahresfreibetrag").unwrap_or_default(),
            freibetrag_monat: dz(el, "monatsfreibetrag").unwrap_or_default(),
            ..Default::default()
        };
        let items = freibetrag_items(&m);
        for (k, label) in [
            ("freibetrag_jahr", "Steuerfreibetrag Jahr"),
            ("freibetrag_monat", "Steuerfreibetrag Monat"),
        ] {
            let ist = items.iter().find(|x| x.0 == label).map(|x| x.1);
            vergleich(&mut diff, e, k, ist.unwrap_or_default());
        }
    }
    ergebnis(diff)
}

/// UV-Jahresmeldung (lohn-meld-008): who gets it and the Arbeitsentgelt up to the
/// Höchstjahresarbeitsverdienst.
fn uv_fall(g: &Value, e: &Value) -> Result<(), String> {
    use decuma_lohn::jahresende::{meldepflichtig, uv_entgelt, uv_frist, uv_jahresmeldung};
    let jahr = g["jahr"].as_integer().unwrap() as i32;
    let hjav = dz(&g["traeger"], "hoechstjahresarbeitsverdienst").unwrap();
    let mut diff = vec![];
    for (p, soll) in g["personen"]
        .as_array()
        .unwrap()
        .iter()
        .zip(e["ergebnis"].as_array().unwrap())
    {
        let mut st = stand("angestellte", "2026-01-01", "1111", "101", None);
        if s(p, "status").unwrap().starts_with("Geschäftsführer ohne") {
            st.art = Art::Geschaeftsfuehrer;
            st.sv.beschaeftigter = Some(false);
            st.uv_versichert = match s(p, "unfallversichert").unwrap() {
                x if x.starts_with("ja") => Some(true),
                x if x.starts_with("nein") => Some(false),
                _ => None,
            };
        }
        let ist = uv_jahresmeldung(meldepflichtig(&st), &st);
        let ok = match (&soll["uv_jahresmeldung"], ist) {
            (Value::Boolean(b), Some(x)) => *b == x,
            (Value::String(x), None) => x == "gefragt",
            _ => false,
        };
        if !ok {
            diff.push(format!("person {}: {ist:?}", p["nr"]));
        }
        if ist == Some(true) {
            let entgelt = dz(p, "bruttolohn").unwrap() - dz(p, "beitragsfreie_bezuege").unwrap_or_default();
            vergleich(&mut diff, soll, "uv_entgelt", uv_entgelt(entgelt, hjav));
            if s(soll, "spaetestens") != Some(uv_frist(jahr).to_string().as_str()) {
                diff.push(format!("person {}: Frist {}", p["nr"], uv_frist(jahr)));
            }
        }
    }
    ergebnis(diff)
}

fn meld_fall(r: &Regeln, id: &str, g: &Value, f: &Value) -> Result<(), String> {
    if id == "lohn-meld-008" {
        return uv_fall(g, f.get("erwartet").ok_or("erwartet")?);
    }
    if id == "lohn-meld-005" || id == "lohn-meld-006" || id == "lohn-meld-007" {
        return aenderung_fall(id, g, f.get("erwartet").ok_or("erwartet")?);
    }
    use decuma_lohn::jahresende::{SvArt, entgelt_melden, personenmeldungen};
    let jahr = g.get("jahr").and_then(Value::as_integer).unwrap() as i32;
    let leer = Value::Table(Default::default());
    let an = g.get("arbeitnehmer").unwrap_or(&leer);
    let jan = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap();
    let beginn = s(an, "beginn").map(tag).unwrap_or(jan);
    let ende = s(an, "ende").map(tag);
    let meldungen = personenmeldungen(jahr, beginn, ende, ende.is_none());
    // A month of 5,000.00 through the contribution engine, insured as the Beitragsgruppe says
    // (second digit: pension insurance).
    let gruppe = s(an, "beitragsgruppe").unwrap_or("1111");
    let p = sv::Merkmale {
        krankenversicherung: Krankenversicherung::Pflicht,
        rentenversicherung: gruppe.chars().nth(1) != Some('0'),
        arbeitslosenversicherung: gruppe.chars().nth(2) != Some('0'),
        zusatzbeitragssatz: Decimal::new(290, 2),
        kinderlos_ueber_23: true,
        kinder_unter_25: 0,
        sachsen: false,
        beitrag_private_kv: Decimal::ZERO,
        beitrag_private_pv: Decimal::ZERO,
        geschaeftsfuehrer: false,
        beschaeftigter: None,
        berufsstaendisch: false,
        beitrag_versorgungseinrichtung: Decimal::ZERO,
        versorgungswerk_firmenzahler: false,
        versorgungswerk: None,
    };
    let x = sv::beitraege(&r.lohn, &p, &Umlagen::default(), Decimal::new(5000, 0), 30).map_err(|x| x.message)?;
    let rv: Decimal = x
        .zeilen
        .iter()
        .filter(|z| z.zweig == sv::Zweig::Rentenversicherung)
        .map(|z| z.bemessungsgrundlage)
        .sum::<Decimal>()
        * Decimal::from(12);
    if id == "lohn-meld-004" {
        // No Entgelt proposed without pension insurance.
        return match decuma_lohn::jahresende::meldung_entgelt(rv) {
            None => Ok(()),
            Some(v) => Err(format!("proposed {v}")),
        };
    }
    let e = f.get("erwartet").ok_or("erwartet")?;
    let grund = s(e, "abgabegrund").unwrap();
    let m = meldungen
        .iter()
        .find(|m| m.grund == grund)
        .ok_or(format!("no report {grund}: {meldungen:?}"))?;
    let mut diff = vec![];
    if s_of(e, "zeitraum_beginn") != Some(m.von)
        || s(e, "zeitraum_ende").map(|x| (!x.is_empty()).then(|| tag(x))) != Some(m.bis)
        || s_of(e, "frist") != Some(m.frist)
    {
        diff.push(format!("{m:?}"));
    }
    if e.get("jahresmeldung_2026").and_then(Value::as_bool) == Some(false)
        && meldungen.iter().any(|m| m.art == SvArt::Jahresmeldung)
    {
        diff.push("a Jahresmeldung beside the Abmeldung".into());
    }
    // The proposal of the reports without a confirmed group (no Besonderheit in the case).
    if s(e, "personengruppe").is_some_and(|x| x != "101") {
        diff.push("personengruppe".into());
    }
    if id == "lohn-meld-002" {
        // Twelve months of 5,000.00 (capped at the Bemessungsgrenze by the engine).
        vergleich(
            &mut diff,
            e,
            "entgelt",
            decuma_lohn::jahresende::meldung_entgelt(rv).unwrap_or_default(),
        );
        if s(e, "beitragsgruppe") != Some(x.beitragsgruppe.replace('-', "").as_str()) {
            diff.push(format!("beitragsgruppe {}", x.beitragsgruppe));
        }
    }
    if id == "lohn-meld-003" {
        for (v, soll) in g["varianten"]
            .as_array()
            .unwrap()
            .iter()
            .zip(e["ergebnis"].as_array().unwrap())
        {
            vergleich(
                &mut diff,
                soll,
                "entgelt",
                entgelt_melden(dz(v, "rv_entgelt_im_zeitraum").unwrap()),
            );
        }
    }
    ergebnis(diff)
}

/// The social insurance entries of a self-employed person in the calendar (#214, lohn-selbst-*;
/// decuma_verwaltung::pflichten::sozialversicherung). The texts are Hinweise: each pension duty
/// says "möglicherweise", no entry states a contribution amount.
fn selbst_fall(r: &Regeln, id: &str, g: &Value, f: &Value) -> Result<(), String> {
    use decuma_verwaltung::pflichten::{self as p, PensionGroup as G};
    // Contributions (-001, -006) and their booking (-007, #213) are not built (abweichungen.toml).
    if matches!(id, "lohn-selbst-001" | "lohn-selbst-006" | "lohn-selbst-007") {
        return Err("not built".into());
    }
    let w = crate::katalog_verwaltung::werte(r, "pflichten");
    let leer = Value::Table(Default::default());
    let a = g.get("angaben_der_person").unwrap_or(&leer);
    let gruppe = s(a, "gruppe_2_sgb_vi").unwrap_or_default();
    let gruppen = match () {
        _ if gruppe.starts_with("Nr. 1,") => vec![G::Teaching],
        _ if gruppe.starts_with("Nr. 9,") => vec![G::OneClient],
        _ if s(a, "taetigkeit").is_some_and(|t| t.contains("künstlerisch")) => vec![G::ArtistOrPublicist],
        _ => vec![],
    };
    let mut angaben = p::Selbststaendig {
        gruppen: Some(gruppen),
        versicherte_arbeitnehmer: a
            .get("versicherungspflichtige_arbeitnehmer")
            .and_then(Value::as_integer)
            .unwrap_or(0)
            > 0,
        beginn: s(g, "beginn_der_taetigkeit").map(tag),
        kuenstlerisch_seit: s(g, "erstmalige_aufnahme").map(tag),
        arbeitseinkommen: None,
        ksk_versichert: None,
        ganzes_jahr: true,
        // lohn-selbst-008 asks whether she is scheinselbständig: the Statusfeststellung is shown.
        statusfrage: g.get("frage_der_person").is_some(),
    };
    let sv = |a: &p::Selbststaendig, jahr: i32| p::sozialversicherung(&w, jahr, a, decuma_commands::Sprache::De);
    let mut diff = vec![];
    let k = sv(&angaben, 2026);
    let finde = |k: &[p::Eintrag], id: &str| k.iter().find(|x| x.id == id).cloned();
    let text = |x: &p::Eintrag| {
        format!(
            "{} {}",
            x.hinweis.as_deref().unwrap_or_default(),
            x.grund.as_deref().unwrap_or_default()
        )
    };
    for x in &k {
        let t = text(x);
        if t.contains("rentenversicherungspflichtig") && !t.contains("möglicherweise rentenversicherungspflichtig") {
            diff.push(format!("{}: states the duty as a finding", x.id));
        }
        if t.contains("Beratung") {
            diff.push(format!("{}: Beratung", x.id));
        }
    }
    let e = f.get("erwartet").unwrap_or(&leer);
    let meldung =
        finde(&k, "rentenversicherung").filter(|x| x.eintrag && x.pflicht == "Meldung an die Rentenversicherung");
    match e.get("aufgabe") {
        Some(Value::Table(t)) => match &meldung {
            Some(m) if m.datum == s(&Value::Table(t.clone()), "erinnerung").map(tag) => {}
            m => diff.push(format!("Meldung: {m:?}")),
        },
        Some(_) if meldung.is_some() => diff.push(format!("a Meldung where none is due: {meldung:?}")),
        _ => {}
    }
    if let Some(bis) = s(e, "halber_regelbeitrag_moeglich_bis") {
        let t = meldung.as_ref().map(text).unwrap_or_default();
        if !t.contains(&format!(
            "Bis {} ist der halbe Regelbeitrag möglich",
            tag(bis).format("%d.%m.%Y")
        )) {
            diff.push(format!("halber Regelbeitrag: {t}"));
        }
    }
    if let Some(soll) = e.get("befreiung_existenzgruender_angeboten").and_then(Value::as_bool) {
        let b = finde(&k, "rentenversicherung_befreiung");
        if b.is_some() != soll {
            diff.push(format!("Befreiung: {b:?}"));
        }
        if let Some(b) = b.filter(|_| s(e, "befreiung_endet").is_some()) {
            let t = text(&b);
            // "drei Jahre nach dem 2026-04-01"; retroactive only on request within three months.
            // No computed end day; Satz 2 and 3 and the route after 58 in the same text (-003).
            if !t.contains("also 3 Jahre nach diesem Tag")
                || !t.contains("01.04.2026")
                || !t.contains("innerhalb von 3 Monaten")
                || !t.contains("Satz 2 und 3")
                || !t.contains("58. Lebensjahres")
                || !t.contains("Befreiungsbescheid")
                || b.datum
                    != angaben
                        .beginn
                        .map(|d| d + chrono::Months::new(3) - chrono::Days::new(1))
            {
                diff.push(format!("Befreiung: {b:?}"));
            }
        }
    }
    if e.get("hinweis_statusfeststellung").and_then(Value::as_bool) == Some(true) || id == "lohn-selbst-008" {
        match finde(&k, "statusfeststellung") {
            Some(x)
                if text(&x).contains("stellt Decuma nicht fest")
                    && text(&x).contains("§ 7a Abs. 5 SGB IV")
                    && text(&x).contains("Deutsche Rentenversicherung Bund")
                    && x.datum == Some(tag("2026-04-30")) => {}
            x => diff.push(format!("Statusfeststellung: {x:?}")),
        }
    }
    // Optional applications: on their day, flagged voluntary, with the consequence instead of "missed".
    for a in e.get("antragsfristen").and_then(Value::as_array).into_iter().flatten() {
        let art = s(a, "art").unwrap_or_default();
        let id = if art.starts_with("Statusfeststellung") {
            "statusfeststellung"
        } else {
            "rentenversicherung_befreiung"
        };
        let soll = a.get("freiwillig").and_then(Value::as_bool) == Some(true);
        match finde(&k, id) {
            Some(x) if x.datum == s(a, "erinnerung").map(tag) && x.freiwillig == soll && x.folge.is_some() => {}
            x => diff.push(format!("{art}: {x:?}")),
        }
    }
    if let Some(gruppen) = e
        .get("hinweis_nennt_nicht_abgefragte_gruppen")
        .and_then(Value::as_array)
    {
        let t = finde(&k, "rentenversicherung").map(|x| text(&x)).unwrap_or_default();
        for g in gruppen.iter().filter_map(Value::as_str) {
            // "Küstenschiffer und Küstenfischer" is named as one group.
            if !t.contains(g) {
                diff.push(format!("not-asked group {g}: {t}"));
            }
        }
    }
    if id == "lohn-selbst-004" {
        match finde(&k, "rentenversicherung") {
            Some(x)
                if !x.eintrag
                    && text(&x).contains("keine Rentenversicherungspflicht kraft Gesetzes")
                    && text(&x).contains("innerhalb von 5 Jahren") => {}
            x => diff.push(format!("§ 4 Abs. 2: {x:?}")),
        }
        if k.iter().any(|x| x.eintrag) {
            diff.push(format!("entries where none is due: {k:?}"));
        }
    }
    for (eingabe, soll) in g
        .get("eingaben")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .zip(e.get("ergebnisse").and_then(Value::as_array).into_iter().flatten())
    {
        angaben.arbeitseinkommen = dz(eingabe, "voraussichtliches_arbeitseinkommen");
        angaben.ksk_versichert = eingabe.get("derzeit_ksk_versichert").and_then(Value::as_bool);
        angaben.ganzes_jahr = eingabe.get("ganzes_jahr_taetig").and_then(Value::as_bool) != Some(false);
        let jahr = eingabe.get("jahr").and_then(Value::as_integer).unwrap_or(2026) as i32;
        let x = finde(&sv(&angaben, jahr), "kuenstlersozialkasse");
        let ksk = s(soll, "versicherungspflicht_ksk").unwrap_or_default();
        let ok = match &x {
            Some(x) if ksk.starts_with("möglich") => {
                x.eintrag
                    && text(x).contains("möglicherweise über die Künstlersozialkasse")
                    && (!ksk.contains("Berufsanfänger") || text(x).contains("Berufsanfänger"))
                    && (!ksk.contains("bestehende Versicherung") || text(x).contains("§ 3 Abs. 3 KSVG"))
                    && (!ksk.contains("herabgesetzt") || text(x).contains("herabgesetzt"))
                    && (s(soll, "entscheidung") != Some("Künstlersozialkasse")
                        || text(x).contains("entscheidet die Künstlersozialkasse"))
                    && (s(soll, "beitragsanteil_der_person") != Some("Hälfte")
                        || text(x).contains("die Hälfte der Beiträge"))
                    && (s(soll, "faelligkeit").is_none() || text(x).contains("am Fünften des Folgemonats"))
            }
            Some(x) if ksk.starts_with("voraussichtlich versicherungsfrei") => {
                !x.eintrag
                    && text(x).contains("voraussichtlich versicherungsfrei")
                    && text(x).contains("3.900")
                    && (soll
                        .get("hinweis_verlaengerung_berufsanfaengerzeit")
                        .and_then(Value::as_bool)
                        != Some(true)
                        || text(x).contains("§ 3 Abs. 2 Satz 2 KSVG"))
                    && text(x).contains("entscheidet die Künstlersozialkasse")
            }
            _ => false,
        };
        if !ok {
            diff.push(format!("{jahr}: {x:?}"));
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}
