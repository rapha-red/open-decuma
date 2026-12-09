//! Regelwerk loader: versioned rule data (Kontenrahmen, Steuerschlüssel, Kategorien,
//! Formulardefinitionen, Fristen, Grenzen) from TOML files, one file per rule-set version, each with its primary source.
//! The files of the build (`regelwerk/` at the repository root) are embedded in the binary and
//! loaded into the global table `regelwerk_version` at start-up. A loaded version never changes;
//! a correction is a new version. Format and choices: `regelwerk/README.md`, ADR 0019.

use std::collections::BTreeMap;

use anyhow::{Context, bail};
use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::{Code, Command, Ctx, Entry, Error, Kind, Scope, entry};
use include_dir::{Dir, include_dir};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

static EINGEBAUT: Dir = include_dir!("$CARGO_MANIFEST_DIR/../../regelwerk");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RegelwerkArt")]
#[serde(rename_all = "snake_case")]
pub enum Art {
    Kontenrahmen,
    Steuerschluessel,
    Kategorie,
    Formulardefinition,
    Frist,
    Grenze,
    Gliederung,
    Bwa,
    // Internal: Lohn 1, ADR 0040
    /// Year values, open points and parameters of payroll.
    Lohn,
    // Internal: Basiszinssatz, Books 3
    /// Interest rates with their valid-from days (Basiszinssatz).
    Zins,
    // Internal: Books 3
    /// Versions and identifiers of the e-invoice formats.
    ERechnung,
    // Internal: Books 3
    /// Formats of the USt-IdNr. per member state.
    Ustid,
    Einkommensteuer,
    // Internal: Books 4
    /// BMF monthly exchange rates for the Umsatzsteuer.
    Kurs,
    // Internal: Work 1b; ADR 0041
    /// In which Meldezeitraum the Storno of a wrongly posted Buchung takes effect: its presence
    /// lets a Rücknahme include transmitted periods.
    Storno,
    // Internal: Year-end 1
    /// The year-end: Fristen and parameters of the Jahresabschluss, income tax rates of the
    /// Steuerrückstellungen, size classes, useful lives.
    Abschluss,
    // Internal: Verwaltung 1, #134
    /// Rates, limits and day rules of the Verwaltung: payments and surcharges, distributions,
    /// disclosure, further duties.
    Verwaltung,
    // Internal: Migration 1, ADR 0035
    /// The BU-Schlüssel and accounts with automatic tax function of the DATEV-Format per year, with
    /// the own Steuerschlüssel of each.
    Datev,
}

impl Art {
    pub fn as_str(self) -> &'static str {
        match self {
            Art::Kontenrahmen => "kontenrahmen",
            Art::Steuerschluessel => "steuerschluessel",
            Art::Kategorie => "kategorie",
            Art::Formulardefinition => "formulardefinition",
            Art::Frist => "frist",
            Art::Grenze => "grenze",
            Art::Gliederung => "gliederung",
            Art::Bwa => "bwa",
            Art::Lohn => "lohn",
            Art::Zins => "zins",
            Art::ERechnung => "e_rechnung",
            Art::Ustid => "ustid",
            Art::Einkommensteuer => "einkommensteuer",
            Art::Kurs => "kurs",
            Art::Storno => "storno",
            Art::Abschluss => "abschluss",
            Art::Verwaltung => "verwaltung",
            Art::Datev => "datev",
        }
    }
}

impl TryFrom<String> for Art {
    type Error = serde_json::Error;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        serde_json::from_value(Value::String(s))
    }
}

/// Verifikationsstatus of a version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Verifikation {
    /// The primary source was checked against the content.
    pub quelle: bool,
    /// A second, independent derivation agrees.
    pub zweite_ableitung: bool,
    /// Golden tests cover the content.
    pub golden_tests: bool,
}

/// A rule file: its name (for messages) and its text.
pub struct Datei {
    pub name: String,
    pub text: String,
}

/// The rule files embedded in this build.
pub fn eingebaut() -> Vec<Datei> {
    EINGEBAUT
        .files()
        .filter(|f| f.path().extension().is_some_and(|e| e == "toml"))
        .map(|f| Datei {
            name: f.path().display().to_string(),
            text: f.contents_utf8().unwrap_or_default().to_string(),
        })
        .collect()
}

