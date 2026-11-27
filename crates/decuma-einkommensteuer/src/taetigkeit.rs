//! Gewerbe or freier Beruf (#208): what the official sources say about an activity and what each
//! answer entails, from the rule data `einkommensteuer taetigkeit` (kb
//! einkommensteuer/abgrenzung-freier-beruf-und-gewerbe.md). The person answers; nothing here
//! classifies an activity or preselects an answer.

use serde::Serialize;
use serde_json::Value;

/// What one source says about an activity, with where it says it.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ActivityHint")]
pub struct Hinweis {
    /// The source names this activity; false: it gives only the nearest points.
    pub classified: bool,
    /// The statement of the source, without a result for the person.
    pub statement: String,
    pub reference: String,
    pub url: String,
    pub retrieved_on: String,
    /// The activity is trading goods: beside a freier Beruf it is an activity of its own.
    pub second_activity: bool,
}

/// One consequence of an answer.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ActivityConsequence")]
pub struct Folge {
    pub key: String,
    pub text: String,
    pub norm: String,
}

fn text(e: &Value, k: &str) -> String {
    e[k].as_str().unwrap_or_default().to_string()
}

/// The statements of the sources about an activity named by the person (matched by the parts in
/// `begriffe`); empty when no source read names it.
pub fn hinweise(eintraege: &[Value], taetigkeit: &str) -> Vec<Hinweis> {
    let t = taetigkeit.to_lowercase();
    eintraege
        .iter()
        .filter(|e| e["schluessel"].as_str().is_some_and(|s| s.starts_with("beruf.")))
        .filter(|e| {
            e["begriffe"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(|b| t.contains(b))
        })
        .map(|e| Hinweis {
            classified: e["eingeordnet"].as_bool().unwrap_or(false),
            statement: text(e, "aussage"),
            reference: text(e, "fundstelle"),
            url: text(&e["quelle"], "url"),
            retrieved_on: text(&e["quelle"], "abgerufen_am"),
            second_activity: e["zweite_taetigkeit"].as_bool().unwrap_or(false),
        })
        .collect()
}

/// Whether any source read classifies the activity.
pub fn eingeordnet(h: &[Hinweis]) -> bool {
    h.iter().any(|h| h.classified)
}

/// What the answer `art` ("gewerbebetrieb" or "freiberuflich") entails.
pub fn folgen(eintraege: &[Value], art: &str) -> Vec<Folge> {
    eintraege
        .iter()
        .filter(|e| e["fuer"] == art)
        .filter_map(|e| {
            Some(Folge {
                key: e["schluessel"].as_str()?.strip_prefix("folge.")?.to_string(),
                text: text(e, "folge"),
                norm: text(e, "norm"),
            })
        })
        .collect()
}

/// The answer of the person, as `taetigkeitsart` takes it; none given is a Rückfrage, never a
/// default (est-fb-003: the field is never preselected).
pub fn antwort(a: &str) -> Result<&'static str, crate::Offen> {
    match a.trim().to_lowercase().as_str() {
        "gewerbe" | "gewerbebetrieb" => Ok("gewerbebetrieb"),
        "freier beruf" | "freiberuflich" => Ok("freiberuflich"),
        _ => Err(crate::offen(
            "taetigkeitsart_fehlt",
            crate::OffenArt::Rueckfrage,
            "Gewerbe oder freier Beruf: gib an, was für diese Tätigkeit gilt; die Folgen beider Antworten und die Fundstellen stehen daneben.",
            "Gewerbe or freier Beruf: state which applies to this activity; the consequences of both answers and the sources are beside it.",
        )),
    }
}
