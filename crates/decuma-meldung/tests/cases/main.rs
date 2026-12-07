//! The domain test kit (ADR 0038, skill `.claude/skills/domain-tests`): every case file under
//! `tests/cases/<domain>/*.toml` run against the engine without a database, the invariants, the
//! coverage matrix of the rule data (`docs/testing/coverage.md`) and the golden files of the
//! format writers. One summary line per part; a failure prints the case id, its source and the diff.
//!
//! `cargo test -p decuma-meldung --test cases`; `UPDATE_SNAPSHOTS=1` rewrites the coverage matrix
//! and the golden files.

mod abdeckung;
mod ausgaben;
mod einnahmen;
mod fristen;
mod grenze;
mod invarianten;
mod jahresabschluss;
mod katalog;
mod katalog_bankformate;
mod katalog_datev;
mod katalog_feststellung;
mod katalog_fristen;
mod katalog_jahresabschluss;
mod katalog_jahreserklaerung;
mod katalog_lohn;
mod katalog_name;
mod katalog_rechnungen;
mod katalog_serie;
mod katalog_verwaltung;
mod kategorien;
mod regeln;
mod struktur;
mod ustva;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// One case of a case file (`[[fall]]`). The metadata are required: a case without its source is
/// not evidence.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fall {
    /// Stable, `<domain>.<topic>.<class>`; ported oracle cases keep their id.
    pub id: String,
    pub titel: String,
    /// The equivalence class, free text.
    #[serde(default)]
    pub klasse: Option<String>,
    /// kb document path and section, e.g. `umsatzsteuer/soll-und-istversteuerung.md#Anwendung`.
    pub quelle_kb: String,
    pub norm: String,
    pub norm_url: String,
    /// How the expected value follows from the norm when the kb gives no number.
    #[serde(default)]
    pub herleitung: Option<String>,
    /// berechnung (default) or format.
    #[serde(default)]
    pub art: Option<String>,
    /// Coverage items the case proves that are not visible in its given and expected values.
    #[serde(default)]
    pub deckt: Vec<String>,
    /// The engine disagrees with the source: the expectation stays, the case is reported and
    /// does not fail the run until it passes (then the marker must go).
    #[serde(default)]
    pub bekannt_abweichend: Option<String>,
    pub gegeben: toml::Value,
    #[serde(default)]
    pub erwartet: Option<toml::Value>,
    /// berechnet (default), nicht_berechenbar (a check blocks the Freigabe) or keine_meldung.
    #[serde(default)]
    pub erwartet_status: Option<String>,
    #[serde(default)]
    pub grund: Option<String>,
    #[serde(default)]
    pub erwartet_ablehnung: Option<Ablehnung>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ablehnung {
    /// The refusal code (validation, conflict, ...).
    pub code: String,
    /// A text the refusal (message or next step, either language) contains.
    #[serde(default)]
    pub enthaelt: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Datei {
    fall: Vec<Fall>,
}

/// What a passing case proves: the coverage items it touched.
pub type Gedeckt = BTreeSet<String>;

/// The built-in rule data, read once per run: every case reading it again cost minutes in a debug build.
pub fn eingebaut() -> &'static [decuma_regelwerk::Datei] {
    static E: std::sync::OnceLock<Vec<decuma_regelwerk::Datei>> = std::sync::OnceLock::new();
    E.get_or_init(decuma_regelwerk::eingebaut)
}

/// `decuma_regelwerk::inhalte` of the built-in rule data, once per run.
pub fn inhalte() -> &'static [(decuma_regelwerk::Art, String, chrono::NaiveDate, serde_json::Value)] {
    static I: std::sync::OnceLock<Vec<(decuma_regelwerk::Art, String, chrono::NaiveDate, serde_json::Value)>> =
        std::sync::OnceLock::new();
    I.get_or_init(|| decuma_regelwerk::inhalte(eingebaut()))
}

/// Every built-in rule file parsed as TOML, once per run (for header fields such as gueltig_bis).
pub fn tabellen() -> &'static [toml::Table] {
    static T: std::sync::OnceLock<Vec<toml::Table>> = std::sync::OnceLock::new();
    T.get_or_init(|| eingebaut().iter().map(|d| d.text.parse().unwrap()).collect())
}

