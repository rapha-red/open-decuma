//! Notifications (ADR 0030): a consumer of the outbox that tells the persons of a Mandant about
//! the few things that need them, by e-mail and web push, once per occasion; the notification
//! centre; the preferences; the Fristen reminders. Never anything about how a person works.

use chrono::{DateTime, Datelike, Duration, Utc};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::outbox::{Consumer, Event};
use decuma_commands::{Actor, BoxFuture, Call, Code, Command, Ctx, Error, Executor, Kind, Scope, Sprache, Target};
use decuma_core::{MandantId, Uuid};
use decuma_mandant::richtlinie::Rechte;
use decuma_ports::{Nachricht, Postausgang};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;

use crate::webpush::{Abo, PushDienst};

pub const WEB_PUSH: decuma_commands::Flag = decuma_commands::Flag {
    name: "web_push",
    description: "Notifications by web push through the browser vendor's push service (VAPID keys of the operator).",
};

pub const ANLAESSE: [&str; 11] = [
    "rueckfrage_offen",
    "freigabe_bereit",
    "freigabe_angefragt",
    "frist_naht",
    "webhook_pausiert",
    "uebermittlung_bestaetigt",
    "regel_zurueckgenommen",
    "automatik_pausiert",
    "bank_connection.expiring",
    "bank_connection.failing",
    "access.left",
];

/// The occasions that also go out by e-mail unless the person switches them off. Every other one
/// stays in the notification centre until the person switches its e-mail on.
/// A Bankzugang that ends or keeps failing stops the Bankumsätze: by e-mail too.
const EMAIL_VORGABE: [&str; 4] = [
    "frist_naht",
    "uebermittlung_bestaetigt",
    "bank_connection.expiring",
    "bank_connection.failing",
];

fn email_an(anlass: &str, aus: &[String], an: &[String]) -> bool {
    let k = format!("{anlass}.email");
    an.contains(&k) || EMAIL_VORGABE.contains(&anlass) && !aus.contains(&k)
}

struct Anlass {
    anlass: &'static str,
    schluessel: String,
    /// What the text is built from; the centre renders it in the language of the reader.
    daten: Value,
    link: Option<String>,
    /// Who: every person, the Inhaber, the Inhaber and those with the Freigabe, or one Account.
    an: An,
}

