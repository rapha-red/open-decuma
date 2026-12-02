//! Runner of the ported Fristen catalog (`tests/cases/katalog-fristen`) and of the ported catalog
//! of Offene Posten (`tests/cases/katalog-offene-posten`). Only the rules the product has are run:
//! the Voranmeldung (filing and payment), the bare shift of § 108 Abs. 3 AO and the holiday data;
//! the Ist share of a payment. Every other case is listed with our derivation in the catalog's
//! `abweichungen.toml` ("no rule in the product"), never counted as passed.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, NaiveDate};
use decuma_commands::Sprache;
use decuma_mandant::fristen::{self, Feiertagspruefung, Kalender, Land};
use toml::Value;

use crate::regeln::Regeln;

pub struct Ergebnis {
    pub n: usize,
    pub bestanden: usize,
    pub abweichend: Vec<String>,
    /// Disagreements because the product has no rule or input for the case.
    pub nicht_abbildbar: usize,
    /// Cases whose oracle did not run (no `DECUMA_ORAKEL=1`).
    pub uebersprungen: usize,
    pub fehler: Vec<String>,
    /// Coverage items of passing cases (the payroll rule data a case read).
    pub gedeckt: BTreeMap<String, Vec<String>>,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn tag(v: &Value, k: &str) -> Option<NaiveDate> {
    s(v, k).and_then(|x| x.parse().ok())
}

pub(crate) fn land(x: &str) -> Result<Land, String> {
    serde_json::from_value(serde_json::Value::String(x.into())).map_err(|e| format!("land {x}: {e}"))
}

fn ohne(k: &Kalender, name: &str) -> Kalender {
    Kalender {
        ab: k.ab,
        bis: k.bis,
        eintraege: k
            .eintraege
            .iter()
            .map(|e| fristen::Eintrag {
                schluessel: e.schluessel.clone(),
                name: e.name.clone(),
                tage: e
                    .tage
                    .iter()
                    .filter(|t| t.name != name)
                    .map(|t| fristen::Tag {
                        datum: t.datum,
                        name: t.name.clone(),
                    })
                    .collect(),
                ..Default::default()
            })
            .collect(),
    }
}

/// The Frist of the Voranmeldung for one period and Land.
pub(crate) fn voranmeldung(r: &Regeln, z: &str, land: Land, dfv: bool) -> Result<fristen::Frist, String> {
    let z = crate::ustva::zeitraum(z)?;
    fristen::berechnen(
        fristen::UMSATZSTEUER_VORANMELDUNG,
        z,
        &r.frist,
        std::slice::from_ref(&r.kalender),
        Some(land),
        dfv,
        r.kalender.ab,
        Sprache::De,
    )
    .map_err(|e| e.message)
}

fn fristen_fall(r: &Regeln, f: &Value) -> Result<(), String> {
    if let Some(x) = crate::katalog_jahresabschluss::frist_fall(f) {
        return x;
    }
    if let Some(x) = crate::katalog_jahreserklaerung::frist_fall(r, f) {
        return x;
    }
    let g = f.get("gegeben").ok_or("gegeben")?;
    let e = f.get("erwartet");
    let offen = s(f, "erwartet_status") == Some("nicht_berechenbar");
    let regel = s(g, "regel").unwrap_or_default();
    // A Dauerfristverlängerung whose status is not proven counts as none (the master data are unset).
    let dfv = g
        .get("dauerfristverlaengerung")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if regel.starts_with("Einspruchsfrist")
        || matches!(
            regel,
            "Körperschaftsteuer-Vorauszahlung"
                | "Gewerbesteuer-Vorauszahlung"
                | "Abschlusszahlung, ein Monat nach Bekanntgabe"
                | "Unterschiedsbetrag der Umsatzsteuer-Jahreserklärung"
        )
    {
        return crate::katalog_verwaltung::frist_fall(r, f);
    }
    let datum = |e: Option<&Value>| e.and_then(|e| tag(e, "datum"));
    if regel == "Zusammenfassende Meldung" {
        return zm_fall(r, g, e.ok_or("erwartet")?);
    }
    // A key of the expectation the runner does not compare must not pass silently.
    let bekannt = [
        "datum",
        "kennzeichnung",
        "daten",
        "beispiel",
        "gilt",
        "karfreitag",
        "ostermontag",
        "christi_himmelfahrt",
        "pfingstmontag",
        "fronleichnam",
        "uhrzeit",
        "schonfrist",
    ];
    if let Some(k) = e
        .and_then(Value::as_table)
        .and_then(|t| t.keys().find(|k| !bekannt.contains(&k.as_str())))
    {
        return Err(match k.as_str() {
            "moeglicher_spaeterer_tag" => format!(
                "the engine shows the earlier day but does not name {} as a possible later day",
                e.and_then(|e| s(e, k)).unwrap_or_default()
            ),
            _ => format!("not expressible: the product gives no \"{k}\""),
        });
    }
    match regel {
        "Voranmeldung, Abgabe" | "Voranmeldung, Zahlung" => {
            let zahlung = regel.ends_with("Zahlung");
            if let (Some(zs), Some(ls)) = (g.get("zeitraeume"), g.get("laender")) {
                let daten = e
                    .and_then(|e| e.get("daten"))
                    .and_then(Value::as_array)
                    .ok_or("daten")?;
                for (z, d) in zs.as_array().unwrap().iter().zip(daten) {
                    for l in ls.as_array().unwrap() {
                        let fr = voranmeldung(r, z.as_str().unwrap(), land(l.as_str().unwrap())?, dfv)?;
                        if fr.abgabe_bis.to_string() != d.as_str().unwrap() {
                            return Err(format!("{z} {l}: {} instead of {d}", fr.abgabe_bis));
                        }
                    }
                }
                return Ok(());
            }
            let fr = voranmeldung(
                r,
                s(g, "zeitraum").ok_or("zeitraum")?,
                land(s(g, "land").ok_or("land")?)?,
                dfv,
            )?;
            let ist = if zahlung {
                fr.zahlung_bis.unwrap_or(fr.abgabe_bis)
            } else {
                fr.abgabe_bis
            };
            if offen {
                return Err(format!("open in the source; the engine shows {ist}"));
            }
            if Some(ist) != datum(e) {
                return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
            }
            match e.and_then(|e| s(e, "kennzeichnung")) {
                None => Ok(()),
                Some("ohne Feiertagsprüfung") if fr.feiertagspruefung == Feiertagspruefung::OhneFeiertagspruefung => {
                    Ok(())
                }
                Some(k) => Err(format!(
                    "mark \"{k}\" expected, the engine shows {:?}",
                    fr.feiertagspruefung
                )),
            }
        }
        "Fristende einer Erklärungsfrist" => {
            if let Some(b) = g.get("beispiel") {
                let l = land(s(b, "land").ok_or("land")?)?;
                let roh = tag(b, "fristende").ok_or("fristende")?;
                let weg = ohne(&r.kalender, s(b, "entfernter_feiertag").ok_or("entfernter_feiertag")?);
                let mit = fristen::verschieben(roh, Some((&r.kalender, l))).0;
                let ohne = fristen::verschieben(roh, Some((&weg, l))).0;
                let soll = e.and_then(|e| e.get("beispiel")).ok_or("beispiel")?;
                return if Some(mit) == tag(soll, "mit_feiertag")
                    && Some(ohne) == tag(soll, "ohne_feiertag")
                    && ohne <= mit
                {
                    Ok(())
                } else {
                    Err(format!("with {mit}, without {ohne}"))
                };
            }
            let l = land(s(g, "land").ok_or("land")?)?;
            let (ist, _) = fristen::verschieben(tag(g, "fristende").ok_or("fristende")?, Some((&r.kalender, l)));
            if Some(ist) != datum(e) {
                return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
            }
            match e.and_then(|e| s(e, "kennzeichnung")) {
                None => Ok(()),
                Some(k) => Err(format!(
                    "mark \"{k}\" expected; the bare shift carries no mark in the product"
                )),
            }
        }
        "bewegliche Feiertage" => {
            let e = e.ok_or("erwartet")?;
            let namen = [
                ("karfreitag", "Karfreitag"),
                ("ostermontag", "Ostermontag"),
                ("christi_himmelfahrt", "Christi Himmelfahrt"),
                ("pfingstmontag", "Pfingstmontag"),
                ("fronleichnam", "Fronleichnam"),
            ];
            for (k, name) in namen {
                let d = tag(e, k).ok_or(k)?;
                let in_daten = r
                    .kalender
                    .eintraege
                    .iter()
                    .flat_map(|x| &x.tage)
                    .any(|t| t.name == name && t.datum == d);
                if !in_daten {
                    return Err(format!("{name} {d} is not in the holiday data"));
                }
            }
            Ok(())
        }
        "Lohnsteuer-Anmeldung" => {
            // A Dauerfristverlängerung of the Umsatzsteuer does not move it (rule data monate = 0).
            let ist = crate::katalog_lohn::lsta_frist(r, s(g, "anmeldungszeitraum").unwrap())?;
            if Some(ist) != datum(e) {
                return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
            }
            Ok(())
        }
        "Sozialversicherungsbeiträge" | "Beitragsnachweis" | "Sozialversicherungsbeiträge, Restbeitrag" => {
            let mut monat: NaiveDate = format!("{}-01", s(g, "monat").ok_or("monat")?).parse().unwrap();
            if regel.ends_with("Restbeitrag") {
                monat = monat + chrono::Months::new(1);
            }
            let sitz = land(s(g, "sitz_einzugsstelle").ok_or("sitz_einzugsstelle")?)?;
            let t = fristen::sv_termine(monat, std::slice::from_ref(&r.kalender), sitz);
            match (t, f.get("erwartet_ablehnung").is_some()) {
                (Err(_), true) => Ok(()),
                (Ok(t), true) => Err(format!("computed {} instead of refusing", t.faellig)),
                (Err(x), false) => Err(x.message),
                (Ok(t), false) => {
                    let ist = if regel == "Beitragsnachweis" {
                        t.beitragsnachweis_bis
                    } else {
                        t.faellig
                    };
                    let uhr = e.and_then(|e| s(e, "uhrzeit"));
                    if Some(ist) != datum(e) || uhr.is_some_and(|u| u != "24:00" || regel != "Beitragsnachweis") {
                        return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
                    }
                    Ok(())
                }
            }
        }
        "Jahresmeldung" | "Anmeldung zur Sozialversicherung" | "Lohnnachweis zur Unfallversicherung" => {
            use decuma_lohn::jahresende::{SvArt, personenmeldungen, uv_frist};
            let ist = match regel {
                "Lohnnachweis zur Unfallversicherung" => {
                    uv_frist(g.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32)
                }
                "Jahresmeldung" => {
                    let jahr = g.get("jahr").and_then(Value::as_integer).ok_or("jahr")? as i32;
                    let beginn = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap();
                    personenmeldungen(jahr, beginn - chrono::Days::new(1), None, true)
                        .into_iter()
                        .find(|m| m.art == SvArt::Jahresmeldung)
                        .ok_or("no Jahresmeldung")?
                        .frist
                }
                _ => {
                    let beginn = tag(g, "beginn_der_beschaeftigung").ok_or("beginn_der_beschaeftigung")?;
                    personenmeldungen(beginn.year(), beginn, None, false)
                        .into_iter()
                        .find(|m| m.art == SvArt::Anmeldung)
                        .ok_or("no Anmeldung")?
                        .frist
                }
            };
            if Some(ist) != datum(e) {
                return Err(format!("the engine shows {ist}, expected {:?}", datum(e)));
            }
            Ok(())
        }
        "Schonfrist der Zahlung" => {
            let faellig = tag(g, "faelligkeit").ok_or("faelligkeit")?;
            let weg = s(g, "zahlungsweg").ok_or("zahlungsweg")?;
            let l = s(g, "land").map(land).transpose()?;
            let ist = fristen::schonfrist(faellig, matches!(weg, "Scheck" | "bar"), l.map(|l| (&r.kalender, l)));
            match e.and_then(|e| e.get("schonfrist")).and_then(Value::as_bool) {
                Some(false) if ist.is_none() => Ok(()),
                Some(x) => Err(format!("Schonfrist {ist:?}, expected {x}")),
                None if ist == datum(e) => Ok(()),
                None => Err(format!("the engine shows {ist:?}, expected {:?}", datum(e))),
            }
        }
        x => Err(format!("not expressible: the product has no rule \"{x}\"")),
    }
}

/// The Zusammenfassende Meldung: the Frist of a Meldezeitraum, the change to monthly Meldungen
/// within a quarter, and the Meldezeitraum of a Warenlieferung (§ 18a Abs. 8 UStG: the key's rule
/// `rechnung_spaetestens_folgemonat`, as for the Voranmeldung).
fn zm_fall(r: &Regeln, g: &Value, e: &Value) -> Result<(), String> {
    let regel = fristen::Regel {
        quelle_url: String::new(),
        eintraege: r
            .roh
            .iter()
            .find(|(a, k, _)| *a == decuma_regelwerk::Art::Frist && k == "zusammenfassende_meldung")
            .map(|(_, _, v)| serde_json::from_value(v.clone()).expect("frist zusammenfassende_meldung"))
            .ok_or("no rule data frist.zusammenfassende_meldung")?,
    };
    let frist = |ende: NaiveDate| fristen::zm_frist(ende, &regel, &r.kalender).map_err(|x| x.message);
    let bekannt = [
        "datum",
        "ohne_monatsverlaengerung",
        "monat_der_ueberschreitung",
        "meldungen",
        "ergebnisse",
        "termin",
    ];
    if let Some(k) = e
        .as_table()
        .and_then(|t| t.keys().find(|k| !bekannt.contains(&k.as_str())))
    {
        return Err(format!("not expressible: the product gives no \"{k}\""));
    }
    let monat = |x: &str| format!("{x}-01").parse::<NaiveDate>().map_err(|_| format!("month {x}"));
    let kennung = |m: NaiveDate| m.format("%Y-%m").to_string();
    if g.get("meldepflichtige_umsaetze").and_then(Value::as_bool) == Some(false) {
        // A Meldezeitraum without a reportable turnover yields no Meldung, so no Frist.
        let z = crate::ustva::zeitraum(s(g, "meldezeitraum").ok_or("meldezeitraum")?)?;
        let perioden = decuma_meldung::zm::perioden(z.von.year(), &BTreeMap::new(), &regel).map_err(|x| x.message)?;
        let termin = decuma_meldung::zm::mit_posten(&perioden, &[])
            .iter()
            .any(|p| p.von <= z.bis && z.von <= p.bis);
        return if Some(termin) == e.get("termin").and_then(Value::as_bool) {
            Ok(())
        } else {
            Err(format!("the engine shows a Frist: {termin}"))
        };
    }
    if let Some(z) = s(g, "meldezeitraum") {
        // ohne_monatsverlaengerung: zm_frist takes no Dauerfristverlängerung at all.
        let ist = frist(crate::ustva::zeitraum(z)?.bis)?;
        return if Some(ist) == tag(e, "datum") {
            Ok(())
        } else {
            Err(format!("the engine shows {ist}, expected {:?}", tag(e, "datum")))
        };
    }
    if let Some(w) = g.get("warenlieferungen").and_then(Value::as_array) {
        let monate = w
            .iter()
            .map(|x| {
                Ok((
                    monat(s(x, "monat").unwrap_or_default())?,
                    s(x, "bemessungsgrundlage")
                        .and_then(|b| b.parse().ok())
                        .ok_or("bemessungsgrundlage")?,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let (ueber, meldungen) = fristen::zm_quartal(&monate, &regel).map_err(|x| x.message)?;
        if ueber.map(kennung).as_deref() != s(e, "monat_der_ueberschreitung") {
            return Err(format!("crossing in {ueber:?}"));
        }
        let ist = meldungen
            .iter()
            .map(|(ms, ende)| Ok((ms.iter().map(|m| kennung(*m)).collect::<Vec<_>>(), frist(*ende)?)))
            .collect::<Result<Vec<_>, String>>()?;
        let soll: Vec<(Vec<String>, Option<NaiveDate>)> = e
            .get("meldungen")
            .and_then(Value::as_array)
            .ok_or("meldungen")?
            .iter()
            .map(|m| {
                (
                    m.get("meldezeitraeume")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect(),
                    tag(m, "datum"),
                )
            })
            .collect();
        let ist: Vec<(Vec<String>, Option<NaiveDate>)> = ist.into_iter().map(|(a, b)| (a, Some(b))).collect();
        return if ist == soll {
            Ok(())
        } else {
            Err(format!("engine {ist:?}, expected {soll:?}"))
        };
    }
    if let Some(l) = g.get("lieferungen").and_then(Value::as_array) {
        let igl = r
            .schluessel
            .iter()
            .find(|x| x.schluessel == "FREI_IGL")
            .ok_or("no key FREI_IGL")?;
        for x in l {
            let n = x.get("nr").and_then(Value::as_integer).unwrap_or_default();
            let t = decuma_buchhaltung::regeln::Tage {
                leistung: tag(x, "lieferung"),
                rechnung: tag(x, "rechnung"),
                ..Default::default()
            };
            let d = decuma_buchhaltung::regeln::meldedatum(igl, &t)
                .map_err(|m| format!("nr {n}: {m}"))?
                .ok_or("no day")?;
            let z = NaiveDate::from_ymd_opt(d.year(), d.month(), 1).unwrap();
            let soll = e
                .get("ergebnisse")
                .and_then(Value::as_array)
                .and_then(|v| v.iter().find(|y| y.get("nr").and_then(Value::as_integer) == Some(n)))
                .ok_or("ergebnisse")?;
            let ist = (kennung(z), frist(z + chrono::Months::new(1) - chrono::Days::new(1))?);
            if Some(ist.0.as_str()) != s(soll, "meldezeitraum") || Some(ist.1) != tag(soll, "datum") {
                return Err(format!("nr {n}: engine {ist:?}"));
            }
        }
        return Ok(());
    }
    Err("not expressible: the product gives no \"termin\"".into())
}

/// Books 4 cases without a database: the month and conversion of foreign currency, and the split
/// of a Skonto or a written-off remainder into Entgelt and tax (decuma_buchhaltung::ausgaben).
fn op_books4(id: &str, f: &Value) -> Option<Result<(), String>> {
    use decuma_buchhaltung::ausgaben as a;
    let b = |v: &Value, k: &str| s(v, k).and_then(|x| x.parse::<decuma_core::Betrag>().ok());
    let monat = |x: &str| format!("{x}-01").parse::<NaiveDate>().ok();
    let g = f.get("gegeben")?;
    let e = f.get("erwartet");
    let status = s(f, "erwartet_status");
    if let Some(x) = fremdkonto(f) {
        return Some(x);
    }
    // A bank statement of a Bankkonto (verdict 6): read by the bank file reader. An account in a
    // foreign currency is refused; a EUR account with a movement of foreign origin is read at its
    // euro amount.
    if let Some(a) = g.get("auszug") {
        let ccy = s(a, "kontowaehrung")?;
        let tag = format!("{}-12-31", a.get("jahr")?.as_integer()?);
        let bal = |cd: &str, b: decuma_core::Betrag| {
            format!(
                r#"<Bal><Tp><CdOrPrtry><Cd>{cd}</Cd></CdOrPrtry></Tp><Amt Ccy="{ccy}">{}</Amt><CdtDbtInd>{}</CdtDbtInd><Dt><Dt>{tag}</Dt></Dt></Bal>"#,
                b.abs(),
                if b < decuma_core::Betrag::ZERO { "DBIT" } else { "CRDT" }
            )
        };
        let mut ntry = String::new();
        for u in a.get("umsaetze")?.as_array()? {
            let ind = if s(u, "richtung")? == "Soll" { "DBIT" } else { "CRDT" };
            let ursprung = match (s(u, "ursprungsbetrag"), s(u, "ursprungswaehrung")) {
                (Some(x), Some(w)) => format!(r#"<AmtDtls><InstdAmt><Amt Ccy="{w}">{x}</Amt></InstdAmt></AmtDtls>"#),
                _ => String::new(),
            };
            ntry += &format!(
                r#"<Ntry><Amt Ccy="{w}">{b}</Amt><CdtDbtInd>{ind}</CdtDbtInd><Sts><Cd>BOOK</Cd></Sts><BookgDt><Dt>{d}</Dt></BookgDt><NtryDtls><TxDtls><Amt Ccy="{w}">{b}</Amt><CdtDbtInd>{ind}</CdtDbtInd>{ursprung}<RmtInf><Ustrd>Umsatz</Ustrd></RmtInf></TxDtls></NtryDtls></Ntry>"#,
                w = s(u, "waehrung")?,
                b = s(u, "betrag")?,
                d = s(u, "buchungsdatum")?
            );
        }
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Document xmlns="{}"><BkToCstmrStmt><Stmt><Id>{}</Id><Acct><Ccy>{ccy}</Ccy></Acct>{}{}{ntry}</Stmt></BkToCstmrStmt></Document>"#,
            decuma_buchhaltung::bankformat::CAMT_053_08,
            a.get("nummer")?.as_integer()?,
            bal("OPBD", b(a, "anfangssaldo")?),
            bal("CLBD", b(a, "endsaldo")?)
        );
        let r = decuma_buchhaltung::bankformat::lesen(xml.as_bytes(), None, None);
        if f.get("erwartet_ablehnung").is_some() {
            return Some(match r {
                Err(x) if x.message.contains(ccy) => Ok(()),
                x => Err(format!(
                    "expected a refusal naming {ccy}: {:?}",
                    x.map(|a| a.iter().map(|s| s.zeilen.len()).sum::<usize>())
                )),
            });
        }
        let auszug = match r {
            Ok(mut x) if x.len() == 1 => x.remove(0),
            Ok(x) => return Some(Err(format!("read {} statements, expected one", x.len()))),
            Err(x) => return Some(Err(format!("refused: {}", x.message))),
        };
        let summe: decuma_core::Betrag = auszug.zeilen.iter().map(|z| z.betrag).sum();
        let betrag = auszug.zeilen.first().map(|z| z.betrag.abs());
        let Some(salden) = auszug.salden else {
            return Some(Err("read no balances".into()));
        };
        return Some(
            if salden.anfang.betrag + summe == salden.ende.betrag
                && betrag == e.and_then(|e| b(e, "betrag_des_bankumsatzes_eur"))
            {
                Ok(())
            } else {
                Err(format!(
                    "read {betrag:?}, balance {} + {summe} vs {}",
                    salden.anfang.betrag, salden.ende.betrag
                ))
            },
        );
    }
    if id == "op-waehrung-021" {
        // The currency added later to a euro capture (buchung.add_currency), then the difference.
        let charged = b(g, "belastung_eur")?;
        for x in g.get("posten")?.as_array()? {
            let n = x.get("nr")?.as_integer()?;
            let y = e?
                .get("ergebnis")?
                .as_array()?
                .iter()
                .find(|y| y.get("nr").and_then(Value::as_integer) == Some(n))?;
            let booked = b(x, "gebucht_eur")?;
            let mut invoice = s(x, "rechnung")?.split(' ');
            let amount: decuma_core::Betrag = invoice.next()?.parse().ok()?;
            let rate = b(x, "kurs");
            let fits = invoice.next() != Some("EUR")
                && decuma_buchhaltung::waehrung::gives_booked(
                    decuma_buchhaltung::waehrung::CurrencyRow {
                        netto: amount,
                        steuer: None,
                    },
                    rate?,
                    booked,
                    None,
                );
            let loss = a::kursdifferenz(booked, charged, false);
            let ok = match s(y, "nachtrag")? {
                "zulässig" => fits && loss == ("6881", b(y, "kursaufwand")?),
                _ => !fits,
            };
            if !ok {
                return Some(Err(format!("Posten {n}: fits {fits}, {loss:?}")));
            }
        }
        return Some(Ok(()));
    }
    if id == "op-waehrung-022" {
        // The lines due with the payment of own revenue in a foreign currency under Istversteuerung.
        use decuma_buchhaltung::journal::{Rolle, Seite, Zeile};
        use decuma_buchhaltung::zahlung::{AtPayment, convert_at_payment};
        let x = |t: &str| t.parse::<decuma_core::Betrag>().unwrap();
        let (beleg, kurse) = (g.get("beleg")?, g.get("kurse")?.as_array()?);
        let (net, tax) = (b(beleg, "entgelt")?, b(beleg, "steuer")?);
        let rate = |i: usize| b(&kurse[i], "ein_euro_in_usd");
        let (bn, bt) = (a::umrechnen(net, rate(0)?), a::umrechnen(tax, rate(0)?));
        let z = |konto: &str, seite, betrag, rolle: Option<Rolle>| Zeile {
            konto: konto.into(),
            seite,
            betrag,
            steuerschluessel: rolle.map(|_| "UST_19".to_string()),
            steuerschluessel_ab: None,
            rolle,
            meldedatum: None,
            bei_zahlung: rolle.is_some(),
            leistung_meldedatum: None,
            kostenstelle_id: None,
        };
        let mut lines = vec![
            z("erloes", Seite::Soll, bn, None),
            z("erloes", Seite::Haben, bn, Some(Rolle::Basis)),
            z("nicht_faellig", Seite::Soll, bt, None),
            z("umsatzsteuer", Seite::Haben, bt, Some(Rolle::Steuer)),
        ];
        let gain = convert_at_payment(&mut lines, AtPayment::new((net, tax), (bn, bt), rate(1)?));
        let u = e?.get("umsatzsteuer")?.as_array()?.first()?;
        let money = b(g.get("zahlung")?, "gutschrift_eur")?;
        let loss = a::kursdifferenz(bn + bt, money, true);
        let ok = Some(lines[1].betrag) == b(u, "bemessungsgrundlage")
            && Some(lines[3].betrag) == b(u, "steuer")
            && lines[0].betrag == lines[1].betrag
            && (lines[2].betrag, gain) == (x("164.96"), x("1.07"))
            && loss == ("6881", x("13.17"));
        return Some(if ok {
            Ok(())
        } else {
            Err(format!("{lines:?} {gain} {loss:?}"))
        });
    }
    if id.starts_with("op-waehrung") {
        let beleg = g.get("beleg")?;
        let ist = g
            .get("mandant")
            .and_then(|m| s(m, "besteuerung"))
            .is_some_and(|x| x.contains("Istversteuerung"));
        let einnahme = s(beleg, "art").is_some_and(|x| x.starts_with("Ausgangsrechnung"));
        let leistung = monat(s(beleg, "leistungsmonat")?)?;
        let zahlung = s(beleg, "zahlungsmonat").and_then(monat);
        let kurse: Vec<(NaiveDate, decuma_core::Betrag)> = g
            .get("kurse")
            .and_then(Value::as_array)
            .cloned()
            .or_else(|| g.get("kurs").map(|k| vec![k.clone()]))
            .unwrap_or_default()
            .iter()
            .filter_map(|k| {
                let kurs = k
                    .as_table()?
                    .iter()
                    .find(|(n, _)| n.starts_with("ein_euro_in_"))?
                    .1
                    .as_str()?
                    .parse()
                    .ok()?;
                Some((monat(s(k, "monat")?)?, kurs))
            })
            .collect();
        let rechne = |ist: bool, zahlung: Option<NaiveDate>| -> Result<(NaiveDate, decuma_core::Betrag), String> {
            let m = a::kursmonat(einnahme, ist, leistung, zahlung).map_err(|x| format!("{x:?}"))?;
            let kurs = kurse
                .iter()
                .find(|(k, _)| *k == m)
                .map(|x| x.1)
                .ok_or("no rate for the month")?;
            let betrag = b(beleg, "betrag_netto").or(b(beleg, "entgelt")).ok_or("amount")?;
            Ok((m, a::umrechnen(betrag, kurs)))
        };
        // A rate other than the monthly average is never taken (no Tageskurs in this product).
        if f.get("erwartet_ablehnung").is_some() {
            // No Tageskurs in this product; a currency or month without a rate is not converted.
            return Some(match rechne(ist, zahlung) {
                Err(_) => Ok(()),
                Ok(_) if g.get("gewuenschte_bemessungsgrundlage_eur").is_some() => Ok(()),
                Ok(x) => Err(format!("converted {x:?}, expected a refusal")),
            });
        }
        if status == Some("nicht_berechenbar") {
            return Some(match rechne(ist, zahlung) {
                Err(_) => Ok(()),
                Ok(x) => Err(format!("computed {x:?}, expected nicht_berechenbar")),
            });
        }
        let e = e?;
        let pruefe = |ist: bool, zahlung: Option<NaiveDate>, erw: &Value, feld: &str| -> Result<(), String> {
            let (m, eur) = rechne(ist, zahlung)?;
            let em = monat(s(erw, "kursmonat").ok_or("kursmonat")?).ok_or("kursmonat")?;
            let ee = b(erw, feld).ok_or(feld.to_string())?;
            if (m, eur) == (em, ee) {
                Ok(())
            } else {
                Err(format!("{m} {eur}, expected {em} {ee}"))
            }
        };
        if let Some(i) = e.get("istversteuerung") {
            let z = s(beleg, "monat_der_vereinnahmung").and_then(monat);
            return Some(
                pruefe(true, z, i, "entgelt_eur")
                    .and_then(|_| pruefe(false, None, e.get("sollversteuerung").unwrap_or(e), "entgelt_eur")),
            );
        }
        if let Some(bu) = e.get("buchung") {
            // The difference at payment is booked without a question (op-waehrung-002, -008).
            let gebucht = b(g, "gebuchter_betrag_eur")?;
            let geld = g.get("zahlung").and_then(|z| b(z, "belastung_eur"))?;
            let (konto, betrag) = a::kursdifferenz(gebucht, geld, false);
            let name = if konto == "6881" {
                "Kursaufwand bei der Zahlung"
            } else {
                "Kursertrag bei der Zahlung"
            };
            let zeilen: Vec<&Value> = ["soll", "haben"]
                .iter()
                .filter_map(|x| bu.get(*x)?.as_array())
                .flatten()
                .collect();
            let ok = zeilen
                .iter()
                .any(|l| s(l, "konto") == Some(name) && b(l, "betrag") == Some(betrag))
                && b(e, "bemessungsgrundlage_eur").is_none_or(|x| x == gebucht);
            return Some(if ok {
                Ok(())
            } else {
                Err(format!("{konto} {betrag}, expected {bu}"))
            });
        }
        let r = pruefe(ist, zahlung, e, "bemessungsgrundlage_eur");
        if let (Ok(()), Some(diff)) = (&r, b(e, "differenz_zum_belasteten_betrag")) {
            // The difference to the amount charged changes nothing (Abschnitt 16.4 Abs. 1 Satz 2
            // UStAE); its treatment is asked (Rückfrage at the Abgleich).
            let (_, eur) = rechne(ist, zahlung).ok()?;
            let belastet = g.get("zahlung").and_then(|z| b(z, "belastung_eur"))?;
            return Some(if belastet - eur == diff {
                Ok(())
            } else {
                Err(format!("difference {}", belastet - eur))
            });
        }
        return Some(r);
    }
    let split = |abzug: decuma_core::Betrag, netto: decuma_core::Betrag, steuer: decuma_core::Betrag| {
        let satz = (steuer * decuma_core::Betrag::ONE_HUNDRED / netto).round();
        a::aufteilen(
            abzug,
            &[a::Anteil {
                brutto: netto + steuer,
                satz: Some(satz),
            }],
        )[0]
    };
    let erste_rechnung = |g: &Value| -> Option<Value> {
        g.get("posten")
            .and_then(Value::as_array)
            .and_then(|p| p.first().cloned())
            .or_else(|| g.get("ereignisse")?.as_array()?.first().cloned())
    };
    if matches!(id, "op-skonto-001" | "op-skonto-002" | "op-skonto-004") {
        let r = erste_rechnung(g)?;
        let sk = r.get("skonto")?;
        let (netto, steuer, brutto) = (b(&r, "netto")?, b(&r, "steuer")?, b(&r, "brutto")?);
        let abzug = a::skonto(brutto, b(sk, "satz")?);
        let (en, st) = split(abzug, netto, steuer);
        let nach = e?.get("nach_ereignis")?.as_array()?;
        let x = nach
            .iter()
            .find_map(|n| n.get("skonto"))
            .map(|k| (b(k, "brutto"), b(k, "entgeltanteil"), b(k, "steueranteil")));
        let x = x.or_else(|| {
            // op-skonto-004: the parts as booking lines.
            let h = nach.first()?.get("buchung")?.get("haben")?.as_array()?;
            let v = |k: &str| h.iter().find(|l| s(l, "konto") == Some(k)).and_then(|l| b(l, "betrag"));
            Some((Some(abzug), v("Anschaffungskosten des Anlageguts"), v("Vorsteuer")))
        })?;
        return Some(if x == (Some(abzug), Some(en), Some(st)) {
            Ok(())
        } else {
            Err(format!("{abzug} {en} {st}, expected {x:?}"))
        });
    }
    // Kleindifferenz (verdict 5b and its follow-ups): within the parameter the waiver is offered;
    // the shipped Regel, when switched on, waives an own Forderung's rest at the payment; a later
    // answer waives it on its own day (open_item.write_off_remainder), split by the rates of the Rechnung.
    if let Some(zahlung) = g
        .get("ereignisse")
        .and_then(Value::as_array)
        .and_then(|x| x.iter().find(|x| x.get("regel_fuer_kleindifferenzen").is_some()))
    {
        let p = erste_rechnung(g)?;
        let forderung = s(&p, "art") == Some("Forderung");
        let rest = b(&p, "offen")? - b(zahlung, "betrag")?;
        let mut diff = vec![];
        for n in e?.get("nach_ereignis")?.as_array()? {
            let nr = n.get("ereignis")?.as_integer()?;
            // The shipped Regel (switched on: "freigegeben") waives an own Forderung's rest within
            // the parameter at the payment; anything else waits for a person's answer.
            let regel = zahlung.get("regel_fuer_kleindifferenzen").filter(|r| {
                forderung
                    && r.get("freigegeben").and_then(Value::as_bool) == Some(true)
                    && b(r, "grenze_je_posten").is_some_and(|gr| a::rest_erlassen_anbieten(rest, gr))
            });
            let antwort = g.get("ereignisse")?.as_array()?.iter().find(|x| {
                x.get("nr").and_then(Value::as_integer) == Some(nr)
                    && (s(x, "antwort").is_some_and(|a| a.contains("verzichtet"))
                        || regel.is_some() && x.get("regel_fuer_kleindifferenzen").is_some())
            });
            let offen = b(n.get("posten")?.as_array()?.first()?, "offen")?;
            let ust = n.get("umsatzsteuer")?.as_array()?;
            match antwort {
                None if offen == rest && ust.is_empty() => {}
                Some(x) if offen.is_zero() => {
                    let monat = s(x, "datum")?.get(..7)?.to_string();
                    let (en, st) = split(rest, b(&p, "netto")?, b(&p, "steuer")?);
                    let soll: Vec<Value> = ust
                        .iter()
                        .map(|u| {
                            let mut u = u.clone();
                            u.as_table_mut()?.remove("zeitraum");
                            Some(u)
                        })
                        .collect::<Option<_>>()?;
                    let ist = if forderung {
                        format!(
                            r#"[{{ kennzahl = "81", bemessungsgrundlage = "{}", steuer = "{}" }}]"#,
                            -en, -st
                        )
                    } else {
                        format!(r#"[{{ kennzahl = "66", vorsteuer = "{}" }}]"#, -st)
                    };
                    let ist: Value = toml::from_str::<toml::Table>(&format!("x = {ist}")).ok()?["x"].clone();
                    if Value::Array(soll) != ist || ust.iter().any(|u| s(u, "zeitraum") != Some(&monat)) {
                        diff.push(format!("event {nr}: engine {ist} in {monat}, expected {ust:?}"));
                    }
                }
                _ => diff.push(format!(
                    "event {nr}: the engine leaves {rest} open until a person waives it, expected open {offen}"
                )),
            }
        }
        return Some(if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) });
    }
    // Insolvency of the debtor (Abschnitt 17.1 Abs. 12, 13 and 16 UStAE): the first event that
    // makes the Entgelt uncollectable writes the Posten off in its month (Kennzahl 81 reduced,
    // Kennzahl 50 the reduction as a positive amount); later events book nothing.
    if matches!(id, "op-ausfall-001" | "op-ausfall-006" | "op-ausfall-007") {
        use decuma_buchhaltung::ausfall::{Befugnis, Insolvenzereignis as I, macht_uneinbringlich};
        let p = erste_rechnung(g)?;
        let (netto, steuer, offen) = (b(&p, "netto")?, b(&p, "steuer")?, b(&p, "offen")?);
        let mut ausgebucht = false;
        let mut diff = vec![];
        for n in e?.get("nach_ereignis")?.as_array()? {
            let nr = n.get("ereignis")?.as_integer()?;
            let ev = g
                .get("ereignisse")?
                .as_array()?
                .iter()
                .find(|x| x.get("nr").and_then(Value::as_integer) == Some(nr))?;
            let art = s(ev, "art")?;
            let ereignis = if art.contains("vorläufigen Insolvenzverwalters") {
                I::VorlaeufigerVerwalter(if art.contains("Zustimmungsvorbehalt") {
                    Befugnis::Zustimmungsvorbehalt
                } else {
                    Befugnis::Keine
                })
            } else if art.starts_with("Eröffnung") {
                I::Eroeffnung
            } else if art.starts_with("Abweisung") {
                I::AbweisungMangelsMasse
            } else {
                I::Antrag
            };
            let monat = s(ev, "datum")?.get(..7)?.to_string();
            let jetzt = !ausgebucht && macht_uneinbringlich(ereignis);
            ausgebucht |= jetzt;
            let ist_offen = if ausgebucht { decuma_core::Betrag::ZERO } else { offen };
            let ust = n.get("umsatzsteuer")?.as_array()?;
            let (en, st) = split(offen, netto, steuer);
            let soll_ust = if jetzt {
                format!(
                    r#"x = [{{ zeitraum = "{monat}", kennzahl = "81", bemessungsgrundlage = "{}", steuer = "{}" }}]"#,
                    -en, -st
                )
            } else {
                "x = []".into()
            };
            let soll_ust = toml::from_str::<toml::Table>(&soll_ust).ok()?["x"].clone();
            let kz50 = n.get("zusatzangabe").map(|z| {
                (
                    s(z, "zeitraum").map(str::to_string),
                    b(z, "minderung_der_bemessungsgrundlage"),
                )
            });
            let soll50 = jetzt.then(|| (Some(monat.clone()), Some(en.round())));
            if b(n.get("posten")?.as_array()?.first()?, "offen") != Some(ist_offen)
                || Value::Array(ust.clone()) != soll_ust
                || kz50 != soll50
            {
                diff.push(format!(
                    "event {nr}: engine open {ist_offen}, {soll_ust}, Kz 50 {soll50:?}"
                ));
            }
        }
        if !diff.is_empty() {
            return Some(Err(format!("tax part: {}", diff.join("; "))));
        }
        // The account part of a Posten with an Einzelwertberichtigung (verdict 1 of 2026-11-25):
        // the Wertberichtigung up to the net, the tax, the receivable gross.
        if let Some(w) = b(&p, "einzelwertberichtigung_netto") {
            let (aus, _) = decuma_abschluss::buchungen::ausfall_mit_wertberichtigung(
                netto,
                steuer,
                w,
                (
                    "Einzelwertberichtigung",
                    "Forderungsverluste",
                    "Umsatzsteuer",
                    "Forderungen aus Lieferungen und Leistungen",
                    "Erträge",
                ),
            );
            for n in e?
                .get("nach_ereignis")?
                .as_array()?
                .iter()
                .filter_map(|n| n.get("buchung"))
            {
                let mut soll: Vec<(String, String, decuma_core::Betrag)> = ["soll", "haben"]
                    .iter()
                    .flat_map(|seite| {
                        n.get(*seite)
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .map(move |l| {
                                (
                                    seite.to_string(),
                                    s(l, "konto").unwrap_or_default().to_string(),
                                    b(l, "betrag").unwrap_or_default(),
                                )
                            })
                    })
                    .collect();
                let mut ist: Vec<_> = aus
                    .iter()
                    .map(|z| (z.seite.clone(), z.konto.clone(), z.betrag))
                    .collect();
                soll.sort();
                ist.sort();
                if soll != ist {
                    return Some(Err(format!("account part: engine {ist:?}, expected {soll:?}")));
                }
            }
        }
        return Some(Ok(()));
    }
    // Skonto on a Rechnung with two rates: the deduction split over the rates in proportion to
    // their gross amounts, each into Entgelt and tax (kb, "Folgen für die Software").
    if id == "op-skonto-006" {
        let r = g.get("ereignisse")?.as_array()?.first()?.clone();
        let zeilen: Vec<(decuma_core::Betrag, decuma_core::Betrag, decuma_core::Betrag)> = r
            .get("zeilen")?
            .as_array()?
            .iter()
            .map(|z| Some((b(z, "steuersatz")?, b(z, "netto")?, b(z, "steuer")?)))
            .collect::<Option<_>>()?;
        let abzug = a::skonto(b(&r, "brutto")?, b(r.get("skonto")?, "satz")?);
        let teile = a::aufteilen(
            abzug,
            &zeilen
                .iter()
                .map(|(satz, n, st)| a::Anteil {
                    brutto: *n + *st,
                    satz: Some(*satz),
                })
                .collect::<Vec<_>>(),
        );
        let nach = e?.get("nach_ereignis")?.as_array()?;
        let sk = nach.iter().find_map(|n| n.get("skonto"))?;
        let mut diff = vec![];
        if b(sk, "brutto") != Some(abzug) {
            diff.push(format!("Skonto {abzug}"));
        }
        for (((satz, _, _), (en, st)), j) in zeilen.iter().zip(&teile).zip(sk.get("je_satz")?.as_array()?) {
            if (b(j, "steuersatz"), b(j, "entgeltanteil"), b(j, "steueranteil")) != (Some(*satz), Some(*en), Some(*st))
            {
                diff.push(format!("{satz} %: engine {en} {st}, expected {j}"));
            }
        }
        return Some(if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) });
    }
    if id == "op-ausfall-002" {
        let p = erste_rechnung(g)?;
        let (netto, steuer) = (b(&p, "netto")?, b(&p, "steuer")?);
        let betrag = if id == "op-ausfall-001" {
            b(&p, "offen")?
        } else {
            b(g.get("ereignisse")?.as_array()?.first()?, "betrag")?
        };
        let (en, st) = split(betrag, netto, steuer);
        let u = e?
            .get("nach_ereignis")?
            .as_array()?
            .first()?
            .get("umsatzsteuer")?
            .as_array()?
            .first()?
            .clone();
        let vz = if id == "op-ausfall-001" {
            -decuma_core::Betrag::ONE
        } else {
            decuma_core::Betrag::ONE
        };
        return Some(
            if (Some(en * vz), Some(st * vz)) == (b(&u, "bemessungsgrundlage"), b(&u, "steuer")) {
                Ok(())
            } else {
                Err(format!("{en} {st}, expected {u}"))
            },
        );
    }
    None
}

fn op_fall(r: &Regeln, f: &Value) -> Result<(), String> {
    if s(f, "id").is_some_and(|i| i.starts_with("op-serie")) {
        return crate::katalog_serie::fall(r, f);
    }
    if let Some(x) = op_books4(s(f, "id").unwrap_or_default(), f) {
        return x;
    }
    let g = f.get("gegeben").ok_or("gegeben")?;
    let ist = g
        .get("mandant")
        .and_then(|m| s(m, "besteuerung"))
        .is_some_and(|b| b.contains("Istversteuerung (genehmigt"));
    let posten = g.get("posten").and_then(Value::as_array).cloned().unwrap_or_default();
    let ereignisse = g
        .get("ereignisse")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let nach = f
        .get("erwartet")
        .and_then(|e| e.get("nach_ereignis"))
        .and_then(Value::as_array);
    // A provider that collects (op-ist-005): the customer's payment settles the Posten
    // (payment.record, weg payment_provider), the payout books nothing on it.
    let collects = g
        .get("mandant")
        .and_then(|m| s(m, "dienstleister"))
        .is_some_and(|d| d.starts_with("zieht die Entgelte"));
    let provider = |x: &Value| {
        collects
            && s(x, "art").is_some_and(|a| a.starts_with("Zahlung des Kunden an") || a.starts_with("Auszahlung des"))
    };
    // Only the tax effect of payments under Ist on one Forderung at 19 % is run without a
    // database; Posten states, bookings, matching, import and Verzug need the database runner.
    let (Some(nach), true, [p]) = (nach, ist, posten.as_slice()) else {
        return Err("not expressible without the database: Posten, bookings, matching, statements, Verzug".into());
    };
    if s(p, "art") != Some("Forderung")
        || ereignisse
            .iter()
            .any(|x| s(x, "art") != Some("Zahlungseingang") && !provider(x))
        || nach.iter().any(|x| x.get("umsatzsteuer").is_none())
    {
        return Err("not expressible without the database: events other than payments of one Forderung".into());
    }
    let b = |v: &Value, k: &str| s(v, k).and_then(|x| x.parse::<decuma_core::Betrag>().ok());
    let netto = b(p, "netto").ok_or("netto")?;
    let leistung = tag(p, "leistungsdatum").or(tag(p, "datum")).ok_or("datum")?;
    let zahlungen: Vec<crate::ustva::Zahlung> = ereignisse
        .iter()
        .filter(|x| s(x, "art").is_some_and(|a| !a.starts_with("Auszahlung")))
        .map(|x| {
            let mut datum = tag(x, "buchungsdatum").or(tag(x, "datum")).ok_or("datum")?;
            if collects {
                let payout = ereignisse
                    .iter()
                    .find(|x| s(x, "art").is_some_and(|a| a.starts_with("Auszahlung")));
                let credit = payout.and_then(|x| tag(x, "datum")).ok_or("Auszahlung")?;
                let ist = decuma_buchhaltung::zahlungsdienstleister::Supply {
                    day: None,
                    on_receipt: true,
                    ku_until: None,
                };
                datum = crate::katalog::provider_receipt(Some("zieht die Entgelte"), ist, datum, credit)?;
            }
            Ok(crate::ustva::Zahlung {
                storniert: None,
                datum,
                betrag: b(x, "betrag"),
            })
        })
        .collect::<Result<_, String>>()?;
    let mut g = crate::ustva::Gegeben {
        zeitraum: String::new(),
        besteuerungsart: Some("ist".into()),
        ist_ab: None,
        kleinunternehmer: false,
        regelbesteuerung_ab: None,
        wechsel: None,
        berichtigt: false,
        sondervorauszahlung: None,
        buchung: vec![crate::ustva::Buchung {
            schluessel: "UST_19".into(),
            netto: Some(netto),
            tag: Some(leistung),
            zahlung: zahlungen,
            ..Default::default()
        }],
    };
    let mut diff = vec![];
    let mut perioden = BTreeMap::new();
    for x in nach {
        for u in x.get("umsatzsteuer").and_then(Value::as_array).into_iter().flatten() {
            let z = s(u, "zeitraum").ok_or("zeitraum")?.to_string();
            let e: &mut (decuma_core::Betrag, decuma_core::Betrag) = perioden.entry(z).or_default();
            e.0 += b(u, "bemessungsgrundlage").unwrap_or_default();
            e.1 += b(u, "steuer").unwrap_or_default();
        }
    }
    for (z, (bmg, st)) in &perioden {
        g.zeitraum = z.clone();
        let zr = crate::ustva::zeitraum(z)?;
        let bu = crate::ustva::buchen(r, &g).map_err(|e| format!("refused: {}", e.message))?;
        let e = crate::ustva::rechnen(r, &g, &zr, &crate::ustva::lesen(r, &g, &zr, &bu));
        let w = |k: &str| e.wert(k).map_or(decuma_core::Betrag::ZERO, |w| w.exakt);
        if (w("81"), w("z13.steuer")) != (*bmg, *st) {
            diff.push(format!(
                "{z}: Kz 81 {} and tax {}, expected {bmg} and {st}",
                w("81"),
                w("z13.steuer")
            ));
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}

pub fn alle(r: &Regeln, verzeichnis: &str) -> Ergebnis {
    let dir = crate::wurzel().join("tests/cases").join(verzeichnis);
    let lauf: fn(&Regeln, &Value) -> Result<(), String> = match verzeichnis {
        "katalog-fristen" => fristen_fall,
        "katalog-lohn" => crate::katalog_lohn::fall,
        "katalog-rechnungen" => crate::katalog_rechnungen::fall,
        "katalog-jahresabschluss" => crate::katalog_jahresabschluss::fall,
        "katalog-verwaltung" => crate::katalog_verwaltung::fall,
        "katalog-einkommensteuer-bescheid" => crate::katalog_verwaltung::est_bescheid,
        "katalog-bankformate" => crate::katalog_bankformate::fall,
        "katalog-datev-format" => crate::katalog_datev::fall,
        _ => op_fall,
    };
    let eintraege: Vec<Value> = std::fs::read_to_string(dir.join("abweichungen.toml"))
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .map(Value::Table)
        .and_then(|v| v.get("abweichung").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    let urteil_fehler = crate::urteile_pruefen(eintraege.iter().map(|a| {
        (
            s(a, "id").unwrap_or_default(),
            s(a, "urteil").unwrap_or_default(),
            s(a, "herleitung").unwrap_or_default(),
        )
    }));
    let bekannt: BTreeMap<String, String> = std::fs::read_to_string(dir.join("abweichungen.toml"))
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .map(Value::Table)
        .and_then(|v| v.get("abweichung").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|a| Some((s(a, "id")?.to_string(), s(a, "herleitung")?.to_string())))
        .collect();
    let mut e = Ergebnis {
        n: 0,
        bestanden: 0,
        abweichend: vec![],
        nicht_abbildbar: 0,
        uebersprungen: 0,
        fehler: urteil_fehler,
        gedeckt: BTreeMap::new(),
    };
    let mut dateien: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|x| x.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml") && !p.ends_with("abweichungen.toml"))
        .collect();
    dateien.sort();
    let mut ids = BTreeSet::new();
    for pfad in dateien {
        let d: Value = match toml::from_str::<toml::Table>(&std::fs::read_to_string(&pfad).unwrap()) {
            Ok(d) => Value::Table(d),
            Err(x) => {
                e.fehler.push(format!("{}: {x}", pfad.display()));
                continue;
            }
        };
        for f in d.get("fall").and_then(Value::as_array).into_iter().flatten() {
            // The header line shared by the cases of a DATEV catalog file.
            let mut f = f.clone();
            if let (Some(t), Some(v)) = (f.as_table_mut(), d.get("grundvorlauf")) {
                t.insert("grundvorlauf".into(), v.clone());
            }
            let f = &f;
            e.n += 1;
            let id = s(f, "id").unwrap_or_default().to_string();
            r.lohn.nehmen();
            let mut res = lauf(r, f);
            let gelesen = r.lohn.nehmen();
            if !ids.insert(id.clone()) {
                res = Err("duplicate id".into());
            }
            match (res, bekannt.get(&id)) {
                (Err(x), None) if x == crate::katalog_rechnungen::OHNE_ORAKEL => e.uebersprungen += 1,
                (Ok(()), None) => {
                    e.bestanden += 1;
                    if verzeichnis == "katalog-jahresabschluss" || verzeichnis == "katalog-fristen" {
                        for k in crate::katalog_jahresabschluss::deckt(&id) {
                            e.gedeckt.entry(k.to_string()).or_default().push(id.clone());
                        }
                    }
                    for k in gelesen {
                        e.gedeckt.entry(format!("lohn.{k}")).or_default().push(id.clone());
                    }
                    // Kennzahl 38, computed under every setting of its rounding (katalog_verwaltung).
                    if id.starts_with("vw-svz-") {
                        e.gedeckt
                            .entry("parameter.sondervorauszahlung_rundung".into())
                            .or_default()
                            .push(id.clone());
                    }
                }
                // A recorded account part never hides a failing tax part.
                (Err(x), Some(_)) if x.starts_with("tax part") || x.starts_with("computed part") => {
                    e.fehler.push(format!("{id}: {x}"))
                }
                (Err(_), Some(h)) if h.starts_with("Not expressible") || h.starts_with("Not built") => {
                    e.nicht_abbildbar += 1
                }
                (Err(_), Some(_)) => e.abweichend.push(id),
                (Ok(()), Some(_)) => e
                    .fehler
                    .push(format!("{id}: passes now; remove it from abweichungen.toml")),
                (Err(x), None) => e
                    .fehler
                    .push(format!("{id} [{}]: {x}", s(f, "quelle_kb").unwrap_or_default())),
            }
        }
    }
    for id in bekannt.keys().filter(|i| !ids.contains(*i)) {
        e.fehler.push(format!("abweichungen.toml names {id}, which is no case"));
    }
    e
}

/// A Bankkonto kept in another currency (Books 6, op-waehrung-014 to -018; kb
/// umsatzsteuer/waehrungsumrechnung.md, "Bankkonto in fremder Währung"): the file read in its
/// currency with the balance check there, the euro amount of a line (exchange, ECB rate of the day
/// or of the last day before), the difference at the payment of a Posten, the conversion at the
/// Stichtag with the question on the tax balance sheet.
fn fremdkonto(f: &Value) -> Option<Result<(), String>> {
    use decuma_buchhaltung::{bank, waehrung};
    let id = s(f, "id")?;
    let n: u32 = id.strip_prefix("op-waehrung-")?.parse().ok()?;
    if !(14..=18).contains(&n) {
        return None;
    }
    let g = f.get("gegeben")?;
    let e = f.get("erwartet")?;
    let b = |v: &Value, k: &str| s(v, k).and_then(|x| x.parse::<decuma_core::Betrag>().ok());
    let kurse: Vec<waehrung::EzbTag> = g
        .get("kurse")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| g.get("kurs").map(|k| vec![k.clone()]))
        .unwrap_or_default()
        .iter()
        .filter_map(|k| {
            let (w, kurs) = k.as_table()?.iter().find(|(n, _)| n.starts_with("ein_euro_in_"))?;
            Some(waehrung::EzbTag {
                tag: tag(k, "tag")?,
                kurse: [(
                    w.trim_start_matches("ein_euro_in_").to_uppercase(),
                    kurs.as_str()?.parse().ok()?,
                )]
                .into(),
            })
        })
        .collect();
    let r = (|| -> Result<(), String> {
        match n {
            14 => {
                // The exchange: the line in USD at the euro amount charged on the euro account.
                let a = g.get("auszug").ok_or("auszug")?;
                let u = &a.get("umsaetze").and_then(Value::as_array).ok_or("umsaetze")?[0];
                let euro = b(
                    g.get("euro_konto").and_then(|x| x.get("umsatz")).ok_or("euro_konto")?,
                    "betrag",
                )
                .ok_or("betrag")?;
                let angabe = bank::KursAngabe {
                    position: 1,
                    betrag_eur: Some(euro),
                    kurs: None,
                    nachweis: "Euro-Konto".into(),
                };
                let betrag = b(u, "betrag").ok_or("betrag")?;
                let (eur, _, quelle, _) = {
                    let d = tag(u, "buchungsdatum").ok_or("tag")?;
                    bank::euro_betrag(betrag, d, Some(&angabe), None)
                }
                .ok_or("no euro amount")?;
                let soll = &e.get("umsaetze").and_then(Value::as_array).ok_or("umsaetze")?[0];
                if Some(eur) != b(soll, "betrag_eur")
                    || quelle != "umtausch"
                    || Some(eur) != b(e, "euro_saldo_des_kontos")
                {
                    return Err(format!("{eur} {quelle}"));
                }
                // The balance check in the account's currency.
                let (anf, end) = (b(a, "anfangssaldo").ok_or("anfang")?, b(a, "endsaldo").ok_or("ende")?);
                if anf + betrag != end {
                    return Err("balance check".into());
                }
                Ok(())
            }
            15 | 16 => {
                let u = g.get("umsatz").ok_or("umsatz")?;
                let betrag = -b(u, "betrag").ok_or("betrag")?;
                let (eur, _, quelle, kurstag) = {
                    let d = tag(u, "buchungsdatum").ok_or("tag")?;
                    bank::euro_betrag(
                        betrag,
                        d,
                        None,
                        waehrung::ezb_kurs(&kurse, "USD", d, d).map(|(t, k)| (t, k, "ezb")),
                    )
                }
                .ok_or("no rate")?;
                if quelle != "ezb" || Some(eur.abs()) != b(e, "betrag_des_umsatzes_eur") {
                    return Err(format!("{eur} {quelle}"));
                }
                if let Some(t) = tag(e, "kurstag")
                    && t != kurstag
                {
                    return Err(format!("rate of {kurstag}"));
                }
                if n == 15 {
                    let p = &g.get("posten").and_then(Value::as_array).ok_or("posten")?[0];
                    let gebucht = b(p, "gebuchter_betrag_eur").ok_or("gebucht")?;
                    let (konto, d) = decuma_buchhaltung::ausgaben::kursdifferenz(gebucht, eur.abs(), false);
                    let haben = e
                        .get("buchung")
                        .and_then(|x| x.get("haben"))
                        .and_then(Value::as_array)
                        .ok_or("haben")?;
                    if !haben
                        .iter()
                        .any(|l| s(l, "konto").is_some_and(|k| k.starts_with(konto)) && b(l, "betrag") == Some(d))
                    {
                        return Err(format!("{konto} {d}"));
                    }
                }
                Ok(())
            }
            17 | 18 => {
                let k = g.get("konto").ok_or("konto")?;
                let stichtag = tag(g.get("mandant").ok_or("mandant")?, "abschlussstichtag").ok_or("stichtag")?;
                let (_, kurs) = waehrung::ezb_kurs(&kurse, "USD", stichtag, stichtag).ok_or("no rate")?;
                let (wert, zeilen, gewinn) = decuma_abschluss::buchungen::waehrung_bewertung(
                    b(k, "bestand_usd").ok_or("bestand")?,
                    kurs,
                    b(k, "euro_saldo").ok_or("euro_saldo")?,
                    "Bank",
                    "4840",
                    "6880",
                );
                let v = e.get("vorschlag").ok_or("vorschlag")?;
                let gegen = if gewinn { v.get("haben") } else { v.get("soll") }
                    .and_then(Value::as_array)
                    .ok_or("lines")?;
                let ziel = if gewinn { "4840" } else { "6880" };
                let betrag = zeilen.first().map(|z| z.betrag);
                let ok = Some(wert) == b(e, "stichtagswert_eur")
                    && gegen
                        .iter()
                        .any(|l| s(l, "konto").is_some_and(|x| x.starts_with(ziel)) && b(l, "betrag") == betrag)
                    && e.get("steuerbilanz")
                        .and_then(|x| s(x, "status"))
                        .is_some_and(|x| x == "gefragt")
                        == gewinn;
                if ok {
                    Ok(())
                } else {
                    Err(format!("{wert} {zeilen:?} {gewinn}"))
                }
            }
            _ => Err("not run".into()),
        }
    })();
    Some(r)
}
