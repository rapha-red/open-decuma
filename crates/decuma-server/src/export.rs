//! Export of a Mandant and the file route `GET /v1/files/{ref}`.
//!
//! `mandant.export` is logged and returns a short-lived reference (table `datei_ref`, hash
//! only) bound to the session or
//! API-Schlüssel that asked; the ZIP is written while it is downloaded and never stored. It holds
//! every Mandant table (every table with `mandant_id`, found in the catalogue, so a table added
//! later is exported without a change here) as CSV and JSON, the Command-Log as JSON lines in the
//! format of `scripts/verify_chain.py`, the Belege as files, and `manifest.json` with the SHA-256
//! of every file. `scripts/verify_export.py` checks an export from the files alone.
//!
//! A person without "Sieht Lohn" (and a key or Regel acting for one) gets both ZIPs without payroll
//! (`ohne_lohn`), marked in the result, the file name, the manifest and a text file on top, so
//! that one is never taken for the complete export.

use std::collections::HashSet;
use std::io::Write;
use std::sync::{Arc, Mutex};

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use decuma_commands::zeitzone::Zeitzone;
use decuma_commands::{Actor, Code, Command, Ctx, Error, Scope, Target};
use decuma_core::{MandantId, Uuid};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::mpsc;

use crate::App;
use crate::ohne_lohn::OhneLohn;

/// How long a download reference is valid.
pub const GUELTIG: Duration = Duration::minutes(10);

/// The kind of file a reference stands for, as stored in `datei_ref.inhalt`: the export of the
/// Mandant, or the ZIP of the original files of its Belege.
const EXPORT: &str = "export";
const BELEGE: &str = "belege";
/// Both without payroll, for a person without "Sieht Lohn".
const EXPORT_OHNE_LOHN: &str = "export_without_payroll";
const BELEGE_OHNE_LOHN: &str = "belege_without_payroll";

/// On top of every ZIP without payroll.
const HINWEIS_DATEI: &str = "OHNE-LOHN.txt";
const HINWEIS: &str = "Dieser Export enthält keinen Lohn und ist deshalb nicht vollständig.\n\
Er wurde von einer Person ohne das Recht \"Sieht Lohn\" erstellt. Es fehlen die Lohndaten, die Lohn-Buchungen, \
ihre Belege und Bankumsätze und alles, was sie nennt, außerdem die Dateien der Kontoauszüge und abgelehnte Vorgänge; eine Sammelüberweisung, die Lohn enthält, fehlt ganz. Salden lassen sich aus diesen Dateien nicht vollständig bilden. \
Den vollständigen Export erstellt der Inhaber oder eine Person mit dem Recht \"Sieht Lohn\".\n\n\
This export holds no payroll and is therefore not complete.\n\
It was made by a person without the right \"Sees payroll\". The payroll data, the payroll Buchungen, \
their Belege and bank lines and everything that names them are missing, and so are the files of bank statements and refused attempts; a collective transfer that pays payroll is missing as a whole. Balances cannot be completely formed from these files. \
The Inhaber or a person with the right \"Sees payroll\" makes the complete export.\n";

fn sha256(b: &[u8]) -> Vec<u8> {
    Sha256::digest(b).to_vec()
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct Export {
    /// Path of the download on this instance (`GET`), with the same credentials and headers.
    pub download_url: String,
    #[serde(rename = "valid_until")]
    pub gueltig_bis: DateTime<Utc>,
    /// Whether the file is complete. False for a person without "Sieht Lohn": payroll is left out,
    /// and the file says so.
    pub payroll_included: bool,
}

pub struct Exportieren;

impl Command for Exportieren {
    const NAME: &'static str = "mandant.export";
    const READ_ONLY: bool = true;
    const DESCRIPTION: &'static str = "Export every table, the Command-Log and the Belege of this Mandant as one ZIP with a manifest of SHA-256 hashes; without the right \"Sieht Lohn\" the same without payroll, marked as incomplete (payroll_included false); returns a download reference valid for 10 minutes for this session or key.";
    const SCOPE: Scope = Scope::Mandant;
    const SECRET: &'static [&'static str] = &["download_url"];
    type Payload = Leer;
    type Output = Export;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        wiederholt(out, ctx).await
    }
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Export, Error> {
        verweis(ctx, EXPORT, EXPORT_OHNE_LOHN).await
    }
}

