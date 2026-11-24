//! Runner of the ported catalog `jahresabschluss` (tests/cases/katalog-jahresabschluss/, only the
//! files Books 4 block 3 needs): the geringwertige Wirtschaftsgüter and the Sammelposten
//! (ja-anlage-041, -042). Every other case waits for Year-end 1 and 2 (abweichungen.toml).

use decuma_buchhaltung::anlage::{self, Behandlung};
use decuma_core::Betrag;
use decuma_regelwerk::Art;
use toml::Value;

use crate::regeln::Regeln;

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn b(v: &Value, k: &str) -> Option<Betrag> {
    s(v, k).and_then(|x| x.parse().ok())
}

/// An entry of a Kontenrahmen of the rule data by its number.
fn konto<'a>(r: &'a Regeln, kennung: &str, nr: &str) -> Option<&'a serde_json::Value> {
    r.roh
        .iter()
        .find(|(a, k, _)| *a == Art::Kontenrahmen && k == kennung)?
        .2
        .as_array()?
        .iter()
        .find(|e| e["schluessel"] == nr)
}

/// The SKR03 Konto the rule data map to an SKR04 Konto.
fn skr03(r: &Regeln, skr04: &str) -> Option<String> {
    r.roh
        .iter()
        .find(|(a, k, _)| *a == Art::Kontenrahmen && k == "skr03")?
        .2
        .as_array()?
        .iter()
        .find(|e| e["skr04"] == skr04)
        .and_then(|e| e["schluessel"].as_str())
        .map(str::to_string)
}

/// The position of the rule data in the catalog's notation ("Aktiva A.II.3", "7 a").
fn position(r: &Regeln, skr04: &str) -> String {
    let p = konto(r, "skr04", skr04)
        .and_then(|e| e["position"].as_str())
        .unwrap_or_default();
    match p.strip_prefix("guv.") {
        Some(g) => g.replace('.', " "),
        None => p.replacen("aktiva.", "Aktiva ", 1).replacen("passiva.", "Passiva ", 1),
    }
}

/// One line of the catalog: function, SKR04, SKR03 and amount against the engine's Konto.
fn zeile(r: &Regeln, l: &Value, skr04: &str, betrag: Betrag) -> Option<String> {
    let ok = s(l, "skr04") == Some(skr04)
        && s(l, "skr03").map(str::to_string) == skr03(r, skr04)
        && b(l, "betrag") == Some(betrag);
    (!ok).then(|| format!("engine {skr04}/{:?} {betrag}, expected {l}", skr03(r, skr04)))
}

