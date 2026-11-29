//! Export of a Mandant and the file route `GET /v1/files/{ref}`.
//!
//! `mandant.export` is logged and returns a short-lived reference (table `datei_ref`, hash
//! only) bound to the session or
//! API-Schlüssel that asked; the ZIP is written while it is downloaded and never stored. It holds
//! every Mandant table (every table with `mandant_id`, found in the catalogue, so a table added
//! later is exported without a change here) as CSV and JSON, the Command-Log as JSON lines in the
//! format of `scripts/verify_chain.py`, the Belege as files, and `manifest.json` with the SHA-256
//! of every file. `scripts/verify_export.py` checks an export from the files alone.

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
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::mpsc;

use crate::App;

/// How long a download reference is valid.
pub const GUELTIG: Duration = Duration::minutes(10);

/// The kind of file a reference stands for, as stored in `datei_ref.inhalt`: the export of the
/// Mandant, or the ZIP of the original files of its Belege.
const EXPORT: &str = "export";
const BELEGE: &str = "belege";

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
}

pub struct Exportieren;

impl Command for Exportieren {
    const NAME: &'static str = "mandant.export";
    const NUR_LESEND: bool = true;
    const DESCRIPTION: &'static str = "Export every table, the Command-Log and the Belege of this Mandant as one ZIP with a manifest of SHA-256 hashes; returns a download reference valid for 10 minutes for this session or key.";
    const SCOPE: Scope = Scope::Mandant;
    const SECRET: &'static [&'static str] = &["download_url"];
    type Payload = Leer;
    type Output = Export;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Export, Error> {
        verweis(ctx, EXPORT).await
    }
}

/// A download reference of one kind, bound to the Actor and session that asked.
async fn verweis(ctx: &mut Ctx, inhalt: &str) -> Result<Export, Error> {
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
    })
}

/// "Originaldateien (ZIP)": the original files of every Beleg, as one ZIP.
pub struct BelegeZip;

