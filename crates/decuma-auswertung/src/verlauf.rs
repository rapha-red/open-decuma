//! The Verlauf: the Command-Log of the Mandant as a list with one sentence per entry, the Actor by
//! name, the object it names; an entry with its Begründung, warnings and, for a change of master
//! data or Belegdaten, the old and the new value. "Kette prüfen" is `verlauf.pruefen`.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Kind, Sprache, Warnung};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct ActorInfo {
    /// human, api_schluessel, regel, agent, system, anonymous.
    pub art: String,
    pub id: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Objekt {
    pub art: String,
    pub id: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Verlaufseintrag {
    pub seq: i64,
    pub zeit: DateTime<Utc>,
    pub actor: ActorInfo,
    /// For the filters: the kind and id of the Actor.
    pub actor_art: String,
    pub actor_id: Option<String>,
    pub command: String,
    pub satz: String,
    pub objekt: Option<Objekt>,
    pub objekt_art: Option<String>,
    /// Every object the entry names ("Verlauf dieses Belegs" filters by one of them).
    pub objekt_id: Vec<String>,
    pub begruendung: Option<String>,
    pub warnungen: Vec<Warnung>,
}

/// One sentence per Command, German and English; others name the Command.
const SAETZE: &[(&str, &str, &str)] = &[
    ("mandant.anlegen", "Mandant created", "Mandant angelegt"),
    ("stammdaten.setzen", "Master data changed", "Stammdaten geändert"),
    ("rechtsform.setzen", "Rechtsform set", "Rechtsform angegeben"),
    (
        "stammdaten.ab_setzen",
        "Master data changed from a date",
        "Stammdaten ab einem Datum geändert",
    ),
    ("person.anlegen", "Person added", "Person hinzugefügt"),
    ("betrieb.anlegen", "Betrieb added", "Betrieb hinzugefügt"),
    (
        "api_schluessel.anlegen",
        "API-Schlüssel created",
        "API-Schlüssel erstellt",
    ),
    (
        "api_schluessel.widerrufen",
        "API-Schlüssel revoked",
        "API-Schlüssel widerrufen",
    ),
    ("mandant.exportieren", "Data exported", "Daten exportiert"),
    ("datei.ablegen", "File stored", "Datei abgelegt"),
    ("beleg.einliefern", "Beleg received", "Beleg eingeliefert"),
    (
        "eingang.einstellungen_setzen",
        "Eingang settings changed",
        "Einstellungen des Eingangs geändert",
    ),
    (
        "belegdaten.korrigieren",
        "Belegdaten corrected",
        "Belegdaten korrigiert",
    ),
    (
        "vorgang.ohne_buchung_erledigen",
        "Vorgang closed without Buchung",
        "Vorgang ohne Buchung erledigt",
    ),
    (
        "beleg.zuordnen",
        "Beleg added to a Buchung",
        "Beleg einer Buchung zugeordnet",
    ),
    ("beleg.zusammenfuehren", "Belege joined", "Belege zusammengeführt"),
    ("rueckfrage.beantworten", "Rückfrage answered", "Rückfrage beantwortet"),
    (
        "rueckfrage.zurueckziehen",
        "Rückfrage withdrawn",
        "Rückfrage zurückgezogen",
    ),
    ("buchung.erfassen", "Beleg booked", "Beleg gebucht"),
    ("buchung.buchen", "Buchung posted", "Buchung gebucht"),
    ("buchung.stornieren", "Buchung reversed", "Buchung storniert"),
    ("buchung.korrigieren", "Buchung corrected", "Buchung korrigiert"),
    ("konto.anlegen", "Own Konto added", "Eigenes Konto angelegt"),
    ("bankkonto.anlegen", "Bankkonto added", "Bankkonto angelegt"),
    ("bankkonto.aendern", "Bankkonto changed", "Bankkonto geändert"),
    ("bankkonto.schliessen", "Bankkonto closed", "Bankkonto geschlossen"),
    ("bankprofil.anlegen", "Bank profile created", "Bankprofil angelegt"),
    ("bankprofil.aendern", "Bank profile changed", "Bankprofil geändert"),
    (
        "bankdatei.importieren",
        "Bank statement imported",
        "Kontoauszug importiert",
    ),
    (
        "bankumsaetze.einliefern",
        "Bank lines delivered",
        "Bankumsätze eingeliefert",
    ),
    ("bankumsatz.zuordnen", "Bankumsatz linked", "Bankumsatz zugeordnet"),
    (
        "bankumsaetze.passende_zuordnen",
        "Matching Bankumsätze linked",
        "Passende Bankumsätze zugeordnet",
    ),
    ("bankumsatz.loesen", "Link of a Bankumsatz ended", "Zuordnung gelöst"),
    ("bankumsatz.klaeren", "Bankumsatz clarified", "Bankumsatz geklärt"),
    ("zahlung.erfassen", "Payment recorded", "Zahlung erfasst"),
    ("meldung.freigeben", "Meldung released", "Meldung freigegeben"),
    ("meldung.uebermitteln", "Übermittlung begun", "Übermittlung begonnen"),
    (
        "meldung.als_uebermittelt_vermerken",
        "Meldung recorded as transmitted",
        "Meldung als übermittelt vermerkt",
    ),
    (
        "meldung.extern_erfassen",
        "Meldung filed elsewhere recorded",
        "Extern abgegebene Meldung erfasst",
    ),
    (
        "organkreis.beantworten",
        "Organkreis answered",
        "Organkreis beantwortet",
    ),
    (
        "sondervorauszahlung.erfassen",
        "Sondervorauszahlung recorded",
        "Sondervorauszahlung erfasst",
    ),
    ("kostenstelle.anlegen", "Kostenstelle created", "Kostenstelle angelegt"),
    (
        "kostenstelle.archivieren",
        "Kostenstelle archived",
        "Kostenstelle archiviert",
    ),
    ("kostenstelle.loeschen", "Kostenstelle deleted", "Kostenstelle gelöscht"),
    ("kontenrahmen.waehlen", "Kontenrahmen chosen", "Kontenrahmen gewählt"),
];

/// Keys that name an object, in the order the first one becomes the entry's object.
const OBJEKTE: &[(&str, &str)] = &[
    ("buchung_id", "buchung"),
    ("storno_id", "buchung"),
    ("beleg_id", "beleg"),
    ("vorgang_id", "vorgang"),
    ("posten_id", "posten"),
    ("umsatz_id", "bankumsatz"),
    ("bankkonto_id", "bankkonto"),
    ("meldung", "meldung"),
    ("kostenstelle_id", "kostenstelle"),
    ("id", "objekt"),
];

fn objekte(command: &str, payload: &Value, result: &Value) -> (Option<Objekt>, Vec<String>) {
    let mut ids = vec![];
    let mut erstes = None;
    for (k, art) in OBJEKTE {
        for v in [result, payload] {
            if let Some(s) = v.get(*k).and_then(Value::as_str) {
                let art = match (*art, command) {
                    ("objekt", c) if c.starts_with("api_schluessel") => "api_schluessel",
                    ("objekt", _) => continue,
                    (a, _) => a,
                };
                if erstes.is_none() {
                    erstes = Some(Objekt {
                        art: art.into(),
                        id: s.into(),
                    });
                }
                if !ids.contains(&s.to_string()) {
                    ids.push(s.to_string());
                }
            }
        }
    }
    if erstes.is_none() && command.starts_with("stammdaten.") {
        erstes = Some(Objekt {
            art: "stammdaten".into(),
            id: String::new(),
        });
    }
    (erstes, ids)
}

type Row = (
    i64,
    DateTime<Utc>,
    sqlx::types::Json<Actor>,
    String,
    Value,
    Value,
    Option<String>,
);

async fn eintraege(ctx: &mut Ctx, seq: Option<i64>) -> Result<Vec<(Verlaufseintrag, Value, Value)>, Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "select seq, at, actor, command, payload, result, begruendung from command_log
         where ($1::bigint is null or seq = $1) order by seq desc",
    )
    .bind(seq)
    .fetch_all(ctx.db())
    .await?;
    let schluessel: BTreeMap<Uuid, String> =
        sqlx::query_as::<_, (Uuid, String)>("select id, bezeichnung from api_schluessel")
            .fetch_all(ctx.db())
            .await?
            .into_iter()
            .collect();
    let ich = match &ctx.actor {
        Actor::Human { account_id } => Some(account_id.0),
        _ => None,
    };
    let sp = ctx.sprache;
    let mut out = vec![];
    for (seq, at, actor, command, payload, result, begruendung) in rows {
        let actor = actor.0;
        let (id, name) = match &actor {
            Actor::Human { account_id } => {
                let a = account_id.0;
                let name = if Some(a) == ich {
                    "du".to_string()
                } else {
                    sp.pick("a person", "eine Person").to_string()
                };
                (Some(a.to_string()), name)
            }
            Actor::ApiSchluessel { id } => (
                Some(id.to_string()),
                format!(
                    "{} {}",
                    sp.pick("API key", "API-Schlüssel"),
                    schluessel.get(id).cloned().unwrap_or_else(|| id.to_string())
                ),
            ),
            Actor::Regel { id } => (Some(id.to_string()), format!("{} {id}", sp.pick("Rule", "Regel"))),
            Actor::Agent { id } => (Some(id.to_string()), format!("Agent {id}")),
            Actor::System { name } => (None, format!("System ({name})")),
            Actor::Anonymous => (None, sp.pick("anonymous", "anonym").to_string()),
        };
        let satz = SAETZE
            .iter()
            .find(|(c, _, _)| *c == command)
            .map(|(_, en, de)| {
                if sp == Sprache::De {
                    de.to_string()
                } else {
                    en.to_string()
                }
            })
            .unwrap_or_else(|| command.clone());
        let (objekt, objekt_id) = objekte(&command, &payload, &result);
        let warnungen: Vec<Warnung> =
            serde_json::from_value(result.get("warnungen").cloned().unwrap_or(Value::Array(vec![])))
                .unwrap_or_default();
        out.push((
            Verlaufseintrag {
                seq,
                zeit: at,
                actor_art: actor.kind().into(),
                actor_id: id.clone(),
                actor: ActorInfo {
                    art: actor.kind().into(),
                    id,
                    name,
                },
                command,
                satz,
                objekt_art: objekt.as_ref().map(|o| o.art.clone()),
                objekt,
                objekt_id,
                begruendung,
                warnungen,
            },
            payload,
            result,
        ));
    }
    Ok(out)
}

