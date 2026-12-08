//! Berater: the Prüfvermerk on a Meldung and the Kanzlei view. A Prüfvermerk is voluntary,
//! bound to the hash of the Meldungsstand it reviewed, never a precondition of the Freigabe and
//! without any request workflow. The Kanzlei view is a list of the Mandanten where the person
//! holds an active Zugriff, with what waits in each; nothing is computed across Mandanten.

use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::liste::{Liste as Seite, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Kind, Scope, Target};
use decuma_core::{MandantId, Uuid};
use decuma_mandant::mandant::MandantRolle;
use decuma_mandant::team::Beruf;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::stand;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Umfang {
    /// The whole Meldung.
    Ganz,
    /// Sales only.
    Umsatz,
    /// Input VAT only.
    Vorsteuer,
}

impl Umfang {
    fn as_str(self) -> &'static str {
        match self {
            Umfang::Ganz => "ganz",
            Umfang::Umsatz => "umsatz",
            Umfang::Vorsteuer => "vorsteuer",
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FesthaltenPayload {
    /// The Meldung, as in its screen (`ustva-2026-03`).
    pub meldung: String,
    /// The `stand_hash` of the Meldung as reviewed (filing.get); refused when the values changed.
    pub hash: String,
    pub umfang: Umfang,
    #[serde(default)]
    #[serde(rename = "comment")]
    pub kommentar: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Pruefvermerk {
    pub id: Uuid,
    pub meldung: String,
    /// The version of the Meldung that was reviewed.
    pub version: i32,
    /// SHA-256 of the reviewed Meldungsstand, hex.
    pub hash: String,
    pub umfang: Umfang,
    #[serde(rename = "comment")]
    pub kommentar: Option<String>,
    pub name: String,
    /// The Beruf as the Berater stated it; always self-declared.
    pub beruf: Option<Beruf>,
    pub beruf_selbst_angegeben: bool,
    /// The Actor that recorded it (the person or their API-Schlüssel).
    pub actor: Value,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    /// The Meldung still has exactly the reviewed values.
    pub gilt_fuer_stand: bool,
}

/// The person behind the Actor: a human, or the person who created the API-Schlüssel.
async fn person(ctx: &mut Ctx) -> Result<Option<Uuid>, Error> {
    Ok(match ctx.actor.clone() {
        Actor::Human { account_id } => Some(account_id.0),
        Actor::ApiSchluessel { id } => {
            sqlx::query_scalar::<_, Option<Uuid>>("select erstellt_von from api_schluessel where id = $1")
                .bind(id)
                .fetch_optional(ctx.db())
                .await?
                .flatten()
        }
        _ => None,
    })
}

fn keine_meldung(meldung: &str) -> Error {
    Error::new(Code::NotFound, format!("no Meldung {meldung} of this Mandant"))
        .de(format!("Eine Meldung {meldung} gibt es bei diesem Mandanten nicht."))
        .next("Open the Meldung from the list of Meldungen (filing.list).")
        .next_de("Öffne die Meldung aus der Liste der Meldungen.")
}

pub struct Festhalten;

impl Command for Festhalten {
    const NAME: &'static str = "pruefvermerk.record";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Record a Prüfvermerk on a Meldung as its Berater: scope (whole Meldung, sales only, input VAT only) and a comment, bound to the hash of the current Meldungsstand. Voluntary; the Freigabe never waits for it. Works with the Berater's own API-Schlüssel.";
    type Payload = FesthaltenPayload;
    type Output = Pruefvermerk;
    async fn handle(p: FesthaltenPayload, ctx: &mut Ctx) -> Result<Pruefvermerk, Error> {
        let berater: Option<(Uuid, String, Option<String>)> = match person(ctx).await? {
            Some(a) => sqlx::query_as(
                "select mitglied, name, beruf from zugriff where mitglied = $1 and zustand = 'erteilt' and art = 'berater'",
            )
            .bind(a)
            .fetch_optional(ctx.db())
            .await?,
            None => None,
        };
        let Some((account, name, beruf)) = berater else {
            return Err(Error::new(
                Code::NotAllowed,
                "a Prüfvermerk is recorded by a Berater of the Mandant",
            )
            .de("Einen Prüfvermerk hält ein Berater des Mandanten fest.")
            .next("The Inhaber invites the reviewing person as Berater in Konto > Team.")
            .next_de("Der Inhaber lädt die prüfende Person unter Konto > Team als Berater ein."));
        };
        if !p.meldung.starts_with("ustva-") {
            return Err(keine_meldung(&p.meldung));
        }
        let s = stand(ctx, &p.meldung).await?;
        if p.hash != hex::encode(&s.b.hash) {
            return Err(Error::new(
                Code::Conflict,
                "the values of the Meldung changed since you reviewed them",
            )
            .de("Die Werte der Meldung haben sich seit deiner Prüfung geändert.")
            .next("Open the Meldung again and review the current values.")
            .next_de("Öffne die Meldung neu und prüfe die aktuellen Werte."));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into pruefvermerk (mandant_id, id, meldung, version, hash, umfang, kommentar, actor, account_id, name, beruf, erstellt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&p.meldung)
        .bind(s.nummer)
        .bind(&s.b.hash)
        .bind(p.umfang.as_str())
        .bind(p.kommentar.as_deref().map(str::trim).filter(|k| !k.is_empty()))
        .bind(sqlx::types::Json(&ctx.actor))
        .bind(account)
        .bind(&name)
        .bind(&beruf)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        let mut v = liste(ctx, &p.meldung).await?;
        v.retain(|x| x.id == id);
        v.pop().ok_or_else(|| crate::internal("pruefvermerk"))
    }
}

/// Every Prüfvermerk of a Meldung, newest first, with whether it still covers the current values.
async fn liste(ctx: &mut Ctx, meldung: &str) -> Result<Vec<Pruefvermerk>, Error> {
    if !meldung.starts_with("ustva-") {
        return Err(keine_meldung(meldung));
    }
    let jetzt = stand(ctx, meldung).await?.b.hash;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(
        Uuid,
        i32,
        Vec<u8>,
        String,
        Option<String>,
        Value,
        String,
        Option<String>,
        DateTime<Utc>,
    )> = sqlx::query_as(
        "select id, version, hash, umfang, kommentar, actor, name, beruf, erstellt_am from pruefvermerk
             where meldung = $1 order by erstellt_am desc, id",
    )
    .bind(meldung)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(
            |(id, version, hash, umfang, kommentar, actor, name, beruf, erstellt_am)| {
                Ok(Pruefvermerk {
                    id,
                    meldung: meldung.into(),
                    version,
                    gilt_fuer_stand: hash == jetzt,
                    hash: hex::encode(&hash),
                    umfang: serde_json::from_value(Value::String(umfang)).map_err(crate::internal)?,
                    kommentar,
                    name,
                    beruf: beruf.as_deref().and_then(Beruf::parse),
                    beruf_selbst_angegeben: true,
                    actor,
                    erstellt_am,
                })
            },
        )
        .collect()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "PruefvermerkMeldungPayload")]
#[serde(deny_unknown_fields)]
pub struct MeldungPayload {
    pub meldung: String,
}

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "pruefvermerk.list";
    const DESCRIPTION: &'static str = "The Prüfvermerke of a Meldung, newest first: who, Beruf (self-declared), scope, comment, and whether it covers the current values.";
    const KIND: Kind = Kind::Query;
    type Payload = MeldungPayload;
    type Output = Vec<Pruefvermerk>;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<Vec<Pruefvermerk>, Error> {
        liste(ctx, &p.meldung).await
    }
}

// ---------- Kanzlei ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct NaechsteFrist {
    pub meldung: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "due_on", alias = "abgabe_bis")]
    pub abgabe_bis: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KanzleiZeile {
    pub mandant_id: MandantId,
    #[serde(rename = "display_name")]
    pub anzeigename: String,
    /// How you reach the Mandant: inhaber, teammitglied or berater.
    #[serde(rename = "kind")]
    pub art: MandantRolle,
    pub beruf: Option<Beruf>,
    /// Since when: the Zugriff was granted, or the Mandant created for its Inhaber.
    #[serde(rename = "access_since")]
    pub zugriff_seit: DateTime<Utc>,
    #[serde(rename = "questions_open")]
    pub rueckfragen_offen: i64,
    /// Voranmeldungen of ended periods, not transmitted, without a Prüfvermerk on their current
    /// values; 0 for the Inhaber.
    pub meldungen_ohne_pruefvermerk: i64,
    /// The earliest Frist of a Meldung not transmitted yet (also a passed one).
    pub naechste_frist: Option<NaechsteFrist>,
    /// A household (Haushalt); otherwise a business (Unternehmen).
    pub household: bool,
    /// The Kunde: on a Mandant you hold, its client label (`mandant.set_client`); on one you reach
    /// through a Zugriff, the Account it belongs to.
    pub client: Option<String>,
    /// You may manage the Mandant's team and Zugriffe page: the Inhaber, or a Zugriff with
    /// Verwalten that is not switched to "Nur lesen".
    pub manages: bool,
}

