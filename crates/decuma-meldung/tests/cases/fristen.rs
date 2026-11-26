//! Runner of the domain `fristen`: the Frist of a Meldezeitraum (or the shift of one day) from the
//! Fristen rule data, the holiday data of a Land and the clock given by the case.

use chrono::NaiveDate;
use decuma_commands::Sprache;
use decuma_mandant::fristen::{self, Land};
use serde::Deserialize;

use crate::regeln::Regeln;
use crate::{Fall, Gedeckt};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Gegeben {
    /// `2026-03` or `2026-Q3`; or `fristende` for the shift of one day alone.
    #[serde(default)]
    #[serde(rename = "period")]
    zeitraum: Option<String>,
    #[serde(default)]
    fristende: Option<NaiveDate>,
    /// The Land of the Finanzamt; `alle` runs the case for every Land; absent: none known.
    #[serde(default)]
    land: Option<String>,
    #[serde(default)]
    dauerfristverlaengerung: bool,
    #[serde(default)]
    #[serde(rename = "today")]
    heute: Option<NaiveDate>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Erwartet {
    #[serde(default)]
    abgabe_bis: Option<NaiveDate>,
    #[serde(default)]
    #[serde(rename = "payment_until")]
    zahlung_bis: Option<NaiveDate>,
    /// For `fristende`: the day it moves to.
    #[serde(default)]
    tag: Option<NaiveDate>,
    /// The reasons of the days moved past: sonnabend, sonntag, feiertag.
    #[serde(default)]
    verschoben: Option<Vec<String>>,
    /// The holidays moved past, by name.
    #[serde(default)]
    feiertage: Option<Vec<String>>,
    /// landesfeiertage or ohne_feiertagspruefung.
    #[serde(default)]
    feiertagspruefung: Option<String>,
    /// offen, heute or abgelaufen.
    #[serde(default)]
    lage: Option<String>,
    #[serde(default)]
    tage: Option<i64>,
    /// The consequence is shown (today or passed).
    #[serde(default)]
    folge: Option<bool>,
}

fn laender(r: &Regeln, land: &Option<String>) -> Result<Vec<Option<Land>>, String> {
    let lies = |s: &str| {
        serde_json::from_value::<Land>(serde_json::Value::String(s.into())).map_err(|e| format!("land {s}: {e}"))
    };
    Ok(match land.as_deref() {
        None => vec![None],
        Some("alle") => r
            .kalender
            .eintraege
            .iter()
            .filter(|e| e.schluessel != "bund")
            .map(|e| lies(&e.schluessel).map(Some))
            .collect::<Result<_, _>>()?,
        Some(l) => vec![Some(lies(l)?)],
    })
}

fn code<T: serde::Serialize>(v: T) -> String {
    serde_json::to_value(v)
        .unwrap()
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn pruefe<T: PartialEq + std::fmt::Debug>(diff: &mut Vec<String>, name: &str, ist: T, soll: Option<T>) {
    if let Some(s) = soll
        && s != ist
    {
        diff.push(format!("{name}: got {ist:?}, expected {s:?}"));
    }
}

pub fn fall(f: &Fall, r: &Regeln) -> Result<Gedeckt, String> {
    let g: Gegeben = crate::gegeben(f)?;
    let e: Erwartet = crate::erwartet(f)?;
    let mut gedeckt = Gedeckt::new();
    let mut diff = vec![];
    for land in laender(r, &g.land)? {
        let kal = land.map(|l| (&r.kalender, l));
        let (verschoben, tag) = if let Some(t) = g.fristende {
            let (tag, v) = fristen::verschieben(t, kal);
            pruefe(&mut diff, "tag", tag, e.tag);
            (v, tag)
        } else {
            let kennung = g.zeitraum.as_deref().ok_or("zeitraum or fristende")?;
            let z = crate::ustva::zeitraum(kennung)?;
            let heute = g.heute.ok_or("heute: the clock is an input")?;
            let fr = fristen::berechnen(
                fristen::UMSATZSTEUER_VORANMELDUNG,
                z,
                &r.frist,
                std::slice::from_ref(&r.kalender),
                land,
                g.dauerfristverlaengerung,
                heute,
                Sprache::De,
            )
            .map_err(|e| e.message)?;
            pruefe(&mut diff, "abgabe_bis", fr.abgabe_bis, e.abgabe_bis);
            pruefe(&mut diff, "zahlung_bis", fr.zahlung_bis, e.zahlung_bis.map(Some));
            pruefe(
                &mut diff,
                "feiertagspruefung",
                code(fr.feiertagspruefung),
                e.feiertagspruefung.clone(),
            );
            pruefe(&mut diff, "lage", code(fr.lage), e.lage.clone());
            pruefe(&mut diff, "tage", fr.tage, e.tage);
            pruefe(&mut diff, "folge", fr.folge.is_some(), e.folge);
            gedeckt.extend(["frist.abgabe".to_string(), "frist.zahlung".to_string()]);
            if g.dauerfristverlaengerung {
                gedeckt.insert("frist.dauerfristverlaengerung".into());
            }
            match fr.lage {
                fristen::Lage::Heute => gedeckt.insert("frist.folge_heute".into()),
                fristen::Lage::Abgelaufen => gedeckt.insert("frist.folge_abgelaufen".into()),
                fristen::Lage::Offen | fristen::Lage::Erledigt => false,
            };
            if fr.folge_ohne_zahllast.is_some() {
                gedeckt.insert(format!("frist.folge_{}_ohne_zahllast", code(fr.lage)));
            }
            (fr.verschoben, fr.abgabe_bis)
        };
        let gruende: Vec<String> = verschoben.iter().map(|v| v.grund.clone()).collect();
        let namen: Vec<String> = verschoben.iter().filter_map(|v| v.feiertag.clone()).collect();
        pruefe(&mut diff, "verschoben", gruende.clone(), e.verschoben.clone());
        pruefe(&mut diff, "feiertage", namen.clone(), e.feiertage.clone());
        if !gruende.is_empty() {
            gedeckt.insert("frist.verschiebung".into());
        }
        if let Some(l) = land {
            gedeckt.insert(format!("feiertage.{}", code(l)));
            // A holiday of the Bund moved the day.
            let bund = r.kalender.eintraege.iter().find(|x| x.schluessel == "bund");
            if bund.is_some_and(|b| b.tage.iter().any(|t| namen.contains(&t.name))) {
                gedeckt.insert("feiertage.bund".into());
            }
        }
        if !diff.is_empty() {
            return Err(format!("land {land:?}, day {tag}:\n{}", diff.join("\n")));
        }
    }
    Ok(gedeckt)
}
