//! Documents from outside (ADR 0030): the inbound webhook of a Mandant and the Kanal e-mail.
//! Both become an Einlieferung through the same pipeline and checks as an upload. Mails and
//! request bodies are untrusted data: nothing in them is executed and no link is fetched.

use axum::body::Bytes;
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use chrono::{DateTime, Utc};
use decuma_belege::Ablage;
use decuma_buchhaltung::Grenzen;
use decuma_buchhaltung::eingang::{einliefern_kanal, rueckfrage_ohne_beleg};
use decuma_buchhaltung::erfassung::BelegdatenEingabe;
use decuma_commands::{Actor, Call, Code, Command, Ctx, Error, Executor, Freigabeklasse, Kind, Sprache, Target};
use decuma_core::{MandantId, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::mime;

fn sha256(b: &[u8]) -> Vec<u8> {
    Sha256::digest(b).to_vec()
}

/// Only the installation runs this: its receiver or route (or the seed, which is the installation too).
fn nur_system(ctx: &Ctx, _name: &str) -> Result<(), Error> {
    match &ctx.actor {
        Actor::System { .. } => Ok(()),
        _ => Err(
            Error::new(Code::NotAllowed, "only the receiver of the installation runs this")
                .de("Das führt nur der Empfang der Installation aus."),
        ),
    }
}

fn basis(ctx: &Ctx) -> String {
    ctx.services
        .get::<decuma_mandant::Einstellungen>()
        .map(|e| e.basis().to_string())
        .unwrap_or_default()
}

pub use decuma_commands::chain::Leer;

// ---------- inbound webhook ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct EingangNeu {
    pub url: String,
    /// The secret, shown once: `Authorization: Bearer <geheimnis>`.
    #[serde(rename = "secret")]
    pub geheimnis: String,
}

pub struct WebhookAnlegen;