/// The repeated answer of a complete export only with "Sieht Lohn"; that of one without payroll stays.
async fn wiederholt(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
    if out["payroll_included"] == Value::Bool(false) {
        return Ok(out);
    }
    decuma_mandant::richtlinie::export_wiederholt(ctx, out).await
}

/// A download reference, bound to the Actor and session that asked: of the complete kind, or of the
/// one without payroll for an Actor without "Sieht Lohn".
async fn verweis(ctx: &mut Ctx, alles: &str, ohne_lohn: &str) -> Result<Export, Error> {
    let payroll_included = decuma_mandant::richtlinie::sieht_lohn(ctx).await?;
    let inhalt = if payroll_included { alles } else { ohne_lohn };
    if !payroll_included && matches!(ctx.actor, decuma_commands::Actor::Agent { .. }) {
        ctx.warn(
            "export_without_payroll",
            "This export is not complete: it holds no payroll, because this run reads without payroll.",
            "Dieser Export ist nicht vollständig: Er enthält keinen Lohn, weil dieser Lauf ohne Lohn liest.",
        );
    } else if !payroll_included {
        ctx.warn(
            "export_without_payroll",
            "This export is not complete: it holds no payroll, because your Zugriff does not include the right \"Sees payroll\".",
            "Dieser Export ist nicht vollständig: Er enthält keinen Lohn, weil dein Zugriff das Recht „Sieht Lohn“ nicht enthält.",
        );
    }
    let gueltig_bis = ctx.now + GUELTIG;
    let id = Uuid::new_v4();
    let secret = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let now = ctx.now;
    // Expired references of the Mandant go when a new one is made.
    sqlx::query("delete from datei_ref where gueltig_bis <= $1")
        .bind(now)
        .execute(ctx.db())
        .await?;
    sqlx::query(
        "insert into datei_ref (mandant_id, id, token_hash, inhalt, actor, sitzung_id, gueltig_bis, erstellt_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(sha256(secret.as_bytes()))
    .bind(inhalt)
    .bind(sqlx::types::Json(&ctx.actor))
    .bind(ctx.session)
    .bind(gueltig_bis)
    .bind(now)
    .execute(ctx.db())
    .await?;
    let r = format!("{}.{secret}", id.simple());
    Ok(Export {
        download_url: format!("/v1/files/{r}"),
        gueltig_bis,
        payroll_included,
    })
}

/// "Originaldateien (ZIP)": the original files of every Beleg, as one ZIP.
pub struct BelegeZip;

impl Command for BelegeZip {
    const NAME: &'static str = "beleg.export_zip";
    const READ_ONLY: bool = true;
    const DESCRIPTION: &'static str = "Download the original files of every Beleg of this Mandant as one ZIP (<Beleg number>/<page>-<sha256>); without the right \"Sieht Lohn\" without the Belege that touch payroll (payroll_included false); returns a reference valid for 10 minutes for this session or key.";
    const SCOPE: Scope = Scope::Mandant;
    const SECRET: &'static [&'static str] = &["download_url"];
    type Payload = Leer;
    type Output = Export;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        wiederholt(out, ctx).await
    }
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Export, Error> {
        verweis(ctx, BELEGE, BELEGE_OHNE_LOHN).await
    }
}

fn unbekannt() -> Error {
    Error::new(Code::NotFound, "no such file, or the reference has expired")
        .de("Diese Datei gibt es nicht, oder der Verweis ist abgelaufen.")
        .next(
            "Create the export again (mandant.export) and download it within 10 minutes with the same session or key.",
        )
        .next_de("Erstelle den Export noch einmal und lade ihn innerhalb von 10 Minuten herunter.")
}

