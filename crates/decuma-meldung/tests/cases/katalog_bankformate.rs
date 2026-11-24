//! Runner of the ported bank statement format catalog (`tests/cases/katalog-bankformate`): each
//! sample through the readers of `decuma_buchhaltung::bankformat` (camt.053, MT940, CSV by a
//! profile) and, for a file that overlaps one read before, through the continuity check of the
//! import (`bank::einordnen`), all without a database. Field cases call the reader's own field
//! functions. A case the product cannot take is listed in the catalog's `abweichungen.toml`.

use decuma_buchhaltung::bank;
use decuma_buchhaltung::bankformat::{self, Auszug, Datumsformat, Kodierung, Profil, Vorzeichen, Zeile};
use decuma_core::Betrag;
use toml::Value;

use crate::regeln::Regeln;

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn liste<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn betrag(x: &str) -> Betrag {
    x.parse().expect("amount")
}

fn soll<T: PartialEq + std::fmt::Debug>(was: &str, ist: T, soll: T) -> Result<(), String> {
    if ist == soll {
        Ok(())
    } else {
        Err(format!("{was}: engine {ist:?}, expected {soll:?}"))
    }
}

fn kodierung(name: &str) -> Result<Kodierung, String> {
    serde_json::from_value(serde_json::json!(name.to_lowercase())).map_err(|e| format!("encoding {name}: {e}"))
}

fn zeichen(v: &Value, k: &str) -> Option<char> {
    s(v, k).and_then(|x| x.chars().next())
}

/// The catalog's CSV profile as a mapping profile of the product: columns by their headings.
fn profil(p: &Value) -> Result<Profil, String> {
    let k: Vec<&str> = liste(p, "ueberschriften").iter().filter_map(Value::as_str).collect();
    let spalte = |n: &str| k.iter().position(|x| *x == n).map(|i| i + 1);
    let vor = p
        .get("zeilen_vor_den_ueberschriften")
        .and_then(Value::as_integer)
        .unwrap_or(0);
    let j = serde_json::json!({
        "trennzeichen": s(p, "trennzeichen").unwrap_or(";"),
        "kodierung": s(p, "kodierung").unwrap_or("UTF-8").to_lowercase(),
        "kopfzeilen": vor + 1,
        "ueberschriften": k,
        "datumsformat": s(p, "datumsformat"),
        "dezimaltrenner": s(p, "dezimalzeichen"),
        "tausendertrenner": zeichen(p, "tausenderzeichen"),
        "spalten": { "buchungstag": spalte("Buchungstag"), "valuta": spalte("Valuta"), "betrag": spalte("Betrag"),
                     "saldo": spalte("Saldo"), "name": spalte("Gegenpartei"), "verwendungszweck": spalte("Verwendungszweck") },
        "vorzeichen": { "art": "im_betrag" },
    });
    serde_json::from_value(j).map_err(|e| format!("profile: {e}"))
}

/// A camt file of the catalog, an MT940 sample (shown with plain line breaks, standing for CR LF)
/// or a CSV file.
fn bytes(format: &str, datei: &str) -> Vec<u8> {
    if format == "MT940" {
        datei.trim_start().replace('\n', "\r\n").into_bytes()
    } else {
        datei.trim_start().as_bytes().to_vec()
    }
}

fn umsatz(ist: &Zeile, e: &Value, i: usize) -> Result<(), String> {
    let mut d = vec![];
    let mut pruef = |r: Result<(), String>| {
        if let Err(x) = r {
            d.push(format!("line {}: {x}", i + 1));
        }
    };
    let m = ist.mt86.as_ref();
    for (k, v) in e.as_table().into_iter().flatten() {
        let v = v.as_str().map(String::from);
        let ist_text = |x: Option<&str>| x.map(String::from);
        pruef(match k.as_str() {
            "bankreferenz" => soll(k, ist.bankreferenz.clone(), v),
            "buchungsdatum" => soll(k, Some(ist.buchungstag.to_string()), v),
            "valuta" => soll(k, ist.valuta.map(|x| x.to_string()), v),
            "betrag" => soll(k, ist.betrag, betrag(&v.unwrap_or_default())),
            "storno" => soll(k, ist.storno, e.get(k).and_then(Value::as_bool).unwrap_or_default()),
            // One line per Ntry; a batch of several details is compared by the number of lines.
            "details" => Ok(()),
            "verwendungszweck" => soll(k, Some(ist.verwendungszweck.clone()), v),
            "freitext" => soll(k, m.is_none().then(|| ist.verwendungszweck.clone()), v),
            "name_gegenpartei" | "gegenpartei" => soll(k, ist.name.clone(), v),
            "geschaeftsvorfallcode" => soll(k, m.map(|m| m.geschaeftsvorfallcode.clone()), v),
            "buchungstext" => soll(k, ist_text(m.and_then(|m| m.buchungstext.as_deref())), v),
            "primanota" => soll(k, ist_text(m.and_then(|m| m.primanota.as_deref())), v),
            "ende_zu_ende_referenz" => soll(k, ist_text(m.and_then(|m| m.ende_zu_ende_referenz.as_deref())), v),
            "bic_gegenpartei" => soll(k, ist_text(m.and_then(|m| m.bic.as_deref())), v),
            _ => Err(format!("{k}: not compared by the runner")),
        });
    }
    if d.is_empty() { Ok(()) } else { Err(d.join("; ")) }
}