pub fn wurzel() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn lesen<T: serde::de::DeserializeOwned>(v: &Option<toml::Value>) -> Result<T, String> {
    v.clone()
        .unwrap_or_else(|| toml::Value::Table(Default::default()))
        .try_into()
        .map_err(|e| format!("erwartet: {e}"))
}

pub fn erwartet<T: serde::de::DeserializeOwned>(f: &Fall) -> Result<T, String> {
    lesen(&f.erwartet)
}

pub fn gegeben<T: serde::de::DeserializeOwned>(f: &Fall) -> Result<T, String> {
    f.gegeben.clone().try_into().map_err(|e| format!("gegeben: {e}"))
}

/// A refusal against the expectation: the code and the text.
pub fn ablehnung_pruefen(f: &Fall, e: &decuma_commands::Error) -> Result<(), String> {
    let Some(a) = &f.erwartet_ablehnung else {
        return Err(format!("refused unexpectedly: {:?} {}", e.code, e.message));
    };
    let code = serde_json::to_value(e.code).unwrap();
    if code.as_str() != Some(a.code.as_str()) {
        return Err(format!("refusal code {code}, expected {}: {}", a.code, e.message));
    }
    if let Some(t) = &a.enthaelt {
        let alle = [
            Some(&e.message),
            e.message_de.as_ref(),
            e.next_step.as_ref(),
            e.next_step_de.as_ref(),
        ];
        if !alle.iter().flatten().any(|s| s.contains(t.as_str())) {
            return Err(format!("refusal without \"{t}\": {}", e.message));
        }
    }
    Ok(())
}

/// The verdicts a recorded disagreement may carry; each needs a reason, so none stays unexplained.
pub const URTEILE: [&str; 5] = [
    "fix_engine",
    "rueckfrage",
    "produktentscheidung",
    "nicht_gebaut",
    "nicht_vergleichbar",
];

pub fn urteile_pruefen<'a>(eintraege: impl Iterator<Item = (&'a str, &'a str, &'a str)>) -> Vec<String> {
    eintraege
        .filter(|(_, u, h)| !URTEILE.contains(u) || h.trim().is_empty())
        .map(|(id, u, _)| format!("{id}: a disagreement needs urteil (one of {URTEILE:?}, not \"{u}\") and herleitung"))
        .collect()
}

/// Compares a golden file of a format writer; `UPDATE_SNAPSHOTS=1` rewrites it.
pub fn golden(name: &str, inhalt: &str) -> Result<(), String> {
    golden_datei(&format!("tests/cases/golden/{name}"), inhalt)
}

/// A golden file anywhere in the repository (a fixture a format case hands to its oracle).
pub fn golden_datei(pfad: &str, inhalt: &str) -> Result<(), String> {
    let name = pfad;
    let p = wurzel().join(pfad);
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, inhalt).unwrap();
    }
    let alt = std::fs::read_to_string(&p).unwrap_or_default();
    if alt == inhalt {
        Ok(())
    } else {
        Err(format!(
            "golden file {name} differs (UPDATE_SNAPSHOTS=1 rewrites it):\n--- file\n{alt}\n--- now\n{inhalt}"
        ))
    }
}

/// A data set for the level-3 gate (scripts/test.sh level3, the official library without sending):
/// target/orakel/eric/<Datenart-form year>/<name>-<hash>.xml, written with DECUMA_ORAKEL=1 only.
pub fn eric_satz(datenart: &str, name: &str, xml: &str) {
    if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
        return;
    }
    let dir = wurzel().join("target/orakel/eric").join(datenart);
    std::fs::create_dir_all(&dir).unwrap();
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(xml.as_bytes()));
    std::fs::write(dir.join(format!("{name}-{}.xml", &hash[..8])), xml).unwrap();
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FormatGegeben {
    format: String,
    /// The record as an ordered list of (field, value).
    #[serde(default)]
    werte: Vec<(String, String)>,
    /// A file of the repository, for an external validator.
    #[serde(default)]
    datei: Option<String>,
}

