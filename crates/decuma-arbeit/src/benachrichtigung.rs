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

pub const ANLAESSE: [&str; 8] = [
    "rueckfrage_offen",
    "freigabe_bereit",
    "freigabe_angefragt",
    "frist_naht",
    "webhook_pausiert",
    "uebermittlung_bestaetigt",
    "regel_zurueckgenommen",
    "automatik_pausiert",
];

struct Anlass {
    anlass: &'static str,
    schluessel: String,
    text: String,
    link: Option<String>,
    /// Who: every person, the Inhaber, the Inhaber and those with the Freigabe, or one Account.
    an: An,
}

enum An {
    Alle,
    Inhaber,
    Freigabe,
    Einer(Uuid),
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// The Meldung of the payload by its name, never its id.
fn meldung(v: &Value) -> String {
    decuma_meldung::meldung_name(&s(v, "meldung"))
}

fn anlass(e: &Event) -> Option<Anlass> {
    let p = &e.payload;
    Some(match e.event_type.as_str() {
        "rueckfrage.geoeffnet" => Anlass {
            anlass: "rueckfrage_offen",
            schluessel: s(p, "rueckfrage_id"),
            text: "Eine Rückfrage ist offen.".into(),
            link: Some(format!("#/eingang/{}", s(p, "vorgang_id"))),
            an: An::Alle,
        },
        "freigabe.angefragt" => Anlass {
            anlass: "freigabe_angefragt",
            schluessel: format!("{}:{}", s(p, "meldung"), s(p, "account_id")),
            text: format!(
                "{} bittet um die Freigabe: {}.",
                p.get("name").and_then(Value::as_str).unwrap_or("Ein Teammitglied"),
                meldung(p)
            ),
            link: Some(format!("#/steuern/{}/freigabe", s(p, "meldung"))),
            an: An::Inhaber,
        },
        "frist.erinnerung" => Anlass {
            anlass: "frist_naht",
            schluessel: format!("{}:{}", s(p, "meldung"), s(p, "abgabe_bis")),
            text: format!(
                "{}: Die Frist endet am {}.",
                meldung(p),
                s(p, "abgabe_bis")
                    .parse()
                    .map_or_else(|_| s(p, "abgabe_bis"), |d| decuma_commands::Sprache::De.tag(d))
            ),
            link: Some(format!("#/steuern/{}", s(p, "meldung"))),
            an: An::Einer(p.get("account_id")?.as_str()?.parse().ok()?),
        },
        "meldung.bereit" => Anlass {
            anlass: "freigabe_bereit",
            schluessel: s(p, "meldung"),
            text: format!("{} ist bereit zur Freigabe.", meldung(p)),
            link: Some(format!("#/steuern/{}/freigabe", s(p, "meldung"))),
            an: An::Freigabe,
        },
        "webhook.pausiert" => Anlass {
            anlass: "webhook_pausiert",
            schluessel: e.id.to_string(),
            text: format!("Der Webhook {} wurde nach wiederholten Fehlern pausiert.", s(p, "url")),
            link: Some("#/konto/automatisierung/schnittstellen/webhooks".into()),
            an: An::Inhaber,
        },
        "uebermittlung.ergebnis" if s(p, "ergebnis") == "angenommen" => Anlass {
            anlass: "uebermittlung_bestaetigt",
            schluessel: s(p, "uebermittlung_id"),
            text: format!("{} wurde übermittelt.", meldung(p)),
            link: Some(format!("#/steuern/{}", s(p, "meldung"))),
            an: An::Freigabe,
        },
        // One message for a whole Rücknahme, not one per Storno.
        "regel.zurueckgenommen" => Anlass {
            anlass: "regel_zurueckgenommen",
            schluessel: s(p, "ruecknahme_id"),
            text: format!(
                "Eine Regel wurde zurückgenommen: {} Buchungen storniert, die Vorgänge liegen im Eingang.",
                p.get("anzahl").map(|a| a.to_string()).unwrap_or_default()
            ),
            link: Some(format!("#/konto/automatisierung/regeln/{}", s(p, "regel_id"))),
            an: An::Alle,
        },
        // One message for the whole pause, listing what was paused (D-285).
        "automatik.pausiert" => Anlass {
            anlass: "automatik_pausiert",
            schluessel: e.id.to_string(),
            text: pausiert_text(p),
            link: Some("#/konto/automatisierung/regeln".into()),
            an: An::Inhaber,
        },
        _ => return None,
    })
}

/// What a pause stopped, in one text; the reason `downgrade` is the change to Kostenlos.
fn pausiert_text(p: &Value) -> String {
    let namen = |k: &str| -> Vec<String> {
        p.get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_str().map(String::from))
            .collect()
    };
    let grund = if s(p, "grund") == "downgrade" {
        "mit dem Wechsel zu Kostenlos".to_string()
    } else {
        format!("({})", s(p, "grund"))
    };
    let mut teile = vec![];
    let regeln = namen("regeln");
    if !regeln.is_empty() {
        teile.push(format!("Regeln: {}", regeln.join(", ")));
    }
    teile.extend(namen("serien"));
    teile.extend(namen("fixkosten"));
    if p.get("mahnwesen") == Some(&Value::Bool(true)) {
        teile.push("Automatisches Mahnwesen".into());
    }
    format!(
        "Pausiert {grund}: {}. Nichts wurde gelöscht oder geändert.",
        teile.join("; ")
    )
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

/// The Account's address, switched-off channels and lead time (Account setting set on `db`).
async fn konto(db: &mut PgConnection, a: Uuid) -> Result<(Option<String>, Vec<String>, i32, Vec<Abo>), Error> {
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(a.to_string())
        .execute(&mut *db)
        .await?;
    let email: Option<String> = sqlx::query_scalar("select email from account where account_id = $1")
        .bind(a)
        .fetch_optional(&mut *db)
        .await?;
    let e: Option<(Value, i32)> = sqlx::query_as("select aus, frist_vorlauf_tage from benachrichtigung_einstellung")
        .fetch_optional(&mut *db)
        .await?;
    let (aus, tage) = e.map_or((vec![], 7), |(a, t)| (serde_json::from_value(a).unwrap_or_default(), t));
    let abos: Vec<(String, String, String)> = sqlx::query_as("select endpoint, p256dh, auth from push_abo")
        .fetch_all(&mut *db)
        .await?;
    Ok((
        email,
        aus,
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
                An::Einer(x) => x == id,
            })
            .map(|(id, _)| id)
            .collect();
        let post = self.exec.services.get::<Postausgang>().ok();
        let push = self.exec.services.get::<PushDienst>().ok();
        for an in empfaenger {
            // Unique per recipient, occasion and key: a redelivered Event sends nothing.
            let neu: Option<Uuid> = sqlx::query_scalar(
                "insert into benachrichtigung (mandant_id, id, empfaenger, anlass, schluessel, text, link, erstellt_am)
                 values ($1, $2, $3, $4, $5, $6, $7, $8) on conflict do nothing returning id",
            )
            .bind(e.target.id())
            .bind(Uuid::new_v4())
            .bind(an)
            .bind(a.anlass)
            .bind(&a.schluessel)
            .bind(&a.text)
            .bind(&a.link)
            .bind(self.exec.clock.now())
            .fetch_optional(&mut *tx)
            .await?;
            let Some(id) = neu else { continue };
            let (email, aus, _, abos) = konto(&mut tx, an).await?;
            if let (Some(p), Some(email)) = (&post, email)
                && !aus.contains(&format!("{}.email", a.anlass))
            {
                let n = Nachricht {
                    an: email,
                    betreff: a.text.clone(),
                    text: format!(
                        "{}\n\nIn Decuma ansehen: {}\n",
                        a.text,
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
                let body = json!({ "text": a.text, "link": a.link }).to_string();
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
    pub benachrichtigung_id: Uuid,
    pub anlass: String,
    pub text: String,
    pub link: Option<String>,
    pub erstellt_am: DateTime<Utc>,
    pub gelesen: bool,
}

const SPALTEN: Spalten = Spalten {
    text: &["text"],
    datum: Some("erstellt_am"),
    kategorien: &["anlass", "gelesen"],
    sortierbar: &["erstellt_am"],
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
    const NAME: &'static str = "benachrichtigung.liste";
    const DESCRIPTION: &'static str = "Your notifications in this Mandant (the notification centre behind the bell).";
    const KIND: Kind = Kind::Query;
    type Payload = Listenabfrage;
    type Output = Liste<Benachrichtigung>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Benachrichtigung>, Error> {
        let a = ich(ctx)?;
        #[allow(clippy::type_complexity)]
        let r: Vec<(Uuid, String, String, Option<String>, DateTime<Utc>, bool)> = sqlx::query_as(
            "select id, anlass, text, link, erstellt_am, gelesen_am is not null from benachrichtigung
             where empfaenger = $1 order by erstellt_am desc",
        )
        .bind(a)
        .fetch_all(ctx.db())
        .await?;
        let z = r
            .into_iter()
            .map(
                |(benachrichtigung_id, anlass, text, link, erstellt_am, gelesen)| Benachrichtigung {
                    benachrichtigung_id,
                    anlass,
                    text,
                    link,
                    erstellt_am,
                    gelesen,
                },
            )
            .collect();
        q.anwenden(z, &SPALTEN)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Leer {}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zaehler {
    pub ungelesen: i64,
}

pub struct BZaehler;

impl Command for BZaehler {
    const NAME: &'static str = "benachrichtigung.zaehler";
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
pub struct Gelesen {
    pub gelesen: u64,
}

pub struct BGelesen;

impl Command for BGelesen {
    const NAME: &'static str = "benachrichtigung.gelesen";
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
    pub anlass: String,
    pub email: bool,
    pub push: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Einstellungen {
    pub anlaesse: Vec<Kanaele>,
    pub frist_vorlauf_tage: i32,
}

async fn einstellungen(ctx: &mut Ctx) -> Result<Einstellungen, Error> {
    let e: Option<(Value, i32)> = sqlx::query_as("select aus, frist_vorlauf_tage from benachrichtigung_einstellung")
        .fetch_optional(ctx.db())
        .await?;
    let (aus, tage): (Vec<String>, i32) =
        e.map_or((vec![], 7), |(a, t)| (serde_json::from_value(a).unwrap_or_default(), t));
    Ok(Einstellungen {
        anlaesse: ANLAESSE
            .iter()
            .map(|a| Kanaele {
                anlass: (*a).into(),
                email: !aus.contains(&format!("{a}.email")),
                push: !aus.contains(&format!("{a}.push")),
            })
            .collect(),
        frist_vorlauf_tage: tage,
    })
}

pub struct ELesen;

impl Command for ELesen {
    const NAME: &'static str = "benachrichtigung.einstellungen";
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
#[serde(deny_unknown_fields)]
pub struct SetzenPayload {
    #[serde(default)]
    pub anlaesse: Option<Vec<Kanaele>>,
    #[serde(default)]
    pub frist_vorlauf_tage: Option<i32>,
}

pub struct ESetzen;

impl Command for ESetzen {
    const NAME: &'static str = "benachrichtigung.einstellungen_setzen";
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
        let mut aus = vec![];
        for k in &anlaesse {
            if !k.email {
                aus.push(format!("{}.email", k.anlass));
            }
            if !k.push {
                aus.push(format!("{}.push", k.anlass));
            }
        }
        sqlx::query(
            "insert into benachrichtigung_einstellung (account_id, aus, frist_vorlauf_tage) values ($1, $2, $3)
             on conflict (account_id) do update set aus = $2, frist_vorlauf_tage = $3",
        )
        .bind(a)
        .bind(json!(aus))
        .bind(tage)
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
    const NAME: &'static str = "push.schluessel";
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
    const NAME: &'static str = "push.abonnieren";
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
    const NAME: &'static str = "push.abbestellen";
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

/// The reminder Events that are due and not emitted yet: `frist.erinnerung` when a Frist lies
/// within a person's lead time, `meldung.bereit` when a period ended and is not transmitted.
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
        let (_, _, tage, _) = konto(ctx.db(), a).await?;
        vorlauf.push((a, tage as i64));
    }
    let mut out = vec![];
    for f in fristen {
        let meldung = format!("ustva-{}", f.zeitraum.kennung);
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
                    "frist.erinnerung",
                    json!({ "meldung": meldung, "abgabe_bis": f.abgabe_bis, "account_id": a }),
                ));
            }
        }
        if heute > f.zeitraum.bis {
            out.push(("meldung.bereit", json!({ "meldung": meldung })));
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
pub struct Faellig {
    pub anzahl: usize,
}

/// Whether reminders are due, so that the job writes a log entry only when it emits one.
pub struct FristenFaellig;

impl Command for FristenFaellig {
    const NAME: &'static str = "benachrichtigung.fristen_faellig";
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
    const NAME: &'static str = "benachrichtigung.fristen_pruefen";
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
        };
        let due = exec.query(call(FristenFaellig::NAME)).await;
        if !matches!(&due, Ok(v) if v["anzahl"].as_u64().unwrap_or(0) > 0) {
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