/// The `*.toml` files of a directory (not recursive).
// ponytail: flat directory; walk subdirectories when rule sets get their own folders.
pub fn verzeichnis(dir: &std::path::Path) -> anyhow::Result<Vec<Datei>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let path = e?.path();
        if path.extension().is_some_and(|e| e == "toml") {
            let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
            out.push(Datei {
                name: path.display().to_string(),
                text,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Kopf {
    art: Art,
    kennung: String,
    gueltig_ab: Option<toml::value::Datetime>,
    gueltig_bis: Option<toml::value::Datetime>,
    #[serde(default)]
    quelle: QuelleRoh,
    verifikation: Verifikation,
    #[serde(default)]
    eintrag: Vec<toml::Table>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct QuelleRoh {
    url: Option<String>,
    abgerufen_am: Option<toml::value::Datetime>,
}

struct Version {
    datei: String,
    art: Art,
    kennung: String,
    gueltig_ab: NaiveDate,
    gueltig_bis: Option<NaiveDate>,
    quelle_url: String,
    abgerufen_am: NaiveDate,
    verifikation: Verifikation,
    inhalt: Value,
    hash: Vec<u8>,
}

fn datum(d: &toml::value::Datetime) -> Option<NaiveDate> {
    d.to_string().parse().ok()
}

fn to_json(v: &toml::Value) -> Value {
    match v {
        toml::Value::String(s) => json!(s),
        toml::Value::Integer(i) => json!(i),
        toml::Value::Float(f) => json!(f),
        toml::Value::Boolean(b) => json!(b),
        toml::Value::Datetime(d) => json!(d.to_string()),
        toml::Value::Array(a) => a.iter().map(to_json).collect(),
        toml::Value::Table(t) => t.iter().map(|(k, v)| (k.clone(), to_json(v))).collect(),
    }
}

/// The notice every file of the E-Bilanz taxonomy package carries; the terms of XBRL Deutschland
/// e.V. ask every copy and every edited extract to keep it (kb legal/oeffentliche-daten-und-nutzungsrechte.md).
pub const XBRL_VERMERK: &str = "(c) XBRL Deutschland e.V. - see http://www.xbrl.de";

/// Parses one file; the findings name the file.
fn version(d: &Datei, out: &mut Vec<String>) -> Option<Version> {
    let n = &d.name;
    // Data taken from the E-Bilanz taxonomy carry its notice.
    if ["esteuer.de/download/taxonomie", "xbrl.de/taxonomies"]
        .iter()
        .any(|q| d.text.contains(q))
        && !d.text.contains(XBRL_VERMERK)
    {
        out.push(format!(
            "{n}: data from the XBRL taxonomy without the notice \"{XBRL_VERMERK}\""
        ));
        return None;
    }
    let kopf: Kopf = match toml::from_str(&d.text) {
        Ok(k) => k,
        Err(e) => {
            out.push(format!("{n}: {}", e.message()));
            return None;
        }
    };
    let before = out.len();
    let gueltig_ab = kopf.gueltig_ab.as_ref().and_then(datum);
    if gueltig_ab.is_none() {
        out.push(format!("{n}: no valid-from date (gueltig_ab)"));
    }
    let gueltig_bis = kopf.gueltig_bis.as_ref().map(datum);
    if gueltig_bis == Some(None) {
        out.push(format!("{n}: gueltig_bis is not a date"));
    }
    let gueltig_bis = gueltig_bis.flatten();
    if let (Some(ab), Some(bis)) = (gueltig_ab, gueltig_bis)
        && bis < ab
    {
        out.push(format!("{n}: gueltig_bis {bis} is before gueltig_ab {ab}"));
    }
    let quelle_url = kopf.quelle.url.clone().filter(|u| !u.trim().is_empty());
    let abgerufen_am = kopf.quelle.abgerufen_am.as_ref().and_then(datum);
    if quelle_url.is_none() {
        out.push(format!("{n}: no source URL ([quelle] url)"));
    }
    if abgerufen_am.is_none() {
        out.push(format!("{n}: no retrieval date ([quelle] abgerufen_am)"));
    }
    for (i, e) in kopf.eintrag.iter().enumerate() {
        let Some(schluessel) = e.get("schluessel").and_then(|s| s.as_str()) else {
            out.push(format!("{n}: entry {} has no schluessel", i + 1));
            continue;
        };
        // An entry's own source replaces the file's as a whole.
        let (url, am) = match e.get("quelle") {
            None => (quelle_url.clone(), abgerufen_am),
            Some(q) => match q.clone().try_into::<QuelleRoh>() {
                Ok(q) => (
                    q.url.filter(|u| !u.trim().is_empty()),
                    q.abgerufen_am.as_ref().and_then(datum),
                ),
                Err(err) => {
                    out.push(format!("{n}: entry {schluessel}: [eintrag.quelle]: {}", err.message()));
                    continue;
                }
            },
        };
        if url.is_none() {
            out.push(format!("{n}: entry {schluessel} has no source URL"));
        }
        if am.is_none() {
            out.push(format!("{n}: entry {schluessel} has no retrieval date"));
        }
    }
    if out.len() > before {
        return None;
    }
    let inhalt: Value = kopf
        .eintrag
        .iter()
        .map(|t| to_json(&toml::Value::Table(t.clone())))
        .collect();
    let mut v = Version {
        datei: n.clone(),
        art: kopf.art,
        kennung: kopf.kennung,
        gueltig_ab: gueltig_ab?,
        gueltig_bis,
        quelle_url: quelle_url?,
        abgerufen_am: abgerufen_am?,
        verifikation: kopf.verifikation,
        inhalt,
        hash: Vec::new(),
    };
    // The whole version counts: content, range end, source and Verifikationsstatus.
    let canonical = serde_jcs::to_vec(&json!({
        "art": v.art, "kennung": v.kennung, "gueltig_ab": v.gueltig_ab, "gueltig_bis": v.gueltig_bis,
        "quelle_url": v.quelle_url, "abgerufen_am": v.abgerufen_am, "verifikation": v.verifikation,
        "inhalt": v.inhalt,
    }))
    .expect("canonical JSON");
    v.hash = Sha256::digest(&canonical).to_vec();
    Some(v)
}

fn lesen(files: &[Datei]) -> (Vec<Version>, Vec<String>) {
    let mut out = Vec::new();
    let mut versionen: Vec<Version> = files.iter().filter_map(|d| version(d, &mut out)).collect();
    versionen.sort_by(|a, b| (a.art, &a.kennung, a.gueltig_ab).cmp(&(b.art, &b.kennung, b.gueltig_ab)));
    let mut sets: BTreeMap<(Art, &str), Vec<&Version>> = BTreeMap::new();
    for v in &versionen {
        sets.entry((v.art, &v.kennung)).or_default().push(v);
    }
    for ((art, kennung), vs) in sets {
        for w in vs.windows(2) {
            if w[0].gueltig_bis.is_none_or(|bis| bis >= w[1].gueltig_ab) {
                out.push(format!(
                    "{} {kennung}: the ranges of {} and {} overlap",
                    art.as_str(),
                    w[0].datei,
                    w[1].datei
                ));
            }
        }
    }
    zuordnung(&versionen, &mut out);
    nachtraege_pruefen(&versionen, &mut out);
    (versionen, out)
}

/// A number range of rule data: "0500-0699" or "1950", optionally with ":soll" or ":haben".
pub fn im_bereich(bereich: &str, nummer: &str) -> bool {
    let b = bereich.split(':').next().unwrap_or(bereich);
    let (von, bis) = b.split_once('-').unwrap_or((b, b));
    // Sachkonten have four digits, Personenkonten five; a range holds numbers of its own length.
    nummer.len() == von.len() && von <= nummer && nummer <= bis
}

/// Every Konto of a Kontenrahmen names a position of a Gliederung (and its other-side position, if
/// any), and its number lies in a range of that position for its Kontenrahmen. The ranges of one
/// Kontenrahmen never overlap, so a number lies in exactly one position; a role names one Konto.
fn zuordnung(versionen: &[Version], out: &mut Vec<String>) {
    let positionen: BTreeMap<&str, &Value> = versionen
        .iter()
        .filter(|v| v.art == Art::Gliederung)
        .flat_map(|v| v.inhalt.as_array().into_iter().flatten())
        .filter_map(|e| Some((e["schluessel"].as_str()?, e)))
        .collect();
    for g in versionen.iter().filter(|v| v.art == Art::Gliederung) {
        // (kennung, from, to, position) of every range.
        let mut r: Vec<(&str, &str, &str, &str)> = vec![];
        for e in g.inhalt.as_array().into_iter().flatten() {
            let pos = e["schluessel"].as_str().unwrap_or_default();
            for (kennung, bs) in e["bereiche"].as_object().into_iter().flatten() {
                for b in bs.as_array().into_iter().flatten() {
                    let b = b.as_str().unwrap_or_default().split(':').next().unwrap_or_default();
                    let (von, bis) = b.split_once('-').unwrap_or((b, b));
                    r.push((kennung, von, bis, pos));
                }
            }
        }
        r.sort();
        for (i, a) in r.iter().enumerate() {
            for b in r[i + 1..]
                .iter()
                .filter(|b| b.1.len() == a.1.len())
                .take_while(|b| b.0 == a.0 && b.1 <= a.2)
            {
                // A range read once for a Soll and once for a Haben balance is one position.
                if a.3 != b.3 {
                    out.push(format!(
                        "{} {}: the ranges of {} and {} overlap",
                        g.datei,
                        a.0,
                        a.3.min(b.3),
                        a.3.max(b.3)
                    ));
                }
            }
        }
    }
    for v in versionen.iter().filter(|v| v.art == Art::Kontenrahmen) {
        let mut rollen: BTreeMap<&str, &str> = BTreeMap::new();
        for k in v.inhalt.as_array().into_iter().flatten() {
            let nr = k["schluessel"].as_str().unwrap_or_default();
            if let Some(r) = k["rolle"].as_str()
                && let Some(erst) = rollen.insert(r, nr)
            {
                out.push(format!("{}: role {r} names {erst} and {nr}", v.datei));
            }
        }
        for k in v.inhalt.as_array().into_iter().flatten() {
            let nr = k["schluessel"].as_str().unwrap_or_default();
            let Some(pos) = k["position"].as_str() else {
                out.push(format!("{}: Konto {nr} has no position", v.datei));
                continue;
            };
            let Some(p) = positionen.get(pos) else {
                out.push(format!("{}: Konto {nr}: no position {pos} in a Gliederung", v.datei));
                continue;
            };
            // A Nachtrag (`<kennung>_nachtrag_<n>`) lies in the ranges of its Kontenrahmen.
            let kennung = v.kennung.split(NACHTRAG).next().unwrap_or_default();
            let bereiche = p["bereiche"][kennung].as_array().cloned().unwrap_or_default();
            if !bereiche.iter().any(|b| im_bereich(b.as_str().unwrap_or_default(), nr)) {
                out.push(format!("{}: Konto {nr} lies in no range of position {pos}", v.datei));
            }
            if let Some(g) = k["position_gegenseite"].as_str()
                && !positionen.contains_key(g)
            {
                out.push(format!("{}: Konto {nr}: no position {g} in a Gliederung", v.datei));
            }
        }
    }
}

/// The rule sets valid on `tag` with the Nachträge valid on that day applied, as [`gueltig`] reads
/// them from the database: (art, kennung, gueltig_ab, entries).
pub fn inhalte_am(files: &[Datei], tag: NaiveDate) -> Vec<(Art, String, NaiveDate, Value)> {
    let alle: Vec<Version> = lesen(files).0;
    let am = |v: &Version| v.gueltig_ab <= tag && v.gueltig_bis.is_none_or(|b| b >= tag);
    let (nachtraege, basen): (Vec<&Version>, Vec<&Version>) = alle
        .iter()
        .filter(|v| am(v))
        .partition(|v| v.kennung.contains(NACHTRAG));
    let mut out: Vec<(Art, String, NaiveDate, Value)> = vec![];
    for v in basen {
        // The newest version of a rule set on the day.
        if out
            .iter()
            .any(|o| o.0 == v.art && o.1 == v.kennung && o.2 >= v.gueltig_ab)
        {
            continue;
        }
        out.retain(|o| !(o.0 == v.art && o.1 == v.kennung));
        let mut n: Vec<&&Version> = nachtraege
            .iter()
            .filter(|x| x.art == v.art && x.kennung.starts_with(&format!("{}{NACHTRAG}", v.kennung)))
            .collect();
        n.sort_by_key(|x| nachtrag_reihenfolge(&x.kennung));
        let inhalt = n
            .into_iter()
            .fold(v.inhalt.as_array().cloned().unwrap_or_default(), |b, x| {
                nachtrag_anwenden(b, x.inhalt.as_array().cloned().unwrap_or_default())
            });
        out.push((v.art, v.kennung.clone(), v.gueltig_ab, Value::Array(inhalt)));
    }
    out
}

/// The versions of rule files as they would be loaded: (art, kennung, gueltig_ab, entries), for
/// a content ticket's own check of its schema. Files with findings are left out.
/// A Nachtrag (`<kennung>_nachtrag_<n>`) is applied to its rule set as the engine reads it
/// (regelwerk/README.md, "Nachtrag") and not listed on its own.
pub fn inhalte(files: &[Datei]) -> Vec<(Art, String, NaiveDate, Value)> {
    let alle: Vec<Version> = lesen(files).0;
    let (nachtraege, basen): (Vec<&Version>, Vec<&Version>) = alle.iter().partition(|v| v.kennung.contains(NACHTRAG));
    basen
        .into_iter()
        .map(|v| {
            let mut n: Vec<&&Version> = nachtraege
                .iter()
                .filter(|x| {
                    x.art == v.art
                        && x.kennung.starts_with(&format!("{}{NACHTRAG}", v.kennung))
                        && x.gueltig_ab <= v.gueltig_bis.unwrap_or(NaiveDate::MAX)
                        && x.gueltig_bis.unwrap_or(NaiveDate::MAX) >= v.gueltig_ab
                })
                .collect();
            n.sort_by_key(|x| nachtrag_reihenfolge(&x.kennung));
            let inhalt = n
                .into_iter()
                .fold(v.inhalt.as_array().cloned().unwrap_or_default(), |b, x| {
                    nachtrag_anwenden(b, x.inhalt.as_array().cloned().unwrap_or_default())
                });
            (v.art, v.kennung.clone(), v.gueltig_ab, Value::Array(inhalt))
        })
        .collect()
}

/// Rule sets valid on one day as (kennung, inhalt), every Nachtrag applied to its base in the order
/// of its kennung and not returned on its own (regelwerk/README.md, "Nachtrag").
pub fn mit_nachtraegen(mut saetze: Vec<(String, Value)>) -> Vec<Value> {
    saetze.sort_by(|a, b| nachtrag_reihenfolge(&a.0).cmp(&nachtrag_reihenfolge(&b.0)));
    saetze
        .iter()
        .filter(|(k, _)| !k.contains(NACHTRAG))
        .map(|(k, v)| {
            saetze
                .iter()
                .filter(|(n, _)| n.starts_with(&format!("{k}{NACHTRAG}")))
                .fold(v.as_array().cloned().unwrap_or_default(), |b, (_, n)| {
                    nachtrag_anwenden(b, n.as_array().cloned().unwrap_or_default())
                })
        })
        .map(Value::Array)
        .collect()
}

/// The suffix of a Nachtrag's kennung.
pub const NACHTRAG: &str = "_nachtrag_";

/// The order of Nachträge: by their number `n`, not by the text of the kennung (`_nachtrag_14` after
/// `_nachtrag_8`; regelwerk/README.md, "Nachtrag"). A kennung without a number sorts first.
pub fn nachtrag_reihenfolge(kennung: &str) -> (&str, u32) {
    match kennung.split_once(NACHTRAG) {
        Some((basis, n)) => (basis, n.parse().unwrap_or(0)),
        None => (kennung, 0),
    }
}

/// The mark of a Nachtrag entry that replaces the entry of its `schluessel` (ADR 0019, amendment
/// fix26): only a Nachtrag may carry it, and only for an entry its rule set has.
pub const SUPERSEDES: &str = "supersedes";

/// Applies the entries of a Nachtrag (regelwerk/README.md, "Nachtrag"): it only adds. An entry
/// with a new `schluessel` is added, before the entry its `vor` names, else at the end; one with
/// `ergaenzt` appends its lists (`auswahl`, `plus`, a field's further keys) to the lists of the entry
/// it names; one that restates an entry is byte-identical to it (`lesen` refuses anything else).
/// The one exception (ADR 0019, amendment fix26): an entry with `supersedes = true` replaces the
/// entry of the same `schluessel` as read on the days of the Nachtrag; the loaded versions stay as
/// they are.
pub fn nachtrag_anwenden(mut basis: Vec<Value>, nachtrag: Vec<Value>) -> Vec<Value> {
    for mut e in nachtrag {
        let o = e.as_object_mut();
        let vor = o.as_ref().and_then(|o| o.get("vor").cloned());
        let ersetzt = o
            .as_ref()
            .is_some_and(|o| o.get(SUPERSEDES) == Some(&Value::Bool(true)));
        if let Some(o) = o {
            o.remove("vor");
            o.remove(SUPERSEDES);
        }
        if ersetzt && let Some(b) = basis.iter_mut().find(|b| b["schluessel"] == e["schluessel"]) {
            *b = e;
            continue;
        }
        if let Some(ziel) = e["ergaenzt"].as_str() {
            if let Some(b) = basis.iter_mut().find(|b| b["schluessel"] == ziel) {
                for (k, v) in e.as_object().into_iter().flatten() {
                    if let (Some(neu), false) =
                        (v.as_array(), matches!(k.as_str(), "schluessel" | "ergaenzt" | "quelle"))
                    {
                        let alt = b[k].as_array().cloned().unwrap_or_default();
                        b[k] = Value::Array([alt, neu.clone()].concat());
                    }
                }
            }
            continue;
        }
        if basis.iter().any(|b| b["schluessel"] == e["schluessel"]) {
            continue;
        }
        match vor.and_then(|v| basis.iter().position(|b| b["schluessel"] == v)) {
            Some(i) => basis.insert(i, e),
            None => basis.push(e),
        }
    }
    basis
}

/// A Nachtrag only adds (decision of 2026-11-26): an entry restating an entry of its base or of an
/// earlier Nachtrag must be byte-identical to it, else it would change a loaded version past the
/// guard of ADR 0016; an `ergaenzt` names an entry that exists and changes none of its other values.
fn nachtraege_pruefen(versionen: &[Version], out: &mut Vec<String>) {
    let ueberlappt = |a: &Version, b: &Version| {
        a.art == b.art
            && a.gueltig_ab <= b.gueltig_bis.unwrap_or(NaiveDate::MAX)
            && b.gueltig_ab <= a.gueltig_bis.unwrap_or(NaiveDate::MAX)
    };
    for v in versionen.iter().filter(|v| !v.kennung.contains(NACHTRAG)) {
        for e in v
            .inhalt
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e.get(SUPERSEDES).is_some())
        {
            out.push(format!(
                "{}: entry {}: only a Nachtrag supersedes an entry",
                v.datei,
                e["schluessel"].as_str().unwrap_or_default()
            ));
        }
    }
    for n in versionen.iter().filter(|v| v.kennung.contains(NACHTRAG)) {
        let basis = n.kennung.split(NACHTRAG).next().unwrap_or_default();
        let vorher: Vec<&Value> = versionen
            .iter()
            .filter(|v| {
                ueberlappt(v, n)
                    && (v.kennung == basis
                        || v.kennung.starts_with(&format!("{basis}{NACHTRAG}"))
                            && nachtrag_reihenfolge(&v.kennung) < nachtrag_reihenfolge(&n.kennung))
            })
            .flat_map(|v| v.inhalt.as_array().into_iter().flatten())
            .collect();
        for e in n.inhalt.as_array().into_iter().flatten() {
            let ohne_vor = |x: &Value| {
                let mut x = x.clone();
                if let Some(o) = x.as_object_mut() {
                    o.remove("vor");
                }
                x
            };
            let s = e["schluessel"].as_str().unwrap_or_default();
            if e.get(SUPERSEDES).is_some() {
                if e[SUPERSEDES] != Value::Bool(true) || e.get("ergaenzt").is_some() {
                    out.push(format!(
                        "{}: entry {s}: supersedes takes true and never stands with ergaenzt",
                        n.datei
                    ));
                } else if !vorher.iter().any(|b| b["schluessel"] == e["schluessel"]) {
                    out.push(format!("{}: entry {s} supersedes an entry {basis} has not", n.datei));
                }
                continue;
            }
            if let Some(ziel) = e["ergaenzt"].as_str() {
                let Some(b) = vorher.iter().find(|b| b["schluessel"] == ziel) else {
                    out.push(format!("{}: entry {s} adds to {ziel}, which {basis} has not", n.datei));
                    continue;
                };
                for (k, v) in e.as_object().into_iter().flatten() {
                    if !matches!(k.as_str(), "schluessel" | "ergaenzt" | "quelle" | "vor")
                        && !v.is_array()
                        && b.get(k) != Some(v)
                    {
                        out.push(format!(
                            "{}: entry {s} changes {k} of {ziel}; a Nachtrag only adds to lists",
                            n.datei
                        ));
                    }
                }
            } else if vorher
                .iter()
                .any(|b| b["schluessel"] == e["schluessel"] && ohne_vor(b) != ohne_vor(e))
            {
                out.push(format!(
                    "{}: entry {s} redefines an entry of {basis}; a Nachtrag only adds entries (a change is a new version)",
                    n.datei
                ));
            }
        }
    }
}

/// Checks rule files: every file and entry has a source URL and a retrieval date, every file a
/// valid-from date, and the ranges of one rule set do not overlap. Empty means no findings.
pub fn pruefen(files: &[Datei]) -> Vec<String> {
    lesen(files).1
}

/// Loads the rule files at start-up: inserts versions not yet loaded. Fails on findings and when
/// a version is already loaded with other content. Returns the number of new versions.
pub async fn laden(db: &PgPool, files: &[Datei], now: DateTime<Utc>) -> anyhow::Result<u64> {
    let (versionen, findings) = lesen(files);
    if !findings.is_empty() {
        bail!("the Regelwerk has findings:\n{}", findings.join("\n"));
    }
    let mut tx = db.begin().await?;
    let mut neu = 0;
    for v in &versionen {
        if v.kennung.contains(NACHTRAG) {
            ersetzung_pruefen(&mut tx, v).await?;
        }
        neu += sqlx::query(
            "insert into regelwerk_version (art, kennung, gueltig_ab, gueltig_bis, quelle_url, abgerufen_am,
               verifikation, inhalt, inhalt_hash, geladen_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) on conflict do nothing",
        )
        .bind(v.art.as_str())
        .bind(&v.kennung)
        .bind(v.gueltig_ab)
        .bind(v.gueltig_bis)
        .bind(&v.quelle_url)
        .bind(v.abgerufen_am)
        .bind(sqlx::types::Json(v.verifikation))
        .bind(&v.inhalt)
        .bind(&v.hash)
        .bind(now)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let loaded: Vec<u8> = sqlx::query_scalar(
            "select inhalt_hash from regelwerk_version where art = $1 and kennung = $2 and gueltig_ab = $3",
        )
        .bind(v.art.as_str())
        .bind(&v.kennung)
        .bind(v.gueltig_ab)
        .fetch_one(&mut *tx)
        .await?;
        if loaded != v.hash {
            bail!(
                "{}: the Regelwerk version {} {} valid from {} is already loaded with other content. \
                 A loaded version never changes; a correction is a new version with its own gueltig_ab.\n\
                 FIX: an installation that loaded a pre-release version: back up, then run `decuma migrate` \
                 once with DECUMA_RULE_DATA_REPLACE=1 (https://decuma.de/en/docs/self-hosting/updates). It replaces the \
                 version only while no Meldung was released (Freigabe) since it was loaded.",
                v.datei,
                v.art.as_str(),
                v.kennung,
                v.gueltig_ab
            );
        }
    }
    tx.commit().await?;
    Ok(neu)
}

/// A Nachtrag not yet loaded whose entries carry `supersedes` changes what the reader returns for
/// days a released Meldung may rest on: refused, like DECUMA_RULE_DATA_REPLACE, once a Freigabe of a
/// Meldung was given since the version holding the superseded entry was loaded.
async fn ersetzung_pruefen(tx: &mut sqlx::PgConnection, n: &Version) -> anyhow::Result<()> {
    let ersetzt: Vec<&str> = n
        .inhalt
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e.get(SUPERSEDES).is_some())
        .filter_map(|e| e["schluessel"].as_str())
        .collect();
    if ersetzt.is_empty() {
        return Ok(());
    }
    let schon: bool = sqlx::query_scalar(
        "select exists (select 1 from regelwerk_version where art = $1 and kennung = $2 and gueltig_ab = $3)",
    )
    .bind(n.art.as_str())
    .bind(&n.kennung)
    .bind(n.gueltig_ab)
    .fetch_one(&mut *tx)
    .await?;
    if schon {
        return Ok(());
    }
    let basis = n.kennung.split(NACHTRAG).next().unwrap_or_default();
    for s in ersetzt {
        let geladen_am: Option<DateTime<Utc>> = sqlx::query_scalar(
            "select min(geladen_am) from regelwerk_version
             where art = $1 and (kennung = $2 or (kennung like $2 || '_nachtrag_%'
               and substring(kennung from '_nachtrag_([0-9]+)$')::int < substring($3 from '_nachtrag_([0-9]+)$')::int))
               and gueltig_ab <= coalesce($5, 'infinity'::date) and $4 <= coalesce(gueltig_bis, 'infinity'::date)
               and inhalt @> jsonb_build_array(jsonb_build_object('schluessel', $6::text))",
        )
        .bind(n.art.as_str())
        .bind(basis)
        .bind(&n.kennung)
        .bind(n.gueltig_ab)
        .bind(n.gueltig_bis)
        .bind(s)
        .fetch_one(&mut *tx)
        .await?;
        let Some(geladen_am) = geladen_am else { continue };
        // The application role reads Freigaben one Mandant at a time (row-level security).
        // ponytail: one round trip per Mandant, only when a superseding Nachtrag is new.
        let mandanten: Vec<String> = sqlx::query_scalar("select id::text from mandant_verzeichnis")
            .fetch_all(&mut *tx)
            .await?;
        let mut freigaben = 0i64;
        for m in mandanten {
            sqlx::query("select set_config('decuma.mandant_id', $1, true)")
                .bind(m)
                .execute(&mut *tx)
                .await?;
            freigaben += sqlx::query_scalar::<_, i64>("select count(*) from meldung_freigabe where erstellt_am >= $1")
                .bind(geladen_am)
                .fetch_one(&mut *tx)
                .await?;
        }
        sqlx::query("select set_config('decuma.mandant_id', '', true)")
            .execute(&mut *tx)
            .await?;
        if freigaben > 0 {
            bail!(
                "{}: the Nachtrag {} {} supersedes {s}, and {freigaben} Freigabe(n) of a Meldung were given since the \
                 version holding it was loaded on {geladen_am}: what was released may rest on it, it is not loaded.\n\
                 FIX: restore the backup taken before the upgrade and run the release that was installed, or ask the \
                 maintainers for the correction as a new version with its own gueltig_ab.",
                n.datei,
                n.art.as_str(),
                n.kennung
            );
        }
    }
    Ok(())
}

/// The operator switch DECUMA_RULE_DATA_REPLACE=1 of `decuma migrate` (ADR 0016): replaces every
/// built-in version whose content changed since it was loaded (rule data of 2026 edited in place
/// before the release), as the schema owner. Refused for a version loaded before a Freigabe of a
/// Meldung: what was released may rest on it. Returns the versions replaced.
pub async fn ersetzen(owner: &PgPool, files: &[Datei], now: DateTime<Utc>) -> anyhow::Result<Vec<String>> {
    let (versionen, findings) = lesen(files);
    if !findings.is_empty() {
        bail!("the Regelwerk has findings:\n{}", findings.join("\n"));
    }
    let mut tx = owner.begin().await?;
    // The owner reads every Mandant's Freigaben once, and changes the insert-only table once, in
    // this transaction only.
    sqlx::query("alter table meldung_freigabe no force row level security")
        .execute(&mut *tx)
        .await?;
    sqlx::query("alter table regelwerk_version disable trigger insert_only")
        .execute(&mut *tx)
        .await?;
    let mut ersetzt = vec![];
    for v in &versionen {
        let alt: Option<(Vec<u8>, DateTime<Utc>)> = sqlx::query_as(
            "select inhalt_hash, geladen_am from regelwerk_version where art = $1 and kennung = $2 and gueltig_ab = $3",
        )
        .bind(v.art.as_str())
        .bind(&v.kennung)
        .bind(v.gueltig_ab)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((hash, geladen_am)) = alt else { continue };
        if hash == v.hash {
            continue;
        }
        let freigaben: i64 = sqlx::query_scalar("select count(*) from meldung_freigabe where erstellt_am >= $1")
            .bind(geladen_am)
            .fetch_one(&mut *tx)
            .await?;
        if freigaben > 0 {
            bail!(
                "{}: the Regelwerk version {} {} valid from {} changed, and {freigaben} Freigabe(n) of a Meldung were \
                 given since it was loaded on {geladen_am}: it is not replaced.\n\
                 FIX: restore the backup taken before the upgrade and run the release that loaded this version, or \
                 ask the maintainers for a correction as a new version with its own gueltig_ab.",
                v.datei,
                v.art.as_str(),
                v.kennung,
                v.gueltig_ab
            );
        }
        sqlx::query(
            "update regelwerk_version set gueltig_bis = $4, quelle_url = $5, abgerufen_am = $6, verifikation = $7,
               inhalt = $8, inhalt_hash = $9, geladen_am = $10
             where art = $1 and kennung = $2 and gueltig_ab = $3",
        )
        .bind(v.art.as_str())
        .bind(&v.kennung)
        .bind(v.gueltig_ab)
        .bind(v.gueltig_bis)
        .bind(&v.quelle_url)
        .bind(v.abgerufen_am)
        .bind(sqlx::types::Json(v.verifikation))
        .bind(&v.inhalt)
        .bind(&v.hash)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        ersetzt.push(format!(
            "{} {} valid from {} ({})",
            v.art.as_str(),
            v.kennung,
            v.gueltig_ab,
            v.datei
        ));
    }
    sqlx::query("alter table regelwerk_version enable trigger insert_only")
        .execute(&mut *tx)
        .await?;
    sqlx::query("alter table meldung_freigabe force row level security")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ersetzt)
}

