//! The layer above the way `eric` (ADR 0055): the Mandant's certificate (write-only), the attempt
//! committed before sending and its result after, the outcome classes, and the resolution of an
//! unknown one by a person.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::{
    Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind, RunBy, Sprache, chain::Leer, secret_store,
};
use decuma_core::{MandantId, Uuid};
use decuma_ports::eric::{Certificate, DataSet, Installed, Journal, MIN_RELEASE, Mode, Outcome, Request};
use decuma_ports::{Auftrag, Sendung, Uebermittlungsweg};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row as _};

use decuma_mandant::mandant::{attempt_ended as ended, attempt_lock};

use crate::{angaben, conflict, internal, tx, validation};

const FLAG: &str = "eric";
const PKCS12: &str = "elster_certificate";
const PIN: &str = "elster_pin";
const PERSON: (&str, &str) = (
    "The certificate signs for the Mandant: only the person it belongs to stores or removes it.",
    "Das Zertifikat unterschreibt für den Mandanten: nur die Person selbst hinterlegt oder entfernt es.",
);

/// A secret text of a payload: a value of another type is refused without being quoted.
pub struct Secret(String);

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d) {
            Ok(Value::String(s)) => Ok(Secret(s)),
            _ => Err(serde::de::Error::custom("invalid type: a secret is a text")),
        }
    }
}

impl schemars::JsonSchema for Secret {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Secret".into()
    }
    fn inline_schema() -> bool {
        true
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "string" })
    }
}

// ---------- certificate ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CertificateSetPayload {
    /// The certificate file (PKCS#12, `.pfx`), base64.
    pub content: Secret,
    /// The PIN of the certificate file.
    pub pin: Secret,
    /// Your own password, confirmed again.
    pub password: Secret,
    /// You have read the privacy notice of the tax administration (`elster.status`, notice_url).
    pub notice_acknowledged: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CertificateInfo {
    pub certificate_id: Uuid,
    /// The first 16 hex digits of the SHA-256 of the file, to recognise it.
    pub fingerprint: String,
    pub stored_at: DateTime<Utc>,
    /// The end of its validity; after it nothing is transmitted with it.
    pub valid_until: DateTime<Utc>,
    /// The last transmission it was used for.
    pub last_used_at: Option<DateTime<Utc>>,
    pub uses: i64,
}

/// The outer shape of a PKCS#12 file: one DER SEQUENCE over the whole content.
fn pkcs12_shape(b: &[u8]) -> bool {
    let len = match b {
        [0x30, 0x81, n, ..] => 3 + *n as usize,
        [0x30, 0x82, a, c, ..] => 4 + ((*a as usize) << 8 | *c as usize),
        [0x30, 0x83, a, c, d, ..] => 5 + ((*a as usize) << 16 | (*c as usize) << 8 | *d as usize),
        _ => return false,
    };
    b.len() == len && b.len() > 100
}

fn account(ctx: &Ctx) -> Result<decuma_core::AccountId, Error> {
    match ctx.actor {
        Actor::Human { account_id } => Ok(account_id),
        _ => Err(Error::new(Code::NotAllowed, "only a person can do this").de("Das kann nur eine Person.")),
    }
}

#[derive(sqlx::FromRow)]
struct Stored {
    id: Uuid,
    fingerprint: Vec<u8>,
    stored_at: DateTime<Utc>,
    valid_until: DateTime<Utc>,
}

async fn certificate(ctx: &mut Ctx) -> Result<Option<Stored>, Error> {
    Ok(
        sqlx::query_as("select id, fingerprint, stored_at, valid_until from elster_certificate")
            .fetch_optional(ctx.db())
            .await?,
    )
}

/// The server refuses an expired certificate only when it arrives; asked before a Freigabe is.
fn expired(end: DateTime<Utc>, now: DateTime<Utc>) -> Option<Error> {
    (end <= now).then(|| {
        conflict(
            format!("the ELSTER certificate has expired ({})", end.date_naive()),
            format!(
                "Das ELSTER-Zertifikat ist abgelaufen ({}).",
                Sprache::De.tag(end.date_naive())
            ),
            "Get a new one in Mein ELSTER and store it in Konto > ELSTER.",
            "In Mein ELSTER ein neues Zertifikat holen und unter Konto > ELSTER hinterlegen",
        )
    })
}

/// A rule of the embedding build whether this Mandant may use the way `eric` now (a feature flag as it
/// stands at this moment, a Tarif): asked at run time, before a Freigabe for the way is offered and before
/// every transmission on it, also when a certificate was stored earlier. `None`: allowed.
pub trait EricAllowed: Send + Sync {
    fn refusal<'a>(&'a self, ctx: &'a mut Ctx) -> decuma_commands::BoxFuture<'a, Result<Option<Error>, Error>>;
}

/// The service a build registers for [`EricAllowed`]; without one the way is open wherever the flag
/// `eric` is on and a certificate is stored.
#[derive(Clone)]
pub struct EricGuard(pub Arc<dyn EricAllowed>);

async fn guard(ctx: &mut Ctx) -> Result<Option<Error>, Error> {
    match ctx.services.get::<EricGuard>() {
        Ok(g) => g.0.refusal(ctx).await,
        Err(_) => Ok(None),
    }
}

/// Why this Mandant cannot use the way `eric` now, before a Freigabe is asked for it.
pub async fn refusal(ctx: &mut Ctx) -> Result<Option<Error>, Error> {
    if let Some(e) = guard(ctx).await? {
        return Ok(Some(e));
    }
    Ok(match certificate(ctx).await? {
        None => Some(no_certificate()),
        Some(c) => expired(c.valid_until, ctx.now),
    })
}

/// A way as the screens offer it: for an electronic one also test or live, and why it is not possible
/// now.
pub async fn way(ctx: &mut Ctx, w: &dyn Uebermittlungsweg) -> Result<crate::befehle::Weg, Error> {
    let refusal = match w.electronic() {
        None => None,
        Some(_) => refusal(ctx).await?,
    };
    Ok(crate::befehle::Weg {
        weg: w.name().into(),
        bezeichnung: w.bezeichnung().into(),
        mode: w.electronic().map(|m| m.as_str().into()),
        refusal: refusal.map(|e| {
            let (en, de) = (e.message.clone(), e.message_de.clone().unwrap_or_default());
            ctx.sprache.pick(&en, &de).to_string()
        }),
    })
}

async fn forget(ctx: &mut Ctx, id: Uuid) -> Result<(), Error> {
    for art in [PKCS12, PIN] {
        secret_store::delete(ctx.db(), art, id).await?;
    }
    sqlx::query("delete from elster_certificate where id = $1")
        .bind(id)
        .execute(ctx.db())
        .await?;
    Ok(())
}

pub struct CertificateSet;

