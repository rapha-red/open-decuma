//! Runner of the ported cases ja-fest-* (Feststellungserklärung of a Personengesellschaft, core
//! path of the profit distribution) against the pure module decuma_erklaerung::feststellung.
//! The catalog's prose is not ported; the open point each refusal case expects is named here by id.

use decuma_core::{Betrag, Rechtsform};
use decuma_erklaerung::feststellung::{self as fe, Beteiligter, Eingabe, Einordnung, Gewerbe, Herkunft, Zahlung};
use toml::Value;

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn b(v: &Value, k: &str) -> Option<Betrag> {
    s(v, k).and_then(|x| x.parse().ok())
}

fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// A value of the rule data of 2025 (the catalog's Feststellungszeitraum).
fn regel(datei: &str, schluessel: &str, feld: &str) -> Betrag {
    let pfad = format!("{}/../../regelwerk/{datei}.toml", env!("CARGO_MANIFEST_DIR"));
    let t: Value = toml::from_str(&std::fs::read_to_string(pfad).unwrap()).unwrap();
    let e = arr(&t, "eintrag")
        .iter()
        .find(|e| s(e, "schluessel") == Some(schluessel))
        .unwrap();
    b(&e["wert"], feld).unwrap()
}

fn eingabe(g: &Value) -> Result<Eingabe, String> {
    let ges = g.get("gesellschaft").ok_or("gesellschaft")?;
    let rechtsform = match s(ges, "rechtsform") {
        Some("GbR") => Rechtsform::Gbr,
        Some("PartG") => Rechtsform::Partg,
        Some("OHG") => Rechtsform::Ohg,
        Some("KG") => Rechtsform::Kg,
        x => return Err(format!("rechtsform {x:?}")),
    };
    let gewerblich = match s(ges, "einkunftsart") {
        Some("Gewerbebetrieb") => Some(true),
        Some("selbständige Arbeit") => Some(false),
        _ => None,
    };
    // The Beteiligten in the order of the key, else of the list of Gesellschafter, else A and B
    // with equal shares (the case is about something else).
    let key = g.get("schluessel").and_then(Value::as_table);
    let mut namen: Vec<String> = key
        .map(|t| t.keys().filter(|k| *k != "herkunft").cloned().collect())
        .unwrap_or_default();
    if namen.is_empty() {
        namen = arr(g, "gesellschafter")
            .iter()
            .filter_map(|x| s(x, "name").map(String::from))
            .collect();
    }
    if namen.is_empty() {
        namen = vec!["A".into(), "B".into()];
    }
    namen.sort();
    let idx = |n: &str| namen.iter().position(|x| x == n);
    let herkunft = match (g.get("schluessel"), key) {
        (Some(_), None) => None,
        (_, Some(t)) => match t.get("herkunft").and_then(Value::as_str) {
            Some("Gesellschaftsvertrag" | "Partnerschaftsvertrag") => Some(Herkunft::Gesellschaftsvertrag),
            x => return Err(format!("herkunft {x:?}")),
        },
        (None, None) => Some(Herkunft::Gesellschaftsvertrag),
    };
    let mut beteiligte: Vec<Beteiligter> = namen
        .iter()
        .map(|n| Beteiligter {
            id: n.clone(),
            schluessel: key
                .and_then(|t| t.get(n)?.as_str()?.parse().ok())
                .unwrap_or(Betrag::ONE),
            ..Default::default()
        })
        .collect();
    for x in arr(g, "gesellschafter") {
        if s(x, "art") == Some("Kommanditist") {
            let i = idx(s(x, "name").unwrap_or_default()).ok_or("kommanditist")?;
            beteiligte[i].kommanditist = true;
        }
    }
    // A Vorab booked as expense is a payment classified as Vorabvergütung (Regel 11); one booked
    // as Entnahme (or not booked) is the Vorab of the key.
    let mut zahlungen = vec![];
    for (n, x) in arr(g, "vorabverguetung").iter().enumerate() {
        let i = idx(s(x, "an").unwrap_or_default()).ok_or("vorab an")?;
        let betrag = b(x, "betrag").ok_or("vorab betrag")?;
        if s(x, "gebucht_als") == Some("Aufwand") {
            zahlungen.push(Zahlung {
                id: format!("vorab{n}"),
                an: i,
                betrag,
                einordnung: Some(Einordnung::Vorabverguetung),
            });
        } else {
            beteiligte[i].vorab += betrag;
        }
    }
    for x in arr(g, "sonderbetriebsausgaben") {
        let i = idx(s(x, "gesellschafter").unwrap_or_default()).ok_or("sba")?;
        beteiligte[i].sonder -= b(x, "betrag").ok_or("sba betrag")?;
    }
    if let Some(x) = g.get("ergaenzungsbilanz") {
        let i = idx(s(x, "gesellschafter").unwrap_or_default()).ok_or("ergaenzung")?;
        beteiligte[i].ergaenzung = Some(b(x, "ergebnis"));
    }
    for (n, x) in arr(g, "zahlungen_an_gesellschafter").iter().enumerate() {
        let einordnung = match s(x, "eingeordnet_durch_person") {
            Some("nein") => None,
            Some(t) if t.contains("Sondervergütung") => Some(Einordnung::Sonderverguetung),
            t => return Err(format!("einordnung {t:?}")),
        };
        zahlungen.push(Zahlung {
            id: n.to_string(),
            an: idx(s(x, "an").unwrap_or_default()).ok_or("zahlung an")?,
            betrag: b(x, "betrag").ok_or("zahlung betrag")?,
            einordnung,
        });
    }
    let gebucht: Betrag = zahlungen.iter().map(|z| z.betrag).sum();
    let gesamthand = b(g, "laufende_einkuenfte_gesamthand")
        .or(b(g, "gewinn_gesamthand"))
        .or(b(g, "ergebnis_gesamthand_gebucht"))
        .or(b(g, "gewinn_gesamthand_vor_verguetung").map(|v| v - gebucht))
        .unwrap_or_default();
    let schuldzinsen = match g.get("schuldzinsen") {
        Some(x) => Some((
            b(x, "gesamt").ok_or("schuldzinsen gesamt")?,
            b(x, "fuer_darlehen_anlagevermoegen").ok_or("schuldzinsen av")?,
        )),
        None => Some((Betrag::ZERO, Betrag::ZERO)),
    };
    // A join or exit inside the Feststellungszeitraum 2025.
    let im_jahr = |d: Option<&str>| d.is_some_and(|d| d.starts_with("2025-") && d != "2025-01-01");
    let wechsel = arr(g, "gesellschafter")
        .iter()
        .any(|x| im_jahr(s(x, "eintritt")) || s(x, "austritt").is_some_and(|d| d.starts_with("2025-")));
    Ok(Eingabe {
        rechtsform,
        gewerblich,
        bilanz: s(ges, "gewinnermittlung") == Some("Bilanz"),
        gesamthand,
        herkunft,
        beteiligte,
        zahlungen,
        schuldzinsen,
        wechsel: Some(wechsel),
        gewerbe: Gewerbe {
            messbetrag: b(g, "gewerbesteuer_messbetrag_laut_messbescheid")
                .or(g.get("gewerbesteuer_messbetrag").and_then(|m| b(m, "betrag"))),
            gewerbeertrag: b(g, "gewerbeertrag_laut_person"),
            erklaerung_erfasst: !matches!(
                s(g, "gewerbesteuererklaerung"),
                None | Some("nicht erfasst" | "nicht abgegeben")
            ),
            fehlbetraege_vorjahr: s(g, "fehlbetraege_zum_schluss_des_vorjahrs_festgestellt").map(|x| x == "ja"),
            erklaerung_verlangt: s(g, "erklaerung_vom_finanzamt_verlangt").map(|x| x == "ja"),
            freibetrag: regel("einkommensteuer-veranlagung-2025-01-01", "gewerbe", "freibetrag"),
            erklaerung_grenze: regel(
                "einkommensteuer-veranlagung_nachtrag_1-2025-01-01",
                "gewerbesteuererklaerung",
                "gewerbeertrag_ueber",
            ),
            ..Default::default()
        },
    })
}