pub use decuma_commands::chain::Leer;

/// What waits in the Mandant of the transaction for the person: Voranmeldungen without a
/// Prüfvermerk (counted only with `pruefvermerk`) and the next Frist.
async fn wartet(ctx: &mut Ctx, pruefvermerk: bool) -> Result<(i64, Option<NaechsteFrist>), Error> {
    let q = Listenabfrage {
        filter: [(
            "state".to_string(),
            vec!["entwurf".into(), "freigegeben".into(), "berichtigung_noetig".into()],
        )]
        .into(),
        pro_seite: Some(500),
        ..Default::default()
    };
    let zeilen = <crate::befehle::Liste as Command>::handle(q, ctx).await?.liste.zeilen;
    let heute = ctx.heute();
    let mut ohne = 0;
    // Voranmeldungen only: the list also carries the Zusammenfassenden Meldungen, which take no
    // Prüfvermerk here (and whose Meldungsstand `stand` does not compute).
    for z in zeilen
        .iter()
        .filter(|z| pruefvermerk && z.bis < heute && z.meldung.starts_with("ustva-"))
    {
        // ponytail: the Meldungsstand is computed a second time; a hash on the list row saves it.
        let hash = stand(ctx, &z.meldung).await?.b.hash;
        let gedeckt: bool =
            sqlx::query_scalar("select exists(select 1 from pruefvermerk where meldung = $1 and hash = $2)")
                .bind(&z.meldung)
                .bind(&hash)
                .fetch_one(ctx.db())
                .await?;
        ohne += i64::from(!gedeckt);
    }
    let frist = zeilen
        .iter()
        .filter_map(|z| z.frist.as_ref().map(|f| (f.abgabe_bis, z)))
        .min_by_key(|(d, _)| *d)
        .map(|(abgabe_bis, z)| NaechsteFrist {
            meldung: z.meldung.clone(),
            bezeichnung: z.bezeichnung.clone(),
            abgabe_bis,
        });
    Ok((ohne, frist))
}

