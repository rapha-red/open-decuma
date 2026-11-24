//! Books 2, bank import (issue #115, ADR 0027): the Bankkonto of a Betrieb, mapping profiles for
//! CSV files, and the Einlieferung of bank statement lines, by file (camt.053.001.08, MT940, CSV)
//! or through the API, with known-line skipping and the balance continuity check. A Bankumsatz
//! shows that money moved, never why; linking it to what it pays is the Abgleich (later block).

use base64::Engine;
use chrono::{Datelike, NaiveDate};
use decuma_belege::Ablage;
use decuma_commands::liste::Spalten;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::bankformat::{self, Auszug, Profil, Saldo, Zeile};
use crate::eingang::{Belegart, Feld, Felder, Leer, Zustand, belegdaten_schreiben};
use crate::journal::{neuer_beleg, plan};
use crate::{betrieb, internal, json, not_found, sha256, validation};

/// The id of the example profile shipped with the build (no row of `bankprofil`).
pub const BEISPIEL_ID: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_b001);
const BEISPIEL: &str = include_str!("beispielprofil.json");

pub(crate) fn beispiel() -> Profil {
    serde_json::from_str(BEISPIEL).expect("the example profile parses")
}

/// Refuses a Mandant without a Betrieb with `not_allowed`, as every Journal Command does.
async fn mit_betrieb(ctx: &mut Ctx) -> Result<(), Error> {
    betrieb(ctx, None).await.map(|_| ()).or_else(|e| match e.code {
        Code::Validation => Ok(()),
        _ => Err(e),
    })
}

fn konflikt(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Conflict, en).de(de)
}

/// Upper case without spaces; two letters, two characters, then 11 to 30 letters or digits.
/// ponytail: the form only, no check digits; a mistyped IBAN surfaces as a file of another account.
fn iban(s: &str) -> Result<String, Error> {
    let i: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    let ok = (15..=34).contains(&i.len())
        && i[..2].bytes().all(|c| c.is_ascii_uppercase())
        && i.bytes().all(|c| c.is_ascii_alphanumeric());
    if !ok {
        return Err(validation(
            format!("{s:?} is not of the form of an IBAN"),
            format!("{s:?} hat nicht die Form einer IBAN."),
        )
        .next("Enter the IBAN as the bank states it (two letters, two check digits, the account).")
        .next_de("Gib die IBAN an, wie die Bank sie nennt (zwei Buchstaben, zwei Prüfziffern, das Konto)."));
    }
    Ok(i)
}

// ---------- Bankkonto ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bankkonto {
    pub bankkonto_id: Uuid,
    pub betrieb_id: Uuid,
    pub name: String,
    pub iban: String,
    /// The Konto of the Kontenplan it posts to.
    pub konto: String,
    /// The balance at the start of `eroeffnet_am`.
    pub anfangssaldo: Betrag,
    pub eroeffnet_am: NaiveDate,
    /// The mapping profile remembered for CSV files.
    pub profil_id: Option<Uuid>,
    pub geschlossen_am: Option<NaiveDate>,
    /// After the last Bankumsatz held (its booking day), else the opening balance.
    pub saldo: Saldo,
}

type KontoRow = (
    Uuid,
    Uuid,
    String,
    String,
    String,
    Betrag,
    NaiveDate,
    Option<Uuid>,
    Option<NaiveDate>,
);

const KONTO_SQL: &str =
    "select id, betrieb_id, name, iban, konto, anfangssaldo, eroeffnet_am, profil_id, geschlossen_am from bankkonto";

pub(crate) async fn bankkonto(ctx: &mut Ctx, id: Uuid) -> Result<Bankkonto, Error> {
    let r: Option<KontoRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{KONTO_SQL} where id = $1")))
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    let r = r.ok_or_else(|| not_found("Bankkonto", "Dieses Bankkonto"))?;
    voll(ctx, r).await
}

async fn voll(
    ctx: &mut Ctx,
    (id, betrieb_id, name, iban, konto, anfangssaldo, eroeffnet_am, profil_id, geschlossen_am): KontoRow,
) -> Result<Bankkonto, Error> {
    let (summe, letzter): (Option<Betrag>, Option<NaiveDate>) =
        sqlx::query_as("select sum(betrag), max(buchungstag) from bankumsatz where bankkonto_id = $1")
            .bind(id)
            .fetch_one(ctx.db())
            .await?;
    Ok(Bankkonto {
        bankkonto_id: id,
        betrieb_id,
        name,
        iban,
        konto,
        anfangssaldo,
        eroeffnet_am,
        profil_id,
        geschlossen_am,
        saldo: Saldo {
            betrag: anfangssaldo + summe.unwrap_or_default(),
            datum: letzter.unwrap_or(eroeffnet_am),
        },
    })
}

/// A Konto of the Kontenplan of the Betrieb, of kind `aktiv`.
async fn konto_pruefen(ctx: &mut Ctx, betrieb: Uuid, konto: &str, tag: NaiveDate) -> Result<(), Error> {
    let p = plan(ctx, betrieb, tag, false).await?;
    if p.konten.get(konto).is_none_or(|k| k.art != "aktiv") {
        return Err(validation(
            format!("Konto {konto} is no Konto of kind aktiv in the Kontenplan"),
            format!("Konto {konto} ist kein aktives Konto des Kontenplans."),
        )
        .next("Name the Konto of the bank balance (Guthaben bei Kreditinstituten, kontenplan.lesen).")
        .next_de("Nenne das Konto des Bankguthabens (Guthaben bei Kreditinstituten, kontenplan.lesen)."));
    }
    Ok(())
}

