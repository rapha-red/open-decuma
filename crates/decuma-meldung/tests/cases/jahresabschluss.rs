//! The own cases of the year-end (tests/cases/jahresabschluss/): the Steuerrückstellungen with a
//! loss carried forward and the proposal of the Vortrag from the previous year's books, against the
//! pure module decuma_abschluss::steuern with the rule data of the year.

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

/// The line of the official form beside a line of a scheme (rule data abschluss formularzeilen).
fn formularzeile(f: &crate::Fall, r: &Regeln) -> Result<crate::Gedeckt, String> {
    let g = &f.gegeben;
    let s = |k: &str| g.get(k).and_then(Value::as_str).ok_or(k.to_string());
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == decuma_regelwerk::Art::Abschluss && k == "formularzeilen")
        .ok_or("abschluss formularzeilen")?;
    let ist =
        decuma_erklaerung::ertrag_befehle::formularzeile(v.as_array().ok_or("eintraege")?, s("art")?, s("zeile")?)
            .unwrap_or_default();
    let soll = f
        .erwartet
        .as_ref()
        .and_then(|e| e.get("formularzeile"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if ist == soll {
        Ok(crate::Gedeckt::new())
    } else {
        Err(format!("{ist:?}, expected {soll:?}"))
    }
}

pub fn fall(f: &crate::Fall, r: &Regeln) -> Result<crate::Gedeckt, String> {
    if f.id.starts_with("jahresabschluss.formularzeile.") {
        return formularzeile(f, r);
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
    let ist: Vec<(&str, Option<Betrag>)> = if g.get("vorjahr_vortrag").is_some() {
        let e = wert(g, "vorjahr_ergebnis_vor_ertragsteuern")?.ok_or("vorjahr_ergebnis_vor_ertragsteuern")?;
        let v = wert(g, "vorjahr_vortrag")?.ok_or("vorjahr_vortrag")?;
        let rueck = g
            .get("vorjahr_ruecktrag_moeglich")
            .and_then(Value::as_bool)
            .ok_or("vorjahr_ruecktrag_moeglich")?;
        vec![
            (
                "vorschlag_koerperschaftsteuer",
                steuern::verbleibend(v, e, &s.verlustabzug, rueck),
            ),
            (
                "vorschlag_gewerbesteuer",
                steuern::verbleibend(v, e, &s.gewerbeverlust, false),
            ),
        ]
    } else {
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