impl Command for WebhookAnlegen {
    const NAME: &'static str = "inbox_webhook.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Create or rotate the inbound webhook of the Mandant; the secret is shown once.";
    const SECRET: &'static [&'static str] = &["secret"];
    type Payload = Leer;
    type Output = EingangNeu;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<EingangNeu, Error> {
        crate::schluessel_klasse(ctx, Some(Freigabeklasse::LedgerWrite)).await?;
        let g = format!("dwi_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        sqlx::query(
            "insert into eingang_webhook (mandant_id, geheimnis_hash, erstellt_am) values ($1, $2, $3)
             on conflict (mandant_id) do update set geheimnis_hash = $2, rotiert_am = $3",
        )
        .bind(ctx.target.id())
        .bind(sha256(g.as_bytes()))
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(EingangNeu {
            url: format!("{}/v1/inbox/{}", basis(ctx), ctx.target.id()),
            geheimnis: g,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Fehlversuch {
    pub at: DateTime<Utc>,
    #[serde(rename = "reason")]
    pub grund: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EingangInfo {
    pub url: String,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "rotated_at")]
    pub rotiert_am: Option<DateTime<Utc>>,
    #[serde(rename = "failed_attempts")]
    pub fehlversuche: Vec<Fehlversuch>,
}

pub struct WebhookLesen;

impl Command for WebhookLesen {
    const NAME: &'static str = "inbox_webhook.get";
    const DESCRIPTION: &'static str =
        "The inbound webhook of the Mandant (without its secret) and the last refused requests.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Option<EingangInfo>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Option<EingangInfo>, Error> {
        let row: Option<(DateTime<Utc>, Option<DateTime<Utc>>)> =
            sqlx::query_as("select erstellt_am, rotiert_am from eingang_webhook")
                .fetch_optional(ctx.db())
                .await?;
        let Some((erstellt_am, rotiert_am)) = row else {
            return Ok(None);
        };
        let f: Vec<(DateTime<Utc>, String)> = sqlx::query_as(
            "select at, message from command_attempt where command = 'inbox.deliver_webhook' order by at desc limit 20",
        )
        .fetch_all(ctx.db())
        .await?;
        Ok(Some(EingangInfo {
            url: format!("{}/v1/inbox/{}", basis(ctx), ctx.target.id()),
            erstellt_am,
            rotiert_am,
            fehlversuche: f.into_iter().map(|(at, grund)| Fehlversuch { at, grund }).collect(),
        }))
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WebhookPayload {
    #[serde(rename = "media_type")]
    pub medientyp: String,
    /// The body, base64; kept out of the Command-Log.
    #[serde(rename = "content")]
    pub inhalt: String,
    /// SHA-256 of the body, hex: the same key with another body is an idempotency conflict.
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Strukturiert {
    #[serde(default)]
    beleg: Option<BelegdatenEingabe>,
    #[serde(default)]
    bankumsaetze: Option<Value>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "WebhookEingeliefert")]
pub struct Eingeliefert {
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Option<Uuid>,
    pub beleg_ids: Vec<Uuid>,
    /// The result of bank_transaction.deliver for a delivery of Bankumsätze.
    #[serde(rename = "bank_transactions")]
    pub bankumsaetze: Option<Value>,
}

fn ungueltig(en: &str, de: &str) -> Error {
    Error::new(Code::Validation, en)
        .de(de)
        .next("Send one document with its Content-Type, or JSON {beleg: ...} or {bankumsaetze: ...}.")
        .next_de("Schick ein Dokument mit seinem Content-Type oder JSON {beleg: ...} oder {bankumsaetze: ...}.")
}

/// What the route `POST /v1/inbox/{mandant_id}` runs after the secret matched.
pub struct WebhookEinliefern;

impl Command for WebhookEinliefern {
    const NAME: &'static str = "inbox.deliver_webhook";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str =
        "A request of the inbound webhook becomes a delivery (the route of the installation only).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["content"];
    type Payload = WebhookPayload;
    type Output = Eingeliefert;
    async fn handle(p: WebhookPayload, ctx: &mut Ctx) -> Result<Eingeliefert, Error> {
        nur_system(ctx, "eingang_webhook")?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(p.inhalt.as_bytes())
            .map_err(|_| ungueltig("inhalt is not base64", "inhalt ist kein base64."))?;
        let grenzen = ctx.services.get::<Grenzen>().map(|g| (*g).clone()).unwrap_or_default();
        let schluessel = ctx.idempotency_key.clone().unwrap_or_else(|| p.sha256.clone());
        let ablage = ctx.services.get::<Ablage>()?;
        if p.medientyp == "application/json" {
            if bytes.len() > grenzen.max_bytes {
                return Err(ungueltig("the body is over the limit", "Der Inhalt ist zu groß."));
            }
            let s: Strukturiert = serde_json::from_slice(&bytes).map_err(|e| {
                ungueltig(
                    &format!("the JSON does not fit: {e}"),
                    &format!("Das JSON passt nicht: {e}"),
                )
            })?;
            if let Some(b) = s.bankumsaetze {
                let r = ctx.ausfuehren("bank_transaction.deliver", b, None).await?;
                return Ok(Eingeliefert {
                    einlieferung_id: r
                        .get("einlieferung_id")
                        .and_then(Value::as_str)
                        .and_then(|x| x.parse().ok()),
                    beleg_ids: vec![],
                    bankumsaetze: Some(r),
                });
            }
            let Some(beleg) = s.beleg else {
                return Err(ungueltig(
                    "neither beleg nor bankumsaetze",
                    "Weder beleg noch bankumsaetze.",
                ));
            };
            let hash = ablage.ablegen(ctx, bytes, "application/json").await?.to_vec();
            let (e, ids) = einliefern_kanal(
                ctx,
                "webhook",
                &schluessel,
                std::slice::from_ref(&hash),
                std::slice::from_ref(&hash),
                Some(&beleg.felder()),
            )
            .await?;
            return Ok(Eingeliefert {
                einlieferung_id: Some(e),
                beleg_ids: ids,
                bankumsaetze: None,
            });
        }
        grenzen.pruefen(&p.medientyp, &bytes)?;
        let hash = ablage.store_page(ctx, bytes, &p.medientyp).await?.0.to_vec();
        let (e, ids) = einliefern_kanal(
            ctx,
            "webhook",
            &schluessel,
            std::slice::from_ref(&hash),
            std::slice::from_ref(&hash),
            None,
        )
        .await?;
        Ok(Eingeliefert {
            einlieferung_id: Some(e),
            beleg_ids: ids,
            bankumsaetze: None,
        })
    }
}

fn falsches_geheimnis() -> Error {
    Error::new(
        Code::NotAuthenticated,
        "the secret of the inbound webhook does not match",
    )
    .de("Das Geheimnis des Eingangs-Webhooks passt nicht.")
    .next("Send the current secret as Authorization: Bearer <geheimnis>; rotate it with inbox_webhook.create.")
    .next_de("Schick das aktuelle Geheimnis als Authorization: Bearer <geheimnis>.")
}

/// `POST /v1/inbox/{mandant_id}`: checks the secret (a wrong one is recorded as an attempt,
/// without body or secret), then runs `inbox.deliver_webhook` with the request's key.
pub async fn route(exec: &Executor, mandant: &str, headers: &HeaderMap, body: Bytes) -> Response {
    let sprache = decuma_api::accept_language(headers).unwrap_or_default();
    let Ok(m) = mandant.parse::<Uuid>() else {
        return decuma_api::problem(&falsches_geheimnis(), sprache, false);
    };
    let target = Target::Mandant(MandantId(m));
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .trim();
    let gespeichert: Result<Option<Vec<u8>>, Error> = async {
        let mut tx = decuma_commands::begin(&exec.pool, target).await?;
        Ok(sqlx::query_scalar("select geheimnis_hash from eingang_webhook")
            .fetch_optional(&mut *tx)
            .await?)
    }
    .await;
    let gespeichert = match gespeichert {
        Ok(g) => g,
        Err(e) => return decuma_api::problem(&e, sprache, false),
    };
    let Some(hash) = gespeichert else {
        return decuma_api::problem(&falsches_geheimnis(), sprache, false);
    };
    // Digests of a random secret, compared in constant time all the same.
    let probe = sha256(bearer.as_bytes());
    let gleich = hash.len() == probe.len() && hash.iter().zip(&probe).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0;
    if !gleich {
        let _ = async {
            let mut tx = decuma_commands::begin(&exec.pool, target).await?;
            // An unauthenticated caller writes at most one attempt per sender and hour.
            let von = headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(|v| format!("von {}", v.trim()))
                .unwrap_or_else(|| "von unbekannt".into());
            let jetzt = exec.clock.now();
            sqlx::query(
                "insert into command_attempt (id, mandant_id, at, actor, command, payload, begruendung, code, message)
                 select $1, $2, $3, $4, 'inbox.deliver_webhook', '{}', $5, 'not_authenticated', 'falsches Geheimnis'
                 where not exists (select 1 from command_attempt where command = 'inbox.deliver_webhook'
                   and code = 'not_authenticated' and begruendung = $5 and at > $3 - interval '1 hour')",
            )
            .bind(Uuid::new_v4())
            .bind(m)
            .bind(jetzt)
            .bind(json!({ "kind": "system", "name": "eingang_webhook" }))
            .bind(&von)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok::<_, Error>(())
        }
        .await;
        return decuma_api::problem(&falsches_geheimnis(), sprache, false);
    }
    let Some(key) = headers.get(decuma_api::IDEMPOTENCY_KEY).and_then(|v| v.to_str().ok()) else {
        return decuma_api::problem(
            &Error::new(Code::Validation, "an inbound request needs an Idempotency-Key")
                .de("Eine Einlieferung braucht einen Idempotency-Key.")
                .next("Send the header Idempotency-Key, the same for a repeated request.")
                .next_de("Schick den Header Idempotency-Key, bei einer Wiederholung denselben."),
            sprache,
            false,
        );
    };
    let medientyp = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or_default().trim().to_ascii_lowercase())
        .unwrap_or_default();
    let call = Call {
        actor: Actor::System {
            name: "eingang_webhook".into(),
        },
        session: None,
        address: None,
        sprache,
        target,
        name: WebhookEinliefern::NAME.into(),
        payload: json!({
            "media_type": medientyp,
            "content": base64::engine::general_purpose::STANDARD.encode(&body),
            "sha256": hex::encode(sha256(&body)),
        }),
        idempotency_key: Some(key.to_string()),
        begruendung: Some("Eingangs-Webhook".into()),
        origin: None,
    };
    match exec.execute(call).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => decuma_api::problem(&e, sprache, false),
    }
}

// ---------- e-mail ----------

/// The receiving domain (`DECUMA_EMAIL_DOMAIN`) and the size limit (`DECUMA_EMAIL_MAX_MB`,
/// default 30).
#[derive(Clone, Debug)]
pub struct EmailEmpfang {
    pub domain: Option<String>,
    pub max_bytes: usize,
    /// The authserv-id of a trusted relay in front of the receiver whose
    /// `Authentication-Results` count (`DECUMA_EMAIL_AUTHSERV_ID`); none: no mail is
    /// authenticated, and a Regel never acts alone on a Beleg that came by mail.
    pub authserv_id: Option<String>,
}

impl EmailEmpfang {
    pub fn from_env() -> Result<Self, String> {
        let mb = match std::env::var("DECUMA_EMAIL_MAX_MB")
            .ok()
            .filter(|v| !v.trim().is_empty())
        {
            Some(v) => v
                .trim()
                .parse::<usize>()
                .map_err(|_| format!("DECUMA_EMAIL_MAX_MB: {v:?} is no number"))?,
            None => 30,
        };
        Ok(Self {
            domain: std::env::var("DECUMA_EMAIL_DOMAIN")
                .ok()
                .map(|d| d.trim().to_ascii_lowercase())
                .filter(|d| !d.is_empty()),
            max_bytes: mb * 1024 * 1024,
            authserv_id: std::env::var("DECUMA_EMAIL_AUTHSERV_ID")
                .ok()
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty()),
        })
    }
}