/// Formats checked by a local oracle script of `scripts/orakel/`, with that script.
const ORAKEL_FORMATE: [(&str, &str); 6] = [
    ("xrechnung", "e-rechnung-pruefen.sh"),
    ("zugferd", "e-rechnung-pruefen.sh"),
    ("e-bilanz", "ebilanz-pruefen.sh"),
    // The Fragebogen zur steuerlichen Erfassung (ElsterFSE KapG, EUn): files of its writer (#198).
    ("elsterfse", "elsterfse-pruefen.sh"),
    // ELSTER data sets of the UStVA and the envelope of the E-Bilanz (#205).
    ("ustva-xml", "elster-pruefen.sh"),
    ("e-bilanz-huelle", "elster-pruefen.sh"),
];

fn orakel_skript(format: &str) -> Option<&'static str> {
    ORAKEL_FORMATE.iter().find(|(f, _)| *f == format).map(|(_, s)| *s)
}

/// Verdicts the oracle scripts reused from their cache and files they validated, from their
/// `cache: N cached, M validated` lines; printed as one summary line so a cached run shows as one.
static ORACLE_CACHE: [std::sync::atomic::AtomicUsize; 2] = [
    std::sync::atomic::AtomicUsize::new(0),
    std::sync::atomic::AtomicUsize::new(0),
];

pub(crate) fn oracle_cache_count(out: &str) {
    for l in out.lines().filter_map(|l| l.strip_prefix("cache: ")) {
        let n: Vec<usize> = l
            .split(|c: char| !c.is_ascii_digit())
            .filter_map(|x| x.parse().ok())
            .collect();
        if let [cached, validated] = n[..] {
            ORACLE_CACHE[0].fetch_add(cached, std::sync::atomic::Ordering::Relaxed);
            ORACLE_CACHE[1].fetch_add(validated, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// Prints the stage-3 lines of an ELSTER oracle: its summary (a stage it could not run without a
/// Hersteller-ID is skipped, never green) and what ERiC sees differently from our own stages.
pub(crate) fn stufe3_zeilen(text: &str) {
    for l in text.lines().filter(|l| l.starts_with("stage ")) {
        println!("{l}");
    }
}

/// The verdict line of the oracle script per file: every file of every format case, one call per
/// script (the first file costs the JVM or Arelle start). Runs only with DECUMA_ORAKEL=1.
fn orakel_urteil(datei: &str) -> Option<String> {
    orakel_text()?
        .lines()
        .find(|l| l.strip_prefix("OK ") == Some(datei) || l.starts_with(&format!("ABGELEHNT {datei}:")))
        .map(str::to_string)
}

/// The errors and warnings the validator reported for an accepted file (`MELDUNGEN <file>: <n>`).
fn orakel_meldungen(datei: &str) -> Option<i64> {
    orakel_text()?
        .lines()
        .find_map(|l| l.strip_prefix(&format!("MELDUNGEN {datei}: "))?.parse().ok())
}

/// The output of every oracle script on the files of the format cases, once per run.
fn orakel_text() -> Option<&'static str> {
    static TEXT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
            return None;
        }
        let mut dateien: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for e in walk(&wurzel().join("tests/cases")) {
            let Ok(d) = toml::from_str::<Datei>(&std::fs::read_to_string(&e).unwrap_or_default()) else {
                continue;
            };
            for f in d.fall.iter().filter(|f| f.art.as_deref() == Some("format")) {
                if let Ok(g) = gegeben::<FormatGegeben>(f)
                    && let Some(skript) = orakel_skript(&g.format)
                {
                    dateien.entry(skript).or_default().extend(g.datei);
                }
            }
        }
        let mut text = String::new();
        for (skript, d) in &dateien {
            if let Ok(out) = std::process::Command::new(wurzel().join("scripts/orakel").join(skript))
                .current_dir(wurzel())
                // The day date rules compare with (elster-pruefen.sh: no period in the future).
                .env("DECUMA_HEUTE", "2026-11-28")
                .args(d)
                .output()
            {
                text.push_str(&String::from_utf8_lossy(&out.stdout));
            }
        }
        oracle_cache_count(&text);
        stufe3_zeilen(&text);
        Some(text)
    })
    .as_deref()
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if p.extension().is_some_and(|x| x == "toml") {
            out.push(p);
        }
    }
    out
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FormatErwartet {
    /// Accepted; or rejected with this rule (`<rule>:<field>`).
    #[serde(default)]
    gueltig: bool,
    #[serde(default)]
    regel: Option<String>,
}

