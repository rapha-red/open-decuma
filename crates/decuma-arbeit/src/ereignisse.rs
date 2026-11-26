//! The event types of the outbox with their typed fields: what a Regel can be triggered by and
//! compare, and the list of Events of the Schnittstellen screen.

use chrono::{DateTime, Utc};
use decuma_commands::bedingung::Feldtyp::{self, Betrag, Datum, Id, Text};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Command, Ctx, Error, Kind, Scope, Sprache};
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
        typ: "vorgang.bereit",
        beschreibung: "ein Beleg gelesen wurde",
        beschreibung_en: "a Beleg was read",
        felder: BELEG,
    },
    Typ {
        typ: "lesung.verbrauch",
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
        typ: "entscheidung.verbrauch",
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
        typ: "rueckfrage.geoeffnet",
        beschreibung: "eine Rückfrage offen ist",
        beschreibung_en: "a Rückfrage is open",
        felder: &[("rueckfrage_id", Id), ("vorgang_id", Id), ("art", Text)],
    },
    Typ {
        typ: "buchung.gebucht",
        beschreibung: "eine Buchung gebucht wurde",
        beschreibung_en: "a Buchung was booked",
        felder: &[("buchung_id", Id), ("nummer", Text)],
    },
    Typ {
        typ: "posten.rest_offen",
        beschreibung: "nach einer Zahlung bleibt von einer eigenen Forderung ein Rest bis zur Kleindifferenz",
        beschreibung_en: "after a payment an own Forderung keeps a rest within the Kleindifferenz",
        felder: &[("posten_id", Id), ("rest", Betrag), ("datum", Datum), ("art", Text)],
    },
    Typ {
        typ: "bankumsaetze.eingegangen",
        beschreibung: "Bankumsätze eingegangen sind",
        beschreibung_en: "bank transactions arrived",
        felder: &[("bankkonto_id", Id), ("anzahl", Text)],
    },
    Typ {
        typ: "uebermittlung.ergebnis",
        beschreibung: "eine Übermittlung ein Ergebnis hat",
        beschreibung_en: "a transmission has a result",
        felder: &[("meldung", Text), ("ergebnis", Text), ("transferticket", Text)],
    },
    Typ {
        typ: "freigabe.angefragt",
        beschreibung: "eine Freigabe angefragt wurde",
        beschreibung_en: "a Freigabe was requested",
        felder: &[("meldung", Text), ("account_id", Id), ("name", Text)],
    },
    Typ {
        typ: "frist.erinnerung",
        beschreibung: "eine Frist naht",
        beschreibung_en: "a Frist is near",
        felder: &[("meldung", Text), ("abgabe_bis", Datum), ("account_id", Id)],
    },
    Typ {
        typ: "meldung.bereit",
        beschreibung: "eine Meldung zur Freigabe bereit ist",
        beschreibung_en: "a Meldung is ready for the Freigabe",
        felder: &[("meldung", Text)],
    },
    Typ {
        typ: "webhook.pausiert",
        beschreibung: "ein Webhook pausiert wurde",
        beschreibung_en: "a webhook was paused",
        felder: &[("webhook_id", Id), ("url", Text)],
    },
    Typ {
        typ: "regel.pausiert",
        beschreibung: "eine Regel pausiert wurde",
        beschreibung_en: "a Regel was paused",
        felder: &[("regel_id", Id), ("name", Text), ("grund", Text)],
    },
    Typ {
        typ: "regel.zurueckgenommen",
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
        typ: "webhook.nachricht",
        beschreibung: "eine Webhook-Aktion gesendet hat",
        beschreibung_en: "a webhook action has sent",
        felder: &[("webhook_id", Id)],
    },
    Typ {
        typ: "mandant.angelegt",
        beschreibung: "der Mandant angelegt wurde",
        beschreibung_en: "the Mandant was created",
        felder: &[],
    },
    Typ {
        typ: "stammdaten.geaendert",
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
        "webhook_id" => ("the webhook", "der Webhook"),
        "url" => ("address", "Adresse"),
        "regel_id" => ("the Regel", "die Regel"),
        "grund" => ("reason", "Grund"),
        "ruecknahme_id" => ("the Rücknahme", "die Rücknahme"),
        "begruendung" => ("Begründung", "Begründung"),
        n => return n.to_string(),
    };
    sp.pick(en, de).to_string()
}

fn text(v: &Value) -> Value {
    match v {
        Value::Number(n) => Value::String(n.to_string()),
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
            "select felder from belegdaten where beleg_id = $1 order by erfasst_am desc, id desc limit 1",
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
pub struct Feld {
    pub name: String,
    /// The field in words, in the language of the request.
    pub label: String,
    pub typ: Feldtyp,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct TypInfo {
    pub typ: String,
    pub beschreibung: String,
    pub felder: Vec<Feld>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Leer {}

pub struct Typen;

impl Command for Typen {
    const NAME: &'static str = "ereignis.typen";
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
    pub typ: String,
    pub at: DateTime<Utc>,
    /// Over the webhook deliveries: zugestellt, fehlgeschlagen, offen, ohne_webhook.
    pub status: String,
}

const SPALTEN: Spalten = Spalten {
    text: &["typ"],
    datum: Some("at"),
    kategorien: &["typ", "status"],
    sortierbar: &["seq", "at"],
    csv: None,
};

pub struct EreignisListe;

impl Command for EreignisListe {
    const NAME: &'static str = "ereignis.liste";
    const DESCRIPTION: &'static str = "The Events of the Mandant with the state of their webhook deliveries: paged, filtered by type, status and time.";
    const KIND: Kind = Kind::Query;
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