impl Command for CertificateSet {
    const NAME: &'static str = "elster.certificate_set";
    const DESCRIPTION: &'static str = "Stores the Mandant's own ELSTER certificate file and its PIN, encrypted, for transmission; it replaces an earlier one. Neither is ever returned. A person only, with her password confirmed again.";
    const FLAG: Option<&'static str> = Some(FLAG);
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const RUN_BY: RunBy = RunBy::Person;
    const ZWEITER_FAKTOR: bool = true;
    const SECRET: &'static [&'static str] = &["content", "pin", "password"];
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(PERSON);
    type Payload = CertificateSetPayload;
    type Output = CertificateInfo;
    async fn handle(p: CertificateSetPayload, ctx: &mut Ctx) -> Result<CertificateInfo, Error> {
        let who = account(ctx)?;
        decuma_mandant::account::passwort_bestaetigen(ctx, who, &p.password.0).await?;
        secret_store::check(ctx)?;
        let worker = ctx.services.get::<Installed>()?.worker.clone();
        let Some(notice_url) = worker.notice_url() else {
            return Err(conflict(
                "this installation shows no privacy notice of the tax administration yet (DECUMA_ERIC_NOTICE_URL)",
                "Diese Installation zeigt den Datenschutzhinweis der Finanzverwaltung noch nicht.",
                "Ask the operator of the installation to set it.",
                "Bitte den Betreiber der Installation, ihn zu hinterlegen.",
            ));
        };
        if !p.notice_acknowledged {
            return Err(validation(
                "confirm that you read the privacy notice of the tax administration (notice_acknowledged: true)",
                "Bestätige, dass du den Datenschutzhinweis der Finanzverwaltung gelesen hast.",
            ));
        }
        let wrong = || {
            validation(
                "this is no certificate file (PKCS#12, up to 64 kB) or the PIN is empty",
                "Das ist keine Zertifikatsdatei (.pfx, bis 64 kB), oder die PIN fehlt.",
            )
        };
        if p.content.0.len() > 100_000 || p.pin.0.is_empty() || p.pin.0.len() > 128 || p.pin.0.contains('\0') {
            return Err(wrong());
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(p.content.0.trim())
            .map_err(|_| wrong())?;
        if bytes.len() > 64 * 1024 || !pkcs12_shape(&bytes) {
            return Err(wrong());
        }
        let content = base64::engine::general_purpose::STANDARD.encode(&bytes);
        // Opened once here, without the network: a wrong PIN or an expired one shows now, not on the
        // day of the Frist.
        let a = worker
            .call(Request::Certificate {
                certificate: content.clone(),
                pin: p.pin.0.clone(),
            })
            .await;
        let valid_until = match (a.outcome, a.valid_until.and_then(|t| DateTime::from_timestamp(t, 0))) {
            (Outcome::Valid, Some(t)) => t,
            (Outcome::Setup, _) => return Err(not_answering()),
            _ => {
                let why = a.findings.first().map(|f| format!(" ({})", f.code)).unwrap_or_default();
                return Err(validation(
                    format!("the certificate does not open with this PIN{why}"),
                    format!("Das Zertifikat lässt sich mit dieser PIN nicht öffnen{why}."),
                ));
            }
        };
        if let Some(e) = expired(valid_until, ctx.now) {
            return Err(e);
        }
        if let Some(alt) = certificate(ctx).await? {
            forget(ctx, alt.id).await?;
        }
        let id = Uuid::new_v4();
        let fingerprint = Sha256::digest(&bytes).to_vec();
        secret_store::store(ctx, PKCS12, id, &content).await?;
        secret_store::store(ctx, PIN, id, &p.pin.0).await?;
        sqlx::query(
            "insert into elster_certificate (mandant_id, id, fingerprint, notice_url, actor, stored_at, valid_until)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&fingerprint)
        .bind(notice_url)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .bind(valid_until)
        .execute(ctx.db())
        .await?;
        Ok(CertificateInfo {
            certificate_id: id,
            fingerprint: short(&fingerprint),
            stored_at: ctx.now,
            valid_until,
            last_used_at: None,
            uses: 0,
        })
    }
}

fn short(f: &[u8]) -> String {
    hex::encode(&f[..f.len().min(8)])
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CertificateRemovePayload {
    /// Your own password, confirmed again.
    pub password: Secret,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CertificateRemoved {
    pub certificate_id: Uuid,
}

pub struct CertificateRemove;

impl Command for CertificateRemove {
    const NAME: &'static str = "elster.certificate_remove";
    const DESCRIPTION: &'static str =
        "Removes the stored ELSTER certificate and its PIN for good. A person only, with her password confirmed again.";
    const FLAG: Option<&'static str> = Some(FLAG);
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const RUN_BY: RunBy = RunBy::Person;
    const ZWEITER_FAKTOR: bool = true;
    const ANHALTEN: bool = true;
    const SECRET: &'static [&'static str] = &["password"];
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some(PERSON);
    type Payload = CertificateRemovePayload;
    type Output = CertificateRemoved;
    async fn handle(p: CertificateRemovePayload, ctx: &mut Ctx) -> Result<CertificateRemoved, Error> {
        let who = account(ctx)?;
        decuma_mandant::account::passwort_bestaetigen(ctx, who, &p.password.0).await?;
        let id = certificate(ctx).await?.ok_or_else(no_certificate)?.id;
        forget(ctx, id).await?;
        Ok(CertificateRemoved { certificate_id: id })
    }
}

fn no_certificate() -> Error {
    conflict(
        "no ELSTER certificate is stored",
        "Es ist kein ELSTER-Zertifikat hinterlegt.",
        "The Inhaber stores it in Konto > ELSTER.",
        "Zertifikat unter Konto > ELSTER hinterlegen",
    )
}

fn not_answering() -> Error {
    conflict(
        "the official library does not answer; nothing was done",
        "Die amtliche Bibliothek antwortet nicht; es wurde nichts getan.",
        "Try again in a minute; if it stays, ask the operator of the installation.",
        "in einer Minute noch einmal versuchen, sonst den Betreiber der Installation fragen",
    )
}

// ---------- status ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Duty {
    /// privacy_notice, privacy_notice_acknowledged, certificate_valid, minimum_release or log_information.
    pub code: String,
    pub text: String,
    pub met: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ElsterStatus {
    /// test (nothing is filed) or live.
    pub mode: String,
    /// The major release of the installed library; none when it does not answer.
    pub release: Option<String>,
    pub notice_url: Option<String>,
    pub certificate: Option<CertificateInfo>,
    /// What using the official library asks of this installation, and whether it is there.
    pub duties: Vec<Duty>,
}

pub struct Status;

impl Command for Status {
    const NAME: &'static str = "elster.status";
    const DESCRIPTION: &'static str = "The transmission with the own ELSTER certificate: test or live, the release of the official library, whether a certificate is stored and when it was used, and the duties of the installation with what is missing.";
    const KIND: Kind = Kind::Query;
    const FLAG: Option<&'static str> = Some(FLAG);
    type Payload = Leer;
    type Output = ElsterStatus;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<ElsterStatus, Error> {
        let eric = ctx.services.get::<Installed>()?.worker.clone();
        let release = release(&eric).await;
        let certificate = match certificate(ctx).await? {
            None => None,
            Some(c) => {
                let (uses, last_used_at): (i64, Option<DateTime<Utc>>) =
                    sqlx::query_as("select count(*), max(started_at) from eric_attempt where certificate_id = $1")
                        .bind(c.id)
                        .fetch_one(ctx.db())
                        .await?;
                Some(CertificateInfo {
                    certificate_id: c.id,
                    fingerprint: short(&c.fingerprint),
                    stored_at: c.stored_at,
                    valid_until: c.valid_until,
                    last_used_at,
                    uses,
                })
            }
        };
        let notice_url = eric.notice_url();
        let sp = ctx.sprache;
        let duty = |code: &str, met: bool, en: &str, de: &str| Duty {
            code: code.into(),
            text: tx(sp, en, de),
            met,
        };
        let duties = vec![
            duty(
                "privacy_notice",
                notice_url.is_some(),
                "The privacy notice of the tax administration is shown before use.",
                "Der Datenschutzhinweis der Finanzverwaltung wird vor der Nutzung gezeigt.",
            ),
            duty(
                "privacy_notice_acknowledged",
                certificate.is_some(),
                "The Inhaber confirmed reading the privacy notice (when storing the certificate).",
                "Der Inhaber hat den Datenschutzhinweis zur Kenntnis genommen (beim Hinterlegen des Zertifikats).",
            ),
            duty(
                "certificate_valid",
                certificate.as_ref().is_some_and(|c| c.valid_until > ctx.now),
                "A valid certificate is stored.",
                "Ein gültiges Zertifikat ist hinterlegt.",
            ),
            duty(
                "minimum_release",
                release.as_deref().is_some_and(new_enough),
                "The official library has at least the minimum release.",
                "Die amtliche Bibliothek hat mindestens die Mindestversion.",
            ),
            duty(
                "log_information",
                true,
                "The official library writes a log on this server during a transmission; it is deleted right after.",
                "Die amtliche Bibliothek schreibt während einer Übermittlung ein Protokoll auf diesem Server; es wird direkt danach gelöscht.",
            ),
        ];
        Ok(ElsterStatus {
            mode: eric.mode().as_str().into(),
            release,
            notice_url,
            certificate,
            duties,
        })
    }
}

async fn release(eric: &Arc<dyn decuma_ports::eric::Eric>) -> Option<String> {
    let a = eric.call(Request::Version).await;
    // The major number: the rest is the build of one library, not of the package.
    a.version
        .filter(|_| a.outcome == Outcome::Version)
        .map(|v| v.split('.').next().unwrap_or_default().to_string())
}

fn new_enough(release: &str) -> bool {
    release
        .split('.')
        .next()
        .and_then(|m| m.trim().parse::<u32>().ok())
        .is_some_and(|m| m >= MIN_RELEASE)
}

// ---------- transmission ----------

/// One transmission: the released state and the data set made from it.
pub struct Job {
    pub meldung: String,
    pub meldungsart: &'static str,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub version: i32,
    pub freigabe_id: Uuid,
    /// The Actor of the Freigabe.
    pub released_by: Value,
    pub hash: Vec<u8>,
    pub stand: Value,
    pub stammdaten: Value,
    pub eingabeblatt: Value,
    pub datensatz: DataSet,
    /// A person confirmed that she did not file it by hand.
    pub not_filed_by_hand: bool,
}

pub struct Done {
    /// The Übermittlung, or the attempt when nothing was filed.
    pub id: Uuid,
    pub state: &'static str,
    pub transferticket: Option<String>,
    pub reason: Option<String>,
}

pub fn no_data_set(why: String) -> Error {
    conflict(
        format!("no data set can be made from this Meldung: {why}"),
        format!("Aus dieser Meldung lässt sich kein Datensatz erstellen: {why}"),
        "Complete the master data, or choose the way von_hand.",
        "Stammdaten vervollständigen oder von Hand übertragen",
    )
}

struct Last {
    id: Uuid,
    meldung: String,
    freigabe_id: Uuid,
    von: NaiveDate,
    bis: NaiveDate,
    version: i32,
    hash: Vec<u8>,
    mode: String,
    /// accepted, rejected, unknown, arrived or not_arrived.
    outcome: String,
    /// Of an unknown one: what the library named before it failed, for the person who looks it up.
    transferticket: Option<String>,
    started_at: DateTime<Utc>,
    reason: Option<String>,
    dataset: Vec<u8>,
    /// Its version is recorded as transmitted.
    filed: bool,
    /// Its Transferticket is recorded.
    recorded: bool,
}

impl Last {
    /// It stands in the way of any other: it may have arrived, or it arrived and its version is not
    /// recorded. Whatever its Freigabe and the values now.
    fn open(&self) -> bool {
        self.mode == "live" && !self.filed && matches!(self.outcome.as_str(), "unknown" | "accepted" | "arrived")
    }
    /// Accepted a second time: not the one recorded for its version.
    fn extra(&self) -> bool {
        self.mode == "live" && self.filed && !self.recorded && matches!(self.outcome.as_str(), "accepted" | "arrived")
    }
    fn is(&self, meldung: &str) -> bool {
        self.meldung.eq_ignore_ascii_case(meldung)
    }
}

/// What the ELSTER server accepted stays accepted, whatever a person recorded meanwhile.
const STATE: &str =
    "case when r.outcome = 'accepted' then 'accepted' else coalesce(z.outcome, r.outcome, 'unknown') end";

/// The attempts of a Meldungsart, oldest first.
async fn attempts(ctx: &mut Ctx, art: &str) -> Result<Vec<Last>, Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select a.id, a.meldung, a.freigabe_id, a.von, a.bis, a.version, a.hash, a.mode, a.started_at, {STATE} as outcome,
                a.dataset_sha256, r.reason,
                coalesce(r.transferticket, z.transferticket, r.protocol->>'transferticket') as transferticket,
                exists(select 1 from uebermittelt t where t.meldung = a.meldung and t.version = a.version) as filed,
                exists(select 1 from uebermittelt t join uebermittlung_ergebnis e on e.uebermittlung_id = t.uebermittlung_id
                        where t.meldung = a.meldung and e.transferticket = coalesce(r.transferticket, z.transferticket)) as recorded
           from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id
           left join eric_attempt_resolution z on z.attempt_id = a.id
          where a.meldungsart = $1 order by a.started_at, a.attempt_no"
    )))
    .bind(art)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Last {
                id: r.try_get("id")?,
                meldung: r.try_get("meldung")?,
                freigabe_id: r.try_get("freigabe_id")?,
                von: r.try_get("von")?,
                bis: r.try_get("bis")?,
                version: r.try_get("version")?,
                hash: r.try_get("hash")?,
                mode: r.try_get("mode")?,
                outcome: r.try_get("outcome")?,
                transferticket: r.try_get("transferticket")?,
                started_at: r.try_get("started_at")?,
                reason: r.try_get("reason")?,
                dataset: r.try_get("dataset_sha256")?,
                filed: r.try_get("filed")?,
                recorded: r.try_get("recorded")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Error::from)
}

