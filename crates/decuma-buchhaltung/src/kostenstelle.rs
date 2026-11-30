//! Kostenstellen (Reports 1, #129): an optional dimension on a Buchungszeile, created, archived
//! and deleted by Commands; and the choice of the Kontenrahmen of a Betrieb.

use chrono::{DateTime, Utc};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};

use crate::{betrieb, not_found, validation};

#[derive(Clone, Debug, Serialize, schemars::JsonSchema, sqlx::FromRow)]
pub struct Kostenstelle {
    #[serde(rename = "cost_center_id")]
    pub kostenstelle_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "created_at")]
    pub angelegt_am: DateTime<Utc>,
    #[serde(rename = "archived_at")]
    pub archiviert_am: Option<DateTime<Utc>>,
}

const SPALTEN_SQL: &str =
    "select id as kostenstelle_id, nummer, bezeichnung, angelegt_am, archiviert_am from kostenstelle";

pub(crate) async fn lesen(ctx: &mut Ctx, id: Uuid) -> Result<Kostenstelle, Error> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{SPALTEN_SQL} where id = $1")))
        .bind(id)
        .fetch_optional(ctx.db())
        .await?
        .ok_or_else(|| not_found("Kostenstelle", "Diese Kostenstelle"))
}

/// Every Kostenstelle of the Mandant, by number.
pub async fn alle(ctx: &mut Ctx) -> Result<Vec<Kostenstelle>, Error> {
    Ok(
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{SPALTEN_SQL} order by nummer")))
            .fetch_all(ctx.db())
            .await?,
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KostenstelleNeu {
    #[serde(rename = "number")]
    pub nummer: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
}

pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "cost_center.create";
    const DESCRIPTION: &'static str = "Create a Kostenstelle (number and label) that Buchungszeilen may name.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KostenstelleNeu;
    type Output = Kostenstelle;
    async fn handle(p: KostenstelleNeu, ctx: &mut Ctx) -> Result<Kostenstelle, Error> {
        betrieb(ctx, None).await?;
        let (nummer, bezeichnung) = (p.nummer.trim().to_string(), p.bezeichnung.trim().to_string());
        if nummer.is_empty() || bezeichnung.is_empty() {
            return Err(validation(
                "a Kostenstelle needs a number and a label",
                "Eine Kostenstelle braucht eine Nummer und eine Bezeichnung.",
            ));
        }
        let da: bool = sqlx::query_scalar("select exists(select 1 from kostenstelle where nummer = $1)")
            .bind(&nummer)
            .fetch_one(ctx.db())
            .await?;
        if da {
            return Err(Error::new(Code::Conflict, format!("Kostenstelle {nummer} exists"))
                .de(format!("Die Kostenstelle {nummer} gibt es schon."))
                .next("Choose another number.")
                .next_de("Wähle eine andere Nummer."));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into kostenstelle (mandant_id, id, nummer, bezeichnung, angelegt_am) values ($1, $2, $3, $4, $5)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&nummer)
        .bind(&bezeichnung)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        lesen(ctx, id).await
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KostenstelleId {
    #[serde(rename = "cost_center_id")]
    pub kostenstelle_id: Uuid,
}

pub struct Archivieren;

impl Command for Archivieren {
    const NAME: &'static str = "cost_center.archive";
    const DESCRIPTION: &'static str =
        "Archive a Kostenstelle: new lines can no longer name it; it stays in the reports.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KostenstelleId;
    type Output = Kostenstelle;
    async fn handle(p: KostenstelleId, ctx: &mut Ctx) -> Result<Kostenstelle, Error> {
        lesen(ctx, p.kostenstelle_id).await?;
        sqlx::query("update kostenstelle set archiviert_am = coalesce(archiviert_am, $2) where id = $1")
            .bind(p.kostenstelle_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        lesen(ctx, p.kostenstelle_id).await
    }
}

pub struct Loeschen;

impl Command for Loeschen {
    const NAME: &'static str = "cost_center.delete";
    const DESCRIPTION: &'static str =
        "Delete a Kostenstelle that no Buchungszeile names; one with lines can only be archived.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KostenstelleId;
    type Output = KostenstelleId;
    async fn handle(p: KostenstelleId, ctx: &mut Ctx) -> Result<KostenstelleId, Error> {
        lesen(ctx, p.kostenstelle_id).await?;
        let benutzt: bool = sqlx::query_scalar("select exists(select 1 from buchungszeile where kostenstelle_id = $1)")
            .bind(p.kostenstelle_id)
            .fetch_one(ctx.db())
            .await?;
        if benutzt {
            return Err(Error::new(
                Code::Conflict,
                "Buchungszeilen name this Kostenstelle; it cannot be deleted",
            )
            .de("Buchungszeilen nennen diese Kostenstelle; sie lässt sich nicht löschen.")
            .next("Archive it (cost_center.archive).")
            .next_de("archivieren (cost_center.archive)"));
        }
        sqlx::query("delete from kostenstelle where id = $1")
            .bind(p.kostenstelle_id)
            .execute(ctx.db())
            .await?;
        Ok(p)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "KostenstelleZeile")]
pub struct Zeile {
    #[serde(flatten)]
    pub kostenstelle: Kostenstelle,
    /// aktiv or archiviert.
    #[serde(rename = "state")]
    pub zustand: &'static str,
}

const LISTE: Spalten = Spalten {
    text: &["number", "name"],
    datum: Some("created_at"),
    kategorien: &["state"],
    sortierbar: &["number", "name", "created_at"],
    csv: Some(&["number", "name", "state", "created_at", "archived_at"]),
};

pub struct ListeAbfrage;

impl Command for ListeAbfrage {
    const NAME: &'static str = "cost_center.list";
    const DESCRIPTION: &'static str = "The Kostenstellen of the Mandant.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&LISTE);
    type Payload = Listenabfrage;
    type Output = Liste<Zeile>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Zeile>, Error> {
        let zeilen = alle(ctx)
            .await?
            .into_iter()
            .map(|k| Zeile {
                zustand: if k.archiviert_am.is_some() {
                    "archiviert"
                } else {
                    "aktiv"
                },
                kostenstelle: k,
            })
            .collect();
        q.anwenden(zeilen, &LISTE)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KontenrahmenWahl {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// The kennung of a loaded Kontenrahmen (today only `skr04`).
    pub kontenrahmen: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KontenrahmenGewaehlt {
    pub betrieb_id: Uuid,
    pub kontenrahmen: String,
}

/// The Kontenrahmen kennungen loaded in this installation.
pub async fn kontenrahmen_geladen(db: &mut sqlx::PgConnection) -> Result<Vec<String>, Error> {
    Ok(
        sqlx::query_scalar("select distinct kennung from regelwerk_version where art = 'kontenrahmen' and kennung not like '%\\_nachtrag\\_%' order by 1")
            .fetch_all(db)
            .await?,
    )
}

/// Records the Kontenrahmen of a Betrieb (version valid on `tag`); `validation` for one not
/// loaded. Used when a Betrieb is created and by `kontenrahmen.select`.
pub async fn kontenrahmen_festlegen(
    db: &mut sqlx::PgConnection,
    mandant: Uuid,
    betrieb: Uuid,
    kennung: &str,
    tag: chrono::NaiveDate,
    now: DateTime<Utc>,
) -> Result<(), Error> {
    let ab: Option<chrono::NaiveDate> = sqlx::query_scalar(
        "select gueltig_ab from regelwerk_version where art = 'kontenrahmen' and kennung = $1 and gueltig_ab <= $2
           and (gueltig_bis is null or gueltig_bis >= $2) order by gueltig_ab desc limit 1",
    )
    .bind(kennung)
    .bind(tag)
    .fetch_optional(&mut *db)
    .await?;
    let Some(ab) = ab else {
        let da = kontenrahmen_geladen(db).await?.join(", ");
        return Err(validation(
            format!("no Kontenrahmen {kennung} is loaded for {tag}"),
            format!(
                "Den Kontenrahmen {kennung} gibt es hier für den {} nicht.",
                crate::DE.tag(tag)
            ),
        )
        .next(format!("Choose one of: {da}"))
        .next_de(format!("Wähle einen von: {da}")));
    };
    sqlx::query(
        "insert into kontenplan (mandant_id, betrieb_id, kontenrahmen, kontenrahmen_ab, angelegt_am) values ($1, $2, $3, $4, $5)",
    )
    .bind(mandant)
    .bind(betrieb)
    .bind(kennung)
    .bind(ab)
    .bind(now)
    .execute(&mut *db)
    .await?;
    Ok(())
}

pub struct KontenrahmenWaehlen;

impl Command for KontenrahmenWaehlen {
    const NAME: &'static str = "kontenrahmen.select";
    const DESCRIPTION: &'static str = "Choose the Kontenrahmen of a Betrieb that has none recorded yet (an older Betrieb before its first Buchung). A new Betrieb records it at creation (kontenrahmen in mandant.create or betrieb.create, default skr04); once recorded it cannot change.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KontenrahmenWahl;
    type Output = KontenrahmenGewaehlt;
    async fn handle(p: KontenrahmenWahl, ctx: &mut Ctx) -> Result<KontenrahmenGewaehlt, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let jetzt: Option<String> = sqlx::query_scalar("select kontenrahmen from kontenplan where betrieb_id = $1")
            .bind(b)
            .fetch_optional(ctx.db())
            .await?;
        if jetzt.as_deref() == Some(p.kontenrahmen.as_str()) {
            return Ok(KontenrahmenGewaehlt {
                betrieb_id: b,
                kontenrahmen: p.kontenrahmen,
            });
        }
        // The Kontenrahmen is recorded when the Betrieb is created (or with its first Buchung for
        // an older Betrieb) and never changes; the kennung is checked first.
        let geladen = kontenrahmen_geladen(ctx.db()).await?;
        if !geladen.contains(&p.kontenrahmen) {
            return Err(validation(
                format!("no Kontenrahmen {} is loaded", p.kontenrahmen),
                format!("Den Kontenrahmen {} gibt es hier nicht.", p.kontenrahmen),
            )
            .next(format!("Choose one of: {}", geladen.join(", ")))
            .next_de(format!("Wähle einen von: {}", geladen.join(", "))));
        }
        let gebucht: bool = sqlx::query_scalar("select exists(select 1 from buchung where betrieb_id = $1)")
            .bind(b)
            .fetch_one(ctx.db())
            .await?;
        if jetzt.is_some() || gebucht {
            return Err(Error::new(
                Code::Conflict,
                match &jetzt {
                    Some(k) => format!("the Kontenrahmen of this Betrieb is {k}, recorded when it was created; it cannot change"),
                    None => "the Kontenrahmen of this Betrieb is fixed by its Buchungen; it cannot change".into(),
                },
            )
            .de(match &jetzt {
                Some(k) => format!("Der Kontenrahmen dieses Betriebs ist {k}, festgelegt beim Anlegen; er lässt sich nicht mehr ändern."),
                None => "Der Kontenrahmen dieses Betriebs steht durch seine Buchungen fest; er lässt sich nicht mehr ändern.".into(),
            })
            .next("Another Kontenrahmen needs another Betrieb: betrieb.create with kontenrahmen (without Buchungen yet), or move the data there: export, then import.")
            .next_de("Ein anderer Kontenrahmen braucht einen anderen Betrieb: neuen Betrieb mit diesem Kontenrahmen anlegen, oder die Daten dorthin bringen: Export, dann Import."));
        }
        let (m, heute, now) = (ctx.target.id(), ctx.heute(), ctx.now);
        kontenrahmen_festlegen(ctx.db(), m, b, &p.kontenrahmen, heute, now).await?;
        Ok(KontenrahmenGewaehlt {
            betrieb_id: b,
            kontenrahmen: p.kontenrahmen,
        })
    }
}