async fn iban_frei(ctx: &mut Ctx, iban: &str, ausser: Option<Uuid>) -> Result<(), Error> {
    let da: bool = sqlx::query_scalar(
        "select exists(select 1 from bankkonto where iban = $1 and geschlossen_am is null and id is distinct from $2)",
    )
    .bind(iban)
    .bind(ausser)
    .fetch_one(ctx.db())
    .await?;
    if da {
        return Err(konflikt(
            format!("an open Bankkonto with the IBAN {iban} exists"),
            format!("Ein offenes Bankkonto mit der IBAN {iban} gibt es schon."),
        )
        .next("Use the existing Bankkonto, or close it first.")
        .next_de("Nimm das vorhandene Bankkonto oder schließe es zuerst."));
    }
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BankkontoNeu {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub name: String,
    pub iban: String,
    /// Default: the bank Konto of the Kontenplan.
    #[serde(default)]
    pub konto: Option<String>,
    /// The balance on the bank statement at the start of `eroeffnet_am` (the closing balance of
    /// the day before).
    pub anfangssaldo: Betrag,
    /// The first day Decuma holds the statements of this account for: Bankumsätze start on it and
    /// none before it can be imported. Not the day the bank opened the account; when the books start
    /// mid-year, the day of the first statement line kept here.
    pub eroeffnet_am: NaiveDate,
}

pub struct BankkontoAnlegen;

impl Command for BankkontoAnlegen {
    const NAME: &'static str = "bankkonto.anlegen";
    const DESCRIPTION: &'static str = "Add a Bankkonto of a Betrieb: name, IBAN, the Konto it posts to (default the bank Konto of the Kontenplan), the statement balance at the start of eroeffnet_am (the first day whose Bankumsätze Decuma holds; not the day the bank opened it). The opening balance is not booked: a warning names the difference to the Konto, and another one a Konto shared with another Bankkonto.";
    type Payload = BankkontoNeu;
    type Output = Bankkonto;
    async fn handle(p: BankkontoNeu, ctx: &mut Ctx) -> Result<Bankkonto, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let iban = iban(&p.iban)?;
        let konto = match p.konto {
            Some(k) => k,
            None => plan(ctx, b, p.eroeffnet_am, false).await?.konto_der_rolle("bank")?,
        };
        konto_pruefen(ctx, b, &konto, p.eroeffnet_am).await?;
        iban_frei(ctx, &iban, None).await?;
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into bankkonto (mandant_id, id, betrieb_id, name, iban, konto, anfangssaldo, eroeffnet_am, angelegt_am, geaendert_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(b)
        .bind(p.name.trim())
        .bind(iban)
        .bind(konto)
        .bind(p.anfangssaldo.round_dp(2))
        .bind(p.eroeffnet_am)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        eroeffnung_pruefen(ctx, b, id).await?;
        bankkonto(ctx, id).await
    }
}

/// Warnings of a new Bankkonto. The opening balance stays a figure of the Bankkonto: the rule data
/// has no booking of an opening value for one Konto mid-year (opening values come with the
/// Eröffnungsbuchungen of the books as a whole, the migration ticket), so the difference between
/// the Konto's Buchungen before `eroeffnet_am` and the statement balance is named instead.
async fn eroeffnung_pruefen(ctx: &mut Ctx, betrieb: Uuid, id: Uuid) -> Result<(), Error> {
    let (konto, anfangssaldo, eroeffnet_am): (String, Betrag, NaiveDate) =
        sqlx::query_as("select konto, anfangssaldo, eroeffnet_am from bankkonto where id = $1")
            .bind(id)
            .fetch_one(ctx.db())
            .await?;
    let gebucht: Betrag = sqlx::query_scalar(
        "select coalesce(sum(case when z.seite = 'soll' then z.betrag else -z.betrag end), 0)
         from buchungszeile z join buchung b on b.id = z.buchung_id
         where b.betrieb_id = $1 and z.konto = $2 and b.datum < $3",
    )
    .bind(betrieb)
    .bind(&konto)
    .bind(eroeffnet_am)
    .fetch_one(ctx.db())
    .await?;
    let differenz = anfangssaldo - gebucht;
    if !differenz.is_zero() {
        ctx.warn(
            "anfangssaldo_nicht_gebucht",
            &format!(
                "The opening balance {anfangssaldo} is not booked: Konto {konto} stands at {gebucht} before {eroeffnet_am}, {differenz} apart from the bank. Until the opening values of the books are taken over, the Konto differs from the bank balance by this amount."
            ),
            &format!(
                "Der Anfangssaldo {anfangssaldo} ist nicht gebucht: Konto {konto} steht vor dem {eroeffnet_am} bei {gebucht}, {differenz} Abstand zur Bank. Bis die Eröffnungswerte der Bücher übernommen sind, weicht das Konto um diesen Betrag vom Banksaldo ab."
            ),
        );
        // ja-wechsel-015: nothing is booked on its own; a Bilanz asks how the books start (kb
        // jahresabschluss/jahreswechsel-eroeffnung-und-festschreibung.md, "Einstieg während des
        // Geschäftsjahrs: Anfangssaldo eines Bankkontos", Folgen für die Software). A Mandant with
        // Einnahmenüberschussrechnung keeps the warning only, and so does a Bankkonto opened on
        // 1 January (its opening value comes with the Eröffnungsbuchungen of the year).
        // ponytail: calendar year; use the Wirtschaftsjahr once a Bankkonto knows it.
        if eroeffnet_am.ordinal() != 1 && bilanz(ctx, eroeffnet_am).await? {
            let v = crate::eingang::vorgang_anlegen(ctx, betrieb).await?;
            crate::eingang::rueckfrage_anlegen(
                ctx,
                v,
                "anfangssaldo",
                &["konto_neu", "jahr_ab_beginn", "salden_uebernehmen"],
                serde_json::json!({
                    "bankkonto_id": id, "konto": konto, "differenz": differenz,
                    "frage_de": format!("Wie beginnen die Bücher für Konto {konto}? Der Anfangssaldo {anfangssaldo} am {eroeffnet_am} ist nicht gebucht."),
                    "frage_en": format!("How do the books start for Konto {konto}? The opening balance {anfangssaldo} on {eroeffnet_am} is not booked."),
                    "zeile": format!("Anfangssaldo Konto {konto}"), "betrag": differenz,
                }),
            )
            .await?;
        }
    }
    let andere: Vec<String> = sqlx::query_scalar(
        "select name from bankkonto where betrieb_id = $1 and konto = $2 and id <> $3 and geschlossen_am is null order by name",
    )
    .bind(betrieb)
    .bind(&konto)
    .bind(id)
    .fetch_all(ctx.db())
    .await?;
    if !andere.is_empty() {
        let namen = andere.join(", ");
        ctx.warn(
            "konto_geteilt",
            &format!("Konto {konto} is also the Konto of the Bankkonto {namen}. Its balance can therefore no longer be compared with one statement. If you like: create an own Konto per Bankkonto (konto.anlegen, then bankkonto.aendern)."),
            &format!("Konto {konto} ist auch das Konto des Bankkontos {namen}. Sein Saldo lässt sich deshalb nicht mehr mit einem einzelnen Kontoauszug vergleichen. Wenn du möchtest: eigenes Konto je Bankkonto anlegen (konto.anlegen, dann bankkonto.aendern)."),
        );
    }
    Ok(())
}

/// Whether the Mandant draws up a Bilanz on `tag`: always a juristische Person, else the master
/// data (as decuma_mandant::mandant::gewinnermittlung).
async fn bilanz(ctx: &mut Ctx, tag: NaiveDate) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select (select mandantenart from mandant where mandant_id = $1) = 'juristische_person'
             or coalesce((select wert #>> '{}' from stammdaten_verlauf where feld = 'gewinnermittlung' and gueltig_ab <= $2
                          order by gueltig_ab desc limit 1) = 'bilanz', false)",
    )
    .bind(ctx.target.id())
    .bind(tag)
    .fetch_one(ctx.db())
    .await?)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BankkontoAenderung {
    pub bankkonto_id: Uuid,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub konto: Option<String>,
    #[serde(default)]
    pub profil_id: Option<Uuid>,
    /// Only while no Bankumsatz exists.
    #[serde(default)]
    pub anfangssaldo: Option<Betrag>,
    /// Only while no Bankumsatz exists.
    #[serde(default)]
    pub eroeffnet_am: Option<NaiveDate>,
}

