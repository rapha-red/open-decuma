//! Outbound webhooks (ADR 0030): subscriptions per event type, signed deliveries, retries with
//! the dispatcher's backoff, and a guard against targets at internal addresses.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::outbox::{Consumer, Event};
use decuma_commands::{
    Actor, BoxFuture, Call, Code, Command, Ctx, Error, Executor, Freigabeklasse, Kind, Sprache, Target,
};
use decuma_core::Uuid;
use hmac::{KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ereignisse;

/// The fifth failed try marks a delivery failed.
pub const MAX_VERSUCHE: i32 = 5;
/// Three failed deliveries in a row pause the webhook.
pub const PAUSE_NACH: i32 = 3;

pub type Aufloeser = Arc<dyn Fn(String, u16) -> BoxFuture<'static, Result<Vec<SocketAddr>, String>> + Send + Sync>;

/// How targets are resolved and which internal networks a self-hoster allows
/// (`DECUMA_WEBHOOK_ALLOWED_NETWORKS`, comma-separated CIDR). A service of the installation, so
/// tests resolve names without the network.
#[derive(Clone)]
pub struct Netz {
    pub erlaubt: Vec<(IpAddr, u8)>,
    pub aufloesen: Aufloeser,
}

impl Default for Netz {
    /// The system resolver; no internal network allowed.
    fn default() -> Self {
        Self {
            erlaubt: vec![],
            aufloesen: Arc::new(|host, port| {
                Box::pin(async move {
                    tokio::net::lookup_host((host.as_str(), port))
                        .await
                        .map(|a| a.collect())
                        .map_err(|e| e.to_string())
                })
            }),
        }
    }
}

impl Netz {
    pub fn from_env() -> Result<Self, String> {
        let netze = std::env::var("DECUMA_WEBHOOK_ALLOWED_NETWORKS").unwrap_or_default();
        Ok(Self {
            erlaubt: netze_lesen(&netze)?,
            ..Self::default()
        })
    }
}

pub fn netze_lesen(s: &str) -> Result<Vec<(IpAddr, u8)>, String> {
    s.split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(|x| {
            let (ip, len) = x.split_once('/').unwrap_or((x, ""));
            let ip: IpAddr = ip
                .parse()
                .map_err(|_| format!("DECUMA_WEBHOOK_ALLOWED_NETWORKS: {x:?} is no CIDR"))?;
            let max = if ip.is_ipv4() { 32 } else { 128 };
            let len = if len.is_empty() {
                max
            } else {
                len.parse()
                    .ok()
                    .filter(|l| *l <= max)
                    .ok_or(format!("DECUMA_WEBHOOK_ALLOWED_NETWORKS: {x:?} is no CIDR"))?
            };
            Ok((ip, len))
        })
        .collect()
}

fn bits(ip: IpAddr) -> (u128, u8) {
    match ip {
        IpAddr::V4(a) => (u32::from(a) as u128, 32),
        IpAddr::V6(a) => (u128::from(a), 128),
    }
}

pub fn im_netz(ip: IpAddr, (netz, len): (IpAddr, u8)) -> bool {
    let ((a, w), (n, wn)) = (bits(ip), bits(netz));
    if w != wn {
        return false;
    }
    if len == 0 {
        return true;
    }
    let shift = w - len;
    (a >> shift) == (n >> shift)
}

/// Not reachable on the public internet: loopback, private, link-local, CGNAT, unique local,
/// multicast, unspecified, broadcast, documentation and benchmark ranges, IPv4-mapped forms.
pub fn intern(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || a.is_multicast()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                || o[0] >= 240
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        }
        IpAddr::V6(a) => {
            // IPv4-mapped and IPv4-compatible (`::a.b.c.d`) forms count as their IPv4 address.
            if let Some(v4) = a.to_ipv4() {
                return intern(IpAddr::V4(v4));
            }
            let s = a.segments();
            a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xffc0) == 0xfec0
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x64 && s[1] == 0xff9b)
        }
    }
}

fn ziel_ungueltig(en: String, de: String) -> Error {
    Error::new(Code::Validation, en)
        .de(de)
        .next("Give an https address of a server on the public internet.")
        .next_de("Gib eine https-Adresse eines Servers im öffentlichen Internet an.")
}

