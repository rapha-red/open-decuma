//! The layer above the way `eric` (ADR 0055): the Mandant's certificate (write-only), the attempt
//! committed before sending and its result after, the outcome classes, and the resolution of an
//! unknown one by a person.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind, RunBy, chain::Leer, tresor};
use decuma_core::{MandantId, Uuid};
use decuma_ports::eric::{Certificate, DataSet, Installed, MIN_RELEASE, Mode, Outcome, Request};
use decuma_ports::{Auftrag, Sendung, Uebermittlungsweg};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, Row as _};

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

async fn certificate(ctx: &mut Ctx) -> Result<Option<(Uuid, Vec<u8>, DateTime<Utc>)>, Error> {
    Ok(
        sqlx::query_as("select id, fingerprint, stored_at from elster_certificate")
            .fetch_optional(ctx.db())
            .await?,
    )
}

async fn forget(ctx: &mut Ctx, id: Uuid) -> Result<(), Error> {
    for art in [PKCS12, PIN] {
        tresor::loeschen(ctx.db(), art, id).await?;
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
        tresor::pruefen(ctx)?;
        let Some(notice_url) = ctx.services.get::<Installed>()?.worker.notice_url() else {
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
        if let Some((alt, ..)) = certificate(ctx).await? {
            forget(ctx, alt).await?;
        }
        let id = Uuid::new_v4();
        let fingerprint = Sha256::digest(&bytes).to_vec();
        let content = base64::engine::general_purpose::STANDARD.encode(&bytes);
        tresor::speichern(ctx, PKCS12, id, &content).await?;
        tresor::speichern(ctx, PIN, id, &p.pin.0).await?;
        sqlx::query(
            "insert into elster_certificate (mandant_id, id, fingerprint, notice_url, actor, stored_at) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&fingerprint)
        .bind(notice_url)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(CertificateInfo {
            certificate_id: id,
            fingerprint: short(&fingerprint),
            stored_at: ctx.now,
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
        let (id, ..) = certificate(ctx).await?.ok_or_else(no_certificate)?;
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

// ---------- status ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Duty {
    /// privacy_notice, privacy_notice_acknowledged, minimum_release or log_information.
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
            Some((id, f, stored_at)) => {
                let (uses, last_used_at): (i64, Option<DateTime<Utc>>) =
                    sqlx::query_as("select count(*), max(started_at) from eric_attempt where certificate_id = $1")
                        .bind(id)
                        .fetch_one(ctx.db())
                        .await?;
                Some(CertificateInfo {
                    certificate_id: id,
                    fingerprint: short(&f),
                    stored_at,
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
    freigabe_id: Uuid,
    meldungsart: String,
    version: i32,
    hash: Vec<u8>,
    mode: String,
    /// accepted, rejected, unknown, arrived or not_arrived.
    outcome: String,
    transferticket: Option<String>,
    protocol: Option<Value>,
    file: Option<Vec<u8>>,
    /// Its version is recorded as transmitted.
    filed: bool,
}

/// What the ELSTER server accepted stays accepted, whatever a person recorded meanwhile.
const STATE: &str =
    "case when r.outcome = 'accepted' then 'accepted' else coalesce(z.outcome, r.outcome, 'unknown') end";

async fn attempts(ctx: &mut Ctx, meldung: &str) -> Result<Vec<Last>, Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "select a.id, a.freigabe_id, a.meldungsart, a.version, a.hash, a.mode, {STATE} as outcome,
                coalesce(r.transferticket, z.transferticket) as transferticket, r.protocol, r.protocol_file,
                exists(select 1 from uebermittelt t where t.meldung = a.meldung and t.version = a.version) as filed
           from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id
           left join eric_attempt_resolution z on z.attempt_id = a.id
          where a.meldung = $1 order by a.attempt_no"
    )))
    .bind(meldung)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Last {
                id: r.try_get("id")?,
                freigabe_id: r.try_get("freigabe_id")?,
                meldungsart: r.try_get("meldungsart")?,
                version: r.try_get("version")?,
                hash: r.try_get("hash")?,
                mode: r.try_get("mode")?,
                outcome: r.try_get("outcome")?,
                transferticket: r.try_get("transferticket")?,
                protocol: r.try_get("protocol")?,
                file: r.try_get("protocol_file")?,
                filed: r.try_get("filed")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Error::from)
}

/// The live attempt of this Meldung that stands in the way of any other: it may have arrived, or it
/// arrived and its version is not recorded. Whatever its Freigabe and the values now.
fn open_attempt(all: Vec<Last>) -> Option<Last> {
    all.into_iter()
        .find(|a| a.mode == "live" && !a.filed && matches!(a.outcome.as_str(), "unknown" | "accepted" | "arrived"))
}

fn unknown(a: &Last) -> Error {
    conflict(
        format!(
            "it is not known whether an earlier transmission of this Meldung arrived (attempt {})",
            a.id
        ),
        "Es ist nicht bekannt, ob eine frühere Übermittlung dieser Meldung angekommen ist.",
        "Look in Mein ELSTER whether it arrived and record it (filing.resolve_attempt); nothing is sent again before.",
        "In Mein ELSTER nachsehen, ob sie angekommen ist, und das Ergebnis eintragen; vorher wird nichts erneut gesendet",
    )
}

/// First step of transmitting on any way: an accepted attempt whose Command did not get to record it
/// is recorded now, with the state that was sent, and nothing else is sent; an unknown one refuses.
pub async fn settle(ctx: &mut Ctx, meldung: &str) -> Result<Option<Done>, Error> {
    let Some(a) = open_attempt(attempts(ctx, meldung).await?) else {
        return Ok(None);
    };
    if a.outcome == "unknown" {
        return Err(unknown(&a));
    }
    let ticket = a
        .transferticket
        .clone()
        .ok_or_else(|| internal("an accepted attempt without Transferticket"))?;
    let job = stored(ctx, meldung, a.freigabe_id, &a.meldungsart, a.version, a.hash).await?;
    file(ctx, &job, &ticket, a.protocol, a.file).await.map(Some)
}

/// The same question before a person records a filing by hand or elsewhere.
pub async fn nothing_open(ctx: &mut Ctx, meldung: &str) -> Result<(), Error> {
    match open_attempt(attempts(ctx, meldung).await?) {
        None => Ok(()),
        Some(a) if a.outcome == "unknown" => Err(unknown(&a)),
        Some(a) => Err(conflict(
            format!(
                "ELSTER accepted an earlier transmission of this Meldung (Transferticket {})",
                a.transferticket.unwrap_or_default()
            ),
            "ELSTER hat eine frühere Übermittlung dieser Meldung angenommen.",
            "Record it first: transmit the Meldung (filing.transmit, zusammenfassende_meldung.transmit); nothing is sent again.",
            "Meldung noch einmal übermitteln: Es wird nur das Ergebnis übernommen, nichts erneut gesendet",
        )),
    }
}

/// The transmission as it was released, from the stored Freigabe.
async fn stored(
    ctx: &mut Ctx,
    meldung: &str,
    freigabe_id: Uuid,
    art: &str,
    version: i32,
    hash: Vec<u8>,
) -> Result<Job, Error> {
    let (stand, stammdaten): (Value, Value) =
        sqlx::query_as("select stand, stammdaten from meldung_freigabe where id = $1")
            .bind(freigabe_id)
            .fetch_one(ctx.db())
            .await?;
    let meldungsart = [crate::MELDUNGSART, crate::zm::MELDUNGSART]
        .into_iter()
        .find(|m| *m == art)
        .ok_or_else(|| internal("meldungsart"))?;
    let (von, bis) = period_of(&stand)?;
    Ok(Job {
        meldung: meldung.into(),
        meldungsart,
        von,
        bis,
        version,
        freigabe_id,
        released_by: Value::Null,
        hash,
        stand,
        stammdaten,
        eingabeblatt: Value::Null,
        datensatz: DataSet {
            datenart: String::new(),
            xml: String::new(),
        },
        not_filed_by_hand: false,
    })
}

/// A way that sends itself; call [`settle`] first. The intent is committed here, in a transaction of
/// its own while the lock of the Mandant is held, before anything that outlives this Command starts;
/// the result is committed by the task that sends. So neither a caller who hangs up, nor a crash, nor
/// a failing Command loses it, and no second Command finds the Meldung untouched.
pub async fn transmit(ctx: &mut Ctx, weg: Arc<dyn Uebermittlungsweg>, job: Job) -> Result<Done, Error> {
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
    let earlier = attempts(ctx, &job.meldung).await?;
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
    let by_hand: bool = sqlx::query_scalar(
        "select exists(select 1 from uebermittlung u left join uebermittlung_ergebnis e on e.uebermittlung_id = u.id
          where u.meldung = $1 and u.version = $2 and u.weg = 'von_hand' and e.uebermittlung_id is null)",
    )
    .bind(&job.meldung)
    .bind(job.version)
    .fetch_one(ctx.db())
    .await?;
    if by_hand && !(job.not_filed_by_hand && person) {
        return Err(conflict(
            "the input sheet of this Meldung was opened and may have been filed by hand",
            "Das Eingabeblatt dieser Meldung wurde geöffnet; vielleicht ist sie schon von Hand abgegeben.",
            "A person confirms that it was not filed by hand (not_filed_by_hand: true), or enters its Transferticket.",
            "Bestätige, dass du sie nicht von Hand abgegeben hast, oder trag das Transferticket ein",
        ));
    }
    let installed = ctx.services.get::<Installed>()?;
    if mode == Mode::Live && !release(&installed.worker).await.as_deref().is_some_and(new_enough) {
        return Err(conflict(
            "the official library is missing or older than the minimum release",
            "Die amtliche Bibliothek fehlt oder ist älter als die Mindestversion.",
            "Ask the operator of the installation to update it.",
            "Bitte den Betreiber der Installation, sie zu aktualisieren.",
        ));
    }
    let (certificate_id, fingerprint, _) = certificate(ctx).await?.ok_or_else(no_certificate)?;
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
        pkcs12: tresor::lesen_ctx(ctx, PKCS12, certificate_id)
            .await?
            .ok_or_else(no_certificate)?,
        pin: tresor::lesen_ctx(ctx, PIN, certificate_id)
            .await?
            .ok_or_else(no_certificate)?,
    };
    // The slot before the intent: who gets none recorded nothing.
    let slot = tokio::time::timeout(Duration::from_secs(5), installed.slots.clone().acquire_owned())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            conflict(
                "too many transmissions at once; nothing was sent",
                "Gerade laufen zu viele Übermittlungen; es wurde nichts gesendet.",
                "Try again in a minute.",
                "in einer Minute erneut versuchen",
            )
        })?;
    let mandant = MandantId(ctx.target.id());
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    let mut intent = decuma_commands::begin(&ctx.pool, ctx.target).await?;
    sqlx::query(
        "insert into eric_attempt (mandant_id, id, meldung, meldungsart, version, freigabe_id, hash, mode, attempt_no, dataset_sha256,
           certificate_id, actor, started_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(mandant.0)
    .bind(id)
    .bind(&job.meldung)
    .bind(job.meldungsart)
    .bind(job.version)
    .bind(job.freigabe_id)
    .bind(&job.hash)
    .bind(mode.as_str())
    .bind(earlier.len() as i32 + 1)
    .bind(Sha256::digest(job.datensatz.xml.as_bytes()).to_vec())
    .bind(certificate_id)
    .bind(&actor)
    .bind(ctx.now)
    .execute(&mut *intent)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => conflict(
            "another transmission of this Meldung has just begun; nothing was sent",
            "Eine andere Übermittlung dieser Meldung hat gerade begonnen; es wurde nichts gesendet.",
            "Look at the Meldung again.",
            "Meldung neu ansehen",
        ),
        _ => Error::from(e),
    })?;
    intent.commit().await?;
    // Its own task: a caller who hangs up does not stop a transmission half way.
    let sending = Sending {
        pool: ctx.pool.clone(),
        mandant,
        id,
        lock: format!("elster_certificate:{}", hex::encode(&fingerprint)),
        now: ctx.now,
        job,
        certificate,
        weg,
    };
    let (job, sendung) = tokio::spawn(async move {
        let _slot = slot;
        sending.run().await
    })
    .await
    .map_err(internal)??;
    match sendung {
        Sendung::Angenommen {
            transferticket,
            protokoll,
            datei,
        } if mode == Mode::Live => file(ctx, &job, &transferticket, Some(protokoll), datei).await,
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
    mandant: MandantId,
    id: Uuid,
    lock: String,
    now: DateTime<Utc>,
    job: Job,
    certificate: Certificate,
    weg: Arc<dyn Uebermittlungsweg>,
}

