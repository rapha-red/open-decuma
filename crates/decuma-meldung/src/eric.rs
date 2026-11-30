//! The layer above the way `eric` (ADR 0055): the Mandant's certificate (write-only), the attempt
//! committed before sending and its result after, the outcome classes, and the resolution of an
//! unknown one by a person.

use std::sync::Arc;

use base64::Engine;
use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind, RunBy, chain::Leer, tresor};
use decuma_core::{MandantId, Uuid};
use decuma_ports::eric::{Certificate, DataSet, Installed, MIN_RELEASE, Mode, Outcome, Request};
use decuma_ports::{Auftrag, Sendung, Uebermittlungsweg};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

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
        let Some(notice_url) = ctx.services.get::<Installed>()?.0.notice_url() else {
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
    /// The release of the installed library; none when it does not answer.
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
        let eric = ctx.services.get::<Installed>()?.0.clone();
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
    a.version.filter(|_| a.outcome == Outcome::Version)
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
    mode: String,
    /// accepted, rejected, unknown, arrived or not_arrived.
    outcome: String,
    transferticket: Option<String>,
    protocol: Option<Value>,
    file: Option<Vec<u8>>,
}

const STATE: &str = "coalesce(z.outcome, r.outcome, 'unknown')";

async fn attempts(ctx: &mut Ctx, meldung: &str) -> Result<Vec<Last>, Error> {
    type Row = (
        Uuid,
        Uuid,
        String,
        String,
        Option<String>,
        Option<Value>,
        Option<Vec<u8>>,
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select a.id, a.freigabe_id, a.mode, {STATE}, coalesce(z.transferticket, r.transferticket), r.protocol, r.protocol_file
           from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id
           left join eric_attempt_resolution z on z.attempt_id = a.id
          where a.meldung = $1 order by a.started_at, a.id"
    )))
    .bind(meldung)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Last {
            id: r.0,
            freigabe_id: r.1,
            mode: r.2,
            outcome: r.3,
            transferticket: r.4,
            protocol: r.5,
            file: r.6,
        })
        .collect())
}

/// Refuses while a transmission of this Meldung may have left and nobody resolved it, on every way:
/// a second one would file twice.
pub async fn nothing_unknown(ctx: &mut Ctx, meldung: &str) -> Result<(), Error> {
    let all = attempts(ctx, meldung).await?;
    match all.iter().find(|a| a.outcome == "unknown" && a.mode == "live") {
        None => Ok(()),
        Some(a) => Err(conflict(
            format!(
                "it is not known whether an earlier transmission of this Meldung arrived (attempt {})",
                a.id
            ),
            "Es ist nicht bekannt, ob eine frühere Übermittlung dieser Meldung angekommen ist.",
            "Look in Mein ELSTER whether it arrived and record it (filing.resolve_attempt); nothing is sent again before.",
            "In Mein ELSTER nachsehen, ob sie angekommen ist, und das Ergebnis eintragen; vorher wird nichts erneut gesendet",
        )),
    }
}

/// A way that sends itself. The attempt is committed before anything can leave and its result right
/// after, each in a transaction of its own, so neither a crash nor a failing Command loses it.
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
    for a in attempts(ctx, &job.meldung).await? {
        if a.freigabe_id != job.freigabe_id {
            continue;
        }
        match (a.outcome.as_str(), a.mode.as_str()) {
            // Accepted, but the Command that sent it did not get to record it.
            ("accepted" | "arrived", "live") => {
                let ticket = a.transferticket.clone().unwrap_or_default();
                return file(ctx, &job, &ticket, a.protocol, a.file).await;
            }
            ("accepted" | "unknown" | "arrived", _) => {
                return Err(conflict(
                    "this Freigabe was already used for a test transmission",
                    "Diese Freigabe wurde schon für eine Testübermittlung verwendet.",
                    "Release the Meldung again.",
                    "erneut freigeben",
                ));
            }
            _ => {}
        }
    }
    if mode == Mode::Live
        && !release(&ctx.services.get::<Installed>()?.0)
            .await
            .as_deref()
            .is_some_and(new_enough)
    {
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
    // Its own task: a caller who hangs up does not stop a transmission half way.
    let sending = Sending {
        pool: ctx.pool.clone(),
        mandant: MandantId(ctx.target.id()),
        id,
        mode,
        certificate_id,
        lock: format!("elster_certificate:{}", hex::encode(&fingerprint)),
        actor: serde_json::to_value(&ctx.actor).map_err(internal)?,
        now: ctx.now,
        job,
        certificate,
        weg,
    };
    let (job, sendung) = tokio::spawn(sending.run()).await.map_err(internal)??;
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
    mode: Mode,
    certificate_id: Uuid,
    lock: String,
    actor: Value,
    now: DateTime<Utc>,
    job: Job,
    certificate: Certificate,
    weg: Arc<dyn Uebermittlungsweg>,
}