fn umsaetze(ist: &[Zeile], soll_: &[Value]) -> Result<(), String> {
    soll("number of lines", ist.len(), soll_.len())?;
    let d: Vec<String> = ist
        .iter()
        .zip(soll_)
        .enumerate()
        .filter_map(|(i, (z, e))| umsatz(z, e, i).err())
        .collect();
    if d.is_empty() { Ok(()) } else { Err(d.join("; ")) }
}

fn auszug(a: &Auszug, e: &Value) -> Result<(), String> {
    soll("konto", a.konto.as_deref(), s(e, "konto"))?;
    soll(
        "nummer",
        a.nummer.map(i64::from),
        e.get("nummer").and_then(Value::as_integer),
    )?;
    let sa = a.salden.ok_or("no balances")?;
    soll(
        "anfangssaldo",
        sa.anfang.betrag,
        betrag(s(e, "anfangssaldo").unwrap_or_default()),
    )?;
    soll(
        "schlusssaldo",
        sa.ende.betrag,
        betrag(s(e, "schlusssaldo").unwrap_or_default()),
    )?;
    soll(
        "saldenprobe",
        bankformat::saldenprobe(a).is_ok(),
        e.get("saldenprobe").and_then(Value::as_bool).unwrap_or(true),
    )?;
    umsaetze(&a.zeilen, liste(e, "umsaetze"))
}

/// The lines a predecessor statement left in the Bankkonto, and its opening balance.
fn vorgaenger(v: &Value) -> (Betrag, chrono::NaiveDate, Vec<bank::Gehalten>) {
    let zeilen: Vec<Zeile> = liste(v, "umsaetze")
        .iter()
        .map(|u| Zeile {
            buchungstag: s(u, "buchungsdatum").unwrap().parse().unwrap(),
            betrag: betrag(s(u, "betrag").unwrap()),
            bankreferenz: s(u, "bankreferenz").map(String::from),
            ..Default::default()
        })
        .collect();
    let summe: Betrag = zeilen.iter().map(|z| z.betrag).sum();
    let anfang = betrag(s(v, "schlusssaldo").unwrap()) - summe;
    let ab = zeilen.iter().map(|z| z.buchungstag).min().unwrap();
    let k = bank::kennungen(&zeilen);
    (
        anfang,
        ab,
        zeilen
            .iter()
            .zip(k)
            .map(|(z, kennung)| bank::Gehalten {
                buchungstag: z.buchungstag,
                betrag: z.betrag,
                kennung,
                bankreferenz: z.bankreferenz.clone(),
            })
            .collect(),
    )
}

/// Files read one after the other into an empty Bankkonto: per file the lines read and the lines
/// held back, and the change of the bank balance.
fn nacheinander(g: &Value, e: &Value, format: &str) -> Result<(), String> {
    let mut gehalten: Vec<bank::Gehalten> = vec![];
    let mut summe = Betrag::ZERO;
    for (x, soll_) in liste(g, "dateien").iter().zip(liste(e, "nach_datei")) {
        let pr = g.get("profil").map(profil).transpose()?;
        let a = bankformat::ein_auszug(
            bankformat::lesen(&bytes(format, s(x, "datei").unwrap_or_default()), pr.as_ref(), None)
                .map_err(|e| format!("refused: {}", e.message))?,
        )
        .map_err(|e| e.message)?;
        let ab = a.zeilen.iter().map(|z| z.buchungstag).min().ok_or("no lines")?;
        let ein = bank::einordnen(Betrag::ZERO, ab, &gehalten, &a).map_err(|e| format!("refused: {}", e.message))?;
        let n = soll_.get("nr").and_then(Value::as_integer);
        let int = |k: &str| soll_.get(k).and_then(Value::as_integer).map(|v| v as usize);
        soll(&format!("file {n:?} read"), Some(ein.neu.len()), int("eingelesen"))?;
        soll(
            &format!("file {n:?} held back"),
            Some(ein.vorgelegt.len()),
            int("vorgelegt"),
        )?;
        let dazu: Betrag = ein.neu.iter().map(|&i| a.zeilen[i].betrag).sum();
        soll("sum read", dazu, betrag(s(soll_, "summe_eingelesen").unwrap_or("0")))?;
        summe += dazu;
        let k = bank::kennungen(&a.zeilen);
        for &i in &ein.neu {
            gehalten.push(bank::Gehalten {
                buchungstag: a.zeilen[i].buchungstag,
                betrag: a.zeilen[i].betrag,
                kennung: k[i].clone(),
                bankreferenz: a.zeilen[i].bankreferenz.clone(),
            });
        }
    }
    soll(
        "bank balance",
        summe,
        betrag(s(e, "bankbestand_veraendert_um").unwrap_or("0")),
    )
}

