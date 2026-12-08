//! The reading port for Bescheide: the pages of one Bescheid in, its head and its lines out, each
//! value with the provider's confidence and where it stands on the page. The open build ships only
//! the fake; a provider is the operator's (https://decuma.de/en/docs/developers/ports-hooks). Which
//! Meldung a Bescheid belongs to and how its lines compare is decided by the open layer, never here.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{BoxFuture, ReadError, Seite, Verbrauch};

/// Where a value stands: the page (1-based) and its box as fractions of the page (0 to 1, from
/// the top left corner).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BescheidPosition")]
pub struct Position {
    pub page: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One value read, with the provider's confidence (0 to 1) and its position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BescheidRead{T}")]
pub struct Read<T> {
    pub value: T,
    pub confidence: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
}

/// One line of the Bescheid: `key` is the key of the Bescheid line as `bescheid.record`
/// `angaben.rows` takes it (`zu_versteuerndes_einkommen`, `koerperschaftsteuer`, ...). The label
/// printed on a Bescheid is not prescribed; mapping it to the key is the reader's part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BescheidRow {
    pub key: String,
    pub amount: Read<Decimal>,
}

/// What a reader read of one Bescheid; a value it could not read is absent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BescheidReading {
    /// The Steuerart key (`koerperschaftsteuer`, `gewerbesteuer`, `umsatzsteuer`, `einkommensteuer`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steuerart: Option<Read<String>>,
    /// The year the tax is assessed for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<Read<i32>>,
    /// As printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steuernummer: Option<Read<String>>,
    /// The date of the Bescheid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<Read<NaiveDate>>,
    /// The kind as `bescheid.record` takes it (`jahresbescheid`, `vorauszahlungsbescheid`,
    /// `geaendert`, `gemeinde`, `zinsbescheid`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Read<String>>,
    #[serde(default)]
    pub rows: Vec<BescheidRow>,
    /// What the call consumed, as the provider counts it: the Event `reading.usage`, never shown.
    #[serde(default, skip_serializing)]
    #[schemars(skip)]
    pub verbrauch: Option<Verbrauch>,
}

/// The reading port for Bescheide. `pages` are the pages of one Bescheid in order, a picture as
/// its prepared copy, never one below the quality limits.
pub trait ReadBescheid: Send + Sync {
    fn read_bescheid<'a>(&'a self, pages: &'a [Seite]) -> BoxFuture<'a, Result<BescheidReading, ReadError>>;
}

/// The Bescheid reading port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct BescheidReader(pub Arc<dyn ReadBescheid>);

/// The fake of `decuma dev` and the tests: answers what was set for the hash of the first page,
/// as stored or as prepared (`PUT /dev/bescheid_reading/{hash}`), else an empty reading.
#[derive(Default)]
pub struct BescheidReaderFake(Mutex<HashMap<String, BescheidReading>>);

impl BescheidReaderFake {
    pub fn set(&self, hash: &str, reading: BescheidReading) {
        self.0.lock().expect("fake lock").insert(hash.to_string(), reading);
    }
}

impl ReadBescheid for BescheidReaderFake {
    fn read_bescheid<'a>(&'a self, pages: &'a [Seite]) -> BoxFuture<'a, Result<BescheidReading, ReadError>> {
        let set = self.0.lock().expect("fake lock");
        let r = pages
            .first()
            .and_then(|p| set.get(&p.hash).or_else(|| set.get(&p.stored_hash)))
            .cloned()
            .unwrap_or_default();
        Box::pin(async move { Ok(r) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_fake_answers_what_was_set_for_the_first_page_and_the_reading_survives_json() {
        let reading = BescheidReading {
            steuerart: Some(Read {
                value: "koerperschaftsteuer".into(),
                confidence: 0.98,
                position: Some(Position {
                    page: 1,
                    x: 0.1,
                    y: 0.2,
                    width: 0.3,
                    height: 0.02,
                }),
            }),
            year: Some(Read {
                value: 2025,
                confidence: 0.9,
                position: None,
            }),
            rows: vec![BescheidRow {
                key: "koerperschaftsteuer".into(),
                amount: Read {
                    value: Decimal::new(901800, 2),
                    confidence: 0.8,
                    position: None,
                },
            }],
            ..Default::default()
        };
        let fake = BescheidReaderFake::default();
        fake.set("stored", reading.clone());
        let page = |hash: &str| Seite {
            hash: hash.into(),
            stored_hash: "stored".into(),
            medientyp: "image/jpeg".into(),
            inhalt: vec![],
        };
        let pages = [page("prepared"), page("other")];
        let got = fake.read_bescheid(&pages).await.unwrap();
        assert_eq!(got, reading);
        let json = serde_json::to_value(&got).unwrap();
        assert_eq!(json["rows"][0]["amount"]["value"], "9018.00");
        assert_eq!(serde_json::from_value::<BescheidReading>(json).unwrap(), reading);
        assert_eq!(fake.read_bescheid(&[]).await.unwrap(), BescheidReading::default());
    }
}