enum An {
    Alle,
    Inhaber,
    Freigabe,
    /// The Inhaber and those with the right to manage (Verwalten).
    Verwalten,
    Einer(Uuid),
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// The name of a Meldung by its id for texts that only carry the id: German through the Meldung
/// module, English with the German names of the kinds ("Voranmeldung February 2026").
fn meldung_name(id: &str, sp: Sprache) -> String {
    if sp == Sprache::De {
        return decuma_meldung::meldung_name(id);
    }
    const MONATE: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let Some((art, rest)) = id.split_once('-') else {
        return id.into();
    };
    let art = match art {
        "ustva" => "Voranmeldung",
        "zm" => "Zusammenfassende Meldung",
        "lsta" => "Lohnsteuer-Anmeldung",
        "est" => return format!("Einkommensteuererklärung {rest}"),
        _ => return id.into(),
    };
    let zeit = match rest.split_once('-') {
        Some((j, q)) if q.starts_with(['Q', 'q']) => format!("{} {j}", q.to_uppercase()),
        Some((j, m)) => match m.parse::<usize>() {
            Ok(m @ 1..=12) => format!("{} {j}", MONATE[m - 1]),
            _ => return id.into(),
        },
        None => rest.into(),
    };
    format!("{art} {zeit}")
}

/// The name of a Vorauszahlung of the plan by its key (`vz-koerperschaftsteuer-2027-2` is
/// "Körperschaftsteuer-Vorauszahlung II 2027"); the key itself otherwise.
fn zahlung_name(k: &str) -> String {
    let teile: Vec<&str> = k.split('-').collect();
    let ["vz", steuer, jahr, n] = teile[..] else {
        return k.into();
    };
    let Some(n) = n.parse::<usize>().ok().filter(|n| (1..=4).contains(n)) else {
        return k.into();
    };
    let steuer = match steuer {
        "koerperschaftsteuer" => "Körperschaftsteuer",
        "gewerbesteuer" => "Gewerbesteuer",
        "einkommensteuer" => "Einkommensteuer",
        _ => return k.into(),
    };
    format!("{steuer}-Vorauszahlung {} {jahr}", ["I", "II", "III", "IV"][n - 1])
}

/// The text of a notification in a language, from its occasion and its data.
fn text(anlass: &str, d: &Value, sp: Sprache) -> String {
    let de = sp == Sprache::De;
    let m = meldung_name(&s(d, "meldung"), sp);
    match anlass {
        "rueckfrage_offen" if de => "Eine Rückfrage ist offen.".into(),
        "rueckfrage_offen" => "A Rückfrage is open.".into(),
        "freigabe_angefragt" => {
            let name = d.get("name").and_then(Value::as_str);
            if de {
                format!("{} bittet um die Freigabe: {m}.", name.unwrap_or("Ein Teammitglied"))
            } else {
                format!("{} asks for the Freigabe: {m}.", name.unwrap_or("A team member"))
            }
        }
        // A payment of the plan (`tax_payment.reminder`), under the same occasion and lead time.
        "frist_naht" if d.get("zahlung").is_some() => {
            let bis = s(d, "due");
            let tag = bis.parse().map_or(bis, |t| sp.tag(t));
            let k = s(d, "schluessel");
            // The hint on a missing Vorauszahlungsbescheid (`vzb-<steuerart>-<year>`, vw-zahl-018).
            if let Some((st, jahr)) = k.strip_prefix("vzb-").and_then(|r| r.rsplit_once('-')) {
                let st = zahlung_name(&format!("vz-{st}-{jahr}-1"));
                let st = st.split('-').next().unwrap_or(&st).to_string();
                return if de {
                    format!(
                        "{st} {jahr}: Vorauszahlungsbescheid erfassen oder bestätigen, dass keiner vorliegt (erster Termin {tag})."
                    )
                } else {
                    format!(
                        "{st} {jahr}: record the Vorauszahlungsbescheid or confirm that there is none (first Termin {tag})."
                    )
                };
            }
            let name = zahlung_name(&k);
            if de {
                format!("{name}: fällig am {tag}.")
            } else {
                format!("{name}: due on {tag}.")
            }
        }
        "frist_naht" => {
            let bis = s(d, "abgabe_bis");
            let tag = bis.parse().map_or(bis, |t| sp.tag(t));
            if de {
                format!("{m}: Die Frist endet am {tag}.")
            } else {
                format!("{m}: the Frist ends on {tag}.")
            }
        }
        "freigabe_bereit" if de => format!("{m} ist bereit zur Freigabe."),
        "freigabe_bereit" => format!("{m} is ready for the Freigabe."),
        "webhook_pausiert" if de => format!("Der Webhook {} wurde nach wiederholten Fehlern pausiert.", s(d, "url")),
        "webhook_pausiert" => format!("The webhook {} was paused after repeated failures.", s(d, "url")),
        "uebermittlung_bestaetigt" if de => format!("{m} wurde übermittelt."),
        "uebermittlung_bestaetigt" => format!("{m} was transmitted."),
        "regel_zurueckgenommen" if de => format!(
            "Eine Regel wurde zurückgenommen: {} Buchungen storniert, die Vorgänge liegen im Eingang.",
            s(d, "anzahl")
        ),
        "regel_zurueckgenommen" => format!(
            "A Regel was taken back: {} Buchungen reversed, the Vorgänge are in the Eingang.",
            s(d, "anzahl")
        ),
        "automatik_pausiert" => pausiert_text(d, sp),
        "access.left" if de => format!("{} hat den Zugriff abgegeben.", s(d, "name")),
        "access.left" => format!("{} gave up the Zugriff.", s(d, "name")),
        "bank_connection.expiring" => {
            let bis = s(d, "valid_until");
            let tag = bis.parse().map_or(bis, |t| sp.tag(t));
            let bank = s(d, "aspsp_name");
            if de {
                format!(
                    "Der Bankzugang zu {bank} endet am {tag}. Verbinde die Bank neu, damit die Umsätze weiter kommen."
                )
            } else {
                format!(
                    "The bank access to {bank} ends on {tag}. Connect the bank again to keep the transactions coming."
                )
            }
        }
        "bank_connection.failing" => {
            let bank = s(d, "aspsp_name");
            if de {
                format!(
                    "{bank} konnte seit drei Tagen nicht abgerufen werden. Ruf die Bank einmal selbst ab oder verbinde sie neu."
                )
            } else {
                format!("{bank} could not be read for three days. Read the bank once yourself or connect it again.")
            }
        }
        _ => String::new(),
    }
}

fn anlass(e: &Event) -> Option<Anlass> {
    let p = &e.payload;
    Some(match e.event_type.as_str() {
        // A Rückfrage a fetched Bankumsatz opened (ADR 0058): it waits in the Eingang, no notification.
        "question.opened" if p.get("fetched") == Some(&serde_json::Value::Bool(true)) => return None,
        "question.opened" => Anlass {
            anlass: "rueckfrage_offen",
            schluessel: s(p, "rueckfrage_id"),
            daten: json!({}),
            link: Some(format!("#/eingang/{}", s(p, "vorgang_id"))),
            an: An::Alle,
        },
        "release.requested" => Anlass {
            anlass: "freigabe_angefragt",
            schluessel: format!("{}:{}", s(p, "meldung"), s(p, "account_id")),
            daten: json!({ "meldung": s(p, "meldung"), "name": p.get("name") }),
            link: Some(format!("#/steuern/{}/freigabe", s(p, "meldung"))),
            an: An::Inhaber,
        },
        "frist.reminder" => Anlass {
            anlass: "frist_naht",
            schluessel: format!("{}:{}", s(p, "meldung"), s(p, "abgabe_bis")),
            daten: json!({ "meldung": s(p, "meldung"), "abgabe_bis": s(p, "abgabe_bis") }),
            link: Some(format!("#/steuern/{}", s(p, "meldung"))),
            an: An::Einer(p.get("account_id")?.as_str()?.parse().ok()?),
        },
        "tax_payment.reminder" => Anlass {
            anlass: "frist_naht",
            schluessel: format!("{}:{}", s(p, "schluessel"), s(p, "due")),
            daten: json!({ "zahlung": true, "schluessel": s(p, "schluessel"), "due": s(p, "due") }),
            link: Some("#/steuern/verwaltung/zahlungen".into()),
            an: An::Einer(p.get("account_id")?.as_str()?.parse().ok()?),
        },
        "filing.ready" => Anlass {
            anlass: "freigabe_bereit",
            schluessel: s(p, "meldung"),
            daten: json!({ "meldung": s(p, "meldung") }),
            link: Some(format!("#/steuern/{}/freigabe", s(p, "meldung"))),
            an: An::Freigabe,
        },
        "webhook.paused" => Anlass {
            anlass: "webhook_pausiert",
            schluessel: e.id.to_string(),
            daten: json!({ "url": s(p, "url") }),
            link: Some("#/konto/automatisierung/schnittstellen/webhooks".into()),
            an: An::Inhaber,
        },
        "transmission.result" if s(p, "ergebnis") == "angenommen" => Anlass {
            anlass: "uebermittlung_bestaetigt",
            schluessel: s(p, "uebermittlung_id"),
            daten: json!({ "meldung": s(p, "meldung") }),
            link: Some(format!("#/steuern/{}", s(p, "meldung"))),
            an: An::Freigabe,
        },
        "bank_connection.expiring" => Anlass {
            anlass: "bank_connection.expiring",
            schluessel: format!("{}:{}", s(p, "bank_connection_id"), p.get("days")?),
            daten: json!({ "aspsp_name": s(p, "aspsp_name"), "valid_until": s(p, "valid_until") }),
            link: Some("#/konto/unternehmen/bank".into()),
            an: An::Verwalten,
        },
        "bank_connection.failing" => Anlass {
            anlass: "bank_connection.failing",
            schluessel: format!("{}:{}", s(p, "bank_connection_id"), s(p, "since")),
            daten: json!({ "aspsp_name": s(p, "aspsp_name") }),
            link: Some("#/konto/unternehmen/bank".into()),
            an: An::Verwalten,
        },
        "access.left" => Anlass {
            anlass: "access.left",
            schluessel: s(p, "access_id"),
            daten: json!({ "name": s(p, "name") }),
            link: Some("#/konto/team".into()),
            an: An::Inhaber,
        },
        // One message for a whole Rücknahme, not one per Storno.
        "rule.rolled_back" => Anlass {
            anlass: "regel_zurueckgenommen",
            schluessel: s(p, "ruecknahme_id"),
            daten: json!({ "anzahl": p.get("anzahl").map(|a| a.to_string()).unwrap_or_default() }),
            link: Some(format!("#/konto/automatisierung/regeln/{}", s(p, "regel_id"))),
            an: An::Alle,
        },
        // One message for the whole pause, listing what was paused.
        "automation.paused" => Anlass {
            anlass: "automatik_pausiert",
            schluessel: e.id.to_string(),
            daten: p.clone(),
            link: Some("#/konto/automatisierung/regeln".into()),
            an: An::Inhaber,
        },
        _ => return None,
    })
}

/// What a pause stopped, in one text; the reason `downgrade` is a change of plan.
fn pausiert_text(p: &Value, sp: Sprache) -> String {
    let de = sp == Sprache::De;
    let namen = |k: &str| -> Vec<String> {
        p.get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_str().map(String::from))
            .collect()
    };
    let grund = if s(p, "grund") == "downgrade" {
        if de {
            "mit einem Tarifwechsel"
        } else {
            "with a change of plan"
        }
        .to_string()
    } else {
        format!("({})", s(p, "grund"))
    };
    let mut teile = vec![];
    let regeln = namen("regeln");
    if !regeln.is_empty() {
        teile.push(format!(
            "{}: {}",
            if de { "Regeln" } else { "Rules" },
            regeln.join(", ")
        ));
    }
    teile.extend(namen("serien"));
    teile.extend(namen("fixkosten"));
    if p.get("mahnwesen") == Some(&Value::Bool(true)) {
        teile.push(
            if de {
                "Automatisches Mahnwesen"
            } else {
                "Automatic dunning"
            }
            .into(),
        );
    }
    let teile = teile.join("; ");
    if de {
        format!("Pausiert {grund}: {teile}. Nichts wurde gelöscht oder geändert.")
    } else {
        format!("Paused {grund}: {teile}. Nothing was deleted or changed.")
    }
}

