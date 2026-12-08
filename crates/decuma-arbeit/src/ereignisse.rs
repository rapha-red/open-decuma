//! The event types of the outbox with their typed fields: what a Regel can be triggered by and
//! compare, and the list of Events of the Schnittstellen screen.

use chrono::{DateTime, Utc};
use decuma_commands::bedingung::Feldtyp::{self, Betrag, Datum, Id, Text};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Code, Command, Ctx, Error, Kind, Scope, Sprache};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::PgConnection;

pub struct Typ {
    pub typ: &'static str,
    pub beschreibung: &'static str,
    pub beschreibung_en: &'static str,
    pub felder: &'static [(&'static str, Feldtyp)],
}

const BELEG: &[(&str, Feldtyp)] = &[
    ("vorgang_id", Id),
    ("beleg_id", Id),
    ("aussteller", Text),
    ("brutto", Betrag),
    ("belegdatum", Datum),
    ("leistungsdatum", Datum),
    ("rechnungsnummer", Text),
    ("belegart", Text),
];

pub const TYPEN: &[Typ] = &[
    Typ {
        typ: "case.ready",
        beschreibung: "ein Beleg gelesen wurde",
        beschreibung_en: "a Beleg was read",
        felder: BELEG,
    },
    Typ {
        typ: "beleg_data.corrected",
        beschreibung: "die Belegdaten eines ungebuchten Belegs korrigiert wurden und eine Zeile keine Kategorie hat",
        beschreibung_en: "the Belegdaten of an unbooked Beleg were corrected and a line has no Kategorie",
        felder: BELEG,
    },
    Typ {
        typ: "beleg.reading_failed",
        beschreibung: "das Lesen eines Belegs fehlgeschlagen ist",
        beschreibung_en: "the reading of a Beleg failed",
        felder: &[("beleg_id", Id), ("vorgang_id", Id), ("retryable", Text)],
    },
    Typ {
        typ: "beleg.reading_outcome",
        beschreibung: "ein Lesedienst neben den Feldern etwas gemeldet hat (Rückfrage, kein Beleg, neu aufnehmen, Hinweise)",
        beschreibung_en: "a reading provider reported something beside the fields (question, no Beleg, capture again, flags)",
        felder: &[
            ("beleg_id", Id),
            ("vorgang_id", Id),
            ("outcome", Text),
            ("date_order", Text),
        ],
    },
    Typ {
        typ: "reading.usage",
        beschreibung: "ein Lesedienst Verbrauch gemeldet hat",
        beschreibung_en: "a reading provider reported usage",
        felder: &[
            ("beleg_id", Id),
            ("einheiten", Text),
            ("kosten", Text),
            ("modell", Text),
        ],
    },
    Typ {
        typ: "decision.usage",
        beschreibung: "ein Entscheidungsdienst Verbrauch gemeldet hat",
        beschreibung_en: "a decision provider reported usage",
        // beleg_id for a Beleg, umsatz_id for a Bankumsatz without Beleg.
        felder: &[
            ("beleg_id", Id),
            ("umsatz_id", Id),
            ("einheiten", Text),
            ("kosten", Text),
            ("modell", Text),
        ],
    },
    Typ {
        typ: "question.opened",
        beschreibung: "eine Rückfrage offen ist",
        beschreibung_en: "a Rückfrage is open",
        felder: &[("rueckfrage_id", Id), ("vorgang_id", Id), ("art", Text)],
    },
    Typ {
        typ: "buchung.posted",
        beschreibung: "eine Buchung gebucht wurde",
        beschreibung_en: "a Buchung was booked",
        felder: &[("buchung_id", Id), ("nummer", Text)],
    },
    Typ {
        typ: "open_item.remainder_open",
        beschreibung: "nach einer Zahlung bleibt von einer eigenen Forderung ein Rest bis zur Kleindifferenz",
        beschreibung_en: "after a payment an own Forderung keeps a rest within the Kleindifferenz",
        felder: &[("posten_id", Id), ("rest", Betrag), ("datum", Datum), ("art", Text)],
    },
    Typ {
        typ: "bank_transaction.received",
        beschreibung: "Bankumsätze eingegangen sind",
        beschreibung_en: "bank transactions arrived",
        felder: &[("bankkonto_id", Id), ("anzahl", Text)],
    },
    Typ {
        typ: "bank_transaction.duplicates_marked",
        beschreibung: "doppelt eingelesene Bankumsätze markiert wurden",
        beschreibung_en: "bank transactions read twice were marked",
        felder: &[("bankkonto_id", Id), ("anzahl", Text), ("zurueckgehalten", Text)],
    },
    Typ {
        typ: "bank_transaction.duplicate_unmarked",
        beschreibung: "die Markierung eines doppelt eingelesenen Bankumsatzes zurückgenommen wurde",
        beschreibung_en: "the mark of a bank transaction read twice was taken back",
        felder: &[("umsatz_id", Id)],
    },
    Typ {
        typ: "transmission.result",
        beschreibung: "eine Übermittlung ein Ergebnis hat",
        beschreibung_en: "a transmission has a result",
        felder: &[("meldung", Text), ("ergebnis", Text), ("transferticket", Text)],
    },
    Typ {
        typ: "release.requested",
        beschreibung: "eine Freigabe angefragt wurde",
        beschreibung_en: "a Freigabe was requested",
        felder: &[("meldung", Text), ("account_id", Id), ("name", Text)],
    },
    Typ {
        typ: "access.left",
        beschreibung: "eine Person ihren Zugriff abgegeben hat",
        beschreibung_en: "a person gave up their Zugriff",
        felder: &[("access_id", Id), ("account_id", Id), ("name", Text)],
    },
    Typ {
        typ: "frist.reminder",
        beschreibung: "eine Frist naht",
        beschreibung_en: "a Frist is near",
        felder: &[("meldung", Text), ("abgabe_bis", Datum), ("account_id", Id)],
    },
    Typ {
        typ: "tax_payment.reminder",
        beschreibung: "eine Vorauszahlung fällig wird",
        beschreibung_en: "a Vorauszahlung falls due",
        felder: &[("schluessel", Text), ("due", Datum), ("account_id", Id)],
    },
    Typ {
        typ: "filing.ready",
        beschreibung: "eine Meldung zur Freigabe bereit ist",
        beschreibung_en: "a Meldung is ready for the Freigabe",
        felder: &[("meldung", Text)],
    },
    Typ {
        typ: "bank_connection.expiring",
        beschreibung: "ein Bankzugang in 14 oder 7 Tagen endet",
        beschreibung_en: "a Bankzugang ends in 14 or 7 days",
        felder: &[
            ("bank_connection_id", Id),
            ("aspsp_name", Text),
            ("valid_until", Datum),
            ("days", Text),
        ],
    },
    Typ {
        typ: "bank_connection.failing",
        beschreibung: "ein Bankzugang seit drei Tagen nicht abgerufen werden konnte",
        beschreibung_en: "a Bankzugang could not be read for three days",
        felder: &[("bank_connection_id", Id), ("aspsp_name", Text), ("since", Text)],
    },
    Typ {
        typ: "webhook.paused",
        beschreibung: "ein Webhook pausiert wurde",
        beschreibung_en: "a webhook was paused",
        felder: &[("webhook_id", Id), ("url", Text)],
    },
    Typ {
        typ: "rule.paused",
        beschreibung: "eine Regel pausiert wurde",
        beschreibung_en: "a Regel was paused",
        felder: &[("regel_id", Id), ("name", Text), ("grund", Text)],
    },
    Typ {
        typ: "rule.rolled_back",
        beschreibung: "eine Regel zurückgenommen wurde",
        beschreibung_en: "a Regel was taken back",
        felder: &[
            ("ruecknahme_id", Id),
            ("regel_id", Id),
            ("anzahl", Text),
            ("begruendung", Text),
        ],
    },
    Typ {
        typ: "webhook.message",
        beschreibung: "eine Webhook-Aktion gesendet hat",
        beschreibung_en: "a webhook action has sent",
        felder: &[("webhook_id", Id)],
    },
    Typ {
        typ: "mandant.created",
        beschreibung: "der Mandant angelegt wurde",
        beschreibung_en: "the Mandant was created",
        felder: &[],
    },
    Typ {
        typ: "master_data.changed",
        beschreibung: "Stammdaten geändert wurden",
        beschreibung_en: "master data changed",
        felder: &[],
    },
];

