//! The Verlauf: the Command-Log of the Mandant as a list with one sentence per entry, the Actor by
//! name, the object it names; an entry with its Begründung, warnings and, for a change of master
//! data or Belegdaten, the old and the new value. "Kette prüfen" is `history.check`.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Kind, Origin, Warnung};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct ActorInfo {
    /// human, api_schluessel, regel, agent, system, anonymous.
    #[serde(rename = "kind")]
    pub art: String,
    pub id: Option<String>,
    /// Who acted: always the real Actor.
    pub name: String,
    /// With an origin: its display name and the Actor it came through ("Shop-Sync · über
    /// API-Schlüssel Skript"); the origin is the caller's own statement.
    pub subtitle: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "VerlaufObjekt")]
pub struct Objekt {
    #[serde(rename = "kind")]
    pub art: String,
    pub id: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "Verlaufseintrag")]
pub struct Verlaufseintrag {
    pub seq: i64,
    #[serde(rename = "time")]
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
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
    #[serde(rename = "warnings")]
    pub warnungen: Vec<Warnung>,
    /// The origin the caller set (an automation, an integration), if any.
    pub origin: Option<Origin>,
    /// For the filters: the kind and id of the origin.
    pub origin_kind: Option<String>,
    pub origin_id: Option<String>,
    /// The batch the entry was an item of (`command.batch`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
}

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
    if erstes.is_none() && command.starts_with("master_data.") {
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
    Option<sqlx::types::Json<Origin>>,
    Option<Uuid>,
);

async fn eintraege(ctx: &mut Ctx, seq: Option<i64>) -> Result<Vec<(Verlaufseintrag, Value, Value)>, Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "select seq, at, actor, command, payload, result, begruendung, origin, batch_id from command_log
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
    let regeln: BTreeMap<Uuid, String> = sqlx::query_as::<_, (Uuid, String)>("select id, name from regel")
        .fetch_all(ctx.db())
        .await?
        .into_iter()
        .collect();
    let ich = match &ctx.actor {
        Actor::Human { account_id } => Some(account_id.0),
        _ => None,
    };
    let sp = ctx.sprache;
    // An entry naming a payroll row (a Storno or Korrektur of a payroll Buchung, the link of a
    // Bankumsatz to one) only with "Sieht Lohn"; the payroll Commands themselves are refused by
    // history.get and left out of history.list.
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    // Nor the lines of a bank delivery that pay an employee and became no Bankumsatz.
    let ibans = decuma_mandant::richtlinie::lohn_ibans_verborgen(ctx).await?;
    // Nor what was read from a bank statement.
    let auszuege = decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?;
    let mut out = vec![];
    for (seq, at, actor, command, payload, result, begruendung, origin, batch) in rows {
        let origin = origin.map(|o| o.0);
        if !decuma_mandant::richtlinie::ist_lohn(&command)
            && (decuma_mandant::richtlinie::nennt(&payload, &verborgen)
                || decuma_mandant::richtlinie::nennt(&result, &verborgen)
                || decuma_mandant::richtlinie::nennt_iban(&payload, &ibans)
                || decuma_mandant::richtlinie::nennt_iban(&result, &ibans)
                || (!auszuege.is_empty()
                    && [&payload, &result].into_iter().any(|v| {
                        decuma_mandant::richtlinie::nennt_auszug(v, &auszuege)
                            || decuma_mandant::richtlinie::kontoauszug_darin(v)
                    })))
        {
            continue;
        }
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
            Actor::Regel { id } => (
                Some(id.to_string()),
                match regeln.get(id) {
                    Some(n) => format!("{} „{n}“", sp.pick("Regel", "Regel")),
                    None => sp.pick("a Regel", "eine Regel").to_string(),
                },
            ),
            Actor::Agent { id, .. } => (Some(id.to_string()), sp.pick("an Agent", "ein Agent").to_string()),
            // The internal name of the system task stays in the log, not in the sentence.
            Actor::System { .. } => (None, "System".to_string()),
            Actor::Anonymous => (None, sp.pick("anonymous", "anonym").to_string()),
        };
        let subtitle = origin.as_ref().map(|o| {
            let ueber = if name == "du" {
                sp.pick("you", "dich")
            } else {
                name.as_str()
            };
            format!("{} · {} {ueber}", o.display_name, sp.pick("via", "über"))
        });
        let satz = decuma_commands::bezeichnung::bezeichnung_oder_aktion(&command, sp).to_string();
        // A Regel's run records its trigger as "Regel <id>: Event <id>, Tiefe <n>" (the engine's
        // key against running twice); a person reads which Regel acted, never ids.
        let begruendung = match begruendung {
            Some(b) if b.starts_with("Regel ") && b.contains(": Event ") => {
                let name = b
                    .strip_prefix("Regel ")
                    .and_then(|r| r.split(':').next())
                    .and_then(|id| id.parse::<Uuid>().ok())
                    .and_then(|id| regeln.get(&id));
                Some(match name {
                    Some(n) => format!(
                        "{} „{n}“",
                        sp.pick("Run automatically by the Regel", "Automatisch ausgeführt von der Regel")
                    ),
                    None => sp
                        .pick("Run automatically by a Regel", "Automatisch ausgeführt von einer Regel")
                        .into(),
                })
            }
            b => b,
        };
        let (objekt, objekt_id) = objekte(&command, &payload, &result);
        let warnungen: Vec<Warnung> =
            serde_json::from_value(result.get("warnings").cloned().unwrap_or(Value::Array(vec![]))).unwrap_or_default();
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
                    subtitle,
                },
                command,
                satz,
                objekt_art: objekt.as_ref().map(|o| o.art.clone()),
                objekt,
                objekt_id,
                begruendung,
                warnungen,
                origin_kind: origin.as_ref().map(|o| o.kind.clone()),
                origin_id: origin.as_ref().map(|o| o.id.clone()),
                origin,
                batch_id: batch.map(|b| b.to_string()),
            },
            payload,
            result,
        ));
    }
    Ok(out)
}