/// The persons of the Mandant of the transaction: (Account, rights; None for the Inhaber).
async fn personen(db: &mut PgConnection) -> Result<Vec<(Uuid, Option<Rechte>)>, Error> {
    let mut out = vec![];
    if let Some(i) = sqlx::query_scalar::<_, Option<Uuid>>("select inhaber_account_id from mandant")
        .fetch_optional(&mut *db)
        .await?
        .flatten()
    {
        out.push((i, None));
    }
    let z: Vec<(Uuid, Value, bool)> =
        sqlx::query_as("select mitglied, rechte, nur_lesen from zugriff where zustand = 'erteilt'")
            .fetch_all(&mut *db)
            .await?;
    for (a, r, nur_lesen) in z {
        let r: Rechte = if nur_lesen {
            Rechte::default()
        } else {
            serde_json::from_value(r).unwrap_or_default()
        };
        out.push((a, Some(r)));
    }
    Ok(out)
}

/// What an Account chose: channels switched off, e-mails switched on, lead time of a Frist.
async fn gewaehlt(db: &mut PgConnection) -> Result<(Vec<String>, Vec<String>, i32), Error> {
    let e: Option<(Value, Value, i32)> =
        sqlx::query_as("select aus, an, frist_vorlauf_tage from benachrichtigung_einstellung")
            .fetch_optional(&mut *db)
            .await?;
    let liste = |v| serde_json::from_value(v).unwrap_or_default();
    Ok(e.map_or((vec![], vec![], 7), |(aus, an, t)| (liste(aus), liste(an), t)))
}

