//! The Mandant: creation with its Mandantenart, Personen and Betriebe, master data (four of them
//! with a valid-from date), the list of an Account's Mandanten, and deletion.

use std::sync::Arc;

use chrono::{Datelike, NaiveDate};
use decuma_commands::liste::{Liste as Liste_, Listenabfrage, Spalten};
use decuma_commands::{Actor, BoxFuture, Code, Command, Ctx, Error, Kind, Scope, Target};
use decuma_core::{AccountId, MandantId, Rechtsform, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::account::{NurPasswort, passwort_bestaetigen};
use crate::internal;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Mandantenart {
    JuristischePerson,
    Personengesellschaft,
    NatuerlichePerson,
}

impl Mandantenart {
    fn as_str(self) -> &'static str {
        match self {
            Mandantenart::JuristischePerson => "juristische_person",
            Mandantenart::Personengesellschaft => "personengesellschaft",
            Mandantenart::NatuerlichePerson => "natuerliche_person",
        }
    }
    fn parse(s: &str) -> Result<Self, Error> {
        serde_json::from_value(Value::String(s.into())).map_err(internal)
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonNeu {
    #[serde(rename = "first_name")]
    pub vorname: String,
    #[serde(rename = "last_name")]
    pub nachname: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "MandantAnlegenPayload")]
#[serde(deny_unknown_fields)]
pub struct AnlegenPayload {
    #[serde(rename = "display_name")]
    pub anzeigename: String,
    /// Fixed at creation.
    pub mandantenart: Mandantenart,
    /// Required unless the Mandant is a natürliche Person, and it must fit the Mandantenart.
    #[serde(default)]
    pub rechtsform: Option<Rechtsform>,
    /// natürliche Person only: one, or two for Zusammenveranlagung.
    #[serde(default)]
    #[serde(rename = "persons")]
    pub personen: Vec<PersonNeu>,
    /// juristische Person and Personengesellschaft: the name of the one Betrieb (default: the Mandant's).
    #[serde(default)]
    pub betrieb: Option<String>,
    /// The Kontenrahmen of the Betrieb (a loaded kennung; default skr04); fixed at creation.
    #[serde(default)]
    pub kontenrahmen: Option<String>,
    /// natürliche Person only: true for a household (it keeps the private shell when it adds a
    /// Betrieb), false for a Selbstständige; left out, a household while it has no Betrieb.
    #[serde(default)]
    pub haushalt: Option<bool>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Angelegt {
    pub mandant_id: MandantId,
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "persons")]
    pub personen: Vec<Uuid>,
}

fn human(actor: &Actor) -> Result<AccountId, Error> {
    match actor {
        Actor::Human { account_id } => Ok(*account_id),
        _ => Err(Error::new(Code::NotAllowed, "only a person can do this").de("Das kann nur eine Person.")),
    }
}

/// The shipped default of the Freigaberichtlinie: (Actor kind, Freigabeklasse, decision).
/// A human Inhaber is always allowed and has no rows.
pub const DEFAULT_RICHTLINIE: &[(&str, &str, &str)] = &[
    ("api_schluessel", "ledger_write", "allow"),
    ("api_schluessel", "filing", "allow"),
    ("api_schluessel", "money", "allow"),
    ("api_schluessel", "external_communication", "ask"),
    ("regel", "ledger_write", "allow"),
    ("regel", "filing", "ask"),
    ("regel", "money", "ask"),
    ("regel", "external_communication", "ask"),
    ("agent", "ledger_write", "ask"),
    ("agent", "filing", "ask"),
    ("agent", "money", "ask"),
    ("agent", "external_communication", "ask"),
];

/// `nr`: the place of the Person in its Command; it keeps the order of entry when several Persons
/// are created at one `ctx.now` (Personen are listed by `angelegt_am`).
async fn person_anlegen(ctx: &mut Ctx, mandant: MandantId, p: &PersonNeu, nr: i64) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    sqlx::query("insert into person (mandant_id, id, vorname, nachname, angelegt_am) values ($1, $2, $3, $4, $5)")
        .bind(mandant.0)
        .bind(id)
        .bind(&p.vorname)
        .bind(&p.nachname)
        .bind(ctx.now + chrono::Duration::microseconds(nr))
        .execute(ctx.db())
        .await?;
    Ok(id)
}

async fn betrieb_anlegen(
    ctx: &mut Ctx,
    mandant: MandantId,
    person: Option<Uuid>,
    name: &str,
    kontenrahmen: Option<&str>,
    taetigkeitsart: Option<Taetigkeitsart>,
) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into betrieb (mandant_id, id, person_id, bezeichnung, angelegt_am, taetigkeitsart, haupt)
         values ($1, $2, $3, $4, $5, $6, not exists(select 1 from betrieb))",
    )
    .bind(mandant.0)
    .bind(id)
    .bind(person)
    .bind(name)
    .bind(ctx.now)
    .bind(taetigkeitsart.map(Taetigkeitsart::as_str))
    .execute(ctx.db())
    .await?;
    // The Kontenrahmen is recorded with the Betrieb and never changes (Reports 1).
    let kennung = kontenrahmen.unwrap_or("skr04");
    let heute = ctx.heute();
    let ab: Option<chrono::NaiveDate> = sqlx::query_scalar(
        "select gueltig_ab from regelwerk_version where art = 'kontenrahmen' and kennung = $1 and gueltig_ab <= $2
           and (gueltig_bis is null or gueltig_bis >= $2) order by gueltig_ab desc limit 1",
    )
    .bind(kennung)
    .bind(heute)
    .fetch_optional(ctx.db())
    .await?;
    match ab {
        Some(ab) => {
            sqlx::query(
                "insert into kontenplan (mandant_id, betrieb_id, kontenrahmen, kontenrahmen_ab, angelegt_am) values ($1, $2, $3, $4, $5)",
            )
            .bind(mandant.0)
            .bind(id)
            .bind(kennung)
            .bind(ab)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        // Without loaded rule data (tests of the foundation) the first Buchung records it.
        None if kontenrahmen.is_none() => {}
        None => {
            let da: Vec<String> = sqlx::query_scalar(
                "select distinct kennung from regelwerk_version where art = 'kontenrahmen' and kennung not like '%\\_nachtrag\\_%' order by 1",
            )
            .fetch_all(ctx.db())
            .await?;
            return Err(
                Error::new(Code::Validation, format!("no Kontenrahmen {kennung} is loaded"))
                    .de(format!("Den Kontenrahmen {kennung} gibt es hier nicht."))
                    .next(format!("Choose one of: {}", da.join(", ")))
                    .next_de(format!("Wähle einen von: {}", da.join(", "))),
            );
        }
    }
    Ok(id)
}

/// Creates a Mandant. The creator becomes Inhaber. Entry 1 of the new Mandant's chain and one
/// entry in the creator's Account chain.
pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "mandant.create";
    const DESCRIPTION: &'static str = "Create a Mandant of one Mandantenart; you become its Inhaber.";
    const SCOPE: Scope = Scope::Account;
    type Payload = AnlegenPayload;
    type Output = Angelegt;
    async fn handle(p: AnlegenPayload, ctx: &mut Ctx) -> Result<Angelegt, Error> {
        let account = human(&ctx.actor)?;
        let bestaetigt: bool =
            sqlx::query_scalar("select email_bestaetigt_am is not null from account where account_id = $1")
                .bind(account.0)
                .fetch_one(ctx.db())
                .await?;
        if !bestaetigt {
            return Err(Error::new(
                Code::NotAllowed,
                "confirm your e-mail address before you create a Mandant",
            )
            .de("Bestätige zuerst deine E-Mail-Adresse, dann legst du los.")
            .next("Confirm the e-mail address; send the link again with account.request_email_confirmation.")
            .next_de("E-Mail-Adresse bestätigen; Link erneut senden"));
        }
        let natuerlich = p.mandantenart == Mandantenart::NatuerlichePerson;
        if natuerlich && !(1..=2).contains(&p.personen.len()) {
            return Err(
                Error::new(Code::Validation, "a natürliche Person has one or two Personen")
                    .de("Eine natürliche Person hat eine oder zwei Personen."),
            );
        }
        if !natuerlich && (!p.personen.is_empty()) {
            return Err(Error::new(Code::Validation, "only a natürliche Person has Personen")
                .de("Nur eine natürliche Person hat Personen."));
        }
        if !natuerlich && p.haushalt.is_some() {
            return Err(
                Error::new(Code::Validation, "only a natürliche Person is a household or not")
                    .de("Nur bei einer natürlichen Person gibt es die Angabe Haushalt.")
                    .next("Leave haushalt out.")
                    .next_de("Lass die Angabe Haushalt weg."),
            );
        }
        if natuerlich && p.betrieb.is_some() {
            return Err(Error::new(
                Code::Validation,
                "a natürliche Person adds Betriebe with betrieb.create",
            )
            .de("Eine natürliche Person legt Betriebe über „Betrieb anlegen“ an."));
        }
        match (natuerlich, p.rechtsform) {
            (true, Some(_)) => {
                return Err(Error::new(
                    Code::Validation,
                    "a natürliche Person has no Rechtsform; each Betrieb records Gewerbebetrieb or freiberuflich",
                )
                .de("Eine natürliche Person hat keine Rechtsform; jeder Betrieb gibt an, ob er ein Gewerbebetrieb oder eine freiberufliche Tätigkeit ist.")
                .next("Leave rechtsform out; give taetigkeitsart with betrieb.create.")
                .next_de("Gib keine Rechtsform an; beim Betrieb gibst du an, ob er ein Gewerbe oder freiberuflich ist."));
            }
            (false, None) => {
                return Err(Error::new(Code::Validation, "the Rechtsform is required")
                    .de("Die Rechtsform fehlt.")
                    .next(format!(
                        "Give rechtsform, one of: {}.",
                        Rechtsform::ALLE.map(Rechtsform::as_str).join(", ")
                    ))
                    .next_de("Gib die Rechtsform an, so wie sie im Register oder im Gesellschaftsvertrag steht."));
            }
            (false, Some(rf)) => {
                passt(rf, p.mandantenart)?;
                angeboten(rf)?;
            }
            (true, None) => {}
        }
        let id = MandantId::new();
        let payload = json!({ "anzeigename": p.anzeigename, "mandantenart": p.mandantenart, "rechtsform": p.rechtsform, "personen": p.personen, "haushalt": p.haushalt });
        ctx.set_target(Target::Mandant(id)).await?;
        sqlx::query(
            "insert into mandant (mandant_id, anzeigename, erstellt_am, mandantenart, inhaber_account_id, rechtsform, haushalt)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(id.0)
        .bind(&p.anzeigename)
        .bind(ctx.now)
        .bind(p.mandantenart.as_str())
        .bind(account.0)
        .bind(p.rechtsform.map(Rechtsform::as_str))
        .bind(p.haushalt)
        .execute(ctx.db())
        .await?;
        let mut personen = vec![];
        for (nr, person) in (0..).zip(&p.personen) {
            personen.push(person_anlegen(ctx, id, person, nr).await?);
        }
        let betrieb_id = if natuerlich {
            None
        } else {
            Some(
                betrieb_anlegen(
                    ctx,
                    id,
                    None,
                    p.betrieb.as_deref().unwrap_or(&p.anzeigename),
                    p.kontenrahmen.as_deref(),
                    None,
                )
                .await?,
            )
        };
        // The inbox settings with their defaults, so the default of "Rechnungen liegen mir in der
        // Regel am Rechnungsdatum vor" (on) is recorded from the creation (GoBD Rz. 89, 111).
        sqlx::query(
            "insert into eingang_einstellung (mandant_id, dubletten, geaendert_am, invoice_held_from_invoice_date) values ($1, 'ablehnen', $2, true)",
        )
        .bind(id.0)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        sqlx::query(
            "insert into invoice_held_setting_log (mandant_id, at, actor, value, source) values ($1, $2, $3, true, 'default_at_creation')",
        )
        .bind(id.0)
        .bind(ctx.now)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .execute(ctx.db())
        .await?;
        // "Automatisch buchen ab Konfidenz" on for a new Mandant (ADR 0062), in the creator's name: it
        // holds while he is Inhaber. Without a row it is off (the Mandanten there before).
        sqlx::query(
            "insert into auto_booking_setting (mandant_id, enabled, changed_by, changed_at) values ($1, true, $2, $3)",
        )
        .bind(id.0)
        .bind(account.0)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        for (kind, klasse, entscheidung) in DEFAULT_RICHTLINIE {
            sqlx::query(
                "insert into freigaberichtlinie (mandant_id, id, actor_kind, freigabeklasse, entscheidung) values ($1, $2, $3, $4, $5)",
            )
            .bind(id.0)
            .bind(Uuid::new_v4())
            .bind(kind)
            .bind(klasse)
            .bind(entscheidung)
            .execute(ctx.db())
            .await?;
        }
        let out = Angelegt {
            mandant_id: id,
            betrieb_id,
            personen,
        };
        let result = serde_json::to_value(&out).map_err(internal)?;
        ctx.log_in(Target::Mandant(id), Self::NAME, &payload, &result).await?;
        ctx.emit("mandant.created", json!({ "mandant_id": id }));
        ctx.set_target(Target::Account(account)).await?;
        sqlx::query("insert into account_mandant (account_id, mandant) values ($1, $2)")
            .bind(account.0)
            .bind(id.0)
            .execute(ctx.db())
            .await?;
        Ok(out)
    }
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct MandantKurz {
    pub mandant_id: MandantId,
    #[serde(rename = "display_name")]
    pub anzeigename: String,
    pub mandantenart: Mandantenart,
    #[serde(rename = "created_at")]
    pub erstellt_am: chrono::DateTime<chrono::Utc>,
    /// Your access to the Mandant; none when you hold no active one.
    pub access: Option<MandantRolle>,
    /// The Kunde: on a Mandant you hold, its client label (`mandant.set_client`); on one you reach
    /// through a Zugriff, the Account it belongs to.
    pub client: Option<String>,
}

/// How a person reaches a Mandant: as its Inhaber, or through a Zugriff as team member or Berater.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MandantRolle {
    Inhaber,
    Teammitglied,
    Berater,
}

/// The Account's side of the Mandant the transaction is set to, for the lists of Mandanten.
pub struct Seite {
    pub rolle: MandantRolle,
    /// See [`MandantKurz::client`].
    pub kunde: Option<String>,
    /// May manage the Mandant (Konto > Team): the Inhaber, or a Zugriff with Verwalten that is not
    /// switched to "Nur lesen".
    pub verwaltet: bool,
    /// A household (Haushalt), otherwise a business (Unternehmen).
    pub haushalt: bool,
}

async fn als_account(ctx: &mut Ctx, a: Uuid) -> Result<(), Error> {
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(a.to_string())
        .execute(ctx.db())
        .await?;
    Ok(())
}

