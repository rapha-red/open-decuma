//! Runner of the domain `ausgaben` (Books 4 block 3): the Kleindifferenz offer; and the limits of
//! the rule data `grenze` `gwg` for the catalog runner of `jahresabschluss`.

use decuma_buchhaltung::anlage::{Grenzen, Rundung, Wahl};
use decuma_core::Betrag;
use decuma_regelwerk::Art;
use serde::Deserialize;

use crate::regeln::Regeln;
use crate::{Fall, Gedeckt};

/// The limits of the rule data `grenze` `gwg`.
pub fn grenzen(r: &Regeln) -> Grenzen {
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Grenze && k == "gwg")
        .expect("grenze gwg");
    let g = |s: &str| -> Betrag {
        v.as_array().unwrap().iter().find(|e| e["schluessel"] == s).unwrap()["betrag"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    };
    let rundung = v
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["schluessel"] == "rundung_fuenftel")
        .unwrap()["wert"]
        .as_str()
        .and_then(Rundung::aus)
        .unwrap();
    Grenzen {
        aufwand: g("aufwand"),
        gwg: g("gwg"),
        sammelposten: g("sammelposten"),
        rundung,
    }
}

pub fn wahl(s: &str) -> Option<Wahl> {
    match s.to_lowercase().as_str() {
        "sofortabzug" => Some(Wahl::Sofortabzug),
        "sammelposten" => Some(Wahl::Sammelposten),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rest {
    rest: Betrag,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Angebot {
    angebot: bool,
}

fn kleindifferenz(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    let g: Rest = crate::gegeben(f)?;
    let e: Angebot = crate::erwartet(f)?;
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Grenze && k == "kleindifferenz")
        .ok_or("grenze kleindifferenz")?;
    let grenze: Betrag = v[0]["betrag"].as_str().ok_or("betrag")?.parse().map_err(|_| "betrag")?;
    let ist = decuma_buchhaltung::ausgaben::rest_erlassen_anbieten(g.rest, grenze);
    if ist == e.angebot {
        Ok(Gedeckt::new())
    } else {
        Err(format!("offer {ist}, expected {}", e.angebot))
    }
}

/// The value of entry `schluessel` of the rule data `grenze` `kennung`.
fn grenze(r: &Regeln, kennung: &str, schluessel: &str) -> Result<Betrag, String> {
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Grenze && k == kennung)
        .ok_or(format!("grenze {kennung}"))?;
    v.as_array()
        .into_iter()
        .flatten()
        .find(|e| e["schluessel"] == schluessel)
        .and_then(|e| e["betrag"].as_str()?.parse().ok())
        .ok_or(format!("grenze {kennung} {schluessel}"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Brutto {
    brutto: Betrag,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Kleinbetrag {
    kleinbetrag: bool,
}

fn kleinbetragsrechnung(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    let g: Brutto = crate::gegeben(f)?;
    let e: Kleinbetrag = crate::erwartet(f)?;
    let limit = grenze(r, "kleinbetragsrechnung", "gesamtbetrag")?;
    let ist = decuma_buchhaltung::rechnungspruefung::pruefen(&Default::default(), g.brutto, limit).kleinbetrag;
    if ist == e.kleinbetrag {
        Ok(Gedeckt::new())
    } else {
        Err(format!("kleinbetrag {ist}, expected {}", e.kleinbetrag))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Format {
    leistung: chrono::NaiveDate,
    ausgestellt: chrono::NaiveDate,
    brutto: Betrag,
    #[serde(default)]
    strukturiert: bool,
    #[serde(default = "ja")]
    inland: bool,
}

fn ja() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Steuer {
    #[serde(default)]
    netto: Option<Betrag>,
    #[serde(default)]
    brutto: Option<Betrag>,
    steuersatz: Betrag,
    steuer: Betrag,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Aussteller {
    #[serde(default)]
    ust_idnr: Option<String>,
    #[serde(default)]
    waehrung: Option<String>,
}

/// The checks of an incoming invoice (#124): format, § 14c, signs of an issuer abroad.
fn eingang(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::eingang::{Feld, Felder, ZeileFelder, Zustand};
    use decuma_buchhaltung::rechnungspruefung as rp;
    fn feld<T>(wert: T) -> Option<Feld<T>> {
        Some(Feld {
            wert,
            zustand: Zustand::Gelesen,
        })
    }
    let e: toml::Value = crate::erwartet(f)?;
    let (ist, soll) = if f.id.contains(".format_") {
        let g: Format = crate::gegeben(f)?;
        let b = rp::format_befund(
            &crate::einnahmen::uebergang(r),
            g.inland,
            None,
            g.strukturiert,
            g.leistung,
            g.ausgestellt,
            g.brutto,
        );
        (
            serde_json::to_value(b).unwrap().as_str().unwrap().to_string(),
            e.get("befund"),
        )
    } else if f.id.contains(".steuer_") {
        let g: Steuer = crate::gegeben(f)?;
        let z = ZeileFelder {
            netto: g.netto.and_then(feld),
            brutto: g.brutto.and_then(feld),
            steuersatz: feld(g.steuersatz),
            steuer: feld(g.steuer),
            ..Default::default()
        };
        (rp::steuer_nicht_zu_hoch(&z).to_string(), e.get("nicht_zu_hoch"))
    } else {
        let g: Aussteller = crate::gegeben(f)?;
        let x = Felder {
            aussteller_steuernummer: g.ust_idnr.and_then(feld),
            waehrung: g.waehrung.and_then(feld),
            ..Default::default()
        };
        (rp::ausland_moeglich(&x).to_string(), e.get("ausland_moeglich"))
    };
    let soll = soll.map(|v| v.as_str().map_or_else(|| v.to_string(), String::from));
    if soll.as_deref() == Some(ist.as_str()) {
        Ok(Gedeckt::new())
    } else {
        Err(format!("{ist}, expected {soll:?}"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mitbenutzung {
    #[serde(default)]
    gesellschaft: bool,
    art: decuma_buchhaltung::ausgaben::Nutzungsart,
    #[serde(default)]
    zuordnung: Option<decuma_buchhaltung::ausgaben::Zuordnung>,
    unternehmensanteil: Betrag,
    netto: Betrag,
    vorsteuer: Betrag,
}

/// Mixed use at capture (kb gemischte-nutzung-und-unentgeltliche-wertabgabe.md).
fn mitbenutzung(f: &Fall) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::ausgaben::{self as a, Mitbenutzung as M};
    let g: Mitbenutzung = crate::gegeben(f)?;
    let e: toml::Value = crate::erwartet(f)?;
    let t = |k: &str| e.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let wer = if g.gesellschaft {
        a::Wer::Gesellschaft
    } else {
        a::Wer::Einzelunternehmer
    };
    let ist = match a::mitbenutzung(wer, g.art, g.unternehmensanteil, g.zuordnung) {
        Err(c) => ("abgelehnt", c.to_string()),
        Ok(M::OhneVorsteuer) => ("behandlung", "ohne_vorsteuer".into()),
        Ok(M::Privat) => ("behandlung", "privat".into()),
        Ok(M::Ganz(p)) => ("wertabgabe", format!("{p}")),
        Ok(M::Anteilig(p)) => {
            let (n, v, x) = a::anteil_aufteilen(g.netto, g.vorsteuer, p);
            ("anteilig", format!("{n} {v} {x}"))
        }
    };
    let soll = match ist.0 {
        "anteilig" => format!(
            "{} {} {}",
            t("netto").unwrap_or_default(),
            t("vorsteuer").unwrap_or_default(),
            t("entnahme").unwrap_or_default()
        ),
        k => t(k).unwrap_or_default(),
    };
    if soll == ist.1 {
        Ok(Gedeckt::new())
    } else {
        Err(format!("{} {}, expected {soll}", ist.0, ist.1))
    }
}

pub fn fall(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    match f.id.split('.').nth(1) {
        Some("mitbenutzung") => mitbenutzung(f),
        Some("kleinbetragsrechnung") => kleinbetragsrechnung(f, r),
        Some("eingang") => eingang(f, r),
        _ => kleindifferenz(f, r),
    }
}