/// `GET /v1/files/{ref}`: a stored file of a Beleg by its hash, or the ZIP of a reference for
/// the session or key that asked for it.
pub async fn laden(State(app): State<App>, Path(r): Path<String>, headers: HeaderMap) -> Response {
    if r.len() == 64 && r.chars().all(|c| c.is_ascii_hexdigit()) {
        return crate::dateien::laden(&app, &r, &headers).await;
    }
    let sprache = decuma_api::accept_language(&headers).unwrap_or_default();
    let now = app.exec.clock.now();
    let caller = match app.auth.authenticate(&headers, Scope::Mandant, false).await {
        Ok(c) => c,
        Err(e) => return decuma_api::problem(&e, sprache, decuma_api::is_web(&headers)),
    };
    let sprache = decuma_api::accept_language(&headers)
        .or(caller.sprache)
        .unwrap_or_default();
    let Target::Mandant(mandant) = caller.target else {
        return decuma_api::problem(&unbekannt(), sprache, decuma_api::is_web(&headers));
    };
    let gefunden = match datei(&app, mandant, &r, &caller.actor, caller.session, now).await {
        Ok(g) => g,
        Err(e) => return decuma_api::problem(&e, sprache, decuma_api::is_web(&headers)),
    };
    let Some(inhalt) = gefunden else {
        return decuma_api::problem(&unbekannt(), sprache, decuma_api::is_web(&headers));
    };
    let originale_zip = inhalt == BELEGE || inhalt == BELEGE_OHNE_LOHN;
    let ohne_lohn = inhalt == EXPORT_OHNE_LOHN || inhalt == BELEGE_OHNE_LOHN;
    let ablage = match app.exec.services.get::<decuma_belege::Ablage>() {
        Ok(a) => a,
        Err(e) => return decuma_api::problem(&e, sprache, decuma_api::is_web(&headers)),
    };
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let pool = app.exec.pool.clone();
    tokio::spawn(async move {
        let r = if originale_zip {
            originale(&pool, &ablage, mandant, now, ohne_lohn, &tx).await
        } else {
            schreiben(&pool, &ablage, mandant, now, ohne_lohn, &tx).await
        };
        if let Err(e) = r {
            tracing::warn!(error = %e, "export aborted");
            let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
        }
    });
    let body = Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async {
        rx.recv().await.map(|chunk| (chunk, rx))
    }));
    let zone = app.exec.services.get::<Zeitzone>().map(|z| *z).unwrap_or_default();
    let art = if originale_zip { "belege" } else { "export" };
    let zusatz = if ohne_lohn { "-ohne-lohn" } else { "" };
    let name = format!("decuma-{art}{zusatz}-{mandant}-{}.zip", zone.tag(now));
    (
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        ],
        body,
    )
        .into_response()
}