/// Sets the transaction to the Mandant `m`.
async fn zu(ctx: &mut Ctx, m: MandantId) -> Result<(), Error> {
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(m.to_string())
        .execute(ctx.db())
        .await?;
    ctx.target = Target::Mandant(m);
    Ok(())
}

/// The row of Mandant `m` for `account`, without what waits in its Meldungen ([`warten`]); none
/// without an active access (a revoked Zugriff shows nothing).
async fn zeile(ctx: &mut Ctx, account: Uuid, m: Uuid) -> Result<Option<KanzleiZeile>, Error> {
    zu(ctx, MandantId(m)).await?;
    let Some(seite) = decuma_mandant::mandant::seite(ctx, account).await? else {
        return Ok(None);
    };
    let (anzeigename, erstellt_am): (String, DateTime<Utc>) =
        sqlx::query_as("select anzeigename, erstellt_am from mandant")
            .fetch_one(ctx.db())
            .await?;
    let (beruf, seit, lohn) = match seite.rolle {
        MandantRolle::Inhaber => (None, erstellt_am, true),
        _ => {
            let (beruf, seit, lohn): (Option<String>, DateTime<Utc>, bool) = sqlx::query_as(
                "select beruf, erteilt_am, coalesce((rechte->>'lohn')::boolean, false) from zugriff
                 where mitglied = $1 and zustand = 'erteilt'",
            )
            .bind(account)
            .fetch_one(ctx.db())
            .await?;
            (beruf, seit, lohn)
        }
    };
    // Counted with the rights of the Zugriff: payroll Rückfragen only with "Sieht Lohn".
    let arten: Vec<String> = sqlx::query_scalar("select art from rueckfrage where zustand = 'offen'")
        .fetch_all(ctx.db())
        .await?;
    let rueckfragen_offen = arten
        .iter()
        .filter(|a| lohn || !decuma_mandant::richtlinie::ist_lohn(a))
        .count() as i64;
    Ok(Some(KanzleiZeile {
        mandant_id: MandantId(m),
        anzeigename,
        art: seite.rolle,
        beruf: beruf.as_deref().and_then(Beruf::parse),
        zugriff_seit: seit,
        rueckfragen_offen,
        meldungen_ohne_pruefvermerk: 0,
        naechste_frist: None,
        household: seite.haushalt,
        client: seite.kunde,
        manages: seite.verwaltet,
    }))
}