pub struct BankkontoAendern;

impl Command for BankkontoAendern {
    const NAME: &'static str = "bankkonto.aendern";
    const DESCRIPTION: &'static str = "Change a Bankkonto: name, IBAN, Konto, the remembered mapping profile; the opening balance and its date only while no Bankumsatz exists.";
    type Payload = BankkontoAenderung;
    type Output = Bankkonto;
    async fn handle(p: BankkontoAenderung, ctx: &mut Ctx) -> Result<Bankkonto, Error> {
        mit_betrieb(ctx).await?;
        let k = bankkonto(ctx, p.bankkonto_id).await?;
        if k.geschlossen_am.is_some() {
            return Err(konflikt(
                "this Bankkonto is closed",
                "Dieses Bankkonto ist geschlossen.",
            ));
        }
        let hat_umsaetze: bool = sqlx::query_scalar("select exists(select 1 from bankumsatz where bankkonto_id = $1)")
            .bind(k.bankkonto_id)
            .fetch_one(ctx.db())
            .await?;
        if hat_umsaetze && (p.anfangssaldo.is_some() || p.eroeffnet_am.is_some()) {
            return Err(konflikt(
                "the opening balance of a Bankkonto with Bankumsätze stays: every import is checked against it",
                "Der Anfangssaldo eines Bankkontos mit Umsätzen bleibt: jeder Import wird an ihm geprüft.",
            )
            .next("Add a new Bankkonto with the right opening balance and import its statements there.")
            .next_de("Lege ein neues Bankkonto mit dem richtigen Anfangssaldo an und importiere dort."));
        }
        let iban = p.iban.as_deref().map(iban).transpose()?;
        if let Some(i) = &iban {
            iban_frei(ctx, i, Some(k.bankkonto_id)).await?;
        }
        let eroeffnet_am = p.eroeffnet_am.unwrap_or(k.eroeffnet_am);
        if let Some(konto) = &p.konto {
            konto_pruefen(ctx, k.betrieb_id, konto, eroeffnet_am).await?;
        }
        if let Some(id) = p.profil_id {
            profil(ctx, id).await?;
        }
        sqlx::query(
            "update bankkonto set name = coalesce($2, name), iban = coalesce($3, iban), konto = coalesce($4, konto),
               profil_id = coalesce($5, profil_id), anfangssaldo = coalesce($6, anfangssaldo), eroeffnet_am = $7, geaendert_am = $8
             where id = $1",
        )
        .bind(k.bankkonto_id)
        .bind(p.name.as_deref().map(str::trim))
        .bind(iban)
        .bind(p.konto)
        .bind(p.profil_id)
        .bind(p.anfangssaldo.map(|b| b.round_dp(2)))
        .bind(eroeffnet_am)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        bankkonto(ctx, k.bankkonto_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Schliessung {
    pub bankkonto_id: Uuid,
    pub geschlossen_am: NaiveDate,
}

pub struct BankkontoSchliessen;

impl Command for BankkontoSchliessen {
    const NAME: &'static str = "bankkonto.schliessen";
    const DESCRIPTION: &'static str =
        "Close a Bankkonto from a day on: lines booked after it are refused from then on.";
    type Payload = Schliessung;
    type Output = Bankkonto;
    async fn handle(p: Schliessung, ctx: &mut Ctx) -> Result<Bankkonto, Error> {
        mit_betrieb(ctx).await?;
        let k = bankkonto(ctx, p.bankkonto_id).await?;
        if k.geschlossen_am.is_some() {
            return Err(konflikt(
                "this Bankkonto is closed already",
                "Dieses Bankkonto ist schon geschlossen.",
            ));
        }
        sqlx::query("update bankkonto set geschlossen_am = $2, geaendert_am = $3 where id = $1")
            .bind(k.bankkonto_id)
            .bind(p.geschlossen_am)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        bankkonto(ctx, k.bankkonto_id).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Weg {
    /// datei_import or api.
    pub code: String,
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bankkonten {
    pub bankkonten: Vec<Bankkonto>,
    /// The ways bank data arrives in this build; nothing else is offered.
    pub wege: Vec<Weg>,
}

pub struct BankkontoListe;

impl Command for BankkontoListe {
    const NAME: &'static str = "bankkonto.liste";
    const DESCRIPTION: &'static str = "The Bankkonten of the Mandant with their balance, and the ways bank data arrives in this build (file import, API).";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Bankkonten;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Bankkonten, Error> {
        mit_betrieb(ctx).await?;
        let rows: Vec<KontoRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{KONTO_SQL} order by angelegt_am, id")))
            .fetch_all(ctx.db())
            .await?;
        let mut bankkonten = vec![];
        for r in rows {
            bankkonten.push(voll(ctx, r).await?);
        }
        let s = ctx.sprache;
        Ok(Bankkonten {
            bankkonten,
            wege: vec![
                Weg {
                    code: "datei_import".into(),
                    text: s
                        .pick(
                            "File import: a statement file from your online banking (camt.053, MT940, CSV with a mapping profile).",
                            "Datei-Import: eine Auszugsdatei aus deinem Online-Banking (camt.053, MT940, CSV mit Zuordnungsprofil).",
                        )
                        .into(),
                },
                Weg {
                    code: "api".into(),
                    text: s
                        .pick(
                            "API: a program or agent delivers the lines with the opening and closing balance.",
                            "API: ein Programm oder Agent liefert die Umsätze mit Anfangs- und Schlusssaldo.",
                        )
                        .into(),
                },
            ],
        })
    }
}

// ---------- mapping profile ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bankprofil {
    pub profil_id: Uuid,
    pub name: String,
    /// The example profile shipped with the build; copied, never changed.
    pub beispiel: bool,
    pub profil: Profil,
}

async fn profil(ctx: &mut Ctx, id: Uuid) -> Result<Bankprofil, Error> {
    if id == BEISPIEL_ID {
        return Ok(Bankprofil {
            profil_id: id,
            name: "Beispielprofil (synthetisch)".into(),
            beispiel: true,
            profil: beispiel(),
        });
    }
    let r: Option<(String, serde_json::Value)> = sqlx::query_as("select name, profil from bankprofil where id = $1")
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    let (name, p) = r.ok_or_else(|| not_found("Bankprofil", "Dieses Zuordnungsprofil"))?;
    Ok(Bankprofil {
        profil_id: id,
        name,
        beispiel: false,
        profil: serde_json::from_value(p).map_err(internal)?,
    })
}

pub struct BankprofilListe;

impl Command for BankprofilListe {
    const NAME: &'static str = "bankprofil.liste";
    const DESCRIPTION: &'static str =
        "The mapping profiles for CSV bank files: the example profile of the build first, then the Mandant's own.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Bankprofil>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Bankprofil>, Error> {
        mit_betrieb(ctx).await?;
        let ids: Vec<Uuid> = sqlx::query_scalar("select id from bankprofil order by name, id")
            .fetch_all(ctx.db())
            .await?;
        let mut out = vec![profil(ctx, BEISPIEL_ID).await?];
        for id in ids {
            out.push(profil(ctx, id).await?);
        }
        Ok(out)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfilNeu {
    pub name: String,
    pub profil: Profil,
}

pub struct BankprofilAnlegen;

impl Command for BankprofilAnlegen {
    const NAME: &'static str = "bankprofil.anlegen";
    const DESCRIPTION: &'static str = "Add a mapping profile for CSV bank files (columns, date and number format, sign, skipped lines, encoding); a copy is this Command with another profile's data.";
    type Payload = ProfilNeu;
    type Output = Bankprofil;
    async fn handle(p: ProfilNeu, ctx: &mut Ctx) -> Result<Bankprofil, Error> {
        mit_betrieb(ctx).await?;
        p.profil.pruefen()?;
        let id = Uuid::new_v4();
        sqlx::query("insert into bankprofil (mandant_id, id, name, profil, geaendert_am) values ($1, $2, $3, $4, $5)")
            .bind(ctx.target.id())
            .bind(id)
            .bind(p.name.trim())
            .bind(json(&p.profil)?)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        profil(ctx, id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfilAenderung {
    pub profil_id: Uuid,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub profil: Option<Profil>,
}

pub struct BankprofilAendern;

impl Command for BankprofilAendern {
    const NAME: &'static str = "bankprofil.aendern";
    const DESCRIPTION: &'static str =
        "Change a mapping profile of the Mandant; the example profile is copied, never changed.";
    type Payload = ProfilAenderung;
    type Output = Bankprofil;
    async fn handle(p: ProfilAenderung, ctx: &mut Ctx) -> Result<Bankprofil, Error> {
        mit_betrieb(ctx).await?;
        if p.profil_id == BEISPIEL_ID {
            return Err(konflikt(
                "the example profile is not changed",
                "Das Beispielprofil wird nicht geändert.",
            )
            .next("Copy it (bankprofil.anlegen with its data) and change the copy.")
            .next_de("Kopiere es (bankprofil.anlegen mit seinen Daten) und ändere die Kopie."));
        }
        profil(ctx, p.profil_id).await?;
        if let Some(x) = &p.profil {
            x.pruefen()?;
        }
        sqlx::query("update bankprofil set name = coalesce($2, name), profil = coalesce($3, profil), geaendert_am = $4 where id = $1")
            .bind(p.profil_id)
            .bind(p.name.as_deref().map(str::trim))
            .bind(p.profil.as_ref().map(json).transpose()?)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        profil(ctx, p.profil_id).await
    }
}

// ---------- Einlieferung of lines ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Import {
    pub einlieferung_id: Uuid,
    pub beleg_id: Uuid,
    pub bankkonto_id: Uuid,
    /// camt.053.001.08, mt940, csv or api.
    pub format: String,
    pub zeilen_neu: usize,
    pub zeilen_bekannt: usize,
    /// As the file states it.
    pub anfangssaldo: Saldo,
    /// As the file states it.
    pub endsaldo: Saldo,
    /// The Bankkonto after the import.
    pub saldo: Saldo,
    pub umsatz_ids: Vec<Uuid>,
}

fn zwei(b: Betrag) -> Betrag {
    let mut b = b;
    b.rescale(2);
    b
}

/// The identity of each line: booking day, amount, reference text and its rank among the identical
/// lines of that day in the file (the "position" of the ticket, counted per day so that
/// overlapping statements match; ADR 0027).
pub fn kennungen(zeilen: &[Zeile]) -> Vec<Vec<u8>> {
    let mut gesehen: std::collections::HashMap<(NaiveDate, Betrag, &str), u32> = Default::default();
    zeilen
        .iter()
        .map(|z| {
            let rang = gesehen
                .entry((z.buchungstag, zwei(z.betrag), z.verwendungszweck.as_str()))
                .or_insert(0);
            *rang += 1;
            sha256(format!("{}|{}|{}|{}", z.buchungstag, zwei(z.betrag), z.verwendungszweck, rang).as_bytes())
        })
        .collect()
}

/// Which lines of a statement are new (their places in it), after the continuity checks; pure, so
/// that a refusal leaves nothing. `gehalten`: booking day, amount and kennung of every line held for
/// the Bankkonto.
// ponytail: every line of the Bankkonto is read per import; a range query once accounts hold years.
pub fn einordnen(
    anfangssaldo: Betrag,
    eroeffnet_am: NaiveDate,
    gehalten: &[(NaiveDate, Betrag, Vec<u8>)],
    a: &Auszug,
) -> Result<Vec<usize>, Error> {
    let erster = a.zeilen.iter().map(|z| z.buchungstag).min().unwrap_or(a.ende.datum);
    let letzter = a.zeilen.iter().map(|z| z.buchungstag).max().unwrap_or(a.ende.datum);
    // Balance continuity: a rule of the product, not of the law. The kb derives "CLBD of one
    // statement = OPBD of the next" from the meaning of the codes and marks it unverified as a
    // rule of the DK; the product requires it so that a gap in the bank data fails loudly.
    let davor: Vec<_> = gehalten.iter().filter(|g| g.0 < erster).collect();
    let vorher_am = davor.iter().map(|g| g.0).max();
    let gehalten_saldo = Saldo {
        betrag: anfangssaldo + davor.iter().map(|g| g.1).sum::<Betrag>(),
        datum: vorher_am.unwrap_or(eroeffnet_am),
    };
    if gehalten_saldo.betrag != a.anfang.betrag {
        let (gb, gd, fb, fd) = (
            gehalten_saldo.betrag,
            gehalten_saldo.datum,
            a.anfang.betrag,
            a.anfang.datum,
        );
        let erst = if vorher_am.is_some() {
            ""
        } else {
            " (the opening balance of the Bankkonto)"
        };
        let erst_de = if vorher_am.is_some() {
            ""
        } else {
            " (der Anfangssaldo des Bankkontos)"
        };
        return Err(konflikt(
            format!(
                "the opening balance of the file, {fb} on {fd}, does not continue the balance of the lines held, {gb} on {gd}{erst}; nothing of the file is imported. Statements must follow without a gap: a rule of this product, so that a missing statement is noticed"
            ),
            format!(
                "Der Anfangssaldo der Datei, {fb} zum {fd}, schließt nicht an den Saldo der vorhandenen Umsätze an, {gb} zum {gd}{erst_de}; nichts aus der Datei wird importiert. Kontoauszüge müssen lückenlos aufeinander folgen: eine Regel dieses Produkts, damit ein fehlender Auszug auffällt."
            ),
        )
        .next(format!("Import the missing statement first (the lines after {gd} and before {erster}), then this file again."))
        .next_de(format!("Fehlenden Kontoauszug zuerst importieren (die Umsätze nach dem {gd} und vor dem {erster}), dann diese Datei erneut.")));
    }
    let ids = kennungen(&a.zeilen);
    let neu: Vec<usize> = (0..ids.len())
        .filter(|&i| !gehalten.iter().any(|g| g.2 == ids[i]))
        .collect();
    // The lines held for the days of the file plus the new ones must lead to its closing balance: a
    // line held for these days that the file does not have (or the reverse) is a conflict, never merged.
    let danach = anfangssaldo
        + gehalten.iter().filter(|g| g.0 <= letzter).map(|g| g.1).sum::<Betrag>()
        + neu.iter().map(|&i| a.zeilen[i].betrag).sum::<Betrag>();
    if danach != a.ende.betrag {
        return Err(konflikt(
            format!(
                "the lines held from {erster} to {letzter} lead to {danach}, the file closes with {} on {}; nothing of the file is imported",
                a.ende.betrag, a.ende.datum
            ),
            format!(
                "Die vorhandenen Umsätze vom {erster} bis {letzter} führen zu {danach}, die Datei schließt mit {} zum {}; nichts aus der Datei wird importiert.",
                a.ende.betrag, a.ende.datum
            ),
        )
        .next(format!("Compare the Bankumsätze from {erster} to {letzter} with the statement (bankumsatz.liste)."))
        .next_de(format!("Vergleiche die Bankumsätze vom {erster} bis {letzter} mit dem Auszug (bankumsatz.liste).")));
    }
    Ok(neu)
}

/// Checks and stores one Einlieferung of lines; refused as a whole, nothing of it is stored.
async fn einspielen(
    ctx: &mut Ctx,
    k: &Bankkonto,
    a: Auszug,
    datei: Vec<u8>,
    medientyp: &str,
    kanal: &str,
) -> Result<Import, Error> {
    if let Some(i) = &a.iban
        && iban(i).ok().as_deref() != Some(k.iban.as_str())
    {
        return Err(validation(
            format!("the file is for the account {i}, this Bankkonto is {}", k.iban),
            format!("Die Datei gehört zum Konto {i}, dieses Bankkonto ist {}.", k.iban),
        )
        .next("Choose the Bankkonto of this file, or add it first.")
        .next_de("Wähle das Bankkonto dieser Datei oder lege es zuerst an."));
    }
    let summe: Betrag = a.zeilen.iter().map(|z| z.betrag).sum();
    if a.anfang.betrag + summe != a.ende.betrag {
        return Err(validation(
            format!(
                "the lines lead from {} ({}) to {}, the file states the closing balance {} ({})",
                a.anfang.betrag, a.anfang.datum, a.anfang.betrag + summe, a.ende.betrag, a.ende.datum
            ),
            format!(
                "Die Umsätze führen von {} ({}) zu {}, die Datei nennt als Schlusssaldo {} ({}).",
                a.anfang.betrag, a.anfang.datum, a.anfang.betrag + summe, a.ende.betrag, a.ende.datum
            ),
        )
        .next("Load the statement from the bank again, unchanged; a file whose lines do not add up is not read.")
        .next_de("Lade den Auszug unverändert neu von der Bank; eine Datei, deren Umsätze nicht aufgehen, wird nicht eingelesen."));
    }
    if let Some(z) = a.zeilen.iter().find(|z| z.buchungstag < k.eroeffnet_am) {
        return Err(validation(
            format!("a line is booked on {}, before the opening balance of the Bankkonto on {}", z.buchungstag, k.eroeffnet_am),
            format!("Ein Umsatz ist am {} gebucht, vor dem Anfangssaldo des Bankkontos zum {}.", z.buchungstag, k.eroeffnet_am),
        )
        .next("Set the opening balance of the Bankkonto to an earlier day (bankkonto.aendern, while it has no lines), or import from that day on.")
        .next_de("Setze den Anfangssaldo des Bankkontos auf einen früheren Tag (solange es keine Umsätze hat) oder importiere ab diesem Tag."));
    }
    if let (Some(zu), Some(z)) = (
        k.geschlossen_am,
        a.zeilen.iter().find(|z| Some(z.buchungstag) > k.geschlossen_am),
    ) {
        return Err(konflikt(
            format!("the Bankkonto is closed on {zu}; a line is booked on {}", z.buchungstag),
            format!(
                "Das Bankkonto ist zum {zu} geschlossen; ein Umsatz ist am {} gebucht.",
                z.buchungstag
            ),
        ));
    }
    let gehalten: Vec<(NaiveDate, Betrag, Vec<u8>)> =
        sqlx::query_as("select buchungstag, betrag, kennung from bankumsatz where bankkonto_id = $1")
            .bind(k.bankkonto_id)
            .fetch_all(ctx.db())
            .await?;
    let neu_pos = einordnen(k.anfangssaldo, k.eroeffnet_am, &gehalten, &a)?;
    let ablage = ctx.services.get::<Ablage>()?;
    let hash = ablage.ablegen(ctx, datei, medientyp).await?;
    let einlieferung = Uuid::new_v4();
    let schluessel = ctx.idempotency_key.clone().unwrap_or_else(|| hex::encode(hash));
    sqlx::query(
        "insert into einlieferung (mandant_id, id, kanal, actor, schluessel, seiten, eingegangen_am)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(ctx.target.id())
    .bind(einlieferung)
    .bind(kanal)
    .bind(crate::actor_json(ctx)?)
    .bind(schluessel)
    .bind(vec![hash.to_vec()])
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    // The same file again keeps its Beleg; a new one is a Beleg of the kind Kontoauszug.
    let seiten = vec![hash.to_vec()];
    let frueher: Option<Uuid> =
        sqlx::query_scalar("select id from beleg where identitaet = $1 and eigenbeleg is null order by nummer limit 1")
            .bind(sha256(&hash))
            .fetch_optional(ctx.db())
            .await?;
    let beleg = match frueher {
        Some(b) => b,
        None => {
            let b = neuer_beleg(ctx, &seiten, Some(einlieferung), None, None, &[], None).await?;
            let gelesen = |x| Feld {
                wert: x,
                zustand: Zustand::Gelesen,
            };
            let f = Felder {
                belegart: Some(gelesen(Belegart::Kontoauszug)),
                belegdatum: Some(Feld {
                    wert: a.ende.datum,
                    zustand: Zustand::Gelesen,
                }),
                ..Default::default()
            };
            belegdaten_schreiben(ctx, b, "struktur", &f, None).await?;
            b
        }
    };
    let ids = kennungen(&a.zeilen);
    let mut neu = vec![];
    for pos in neu_pos {
        let (z, kennung) = (&a.zeilen[pos], &ids[pos]);
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into bankumsatz (mandant_id, id, bankkonto_id, einlieferung_id, beleg_id, position, buchungstag, valuta,
               betrag, name, iban, verwendungszweck, bankreferenz, kennung)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(k.bankkonto_id)
        .bind(einlieferung)
        .bind(beleg)
        .bind(i32::try_from(pos + 1).map_err(internal)?)
        .bind(z.buchungstag)
        .bind(z.valuta)
        .bind(zwei(z.betrag))
        .bind(&z.name)
        .bind(&z.iban)
        .bind(&z.verwendungszweck)
        .bind(&z.bankreferenz)
        .bind(kennung)
        .execute(ctx.db())
        .await?;
        neu.push(id);
    }
    crate::abgleich::nach_import(ctx, &neu).await?;
    if !neu.is_empty() {
        ctx.emit(
            "bankumsaetze.eingegangen",
            serde_json::json!({ "bankkonto_id": k.bankkonto_id, "anzahl": neu.len() }),
        );
    }
    let bekannt_n = a.zeilen.len() - neu.len();
    if bekannt_n > 0 {
        ctx.warn(
            "zeilen_bekannt",
            &format!(
                "{bekannt_n} of {} lines were there already and are skipped.",
                a.zeilen.len()
            ),
            &format!(
                "{bekannt_n} von {} Umsätzen waren schon da und wurden übersprungen.",
                a.zeilen.len()
            ),
        );
    }
    Ok(Import {
        einlieferung_id: einlieferung,
        beleg_id: beleg,
        bankkonto_id: k.bankkonto_id,
        format: a.format.into(),
        zeilen_neu: neu.len(),
        zeilen_bekannt: bekannt_n,
        anfangssaldo: a.anfang,
        endsaldo: a.ende,
        saldo: bankkonto(ctx, k.bankkonto_id).await?.saldo,
        umsatz_ids: neu,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DateiImport {
    pub bankkonto_id: Uuid,
    /// The file, base64. Not written to the Command-Log.
    #[schemars(extend("contentEncoding" = "base64"))]
    pub inhalt: String,
    /// For a CSV file; remembered on the Bankkonto when the import succeeds.
    #[serde(default)]
    pub profil_id: Option<Uuid>,
    /// The encoding of an MT940 file, which the format does not fix (default: UTF-8 if valid, else ISO 8859-1).
    #[serde(default)]
    pub kodierung: Option<bankformat::Kodierung>,
}

pub struct BankdateiImportieren;

impl Command for BankdateiImportieren {
    const NAME: &'static str = "bankdatei.importieren";
    const DESCRIPTION: &'static str = "Import a bank statement file (camt.053.001.08, MT940, CSV with a mapping profile) into a Bankkonto: kept unchanged as a Beleg, known lines skipped, refused as a whole when its opening balance does not continue the lines held.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const IDEMPOTENT: bool = true;
    const SECRET: &'static [&'static str] = &["inhalt"];
    type Payload = DateiImport;
    type Output = Import;
    async fn handle(p: DateiImport, ctx: &mut Ctx) -> Result<Import, Error> {
        mit_betrieb(ctx).await?;
        let k = bankkonto(ctx, p.bankkonto_id).await?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(p.inhalt.as_bytes())
            .map_err(|_| validation("inhalt is not base64", "inhalt ist kein base64."))?;
        let max = ctx
            .services
            .get::<crate::Grenzen>()
            .map(|g| g.max_bytes)
            .unwrap_or(25 * 1024 * 1024);
        if bytes.len() > max {
            return Err(validation(
                format!(
                    "the file has {} bytes; the limit is {} MB",
                    bytes.len(),
                    max / (1024 * 1024)
                ),
                format!(
                    "Die Datei hat {} Bytes; erlaubt sind {} MB.",
                    bytes.len(),
                    max / (1024 * 1024)
                ),
            ));
        }
        let profil_id = p.profil_id.or(k.profil_id);
        let pr = match profil_id {
            Some(id) => Some(profil(ctx, id).await?.profil),
            None => None,
        };
        let a = bankformat::ein_auszug(bankformat::lesen(&bytes, pr.as_ref(), p.kodierung)?)?;
        let medientyp = match a.format {
            "camt.053.001.08" => "application/xml",
            "csv" => "text/csv",
            _ => "text/plain",
        };
        let out = einspielen(ctx, &k, a, bytes, medientyp, "datei_import").await?;
        if let Some(id) = p.profil_id.filter(|_| out.format == "csv") {
            sqlx::query("update bankkonto set profil_id = $2, geaendert_am = $3 where id = $1")
                .bind(k.bankkonto_id)
                .bind(id)
                .bind(ctx.now)
                .execute(ctx.db())
                .await?;
        }
        Ok(out)
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UmsatzEingabe {
    pub buchungstag: NaiveDate,
    #[serde(default)]
    pub valuta: Option<NaiveDate>,
    /// Credit positive, debit negative.
    pub betrag: Betrag,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub verwendungszweck: Option<String>,
    #[serde(default)]
    pub bankreferenz: Option<String>,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lieferung {
    pub bankkonto_id: Uuid,
    pub anfangssaldo: Saldo,
    pub endsaldo: Saldo,
    pub umsaetze: Vec<UmsatzEingabe>,
}

pub struct BankumsaetzeEinliefern;

impl Command for BankumsaetzeEinliefern {
    const NAME: &'static str = "bankumsaetze.einliefern";
    const DESCRIPTION: &'static str = "Deliver Bankumsätze through the API with the opening and closing balance of the range; checked like a file (known lines, continuity) and kept as a Beleg. Send an Idempotency-Key.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const IDEMPOTENT: bool = true;
    type Payload = Lieferung;
    type Output = Import;
    async fn handle(p: Lieferung, ctx: &mut Ctx) -> Result<Import, Error> {
        mit_betrieb(ctx).await?;
        let k = bankkonto(ctx, p.bankkonto_id).await?;
        let mut zeilen = vec![];
        for u in &p.umsaetze {
            if u.betrag.round_dp(2) != u.betrag {
                return Err(validation(
                    format!("the amount {} has more than two decimals", u.betrag),
                    format!("Der Betrag {} hat mehr als zwei Nachkommastellen.", u.betrag),
                ));
            }
            let t = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
            zeilen.push(Zeile {
                buchungstag: u.buchungstag,
                valuta: u.valuta,
                betrag: u.betrag,
                name: t(&u.name),
                iban: t(&u.iban),
                verwendungszweck: t(&u.verwendungszweck).unwrap_or_default(),
                bankreferenz: t(&u.bankreferenz),
                ..Default::default()
            });
        }
        // The delivery itself is the Beleg: stored as the JSON it arrived as.
        let datei = serde_json::to_vec_pretty(&p).map_err(internal)?;
        let a = Auszug {
            format: "api",
            iban: None,
            konto: None,
            nummer: None,
            anfang: p.anfangssaldo,
            ende: p.endsaldo,
            zeilen,
        };
        einspielen(ctx, &k, a, datei, "application/json", "api").await
    }
}

// ---------- reading ----------

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Bankumsatz {
    pub umsatz_id: Uuid,
    pub bankkonto_id: Uuid,
    pub einlieferung_id: Uuid,
    pub beleg_id: Uuid,
    /// The line's place in its file.
    pub position: i32,
    pub buchungstag: NaiveDate,
    pub valuta: Option<NaiveDate>,
    /// Credit positive, debit negative.
    pub betrag: Betrag,
    /// Of the other side.
    pub name: Option<String>,
    /// Of the other side.
    pub iban: Option<String>,
    pub verwendungszweck: String,
    pub bankreferenz: Option<String>,
}

pub(crate) const UMSAETZE: Spalten = Spalten {
    text: &["name", "verwendungszweck", "iban"],
    datum: Some("buchungstag"),
    kategorien: &["bankkonto_id", "zustand"],
    sortierbar: &["buchungstag", "betrag", "position"],
    csv: Some(&[
        "buchungstag",
        "valuta",
        "betrag",
        "name",
        "iban",
        "verwendungszweck",
        "bankreferenz",
        "position",
    ]),
};

type UmsatzRow = (
    Uuid,
    Uuid,
    Uuid,
    Uuid,
    i32,
    NaiveDate,
    Option<NaiveDate>,
    Betrag,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
);

/// Every Bankumsatz of the Mandant, oldest first.
pub(crate) async fn umsaetze(ctx: &mut Ctx) -> Result<Vec<Bankumsatz>, Error> {
    let rows: Vec<UmsatzRow> = sqlx::query_as(
        "select u.id, u.bankkonto_id, u.einlieferung_id, u.beleg_id, u.position, u.buchungstag, u.valuta, u.betrag,
               u.name, u.iban, u.verwendungszweck, u.bankreferenz
             from bankumsatz u join einlieferung e on e.id = u.einlieferung_id
             order by u.buchungstag, e.eingegangen_am, u.position",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                umsatz_id,
                bankkonto_id,
                einlieferung_id,
                beleg_id,
                position,
                buchungstag,
                valuta,
                betrag,
                name,
                iban,
                verwendungszweck,
                bankreferenz,
            )| Bankumsatz {
                umsatz_id,
                bankkonto_id,
                einlieferung_id,
                beleg_id,
                position,
                buchungstag,
                valuta,
                betrag,
                name,
                iban,
                verwendungszweck,
                bankreferenz,
            },
        )
        .collect())
}