/// The kind of a valid reference of the Mandant for this Actor and session, if `r` is one: the
/// lookup runs under the Mandant's row-level security, so another Mandant's reference is absent,
/// and the policy is asked again in the same transaction, so a Zugriff revoked (or a right taken)
/// since the reference was made downloads nothing.
async fn datei(
    app: &App,
    mandant: MandantId,
    r: &str,
    actor: &Actor,
    session: Option<Uuid>,
    now: DateTime<Utc>,
) -> Result<Option<String>, Error> {
    let Some((id, secret)) = r.split_once('.').and_then(|(i, s)| Some((Uuid::parse_str(i).ok()?, s))) else {
        return Ok(None);
    };
    let mut db = decuma_store::begin_mandant(&app.exec.pool, mandant)
        .await
        .map_err(|e| Error::new(Code::Internal, e.to_string()))?;
    let target = Target::Mandant(mandant);
    if app.exec.policy.admit(&mut db, actor, target).await.is_err() {
        return Ok(None);
    }
    let inhalt: Option<String> = sqlx::query_scalar(
        "select inhalt from datei_ref where id = $1 and token_hash = $2
           and actor = $3 and sitzung_id is not distinct from $4 and gueltig_bis > $5",
    )
    .bind(id)
    .bind(sha256(secret.as_bytes()))
    .bind(sqlx::types::Json(actor))
    .bind(session)
    .bind(now)
    .fetch_optional(&mut *db)
    .await?;
    let name = match inhalt.as_deref() {
        // A reference made with "Sieht Lohn" downloads nothing once the right is gone; one made
        // without it stays without payroll.
        Some(EXPORT | BELEGE) if !decuma_mandant::richtlinie::sieht_lohn_fuer(&mut db, actor, target).await? => {
            return Ok(None);
        }
        Some(EXPORT | EXPORT_OHNE_LOHN) => <Exportieren as Command>::NAME,
        Some(_) => <BelegeZip as Command>::NAME,
        None => return Ok(None),
    };
    match app.exec.registry.get(name) {
        Some(entry)
            if app
                .exec
                .policy
                .abfrage_erlaubt(&mut db, actor, target, entry)
                .await
                .is_ok() =>
        {
            Ok(inhalt)
        }
        _ => Ok(None),
    }
}

/// A writer the ZIP writes into; drained after each file.
#[derive(Clone, Default)]
struct Puffer(Arc<Mutex<Vec<u8>>>);

impl Write for Puffer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("export buffer").extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Serialize)]
struct Eintrag {
    pfad: String,
    sha256: String,
    groesse: usize,
}

/// The ZIP being written: each file is hashed for the manifest and sent on as soon as it is in.
struct Schreiber<'a> {
    zip: zip::ZipWriter<zip::write::StreamWriter<Puffer>>,
    puffer: Puffer,
    manifest: Vec<Eintrag>,
    tx: &'a mpsc::Sender<Result<Bytes, std::io::Error>>,
}

impl Schreiber<'_> {
    fn optionen() -> zip::write::SimpleFileOptions {
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)
    }
    async fn senden(&mut self) -> anyhow::Result<()> {
        let chunk = std::mem::take(&mut *self.puffer.0.lock().expect("export buffer"));
        self.tx.send(Ok(Bytes::from(chunk))).await?;
        Ok(())
    }
    /// The closing manifest, then the end of the ZIP. `weg`: what an export without payroll leaves out.
    async fn schliessen(
        mut self,
        mandant: MandantId,
        now: DateTime<Utc>,
        weg: Option<serde_json::Value>,
    ) -> anyhow::Result<()> {
        let mut manifest = serde_json::json!({
            "format": 1,
            "mandant_id": mandant,
            "erstellt_am": now,
            "complete": weg.is_none(),
            "payroll_included": weg.is_none(),
            "dateien": self.manifest,
            // Left out on purpose, with the reason (a secret never leaves the installation).
            "ausgelassen": left_out()
                .into_iter()
                .map(|(t, grund)| serde_json::json!({ "tabelle": t, "grund": grund }))
                .collect::<Vec<_>>(),
        });
        if let Some(weg) = weg {
            manifest["without_payroll"] = weg;
        }
        self.zip.start_file("manifest.json", Self::optionen())?;
        self.zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
        let Schreiber { zip, puffer, tx, .. } = self;
        zip.finish()?;
        let chunk = std::mem::take(&mut *puffer.0.lock().expect("export buffer"));
        tx.send(Ok(Bytes::from(chunk))).await?;
        Ok(())
    }
    async fn datei(&mut self, pfad: String, inhalt: &[u8]) -> anyhow::Result<()> {
        self.zip.start_file(pfad.as_str(), Self::optionen())?;
        self.zip.write_all(inhalt)?;
        self.manifest.push(Eintrag {
            sha256: hex::encode(Sha256::digest(inhalt)),
            groesse: inhalt.len(),
            pfad,
        });
        self.senden().await
    }
}

