//! One parameter schema for every list query (text, time range, categorical filters, sorting,
//! paging) and its CSV export as the same query with `format: "csv"`, so a table on a screen and
//! an API caller get the same rows.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Code, Error};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Json,
    Csv,
    /// Excel and PDF: the command layer runs the query as CSV and renders the file (`export`).
    Xlsx,
    Pdf,
}

/// The parameters of a list query; every field is optional.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Listenabfrage {
    /// Rows whose text columns contain this, ignoring case.
    #[serde(default)]
    pub text: Option<String>,
    /// From this day on (inclusive), over the list's date column.
    #[serde(default)]
    #[serde(rename = "from_date")]
    pub von: Option<NaiveDate>,
    /// Up to this day (inclusive).
    #[serde(default)]
    #[serde(rename = "to_date")]
    pub bis: Option<NaiveDate>,
    /// Categorical filters: column -> the values to keep.
    #[serde(default)]
    pub filter: BTreeMap<String, Vec<String>>,
    /// A sortable column, ascending, or with a leading `-` descending.
    #[serde(default)]
    #[serde(rename = "sorting")]
    pub sortierung: Option<String>,
    /// The page, from 1.
    #[serde(default)]
    #[serde(rename = "page")]
    pub seite: Option<u32>,
    /// Rows per page, 1 to 500 (default 50).
    #[serde(default)]
    #[serde(rename = "per_page")]
    pub pro_seite: Option<u32>,
    /// json, or csv for every filtered row as CSV in `csv`; xlsx and pdf give the same rows as a file
    /// in `datei`.
    #[serde(default)]
    pub format: Format,
}

/// One page of a list.
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "Liste{T}")]
pub struct Liste<T> {
    #[serde(rename = "rows")]
    pub zeilen: Vec<T>,
    /// Rows after the filters.
    #[serde(rename = "total")]
    pub gesamt: usize,
    /// Rows before the filters.
    #[serde(rename = "all")]
    pub alle: usize,
    #[serde(rename = "page")]
    pub seite: u32,
    #[serde(rename = "per_page")]
    pub pro_seite: u32,
    /// With format csv: every filtered row in the sorted order, as CSV (RFC 4180).
    pub csv: Option<String>,
    /// With format csv, xlsx or pdf: the file of these rows, added by the command layer.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "file")]
    pub datei: Option<crate::export::Datei>,
}

/// What a list offers: its columns by role. `csv: None` marks a technical list without export.
pub struct Spalten {
    pub text: &'static [&'static str],
    pub datum: Option<&'static str>,
    pub kategorien: &'static [&'static str],
    pub sortierbar: &'static [&'static str],
    pub csv: Option<&'static [&'static str]>,
}

fn refuse(en: String, de: String) -> Error {
    Error::new(Code::Validation, en).de(de)
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64().partial_cmp(&y.as_f64()).unwrap_or(Ordering::Equal),
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        _ => as_text(a).to_lowercase().cmp(&as_text(b).to_lowercase()),
    }
}

/// A CSV cell; a text that a spreadsheet would run as a formula gets a leading apostrophe.
fn cell(v: &Value) -> String {
    let mut s = as_text(v);
    if matches!(v, Value::String(_)) && s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        s.insert(0, '\'');
    }
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// CSV text (RFC 4180) of a header and rows, with the same cell rules as a list export.
pub fn csv_text(kopf: &[&str], zeilen: &[Vec<String>]) -> String {
    let mut out = kopf.join(",") + "\r\n";
    for z in zeilen {
        let z: Vec<String> = z.iter().map(|c| cell(&Value::String(c.clone()))).collect();
        out += &(z.join(",") + "\r\n");
    }
    out
}

impl Listenabfrage {
    /// Filters, sorts and pages the rows of a list as `spalten` allows.
    /// ponytail: in memory, fine for the lists of an Account or a Mandant; push down into SQL when
    /// a list of Buchungen or Belege grows past a few thousand rows.
    pub fn anwenden<T: Serialize>(&self, zeilen: Vec<T>, spalten: &Spalten) -> Result<Liste<T>, Error> {
        let (werte, mut idx) = self.auswahl(&zeilen, spalten)?;
        let sort = self
            .sortierung
            .as_deref()
            .map(|s| (s.trim_start_matches('-'), s.starts_with('-')));
        let csv_spalten = match self.format {
            Format::Csv => spalten.csv,
            _ => None,
        };
        if let Some((f, absteigend)) = sort {
            idx.sort_by(|a, b| {
                let o = order(&werte[*a][f], &werte[*b][f]);
                if absteigend { o.reverse() } else { o }
            });
        }
        let csv = csv_spalten.map(|c| {
            let mut out = c.join(",") + "\r\n";
            for i in &idx {
                let zeile: Vec<String> = c.iter().map(|k| cell(&werte[*i][*k])).collect();
                out += &(zeile.join(",") + "\r\n");
            }
            out
        });
        let pro_seite = self.pro_seite.unwrap_or(50).clamp(1, 500);
        let seite = self.seite.unwrap_or(1).max(1);
        let gesamt = idx.len();
        let alle = zeilen.len();
        let start = ((seite - 1) as usize).saturating_mul(pro_seite as usize);
        let seite_idx: Vec<usize> = idx.into_iter().skip(start).take(pro_seite as usize).collect();
        let mut zeilen: Vec<Option<T>> = zeilen.into_iter().map(Some).collect();
        Ok(Liste {
            zeilen: seite_idx.iter().filter_map(|i| zeilen[*i].take()).collect(),
            gesamt,
            alle,
            seite,
            pro_seite,
            csv,
            datei: None,
        })
    }

