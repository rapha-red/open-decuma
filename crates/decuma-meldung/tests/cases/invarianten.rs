//! Invariants over generated inputs: what must hold for every Buchung and every Meldung, not just
//! for the written cases. A seeded generator, no new dependency: a failure prints the seed and
//! the input, which reproduces it.

use chrono::{Datelike, Days, NaiveDate};
use decuma_core::Betrag;
use decuma_mandant::fristen::{self, Kalender, Land};
use decuma_meldung::formular;
use rust_decimal::RoundingStrategy;

use crate::regeln::Regeln;
use crate::ustva::{self, Buchung, Gegeben, Zahlung};

const RUNDEN: u64 = 200;

/// xorshift64*: deterministic per seed.
struct Zufall(u64);

impl Zufall {
    fn n(&mut self, bis: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % bis
    }
    fn betrag(&mut self) -> Betrag {
        // Round and non-round amounts, from 0.01 to 50,000.00.
        let cent = if self.n(4) == 0 {
            self.n(500) * 100 + 100
        } else {
            self.n(5_000_000) + 1
        };
        Betrag::new(cent as i64, 2)
    }
    fn tag(&mut self, von: NaiveDate, tage: u64) -> NaiveDate {
        von + Days::new(self.n(tage))
    }
}

fn d(s: &str) -> NaiveDate {
    s.parse().unwrap()
}

/// Keys that a regularly taxed Mandant books with a deciding day.
fn schluessel(r: &Regeln) -> Vec<String> {
    r.schluessel
        .iter()
        .filter(|s| s.schluessel != "KLEINUNTERNEHMER" && !["offen"].contains(&s.meldezeitraum.as_str()))
        .map(|s| s.schluessel.clone())
        .collect()
}

fn buchung(z: &mut Zufall, keys: &[String], von: NaiveDate, tage: u64) -> Buchung {
    let tag = z.tag(von, tage);
    let betrag = z.betrag();
    let brutto = z.n(3) == 0;
    Buchung {
        schluessel: keys[z.n(keys.len() as u64) as usize].clone(),
        netto: (!brutto).then_some(betrag),
        brutto: brutto.then_some(betrag),
        tag: Some(tag),
        ..Default::default()
    }
}

fn gegeben(zeitraum: &str, buchung: Vec<Buchung>) -> Gegeben {
    Gegeben {
        zeitraum: zeitraum.into(),
        besteuerungsart: None,
        ist_ab: None,
        kleinunternehmer: false,
        regelbesteuerung_ab: None,
        wechsel: None,
        berichtigt: false,
        sondervorauszahlung: None,
        buchung,
    }
}

fn meldung(r: &Regeln, g: &Gegeben, kennung: &str) -> Result<formular::Ergebnis, String> {
    let z = ustva::zeitraum(kennung)?;
    let b = ustva::buchen(r, g).map_err(|e| e.message)?;
    Ok(ustva::rechnen(r, g, &z, &ustva::lesen(r, g, &z, &b)))
}

/// Every Buchung balances: Soll equals Haben, including Storno and the shares posted at payment.
fn journal_ausgeglichen(r: &Regeln, z: &mut Zufall) -> Result<(), String> {
    let keys = schluessel(r);
    for _ in 0..RUNDEN {
        let mut b = buchung(z, &keys, d("2026-03-01"), 31);
        b.storniert = Some(d("2026-04-15"));
        let ist = r.regel(&b.schluessel).unwrap().eigene_steuer() && z.n(2) == 0;
        if ist {
            b.zahlung = vec![
                Zahlung {
                    storniert: None,
                    datum: d("2026-04-02"),
                    betrag: Some(Betrag::new(1, 2)),
                },
                Zahlung {
                    storniert: None,
                    datum: d("2026-05-02"),
                    betrag: None,
                },
            ];
        }
        let mut g = gegeben("2026-03", vec![b]);
        g.besteuerungsart = ist.then(|| "ist".into());
        for (_, zeilen) in ustva::buchen(r, &g).map_err(|e| format!("{g:?}: {}", e.message))? {
            let s = decuma_buchhaltung::journal::saldo(&zeilen);
            if !s.is_zero() {
                return Err(format!("{g:?}: Soll minus Haben {s}"));
            }
        }
    }
    Ok(())
}