fn unknown(a: &Last) -> Error {
    conflict(
        format!(
            "it is not known whether an earlier transmission of {} arrived (attempt {})",
            a.meldung, a.id
        ),
        "Es ist nicht bekannt, ob eine frühere Übermittlung dieser Meldung angekommen ist.",
        "Look in Mein ELSTER whether it arrived and record it (filing.resolve_attempt); nothing is sent again before.",
        "In Mein ELSTER nachsehen, ob sie angekommen ist, und das Ergebnis eintragen; vorher wird nichts erneut gesendet",
    )
}

/// First step of transmitting on any way, before the Meldung is computed (it may no longer exist, or
/// have another period): an accepted attempt whose Command did not get to record it is recorded now,
/// with the state that was sent, and nothing else is sent; an unknown one refuses.
pub async fn settle(ctx: &mut Ctx, art: &'static str, meldung: &str) -> Result<Option<Done>, Error> {
    adopt(ctx, art).await?;
    let Some(a) = attempts(ctx, art)
        .await?
        .into_iter()
        .find(|a| a.is(meldung) && a.open())
    else {
        return Ok(None);
    };
    if a.outcome == "unknown" {
        return Err(unknown(&a));
    }
    let ticket = a
        .transferticket
        .clone()
        .ok_or_else(|| internal("an accepted attempt without Transferticket"))?;
    file_stored(ctx, art, &a, &ticket).await.map(Some)
}

/// Before another filing of a period, on any way: no open transmission of it or of one that overlaps
/// it, and none in the journal this database does not know (it was restored from a backup).
/// `recording`: the Transferticket a person records, trimmed. Returns the version it belongs to when it
/// is the oldest transmission of this Meldung that only the journal knows.
pub async fn nothing_open(
    ctx: &mut Ctx,
    art: &'static str,
    meldung: &str,
    von: NaiveDate,
    bis: NaiveDate,
    recording: Option<&str>,
) -> Result<Option<i32>, Error> {
    adopt(ctx, art).await?;
    let open = |a: &Last| a.open() && (a.is(meldung) || (a.von <= bis && von <= a.bis));
    match attempts(ctx, art).await?.into_iter().find(open) {
        None => not_restored(ctx, art, meldung, von, bis, recording).await,
        Some(a) if a.outcome == "unknown" => Err(unknown(&a)),
        Some(a) => Err(conflict(
            format!(
                "ELSTER accepted an earlier transmission of this period ({}, Transferticket {})",
                a.meldung,
                a.transferticket.unwrap_or_default()
            ),
            "ELSTER hat eine frühere Übermittlung dieses Zeitraums angenommen.",
            format!(
                "Record it first: transmit {} (filing.transmit, zusammenfassende_meldung.transmit); nothing is sent again.",
                a.meldung
            ),
            "Die frühere Meldung noch einmal übermitteln: Es wird nur das Ergebnis übernommen, nichts erneut gesendet",
        )),
    }
}

/// What a person sees on the Meldung: code, English, German.
pub async fn notices(
    ctx: &mut Ctx,
    art: &str,
    meldung: &str,
    von: NaiveDate,
    bis: NaiveDate,
) -> Result<Vec<(&'static str, String, String)>, Error> {
    let mut out = vec![];
    for a in attempts(ctx, art).await?.into_iter().filter(|a| a.is(meldung)) {
        let t = a.transferticket.clone().unwrap_or_default();
        if a.extra() {
            out.push((
                "accepted_twice",
                format!("ELSTER accepted a further transmission of this Meldung (Transferticket {t}) that is not the one recorded here. Compare the values in Mein ELSTER."),
                format!("ELSTER hat zu dieser Meldung eine weitere Übermittlung angenommen (Transferticket {t}), die hier nicht vermerkt ist. Vergleiche die Werte in Mein ELSTER."),
            ));
        } else if a.open() && a.outcome == "unknown" {
            out.push((
                "transmission_unknown",
                "It is not known whether a transmission of this Meldung arrived. Look in Mein ELSTER and record what you found.".into(),
                "Es ist nicht bekannt, ob eine Übermittlung dieser Meldung angekommen ist. Sieh in Mein ELSTER nach und trag das Ergebnis ein.".into(),
            ));
        } else if a.open() {
            out.push((
                "transmission_not_recorded",
                format!("ELSTER accepted this Meldung (Transferticket {t}); transmit it once more to record it, nothing is sent again."),
                format!("ELSTER hat diese Meldung angenommen (Transferticket {t}). Übermittle sie noch einmal, dann wird sie vermerkt; es wird nichts erneut gesendet."),
            ));
        }
    }
    // Only shown: whoever files is refused ([`not_restored`]).
    let readable = journal(ctx).is_none_or(|j| entries(&j, MandantId(ctx.target.id())).is_some());
    let all = if readable { missing(ctx).await? } else { Read::default() };
    if !readable || all.damaged.iter().any(|d| d.concerns(art, von, bis)) {
        out.push((
            "transmission_journal_unreadable",
            "The journal of transmissions of this installation cannot be read for this Meldung, so it is not known whether it was transmitted before. Nothing is transmitted until the operator of the installation has cleared it.".into(),
            "Das Übermittlungsverzeichnis dieser Installation ist für diese Meldung nicht lesbar. Ob sie schon übermittelt wurde, ist deshalb nicht bekannt; bis der Betreiber das geklärt hat, wird sie nicht übermittelt.".into(),
        ));
    }
    for e in all.entries.into_iter().filter(|e| e.art == art && e.is(meldung)) {
        let t = e.ticket.as_deref().unwrap_or("?");
        out.push((
            "transmission_not_known_here",
            format!("A transmission of this Meldung (Transferticket {t}) is missing in this database: it was restored from an older state. Look in Mein ELSTER and record what you found."),
            format!("Eine Übermittlung dieser Meldung (Transferticket {t}) fehlt in diesem Datenbestand: er wurde aus einer älteren Sicherung wiederhergestellt. Sieh in Mein ELSTER nach und trag das Ergebnis ein."),
        ));
    }
    Ok(out)
}

// ---------- journal ----------

/// A live transmission as the journal has it.
struct Entry {
    id: Uuid,
    art: String,
    meldung: String,
    von: NaiveDate,
    bis: NaiveDate,
    version: i32,
    freigabe_id: Uuid,
    hash: Vec<u8>,
    dataset: String,
    started_at: DateTime<Utc>,
    outcome: Option<String>,
    ticket: Option<String>,
}

impl Entry {
    fn is(&self, meldung: &str) -> bool {
        self.meldung.eq_ignore_ascii_case(meldung)
    }
    /// It is of this Meldung, or of a period that overlaps its period.
    fn concerns(&self, art: &str, meldung: &str, von: NaiveDate, bis: NaiveDate) -> bool {
        self.art == art && (self.is(meldung) || (self.von <= bis && von <= self.bis))
    }
}

fn journal(ctx: &Ctx) -> Option<Journal> {
    ctx.services.get::<Installed>().ok()?.worker.journal()
}

fn journal_unreadable() -> Error {
    conflict(
        "the journal of transmissions of this installation cannot be read; nothing was done",
        "Das Übermittlungsverzeichnis dieser Installation ist nicht lesbar; es wurde nichts getan.",
        "Ask the operator of the installation (DECUMA_ERIC_JOURNAL).",
        "Bitte den Betreiber der Installation.",
    )
}

/// An entry of the journal that cannot be read, or its answer: the name still says what it is of.
struct Damaged {
    id: Uuid,
    art: String,
    von: NaiveDate,
    bis: NaiveDate,
}

impl Damaged {
    fn concerns(&self, art: &str, von: NaiveDate, bis: NaiveDate) -> bool {
        self.art == art && self.von <= bis && von <= self.bis
    }
}

#[derive(Default)]
struct Read {
    /// Oldest first.
    entries: Vec<Entry>,
    damaged: Vec<Damaged>,
}

fn entry_name(id: Uuid, art: &str, von: NaiveDate, bis: NaiveDate) -> String {
    format!("{id}.{art}.{von}.{bis}.json")
}

/// None: the journal did not write a file of this name.
fn entry_of(name: &str) -> Option<Damaged> {
    let parts: Vec<&str> = name.strip_suffix(".json")?.split('.').collect();
    let [id, art, von, bis] = parts[..] else { return None };
    Some(Damaged {
        id: id.parse().ok()?,
        art: ARTEN.contains(&art).then(|| art.to_string())?,
        von: von.parse().ok()?,
        bis: bis.parse().ok()?,
    })
}

