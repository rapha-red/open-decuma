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
    #[serde(default)]
    brutto: Option<Betrag>,
    /// Belegdaten (flat) whose gross total is meant instead.
    #[serde(default)]
    felder: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Kleinbetrag {
    /// Left out where only the gross total is the case (§ 33 UStDV does not apply, § 33 Satz 3 UStDV).
    #[serde(default)]
    kleinbetrag: Option<bool>,
    #[serde(default)]
    brutto: Option<Betrag>,
}

fn kleinbetragsrechnung(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    let g: Brutto = crate::gegeben(f)?;
    let e: Kleinbetrag = crate::erwartet(f)?;
    let limit = grenze(r, "kleinbetragsrechnung", "gesamtbetrag")?;
    let brutto = match (g.brutto, &g.felder) {
        (Some(b), None) => b,
        (None, Some(x)) => {
            let x: decuma_buchhaltung::eingang::Felder =
                serde_json::from_value(als_feld(x)).map_err(|x| format!("felder: {x}"))?;
            if x.brutto_gesamt() != Some(decuma_buchhaltung::rechnungspruefung::brutto_der_felder(&x)) {
                return Err(format!("the two gross totals differ: {:?}", x.brutto_gesamt()));
            }
            decuma_buchhaltung::rechnungspruefung::brutto_der_felder(&x)
        }
        _ => return Err("give brutto or felder".into()),
    };
    let ist = decuma_buchhaltung::rechnungspruefung::pruefen(&Default::default(), brutto, limit).kleinbetrag;
    if e.kleinbetrag.is_none_or(|k| k == ist) && e.brutto.is_none_or(|b| b == brutto) {
        Ok(Gedeckt::new())
    } else {
        Err(format!(
            "kleinbetrag {ist} (gross {brutto}), expected {:?} (gross {:?})",
            e.kleinbetrag, e.brutto
        ))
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
    /// Read as the issuer's Steuernummer.
    #[serde(default)]
    ust_idnr: Option<String>,
    /// Read into its own field (or moved there from the Steuernummer).
    #[serde(default)]
    issuer_ust_idnr: Option<String>,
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
            issuer_ust_idnr: g.issuer_ust_idnr.and_then(feld),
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Gelesen {
    felder: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Befund {
    codes: Vec<String>,
    #[serde(default)]
    belegart: Option<String>,
    #[serde(default)]
    vorschlag: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wirtschaftsgut {
    zeile: ProposedLine,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposedLine {
    kategorie: String,
    netto: Option<Betrag>,
    steuersatz: Option<Betrag>,
    steuer: Option<Betrag>,
    brutto: Option<Betrag>,
    #[serde(default)]
    zeitraum: bool,
    #[serde(default)]
    positionen: Vec<Betrag>,
    /// The net shipping, assembly and other incidental costs in lines of their own Kategorie.
    versand: Option<Betrag>,
    beschreibung: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frage {
    frage: bool,
    vorschlag: Option<String>,
}

/// Whether a proposed line may be an asset (anlage::may_be_asset).
fn wirtschaftsgut(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::anlage::{AssetLine, CONSUMPTION, MayBeAsset, ONGOING, may_be_asset};
    use decuma_buchhaltung::eingang::{Feld, PositionFelder, ZeileFelder, Zustand};
    let g: Wirtschaftsgut = crate::gegeben(f)?;
    let e: Frage = crate::erwartet(f)?;
    fn feld<T>(wert: T) -> Feld<T> {
        Feld {
            wert,
            zustand: Zustand::Gelesen,
        }
    }
    let l = g.zeile;
    let positions: Vec<PositionFelder> = l
        .positionen
        .iter()
        .map(|b| PositionFelder {
            text: feld("Position".into()),
            steuersatz: l.steuersatz.map(feld),
            brutto: Some(feld(*b)),
            drink: None,
        })
        .collect();
    let z = ZeileFelder {
        netto: l.netto.map(feld),
        steuersatz: l.steuersatz.map(feld),
        steuer: l.steuer.map(feld),
        brutto: l.brutto.map(feld),
        ..Default::default()
    };
    let soll = match (e.frage, e.vorschlag.as_deref()) {
        (false, _) => MayBeAsset::No,
        (true, p) => MayBeAsset::Ask {
            proposed: [CONSUMPTION, ONGOING].into_iter().find(|x| p == Some(*x)),
        },
    };
    let ist = may_be_asset(
        &AssetLine {
            category: Some(&l.kategorie),
            line: &z,
            positions: &positions,
            incidental: l.versand.unwrap_or_default(),
            period: l.zeitraum,
            description: l.beschreibung.as_deref(),
            to_euro: Some(1.into()),
        },
        grenzen(r).aufwand,
    );
    if ist == soll {
        Ok(Gedeckt::new())
    } else {
        Err(format!("{ist:?}, expected {soll:?}"))
    }
}

/// A flat value of the case as a Belegdaten field `{wert, zustand: gelesen}`, lines included.
fn als_feld(v: &serde_json::Value) -> serde_json::Value {
    use serde_json::{Value, json};
    match v {
        Value::Object(o) => o
            .iter()
            .map(|(k, x)| {
                let x = match x {
                    Value::Array(a) => Value::Array(a.iter().map(als_feld).collect()),
                    x => json!({ "wert": x, "zustand": "gelesen" }),
                };
                (k.clone(), x)
            })
            .collect(),
        v => v.clone(),
    }
}

/// The checks of every reading (decuma_buchhaltung::reading) on the rule data of 2026.
fn reading(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::reading as rd;
    let g: Gelesen = crate::gegeben(f)?;
    let e: Befund = crate::erwartet(f)?;
    let mut felder: decuma_buchhaltung::eingang::Felder =
        serde_json::from_value(als_feld(&g.felder)).map_err(|x| format!("felder: {x}"))?;
    let limit = grenze(r, "kleinbetragsrechnung", "gesamtbetrag")?;
    let total = felder.brutto_gesamt();
    rd::kind_by_total(&mut felder, limit, total, false);
    let c = rd::CheckContext {
        today: chrono::NaiveDate::from_ymd_opt(2026, 4, 2).unwrap(),
        rates: r.schluessel.iter().filter_map(|k| k.satz).collect(),
        ust_formats: vec![],
        known_issuers: vec!["Papier Muster KG".into()],
        mandant_names: vec!["Muster GmbH".into()],
        mandant_ust_idnr: None,
        max_age_days: rd::MAX_AGE_DAYS,
        max_supply_gap_days: rd::MAX_SUPPLY_GAP_DAYS,
        bewirtung_food_rate: Some(19.into()),
        small_invoice_limit: Some(limit),
    };
    let found = rd::reading_checks(&felder, &c);
    let mut codes: Vec<String> = found.iter().map(|x| x.code.as_str().to_string()).collect();
    codes.sort();
    codes.dedup();
    let mut fehler = vec![];
    if codes != e.codes {
        fehler.push(format!("codes {codes:?}, expected {:?}", e.codes));
    }
    let art = felder
        .belegart
        .as_ref()
        .map(|b| serde_json::to_value(b.wert).unwrap().as_str().unwrap().to_string());
    if let Some(b) = &e.belegart
        && art.as_ref() != Some(b)
    {
        fehler.push(format!("belegart {art:?}, expected {b}"));
    }
    if let Some(v) = e.vorschlag {
        // As eingang::abschliessen: no proposal for an own invoice or a dish at the standard rate.
        let eigen = found.iter().any(|x| {
            matches!(
                x.code,
                rd::FindingCode::IssuerIsMandant | rd::FindingCode::BewirtungFoodStandardRate
            )
        });
        let ist = !eigen && decuma_buchhaltung::eingang::vorschlag_aus(decuma_core::Uuid::nil(), &felder).is_some();
        if ist != v {
            fehler.push(format!("vorschlag {ist}, expected {v}"));
        }
    }
    if fehler.is_empty() {
        Ok(Gedeckt::new())
    } else {
        Err(fehler.join("; "))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ZeitraumFrage {
    frage: bool,
}

/// Goods or a service: the period of a record, received on 2026-03-30.
fn zeitraum(f: &Fall) -> Result<Gedeckt, String> {
    use decuma_buchhaltung::supply_date::{SupplyPeriod, billed_by_time, supply_kind};
    let g: Gelesen = crate::gegeben(f)?;
    let e: ZeitraumFrage = crate::erwartet(f)?;
    let mut felder = als_feld(&g.felder);
    if let Some(u) = g.felder.get("units") {
        felder["units"] = u.clone();
    }
    let felder: decuma_buchhaltung::eingang::Felder =
        serde_json::from_value(felder).map_err(|x| format!("felder: {x}"))?;
    let day = |x: &Option<decuma_buchhaltung::eingang::Feld<chrono::NaiveDate>>| x.as_ref().map(|x| x.wert);
    let p = SupplyPeriod {
        from: day(&felder.supply_from).ok_or("supply_from")?,
        to: day(&felder.supply_to).ok_or("supply_to")?,
        held: chrono::NaiveDate::from_ymd_opt(2026, 3, 30).unwrap(),
        paid: None,
    };
    let month = |d: chrono::NaiveDate| d.format("%Y-%m").to_string();
    let same = month(p.vorsteuer(p.from)) == month(p.vorsteuer(p.to));
    let kind = supply_kind(None, felder.units.as_deref().unwrap_or_default());
    let ist = !billed_by_time(&felder) && p.asks(kind, same);
    if ist == e.frage {
        Ok(Gedeckt::new())
    } else {
        Err(format!("frage {ist}, expected {}", e.frage))
    }
}

pub fn fall(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    match f.id.split('.').nth(1) {
        Some("reading") => reading(f, r),
        Some("mitbenutzung") => mitbenutzung(f),
        Some("wirtschaftsgut") => wirtschaftsgut(f, r),
        Some("kleinbetragsrechnung") => kleinbetragsrechnung(f, r),
        Some("eingang") => eingang(f, r),
        Some("zeitraum") => zeitraum(f),
        _ => kleindifferenz(f, r),
    }
}