/// A Storno in a later period cancels the original in its own period across every Kennzahl.
fn storno_netto_null(r: &Regeln, z: &mut Zufall) -> Result<(), String> {
    let keys = schluessel(r);
    for _ in 0..RUNDEN {
        let n = z.n(4) + 1;
        let bs: Vec<Buchung> = (0..n)
            .map(|_| {
                let mut b = buchung(z, &keys, d("2026-03-01"), 31);
                b.storniert = Some(z.tag(d("2026-04-01"), 30));
                b
            })
            .collect();
        let g = gegeben("2026-03", bs);
        for k in ["2026-03", "2026-04"] {
            let w = formular::werte(&r.def, &meldung(r, &g, k)?, None);
            if w.len() != 1 || w["83"] != "0.00" {
                return Err(format!("{k} {g:?}: {w:?}"));
            }
        }
    }
    Ok(())
}

/// The order of the lines changes neither the values nor the hash of the Meldungsstand; the
/// Meldungsstand of a fixed case is a golden file.
fn hash_deterministisch(r: &Regeln, z: &mut Zufall) -> Result<(), String> {
    let keys = schluessel(r);
    let zr = ustva::zeitraum("2026-03")?;
    for _ in 0..RUNDEN / 4 {
        let g = gegeben(
            "2026-03",
            (0..6).map(|_| buchung(z, &keys, d("2026-03-01"), 31)).collect(),
        );
        let b = ustva::buchen(r, &g).map_err(|e| e.message)?;
        let mut zeilen = ustva::lesen(r, &g, &zr, &b);
        let stand = |zeilen: &[formular::Zeile]| {
            let w = formular::werte(&r.def, &ustva::rechnen(r, &g, &zr, zeilen), None);
            decuma_meldung::hash(&decuma_meldung::stand_json(&r.def, &None, &zr, 1, &w))
        };
        let vorher = stand(&zeilen);
        zeilen.reverse();
        if stand(&zeilen) != vorher {
            return Err(format!("{g:?}: the hash depends on the order of the lines"));
        }
    }
    // The format of the Meldungsstand: canonical JSON and its hash for one fixed case.
    let mut g = gegeben("2026-03", vec![]);
    for (key, netto) in [
        ("UST_19", "1000.40"),
        ("UST_7", "100.60"),
        ("RC_EU_19", "200.00"),
        ("VST_19", "100.00"),
    ] {
        g.buchung.push(Buchung {
            schluessel: key.into(),
            netto: Some(netto.parse().unwrap()),
            tag: Some(d("2026-03-10")),
            ..Default::default()
        });
    }
    let w = formular::werte(&r.def, &meldung(r, &g, "2026-03")?, None);
    let stand = decuma_meldung::stand_json(&r.def, &None, &zr, 1, &w);
    let text = String::from_utf8(serde_jcs::to_vec(&stand).unwrap()).unwrap();
    crate::golden(
        "meldungsstand-ustva-2026-03.txt",
        &format!(
            "{text}\nsha256 {} (leakguard: allow, a hash)\n",
            hex::encode(decuma_meldung::hash(&stand))
        ),
    )
}

/// Every Rechnung of a year paid within the year: the year's sums under Soll and Ist are equal.
fn soll_gleich_ist_im_jahr(r: &Regeln, z: &mut Zufall) -> Result<(), String> {
    let monate: Vec<String> = (1..=12).map(|m| format!("2026-{m:02}")).collect();
    for _ in 0..RUNDEN / 10 {
        let bs: Vec<Buchung> = (0..z.n(6) + 1)
            .map(|_| {
                let leistung = z.tag(d("2026-01-01"), 330);
                let rest = (d("2026-12-31") - leistung).num_days() as u64;
                let mut zahlung = vec![];
                if z.n(2) == 0 {
                    zahlung.push(Zahlung {
                        storniert: None,
                        datum: z.tag(leistung, rest / 2 + 1),
                        betrag: Some(Betrag::new(z.n(10_000) as i64 + 1, 2)),
                    });
                }
                zahlung.push(Zahlung {
                    storniert: None,
                    datum: z.tag(leistung + Days::new(rest / 2 + 1), rest / 2),
                    betrag: None,
                });
                Buchung {
                    schluessel: ["UST_19", "UST_7"][z.n(2) as usize].into(),
                    netto: Some(z.betrag() + Betrag::from(100)),
                    tag: Some(leistung),
                    zahlung,
                    ..Default::default()
                }
            })
            .collect();
        let soll = gegeben("2026-01", bs.clone());
        let mut ist = gegeben("2026-01", bs);
        ist.besteuerungsart = Some("ist".into());
        let summe = |g: &Gegeben, feld: &str| -> Result<Betrag, String> {
            monate
                .iter()
                .map(|m| Ok(meldung(r, g, m)?.wert(feld).unwrap().exakt))
                .sum()
        };
        for feld in ["81", "z13.steuer", "86", "z14.steuer"] {
            let (s, i) = (summe(&soll, feld)?, summe(&ist, feld)?);
            if s != i {
                return Err(format!("{feld}: Soll {s}, Ist {i}: {ist:?}"));
            }
        }
    }
    Ok(())
}