fn entry(d: &Damaged, v: &Value, result: Option<&Value>) -> Option<Entry> {
    let text = |k: &str| v[k].as_str().map(String::from);
    let day = |k: &str| v[k].as_str().and_then(|d| d.parse::<NaiveDate>().ok());
    let outcome = match result {
        None => None,
        Some(r) => Some(r["outcome"].as_str()?.to_string()),
    };
    let e = Entry {
        id: d.id,
        art: text("meldungsart")?,
        meldung: text("meldung")?,
        von: day("von")?,
        bis: day("bis")?,
        version: i32::try_from(v["version"].as_i64()?).ok()?,
        freigabe_id: text("freigabe_id")?.parse().ok()?,
        hash: hex::decode(text("hash")?).ok()?,
        dataset: text("dataset_sha256")?,
        started_at: text("started_at")?.parse().ok()?,
        outcome,
        ticket: result.and_then(|r| r["transferticket"].as_str()).map(String::from),
    };
    (e.art == d.art && e.von == d.von && e.bis == d.bis).then_some(e)
}

/// What the journal has of this Mandant; files it did not write are nothing to it. None when its
/// directory cannot be read.
fn entries(journal: &Journal, mandant: MandantId) -> Option<Read> {
    let files = journal.read(&mandant.to_string()).ok()?;
    let mut out = Read::default();
    for (name, v) in &files {
        let Some(d) = entry_of(name) else { continue };
        let result = files
            .iter()
            .find(|(n, _)| *n == format!("{}.result", d.id))
            .map(|(_, r)| r);
        let read = match (v, result) {
            (_, Some(None)) | (None, _) => None,
            (Some(v), r) => entry(&d, v, r.and_then(Option::as_ref)),
        };
        match read {
            Some(e) => out.entries.push(e),
            None => {
                tracing::warn!(attempt = %d.id, "an entry of the journal of transmissions cannot be read");
                out.damaged.push(d);
            }
        }
    }
    out.entries.sort_by_key(|e| e.started_at);
    Some(out)
}

/// The transmissions only the journal knows, oldest first: this database was restored from before them,
/// and nobody recorded yet what became of them; and those of which this is not known, because the
/// entry cannot be read and the database has no answer either.
async fn missing(ctx: &mut Ctx) -> Result<Read, Error> {
    let Some(j) = journal(ctx) else {
        return Ok(Read::default());
    };
    let all = entries(&j, MandantId(ctx.target.id())).ok_or_else(journal_unreadable)?;
    let mut out = Read::default();
    for d in all.damaged {
        let known: bool = sqlx::query_scalar(
            "select exists(select 1 from eric_attempt_result where attempt_id = $1)
                 or exists(select 1 from eric_attempt_resolution where attempt_id = $1)
                 or exists(select 1 from eric_journal_resolution where attempt_id = $1)",
        )
        .bind(d.id)
        .fetch_one(ctx.db())
        .await?;
        if !known {
            out.damaged.push(d);
        }
    }
    for e in all.entries {
        if e.outcome.as_deref() == Some("rejected") {
            continue;
        }
        let known: bool = sqlx::query_scalar(
            "select exists(select 1 from eric_attempt where id = $1)
                 or exists(select 1 from eric_journal_resolution where attempt_id = $1)
                 or exists(select 1 from uebermittelt t join uebermittlung_ergebnis r on r.uebermittlung_id = t.uebermittlung_id
                            where t.meldung = $2 and case when $3::text is null then t.version >= $4 else r.transferticket = $3 end)",
        )
        .bind(e.id)
        .bind(&e.meldung)
        .bind(&e.ticket)
        .bind(e.version)
        .fetch_one(ctx.db())
        .await?;
        if !known {
            out.entries.push(e);
        }
    }
    Ok(out)
}

/// An answer that reached the journal but not the database is taken over.
async fn adopt(ctx: &mut Ctx, art: &str) -> Result<(), Error> {
    let Some(j) = journal(ctx) else { return Ok(()) };
    let waiting: Vec<Uuid> = sqlx::query_scalar(
        "select a.id from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id
          where a.meldungsart = $1 and a.mode = 'live' and r.attempt_id is null",
    )
    .bind(art)
    .fetch_all(ctx.db())
    .await?;
    if waiting.is_empty() {
        return Ok(());
    }
    let mandant = MandantId(ctx.target.id());
    let all = entries(&j, mandant).ok_or_else(journal_unreadable)?;
    for e in all.entries.iter().filter(|e| waiting.contains(&e.id)) {
        let (Some(outcome), true) = (
            &e.outcome,
            e.outcome.as_deref() != Some("accepted") || e.ticket.is_some(),
        ) else {
            continue;
        };
        // Its task still writes the row, with the protocol the journal does not have.
        if !ended(ctx, e.id).await? {
            continue;
        }
        sqlx::query(
            "insert into eric_attempt_result (mandant_id, attempt_id, outcome, transferticket, protocol, at)
             values ($1, $2, $3, $4, $5, $6) on conflict (attempt_id) do nothing",
        )
        .bind(mandant.0)
        .bind(e.id)
        .bind(outcome)
        .bind(e.ticket.as_ref().filter(|_| outcome == "accepted"))
        .bind(json!({ "way": "eric", "from": "journal" }))
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    Ok(())
}

/// A database restored from a backup does not know what was sent after it; the journal does. One of them
/// is recorded at a time, the oldest first. Returns the version the Transferticket `recording` belongs to.
async fn not_restored(
    ctx: &mut Ctx,
    art: &str,
    meldung: &str,
    von: NaiveDate,
    bis: NaiveDate,
    recording: Option<&str>,
) -> Result<Option<i32>, Error> {
    let all = missing(ctx).await?;
    // Recording a filing sends nothing and comes before the damaged file is moved away.
    let records = recording.is_some_and(|t| !t.is_empty());
    if !records && all.damaged.iter().any(|d| d.concerns(art, von, bis)) {
        return Err(journal_unreadable());
    }
    let Some(e) = all.entries.into_iter().find(|e| e.concerns(art, meldung, von, bis)) else {
        return Ok(None);
    };
    if recording.is_some_and(|t| !t.is_empty())
        && e.is(meldung)
        && (e.ticket.is_none() || e.ticket.as_deref() == recording)
    {
        return Ok(Some(e.version));
    }
    Err(not_known_here(ctx, &e))
}

fn not_known_here(ctx: &Ctx, e: &Entry) -> Error {
    let day = ctx.zeitzone().tag(e.started_at);
    let t = e.ticket.as_deref().unwrap_or("?");
    conflict(
        format!(
            "this database does not know a transmission of {} on {day} (Transferticket {t}, attempt {}); it was restored from an older state",
            e.meldung, e.id
        ),
        format!(
            "Eine Übermittlung vom {} (Transferticket {t}) fehlt in diesem Datenbestand; er wurde aus einer älteren Sicherung wiederhergestellt.",
            Sprache::De.tag(day)
        ),
        "Nothing is sent. Look in Mein ELSTER whether it arrived and record it (filing.attempts, filing.resolve_attempt); where the Freigabe is missing here too, with its values (filing.record_external, zusammenfassende_meldung.record_external).",
        "Es wird nichts gesendet. In Mein ELSTER nachsehen, ob sie angekommen ist, und das Ergebnis eintragen; fehlt auch die Freigabe, mit ihren Werten als extern abgegeben erfassen",
    )
}

/// Live only: the journal is this database's. It has the id that the database has since the first live
/// transmission of the Mandant, and every accepted one; else it is another (a copy of the installation, a
/// lost directory) and would not know a later one either.
async fn journal_complete(ctx: &mut Ctx) -> Result<(), Error> {
    let another = || {
        conflict(
            "the journal of transmissions does not belong to this database; nothing is sent",
            "Das Übermittlungsverzeichnis gehört nicht zu diesem Datenbestand; es wird nichts gesendet.",
            "The operator checks DECUMA_ERIC_JOURNAL; after a loss the transmissions are compared with Mein ELSTER (https://decuma.de/en/docs/self-hosting, Restore).",
            "Bitte den Betreiber der Installation.",
        )
    };
    let j = journal(ctx).ok_or_else(another)?;
    let mandant = MandantId(ctx.target.id());
    let all = entries(&j, mandant).ok_or_else(journal_unreadable)?;
    let compared = match j.compared(&mandant.to_string()).map_err(|_| journal_unreadable())? {
        None => None,
        Some((text, written)) => {
            let t: DateTime<Utc> = text.parse().map_err(|_| journal_unreadable())?;
            if t > ctx.now {
                return Err(conflict(
                    "the comparison with Mein ELSTER in the journal lies in the future; nothing is sent",
                    "Der Vergleich mit Mein ELSTER im Übermittlungsverzeichnis liegt in der Zukunft; es wird nichts gesendet.",
                    "The operator corrects the file `compared` of this Mandant (https://decuma.de/en/docs/self-hosting, Restore).",
                    "Bitte den Betreiber der Installation.",
                ));
            }
            // It says nothing about what came after it was written.
            Some(t.min(written.into()))
        }
    };
    let sent: Vec<Uuid> = sqlx::query_scalar(
        "select a.id from eric_attempt a join eric_attempt_result r on r.attempt_id = a.id
          where a.mode = 'live' and r.outcome = 'accepted' and ($1::timestamptz is null or a.started_at >= $1)",
    )
    .bind(compared)
    .fetch_all(ctx.db())
    .await?;
    let has = |s: &Uuid| all.entries.iter().any(|e| e.id == *s) || all.damaged.iter().any(|d| d.id == *s);
    if !sent.iter().all(has) {
        return Err(another());
    }
    let files = j.read(&mandant.to_string()).map_err(|_| journal_unreadable())?;
    let there = match files.iter().find(|(n, _)| n == Journal::IDENTITY) {
        None => None,
        Some((_, v)) => Some(
            v.as_ref()
                .and_then(|v| v["id"].as_str()?.parse::<Uuid>().ok())
                .ok_or_else(journal_unreadable)?,
        ),
    };
    let here: Option<Uuid> = sqlx::query_scalar("select id from eric_journal")
        .fetch_optional(ctx.db())
        .await?;
    let id = match (here, there) {
        (Some(a), Some(b)) if a == b => return Ok(()),
        (Some(_), Some(_)) => return Err(another()),
        (Some(_), None) if compared.is_none() => return Err(another()),
        (a, b) => a.or(b).unwrap_or_else(Uuid::new_v4),
    };
    if ctx.dry_run {
        return Ok(());
    }
    if there.is_none() {
        j.write(&mandant.to_string(), Journal::IDENTITY, &json!({ "id": id }))
            .map_err(|_| journal_unreadable())?;
    }
    if here.is_none() {
        // Committed now, whatever becomes of this Command.
        let mut c = connection(&ctx.pool, mandant).await?;
        sqlx::query("insert into eric_journal (mandant_id, id) values ($1, $2) on conflict (mandant_id) do nothing")
            .bind(mandant.0)
            .bind(id)
            .execute(&mut c)
            .await?;
        commit(c).await?;
    }
    Ok(())
}

/// A connection of its own inside a transaction of this Mandant. Everything it sets ends with the
/// transaction, so it is also right behind a pooler that hands out connections per transaction.
async fn connection(pool: &sqlx::PgPool, mandant: MandantId) -> Result<PgConnection, sqlx::Error> {
    let mut c = PgConnection::connect_with(&pool.connect_options()).await?;
    sqlx::query("begin").execute(&mut c).await?;
    sqlx::query(
        "select set_config('lock_timeout', '30s', true), set_config('idle_in_transaction_session_timeout', '0', true),
                set_config('decuma.mandant_id', $1, true)",
    )
    .bind(mandant.to_string())
    .execute(&mut c)
    .await?;
    Ok(c)
}

async fn commit(mut c: PgConnection) -> Result<(), sqlx::Error> {
    sqlx::query("commit").execute(&mut c).await?;
    c.close().await
}

/// Records an accepted or arrived attempt as it was released, from the stored Freigabe.
async fn file_stored(ctx: &mut Ctx, art: &'static str, a: &Last, ticket: &str) -> Result<Done, Error> {
    let (stand, stammdaten): (Value, Value) =
        sqlx::query_as("select stand, stammdaten from meldung_freigabe where id = $1")
            .bind(a.freigabe_id)
            .fetch_one(ctx.db())
            .await?;
    let answer: Option<(Option<Value>, Option<Vec<u8>>)> =
        sqlx::query_as("select protocol, protocol_file from eric_attempt_result where attempt_id = $1")
            .bind(a.id)
            .fetch_optional(ctx.db())
            .await?;
    let (protocol, datei) = answer.unwrap_or_default();
    let job = Job {
        meldung: a.meldung.clone(),
        meldungsart: art,
        von: a.von,
        bis: a.bis,
        version: a.version,
        freigabe_id: a.freigabe_id,
        released_by: Value::Null,
        hash: a.hash.clone(),
        stand,
        stammdaten,
        eingabeblatt: Value::Null,
        datensatz: DataSet {
            datenart: String::new(),
            xml: String::new(),
        },
        not_filed_by_hand: false,
    };
    let day = filing_day(ctx, a.started_at, protocol.as_ref());
    file(ctx, &job, ticket, protocol, datei, day).await
}

/// The day of the filing: that of the receipt the server names in its answer, else that of sending.
/// Never the day somebody recorded it.
fn filing_day(ctx: &Ctx, started_at: DateTime<Utc>, protocol: Option<&Value>) -> NaiveDate {
    let sent = ctx.zeitzone().tag(started_at);
    protocol
        .and_then(|p| p["server_answer"].as_str())
        .and_then(received)
        .filter(|d| (*d - sent).num_days().abs() <= 1)
        .unwrap_or(sent)
}

/// `EingangsDatum` (JJJJMMTThhmmss) of the server's answer.
fn received(answer: &str) -> Option<NaiveDate> {
    let t = decuma_ports::eric::texts(answer, "EingangsDatum").into_iter().next()?;
    NaiveDate::parse_from_str(t.get(..8)?, "%Y%m%d").ok()
}

/// Its input sheet was opened by a transmission by hand and nothing is recorded: it may be filed. (A
/// sheet only looked at, filing.input_sheet, leaves no trace.)
pub async fn begun_by_hand(ctx: &mut Ctx, meldung: &str, version: i32) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from uebermittlung u left join uebermittlung_ergebnis e on e.uebermittlung_id = u.id
          where u.meldung = $1 and u.version = $2 and u.weg = 'von_hand' and e.uebermittlung_id is null)",
    )
    .bind(meldung)
    .bind(version)
    .fetch_one(ctx.db())
    .await?)
}

