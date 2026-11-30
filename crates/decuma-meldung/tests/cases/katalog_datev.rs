//! Runner of the ported DATEV-Format catalog (`tests/cases/katalog-datev-format`): each sample is
//! built as bytes from the case's header line and raw fields, read by `decuma_buchhaltung::datev`
//! and compared; export cases go through the one writer and are read back. Field cases call the
//! reader's field functions. No database: whether the import books only after the confirmation
//! (datev-stapel-011) is proven by `decuma-server/tests/umstieg.rs`, here only its preview.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{NaiveDate, NaiveDateTime};
use decuma_buchhaltung::datev::{self, Ausfuhr, Satz, Stammdaten, Zeile, Zuordnung};
use decuma_core::Betrag;
use toml::Value;

use crate::regeln::Regeln;

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn liste<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn b(x: &str) -> Betrag {
    x.parse().expect("amount")
}

fn d(x: &str) -> NaiveDate {
    x.parse().expect("date")
}

fn gleich<T: PartialEq + std::fmt::Debug>(was: &str, ist: T, soll: T) -> Result<(), String> {
    if ist == soll {
        Ok(())
    } else {
        Err(format!("{was}: engine {ist:?}, expected {soll:?}"))
    }
}

/// The header line of a sample: the file's `grundvorlauf` with the case's fields, or a raw line.
fn vorlauf(f: &Value, x: &Value) -> String {
    if let Some(v) = s(x, "vorlauf") {
        return v.into();
    }
    let basis = s(f, "grundvorlauf").unwrap_or_default();
    let mut felder: Vec<String> = datev::felder(basis).into_iter().map(String::from).collect();
    for (k, v) in x.get("vorlauf_felder").and_then(Value::as_table).into_iter().flatten() {
        felder[k.parse::<usize>().unwrap() - 1] = v.as_str().unwrap_or_default().into();
    }
    felder.join(";")
}

fn datei(f: &Value, x: &Value, zeilen: &[Value]) -> Vec<u8> {
    let kopf = vorlauf(f, x);
    let version: u32 = datev::felder(&kopf).get(4).and_then(|v| v.parse().ok()).unwrap_or(13);
    let n = x
        .get("spalten")
        .and_then(Value::as_integer)
        .map(|n| n as usize)
        .or_else(|| datev::spalten(version))
        .unwrap_or(125);
    let mut text = vec![kopf, (1..=n).map(|i| format!("Feld {i}")).collect::<Vec<_>>().join(";")];
    for z in zeilen {
        let mut f = vec![String::new(); n];
        for (k, v) in z.as_table().into_iter().flatten() {
            f[k.parse::<usize>().unwrap() - 1] = v.as_str().unwrap_or_default().into();
        }
        text.push(f.join(";"));
    }
    text.iter()
        .flat_map(|z| [datev::kodieren(z).expect("sample in Windows-1252"), b"\r\n".to_vec()])
        .flatten()
        .collect()
}

/// The case's rule data: own keys per BU-Schlüssel, suspension keys, automatic accounts.
fn zuordnung(g: &Value) -> Zuordnung {
    let satz = |x: &Value| s(x, "satz").map(b);
    let fest = |eigen: &str, satz: Betrag| {
        datev::Eintrag::Fest(datev::Behandlung {
            schluessel: eigen.into(),
            satz,
            betrag: datev::Betragsart::Brutto,
            ohne_vorsteuer: false,
        })
    };
    Zuordnung {
        schluessel: liste(g, "zuordnung")
            .iter()
            .filter_map(|x| Some((s(x, "bu")?.into(), fest(s(x, "eigener_schluessel")?, satz(x)?))))
            .collect(),
        aufhebung: liste(g, "buchungsschluessel")
            .iter()
            .filter(|x| s(x, "wirkung") == Some("Aufhebung der Automatik"))
            .filter_map(|x| s(x, "bu").map(String::from))
            .collect(),
        automatik: liste(g, "automatikkonten")
            .iter()
            .filter_map(|x| Some((s(x, "konto")?.into(), fest(s(x, "funktion")?, satz(x)?))))
            .collect(),
        sachverhalt: Default::default(),
    }
}

/// The table of the rule data (art datev) of the Wirtschaftsjahr `jahr` for a Kontenrahmen; a
/// year without one asks every key and account (an empty table).
fn tabelle(kontenrahmen: &str, jahr: i32) -> Zuordnung {
    use chrono::Datelike;
    crate::inhalte()
        .iter()
        .find(|v| v.0 == decuma_regelwerk::Art::Datev && v.1 == "schluessel" && v.2.year() == jahr)
        .map(|v| datev::tabelle(v.3.as_array().unwrap(), &kontenrahmen.to_lowercase()))
        .unwrap_or_default()
}