/// Reported value = rounding of the exact value: Bemessungsgrundlagen to full euros by the
/// parameter (kaufmännisch: half away from zero), selected tax and Vorsteuer to the cent unchanged.
fn gemeldet_ist_gerundet(r: &Regeln, z: &mut Zufall) -> Result<(), String> {
    let keys = schluessel(r);
    let bmg = r
        .def
        .parameter
        .iter()
        .find(|p| p.schluessel == "bemessungsgrundlage")
        .unwrap();
    for _ in 0..RUNDEN {
        let g = gegeben(
            "2026-03",
            (0..z.n(8) + 1)
                .map(|_| buchung(z, &keys, d("2026-03-01"), 31))
                .collect(),
        );
        let e = meldung(r, &g, "2026-03")?;
        for w in &e.werte {
            let f = &w.feld;
            if f.auswahl.is_empty() || f.aus.is_some() || !f.abzug_von.is_empty() {
                continue;
            }
            let soll = match f.einheit.as_str() {
                "euro" if bmg.wert == "kaufmaennisch" => w
                    .exakt
                    .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero),
                "euro" => w.exakt.round_dp_with_strategy(0, RoundingStrategy::ToZero),
                _ => w.exakt,
            };
            if w.gemeldet != soll {
                return Err(format!(
                    "{}: exact {}, reported {}, expected {soll}",
                    f.schluessel, w.exakt, w.gemeldet
                ));
            }
        }
    }
    Ok(())
}