/// What `account` is on the Mandant the transaction is set to; none without an active access. The
/// Account setting is `account` again afterwards.
pub async fn seite(ctx: &mut Ctx, account: Uuid) -> Result<Option<Seite>, Error> {
    let Some((inhaber, client, haushalt)): Option<(Option<Uuid>, Option<String>, bool)> = sqlx::query_as(
        "select inhaber_account_id, client,
                mandantenart = 'natuerliche_person' and coalesce(haushalt, not exists(select 1 from betrieb))
         from mandant",
    )
    .fetch_optional(ctx.db())
    .await?
    else {
        return Ok(None);
    };
    if inhaber == Some(account) {
        return Ok(Some(Seite {
            rolle: MandantRolle::Inhaber,
            kunde: client,
            verwaltet: true,
            haushalt,
        }));
    }
    let art: Option<String> = sqlx::query_scalar("select art from zugriff where mitglied = $1 and zustand = 'erteilt'")
        .bind(account)
        .fetch_optional(ctx.db())
        .await?;
    let Some(art) = art else { return Ok(None) };
    let rechte = crate::richtlinie::zugriff_rechte(ctx.db(), account)
        .await?
        .unwrap_or_default();
    // The Kunde of a Mandant reached through a Zugriff is the Account it belongs to (its Inhaber).
    let kunde = match inhaber {
        Some(i) => {
            als_account(ctx, i).await?;
            let k = sqlx::query_scalar("select coalesce(anzeigename, email) from account where account_id = $1")
                .bind(i)
                .fetch_optional(ctx.db())
                .await?;
            als_account(ctx, account).await?;
            k
        }
        None => None,
    };
    Ok(Some(Seite {
        rolle: if art == "berater" {
            MandantRolle::Berater
        } else {
            MandantRolle::Teammitglied
        },
        kunde,
        verwaltet: rechte.verwalten && !rechte.nur_lesen,
        haushalt,
    }))
}

/// The Mandanten of this Account, as a switcher and the table of Mandanten show them.
pub struct Liste;

const SPALTEN: Spalten = Spalten {
    text: &["display_name"],
    datum: Some("created_at"),
    kategorien: &["mandantenart"],
    sortierbar: &["display_name", "mandantenart", "created_at"],
    csv: Some(&["mandant_id", "display_name", "mandantenart", "created_at"]),
};