/// Reads one file as the import does: the statements, then for a file after a predecessor the
/// continuity check and the lines it would add.
fn importieren(g: &Value, format: &str, datei: &str, p: Option<&Value>) -> Result<Vec<Auszug>, String> {
    let pr = p.map(profil).transpose()?;
    let v =
        bankformat::lesen(&bytes(format, datei), pr.as_ref(), None).map_err(|e| format!("refused: {}", e.message))?;
    if let Some(vg) = g.get("vorgaenger") {
        let (anfang, ab, gehalten) = vorgaenger(vg);
        let a = bankformat::ein_auszug(v).map_err(|e| format!("refused: {}", e.message))?;
        bank::einordnen(anfang, ab, &gehalten, &a).map_err(|e| format!("refused: {}", e.message))?;
        return Ok(vec![a]);
    }
    Ok(v)
}

fn feldfall(format: &str, feld: &str, g: &Value, e: &Value) -> Result<(), String> {
    let mut d = vec![];
    for x in liste(g, "eingaben") {
        let n = x.get("nr").and_then(Value::as_integer).unwrap_or_default();
        let inhalt = s(x, "inhalt").unwrap_or_default();
        let hex = || -> Vec<u8> {
            s(x, "bytes_hex")
                .unwrap_or_default()
                .split_whitespace()
                .map(|h| u8::from_str_radix(h, 16).unwrap())
                .collect()
        };
        let ist: Result<Option<String>, String> = match (format, feld) {
            ("MT940", "Betrag") => Ok(bankformat::mt940_betrag(inhalt).map(|b| b.to_string())),
            ("MT940", _) => kodierung(s(x, "eingestellt").unwrap_or_default()).map(|k| {
                // The name in subfield 32 of a field 86 in an otherwise plain statement.
                let mut f = b":20:X\r\n:25:00000000/0000000001\r\n:28C:1/1\r\n:60F:C270114EUR0,00\r\n:61:2701150115C1,00NTRFNONREF//R-1\r\n:86:166?00X?32".to_vec();
                f.extend(hex());
                f.extend(b"\r\n:62F:C270115EUR1,00\r\n-\r\n");
                bankformat::lesen(&f, None, Some(k))
                    .ok()
                    .and_then(|v| v.into_iter().next())
                    .and_then(|a| a.zeilen.into_iter().next())
                    .and_then(|z| z.name)
            }),
            ("CSV", "Betrag") => Ok(bankformat::csv_betrag(
                inhalt,
                zeichen(x, "dezimalzeichen").unwrap(),
                zeichen(x, "tausenderzeichen"),
            )
            .map(|b| b.to_string())),
            ("CSV", "Buchungsdatum") => Ok(serde_json::from_value::<Datumsformat>(serde_json::json!(s(x, "datumsformat")))
                .ok()
                .and_then(|f| f.lesen(inhalt))
                .map(|t| t.to_string())),
            ("CSV", "Betrag mit Kennzeichenspalte") => {
                let p = g.get("profil").ok_or("profil")?;
                let r = p.get("richtung").ok_or("richtung")?;
                let v = Vorzeichen::Kennzeichen {
                    spalte: 1,
                    soll: s(r, "belastung").unwrap_or_default().into(),
                    haben: s(r, "gutschrift").unwrap_or_default().into(),
                };
                Ok(bankformat::csv_betrag(inhalt, zeichen(p, "dezimalzeichen").unwrap(), zeichen(p, "tausenderzeichen"))
                    .and_then(|b| v.gerichtet(b, s(x, "kennzeichen")))
                    .map(|b| b.to_string()))
            }
            ("CSV", "Verwendungszweck") => {
                kodierung(s(x, "kodierung").unwrap_or_default()).map(|k| bankformat::dekodieren(&hex(), k))
            }
            _ => return Err(format!("field {format}/{feld}: not compared by the runner")),
        };
        let soll_ = liste(e, "ergebnis")
            .iter()
            .find(|y| y.get("nr").and_then(Value::as_integer) == Some(n))
            .ok_or(format!("no expectation for nr {n}"))?;
        let gueltig = soll_.get("gueltig").and_then(Value::as_bool).unwrap_or_default();
        let r = ist.and_then(|i| {
            soll(
                &format!("nr {n}"),
                i,
                gueltig.then(|| s(soll_, "wert").unwrap_or_default().into()),
            )
        });
        if let Err(x) = r {
            d.push(x);
        }
    }
    if d.is_empty() { Ok(()) } else { Err(d.join("; ")) }
}