/// Checks a target and returns the URL with the one address it may be sent to.
pub async fn ziel(netz: &Netz, url: &str) -> Result<(reqwest::Url, SocketAddr), Error> {
    let u = reqwest::Url::parse(url)
        .map_err(|_| ziel_ungueltig(format!("{url:?} is no URL"), format!("{url:?} ist keine URL.")))?;
    let host = u
        .host_str()
        .ok_or_else(|| ziel_ungueltig("the URL has no host".into(), "Die URL hat keinen Host.".into()))?
        .trim_matches(|c| c == '[' || c == ']')
        .to_string();
    if !u.username().is_empty() || u.password().is_some() {
        return Err(ziel_ungueltig(
            "the URL carries credentials".into(),
            "Die URL enthält Zugangsdaten.".into(),
        ));
    }
    let port = u.port_or_known_default().unwrap_or(443);
    let addrs = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => (netz.aufloesen)(host.clone(), port).await.map_err(|e| {
            ziel_ungueltig(
                format!("{host} does not resolve: {e}"),
                format!("{host} lässt sich nicht auflösen: {e}"),
            )
        })?,
    };
    if addrs.is_empty() {
        return Err(ziel_ungueltig(
            format!("{host} does not resolve"),
            format!("{host} lässt sich nicht auflösen."),
        ));
    }
    let erlaubt = |ip: IpAddr| netz.erlaubt.iter().any(|n| im_netz(ip, *n));
    // The address itself is not named: it would tell a caller about the internal network.
    if addrs.iter().any(|a| intern(a.ip()) && !erlaubt(a.ip())) {
        return Err(ziel_ungueltig(
            format!("{host} resolves to an internal address"),
            format!("{host} zeigt auf eine interne Adresse."),
        ));
    }
    let a = addrs[0];
    if u.scheme() != "https" && !(u.scheme() == "http" && erlaubt(a.ip())) {
        return Err(ziel_ungueltig(
            "the URL must use https".into(),
            "Die URL muss https verwenden.".into(),
        ));
    }
    Ok((u, a))
}

/// `t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<body>")>`.
pub fn signatur(geheimnis: &str, t: i64, body: &[u8]) -> String {
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(geheimnis.as_bytes()).expect("any key length");
    mac.update(format!("{t}.").as_bytes());
    mac.update(body);
    format!("t={t},v1={}", hex::encode(mac.finalize().into_bytes()))
}

fn geheimnis() -> String {
    format!("whsec_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

// ---------- Commands ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Webhook {
    pub webhook_id: Uuid,
    pub url: String,
    #[serde(rename = "events")]
    pub ereignisse: Vec<String>,
    #[serde(rename = "description")]
    pub beschreibung: Option<String>,
    #[serde(rename = "active")]
    pub aktiv: bool,
    /// null, von_hand or fehler.
    #[serde(rename = "paused_reason")]
    pub pausiert_grund: Option<String>,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    pub fehlschlaege_in_folge: i32,
}

type Row = (
    Uuid,
    String,
    Vec<String>,
    Option<String>,
    bool,
    Option<String>,
    DateTime<Utc>,
    i32,
);
const SQL: &str = "id, url, ereignisse, beschreibung, aktiv, pausiert_grund, erstellt_am, fehlschlaege_in_folge";

fn aus(r: Row) -> Webhook {
    let (webhook_id, url, ereignisse, beschreibung, aktiv, pausiert_grund, erstellt_am, fehlschlaege_in_folge) = r;
    Webhook {
        webhook_id,
        url,
        ereignisse,
        beschreibung,
        aktiv,
        pausiert_grund,
        erstellt_am,
        fehlschlaege_in_folge,
    }
}

async fn lesen(ctx: &mut Ctx, id: Uuid) -> Result<Webhook, Error> {
    let r: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select {SQL} from webhook where id = $1 and geloescht_am is null"
    )))
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    r.map(aus)
        .ok_or_else(|| Error::new(Code::NotFound, "no such webhook").de("Diesen Webhook gibt es nicht."))
}