impl Command for Liste {
    const NAME: &'static str = "mandant.list";
    const DESCRIPTION: &'static str = "List the Mandanten of your Account: filter, sort, page, or export as CSV.";
    const KIND: Kind = Kind::Query;
    const SCOPE: Scope = Scope::Account;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&SPALTEN);
    type Payload = Listenabfrage;
    type Output = Liste_<MandantKurz>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste_<MandantKurz>, Error> {
        let account = ctx.target.id();
        let ids: Vec<Uuid> = sqlx::query_scalar("select mandant from account_mandant order by mandant")
            .fetch_all(ctx.db())
            .await?;
        let mut out = vec![];
        for id in ids {
            sqlx::query("select set_config('decuma.mandant_id', $1, true)")
                .bind(id.to_string())
                .execute(ctx.db())
                .await?;
            let row: Option<(String, String, chrono::DateTime<chrono::Utc>)> =
                sqlx::query_as("select anzeigename, mandantenart, erstellt_am from mandant where mandant_id = $1")
                    .bind(id)
                    .fetch_optional(ctx.db())
                    .await?;
            if let Some((anzeigename, art, erstellt_am)) = row {
                let s = seite(ctx, account).await?;
                out.push(MandantKurz {
                    mandant_id: MandantId(id),
                    anzeigename,
                    mandantenart: Mandantenart::parse(&art)?,
                    erstellt_am,
                    access: s.as_ref().map(|s| s.rolle),
                    client: s.and_then(|s| s.kunde),
                });
            }
        }
        q.anwenden(out, &SPALTEN)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PersonInfo {
    pub id: Uuid,
    #[serde(rename = "first_name")]
    pub vorname: String,
    #[serde(rename = "last_name")]
    pub nachname: String,
    /// The steuerliche Identifikationsnummer (§ 139b AO), person.set_idnr.
    pub idnr: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BetriebInfo {
    pub id: Uuid,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub person_id: Option<Uuid>,
    /// Beginn der Tätigkeit; none: not stated (the Betrieb counts from the year of its first Buchung).
    pub taetigkeit_beginn: Option<NaiveDate>,
    pub taetigkeit_ende: Option<NaiveDate>,
    /// natürliche Person: Gewerbebetrieb or freiberuflich; none when not stated yet (asked for).
    pub taetigkeitsart: Option<Taetigkeitsart>,
    /// The day the Finanzamt announced its notice of the duty to keep books (§ 141 Abs. 2 AO).
    pub buchfuehrungspflicht_mitteilung_am: Option<NaiveDate>,
    /// The Betrieb keeps its books here (it has a Buchung): its profit comes from its
    /// Gewinnermittlung, never from a typed `gewinn` Angabe.
    pub has_bookings: bool,
    /// Steuernummer and Wirtschafts-Identifikationsnummer of the Betrieb (betrieb.set_tax_ids).
    pub tax_number: Option<String>,
    pub wirtschafts_idnr: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct MandantInfo {
    pub mandant_id: MandantId,
    #[serde(rename = "display_name")]
    pub anzeigename: String,
    pub mandantenart: Mandantenart,
    /// natürliche Person: true for a household, false for a Selbstständige; null when not stated.
    pub haushalt: Option<bool>,
    /// none for a natürliche Person, or when not stated yet (asked for: legal_form.set).
    pub rechtsform: Option<Rechtsform>,
    /// A Meldung was transmitted or recorded as filed: a change of the Rechtsform needs a Begründung.
    pub gemeldet: bool,
    pub steuernummer: Option<String>,
    pub ust_idnr: Option<String>,
    pub finanzamt: Option<String>,
    pub registergericht: Option<String>,
    pub registernummer: Option<String>,
    #[serde(rename = "street")]
    pub strasse: Option<String>,
    #[serde(rename = "postal_code")]
    pub plz: Option<String>,
    #[serde(rename = "city")]
    pub ort: Option<String>,
    /// Wirtschafts-Identifikationsnummer (§ 139c AO), given by the Finanzverwaltung.
    pub wirtschafts_idnr: Option<String>,
    /// Unternehmernummer of the Unfallversicherung.
    pub unternehmernummer: Option<String>,
    /// Betriebsnummer of the Bundesagentur für Arbeit (§ 18i SGB IV).
    pub betriebsnummer: Option<String>,
    /// The day each number arrived, by field (steuernummer, ust_idnr, wirtschafts_idnr,
    /// unternehmernummer, betriebsnummer).
    pub zugang: std::collections::BTreeMap<String, NaiveDate>,
    /// The Mandant's own brands (mandant.set_brands).
    pub brands: Vec<String>,
    /// What the Mandant does, in the owner's words (industry, typical suppliers and customers; for a
    /// household the person's profession and situation): read it before judging a Beleg.
    pub context: Option<String>,
    #[serde(rename = "persons")]
    pub personen: Vec<PersonInfo>,
    /// The main Betrieb first (the one a call without betrieb_id acts on), then by creation.
    pub betriebe: Vec<BetriebInfo>,
    /// The Bilanz report is offered for this Rechtsform (GmbH, UG; a natürliche Person that keeps one).
    pub bilanzbericht: bool,
    // Internal: Reports 1
    /// The Mandant keeps a balance sheet today: Bilanz and GuV exist.
    pub bilanz: bool,
}

type MandantRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "mandant.get";
    const DESCRIPTION: &'static str = "Read the Mandant: master data, Personen and Betriebe. context: what the Mandant does, in the owner's words; read it before judging a Beleg.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = MandantInfo;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<MandantInfo, Error> {
        let id = ctx.target.id();
        // Also who stored both before the change that compares them hears of it.
        warn_own_ust_idnr(ctx).await?;
        let (anzeigename, art, rechtsform, steuernummer, ust_idnr, finanzamt, registergericht, registernummer, strasse, plz, ort): MandantRow =
            sqlx::query_as(
                "select anzeigename, mandantenart, rechtsform, steuernummer, ust_idnr, finanzamt, registergericht, registernummer, strasse, plz, ort
                 from mandant where mandant_id = $1",
            )
            .bind(id)
            .fetch_one(ctx.db())
            .await?;
        let (wirtschafts_idnr, unternehmernummer, betriebsnummer, zugang): (
            Option<String>,
            Option<String>,
            Option<String>,
            Value,
        ) = sqlx::query_as(
            "select wirtschafts_idnr, unternehmernummer, betriebsnummer, nummern_zugang from mandant where mandant_id = $1",
        )
        .bind(id)
        .fetch_one(ctx.db())
        .await?;
        let personen: Vec<(Uuid, String, String, Option<String>)> =
            sqlx::query_as("select id, vorname, nachname, idnr from person order by angelegt_am, id")
                .fetch_all(ctx.db())
                .await?;
        #[allow(clippy::type_complexity)]
        let betriebe: Vec<(Uuid, String, Option<Uuid>, Option<NaiveDate>, Option<NaiveDate>, Option<String>, Option<NaiveDate>, bool, Option<String>, Option<String>)> = sqlx::query_as(
            "select id, bezeichnung, person_id, taetigkeit_beginn, taetigkeit_ende, taetigkeitsart, buchfuehrungspflicht_mitteilung_am,
                    exists(select 1 from buchung where buchung.betrieb_id = betrieb.id), steuernummer, wirtschafts_idnr
             from betrieb order by haupt desc, angelegt_am, id",
        )
                .fetch_all(ctx.db())
                .await?;
        let haushalt: Option<bool> = sqlx::query_scalar("select haushalt from mandant where mandant_id = $1")
            .bind(id)
            .fetch_one(ctx.db())
            .await?;
        let (brands, context): (Value, Option<String>) =
            sqlx::query_as("select brands, context from mandant where mandant_id = $1")
                .bind(id)
                .fetch_one(ctx.db())
                .await?;
        let heute = ctx.heute();
        let bilanz = !betriebe.is_empty() && gewinnermittlung(ctx, heute).await? == Some(Gewinnermittlung::Bilanz);
        let mandantenart = Mandantenart::parse(&art)?;
        let rechtsform = rechtsform.as_deref().and_then(Rechtsform::parse);
        Ok(MandantInfo {
            bilanz,
            bilanzbericht: bilanz
                && (mandantenart == Mandantenart::NatuerlichePerson
                    || rechtsform.is_some_and(Rechtsform::kapitalgesellschaft)),
            gemeldet: gemeldet(ctx).await?,
            brands: serde_json::from_value(brands).unwrap_or_default(),
            context,
            mandant_id: MandantId(id),
            anzeigename,
            mandantenart,
            haushalt,
            rechtsform,
            steuernummer,
            ust_idnr,
            finanzamt,
            registergericht,
            registernummer,
            strasse,
            plz,
            ort,
            wirtschafts_idnr,
            unternehmernummer,
            betriebsnummer,
            zugang: serde_json::from_value(zugang).unwrap_or_default(),
            personen: personen
                .into_iter()
                .map(|(id, vorname, nachname, idnr)| PersonInfo {
                    id,
                    vorname,
                    nachname,
                    idnr,
                })
                .collect(),
            betriebe: betriebe
                .into_iter()
                .map(
                    |(
                        id,
                        bezeichnung,
                        person_id,
                        taetigkeit_beginn,
                        taetigkeit_ende,
                        art,
                        mitteilung,
                        has_bookings,
                        tax_number,
                        wirtschafts_idnr,
                    )| BetriebInfo {
                        tax_number,
                        wirtschafts_idnr,
                        buchfuehrungspflicht_mitteilung_am: mitteilung,
                        has_bookings,
                        id,
                        bezeichnung,
                        person_id,
                        taetigkeit_beginn,
                        taetigkeit_ende,
                        taetigkeitsart: art.as_deref().and_then(Taetigkeitsart::parse),
                    },
                )
                .collect(),
        })
    }
}

// Internal: decuma_mandant::steuernummer
/// Master data that are simply changed (the change is in the Command-Log). Steuernummer and USt-
/// IdNr. are stored as entered; a Steuernummer of 13 digits (ELSTER format) must pass the formal
/// checks. The Mandantenart is not among them; it is fixed at creation.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StammdatenPayload {
    #[serde(default)]
    #[serde(rename = "display_name")]
    pub anzeigename: Option<String>,
    #[serde(default)]
    pub steuernummer: Option<String>,
    #[serde(default)]
    pub ust_idnr: Option<String>,
    #[serde(default)]
    pub finanzamt: Option<String>,
    #[serde(default)]
    pub registergericht: Option<String>,
    #[serde(default)]
    pub registernummer: Option<String>,
    /// The Anschrift of the Mandant (§ 14 Abs. 4 Satz 1 Nr. 1 UStG).
    #[serde(default)]
    #[serde(rename = "street")]
    pub strasse: Option<String>,
    #[serde(default)]
    #[serde(rename = "postal_code")]
    pub plz: Option<String>,
    #[serde(default)]
    #[serde(rename = "city")]
    pub ort: Option<String>,
    /// Wirtschafts-Identifikationsnummer; it begins with "DE" (§ 139c Abs. 1 AO).
    #[serde(default)]
    pub wirtschafts_idnr: Option<String>,
    /// Unternehmernummer of the Unfallversicherung.
    #[serde(default)]
    pub unternehmernummer: Option<String>,
    /// Betriebsnummer of the Bundesagentur für Arbeit.
    #[serde(default)]
    pub betriebsnummer: Option<String>,
    /// The day the numbers given in this call arrived (the letter of the Finanzamt, the BZSt, the
    /// Berufsgenossenschaft or the Bundesagentur); kept per number.
    #[serde(default)]
    pub zugegangen_am: Option<NaiveDate>,
    /// A move of seat or management (§ 137 AO): the day of each event raises its one-month Frist,
    /// and the Änderung der Adresse drafts the notice with the new Anschrift. Days left out keep those given before; the
    /// former Anschrift, seat, Finanzamt and Steuernummer are kept from the first call.
    #[serde(default)]
    pub sitzverlegung: Option<crate::sitzverlegung::Sitzverlegung>,
    /// What the Mandant does, in the owner's words (industry, typical suppliers and customers; for a
    /// household the person's profession and situation), up to 1000 characters; an empty string
    /// clears it. Context for anyone reading its Belege; not tax-relevant, no Begründung needed.
    #[serde(default)]
    pub context: Option<String>,
}

/// The identity of the Mandant before a change: name, Steuernummer, USt-IdNr. (I-26). The
/// Command-Log keeps it with the new values.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Identitaet {
    #[serde(rename = "display_name")]
    pub anzeigename: String,
    pub steuernummer: Option<String>,
    pub ust_idnr: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct StammdatenGesetzt {
    #[serde(flatten)]
    pub gesetzt: StammdatenPayload,
    pub vorher: Identitaet,
    /// A USt-IdNr. received by 30.11.2024 is also the Wirtschafts-Identifikationsnummer with -00001
    /// (§ 1 Abs. 2 WIdV): proposed while none is recorded; confirm it with wirtschafts_idnr.
    pub wirtschafts_idnr_proposal: Option<String>,
}

pub struct StammdatenSetzen;

/// The most characters of the Mandant's context (master_data.set context).
pub const CONTEXT_MAX: usize = 1000;

impl Command for StammdatenSetzen {
    const NAME: &'static str = "master_data.set";
    // The kind of business decides the tax status: a major decision for a key unless the Inhaber
    // takes it off the list.
    const DECISION_AMOUNT: decuma_commands::DecisionAmount = decuma_commands::DecisionAmount::Major;
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Set master data of the Mandant: name, Anschrift, Steuernummer, USt-IdNr., Finanzamt, register data. Fields left out stay. After the first Meldung a change of name, Steuernummer or USt-IdNr. needs a Begründung. context: what the Mandant does, in the owner's words (up to 1000 characters, empty clears; never needs a Begründung); read it before judging a Beleg.";
    type Payload = StammdatenPayload;
    type Output = StammdatenGesetzt;
    async fn handle(p: StammdatenPayload, ctx: &mut Ctx) -> Result<StammdatenGesetzt, Error> {
        type Vorher = (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let (anzeigename, steuernummer, ust_idnr, strasse, plz, ort, finanzamt): Vorher = sqlx::query_as(
            "select anzeigename, steuernummer, ust_idnr, strasse, plz, ort, finanzamt from mandant where mandant_id = $1",
        )
        .bind(ctx.target.id())
        .fetch_one(ctx.db())
        .await?;
        // The move as recorded so far, completed by this call; checked before anything is stored.
        let verlegung = match &p.sitzverlegung {
            Some(neu) => {
                let alt: Option<Value> = sqlx::query_scalar(
                    "select wert from pflicht_angabe where schluessel = 'sitzverlegung' order by nr desc limit 1",
                )
                .fetch_optional(ctx.db())
                .await?
                .flatten();
                let mut v = alt.unwrap_or_else(|| {
                    let ort_ = [plz.as_deref(), ort.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let anschrift = [strasse.as_deref().unwrap_or_default(), &ort_]
                        .into_iter()
                        .filter(|x| !x.is_empty())
                        .collect::<Vec<_>>()
                        .join(", ");
                    json!({
                        "bisherige_anschrift": anschrift,
                        "bisheriger_sitz": ort,
                        "bisheriges_finanzamt": finanzamt,
                        "bisherige_steuernummer": steuernummer,
                    })
                });
                for (k, x) in serde_json::to_value(neu)
                    .map_err(internal)?
                    .as_object()
                    .into_iter()
                    .flatten()
                {
                    if !x.is_null() {
                        v[k] = x.clone();
                    }
                }
                let tage: crate::sitzverlegung::Sitzverlegung = serde_json::from_value(json!({
                    "beschlossen_am": v.get("beschlossen_am"),
                    "geschaeftsleitung_verlegt_am": v.get("geschaeftsleitung_verlegt_am"),
                    "sitz_eingetragen_am": v.get("sitz_eingetragen_am"),
                }))
                .map_err(internal)?;
                crate::sitzverlegung::fristen(&tage, |d| d)?;
                Some(v)
            }
            None => None,
        };
        let vorher = Identitaet {
            anzeigename,
            steuernummer,
            ust_idnr,
        };
        // A number in the ELSTER format (13 digits) is checked formally and not stored when it fails
        // (kb foundation/steuernummer-elster-format.md); the way of a Bescheid is stored as entered
        // and converted with the Land of the Finanzamt where a filing needs it.
        // A Steuernummer is digits with separators (kb foundation/steuernummer-elster-format.md):
        // anything else is stored as entered, with a notice (api-run L5).
        if let Some(n) = p.steuernummer.as_deref().filter(|n| !n.trim().is_empty())
            && !n.chars().all(|c| c.is_ascii_digit() || matches!(c, '/' | ' ' | '-'))
        {
            ctx.warn(
                "steuernummer_unusual",
                "The Steuernummer holds characters other than digits and separators; it is stored as entered. Check it against the letter of the Finanzamt.",
                "Die Steuernummer enthält andere Zeichen als Ziffern und Trennzeichen; sie ist wie eingegeben gespeichert. Prüfe sie am Schreiben des Finanzamts.",
            );
        }
        if let Some(n) = p.steuernummer.as_deref()
            && n.chars().all(|c| c.is_ascii_digit() || matches!(c, '/' | ' ' | '-'))
            && n.chars().filter(char::is_ascii_digit).count() == 13
        {
            let inhalt: Option<Value> = sqlx::query_scalar(
                "select inhalt from regelwerk_version where art = 'verwaltung' and kennung = 'steuernummer' order by gueltig_ab desc limit 1",
            )
            .fetch_optional(ctx.db())
            .await?;
            let regeln = crate::steuernummer::regeln(
                inhalt
                    .as_ref()
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            );
            let z: String = n.chars().filter(char::is_ascii_digit).collect();
            let fa = crate::steuernummer::finanzaemter(ctx).await?;
            if let Err(f) = crate::steuernummer::pruefen(&z, &regeln, &fa) {
                return Err(Error::new(
                    Code::Validation,
                    format!("the Steuernummer is not valid in the ELSTER format ({f:?})"),
                )
                .de(f.text())
                .next("Give the Steuernummer as on the Bescheid, or check the 13 digits.")
                .next_de("Gib die Steuernummer wie auf dem Bescheid an oder prüfe die 13 Ziffern."));
            }
        }
        // kb foundation/steuerliche-identifikationsmerkmale.md, "Formatprüfung"; no check digit.
        let gefuellt = |x: &Option<String>| x.as_deref().map(str::trim).filter(|x| !x.is_empty()).map(String::from);
        if gefuellt(&p.steuernummer).is_some_and(|s| s.starts_with("DE")) {
            return Err(crate::merkmale::w_idnr_statt("steuernummer"));
        }
        if let Some(u) = gefuellt(&p.ust_idnr) {
            if crate::merkmale::w_idnr_ok(&u) {
                return Err(crate::merkmale::w_idnr_statt("ust_idnr"));
            }
            if !crate::merkmale::ust_idnr_ok(&u) {
                return Err(crate::merkmale::format_falsch(
                    "ust_idnr",
                    "a German USt-IdNr. is DE and nine digits (§ 27a UStG)",
                    "Eine deutsche USt-IdNr. besteht aus DE und neun Ziffern (§ 27a UStG).",
                ));
            }
        }
        if gefuellt(&p.wirtschafts_idnr).is_some_and(|w| !crate::merkmale::w_idnr_ok(&w)) {
            return Err(crate::merkmale::format_falsch(
                "wirtschafts_idnr",
                "a Wirtschafts-Identifikationsnummer is DE, nine digits, a hyphen and five digits (§ 139c AO)",
                "Eine Wirtschafts-Identifikationsnummer besteht aus DE, neun Ziffern, Bindestrich und fünf Ziffern (§ 139c AO).",
            ));
        }
        let zugang: serde_json::Map<String, Value> = p
            .zugegangen_am
            .map(|d| {
                [
                    ("steuernummer", &p.steuernummer),
                    ("ust_idnr", &p.ust_idnr),
                    ("wirtschafts_idnr", &p.wirtschafts_idnr),
                    ("unternehmernummer", &p.unternehmernummer),
                    ("betriebsnummer", &p.betriebsnummer),
                ]
                .into_iter()
                .filter(|(_, v)| v.is_some())
                .map(|(k, _)| (k.to_string(), json!(d)))
                .collect()
            })
            .unwrap_or_default();
        // I-26: free until the first Meldung, then only as a recorded change with a reason.
        let identitaet = p.anzeigename.as_ref().is_some_and(|n| *n != vorher.anzeigename)
            || p.steuernummer.is_some() && p.steuernummer != vorher.steuernummer
            || p.ust_idnr.is_some() && p.ust_idnr != vorher.ust_idnr;
        if identitaet && ctx.begruendung().is_none_or(|b| b.trim().is_empty()) && gemeldet(ctx).await? {
            return Err(Error::new(
                Code::Validation,
                "after the first Meldung name, Steuernummer and USt-IdNr. change only with a Begründung",
            )
            .de("Nach der ersten Meldung ändern sich Name, Steuernummer und USt-IdNr. nur mit einer Begründung.")
            .next(
                "Give the reason as the call's rationale, for example the letter of the Finanzamt or the entry in the register.",
            )
            .next_de("Gib die Begründung an, etwa das Schreiben des Finanzamts oder die Eintragung im Register."));
        }
        let context = p.context.as_deref().map(str::trim);
        if let Some(c) = context
            && (c.chars().count() > CONTEXT_MAX
                || c.chars()
                    .any(|z| (z.is_control() && z != '\n' && z != '\r') || decuma_commands::format_zeichen(z)))
        {
            return Err(Error::new(
                Code::Validation,
                format!(
                    "context holds at most {CONTEXT_MAX} characters and no control characters other than line breaks"
                ),
            )
            .de(format!(
                "Der Kontext hat höchstens {CONTEXT_MAX} Zeichen und keine Steuerzeichen außer Zeilenumbrüchen."
            ))
            .next("Shorten the text to what an agent needs to read the Belege.")
            .next_de("Kürze den Text auf das, was zum Verständnis der Belege nötig ist."));
        }
        let gespeichert = sqlx::query(
            "update mandant set anzeigename = coalesce($2, anzeigename), steuernummer = coalesce($3, steuernummer),
               ust_idnr = coalesce($4, ust_idnr), finanzamt = coalesce($5, finanzamt),
               registergericht = coalesce($6, registergericht), registernummer = coalesce($7, registernummer),
               strasse = coalesce($8, strasse), plz = coalesce($9, plz), ort = coalesce($10, ort),
               wirtschafts_idnr = coalesce($11, wirtschafts_idnr), unternehmernummer = coalesce($12, unternehmernummer),
               betriebsnummer = coalesce($13, betriebsnummer), nummern_zugang = nummern_zugang || $14,
               context = case when $15::text is null then context else nullif($15, '') end
             where mandant_id = $1
             returning anzeigename, steuernummer, ust_idnr, finanzamt, registergericht, registernummer, strasse, plz, ort,
               wirtschafts_idnr, unternehmernummer, betriebsnummer, context",
        )
        .bind(ctx.target.id())
        .bind(&p.anzeigename)
        .bind(&p.steuernummer)
        .bind(&p.ust_idnr)
        .bind(&p.finanzamt)
        .bind(&p.registergericht)
        .bind(&p.registernummer)
        .bind(&p.strasse)
        .bind(&p.plz)
        .bind(&p.ort)
        .bind(&p.wirtschafts_idnr)
        .bind(&p.unternehmernummer)
        .bind(&p.betriebsnummer)
        .bind(Value::Object(zugang))
        .bind(context)
        .fetch_one(ctx.db())
        .await?;
        // The result is the stored master data, not the payload: a field left out shows its value
        // (api-run M13).
        let o = |i: usize| sqlx::Row::try_get::<Option<String>, _>(&gespeichert, i);
        let p = StammdatenPayload {
            anzeigename: o(0)?,
            steuernummer: o(1)?,
            ust_idnr: o(2)?,
            finanzamt: o(3)?,
            registergericht: o(4)?,
            registernummer: o(5)?,
            strasse: o(6)?,
            plz: o(7)?,
            ort: o(8)?,
            wirtschafts_idnr: o(9)?,
            unternehmernummer: o(10)?,
            betriebsnummer: o(11)?,
            context: o(12)?,
            ..p
        };
        if let Some(v) = verlegung {
            let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
            sqlx::query(
                "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, 'sitzverlegung', $3, $4, $5)",
            )
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(v)
            .bind(actor)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        ctx.emit("master_data.changed", json!({}));
        if p.ust_idnr != vorher.ust_idnr {
            warn_own_ust_idnr(ctx).await?;
        }
        let w_idnr: Option<String> = sqlx::query_scalar("select wirtschafts_idnr from mandant where mandant_id = $1")
            .bind(ctx.target.id())
            .fetch_one(ctx.db())
            .await?;
        let wirtschafts_idnr_proposal = match (&p.ust_idnr, p.zugegangen_am, w_idnr) {
            (Some(u), Some(am), None) => crate::merkmale::w_idnr_vorschlag(u, am),
            _ => None,
        };
        Ok(StammdatenGesetzt {
            gesetzt: p,
            vorher,
            wirtschafts_idnr_proposal,
        })
    }
}

// Internal: kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Eigene USt-IdNr."; Abschnitt 27a.1 Abs. 1 Satz 6 UStAE
/// The warning that the own USt-IdNr. is stored twice and differs: one Unternehmer has one, so one of
/// the two is wrong, old or another's. Until cleared only the master data's counts.
pub async fn warn_own_ust_idnr(ctx: &mut Ctx) -> Result<(), Error> {
    let differs: bool = sqlx::query_scalar(
        "select count(distinct upper(regexp_replace(n, '[^A-Za-z0-9]', '', 'g'))) > 1
             and (select count(distinct person_id) from betrieb) < 2 from (
           select ust_idnr n from mandant where mandant_id = $1
           union all select absender->>'ust_idnr' from rechnungsangaben) x
         where regexp_replace(n, '[^A-Za-z0-9]', '', 'g') ~* '^DE'",
    )
    .bind(ctx.target.id())
    .fetch_one(ctx.db())
    .await?;
    if differs {
        ctx.warn(
            "own_ust_idnr_differs",
            "Two different USt-IdNr. are stored as your own, in the master data and the invoice details; a business has one. Until you correct one, only the one of the master data counts as yours on incoming invoices; without one there, none does.",
            "In den Stammdaten und den Rechnungsangaben stehen verschiedene eigene USt-IdNr.; ein Unternehmen hat nur eine. Bis du eine berichtigst, zählt auf Eingangsrechnungen nur die der Stammdaten als deine; steht dort keine, zählt keine.",
        );
    }
    Ok(())
}

/// Besteuerung nach vereinbarten (soll) or vereinnahmten (ist) Entgelten, § 20 UStG
/// (https://www.gesetze-im-internet.de/ustg_1980/__20.html, retrieved 2026-11-23).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Besteuerungsart {
    Ist,
    Soll,
}

/// Kalendermonat or Kalendervierteljahr, or befreit by the Finanzamt, § 18 Abs. 2 UStG
/// (https://www.gesetze-im-internet.de/ustg_1980/__18.html, retrieved 2026-11-23). Stored only;
/// no rule is computed from it here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Voranmeldungszeitraum {
    Monat,
    Quartal,
    Befreit,
}

/// The master data that change from one year to the next. Each given field is appended with
/// `gueltig_ab`; an earlier value stays for the dates before.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AbPayload {
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    #[serde(default)]
    pub besteuerungsart: Option<Besteuerungsart>,
    #[serde(default)]
    pub voranmeldungszeitraum: Option<Voranmeldungszeitraum>,
    #[serde(default)]
    pub kleinunternehmer: Option<bool>,
    /// First month of the Wirtschaftsjahr, 1 to 12.
    #[serde(default)]
    pub wirtschaftsjahr_beginn_monat: Option<u8>,
    /// Dauerfristverlängerung (§ 46 UStDV): only `false` (no change) is accepted here; its Antrag sets
    /// it (dauerfristverlaengerung.get, then dauerfristverlaengerung.release, or .record_external).
    #[serde(default)]
    pub dauerfristverlaengerung: Option<bool>,
    /// The Land of the Finanzamt; its public holidays move a Frist (§ 108 Abs. 3 AO).
    #[serde(default)]
    pub finanzamt_land: Option<crate::fristen::Land>,
    /// The Verzicht on the Kleinunternehmer status (§ 19 Abs. 3 UStG): from 1 January of its first
    /// year or from the start of the activity, binding five calendar years; sets
    /// `kleinunternehmer: false` from that day.
    #[serde(default)]
    pub kleinunternehmer_verzicht: Option<bool>,
    /// The business began on `gueltig_ab`: its year is the year of foundation (Abschnitt 19.1
    /// Abs. 3 UStAE).
    #[serde(default)]
    pub taetigkeit_beginn: Option<bool>,
    // Internal: Reports 1; kb jahresabschluss/euer-und-anlage-aveuer.md
    /// How the profit is determined: by a balance sheet or by an Einnahmenüberschussrechnung. A
    /// juristische Person always keeps books.
    #[serde(default)]
    pub gewinnermittlung: Option<Gewinnermittlung>,
    /// Someone who advises the Mandant (§ 149 Abs. 3 AO) prepares the yearly returns from this
    /// year on: the later Abgabefrist applies (Steuern > Einstellungen).
    #[serde(default)]
    pub berater_fuer_erklaerungen: Option<bool>,
    /// The Umsatzsteuer of the previous calendar year in Euro (converted to a full year when the
    /// activity began in it), valid from 1 January of the year it decides the period of
    /// (§ 18 Abs. 2 UStG).
    #[serde(default)]
    pub steuer_vorjahr: Option<decuma_core::Betrag>,
    /// The Gesamtumsatz (§ 19 Abs. 2 UStG) of the previous calendar year in Euro, with `gueltig_ab`
    /// 1 January of the year it decides: the transition of § 27 Abs. 38 Nr. 2 UStG for e-invoices
    /// and the Kleinunternehmer limit of the previous year (instead of the sum of the books).
    #[serde(default)]
    pub gesamtumsatz_vorjahr: Option<decuma_core::Betrag>,
    /// Whether a GWG written off at once also shows as an Abgang in the Anlagenspiegel of its year
    /// (the one of § 284 Abs. 3 HGB and the one of the E-Bilanz alike). Without a value: no; the book
    /// value and the result are the same either way.
    #[serde(default)]
    pub gwg_als_abgang: Option<bool>,
    // Internal: kb foundation/steuernummer-elster-format.md
    /// The Bundesfinanzamtsnummer (four digits) of the Finanzamt, for a Steuernummer whose Bescheid
    /// leaves the Finanzamt out.
    #[serde(default)]
    pub bundesfinanzamtsnummer: Option<String>,
    // Internal: kb fristen/jahreserklaerungen-nach-rechtsform.md, "Folgen für die Software"
    /// A Verein: it pursues steuerbegünstigte Zwecke (§ 5 Abs. 1 Nr. 9 KStG, § 3 Nr. 6 GewStG).
    #[serde(default)]
    pub steuerbeguenstigt: Option<bool>,
    /// A Verein: it is Unternehmer (§ 2 UStG) and files the Umsatzsteuererklärung.
    #[serde(default)]
    pub unternehmer: Option<bool>,
    /// A Verein: the receipts including Umsatzsteuer of its wirtschaftliche Geschäftsbetriebe in the
    /// year (§ 64 Abs. 3 AO), in Euro, valid from 1 January of that year.
    #[serde(default)]
    pub wirtschaftlicher_geschaeftsbetrieb_receipts: Option<decuma_core::Betrag>,
    /// The Gewerbeertrag of the year in Euro (§ 7 GewStG), valid from 1 January of that year: decides
    /// the Gewerbesteuererklärung of a natürliche Person, a Personengesellschaft or a Verein.
    #[serde(default)]
    pub gewerbeertrag: Option<decuma_core::Betrag>,
    /// A vortragsfähiger Fehlbetrag (§ 10a GewStG) was festgestellt at the end of the year before,
    /// valid from 1 January of the year it decides (§ 25 Abs. 1 Nr. 6 GewStDV).
    #[serde(default)]
    pub fehlbetrag_festgestellt: Option<bool>,
    /// The yearly returns of the year the Finanzamt asked for (§ 149 Abs. 1 Satz 2 AO, § 25 Abs. 1
    /// Nr. 7 GewStDV), valid from 1 January of that year: listed by frist.list as due whatever the
    /// limits say. One of REQUESTABLE_RETURNS each; an empty list takes the request back.
    #[serde(default)]
    pub requested_returns: Option<Vec<String>>,
    /// A Kleinunternehmer's answers before the first innergemeinschaftlicher Erwerb of the year
    /// (§ 1a Abs. 3 to 5 UStG), valid from 1 January of that year; a use of the USt-IdNr. or a
    /// Verzicht binds until a revocation, which takes effect at the earliest on 1 January of the
    /// second year after it (§ 1a Abs. 4 Satz 3 UStG).
    #[serde(default)]
    pub erwerbsschwelle: Option<Erwerbsschwelle>,
    /// Whether there are tax-free turnovers without the deduction of Vorsteuer (§ 15 Abs. 2 Satz 1
    /// Nr. 1 UStG).
    #[serde(default)]
    pub exempt_turnover: Option<bool>,
    /// What the company does in a few words ("Art des Unternehmens"), at most 25 characters; a person states it.
    #[serde(default)]
    #[schemars(length(max = 25))]
    pub business_kind: Option<String>,
    /// The registered name the Mandant files with directly to ELSTER (Firma as registered), from
    /// this date on; the first one also for every earlier period; without one the display name; an
    /// empty one takes it back. Invoices keep their own name.
    #[serde(default)]
    #[schemars(length(max = 256))]
    pub legal_name: Option<String>,
    /// The name for ELSTER fields too short for the registered name, at most 45 characters; the
    /// first one also for every earlier period; an empty one takes it back.
    #[serde(default)]
    #[schemars(length(max = 45))]
    pub short_name: Option<String>,
}

// kb umsatzsteuer/kleinunternehmer-19-ustg.md, "Folgen für die Software" Nr. 8.
/// The three questions before the first Erwerb of a Kleinunternehmer (§ 1a Abs. 3 to 5 UStG).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Erwerbsschwelle {
    /// The own USt-IdNr. was used toward the supplier, or the Verzicht on the Erwerbsschwelle was
    /// declared (§ 1a Abs. 4 UStG).
    pub ust_idnr_used_or_waiver: bool,
    /// New vehicles or goods subject to excise duty (§ 1a Abs. 5 UStG).
    pub new_vehicle_or_excise_goods: bool,
    /// The Entgelte for such Erwerbe (without those of Abs. 5) exceeded 12.500 Euro last year or
    /// are expected to exceed it this year (§ 1a Abs. 3 Nr. 2 UStG, Abschnitt 1a.1 Abs. 2 UStAE).
    pub above_threshold: bool,
    /// The Verzicht is revoked from this year on; at the earliest from the second year after the
    /// last year with a use of the USt-IdNr. or a Verzicht (§ 1a Abs. 4 Satz 3 UStG).
    #[serde(default)]
    pub waiver_revoked: bool,
}