/// The content of a rule set valid on a day, as product code reads it (see [`gueltig`]).
#[derive(Debug)]
pub struct Gelesen {
    pub gueltig_ab: NaiveDate,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
    /// Internal (ADR 0039).
    pub verifikation: Value,
    /// The entries, every Nachtrag valid on the day applied.
    pub inhalt: Value,
}

/// The one reader of rule data for product code: the version of `art` `kennung` valid on `tag`
/// (`gueltig_ab <= tag`, and `tag <= gueltig_bis` where the range is closed), with every Nachtrag
/// valid on `tag` applied in the order of its kennung (regelwerk/README.md, "Nachtrag"); none
/// when no version is valid, so that the caller refuses with its own next step.
pub async fn gueltig(
    db: &mut sqlx::PgConnection,
    art: &str,
    kennung: &str,
    tag: NaiveDate,
) -> Result<Option<Gelesen>, sqlx::Error> {
    let zeilen = versionen(db, art, kennung, Some(tag)).await?;
    Ok(waehlen(&zeilen, kennung, tag))
}

/// [`gueltig`] for product code: a query (read only) reads the versions of a rule set once and
/// picks the one of each day from them, as it reads the same rule data for many periods
/// (attention.list, #31).
pub async fn gueltig_lesen(
    ctx: &mut Ctx,
    art: &str,
    kennung: &str,
    tag: NaiveDate,
) -> Result<Option<Gelesen>, sqlx::Error> {
    if !ctx.memoizes() {
        return gueltig(ctx.db(), art, kennung, tag).await;
    }
    let key = format!("decuma_regelwerk::versionen {art} {kennung}");
    if let Some(z) = ctx.memo::<Vec<VersionZeile>>(&key) {
        return Ok(waehlen(&z, kennung, tag));
    }
    let z = versionen(ctx.db(), art, kennung, None).await?;
    let g = waehlen(&z, kennung, tag);
    ctx.memo_put(key, z);
    Ok(g)
}

