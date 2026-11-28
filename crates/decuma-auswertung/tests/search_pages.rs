//! The navigation cases of the search (tests/cases/search/pages.toml) against the register of
//! Seiten und Funktionen, without a database; and the register against the route table.

use decuma_auswertung::seiten;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fall {
    id: String,
    klasse: String,
    text: String,
    #[serde(default)]
    hat: Option<Vec<String>>,
    #[serde(default)]
    erste: Option<String>,
    #[serde(default)]
    zweite: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    keine: bool,
}

#[derive(Deserialize)]
struct Datei {
    fall: Vec<Fall>,
}

const WURZEL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

#[test]
fn navigation_cases() {
    let d: Datei =
        toml::from_str(&std::fs::read_to_string(format!("{WURZEL}/tests/cases/search/pages.toml")).unwrap()).unwrap();
    let mut fehler = vec![];
    for f in &d.fall {
        let r = seiten::suchen(&f.text, |n| f.hat.as_ref().is_none_or(|h| h.iter().any(|x| x == n)));
        let href = |i: usize| r.get(i).map(|x| x.1.href.as_str());
        let ok = if f.keine {
            r.is_empty()
        } else {
            href(0) == f.erste.as_deref()
                && (f.zweite.is_none() || href(1) == f.zweite.as_deref())
                && (f.command.is_none() || r[0].1.command == f.command)
        };
        if !ok {
            fehler.push(format!(
                "{} ({}): {:?} gave {:?}",
                f.id,
                f.klasse,
                f.text,
                r.iter().take(3).map(|x| &x.1.href).collect::<Vec<_>>()
            ));
        }
    }
    println!(
        "search page cases: {} passed, {} failed",
        d.fall.len() - fehler.len(),
        fehler.len()
    );
    assert!(fehler.is_empty(), "{}", fehler.join("\n"));
}

/// Every page of the register is a route of the app (a `:x` segment matches one segment).
#[test]
fn register_names_routes_of_the_app() {
    let routes = std::fs::read_to_string(format!("{WURZEL}/app/src/lib/routes.ts")).unwrap();
    let routes: Vec<Vec<&str>> = routes
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("'/")?
                .split_once('\'')
                .map(|(r, _)| r.split('/').collect())
        })
        .collect();
    for s in seiten::REGISTER.iter() {
        let teile: Vec<&str> = s.href.trim_start_matches("#/").split('/').collect();
        assert!(
            routes
                .iter()
                .any(|r| r.len() == teile.len() && r.iter().zip(&teile).all(|(a, b)| a.starts_with(':') || a == b)),
            "{} is no route of app/src/lib/routes.ts",
            s.href
        );
    }
}