impl Command for BelegeZip {
    const NAME: &'static str = "beleg.export_zip";
    const NUR_LESEND: bool = true;
    const DESCRIPTION: &'static str = "Download the original files of every Beleg of this Mandant as one ZIP (<Beleg number>/<page>-<sha256>); returns a reference valid for 10 minutes for this session or key.";
    const SCOPE: Scope = Scope::Mandant;
    const SECRET: &'static [&'static str] = &["download_url"];
    type Payload = Leer;
    type Output = Export;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Export, Error> {
        verweis(ctx, BELEGE).await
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
    let originale_zip = inhalt == BELEGE;
    let ablage = match app.exec.services.get::<decuma_belege::Ablage>() {
        Ok(a) => a,
        Err(e) => return decuma_api::problem(&e, sprache, decuma_api::is_web(&headers)),
    };
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let pool = app.exec.pool.clone();
    tokio::spawn(async move {
        let r = if originale_zip {
            originale(&pool, &ablage, mandant, now, &tx).await
        } else {
            schreiben(&pool, &ablage, mandant, now, &tx).await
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
    let name = format!("decuma-{art}-{mandant}-{}.zip", zone.tag(now));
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
        Some(EXPORT) => <Exportieren as Command>::NAME,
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
    tx: &mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> anyhow::Result<()> {
    let puffer = Puffer::default();
    let mut w = Schreiber {
        zip: zip::ZipWriter::new_stream(puffer.clone()),
        puffer,
        manifest: Vec::new(),
        tx,
    };
    let mut db = decuma_store::begin_mandant(pool, mandant).await?;
    sqlx::query("set transaction read only").execute(&mut *db).await?;

    for t in tabellen(&mut db).await? {
        let json: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "select coalesce(json_agg(t), '[]'::json)::text from (select * from \"{t}\") t"
        )))
        .fetch_one(&mut *db)
        .await?;
        w.datei(format!("tabellen/{t}.json"), json.as_bytes()).await?;
        let mut csv = Vec::new();
        let mut copy = db
            .copy_out_raw(&format!(
                "copy (select * from \"{t}\") to stdout with (format csv, header)"
            ))
            .await?;
        while let Some(chunk) = copy.next().await {
            csv.extend_from_slice(&chunk?);
        }
        drop(copy);
        w.datei(format!("tabellen/{t}.csv"), &csv).await?;
    }

    let log: Vec<String> = sqlx::query_scalar(
        "select json_build_object('mandant_id', mandant_id, 'seq', seq,
            'at', to_char(at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'), 'actor', actor,
            'command', command, 'payload', payload, 'result', result, 'freigabeklasse', freigabeklasse,
            'begruendung', begruendung, 'prev_hash', encode(prev_hash, 'hex'), 'hash', encode(hash, 'hex'), 'origin', origin)::text
         from command_log order by seq",
    )
    .fetch_all(&mut *db)
    .await?;
    let mut jsonl = log.join("\n");
    jsonl.push('\n');
    w.datei("verlauf/command_log.jsonl".into(), jsonl.as_bytes()).await?;

    let hashes: Vec<Vec<u8>> = sqlx::query_scalar("select hash from datei order by hash")
        .fetch_all(&mut *db)
        .await?;
    for h in hashes {
        let hash: decuma_belege::Hash = h.as_slice().try_into()?;
        let (_, inhalt) = ablage
            .lesen(&mut db, mandant, &hash)
            .await
            .map_err(anyhow::Error::msg)?;
        w.datei(format!("belege/{}", hex::encode(hash)), &inhalt).await?;
    }
    db.rollback().await?;

    let manifest = serde_json::to_vec_pretty(&serde_json::json!({
        "format": 1,
        "mandant_id": mandant,
        "erstellt_am": now,
        "dateien": w.manifest,
        // Left out on purpose, with the reason (a secret never leaves the installation).
        "ausgelassen": decuma_store::not_exported_reasons()
            .into_iter()
            .map(|(t, grund)| serde_json::json!({ "tabelle": t, "grund": grund }))
            .collect::<Vec<_>>(),
    }))?;
    w.zip.start_file("manifest.json", Schreiber::optionen())?;
    w.zip.write_all(&manifest)?;
    let Schreiber { zip, puffer, tx, .. } = w;
    zip.finish()?;
    let chunk = std::mem::take(&mut *puffer.0.lock().expect("export buffer"));
    tx.send(Ok(Bytes::from(chunk))).await?;
    Ok(())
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
    tx: &mpsc::Sender<Result<Bytes, std::io::Error>>,
) -> anyhow::Result<()> {
    let puffer = Puffer::default();
    let mut w = Schreiber {
        zip: zip::ZipWriter::new_stream(puffer.clone()),
        puffer,
        manifest: Vec::new(),
        tx,
    };
    let mut db = decuma_store::begin_mandant(pool, mandant).await?;
    sqlx::query("set transaction read only").execute(&mut *db).await?;
    let belege: Vec<(i64, Vec<Vec<u8>>)> = sqlx::query_as("select nummer, seiten from beleg order by nummer")
        .fetch_all(&mut *db)
        .await?;
    for (nummer, seiten) in belege {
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
    let manifest = serde_json::to_vec_pretty(&serde_json::json!({
        "format": 1,
        "mandant_id": mandant,
        "erstellt_am": now,
        "dateien": w.manifest,
        // Left out on purpose, with the reason (a secret never leaves the installation).
        "ausgelassen": decuma_store::not_exported_reasons()
            .into_iter()
            .map(|(t, grund)| serde_json::json!({ "tabelle": t, "grund": grund }))
            .collect::<Vec<_>>(),
    }))?;
    w.zip.start_file("manifest.json", Schreiber::optionen())?;
    w.zip.write_all(&manifest)?;
    let Schreiber { zip, puffer, tx, .. } = w;
    zip.finish()?;
    let chunk = std::mem::take(&mut *puffer.0.lock().expect("export buffer"));
    tx.send(Ok(Bytes::from(chunk))).await?;
    Ok(())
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