/// The cases of the key table (datev-tabelle-*): each line resolved through the rule data and the
/// remembered answers; a treatment is checked by its base, tax and Vorsteuer, and its Kennzahlen
/// by the Formulardefinition of the product (the line posted alone in March 2026).
fn schluesseltabelle(r: &Regeln, f: &Value, g: &Value) -> Result<(), String> {
    let e = f.get("erwartet").ok_or("erwartet")?;
    // The Wirtschaftsjahr from field 13 of the batch header (default 2026).
    let jahr = f
        .get("vorlauf_felder")
        .and_then(|v| s(v, "13"))
        .and_then(|d| d.get(..4)?.parse().ok())
        .unwrap_or(2026);
    let mut zu = tabelle(s(g, "kontenrahmen").unwrap_or("SKR04"), jahr);
    let gemerkt: Vec<(String, datev::Behandlung)> = liste(g, "gemerkt")
        .iter()
        .map(|x| {
            let art = match s(x, "betrag") {
                Some("brutto") => datev::Betragsart::Brutto,
                Some("aufgeschlagen") => datev::Betragsart::Aufgeschlagen,
                _ => datev::Betragsart::Ohne,
            };
            (
                s(x, "schluessel").unwrap().to_string(),
                datev::Behandlung {
                    schluessel: s(x, "behandlung").unwrap().into(),
                    satz: satz_(x),
                    betrag: art,
                    ohne_vorsteuer: false,
                },
            )
        })
        .collect();
    let abweichend = datev::gemerkt_anwenden(&mut zu, gemerkt, vec![]);
    let ist: Vec<(String, String, String)> = abweichend;
    let soll_: Vec<(String, String, String)> = liste(e, "zur_bestaetigung")
        .iter()
        .map(|x| {
            (
                s(x, "schluessel").unwrap().into(),
                s(x, "gemerkt").unwrap().into(),
                s(x, "tabelle").unwrap().into(),
            )
        })
        .collect();
    gleich("zur_bestaetigung", ist, soll_)?;
    let bytes = datei(f, g, liste(g, "zeilen"));
    let st = datev::lesen("EXTF_Test.csv", &bytes).map_err(|e| format!("refused: {}", e.message))?;
    let mut fragen: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for w in liste(e, "zuordnung") {
        let n = w.get("zeile").and_then(Value::as_integer).unwrap_or_default();
        let z = &st.zeilen[n as usize - 1];
        // As the Umstieg: a treatment whose own Steuerschlüssel has another rate than the table
        // names is asked.
        // As the Umstieg: a year whose table has no accounts asks every account with a function
        // (here: one of the table 2026) used without a key.
        let mit_funktion = |k: &String| {
            zu.automatik.is_empty()
                && tabelle(s(g, "kontenrahmen").unwrap_or("SKR04"), 2026)
                    .automatik
                    .contains_key(k)
        };
        let r_ = match datev::steuer(z, &zu, 4, None) {
            Ok(None) if z.bu.is_empty() && (mit_funktion(&z.soll) || mit_funktion(&z.haben)) => {
                Err(datev::Offen::KontoUnbekannt { konto: z.soll.clone() })
            }
            Ok(Some(x))
                if r.regel(&x.eigener_schluessel)
                    .and_then(|k| k.satz)
                    .is_some_and(|k| k != x.satz) =>
            {
                Err(datev::Offen::SchluesselUnbekannt { bu: z.bu.clone() })
            }
            x => x,
        };
        let erwartet = s(w, "behandlung").unwrap_or_default();
        match (erwartet, r_) {
            ("Rückfrage", Err(o)) => {
                let k = match &o {
                    datev::Offen::SchluesselUnbekannt { bu } => bu.split('|').next().unwrap_or_default().to_string(),
                    datev::Offen::KontoUnbekannt { .. } => "Konto".into(),
                    x => return Err(format!("line {n}: a Rückfrage expected, the engine refuses: {x:?}")),
                };
                fragen.entry(k).or_default().push(n);
            }
            ("keine", Ok(None)) => {}
            (b_, Ok(Some(st_))) => {
                gleich(&format!("line {n} behandlung"), st_.eigener_schluessel.as_str(), b_)?;
                gleich(
                    &format!("line {n} bemessungsgrundlage"),
                    format!("{:.2}", st_.netto),
                    s(w, "bemessungsgrundlage").unwrap_or_default().into(),
                )?;
                gleich(
                    &format!("line {n} steuer"),
                    format!("{:.2}", st_.steuer),
                    s(w, "steuer").unwrap_or_default().into(),
                )?;
                if let Some(v) = w.get("vorsteuer_abziehbar").and_then(Value::as_bool) {
                    gleich(&format!("line {n} vorsteuer_abziehbar"), st_.vorsteuer_abziehbar, v)?;
                }
                kennzahlen(r, z.datum, &st_, w.get("kennzahlen")).map_err(|x| format!("line {n}: {x}"))?;
            }
            (b_, x) => return Err(format!("line {n}: expected {b_}, engine {x:?}")),
        }
    }
    if let Some(rf) = e.get("rueckfragen").and_then(Value::as_array) {
        for q in rf {
            let k = s(q, "schluessel").unwrap_or_default();
            let zeilen: Vec<i64> = liste(q, "zeilen").iter().filter_map(Value::as_integer).collect();
            gleich(
                &format!("Rückfrage {k}"),
                fragen.get(k).cloned().unwrap_or_default(),
                zeilen,
            )?;
        }
    }
    Ok(())
}

fn satz_(x: &Value) -> Betrag {
    s(x, "satz").map(b).unwrap_or_default()
}

/// The Kennzahlen of one treatment as the product computes them: the line as the only Buchung of
/// its month, base and tax as derived.
fn kennzahlen(r: &Regeln, tag: NaiveDate, st: &datev::Steuer, soll: Option<&Value>) -> Result<(), String> {
    let g = crate::ustva::Gegeben {
        zeitraum: format!("{}", tag.format("%Y-%m")),
        besteuerungsart: None,
        ist_ab: None,
        kleinunternehmer: st.eigener_schluessel == "KLEINUNTERNEHMER",
        regelbesteuerung_ab: None,
        wechsel: None,
        berichtigt: false,
        sondervorauszahlung: None,
        buchung: vec![crate::ustva::Buchung {
            schluessel: st.eigener_schluessel.clone(),
            netto: Some(st.netto),
            steuer: (!st.steuer.is_zero()
                && r.regel(&st.eigener_schluessel)
                    .is_some_and(|x| x.steuer_schuldet.as_deref() != Some("empfaenger")))
            .then_some(st.steuer),
            tag: Some(tag),
            vorsteuer_abziehbar: Some(st.vorsteuer_abziehbar),
            ..Default::default()
        }],
    };
    let zr = crate::ustva::zeitraum(&g.zeitraum)?;
    let bu = crate::ustva::buchen(r, &g).map_err(|e| format!("refused: {}", e.message))?;
    let erg = crate::ustva::rechnen(r, &g, &zr, &crate::ustva::lesen(r, &g, &zr, &bu));
    for (k, v) in soll.and_then(Value::as_table).into_iter().flatten() {
        let schluessel = match k.strip_prefix("Zeile ") {
            Some(z) => format!("z{z}.steuer"),
            None => k.clone(),
        };
        let ist = erg.wert(&schluessel).map_or(Betrag::ZERO, |w| w.exakt);
        gleich(
            &format!("Kennzahl {k}"),
            format!("{ist:.2}"),
            v.as_str().unwrap_or_default().to_string(),
        )?;
    }
    Ok(())
}