/// Writes the ZIP file by file into the channel.
async fn schreiben(
    pool: &PgPool,
    ablage: &decuma_belege::Ablage,
    mandant: MandantId,
    now: DateTime<Utc>,
    ohne_lohn: bool,
    tx: &mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> anyhow::Result<()> {
    let puffer = Puffer::default();
    let mut w = Schreiber {
        zip: zip::ZipWriter::new_stream(puffer.clone()),
        puffer,
        manifest: Vec::new(),
        tx,
    };
    let mut db = decuma_store::begin_mandant_snapshot(pool, mandant).await?;
    let alle = tabellen(&mut db).await?;
    let ohne = if ohne_lohn {
        w.datei(HINWEIS_DATEI.into(), HINWEIS.as_bytes()).await?;
        Some(OhneLohn::ermitteln(&mut db, alle.clone()).await?)
    } else {
        None
    };
    let zeilen = |t: &str| ohne.as_ref().map_or_else(|| "true".into(), |o| o.bedingung(t));

    for t in ohne.as_ref().map_or(&alle[..], |o| o.tabellen()) {
        let wo = zeilen(t);
        let json: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "select coalesce(json_agg(t), '[]'::json)::text from (select * from \"{t}\" t where {wo}) t"
        )))
        .fetch_one(&mut *db)
        .await?;
        w.datei(format!("tabellen/{t}.json"), json.as_bytes()).await?;
        let mut csv = Vec::new();
        let mut copy = db
            .copy_out_raw(&format!(
                "copy (select * from \"{t}\" t where {wo}) to stdout with (format csv, header)"
            ))
            .await?;
        while let Some(chunk) = copy.next().await {
            csv.extend_from_slice(&chunk?);
        }
        drop(copy);
        w.datei(format!("tabellen/{t}.csv"), &csv).await?;
    }

    let log: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select json_build_object('mandant_id', mandant_id, 'seq', seq,
            'at', to_char(at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), 'actor', actor,
            'command', command, 'payload', payload, 'result', result, 'freigabeklasse', freigabeklasse,
            'begruendung', begruendung, 'prev_hash', encode(prev_hash, 'hex'), 'hash', encode(hash, 'hex'), 'origin', origin, 'batch_id', batch_id)::text
         from command_log t where {} order by seq",
        zeilen("command_log")
    )))
    .fetch_all(&mut *db)
    .await?;
    let mut jsonl = log.join("\n");
    jsonl.push('\n');
    w.datei("verlauf/command_log.jsonl".into(), jsonl.as_bytes()).await?;

    let hashes: Vec<Vec<u8>> = sqlx::query_scalar("select hash from datei order by hash")
        .fetch_all(&mut *db)
        .await?;
    for h in hashes.into_iter().filter(|h| ohne.as_ref().is_none_or(|o| o.datei(h))) {
        let hash: decuma_belege::Hash = h.as_slice().try_into()?;
        let (_, inhalt) = ablage
            .lesen(&mut db, mandant, &hash)
            .await
            .map_err(anyhow::Error::msg)?;
        w.datei(format!("belege/{}", hex::encode(hash)), &inhalt).await?;
    }
    db.rollback().await?;

    let weg = ohne.map(|o| {
        let tabellen: Vec<_> = o
            .tabellen_weg
            .iter()
            .map(|(t, g)| serde_json::json!({ "table": t, "holds": g }))
            .collect();
        serde_json::json!({
            "note": "This export holds no payroll and is not complete. The Command-Log is not a whole chain.",
            "note_de": "Dieser Export enthält keinen Lohn und ist nicht vollständig. Das Command-Log ist keine vollständige Kette.",
            "tables_left_out": tabellen,
            "tables_with_rows_left_out": o.gefiltert(),
        })
    });
    w.schliessen(mandant, now, weg).await
}