/// A way that sends itself; call [`settle`] and [`nothing_open`] first. The intent is committed here, on
/// a connection of its own that holds the lock of the attempt until its result is written, while the
/// lock of the Mandant is held and before anything that outlives this Command starts; the result is
/// committed by the task that sends. So neither a caller who hangs up, nor a crash, nor
/// a failing Command loses it, and no second Command finds the Meldung untouched.
/// The Belegabruf (ElsterVaStDaten) with the Mandant's own certificate: each Beleg the tax
/// administration holds for `idnr` and `year`, decoded (its XML). Nothing is filed and nothing is
/// stored here; the custody is a transmission's: a person starts it, the slot, the minimum release,
/// the stored certificate and PIN read only for the call, the lock of the certificate. In test mode
/// the request carries the Testmerker; the official test data only answer to it.
pub async fn fetch_vast(ctx: &mut Ctx, idnr: &str, year: i32, name: &str) -> Result<Vec<String>, Error> {
    if let Some(e) = guard(ctx).await? {
        return Err(e);
    }
    if !matches!(ctx.actor, Actor::Human { .. }) || ctx.nested {
        return Err(Error::new(
            Code::NeedsHuman,
            "a person fetches her data from the tax administration herself, with her certificate",
        )
        .de("Die Daten vom Finanzamt ruft die Person selbst ab, mit ihrem Zertifikat.")
        .next("Nothing was fetched. The person starts it on the screen of the Erklärung.")
        .next_de("Nichts wurde abgerufen. Die Person startet den Abruf in der Erklärung"));
    }
    let installed = ctx.services.get::<Installed>()?;
    let _slot = tokio::time::timeout(Duration::from_secs(1), installed.slots.clone().acquire_owned())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            Error::new(Code::Busy, "too many transmissions at once; nothing was fetched")
                .de("Gerade laufen zu viele Übermittlungen; es wurde nichts abgerufen.")
        })?;
    if !release(&installed.worker).await.as_deref().is_some_and(new_enough) {
        return Err(conflict(
            "the official library is missing or older than the minimum release",
            "Die amtliche Bibliothek fehlt oder ist älter als die Mindestversion.",
            "Ask the operator of the installation to update it.",
            "Bitte den Betreiber der Installation, sie zu aktualisieren.",
        ));
    }
    let stored = certificate(ctx).await?.ok_or_else(no_certificate)?;
    if let Some(e) = expired(stored.valid_until, ctx.now) {
        return Err(e);
    }
    if ctx.dry_run {
        return Ok(vec![]);
    }
    let pkcs12 = secret_store::read_ctx(ctx, PKCS12, stored.id)
        .await?
        .ok_or_else(no_certificate)?;
    let pin = secret_store::read_ctx(ctx, PIN, stored.id)
        .await?
        .ok_or_else(no_certificate)?;
    // The lock of the certificate, as a transmission holds it, until the answer is in.
    let mut held = connection(&ctx.pool, MandantId(ctx.target.id())).await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("elster_certificate:{}", hex::encode(&stored.fingerprint)))
        .execute(&mut held)
        .await?;
    let worker = installed.worker.clone();
    let request = Request::Fetch {
        mode: worker.mode(),
        not_after: decuma_ports::eric::unix_now() + decuma_ports::eric::BEGIN,
        idnr: idnr.into(),
        year,
        name: name.into(),
        certificate: pkcs12,
        pin,
    };
    let answer = tokio::spawn(async move { worker.call(request).await })
        .await
        .map_err(internal)?;
    let _ = held.close().await;
    match answer.outcome {
        Outcome::Accepted => Ok(answer.documents),
        Outcome::Setup => Err(not_answering()),
        _ => {
            let why: Vec<String> = answer
                .findings
                .iter()
                .map(|f| format!("{}: {}", f.code, f.text))
                .collect();
            let why = why.join("; ");
            Err(conflict(
                format!("the tax administration did not hand out the data: {why}"),
                format!("Das Finanzamt hat die Daten nicht herausgegeben: {why}"),
                "Check the IdNr and the certificate (it must be registered with this IdNr) and try again.",
                "IdNr und Zertifikat prüfen (es muss mit dieser IdNr registriert sein) und erneut abrufen",
            ))
        }
    }
}