/// A validator of a format: Ok, or the violated rule.
type Pruefer = fn(&[(String, String)]) -> Result<(), String>;

/// A format case against its validator; None when no validator for the format is configured.
fn format_fall(f: &Fall) -> Option<Result<Gedeckt, String>> {
    let g: FormatGegeben = match gegeben(f) {
        Ok(g) => g,
        Err(e) => return Some(Err(e)),
    };
    let e: FormatErwartet = match erwartet(f) {
        Ok(e) => e,
        Err(x) => return Some(Err(x)),
    };
    let ist = if orakel_skript(&g.format).is_some() {
        let datei = g.datei.clone().unwrap_or_default();
        let urteil = orakel_urteil(&datei)?;
        match urteil.split_once(": ") {
            None => Ok(()),
            // A mutation names the rule it breaks; the validator may report more.
            Some((_, regeln)) => Err(match &e.regel {
                Some(r) if regeln.split(", ").any(|x| x == r) => r.clone(),
                _ => regeln.to_string(),
            }),
        }
    } else {
        let pruefer: Pruefer = match g.format.as_str() {
            "ustva-werte" => struktur::pruefen,
            _ => return None,
        };
        pruefer(&g.werte)
    };
    Some(match (ist, e.gueltig, e.regel) {
        (Ok(()), true, None) if g.format == "ustva-werte" => Ok(Gedeckt::from(["format.ustva-werte".to_string()])),
        (Ok(()), true, None) => Ok(Gedeckt::new()),
        (Err(r), false, Some(s)) if r == s => Ok(Gedeckt::new()),
        (ist, _, regel) => Err(format!(
            "validator: {ist:?}, expected {}",
            regel.unwrap_or("accepted".into())
        )),
    })
}