pub fn fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let id = s(f, "id").unwrap_or_default();
    let g = f.get("gegeben").ok_or("gegeben")?;
    let e = f.get("erwartet");
    let grenzen = crate::ausgaben::grenzen(r);
    let mut diff = vec![];
    match id {
        "ja-anlage-041" => {
            let e = e.ok_or("erwartet")?;
            let w = g.get("wirtschaftsgut").ok_or("wirtschaftsgut")?;
            let netto = b(w, "anschaffungskosten").ok_or("anschaffungskosten")?;
            let wahl = s(g, "wahl_des_jahres").and_then(crate::ausgaben::wahl);
            let beh = anlage::einordnen(netto, wahl, &grenzen).map_err(|x| format!("asks {x}"))?;
            let Some((bestand, aufwand)) = beh.konten().filter(|_| beh == Behandlung::Gwg) else {
                return Err(format!("treatment {beh:?}, expected a GWG"));
            };
            // The acquisition: the asset, the Vorsteuer of the key, the liability (the capture).
            let vst = r
                .regel("VST_19")
                .and_then(|x| x.konto_vorsteuer.clone())
                .unwrap_or_default();
            let vorsteuer = (netto * Betrag::from(19) / Betrag::ONE_HUNDRED).round_dp(2);
            let mut ist: Vec<Vec<(&str, String, Betrag)>> = vec![
                vec![
                    ("soll", bestand.into(), netto),
                    ("soll", vst, vorsteuer),
                    ("haben", "3300".into(), netto + vorsteuer),
                ],
                vec![("soll", aufwand.into(), netto), ("haben", bestand.into(), netto)],
            ];
            for bu in e.get("buchungen").and_then(Value::as_array).ok_or("buchungen")? {
                let nr = bu.get("nr").and_then(Value::as_integer).ok_or("nr")? as usize;
                let zeilen = ist.get_mut(nr - 1).ok_or("nr")?;
                for seite in ["soll", "haben"] {
                    for l in bu.get(seite).and_then(Value::as_array).into_iter().flatten() {
                        match zeilen
                            .iter()
                            .position(|z| z.0 == seite && s(l, "skr04") == Some(z.1.as_str()))
                        {
                            Some(i) => {
                                let z = zeilen.remove(i);
                                diff.extend(zeile(r, l, &z.1, z.2));
                            }
                            None => diff.push(format!("booking {nr}: no line of the engine for {l}")),
                        }
                    }
                }
                diff.extend(zeilen.iter().map(|z| format!("booking {nr}: line {z:?} not expected")));
            }
            if b(e, "aufwand_2026") != Some(netto) || b(e, "buchwert_2026_12_31") != Some(Betrag::ZERO) {
                diff.push("expense or book value".into());
            }
            if s(e, "guv_posten") != Some(position(r, aufwand).as_str())
                || s(e, "bilanzposten_bestandskonto") != Some(position(r, bestand).as_str())
            {
                diff.push(format!("positions {} {}", position(r, aufwand), position(r, bestand)));
            }
        }
        "ja-anlage-042" => {
            let e = e.ok_or("erwartet")?;
            let wahl = g.get("wahl_des_jahres").ok_or("wahl")?;
            let mut pools = vec![];
            for z in g.get("zugaenge").and_then(Value::as_array).ok_or("zugaenge")? {
                let jahr = z.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
                let netto = b(z, "anschaffungskosten").ok_or("anschaffungskosten")?;
                let w = s(wahl, &jahr.to_string()).and_then(crate::ausgaben::wahl);
                if anlage::einordnen(netto, w, &grenzen) != Ok(Behandlung::Sammelposten) {
                    diff.push(format!("{jahr}: {netto} not into the pool"));
                }
                pools.push((jahr, netto));
            }
            let (bestand, aufwand) = Behandlung::Sammelposten.konten().unwrap();
            let k = e.get("konten").ok_or("konten")?;
            let soll = [
                ("bestand_skr04", Some(bestand.to_string())),
                ("bestand_skr03", skr03(r, bestand)),
                ("aufwand_skr04", Some(aufwand.to_string())),
                ("aufwand_skr03", skr03(r, aufwand)),
                ("guv_posten", Some(position(r, aufwand))),
                ("bilanzposten", Some(position(r, bestand))),
            ];
            for (feld, ist) in soll {
                if s(k, feld).map(str::to_string) != ist {
                    diff.push(format!("{feld}: engine {ist:?}, expected {:?}", s(k, feld)));
                }
            }
            for a in e.get("aufloesung").and_then(Value::as_array).ok_or("aufloesung")? {
                let jahr = a.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
                let mut summe = Betrag::ZERO;
                for (bildung, netto) in &pools {
                    let x = anlage::aufloesung(*netto, *bildung, jahr, grenzen.rundung);
                    summe += x;
                    if b(a, &format!("aus_{bildung}")) != Some(x) {
                        diff.push(format!("{jahr} from {bildung}: engine {x}"));
                    }
                }
                let wert: Betrag = pools
                    .iter()
                    .map(|(bi, n)| anlage::buchwert(*n, *bi, jahr, grenzen.rundung))
                    .sum();
                if (b(a, "summe"), b(a, "buchwert_ende")) != (Some(summe), Some(wert)) {
                    diff.push(format!("{jahr}: engine {summe} {wert}"));
                }
            }
        }
        // One acquisition against the limits and the choice of the year (§ 6 Abs. 2 and 2a EStG).
        "ja-anlage-001" | "ja-anlage-002" | "ja-anlage-003" | "ja-anlage-004" | "ja-anlage-005" | "ja-anlage-006"
        | "ja-anlage-007" | "ja-anlage-043" | "ja-anlage-044" => {
            let w = g.get("wirtschaftsgut").ok_or("wirtschaftsgut")?;
            let netto = b(w, "anschaffungskosten").ok_or("anschaffungskosten")?;
            let wahl = s(g, "wahl_des_jahres").and_then(crate::ausgaben::wahl);
            let ist = anlage::einordnen(netto, wahl, &grenzen);
            let Some(e) = e else {
                // ja-anlage-044: the choice is asked, nothing is booked.
                return match ist {
                    Err(_) if f.get("erwartet_ablehnung").is_some() => Ok(()),
                    x => Err(format!("engine {x:?}, expected the Rückfrage")),
                };
            };
            let beh = ist.map_err(|x| format!("asks {x}"))?;
            let name = match beh {
                Behandlung::Aufwand | Behandlung::Gwg => "Sofortabzug",
                Behandlung::Sammelposten => "Sammelposten",
                Behandlung::Anlage => "Abschreibung über die Nutzungsdauer",
            };
            if s(e, "behandlung") != Some(name) {
                diff.push(format!("treatment {beh:?}"));
            }
            let flag = |k: &str| e.get(k).and_then(Value::as_bool);
            // The list of § 6 Abs. 2 Satz 4 EStG is kept above the expense limit only.
            for (k, ist) in [
                ("verzeichnis_geringwertige", beh == Behandlung::Gwg),
                ("sammelposten", beh == Behandlung::Sammelposten),
                ("sofortabzug", matches!(beh, Behandlung::Aufwand | Behandlung::Gwg)),
                ("bestandsverzeichnis", beh == Behandlung::Anlage),
            ] {
                if flag(k).is_some_and(|x| x != ist) {
                    diff.push(format!("{k}: engine {ist}"));
                }
            }
            if let Some(x) = b(e, "aufwand_2026")
                && x != netto
            {
                diff.push(format!("expense {netto}"));
            }
            let jahr = |y: i32| anlage::aufloesung(netto, 2026, y, grenzen.rundung);
            for a in e.get("aufloesung").and_then(Value::as_array).into_iter().flatten() {
                let y = a.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
                if b(a, "betrag") != Some(jahr(y)) {
                    diff.push(format!("{y}: engine {}", jahr(y)));
                }
            }
            if let Some(je) = b(e, "aufloesung_je_jahr")
                && (2026..=2030).any(|y| jahr(y) != je)
            {
                diff.push("fifth per year".into());
            }
            if let Some(jahre) = e.get("jahre").and_then(Value::as_array) {
                let ist: Vec<i64> = (2026..2032).filter(|y| !jahr(*y).is_zero()).map(i64::from).collect();
                if jahre.iter().filter_map(Value::as_integer).collect::<Vec<_>>() != ist {
                    diff.push(format!("years {ist:?}"));
                }
            }
        }
        // A pool not divisible by five: the rounding of a fifth is a parameter; the default of the
        // rule data runs against its variant, the other setting against the other variant.
        "ja-anlage-045" => {
            let e = e.ok_or("erwartet")?;
            let summe = b(g.get("sammelposten").ok_or("sammelposten")?, "summe").ok_or("summe")?;
            for (rundung, variante) in [
                (anlage::Rundung::Kaufmaennisch, "variante_kaufmaennisch"),
                (anlage::Rundung::Abgeschnitten, "variante_abgeschnitten"),
            ] {
                let v = e.get(variante).ok_or(variante)?;
                let mut gesamt = Betrag::ZERO;
                for y in 2026..=2030 {
                    let x = anlage::aufloesung(summe, 2026, y, rundung);
                    gesamt += x;
                    if b(v, &format!("aufloesung_{y}")) != Some(x) {
                        diff.push(format!("{variante} {y}: engine {x}"));
                    }
                }
                if b(v, "summe_aufloesung") != Some(gesamt) {
                    diff.push(format!("{variante}: sum {gesamt}"));
                }
            }
            if grenzen.rundung != anlage::Rundung::Kaufmaennisch {
                diff.push("the default of the rule data changed: update this case's note".into());
            }
        }
        _ => return Err("Not built: Year-end 1 and 2 (#131, #132)".into()),
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

/// The coverage items a passing case of this catalog proves (the rule data `grenze` `gwg`).
pub fn deckt(id: &str) -> &'static [&'static str] {
    match id {
        "ja-anlage-001" | "ja-anlage-002" => &["grenze.gwg.aufwand"],
        "ja-anlage-003" | "ja-anlage-004" | "ja-anlage-041" => &["grenze.gwg.gwg"],
        "ja-anlage-006" | "ja-anlage-007" | "ja-anlage-043" | "ja-anlage-042" => &["grenze.gwg.sammelposten"],
        "ja-anlage-045" => &["grenze.gwg.rundung_fuenftel"],
        _ => &[],
    }
}