    /// The rows that pass the filters, in their original order, with each row as JSON. Checks
    /// the parameters against `spalten` like [`Listenabfrage::anwenden`]. For a list that needs
    /// more than one page of the result, such as the sums of a Journal footer.
    pub fn auswahl<T: Serialize>(&self, zeilen: &[T], spalten: &Spalten) -> Result<(Vec<Value>, Vec<usize>), Error> {
        for k in self.filter.keys() {
            if !spalten.kategorien.contains(&k.as_str()) {
                return Err(refuse(
                    format!("no filter {k}; this list filters by: {}", spalten.kategorien.join(", ")),
                    format!(
                        "Keinen Filter {k}; diese Liste filtert nach: {}",
                        spalten.kategorien.join(", ")
                    ),
                ));
            }
        }
        let sort = self
            .sortierung
            .as_deref()
            .map(|s| (s.trim_start_matches('-'), s.starts_with('-')));
        if let Some((f, _)) = sort
            && !spalten.sortierbar.contains(&f)
        {
            return Err(refuse(
                format!(
                    "cannot sort by {f}; this list sorts by: {}",
                    spalten.sortierbar.join(", ")
                ),
                format!(
                    "Nach {f} lässt sich nicht sortieren; diese Liste sortiert nach: {}",
                    spalten.sortierbar.join(", ")
                ),
            ));
        }
        if self.format != Format::Json && spalten.csv.is_none() {
            return Err(refuse(
                "this technical list has no CSV export".into(),
                "Diese technische Liste hat keinen CSV-Export.".into(),
            ));
        }
        if (self.von.is_some() || self.bis.is_some()) && spalten.datum.is_none() {
            return Err(refuse(
                "this list has no date".into(),
                "Diese Liste hat kein Datum.".into(),
            ));
        }
        let werte: Vec<Value> = zeilen
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<_, _>>()
            .map_err(|e| Error::new(Code::Internal, e.to_string()))?;
        let text = self.text.as_deref().map(str::to_lowercase).filter(|t| !t.is_empty());
        let tag = |v: &Value| as_text(v).get(..10).and_then(|d| d.parse::<NaiveDate>().ok());
        let idx: Vec<usize> = (0..werte.len())
            .filter(|&i| {
                let w = &werte[i];
                let text_ok = text
                    .as_ref()
                    .is_none_or(|t| spalten.text.iter().any(|c| as_text(&w[*c]).to_lowercase().contains(t)));
                let datum = spalten.datum.and_then(|c| tag(&w[c]));
                let zeit_ok = self.von.is_none_or(|v| datum.is_some_and(|d| d >= v))
                    && self.bis.is_none_or(|b| datum.is_some_and(|d| d <= b));
                // A list column (the Konten of a Buchung) matches when any of its values does.
                let filter_ok = self.filter.iter().all(|(k, vs)| match &w[k.as_str()] {
                    Value::Array(a) => a.iter().any(|x| vs.contains(&as_text(x))),
                    v => vs.contains(&as_text(v)),
                });
                text_ok && zeit_ok && filter_ok
            })
            .collect();
        Ok((werte, idx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SPALTEN: Spalten = Spalten {
        text: &["name"],
        datum: Some("am"),
        kategorien: &["kind"],
        sortierbar: &["name", "am"],
        csv: Some(&["name", "kind"]),
    };

    fn q(v: Value) -> Listenabfrage {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn filters_sort_pages_and_exports_the_same_rows() {
        let rows = vec![
            json!({ "name": "Beta GmbH", "kind": "gmbh", "am": "2026-02-01T09:00:00Z" }),
            json!({ "name": "=Alpha, UG", "kind": "ug", "am": "2026-01-01T09:00:00Z" }),
            json!({ "name": "Gamma GmbH", "kind": "gmbh", "am": "2026-03-01T09:00:00Z" }),
        ];
        let l = q(json!({ "filter": { "kind": ["gmbh"] }, "sorting": "-name", "per_page": 1, "format": "csv" }))
            .anwenden(rows.clone(), &SPALTEN)
            .unwrap();
        assert_eq!(
            (l.gesamt, l.alle, l.zeilen[0]["name"].as_str()),
            (2, 3, Some("Gamma GmbH"))
        );
        assert_eq!(l.csv.unwrap(), "name,art\r\nGamma GmbH,gmbh\r\nBeta GmbH,gmbh\r\n");
        let l = q(json!({ "text": "alpha", "von": "2026-01-01", "bis": "2026-01-31", "format": "csv" }))
            .anwenden(rows.clone(), &SPALTEN)
            .unwrap();
        assert_eq!(
            l.csv.unwrap(),
            "name,art\r\n\"'=Alpha, UG\",ug\r\n",
            "quoted, and no formula"
        );
        assert!(
            q(json!({ "sorting": "kind" }))
                .anwenden(rows.clone(), &SPALTEN)
                .is_err()
        );
        assert!(
            q(json!({ "filter": { "name": ["x"] } }))
                .anwenden(rows.clone(), &SPALTEN)
                .is_err()
        );
        let technisch = Spalten { csv: None, ..SPALTEN };
        assert!(q(json!({ "format": "csv" })).anwenden(rows, &technisch).is_err());
    }
}