fn endung(medientyp: &str) -> &'static str {
    match medientyp {
        "application/pdf" => ".pdf",
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        "image/webp" => ".webp",
        "image/heic" => ".heic",
        _ => "",
    }
}

/// Writes the ZIP of the original files: `<Beleg number>/<page>-<sha256><extension>`, then
/// `manifest.json`.
async fn originale(
    pool: &PgPool,
    ablage: &decuma_belege::Ablage,
    mandant: MandantId,
    now: DateTime<Utc>,
    ohne_lohn: bool,
    tx: &mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> anyhow::Result<()> {
    let puffer = Puffer::default();
    let mut w = Schreiber {
        zip: zip::ZipWriter::new_stream(puffer.clone()),
        puffer,
        manifest: Vec::new(),
        tx,
    };
    let mut db = decuma_store::begin_mandant_snapshot(pool, mandant).await?;
    let alle = tabellen(&mut db).await?;
    let ohne = if ohne_lohn {
        w.datei(HINWEIS_DATEI.into(), HINWEIS.as_bytes()).await?;
        Some(OhneLohn::ermitteln(&mut db, alle.clone()).await?)
    } else {
        None
    };
    // A Beleg goes along as a whole or not at all; its number is named when it stays out.
    let (mut ausgelassen, mut kommt_mit) = (vec![], HashSet::<i64>::new());
    if let Some(o) = &ohne {
        let wo = o.bedingung("beleg");
        kommt_mit = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("select nummer from beleg t where {wo}")))
            .fetch_all(&mut *db)
            .await?
            .into_iter()
            .collect();
    }
    let belege: Vec<(i64, Vec<Vec<u8>>)> = sqlx::query_as("select nummer, seiten from beleg order by nummer")
        .fetch_all(&mut *db)
        .await?;
    for (nummer, seiten) in belege {
        if let Some(o) = &ohne
            && !(kommt_mit.contains(&nummer) && seiten.iter().all(|h| o.datei(h)))
        {
            if !seiten.is_empty() {
                ausgelassen.push(nummer);
            }
            continue;
        }
        for (i, h) in seiten.iter().enumerate() {
            let hash: decuma_belege::Hash = h.as_slice().try_into()?;
            let (datei, inhalt) = ablage
                .lesen(&mut db, mandant, &hash)
                .await
                .map_err(anyhow::Error::msg)?;
            let pfad = format!("{nummer}/{}-{}{}", i + 1, hex::encode(hash), endung(&datei.medientyp));
            w.datei(pfad, &inhalt).await?;
        }
    }
    db.rollback().await?;
    let weg = ohne.map(|_| {
        serde_json::json!({
            "note": "This ZIP holds no file that touches payroll and is not complete.",
            "note_de": "Dieses ZIP enthält keine Datei mit Lohn und ist nicht vollständig.",
            "belege_left_out": ausgelassen,
        })
    });
    w.schliessen(mandant, now, weg).await
}

/// The tables left out of the export with the reason, by their export name and in its order.
/// `geheimnis` is the 1.x export name; the table is `secret`.
fn left_out() -> Vec<(String, String)> {
    let mut v: Vec<_> = decuma_store::not_exported_reasons()
        .into_iter()
        .map(|(t, grund)| {
            if t == "secret" {
                ("geheimnis".to_string(), grund)
            } else {
                (t, grund)
            }
        })
        .collect();
    v.sort();
    v
}

/// Every Mandant table: every table of the schema with a column `mandant_id`, except those
/// `tables.toml` lists under `not_exported`.
pub async fn tabellen(db: &mut sqlx::PgConnection) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "select c.relname::text from pg_class c join pg_attribute a on a.attrelid = c.oid
         where c.relnamespace = 'public'::regnamespace and c.relkind in ('r', 'p') and not c.relispartition
           and a.attname = 'mandant_id' and not a.attisdropped and c.relname::text <> all($1)
         order by 1",
    )
    .bind(decuma_store::not_exported())
    .fetch_all(db)
    .await
}