const VERLAUF: Spalten = Spalten {
    text: &["satz", "begruendung"],
    datum: Some("zeit"),
    kategorien: &["actor_art", "actor_id", "objekt_art", "objekt_id"],
    sortierbar: &["zeit", "seq"],
    csv: Some(&[
        "seq",
        "zeit",
        "command",
        "satz",
        "actor_art",
        "actor_id",
        "objekt_art",
        "begruendung",
    ]),
};

pub struct VerlaufListe;

impl Command for VerlaufListe {
    const NAME: &'static str = "verlauf.liste";
    const DESCRIPTION: &'static str = "The Verlauf of the Mandant: every entry of the Command-Log, newest first, with the Actor, one sentence and the object; filters by Actor, time and object.";
    const KIND: Kind = Kind::Query;
    type Payload = Listenabfrage;
    type Output = Liste<Verlaufseintrag>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Verlaufseintrag>, Error> {
        let zeilen: Vec<Verlaufseintrag> = eintraege(ctx, None).await?.into_iter().map(|(e, _, _)| e).collect();
        q.anwenden(zeilen, &VERLAUF)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SeqPayload {
    pub seq: i64,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Aenderung {
    pub feld: String,
    pub alt: Value,
    pub neu: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct VerlaufDetail {
    #[serde(flatten)]
    pub eintrag: Verlaufseintrag,
    pub payload: Value,
    pub result: Value,
    pub aenderung: Option<Vec<Aenderung>>,
}

pub struct VerlaufLesen;

impl Command for VerlaufLesen {
    const NAME: &'static str = "verlauf.lesen";
    const DESCRIPTION: &'static str = "One entry of the Verlauf with payload, result, warnings and, for a change of master data or Belegdaten, the old and the new value.";
    const KIND: Kind = Kind::Query;
    type Payload = SeqPayload;
    type Output = VerlaufDetail;
    async fn handle(p: SeqPayload, ctx: &mut Ctx) -> Result<VerlaufDetail, Error> {
        let (eintrag, payload, result) = eintraege(ctx, Some(p.seq)).await?.into_iter().next().ok_or_else(|| {
            Error::new(Code::NotFound, "no such entry of the Verlauf")
                .de("Diesen Eintrag des Verlaufs gibt es nicht.")
                .next("List the Verlauf first (verlauf.liste).")
                .next_de("Lies zuerst den Verlauf (verlauf.liste).")
        })?;
        // Payload and result of a payroll entry are payroll ("Sieht Lohn").
        if decuma_mandant::richtlinie::ist_lohn(&eintrag.command)
            && !decuma_mandant::richtlinie::sieht_lohn(ctx).await?
        {
            return Err(Error::new(
                Code::NotAllowed,
                "this entry of the Verlauf needs the capability lohn, which your Zugriff does not include",
            )
            .de("Dieser Eintrag des Verlaufs braucht das Recht lohn; dein Zugriff enthält es nicht.")
            .next("Ask the Inhaber for the capability.")
            .next_de("den Inhaber um das Recht bitten"));
        }
        let aenderung = match eintrag.command.as_str() {
            "belegdaten.korrigieren" => {
                let neu_id = result
                    .get("belegdaten_id")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<Uuid>().ok());
                match neu_id {
                    Some(id) => {
                        let row: Option<(Value, Option<Value>)> = sqlx::query_as(
                            "select n.felder, a.felder from belegdaten n left join belegdaten a on a.id = n.ersetzt where n.id = $1",
                        )
                        .bind(id)
                        .fetch_optional(ctx.db())
                        .await?;
                        row.map(|(neu, alt)| felder_vergleich(alt.unwrap_or(Value::Null), neu))
                    }
                    None => None,
                }
            }
            c if c.starts_with("stammdaten.") => {
                let mut l = vec![];
                if let Some(m) = payload.as_object() {
                    for (k, neu) in m.iter().filter(|(k, v)| *k != "gueltig_ab" && !v.is_null()) {
                        // The value before this entry: of stammdaten_verlauf for dated fields, of
                        // the previous setting in the log for the plain ones.
                        // stammdaten.setzen records the identity before the change itself (I-26).
                        let alt: Option<Value> = match result.get("vorher").and_then(|v| v.get(k)) {
                            Some(v) => Some(v.clone()),
                            None => sqlx::query_scalar(
                                "select payload->$1 from command_log where command = $2 and seq < $3 and payload ? $1 order by seq desc limit 1",
                            )
                            .bind(k)
                            .bind(c)
                            .bind(p.seq)
                            .fetch_optional(ctx.db())
                            .await?,
                        };
                        l.push(Aenderung {
                            feld: k.clone(),
                            alt: alt.unwrap_or(Value::Null),
                            neu: neu.clone(),
                        });
                    }
                }
                Some(l)
            }
            _ => None,
        };
        Ok(VerlaufDetail {
            eintrag,
            payload,
            result,
            aenderung,
        })
    }
}

/// The fields of two Belegdaten records that differ (`wert` of each field).
fn felder_vergleich(alt: Value, neu: Value) -> Vec<Aenderung> {
    let w = |v: &Value, k: &str| {
        v.get(k)
            .map(|f| f.get("wert").cloned().unwrap_or_else(|| f.clone()))
            .unwrap_or(Value::Null)
    };
    let mut keys: Vec<String> = [&alt, &neu]
        .iter()
        .filter_map(|v| v.as_object())
        .flat_map(|o| o.keys().cloned())
        .collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter_map(|k| {
            let (a, n) = (w(&alt, &k), w(&neu, &k));
            (a != n).then_some(Aenderung {
                feld: k,
                alt: a,
                neu: n,
            })
        })
        .collect()
}