/// The Account's address, chosen channels and lead time (Account setting set on `db`).
#[allow(clippy::type_complexity)]
async fn konto(
    db: &mut PgConnection,
    a: Uuid,
) -> Result<(Option<String>, Vec<String>, Vec<String>, i32, Vec<Abo>), Error> {
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(a.to_string())
        .execute(&mut *db)
        .await?;
    let email: Option<String> = sqlx::query_scalar("select email from account where account_id = $1")
        .bind(a)
        .fetch_optional(&mut *db)
        .await?;
    let (aus, an, tage) = gewaehlt(&mut *db).await?;
    let abos: Vec<(String, String, String)> = sqlx::query_as("select endpoint, p256dh, auth from push_abo")
        .fetch_all(&mut *db)
        .await?;
    Ok((
        email,
        aus,
        an,
        tage,
        abos.into_iter()
            .map(|(endpoint, p256dh, auth)| Abo { endpoint, p256dh, auth })
            .collect(),
    ))
}

pub struct Benachrichtiger {
    pub exec: Executor,
}

impl Benachrichtiger {
    async fn verarbeiten(&self, e: &Event) -> Result<(), Error> {
        let Target::Mandant(_) = e.target else { return Ok(()) };
        let Some(a) = anlass(e) else { return Ok(()) };
        let mut tx = decuma_commands::begin(&self.exec.pool, e.target).await?;
        let empfaenger: Vec<Uuid> = personen(&mut tx)
            .await?
            .into_iter()
            .filter(|(id, r)| match &a.an {
                An::Alle => true,
                An::Inhaber => r.is_none(),
                An::Freigabe => r.is_none_or(|r| r.freigabe),
                An::Verwalten => r.is_none_or(|r| r.verwalten),
                An::Einer(x) => x == id,
            })
            .map(|(id, _)| id)
            .collect();
        let post = self.exec.services.get::<Postausgang>().ok();
        let push = self.exec.services.get::<PushDienst>().ok();
        // E-mail and push go out in German; the notification centre renders its own text in the reader's language.
        let a_text = text(a.anlass, &a.daten, Sprache::De);
        for an in empfaenger {
            // Unique per recipient, occasion and key: a redelivered Event sends nothing.
            let neu: Option<Uuid> = sqlx::query_scalar(
                "insert into benachrichtigung (mandant_id, id, empfaenger, anlass, schluessel, text, link, erstellt_am, daten)
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9) on conflict do nothing returning id",
            )
            .bind(e.target.id())
            .bind(Uuid::new_v4())
            .bind(an)
            .bind(a.anlass)
            .bind(&a.schluessel)
            .bind(&a_text)
            .bind(&a.link)
            .bind(self.exec.clock.now())
            .bind(&a.daten)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(id) = neu else { continue };
            let (email, aus, gewuenscht, _, abos) = konto(&mut tx, an).await?;
            if let (Some(p), Some(email)) = (&post, email)
                && email_an(a.anlass, &aus, &gewuenscht)
            {
                let n = Nachricht {
                    an: email,
                    betreff: a_text.clone(),
                    text: format!(
                        "{}\n\nIn Decuma ansehen: {}\n",
                        a_text,
                        a.link.clone().unwrap_or_default()
                    ),
                    link: a.link.clone(),
                    ..Default::default()
                };
                if p.0.senden(&n).await.is_ok() {
                    sqlx::query("update benachrichtigung set email_gesendet = true where id = $1")
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            if let Some(p) = &push
                && !aus.contains(&format!("{}.push", a.anlass))
            {
                let body = json!({ "text": a_text, "link": a.link }).to_string();
                let mut ok = false;
                for abo in &abos {
                    ok |= p.0.senden(abo, body.as_bytes()).await.is_ok();
                }
                if ok {
                    sqlx::query("update benachrichtigung set push_gesendet = true where id = $1")
                        .bind(id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

impl Consumer for Benachrichtiger {
    fn name(&self) -> &'static str {
        "benachrichtigungen"
    }
    fn deliver<'a>(&'a self, event: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.verarbeiten(event).await.map_err(|e| e.message) })
    }
}

// ---------- notification centre ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Benachrichtigung {
    #[serde(rename = "notification_id")]
    pub benachrichtigung_id: Uuid,
    #[serde(rename = "occasion", alias = "anlass")]
    pub anlass: String,
    pub text: String,
    pub link: Option<String>,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "read")]
    pub gelesen: bool,
}