/// The open point each refusal case expects: (key or key prefix, limit or question).
fn erwartet_offen(id: &str) -> Option<(&'static str, bool)> {
    Some(match id {
        "ja-fest-006" => ("euer_handelsgesellschaft", true),
        "ja-fest-007" => ("gewinnverteilung", false),
        "ja-fest-008" => ("zahlung.", false),
        "ja-fest-009" => ("ergaenzung.A", false),
        "ja-fest-011" => ("schuldzinsen", true),
        "ja-fest-012" => ("kommanditist_verlust.B", true),
        "ja-fest-013" => ("gesellschafterwechsel", true),
        "ja-fest-014" => ("messbetrag", false),
        _ => return None,
    })
}

pub fn fall(f: &Value) -> Result<(), String> {
    let id = s(f, "id").unwrap_or_default();
    let e = eingabe(f.get("gegeben").ok_or("gegeben")?)?;
    let (r, offen) = fe::rechnen(&e);
    let mut diff = vec![];
    if f.get("erwartet_ablehnung").is_some() {
        let (k, grenze) = erwartet_offen(id).ok_or_else(|| format!("{id}: no expected open point named"))?;
        if !offen.iter().any(|o| o.schluessel.starts_with(k) && o.grenze == grenze) {
            diff.push(format!(
                "expected {} {k}, engine {offen:?}",
                if grenze { "limit" } else { "question" }
            ));
        }
        // ja-fest-014: the percentages are shown already (60,00 and 40,00 in the catalog's sentence).
        if id == "ja-fest-014" {
            let p: Vec<String> = r
                .iter()
                .flat_map(|r| r.anteile.iter().filter_map(|a| a.prozent.map(|p| p.to_string())))
                .collect();
            if p != ["60.00", "40.00"] {
                diff.push(format!("percentages {p:?}"));
            }
        }
    }
    if let Some(x) = f.get("erwartet") {
        if let Some(o) = offen.iter().find(|o| o.grenze) {
            diff.push(format!("unexpected limit {}", o.schluessel));
        }
        let Some(r) = r else {
            return Err(format!("no computation, open {offen:?}"));
        };
        fn gleich(diff: &mut Vec<String>, was: &str, engine: Option<Betrag>, soll: Option<Betrag>) {
            if let Some(soll) = soll
                && engine != Some(soll)
            {
                diff.push(format!("{was}: engine {engine:?}, expected {soll}"));
            }
        }
        if let Some(a) = s(x, "anlage") {
            let engine = r.anlage.name().trim_start_matches("Anlage ");
            if engine != a {
                diff.push(format!("anlage: engine {engine}, expected {a}"));
            }
        }
        gleich(
            &mut diff,
            "laufende Einkünfte Gesamthand",
            Some(r.laufend),
            b(x, "laufende_einkuenfte_gesamthand"),
        );
        gleich(&mut diff, "Summe", Some(r.summe), b(x, "summe_gleich_gesellschaft"));
        gleich(
            &mut diff,
            "Zeile 3",
            Some(r.laufend),
            b(x, "zeile_3_laufende_einkuenfte"),
        );
        gleich(&mut diff, "Zeile 6", Some(r.vorab), b(x, "zeile_6_vorab"));
        gleich(
            &mut diff,
            "Gewerbeertrag abgerundet",
            r.gewerbeertrag_abgerundet,
            b(x, "gewerbeertrag_abgerundet"),
        );
        gleich(&mut diff, "Messbetrag", r.messbetrag, b(x, "gewerbesteuer_messbetrag"));
        // "leer": the line stays empty (a zero Messbetrag is not entered).
        let zeile_27 = r.messbetrag.filter(|m| !m.is_zero());
        match s(x, "zeile_27_messbetrag") {
            Some("leer") if zeile_27.is_some() => diff.push(format!("Zeile 27: engine {zeile_27:?}, expected leer")),
            Some(v) if v != "leer" => gleich(&mut diff, "Zeile 27", zeile_27, v.parse().ok()),
            _ => {}
        }
        let fragen: Vec<&str> = offen
            .iter()
            .filter(|o| !o.grenze)
            .map(|o| o.schluessel.as_str())
            .collect();
        if x.get("freigabe_ohne_rueckfrage_messbescheid").and_then(Value::as_bool) == Some(true)
            && fragen
                .iter()
                .any(|k| *k == "messbetrag" || *k == "gewerbesteuerbescheid")
        {
            diff.push(format!("question for the Bescheid raised: {fragen:?}"));
        }
        if let Some(soll) = x.get("gewerbesteuererklaerung_abzugeben").and_then(Value::as_bool) {
            let ist = fragen.iter().any(|k| k.starts_with("gewerbesteuererklaerung."));
            if ist != soll || (soll && x.get("rueckfrage_gewerbesteuererklaerung").is_none()) {
                diff.push(format!("Gewerbesteuererklärung asked: engine {ist}, expected {soll}"));
            }
            // Both reasons of § 25 Abs. 1 Nr. 6 and 7 GewStDV were answered: nothing else is asked.
            if !soll && !fragen.is_empty() {
                diff.push(format!("unexpected questions {fragen:?}"));
            }
        }
        let summe: Betrag = r.anteile.iter().map(|a| a.einkuenfte).sum();
        gleich(
            &mut diff,
            "Summe der Beteiligten",
            Some(summe),
            b(x, "summe_gleich_gesellschaft"),
        );
        let [z1, _, z3, z4] = r.anlage.zeilen();
        for p in arr(x, "beteiligte") {
            let nr = p.get("nr").and_then(Value::as_integer).ok_or("nr")?;
            let a = r
                .anteile
                .iter()
                .find(|a| i64::from(a.nr) == nr)
                .ok_or(format!("Beteiligter {nr}"))?;
            for (k, v) in p.as_table().into_iter().flatten() {
                let soll = v.as_str().and_then(|v| v.parse::<Betrag>().ok());
                let engine = match k.as_str() {
                    "nr" => continue,
                    "einkuenfte" => Some(a.einkuenfte),
                    k if k == format!("zeile_{z1}_laufende_einkuenfte") => Some(a.laufend),
                    k if k == format!("zeile_{z3}_vorab") => Some(a.vorab),
                    k if k == format!("zeile_{z4}_sonderbereich") => Some(a.sonder),
                    "zeile_124_anteil_messbetrag_prozent" => a.prozent,
                    "zeile_124_anteil_messbetrag_betrag" if v.as_str() == Some("leer") => {
                        if a.messbetrag_anteil.is_some() {
                            diff.push(format!(
                                "Beteiligter {nr} Zeile 124: engine {:?}, expected leer",
                                a.messbetrag_anteil
                            ));
                        }
                        continue;
                    }
                    "zeile_124_anteil_messbetrag_betrag" => a.messbetrag_anteil,
                    k => return Err(format!("unknown expected field {k}")),
                };
                gleich(&mut diff, &format!("Beteiligter {nr} {k}"), engine, soll);
            }
        }
        if s(x, "gewerbesteuer_messbetrag_anteil").is_some_and(|t| t.starts_with("entfällt"))
            && r.anteile.iter().any(|a| a.prozent.is_some())
        {
            diff.push("share of the Messbetrag computed for FE-S".into());
        }
        gleich(
            &mut diff,
            "massgebliche Schuldzinsen",
            r.schuldzinsen_massgeblich,
            b(x, "massgebliche_schuldzinsen"),
        );
        gleich(
            &mut diff,
            "Hinzurechnung § 4 Abs. 4a",
            r.hinzurechnung_4_abs_4a,
            b(x, "hinzurechnung_4_abs_4a"),
        );
        if let Some(z) = x.get("angaben_zeilen_75_bis_88").and_then(Value::as_bool)
            && r.angaben_schuldzinsen != z
        {
            diff.push(format!(
                "Zeilen 75 bis 88: engine {}, expected {z}",
                r.angaben_schuldzinsen
            ));
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}