/// Leaving out a holiday (one the data miss, e.g. of a municipality) never moves a Frist later.
/// This holds for an end moved forward past non-working days (§ 108 Abs. 3 AO: Voranmeldung,
/// Einspruch, every Erklärungsfrist), which is all the product computes today. It does not hold
/// for a due day counted back (the social insurance contributions are due on the third-last bank
/// working day: a missing holiday shows that day too late); that rule needs complete holiday data
/// of the Land of the Einzugsstelle and comes with payroll.
/// every period of the data's range, every Land, with and without Dauerfristverlängerung, each
/// holiday removed in turn.
fn feiertag_weg_nie_spaeter(r: &Regeln, _: &mut Zufall) -> Result<(), String> {
    let k = &r.kalender;
    let laender: Vec<(String, Land)> = k
        .eintraege
        .iter()
        .filter(|e| e.schluessel != "bund")
        .map(|e| {
            (
                e.schluessel.clone(),
                serde_json::from_value(serde_json::Value::String(e.schluessel.clone())).unwrap(),
            )
        })
        .collect();
    let monate: Vec<_> = (k.ab.year()..=k.bis.year())
        .flat_map(|j| fristen::zeitraeume(j, |_| Some(decuma_mandant::mandant::Voranmeldungszeitraum::Monat)))
        .collect();
    let frist = |kal: &Kalender, z, land, dfv| {
        fristen::berechnen(
            "x",
            z,
            &r.frist,
            std::slice::from_ref(kal),
            Some(land),
            dfv,
            k.ab,
            decuma_commands::Sprache::De,
        )
        .map(|f| (f.abgabe_bis, f.zahlung_bis))
        .map_err(|e| e.message)
    };
    for (code, land) in &laender {
        let tage: Vec<(usize, usize)> = k
            .eintraege
            .iter()
            .enumerate()
            .filter(|(_, e)| e.schluessel == "bund" || &e.schluessel == code)
            .flat_map(|(i, e)| (0..e.tage.len()).map(move |t| (i, t)))
            .collect();
        for &z in &monate {
            for dfv in [false, true] {
                let voll = frist(k, z, *land, dfv)?;
                for &(i, t) in &tage {
                    let ohne = Kalender {
                        ab: k.ab,
                        bis: k.bis,
                        eintraege: k
                            .eintraege
                            .iter()
                            .enumerate()
                            .map(|(j, e)| fristen::Eintrag {
                                schluessel: e.schluessel.clone(),
                                name: e.name.clone(),
                                tage: e
                                    .tage
                                    .iter()
                                    .enumerate()
                                    .filter(|(u, _)| (j, *u) != (i, t))
                                    .map(|(_, x)| fristen::Tag {
                                        datum: x.datum,
                                        name: x.name.clone(),
                                    })
                                    .collect(),
                                ..Default::default()
                            })
                            .collect(),
                    };
                    let weniger = frist(&ohne, z, *land, dfv)?;
                    if weniger.0 > voll.0 || weniger.1 > voll.1 {
                        return Err(format!(
                            "{code} {} dfv {dfv}: without {} the Frist is {weniger:?}, with it {voll:?}",
                            z.kennung(),
                            k.eintraege[i].tage[t].name
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// The ratio check of the interface (a hint, not an error): the tax of a pair lies within the band
/// lower x base - 10.00 to upper x base + 10.00 (mirrored for a negative base, which the engine
/// cannot produce: a Storno cancels in the original period), for both rounding
/// directions of the base the Formulardefinition can be set to.
fn verhaeltnis_im_band(r: &Regeln, z: &mut Zufall) -> Result<(), String> {
    let paare = [
        ("46", "47", "0.05", "0.19"),
        ("73", "74", "0.05", "0.19"),
        ("84", "85", "0", "0.19"),
    ];
    let keys = [
        "RC_EU_19",
        "RC_EU_7",
        "RC_GRESTG",
        "RC_AUSLAND_19",
        "RC_AUSLAND_7",
        "RC_INLAND_SONST",
    ];
    let mut abgeschnitten = r.def.clone();
    for p in abgeschnitten
        .parameter
        .iter_mut()
        .filter(|p| p.schluessel == "bemessungsgrundlage")
    {
        p.wert = "abschneiden".into();
    }
    let zr = ustva::zeitraum("2026-03")?;
    let keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
    for _ in 0..RUNDEN {
        let bs: Vec<Buchung> = (0..z.n(5) + 1)
            .map(|_| buchung(z, &keys, d("2026-03-01"), 31))
            .collect();
        let g = gegeben("2026-03", bs);
        let b = ustva::buchen(r, &g).map_err(|e| e.message)?;
        let zeilen = ustva::lesen(r, &g, &zr, &b);
        for def in [&r.def, &abgeschnitten] {
            let e = formular::berechnen(
                def,
                &formular::Eingabe {
                    von: zr.von,
                    bis: zr.bis,
                    zeilen: &zeilen,
                    datum_wechsel: None,
                    berichtigt: false,
                    sondervorauszahlung: None,
                    sprache: decuma_commands::Sprache::De,
                    eingaben: Default::default(),
                },
            );
            for (bmg, steuer, unten, oben) in paare {
                let w = |k: &str| e.wert(k).map_or(Betrag::ZERO, |w| w.gemeldet);
                let (b, t) = (w(bmg), w(steuer));
                let (u, o): (Betrag, Betrag) = (unten.parse().unwrap(), oben.parse().unwrap());
                let zehn = Betrag::from(10);
                let (min, max) = if b >= Betrag::ZERO {
                    (u * b - zehn, o * b + zehn)
                } else {
                    (o * b - zehn, u * b + zehn)
                };
                if t < min || t > max {
                    return Err(format!("Kz {bmg} {b}, Kz {steuer} {t} outside [{min}, {max}]: {g:?}"));
                }
            }
        }
    }
    Ok(())
}

type Invariante = fn(&Regeln, &mut Zufall) -> Result<(), String>;

pub fn alle(r: &Regeln) -> (usize, Vec<String>) {
    let liste: [(&str, Invariante); 8] = [
        ("verhaeltnis_im_band", verhaeltnis_im_band),
        ("journal_ausgeglichen", journal_ausgeglichen),
        ("storno_netto_null", storno_netto_null),
        ("hash_deterministisch", hash_deterministisch),
        ("soll_gleich_ist_im_jahr", soll_gleich_ist_im_jahr),
        ("gemeldet_ist_gerundet", gemeldet_ist_gerundet),
        ("feiertag_weg_nie_spaeter", feiertag_weg_nie_spaeter),
        ("ruecktrag_ohne_gesamtbetrag_gefragt", |_, _| {
            crate::katalog_jahreserklaerung::missing_gesamtbetrag_is_asked()
        }),
    ];
    let seed: u64 = std::env::var("DECUMA_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0x5EED_0038);
    let mut fehler = vec![];
    for (name, f) in liste {
        if let Err(e) = f(r, &mut Zufall(seed)) {
            fehler.push(format!("{name} (DECUMA_SEED={seed}): {e}"));
        }
    }
    (liste.len() - fehler.len(), fehler)
}