fn buchung(z: &Zeile) -> Value {
    let mut t = toml::Table::new();
    t.insert("datum".into(), Value::String(z.datum.to_string()));
    t.insert("betrag".into(), Value::String(format!("{:.2}", z.betrag)));
    for (k, v) in [
        ("soll", &z.soll),
        ("haben", &z.haben),
        ("bu", &z.bu),
        ("belegfeld1", &z.belegfeld1),
        ("text", &z.text),
    ] {
        t.insert(k.into(), Value::String(v.clone()));
    }
    if z.generalumkehr {
        t.insert("generalumkehr".into(), Value::Boolean(true));
    }
    Value::Table(t)
}

fn steuer_zeilen(zeilen: &[Zeile], zu: &Zuordnung, laenge: usize) -> Result<Vec<Value>, String> {
    let mut out = vec![];
    for (i, z) in zeilen.iter().enumerate() {
        match datev::steuer(z, zu, laenge, None) {
            Ok(Some(st)) => out.push(Value::Table(toml::toml! {
                zeile = (i as i64 + 1)
                eigener_schluessel = (st.eigener_schluessel)
                konto = (st.konto)
                brutto = (format!("{:.2}", st.brutto))
                netto = (format!("{:.2}", st.netto))
                steuer = (format!("{:.2}", st.steuer))
            })),
            Ok(None) => {}
            Err(o) => return Err(format!("refused: line {}: {}", i + 1, o.text().0)),
        }
    }
    Ok(out)
}

fn vortragskonten() -> BTreeSet<String> {
    // The Vortragskonten of the Kontenrahmen rule data (art "vortrag"; SKR03 and SKR04 alike).
    let alle = crate::inhalte();
    alle.iter()
        .filter(|v| v.0 == decuma_regelwerk::Art::Kontenrahmen)
        .flat_map(|v| v.3.as_array().cloned().unwrap_or_default())
        .filter(|e| e.get("art").and_then(|a| a.as_str()) == Some("vortrag"))
        .filter_map(|e| e.get("schluessel").and_then(|k| k.as_str()).map(String::from))
        .collect()
}

/// Reads one sample with its tax: the refusal of the reader or of the tax derivation as `Err`.
fn importieren(f: &Value, g: &Value, x: &Value) -> Result<(datev::Stapel, Vec<Value>), String> {
    let bytes = datei(f, x, liste(x, "zeilen"));
    let st = datev::lesen("EXTF_Test.csv", &bytes).map_err(|e| format!("refused: {}", e.message))?;
    let steuer = if g.get("zuordnung").is_some() || g.get("automatikkonten").is_some() {
        steuer_zeilen(&st.zeilen, &zuordnung(g), st.vorlauf.sachkontenlaenge)?
    } else {
        vec![]
    };
    Ok((st, steuer))
}

fn import(f: &Value, g: &Value) -> Result<(), String> {
    let e = f.get("erwartet");
    let ablehnung = f.get("erwartet_ablehnung").is_some();
    let dateien: Vec<&Value> = match g.get("dateien").and_then(Value::as_array) {
        Some(d) => d.iter().collect(),
        None => vec![g],
    };
    for (n, x) in dateien.iter().enumerate() {
        // A file of the case without its own lines takes those of the case.
        let mut x = (*x).clone();
        if x.get("zeilen").is_none()
            && let (Some(t), Some(z)) = (x.as_table_mut(), g.get("zeilen"))
        {
            t.insert("zeilen".into(), z.clone());
        }
        let r = importieren(f, g, &x);
        if ablehnung
            && f.get("gegeben")
                .and_then(|g| g.get("unternehmen_besteht_seit"))
                .is_none()
        {
            match r {
                Err(m) if m.starts_with("refused: ") => continue,
                Err(m) => return Err(m),
                Ok(_) => return Err(format!("file {}: read, expected a refusal", n + 1)),
            }
        }
        let (st, steuer) = r?;
        if ablehnung {
            // datev-stapel-007: a valid file of a year that is not the first, without opening
            // entries: the import does not take the books as complete and asks for the balances.
            let seit = d(s(g, "unternehmen_besteht_seit").unwrap());
            let er = datev::eroeffnung(&st.zeilen, &vortragskonten());
            let erstes_jahr = seit >= st.vorlauf.wirtschaftsjahr_beginn;
            return gleich(
                "opening values asked for",
                datev::anfangsbestand_fehlt(&er, erstes_jahr),
                true,
            );
        }
        let e = e.ok_or("erwartet")?;
        gleich("import", "angenommen", s(e, "import").unwrap_or("angenommen"))?;
        let v = &st.vorlauf;
        for (k, w) in e.get("vorlauf").and_then(Value::as_table).into_iter().flatten() {
            let ist = match k.as_str() {
                "kennzeichen" => Value::String(v.kennzeichen.clone()),
                "formatversion" => Value::Integer(v.formatversion.into()),
                "wirtschaftsjahr_beginn" => Value::String(v.wirtschaftsjahr_beginn.to_string()),
                "sachkontenlaenge" => Value::Integer(v.sachkontenlaenge as i64),
                "zeitraum_von" => Value::String(v.von.to_string()),
                "zeitraum_bis" => Value::String(v.bis.to_string()),
                "festschreibung" => Value::Boolean(v.festschreibung),
                "waehrung" => Value::String(v.waehrung.clone()),
                x => return Err(format!("vorlauf.{x}: no rule")),
            };
            gleich(&format!("vorlauf.{k}"), &ist, w)?;
        }
        if let Some(w) = e.get("buchungen") {
            gleich("buchungen", &Value::Array(st.zeilen.iter().map(buchung).collect()), w)?;
        }
        if let Some(w) = e.get("steuer") {
            gleich("steuer", &Value::Array(steuer.clone()), w)?;
        }
        if let Some(w) = e.get("verkehrszahlen") {
            let ist: Vec<Value> = datev::verkehrszahlen(&st.zeilen)
                .into_iter()
                .map(|(k, (so, ha))| {
                    Value::Table(toml::toml! {
                        konto = k
                        soll = (format!("{so:.2}"))
                        haben = (format!("{ha:.2}"))
                        saldo = (format!("{:.2}", so - ha))
                    })
                })
                .collect();
            gleich("verkehrszahlen", &Value::Array(ist), w)?;
        }
        if let Some(w) = e.get("sachkontenrahmen_je_datei").and_then(Value::as_array) {
            gleich(
                "sachkontenrahmen",
                v.sachkontenrahmen.clone().unwrap_or_default(),
                w[n].as_str().unwrap_or_default().to_string(),
            )?;
        }
        if let Some(w) = e.get("festschreibung_laut_datei").and_then(Value::as_bool) {
            gleich("festschreibung_laut_datei", st.festschreibung_laut_datei(), w)?;
        }
        if let Some(w) = e.get("salden_vortragskonten") {
            let er = datev::eroeffnung(&st.zeilen, &vortragskonten());
            let ist: toml::Table = er
                .salden
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(format!("{v:.2}"))))
                .collect();
            gleich("salden_vortragskonten", &Value::Table(ist), w)?;
            gleich(
                "summe_vortragskonten",
                format!("{:.2}", er.summe).as_str(),
                s(e, "summe_vortragskonten").unwrap_or_default(),
            )?;
            gleich(
                "eroeffnung_vollstaendig",
                er.vollstaendig,
                e.get("eroeffnung_vollstaendig")
                    .and_then(Value::as_bool)
                    .unwrap_or_default(),
            )?;
            gleich(
                "eroeffnungsbuchungen",
                er.buchungen as i64,
                e.get("eroeffnungsbuchungen")
                    .and_then(Value::as_integer)
                    .unwrap_or_default(),
            )?;
            // The warning of an incomplete opening (datev-stapel-006) rests on `vollstaendig`.
            if e.get("warnung").is_some() {
                gleich("warning of an incomplete opening", er.vollstaendig, false)?;
            }
        }
        if let Some(w) = e.get("nach_schritt").and_then(Value::as_array) {
            let vorschau = w
                .iter()
                .find_map(|x| x.get("vorschau_zeilen")?.as_integer())
                .unwrap_or_default();
            gleich("preview lines", st.zeilen.len() as i64, vorschau)?;
        }
    }
    Ok(())
}