const VERLAUF: Spalten = Spalten {
    text: &["satz", "rationale"],
    datum: Some("time"),
    kategorien: &[
        "actor_art",
        "actor_id",
        "objekt_art",
        "objekt_id",
        "origin_kind",
        "origin_id",
        "batch_id",
    ],
    sortierbar: &["time", "seq"],
    csv: Some(&[
        "seq",
        "time",
        "command",
        "satz",
        "actor_art",
        "actor_id",
        "objekt_art",
        "rationale",
    ]),
};

pub struct VerlaufListe;

impl Command for VerlaufListe {
    const NAME: &'static str = "history.list";
    const DESCRIPTION: &'static str = "The history of the Mandant: every entry of the Command-Log, newest first, with the Actor, one sentence and the object; filters by Actor, time and object.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&VERLAUF);
    type Payload = Listenabfrage;
    type Output = Liste<Verlaufseintrag>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Verlaufseintrag>, Error> {
        // A payroll entry only with "Sieht Lohn" (as history.get): it names the payroll Buchungen.
        let lohn = decuma_mandant::richtlinie::sieht_lohn(ctx).await?;
        let zeilen: Vec<Verlaufseintrag> = eintraege(ctx, None)
            .await?
            .into_iter()
            .map(|(e, _, _)| e)
            .filter(|e| lohn || !decuma_mandant::richtlinie::ist_lohn(&e.command))
            .collect();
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
    #[serde(rename = "change")]
    pub aenderung: Option<Vec<Aenderung>>,
}

/// The exports whose result, in the log as well, is the file itself (also under their earlier names).
pub const MIT_DATEIEN: &[&str] = &[
    "datev.export",
    "check.export",
    "datev.exportieren",
    "pruefung.exportieren",
];

pub struct VerlaufLesen;

impl Command for VerlaufLesen {
    const NAME: &'static str = "history.get";
    const DESCRIPTION: &'static str = "One entry of the history with payload, result, warnings and, for a change of master data or Belegdaten, the old and the new value.";
    const KIND: Kind = Kind::Query;
    type Payload = SeqPayload;
    type Output = VerlaufDetail;
    async fn handle(p: SeqPayload, ctx: &mut Ctx) -> Result<VerlaufDetail, Error> {
        let (eintrag, payload, result) = eintraege(ctx, Some(p.seq)).await?.into_iter().next().ok_or_else(|| {
            Error::new(Code::NotFound, "no such entry of the Verlauf")
                .de("Diesen Eintrag des Verlaufs gibt es nicht.")
                .next("List the Verlauf first (history.list).")
                .next_de("Lies zuerst den Verlauf.")
        })?;
        // Payload and result of a payroll entry are payroll ("Sieht Lohn").
        if decuma_mandant::richtlinie::ist_lohn(&eintrag.command)
            && !decuma_mandant::richtlinie::sieht_lohn(ctx).await?
        {
            return Err(Error::new(
                Code::NotAllowed,
                "this entry of the Verlauf needs the right \"Sees payroll\", which your Zugriff does not include",
            )
            .de("Dieser Eintrag des Verlaufs braucht das Recht „Sieht Lohn“; dein Zugriff enthält es nicht.")
            .next("Ask the Inhaber for the capability.")
            .next_de("Bitte den Inhaber um das Recht."));
        }
        let payload = decuma_mandant::richtlinie::ohne_lohnvorlagen(ctx, payload).await?;
        let mut result = decuma_mandant::richtlinie::ohne_lohnvorlagen(ctx, result).await?;
        // The files of an export that holds every Buchung are payroll too.
        if MIT_DATEIEN.contains(&eintrag.command.as_str()) && !decuma_mandant::richtlinie::sieht_lohn(ctx).await? {
            result["files"] = Value::Null;
            result["dateien"] = Value::Null;
        }
        let aenderung = match eintrag.command.as_str() {
            "beleg_data.correct" => {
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
            c if c.starts_with("master_data.") => {
                let mut l = vec![];
                if let Some(m) = payload.as_object() {
                    for (k, neu) in m.iter().filter(|(k, v)| *k != "valid_from" && !v.is_null()) {
                        // The value before this entry: of stammdaten_verlauf for dated fields, of
                        // the previous setting in the log for the plain ones.
                        // master_data.set records the identity before the change itself (I-26).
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