const SPALTEN: Spalten = Spalten {
    text: &["text"],
    datum: Some("created_at"),
    kategorien: &["occasion", "read"],
    sortierbar: &["created_at"],
    csv: None,
};

fn ich(ctx: &Ctx) -> Result<Uuid, Error> {
    match &ctx.actor {
        Actor::Human { account_id } => Ok(account_id.0),
        _ => {
            Err(Error::new(Code::NotAllowed, "notifications are for persons")
                .de("Benachrichtigungen sind für Menschen."))
        }
    }
}

pub struct BListe;

impl Command for BListe {
    const NAME: &'static str = "notification.list";
    const DESCRIPTION: &'static str = "Your notifications in this Mandant (the notification centre behind the bell).";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&SPALTEN);
    type Payload = Listenabfrage;
    type Output = Liste<Benachrichtigung>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Benachrichtigung>, Error> {
        let a = ich(ctx)?;
        #[allow(clippy::type_complexity)]
        let r: Vec<(Uuid, String, String, Option<String>, DateTime<Utc>, bool, Option<Value>)> = sqlx::query_as(
            "select id, anlass, text, link, erstellt_am, gelesen_am is not null, daten from benachrichtigung
             where empfaenger = $1 order by erstellt_am desc",
        )
        .bind(a)
        .fetch_all(ctx.db())
        .await?;
        let z = r
            .into_iter()
            .map(
                |(benachrichtigung_id, anlass, gespeichert, link, erstellt_am, gelesen, daten)| Benachrichtigung {
                    benachrichtigung_id,
                    // Rows from before the data was kept stay in the German text they were written in.
                    text: daten.map_or(gespeichert, |d| text(&anlass, &d, ctx.sprache)),
                    anlass,
                    link,
                    erstellt_am,
                    gelesen,
                },
            )
            .collect();
        q.anwenden(z, &SPALTEN)
    }
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zaehler {
    #[serde(rename = "unread")]
    pub ungelesen: i64,
}

pub struct BZaehler;

impl Command for BZaehler {
    const NAME: &'static str = "notification.count";
    const DESCRIPTION: &'static str =
        "The number of your unread notifications in this Mandant (the count on the bell).";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Zaehler;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Zaehler, Error> {
        let a = ich(ctx)?;
        Ok(Zaehler {
            ungelesen: sqlx::query_scalar(
                "select count(*) from benachrichtigung where empfaenger = $1 and gelesen_am is null",
            )
            .bind(a)
            .fetch_one(ctx.db())
            .await?,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GelesenPayload {
    /// None: all.
    #[serde(default)]
    pub ids: Option<Vec<Uuid>>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "BenachrichtigungGelesen")]
pub struct Gelesen {
    #[serde(rename = "read")]
    pub gelesen: u64,
}

pub struct BGelesen;

impl Command for BGelesen {
    const NAME: &'static str = "notification.mark_read";
    const DESCRIPTION: &'static str = "Mark your notifications read (the given ones, or all).";
    const FUER_TEAM: bool = true;
    type Payload = GelesenPayload;
    type Output = Gelesen;
    async fn handle(p: GelesenPayload, ctx: &mut Ctx) -> Result<Gelesen, Error> {
        let a = ich(ctx)?;
        let n = sqlx::query(
            "update benachrichtigung set gelesen_am = $2 where empfaenger = $1 and gelesen_am is null
               and ($3::uuid[] is null or id = any($3))",
        )
        .bind(a)
        .bind(ctx.now)
        .bind(p.ids)
        .execute(ctx.db())
        .await?
        .rows_affected();
        Ok(Gelesen { gelesen: n })
    }
}

// ---------- preferences (Account) ----------

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Kanaele {
    #[serde(rename = "occasion", alias = "anlass")]
    pub anlass: String,
    pub email: bool,
    pub push: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "BenachrichtigungEinstellungen")]
pub struct Einstellungen {
    pub anlaesse: Vec<Kanaele>,
    pub frist_vorlauf_tage: i32,
}

async fn einstellungen(ctx: &mut Ctx) -> Result<Einstellungen, Error> {
    let (aus, an, tage) = gewaehlt(ctx.db()).await?;
    Ok(Einstellungen {
        anlaesse: ANLAESSE
            .iter()
            .map(|a| Kanaele {
                anlass: (*a).into(),
                email: email_an(a, &aus, &an),
                push: !aus.contains(&format!("{a}.push")),
            })
            .collect(),
        frist_vorlauf_tage: tage,
    })
}

pub struct ELesen;

impl Command for ELesen {
    const NAME: &'static str = "notification.settings";
    const DESCRIPTION: &'static str =
        "Your notification preferences per occasion and channel, and the lead time of Fristen.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = Einstellungen;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Einstellungen, Error> {
        einstellungen(ctx).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "BenachrichtigungSetzenPayload")]
#[serde(deny_unknown_fields)]
pub struct SetzenPayload {
    #[serde(default)]
    pub anlaesse: Option<Vec<Kanaele>>,
    #[serde(default)]
    pub frist_vorlauf_tage: Option<i32>,
}

pub struct ESetzen;

impl Command for ESetzen {
    const NAME: &'static str = "notification.set_settings";
    const DESCRIPTION: &'static str = "Change your notification preferences.";
    const SCOPE: Scope = Scope::Account;
    type Payload = SetzenPayload;
    type Output = Einstellungen;
    async fn handle(p: SetzenPayload, ctx: &mut Ctx) -> Result<Einstellungen, Error> {
        let a = ich(ctx)?;
        let alt = einstellungen(ctx).await?;
        let anlaesse = p.anlaesse.unwrap_or(alt.anlaesse);
        if let Some(k) = anlaesse.iter().find(|k| !ANLAESSE.contains(&k.anlass.as_str())) {
            return Err(Error::new(Code::Validation, format!("unknown occasion {:?}", k.anlass))
                .de(format!("Unbekannter Anlass {:?}.", k.anlass))
                .next(format!("Use one of {}.", ANLAESSE.join(", ")))
                .next_de(format!("Nimm einen von {}.", ANLAESSE.join(", "))));
        }
        let tage = p.frist_vorlauf_tage.unwrap_or(alt.frist_vorlauf_tage);
        if !(0..=60).contains(&tage) {
            return Err(Error::new(Code::Validation, "frist_vorlauf_tage is 0 to 60")
                .de("frist_vorlauf_tage liegt zwischen 0 und 60."));
        }
        let (mut aus, mut an) = (vec![], vec![]);
        for k in &anlaesse {
            if k.email {
                an.push(format!("{}.email", k.anlass));
            } else {
                aus.push(format!("{}.email", k.anlass));
            }
            if !k.push {
                aus.push(format!("{}.push", k.anlass));
            }
        }
        sqlx::query(
            "insert into benachrichtigung_einstellung (account_id, aus, frist_vorlauf_tage, an) values ($1, $2, $3, $4)
             on conflict (account_id) do update set aus = $2, frist_vorlauf_tage = $3, an = $4",
        )
        .bind(a)
        .bind(json!(aus))
        .bind(tage)
        .bind(json!(an))
        .execute(ctx.db())
        .await?;
        einstellungen(ctx).await
    }
}

// ---------- web push subscriptions (flag web_push) ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct PushSchluessel {
    pub vapid_public_key: String,
}

pub struct PSchluessel;

impl Command for PSchluessel {
    const NAME: &'static str = "push.key";
    const DESCRIPTION: &'static str = "The VAPID public key the browser subscribes with.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Installation;
    const PUBLIC: bool = true;
    const FLAG: Option<&'static str> = Some("web_push");
    type Payload = Leer;
    type Output = PushSchluessel;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<PushSchluessel, Error> {
        Ok(PushSchluessel {
            vapid_public_key: ctx.services.get::<PushDienst>()?.0.schluessel(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AboPayload {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PushId {
    pub push_id: Uuid,
}

pub struct Abonnieren;

impl Command for Abonnieren {
    const NAME: &'static str = "push.subscribe";
    const DESCRIPTION: &'static str = "Register this browser's push subscription for your notifications.";
    const SCOPE: Scope = Scope::Account;
    const FLAG: Option<&'static str> = Some("web_push");
    type Payload = AboPayload;
    type Output = PushId;
    async fn handle(p: AboPayload, ctx: &mut Ctx) -> Result<PushId, Error> {
        let a = ich(ctx)?;
        if !p.endpoint.starts_with("https://") {
            return Err(
                Error::new(Code::Validation, "the endpoint is an https URL").de("Der Endpunkt ist eine https-URL.")
            );
        }
        let id = Uuid::new_v4();
        sqlx::query("insert into push_abo (account_id, id, endpoint, p256dh, auth, erstellt_am) values ($1, $2, $3, $4, $5, $6)")
            .bind(a)
            .bind(id)
            .bind(&p.endpoint)
            .bind(&p.p256dh)
            .bind(&p.auth)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        Ok(PushId { push_id: id })
    }
}

pub struct Abbestellen;

impl Command for Abbestellen {
    const NAME: &'static str = "push.unsubscribe";
    const DESCRIPTION: &'static str = "Remove a push subscription.";
    const SCOPE: Scope = Scope::Account;
    const FLAG: Option<&'static str> = Some("web_push");
    type Payload = PushId;
    type Output = PushId;
    async fn handle(p: PushId, ctx: &mut Ctx) -> Result<PushId, Error> {
        sqlx::query("delete from push_abo where id = $1")
            .bind(p.push_id)
            .execute(ctx.db())
            .await?;
        Ok(p)
    }
}

// ---------- Fristen reminders ----------

/// The Meldung of a Frist by its name (`ustva-2026-Q3`, `zm-2026-Q3`, `est-2025`); none for a Frist
/// that is no Meldung (an Einspruchsfrist), which gets no Meldung reminder.
fn meldung_der_frist(art: &str, kennung: &str) -> Option<String> {
    let vorsilbe = match art {
        "umsatzsteuer_voranmeldung" => "ustva",
        "zusammenfassende_meldung" => "zm",
        "einkommensteuer" => "est",
        _ => return None,
    };
    Some(format!("{vorsilbe}-{kennung}"))
}

#[test]
fn a_zm_is_announced_as_a_zm() {
    let n = meldung_der_frist("zusammenfassende_meldung", "2026-Q3").unwrap();
    assert_eq!(
        decuma_meldung::meldung_name(&n),
        "Zusammenfassende Meldung 3. Quartal 2026"
    );
    assert_eq!(meldung_der_frist("einspruchsfrist", "x"), None);
}

/// The reminder Events that are due and not emitted yet: `frist.reminder` when a Frist lies
/// within a person's lead time, `filing.ready` when a period ended and is not transmitted.
async fn faellig(ctx: &mut Ctx) -> Result<Vec<(&'static str, Value)>, Error> {
    let heute = ctx.heute();
    let mut fristen = vec![];
    for jahr in [heute.year() - 1, heute.year()] {
        let l = <decuma_mandant::fristen::Liste as Command>::handle(
            decuma_mandant::fristen::ListePayload { jahr: Some(jahr) },
            ctx,
        )
        .await?;
        fristen.extend(l.fristen);
    }
    let mut vorlauf = vec![];
    for (a, _) in personen(ctx.db()).await? {
        let (_, _, _, tage, _) = konto(ctx.db(), a).await?;
        vorlauf.push((a, tage as i64));
    }
    let mut out = vec![];
    for f in fristen {
        // A payment of the plan (#218, vw-zahl-017 to -019) or the hint on a missing
        // Vorauszahlungsbescheid: reminded until paid or confirmed; it has no Meldung. Without a
        // SEPA-Lastschriftmandat no later than `remind_on`, whatever the lead time.
        if matches!(
            f.meldungsart.as_str(),
            "vorauszahlung" | "steuerzahlung" | "vorauszahlungsbescheid"
        ) {
            if f.lage != decuma_mandant::fristen::Lage::Erledigt {
                for (a, tage) in &vorlauf {
                    let ab = f.abgabe_bis - Duration::days(*tage);
                    let ab = f.remind_on.map_or(ab, |r| r.min(ab));
                    if heute >= ab && heute <= f.abgabe_bis {
                        out.push((
                            "tax_payment.reminder",
                            json!({ "schluessel": if f.meldungsart == "vorauszahlungsbescheid" { format!("vzb-{}", f.zeitraum.kennung) } else { f.zeitraum.kennung.clone() }, "due": f.abgabe_bis, "account_id": a }),
                        ));
                    }
                }
            }
            continue;
        }
        let Some(meldung) = meldung_der_frist(&f.meldungsart, &f.zeitraum.kennung) else {
            continue;
        };
        let uebermittelt: bool = sqlx::query_scalar("select exists(select 1 from uebermittelt where meldung = $1)")
            .bind(&meldung)
            .fetch_one(ctx.db())
            .await?;
        if uebermittelt {
            continue;
        }
        for (a, tage) in &vorlauf {
            if heute >= f.abgabe_bis - Duration::days(*tage) && heute <= f.abgabe_bis {
                out.push((
                    "frist.reminder",
                    json!({ "meldung": meldung, "abgabe_bis": f.abgabe_bis, "account_id": a }),
                ));
            }
        }
        if heute > f.zeitraum.bis {
            out.push(("filing.ready", json!({ "meldung": meldung })));
        }
    }
    let mut neu = vec![];
    for (t, p) in out {
        if !schon(ctx, t, &p).await? {
            neu.push((t, p));
        }
    }
    Ok(neu)
}

fn nur_system(ctx: &Ctx) -> Result<(), Error> {
    if matches!(ctx.actor, Actor::System { .. }) {
        Ok(())
    } else {
        Err(Error::new(Code::NotAllowed, "the job of the installation runs this")
            .de("Das führt der Dienst der Installation aus."))
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "BenachrichtigungFaellig")]
pub struct Faellig {
    #[serde(rename = "count")]
    pub anzahl: usize,
}

/// Whether reminders are due, so that the job writes a log entry only when it emits one.
pub struct FristenFaellig;

impl Command for FristenFaellig {
    const NAME: &'static str = "notification.fristen_due";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "How many reminder Events of the Fristen are due (the job of the installation).";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Faellig;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Faellig, Error> {
        nur_system(ctx)?;
        Ok(Faellig {
            anzahl: faellig(ctx).await?.len(),
        })
    }
}

/// Emits the due reminder Events, each once (the Event table is the memory).
pub struct FristenPruefen;

impl Command for FristenPruefen {
    const NAME: &'static str = "notification.check_fristen";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Emit the reminder Events of the Fristen that are near and of the periods that ended (the job of the installation).";
    type Payload = Leer;
    type Output = Faellig;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Faellig, Error> {
        nur_system(ctx)?;
        let f = faellig(ctx).await?;
        let anzahl = f.len();
        for (t, p) in f {
            ctx.emit(t, p);
        }
        Ok(Faellig { anzahl })
    }
}

async fn schon(ctx: &mut Ctx, typ: &str, p: &Value) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from event where type = $1 and payload @> $2)")
            .bind(typ)
            .bind(p)
            .fetch_one(ctx.db())
            .await?,
    )
}

/// Runs the Fristen check for every Mandant (the hourly job; tests call it directly).
pub async fn fristen_lauf(exec: &Executor) -> Result<(), Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select id from mandant_verzeichnis")
        .fetch_all(&exec.pool)
        .await?;
    for id in ids {
        let call = |name: &str| Call {
            actor: Actor::System { name: "fristen".into() },
            session: None,
            address: None,
            sprache: Sprache::De,
            target: Target::Mandant(MandantId(id)),
            name: name.into(),
            payload: json!({}),
            idempotency_key: None,
            begruendung: Some("Fristen-Erinnerung".into()),
            origin: None,
        };
        let due = exec.query(call(FristenFaellig::NAME)).await;
        if !matches!(&due, Ok(v) if v["count"].as_u64().unwrap_or(0) > 0) {
            continue;
        }
        let r = exec
            .execute(Call {
                actor: Actor::System { name: "fristen".into() },
                session: None,
                address: None,
                sprache: Sprache::De,
                target: Target::Mandant(MandantId(id)),
                name: FristenPruefen::NAME.into(),
                payload: json!({}),
                idempotency_key: None,
                begruendung: Some("Fristen-Erinnerung".into()),
                origin: None,
            })
            .await;
        if let Err(e) = r {
            tracing::warn!(code = e.code.as_str(), "fristen check failed for a Mandant");
        }
    }
    Ok(())
}

/// The hourly job.
pub async fn fristen_job(exec: Executor) {
    loop {
        let _ = fristen_lauf(&exec).await;
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}

#[test]
fn text_follows_the_language_of_the_reader() {
    let d = json!({ "meldung": "ustva-2026-Q3", "abgabe_bis": "2026-10-12" });
    assert_eq!(
        text("freigabe_bereit", &d, Sprache::De),
        "Voranmeldung 3. Quartal 2026 ist bereit zur Freigabe."
    );
    assert_eq!(
        text("freigabe_bereit", &d, Sprache::En),
        "Voranmeldung Q3 2026 is ready for the Freigabe."
    );
    assert_eq!(
        text("frist_naht", &d, Sprache::En),
        "Voranmeldung Q3 2026: the Frist ends on 12 Oct 2026."
    );
    let h = json!({ "zahlung": true, "schluessel": "vzb-koerperschaftsteuer-2027", "due": "2027-03-10" });
    assert_eq!(
        text("frist_naht", &h, Sprache::De),
        "Körperschaftsteuer 2027: Vorauszahlungsbescheid erfassen oder bestätigen, dass keiner vorliegt (erster Termin 10.03.2027)."
    );
    let z = json!({ "zahlung": true, "schluessel": "vz-koerperschaftsteuer-2027-2", "due": "2027-06-10" });
    assert_eq!(
        text("frist_naht", &z, Sprache::En),
        "Körperschaftsteuer-Vorauszahlung II 2027: due on 10 Jun 2027."
    );
    let m = json!({ "meldung": "zm-2026-02" });
    assert_eq!(
        text("uebermittlung_bestaetigt", &m, Sprache::En),
        "Zusammenfassende Meldung February 2026 was transmitted."
    );
    assert_eq!(
        text("rueckfrage_offen", &json!({}), Sprache::En),
        "A Rückfrage is open."
    );
}
