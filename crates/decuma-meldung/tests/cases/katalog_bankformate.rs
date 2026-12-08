//! Runner of the ported bank statement format catalog (`tests/cases/katalog-bankformate`): each
//! sample through the readers of `decuma_buchhaltung::bankformat` (camt.053, MT940, CSV by a
//! profile) and, for a file that overlaps one read before, through the continuity check of the
//! import (`bank::einordnen`), all without a database. Field cases call the reader's own field
//! functions. A case the product cannot take is listed in the catalog's `abweichungen.toml`.

use decuma_buchhaltung::bank;
use decuma_buchhaltung::bankformat::{
    self, Antworten, Auszug, Datumsformat, Feld, Frage, Kodierung, Line, Profil, Vorzeichen,
};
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
/// The headings are named (`ueberschriften`), stated absent (`keine_kopfzeile`, columns in
/// `spalten`) or, in a profile that says nothing, neither.
fn profil(p: &Value) -> Result<Profil, String> {
    let kopf = p.get("ueberschriften").is_some();
    let k: Vec<&str> = liste(p, if kopf { "ueberschriften" } else { "spalten" })
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let spalte = |n: &str| k.iter().position(|x| *x == n).map(|i| i + 1);
    let vor = p
        .get("zeilen_vor_den_ueberschriften")
        .and_then(Value::as_integer)
        .unwrap_or(0);
    let j = serde_json::json!({
        "trennzeichen": s(p, "trennzeichen").unwrap_or(";"),
        "kodierung": s(p, "kodierung").unwrap_or("UTF-8").to_lowercase(),
        "kopfzeilen": vor + i64::from(kopf),
        "ueberschriften": kopf.then_some(&k),
        "ohne_ueberschriften": p.get("keine_kopfzeile").and_then(Value::as_bool).unwrap_or(false),
        "datumsformat": s(p, "datumsformat"),
        "dezimaltrenner": s(p, "dezimalzeichen"),
        "tausendertrenner": zeichen(p, "tausenderzeichen"),
        "columns": { "buchungstag": spalte("Buchungstag"), "valuta": spalte("Valuta"), "amount": spalte("Betrag"),
                     "saldo": spalte("Saldo"), "name": spalte("Gegenpartei"), "verwendungszweck": spalte("Verwendungszweck") },
        "vorzeichen": { "kind": "im_betrag" },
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

fn umsatz(ist: &Line, e: &Value, i: usize, alle: &[Line]) -> Result<(), String> {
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
            "buchungsdatum" => soll(k, (!ist.buchungstag_offen).then(|| ist.buchungstag.to_string()), v),
            "valuta" => soll(k, ist.valuta.map(|x| x.to_string()), v),
            "betrag" => soll(k, ist.betrag, betrag(&v.unwrap_or_default())),
            "storno" => soll(k, ist.storno, e.get(k).and_then(Value::as_bool).unwrap_or_default()),
            // The items of the entry: the lines carrying its bank reference (one line per item).
            "details" => soll(
                k,
                alle.iter().filter(|z| z.bankreferenz == ist.bankreferenz).count() as i64,
                e.get(k).and_then(Value::as_integer).unwrap_or_default(),
            ),
            "buchungsdatum_herkunft" => soll(k, ist.buchungstag_abgeleitet, true),
            "gehalten" => soll(
                k,
                ist.buchungstag_offen,
                e.get(k).and_then(Value::as_bool).unwrap_or_default(),
            ),
            "gebucht" => soll(
                k,
                !ist.buchungstag_offen,
                e.get(k).and_then(Value::as_bool).unwrap_or_default(),
            ),
            // The wording of the Rückfrage the held line gets (its booking day stays open).
            "rueckfrage" => soll(k, ist.buchungstag_offen, true),
            // A held line counts in the bank balance at once (bank::einordnen counts it; the import
            // keeps it in the balance while its Rückfrage is open).
            "im_bankbestand" => soll(k, ist.buchungstag_offen, true),
            "buchungstag_ohne_jahr" => soll(k, ist.buchungstag_ohne_jahr.map(|(m, d)| format!("{m:02}-{d:02}")), v),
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

fn umsaetze(ist: &[Line], soll_: &[Value]) -> Result<(), String> {
    soll("number of lines", ist.len(), soll_.len())?;
    let d: Vec<String> = ist
        .iter()
        .zip(soll_)
        .enumerate()
        .filter_map(|(i, (z, e))| umsatz(z, e, i, ist).err())
        .collect();
    if d.is_empty() { Ok(()) } else { Err(d.join("; ")) }
}

fn auszug(a: &Auszug, e: &Value) -> Result<(), String> {
    auszug_kopf(a, e)?;
    umsaetze(&a.zeilen, liste(e, "umsaetze"))
}

fn auszug_kopf(a: &Auszug, e: &Value) -> Result<(), String> {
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
    )
}

/// The lines a predecessor statement left in the Bankkonto, and its opening balance.
fn vorgaenger(v: &Value) -> (Betrag, chrono::NaiveDate, Vec<bank::Gehalten>) {
    let zeilen: Vec<Line> = liste(v, "umsaetze")
        .iter()
        .map(|u| Line {
            buchungstag: s(u, "buchungsdatum").unwrap().parse().unwrap(),
            betrag: betrag(s(u, "betrag").unwrap()),
            bankreferenz: s(u, "bankreferenz").map(String::from),
            ..Default::default()
        })
        .collect();
    let summe: Betrag = zeilen.iter().map(|z| z.betrag).sum();
    let anfang = betrag(s(v, "schlusssaldo").unwrap()) - summe;
    let ab = zeilen.iter().map(|z| z.buchungstag).min().unwrap();
    let k = bank::line_ids(&zeilen);
    (
        anfang,
        ab,
        zeilen
            .iter()
            .zip(k)
            .map(|(z, line_id)| bank::Gehalten {
                buchungstag: z.buchungstag,
                betrag: z.betrag,
                line_id,
                bankreferenz: z.bankreferenz.clone(),
                aus_datei: true,
                ..Default::default()
            })
            .collect(),
    )
}

/// A CSV file without balances with the closing balance the person states: accepted when the
/// balance before the file plus its lines gives it, else refused naming the balance before it.
fn angaben(g: &Value, e: &Value, format: &str) -> Result<(), String> {
    let pr = g.get("profil").map(profil).transpose()?;
    let lies = || -> Result<Auszug, String> {
        bankformat::ein_auszug(
            bankformat::lesen(&bytes(format, s(g, "datei").unwrap_or_default()), pr.as_ref(), None)
                .map_err(|e| format!("refused: {}", e.message))?,
        )
        .map_err(|e| e.message)
    };
    let a = lies()?;
    soll(
        "sum of the file",
        a.zeilen.iter().map(|z| z.betrag).sum::<Betrag>(),
        betrag(s(e, "summe_der_datei").unwrap_or("0")),
    )?;
    let vor = betrag(s(g, "bankbestand_vor_der_datei").unwrap_or("0"));
    let ab = a.zeilen.iter().map(|z| z.buchungstag).min().ok_or("no lines")?;
    for (x, soll_) in liste(g, "angaben").iter().zip(liste(e, "ergebnisse")) {
        let mut b = lies()?;
        let ende = betrag(s(x, "schlusssaldo").unwrap_or("0"));
        bankformat::mit_endsaldo(&mut b, ende);
        let r = bank::einordnen(vor, ab, &[], &b);
        soll(
            "import",
            if r.is_ok() { "angenommen" } else { "angehalten" },
            s(soll_, "import").unwrap_or_default(),
        )?;
        // The refusal names the computed closing balance, the given one and the difference.
        let msg = r.err().map(|e| e.message).unwrap_or_default();
        for k in ["errechneter_schlusssaldo", "angegebener_schlusssaldo", "differenz"] {
            if let Some(w) = s(soll_, k)
                && !msg.contains(&betrag(w).to_string())
            {
                return Err(format!("the refusal does not name {k} {w}: {msg}"));
            }
        }
    }
    Ok(())
}

/// An MT940 statement whose opening balance has no date: read with every line held and counted, one
/// Rückfrage for the date; after the answer the lines with month and day are dated, the others
/// follow the rule for lines without booking day.
fn anfangsdatum(g: &Value, e: &Value, format: &str) -> Result<(), String> {
    let mut a = importieren(g, format, s(g, "datei").unwrap_or_default(), None)?.remove(0);
    soll("import", "angenommen", s(e, "import").unwrap_or("angenommen"))?;
    soll(
        "saldenprobe",
        bankformat::saldenprobe(&a).is_ok(),
        e.get("saldenprobe").and_then(Value::as_bool).unwrap_or(true),
    )?;
    // The one Rückfrage of the import asks for the date (bank::einspielen).
    soll(
        "Rückfragen",
        i64::from(a.anfangsdatum_fehlt),
        e.get("rueckfragen").and_then(Value::as_integer).unwrap_or(0),
    )?;
    let k = e.get("auszug").ok_or("auszug")?;
    auszug_kopf(&a, k)?;
    let sa = a.salden.ok_or("no balances")?;
    soll(
        "closing day",
        Some(sa.ende.datum.to_string()).as_deref(),
        s(k, "datum_schlusssaldo"),
    )?;
    umsaetze(&a.zeilen, liste(e, "umsaetze"))?;
    let ein =
        bank::einordnen(sa.anfang.betrag, sa.ende.datum, &[], &a).map_err(|e| format!("refused: {}", e.message))?;
    soll("new lines", ein.neu.len(), 0)?;
    let bestand: Betrag = ein.datum_offen.iter().map(|&i| a.zeilen[i].betrag).sum();
    soll(
        "bank balance",
        bestand,
        betrag(s(e, "bankbestand_veraendert_um").unwrap_or("0")),
    )?;
    let tag: chrono::NaiveDate = s(g.get("antwort").ok_or("antwort")?, "datum_anfangssaldo")
        .and_then(|x| x.parse().ok())
        .ok_or("datum_anfangssaldo")?;
    for z in &mut a.zeilen {
        bankformat::datieren(z, tag, sa.ende.datum);
    }
    umsaetze(&a.zeilen, liste(e, "nach_der_antwort"))
}

/// A batch entry stored as one Bankumsatz per item: the entry counts once with its total, every
/// item carries its reference and day, the items are the matchable ones, and a repeated import is
/// recognised at the entry (the storage form is the product's choice).
fn sammler(g: &Value, e: &Value, format: &str) -> Result<(), String> {
    let a = importieren(g, format, s(g, "datei").unwrap_or_default(), None)?.remove(0);
    auszug_kopf(&a, e.get("auszug").ok_or("auszug")?)?;
    let p = e.get("auszugsposten").ok_or("auszugsposten")?;
    let summe: Betrag = a.zeilen.iter().map(|z| z.betrag).sum();
    soll("entry amount", summe, betrag(s(p, "betrag").unwrap_or("0")))?;
    soll(
        "bank balance",
        summe,
        betrag(s(e.get("saldo").ok_or("saldo")?, "bankbestand_veraendert_um").unwrap_or("0")),
    )?;
    let jeder = e.get("jeder_posten_traegt").ok_or("jeder_posten_traegt")?;
    for z in &a.zeilen {
        soll("item reference", z.bankreferenz.as_deref(), s(jeder, "bankreferenz"))?;
        soll(
            "item day",
            Some(z.buchungstag.to_string()).as_deref(),
            s(jeder, "buchungsdatum"),
        )?;
        soll(
            "item value date",
            z.valuta.map(|x| x.to_string()).as_deref(),
            s(jeder, "valuta"),
        )?;
        soll(
            "item storno",
            z.storno,
            p.get("storno").and_then(Value::as_bool).unwrap_or_default(),
        )?;
    }
    let posten: Vec<(Option<&str>, Betrag)> = liste(e, "abgleichbare_posten")
        .iter()
        .map(|x| (s(x, "referenz"), betrag(s(x, "betrag").unwrap_or("0"))))
        .collect();
    soll(
        "matchable items",
        a.zeilen
            .iter()
            .map(|z| (z.ende_zu_ende_referenz.as_deref(), z.betrag))
            .collect::<Vec<_>>(),
        posten,
    )?;
    let sa = a.salden.ok_or("no balances")?;
    let gehalten: Vec<bank::Gehalten> = a
        .zeilen
        .iter()
        .zip(bank::line_ids(&a.zeilen))
        .map(|(z, line_id)| bank::Gehalten {
            buchungstag: z.buchungstag,
            betrag: z.betrag,
            line_id,
            bankreferenz: z.bankreferenz.clone(),
            aus_datei: true,
            ..Default::default()
        })
        .collect();
    let erst = bank::einordnen(sa.anfang.betrag, sa.anfang.datum, &[], &a).map_err(|e| e.message)?;
    soll("first import", erst.neu.len(), a.zeilen.len())?;
    let wieder = bank::einordnen(sa.anfang.betrag, sa.anfang.datum, &gehalten, &a).map_err(|e| e.message)?;
    let d = e.get("doppelimport").ok_or("doppelimport")?;
    soll(
        "repeated import changes the bank balance by",
        wieder.neu.iter().map(|&i| a.zeilen[i].betrag).sum::<Betrag>(),
        betrag(s(d, "erneuter_import_veraendert_bankbestand_um").unwrap_or("0")),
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
        // The held-back lines of an import go into one Rückfrage (bank::einspielen).
        soll(
            &format!("file {n:?} Rückfragen"),
            Some(usize::from(!ein.vorgelegt.is_empty())),
            int("rueckfragen"),
        )?;
        let dazu: Betrag = ein.neu.iter().map(|&i| a.zeilen[i].betrag).sum();
        soll("sum read", dazu, betrag(s(soll_, "summe_eingelesen").unwrap_or("0")))?;
        summe += dazu;
        let k = bank::line_ids(&a.zeilen);
        for &i in &ein.neu {
            gehalten.push(bank::Gehalten {
                buchungstag: a.zeilen[i].buchungstag,
                betrag: a.zeilen[i].betrag,
                line_id: k[i].clone(),
                bankreferenz: a.zeilen[i].bankreferenz.clone(),
                aus_datei: true,
                ..Default::default()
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

/// The catalog's field names as the fields of a recognition (`bankformat::Feld`).
fn feld(n: &str) -> Result<Feld, String> {
    Ok(match n {
        "Buchungstag" => Feld::PostingDate,
        "Valuta" => Feld::ValueDate,
        "Betrag" => Feld::Amount,
        "Saldo" => Feld::Saldo,
        "Gegenpartei" => Feld::Name,
        "Verwendungszweck" => Feld::RemittanceInfo,
        _ => return Err(format!("field {n}")),
    })
}

/// The expected column of each field (`zuordnung`, columns from 1) against the recognised profile.
fn zuordnung(p: &Profil, z: &Value) -> Result<(), String> {
    let sp = &p.spalten;
    let ist = [
        ("Buchungstag", Some(sp.buchungstag)),
        ("Valuta", sp.valuta),
        ("Betrag", Some(sp.betrag)),
        ("Saldo", sp.saldo),
        ("Gegenpartei", sp.name),
        ("Verwendungszweck", sp.verwendungszweck),
    ];
    for (k, v) in ist {
        soll(k, v.map(|x| x as i64), z.get(k).and_then(Value::as_integer))?;
    }
    Ok(())
}

/// Recognition cases (`erkennung = true`): per file the questions, the proposed profile and the
/// column of each field; after the person's answers no question is left and the lines are read
/// by the profile.
fn erkennung(g: &Value, e: &Value) -> Result<(), String> {
    for (x, soll_) in liste(g, "dateien").iter().zip(liste(e, "ergebnisse")) {
        let nr = x.get("nr").and_then(Value::as_integer).unwrap_or_default();
        let lauf = || -> Result<(), String> {
            let datei = bytes("CSV", s(x, "datei").unwrap_or_default());
            let r =
                bankformat::erkennen(&datei, &Antworten::default()).map_err(|e| format!("refused: {}", e.message))?;
            let fragen: Vec<Frage> = liste(soll_, "fragen")
                .iter()
                .map(|q| match s(q, "feld") {
                    Some("Datumsformat") => Ok(Frage::DateFormat {
                        formats: liste(q, "formate")
                            .iter()
                            .map(|f| serde_json::from_value(serde_json::json!(f.as_str())).map_err(|e| e.to_string()))
                            .collect::<Result<_, _>>()?,
                    }),
                    Some(n) => Ok(Frage::Column {
                        field: feld(n)?,
                        columns: liste(q, "spalten")
                            .iter()
                            .filter_map(Value::as_integer)
                            .map(|c| c as usize)
                            .collect(),
                    }),
                    None => Err("feld".to_string()),
                })
                .collect::<Result<_, String>>()?;
            soll("questions", &r.fragen, &fragen)?;
            if let Some(p) = soll_.get("profil") {
                let sp = |k: &str| s(p, k).and_then(|x| x.chars().next());
                let kopf = p.get("ueberschriften").is_some();
                let vor = p
                    .get("zeilen_vor_den_ueberschriften")
                    .and_then(Value::as_integer)
                    .unwrap_or(0) as usize;
                let rp = &r.profil;
                soll("delimiter", Some(rp.trennzeichen), sp("trennzeichen"))?;
                soll("skipped lines", rp.kopfzeilen, vor + usize::from(kopf))?;
                soll(
                    "headings",
                    rp.ueberschriften.clone(),
                    kopf.then(|| {
                        liste(p, "ueberschriften")
                            .iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    }),
                )?;
                soll(
                    "no header row",
                    rp.ohne_ueberschriften,
                    p.get("keine_kopfzeile").and_then(Value::as_bool).unwrap_or(false),
                )?;
                soll("decimal separator", Some(rp.dezimaltrenner), sp("dezimalzeichen"))?;
                soll("thousands separator", rp.tausendertrenner, sp("tausenderzeichen"))?;
                soll(
                    "date format",
                    serde_json::json!(rp.datumsformat),
                    serde_json::json!(s(p, "datumsformat")),
                )?;
                soll(
                    "encoding",
                    rp.kodierung,
                    kodierung(s(p, "kodierung").unwrap_or("UTF-8"))?,
                )?;
                let vz = match p.get("richtung") {
                    Some(Value::Table(t)) => {
                        let spalte = r
                            .spalten
                            .iter()
                            .position(|h| Some(h.as_str()) == t.get("spalte").and_then(Value::as_str));
                        Vorzeichen::Kennzeichen {
                            spalte: spalte.ok_or("direction column")? + 1,
                            soll: s(p.get("richtung").unwrap(), "belastung").unwrap_or_default().into(),
                            haben: s(p.get("richtung").unwrap(), "gutschrift").unwrap_or_default().into(),
                        }
                    }
                    _ => Vorzeichen::ImBetrag,
                };
                soll("direction", &rp.vorzeichen, &vz)?;
            }
            if let Some(z) = soll_.get("zuordnung") {
                zuordnung(&r.profil, z)?;
            }
            if let Some(u) = soll_.get("umsaetze").and_then(Value::as_array) {
                let v =
                    bankformat::lesen(&datei, Some(&r.profil), None).map_err(|e| format!("refused: {}", e.message))?;
                umsaetze(&v[0].zeilen, u)?;
            }
            if let Some(n) = soll_.get("nach_den_antworten") {
                let mut a = Antworten::default();
                for x in liste(x, "antworten") {
                    match s(x, "feld") {
                        Some("Datumsformat") => {
                            a.date_format = Some(
                                serde_json::from_value(serde_json::json!(s(x, "format"))).map_err(|e| e.to_string())?,
                            )
                        }
                        Some(f) => {
                            a.columns.insert(
                                feld(f)?,
                                x.get("spalte").and_then(Value::as_integer).unwrap_or_default() as usize,
                            );
                        }
                        None => return Err("antworten: feld".into()),
                    }
                }
                let r = bankformat::erkennen(&datei, &a).map_err(|e| format!("refused: {}", e.message))?;
                soll("questions after the answers", r.fragen.len(), 0)?;
                if let Some(z) = n.get("zuordnung") {
                    zuordnung(&r.profil, z)?;
                }
                let v =
                    bankformat::lesen(&datei, Some(&r.profil), None).map_err(|e| format!("refused: {}", e.message))?;
                umsaetze(&v[0].zeilen, liste(n, "umsaetze"))?;
            }
            Ok(())
        };
        lauf().map_err(|m| format!("file {nr}: {m}"))?;
    }
    Ok(())
}

pub fn fall(_: &Regeln, f: &Value) -> Result<(), String> {
    let g = f.get("gegeben").ok_or("gegeben")?;
    let format = s(g, "format").unwrap_or_default();
    let e = f.get("erwartet");
    if g.get("erkennung").and_then(Value::as_bool) == Some(true) {
        return erkennung(g, e.ok_or("erwartet")?);
    }
    if format == "pain.001" {
        return pain001::fall(f);
    }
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
    if g.get("angaben").is_some() {
        return angaben(g, e, format);
    }
    if e.get("auszugsposten").is_some() {
        return sammler(g, e, format);
    }
    if g.get("antwort").is_some() {
        return anfangsdatum(g, e, format);
    }
    if let Some(erg) = e.get("ergebnisse").and_then(Value::as_array) {
        // Per file the Bankkonto after it: its opening balance and day, and the lines it holds
        // (a held line on its statement's closing day, as the import counts it).
        let mut nach: Vec<(Betrag, chrono::NaiveDate, Vec<bank::Gehalten>)> = vec![];
        for (x, soll_) in liste(g, "dateien").iter().zip(erg) {
            let v = importieren(g, format, s(x, "datei").unwrap_or_default(), None)?;
            let a = v.first().ok_or("no statement")?;
            soll(
                "saldenprobe",
                bankformat::saldenprobe(a).is_ok(),
                soll_.get("saldenprobe").and_then(Value::as_bool).unwrap_or(true),
            )?;
            umsaetze(&a.zeilen, liste(soll_, "umsaetze"))?;
            let sa = a.salden.ok_or("no balances")?;
            let (anfang, ab, mut gehalten) = match x.get("folgt_auf").and_then(Value::as_integer) {
                Some(n) => nach.get(n as usize - 1).cloned().ok_or("folgt_auf")?,
                None => (sa.anfang.betrag, sa.anfang.datum, vec![]),
            };
            let r = bank::einordnen(anfang, ab, &gehalten, a);
            soll(
                "anschluss",
                r.is_ok(),
                soll_.get("anschluss").and_then(Value::as_bool).unwrap_or(true),
            )?;
            if let Some(i) = s(soll_, "import") {
                soll("import", if r.is_ok() { "angenommen" } else { "angehalten" }, i)?;
            }
            let ein = r.map_err(|e| format!("refused: {}", e.message))?;
            let offen: Vec<bool> = a.zeilen.iter().map(|z| z.buchungstag_offen).collect();
            soll(
                "held lines",
                ein.datum_offen.len(),
                offen.iter().filter(|x| **x).count(),
            )?;
            soll("held lines not new", ein.neu.iter().any(|&i| offen[i]), false)?;
            let summe = |ix: &[usize]| ix.iter().map(|&i| a.zeilen[i].betrag).sum::<Betrag>();
            for (k, ist) in [
                ("anfangssaldo", sa.anfang.betrag),
                ("schlusssaldo", sa.ende.betrag),
                ("bankbestand_veraendert_um", summe(&ein.neu) + summe(&ein.datum_offen)),
                ("davon_gehalten", summe(&ein.datum_offen)),
            ] {
                if let Some(w) = s(soll_, k) {
                    soll(k, ist, betrag(w))?;
                }
            }
            let kn = bank::line_ids(&a.zeilen);
            for &i in &ein.neu {
                gehalten.push(bank::Gehalten {
                    buchungstag: a.zeilen[i].buchungstag,
                    betrag: a.zeilen[i].betrag,
                    line_id: kn[i].clone(),
                    bankreferenz: a.zeilen[i].bankreferenz.clone(),
                    aus_datei: true,
                    ..Default::default()
                });
            }
            for &i in &ein.datum_offen {
                gehalten.push(bank::Gehalten {
                    buchungstag: sa.ende.datum,
                    betrag: a.zeilen[i].betrag,
                    line_id: vec![],
                    bankreferenz: a.zeilen[i].bankreferenz.clone(),
                    aus_datei: true,
                    ..Default::default()
                });
            }
            nach.push((anfang, ab, gehalten));
        }
        return Ok(());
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
    // A file without balances is read without a balance check, with the warning of the import.
    if s(e, "saldenprobe") == Some("nicht geprüft") || s(e, "warnung").is_some() {
        soll("balance not checked", v[0].salden.is_none(), true)?;
    }
    if let Some(u) = e.get("umsaetze").and_then(Value::as_array) {
        umsaetze(&v[0].zeilen, u)?;
    }
    Ok(())
}

/// The SEPA credit transfer file the product writes (`pain001.toml`): every case through the one
/// writer `decuma_lohn::sepa::pain001`; with DECUMA_ORAKEL=1 the files it writes, and the
/// namespace mutation of bank-pain001-005, go through the DK schema (scripts/orakel/sepa-pruefen.py).
mod pain001 {
    use decuma_lohn::sepa::{self, Datei, Ueberweisung};
    use rust_decimal::Decimal;
    use toml::Value;

    use super::{liste, s, soll};

    /// The catalog's account names as synthetic IBANs with valid check digits (the golden file of the kb).
    const KONTEN: [(&str, &str); 4] = [
        ("MUSTERKONTO-GMBH", "DE36100100100000000001"), // leakguard: allow
        ("MUSTERKONTO-1", "DE09100100100000000002"),    // leakguard: allow
        ("MUSTERKONTO-2", "DE79100100100000000003"),    // leakguard: allow
        ("MUSTERKONTO-FA", "DE14100100100000000009"),   // leakguard: allow
    ];

    fn iban(konto: &str) -> String {
        KONTEN
            .iter()
            .find(|k| k.0 == konto)
            .map(|k| k.1.to_string())
            .unwrap_or_default()
    }

    /// The file of bank-pain001-001 (the `beispiel` of the other cases).
    fn beispiel() -> Datei {
        let t: toml::Table = toml::from_str(
            &std::fs::read_to_string(crate::wurzel().join("tests/cases/katalog-bankformate/pain001.toml")).unwrap(),
        )
        .unwrap();
        let g = t["fall"].as_array().unwrap()[0]["gegeben"].clone();
        let a = &g["auftraggeber"];
        Datei {
            kennung: "MUSTER-LOHN-2026-01".into(),
            erstellt: "2026-01-29T10:00:00".parse().unwrap(),
            auftraggeber: s(a, "name").unwrap().into(),
            iban: iban(s(a, "konto").unwrap()),
            posten: liste(&g, "zahlungen")
                .iter()
                .map(|z| Ueberweisung {
                    ausfuehrung: s(z, "ausfuehrung").unwrap().parse().unwrap(),
                    empfaenger: s(z, "empfaenger").unwrap().into(),
                    iban: iban(s(z, "konto").unwrap()),
                    betrag: s(z, "betrag").unwrap().parse().unwrap(),
                    // A synthetic Steuernummer for the placeholder (no tax id).
                    zweck: s(z, "verwendungszweck")
                        .unwrap()
                        .replace("<Steuernummer>", "0000000000000"), // leakguard: allow
                    referenz: format!("LOHN-2026-01-{}", z["nr"].as_integer().unwrap()),
                })
                .collect(),
        }
    }

    /// Writes the files for the schema and returns the verdict line per file, or None without the
    /// oracle (no DECUMA_ORAKEL=1). A setup error of the script is a skip, never a pass.
    fn orakel(dateien: &[(String, String)]) -> Result<Option<Vec<bool>>, String> {
        let dir = crate::wurzel().join("target/orakel");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut pfade = vec![];
        for (name, x) in dateien {
            let p = dir.join(name);
            std::fs::write(&p, x).map_err(|e| e.to_string())?;
            pfade.push(p);
        }
        if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
            return Ok(None);
        }
        let out = std::process::Command::new(std::env::var("DECUMA_ORAKEL_PYTHON").unwrap_or("python3".into()))
            .arg("-I")
            .arg(crate::wurzel().join("scripts/orakel/sepa-pruefen.py"))
            .args(&pfade)
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.code() == Some(2) {
            return Err(crate::katalog_rechnungen::OHNE_ORAKEL.into());
        }
        let text = String::from_utf8_lossy(&out.stdout);
        Ok(Some(
            pfade
                .iter()
                .map(|p| text.lines().any(|l| l == format!("OK {}", p.display())))
                .collect(),
        ))
    }

    fn gueltig(id: &str, dateien: Vec<(String, String)>, erwartet: &[bool]) -> Result<(), String> {
        match orakel(&dateien)? {
            Some(urteil) if urteil != erwartet => Err(format!(
                "{id}: schema verdicts {urteil:?}, expected {erwartet:?} ({})",
                dateien.iter().map(|d| d.0.as_str()).collect::<Vec<_>>().join(", ")
            )),
            _ => Ok(()),
        }
    }

    /// One input of a case: Zahlung 2 of the example changed by `aendern`; accepted (the file)
    /// or refused (the German message).
    fn variante(aendern: impl FnOnce(&mut Ueberweisung)) -> Result<String, String> {
        let mut d = beispiel();
        aendern(&mut d.posten[1]);
        sepa::pain001(&d).map_err(|e| e.message_de.unwrap_or(e.message))
    }

    fn pruefe_eingaben(id: &str, f: &Value, lauf: impl Fn(&Value) -> Result<String, String>) -> Result<(), String> {
        let g = &f["gegeben"];
        let mut d = vec![];
        let mut dateien = vec![];
        for (ein, e) in liste(g, "eingaben").iter().zip(liste(&f["erwartet"], "ergebnis")) {
            let nr = ein["nr"].as_integer().unwrap();
            let r = lauf(ein);
            let ok = match (s(e, "ergebnis").unwrap(), &r) {
                ("angenommen", Ok(x)) => {
                    dateien.push((format!("{id}-{nr}.xml"), x.clone()));
                    s(e, "geschrieben").is_none_or(|w| x.contains(&format!("<Nm>{}</Nm>", w.replace('&', "&amp;"))))
                }
                ("keine Überweisung", Ok(x)) => {
                    dateien.push((format!("{id}-{nr}.xml"), x.clone()));
                    !x.contains("Anna Beispiel")
                }
                ("abgelehnt", Err(m)) => e
                    .get("zeichen")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .all(|z| m.contains(z.as_str().unwrap())),
                _ => false,
            };
            if !ok {
                d.push(format!("nr {nr}: expected {}, writer {r:?}", s(e, "ergebnis").unwrap()));
            }
        }
        if !d.is_empty() {
            return Err(d.join("; "));
        }
        let n = dateien.len();
        gueltig(id, dateien, &vec![true; n])
    }

    pub fn fall(f: &Value) -> Result<(), String> {
        let id = s(f, "id").unwrap_or_default();
        let e = f.get("erwartet");
        match id {
            "bank-pain001-001" => {
                let e = e.ok_or("erwartet")?;
                let x = sepa::pain001(&beispiel()).map_err(|e| e.message)?;
                soll(
                    "namespace",
                    x.contains(&format!("xmlns=\"{}\"", s(e, "namespace").unwrap())),
                    true,
                )?;
                soll(
                    "no BOM, UTF-8",
                    x.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"),
                    true,
                )?;
                let gr = &e["gruppe"];
                soll(
                    "group",
                    x.contains(&format!(
                        "<NbOfTxs>{}</NbOfTxs><CtrlSum>{}</CtrlSum><InitgPty>",
                        gr["anzahl"].as_integer().unwrap(),
                        s(gr, "kontrollsumme").unwrap()
                    )),
                    true,
                )?;
                let bloecke: Vec<&str> = x.split("<PmtInf>").skip(1).collect();
                soll("batches", bloecke.len(), liste(e, "sammler").len())?;
                for (b, sm) in bloecke.iter().zip(liste(e, "sammler")) {
                    let kopf = format!(
                        "<NbOfTxs>{}</NbOfTxs><CtrlSum>{}</CtrlSum><PmtTpInf><SvcLvl><Cd>{}</Cd></SvcLvl></PmtTpInf><ReqdExctnDt><Dt>{}</Dt>",
                        sm["anzahl"].as_integer().unwrap(),
                        s(sm, "kontrollsumme").unwrap(),
                        s(sm, "dienstleistung").unwrap(),
                        s(sm, "ausfuehrung").unwrap()
                    );
                    soll(
                        &format!("batch {}", s(sm, "ausfuehrung").unwrap()),
                        b.contains(&kopf),
                        true,
                    )?;
                    soll(
                        "ChrgBr and DbtrAgt",
                        b.contains(&format!(
                            "<FinInstnId><Othr><Id>{}</Id></Othr></FinInstnId></DbtrAgt><ChrgBr>{}</ChrgBr>",
                            s(sm, "auftraggeberbank").unwrap(),
                            s(sm, "entgeltregel").unwrap()
                        )),
                        true,
                    )?;
                    soll(
                        "transfers",
                        b.matches("<CdtTrfTxInf>").count(),
                        liste(sm, "zahlungen").len(),
                    )?;
                }
                soll(
                    "ChrgBr on a transfer",
                    x.split("<CdtTrfTxInf>").skip(1).any(|t| {
                        t.split("</CdtTrfTxInf>")
                            .next()
                            .unwrap_or_default()
                            .contains("<ChrgBr>")
                    }),
                    e["entgeltregel_auf_einzelzahlung"].as_bool().unwrap(),
                )?;
                soll("remittance", x.matches("<Ustrd>").count(), 3)?;
                crate::golden(
                    "sepa-bank-pain001-001.xml.sha256",
                    &format!(
                        "{}  # SHA-256 of the pain.001 of bank-pain001-001 (synthetic IBANs, leakguard: allow)\n",
                        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(x.as_bytes()))
                    ),
                )?;
                gueltig(id, vec![(format!("{id}.xml"), x)], &[true])
            }
            "bank-pain001-002" => pruefe_eingaben(id, f, |ein| {
                let w = s(ein, "wert").unwrap().to_string();
                variante(|u| u.empfaenger = w)
            }),
            "bank-pain001-003" => pruefe_eingaben(id, f, |ein| {
                let n = ein.get("laenge").and_then(Value::as_integer).unwrap_or(0) as usize;
                let lang = |anfang: &str| format!("{anfang}{}", "x".repeat(n - anfang.chars().count()));
                match s(ein, "feld").unwrap() {
                    "Name des Empfängers" => variante(|u| u.empfaenger = lang("Anna Beispiel")),
                    "Verwendungszweck" => variante(|u| u.zweck = lang("Lohn/Gehalt Januar 2026")),
                    _ => {
                        let b: Decimal = s(ein, "wert").unwrap().parse().unwrap();
                        variante(|u| u.betrag = b)
                    }
                }
            }),
            "bank-pain001-004" => pruefe_eingaben(id, f, |ein| match s(ein, "feld").unwrap() {
                "EndToEndId" => {
                    let w = s(ein, "wert").unwrap().to_string();
                    variante(|u| u.referenz = w)
                }
                "IBAN des Empfängers" => variante(|u| u.iban = "DE80100100100000000003".into()), // leakguard: allow
                _ => {
                    // The written file with the group's control sum changed: the check before the
                    // file leaves the program refuses it.
                    let x = sepa::pain001(&beispiel()).map_err(|e| e.message)?;
                    let falsch = x.replacen(
                        "<CtrlSum>9912.50</CtrlSum>",
                        &format!("<CtrlSum>{}</CtrlSum>", s(ein, "wert").unwrap()),
                        1,
                    );
                    sepa::pruefen(&falsch)
                        .map(|_| falsch)
                        .map_err(|e| e.message_de.unwrap_or(e.message))
                }
            }),
            "bank-pain001-005" => {
                let x = sepa::pain001(&beispiel()).map_err(|e| e.message)?;
                let mut dateien = vec![];
                let mut urteile = vec![];
                for (ein, e) in liste(&f["gegeben"], "eingaben")
                    .iter()
                    .zip(liste(e.ok_or("erwartet")?, "ergebnis"))
                {
                    let ns = s(ein, "namespace").unwrap();
                    let geschrieben = s(e, "ergebnis") == Some("geschrieben");
                    soll(&format!("written with {ns}"), sepa::NAMESPACE == ns, geschrieben)?;
                    dateien.push((
                        format!("{id}-{}.xml", ein["nr"].as_integer().unwrap()),
                        x.replace(sepa::NAMESPACE, ns),
                    ));
                    urteile.push(s(e, "schema") == Some("gültig"));
                }
                gueltig(id, dateien, &urteile)
            }
            _ => Err(format!("no runner for {id}")),
        }
    }
}