/// The ELSTER oracle (scripts/orakel/elster-pruefen.sh) on the official samples and their changes
/// (tests/fixtures/elster/fixtures.toml), so an oracle that accepts or rejects everything fails here.
/// With DECUMA_ORAKEL=1 only; without its cache it is printed as skipped. Returns the failed fixtures.
fn elster_fixtures(fehler: &mut Vec<String>) -> usize {
    if std::env::var("DECUMA_ORAKEL").as_deref() != Ok("1") {
        return 0;
    }
    let out = std::process::Command::new(wurzel().join("scripts/orakel/elster-pruefen.sh"))
        .current_dir(wurzel())
        .args(["--fixtures", "tests/fixtures/elster/fixtures.toml"])
        .output();
    let Some(out) = out.ok().filter(|o| o.status.code() != Some(2)) else {
        println!("elster fixtures: 1 skipped (oracle not configured)");
        return 0;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let n = fehler.len();
    fehler.extend(
        text.lines()
            .filter(|l| l.starts_with("FAIL "))
            .map(|l| format!("elster fixture {l}")),
    );
    for l in text
        .lines()
        .filter(|l| l.starts_with("elster fixtures:") || l.starts_with("not interpreted"))
    {
        println!("{l}");
    }
    stufe3_zeilen(&text);
    if !text.contains("elster fixtures:") {
        fehler.push(format!("elster fixtures: no summary line ({})", text.trim()));
    }
    fehler.len() - n
}

type Runner = fn(&Fall, &regeln::Regeln) -> Result<Gedeckt, String>;

// einnahmen first: its writer cases produce the files the oracle checks (target/orakel/).
const DOMAENEN: [(&str, Runner); 7] = [
    ("einnahmen", einnahmen::fall),
    ("ausgaben", ausgaben::fall),
    ("lohn", katalog_lohn::eigener_fall),
    ("ustva", ustva::fall),
    ("fristen", fristen::fall),
    ("kleinunternehmer", grenze::fall),
    ("jahresabschluss", jahresabschluss::fall),
];

fn main() {
    let r = regeln::Regeln::laden();
    // The records of an earlier run are not those of this one.
    let _ = std::fs::remove_dir_all(wurzel().join("target/orakel/eric"));
    let mut fehler: Vec<String> = Vec::new();
    let mut je_domaene: Vec<String> = Vec::new();
    let mut abweichend: Vec<String> = Vec::new();
    let mut gedeckt: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let (mut bestanden, mut durchgefallen, mut formate) = (0usize, 0usize, Vec::<String>::new());
    let mut ids = BTreeSet::new();
    let mut format_geprueft = 0usize;
    for (domaene, lauf) in DOMAENEN {
        let dir = wurzel().join("tests/cases").join(domaene);
        let mut dateien: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .collect();
        dateien.sort();
        let mut n = 0;
        let mut gegeben_gesehen: BTreeMap<String, String> = BTreeMap::new();
        for pfad in dateien {
            let text = std::fs::read_to_string(&pfad).unwrap();
            let datei: Datei = match toml::from_str(&text) {
                Ok(d) => d,
                Err(e) => {
                    durchgefallen += 1;
                    fehler.push(format!("{}: {e}", pfad.display()));
                    continue;
                }
            };
            for f in datei.fall {
                n += 1;
                let quelle = format!("{} | {} ({})", f.quelle_kb, f.norm, f.norm_url);
                let mut pruefung = || -> Result<Gedeckt, String> {
                    if !ids.insert(f.id.clone()) {
                        return Err("duplicate id".into());
                    }
                    if !f.id.starts_with(&format!("{domaene}.")) {
                        return Err(format!("the id must start with {domaene}."));
                    }
                    if f.quelle_kb.trim().is_empty() || f.norm.trim().is_empty() || !f.norm_url.starts_with("https://")
                    {
                        return Err("quelle_kb, norm and norm_url (https) are required".into());
                    }
                    // Two cases with the same given are one case.
                    let schluessel = serde_json::to_string(&f.gegeben).unwrap();
                    if let Some(andere) = gegeben_gesehen.insert(schluessel, f.id.clone()) {
                        return Err(format!("same given as {andere}"));
                    }
                    if f.art.as_deref() == Some("format") {
                        return match format_fall(&f) {
                            Some(r) => {
                                format_geprueft += 1;
                                r
                            }
                            None => {
                                formate.push(f.id.clone());
                                Ok(Gedeckt::new())
                            }
                        };
                    }
                    lauf(&f, &r)
                };
                let ergebnis = pruefung();
                if formate.last() == Some(&f.id) {
                    continue;
                }
                match (ergebnis, &f.bekannt_abweichend) {
                    (Ok(items), None) => {
                        bestanden += 1;
                        for i in items.into_iter().chain(f.deckt.iter().cloned()) {
                            gedeckt.entry(i).or_default().push(f.id.clone());
                        }
                    }
                    (Err(diff), Some(grund)) => {
                        abweichend.push(format!("{} ({grund}; engine: {diff})", f.id));
                    }
                    (Ok(_), Some(_)) => {
                        durchgefallen += 1;
                        fehler.push(format!("{} [{quelle}]: passes now; remove bekannt_abweichend", f.id));
                    }
                    (Err(diff), None) => {
                        durchgefallen += 1;
                        fehler.push(format!("{} [{quelle}]:\n  {}", f.id, diff.replace('\n', "\n  ")));
                    }
                }
            }
        }
        je_domaene.push(format!("{domaene}: {n}"));
    }
    let mut kat = katalog::alle(&r);
    bestanden += kat.bestanden;
    durchgefallen += kat.fehler.len();
    fehler.extend(kat.fehler.iter().cloned());
    let (kn, kok, kf, kabw) = kategorien::alle(&r);
    kat.abweichend.extend(kabw);
    bestanden += kok;
    durchgefallen += kf.len();
    fehler.extend(kf);
    let (nn, nok, nf) = katalog_name::alle(&r);
    bestanden += nok;
    durchgefallen += nf.len();
    fehler.extend(nf);
    je_domaene.push(format!("katalog: {}, kategorien: {kn}, datensatz-name: {nn}", kat.n));
    for (i, f) in kat.gedeckt {
        gedeckt.entry(i).or_default().extend(f);
    }
    let weitere: Vec<(&str, katalog_fristen::Ergebnis)> = [
        "katalog-fristen",
        "katalog-offene-posten",
        "katalog-lohn",
        "katalog-rechnungen",
        "katalog-jahresabschluss",
        "katalog-verwaltung",
        "katalog-einkommensteuer-bescheid",
        "katalog-bankformate",
        "katalog-datev-format",
    ]
    .into_iter()
    .map(|d| (d, katalog_fristen::alle(&r, d)))
    .collect();
    for (_, k) in &weitere {
        for (i, f) in &k.gedeckt {
            gedeckt.entry(i.clone()).or_default().extend(f.iter().cloned());
        }
    }
    for (d, k) in &weitere {
        bestanden += k.bestanden;
        durchgefallen += k.fehler.len();
        fehler.extend(k.fehler.iter().cloned());
        je_domaene.push(format!("{d}: {}", k.n));
    }
    durchgefallen += elster_fixtures(&mut fehler);
    // The Einkommensteuererklärungen of the kb examples, for the level-3 gate.
    let est = std::fs::read_to_string(wurzel().join("tests/fixtures/elster/est-2025-staende.json")).unwrap();
    for (name, stand) in decuma_meldung::elster_est::beispiele(&est) {
        match decuma_meldung::elster_est::est(&stand, decuma_ports::eric::Mode::Test) {
            Ok(d) => eric_satz("ESt-2025", &name, &d.xml),
            Err(e) => {
                durchgefallen += 1;
                fehler.push(format!("{name}: {e}"));
            }
        }
    }
    for e in &fehler {
        println!("FAILED {e}");
    }
    println!(
        "domain cases: {bestanden} passed, {durchgefallen} failed, {} known deviations ({})",
        abweichend.len()
            + kat.abweichend.len()
            + weitere
                .iter()
                .map(|(_, k)| k.abweichend.len() + k.nicht_abbildbar)
                .sum::<usize>(),
        je_domaene.join(", ")
    );
    if !abweichend.is_empty() {
        println!("known deviations: {} ({})", abweichend.len(), abweichend.join("; "));
    }
    println!(
        "format cases: {} checked (validators: ustva-werte, level 1; e-rechnung, e-bilanz and elster with DECUMA_ORAKEL=1), {} skipped (validator not configured){}",
        format_geprueft,
        formate.len(),
        if formate.is_empty() {
            String::new()
        } else {
            format!(": {}", formate.join(", "))
        }
    );
    if std::env::var("DECUMA_ORAKEL").as_deref() == Ok("1") {
        println!(
            "oracle cache: {} verdicts cached, {} files validated (DECUMA_ORAKEL_FRISCH=1 validates all)",
            ORACLE_CACHE[0].load(std::sync::atomic::Ordering::Relaxed),
            ORACLE_CACHE[1].load(std::sync::atomic::Ordering::Relaxed)
        );
    }
    println!(
        "oracle cases: {} ported, {} pass, {} disagree ({})",
        kat.n + kn,
        kat.bestanden + kok,
        kat.abweichend.len(),
        kat.abweichend.join(", ")
    );
    println!(
        "rounding variants: {} runs under the other parameter settings, {} pass",
        kat.varianten.0, kat.varianten.1
    );
    for (d, k) in &weitere {
        println!(
            "oracle cases ({d}): {} ported, {} pass, {} disagree, of them {} without a rule or input in the product (others: {}){}",
            k.n,
            k.bestanden,
            k.abweichend.len() + k.nicht_abbildbar,
            k.nicht_abbildbar,
            k.abweichend.join(", "),
            if k.uebersprungen > 0 {
                format!(", {} skipped (oracle not configured)", k.uebersprungen)
            } else {
                String::new()
            }
        );
    }
    let (inv_ok, inv_fehler) = invarianten::alle(&r);
    for e in &inv_fehler {
        println!("FAILED invariant {e}");
    }
    println!("invariants: {inv_ok} passed, {} failed", inv_fehler.len());
    let (zeile, abd_fehler) = abdeckung::matrix(&r, &gedeckt);
    for e in &abd_fehler {
        println!("FAILED coverage {e}");
    }
    println!("{zeile}");
    if durchgefallen + inv_fehler.len() + abd_fehler.len() > 0 {
        std::process::exit(1);
    }
}
