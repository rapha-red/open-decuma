//! Domain `einnahmen` (Books 3, ADR 0029): the pure rules of Rechnung and Mahnwesen against the
//! case files in `tests/cases/einnahmen/`. The topic is the second part of the id.

use chrono::NaiveDate;
use decuma_buchhaltung::mahnung::{self, ZinsEintrag, Zinsdaten};
use decuma_buchhaltung::{erechnung, partner, rechnung};
use decuma_core::Betrag;
use decuma_regelwerk::Art;
use serde::Deserialize;

use crate::{Fall, Gedeckt, erwartet, gegeben, regeln::Regeln};

fn zinsdaten(r: &Regeln) -> Zinsdaten {
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Zins && k == "basiszins")
        .expect("zins basiszins");
    let e: Vec<ZinsEintrag> = serde_json::from_value(v.clone()).unwrap();
    Zinsdaten::aus(e, String::new(), NaiveDate::MIN).unwrap()
}

/// A written file for the validators (`target/orakel/<name>`, not committed: it carries the
/// example's identifiers) and its SHA-256 as the golden file `tests/cases/golden/<name>.sha256`.
pub fn golden_datei(name: &str, inhalt: &[u8]) -> Result<(), String> {
    use sha2::Digest;
    let dir = crate::wurzel().join("target/orakel");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(name), inhalt).map_err(|e| e.to_string())?;
    crate::golden(
        &format!("{name}.sha256"),
        // A hash can read like a tax id to the leak guard (as the DATEV golden files).
        &format!(
            "{}  # SHA-256, no tax id (leakguard: allow)\n",
            hex::encode(sha2::Sha256::digest(inhalt))
        ),
    )
}

pub(crate) fn ustid_formate(r: &Regeln) -> Vec<(String, Vec<String>)> {
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::Ustid && k == "format")
        .expect("ustid format");
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["schluessel"].as_str().unwrap().to_string(),
                serde_json::from_value(x["formate"].clone()).unwrap(),
            )
        })
        .collect()
}

pub(crate) fn uebergang(r: &Regeln) -> rechnung::Uebergang {
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::ERechnung && k == "uebergang")
        .expect("e_rechnung uebergang");
    rechnung::Uebergang::aus(v.as_array().unwrap()).unwrap()
}

pub(crate) fn formate(r: &Regeln) -> Vec<erechnung::Format> {
    let (_, _, v) = r
        .roh
        .iter()
        .find(|(a, k, _)| *a == Art::ERechnung && k == "formate")
        .expect("e_rechnung formate");
    v.as_array()
        .unwrap()
        .iter()
        .filter_map(|x| serde_json::from_value(x.clone()).ok())
        .collect()
}