impl Sending {
    async fn run(self) -> Result<(Job, Sendung), Error> {
        let j = &self.job;
        // The connection the result needs is taken before anything leaves; its lock serialises the
        // certificate, also where two Mandanten hold the same one.
        // ponytail: two connections per transmission of a pool of ten; a queue if many transmit at once.
        let mut after = decuma_commands::begin(&self.pool, decuma_commands::Target::Mandant(self.mandant)).await?;
        sqlx::query("select set_config('lock_timeout', '170s', true)")
            .execute(&mut *after)
            .await?;
        sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(&self.lock)
            .execute(&mut *after)
            .await?;
        let mut before = decuma_commands::begin(&self.pool, decuma_commands::Target::Mandant(self.mandant)).await?;
        sqlx::query(
            "insert into eric_attempt (mandant_id, id, meldung, meldungsart, version, freigabe_id, hash, mode, dataset_sha256,
               certificate_id, actor, started_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(self.mandant.0)
        .bind(self.id)
        .bind(&j.meldung)
        .bind(j.meldungsart)
        .bind(j.version)
        .bind(j.freigabe_id)
        .bind(&j.hash)
        .bind(self.mode.as_str())
        .bind(Sha256::digest(j.datensatz.xml.as_bytes()).to_vec())
        .bind(self.certificate_id)
        .bind(&self.actor)
        .bind(self.now)
        .execute(&mut *before)
        .await?;
        before.commit().await?;
        let sendung = self
            .weg
            .senden(Auftrag {
                stand: &j.stand,
                eingabeblatt: &j.eingabeblatt,
                datensatz: Some(&j.datensatz),
                zertifikat: Some(&self.certificate),
            })
            .await;
        let (outcome, ticket, reason, protocol, file) = match &sendung {
            Sendung::Angenommen {
                transferticket,
                protokoll,
                datei,
            } => ("accepted", Some(transferticket), None, protokoll, datei.as_ref()),
            Sendung::Abgelehnt { grund, protokoll } => ("rejected", None, Some(grund), protokoll, None),
            Sendung::Unklar { grund, protokoll } => ("unknown", None, Some(grund), protokoll, None),
            Sendung::Begonnen { protokoll } => ("rejected", None, None, protokoll, None),
        };
        sqlx::query(
            "insert into eric_attempt_result (mandant_id, attempt_id, outcome, transferticket, reason, protocol, protocol_file, at)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(self.mandant.0)
        .bind(self.id)
        .bind(outcome)
        .bind(ticket)
        .bind(reason)
        .bind(protocol)
        .bind(file)
        .bind(self.now)
        .execute(&mut *after)
        .await?;
        after.commit().await?;
        Ok((self.job, sendung))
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
        .await?;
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
            "select a.id, a.mode, {STATE}, coalesce(z.transferticket, r.transferticket), r.reason, a.started_at, a.dataset_sha256
               from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id
               left join eric_attempt_resolution z on z.attempt_id = a.id
              where a.meldung = $1 order by a.started_at, a.id"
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
        type Row = (
            Uuid,
            String,
            i32,
            String,
            Vec<u8>,
            Value,
            Value,
            String,
            DateTime<Utc>,
            bool,
        );
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select a.freigabe_id, a.meldungsart, a.version, a.mode, a.hash, f.stand, f.stammdaten, {STATE}, a.started_at, r.attempt_id is not null
               from eric_attempt a join meldung_freigabe f on f.id = a.freigabe_id
               left join eric_attempt_result r on r.attempt_id = a.id
               left join eric_attempt_resolution z on z.attempt_id = a.id
              where a.id = $1 and a.meldung = $2"
        )))
        .bind(p.attempt_id)
        .bind(&p.meldung)
        .fetch_optional(ctx.db())
        .await?;
        let Some((freigabe_id, art, version, mode, hash, stand, stammdaten, state, started, answered)) = row else {
            return Err(Error::new(Code::NotFound, "no such transmission of this Meldung")
                .de("Diese Übermittlung gibt es nicht."));
        };
        if state != "unknown" {
            return Err(conflict(
                "the outcome of this transmission is known",
                "Das Ergebnis dieser Übermittlung steht fest.",
                "Nothing to do.",
                "nichts zu tun",
            ));
        }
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
        if let Some(t) = ticket.filter(|_| mode == "live") {
            let meldungsart = [crate::MELDUNGSART, crate::zm::MELDUNGSART]
                .into_iter()
                .find(|m| *m == art)
                .ok_or_else(|| internal("meldungsart"))?;
            let (von, bis) = period_of(&stand)?;
            let job = Job {
                meldung: p.meldung.clone(),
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
            };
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
        assert!(new_enough("44.3.6.0") && !new_enough("42.9") && !new_enough("?"));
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