pub async fn transmit(ctx: &mut Ctx, weg: Arc<dyn Uebermittlungsweg>, job: Job) -> Result<Done, Error> {
    if let Some(e) = guard(ctx).await? {
        return Err(e);
    }
    let mode = weg.electronic().unwrap_or(Mode::Test);
    if job.released_by["kind"] != "human" {
        return Err(conflict(
            "this way needs the Freigabe of a person",
            "Dieser Weg braucht die Freigabe eines Menschen.",
            "A person of the Mandant releases the Meldung.",
            "Ein Mensch gibt die Meldung frei",
        ));
    }
    let person = matches!(ctx.actor, Actor::Human { .. }) && !ctx.nested;
    if ctx.nested || (mode == Mode::Live && !person) {
        return Err(Error::new(
            Code::NeedsHuman,
            "a person starts the transmission on this way, each on its own (no batch, no confirmation, no program)",
        )
        .de("Diese Übermittlung startet ein Mensch, jede einzeln.")
        .next(format!(
            "Nothing was sent. A person transmits it on the Freigabe screen: #/steuern/{}/freigabe",
            job.meldung
        ))
        .next_de(format!(
            "Nichts wurde gesendet. Ein Mensch übermittelt im Freigabe-Bildschirm: #/steuern/{}/freigabe",
            job.meldung
        )));
    }
    let mut earlier = attempts(ctx, job.meldungsart).await?;
    earlier.retain(|a| a.meldung == job.meldung);
    if earlier
        .iter()
        .any(|a| a.freigabe_id == job.freigabe_id && !matches!(a.outcome.as_str(), "rejected" | "not_arrived"))
    {
        return Err(conflict(
            "this Freigabe was already used for a transmission",
            "Diese Freigabe wurde schon für eine Übermittlung verwendet.",
            "Release the Meldung again.",
            "erneut freigeben",
        ));
    }
    let by_hand = begun_by_hand(ctx, &job.meldung, job.version).await?;
    if by_hand && !(job.not_filed_by_hand && person) {
        return Err(conflict(
            "the input sheet of this Meldung was opened and may have been filed by hand",
            "Das Eingabeblatt dieser Meldung wurde geöffnet; vielleicht ist sie schon von Hand abgegeben.",
            "A person confirms that it was not filed by hand (not_filed_by_hand: true), or enters its Transferticket.",
            "Bestätige, dass du sie nicht von Hand abgegeben hast, oder trag das Transferticket ein",
        ));
    }
    // A period filed under another name (a changed Voranmeldungszeitraum): a person judges it.
    let other: Option<String> = sqlx::query_scalar(
        "select t.meldung from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
          where u.meldungsart = $1 and u.meldung <> $2 and u.von <= $4 and u.bis >= $3 limit 1",
    )
    .bind(job.meldungsart)
    .bind(&job.meldung)
    .bind(job.von)
    .bind(job.bis)
    .fetch_optional(ctx.db())
    .await?;
    if let Some(other) = other {
        return Err(conflict(
            format!("a part of this period is already transmitted ({other})"),
            "Ein Teil dieses Zeitraums ist schon übermittelt.",
            "Check the Voranmeldungszeitraum; what is still missing is filed by hand in Mein ELSTER (von_hand).",
            "Voranmeldungszeitraum prüfen; was noch fehlt, von Hand in Mein ELSTER abgeben",
        ));
    }
    let installed = ctx.services.get::<Installed>()?;
    // The slot before anything that waits for the library: whoever waits holds a connection and the
    // Mandant, so it is short, and at most two do.
    let slot = tokio::time::timeout(Duration::from_secs(1), installed.slots.clone().acquire_owned())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            Error::new(
                Code::Busy,
                "too many transmissions at once, or the installation is stopping; nothing was sent",
            )
            .de("Gerade laufen zu viele Übermittlungen; es wurde nichts gesendet.")
        })?;
    if !release(&installed.worker).await.as_deref().is_some_and(new_enough) {
        return Err(conflict(
            "the official library is missing or older than the minimum release",
            "Die amtliche Bibliothek fehlt oder ist älter als die Mindestversion.",
            "Ask the operator of the installation to update it.",
            "Bitte den Betreiber der Installation, sie zu aktualisieren.",
        ));
    }
    let stored = certificate(ctx).await?.ok_or_else(no_certificate)?;
    if let Some(e) = expired(stored.valid_until, ctx.now) {
        return Err(e);
    }
    let certificate_id = stored.id;
    if mode == Mode::Live {
        journal_complete(ctx).await?;
    }
    weg.pruefen(Auftrag {
        stand: &job.stand,
        eingabeblatt: &job.eingabeblatt,
        datensatz: Some(&job.datensatz),
        zertifikat: None,
    })
    .await
    .map_err(|g| {
        conflict(
            format!("the official check refuses the Meldung: {g}"),
            format!("Die amtliche Prüfung lehnt die Meldung ab: {g}"),
            "Correct the Meldung and release again.",
            "Meldung korrigieren und erneut freigeben",
        )
    })?;
    let id = Uuid::new_v4();
    if ctx.dry_run {
        return Ok(Done {
            id,
            state: "begonnen",
            transferticket: None,
            reason: None,
        });
    }
    let certificate = Certificate {
        pkcs12: secret_store::read_ctx(ctx, PKCS12, certificate_id)
            .await?
            .ok_or_else(no_certificate)?,
        pin: secret_store::read_ctx(ctx, PIN, certificate_id)
            .await?
            .ok_or_else(no_certificate)?,
    };
    let mandant = MandantId(ctx.target.id());
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    let started_at = ctx.clock.now();
    let intent = async {
        // The locks live in this transaction until the result is written; the intent in its own, committed.
        let mut held = connection(&ctx.pool, mandant).await?;
        sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(attempt_lock(id))
            .execute(&mut held)
            .await?;
        let mut c = connection(&ctx.pool, mandant).await?;
        sqlx::query(
            "insert into eric_attempt (mandant_id, id, meldung, meldungsart, von, bis, version, freigabe_id, hash, mode, attempt_no,
               dataset_sha256, certificate_id, actor, started_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        )
        .bind(mandant.0)
        .bind(id)
        .bind(&job.meldung)
        .bind(job.meldungsart)
        .bind(job.von)
        .bind(job.bis)
        .bind(job.version)
        .bind(job.freigabe_id)
        .bind(&job.hash)
        .bind(mode.as_str())
        .bind(earlier.len() as i32 + 1)
        .bind(Sha256::digest(job.datensatz.xml.as_bytes()).to_vec())
        .bind(certificate_id)
        .bind(&actor)
        .bind(started_at)
        .execute(&mut c)
        .await?;
        commit(c).await?;
        Ok::<_, sqlx::Error>(held)
    };
    let connection = match tokio::time::timeout(Duration::from_secs(10), intent).await {
        Ok(Ok(c)) => c,
        Ok(Err(sqlx::Error::Database(d))) if d.is_unique_violation() => {
            return Err(conflict(
                "another transmission of this Meldung has just begun; nothing was sent",
                "Eine andere Übermittlung dieser Meldung hat gerade begonnen; es wurde nichts gesendet.",
                "Look at the Meldung again.",
                "Meldung neu ansehen",
            ));
        }
        Ok(Err(e)) => return Err(Error::from(e)),
        Err(_) => return Err(not_answering()),
    };
    // Its own task: a caller who hangs up does not stop a transmission half way.
    let sending = Sending {
        pool: ctx.pool.clone(),
        clock: ctx.clock.clone(),
        journal: installed.worker.journal().filter(|_| mode == Mode::Live),
        mandant,
        id,
        lock: format!("elster_certificate:{}", hex::encode(&stored.fingerprint)),
        started_at,
        job,
        certificate,
        weg,
    };
    let (job, sendung) = tokio::spawn(async move {
        let _slot = slot;
        sending.run(connection).await
    })
    .await
    .map_err(internal)??;
    match sendung {
        Sendung::Angenommen {
            transferticket,
            protokoll,
            datei,
        } if mode == Mode::Live => {
            let day = filing_day(ctx, started_at, Some(&protokoll));
            file(ctx, &job, &transferticket, Some(protokoll), datei, day).await
        }
        Sendung::Angenommen { transferticket, .. } => Ok(Done {
            id,
            state: "test_accepted",
            transferticket: Some(transferticket),
            reason: None,
        }),
        Sendung::Abgelehnt { grund, .. } if mode == Mode::Test => Ok(Done {
            id,
            state: "abgelehnt",
            transferticket: None,
            reason: Some(grund),
        }),
        Sendung::Abgelehnt { grund, protokoll } => {
            let uebermittlung = begin(ctx, &job, Some(protokoll.clone())).await?;
            sqlx::query(
                "insert into uebermittlung_ergebnis (mandant_id, uebermittlung_id, ergebnis, grund, protokoll, actor, erfasst_am)
                 values ($1, $2, 'abgelehnt', $3, $4, $5, $6)",
            )
            .bind(ctx.target.id())
            .bind(uebermittlung)
            .bind(&grund)
            .bind(protokoll)
            .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
            event(ctx, &job, uebermittlung, "abgelehnt", None);
            Ok(Done {
                id: uebermittlung,
                state: "abgelehnt",
                transferticket: None,
                reason: Some(grund),
            })
        }
        Sendung::Unklar { grund, .. } => Ok(Done {
            id,
            state: "unknown",
            transferticket: None,
            reason: Some(grund),
        }),
        Sendung::Begonnen { .. } => Err(internal("an electronic way that waits for a person")),
    }
}

struct Sending {
    pool: sqlx::PgPool,
    clock: Arc<dyn decuma_core::Clock>,
    /// Of a live transmission.
    journal: Option<Journal>,
    mandant: MandantId,
    id: Uuid,
    lock: String,
    started_at: DateTime<Utc>,
    job: Job,
    certificate: Certificate,
    weg: Arc<dyn Uebermittlungsweg>,
}

impl Sending {
    /// Sends and records. Whatever fails before `senden` is recorded as rejected: nothing left. The
    /// connection holds the locks of the attempt and of the certificate until it is closed.
    async fn run(self, mut connection: PgConnection) -> Result<(Job, Sendung), Error> {
        let sendung = match self.hold(&mut connection).await {
            Ok(()) => {
                let j = &self.job;
                let sendung = self
                    .weg
                    .senden(Auftrag {
                        stand: &j.stand,
                        eingabeblatt: &j.eingabeblatt,
                        datensatz: Some(&j.datensatz),
                        zertifikat: Some(&self.certificate),
                    })
                    .await;
                self.note(&sendung);
                sendung
            }
            Err(grund) => Sendung::Abgelehnt {
                grund: grund.into(),
                protokoll: json!({ "way": "eric", "sent": false }),
            },
        };
        let recorded = self.record(&sendung).await;
        let _ = connection.close().await;
        recorded?;
        Ok((self.job, sendung))
    }