impl Sending {
    /// Sends and records. Whatever fails before `senden` is recorded as rejected: nothing left.
    async fn run(self) -> Result<(Job, Sendung), Error> {
        let sendung = match self.hold().await {
            // The connection holds the certificate's lock until it is closed below.
            Ok(lock) => {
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
                let recorded = self.record(&sendung).await;
                let _ = lock.close().await;
                recorded?;
                sendung
            }
            Err(grund) => {
                let sendung = Sendung::Abgelehnt {
                    grund: grund.into(),
                    protokoll: json!({ "way": "eric", "sent": false }),
                };
                self.record(&sendung).await?;
                sendung
            }
        };
        Ok((self.job, sendung))
    }

    /// A connection of its own, outside the pool, with the lock that serialises this certificate, also
    /// where two Mandanten hold the same one.
    async fn hold(&self) -> Result<PgConnection, &'static str> {
        let options = self.pool.connect_options();
        let mut c = PgConnection::connect_with(&options)
            .await
            .map_err(|_| "no connection to the database; nothing was sent")?;
        let locked = async {
            sqlx::query("select set_config('lock_timeout', '30s', false), set_config('decuma.mandant_id', $1, false)")
                .bind(self.mandant.to_string())
                .execute(&mut c)
                .await?;
            sqlx::query("select pg_advisory_lock(hashtextextended($1, 0))")
                .bind(&self.lock)
                .execute(&mut c)
                .await?;
            sqlx::query_scalar::<_, bool>("select exists(select 1 from eric_attempt_resolution where attempt_id = $1)")
                .bind(self.id)
                .fetch_one(&mut c)
                .await
        }
        .await;
        match locked {
            Ok(false) => Ok(c),
            Ok(true) => Err("a person resolved this attempt already; nothing was sent"),
            Err(_) => Err("the certificate is in use; nothing was sent"),
        }
    }

    /// Writes the result, each try on a fresh connection; a lost one leaves the attempt unknown.
    async fn record(&self, sendung: &Sendung) -> Result<(), Error> {
        for wait in [0, 1, 2, 5, 10, 20] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            match self.write(sendung).await {
                Ok(()) => return Ok(()),
                Err(_) => tracing::warn!(attempt = %self.id, "result of a transmission not written yet"),
            }
        }
        tracing::error!(attempt = %self.id, "result of a transmission not written; the attempt stays unknown");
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
        let mut c = PgConnection::connect_with(&self.pool.connect_options()).await?;
        sqlx::query("select set_config('decuma.mandant_id', $1, false)")
            .bind(self.mandant.to_string())
            .execute(&mut c)
            .await?;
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
        .bind(self.now)
        .execute(&mut c)
        .await?;
        c.close().await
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
) -> Result<Done, Error> {
    let id = begin(ctx, j, protokoll.clone()).await?;
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    let heute = ctx.heute();
    sqlx::query(
        "insert into uebermittlung_ergebnis (mandant_id, uebermittlung_id, ergebnis, transferticket, uebermittelt_am, protokoll,
           protokoll_datei, actor, erfasst_am) values ($1, $2, 'angenommen', $3, $4, $5, $6, $7, $8)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(ticket)
    .bind(heute)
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
    /// test or live.
    pub mode: String,
    /// accepted, rejected, unknown, arrived or not_arrived.
    pub outcome: String,
    pub transferticket: Option<String>,
    pub reason: Option<String>,
    pub started_at: DateTime<Utc>,
    pub dataset_sha256: String,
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
        type Row = (
            Uuid,
            String,
            String,
            Option<String>,
            Option<String>,
            DateTime<Utc>,
            Vec<u8>,
        );
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select a.id, a.mode, {STATE}, coalesce(r.transferticket, z.transferticket), r.reason, a.started_at, a.dataset_sha256
               from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id
               left join eric_attempt_resolution z on z.attempt_id = a.id
              where a.meldung = $1 order by a.attempt_no"
        )))
        .bind(&p.meldung)
        .fetch_all(ctx.db())
        .await?;
        Ok(AttemptList {
            attempts: rows
                .into_iter()
                .map(|r| Attempt {
                    attempt_id: r.0,
                    mode: r.1,
                    outcome: r.2,
                    transferticket: r.3,
                    reason: r.4,
                    started_at: r.5,
                    dataset_sha256: hex::encode(r.6),
                })
                .collect(),
        })
    }
}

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
        let row: Option<(DateTime<Utc>, bool)> = sqlx::query_as(
            "select a.started_at, r.attempt_id is not null from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id
              where a.id = $1 and a.meldung = $2",
        )
        .bind(p.attempt_id)
        .bind(&p.meldung)
        .fetch_optional(ctx.db())
        .await?;
        let Some((started, answered)) = row else {
            return Err(Error::new(Code::NotFound, "no such transmission of this Meldung")
                .de("Diese Übermittlung gibt es nicht."));
        };
        let all = attempts(ctx, &p.meldung).await?;
        let a = all
            .into_iter()
            .find(|a| a.id == p.attempt_id)
            .ok_or_else(|| internal("attempt"))?;
        if a.outcome != "unknown" {
            return Err(conflict(
                "the outcome of this transmission is known",
                "Das Ergebnis dieser Übermittlung steht fest.",
                "Nothing to do.",
                "nichts zu tun",
            ));
        }
        // Longer than any transmission waits and runs together.
        if !answered && ctx.now - started < chrono::Duration::minutes(10) {
            return Err(conflict(
                "this transmission may still be running",
                "Diese Übermittlung läuft vielleicht noch.",
                "Try again ten minutes after it started.",
                "zehn Minuten nach dem Start erneut versuchen",
            ));
        }
        let ticket = match (p.arrived, &p.transferticket) {
            (true, t) => Some(angaben::transferticket(t.as_deref().unwrap_or_default())?),
            (false, None) => None,
            (false, Some(_)) => {
                return Err(validation(
                    "a transmission that did not arrive has no Transferticket",
                    "Eine nicht angekommene Übermittlung hat kein Transferticket.",
                ));
            }
        };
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
            let job = stored(ctx, &p.meldung, a.freigabe_id, &a.meldungsart, a.version, a.hash).await?;
            file(ctx, &job, &t, None, None).await?;
        }
        Ok(Resolved {
            attempt_id: p.attempt_id,
            outcome: outcome.into(),
        })
    }
}