/// A stored version of a rule set or of one of its Nachträge, as [`waehlen`] reads it.
#[derive(sqlx::FromRow)]
struct VersionZeile {
    kennung: String,
    gueltig_ab: NaiveDate,
    gueltig_bis: Option<NaiveDate>,
    quelle_url: String,
    abgerufen_am: NaiveDate,
    verifikation: Value,
    inhalt: Value,
}

impl VersionZeile {
    fn gilt(&self, tag: NaiveDate) -> bool {
        self.gueltig_ab <= tag && self.gueltig_bis.is_none_or(|b| b >= tag)
    }
}

/// The versions of `kennung` and of its Nachträge: those valid on `tag`, or all.
async fn versionen(
    db: &mut sqlx::PgConnection,
    art: &str,
    kennung: &str,
    tag: Option<NaiveDate>,
) -> Result<Vec<VersionZeile>, sqlx::Error> {
    sqlx::query_as(
        "select kennung, gueltig_ab, gueltig_bis, quelle_url, abgerufen_am, verifikation, inhalt from regelwerk_version
         where art = $1 and (kennung = $2 or starts_with(kennung, $2 || $4))
           and ($3::date is null or (gueltig_ab <= $3 and (gueltig_bis is null or gueltig_bis >= $3)))",
    )
    .bind(art)
    .bind(kennung)
    .bind(tag)
    .bind(NACHTRAG)
    .fetch_all(db)
    .await
}