impl Erwerbsschwelle {
    /// Whether a purchase of goods from another member state in `jahr` is an Erwerb, from the
    /// answers per year (`eintraege`, any order): any yes of the year, or a use of the USt-IdNr. or
    /// Verzicht of the year or an earlier one not revoked since (kb kleinunternehmer-19-ustg.md,
    /// Nr. 8; ustva-ku-024); else none, even if the Erwerbe exceed the threshold later in the year
    /// (Abschnitt 1a.1 Abs. 2 Satz 5 UStAE). None: the year is not answered and nothing binds.
    pub fn erwerb(jahr: i32, eintraege: &[(i32, Self)]) -> Option<bool> {
        let letzte = |f: fn(&Self) -> bool| eintraege.iter().filter(|(j, e)| *j <= jahr && f(e)).map(|x| x.0).max();
        let bindet = match (letzte(|e| e.ust_idnr_used_or_waiver), letzte(|e| e.waiver_revoked)) {
            (Some(v), Some(w)) => v >= w,
            (v, _) => v.is_some(),
        };
        match eintraege.iter().find(|x| x.0 == jahr) {
            Some((_, a)) => Some(bindet || a.new_vehicle_or_excise_goods || a.above_threshold),
            None => bindet.then_some(true),
        }
    }

    /// A revocation in `jahr`: refused before the second year after the last year with a use or
    /// Verzicht (the binding covers that year and the next); the first year it may take effect.
    pub fn earliest_revocation(jahr: i32, eintraege: &[(i32, Self)]) -> Result<(), i32> {
        match eintraege
            .iter()
            .filter(|(j, e)| *j <= jahr && e.ust_idnr_used_or_waiver)
            .map(|x| x.0)
            .max()
        {
            Some(v) if jahr < v + 2 => Err(v + 2),
            _ => Ok(()),
        }
    }
}

/// The answers on the Erwerbsschwelle per year (master data `erwerbsschwelle`, newest entry of
/// each year).
pub async fn erwerbsschwellen(ctx: &mut Ctx) -> Result<Vec<(i32, Erwerbsschwelle)>, Error> {
    let rows: Vec<(NaiveDate, Value)> =
        sqlx::query_as("select gueltig_ab, wert from stammdaten_stand where feld = 'erwerbsschwelle'")
            .fetch_all(ctx.db())
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(d, w)| Some((d.year(), serde_json::from_value(w).ok()?)))
        .collect())
}

