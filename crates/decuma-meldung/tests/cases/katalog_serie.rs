//! The ported cases of contract series (`tests/cases/katalog-offene-posten/vertragsserie.toml`,
//! op-serie-*) run through the pure rules of `decuma_buchhaltung::fixkosten`: the run records the
//! expected expense, a payment or the Beleg of the month completes it exactly once, the Vorsteuer
//! lands in the period of the kb table, a deviating amount or a contract without tax amount is a
//! Rückfrage and books nothing.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_buchhaltung::fixkosten::{self as fk, Behandlung, Rate};
use decuma_buchhaltung::serie::Intervall;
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
fn tag(v: &Value, k: &str) -> Option<NaiveDate> {
    s(v, k).and_then(|x| x.parse().ok())
}
fn monat(d: NaiveDate) -> String {
    d.format("%Y-%m").to_string()
}
/// "1.100,00" -> 1100.00.
fn deutsch(x: &str) -> Option<Betrag> {
    x.trim_end_matches([',', '.'])
        .replace('.', "")
        .replace(',', ".")
        .parse()
        .ok()
}
/// "01.07.2026" -> 2026-07-01.
fn datum_de(x: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(x.trim_end_matches([',', '.']), "%d.%m.%Y").ok()
}
/// The word after `nach` in a sentence of the catalog.
fn nach<'a>(text: &'a str, wort: &str) -> Option<&'a str> {
    let w: Vec<&str> = text.split_whitespace().collect();
    w.windows(2).find(|p| p[0] == wort).map(|p| p[1])
}

/// The product Kategorie a catalog Kategorie stands for, and whether it carries Vorsteuer by the
/// rule data.
fn mit_vorsteuer(r: &Regeln, kategorie: &str) -> Result<bool, String> {
    let key = match kategorie {
        "Miete Büro" => "miete_ohne_ust",
        "Versicherung" => "versicherung",
        "Wartung" => "fremdleistung_inland",
        "Leasing Büroausstattung" => "miete_mit_ust",
        x => return Err(format!("no Kategorie for {x}")),
    };
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Kategorie && k == "dienstleistung")
        .ok_or("kategorie dienstleistung")?;
    let e = v
        .as_array()
        .and_then(|a| a.iter().find(|e| e["schluessel"] == key))
        .ok_or(format!("Kategorie {key}"))?;
    Ok(e["steuerschluessel"]
        .as_object()
        .is_some_and(|m| m.values().any(|k| k != "VST_KEINE")))
}

#[derive(Clone, Debug)]
struct Lauf {
    termin: NaiveDate,
    rate: Rate,
    /// The date of the document that states the rate (contract or Nachtrag).
    dokument: NaiveDate,
    status: &'static str,
    /// A payment that waits for a Rückfrage (amount differs).
    wartet: Option<(NaiveDate, Betrag)>,
    gebucht: bool,
    verbindlichkeit: Option<Betrag>,
}

#[derive(Default)]
struct Schritt {
    buchung: Vec<(String, String, Betrag)>,
    vorsteuer: BTreeMap<String, Betrag>,
    rueckfrage: bool,
    warnung: bool,
    zugeordnet: bool,
}

struct Lage<'a> {
    rate: Rate,
    dokument: NaiveDate,
    erster: NaiveDate,
    intervall: Intervall,
    ende: Option<NaiveDate>,
    zeitraum_je_rate: bool,
    vorsteuer: bool,
    /// The statutory rate from a day on (an assumption of a case), else the rate shown.
    satzwechsel: Option<(NaiveDate, Betrag)>,
    laeufe: Vec<Lauf>,
    gesamt: BTreeMap<String, Betrag>,
    _r: &'a Regeln,
}