/// The version of `kennung` valid on `tag` (the latest start), with every Nachtrag valid on `tag`
/// applied in the order of its kennung; a Nachtrag is never read as the base of another.
fn waehlen(zeilen: &[VersionZeile], kennung: &str, tag: NaiveDate) -> Option<Gelesen> {
    let basis = zeilen
        .iter()
        .filter(|z| z.kennung == kennung && z.gilt(tag))
        .max_by_key(|z| z.gueltig_ab)?;
    let mut inhalt = basis.inhalt.clone();
    if !kennung.contains(NACHTRAG)
        && let Some(b) = inhalt.as_array().cloned()
    {
        let praefix = format!("{kennung}{NACHTRAG}");
        let mut nachtraege: Vec<&VersionZeile> = zeilen
            .iter()
            .filter(|z| z.kennung.starts_with(&praefix) && z.gilt(tag))
            .collect();
        nachtraege.sort_by(|a, b| nachtrag_reihenfolge(&a.kennung).cmp(&nachtrag_reihenfolge(&b.kennung)));
        inhalt = Value::Array(nachtraege.into_iter().fold(b, |b, n| {
            nachtrag_anwenden(b, n.inhalt.as_array().cloned().unwrap_or_default())
        }));
    }
    Some(Gelesen {
        gueltig_ab: basis.gueltig_ab,
        quelle_url: basis.quelle_url.clone(),
        abgerufen_am: basis.abgerufen_am,
        verifikation: basis.verifikation.clone(),
        inhalt,
    })
}