    /// The lock that serialises this certificate, also where two Mandanten hold the same one; after the
    /// wait nothing else of this Meldung may have arrived; then the entry of the journal.
    async fn hold(&self, c: &mut PgConnection) -> Result<(), &'static str> {
        sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(&self.lock)
            .execute(&mut *c)
            .await
            .map_err(|_| "the certificate is in use; nothing was sent")?;
        let (resolved, other): (bool, bool) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select exists(select 1 from eric_attempt_resolution where attempt_id = $1),
                    exists(select 1 from uebermittelt t where t.meldung = $2 and t.version = $3)
                 or exists(select 1 from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id
                             left join eric_attempt_resolution z on z.attempt_id = a.id
                            where a.meldung = $2 and a.id <> $1 and a.mode = 'live' and {STATE} in ('unknown', 'accepted', 'arrived')
                              and not exists(select 1 from uebermittelt t where t.meldung = a.meldung and t.version = a.version))"
        )))
        .bind(self.id)
        .bind(&self.job.meldung)
        .bind(self.job.version)
        .fetch_one(&mut *c)
        .await
        .map_err(|_| "no connection to the database; nothing was sent")?;
        if resolved {
            return Err("a person resolved this attempt already; nothing was sent");
        }
        if other {
            return Err("another transmission of this Meldung may have arrived; nothing was sent");
        }
        let Some(journal) = &self.journal else { return Ok(()) };
        let j = &self.job;
        let entry = json!({ "meldungsart": j.meldungsart, "meldung": j.meldung, "von": j.von, "bis": j.bis,
            "version": j.version, "freigabe_id": j.freigabe_id, "hash": hex::encode(&j.hash),
            "dataset_sha256": hex::encode(Sha256::digest(j.datensatz.xml.as_bytes())), "started_at": self.started_at });
        journal
            .write(
                &self.mandant.to_string(),
                &entry_name(self.id, j.meldungsart, j.von, j.bis),
                &entry,
            )
            .map_err(|_| "the journal of transmissions is not writable; nothing was sent")
    }

    /// The answer in the journal, before the database: so a Transferticket survives a lost row.
    fn note(&self, sendung: &Sendung) {
        let Some(journal) = &self.journal else { return };
        let (outcome, ticket) = match sendung {
            Sendung::Angenommen { transferticket, .. } => ("accepted", Some(transferticket)),
            Sendung::Abgelehnt { .. } => ("rejected", None),
            _ => ("unknown", None),
        };
        let v = json!({ "outcome": outcome, "transferticket": ticket, "at": self.clock.now() });
        let name = format!("{}.result", self.id);
        if journal.add(&self.mandant.to_string(), &name, &v).is_err() {
            tracing::error!(attempt = %self.id, "result of a transmission not written to the journal");
        }
    }

    /// Writes the result, each try on a fresh connection; a lost one leaves the attempt unknown, until
    /// the next Command finds it in the journal.
    async fn record(&self, sendung: &Sendung) -> Result<(), Error> {
        for wait in [0, 1, 2, 5, 10, 20] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            match tokio::time::timeout(Duration::from_secs(10), self.write(sendung)).await {
                Ok(Ok(())) => return Ok(()),
                _ => tracing::warn!(attempt = %self.id, "result of a transmission not written yet"),
            }
        }
        tracing::error!(attempt = %self.id, "result of a transmission not written to the database; the attempt stays unknown");
        Err(internal("the result of a transmission was not written"))
    }

    async fn write(&self, sendung: &Sendung) -> Result<(), sqlx::Error> {
        let (outcome, ticket, reason, protocol, file) = match sendung {
            Sendung::Angenommen {
                transferticket,
                protokoll,
                datei,
            } => ("accepted", Some(transferticket), None, protokoll, datei.as_ref()),
            Sendung::Abgelehnt { grund, protokoll } => ("rejected", None, Some(grund), protokoll, None),
            Sendung::Unklar { grund, protokoll } => ("unknown", None, Some(grund), protokoll, None),
            Sendung::Begonnen { protokoll } => ("rejected", None, None, protokoll, None),
        };
        let mut c = connection(&self.pool, self.mandant).await?;
        sqlx::query(
            "insert into eric_attempt_result (mandant_id, attempt_id, outcome, transferticket, reason, protocol, protocol_file, at)
             values ($1, $2, $3, $4, $5, $6, $7, $8) on conflict (attempt_id) do nothing",
        )
        .bind(self.mandant.0)
        .bind(self.id)
        .bind(outcome)
        .bind(ticket)
        .bind(reason)
        .bind(protocol)
        .bind(file)
        .bind(self.clock.now())
        .execute(&mut c)
        .await?;
        commit(c).await
    }
}

fn event(ctx: &mut Ctx, j: &Job, id: Uuid, ergebnis: &str, ticket: Option<&str>) {
    ctx.emit(
        "transmission.result",
        json!({ "meldung": j.meldung, "version": j.version, "uebermittlung_id": id, "ergebnis": ergebnis, "transferticket": ticket }),
    );
}

async fn begin(ctx: &mut Ctx, j: &Job, protokoll: Option<Value>) -> Result<Uuid, Error> {
    angaben::uebermittlung_beginnen(
        ctx,
        angaben::Beginn {
            meldung: &j.meldung,
            meldungsart: j.meldungsart,
            von: j.von,
            bis: j.bis,
            version: j.version,
            freigabe_id: Some(j.freigabe_id),
            weg: "eric",
            hash: &j.hash,
            stand: &j.stand,
            stammdaten: &j.stammdaten,
            protokoll,
        },
    )
    .await
}

/// Records the filing: the version is transmitted, its Freigabe used up, the period festgeschrieben.
async fn file(
    ctx: &mut Ctx,
    j: &Job,
    ticket: &str,
    protokoll: Option<Value>,
    datei: Option<Vec<u8>>,
    day: NaiveDate,
) -> Result<Done, Error> {
    let id = begin(ctx, j, protokoll.clone()).await?;
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into uebermittlung_ergebnis (mandant_id, uebermittlung_id, ergebnis, transferticket, uebermittelt_am, protokoll,
           protokoll_datei, actor, erfasst_am) values ($1, $2, 'angenommen', $3, $4, $5, $6, $7, $8)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(ticket)
    .bind(day)
    .bind(protokoll)
    .bind(datei)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    sqlx::query("insert into uebermittelt (mandant_id, meldung, version, uebermittlung_id) values ($1, $2, $3, $4)")
        .bind(ctx.target.id())
        .bind(&j.meldung)
        .bind(j.version)
        .bind(id)
        .execute(ctx.db())
        .await
        .map_err(|e| match &e {
            sqlx::Error::Database(d) if d.is_unique_violation() => conflict(
                "this version of the Meldung is already recorded as transmitted",
                "Diese Version der Meldung ist schon als übermittelt vermerkt.",
                "Look at the Meldung again.",
                "Meldung neu ansehen",
            ),
            _ => Error::from(e),
        })?;
    event(ctx, j, id, "angenommen", Some(ticket));
    Ok(Done {
        id,
        state: "angenommen",
        transferticket: Some(ticket.to_string()),
        reason: None,
    })
}