pub fn typ(name: &str) -> Option<&'static Typ> {
    TYPEN.iter().find(|t| t.typ == name)
}

impl Typ {
    pub fn beschreibung(&self, sp: Sprache) -> &'static str {
        sp.pick(self.beschreibung_en, self.beschreibung)
    }
}

/// A field of an Event in words, for the sentence of a Regel and the editor; the name itself
/// when it has no words.
pub fn feld_wort(name: &str, sp: Sprache) -> String {
    let (en, de) = match name {
        "vorgang_id" => ("the Vorgang", "der Vorgang"),
        "beleg_id" => ("the Beleg", "der Beleg"),
        "aussteller" => ("issuer", "Aussteller"),
        "brutto" => ("gross amount", "Bruttobetrag"),
        "belegdatum" => ("date of the Beleg", "Belegdatum"),
        "leistungsdatum" => ("date of service", "Leistungsdatum"),
        "rechnungsnummer" => ("invoice number", "Rechnungsnummer"),
        "belegart" => ("kind of Beleg", "Belegart"),
        "rueckfrage_id" => ("the Rückfrage", "die Rückfrage"),
        "art" => ("kind", "Art"),
        "buchung_id" => ("the Buchung", "die Buchung"),
        "nummer" => ("number", "Nummer"),
        "bankkonto_id" => ("the Bankkonto", "das Bankkonto"),
        "anzahl" => ("count", "Anzahl"),
        "meldung" => ("Meldung", "Meldung"),
        "ergebnis" => ("result", "Ergebnis"),
        "transferticket" => ("Transferticket", "Transferticket"),
        "account_id" => ("the person", "die Person"),
        "name" => ("name", "Name"),
        "abgabe_bis" => ("due date", "Abgabe bis"),
        "schluessel" => ("payment", "Zahlung"),
        "due" => ("due day", "fällig am"),
        "webhook_id" => ("the webhook", "der Webhook"),
        "url" => ("address", "Adresse"),
        "regel_id" => ("the Regel", "die Regel"),
        "grund" => ("reason", "Grund"),
        "ruecknahme_id" => ("the Rücknahme", "die Rücknahme"),
        "begruendung" => ("Begründung", "Begründung"),
        "retryable" => ("may be read again later", "später erneut lesbar"),
        n => return n.to_string(),
    };
    sp.pick(en, de).to_string()
}