// Its verification state is internal (ADR 0039).
/// A loaded version with its source.
#[derive(Serialize, schemars::JsonSchema, sqlx::FromRow)]
pub struct VersionInfo {
    #[sqlx(try_from = "String")]
    pub art: Art,
    pub kennung: String,
    pub gueltig_ab: NaiveDate,
    /// Inclusive; none means open-ended.
    pub gueltig_bis: Option<NaiveDate>,
    pub quelle_url: String,
    pub abgerufen_am: NaiveDate,
    #[sqlx(json)]
    /// Internal (ADR 0039): kept, never serialised.
    #[serde(skip_serializing)]
    #[schemars(skip)]
    pub verifikation: Verifikation,
    pub geladen_am: DateTime<Utc>,
}

#[derive(Serialize, schemars::JsonSchema, sqlx::FromRow)]
pub struct GueltigeVersion {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub version: VersionInfo,
    // Internal: ADR 0039
    /// The entries, each with its `schluessel`; internal fields removed.
    #[serde(serialize_with = "ohne_interne")]
    pub inhalt: Value,
}

/// Fields of an entry that stay inside the installation (ADR 0039): the verification state of a
/// parameter, whether a Konto number was checked, and the pointer into the knowledge base.
const INTERN: [&str; 3] = ["verifiziert", "kb", "nummer_geprueft"];