// ---------- attempts and their resolution ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttemptsPayload {
    pub meldung: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Attempt {
    pub attempt_id: Uuid,
    /// The Freigabe it carried out.
    pub release_id: Uuid,
    /// test or live.
    pub mode: String,
    /// accepted, rejected, unknown, arrived or not_arrived.
    pub outcome: String,
    /// Of an unknown one: what the official library named before it failed; compare it in Mein ELSTER.
    pub transferticket: Option<String>,
    /// Accepted, but another transmission is recorded for its version: filed twice.
    pub extra: bool,
    pub reason: Option<String>,
    pub started_at: DateTime<Utc>,
    pub dataset_sha256: String,
    /// Only the journal of the installation knows it (the database was restored from before it):
    /// unknown until a person records what Mein ELSTER shows (filing.resolve_attempt), the oldest first.
    pub from_journal: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AttemptList {
    pub attempts: Vec<Attempt>,
}

pub struct Attempts;

impl Command for Attempts {
    const NAME: &'static str = "filing.attempts";
    const DESCRIPTION: &'static str = "The transmissions of a Meldung with the own ELSTER certificate, oldest first: test or live, the outcome, the Transferticket and the hash of the data set.";
    const KIND: Kind = Kind::Query;
    const FLAG: Option<&'static str> = Some(FLAG);
    type Payload = AttemptsPayload;
    type Output = AttemptList;
    async fn handle(p: AttemptsPayload, ctx: &mut Ctx) -> Result<AttemptList, Error> {
        let mut all = Vec::new();
        for art in ARTEN {
            all.extend(attempts(ctx, art).await?);
        }
        let mut attempts: Vec<Attempt> = all
            .into_iter()
            .filter(|a| a.is(&p.meldung))
            .map(|a| Attempt {
                from_journal: false,
                extra: a.extra(),
                attempt_id: a.id,
                release_id: a.freigabe_id,
                mode: a.mode,
                outcome: a.outcome,
                transferticket: a.transferticket,
                reason: a.reason,
                started_at: a.started_at,
                dataset_sha256: hex::encode(a.dataset),
            })
            .collect();
        let missing = missing(ctx).await?.entries.into_iter().filter(|e| e.is(&p.meldung));
        attempts.extend(missing.map(|e| Attempt {
            attempt_id: e.id,
            release_id: e.freigabe_id,
            mode: Mode::Live.as_str().into(),
            outcome: "unknown".into(),
            transferticket: e.ticket,
            extra: false,
            reason: None,
            started_at: e.started_at,
            dataset_sha256: e.dataset,
            from_journal: true,
        }));
        attempts.sort_by_key(|a| a.started_at);
        Ok(AttemptList { attempts })
    }
}

/// The Meldungsarten of the way, also the Einkommensteuererklärung of decuma-privat.
const ARTEN: [&str; 3] = [crate::MELDUNGSART, crate::zm::MELDUNGSART, "einkommensteuer"];

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvePayload {
    pub meldung: String,
    pub attempt_id: Uuid,
    /// Whether Mein ELSTER shows the transmission.
    pub arrived: bool,
    /// Its Transferticket, when it arrived.
    #[serde(default)]
    pub transferticket: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Resolved {
    pub attempt_id: Uuid,
    /// arrived or not_arrived.
    pub outcome: String,
}

/// While it runs its task holds the lock. A lost connection or a server that died frees it, and a worker
/// in a wrapper may live on: longer than any of them (30 s for the certificate, 95 s until a worker may
/// begin, its own end after 140 s).
async fn not_running(ctx: &mut Ctx, attempt: Uuid, started_at: DateTime<Utc>) -> Result<(), Error> {
    if ended(ctx, attempt).await? && ctx.now - started_at >= chrono::Duration::minutes(10) {
        return Ok(());
    }
    Err(conflict(
        "this transmission may still be running",
        "Diese Übermittlung läuft vielleicht noch.",
        "Try again ten minutes after it started.",
        "zehn Minuten nach dem Start erneut versuchen",
    ))
}

fn found_ticket(p: &ResolvePayload) -> Result<Option<String>, Error> {
    match (p.arrived, &p.transferticket) {
        (true, t) => Ok(Some(angaben::transferticket(t.as_deref().unwrap_or_default())?)),
        (false, None) => Ok(None),
        (false, Some(_)) => Err(validation(
            "a transmission that did not arrive has no Transferticket",
            "Eine nicht angekommene Übermittlung hat kein Transferticket.",
        )),
    }
}

/// A transmission only the journal knows: the oldest of its period first; an arrived one is recorded
/// from its stored Freigabe, or, where the backup does not hold that either, by its values
/// (filing.record_external).
async fn resolve_entry(ctx: &mut Ctx, p: ResolvePayload, e: Entry) -> Result<Resolved, Error> {
    not_running(ctx, e.id, e.started_at).await?;
    let ticket = found_ticket(&p)?;
    let all = missing(ctx).await?;
    if all.damaged.iter().any(|d| d.concerns(&e.art, e.von, e.bis)) {
        return Err(journal_unreadable());
    }
    if let Some(older) = all
        .entries
        .iter()
        .find(|o| o.concerns(&e.art, &e.meldung, e.von, e.bis))
        && older.id != e.id
    {
        return Err(not_known_here(ctx, older));
    }
    if e.outcome.as_deref() == Some("accepted") && ticket != e.ticket {
        return Err(conflict(
            format!(
                "ELSTER accepted this transmission (Transferticket {})",
                e.ticket.as_deref().unwrap_or("?")
            ),
            format!(
                "ELSTER hat diese Übermittlung angenommen (Transferticket {}).",
                e.ticket.as_deref().unwrap_or("?")
            ),
            "Record that it arrived, with this Transferticket.",
            "Mit diesem Transferticket als angekommen eintragen",
        ));
    }
    let art = ARTEN
        .into_iter()
        .find(|a| *a == e.art)
        .ok_or_else(|| internal("a journal entry of another kind"))?;
    let filed: bool =
        sqlx::query_scalar("select exists(select 1 from uebermittelt where meldung = $1 and version = $2)")
            .bind(&e.meldung)
            .bind(e.version)
            .fetch_one(ctx.db())
            .await?;
    if let Some(t) = ticket.as_ref().filter(|_| !filed) {
        let released: bool = sqlx::query_scalar(
            "select exists(select 1 from meldung_freigabe where id = $1 and meldung = $2 and version = $3 and hash = $4)",
        )
        .bind(e.freigabe_id)
        .bind(&e.meldung)
        .bind(e.version)
        .bind(&e.hash)
        .fetch_one(ctx.db())
        .await?;
        if !released {
            return Err(conflict(
                "the Freigabe of this transmission is not in this database either",
                "Auch die Freigabe dieser Übermittlung fehlt in diesem Datenbestand.",
                "Record it with its values and Transferticket as Mein ELSTER shows them (filing.record_external, zusammenfassende_meldung.record_external).",
                "Mit den Werten und dem Transferticket aus Mein ELSTER als extern abgegeben erfassen",
            ));
        }
        let a = Last {
            id: e.id,
            meldung: e.meldung.clone(),
            freigabe_id: e.freigabe_id,
            von: e.von,
            bis: e.bis,
            version: e.version,
            hash: e.hash.clone(),
            mode: Mode::Live.as_str().into(),
            outcome: "arrived".into(),
            transferticket: ticket.clone(),
            started_at: e.started_at,
            reason: None,
            dataset: vec![],
            filed: false,
            recorded: false,
        };
        file_stored(ctx, art, &a, t).await?;
    }
    let outcome = if p.arrived { "arrived" } else { "not_arrived" };
    sqlx::query(
        "insert into eric_journal_resolution (mandant_id, attempt_id, meldung, meldungsart, von, bis, version, started_at, outcome,
           transferticket, actor, at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(ctx.target.id())
    .bind(e.id)
    .bind(&e.meldung)
    .bind(art)
    .bind(e.von)
    .bind(e.bis)
    .bind(e.version)
    .bind(e.started_at)
    .bind(outcome)
    .bind(&ticket)
    .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(Resolved {
        attempt_id: e.id,
        outcome: outcome.into(),
    })
}

pub struct ResolveAttempt;

impl Command for ResolveAttempt {
    const NAME: &'static str = "filing.resolve_attempt";
    const DESCRIPTION: &'static str = "Records what a person found out in Mein ELSTER about a transmission whose outcome is unknown: it arrived (with its Transferticket: the Meldung is transmitted), or it did not (it can be sent again). A person only.";
    const FLAG: Option<&'static str> = Some(FLAG);
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const RUN_BY: RunBy = RunBy::Person;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "Only a person can look it up in Mein ELSTER; a wrong answer files twice or not at all.",
        "Nur ein Mensch kann in Mein ELSTER nachsehen; eine falsche Antwort gibt doppelt oder gar nicht ab.",
    ));
    type Payload = ResolvePayload;
    type Output = Resolved;
    async fn handle(p: ResolvePayload, ctx: &mut Ctx) -> Result<Resolved, Error> {
        account(ctx)?;
        let mut found = None;
        for art in ARTEN {
            adopt(ctx, art).await?;
            let a = attempts(ctx, art).await?.into_iter().find(|a| a.id == p.attempt_id);
            found = found.or(a.filter(|a| a.is(&p.meldung)).map(|a| (art, a)));
        }
        let Some((art, a)) = found else {
            let entry = missing(ctx).await?.entries.into_iter().find(|e| e.id == p.attempt_id);
            return match entry.filter(|e| e.is(&p.meldung)) {
                Some(e) => resolve_entry(ctx, p, e).await,
                None => Err(Error::new(Code::NotFound, "no such transmission of this Meldung")
                    .de("Diese Übermittlung gibt es nicht.")),
            };
        };
        if a.outcome != "unknown" {
            return Err(conflict(
                "the outcome of this transmission is known",
                "Das Ergebnis dieser Übermittlung steht fest.",
                "Nothing to do.",
                "nichts zu tun",
            ));
        }
        // Its answer is in the journal and cannot be read: perhaps accepted.
        if missing(ctx).await?.damaged.iter().any(|d| d.id == a.id) {
            return Err(journal_unreadable());
        }
        not_running(ctx, a.id, a.started_at).await?;
        let ticket = found_ticket(&p)?;
        let outcome = if p.arrived { "arrived" } else { "not_arrived" };
        sqlx::query(
            "insert into eric_attempt_resolution (mandant_id, attempt_id, outcome, transferticket, actor, at) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(p.attempt_id)
        .bind(outcome)
        .bind(&ticket)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        // The state it was sent with is recorded, also when a value changed since.
        if let Some(t) = ticket.filter(|_| a.mode == "live" && !a.filed) {
            file_stored(ctx, art, &a, &t).await?;
        }
        Ok(Resolved {
            attempt_id: p.attempt_id,
            outcome: outcome.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_day_and_release() {
        let mut p12 = vec![0x30, 0x82, 0x01, 0x00];
        p12.extend([0u8; 256]);
        assert!(pkcs12_shape(&p12));
        p12.push(0);
        assert!(!pkcs12_shape(&p12) && !pkcs12_shape(b"") && !pkcs12_shape(b"-----BEGIN"));
        assert_eq!(
            received("<e:EingangsDatum>20260401000312</e:EingangsDatum>"),
            NaiveDate::from_ymd_opt(2026, 4, 1)
        );
        assert!(received("<EingangsDatum>heute</EingangsDatum>").is_none() && received("").is_none());
        assert!(new_enough("45.2.6.0") && !new_enough("44.3.6.0") && !new_enough("?"));
    }

    /// A PIN of the wrong type is refused without quoting it.
    #[test]
    fn a_secret_is_never_quoted() {
        for v in [json!(48151623), json!(["48151623"]), json!({ "a": "48151623" })] {
            let e = serde_json::from_value::<Secret>(v).err().unwrap().to_string();
            assert!(!e.contains("48151623"), "{e}");
        }
    }
}