/// The yearly returns a request of the Finanzamt can name: the Meldungsarten of frist.list
/// (decuma_meldung::JAHRESERKLAERUNG, decuma_erklaerung KST, GEWST, FESTSTELLUNG, EINKOMMENSTEUER).
pub const REQUESTABLE_RETURNS: [&str; 5] = [
    "umsatzsteuererklaerung",
    "koerperschaftsteuererklaerung",
    "gewerbesteuererklaerung",
    "feststellungserklaerung",
    "einkommensteuer",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Gewinnermittlung {
    Bilanz,
    Einnahmenueberschuss,
}

/// The Gewinnermittlung on a day: always `bilanz` for a Kapitalgesellschaft (GmbH, UG: § 13 Abs. 3
/// GmbHG, § 6 Abs. 1, § 238 Abs. 1 HGB, § 140 AO, kb jahresabschluss/euer-und-anlage-aveuer.md),
/// else the master data; none when unset. The first value recorded holds from the start of the
/// first Wirtschaftsjahr in Decuma (the year the Mandant was created, or of its earliest Buchung),
/// so no year kept in Decuma is asked twice and no year before Decuma is claimed.
pub async fn gewinnermittlung(ctx: &mut Ctx, tag: NaiveDate) -> Result<Option<Gewinnermittlung>, Error> {
    if roh(ctx).await?.1.is_some_and(Rechtsform::kapitalgesellschaft) {
        return Ok(Some(Gewinnermittlung::Bilanz));
    }
    let v: Option<Value> = sqlx::query_scalar(
        "select coalesce(
           (select wert from stammdaten_stand where feld = 'gewinnermittlung' and gueltig_ab <= $1
             order by gueltig_ab desc limit 1),
           (select wert from stammdaten_stand where feld = 'gewinnermittlung' and $1 >= (
              select make_date(extract(year from a)::int - (extract(month from a)::int < m)::int, m, 1)
              from (select least((select min(datum) from buchung), (select erstellt_am::date from mandant where mandant_id = $2)) a,
                           coalesce((select (wert #>> '{}')::int from stammdaten_stand where feld = 'wirtschaftsjahr_beginn_monat'
                                     order by gueltig_ab limit 1), 1) m) x)
             order by gueltig_ab limit 1))",
    )
    .bind(tag)
    .bind(ctx.target.id())
    .fetch_optional(ctx.db())
    .await?
    .flatten();
    v.map(serde_json::from_value).transpose().map_err(internal)
}

/// The proposal while the Gewinnermittlung is unset (kb jahresabschluss/euer-und-anlage-aveuer.md,
/// "Wer die Einnahmenüberschussrechnung nutzen darf"): `bilanz` for a Kapitalgesellschaft (no
/// choice); the Einnahmenüberschussrechnung for a natürliche Person, which a Freiberufler may always
/// use and a Gewerbetreibender without Buchführungspflicht until the Finanzamt's notice; the
/// person confirms it. None for a Personengesellschaft.
pub fn vorschlag(art: Mandantenart, rf: Option<Rechtsform>) -> Option<Gewinnermittlung> {
    if rf.is_some_and(Rechtsform::kapitalgesellschaft) {
        Some(Gewinnermittlung::Bilanz)
    } else if art == Mandantenart::NatuerlichePerson {
        Some(Gewinnermittlung::Einnahmenueberschuss)
    } else {
        None
    }
}

pub async fn gewinnermittlung_vorschlag(ctx: &mut Ctx) -> Result<Option<Gewinnermittlung>, Error> {
    let (art, rf) = roh(ctx).await?;
    Ok(vorschlag(art, rf))
}

/// The Rückfrage for an unset Gewinnermittlung, with the proposal: an unset value is asked, never
/// read as either way.
pub async fn gewinnermittlung_fehlt(ctx: &mut Ctx) -> Result<Error, Error> {
    let e = Error::new(
        Code::Conflict,
        "how this Betrieb determines its profit is not stated yet",
    )
    .de("Wie dieser Betrieb den Gewinn ermittelt, ist noch nicht angegeben.");
    Ok(match gewinnermittlung_vorschlag(ctx).await? {
        Some(Gewinnermittlung::Einnahmenueberschuss) => e
            .next("Confirm the proposal, the Einnahmenüberschussrechnung, or choose bilanz: master_data.set_from with gewinnermittlung (in the app: Steuern > Einstellungen).")
            .next_de("Vorschlag Einnahmenüberschussrechnung unter Steuern > Einstellungen bestätigen oder Bilanz wählen"),
        _ => e
            .next("State it: master_data.set_from with gewinnermittlung einnahmenueberschuss or bilanz (in the app: Steuern > Einstellungen).")
            .next_de("Gewinnermittlung unter Steuern > Einstellungen angeben"),
    })
}

pub struct StammdatenAbSetzen;

impl Command for StammdatenAbSetzen {
    const NAME: &'static str = "master_data.set_from";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Set Besteuerungsart, Voranmeldungszeitraum, Kleinunternehmer status, Wirtschaftsjahr, Dauerfristverlängerung, Land of the Finanzamt or the registered name and short name for ELSTER (legal_name, short_name) from a date on; earlier values stay for earlier dates.";
    type Payload = AbPayload;
    type Output = AbPayload;
    async fn handle(p: AbPayload, ctx: &mut Ctx) -> Result<AbPayload, Error> {
        if p.gesamtumsatz_vorjahr.is_some()
            && ((p.gueltig_ab.month(), p.gueltig_ab.day()) != (1, 1)
                || p.gesamtumsatz_vorjahr.is_some_and(|b| b.is_sign_negative()))
        {
            return Err(Error::new(
                Code::Validation,
                "gesamtumsatz_vorjahr is the turnover of the previous calendar year (0 or more), valid from 1 January",
            )
            .de("gesamtumsatz_vorjahr ist der Umsatz des vorangegangenen Kalenderjahres (0 oder mehr), gültig ab dem 1. Januar.")
            .next(format!("Set gueltig_ab to {}-01-01.", p.gueltig_ab.year()))
            .next_de(format!("Setze gueltig_ab auf den 1. Januar {}.", p.gueltig_ab.year())));
        }
        if let Some(k) = p.business_kind.as_deref().map(str::trim) {
            if !ctx.decides_as_person() {
                return Err(Error::new(Code::NeedsHuman, "a person states the kind of the business")
                    .de("Die Art des Unternehmens gibt ein Mensch an.")
                    .next("Ask a person of the Mandant to enter it.")
                    .next_de("Bitte eine Person, sie einzutragen."));
            }
            if k.is_empty() || k.chars().count() > 25 {
                return Err(
                    Error::new(Code::Validation, "the kind of the business has 1 to 25 characters")
                        .de("Die Art des Unternehmens hat 1 bis 25 Zeichen.")
                        .next("Shorten it to a few words.")
                        .next_de("Kürze sie auf wenige Wörter."),
                );
            }
        }
        // An empty name takes the earlier one back; edge spaces go, the rest is refused, never changed.
        for (field, k, max) in [("legal_name", &p.legal_name, 256), ("short_name", &p.short_name, 45)] {
            if let Some(e) = k
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .and_then(|k| crate::elster_name::refusal(field, k, max))
            {
                return Err(e);
            }
        }
        let jahresanfang = (p.gueltig_ab.month(), p.gueltig_ab.day()) == (1, 1);
        if !jahresanfang
            && (p.gewerbeertrag.is_some()
                || p.wirtschaftlicher_geschaeftsbetrieb_receipts.is_some()
                || p.fehlbetrag_festgestellt.is_some()
                || p.requested_returns.is_some()
                || p.erwerbsschwelle.is_some())
            || p.wirtschaftlicher_geschaeftsbetrieb_receipts
                .is_some_and(|b| b.is_sign_negative())
        {
            return Err(Error::new(
                Code::Validation,
                "gewerbeertrag, wirtschaftlicher_geschaeftsbetrieb_receipts (0 or more), fehlbetrag_festgestellt and requested_returns belong to a year, valid from its 1 January",
            )
            .de("gewerbeertrag, wirtschaftlicher_geschaeftsbetrieb_receipts (0 oder mehr), fehlbetrag_festgestellt und requested_returns gehören zu einem Jahr und gelten ab seinem 1. Januar.")
            .next(format!("Set valid_from to {}-01-01.", p.gueltig_ab.year()))
            .next_de(format!("Setze valid_from auf den 1. Januar {}.", p.gueltig_ab.year())));
        }
        if let Some(e) = p.erwerbsschwelle.filter(|e| e.waiver_revoked) {
            let jahr = p.gueltig_ab.year();
            let mut alle = erwerbsschwellen(ctx).await?;
            alle.retain(|x| x.0 != jahr);
            alle.push((jahr, e));
            if let Err(ab) = Erwerbsschwelle::earliest_revocation(jahr, &alle) {
                return Err(Error::new(
                    Code::Validation,
                    format!("the use of the USt-IdNr. or the Verzicht binds until 31 December {}; a revocation takes effect from 1 January {ab} at the earliest (§ 1a Abs. 4 Satz 3 UStG)", ab - 1),
                )
                .de(format!("Die Verwendung der USt-IdNr. oder der Verzicht bindet bis zum 31.12.{}; ein Widerruf wirkt frühestens ab dem 01.01.{ab} (§ 1a Abs. 4 Satz 3 UStG).", ab - 1))
                .next(format!("Record the revocation with valid_from {ab}-01-01 or later."))
                .next_de(format!("Erfasse den Widerruf für den 01.01.{ab} oder später.")));
            }
        }
        if (p.steuerbeguenstigt.is_some()
            || p.unternehmer.is_some()
            || p.wirtschaftlicher_geschaeftsbetrieb_receipts.is_some())
            && roh(ctx).await?.1 != Some(Rechtsform::Ev)
        {
            return Err(Error::new(
                Code::Validation,
                "steuerbeguenstigt, unternehmer and wirtschaftlicher_geschaeftsbetrieb_receipts are stated for a Verein",
            )
            .de("steuerbeguenstigt, unternehmer und wirtschaftlicher_geschaeftsbetrieb_receipts gibt ein Verein an.")
            .next("Leave them out, or set the Rechtsform ev with legal_form.set.")
            .next_de("Lass sie weg oder setze die Rechtsform eingetragener Verein."));
        }
        if p.bundesfinanzamtsnummer
            .as_ref()
            .is_some_and(|b| b.len() != 4 || !b.bytes().all(|x| x.is_ascii_digit()))
        {
            return Err(
                Error::new(Code::Validation, "the Bundesfinanzamtsnummer has four digits")
                    .de("Die Bundesfinanzamtsnummer hat vier Ziffern."),
            );
        }
        if let Some(b) = &p.bundesfinanzamtsnummer {
            let fa = crate::steuernummer::finanzaemter(ctx).await?;
            if !fa.is_empty() && !fa.iter().any(|f| &f.bufa == b) {
                return Err(
                    Error::new(Code::Validation, format!("{b} is no Finanzamt supported by ELSTER"))
                        .de(format!("{b} ist kein Finanzamt, das ELSTER kennt."))
                        .next("Choose the Finanzamt from tax_office.list.")
                        .next_de("Wähle das Finanzamt aus der Liste."),
                );
            }
        }
        if let Some(x) = p
            .requested_returns
            .iter()
            .flatten()
            .find(|x| !REQUESTABLE_RETURNS.contains(&x.as_str()))
        {
            return Err(Error::new(
                Code::Validation,
                format!(
                    "{x} is no yearly return; requested_returns names {}",
                    REQUESTABLE_RETURNS.join(", ")
                ),
            )
            .de(format!(
                "{x} ist keine Jahreserklärung; requested_returns nennt {}.",
                REQUESTABLE_RETURNS.join(", ")
            )));
        }
        if p.wirtschaftsjahr_beginn_monat.is_some_and(|m| !(1..=12).contains(&m)) {
            return Err(
                Error::new(Code::Validation, "wirtschaftsjahr_beginn_monat is a month, 1 to 12")
                    .de("Der Beginn des Wirtschaftsjahrs ist ein Monat von 1 bis 12."),
            );
        }
        // A Verzicht from the start of the activity (Abschnitt 19.3 Abs. 1 Satz 5 Nr. 1 UStAE, kb
        // umsatzsteuer/kleinunternehmer-19-ustg.md): the Mandant was never a Kleinunternehmer, so no
        // change is recorded and no Kennzahl 70 follows (the kb does not name one for this case
        // [nicht verifiziert]).
        let ab_beginn = p.kleinunternehmer_verzicht == Some(true)
            && (p.taetigkeit_beginn == Some(true)
                || sqlx::query_scalar::<_, Option<NaiveDate>>("select min(taetigkeit_beginn) from betrieb")
                    .fetch_one(ctx.db())
                    .await?
                    == Some(p.gueltig_ab));
        if p.kleinunternehmer_verzicht == Some(true) {
            if (p.gueltig_ab.month(), p.gueltig_ab.day()) != (1, 1) && !ab_beginn {
                return Err(Error::new(
                    Code::Validation,
                    "the Verzicht (§ 19 Abs. 3 UStG) applies from 1 January of a year, or from the start of the activity",
                )
                .de("Der Verzicht (§ 19 Abs. 3 UStG) gilt ab dem 1. Januar eines Jahres oder ab Beginn der Tätigkeit.")
                .next(format!("Set gueltig_ab to {}-01-01, or to the day the activity began (taetigkeit_beginn).", p.gueltig_ab.year()))
                .next_de(format!("Setze gueltig_ab auf den 1. Januar {} oder auf den Tag, an dem die Tätigkeit begann (taetigkeit_beginn).", p.gueltig_ab.year())));
            }
            if p.kleinunternehmer == Some(true) {
                return Err(Error::new(Code::Validation, "a Verzicht means kleinunternehmer false")
                    .de("Ein Verzicht bedeutet kleinunternehmer: false."));
            }
        }
        if p.kleinunternehmer == Some(true) {
            let verzicht: Option<NaiveDate> = sqlx::query_scalar(
                "select max(gueltig_ab) from stammdaten_stand where feld = 'kleinunternehmer_verzicht' and wert = 'true'::jsonb",
            )
            .fetch_one(ctx.db())
            .await?;
            if let Some(v) = verzicht
                && p.gueltig_ab < NaiveDate::from_ymd_opt(v.year() + 5, 1, 1).unwrap_or(NaiveDate::MAX)
            {
                return Err(Error::new(
                    Code::Conflict,
                    format!("the Verzicht from {v} binds five calendar years (§ 19 Abs. 3 Satz 3 UStG); the status can return from 1 January {} at the earliest", v.year() + 5),
                )
                .de(format!("Der Verzicht ab {} bindet fünf Kalenderjahre (§ 19 Abs. 3 Satz 3 UStG); der Status ist frühestens ab dem 1. Januar {} wieder möglich.", decuma_commands::Sprache::De.tag(v), v.year() + 5))
                .next(format!("Set gueltig_ab to {}-01-01 or later.", v.year() + 5))
                .next_de(format!("Setze gueltig_ab auf den 1. Januar {} oder später.", v.year() + 5)));
            }
        }
        // The first Kleinunternehmer status of a Mandant, set "from today" (onboarding, questionnaire):
        // the person chose the status for the business, so it applies from the Tätigkeitsbeginn when
        // that lies in the current year or later, else from 1 January of the current year (owner
        // decision, ADR 0028). Without a Tätigkeitsbeginn the business counts as older.
        let mut ku_ab = p.gueltig_ab;
        if p.kleinunternehmer == Some(true)
            && p.gueltig_ab == ctx.heute()
            && !sqlx::query_scalar::<_, bool>(
                "select exists(select 1 from stammdaten_stand where feld = 'kleinunternehmer')",
            )
            .fetch_one(ctx.db())
            .await?
        {
            let beginn = match p.taetigkeit_beginn {
                Some(true) => Some(p.gueltig_ab),
                _ => {
                    sqlx::query_scalar::<_, Option<NaiveDate>>("select min(taetigkeit_beginn) from betrieb")
                        .fetch_one(ctx.db())
                        .await?
                }
            };
            let jahresanfang = NaiveDate::from_ymd_opt(ctx.heute().year(), 1, 1).unwrap_or(p.gueltig_ab);
            ku_ab = beginn.filter(|b| *b >= jahresanfang).unwrap_or(jahresanfang);
        }
        if p.gewinnermittlung == Some(Gewinnermittlung::Einnahmenueberschuss)
            && roh(ctx).await?.1.is_some_and(Rechtsform::kapitalgesellschaft)
        {
            return Err(Error::new(
                Code::Validation,
                "a Kapitalgesellschaft keeps books by law and determines its profit by a balance sheet",
            )
            .de("Eine Kapitalgesellschaft ist buchführungspflichtig und ermittelt den Gewinn durch Bilanz.")
            .next("Leave gewinnermittlung out; it is bilanz.")
            .next_de("Lass gewinnermittlung weg; es gilt bilanz."));
        }
        // The first Voranmeldungszeitraum, set "from today" (onboarding): what the Finanzamt set
        // holds for the calendar year, so it applies from 1 January, or from the Tätigkeitsbeginn
        // when that lies in the current year (D-274; kb umsatzsteuer/wer-muss-eine-voranmeldung-
        // abgeben.md, "Folgen für die Software": the period from the Stammdatum with its year).
        let mut vaz_ab = p.gueltig_ab;
        if p.voranmeldungszeitraum.is_some()
            && p.gueltig_ab == ctx.heute()
            && !sqlx::query_scalar::<_, bool>(
                "select exists(select 1 from stammdaten_stand where feld = 'voranmeldungszeitraum')",
            )
            .fetch_one(ctx.db())
            .await?
        {
            let beginn = sqlx::query_scalar::<_, Option<NaiveDate>>("select min(taetigkeit_beginn) from betrieb")
                .fetch_one(ctx.db())
                .await?;
            let jahresanfang = NaiveDate::from_ymd_opt(ctx.heute().year(), 1, 1).unwrap_or(p.gueltig_ab);
            vaz_ab = beginn.filter(|b| *b >= jahresanfang).unwrap_or(jahresanfang);
        }
        // Only its Antrag (a Meldung, filed or recorded as filed elsewhere) sets the
        // Dauerfristverlängerung, and dauerfristverlaengerung.end ends it (Verwaltung 1, I-12).
        // `false` is the state without an Antrag: accepted as no change.
        if p.dauerfristverlaengerung == Some(true) {
            return Err(Error::new(
                Code::Validation,
                "the Dauerfristverlängerung is set by its Antrag, not as a setting",
            )
            .de("Die Dauerfristverlängerung entsteht durch ihren Antrag, nicht durch eine Einstellung.")
            .next("File the Antrag (dauerfristverlaengerung.get, then dauerfristverlaengerung.release), record one filed elsewhere (dauerfristverlaengerung.record_external), or end it (dauerfristverlaengerung.end).")
            .next_de("Antrag unter Steuern > Verwaltung > Anträge stellen oder einen anderswo gestellten als extern abgegeben erfassen"));
        }
        // The Beginn is the Stammdatum of the Betrieb (one field); this shortcut sets it for the only one.
        if p.taetigkeit_beginn == Some(true) {
            let n = sqlx::query("update betrieb set taetigkeit_beginn = $1 where (select count(*) from betrieb) = 1")
                .bind(p.gueltig_ab)
                .execute(ctx.db())
                .await?
                .rows_affected();
            if n != 1 {
                return Err(Error::new(
                    Code::Validation,
                    "the Beginn der Tätigkeit belongs to a Betrieb; this Mandant has not exactly one",
                )
                .de("Der Beginn der Tätigkeit gehört zu einem Betrieb; hier gibt es nicht genau einen.")
                .next("Set it per Betrieb (betrieb.set_activity).")
                .next_de("Beginn je Betrieb setzen"));
            }
        }
        let verzicht = p.kleinunternehmer_verzicht == Some(true);
        let felder = [
            (
                "besteuerungsart",
                serde_json::to_value(p.besteuerungsart).map_err(internal)?,
            ),
            (
                "voranmeldungszeitraum",
                serde_json::to_value(p.voranmeldungszeitraum).map_err(internal)?,
            ),
            (
                "kleinunternehmer",
                json!(if verzicht { Some(false) } else { p.kleinunternehmer }),
            ),
            ("kleinunternehmer_verzicht", json!(p.kleinunternehmer_verzicht)),
            (
                "kleinunternehmer_wechsel",
                if verzicht && !ab_beginn {
                    json!("verzicht")
                } else {
                    Value::Null
                },
            ),
            ("wirtschaftsjahr_beginn_monat", json!(p.wirtschaftsjahr_beginn_monat)),
            ("steuer_vorjahr", json!(p.steuer_vorjahr)),
            ("gesamtumsatz_vorjahr", json!(p.gesamtumsatz_vorjahr)),
            (
                "finanzamt_land",
                serde_json::to_value(p.finanzamt_land).map_err(internal)?,
            ),
            (
                "gewinnermittlung",
                serde_json::to_value(p.gewinnermittlung).map_err(internal)?,
            ),
            (
                "berater_fuer_erklaerungen",
                serde_json::to_value(p.berater_fuer_erklaerungen).map_err(internal)?,
            ),
            ("gwg_als_abgang", json!(p.gwg_als_abgang)),
            ("bundesfinanzamtsnummer", json!(p.bundesfinanzamtsnummer)),
            ("steuerbeguenstigt", json!(p.steuerbeguenstigt)),
            ("unternehmer", json!(p.unternehmer)),
            (
                "wirtschaftlicher_geschaeftsbetrieb_receipts",
                json!(p.wirtschaftlicher_geschaeftsbetrieb_receipts),
            ),
            ("gewerbeertrag", json!(p.gewerbeertrag)),
            ("fehlbetrag_festgestellt", json!(p.fehlbetrag_festgestellt)),
            ("requested_returns", json!(p.requested_returns)),
            ("erwerbsschwelle", json!(p.erwerbsschwelle)),
            ("exempt_turnover", json!(p.exempt_turnover)),
            ("business_kind", json!(p.business_kind.as_deref().map(str::trim))),
            ("legal_name", json!(p.legal_name.as_deref().map(str::trim))),
            ("short_name", json!(p.short_name.as_deref().map(str::trim))),
        ];
        let mut any = false;
        let mut frueher_geaendert = false;
        for (feld, wert) in felder.into_iter().filter(|(_, w)| !w.is_null()) {
            any = true;
            let hat_wert: bool = sqlx::query_scalar("select exists(select 1 from stammdaten_stand where feld = $1)")
                .bind(feld)
                .fetch_one(ctx.db())
                .await?;
            frueher_geaendert |= hat_wert && p.gueltig_ab < ctx.heute();
            let ab = match feld {
                "kleinunternehmer" => ku_ab,
                "voranmeldungszeitraum" => vaz_ab,
                _ => p.gueltig_ab,
            };
            // Set again for the same day, the newest entry wins (stammdaten_stand): a correction.
            sqlx::query(
                "insert into stammdaten_verlauf (mandant_id, feld, gueltig_ab, wert, erfasst_am) values ($1, $2, $3, $4, $5)",
            )
            .bind(ctx.target.id())
            .bind(feld)
            .bind(ab)
            .bind(wert)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        if !any && p.taetigkeit_beginn != Some(true) {
            return Err(Error::new(Code::Validation, "give at least one field").de("Gib mindestens ein Feld an."));
        }
        if frueher_geaendert {
            ctx.warn(
                "valid_from_in_past",
                "The change applies from a date in the past; check the periods since then, especially those already filed.",
                "Die Änderung gilt ab einem Tag in der Vergangenheit; prüfe die Zeiträume seitdem, besonders die schon gemeldeten.",
            );
        }
        ctx.emit("master_data.changed", json!({ "gueltig_ab": p.gueltig_ab }));
        Ok(p)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "MandantVerlaufseintrag")]
pub struct Verlaufseintrag {
    pub feld: String,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub wert: Value,
    #[serde(rename = "recorded_at")]
    pub erfasst_am: chrono::DateTime<chrono::Utc>,
}

/// The values with a valid-from date as they were set, so a sheet can show the earlier ones.
pub struct StammdatenVerlauf;

impl Command for StammdatenVerlauf {
    const NAME: &'static str = "master_data.history";
    const DESCRIPTION: &'static str = "Every value of Besteuerungsart, Voranmeldungszeitraum, Kleinunternehmer status, Wirtschaftsjahr, Dauerfristverlängerung, Land of the Finanzamt, legal_name and short_name with its valid-from date, newest first per field.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Verlaufseintrag>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Verlaufseintrag>, Error> {
        let rows: Vec<(String, NaiveDate, Value, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
            "select feld, gueltig_ab, wert, erfasst_am from stammdaten_stand order by feld, gueltig_ab desc",
        )
        .fetch_all(ctx.db())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(feld, gueltig_ab, wert, erfasst_am)| Verlaufseintrag {
                feld,
                gueltig_ab,
                wert,
                erfasst_am,
            })
            .collect())
    }
}