fn ohne_interne<S: serde::Serializer>(v: &Value, s: S) -> Result<S::Ok, S::Error> {
    let mut v = v.clone();
    if let Some(a) = v.as_array_mut() {
        for e in a.iter_mut().filter_map(Value::as_object_mut) {
            for k in INTERN {
                e.remove(k);
            }
        }
    }
    v.serialize(s)
}

const SPALTEN: &str =
    "art, kennung, gueltig_ab, gueltig_bis, quelle_url, abgerufen_am, verifikation, geladen_am from regelwerk_version";

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GueltigPayload {
    pub art: Art,
    pub kennung: String,
    pub datum: NaiveDate,
}

/// Query: the version of a rule set valid on a date.
pub struct Gueltig;

impl Command for Gueltig {
    const NAME: &'static str = "rule_data.valid";
    const DESCRIPTION: &'static str = "The version of a rule set valid on a date, with its content and source.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = GueltigPayload;
    type Output = GueltigeVersion;
    async fn handle(p: GueltigPayload, ctx: &mut Ctx) -> Result<GueltigeVersion, Error> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select inhalt, {SPALTEN} where art = $1 and kennung = $2 and gueltig_ab <= $3
               and (gueltig_bis is null or gueltig_bis >= $3) order by gueltig_ab desc limit 1"
        )))
        .bind(p.art.as_str())
        .bind(&p.kennung)
        .bind(p.datum)
        .fetch_optional(ctx.db())
        .await?
        .ok_or_else(|| {
            Error::new(
                Code::NotFound,
                format!("no version of {} {} valid on {}", p.art.as_str(), p.kennung, p.datum),
            )
            .de(format!(
                "Für {} {} gibt es am {} keine gültige Version.",
                p.art.as_str(),
                p.kennung,
                p.datum
            ))
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VersionenPayload {
    #[serde(default)]
    pub art: Option<Art>,
    #[serde(default)]
    pub kennung: Option<String>,
}

/// Query: the loaded versions with source and Verifikationsstatus.
pub struct Versionen;

impl Command for Versionen {
    const NAME: &'static str = "rule_data.versions";
    const DESCRIPTION: &'static str = "List the loaded Regelwerk versions with their source.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = VersionenPayload;
    type Output = Vec<VersionInfo>;
    async fn handle(p: VersionenPayload, ctx: &mut Ctx) -> Result<Vec<VersionInfo>, Error> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select {SPALTEN} where ($1::text is null or art = $1) and ($2::text is null or kennung = $2)
             order by art, kennung, gueltig_ab"
        )))
        .bind(p.art.map(Art::as_str))
        .bind(p.kennung)
        .fetch_all(ctx.db())
        .await?)
    }
}

/// The queries of the Regelwerk.
pub fn commands() -> Vec<Entry> {
    vec![entry::<Gueltig>(), entry::<Versionen>()]
}