/// Fills in what waits in the Meldungen of the row's Mandant. Never read as zero: a refusal here is
/// reported, not counted as "nothing waits" (a Mandant without a Voranmeldungszeitraum lists no
/// Meldung and so has none).
async fn warten(ctx: &mut Ctx, z: &mut KanzleiZeile) -> Result<(), Error> {
    zu(ctx, z.mandant_id).await?;
    (z.meldungen_ohne_pruefvermerk, z.naechste_frist) = wartet(ctx, z.art != MandantRolle::Inhaber).await?;
    Ok(())
}

pub struct Kanzlei;

impl Command for Kanzlei {
    const NAME: &'static str = "advisor_firm.list";
    const DESCRIPTION: &'static str = "The Kanzlei view: every Mandant where you hold an active Zugriff, with what waits there (open questions, Voranmeldungen without a Prüfvermerk, the next Frist). A list only; open a Mandant to work in it. With an API-Schlüssel: the row of the key's Mandant only. Every Mandant of your Account, also those you hold, with search and filters: mandant.overview.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    type Payload = Leer;
    type Output = Vec<KanzleiZeile>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<KanzleiZeile>, Error> {
        let account = ctx.target.id();
        // An API-Schlüssel belongs to one Mandant: it sees only that row (I-01); its row is
        // visible only under its own Mandant.
        let schluessel = match ctx.actor {
            Actor::ApiSchluessel { id } => Some(id),
            _ => None,
        };
        let ids: Vec<Uuid> =
            sqlx::query_scalar("select mandant from account_mandant where art = 'zugriff' order by mandant")
                .fetch_all(ctx.db())
                .await?;
        let mut out = vec![];
        for m in ids {
            zu(ctx, MandantId(m)).await?;
            if let Some(k) = schluessel {
                let eigener: bool = sqlx::query_scalar("select exists(select 1 from api_schluessel where id = $1)")
                    .bind(k)
                    .fetch_one(ctx.db())
                    .await?;
                if !eigener {
                    continue;
                }
            }
            let Some(mut z) = zeile(ctx, account, m).await? else {
                continue;
            };
            if z.art == MandantRolle::Inhaber {
                continue;
            }
            warten(ctx, &mut z).await?;
            out.push(z);
        }
        out.sort_by(|a, b| a.anzeigename.cmp(&b.anzeigename));
        Ok(out)
    }
}

const UEBERSICHT: Spalten = Spalten {
    text: &["display_name", "client"],
    datum: None,
    kategorien: &["household", "client", "kind"],
    sortierbar: &["display_name", "client"],
    csv: None,
};

/// "Alle Mandanten": every Mandant of the Account, held or reached through a Zugriff, in one list.
pub struct Uebersicht;

impl Command for Uebersicht {
    const NAME: &'static str = "mandant.overview";
    const DESCRIPTION: &'static str = "Every Mandant of your Account, those you hold and those you reach through a Zugriff, with its kind (household or business), its Kunde (your client label, or the Account a Mandant of a Zugriff belongs to) and what waits there (open questions; for a Zugriff also Voranmeldungen without a Prüfvermerk; the next Frist). Search over name and Kunde; filter by household, client and kind. A list only; open a Mandant to work in it.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    const COLUMNS: Option<&'static Spalten> = Some(&UEBERSICHT);
    type Payload = Listenabfrage;
    type Output = Seite<KanzleiZeile>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Seite<KanzleiZeile>, Error> {
        let account = ctx.target.id();
        let ids: Vec<Uuid> = sqlx::query_scalar("select mandant from account_mandant order by mandant")
            .fetch_all(ctx.db())
            .await?;
        let mut alle = vec![];
        for m in ids {
            alle.extend(zeile(ctx, account, m).await?);
        }
        alle.sort_by(|a, b| a.anzeigename.cmp(&b.anzeigename));
        // What waits only for the rows of the page: it reads every open Meldung of a Mandant.
        let mut l = q.anwenden(alle, &UEBERSICHT)?;
        for z in &mut l.zeilen {
            warten(ctx, z).await?;
        }
        Ok(l)
    }
}