/// First and last day of the `zeitraum` of a Meldungsstand.
fn period_of(stand: &Value) -> Result<(NaiveDate, NaiveDate), Error> {
    let z = stand["zeitraum"].as_str().unwrap_or_default();
    let read = || {
        let (y, p) = z.split_once('-')?;
        let y: i32 = y.parse().ok()?;
        let (first, months) = match p.strip_prefix('Q') {
            Some(q) => ((q.parse::<u32>().ok()?.checked_sub(1)?) * 3 + 1, 3),
            None => (p.parse::<u32>().ok()?, 1),
        };
        let von = NaiveDate::from_ymd_opt(y, first, 1)?;
        Some((von, von.checked_add_months(chrono::Months::new(months))?.pred_opt()?))
    };
    read().ok_or_else(|| internal("zeitraum"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_period_and_release() {
        let mut p12 = vec![0x30, 0x82, 0x01, 0x00];
        p12.extend([0u8; 256]);
        assert!(pkcs12_shape(&p12));
        p12.push(0);
        assert!(!pkcs12_shape(&p12) && !pkcs12_shape(b"") && !pkcs12_shape(b"-----BEGIN"));
        let d = |y, m, t| NaiveDate::from_ymd_opt(y, m, t).unwrap();
        assert_eq!(
            period_of(&json!({"zeitraum": "2026-Q4"})).unwrap(),
            (d(2026, 10, 1), d(2026, 12, 31))
        );
        assert_eq!(
            period_of(&json!({"zeitraum": "2028-02"})).unwrap(),
            (d(2028, 2, 1), d(2028, 2, 29))
        );
        assert!(period_of(&json!({"zeitraum": "2026-Q0"})).is_err());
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