fn netz(ctx: &Ctx) -> Arc<Netz> {
    ctx.services.get::<Netz>().unwrap_or_default()
}

fn typen_pruefen(e: &[String]) -> Result<(), Error> {
    if e.is_empty() {
        return Err(
            Error::new(Code::Validation, "name at least one event type").de("Nenne mindestens einen Ereignistyp.")
        );
    }
    ereignisse::typen_pruefen(e)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "WebhookAnlegenPayload")]
#[serde(deny_unknown_fields)]
pub struct AnlegenPayload {
    pub url: String,
    #[serde(rename = "events")]
    pub ereignisse: Vec<String>,
    #[serde(default)]
    #[serde(rename = "description")]
    pub beschreibung: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Geheimnis {
    pub webhook_id: Uuid,
    /// The signing secret, shown once.
    #[serde(rename = "secret")]
    pub geheimnis: String,
}

pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "webhook.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str =
        "Subscribe a URL to event types; every delivery is signed with the secret shown once.";
    const SECRET: &'static [&'static str] = &["secret"];
    type Payload = AnlegenPayload;
    type Output = Geheimnis;
    async fn handle(p: AnlegenPayload, ctx: &mut Ctx) -> Result<Geheimnis, Error> {
        typen_pruefen(&p.ereignisse)?;
        crate::schluessel_klasse(ctx, Some(Freigabeklasse::ExternalCommunication)).await?;
        ziel(&netz(ctx), &p.url).await?;
        decuma_commands::tresor::pruefen(ctx)?;
        let id = Uuid::new_v4();
        let g = geheimnis();
        // It delivers within the rights of who created it (and who changes it).
        let ersteller = decuma_mandant::richtlinie::handelnder(ctx).await?;
        sqlx::query(
            "insert into webhook (mandant_id, id, url, ereignisse, beschreibung, erstellt_am, erstellt_von)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&p.url)
        .bind(&p.ereignisse)
        .bind(&p.beschreibung)
        .bind(ctx.now)
        .bind(ersteller)
        .execute(ctx.db())
        .await?;
        decuma_commands::tresor::speichern(ctx, "webhook", id, &g).await?;
        Ok(Geheimnis {
            webhook_id: id,
            geheimnis: g,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "WebhookAendernPayload")]
#[serde(deny_unknown_fields)]
pub struct AendernPayload {
    pub webhook_id: Uuid,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    #[serde(rename = "events")]
    pub ereignisse: Option<Vec<String>>,
    #[serde(default)]
    #[serde(rename = "description")]
    pub beschreibung: Option<String>,
}

pub struct Aendern;

impl Command for Aendern {
    const NAME: &'static str = "webhook.update";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Change the URL, the event types or the description of a webhook.";
    type Payload = AendernPayload;
    type Output = Webhook;
    async fn handle(p: AendernPayload, ctx: &mut Ctx) -> Result<Webhook, Error> {
        let w = lesen(ctx, p.webhook_id).await?;
        crate::schluessel_klasse(ctx, Some(Freigabeklasse::ExternalCommunication)).await?;
        let url = p.url.unwrap_or(w.url.clone());
        let ereignisse = p.ereignisse.unwrap_or(w.ereignisse.clone());
        typen_pruefen(&ereignisse)?;
        ziel(&netz(ctx), &url).await?;
        // Whoever changes where it delivers or what (URL, event types) becomes a co-owner: it
        // delivers with the lesser rights. A new description leaves the owners as they are.
        let geaendert_von = if url != w.url || ereignisse != w.ereignisse {
            decuma_mandant::richtlinie::handelnder(ctx).await?
        } else {
            None
        };
        sqlx::query(
            "update webhook set url = $2, ereignisse = $3, beschreibung = $4,
               geaendert_von = coalesce($5, geaendert_von) where id = $1",
        )
        .bind(p.webhook_id)
        .bind(&url)
        .bind(&ereignisse)
        .bind(p.beschreibung.or(w.beschreibung))
        .bind(geaendert_von)
        .execute(ctx.db())
        .await?;
        lesen(ctx, p.webhook_id).await
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WebhookId {
    pub webhook_id: Uuid,
}

pub struct Rotieren;

impl Command for Rotieren {
    const NAME: &'static str = "webhook.rotate_secret";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Replace the signing secret of a webhook; the new one is shown once.";
    const SECRET: &'static [&'static str] = &["secret"];
    type Payload = WebhookId;
    type Output = Geheimnis;
    async fn handle(p: WebhookId, ctx: &mut Ctx) -> Result<Geheimnis, Error> {
        lesen(ctx, p.webhook_id).await?;
        let g = geheimnis();
        decuma_commands::tresor::speichern(ctx, "webhook", p.webhook_id, &g).await?;
        Ok(Geheimnis {
            webhook_id: p.webhook_id,
            geheimnis: g,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "WebhookPausierenPayload")]
#[serde(deny_unknown_fields)]
pub struct PausierenPayload {
    pub webhook_id: Uuid,
    /// Set by the delivery (the installation) after repeated failures.
    #[serde(default)]
    #[serde(rename = "error")]
    pub fehler: bool,
}

pub struct Pausieren;

impl Command for Pausieren {
    const NAME: &'static str = "webhook.pause";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Pause a webhook: nothing is delivered to it until it is switched on.";
    type Payload = PausierenPayload;
    type Output = Webhook;
    async fn handle(p: PausierenPayload, ctx: &mut Ctx) -> Result<Webhook, Error> {
        let w = lesen(ctx, p.webhook_id).await?;
        let fehler = p.fehler && matches!(ctx.actor, Actor::System { .. });
        sqlx::query("update webhook set aktiv = false, pausiert_grund = $2 where id = $1")
            .bind(p.webhook_id)
            .bind(if fehler { "fehler" } else { "von_hand" })
            .execute(ctx.db())
            .await?;
        if fehler {
            ctx.emit("webhook.paused", json!({ "webhook_id": p.webhook_id, "url": w.url }));
        }
        lesen(ctx, p.webhook_id).await
    }
}

pub struct Aktivieren;

impl Command for Aktivieren {
    const NAME: &'static str = "webhook.activate";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Switch a paused webhook on again.";
    type Payload = WebhookId;
    type Output = Webhook;
    async fn handle(p: WebhookId, ctx: &mut Ctx) -> Result<Webhook, Error> {
        lesen(ctx, p.webhook_id).await?;
        crate::schluessel_klasse(ctx, Some(Freigabeklasse::ExternalCommunication)).await?;
        sqlx::query("update webhook set aktiv = true, pausiert_grund = null, fehlschlaege_in_folge = 0 where id = $1")
            .bind(p.webhook_id)
            .execute(ctx.db())
            .await?;
        lesen(ctx, p.webhook_id).await
    }
}

pub struct Loeschen;

impl Command for Loeschen {
    const NAME: &'static str = "webhook.delete";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Remove a webhook; its deliveries stay recorded.";
    type Payload = WebhookId;
    type Output = WebhookId;
    async fn handle(p: WebhookId, ctx: &mut Ctx) -> Result<WebhookId, Error> {
        lesen(ctx, p.webhook_id).await?;
        sqlx::query("update webhook set geloescht_am = $2, aktiv = false where id = $1")
            .bind(p.webhook_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        Ok(p)
    }
}

pub use decuma_commands::chain::Leer;

pub struct WebhookListe;

impl Command for WebhookListe {
    const NAME: &'static str = "webhook.list";
    const DESCRIPTION: &'static str = "The webhooks of the Mandant (without secrets).";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Webhook>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Webhook>, Error> {
        let r: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select {SQL} from webhook where geloescht_am is null order by erstellt_am"
        )))
        .fetch_all(ctx.db())
        .await?;
        Ok(r.into_iter().map(aus).collect())
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "WebhookZustellung")]
pub struct Zustellung {
    #[serde(rename = "dispatch_id")]
    pub zustellung_id: Uuid,
    pub webhook_id: Uuid,
    pub event_id: Uuid,
    #[serde(rename = "event_type")]
    pub ereignis_typ: String,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    /// offen, zugestellt or fehlgeschlagen.
    pub status: String,
    pub http_code: Option<i32>,
    #[serde(rename = "duration_ms")]
    pub dauer_ms: Option<i64>,
    #[serde(rename = "attempts")]
    pub versuche: i32,
    pub letzter_versuch_am: Option<DateTime<Utc>>,
    #[serde(rename = "error")]
    pub fehler: Option<String>,
}

const Z_SPALTEN: Spalten = Spalten {
    text: &["event_type"],
    datum: Some("created_at"),
    kategorien: &["status", "event_type", "webhook_id"],
    sortierbar: &["created_at"],
    csv: None,
};

type ZRow = (
    Uuid,
    Uuid,
    Uuid,
    String,
    DateTime<Utc>,
    String,
    Option<i32>,
    Option<i64>,
    i32,
    Option<DateTime<Utc>>,
    Option<String>,
);

pub struct Zustellungen;

impl Command for Zustellungen {
    const NAME: &'static str = "webhook.deliveries";
    const DESCRIPTION: &'static str =
        "The deliveries of the webhooks: event type, time, status, HTTP code, duration, tries.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&Z_SPALTEN);
    type Payload = Listenabfrage;
    type Output = Liste<Zustellung>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Zustellung>, Error> {
        let r: Vec<ZRow> = sqlx::query_as(
            "select id, webhook_id, event_id, ereignis_typ, erstellt_am, status, http_code, dauer_ms, versuche,
                    letzter_versuch_am, fehler from webhook_zustellung order by erstellt_am desc",
        )
        .fetch_all(ctx.db())
        .await?;
        let z = r
            .into_iter()
            .map(
                |(
                    zustellung_id,
                    webhook_id,
                    event_id,
                    ereignis_typ,
                    erstellt_am,
                    status,
                    http_code,
                    dauer_ms,
                    versuche,
                    letzter_versuch_am,
                    fehler,
                )| Zustellung {
                    zustellung_id,
                    webhook_id,
                    event_id,
                    ereignis_typ,
                    erstellt_am,
                    status,
                    http_code,
                    dauer_ms,
                    versuche,
                    letzter_versuch_am,
                    fehler,
                },
            )
            .collect();
        q.anwenden(z, &Z_SPALTEN)
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendenPayload {
    pub webhook_id: Uuid,
    /// The body's `daten`.
    #[serde(rename = "data")]
    pub daten: Value,
}

/// The action of a Webhook-Aktion: delivered like an Event, to this webhook only.
pub struct Senden;

impl Command for Senden {
    const NAME: &'static str = "webhook.send";
    const DESCRIPTION: &'static str = "Send data to one webhook (the action of a Webhook-Aktion); delivered and signed like an Event of type webhook.message.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::ExternalCommunication);
    type Payload = SendenPayload;
    type Output = WebhookId;
    async fn handle(p: SendenPayload, ctx: &mut Ctx) -> Result<WebhookId, Error> {
        lesen(ctx, p.webhook_id).await?;
        ctx.emit(
            "webhook.message",
            json!({ "webhook_id": p.webhook_id, "data": p.daten }),
        );
        Ok(WebhookId {
            webhook_id: p.webhook_id,
        })
    }
}

// ---------- delivery ----------

pub struct Zusteller {
    pub exec: Executor,
    pub netz: Arc<Netz>,
}

impl Zusteller {
    async fn post(
        &self,
        url: &str,
        geheimnis: &str,
        event: &Event,
        daten: &Value,
    ) -> (Option<i32>, i64, Result<(), String>) {
        let body =
            serde_json::to_vec(&json!({ "id": event.id, "type": event.event_type, "at": event.at, "data": daten }))
                .expect("serialises");
        let (u, addr) = match ziel(&self.netz, url).await {
            Ok(x) => x,
            Err(e) => return (None, 0, Err(e.message)),
        };
        let host = u.host_str().unwrap_or_default().to_string();
        // No proxy from the environment: it would resolve the name again, past the check.
        let client = match reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(10))
            .resolve(&host, addr)
            .build()
        {
            Ok(c) => c,
            Err(e) => return (None, 0, Err(e.to_string())),
        };
        let t = self.exec.clock.now().timestamp();
        let start = std::time::Instant::now();
        let res = client
            .post(u)
            .header("content-type", "application/json")
            .header("decuma-event", &event.event_type)
            .header("decuma-event-id", event.id.to_string())
            .header("decuma-signature", signatur(geheimnis, t, &body))
            .body(body)
            .send()
            .await;
        let ms = start.elapsed().as_millis() as i64;
        match res {
            Ok(r) if r.status().is_success() => (Some(r.status().as_u16() as i32), ms, Ok(())),
            Ok(r) => (
                Some(r.status().as_u16() as i32),
                ms,
                Err(format!("HTTP {}", r.status().as_u16())),
            ),
            Err(e) => (
                None,
                ms,
                Err(if e.is_timeout() {
                    "timeout".into()
                } else {
                    "no connection".into()
                }),
            ),
        }
    }

    /// Where it is due, after any call: the Mandant may have been busy when it was. One wait per Event.
    async fn pause(&self, event: &Event, id: Uuid, busy: Option<Error>) -> Option<Error> {
        match busy {
            None => self.pause_due(event, id).await.err(),
            busy => busy,
        }
    }

    /// After PAUSE_NACH failures in a row.
    async fn pause_due(&self, event: &Event, id: Uuid) -> Result<(), Error> {
        let mut tx = decuma_commands::begin(&self.exec.pool, event.target).await?;
        let due: bool = sqlx::query_scalar("select aktiv and fehlschlaege_in_folge >= $2 from webhook where id = $1")
            .bind(id)
            .bind(PAUSE_NACH)
            .fetch_one(&mut *tx)
            .await?;
        tx.rollback().await?;
        if !due {
            return Ok(());
        }
        let r = self
            .exec
            .execute(Call {
                actor: Actor::System {
                    name: "webhooks".into(),
                },
                session: None,
                address: None,
                sprache: Sprache::De,
                target: event.target,
                name: "webhook.pause".into(),
                payload: json!({ "webhook_id": id, "error": true }),
                idempotency_key: None,
                begruendung: Some(format!("{PAUSE_NACH} Zustellungen in Folge fehlgeschlagen")),
                origin: None,
            })
            .await;
        match r {
            Err(e) if e.code.transient() => Err(e),
            // Anything else cannot be helped by trying again (paused or deleted meanwhile).
            _ => Ok(()),
        }
    }

    async fn zustellen(&self, event: &Event) -> Result<(), Error> {
        let Target::Mandant(_) = event.target else {
            return Ok(());
        };
        let pool = &self.exec.pool;
        let mut tx = decuma_commands::begin(pool, event.target).await?;
        let gezielt = (event.event_type == "webhook.message")
            .then(|| {
                event
                    .payload
                    .get("webhook_id")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<Uuid>().ok())
            })
            .flatten();
        let ziele: Vec<(Uuid, String)> = sqlx::query_as(
            "select id, url from webhook where aktiv and geloescht_am is null
               and (case when $2::uuid is null then $1 = any(ereignisse) else id = $2 end)",
        )
        .bind(&event.event_type)
        .bind(gezielt)
        .fetch_all(&mut *tx)
        .await?;
        if event.event_type == "webhook.message" && gezielt.is_none() {
            return Ok(());
        }
        // A webhook acts within the lesser rights of who created it and who changed it last; one
        // without a known creator as a team member without "Sieht Lohn" (fails closed). An Event
        // naming a payroll row, or telling what was read from a bank statement, reaches it only with
        // "Sieht Lohn". The payroll rows are read once.
        let mut erlaubt = vec![];
        let mut lohn = None;
        for (id, url) in ziele {
            let (e, g): (Option<Uuid>, Option<Uuid>) =
                sqlx::query_as("select erstellt_von, geaendert_von from webhook where id = $1")
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
            let rechte = decuma_mandant::richtlinie::eigentuemer_rechte(&mut tx, e, g, event.target).await?;
            if rechte.is_some_and(|r| !r.lohn) {
                if lohn.is_none() {
                    lohn = Some((
                        decuma_mandant::richtlinie::lohn_zeilen(&mut tx).await?,
                        decuma_mandant::richtlinie::auszuege(&mut tx).await?,
                    ));
                }
                if lohn
                    .as_ref()
                    .is_some_and(|(v, a)| decuma_mandant::richtlinie::ereignis_verborgen(&event.payload, v, a))
                {
                    continue;
                }
            }
            erlaubt.push((id, url));
        }
        let ziele = erlaubt;
        let tresor = self.exec.services.get::<decuma_commands::tresor::Tresor>()?;
        let mut mit = vec![];
        for (id, url) in ziele {
            let g = decuma_commands::tresor::lesen(&tresor, &mut tx, event.target.id(), "webhook", id)
                .await?
                .unwrap_or_default();
            mit.push((id, url, g));
        }
        let ziele = mit;
        let daten = ereignisse::daten(&event.event_type, &event.payload);
        for (id, _, _) in &ziele {
            sqlx::query(
                "insert into webhook_zustellung (mandant_id, id, webhook_id, event_id, ereignis_typ, erstellt_am, status)
                 values ($1, $2, $3, $4, $5, $6, 'offen') on conflict (webhook_id, event_id) do nothing",
            )
            .bind(event.target.id())
            .bind(Uuid::new_v4())
            .bind(id)
            .bind(event.id)
            .bind(&event.event_type)
            .bind(self.exec.clock.now())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        let (mut nochmal, mut belegt) = (None, None);
        for (id, url, g) in ziele {
            let mut tx = decuma_commands::begin(pool, event.target).await?;
            let (zid, status, versuche): (Uuid, String, i32) = sqlx::query_as(
                "select id, status, versuche from webhook_zustellung where webhook_id = $1 and event_id = $2",
            )
            .bind(id)
            .bind(event.id)
            .fetch_one(&mut *tx)
            .await?;
            tx.commit().await?;
            if status != "offen" {
                belegt = self.pause(event, id, belegt).await;
                continue;
            }
            let (code, ms, res) = self.post(&url, &g, event, &daten).await;
            let versuche = versuche + 1;
            let status = match &res {
                Ok(()) => "zugestellt",
                Err(_) if versuche >= MAX_VERSUCHE => "fehlgeschlagen",
                Err(_) => "offen",
            };
            let mut tx = decuma_commands::begin(pool, event.target).await?;
            sqlx::query(
                "update webhook_zustellung set status = $2, http_code = $3, dauer_ms = $4, versuche = $5,
                   letzter_versuch_am = $6, fehler = $7 where id = $1",
            )
            .bind(zid)
            .bind(status)
            .bind(code)
            .bind(ms)
            .bind(versuche)
            .bind(self.exec.clock.now())
            .bind(res.as_ref().err())
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "update webhook set fehlschlaege_in_folge = case when $2 then 0 when $3 then fehlschlaege_in_folge + 1
                   else fehlschlaege_in_folge end where id = $1",
            )
            .bind(id)
            .bind(status == "zugestellt")
            .bind(status == "fehlgeschlagen")
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            belegt = self.pause(event, id, belegt).await;
            if status == "offen" {
                nochmal = res.err();
            }
        }
        // A failure that is not final goes back to the dispatcher, which retries with its backoff; one
        // webhook whose pause must wait never sets the pace of the others.
        match (nochmal, belegt) {
            (Some(e), _) => Err(Error::new(Code::Internal, e)),
            (None, Some(e)) => Err(e),
            (None, None) => Ok(()),
        }
    }
}

impl Consumer for Zusteller {
    fn name(&self) -> &'static str {
        "webhooks"
    }
    fn deliver<'a>(&'a self, event: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            // A failed call says what the receiver answered; a busy Mandant its code.
            let text = |e: Error| if e.code == Code::Busy { e.to_string() } else { e.message };
            self.zustellen(event).await.map_err(text)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_addresses_are_recognised() {
        for a in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "::10.0.0.1",
            "fec0::1",
            "203.0.113.5",
        ] {
            assert!(intern(a.parse().unwrap()), "{a}");
        }
        for a in ["93.184.216.34", "2a00:1450:4001::1"] {
            assert!(!intern(a.parse().unwrap()), "{a}");
        }
        assert!(im_netz("127.0.0.1".parse().unwrap(), ("127.0.0.0".parse().unwrap(), 8)));
    }
}
