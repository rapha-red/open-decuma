//! Team and Zugriffe (ADR 0030): the Inhaber invites another Account to the Mandant with a set of
//! capabilities, changes them at any time, switches them off at once ("Nur lesen") and revokes
//! the Zugriff. Admission and the capability check are in the policy (`richtlinie`).

use chrono::{DateTime, Duration, Utc};
use decuma_commands::liste::{Liste as Liste_, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Kind, Scope, Sprache, Target};
use decuma_core::{AccountId, MandantId, Uuid};
use decuma_ports::{Nachricht, Postausgang};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::account::normalise_email;
use crate::richtlinie::{Rechte, zugriff_rechte};
use crate::{Einstellungen, internal, parse_token, random_secret, sha256, token};

fn human(actor: &Actor) -> Result<AccountId, Error> {
    match actor {
        Actor::Human { account_id } => Ok(*account_id),
        _ => Err(Error::new(Code::NotAllowed, "only a person can do this").de("Das kann nur ein Mensch.")),
    }
}

/// The words of the team table: "verwaltet" or "arbeitet mit", "gibt frei"; "nur lesen".
fn rechte_text(r: &Rechte, nur_lesen: bool, s: Sprache) -> String {
    if nur_lesen {
        return s.pick("read only", "nur lesen").into();
    }
    let mut w = vec![if r.verwalten {
        s.pick("manages", "verwaltet")
    } else {
        s.pick("works with the books", "arbeitet mit")
    }];
    if r.freigabe {
        w.push(s.pick("releases", "gibt frei"));
    }
    w.join(", ")
}

/// The kind of a Zugriff: a team member, or a Berater from outside who works with the same
/// switches, never with the Freigabe, and can record a Prüfvermerk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Zugriffsart {
    #[default]
    Teammitglied,
    Berater,
}

impl Zugriffsart {
    pub fn as_str(self) -> &'static str {
        match self {
            Zugriffsart::Teammitglied => "teammitglied",
            Zugriffsart::Berater => "berater",
        }
    }
    fn parse(s: &str) -> Self {
        if s == "berater" {
            Zugriffsart::Berater
        } else {
            Zugriffsart::Teammitglied
        }
    }
}

/// The Beruf a Berater states: shown on the Prüfvermerk as self-declared, limits nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Beruf {
    Steuerberater,
    Wirtschaftspruefer,
    Rechtsanwalt,
    Buchhalter,
}

impl Beruf {
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(Value::String(s.into())).ok()
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Beruf::Steuerberater => "steuerberater",
            Beruf::Wirtschaftspruefer => "wirtschaftspruefer",
            Beruf::Rechtsanwalt => "rechtsanwalt",
            Beruf::Buchhalter => "buchhalter",
        }
    }
}

fn kein_freigaberecht() -> Error {
    Error::new(
        Code::Validation,
        "a Berater never gives the Freigabe; only a person of the Mandant does",
    )
    .de("Ein Berater gibt keine Freigabe; die gibt nur eine Person des Mandanten.")
    .next("Leave freigabe off, or invite the person as a team member of the Mandant.")
    .next_de("Lass die Freigabe aus, oder lade die Person als Teammitglied ein.")
}

/// The ceiling of persons: the Inhaber and open invitations count; lowering it removes no one.
async fn obergrenze_pruefen(ctx: &mut Ctx) -> Result<(), Error> {
    let (max, gehostet) = {
        let e = ctx.services.get::<Einstellungen>()?;
        (e.personen_max, e.gehostet)
    };
    if let Some(max) = max
        && personen(ctx).await? >= max
    {
        let (mehr, mehr_de) = if gehostet {
            ("or write to us for more", "oder schreib uns")
        } else {
            (
                "or ask the operator of this installation for more",
                "oder frag den Betreiber dieser Installation nach mehr",
            )
        };
        return Err(Error::new(
            Code::Conflict,
            format!("this installation allows {max} persons per Mandant, the Inhaber and open invitations included"),
        )
        .de(format!(
            "Hier sind {max} Personen möglich, der Inhaber und offene Einladungen mitgezählt."
        ))
        .next(format!("Revoke a Zugriff or withdraw an invitation first, {mehr}."))
        .next_de(format!(
            "Entziehe zuerst einen Zugriff oder ziehe eine Einladung zurück, {mehr_de}."
        )));
    }
    Ok(())
}

async fn personen(ctx: &mut Ctx) -> Result<i64, Error> {
    Ok(sqlx::query_scalar(
        "select 1 + (select count(*) from zugriff where zustand = 'erteilt')
                  + (select count(*) from einladung where angenommen_am is null and zurueckgezogen_am is null and laeuft_ab_am > $1)",
    )
    .bind(ctx.now)
    .fetch_one(ctx.db())
    .await?)
}

async fn zuletzt_aktiv(ctx: &mut Ctx, account: Uuid) -> Result<Option<DateTime<Utc>>, Error> {
    Ok(sqlx::query_scalar(
        "select max(at) from command_log where actor->>'kind' = 'human' and actor->>'account_id' = $1",
    )
    .bind(account.to_string())
    .fetch_one(ctx.db())
    .await?)
}

// ---------- Zugriff ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zugriff {
    #[serde(rename = "access_id")]
    pub zugriff_id: Uuid,
    pub account_id: Uuid,
    pub name: String,
    pub email: String,
    #[serde(rename = "permissions")]
    pub rechte: Rechte,
    pub nur_lesen: bool,
    #[serde(rename = "kind")]
    pub art: Zugriffsart,
    /// The self-declared Beruf of a Berater.
    pub beruf: Option<Beruf>,
    /// erteilt or widerrufen.
    #[serde(rename = "state")]
    pub zustand: String,
    pub erteilt_am: DateTime<Utc>,
    pub widerrufen_am: Option<DateTime<Utc>>,
    pub zuletzt_aktiv: Option<DateTime<Utc>>,
}

type ZRow = (
    Uuid,
    Uuid,
    String,
    String,
    Value,
    bool,
    String,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    String,
    Option<String>,
);

const ZSPALTEN: &str = "id, mitglied, name, email, rechte, nur_lesen, zustand, erteilt_am, widerrufen_am, art, beruf";

async fn zugriff(ctx: &mut Ctx, id: Uuid) -> Result<Zugriff, Error> {
    let r: Option<ZRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select {ZSPALTEN} from zugriff where id = $1"
    )))
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    let (zugriff_id, account_id, name, email, rechte, nur_lesen, zustand, erteilt_am, widerrufen_am, art, beruf) =
        r.ok_or_else(|| Error::new(Code::NotFound, "no such Zugriff").de("Diesen Zugriff gibt es nicht."))?;
    Ok(Zugriff {
        zuletzt_aktiv: zuletzt_aktiv(ctx, account_id).await?,
        zugriff_id,
        account_id,
        name,
        email,
        rechte: serde_json::from_value(rechte).map_err(internal)?,
        nur_lesen,
        art: Zugriffsart::parse(&art),
        beruf: beruf.as_deref().and_then(Beruf::parse),
        zustand,
        erteilt_am,
        widerrufen_am,
    })
}