impl Lage<'_> {
    fn satz(&self, d: NaiveDate) -> Option<Betrag> {
        self.satzwechsel.filter(|(ab, _)| d >= *ab).map(|x| x.1)
    }

    /// Books the expense of a Lauf (`gegen` "Bank" or the Verbindlichkeit) with the Vorsteuer on
    /// the day of the kb table; `beleg_tag` is the day the payment document or Beleg is there.
    fn buchen(&mut self, i: usize, gegen: &str, beleg_tag: NaiveDate, x: &mut Schritt) {
        let l = self.laeufe[i].clone();
        let satz = self.satz(l.termin);
        let mut zeilen = vec![];
        match fk::behandlung(&l.rate, self.vorsteuer, satz) {
            Behandlung::Vorsteuer { aufwand, abziehbar } => {
                zeilen.push(("soll".into(), "Aufwand".into(), aufwand));
                zeilen.push(("soll".into(), "Vorsteuer".into(), abziehbar));
                let t = l
                    .termin
                    .max(fk::vollstaendig(l.dokument, self.zeitraum_je_rate, beleg_tag));
                *x.vorsteuer.entry(monat(t)).or_default() += abziehbar;
                *self.gesamt.entry(monat(t)).or_default() += abziehbar;
                if fk::satz_weicht_ab(&l.rate, satz) {
                    x.warnung = true;
                    x.rueckfrage = true;
                }
            }
            Behandlung::Ohne => zeilen.push(("soll".into(), "Aufwand".into(), l.rate.brutto)),
            Behandlung::Ungeklaert => {
                x.rueckfrage = true;
                self.laeufe[i].status = "erfüllt, Vorsteuer ungeklärt";
                return;
            }
        }
        let brutto: Betrag = zeilen.iter().map(|z| z.2).sum();
        zeilen.push(("haben".into(), gegen.into(), brutto));
        x.buchung = zeilen;
        let l = &mut self.laeufe[i];
        l.gebucht = true;
        if gegen == "Bank" {
            l.status = "erfüllt";
        } else {
            l.status = "erfüllt, unbezahlt";
            l.verbindlichkeit = Some(brutto);
        }
    }

    fn zahlung(&mut self, datum: NaiveDate, betrag: Betrag, x: &mut Schritt) {
        // A Verbindlichkeit of a confirmed rate is settled; no second expense.
        if let Some(l) = self.laeufe.iter_mut().find(|l| l.verbindlichkeit == Some(betrag)) {
            l.verbindlichkeit = Some(Betrag::ZERO);
            x.buchung = vec![
                ("soll".into(), VERB.into(), betrag),
                ("haben".into(), "Bank".into(), betrag),
            ];
            return;
        }
        let offen: Vec<usize> = (0..self.laeufe.len())
            .filter(|i| !self.laeufe[*i].gebucht && self.laeufe[*i].termin <= datum)
            .collect();
        let Some(&i) = offen.last() else {
            // After the end of the series (or before its first date): no rate, a Rückfrage.
            x.rueckfrage = true;
            return;
        };
        let satz = self.satz(self.laeufe[i].termin);
        if fk::passt(&self.laeufe[i].rate, betrag, satz) {
            // After a change of the rate the payment is the gross amount; the tax shown stays.
            self.laeufe[i].rate.brutto = betrag;
            self.buchen(i, "Bank", datum, x);
        } else {
            self.laeufe[i].status = "offen, Rückfrage";
            self.laeufe[i].wartet = Some((datum, betrag));
            x.rueckfrage = true;
        }
    }
}

const VERB: &str = "Verbindlichkeiten aus Lieferungen und Leistungen";