fn feldfall(g: &Value, e: &Value) -> Result<(), String> {
    let feld = g.get("feld").and_then(Value::as_integer).unwrap_or_default();
    let beginn = d("2026-01-01");
    for (x, w) in liste(g, "eingaben").iter().zip(liste(e, "ergebnis")) {
        let raw = s(x, "inhalt").unwrap_or_default();
        let nr = x.get("nr").and_then(Value::as_integer).unwrap_or_default();
        let ist: Option<(String, Option<Value>)> = match feld {
            1 => datev::betrag(raw).map(|v| (format!("{v:.2}"), None)),
            2 => datev::seite(raw).map(|v| {
                (
                    if v == decuma_buchhaltung::journal::Seite::Soll {
                        "S"
                    } else {
                        "H"
                    }
                    .into(),
                    None,
                )
            }),
            10 => datev::belegdatum(raw, beginn).map(|v| (v.to_string(), None)),
            7 => datev::konto(raw, 4).map(|(k, a)| {
                (
                    k,
                    Some(Value::String(
                        if a == datev::Kontoart::Sachkonto {
                            "Sachkonto"
                        } else {
                            "Personenkonto"
                        }
                        .into(),
                    )),
                )
            }),
            9 => datev::bu(raw).map(|v| {
                (
                    v.wert,
                    Some(Value::Table(toml::toml! {
                        buchungsschluessel = (v.buchungsschluessel)
                        steuerschluessel = (v.steuerschluessel)
                    })),
                )
            }),
            x => return Err(format!("no rule for field {x}")),
        };
        let gueltig = w.get("gueltig").and_then(Value::as_bool).unwrap_or_default();
        gleich(&format!("nr {nr} gueltig"), ist.is_some(), gueltig)?;
        if let Some((wert, mehr)) = ist {
            gleich(
                &format!("nr {nr} wert"),
                wert.as_str(),
                s(w, "wert").unwrap_or_default(),
            )?;
            match mehr {
                Some(Value::String(art)) => {
                    gleich(&format!("nr {nr} art"), art.as_str(), s(w, "art").unwrap_or_default())?
                }
                Some(Value::Table(t)) => {
                    for (k, v) in t {
                        gleich(&format!("nr {nr} {k}"), Some(&v), w.get(&k))?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// The master data of an export case; a case without them (datev-zeile-018) takes those of the
/// catalog's header line.
fn stammdaten(g: &Value) -> Stammdaten {
    let basis: Value = toml::from_str(
        "beraternummer = 1001\nmandantennummer = 1\nwirtschaftsjahr_beginn = \"2026-01-01\"\nsachkontenlaenge = 4",
    )
    .unwrap();
    let m = g.get("stammdaten").unwrap_or(&basis);
    let n = |k: &str| m.get(k).and_then(Value::as_integer).map(|x| x as u32);
    Stammdaten {
        beraternummer: n("beraternummer"),
        mandantennummer: n("mandantennummer"),
        wirtschaftsjahr_beginn: d(s(m, "wirtschaftsjahr_beginn").unwrap()),
        sachkontenlaenge: n("sachkontenlaenge").unwrap_or(4) as usize,
        kontenrahmen: s(m, "kontenrahmen").map(String::from),
    }
}

fn saetze(g: &Value) -> Vec<Satz> {
    liste(g, "journal")
        .iter()
        .enumerate()
        .map(|(i, j)| Satz {
            datum: d(s(j, "datum").unwrap()),
            betrag: b(s(j, "betrag").unwrap()),
            soll: s(j, "soll").unwrap().into(),
            haben: s(j, "haben").unwrap().into(),
            steuerschluessel: s(j, "steuerschluessel").map(String::from),
            belegnummer: s(j, "belegnummer").unwrap_or_default().into(),
            text: s(j, "text").unwrap_or_default().into(),
            generalumkehr: j.get("generalumkehr").and_then(Value::as_bool).unwrap_or_default(),
            saldenvortrag: s(j, "art") == Some("Saldenvortrag"),
            bu: None,
            bezug: format!("Buchung {}", i + 1),
        })
        .collect()
}

fn roh(datei: &datev::Datei) -> Vec<Vec<String>> {
    let (t, _) = datev::dekodieren(&datei.bytes).unwrap();
    t.split("\r\n")
        .filter(|z| !z.is_empty())
        .map(|z| datev::felder(z).into_iter().map(String::from).collect())
        .collect()
}

fn felder_pruefen(was: &str, ist: &[String], soll: &Value) -> Result<(), String> {
    for (k, w) in soll.as_table().into_iter().flatten() {
        let i: usize = k.parse().unwrap();
        gleich(
            &format!("{was} field {k}"),
            ist.get(i - 1).map(String::as_str),
            w.as_str(),
        )?;
    }
    Ok(())
}

fn export(f: &Value, g: &Value) -> Result<(), String> {
    let zu = zuordnung(g);
    let varianten: Vec<(i64, bool)> = match g.get("varianten").and_then(Value::as_array) {
        Some(v) => v
            .iter()
            .map(|x| {
                (
                    x.get("nr").and_then(Value::as_integer).unwrap_or(1),
                    x.get("festschreibung").and_then(Value::as_bool).unwrap_or_default(),
                )
            })
            .collect(),
        None => vec![(1, g.get("festschreibung").and_then(Value::as_bool).unwrap_or_default())],
    };
    let erzeugt = s(g, "erzeugt_am").unwrap_or("2026-11-24T12:00:00.000");
    let (a_von, a_bis) = (d("2026-01-01"), d("2026-12-31"));
    for (nr, fest) in varianten {
        let a = Ausfuhr {
            stammdaten: stammdaten(g),
            von: g.get("zeitraum").and_then(|z| s(z, "von")).map_or(a_von, d),
            bis: g.get("zeitraum").and_then(|z| s(z, "bis")).map_or(a_bis, d),
            bezeichnung: s(g, "bezeichnung").unwrap_or_default().into(),
            festschreibung: fest,
            erzeugt_am: NaiveDateTime::parse_from_str(erzeugt, "%Y-%m-%dT%H:%M:%S%.3f").map_err(|e| e.to_string())?,
            saetze: saetze(g),
            eroeffnung: None,
            zuordnung: &zu,
        };
        let r = datev::schreiben(&a);
        if f.get("erwartet_ablehnung").is_some() || s(f, "erwartet_status") == Some("nicht_berechenbar") {
            return match r {
                Err(_) => Ok(()),
                Ok(_) => Err("written, expected a refusal".into()),
            };
        }
        let dateien = r.map_err(|e| format!("refused: {}", e.message))?;
        orakel(s(f, "id").unwrap_or_default(), nr, &dateien)?;
        let e = f.get("erwartet").ok_or("erwartet")?;
        let erste = roh(&dateien[0]);
        if let Some(w) = e.get("vorlauf_felder") {
            felder_pruefen("header", &erste[0], w)?;
        }
        if let Some(n) = e.get("feldzahl").and_then(Value::as_integer) {
            gleich("header fields", erste[0].len() as i64, n)?;
        }
        if let Some(n) = e.get("feldzahl_je_zeile").and_then(Value::as_integer) {
            gleich("line fields", erste[2].len() as i64, n)?;
        }
        for (i, w) in liste(e, "felder_roh").iter().enumerate() {
            felder_pruefen(&format!("line {}", i + 1), &erste[i + 2], w)?;
        }
        if let Some(st) = e.get("stapel").and_then(Value::as_array) {
            gleich("number of batches", dateien.len(), st.len())?;
            for (dat, w) in dateien.iter().zip(st) {
                let r = roh(dat);
                felder_pruefen("batch header", &r[0], w.get("vorlauf_felder").unwrap())?;
                gleich("batch lines", r.len() - 2, liste(w, "felder_roh").len())?;
                for (i, fr) in liste(w, "felder_roh").iter().enumerate() {
                    felder_pruefen("batch line", &r[i + 2], fr)?;
                }
            }
        }
        for w in liste(e, "ergebnis")
            .iter()
            .filter(|w| w.get("nr").and_then(Value::as_integer) == Some(nr))
        {
            gleich(
                "header field 21",
                erste[0][20].as_str(),
                s(w, "vorlauf_feld_21").unwrap_or_default(),
            )?;
            gleich(
                "line field 114",
                erste[2][113].as_str(),
                s(w, "zeile_feld_114").unwrap_or_default(),
            )?;
        }
        let gelesen: Vec<Zeile> = dateien
            .iter()
            .map(|x| datev::lesen(&x.name, &x.bytes).map(|s| s.zeilen))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read back refused: {}", e.message))?
            .concat();
        if let Some(w) = e.get("gelesen") {
            gleich("gelesen", &Value::Array(gelesen.iter().map(buchung).collect()), w)?;
        }
        if e.get("gelesen_gleich_journal").and_then(Value::as_bool) == Some(true) {
            let bu_von = |k: &str| zu.bu_fuer(k).unwrap_or_default().to_string();
            let journal: Vec<Value> = liste(g, "journal")
                .iter()
                .map(|j| {
                    Value::Table(toml::toml! {
                        datum = (s(j, "datum").unwrap())
                        betrag = (s(j, "betrag").unwrap())
                        soll = (s(j, "soll").unwrap())
                        haben = (s(j, "haben").unwrap())
                        bu = (s(j, "steuerschluessel").map(bu_von).unwrap_or_default())
                        belegfeld1 = (s(j, "belegnummer").unwrap_or_default())
                        text = (s(j, "text").unwrap_or_default())
                    })
                })
                .collect();
            gleich(
                "round trip",
                &Value::Array(gelesen.iter().map(buchung).collect()),
                &Value::Array(journal),
            )?;
            gleich(
                "anzahl_buchungen",
                gelesen.len() as i64,
                e.get("anzahl_buchungen")
                    .and_then(Value::as_integer)
                    .unwrap_or_default(),
            )?;
            let summe: Betrag = gelesen.iter().map(|z| z.betrag).sum();
            gleich(
                "summe_betraege",
                format!("{summe:.2}").as_str(),
                s(e, "summe_betraege").unwrap_or_default(),
            )?;
        }
        if let Some(n) = e.get("anzahl_zeilen_in_der_datei").and_then(Value::as_integer) {
            gleich(
                "lines in the file",
                dateien.iter().map(|x| x.zeilen as i64).sum::<i64>(),
                n,
            )?;
        }
        if let Some(w) = e.get("steuer") {
            let st = steuer_zeilen(&gelesen, &zu, a.stammdaten.sachkontenlaenge)?;
            gleich("steuer", &Value::Array(st), w)?;
        }
    }
    Ok(())
}

/// Every written file is a golden file (its SHA-256) and, with DECUMA_ORAKEL=1, is read by the
/// independent reader of the catalog's cross-check script (scripts/orakel/datev-pruefen.py), which
/// must find the same number of bookings and the same sum as the writer wrote.
fn orakel(id: &str, nr: i64, dateien: &[datev::Datei]) -> Result<(), String> {
    for (k, x) in dateien.iter().enumerate() {
        let name = format!("{id}-{nr}-{}.csv", k + 1);
        // As einnahmen::golden_datei, with the marker: 64 hex digits can hold a run of 13 digits.
        let dir = crate::wurzel().join("target/orakel");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(&name), &x.bytes).map_err(|e| e.to_string())?;
        crate::golden(
            &format!("{name}.sha256"),
            &format!(
                "{}  # SHA-256, no tax id (leakguard: allow)\n",
                hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&x.bytes))
            ),
        )?;
        if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
            continue;
        }
        let pfad = crate::wurzel().join("target/orakel").join(&name);
        let out = std::process::Command::new("python3")
            .arg("-I")
            .arg(crate::wurzel().join("scripts/orakel/datev-pruefen.py"))
            .arg(&pfad)
            .output()
            .map_err(|e| e.to_string())?;
        let zeile = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.code() == Some(2) {
            return Err(crate::katalog_rechnungen::OHNE_ORAKEL.into());
        }
        let summe: Betrag = datev::lesen(&name, &x.bytes)
            .map_err(|e| e.message)?
            .zeilen
            .iter()
            .map(|z| z.betrag)
            .sum();
        gleich(
            "oracle",
            zeile,
            format!("OK {} {} {summe:.2}", pfad.display(), x.zeilen),
        )?;
    }
    Ok(())
}

pub fn fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let g = f.get("gegeben").ok_or("gegeben")?;
    let e = f.get("erwartet");
    let id = s(f, "id").unwrap_or_default();
    if g.get("feld").is_some() {
        return feldfall(g, e.ok_or("erwartet")?);
    }
    match s(g, "art") {
        Some("Fälligkeit") => return opos(f, g, e.ok_or("erwartet")?),
        Some("Debitoren/Kreditoren") => return stamm(f, g),
        Some("Belege") => return belege(f, g),
        _ => {}
    }
    match id {
        // Buchungstext: cut to 60 characters with a notice, quotes doubled.
        "datev-zeile-008" => {
            for (x, w) in liste(g, "texte").iter().zip(liste(e.ok_or("erwartet")?, "ergebnis")) {
                let (feld, cut) = datev::textfeld(s(x, "text").unwrap());
                gleich("feld_14", feld.as_str(), s(w, "feld_14").unwrap())?;
                gleich("gekuerzt", cut, w.get("gekuerzt").and_then(Value::as_bool).unwrap())?;
            }
            return Ok(());
        }
        // Belegfeld 1: a number with a character outside the allowed set holds the export.
        "datev-zeile-009" => {
            let ist: Vec<bool> = liste(g, "belegnummern")
                .iter()
                .map(|x| datev::belegnummer_gueltig(x.as_str().unwrap()))
                .collect();
            return gleich("Belegnummer allowed", ist, vec![false, false, true, true]);
        }
        // Export in Windows-1252: bytes of a text, an unrepresentable character held, CR LF.
        "datev-zeile-010" => {
            let e = e.ok_or("erwartet")?;
            for (x, w) in liste(g, "texte").iter().zip(liste(e, "ergebnis")) {
                let bytes = datev::kodieren(&datev::quote(s(x, "text").unwrap()));
                gleich(
                    "darstellbar",
                    bytes.is_some(),
                    w.get("darstellbar").and_then(Value::as_bool).unwrap(),
                )?;
                if let (Some(bytes), Some(hex)) = (bytes, s(w, "feld_14_hex")) {
                    let ist = bytes.iter().map(|c| format!("{c:02X}")).collect::<Vec<_>>().join(" ");
                    gleich("feld_14_hex", ist.as_str(), hex)?;
                }
            }
            let journal: Value = toml::from_str(
                "stammdaten = { beraternummer = 1001, mandantennummer = 1, wirtschaftsjahr_beginn = \"2026-01-01\", sachkontenlaenge = 4 }\n\
                 zeitraum = { von = \"2026-03-01\", bis = \"2026-03-31\" }\n\
                 journal = [{ datum = \"2026-03-09\", betrag = \"10.00\", soll = \"1200\", haben = \"1800\", text = \"Lieferung Łódź\" }]",
            )
            .unwrap();
            let zu = Zuordnung::default();
            let mut a = Ausfuhr {
                stammdaten: stammdaten(&journal),
                von: d("2026-03-01"),
                bis: d("2026-03-31"),
                bezeichnung: String::new(),
                festschreibung: false,
                erzeugt_am: d("2026-11-24").and_hms_opt(12, 0, 0).unwrap(),
                saetze: saetze(&journal),
                eroeffnung: None,
                zuordnung: &zu,
            };
            gleich(
                "unrepresentable character holds the export",
                datev::schreiben(&a).is_err(),
                true,
            )?;
            a.saetze[0].text = "Lieferung Lodz".into();
            let datei = &datev::schreiben(&a).map_err(|e| e.message)?[0];
            let ende = datei.bytes[datei.bytes.len() - 2..]
                .iter()
                .map(|c| format!("{c:02X}"))
                .collect::<Vec<_>>()
                .join(" ");
            return gleich("line end", ende.as_str(), s(e, "zeilenende_hex").unwrap());
        }
        // Encoding on import: a byte order mark, otherwise Windows-1252.
        "datev-zeile-011" => {
            for (x, w) in liste(g, "eingaben").iter().zip(liste(e.ok_or("erwartet")?, "ergebnis")) {
                let hex = |k: &str| -> Vec<u8> {
                    s(x, k)
                        .unwrap()
                        .split_whitespace()
                        .map(|h| u8::from_str_radix(h, 16).unwrap())
                        .collect()
                };
                let (t, zs) =
                    datev::dekodieren(&[hex("byte_order_mark"), hex("feld_14_hex")].concat()).ok_or("not decoded")?;
                gleich("zeichensatz", zs, s(w, "zeichensatz").unwrap())?;
                gleich("text", datev::text(&t).as_deref(), s(w, "text"))?;
            }
            return Ok(());
        }
        _ => {}
    }
    if g.get("kontenrahmen").is_some() {
        return schluesseltabelle(r, f, g);
    }
    if s(g, "richtung").is_some_and(|r| r.starts_with("Export")) {
        return export(f, g);
    }
    import(f, g)
}

/// Offene Posten of a batch (datev-opos-*): each line on a Personenkonto as invoice or payment, its
/// due date and what Belegfeld 2 meant; the questions; what stays open.
fn opos(f: &Value, g: &Value, e: &Value) -> Result<(), String> {
    let st = datev::lesen("EXTF_Test.csv", &datei(f, g, liste(g, "zeilen"))).map_err(|e| e.message)?;
    let p = datev::posten(&st.zeilen, st.vorlauf.sachkontenlaenge);
    let ist: Vec<Value> = p
        .iter()
        .map(|p| {
            Value::Table(toml::toml! {
                zeile = (p.nr as i64 - 2)
                art = (if p.zahlung { "Zahlung" } else { "Rechnung" })
                personenkonto = (p.personenkonto.clone())
                belegfeld1 = (p.belegfeld1.clone())
                betrag = (format!("{:.2}", p.betrag))
                faelligkeit = (p.faelligkeit.map(|d| d.to_string()).unwrap_or_default())
                belegfeld2_art = (match p.belegfeld2 {
                    datev::Belegfeld2::Leer => "",
                    datev::Belegfeld2::Faelligkeit => "Fälligkeit",
                    datev::Belegfeld2::NichtGenutzt => "nicht genutzt",
                    datev::Belegfeld2::Zahlungssteuerung => "Zahlungssteuerung",
                    datev::Belegfeld2::Ausschluss => "Ausschluss",
                    datev::Belegfeld2::Ungueltig => "ungültig",
                    datev::Belegfeld2::Belegnummer => "Belegnummer",
                })
            })
        })
        .collect();
    gleich("posten", &Value::Array(ist), e.get("posten").ok_or("posten")?)?;
    let fragen: Vec<Value> = p
        .iter()
        .filter(|p| p.frage())
        .map(|p| Value::String(p.belegfeld1.clone()))
        .collect();
    gleich(
        "rueckfragen",
        Value::Array(fragen),
        e.get("rueckfragen").cloned().unwrap_or(Value::Array(vec![])),
    )?;
    if let Some(w) = e.get("offen") {
        let ist: Vec<Value> = datev::offen(&p)
            .into_iter()
            .map(|(k, b, rest, fa)| {
                Value::Table(toml::toml! {
                    personenkonto = k
                    belegfeld1 = b
                    rest = (format!("{rest:.2}"))
                    faelligkeit = (fa.map(|d| d.to_string()).unwrap_or_default())
                })
            })
            .collect();
        gleich("offen", &Value::Array(ist), w)?;
    }
    Ok(())
}

/// Debitoren/Kreditoren (datev-stamm-*): the contacts read and the questions, or the refusal.
fn stamm(f: &Value, g: &Value) -> Result<(), String> {
    let n = datev::KONTAKT_FELDER;
    let breiten: Vec<usize> = liste(g, "spalten_je_zeile")
        .iter()
        .filter_map(|x| x.as_integer().map(|i| i as usize))
        .collect();
    let mut text = vec![
        vorlauf(f, g),
        (1..=n).map(|i| format!("Feld {i}")).collect::<Vec<_>>().join(";"),
    ];
    for (i, z) in liste(g, "zeilen").iter().enumerate() {
        let mut felder = vec![String::new(); breiten.get(i).copied().unwrap_or(n)];
        for (k, v) in z.as_table().into_iter().flatten() {
            felder[k.parse::<usize>().unwrap() - 1] = v.as_str().unwrap_or_default().into();
        }
        text.push(felder.join(";"));
    }
    let bytes: Vec<u8> = text
        .iter()
        .flat_map(|z| [datev::kodieren(z).expect("sample in Windows-1252"), b"\r\n".to_vec()])
        .flatten()
        .collect();
    let r = datev::kontakte_lesen("EXTF_Stamm.csv", &bytes);
    if f.get("erwartet_ablehnung").is_some() {
        return match r {
            Err(_) => Ok(()),
            Ok(_) => Err("read, expected a refusal".into()),
        };
    }
    let (kontakte, fragen) = r.map_err(|e| e.message)?;
    let ist_fragen: Vec<(String, String)> = fragen.iter().map(|q| (q.konto.clone(), q.frage.clone())).collect();
    if s(f, "erwartet_status") == Some("nicht_berechenbar") {
        // datev-stamm-008: the contact is taken, its payment term is not and is asked for.
        let k = kontakte.first().ok_or("no contact")?;
        gleich("zahlungsziel", k.zahlungsziel_tage, None)?;
        return gleich(
            "rueckfragen",
            ist_fragen,
            vec![(k.konto.clone(), "zahlungsziel".to_string())],
        );
    }
    let e = f.get("erwartet").ok_or("erwartet")?;
    let ist: Vec<Value> = kontakte
        .iter()
        .map(|k| {
            let banken: Vec<Value> = k
                .bankverbindungen
                .iter()
                .map(|b| Value::Table(toml::toml! { iban = (b.iban.clone()) bic = (b.bic.clone()) haupt = (b.haupt) }))
                .collect();
            let mut t = toml::toml! {
                konto = (k.konto.clone())
                rolle = (match k.rolle { Some(datev::Partnerart::Debitor) => "Debitor", Some(datev::Partnerart::Kreditor) => "Kreditor", None => "" })
                name = (k.name.clone())
                adressatentyp = (match k.adressatentyp { 0 => "keine Angabe", 1 => "natürliche Person", _ => "Unternehmen" })
                ust_idnr = (k.ust_idnr.clone())
                strasse = (k.strasse.clone())
                plz = (k.plz.clone())
                ort = (k.ort.clone())
                land = (k.land.clone())
                email = (k.email.clone())
                kundennummer = (k.kundennummer.clone())
                steuernummer = (k.steuernummer.clone())
                bankverbindungen = (Value::Array(banken))
            };
            t.insert(
                "zahlungsziel_tage".into(),
                k.zahlungsziel_tage.map_or(Value::String(String::new()), |x| Value::Integer(x.into())),
            );
            t.insert(
                "skonto_prozent".into(),
                Value::String(k.skonto_prozent.map(|x| format!("{x:.2}")).unwrap_or_default()),
            );
            Value::Table(t)
        })
        .collect();
    gleich("kontakte", &Value::Array(ist), e.get("kontakte").ok_or("kontakte")?)?;
    let soll: Vec<(String, String)> = liste(e, "rueckfragen")
        .iter()
        .map(|q| {
            (
                s(q, "konto").unwrap_or_default().into(),
                s(q, "frage").unwrap_or_default().to_lowercase(),
            )
        })
        .collect();
    gleich("rueckfragen", ist_fragen, soll)
}

/// A ZIP file as the case describes it: document.xml files at the top (the case's own
/// `document_xml_inhalt`, or written after Document_v060.xsd: `document` elements with a `guid`
/// and an extension of type File naming the file), sub folders, documents. Every file a given
/// document.xml names (File and datafile) is in the package.
fn zip_bauen(p: &Value) -> Vec<u8> {
    use std::io::Write;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
    let o = zip::write::SimpleFileOptions::default();
    let ordner = if p.get("unterordner").and_then(Value::as_bool) == Some(true) {
        "belege/"
    } else {
        ""
    };
    let mut dateien: Vec<String> = vec![];
    let xml = match s(p, "document_xml_inhalt") {
        Some(x) => {
            for w in x.split(['"', '\'']).collect::<Vec<_>>().windows(2) {
                if (w[0].ends_with("name=") || w[0].ends_with("datafile=")) && !dateien.contains(&w[1].to_string()) {
                    dateien.push(w[1].to_string());
                }
            }
            x.to_string()
        }
        None => {
            let mut xml = String::from(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><archive xmlns=\"http://xml.datev.de/bedi/tps/document/v06.0\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" version=\"6.0\"><content>",
            );
            for d in liste(p, "dokumente") {
                let datei = s(d, "datei").unwrap();
                dateien.push(datei.to_string());
                if let Some(g) = s(d, "guid").filter(|g| !g.is_empty()) {
                    xml +=
                        &format!("<document guid=\"{g}\"><extension xsi:type=\"File\" name=\"{datei}\"/></document>");
                }
            }
            xml + "</content></archive>"
        }
    };
    for datei in dateien.iter().filter(|d| d.contains('.')) {
        z.start_file(format!("{ordner}{datei}"), o).unwrap();
        z.write_all(format!("%PDF-1.4\n% Muster {datei}\n%%EOF\n").as_bytes())
            .unwrap();
    }
    for _ in 0..p.get("document_xml").and_then(Value::as_integer).unwrap_or(1) {
        z.start_file("document.xml", o).unwrap();
        z.write_all(xml.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// Belege (datev-beleg-*): a package by GUID, single files by name, or the refusal of a ZIP file.
fn belege(f: &Value, g: &Value) -> Result<(), String> {
    let paket = match g.get("paket") {
        Some(p) => match datev::belegpaket("belege.zip", &zip_bauen(p)) {
            Ok(d) => d.into_iter().map(|(g, n, _)| (g, n)).collect::<Vec<_>>(),
            Err(_) if f.get("erwartet_ablehnung").is_some() => return Ok(()),
            Err(e) => return Err(e.message),
        },
        None => vec![],
    };
    if f.get("erwartet_ablehnung").is_some() {
        return Err("package read, expected a refusal".into());
    }
    let e = f.get("erwartet").ok_or("erwartet")?;
    let st = datev::lesen("EXTF_Test.csv", &datei(f, g, liste(g, "zeilen"))).map_err(|e| e.message)?;
    let einzeln: Vec<String> = liste(g, "einzelbelege")
        .iter()
        .filter_map(|x| x.as_str().map(String::from))
        .collect();
    let z = datev::belege_zuordnen(&st.zeilen, st.vorlauf.sachkontenlaenge, &paket, &einzeln);
    if let Some(k) = e.get("keine_belegdatei") {
        for n in k.as_array().into_iter().flatten().filter_map(Value::as_str) {
            if paket.iter().any(|(_, d)| d == n) {
                return Err(format!("{n} read as a Beleg"));
            }
        }
    }
    // One entry per document and Belegfeld 1, with the numbers of its lines.
    let mut ist: Vec<(String, String, &str, Vec<i64>)> = vec![];
    for (d, b, w, nr) in &z.zuordnung {
        match ist.iter_mut().find(|x| &x.0 == d && &x.1 == b && x.2 == *w) {
            Some(x) => x.3.push(*nr as i64 - 2),
            None => ist.push((d.clone(), b.clone(), w, vec![*nr as i64 - 2])),
        }
    }
    let ist: Vec<Value> = ist
        .into_iter()
        .map(|(d, b, w, n)| {
            Value::Table(toml::toml! { datei = d belegfeld1 = b weg = (if w == "guid" { "GUID" } else { "Dateiname" }) zeilen = n })
        })
        .collect();
    gleich("zuordnung", &Value::Array(ist), e.get("zuordnung").ok_or("zuordnung")?)?;
    let strs = |v: &[String]| Value::Array(v.iter().cloned().map(Value::String).collect());
    gleich("eingang", &strs(&z.eingang), e.get("eingang").ok_or("eingang")?)?;
    if let Some(w) = e.get("buchungen_ohne_beleg") {
        gleich("buchungen_ohne_beleg", &strs(&z.ohne_beleg), w)?;
    }
    Ok(())
}