fn empfang(ctx: &Ctx) -> Option<EmailEmpfang> {
    ctx.services.get::<EmailEmpfang>().ok().map(|e| (*e).clone())
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EmailNachricht {
    pub nachricht_id: Uuid,
    pub message_id: String,
    pub von: String,
    #[serde(rename = "subject")]
    pub betreff: Option<String>,
    #[serde(rename = "received_at")]
    pub empfangen_am: DateTime<Utc>,
    /// angenommen or abgelehnt.
    #[serde(rename = "result")]
    pub ergebnis: String,
    /// absender_nicht_erlaubt, ohne_anhang or zu_gross.
    #[serde(rename = "reason")]
    pub grund: Option<String>,
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Option<Uuid>,
    pub beleg_ids: Vec<Uuid>,
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
    #[serde(rename = "warnings")]
    pub warnungen: Vec<decuma_commands::Warnung>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EmailEinstellungen {
    #[serde(rename = "address")]
    pub adresse: Option<String>,
    #[serde(rename = "sender")]
    pub absender: Vec<String>,
    #[serde(rename = "messages")]
    pub nachrichten: Vec<EmailNachricht>,
    /// For a self-hosted installation: what the domain entry needs.
    pub betreiber_hinweis: String,
}

type NRow = (
    Uuid,
    String,
    String,
    Option<String>,
    DateTime<Utc>,
    String,
    Option<String>,
    Option<Uuid>,
    Vec<Uuid>,
    Option<Uuid>,
    Option<Value>,
);

fn nachricht(r: NRow, s: Sprache) -> EmailNachricht {
    let (
        nachricht_id,
        message_id,
        von,
        betreff,
        empfangen_am,
        ergebnis,
        grund,
        einlieferung_id,
        beleg_ids,
        rueckfrage_id,
        refusal,
    ) = r;
    let warnungen = if let Some(x) = refusal {
        // The reason the installation's policy gave; the sender heard only a neutral refusal.
        vec![decuma_commands::Warnung {
            code: "refused_by_policy".into(),
            text: s
                .pick(
                    x["en"].as_str().unwrap_or_default(),
                    x["de"].as_str().or(x["en"].as_str()).unwrap_or_default(),
                )
                .into(),
            next_command: None,
        }]
    } else if grund.as_deref() == Some("absender_nicht_erlaubt") {
        vec![decuma_commands::Warnung {
            code: "absender_nicht_erlaubt".into(),
            text: s
                .pick(
                    &format!("{von} is not on the list of accepted senders."),
                    &format!("{von} steht nicht in der Liste der erlaubten Absender."),
                )
                .into(),
            next_command: None,
        }]
    } else {
        vec![]
    };
    EmailNachricht {
        nachricht_id,
        message_id,
        von,
        betreff,
        empfangen_am,
        ergebnis,
        grund,
        einlieferung_id,
        beleg_ids,
        rueckfrage_id,
        warnungen,
    }
}

const N_SQL: &str =
    "id, message_id, von, betreff, empfangen_am, ergebnis, grund, einlieferung_id, beleg_ids, rueckfrage_id, refusal";

pub struct EmailLesen;

impl Command for EmailLesen {
    const NAME: &'static str = "email_inbound.get";
    const DESCRIPTION: &'static str =
        "The e-mail address of the Mandant for Belege, the accepted senders and the last messages with their result.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = EmailEinstellungen;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<EmailEinstellungen, Error> {
        let row: Option<(String, Vec<String>)> = sqlx::query_as("select adresse, absender from email_adresse")
            .fetch_optional(ctx.db())
            .await?;
        let rows: Vec<NRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select {N_SQL} from email_nachricht order by empfangen_am desc limit 50"
        )))
        .fetch_all(ctx.db())
        .await?;
        let s = ctx.sprache;
        let e = empfang(ctx);
        let domain = e.as_ref().and_then(|e| e.domain.clone());
        Ok(EmailEinstellungen {
            adresse: match (&row, &domain) {
                (Some((a, _)), Some(d)) => Some(format!("{a}@{d}")),
                _ => None,
            },
            absender: row.map(|r| r.1).unwrap_or_default(),
            nachrichten: rows.into_iter().map(|r| nachricht(r, s)).collect(),
            betreiber_hinweis: s
                .pick(
                    "The receiving domain needs an MX record pointing to this host, and the host must accept connections on port 25 (DECUMA_EMAIL_INBOUND, DECUMA_EMAIL_DOMAIN).",
                    "Die Empfangsdomain braucht einen MX-Eintrag auf diesen Host, und der Host muss Verbindungen auf Port 25 annehmen (DECUMA_EMAIL_INBOUND, DECUMA_EMAIL_DOMAIN).",
                )
                .into(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdressePayload {
    /// The readable part before the random one (default: from the Mandant's name).
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Adresse {
    #[serde(rename = "address")]
    pub adresse: String,
}

fn kurz(s: &str) -> String {
    let t: String = s
        .to_lowercase()
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('ß', "ss")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let t: Vec<&str> = t.split('-').filter(|x| !x.is_empty()).collect();
    let t = t.join("-");
    let t: String = t.chars().take(20).collect();
    if t.is_empty() {
        "belege".into()
    } else {
        t.trim_end_matches('-').to_string()
    }
}

pub struct AdresseAnlegen;

impl Command for AdresseAnlegen {
    const NAME: &'static str = "email_inbound.create_address";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Create or rotate the e-mail address of the Mandant for Belege (name plus a random part); the old address is refused from then on.";
    type Payload = AdressePayload;
    type Output = Adresse;
    async fn handle(p: AdressePayload, ctx: &mut Ctx) -> Result<Adresse, Error> {
        crate::schluessel_klasse(ctx, Some(Freigabeklasse::LedgerWrite)).await?;
        let Some(domain) = empfang(ctx).and_then(|e| e.domain) else {
            return Err(Error::new(Code::Conflict, "this installation receives no e-mail")
                .de("Diese Installation empfängt keine E-Mails.")
                .next("The operator sets DECUMA_EMAIL_DOMAIN and DECUMA_EMAIL_INBOUND.")
                .next_de("Der Betreiber setzt DECUMA_EMAIL_DOMAIN und DECUMA_EMAIL_INBOUND."));
        };
        let name = match p.name {
            Some(n) => n,
            None => {
                sqlx::query_scalar("select anzeigename from mandant")
                    .fetch_one(ctx.db())
                    .await?
            }
        };
        let lokal = format!("{}-{}", kurz(&name), &Uuid::new_v4().simple().to_string()[..12]);
        let alt: Option<String> = sqlx::query_scalar("select adresse from email_adresse")
            .fetch_optional(ctx.db())
            .await?;
        if let Some(a) = alt {
            sqlx::query("delete from empfangsadresse where adresse = $1")
                .bind(a)
                .execute(ctx.db())
                .await?;
        }
        sqlx::query(
            "insert into email_adresse (mandant_id, adresse, erstellt_am) values ($1, $2, $3)
             on conflict (mandant_id) do update set adresse = $2, erstellt_am = $3",
        )
        .bind(ctx.target.id())
        .bind(&lokal)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        sqlx::query("insert into empfangsadresse (adresse, mandant) values ($1, $2)")
            .bind(&lokal)
            .bind(ctx.target.id())
            .execute(ctx.db())
            .await?;
        Ok(Adresse {
            adresse: format!("{lokal}@{domain}"),
        })
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AbsenderPayload {
    /// Addresses or `@domain`; empty means everyone.
    #[serde(rename = "sender")]
    pub absender: Vec<String>,
}

pub struct AbsenderSetzen;

impl Command for AbsenderSetzen {
    const NAME: &'static str = "email_inbound.set_sender";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str =
        "Set the senders whose mail the address accepts (addresses or @domain); empty means everyone.";
    type Payload = AbsenderPayload;
    type Output = AbsenderPayload;
    async fn handle(p: AbsenderPayload, ctx: &mut Ctx) -> Result<AbsenderPayload, Error> {
        crate::schluessel_klasse(ctx, Some(Freigabeklasse::LedgerWrite)).await?;
        let a: Vec<String> = p
            .absender
            .iter()
            .map(|x| x.trim().to_lowercase())
            .filter(|x| !x.is_empty())
            .collect();
        let n = sqlx::query("update email_adresse set absender = $1")
            .bind(&a)
            .execute(ctx.db())
            .await?
            .rows_affected();
        if n == 0 {
            return Err(Error::new(Code::Conflict, "the Mandant has no e-mail address yet")
                .de("Für den Eingang gibt es noch keine E-Mail-Adresse.")
                .next("Create it first (email_inbound.create_address).")
                .next_de("Lege sie zuerst an."));
        }
        Ok(AbsenderPayload { absender: a })
    }
}

/// The address inside `Name <a@b>` or a bare address, lower-case.
pub fn adresse_von(s: &str) -> String {
    let s = s.trim();
    let a = match (s.rfind('<'), s.rfind('>')) {
        (Some(i), Some(j)) if i < j => &s[i + 1..j],
        _ => s,
    };
    a.trim().to_lowercase()
}

pub fn erlaubt(liste: &[String], von: &str) -> bool {
    liste.is_empty()
        || liste
            .iter()
            .any(|a| a == von || (a.starts_with('@') && von.ends_with(a.as_str())))
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmpfangenPayload {
    /// The local part of the recipient address.
    pub an: String,
    pub von: String,
    /// The raw message, base64; kept out of the Command-Log (empty when refused before DATA).
    #[serde(default)]
    #[serde(rename = "message")]
    pub nachricht: String,
    /// The receiver stopped reading at the limit.
    #[serde(default)]
    pub zu_gross: bool,
    /// The number of attachments of the message, counted by the receiver before the call, so a
    /// Freigaberichtlinie that limits Belege sees what one message brings (each may become one).
    #[serde(default)]
    pub attachments: usize,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Empfangen {
    /// angenommen, abgelehnt or bekannt (the same Message-ID was accepted before).
    #[serde(rename = "result")]
    pub ergebnis: String,
    #[serde(rename = "reason")]
    pub grund: Option<String>,
    #[serde(rename = "message_id")]
    pub nachricht_id: Option<Uuid>,
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Option<Uuid>,
    pub beleg_ids: Vec<Uuid>,
}

/// A message for the Mandant's address, recorded whether it is accepted or refused.
pub struct EmailEmpfangen;

impl Command for EmailEmpfangen {
    const NAME: &'static str = "email.receive";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "A message for the e-mail address of the Mandant (the receiver of the installation only): one delivery with a Beleg per attachment, or a refusal with its reason.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["message"];
    type Payload = EmpfangenPayload;
    type Output = Empfangen;
    async fn handle(p: EmpfangenPayload, ctx: &mut Ctx) -> Result<Empfangen, Error> {
        nur_system(ctx, "email")?;
        let row: Option<(String, Vec<String>)> = sqlx::query_as("select adresse, absender from email_adresse")
            .fetch_optional(ctx.db())
            .await?;
        let lokal = p.an.split('@').next().unwrap_or_default().to_lowercase();
        let Some((adresse, absender)) = row.filter(|(a, _)| *a == lokal) else {
            return Err(Error::new(Code::NotFound, "no such address").de("Diese Adresse gibt es nicht."));
        };
        let _ = adresse;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(p.nachricht.as_bytes())
            .map_err(|_| {
                Error::new(Code::Validation, "nachricht is not base64").de("Die Nachricht ist nicht Base64-kodiert.")
            })?;
        let von = adresse_von(&p.von);
        let m = mime::parse(&raw);
        let authserv = empfang(ctx).and_then(|e| e.authserv_id);
        let geprueft = mime::authentisiert(&m, authserv.as_deref());
        let message_id = m.message_id.clone().unwrap_or_else(|| hex::encode(sha256(&raw)));
        let frueher: Option<(Uuid, Option<Uuid>, Vec<Uuid>)> = sqlx::query_as(
            "select id, einlieferung_id, beleg_ids from email_nachricht where message_id = $1 and ergebnis = 'angenommen'",
        )
        .bind(&message_id)
        .fetch_optional(ctx.db())
        .await?;
        if let Some((id, e, b)) = frueher {
            return Ok(Empfangen {
                ergebnis: "bekannt".into(),
                grund: None,
                nachricht_id: Some(id),
                einlieferung_id: e,
                beleg_ids: b,
            });
        }
        let grenzen = ctx.services.get::<Grenzen>().map(|g| (*g).clone()).unwrap_or_default();
        let anhaenge: Vec<(String, Vec<u8>)> = m
            .anhaenge
            .into_iter()
            .filter(|(t, _, b)| grenzen.pruefen(t, b).is_ok())
            .map(|(t, _, b)| (t, b))
            .collect();
        let link = anhaenge.is_empty() && mime::hat_link(&m.text);
        let grund = if !erlaubt(&absender, &von) {
            Some("absender_nicht_erlaubt")
        } else if p.zu_gross {
            Some("zu_gross")
        } else if anhaenge.is_empty() && !link {
            Some("ohne_anhang")
        } else {
            None
        };
        let id = Uuid::new_v4();
        let betreff: Option<String> = m.betreff.map(|b| b.chars().take(500).collect());
        if let Some(g) = grund {
            sqlx::query(
                "insert into email_nachricht (mandant_id, id, message_id, von, betreff, empfangen_am, ergebnis, grund)
                 values ($1, $2, $3, $4, $5, $6, 'abgelehnt', $7)",
            )
            .bind(ctx.target.id())
            .bind(id)
            .bind(&message_id)
            .bind(&von)
            .bind(&betreff)
            .bind(ctx.now)
            .bind(g)
            .execute(ctx.db())
            .await?;
            if g == "absender_nicht_erlaubt" {
                ctx.warn(
                    "absender_nicht_erlaubt",
                    &format!("{von} is not on the list of accepted senders."),
                    &format!("{von} steht nicht in der Liste der erlaubten Absender."),
                );
            }
            return Ok(Empfangen {
                ergebnis: "abgelehnt".into(),
                grund: Some(g.into()),
                nachricht_id: Some(id),
                einlieferung_id: None,
                beleg_ids: vec![],
            });
        }
        let ablage = ctx.services.get::<Ablage>()?;
        let original = ablage.ablegen(ctx, raw, "message/rfc822").await?.to_vec();
        let mut belege = vec![];
        for (t, b) in anhaenge {
            belege.push(ablage.store_page(ctx, b, &t).await?.0.to_vec());
        }
        let mut alle = vec![original.clone()];
        alle.extend(belege.iter().cloned());
        let (einlieferung, ids) = einliefern_kanal(ctx, "email", &message_id, &alle, &belege, None).await?;
        let rueckfrage = if link {
            rueckfrage_ohne_beleg(
                ctx,
                "beleg_als_link",
                &[],
                json!({
                    "frage_de": "Die E-Mail enthält die Rechnung nur als Link: Beleg herunterladen und hochladen.",
                    "frage_en": "The e-mail holds the invoice only as a link: download the Beleg and upload it.",
                    "zeile": format!("E-Mail von {von}"),
                    "einlieferung_id": einlieferung,
                }),
            )
            .await?
        } else {
            None
        };
        sqlx::query(
            "insert into email_nachricht (mandant_id, id, message_id, von, betreff, empfangen_am, ergebnis, datei,
               einlieferung_id, beleg_ids, rueckfrage_id, absender_geprueft)
             values ($1, $2, $3, $4, $5, $6, 'angenommen', $7, $8, $9, $10, $11)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&message_id)
        .bind(&von)
        .bind(&betreff)
        .bind(ctx.now)
        .bind(&original)
        .bind(einlieferung)
        .bind(&ids)
        .bind(rueckfrage)
        .bind(geprueft)
        .execute(ctx.db())
        .await?;
        Ok(Empfangen {
            ergebnis: "angenommen".into(),
            grund: None,
            nachricht_id: Some(id),
            einlieferung_id: Some(einlieferung),
            beleg_ids: ids,
        })
    }
}

/// Delivers a message for `an` (a full address of the receiving domain) to its Mandant.
/// `not_found` for an unknown address or domain: nothing is recorded anywhere.
pub async fn zustellen(
    exec: &Executor,
    an: &str,
    von: &str,
    raw: Option<&[u8]>,
    zu_gross: bool,
) -> Result<Value, Error> {
    let unbekannt = || Error::new(Code::NotFound, "no such address").de("Diese Adresse gibt es nicht.");
    let empfang = exec.services.get::<EmailEmpfang>().map_err(|_| unbekannt())?;
    let an = adresse_von(an);
    let (lokal, domain) = an.rsplit_once('@').ok_or_else(unbekannt)?;
    if empfang.domain.as_deref() != Some(domain) {
        return Err(unbekannt());
    }
    let mandant: Option<Uuid> = sqlx::query_scalar("select mandant from empfangsadresse where adresse = $1")
        .bind(lokal)
        .fetch_optional(&exec.pool)
        .await?;
    let mandant = mandant.ok_or_else(unbekannt)?;
    // A message accepted before is answered as known before any policy is asked, so the retry of
    // a stored message is never refused by a limit it counted towards already.
    let m = mime::parse(raw.unwrap_or_default());
    let message_id = m
        .message_id
        .clone()
        .unwrap_or_else(|| hex::encode(sha256(raw.unwrap_or_default())));
    let mut tx = decuma_commands::begin(&exec.pool, Target::Mandant(MandantId(mandant))).await?;
    let frueher: Option<(Uuid, Option<Uuid>, Vec<Uuid>)> = sqlx::query_as(
        "select id, einlieferung_id, beleg_ids from email_nachricht where message_id = $1 and ergebnis = 'angenommen'",
    )
    .bind(&message_id)
    .fetch_optional(&mut *tx)
    .await?;
    drop(tx);
    if let (Some((id, e, b)), false) = (frueher, zu_gross) {
        return Ok(json!({ "result": "bekannt", "reason": null, "message_id": id, "delivery_id": e, "beleg_ids": b }));
    }
    exec.execute(Call {
        actor: Actor::System { name: "email".into() },
        session: None,
        address: None,
        sprache: Sprache::De,
        target: Target::Mandant(MandantId(mandant)),
        name: EmailEmpfangen::NAME.into(),
        payload: json!({
            "an": lokal,
            "von": von,
            "message": base64::engine::general_purpose::STANDARD.encode(raw.unwrap_or_default()),
            "zu_gross": zu_gross,
            "attachments": m.anhaenge.len(),
        }),
        idempotency_key: None,
        begruendung: Some("E-Mail-Empfang".into()),
        origin: None,
    })
    .await
}

/// A message the installation's policy refused before `email.receive` ran (`e`): recorded for the
/// Mandant as refused with the policy's reason, at most once per sender and hour (the sender is
/// not authenticated). The sender hears only a neutral refusal (smtp).
pub async fn policy_refusal_record(exec: &Executor, an: &str, von: &str, raw: &[u8], e: &Error) -> Result<(), Error> {
    let an = adresse_von(an);
    let Some((lokal, _)) = an.rsplit_once('@') else {
        return Ok(());
    };
    let mandant: Option<Uuid> = sqlx::query_scalar("select mandant from empfangsadresse where adresse = $1")
        .bind(lokal)
        .fetch_optional(&exec.pool)
        .await?;
    let Some(m) = mandant else { return Ok(()) };
    let mut tx = decuma_commands::begin(&exec.pool, Target::Mandant(MandantId(m))).await?;
    let von = adresse_von(von);
    let now = exec.clock.now();
    let kuerzlich: bool = sqlx::query_scalar(
        "select exists(select 1 from email_nachricht where von = $1 and grund = 'refused_by_policy'
           and empfangen_am > $2 - interval '1 hour')",
    )
    .bind(&von)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    if kuerzlich {
        return Ok(());
    }
    let msg = mime::parse(raw);
    let message_id = msg.message_id.clone().unwrap_or_else(|| hex::encode(sha256(raw)));
    let betreff: Option<String> = msg.betreff.map(|b| b.chars().take(500).collect());
    sqlx::query(
        "insert into email_nachricht (mandant_id, id, message_id, von, betreff, empfangen_am, ergebnis, grund, refusal)
         values ($1, $2, $3, $4, $5, $6, 'abgelehnt', 'refused_by_policy', $7)",
    )
    .bind(m)
    .bind(Uuid::new_v4())
    .bind(&message_id)
    .bind(&von)
    .bind(&betreff)
    .bind(now)
    .bind(json!({ "en": e.message, "de": e.message_de }))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Whether a refused sender was listed for this address within the last hour: then a further
/// attempt is refused without a record (an unauthenticated caller writes at most one per hour).
pub async fn kuerzlich_abgelehnt(exec: &Executor, an: &str, von: &str) -> Result<bool, Error> {
    let an = adresse_von(an);
    let Some((lokal, _)) = an.rsplit_once('@') else {
        return Ok(false);
    };
    let mandant: Option<Uuid> = sqlx::query_scalar("select mandant from empfangsadresse where adresse = $1")
        .bind(lokal)
        .fetch_optional(&exec.pool)
        .await?;
    let Some(m) = mandant else { return Ok(false) };
    let mut tx = decuma_commands::begin(&exec.pool, Target::Mandant(MandantId(m))).await?;
    Ok(sqlx::query_scalar(
        "select exists(select 1 from email_nachricht where von = $1 and grund = 'absender_nicht_erlaubt'
           and empfangen_am > $2 - interval '1 hour')",
    )
    .bind(adresse_von(von))
    .bind(exec.clock.now())
    .fetch_one(&mut *tx)
    .await?)
}

/// Whether the sender may send to the address (checked during the mail dialogue). Unknown
/// addresses are false.
pub async fn absender_erlaubt(exec: &Executor, an: &str, von: &str) -> Result<Option<bool>, Error> {
    let an = adresse_von(an);
    let Some((lokal, _)) = an.rsplit_once('@') else {
        return Ok(None);
    };
    let mandant: Option<Uuid> = sqlx::query_scalar("select mandant from empfangsadresse where adresse = $1")
        .bind(lokal)
        .fetch_optional(&exec.pool)
        .await?;
    let Some(m) = mandant else { return Ok(None) };
    let mut tx = decuma_commands::begin(&exec.pool, Target::Mandant(MandantId(m))).await?;
    let liste: Vec<String> = sqlx::query_scalar("select absender from email_adresse")
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or_default();
    Ok(Some(erlaubt(&liste, &adresse_von(von))))
}