async fn erteilter(ctx: &mut Ctx, id: Uuid) -> Result<Zugriff, Error> {
    let z = zugriff(ctx, id).await?;
    if z.zustand != "erteilt" {
        return Err(Error::new(Code::Conflict, "this Zugriff was revoked")
            .de("Dieser Zugriff wurde entzogen.")
            .next("Invite the person again (access.invite).")
            .next_de("Lade die Person neu ein."));
    }
    Ok(z)
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Teamzeile {
    pub id: Uuid,
    /// inhaber, teammitglied, berater or einladung.
    #[serde(rename = "kind")]
    pub art: String,
    /// The self-declared Beruf of a Berater, also on an invitation of one.
    pub beruf: Option<Beruf>,
    pub name: String,
    pub email: String,
    #[serde(rename = "permissions_text")]
    pub rechte_text: String,
    #[serde(rename = "permissions")]
    pub rechte: Option<Rechte>,
    pub nur_lesen: bool,
    /// erteilt, widerrufen; for an invitation offen or abgelaufen.
    #[serde(rename = "state")]
    pub zustand: String,
    pub zuletzt_aktiv: Option<DateTime<Utc>>,
    #[serde(rename = "expires_at", alias = "laeuft_ab_am")]
    pub laeuft_ab_am: Option<DateTime<Utc>>,
}

const TEAM_SPALTEN: Spalten = Spalten {
    text: &["name", "email"],
    datum: None,
    kategorien: &["kind", "state"],
    sortierbar: &["name", "zuletzt_aktiv"],
    csv: None,
};

pub use decuma_commands::chain::Leer;

/// Konto > Team: the Inhaber, the Zugriffe and the open invitations in one table.
pub struct TeamListe;

impl Command for TeamListe {
    const NAME: &'static str = "team.list";
    const DESCRIPTION: &'static str =
        "The team of the Mandant: the Inhaber, every Zugriff and the open invitations, with rights and last activity.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&TEAM_SPALTEN);
    type Payload = Listenabfrage;
    type Output = Liste_<Teamzeile>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste_<Teamzeile>, Error> {
        let mut out = vec![];
        let inhaber: Option<Uuid> = sqlx::query_scalar("select inhaber_account_id from mandant")
            .fetch_one(ctx.db())
            .await?;
        if let Some(i) = inhaber {
            sqlx::query("select set_config('decuma.account_id', $1, true)")
                .bind(i.to_string())
                .execute(ctx.db())
                .await?;
            let (email, name): (String, Option<String>) =
                sqlx::query_as("select email, anzeigename from account where account_id = $1")
                    .bind(i)
                    .fetch_optional(ctx.db())
                    .await?
                    .unwrap_or_default();
            out.push(Teamzeile {
                id: i,
                art: "inhaber".into(),
                name: name.unwrap_or_else(|| email.clone()),
                email,
                rechte_text: ctx.sprache.pick("Everything", "Alles").into(),
                rechte: None,
                beruf: None,
                nur_lesen: false,
                zustand: "erteilt".into(),
                zuletzt_aktiv: zuletzt_aktiv(ctx, i).await?,
                laeuft_ab_am: None,
            });
        }
        // The former Zugriff of a person who became Inhaber is not a row of its own.
        let ids: Vec<Uuid> =
            sqlx::query_scalar("select id from zugriff where mitglied is distinct from $1 order by erteilt_am")
                .bind(inhaber)
                .fetch_all(ctx.db())
                .await?;
        for id in ids {
            let z = zugriff(ctx, id).await?;
            out.push(Teamzeile {
                id,
                art: z.art.as_str().into(),
                beruf: z.beruf,
                rechte_text: rechte_text(&z.rechte, z.nur_lesen, ctx.sprache),
                name: z.name,
                email: z.email,
                rechte: Some(z.rechte),
                nur_lesen: z.nur_lesen,
                zustand: z.zustand,
                zuletzt_aktiv: z.zuletzt_aktiv,
                laeuft_ab_am: None,
            });
        }
        #[allow(clippy::type_complexity)]
        let einladungen: Vec<(Uuid, String, Value, DateTime<Utc>, Option<String>)> = sqlx::query_as(
            "select id, email, rechte, laeuft_ab_am, beruf from einladung
             where angenommen_am is null and zurueckgezogen_am is null order by erstellt_am",
        )
        .fetch_all(ctx.db())
        .await?;
        for (id, email, rechte, bis, beruf) in einladungen {
            let rechte: Rechte = serde_json::from_value(rechte).map_err(internal)?;
            out.push(Teamzeile {
                id,
                art: "einladung".into(),
                beruf: beruf.as_deref().and_then(Beruf::parse),
                name: email.clone(),
                email,
                rechte_text: rechte_text(&rechte, false, ctx.sprache),
                rechte: Some(rechte),
                nur_lesen: false,
                zustand: if bis > ctx.now { "offen" } else { "abgelaufen" }.into(),
                zuletzt_aktiv: None,
                laeuft_ab_am: Some(bis),
            });
        }
        q.anwenden(out, &TEAM_SPALTEN)
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZugriffId {
    #[serde(rename = "access_id")]
    pub zugriff_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct VerlaufEintrag {
    pub seq: i64,
    pub at: DateTime<Utc>,
    pub command: String,
    /// What the Command did, in words (a person never reads the Command name).
    pub satz: String,
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ZugriffDetail {
    #[serde(flatten)]
    pub zugriff: Zugriff,
    /// What the person did in the Mandant (newest first, at most 100).
    #[serde(rename = "history")]
    pub verlauf: Vec<VerlaufEintrag>,
}

pub struct ZugriffLesen;

impl Command for ZugriffLesen {
    const NAME: &'static str = "access.get";
    const DESCRIPTION: &'static str = "One Zugriff with its rights and what the person did in the Mandant.";
    const KIND: Kind = Kind::Query;
    type Payload = ZugriffId;
    type Output = ZugriffDetail;
    async fn handle(p: ZugriffId, ctx: &mut Ctx) -> Result<ZugriffDetail, Error> {
        let z = zugriff(ctx, p.zugriff_id).await?;
        let rows: Vec<(i64, DateTime<Utc>, String, Option<String>)> = sqlx::query_as(
            "select seq, at, command, begruendung from command_log
             where actor->>'kind' = 'human' and actor->>'account_id' = $1 order by seq desc limit 100",
        )
        .bind(z.account_id.to_string())
        .fetch_all(ctx.db())
        .await?;
        Ok(ZugriffDetail {
            zugriff: z,
            verlauf: rows
                .into_iter()
                .map(|(seq, at, command, begruendung)| VerlaufEintrag {
                    seq,
                    at,
                    satz: decuma_commands::bezeichnung::bezeichnung_oder_aktion(&command, ctx.sprache).into(),
                    command,
                    begruendung,
                })
                .collect(),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RechtePayload {
    #[serde(rename = "access_id")]
    pub zugriff_id: Uuid,
    #[serde(rename = "permissions")]
    pub rechte: Rechte,
}

pub struct RechteSetzen;

impl Command for RechteSetzen {
    const NAME: &'static str = "access.set_permissions";
    const STEP_UP: bool = true;
    const DESCRIPTION: &'static str = "Change the capabilities of a Zugriff; they apply from the next request.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    type Payload = RechtePayload;
    type Output = Zugriff;
    async fn handle(p: RechtePayload, ctx: &mut Ctx) -> Result<Zugriff, Error> {
        let z = erteilter(ctx, p.zugriff_id).await?;
        if z.art == Zugriffsart::Berater && p.rechte.freigabe {
            return Err(kein_freigaberecht());
        }
        sqlx::query("update zugriff set rechte = $2 where id = $1")
            .bind(p.zugriff_id)
            .bind(json!(p.rechte))
            .execute(ctx.db())
            .await?;
        if p.rechte.freigabe && !z.rechte.freigabe {
            ctx.warn(
                "release_permission_granted",
                "This person may now release Meldungen, which are then transmitted; the Freigabe binds the Mandant.",
                "Diese Person darf jetzt Meldungen freigeben, die dann übermittelt werden; die Freigabe bindet dich.",
            );
        }
        zugriff(ctx, p.zugriff_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NurLesenPayload {
    #[serde(rename = "access_id")]
    pub zugriff_id: Uuid,
    pub nur_lesen: bool,
}

pub struct NurLesen;

impl Command for NurLesen {
    const NAME: &'static str = "access.set_read_only";
    const DESCRIPTION: &'static str =
        "Switch every capability of a Zugriff off in one step (true), or restore them as they were (false).";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    type Payload = NurLesenPayload;
    type Output = Zugriff;
    async fn handle(p: NurLesenPayload, ctx: &mut Ctx) -> Result<Zugriff, Error> {
        erteilter(ctx, p.zugriff_id).await?;
        sqlx::query("update zugriff set nur_lesen = $2 where id = $1")
            .bind(p.zugriff_id)
            .bind(p.nur_lesen)
            .execute(ctx.db())
            .await?;
        zugriff(ctx, p.zugriff_id).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Entzogen {
    #[serde(rename = "access_id")]
    pub zugriff_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
    pub schluessel_widerrufen: u64,
}

/// Ends a Zugriff of the Mandant the transaction is set to: revoked, the person's API-Schlüssel of
/// the Mandant revoked, the link to the Mandant removed. Returns the number of keys revoked.
async fn entziehen(ctx: &mut Ctx, zugriff_id: Uuid, account: AccountId) -> Result<u64, Error> {
    sqlx::query("update zugriff set zustand = 'widerrufen', widerrufen_am = $2 where id = $1")
        .bind(zugriff_id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    let n =
        sqlx::query("update api_schluessel set widerrufen_am = $2 where erstellt_von = $1 and widerrufen_am is null")
            .bind(account.0)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?
            .rows_affected();
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(account.to_string())
        .execute(ctx.db())
        .await?;
    sqlx::query("delete from account_mandant where account_id = $1 and mandant = $2")
        .bind(account.0)
        .bind(ctx.target.id())
        .execute(ctx.db())
        .await?;
    Ok(n)
}

/// The person leaves a Mandant they hold a Zugriff to (their Account is deleted): the Zugriff ends
/// as by `access.revoke`, logged in the Mandant's chain. The target stays the Account.
pub(crate) async fn zugriff_beenden(ctx: &mut Ctx, mandant: MandantId, account: AccountId) -> Result<(), Error> {
    let zurueck = ctx.target;
    ctx.set_target(Target::Mandant(mandant)).await?;
    let id: Option<Uuid> = sqlx::query_scalar("select id from zugriff where mitglied = $1 and zustand = 'erteilt'")
        .bind(account.0)
        .fetch_optional(ctx.db())
        .await?;
    let n = match id {
        Some(id) => entziehen(ctx, id, account).await?,
        None => 0,
    };
    ctx.set_target(zurueck).await?;
    if let Some(id) = id {
        let ergebnis = json!({ "access_id": id, "state": "widerrufen", "keys_revoked": n });
        ctx.log_in(
            Target::Mandant(mandant),
            "access.revoke",
            &json!({ "access_id": id }),
            &ergebnis,
        )
        .await?;
    }
    Ok(())
}

pub struct Entziehen;

impl Command for Entziehen {
    const NAME: &'static str = "access.revoke";
    const STEP_UP: bool = true;
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Revoke a Zugriff: the person's next request on the Mandant is refused and their API-Schlüssel of the Mandant stop working; what they did stays in the history.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    type Payload = ZugriffId;
    type Output = Entzogen;
    async fn handle(p: ZugriffId, ctx: &mut Ctx) -> Result<Entzogen, Error> {
        let z = erteilter(ctx, p.zugriff_id).await?;
        let n = entziehen(ctx, p.zugriff_id, AccountId(z.account_id)).await?;
        Ok(Entzogen {
            zugriff_id: p.zugriff_id,
            zustand: "widerrufen".into(),
            schluessel_widerrufen: n,
        })
    }
}

/// "Zugriff abgeben": a person ends their own Zugriff on the Mandant, as `access.revoke` would.
/// The Inhaber is notified (Event `access.left`) and can invite the person again.
pub struct Verlassen;

impl Command for Verlassen {
    const NAME: &'static str = "access.leave";
    const DESCRIPTION: &'static str = "Give up your own Zugriff on this Mandant (team member or Berater): you can no longer open it, your API-Schlüssel of the Mandant stop working, what you did stays in the history. The Inhaber is notified and can invite you again. The Inhaber cannot leave: transfer the ownership first (ownership.transfer).";
    const FUER_TEAM: bool = true;
    const ANHALTEN: bool = true;
    type Payload = Leer;
    type Output = Entzogen;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Entzogen, Error> {
        let a = human(&ctx.actor)?;
        let z: Option<(Uuid, String)> =
            sqlx::query_as("select id, name from zugriff where mitglied = $1 and zustand = 'erteilt'")
                .bind(a.0)
                .fetch_optional(ctx.db())
                .await?;
        let (id, name) = z.ok_or_else(|| {
            Error::new(Code::NotAllowed, "you hold no Zugriff on this Mandant to give up")
                .de("Du hast keinen Zugriff auf diesen Mandanten, den du abgeben könntest.")
                .next("As Inhaber, transfer the ownership first (ownership.transfer) or delete the Mandant.")
                .next_de("Als Inhaber überträgst du zuerst die Inhaberschaft oder löschst den Mandanten.")
        })?;
        let n = entziehen(ctx, id, a).await?;
        ctx.emit("access.left", json!({ "access_id": id, "account_id": a, "name": name }));
        Ok(Entzogen {
            zugriff_id: id,
            zustand: "widerrufen".into(),
            schluessel_widerrufen: n,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Uebertragen {
    /// The new Inhaber.
    pub account_id: Uuid,
    /// The Zugriff of the former Inhaber: Verwalten, Sieht Lohn, no Freigabe.
    #[serde(rename = "access_id")]
    pub zugriff_id: Uuid,
}

/// "Inhaberschaft übertragen" (architecture section 12): only to a team member whose
/// Zugriff is accepted and active, at once, with the second factor. The former Inhaber stays as a
/// team member with Verwalten and without the Freigabe; the new Inhaber decides from then on.
pub struct InhaberschaftUebertragen;

impl Command for InhaberschaftUebertragen {
    const NAME: &'static str = "ownership.transfer";
    const DESCRIPTION: &'static str = "Transfer the ownership of the Mandant to a team member with an accepted Zugriff, at once. You stay as a team member with Verwalten, without the Freigabe. Needs the second factor; only the Inhaber.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    type Payload = ZugriffId;
    type Output = Uebertragen;
    async fn handle(p: ZugriffId, ctx: &mut Ctx) -> Result<Uebertragen, Error> {
        let ich = human(&ctx.actor)?;
        let z = zugriff(ctx, p.zugriff_id).await.map_err(|_| nur_teammitglied())?;
        if z.zustand != "erteilt" || z.nur_lesen {
            return Err(nur_teammitglied());
        }
        // A Berater works for the Mandant from outside and never holds it.
        if z.art == Zugriffsart::Berater {
            return Err(Error::new(Code::Conflict, "the ownership does not go to a Berater")
                .de("Die Inhaberschaft geht nicht an einen Berater.")
                .next("Choose a team member of the Mandant.")
                .next_de("Wähle ein Teammitglied des Mandanten."));
        }
        sqlx::query("select set_config('decuma.account_id', $1, true)")
            .bind(ich.0.to_string())
            .execute(ctx.db())
            .await?;
        let alt: (String, Option<String>) =
            sqlx::query_as("select email, anzeigename from account where account_id = $1")
                .bind(ich.0)
                .fetch_one(ctx.db())
                .await?;
        sqlx::query("update mandant set inhaber_account_id = $1")
            .bind(z.account_id)
            .execute(ctx.db())
            .await?;
        sqlx::query("update zugriff set zustand = 'widerrufen', widerrufen_am = $2 where id = $1")
            .bind(z.zugriff_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        let zugriff_id = Uuid::new_v4();
        sqlx::query(
            "insert into zugriff (mandant_id, id, mitglied, name, email, rechte, zustand, erteilt_am)
             values ($1, $2, $3, $4, $5, $6, 'erteilt', $7)",
        )
        .bind(ctx.target.id())
        .bind(zugriff_id)
        .bind(ich.0)
        .bind(alt.1.unwrap_or_else(|| alt.0.clone()))
        .bind(normalise_email(&alt.0))
        .bind(json!(Rechte {
            lohn: true,
            ..Rechte::STANDARD
        }))
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        for (account, art) in [(ich.0, "zugriff"), (z.account_id, "inhaber")] {
            sqlx::query("select set_config('decuma.account_id', $1, true)")
                .bind(account.to_string())
                .execute(ctx.db())
                .await?;
            sqlx::query("update account_mandant set art = $3 where account_id = $1 and mandant = $2")
                .bind(account)
                .bind(ctx.target.id())
                .bind(art)
                .execute(ctx.db())
                .await?;
        }
        Ok(Uebertragen {
            account_id: z.account_id,
            zugriff_id,
        })
    }
}

fn nur_teammitglied() -> Error {
    Error::new(
        Code::Conflict,
        "the ownership goes only to a team member who accepted the invitation and whose Zugriff is active",
    )
    .de("Die Inhaberschaft geht nur an ein Teammitglied, das die Einladung angenommen hat und dessen Zugriff aktiv ist.")
    .next("Choose a team member from the team list; a pending invitation is accepted first.")
    .next_de("Wähle ein Teammitglied aus dem Team; eine offene Einladung muss erst angenommen werden.")
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Meiner {
    /// inhaber, teammitglied or berater.
    #[serde(rename = "kind")]
    pub art: String,
    pub beruf: Option<Beruf>,
    pub mandant_anzeigename: String,
    /// The capabilities in effect (all for the Inhaber).
    #[serde(rename = "permissions")]
    pub rechte: Rechte,
    pub freigabe_erlaubt: bool,
    /// The areas of the app not offered on this Mandant (`installation.links` `nicht_angeboten`
    /// as the policy narrows it for you here).
    pub not_offered: Vec<String>,
}

/// The quiet line of the shell: which Mandant and whether the Zugriff allows a Freigabe.
pub struct ZugriffMeiner;

impl Command for ZugriffMeiner {
    const NAME: &'static str = "access.mine";
    const DESCRIPTION: &'static str =
        "Your own access to this Mandant: Inhaber or team member, with the capabilities in effect.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Meiner;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Meiner, Error> {
        let account = human(&ctx.actor)?;
        let (name, inhaber): (String, Option<Uuid>) =
            sqlx::query_as("select anzeigename, inhaber_account_id from mandant")
                .fetch_one(ctx.db())
                .await?;
        let (art, beruf, rechte) = if inhaber == Some(account.0) {
            ("inhaber".to_string(), None, Rechte::ALLE)
        } else {
            let (art, beruf): (String, Option<String>) =
                sqlx::query_as("select art, beruf from zugriff where mitglied = $1 and zustand = 'erteilt'")
                    .bind(account.0)
                    .fetch_optional(ctx.db())
                    .await?
                    .unwrap_or_else(|| ("teammitglied".into(), None));
            (
                art,
                beruf.as_deref().and_then(Beruf::parse),
                zugriff_rechte(ctx.db(), account.0).await?.unwrap_or_default(),
            )
        };
        let areas = ctx
            .services
            .get::<crate::NichtAngeboten>()
            .map(|n| n.0.clone())
            .unwrap_or_default();
        let policy = ctx.policy.clone();
        let not_offered = policy
            .areas_not_offered(&mut ctx.tx, &ctx.actor, ctx.target, areas)
            .await?;
        Ok(Meiner {
            art,
            beruf,
            mandant_anzeigename: name,
            freigabe_erlaubt: rechte.freigabe,
            rechte,
            not_offered,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BerufPayload {
    pub beruf: Beruf,
}

/// A Berater changes the Beruf they state. The change is in the Verlauf; an earlier Prüfvermerk
/// keeps the Beruf it was recorded with.
pub struct BerufAendern;

impl Command for BerufAendern {
    const NAME: &'static str = "access.update_profession";
    const DESCRIPTION: &'static str = "As Berater, change the Beruf you state for this Mandant (self-declared, limits nothing). Earlier Prüfvermerke keep theirs.";
    const FUER_TEAM: bool = true;
    type Payload = BerufPayload;
    type Output = Zugriff;
    async fn handle(p: BerufPayload, ctx: &mut Ctx) -> Result<Zugriff, Error> {
        let a = human(&ctx.actor)?;
        let id: Option<Uuid> = sqlx::query_scalar(
            "update zugriff set beruf = $2 where mitglied = $1 and zustand = 'erteilt' and art = 'berater' returning id",
        )
        .bind(a.0)
        .bind(p.beruf.as_str())
        .fetch_optional(ctx.db())
        .await?;
        let id = id.ok_or_else(|| {
            Error::new(Code::NotAllowed, "only a Berater of the Mandant states a Beruf")
                .de("Einen Beruf gibt nur ein Berater des Mandanten an.")
        })?;
        zugriff(ctx, id).await
    }
}

// ---------- Freigabe anfragen ----------

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnfragePayload {
    /// The Meldung, as in its Freigabe screen (`#/steuern/<meldung>/freigabe`).
    pub meldung: String,
    #[serde(default)]
    #[serde(rename = "note")]
    pub notiz: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Angefragt {
    pub meldung: String,
    #[serde(rename = "requested_at")]
    pub angefragt_am: DateTime<Utc>,
}

/// "Freigabe anfragen": a team member without the capability asks the Inhaber; nothing else
/// changes.
pub struct FreigabeAnfragen;

impl Command for FreigabeAnfragen {
    const NAME: &'static str = "release.request";
    const DESCRIPTION: &'static str =
        "Ask the Inhaber to give the Freigabe of a Meldung; notifies the Inhaber once and changes nothing else.";
    const FUER_TEAM: bool = true;
    type Payload = AnfragePayload;
    type Output = Angefragt;
    async fn handle(p: AnfragePayload, ctx: &mut Ctx) -> Result<Angefragt, Error> {
        let account = human(&ctx.actor)?;
        // The Meldung must be one of the Mandant's: a period with a Frist.
        let kennung = p.meldung.strip_prefix("ustva-").unwrap_or_default();
        let jahr = kennung.get(..4).and_then(|j| j.parse::<i32>().ok());
        let gibt_es = match jahr {
            Some(j) => <crate::fristen::Liste as Command>::handle(crate::fristen::ListePayload { jahr: Some(j) }, ctx)
                .await?
                .fristen
                .iter()
                .any(|f| f.zeitraum.kennung == kennung),
            None => false,
        };
        if !gibt_es {
            return Err(
                Error::new(Code::NotFound, format!("no Meldung {} of this Mandant", p.meldung))
                    .de(format!(
                        "Eine Meldung {} gibt es bei diesem Mandanten nicht.",
                        p.meldung
                    ))
                    .next("Open the Meldung from the list of Meldungen (filing.list).")
                    .next_de("Öffne die Meldung aus der Liste der Meldungen."),
            );
        }
        let name: Option<String> =
            sqlx::query_scalar("select name from zugriff where mitglied = $1 and zustand = 'erteilt'")
                .bind(account.0)
                .fetch_optional(ctx.db())
                .await?;
        ctx.emit(
            "release.requested",
            json!({ "meldung": p.meldung, "account_id": account, "name": name, "notiz": p.notiz }),
        );
        Ok(Angefragt {
            meldung: p.meldung,
            angefragt_am: ctx.now,
        })
    }
}

// ---------- invitations ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EinladenPayload {
    pub email: String,
    /// Default: everything but the Freigabe.
    #[serde(default)]
    #[serde(rename = "permissions")]
    pub rechte: Option<Rechte>,
    /// teammitglied (default) or berater: a Berater works with the same switches, never with the
    /// Freigabe, and can record a Prüfvermerk.
    #[serde(default)]
    #[serde(rename = "kind")]
    pub art: Zugriffsart,
    /// The Beruf of a Berater as the person states it; required for a Berater.
    #[serde(default)]
    pub beruf: Option<Beruf>,
    /// How long the link works, 1 to 30 days (default 7).
    #[serde(default)]
    #[serde(rename = "valid_days")]
    pub gueltig_tage: Option<i64>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Eingeladen {
    #[serde(rename = "invitation_id")]
    pub einladung_id: Uuid,
    /// The link of the invitation, shown once ("Link kopieren"); kept out of the Command-Log.
    pub link: String,
    #[serde(rename = "expires_at", alias = "laeuft_ab_am")]
    pub laeuft_ab_am: DateTime<Utc>,
    /// False on an installation without SMTP: the Inhaber passes the link on.
    pub per_mail: bool,
}

async fn mailen(
    ctx: &mut Ctx,
    an: &str,
    link: &str,
    mandant: &str,
    von: &str,
    bis: DateTime<Utc>,
) -> Result<bool, Error> {
    let post = ctx.services.get::<Postausgang>()?;
    // Without SMTP the Inhaber copies the link from the result.
    if !post.0.zustellt() {
        return Ok(false);
    }
    let (betreff, text) = match ctx.sprache {
        Sprache::De => (
            format!("Einladung zu {mandant} in Decuma"),
            format!(
                "Hallo,\n\n{von} lädt dich ein, in Decuma für {mandant} mitzuarbeiten:\n\n{link}\n\nDer Link gilt bis {} Uhr (UTC).\n",
                bis.format("%d.%m.%Y, %H:%M")
            ),
        ),
        Sprache::En => (
            format!("Invitation to {mandant} in Decuma"),
            format!(
                "Hello,\n\n{von} invites you to work on {mandant} in Decuma:\n\n{link}\n\nThe link works until {} UTC.\n",
                bis.format("%Y-%m-%d %H:%M")
            ),
        ),
    };
    let n = Nachricht {
        an: an.into(),
        betreff,
        text,
        link: Some(link.into()),
        ..Default::default()
    };
    if let Err(e) = post.0.senden(&n).await {
        tracing::warn!(error = %e, "invitation mail not delivered");
    }
    Ok(true)
}

/// Creates the token, stores its hash and mails the link.
async fn link_erzeugen(ctx: &mut Ctx, id: Uuid) -> Result<String, Error> {
    let secret = random_secret();
    sqlx::query("update einladung set token_hash = $2 where id = $1")
        .bind(id)
        .bind(sha256(secret.as_bytes()))
        .execute(ctx.db())
        .await?;
    let basis = ctx.services.get::<Einstellungen>()?.basis().to_string();
    Ok(format!(
        "{basis}/#/einladung?token={}",
        token("de", ctx.target.id(), id, &secret)
    ))
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Link {
    #[serde(rename = "invitation_id")]
    pub einladung_id: Uuid,
    pub link: String,
}

/// "Link kopieren": a new token for an open invitation (the earlier link stops working), so no
/// link is ever kept.
pub struct LinkLesen;

impl Command for LinkLesen {
    const NAME: &'static str = "invitation.link";
    const DESCRIPTION: &'static str =
        "A new link for an open invitation (\"Link kopieren\"), shown once; the earlier link stops working.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const SECRET: &'static [&'static str] = &["link"];
    type Payload = EinladungId;
    type Output = Link;
    async fn handle(p: EinladungId, ctx: &mut Ctx) -> Result<Link, Error> {
        offene(ctx, p.einladung_id).await?;
        let bis: DateTime<Utc> = sqlx::query_scalar("select laeuft_ab_am from einladung where id = $1")
            .bind(p.einladung_id)
            .fetch_one(ctx.db())
            .await?;
        if bis <= ctx.now {
            return Err(Error::new(Code::Conflict, "the invitation has expired")
                .de("Die Einladung ist abgelaufen.")
                .next("Send the invitation again (invitation.send_again).")
                .next_de("Sende die Einladung erneut."));
        }
        Ok(Link {
            einladung_id: p.einladung_id,
            link: link_erzeugen(ctx, p.einladung_id).await?,
        })
    }
}

async fn inhaber_name(ctx: &mut Ctx) -> Result<(String, String), Error> {
    let account = human(&ctx.actor)?;
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(account.to_string())
        .execute(ctx.db())
        .await?;
    let (email, name): (String, Option<String>) =
        sqlx::query_as("select email, anzeigename from account where account_id = $1")
            .bind(account.0)
            .fetch_one(ctx.db())
            .await?;
    let mandant: String = sqlx::query_scalar("select anzeigename from mandant")
        .fetch_one(ctx.db())
        .await?;
    Ok((name.unwrap_or(email), mandant))
}

pub struct Einladen;

impl Command for Einladen {
    const NAME: &'static str = "access.invite";
    const STEP_UP: bool = true;
    const DESCRIPTION: &'static str = "Invite a person by e-mail to work on this Mandant with a set of capabilities; the link is mailed and shown once.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const SECRET: &'static [&'static str] = &["link"];
    type Payload = EinladenPayload;
    type Output = Eingeladen;
    async fn handle(p: EinladenPayload, ctx: &mut Ctx) -> Result<Eingeladen, Error> {
        match (p.art, p.beruf) {
            (Zugriffsart::Berater, None) => {
                return Err(Error::new(Code::Validation, "a Berater states a Beruf")
                    .de("Ein Berater gibt einen Beruf an.")
                    .next("Add beruf: steuerberater, wirtschaftspruefer, rechtsanwalt or buchhalter.")
                    .next_de("Gib beruf an: steuerberater, wirtschaftspruefer, rechtsanwalt oder buchhalter."));
            }
            (Zugriffsart::Teammitglied, Some(_)) => {
                return Err(Error::new(Code::Validation, "only a Berater states a Beruf")
                    .de("Nur ein Berater gibt einen Beruf an.")
                    .next("Leave beruf out, or invite with art berater.")
                    .next_de("Lass beruf weg, oder lade mit art berater ein."));
            }
            (Zugriffsart::Berater, _) if p.rechte.is_some_and(|r| r.freigabe) => return Err(kein_freigaberecht()),
            _ => {}
        }
        let email = normalise_email(&p.email);
        if !email.contains('@') {
            return Err(
                Error::new(Code::Validation, "the e-mail address is not valid").de("Die E-Mail-Adresse ist ungültig.")
            );
        }
        let tage = p.gueltig_tage.unwrap_or(7);
        if !(1..=30).contains(&tage) {
            return Err(
                Error::new(Code::Validation, "gueltig_tage is 1 to 30").de("gueltig_tage liegt zwischen 1 und 30.")
            );
        }
        let vorhanden: bool = sqlx::query_scalar(
            "select exists(select 1 from zugriff where email = $1 and zustand = 'erteilt')
                 or exists(select 1 from einladung where email = $1 and angenommen_am is null
                           and zurueckgezogen_am is null and laeuft_ab_am > $2)",
        )
        .bind(&email)
        .bind(ctx.now)
        .fetch_one(ctx.db())
        .await?;
        if vorhanden {
            return Err(Error::new(
                Code::Conflict,
                "this address has a Zugriff or an open invitation already",
            )
            .de("Diese Adresse hat schon einen Zugriff oder eine offene Einladung.")
            .next("Send the open invitation again (invitation.send_again) or change the Zugriff.")
            .next_de("Sende die offene Einladung erneut oder ändere den Zugriff."));
        }
        obergrenze_pruefen(ctx).await?;
        let (von, mandant) = inhaber_name(ctx).await?;
        let id = Uuid::new_v4();
        let bis = ctx.now + Duration::days(tage);
        sqlx::query(
            "insert into einladung (mandant_id, id, email, rechte, token_hash, eingeladen_von, erstellt_am, laeuft_ab_am, art, beruf)
             values ($1, $2, $3, $4, '\\x00', $5, $6, $7, $8, $9)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&email)
        .bind(json!(p.rechte.unwrap_or(Rechte::STANDARD)))
        .bind(&von)
        .bind(ctx.now)
        .bind(bis)
        .bind(p.art.as_str())
        .bind(p.beruf.map(Beruf::as_str))
        .execute(ctx.db())
        .await?;
        if p.art == Zugriffsart::Berater {
            ctx.warn(
                "advisor_responsibility",
                "A Berater works here for you. Whether they are entitled to do this work for others is their own responsibility.",
                "Ein Berater arbeitet hier für dich. Ob er diese Arbeit für andere übernehmen darf, verantwortet er selbst.",
            );
        }
        let link = link_erzeugen(ctx, id).await?;
        let per_mail = mailen(ctx, &email, &link, &mandant, &von, bis).await?;
        Ok(Eingeladen {
            einladung_id: id,
            link,
            laeuft_ab_am: bis,
            per_mail,
        })
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EinladungId {
    #[serde(rename = "invitation_id")]
    pub einladung_id: Uuid,
}

async fn offene(ctx: &mut Ctx, id: Uuid) -> Result<(String, DateTime<Utc>), Error> {
    #[allow(clippy::type_complexity)]
    let row: Option<(String, DateTime<Utc>, Option<DateTime<Utc>>, Option<DateTime<Utc>>)> =
        sqlx::query_as("select email, laeuft_ab_am, angenommen_am, zurueckgezogen_am from einladung where id = $1")
            .bind(id)
            .fetch_optional(ctx.db())
            .await?;
    match row {
        None => Err(Error::new(Code::NotFound, "no such invitation").de("Diese Einladung gibt es nicht.")),
        Some((email, bis, None, None)) => Ok((email, bis)),
        Some(_) => Err(Error::new(Code::Conflict, "this invitation was accepted or withdrawn")
            .de("Diese Einladung wurde angenommen oder zurückgezogen.")
            .next("Invite the person again (access.invite).")
            .next_de("Lade die Person neu ein.")),
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "TeamZurueckgezogen")]
pub struct Zurueckgezogen {
    #[serde(rename = "invitation_id")]
    pub einladung_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
}

pub struct Zurueckziehen;

impl Command for Zurueckziehen {
    const NAME: &'static str = "invitation.withdraw";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Withdraw an open invitation; its link stops working.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    type Payload = EinladungId;
    type Output = Zurueckgezogen;
    async fn handle(p: EinladungId, ctx: &mut Ctx) -> Result<Zurueckgezogen, Error> {
        offene(ctx, p.einladung_id).await?;
        sqlx::query("update einladung set zurueckgezogen_am = $2 where id = $1")
            .bind(p.einladung_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        Ok(Zurueckgezogen {
            einladung_id: p.einladung_id,
            zustand: "zurueckgezogen".into(),
        })
    }
}

pub struct ErneutSenden;

impl Command for ErneutSenden {
    const NAME: &'static str = "invitation.send_again";
    const DESCRIPTION: &'static str =
        "Send an open invitation again with a new link and expiry; the earlier link stops working.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const SECRET: &'static [&'static str] = &["link"];
    type Payload = EinladungId;
    type Output = Eingeladen;
    async fn handle(p: EinladungId, ctx: &mut Ctx) -> Result<Eingeladen, Error> {
        let (email, bis) = offene(ctx, p.einladung_id).await?;
        // An expired invitation counts no more: opening it again meets the ceiling (audit).
        if bis <= ctx.now {
            obergrenze_pruefen(ctx).await?;
        }
        let (von, mandant) = inhaber_name(ctx).await?;
        let bis = ctx.now + Duration::days(7);
        sqlx::query("update einladung set laeuft_ab_am = $2 where id = $1")
            .bind(p.einladung_id)
            .bind(bis)
            .execute(ctx.db())
            .await?;
        let link = link_erzeugen(ctx, p.einladung_id).await?;
        let per_mail = mailen(ctx, &email, &link, &mandant, &von, bis).await?;
        Ok(Eingeladen {
            einladung_id: p.einladung_id,
            link,
            laeuft_ab_am: bis,
            per_mail,
        })
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "TeamTokenPayload")]
#[serde(deny_unknown_fields)]
pub struct TokenPayload {
    pub token: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "TeamAnnehmenPayload")]
#[serde(deny_unknown_fields)]
pub struct AnnehmenPayload {
    pub token: String,
    /// For the invitation of a Berater: the Beruf the person confirms (the Inhaber's choice is a
    /// prefill only; invitation.get shows it). Required for a Berater, refused otherwise.
    #[serde(default)]
    pub beruf: Option<Beruf>,
}

struct Gefunden {
    mandant: MandantId,
    id: Uuid,
    email: String,
    rechte: Rechte,
    von: String,
    bis: DateTime<Utc>,
    zustand: &'static str,
    art: String,
    beruf: Option<String>,
}

/// Finds the invitation of a token in its Mandant (the setting is switched to it) and checks the
/// secret; an unknown or wrong token is `not_found`.
async fn finden(ctx: &mut Ctx, t: &str) -> Result<Gefunden, Error> {
    let unbekannt = || Error::new(Code::NotFound, "unknown invitation link").de("Diesen Einladungslink gibt es nicht.");
    // The token, or the whole link of the invitation.
    let t = t.trim().rsplit("token=").next().unwrap_or_default();
    let (mandant, id, secret) = parse_token(t, "de").ok_or_else(unbekannt)?;
    match laden(ctx, MandantId(mandant), id).await? {
        Some((g, hash)) if hash == sha256(secret.as_bytes()) => Ok(g),
        _ => Err(unbekannt()),
    }
}

/// The invitation `id` of `mandant` (the setting is switched to it) and its token hash.
async fn laden(ctx: &mut Ctx, mandant: MandantId, id: Uuid) -> Result<Option<(Gefunden, Vec<u8>)>, Error> {
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(mandant.0.to_string())
        .execute(ctx.db())
        .await?;
    type R = (
        String,
        Value,
        Vec<u8>,
        String,
        DateTime<Utc>,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
        String,
        Option<String>,
    );
    let row: Option<R> = sqlx::query_as(
        "select email, rechte, token_hash, eingeladen_von, laeuft_ab_am, angenommen_am, zurueckgezogen_am, art, beruf
         from einladung where id = $1",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    let Some((email, rechte, hash, von, bis, angenommen, zurueck, art, beruf)) = row else {
        return Ok(None);
    };
    let zustand = match (angenommen, zurueck) {
        (Some(_), _) => "angenommen",
        (_, Some(_)) => "zurueckgezogen",
        _ if bis <= ctx.now => "abgelaufen",
        _ => "offen",
    };
    let g = Gefunden {
        mandant,
        id,
        email,
        rechte: serde_json::from_value(rechte).map_err(internal)?,
        von,
        bis,
        zustand,
        art,
        beruf,
    };
    Ok(Some((g, hash)))
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EinladungInfo {
    /// offen, abgelaufen, angenommen or zurueckgezogen.
    #[serde(rename = "state")]
    pub zustand: String,
    pub mandant_anzeigename: String,
    pub eingeladen_von: String,
    /// The invited address, prefilled and fixed in sign-in and registration.
    pub email: String,
    #[serde(rename = "permissions")]
    pub rechte: Rechte,
    #[serde(rename = "kind")]
    pub art: Zugriffsart,
    pub beruf: Option<Beruf>,
    #[serde(rename = "expires_at", alias = "laeuft_ab_am")]
    pub laeuft_ab_am: DateTime<Utc>,
}

/// The screen behind the link: who invites to which Mandant. Public; it never says whether an
/// Account exists for the address.
pub struct EinladungLesen;

impl Command for EinladungLesen {
    const NAME: &'static str = "invitation.get";
    const DESCRIPTION: &'static str = "Read an invitation by the token of its link: its state, the Mandant's name, who invites and with which rights.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    type Payload = TokenPayload;
    type Output = EinladungInfo;
    async fn handle(p: TokenPayload, ctx: &mut Ctx) -> Result<EinladungInfo, Error> {
        let g = finden(ctx, &p.token).await?;
        let name: String = sqlx::query_scalar("select anzeigename from mandant")
            .fetch_one(ctx.db())
            .await?;
        Ok(EinladungInfo {
            zustand: g.zustand.into(),
            mandant_anzeigename: name,
            eingeladen_von: g.von,
            email: g.email,
            rechte: g.rechte,
            art: Zugriffsart::parse(&g.art),
            beruf: g.beruf.as_deref().and_then(Beruf::parse),
            laeuft_ab_am: g.bis,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "TeamAngenommen")]
pub struct Angenommen {
    pub mandant_id: MandantId,
    #[serde(rename = "access_id")]
    pub zugriff_id: Uuid,
}

pub struct Annehmen;

impl Command for Annehmen {
    const NAME: &'static str = "invitation.accept";
    const DESCRIPTION: &'static str = "Accept an invitation with the signed-in Account: the Mandant appears in your list with the rights of the invitation.";
    const SCOPE: Scope = Scope::Account;
    const SECRET: &'static [&'static str] = &["token"];
    type Payload = AnnehmenPayload;
    type Output = Angenommen;
    async fn handle(p: AnnehmenPayload, ctx: &mut Ctx) -> Result<Angenommen, Error> {
        let account = human(&ctx.actor)?;
        let (email, name): (String, Option<String>) =
            sqlx::query_as("select email, anzeigename from account where account_id = $1")
                .bind(account.0)
                .fetch_one(ctx.db())
                .await?;
        let g = finden(ctx, &p.token).await?;
        annehmen(ctx, account, &email, name, g, p.beruf, Uuid::new_v4()).await
    }
}

/// Refuses an invitation that is not open, with what to do next.
fn offen_pruefen(g: &Gefunden) -> Result<(), Error> {
    let (en, de, next_en, next_de) = match g.zustand {
        "abgelaufen" => (
            "the invitation has expired",
            "Die Einladung ist abgelaufen.",
            "Ask the Inhaber for a new invitation.",
            "den Inhaber um eine neue Einladung bitten",
        ),
        "angenommen" => (
            "the invitation was accepted already",
            "Die Einladung wurde schon angenommen.",
            "Sign in and choose the Mandant.",
            "anmelden und den Mandanten wählen",
        ),
        "zurueckgezogen" => (
            "the invitation was withdrawn",
            "Die Einladung wurde zurückgezogen.",
            "Ask the Inhaber.",
            "den Inhaber fragen",
        ),
        _ => ("", "", "", ""),
    };
    if !en.is_empty() {
        return Err(Error::new(Code::Conflict, en).de(de).next(next_en).next_de(next_de));
    }
    Ok(())
}

/// The Zugriff from an open invitation for an Account with the invited address; logged in the
/// Mandant's chain, and the Mandant added to the Account's list.
/// A Berater states the Beruf; the Inhaber's choice is only the prefill.
fn stated_beruf(g: &Gefunden, beruf: Option<Beruf>) -> Result<Option<&'static str>, Error> {
    match (g.art.as_str(), beruf) {
        ("berater", Some(b)) => Ok(Some(b.as_str())),
        ("berater", None) => Err(
            Error::new(Code::Validation, "a Berater confirms the Beruf when accepting")
                .de("Als Berater bestätigst du beim Annehmen deinen Beruf.")
                .next("Add beruf: the prefill of invitation.get or your own.")
                .next_de("Wähle deinen Beruf und bestätige ihn."),
        ),
        (_, Some(_)) => Err(Error::new(Code::Validation, "only a Berater states a Beruf")
            .de("Nur ein Berater gibt einen Beruf an.")
            .next("Leave beruf out.")
            .next_de("Lass den Beruf weg.")),
        _ => Ok(None),
    }
}

async fn annehmen(
    ctx: &mut Ctx,
    account: AccountId,
    email: &str,
    name: Option<String>,
    g: Gefunden,
    beruf: Option<Beruf>,
    zugriff_id: Uuid,
) -> Result<Angenommen, Error> {
    offen_pruefen(&g)?;
    let beruf = stated_beruf(&g, beruf)?;
    if normalise_email(email) != g.email {
        return Err(Error::new(Code::NotAllowed, "the invitation is for another e-mail address")
                .de("Die Einladung gilt für eine andere E-Mail-Adresse.")
                .next("Sign out and sign in with the invited address, or ask for an invitation to this address.")
                .next_de("Abmelden und mit der eingeladenen Adresse anmelden, oder um eine Einladung an diese Adresse bitten"));
    }
    let schon: bool = sqlx::query_scalar(
        "select exists(select 1 from zugriff where mitglied = $1 and zustand = 'erteilt')
                 or exists(select 1 from mandant where inhaber_account_id = $1)",
    )
    .bind(account.0)
    .fetch_one(ctx.db())
    .await?;
    if schon {
        return Err(Error::new(Code::Conflict, "you have access to this Mandant already")
            .de("Du hast schon Zugriff auf diesen Mandanten.")
            .next("Choose the Mandant in your list.")
            .next_de("Wähle den Mandanten in deiner Liste."));
    }
    sqlx::query(
        "insert into zugriff (mandant_id, id, mitglied, name, email, rechte, zustand, erteilt_am, art, beruf)
             values ($1, $2, $3, $4, $5, $6, 'erteilt', $7, $8, $9)",
    )
    .bind(g.mandant.0)
    .bind(zugriff_id)
    .bind(account.0)
    .bind(name.unwrap_or_else(|| email.to_string()))
    .bind(&g.email)
    .bind(json!(g.rechte))
    .bind(ctx.now)
    .bind(&g.art)
    .bind(beruf)
    .execute(ctx.db())
    .await?;
    sqlx::query("update einladung set angenommen_am = $2, zugriff_id = $3 where id = $1")
        .bind(g.id)
        .bind(ctx.now)
        .bind(zugriff_id)
        .execute(ctx.db())
        .await?;
    let out = Angenommen {
        mandant_id: g.mandant,
        zugriff_id,
    };
    let result = serde_json::to_value(&out).map_err(internal)?;
    ctx.log_in(
        Target::Mandant(g.mandant),
        "invitation.accept",
        &json!({ "einladung_id": g.id }),
        &result,
    )
    .await?;
    sqlx::query(
        "insert into account_mandant (account_id, mandant, art) values ($1, $2, 'zugriff') on conflict do nothing",
    )
    .bind(account.0)
    .bind(g.mandant.0)
    .execute(ctx.db())
    .await?;
    Ok(out)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "TeamRegistrierenPayload")]
#[serde(deny_unknown_fields)]
pub struct RegistrierenPayload {
    pub token: String,
    #[serde(rename = "password")]
    pub passwort: String,
    /// For the invitation of a Berater: the Beruf the person confirms, as in invitation.accept.
    #[serde(default)]
    pub beruf: Option<Beruf>,
    #[serde(default)]
    #[serde(rename = "display_name")]
    pub anzeigename: Option<String>,
    /// As in account.register: the terms and the privacy notice, where configured.
    #[serde(default)]
    pub rechtstexte_angenommen: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Registriert {
    pub account_id: AccountId,
    pub mandant_id: MandantId,
    /// The Zugriff the invitation becomes when the address is confirmed with the link mailed to it
    /// (at once on an installation that mails nothing).
    #[serde(rename = "access_id")]
    pub zugriff_id: Uuid,
    /// False: the address is confirmed with the link mailed to it, and only then can the Account
    /// sign in. True on an installation that mails nothing (the address counts as confirmed).
    pub email_bestaetigt: bool,
}

/// Registration through an invitation link, also while general registration is closed: the
/// Account gets the invited address; the Zugriff follows when the address is confirmed.
pub struct EinladungRegistrieren;

impl Command for EinladungRegistrieren {
    const NAME: &'static str = "invitation.register";
    const DESCRIPTION: &'static str = "Register an Account through an invitation link (the invited address, fixed); the invitation is accepted when the address is confirmed with the mailed link. Works while general registration is closed.";
    const SCOPE: Scope = Scope::Account;
    const PUBLIC: bool = true;
    const SECRET: &'static [&'static str] = &["token", "password"];
    type Payload = RegistrierenPayload;
    type Output = Registriert;
    async fn handle(p: RegistrierenPayload, ctx: &mut Ctx) -> Result<Registriert, Error> {
        let g = finden(ctx, &p.token).await?;
        offen_pruefen(&g)?;
        crate::account::passwort_regel(&p.passwort)?;
        stated_beruf(&g, p.beruf)?;
        crate::rechtstexte::check_acceptance(ctx, p.rechtstexte_angenommen)?;
        let hash = crate::passwort_hash(&p.passwort)?;
        let email = g.email.clone();
        let taken: bool = sqlx::query_scalar("select exists(select 1 from login_email where email = $1)")
            .bind(&email)
            .fetch_one(ctx.db())
            .await?;
        let zugriff_id = Uuid::new_v4();
        let mailt = crate::einrichtung::mail_delivered(ctx);
        if taken {
            // The same checks, cost and answer as for a new Account, and the invitation stays open
            // in both cases until the address is confirmed, so the link holder (the inviter too)
            // cannot tell from this Command whether the address has an Account. The address's owner
            // gets a reset link; they accept with invitation.accept after signing in.
            if mailt {
                crate::email::reset_link_senden(ctx, &email).await?;
            }
            ctx.log = false;
            return Ok(Registriert {
                account_id: AccountId::new(),
                mandant_id: g.mandant,
                zugriff_id,
                email_bestaetigt: !mailt,
            });
        }
        let account = AccountId::new();
        ctx.set_target(Target::Account(account)).await?;
        sqlx::query(
            "insert into account (account_id, email, anzeigename, passwort_hash, erstellt_am) values ($1, $2, $3, $4, $5)",
        )
        .bind(account.0)
        .bind(&email)
        .bind(&p.anzeigename)
        .bind(hash)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        sqlx::query("insert into login_email (email, account_id) values ($1, $2)")
            .bind(&email)
            .bind(account.0)
            .execute(ctx.db())
            .await?;
        crate::rechtstexte::bei_registrierung(ctx, account, p.rechtstexte_angenommen).await?;
        ctx.emit("account.registered", json!({ "account_id": account }));
        let (mandant_id, beruf) = (g.mandant, p.beruf);
        if mailt {
            // The inviter holds the invitation link as well, so it proves nothing about the address:
            // the Zugriff comes when the address is confirmed with a link of its own
            // (`bei_bestaetigung`), never before.
            let sprache = ctx.sprache;
            crate::email::senden(ctx, account, &email, crate::email::Art::Bestaetigung, sprache).await?;
            let einladung = json!({ "mandant": g.mandant, "id": g.id, "access_id": zugriff_id, "beruf": beruf });
            sqlx::query(
                "update email_link set invitation = $2 where account_id = $1 and art = 'bestaetigung' and eingeloest_am is null",
            )
            .bind(account.0)
            .bind(einladung)
            .execute(ctx.db())
            .await?;
        } else {
            // No mail reaches the address on this installation, so nobody could ever confirm it:
            // the address counts as confirmed and the Zugriff comes at once, as for an Account the
            // operator's open registration counts.
            crate::email::bestaetigt_setzen(ctx, account).await?;
            ctx.actor = Actor::Human { account_id: account };
            annehmen(ctx, account, &email, p.anzeigename, g, beruf, zugriff_id).await?;
        }
        Ok(Registriert {
            account_id: account,
            mandant_id,
            zugriff_id,
            email_bestaetigt: !mailt,
        })
    }
}

/// At the confirmation of an address registered through an invitation: accepts that invitation
/// for the Account, unless it was withdrawn, expired or accepted meanwhile (then the confirmation
/// stands alone). The transaction acts for the Account.
pub(crate) async fn bei_bestaetigung(ctx: &mut Ctx, account: AccountId) -> Result<(), Error> {
    let einladung: Option<Value> = sqlx::query_scalar(
        "select invitation from email_link where account_id = $1 and art = 'bestaetigung' and invitation is not null
         order by angefordert_am desc limit 1",
    )
    .bind(account.0)
    .fetch_optional(ctx.db())
    .await?;
    let Some(e) = einladung else { return Ok(()) };
    let feld = |k: &str| e.get(k).cloned().and_then(|v| serde_json::from_value::<Uuid>(v).ok());
    let (Some(mandant), Some(id), Some(zugriff_id)) = (feld("mandant"), feld("id"), feld("access_id")) else {
        return Ok(());
    };
    let beruf: Option<Beruf> = e.get("beruf").cloned().and_then(|v| serde_json::from_value(v).ok());
    let (email, name): (String, Option<String>) =
        sqlx::query_as("select email, anzeigename from account where account_id = $1")
            .bind(account.0)
            .fetch_one(ctx.db())
            .await?;
    let Some((g, _)) = laden(ctx, MandantId(mandant), id).await? else {
        return Ok(());
    };
    if g.zustand != "offen" {
        return Ok(());
    }
    let zurueck = std::mem::replace(&mut ctx.actor, Actor::Human { account_id: account });
    annehmen(ctx, account, &email, name, g, beruf, zugriff_id).await?;
    ctx.actor = zurueck;
    Ok(())
}