/// The name of a Mandant; sets the Mandant setting for the lookup.
pub(crate) async fn anzeigename(ctx: &mut Ctx, mandant: MandantId) -> Result<String, Error> {
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(mandant.to_string())
        .execute(ctx.db())
        .await?;
    Ok(
        sqlx::query_scalar("select anzeigename from mandant where mandant_id = $1")
            .bind(mandant.0)
            .fetch_one(ctx.db())
            .await?,
    )
}

/// Whether the Mandant has a complete export (payroll included) from today (the day of the installation's time zone).
pub(crate) async fn export_heute(ctx: &mut Ctx, mandant: MandantId) -> Result<bool, Error> {
    let (von, bis) = ctx.zeitzone().grenzen(ctx.heute());
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(mandant.to_string())
        .execute(ctx.db())
        .await?;
    Ok(sqlx::query_scalar(
        "select exists(select 1 from command_log where mandant_id = $1 and command = 'mandant.export'
           and at >= $2 and at < $3 and coalesce(result->>'payroll_included', 'true') = 'true')",
    )
    .bind(mandant.0)
    .bind(von)
    .bind(bis)
    .fetch_one(ctx.db())
    .await?)
}

pub(crate) fn kein_export(ctx: &mut Ctx, mandant: &str) {
    ctx.warn(
        "no_export",
        &format!("There is no export of {mandant} from today; keeping the records is your duty."),
        &format!("Von {mandant} gibt es keinen Export von heute; die Aufbewahrung der Unterlagen ist deine Pflicht."),
    );
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Datum {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct StammdatenAmTag {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub besteuerungsart: Option<Besteuerungsart>,
    pub voranmeldungszeitraum: Option<Voranmeldungszeitraum>,
    pub kleinunternehmer: Option<bool>,
    pub wirtschaftsjahr_beginn_monat: Option<u8>,
    pub dauerfristverlaengerung: Option<bool>,
    pub finanzamt_land: Option<crate::fristen::Land>,
    pub kleinunternehmer_verzicht: Option<bool>,
    pub taetigkeit_beginn: Option<bool>,
    pub gewinnermittlung: Option<Gewinnermittlung>,
    pub berater_fuer_erklaerungen: Option<bool>,
    pub steuer_vorjahr: Option<decuma_core::Betrag>,
    pub gesamtumsatz_vorjahr: Option<decuma_core::Betrag>,
    /// The registered name and the short name for ELSTER valid on the date.
    pub legal_name: Option<String>,
    pub short_name: Option<String>,
    /// The Wirtschaftsjahr containing `datum`, and the one before it (its start by the master data
    /// valid then, so a change of the Wirtschaftsjahr shows as a shorter year).
    pub fiscal_year: DateRange,
    pub previous_fiscal_year: DateRange,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DateRange {
    pub start: NaiveDate,
    pub end: NaiveDate,
}

/// The first day of the Wirtschaftsjahr that contains `tag`, for one beginning in month `monat`.
fn wj_beginn(tag: NaiveDate, monat: u32) -> NaiveDate {
    let jahr = if tag.month() >= monat {
        tag.year()
    } else {
        tag.year() - 1
    };
    NaiveDate::from_ymd_opt(jahr, monat, 1).expect("month 1 to 12")
}

/// The month the Wirtschaftsjahr begins in, by the master data valid on `tag` (default January).
async fn wj_monat(ctx: &mut Ctx, tag: NaiveDate) -> Result<u32, Error> {
    let v: Option<Value> = sqlx::query_scalar(
        "select wert from stammdaten_verlauf where feld = 'wirtschaftsjahr_beginn_monat' and gueltig_ab <= $1 order by gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    Ok(v.and_then(|v| v.as_u64()).filter(|m| (1..=12).contains(m)).unwrap_or(1) as u32)
}

/// The registered name or short name for ELSTER valid on `am`: the newest from a day up to it, else
/// the first one (it counts for every earlier period); an empty one is none.
pub async fn elster_name_am(ctx: &mut Ctx, feld: &str, am: NaiveDate) -> Result<Option<String>, Error> {
    let w: Option<Value> = sqlx::query_scalar(
        "select wert from stammdaten_stand where feld = $1
           order by gueltig_ab <= $2 desc, case when gueltig_ab <= $2 then gueltig_ab end desc, gueltig_ab limit 1",
    )
    .bind(feld)
    .bind(am)
    .fetch_optional(ctx.db())
    .await?;
    Ok(w.and_then(|v| v.as_str().map(str::to_string)).filter(|s| !s.is_empty()))
}

pub struct StammdatenGueltig;

impl Command for StammdatenGueltig {
    const NAME: &'static str = "master_data.valid";
    const DESCRIPTION: &'static str = "The values of Besteuerungsart, Voranmeldungszeitraum, Kleinunternehmer status, Wirtschaftsjahr, Dauerfristverlängerung, Land of the Finanzamt, legal_name and short_name valid on a date.";
    const KIND: Kind = Kind::Query;
    type Payload = Datum;
    type Output = StammdatenAmTag;
    async fn handle(p: Datum, ctx: &mut Ctx) -> Result<StammdatenAmTag, Error> {
        let beginn = wj_beginn(p.datum, wj_monat(ctx, p.datum).await?);
        let fiscal_year = DateRange {
            start: beginn,
            end: beginn + chrono::Months::new(12) - chrono::Days::new(1),
        };
        let vor_ende = beginn - chrono::Days::new(1);
        let previous_fiscal_year = DateRange {
            start: wj_beginn(vor_ende, wj_monat(ctx, vor_ende).await?),
            end: vor_ende,
        };
        let rows: Vec<(String, Value)> = sqlx::query_as(
            "select distinct on (feld) feld, wert from stammdaten_stand where gueltig_ab <= $1 order by feld, gueltig_ab desc",
        )
        .bind(p.datum)
        .fetch_all(ctx.db())
        .await?;
        let get = |f: &str| {
            rows.iter()
                .find(|(k, _)| k == f)
                .map(|(_, v)| v.clone())
                .unwrap_or(Value::Null)
        };
        Ok(StammdatenAmTag {
            datum: p.datum,
            besteuerungsart: serde_json::from_value(get("besteuerungsart")).map_err(internal)?,
            voranmeldungszeitraum: serde_json::from_value(get("voranmeldungszeitraum")).map_err(internal)?,
            kleinunternehmer: serde_json::from_value(get("kleinunternehmer")).map_err(internal)?,
            wirtschaftsjahr_beginn_monat: serde_json::from_value(get("wirtschaftsjahr_beginn_monat"))
                .map_err(internal)?,
            dauerfristverlaengerung: serde_json::from_value(get("dauerfristverlaengerung")).map_err(internal)?,
            finanzamt_land: serde_json::from_value(get("finanzamt_land")).map_err(internal)?,
            kleinunternehmer_verzicht: serde_json::from_value(get("kleinunternehmer_verzicht")).map_err(internal)?,
            taetigkeit_beginn: sqlx::query_scalar::<_, Option<NaiveDate>>("select min(taetigkeit_beginn) from betrieb")
                .fetch_one(ctx.db())
                .await?
                .filter(|b| *b <= p.datum)
                .map(|_| true),
            gewinnermittlung: gewinnermittlung(ctx, p.datum).await?,
            berater_fuer_erklaerungen: serde_json::from_value(get("berater_fuer_erklaerungen")).map_err(internal)?,
            steuer_vorjahr: serde_json::from_value(get("steuer_vorjahr")).map_err(internal)?,
            gesamtumsatz_vorjahr: serde_json::from_value(get("gesamtumsatz_vorjahr")).map_err(internal)?,
            legal_name: elster_name_am(ctx, "legal_name", p.datum).await?,
            short_name: elster_name_am(ctx, "short_name", p.datum).await?,
            fiscal_year,
            previous_fiscal_year,
        })
    }
}

// Internal: kb jahresabschluss/euer-und-anlage-aveuer.md
/// Whether the Betrieb of a natürliche Person is a Gewerbebetrieb (§ 15 EStG) or a freiberufliche
/// Tätigkeit (§ 18 EStG); the Einkunftsart of the Anlage EÜR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Taetigkeitsart {
    Gewerbebetrieb,
    Freiberuflich,
}

impl Taetigkeitsart {
    fn as_str(self) -> &'static str {
        match self {
            Taetigkeitsart::Gewerbebetrieb => "gewerbebetrieb",
            Taetigkeitsart::Freiberuflich => "freiberuflich",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(Value::String(s.into())).ok()
    }
}

/// The Mandantenart and the stored Rechtsform, without asking.
async fn roh(ctx: &mut Ctx) -> Result<(Mandantenart, Option<Rechtsform>), Error> {
    let (art, rf): (String, Option<String>) =
        sqlx::query_as("select mandantenart, rechtsform from mandant where mandant_id = $1")
            .bind(ctx.target.id())
            .fetch_one(ctx.db())
            .await?;
    Ok((Mandantenart::parse(&art)?, rf.as_deref().and_then(Rechtsform::parse)))
}

/// The Rechtsform of the Mandant: none for a natürliche Person; a Mandant of another kind created
/// before it was required, without one, gets the Rückfrage to state it.
pub async fn rechtsform(ctx: &mut Ctx) -> Result<Option<Rechtsform>, Error> {
    match roh(ctx).await? {
        (Mandantenart::NatuerlichePerson, _) => Ok(None),
        (_, Some(rf)) => Ok(Some(rf)),
        (_, None) => Err(Error::new(
            Code::Conflict,
            "the Rechtsform of this Mandant is not stated yet; it decides what Decuma offers",
        )
        .de("Die Rechtsform ist noch nicht angegeben; sie entscheidet, was Decuma anbietet.")
        .next("State the Rechtsform (legal_form.set; in the app Konto > Unternehmen > Rechtsform).")
        .next_de("Gib die Rechtsform an: Konto > Unternehmen > Rechtsform.")),
    }
}

/// The neutral refusal of a part whose rules for this Rechtsform are not built.
pub fn nicht_fuer(rf: Rechtsform, was_en: &str, was_de: &str) -> Error {
    Error::new(
        Code::NotAllowed,
        format!("{was_en} is not available for the Rechtsform {}", rf.bezeichnung()),
    )
    .de(format!(
        "{was_de} gibt es für die Rechtsform {} noch nicht.",
        rf.bezeichnung()
    ))
    .next("The other reports and the Buchungen work as usual; do this part outside Decuma.")
    .next_de(
        "Die übrigen Auswertungen und das Buchen gehen wie gewohnt; diesen Teil erledigst du außerhalb von Decuma.",
    )
}

/// GmbH, UG, GbR and PartG can be chosen (D-154); the other Rechtsformen of the list are kept for
/// later and refused neutrally.
fn angeboten(rf: Rechtsform) -> Result<(), Error> {
    if rf.angeboten() {
        return Ok(());
    }
    Err(Error::new(
        Code::NotAllowed,
        format!("Decuma does not keep the books of a {} yet; it can take GmbH, UG, GbR and PartG", rf.bezeichnung()),
    )
    .de(format!(
        "Die Bücher einer {} führt Decuma noch nicht; anlegen kannst du eine GmbH, UG, GbR oder PartG.",
        rf.bezeichnung()
    ))
    .next("Keep the books of this company elsewhere for now; for a natürliche Person with a Betrieb choose mandantenart natuerliche_person.")
    .next_de("Führe die Bücher dieses Unternehmens vorerst anderswo; als natürliche Person mit Betrieb wähle die Art natürliche Person."))
}

fn passt(rf: Rechtsform, art: Mandantenart) -> Result<(), Error> {
    let soll = if rf.personengesellschaft() {
        Mandantenart::Personengesellschaft
    } else {
        Mandantenart::JuristischePerson
    };
    if soll == art {
        return Ok(());
    }
    let name = if rf.personengesellschaft() {
        "Personengesellschaft"
    } else {
        "juristische Person"
    };
    Err(Error::new(
        Code::Validation,
        format!(
            "{} is a {name}; the Mandantenart is fixed at creation",
            rf.bezeichnung()
        ),
    )
    .de(format!(
        "Die Rechtsform {} ist eine {name}; die Art des Mandanten steht seit dem Anlegen fest.",
        rf.bezeichnung()
    ))
    .next("Choose a Rechtsform of this Mandantenart, or create a new Mandant for the other one.")
    .next_de("Wähle eine Rechtsform dieser Art oder lege für die andere einen neuen Mandanten an."))
}

/// A Meldung was transmitted, begun or recorded as filed elsewhere (I-26: the first Meldung).
async fn gemeldet(ctx: &mut Ctx) -> Result<bool, Error> {
    Ok(sqlx::query_scalar("select exists(select 1 from uebermittlung)")
        .fetch_one(ctx.db())
        .await?)
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RechtsformPayload {
    pub rechtsform: Rechtsform,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct RechtsformGesetzt {
    pub rechtsform: Rechtsform,
    pub vorher: Option<Rechtsform>,
}

/// `legal_form.set`: states or changes the Rechtsform. After the first Meldung only as a change
/// with a Begründung, which the Command-Log keeps with the old and the new value (I-26).
pub struct RechtsformSetzen;

impl Command for RechtsformSetzen {
    const NAME: &'static str = "legal_form.set";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "State or change the Rechtsform of a Mandant that is not a natürliche Person (within its Mandantenart). After the first Meldung a change needs a Begründung.";
    type Payload = RechtsformPayload;
    type Output = RechtsformGesetzt;
    async fn handle(p: RechtsformPayload, ctx: &mut Ctx) -> Result<RechtsformGesetzt, Error> {
        let (art, vorher) = roh(ctx).await?;
        if art == Mandantenart::NatuerlichePerson {
            return Err(Error::new(
                Code::Conflict,
                "a natürliche Person has no Rechtsform; each Betrieb records Gewerbebetrieb or freiberuflich",
            )
            .de("Eine natürliche Person hat keine Rechtsform; jeder Betrieb gibt an, ob er ein Gewerbebetrieb oder eine freiberufliche Tätigkeit ist.")
            .next("Set it per Betrieb (betrieb.set_activity, taetigkeitsart).")
            .next_de("Gib es je Betrieb an: Konto > Unternehmen > Betriebe."));
        }
        passt(p.rechtsform, art)?;
        angeboten(p.rechtsform)?;
        let aenderung = vorher.is_some_and(|v| v != p.rechtsform);
        if aenderung && ctx.begruendung().is_none_or(|b| b.trim().is_empty()) && gemeldet(ctx).await? {
            return Err(Error::new(
                Code::Validation,
                "after the first Meldung the Rechtsform changes only with a Begründung",
            )
            .de("Nach der ersten Meldung ändert sich die Rechtsform nur mit einer Begründung.")
            .next("Give the reason (begruendung), for example the entry in the register and its date.")
            .next_de("Gib die Begründung an, etwa die Eintragung im Register und ihr Datum."));
        }
        sqlx::query("update mandant set rechtsform = $2 where mandant_id = $1")
            .bind(ctx.target.id())
            .bind(p.rechtsform.as_str())
            .execute(ctx.db())
            .await?;
        if vorher != Some(p.rechtsform) {
            ctx.emit("master_data.changed", json!({ "rechtsform": p.rechtsform }));
        }
        Ok(RechtsformGesetzt {
            rechtsform: p.rechtsform,
            vorher,
        })
    }
}

async fn art(ctx: &mut Ctx) -> Result<Mandantenart, Error> {
    let art: String = sqlx::query_scalar("select mandantenart from mandant where mandant_id = $1")
        .bind(ctx.target.id())
        .fetch_one(ctx.db())
        .await?;
    Mandantenart::parse(&art)
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Id {
    pub id: Uuid,
}

pub struct PersonAnlegen;

impl Command for PersonAnlegen {
    const NAME: &'static str = "person.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Add the second Person to a natürliche Person (Zusammenveranlagung).";
    type Payload = PersonNeu;
    type Output = Id;
    async fn handle(p: PersonNeu, ctx: &mut Ctx) -> Result<Id, Error> {
        if art(ctx).await? != Mandantenart::NatuerlichePerson {
            return Err(Error::new(Code::Conflict, "only a natürliche Person has Personen")
                .de("Nur eine natürliche Person hat Personen."));
        }
        let n: i64 = sqlx::query_scalar("select count(*) from person")
            .fetch_one(ctx.db())
            .await?;
        if n >= 2 {
            return Err(
                Error::new(Code::Conflict, "a natürliche Person has at most two Personen")
                    .de("Eine natürliche Person hat höchstens zwei Personen."),
            );
        }
        let m = MandantId(ctx.target.id());
        Ok(Id {
            id: person_anlegen(ctx, m, &p, n).await?,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BetriebNeu {
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// The Person the Betrieb belongs to.
    pub person_id: Uuid,
    /// Gewerbebetrieb or freiberufliche Tätigkeit.
    pub taetigkeitsart: Taetigkeitsart,
    /// The Kontenrahmen (a loaded kennung; default skr04); fixed at creation.
    #[serde(default)]
    pub kontenrahmen: Option<String>,
}

pub struct BetriebAnlegen;

impl Command for BetriebAnlegen {
    const NAME: &'static str = "betrieb.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str =
        "Add a Betrieb of one Person to a natürliche Person. Other Mandantenarten have exactly one Betrieb.";
    type Payload = BetriebNeu;
    type Output = Id;
    async fn handle(p: BetriebNeu, ctx: &mut Ctx) -> Result<Id, Error> {
        if art(ctx).await? != Mandantenart::NatuerlichePerson {
            return Err(Error::new(Code::Conflict, "this Mandantenart has exactly one Betrieb")
                .de("Diese Mandantenart hat genau einen Betrieb."));
        }
        let exists: bool = sqlx::query_scalar("select exists(select 1 from person where id = $1)")
            .bind(p.person_id)
            .fetch_one(ctx.db())
            .await?;
        if !exists {
            return Err(
                Error::new(Code::Validation, "every Betrieb belongs to a Person of this Mandant")
                    .de("Jeder Betrieb gehört zu einer der erfassten Personen."),
            );
        }
        let m = MandantId(ctx.target.id());
        Ok(Id {
            id: betrieb_anlegen(
                ctx,
                m,
                Some(p.person_id),
                &p.bezeichnung,
                p.kontenrahmen.as_deref(),
                Some(p.taetigkeitsart),
            )
            .await?,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaetigkeitPayload {
    pub betrieb_id: Uuid,
    /// Beginn der Tätigkeit; null: not known.
    #[serde(default)]
    #[serde(rename = "start")]
    pub beginn: Option<NaiveDate>,
    /// Ende der Tätigkeit, optional.
    #[serde(default)]
    #[serde(rename = "end")]
    pub ende: Option<NaiveDate>,
    /// natürliche Person: Gewerbebetrieb or freiberuflich; left out, it stays.
    #[serde(default)]
    pub taetigkeitsart: Option<Taetigkeitsart>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Taetigkeit {
    pub betrieb_id: Uuid,
    #[serde(rename = "start")]
    pub beginn: Option<NaiveDate>,
    #[serde(rename = "end")]
    pub ende: Option<NaiveDate>,
    pub taetigkeitsart: Option<Taetigkeitsart>,
    /// One neutral line when an Ende is recorded.
    #[serde(rename = "notice")]
    pub hinweis: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BrandsPayload {
    /// The whole list; an empty one removes every brand.
    pub brands: Vec<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Brands {
    pub brands: Vec<String>,
}

/// Command: the Mandant's own brands.
pub struct BrandsSet;

impl Command for BrandsSet {
    const NAME: &'static str = "mandant.set_brands";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Set the Mandant's own brands (the whole list): an incoming invoice made out to one of them is read as made out to the Mandant where the recipient is asked about. An entry that is a mail domain (muster.example) is the own domain of orders: an invoice for an order of an address at it is the Mandant's too.";
    type Payload = BrandsPayload;
    type Output = Brands;
    async fn handle(p: BrandsPayload, ctx: &mut Ctx) -> Result<Brands, Error> {
        let mut brands: Vec<String> = p
            .brands
            .iter()
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty())
            .collect();
        brands.dedup();
        if brands.len() > 50 || brands.iter().any(|b| b.chars().count() < 3 || b.chars().count() > 100) {
            return Err(Error::new(Code::Validation, "at most 50 brands of 3 to 100 characters")
                .de("Höchstens 50 Marken mit 3 bis 100 Zeichen."));
        }
        sqlx::query("update mandant set brands = $2 where mandant_id = $1")
            .bind(ctx.target.id())
            .bind(serde_json::json!(brands))
            .execute(ctx.db())
            .await?;
        Ok(Brands { brands })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClientPayload {
    /// The client label, 1 to 100 characters; none or empty removes it.
    pub client: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Client {
    pub client: Option<String>,
}

/// Command: the client label by which the Inhaber groups the Mandanten of the Account.
pub struct ClientSetzen;

impl Command for ClientSetzen {
    const NAME: &'static str = "mandant.set_client";
    const DESCRIPTION: &'static str = "Set or remove the client label of the Mandant: the Kunde by which you group the Mandanten of your Account in the list of all Mandanten (mandant.overview, mandant.list). Free text; only the Inhaber in person.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = Some((
        "the client label orders the Mandanten of the Inhaber's own Account, a list only a person's session sees",
        "die Kundenbezeichnung ordnet die Mandanten im eigenen Konto des Inhabers, eine Liste, die nur eine Sitzung sieht",
    ));
    type Payload = ClientPayload;
    type Output = Client;
    async fn handle(p: ClientPayload, ctx: &mut Ctx) -> Result<Client, Error> {
        let client = p.client.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
        if client.as_ref().is_some_and(|c| c.chars().count() > 100) {
            return Err(
                Error::new(Code::Validation, "a client label has at most 100 characters")
                    .de("Eine Kundenbezeichnung hat höchstens 100 Zeichen."),
            );
        }
        sqlx::query("update mandant set client = $2 where mandant_id = $1")
            .bind(ctx.target.id())
            .bind(&client)
            .execute(ctx.db())
            .await?;
        Ok(Client { client })
    }
}

pub struct TaetigkeitSetzen;

impl Command for TaetigkeitSetzen {
    const NAME: &'static str = "betrieb.set_activity";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Set the Beginn and the optional Ende der Tätigkeit of a Betrieb. The Beginn decides the year of foundation (Kleinunternehmer limit, Voranmeldungszeitraum of a founder, § 18 Abs. 2 UStG); without it the Betrieb counts from the year of its first Buchung. The Ende shortens the Besteuerungszeitraum of the Umsatzsteuererklärung of its year (§ 16 Abs. 3 UStG) and moves its Frist (frist.list). taetigkeitsart: Gewerbebetrieb or freiberuflich, for a natürliche Person or a Personengesellschaft.";
    type Payload = TaetigkeitPayload;
    type Output = Taetigkeit;
    async fn handle(p: TaetigkeitPayload, ctx: &mut Ctx) -> Result<Taetigkeit, Error> {
        if let (Some(b), Some(e)) = (p.beginn, p.ende)
            && e < b
        {
            return Err(
                Error::new(Code::Validation, "the Ende lies before the Beginn").de("Das Ende liegt vor dem Beginn.")
            );
        }
        // A Personengesellschaft is gewerblich or freiberuflich by its activity, not its Rechtsform
        // (§ 15 Abs. 3 EStG; kb fristen/jahreserklaerungen-nach-rechtsform.md).
        if p.taetigkeitsart.is_some() && art(ctx).await? == Mandantenart::JuristischePerson {
            return Err(Error::new(
                Code::Validation,
                "only the Betrieb of a natürliche Person or a Personengesellschaft records Gewerbebetrieb or freiberuflich; a Körperschaft records its Rechtsform",
            )
            .de("Gewerbebetrieb oder freiberuflich gibt nur der Betrieb einer natürlichen Person oder einer Personengesellschaft an; eine Körperschaft gibt ihre Rechtsform an.")
            .next("Leave taetigkeitsart out; set the Rechtsform with legal_form.set.")
            .next_de("Gib stattdessen die Rechtsform an: Konto > Unternehmen > Rechtsform."));
        }
        let art: Option<Option<String>> = sqlx::query_scalar(
            "update betrieb set taetigkeit_beginn = $2, taetigkeit_ende = $3, taetigkeitsart = coalesce($4, taetigkeitsart)
             where id = $1 returning taetigkeitsart",
        )
        .bind(p.betrieb_id)
        .bind(p.beginn)
        .bind(p.ende)
        .bind(p.taetigkeitsart.map(Taetigkeitsart::as_str))
        .fetch_optional(ctx.db())
        .await?;
        let Some(art) = art else {
            return Err(Error::new(Code::NotFound, "no such Betrieb").de("Diesen Betrieb gibt es nicht."));
        };
        Ok(Taetigkeit {
            betrieb_id: p.betrieb_id,
            beginn: p.beginn,
            ende: p.ende,
            taetigkeitsart: art.as_deref().and_then(Taetigkeitsart::parse),
            hinweis: p.ende.map(|_| {
                ctx.sprache
                    .pick(
                        "The Ende der Tätigkeit is recorded; the Umsatzsteuererklärung of that year is due one month after it (frist.list).",
                        "Das Ende der Tätigkeit ist gespeichert; die Umsatzsteuererklärung dieses Jahres ist einen Monat danach abzugeben (Fristen).",
                    )
                    .to_string()
            }),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MitteilungPayload {
    pub betrieb_id: Uuid,
    /// The day the Finanzamt's notice of the duty to keep books was announced (§ 141 Abs. 2 AO);
    /// null removes it.
    #[serde(default)]
    pub mitteilung_am: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Mitteilung {
    pub betrieb_id: Uuid,
    pub mitteilung_am: Option<NaiveDate>,
    /// The first Wirtschaftsjahr with books, the year after the notice.
    pub buecher_ab: Option<i32>,
}

pub struct BuchfuehrungspflichtMitteilung;

impl Command for BuchfuehrungspflichtMitteilung {
    const NAME: &'static str = "betrieb.set_buchfuehrungspflicht_notice";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Record the day the Finanzamt announced its notice that a Betrieb has to keep books (§ 141 Abs. 2 Satz 1 AO); from the following Wirtschaftsjahr the Einnahmenüberschussrechnung of the Betrieb is refused. Null removes it.";
    type Payload = MitteilungPayload;
    type Output = Mitteilung;
    async fn handle(p: MitteilungPayload, ctx: &mut Ctx) -> Result<Mitteilung, Error> {
        let n = sqlx::query("update betrieb set buchfuehrungspflicht_mitteilung_am = $2 where id = $1")
            .bind(p.betrieb_id)
            .bind(p.mitteilung_am)
            .execute(ctx.db())
            .await?
            .rows_affected();
        if n == 0 {
            return Err(Error::new(Code::NotFound, "no such Betrieb").de("Diesen Betrieb gibt es nicht."));
        }
        Ok(Mitteilung {
            betrieb_id: p.betrieb_id,
            mitteilung_am: p.mitteilung_am,
            buecher_ab: p.mitteilung_am.map(|m| m.year() + 1),
        })
    }
}

// Internal: kb foundation/steuerliche-identifikationsmerkmale.md, "Folgen für die Software".
/// Where an identifier came from and the day it holds from: every identifier with its day and source.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "TaxIdSource")]
pub struct MerkmalQuelle {
    pub valid_from: NaiveDate,
    /// The letter, Bescheid, ELSTER-Postfach or Bekanntmachung it came with.
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "PersonSetIdnrPayload")]
pub struct IdnrPayload {
    pub person_id: Uuid,
    /// The steuerliche Identifikationsnummer (§ 139b AO), eleven digits.
    pub idnr: String,
    #[serde(flatten)]
    pub quelle: MerkmalQuelle,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "PersonIdnr")]
pub struct IdnrGesetzt {
    pub person_id: Uuid,
    pub idnr: String,
    /// The number stored before (a correction).
    pub previous: Option<String>,
}

pub struct IdnrSetzen;

impl Command for IdnrSetzen {
    const NAME: &'static str = "person.set_idnr";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Record the steuerliche Identifikationsnummer of a Person (§ 139b AO; eleven digits with the check digit of the official procedure, a refused number is not stored) with the day it holds from and its source. It never changes; replacing a stored number is a correction and needs a Begründung. It is used for the Person's own returns and never printed on a Rechnung.";
    type Payload = IdnrPayload;
    type Output = IdnrGesetzt;
    async fn handle(p: IdnrPayload, ctx: &mut Ctx) -> Result<IdnrGesetzt, Error> {
        let idnr = p.idnr.trim().to_string();
        // A test number (leading 0) only where the installation sends test cases (Testmerker). The
        // refusal never names the correct check digit (ELSTER, Kapitel 2.2).
        let test = std::env::var("DECUMA_ELSTER_TESTMERKER").is_ok_and(|v| !v.is_empty());
        if !crate::merkmale::idnr_ok(&idnr, test) {
            return Err(crate::merkmale::format_falsch(
                "idnr",
                "this is not a valid Identifikationsnummer; copy it from the letter of the BZSt or from a Steuerbescheid",
                "Das ist keine gültige Identifikationsnummer. Schreib sie vom Brief des BZSt oder von einem Steuerbescheid ab.",
            ));
        }
        let Some(previous): Option<Option<String>> = sqlx::query_scalar("select idnr from person where id = $1")
            .bind(p.person_id)
            .fetch_optional(ctx.db())
            .await?
        else {
            return Err(Error::new(Code::NotFound, "no such Person").de("Diese Person gibt es nicht."));
        };
        // The number is "dauerhaft gültig" (BZSt): a different one is a typing error corrected with a reason.
        if previous.as_ref().is_some_and(|x| *x != idnr) && ctx.begruendung().is_none_or(|b| b.trim().is_empty()) {
            return Err(Error::new(
                Code::Validation,
                "an Identifikationsnummer never changes; replacing it is a correction and needs a Begründung",
            )
            .de("Eine Identifikationsnummer ändert sich nie; sie zu ersetzen ist eine Korrektur und braucht eine Begründung.")
            .next("Give the reason (rationale), for example the letter of the BZSt.")
            .next_de("Gib die Begründung an, etwa das Schreiben des BZSt."));
        }
        sqlx::query("update person set idnr = $2, merkmal_quelle = merkmal_quelle || jsonb_build_object('idnr', $3::jsonb) where id = $1")
            .bind(p.person_id)
            .bind(&idnr)
            .bind(serde_json::to_value(&p.quelle).map_err(internal)?)
            .execute(ctx.db())
            .await?;
        Ok(IdnrGesetzt {
            person_id: p.person_id,
            idnr,
            previous,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "BetriebSetTaxIdsPayload")]
pub struct BetriebMerkmalePayload {
    pub betrieb_id: Uuid,
    /// The Steuernummer the Finanzamt gave this Betrieb; on its Rechnungen unless the Rechnungsangaben
    /// name another. Empty removes it.
    #[serde(default)]
    pub tax_number: Option<String>,
    /// The Wirtschafts-Identifikationsnummer with the Unterscheidungsmerkmal of this Betrieb
    /// (DE, nine digits, hyphen, five digits; § 139c Abs. 5a AO). Never on a Rechnung. Empty removes it.
    #[serde(default)]
    pub wirtschafts_idnr: Option<String>,
    #[serde(flatten)]
    pub quelle: MerkmalQuelle,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "BetriebTaxIds")]
pub struct BetriebMerkmale {
    pub betrieb_id: Uuid,
    pub tax_number: Option<String>,
    pub wirtschafts_idnr: Option<String>,
}

pub struct BetriebMerkmaleSetzen;

impl Command for BetriebMerkmaleSetzen {
    const NAME: &'static str = "betrieb.set_tax_ids";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Record the Steuernummer and the Wirtschafts-Identifikationsnummer (with its Unterscheidungsmerkmal) of a Betrieb, with the day they hold from and their source; fields left out stay. The USt-IdNr. belongs to the Unternehmer (master_data.set), the Identifikationsnummer to the Person (person.set_idnr). A Wirtschafts-Identifikationsnummer is refused as Steuernummer.";
    type Payload = BetriebMerkmalePayload;
    type Output = BetriebMerkmale;
    async fn handle(p: BetriebMerkmalePayload, ctx: &mut Ctx) -> Result<BetriebMerkmale, Error> {
        let norm = |x: &Option<String>| x.as_ref().map(|s| s.trim().to_string());
        let (stnr, widnr) = (norm(&p.tax_number), norm(&p.wirtschafts_idnr));
        if stnr.as_deref().is_some_and(|s| s.starts_with("DE")) {
            return Err(crate::merkmale::w_idnr_statt("tax_number"));
        }
        if widnr
            .as_deref()
            .is_some_and(|w| !w.is_empty() && !crate::merkmale::w_idnr_ok(w))
        {
            return Err(crate::merkmale::format_falsch(
                "wirtschafts_idnr",
                "a Wirtschafts-Identifikationsnummer is DE, nine digits, a hyphen and five digits (§ 139c AO)",
                "Eine Wirtschafts-Identifikationsnummer besteht aus DE, neun Ziffern, Bindestrich und fünf Ziffern (§ 139c AO).",
            ));
        }
        let q = serde_json::to_value(&p.quelle).map_err(internal)?;
        let felder: serde_json::Map<String, Value> = [("tax_number", &stnr), ("wirtschafts_idnr", &widnr)]
            .into_iter()
            .filter(|(_, v)| v.is_some())
            .map(|(k, _)| (k.to_string(), q.clone()))
            .collect();
        let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "update betrieb set steuernummer = case when $2::text is null then steuernummer else nullif($2, '') end,
                    wirtschafts_idnr = case when $3::text is null then wirtschafts_idnr else nullif($3, '') end,
                    merkmal_quelle = merkmal_quelle || $4
             where id = $1 returning steuernummer, wirtschafts_idnr",
        )
        .bind(p.betrieb_id)
        .bind(&stnr)
        .bind(&widnr)
        .bind(Value::Object(felder))
        .fetch_optional(ctx.db())
        .await?;
        let Some((tax_number, wirtschafts_idnr)) = row else {
            return Err(Error::new(Code::NotFound, "no such Betrieb").de("Diesen Betrieb gibt es nicht."));
        };
        ctx.emit("master_data.changed", json!({}));
        Ok(BetriebMerkmale {
            betrieb_id: p.betrieb_id,
            tax_number,
            wirtschafts_idnr,
        })
    }
}

/// Removes the stored objects of a Mandant; the server registers it with the Belegablage.
#[derive(Clone)]
pub struct ObjekteLoeschen(pub Arc<dyn Fn(MandantId) -> BoxFuture<'static, Result<(), Error>> + Send + Sync>);

/// The advisory lock a transmission to ELSTER holds until its answer is recorded (ADR 0055).
pub fn attempt_lock(attempt: Uuid) -> String {
    format!("eric_attempt:{attempt}")
}

/// Whether nobody works on a transmission: its task holds the lock until its result is written.
pub async fn attempt_ended(ctx: &mut Ctx, attempt: Uuid) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("select pg_try_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(attempt_lock(attempt))
            .fetch_one(ctx.db())
            .await?,
    )
}

/// A transmission may run on after its Command (the caller hung up): its answer is recorded, and in the
/// export, before its Mandant can be deleted. None begins meanwhile: the caller holds the turn of the Mandant.
pub(crate) async fn none_transmitting(ctx: &mut Ctx) -> Result<(), Error> {
    let open: Vec<(Uuid, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "select a.id, a.started_at from eric_attempt a left join eric_attempt_result r on r.attempt_id = a.id where r.attempt_id is null",
    )
    .fetch_all(ctx.db())
    .await?;
    for (id, started_at) in open {
        // A lost connection frees the lock; none takes longer than ten minutes.
        if !attempt_ended(ctx, id).await? || ctx.now - started_at < chrono::Duration::minutes(10) {
            return Err(Error::new(
                Code::Busy,
                "a transmission to ELSTER of this Mandant is still running; nothing was deleted",
            )
            .de("Eine Übermittlung dieses Mandanten an ELSTER läuft noch; es wurde nichts gelöscht."));
        }
    }
    Ok(())
}

/// Before a Mandant goes, every Bankzugang is revoked and its session ended at the provider
/// (ADR 0058). A provider that fails, or a session the instance key no longer opens, does not hold
/// the deletion: the session id goes with the Mandant, nobody can read with it, and the consent
/// ends at the bank when it expires.
async fn bank_connections_revoke(ctx: &mut Ctx, mandant: MandantId) -> Result<(), Error> {
    sqlx::query(
        "update bank_connection set state = 'revoked', end_reason = 'mandant_deleted', ended_at = $1,
           state_token_hash = null where state in ('pending', 'active')",
    )
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    // Every session still kept, whatever the state: also one whose withdrawal failed earlier.
    let ids: Vec<Uuid> = sqlx::query_scalar("select ref_id from secret where kind = 'bank_session'")
        .fetch_all(ctx.db())
        .await?;
    let (Ok(consent), Ok(t)) = (
        ctx.services.get::<decuma_ports::bank::Consent>(),
        ctx.services.get::<decuma_commands::secret_store::SecretStore>(),
    ) else {
        return Ok(());
    };
    if ctx.dry_run {
        return Ok(());
    }
    for id in ids {
        let s = decuma_commands::secret_store::read_or_forget(&t, ctx.db(), mandant.0, "bank_session", id).await?;
        if let Some(s) = s
            && let Err(e) = consent.0.revoke(&s).await
        {
            tracing::warn!(bank_connection = %id, code = %e.code, "bank session not revoked before the Mandant was deleted");
        }
    }
    Ok(())
}

/// Deletes one Mandant of `account`: its objects, then every row through the deletion
/// procedure (tombstone), then the Account's reference to it.
/// ponytail: objects go before the commit; a failed commit leaves a Mandant without Belege
/// files. Upgrade: delete objects after commit from an Event.
pub async fn loeschen(ctx: &mut Ctx, mandant: MandantId, account: AccountId) -> Result<Uuid, Error> {
    sqlx::query("select set_config('decuma.mandant_id', $1, true)")
        .bind(mandant.to_string())
        .execute(ctx.db())
        .await?;
    // Whatever may have to wait, before the objects: they do not come back with a rollback.
    ctx.hold(Target::Account(account)).await?;
    ctx.hold(Target::Mandant(mandant)).await?;
    none_transmitting(ctx).await?;
    // A question claimed meanwhile would refuse the deletion after the objects are gone.
    decuma_commands::ask::lock_questions(ctx.db(), mandant.0).await?;
    bank_connections_revoke(ctx, mandant).await?;
    if !ctx.dry_run {
        let objekte = ctx.services.get::<ObjekteLoeschen>()?;
        (objekte.0)(mandant).await?;
    }
    let tombstone: Uuid = sqlx::query_scalar("select decuma_delete('mandant', $1, $2, $3)")
        .bind(mandant.0)
        .bind(serde_json::to_string(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .fetch_one(ctx.db())
        .await?;
    sqlx::query("select set_config('decuma.account_id', $1, true)")
        .bind(account.to_string())
        .execute(ctx.db())
        .await?;
    sqlx::query("delete from account_mandant where account_id = $1 and mandant = $2")
        .bind(account.0)
        .bind(mandant.0)
        .execute(ctx.db())
        .await?;
    Ok(tombstone)
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct MandantGeloescht {
    pub mandant_id: MandantId,
    pub tombstone: Uuid,
}

/// Deletes the Mandant with its rows and Belege. Logged in the Inhaber's Account chain, because
/// the Mandant's own chain goes with it; the tombstone keeps its last hash.
pub struct MandantLoeschen;

impl Command for MandantLoeschen {
    const NAME: &'static str = "mandant.delete";
    const ACCOUNT_FIRST: bool = true;
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str =
        "Delete this Mandant with all its data and Belege. Needs your password. Cannot be undone.";
    const HUMAN_INHABER_ONLY: bool = true;
    const NUR_INHABER: bool = true;
    const SECRET: &'static [&'static str] = &["password"];
    type Payload = NurPasswort;
    type Output = MandantGeloescht;
    async fn handle(p: NurPasswort, ctx: &mut Ctx) -> Result<MandantGeloescht, Error> {
        let account = human(&ctx.actor)?;
        let mandant = MandantId(ctx.target.id());
        passwort_bestaetigen(ctx, account, &p.passwort).await?;
        if !export_heute(ctx, mandant).await? {
            let name = anzeigename(ctx, mandant).await?;
            kein_export(ctx, &name);
        }
        let tombstone = loeschen(ctx, mandant, account).await?;
        ctx.set_target(Target::Account(account)).await?;
        Ok(MandantGeloescht {
            mandant_id: mandant,
            tombstone,
        })
    }
}

#[test]
fn a_fiscal_year_begins_in_its_month_of_this_or_the_last_calendar_year() {
    let d = |s: &str| s.parse::<NaiveDate>().unwrap();
    assert_eq!(wj_beginn(d("2026-03-15"), 7), d("2025-07-01"));
    assert_eq!(wj_beginn(d("2026-07-01"), 7), d("2026-07-01"));
    assert_eq!(wj_beginn(d("2026-12-31"), 1), d("2026-01-01"));
}