fn text(v: &Value) -> Value {
    match v {
        Value::Number(n) => Value::String(n.to_string()),
        Value::Bool(b) => Value::String(b.to_string()),
        other => other.clone(),
    }
}

/// The values of an Event's fields: its payload, plus the records it names (the current
/// Belegdaten of a Beleg). Fields without a value are absent.
pub async fn werte(db: &mut PgConnection, typ: &Typ, payload: &Value) -> Result<Map<String, Value>, Error> {
    let mut w = Map::new();
    for (name, _) in typ.felder {
        if let Some(v) = payload.get(*name).filter(|v| !v.is_null()) {
            w.insert((*name).into(), text(v));
        }
    }
    if let Some(beleg) = payload
        .get("beleg_id")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<Uuid>().ok())
    {
        let felder: Option<Value> = sqlx::query_scalar(
            "select felder from belegdaten where beleg_id = $1 order by erfasst_am desc, nr desc limit 1",
        )
        .bind(beleg)
        .fetch_optional(db)
        .await?;
        if let Some(Value::Object(f)) = felder {
            for (k, v) in f {
                if let Some(x) = v
                    .get("wert")
                    .filter(|x| !x.is_null() && !x.is_object() && !x.is_array())
                {
                    w.entry(k).or_insert_with(|| text(x));
                }
            }
        }
    }
    Ok(w)
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EreignisseFeld")]
pub struct Feld {
    pub name: String,
    /// The field in words, in the language of the request.
    pub label: String,
    #[serde(rename = "type")]
    pub typ: Feldtyp,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct TypInfo {
    #[serde(rename = "type")]
    pub typ: String,
    #[serde(rename = "description")]
    pub beschreibung: String,
    pub felder: Vec<Feld>,
}

pub use decuma_commands::chain::Leer;

pub struct Typen;

impl Command for Typen {
    const NAME: &'static str = "event.types";
    const DESCRIPTION: &'static str =
        "The event types of the outbox with their fields: what a Regel or a webhook can react to.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    type Payload = Leer;
    type Output = Vec<TypInfo>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<TypInfo>, Error> {
        let sp = ctx.sprache;
        Ok(TYPEN
            .iter()
            .map(|t| TypInfo {
                typ: t.typ.into(),
                beschreibung: t.beschreibung(sp).into(),
                felder: t
                    .felder
                    .iter()
                    .map(|(n, ty)| Feld {
                        name: (*n).into(),
                        label: feld_wort(n, sp),
                        typ: *ty,
                    })
                    .collect(),
            })
            .collect())
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ereigniszeile {
    pub event_id: Uuid,
    pub seq: i64,
    #[serde(rename = "type")]
    pub typ: String,
    pub at: DateTime<Utc>,
    /// Over the webhook deliveries: zugestellt, fehlgeschlagen, offen, ohne_webhook.
    pub status: String,
}

const SPALTEN: Spalten = Spalten {
    text: &["type"],
    datum: Some("at"),
    kategorien: &["type", "status"],
    sortierbar: &["seq", "at"],
    csv: None,
};

pub struct EreignisListe;

impl Command for EreignisListe {
    const NAME: &'static str = "event.list";
    const DESCRIPTION: &'static str = "The Events of the Mandant with the state of their webhook deliveries: paged, filtered by type, status and time.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&SPALTEN);
    type Payload = Listenabfrage;
    type Output = Liste<Ereigniszeile>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Ereigniszeile>, Error> {
        #[allow(clippy::type_complexity)]
        let rows: Vec<(Uuid, i64, String, DateTime<Utc>, Option<String>)> = sqlx::query_as(
            "select e.id, e.seq, e.type, e.at,
                    (select case when bool_or(z.status = 'fehlgeschlagen') then 'fehlgeschlagen'
                                 when bool_or(z.status = 'offen') then 'offen' else 'zugestellt' end
                     from webhook_zustellung z where z.event_id = e.id)
             from event e order by e.seq desc",
        )
        .fetch_all(ctx.db())
        .await?;
        let zeilen = rows
            .into_iter()
            .map(|(event_id, seq, typ, at, status)| Ereigniszeile {
                event_id,
                seq,
                typ,
                at,
                status: status.unwrap_or_else(|| "ohne_webhook".into()),
            })
            .collect();
        q.anwenden(zeilen, &SPALTEN)
    }
}

/// The `daten` of an Event as a webhook receives it: the payload, or for `webhook.message` the
/// message the Regel composed.
pub fn daten(typ: &str, payload: &Value) -> Value {
    if typ == "webhook.message" {
        payload.get("data").cloned().unwrap_or(Value::Null)
    } else {
        payload.clone()
    }
}

/// Refuses an Event type that `event.types` does not list.
pub fn typen_pruefen(typen: &[String]) -> Result<(), Error> {
    match typen.iter().find(|t| typ(t).is_none()) {
        Some(t) => Err(Error::new(Code::Validation, format!("unknown event type {t:?}"))
            .de(format!("Unbekannter Ereignistyp {t:?}."))
            .next("Use the types of event.types.")
            .next_de("Nimm die Typen aus der Liste der Ereignistypen (event.types).")),
        None => Ok(()),
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EreignisHolenPayload")]
pub struct HolenPayload {
    /// The `cursor` of the previous answer; absent or 0 starts at the first Event of the Mandant.
    #[serde(default)]
    pub nach: i64,
    /// Only these types (`event.types`); absent or empty: every type.
    #[serde(default)]
    #[serde(rename = "types")]
    pub typen: Vec<String>,
    /// At most this many Events per answer, 1 to 500 (default 100).
    #[serde(default)]
    #[serde(rename = "count")]
    pub anzahl: Option<i64>,
}

/// One Event, the same body a webhook receives.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Ereignis {
    pub id: Uuid,
    #[serde(rename = "type")]
    pub typ: String,
    pub at: DateTime<Utc>,
    #[serde(rename = "data")]
    pub daten: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EreignisHolenOutput")]
pub struct Abgerufen {
    /// Oldest first.
    #[serde(rename = "events")]
    pub ereignisse: Vec<Ereignis>,
    /// Pass it as `nach` to the next call; it moves past every Event read, also past those of
    /// other types, and stays as given when there was nothing new.
    pub cursor: i64,
    /// More Events are waiting: call again at once instead of waiting.
    #[serde(rename = "more")]
    pub mehr: bool,
}

pub struct Holen;

impl Command for Holen {
    const NAME: &'static str = "event.poll";
    const DESCRIPTION: &'static str = "The Events of the Mandant after a cursor, oldest first, with the body a webhook receives: for a harness that polls instead of receiving webhooks.";
    const KIND: Kind = Kind::Query;
    type Payload = HolenPayload;
    type Output = Abgerufen;
    async fn handle(p: HolenPayload, ctx: &mut Ctx) -> Result<Abgerufen, Error> {
        typen_pruefen(&p.typen)?;
        let anzahl = p.anzahl.unwrap_or(100);
        if !(1..=500).contains(&anzahl) || p.nach < 0 {
            return Err(
                Error::new(Code::Validation, "anzahl must be 1 to 500 and nach 0 or more")
                    .de("anzahl muss zwischen 1 und 500 liegen und nach mindestens 0 sein.")
                    .next("Pass anzahl from 1 to 500 and the cursor of the previous answer as nach.")
                    .next_de("Gib anzahl von 1 bis 500 an und als nach den cursor der vorigen Antwort."),
            );
        }
        let oeffentlich: Vec<&str> = TYPEN.iter().map(|t| t.typ).collect();
        // One row past the page tells whether more are waiting; the cursor moves over Events of
        // other types too, so a filtered harness does not read them again.
        let rows: Vec<(i64, Uuid, String, DateTime<Utc>, Value)> =
            sqlx::query_as("select seq, id, type, at, payload from event where seq > $1 order by seq limit $2")
                .bind(p.nach)
                .bind(anzahl + 1)
                .fetch_all(ctx.db())
                .await?;
        let mehr = rows.len() as i64 > anzahl;
        let rows = &rows[..rows.len().min(anzahl as usize)];
        let cursor = rows.last().map_or(p.nach, |r| r.0);
        // An Event naming a payroll row, or telling what was read from a bank statement, only with
        // "Sieht Lohn" (the filter of every read).
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let auszuege = decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?;
        let ereignisse = rows
            .iter()
            .filter(|r| oeffentlich.contains(&r.2.as_str()))
            .filter(|r| !decuma_mandant::richtlinie::ereignis_verborgen(&r.4, &verborgen, &auszuege))
            .filter(|r| p.typen.is_empty() || p.typen.contains(&r.2))
            .map(|(_, id, typ, at, payload)| Ereignis {
                id: *id,
                typ: typ.clone(),
                at: *at,
                daten: daten(typ, payload),
            })
            .collect();
        Ok(Abgerufen {
            ereignisse,
            cursor,
            mehr,
        })
    }
}
