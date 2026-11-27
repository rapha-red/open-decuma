//! The own cases of the year-end (tests/cases/jahresabschluss/): the Steuerrückstellungen with a
//! loss carried forward, against the pure module decuma_abschluss::steuern with the rule data of the year.

use decuma_abschluss::steuern::{self, Eingaben};
use decuma_core::Betrag;
use toml::Value;

use crate::regeln::Regeln;

/// A given amount; "offen" is an Angabe not answered.
fn wert(g: &Value, k: &str) -> Result<Option<Betrag>, String> {
    match g.get(k).and_then(Value::as_str) {
        Some("offen") => Ok(None),
        Some(x) => x.parse().map(Some).map_err(|e| format!("{k}: {e}")),
        None => Err(format!("gegeben {k}")),
    }
}

/// The lines of the official forms beside a row of a Meldung (rule data abschluss formularzeilen
/// with its Nachträge), with the Angaben that choose a line (`angaben`) and the questions left open.
fn formularzeile(f: &crate::Fall, r: &Regeln) -> Result<crate::Gedeckt, String> {
    let g = &f.gegeben;
    let s = |k: &str| g.get(k).and_then(Value::as_str).ok_or(k.to_string());
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == decuma_regelwerk::Art::Abschluss && k == "formularzeilen")
        .ok_or("abschluss formularzeilen")?;
    let leer = Value::Table(Default::default());
    let a = g.get("angaben").unwrap_or(&leer);
    let angaben = decuma_erklaerung::ertrag_befehle::Blattangaben {
        kapitalertragsteuer_angerechnet: false,
        nebenleistungen: a
            .get("nebenleistungen")
            .and_then(Value::as_str)
            .and_then(|x| x.parse().ok()),
        investitionsabzug_jahr: a.get("investitionsabzug_jahr").and_then(Value::as_integer),
        einlagen_geleistet: a.get("einlagen_geleistet").and_then(Value::as_bool),
        steuerbilanz_abweichend: a.get("steuerbilanz_abweichend").and_then(Value::as_bool) == Some(true),
        einlagen_offen_abgesetzt: false,
    };
    let wert: Betrag = g
        .get("wert")
        .and_then(Value::as_str)
        .unwrap_or("1.00")
        .parse()
        .map_err(|_| "wert")?;
    let mut z = vec![decuma_erklaerung::jahr_meldung::Zeile {
        schluessel: s("zeile")?.into(),
        nr: None,
        bezeichnung: String::new(),
        formularzeile: None,
        formular: vec![],
        herkunft: "berechnet".into(),
        wert: Some(wert),
    }];
    let fragen =
        decuma_erklaerung::ertrag_befehle::formular(v.as_array().ok_or("eintraege")?, s("art")?, &mut z, &angaben);
    let ist = z[0].formularzeile.clone().unwrap_or_default();
    let e = f.erwartet.as_ref();
    let soll = e
        .and_then(|e| e.get("formularzeile"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let soll_fragen: Vec<&str> = e
        .and_then(|e| e.get("fragen"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if ist == soll && fragen == soll_fragen {
        Ok(crate::Gedeckt::new())
    } else {
        Err(format!("{ist:?} {fragen:?}, expected {soll:?} {soll_fragen:?}"))
    }
}

pub fn fall(f: &crate::Fall, r: &Regeln) -> Result<crate::Gedeckt, String> {
    if f.id.starts_with("jahresabschluss.formularzeile.") {
        return formularzeile(f, r);
    }
    if f.id.starts_with("jahresabschluss.ebilanz_bereich.") {
        return crate::katalog_jahreserklaerung::ebilanz_bereich(f);
    }
    if f.id.starts_with("jahresabschluss.anlageart.") {
        let e = f.erwartet.as_ref().ok_or("erwartet")?;
        let art = f.gegeben.get("art").and_then(Value::as_str).ok_or("art")?;
        return crate::katalog_jahresabschluss::anlageart(r, art, e).map(|_| crate::Gedeckt::new());
    }
    let g = &f.gegeben;
    let jahr = g.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
    let r = crate::katalog_jahresabschluss::jahr(jahr);
    let s = &r.saetze;
    let ist: Vec<(&str, Option<Betrag>)> = {
        let erg = steuern::berechnen(
            &Eingaben {
                ergebnis_vor_ertragsteuern: wert(g, "ergebnis_vor_ertragsteuern")?.ok_or("ergebnis")?,
                hebesatz: wert(g, "hebesatz")?,
                verlustvortrag: wert(g, "verlustvortrag_koerperschaftsteuer")?,
                fehlbetrag: wert(g, "verlustvortrag_gewerbesteuer")?,
                ..Default::default()
            },
            s,
        );
        let gw = erg.gewerbesteuer.as_ref();
        vec![
            ("verlustabzug", erg.verlustabzug),
            ("kuerzung_gewerbeverlust", erg.kuerzung_gewerbeverlust),
            ("zu_versteuerndes_einkommen", erg.zu_versteuerndes_einkommen),
            (
                "rueckstellung_koerperschaftsteuer",
                erg.rueckstellung_koerperschaftsteuer,
            ),
            (
                "rueckstellung_solidaritaetszuschlag",
                erg.rueckstellung_solidaritaetszuschlag,
            ),
            ("gewerbeertrag", gw.map(|g| g.gewerbeertrag)),
            ("steuermessbetrag", gw.map(|g| g.steuermessbetrag)),
            ("rueckstellung_gewerbesteuer", erg.rueckstellung_gewerbesteuer),
        ]
    };
    let e = f.erwartet.as_ref().ok_or("erwartet")?;
    let mut diff = vec![];
    for k in e.as_table().ok_or("erwartet")?.keys() {
        let soll = wert(e, k)?;
        let ist = ist.iter().find(|x| x.0 == k).ok_or(format!("no value {k}"))?.1;
        if soll != ist {
            diff.push(format!("{k}: expected {soll:?}, engine {ist:?}"));
        }
    }
    if !diff.is_empty() {
        return Err(diff.join("; "));
    }
    Ok(crate::Gedeckt::new())
}