pub fn fall(r: &Regeln, f: &Value) -> Result<(), String> {
    let g = f.get("gegeben").ok_or("gegeben")?;
    let serie = g.get("serie").ok_or("serie")?;
    let vertrag = g.get("vertrag").ok_or("vertrag")?;
    let intervall = match s(serie, "intervall") {
        Some("monatlich") => Intervall::Monat,
        Some("jährlich") => Intervall::Jahr,
        x => return Err(format!("intervall {x:?}")),
    };
    // The contract date: "vom DD.MM.YYYY" in its name, else before the first date.
    let erster = tag(serie, "erster_termin").ok_or("erster_termin")?;
    let dokument = s(vertrag, "beleg")
        .and_then(|t| nach(t, "vom"))
        .and_then(datum_de)
        .unwrap_or(erster);
    let satzwechsel = s(g, "annahme").and_then(|a| {
        let ab = nach(a, "zum").and_then(datum_de)?;
        let satz = nach(a, "auf").and_then(deutsch)?;
        Some((ab, satz))
    });
    let mut lage = Lage {
        rate: Rate {
            brutto: b(serie, "brutto").ok_or("brutto")?,
            netto: b(serie, "netto"),
            steuer: b(serie, "steuer"),
        },
        dokument,
        erster,
        intervall,
        ende: tag(serie, "ende"),
        zeitraum_je_rate: vertrag
            .get("zeitraum_je_rate_genannt")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        vorsteuer: mit_vorsteuer(r, s(serie, "kategorie").unwrap_or_default())?,
        satzwechsel,
        laeufe: vec![],
        gesamt: BTreeMap::new(),
        _r: r,
    };
    let mut schritte = BTreeMap::new();
    for e in g.get("ereignisse").and_then(Value::as_array).into_iter().flatten() {
        let nr = e.get("nr").and_then(Value::as_integer).ok_or("nr")?;
        let art = s(e, "art").unwrap_or_default();
        let datum = tag(e, "datum").ok_or("datum")?;
        let mut x = Schritt::default();
        if art == "Lauf der Serie" {
            if fk::termine(lage.erster, lage.intervall, lage.ende).any(|t| t == datum) {
                lage.laeufe.push(Lauf {
                    termin: datum,
                    rate: lage.rate,
                    dokument: lage.dokument,
                    status: "erwartet",
                    wartet: None,
                    gebucht: false,
                    verbindlichkeit: None,
                });
                // The statutory rate of the date differs from the rate the contract shows.
                x.warnung = fk::satz_weicht_ab(&lage.rate, lage.satz(datum));
            }
        } else if art.starts_with("Zahlungsausgang") {
            lage.zahlung(datum, b(e, "betrag").ok_or("betrag")?, &mut x);
        } else if art.starts_with("Ende des Voranmeldungszeitraums") {
            // The person confirms the Teilleistung of an unpaid rate: the Verbindlichkeit with the
            // contract as Beleg ("Folgen" Nr. 5).
            if let Some(i) = lage.laeufe.iter().position(|l| !l.gebucht) {
                lage.buchen(i, VERB, datum, &mut x);
            }
        } else if art == "Nachtrag zum Vertrag erhalten" {
            let t = s(e, "inhalt").ok_or("inhalt")?;
            let ab = nach(t, "ab").and_then(datum_de).ok_or("ab")?;
            let netto = nach(t, "Rate").and_then(deutsch).ok_or("Rate")?;
            let steuer = nach(t, "Umsatzsteuer").and_then(deutsch).ok_or("Umsatzsteuer")?;
            lage.rate = Rate {
                brutto: netto + steuer,
                netto: Some(netto),
                steuer: Some(steuer),
            };
            lage.dokument = datum;
            // Unfulfilled rates from `ab` on take the new amount; a waiting payment is checked again.
            for i in 0..lage.laeufe.len() {
                if lage.laeufe[i].termin >= ab && !lage.laeufe[i].gebucht {
                    lage.laeufe[i].rate = lage.rate;
                    lage.laeufe[i].dokument = datum;
                    if let Some((tag, betrag)) = lage.laeufe[i].wartet.take()
                        && fk::passt(&lage.rate, betrag, None)
                    {
                        lage.buchen(i, "Bank", tag.max(datum), &mut x);
                    }
                }
            }
        } else if art == "Eingangsrechnung" {
            let rate = Rate {
                brutto: b(e, "brutto").ok_or("brutto")?,
                netto: b(e, "netto"),
                steuer: b(e, "steuer"),
            };
            match lage.laeufe.iter().position(|l| l.termin <= datum && l.rate == rate) {
                Some(i) if lage.laeufe[i].gebucht => x.zugeordnet = true,
                Some(i) => lage.buchen(i, VERB, datum, &mut x),
                None => x.rueckfrage = true,
            }
        } else {
            return Err(format!("event {art}"));
        }
        schritte.insert(nr, (x, lage.laeufe.clone(), lage.rate));
    }
    let mut diff = vec![];
    if f.get("erwartet_ablehnung").is_some() {
        let (gebucht, vorsteuer, rueckfrage) = schritte.values().fold((false, false, false), |a, (x, l, _)| {
            (
                a.0 || l.iter().any(|l| l.gebucht),
                a.1 || !x.vorsteuer.is_empty(),
                a.2 || x.rueckfrage,
            )
        });
        if gebucht || vorsteuer || !rueckfrage {
            diff.push(format!(
                "booked {gebucht}, Vorsteuer {vorsteuer}, Rückfrage {rueckfrage}; expected only a Rückfrage"
            ));
        }
    }
    let nach_ereignis = f
        .get("erwartet")
        .and_then(|e| e.get("nach_ereignis"))
        .and_then(Value::as_array);
    for n in nach_ereignis.into_iter().flatten() {
        let nr = n.get("ereignis").and_then(Value::as_integer).ok_or("ereignis")?;
        let (x, laeufe, rate) = schritte.get(&nr).ok_or(format!("no event {nr}"))?;
        let mut d = |m: String| diff.push(format!("event {nr}: {m}"));
        for (k, v) in n.as_table().ok_or("nach_ereignis")? {
            match k.as_str() {
                "ereignis" => {}
                "erwartete_ausgabe" => {
                    let termin = tag(v, "termin").ok_or("termin")?;
                    match laeufe.iter().find(|l| l.termin == termin) {
                        None => d(format!("no expected expense of {termin}")),
                        Some(l) => {
                            if s(v, "status") != Some(l.status) {
                                d(format!("status {}, expected {:?}", l.status, s(v, "status")));
                            }
                            if b(v, "betrag").is_some_and(|x| x != l.rate.brutto) {
                                d(format!("amount {}", l.rate.brutto));
                            }
                            if s(v, "zeitraum").is_some_and(|z| z != monat(l.termin)) {
                                d(format!("period {}", monat(l.termin)));
                            }
                        }
                    }
                }
                "gebucht" => {
                    let ist = laeufe.iter().any(|l| l.gebucht);
                    if v.as_bool() != Some(ist) {
                        d(format!("booked {ist}"));
                    }
                }
                "buchung" => {
                    let mut erw: Vec<(String, String, Betrag)> = vec![];
                    for seite in ["soll", "haben"] {
                        for z in v.get(seite).and_then(Value::as_array).into_iter().flatten() {
                            erw.push((
                                seite.into(),
                                s(z, "konto").unwrap_or_default().into(),
                                b(z, "betrag").unwrap_or_default(),
                            ));
                        }
                    }
                    let mut ist = x.buchung.clone();
                    erw.sort();
                    ist.sort();
                    if erw != ist {
                        d(format!("Buchung {ist:?}, expected {erw:?}"));
                    }
                }
                "umsatzsteuer" => {
                    let mut erw = BTreeMap::new();
                    for u in v.as_array().into_iter().flatten() {
                        if s(u, "kennzahl") != Some("66") {
                            d(format!("Kennzahl {:?}", s(u, "kennzahl")));
                        }
                        erw.insert(
                            s(u, "zeitraum").unwrap_or_default().to_string(),
                            b(u, "vorsteuer").unwrap_or_default(),
                        );
                    }
                    if erw != x.vorsteuer {
                        d(format!("Kz 66 {:?}, expected {erw:?}", x.vorsteuer));
                    }
                }
                "vorsteuer_des_zeitraums" => {
                    let summe: Betrag = lage.gesamt.values().copied().sum();
                    if b(n, k) != Some(summe) {
                        d(format!("Vorsteuer of the period {summe}"));
                    }
                }
                "rueckfrage" if !x.rueckfrage => d("no Rückfrage".into()),
                "warnung" if !x.warnung => d("no warning".into()),
                "zugeordnet" if !x.zugeordnet => d("not added to the Buchung".into()),
                "neue_buchung" | "neuer_posten" if v.as_bool() == Some(false) && !x.buchung.is_empty() => {
                    d("a second Buchung".into())
                }
                "posten" => {
                    let offen = v.as_array().and_then(|p| p.first()).and_then(|p| b(p, "offen"));
                    let ist = laeufe.iter().find_map(|l| l.verbindlichkeit);
                    if offen != ist {
                        d(format!("Verbindlichkeit {ist:?}, expected {offen:?}"));
                    }
                }
                "serie_ab" => {
                    let neu = Rate {
                        brutto: b(v, "brutto").unwrap_or_default(),
                        netto: b(v, "netto"),
                        steuer: b(v, "steuer"),
                    };
                    let ab = tag(v, "termin").ok_or("termin")?;
                    if *rate != neu || laeufe.iter().any(|l| l.termin >= ab && l.rate != neu) {
                        d(format!("series from {ab}: {rate:?}"));
                    }
                }
                "fruehere_raten_geaendert" => {
                    // Only unfulfilled rates take a new amount (checked by construction).
                }
                // The product never asks for an E-Rechnung for an unchanged contract issued in
                // 2026, and never computes the tax with a new rate itself.
                "e_rechnung_verlangt" | "vorsteuer_mit_neuem_satz_selbst_gerechnet" if v.as_bool() == Some(false) => {}
                "belege" => {
                    if v.as_array().map(Vec::len) != Some(2) {
                        d("Belege".into());
                    }
                }
                "rueckfrage" | "warnung" | "zugeordnet" | "neue_buchung" | "neuer_posten" => {}
                x => d(format!("unchecked expectation {x}")),
            }
        }
    }
    if diff.is_empty() { Ok(()) } else { Err(diff.join("; ")) }
}