/// camt versions by the namespace of the root element: booked from, or never (refused; a camt.052
/// preview is not offered, and a version whose rules are not read is not computed).
fn versionen(g: &Value, e: &Value) -> Result<(), String> {
    let mut d = vec![];
    for x in liste(g, "eingaben") {
        let n = x.get("nr").and_then(Value::as_integer);
        let y = liste(e, "ergebnis")
            .iter()
            .find(|y| y.get("nr").and_then(Value::as_integer) == n)
            .ok_or("ergebnis")?;
        let gebucht = bankformat::camt_version(s(x, "namespace").unwrap_or_default()).is_ok();
        if let Err(x) = soll(
            &format!("nr {n:?} booked from"),
            gebucht,
            s(y, "behandlung") == Some("Buchungsgrundlage"),
        ) {
            d.push(x);
        }
    }
    if d.is_empty() { Ok(()) } else { Err(d.join("; ")) }
}

pub fn fall(_: &Regeln, f: &Value) -> Result<(), String> {
    let g = f.get("gegeben").ok_or("gegeben")?;
    let format = s(g, "format").unwrap_or_default();
    let e = f.get("erwartet");
    if let Some(feld) = s(g, "feld") {
        return feldfall(format, feld, g, e.ok_or("erwartet")?);
    }
    if format == "camt" {
        return versionen(g, e.ok_or("erwartet")?);
    }
    let dateien: Vec<(&str, Option<&Value>)> = match s(g, "datei") {
        Some(d) => vec![(d, g.get("profil"))],
        None => liste(g, "dateien")
            .iter()
            .map(|x| {
                (
                    s(x, "datei").unwrap_or_default(),
                    x.get("profil").or_else(|| g.get("profil")),
                )
            })
            .collect(),
    };
    if f.get("erwartet_ablehnung").is_some() || s(f, "erwartet_status") == Some("nicht_berechenbar") {
        for (datei, p) in &dateien {
            match importieren(g, format, datei, *p) {
                Ok(_) => return Err("read, expected a refusal".into()),
                Err(x) if !x.starts_with("refused: ") => return Err(x),
                Err(x) => {
                    // What the refusal has to show (the lines read before and the new ones).
                    for r in f
                        .get("zu_zeigen")
                        .and_then(Value::as_table)
                        .into_iter()
                        .flat_map(|t| t.values())
                    {
                        for r in r.as_array().into_iter().flatten().filter_map(Value::as_str) {
                            if !x.contains(r) {
                                return Err(format!("the refusal does not name {r}: {x}"));
                            }
                        }
                    }
                }
            }
        }
        return Ok(());
    }
    let e = e.ok_or("erwartet")?;
    if e.get("nach_datei").is_some() {
        return nacheinander(g, e, format);
    }
    let (datei, p) = dateien.first().ok_or("datei")?;
    let v = importieren(g, format, datei, *p)?;
    if let Some(soll_) = e.get("auszuege").and_then(Value::as_array) {
        soll("number of statements", v.len(), soll_.len())?;
        for (a, x) in v.iter().zip(soll_) {
            auszug(a, x)?;
        }
    }
    if let Some(t) = s(e, "buchungstag_der_bankbuchung") {
        soll(
            "booking day",
            v[0].zeilen.first().map(|z| z.buchungstag.to_string()),
            Some(t.into()),
        )?;
    }
    // A file without balances is read without a balance check (the import marks it).
    if let Some(st) = e.get("saldenprobe").and_then(|x| s(x, "status")) {
        soll("balance check", v[0].salden.is_none(), st == "nicht_berechenbar")?;
    }
    if let Some(u) = e.get("umsaetze").and_then(Value::as_array) {
        umsaetze(&v[0].zeilen, u)?;
    }
    Ok(())
}