fn gleich<T: PartialEq + std::fmt::Debug>(ist: T, soll: T) -> Result<Gedeckt, String> {
    if ist == soll {
        Ok(Gedeckt::new())
    } else {
        Err(format!("engine {ist:?}, expected {soll:?}"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KategorieSoll {
    kategorie: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HinweisGegeben {
    kategorie: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HinweisSoll {
    code: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ZeitraumGegeben {
    voranmeldungszeitraum: String,
    von: NaiveDate,
    bis: NaiveDate,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ZeitraumSoll {
    ergebnis: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ZinsGegeben {
    grundlage: Betrag,
    ab: NaiveDate,
    bis: NaiveDate,
    aufschlag: String,
    zahlungen: Vec<(NaiveDate, Betrag)>,
    #[serde(default)]
    kosten: Vec<(NaiveDate, Betrag)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ZinsSoll {
    abschnitte: Vec<String>,
    betrag: String,
    /// Per payment "Datum Kosten Zinsen Hauptforderung".
    #[serde(default)]
    anrechnung: Option<Vec<String>>,
    #[serde(default)]
    hauptforderung: Option<String>,
}

pub fn fall(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    let thema = f.id.split('.').nth(1).unwrap_or_default();
    match thema {
        "behandlung" => {
            let g: rechnung::Ableitung = gegeben(f)?;
            let e: KategorieSoll = erwartet(f)?;
            gleich(
                rechnung::kategorie_ableiten(&g).unwrap_or_else(|_| "nicht_ableitbar".into()),
                e.kategorie,
            )
        }
        "hinweis" => {
            let g: HinweisGegeben = gegeben(f)?;
            let e: HinweisSoll = erwartet(f)?;
            let h = rechnung::hinweis_der_kategorie(&g.kategorie);
            gleich(h.as_ref().map_or("keiner", |h| h.code.as_str()), e.code.as_str())?;
            match (&e.text, &h) {
                (Some(t), Some(h)) => gleich(h.text.as_str(), t.as_str()),
                _ => Ok(Gedeckt::new()),
            }
        }
        "zeitraum" => {
            let g: ZeitraumGegeben = gegeben(f)?;
            let e: ZeitraumSoll = erwartet(f)?;
            let ein = rechnung::ein_zeitraum(&g.voranmeldungszeitraum, g.von, g.bis);
            gleich(if ein { "ausgestellt" } else { "verweigert" }, e.ergebnis.as_str())
        }
        "zinsen" => {
            let g: ZinsGegeben = gegeben(f)?;
            let e: ZinsSoll = erwartet(f)?;
            let d = zinsdaten(r);
            let auf = if g.aufschlag == "verbraucher" {
                d.aufschlag_verbraucher
            } else {
                d.aufschlag_unternehmer
            };
            let z = mahnung::zinsen(g.grundlage, &g.zahlungen, g.ab, g.bis, auf, &d, &g.kosten, false);
            if let Some(a) = &e.anrechnung {
                let ist: Vec<String> = z
                    .anrechnung
                    .iter()
                    .map(|x| format!("{} {:.2} {:.2} {:.2}", x.datum, x.kosten, x.zinsen, x.hauptforderung))
                    .collect();
                gleich(&ist, a)?;
            }
            if let Some(h) = &e.hauptforderung {
                gleich(z.hauptforderung.map(|b| b.to_string()), Some(h.clone()))?;
            }
            let txt = |x: Option<Betrag>| x.map_or("-".to_string(), |b| b.normalize().to_string());
            let teile: Vec<String> = z
                .abschnitte
                .iter()
                .map(|a| {
                    format!(
                        "{} {} {}",
                        a.tage,
                        txt(a.satz),
                        a.betrag.map_or("-".into(), |b| b.to_string())
                    )
                })
                .collect();
            gleich(
                (teile, z.betrag.map_or("-".into(), |b| b.to_string())),
                (e.abschnitte, e.betrag),
            )
        }
        "beschreibung" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct G {
                bezeichnung: String,
            }
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct E {
                vage: bool,
            }
            let g: G = gegeben(f)?;
            let e: E = erwartet(f)?;
            gleich(rechnung::beschreibung_vage(&g.bezeichnung), e.vage)
        }
        "frist14a" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct G {
                leistung: NaiveDate,
                rechnungsdatum: NaiveDate,
            }
            #[derive(Deserialize, PartialEq, Debug)]
            #[serde(deny_unknown_fields)]
            struct E {
                spaetestens: NaiveDate,
                verspaetet: bool,
            }
            let g: G = gegeben(f)?;
            let s = rechnung::frist_14a(g.leistung);
            gleich(
                E {
                    spaetestens: s,
                    verspaetet: g.rechnungsdatum > s,
                },
                erwartet(f)?,
            )
        }
        "teilleistung" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct G {
                von: NaiveDate,
                bis: NaiveDate,
                netto: Betrag,
            }
            #[derive(Deserialize, PartialEq, Debug)]
            #[serde(deny_unknown_fields)]
            struct E {
                #[serde(default)]
                teile: Vec<(NaiveDate, Betrag)>,
                #[serde(default)]
                abgelehnt: bool,
            }
            let g: G = gegeben(f)?;
            let ist = match rechnung::teilleistungen(g.von, g.bis, g.netto) {
                Ok(teile) => E {
                    teile,
                    abgelehnt: false,
                },
                Err(_) => E {
                    teile: vec![],
                    abgelehnt: true,
                },
            };
            gleich(ist, erwartet(f)?)
        }
        "erechnung" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct G {
                syntax: String,
                datei: String,
                beleg: erechnung::Beleg,
                /// A mutation: (from, to) replaced once in the written file.
                #[serde(default)]
                ersetze: Option<(String, String)>,
            }
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct E {
                #[serde(default)]
                geschrieben: bool,
                #[serde(default)]
                abgelehnt: Option<String>,
            }
            // The case file keeps the German keys; the API's Absender is English (ADR 0048).
            let mut v = f.gegeben.clone();
            if let Some(a) = v
                .get_mut("beleg")
                .and_then(|b| b.get_mut("absender"))
                .and_then(|a| a.as_table_mut())
            {
                for (de, en) in [
                    ("strasse", "street"),
                    ("plz", "postal_code"),
                    ("ort", "city"),
                    ("telefon", "phone"),
                ] {
                    if let Some(x) = a.remove(de) {
                        a.insert(en.into(), x);
                    }
                }
            }
            let g: G = v.try_into().map_err(|e| format!("gegeben: {e}"))?;
            let e: E = erwartet(f)?;
            if g.syntax == "zugferd_pdf" {
                // The PDF/A-3 with the XML embedded; its notes as the Rechnung prints them.
                let h: Vec<rechnung::RechnungHinweis> = vec![];
                let (pdf, _) = rechnung::zugferd(&g.beleg, &formate(r), &h, None, None).map_err(|x| x.message)?;
                golden_datei(&g.datei, &pdf)?;
                zurueckgelesen(decuma_buchhaltung::erechnung_lesen::pdf(&pdf), &g.beleg)?;
                return Ok(Gedeckt::new());
            }
            let syntax = match g.syntax.as_str() {
                "xrechnung_ubl" => erechnung::Syntax::XrechnungUbl,
                "xrechnung_cii" => erechnung::Syntax::XrechnungCii,
                _ => erechnung::Syntax::Zugferd,
            };
            match (erechnung::schreiben(&g.beleg, &formate(r), syntax), e.abgelehnt) {
                (Ok(mut x), None) if e.geschrieben => {
                    if let Some((von, zu)) = &g.ersetze {
                        if !x.contains(von.as_str()) {
                            return Err(format!("mutation: {von:?} not in the file"));
                        }
                        x = x.replacen(von.as_str(), zu, 1);
                    } else {
                        zurueckgelesen(decuma_buchhaltung::erechnung_lesen::xml(&x), &g.beleg)?;
                    }
                    golden_datei(&g.datei, x.as_bytes())?;
                    Ok(Gedeckt::new())
                }
                (Err(x), Some(t)) if x.message_de.as_deref().unwrap_or_default().contains(t.as_str()) => {
                    Ok(Gedeckt::new())
                }
                (ist, _) => Err(format!("writer: {:?}", ist.map(|_| "written").map_err(|x| x.message))),
            }
        }
        "e_rechnung" if f.id.contains(".format_") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct G {
                sitz: decuma_buchhaltung::partner::Sitz,
                kundenart: decuma_buchhaltung::partner::Kundenart,
                kleinunternehmer: bool,
                #[serde(default)]
                leitweg_id: bool,
                #[serde(default)]
                wunsch: Option<decuma_buchhaltung::partner::EFormat>,
            }
            #[derive(Deserialize)]
            struct E {
                format: decuma_buchhaltung::partner::EFormat,
            }
            let g: G = gegeben(f)?;
            let e: E = erwartet(f)?;
            gleich(
                rechnung::e_format(g.wunsch, g.leitweg_id, g.sitz, Some(g.kundenart), g.kleinunternehmer),
                e.format,
            )
        }
        "e_rechnung" if f.id.contains(".nur_pdf_") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct G {
                leistung: NaiveDate,
                uebermittelt: NaiveDate,
                #[serde(default)]
                vorjahr: Option<Betrag>,
                zustimmung: bool,
            }
            #[derive(Deserialize, PartialEq, Debug)]
            #[serde(deny_unknown_fields)]
            struct E {
                erlaubt: bool,
                #[serde(default)]
                naechster_schritt: Option<String>,
            }
            let g: G = gegeben(f)?;
            let lage = rechnung::e_rechnung_lage(&uebergang(r), g.leistung, g.uebermittelt, true);
            let ist = match rechnung::pdf_pruefen(&uebergang(r), &lage, g.vorjahr, g.zustimmung) {
                Ok(()) => E {
                    erlaubt: true,
                    naechster_schritt: None,
                },
                Err(x) => E {
                    erlaubt: false,
                    naechster_schritt: x.next_step_de,
                },
            };
            gleich(ist, erwartet(f)?)
        }
        "e_rechnung" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct G {
                leistung: NaiveDate,
                uebermittelt: NaiveDate,
                elektronisch: bool,
            }
            #[derive(Deserialize)]
            struct E {
                lage: String,
            }
            let g: G = gegeben(f)?;
            let e: E = erwartet(f)?;
            gleich(
                rechnung::e_rechnung_lage(&uebergang(r), g.leistung, g.uebermittelt, g.elektronisch).code(),
                e.lage.as_str(),
            )
        }
        "storno" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct G {
                grund: rechnung::Grund,
                korrektur: bool,
                #[serde(default)]
                datum: Option<NaiveDate>,
            }
            #[derive(Deserialize, PartialEq, Debug)]
            #[serde(deny_unknown_fields)]
            struct E {
                #[serde(default)]
                wirkung: Option<String>,
                #[serde(default)]
                tag: Option<NaiveDate>,
                #[serde(default)]
                abgelehnt: Option<String>,
            }
            let g: G = gegeben(f)?;
            let ist = match rechnung::storno_wirkung(&g.grund, g.korrektur, g.datum) {
                Ok(rechnung::StornoWirkung::AmTag(t)) => E {
                    wirkung: Some("am_tag".into()),
                    tag: Some(t),
                    abgelehnt: None,
                },
                Ok(rechnung::StornoWirkung::Ursprung) => E {
                    wirkung: Some("ursprung".into()),
                    tag: None,
                    abgelehnt: None,
                },
                Ok(rechnung::StornoWirkung::KeineBuchung) => E {
                    wirkung: Some("keine_buchung".into()),
                    tag: None,
                    abgelehnt: None,
                },
                Err(x) => E {
                    wirkung: None,
                    tag: None,
                    abgelehnt: Some(serde_json::to_value(x.code).unwrap().as_str().unwrap().to_string()),
                },
            };
            gleich(ist, erwartet(f)?)
        }
        "ustidnr" if f.id.contains(".format_") => {
            #[derive(Deserialize)]
            struct G {
                nummer: String,
            }
            #[derive(Deserialize)]
            struct E {
                format_gueltig: bool,
            }
            let g: G = gegeben(f)?;
            let e: E = erwartet(f)?;
            gleich(partner::format_gueltig(&g.nummer, &ustid_formate(r)), e.format_gueltig)
        }
        "ustidnr" => {
            #[derive(Deserialize)]
            struct G {
                antwort: serde_json::Value,
            }
            #[derive(Deserialize)]
            struct E {
                ergebnis: String,
                abweichend: Vec<String>,
            }
            let g: G = gegeben(f)?;
            let e: E = erwartet(f)?;
            let (ergebnis, _, abgleich) = partner::auswerten(&g.antwort);
            let ab: Vec<String> = abgleich.into_iter().filter(|(_, v)| v == "B").map(|(k, _)| k).collect();
            gleich((ergebnis.to_string(), ab), (e.ergebnis, e.abweichend))
        }
        "verzug" => {
            #[derive(Deserialize, PartialEq, Debug)]
            #[serde(deny_unknown_fields)]
            struct E {
                #[serde(default)]
                ab: Option<NaiveDate>,
                grund: String,
            }
            let g: mahnung::Verzugslage = gegeben(f)?;
            let ist = match mahnung::verzugsbeginn(&g, false) {
                Some((ab, grund)) => E {
                    ab: Some(ab),
                    grund: grund.into(),
                },
                None => E {
                    ab: None,
                    grund: "kein_verzug".into(),
                },
            };
            gleich(ist, erwartet(f)?)
        }
        t => Err(format!("unknown topic {t}")),
    }
}

/// Books 4: the reader of incoming E-Rechnungen reads every file of the writers (accepted by the
/// KoSIT validator and Mustang in the oracle run) back to its number, date and total.
fn zurueckgelesen(g: decuma_buchhaltung::erechnung_lesen::Gelesen, b: &erechnung::Beleg) -> Result<(), String> {
    use decuma_buchhaltung::erechnung_lesen::Gelesen;
    let Gelesen::ERechnung { felder: f, .. } = g else {
        return Err(format!("reader: {g:?}"));
    };
    let netto: decuma_core::Betrag = b.zeilen.iter().map(|z| z.menge * z.preis_netto).sum();
    let gelesen_netto: decuma_core::Betrag = f.zeilen.iter().filter_map(|z| z.netto.as_ref().map(|n| n.wert)).sum();
    let ist = (
        f.rechnungsnummer.map(|x| x.wert),
        f.belegdatum.map(|x| x.wert),
        f.leistungsdatum.map(|x| x.wert),
        gelesen_netto.round_dp(2),
    );
    let soll = (
        Some(b.nummer.clone()),
        Some(b.rechnungsdatum),
        b.leistungsdatum,
        netto.round_dp(2),
    );
    if ist == soll {
        Ok(())
    } else {
        Err(format!("read back {ist:?}, written {soll:?}"))
    }
}
